//! Faz 46 İndirilenler ve Ayarlar hızlı panelleri — veri modeli, yerleşim,
//! hit-test, klavye gezinmesi ve tiny-skia çizimi.
//!
//! Bu modül pencere yönetiminden (`winit`/`softbuffer`) bağımsızdır; tüm mantık
//! ve çizim birim testleriyle doğrudan doğrulanabilir.

use crate::browser::{DownloadInterruptReason, DownloadItem, DownloadLiveSnapshot, DownloadState};
use crate::icons::draw_icon;
use crate::media_controls::MEDIA_PANEL_WIDTH;
use crate::navbar::{NavControl, NavRect, QuickAction};
use crate::render::{draw_ui_text, fill_rounded_rect, fit_text_exact, stroke_rounded_rect};
use crate::theme::{contrast_text_on, ThemeMode, ThemePalette};
use crate::types::{Color, TextAlign};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tiny_skia::{Pixmap, PixmapPaint, Transform};

/// Canlı indirme arayüz yenileme üst sınırı (en çok 4 Hz).
pub const LIVE_DOWNLOAD_UI_MIN_INTERVAL: Duration = Duration::from_millis(250);

pub const DOWNLOADS_PANEL_WIDTH: f32 = 368.0;
pub const SETTINGS_PANEL_WIDTH: f32 = 336.0;
pub const QUICK_DOWNLOADS_RECENT_LIMIT: usize = 5;
pub const QUICK_DOWNLOADS_MAX_VISIBLE_ROWS: usize = 6;
pub const PANEL_HEADER_HEIGHT: f32 = 48.0;
pub const PANEL_FOOTER_HEIGHT: f32 = 42.0;
pub const PANEL_PAD_X: f32 = 12.0;
pub const PANEL_GAP: f32 = 6.0;
pub const DOWNLOAD_ROW_HEIGHT: f32 = 70.0;
pub const EMPTY_CARD_HEIGHT: f32 = 92.0;
pub const NOTICE_BAR_HEIGHT: f32 = 26.0;
pub const DOWNLOADS_MAX_HEIGHT: f32 = 560.0;

const CLOSE_BTN_SIZE: f32 = 24.0;
const DIVIDER_H: f32 = 1.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuickPanelKind {
    Downloads,
    Settings,
    Media,
}

impl QuickPanelKind {
    pub const fn nav_control(self) -> NavControl {
        match self {
            Self::Downloads => NavControl::QuickAccess(QuickAction::Downloads),
            Self::Settings => NavControl::QuickAccess(QuickAction::Settings),
            Self::Media => NavControl::Media,
        }
    }

    pub const fn quick_action(self) -> Option<QuickAction> {
        match self {
            Self::Downloads => Some(QuickAction::Downloads),
            Self::Settings => Some(QuickAction::Settings),
            Self::Media => None,
        }
    }

    pub const fn title_tr(self) -> &'static str {
        match self {
            Self::Downloads => "İndirilenler",
            Self::Settings => "Hızlı Ayarlar",
            Self::Media => "Medya kontrolleri",
        }
    }

    pub const fn width(self) -> f32 {
        match self {
            Self::Downloads => DOWNLOADS_PANEL_WIDTH,
            Self::Settings => SETTINGS_PANEL_WIDTH,
            Self::Media => MEDIA_PANEL_WIDTH,
        }
    }

    pub const fn full_page_url(self) -> &'static str {
        match self {
            Self::Downloads => "about:downloads",
            Self::Settings => "about:settings",
            Self::Media => "",
        }
    }
}

/// Bilinen veya belirsiz indirme ilerleme durumu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadProgress {
    Indeterminate,
    Known { received: u64, total: Option<u64> },
}

/// Listede satırın güncel `Browser::profile.data.downloads` kaydıyla hâlâ eşleştiğini
/// doğrulamak için kullanılan parmak izi (aynı isimli dosyalar ve eşzamanlı değişimlere karşı).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadIdentity {
    pub url: String,
    pub path: Option<PathBuf>,
    pub state: DownloadState,
    pub started_at: u64,
}

impl DownloadIdentity {
    pub fn from_item(item: &DownloadItem) -> Self {
        Self {
            url: item.url.clone(),
            path: item.path.clone(),
            state: item.state.clone(),
            started_at: item.started_at,
        }
    }

    pub fn matches(&self, item: &DownloadItem) -> bool {
        self.url == item.url
            && self.path == item.path
            && self.state == item.state
            && self.started_at == item.started_at
    }
}

/// Canlı indirme ilerleme bildirimlerini en çok 4 Hz sıklıkla birleştirir;
/// bitiş/iptal gibi son durumları beklemeden hemen iletir.
#[derive(Debug, Default)]
pub struct DownloadUiThrottle {
    dirty_ops: HashSet<u64>,
    last_emit: Option<Instant>,
    pending: bool,
    has_immediate: bool,
    structural_dirty: bool,
}

