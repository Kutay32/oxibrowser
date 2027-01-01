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
pub const MAX_PENDING_MEDIA_POSITIONS: usize = 16;
pub const MAX_PENDING_MEDIA_RESULTS: usize = 32;
pub const MAX_MEDIA_PER_TAB: usize = 8;
pub const MAX_TOTAL_MEDIA_ENTRIES: usize = 64;
pub const MAX_RETIRED_DOCS_PER_TAB: usize = 16;
pub const MAX_ID_LEN: usize = 48;
pub const MAX_TITLE_CHARS: usize = 80;
pub const MAX_ARTIST_CHARS: usize = 64;

pub const MEDIA_SEEK_STEP_MS: i64 = 10_000;
pub const MEDIA_MIN_VOLUME_PCT: u8 = 0;
pub const MEDIA_MAX_VOLUME_PCT: u8 = 100;
pub const MEDIA_VOLUME_STEP_PCT: u8 = 10;
pub const MEDIA_MIN_RATE_BPS: u16 = 75;
pub const MEDIA_MAX_RATE_BPS: u16 = 200;
pub const MEDIA_RATE_STEP_BPS: u16 = 25;
pub const MEDIA_ALLOWED_RATES_BPS: [u16; 6] = [75, 100, 125, 150, 175, 200];
pub const MEDIA_MAX_DURATION_MS: u64 = 360 * 24 * 60 * 60 * 1000;
pub const MEDIA_MAX_POSITION_MS: u64 = MEDIA_MAX_DURATION_MS;
pub const MEDIA_MAX_SEEKABLE_RANGES: usize = 8;
pub const MEDIA_POSITION_INTERVAL_MS: u64 = 500;
pub const MEDIA_POSITION_SUB_TTL_MS: u64 = 4_000;
pub const MEDIA_POSITION_RENEW_MS: u64 = 1_500;
pub const MEDIA_POSITION_REBIND_MIN_MS: u64 = 250;

pub const MEDIA_PANEL_WIDTH: f32 = 418.0;
pub const MEDIA_HEADER_HEIGHT: f32 = 48.0;
pub const MEDIA_NOTICE_HEIGHT: f32 = 32.0;
pub const MEDIA_FOOTER_HEIGHT: f32 = 34.0;
pub const MEDIA_PANEL_PAD_X: f32 = 12.0;
pub const MEDIA_ROW_HEIGHT: f32 = 88.0;
pub const MEDIA_ROW_SELECTED_EXTRA_NO_TIMELINE: f32 = 36.0;
pub const MEDIA_ROW_SELECTED_EXTRA_TIMELINE: f32 = 70.0;
pub const MEDIA_ROW_GAP: f32 = 6.0;
pub const MEDIA_MAX_VISIBLE_ROWS: usize = 4;
pub const MEDIA_EMPTY_HEIGHT: f32 = 86.0;
const CLOSE_BTN_SIZE: f32 = 24.0;
const ACTION_BTN_H: f32 = 30.0;
const ACTION_BTN_GAP: f32 = 6.0;
const TRANSPORT_BTN_H: f32 = 26.0;
const TIMELINE_ROW_H: f32 = 28.0;
const DIVIDER_H: f32 = 1.0;

/// Ortam değişkeninden Faz 48 temel kontrol moduna dönüş bayrağını ayrıştırır.
pub fn parse_legacy_controls_flag(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes" | "basic" | "legacy")
    )
}

/// Faz 48 temel kontrollerine dönüş istenip istenmediğini denetler.
pub fn media_legacy_controls_requested() -> bool {
    let legacy = std::env::var("OXI_MEDIA_LEGACY_CONTROLS").ok();
    if parse_legacy_controls_flag(legacy.as_deref()) {
        return true;
    }
    let mode = std::env::var("OXI_MEDIA_CONTROLS_MODE").ok();
    parse_legacy_controls_flag(mode.as_deref())
}

/// Konum IPC güncellemelerinin performans ayrıştırması için açık olup olmadığını hesaplar.
pub fn parse_position_updates_enabled(legacy_controls: bool, disable_flag: Option<&str>) -> bool {
    if legacy_controls {
        return false;
    }
    !matches!(
        disable_flag.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes")
    )
}

pub fn media_position_updates_requested(legacy_controls: bool) -> bool {
    let flag = std::env::var("OXI_MEDIA_DISABLE_POSITION_IPC").ok();
    parse_position_updates_enabled(legacy_controls, flag.as_deref())
}

/// Aranabilir zaman aralığı (tamsayı milisaniye, `start_ms < end_ms`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SeekableRangeMs {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Aranabilir aralıkları doğrulayıp sıralar, örtüşenleri birleştirir ve üst sınırla kırpar.
pub fn normalize_seekable_ranges(
    raw: &[SeekableRangeMs],
    duration_ms: Option<u64>,
) -> Vec<SeekableRangeMs> {
    let cap = duration_ms.filter(|&d| d > 0 && d <= MEDIA_MAX_DURATION_MS);
    let mut valid: Vec<SeekableRangeMs> = raw
        .iter()
        .filter_map(|r| {
            if r.start_ms > MEDIA_MAX_POSITION_MS || r.end_ms > MEDIA_MAX_POSITION_MS {
                return None;
            }
            let end = cap.map_or(r.end_ms, |d| r.end_ms.min(d));
            if end <= r.start_ms {
                return None;
            }
            Some(SeekableRangeMs {
                start_ms: r.start_ms,
                end_ms: end,
            })
        })
        .collect();
    if valid.is_empty() {
        return valid;
    }
    valid.sort_by_key(|r| (r.start_ms, r.end_ms));
    let mut merged: Vec<SeekableRangeMs> = Vec::with_capacity(valid.len().min(MEDIA_MAX_SEEKABLE_RANGES));
    for r in valid {
        if let Some(last) = merged.last_mut() {
            if r.start_ms <= last.end_ms {
                last.end_ms = last.end_ms.max(r.end_ms);
                continue;
            }
        }
        merged.push(r);
    }
    if merged.len() > MEDIA_MAX_SEEKABLE_RANGES {
        merged.truncate(MEDIA_MAX_SEEKABLE_RANGES);
    }
    merged
}

/// Mutlak hedef konumu geçerli aranabilir aralıklarla sınırlar (boşlukta en yakın sınıra oturur).
pub fn clamp_absolute_seek_ms(
    target_ms: u64,
    ranges: &[SeekableRangeMs],
    duration_ms: Option<u64>,
) -> Option<u64> {
    if target_ms > MEDIA_MAX_POSITION_MS {
        return None;
    }
    let norm = normalize_seekable_ranges(ranges, duration_ms);
    if norm.is_empty() {
        return None;
    }
    if target_ms < norm[0].start_ms {
        return Some(norm[0].start_ms);
    }
    let last = norm[norm.len() - 1];
    if target_ms > last.end_ms {
        return Some(last.end_ms);
    }
    for i in 0..norm.len() {
        let r = norm[i];
        if target_ms >= r.start_ms && target_ms <= r.end_ms {
            return Some(target_ms);
        }
        if let Some(next) = norm.get(i + 1) {
            if target_ms > r.end_ms && target_ms < next.start_ms {
                let d_prev = target_ms - r.end_ms;
                let d_next = next.start_ms - target_ms;
                return Some(if d_prev <= d_next {
                    r.end_ms
                } else {
                    next.start_ms
                });
            }
        }
    }
    Some(last.end_ms)
}

/// Göreli aramayı geçerli aranabilir aralıklarla sınırlar; boşlukta takılı kalmayı önler.
pub fn clamp_relative_seek_ms(
    current_ms: u64,
    delta_ms: i64,
    ranges: &[SeekableRangeMs],
    duration_ms: Option<u64>,
) -> Option<u64> {
    if delta_ms == 0 {
        return clamp_absolute_seek_ms(current_ms, ranges, duration_ms);
    }
    let norm = normalize_seekable_ranges(ranges, duration_ms);
    if norm.is_empty() {
        return None;
    }
    let raw = (current_ms as i128 + delta_ms as i128)
        .clamp(0, MEDIA_MAX_POSITION_MS as i128) as u64;
    if raw < norm[0].start_ms {
        return Some(norm[0].start_ms);
    }
    let last = norm[norm.len() - 1];
    if raw > last.end_ms {
        return Some(last.end_ms);
    }
    for i in 0..norm.len() {
        let r = norm[i];
        if raw >= r.start_ms && raw <= r.end_ms {
            return Some(raw);
        }
        if let Some(next) = norm.get(i + 1) {
            if raw > r.end_ms && raw < next.start_ms {
                if delta_ms > 0 {
                    return Some(if current_ms < r.end_ms {
                        r.end_ms
                    } else {
                        next.start_ms
                    });
                }
                return Some(if current_ms > next.start_ms {
                    next.start_ms
                } else {
                    r.end_ms
                });
            }
        }
    }
    Some(last.end_ms)
}

/// JSON değerinden katı tamsayı milisaniye değeri okur; sonsuz, ondalık, negatif veya dizgeyi reddeder.
pub fn parse_wire_u64_ms(raw: Option<&serde_json::Value>, max: u64) -> Option<u64> {
    let val = raw?.as_u64()?;
    (val <= max).then_some(val)
}

/// JSON değerinden katı %0–100 ses düzeyi okur.
pub fn parse_wire_volume_pct(raw: Option<&serde_json::Value>) -> Option<u8> {
    let val = raw?.as_u64()?;
    (val <= u64::from(MEDIA_MAX_VOLUME_PCT)).then_some(val as u8)
}

/// Durum yayını için JSON hız değerini (`rate * 100`) okur (1..=400).
pub fn parse_wire_rate_bps(raw: Option<&serde_json::Value>) -> Option<u16> {
    let val = raw?.as_u64()?;
    (val >= 1 && val <= 400).then_some(val as u16)
}

/// JSON `seekable` dizisinden doğrulanmış, birleştirilmiş ve üst sınırlı aralıkları okur.
pub fn parse_wire_seekable_ranges(
    raw: Option<&serde_json::Value>,
    duration_ms: Option<u64>,
) -> Vec<SeekableRangeMs> {
    let Some(arr) = raw.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut parsed = Vec::with_capacity(arr.len().min(32));
    for item in arr.iter().take(64) {
        let Some(pair) = item.as_array() else {
            continue;
        };
        if pair.len() != 2 {
            continue;
        }
        let (Some(start_ms), Some(end_ms)) = (pair[0].as_u64(), pair[1].as_u64()) else {
            continue;
        };
        if start_ms <= MEDIA_MAX_POSITION_MS && end_ms <= MEDIA_MAX_POSITION_MS && end_ms > start_ms
        {
            parsed.push(SeekableRangeMs { start_ms, end_ms });
        }
    }
    normalize_seekable_ranges(&parsed, duration_ms)
}

/// AccessKit veya kaydırıcıdan gelen sonlu sayısal süreyi tamsayı milisaniyeye çevirir.
pub fn validate_finite_seek_ms(value: f64) -> Option<u64> {
    if !value.is_finite() || value < 0.0 || value > MEDIA_MAX_POSITION_MS as f64 {
        return None;
    }
    Some(value.round() as u64)
}

/// AccessKit veya kaydırıcıdan gelen sonlu sayısal ses düzeyini (%0–100) tamsayıya çevirir.
pub fn validate_finite_volume_pct(value: f64) -> Option<u8> {
    if !value.is_finite()
        || value < f64::from(MEDIA_MIN_VOLUME_PCT)
        || value > f64::from(MEDIA_MAX_VOLUME_PCT)
    {
        return None;
    }
    Some(value.round() as u8)
}

/// Mevcut hız değerinden izinli 0,25× adımlı bir sonraki/önceki hıza geçer.
pub fn step_playback_rate_bps(current_bps: u16, faster: bool) -> Option<u16> {
    if faster {
        MEDIA_ALLOWED_RATES_BPS
            .iter()
            .copied()
            .find(|&r| r > current_bps)
    } else {
        MEDIA_ALLOWED_RATES_BPS
            .iter()
            .rev()
            .copied()
            .find(|&r| r < current_bps)
    }
}

