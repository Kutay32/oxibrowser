//! Faz 48 video izleme ve medya kontrolleri — olay tabanlı sınırlı IPC,
//! kararlı belge/oynatıcı kimlikleri, uyku koruması, yerleşim, hit-test,
//! klavye odağı ve tiny-skia panel çizimi.

use crate::icons::draw_icon;
use crate::navbar::NavRect;
use crate::render::{draw_ui_text, fill_rounded_rect, fit_text_exact, stroke_rounded_rect};
use crate::theme::{contrast_text_on, ThemePalette};
use crate::types::TextAlign;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;
use tiny_skia::Pixmap;

pub const MAX_PENDING_MEDIA_EVENTS: usize = 128;
pub const MAX_PENDING_MEDIA_RESULTS: usize = 32;
pub const MAX_MEDIA_PER_TAB: usize = 8;
pub const MAX_TOTAL_MEDIA_ENTRIES: usize = 64;
pub const MAX_RETIRED_DOCS_PER_TAB: usize = 16;
pub const MAX_ID_LEN: usize = 48;
pub const MAX_TITLE_CHARS: usize = 80;

pub const MEDIA_PANEL_WIDTH: f32 = 418.0;
pub const MEDIA_HEADER_HEIGHT: f32 = 48.0;
pub const MEDIA_NOTICE_HEIGHT: f32 = 32.0;
pub const MEDIA_FOOTER_HEIGHT: f32 = 34.0;
pub const MEDIA_PANEL_PAD_X: f32 = 12.0;
pub const MEDIA_ROW_HEIGHT: f32 = 88.0;
pub const MEDIA_ROW_GAP: f32 = 6.0;
pub const MEDIA_MAX_VISIBLE_ROWS: usize = 4;
pub const MEDIA_EMPTY_HEIGHT: f32 = 86.0;
const CLOSE_BTN_SIZE: f32 = 24.0;
const ACTION_BTN_H: f32 = 30.0;
const ACTION_BTN_GAP: f32 = 6.0;
const DIVIDER_H: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Video,
    Audio,
}

impl MediaKind {
    pub fn from_wire(raw: Option<&str>) -> Option<Self> {
        match raw?.trim().to_ascii_lowercase().as_str() {
            "video" => Some(Self::Video),
            "audio" => Some(Self::Audio),
            _ => None,
        }
    }

    pub const fn icon_name(self) -> &'static str {
        match self {
            Self::Video => "videocam",
            Self::Audio => "music_note",
        }
    }

    pub const fn label_tr(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Audio => "Ses",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaCommand {
    TogglePlay,
    SetMuted(bool),
    TogglePip,
}

impl MediaCommand {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::TogglePlay => "toggle-play",
            Self::SetMuted(true) => "mute",
            Self::SetMuted(false) => "unmute",
            Self::TogglePip => "toggle-pip",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaEventKind {
    Update,
    Remove,
    PageHide,
}

impl MediaEventKind {
    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim() {
            "update" => Some(Self::Update),
            "remove" => Some(Self::Remove),
            "pagehide" => Some(Self::PageHide),
            _ => None,
        }
    }

    pub const fn is_removal(self) -> bool {
        matches!(self, Self::Remove | Self::PageHide)
    }
}

/// Bir medya oynatıcısını sekme, belge ve öğe bazında benzersiz tanımlayan kimlik.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MediaPlayerKey {
    pub tab_id: u32,
    pub doc_id: String,
    pub media_id: String,
}

/// `doc_id` ve `media_id` için katı ASCII beyaz liste doğrulaması.
pub fn is_valid_media_token(raw: &str) -> bool {
    let len = raw.len();
    len > 0
        && len <= MAX_ID_LEN
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn sanitize_media_text(raw: Option<&str>, max_chars: usize) -> String {
    let Some(raw) = raw else {
        return String::new();
    };
    let mut out = String::new();
    let mut prev_ws = false;
    let mut count = 0usize;
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        if ch.is_whitespace() {
            if !out.is_empty() && !prev_ws {
                if count + 1 >= max_chars {
                    break;
                }
                out.push(' ');
                count += 1;
            }
            prev_ws = true;
            continue;
        }
        prev_ws = false;
        if count >= max_chars {
            break;
        }
        out.push(ch);
        count += 1;
    }
    out.trim_end().to_string()
}

/// İzin verilen komut ve doğrulanmış kimliklerle sabit JS çağrısı üretir.
/// Sayfadan gelen hiçbir metin betiğe eklenmez.
pub fn build_media_action_script(
    doc_id: &str,
    media_id: &str,
    command: MediaCommand,
) -> Option<String> {
    if !is_valid_media_token(doc_id) || !is_valid_media_token(media_id) {
        return None;
    }
    let action = command.wire_name();
    Some(format!(
        "(function(){{if(typeof window.__oxiMediaAction==='function'){{window.__oxiMediaAction('{doc_id}','{media_id}','{action}');}}else{{try{{window.ipc.postMessage(JSON.stringify({{kind:'media-action-result',doc_id:'{doc_id}',media_id:'{media_id}',action:'{action}',ok:false,reason:'not-found'}}));}}catch(_){{}}}}}})();"
    ))
}

/// Doğrulanmış, sınırlı medya durum IPC olayı.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaIpcEvent {
    pub tab_id: u32,
    pub doc_id: String,
    pub media_id: String,
    pub seq: u64,
    pub event: MediaEventKind,
    pub kind: MediaKind,
    pub playing: bool,
    pub muted: bool,
    pub pip_active: bool,
    pub pip_supported: bool,
    pub title: String,
}

impl MediaIpcEvent {
    pub fn is_priority_cleanup(&self) -> bool {
        self.event.is_removal() || (!self.playing && !self.pip_active)
    }