impl DownloadUiThrottle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parça ilerlemesini kaydeder. Hemen olay gönderilmesi gerekiyorsa `true` döner.
    pub fn record_progress(&mut self, op_id: u64, now: Instant) -> bool {
        self.dirty_ops.insert(op_id);
        let ready_now = self
            .last_emit
            .is_none_or(|prev| now.saturating_duration_since(prev) >= LIVE_DOWNLOAD_UI_MIN_INTERVAL);
        if ready_now {
            self.has_immediate = true;
            self.pending = false;
            self.last_emit = Some(now);
            true
        } else {
            self.pending = true;
            false
        }
    }

    /// Bitiş, iptal veya hata gibi son durumu gecikmesiz işaretle.
    pub fn record_immediate(&mut self, op_id: u64, now: Instant) {
        self.dirty_ops.insert(op_id);
        self.has_immediate = true;
        self.pending = false;
        self.last_emit = Some(now);
    }

    /// Yeni kayıt eklendiğini/silindiğini işaretler (liste yapısı değişimi).
    pub fn record_structural(&mut self, now: Instant) {
        self.structural_dirty = true;
        self.has_immediate = true;
        self.pending = false;
        self.last_emit = Some(now);
    }

    /// Bir sonraki birleştirilmiş çizim için beklenecek süre (boşta `None`).
    pub fn next_wait(&self, now: Instant) -> Option<Duration> {
        if self.has_immediate {
            return Some(Duration::ZERO);
        }
        if !self.pending {
            return None;
        }
        let target = self.last_emit? + LIVE_DOWNLOAD_UI_MIN_INTERVAL;
        Some(target.saturating_duration_since(now))
    }

    /// Zamanı gelmiş veya anlık işaretlenmiş değişiklikleri tüketir.
    pub fn take_ready(&mut self, now: Instant) -> Option<(Vec<u64>, bool)> {
        let elapsed_ok = self.pending
            && self
                .last_emit
                .is_none_or(|prev| now.saturating_duration_since(prev) >= LIVE_DOWNLOAD_UI_MIN_INTERVAL);
        if !self.has_immediate && !elapsed_ok {
            return None;
        }
        self.has_immediate = false;
        self.pending = false;
        self.last_emit = Some(now);
        let structural = std::mem::take(&mut self.structural_dirty);
        let mut ops: Vec<u64> = self.dirty_ops.drain().collect();
        ops.sort_unstable();
        Some((ops, structural))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickDownloadRow {
    pub source_idx: usize,
    pub identity: DownloadIdentity,
    pub display_name: String,
    pub subtitle: String,
    pub status_label: String,
    pub file_exists: bool,
    pub progress: Option<DownloadProgress>,
    pub live_speed_bps: Option<u64>,
    pub live_eta_secs: Option<u64>,
    pub can_cancel: bool,
    pub cancel_op_id: Option<u64>,
    pub can_reveal: bool,
    pub can_remove: bool,
    pub is_duplicate_name: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QuickDownloadsSnapshot {
    pub rows: Vec<QuickDownloadRow>,
    pub total_count: usize,
    pub active_count: usize,
    pub completed_count: usize,
    pub failed_count: usize,
    pub hidden_count: usize,
    pub incognito: bool,
    pub notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QuickSettingsSnapshot {
    pub theme_mode: ThemeMode,
    pub vertical_tabs: bool,
    pub download_dir: String,
    pub download_dir_is_custom: bool,
    pub notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickPanelAction {
    Close,
    CancelDownload {
        op_id: u64,
        source_idx: usize,
        identity: DownloadIdentity,
    },
    RevealDownload {
        source_idx: usize,
        identity: DownloadIdentity,
    },
    RemoveDownload {
        source_idx: usize,
        identity: DownloadIdentity,
    },
    ClearCompletedDownloads,
    OpenFullDownloads,
    SetTheme(ThemeMode),
    ToggleVerticalTabs,
    PickDownloadDir,
    ResetDownloadDir,
    OpenFullSettings,
    MediaSelect(usize),
    MediaReturn(usize),
    MediaPlayPause(usize),
    MediaMute(usize),
    MediaPip(usize),
    MediaSeekBack10(usize),
    MediaSeekForward10(usize),
    MediaSeekTo {
        pos: usize,
        position_ms: u64,
    },
    MediaSetVolume {
        pos: usize,
        volume_pct: u8,
    },
    MediaStepVolume {
        pos: usize,
        up: bool,
    },
    MediaSpeedDown(usize),
    MediaSpeedUp(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuickPanelTarget {
    Close,
    DownloadCancel(usize),
    DownloadReveal(usize),
    DownloadRemove(usize),
    ClearCompleted,
    OpenFullDownloads,
    ThemeSystem,
    ThemeLight,
    ThemeDark,
    ToggleVerticalTabs,
    PickDownloadDir,
    ResetDownloadDir,
    OpenFullSettings,
    MediaSelect(usize),
    MediaReturn(usize),
    MediaPlayPause(usize),
    MediaMute(usize),
    MediaPip(usize),
    MediaSeekBar(usize),
    MediaSeekBack10(usize),
    MediaSeekForward10(usize),
    MediaVolumeBar(usize),
    MediaSpeedDown(usize),
    MediaSpeedUp(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutItem {
    pub target: QuickPanelTarget,
    pub rect: NavRect,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuickPanelLayout {
    pub width: f32,
    pub height: f32,
    pub viewport: Option<NavRect>,
    pub content_height: f32,
    pub max_scroll: f32,
    pub scroll_offset: f32,
    pub items: Vec<LayoutItem>,
    pub focus_targets: Vec<QuickPanelTarget>,
    pub rows: Vec<(usize, NavRect)>,
}

impl QuickPanelLayout {
    pub fn hit_test(&self, mx: f32, my: f32) -> Option<QuickPanelTarget> {
        self.items
            .iter()
            .rev()
            .find(|item| item.rect.contains(mx, my))
            .map(|item| item.target)
    }

    pub fn rect_of(&self, target: QuickPanelTarget) -> Option<NavRect> {
        self.items
            .iter()
            .find(|item| item.target == target)
            .map(|item| item.rect)
    }

    pub fn can_focus(&self, target: QuickPanelTarget) -> bool {
        self.focus_targets.contains(&target)
    }

    pub fn focus_order(&self) -> Vec<QuickPanelTarget> {
        self.focus_targets.clone()
    }

    pub fn step_focus(
        &self,
        current: Option<QuickPanelTarget>,
        forward: bool,
    ) -> Option<QuickPanelTarget> {
        let order = self.focus_order();
        if order.is_empty() {
            return None;
        }
        let len = order.len();
        let next = match order.iter().position(|&t| Some(t) == current) {
            Some(i) if forward => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None if forward => 0,
            None => len - 1,
        };
        Some(order[next])
    }
}

/// Türkçe ondalık virgülüyle okunaklı bayt biçimlendirmesi.
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format_unit_tr(b / KB, "KB")
    } else if b < GB {
        format_unit_tr(b / MB, "MB")
    } else {
        format_unit_tr(b / GB, "GB")
    }
}

fn format_unit_tr(value: f64, unit: &str) -> String {
    if value >= 100.0 {
        format!("{:.0} {unit}", value)
    } else {
        format!("{:.1} {unit}", value).replace('.', ",")
    }
}

/// Türkçe kısa kalan süre biçimlendirmesi.
pub fn format_eta_tr(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} sn kaldı")
    } else if secs < 3600 {
        let mins = secs / 60;
        let rem = secs % 60;
        if rem == 0 {
            format!("{mins} dk kaldı")
        } else {
            format!("{mins} dk {rem} sn kaldı")
        }
    } else {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        if mins == 0 {
            format!("{hours} sa kaldı")
        } else {
            format!("{hours} sa {mins} dk kaldı")
        }
    }
}

/// Canlı indirme ilerleme metni ve opsiyonel `0.0..=1.0` oranı üretir.
/// Hız yalnızca biliniyorsa, tahmini kalan süre ise toplam boyut ve kararlı hız varsa eklenir.
pub fn format_live_download_progress(
    progress: DownloadProgress,
    speed_bps: Option<u64>,
    eta_secs: Option<u64>,
) -> (String, Option<f32>) {
    match progress {
        DownloadProgress::Indeterminate => ("İndiriliyor · ilerleme bilinmiyor".to_string(), None),
        DownloadProgress::Known {
            received,
            total: Some(total),
        } if total > 0 => {
            let clamped = received.min(total);
            let frac = (clamped as f64 / total as f64).clamp(0.0, 1.0) as f32;
            let pct = (frac * 100.0).round() as u32;
            let mut label = if clamped >= total {
                format!("%{pct} · {}", format_bytes(total))
            } else {
                format!("%{pct} · {} / {}", format_bytes(clamped), format_bytes(total))
            };
            if let Some(bps) = speed_bps.filter(|&v| v > 0) {
                label.push_str(" · ");
                label.push_str(&format_bytes(bps));
                label.push_str("/sn");
                if clamped < total {
                    if let Some(eta) = eta_secs {
                        label.push_str(" · ");
                        label.push_str(&format_eta_tr(eta));
                    }
                }
            }
            (label, Some(frac))
        }
        DownloadProgress::Known { received, .. } => {
            let mut label = if speed_bps.is_some_and(|v| v > 0) {
                format!("{} alındı", format_bytes(received))
            } else {
                format!("İndiriliyor · {} alındı", format_bytes(received))
            };
            if let Some(bps) = speed_bps.filter(|&v| v > 0) {
                label.push_str(" · ");
                label.push_str(&format_bytes(bps));
                label.push_str("/sn");
            }
            (label, None)
        }
    }
}

/// İndirme ilerleme metni ve opsiyonel `0.0..=1.0` oranı üretir.
/// Toplam boyut bilinmiyorsa oran `None` döner (belirsiz ilerleme çubuğu).
pub fn format_download_progress(progress: DownloadProgress) -> (String, Option<f32>) {
    match progress {
        DownloadProgress::Indeterminate => ("İndiriliyor · ilerleme bilinmiyor".to_string(), None),
        DownloadProgress::Known {
            received,
            total: Some(total),
        } if total > 0 => {
            let clamped = received.min(total);
            let remaining = total.saturating_sub(clamped);
            let frac = (clamped as f64 / total as f64).clamp(0.0, 1.0) as f32;
            let pct = (frac * 100.0).round() as u32;
            let label = if remaining == 0 {
                format!("%{pct} · {}", format_bytes(total))
            } else {
                format!("%{pct} · {} kaldı", format_bytes(remaining))
            };
            (label, Some(frac))
        }
        DownloadProgress::Known { received, .. } => (
            format!("İndiriliyor · {} alındı", format_bytes(received)),
            None,
        ),
    }
}

pub fn extract_download_name(item: &DownloadItem) -> String {
    if let Some(name) = item
        .path
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return name.to_string();
    }
    if let Ok(parsed) = url::Url::parse(&item.url) {
        if let Some(seg) = parsed
            .path_segments()
            .and_then(|segments| segments.rev().find(|s| !s.trim().is_empty()))
        {
            return seg.to_string();
        }
    }
    "Dosya".to_string()
}

pub fn extract_source_hint(item: &DownloadItem) -> String {
    if let Ok(parsed) = url::Url::parse(&item.url) {
        if let Some(host) = parsed.host_str().filter(|h| !h.is_empty()) {
            return host.to_string();
        }
    }
    if let Some(parent) = item
        .path
        .as_deref()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
    {
        return parent.to_string();
    }
    "Yerel indirme".to_string()
}

fn parent_folder_label(path: Option<&Path>) -> Option<String> {
    path.and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

/// UTF-8 güvenli orta kısaltma (`C:\Users\...\Downloads`).
pub fn compact_path_display(path: &str, max_chars: usize) -> String {
    if max_chars <= 4 {
        return path.chars().take(max_chars).collect();
    }
    let char_count = path.chars().count();
    if char_count <= max_chars {
        return path.to_string();
    }
    let head_len = (max_chars - 1) / 3;
    let tail_len = max_chars - 1 - head_len;
    let head: String = path.chars().take(head_len).collect();
    let tail: String = path
        .chars()
        .skip(char_count.saturating_sub(tail_len))
        .collect();
    format!("{head}…{tail}")
}

/// Etkin tüm indirmeler (en yeni üstte) + en son `QUICK_DOWNLOADS_RECENT_LIMIT` (5)
/// tamamlanan/başarısız kayıttan hızlı panel anlık görüntüsü oluşturur.
///
/// Canlı indirme telemetrisi bulunmadığında etkin kayıtlarda belirsiz ilerleme gösterilir
/// ve desteklenmeyen iptal eylemi gizlenir.
pub fn build_quick_downloads_snapshot<F>(
    downloads: &[DownloadItem],
    incognito: bool,
    notice: Option<String>,
    file_exists: F,
) -> QuickDownloadsSnapshot
where
    F: Fn(&Path) -> bool,
{
    build_quick_downloads_snapshot_with_live(
        downloads,
        |_, _| None,
        incognito,
        notice,
        file_exists,
    )
}

/// `DownloadItem` dışında bellekte tutulan canlı ilerleme ve iptal yeteneğini de
/// dahil ederek hızlı indirme paneli anlık görüntüsü oluşturur.
pub fn build_quick_downloads_snapshot_with_live<L, F>(
    downloads: &[DownloadItem],
    live_for_index: L,
    incognito: bool,
    notice: Option<String>,
    file_exists: F,
) -> QuickDownloadsSnapshot
where
    L: Fn(usize, &DownloadItem) -> Option<DownloadLiveSnapshot>,
    F: Fn(&Path) -> bool,
{
    let mut active_indices = Vec::new();
    let mut recent_indices = Vec::new();
    let mut completed_count = 0usize;
    let mut failed_count = 0usize;

    for (idx, item) in downloads.iter().enumerate().rev() {
        match item.state {
            DownloadState::InProgress => active_indices.push(idx),
            DownloadState::Completed => {
                completed_count += 1;
                if recent_indices.len() < QUICK_DOWNLOADS_RECENT_LIMIT {
                    recent_indices.push(idx);
                }
            }
            DownloadState::Failed => {
                failed_count += 1;
                if recent_indices.len() < QUICK_DOWNLOADS_RECENT_LIMIT {
                    recent_indices.push(idx);
                }
            }
        }
    }

    let active_count = active_indices.len();
    let selected: Vec<usize> = active_indices.into_iter().chain(recent_indices).collect();

    let mut name_counts: HashMap<String, usize> = HashMap::new();
    let names: Vec<String> = selected
        .iter()
        .map(|&idx| {
            let name = extract_download_name(&downloads[idx]);
            *name_counts.entry(name.to_lowercase()).or_insert(0) += 1;
            name
        })
        .collect();

    let mut rows = Vec::with_capacity(selected.len());
    for (pos, &source_idx) in selected.iter().enumerate() {
        let item = &downloads[source_idx];
        let display_name = names[pos].clone();
        let is_duplicate_name = name_counts
            .get(&display_name.to_lowercase())
            .is_some_and(|&c| c > 1);
        let source_hint = extract_source_hint(item);
        let parent_hint = parent_folder_label(item.path.as_deref());

        let live = live_for_index(source_idx, item);

        let (
            exists,
            status_label,
            progress,
            live_speed_bps,
            live_eta_secs,
            can_cancel,
            cancel_op_id,
            can_reveal,
            can_remove,
        ) = match item.state {
            DownloadState::InProgress => {
                let (prog, speed_bps, eta_secs, cancelable, op_id) = match live {
                    Some(info) => {
                        let prog = match info.received_bytes {
                            Some(received) => DownloadProgress::Known {
                                received,
                                total: info.total_bytes,
                            },
                            None => DownloadProgress::Indeterminate,
                        };
                        let op_id = info.can_cancel.then_some(info.op_id);
                        (prog, info.speed_bps, info.eta_secs, info.can_cancel, op_id)
                    }
                    None => (DownloadProgress::Indeterminate, None, None, false, None),
                };
                let (label, _) = format_live_download_progress(prog, speed_bps, eta_secs);
                (
                    false,
                    label,
                    Some(prog),
                    speed_bps,
                    eta_secs,
                    cancelable,
                    op_id,
                    false,
                    false,
                )
            }
            DownloadState::Completed => match item.path.as_deref() {
                None => (
                    false,
                    "Dosya yolu kayıtlı değil".to_string(),
                    None,
                    None,
                    None,
                    false,
                    None,
                    false,
                    true,
                ),
                Some(path) if file_exists(path) => (
                    true,
                    "Tamamlandı".to_string(),
                    None,
                    None,
                    None,
                    false,
                    None,
                    true,
                    true,
                ),
                Some(_) => (
                    false,
                    "Dosya diskte bulunamadı".to_string(),
                    None,
                    None,
                    None,
                    false,
                    None,
                    false,
                    true,
                ),
            },
            DownloadState::Failed => {
                let label = match live.and_then(|info| {
                    info.interrupt_reason
                        .label_tr()
                        .map(|reason| (info.interrupt_reason, reason))
                }) {
                    Some((DownloadInterruptReason::Interrupted, _)) => "Kesildi".to_string(),
                    Some((DownloadInterruptReason::UserCanceled, _)) => "İptal edildi".to_string(),
                    Some((_, reason)) => format!("Başarısız · {reason}"),
                    None => "Başarısız · tamamlanamadı".to_string(),
                };
                (false, label, None, None, None, false, None, false, true)
            }
        };

        let subtitle = if is_duplicate_name {
            match parent_hint {
                Some(ref folder) if !folder.eq_ignore_ascii_case(&source_hint) => {
                    format!("{source_hint} · {folder} · #{}", source_idx + 1)
                }
                _ => format!("{source_hint} · kayıt #{}", source_idx + 1),
            }
        } else if item.state == DownloadState::Completed && item.path.is_none() {
            source_hint
        } else if let Some(folder) = parent_hint {
            if folder.eq_ignore_ascii_case(&source_hint) {
                source_hint
            } else {
                format!("{source_hint} · {folder}")
            }
        } else {
            source_hint
        };

        rows.push(QuickDownloadRow {
            source_idx,
            identity: DownloadIdentity::from_item(item),
            display_name,
            subtitle,
            status_label,
            file_exists: exists,
            progress,
            live_speed_bps,
            live_eta_secs,
            can_cancel,
            cancel_op_id,
            can_reveal,
            can_remove,
            is_duplicate_name,
        });
    }

    let hidden_count = downloads.len().saturating_sub(rows.len());
    QuickDownloadsSnapshot {
        rows,
        total_count: downloads.len(),
        active_count,
        completed_count,
        failed_count,
        hidden_count,
        incognito,
        notice,
    }
}

pub fn build_quick_settings_snapshot(
    theme_mode: ThemeMode,
    vertical_tabs: bool,
    custom_download_dir: Option<&Path>,
    effective_download_dir: &Path,
    notice: Option<String>,
) -> QuickSettingsSnapshot {
    QuickSettingsSnapshot {
        theme_mode,
        vertical_tabs,
        download_dir: effective_download_dir.display().to_string(),
        download_dir_is_custom: custom_download_dir.is_some(),
        notice,
    }
}

/// Açılan hızlı paneli düğmenin sağ kenarına hizalar ve monitör içine sıkıştırır.
pub fn compute_quick_panel_position(
    main_pos_x: i32,
    main_pos_y: i32,
    scale: f64,
    anchor: NavRect,
    panel_w: f32,
    panel_h: f32,
    monitor_bounds: Option<(i32, i32, i32, i32)>,
) -> (i32, i32) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let popup_w_px = (panel_w as f64 * s).round() as i32;
    let popup_h_px = (panel_h as f64 * s).round() as i32;

    let logical_x = (anchor.right() - panel_w).max(8.0);
    let logical_y = anchor.bottom() + 6.0;
    let mut x = main_pos_x + (logical_x as f64 * s).round() as i32;
    let mut y = main_pos_y + (logical_y as f64 * s).round() as i32;

    if let Some((mx, my, mw, mh)) = monitor_bounds {
        let min_x = mx + 4;
        let max_x = mx + mw - popup_w_px - 4;
        let min_y = my + 4;
        let max_y = my + mh - popup_h_px - 4;
        if max_x >= min_x {
            x = x.clamp(min_x, max_x);
        }
        if max_y >= min_y {
            y = y.clamp(min_y, max_y);
        }
    }

    (x, y)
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

pub fn downloads_layout(snapshot: &QuickDownloadsSnapshot, scroll_offset: f32) -> QuickPanelLayout {
    let w = DOWNLOADS_PANEL_WIDTH;
    let mut items = Vec::new();
    let mut focus_targets = Vec::new();
    let mut rows = Vec::new();

    let close_rect = NavRect::new(
        w - PANEL_PAD_X - CLOSE_BTN_SIZE,
        (PANEL_HEADER_HEIGHT - CLOSE_BTN_SIZE) * 0.5,
        CLOSE_BTN_SIZE,
        CLOSE_BTN_SIZE,
    );
    items.push(LayoutItem {
        target: QuickPanelTarget::Close,
        rect: close_rect,
    });
    focus_targets.push(QuickPanelTarget::Close);

    let mut y = PANEL_HEADER_HEIGHT + DIVIDER_H;
    if snapshot.incognito {
        y += NOTICE_BAR_HEIGHT;
    }
    if snapshot.notice.is_some() {
        y += NOTICE_BAR_HEIGHT;
    }
    y += 8.0; // top body pad

    let body_top = y;
    let inner_w = w - PANEL_PAD_X * 2.0;

    let (vp_height, content_height, clamped_scroll) = if snapshot.rows.is_empty() {
        (EMPTY_CARD_HEIGHT, EMPTY_CARD_HEIGHT, 0.0)
    } else {
        let count = snapshot.rows.len();
        let ch = count as f32 * DOWNLOAD_ROW_HEIGHT + (count.saturating_sub(1)) as f32 * PANEL_GAP;
        let max_by_rows = QUICK_DOWNLOADS_MAX_VISIBLE_ROWS as f32 * DOWNLOAD_ROW_HEIGHT
            + (QUICK_DOWNLOADS_MAX_VISIBLE_ROWS.saturating_sub(1)) as f32 * PANEL_GAP;
        let overhead = body_top + 8.0 + DIVIDER_H + PANEL_FOOTER_HEIGHT;
        let max_by_height = (DOWNLOADS_MAX_HEIGHT - overhead).max(DOWNLOAD_ROW_HEIGHT);
        let vh = ch.min(max_by_rows).min(max_by_height);
        let max_s = (ch - vh).max(0.0);
        let scroll = if scroll_offset.is_finite() {
            scroll_offset.clamp(0.0, max_s)
        } else {
            0.0
        };
        (vh, ch, scroll)
    };

    let viewport = NavRect::new(PANEL_PAD_X, body_top, inner_w, vp_height);
    let max_scroll = (content_height - vp_height).max(0.0);

    let mut ry = body_top - clamped_scroll;
    for (pos, row) in snapshot.rows.iter().enumerate() {
        let row_rect = NavRect::new(PANEL_PAD_X, ry, inner_w, DOWNLOAD_ROW_HEIGHT);
        rows.push((pos, row_rect));

        if row.can_cancel {
            focus_targets.push(QuickPanelTarget::DownloadCancel(pos));
            let cancel_rect = NavRect::new(row_rect.right() - 8.0 - 54.0, row_rect.y + 7.0, 54.0, 22.0);
            if let Some(clipped) = clip_rect_to_viewport(cancel_rect, viewport) {
                items.push(LayoutItem {
                    target: QuickPanelTarget::DownloadCancel(pos),
                    rect: clipped,
                });
            }
        }
        if row.can_reveal {
            focus_targets.push(QuickPanelTarget::DownloadReveal(pos));
            let reveal_w = 104.0;
            let reveal_h = 22.0;
            let reveal_rect = NavRect::new(
                row_rect.right() - 8.0 - reveal_w,
                row_rect.y + 41.0,
                reveal_w,
                reveal_h,
            );
            if let Some(clipped) = clip_rect_to_viewport(reveal_rect, viewport) {
                items.push(LayoutItem {
                    target: QuickPanelTarget::DownloadReveal(pos),
                    rect: clipped,
                });
            }
        }
        if row.can_remove && !row.can_cancel {
            focus_targets.push(QuickPanelTarget::DownloadRemove(pos));
            let rm_rect = NavRect::new(row_rect.right() - 8.0 - 24.0, row_rect.y + 7.0, 24.0, 24.0);
            if let Some(clipped) = clip_rect_to_viewport(rm_rect, viewport) {
                items.push(LayoutItem {
                    target: QuickPanelTarget::DownloadRemove(pos),
                    rect: clipped,
                });
            }
        }

        ry += DOWNLOAD_ROW_HEIGHT + PANEL_GAP;
    }

    let footer_y = body_top + vp_height + 8.0 + DIVIDER_H;
    let total_h = footer_y + PANEL_FOOTER_HEIGHT;

    let clear_w = 152.0;
    let btn_h = 28.0;
    let btn_y = footer_y + (PANEL_FOOTER_HEIGHT - btn_h) * 0.5;
    if snapshot.completed_count > 0 {
        items.push(LayoutItem {
            target: QuickPanelTarget::ClearCompleted,
            rect: NavRect::new(PANEL_PAD_X, btn_y, clear_w, btn_h),
        });
        focus_targets.push(QuickPanelTarget::ClearCompleted);
    }
    let full_w = if snapshot.completed_count > 0 {
        inner_w - clear_w - 8.0
    } else {
        inner_w
    };
    let full_x = if snapshot.completed_count > 0 {
        PANEL_PAD_X + clear_w + 8.0
    } else {
        PANEL_PAD_X
    };
    items.push(LayoutItem {
        target: QuickPanelTarget::OpenFullDownloads,
        rect: NavRect::new(full_x, btn_y, full_w, btn_h),
    });
    focus_targets.push(QuickPanelTarget::OpenFullDownloads);

    QuickPanelLayout {
        width: w,
        height: total_h,
        viewport: Some(viewport),
        content_height,
        max_scroll,
        scroll_offset: clamped_scroll,
        items,
        focus_targets,
        rows,
    }
}

/// Klavye odağı görünüm dışındaki bir indirme satırına geçtiğinde kaydırmayı ayarlar.
pub fn ensure_target_visible(
    snapshot: &QuickDownloadsSnapshot,
    current_scroll: f32,
    target: QuickPanelTarget,
) -> f32 {
    let row_pos = match target {
        QuickPanelTarget::DownloadCancel(i)
        | QuickPanelTarget::DownloadReveal(i)
        | QuickPanelTarget::DownloadRemove(i) => i,
        _ => return current_scroll,
    };
    let base = downloads_layout(snapshot, current_scroll);
    let Some(vp) = base.viewport else {
        return current_scroll;
    };
    let row_top = row_pos as f32 * (DOWNLOAD_ROW_HEIGHT + PANEL_GAP);
    let row_bottom = row_top + DOWNLOAD_ROW_HEIGHT;
    let mut next = base.scroll_offset;
    if row_top < next {
        next = row_top;
    } else if row_bottom > next + vp.h {
        next = row_bottom - vp.h;
    }
    next.clamp(0.0, base.max_scroll)
}

pub fn settings_layout(snapshot: &QuickSettingsSnapshot) -> QuickPanelLayout {
    let w = SETTINGS_PANEL_WIDTH;
    let inner_w = w - PANEL_PAD_X * 2.0;
    let mut items = Vec::new();

    items.push(LayoutItem {
        target: QuickPanelTarget::Close,
        rect: NavRect::new(
            w - PANEL_PAD_X - CLOSE_BTN_SIZE,
            (PANEL_HEADER_HEIGHT - CLOSE_BTN_SIZE) * 0.5,
            CLOSE_BTN_SIZE,
            CLOSE_BTN_SIZE,
        ),
    });

    let mut y = PANEL_HEADER_HEIGHT + DIVIDER_H;
    if snapshot.notice.is_some() {
        y += NOTICE_BAR_HEIGHT;
    }
    y += 10.0;

    // Tema seçici (Sistem / Açık / Koyu)
    let seg_track_y = y + 20.0;
    let seg_track_h = 34.0;
    let seg_pad = 3.0;
    let seg_gap = 2.0;
    let seg_w = (inner_w - seg_pad * 2.0 - seg_gap * 2.0) / 3.0;
    let seg_h = seg_track_h - seg_pad * 2.0;
    let seg_y = seg_track_y + seg_pad;
    for (idx, target) in [
        QuickPanelTarget::ThemeSystem,
        QuickPanelTarget::ThemeLight,
        QuickPanelTarget::ThemeDark,
    ]
    .into_iter()
    .enumerate()
    {
        let sx = PANEL_PAD_X + seg_pad + idx as f32 * (seg_w + seg_gap);
        items.push(LayoutItem {
            target,
            rect: NavRect::new(sx, seg_y, seg_w, seg_h),
        });
    }
    y = seg_track_y + seg_track_h + 10.0;

    // Dikey sekmeler kartı
    let vtab_h = 54.0;
    items.push(LayoutItem {
        target: QuickPanelTarget::ToggleVerticalTabs,
        rect: NavRect::new(PANEL_PAD_X, y, inner_w, vtab_h),
    });
    y += vtab_h + 8.0;

    // İndirme klasörü kartı
    let dir_card_h = 82.0;
    let btn_y = y + 49.0;
    let btn_h = 24.0;
    items.push(LayoutItem {
        target: QuickPanelTarget::PickDownloadDir,
        rect: NavRect::new(PANEL_PAD_X + 10.0, btn_y, 92.0, btn_h),
    });
    if snapshot.download_dir_is_custom {
        items.push(LayoutItem {
            target: QuickPanelTarget::ResetDownloadDir,
            rect: NavRect::new(PANEL_PAD_X + 108.0, btn_y, 84.0, btn_h),
        });
    }
    y += dir_card_h + 10.0;

    let footer_y = y + DIVIDER_H;
    let total_h = footer_y + PANEL_FOOTER_HEIGHT;
    items.push(LayoutItem {
        target: QuickPanelTarget::OpenFullSettings,
        rect: NavRect::new(PANEL_PAD_X, footer_y + 7.0, inner_w, 28.0),
    });

    let focus_targets = items.iter().map(|item| item.target).collect();

    QuickPanelLayout {
        width: w,
        height: total_h,
        viewport: None,
        content_height: total_h,
        max_scroll: 0.0,
        scroll_offset: 0.0,
        items,
        focus_targets,
        rows: Vec::new(),
    }
}

pub fn layout_for(
    kind: QuickPanelKind,
    downloads: &QuickDownloadsSnapshot,
    settings: &QuickSettingsSnapshot,
    scroll_offset: f32,
) -> QuickPanelLayout {
    match kind {
        QuickPanelKind::Downloads => downloads_layout(downloads, scroll_offset),
        QuickPanelKind::Settings => settings_layout(settings),
        QuickPanelKind::Media => QuickPanelLayout {
            width: MEDIA_PANEL_WIDTH,
            height: 160.0,
            content_height: 0.0,
            rows: Vec::new(),
            viewport: None,
            scroll_offset: 0.0,
            max_scroll: 0.0,
            items: Vec::new(),
            focus_targets: Vec::new(),
        },
    }
}

/// Satır sırasından bağımsız olarak `DownloadIdentity` eşleşen satırın güncel konumunu bulur.
pub fn find_download_row_by_identity(
    snapshot: &QuickDownloadsSnapshot,
    identity: &DownloadIdentity,
) -> Option<usize> {
    snapshot.rows.iter().position(|r| &r.identity == identity)
}

pub fn resolve_target_action(
    target: QuickPanelTarget,
    downloads: &QuickDownloadsSnapshot,
) -> Option<QuickPanelAction> {
    match target {
        QuickPanelTarget::Close => Some(QuickPanelAction::Close),
        QuickPanelTarget::DownloadCancel(pos) => {
            let row = downloads.rows.get(pos)?;
            if !row.can_cancel {
                return None;
            }
            let op_id = row.cancel_op_id?;
            Some(QuickPanelAction::CancelDownload {
                op_id,
                source_idx: row.source_idx,
                identity: row.identity.clone(),
            })
        }
        QuickPanelTarget::DownloadReveal(pos) => {
            let row = downloads.rows.get(pos)?;
            row.can_reveal.then(|| QuickPanelAction::RevealDownload {
                source_idx: row.source_idx,
                identity: row.identity.clone(),
            })
        }
        QuickPanelTarget::DownloadRemove(pos) => {
            let row = downloads.rows.get(pos)?;
            row.can_remove.then(|| QuickPanelAction::RemoveDownload {
                source_idx: row.source_idx,
                identity: row.identity.clone(),
            })
        }
        QuickPanelTarget::ClearCompleted => {
            (downloads.completed_count > 0).then_some(QuickPanelAction::ClearCompletedDownloads)
        }
        QuickPanelTarget::OpenFullDownloads => Some(QuickPanelAction::OpenFullDownloads),
        QuickPanelTarget::ThemeSystem => Some(QuickPanelAction::SetTheme(ThemeMode::System)),
        QuickPanelTarget::ThemeLight => Some(QuickPanelAction::SetTheme(ThemeMode::Light)),
        QuickPanelTarget::ThemeDark => Some(QuickPanelAction::SetTheme(ThemeMode::Dark)),
        QuickPanelTarget::ToggleVerticalTabs => Some(QuickPanelAction::ToggleVerticalTabs),
        QuickPanelTarget::PickDownloadDir => Some(QuickPanelAction::PickDownloadDir),
        QuickPanelTarget::ResetDownloadDir => Some(QuickPanelAction::ResetDownloadDir),
        QuickPanelTarget::OpenFullSettings => Some(QuickPanelAction::OpenFullSettings),
        QuickPanelTarget::MediaSelect(i) => Some(QuickPanelAction::MediaSelect(i)),
        QuickPanelTarget::MediaReturn(i) => Some(QuickPanelAction::MediaReturn(i)),
        QuickPanelTarget::MediaPlayPause(i) => Some(QuickPanelAction::MediaPlayPause(i)),
        QuickPanelTarget::MediaMute(i) => Some(QuickPanelAction::MediaMute(i)),
        QuickPanelTarget::MediaPip(i) => Some(QuickPanelAction::MediaPip(i)),
        QuickPanelTarget::MediaSeekBar(_) | QuickPanelTarget::MediaVolumeBar(_) => None,
        QuickPanelTarget::MediaSeekBack10(i) => Some(QuickPanelAction::MediaSeekBack10(i)),
        QuickPanelTarget::MediaSeekForward10(i) => Some(QuickPanelAction::MediaSeekForward10(i)),
        QuickPanelTarget::MediaSpeedDown(i) => Some(QuickPanelAction::MediaSpeedDown(i)),
        QuickPanelTarget::MediaSpeedUp(i) => Some(QuickPanelAction::MediaSpeedUp(i)),
    }
}

pub fn initial_focus_target(
    kind: QuickPanelKind,
    downloads: &QuickDownloadsSnapshot,
    settings: &QuickSettingsSnapshot,
) -> Option<QuickPanelTarget> {
    match kind {
        QuickPanelKind::Downloads => {
            for (pos, row) in downloads.rows.iter().enumerate() {
                if row.can_cancel {
                    return Some(QuickPanelTarget::DownloadCancel(pos));
                }
                if row.can_reveal {
                    return Some(QuickPanelTarget::DownloadReveal(pos));
                }
                if row.can_remove {
                    return Some(QuickPanelTarget::DownloadRemove(pos));
                }
            }
            Some(QuickPanelTarget::OpenFullDownloads)
        }
        QuickPanelKind::Settings => Some(match settings.theme_mode {
            ThemeMode::System => QuickPanelTarget::ThemeSystem,
            ThemeMode::Light => QuickPanelTarget::ThemeLight,
            ThemeMode::Dark => QuickPanelTarget::ThemeDark,
        }),
        QuickPanelKind::Media => Some(QuickPanelTarget::Close),
    }
}

fn draw_panel_shell(pixmap: &mut Pixmap, w: f32, h: f32, s: f32, palette: &ThemePalette) {
    fill_rounded_rect(pixmap, 0.0, 0.0, w * s, h * s, 12.0 * s, palette.popup_bg);
    stroke_rounded_rect(
        pixmap,
        0.5 * s,
        0.5 * s,
        (w - 1.0) * s,
        (h - 1.0) * s,
        12.0 * s,
        1.0 * s,
        palette.popup_border,
    );
}

fn draw_panel_header(
    pixmap: &mut Pixmap,
    w: f32,
    icon_name: &str,
    title: &str,
    subtitle: &str,
    close_rect: NavRect,
    close_hovered: bool,
    close_focused: bool,
    s: f32,
    palette: &ThemePalette,
) {
    draw_icon(
        pixmap,
        icon_name,
        PANEL_PAD_X * s,
        15.0 * s,
        18.0 * s,
        palette.accent,
    );
    let text_x = (PANEL_PAD_X + 26.0) * s;
    let text_w = (close_rect.x - (PANEL_PAD_X + 32.0)).max(20.0) * s;
    let title_fit = fit_text_exact(title, 13.5 * s, text_w);
    draw_ui_text(
        pixmap,
        &title_fit,
        text_x,
        8.0 * s,
        text_w,
        13.5 * s,
        palette.text_primary,
        TextAlign::Left,
    );
    let sub_fit = fit_text_exact(subtitle, 10.5 * s, text_w);
    draw_ui_text(
        pixmap,
        &sub_fit,
        text_x,
        26.0 * s,
        text_w,
        10.5 * s,
        palette.text_muted,
        TextAlign::Left,
    );

    if close_hovered || close_focused {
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
    if close_focused {
        stroke_rounded_rect(
            pixmap,
            close_rect.x * s,
            close_rect.y * s,
            close_rect.w * s,
            close_rect.h * s,
            6.0 * s,
            1.5 * s,
            palette.accent,
        );
    }
    draw_icon(
        pixmap,
        "close",
        (close_rect.x + 5.0) * s,
        (close_rect.y + 5.0) * s,
        14.0 * s,
        palette.icon_muted,
    );
    fill_rounded_rect(
        pixmap,
        PANEL_PAD_X * s,
        PANEL_HEADER_HEIGHT * s,
        (w - PANEL_PAD_X * 2.0) * s,
        DIVIDER_H * s,
        0.0,
        palette.toolbar_border,
    );
}

fn draw_notice_strip(
    pixmap: &mut Pixmap,
    y: f32,
    w: f32,
    icon_name: &str,
    text: &str,
    accent: Color,
    s: f32,
    palette: &ThemePalette,
) {
    let strip_h = NOTICE_BAR_HEIGHT - 2.0;
    let strip_w = w - PANEL_PAD_X * 2.0;
    fill_rounded_rect(
        pixmap,
        PANEL_PAD_X * s,
        (y + 4.0) * s,
        strip_w * s,
        (strip_h - 2.0) * s,
        6.0 * s,
        palette.popup_card_bg,
    );
    draw_icon(
        pixmap,
        icon_name,
        (PANEL_PAD_X + 7.0) * s,
        (y + 9.0) * s,
        12.0 * s,
        accent,
    );
    let fitted = fit_text_exact(text, 10.5 * s, (strip_w - 30.0) * s);
    draw_ui_text(
        pixmap,
        &fitted,
        (PANEL_PAD_X + 24.0) * s,
        (y + 8.0) * s,
        (strip_w - 30.0) * s,
        10.5 * s,
        palette.text_secondary,
        TextAlign::Left,
    );
}

fn draw_pill_button(
    pixmap: &mut Pixmap,
    rect: NavRect,
    label: &str,
    primary: bool,
    hovered: bool,
    focused: bool,
    s: f32,
    palette: &ThemePalette,
) {
    let bg = if primary {
        palette.accent
    } else if hovered || focused {
        palette.popup_hover_bg
    } else {
        palette.popup_card_bg
    };
    let border = if focused {
        palette.accent
    } else if primary {
        palette.accent
    } else {
        palette.popup_border
    };
    let fg = if primary {
        contrast_text_on(palette.accent)
    } else {
        palette.text_primary
    };
    let radius = (rect.h * 0.32).clamp(5.0, 8.0);
    fill_rounded_rect(
        pixmap,
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        radius * s,
        bg,
    );
    let stroke_w = if focused { 1.5 } else { 1.0 };
    stroke_rounded_rect(
        pixmap,
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        radius * s,
        stroke_w * s,
        border,
    );
    let font = 11.0 * s;
    let fitted = fit_text_exact(label, font, (rect.w - 10.0) * s);
    draw_ui_text(
        pixmap,
        &fitted,
        (rect.x + 5.0) * s,
        (rect.y + (rect.h - 11.0 * 1.25) * 0.5) * s,
        (rect.w - 10.0) * s,
        font,
        fg,
        TextAlign::Center,
    );
}

fn draw_download_row(
    pixmap: &mut Pixmap,
    rect: NavRect,
    pos: usize,
    row: &QuickDownloadRow,
    hovered: Option<QuickPanelTarget>,
    focused: Option<QuickPanelTarget>,
    s: f32,
    palette: &ThemePalette,
) {
    let cancel_target = QuickPanelTarget::DownloadCancel(pos);
    let reveal_target = QuickPanelTarget::DownloadReveal(pos);
    let remove_target = QuickPanelTarget::DownloadRemove(pos);
    let row_active = hovered == Some(cancel_target)
        || hovered == Some(reveal_target)
        || hovered == Some(remove_target)
        || focused == Some(cancel_target)
        || focused == Some(reveal_target)
        || focused == Some(remove_target);

    fill_rounded_rect(
        pixmap,
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        8.0 * s,
        if row_active {
            palette.popup_hover_bg
        } else {
            palette.popup_card_bg
        },
    );
    stroke_rounded_rect(
        pixmap,
        rect.x * s,
        rect.y * s,
        rect.w * s,
        rect.h * s,
        8.0 * s,
        1.0 * s,
        palette.popup_border,
    );

    let (badge_color, icon_name) = match row.identity.state {
        DownloadState::InProgress => (palette.accent, "download"),
        DownloadState::Completed if row.file_exists => (palette.success, "download"),
        DownloadState::Completed => (palette.danger, "info"),
        DownloadState::Failed => (palette.danger, "info"),
    };

    // Sol durum ikonu
    fill_rounded_rect(
        pixmap,
        (rect.x + 8.0) * s,
        (rect.y + 10.0) * s,
        24.0 * s,
        24.0 * s,
        6.0 * s,
        if row.identity.state == DownloadState::InProgress {
            palette.accent_soft
        } else {
            palette.popup_bg
        },
    );
    draw_icon(
        pixmap,
        icon_name,
        (rect.x + 13.0) * s,
        (rect.y + 15.0) * s,
        14.0 * s,
        badge_color,
    );

    let text_x = rect.x + 40.0;
    let right_reserve = if row.can_cancel {
        66.0
    } else if row.can_remove {
        36.0
    } else {
        10.0
    };
    let name_w = (rect.right() - right_reserve - text_x).max(20.0);
    let fitted_name = fit_text_exact(&row.display_name, 12.0 * s, name_w * s);
    draw_ui_text(
        pixmap,
        &fitted_name,
        text_x * s,
        (rect.y + 8.0) * s,
        name_w * s,
        12.0 * s,
        palette.text_primary,
        TextAlign::Left,
    );

    let fitted_sub = fit_text_exact(&row.subtitle, 10.0 * s, name_w * s);
    draw_ui_text(
        pixmap,
        &fitted_sub,
        text_x * s,
        (rect.y + 25.0) * s,
        name_w * s,
        10.0 * s,
        palette.text_muted,
        TextAlign::Left,
    );

    // Gerçek iptal düğmesi (yalnızca yerel işlem desteklendiğinde gösterilir).
    if row.can_cancel {
        let cancel_rect = NavRect::new(rect.right() - 8.0 - 54.0, rect.y + 7.0, 54.0, 22.0);
        draw_pill_button(
            pixmap,
            cancel_rect,
            "İptal",
            false,
            hovered == Some(cancel_target),
            focused == Some(cancel_target),
            s,
            palette,
        );
    } else if row.can_remove {
        let rm_rect = NavRect::new(rect.right() - 8.0 - 24.0, rect.y + 7.0, 24.0, 24.0);
        let rm_hov = hovered == Some(remove_target);
        let rm_foc = focused == Some(remove_target);
        if rm_hov || rm_foc {
            fill_rounded_rect(
                pixmap,
                rm_rect.x * s,
                rm_rect.y * s,
                rm_rect.w * s,
                rm_rect.h * s,
                6.0 * s,
                palette.popup_card_bg,
            );
        }
        if rm_foc {
            stroke_rounded_rect(
                pixmap,
                rm_rect.x * s,
                rm_rect.y * s,
                rm_rect.w * s,
                rm_rect.h * s,
                6.0 * s,
                1.5 * s,
                palette.accent,
            );
        }
        draw_icon(
            pixmap,
            "close",
            (rm_rect.x + 5.0) * s,
            (rm_rect.y + 5.0) * s,
            14.0 * s,
            if rm_hov || rm_foc {
                palette.danger
            } else {
                palette.icon_muted
            },
        );
    }

    // Alt durum satırı ve ilerleme çubuğu / "Klasörde göster"
    if let Some(progress) = row.progress {
        let (label, fraction) =
            format_live_download_progress(progress, row.live_speed_bps, row.live_eta_secs);
        let label_w = (rect.w - 48.0).max(40.0);
        let fitted_status = fit_text_exact(&label, 10.0 * s, label_w * s);
        draw_ui_text(
            pixmap,
            &fitted_status,
            text_x * s,
            (rect.y + 42.0) * s,
            label_w * s,
            10.0 * s,
            palette.text_secondary,
            TextAlign::Left,
        );

        let track_x = text_x;
        let track_y = rect.y + 58.0;
        let track_w = (rect.right() - 10.0 - track_x).max(40.0);
        let track_h = 4.0;
        fill_rounded_rect(
            pixmap,
            track_x * s,
            track_y * s,
            track_w * s,
            track_h * s,
            2.0 * s,
            palette.url_bar_border,
        );
        match fraction {
            Some(frac) => {
                let fill_w = (track_w * frac.clamp(0.0, 1.0)).max(4.0);
                fill_rounded_rect(
                    pixmap,
                    track_x * s,
                    track_y * s,
                    fill_w * s,
                    track_h * s,
                    2.0 * s,
                    palette.accent,
                );
            }
            None => {
                // Statik belirsiz ilerleme göstergesi (boşta 20 Hz uyandırma gerektirmez).
                let seg_w = track_w * 0.38;
                let bar_x = track_x + (track_w - seg_w) * 0.5;
                fill_rounded_rect(
                    pixmap,
                    bar_x * s,
                    track_y * s,
                    seg_w * s,
                    track_h * s,
                    2.0 * s,
                    palette.accent,
                );
            }
        }
    } else {
        // Durum noktası
        fill_rounded_rect(
            pixmap,
            text_x * s,
            (rect.y + 49.0) * s,
            6.0 * s,
            6.0 * s,
            3.0 * s,
            badge_color,
        );
        let status_max_w = if row.can_reveal {
            (rect.right() - 122.0 - (text_x + 11.0)).max(30.0)
        } else {
            (rect.right() - 10.0 - (text_x + 11.0)).max(30.0)
        };
        let fitted_status = fit_text_exact(&row.status_label, 10.0 * s, status_max_w * s);
        draw_ui_text(
            pixmap,
            &fitted_status,
            (text_x + 11.0) * s,
            (rect.y + 45.0) * s,
            status_max_w * s,
            10.0 * s,
            if row.identity.state == DownloadState::Completed && row.file_exists {
                palette.text_secondary
            } else {
                palette.danger
            },
            TextAlign::Left,
        );
        if row.can_reveal {
            let reveal_rect = NavRect::new(rect.right() - 8.0 - 104.0, rect.y + 41.0, 104.0, 22.0);
            draw_pill_button(
                pixmap,
                reveal_rect,
                "Klasörde göster",
                false,
                hovered == Some(reveal_target),
                focused == Some(reveal_target),
                s,
                palette,
            );
        }
    }
}

pub fn draw_downloads_panel(
    pixmap: &mut Pixmap,
    snapshot: &QuickDownloadsSnapshot,
    scroll_offset: f32,
    hovered: Option<QuickPanelTarget>,
    focused: Option<QuickPanelTarget>,
    scale: f32,
    palette: &ThemePalette,
    row_cache: &mut Option<Pixmap>,
) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let layout = downloads_layout(snapshot, scroll_offset);
    draw_panel_shell(pixmap, layout.width, layout.height, s, palette);

    let subtitle = if snapshot.active_count > 0 {
        if snapshot.hidden_count > 0 {
            format!(
                "{} etkin · son {} (+{} eski)",
                snapshot.active_count,
                snapshot.rows.len().saturating_sub(snapshot.active_count),
                snapshot.hidden_count
            )
        } else {
            format!(
                "{} etkin · toplam {} kayıt",
                snapshot.active_count, snapshot.total_count
            )
        }
    } else if snapshot.total_count == 0 {
        "Henüz indirme kaydı yok".to_string()
    } else if snapshot.hidden_count > 0 {
        format!(
            "Son {} kayıt (+{} eski)",
            snapshot.rows.len(),
            snapshot.hidden_count
        )
    } else {
        format!("Toplam {} kayıt", snapshot.total_count)
    };

    let close_rect = layout
        .rect_of(QuickPanelTarget::Close)
        .unwrap_or(NavRect::new(layout.width - 36.0, 12.0, 24.0, 24.0));
    draw_panel_header(
        pixmap,
        layout.width,
        "download",
        "İndirilenler",
        &subtitle,
        close_rect,
        hovered == Some(QuickPanelTarget::Close),
        focused == Some(QuickPanelTarget::Close),
        s,
        palette,
    );

    let mut ny = PANEL_HEADER_HEIGHT + DIVIDER_H;
    if snapshot.incognito {
        draw_notice_strip(
            pixmap,
            ny,
            layout.width,
            "incognito",
            "Gizli sekme indirmeleri listeye eklenmez",
            palette.accent,
            s,
            palette,
        );
        ny += NOTICE_BAR_HEIGHT;
    }
    if let Some(ref notice) = snapshot.notice {
        draw_notice_strip(
            pixmap,
            ny,
            layout.width,
            "info",
            notice,
            palette.accent,
            s,
            palette,
        );
    }

    if let Some(vp) = layout.viewport {
        if snapshot.rows.is_empty() {
            fill_rounded_rect(
                pixmap,
                vp.x * s,
                vp.y * s,
                vp.w * s,
                vp.h * s,
                8.0 * s,
                palette.popup_card_bg,
            );
            stroke_rounded_rect(
                pixmap,
                vp.x * s,
                vp.y * s,
                vp.w * s,
                vp.h * s,
                8.0 * s,
                1.0 * s,
                palette.popup_border,
            );
            draw_icon(
                pixmap,
                "download",
                (vp.x + vp.w * 0.5 - 11.0) * s,
                (vp.y + 18.0) * s,
                22.0 * s,
                palette.icon_muted,
            );
            draw_ui_text(
                pixmap,
                "Henüz indirme yok",
                vp.x * s,
                (vp.y + 46.0) * s,
                vp.w * s,
                12.5 * s,
                palette.text_primary,
                TextAlign::Center,
            );
            draw_ui_text(
                pixmap,
                "İndirdiğiniz dosyalar burada canlı görünür",
                (vp.x + 12.0) * s,
                (vp.y + 66.0) * s,
                (vp.w - 24.0) * s,
                10.5 * s,
                palette.text_muted,
                TextAlign::Center,
            );
        } else {
            // Kaydırılabilir satır alanını yeniden kullanılabilir ara belleğe çizerek taşmayı sıfırlarız.
            let vp_w_px = (vp.w * s).ceil().max(1.0) as u32;
            let vp_h_px = (vp.h * s).ceil().max(1.0) as u32;
            let needs_alloc = row_cache
                .as_ref()
                .map(|pm| pm.width() != vp_w_px || pm.height() != vp_h_px)
                .unwrap_or(true);
            if needs_alloc {
                *row_cache = Pixmap::new(vp_w_px, vp_h_px);
            }
            if let Some(ref mut row_pm) = row_cache {
                row_pm.fill(palette.popup_bg.to_tiny_skia());
                for &(pos, row_rect) in &layout.rows {
                    if row_rect.bottom() < vp.y || row_rect.y > vp.bottom() {
                        continue;
                    }
                    let local_rect =
                        NavRect::new(row_rect.x - vp.x, row_rect.y - vp.y, row_rect.w, row_rect.h);
                    if let Some(row) = snapshot.rows.get(pos) {
                        draw_download_row(
                            row_pm, local_rect, pos, row, hovered, focused, s, palette,
                        );
                    }
                }
                pixmap.draw_pixmap(
                    (vp.x * s).round() as i32,
                    (vp.y * s).round() as i32,
                    row_pm.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }

            if layout.max_scroll > 0.5 {
                let track_h = vp.h - 4.0;
                let ratio = (vp.h / layout.content_height).clamp(0.15, 1.0);
                let thumb_h = (track_h * ratio).max(20.0);
                let progress = (layout.scroll_offset / layout.max_scroll).clamp(0.0, 1.0);
                let thumb_y = vp.y + 2.0 + (track_h - thumb_h) * progress;
                fill_rounded_rect(
                    pixmap,
                    (vp.right() - 3.0) * s,
                    thumb_y * s,
                    3.0 * s,
                    thumb_h * s,
                    1.5 * s,
                    palette.tab_divider,
                );
            }
        }
    }

    let footer_div_y = layout.height - PANEL_FOOTER_HEIGHT - DIVIDER_H;
    fill_rounded_rect(
        pixmap,
        PANEL_PAD_X * s,
        footer_div_y * s,
        (layout.width - PANEL_PAD_X * 2.0) * s,
        DIVIDER_H * s,
        0.0,
        palette.toolbar_border,
    );

    if let Some(clear_rect) = layout.rect_of(QuickPanelTarget::ClearCompleted) {
        draw_pill_button(
            pixmap,
            clear_rect,
            "Bitenleri listeden sil",
            false,
            hovered == Some(QuickPanelTarget::ClearCompleted),
            focused == Some(QuickPanelTarget::ClearCompleted),
            s,
            palette,
        );
    }
    if let Some(full_rect) = layout.rect_of(QuickPanelTarget::OpenFullDownloads) {
        draw_pill_button(
            pixmap,
            full_rect,
            "Tüm indirmeler · Ctrl+J",
            true,
            hovered == Some(QuickPanelTarget::OpenFullDownloads),
            focused == Some(QuickPanelTarget::OpenFullDownloads),
            s,
            palette,
        );
    }
}

pub fn draw_settings_panel(
    pixmap: &mut Pixmap,
    snapshot: &QuickSettingsSnapshot,
    hovered: Option<QuickPanelTarget>,
    focused: Option<QuickPanelTarget>,
    scale: f32,
    palette: &ThemePalette,
) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let layout = settings_layout(snapshot);
    draw_panel_shell(pixmap, layout.width, layout.height, s, palette);

    let close_rect = layout
        .rect_of(QuickPanelTarget::Close)
        .unwrap_or(NavRect::new(layout.width - 36.0, 12.0, 24.0, 24.0));
    draw_panel_header(
        pixmap,
        layout.width,
        "settings",
        "Hızlı Ayarlar",
        "Görünüm ve indirme klasörü",
        close_rect,
        hovered == Some(QuickPanelTarget::Close),
        focused == Some(QuickPanelTarget::Close),
        s,
        palette,
    );

    let mut y = PANEL_HEADER_HEIGHT + DIVIDER_H;
    if let Some(ref notice) = snapshot.notice {
        draw_notice_strip(
            pixmap,
            y,
            layout.width,
            "info",
            notice,
            palette.accent,
            s,
            palette,
        );
        y += NOTICE_BAR_HEIGHT;
    }
    y += 10.0;

    let inner_w = layout.width - PANEL_PAD_X * 2.0;

    // Bölüm 1: Tema
    draw_ui_text(
        pixmap,
        "Tema",
        PANEL_PAD_X * s,
        y * s,
        inner_w * s,
        11.5 * s,
        palette.text_secondary,
        TextAlign::Left,
    );
    let seg_track_y = y + 20.0;
    let seg_track_h = 34.0;
    fill_rounded_rect(
        pixmap,
        PANEL_PAD_X * s,
        seg_track_y * s,
        inner_w * s,
        seg_track_h * s,
        8.0 * s,
        palette.popup_card_bg,
    );
    stroke_rounded_rect(
        pixmap,
        PANEL_PAD_X * s,
        seg_track_y * s,
        inner_w * s,
        seg_track_h * s,
        8.0 * s,
        1.0 * s,
        palette.popup_border,
    );
    for (target, mode, label) in [
        (QuickPanelTarget::ThemeSystem, ThemeMode::System, "Sistem"),
        (QuickPanelTarget::ThemeLight, ThemeMode::Light, "Açık"),
        (QuickPanelTarget::ThemeDark, ThemeMode::Dark, "Koyu"),
    ] {
        if let Some(rect) = layout.rect_of(target) {
            let active = snapshot.theme_mode == mode;
            let is_hov = hovered == Some(target);
            let is_foc = focused == Some(target);
            if active || is_hov || is_foc {
                fill_rounded_rect(
                    pixmap,
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    if active {
                        palette.accent_soft
                    } else {
                        palette.popup_hover_bg
                    },
                );
            }
            if active || is_foc {
                stroke_rounded_rect(
                    pixmap,
                    rect.x * s,
                    rect.y * s,
                    rect.w * s,
                    rect.h * s,
                    6.0 * s,
                    if is_foc { 1.5 * s } else { 1.0 * s },
                    palette.accent,
                );
            }
            draw_ui_text(
                pixmap,
                label,
                rect.x * s,
                (rect.y + (rect.h - 11.5 * 1.25) * 0.5) * s,
                rect.w * s,
                11.5 * s,
                palette.text_primary,
                TextAlign::Center,
            );
        }
    }

    // Bölüm 2: Dikey sekmeler
    if let Some(vtab_rect) = layout.rect_of(QuickPanelTarget::ToggleVerticalTabs) {
        let is_hov = hovered == Some(QuickPanelTarget::ToggleVerticalTabs);
        let is_foc = focused == Some(QuickPanelTarget::ToggleVerticalTabs);
        fill_rounded_rect(
            pixmap,
            vtab_rect.x * s,
            vtab_rect.y * s,
            vtab_rect.w * s,
            vtab_rect.h * s,
            8.0 * s,
            if is_hov || is_foc {
                palette.popup_hover_bg
            } else {
                palette.popup_card_bg
            },
        );
        stroke_rounded_rect(
            pixmap,
            vtab_rect.x * s,
            vtab_rect.y * s,
            vtab_rect.w * s,
            vtab_rect.h * s,
            8.0 * s,
            if is_foc { 1.5 * s } else { 1.0 * s },
            if is_foc {
                palette.accent
            } else {
                palette.popup_border
            },
        );
        draw_icon(
            pixmap,
            "view_sidebar",
            (vtab_rect.x + 11.0) * s,
            (vtab_rect.y + 18.0) * s,
            18.0 * s,
            if snapshot.vertical_tabs {
                palette.accent
            } else {
                palette.icon_default
            },
        );
        draw_ui_text(
            pixmap,
            "Dikey sekmeler",
            (vtab_rect.x + 38.0) * s,
            (vtab_rect.y + 10.0) * s,
            (vtab_rect.w - 96.0) * s,
            12.0 * s,
            palette.text_primary,
            TextAlign::Left,
        );
        draw_ui_text(
            pixmap,
            if snapshot.vertical_tabs {
                "Açık · sol kenar şeridi"
            } else {
                "Kapalı · üst sekme çubuğu"
            },
            (vtab_rect.x + 38.0) * s,
            (vtab_rect.y + 29.0) * s,
            (vtab_rect.w - 96.0) * s,
            10.0 * s,
            palette.text_muted,
            TextAlign::Left,
        );

        let sw_w = 40.0;
        let sw_h = 22.0;
        let sw_x = vtab_rect.right() - 12.0 - sw_w;
        let sw_y = vtab_rect.y + (vtab_rect.h - sw_h) * 0.5;
        fill_rounded_rect(
            pixmap,
            sw_x * s,
            sw_y * s,
            sw_w * s,
            sw_h * s,
            11.0 * s,
            if snapshot.vertical_tabs {
                palette.accent
            } else {
                palette.url_bar_border
            },
        );
        let knob_size = 16.0;
        let knob_x = if snapshot.vertical_tabs {
            sw_x + sw_w - knob_size - 3.0
        } else {
            sw_x + 3.0
        };
        let knob_color = if snapshot.vertical_tabs {
            contrast_text_on(palette.accent)
        } else {
            palette.text_primary
        };
        fill_rounded_rect(
            pixmap,
            knob_x * s,
            (sw_y + 3.0) * s,
            knob_size * s,
            knob_size * s,
            8.0 * s,
            knob_color,
        );

        // Bölüm 3: İndirme klasörü kartı
        let dir_y = vtab_rect.bottom() + 8.0;
        let dir_h = 82.0;
        fill_rounded_rect(
            pixmap,
            PANEL_PAD_X * s,
            dir_y * s,
            inner_w * s,
            dir_h * s,
            8.0 * s,
            palette.popup_card_bg,
        );
        stroke_rounded_rect(
            pixmap,
            PANEL_PAD_X * s,
            dir_y * s,
            inner_w * s,
            dir_h * s,
            8.0 * s,
            1.0 * s,
            palette.popup_border,
        );
        draw_icon(
            pixmap,
            "download",
            (PANEL_PAD_X + 11.0) * s,
            (dir_y + 11.0) * s,
            16.0 * s,
            palette.icon_default,
        );
        draw_ui_text(
            pixmap,
            "İndirme klasörü",
            (PANEL_PAD_X + 34.0) * s,
            (dir_y + 10.0) * s,
            (inner_w - 118.0) * s,
            12.0 * s,
            palette.text_primary,
            TextAlign::Left,
        );
        let tag_label = if snapshot.download_dir_is_custom {
            "Özel"
        } else {
            "Varsayılan"
        };
        let tag_w = if snapshot.download_dir_is_custom {
            42.0
        } else {
            66.0
        };
        let tag_x = PANEL_PAD_X + inner_w - 10.0 - tag_w;
        fill_rounded_rect(
            pixmap,
            tag_x * s,
            (dir_y + 10.0) * s,
            tag_w * s,
            17.0 * s,
            5.0 * s,
            if snapshot.download_dir_is_custom {
                palette.accent_soft
            } else {
                palette.popup_bg
            },
        );
        draw_ui_text(
            pixmap,
            tag_label,
            tag_x * s,
            (dir_y + 12.5) * s,
            tag_w * s,
            9.5 * s,
            palette.text_secondary,
            TextAlign::Center,
        );

        let path_text = compact_path_display(&snapshot.download_dir, 40);
        let fitted_path = fit_text_exact(&path_text, 10.5 * s, (inner_w - 20.0) * s);
        draw_ui_text(
            pixmap,
            &fitted_path,
            (PANEL_PAD_X + 10.0) * s,
            (dir_y + 30.0) * s,
            (inner_w - 20.0) * s,
            10.5 * s,
            palette.text_muted,
            TextAlign::Left,
        );
    }

    if let Some(pick_rect) = layout.rect_of(QuickPanelTarget::PickDownloadDir) {
        draw_pill_button(
            pixmap,
            pick_rect,
            "Değiştir…",
            false,
            hovered == Some(QuickPanelTarget::PickDownloadDir),
            focused == Some(QuickPanelTarget::PickDownloadDir),
            s,
            palette,
        );
    }
    if let Some(reset_rect) = layout.rect_of(QuickPanelTarget::ResetDownloadDir) {
        draw_pill_button(
            pixmap,
            reset_rect,
            "Varsayılan",
            false,
            hovered == Some(QuickPanelTarget::ResetDownloadDir),
            focused == Some(QuickPanelTarget::ResetDownloadDir),
            s,
            palette,
        );
    }

    let footer_div_y = layout.height - PANEL_FOOTER_HEIGHT - DIVIDER_H;
    fill_rounded_rect(
        pixmap,
        PANEL_PAD_X * s,
        footer_div_y * s,
        inner_w * s,
        DIVIDER_H * s,
        0.0,
        palette.toolbar_border,
    );

    if let Some(full_rect) = layout.rect_of(QuickPanelTarget::OpenFullSettings) {
        let is_hov = hovered == Some(QuickPanelTarget::OpenFullSettings);
        let is_foc = focused == Some(QuickPanelTarget::OpenFullSettings);
        if is_hov || is_foc {
            fill_rounded_rect(
                pixmap,
                full_rect.x * s,
                full_rect.y * s,
                full_rect.w * s,
                full_rect.h * s,
                7.0 * s,
                palette.popup_hover_bg,
            );
        }
        if is_foc {
            stroke_rounded_rect(
                pixmap,
                full_rect.x * s,
                full_rect.y * s,
                full_rect.w * s,
                full_rect.h * s,
                7.0 * s,
                1.5 * s,
                palette.accent,
            );
        }
        draw_ui_text(
            pixmap,
            "Tüm ayarlar",
            (full_rect.x + 10.0) * s,
            (full_rect.y + 6.5) * s,
            160.0 * s,
            12.0 * s,
            palette.text_primary,
            TextAlign::Left,
        );
        draw_ui_text(
            pixmap,
            "Ctrl+,",
            (full_rect.right() - 78.0) * s,
            (full_rect.y + 8.0) * s,
            52.0 * s,
            10.5 * s,
            palette.text_muted,
            TextAlign::Right,
        );
        draw_icon(
            pixmap,
            "chevron_right",
            (full_rect.right() - 22.0) * s,
            (full_rect.y + 7.0) * s,
            14.0 * s,
            palette.icon_muted,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_item(
        url: &str,
        path: Option<&str>,
        state: DownloadState,
        started_at: u64,
    ) -> DownloadItem {
        let finished_at = (state != DownloadState::InProgress).then_some(started_at + 5);
        DownloadItem {
            url: url.to_string(),
            path: path.map(PathBuf::from),
            state,
            started_at,
            finished_at,
        }
    }

    #[test]
    fn select_active_plus_five_recent_and_count_hidden() {
        let mut items = Vec::new();
        for i in 0..8 {
            items.push(mk_item(
                &format!("https://cdn.example.com/old-{i}.zip"),
                Some(&format!("/tmp/old-{i}.zip")),
                if i % 3 == 0 {
                    DownloadState::Failed
                } else {
                    DownloadState::Completed
                },
                100 + i,
            ));
        }
        for i in 0..6 {
            items.push(mk_item(
                &format!("https://cdn.example.com/live-{i}.bin"),
                Some(&format!("/tmp/live-{i}.bin")),
                DownloadState::InProgress,
                200 + i,
            ));
        }
        items.push(mk_item(
            "https://cdn.example.com/newest-done.pdf",
            Some("/tmp/newest-done.pdf"),
            DownloadState::Completed,
            300,
        ));

        let snap = build_quick_downloads_snapshot(&items, false, None, |_| true);
        assert_eq!(snap.total_count, 15);
        assert_eq!(snap.active_count, 6);
        assert_eq!(snap.completed_count, 6); // old: 1,2,4,5,7 (5) + newest-done (1)
        assert_eq!(snap.failed_count, 3); // old: 0,3,6
        assert_eq!(snap.rows.len(), 11); // 6 active + 5 recent
        assert_eq!(snap.hidden_count, 4);

        // İlk 6 satır etkin ve en yeni üstte olmalı.
        for (k, expected_live) in (0..6).rev().enumerate() {
            assert_eq!(snap.rows[k].identity.state, DownloadState::InProgress);
            assert_eq!(
                snap.rows[k].display_name,
                format!("live-{expected_live}.bin")
            );
        }
        // Sonraki 5 satır en son tamamlanan/başarısız kayıtlar olmalı.
        assert_eq!(snap.rows[6].display_name, "newest-done.pdf");
        assert_eq!(snap.rows[7].display_name, "old-7.zip");
        assert_eq!(snap.rows[8].display_name, "old-6.zip");
        assert_eq!(snap.rows[9].display_name, "old-5.zip");
        assert_eq!(snap.rows[10].display_name, "old-4.zip");
    }

    #[test]
    fn same_name_files_are_disambiguated_by_parent_or_index() {
        let items = vec![
            mk_item(
                "https://files.example.com/rapor.pdf",
                Some("C:/Kullanici/Belgeler/rapor.pdf"),
                DownloadState::Completed,
                1,
            ),
            mk_item(
                "https://files.example.com/rapor.pdf",
                Some("C:/Kullanici/Indirilenler/rapor.pdf"),
                DownloadState::Completed,
                2,
            ),
            mk_item(
                "https://files.example.com/rapor.pdf",
                Some("C:/Kullanici/Indirilenler/rapor.pdf"),
                DownloadState::Completed,
                3,
            ),
        ];

        let snap = build_quick_downloads_snapshot(&items, false, None, |_| true);
        assert_eq!(snap.rows.len(), 3);
        assert!(snap.rows.iter().all(|r| r.is_duplicate_name));
        let subs: std::collections::HashSet<&str> =
            snap.rows.iter().map(|r| r.subtitle.as_str()).collect();
        assert_eq!(
            subs.len(),
            3,
            "aynı isimli kayıtların alt başlıkları ayırt edici olmalı"
        );
    }

    #[test]
    fn missing_file_failed_pathless_and_active_actions_are_truthful() {
        let items = vec![
            mk_item(
                "https://example.com/missing.zip",
                Some("/missing.zip"),
                DownloadState::Completed,
                1,
            ),
            mk_item(
                "https://example.com/ok.zip",
                Some("/exists.zip"),
                DownloadState::Completed,
                2,
            ),
            mk_item(
                "https://example.com/nopath.zip",
                None,
                DownloadState::Completed,
                3,
            ),
            mk_item(
                "https://example.com/err.zip",
                Some("/err.zip"),
                DownloadState::Failed,
                4,
            ),
            mk_item(
                "https://example.com/active.iso",
                Some("/active.iso"),
                DownloadState::InProgress,
                5,
            ),
        ];

        let snap =
            build_quick_downloads_snapshot(&items, false, None, |p| p == Path::new("/exists.zip"));

        let active = &snap.rows[0];
        assert_eq!(active.progress, Some(DownloadProgress::Indeterminate));
        assert!(!active.can_reveal);
        assert!(!active.can_remove);
        assert!(active.status_label.contains("bilinmiyor"));

        let failed = &snap.rows[1];
        assert!(!failed.can_reveal);
        assert!(failed.can_remove);
        assert!(failed.status_label.contains("Başarısız"));

        let pathless = &snap.rows[2];
        assert!(!pathless.file_exists);
        assert!(!pathless.can_reveal);
        assert!(pathless.can_remove);
        assert!(pathless.status_label.contains("kayıtlı değil"));

        let ok = &snap.rows[3];
        assert!(ok.file_exists);
        assert!(ok.can_reveal);
        assert!(ok.can_remove);

        let missing = &snap.rows[4];
        assert!(!missing.file_exists);
        assert!(!missing.can_reveal);
        assert!(missing.can_remove);
        assert!(missing.status_label.contains("bulunamadı"));
    }

    #[test]
    fn empty_and_incognito_downloads_layouts_omit_clear_button() {
        let empty = build_quick_downloads_snapshot(&[], true, None, |_| false);
        let layout = downloads_layout(&empty, 0.0);
        assert!(layout.rect_of(QuickPanelTarget::ClearCompleted).is_none());
        assert!(layout
            .rect_of(QuickPanelTarget::OpenFullDownloads)
            .is_some());
        assert!(empty.incognito);
        assert!(layout.height > PANEL_HEADER_HEIGHT + EMPTY_CARD_HEIGHT + PANEL_FOOTER_HEIGHT);
    }

    #[test]
    fn download_progress_formats_known_and_unknown_totals() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1,5 KB");
        assert_eq!(format_bytes(250 * 1024 * 1024), "250 MB");

        let (lbl_ind, frac_ind) = format_download_progress(DownloadProgress::Indeterminate);
        assert!(frac_ind.is_none());
        assert!(lbl_ind.contains("bilinmiyor"));

        let (lbl_known, frac_known) = format_download_progress(DownloadProgress::Known {
            received: 256 * 1024,
            total: Some(1024 * 1024),
        });
        assert!((frac_known.unwrap() - 0.25).abs() < 0.001);
        assert!(lbl_known.contains("%25"));
        assert!(lbl_known.contains("kaldı"));

        let (lbl_stream, frac_stream) = format_download_progress(DownloadProgress::Known {
            received: 2048,
            total: None,
        });
        assert!(frac_stream.is_none());
        assert!(lbl_stream.contains("alındı"));
    }

    #[test]
    fn download_identity_rejects_stale_index_after_shift() {
        let a = mk_item(
            "https://a/f.zip",
            Some("/d/f.zip"),
            DownloadState::Completed,
            10,
        );
        let b = mk_item(
            "https://a/f.zip",
            Some("/d/f.zip"),
            DownloadState::Completed,
            20,
        );
        let id_a = DownloadIdentity::from_item(&a);
        assert!(id_a.matches(&a));
        assert!(!id_a.matches(&b));
    }

    #[test]
    fn phase49_live_progress_cancel_and_reasons_behave_truthfully() {
        let items = vec![
            mk_item(
                "https://cdn.example/live.iso",
                Some("/dl/live.iso"),
                DownloadState::InProgress,
                10,
            ),
            mk_item(
                "https://cdn.example/fallback.iso",
                Some("/dl/fallback.iso"),
                DownloadState::InProgress,
                11,
            ),
            mk_item(
                "https://cdn.example/interrupted.iso",
                Some("/dl/interrupted.iso"),
                DownloadState::Failed,
                12,
            ),
            mk_item(
                "https://cdn.example/canceled.iso",
                Some("/dl/canceled.iso"),
                DownloadState::Failed,
                13,
            ),
            mk_item(
                "https://cdn.example/offline.iso",
                Some("/dl/offline.iso"),
                DownloadState::Failed,
                14,
            ),
        ];

        let snap = build_quick_downloads_snapshot_with_live(
            &items,
            |idx, _| match idx {
                0 => Some(DownloadLiveSnapshot {
                    op_id: 42,
                    received_bytes: Some(25 * 1024 * 1024),
                    total_bytes: Some(50 * 1024 * 1024),
                    speed_bps: Some(2 * 1024 * 1024),
                    eta_secs: Some(13),
                    can_cancel: true,
                    interrupt_reason: DownloadInterruptReason::None,
                }),
                2 => Some(DownloadLiveSnapshot {
                    op_id: 43,
                    received_bytes: None,
                    total_bytes: None,
                    speed_bps: None,
                    eta_secs: None,
                    can_cancel: false,
                    interrupt_reason: DownloadInterruptReason::Interrupted,
                }),
                3 => Some(DownloadLiveSnapshot {
                    op_id: 44,
                    received_bytes: None,
                    total_bytes: None,
                    speed_bps: None,
                    eta_secs: None,
                    can_cancel: false,
                    interrupt_reason: DownloadInterruptReason::UserCanceled,
                }),
                4 => Some(DownloadLiveSnapshot {
                    op_id: 45,
                    received_bytes: None,
                    total_bytes: None,
                    speed_bps: None,
                    eta_secs: None,
                    can_cancel: false,
                    interrupt_reason: DownloadInterruptReason::NetworkDisconnected,
                }),
                _ => None,
            },
            false,
            None,
            |_| false,
        );

        // Active items sorted newest first: idx 1 (fallback), then idx 0 (live).
        let fallback_row = &snap.rows[0];
        assert!(!fallback_row.can_cancel);
        assert_eq!(fallback_row.cancel_op_id, None);
        assert_eq!(fallback_row.progress, Some(DownloadProgress::Indeterminate));

        let live_row = &snap.rows[1];
        assert!(live_row.can_cancel);
        assert_eq!(live_row.cancel_op_id, Some(42));
        assert!(live_row.status_label.contains("%50"));
        assert!(live_row.status_label.contains("25,0 MB / 50,0 MB"));
        assert!(live_row.status_label.contains("2,0 MB/sn"));
        assert!(live_row.status_label.contains("13 sn kaldı"));

        assert_eq!(snap.rows[2].status_label, "Başarısız · Ağ bağlantısı kesildi");
        assert_eq!(snap.rows[3].status_label, "İptal edildi");
        assert_eq!(snap.rows[4].status_label, "Kesildi");

        // Layout has no overlapping targets and cancel resolves exact op_id + identity.
        let layout = downloads_layout(&snap, 0.0);
        for i in 0..layout.items.len() {
            for j in (i + 1)..layout.items.len() {
                assert!(!layout.items[i].rect.overlaps(layout.items[j].rect));
            }
        }
        assert!(layout.can_focus(QuickPanelTarget::DownloadCancel(1)));
        assert!(!layout.can_focus(QuickPanelTarget::DownloadCancel(0)));
        assert_eq!(
            resolve_target_action(QuickPanelTarget::DownloadCancel(1), &snap),
            Some(QuickPanelAction::CancelDownload {
                op_id: 42,
                source_idx: 0,
                identity: live_row.identity.clone(),
            })
        );
        assert_eq!(
            resolve_target_action(QuickPanelTarget::DownloadCancel(0), &snap),
            None
        );
        assert_eq!(format_eta_tr(125), "2 dk 5 sn kaldı");
        assert_eq!(format_eta_tr(3660), "1 sa 1 dk kaldı");
    }

    #[test]
    fn phase49_download_ui_throttle_limits_to_4hz_and_flushes_terminal_immediately() {
        let mut throttle = DownloadUiThrottle::new();
        let t0 = Instant::now();
        assert_eq!(throttle.next_wait(t0), None);
        assert!(throttle.record_progress(1, t0));
        assert_eq!(throttle.next_wait(t0), Some(Duration::ZERO));
        let (ops, structural) = throttle.take_ready(t0).unwrap();
        assert_eq!(ops, vec![1]);
        assert!(!structural);
        assert_eq!(throttle.next_wait(t0), None);

        // Burst within 250ms coalesces instead of spamming events.
        assert!(!throttle.record_progress(1, t0 + Duration::from_millis(50)));
        assert!(!throttle.record_progress(2, t0 + Duration::from_millis(120)));
        assert!(throttle.take_ready(t0 + Duration::from_millis(200)).is_none());
        let wait = throttle.next_wait(t0 + Duration::from_millis(200)).unwrap();
        assert!(wait <= Duration::from_millis(50));

        let (ops, _) = throttle.take_ready(t0 + Duration::from_millis(250)).unwrap();
        assert_eq!(ops, vec![1, 2]);
        assert_eq!(throttle.next_wait(t0 + Duration::from_millis(250)), None);

        // Terminal update flushes immediately bypassing the 250ms gate.
        throttle.record_immediate(2, t0 + Duration::from_millis(270));
        let (ops, _) = throttle.take_ready(t0 + Duration::from_millis(270)).unwrap();
        assert_eq!(ops, vec![2]);
    }

    #[test]
    fn anchor_positioning_aligns_right_and_clamps_to_monitor() {
        let anchor = NavRect::new(900.0, 47.0, 32.0, 32.0);
        let (x, y) = compute_quick_panel_position(
            100,
            50,
            1.0,
            anchor,
            DOWNLOADS_PANEL_WIDTH,
            300.0,
            Some((0, 0, 1920, 1080)),
        );
        assert_eq!(x, 100 + (932 - DOWNLOADS_PANEL_WIDTH as i32));
        assert_eq!(y, 50 + 85);

        // Sağ ve alt kenarda monitör sınırlarına kırpılmalı.
        let (cx, cy) = compute_quick_panel_position(
            1700,
            900,
            1.5,
            anchor,
            DOWNLOADS_PANEL_WIDTH,
            320.0,
            Some((0, 0, 1920, 1080)),
        );
        assert!(cx + (DOWNLOADS_PANEL_WIDTH * 1.5).round() as i32 <= 1916);
        assert!(cy + (320.0_f32 * 1.5).round() as i32 <= 1076);

        // Geçersiz ölçek 1.0 varsayılanına dönmeli.
        let (fx, fy) = compute_quick_panel_position(0, 0, f64::NAN, anchor, 300.0, 200.0, None);
        assert_eq!((fx, fy), (632, 85));
    }

    #[test]
    fn keyboard_focus_order_and_scroll_visibility() {
        let settings_default = build_quick_settings_snapshot(
            ThemeMode::Dark,
            false,
            None,
            Path::new("C:/Users/Test/Downloads"),
            None,
        );
        let s_layout = settings_layout(&settings_default);
        assert!(s_layout
            .rect_of(QuickPanelTarget::ResetDownloadDir)
            .is_none());
        let first = s_layout.step_focus(None, true);
        assert_eq!(first, Some(QuickPanelTarget::Close));
        assert_eq!(
            s_layout.step_focus(first, false),
            Some(QuickPanelTarget::OpenFullSettings)
        );

        let settings_custom = build_quick_settings_snapshot(
            ThemeMode::Light,
            true,
            Some(Path::new("D:/Indirmeler")),
            Path::new("D:/Indirmeler"),
            Some("Güncellendi".to_string()),
        );
        assert!(settings_layout(&settings_custom)
            .rect_of(QuickPanelTarget::ResetDownloadDir)
            .is_some());

        // Kaydırmalı indirme listesinde alttaki hedef görünür alana çekilmeli.
        let many: Vec<DownloadItem> = (0..10)
            .map(|i| {
                mk_item(
                    &format!("https://example.com/file-{i}.iso"),
                    Some(&format!("/dl/file-{i}.iso")),
                    DownloadState::InProgress,
                    i,
                )
            })
            .collect();
        let snap = build_quick_downloads_snapshot(&many, false, None, |_| false);
        assert_eq!(snap.rows.len(), 10);
        let many_in_completed: Vec<DownloadItem> = (0..10)
            .map(|i| {
                mk_item(
                    &format!("https://example.com/done-{i}.zip"),
                    Some(&format!("/dl/done-{i}.zip")),
                    DownloadState::Completed,
                    i,
                )
            })
            .chain(std::iter::once(mk_item(
                "https://example.com/active.zip",
                Some("/dl/active.zip"),
                DownloadState::InProgress,
                100,
            )))
            .collect();
        let mut active_plus_done = many_in_completed;
        for i in 0..4 {
            active_plus_done.push(mk_item(
                &format!("https://example.com/a-{i}.bin"),
                Some(&format!("/dl/a-{i}.bin")),
                DownloadState::InProgress,
                101 + i,
            ));
        }
        let scroll_snap = build_quick_downloads_snapshot(&active_plus_done, false, None, |_| true);
        let initial_layout = downloads_layout(&scroll_snap, 0.0);
        assert!(
            initial_layout
                .rect_of(QuickPanelTarget::DownloadReveal(9))
                .is_none(),
            "ekran dışındaki satır fare hit-test alanına girmemeli"
        );
        assert!(
            initial_layout.can_focus(QuickPanelTarget::DownloadReveal(9)),
            "ekran dışındaki satır klavye odak halkasında kalmalı"
        );
        assert_eq!(
            initial_layout.step_focus(Some(QuickPanelTarget::DownloadRemove(9)), true),
            Some(QuickPanelTarget::ClearCompleted)
        );
        let sc = ensure_target_visible(&scroll_snap, 0.0, QuickPanelTarget::DownloadReveal(9));
        assert!(sc > 0.0, "alt satır odaklandığında liste kaydırılmalı");
        assert!(
            downloads_layout(&scroll_snap, sc)
                .rect_of(QuickPanelTarget::DownloadReveal(9))
                .is_some(),
            "kaydırma sonrası odaklanan satır görünür olmalı"
        );
    }

    #[test]
    fn layouts_have_no_overlapping_hit_targets() {
        let items = vec![
            mk_item(
                "https://a/1.zip",
                Some("/1.zip"),
                DownloadState::Completed,
                1,
            ),
            mk_item("https://a/2.zip", Some("/2.zip"), DownloadState::Failed, 2),
            mk_item(
                "https://a/3.zip",
                Some("/3.zip"),
                DownloadState::InProgress,
                3,
            ),
        ];
        let d_snap = build_quick_downloads_snapshot(&items, true, Some("Bilgi".into()), |_| true);
        let d_layout = downloads_layout(&d_snap, 0.0);
        for i in 0..d_layout.items.len() {
            for j in (i + 1)..d_layout.items.len() {
                assert!(
                    !d_layout.items[i].rect.overlaps(d_layout.items[j].rect),
                    "downloads overlap: {:?} vs {:?}",
                    d_layout.items[i],
                    d_layout.items[j]
                );
            }
        }

        let s_snap = build_quick_settings_snapshot(
            ThemeMode::System,
            true,
            Some(Path::new("D:/Downloads")),
            Path::new("D:/Downloads"),
            Some("Bilgi".into()),
        );
        let s_layout = settings_layout(&s_snap);
        for i in 0..s_layout.items.len() {
            for j in (i + 1)..s_layout.items.len() {
                assert!(
                    !s_layout.items[i].rect.overlaps(s_layout.items[j].rect),
                    "settings overlap: {:?} vs {:?}",
                    s_layout.items[i],
                    s_layout.items[j]
                );
            }
        }
    }

    #[test]
    fn render_smoke_light_dark_incognito_and_utf8_path() {
        assert_eq!(
            compact_path_display(
                "C:\\Kullanıcılar\\Çağrı\\İndirilenler\\ÇokUzunKlasörAdı",
                24
            )
            .chars()
            .count(),
            24
        );

        let items = vec![
            mk_item(
                "https://example.com/setup.exe",
                Some("/setup.exe"),
                DownloadState::Completed,
                1,
            ),
            mk_item(
                "https://example.com/big.iso",
                Some("/big.iso"),
                DownloadState::InProgress,
                2,
            ),
            mk_item(
                "https://example.com/fail.zip",
                Some("/fail.zip"),
                DownloadState::Failed,
                3,
            ),
        ];
        let d_snap = build_quick_downloads_snapshot(&items, true, Some("Hazır".into()), |p| {
            p == Path::new("/setup.exe")
        });
        let s_snap = build_quick_settings_snapshot(
            ThemeMode::Dark,
            true,
            Some(Path::new("D:/İndirmeler")),
            Path::new("D:/İndirmeler"),
            None,
        );

        for palette in [
            ThemePalette::resolve(ThemeMode::Light, false),
            ThemePalette::resolve(ThemeMode::Dark, false),
            ThemePalette::resolve(ThemeMode::Light, true),
        ] {
            let dl = downloads_layout(&d_snap, 0.0);
            let mut d_pm = Pixmap::new(dl.width.ceil() as u32, dl.height.ceil() as u32).unwrap();
            let mut d_pm_alt =
                Pixmap::new(dl.width.ceil() as u32, dl.height.ceil() as u32).unwrap();
            let mut row_cache = None;
            draw_downloads_panel(
                &mut d_pm,
                &d_snap,
                0.0,
                Some(QuickPanelTarget::DownloadReveal(2)),
                Some(QuickPanelTarget::OpenFullDownloads),
                1.0,
                &palette,
                &mut row_cache,
            );
            let cached_ptr = row_cache.as_ref().map(|pm| pm.data().as_ptr());
            assert!(cached_ptr.is_some());
            draw_downloads_panel(
                &mut d_pm_alt,
                &d_snap,
                0.0,
                Some(QuickPanelTarget::DownloadReveal(2)),
                Some(QuickPanelTarget::OpenFullDownloads),
                1.0,
                &palette,
                &mut row_cache,
            );
            assert_eq!(
                row_cache.as_ref().map(|pm| pm.data().as_ptr()),
                cached_ptr,
                "aynı boyutta satır ara belleği yeniden ayrılmamalı"
            );
            assert_eq!(
                d_pm.data(),
                d_pm_alt.data(),
                "statik belirsiz ilerleme çubuğu fazdan bağımsız olmalı"
            );
            assert!(d_pm.data().iter().any(|&b| b != 0));

            let sl = settings_layout(&s_snap);
            let mut s_pm = Pixmap::new(sl.width.ceil() as u32, sl.height.ceil() as u32).unwrap();
            draw_settings_panel(
                &mut s_pm,
                &s_snap,
                Some(QuickPanelTarget::ToggleVerticalTabs),
                Some(QuickPanelTarget::ThemeDark),
                1.0,
                &palette,
            );
            assert!(s_pm.data().iter().any(|&b| b != 0));
        }
    }
}