pub fn format_media_time_ms(ms: u64) -> String {
    let total_s = ms / 1000;
    let h = total_s / 3600;
    let m = (total_s % 3600) / 60;
    let s = total_s % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

pub fn format_media_rate_tr(bps: u16) -> String {
    match bps {
        75 => "0,75×".to_string(),
        100 => "1×".to_string(),
        125 => "1,25×".to_string(),
        150 => "1,5×".to_string(),
        175 => "1,75×".to_string(),
        200 => "2×".to_string(),
        _ => {
            let whole = bps / 100;
            let frac = bps % 100;
            if frac == 0 {
                format!("{whole}×")
            } else if frac % 10 == 0 {
                format!("{whole},{}×", frac / 10)
            } else {
                format!("{whole},{frac:02}×")
            }
        }
    }
}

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
    /// Göreli konum kaydırma (yalnızca -10_000 veya +10_000 ms).
    SeekByMs(i64),
    /// Mutlak konum seçimi (tamsayı ms, 0..=MEDIA_MAX_POSITION_MS).
    SeekToMs(u64),
    /// Ses düzeyi (%0–100 tamsayı).
    SetVolumePct(u8),
    /// Oynatma hızı (yüzde bazlı tamsayı: 75, 100, 125, 150, 175, 200).
    SetPlaybackRateBps(u16),
}

impl MediaCommand {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::TogglePlay => "toggle-play",
            Self::SetMuted(true) => "mute",
            Self::SetMuted(false) => "unmute",
            Self::TogglePip => "toggle-pip",
            Self::SeekByMs(_) => "seek-by",
            Self::SeekToMs(_) => "seek-to",
            Self::SetVolumePct(_) => "set-volume",
            Self::SetPlaybackRateBps(_) => "set-rate",
        }
    }

    pub const fn is_phase48_basic(self) -> bool {
        matches!(self, Self::TogglePlay | Self::SetMuted(_) | Self::TogglePip)
    }

    pub fn is_valid(self) -> bool {
        match self {
            Self::TogglePlay | Self::SetMuted(_) | Self::TogglePip => true,
            Self::SeekByMs(delta) => delta == -MEDIA_SEEK_STEP_MS || delta == MEDIA_SEEK_STEP_MS,
            Self::SeekToMs(ms) => ms <= MEDIA_MAX_POSITION_MS,
            Self::SetVolumePct(pct) => pct <= MEDIA_MAX_VOLUME_PCT,
            Self::SetPlaybackRateBps(bps) => MEDIA_ALLOWED_RATES_BPS.contains(&bps),
        }
    }
}