    fn coalesce_key(&self) -> (u32, &str, &str) {
        (self.tab_id, self.doc_id.as_str(), self.media_id.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaActionResult {
    pub tab_id: u32,
    pub doc_id: String,
    pub media_id: String,
    pub action: String,
    pub ok: bool,
    pub reason: String,
}

pub fn media_action_failure_message_tr(action: &str, reason: &str) -> String {
    match (action, reason) {
        ("toggle-pip", "user-activation") => {
            "WebView2 PiP için kullanıcı tıklaması gerektiriyor; sekmeye dönüp videodan açın".to_string()
        }
        ("toggle-pip", "unsupported") => {
            "Bu video resim içinde resimi desteklemiyor".to_string()
        }
        ("toggle-pip", "invalid-state") => {
            "Video henüz PiP için hazır değil".to_string()
        }
        ("toggle-play", "user-activation") => {
            "Oynatmayı başlatmak için kaynak sekmede tıklama gerekiyor".to_string()
        }
        ("toggle-play", "unsupported") => "Bu medya oynatılamıyor".to_string(),
        (_, "not-found") => {
            "Oynatıcı kapandı veya değişti; medya listesi güncellendi".to_string()
        }
        ("toggle-pip", _) => "Resim içinde resim başlatılamadı".to_string(),
        ("toggle-play", _) => "Oynatma durumu değiştirilemedi".to_string(),
        ("mute" | "unmute" | "toggle-mute", _) => "Ses durumu değiştirilemedi".to_string(),
        _ => "Medya işlemi tamamlanamadı".to_string(),
    }
}

/// Sayfa içi olay patlamalarına karşı üst sınırlı, oynatıcı başına birleştirilen kuyruk.
#[derive(Debug, Default)]
pub struct PendingMediaQueue {
    events: Vec<MediaIpcEvent>,
}

impl PendingMediaQueue {
    pub fn push(&mut self, event: MediaIpcEvent) -> bool {
        if !is_valid_media_token(&event.doc_id) {
            return false;
        }
        if event.event == MediaEventKind::PageHide {
            self.events
                .retain(|e| !(e.tab_id == event.tab_id && e.doc_id == event.doc_id));
            if self.events.len() >= MAX_PENDING_MEDIA_EVENTS {
                if let Some(pos) = self.events.iter().position(|e| !e.is_priority_cleanup()) {
                    self.events.remove(pos);
                } else {
                    self.events.remove(0);
                }
            }
            self.events.push(event);
            return true;
        }
        if !is_valid_media_token(&event.media_id) {
            return false;
        }
        let key = event.coalesce_key();
        if let Some(existing) = self
            .events
            .iter_mut()
            .find(|e| e.event != MediaEventKind::PageHide && e.coalesce_key() == key)
        {
            if event.seq >= existing.seq {
                *existing = event;
                return true;
            }
            return false;
        }
        if self.events.len() >= MAX_PENDING_MEDIA_EVENTS {
            if event.is_priority_cleanup() {
                if let Some(pos) = self.events.iter().position(|e| !e.is_priority_cleanup()) {
                    self.events.remove(pos);
                    self.events.push(event);
                    return true;
                }
            }
            return false;
        }
        self.events.push(event);
        true
    }

    pub fn clear_tab(&mut self, tab_id: u32) {
        self.events.retain(|e| e.tab_id != tab_id);
    }

    pub fn clear_tabs(&mut self, tab_ids: &HashSet<u32>) {
        if tab_ids.is_empty() {
            return;
        }
        self.events.retain(|e| !tab_ids.contains(&e.tab_id));
    }

    pub fn drain(&mut self) -> Vec<MediaIpcEvent> {
        std::mem::take(&mut self.events)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.events.len()
    }
}

pub fn is_fragment_only_navigation(prev_url: &str, next_url: &str) -> bool {
    let (Ok(prev), Ok(next)) = (url::Url::parse(prev_url), url::Url::parse(next_url)) else {
        return false;
    };
    if prev.fragment() == next.fragment() {
        return false;
    }
    let mut prev_base = prev;
    let mut next_base = next;
    prev_base.set_fragment(None);
    next_base.set_fragment(None);
    prev_base == next_base
}

pub fn is_same_document_url(prev_url: &str, next_url: &str) -> bool {
    if is_fragment_only_navigation(prev_url, next_url) {
        return true;
    }
    match (url::Url::parse(prev_url), url::Url::parse(next_url)) {
        (Ok(prev), Ok(next)) => prev == next,
        _ => prev_url == next_url,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPlayerEntry {
    pub key: MediaPlayerKey,
    pub seq: u64,
    pub kind: MediaKind,
    pub playing: bool,
    pub muted: bool,
    pub pip_active: bool,
    pub pip_supported: bool,
    pub title: String,
    pub updated_at: Instant,
}

impl MediaPlayerEntry {
    pub fn is_protected(&self) -> bool {
        self.playing || self.pip_active
    }
}

/// Sekme ve belge bazında aktif medya oynatıcılarını izleyen sınırlı kayıt defteri.
#[derive(Debug, Default)]
pub struct MediaRegistry {
    entries: HashMap<MediaPlayerKey, MediaPlayerEntry>,
    retired_docs: HashMap<u32, VecDeque<String>>,
    selected_key: Option<MediaPlayerKey>,
}

impl MediaRegistry {
    fn is_doc_retired(&self, tab_id: u32, doc_id: &str) -> bool {
        self.retired_docs
            .get(&tab_id)
            .is_some_and(|docs| docs.iter().any(|d| d == doc_id))
    }

    fn retire_doc(&mut self, tab_id: u32, doc_id: String) {
        if doc_id.is_empty() {
            return;
        }
        let ring = self.retired_docs.entry(tab_id).or_default();
        if ring.iter().any(|d| d == &doc_id) {
            return;
        }
        if ring.len() >= MAX_RETIRED_DOCS_PER_TAB {
            ring.pop_front();
        }
        ring.push_back(doc_id);
    }

    fn ensure_valid_selection(&mut self) {
        if let Some(ref key) = self.selected_key {
            if self.entries.contains_key(key) {
                return;
            }
        }
        self.selected_key = self
            .entries
            .values()
            .max_by_key(|e| (e.pip_active, e.playing, e.updated_at))
            .map(|e| e.key.clone());
    }

    /// Tek bir doğrulanmış IPC olayını uygular; durum değiştiyse `true` döner.
    pub fn apply_event(&mut self, event: MediaIpcEvent, retain_paused: bool, now: Instant) -> bool {
        if !is_valid_media_token(&event.doc_id) {
            return false;
        }
        if event.event == MediaEventKind::PageHide {
            let before = self.entries.len();
            self.entries
                .retain(|k, _| !(k.tab_id == event.tab_id && k.doc_id == event.doc_id));
            self.retire_doc(event.tab_id, event.doc_id);
            let changed = self.entries.len() != before;
            if changed {
                self.ensure_valid_selection();
            }
            return changed;
        }
        if !is_valid_media_token(&event.media_id) {
            return false;
        }
        if self.is_doc_retired(event.tab_id, &event.doc_id) {
            return false;
        }
        let key = MediaPlayerKey {
            tab_id: event.tab_id,
            doc_id: event.doc_id,
            media_id: event.media_id,
        };
        if let Some(existing) = self.entries.get(&key) {
            if event.seq <= existing.seq {
                return false;
            }
        }

        // Kaldırma veya panel kapalıyken duraklatma eski medya durumunu hemen temizler.
        let drop_entry = event.event == MediaEventKind::Remove
            || (!event.playing && !event.pip_active && !retain_paused);
        if drop_entry {
            let removed = self.entries.remove(&key).is_some();
            if removed {
                self.ensure_valid_selection();
            }
            return removed;
        }

        let is_new = !self.entries.contains_key(&key);
        if is_new {
            let tab_count = self
                .entries
                .keys()
                .filter(|k| k.tab_id == key.tab_id)
                .count();
            if tab_count >= MAX_MEDIA_PER_TAB || self.entries.len() >= MAX_TOTAL_MEDIA_ENTRIES {
                return false;
            }
        }

        let pip_supported = event.kind == MediaKind::Video && event.pip_supported;
        let pip_active = event.kind == MediaKind::Video && event.pip_active;
        let next = MediaPlayerEntry {
            key: key.clone(),
            seq: event.seq,
            kind: event.kind,
            playing: event.playing,
            muted: event.muted,
            pip_active,
            pip_supported,
            title: sanitize_media_text(Some(&event.title), MAX_TITLE_CHARS),
            updated_at: now,
        };

        let changed = match self.entries.get_mut(&key) {
            Some(existing) => {
                let visual_or_prot_changed = existing.kind != next.kind
                    || existing.playing != next.playing
                    || existing.muted != next.muted
                    || existing.pip_active != next.pip_active
                    || existing.pip_supported != next.pip_supported
                    || existing.title != next.title;
                *existing = next;
                visual_or_prot_changed
            }
            None => {
                self.entries.insert(key.clone(), next);
                true
            }
        };
        if changed {
            self.ensure_valid_selection();
        }
        changed
    }

    pub fn remove_player(&mut self, key: &MediaPlayerKey) -> bool {
        let removed = self.entries.remove(key).is_some();
        if removed {
            self.ensure_valid_selection();
        }
        removed
    }

    /// Gezinme veya yenilemede sekmenin mevcut belgelerini emekli eder ve kayıtlarını siler.
    pub fn reset_tab(&mut self, tab_id: u32) -> bool {
        let docs: Vec<String> = self
            .entries
            .keys()
            .filter(|k| k.tab_id == tab_id)
            .map(|k| k.doc_id.clone())
            .collect();
        let changed = !docs.is_empty();
        for doc_id in docs {
            self.retire_doc(tab_id, doc_id);
        }
        self.entries.retain(|k, _| k.tab_id != tab_id);
        if changed {
            self.ensure_valid_selection();
        }
        changed
    }

    /// Sekme kapanışında veya uyutma/çökmede sekmenin tüm medya ve emekli belge kaydını siler.
    pub fn clear_tab(&mut self, tab_id: u32) -> bool {
        let before = self.entries.len();
        self.entries.retain(|k, _| k.tab_id != tab_id);
        self.retired_docs.remove(&tab_id);
        let changed = self.entries.len() != before;
        if changed {
            self.ensure_valid_selection();
        }
        changed
    }

    pub fn clear_tabs(&mut self, tab_ids: &HashSet<u32>) -> bool {
        if tab_ids.is_empty() {
            return false;
        }
        let before = self.entries.len();
        self.entries.retain(|k, _| !tab_ids.contains(&k.tab_id));
        self.retired_docs.retain(|id, _| !tab_ids.contains(id));
        let changed = self.entries.len() != before;
        if changed {
            self.ensure_valid_selection();
        }
        changed
    }

    /// Medya paneli kapatıldığında duraklatılmış (ve PiP olmayan) eski satırları temizler.
    pub fn purge_paused_non_pip(&mut self) -> bool {
        let before = self.entries.len();
        self.entries.retain(|_, e| e.is_protected());
        let changed = self.entries.len() != before;
        if changed {
            self.ensure_valid_selection();
        }
        changed
    }

    pub fn select(&mut self, key: MediaPlayerKey) -> bool {
        if !self.entries.contains_key(&key) {
            return false;
        }
        if self.selected_key.as_ref() == Some(&key) {
            return false;
        }
        self.selected_key = Some(key);
        true
    }

    pub fn is_tab_protected(&self, tab_id: u32) -> bool {
        self.entries
            .values()
            .any(|e| e.key.tab_id == tab_id && e.is_protected())
    }

    pub fn protected_tab_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self
            .entries
            .values()
            .filter(|e| e.is_protected())
            .map(|e| e.key.tab_id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn active_count(&self) -> usize {
        self.entries.values().filter(|e| e.is_protected()).count()
    }

    pub fn has_pip(&self) -> bool {
        self.entries.values().any(|e| e.pip_active)
    }

    pub fn has_toolbar_media(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn contains_key(&self, key: &MediaPlayerKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Test veya iç denetim için bir sekmedeki oynatıcı sayısını döndürür.
    pub fn count_for_tab(&self, tab_id: u32) -> usize {
        self.entries.keys().filter(|k| k.tab_id == tab_id).count()
    }

    pub fn build_snapshot<F>(
        &self,
        active_tab_id: Option<u32>,
        notice: Option<String>,
        tab_meta: F,
    ) -> MediaPanelSnapshot
    where
        F: Fn(u32) -> Option<MediaTabMeta>,
    {
        let mut rows: Vec<MediaRowSnapshot> = self
            .entries
            .values()
            .filter_map(|entry| {
                let meta = tab_meta(entry.key.tab_id)?;
                let title = if !entry.title.is_empty() {
                    entry.title.clone()
                } else if !meta.title.trim().is_empty() {
                    sanitize_media_text(Some(&meta.title), MAX_TITLE_CHARS)
                } else if !meta.host.is_empty() {
                    meta.host.clone()
                } else {
                    entry.kind.label_tr().to_string()
                };
                let effective_muted = entry.muted || meta.tab_muted;
                let state_label = format_media_state_tr(
                    entry.kind,
                    entry.playing,
                    effective_muted,
                    entry.pip_active,
                    meta.tab_muted,
                );
                let subtitle = if !meta.host.is_empty() {
                    format!("{} · {state_label}", meta.host)
                } else {
                    state_label.clone()
                };
                Some(MediaRowSnapshot {
                    key: entry.key.clone(),
                    kind: entry.kind,
                    title,
                    subtitle,
                    tab_title: sanitize_media_text(Some(&meta.title), 48),
                    state_label,
                    playing: entry.playing,
                    muted: effective_muted,
                    tab_muted: meta.tab_muted,
                    pip_active: entry.pip_active,
                    pip_supported: entry.kind == MediaKind::Video
                        && (entry.pip_supported || entry.pip_active),
                    is_active_tab: active_tab_id == Some(entry.key.tab_id),
                    is_incognito: meta.incognito,
                    is_selected: self.selected_key.as_ref() == Some(&entry.key),
                })
            })
            .collect();

        rows.sort_by(|a, b| {
            b.pip_active
                .cmp(&a.pip_active)
                .then_with(|| b.playing.cmp(&a.playing))
                .then_with(|| b.is_active_tab.cmp(&a.is_active_tab))
                .then_with(|| a.key.tab_id.cmp(&b.key.tab_id))
                .then_with(|| a.key.doc_id.cmp(&b.key.doc_id))
                .then_with(|| a.key.media_id.cmp(&b.key.media_id))
        });

        let mut tab_ids: HashSet<u32> = HashSet::new();
        let mut active_playing = 0usize;
        let mut pip_count = 0usize;
        for row in &rows {
            tab_ids.insert(row.key.tab_id);
            if row.playing {
                active_playing += 1;
            }
            if row.pip_active {
                pip_count += 1;
            }
        }
        if !rows.iter().any(|r| r.is_selected) {
            if let Some(first) = rows.first_mut() {
                first.is_selected = true;
            }
        }

        MediaPanelSnapshot {
            rows,
            tab_count: tab_ids.len(),
            playing_count: active_playing,
            pip_count,
            notice,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MediaTabMeta {
    pub title: String,
    pub host: String,
    pub incognito: bool,
    pub tab_muted: bool,
}

fn format_media_state_tr(
    kind: MediaKind,
    playing: bool,
    effective_muted: bool,
    pip_active: bool,
    tab_muted: bool,
) -> String {
    let mut parts: Vec<&'static str> = Vec::with_capacity(3);
    if pip_active {
        parts.push("PiP açık");
    }
    if playing {
        parts.push(if kind == MediaKind::Video {
            "Video oynuyor"
        } else {
            "Ses oynuyor"
        });
    } else {
        parts.push("Duraklatıldı");
    }
    if tab_muted {
        parts.push("Sekme sessizde");
    } else if effective_muted {
        parts.push("Sessiz");
    }
    parts.join(" · ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaRowSnapshot {
    pub key: MediaPlayerKey,
    pub kind: MediaKind,
    pub title: String,
    pub subtitle: String,
    pub tab_title: String,
    pub state_label: String,
    pub playing: bool,
    pub muted: bool,
    pub tab_muted: bool,
    pub pip_active: bool,
    pub pip_supported: bool,
    pub is_active_tab: bool,
    pub is_incognito: bool,
    pub is_selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaPanelSnapshot {
    pub rows: Vec<MediaRowSnapshot>,
    pub tab_count: usize,
    pub playing_count: usize,
    pub pip_count: usize,
    pub notice: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaTarget {
    Close,
    Select(usize),
    Return(usize),
    PlayPause(usize),
    Mute(usize),
    Pip(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaLayoutItem {
    pub target: MediaTarget,
    pub rect: NavRect,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaPanelLayout {
    pub width: f32,
    pub height: f32,
    pub viewport: Option<NavRect>,
    pub scroll_offset: f32,
    pub max_scroll: f32,
    pub items: Vec<MediaLayoutItem>,
    pub focus_targets: Vec<MediaTarget>,
}

impl MediaPanelLayout {
    pub fn hit_test(&self, mx: f32, my: f32) -> Option<MediaTarget> {
        // Önce düğmeleri (Select satır gövdesinin üstünde) kontrol et.
        for item in self.items.iter().rev() {
            if !matches!(item.target, MediaTarget::Select(_)) && item.rect.contains(mx, my) {
                return Some(item.target);
            }
        }
        for item in self.items.iter().rev() {
            if matches!(item.target, MediaTarget::Select(_)) && item.rect.contains(mx, my) {
                return Some(item.target);
            }
        }
        None
    }

    pub fn rect_of(&self, target: MediaTarget) -> Option<NavRect> {
        self.items
            .iter()
            .find(|item| item.target == target)
            .map(|item| item.rect)
    }

    pub fn can_focus(&self, target: MediaTarget) -> bool {
        self.focus_targets.contains(&target)
    }

    pub fn step_focus(&self, current: Option<MediaTarget>, forward: bool) -> Option<MediaTarget> {
        let len = self.focus_targets.len();
        if len == 0 {
            return None;
        }
        let next = match self.focus_targets.iter().position(|&t| Some(t) == current) {
            Some(i) if forward => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None if forward => 0,
            None => len - 1,
        };
        Some(self.focus_targets[next])
    }
}

fn clip_rect_to_viewport(rect: NavRect, vp: NavRect) -> Option<NavRect> {
    let left = rect.x.max(vp.x);
    let top = rect.y.max(vp.y);
    let right = rect.right().min(vp.right());
    let bottom = rect.bottom().min(vp.bottom());
    if right - left > 0.5 && bottom - top > 0.5 {
        Some(NavRect::new(left, top, right - left, bottom - top))
    } else {
        None
    }
}

fn media_row_y_in_content(pos: usize) -> f32 {
    pos as f32 * (MEDIA_ROW_HEIGHT + MEDIA_ROW_GAP)
}

fn media_action_widths(inner_w: f32, show_pip: bool) -> (f32, f32, f32, f32) {
    let return_w = 104.0_f32;
    let play_w = 86.0_f32;
    if show_pip {
        let mute_w = 86.0_f32;
        let pip_w = (inner_w - return_w - play_w - mute_w - ACTION_BTN_GAP * 3.0).max(74.0);
        (return_w, play_w, mute_w, pip_w)
    } else {
        let mute_w = (inner_w - return_w - play_w - ACTION_BTN_GAP * 2.0).max(90.0);
        (return_w, play_w, mute_w, 0.0)
    }
}

pub fn media_panel_layout(snapshot: &MediaPanelSnapshot, scroll_offset: f32) -> MediaPanelLayout {
    let w = MEDIA_PANEL_WIDTH;
    let mut items = Vec::new();
    let mut focus_targets = Vec::new();

    let close_rect = NavRect::new(w - MEDIA_PANEL_PAD_X - CLOSE_BTN_SIZE, 12.0, CLOSE_BTN_SIZE, CLOSE_BTN_SIZE);
    items.push(MediaLayoutItem {
        target: MediaTarget::Close,
        rect: close_rect,
    });

    let mut y = MEDIA_HEADER_HEIGHT + DIVIDER_H;
    if snapshot.notice.is_some() {
        y += MEDIA_NOTICE_HEIGHT;
    }

    let vp_top = y + 8.0;
    let row_count = snapshot.rows.len();
    let content_h = if row_count == 0 {
        MEDIA_EMPTY_HEIGHT
    } else {
        row_count as f32 * MEDIA_ROW_HEIGHT + row_count.saturating_sub(1) as f32 * MEDIA_ROW_GAP
    };
    let visible_rows = row_count.clamp(1, MEDIA_MAX_VISIBLE_ROWS);
    let vp_h = if row_count == 0 {
        MEDIA_EMPTY_HEIGHT
    } else {
        visible_rows as f32 * MEDIA_ROW_HEIGHT
            + visible_rows.saturating_sub(1) as f32 * MEDIA_ROW_GAP
    };
    let max_scroll = (content_h - vp_h).max(0.0);
    let clamped_scroll = if scroll_offset.is_finite() {
        scroll_offset.clamp(0.0, max_scroll)
    } else {
        0.0
    };
    let viewport = NavRect::new(MEDIA_PANEL_PAD_X, vp_top, w - MEDIA_PANEL_PAD_X * 2.0, vp_h);

    for (pos, row) in snapshot.rows.iter().enumerate() {
        let row_y = vp_top + media_row_y_in_content(pos) - clamped_scroll;
        let row_rect = NavRect::new(viewport.x, row_y, viewport.w, MEDIA_ROW_HEIGHT);
        let btn_y = row_rect.bottom() - 8.0 - ACTION_BTN_H;
        let mut bx = row_rect.x + 10.0;
        let inner_w = row_rect.w - 20.0;

        let show_pip = row.pip_supported;
        let (return_w, play_w, mute_w, pip_w) = media_action_widths(inner_w, show_pip);

        let ret_rect = NavRect::new(bx, btn_y, return_w, ACTION_BTN_H);
        bx += return_w + ACTION_BTN_GAP;
        let play_rect = NavRect::new(bx, btn_y, play_w, ACTION_BTN_H);
        bx += play_w + ACTION_BTN_GAP;
        let mute_rect = NavRect::new(bx, btn_y, mute_w, ACTION_BTN_H);
        bx += mute_w + ACTION_BTN_GAP;
        let pip_rect = show_pip.then_some(NavRect::new(bx, btn_y, pip_w, ACTION_BTN_H));

        if let Some(clipped) = clip_rect_to_viewport(row_rect, viewport) {
            items.push(MediaLayoutItem {
                target: MediaTarget::Select(pos),
                rect: clipped,
            });
        }
        if let Some(clipped) = clip_rect_to_viewport(ret_rect, viewport) {
            items.push(MediaLayoutItem {
                target: MediaTarget::Return(pos),
                rect: clipped,
            });
        }
        if let Some(clipped) = clip_rect_to_viewport(play_rect, viewport) {
            items.push(MediaLayoutItem {
                target: MediaTarget::PlayPause(pos),
                rect: clipped,
            });
        }
        if let Some(clipped) = clip_rect_to_viewport(mute_rect, viewport) {
            items.push(MediaLayoutItem {
                target: MediaTarget::Mute(pos),
                rect: clipped,
            });
        }
        if let Some(pr) = pip_rect {
            if let Some(clipped) = clip_rect_to_viewport(pr, viewport) {
                items.push(MediaLayoutItem {
                    target: MediaTarget::Pip(pos),
                    rect: clipped,
                });
            }
        }

        if row_count > 1 {
            focus_targets.push(MediaTarget::Select(pos));
        }
        focus_targets.push(MediaTarget::Return(pos));
        focus_targets.push(MediaTarget::PlayPause(pos));
        focus_targets.push(MediaTarget::Mute(pos));
        if show_pip {
            focus_targets.push(MediaTarget::Pip(pos));
        }
    }
    focus_targets.push(MediaTarget::Close);

    let total_h = vp_top + vp_h + 8.0 + DIVIDER_H + MEDIA_FOOTER_HEIGHT;
    MediaPanelLayout {
        width: w,
        height: total_h,
        viewport: Some(viewport),
        scroll_offset: clamped_scroll,
        max_scroll,
        items,
        focus_targets,
    }
}

pub fn ensure_media_target_visible(
    snapshot: &MediaPanelSnapshot,
    scroll_offset: f32,
    target: MediaTarget,
) -> f32 {
    let layout = media_panel_layout(snapshot, scroll_offset);
    let Some(vp) = layout.viewport else {
        return layout.scroll_offset;
    };
    let pos = match target {
        MediaTarget::Select(i)
        | MediaTarget::Return(i)
        | MediaTarget::PlayPause(i)
        | MediaTarget::Mute(i)
        | MediaTarget::Pip(i) => i,
        MediaTarget::Close => return layout.scroll_offset,
    };
    let row_top = media_row_y_in_content(pos);
    let row_bottom = row_top + MEDIA_ROW_HEIGHT;
    let next = if row_top < layout.scroll_offset {
        row_top
    } else if row_bottom > layout.scroll_offset + vp.h {
        row_bottom - vp.h
    } else {
        layout.scroll_offset
    };
    next.clamp(0.0, layout.max_scroll)
}

pub fn initial_media_focus_target(snapshot: &MediaPanelSnapshot) -> Option<MediaTarget> {
    if snapshot.rows.is_empty() {
        return Some(MediaTarget::Close);
    }
    let idx = snapshot
        .rows
        .iter()
        .position(|r| r.is_selected)
        .unwrap_or(0);
    Some(MediaTarget::PlayPause(idx))
}

fn draw_media_action_button(
    pixmap: &mut Pixmap,
    rect: NavRect,
    icon: &str,
    label: &str,
    active: bool,
    hovered: bool,
    focused: bool,
    s: f32,
    palette: &ThemePalette,
) {
    let bg = if active {
        palette.accent
    } else if hovered {
        palette.popup_hover_bg
    } else {
        palette.popup_bg
    };
    let fg = if active {
        contrast_text_on(palette.accent)
    } else {
        palette.text_primary
    };
    fill_rounded_rect(
        pixmap,
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        7.0 * s,
        bg,
    );
    let border = if focused {
        palette.url_bar_focus_border
    } else if active {
        palette.accent
    } else {
        palette.popup_border
    };
    let bw = if focused { 2.0 } else { 1.0 };
    stroke_rounded_rect(
        pixmap,
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        7.0 * s,
        bw * s,
        border,
    );
    let icon_sz = 13.0 * s;
    draw_icon(
        pixmap,
        icon,
        (rect.x + 7.0) * s,
        (rect.y + (rect.h - 13.0) * 0.5) * s,
        icon_sz,
        fg,
    );
    let text_x = (rect.x + 22.0) * s;
    let text_max_w = (rect.w - 26.0).max(8.0);
    let fitted = fit_text_exact(label, 10.5, text_max_w);
    draw_ui_text(
        pixmap,
        &fitted,
        text_x,
        (rect.y + 8.0) * s,
        text_max_w * s,
        10.5 * s,
        fg,
        TextAlign::Left,
    );
}

/// Yeniden sıralama sonrası odak/hover hedefini satır indeksi yerine kararlı oynatıcı kimliğiyle taşır.
pub fn remap_media_target(
    prev: &MediaPanelSnapshot,
    next: &MediaPanelSnapshot,
    target: MediaTarget,
) -> Option<MediaTarget> {
    let (old_pos, wrap): (usize, fn(usize) -> MediaTarget) = match target {
        MediaTarget::Close => return Some(MediaTarget::Close),
        MediaTarget::Select(i) => (i, MediaTarget::Select),
        MediaTarget::Return(i) => (i, MediaTarget::Return),
        MediaTarget::PlayPause(i) => (i, MediaTarget::PlayPause),
        MediaTarget::Mute(i) => (i, MediaTarget::Mute),
        MediaTarget::Pip(i) => (i, MediaTarget::Pip),
    };
    let key = &prev.rows.get(old_pos)?.key;
    let new_pos = next.rows.iter().position(|r| &r.key == key)?;
    let mapped = wrap(new_pos);
    if matches!(mapped, MediaTarget::Pip(i) if !next.rows[i].pip_supported) {
        return Some(MediaTarget::PlayPause(new_pos));
    }
    Some(mapped)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_media_panel(
    pixmap: &mut Pixmap,
    snapshot: &MediaPanelSnapshot,
    scroll_offset: f32,
    hovered: Option<MediaTarget>,
    focused: Option<MediaTarget>,
    scale: f32,
    palette: &ThemePalette,
    viewport_cache: &mut Option<Pixmap>,
) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let layout = media_panel_layout(snapshot, scroll_offset);
    fill_rounded_rect(
        pixmap,
        0.0,
        0.0,
        layout.width * s,
        layout.height * s,
        12.0 * s,
        palette.popup_bg,
    );
    stroke_rounded_rect(
        pixmap,
        0.5 * s,
        0.5 * s,
        (layout.width - 1.0) * s,
        (layout.height - 1.0) * s,
        12.0 * s,
        1.0 * s,
        palette.popup_border,
    );

    // Başlık
    let subtitle = if snapshot.rows.is_empty() {
        "Etkin medya oynatıcısı yok".to_string()
    } else if snapshot.pip_count > 0 {
        format!(
            "{} oynatıcı · {} sekme · PiP açık",
            snapshot.rows.len(),
            snapshot.tab_count
        )
    } else {
        format!(
            "{} oynatıcı · {} sekme · {} etkin",
            snapshot.rows.len(),
            snapshot.tab_count,
            snapshot.playing_count
        )
    };
    draw_icon(
        pixmap,
        if snapshot.pip_count > 0 {
            "pip"
        } else {
            "media_player"
        },
        MEDIA_PANEL_PAD_X * s,
        14.0 * s,
        18.0 * s,
        palette.accent,
    );
    draw_ui_text(
        pixmap,
        "Medya kontrolleri",
        38.0 * s,
        9.0 * s,
        (layout.width - 84.0) * s,
        13.5 * s,
        palette.text_primary,
        TextAlign::Left,
    );
    let sub_fit = fit_text_exact(&subtitle, 10.5, layout.width - 84.0);
    draw_ui_text(
        pixmap,
        &sub_fit,
        38.0 * s,
        27.0 * s,
        (layout.width - 84.0) * s,
        10.5 * s,
        palette.text_secondary,
        TextAlign::Left,
    );

    let close_rect = layout
        .rect_of(MediaTarget::Close)
        .unwrap_or(NavRect::new(layout.width - 36.0, 12.0, 24.0, 24.0));
    let close_hov = hovered == Some(MediaTarget::Close);
    let close_foc = focused == Some(MediaTarget::Close);
    if close_hov || close_foc {
        fill_rounded_rect(
            pixmap,
            close_rect.x * s,
            close_rect.y * s,
            close_rect.w * s,
            close_rect.h * s,
            6.0 * s,
            palette.popup_hover_bg,
        );
    }
    if close_foc {
        stroke_rounded_rect(
            pixmap,
            close_rect.x * s,
            close_rect.y * s,
            close_rect.w * s,
            close_rect.h * s,
            6.0 * s,
            2.0 * s,
            palette.url_bar_focus_border,
        );
    }
    draw_icon(
        pixmap,
        "close",
        (close_rect.x + 5.0) * s,
        (close_rect.y + 5.0) * s,
        14.0 * s,
        palette.icon_default,
    );
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        MEDIA_HEADER_HEIGHT * s,
        layout.width * s,
        DIVIDER_H * s,
        palette.popup_border,
    );

    let mut ny = MEDIA_HEADER_HEIGHT + DIVIDER_H;
    if let Some(ref notice) = snapshot.notice {
        crate::render::fill_solid_rect(
            pixmap,
            0.0,
            ny * s,
            layout.width * s,
            MEDIA_NOTICE_HEIGHT * s,
            palette.accent_soft,
        );
        draw_icon(
            pixmap,
            "info",
            MEDIA_PANEL_PAD_X * s,
            (ny + 9.0) * s,
            14.0 * s,
            palette.accent,
        );
        let nfit = fit_text_exact(notice, 10.0, layout.width - 42.0);
        draw_ui_text(
            pixmap,
            &nfit,
            32.0 * s,
            (ny + 10.0) * s,
            (layout.width - 42.0) * s,
            10.0 * s,
            palette.text_primary,
            TextAlign::Left,
        );
        ny += MEDIA_NOTICE_HEIGHT;
    }

    if let Some(vp) = layout.viewport {
        if snapshot.rows.is_empty() {
            fill_rounded_rect(
                pixmap,
                vp.x * s,
                vp.y * s,
                vp.w * s,
                vp.h * s,
                10.0 * s,
                palette.popup_card_bg,
            );
            draw_icon(
                pixmap,
                "media_player",
                (vp.x + vp.w * 0.5 - 11.0) * s,
                (vp.y + 18.0) * s,
                22.0 * s,
                palette.icon_muted,
            );
            draw_ui_text(
                pixmap,
                "Şu anda oynatılan video veya ses yok",
                vp.x * s,
                (vp.y + 46.0) * s,
                vp.w * s,
                11.5 * s,
                palette.text_secondary,
                TextAlign::Center,
            );
            draw_ui_text(
                pixmap,
                "Oynatma başladığında kontroller burada görünür",
                vp.x * s,
                (vp.y + 64.0) * s,
                vp.w * s,
                10.0 * s,
                palette.icon_muted,
                TextAlign::Center,
            );
        } else {
            let vp_w_px = (vp.w * s).ceil().max(1.0) as u32;
            let vp_h_px = (vp.h * s).ceil().max(1.0) as u32;
            if viewport_cache
                .as_ref()
                .is_none_or(|p| p.width() != vp_w_px || p.height() != vp_h_px)
            {
                *viewport_cache = Pixmap::new(vp_w_px, vp_h_px);
            }
            let has_vp_buf = viewport_cache.is_some();
            if let Some(ref mut vp_pm) = viewport_cache {
                vp_pm.fill(tiny_skia::Color::TRANSPARENT);
            }
            let ox = if has_vp_buf { vp.x } else { 0.0 };
            let oy = if has_vp_buf { vp.y } else { 0.0 };
            let target_pm = viewport_cache.as_mut().unwrap_or(pixmap);

            for (pos, row) in snapshot.rows.iter().enumerate() {
                let row_y = vp.y + media_row_y_in_content(pos) - layout.scroll_offset;
                if row_y + MEDIA_ROW_HEIGHT < vp.y || row_y > vp.bottom() {
                    continue;
                }
                let row_rect = NavRect::new(vp.x - ox, row_y - oy, vp.w, MEDIA_ROW_HEIGHT);
                let row_selected = row.is_selected;
                let row_focused = focused == Some(MediaTarget::Select(pos));
                let row_hovered = hovered == Some(MediaTarget::Select(pos));
                let card_bg = if row_selected || row_hovered {
                    palette.popup_card_bg
                } else {
                    palette.toolbar_bg
                };
                fill_rounded_rect(
                    target_pm,
                    row_rect.x * s,
                    row_rect.y * s,
                    row_rect.w * s,
                    row_rect.h * s,
                    10.0 * s,
                    card_bg,
                );
                let border = if row_focused {
                    palette.url_bar_focus_border
                } else if row_selected {
                    palette.accent
                } else {
                    palette.popup_border
                };
                stroke_rounded_rect(
                    target_pm,
                    row_rect.x * s,
                    row_rect.y * s,
                    row_rect.w * s,
                    row_rect.h * s,
                    10.0 * s,
                    (if row_focused { 2.0 } else { 1.0 }) * s,
                    border,
                );

                // Tür simgesi rozeti
                fill_rounded_rect(
                    target_pm,
                    (row_rect.x + 10.0) * s,
                    (row_rect.y + 10.0) * s,
                    28.0 * s,
                    28.0 * s,
                    8.0 * s,
                    if row.playing || row.pip_active {
                        palette.accent_soft
                    } else {
                        palette.popup_hover_bg
                    },
                );
                draw_icon(
                    target_pm,
                    if row.pip_active {
                        "pip"
                    } else {
                        row.kind.icon_name()
                    },
                    (row_rect.x + 16.0) * s,
                    (row_rect.y + 16.0) * s,
                    16.0 * s,
                    if row.playing || row.pip_active {
                        palette.accent
                    } else {
                        palette.icon_muted
                    },
                );

                let tag_text = if row.is_incognito {
                    Some("Gizli")
                } else if row.is_active_tab {
                    Some("Etkin sekme")
                } else if row_selected && snapshot.rows.len() > 1 {
                    Some("Seçili")
                } else {
                    None
                };
                let tag_reserve = if tag_text.is_some() { 76.0 } else { 0.0 };
                let title_w = (row_rect.w - 58.0 - tag_reserve).max(80.0);
                let title_fit = fit_text_exact(&row.title, 12.0, title_w);
                draw_ui_text(
                    target_pm,
                    &title_fit,
                    (row_rect.x + 46.0) * s,
                    (row_rect.y + 9.0) * s,
                    title_w * s,
                    12.0 * s,
                    palette.text_primary,
                    TextAlign::Left,
                );
                if let Some(tag) = tag_text {
                    let tw = 68.0;
                    let tx = row_rect.right() - 10.0 - tw;
                    fill_rounded_rect(
                        target_pm,
                        tx * s,
                        (row_rect.y + 9.0) * s,
                        tw * s,
                        16.0 * s,
                        8.0 * s,
                        palette.popup_hover_bg,
                    );
                    draw_ui_text(
                        target_pm,
                        tag,
                        tx * s,
                        (row_rect.y + 12.0) * s,
                        tw * s,
                        9.0 * s,
                        palette.text_secondary,
                        TextAlign::Center,
                    );
                }

                let sub_w = row_rect.w - 58.0;
                let sub_fit = fit_text_exact(&row.subtitle, 10.0, sub_w);
                draw_ui_text(
                    target_pm,
                    &sub_fit,
                    (row_rect.x + 46.0) * s,
                    (row_rect.y + 27.0) * s,
                    sub_w * s,
                    10.0 * s,
                    palette.text_secondary,
                    TextAlign::Left,
                );

                // Eylem düğmeleri (yerleşim ile birebir aynı hesap)
                let btn_y = row_rect.bottom() - 8.0 - ACTION_BTN_H;
                let mut bx = row_rect.x + 10.0;
                let inner_w = row_rect.w - 20.0;
                let show_pip = row.pip_supported;
                let (return_w, play_w, mute_w, pip_w) = media_action_widths(inner_w, show_pip);

                let ret_rect = NavRect::new(bx, btn_y, return_w, ACTION_BTN_H);
                draw_media_action_button(
                    target_pm,
                    ret_rect,
                    "open_in_new",
                    "Sekmeye dön",
                    false,
                    hovered == Some(MediaTarget::Return(pos)),
                    focused == Some(MediaTarget::Return(pos)),
                    s,
                    palette,
                );
                bx += return_w + ACTION_BTN_GAP;

                let play_rect = NavRect::new(bx, btn_y, play_w, ACTION_BTN_H);
                draw_media_action_button(
                    target_pm,
                    play_rect,
                    if row.playing { "pause" } else { "play_arrow" },
                    if row.playing { "Duraklat" } else { "Oynat" },
                    row.playing,
                    hovered == Some(MediaTarget::PlayPause(pos)),
                    focused == Some(MediaTarget::PlayPause(pos)),
                    s,
                    palette,
                );
                bx += play_w + ACTION_BTN_GAP;

                let mute_rect = NavRect::new(bx, btn_y, mute_w, ACTION_BTN_H);
                draw_media_action_button(
                    target_pm,
                    mute_rect,
                    if row.muted { "volume_off" } else { "volume_up" },
                    if row.muted { "Sesi aç" } else { "Sessize al" },
                    row.muted,
                    hovered == Some(MediaTarget::Mute(pos)),
                    focused == Some(MediaTarget::Mute(pos)),
                    s,
                    palette,
                );
                bx += mute_w + ACTION_BTN_GAP;

                if show_pip {
                    let pip_rect = NavRect::new(bx, btn_y, pip_w, ACTION_BTN_H);
                    draw_media_action_button(
                        target_pm,
                        pip_rect,
                        if row.pip_active { "pip_exit" } else { "pip" },
                        if row.pip_active { "PiP kapat" } else { "PiP" },
                        row.pip_active,
                        hovered == Some(MediaTarget::Pip(pos)),
                        focused == Some(MediaTarget::Pip(pos)),
                        s,
                        palette,
                    );
                }
            }
            if let Some(ref vp_pm) = viewport_cache {
                let paint = tiny_skia::PixmapPaint::default();
                pixmap.draw_pixmap(
                    (vp.x * s).round() as i32,
                    (vp.y * s).round() as i32,
                    vp_pm.as_ref(),
                    &paint,
                    tiny_skia::Transform::identity(),
                    None,
                );
            }
            if layout.max_scroll > 0.5 {
                let ratio = (vp.h / (vp.h + layout.max_scroll)).clamp(0.15, 1.0);
                let thumb_h = (vp.h * ratio).max(24.0);
                let thumb_y = vp.y + (vp.h - thumb_h) * (layout.scroll_offset / layout.max_scroll);
                fill_rounded_rect(
                    pixmap,
                    (layout.width - 7.0) * s,
                    thumb_y * s,
                    3.0 * s,
                    thumb_h * s,
                    1.5 * s,
                    palette.icon_muted,
                );
            }
        }
    }

    let footer_y = layout.height - MEDIA_FOOTER_HEIGHT;
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        (footer_y - DIVIDER_H) * s,
        layout.width * s,
        DIVIDER_H * s,
        palette.popup_border,
    );
    let _ = ny;
    let footer_text = if snapshot.rows.len() > 1 {
        "Ok tuşları: gezin · Enter: uygula · Esc: kapat"
    } else {
        "Enter: uygula · Esc: kapat"
    };
    draw_ui_text(
        pixmap,
        footer_text,
        MEDIA_PANEL_PAD_X * s,
        (footer_y + 11.0) * s,
        (layout.width - MEDIA_PANEL_PAD_X * 2.0) * s,
        10.0 * s,
        palette.text_secondary,
        TextAlign::Left,
    );
}

/// Tamamen olay tabanlı (sürekli zamanlayıcısız) medya takip ve kontrol betiği.
/// Yalnızca top-level http/https belgelerde çalışır; sayfa kaynaklı betik yürütmez.
pub fn media_controls_script() -> &'static str {
    r#"
(function () {
  if (window.__oxiMediaControlsInstalled) return;
  if (window.top !== window) return;
  var href = '';
  try { href = String(location.href || ''); } catch (_) {}
  if (href.indexOf('http://') !== 0 && href.indexOf('https://') !== 0) return;
  window.__oxiMediaControlsInstalled = true;

  var MAX_MEDIA = 16;
  function makeDocId() {
    return 'd_' + Math.random().toString(36).slice(2, 10) + '_' + Date.now().toString(36);
  }
  var docId = makeDocId();
  var nextMediaNum = 1;
  var ids = new WeakMap();
  var lastVolume = new WeakMap();
  var tracked = new Map();
  var lastSent = new Map();
  var seq = 0;
  var removeObserver = null;
  var observerActive = false;

  function cleanText(s) {
    if (!s) return '';
    return String(s).replace(/[\u0000-\u001F\u007F]+/g, ' ').replace(/\s+/g, ' ').trim().slice(0, 80);
  }
  function isElementActive(el) {
    return !!el && ((!el.paused && !el.ended) || isPipActive(el));
  }
  function rememberVolume(el) {
    try {
      if (el && typeof el.volume === 'number' && el.volume > 0) {
        lastVolume.set(el, el.volume);
      }
    } catch (_) {}
  }
  function mediaTitle(el) {
    var ms = null;
    try { ms = navigator.mediaSession && navigator.mediaSession.metadata; } catch (_) {}
    if (ms && ms.title) return cleanText(ms.title);
    var attr = (el && (el.getAttribute('title') || el.getAttribute('aria-label'))) || '';
    if (attr) return cleanText(attr);
    return cleanText(document.title || '');
  }
  function evictOldestPaused() {
    var candidateId = null;
    var candidateEl = null;
    tracked.forEach(function (el, id) {
      if (candidateId !== null) return;
      if (!el || !el.isConnected || !isElementActive(el)) {
        candidateId = id;
        candidateEl = el;
      }
    });
    if (candidateId === null) return false;
    if (candidateEl) ids.delete(candidateEl);
    reportRemoval(candidateId);
    return true;
  }
  function touchTracked(id, el) {
    tracked.delete(id);
    tracked.set(id, el);
  }
  function ensureId(el) {
    var existing = ids.get(el);
    if (existing) {
      if (!tracked.has(existing)) {
        if (tracked.size >= MAX_MEDIA && !evictOldestPaused()) return null;
        tracked.set(existing, el);
      } else {
        touchTracked(existing, el);
      }
      syncObserver();
      return existing;
    }
    if (tracked.size >= MAX_MEDIA && !evictOldestPaused()) return null;
    var id = 'm_' + (nextMediaNum++);
    ids.set(el, id);
    tracked.set(id, el);
    syncObserver();
    return id;
  }
  function isPipSupported(el) {
    if (!el || el.tagName !== 'VIDEO') return false;
    try {
      return !!document.pictureInPictureEnabled && !el.disablePictureInPicture && typeof el.requestPictureInPicture === 'function';
    } catch (_) {
      return false;
    }
  }
  function isPipActive(el) {
    try { return document.pictureInPictureElement === el; } catch (_) { return false; }
  }
  function postRaw(obj) {
    try {
      window.ipc.postMessage(JSON.stringify(obj));
    } catch (_) {}
  }
  function postResult(targetDocId, mediaId, action, ok, reason) {
    postRaw({
      kind: 'media-action-result',
      doc_id: targetDocId || docId,
      media_id: mediaId || '',
      action: action || '',
      ok: !!ok,
      reason: reason || ''
    });
  }
  function hasActiveTracked() {
    var active = false;
    tracked.forEach(function (el) {
      if (!active && isElementActive(el)) active = true;
    });
    return active;
  }
  function disconnectObserver() {
    if (removeObserver && observerActive) {
      removeObserver.disconnect();
      observerActive = false;
    }
  }
  function syncObserver() {
    if (typeof MutationObserver === 'undefined') return;
    if (!hasActiveTracked()) {
      disconnectObserver();
      return;
    }
    if (!removeObserver) {
      removeObserver = new MutationObserver(function (mutations) {
        if (!hasActiveTracked()) {
          disconnectObserver();
          return;
        }
        var sawRemoval = false;
        for (var i = 0; i < mutations.length; i++) {
          if (mutations[i].removedNodes && mutations[i].removedNodes.length) {
            sawRemoval = true;
            break;
          }
        }
        if (!sawRemoval) return;
        tracked.forEach(function (el, id) {
          if (!el || !el.isConnected) {
            if (el) ids.delete(el);
            reportRemoval(id);
          }
        });
      });
    }
    if (!observerActive && document.documentElement) {
      removeObserver.observe(document.documentElement, { childList: true, subtree: true });
      observerActive = true;
    }
  }
  function reportRemoval(id) {
    var el = tracked.get(id);
    if (el) ids.delete(el);
    tracked.delete(id);
    lastSent.delete(id);
    seq += 1;
    postRaw({
      kind: 'media-state',
      doc_id: docId,
      media_id: id,
      seq: seq,
      event: 'remove'
    });
    syncObserver();
  }
  function reportElement(el, forceRemove) {
    if (!el || (el.tagName !== 'VIDEO' && el.tagName !== 'AUDIO')) return;
    rememberVolume(el);
    var existing = ids.get(el);
    var pipActive = isPipActive(el);
    if (forceRemove && !pipActive) {
      if (existing) reportRemoval(existing);
      return;
    }
    var playing = !el.paused && !el.ended;
    if (!existing && !playing && !pipActive) return;
    if (existing && !tracked.has(existing) && !playing && !pipActive) return;
    var id = (playing || pipActive) ? ensureId(el) : existing;
    if (!id) return;
    if (playing || pipActive) touchTracked(id, el);
    syncObserver();
    var mediaKind = el.tagName === 'VIDEO' ? 'video' : 'audio';
    var muted = !!el.muted || el.volume === 0;
    var pipSupported = isPipSupported(el);
    var title = mediaTitle(el);
    var sig = mediaKind + '|' + (playing ? 1 : 0) + '|' + (muted ? 1 : 0) + '|' + (pipActive ? 1 : 0) + '|' + (pipSupported ? 1 : 0) + '|' + title;
    if (lastSent.get(id) === sig) return;
    lastSent.set(id, sig);
    seq += 1;
    postRaw({
      kind: 'media-state',
      doc_id: docId,
      media_id: id,
      seq: seq,
      event: 'update',
      media_kind: mediaKind,
      playing: playing,
      muted: muted,
      pip: pipActive,
      pip_supported: pipSupported,
      title: title
    });
  }
  function mapErrorReason(err) {
    var name = err && err.name ? String(err.name) : '';
    if (name === 'NotAllowedError') return 'user-activation';
    if (name === 'NotSupportedError') return 'unsupported';
    if (name === 'InvalidStateError') return 'invalid-state';
    return 'failed';
  }
  window.__oxiMediaAction = function (targetDocId, targetMediaId, action) {
    if (targetDocId !== docId) {
      postResult(targetDocId, targetMediaId, action, false, 'not-found');
      return;
    }
    var el = tracked.get(targetMediaId);
    if (!el || !el.isConnected) {
      if (tracked.has(targetMediaId)) reportRemoval(targetMediaId);
      postResult(targetDocId, targetMediaId, action, false, 'not-found');
      return;
    }
    try {
      if (action === 'toggle-play') {
        if (el.paused || el.ended) {
          var playPromise = el.play();
          if (playPromise && typeof playPromise.then === 'function') {
            playPromise.then(function () {
              reportElement(el, false);
              postResult(docId, targetMediaId, action, true, '');
            }, function (err) {
              reportElement(el, false);
              postResult(docId, targetMediaId, action, false, mapErrorReason(err));
            });
          } else {
            reportElement(el, false);
            postResult(docId, targetMediaId, action, true, '');
          }
        } else {
          el.pause();
          reportElement(el, false);
          postResult(docId, targetMediaId, action, true, '');
        }
        return;
      }
      if (action === 'mute' || action === 'unmute') {
        var nextMuted = action === 'mute';
        if (nextMuted) {
          rememberVolume(el);
        }
        el.muted = nextMuted;
        if (!nextMuted && el.volume === 0) {
          var prevVol = lastVolume.get(el);
          el.volume = (prevVol && prevVol > 0) ? prevVol : 1;
        }
        if (document.__oxiMutedMedia) {
          if (nextMuted) document.__oxiMutedMedia.add(el);
          else document.__oxiMutedMedia.delete(el);
        }
        reportElement(el, false);
        postResult(docId, targetMediaId, action, true, '');
        return;
      }
      if (action === 'toggle-pip') {
        if (isPipActive(el)) {
          var exitPromise = document.exitPictureInPicture();
          if (exitPromise && typeof exitPromise.then === 'function') {
            exitPromise.then(function () {
              reportElement(el, false);
              postResult(docId, targetMediaId, action, true, '');
            }, function (err) {
              reportElement(el, false);
              postResult(docId, targetMediaId, action, false, mapErrorReason(err));
            });
          } else {
            reportElement(el, false);
            postResult(docId, targetMediaId, action, true, '');
          }
          return;
        }
        if (!isPipSupported(el)) {
          postResult(docId, targetMediaId, action, false, 'unsupported');
          return;
        }
        var pipPromise = el.requestPictureInPicture();
        if (pipPromise && typeof pipPromise.then === 'function') {
          pipPromise.then(function () {
            reportElement(el, false);
            postResult(docId, targetMediaId, action, true, '');
          }, function (err) {
            reportElement(el, false);
            postResult(docId, targetMediaId, action, false, mapErrorReason(err));
          });
        } else {
          reportElement(el, false);
          postResult(docId, targetMediaId, action, true, '');
        }
        return;
      }
      postResult(docId, targetMediaId, action, false, 'unsupported');
    } catch (err) {
      postResult(docId, targetMediaId, action, false, mapErrorReason(err));
    }
  };
  function onMediaEvent(e) {
    reportElement(e && e.target, false);
  }
  function onMediaEnd(e) {
    var el = e && e.target;
    reportElement(el, !isPipActive(el));
  }
  document.addEventListener('play', onMediaEvent, true);
  document.addEventListener('playing', onMediaEvent, true);
  document.addEventListener('pause', onMediaEvent, true);
  document.addEventListener('volumechange', onMediaEvent, true);
  document.addEventListener('loadedmetadata', onMediaEvent, true);
  document.addEventListener('enterpictureinpicture', onMediaEvent, true);
  document.addEventListener('leavepictureinpicture', onMediaEvent, true);
  document.addEventListener('ended', onMediaEnd, true);
  document.addEventListener('emptied', onMediaEnd, true);
  document.addEventListener('abort', onMediaEnd, true);
  window.addEventListener('pagehide', function () {
    tracked.clear();
    lastSent.clear();
    disconnectObserver();
    seq += 1;
    postRaw({ kind: 'media-state', doc_id: docId, media_id: '', seq: seq, event: 'pagehide' });
  });
  window.addEventListener('pageshow', function (e) {
    if (!e || !e.persisted) return;
    docId = makeDocId();
    seq = 0;
    ids = new WeakMap();
    tracked.clear();
    lastSent.clear();
    var els = document.querySelectorAll ? document.querySelectorAll('video, audio') : [];
    for (var i = 0; i < els.length; i++) {
      if (isElementActive(els[i])) reportElement(els[i], false);
    }
    syncObserver();
  });
})();
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_event(
        tab_id: u32,
        doc_id: &str,
        media_id: &str,
        seq: u64,
        event: MediaEventKind,
        kind: MediaKind,
        playing: bool,
        muted: bool,
        pip_active: bool,
        pip_supported: bool,
    ) -> MediaIpcEvent {
        MediaIpcEvent {
            tab_id,
            doc_id: doc_id.to_string(),
            media_id: media_id.to_string(),
            seq,
            event,
            kind,
            playing,
            muted,
            pip_active,
            pip_supported,
            title: format!("Örnek {media_id}"),
        }
    }

    #[test]
    fn validates_ids_and_prevents_script_injection() {
        assert!(is_valid_media_token("d_abc123-XYZ"));
        assert!(!is_valid_media_token(""));
        assert!(!is_valid_media_token("m' + alert(1) + '"));
        assert!(!is_valid_media_token("a".repeat(MAX_ID_LEN + 1).as_str()));
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::TogglePlay)
            .unwrap()
            .contains("window.__oxiMediaAction('d_1','m_1','toggle-play')"));
        assert!(build_media_action_script("d_1');evil();//", "m_1", MediaCommand::SetMuted(true)).is_none());
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SetMuted(false))
            .unwrap()
            .contains("window.__oxiMediaAction('d_1','m_1','unmute')"));
        assert!(build_media_action_script("d_1", "m_1\"bad", MediaCommand::TogglePip).is_none());
        assert_eq!(sanitize_media_text(Some("Merhaba\n\x07  dünya"), 20), "Merhaba dünya");
    }

    #[test]
    fn pending_queue_is_bounded_coalesces_and_prioritizes_cleanup() {
        let mut q = PendingMediaQueue::default();
        assert!(q.push(mk_event(1, "d1", "m1", 1, MediaEventKind::Update, MediaKind::Video, true, false, false, true)));
        assert!(q.push(mk_event(1, "d1", "m1", 2, MediaEventKind::Update, MediaKind::Video, false, true, false, true)));
        assert_eq!(q.len(), 1);
        assert!(!q.push(mk_event(1, "d1", "m1", 1, MediaEventKind::Update, MediaKind::Video, true, false, false, true)));

        for i in 2..=MAX_PENDING_MEDIA_EVENTS + 10 {
            let _ = q.push(mk_event(
                i as u32,
                "d1",
                "m1",
                1,
                MediaEventKind::Update,
                MediaKind::Video,
                true,
                false,
                false,
                true,
            ));
        }
        assert_eq!(q.len(), MAX_PENDING_MEDIA_EVENTS);
        // Remove event replaces a non-cleanup entry instead of getting dropped.
        assert!(q.push(mk_event(999, "d9", "m9", 2, MediaEventKind::Remove, MediaKind::Video, false, false, false, false)));
        assert_eq!(q.len(), MAX_PENDING_MEDIA_EVENTS);
        let drained = q.drain();
        assert!(drained.iter().any(|e| e.tab_id == 999 && e.event == MediaEventKind::Remove));
    }

    #[test]
    fn registry_protects_muted_video_pip_and_audio_and_cleans_stale_docs() {
        let mut reg = MediaRegistry::default();
        let t0 = Instant::now();
        // Sessiz oynayan video da uyku korumasında olmalı.
        assert!(reg.apply_event(
            mk_event(1, "d1", "v1", 1, MediaEventKind::Update, MediaKind::Video, true, true, false, true),
            false,
            t0,
        ));
        assert!(reg.is_tab_protected(1));
        assert_eq!(reg.protected_tab_ids(), vec![1]);
        // Eski seq yoksayılır.
        assert!(!reg.apply_event(
            mk_event(1, "d1", "v1", 1, MediaEventKind::Remove, MediaKind::Video, false, true, false, true),
            false,
            t0,
        ));
        assert!(reg.is_tab_protected(1));
        // Panel kapalıyken duraklatma kaydı ve korumayı hemen temizler.
        assert!(reg.apply_event(
            mk_event(1, "d1", "v1", 2, MediaEventKind::Update, MediaKind::Video, false, true, false, true),
            false,
            t0,
        ));
        assert!(!reg.is_tab_protected(1));
        assert_eq!(reg.count_for_tab(1), 0);

        // PiP açıkken duraklatılsa bile sekme korunur.
        assert!(reg.apply_event(
            mk_event(2, "d2", "v2", 1, MediaEventKind::Update, MediaKind::Video, false, false, true, true),
            false,
            t0,
        ));
        assert!(reg.is_tab_protected(2));
        assert!(reg.has_pip());

        // Gezinme / sıfırlama mevcut belgeyi emekli eder; geç gelen eski doc_id reddedilir.
        assert!(reg.reset_tab(2));
        assert!(!reg.is_tab_protected(2));
        assert!(!reg.apply_event(
            mk_event(2, "d2", "v2", 99, MediaEventKind::Update, MediaKind::Video, true, false, false, true),
            false,
            t0,
        ));
        // Yeni belge (d3) temiz kabul edilir.
        assert!(reg.apply_event(
            mk_event(2, "d3", "a1", 1, MediaEventKind::Update, MediaKind::Audio, true, false, false, false),
            false,
            t0,
        ));
        assert!(reg.is_tab_protected(2));
        // Sekme kapanışı her şeyi siler.
        assert!(reg.clear_tab(2));
        assert!(!reg.is_tab_protected(2));
    }

    #[test]
    fn panel_hides_pip_when_unsupported_and_aligns_hit_test_and_focus() {
        let mut reg = MediaRegistry::default();
        let now = Instant::now();
        reg.apply_event(
            mk_event(1, "d1", "v1", 1, MediaEventKind::Update, MediaKind::Video, true, false, false, true),
            true,
            now,
        );
        reg.apply_event(
            mk_event(2, "d2", "a1", 1, MediaEventKind::Update, MediaKind::Audio, true, true, false, true),
            true,
            now,
        );
        let snap = reg.build_snapshot(Some(1), Some(media_action_failure_message_tr("toggle-pip", "user-activation")), |id| {
            Some(MediaTabMeta {
                title: format!("Sekme {id}"),
                host: format!("site{id}.example"),
                incognito: id == 2,
                tab_muted: false,
            })
        });
        assert_eq!(snap.rows.len(), 2);
        let video_row = snap.rows.iter().find(|r| r.kind == MediaKind::Video).unwrap();
        let audio_row = snap.rows.iter().find(|r| r.kind == MediaKind::Audio).unwrap();
        assert!(video_row.pip_supported);
        assert!(!audio_row.pip_supported, "Ses oynatıcısında PiP gizlenmeli");
        assert!(audio_row.is_incognito);

        let layout = media_panel_layout(&snap, 0.0);
        for item in &layout.items {
            if !matches!(item.target, MediaTarget::Select(_)) {
                assert_eq!(
                    layout.hit_test(item.rect.x + item.rect.w * 0.5, item.rect.y + item.rect.h * 0.5),
                    Some(item.target)
                );
            }
        }
        assert!(!layout.focus_targets.contains(&MediaTarget::Pip(1)));
        assert!(layout.focus_targets.contains(&MediaTarget::Pip(0)));
        assert_eq!(layout.step_focus(Some(MediaTarget::Close), true), layout.focus_targets.first().copied());

        let mut vp_cache = None;
        for palette in [ThemePalette::light(), ThemePalette::dark()] {
            let mut pm = Pixmap::new(layout.width.ceil() as u32, layout.height.ceil() as u32).unwrap();
            draw_media_panel(&mut pm, &snap, 0.0, None, initial_media_focus_target(&snap), 1.0, &palette, &mut vp_cache);
            assert!(pm.pixels().iter().any(|p| p.alpha() > 0));
        }
        // Yeniden sıralama sonrası odak aynı oynatıcı kimliğinde kalır.
        let mut reordered = snap.clone();
        reordered.rows.reverse();
        assert_eq!(
            remap_media_target(&snap, &reordered, MediaTarget::PlayPause(0)),
            Some(MediaTarget::PlayPause(1))
        );
        assert_eq!(
            remap_media_target(&snap, &reordered, MediaTarget::Close),
            Some(MediaTarget::Close)
        );
        // Kayıtlı oynatıcı yokken araç çubuğu medya düğmesi gösterilmez.
        assert!(!MediaRegistry::default().has_toolbar_media());
        assert!(reg.has_toolbar_media());
    }

    #[test]
    fn fragment_navigation_distinguishes_same_url_reload_from_hash_jump() {
        assert!(is_fragment_only_navigation(
            "https://example.org/watch",
            "https://example.org/watch#comments"
        ));
        assert!(is_fragment_only_navigation(
            "https://example.org/watch#a",
            "https://example.org/watch#b"
        ));
        assert!(!is_fragment_only_navigation(
            "https://example.org/watch",
            "https://example.org/watch"
        ));
        assert!(!is_fragment_only_navigation(
            "https://example.org/watch#a",
            "https://example.org/watch#a"
        ));
        assert!(is_same_document_url(
            "https://example.org/watch",
            "https://example.org/watch"
        ));
        assert!(is_same_document_url(
            "https://example.org/watch",
            "https://example.org/watch#t=10"
        ));
    }

    #[test]
    fn media_script_is_event_driven_and_bounded() {
        let js = media_controls_script();
        assert!(!js.contains("setInterval"));
        assert!(js.contains("MAX_MEDIA = 16"));
        assert!(js.contains("enterpictureinpicture"));
        assert!(js.contains("leavepictureinpicture"));
        assert!(js.contains("pagehide"));
        assert!(js.contains("pageshow"));
        assert!(js.contains("e.persisted"));
        assert!(js.contains("evictOldestPaused"));
        assert!(js.contains("hasActiveTracked"));
        assert!(js.contains("postResult(targetDocId, targetMediaId, action, false, 'not-found')"));
        assert!(js.contains("reportElement(el, !isPipActive(el))"));
        assert!(js.contains("el.volume === 0"));
        assert!(js.contains("user-activation"));
        assert!(js.contains("window.__oxiMediaAction"));
    }

    #[test]
    fn honest_turkish_error_messages_explain_pip_and_play_fallback() {
        assert!(media_action_failure_message_tr("toggle-pip", "user-activation").contains("tıklama"));
        assert!(media_action_failure_message_tr("toggle-play", "user-activation").contains("tıklama"));
        assert!(media_action_failure_message_tr("toggle-pip", "unsupported").contains("desteklemiyor"));
        assert!(media_action_failure_message_tr("toggle-pip", "not-found").contains("güncellendi"));
    }
}