pub fn is_allowed_media_action_name(action: &str) -> bool {
    matches!(
        action,
        "toggle-play"
            | "mute"
            | "unmute"
            | "toggle-pip"
            | "seek-by"
            | "seek-to"
            | "set-volume"
            | "set-rate"
    )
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

/// İzin verilen komut, sayısal değer ve doğrulanmış kimliklerle sabit JS çağrısı üretir.
/// Sayfadan gelen hiçbir metin betiğe eklenmez.
pub fn build_media_action_script(
    doc_id: &str,
    media_id: &str,
    command: MediaCommand,
) -> Option<String> {
    if !is_valid_media_token(doc_id) || !is_valid_media_token(media_id) || !command.is_valid() {
        return None;
    }
    let action = command.wire_name();
    let call = match command {
        MediaCommand::TogglePlay | MediaCommand::SetMuted(_) | MediaCommand::TogglePip => {
            format!("window.__oxiMediaAction('{doc_id}','{media_id}','{action}');")
        }
        MediaCommand::SeekByMs(delta) => {
            format!("window.__oxiMediaAction('{doc_id}','{media_id}','{action}',{delta});")
        }
        MediaCommand::SeekToMs(ms) => {
            format!("window.__oxiMediaAction('{doc_id}','{media_id}','{action}',{ms});")
        }
        MediaCommand::SetVolumePct(pct) => {
            format!("window.__oxiMediaAction('{doc_id}','{media_id}','{action}',{pct});")
        }
        MediaCommand::SetPlaybackRateBps(bps) => {
            format!("window.__oxiMediaAction('{doc_id}','{media_id}','{action}',{bps});")
        }
    };
    Some(format!(
        "(function(){{if(typeof window.__oxiMediaAction==='function'){{{call}}}else{{try{{window.ipc.postMessage(JSON.stringify({{kind:'media-action-result',doc_id:'{doc_id}',media_id:'{media_id}',action:'{action}',ok:false,reason:'not-found'}}));}}catch(_){{}}}}}})();"
    ))
}

/// Açık paneldeki seçili oynatıcı için süreli konum aboneliği başlatma/yenileme betiği üretir.
pub fn build_media_position_sub_script(
    doc_id: &str,
    media_id: &str,
    sub_id: u64,
    ttl_ms: u64,
) -> Option<String> {
    if !is_valid_media_token(doc_id)
        || !is_valid_media_token(media_id)
        || sub_id == 0
        || ttl_ms == 0
        || ttl_ms > MEDIA_POSITION_SUB_TTL_MS
    {
        return None;
    }
    Some(format!(
        "(function(){{if(typeof window.__oxiMediaPositionSub==='function'){{window.__oxiMediaPositionSub('{doc_id}','{media_id}',{sub_id},{ttl_ms});}}}})();"
    ))
}

/// Konum aboneliğini kesin kimlikle iptal eden betiği üretir.
pub fn build_media_position_unsub_script(
    doc_id: &str,
    media_id: &str,
    sub_id: u64,
) -> Option<String> {
    if !is_valid_media_token(doc_id) || !is_valid_media_token(media_id) || sub_id == 0 {
        return None;
    }
    Some(format!(
        "(function(){{if(typeof window.__oxiMediaPositionUnsub==='function'){{window.__oxiMediaPositionUnsub('{doc_id}','{media_id}',{sub_id});}}}})();"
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
    pub artist: String,
    pub duration_ms: Option<u64>,
    pub is_live: bool,
    pub volume_pct: Option<u8>,
    pub playback_rate_bps: Option<u16>,
    pub seekable_ranges: Vec<SeekableRangeMs>,
}

/// Doğrulanmış, en fazla 2 Hz hızla gönderilen konum güncelleme olayı.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPositionEvent {
    pub tab_id: u32,
    pub doc_id: String,
    pub media_id: String,
    pub sub_id: u64,
    pub seq: u64,
    pub position_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub is_live: bool,
    pub seekable_ranges: Vec<SeekableRangeMs>,
}

/// Konum güncellemesi kuyruğu: üst sınırlı, `(tab, doc, media, sub_id)` başına birleştirilen.
#[derive(Debug, Default)]
pub struct PendingMediaPositionQueue {
    events: Vec<MediaPositionEvent>,
}

impl PendingMediaPositionQueue {
    pub fn push(&mut self, event: MediaPositionEvent) -> bool {
        if !is_valid_media_token(&event.doc_id)
            || !is_valid_media_token(&event.media_id)
            || event.sub_id == 0
        {
            return false;
        }
        if let Some(existing) = self.events.iter_mut().find(|e| {
            e.tab_id == event.tab_id
                && e.doc_id == event.doc_id
                && e.media_id == event.media_id
                && e.sub_id == event.sub_id
        }) {
            if event.seq >= existing.seq {
                *existing = event;
                return true;
            }
            return false;
        }
        if self.events.len() >= MAX_PENDING_MEDIA_POSITIONS {
            self.events.remove(0);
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

    pub fn clear_all(&mut self) {
        self.events.clear();
    }

    pub fn drain(&mut self) -> Vec<MediaPositionEvent> {
        std::mem::take(&mut self.events)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.events.len()
    }
}

/// Aktif konum aboneliğinin host tarafındaki süreli kaydı.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPositionSubscription {
    pub key: MediaPlayerKey,
    pub sub_id: u64,
    pub expires_at: Instant,
    pub next_renew_at: Instant,
    pub last_sent_at: Instant,
    pub last_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPositionSyncOps {
    pub unsubscribe: Option<(MediaPlayerKey, u64)>,
    pub subscribe: Option<(MediaPlayerKey, u64, u64)>,
}

/// Açık paneldeki tekil seçili oynatıcı için konum aboneliği durum makinesi.
#[derive(Debug, Default)]
pub struct MediaPositionCoordinator {
    active: Option<MediaPositionSubscription>,
    next_sub_id: u64,
}

impl MediaPositionCoordinator {
    pub fn active(&self) -> Option<&MediaPositionSubscription> {
        self.active.as_ref()
    }

    pub fn active_filter(&self) -> Option<(u32, u64)> {
        self.active.as_ref().map(|s| (s.key.tab_id, s.sub_id))
    }

    pub fn active_key(&self) -> Option<&MediaPlayerKey> {
        self.active.as_ref().map(|s| &s.key)
    }

    pub fn take_all(&mut self) -> Option<(MediaPlayerKey, u64)> {
        self.active.take().map(|s| (s.key, s.sub_id))
    }

    pub fn clear_for_tab(&mut self, tab_id: u32) -> Option<(MediaPlayerKey, u64)> {
        if self.active.as_ref().is_some_and(|s| s.key.tab_id == tab_id) {
            self.take_all()
        } else {
            None
        }
    }

    pub fn clear_for_tabs(&mut self, tab_ids: &HashSet<u32>) -> Option<(MediaPlayerKey, u64)> {
        if self
            .active
            .as_ref()
            .is_some_and(|s| tab_ids.contains(&s.key.tab_id))
        {
            self.take_all()
        } else {
            None
        }
    }

    /// Panelin, seçili oynatıcının ve özellik bayraklarının durumuna göre abonelik komutlarını üretir.
    /// `reconnect` yalnızca açık panelde yeni `media-state` geldiğinde aynı anahtarı güvenli biçimde tazeler.
    pub fn sync(
        &mut self,
        panel_open: bool,
        position_updates_enabled: bool,
        selected: Option<MediaPlayerKey>,
        reconnect: bool,
        now: Instant,
    ) -> MediaPositionSyncOps {
        let mut ops = MediaPositionSyncOps {
            unsubscribe: None,
            subscribe: None,
        };
        let desired = if panel_open && position_updates_enabled {
            selected.filter(|k| is_valid_media_token(&k.doc_id) && is_valid_media_token(&k.media_id))
        } else {
            None
        };
        let Some(target_key) = desired else {
            ops.unsubscribe = self.take_all();
            return ops;
        };

        let ttl = std::time::Duration::from_millis(MEDIA_POSITION_SUB_TTL_MS);
        let renew_every = std::time::Duration::from_millis(MEDIA_POSITION_RENEW_MS);
        let rebind_min = std::time::Duration::from_millis(MEDIA_POSITION_REBIND_MIN_MS);

        if let Some(ref mut cur) = self.active {
            if cur.key == target_key {
                let expired = now >= cur.expires_at;
                let due_renew = now >= cur.next_renew_at;
                let allow_rebind =
                    reconnect && (expired || now.saturating_duration_since(cur.last_sent_at) >= rebind_min);
                if expired || due_renew || allow_rebind {
                    if expired {
                        self.next_sub_id = self.next_sub_id.wrapping_add(1).max(1);
                        cur.sub_id = self.next_sub_id;
                        cur.last_seq = 0;
                    }
                    cur.expires_at = now + ttl;
                    cur.next_renew_at = now + renew_every;
                    cur.last_sent_at = now;
                    ops.subscribe = Some((cur.key.clone(), cur.sub_id, MEDIA_POSITION_SUB_TTL_MS));
                }
                return ops;
            }
            ops.unsubscribe = Some((cur.key.clone(), cur.sub_id));
        }

        self.next_sub_id = self.next_sub_id.wrapping_add(1).max(1);
        let sub_id = self.next_sub_id;
        self.active = Some(MediaPositionSubscription {
            key: target_key.clone(),
            sub_id,
            expires_at: now + ttl,
            next_renew_at: now + renew_every,
            last_sent_at: now,
            last_seq: 0,
        });
        ops.subscribe = Some((target_key, sub_id, MEDIA_POSITION_SUB_TTL_MS));
        ops
    }

    /// Gelen `media-position` olayını aktif abonelik, süre ve sıra açısından doğrular.
    pub fn accept_position(&mut self, event: &MediaPositionEvent, now: Instant) -> bool {
        let Some(ref mut cur) = self.active else {
            return false;
        };
        if now >= cur.expires_at {
            return false;
        }
        if event.sub_id != cur.sub_id
            || event.tab_id != cur.key.tab_id
            || event.doc_id != cur.key.doc_id
            || event.media_id != cur.key.media_id
        {
            return false;
        }
        if event.seq == 0 || event.seq <= cur.last_seq {
            return false;
        }
        cur.last_seq = event.seq;
        true
    }

    /// Yalnızca açık abonelik varken bir sonraki yenileme bekleme süresini döner.
    pub fn next_wait(&self, now: Instant) -> Option<std::time::Duration> {
        let cur = self.active.as_ref()?;
        Some(cur.next_renew_at.saturating_duration_since(now))
    }
}

/// IPC işleyicisinin abone olunmayan sekmelerden gelen konum olaylarını kuyruk öncesi elemesi için süzgeç.
pub const fn should_accept_media_position_filter(
    active_filter: Option<(u32, u64)>,
    tab_id: u32,
    sub_id: u64,
) -> bool {
    matches!(active_filter, Some((t, s)) if t == tab_id && s == sub_id && s > 0)
}

/// İlk kare sunulmadan konum aboneliği IPC'si gönderilmemesi için hazır olma kuralı.
pub const fn media_panel_ready_for_position_sub(
    panel_open: bool,
    is_media_panel: bool,
    first_frame_presented: bool,
    position_updates_enabled: bool,
) -> bool {
    panel_open && is_media_panel && first_frame_presented && position_updates_enabled
}

/// Panel açıkken veya Ctrl+Shift+M ile aynı tikte açılırken duraklatılmış oynatıcıları korur.
pub const fn should_retain_paused_media(
    panel_open: bool,
    panel_needs_open: bool,
    is_media_panel: bool,
) -> bool {
    is_media_panel && (panel_open || panel_needs_open)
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
        ("seek-by" | "seek-to", "unsupported") => {
            "Bu yayında konum değiştirilemiyor".to_string()
        }
        ("seek-by" | "seek-to", "invalid-state") => {
            "Medya konum değiştirmeye henüz hazır değil".to_string()
        }
        ("seek-by" | "seek-to", _) => "Konum değiştirilemedi".to_string(),
        ("set-volume", _) => "Ses düzeyi değiştirilemedi".to_string(),
        ("set-rate", "unsupported") => {
            "Bu yayında oynatma hızı değiştirilemiyor".to_string()
        }
        ("set-rate", _) => "Oynatma hızı değiştirilemedi".to_string(),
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
    pub artist: String,
    pub duration_ms: Option<u64>,
    pub position_ms: Option<u64>,
    pub is_live: bool,
    pub volume_pct: u8,
    pub playback_rate_bps: u16,
    pub seekable_ranges: Vec<SeekableRangeMs>,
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
    pub fn is_doc_retired(&self, tab_id: u32, doc_id: &str) -> bool {
        self.retired_docs
            .get(&tab_id)
            .is_some_and(|docs| docs.iter().any(|d| d == doc_id))
    }

    pub fn selected_key(&self) -> Option<&MediaPlayerKey> {
        self.selected_key.as_ref()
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
        let prev_pos = self.entries.get(&key).and_then(|e| e.position_ms);
        let prev_vol = self.entries.get(&key).map(|e| e.volume_pct).unwrap_or(100);
        let prev_rate = self
            .entries
            .get(&key)
            .map(|e| e.playback_rate_bps)
            .unwrap_or(100);
        let duration_ms = if event.is_live {
            None
        } else {
            event
                .duration_ms
                .filter(|&d| d > 0 && d <= MEDIA_MAX_DURATION_MS)
        };
        let seekable_ranges = normalize_seekable_ranges(&event.seekable_ranges, duration_ms);
        let position_ms = prev_pos.map(|p| duration_ms.map_or(p, |d| p.min(d)));
        let volume_pct = event
            .volume_pct
            .map(|v| v.min(MEDIA_MAX_VOLUME_PCT))
            .unwrap_or(prev_vol);
        let playback_rate_bps = event
            .playback_rate_bps
            .filter(|&r| r >= 1 && r <= 400)
            .unwrap_or(prev_rate);
        let next = MediaPlayerEntry {
            key: key.clone(),
            seq: event.seq,
            kind: event.kind,
            playing: event.playing,
            muted: event.muted,
            pip_active,
            pip_supported,
            title: sanitize_media_text(Some(&event.title), MAX_TITLE_CHARS),
            artist: sanitize_media_text(Some(&event.artist), MAX_ARTIST_CHARS),
            duration_ms,
            position_ms,
            is_live: event.is_live,
            volume_pct,
            playback_rate_bps,
            seekable_ranges,
            updated_at: now,
        };

        let changed = match self.entries.get_mut(&key) {
            Some(existing) => {
                let visual_or_prot_changed = existing.kind != next.kind
                    || existing.playing != next.playing
                    || existing.muted != next.muted
                    || existing.pip_active != next.pip_active
                    || existing.pip_supported != next.pip_supported
                    || existing.title != next.title
                    || existing.artist != next.artist
                    || existing.duration_ms != next.duration_ms
                    || existing.position_ms != next.position_ms
                    || existing.is_live != next.is_live
                    || existing.volume_pct != next.volume_pct
                    || existing.playback_rate_bps != next.playback_rate_bps
                    || existing.seekable_ranges != next.seekable_ranges;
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

    /// Doğrulanmış konum güncellemesini mevcut oynatıcıya uygular; görsel durum değiştiyse `true` döner.
    pub fn apply_position_update(&mut self, event: MediaPositionEvent) -> bool {
        if self.is_doc_retired(event.tab_id, &event.doc_id) {
            return false;
        }
        let key = MediaPlayerKey {
            tab_id: event.tab_id,
            doc_id: event.doc_id,
            media_id: event.media_id,
        };
        let Some(entry) = self.entries.get_mut(&key) else {
            return false;
        };
        let next_duration = if event.is_live {
            None
        } else {
            event
                .duration_ms
                .filter(|&d| d > 0 && d <= MEDIA_MAX_DURATION_MS)
        };
        let next_ranges = normalize_seekable_ranges(&event.seekable_ranges, next_duration);
        let next_pos = event
            .position_ms
            .filter(|&p| p <= MEDIA_MAX_POSITION_MS)
            .map(|p| next_duration.map_or(p, |d| p.min(d)));
        let changed = entry.is_live != event.is_live
            || entry.duration_ms != next_duration
            || entry.position_ms != next_pos
            || entry.seekable_ranges != next_ranges;
        entry.is_live = event.is_live;
        entry.duration_ms = next_duration;
        entry.position_ms = next_pos;
        entry.seekable_ranges = next_ranges;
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
        self.build_snapshot_with_mode(active_tab_id, notice, false, tab_meta)
    }

    pub fn build_snapshot_with_mode<F>(
        &self,
        active_tab_id: Option<u32>,
        notice: Option<String>,
        legacy_controls: bool,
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
                let mut sub_parts: Vec<String> = Vec::with_capacity(4);
                if !meta.host.is_empty() {
                    sub_parts.push(meta.host.clone());
                }
                if !legacy_controls && !entry.artist.is_empty() {
                    sub_parts.push(entry.artist.clone());
                }
                sub_parts.push(state_label.clone());
                if !legacy_controls {
                    if entry.is_live {
                        sub_parts.push("Canlı".to_string());
                    } else if let Some(dur) = entry.duration_ms.filter(|&d| d > 0) {
                        sub_parts.push(format_media_time_ms(dur));
                    }
                }
                let subtitle = sub_parts.join(" · ");
                let seekable_ranges = if entry.is_live {
                    normalize_seekable_ranges(&entry.seekable_ranges, None)
                } else {
                    normalize_seekable_ranges(&entry.seekable_ranges, entry.duration_ms)
                };
                Some(MediaRowSnapshot {
                    key: entry.key.clone(),
                    kind: entry.kind,
                    title,
                    artist: if legacy_controls {
                        String::new()
                    } else {
                        entry.artist.clone()
                    },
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
                    duration_ms: entry.duration_ms,
                    position_ms: entry.position_ms,
                    is_live: entry.is_live,
                    volume_pct: entry.volume_pct.min(MEDIA_MAX_VOLUME_PCT),
                    playback_rate_bps: entry.playback_rate_bps,
                    seekable_ranges,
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
            legacy_controls,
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
    pub artist: String,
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
    pub duration_ms: Option<u64>,
    pub position_ms: Option<u64>,
    pub is_live: bool,
    pub volume_pct: u8,
    pub playback_rate_bps: u16,
    pub seekable_ranges: Vec<SeekableRangeMs>,
}

impl MediaRowSnapshot {
    pub fn can_seek_relative(&self) -> bool {
        self.seekable_ranges.iter().any(|r| r.end_ms > r.start_ms)
    }

    pub fn can_seek_absolute(&self) -> bool {
        !self.is_live
            && self.duration_ms.is_some_and(|d| d > 0 && d <= MEDIA_MAX_DURATION_MS)
            && self.can_seek_relative()
    }

    pub fn can_change_rate(&self) -> bool {
        !self.is_live
    }

    pub fn can_speed_down(&self) -> bool {
        self.can_change_rate() && step_playback_rate_bps(self.playback_rate_bps, false).is_some()
    }

    pub fn can_speed_up(&self) -> bool {
        self.can_change_rate() && step_playback_rate_bps(self.playback_rate_bps, true).is_some()
    }

    pub fn show_enhanced_controls(&self, legacy_controls: bool) -> bool {
        self.is_selected && !legacy_controls
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaPanelSnapshot {
    pub rows: Vec<MediaRowSnapshot>,
    pub tab_count: usize,
    pub playing_count: usize,
    pub pip_count: usize,
    pub notice: Option<String>,
    pub legacy_controls: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaTarget {
    Close,
    Select(usize),
    Return(usize),
    PlayPause(usize),
    Mute(usize),
    Pip(usize),
    SeekBar(usize),
    SeekBack10(usize),
    SeekForward10(usize),
    VolumeBar(usize),
    SpeedDown(usize),
    SpeedUp(usize),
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

fn media_row_extra_height(row: &MediaRowSnapshot, legacy_controls: bool) -> f32 {
    if !row.show_enhanced_controls(legacy_controls) {
        0.0
    } else if row.can_seek_absolute() {
        MEDIA_ROW_SELECTED_EXTRA_TIMELINE
    } else {
        MEDIA_ROW_SELECTED_EXTRA_NO_TIMELINE
    }
}

pub fn media_row_height(row: &MediaRowSnapshot, legacy_controls: bool) -> f32 {
    MEDIA_ROW_HEIGHT + media_row_extra_height(row, legacy_controls)
}

/// Satırın içerik koordinatlarındaki `(üst_y, yükseklik)` değerini döndürür.
pub fn media_row_bounds_in_content(snapshot: &MediaPanelSnapshot, pos: usize) -> (f32, f32) {
    let mut y = 0.0_f32;
    for (idx, row) in snapshot.rows.iter().enumerate() {
        let h = media_row_height(row, snapshot.legacy_controls);
        if idx == pos {
            return (y, h);
        }
        y += h + MEDIA_ROW_GAP;
    }
    (y, MEDIA_ROW_HEIGHT)
}

fn media_total_content_height(snapshot: &MediaPanelSnapshot) -> f32 {
    if snapshot.rows.is_empty() {
        return MEDIA_EMPTY_HEIGHT;
    }
    snapshot
        .rows
        .iter()
        .map(|r| media_row_height(r, snapshot.legacy_controls))
        .sum::<f32>()
        + snapshot.rows.len().saturating_sub(1) as f32 * MEDIA_ROW_GAP
}

fn media_visible_viewport_height(snapshot: &MediaPanelSnapshot) -> f32 {
    if snapshot.rows.is_empty() {
        return MEDIA_EMPTY_HEIGHT;
    }
    let visible = snapshot.rows.len().clamp(1, MEDIA_MAX_VISIBLE_ROWS);
    snapshot
        .rows
        .iter()
        .take(visible)
        .map(|r| media_row_height(r, snapshot.legacy_controls))
        .sum::<f32>()
        + visible.saturating_sub(1) as f32 * MEDIA_ROW_GAP
}

struct MediaRowEnhancedRects {
    seek_bar: Option<NavRect>,
    time_left: Option<NavRect>,
    time_right: Option<NavRect>,
    seek_back: Option<NavRect>,
    seek_fwd: Option<NavRect>,
    volume_bar: NavRect,
    volume_track: NavRect,
    speed_down: Option<NavRect>,
    speed_label: Option<NavRect>,
    speed_up: Option<NavRect>,
}

fn media_row_enhanced_rects(
    row: &MediaRowSnapshot,
    row_rect: NavRect,
) -> MediaRowEnhancedRects {
    let inner_x = row_rect.x + 10.0;
    let inner_w = row_rect.w - 20.0;
    let show_abs = row.can_seek_absolute();
    let show_rel = row.can_seek_relative();
    let show_speed = row.can_change_rate();

    let (seek_bar, time_left, time_right, tr_y) = if show_abs {
        let tl_y = row_rect.y + 48.0;
        let label_w = 44.0_f32;
        let gap = 6.0_f32;
        let bar_w = (inner_w - label_w * 2.0 - gap * 2.0).max(80.0);
        let left = NavRect::new(inner_x, tl_y + 5.0, label_w, 16.0);
        let bar = NavRect::new(inner_x + label_w + gap, tl_y + 3.0, bar_w, 22.0);
        let right = NavRect::new(inner_x + label_w + gap + bar_w + gap, tl_y + 5.0, label_w, 16.0);
        (Some(bar), Some(left), Some(right), tl_y + TIMELINE_ROW_H + 6.0)
    } else {
        (None, None, None, row_rect.y + 48.0)
    };

    let mut cx = inner_x;
    let rel_reserve = if show_rel { 48.0 + 6.0 + 48.0 + 8.0 } else { 0.0 };
    let speed_reserve = if show_speed { 8.0 + 24.0 + 3.0 + 48.0 + 3.0 + 24.0 } else { 0.0 };
    let (seek_back, seek_fwd) = if show_rel {
        let b = NavRect::new(cx, tr_y, 48.0, TRANSPORT_BTN_H);
        cx += 48.0 + 6.0;
        let f = NavRect::new(cx, tr_y, 48.0, TRANSPORT_BTN_H);
        cx += 48.0 + 8.0;
        (Some(b), Some(f))
    } else {
        (None, None)
    };

    let vol_w = (inner_w - rel_reserve - speed_reserve).max(96.0);
    let volume_bar = NavRect::new(cx, tr_y, vol_w, TRANSPORT_BTN_H);
    let track_x = volume_bar.x + 24.0;
    let track_w = (volume_bar.w - 24.0 - 44.0).max(36.0);
    let volume_track = NavRect::new(track_x, volume_bar.y + 3.0, track_w, volume_bar.h - 6.0);
    cx += vol_w;

    let (speed_down, speed_label, speed_up) = if show_speed {
        cx += 8.0;
        let down = NavRect::new(cx, tr_y, 24.0, TRANSPORT_BTN_H);
        cx += 24.0 + 3.0;
        let lbl = NavRect::new(cx, tr_y, 48.0, TRANSPORT_BTN_H);
        cx += 48.0 + 3.0;
        let up = NavRect::new(cx, tr_y, 24.0, TRANSPORT_BTN_H);
        (Some(down), Some(lbl), Some(up))
    } else {
        (None, None, None)
    };

    MediaRowEnhancedRects {
        seek_bar,
        time_left,
        time_right,
        seek_back,
        seek_fwd,
        volume_bar,
        volume_track,
        speed_down,
        speed_label,
        speed_up,
    }
}

/// Çizilen zaman çizelgesi üzerindeki `mx` konumunu aranabilir ms değerine çevirir.
pub fn media_seek_x_to_ms(row: &MediaRowSnapshot, seek_rect: NavRect, mx: f32) -> Option<u64> {
    if !row.can_seek_absolute() || !mx.is_finite() || seek_rect.w <= 0.0 {
        return None;
    }
    let duration_ms = row.duration_ms?;
    let ratio = ((mx - seek_rect.x) / seek_rect.w).clamp(0.0, 1.0);
    let target = ((duration_ms as f64) * f64::from(ratio)).round() as u64;
    clamp_absolute_seek_ms(target, &row.seekable_ranges, Some(duration_ms))
}

/// Çizilen ses kaydırıcısı üzerindeki `mx` konumunu %0–100 tamsayı değerine çevirir.
pub fn media_volume_x_to_pct(vol_rect: NavRect, mx: f32) -> u8 {
    if !mx.is_finite() || vol_rect.w <= 0.0 {
        return 0;
    }
    let track_x = vol_rect.x + 24.0;
    let track_w = (vol_rect.w - 24.0 - 44.0).max(36.0);
    let ratio = ((mx - track_x) / track_w).clamp(0.0, 1.0);
    (ratio * f32::from(MEDIA_MAX_VOLUME_PCT)).round() as u8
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
    let content_h = media_total_content_height(snapshot);
    let vp_h = media_visible_viewport_height(snapshot);
    let max_scroll = (content_h - vp_h).max(0.0);
    let clamped_scroll = if scroll_offset.is_finite() {
        scroll_offset.clamp(0.0, max_scroll)
    } else {
        0.0
    };
    let viewport = NavRect::new(MEDIA_PANEL_PAD_X, vp_top, w - MEDIA_PANEL_PAD_X * 2.0, vp_h);

    for (pos, row) in snapshot.rows.iter().enumerate() {
        let (content_y, row_h) = media_row_bounds_in_content(snapshot, pos);
        let row_y = vp_top + content_y - clamped_scroll;
        let row_rect = NavRect::new(viewport.x, row_y, viewport.w, row_h);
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

        let enhanced = row.show_enhanced_controls(snapshot.legacy_controls);
        if enhanced {
            let er = media_row_enhanced_rects(row, row_rect);
            if let Some(r) = er.seek_bar {
                if let Some(clipped) = clip_rect_to_viewport(r, viewport) {
                    items.push(MediaLayoutItem {
                        target: MediaTarget::SeekBar(pos),
                        rect: clipped,
                    });
                }
            }
            if let Some(r) = er.seek_back {
                if let Some(clipped) = clip_rect_to_viewport(r, viewport) {
                    items.push(MediaLayoutItem {
                        target: MediaTarget::SeekBack10(pos),
                        rect: clipped,
                    });
                }
            }
            if let Some(r) = er.seek_fwd {
                if let Some(clipped) = clip_rect_to_viewport(r, viewport) {
                    items.push(MediaLayoutItem {
                        target: MediaTarget::SeekForward10(pos),
                        rect: clipped,
                    });
                }
            }
            if let Some(clipped) = clip_rect_to_viewport(er.volume_bar, viewport) {
                items.push(MediaLayoutItem {
                    target: MediaTarget::VolumeBar(pos),
                    rect: clipped,
                });
            }
            if let Some(r) = er.speed_down {
                if let Some(clipped) = clip_rect_to_viewport(r, viewport) {
                    items.push(MediaLayoutItem {
                        target: MediaTarget::SpeedDown(pos),
                        rect: clipped,
                    });
                }
            }
            if let Some(r) = er.speed_up {
                if let Some(clipped) = clip_rect_to_viewport(r, viewport) {
                    items.push(MediaLayoutItem {
                        target: MediaTarget::SpeedUp(pos),
                        rect: clipped,
                    });
                }
            }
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
        if enhanced {
            if row.can_seek_absolute() {
                focus_targets.push(MediaTarget::SeekBar(pos));
            }
            if row.can_seek_relative() {
                focus_targets.push(MediaTarget::SeekBack10(pos));
                focus_targets.push(MediaTarget::SeekForward10(pos));
            }
            focus_targets.push(MediaTarget::VolumeBar(pos));
            if row.can_speed_down() {
                focus_targets.push(MediaTarget::SpeedDown(pos));
            }
            if row.can_speed_up() {
                focus_targets.push(MediaTarget::SpeedUp(pos));
            }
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
        | MediaTarget::Pip(i)
        | MediaTarget::SeekBar(i)
        | MediaTarget::SeekBack10(i)
        | MediaTarget::SeekForward10(i)
        | MediaTarget::VolumeBar(i)
        | MediaTarget::SpeedDown(i)
        | MediaTarget::SpeedUp(i) => i,
        MediaTarget::Close => return layout.scroll_offset,
    };
    let (row_top, row_h) = media_row_bounds_in_content(snapshot, pos);
    let row_bottom = row_top + row_h;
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

fn draw_media_mini_button(
    pixmap: &mut Pixmap,
    rect: NavRect,
    label: &str,
    enabled: bool,
    hovered: bool,
    focused: bool,
    s: f32,
    palette: &ThemePalette,
) {
    let bg = if !enabled {
        palette.toolbar_bg
    } else if hovered {
        palette.popup_hover_bg
    } else {
        palette.popup_bg
    };
    let fg = if enabled {
        palette.text_primary
    } else {
        palette.icon_muted
    };
    fill_rounded_rect(
        pixmap,
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        6.0 * s,
        bg,
    );
    let border = if focused && enabled {
        palette.url_bar_focus_border
    } else {
        palette.popup_border
    };
    stroke_rounded_rect(
        pixmap,
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        6.0 * s,
        (if focused && enabled { 2.0 } else { 1.0 }) * s,
        border,
    );
    draw_ui_text(
        pixmap,
        label,
        rect.x * s,
        (rect.y + 6.5) * s,
        rect.w * s,
        10.0 * s,
        fg,
        TextAlign::Center,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_media_seek_bar(
    pixmap: &mut Pixmap,
    row: &MediaRowSnapshot,
    rect: NavRect,
    hovered: bool,
    focused: bool,
    s: f32,
    palette: &ThemePalette,
) {
    if focused {
        stroke_rounded_rect(
            pixmap,
            (rect.x - 1.5) * s,
            (rect.y - 1.5) * s,
            (rect.w + 3.0) * s,
            (rect.h + 3.0) * s,
            6.0 * s,
            1.5 * s,
            palette.url_bar_focus_border,
        );
    }
    let track_h = if hovered || focused { 6.0 } else { 4.0 };
    let track_y = rect.y + (rect.h - track_h) * 0.5;
    // Arka plan boşluk (aranamayan aralıklar) çizgisi.
    fill_rounded_rect(
        pixmap,
        rect.x * s,
        track_y * s,
        rect.w * s,
        track_h * s,
        (track_h * 0.5) * s,
        palette.popup_border,
    );
    let Some(dur) = row.duration_ms.filter(|&d| d > 0) else {
        return;
    };
    let dur_f = dur as f32;
    for range in &row.seekable_ranges {
        let sx = rect.x + rect.w * ((range.start_ms as f32 / dur_f).clamp(0.0, 1.0));
        let ex = rect.x + rect.w * ((range.end_ms as f32 / dur_f).clamp(0.0, 1.0));
        if ex > sx + 0.5 {
            fill_rounded_rect(
                pixmap,
                sx * s,
                track_y * s,
                (ex - sx) * s,
                track_h * s,
                (track_h * 0.5) * s,
                palette.popup_hover_bg,
            );
        }
    }
    if let Some(pos) = row.position_ms {
        let ratio = (pos as f32 / dur_f).clamp(0.0, 1.0);
        let fill_w = rect.w * ratio;
        if fill_w > 0.5 {
            fill_rounded_rect(
                pixmap,
                rect.x * s,
                track_y * s,
                fill_w * s,
                track_h * s,
                (track_h * 0.5) * s,
                palette.accent,
            );
        }
        let thumb_d = if hovered || focused { 12.0 } else { 10.0 };
        let thumb_x = (rect.x + fill_w - thumb_d * 0.5)
            .clamp(rect.x, (rect.right() - thumb_d).max(rect.x));
        let thumb_y = rect.y + (rect.h - thumb_d) * 0.5;
        fill_rounded_rect(
            pixmap,
            thumb_x * s,
            thumb_y * s,
            thumb_d * s,
            thumb_d * s,
            (thumb_d * 0.5) * s,
            palette.accent,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_media_volume_bar(
    pixmap: &mut Pixmap,
    row: &MediaRowSnapshot,
    vol_rect: NavRect,
    track_rect: NavRect,
    hovered: bool,
    focused: bool,
    s: f32,
    palette: &ThemePalette,
) {
    fill_rounded_rect(
        pixmap,
        vol_rect.x * s,
        vol_rect.y * s,
        vol_rect.w * s,
        vol_rect.h * s,
        6.0 * s,
        if hovered {
            palette.popup_hover_bg
        } else {
            palette.popup_bg
        },
    );
    stroke_rounded_rect(
        pixmap,
        vol_rect.x * s,
        vol_rect.y * s,
        vol_rect.w * s,
        vol_rect.h * s,
        6.0 * s,
        (if focused { 2.0 } else { 1.0 }) * s,
        if focused {
            palette.url_bar_focus_border
        } else {
            palette.popup_border
        },
    );
    let icon = if row.muted || row.volume_pct == 0 {
        "volume_off"
    } else {
        "volume_up"
    };
    draw_icon(
        pixmap,
        icon,
        (vol_rect.x + 6.0) * s,
        (vol_rect.y + (vol_rect.h - 13.0) * 0.5) * s,
        13.0 * s,
        if row.muted || row.volume_pct == 0 {
            palette.icon_muted
        } else {
            palette.icon_default
        },
    );
    let th = if hovered || focused { 5.0 } else { 4.0 };
    let ty = track_rect.y + (track_rect.h - th) * 0.5;
    fill_rounded_rect(
        pixmap,
        track_rect.x * s,
        ty * s,
        track_rect.w * s,
        th * s,
        (th * 0.5) * s,
        palette.popup_border,
    );
    let displayed_pct = if row.muted { 0 } else { row.volume_pct };
    let ratio = (f32::from(displayed_pct) / 100.0).clamp(0.0, 1.0);
    let fw = track_rect.w * ratio;
    if fw > 0.5 {
        fill_rounded_rect(
            pixmap,
            track_rect.x * s,
            ty * s,
            fw * s,
            th * s,
            (th * 0.5) * s,
            palette.accent,
        );
    }
    let thumb_d = 9.0_f32;
    let tx = (track_rect.x + fw - thumb_d * 0.5)
        .clamp(track_rect.x, (track_rect.right() - thumb_d).max(track_rect.x));
    let thumb_y = track_rect.y + (track_rect.h - thumb_d) * 0.5;
    fill_rounded_rect(
        pixmap,
        tx * s,
        thumb_y * s,
        thumb_d * s,
        thumb_d * s,
        (thumb_d * 0.5) * s,
        if row.muted || row.volume_pct == 0 {
            palette.icon_muted
        } else {
            palette.accent
        },
    );
    let pct_label = format!("%{displayed_pct}");
    draw_ui_text(
        pixmap,
        &pct_label,
        (vol_rect.right() - 40.0) * s,
        (vol_rect.y + 7.0) * s,
        35.0 * s,
        9.5 * s,
        palette.text_secondary,
        TextAlign::Right,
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
        MediaTarget::SeekBar(i) => (i, MediaTarget::SeekBar),
        MediaTarget::SeekBack10(i) => (i, MediaTarget::SeekBack10),
        MediaTarget::SeekForward10(i) => (i, MediaTarget::SeekForward10),
        MediaTarget::VolumeBar(i) => (i, MediaTarget::VolumeBar),
        MediaTarget::SpeedDown(i) => (i, MediaTarget::SpeedDown),
        MediaTarget::SpeedUp(i) => (i, MediaTarget::SpeedUp),
    };
    let key = &prev.rows.get(old_pos)?.key;
    let new_pos = next.rows.iter().position(|r| &r.key == key)?;
    let row = &next.rows[new_pos];
    let enhanced = row.show_enhanced_controls(next.legacy_controls);
    let mapped = wrap(new_pos);
    let valid = match mapped {
        MediaTarget::Pip(_) => row.pip_supported,
        MediaTarget::SeekBar(_) => enhanced && row.can_seek_absolute(),
        MediaTarget::SeekBack10(_) | MediaTarget::SeekForward10(_) => {
            enhanced && row.can_seek_relative()
        }
        MediaTarget::VolumeBar(_) => enhanced,
        MediaTarget::SpeedDown(_) => enhanced && row.can_speed_down(),
        MediaTarget::SpeedUp(_) => enhanced && row.can_speed_up(),
        _ => true,
    };
    if !valid {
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
                let (content_y, row_h) = media_row_bounds_in_content(snapshot, pos);
                let row_y = vp.y + content_y - layout.scroll_offset;
                if row_y + row_h < vp.y || row_y > vp.bottom() {
                    continue;
                }
                let row_rect = NavRect::new(vp.x - ox, row_y - oy, vp.w, row_h);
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

                // Faz 52 seçili oynatıcı zaman çizelgesi, ±10 sn, ses ve hız denetimleri
                if row.show_enhanced_controls(snapshot.legacy_controls) {
                    let er = media_row_enhanced_rects(row, row_rect);
                    if let (Some(seek_rect), Some(tl_left), Some(tl_right), Some(dur_ms)) =
                        (er.seek_bar, er.time_left, er.time_right, row.duration_ms)
                    {
                        let cur_label = row
                            .position_ms
                            .map(format_media_time_ms)
                            .unwrap_or_else(|| "--:--".to_string());
                        let dur_label = format_media_time_ms(dur_ms);
                        draw_ui_text(
                            target_pm,
                            &cur_label,
                            tl_left.x * s,
                            tl_left.y * s,
                            tl_left.w * s,
                            9.5 * s,
                            palette.text_secondary,
                            TextAlign::Left,
                        );
                        draw_media_seek_bar(
                            target_pm,
                            row,
                            seek_rect,
                            hovered == Some(MediaTarget::SeekBar(pos)),
                            focused == Some(MediaTarget::SeekBar(pos)),
                            s,
                            palette,
                        );
                        draw_ui_text(
                            target_pm,
                            &dur_label,
                            tl_right.x * s,
                            tl_right.y * s,
                            tl_right.w * s,
                            9.5 * s,
                            palette.text_secondary,
                            TextAlign::Right,
                        );
                    }
                    if let Some(sb_rect) = er.seek_back {
                        draw_media_mini_button(
                            target_pm,
                            sb_rect,
                            "−10 sn",
                            true,
                            hovered == Some(MediaTarget::SeekBack10(pos)),
                            focused == Some(MediaTarget::SeekBack10(pos)),
                            s,
                            palette,
                        );
                    }
                    if let Some(sf_rect) = er.seek_fwd {
                        draw_media_mini_button(
                            target_pm,
                            sf_rect,
                            "+10 sn",
                            true,
                            hovered == Some(MediaTarget::SeekForward10(pos)),
                            focused == Some(MediaTarget::SeekForward10(pos)),
                            s,
                            palette,
                        );
                    }
                    draw_media_volume_bar(
                        target_pm,
                        row,
                        er.volume_bar,
                        er.volume_track,
                        hovered == Some(MediaTarget::VolumeBar(pos)),
                        focused == Some(MediaTarget::VolumeBar(pos)),
                        s,
                        palette,
                    );
                    if let (Some(sd_rect), Some(sl_rect), Some(su_rect)) =
                        (er.speed_down, er.speed_label, er.speed_up)
                    {
                        draw_media_mini_button(
                            target_pm,
                            sd_rect,
                            "−",
                            row.can_speed_down(),
                            hovered == Some(MediaTarget::SpeedDown(pos)),
                            focused == Some(MediaTarget::SpeedDown(pos)),
                            s,
                            palette,
                        );
                        fill_rounded_rect(
                            target_pm,
                            sl_rect.x * s,
                            sl_rect.y * s,
                            sl_rect.w * s,
                            sl_rect.h * s,
                            6.0 * s,
                            palette.popup_bg,
                        );
                        stroke_rounded_rect(
                            target_pm,
                            sl_rect.x * s,
                            sl_rect.y * s,
                            sl_rect.w * s,
                            sl_rect.h * s,
                            6.0 * s,
                            1.0 * s,
                            palette.popup_border,
                        );
                        let rate_lbl = format_media_rate_tr(row.playback_rate_bps);
                        draw_ui_text(
                            target_pm,
                            &rate_lbl,
                            sl_rect.x * s,
                            (sl_rect.y + 7.0) * s,
                            sl_rect.w * s,
                            9.5 * s,
                            palette.text_primary,
                            TextAlign::Center,
                        );
                        draw_media_mini_button(
                            target_pm,
                            su_rect,
                            "+",
                            row.can_speed_up(),
                            hovered == Some(MediaTarget::SpeedUp(pos)),
                            focused == Some(MediaTarget::SpeedUp(pos)),
                            s,
                            palette,
                        );
                    }
                }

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
  var MAX_DURATION_MS = 31104000000;
  var MAX_POSITION_MS = 31104000000;
  var MAX_SEEKABLE_RANGES = 8;
  var POS_INTERVAL_MS = 500;
  var POS_SUB_TTL_MAX_MS = 4000;
  var ALLOWED_RATES = [75, 100, 125, 150, 175, 200];
  function nowMs() {
    try {
      if (typeof performance !== 'undefined' && typeof performance.now === 'function') {
        return performance.now();
      }
    } catch (_) {}
    return Date.now();
  }
  function isStrictInt(v) {
    return typeof v === 'number' && isFinite(v) && Math.floor(v) === v;
  }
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
  var posSeq = 0;
  var posSub = null;
  var lastPosSentAt = null;
  var posTimer = null;
  var expiryTimer = null;
  var posListenersAttached = false;
  var removeObserver = null;
  var observerActive = false;

  function cleanText(s, maxLen) {
    if (!s) return '';
    var cap = maxLen || 80;
    return String(s).replace(/[\u0000-\u001F\u007F]+/g, ' ').replace(/\s+/g, ' ').trim().slice(0, cap);
  }
  function isElementActive(el) {
    return !!el && ((!el.paused && !el.ended) || isPipActive(el));
  }
  function rememberVolume(el) {
    try {
      if (el && typeof el.volume === 'number' && isFinite(el.volume) && el.volume > 0) {
        lastVolume.set(el, el.volume);
      }
    } catch (_) {}
  }
  function readVolumePct(el) {
    try {
      var v = el && el.volume;
      if (typeof v !== 'number' || !isFinite(v)) return null;
      if (v < 0) v = 0;
      if (v > 1) v = 1;
      return Math.round(v * 100);
    } catch (_) {
      return null;
    }
  }
  function readRateBps(el) {
    try {
      var r = el && el.playbackRate;
      if (typeof r !== 'number' || !isFinite(r) || r <= 0 || r > 4) return null;
      var bps = Math.round(r * 100);
      return bps >= 1 && bps <= 400 ? bps : null;
    } catch (_) {
      return null;
    }
  }
  function readDurationInfo(el) {
    try {
      var d = el && el.duration;
      if (d === Infinity) return { isLive: true, durationMs: null };
      if (typeof d !== 'number' || !isFinite(d) || d <= 0) return { isLive: false, durationMs: null };
      var ms = Math.round(d * 1000);
      if (!isFinite(ms) || ms <= 0 || ms > MAX_DURATION_MS) return { isLive: false, durationMs: null };
      return { isLive: false, durationMs: ms };
    } catch (_) {
      return { isLive: false, durationMs: null };
    }
  }
  function readPositionMs(el, durInfo) {
    try {
      var t = el && el.currentTime;
      if (typeof t !== 'number' || !isFinite(t) || t < 0) return null;
      var ms = Math.round(t * 1000);
      if (!isFinite(ms) || ms < 0 || ms > MAX_POSITION_MS) return null;
      if (durInfo && durInfo.durationMs !== null && ms > durInfo.durationMs) return durInfo.durationMs;
      return ms;
    } catch (_) {
      return null;
    }
  }
  function readSeekableRanges(el, durInfo) {
    var raw = [];
    try {
      var tr = el && el.seekable;
      if (!tr || typeof tr.length !== 'number') return [];
      var len = tr.length;
      if (len > 256) len = 256;
      for (var i = 0; i < len; i++) {
        var s = tr.start(i);
        var e = tr.end(i);
        if (typeof s !== 'number' || typeof e !== 'number' || !isFinite(s) || !isFinite(e) || s < 0 || e < s) continue;
        var sm = Math.ceil(s * 1000);
        var em = Math.floor(e * 1000);
        if (durInfo && durInfo.durationMs !== null && em > durInfo.durationMs) em = durInfo.durationMs;
        if (em > sm && em <= MAX_POSITION_MS) raw.push([sm, em]);
      }
    } catch (_) {
      return [];
    }
    if (!raw.length) return [];
    raw.sort(function (a, b) { return a[0] - b[0] || a[1] - b[1]; });
    var merged = [raw[0]];
    for (var j = 1; j < raw.length; j++) {
      var prev = merged[merged.length - 1];
      if (raw[j][0] <= prev[1]) {
        if (raw[j][1] > prev[1]) prev[1] = raw[j][1];
      } else {
        merged.push(raw[j]);
      }
    }
    if (merged.length > MAX_SEEKABLE_RANGES) {
      var curMs = readPositionMs(el, durInfo) || 0;
      var bestIdx = 0;
      var bestDist = Infinity;
      for (var k = 0; k < merged.length; k++) {
        var d = curMs < merged[k][0] ? merged[k][0] - curMs : (curMs > merged[k][1] ? curMs - merged[k][1] : 0);
        if (d < bestDist) { bestDist = d; bestIdx = k; }
      }
      var startIdx = Math.max(0, Math.min(merged.length - MAX_SEEKABLE_RANGES, bestIdx - Math.floor(MAX_SEEKABLE_RANGES / 2)));
      merged = merged.slice(startIdx, startIdx + MAX_SEEKABLE_RANGES);
    }
    return merged;
  }
  function clampAbsoluteSeekMs(targetMs, ranges) {
    if (!ranges || !ranges.length) return null;
    if (targetMs < ranges[0][0]) return ranges[0][0];
    var last = ranges[ranges.length - 1];
    if (targetMs > last[1]) return last[1];
    for (var i = 0; i < ranges.length; i++) {
      var r = ranges[i];
      if (targetMs >= r[0] && targetMs <= r[1]) return targetMs;
      if (i + 1 < ranges.length) {
        var next = ranges[i + 1];
        if (targetMs > r[1] && targetMs < next[0]) {
          return (targetMs - r[1] <= next[0] - targetMs) ? r[1] : next[0];
        }
      }
    }
    return last[1];
  }
  function clampRelativeSeekMs(curMs, deltaMs, ranges) {
    if (!ranges || !ranges.length) return null;
    var raw = curMs + deltaMs;
    if (raw < 0) raw = 0;
    if (raw > MAX_POSITION_MS) raw = MAX_POSITION_MS;
    if (raw < ranges[0][0]) return ranges[0][0];
    var last = ranges[ranges.length - 1];
    if (raw > last[1]) return last[1];
    for (var i = 0; i < ranges.length; i++) {
      var r = ranges[i];
      if (raw >= r[0] && raw <= r[1]) return raw;
      if (i + 1 < ranges.length) {
        var next = ranges[i + 1];
        if (raw > r[1] && raw < next[0]) {
          if (deltaMs > 0) {
            return curMs < r[1] ? r[1] : next[0];
          }
          return curMs > next[0] ? next[0] : r[1];
        }
      }
    }
    return last[1];
  }
  function mediaTitle(el) {
    var ms = null;
    try { ms = navigator.mediaSession && navigator.mediaSession.metadata; } catch (_) {}
    if (ms && ms.title) return cleanText(ms.title, 80);
    var attr = (el && (el.getAttribute('title') || el.getAttribute('aria-label'))) || '';
    if (attr) return cleanText(attr, 80);
    return cleanText(document.title || '', 80);
  }
  function mediaArtist(el) {
    var ms = null;
    try { ms = navigator.mediaSession && navigator.mediaSession.metadata; } catch (_) {}
    if (ms && ms.artist) return cleanText(ms.artist, 64);
    var attr = (el && el.getAttribute('data-artist')) || '';
    return attr ? cleanText(attr, 64) : '';
  }
  function evictOldestPaused() {
    var candidateId = null;
    var candidateEl = null;
    var fallbackId = null;
    var fallbackEl = null;
    var protectedId = posSub ? posSub.mediaId : null;
    tracked.forEach(function (el, id) {
      if (candidateId !== null) return;
      if (!el || !el.isConnected || !isElementActive(el)) {
        if (protectedId !== null && id === protectedId) {
          if (fallbackId === null) { fallbackId = id; fallbackEl = el; }
          return;
        }
        candidateId = id;
        candidateEl = el;
      }
    });
    if (candidateId === null) {
      candidateId = fallbackId;
      candidateEl = fallbackEl;
    }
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
  function cancelPosTimer() {
    if (posTimer !== null) {
      clearTimeout(posTimer);
      posTimer = null;
    }
  }
  function cancelExpiryTimer() {
    if (expiryTimer !== null) {
      clearTimeout(expiryTimer);
      expiryTimer = null;
    }
  }
  function onPosEvent(e) {
    if (!posSub) return;
    if (nowMs() >= posSub.expiresAt) {
      clearPosSub();
      return;
    }
    var el = tracked.get(posSub.mediaId);
    if (!el || !el.isConnected || (e && e.target !== el)) return;
    emitPositionIfDue(el, false);
  }
  function attachPosListeners() {
    if (posListenersAttached) return;
    document.addEventListener('timeupdate', onPosEvent, true);
    document.addEventListener('seeked', onPosEvent, true);
    document.addEventListener('progress', onPosEvent, true);
    posListenersAttached = true;
  }
  function detachPosListeners() {
    if (!posListenersAttached) return;
    document.removeEventListener('timeupdate', onPosEvent, true);
    document.removeEventListener('seeked', onPosEvent, true);
    document.removeEventListener('progress', onPosEvent, true);
    posListenersAttached = false;
  }
  function clearPosSub() {
    posSub = null;
    cancelPosTimer();
    cancelExpiryTimer();
    detachPosListeners();
  }
  function armExpiryTimer(ttlMs) {
    cancelExpiryTimer();
    expiryTimer = setTimeout(function () {
      expiryTimer = null;
      if (posSub && nowMs() >= posSub.expiresAt) {
        clearPosSub();
      } else if (posSub) {
        var remaining = Math.max(10, Math.ceil(posSub.expiresAt - nowMs()));
        armExpiryTimer(remaining);
      }
    }, Math.max(10, Math.ceil(ttlMs)) + 50);
  }
  function emitPositionIfDue(el, allowUnchanged) {
    if (!posSub) return;
    var now = nowMs();
    if (now >= posSub.expiresAt) {
      clearPosSub();
      return;
    }
    if (posSub.docId !== docId || !el || !el.isConnected || tracked.get(posSub.mediaId) !== el) {
      clearPosSub();
      return;
    }
    var durInfo = readDurationInfo(el);
    var posMs = readPositionMs(el, durInfo);
    var ranges = readSeekableRanges(el, durInfo);
    var sig = (durInfo.isLive ? '1' : '0') + '|' + (durInfo.durationMs === null ? '' : durInfo.durationMs) + '|' + (posMs === null ? '' : posMs) + '|' + JSON.stringify(ranges);
    if (!allowUnchanged && !posSub.dirty && sig === posSub.lastSig) return;
    var elapsed = lastPosSentAt === null ? POS_INTERVAL_MS : (now - lastPosSentAt);
    if (elapsed < POS_INTERVAL_MS) {
      posSub.dirty = posSub.dirty || allowUnchanged || sig !== posSub.lastSig;
      if (posTimer === null) {
        var wait = Math.max(1, Math.ceil(POS_INTERVAL_MS - elapsed));
        posTimer = setTimeout(function () {
          posTimer = null;
          if (!posSub) return;
          var curEl = tracked.get(posSub.mediaId);
          if (!curEl || !curEl.isConnected) {
            clearPosSub();
            return;
          }
          emitPositionIfDue(curEl, false);
        }, wait);
      }
      return;
    }
    cancelPosTimer();
    lastPosSentAt = now;
    posSub.lastSig = sig;
    posSub.dirty = false;
    posSeq += 1;
    postRaw({
      kind: 'media-position',
      doc_id: docId,
      media_id: posSub.mediaId,
      sub_id: posSub.subId,
      seq: posSeq,
      position_ms: posMs,
      duration_ms: durInfo.durationMs,
      is_live: durInfo.isLive,
      seekable: ranges
    });
  }
  window.__oxiMediaPositionSub = function (targetDocId, targetMediaId, subId, ttlMs) {
    if (targetDocId !== docId) return;
    if (!isStrictInt(subId) || subId <= 0) return;
    if (!isStrictInt(ttlMs) || ttlMs <= 0 || ttlMs > POS_SUB_TTL_MAX_MS) return;
    var el = tracked.get(targetMediaId);
    if (!el || !el.isConnected) {
      if (posSub && posSub.mediaId === targetMediaId) clearPosSub();
      return;
    }
    var now = nowMs();
    var isSameSub = !!posSub && posSub.docId === docId && posSub.mediaId === targetMediaId && posSub.subId === subId && now < posSub.expiresAt;
    if (isSameSub) {
      // Yenilemede lastPosSentAt asla sıfırlanmaz (2 Hz tavanı korunur).
      posSub.expiresAt = now + ttlMs;
      armExpiryTimer(ttlMs);
      emitPositionIfDue(el, false);
      return;
    }
    cancelPosTimer();
    posSub = {
      docId: docId,
      mediaId: targetMediaId,
      subId: subId,
      expiresAt: now + ttlMs,
      lastSig: '',
      dirty: true
    };
    attachPosListeners();
    armExpiryTimer(ttlMs);
    emitPositionIfDue(el, true);
  };
  window.__oxiMediaPositionUnsub = function (targetDocId, targetMediaId, subId) {
    if (!posSub) return;
    if (posSub.docId !== targetDocId || posSub.mediaId !== targetMediaId || posSub.subId !== subId) return;
    clearPosSub();
  };
  function reportRemoval(id) {
    if (posSub && posSub.mediaId === id) {
      clearPosSub();
    }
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
    var artist = mediaArtist(el);
    var durInfo = readDurationInfo(el);
    var volPct = readVolumePct(el);
    var rateBps = readRateBps(el);
    // seekable ve konum imza dışında tutulur; kapalı panelde segment büyümesi IPC üretmez.
    var sig = mediaKind + '|' + (playing ? 1 : 0) + '|' + (muted ? 1 : 0) + '|' + (pipActive ? 1 : 0) + '|' + (pipSupported ? 1 : 0) + '|' + title + '|' + artist + '|' + (durInfo.isLive ? 1 : 0) + '|' + (durInfo.durationMs === null ? '' : durInfo.durationMs) + '|' + (volPct === null ? '' : volPct) + '|' + (rateBps === null ? '' : rateBps);
    if (lastSent.get(id) === sig) return;
    lastSent.set(id, sig);
    var seekable = readSeekableRanges(el, durInfo);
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
      title: title,
      artist: artist,
      duration_ms: durInfo.durationMs,
      is_live: durInfo.isLive,
      volume_pct: volPct,
      playback_rate_bps: rateBps,
      seekable: seekable
    });
  }
  function mapErrorReason(err) {
    var name = err && err.name ? String(err.name) : '';
    if (name === 'NotAllowedError') return 'user-activation';
    if (name === 'NotSupportedError') return 'unsupported';
    if (name === 'InvalidStateError') return 'invalid-state';
    return 'failed';
  }
  window.__oxiMediaAction = function (targetDocId, targetMediaId, action, value) {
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
      if (action === 'seek-by') {
        if (!isStrictInt(value) || (value !== -10000 && value !== 10000)) {
          postResult(docId, targetMediaId, action, false, 'unsupported');
          return;
        }
        var curDur = readDurationInfo(el);
        var curPos = readPositionMs(el, curDur);
        if (curPos === null) {
          postResult(docId, targetMediaId, action, false, 'invalid-state');
          return;
        }
        var relRanges = readSeekableRanges(el, curDur);
        var relTarget = clampRelativeSeekMs(curPos, value, relRanges);
        if (relTarget === null) {
          postResult(docId, targetMediaId, action, false, 'unsupported');
          return;
        }
        el.currentTime = relTarget / 1000;
        if (posSub && posSub.mediaId === targetMediaId) emitPositionIfDue(el, false);
        postResult(docId, targetMediaId, action, true, '');
        return;
      }
      if (action === 'seek-to') {
        if (!isStrictInt(value) || value < 0 || value > MAX_POSITION_MS) {
          postResult(docId, targetMediaId, action, false, 'unsupported');
          return;
        }
        var absDur = readDurationInfo(el);
        if (absDur.isLive || absDur.durationMs === null) {
          postResult(docId, targetMediaId, action, false, 'unsupported');
          return;
        }
        var absRanges = readSeekableRanges(el, absDur);
        var absTarget = clampAbsoluteSeekMs(value, absRanges);
        if (absTarget === null) {
          postResult(docId, targetMediaId, action, false, 'unsupported');
          return;
        }
        el.currentTime = absTarget / 1000;
        if (posSub && posSub.mediaId === targetMediaId) emitPositionIfDue(el, false);
        postResult(docId, targetMediaId, action, true, '');
        return;
      }
      if (action === 'set-volume') {
        if (!isStrictInt(value) || value < 0 || value > 100) {
          postResult(docId, targetMediaId, action, false, 'unsupported');
          return;
        }
        if (value === 0) {
          rememberVolume(el);
          el.volume = 0;
        } else {
          el.volume = value / 100;
          lastVolume.set(el, el.volume);
          el.muted = false;
          if (document.__oxiMutedMedia) {
            document.__oxiMutedMedia.delete(el);
          }
        }
        reportElement(el, false);
        postResult(docId, targetMediaId, action, true, '');
        return;
      }
      if (action === 'set-rate') {
        if (!isStrictInt(value) || ALLOWED_RATES.indexOf(value) === -1) {
          postResult(docId, targetMediaId, action, false, 'unsupported');
          return;
        }
        if (readDurationInfo(el).isLive) {
          postResult(docId, targetMediaId, action, false, 'unsupported');
          return;
        }
        el.playbackRate = value / 100;
        reportElement(el, false);
        postResult(docId, targetMediaId, action, true, '');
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
  document.addEventListener('ratechange', onMediaEvent, true);
  document.addEventListener('durationchange', onMediaEvent, true);
  document.addEventListener('loadedmetadata', onMediaEvent, true);
  document.addEventListener('enterpictureinpicture', onMediaEvent, true);
  document.addEventListener('leavepictureinpicture', onMediaEvent, true);
  document.addEventListener('ended', onMediaEnd, true);
  document.addEventListener('emptied', onMediaEnd, true);
  document.addEventListener('abort', onMediaEnd, true);
  window.addEventListener('pagehide', function () {
    clearPosSub();
    posSeq = 0;
    tracked.clear();
    lastSent.clear();
    disconnectObserver();
    seq += 1;
    postRaw({ kind: 'media-state', doc_id: docId, media_id: '', seq: seq, event: 'pagehide' });
  });
  window.addEventListener('pageshow', function (e) {
    if (!e || !e.persisted) return;
    clearPosSub();
    docId = makeDocId();
    seq = 0;
    posSeq = 0;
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
            artist: String::new(),
            duration_ms: Some(120_000),
            is_live: false,
            volume_pct: Some(100),
            playback_rate_bps: Some(100),
            seekable_ranges: vec![SeekableRangeMs {
                start_ms: 0,
                end_ms: 120_000,
            }],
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
        assert!(js.contains("window.__oxiMediaPositionSub"));
        assert!(js.contains("window.__oxiMediaPositionUnsub"));
        assert!(js.contains("POS_INTERVAL_MS = 500"));
        assert!(js.contains("POS_SUB_TTL_MAX_MS = 4000"));
        assert!(js.contains("detachPosListeners"));
        assert!(js.contains("clampAbsoluteSeekMs"));
        assert!(js.contains("clampRelativeSeekMs"));
    }

    #[test]
    fn phase52_command_validation_rejects_invalid_numeric_inputs() {
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SeekByMs(-10_000))
            .unwrap()
            .contains("'seek-by',-10000"));
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SeekByMs(10_000))
            .unwrap()
            .contains("'seek-by',10000"));
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SeekByMs(5_000)).is_none());
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SeekByMs(0)).is_none());
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SeekByMs(i64::MAX)).is_none());

        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SeekToMs(45_000))
            .unwrap()
            .contains("'seek-to',45000"));
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SeekToMs(MEDIA_MAX_POSITION_MS + 1)).is_none());

        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SetVolumePct(0))
            .unwrap()
            .contains("'set-volume',0"));
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SetVolumePct(100)).is_some());
        assert!(build_media_action_script("d_1", "m_1", MediaCommand::SetVolumePct(101)).is_none());

        for bps in MEDIA_ALLOWED_RATES_BPS {
            assert!(build_media_action_script("d_1", "m_1", MediaCommand::SetPlaybackRateBps(bps)).is_some());
        }
        for bad in [0, 50, 74, 80, 110, 130, 225, 300, u16::MAX] {
            assert!(build_media_action_script("d_1", "m_1", MediaCommand::SetPlaybackRateBps(bad)).is_none());
        }

        assert!(validate_finite_seek_ms(f64::NAN).is_none());
        assert!(validate_finite_seek_ms(f64::INFINITY).is_none());
        assert!(validate_finite_seek_ms(-1.0).is_none());
        assert_eq!(validate_finite_seek_ms(12_345.4), Some(12_345));
        assert!(validate_finite_volume_pct(f64::NAN).is_none());
        assert!(validate_finite_volume_pct(f64::NEG_INFINITY).is_none());
        assert!(validate_finite_volume_pct(100.1).is_none());
        assert_eq!(validate_finite_volume_pct(0.0), Some(0));
        assert_eq!(validate_finite_volume_pct(75.0), Some(75));

        assert!(parse_wire_u64_ms(Some(&serde_json::json!(12000)), MEDIA_MAX_DURATION_MS) == Some(12000));
        assert!(parse_wire_u64_ms(Some(&serde_json::json!(12.5)), MEDIA_MAX_DURATION_MS).is_none());
        assert!(parse_wire_u64_ms(Some(&serde_json::json!(-5)), MEDIA_MAX_DURATION_MS).is_none());
        assert!(parse_wire_u64_ms(Some(&serde_json::json!("12000")), MEDIA_MAX_DURATION_MS).is_none());
        assert!(parse_wire_volume_pct(Some(&serde_json::json!(101))).is_none());
        assert_eq!(parse_wire_volume_pct(Some(&serde_json::json!(0))), Some(0));
        assert!(parse_wire_rate_bps(Some(&serde_json::json!(0))).is_none());
        assert!(parse_wire_rate_bps(Some(&serde_json::json!(1.25))).is_none());
        assert_eq!(parse_wire_rate_bps(Some(&serde_json::json!(125))), Some(125));

        assert!(build_media_position_sub_script("d_1", "m_1", 1, 4000).is_some());
        assert!(build_media_position_sub_script("d_1", "m_1", 0, 4000).is_none());
        assert!(build_media_position_sub_script("d_1", "m_1", 1, 4001).is_none());
        assert!(build_media_position_sub_script("d_1", "m_1", 1, 0).is_none());
        assert!(build_media_position_sub_script("bad'id", "m_1", 1, 4000).is_none());
        assert!(build_media_position_unsub_script("d_1", "m_1", 1).is_some());
        assert!(build_media_position_unsub_script("d_1", "m_1", 0).is_none());
    }

    #[test]
    fn phase52_seekable_gaps_and_live_stream_rules() {
        let ranges = vec![
            SeekableRangeMs { start_ms: 30_000, end_ms: 60_000 },
            SeekableRangeMs { start_ms: 0, end_ms: 10_000 },
            SeekableRangeMs { start_ms: 8_000, end_ms: 10_000 }, // overlapping
            SeekableRangeMs { start_ms: 50_000, end_ms: 40_000 }, // inverted
        ];
        let norm = normalize_seekable_ranges(&ranges, Some(60_000));
        assert_eq!(
            norm,
            vec![
                SeekableRangeMs { start_ms: 0, end_ms: 10_000 },
                SeekableRangeMs { start_ms: 30_000, end_ms: 60_000 },
            ]
        );
        // Absolute gap clamping
        assert_eq!(clamp_absolute_seek_ms(15_000, &norm, Some(60_000)), Some(10_000));
        assert_eq!(clamp_absolute_seek_ms(25_000, &norm, Some(60_000)), Some(30_000));
        assert_eq!(clamp_absolute_seek_ms(90_000, &norm, Some(60_000)), Some(60_000));
        assert_eq!(clamp_absolute_seek_ms(45_000, &norm, Some(60_000)), Some(45_000));
        assert_eq!(clamp_absolute_seek_ms(5_000, &[], Some(60_000)), None);
        // Relative gap clamping never stalls at gap boundaries
        assert_eq!(clamp_relative_seek_ms(5_000, 10_000, &norm, Some(60_000)), Some(10_000));
        assert_eq!(clamp_relative_seek_ms(10_000, 10_000, &norm, Some(60_000)), Some(30_000));
        assert_eq!(clamp_relative_seek_ms(30_000, -10_000, &norm, Some(60_000)), Some(10_000));
        assert_eq!(clamp_relative_seek_ms(35_000, -10_000, &norm, Some(60_000)), Some(30_000));
        assert_eq!(clamp_relative_seek_ms(55_000, 10_000, &norm, Some(60_000)), Some(60_000));
        assert_eq!(clamp_relative_seek_ms(4_000, -10_000, &norm, Some(60_000)), Some(0));

        // Live stream hides absolute timeline and speed; pure live also hides ±10s.
        let mut reg = MediaRegistry::default();
        let now = Instant::now();
        let mut live_ev = mk_event(1, "d_live", "m_1", 1, MediaEventKind::Update, MediaKind::Video, true, false, false, true);
        live_ev.is_live = true;
        live_ev.duration_ms = Some(99_000); // ignored when live
        live_ev.seekable_ranges = Vec::new();
        live_ev.artist = "Canlı Kanal".to_string();
        reg.apply_event(live_ev, true, now);
        let snap = reg.build_snapshot(Some(1), None, |_| {
            Some(MediaTabMeta {
                title: "Yayın".to_string(),
                host: "live.example".to_string(),
                incognito: false,
                tab_muted: false,
            })
        });
        let row = &snap.rows[0];
        assert!(row.is_live);
        assert_eq!(row.duration_ms, None);
        assert!(!row.can_seek_absolute());
        assert!(!row.can_seek_relative());
        assert!(!row.can_change_rate());
        assert!(row.subtitle.contains("Canlı"));
        assert!(row.subtitle.contains("Canlı Kanal"));
        let layout = media_panel_layout(&snap, 0.0);
        assert!(layout.rect_of(MediaTarget::SeekBar(0)).is_none());
        assert!(layout.rect_of(MediaTarget::SeekBack10(0)).is_none());
        assert!(layout.rect_of(MediaTarget::SeekForward10(0)).is_none());
        assert!(layout.rect_of(MediaTarget::SpeedDown(0)).is_none());
        assert!(layout.rect_of(MediaTarget::SpeedUp(0)).is_none());
        assert!(layout.rect_of(MediaTarget::VolumeBar(0)).is_some());

        // Unknown duration hides absolute timeline only
        let mut unk_ev = mk_event(2, "d_unk", "m_2", 1, MediaEventKind::Update, MediaKind::Audio, true, false, false, false);
        unk_ev.duration_ms = None;
        unk_ev.seekable_ranges = vec![SeekableRangeMs { start_ms: 0, end_ms: 30_000 }];
        let mut reg2 = MediaRegistry::default();
        reg2.apply_event(unk_ev, true, now);
        let snap2 = reg2.build_snapshot(Some(2), None, |_| {
            Some(MediaTabMeta {
                title: "Akış".to_string(),
                host: "stream.example".to_string(),
                incognito: false,
                tab_muted: false,
            })
        });
        assert!(!snap2.rows[0].can_seek_absolute());
        assert!(snap2.rows[0].can_seek_relative());
        assert!(snap2.rows[0].can_change_rate());
    }

    #[test]
    fn phase52_subscription_expiry_rebind_legacy_fallback_and_20_transitions() {
        let mut reg = MediaRegistry::default();
        let mut coord = MediaPositionCoordinator::default();
        let t0 = Instant::now();
        let k1 = MediaPlayerKey { tab_id: 1, doc_id: "d1".to_string(), media_id: "m1".to_string() };
        let k2 = MediaPlayerKey { tab_id: 2, doc_id: "d2".to_string(), media_id: "m2".to_string() };

        // Closed panel sends zero position subscription even when media-state arrives.
        reg.apply_event(mk_event(1, "d1", "m1", 1, MediaEventKind::Update, MediaKind::Video, true, false, false, true), false, t0);
        let closed_ops = coord.sync(false, true, reg.selected_key().cloned(), true, t0);
        assert!(closed_ops.subscribe.is_none());
        assert!(closed_ops.unsubscribe.is_none());
        assert!(coord.next_wait(t0).is_none());

        // Legacy fallback disables position subscriptions and hides enhanced UI.
        assert!(parse_legacy_controls_flag(Some("1")));
        assert!(parse_legacy_controls_flag(Some("legacy")));
        assert!(!parse_position_updates_enabled(true, None));
        assert!(!parse_position_updates_enabled(false, Some("1")));
        assert!(parse_position_updates_enabled(false, None));
        let legacy_ops = coord.sync(true, false, reg.selected_key().cloned(), false, t0);
        assert!(legacy_ops.subscribe.is_none());

        // Opening panel subscribes to selected player.
        let open_ops = coord.sync(true, true, Some(k1.clone()), false, t0);
        let (sub_key, sub_id_1, ttl) = open_ops.subscribe.expect("subscribe expected");
        assert_eq!(sub_key, k1);
        assert_eq!(ttl, MEDIA_POSITION_SUB_TTL_MS);
        assert!(coord.next_wait(t0).is_some());

        // Accepts fresh position, rejects stale seq and wrong sub_id.
        let pos1 = MediaPositionEvent {
            tab_id: 1, doc_id: "d1".to_string(), media_id: "m1".to_string(),
            sub_id: sub_id_1, seq: 1, position_ms: Some(15_000), duration_ms: Some(120_000),
            is_live: false, seekable_ranges: vec![SeekableRangeMs { start_ms: 0, end_ms: 120_000 }],
        };
        assert!(coord.accept_position(&pos1, t0 + std::time::Duration::from_millis(10)));
        assert!(reg.apply_position_update(pos1.clone()));
        assert!(!coord.accept_position(&pos1, t0 + std::time::Duration::from_millis(20)));
        let mut wrong_sub = pos1.clone();
        wrong_sub.sub_id = sub_id_1 + 99;
        wrong_sub.seq = 2;
        assert!(!coord.accept_position(&wrong_sub, t0 + std::time::Duration::from_millis(20)));

        // Expired subscription rejects updates until re-subscribed with a new sub_id.
        let after_ttl = t0 + std::time::Duration::from_millis(MEDIA_POSITION_SUB_TTL_MS + 1);
        let mut late_pos = pos1.clone();
        late_pos.seq = 3;
        assert!(!coord.accept_position(&late_pos, after_ttl));
        let rebind_ops = coord.sync(true, true, Some(k1.clone()), true, after_ttl);
        let (_, sub_id_2, _) = rebind_ops.subscribe.expect("rebind after expiry");
        assert_ne!(sub_id_2, sub_id_1);

        // Two players: PiP on non-selected player preserves selection!
        reg.apply_event(mk_event(2, "d2", "m2", 1, MediaEventKind::Update, MediaKind::Video, true, false, true, true), true, after_ttl);
        assert_eq!(reg.selected_key(), Some(&k1), "PiP on other player must not steal selection");

        // Selected player enters PiP -> reorders to top while keeping selection and focus identity!
        let snap_before = reg.build_snapshot(Some(1), None, |id| {
            Some(MediaTabMeta { title: format!("T{id}"), host: "v.example".to_string(), incognito: false, tab_muted: false })
        });
        reg.apply_event(mk_event(1, "d1", "m1", 2, MediaEventKind::Update, MediaKind::Video, true, false, true, true), true, after_ttl);
        assert_eq!(reg.selected_key(), Some(&k1));
        let snap_after = reg.build_snapshot(Some(1), None, |id| {
            Some(MediaTabMeta { title: format!("T{id}"), host: "v.example".to_string(), incognito: false, tab_muted: false })
        });
        let k1_pos_before = snap_before.rows.iter().position(|r| r.key == k1).unwrap();
        let k1_pos_after = snap_after.rows.iter().position(|r| r.key == k1).unwrap();
        assert_eq!(
            remap_media_target(&snap_before, &snap_after, MediaTarget::SeekBar(k1_pos_before)),
            Some(MediaTarget::SeekBar(k1_pos_after))
        );
        assert!(snap_after.rows[k1_pos_after].is_selected);

        // 20 rapid transitions (selection flips, PiP toggles, panel close/open, nav reset)
        let mut t = after_ttl;
        for step in 0..24u64 {
            t += std::time::Duration::from_millis(300);
            let sel = if step % 2 == 0 { k1.clone() } else { k2.clone() };
            assert!(reg.contains_key(&sel));
            let _ = reg.select(sel.clone());
            let pip_on = step % 3 == 0;
            let _ = reg.apply_event(
                mk_event(sel.tab_id, &sel.doc_id, &sel.media_id, step + 10, MediaEventKind::Update, MediaKind::Video, true, step % 4 == 0, pip_on, true),
                true,
                t,
            );
            assert_eq!(reg.selected_key(), Some(&sel));
            let panel_open = step % 5 != 0;
            let ops = coord.sync(panel_open, true, reg.selected_key().cloned(), true, t);
            if !panel_open {
                assert!(ops.subscribe.is_none());
            }
            assert_eq!(reg.count_for_tab(1), 1);
            assert_eq!(reg.count_for_tab(2), 1);
        }

        // Navigation retires old doc and invalidates old subscription.
        let _ = coord.sync(true, true, Some(k1.clone()), false, t);
        assert!(reg.reset_tab(1));
        assert!(reg.is_doc_retired(1, "d1"));
        assert!(!reg.apply_event(mk_event(1, "d1", "m1", 999, MediaEventKind::Update, MediaKind::Video, true, false, false, true), true, t));
        let nav_ops = coord.sync(true, true, reg.selected_key().cloned(), true, t);
        assert!(nav_ops.unsubscribe.is_some_and(|(k, _)| k == k1));
        assert_eq!(nav_ops.subscribe.unwrap().0, k2);
        let close_ops = coord.sync(false, true, reg.selected_key().cloned(), false, t);
        assert!(close_ops.unsubscribe.is_some_and(|(k, _)| k == k2));
        assert!(coord.active().is_none());
    }

    #[test]
    fn phase52_layout_hit_test_legacy_fallback_and_render_both_themes() {
        let mut reg = MediaRegistry::default();
        let now = Instant::now();
        let mut ev = mk_event(1, "d1", "v1", 1, MediaEventKind::Update, MediaKind::Video, true, false, false, true);
        ev.artist = "Sanatçı Adı".to_string();
        ev.duration_ms = Some(120_000);
        ev.seekable_ranges = vec![
            SeekableRangeMs { start_ms: 0, end_ms: 40_000 },
            SeekableRangeMs { start_ms: 60_000, end_ms: 120_000 },
        ];
        reg.apply_event(ev, true, now);
        let _ = reg.apply_position_update(MediaPositionEvent {
            tab_id: 1, doc_id: "d1".to_string(), media_id: "v1".to_string(),
            sub_id: 1, seq: 1, position_ms: Some(25_000), duration_ms: Some(120_000),
            is_live: false, seekable_ranges: vec![
                SeekableRangeMs { start_ms: 0, end_ms: 40_000 },
                SeekableRangeMs { start_ms: 60_000, end_ms: 120_000 },
            ],
        });
        let snap = reg.build_snapshot(Some(1), None, |_| {
            Some(MediaTabMeta { title: "Belgesel".to_string(), host: "v.example".to_string(), incognito: false, tab_muted: false })
        });
        let layout = media_panel_layout(&snap, 0.0);
        for item in &layout.items {
            if !matches!(item.target, MediaTarget::Select(_)) {
                assert_eq!(
                    layout.hit_test(item.rect.x + item.rect.w * 0.5, item.rect.y + item.rect.h * 0.5),
                    Some(item.target),
                    "hit_test mismatch for {:?}", item.target
                );
            }
        }
        let seek_rect = layout.rect_of(MediaTarget::SeekBar(0)).unwrap();
        // Clicking middle of gap (50s / 120s) snaps to nearest valid boundary (40s).
        assert_eq!(
            media_seek_x_to_ms(&snap.rows[0], seek_rect, seek_rect.x + seek_rect.w * (50.0 / 120.0)),
            Some(40_000)
        );
        let vol_rect = layout.rect_of(MediaTarget::VolumeBar(0)).unwrap();
        assert_eq!(media_volume_x_to_pct(vol_rect, vol_rect.x), 0);
        assert_eq!(media_volume_x_to_pct(vol_rect, vol_rect.right()), 100);

        let mut vp_cache = None;
        for palette in [ThemePalette::light(), ThemePalette::dark()] {
            let mut pm = Pixmap::new(layout.width.ceil() as u32, layout.height.ceil() as u32).unwrap();
            draw_media_panel(&mut pm, &snap, 0.0, Some(MediaTarget::SeekBar(0)), Some(MediaTarget::VolumeBar(0)), 1.0, &palette, &mut vp_cache);
            assert!(pm.pixels().iter().any(|p| p.alpha() > 0));
        }

        // Legacy fallback hides all Phase 52 controls and restores 88px row height.
        let legacy_snap = reg.build_snapshot_with_mode(Some(1), None, true, |_| {
            Some(MediaTabMeta { title: "Belgesel".to_string(), host: "v.example".to_string(), incognito: false, tab_muted: false })
        });
        let legacy_layout = media_panel_layout(&legacy_snap, 0.0);
        assert!(legacy_layout.rect_of(MediaTarget::SeekBar(0)).is_none());
        assert!(legacy_layout.rect_of(MediaTarget::VolumeBar(0)).is_none());
        assert!(legacy_layout.rect_of(MediaTarget::SpeedDown(0)).is_none());
        assert!(legacy_layout.height < layout.height);
    }

    #[test]
    fn phase52_review_fixes_filter_first_frame_and_scroll_to_selected() {
        // Finding 7: cross-tab position filter drops non-subscribed tab/sub_id before FIFO queue.
        let active = Some((2u32, 7u64));
        assert!(should_accept_media_position_filter(active, 2, 7));
        assert!(!should_accept_media_position_filter(active, 1, 7));
        assert!(!should_accept_media_position_filter(active, 2, 8));
        assert!(!should_accept_media_position_filter(None, 2, 7));
        let mut q = PendingMediaPositionQueue::default();
        let valid_ev = MediaPositionEvent {
            tab_id: 2,
            doc_id: "d2".to_string(),
            media_id: "m2".to_string(),
            sub_id: 7,
            seq: 1,
            position_ms: Some(12_000),
            duration_ms: Some(60_000),
            is_live: false,
            seekable_ranges: vec![SeekableRangeMs { start_ms: 0, end_ms: 60_000 }],
        };
        if should_accept_media_position_filter(active, valid_ev.tab_id, valid_ev.sub_id) {
            assert!(q.push(valid_ev.clone()));
        }
        // Spam from another tab is rejected before queue insertion so valid_ev is never evicted.
        for i in 1..=100u64 {
            let rogue_tab = 99u32;
            if should_accept_media_position_filter(active, rogue_tab, i) {
                let _ = q.push(MediaPositionEvent {
                    tab_id: rogue_tab,
                    doc_id: "dx".to_string(),
                    media_id: "mx".to_string(),
                    sub_id: i,
                    seq: 1,
                    position_ms: Some(0),
                    duration_ms: Some(10_000),
                    is_live: false,
                    seekable_ranges: Vec::new(),
                });
            }
        }
        let drained = q.drain();
        assert_eq!(drained, vec![valid_ev]);

        // First-frame gating: no position sub before frame 1, retain paused while opening.
        assert!(should_retain_paused_media(false, true, true));
        assert!(!should_retain_paused_media(false, true, false));
        assert!(!media_panel_ready_for_position_sub(true, true, false, true));
        assert!(media_panel_ready_for_position_sub(true, true, true, true));
        assert!(!media_panel_ready_for_position_sub(true, true, true, false));
        assert!(!media_panel_ready_for_position_sub(false, true, true, true));

        // Finding 6: with 6 players, selecting row 5 ensures initial focus scrolls into viewport.
        let mut reg = MediaRegistry::default();
        let now = Instant::now();
        for tab_id in 1..=6u32 {
            let playing = tab_id <= 5;
            reg.apply_event(
                mk_event(tab_id, &format!("d{tab_id}"), &format!("m{tab_id}"), 1, MediaEventKind::Update, MediaKind::Video, playing, false, false, true),
                true,
                now,
            );
        }
        let paused_key = MediaPlayerKey {
            tab_id: 6,
            doc_id: "d6".to_string(),
            media_id: "m6".to_string(),
        };
        assert!(reg.select(paused_key.clone()));
        let snap = reg.build_snapshot(Some(1), None, |id| {
            Some(MediaTabMeta { title: format!("Tab {id}"), host: "v.example".to_string(), incognito: false, tab_muted: false })
        });
        assert_eq!(snap.rows[5].key, paused_key);
        let init_target = initial_media_focus_target(&snap).expect("initial target");
        assert_eq!(init_target, MediaTarget::PlayPause(5));
        let scroll = ensure_media_target_visible(&snap, 0.0, init_target);
        assert!(scroll > 0.0, "expected panel scrolled down to reveal selected row 5");
        let layout = media_panel_layout(&snap, scroll);
        assert!(layout.rect_of(init_target).is_some(), "initial focus rect must be visible after scroll");

        // Finding 8: script reads seekable strictly after signature dedup.
        let js = media_controls_script();
        let dedup_idx = js.find("if (lastSent.get(id) === sig) return;").expect("dedup check");
        let seek_idx = js.find("var seekable = readSeekableRanges(el, durInfo);").expect("seekable call");
        assert!(seek_idx > dedup_idx, "readSeekableRanges must run after sig dedup");

        // Finding 4: disabled speed buttons are not in focus_targets.
        let mut reg_min = MediaRegistry::default();
        let mut ev_min = mk_event(1, "d1", "m1", 1, MediaEventKind::Update, MediaKind::Video, true, false, false, true);
        ev_min.playback_rate_bps = Some(MEDIA_MIN_RATE_BPS);
        reg_min.apply_event(ev_min, true, now);
        let snap_min = reg_min.build_snapshot(Some(1), None, |_| {
            Some(MediaTabMeta { title: "Min".to_string(), host: "v.example".to_string(), incognito: false, tab_muted: false })
        });
        let lay_min = media_panel_layout(&snap_min, 0.0);
        assert!(lay_min.rect_of(MediaTarget::SpeedDown(0)).is_some());
        assert!(!lay_min.can_focus(MediaTarget::SpeedDown(0)));
        assert!(lay_min.can_focus(MediaTarget::SpeedUp(0)));
    }

    #[test]
    fn honest_turkish_error_messages_explain_pip_and_play_fallback() {
        assert!(media_action_failure_message_tr("toggle-pip", "user-activation").contains("tıklama"));
        assert!(media_action_failure_message_tr("toggle-play", "user-activation").contains("tıklama"));
        assert!(media_action_failure_message_tr("toggle-pip", "unsupported").contains("desteklemiyor"));
        assert!(media_action_failure_message_tr("toggle-pip", "not-found").contains("güncellendi"));
    }
}
