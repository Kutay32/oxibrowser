//! Browser UI - winit + softbuffer ile pencere yönetimi
#[cfg(test)]
#[path = "ui_bench.rs"]
mod ui_bench;

use crate::browser::{
    Browser, CookieItem, DownloadInterruptReason, NavigationTarget, DEFAULT_ZOOM_PERCENT,
};
use crate::chrome_menu::{
    self, MenuAction, MenuPopupState, BOOKMARKS_BAR_HEIGHT, POPUP_MENU_HEIGHT, POPUP_MENU_WIDTH,
};
use crate::command_palette::{
    self, CommandAction, CommandItem, MAX_TAB_SEARCH_ITEMS, PALETTE_MAX_ITEMS, PALETTE_WIDTH,
};
use crate::favicon_cache::{
    self, FaviconCache, FaviconFetcher, FaviconFetchResult, FAVICON_MAX_IN_FLIGHT,
};
use crate::find_bar::{self, FindBarHit, FindBarState, FIND_BAR_HEIGHT};
use crate::icons;
use crate::input::{
    extract_printable_text, sanitize_pasted_text, FocusTarget, ModifierFlags, ShortcutRateLimiter,
};
use crate::media_controls::{
    self, MediaActionResult, MediaCommand, MediaEventKind, MediaIpcEvent, MediaKind,
    MediaPanelSnapshot, MediaPositionCoordinator, MediaPositionEvent, MediaRegistry, MediaTabMeta,
    MediaTarget, PendingMediaPositionQueue, PendingMediaQueue, MAX_PENDING_MEDIA_RESULTS,
};
use crate::navbar::{self, NavControl, QuickAction, ToolbarBtnState, ToolbarLayout, ToolbarPins};
use crate::omnibox::{self, OmniboxSuggestion};
use crate::quick_panels::{
    self, DownloadUiThrottle, QuickDownloadsSnapshot, QuickPanelAction, QuickPanelKind,
    QuickPanelTarget, QuickSettingsSnapshot,
};
use crate::render::{fill_rounded_rect, fill_rounded_rect_top, fit_text_exact, stroke_rounded_rect};
use crate::shield::NavigationDecision;
use crate::tab_drag::{self, TabDragState};
use crate::tab_groups::{
    EaseAnim, SplitViewState, TabGroupColor, TabGroupRegistry, VERTICAL_SIDEBAR_WIDTH,
};
use crate::theme::ThemePalette;
use crate::types::{Color, TextAlign};
use serde::Deserialize;
use softbuffer::Surface;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tiny_skia::Pixmap;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowAttributes};
use wry::dpi::{LogicalPosition as WryLogicalPosition, LogicalSize as WryLogicalSize};
use wry::{NewWindowResponse, PageLoadEvent, Rect as WryRect, WebView, WebViewBuilder};

#[cfg(windows)]
#[path = "extension_ui.rs"]
mod extension_ui;

const TAB_STRIP_HEIGHT: f32 = 40.0;
const TOOLBAR_HEIGHT: f32 = navbar::TOOLBAR_HEIGHT;
const CHROME_HEIGHT: f32 = TAB_STRIP_HEIGHT + TOOLBAR_HEIGHT + 1.0;
const CAPTION_BTN_WIDTH: f32 = 46.0;
const CAPTION_AREA_WIDTH: f32 = CAPTION_BTN_WIDTH * 3.0;
const RESIZE_BORDER: f32 = 6.0;
const SCROLLBAR_WIDTH: f32 = 8.0;
const SCROLL_EASE_SECONDS: f32 = 0.10;
const MAX_VAULT_COPY_BYTES: usize = 8192;
const MAX_TOOLBAR_EXTENSIONS: usize = navbar::MAX_TOOLBAR_EXTENSIONS;
const EXT_ICON_DRAW_SIZE: f32 = navbar::EXT_ICON_DRAW_SIZE;

fn toolbar_layout_for_media(
    logical_width: f32,
    ext_count: usize,
    pins: ToolbarPins,
    has_media: bool,
) -> ToolbarLayout {
    ToolbarLayout::compute_with_media(logical_width, TAB_STRIP_HEIGHT, ext_count, pins, has_media)
}

fn toolbar_layout(logical_width: f32, ext_count: usize, pins: ToolbarPins) -> ToolbarLayout {
    toolbar_layout_for_media(logical_width, ext_count, pins, false)
}

fn media_target_to_quick(target: MediaTarget) -> QuickPanelTarget {
    match target {
        MediaTarget::Close => QuickPanelTarget::Close,
        MediaTarget::Select(i) => QuickPanelTarget::MediaSelect(i),
        MediaTarget::Return(i) => QuickPanelTarget::MediaReturn(i),
        MediaTarget::PlayPause(i) => QuickPanelTarget::MediaPlayPause(i),
        MediaTarget::Mute(i) => QuickPanelTarget::MediaMute(i),
        MediaTarget::Pip(i) => QuickPanelTarget::MediaPip(i),
        MediaTarget::SeekBar(i) => QuickPanelTarget::MediaSeekBar(i),
        MediaTarget::SeekBack10(i) => QuickPanelTarget::MediaSeekBack10(i),
        MediaTarget::SeekForward10(i) => QuickPanelTarget::MediaSeekForward10(i),
        MediaTarget::VolumeBar(i) => QuickPanelTarget::MediaVolumeBar(i),
        MediaTarget::SpeedDown(i) => QuickPanelTarget::MediaSpeedDown(i),
        MediaTarget::SpeedUp(i) => QuickPanelTarget::MediaSpeedUp(i),
    }
}

fn quick_target_to_media(target: QuickPanelTarget) -> Option<MediaTarget> {
    match target {
        QuickPanelTarget::Close => Some(MediaTarget::Close),
        QuickPanelTarget::MediaSelect(i) => Some(MediaTarget::Select(i)),
        QuickPanelTarget::MediaReturn(i) => Some(MediaTarget::Return(i)),
        QuickPanelTarget::MediaPlayPause(i) => Some(MediaTarget::PlayPause(i)),
        QuickPanelTarget::MediaMute(i) => Some(MediaTarget::Mute(i)),
        QuickPanelTarget::MediaPip(i) => Some(MediaTarget::Pip(i)),
        QuickPanelTarget::MediaSeekBar(i) => Some(MediaTarget::SeekBar(i)),
        QuickPanelTarget::MediaSeekBack10(i) => Some(MediaTarget::SeekBack10(i)),
        QuickPanelTarget::MediaSeekForward10(i) => Some(MediaTarget::SeekForward10(i)),
        QuickPanelTarget::MediaVolumeBar(i) => Some(MediaTarget::VolumeBar(i)),
        QuickPanelTarget::MediaSpeedDown(i) => Some(MediaTarget::SpeedDown(i)),
        QuickPanelTarget::MediaSpeedUp(i) => Some(MediaTarget::SpeedUp(i)),
        _ => None,
    }
}

fn panel_resize_move_needed(
    cur_size: (u32, u32),
    target_size: (u32, u32),
    cur_pos: Option<(i32, i32)>,
    target_pos: Option<(i32, i32)>,
) -> (bool, bool) {
    let need_resize = (cur_size.0 as i64 - target_size.0 as i64).abs() > 1
        || (cur_size.1 as i64 - target_size.1 as i64).abs() > 1;
    let need_move = match (cur_pos, target_pos) {
        (Some(cur), Some(tgt)) => {
            (cur.0 as i64 - tgt.0 as i64).abs() > 1 || (cur.1 as i64 - tgt.1 as i64).abs() > 1
        }
        (None, Some(_)) => true,
        (_, None) => false,
    };
    (need_resize, need_move)
}

fn media_layout_to_quick(layout: media_controls::MediaPanelLayout) -> quick_panels::QuickPanelLayout {
    quick_panels::QuickPanelLayout {
        width: layout.width,
        height: layout.height,
        viewport: layout.viewport,
        content_height: layout.viewport.map_or(0.0, |v| v.h + layout.max_scroll),
        max_scroll: layout.max_scroll,
        scroll_offset: layout.scroll_offset,
        items: layout
            .items
            .into_iter()
            .map(|item| quick_panels::LayoutItem {
                target: media_target_to_quick(item.target),
                rect: item.rect,
            })
            .collect(),
        focus_targets: layout
            .focus_targets
            .into_iter()
            .map(media_target_to_quick)
            .collect(),
        rows: Vec::new(),
    }
}

#[cfg(test)]
fn visible_toolbar_ext_count(logical_width: f32, total: usize) -> usize {
    toolbar_layout(logical_width, total, ToolbarPins::default()).visible_ext_count
}

#[cfg(test)]
fn url_bar_right_edge(logical_width: f32, ext_count: usize) -> f32 {
    toolbar_layout(logical_width, ext_count, ToolbarPins::default())
        .url_bar
        .right()
}

#[cfg(test)]
fn extension_btn_rect(width: f32, count: usize, idx: usize) -> (f32, f32, f32, f32) {
    let r = toolbar_layout(width, count, ToolbarPins::default()).extensions[idx];
    (r.x, r.y, r.w, r.h)
}

#[cfg(test)]
fn extension_hit(width: f32, count: usize, mx: f32, my: f32) -> Option<usize> {
    match toolbar_layout(width, count, ToolbarPins::default()).hit_test(mx, my) {
        Some(NavControl::Extension(i)) => Some(i),
        _ => None,
    }
}

// Chrome hit region IDs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ChromeHit {
    Back,
    Forward,
    Refresh,
    Home,
    FindToggle,
    UrlBar,
    SearchAction,
    Bookmark,
    QuickAccess(QuickAction),
    Media,
    NewTab,
    CloseTab(usize),
    TabScrollLeft,
    TabScrollRight,
    Extension(usize),
    Vault,
    Profile,
    Menu,
    WinMinimize,
    WinMaximize,
    WinClose,
    FindInput,
    FindPrev,
    FindNext,
    FindClose,
    AutofillApprove,
    AutofillDeny,
    AutofillUnlockVault,
}

impl ChromeHit {
    fn from_nav(control: NavControl) -> Self {
        match control {
            NavControl::Back => Self::Back,
            NavControl::Forward => Self::Forward,
            NavControl::Refresh => Self::Refresh,
            NavControl::Home => Self::Home,
            NavControl::FindToggle => Self::FindToggle,
            NavControl::UrlBar => Self::UrlBar,
            NavControl::SearchAction => Self::SearchAction,
            NavControl::Bookmark => Self::Bookmark,
            NavControl::QuickAccess(action) => Self::QuickAccess(action),
            NavControl::Media => Self::Media,
            NavControl::Extension(idx) => Self::Extension(idx),
            NavControl::Vault => Self::Vault,
            NavControl::Profile => Self::Profile,
            NavControl::Menu => Self::Menu,
        }
    }

    fn to_nav(self) -> Option<NavControl> {
        match self {
            Self::Back => Some(NavControl::Back),
            Self::Forward => Some(NavControl::Forward),
            Self::Refresh => Some(NavControl::Refresh),
            Self::Home => Some(NavControl::Home),
            Self::FindToggle => Some(NavControl::FindToggle),
            Self::UrlBar => Some(NavControl::UrlBar),
            Self::SearchAction => Some(NavControl::SearchAction),
            Self::Bookmark => Some(NavControl::Bookmark),
            Self::QuickAccess(action) => Some(NavControl::QuickAccess(action)),
            Self::Media => Some(NavControl::Media),
            Self::Extension(idx) => Some(NavControl::Extension(idx)),
            Self::Vault => Some(NavControl::Vault),
            Self::Profile => Some(NavControl::Profile),
            Self::Menu => Some(NavControl::Menu),
            _ => None,
        }
    }

    fn a11y_node_id(self) -> Option<u64> {
        match self {
            Self::Back => Some(crate::a11y::BTN_BACK_ID),
            Self::Forward => Some(crate::a11y::BTN_FORWARD_ID),
            Self::Refresh => Some(crate::a11y::BTN_RELOAD_ID),
            Self::Home => Some(crate::a11y::BTN_HOME_ID),
            Self::FindToggle => Some(crate::a11y::BTN_FIND_ID),
            Self::SearchAction => Some(crate::a11y::BTN_SEARCH_ACTION_ID),
            Self::Bookmark => Some(crate::a11y::BTN_BOOKMARK_ID),
            Self::QuickAccess(QuickAction::TabSearch) => Some(crate::a11y::BTN_QUICK_TAB_SEARCH_ID),
            Self::QuickAccess(QuickAction::Downloads) => Some(crate::a11y::BTN_QUICK_DOWNLOADS_ID),
            Self::QuickAccess(QuickAction::Settings) => Some(crate::a11y::BTN_QUICK_SETTINGS_ID),
            Self::QuickAccess(QuickAction::History) => Some(crate::a11y::BTN_QUICK_HISTORY_ID),
            Self::Media => Some(crate::a11y::BTN_MEDIA_ID),
            Self::Extension(idx) if (idx as u64) < crate::a11y::EXT_ID_COUNT => {
                Some(crate::a11y::EXT_ID_BASE + idx as u64)
            }
            Self::Vault => Some(crate::a11y::BTN_VAULT_ID),
            Self::Profile => Some(crate::a11y::BTN_PROFILE_ID),
            Self::Menu => Some(crate::a11y::BTN_MENU_ID),
            _ => None,
        }
    }
}

enum ZoomChange {
    In,
    Out,
    Reset,
}

#[derive(Debug)]
enum AppEvent {
    A11y(accesskit::ActionRequest),
    PopupA11y {
        surface: crate::a11y::A11ySurfaceKind,
        generation: u64,
        request: accesskit::ActionRequest,
    },
    InstanceMailbox,
    FaviconReady,
    DownloadsChanged,
    DownloadsLiveUpdated,
    WebViewBrowserProcessExited {
        tab_id: u32,
        instance_id: u64,
        env_generation: u64,
        browser_process_id: Option<u32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownloadBridgeMode {
    NativeWebView2,
    WryFallback,
}

fn select_download_bridge_mode(is_windows: bool, native_available: Option<bool>) -> DownloadBridgeMode {
    if is_windows && native_available != Some(false) {
        DownloadBridgeMode::NativeWebView2
    } else {
        DownloadBridgeMode::WryFallback
    }
}

#[derive(Debug, Clone)]
struct PendingDownloadCancel {
    op_id: u64,
    action_key: String,
}

const WEBVIEW_RECOVERY_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);
const WEBVIEW_RECOVERY_DELAYS_MS: [u64; 3] = [250, 600, 1200];
const WEBVIEW_RECOVERY_EXHAUSTED_MSG: &str =
    "WebView2 tarayıcı işlemi sürekli kapandı; otomatik kurtarma durduruldu. Yenile (F5) veya sekme değiştirerek yeniden deneyebilirsiniz.";
const WEBVIEW_RECOVERY_EXHAUSTED_RTSS_HINT: &str =
    " Bu işlemde RTSS kanca modülü yüklü görünüyor (neden olduğu kesin değildir); RivaTuner Statistics Server (RTSS) / overlay uygulamasını kapatıp veya devre dışı bırakıp tekrar deneyebilirsiniz.";

#[cfg(windows)]
fn is_rtss_hook_loaded_in_host() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(module_name: *const u16) -> *mut core::ffi::c_void;
    }
    const RTSS_HOOKS64: &[u16] = &[
        b'R' as u16, b'T' as u16, b'S' as u16, b'S' as u16,
        b'H' as u16, b'o' as u16, b'o' as u16, b'k' as u16,
        b's' as u16, b'6' as u16, b'4' as u16, b'.' as u16,
        b'd' as u16, b'l' as u16, b'l' as u16, 0,
    ];
    const RTSS_HOOKS: &[u16] = &[
        b'R' as u16, b'T' as u16, b'S' as u16, b'S' as u16,
        b'H' as u16, b'o' as u16, b'o' as u16, b'k' as u16,
        b's' as u16, b'.' as u16, b'd' as u16, b'l' as u16,
        b'l' as u16, 0,
    ];
    // Read-only lookup inside the current host process only; does not load DLLs or inspect other processes.
    unsafe {
        !GetModuleHandleW(RTSS_HOOKS64.as_ptr()).is_null()
            || !GetModuleHandleW(RTSS_HOOKS.as_ptr()).is_null()
    }
}

#[cfg(not(windows))]
fn is_rtss_hook_loaded_in_host() -> bool {
    false
}

fn webview_recovery_exhausted_message(rtss_hook_loaded: bool) -> String {
    if rtss_hook_loaded {
        format!("{WEBVIEW_RECOVERY_EXHAUSTED_MSG}{WEBVIEW_RECOVERY_EXHAUSTED_RTSS_HINT}")
    } else {
        WEBVIEW_RECOVERY_EXHAUSTED_MSG.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WebViewMeta {
    instance_id: u64,
    env_generation: u64,
    browser_process_id: Option<u32>,
    incognito: bool,
    #[cfg(windows)]
    process_failed_token: Option<i64>,
    #[cfg(windows)]
    download_starting_token: Option<i64>,
}

impl WebViewMeta {
    #[cfg(windows)]
    fn take_process_failed_token(&mut self) -> Option<i64> {
        self.process_failed_token.take()
    }

    #[cfg(windows)]
    fn take_download_starting_token(&mut self) -> Option<i64> {
        self.download_starting_token.take()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WebViewRecoveryPhase {
    Idle,
    PausedUntil(Instant),
    Recovering,
    Exhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecoveryDecision {
    Scheduled(std::time::Duration),
    Exhausted,
    Suppressed,
}

#[derive(Debug, Clone)]
struct WebViewRecoveryState {
    phase: WebViewRecoveryPhase,
    attempt_timestamps: Vec<Instant>,
    awaiting_recovery_ids: HashSet<u32>,
    shutting_down: bool,
}

impl Default for WebViewRecoveryState {
    fn default() -> Self {
        Self {
            phase: WebViewRecoveryPhase::Idle,
            attempt_timestamps: Vec::new(),
            awaiting_recovery_ids: HashSet::new(),
            shutting_down: false,
        }
    }
}

impl WebViewRecoveryState {
    fn prune_window(&mut self, now: Instant) {
        self.attempt_timestamps
            .retain(|ts| now.saturating_duration_since(*ts) < WEBVIEW_RECOVERY_WINDOW);
    }

    fn schedule_attempt(&mut self, now: Instant) -> RecoveryDecision {
        if self.shutting_down {
            return RecoveryDecision::Suppressed;
        }
        self.prune_window(now);
        let used = self.attempt_timestamps.len();
        if used >= WEBVIEW_RECOVERY_DELAYS_MS.len() {
            self.phase = WebViewRecoveryPhase::Exhausted;
            return RecoveryDecision::Exhausted;
        }
        let delay = std::time::Duration::from_millis(WEBVIEW_RECOVERY_DELAYS_MS[used]);
        self.attempt_timestamps.push(now);
        let due = now.checked_add(delay).unwrap_or(now);
        self.phase = WebViewRecoveryPhase::PausedUntil(due);
        RecoveryDecision::Scheduled(delay)
    }

    fn on_browser_process_exited(&mut self, now: Instant, affected_ids: &[u32]) -> RecoveryDecision {
        if self.shutting_down {
            return RecoveryDecision::Suppressed;
        }
        self.awaiting_recovery_ids.extend(affected_ids.iter().copied());
        self.schedule_attempt(now)
    }

    fn on_recovery_create_failed(&mut self, now: Instant) -> RecoveryDecision {
        if self.shutting_down {
            return RecoveryDecision::Suppressed;
        }
        self.schedule_attempt(now)
    }

    fn can_create_webviews(&self) -> bool {
        !self.shutting_down
            && matches!(
                self.phase,
                WebViewRecoveryPhase::Idle | WebViewRecoveryPhase::Recovering
            )
    }

    fn is_recovering(&self) -> bool {
        !self.shutting_down && self.phase == WebViewRecoveryPhase::Recovering
    }

    fn is_exhausted(&self) -> bool {
        !self.shutting_down && self.phase == WebViewRecoveryPhase::Exhausted
    }

    fn is_paused_or_exhausted(&self) -> bool {
        !self.shutting_down
            && matches!(
                self.phase,
                WebViewRecoveryPhase::PausedUntil(_) | WebViewRecoveryPhase::Exhausted
            )
    }

    fn next_wait(&self, now: Instant) -> Option<std::time::Duration> {
        if self.shutting_down {
            return None;
        }
        match self.phase {
            WebViewRecoveryPhase::PausedUntil(due) => Some(due.saturating_duration_since(now)),
            WebViewRecoveryPhase::Idle
            | WebViewRecoveryPhase::Recovering
            | WebViewRecoveryPhase::Exhausted => None,
        }
    }

    fn poll_due(&mut self, now: Instant) -> bool {
        if self.shutting_down {
            return false;
        }
        match self.phase {
            WebViewRecoveryPhase::PausedUntil(due) if now >= due => {
                self.phase = WebViewRecoveryPhase::Recovering;
                true
            }
            _ => false,
        }
    }

    fn mark_tab_recovered(&mut self, tab_id: u32) -> bool {
        self.is_recovering() && self.awaiting_recovery_ids.remove(&tab_id)
    }

    fn finish_recovery_sync(&mut self) {
        if self.phase == WebViewRecoveryPhase::Recovering {
            self.phase = WebViewRecoveryPhase::Idle;
            self.awaiting_recovery_ids.clear();
        }
    }

    fn request_manual_retry(&mut self) -> bool {
        if self.shutting_down {
            return false;
        }
        match self.phase {
            WebViewRecoveryPhase::Exhausted => {
                self.attempt_timestamps.clear();
                self.phase = if self.awaiting_recovery_ids.is_empty() {
                    WebViewRecoveryPhase::Idle
                } else {
                    WebViewRecoveryPhase::Recovering
                };
                true
            }
            WebViewRecoveryPhase::PausedUntil(_) => {
                self.phase = if self.awaiting_recovery_ids.is_empty() {
                    WebViewRecoveryPhase::Idle
                } else {
                    WebViewRecoveryPhase::Recovering
                };
                true
            }
            WebViewRecoveryPhase::Idle | WebViewRecoveryPhase::Recovering => false,
        }
    }

    fn cancel(&mut self) {
        self.phase = WebViewRecoveryPhase::Idle;
        self.awaiting_recovery_ids.clear();
    }

    fn begin_shutdown(&mut self) {
        self.shutting_down = true;
        self.cancel();
    }
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PostExtensionSyncAction {
    Continue,
    StopCreating,
    AbortShutdown,
}

#[cfg(any(windows, test))]
fn evaluate_post_extension_sync(
    shutting_down: bool,
    can_create_webviews: bool,
    view_still_present: bool,
    webview_meta: &HashMap<u32, WebViewMeta>,
    tab_id: u32,
    instance_id: u64,
    env_generation: u64,
) -> PostExtensionSyncAction {
    if shutting_down {
        return PostExtensionSyncAction::AbortShutdown;
    }
    let same_live_identity = view_still_present
        && webview_meta.get(&tab_id).is_some_and(|meta| {
            meta.instance_id == instance_id && meta.env_generation == env_generation
        });
    if !same_live_identity || !can_create_webviews {
        return PostExtensionSyncAction::StopCreating;
    }
    PostExtensionSyncAction::Continue
}

#[cfg(any(windows, test))]
fn should_reset_extension_ui_after_exit(
    extension_ui_initialized: bool,
    affected_non_incognito: bool,
    remaining_webview_meta: &HashMap<u32, WebViewMeta>,
) -> bool {
    affected_non_incognito
        || (extension_ui_initialized
            && !remaining_webview_meta.values().any(|meta| !meta.incognito))
}

fn validate_browser_process_exit_event(
    shutting_down: bool,
    webview_meta: &HashMap<u32, WebViewMeta>,
    tab_id: u32,
    instance_id: u64,
    env_generation: u64,
) -> bool {
    if shutting_down {
        return false;
    }
    webview_meta.get(&tab_id).is_some_and(|meta| {
        meta.instance_id == instance_id && meta.env_generation == env_generation
    })
}

fn select_affected_webviews(
    webview_meta: &HashMap<u32, WebViewMeta>,
    event_env_generation: u64,
    browser_process_id: Option<u32>,
) -> Vec<u32> {
    let mut affected: Vec<u32> = webview_meta
        .iter()
        .filter(|(_, meta)| match browser_process_id {
            Some(dead_pid) => {
                (meta.browser_process_id == Some(dead_pid)
                    && meta.env_generation <= event_env_generation)
                    || (meta.browser_process_id.is_none()
                        && meta.env_generation == event_env_generation)
            }
            None => meta.env_generation == event_env_generation,
        })
        .map(|(&id, _)| id)
        .collect();
    affected.sort_unstable();
    affected
}

fn select_needed_webview_ids(active_id: Option<u32>, split_view: &SplitViewState) -> Vec<u32> {
    let mut needed_ids = Vec::new();
    if let Some(aid) = active_id {
        needed_ids.push(aid);
    }
    if split_view.active {
        if let Some(lid) = split_view.left_tab_id {
            if !needed_ids.contains(&lid) {
                needed_ids.push(lid);
            }
        }
        if let Some(rid) = split_view.right_tab_id {
            if !needed_ids.contains(&rid) {
                needed_ids.push(rid);
            }
        }
    }
    needed_ids
}

#[cfg(any(windows, test))]
fn is_browser_process_exited_kind(kind: i32) -> bool {
    #[cfg(windows)]
    {
        kind == webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED.0
    }
    #[cfg(not(windows))]
    {
        kind == 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstanceMailboxMode {
    Disabled,
    Watching,
    PollingFallback,
}

fn should_drain_instance_mailbox(
    mode: InstanceMailboxMode,
    initial_scan_pending: bool,
    wake_pending: bool,
    has_more: bool,
    last_poll: Option<Instant>,
    now: Instant,
) -> bool {
    if mode == InstanceMailboxMode::Disabled {
        return false;
    }
    if initial_scan_pending || wake_pending || has_more {
        return true;
    }
    if mode == InstanceMailboxMode::PollingFallback {
        return match last_poll {
            Some(last) => {
                now.saturating_duration_since(last) >= crate::instance::MAILBOX_POLL_INTERVAL
            }
            None => true,
        };
    }
    false
}

fn compute_instance_mailbox_wait(
    has_mailbox: bool,
    mode: InstanceMailboxMode,
    initial_scan_pending: bool,
    wake_pending: bool,
    has_more: bool,
    last_poll: Option<Instant>,
    now: Instant,
) -> Option<std::time::Duration> {
    if !has_mailbox || mode == InstanceMailboxMode::Disabled {
        return None;
    }
    if initial_scan_pending || wake_pending || has_more {
        return Some(std::time::Duration::ZERO);
    }
    match mode {
        InstanceMailboxMode::Disabled | InstanceMailboxMode::Watching => None,
        InstanceMailboxMode::PollingFallback => Some(match last_poll {
            Some(last) => crate::instance::MAILBOX_POLL_INTERVAL
                .saturating_sub(now.saturating_duration_since(last)),
            None => std::time::Duration::ZERO,
        }),
    }
}

/// Browser UI yöneticisi
pub struct BrowserUI {
    browser: Arc<Mutex<Browser>>,
    instance_mailbox: Option<PathBuf>,
}

impl BrowserUI {
    pub fn new(mut browser: Browser) -> Self {
        browser.enable_ui_managed_fast_persist();
        Self {
            browser: Arc::new(Mutex::new(browser)),
            instance_mailbox: None,
        }
    }

    pub fn set_instance_mailbox(&mut self, mailbox_dir: PathBuf) {
        self.instance_mailbox = Some(mailbox_dir);
    }

    pub fn run(&mut self) -> Result<(), String> {
        let event_loop =
            EventLoop::<AppEvent>::with_user_event().build()
                .map_err(|e| format!("Event loop oluşturulamadı: {}", e))?;

        let (profile_dir, hw_profile, dns_provider, ubol_enabled, cookie_policy, initial_exts) = self
            .browser
            .lock()
            .map(|b| {
                (
                    b.profile_dir(),
                    b.profile.data.settings.hw_accel_profile,
                    b.profile.data.settings.dns_provider,
                    b.profile.data.settings.adblock_ubol_enabled,
                    b.profile.data.settings.cookie_policy,
                    b.profile.data.extensions.clone(),
                )
            })
            .unwrap_or_else(|_| {
                (
                    std::env::temp_dir().join("oxibrowser-fallback"),
                    crate::hw_accel::HwAccelProfile::Auto,
                    crate::dns::DnsProvider::Cloudflare,
                    true,
                    crate::cookies::CookiePolicyMode::StandardBlockTrackers,
                    Vec::new(),
                )
            });

        let webview_data_dir = profile_dir.join("webview2-data");
        let _ = crate::dns::apply_doh_to_webview_local_state(&webview_data_dir, dns_provider);
        let _ = crate::tracker_guard::apply_privacy_prefs_to_webview(
            &webview_data_dir,
            cookie_policy != crate::cookies::CookiePolicyMode::AllowAll,
        );
        let launch_hw_args = crate::hw_accel::build_browser_launch_args(hw_profile, dns_provider);
        let active_extensions_dir = crate::extensions::sync_all_active_extensions(
            &profile_dir,
            ubol_enabled,
            &initial_exts,
        );
        let web_context = wry::WebContext::new(Some(webview_data_dir));
        let pending_ubol_result: Arc<
            Mutex<Option<Result<crate::adblock::UbolMetadata, String>>>,
        > = Arc::new(Mutex::new(None));
        let pending_cws_install_results: Arc<
            Mutex<Vec<(String, Result<crate::extensions::InstalledExtension, String>)>>,
        > = Arc::new(Mutex::new(Vec::new()));
        let mut ubol_install_running = false;

        if ubol_enabled
            && active_extensions_dir.as_ref().is_none_or(|dir| {
                !dir.join(crate::adblock::UBOL_DIR_NAME)
                    .join("manifest.json")
                    .is_file()
            })
            && crate::adblock::detect_installed_ubol(&profile_dir).is_none()
            && std::env::var_os("OXIBROWSER_OFFLINE").is_none()
        {
            if let Ok(mut b) = self.browser.lock() {
                b.ubol_status = crate::adblock::UbolStatus::Installing;
            }
            ubol_install_running = true;
            let p_dir = profile_dir.clone();
            let slot = pending_ubol_result.clone();
            if let Err(err) = std::thread::Builder::new()
                .name("oxibrowser-ubol-setup".to_string())
                .spawn(move || {
                    let res = crate::adblock::install_or_update_ubol(&p_dir);
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(res);
                    }
                }) {
                if let Ok(mut guard) = pending_ubol_result.lock() {
                    *guard = Some(Err(format!("uBOL başlatılamadı: {err}")));
                }
            }
        }

        let mut app = BrowserApp {
            ui: self.browser.clone(),
            instance_mailbox: self.instance_mailbox.clone(),
            instance_watcher: None,
            instance_fallback_mode: false,
            instance_initial_scan_pending: false,
            instance_wake_pending: false,
            instance_has_more: false,
            last_instance_poll: None,
            page_render_cache: PageRenderCache::default(),
            pixmap: None,
            window: None,
            context: None,
            surface: None,
            cursor_pos: PhysicalPosition::new(0.0, 0.0),
            mouse_down: false,
            modifiers: winit::keyboard::ModifiersState::empty(),
            webviews: HashMap::new(),
            webview_states: HashMap::new(),
            webview_meta: HashMap::new(),
            next_webview_instance_id: 1,
            env_generation: 0,
            webview_recovery: WebViewRecoveryState::default(),
            startup_page_ready_tracker: None,
            #[cfg(windows)]
            startup_nav_tokens: None,
            shutting_down: false,
            last_autofill_keys: HashMap::new(),
            launch_hw_args,
            web_context,
            active_extensions_dir,
            #[cfg(windows)]
            extension_ui: extension_ui::ExtensionUi::default(),
            ubol_install_running,
            pending_ubol_result,
            cws_installs_in_flight: HashSet::new(),
            pending_cws_install_results,
            tab_last_active: HashMap::new(),
            last_sleep_sweep: Instant::now(),
            loading_anim_started: None,
            scroll_target: 0.0,
            scroll_animating: false,
            last_scroll_frame: None,
            needs_redraw: true,
            hovered_tab_index: None,
            hovered_close_tab: None,
            hovered_new_tab: false,
            hovered_toolbar_btn: None,
            pressed_toolbar_btn: None,
            focused_toolbar_btn: None,
            menu_open: false,
            menu_popup_mode: MenuPopupMode::Main,
            overflow_bookmarks: Vec::new(),
            overflow_cache_key: None,
            overflow_anchor_x: 0.0,
            overflow_selected: None,
            overflow_hovered: None,
            overflow_scroll: 0,
            bookmarks_bar_cache: None,
            hovered_menu_action: None,
            menu_focused_action: None,
            menu_window: None,
            menu_surface: None,
            menu_pixmap: None,
            menu_cursor_pos: PhysicalPosition::new(0.0, 0.0),
            menu_needs_open: false,
            menu_needs_redraw: false,
            menu_closed_at: None,
            menu_return_focus: None,
            menu_a11y: None,
            menu_a11y_actions: HashMap::new(),
            overflow_a11y_actions: HashMap::new(),
            omnibox_window: None,
            omnibox_surface: None,
            omnibox_pixmap: None,
            omnibox_popup_open: false,
            omnibox_needs_open: false,
            omnibox_needs_redraw: false,
            omnibox_cursor_pos: PhysicalPosition::new(-1.0, -1.0),
            palette_open: false,
            palette_query: String::new(),
            palette_items: Vec::new(),
            palette_cache: command_palette::PaletteCache::new(),
            palette_selected: None,
            palette_scroll_offset: 0,
            palette_owner_id: None,
            palette_return_focus: None,
            palette_mru_cycle: false,
            tab_cycle: None,
            palette_window: None,
            palette_surface: None,
            palette_pixmap: None,
            palette_needs_open: false,
            palette_needs_redraw: false,
            palette_cursor_pos: PhysicalPosition::new(-1.0, -1.0),
            palette_closed_at: None,
            palette_a11y: None,
            palette_a11y_actions: HashMap::new(),
            quick_panel_kind: None,
            quick_panel_open: false,
            quick_panel_window: None,
            quick_panel_surface: None,
            quick_panel_pixmap: None,
            quick_panel_row_pixmap: None,
            quick_panel_needs_open: false,
            quick_panel_needs_redraw: false,
            quick_panel_cursor_pos: PhysicalPosition::new(-1.0, -1.0),
            quick_panel_hovered: None,
            quick_panel_pressed: None,
            quick_panel_focused: None,
            quick_panel_scroll_y: 0.0,
            quick_panel_closed_at: None,
            quick_panel_a11y: None,
            quick_panel_a11y_fresh_from_open: false,
            quick_panel_media_first_frame_presented: false,
            downloads_a11y_actions: HashMap::new(),
            settings_a11y_actions: HashMap::new(),
            media_a11y_actions: HashMap::new(),
            quick_panel_downloads: QuickDownloadsSnapshot::default(),
            quick_panel_settings: QuickSettingsSnapshot::default(),
            quick_panel_media: MediaPanelSnapshot::default(),
            quick_panel_download_dirty: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            download_ui_throttle: std::rc::Rc::new(std::cell::RefCell::new(DownloadUiThrottle::new())),
            pending_download_cancels: Arc::new(Mutex::new(Vec::new())),
            #[cfg(windows)]
            native_downloads_available: None,
            #[cfg(windows)]
            native_downloads: std::rc::Rc::new(std::cell::RefCell::new(NativeDownloadRegistry::new())),
            omnibox_suggestions: Vec::new(),
            omnibox_cache: omnibox::OmniboxCache::new(),
            omnibox_selected: None,
            hovered_omnibox_row: None,
            hovered_bookmark_url: None,
            focused_bookmark_url: None,
            active_autofill_banner: None,
            hovered_autofill_btn: None,
            focused_autofill_btn: None,
            last_banner_check_key: None,
            dismissed_unlock_banners: HashSet::new(),
            hovered_link_url: None,
            window_width: 1024.0,
            scale_factor: 1.0,
            url_input: crate::url_input::UrlInputState::new(),
            focus_target: FocusTarget::WebPage,
            find_bar: FindBarState::new(),
            find_bar_focused_hit: None,
            find_bar_return_focus: None,
            shortcut_limiter: Arc::new(Mutex::new(ShortcutRateLimiter::default())),
            pending_shortcuts: Arc::new(Mutex::new(Vec::new())),
            pending_vault_actions: Arc::new(Mutex::new(Vec::new())),
            pending_bookmark_actions: Arc::new(Mutex::new(Vec::new())),
            pending_copy_texts: Arc::new(Mutex::new(Vec::new())),
            pending_webview_focus: Arc::new(Mutex::new(None)),
            pending_find_results: Arc::new(Mutex::new(None)),
            pending_https_upgrades: Arc::new(Mutex::new(Vec::new())),
            pending_cookie_sweeps: Arc::new(Mutex::new(HashSet::new())),
            pending_start_searches: Arc::new(Mutex::new(Vec::new())),
            pending_pick_download_dir: Arc::new(Mutex::new(false)),
            pending_html_fullscreen: Arc::new(Mutex::new(None)),
            pending_favicon_requests: Arc::new(Mutex::new(Vec::new())),
            pending_favicon_results: Arc::new(Mutex::new(Vec::new())),
            pending_favicon_hosts: HashSet::new(),
            favicon_cache: FaviconCache::new(),
            favicon_fetcher: FaviconFetcher::new(FAVICON_MAX_IN_FLIGHT),
            ext_icon_cache: HashMap::new(),
            pending_media_audio: Arc::new(Mutex::new(Vec::new())),
            pending_audio_resync: Arc::new(Mutex::new(HashSet::new())),
            media_registry: MediaRegistry::default(),
            media_position_coordinator: MediaPositionCoordinator::default(),
            media_legacy_controls: media_controls::media_legacy_controls_requested(),
            media_position_updates_enabled: media_controls::media_position_updates_requested(
                media_controls::media_legacy_controls_requested(),
            ),
            pending_media_events: Arc::new(Mutex::new(PendingMediaQueue::default())),
            pending_media_positions: Arc::new(Mutex::new(PendingMediaPositionQueue::default())),
            active_media_pos_filter: Arc::new(Mutex::new(None)),
            pending_media_resets: Arc::new(Mutex::new(HashSet::new())),
            pending_media_results: Arc::new(Mutex::new(Vec::new())),
            last_applied_dark_mode: None,
            tab_groups: TabGroupRegistry::default(),
            split_view: SplitViewState::default(),
            split_dragging: false,
            sidebar_scroll_y: 0.0,
            sidebar_scroll_follow_active: true,
            sidebar_anim: EaseAnim::new(0.0, 0.0, 0.0),
            needs_full_blit: true,
            hovered_vertical_tab: None,
            hovered_vertical_close: None,
            hovered_mute_tab: None,
            last_window_title: String::new(),
            profile_error_shown: false,
            last_titlebar_click: None,
            anim_last_frame: None,
            loading_phase: 0.0,
            close_hover_alpha: 0.0,
            is_maximized: false,
            fullscreen: FullscreenState::default(),
            fullscreen_restore_focus: None,
            tab_drag: None,
            tab_scroll_first: 0,
            tab_scroll_follow_active: true,
            last_tab_drag_scroll: None,
            a11y_adapter: None,
            a11y_proxy: event_loop.create_proxy(),
            a11y_next_generation: 1,
            menu_focused: false,
            a11y_snapshot: Arc::new(Mutex::new(crate::a11y::ChromeA11yState {
                snapshot: crate::a11y::ChromeA11ySnapshot {
                    scale: 1.0,
                    menu_focused: false,
                    window_title: "OxiBrowser".to_string(),
                    url_value: String::new(),
                    url_focused: false,
                    url_bounds: (194.0, TAB_STRIP_HEIGHT as f64 + 7.0, 800.0, 32.0),
                    tabs: Vec::new(),
                    back_bounds: (12.0, TAB_STRIP_HEIGHT as f64 + 8.0, 30.0, 30.0),
                    forward_bounds: (48.0, TAB_STRIP_HEIGHT as f64 + 8.0, 30.0, 30.0),
                    reload_bounds: (84.0, TAB_STRIP_HEIGHT as f64 + 8.0, 30.0, 30.0),
                    home_bounds: (120.0, TAB_STRIP_HEIGHT as f64 + 8.0, 30.0, 30.0),
                    new_tab_bounds: (0.0, 8.0, 28.0, 28.0),
                    menu_bounds: (1158.0, TAB_STRIP_HEIGHT as f64 + 8.0, 30.0, 30.0),
                    tablist_bounds: (0.0, 0.0, 1062.0, TAB_STRIP_HEIGHT as f64),
                },
                tab_scroll: crate::a11y::A11yTabScrollControls::default(),
                toolbar_controls: Vec::new(),
                focused_node_id: None,
            })),
            a11y_extras: Arc::new(Mutex::new(crate::a11y::ChromeA11yExtras::default())),
            main_a11y_actions: crate::a11y::MainA11yActionMap::default(),
        };

        event_loop
            .run_app(&mut app)
            .map_err(|e| format!("Event loop hatası: {}", e))?;

        Ok(())
    }
}

/// winit ApplicationHandler implementasyonu
struct BrowserApp {
    ui: Arc<Mutex<Browser>>,
    instance_mailbox: Option<PathBuf>,
    instance_watcher: Option<crate::instance::MailboxWatcher>,
    instance_fallback_mode: bool,
    instance_initial_scan_pending: bool,
    instance_wake_pending: bool,
    instance_has_more: bool,
    last_instance_poll: Option<Instant>,
    page_render_cache: PageRenderCache,
    pixmap: Option<Pixmap>,
    window: Option<Arc<Window>>,
    context: Option<softbuffer::Context<Arc<Window>>>,
    surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    cursor_pos: PhysicalPosition<f64>,
    mouse_down: bool,
    modifiers: winit::keyboard::ModifiersState,
    webviews: HashMap<u32, WebView>,
    webview_states: HashMap<u32, WebViewAppliedState>,
    webview_meta: HashMap<u32, WebViewMeta>,
    next_webview_instance_id: u64,
    env_generation: u64,
    webview_recovery: WebViewRecoveryState,
    startup_page_ready_tracker: Option<Arc<Mutex<StartupPageLoadTracker>>>,
    #[cfg(windows)]
    startup_nav_tokens: Option<(u32, u64, u64, StartupNavTokens)>,
    shutting_down: bool,
    last_autofill_keys: HashMap<u32, String>,
    launch_hw_args: String,
    web_context: wry::WebContext,
    active_extensions_dir: Option<PathBuf>,
    #[cfg(windows)]
    extension_ui: extension_ui::ExtensionUi,
    ubol_install_running: bool,
    pending_ubol_result: Arc<Mutex<Option<Result<crate::adblock::UbolMetadata, String>>>>,
    cws_installs_in_flight: HashSet<String>,
    pending_cws_install_results:
        Arc<Mutex<Vec<(String, Result<crate::extensions::InstalledExtension, String>)>>>,
    tab_last_active: HashMap<u32, Instant>,
    last_sleep_sweep: Instant,
    loading_anim_started: Option<(Option<u32>, Instant)>,
    scroll_target: f32,
    scroll_animating: bool,
    last_scroll_frame: Option<Instant>,
    needs_redraw: bool,
    hovered_tab_index: Option<usize>,
    hovered_close_tab: Option<usize>,
    hovered_new_tab: bool,
    hovered_toolbar_btn: Option<ChromeHit>,
    pressed_toolbar_btn: Option<ChromeHit>,
    focused_toolbar_btn: Option<ChromeHit>,
    menu_open: bool,
    menu_popup_mode: MenuPopupMode,
    overflow_bookmarks: Vec<crate::browser::Bookmark>,
    overflow_cache_key: Option<(u64, u32)>,
    overflow_anchor_x: f32,
    overflow_selected: Option<usize>,
    overflow_hovered: Option<usize>,
    overflow_scroll: usize,
    bookmarks_bar_cache: Option<(u64, u32, u32, chrome_menu::VisibleBookmarksBar)>,
    hovered_menu_action: Option<MenuAction>,
    menu_focused_action: Option<MenuAction>,
    menu_window: Option<Arc<Window>>,
    menu_surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    menu_pixmap: Option<Pixmap>,
    menu_cursor_pos: PhysicalPosition<f64>,
    menu_needs_open: bool,
    menu_needs_redraw: bool,
    menu_closed_at: Option<Instant>,
    menu_return_focus: Option<ChromeHit>,
    menu_a11y: Option<PopupA11yHost>,
    menu_a11y_actions: HashMap<u64, MenuAction>,
    overflow_a11y_actions: HashMap<u64, crate::a11y::OverflowA11yTarget>,
    omnibox_window: Option<Arc<Window>>,
    omnibox_surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    omnibox_pixmap: Option<Pixmap>,
    omnibox_popup_open: bool,
    omnibox_needs_open: bool,
    omnibox_needs_redraw: bool,
    omnibox_cursor_pos: PhysicalPosition<f64>,
    palette_open: bool,
    palette_query: String,
    palette_items: Vec<CommandItem>,
    palette_cache: command_palette::PaletteCache,
    palette_selected: Option<usize>,
    palette_scroll_offset: usize,
    palette_owner_id: Option<u64>,
    palette_return_focus: Option<ChromeHit>,
    palette_mru_cycle: bool,
    tab_cycle: Option<TabCycleState>,
    palette_window: Option<Arc<Window>>,
    palette_surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    palette_pixmap: Option<Pixmap>,
    palette_needs_open: bool,
    palette_needs_redraw: bool,
    palette_cursor_pos: PhysicalPosition<f64>,
    palette_closed_at: Option<Instant>,
    palette_a11y: Option<PopupA11yHost>,
    palette_a11y_actions: HashMap<u64, crate::a11y::PaletteA11yTarget>,
    quick_panel_kind: Option<QuickPanelKind>,
    quick_panel_open: bool,
    quick_panel_window: Option<Arc<Window>>,
    quick_panel_surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    quick_panel_pixmap: Option<Pixmap>,
    quick_panel_row_pixmap: Option<Pixmap>,
    quick_panel_needs_open: bool,
    quick_panel_needs_redraw: bool,
    quick_panel_cursor_pos: PhysicalPosition<f64>,
    quick_panel_hovered: Option<QuickPanelTarget>,
    quick_panel_pressed: Option<QuickPanelTarget>,
    quick_panel_focused: Option<QuickPanelTarget>,
    quick_panel_scroll_y: f32,
    quick_panel_closed_at: Option<(QuickPanelKind, Instant)>,
    quick_panel_a11y: Option<PopupA11yHost>,
    quick_panel_a11y_fresh_from_open: bool,
    quick_panel_media_first_frame_presented: bool,
    downloads_a11y_actions: HashMap<u64, crate::a11y::DownloadsA11yTarget>,
    settings_a11y_actions: HashMap<u64, QuickPanelTarget>,
    media_a11y_actions: HashMap<u64, crate::a11y::MediaA11yTarget>,
    quick_panel_downloads: QuickDownloadsSnapshot,
    quick_panel_settings: QuickSettingsSnapshot,
    quick_panel_media: MediaPanelSnapshot,
    quick_panel_download_dirty: Arc<std::sync::atomic::AtomicBool>,
    // Strictly UI-thread-local (!Send + !Sync): COM objects must never cross threads.
    download_ui_throttle: std::rc::Rc<std::cell::RefCell<DownloadUiThrottle>>,
    pending_download_cancels: Arc<Mutex<Vec<PendingDownloadCancel>>>,
    #[cfg(windows)]
    native_downloads_available: Option<bool>,
    #[cfg(windows)]
    native_downloads: std::rc::Rc<std::cell::RefCell<NativeDownloadRegistry>>,
    omnibox_suggestions: Vec<OmniboxSuggestion>,
    omnibox_cache: omnibox::OmniboxCache,
    omnibox_selected: Option<usize>,
    hovered_omnibox_row: Option<usize>,
    hovered_bookmark_url: Option<String>,
    focused_bookmark_url: Option<String>,
    active_autofill_banner: Option<crate::autofill_banner::AutofillBannerMode>,
    hovered_autofill_btn: Option<crate::autofill_banner::AutofillBannerHit>,
    focused_autofill_btn: Option<crate::autofill_banner::AutofillBannerHit>,
    last_banner_check_key: Option<(u32, String, usize, u8)>,
    dismissed_unlock_banners: HashSet<(u32, String)>,
    hovered_link_url: Option<String>,
    window_width: f32,
    scale_factor: f64,
    url_input: crate::url_input::UrlInputState,
    focus_target: FocusTarget,
    find_bar: FindBarState,
    find_bar_focused_hit: Option<FindBarHit>,
    find_bar_return_focus: Option<ChromeHit>,
    shortcut_limiter: Arc<Mutex<ShortcutRateLimiter>>,
    pending_shortcuts: Arc<Mutex<Vec<String>>>,
    pending_vault_actions: Arc<Mutex<Vec<(u32, String, serde_json::Value)>>>,
    pending_bookmark_actions: Arc<Mutex<Vec<(u32, String, serde_json::Value)>>>,
    pending_copy_texts: Arc<Mutex<Vec<(u32, String, String)>>>,
    pending_webview_focus: Arc<Mutex<Option<u32>>>,
    pending_find_results: Arc<Mutex<Option<(u32, usize, usize)>>>,
    pending_https_upgrades: Arc<Mutex<Vec<(u32, String)>>>,
    pending_cookie_sweeps: Arc<Mutex<HashSet<u32>>>,
    pending_start_searches: Arc<Mutex<Vec<(u32, String)>>>,
    pending_pick_download_dir: Arc<Mutex<bool>>,
    pending_html_fullscreen: Arc<Mutex<Option<(u32, bool)>>>,
    pending_favicon_requests: Arc<Mutex<Vec<(u32, String, String)>>>,
    pending_favicon_results: Arc<Mutex<Vec<FaviconFetchResult>>>,
    pending_favicon_hosts: HashSet<String>,
    favicon_cache: FaviconCache,
    favicon_fetcher: FaviconFetcher,
    ext_icon_cache: HashMap<PathBuf, Option<Arc<Pixmap>>>,
    pending_media_audio: Arc<Mutex<Vec<(u32, bool, bool)>>>,
    pending_audio_resync: Arc<Mutex<HashSet<u32>>>,
    media_registry: MediaRegistry,
    media_position_coordinator: MediaPositionCoordinator,
    media_legacy_controls: bool,
    media_position_updates_enabled: bool,
    pending_media_events: Arc<Mutex<PendingMediaQueue>>,
    pending_media_positions: Arc<Mutex<PendingMediaPositionQueue>>,
    active_media_pos_filter: Arc<Mutex<Option<(u32, u64)>>>,
    pending_media_resets: Arc<Mutex<HashSet<u32>>>,
    pending_media_results: Arc<Mutex<Vec<MediaActionResult>>>,
    last_applied_dark_mode: Option<bool>,
    tab_groups: TabGroupRegistry,
    split_view: SplitViewState,
    split_dragging: bool,
    sidebar_scroll_y: f32,
    sidebar_scroll_follow_active: bool,
    sidebar_anim: EaseAnim,
    needs_full_blit: bool,
    hovered_vertical_tab: Option<usize>,
    hovered_vertical_close: Option<usize>,
    hovered_mute_tab: Option<usize>,
    last_window_title: String,
    profile_error_shown: bool,
    last_titlebar_click: Option<(Instant, f32, f32)>,
    anim_last_frame: Option<Instant>,
    loading_phase: f32,
    close_hover_alpha: f32,
    is_maximized: bool,
    fullscreen: FullscreenState,
    fullscreen_restore_focus: Option<(FocusTarget, Option<ChromeHit>)>,
    tab_drag: Option<TabDragState>,
    tab_scroll_first: usize,
    tab_scroll_follow_active: bool,
    last_tab_drag_scroll: Option<Instant>,
    a11y_adapter: Option<accesskit_winit::Adapter>,
    a11y_proxy: winit::event_loop::EventLoopProxy<AppEvent>,
    a11y_next_generation: u64,
    menu_focused: bool,
    a11y_snapshot: Arc<Mutex<crate::a11y::ChromeA11yState>>,
    a11y_extras: Arc<Mutex<crate::a11y::ChromeA11yExtras>>,
    main_a11y_actions: crate::a11y::MainA11yActionMap,
}

struct OxiA11yActivationHandler {
    last_snapshot: Arc<Mutex<crate::a11y::ChromeA11yState>>,
    last_extras: Arc<Mutex<crate::a11y::ChromeA11yExtras>>,
}

impl accesskit::ActivationHandler for OxiA11yActivationHandler {
    fn request_initial_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        let state = self.last_snapshot.lock().ok()?.clone();
        let extras = self.last_extras.lock().ok()?.clone();
        Some(crate::a11y::build_chrome_a11y_tree_with_extras(&state, &extras))
    }
}

struct OxiA11yActionHandler(winit::event_loop::EventLoopProxy<AppEvent>);

impl accesskit::ActionHandler for OxiA11yActionHandler {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        let _ = self.0.send_event(AppEvent::A11y(request));
    }
}

struct OxiA11yDeactivationHandler;

impl accesskit::DeactivationHandler for OxiA11yDeactivationHandler {
    fn deactivate_accessibility(&mut self) {}
}

struct PopupA11yActivationHandler {
    last_tree: Arc<Mutex<Option<accesskit::TreeUpdate>>>,
}

impl accesskit::ActivationHandler for PopupA11yActivationHandler {
    fn request_initial_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        self.last_tree.lock().ok()?.clone()
    }
}

struct PopupA11yActionHandler {
    surface: crate::a11y::A11ySurfaceKind,
    generation: u64,
    proxy: winit::event_loop::EventLoopProxy<AppEvent>,
}

impl accesskit::ActionHandler for PopupA11yActionHandler {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        let _ = self.proxy.send_event(AppEvent::PopupA11y {
            surface: self.surface,
            generation: self.generation,
            request,
        });
    }
}

struct PopupA11yHost {
    surface: crate::a11y::A11ySurfaceKind,
    generation: u64,
    adapter: accesskit_winit::Adapter,
    last_tree: Arc<Mutex<Option<accesskit::TreeUpdate>>>,
}

impl PopupA11yHost {
    fn create(
        event_loop: &ActiveEventLoop,
        window: &Window,
        surface: crate::a11y::A11ySurfaceKind,
        generation: u64,
        initial_tree: accesskit::TreeUpdate,
        proxy: winit::event_loop::EventLoopProxy<AppEvent>,
    ) -> Option<Self> {
        if !surface.allows_own_adapter() || !surface.is_focusable_popup() {
            return None;
        }
        let last_tree = Arc::new(Mutex::new(Some(initial_tree)));
        let adapter = accesskit_winit::Adapter::with_direct_handlers(
            event_loop,
            window,
            PopupA11yActivationHandler {
                last_tree: Arc::clone(&last_tree),
            },
            PopupA11yActionHandler {
                surface,
                generation,
                proxy,
            },
            OxiA11yDeactivationHandler,
        );
        Some(Self {
            surface,
            generation,
            adapter,
            last_tree,
        })
    }

    fn publish(
        &mut self,
        expected_surface: crate::a11y::A11ySurfaceKind,
        tree: accesskit::TreeUpdate,
    ) {
        if self.surface != expected_surface {
            return;
        }
        let should_send = {
            let mut guard = self.last_tree.lock().unwrap_or_else(|p| p.into_inner());
            if crate::a11y::should_publish_tree_update(guard.as_ref(), &tree) {
                *guard = Some(tree.clone());
                true
            } else {
                false
            }
        };
        if should_send {
            self.adapter.update_if_active(|| tree);
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct FullscreenState {
    user_fullscreen: bool,
    html_tab_id: Option<u32>,
    restore_maximized: bool,
}

impl FullscreenState {
    fn is_active(&self) -> bool {
        self.user_fullscreen || self.html_tab_id.is_some()
    }

    fn enter_user(&mut self, currently_maximized: bool) {
        if !self.is_active() {
            self.restore_maximized = currently_maximized;
        }
        self.user_fullscreen = true;
    }

    /// Kullanıcı veya OS tam ekrandan çıktığında önceki HTML5 sekme kimliğini ve
    /// geri yüklenecek maximized bilgisini döndürüp tüm bayrakları temizler.
    fn exit_all(&mut self) -> (Option<u32>, bool) {
        let html_tab = self.html_tab_id.take();
        let restore_max = self.restore_maximized;
        self.user_fullscreen = false;
        self.restore_maximized = false;
        (html_tab, restore_max)
    }

    /// Aktif sekmeden gelen HTML5 fullscreen durumunu uygular.
    /// `(durum_degisti, yeni_aktiflik, maximize_geri_yukle)` döndürür.
    fn set_html(&mut self, tab_id: u32, active: bool, currently_maximized: bool) -> (bool, bool, bool) {
        let was_active = self.is_active();
        if active {
            if !was_active {
                self.restore_maximized = currently_maximized;
            }
            self.html_tab_id = Some(tab_id);
            (was_active != self.is_active(), true, false)
        } else {
            if self.html_tab_id == Some(tab_id) {
                self.html_tab_id = None;
            }
            let now_active = self.is_active();
            if was_active && !now_active {
                let restore_max = self.restore_maximized;
                self.restore_maximized = false;
                (true, false, restore_max)
            } else {
                (false, now_active, false)
            }
        }
    }

    /// Aktif sekme değiştiğinde veya kapandığında yalnızca HTML5 kaynaklı tam ekrandan çıkar.
    /// `(pencere_degisti, eski_html_sekme_id, maximize_geri_yukle)` döndürür.
    fn clear_html_if_other_tab(&mut self, active_tab_id: Option<u32>) -> (bool, Option<u32>, bool) {
        let Some(fs_tab) = self.html_tab_id else {
            return (false, None, false);
        };
        if active_tab_id == Some(fs_tab) {
            return (false, None, false);
        }
        self.html_tab_id = None;
        if self.user_fullscreen {
            (false, Some(fs_tab), false)
        } else {
            let restore_max = self.restore_maximized;
            self.restore_maximized = false;
            (true, Some(fs_tab), restore_max)
        }
    }

    fn sync_os_fullscreen(&mut self, os_active: bool) -> (bool, Option<u32>) {
        if !os_active && self.is_active() {
            let html_tab = self.html_tab_id.take();
            self.user_fullscreen = false;
            self.restore_maximized = false;
            return (true, html_tab);
        }
        (false, None)
    }
}

pub fn is_authorized_html_fullscreen_source(source_url: &str) -> bool {
    let lower = source_url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// İki URL'nin de `http`/`https` şemasında olduğunu ve aynı ASCII origin'e (`scheme://host:port`)
/// ait olduğunu doğrular; cross-origin iframe, `file://`, `data:`, `about:`, alt-alan adı spoof
/// girişimlerini reddeder.
pub fn same_http_origin(source_url: &str, tab_url: &str) -> bool {
    let (Ok(src), Ok(tab)) = (
        url::Url::parse(source_url.trim()),
        url::Url::parse(tab_url.trim()),
    ) else {
        return false;
    };
    let src_scheme = src.scheme();
    let tab_scheme = tab.scheme();
    if !matches!(src_scheme, "http" | "https") || !matches!(tab_scheme, "http" | "https") {
        return false;
    }
    src.origin().ascii_serialization() == tab.origin().ascii_serialization()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TabCycleState {
    owner_id: u64,
    candidates: Vec<u32>,
    selected: usize,
}

impl TabCycleState {
    fn start(owner_id: u64, mru_ids: Vec<u32>, forward: bool) -> Option<Self> {
        if mru_ids.len() < 2 {
            return None;
        }
        let selected = if forward { 1 } else { mru_ids.len() - 1 };
        Some(Self {
            owner_id,
            candidates: mru_ids,
            selected,
        })
    }

    fn prune(&mut self, live_ids: &[u32]) -> bool {
        let prev_selected_id = self.candidates.get(self.selected).copied();
        let prev_len = self.candidates.len();
        let use_set = live_ids.len() > 16;
        let live_set: Option<HashSet<u32>> =
            use_set.then(|| live_ids.iter().copied().collect());
        self.candidates.retain(|id| match &live_set {
            Some(set) => set.contains(id),
            None => live_ids.contains(id),
        });
        if self.candidates.is_empty() {
            self.selected = 0;
            return prev_len != 0;
        }
        if let Some(sel_id) = prev_selected_id {
            if let Some(pos) = self.candidates.iter().position(|&id| id == sel_id) {
                self.selected = pos;
            } else {
                self.selected = self.selected.min(self.candidates.len() - 1);
            }
        } else {
            self.selected = self.selected.min(self.candidates.len() - 1);
        }
        self.candidates.len() != prev_len
    }

    fn step(&mut self, live_ids: &[u32], forward: bool) -> Option<u32> {
        self.prune(live_ids);
        if self.candidates.is_empty() {
            return None;
        }
        let len = self.candidates.len();
        self.selected = if forward {
            (self.selected + 1) % len
        } else if self.selected == 0 {
            len - 1
        } else {
            self.selected - 1
        };
        self.candidates.get(self.selected).copied()
    }

    fn selected_id(&self) -> Option<u32> {
        self.candidates.get(self.selected).copied()
    }

    fn resolve_commit(&self, browser: &Browser) -> Option<u32> {
        if self.owner_id != browser.window_owner_id() {
            return None;
        }
        self.selected_id().filter(|&id| browser.tab(id).is_some())
    }
}

#[derive(Debug, Deserialize)]
struct BrowserIpcMessage {
    kind: String,
    url: Option<String>,
    username: Option<String>,
    password: Option<String>,
    action: Option<String>,
    payload: Option<serde_json::Value>,
    text: Option<String>,
    op_id: Option<u64>,
    active: Option<usize>,
    total: Option<usize>,
    blocked_requests: Option<u64>,
    blocked_cookies: Option<u64>,
    fullscreen: Option<bool>,
    audible: Option<bool>,
    doc_id: Option<String>,
    media_id: Option<String>,
    sub_id: Option<u64>,
    seq: Option<u64>,
    event: Option<String>,
    media_kind: Option<String>,
    playing: Option<bool>,
    muted: Option<bool>,
    pip: Option<bool>,
    pip_supported: Option<bool>,
    title: Option<String>,
    artist: Option<String>,
    duration_ms: Option<serde_json::Value>,
    position_ms: Option<serde_json::Value>,
    is_live: Option<bool>,
    volume_pct: Option<serde_json::Value>,
    playback_rate_bps: Option<serde_json::Value>,
    seekable: Option<serde_json::Value>,
    ok: Option<bool>,
    reason: Option<String>,
}

#[derive(Clone)]
struct ToolbarExtensionInfo {
    name: String,
    path: PathBuf,
}

#[derive(Clone)]
struct ChromeSnapshot {
    title: String,
    url: String,
    url_bar_text: String,
    url_bar_focused: bool,
    url_selection: Option<(usize, usize)>,
    url_cursor_char: usize,
    can_back: bool,
    can_forward: bool,
    loading: bool,
    zoom_percent: u16,
    bookmarked: bool,
    tabs: Vec<TabInfo>,
    active_tab_index: usize,
    incognito: bool,
    user_display_name: String,
    user_avatar_color: u32,
    user_signed_in: bool,
    vault_state: crate::vault_locker::VaultLockState,
    bookmarks_bar_open: bool,
    toolbar_extensions: Vec<ToolbarExtensionInfo>,
    is_maximized: bool,
    theme_mode: crate::theme::ThemeMode,
    vertical_tabs: bool,
    split_view_active: bool,
    active_download_count: usize,
    has_downloads: bool,
    has_media: bool,
    media_playing_count: usize,
    media_pip_active: bool,
    toolbar_pins: ToolbarPins,
    find_bar_open: bool,
    palette_open: bool,
    quick_panel_kind: Option<QuickPanelKind>,
    menu_open: bool,
    pressed_toolbar_btn: Option<ChromeHit>,
    focused_toolbar_btn: Option<ChromeHit>,
}

#[derive(Clone)]
struct TabInfo {
    id: u32,
    title: String,
    host: String,
    loading: bool,
    incognito: bool,
    pinned: bool,
    audible: bool,
    muted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ChromeLayerLayout {
    bookmarks_bar_y: f32,
    menu_y: f32,
    omnibox_y: f32,
    find_bar_y: f32,
    banner_y: f32,
    top_chrome_height: f32,
}

impl ChromeLayerLayout {
    fn compute(
        bookmarks_bar_open: bool,
        menu_open: bool,
        omnibox_count: usize,
        find_bar_open: bool,
        banner_open: bool,
    ) -> Self {
        let bookmarks_bar_y = CHROME_HEIGHT;
        let bookmarks_h = if bookmarks_bar_open {
            BOOKMARKS_BAR_HEIGHT
        } else {
            0.0
        };
        let menu_y = bookmarks_bar_y + bookmarks_h;
        // Açılır menü ve Omnibox önerileri bağımsız floating popup pencerelerinde çizildiği için web alanını kaydırmaz.
        let _ = (menu_open, omnibox_count);
        let menu_h = 0.0;
        let omnibox_y = menu_y + menu_h;
        let find_bar_y = omnibox_y;
        let find_h = if find_bar_open { FIND_BAR_HEIGHT } else { 0.0 };
        let banner_y = find_bar_y + find_h;
        let banner_h = if banner_open {
            crate::autofill_banner::AUTOFILL_BANNER_HEIGHT
        } else {
            0.0
        };
        Self {
            bookmarks_bar_y,
            menu_y,
            omnibox_y,
            find_bar_y,
            banner_y,
            top_chrome_height: banner_y + banner_h,
        }
    }
}

impl ApplicationHandler<AppEvent> for BrowserApp {
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        let request = match event {
            AppEvent::A11y(request) => request,
            AppEvent::PopupA11y {
                surface,
                generation,
                request,
            } => {
                self.handle_popup_a11y_action(event_loop, surface, generation, request);
                return;
            }
            AppEvent::InstanceMailbox => {
                self.instance_wake_pending = true;
                return;
            }
            AppEvent::FaviconReady => {
                // about_to_wait drains queued results under the shutting_down guard.
                return;
            }
            AppEvent::DownloadsChanged | AppEvent::DownloadsLiveUpdated => {
                return;
            }
            AppEvent::WebViewBrowserProcessExited {
                tab_id,
                instance_id,
                env_generation,
                browser_process_id,
            } => {
                self.handle_webview_browser_process_exited(
                    tab_id,
                    instance_id,
                    env_generation,
                    browser_process_id,
                );
                return;
            }
        };
        use crate::a11y::*;
        use accesskit::{Action, ActionData};
        if request.target_tree != accesskit::TreeId::ROOT || self.fullscreen.is_active() { return; }
        let id = request.target_node.0;
        if let Some(hit) = Self::a11y_node_to_chrome_hit(id) {
            let actionable = self
                .a11y_snapshot
                .lock()
                .ok()
                .is_some_and(|state| Self::is_actionable_a11y_toolbar_control(&state, id));
            if !actionable {
                return;
            }
            match request.action {
                Action::Click => {
                    self.set_focused_toolbar_btn(None);
                    self.activate_toolbar_control(event_loop, hit);
                    return;
                }
                Action::Focus => {
                    self.set_focused_toolbar_btn(Some(hit));
                    self.push_main_a11y_focus_sync();
                    if let Some(w) = &self.window {
                        crate::win_focus::focus_parent_window(w);
                    }
                    self.request_redraw();
                    return;
                }
                _ => return,
            }
        }
        if matches!(id, BTN_TAB_SCROLL_LEFT_ID | BTN_TAB_SCROLL_RIGHT_ID) {
            let actionable = self
                .a11y_snapshot
                .lock()
                .ok()
                .is_some_and(|state| Self::is_actionable_a11y_tab_scroll(&state, id));
            if !actionable {
                return;
            }
        }
        // Bul çubuğu, yer imleri çubuğu, odak almayan Omnibox katmanı ve Autofill şeridi eylemleri
        match (id, request.action) {
            (FIND_INPUT_ID, Action::Focus) if self.find_bar.open && self.main_a11y_actions.find_bar_open => {
                self.focus_find_bar_hit(FindBarHit::Input);
                return;
            }
            (FIND_INPUT_ID, Action::SetValue) if self.find_bar.open && self.main_a11y_actions.find_bar_open => {
                let Some(ActionData::Value(value)) = request.data else { return; };
                let s = value.into_string();
                if !is_valid_a11y_text_input(&s) {
                    return;
                }
                self.focus_find_bar_hit(FindBarHit::Input);
                self.find_bar.input.set_text(s.clone(), false);
                if s.trim().is_empty() {
                    self.find_bar.clear_counts();
                }
                self.lock_browser().set_find_query(s.clone());
                self.find_in_active_page(&s, false);
                return;
            }
            (FIND_PREV_ID, Action::Click) if self.find_bar.open && self.main_a11y_actions.find_bar_open => {
                if !self.find_bar.query().trim().is_empty() && self.find_bar.total_matches != Some(0) {
                    self.find_prev();
                }
                return;
            }
            (FIND_PREV_ID, Action::Focus) if self.find_bar.open && self.main_a11y_actions.find_bar_open => {
                if !self.find_bar.query().trim().is_empty() && self.find_bar.total_matches != Some(0) {
                    self.focus_find_bar_hit(FindBarHit::Prev);
                }
                return;
            }
            (FIND_NEXT_ID, Action::Click) if self.find_bar.open && self.main_a11y_actions.find_bar_open => {
                if !self.find_bar.query().trim().is_empty() && self.find_bar.total_matches != Some(0) {
                    self.find_next();
                }
                return;
            }
            (FIND_NEXT_ID, Action::Focus) if self.find_bar.open && self.main_a11y_actions.find_bar_open => {
                if !self.find_bar.query().trim().is_empty() && self.find_bar.total_matches != Some(0) {
                    self.focus_find_bar_hit(FindBarHit::Next);
                }
                return;
            }
            (FIND_CLOSE_ID, Action::Click) if self.find_bar.open && self.main_a11y_actions.find_bar_open => {
                self.close_find_bar();
                return;
            }
            (FIND_CLOSE_ID, Action::Focus) if self.find_bar.open && self.main_a11y_actions.find_bar_open => {
                self.focus_find_bar_hit(FindBarHit::Close);
                return;
            }
            (AUTOFILL_PRIMARY_ID, Action::Focus)
                if self.active_autofill_banner.is_some() && self.main_a11y_actions.autofill_open =>
            {
                self.focus_autofill_btn(crate::autofill_banner::AutofillBannerHit::PrimaryAction);
                return;
            }
            (AUTOFILL_DISMISS_ID, Action::Focus)
                if self.active_autofill_banner.is_some() && self.main_a11y_actions.autofill_open =>
            {
                self.focus_autofill_btn(crate::autofill_banner::AutofillBannerHit::Dismiss);
                return;
            }
            (AUTOFILL_PRIMARY_ID, Action::Click)
                if self.active_autofill_banner.is_some() && self.main_a11y_actions.autofill_open =>
            {
                match self.active_autofill_banner {
                    Some(crate::autofill_banner::AutofillBannerMode::PromptCredentials { .. }) => {
                        self.approve_autofill_banner();
                    }
                    Some(crate::autofill_banner::AutofillBannerMode::PromptUnlockVault { .. }) => {
                        self.unlock_autofill_vault();
                    }
                    None => {}
                }
                return;
            }
            (AUTOFILL_DISMISS_ID, Action::Click)
                if self.active_autofill_banner.is_some() && self.main_a11y_actions.autofill_open =>
            {
                self.deny_autofill_banner();
                return;
            }
            (_, Action::Click | Action::Focus) => {
                if let Some(bm_action) = self.main_a11y_actions.bookmark_chips.get(&id).cloned() {
                    let bar_open = self.lock_browser().profile.data.settings.show_bookmarks_bar;
                    if !bar_open {
                        return;
                    }
                    match (bm_action, request.action) {
                        (MainBookmarkAction::Overflow, Action::Focus) => {
                            self.focus_bookmark_chip(
                                chrome_menu::BOOKMARKS_OVERFLOW_SENTINEL.to_string(),
                            );
                        }
                        (MainBookmarkAction::Overflow, Action::Click) => {
                            self.open_bookmarks_overflow_from_cache();
                        }
                        (MainBookmarkAction::Url(url), Action::Focus) => {
                            self.focus_bookmark_chip(url);
                        }
                        (MainBookmarkAction::Url(url), Action::Click) => {
                            if chrome_menu::is_safe_bookmark_url(&url) {
                                self.clear_all_chrome_focus(true);
                                self.navigate_active(&url);
                                self.request_redraw();
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                if let Some(omni_action) = self.main_a11y_actions.omnibox_items.get(&id).cloned() {
                    if !self.omnibox_popup_open || self.focus_target != FocusTarget::UrlBar {
                        return;
                    }
                    let Some(idx) = self
                        .omnibox_suggestions
                        .iter()
                        .position(|s| s.kind == omni_action.kind && s.url == omni_action.url)
                    else {
                        return;
                    };
                    if request.action == Action::Focus {
                        self.omnibox_selected = Some(idx);
                        self.omnibox_needs_redraw = true;
                        self.request_redraw();
                    } else {
                        let url = self.omnibox_suggestions[idx].url.clone();
                        self.focus_target = FocusTarget::WebPage;
                        self.url_input.anchor = None;
                        self.close_omnibox();
                        self.navigate_active(&url);
                        self.focus_active_webview();
                        self.request_redraw();
                    }
                    return;
                }
            }
            _ => {}
        }
        self.set_focused_toolbar_btn(None);
        match (id, request.action) {
            (BTN_NEW_TAB_ID, Action::Click) => {
                let url = self.lock_browser().new_tab_target_url();
                self.create_tab(&url);
            }
            (BTN_TAB_SCROLL_LEFT_ID, Action::Click) => self.scroll_horizontal_tabs(-1),
            (BTN_TAB_SCROLL_RIGHT_ID, Action::Click) => self.scroll_horizontal_tabs(1),
            (URL_BAR_ID, Action::Focus) => self.focus_url_bar_and_select_all(),
            (URL_BAR_ID, Action::SetValue) => {
                let Some(ActionData::Value(value)) = request.data else { return; };
                let s = value.into_string();
                if !is_valid_a11y_text_input(&s) { return; }
                self.focus_url_bar_and_select_all();
                self.url_input.set_text(s, false);
                let mut b = self.lock_browser();
                b.url_bar_text = self.url_input.text.clone();
                b.url_bar_select_all = false;
            }
            (_, Action::Click | Action::Focus) if id >= TAB_ID_BASE => {
                let found = self.a11y_snapshot.lock().ok().and_then(|state| state.snapshot.tabs.iter().find(|t| {
                    let base = if t.is_group { GROUP_ID_BASE } else { TAB_ID_BASE };
                    base + u64::from(t.id) == id
                }).map(|t| (t.id, t.is_group)));
                match found {
                    Some((gid, true)) if request.action == Action::Click => self.toggle_group(gid),
                    Some((tid, false)) => self.switch_to_tab_by_id(tid),
                    _ => return,
                }
            }
            _ => return,
        }
        self.request_redraw();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shutting_down || self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("OxiBrowser")
            .with_window_icon(winit::window::Icon::from_rgba(icons::create_app_icon_rgba(64), 64, 64).ok())
            .with_inner_size(LogicalSize::new(1200.0, 800.0))
            .with_position(winit::dpi::LogicalPosition::new(100.0, 50.0))
            .with_visible(false)
            .with_resizable(true)
            .with_decorations(false);

        let window = event_loop
            .create_window(window_attrs)
            .expect("Pencere oluşturulamadı");
        window.set_ime_allowed(true);
        let initial_palette = self.active_palette();
        crate::win_focus::apply_win11_frameless_style_themed(&window, initial_palette.is_dark);
        self.last_applied_dark_mode = Some(initial_palette.is_dark);
        crate::win_focus::install_win11_nchittest_subclass(&window);

        let a11y_adapter = accesskit_winit::Adapter::with_direct_handlers(
            event_loop,
            &window,
            OxiA11yActivationHandler {
                last_snapshot: Arc::clone(&self.a11y_snapshot),
                last_extras: Arc::clone(&self.a11y_extras),
            },
            OxiA11yActionHandler(self.a11y_proxy.clone()),
            OxiA11yDeactivationHandler,
        );
        self.a11y_adapter = Some(a11y_adapter);
        window.set_visible(true);

        let initial_sidebar_w = if self.lock_browser().profile.data.settings.vertical_tabs {
            VERTICAL_SIDEBAR_WIDTH
        } else {
            0.0
        };
        self.sidebar_anim = EaseAnim::new(initial_sidebar_w, initial_sidebar_w, 0.0);

        let window = Arc::new(window);

        let context = softbuffer::Context::new(window.clone()).ok();
        self.context = context;

        if let Some(ref context) = self.context {
            let surface = Surface::new(context, window.clone()).ok();
            self.surface = surface;
        }

        self.window = Some(window.clone());
        let window_ready_ms = {
            let mut browser = self.lock_browser();
            let was_none = browser.startup_metrics.window_ready_ms.is_none();
            browser.startup_metrics.record_window_ready();
            if was_none {
                browser.startup_metrics.window_ready_ms
            } else {
                None
            }
        };
        if let Some(ms) = window_ready_ms {
            log::debug!(target: "oxibrowser_bench", "window-ready elapsed_ms={ms}");
        }
        self.start_instance_mailbox_watcher();

        let size = window.inner_size();
        self.scale_factor = window.scale_factor();
        self.pixmap = Pixmap::new(size.width.max(1), size.height.max(1));
        if let Some(ref mut p) = self.pixmap {
            p.fill(tiny_skia::Color::WHITE);
        }
        self.needs_redraw = true;
        self.needs_full_blit = true;
        self.sync_nchittest_geometry();
        self.sync_webviews();
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        #[cfg(windows)]
        if let Some((_, popup)) = &self.extension_ui.popup {
            if popup.id() == window_id {
                if matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
                    self.extension_ui.popup = None;
                }
                return;
            }
        }
        if self.menu_window.as_ref().map(|w| w.id()) == Some(window_id) {
            if let (Some(ref mut host), Some(ref popup)) = (&mut self.menu_a11y, &self.menu_window) {
                host.adapter.process_event(popup, &event);
            }
            self.handle_menu_window_event(event_loop, event);
            return;
        }
        if self.omnibox_window.as_ref().map(|w| w.id()) == Some(window_id) {
            // WS_EX_NOACTIVATE odak almayan yüzey: kendi AccessKit adaptörü yok, ana ağaçta temsil edilir.
            self.handle_omnibox_window_event(event);
            return;
        }
        if self.palette_window.as_ref().map(|w| w.id()) == Some(window_id) {
            if let (Some(ref mut host), Some(ref popup)) =
                (&mut self.palette_a11y, &self.palette_window)
            {
                host.adapter.process_event(popup, &event);
            }
            self.handle_palette_window_event(event);
            return;
        }
        if self.quick_panel_window.as_ref().map(|w| w.id()) == Some(window_id) {
            if let (Some(ref mut host), Some(ref popup)) =
                (&mut self.quick_panel_a11y, &self.quick_panel_window)
            {
                host.adapter.process_event(popup, &event);
            }
            self.handle_quick_panel_window_event(event);
            return;
        }
        if let (Some(ref mut adapter), Some(ref window)) = (&mut self.a11y_adapter, &self.window) {
            adapter.process_event(window, &event);
        }
        match event {
            WindowEvent::CloseRequested => {
                self.close_menu_popup(false);
                self.close_omnibox_popup();
                self.close_palette_popup(false);
                self.close_quick_panel_popup(false);
                self.request_exit(event_loop);
            }
            WindowEvent::Focused(false) => {
                self.mouse_down = false;
                self.tab_drag = None;
                self.clear_chrome_hover();
            }
            WindowEvent::CursorLeft { .. } => self.clear_chrome_hover(),
            WindowEvent::Moved(_) => {
                if self.menu_open {
                    self.close_menu_popup(false);
                }
                if self.omnibox_popup_open {
                    self.close_omnibox_popup();
                }
                if self.palette_open {
                    self.close_palette_popup(false);
                }
                if self.quick_panel_open {
                    self.close_quick_panel_popup(false);
                }
            }
            WindowEvent::Resized(size) => {
                self.set_focused_toolbar_btn(None);
                self.tab_scroll_follow_active = true;
                self.sidebar_scroll_follow_active = true;
                self.handle_resized_event(size);
            }
            WindowEvent::RedrawRequested => {
                self.render();
            }
            WindowEvent::CursorMoved { .. } | WindowEvent::CursorEntered { .. } => {
                // winit may suppress CursorMoved when re-entering at the previous pixel.
                let position = match event {
                    WindowEvent::CursorMoved { position, .. } => position,
                    #[cfg(windows)]
                    WindowEvent::CursorEntered { .. } => {
                        let Some(origin) = self.window.as_ref().and_then(|w| w.inner_position().ok()) else {
                            return;
                        };
                        let mut pt = windows::Win32::Foundation::POINT::default();
                        if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) }.is_err() {
                            return;
                        }
                        PhysicalPosition::new(f64::from(pt.x - origin.x), f64::from(pt.y - origin.y))
                    }
                    _ => return,
                };
                let prev_hovered_tab = self.hovered_tab_index;
                let prev_hovered_close = self.hovered_close_tab;
                let prev_hovered_new = self.hovered_new_tab;
                let prev_hovered_btn = self.hovered_toolbar_btn;
                let prev_hovered_omnibox = self.hovered_omnibox_row;
                let prev_hovered_bookmark = self.hovered_bookmark_url.clone();
                let prev_hovered_autofill = self.hovered_autofill_btn;
                let prev_hovered_vtab = self.hovered_vertical_tab;
                let prev_hovered_vclose = self.hovered_vertical_close;
                let prev_hovered_mute = self.hovered_mute_tab;
                self.cursor_pos = position;
                let (logical_width, logical_height) = self
                    .window
                    .as_ref()
                    .map(|w| {
                        let s = w.inner_size();
                        (
                            s.width as f32 / self.scale_factor as f32,
                            s.height as f32 / self.scale_factor as f32,
                        )
                    })
                    .unwrap_or((1024.0, 768.0));
                self.window_width = logical_width;

                // Convert physical cursor position to logical coordinates
                let logical_mx = self.cursor_pos.x as f32 / self.scale_factor as f32;
                let logical_my = self.cursor_pos.y as f32 / self.scale_factor as f32;

                // Split view divider drag
                if self.split_dragging && self.mouse_down {
                    let sidebar_w = self.current_sidebar_width();
                    let usable_w = (logical_width - sidebar_w - 4.0).max(1.0);
                    let prev_ratio = self.split_view.ratio;
                    let new_ratio = (logical_mx - sidebar_w) / usable_w;
                    self.split_view.set_ratio(new_ratio);
                    if (self.split_view.ratio - prev_ratio).abs() > f32::EPSILON {
                        self.update_webview_bounds();
                        self.request_redraw();
                    }
                    return;
                }

                // Update tab hover & snapshot bookmarks
                let (tab_count, active_idx, bookmarks_bar_open, vertical_tabs, tab_ids, active_tab_id, tab_audio_flags, tab_pinned_flags, ext_count, toolbar_pins, can_back, can_forward) = {
                    let browser = self.lock_browser();
                    let active_tab = browser.active_tab();
                    (
                        browser.tabs.len(),
                        browser.active_tab,
                        browser.profile.data.settings.show_bookmarks_bar,
                        browser.profile.data.settings.vertical_tabs,
                        browser.tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
                        browser.active_tab_id(),
                        browser.tabs.iter().map(|t| t.audible || t.muted).collect::<Vec<_>>(),
                        browser.tabs.iter().map(|t| t.pinned).collect::<Vec<_>>(),
                        browser.profile.data.extensions.iter().filter(|e| e.enabled).take(MAX_TOOLBAR_EXTENSIONS).count(),
                        browser.profile.data.settings.toolbar_pins,
                        active_tab.is_some_and(|t| t.history_pos > 0),
                        active_tab.is_some_and(|t| t.history_pos + 1 < t.history.len()),
                    )
                };
                let has_media = self.media_registry.has_toolbar_media();
                let layout = ChromeLayerLayout::compute(
                    bookmarks_bar_open,
                    self.menu_open,
                    self.omnibox_suggestions.len(),
                    self.find_bar.open,
                    self.active_autofill_banner.is_some(),
                );
                let sidebar_w = self.current_sidebar_width();
                let mut tab_layout = horizontal_tab_layout(
                    tab_count,
                    active_idx,
                    logical_width,
                    self.tab_scroll_first,
                    self.tab_scroll_follow_active,
                );
                // Sekme sürükle-bırak ile canlı yeniden sıralama (yatay sekme şeridinde)
                if !vertical_tabs {
                    if let Some(mut drag) = self.tab_drag {
                        if self.mouse_down {
                            drag.update(logical_mx);
                            if tab_layout.overflow && drag.dragging {
                                let cooldown_ok = self
                                    .last_tab_drag_scroll
                                    .map(|t| t.elapsed() >= std::time::Duration::from_millis(180))
                                    .unwrap_or(true);
                                if cooldown_ok && logical_mx < tab_layout.viewport_left && tab_layout.can_scroll_left() {
                                    self.tab_scroll_first = tab_layout.scrolled_first(-1);
                                    self.tab_scroll_follow_active = false;
                                    self.last_tab_drag_scroll = Some(Instant::now());
                                    tab_layout = horizontal_tab_layout(
                                        tab_count,
                                        active_idx,
                                        logical_width,
                                        self.tab_scroll_first,
                                        false,
                                    );
                                } else if cooldown_ok && logical_mx > tab_layout.viewport_right && tab_layout.can_scroll_right() {
                                    self.tab_scroll_first = tab_layout.scrolled_first(1);
                                    self.tab_scroll_follow_active = false;
                                    self.last_tab_drag_scroll = Some(Instant::now());
                                    tab_layout = horizontal_tab_layout(
                                        tab_count,
                                        active_idx,
                                        logical_width,
                                        self.tab_scroll_first,
                                        false,
                                    );
                                }
                            }
                            let moved = {
                                let mut browser = self.lock_browser();
                                if let Some(cur_idx) =
                                    browser.tabs.iter().position(|t| t.id == drag.tab_id)
                                {
                                    let pinned_flags: Vec<bool> =
                                        browser.tabs.iter().map(|t| t.pinned).collect();
                                    if let Some(target_idx) =
                                        drag.target_index(cur_idx, &tab_layout.slots, &pinned_flags)
                                    {
                                        if browser.move_tab(cur_idx, target_idx) {
                                            if let Some(new_slot) =
                                                tab_layout.slots.iter().find(|s| s.index == target_idx)
                                            {
                                                drag.rebase_to(new_slot.center_x());
                                            }
                                            true
                                        } else {
                                            false
                                        }
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            };
                            self.tab_drag = Some(drag);
                            if drag.dragging || moved {
                                self.request_redraw();
                                return;
                            }
                        } else {
                            self.tab_drag = None;
                            self.last_tab_drag_scroll = None;
                        }
                    }
                }

                self.hovered_tab_index = if vertical_tabs {
                    None
                } else {
                    tab_drag::hit_test_tab_slots(logical_mx, logical_my, &tab_layout.slots)
                };

                // Horizontal tab mute icon hover
                self.hovered_mute_tab = if !vertical_tabs {
                    tab_layout.slots.iter().find_map(|s| {
                        let has_audio = tab_audio_flags.get(s.index).copied().unwrap_or(false);
                        if !has_audio {
                            return None;
                        }
                        let mute_x = s.close_x - 18.0;
                        let mute_y = s.close_y;
                        (logical_mx >= mute_x
                            && logical_mx < mute_x + 16.0
                            && logical_my >= mute_y
                            && logical_my < mute_y + 16.0)
                            .then_some(s.index)
                    })
                } else {
                    None
                };

                // Vertical sidebar hover
                self.hovered_vertical_tab = None;
                self.hovered_vertical_close = None;
                if vertical_tabs && sidebar_w > 40.0 && logical_mx < sidebar_w && logical_my >= layout.top_chrome_height {
                    let list = self.tab_groups.sidebar_with_options(
                        &tab_ids,
                        active_tab_id,
                        sidebar_w,
                        layout.top_chrome_height,
                        logical_height,
                        self.sidebar_scroll_y,
                        self.sidebar_scroll_follow_active,
                    );
                    if let Some(row) = list.hit(logical_mx, logical_my) {
                        self.hovered_vertical_tab = row.index;
                        let is_pinned = row
                            .index
                            .and_then(|i| tab_pinned_flags.get(i).copied())
                            .unwrap_or(false);
                        if row.close_hit_if_closable(logical_mx, logical_my, is_pinned) {
                            self.hovered_vertical_close = row.index;
                        }
                        if row.mute_hit(logical_mx, logical_my) {
                            self.hovered_mute_tab = row.index.filter(|&i| tab_audio_flags[i]);
                        }
                    }
                }

                // Update toolbar & tab-strip control hover
                let mut hit = hit_test_at_with_pins_and_media(
                    logical_mx,
                    logical_my,
                    logical_width,
                    tab_count,
                    active_idx,
                    self.find_bar.open,
                    layout.find_bar_y,
                    ext_count,
                    toolbar_pins,
                    has_media,
                    tab_layout.first_index,
                    false,
                );
                hit = filter_pinned_close_hit(hit, &tab_pinned_flags);
                if vertical_tabs
                    && matches!(
                        hit,
                        Some(
                            ChromeHit::NewTab
                                | ChromeHit::CloseTab(_)
                                | ChromeHit::TabScrollLeft
                                | ChromeHit::TabScrollRight
                        )
                    )
                {
                    hit = None;
                }
                self.hovered_toolbar_btn = hit;
                self.hovered_close_tab = match hit {
                    Some(ChromeHit::CloseTab(idx)) => Some(idx),
                    _ => None,
                };
                self.hovered_new_tab = hit == Some(ChromeHit::NewTab);

                // Bookmarks bar hover (önbellekli görünür çipler; revizyon/genişlik değişmedikçe yeniden hesaplanmaz)
                self.hovered_bookmark_url = if bookmarks_bar_open
                    && logical_my >= layout.bookmarks_bar_y
                    && logical_my < layout.bookmarks_bar_y + BOOKMARKS_BAR_HEIGHT
                {
                    let chips = self.ensure_bookmarks_bar_cache(layout.bookmarks_bar_y, logical_width);
                    match chrome_menu::hit_test_bookmarks_bar_chips(
                        logical_mx,
                        logical_my,
                        layout.bookmarks_bar_y,
                        logical_width,
                        chips,
                    ) {
                        Some(chrome_menu::BookmarksBarHit::Url(url)) => Some(url),
                        Some(chrome_menu::BookmarksBarHit::Overflow { .. }) => {
                            Some(chrome_menu::BOOKMARKS_OVERFLOW_SENTINEL.to_string())
                        }
                        None => None,
                    }
                } else {
                    None
                };
                self.hovered_omnibox_row = None;

                // Update autofill banner button hover
                self.hovered_autofill_btn = if self.active_autofill_banner.is_some() {
                    crate::autofill_banner::hit_test(
                        logical_mx,
                        logical_my,
                        logical_width,
                        layout.banner_y,
                    )
                } else {
                    None
                };

                let over_split_divider = self
                    .split_view
                    .compute_split_bounds(logical_width, logical_height, layout.top_chrome_height, sidebar_w)
                    .map(|(_, _, div_x)| {
                        logical_my >= layout.top_chrome_height
                            && logical_mx >= div_x - 3.0
                            && logical_mx <= div_x + 7.0
                    })
                    .unwrap_or(false);

                // Update native cursor icon
                if let Some(ref window) = self.window {
                    let cursor_icon = if let Some(dir) = hit_test_resize_edge(
                        logical_mx,
                        logical_my,
                        logical_width,
                        logical_height,
                        self.is_maximized,
                    ) {
                        match dir {
                            ResizeDirection::NorthWest => CursorIcon::NwResize,
                            ResizeDirection::North => CursorIcon::NResize,
                            ResizeDirection::NorthEast => CursorIcon::NeResize,
                            ResizeDirection::West => CursorIcon::WResize,
                            ResizeDirection::East => CursorIcon::EResize,
                            ResizeDirection::SouthWest => CursorIcon::SwResize,
                            ResizeDirection::South => CursorIcon::SResize,
                            ResizeDirection::SouthEast => CursorIcon::SeResize,
                        }
                    } else if over_split_divider {
                        CursorIcon::EwResize
                    } else if matches!(hit, Some(ChromeHit::UrlBar | ChromeHit::FindInput)) {
                        CursorIcon::Text
                    } else if matches!(hit, Some(ChromeHit::Back)) && !can_back && !self.web_history().0
                        || matches!(hit, Some(ChromeHit::Forward)) && !can_forward && !self.web_history().1
                    {
                        CursorIcon::Default
                    } else if hit.is_some()
                        || self.hovered_tab_index.is_some()
                        || self.hovered_bookmark_url.is_some()
                        || self.hovered_autofill_btn.is_some()
                        || self.hovered_vertical_tab.is_some()
                        || self.hovered_mute_tab.is_some()
                    {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    };
                    window.set_cursor(cursor_icon);
                }

                if self.hovered_tab_index != prev_hovered_tab
                    || self.hovered_close_tab != prev_hovered_close
                    || self.hovered_new_tab != prev_hovered_new
                    || self.hovered_toolbar_btn != prev_hovered_btn
                    || self.hovered_omnibox_row != prev_hovered_omnibox
                    || self.hovered_bookmark_url != prev_hovered_bookmark
                    || self.hovered_autofill_btn != prev_hovered_autofill
                    || self.hovered_vertical_tab != prev_hovered_vtab
                    || self.hovered_vertical_close != prev_hovered_vclose
                    || self.hovered_mute_tab != prev_hovered_mute
                {
                    self.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                if self.palette_mru_cycle
                    && !ModifierFlags::from_winit(self.modifiers).is_shortcut_primary()
                {
                    self.commit_tab_cycle();
                }
            }
            WindowEvent::Ime(winit::event::Ime::Commit(text)) => {
                let clean = sanitize_pasted_text(&text);
                if !clean.is_empty() {
                    match self.focus_target {
                        FocusTarget::UrlBar => {
                            self.url_input.insert_str(&clean);
                            {
                                let mut b = self.lock_browser();
                                b.url_bar_text = self.url_input.text.clone();
                                b.url_bar_select_all = false;
                            }
                            self.update_omnibox_suggestions();
                        }
                        FocusTarget::FindBar => {
                            self.find_bar.input.insert_str(&clean);
                            let q = self.find_bar.query().to_string();
                            {
                                let mut b = self.lock_browser();
                                b.set_find_query(q.clone());
                            }
                            self.find_in_active_page(&q, false);
                        }
                        FocusTarget::WebPage => {}
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.handle_mouse_wheel(delta);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                #[cfg(windows)]
                if state == ElementState::Pressed {
                    self.extension_ui.popup = None;
                }
                #[cfg(windows)]
                if button == MouseButton::Right && state == ElementState::Pressed {
                    let scale = self.scale_factor as f32;
                    let Some(window) = self.window.as_ref() else { return };
                    let width = window.inner_size().width as f32 / scale;
                    let layout = {
                        let browser = self.lock_browser();
                        let count = browser.profile.data.extensions.iter()
                            .filter(|e| e.enabled).take(MAX_TOOLBAR_EXTENSIONS).count();
                        let has_media = self.media_registry.has_toolbar_media();
                        toolbar_layout_for_media(
                            width,
                            count,
                            browser.profile.data.settings.toolbar_pins,
                            has_media,
                        )
                    };
                    let pos = self.cursor_pos.to_logical::<f32>(self.scale_factor);
                    if let Some(NavControl::Extension(i)) = layout.hit_test(pos.x, pos.y) {
                        self.open_extension(event_loop, i, true);
                    }
                    return;
                }
                // Orta-tık ile sekme kapatma (yatay ve dikey kenar çubuğu)
                if button == MouseButton::Middle && state == ElementState::Pressed {
                    let scale = self.scale_factor as f32;
                    let (logical_width, logical_height) = self
                        .window
                        .as_ref()
                        .map(|w| {
                            let s = w.inner_size();
                            (s.width as f32 / scale, s.height as f32 / scale)
                        })
                        .unwrap_or((1024.0, 768.0));
                    let logical_mx = self.cursor_pos.x as f32 / scale;
                    let logical_my = self.cursor_pos.y as f32 / scale;
                    let sidebar_w = self.current_sidebar_width();
                    let top_chrome = self.top_chrome_height();
                    let target_id = {
                        let browser = self.lock_browser();
                        if browser.profile.data.settings.vertical_tabs
                            && sidebar_w > 40.0
                            && logical_mx < sidebar_w
                            && logical_my >= top_chrome
                        {
                            let tab_ids: Vec<u32> = browser.tabs.iter().map(|t| t.id).collect();
                            self.tab_groups
                                .sidebar_with_options(
                                    &tab_ids,
                                    browser.active_tab_id(),
                                    sidebar_w,
                                    top_chrome,
                                    logical_height,
                                    self.sidebar_scroll_y,
                                    self.sidebar_scroll_follow_active,
                                )
                                .hit(logical_mx, logical_my)
                                .and_then(|row| row.tab_id)
                                .filter(|&id| browser.tab(id).is_some_and(|t| !t.pinned))
                        } else if !browser.profile.data.settings.vertical_tabs {
                            let tab_layout = horizontal_tab_layout(
                                browser.tabs.len(),
                                browser.active_tab,
                                logical_width,
                                self.tab_scroll_first,
                                self.tab_scroll_follow_active,
                            );
                            tab_drag::hit_test_tab_slots(logical_mx, logical_my, &tab_layout.slots)
                                .and_then(|idx| browser.tabs.get(idx))
                                .filter(|t| !t.pinned)
                                .map(|t| t.id)
                        } else {
                            None
                        }
                    };
                    if let Some(id) = target_id {
                        self.close_tab(id);
                    }
                    return;
                }
                if button != MouseButton::Left {
                    return;
                }
                let pressed = state == ElementState::Pressed;

                if pressed {
                    self.mouse_down = true;

                    // Convert physical coordinates to logical coordinates for HiDPI accuracy
                    let scale = self.scale_factor as f32;
                    let (logical_width, logical_height) = self
                        .window
                        .as_ref()
                        .map(|w| {
                            let s = w.inner_size();
                            (s.width as f32 / scale, s.height as f32 / scale)
                        })
                        .unwrap_or((1024.0, 768.0));
                    let logical_mx = self.cursor_pos.x as f32 / scale;
                    let logical_my = self.cursor_pos.y as f32 / scale;

                    if let Some(dir) = hit_test_resize_edge(
                        logical_mx,
                        logical_my,
                        logical_width,
                        logical_height,
                        self.is_maximized,
                    ) {
                        if let Some(ref window) = self.window {
                            let _ = window.drag_resize_window(dir);
                        }
                        return;
                    }
                    let (tab_count, active_idx, bookmarks_bar_open, vertical_tabs, tab_ids, active_tab_id, tab_audio_flags, tab_pinned_flags, ext_count, toolbar_pins, can_back, can_forward) = {
                        let browser = self.lock_browser();
                        let active_tab = browser.active_tab();
                        (
                            browser.tabs.len(),
                            browser.active_tab,
                            browser.profile.data.settings.show_bookmarks_bar,
                            browser.profile.data.settings.vertical_tabs,
                            browser.tabs.iter().map(|t| t.id).collect::<Vec<_>>(),
                            browser.active_tab_id(),
                            browser.tabs.iter().map(|t| t.audible || t.muted).collect::<Vec<_>>(),
                            browser.tabs.iter().map(|t| t.pinned).collect::<Vec<_>>(),
                            browser.profile.data.extensions.iter().filter(|e| e.enabled).take(MAX_TOOLBAR_EXTENSIONS).count(),
                            browser.profile.data.settings.toolbar_pins,
                            active_tab.is_some_and(|t| t.history_pos > 0),
                            active_tab.is_some_and(|t| t.history_pos + 1 < t.history.len()),
                        )
                    };
                    let has_media = self.media_registry.has_toolbar_media();
                    let layout = ChromeLayerLayout::compute(
                        bookmarks_bar_open,
                        self.menu_open,
                        self.omnibox_suggestions.len(),
                        self.find_bar.open,
                        self.active_autofill_banner.is_some(),
                    );
                    let sidebar_w = self.current_sidebar_width();

                    // Split view divider click start
                    if let Some((_, _, div_x)) = self.split_view.compute_split_bounds(
                        logical_width,
                        logical_height,
                        layout.top_chrome_height,
                        sidebar_w,
                    ) {
                        if logical_my >= layout.top_chrome_height
                            && logical_mx >= div_x - 3.0
                            && logical_mx <= div_x + 7.0
                        {
                            self.split_dragging = true;
                            return;
                        }
                    }

                    // Vertical sidebar click handling
                    if vertical_tabs && sidebar_w > 40.0 && logical_mx < sidebar_w && logical_my >= layout.top_chrome_height {
                        let new_btn_y = layout.top_chrome_height + 6.0;
                        if logical_my >= new_btn_y && logical_my < new_btn_y + 30.0 && logical_mx >= 6.0 && logical_mx < sidebar_w - 6.0 {
                            let url = self.lock_browser().new_tab_target_url();
                            self.create_tab(&url);
                            return;
                        }
                        let list = self.tab_groups.sidebar_with_options(
                            &tab_ids,
                            active_tab_id,
                            sidebar_w,
                            layout.top_chrome_height,
                            logical_height,
                            self.sidebar_scroll_y,
                            self.sidebar_scroll_follow_active,
                        );
                        if let Some(row) = list.hit(logical_mx, logical_my) {
                            if let Some(gid) = row.header {
                                self.toggle_group(gid);
                            } else if let (Some(id), Some(index)) = (row.tab_id, row.index) {
                                let is_pinned = tab_pinned_flags.get(index).copied().unwrap_or(false);
                                if row.close_hit_if_closable(logical_mx, logical_my, is_pinned) {
                                    self.close_tab(id);
                                } else if tab_audio_flags[index] && row.mute_hit(logical_mx, logical_my) {
                                    self.toggle_tab_mute(id);
                                } else {
                                    self.switch_to_tab_by_id(id);
                                }
                            }
                        }
                        return;
                    }

                    // Bookmarks Bar click (önbellekli çipler; taşma listesi yalnızca düğmeye tıklandığında bir kez üretilir)
                    if bookmarks_bar_open
                        && logical_my >= layout.bookmarks_bar_y
                        && logical_my < layout.bookmarks_bar_y + BOOKMARKS_BAR_HEIGHT
                    {
                        let hit_action = {
                            let chips = self.ensure_bookmarks_bar_cache(
                                layout.bookmarks_bar_y,
                                logical_width,
                            );
                            chrome_menu::hit_test_bookmarks_bar_chips(
                                logical_mx,
                                logical_my,
                                layout.bookmarks_bar_y,
                                logical_width,
                                chips,
                            )
                        };
                        if let Some(hit) = hit_action {
                            self.focused_bookmark_url = None;
                            match hit {
                                chrome_menu::BookmarksBarHit::Overflow { anchor_x } => {
                                    let (rev, overflow_items) = {
                                        let overflow_start = self
                                            .bookmarks_bar_cache
                                            .as_ref()
                                            .and_then(|c| c.3.overflow_start);
                                        let browser = self.lock_browser();
                                        (
                                            browser.bookmarks_revision(),
                                            chrome_menu::bookmarks_bar_overflow_from_start(
                                                &browser.profile.data.bookmarks,
                                                overflow_start,
                                            ),
                                        )
                                    };
                                    self.open_bookmarks_overflow_popup(
                                        anchor_x,
                                        overflow_items,
                                        (rev, logical_width.to_bits()),
                                    );
                                }
                                chrome_menu::BookmarksBarHit::Url(url) => {
                                    self.close_omnibox();
                                    self.navigate_active(&url);
                                }
                            }
                            return;
                        }
                    }

                    let banner_hit = self.active_autofill_banner.as_ref().and_then(|mode| {
                        crate::autofill_banner::hit_test(
                            logical_mx,
                            logical_my,
                            logical_width,
                            layout.banner_y,
                        )
                        .map(|h| match (mode, h) {
                            (
                                crate::autofill_banner::AutofillBannerMode::PromptCredentials {
                                    ..
                                },
                                crate::autofill_banner::AutofillBannerHit::PrimaryAction,
                            ) => ChromeHit::AutofillApprove,
                            (
                                crate::autofill_banner::AutofillBannerMode::PromptUnlockVault {
                                    ..
                                },
                                crate::autofill_banner::AutofillBannerHit::PrimaryAction,
                            ) => ChromeHit::AutofillUnlockVault,
                            (_, crate::autofill_banner::AutofillBannerHit::Dismiss) => {
                                ChromeHit::AutofillDeny
                            }
                        })
                    });
                    let tab_layout = horizontal_tab_layout(
                        tab_count,
                        active_idx,
                        logical_width,
                        self.tab_scroll_first,
                        self.tab_scroll_follow_active,
                    );
                    let mut hit = banner_hit.or_else(|| {
                        hit_test_at_with_pins_and_media(
                            logical_mx,
                            logical_my,
                            logical_width,
                            tab_count,
                            active_idx,
                            self.find_bar.open,
                            layout.find_bar_y,
                            ext_count,
                            toolbar_pins,
                            has_media,
                            tab_layout.first_index,
                            false,
                        )
                    });
                    hit = filter_pinned_close_hit(hit, &tab_pinned_flags);
                    if vertical_tabs
                        && matches!(
                            hit,
                            Some(
                                ChromeHit::NewTab
                                    | ChromeHit::CloseTab(_)
                                    | ChromeHit::TabScrollLeft
                                    | ChromeHit::TabScrollRight
                            )
                        )
                    {
                        hit = None;
                    }
                    log::debug!(
                        "MouseInput logical=({:.1},{:.1}) width={:.1} tabs={} active={} hit={:?}",
                        logical_mx,
                        logical_my,
                        logical_width,
                        tab_count,
                        active_idx,
                        hit
                    );

                    let hit_enabled = match hit {
                        Some(ChromeHit::Back) => can_back || self.web_history().0,
                        Some(ChromeHit::Forward) => can_forward || self.web_history().1,
                        _ => true,
                    };
                    self.pressed_toolbar_btn = if hit_enabled { hit } else { None };
                    if hit.is_some() {
                        self.focused_bookmark_url = None;
                        self.focused_autofill_btn = None;
                        self.set_focused_toolbar_btn(None);
                    }
                    match hit {
                        Some(
                            ctrl @ (ChromeHit::Back
                            | ChromeHit::Forward
                            | ChromeHit::Refresh
                            | ChromeHit::Home
                            | ChromeHit::FindToggle
                            | ChromeHit::SearchAction
                            | ChromeHit::Bookmark
                            | ChromeHit::QuickAccess(_)
                            | ChromeHit::Media
                            | ChromeHit::Extension(_)
                            | ChromeHit::Vault
                            | ChromeHit::Profile
                            | ChromeHit::Menu),
                        ) => {
                            if hit_enabled {
                                self.activate_toolbar_control(event_loop, ctrl);
                            }
                            self.request_redraw();
                        }
                        Some(ChromeHit::UrlBar) => {
                            self.focused_bookmark_url = None;
                            self.focus_url_bar_and_select_all();
                        }
                        Some(ChromeHit::FindInput) => {
                            self.focus_find_bar_hit(FindBarHit::Input);
                        }
                        Some(ChromeHit::FindPrev) => {
                            self.find_prev();
                        }
                        Some(ChromeHit::FindNext) => {
                            self.find_next();
                        }
                        Some(ChromeHit::FindClose) => {
                            self.close_find_bar();
                        }
                        Some(ChromeHit::NewTab) => {
                            let url = self.lock_browser().new_tab_target_url();
                            self.create_tab(&url);
                        }
                        Some(ChromeHit::CloseTab(idx)) => {
                            let target_id = {
                                let browser = self.lock_browser();
                                browser.tabs.get(idx).map(|t| t.id)
                            };
                            if let Some(id) = target_id {
                                self.close_tab(id);
                            }
                        }
                        Some(ChromeHit::TabScrollLeft) => {
                            if tab_layout.can_scroll_left() {
                                self.tab_scroll_first = tab_layout.scrolled_first(-1);
                                self.tab_scroll_follow_active = false;
                                self.request_redraw();
                            }
                        }
                        Some(ChromeHit::TabScrollRight) => {
                            if tab_layout.can_scroll_right() {
                                self.tab_scroll_first = tab_layout.scrolled_first(1);
                                self.tab_scroll_follow_active = false;
                                self.request_redraw();
                            }
                        }
                        Some(ChromeHit::WinMinimize) => {
                            if let Some(ref window) = self.window {
                                window.set_minimized(true);
                            }
                        }
                        Some(ChromeHit::WinMaximize) => {
                            if self.fullscreen.is_active() {
                                self.exit_fullscreen();
                            } else if let Some(ref window) = self.window {
                                let next = !window.is_maximized();
                                window.set_maximized(next);
                                self.is_maximized = next;
                            }
                            self.request_redraw();
                        }
                        Some(ChromeHit::WinClose) => {
                            self.request_exit(event_loop);
                        }
                        Some(ChromeHit::AutofillApprove) => {
                            self.approve_autofill_banner();
                        }
                        Some(ChromeHit::AutofillDeny) => {
                            self.deny_autofill_banner();
                        }
                        Some(ChromeHit::AutofillUnlockVault) => {
                            self.unlock_autofill_vault();
                        }
                        _ => {
                            // Check if clicking mute icon on an audible/muted horizontal tab
                            if !vertical_tabs {
                                if let Some(mute_idx) = tab_layout.slots.iter().find_map(|s| {
                                    let has_audio = tab_audio_flags.get(s.index).copied().unwrap_or(false);
                                    if !has_audio {
                                        return None;
                                    }
                                    let mute_x = s.close_x - 18.0;
                                    let mute_y = s.close_y;
                                    (logical_mx >= mute_x
                                        && logical_mx < mute_x + 16.0
                                        && logical_my >= mute_y
                                        && logical_my < mute_y + 16.0)
                                        .then_some(s.index)
                                }) {
                                    if let Some(&tab_id) = tab_ids.get(mute_idx) {
                                        self.toggle_tab_mute(tab_id);
                                        return;
                                    }
                                }
                            }
                            // Check if clicking on a tab for switching
                            let clicked_tab = if vertical_tabs {
                                None
                            } else {
                                tab_drag::hit_test_tab_slots(
                                    logical_mx,
                                    logical_my,
                                    &tab_layout.slots,
                                )
                            };
                            if let Some(tab_idx) = clicked_tab {
                                let tab_id = {
                                    let browser = self.lock_browser();
                                    browser.tabs.get(tab_idx).map(|t| t.id)
                                };
                                if let Some(id) = tab_id {
                                    self.switch_to_tab_by_id(id);
                                    self.tab_drag = Some(TabDragState::start(id, logical_mx));
                                }
                            } else if is_tab_strip_drag_zone_with_scroll(
                                logical_mx,
                                logical_my,
                                logical_width,
                                if vertical_tabs { 0 } else { tab_count },
                                active_idx,
                                tab_layout.first_index,
                                false,
                            ) {
                                let now = Instant::now();
                                let is_double = self
                                    .last_titlebar_click
                                    .map(|(t, px, py)| {
                                        now.duration_since(t).as_millis() < 400
                                            && (logical_mx - px).abs() < 6.0
                                            && (logical_my - py).abs() < 6.0
                                    })
                                    .unwrap_or(false);
                                if is_double {
                                    self.last_titlebar_click = None;
                                    self.mouse_down = false;
                                    if self.fullscreen.is_active() {
                                        self.exit_fullscreen();
                                    } else if let Some(ref window) = self.window {
                                        let next = !window.is_maximized();
                                        window.set_maximized(next);
                                        self.is_maximized = next;
                                    }
                                    self.request_redraw();
                                } else {
                                    self.last_titlebar_click = Some((now, logical_mx, logical_my));
                                    // Win32 drag_window() WM_LBUTTONUP mesajını yuttuğundan mouse_down önceden temizlenir.
                                    self.mouse_down = false;
                                    self.tab_drag = None;
                                    if let Some(ref window) = self.window {
                                        if self.is_maximized {
                                            // WindowArrangementActive kapalı olsa bile büyütülmüş pencereyi imlecin altında geri yükle.
                                            let prev_w = window.inner_size().width as f64 / scale as f64;
                                            let ratio = (logical_mx as f64 / prev_w.max(1.0)).clamp(0.15, 0.85);
                                            let origin = window
                                                .inner_position()
                                                .or_else(|_| window.outer_position())
                                                .unwrap_or(PhysicalPosition::new(0, 0));
                                            let screen_x = origin.x as f64 + self.cursor_pos.x;
                                            let screen_y = origin.y as f64 + self.cursor_pos.y;
                                            window.set_maximized(false);
                                            self.is_maximized = false;
                                            let restored_w = window.inner_size().width as f64;
                                            let target_x = (screen_x - restored_w * ratio).round() as i32;
                                            let target_y = (screen_y - 16.0).round() as i32;
                                            window.set_outer_position(PhysicalPosition::new(target_x, target_y));
                                        }
                                        crate::win_focus::start_native_window_drag(window);
                                        self.is_maximized = window.is_maximized();
                                    }
                                }
                            } else {
                                let page_click = logical_my >= self.top_chrome_height();
                                self.focused_bookmark_url = None;
                                self.focused_autofill_btn = None;
                                self.find_bar_focused_hit = None;
                                {
                                    let mut b = self.lock_browser();
                                    if b.url_bar_focused {
                                        b.blur_url_bar();
                                    }
                                }
                                self.close_omnibox();
                                if page_click {
                                    self.focus_target = FocusTarget::WebPage;
                                    self.focus_active_webview();
                                } else if let Some(w) = &self.window {
                                    crate::win_focus::focus_parent_window(w);
                                }
                            }
                            self.request_redraw();
                        }
                    }
                } else {
                    self.mouse_down = false;
                    self.pressed_toolbar_btn = None;
                    self.split_dragging = false;
                    self.tab_drag = None;
                    self.last_tab_drag_scroll = None;
                    self.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    let mods = ModifierFlags::from_winit(self.modifiers);
                    let primary = mods.is_shortcut_primary();
                    let is_alt = mods.alt;
                    let is_shift = mods.shift;
                    if self.palette_mru_cycle
                        && event.physical_key == PhysicalKey::Code(KeyCode::Escape)
                    {
                        self.cancel_palette_and_restore_focus();
                        return;
                    }
                    if event.physical_key == PhysicalKey::Code(KeyCode::F10) {
                        self.toggle_menu();
                        return;
                    }
                    if event.physical_key == PhysicalKey::Code(KeyCode::F6) && !primary && !is_alt {
                        self.toggle_toolbar_focus();
                        return;
                    }
                    if let Some(focused) = self.focused_toolbar_btn {
                        match event.physical_key {
                            PhysicalKey::Code(KeyCode::Enter | KeyCode::Space | KeyCode::NumpadEnter)
                                if !primary && !is_alt =>
                            {
                                self.activate_toolbar_control(event_loop, focused);
                                self.request_redraw();
                                return;
                            }
                            PhysicalKey::Code(KeyCode::Escape) => {
                                self.set_focused_toolbar_btn(None);
                                self.focus_active_webview();
                                self.request_redraw();
                                return;
                            }
                            PhysicalKey::Code(KeyCode::ArrowRight) if !primary && !is_alt => {
                                let next = self.step_toolbar_focus(Some(focused), true);
                                self.set_focused_toolbar_btn(next);
                                self.request_redraw();
                                return;
                            }
                            PhysicalKey::Code(KeyCode::ArrowLeft) if !primary && !is_alt => {
                                let next = self.step_toolbar_focus(Some(focused), false);
                                self.set_focused_toolbar_btn(next);
                                self.request_redraw();
                                return;
                            }
                            PhysicalKey::Code(KeyCode::Tab) if !primary && !is_alt => {
                                let next = self.step_toolbar_focus(Some(focused), !is_shift);
                                self.set_focused_toolbar_btn(next);
                                self.request_redraw();
                                return;
                            }
                            PhysicalKey::Code(KeyCode::Home) if !primary && !is_alt => {
                                let first = self.step_toolbar_focus(None, true);
                                self.set_focused_toolbar_btn(first);
                                self.request_redraw();
                                return;
                            }
                            PhysicalKey::Code(KeyCode::End) if !primary && !is_alt => {
                                let last = self.step_toolbar_focus(None, false);
                                self.set_focused_toolbar_btn(last);
                                self.request_redraw();
                                return;
                            }
                            _ => {
                                self.set_focused_toolbar_btn(None);
                            }
                        }
                    } else if self.menu_focused {
                        if matches!(event.physical_key, PhysicalKey::Code(KeyCode::Enter | KeyCode::Space)) {
                            self.toggle_menu();
                            return;
                        }
                        if event.physical_key == PhysicalKey::Code(KeyCode::Escape) {
                            self.set_focused_toolbar_btn(None);
                            self.focus_active_webview();
                            self.request_redraw();
                            return;
                        }
                        self.set_focused_toolbar_btn(None);
                    } else if let Some(ref cur_bm_url) = self.focused_bookmark_url.clone() {
                        let layout = self.layer_layout();
                        let logical_w = self
                            .window
                            .as_ref()
                            .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
                            .unwrap_or(self.window_width);
                        let bar_open = self.lock_browser().profile.data.settings.show_bookmarks_bar;
                        if !bar_open {
                            self.focused_bookmark_url = None;
                        } else {
                            let chips: Vec<chrome_menu::BookmarksBarChip> = self
                                .ensure_bookmarks_bar_cache(layout.bookmarks_bar_y, logical_w)
                                .to_vec();
                            if chips.is_empty() {
                                self.focused_bookmark_url = None;
                            } else {
                                match event.physical_key {
                                    PhysicalKey::Code(KeyCode::Escape) => {
                                        self.focused_bookmark_url = None;
                                        self.focus_active_webview();
                                        self.request_redraw();
                                        return;
                                    }
                                    PhysicalKey::Code(
                                        KeyCode::ArrowRight | KeyCode::ArrowLeft | KeyCode::Tab,
                                    ) if !primary && !is_alt => {
                                        let forward = match event.physical_key {
                                            PhysicalKey::Code(KeyCode::ArrowRight) => true,
                                            PhysicalKey::Code(KeyCode::ArrowLeft) => false,
                                            _ => !is_shift,
                                        };
                                        let len = chips.len();
                                        let cur_idx =
                                            chips.iter().position(|c| c.url == *cur_bm_url);
                                        let next_idx = match cur_idx {
                                            Some(i) if forward => (i + 1) % len,
                                            Some(i) => (i + len - 1) % len,
                                            None if forward => 0,
                                            None => len - 1,
                                        };
                                        self.focused_bookmark_url = Some(chips[next_idx].url.clone());
                                        self.request_redraw();
                                        return;
                                    }
                                    PhysicalKey::Code(KeyCode::Home) if !primary && !is_alt => {
                                        self.focused_bookmark_url = Some(chips[0].url.clone());
                                        self.request_redraw();
                                        return;
                                    }
                                    PhysicalKey::Code(KeyCode::End) if !primary && !is_alt => {
                                        self.focused_bookmark_url =
                                            Some(chips[chips.len() - 1].url.clone());
                                        self.request_redraw();
                                        return;
                                    }
                                    PhysicalKey::Code(
                                        KeyCode::Enter | KeyCode::Space | KeyCode::NumpadEnter,
                                    ) if !primary && !is_alt => {
                                        if let Some(chip) =
                                            chips.iter().find(|c| c.url == *cur_bm_url)
                                        {
                                            if chip.is_overflow {
                                                self.open_bookmarks_overflow_from_cache();
                                            } else if chrome_menu::is_safe_bookmark_url(&chip.url) {
                                                let url = chip.url.clone();
                                                self.focused_bookmark_url = None;
                                                self.close_omnibox();
                                                self.navigate_active(&url);
                                                self.request_redraw();
                                            }
                                        }
                                        return;
                                    }
                                    _ => {
                                        self.focused_bookmark_url = None;
                                    }
                                }
                            }
                        }
                    } else if let Some(cur_af_btn) = self.focused_autofill_btn {
                        if self.active_autofill_banner.is_none() {
                            self.focused_autofill_btn = None;
                        } else {
                            match event.physical_key {
                                PhysicalKey::Code(KeyCode::Escape) => {
                                    self.focused_autofill_btn = None;
                                    self.push_main_a11y_focus_sync();
                                    self.focus_active_webview();
                                    self.request_redraw();
                                    return;
                                }
                                PhysicalKey::Code(
                                    KeyCode::ArrowRight | KeyCode::ArrowLeft | KeyCode::Tab,
                                ) if !primary && !is_alt => {
                                    let next = match cur_af_btn {
                                        crate::autofill_banner::AutofillBannerHit::PrimaryAction => {
                                            crate::autofill_banner::AutofillBannerHit::Dismiss
                                        }
                                        crate::autofill_banner::AutofillBannerHit::Dismiss => {
                                            crate::autofill_banner::AutofillBannerHit::PrimaryAction
                                        }
                                    };
                                    self.focused_autofill_btn = Some(next);
                                    self.push_main_a11y_focus_sync();
                                    self.request_redraw();
                                    return;
                                }
                                PhysicalKey::Code(
                                    KeyCode::Enter | KeyCode::Space | KeyCode::NumpadEnter,
                                ) if !primary && !is_alt => {
                                    match cur_af_btn {
                                        crate::autofill_banner::AutofillBannerHit::Dismiss => {
                                            self.deny_autofill_banner();
                                        }
                                        crate::autofill_banner::AutofillBannerHit::PrimaryAction => {
                                            match self.active_autofill_banner {
                                                Some(crate::autofill_banner::AutofillBannerMode::PromptCredentials { .. }) => {
                                                    self.approve_autofill_banner();
                                                }
                                                Some(crate::autofill_banner::AutofillBannerMode::PromptUnlockVault { .. }) => {
                                                    self.unlock_autofill_vault();
                                                }
                                                None => {}
                                            }
                                        }
                                    }
                                    return;
                                }
                                _ => {
                                    self.focused_autofill_btn = None;
                                }
                            }
                        }
                    }
                    let printable =
                        extract_printable_text(event.text.as_deref(), &event.logical_key);

                    // Find Bar odaklıyken tuş yönlendirmesi
                    if self.focus_target == FocusTarget::FindBar {
                        if primary && matches!(event.physical_key, PhysicalKey::Code(KeyCode::KeyL)) {
                            self.focus_url_bar_and_select_all();
                            return;
                        }
                        if primary && matches!(event.physical_key, PhysicalKey::Code(KeyCode::KeyF)) {
                            self.open_find_bar();
                            return;
                        }
                        if !primary && !is_alt && event.physical_key == PhysicalKey::Code(KeyCode::Tab) {
                            let can_step = !self.find_bar.query().trim().is_empty()
                                && self.find_bar.total_matches != Some(0);
                            let mut next = self.find_bar_focused_hit.unwrap_or(FindBarHit::Input);
                            for _ in 0..FindBarHit::focus_order().len() {
                                next = FindBarHit::step_focus(Some(next), !is_shift);
                                if can_step
                                    || !matches!(next, FindBarHit::Prev | FindBarHit::Next)
                                {
                                    break;
                                }
                            }
                            self.find_bar_focused_hit = Some(next);
                            self.request_redraw();
                            return;
                        }
                        if matches!(
                            self.find_bar_focused_hit,
                            Some(FindBarHit::Prev | FindBarHit::Next | FindBarHit::Close)
                        ) {
                            match event.physical_key {
                                PhysicalKey::Code(KeyCode::Escape) => {
                                    self.close_find_bar();
                                    return;
                                }
                                PhysicalKey::Code(
                                    KeyCode::Enter | KeyCode::Space | KeyCode::NumpadEnter,
                                ) if !primary && !is_alt => {
                                    let can_step = !self.find_bar.query().trim().is_empty()
                                        && self.find_bar.total_matches != Some(0);
                                    match self.find_bar_focused_hit {
                                        Some(FindBarHit::Prev) if can_step => self.find_prev(),
                                        Some(FindBarHit::Next) if can_step => self.find_next(),
                                        Some(FindBarHit::Prev | FindBarHit::Next) => {
                                            self.find_bar_focused_hit = Some(FindBarHit::Input);
                                            self.push_main_a11y_focus_sync();
                                            self.request_redraw();
                                        }
                                        Some(FindBarHit::Close) => self.close_find_bar(),
                                        _ => {}
                                    }
                                    return;
                                }
                                _ => return,
                            }
                        }
                        match apply_text_edit_key(
                            &mut self.find_bar.input,
                            event.physical_key,
                            mods,
                            printable.as_deref(),
                        ) {
                            TextEditOutcome::Cancel => {
                                self.close_find_bar();
                                return;
                            }
                            TextEditOutcome::Submit => {
                                if is_shift {
                                    self.find_prev();
                                } else {
                                    self.find_next();
                                }
                                return;
                            }
                            TextEditOutcome::Modified => {
                                let q = self.find_bar.query().to_string();
                                if q.trim().is_empty()
                                    && matches!(
                                        self.find_bar_focused_hit,
                                        Some(FindBarHit::Prev | FindBarHit::Next)
                                    )
                                {
                                    self.find_bar_focused_hit = Some(FindBarHit::Input);
                                }
                                self.lock_browser().set_find_query(q.clone());
                                self.find_in_active_page(&q, false);
                                return;
                            }
                            TextEditOutcome::CursorChanged => {
                                self.request_redraw();
                                return;
                            }
                            TextEditOutcome::Handled => return,
                            TextEditOutcome::Unchanged => {}
                        }
                    }

                    // URL Bar odaklıyken düzenleme tuşları + Omnibox öneri navigasyonu
                    if self.focus_target == FocusTarget::UrlBar {
                        if !primary && !is_alt && !self.omnibox_suggestions.is_empty() {
                            match event.physical_key {
                                PhysicalKey::Code(KeyCode::ArrowDown) => {
                                    let len = self.omnibox_suggestions.len();
                                    self.omnibox_selected = Some(match self.omnibox_selected {
                                        Some(idx) => (idx + 1) % len,
                                        None => 0,
                                    });
                                    self.omnibox_needs_redraw = true;
                                    self.request_redraw();
                                    return;
                                }
                                PhysicalKey::Code(KeyCode::ArrowUp) => {
                                    let len = self.omnibox_suggestions.len();
                                    self.omnibox_selected = Some(match self.omnibox_selected {
                                        Some(0) | None => len - 1,
                                        Some(idx) => idx - 1,
                                    });
                                    self.omnibox_needs_redraw = true;
                                    self.request_redraw();
                                    return;
                                }
                                _ => {}
                            }
                        }
                        match apply_text_edit_key(
                            &mut self.url_input,
                            event.physical_key,
                            mods,
                            printable.as_deref(),
                        ) {
                            TextEditOutcome::Cancel => {
                                {
                                    let mut b = self.lock_browser();
                                    b.blur_url_bar();
                                }
                                self.url_input.anchor = None;
                                self.close_omnibox();
                                self.focus_target = FocusTarget::WebPage;
                                self.focus_active_webview();
                                self.request_redraw();
                                return;
                            }
                            TextEditOutcome::Submit => {
                                let text = self
                                    .omnibox_selected
                                    .and_then(|idx| self.omnibox_suggestions.get(idx))
                                    .map(|s| s.url.clone())
                                    .unwrap_or_else(|| self.url_input.text.clone());
                                {
                                    let mut b = self.lock_browser();
                                    b.url_bar_focused = false;
                                    b.url_bar_text = text.clone();
                                    b.find_bar_active = false;
                                }
                                self.url_input.anchor = None;
                                self.close_omnibox();
                                self.focus_target = FocusTarget::WebPage;
                                self.navigate_active(&text);
                                self.focus_active_webview();
                                return;
                            }
                            TextEditOutcome::Modified => {
                                {
                                    let mut b = self.lock_browser();
                                    b.url_bar_text = self.url_input.text.clone();
                                    b.url_bar_select_all = false;
                                }
                                self.update_omnibox_suggestions();
                                return;
                            }
                            TextEditOutcome::CursorChanged => {
                                self.lock_browser().url_bar_select_all = false;
                                self.request_redraw();
                                return;
                            }
                            TextEditOutcome::Handled => return,
                            TextEditOutcome::Unchanged => {}
                        }
                    }

                    // Global kısayollar (AltGr ve normal yazma asla yutulmaz)
                    match event.physical_key {
                        PhysicalKey::Code(KeyCode::Tab) if primary && is_shift && !is_alt => {
                            self.handle_ctrl_tab_shortcut(false);
                        }
                        PhysicalKey::Code(KeyCode::Tab) if primary && !is_alt => {
                            self.handle_ctrl_tab_shortcut(true);
                        }
                        PhysicalKey::Code(KeyCode::Digit1) if primary && !is_shift && !is_alt => {
                            self.switch_to_tab_index(0);
                        }
                        PhysicalKey::Code(KeyCode::Digit2) if primary && !is_shift && !is_alt => {
                            self.switch_to_tab_index(1);
                        }
                        PhysicalKey::Code(KeyCode::Digit3) if primary && !is_shift && !is_alt => {
                            self.switch_to_tab_index(2);
                        }
                        PhysicalKey::Code(KeyCode::Digit4) if primary && !is_shift && !is_alt => {
                            self.switch_to_tab_index(3);
                        }
                        PhysicalKey::Code(KeyCode::Digit5) if primary && !is_shift && !is_alt => {
                            self.switch_to_tab_index(4);
                        }
                        PhysicalKey::Code(KeyCode::Digit6) if primary && !is_shift && !is_alt => {
                            self.switch_to_tab_index(5);
                        }
                        PhysicalKey::Code(KeyCode::Digit7) if primary && !is_shift && !is_alt => {
                            self.switch_to_tab_index(6);
                        }
                        PhysicalKey::Code(KeyCode::Digit8) if primary && !is_shift && !is_alt => {
                            self.switch_to_tab_index(7);
                        }
                        PhysicalKey::Code(KeyCode::Digit9) if primary && !is_shift && !is_alt => {
                            self.switch_to_last_tab();
                        }
                        PhysicalKey::Code(KeyCode::F5) => {
                            self.reload_active();
                        }
                        PhysicalKey::Code(KeyCode::F12) => {
                            self.open_devtools();
                        }
                        PhysicalKey::Code(KeyCode::KeyR) if primary => {
                            self.reload_active();
                        }
                        PhysicalKey::Code(KeyCode::KeyN) if primary && is_shift => {
                            self.create_incognito_tab();
                        }
                        PhysicalKey::Code(KeyCode::KeyT) if primary && is_shift => {
                            self.reopen_last_closed_tab();
                        }
                        PhysicalKey::Code(KeyCode::KeyT) if primary => {
                            let url = self.lock_browser().new_tab_target_url();
                            self.create_tab(&url);
                        }
                        PhysicalKey::Code(KeyCode::KeyW) if primary => {
                            let active_id = self.lock_browser().active_tab_id();
                            if let Some(id) = active_id {
                                self.close_tab(id);
                            }
                        }
                        PhysicalKey::Code(KeyCode::Equal) if primary => {
                            self.zoom_active(ZoomChange::In);
                        }
                        PhysicalKey::Code(KeyCode::Minus) if primary => {
                            self.zoom_active(ZoomChange::Out);
                        }
                        PhysicalKey::Code(KeyCode::Digit0) if primary => {
                            self.zoom_active(ZoomChange::Reset);
                        }
                        PhysicalKey::Code(KeyCode::KeyD) if primary => {
                            self.lock_browser().toggle_bookmark_active();
                            self.request_redraw();
                        }
                        PhysicalKey::Code(KeyCode::KeyH) if primary && !is_shift && !is_alt => {
                            self.open_or_focus_internal_tab("about:history");
                        }
                        PhysicalKey::Code(KeyCode::KeyY) if primary => {
                            self.open_or_focus_internal_tab("about:history");
                        }
                        PhysicalKey::Code(KeyCode::KeyJ) if primary => {
                            self.open_or_focus_internal_tab("about:downloads");
                        }
                        PhysicalKey::Code(KeyCode::Comma) if primary => {
                            self.open_or_focus_internal_tab("about:settings");
                        }
                        PhysicalKey::Code(KeyCode::KeyA) if primary && is_shift => {
                            let active_info = {
                                let mut browser = self.lock_browser();
                                let info = browser
                                    .active_tab()
                                    .filter(|t| !t.incognito && t.url.starts_with("https://"))
                                    .map(|t| (t.id, t.url.clone()));
                                if let Some((tab_id, ref url)) = info {
                                    browser.autofill.approve(tab_id, url);
                                }
                                info
                            };
                            let _ = active_info;
                            self.refresh_autofill_banner_force();
                            self.apply_password_autofill();
                            self.request_redraw();
                        }
                        PhysicalKey::Code(KeyCode::KeyP) if primary && is_shift => {
                            self.navigate_active("about:passwords");
                        }
                        PhysicalKey::Code(KeyCode::KeyK) if primary && !is_alt => {
                            self.toggle_palette_with_query(if is_shift { "@sekme " } else { "" });
                        }
                        PhysicalKey::Code(KeyCode::KeyM) if primary && is_shift && !is_alt => {
                            if self.media_registry.has_toolbar_media()
                                || (self.quick_panel_open
                                    && self.quick_panel_kind == Some(QuickPanelKind::Media))
                            {
                                self.toggle_quick_panel(QuickPanelKind::Media);
                            }
                        }
                        PhysicalKey::Code(KeyCode::KeyV) if primary && is_shift && !is_alt => {
                            self.toggle_vertical_tabs();
                        }
                        PhysicalKey::Code(KeyCode::KeyS) if primary && is_shift => {
                            self.toggle_split_view();
                        }
                        PhysicalKey::Code(KeyCode::KeyE) if primary && is_shift => {
                            self.navigate_active("about:extensions");
                        }
                        PhysicalKey::Code(KeyCode::KeyB) if primary && is_shift => {
                            self.toggle_bookmarks_bar();
                        }
                        PhysicalKey::Code(KeyCode::KeyB) if primary => {
                            self.navigate_active("about:bookmarks");
                        }
                        PhysicalKey::Code(KeyCode::KeyF) if primary => {
                            self.open_find_bar();
                        }
                        PhysicalKey::Code(KeyCode::KeyI)
                            if mods.ctrl && is_alt && printable.is_none() =>
                        {
                            self.open_devtools();
                        }
                        PhysicalKey::Code(KeyCode::Delete) if mods.ctrl && is_alt => {
                            self.lock_browser().clear_browsing_data();
                            self.clear_webview_data();
                        }
                        PhysicalKey::Code(KeyCode::PageUp) if primary && is_shift => {
                            if self.lock_browser().move_active_tab_by(-1) {
                                self.request_redraw();
                            }
                        }
                        PhysicalKey::Code(KeyCode::PageDown) if primary && is_shift => {
                            if self.lock_browser().move_active_tab_by(1) {
                                self.request_redraw();
                            }
                        }
                        PhysicalKey::Code(KeyCode::F11) => {
                            self.toggle_fullscreen();
                        }
                        PhysicalKey::Code(KeyCode::Escape) if self.fullscreen.is_active() => {
                            self.exit_fullscreen();
                        }
                        PhysicalKey::Code(KeyCode::Escape) if self.focus_target == FocusTarget::WebPage => {
                            self.stop_loading_active();
                        }
                        PhysicalKey::Code(KeyCode::PageUp)
                            if self.focus_target == FocusTarget::WebPage =>
                        {
                            let vh = self.lock_browser().viewport_height;
                            self.smooth_scroll_by(-vh * 0.8);
                        }
                        PhysicalKey::Code(KeyCode::PageDown)
                            if self.focus_target == FocusTarget::WebPage =>
                        {
                            let vh = self.lock_browser().viewport_height;
                            self.smooth_scroll_by(vh * 0.8);
                        }
                        PhysicalKey::Code(KeyCode::Home) if is_alt => {
                            let home = self.lock_browser().profile.data.settings.home_url.clone();
                            self.navigate_active(&home);
                        }
                        PhysicalKey::Code(KeyCode::Home)
                            if self.focus_target == FocusTarget::WebPage =>
                        {
                            self.smooth_scroll_to(0.0);
                        }
                        PhysicalKey::Code(KeyCode::End)
                            if self.focus_target == FocusTarget::WebPage =>
                        {
                            let max = self.lock_browser().max_scroll_offset();
                            self.smooth_scroll_to(max);
                        }
                        PhysicalKey::Code(KeyCode::ArrowUp)
                            if self.focus_target == FocusTarget::WebPage =>
                        {
                            self.smooth_scroll_by(-40.0);
                        }
                        PhysicalKey::Code(KeyCode::ArrowDown)
                            if self.focus_target == FocusTarget::WebPage =>
                        {
                            self.smooth_scroll_by(40.0);
                        }
                        PhysicalKey::Code(KeyCode::ArrowLeft)
                            if (primary || is_alt) && self.focus_target == FocusTarget::WebPage =>
                        {
                            self.go_back_active();
                        }
                        PhysicalKey::Code(KeyCode::ArrowRight)
                            if (primary || is_alt) && self.focus_target == FocusTarget::WebPage =>
                        {
                            self.go_forward_active();
                        }
                        PhysicalKey::Code(KeyCode::KeyL) if primary && is_shift => {
                            // Cmd/Ctrl + Shift + L → OxiVault kasasını kilitle
                            self.lock_vault_now();
                        }
                        PhysicalKey::Code(KeyCode::KeyL) if primary => {
                            self.focus_url_bar_and_select_all();
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if self.quick_panel_open {
                    self.close_quick_panel_popup(false);
                }
                self.scale_factor = scale_factor;
                self.update_webview_bounds();
                self.request_redraw();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.shutting_down {
            event_loop.set_control_flow(winit::event_loop::ControlFlow::Wait);
            return;
        }
        #[cfg(windows)]
        if let Some(max) = crate::win_focus::take_native_max_hover() {
            if max && self.hovered_toolbar_btn != Some(ChromeHit::WinMaximize) {
                self.clear_chrome_hover();
                self.hovered_toolbar_btn = Some(ChromeHit::WinMaximize);
            } else if !max && self.hovered_toolbar_btn == Some(ChromeHit::WinMaximize) {
                self.clear_chrome_hover();
            }
        }
        if self.menu_needs_open {
            self.menu_needs_open = false;
            self.open_menu_popup(event_loop);
        }
        if self.menu_needs_redraw {
            self.menu_needs_redraw = false;
            if let Some(ref w) = self.menu_window {
                w.request_redraw();
            }
        }
        if self.omnibox_needs_open {
            self.omnibox_needs_open = false;
            self.open_omnibox_popup(event_loop);
        }
        if self.omnibox_needs_redraw {
            self.omnibox_needs_redraw = false;
            if let Some(ref w) = self.omnibox_window {
                w.request_redraw();
            }
        }
        if self.palette_needs_open {
            self.palette_needs_open = false;
            self.open_palette_popup(event_loop);
        }
        if self.palette_needs_redraw {
            self.palette_needs_redraw = false;
            if let Some(ref w) = self.palette_window {
                w.request_redraw();
            }
        }
        if self
            .quick_panel_download_dirty
            .swap(false, std::sync::atomic::Ordering::AcqRel)
        {
            self.request_redraw();
            // Let the page preserve a focused input or active filter. Never inject
            // records into a WebView which may have navigated since the event.
            let downloads_tabs: Vec<_> = self.lock_browser().tabs.iter()
                .filter(|t| navbar::internal_page_matches(&t.url, "about:downloads"))
                .map(|t| t.id).collect();
            for view in downloads_tabs.iter().filter_map(|id| self.webviews.get(id)) {
                let _ = view.evaluate_script("window.dispatchEvent(new Event('oxi-downloads-changed'))");
            }
            if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Downloads) {
                self.refresh_quick_panel_snapshot(QuickPanelKind::Downloads, None);
            }
        }
        self.drain_pending_download_cancels();
        self.drain_downloads_live_updates();
        self.drain_pending_new_tabs();
        self.drain_pending_internal_navs();
        self.drain_pending_https_upgrades();
        self.drain_pending_cookie_sweeps();
        self.drain_pending_shortcuts();
        self.drain_pending_html_fullscreen();
        self.drain_pending_vault_actions();
        self.drain_pending_bookmark_actions();
        self.drain_pending_copy_texts();
        self.drain_pending_favicon_events();
        self.drain_pending_media_audio();
        self.drain_pending_media_state();
        if self.quick_panel_needs_open {
            self.quick_panel_needs_open = false;
            self.open_quick_panel_popup(event_loop);
        }
        if self.quick_panel_needs_redraw {
            self.quick_panel_needs_redraw = false;
            if let Some(ref w) = self.quick_panel_window {
                w.request_redraw();
            }
        }
        #[cfg(windows)]
        {
            self.drain_store_requests();
            self.drain_extension_popup_actions(event_loop);
        }
        self.poll_ubol_background_tasks();
        if self.window.is_some() {
            self.drain_instance_messages();
        }
        let exit_without_saving = {
            let mut browser = self.lock_browser();
            if browser.pending_exit_without_saving {
                browser.pending_exit_without_saving = false;
                true
            } else {
                false
            }
        };
        if exit_without_saving {
            self.begin_shutdown();
            event_loop.exit();
            return;
        }
        let write_failed = self.lock_browser().profile.last_write_error().is_some();
        if write_failed && !self.profile_error_shown {
            self.show_profile_error();
        } else if !write_failed && self.profile_error_shown {
            self.lock_browser().profile_exit_confirm_pending = false;
        }
        self.profile_error_shown = write_failed;
        let auto_locked = {
            let mut browser = self.lock_browser();
            browser.vault_locker.check_auto_lock()
        };
        if auto_locked {
            self.last_autofill_keys.clear();
            self.refresh_active_if_vault_page();
            self.refresh_autofill_banner_force();
            self.request_redraw();
        }
        let pending_sleep_now = {
            let mut browser = self.lock_browser();
            let flag = browser.pending_sleep_now;
            browser.pending_sleep_now = false;
            flag
        };
        if pending_sleep_now {
            let slept = self.sleep_tabs(true);
            let refresh_perf = {
                let browser = self.lock_browser();
                browser
                    .active_tab()
                    .map(|tab| {
                        (
                            tab.url == "about:performance",
                            tab.id,
                            browser.navigation_target_for_url("about:performance"),
                        )
                    })
            };
            if let Some((true, active_id, target)) = refresh_perf {
                if let Some(webview) = self.webviews.get(&active_id) {
                    apply_navigation_target(webview, target);
                }
            }
            if slept > 0 {
                self.request_redraw();
            }
        }
        if self.last_sleep_sweep.elapsed() >= crate::hw_accel::SLEEP_SWEEP_INTERVAL {
            self.last_sleep_sweep = Instant::now();
            if self.sleep_tabs(false) > 0 {
                self.request_redraw();
            }
        }
        self.drain_pending_webview_focus();
        self.drain_pending_find_results();
        self.drain_pending_start_searches();
        self.drain_pending_pick_download_dir();
        self.refresh_autofill_banner();
        self.apply_password_autofill();
        let now = Instant::now();
        if !self.shutting_down && self.webview_recovery.poll_due(now) {
            self.sync_webviews();
            self.request_redraw();
        }
        let window_drawable = self.window.as_ref().is_some_and(|w| {
            let size = w.inner_size();
            crate::hw_accel::is_window_drawable(w.is_minimized(), size.width, size.height)
        });
        let (loading_key, auto_lock_wait, sleep_wait) = match self.ui.lock() {
            Ok(browser) => {
                let active_id = browser.active_tab_id();
                let loading_key = browser.loading.then_some(active_id);
                let auto_lock_wait = browser.vault_locker.time_until_auto_lock();
                let oldest_eligible = browser
                    .tabs
                    .iter()
                    .filter(|tab| {
                        Some(tab.id) != active_id
                            && !tab.pinned
                            && !tab.loading
                            && !tab.audible
                            && !browser.tab_has_active_download(tab.id)
                            && !self.media_registry.is_tab_protected(tab.id)
                            && !self.split_view.contains(tab.id)
                            && self.webviews.contains_key(&tab.id)
                    })
                    .filter_map(|tab| self.tab_last_active.get(&tab.id).copied())
                    .min();
                let sleep_wait = crate::hw_accel::next_sleep_sweep_wait(
                    now,
                    self.last_sleep_sweep,
                    browser.profile.data.settings.memory_saver_enabled,
                    u64::from(browser.profile.data.settings.tab_sleep_minutes) * 60,
                    oldest_eligible.as_slice(),
                );
                (loading_key, auto_lock_wait, sleep_wait)
            }
            Err(_) => (None, None, None),
        };
        let mut loading_frame_wait = None;
        let mut loading_anim_active = false;
        let mut loading_needs_redraw = false;
        if let Some(active_id) = loading_key {
            let (started, reset) =
                crate::hw_accel::resolve_loading_anim_start(self.loading_anim_started, active_id, now);
            if reset {
                self.loading_anim_started = Some((active_id, started));
                self.loading_phase = 0.0;
            }
            match crate::hw_accel::next_loading_frame_wait(now, started, self.anim_last_frame) {
                Some(wait) => {
                    loading_anim_active = window_drawable;
                    if window_drawable {
                        if wait.is_zero() {
                            loading_needs_redraw = true;
                        } else if self.window.is_some() {
                            loading_frame_wait = Some(wait);
                        }
                    }
                }
                None => {
                    if self.loading_phase > 0.0 {
                        self.loading_phase = 0.0;
                        self.needs_redraw = true;
                    }
                }
            }
        } else {
            self.loading_anim_started = None;
            if self.loading_phase > 0.0 {
                self.loading_phase = 0.0;
                self.needs_redraw = true;
            }
        }
        let close_hovered = self.hovered_toolbar_btn == Some(ChromeHit::WinClose);
        let close_hover_target = if close_hovered { 1.0 } else { 0.0 };
        let close_hover_animating = (self.close_hover_alpha - close_hover_target).abs() > 0.01;
        let sidebar_animating = self.sidebar_anim.elapsed < self.sidebar_anim.duration;
        let should_redraw_now = window_drawable
            && (self.needs_redraw
                || self.scroll_animating
                || loading_needs_redraw
                || close_hover_animating
                || sidebar_animating);
        if !window_drawable {
            self.anim_last_frame = None;
        } else if should_redraw_now {
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        } else if !loading_anim_active {
            self.anim_last_frame = None;
        }
        let background_wait = favicon_idle_background_wait(
            self.ubol_install_running,
            !self.cws_installs_in_flight.is_empty(),
        );
        let instance_wait = compute_instance_mailbox_wait(
            self.instance_mailbox.is_some(),
            self.current_instance_mailbox_mode(),
            self.instance_initial_scan_pending,
            self.instance_wake_pending,
            self.instance_has_more,
            self.last_instance_poll,
            now,
        );
        let scheduled_loading_wait = if !window_drawable || should_redraw_now {
            None
        } else {
            loading_frame_wait
        };
        let recovery_wait = if self.shutting_down {
            None
        } else {
            self.webview_recovery.next_wait(now)
        };
        let download_live_wait = if self.shutting_down {
            None
        } else {
            self.download_ui_throttle.borrow().next_wait(now)
        };
        let media_pos_wait = if self.shutting_down
            || !media_controls::media_panel_ready_for_position_sub(
                self.quick_panel_open,
                self.quick_panel_kind == Some(QuickPanelKind::Media),
                self.quick_panel_media_first_frame_presented,
                self.media_position_updates_enabled,
            )
        {
            None
        } else {
            self.media_position_coordinator.next_wait(now)
        };
        match crate::hw_accel::next_wait_deadline(
            now,
            &[
                background_wait,
                instance_wait,
                auto_lock_wait,
                sleep_wait,
                scheduled_loading_wait,
                recovery_wait,
                download_live_wait,
                media_pos_wait,
            ],
        ) {
            Some(deadline) => {
                event_loop.set_control_flow(winit::event_loop::ControlFlow::WaitUntil(deadline));
            }
            None => {
                event_loop.set_control_flow(winit::event_loop::ControlFlow::Wait);
            }
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.begin_shutdown();
        self.stop_instance_watcher();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WebViewBoundsKey {
    x_bits: u64,
    y_bits: u64,
    w_bits: u64,
    h_bits: u64,
    scale_bits: u64,
}

impl WebViewBoundsKey {
    fn canonical_f64_bits(value: f64) -> u64 {
        if value == 0.0 {
            0.0_f64.to_bits()
        } else {
            value.to_bits()
        }
    }

    fn from_logical(x: f64, y: f64, w: f64, h: f64, scale: f64) -> Self {
        Self {
            x_bits: Self::canonical_f64_bits(x),
            y_bits: Self::canonical_f64_bits(y),
            w_bits: Self::canonical_f64_bits(w),
            h_bits: Self::canonical_f64_bits(h),
            scale_bits: Self::canonical_f64_bits(scale),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct WebViewAppliedState {
    visible: Option<bool>,
    bounds: Option<WebViewBoundsKey>,
    zoom_percent: Option<u16>,
    #[cfg(windows)]
    low_memory: Option<bool>,
    #[cfg(windows)]
    low_memory_unsupported: bool,
    #[cfg(windows)]
    native_audio_supported: bool,
    #[cfg(windows)]
    native_mute_supported: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TabWebViewMeta {
    id: u32,
    zoom_percent: u16,
    audible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WebViewSyncPlan {
    touch_last_active: bool,
    apply_bounds: bool,
    apply_zoom: bool,
    apply_visible: Option<bool>,
    want_low_memory: bool,
}

fn should_apply_bounds(
    visible: Option<bool>,
    cached: Option<WebViewBoundsKey>,
    next: WebViewBoundsKey,
) -> bool {
    visible != Some(false) && cached != Some(next)
}

fn should_touch_last_active(prev_visible: Option<bool>, next_visible: bool) -> bool {
    next_visible || prev_visible == Some(true)
}

fn should_use_low_memory(visible: bool, audible: bool) -> bool {
    !visible && !audible
}

#[cfg(any(windows, test))]
fn should_apply_memory_target(cached: Option<bool>, desired: bool) -> bool {
    match (cached, desired) {
        (None, false) => false, // WebView2 defaults to NORMAL
        (Some(current), next) => current != next,
        (None, true) => true,
    }
}

fn plan_webview_sync(
    state: &WebViewAppliedState,
    next_visible: bool,
    next_bounds: WebViewBoundsKey,
    next_zoom_percent: u16,
    audible: bool,
) -> WebViewSyncPlan {
    WebViewSyncPlan {
        touch_last_active: should_touch_last_active(state.visible, next_visible),
        apply_bounds: next_visible && state.bounds != Some(next_bounds),
        apply_zoom: next_visible && state.zoom_percent != Some(next_zoom_percent),
        apply_visible: (state.visible != Some(next_visible)).then_some(next_visible),
        want_low_memory: should_use_low_memory(next_visible, audible),
    }
}

fn should_focus_webview_on_sync(
    apply_visible: Option<bool>,
    prev_split_focused: Option<u32>,
    active_id: Option<u32>,
    split_active: bool,
) -> bool {
    apply_visible == Some(true) || (split_active && prev_split_focused != active_id)
}

#[cfg(any(windows, test))]
fn should_close_extension_popup_on_sync(
    tab_removed: bool,
    created_any: bool,
    split_changed: bool,
    visibility_changed: bool,
    split_focus_changed: bool,
) -> bool {
    tab_removed || created_any || split_changed || visibility_changed || split_focus_changed
}

#[allow(clippy::too_many_arguments)]
fn plan_webview_geometry_updates(
    split_view: &SplitViewState,
    active_id: Option<u32>,
    fullscreen: bool,
    size_width: u32,
    size_height: u32,
    scale: f64,
    top_chrome: f32,
    sidebar_w: f32,
) -> Vec<(u32, WryRect, WebViewBoundsKey)> {
    if size_width == 0 || size_height == 0 || !scale.is_finite() || scale <= 0.0 {
        return Vec::new();
    }
    let effective_top = if fullscreen { 0.0 } else { top_chrome };
    let logical_w = size_width as f32 / scale as f32;
    let logical_h = size_height as f32 / scale as f32;
    if !fullscreen {
        if let Some((lrect, rrect, _)) =
            split_view.compute_split_bounds(logical_w, logical_h, effective_top, sidebar_w)
        {
            let mut updates = Vec::with_capacity(2);
            for (maybe_id, rect) in [
                (split_view.left_tab_id, lrect),
                (split_view.right_tab_id, rrect),
            ] {
                if let Some(id) = maybe_id {
                    if updates.iter().any(|(existing, _, _)| *existing == id) {
                        continue;
                    }
                    let (x, y, w, h) = (
                        rect.0 as f64,
                        rect.1 as f64,
                        rect.2.max(1.0) as f64,
                        rect.3.max(1.0) as f64,
                    );
                    updates.push((
                        id,
                        WryRect {
                            position: WryLogicalPosition::new(x, y).into(),
                            size: WryLogicalSize::new(w, h).into(),
                        },
                        WebViewBoundsKey::from_logical(x, y, w, h, scale),
                    ));
                }
            }
            return updates;
        }
    }
    if let Some(aid) = active_id {
        let (rect, key) = BrowserApp::webview_bounds_and_key_for(
            size_width,
            size_height,
            scale,
            effective_top as f64,
            sidebar_w as f64,
        );
        return vec![(aid, rect, key)];
    }
    Vec::new()
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemoryTargetOutcome {
    Applied,
    Unsupported,
    Failed,
}

#[cfg(windows)]
fn apply_webview_memory_target(webview: &WebView, low_memory: bool) -> MemoryTargetOutcome {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows::core::Interface;
    use wry::WebViewExtWindows;

    let Ok(webview19) = webview.webview().cast::<ICoreWebView2_19>() else {
        return MemoryTargetOutcome::Unsupported;
    };
    let level = if low_memory {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
    } else {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
    };
    if unsafe { webview19.SetMemoryUsageTargetLevel(level).is_ok() } {
        MemoryTargetOutcome::Applied
    } else {
        MemoryTargetOutcome::Failed
    }
}

fn sync_webview_memory_target(
    webview: &WebView,
    state: &mut WebViewAppliedState,
    want_low_memory: bool,
) {
    #[cfg(windows)]
    {
        if state.low_memory_unsupported
            || !should_apply_memory_target(state.low_memory, want_low_memory)
        {
            return;
        }
        match apply_webview_memory_target(webview, want_low_memory) {
            MemoryTargetOutcome::Applied => state.low_memory = Some(want_low_memory),
            MemoryTargetOutcome::Unsupported => state.low_memory_unsupported = true,
            MemoryTargetOutcome::Failed => {}
        }
    }
    #[cfg(not(windows))]
    let _ = (webview, state, want_low_memory);
}

const MAX_PENDING_AUDIO_SIGNALS: usize = 128;

fn enqueue_audio_signal(
    queue: &Arc<Mutex<Vec<(u32, bool, bool)>>>,
    tab_id: u32,
    audible: bool,
    is_native: bool,
) {
    if let Ok(mut q) = queue.lock() {
        if let Some(existing) = q
            .iter_mut()
            .find(|(id, _, native)| *id == tab_id && *native == is_native)
        {
            existing.1 = audible;
            return;
        }
        if q.len() < MAX_PENDING_AUDIO_SIGNALS {
            q.push((tab_id, audible, is_native));
        }
    }
}

fn clear_pending_dom_audio_for_tab(queue: &Arc<Mutex<Vec<(u32, bool, bool)>>>, tab_id: u32) {
    if let Ok(mut q) = queue.lock() {
        q.retain(|&(id, _, is_native)| id != tab_id || is_native);
    }
}

fn should_apply_audio_signal(native_audio_supported: bool, is_native: bool) -> bool {
    is_native || !native_audio_supported
}

#[cfg(any(windows, test))]
fn js_set_dom_audio_enabled_script(enabled: bool) -> &'static str {
    if enabled {
        "(function(){if(typeof window.__oxiSetDomAudioEnabled==='function'){window.__oxiSetDomAudioEnabled(true);}})();"
    } else {
        "(function(){if(typeof window.__oxiSetDomAudioEnabled==='function'){window.__oxiSetDomAudioEnabled(false);}})();"
    }
}

fn js_mute_tab_script(muted: bool) -> String {
    let muted_js = if muted { "true" } else { "false" };
    format!(
        r#"(function(muted){{var key='__oxiMutedMedia';var set=document[key];if(!set){{set=new WeakSet();try{{Object.defineProperty(document,key,{{value:set,configurable:false,enumerable:false}});}}catch(_){{document[key]=set;}}}}var flag='__oxiTabMuted';try{{if(!Object.prototype.hasOwnProperty.call(document,flag)){{Object.defineProperty(document,flag,{{value:muted,writable:true,configurable:false,enumerable:false}});}}else{{document[flag]=muted;}}}}catch(_){{}}function visit(root){{var els=root&&root.querySelectorAll?root.querySelectorAll('audio,video'):[];for(var i=0;i<els.length;i++){{var el=els[i];try{{if(muted){{if(!el.muted){{el.muted=true;set.add(el);}}}}else if(set.has(el)){{el.muted=false;set.delete(el);}}}}catch(_){{}}}}var all=root&&root.querySelectorAll?root.querySelectorAll('*'):[];for(var j=0;j<all.length;j++){{if(all[j].shadowRoot)visit(all[j].shadowRoot);}}}}visit(document);}})({muted_js});"#
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupTargetKind {
    DataUrl,
    HttpUrl,
    Html,
    Other,
}

impl StartupTargetKind {
    fn from_navigation_target(target: &NavigationTarget) -> Self {
        match target {
            NavigationTarget::Html { .. } => Self::Html,
            NavigationTarget::Url(url) => {
                let lower = url.trim().to_ascii_lowercase();
                if lower.starts_with("data:") {
                    Self::DataUrl
                } else if lower.starts_with("http://") || lower.starts_with("https://") {
                    Self::HttpUrl
                } else {
                    Self::Other
                }
            }
        }
    }

    fn matches_loaded_url(self, loaded_url: &str) -> bool {
        let lower = loaded_url.trim().to_ascii_lowercase();
        match self {
            Self::DataUrl => lower.starts_with("data:"),
            Self::HttpUrl => lower.starts_with("http://") || lower.starts_with("https://"),
            Self::Html => lower == "about:blank" || lower.starts_with("data:"),
            Self::Other => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupTrackerPhase {
    Building,
    Active { native_nav_completed_active: bool },
    Closed,
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StartupNavTokens {
    nav_starting_token: Option<i64>,
    nav_completed_token: i64,
}

#[derive(Debug, Clone)]
struct StartupPageLoadTracker {
    tab_id: u32,
    instance_id: u64,
    env_generation: u64,
    target_kind: StartupTargetKind,
    phase: StartupTrackerPhase,
    pending_during_build_ms: Option<u64>,
    #[cfg(any(windows, test))]
    started_nav_is_data: HashMap<u64, bool>,
}

impl StartupPageLoadTracker {
    fn new(
        tab_id: u32,
        instance_id: u64,
        env_generation: u64,
        target_kind: StartupTargetKind,
    ) -> Self {
        Self {
            tab_id,
            instance_id,
            env_generation,
            target_kind,
            phase: StartupTrackerPhase::Building,
            pending_during_build_ms: None,
            #[cfg(any(windows, test))]
            started_nav_is_data: HashMap::new(),
        }
    }

    fn matches_identity(&self, tab_id: u32, instance_id: u64, env_generation: u64) -> bool {
        self.tab_id == tab_id
            && self.instance_id == instance_id
            && self.env_generation == env_generation
    }

    #[cfg(any(windows, test))]
    fn on_native_navigation_starting(&mut self, nav_id: u64, uri: &str) {
        if self.phase == StartupTrackerPhase::Closed || nav_id == 0 {
            return;
        }
        if self.started_nav_is_data.len() >= 16 {
            self.started_nav_is_data.clear();
        }
        let is_data = uri.trim().to_ascii_lowercase().starts_with("data:");
        self.started_nav_is_data.insert(nav_id, is_data);
    }

    fn on_wry_page_load_finished(&mut self, loaded_url: &str, elapsed_ms: u64) -> Option<u64> {
        if !self.target_kind.matches_loaded_url(loaded_url) {
            return None;
        }
        match self.phase {
            StartupTrackerPhase::Building => {
                if self.pending_during_build_ms.is_none() {
                    self.pending_during_build_ms = Some(elapsed_ms);
                }
                None
            }
            StartupTrackerPhase::Active {
                native_nav_completed_active: false,
            } => {
                self.phase = StartupTrackerPhase::Closed;
                #[cfg(any(windows, test))]
                self.started_nav_is_data.clear();
                Some(elapsed_ms)
            }
            StartupTrackerPhase::Active {
                native_nav_completed_active: true,
            }
            | StartupTrackerPhase::Closed => None,
        }
    }

    #[cfg(test)]
    fn on_native_navigation_completed(
        &mut self,
        loaded_url: &str,
        is_success: bool,
        is_canceled: bool,
        elapsed_ms: u64,
    ) -> Option<u64> {
        self.on_native_navigation_completed_with_id(None, loaded_url, is_success, is_canceled, elapsed_ms)
    }

    #[cfg(any(windows, test))]
    fn on_native_navigation_completed_with_id(
        &mut self,
        nav_id: Option<u64>,
        loaded_url: &str,
        is_success: bool,
        is_canceled: bool,
        elapsed_ms: u64,
    ) -> Option<u64> {
        let started_is_data = nav_id
            .and_then(|id| self.started_nav_is_data.remove(&id))
            .unwrap_or(false);
        match self.phase {
            StartupTrackerPhase::Active { .. } => {
                if !is_success {
                    if !is_canceled {
                        self.phase = StartupTrackerPhase::Closed;
                        self.started_nav_is_data.clear();
                    }
                    return None;
                }
                // WebView2, data: URL navigasyonlarında ICoreWebView2::Source() olarak boş dizge ("")
                // döndürebilir; bu nedenle boş Source yalnızca aynı NavigationId için NavigationStarting
                // olayında data: görüldüğünde DataUrl hedefiyle eşleştirilir.
                let matched = if !loaded_url.trim().is_empty() {
                    self.target_kind.matches_loaded_url(loaded_url)
                } else {
                    self.target_kind == StartupTargetKind::DataUrl && started_is_data
                };
                if !matched {
                    return None;
                }
                self.phase = StartupTrackerPhase::Closed;
                self.started_nav_is_data.clear();
                Some(elapsed_ms)
            }
            StartupTrackerPhase::Building | StartupTrackerPhase::Closed => None,
        }
    }

    fn activate(&mut self, native_nav_completed_active: bool) -> Option<u64> {
        if self.phase != StartupTrackerPhase::Building {
            return None;
        }
        if let Some(buffered_ms) = self.pending_during_build_ms.take() {
            self.phase = StartupTrackerPhase::Closed;
            #[cfg(any(windows, test))]
            self.started_nav_is_data.clear();
            return Some(buffered_ms);
        }
        self.phase = StartupTrackerPhase::Active {
            native_nav_completed_active,
        };
        None
    }

    fn abort(&mut self) {
        self.phase = StartupTrackerPhase::Closed;
        self.pending_during_build_ms = None;
        #[cfg(any(windows, test))]
        self.started_nav_is_data.clear();
    }
}

fn startup_elapsed_ms(origin: Instant, now: Instant) -> u64 {
    now.saturating_duration_since(origin).as_millis() as u64
}

fn commit_startup_page_ready(
    browser: &Arc<Mutex<Browser>>,
    tab_id: u32,
    instance_id: u64,
    env_generation: u64,
    elapsed_ms: u64,
) {
    let committed = browser
        .lock()
        .ok()
        .map(|mut b| {
            b.startup_metrics
                .record_first_page_ready_at(tab_id, instance_id, env_generation, elapsed_ms)
        })
        .unwrap_or(false);
    if committed {
        log::debug!(
            target: "oxibrowser_bench",
            "view-page-ready id={tab_id} inst={instance_id} env_gen={env_generation} elapsed_ms={elapsed_ms}"
        );
    }
}

fn abort_startup_view_tracking(
    tracker: &Arc<Mutex<StartupPageLoadTracker>>,
    browser: &Arc<Mutex<Browser>>,
    tab_id: u32,
    instance_id: u64,
    env_generation: u64,
) {
    if let Ok(mut guard) = tracker.lock() {
        guard.abort();
    }
    if let Ok(mut b) = browser.lock() {
        b.startup_metrics
            .abort_startup_view(tab_id, instance_id, env_generation);
    }
}

fn record_startup_wry_page_load_finished(
    tracker: &Arc<Mutex<StartupPageLoadTracker>>,
    browser: &Arc<Mutex<Browser>>,
    startup_origin: Instant,
    loaded_url: &str,
    event_at: Instant,
) {
    let elapsed_ms = startup_elapsed_ms(startup_origin, event_at);
    let ready = tracker.lock().ok().and_then(|mut guard| {
        guard
            .on_wry_page_load_finished(loaded_url, elapsed_ms)
            .map(|ms| (guard.tab_id, guard.instance_id, guard.env_generation, ms))
    });
    if let Some((tab_id, instance_id, env_generation, ready_ms)) = ready {
        commit_startup_page_ready(browser, tab_id, instance_id, env_generation, ready_ms);
    }
}

struct CreatedWebView {
    webview: WebView,
    meta: WebViewMeta,
    created_elapsed_ms: u64,
    startup_load_tracker: Option<Arc<Mutex<StartupPageLoadTracker>>>,
    native_nav_completed_active: bool,
    #[cfg(windows)]
    startup_nav_tokens: Option<StartupNavTokens>,
    #[cfg(windows)]
    native_audio_supported: bool,
    #[cfg(windows)]
    native_mute_supported: bool,
}

#[cfg(windows)]
fn install_startup_navigation_handlers(
    webview: &WebView,
    tab_id: u32,
    instance_id: u64,
    env_generation: u64,
    startup_origin: Instant,
    tracker: Arc<Mutex<StartupPageLoadTracker>>,
    browser: Arc<Mutex<Browser>>,
) -> Option<StartupNavTokens> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_WEB_ERROR_STATUS, COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED,
    };
    use webview2_com::{NavigationCompletedEventHandler, NavigationStartingEventHandler};
    use windows::core::{BOOL, PWSTR};
    use wry::WebViewExtWindows;

    let tracker_for_starting = tracker.clone();
    let starting_handler = NavigationStartingEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else {
            return Ok(());
        };
        let mut nav_id = 0_u64;
        if unsafe { args.NavigationId(&mut nav_id) }.is_err() || nav_id == 0 {
            return Ok(());
        }
        let mut raw = PWSTR::null();
        if unsafe { args.Uri(&mut raw) }.is_ok() {
            let uri = webview2_com::take_pwstr(raw);
            if let Ok(mut guard) = tracker_for_starting.lock() {
                guard.on_native_navigation_starting(nav_id, &uri);
            }
        }
        Ok(())
    }));
    let mut starting_token_raw = 0_i64;
    let nav_starting_token =
        unsafe { webview.webview().add_NavigationStarting(&starting_handler, &mut starting_token_raw) }
            .ok()
            .map(|()| starting_token_raw);

    let handler = NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
        let event_at = Instant::now();
        let (Some(sender), Some(args)) = (sender, args) else {
            return Ok(());
        };
        let mut is_success = BOOL::default();
        let success = unsafe { args.IsSuccess(&mut is_success) }.is_ok() && is_success.as_bool();
        let mut error_status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
        let is_canceled = unsafe { args.WebErrorStatus(&mut error_status) }.is_ok()
            && error_status == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED;
        let mut raw_nav_id = 0_u64;
        let nav_id = unsafe { args.NavigationId(&mut raw_nav_id) }
            .ok()
            .map(|()| raw_nav_id)
            .filter(|&id| id != 0);
        let url = if success {
            let mut raw = PWSTR::null();
            if unsafe { sender.Source(&mut raw) }.is_ok() {
                webview2_com::take_pwstr(raw)
            } else {
                return Ok(());
            }
        } else {
            String::new()
        };
        let elapsed_ms = startup_elapsed_ms(startup_origin, event_at);
        let ready_ms = tracker.lock().ok().and_then(|mut guard| {
            guard.on_native_navigation_completed_with_id(
                nav_id,
                &url,
                success,
                is_canceled,
                elapsed_ms,
            )
        });
        if let Some(ready_ms) = ready_ms {
            commit_startup_page_ready(&browser, tab_id, instance_id, env_generation, ready_ms);
        }
        Ok(())
    }));
    let mut completed_token = 0_i64;
    if unsafe { webview.webview().add_NavigationCompleted(&handler, &mut completed_token) }.is_ok() {
        Some(StartupNavTokens {
            nav_starting_token,
            nav_completed_token: completed_token,
        })
    } else {
        if let Some(tok) = nav_starting_token {
            unsafe {
                let _ = webview.webview().remove_NavigationStarting(tok);
            }
        }
        None
    }
}

#[cfg(windows)]
fn remove_startup_navigation_handlers(webview: &WebView, tokens: StartupNavTokens) {
    use wry::WebViewExtWindows;

    unsafe {
        if let Some(tok) = tokens.nav_starting_token {
            let _ = webview.webview().remove_NavigationStarting(tok);
        }
        let _ = webview.webview().remove_NavigationCompleted(tokens.nav_completed_token);
    }
}

#[cfg(windows)]
fn query_webview_browser_process_id(webview: &WebView) -> Option<u32> {
    use wry::WebViewExtWindows;

    let mut pid = 0_u32;
    unsafe { webview.webview().BrowserProcessId(&mut pid) }
        .ok()
        .filter(|_| pid != 0)
        .map(|_| pid)
}

#[cfg(windows)]
fn install_process_failed_handler(
    webview: &WebView,
    tab_id: u32,
    instance_id: u64,
    env_generation: u64,
    browser_process_id: Option<u32>,
    proxy: winit::event_loop::EventLoopProxy<AppEvent>,
) -> Option<i64> {
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_PROCESS_FAILED_KIND;
    use webview2_com::ProcessFailedEventHandler;
    use wry::WebViewExtWindows;

    let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else {
            return Ok(());
        };
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(-1);
        if unsafe { args.ProcessFailedKind(&mut kind) }.is_ok()
            && is_browser_process_exited_kind(kind.0)
        {
            let _ = proxy.send_event(AppEvent::WebViewBrowserProcessExited {
                tab_id,
                instance_id,
                env_generation,
                browser_process_id,
            });
        }
        Ok(())
    }));
    let mut token = 0_i64;
    unsafe { webview.webview().add_ProcessFailed(&handler, &mut token) }
        .ok()
        .map(|()| token)
}

#[cfg(windows)]
fn remove_process_failed_handler(webview: &WebView, token: i64) -> bool {
    use wry::WebViewExtWindows;

    unsafe { webview.webview().remove_ProcessFailed(token) }.is_ok()
}

#[cfg(windows)]
fn install_native_audio_and_mute(
    webview: &WebView,
    tab_id: u32,
    initial_muted: bool,
    audio_queue: Arc<Mutex<Vec<(u32, bool, bool)>>>,
) -> (bool, bool) {
    use webview2_com::IsDocumentPlayingAudioChangedEventHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows::core::{Interface, BOOL};
    use wry::WebViewExtWindows;

    let Ok(webview8) = webview.webview().cast::<ICoreWebView2_8>() else {
        return (false, false);
    };
    let native_mute_supported = if initial_muted {
        unsafe { webview8.SetIsMuted(true) }.is_ok()
    } else {
        let mut muted = BOOL::default();
        unsafe { webview8.IsMuted(&mut muted) }.is_ok()
    };

    let mut token = 0_i64;
    let queue_cb = audio_queue.clone();
    let handler =
        IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |sender, _| {
            let Some(sender) = sender else {
                return Ok(());
            };
            let Ok(wv8) = sender.cast::<ICoreWebView2_8>() else {
                return Ok(());
            };
            let mut playing = BOOL::default();
            if unsafe { wv8.IsDocumentPlayingAudio(&mut playing) }.is_ok() {
                enqueue_audio_signal(&queue_cb, tab_id, playing.as_bool(), true);
            }
            Ok(())
        }));
    let native_audio_supported =
        unsafe { webview8.add_IsDocumentPlayingAudioChanged(&handler, &mut token) }.is_ok();
    if native_audio_supported {
        let mut playing = BOOL::default();
        if unsafe { webview8.IsDocumentPlayingAudio(&mut playing) }.is_ok() {
            enqueue_audio_signal(&audio_queue, tab_id, playing.as_bool(), true);
        }
    }
    (native_audio_supported, native_mute_supported)
}

#[cfg(windows)]
fn set_webview_native_muted(webview: &WebView, muted: bool) -> bool {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows::core::Interface;
    use wry::WebViewExtWindows;

    let Ok(webview8) = webview.webview().cast::<ICoreWebView2_8>() else {
        return false;
    };
    unsafe { webview8.SetIsMuted(muted) }.is_ok()
}

#[cfg(windows)]
fn query_webview_native_playing_audio(webview: &WebView) -> Option<bool> {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows::core::{Interface, BOOL};
    use wry::WebViewExtWindows;

    let webview8 = webview.webview().cast::<ICoreWebView2_8>().ok()?;
    let mut playing = BOOL::default();
    unsafe { webview8.IsDocumentPlayingAudio(&mut playing) }.ok()?;
    Some(playing.as_bool())
}

#[cfg(windows)]
fn simplify_windows_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    if let Some(raw) = path.to_str() {
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            let bytes = stripped.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && bytes[2] == b'\\'
            {
                return std::borrow::Cow::Owned(PathBuf::from(stripped));
            }
        }
    }
    std::borrow::Cow::Borrowed(path)
}

#[cfg(windows)]
fn map_webview2_interrupt_reason(
    reason: webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON,
) -> DownloadInterruptReason {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    match reason {
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE => DownloadInterruptReason::None,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_FAILED => DownloadInterruptReason::FileFailed,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_ACCESS_DENIED => {
            DownloadInterruptReason::FileAccessDenied
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE => DownloadInterruptReason::FileNoSpace,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NAME_TOO_LONG => {
            DownloadInterruptReason::FileNameTooLong
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_LARGE => {
            DownloadInterruptReason::FileTooLarge
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS => {
            DownloadInterruptReason::FileMalicious
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TRANSIENT_ERROR => {
            DownloadInterruptReason::FileTransientError
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY => {
            DownloadInterruptReason::FileBlockedByPolicy
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED => {
            DownloadInterruptReason::FileSecurityCheckFailed
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_SHORT => {
            DownloadInterruptReason::FileTooShort
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_HASH_MISMATCH => {
            DownloadInterruptReason::FileHashMismatch
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED => {
            DownloadInterruptReason::NetworkFailed
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_TIMEOUT => {
            DownloadInterruptReason::NetworkTimeout
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED => {
            DownloadInterruptReason::NetworkDisconnected
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_SERVER_DOWN => {
            DownloadInterruptReason::NetworkServerDown
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_INVALID_REQUEST => {
            DownloadInterruptReason::NetworkInvalidRequest
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FAILED => DownloadInterruptReason::ServerFailed,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_NO_RANGE => {
            DownloadInterruptReason::ServerNoRange
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_BAD_CONTENT => {
            DownloadInterruptReason::ServerBadContent
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNAUTHORIZED => {
            DownloadInterruptReason::ServerUnauthorized
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CERTIFICATE_PROBLEM => {
            DownloadInterruptReason::ServerCertificateProblem
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN => {
            DownloadInterruptReason::ServerForbidden
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNEXPECTED_RESPONSE => {
            DownloadInterruptReason::ServerUnexpectedResponse
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CONTENT_LENGTH_MISMATCH => {
            DownloadInterruptReason::ServerContentLengthMismatch
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CROSS_ORIGIN_REDIRECT => {
            DownloadInterruptReason::ServerCrossOriginRedirect
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => {
            DownloadInterruptReason::UserCanceled
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN => {
            DownloadInterruptReason::UserShutdown
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => DownloadInterruptReason::UserPaused,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_DOWNLOAD_PROCESS_CRASHED => {
            DownloadInterruptReason::DownloadProcessCrashed
        }
        other => DownloadInterruptReason::Unknown(other.0),
    }
}

/// UI iş parçacığına bağlı yerel WebView2 indirme nesnesi kaydı.
/// `Rc<RefCell<_>>` ile tutulur; COM nesneleri iş parçacıkları arasında taşınamaz.
#[cfg(windows)]
struct NativeDownloadEntry {
    uri: String,
    target: PathBuf,
    saw_bytes: bool,
    op_id: u64,
    tab_id: u32,
    instance_id: u64,
    env_generation: u64,
    incognito: bool,
    op: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2DownloadOperation,
    bytes_token: Option<i64>,
    state_token: Option<i64>,
    cancel_requested: bool,
}

#[cfg(windows)]
impl NativeDownloadEntry {
    // The registry no longer owns this operation. Cancel may re-enter StateChanged.
    fn cancel_and_detach(self) {
        unsafe { let _ = self.op.Cancel(); }
        self.detach_and_drop();
    }

    fn detach_and_drop(self) {
        unsafe {
            if let Some(tok) = self.bytes_token {
                let _ = self.op.remove_BytesReceivedChanged(tok);
            }
            if let Some(tok) = self.state_token {
                let _ = self.op.remove_StateChanged(tok);
            }
        }
        drop(self.op);
    }
}

#[cfg(windows)]
struct NativeDownloadRegistry {
    ops: HashMap<u64, NativeDownloadEntry>,
}

#[cfg(windows)]
impl NativeDownloadRegistry {
    fn new() -> Self {
        Self {
            ops: HashMap::new(),
        }
    }

    fn insert(&mut self, entry: NativeDownloadEntry) {
        self.ops.insert(entry.op_id, entry);
    }

    fn contains(&self, op_id: u64) -> bool {
        self.ops.contains_key(&op_id)
    }

    fn take(&mut self, op_id: u64) -> Option<NativeDownloadEntry> {
        self.ops.remove(&op_id)
    }

    fn take_for_view(
        &mut self,
        tab_id: u32,
        instance_id: u64,
        env_generation: u64,
    ) -> Vec<NativeDownloadEntry> {
        let matching: Vec<u64> = self
            .ops
            .iter()
            .filter(|(_, e)| {
                e.tab_id == tab_id
                    && e.instance_id == instance_id
                    && e.env_generation == env_generation
            })
            .map(|(&id, _)| id)
            .collect();
        matching
            .into_iter()
            .filter_map(|id| self.ops.remove(&id))
            .collect()
    }

    fn take_all(&mut self) -> Vec<NativeDownloadEntry> {
        self.ops.drain().map(|(_, entry)| entry).collect()
    }
}

#[cfg(windows)]
fn remove_native_download_starting_handler(webview: &WebView, token: i64) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_4;
    use windows::core::Interface;
    use wry::WebViewExtWindows;

    if let Ok(webview4) = webview.webview().cast::<ICoreWebView2_4>() {
        unsafe {
            let _ = webview4.remove_DownloadStarting(token);
        }
    }
}

#[cfg(windows)]
fn read_download_byte_counts(
    op: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2DownloadOperation,
) -> (u64, Option<u64>) {
    let mut raw_received = 0_i64;
    let received = if unsafe { op.BytesReceived(&mut raw_received) }.is_ok() {
        raw_received.max(0) as u64
    } else {
        0
    };
    let mut raw_total = -1_i64;
    let total = if unsafe { op.TotalBytesToReceive(&mut raw_total) }.is_ok() && raw_total > 0 {
        Some(raw_total as u64)
    } else {
        None
    };
    (received, total)
}

#[cfg(windows)]
fn cancel_native_download_op(
    registry: &std::rc::Rc<std::cell::RefCell<NativeDownloadRegistry>>,
    op_id: u64,
) -> Result<bool, ()> {
    // Never hold a RefCell borrow across a COM call (StateChanged may fire re-entrantly).
    let op = {
        let mut reg = registry.borrow_mut();
        let Some(entry) = reg.ops.get_mut(&op_id) else {
            return Err(());
        };
        if entry.incognito {
            return Err(());
        }
        if entry.cancel_requested {
            return Ok(false);
        }
        entry.cancel_requested = true;
        entry.op.clone()
    };
    match unsafe { op.Cancel() } {
        Ok(()) => Ok(true),
        Err(_) => {
            if let Some(entry) = registry.borrow_mut().ops.get_mut(&op_id) {
                entry.cancel_requested = false;
            }
            Err(())
        }
    }
}

#[cfg(windows)]
fn install_native_download_handler(
    webview: &WebView,
    tab_id: u32,
    instance_id: u64,
    env_generation: u64,
    incognito: bool,
    browser_arc: Arc<Mutex<Browser>>,
    registry: std::rc::Rc<std::cell::RefCell<NativeDownloadRegistry>>,
    throttle: std::rc::Rc<std::cell::RefCell<DownloadUiThrottle>>,
    dl_dirty: Arc<std::sync::atomic::AtomicBool>,
    dl_proxy: winit::event_loop::EventLoopProxy<AppEvent>,
) -> Result<i64, String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_4, COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON, COREWEBVIEW2_DOWNLOAD_STATE,
        COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED, COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED,
    };
    use webview2_com::{
        BytesReceivedChangedEventHandler, DownloadStartingEventHandler, StateChangedEventHandler,
    };
    use windows::core::{Interface, HSTRING, PWSTR};
    use wry::WebViewExtWindows;

    let webview4 = webview
        .webview()
        .cast::<ICoreWebView2_4>()
        .map_err(|e| format!("ICoreWebView2_4 alınamadı: {e}"))?;

    let starting_handler = DownloadStartingEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else {
            return Ok(());
        };
        let op = unsafe { args.DownloadOperation() }?;
        let uri = {
            let mut raw = PWSTR::null();
            unsafe { op.Uri(&mut raw) }?;
            webview2_com::take_pwstr(raw)
        };
        if let Some(ext_id) = crate::extensions::extract_cws_extension_id_from_download_url(&uri) {
            // Only the store listing and the internal installer may initiate installs.
            // A redirected download from an unrelated site is not user consent.
            log::debug!("WebView CRX indirmesi durduruldu: {ext_id}");
            unsafe {
                let _ = args.SetCancel(true);
            }
            return Ok(());
        }
        let suggested = {
            let mut raw = PWSTR::null();
            if unsafe { args.ResultFilePath(&mut raw) }.is_ok() {
                PathBuf::from(webview2_com::take_pwstr(raw))
            } else {
                PathBuf::new()
            }
        };
        // WebView2 can replace the COM wrapper during a transport retry without
        // completing the old wrapper. Never merge by URL or filename alone.
        // Only stop a unique same-view restart after a verified counter reset.
        let candidates: Vec<_> = registry.borrow().ops.values()
            .filter(|e| e.tab_id == tab_id && e.instance_id == instance_id
                && e.env_generation == env_generation && e.uri == uri
                && e.saw_bytes && !e.cancel_requested)
            .map(|e| (e.op_id, e.op.clone(), e.target.clone())).collect();
        let (_, total) = read_download_byte_counts(&op);
        let mut resets = candidates.into_iter().filter(|(_, old, target)| {
            let mut bytes = -1;
            unsafe { old.BytesReceived(&mut bytes) }.is_ok() && bytes == 0
                && read_download_byte_counts(old).1 == total
                && matches!(target.try_exists(), Ok(false))
        });
        if let (Some((id, _, _)), None) = (resets.next(), resets.next()) {
            // The original HTTP method is unknown. Do not accept a replacement
            // download or leave the superseded operation in progress.
            let old = registry.borrow_mut().take(id);
            if let Some(entry) = old {
                entry.detach_and_drop();
                let canceled = unsafe { args.SetCancel(true) };
                let changed = browser_arc.lock().ok().is_some_and(|mut browser| {
                    browser.record_native_download_finished(
                        id, None, false, DownloadInterruptReason::Interrupted, None, total,
                    )
                });
                if changed {
                    throttle.borrow_mut().record_immediate(id, Instant::now());
                    let _ = dl_proxy.send_event(AppEvent::DownloadsLiveUpdated);
                }
                return canceled;
            }
        }
        let started = {
            let Ok(mut browser) = browser_arc.lock() else {
                unsafe {
                    let _ = args.SetCancel(true);
                }
                return Ok(());
            };
            let downloads_dir = browser.effective_download_dir();
            let target = browser.available_download_path(download_target_for_url(
                &uri,
                &suggested,
                &downloads_dir,
            ));
            browser
                .record_native_download_started(tab_id, uri.clone(), target.clone())
                .map(|op_id| (op_id, target))
        };
        let Some((op_id, target)) = started else {
            unsafe {
                let _ = args.SetCancel(true);
            }
            return Ok(());
        };

        let mut bytes_token_raw = 0_i64;
        let bytes_token = {
            let reg_b = registry.clone();
            let browser_b = browser_arc.clone();
            let throttle_b = throttle.clone();
            let proxy_b = dl_proxy.clone();
            let bytes_handler =
                BytesReceivedChangedEventHandler::create(Box::new(move |sender, _| {
                    let Some(op_ref) = sender else {
                        return Ok(());
                    };
                    if !reg_b.borrow().contains(op_id) {
                        return Ok(());
                    }
                    let (received, total) = read_download_byte_counts(&op_ref);
                    if received > 0 {
                        if let Some(entry) = reg_b.borrow_mut().ops.get_mut(&op_id) {
                            entry.saw_bytes = true;
                        }
                    }
                    if incognito {
                        return Ok(());
                    }
                    let now = Instant::now();
                    let changed = browser_b
                        .lock()
                        .ok()
                        .is_some_and(|mut b| {
                            b.update_native_download_progress(op_id, received, total, now)
                        });
                    if changed && throttle_b.borrow_mut().record_progress(op_id, now) {
                        let _ = proxy_b.send_event(AppEvent::DownloadsLiveUpdated);
                    }
                    Ok(())
                }));
            unsafe { op.add_BytesReceivedChanged(&bytes_handler, &mut bytes_token_raw) }
                .ok()
                .map(|()| bytes_token_raw)
        };

        let reg_s = registry.clone();
        let browser_s = browser_arc.clone();
        let throttle_s = throttle.clone();
        let proxy_s = dl_proxy.clone();
        let state_handler = StateChangedEventHandler::create(Box::new(move |sender, _| {
            let Some(op_ref) = sender else {
                return Ok(());
            };
            let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
            if unsafe { op_ref.State(&mut state) }.is_err() {
                return Ok(());
            }
            if state != COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED
                && state != COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED
            {
                return Ok(());
            }
            let success = state == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED;
            let interrupt_reason = if success {
                DownloadInterruptReason::None
            } else {
                let mut raw_reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
                if unsafe { op_ref.InterruptReason(&mut raw_reason) }.is_ok() {
                    map_webview2_interrupt_reason(raw_reason)
                } else {
                    DownloadInterruptReason::Unknown(-1)
                }
            };
            let result_path = if success {
                let mut raw = PWSTR::null();
                if unsafe { op_ref.ResultFilePath(&mut raw) }.is_ok() {
                    Some(simplify_windows_path(Path::new(&webview2_com::take_pwstr(raw))).into_owned())
                } else {
                    None
                }
            } else {
                None
            };
            let (received, total) = read_download_byte_counts(&op_ref);
            let entry = reg_s.borrow_mut().take(op_id);
            if let Some(entry) = entry {
                entry.detach_and_drop();
            } else {
                return Ok(());
            }
            let normal_changed = browser_s.lock().ok().is_some_and(|mut b| {
                b.record_native_download_finished(
                    op_id,
                    result_path,
                    success,
                    interrupt_reason,
                    Some(received),
                    total,
                )
            });
            if normal_changed && !incognito {
                throttle_s.borrow_mut().record_immediate(op_id, Instant::now());
                let _ = proxy_s.send_event(AppEvent::DownloadsLiveUpdated);
            }
            Ok(())
        }));
        let mut state_token_raw = 0_i64;
        if unsafe { op.add_StateChanged(&state_handler, &mut state_token_raw) }.is_err() {
            if let Some(tok) = bytes_token {
                unsafe {
                    let _ = op.remove_BytesReceivedChanged(tok);
                }
            }
            if let Ok(mut b) = browser_arc.lock() {
                let _ = b.detach_native_downloads(&[op_id], DownloadInterruptReason::Interrupted);
            }
            unsafe {
                let _ = args.SetCancel(true);
            }
            return Ok(());
        }

        registry.borrow_mut().insert(NativeDownloadEntry {
            uri,
            target: target.clone(),
            saw_bytes: false,
            op_id,
            tab_id,
            instance_id,
            env_generation,
            incognito,
            op: op.clone(),
            bytes_token,
            state_token: Some(state_token_raw),
            cancel_requested: false,
        });

        let simplified = simplify_windows_path(&target);
        let h_path = HSTRING::from(simplified.as_ref());
        if unsafe { args.SetResultFilePath(&h_path) }.is_err()
            || unsafe { args.SetHandled(true) }.is_err()
        {
            if let Some(entry) = registry.borrow_mut().take(op_id) {
                entry.detach_and_drop();
            }
            if let Ok(mut b) = browser_arc.lock() {
                let _ = b.detach_native_downloads(&[op_id], DownloadInterruptReason::Interrupted);
            }
            unsafe {
                let _ = args.SetCancel(true);
            }
            return Ok(());
        }

        if !incognito {
            let (received, total) = read_download_byte_counts(&op);
            if received > 0 || total.is_some() {
                let now = Instant::now();
                if let Ok(mut b) = browser_arc.lock() {
                    let _ = b.update_native_download_progress(op_id, received, total, now);
                }
            }
            throttle.borrow_mut().record_structural(Instant::now());
            dl_dirty.store(true, std::sync::atomic::Ordering::Release);
            let _ = dl_proxy.send_event(AppEvent::DownloadsChanged);
        }
        Ok(())
    }));

    let mut token = 0_i64;
    unsafe { webview4.add_DownloadStarting(&starting_handler, &mut token) }
        .map_err(|e| format!("add_DownloadStarting başarısız: {e}"))?;
    Ok(token)
}

#[cfg(test)]
mod webview_sync_tests {
    use super::*;

    #[test]
    fn bounds_key_canonicalizes_negative_zero_and_tracks_scale() {
        let pos = WebViewBoundsKey::from_logical(0.0, 87.0, 1200.0, 713.0, 1.0);
        let neg = WebViewBoundsKey::from_logical(-0.0, 87.0, 1200.0, 713.0, 1.0);
        let rescaled = WebViewBoundsKey::from_logical(0.0, 87.0, 1200.0, 713.0, 1.5);
        let shifted = WebViewBoundsKey::from_logical(1.0, 87.0, 1200.0, 713.0, 1.0);
        assert_eq!(pos, neg);
        assert_ne!(pos, rescaled);
        assert_ne!(pos, shifted);
    }

    #[test]
    fn plan_skips_redundant_calls_for_unchanged_visible_and_hidden_tabs() {
        let bounds = WebViewBoundsKey::from_logical(0.0, 87.0, 1200.0, 713.0, 1.0);
        let visible_state = WebViewAppliedState {
            visible: Some(true),
            bounds: Some(bounds),
            zoom_percent: Some(100),
            ..WebViewAppliedState::default()
        };
        assert_eq!(
            plan_webview_sync(&visible_state, true, bounds, 100, false),
            WebViewSyncPlan {
                touch_last_active: true,
                apply_bounds: false,
                apply_zoom: false,
                apply_visible: None,
                want_low_memory: false,
            }
        );

        let hidden_state = WebViewAppliedState {
            visible: Some(false),
            bounds: Some(bounds),
            zoom_percent: Some(100),
            ..WebViewAppliedState::default()
        };
        let other_bounds = WebViewBoundsKey::from_logical(0.0, 87.0, 1400.0, 900.0, 1.0);
        assert_eq!(
            plan_webview_sync(&hidden_state, false, other_bounds, 125, false),
            WebViewSyncPlan {
                touch_last_active: false,
                apply_bounds: false,
                apply_zoom: false,
                apply_visible: None,
                want_low_memory: true,
            }
        );
    }

    #[test]
    fn plan_tracks_tab_last_active_on_foreground_and_background_transitions() {
        let cases = [
            (None, true, true),
            (Some(false), true, true),
            (Some(true), true, true),
            (Some(true), false, true),
            (Some(false), false, false),
            (None, false, false),
        ];
        for (prev_visible, next_visible, expected) in cases {
            assert_eq!(
                should_touch_last_active(prev_visible, next_visible),
                expected,
                "prev={prev_visible:?} next={next_visible}"
            );
        }
    }

    #[test]
    fn plan_applies_bounds_and_zoom_when_hidden_or_new_tab_becomes_visible() {
        let old_bounds = WebViewBoundsKey::from_logical(0.0, 87.0, 1200.0, 713.0, 1.0);
        let new_bounds = WebViewBoundsKey::from_logical(220.0, 87.0, 980.0, 713.0, 1.25);

        let fresh = WebViewAppliedState::default();
        assert_eq!(
            plan_webview_sync(&fresh, true, new_bounds, 100, false),
            WebViewSyncPlan {
                touch_last_active: true,
                apply_bounds: true,
                apply_zoom: true,
                apply_visible: Some(true),
                want_low_memory: false,
            }
        );

        let hidden = WebViewAppliedState {
            visible: Some(false),
            bounds: Some(old_bounds),
            zoom_percent: Some(100),
            ..WebViewAppliedState::default()
        };
        assert_eq!(
            plan_webview_sync(&hidden, true, new_bounds, 125, false),
            WebViewSyncPlan {
                touch_last_active: true,
                apply_bounds: true,
                apply_zoom: true,
                apply_visible: Some(true),
                want_low_memory: false,
            }
        );
    }

    #[test]
    fn plan_protects_audible_and_visible_tabs_from_low_memory() {
        assert!(!should_use_low_memory(true, false));
        assert!(!should_use_low_memory(true, true));
        assert!(!should_use_low_memory(false, true));
        assert!(should_use_low_memory(false, false));

        let bounds = WebViewBoundsKey::from_logical(0.0, 87.0, 1200.0, 713.0, 1.0);
        let state = WebViewAppliedState {
            visible: Some(false),
            bounds: Some(bounds),
            zoom_percent: Some(100),
            ..WebViewAppliedState::default()
        };
        assert!(!plan_webview_sync(&state, false, bounds, 100, true).want_low_memory);
        assert!(plan_webview_sync(&state, false, bounds, 100, false).want_low_memory);
    }

    #[test]
    fn should_apply_memory_target_avoids_redundant_and_default_normal_calls() {
        assert!(!should_apply_memory_target(None, false));
        assert!(should_apply_memory_target(None, true));
        assert!(!should_apply_memory_target(Some(true), true));
        assert!(should_apply_memory_target(Some(true), false));
        assert!(!should_apply_memory_target(Some(false), false));
        assert!(should_apply_memory_target(Some(false), true));
    }

    #[test]
    fn should_apply_bounds_skips_hidden_and_unchanged_tabs() {
        let a = WebViewBoundsKey::from_logical(0.0, 87.0, 1200.0, 713.0, 1.0);
        let b = WebViewBoundsKey::from_logical(0.0, 87.0, 1440.0, 813.0, 1.0);
        assert!(should_apply_bounds(None, None, a));
        assert!(should_apply_bounds(Some(true), None, a));
        assert!(!should_apply_bounds(Some(true), Some(a), a));
        assert!(should_apply_bounds(Some(true), Some(a), b));
        assert!(!should_apply_bounds(Some(false), None, b));
        assert!(!should_apply_bounds(Some(false), Some(a), b));
    }

    #[test]
    fn webview_bounds_and_key_matches_webview_bounds_for() {
        let (rect, key) =
            BrowserApp::webview_bounds_and_key_for(2400, 1600, 2.0, CHROME_HEIGHT as f64, 0.0);
        let legacy = BrowserApp::webview_bounds_for(2400, 1600, 2.0, CHROME_HEIGHT as f64, 0.0);
        assert_eq!(rect.position, legacy.position);
        assert_eq!(rect.size, legacy.size);
        assert_eq!(
            key,
            WebViewBoundsKey::from_logical(0.0, CHROME_HEIGHT as f64, 1200.0, 800.0 - CHROME_HEIGHT as f64, 2.0)
        );
    }

    #[test]
    fn split_geometry_only_updates_preserve_hidden_zoom_dpi_selection_and_focus() {
        let mut split = SplitViewState {
            active: true,
            left_tab_id: Some(10),
            right_tab_id: Some(20),
            focused: Some(20),
            ratio: 0.4,
        };
        let updates_1x =
            plan_webview_geometry_updates(&split, Some(20), false, 1200, 800, 1.0, CHROME_HEIGHT, 0.0);
        assert_eq!(updates_1x.len(), 2);
        assert_eq!(updates_1x[0].0, 10);
        assert_eq!(updates_1x[1].0, 20);
        // DPI değişimi farklı WebViewBoundsKey üretir.
        let updates_15x =
            plan_webview_geometry_updates(&split, Some(20), false, 1800, 1200, 1.5, CHROME_HEIGHT, 0.0);
        assert_ne!(updates_1x[0].2, updates_15x[0].2);
        // Gizli veya değişmemiş sekmelere yeniden set_bounds uygulanmaz; zoom/selection korunur.
        assert!(!should_apply_bounds(Some(false), Some(updates_1x[0].2), updates_15x[0].2));
        assert!(!should_apply_bounds(Some(true), Some(updates_1x[0].2), updates_1x[0].2));
        assert!(should_apply_bounds(Some(true), Some(updates_1x[0].2), updates_15x[0].2));
        assert_eq!(split.focused, Some(20));

        // Dar pencerede split fallback tek aktif paneli döndürür, split seçimini bozmaz.
        let narrow =
            plan_webview_geometry_updates(&split, Some(20), false, 180, 600, 1.0, CHROME_HEIGHT, 0.0);
        assert_eq!(narrow.len(), 1);
        assert_eq!(narrow[0].0, 20);
        assert!(split.active);
        assert_eq!(split.focused, Some(20));

        // Tam ekranda top_chrome=0 kullanılır ve 0x0 veya NaN scale için güncelleme üretilmez.
        let fs = plan_webview_geometry_updates(&split, Some(20), true, 1200, 800, 1.0, CHROME_HEIGHT, 0.0);
        assert_eq!(fs.len(), 1);
        assert_eq!(fs[0].2.y_bits, 0.0_f64.to_bits());
        assert!(plan_webview_geometry_updates(&split, Some(20), false, 0, 800, 1.0, CHROME_HEIGHT, 0.0).is_empty());
        assert!(plan_webview_geometry_updates(&split, Some(20), false, 1200, 800, f64::NAN, CHROME_HEIGHT, 0.0).is_empty());

        // Yalnız geometri değişikliklerinde sync_webviews odak çalmaz ve eklenti popup'ını kapatmaz.
        split.set_ratio(0.6);
        assert!(!should_focus_webview_on_sync(None, Some(20), Some(20), true));
        assert!(should_focus_webview_on_sync(Some(true), Some(20), Some(20), true));
        assert!(should_focus_webview_on_sync(None, Some(10), Some(20), true));
        assert!(!should_close_extension_popup_on_sync(false, false, false, false, false));
        assert!(should_close_extension_popup_on_sync(false, false, false, true, false));
        assert!(should_close_extension_popup_on_sync(false, false, false, false, true));
    }

    #[test]
    fn audio_queue_coalesces_per_source_and_clears_stale_dom_events() {
        let queue = Arc::new(Mutex::new(Vec::new()));
        enqueue_audio_signal(&queue, 1, true, false);
        enqueue_audio_signal(&queue, 1, false, false);
        enqueue_audio_signal(&queue, 1, true, true);
        enqueue_audio_signal(&queue, 2, true, false);
        assert_eq!(
            *queue.lock().unwrap(),
            vec![(1, false, false), (1, true, true), (2, true, false)]
        );

        clear_pending_dom_audio_for_tab(&queue, 1);
        assert_eq!(
            *queue.lock().unwrap(),
            vec![(1, true, true), (2, true, false)]
        );

        for id in 10..(10 + MAX_PENDING_AUDIO_SIGNALS as u32 + 20) {
            enqueue_audio_signal(&queue, id, true, false);
        }
        assert_eq!(queue.lock().unwrap().len(), MAX_PENDING_AUDIO_SIGNALS);
        // Var olan kayıt tavan dolu olsa bile güncel değere çekilir.
        enqueue_audio_signal(&queue, 1, false, true);
        assert!(queue.lock().unwrap().contains(&(1, false, true)));
    }

    #[test]
    fn native_audio_takes_precedence_and_js_mute_tracks_browser_muted_elements() {
        assert!(should_apply_audio_signal(true, true));
        assert!(!should_apply_audio_signal(true, false));
        assert!(should_apply_audio_signal(false, false));
        assert!(should_apply_audio_signal(false, true));

        let mute_on = js_mute_tab_script(true);
        let mute_off = js_mute_tab_script(false);
        assert!(mute_on.contains("__oxiMutedMedia"));
        assert!(mute_on.contains("__oxiTabMuted"));
        assert!(mute_on.contains("shadowRoot"));
        assert!(mute_on.contains("})(true);"));
        assert!(mute_off.contains("})(false);"));
        assert!(js_set_dom_audio_enabled_script(false).contains("__oxiSetDomAudioEnabled(false)"));
        assert!(js_set_dom_audio_enabled_script(true).contains("__oxiSetDomAudioEnabled(true)"));
    }

    #[test]
    fn recreated_webview_state_starts_normal_and_restores_low_memory_only_when_hidden() {
        let bounds = WebViewBoundsKey::from_logical(0.0, 87.0, 1200.0, 713.0, 1.0);
        let fresh = WebViewAppliedState::default();
        let wake_plan = plan_webview_sync(&fresh, true, bounds, 100, false);
        assert!(!wake_plan.want_low_memory);
        #[cfg(windows)]
        {
            assert!(!should_apply_memory_target(fresh.low_memory, wake_plan.want_low_memory));
            assert!(!fresh.native_audio_supported);
            assert!(!fresh.native_mute_supported);
        }

        let sleeping_bg = WebViewAppliedState {
            visible: Some(false),
            bounds: Some(bounds),
            zoom_percent: Some(100),
            #[cfg(windows)]
            low_memory: Some(true),
            ..WebViewAppliedState::default()
        };
        let restore_plan = plan_webview_sync(&sleeping_bg, true, bounds, 100, false);
        assert!(!restore_plan.want_low_memory);
        assert_eq!(restore_plan.apply_visible, Some(true));
        #[cfg(windows)]
        assert!(should_apply_memory_target(
            sleeping_bg.low_memory,
            restore_plan.want_low_memory
        ));
    }
}

impl BrowserApp {
    fn clear_chrome_hover(&mut self) {
        self.hovered_toolbar_btn = None;
        self.pressed_toolbar_btn = None;
        self.hovered_tab_index = None;
        self.hovered_close_tab = None;
        self.hovered_new_tab = false;
        self.hovered_mute_tab = None;
        self.hovered_vertical_tab = None;
        self.hovered_vertical_close = None;
        self.hovered_bookmark_url = None;
        self.hovered_autofill_btn = None;
        self.close_hover_alpha = 0.0;
        self.needs_redraw = true;
    }

    fn unregister_all_process_failed_handlers(&mut self) {
        #[cfg(windows)]
        {
            if let Some((tab_id, _inst, _env_gen, tokens)) = self.startup_nav_tokens.take() {
                if let Some(view) = self.webviews.get(&tab_id) {
                    remove_startup_navigation_handlers(view, tokens);
                }
            }
            for (&tab_id, view) in &self.webviews {
                if let Some(meta) = self.webview_meta.get_mut(&tab_id) {
                    if let Some(token) = meta.take_process_failed_token() {
                        let _ = remove_process_failed_handler(view, token);
                    }
                    if let Some(token) = meta.take_download_starting_token() {
                        remove_native_download_starting_handler(view, token);
                    }
                }
            }
            for meta in self.webview_meta.values_mut() {
                let _ = meta.take_process_failed_token();
                let _ = meta.take_download_starting_token();
            }
            let active_ops = self.native_downloads.borrow_mut().take_all();
            for entry in active_ops {
                entry.cancel_and_detach();
            }
        }
        if let Some(tracker) = self.startup_page_ready_tracker.take() {
            if let Ok(mut guard) = tracker.lock() {
                guard.abort();
            }
        }
    }

    fn remove_and_unregister_webview(&mut self, tab_id: u32) -> Option<WebView> {
        self.remove_and_unregister_webview_with_reason(tab_id, DownloadInterruptReason::Interrupted)
    }

    fn remove_and_unregister_webview_with_reason(
        &mut self,
        tab_id: u32,
        #[cfg_attr(not(windows), allow(unused_variables))]
        download_reason: DownloadInterruptReason,
    ) -> Option<WebView> {
        let webview = self.webviews.remove(&tab_id);
        let mut meta = self.webview_meta.remove(&tab_id);
        #[cfg(windows)]
        if let (Some(ref view), Some(ref meta_ref)) = (&webview, &meta) {
            let matches_startup = self.startup_nav_tokens.is_some_and(
                |(s_tab, s_inst, s_env_gen, _)| {
                    s_tab == tab_id
                        && s_inst == meta_ref.instance_id
                        && s_env_gen == meta_ref.env_generation
                },
            );
            if matches_startup {
                if let Some((_, _, _, tokens)) = self.startup_nav_tokens.take() {
                    remove_startup_navigation_handlers(view, tokens);
                }
            }
        }
        if let Some(ref meta_ref) = meta {
            let abort_tracker = self.startup_page_ready_tracker.as_ref().is_some_and(|t| {
                t.lock().ok().is_some_and(|guard| {
                    guard.matches_identity(tab_id, meta_ref.instance_id, meta_ref.env_generation)
                })
            });
            if abort_tracker {
                if let Some(tracker) = self.startup_page_ready_tracker.take() {
                    if let Ok(mut guard) = tracker.lock() {
                        guard.abort();
                    }
                }
            }
        }
        #[cfg(windows)]
        if let Some(ref mut meta_ref) = meta {
            if let Some(ref view) = webview {
                if let Some(token) = meta_ref.take_process_failed_token() {
                    let _ = remove_process_failed_handler(view, token);
                }
                if let Some(token) = meta_ref.take_download_starting_token() {
                    remove_native_download_starting_handler(view, token);
                }
            }
            let detached = self.native_downloads.borrow_mut().take_for_view(
                tab_id,
                meta_ref.instance_id,
                meta_ref.env_generation,
            );
            if !detached.is_empty() {
                let mut normal_op_ids = Vec::new();
                let mut all_op_ids = Vec::with_capacity(detached.len());
                for entry in detached {
                    all_op_ids.push(entry.op_id);
                    if !entry.incognito {
                        normal_op_ids.push(entry.op_id);
                    }
                    entry.cancel_and_detach();
                }
                let updated_ops = self
                    .lock_browser()
                    .detach_native_downloads(&all_op_ids, download_reason);
                if !updated_ops.is_empty() && !self.shutting_down {
                    let now = Instant::now();
                    let mut throttle = self.download_ui_throttle.borrow_mut();
                    let mut notify = false;
                    for op_id in updated_ops {
                        if normal_op_ids.contains(&op_id) {
                            throttle.record_immediate(op_id, now);
                            notify = true;
                        }
                    }
                    drop(throttle);
                    if notify {
                        let _ = self.a11y_proxy.send_event(AppEvent::DownloadsLiveUpdated);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = &mut meta;
        webview
    }

    fn begin_shutdown(&mut self) {
        self.shutting_down = true;
        self.webview_recovery.begin_shutdown();
        if let Ok(mut q) = self.pending_download_cancels.lock() {
            q.clear();
        }
        self.unregister_all_process_failed_handlers();
    }

    fn request_exit(&mut self, event_loop: &ActiveEventLoop) {
        if self.shutting_down {
            event_loop.exit();
            return;
        }
        let result = {
            let mut browser = self.lock_browser();
            browser.persist_session_ui();
            browser.profile.flush()
        };
        if result.is_ok() {
            self.begin_shutdown();
            event_loop.exit();
        } else {
            self.show_profile_error();
        }
    }

    fn show_profile_error(&mut self) {
        if self.shutting_down {
            return;
        }
        self.profile_error_shown = true;
        self.close_menu_popup(false);
        self.close_omnibox_popup();
        self.close_palette_popup(false);
        self.close_quick_panel_popup(false);
        let (id, target) = {
            let mut browser = self.lock_browser();
            let existing = browser.tabs.iter().find(|tab| tab.url == "about:profile-save")
                .map(|tab| tab.id);
            let id = existing.unwrap_or_else(|| browser.new_tab("about:profile-save"));
            browser.switch_to_tab_id(id);
            (id, browser.navigation_target_for_url("about:profile-save"))
        };
        self.sync_webviews();
        if let Some(view) = self.webviews.get(&id) {
            apply_navigation_target(view, target);
        }
        self.request_redraw();
    }

    fn activate_window(&self) {
        if let Some(ref window) = self.window {
            if window.is_minimized().unwrap_or(false) {
                window.set_minimized(false);
            }
            crate::win_focus::focus_parent_window(window);
            window.request_redraw();
        }
    }

    fn current_instance_mailbox_mode(&self) -> InstanceMailboxMode {
        if self.instance_mailbox.is_none() || self.window.is_none() {
            InstanceMailboxMode::Disabled
        } else if self.instance_watcher.is_some() && !self.instance_fallback_mode {
            InstanceMailboxMode::Watching
        } else {
            InstanceMailboxMode::PollingFallback
        }
    }

    fn start_instance_mailbox_watcher(&mut self) {
        let Some(mailbox_dir) = self.instance_mailbox.clone() else {
            return;
        };
        self.stop_instance_watcher();
        // İzleyici açılmadan hemen önce bırakılan mesajlar kaçırılmasın diye ilk taramayı işaretle.
        self.instance_initial_scan_pending = true;
        self.instance_wake_pending = false;
        self.instance_has_more = false;
        let proxy = self.a11y_proxy.clone();
        match crate::instance::MailboxWatcher::start(&mailbox_dir, move || {
            let _ = proxy.send_event(AppEvent::InstanceMailbox);
        }) {
            Ok(watcher) => {
                self.instance_watcher = Some(watcher);
                self.instance_fallback_mode = false;
                self.last_instance_poll = None;
            }
            Err(err) => {
                log::warn!(
                    "Posta kutusu olay izleyicisi başlatılamadı; yoklama (fallback) moduna geçiliyor: {err}"
                );
                self.instance_watcher = None;
                self.instance_fallback_mode = true;
                self.last_instance_poll = None;
                let _ = self.a11y_proxy.send_event(AppEvent::InstanceMailbox);
            }
        }
    }

    fn stop_instance_watcher(&mut self) {
        if let Some(mut watcher) = self.instance_watcher.take() {
            watcher.stop();
        }
        self.instance_initial_scan_pending = false;
        self.instance_wake_pending = false;
        self.instance_has_more = false;
    }

    fn drain_instance_messages(&mut self) {
        let Some(mailbox_dir) = self.instance_mailbox.clone() else {
            return;
        };
        if self
            .instance_watcher
            .as_ref()
            .is_some_and(crate::instance::MailboxWatcher::has_failed)
        {
            log::warn!(
                "Posta kutusu izleyici hata verdi; yoklama (fallback) moduna geçiliyor."
            );
            self.stop_instance_watcher();
            self.instance_fallback_mode = true;
            self.last_instance_poll = None;
            self.instance_wake_pending = true;
        }
        let mode = self.current_instance_mailbox_mode();
        let now_instant = Instant::now();
        if !should_drain_instance_mailbox(
            mode,
            self.instance_initial_scan_pending,
            self.instance_wake_pending,
            self.instance_has_more,
            self.last_instance_poll,
            now_instant,
        ) {
            return;
        }
        // Kayıp uyanma olmaması için tarama öncesinde bayrakları temizle.
        self.instance_initial_scan_pending = false;
        self.instance_wake_pending = false;
        if let Some(ref watcher) = self.instance_watcher {
            watcher.clear_pending();
        }
        self.last_instance_poll = Some(now_instant);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let batch = crate::instance::drain_mailbox_batch(&mailbox_dir, now);
        self.instance_has_more = batch.has_more;
        if self
            .instance_watcher
            .as_ref()
            .is_some_and(crate::instance::MailboxWatcher::has_failed)
        {
            log::warn!(
                "Posta kutusu izleyici tarama sırasında hata verdi; yoklama (fallback) moduna geçiliyor."
            );
            self.stop_instance_watcher();
            self.instance_fallback_mode = true;
            self.last_instance_poll = None;
            self.instance_wake_pending = true;
        }
        if batch.actions.is_empty() {
            return;
        }
        let mut should_activate = false;
        for action in batch.actions {
            match action {
                crate::instance::InstanceAction::Activate => {
                    should_activate = true;
                }
                crate::instance::InstanceAction::OpenUrl { url } => {
                    if let Ok(valid_url) = crate::instance::validate_forwarded_url(&url) {
                        self.create_tab(&valid_url);
                        should_activate = true;
                    }
                }
            }
        }
        if should_activate {
            self.activate_window();
        }
    }

    fn lock_browser(&self) -> std::sync::MutexGuard<'_, Browser> {
        self.ui.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn active_palette(&self) -> ThemePalette {
        let browser = self.lock_browser();
        let mode = browser.profile.data.settings.theme_mode;
        let incognito = browser
            .active_tab()
            .map(|t| t.incognito)
            .unwrap_or(false);
        ThemePalette::resolve(mode, incognito)
    }

    fn apply_themed_window_style_if_changed(&mut self, palette: &ThemePalette) {
        if self.last_applied_dark_mode != Some(palette.is_dark) {
            if let Some(ref window) = self.window {
                crate::win_focus::apply_win11_frameless_style_themed(window, palette.is_dark);
            }
            if let Some(ref popup) = self.menu_window {
                crate::win_focus::apply_win11_frameless_style_themed(popup, palette.is_dark);
            }
            if let Some(ref popup) = self.palette_window {
                crate::win_focus::apply_win11_frameless_style_themed(popup, palette.is_dark);
            }
            if let Some(ref popup) = self.quick_panel_window {
                crate::win_focus::apply_win11_frameless_style_themed(popup, palette.is_dark);
            }
            self.last_applied_dark_mode = Some(palette.is_dark);
        }
    }

    fn current_sidebar_width(&self) -> f32 {
        if self.fullscreen.is_active() {
            return 0.0;
        }
        self.sidebar_anim.value().clamp(0.0, VERTICAL_SIDEBAR_WIDTH)
    }

    fn apply_a11y_tree_update(
        &mut self,
        chrome: &ChromeSnapshot,
        tab_layout: &tab_drag::TabStripLayout,
        logical_width: f32,
        logical_height: f32,
        prepared_tabs: Option<Vec<crate::a11y::A11yTabSnapshot>>,
    ) {
        if self.fullscreen.is_active() {
            return;
        }
        let toolbar_y = TAB_STRIP_HEIGHT as f64;
        let nav_layout = toolbar_layout_for_media(
            logical_width,
            chrome.toolbar_extensions.len(),
            chrome.toolbar_pins,
            chrome.has_media,
        );
        let url_x = nav_layout.url_bar.x as f64;
        let url_w = nav_layout.url_bar.w as f64;
        let top = self.top_chrome_height();
        let width = self.current_sidebar_width();
        let window_title = if chrome.incognito {
            "OxiBrowser — Gizli sekme"
        } else if self.last_window_title.is_empty() {
            "OxiBrowser"
        } else {
            self.last_window_title.as_str()
        };
        let url_value = if chrome.incognito && !chrome.url_bar_focused {
            String::new()
        } else if chrome.url_bar_focused {
            chrome.url_bar_text.clone()
        } else {
            crate::a11y::redact_a11y_secret_text(&chrome.url)
        };
        let url_bounds = (url_x, nav_layout.url_bar.y as f64, url_w, nav_layout.url_bar.h as f64);
        let back_bounds = nav_layout.back.to_f64_tuple();
        let forward_bounds = nav_layout.forward.to_f64_tuple();
        let reload_bounds = nav_layout.refresh.to_f64_tuple();
        let home_bounds = nav_layout
            .home
            .map(navbar::NavRect::to_f64_tuple)
            .unwrap_or((0.0, 0.0, 0.0, 0.0));
        let new_tab_bounds = if chrome.vertical_tabs {
            (6.0, (top + 6.0) as f64, (width - 12.0).max(0.0) as f64, 30.0)
        } else {
            (
                tab_layout.plus_x as f64,
                8.0,
                tab_drag::NEW_TAB_BTN_SIZE as f64,
                tab_drag::NEW_TAB_BTN_SIZE as f64,
            )
        };
        let menu_bounds = nav_layout.menu.to_f64_tuple();
        let tablist_bounds = if chrome.vertical_tabs {
            (
                0.0,
                (top + 42.0) as f64,
                width as f64,
                (logical_height - top - 42.0).max(0.0) as f64,
            )
        } else {
            (
                tab_layout.viewport_left as f64,
                0.0,
                (tab_layout.viewport_right - tab_layout.viewport_left).max(0.0) as f64,
                toolbar_y,
            )
        };
        let tab_scroll = build_horizontal_a11y_scroll_controls(chrome.vertical_tabs, tab_layout);
        let focused_hit = self.focused_toolbar_btn;
        let toolbar_controls = Self::build_a11y_toolbar_controls(chrome, &nav_layout, focused_hit);
        let focused_node_id = focused_hit
            .and_then(ChromeHit::a11y_node_id)
            .filter(|&id| {
                toolbar_controls.iter().any(|c| {
                    c.id == id
                        && c.enabled
                        && c.bounds.2.is_finite()
                        && c.bounds.3.is_finite()
                        && c.bounds.2 > 0.0
                        && c.bounds.3 > 0.0
                })
            });
        let layer = ChromeLayerLayout::compute(
            chrome.bookmarks_bar_open,
            self.menu_open,
            self.omnibox_suggestions.len(),
            self.find_bar.open,
            self.active_autofill_banner.is_some(),
        );
        let find_bar_a11y = if self.find_bar.open {
            let r = find_bar::FindBarRects::compute(logical_width, layer.find_bar_y);
            crate::a11y::FindBarA11yState {
                open: true,
                query: self.find_bar.query().to_string(),
                status_label: self.find_bar.status_label(),
                total_matches: self.find_bar.total_matches,
                focused_hit: (self.focus_target == FocusTarget::FindBar)
                    .then_some(self.find_bar_focused_hit.unwrap_or(FindBarHit::Input)),
                bar_bounds: (r.bar_x as f64, r.bar_y as f64, r.bar_w as f64, r.bar_h as f64),
                input_bounds: (
                    r.input_x as f64,
                    r.input_y as f64,
                    r.input_w as f64,
                    r.input_h as f64,
                ),
                prev_bounds: (r.prev_x as f64, r.prev_y as f64, r.prev_w as f64, r.prev_h as f64),
                next_bounds: (r.next_x as f64, r.next_y as f64, r.next_w as f64, r.next_h as f64),
                close_bounds: (
                    r.close_x as f64,
                    r.close_y as f64,
                    r.close_w as f64,
                    r.close_h as f64,
                ),
            }
        } else {
            crate::a11y::FindBarA11yState::default()
        };
        let bookmarks_bar_a11y = if chrome.bookmarks_bar_open {
            let chips = self
                .bookmarks_bar_cache
                .as_ref()
                .map(|c| c.3.chips.clone())
                .unwrap_or_default();
            crate::a11y::BookmarksBarA11yState {
                open: true,
                bar_bounds: (
                    0.0,
                    layer.bookmarks_bar_y as f64,
                    logical_width as f64,
                    BOOKMARKS_BAR_HEIGHT as f64,
                ),
                chips,
                focused_url: self.focused_bookmark_url.clone(),
            }
        } else {
            crate::a11y::BookmarksBarA11yState::default()
        };
        let omnibox_a11y = if self.omnibox_popup_open && !self.omnibox_suggestions.is_empty() {
            let list_w = nav_layout.url_bar.w.max(200.0) as f64;
            let list_h = omnibox::omnibox_height(self.omnibox_suggestions.len()) as f64;
            let (omni_x, omni_y) = match (&self.window, &self.omnibox_window) {
                (Some(main_w), Some(omni_w)) => {
                    match (main_w.inner_position(), omni_w.outer_position()) {
                        (Ok(mp), Ok(op))
                            if self.scale_factor.is_finite() && self.scale_factor > 0.0 =>
                        {
                            (
                                (op.x - mp.x) as f64 / self.scale_factor,
                                (op.y - mp.y) as f64 / self.scale_factor,
                            )
                        }
                        _ => (url_x, TAB_STRIP_HEIGHT as f64 + 40.0),
                    }
                }
                _ => (url_x, TAB_STRIP_HEIGHT as f64 + 40.0),
            };
            let items = self
                .omnibox_suggestions
                .iter()
                .enumerate()
                .map(|(idx, s)| crate::a11y::OmniboxA11yItem {
                    kind: s.kind,
                    title: s.title.clone(),
                    url: s.url.clone(),
                    bounds: (
                        omni_x,
                        omni_y + 2.0 + idx as f64 * omnibox::OMNIBOX_ROW_HEIGHT as f64,
                        list_w,
                        omnibox::OMNIBOX_ROW_HEIGHT as f64,
                    ),
                })
                .collect();
            crate::a11y::OmniboxA11yState {
                open: true,
                list_bounds: (omni_x, omni_y, list_w, list_h),
                selected: self.omnibox_selected,
                incognito: chrome.incognito,
                items,
            }
        } else {
            crate::a11y::OmniboxA11yState::default()
        };
        let autofill_banner_a11y = self.active_autofill_banner.as_ref().map(|mode| {
            let rects = crate::autofill_banner::AutofillBannerRects::compute(
                logical_width,
                layer.banner_y,
            );
            let bar_bounds = (
                0.0,
                layer.banner_y as f64,
                logical_width as f64,
                crate::autofill_banner::AUTOFILL_BANNER_HEIGHT as f64,
            );
            let primary_bounds = (
                rects.primary_x as f64,
                rects.primary_y as f64,
                rects.primary_w as f64,
                rects.primary_h as f64,
            );
            let dismiss_bounds = (
                rects.dismiss_x as f64,
                rects.dismiss_y as f64,
                rects.dismiss_w as f64,
                rects.dismiss_h as f64,
            );
            let focused_btn = self.focused_autofill_btn.map(|h| match h {
                crate::autofill_banner::AutofillBannerHit::PrimaryAction => {
                    crate::a11y::AutofillBannerA11yHit::Primary
                }
                crate::autofill_banner::AutofillBannerHit::Dismiss => {
                    crate::a11y::AutofillBannerA11yHit::Dismiss
                }
            });
            match mode {
                crate::autofill_banner::AutofillBannerMode::PromptCredentials {
                    origin,
                    credential_count,
                    ..
                } => crate::a11y::AutofillBannerA11yState {
                    origin: origin.clone(),
                    credential_count: Some(*credential_count),
                    is_unlock_prompt: false,
                    incognito: chrome.incognito,
                    focused_btn,
                    bar_bounds,
                    primary_bounds,
                    dismiss_bounds,
                },
                crate::autofill_banner::AutofillBannerMode::PromptUnlockVault {
                    origin, ..
                } => crate::a11y::AutofillBannerA11yState {
                    origin: origin.clone(),
                    credential_count: None,
                    is_unlock_prompt: true,
                    incognito: chrome.incognito,
                    focused_btn,
                    bar_bounds,
                    primary_bounds,
                    dismiss_bounds,
                },
            }
        });
        let next_extras = crate::a11y::ChromeA11yExtras {
            find_bar: find_bar_a11y,
            bookmarks_bar: bookmarks_bar_a11y,
            omnibox: omnibox_a11y,
            autofill_banner: autofill_banner_a11y,
        };
        let extras_unchanged = {
            let guard = self.a11y_extras.lock().unwrap_or_else(|p| p.into_inner());
            *guard == next_extras
        };
        let existing_tabs = {
            let guard = self.a11y_snapshot.lock().unwrap_or_else(|p| p.into_inner());
            let snap = &guard.snapshot;
            let meta_unchanged = snap.scale == self.scale_factor
                && snap.menu_focused == self.menu_focused
                && snap.window_title == window_title
                && snap.url_value == url_value
                && snap.url_focused == chrome.url_bar_focused
                && snap.url_bounds == url_bounds
                && snap.back_bounds == back_bounds
                && snap.forward_bounds == forward_bounds
                && snap.reload_bounds == reload_bounds
                && snap.home_bounds == home_bounds
                && snap.new_tab_bounds == new_tab_bounds
                && snap.menu_bounds == menu_bounds
                && snap.tablist_bounds == tablist_bounds
                && guard.tab_scroll == tab_scroll
                && guard.toolbar_controls == toolbar_controls
                && guard.focused_node_id == focused_node_id;
            if meta_unchanged && extras_unchanged && prepared_tabs.is_none() {
                return;
            }
            if prepared_tabs.is_none() {
                Some(snap.tabs.clone())
            } else {
                None
            }
        };
        let tabs = prepared_tabs.or(existing_tabs).unwrap_or_default();
        let next_state = crate::a11y::ChromeA11yState {
            snapshot: crate::a11y::ChromeA11ySnapshot {
                scale: self.scale_factor,
                menu_focused: self.menu_focused,
                window_title: window_title.to_string(),
                url_value,
                url_focused: chrome.url_bar_focused,
                url_bounds,
                tabs,
                back_bounds,
                forward_bounds,
                reload_bounds,
                home_bounds,
                new_tab_bounds,
                menu_bounds,
                tablist_bounds,
            },
            tab_scroll,
            toolbar_controls,
            focused_node_id,
        };
        let (tree, action_map) =
            crate::a11y::build_chrome_a11y_with_map(&next_state, &next_extras);
        self.main_a11y_actions = action_map;
        {
            let mut guard = self.a11y_snapshot.lock().unwrap_or_else(|p| p.into_inner());
            *guard = next_state;
        }
        {
            let mut guard = self.a11y_extras.lock().unwrap_or_else(|p| p.into_inner());
            *guard = next_extras;
        }
        if let Some(ref mut adapter) = self.a11y_adapter {
            adapter.update_if_active(|| tree);
        }
    }

    fn a11y_node_to_chrome_hit(id: u64) -> Option<ChromeHit> {
        use crate::a11y::*;
        if (EXT_ID_BASE..EXT_ID_BASE + EXT_ID_COUNT).contains(&id) {
            return Some(ChromeHit::Extension((id - EXT_ID_BASE) as usize));
        }
        match id {
            BTN_BACK_ID => Some(ChromeHit::Back),
            BTN_FORWARD_ID => Some(ChromeHit::Forward),
            BTN_RELOAD_ID => Some(ChromeHit::Refresh),
            BTN_HOME_ID => Some(ChromeHit::Home),
            BTN_FIND_ID => Some(ChromeHit::FindToggle),
            BTN_SEARCH_ACTION_ID => Some(ChromeHit::SearchAction),
            BTN_BOOKMARK_ID => Some(ChromeHit::Bookmark),
            BTN_QUICK_TAB_SEARCH_ID => Some(ChromeHit::QuickAccess(QuickAction::TabSearch)),
            BTN_QUICK_DOWNLOADS_ID => Some(ChromeHit::QuickAccess(QuickAction::Downloads)),
            BTN_QUICK_SETTINGS_ID => Some(ChromeHit::QuickAccess(QuickAction::Settings)),
            BTN_QUICK_HISTORY_ID => Some(ChromeHit::QuickAccess(QuickAction::History)),
            BTN_MEDIA_ID => Some(ChromeHit::Media),
            BTN_VAULT_ID => Some(ChromeHit::Vault),
            BTN_PROFILE_ID => Some(ChromeHit::Profile),
            BTN_MENU_ID => Some(ChromeHit::Menu),
            _ => None,
        }
    }

    fn is_actionable_a11y_toolbar_control(state: &crate::a11y::ChromeA11yState, id: u64) -> bool {
        state.toolbar_controls.iter().any(|c| {
            c.id == id
                && c.enabled
                && c.bounds.2.is_finite()
                && c.bounds.3.is_finite()
                && c.bounds.2 > 0.0
                && c.bounds.3 > 0.0
        })
    }

    fn is_actionable_a11y_tab_scroll(state: &crate::a11y::ChromeA11yState, id: u64) -> bool {
        let btn = match id {
            crate::a11y::BTN_TAB_SCROLL_LEFT_ID => state.tab_scroll.left,
            crate::a11y::BTN_TAB_SCROLL_RIGHT_ID => state.tab_scroll.right,
            _ => None,
        };
        btn.is_some_and(|b| {
            b.enabled
                && b.bounds.2.is_finite()
                && b.bounds.3.is_finite()
                && b.bounds.2 > 0.0
                && b.bounds.3 > 0.0
        })
    }

    fn build_a11y_toolbar_controls(
        chrome: &ChromeSnapshot,
        nav_layout: &ToolbarLayout,
        focused_hit: Option<ChromeHit>,
    ) -> Vec<crate::a11y::A11yToolbarButton> {
        let make_ctrl = |id: u64,
                         hit: ChromeHit,
                         nav: NavControl,
                         bounds: (f64, f64, f64, f64),
                         enabled: bool,
                         selected: bool| {
            let visible =
                bounds.2.is_finite() && bounds.3.is_finite() && bounds.2 > 0.0 && bounds.3 > 0.0;
            crate::a11y::A11yToolbarButton {
                id,
                label: nav_layout.tooltip_for(nav, chrome.active_download_count, chrome.loading),
                shortcut: ToolbarLayout::shortcut_for(nav, chrome.loading).to_string(),
                bounds,
                enabled,
                focused: focused_hit == Some(hit) && enabled && visible,
                selected,
            }
        };
        let home_bounds = nav_layout
            .home
            .map(navbar::NavRect::to_f64_tuple)
            .unwrap_or((0.0, 0.0, 0.0, 0.0));
        let mut toolbar_controls = vec![
            make_ctrl(
                crate::a11y::BTN_BACK_ID,
                ChromeHit::Back,
                NavControl::Back,
                nav_layout.back.to_f64_tuple(),
                chrome.can_back,
                false,
            ),
            make_ctrl(
                crate::a11y::BTN_FORWARD_ID,
                ChromeHit::Forward,
                NavControl::Forward,
                nav_layout.forward.to_f64_tuple(),
                chrome.can_forward,
                false,
            ),
            make_ctrl(
                crate::a11y::BTN_RELOAD_ID,
                ChromeHit::Refresh,
                NavControl::Refresh,
                nav_layout.refresh.to_f64_tuple(),
                true,
                chrome.loading,
            ),
            make_ctrl(
                crate::a11y::BTN_HOME_ID,
                ChromeHit::Home,
                NavControl::Home,
                home_bounds,
                nav_layout.home.is_some(),
                false,
            ),
        ];
        if let Some(find_rect) = nav_layout.find_toggle {
            toolbar_controls.push(make_ctrl(
                crate::a11y::BTN_FIND_ID,
                ChromeHit::FindToggle,
                NavControl::FindToggle,
                find_rect.to_f64_tuple(),
                true,
                chrome.find_bar_open,
            ));
        }
        if let Some(search_rect) = nav_layout.search_action {
            toolbar_controls.push(make_ctrl(
                crate::a11y::BTN_SEARCH_ACTION_ID,
                ChromeHit::SearchAction,
                NavControl::SearchAction,
                search_rect.to_f64_tuple(),
                true,
                false,
            ));
        }
        if let Some(bm_rect) = nav_layout.bookmark {
            let mut bm_ctrl = make_ctrl(
                crate::a11y::BTN_BOOKMARK_ID,
                ChromeHit::Bookmark,
                NavControl::Bookmark,
                bm_rect.to_f64_tuple(),
                true,
                chrome.bookmarked,
            );
            if chrome.bookmarked {
                bm_ctrl.label = "Yer iminden kaldır · Ctrl+D".to_string();
            }
            toolbar_controls.push(bm_ctrl);
        }
        for &(action, rect) in &nav_layout.quick_actions {
            let hit = ChromeHit::QuickAccess(action);
            if let Some(node_id) = hit.a11y_node_id() {
                let selected = match action {
                    QuickAction::TabSearch => chrome.palette_open,
                    QuickAction::Downloads => {
                        chrome.quick_panel_kind == Some(QuickPanelKind::Downloads)
                            || action
                                .target_url()
                                .is_some_and(|u| navbar::internal_page_matches(&chrome.url, u))
                    }
                    QuickAction::Settings => {
                        chrome.quick_panel_kind == Some(QuickPanelKind::Settings)
                            || action
                                .target_url()
                                .is_some_and(|u| navbar::internal_page_matches(&chrome.url, u))
                    }
                    _ => action
                        .target_url()
                        .is_some_and(|u| navbar::internal_page_matches(&chrome.url, u)),
                };
                toolbar_controls.push(make_ctrl(
                    node_id,
                    hit,
                    NavControl::QuickAccess(action),
                    rect.to_f64_tuple(),
                    true,
                    selected,
                ));
            }
        }
        if let Some(media_rect) = nav_layout.media {
            let mut media_ctrl = make_ctrl(
                crate::a11y::BTN_MEDIA_ID,
                ChromeHit::Media,
                NavControl::Media,
                media_rect.to_f64_tuple(),
                true,
                chrome.quick_panel_kind == Some(QuickPanelKind::Media),
            );
            media_ctrl.label = if chrome.media_pip_active {
                "Medya kontrolleri · PiP açık".to_string()
            } else if chrome.media_playing_count > 1 {
                format!("Medya kontrolleri · {} etkin oynatıcı", chrome.media_playing_count)
            } else {
                "Medya kontrolleri".to_string()
            };
            toolbar_controls.push(media_ctrl);
        }
        for (idx, &rect) in nav_layout.extensions.iter().enumerate() {
            if (idx as u64) >= crate::a11y::EXT_ID_COUNT {
                break;
            }
            let hit = ChromeHit::Extension(idx);
            let mut ext_ctrl = make_ctrl(
                crate::a11y::EXT_ID_BASE + idx as u64,
                hit,
                NavControl::Extension(idx),
                rect.to_f64_tuple(),
                true,
                false,
            );
            if let Some(name) = chrome
                .toolbar_extensions
                .get(idx)
                .map(|e| e.name.trim())
                .filter(|name| !name.is_empty())
            {
                ext_ctrl.label = format!("Uzantı: {name}");
            }
            toolbar_controls.push(ext_ctrl);
        }
        toolbar_controls.push(make_ctrl(
            crate::a11y::BTN_VAULT_ID,
            ChromeHit::Vault,
            NavControl::Vault,
            nav_layout.vault.to_f64_tuple(),
            true,
            navbar::internal_page_matches(&chrome.url, "about:vault"),
        ));
        toolbar_controls.push(make_ctrl(
            crate::a11y::BTN_PROFILE_ID,
            ChromeHit::Profile,
            NavControl::Profile,
            nav_layout.profile.to_f64_tuple(),
            true,
            navbar::internal_page_matches(&chrome.url, "about:account"),
        ));
        toolbar_controls.push(make_ctrl(
            crate::a11y::BTN_MENU_ID,
            ChromeHit::Menu,
            NavControl::Menu,
            nav_layout.menu.to_f64_tuple(),
            true,
            chrome.menu_open,
        ));
        toolbar_controls
    }

    fn scroll_horizontal_tabs(&mut self, delta_steps: isize) {
        let (tab_count, active_idx, vertical_tabs) = {
            let browser = self.lock_browser();
            (
                browser.tabs.len(),
                browser.active_tab,
                browser.profile.data.settings.vertical_tabs,
            )
        };
        if vertical_tabs {
            return;
        }
        let logical_width = self
            .window
            .as_ref()
            .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
            .unwrap_or(self.window_width);
        let tab_layout = horizontal_tab_layout(
            tab_count,
            active_idx,
            logical_width,
            self.tab_scroll_first,
            false,
        );
        if !tab_layout.overflow {
            return;
        }
        let next = tab_layout.scrolled_first(delta_steps);
        if next != self.tab_scroll_first {
            self.tab_scroll_first = next;
            self.tab_scroll_follow_active = false;
            self.request_redraw();
        }
    }

    fn sync_nchittest_geometry(&self) {
        let Some(ref window) = self.window else {
            return;
        };
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        if size.width == 0 || size.height == 0 || !scale.is_finite() || scale <= 0.0 {
            return;
        }
        let logical_w = size.width as f32 / scale;
        let (tab_count, active_idx, vertical_tabs) = {
            let browser = self.lock_browser();
            (
                browser.tabs.len(),
                browser.active_tab,
                browser.profile.data.settings.vertical_tabs,
            )
        };
        let cap_start_x = logical_w - CAPTION_AREA_WIDTH;
        let max_btn = native_max_rect(size.width, scale);
        let mut caption_rects = Vec::new();
        if vertical_tabs {
            let drag_w = (cap_start_x - 8.0).max(0.0);
            if drag_w > 0.0 {
                caption_rects.push(crate::win_focus::NcRect {
                    x: 0,
                    y: 0,
                    w: (drag_w * scale).round() as i32,
                    h: (TAB_STRIP_HEIGHT * scale).round() as i32,
                });
            }
        } else {
            let tab_layout = horizontal_tab_layout(
                tab_count,
                active_idx,
                logical_w,
                self.tab_scroll_first,
                self.tab_scroll_follow_active,
            );
            let drag_start = (tab_layout.plus_x + tab_drag::NEW_TAB_BTN_SIZE + 6.0).max(0.0);
            let drag_end = (cap_start_x - 28.0).max(drag_start);
            if drag_end > drag_start {
                caption_rects.push(crate::win_focus::NcRect {
                    x: (drag_start * scale).round() as i32,
                    y: 0,
                    w: ((drag_end - drag_start) * scale).round() as i32,
                    h: (TAB_STRIP_HEIGHT * scale).round() as i32,
                });
            }
        }

        crate::win_focus::update_win11_nchittest_geometry(crate::win_focus::NcHitGeometry {
            win_w: size.width as i32,
            win_h: size.height as i32,
            resize_border: (RESIZE_BORDER * scale).round() as i32,
            is_maximized: self.is_maximized,
            is_fullscreen: self.fullscreen.is_active(),
            menu_open: self.menu_open
                || self.palette_open
                || self.omnibox_popup_open
                || self.quick_panel_open,
            max_btn,
            caption_rects,
        });
    }

    fn apply_theme_change_side_effects(&mut self, refresh_settings_page: bool) {
        if refresh_settings_page {
            self.refresh_active_internal_page("about:settings");
        }
        let palette = self.active_palette();
        self.apply_themed_window_style_if_changed(&palette);
        self.menu_needs_redraw = self.menu_open;
        self.palette_needs_redraw = self.palette_open;
        self.omnibox_needs_redraw = self.omnibox_popup_open;
        if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Settings) {
            self.refresh_quick_panel_snapshot(QuickPanelKind::Settings, None);
        } else {
            self.quick_panel_needs_redraw = self.quick_panel_open;
        }
        self.request_redraw();
    }

    fn cycle_theme_mode(&mut self) {
        let refresh = {
            let mut browser = self.lock_browser();
            browser.cycle_theme_mode();
            browser
                .active_tab()
                .is_some_and(|t| navbar::internal_page_matches(&t.url, "about:settings"))
        };
        self.apply_theme_change_side_effects(refresh);
    }

    fn set_theme_mode(&mut self, mode: crate::theme::ThemeMode) {
        let refresh = {
            let mut browser = self.lock_browser();
            browser.set_theme_mode(mode);
            browser
                .active_tab()
                .is_some_and(|t| navbar::internal_page_matches(&t.url, "about:settings"))
        };
        self.apply_theme_change_side_effects(refresh);
    }

    fn sync_vertical_tabs_layout(&mut self, next: bool) {
        let from = self.sidebar_anim.value();
        let to = vertical_tabs_target_width(next);
        if (self.sidebar_anim.to - to).abs() > 0.01 {
            self.sidebar_anim = EaseAnim::new(from, to, 0.14);
        }
        if next {
            self.tab_drag = None;
            self.last_tab_drag_scroll = None;
            self.hovered_tab_index = None;
            self.hovered_close_tab = None;
            self.hovered_new_tab = false;
            self.sidebar_scroll_follow_active = true;
        } else {
            self.hovered_vertical_tab = None;
            self.hovered_vertical_close = None;
            self.tab_scroll_follow_active = true;
        }
        self.hovered_mute_tab = None;
        self.sync_nchittest_geometry();
        self.update_webview_bounds();
        self.menu_needs_redraw = self.menu_open;
    }

    fn toggle_ctrl_tab_mru(&mut self) {
        let refresh_settings = {
            let mut browser = self.lock_browser();
            browser.toggle_ctrl_tab_mru();
            if browser.active_tab().is_some_and(|t| t.url == "about:settings") {
                Some((
                    browser.active_tab_id(),
                    browser.navigation_target_for_url("about:settings"),
                ))
            } else {
                None
            }
        };
        if let Some((Some(tab_id), target)) = refresh_settings {
            if let Some(wv) = self.webviews.get(&tab_id) {
                apply_navigation_target(wv, target);
            }
        }
        self.request_redraw();
    }

    fn toggle_vertical_tabs(&mut self) {
        let (next, refresh_settings) = {
            let mut browser = self.lock_browser();
            let next = browser.toggle_vertical_tabs();
            let refresh = if browser.active_tab().is_some_and(|t| t.url == "about:settings") {
                Some((
                    browser.active_tab_id(),
                    browser.navigation_target_for_url("about:settings"),
                ))
            } else {
                None
            };
            (next, refresh)
        };
        if let Some((Some(tab_id), target)) = refresh_settings {
            if let Some(wv) = self.webviews.get(&tab_id) {
                apply_navigation_target(wv, target);
            }
        }
        self.sync_vertical_tabs_layout(next);
        if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Settings) {
            self.refresh_quick_panel_snapshot(QuickPanelKind::Settings, None);
        }
        self.request_redraw();
    }

    fn toggle_pin_active_tab(&mut self) {
        let changed = {
            let mut browser = self.lock_browser();
            if let Some(id) = browser.active_tab_id() {
                let pinned = browser.toggle_pin_tab(id);
                browser.status_message = if pinned {
                    "Sekme sabitlendi.".to_string()
                } else {
                    "Sekme sabitlemesi kaldırıldı.".to_string()
                };
                true
            } else {
                false
            }
        };
        if changed {
            self.tab_drag = None;
            self.last_tab_drag_scroll = None;
            self.tab_scroll_follow_active = true;
            self.sidebar_scroll_follow_active = true;
            self.menu_needs_redraw = self.menu_open;
            self.sync_nchittest_geometry();
            self.request_redraw();
        }
    }

    fn toggle_split_view(&mut self) {
        if self.split_view.active {
            self.split_view.active = false;
            self.split_view.left_tab_id = None;
            self.split_view.right_tab_id = None;
            self.lock_browser().status_message = "Bölünmüş görünüm kapatıldı.".to_string();
        } else {
            let (tabs, active_id) = {
                let b = self.lock_browser();
                (b.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), b.active_tab_id())
            };
            if tabs.len() >= 2 {
                let left = active_id.unwrap_or(tabs[0]);
                let right = tabs
                    .iter()
                    .copied()
                    .find(|&id| id != left)
                    .unwrap_or(tabs[1]);
                self.split_view.active = true;
                self.split_view.left_tab_id = Some(left);
                self.split_view.right_tab_id = Some(right);
                self.lock_browser().status_message = "Bölünmüş görünüm açıldı.".to_string();
            } else {
                self.lock_browser().status_message =
                    "Bölünmüş görünüm için en az 2 sekme gerekli.".to_string();
            }
        }
        self.sync_webviews();
        self.menu_needs_redraw = self.menu_open;
        self.request_redraw();
    }

    fn toggle_group(&mut self, id: u32) {
        self.lock_browser().tab_groups.toggle_collapse(id);
        self.save_groups();
    }

    fn save_groups(&mut self) {
        let groups = {
            let mut browser = self.lock_browser();
            browser.persist_session_ui();
            browser.tab_groups.clone()
        };
        self.tab_groups = groups;
        self.reconcile_palette_after_tab_change();
        self.request_redraw();
    }

    fn group_active_tab(&mut self) {
        self.edit_group(CommandAction::GroupActiveTab);
    }

    fn edit_group(&mut self, action: CommandAction) {
        {
            let mut b = self.lock_browser();
            let Some(tab) = b.active_tab() else { return; };
            let (id, group_id) = (tab.id, tab.group_id);
            match action {
                CommandAction::GroupActiveTab => {
                    if let Some(gid) = group_id {
                        b.tab_groups.toggle_collapse(gid);
                    } else {
                        let color = [TabGroupColor::Blue, TabGroupColor::Teal, TabGroupColor::Amber,
                            TabGroupColor::Rose, TabGroupColor::Purple, TabGroupColor::Slate][id as usize % 6];
                        let gid = b.tab_groups.create_group(color.label_tr(), color);
                        b.tab_mut(id).unwrap().group_id = Some(gid);
                    }
                }
                CommandAction::AssignGroup(gid) => {
                    if gid.is_none_or(|i| b.tab_groups.group(i).is_some()) {
                        b.tab_mut(id).unwrap().group_id = gid;
                    }
                }
                CommandAction::RenameGroup(title) => {
                    if let Some(g) = group_id.and_then(|gid| b.tab_groups.group_mut(gid)) { g.title = title; }
                }
                CommandAction::ColorGroup(color) => {
                    if let Some(g) = group_id.and_then(|gid| b.tab_groups.group_mut(gid)) { g.color = color; }
                }
                _ => return,
            }
            b.status_message = "Sekme grubu güncellendi.".into();
        }
        self.save_groups();
    }

    fn toggle_tab_mute(&mut self, tab_id: u32) {
        let next_muted = {
            let browser = self.lock_browser();
            browser.tab(tab_id).map(|t| !t.muted)
        };
        if let Some(muted) = next_muted {
            self.set_tab_muted(tab_id, muted);
        }
    }

    fn set_tab_muted(&mut self, tab_id: u32, muted: bool) {
        let changed = {
            let mut browser = self.lock_browser();
            if let Some(tab) = browser.tab_mut(tab_id) {
                if tab.muted != muted {
                    tab.muted = muted;
                    true
                } else {
                    false
                }
            } else {
                return;
            }
        };
        if let Some(wv) = self.webviews.get(&tab_id) {
            let mut handled_natively = false;
            #[cfg(windows)]
            {
                let state = self.webview_states.entry(tab_id).or_default();
                if state.native_mute_supported {
                    if set_webview_native_muted(wv, muted) {
                        handled_natively = true;
                    } else {
                        state.native_mute_supported = false;
                    }
                }
            }
            if !handled_natively {
                let script = js_mute_tab_script(muted);
                let _ = wv.evaluate_script(&script);
            }
        }
        if changed {
            if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Media) {
                self.refresh_quick_panel_snapshot(QuickPanelKind::Media, None);
            }
            self.request_redraw();
        }
    }

    fn layer_layout(&self) -> ChromeLayerLayout {
        let bookmarks_bar_open = self
            .lock_browser()
            .profile
            .data
            .settings
            .show_bookmarks_bar;
        ChromeLayerLayout::compute(
            bookmarks_bar_open,
            self.menu_open,
            self.omnibox_suggestions.len(),
            self.find_bar.open,
            self.active_autofill_banner.is_some(),
        )
    }

    fn top_chrome_height(&self) -> f32 {
        self.layer_layout().top_chrome_height
    }

    fn close_omnibox_popup(&mut self) {
        self.omnibox_needs_open = false;
        self.omnibox_needs_redraw = false;
        let was_open = self.omnibox_popup_open || self.omnibox_window.is_some();
        self.omnibox_popup_open = false;
        self.omnibox_surface = None;
        self.omnibox_pixmap = None;
        self.omnibox_window = None;
        if was_open {
            self.sync_nchittest_geometry();
            self.request_redraw();
        }
    }

    fn close_omnibox(&mut self) {
        self.omnibox_suggestions.clear();
        self.omnibox_selected = None;
        self.hovered_omnibox_row = None;
        self.close_omnibox_popup();
    }

    fn update_omnibox_suggestions(&mut self) {
        let query = self.url_input.text.clone();
        let next = {
            let browser = self.ui.lock().unwrap_or_else(|p| p.into_inner());
            self.omnibox_cache.suggest_for_browser(
                &query,
                &browser,
                omnibox::OMNIBOX_MAX_ITEMS,
            )
        };
        let count_changed = next.len() != self.omnibox_suggestions.len();
        self.omnibox_suggestions = next;
        self.omnibox_selected = None;
        self.hovered_omnibox_row = None;
        if self.omnibox_suggestions.is_empty() || self.focus_target != FocusTarget::UrlBar {
            self.close_omnibox_popup();
        } else if self.omnibox_popup_open {
            if count_changed {
                if let Some(ref w) = self.omnibox_window {
                    let h = omnibox::omnibox_height(self.omnibox_suggestions.len());
                    let (ext_count, pins) = {
                        let b = self.lock_browser();
                        (
                            b.profile
                                .data
                                .extensions
                                .iter()
                                .filter(|e| e.enabled)
                                .take(MAX_TOOLBAR_EXTENSIONS)
                                .count(),
                            b.profile.data.settings.toolbar_pins,
                        )
                    };
                    let has_media = self.media_registry.has_toolbar_media();
                    let width_logical =
                        toolbar_layout_for_media(self.window_width, ext_count, pins, has_media)
                            .url_bar
                            .w
                            .max(200.0);
                    let _ = w.request_inner_size(LogicalSize::new(width_logical, h));
                }
            }
            self.omnibox_needs_redraw = true;
        } else {
            self.omnibox_needs_open = true;
        }
        self.request_redraw();
    }

    fn open_omnibox_popup(&mut self, event_loop: &ActiveEventLoop) {
        if self.omnibox_suggestions.is_empty() || self.focus_target != FocusTarget::UrlBar {
            return;
        }
        if self.quick_panel_open {
            self.close_quick_panel_popup(false);
        }
        let Some(main_window) = self.window.clone() else {
            return;
        };
        let scale = main_window.scale_factor();
        let main_pos = main_window
            .inner_position()
            .or_else(|_| main_window.outer_position())
            .unwrap_or(PhysicalPosition::new(100, 50));
        let main_size = main_window.inner_size();
        let logical_w = main_size.width as f64 / scale;
        let (ext_count, pins) = {
            let b = self.lock_browser();
            (
                b.profile
                    .data
                    .extensions
                    .iter()
                    .filter(|e| e.enabled)
                    .take(MAX_TOOLBAR_EXTENSIONS)
                    .count(),
                b.profile.data.settings.toolbar_pins,
            )
        };
        let has_media = self.media_registry.has_toolbar_media();
        let url_rect =
            toolbar_layout_for_media(logical_w as f32, ext_count, pins, has_media).url_bar;
        let popup_w = url_rect.w.max(200.0) as f64;
        let popup_h = omnibox::omnibox_height(self.omnibox_suggestions.len()) as f64;
        let mut x = main_pos.x + (url_rect.x as f64 * scale).round() as i32;
        let mut y = main_pos.y + ((TAB_STRIP_HEIGHT + 40.0) as f64 * scale).round() as i32;
        let popup_w_px = (popup_w * scale).round() as i32;
        let popup_h_px = (popup_h * scale).round() as i32;

        if let Some(monitor) = main_window.current_monitor() {
            let mpos = monitor.position();
            let msize = monitor.size();
            let min_x = mpos.x + 4;
            let max_x = mpos.x + msize.width as i32 - popup_w_px - 4;
            let min_y = mpos.y + 4;
            let max_y = mpos.y + msize.height as i32 - popup_h_px - 4;
            if max_x >= min_x {
                x = x.clamp(min_x, max_x);
            }
            if max_y >= min_y {
                y = y.clamp(min_y, max_y);
            }
        }

        let mut attrs = WindowAttributes::default()
            .with_title("OxiBrowser Omnibox")
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(true)
            .with_active(false)
            .with_inner_size(LogicalSize::new(popup_w, popup_h))
            .with_position(PhysicalPosition::new(x, y));

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
            attrs = attrs
                .with_skip_taskbar(true)
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round);
            if let Some(owner_hwnd) = crate::win_focus::raw_hwnd_isize(&main_window) {
                attrs = attrs.with_owner_window(owner_hwnd);
            }
        }

        let Ok(popup) = event_loop.create_window(attrs) else {
            return;
        };
        apply_noactivate_ex_style(&popup);
        let palette = self.active_palette();
        crate::win_focus::apply_win11_frameless_style_themed(&popup, palette.is_dark);
        let popup = Arc::new(popup);

        let surface = self
            .context
            .as_ref()
            .and_then(|ctx| Surface::new(ctx, popup.clone()).ok())
            .or_else(|| {
                softbuffer::Context::new(popup.clone())
                    .ok()
                    .and_then(|ctx| Surface::new(&ctx, popup.clone()).ok())
            });
        let psize = popup.inner_size();
        let pixmap = Pixmap::new(psize.width.max(1), psize.height.max(1));

        self.omnibox_window = Some(popup.clone());
        self.omnibox_surface = surface;
        self.omnibox_pixmap = pixmap;
        self.omnibox_popup_open = true;
        self.omnibox_cursor_pos = PhysicalPosition::new(-1.0, -1.0);
        self.sync_nchittest_geometry();
        // Odağı her zaman ana pencerede tut -> URL çubuğunda kesintisiz yazma
        crate::win_focus::focus_parent_window(&main_window);
        popup.request_redraw();
        self.request_redraw();
    }

    fn handle_omnibox_window_event(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::RedrawRequested => {
                self.render_omnibox_popup();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.omnibox_cursor_pos = position;
                let (scale, logical_w) = self
                    .omnibox_window
                    .as_ref()
                    .map(|w| {
                        let sc = w.scale_factor() as f32;
                        (sc, w.inner_size().width as f32 / sc)
                    })
                    .unwrap_or((self.scale_factor as f32, 400.0));
                let mx = position.x as f32 / scale;
                let my = position.y as f32 / scale;
                let next_hover = omnibox::hit_test(mx, my, 0.0, logical_w, self.omnibox_suggestions.len());
                if next_hover != self.hovered_omnibox_row {
                    self.hovered_omnibox_row = next_hover;
                    self.omnibox_needs_redraw = true;
                }
                if let Some(ref w) = self.omnibox_window {
                    w.set_cursor(if next_hover.is_some() {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.hovered_omnibox_row.is_some() {
                    self.hovered_omnibox_row = None;
                    self.omnibox_needs_redraw = true;
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let (scale, logical_w) = self
                    .omnibox_window
                    .as_ref()
                    .map(|w| {
                        let sc = w.scale_factor() as f32;
                        (sc, w.inner_size().width as f32 / sc)
                    })
                    .unwrap_or((self.scale_factor as f32, 400.0));
                let mx = self.omnibox_cursor_pos.x as f32 / scale;
                let my = self.omnibox_cursor_pos.y as f32 / scale;
                if let Some(row) = omnibox::hit_test(mx, my, 0.0, logical_w, self.omnibox_suggestions.len()) {
                    if let Some(url) = self.omnibox_suggestions.get(row).map(|s| s.url.clone()) {
                        self.focus_target = FocusTarget::WebPage;
                        self.url_input.anchor = None;
                        self.close_omnibox();
                        self.navigate_active(&url);
                        self.focus_active_webview();
                    }
                }
            }
            WindowEvent::CloseRequested => {
                self.close_omnibox_popup();
            }
            _ => {}
        }
    }

    fn render_omnibox_popup(&mut self) {
        let palette = self.active_palette();
        let Some(ref popup) = self.omnibox_window else {
            return;
        };
        let size = popup.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let scale = popup.scale_factor() as f32;
        let logical_w = width as f32 / scale;

        if self
            .omnibox_pixmap
            .as_ref()
            .map(|p| p.width() != width || p.height() != height)
            .unwrap_or(true)
        {
            self.omnibox_pixmap = Pixmap::new(width, height);
        }
        let Some(ref mut pixmap) = self.omnibox_pixmap else {
            return;
        };
        pixmap.fill(palette.popup_card_bg.to_tiny_skia());
        omnibox::draw_omnibox(
            pixmap,
            width,
            0.0,
            &self.omnibox_suggestions,
            self.omnibox_selected,
            self.hovered_omnibox_row,
            scale,
            logical_w,
            &palette,
        );
        if let Some(ref mut surface) = self.omnibox_surface {
            if let (Some(nz_w), Some(nz_h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
                let _ = surface.resize(nz_w, nz_h);
            }
            if let Ok(mut buffer) = surface.buffer_mut() {
                let buf_w = buffer.width().get() as usize;
                let buf_h = buffer.height().get() as usize;
                let rows = buf_h.min(height as usize);
                blit_pixmap_rows_to_xrgb(pixmap, &mut buffer, buf_w, rows);
                let _ = buffer.present();
            }
        }
    }

    fn next_a11y_generation(&mut self) -> u64 {
        let gen_id = self.a11y_next_generation;
        self.a11y_next_generation = self.a11y_next_generation.saturating_add(1).max(1);
        gen_id
    }

    fn resolve_toolbar_or_fallback_hit(&self, origin: Option<ChromeHit>) -> Option<ChromeHit> {
        let (ext_count, pins) = {
            let browser = self.lock_browser();
            (
                browser
                    .profile
                    .data
                    .extensions
                    .iter()
                    .filter(|e| e.enabled)
                    .take(MAX_TOOLBAR_EXTENSIONS)
                    .count(),
                browser.profile.data.settings.toolbar_pins,
            )
        };
        let logical_w = self
            .window
            .as_ref()
            .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
            .unwrap_or(self.window_width);
        let has_media = self.media_registry.has_toolbar_media();
        let layout = toolbar_layout_for_media(logical_w, ext_count, pins, has_media);
        let origin_visible = origin.is_some_and(|hit| {
            hit.to_nav()
                .is_some_and(|nav| layout.rect_of(nav).is_some())
        });
        let menu_visible = layout.rect_of(NavControl::Menu).is_some();
        match crate::a11y::resolve_restore_focus(origin_visible, menu_visible) {
            crate::a11y::RestoreFocusOutcome::Origin => origin,
            crate::a11y::RestoreFocusOutcome::MenuFallback => Some(ChromeHit::Menu),
            crate::a11y::RestoreFocusOutcome::WebViewFallback => None,
        }
    }

    fn clear_all_chrome_focus(&mut self, leave_url: bool) {
        self.focused_toolbar_btn = None;
        self.menu_focused = false;
        self.focused_bookmark_url = None;
        self.find_bar_focused_hit = None;
        self.focused_autofill_btn = None;
        if leave_url && (self.focus_target == FocusTarget::UrlBar || self.lock_browser().url_bar_focused) {
            self.leave_url_editor();
        } else {
            self.focus_target = FocusTarget::WebPage;
        }
    }

    fn focus_parent_window_now(&self) {
        if let Some(w) = &self.window {
            crate::win_focus::focus_parent_window(w);
        }
    }

    fn push_main_a11y_focus_sync(&mut self) {
        if self.fullscreen.is_active() {
            return;
        }
        let focused_node_id = self.focused_toolbar_btn.and_then(ChromeHit::a11y_node_id);
        let url_focused = self.focus_target == FocusTarget::UrlBar;
        let find_bar_focused_hit = (self.focus_target == FocusTarget::FindBar)
            .then_some(self.find_bar_focused_hit.unwrap_or(FindBarHit::Input));
        let focused_autofill_btn = self.focused_autofill_btn.map(|h| match h {
            crate::autofill_banner::AutofillBannerHit::PrimaryAction => {
                crate::a11y::AutofillBannerA11yHit::Primary
            }
            crate::autofill_banner::AutofillBannerHit::Dismiss => {
                crate::a11y::AutofillBannerA11yHit::Dismiss
            }
        });
        let (state_clone, extras_clone) = {
            let mut st = self.a11y_snapshot.lock().unwrap_or_else(|p| p.into_inner());
            let mut ex = self.a11y_extras.lock().unwrap_or_else(|p| p.into_inner());
            crate::a11y::apply_chrome_focus_snapshot(
                &mut st,
                &mut ex,
                focused_node_id,
                self.menu_focused,
                url_focused,
                self.focused_bookmark_url.clone(),
                find_bar_focused_hit,
                focused_autofill_btn,
            );
            (st.clone(), ex.clone())
        };
        let (tree, action_map) =
            crate::a11y::build_chrome_a11y_with_map(&state_clone, &extras_clone);
        self.main_a11y_actions = action_map;
        if let Some(ref mut adapter) = self.a11y_adapter {
            adapter.update_if_active(|| tree);
        }
    }

    fn focus_bookmark_chip(&mut self, url: String) {
        self.clear_all_chrome_focus(true);
        self.focused_bookmark_url = Some(url);
        self.push_main_a11y_focus_sync();
        self.focus_parent_window_now();
        self.request_redraw();
    }

    fn focus_find_bar_hit(&mut self, hit: FindBarHit) {
        self.clear_all_chrome_focus(true);
        self.focus_target = FocusTarget::FindBar;
        self.find_bar_focused_hit = Some(hit);
        self.push_main_a11y_focus_sync();
        self.focus_parent_window_now();
        self.request_redraw();
    }

    fn focus_autofill_btn(&mut self, hit: crate::autofill_banner::AutofillBannerHit) {
        self.clear_all_chrome_focus(true);
        self.focused_autofill_btn = Some(hit);
        self.push_main_a11y_focus_sync();
        self.focus_parent_window_now();
        self.request_redraw();
    }

    fn restore_toolbar_or_fallback(&mut self, origin: Option<ChromeHit>) {
        if let Some(hit) = self.resolve_toolbar_or_fallback_hit(origin) {
            self.set_focused_toolbar_btn(Some(hit));
            self.push_main_a11y_focus_sync();
            self.focus_parent_window_now();
            self.request_redraw();
        } else {
            self.clear_all_chrome_focus(false);
            self.push_main_a11y_focus_sync();
            self.focus_active_webview();
            self.request_redraw();
        }
    }

    fn approve_autofill_banner(&mut self) {
        let active_info = self
            .active_autofill_banner
            .as_ref()
            .and_then(|mode| match mode {
                crate::autofill_banner::AutofillBannerMode::PromptCredentials {
                    tab_id, ..
                } => Some(*tab_id),
                _ => None,
            });
        if let Some(tab_id) = active_info {
            let url_opt = {
                let browser = self.lock_browser();
                browser.tab(tab_id).map(|t| t.url.clone())
            };
            if let Some(url) = url_opt {
                let mut browser = self.lock_browser();
                browser.vault_locker.touch_activity();
                browser.autofill.approve(tab_id, &url);
            }
        }
        self.active_autofill_banner = None;
        self.hovered_autofill_btn = None;
        self.focused_autofill_btn = None;
        self.last_banner_check_key = None;
        self.update_webview_bounds();
        self.apply_password_autofill();
        self.request_redraw();
    }

    fn deny_autofill_banner(&mut self) {
        let mode_opt = self.active_autofill_banner.clone();
        match mode_opt {
            Some(crate::autofill_banner::AutofillBannerMode::PromptCredentials {
                tab_id, ..
            }) => {
                let url_opt = {
                    let browser = self.lock_browser();
                    browser.tab(tab_id).map(|t| t.url.clone())
                };
                if let Some(url) = url_opt {
                    let mut browser = self.lock_browser();
                    browser.autofill.deny(tab_id, &url);
                }
            }
            Some(crate::autofill_banner::AutofillBannerMode::PromptUnlockVault {
                tab_id,
                origin,
            }) => {
                self.dismissed_unlock_banners.insert((tab_id, origin));
            }
            None => {}
        }
        self.active_autofill_banner = None;
        self.hovered_autofill_btn = None;
        self.focused_autofill_btn = None;
        self.last_banner_check_key = None;
        self.update_webview_bounds();
        self.request_redraw();
    }

    fn unlock_autofill_vault(&mut self) {
        self.active_autofill_banner = None;
        self.hovered_autofill_btn = None;
        self.focused_autofill_btn = None;
        self.last_banner_check_key = None;
        self.update_webview_bounds();
        self.navigate_active("about:vault");
    }

    fn open_bookmarks_overflow_from_cache(&mut self) {
        let layout = self.layer_layout();
        let logical_w = self
            .window
            .as_ref()
            .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
            .unwrap_or(self.window_width);
        let anchor_opt = self
            .ensure_bookmarks_bar_cache(layout.bookmarks_bar_y, logical_w)
            .iter()
            .find(|c| c.is_overflow)
            .map(|c| c.x);
        let Some(anchor_x) = anchor_opt else {
            return;
        };
        let (rev, overflow_items) = {
            let overflow_start = self
                .bookmarks_bar_cache
                .as_ref()
                .and_then(|c| c.3.overflow_start);
            let browser = self.lock_browser();
            (
                browser.bookmarks_revision(),
                chrome_menu::bookmarks_bar_overflow_from_start(
                    &browser.profile.data.bookmarks,
                    overflow_start,
                ),
            )
        };
        self.open_bookmarks_overflow_popup(
            anchor_x,
            overflow_items,
            (rev, logical_w.to_bits()),
        );
    }

    fn close_menu_and_restore_overflow_focus(&mut self) {
        let bar_open = self.lock_browser().profile.data.settings.show_bookmarks_bar;
        let has_overflow = if bar_open {
            let layout = self.layer_layout();
            let logical_w = self
                .window
                .as_ref()
                .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
                .unwrap_or(self.window_width);
            self.ensure_bookmarks_bar_cache(layout.bookmarks_bar_y, logical_w)
                .iter()
                .any(|c| c.is_overflow)
        } else {
            false
        };
        if has_overflow {
            // DestroyWindow WM_SETFOCUS göndermeden önce odak hedefini AccessKit'e senkron it.
            self.clear_all_chrome_focus(true);
            self.focused_bookmark_url =
                Some(chrome_menu::BOOKMARKS_OVERFLOW_SENTINEL.to_string());
            self.push_main_a11y_focus_sync();
            self.close_menu_popup(true);
            self.focus_parent_window_now();
            self.request_redraw();
            return;
        }
        if let Some(hit) = self.resolve_toolbar_or_fallback_hit(Some(ChromeHit::Menu)) {
            self.set_focused_toolbar_btn(Some(hit));
            self.push_main_a11y_focus_sync();
            self.close_menu_popup(true);
            self.focus_parent_window_now();
            self.request_redraw();
        } else {
            self.clear_all_chrome_focus(true);
            self.push_main_a11y_focus_sync();
            self.close_menu_popup(true);
            self.focus_active_webview();
            self.request_redraw();
        }
    }

    fn build_menu_popup_state(&self) -> MenuPopupState {
        let browser = self.lock_browser();
        let profile = browser.user_profile();
        let zoom_percent = browser
            .active_tab()
            .map(|t| t.zoom_percent)
            .unwrap_or(DEFAULT_ZOOM_PERCENT);
        let active_download_count = browser
            .profile
            .data
            .downloads
            .iter()
            .filter(|d| d.state == crate::browser::DownloadState::InProgress)
            .count();
        let ext_count = browser
            .profile
            .data
            .extensions
            .iter()
            .filter(|e| e.enabled)
            .take(MAX_TOOLBAR_EXTENSIONS)
            .count();
        let logical_w = self
            .window
            .as_ref()
            .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
            .unwrap_or(self.window_width);
        let has_media = self.media_registry.has_toolbar_media();
        let nav_layout = toolbar_layout_for_media(
            logical_w,
            ext_count,
            browser.profile.data.settings.toolbar_pins,
            has_media,
        );
        MenuPopupState {
            user_display_name: profile.display_name.clone(),
            user_avatar_color: profile.avatar_color,
            user_signed_in: profile.signed_in,
            zoom_percent,
            bookmarks_bar_open: browser.profile.data.settings.show_bookmarks_bar,
            theme_mode: browser.profile.data.settings.theme_mode,
            vertical_tabs: browser.profile.data.settings.vertical_tabs,
            split_view_active: self.split_view.active,
            active_tab_pinned: browser.active_tab().is_some_and(|t| t.pinned),
            active_download_count,
            overflow_quick_actions: nav_layout.overflow_actions,
            hovered: self.hovered_menu_action.or(self.menu_focused_action),
        }
    }

    fn sync_menu_a11y(&mut self, state: &MenuPopupState, scale: f64) {
        let focused = self.menu_focused_action.or(self.hovered_menu_action);
        let (tree, map) = crate::a11y::build_chrome_menu_a11y_tree(state, focused, scale);
        self.menu_a11y_actions = map;
        if let Some(ref mut host) = self.menu_a11y {
            host.publish(crate::a11y::A11ySurfaceKind::ChromeMenu, tree);
        }
    }

    fn sync_overflow_a11y(&mut self, max_rows: usize, scale: f64) {
        let (tree, map) = crate::a11y::build_bookmarks_overflow_a11y_tree(
            &self.overflow_bookmarks,
            self.overflow_scroll,
            self.overflow_selected.or(self.overflow_hovered),
            max_rows,
            scale,
        );
        self.overflow_a11y_actions = map;
        if let Some(ref mut host) = self.menu_a11y {
            host.publish(crate::a11y::A11ySurfaceKind::BookmarksOverflow, tree);
        }
    }

    fn sync_palette_a11y(&mut self, scale: f64) {
        let (tree, map) = crate::a11y::build_command_palette_a11y_tree(
            &self.palette_query,
            &self.palette_items,
            self.palette_selected,
            self.palette_scroll_offset,
            scale,
        );
        self.palette_a11y_actions = map;
        if let Some(ref mut host) = self.palette_a11y {
            host.publish(crate::a11y::A11ySurfaceKind::CommandPalette, tree);
        }
    }

    fn sync_quick_panel_a11y(&mut self, kind: QuickPanelKind, scale: f64) {
        let expected_surface = match kind {
            QuickPanelKind::Downloads => crate::a11y::A11ySurfaceKind::DownloadsPanel,
            QuickPanelKind::Settings => crate::a11y::A11ySurfaceKind::SettingsPanel,
            QuickPanelKind::Media => crate::a11y::A11ySurfaceKind::MediaPanel,
        };
        let tree = match kind {
            QuickPanelKind::Downloads => {
                let (tree, map) = crate::a11y::build_downloads_a11y_tree(
                    &self.quick_panel_downloads,
                    self.quick_panel_scroll_y,
                    self.quick_panel_focused,
                    scale,
                );
                self.downloads_a11y_actions = map;
                tree
            }
            QuickPanelKind::Settings => {
                let (tree, map) = crate::a11y::build_settings_a11y_tree(
                    &self.quick_panel_settings,
                    self.quick_panel_focused,
                    scale,
                );
                self.settings_a11y_actions = map;
                tree
            }
            QuickPanelKind::Media => {
                let (tree, map) = crate::a11y::build_media_a11y_tree(
                    &self.quick_panel_media,
                    self.quick_panel_scroll_y,
                    self.quick_panel_focused.and_then(quick_target_to_media),
                    scale,
                );
                self.media_a11y_actions = map;
                tree
            }
        };
        if let Some(ref mut host) = self.quick_panel_a11y {
            host.publish(expected_surface, tree);
        }
    }

    fn handle_popup_a11y_action(
        &mut self,
        event_loop: &ActiveEventLoop,
        surface: crate::a11y::A11ySurfaceKind,
        generation: u64,
        request: accesskit::ActionRequest,
    ) {
        use crate::a11y::*;
        use accesskit::{Action, ActionData};
        if self.fullscreen.is_active() {
            return;
        }
        let id = request.target_node.0;
        match surface {
            A11ySurfaceKind::ChromeMenu => {
                let (active_surface, active_gen) = self
                    .menu_a11y
                    .as_ref()
                    .filter(|_| self.menu_open && self.menu_popup_mode == MenuPopupMode::Main)
                    .map(|h| (Some(h.surface), Some(h.generation)))
                    .unwrap_or((None, None));
                if !validate_popup_action_request(
                    request.target_tree,
                    surface,
                    active_surface,
                    generation,
                    active_gen,
                ) {
                    return;
                }
                let Some(action) = self.menu_a11y_actions.get(&id).copied() else {
                    return;
                };
                match request.action {
                    Action::Click => self.execute_menu_action(event_loop, action),
                    Action::Focus => {
                        self.menu_focused_action = Some(action);
                        self.hovered_menu_action = Some(action);
                        self.menu_needs_redraw = true;
                    }
                    _ => {}
                }
            }
            A11ySurfaceKind::BookmarksOverflow => {
                let (active_surface, active_gen) = self
                    .menu_a11y
                    .as_ref()
                    .filter(|_| {
                        self.menu_open && self.menu_popup_mode == MenuPopupMode::BookmarksOverflow
                    })
                    .map(|h| (Some(h.surface), Some(h.generation)))
                    .unwrap_or((None, None));
                if !validate_popup_action_request(
                    request.target_tree,
                    surface,
                    active_surface,
                    generation,
                    active_gen,
                ) {
                    return;
                }
                let max_rows = self.current_overflow_actual_max_rows();
                let total = self.overflow_bookmarks.len();
                match request.action {
                    Action::ScrollUp | Action::ScrollDown => {
                        let visible = chrome_menu::overflow_menu_visible_rows(total, max_rows);
                        let max_scroll = total.saturating_sub(visible);
                        let next = if request.action == Action::ScrollUp {
                            self.overflow_scroll.saturating_sub(1)
                        } else {
                            (self.overflow_scroll + 1).min(max_scroll)
                        };
                        if next != self.overflow_scroll {
                            self.overflow_scroll = next;
                            self.menu_needs_redraw = true;
                        }
                        return;
                    }
                    _ => {}
                }
                let Some(target) = self.overflow_a11y_actions.get(&id).cloned() else {
                    return;
                };
                match (target, request.action) {
                    (OverflowA11yTarget::ManageAll, Action::Click) => {
                        self.close_menu_popup(true);
                        self.navigate_active("about:bookmarks");
                        self.request_redraw();
                    }
                    (OverflowA11yTarget::ManageAll, Action::Focus) => {
                        self.overflow_selected = Some(total);
                        self.menu_needs_redraw = true;
                    }
                    (OverflowA11yTarget::Bookmark { url, title, id: bm_id }, act) => {
                        let Some(idx) = self.overflow_bookmarks.iter().position(|b| {
                            b.id == bm_id
                                && b.url == url
                                && (bm_id != 0 || b.title == title)
                        }) else {
                            return;
                        };
                        if !chrome_menu::is_safe_bookmark_url(&url) {
                            return;
                        }
                        if act == Action::Focus {
                            self.overflow_selected = Some(idx);
                            let visible =
                                chrome_menu::overflow_menu_visible_rows(total, max_rows);
                            if idx < self.overflow_scroll {
                                self.overflow_scroll = idx;
                            } else if idx >= self.overflow_scroll + visible {
                                self.overflow_scroll = idx + 1 - visible;
                            }
                            self.menu_needs_redraw = true;
                        } else if act == Action::Click {
                            self.close_menu_popup(true);
                            self.navigate_active(&url);
                            self.request_redraw();
                        }
                    }
                    _ => {}
                }
            }
            A11ySurfaceKind::CommandPalette => {
                let (active_surface, active_gen) = self
                    .palette_a11y
                    .as_ref()
                    .filter(|_| self.palette_open)
                    .map(|h| (Some(h.surface), Some(h.generation)))
                    .unwrap_or((None, None));
                if !validate_popup_action_request(
                    request.target_tree,
                    surface,
                    active_surface,
                    generation,
                    active_gen,
                ) {
                    return;
                }
                match request.action {
                    Action::SetValue if id == PALETTE_INPUT_ID => {
                        let Some(ActionData::Value(value)) = request.data else { return; };
                        let s = value.into_string();
                        if !is_valid_a11y_text_input(&s) {
                            return;
                        }
                        let mut clamped = String::new();
                        command_palette::query::append(&mut clamped, &s);
                        if self.palette_mru_cycle {
                            self.palette_mru_cycle = false;
                            self.tab_cycle = None;
                        }
                        self.palette_query = clamped;
                        self.refresh_palette_items();
                    }
                    Action::ScrollUp => self.scroll_palette_by_steps(-1),
                    Action::ScrollDown => self.scroll_palette_by_steps(1),
                    Action::Focus | Action::Click => {
                        let Some(PaletteA11yTarget::Item(action)) =
                            self.palette_a11y_actions.get(&id).cloned()
                        else {
                            return;
                        };
                        let Some(idx) = self
                            .palette_items
                            .iter()
                            .position(|it| it.action == action)
                        else {
                            return;
                        };
                        if request.action == Action::Focus {
                            self.set_palette_selection(Some(idx));
                        } else {
                            let item = self.palette_items[idx].clone();
                            let owner_id = item
                                .tab_meta
                                .as_ref()
                                .and_then(|m| m.window_id)
                                .or(self.palette_owner_id);
                            self.close_palette_popup(true);
                            self.execute_command_action_for_window(item.action, owner_id);
                        }
                    }
                    _ => {}
                }
            }
            A11ySurfaceKind::DownloadsPanel => {
                let (active_surface, active_gen) = self
                    .quick_panel_a11y
                    .as_ref()
                    .filter(|_| {
                        self.quick_panel_open
                            && self.quick_panel_kind == Some(QuickPanelKind::Downloads)
                    })
                    .map(|h| (Some(h.surface), Some(h.generation)))
                    .unwrap_or((None, None));
                if !validate_popup_action_request(
                    request.target_tree,
                    surface,
                    active_surface,
                    generation,
                    active_gen,
                ) {
                    return;
                }
                match request.action {
                    Action::ScrollUp | Action::ScrollDown => {
                        let layout = quick_panels::downloads_layout(
                            &self.quick_panel_downloads,
                            self.quick_panel_scroll_y,
                        );
                        let delta = if request.action == Action::ScrollUp {
                            -quick_panels::DOWNLOAD_ROW_HEIGHT
                        } else {
                            quick_panels::DOWNLOAD_ROW_HEIGHT
                        };
                        self.quick_panel_scroll_y =
                            (layout.scroll_offset + delta).clamp(0.0, layout.max_scroll);
                        self.quick_panel_needs_redraw = true;
                        return;
                    }
                    Action::Click | Action::Focus => {}
                    _ => return,
                }
                let Some(target) = self.downloads_a11y_actions.get(&id).cloned() else {
                    return;
                };
                let resolved = match target {
                    DownloadsA11yTarget::Close => Some(QuickPanelTarget::Close),
                    DownloadsA11yTarget::ClearCompleted => {
                        (self.quick_panel_downloads.completed_count > 0)
                            .then_some(QuickPanelTarget::ClearCompleted)
                    }
                    DownloadsA11yTarget::OpenFullDownloads => {
                        Some(QuickPanelTarget::OpenFullDownloads)
                    }
                    DownloadsA11yTarget::Cancel(identity) => {
                        quick_panels::find_download_row_by_identity(
                            &self.quick_panel_downloads,
                            &identity,
                        )
                        .filter(|&pos| self.quick_panel_downloads.rows[pos].can_cancel)
                        .map(QuickPanelTarget::DownloadCancel)
                    }
                    DownloadsA11yTarget::Reveal(identity) => {
                        quick_panels::find_download_row_by_identity(
                            &self.quick_panel_downloads,
                            &identity,
                        )
                        .filter(|&pos| self.quick_panel_downloads.rows[pos].can_reveal)
                        .map(QuickPanelTarget::DownloadReveal)
                    }
                    DownloadsA11yTarget::Remove(identity) => {
                        quick_panels::find_download_row_by_identity(
                            &self.quick_panel_downloads,
                            &identity,
                        )
                        .filter(|&pos| self.quick_panel_downloads.rows[pos].can_remove)
                        .map(QuickPanelTarget::DownloadRemove)
                    }
                };
                let Some(qp_target) = resolved else {
                    return;
                };
                if request.action == Action::Focus {
                    self.quick_panel_focused = Some(qp_target);
                    self.quick_panel_scroll_y = quick_panels::ensure_target_visible(
                        &self.quick_panel_downloads,
                        self.quick_panel_scroll_y,
                        qp_target,
                    );
                    self.quick_panel_needs_redraw = true;
                } else {
                    self.activate_quick_panel_target(qp_target);
                }
            }
            A11ySurfaceKind::SettingsPanel => {
                let (active_surface, active_gen) = self
                    .quick_panel_a11y
                    .as_ref()
                    .filter(|_| {
                        self.quick_panel_open
                            && self.quick_panel_kind == Some(QuickPanelKind::Settings)
                    })
                    .map(|h| (Some(h.surface), Some(h.generation)))
                    .unwrap_or((None, None));
                if !validate_popup_action_request(
                    request.target_tree,
                    surface,
                    active_surface,
                    generation,
                    active_gen,
                ) {
                    return;
                }
                let Some(qp_target) = self.settings_a11y_actions.get(&id).copied() else {
                    return;
                };
                let layout = quick_panels::settings_layout(&self.quick_panel_settings);
                if !layout.can_focus(qp_target) {
                    return;
                }
                if request.action == Action::Focus {
                    self.quick_panel_focused = Some(qp_target);
                    self.quick_panel_needs_redraw = true;
                } else if request.action == Action::Click {
                    self.activate_quick_panel_target(qp_target);
                }
            }
            A11ySurfaceKind::MediaPanel => {
                let (active_surface, active_gen) = self
                    .quick_panel_a11y
                    .as_ref()
                    .filter(|_| {
                        self.quick_panel_open
                            && self.quick_panel_kind == Some(QuickPanelKind::Media)
                    })
                    .map(|h| (Some(h.surface), Some(h.generation)))
                    .unwrap_or((None, None));
                if !validate_popup_action_request(
                    request.target_tree,
                    surface,
                    active_surface,
                    generation,
                    active_gen,
                ) {
                    return;
                }
                match request.action {
                    Action::ScrollUp | Action::ScrollDown => {
                        let layout = media_controls::media_panel_layout(
                            &self.quick_panel_media,
                            self.quick_panel_scroll_y,
                        );
                        let delta = if request.action == Action::ScrollUp {
                            -media_controls::MEDIA_ROW_HEIGHT
                        } else {
                            media_controls::MEDIA_ROW_HEIGHT
                        };
                        self.quick_panel_scroll_y =
                            (layout.scroll_offset + delta).clamp(0.0, layout.max_scroll);
                        self.quick_panel_needs_redraw = true;
                        return;
                    }
                    Action::Click | Action::Focus | Action::Increment | Action::Decrement | Action::SetValue => {}
                    _ => return,
                }
                let Some(target) = self.media_a11y_actions.get(&id).cloned() else {
                    return;
                };
                if matches!(
                    request.action,
                    Action::Increment | Action::Decrement | Action::SetValue
                ) {
                    if self.media_legacy_controls {
                        return;
                    }
                    match target {
                        MediaA11yTarget::SeekBar(key) => {
                            let Some(pos) = self.quick_panel_media.rows.iter().position(|r| {
                                r.key == key
                                    && r.show_enhanced_controls(self.media_legacy_controls)
                                    && r.can_seek_absolute()
                            }) else {
                                return;
                            };
                            match request.action {
                                Action::Increment => {
                                    self.dispatch_media_row_command(
                                        pos,
                                        MediaCommand::SeekByMs(media_controls::MEDIA_SEEK_STEP_MS),
                                    );
                                }
                                Action::Decrement => {
                                    self.dispatch_media_row_command(
                                        pos,
                                        MediaCommand::SeekByMs(-media_controls::MEDIA_SEEK_STEP_MS),
                                    );
                                }
                                Action::SetValue => {
                                    let Some(ActionData::NumericValue(v)) = request.data else {
                                        return;
                                    };
                                    let Some(ms) = media_controls::validate_finite_seek_ms(v) else {
                                        return;
                                    };
                                    let row = &self.quick_panel_media.rows[pos];
                                    let Some(clamped) = media_controls::clamp_absolute_seek_ms(
                                        ms,
                                        &row.seekable_ranges,
                                        row.duration_ms,
                                    ) else {
                                        return;
                                    };
                                    self.dispatch_media_row_command(
                                        pos,
                                        MediaCommand::SeekToMs(clamped),
                                    );
                                }
                                _ => {}
                            }
                        }
                        MediaA11yTarget::VolumeBar(key) => {
                            let Some(pos) = self.quick_panel_media.rows.iter().position(|r| {
                                r.key == key
                                    && r.show_enhanced_controls(self.media_legacy_controls)
                            }) else {
                                return;
                            };
                            match request.action {
                                Action::Increment => {
                                    self.execute_quick_panel_action(QuickPanelAction::MediaStepVolume {
                                        pos,
                                        up: true,
                                    });
                                }
                                Action::Decrement => {
                                    self.execute_quick_panel_action(QuickPanelAction::MediaStepVolume {
                                        pos,
                                        up: false,
                                    });
                                }
                                Action::SetValue => {
                                    let Some(ActionData::NumericValue(v)) = request.data else {
                                        return;
                                    };
                                    let Some(pct) = media_controls::validate_finite_volume_pct(v) else {
                                        return;
                                    };
                                    self.execute_quick_panel_action(
                                        QuickPanelAction::MediaSetVolume {
                                            pos,
                                            volume_pct: pct,
                                        },
                                    );
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                let resolved = match target {
                    MediaA11yTarget::Close => Some(MediaTarget::Close),
                    MediaA11yTarget::Select(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| r.key == key)
                        .map(MediaTarget::Select),
                    MediaA11yTarget::Return(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| r.key == key)
                        .map(MediaTarget::Return),
                    MediaA11yTarget::PlayPause(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| r.key == key)
                        .map(MediaTarget::PlayPause),
                    MediaA11yTarget::Mute(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| r.key == key)
                        .map(MediaTarget::Mute),
                    MediaA11yTarget::Pip(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| r.key == key && r.pip_supported)
                        .map(MediaTarget::Pip),
                    MediaA11yTarget::SeekBar(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| {
                            r.key == key
                                && r.show_enhanced_controls(self.media_legacy_controls)
                                && r.can_seek_absolute()
                        })
                        .map(MediaTarget::SeekBar),
                    MediaA11yTarget::SeekBack10(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| {
                            r.key == key
                                && r.show_enhanced_controls(self.media_legacy_controls)
                                && r.can_seek_relative()
                        })
                        .map(MediaTarget::SeekBack10),
                    MediaA11yTarget::SeekForward10(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| {
                            r.key == key
                                && r.show_enhanced_controls(self.media_legacy_controls)
                                && r.can_seek_relative()
                        })
                        .map(MediaTarget::SeekForward10),
                    MediaA11yTarget::VolumeBar(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| {
                            r.key == key && r.show_enhanced_controls(self.media_legacy_controls)
                        })
                        .map(MediaTarget::VolumeBar),
                    MediaA11yTarget::SpeedDown(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| {
                            r.key == key
                                && r.show_enhanced_controls(self.media_legacy_controls)
                                && r.can_speed_down()
                        })
                        .map(MediaTarget::SpeedDown),
                    MediaA11yTarget::SpeedUp(key) => self
                        .quick_panel_media
                        .rows
                        .iter()
                        .position(|r| {
                            r.key == key
                                && r.show_enhanced_controls(self.media_legacy_controls)
                                && r.can_speed_up()
                        })
                        .map(MediaTarget::SpeedUp),
                };
                let Some(media_target) = resolved else {
                    return;
                };
                let qp_target = media_target_to_quick(media_target);
                if request.action == Action::Focus {
                    self.quick_panel_focused = Some(qp_target);
                    self.quick_panel_scroll_y = media_controls::ensure_media_target_visible(
                        &self.quick_panel_media,
                        self.quick_panel_scroll_y,
                        media_target,
                    );
                    self.quick_panel_a11y_fresh_from_open = false;
                    self.quick_panel_needs_redraw = true;
                } else {
                    self.activate_quick_panel_target(qp_target);
                }
            }
            A11ySurfaceKind::Main | A11ySurfaceKind::OmniboxOverlay => {}
        }
    }

    fn toggle_command_palette(&mut self) {
        self.toggle_palette_with_query_and_origin("", None);
    }

    fn toggle_palette_with_query(&mut self, query: &str) {
        self.toggle_palette_with_query_and_origin(query, None);
    }

    fn toggle_palette_with_query_and_origin(&mut self, query: &str, origin: Option<ChromeHit>) {
        if self.palette_open || self.palette_needs_open {
            if self.palette_mru_cycle {
                self.palette_mru_cycle = false;
                self.tab_cycle = None;
                self.palette_return_focus = origin;
                self.palette_query.clear();
                self.palette_query.push_str(query);
                self.refresh_palette_items();
                return;
            }
            let same_mode = query.trim_start().starts_with(['@'])
                == self.palette_query.trim_start().starts_with(['@']);
            if same_mode {
                self.cancel_palette_and_restore_focus();
                return;
            }
            self.palette_return_focus = origin;
            self.palette_query.clear();
            self.palette_query.push_str(query);
            self.refresh_palette_items();
            return;
        }
        if let Some(closed_at) = self.palette_closed_at {
            if closed_at.elapsed() < std::time::Duration::from_millis(120) {
                return;
            }
        }
        self.close_menu_popup(false);
        self.close_quick_panel_popup(false);
        self.close_omnibox();
        self.focused_bookmark_url = None;
        self.palette_mru_cycle = false;
        self.tab_cycle = None;
        self.palette_return_focus = origin;
        self.palette_scroll_offset = 0;
        self.palette_query.clear();
        self.palette_query.push_str(query);
        self.refresh_palette_items();
        self.palette_needs_open = true;
    }

    fn sleeping_tab_ids(&self, browser: &Browser) -> HashSet<u32> {
        browser
            .tabs
            .iter()
            .filter(|tab| !self.webviews.contains_key(&tab.id))
            .map(|tab| tab.id)
            .collect()
    }

    fn set_palette_selection(&mut self, next: Option<usize>) {
        let len = self.palette_items.len();
        let clamped = next.filter(|_| len > 0).map(|i| i.min(len - 1));
        let next_scroll = command_palette::tab_result_scroll_for_selection(
            len,
            clamped,
            self.palette_scroll_offset,
        );
        if clamped != self.palette_selected || next_scroll != self.palette_scroll_offset {
            self.palette_selected = clamped;
            self.palette_scroll_offset = next_scroll;
            if let Some(ref mut cycle) = self.tab_cycle {
                if let Some(sel) = clamped {
                    if let Some(CommandAction::SwitchTab(id)) =
                        self.palette_items.get(sel).map(|it| &it.action)
                    {
                        if let Some(pos) = cycle.candidates.iter().position(|&c| c == *id) {
                            cycle.selected = pos;
                        }
                    }
                }
            }
            self.palette_needs_redraw = true;
        }
    }

    fn resize_palette_window_if_needed(&self, prev_len: usize, next_len: usize) {
        let prev_h = command_palette::palette_height(prev_len);
        let next_h = command_palette::palette_height(next_len);
        if (next_h - prev_h).abs() > 0.5 {
            if let Some(ref w) = self.palette_window {
                let _ = w.request_inner_size(LogicalSize::new(PALETTE_WIDTH, next_h));
            }
        }
    }

    fn refresh_palette_items(&mut self) {
        self.refresh_palette_items_preserving(None);
    }

    fn refresh_palette_items_preserving(&mut self, keep_tab_id: Option<u32>) {
        let prev_len = self.palette_items.len();
        let (owner_id, items) = {
            let browser = self.ui.lock().unwrap_or_else(|p| p.into_inner());
            let sleeping = self.sleeping_tab_ids(&browser);
            let limit = if self.palette_query.trim_start().to_ascii_lowercase().starts_with("@sekme")
                || self.palette_query.trim_start().to_ascii_lowercase().starts_with("@tab")
            {
                MAX_TAB_SEARCH_ITEMS.max(browser.tabs.len())
            } else {
                PALETTE_MAX_ITEMS
            };
            (
                browser.window_owner_id(),
                self.palette_cache.filter_for_browser_tabs_rich(
                    &self.palette_query,
                    &browser,
                    Some(&sleeping),
                    limit,
                ),
            )
        };
        let next_selected = if items.is_empty() {
            None
        } else if let Some(target_id) = keep_tab_id {
            items
                .iter()
                .position(|it| it.action == CommandAction::SwitchTab(target_id))
                .or_else(|| self.palette_selected.map(|i| i.min(items.len() - 1)))
                .or(Some(0))
        } else {
            Some(0)
        };
        let next_scroll = command_palette::tab_result_scroll_for_selection(
            items.len(),
            next_selected,
            0,
        );
        self.palette_owner_id = Some(owner_id);
        self.palette_items = items;
        self.palette_selected = next_selected;
        self.palette_scroll_offset = next_scroll;
        self.resize_palette_window_if_needed(prev_len, self.palette_items.len());
        self.palette_needs_redraw = true;
    }

    fn reconcile_palette_after_tab_change(&mut self) {
        if !self.palette_open && !self.palette_needs_open && !self.palette_mru_cycle {
            return;
        }
        let prev_len = self.palette_items.len();
        if self.palette_mru_cycle {
            let (live_ids, fresh_items) = {
                let browser = self.ui.lock().unwrap_or_else(|p| p.into_inner());
                let live_ids: Vec<u32> = browser.tabs.iter().map(|t| t.id).collect();
                let sleeping: HashSet<u32> = browser
                    .tabs
                    .iter()
                    .filter(|tab| !self.webviews.contains_key(&tab.id))
                    .map(|tab| tab.id)
                    .collect();
                let fresh = self
                    .palette_cache
                    .mru_items_for_browser(&browser, Some(&sleeping));
                (live_ids, fresh)
            };
            let mut fresh_by_id: HashMap<u32, CommandItem> = fresh_items
                .into_iter()
                .filter_map(|item| match item.action {
                    CommandAction::SwitchTab(id) => Some((id, item)),
                    _ => None,
                })
                .collect();
            let next_items = if let Some(ref mut cycle) = self.tab_cycle {
                cycle.prune(&live_ids);
                let mut ordered = Vec::with_capacity(fresh_by_id.len());
                for &id in &cycle.candidates {
                    if let Some(item) = fresh_by_id.remove(&id) {
                        ordered.push(item);
                    }
                }
                for &id in &live_ids {
                    if let Some(item) = fresh_by_id.remove(&id) {
                        cycle.candidates.push(id);
                        ordered.push(item);
                    }
                }
                ordered
            } else {
                Vec::new()
            };
            self.palette_items = next_items;
            if self.palette_items.is_empty() {
                self.cancel_palette_and_restore_focus();
                return;
            }
            let sel = self
                .tab_cycle
                .as_ref()
                .and_then(|c| c.selected_id())
                .and_then(|id| {
                    self.palette_items
                        .iter()
                        .position(|it| it.action == CommandAction::SwitchTab(id))
                })
                .unwrap_or(0);
            self.palette_selected = Some(sel);
            self.palette_scroll_offset = command_palette::tab_result_scroll_for_selection(
                self.palette_items.len(),
                self.palette_selected,
                self.palette_scroll_offset,
            );
            self.resize_palette_window_if_needed(prev_len, self.palette_items.len());
            self.palette_needs_redraw = true;
            return;
        }
        let keep_tab_id = self
            .palette_selected
            .and_then(|idx| self.palette_items.get(idx))
            .and_then(|it| match it.action {
                CommandAction::SwitchTab(id) => Some(id),
                _ => None,
            });
        self.refresh_palette_items_preserving(keep_tab_id);
    }

    fn close_palette_popup(&mut self, record_timestamp: bool) {
        self.palette_needs_open = false;
        self.palette_needs_redraw = false;
        let was_open = self.palette_open || self.palette_window.is_some();
        self.palette_open = false;
        self.palette_a11y = None;
        self.palette_a11y_actions.clear();
        self.palette_surface = None;
        self.palette_pixmap = None;
        self.palette_window = None;
        self.palette_query.clear();
        self.palette_items.clear();
        self.palette_selected = None;
        self.palette_scroll_offset = 0;
        self.palette_owner_id = None;
        self.palette_return_focus = None;
        self.palette_mru_cycle = false;
        self.tab_cycle = None;
        if was_open && record_timestamp {
            self.palette_closed_at = Some(Instant::now());
        }
        if was_open {
            self.sync_nchittest_geometry();
            self.request_redraw();
        }
    }

    fn cancel_palette_and_restore_focus(&mut self) {
        let return_focus = self.palette_return_focus;
        if return_focus.is_some() {
            let target = self.resolve_toolbar_or_fallback_hit(return_focus);
            if let Some(hit) = target {
                self.set_focused_toolbar_btn(Some(hit));
            } else {
                self.clear_all_chrome_focus(true);
            }
            self.push_main_a11y_focus_sync();
            self.close_palette_popup(true);
            if target.is_some() {
                self.focus_parent_window_now();
            } else {
                self.focus_active_webview();
            }
            self.request_redraw();
        } else {
            self.close_palette_popup(true);
            self.focus_active_webview();
        }
    }

    fn handle_ctrl_tab_shortcut(&mut self, forward: bool) {
        let use_mru = self.lock_browser().profile.data.settings.ctrl_tab_mru;
        if !use_mru {
            if forward {
                self.switch_to_next_tab();
            } else {
                self.switch_to_prev_tab();
            }
            return;
        }
        self.step_mru_tab_cycle(forward);
    }

    fn step_mru_tab_cycle(&mut self, forward: bool) {
        let (owner_id, live_ids, items_opt) = {
            let browser = self.ui.lock().unwrap_or_else(|p| p.into_inner());
            let live_ids: Vec<u32> = browser.tabs.iter().map(|t| t.id).collect();
            let owner_id = browser.window_owner_id();
            let needs_start = !self.palette_mru_cycle || self.tab_cycle.is_none();
            let items = if needs_start {
                let sleeping = self.sleeping_tab_ids(&browser);
                Some(
                    self.palette_cache
                        .mru_items_for_browser(&browser, Some(&sleeping)),
                )
            } else {
                None
            };
            (owner_id, live_ids, items)
        };
        if live_ids.len() < 2 {
            return;
        }
        if let Some(items) = items_opt {
            let mru_ids: Vec<u32> = items
                .iter()
                .filter_map(|it| match it.action {
                    CommandAction::SwitchTab(id) => Some(id),
                    _ => None,
                })
                .collect();
            let Some(cycle) = TabCycleState::start(owner_id, mru_ids, forward) else {
                return;
            };
            self.close_menu_popup(false);
            self.close_quick_panel_popup(false);
            self.close_omnibox();
            let prev_len = self.palette_items.len();
            self.palette_owner_id = Some(owner_id);
            self.palette_return_focus = None;
            self.palette_mru_cycle = true;
            self.palette_query = "@sekme ".to_string();
            self.palette_selected = Some(cycle.selected);
            self.palette_scroll_offset = command_palette::tab_result_scroll_for_selection(
                items.len(),
                Some(cycle.selected),
                0,
            );
            self.palette_items = items;
            self.tab_cycle = Some(cycle);
            self.resize_palette_window_if_needed(prev_len, self.palette_items.len());
            if !self.palette_open {
                self.palette_needs_open = true;
            }
            self.palette_needs_redraw = true;
        } else {
            let next_id = self
                .tab_cycle
                .as_mut()
                .and_then(|c| c.step(&live_ids, forward));
            if let Some(target_id) = next_id {
                let prev_len = self.palette_items.len();
                let live_set: HashSet<u32> = live_ids.into_iter().collect();
                self.palette_items.retain(|it| match it.action {
                    CommandAction::SwitchTab(id) => live_set.contains(&id),
                    _ => false,
                });
                let next_sel = self
                    .palette_items
                    .iter()
                    .position(|it| it.action == CommandAction::SwitchTab(target_id));
                self.resize_palette_window_if_needed(prev_len, self.palette_items.len());
                self.set_palette_selection(next_sel);
            } else {
                self.cancel_palette_and_restore_focus();
            }
        }
    }

    fn commit_tab_cycle(&mut self) {
        let Some(cycle) = self.tab_cycle.clone() else {
            return;
        };
        let target = {
            let browser = self.lock_browser();
            cycle.resolve_commit(&browser)
        };
        self.close_palette_popup(true);
        if let Some(tab_id) = target {
            self.complete_tab_switch(tab_id, Some(cycle.owner_id), true);
        } else {
            self.focus_active_webview();
        }
    }

    fn open_palette_popup(&mut self, event_loop: &ActiveEventLoop) {
        let Some(main_window) = self.window.clone() else {
            return;
        };
        let scale = main_window.scale_factor();
        let main_size = main_window.inner_size();
        let main_pos = main_window
            .inner_position()
            .or_else(|_| main_window.outer_position())
            .unwrap_or(PhysicalPosition::new(100, 50));

        let popup_w_px = (PALETTE_WIDTH as f64 * scale).round() as i32;
        let popup_h = command_palette::palette_height(self.palette_items.len());
        let popup_h_px = (popup_h as f64 * scale).round() as i32;
        let mut x = main_pos.x + (main_size.width as i32 - popup_w_px) / 2;
        let mut y = main_pos.y + ((CHROME_HEIGHT + 24.0) as f64 * scale).round() as i32;

        if let Some(monitor) = main_window.current_monitor() {
            let mpos = monitor.position();
            let msize = monitor.size();
            let min_x = mpos.x + 4;
            let max_x = mpos.x + msize.width as i32 - popup_w_px - 4;
            let min_y = mpos.y + 4;
            let max_y = mpos.y + msize.height as i32 - popup_h_px - 4;
            if max_x >= min_x {
                x = x.clamp(min_x, max_x);
            }
            if max_y >= min_y {
                y = y.clamp(min_y, max_y);
            }
        }

        let mut attrs = WindowAttributes::default()
            .with_title("OxiBrowser Komut Paleti")
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_inner_size(LogicalSize::new(PALETTE_WIDTH, popup_h))
            .with_position(PhysicalPosition::new(x, y));

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
            attrs = attrs
                .with_skip_taskbar(true)
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round);
            if let Some(owner_hwnd) = crate::win_focus::raw_hwnd_isize(&main_window) {
                attrs = attrs.with_owner_window(owner_hwnd);
            }
        }

        let Ok(popup) = event_loop.create_window(attrs) else {
            return;
        };
        let palette = self.active_palette();
        crate::win_focus::apply_win11_frameless_style_themed(&popup, palette.is_dark);
        let popup_scale = popup.scale_factor();
        let (init_tree, init_map) = crate::a11y::build_command_palette_a11y_tree(
            &self.palette_query,
            &self.palette_items,
            self.palette_selected,
            self.palette_scroll_offset,
            popup_scale,
        );
        let gen_id = self.next_a11y_generation();
        self.palette_a11y_actions = init_map;
        self.palette_a11y = PopupA11yHost::create(
            event_loop,
            &popup,
            crate::a11y::A11ySurfaceKind::CommandPalette,
            gen_id,
            init_tree,
            self.a11y_proxy.clone(),
        );
        popup.set_visible(true);
        let popup = Arc::new(popup);

        let surface = self
            .context
            .as_ref()
            .and_then(|ctx| Surface::new(ctx, popup.clone()).ok())
            .or_else(|| {
                softbuffer::Context::new(popup.clone())
                    .ok()
                    .and_then(|ctx| Surface::new(&ctx, popup.clone()).ok())
            });
        let psize = popup.inner_size();
        let pixmap = Pixmap::new(psize.width.max(1), psize.height.max(1));

        self.palette_window = Some(popup.clone());
        self.palette_surface = surface;
        self.palette_pixmap = pixmap;
        self.palette_open = true;
        self.palette_cursor_pos = PhysicalPosition::new(-1.0, -1.0);
        self.sync_nchittest_geometry();
        crate::win_focus::focus_parent_window(&popup);
        if self.palette_mru_cycle && Self::is_primary_modifier_down_live() == Some(false) {
            self.commit_tab_cycle();
            return;
        }
        popup.request_redraw();
    }

    fn is_primary_modifier_down_live() -> Option<bool> {
        #[cfg(windows)]
        {
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL};
            let down = unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) } < 0;
            Some(down)
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    fn scroll_palette_by_steps(&mut self, delta_rows: isize) {
        if delta_rows == 0 {
            return;
        }
        let max_scroll = self.palette_items.len().saturating_sub(PALETTE_MAX_ITEMS);
        let next = (self.palette_scroll_offset as isize + delta_rows)
            .clamp(0, max_scroll as isize) as usize;
        if next != self.palette_scroll_offset {
            self.palette_scroll_offset = next;
            self.palette_needs_redraw = true;
        }
    }

    fn append_palette_text(&mut self, text: &str) {
        if self.palette_mru_cycle {
            self.palette_mru_cycle = false;
            self.tab_cycle = None;
            self.palette_query = "@sekme ".to_string();
        }
        if command_palette::query::append(&mut self.palette_query, text) {
            self.refresh_palette_items();
        }
    }

    fn handle_palette_window_event(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::RedrawRequested => {
                self.render_palette_popup();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                if self.palette_mru_cycle
                    && !ModifierFlags::from_winit(self.modifiers).is_shortcut_primary()
                {
                    self.commit_tab_cycle();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scale = self
                    .palette_window
                    .as_ref()
                    .map(|w| w.scale_factor() as f64)
                    .unwrap_or(self.scale_factor);
                let steps = match delta {
                    MouseScrollDelta::LineDelta(_, y) => {
                        if y == 0.0 {
                            0
                        } else {
                            let rounded = (-y).round() as isize;
                            if rounded == 0 {
                                if y > 0.0 { -1 } else { 1 }
                            } else {
                                rounded
                            }
                        }
                    }
                    MouseScrollDelta::PixelDelta(pos) => {
                        if pos.y == 0.0 {
                            0
                        } else {
                            let denom = (scale * command_palette::PALETTE_ROW_HEIGHT as f64).max(1.0);
                            let rounded = (-pos.y / denom).round() as isize;
                            if rounded == 0 {
                                if pos.y > 0.0 { -1 } else { 1 }
                            } else {
                                rounded
                            }
                        }
                    }
                };
                self.scroll_palette_by_steps(steps);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let first_cursor_sample =
                    self.palette_cursor_pos.x < 0.0 || self.palette_cursor_pos.y < 0.0;
                self.palette_cursor_pos = position;
                if first_cursor_sample {
                    return;
                }
                let scale = self
                    .palette_window
                    .as_ref()
                    .map(|w| w.scale_factor() as f32)
                    .unwrap_or(self.scale_factor as f32);
                let mx = position.x as f32 / scale;
                let my = position.y as f32 / scale;
                let visible_count = self
                    .palette_items
                    .len()
                    .saturating_sub(self.palette_scroll_offset)
                    .min(PALETTE_MAX_ITEMS);
                let next_sel = command_palette::hit_test_command_palette(mx, my, visible_count)
                    .map(|row| self.palette_scroll_offset + row);
                if next_sel.is_some() {
                    self.set_palette_selection(next_sel);
                }
                if let Some(ref w) = self.palette_window {
                    w.set_cursor(if next_sel.is_some() {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let scale = self
                    .palette_window
                    .as_ref()
                    .map(|w| w.scale_factor() as f32)
                    .unwrap_or(self.scale_factor as f32);
                let mx = self.palette_cursor_pos.x as f32 / scale;
                let my = self.palette_cursor_pos.y as f32 / scale;
                let visible_count = self
                    .palette_items
                    .len()
                    .saturating_sub(self.palette_scroll_offset)
                    .min(PALETTE_MAX_ITEMS);
                if let Some(row) =
                    command_palette::hit_test_command_palette(mx, my, visible_count)
                {
                    let idx = self.palette_scroll_offset + row;
                    if let Some(item) = self.palette_items.get(idx).cloned() {
                        let owner_id = item
                            .tab_meta
                            .as_ref()
                            .and_then(|m| m.window_id)
                            .or(self.palette_owner_id);
                        self.close_palette_popup(true);
                        self.execute_command_action_for_window(item.action, owner_id);
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let mods = ModifierFlags::from_winit(self.modifiers);
                let primary = mods.is_shortcut_primary();
                let is_shift = mods.shift;
                let is_alt = mods.alt;
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) => {
                        self.cancel_palette_and_restore_focus();
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown) => {
                        if !self.palette_items.is_empty() {
                            let len = self.palette_items.len();
                            let next = match self.palette_selected {
                                Some(i) => (i + 1) % len,
                                None => 0,
                            };
                            self.set_palette_selection(Some(next));
                        }
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp) => {
                        if !self.palette_items.is_empty() {
                            let len = self.palette_items.len();
                            let next = match self.palette_selected {
                                Some(0) | None => len - 1,
                                Some(i) => i - 1,
                            };
                            self.set_palette_selection(Some(next));
                        }
                    }
                    PhysicalKey::Code(KeyCode::Tab) if !is_alt && self.palette_mru_cycle => {
                        self.step_mru_tab_cycle(!is_shift);
                    }
                    PhysicalKey::Code(KeyCode::Tab) if !is_alt => {
                        if !self.palette_items.is_empty() {
                            let len = self.palette_items.len();
                            let next = match (self.palette_selected, is_shift) {
                                (Some(i), false) => (i + 1) % len,
                                (None, false) => 0,
                                (Some(0) | None, true) => len - 1,
                                (Some(i), true) => i - 1,
                            };
                            self.set_palette_selection(Some(next));
                        }
                    }
                    PhysicalKey::Code(KeyCode::Home) if !primary && !is_alt => {
                        if !self.palette_items.is_empty() {
                            self.set_palette_selection(Some(0));
                        }
                    }
                    PhysicalKey::Code(KeyCode::End) if !primary && !is_alt => {
                        if !self.palette_items.is_empty() {
                            self.set_palette_selection(Some(self.palette_items.len() - 1));
                        }
                    }
                    PhysicalKey::Code(KeyCode::KeyK) if primary && !is_alt => {
                        self.toggle_palette_with_query(if is_shift { "@sekme " } else { "" });
                    }
                    PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter) => {
                        if let Some(item) = self
                            .palette_selected
                            .and_then(|i| self.palette_items.get(i))
                            .cloned()
                        {
                            let owner_id = item
                                .tab_meta
                                .as_ref()
                                .and_then(|m| m.window_id)
                                .or(self.palette_owner_id);
                            self.close_palette_popup(true);
                            self.execute_command_action_for_window(item.action, owner_id);
                        }
                    }
                    PhysicalKey::Code(key @ (KeyCode::PageUp | KeyCode::PageDown)) if !primary && !is_alt => {
                        let next = command_palette::query::page(
                            self.palette_selected,
                            self.palette_items.len(),
                            key == KeyCode::PageDown,
                        );
                        self.set_palette_selection(next);
                    }
                    PhysicalKey::Code(KeyCode::KeyV) if primary && !is_alt => {
                        if let Some(text) = crate::win_focus::clipboard_get_text() {
                            self.append_palette_text(&text);
                        }
                    }
                    PhysicalKey::Code(KeyCode::Backspace) => {
                        if self.palette_mru_cycle {
                            self.palette_mru_cycle = false;
                            self.tab_cycle = None;
                            self.palette_query = "@sekme ".to_string();
                            self.refresh_palette_items();
                        } else if command_palette::query::backspace(&mut self.palette_query, primary) {
                            self.refresh_palette_items();
                        }
                    }
                    _ => {
                        if !primary {
                            if let Some(ch) = extract_printable_text(event.text.as_deref(), &event.logical_key) {
                                self.append_palette_text(&ch);
                            }
                        }
                    }
                }
            }
            WindowEvent::Focused(false) | WindowEvent::CloseRequested => {
                self.close_palette_popup(true);
            }
            _ => {}
        }
    }

    fn render_palette_popup(&mut self) {
        let palette = self.active_palette();
        let Some(ref popup) = self.palette_window else {
            return;
        };
        let size = popup.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let scale = popup.scale_factor() as f32;

        if self
            .palette_pixmap
            .as_ref()
            .map(|p| p.width() != width || p.height() != height)
            .unwrap_or(true)
        {
            self.palette_pixmap = Pixmap::new(width, height);
        }
        let Some(ref mut pixmap) = self.palette_pixmap else {
            return;
        };
        pixmap.fill(palette.popup_bg.to_tiny_skia());
        command_palette::draw_command_palette_with_scroll(
            pixmap,
            &self.palette_query,
            &self.palette_items,
            self.palette_selected,
            self.palette_scroll_offset,
            palette.is_dark,
            scale,
        );
        if let Some(ref mut surface) = self.palette_surface {
            if let (Some(nz_w), Some(nz_h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
                let _ = surface.resize(nz_w, nz_h);
            }
            if let Ok(mut buffer) = surface.buffer_mut() {
                let buf_w = buffer.width().get() as usize;
                let buf_h = buffer.height().get() as usize;
                let rows = buf_h.min(height as usize);
                blit_pixmap_rows_to_xrgb(pixmap, &mut buffer, buf_w, rows);
                let _ = buffer.present();
            }
        }
        self.sync_palette_a11y(scale as f64);
    }

    fn execute_command_action_for_window(
        &mut self,
        action: CommandAction,
        expected_owner_id: Option<u64>,
    ) {
        match action {
            CommandAction::SwitchTab(id) => {
                self.complete_tab_switch(id, expected_owner_id, true);
            }
            CommandAction::SwitchPreviousTab => {
                self.switch_to_previous_active_tab(expected_owner_id);
            }
            CommandAction::ToggleCtrlTabMru => self.toggle_ctrl_tab_mru(),
            CommandAction::Navigate(url) => self.navigate_active(&url),
            CommandAction::NewTab => {
                let url = self.lock_browser().new_tab_target_url();
                self.create_tab(&url);
            }
            CommandAction::IncognitoTab => self.create_incognito_tab(),
            CommandAction::ToggleTheme => self.cycle_theme_mode(),
            CommandAction::ToggleVerticalTabs => self.toggle_vertical_tabs(),
            CommandAction::ToggleSplitView => self.toggle_split_view(),
            CommandAction::SnapLeft => self.snap_window(crate::win_focus::SnapSide::Left),
            CommandAction::SnapRight => self.snap_window(crate::win_focus::SnapSide::Right),
            CommandAction::ToggleFullscreen => self.toggle_fullscreen(),
            CommandAction::TogglePinActiveTab => self.toggle_pin_active_tab(),
            CommandAction::GroupActiveTab => self.group_active_tab(),
            action @ (CommandAction::AssignGroup(_) | CommandAction::RenameGroup(_) | CommandAction::ColorGroup(_)) => self.edit_group(action),
            CommandAction::OpenSettings => self.open_or_focus_internal_tab("about:settings"),
            CommandAction::OpenHistory => self.open_or_focus_internal_tab("about:history"),
            CommandAction::OpenDownloads => self.open_or_focus_internal_tab("about:downloads"),
            CommandAction::OpenVault => self.navigate_active("about:vault"),
            CommandAction::OpenBookmarks => self.open_or_focus_internal_tab("about:bookmarks"),
            CommandAction::OpenExtensions => self.open_or_focus_internal_tab("about:extensions"),
            CommandAction::OpenPerformance => self.open_or_focus_internal_tab("about:performance"),
        }
    }

    fn refresh_active_internal_page(&self, target_url: &str) {
        let refresh = {
            let browser = self.lock_browser();
            browser
                .active_tab()
                .filter(|t| navbar::internal_page_matches(&t.url, target_url))
                .map(|t| (t.id, browser.navigation_target_for_url(&t.url)))
        };
        if let Some((tab_id, target)) = refresh {
            if let Some(view) = self.webviews.get(&tab_id) {
                apply_navigation_target(view, target);
            }
        }
    }

    fn toggle_quick_panel(&mut self, kind: QuickPanelKind) {
        self.set_focused_toolbar_btn(None);
        if self.quick_panel_open && self.quick_panel_kind == Some(kind) {
            self.close_quick_panel_popup(true);
            return;
        }
        if let Some((closed_kind, closed_at)) = self.quick_panel_closed_at {
            if closed_kind == kind && closed_at.elapsed() < std::time::Duration::from_millis(220) {
                return;
            }
        }
        if self.quick_panel_open {
            self.close_quick_panel_popup(false);
        }
        self.close_menu_popup(false);
        self.close_palette_popup(false);
        self.close_omnibox();
        self.focused_bookmark_url = None;
        self.quick_panel_kind = Some(kind);
        self.quick_panel_scroll_y = 0.0;
        self.quick_panel_hovered = None;
        self.quick_panel_pressed = None;
        self.refresh_quick_panel_snapshot(kind, None);
        self.quick_panel_focused = match kind {
            QuickPanelKind::Media => media_controls::initial_media_focus_target(&self.quick_panel_media)
                .map(media_target_to_quick),
            _ => quick_panels::initial_focus_target(
                kind,
                &self.quick_panel_downloads,
                &self.quick_panel_settings,
            ),
        };
        if kind == QuickPanelKind::Media {
            if let Some(mt) = self.quick_panel_focused.and_then(quick_target_to_media) {
                self.quick_panel_scroll_y = media_controls::ensure_media_target_visible(
                    &self.quick_panel_media,
                    self.quick_panel_scroll_y,
                    mt,
                );
            }
        }
        self.quick_panel_needs_open = true;
    }

    fn refresh_quick_panel_snapshot(&mut self, kind: QuickPanelKind, notice: Option<String>) {
        match kind {
            QuickPanelKind::Downloads => {
                let snap = {
                    let browser = self.lock_browser();
                    let incognito = browser.active_tab().is_some_and(|t| t.incognito);
                    quick_panels::build_quick_downloads_snapshot_with_live(
                        &browser.profile.data.downloads,
                        |idx, item| browser.live_download_snapshot_for_index(idx, item),
                        incognito,
                        notice,
                        |path| crate::win_focus::validate_existing_file_path(path).is_some(),
                    )
                };
                self.quick_panel_downloads = snap;
                let layout =
                    quick_panels::downloads_layout(&self.quick_panel_downloads, self.quick_panel_scroll_y);
                self.quick_panel_scroll_y = layout.scroll_offset;
                if let Some(foc) = self.quick_panel_focused {
                    if !layout.can_focus(foc) {
                        self.quick_panel_focused = quick_panels::initial_focus_target(
                            kind,
                            &self.quick_panel_downloads,
                            &self.quick_panel_settings,
                        );
                    }
                }
                if let Some(hov) = self.quick_panel_hovered {
                    if layout.rect_of(hov).is_none() {
                        self.quick_panel_hovered = None;
                    }
                }
                if let Some(pressed) = self.quick_panel_pressed {
                    if layout.rect_of(pressed).is_none() {
                        self.quick_panel_pressed = None;
                    }
                }
            }
            QuickPanelKind::Settings => {
                let snap = {
                    let browser = self.lock_browser();
                    let eff = browser.effective_download_dir();
                    quick_panels::build_quick_settings_snapshot(
                        browser.profile.data.settings.theme_mode,
                        browser.profile.data.settings.vertical_tabs,
                        browser.profile.data.settings.download_dir.as_deref(),
                        &eff,
                        notice,
                    )
                };
                self.quick_panel_settings = snap;
                let layout = quick_panels::settings_layout(&self.quick_panel_settings);
                if let Some(foc) = self.quick_panel_focused {
                    if !layout.can_focus(foc) {
                        self.quick_panel_focused = quick_panels::initial_focus_target(
                            kind,
                            &self.quick_panel_downloads,
                            &self.quick_panel_settings,
                        );
                    }
                }
                if let Some(hov) = self.quick_panel_hovered {
                    if layout.rect_of(hov).is_none() {
                        self.quick_panel_hovered = None;
                    }
                }
                if let Some(pressed) = self.quick_panel_pressed {
                    if layout.rect_of(pressed).is_none() {
                        self.quick_panel_pressed = None;
                    }
                }
            }
            QuickPanelKind::Media => {
                let prev_snap = std::mem::take(&mut self.quick_panel_media);
                let snap = {
                    let browser = self.lock_browser();
                    self.media_registry.build_snapshot_with_mode(
                        browser.active_tab_id(),
                        notice,
                        self.media_legacy_controls,
                        |tab_id| {
                            browser.tab(tab_id).map(|t| MediaTabMeta {
                                title: t.title.clone(),
                                host: extract_tab_host_fast(&t.url),
                                incognito: t.incognito,
                                tab_muted: t.muted,
                            })
                        },
                    )
                };
                self.quick_panel_media = snap;
                let layout =
                    media_controls::media_panel_layout(&self.quick_panel_media, self.quick_panel_scroll_y);
                self.quick_panel_scroll_y = layout.scroll_offset;
                if let Some(foc) = self.quick_panel_focused.and_then(quick_target_to_media) {
                    let remapped = media_controls::remap_media_target(
                        &prev_snap,
                        &self.quick_panel_media,
                        foc,
                    )
                    .filter(|&t| layout.can_focus(t));
                    self.quick_panel_focused = remapped
                        .or_else(|| {
                            media_controls::initial_media_focus_target(&self.quick_panel_media)
                        })
                        .map(media_target_to_quick);
                    if let Some(mt) = remapped {
                        self.quick_panel_scroll_y = media_controls::ensure_media_target_visible(
                            &self.quick_panel_media,
                            self.quick_panel_scroll_y,
                            mt,
                        );
                    }
                }
                if let Some(hov) = self.quick_panel_hovered.and_then(quick_target_to_media) {
                    self.quick_panel_hovered = media_controls::remap_media_target(
                        &prev_snap,
                        &self.quick_panel_media,
                        hov,
                    )
                    .filter(|&t| layout.rect_of(t).is_some())
                    .map(media_target_to_quick);
                }
                if let Some(pressed) = self.quick_panel_pressed.and_then(quick_target_to_media) {
                    self.quick_panel_pressed = media_controls::remap_media_target(
                        &prev_snap,
                        &self.quick_panel_media,
                        pressed,
                    )
                    .filter(|&t| layout.rect_of(t).is_some())
                    .map(media_target_to_quick);
                }
            }
        }
        self.quick_panel_a11y_fresh_from_open = false;
        self.resize_quick_panel_window();
        if self.quick_panel_window.is_some() {
            self.quick_panel_needs_redraw = true;
        }
    }

    fn quick_panel_target_position(
        &self,
        kind: QuickPanelKind,
        main_window: &Window,
        panel_w: f32,
        panel_h: f32,
    ) -> (i32, i32) {
        let scale = main_window.scale_factor();
        let main_size = main_window.inner_size();
        let logical_w = main_size.width as f32 / scale as f32;
        let main_pos = main_window
            .inner_position()
            .or_else(|_| main_window.outer_position())
            .unwrap_or(PhysicalPosition::new(100, 50));

        let (ext_count, pins) = {
            let browser = self.lock_browser();
            (
                browser
                    .profile
                    .data
                    .extensions
                    .iter()
                    .filter(|e| e.enabled)
                    .take(MAX_TOOLBAR_EXTENSIONS)
                    .count(),
                browser.profile.data.settings.toolbar_pins,
            )
        };
        let has_media =
            self.media_registry.has_toolbar_media() || kind == QuickPanelKind::Media;
        let nav_layout = toolbar_layout_for_media(logical_w, ext_count, pins, has_media);
        let anchor = nav_layout
            .rect_of(kind.nav_control())
            .unwrap_or(nav_layout.menu);
        let monitor_bounds = main_window.current_monitor().map(|monitor| {
            let mpos = monitor.position();
            let msize = monitor.size();
            (mpos.x, mpos.y, msize.width as i32, msize.height as i32)
        });
        quick_panels::compute_quick_panel_position(
            main_pos.x,
            main_pos.y,
            scale,
            anchor,
            panel_w,
            panel_h,
            monitor_bounds,
        )
    }

    fn focus_main_window_and_webview(&self) {
        if let Some(w) = &self.window {
            crate::win_focus::focus_parent_window(w);
        }
        self.focus_active_webview();
    }

    fn quick_panel_layout_for_current(&self, kind: QuickPanelKind) -> quick_panels::QuickPanelLayout {
        if kind == QuickPanelKind::Media {
            media_layout_to_quick(media_controls::media_panel_layout(
                &self.quick_panel_media,
                self.quick_panel_scroll_y,
            ))
        } else {
            quick_panels::layout_for(
                kind,
                &self.quick_panel_downloads,
                &self.quick_panel_settings,
                self.quick_panel_scroll_y,
            )
        }
    }

    fn resize_quick_panel_window(&self) {
        let (Some(kind), Some(ref w)) = (self.quick_panel_kind, &self.quick_panel_window) else {
            return;
        };
        let layout = self.quick_panel_layout_for_current(kind);
        let scale = w.scale_factor();
        let target_w_px = (layout.width as f64 * scale).round() as u32;
        let target_h_px = (layout.height as f64 * scale).round() as u32;
        let cur_size = w.inner_size();
        let target_pos = self
            .window
            .as_ref()
            .map(|main| self.quick_panel_target_position(kind, main, layout.width, layout.height));
        let cur_pos = w.outer_position().ok().map(|p| (p.x, p.y));
        let (need_resize, need_move) = panel_resize_move_needed(
            (cur_size.width, cur_size.height),
            (target_w_px, target_h_px),
            cur_pos,
            target_pos,
        );
        if need_resize {
            let _ = w.request_inner_size(LogicalSize::new(layout.width, layout.height));
        }
        if need_move {
            if let Some((x, y)) = target_pos {
                w.set_outer_position(PhysicalPosition::new(x, y));
            }
        }
    }

    fn close_quick_panel_popup(&mut self, record_timestamp: bool) {
        self.quick_panel_needs_open = false;
        self.quick_panel_needs_redraw = false;
        let was_open = self.quick_panel_open || self.quick_panel_window.is_some();
        let closed_kind = self.quick_panel_kind.take();
        self.quick_panel_open = false;
        self.quick_panel_a11y = None;
        self.quick_panel_a11y_fresh_from_open = false;
        self.quick_panel_media_first_frame_presented = false;
        self.downloads_a11y_actions.clear();
        self.settings_a11y_actions.clear();
        self.media_a11y_actions.clear();
        self.quick_panel_surface = None;
        self.quick_panel_pixmap = None;
        self.quick_panel_row_pixmap = None;
        self.quick_panel_window = None;
        self.quick_panel_hovered = None;
        self.quick_panel_pressed = None;
        self.quick_panel_focused = None;
        self.quick_panel_scroll_y = 0.0;
        if was_open && record_timestamp {
            if let Some(kind) = closed_kind {
                self.quick_panel_closed_at = Some((kind, Instant::now()));
            }
        }
        if was_open {
            if closed_kind == Some(QuickPanelKind::Media) {
                self.unsubscribe_media_position_all();
                self.media_registry.purge_paused_non_pip();
            }
            self.sync_nchittest_geometry();
            self.request_redraw();
        }
    }

    fn close_quick_panel_and_restore_focus(&mut self) {
        let origin = self
            .quick_panel_kind
            .map(QuickPanelKind::nav_control)
            .map(ChromeHit::from_nav);
        let pre_target = self.resolve_toolbar_or_fallback_hit(origin);
        if let Some(hit) = pre_target {
            self.set_focused_toolbar_btn(Some(hit));
        } else {
            self.clear_all_chrome_focus(true);
        }
        // DestroyWindow WM_SETFOCUS göndermeden önce açan düğme odağını AccessKit'e yaz.
        self.push_main_a11y_focus_sync();
        self.close_quick_panel_popup(true);
        // Media paneli kapanınca duraklatılmış kayıtlar temizlenebildiğinden hedefi yeniden doğrula.
        let final_target = self.resolve_toolbar_or_fallback_hit(origin);
        if final_target != pre_target {
            if let Some(hit) = final_target {
                self.set_focused_toolbar_btn(Some(hit));
            } else {
                self.clear_all_chrome_focus(true);
            }
            self.push_main_a11y_focus_sync();
        }
        if final_target.is_some() {
            self.focus_parent_window_now();
        } else {
            self.focus_active_webview();
        }
        self.request_redraw();
    }

    fn open_quick_panel_popup(&mut self, event_loop: &ActiveEventLoop) {
        let Some(kind) = self.quick_panel_kind else {
            return;
        };
        let Some(main_window) = self.window.clone() else {
            self.quick_panel_kind = None;
            return;
        };
        let layout = self.quick_panel_layout_for_current(kind);
        let (x, y) =
            self.quick_panel_target_position(kind, &main_window, layout.width, layout.height);

        let mut attrs = WindowAttributes::default()
            .with_title(format!("OxiBrowser {}", kind.title_tr()))
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_inner_size(LogicalSize::new(layout.width, layout.height))
            .with_position(PhysicalPosition::new(x, y));

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
            attrs = attrs
                .with_skip_taskbar(true)
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round);
            if let Some(owner_hwnd) = crate::win_focus::raw_hwnd_isize(&main_window) {
                attrs = attrs.with_owner_window(owner_hwnd);
            }
        }

        let Ok(popup) = event_loop.create_window(attrs) else {
            self.quick_panel_kind = None;
            return;
        };
        let palette = self.active_palette();
        crate::win_focus::apply_win11_frameless_style_themed(&popup, palette.is_dark);
        let scale = popup.scale_factor();
        let (surface_kind, init_tree) = match kind {
            QuickPanelKind::Downloads => {
                let (tree, map) = crate::a11y::build_downloads_a11y_tree(
                    &self.quick_panel_downloads,
                    self.quick_panel_scroll_y,
                    self.quick_panel_focused,
                    scale,
                );
                self.downloads_a11y_actions = map;
                (crate::a11y::A11ySurfaceKind::DownloadsPanel, tree)
            }
            QuickPanelKind::Settings => {
                let (tree, map) = crate::a11y::build_settings_a11y_tree(
                    &self.quick_panel_settings,
                    self.quick_panel_focused,
                    scale,
                );
                self.settings_a11y_actions = map;
                (crate::a11y::A11ySurfaceKind::SettingsPanel, tree)
            }
            QuickPanelKind::Media => {
                let (tree, map) = crate::a11y::build_media_a11y_tree(
                    &self.quick_panel_media,
                    self.quick_panel_scroll_y,
                    self.quick_panel_focused.and_then(quick_target_to_media),
                    scale,
                );
                self.media_a11y_actions = map;
                (crate::a11y::A11ySurfaceKind::MediaPanel, tree)
            }
        };
        let gen_id = self.next_a11y_generation();
        self.quick_panel_a11y = PopupA11yHost::create(
            event_loop,
            &popup,
            surface_kind,
            gen_id,
            init_tree,
            self.a11y_proxy.clone(),
        );
        popup.set_visible(true);
        let popup = Arc::new(popup);

        let surface = self
            .context
            .as_ref()
            .and_then(|ctx| Surface::new(ctx, popup.clone()).ok())
            .or_else(|| {
                softbuffer::Context::new(popup.clone())
                    .ok()
                    .and_then(|ctx| Surface::new(&ctx, popup.clone()).ok())
            });
        let psize = popup.inner_size();
        let pixmap = Pixmap::new(psize.width.max(1), psize.height.max(1));

        self.quick_panel_window = Some(popup.clone());
        self.quick_panel_surface = surface;
        self.quick_panel_pixmap = pixmap;
        self.quick_panel_open = true;
        self.quick_panel_media_first_frame_presented = false;
        self.quick_panel_a11y_fresh_from_open = true;
        self.quick_panel_needs_redraw = false;
        self.quick_panel_cursor_pos = PhysicalPosition::new(-1.0, -1.0);
        self.sync_nchittest_geometry();
        crate::win_focus::focus_parent_window(&popup);
        popup.request_redraw();
        self.request_redraw();
    }

    fn handle_quick_panel_window_event(&mut self, event: WindowEvent) {
        let Some(kind) = self.quick_panel_kind else {
            return;
        };
        match event {
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.quick_panel_a11y_fresh_from_open = false;
                self.quick_panel_needs_redraw = true;
            }
            WindowEvent::RedrawRequested => {
                self.render_quick_panel_popup();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.quick_panel_cursor_pos = position;
                let scale = self
                    .quick_panel_window
                    .as_ref()
                    .map(|w| w.scale_factor() as f32)
                    .unwrap_or(self.scale_factor as f32);
                let mx = position.x as f32 / scale;
                let my = position.y as f32 / scale;
                let layout = self.quick_panel_layout_for_current(kind);
                let next_hover = layout.hit_test(mx, my).filter(|&t| layout.can_focus(t));
                if let Some(ref w) = self.quick_panel_window {
                    w.set_cursor(if next_hover.is_some() {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                }
                if next_hover != self.quick_panel_hovered {
                    self.quick_panel_hovered = next_hover;
                    if next_hover.is_some() {
                        self.quick_panel_focused = next_hover;
                    }
                    self.quick_panel_a11y_fresh_from_open = false;
                    self.quick_panel_needs_redraw = true;
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.quick_panel_hovered.is_some() {
                    self.quick_panel_hovered = None;
                    self.quick_panel_needs_redraw = true;
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if matches!(kind, QuickPanelKind::Downloads | QuickPanelKind::Media) {
                    let scale = self
                        .quick_panel_window
                        .as_ref()
                        .map(|w| w.scale_factor() as f32)
                        .unwrap_or(self.scale_factor as f32);
                    let scroll_delta = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y * 36.0,
                        MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / scale,
                    };
                    let layout = self.quick_panel_layout_for_current(kind);
                    let next = (layout.scroll_offset - scroll_delta).clamp(0.0, layout.max_scroll);
                    if (next - self.quick_panel_scroll_y).abs() > 0.01 {
                        self.quick_panel_scroll_y = next;
                        self.quick_panel_a11y_fresh_from_open = false;
                        self.quick_panel_needs_redraw = true;
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let scale = self
                    .quick_panel_window
                    .as_ref()
                    .map(|w| w.scale_factor() as f32)
                    .unwrap_or(self.scale_factor as f32);
                let mx = self.quick_panel_cursor_pos.x as f32 / scale;
                let my = self.quick_panel_cursor_pos.y as f32 / scale;
                let layout = self.quick_panel_layout_for_current(kind);
                self.quick_panel_pressed = layout.hit_test(mx, my).filter(|&t| layout.can_focus(t));
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let pressed = self.quick_panel_pressed.take();
                let scale = self
                    .quick_panel_window
                    .as_ref()
                    .map(|w| w.scale_factor() as f32)
                    .unwrap_or(self.scale_factor as f32);
                let mx = self.quick_panel_cursor_pos.x as f32 / scale;
                let my = self.quick_panel_cursor_pos.y as f32 / scale;
                let layout = self.quick_panel_layout_for_current(kind);
                if let Some(target) = layout.hit_test(mx, my).filter(|&t| layout.can_focus(t)) {
                    if pressed == Some(target) {
                        if kind == QuickPanelKind::Media && !self.media_legacy_controls {
                            match target {
                                QuickPanelTarget::MediaSeekBar(pos) => {
                                    if let (Some(rect), Some(row)) = (
                                        layout.rect_of(target),
                                        self.quick_panel_media.rows.get(pos),
                                    ) {
                                        if let Some(ms) =
                                            media_controls::media_seek_x_to_ms(row, rect, mx)
                                        {
                                            self.execute_quick_panel_action(
                                                QuickPanelAction::MediaSeekTo {
                                                    pos,
                                                    position_ms: ms,
                                                },
                                            );
                                        }
                                    }
                                    return;
                                }
                                QuickPanelTarget::MediaVolumeBar(pos) => {
                                    if let Some(rect) = layout.rect_of(target) {
                                        let pct = media_controls::media_volume_x_to_pct(rect, mx);
                                        self.execute_quick_panel_action(
                                            QuickPanelAction::MediaSetVolume {
                                                pos,
                                                volume_pct: pct,
                                            },
                                        );
                                    }
                                    return;
                                }
                                _ => {}
                            }
                        }
                        self.activate_quick_panel_target(target);
                    }
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let mods = ModifierFlags::from_winit(self.modifiers);
                let primary = mods.is_shortcut_primary();
                let is_shift = mods.shift;
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) => {
                        self.close_quick_panel_and_restore_focus();
                    }
                    PhysicalKey::Code(KeyCode::KeyJ) if primary => {
                        self.close_quick_panel_popup(true);
                        self.open_or_focus_internal_tab("about:downloads");
                        self.focus_main_window_and_webview();
                    }
                    PhysicalKey::Code(KeyCode::Comma) if primary => {
                        self.close_quick_panel_popup(true);
                        self.open_or_focus_internal_tab("about:settings");
                        self.focus_main_window_and_webview();
                    }
                    PhysicalKey::Code(KeyCode::Tab) => {
                        let layout = self.quick_panel_layout_for_current(kind);
                        if let Some(next) = layout.step_focus(self.quick_panel_focused, !is_shift) {
                            self.quick_panel_focused = Some(next);
                            if kind == QuickPanelKind::Downloads {
                                self.quick_panel_scroll_y = quick_panels::ensure_target_visible(
                                    &self.quick_panel_downloads,
                                    self.quick_panel_scroll_y,
                                    next,
                                );
                            } else if kind == QuickPanelKind::Media {
                                if let Some(mt) = quick_target_to_media(next) {
                                    self.quick_panel_scroll_y =
                                        media_controls::ensure_media_target_visible(
                                            &self.quick_panel_media,
                                            self.quick_panel_scroll_y,
                                            mt,
                                        );
                                }
                            }
                            self.quick_panel_a11y_fresh_from_open = false;
                            self.quick_panel_needs_redraw = true;
                        }
                    }
                    PhysicalKey::Code(
                        KeyCode::ArrowDown | KeyCode::ArrowRight | KeyCode::ArrowUp | KeyCode::ArrowLeft,
                    ) => {
                        let is_horizontal = matches!(
                            event.physical_key,
                            PhysicalKey::Code(KeyCode::ArrowLeft | KeyCode::ArrowRight)
                        );
                        let forward = matches!(
                            event.physical_key,
                            PhysicalKey::Code(KeyCode::ArrowDown | KeyCode::ArrowRight)
                        );
                        if kind == QuickPanelKind::Media && !self.media_legacy_controls && is_horizontal {
                            match self.quick_panel_focused {
                                Some(QuickPanelTarget::MediaSeekBar(pos)) => {
                                    self.execute_quick_panel_action(if forward {
                                        QuickPanelAction::MediaSeekForward10(pos)
                                    } else {
                                        QuickPanelAction::MediaSeekBack10(pos)
                                    });
                                    return;
                                }
                                Some(QuickPanelTarget::MediaVolumeBar(pos)) => {
                                    self.execute_quick_panel_action(
                                        QuickPanelAction::MediaStepVolume { pos, up: forward },
                                    );
                                    return;
                                }
                                _ => {}
                            }
                        }
                        let layout = self.quick_panel_layout_for_current(kind);
                        if let Some(next) = layout.step_focus(self.quick_panel_focused, forward) {
                            self.quick_panel_focused = Some(next);
                            if kind == QuickPanelKind::Downloads {
                                self.quick_panel_scroll_y = quick_panels::ensure_target_visible(
                                    &self.quick_panel_downloads,
                                    self.quick_panel_scroll_y,
                                    next,
                                );
                            } else if kind == QuickPanelKind::Media {
                                if let Some(mt) = quick_target_to_media(next) {
                                    self.quick_panel_scroll_y =
                                        media_controls::ensure_media_target_visible(
                                            &self.quick_panel_media,
                                            self.quick_panel_scroll_y,
                                            mt,
                                        );
                                }
                            }
                            self.quick_panel_a11y_fresh_from_open = false;
                            self.quick_panel_needs_redraw = true;
                        }
                    }
                    PhysicalKey::Code(KeyCode::Home | KeyCode::End) => {
                        let is_home = event.physical_key == PhysicalKey::Code(KeyCode::Home);
                        if kind == QuickPanelKind::Media && !self.media_legacy_controls {
                            match self.quick_panel_focused {
                                Some(QuickPanelTarget::MediaSeekBar(pos)) => {
                                    if let Some(row) = self.quick_panel_media.rows.get(pos) {
                                        if row.can_seek_absolute() {
                                            let target_ms = if is_home {
                                                row.seekable_ranges.first().map(|r| r.start_ms)
                                            } else {
                                                row.seekable_ranges.last().map(|r| r.end_ms)
                                            };
                                            if let Some(ms) = target_ms {
                                                self.execute_quick_panel_action(
                                                    QuickPanelAction::MediaSeekTo {
                                                        pos,
                                                        position_ms: ms,
                                                    },
                                                );
                                            }
                                        }
                                    }
                                    return;
                                }
                                Some(QuickPanelTarget::MediaVolumeBar(pos)) => {
                                    self.execute_quick_panel_action(
                                        QuickPanelAction::MediaSetVolume {
                                            pos,
                                            volume_pct: if is_home {
                                                media_controls::MEDIA_MIN_VOLUME_PCT
                                            } else {
                                                media_controls::MEDIA_MAX_VOLUME_PCT
                                            },
                                        },
                                    );
                                    return;
                                }
                                _ => {}
                            }
                        }
                        let layout = self.quick_panel_layout_for_current(kind);
                        let next = if is_home {
                            layout.step_focus(None, true)
                        } else {
                            layout.step_focus(None, false)
                        };
                        if let Some(target) = next {
                            self.quick_panel_focused = Some(target);
                            if kind == QuickPanelKind::Downloads {
                                self.quick_panel_scroll_y = quick_panels::ensure_target_visible(
                                    &self.quick_panel_downloads,
                                    self.quick_panel_scroll_y,
                                    target,
                                );
                            } else if kind == QuickPanelKind::Media {
                                if let Some(mt) = quick_target_to_media(target) {
                                    self.quick_panel_scroll_y =
                                        media_controls::ensure_media_target_visible(
                                            &self.quick_panel_media,
                                            self.quick_panel_scroll_y,
                                            mt,
                                        );
                                }
                            }
                            self.quick_panel_a11y_fresh_from_open = false;
                            self.quick_panel_needs_redraw = true;
                        }
                    }
                    PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space) => {
                        if let Some(target) = self.quick_panel_focused.or(self.quick_panel_hovered) {
                            self.activate_quick_panel_target(target);
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::Focused(false) | WindowEvent::CloseRequested => {
                self.close_quick_panel_popup(true);
            }
            _ => {}
        }
    }

    fn activate_quick_panel_target(&mut self, target: QuickPanelTarget) {
        if let Some(action) =
            quick_panels::resolve_target_action(target, &self.quick_panel_downloads)
        {
            self.execute_quick_panel_action(action);
        }
    }

    fn execute_quick_panel_action(&mut self, action: QuickPanelAction) {
        match action {
            QuickPanelAction::Close => {
                self.close_quick_panel_and_restore_focus();
            }
            QuickPanelAction::CancelDownload {
                op_id,
                source_idx,
                identity,
            } => {
                self.handle_cancel_download(Some(op_id), None, Some((source_idx, identity)));
            }
            QuickPanelAction::RevealDownload {
                source_idx,
                identity,
            } => {
                let outcome = {
                    let mut browser = self.lock_browser();
                    let valid = browser
                        .profile
                        .data
                        .downloads
                        .get(source_idx)
                        .is_some_and(|item| identity.matches(item));
                    if !valid {
                        None
                    } else {
                        let ok = browser.reveal_download_in_folder(source_idx);
                        Some((ok, browser.status_message.clone()))
                    }
                };
                match outcome {
                    None => {
                        self.refresh_quick_panel_snapshot(
                            QuickPanelKind::Downloads,
                            Some("Liste güncellendi, lütfen tekrar deneyin".to_string()),
                        );
                    }
                    Some((false, msg)) => {
                        self.refresh_quick_panel_snapshot(QuickPanelKind::Downloads, Some(msg));
                    }
                    Some((true, msg)) => {
                        self.refresh_quick_panel_snapshot(QuickPanelKind::Downloads, Some(msg));
                    }
                }
            }
            QuickPanelAction::RemoveDownload {
                source_idx,
                identity,
            } => {
                let removed = {
                    let mut browser = self.lock_browser();
                    let valid = browser.profile.data.downloads.get(source_idx).is_some_and(
                        |item| {
                            identity.matches(item)
                                && item.state != crate::browser::DownloadState::InProgress
                        },
                    );
                    valid && browser.delete_download_at(source_idx)
                };
                if removed {
                    self.quick_panel_download_dirty.store(true, std::sync::atomic::Ordering::Release);
                    self.refresh_quick_panel_snapshot(
                        QuickPanelKind::Downloads,
                        Some("Kayıt listeden kaldırıldı (dosya diskte korundu)".to_string()),
                    );
                    self.request_redraw();
                } else {
                    self.refresh_quick_panel_snapshot(
                        QuickPanelKind::Downloads,
                        Some("Liste güncellendi, lütfen tekrar deneyin".to_string()),
                    );
                }
            }
            QuickPanelAction::ClearCompletedDownloads => {
                let removed = self.lock_browser().clear_completed_downloads();
                if removed > 0 {
                    self.quick_panel_download_dirty.store(true, std::sync::atomic::Ordering::Release);
                }
                self.refresh_quick_panel_snapshot(
                    QuickPanelKind::Downloads,
                    Some(format!("{removed} tamamlanan kayıt listeden temizlendi")),
                );
                self.request_redraw();
            }
            QuickPanelAction::OpenFullDownloads => {
                self.close_quick_panel_popup(true);
                self.open_or_focus_internal_tab("about:downloads");
                self.focus_main_window_and_webview();
            }
            QuickPanelAction::SetTheme(mode) => {
                self.set_theme_mode(mode);
            }
            QuickPanelAction::ToggleVerticalTabs => {
                self.toggle_vertical_tabs();
            }
            QuickPanelAction::PickDownloadDir => {
                self.close_quick_panel_popup(false);
                if let Ok(mut flag) = self.pending_pick_download_dir.lock() {
                    *flag = true;
                }
            }
            QuickPanelAction::ResetDownloadDir => {
                let notice = {
                    let mut browser = self.lock_browser();
                    match browser.set_download_dir(None) {
                        Ok(_) => "Varsayılan indirme klasörüne dönüldü".to_string(),
                        Err(err) => err,
                    }
                };
                self.refresh_active_internal_page("about:settings");
                self.refresh_quick_panel_snapshot(QuickPanelKind::Settings, Some(notice));
                self.request_redraw();
            }
            QuickPanelAction::OpenFullSettings => {
                self.close_quick_panel_popup(true);
                self.open_or_focus_internal_tab("about:settings");
                self.focus_main_window_and_webview();
            }
            QuickPanelAction::MediaSelect(pos) => {
                if let Some(row) = self.quick_panel_media.rows.get(pos).cloned() {
                    if self.media_registry.select(row.key) {
                        self.refresh_quick_panel_snapshot(QuickPanelKind::Media, None);
                        self.sync_media_position_subscription(false);
                    }
                }
            }
            QuickPanelAction::MediaReturn(pos) => {
                let Some(row) = self.quick_panel_media.rows.get(pos).cloned() else {
                    self.refresh_quick_panel_snapshot(
                        QuickPanelKind::Media,
                        Some("Oynatıcı listesi güncellendi".to_string()),
                    );
                    return;
                };
                let (owner_id, switch_res) = {
                    let mut browser = self.lock_browser();
                    let owner = browser.window_owner_id();
                    let res = browser.switch_to_tab_id_for_window(owner, row.key.tab_id);
                    if res.found {
                        browser.persist_session_ui();
                    }
                    (owner, res)
                };
                if !switch_res.found {
                    self.media_registry.clear_tab(row.key.tab_id);
                    self.refresh_quick_panel_snapshot(
                        QuickPanelKind::Media,
                        Some("Kaynak sekme artık açık değil".to_string()),
                    );
                    self.request_redraw();
                    return;
                }
                let _ = owner_id;
                self.close_quick_panel_popup(true);
                self.sync_webviews();
                self.tab_scroll_follow_active = true;
                self.sidebar_scroll_follow_active = true;
                self.reconcile_palette_after_tab_change();
                self.refresh_autofill_banner_force();
                self.focus_main_window_and_webview();
                self.request_redraw();
            }
            QuickPanelAction::MediaPlayPause(pos) => {
                self.dispatch_media_row_command(pos, MediaCommand::TogglePlay);
            }
            QuickPanelAction::MediaMute(pos) => {
                let Some(row) = self.quick_panel_media.rows.get(pos).cloned() else {
                    self.refresh_quick_panel_snapshot(
                        QuickPanelKind::Media,
                        Some("Oynatıcı listesi güncellendi".to_string()),
                    );
                    return;
                };
                let next_muted = !row.muted;
                if !next_muted && row.tab_muted {
                    self.set_tab_muted(row.key.tab_id, false);
                }
                self.dispatch_media_row_command(pos, MediaCommand::SetMuted(next_muted));
            }
            QuickPanelAction::MediaPip(pos) => {
                self.dispatch_media_row_command(pos, MediaCommand::TogglePip);
            }
            QuickPanelAction::MediaSeekBack10(pos) => {
                self.dispatch_media_row_command(
                    pos,
                    MediaCommand::SeekByMs(-media_controls::MEDIA_SEEK_STEP_MS),
                );
            }
            QuickPanelAction::MediaSeekForward10(pos) => {
                self.dispatch_media_row_command(
                    pos,
                    MediaCommand::SeekByMs(media_controls::MEDIA_SEEK_STEP_MS),
                );
            }
            QuickPanelAction::MediaSeekTo { pos, position_ms } => {
                self.dispatch_media_row_command(pos, MediaCommand::SeekToMs(position_ms));
            }
            QuickPanelAction::MediaSetVolume { pos, volume_pct } => {
                let Some(row) = self.quick_panel_media.rows.get(pos).cloned() else {
                    self.refresh_quick_panel_snapshot(
                        QuickPanelKind::Media,
                        Some("Oynatıcı listesi güncellendi".to_string()),
                    );
                    return;
                };
                let clamped = volume_pct.min(media_controls::MEDIA_MAX_VOLUME_PCT);
                if clamped > 0 && row.tab_muted {
                    self.set_tab_muted(row.key.tab_id, false);
                }
                self.dispatch_media_row_command(pos, MediaCommand::SetVolumePct(clamped));
            }
            QuickPanelAction::MediaStepVolume { pos, up } => {
                let Some(row) = self.quick_panel_media.rows.get(pos).cloned() else {
                    self.refresh_quick_panel_snapshot(
                        QuickPanelKind::Media,
                        Some("Oynatıcı listesi güncellendi".to_string()),
                    );
                    return;
                };
                let base = if row.muted { 0 } else { row.volume_pct };
                let next = if up {
                    base.saturating_add(media_controls::MEDIA_VOLUME_STEP_PCT)
                        .min(media_controls::MEDIA_MAX_VOLUME_PCT)
                } else {
                    base.saturating_sub(media_controls::MEDIA_VOLUME_STEP_PCT)
                };
                if next > 0 && row.tab_muted {
                    self.set_tab_muted(row.key.tab_id, false);
                }
                self.dispatch_media_row_command(pos, MediaCommand::SetVolumePct(next));
            }
            QuickPanelAction::MediaSpeedDown(pos) => {
                let Some(row) = self.quick_panel_media.rows.get(pos).cloned() else {
                    return;
                };
                if let Some(next_bps) =
                    media_controls::step_playback_rate_bps(row.playback_rate_bps, false)
                {
                    self.dispatch_media_row_command(
                        pos,
                        MediaCommand::SetPlaybackRateBps(next_bps),
                    );
                }
            }
            QuickPanelAction::MediaSpeedUp(pos) => {
                let Some(row) = self.quick_panel_media.rows.get(pos).cloned() else {
                    return;
                };
                if let Some(next_bps) =
                    media_controls::step_playback_rate_bps(row.playback_rate_bps, true)
                {
                    self.dispatch_media_row_command(
                        pos,
                        MediaCommand::SetPlaybackRateBps(next_bps),
                    );
                }
            }
        }
    }

    fn sync_active_media_pos_filter(&self) {
        if let Ok(mut filter) = self.active_media_pos_filter.lock() {
            *filter = self.media_position_coordinator.active_filter();
        }
    }

    fn sync_media_position_subscription(&mut self, reconnect: bool) {
        let panel_ready = media_controls::media_panel_ready_for_position_sub(
            self.quick_panel_open,
            self.quick_panel_kind == Some(QuickPanelKind::Media),
            self.quick_panel_media_first_frame_presented,
            self.media_position_updates_enabled,
        );
        let selected = panel_ready
            .then(|| self.media_registry.selected_key().cloned())
            .flatten();
        let ops = self.media_position_coordinator.sync(
            panel_ready,
            self.media_position_updates_enabled,
            selected,
            reconnect,
            Instant::now(),
        );
        self.sync_active_media_pos_filter();
        if let Some((old_key, old_sub_id)) = ops.unsubscribe {
            if let Ok(mut q) = self.pending_media_positions.lock() {
                q.clear_tab(old_key.tab_id);
            }
            if let Some(webview) = self.webviews.get(&old_key.tab_id) {
                if let Some(script) = media_controls::build_media_position_unsub_script(
                    &old_key.doc_id,
                    &old_key.media_id,
                    old_sub_id,
                ) {
                    let _ = webview.evaluate_script(&script);
                }
            }
        }
        if let Some((key, sub_id, ttl_ms)) = ops.subscribe {
            if let Some(webview) = self.webviews.get(&key.tab_id) {
                if let Some(script) = media_controls::build_media_position_sub_script(
                    &key.doc_id,
                    &key.media_id,
                    sub_id,
                    ttl_ms,
                ) {
                    let _ = webview.evaluate_script(&script);
                }
            }
        }
    }

    fn unsubscribe_media_position_all(&mut self) {
        if let Ok(mut q) = self.pending_media_positions.lock() {
            q.clear_all();
        }
        let old = self.media_position_coordinator.take_all();
        self.sync_active_media_pos_filter();
        if let Some((old_key, old_sub_id)) = old {
            if let Some(webview) = self.webviews.get(&old_key.tab_id) {
                if let Some(script) = media_controls::build_media_position_unsub_script(
                    &old_key.doc_id,
                    &old_key.media_id,
                    old_sub_id,
                ) {
                    let _ = webview.evaluate_script(&script);
                }
            }
        }
    }

    fn unsubscribe_media_position_for_tab(&mut self, tab_id: u32) {
        if let Ok(mut q) = self.pending_media_positions.lock() {
            q.clear_tab(tab_id);
        }
        let old = self.media_position_coordinator.clear_for_tab(tab_id);
        self.sync_active_media_pos_filter();
        if let Some((old_key, old_sub_id)) = old {
            if let Some(webview) = self.webviews.get(&old_key.tab_id) {
                if let Some(script) = media_controls::build_media_position_unsub_script(
                    &old_key.doc_id,
                    &old_key.media_id,
                    old_sub_id,
                ) {
                    let _ = webview.evaluate_script(&script);
                }
            }
        }
    }

    fn dispatch_media_row_command(&mut self, pos: usize, mut command: MediaCommand) {
        if !command.is_valid() {
            self.refresh_quick_panel_snapshot(
                QuickPanelKind::Media,
                Some("Medya işlemi tamamlanamadı".to_string()),
            );
            return;
        }
        if !command.is_phase48_basic() && self.media_legacy_controls {
            self.refresh_quick_panel_snapshot(
                QuickPanelKind::Media,
                Some("Bu denetim temel modda devre dışı".to_string()),
            );
            return;
        }
        let Some(row) = self.quick_panel_media.rows.get(pos).cloned() else {
            self.refresh_quick_panel_snapshot(
                QuickPanelKind::Media,
                Some("Oynatıcı listesi güncellendi".to_string()),
            );
            return;
        };
        if command == MediaCommand::TogglePip && !row.pip_supported {
            self.refresh_quick_panel_snapshot(
                QuickPanelKind::Media,
                Some(media_controls::media_action_failure_message_tr(
                    command.wire_name(),
                    "unsupported",
                )),
            );
            return;
        }
        match command {
            MediaCommand::SeekByMs(_) if !row.can_seek_relative() => {
                self.refresh_quick_panel_snapshot(
                    QuickPanelKind::Media,
                    Some(media_controls::media_action_failure_message_tr(
                        command.wire_name(),
                        "unsupported",
                    )),
                );
                return;
            }
            MediaCommand::SeekToMs(ms) => {
                let Some(clamped) = row
                    .can_seek_absolute()
                    .then(|| {
                        media_controls::clamp_absolute_seek_ms(
                            ms,
                            &row.seekable_ranges,
                            row.duration_ms,
                        )
                    })
                    .flatten()
                else {
                    self.refresh_quick_panel_snapshot(
                        QuickPanelKind::Media,
                        Some(media_controls::media_action_failure_message_tr(
                            command.wire_name(),
                            "unsupported",
                        )),
                    );
                    return;
                };
                command = MediaCommand::SeekToMs(clamped);
            }
            MediaCommand::SetPlaybackRateBps(_) if !row.can_change_rate() => {
                self.refresh_quick_panel_snapshot(
                    QuickPanelKind::Media,
                    Some(media_controls::media_action_failure_message_tr(
                        command.wire_name(),
                        "unsupported",
                    )),
                );
                return;
            }
            _ => {}
        }
        let tab_is_http = {
            let browser = self.lock_browser();
            browser.tab(row.key.tab_id).is_some_and(|t| {
                let lower = t.url.trim().to_ascii_lowercase();
                lower.starts_with("http://") || lower.starts_with("https://")
            })
        };
        if !tab_is_http || !self.media_registry.contains_key(&row.key) {
            self.media_registry.remove_player(&row.key);
            self.refresh_quick_panel_snapshot(
                QuickPanelKind::Media,
                Some(media_controls::media_action_failure_message_tr(
                    command.wire_name(),
                    "not-found",
                )),
            );
            self.sync_media_position_subscription(false);
            self.request_redraw();
            return;
        }
        let Some(webview) = self.webviews.get(&row.key.tab_id) else {
            self.media_registry.remove_player(&row.key);
            self.refresh_quick_panel_snapshot(
                QuickPanelKind::Media,
                Some("Kaynak sekme uyku modunda; önce sekmeye dönün".to_string()),
            );
            self.sync_media_position_subscription(false);
            self.request_redraw();
            return;
        };
        let Some(script) =
            media_controls::build_media_action_script(&row.key.doc_id, &row.key.media_id, command)
        else {
            self.refresh_quick_panel_snapshot(
                QuickPanelKind::Media,
                Some(media_controls::media_action_failure_message_tr(
                    command.wire_name(),
                    "not-found",
                )),
            );
            return;
        };
        if webview.evaluate_script(&script).is_err() {
            self.refresh_quick_panel_snapshot(
                QuickPanelKind::Media,
                Some(media_controls::media_action_failure_message_tr(
                    command.wire_name(),
                    "failed",
                )),
            );
            return;
        }
        if self.media_registry.select(row.key)
            && self.quick_panel_open
            && self.quick_panel_kind == Some(QuickPanelKind::Media)
        {
            self.refresh_quick_panel_snapshot(QuickPanelKind::Media, None);
            self.sync_media_position_subscription(false);
        }
    }

    fn render_quick_panel_popup(&mut self) {
        let Some(kind) = self.quick_panel_kind else {
            return;
        };
        let palette = self.active_palette();
        let Some(ref popup) = self.quick_panel_window else {
            return;
        };
        let size = popup.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let scale = popup.scale_factor() as f32;

        let pixmap_resized = self
            .quick_panel_pixmap
            .as_ref()
            .map(|p| p.width() != width || p.height() != height)
            .unwrap_or(true);
        if pixmap_resized {
            self.quick_panel_pixmap = Pixmap::new(width, height);
        }
        let Some(ref mut pixmap) = self.quick_panel_pixmap else {
            return;
        };
        pixmap.fill(palette.popup_bg.to_tiny_skia());
        match kind {
            QuickPanelKind::Downloads => quick_panels::draw_downloads_panel(
                pixmap,
                &self.quick_panel_downloads,
                self.quick_panel_scroll_y,
                self.quick_panel_hovered,
                self.quick_panel_focused,
                scale,
                &palette,
                &mut self.quick_panel_row_pixmap,
            ),
            QuickPanelKind::Settings => quick_panels::draw_settings_panel(
                pixmap,
                &self.quick_panel_settings,
                self.quick_panel_hovered,
                self.quick_panel_focused,
                scale,
                &palette,
            ),
            QuickPanelKind::Media => media_controls::draw_media_panel(
                pixmap,
                &self.quick_panel_media,
                self.quick_panel_scroll_y,
                self.quick_panel_hovered.and_then(quick_target_to_media),
                self.quick_panel_focused.and_then(quick_target_to_media),
                scale,
                &palette,
                &mut self.quick_panel_row_pixmap,
            ),
        }
        let mut presented = false;
        if let Some(ref mut surface) = self.quick_panel_surface {
            // The pixmap can already match the popup on the first frame, even
            // though the newly created softbuffer surface has no size yet.
            if surface.resize(width.try_into().unwrap(), height.try_into().unwrap()).is_err() {
                return;
            }
            if let Ok(mut buffer) = surface.buffer_mut() {
                let stride = buffer.width().get() as usize;
                let rows = buffer.height().get().min(height) as usize;
                blit_pixmap_rows_to_xrgb(pixmap, &mut buffer, stride, rows);
                if buffer.present().is_ok() {
                    presented = true;
                }
            }
        }
        if !std::mem::take(&mut self.quick_panel_a11y_fresh_from_open) {
            self.sync_quick_panel_a11y(kind, scale as f64);
        }
        if presented
            && kind == QuickPanelKind::Media
            && !self.quick_panel_media_first_frame_presented
        {
            self.quick_panel_media_first_frame_presented = true;
            self.sync_media_position_subscription(false);
        }
    }

    fn drain_pending_favicon_events(&mut self) {
        let requests: Vec<(u32, String, String)> = self
            .pending_favicon_requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain(..)
            .collect();
        let mut notifier: Option<favicon_cache::FaviconNotifier> = None;
        for (tab_id, source_url, url) in requests {
            let host = {
                let browser = self.lock_browser();
                favicon_request_allowed(
                    browser.tab(tab_id),
                    browser.active_tab_id() == Some(tab_id),
                    &source_url,
                    &url,
                )
            };
            let Some(host) = host else {
                continue;
            };
            if self.favicon_cache.get(&host).is_some()
                || self.favicon_cache.is_failed(&host)
                || self.pending_favicon_hosts.contains(&host)
                || self.pending_favicon_hosts.len() >= FAVICON_MAX_IN_FLIGHT
            {
                continue;
            }
            let on_complete = Arc::clone(notifier.get_or_insert_with(|| {
                let proxy = self.a11y_proxy.clone();
                Arc::new(move || {
                    let _ = proxy.send_event(AppEvent::FaviconReady);
                })
            }));
            if self.favicon_fetcher.spawn_with_notifier(
                tab_id,
                host.clone(),
                url,
                self.pending_favicon_results.clone(),
                on_complete,
            ) {
                self.pending_favicon_hosts.insert(host);
            } else if self.favicon_fetcher.init_failed() {
                self.favicon_cache.insert_failure(&host);
            }
        }

        let results: Vec<FaviconFetchResult> = self
            .pending_favicon_results
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain(..)
            .collect();
        let mut updated = false;
        for (tab_id, host, icon) in results {
            self.pending_favicon_hosts.remove(&host);
            let store_ok = {
                let browser = self.lock_browser();
                should_store_favicon_result(browser.tab(tab_id), &host)
            };
            if !store_ok {
                continue;
            }
            if let Some(pixmap) = icon {
                self.favicon_cache.insert(&host, pixmap);
                updated = true;
            } else {
                self.favicon_cache.insert_failure(&host);
            }
        }
        if updated {
            self.request_redraw();
        }
    }

    fn drain_pending_media_audio(&mut self) {
        let resync_ids: Vec<u32> = match self.pending_audio_resync.lock() {
            Ok(mut q) => q.drain().collect(),
            Err(_) => Vec::new(),
        };
        let mut events: Vec<(u32, bool, bool)> = match self.pending_media_audio.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => Vec::new(),
        };
        if !resync_ids.is_empty() {
            let muted_flags: Vec<(u32, bool)> = {
                let browser = self.lock_browser();
                resync_ids
                    .iter()
                    .filter_map(|&id| browser.tab(id).map(|t| (id, t.muted)))
                    .collect()
            };
            for (tab_id, is_muted) in muted_flags {
                let Some(webview) = self.webviews.get(&tab_id) else {
                    continue;
                };
                #[cfg(windows)]
                let (native_audio, native_mute) = self
                    .webview_states
                    .get(&tab_id)
                    .map(|s| (s.native_audio_supported, s.native_mute_supported))
                    .unwrap_or((false, false));
                #[cfg(not(windows))]
                let (native_audio, native_mute) = (false, false);

                #[cfg(windows)]
                if native_audio {
                    if let Some(playing) = query_webview_native_playing_audio(webview) {
                        let _ = webview.evaluate_script(js_set_dom_audio_enabled_script(false));
                        events.push((tab_id, playing, true));
                    }
                }
                let _ = native_audio;
                if is_muted && !native_mute {
                    let _ = webview.evaluate_script(&js_mute_tab_script(true));
                }
            }
        }
        if events.is_empty() {
            return;
        }
        let mut changed = false;
        let mut memory_updates = Vec::new();
        {
            let mut browser = self.lock_browser();
            for (tab_id, audible, is_native) in events {
                if !self.webviews.contains_key(&tab_id) {
                    continue;
                }
                #[cfg(windows)]
                let native_audio_supported = self
                    .webview_states
                    .get(&tab_id)
                    .is_some_and(|s| s.native_audio_supported);
                #[cfg(not(windows))]
                let native_audio_supported = false;
                if !should_apply_audio_signal(native_audio_supported, is_native) {
                    continue;
                }
                if let Some(tab) = browser.tab_mut(tab_id) {
                    if tab.audible != audible {
                        tab.audible = audible;
                        changed = true;
                        memory_updates.push((tab_id, audible));
                    }
                }
            }
        }
        if changed {
            let protected_updates: Vec<(u32, bool)> = memory_updates
                .into_iter()
                .map(|(tab_id, audible)| {
                    (tab_id, audible || self.media_registry.is_tab_protected(tab_id))
                })
                .collect();
            self.update_background_memory_for_audio(&protected_updates);
            if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Media) {
                self.refresh_quick_panel_snapshot(QuickPanelKind::Media, None);
            }
            self.request_redraw();
        }
    }

    fn reset_media_for_tab(&mut self, tab_id: u32) {
        if let Ok(mut q) = self.pending_media_events.lock() {
            q.clear_tab(tab_id);
        }
        if let Ok(mut q) = self.pending_media_positions.lock() {
            q.clear_tab(tab_id);
        }
        if let Ok(mut q) = self.pending_media_resets.lock() {
            q.remove(&tab_id);
        }
        if let Ok(mut q) = self.pending_media_results.lock() {
            q.retain(|r| r.tab_id != tab_id);
        }
        self.unsubscribe_media_position_for_tab(tab_id);
        if self.media_registry.reset_tab(tab_id) {
            if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Media) {
                self.refresh_quick_panel_snapshot(QuickPanelKind::Media, None);
                self.sync_media_position_subscription(false);
            }
            self.request_redraw();
        }
    }

    fn clear_media_for_tab(&mut self, tab_id: u32) {
        if let Ok(mut q) = self.pending_media_events.lock() {
            q.clear_tab(tab_id);
        }
        if let Ok(mut q) = self.pending_media_positions.lock() {
            q.clear_tab(tab_id);
        }
        if let Ok(mut q) = self.pending_media_resets.lock() {
            q.remove(&tab_id);
        }
        if let Ok(mut q) = self.pending_media_results.lock() {
            q.retain(|r| r.tab_id != tab_id);
        }
        self.unsubscribe_media_position_for_tab(tab_id);
        if self.media_registry.clear_tab(tab_id) {
            if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Media) {
                self.refresh_quick_panel_snapshot(QuickPanelKind::Media, None);
                self.sync_media_position_subscription(false);
            }
            self.request_redraw();
        }
    }

    fn drain_pending_media_state(&mut self) {
        let resets: HashSet<u32> = match self.pending_media_resets.lock() {
            Ok(mut q) => q.drain().collect(),
            Err(_) => HashSet::new(),
        };
        let events: Vec<MediaIpcEvent> = match self.pending_media_events.lock() {
            Ok(mut q) => q.drain(),
            Err(_) => Vec::new(),
        };
        let positions: Vec<MediaPositionEvent> = match self.pending_media_positions.lock() {
            Ok(mut q) => q.drain(),
            Err(_) => Vec::new(),
        };
        let results: Vec<MediaActionResult> = match self.pending_media_results.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => Vec::new(),
        };
        let retain_paused = media_controls::should_retain_paused_media(
            self.quick_panel_open,
            self.quick_panel_needs_open,
            self.quick_panel_kind == Some(QuickPanelKind::Media),
        );
        let ready_for_pos = media_controls::media_panel_ready_for_position_sub(
            self.quick_panel_open,
            self.quick_panel_kind == Some(QuickPanelKind::Media),
            self.quick_panel_media_first_frame_presented,
            self.media_position_updates_enabled,
        );
        if resets.is_empty() && events.is_empty() && positions.is_empty() && results.is_empty() {
            if ready_for_pos {
                self.sync_media_position_subscription(false);
            }
            return;
        }

        let mut changed = false;
        let mut pos_changed = false;
        let mut saw_state_for_open = false;
        let mut touched_tabs: HashSet<u32> = HashSet::new();
        for tab_id in resets {
            self.unsubscribe_media_position_for_tab(tab_id);
            if self.media_registry.reset_tab(tab_id) {
                changed = true;
            }
            touched_tabs.insert(tab_id);
        }

        let now = Instant::now();
        for event in events {
            if !self.webviews.contains_key(&event.tab_id) {
                continue;
            }
            let tab_id = event.tab_id;
            let is_update = event.event == MediaEventKind::Update;
            let ev_tab = event.tab_id;
            let ev_doc = event.doc_id.clone();
            let ev_media = event.media_id.clone();
            if self.media_registry.apply_event(event, retain_paused, now) {
                changed = true;
            }
            if retain_paused && is_update {
                if self.media_registry.selected_key().is_some_and(|sel| {
                    sel.tab_id == ev_tab && sel.doc_id == ev_doc && sel.media_id == ev_media
                }) {
                    saw_state_for_open = true;
                }
            }
            touched_tabs.insert(tab_id);
        }

        let mut notice: Option<String> = None;
        for res in results {
            if !res.ok {
                let key = media_controls::MediaPlayerKey {
                    tab_id: res.tab_id,
                    doc_id: res.doc_id,
                    media_id: res.media_id,
                };
                let retired = self.media_registry.is_doc_retired(key.tab_id, &key.doc_id);
                let existed = self.media_registry.contains_key(&key);
                if res.reason == "not-found" {
                    let removed = self.media_registry.remove_player(&key);
                    if removed {
                        changed = true;
                        touched_tabs.insert(key.tab_id);
                    }
                    if removed || (!retired && existed) {
                        notice = Some(media_controls::media_action_failure_message_tr(
                            &res.action,
                            &res.reason,
                        ));
                    }
                } else if !retired && existed {
                    notice = Some(media_controls::media_action_failure_message_tr(
                        &res.action,
                        &res.reason,
                    ));
                }
            }
        }

        if retain_paused {
            self.sync_media_position_subscription(saw_state_for_open);
            if self.media_position_updates_enabled && !self.media_legacy_controls {
                for pos_ev in positions {
                    if !self.webviews.contains_key(&pos_ev.tab_id) {
                        continue;
                    }
                    if !self.media_position_coordinator.accept_position(&pos_ev, now) {
                        continue;
                    }
                    if self.media_registry.apply_position_update(pos_ev) {
                        pos_changed = true;
                    }
                }
            }
        }

        if !touched_tabs.is_empty() {
            let memory_updates: Vec<(u32, bool)> = {
                let browser = self.lock_browser();
                touched_tabs
                    .into_iter()
                    .filter(|id| self.webviews.contains_key(id))
                    .map(|id| {
                        let audible = browser.tab(id).is_some_and(|t| t.audible);
                        (id, audible || self.media_registry.is_tab_protected(id))
                    })
                    .collect()
            };
            self.update_background_memory_for_audio(&memory_updates);
        }

        if let Some(ref msg) = notice {
            if !retain_paused {
                self.lock_browser().status_message = msg.clone();
            }
        }
        if retain_paused && (changed || pos_changed || notice.is_some()) {
            self.refresh_quick_panel_snapshot(QuickPanelKind::Media, notice);
        }
        if changed {
            self.request_redraw();
        }
    }

    fn toggle_menu(&mut self) {
        self.set_focused_toolbar_btn(None);
        if self.menu_open && self.menu_popup_mode == MenuPopupMode::Main {
            self.close_menu_popup(true);
            return;
        }
        if self.menu_open {
            self.close_menu_popup(false);
        }
        // Popup odaktan çıktığında ana penceredeki 3-nokta tıklaması aynı anda gelir; hemen tekrar açılmasını önle.
        if let Some(closed_at) = self.menu_closed_at {
            if closed_at.elapsed() < std::time::Duration::from_millis(220) {
                return;
            }
        }
        self.close_omnibox();
        self.close_quick_panel_popup(false);
        self.focused_bookmark_url = None;
        self.menu_return_focus = Some(ChromeHit::Menu);
        self.menu_popup_mode = MenuPopupMode::Main;
        self.menu_needs_open = true;
    }

    fn ensure_bookmarks_bar_cache(
        &mut self,
        bar_y: f32,
        logical_width: f32,
    ) -> &[chrome_menu::BookmarksBarChip] {
        let rev = self.lock_browser().bookmarks_revision();
        let w_bits = logical_width.to_bits();
        let y_bits = bar_y.to_bits();
        let needs_rebuild = !matches!(
            self.bookmarks_bar_cache.as_ref(),
            Some(&(cached_rev, cached_w, cached_y, _))
                if cached_rev == rev && cached_w == w_bits && cached_y == y_bits
        );
        if needs_rebuild {
            let visible = {
                let browser = self.lock_browser();
                chrome_menu::layout_bookmarks_bar_visible(
                    bar_y,
                    logical_width,
                    &browser.profile.data.bookmarks,
                )
            };
            self.bookmarks_bar_cache = Some((rev, w_bits, y_bits, visible));
        }
        &self.bookmarks_bar_cache.as_ref().unwrap().3.chips
    }

    fn open_bookmarks_overflow_popup(
        &mut self,
        anchor_x: f32,
        overflow: Vec<crate::browser::Bookmark>,
        cache_key: (u64, u32),
    ) {
        if overflow.is_empty() {
            return;
        }
        if self.menu_open && self.menu_popup_mode == MenuPopupMode::BookmarksOverflow {
            self.close_menu_popup(true);
            return;
        }
        // Popup odak kaybıyla kapanır kapanmaz aynı tıklamanın hemen yeniden açmasını engelle.
        if let Some(closed_at) = self.menu_closed_at {
            if closed_at.elapsed() < std::time::Duration::from_millis(220) {
                return;
            }
        }
        if self.menu_open {
            self.close_menu_popup(false);
        }
        self.close_omnibox();
        self.close_quick_panel_popup(false);
        self.focused_bookmark_url = None;
        self.menu_return_focus = None;
        self.menu_popup_mode = MenuPopupMode::BookmarksOverflow;
        self.overflow_anchor_x = anchor_x;
        self.overflow_bookmarks = overflow;
        self.overflow_cache_key = Some(cache_key);
        self.overflow_selected = Some(0);
        self.overflow_hovered = None;
        self.overflow_scroll = 0;
        self.menu_needs_open = true;
    }

    fn close_menu_popup(&mut self, record_timestamp: bool) {
        self.menu_needs_open = false;
        self.menu_needs_redraw = false;
        let was_open = self.menu_open || self.menu_window.is_some();
        self.menu_open = false;
        self.menu_a11y = None;
        self.menu_a11y_actions.clear();
        self.overflow_a11y_actions.clear();
        self.menu_return_focus = None;
        self.menu_popup_mode = MenuPopupMode::Main;
        self.overflow_bookmarks.clear();
        self.overflow_cache_key = None;
        self.overflow_selected = None;
        self.overflow_hovered = None;
        self.overflow_scroll = 0;
        self.hovered_menu_action = None;
        self.menu_focused_action = None;
        self.menu_surface = None;
        self.menu_pixmap = None;
        self.menu_window = None;
        if was_open && record_timestamp {
            self.menu_closed_at = Some(Instant::now());
        }
        if was_open {
            self.sync_nchittest_geometry();
            self.request_redraw();
        }
    }

    fn open_menu_popup(&mut self, event_loop: &ActiveEventLoop) {
        let Some(main_window) = self.window.clone() else {
            return;
        };
        let scale = main_window.scale_factor();
        let main_size = main_window.inner_size();
        let main_pos = main_window
            .inner_position()
            .or_else(|_| main_window.outer_position())
            .unwrap_or(PhysicalPosition::new(100, 50));

        let logical_monitor_h = main_window
            .current_monitor()
            .map(|m| m.size().height as f32 / scale as f32)
            .unwrap_or(900.0);
        let (popup_w, popup_h, title, raw_y) = match self.menu_popup_mode {
            MenuPopupMode::Main => (
                POPUP_MENU_WIDTH,
                POPUP_MENU_HEIGHT,
                "OxiBrowser Menü",
                main_pos.y + ((CHROME_HEIGHT - 2.0) as f64 * scale).round() as i32,
            ),
            MenuPopupMode::BookmarksOverflow => {
                let max_rows = overflow_max_visible_rows_for_height(logical_monitor_h);
                let h = chrome_menu::overflow_menu_height(self.overflow_bookmarks.len(), max_rows);
                (
                    chrome_menu::OVERFLOW_MENU_WIDTH,
                    h,
                    "Diğer yer imleri",
                    main_pos.y
                        + ((CHROME_HEIGHT + BOOKMARKS_BAR_HEIGHT - 1.0) as f64 * scale).round()
                            as i32,
                )
            }
        };

        let popup_w_px = (popup_w as f64 * scale).round() as i32;
        let popup_h_px = (popup_h as f64 * scale).round() as i32;
        let mut x = open_menu_popup_mode_check(
            self.menu_popup_mode,
            self.overflow_anchor_x,
            main_pos.x,
            main_size.width,
            popup_w_px,
            scale,
        );
        let mut y = raw_y;

        if self.menu_popup_mode == MenuPopupMode::BookmarksOverflow {
            x = clamp_popup_x_to_window(x, main_pos.x, main_size.width, popup_w_px);
        }

        if let Some(monitor) = main_window.current_monitor() {
            let mpos = monitor.position();
            let msize = monitor.size();
            let min_x = mpos.x + 4;
            let max_x = mpos.x + msize.width as i32 - popup_w_px - 4;
            let min_y = mpos.y + 4;
            let max_y = mpos.y + msize.height as i32 - popup_h_px - 4;
            if max_x >= min_x {
                x = x.clamp(min_x, max_x);
            }
            if max_y >= min_y {
                y = y.clamp(min_y, max_y);
            }
        }

        let mut attrs = WindowAttributes::default()
            .with_title(title)
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(false)
            .with_inner_size(LogicalSize::new(popup_w, popup_h))
            .with_position(PhysicalPosition::new(x, y));

        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
            attrs = attrs
                .with_skip_taskbar(true)
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round);
            if let Some(owner_hwnd) = crate::win_focus::raw_hwnd_isize(&main_window) {
                attrs = attrs.with_owner_window(owner_hwnd);
            }
        }

        if self.menu_popup_mode == MenuPopupMode::BookmarksOverflow
            && self.overflow_bookmarks.is_empty()
        {
            return;
        }
        let Ok(popup) = event_loop.create_window(attrs) else {
            return;
        };
        let palette = self.active_palette();
        crate::win_focus::apply_win11_frameless_style_themed(&popup, palette.is_dark);
        if self.menu_popup_mode == MenuPopupMode::Main {
            let first = chrome_menu::keyboard_action(None, true);
            self.menu_focused_action = first;
            self.hovered_menu_action = first;
        }
        let popup_scale = popup.scale_factor();
        let (surface_kind, init_tree) = match self.menu_popup_mode {
            MenuPopupMode::Main => {
                let menu_state = self.build_menu_popup_state();
                let (tree, map) = crate::a11y::build_chrome_menu_a11y_tree(
                    &menu_state,
                    self.menu_focused_action,
                    popup_scale,
                );
                self.menu_a11y_actions = map;
                (crate::a11y::A11ySurfaceKind::ChromeMenu, tree)
            }
            MenuPopupMode::BookmarksOverflow => {
                let max_rows = overflow_max_visible_rows_for_height(logical_monitor_h);
                let (tree, map) = crate::a11y::build_bookmarks_overflow_a11y_tree(
                    &self.overflow_bookmarks,
                    self.overflow_scroll,
                    self.overflow_selected,
                    max_rows,
                    popup_scale,
                );
                self.overflow_a11y_actions = map;
                (crate::a11y::A11ySurfaceKind::BookmarksOverflow, tree)
            }
        };
        let gen_id = self.next_a11y_generation();
        self.menu_a11y = PopupA11yHost::create(
            event_loop,
            &popup,
            surface_kind,
            gen_id,
            init_tree,
            self.a11y_proxy.clone(),
        );
        popup.set_visible(true);
        let popup = Arc::new(popup);

        let surface = self
            .context
            .as_ref()
            .and_then(|ctx| Surface::new(ctx, popup.clone()).ok())
            .or_else(|| {
                softbuffer::Context::new(popup.clone())
                    .ok()
                    .and_then(|ctx| Surface::new(&ctx, popup.clone()).ok())
            });
        let psize = popup.inner_size();
        let pixmap = Pixmap::new(psize.width.max(1), psize.height.max(1));

        self.menu_window = Some(popup.clone());
        self.menu_surface = surface;
        self.menu_pixmap = pixmap;
        self.menu_open = true;
        self.menu_cursor_pos = PhysicalPosition::new(-1.0, -1.0);
        self.sync_nchittest_geometry();
        crate::win_focus::focus_parent_window(&popup);
        popup.request_redraw();
        self.request_redraw();
    }

    fn handle_menu_window_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        if self.menu_popup_mode == MenuPopupMode::BookmarksOverflow {
            self.handle_bookmarks_overflow_event(event);
            return;
        }
        match event {
            WindowEvent::RedrawRequested => {
                self.render_menu_popup();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.menu_cursor_pos = position;
                let scale = self
                    .menu_window
                    .as_ref()
                    .map(|w| w.scale_factor())
                    .unwrap_or(self.scale_factor);
                let mx = position.x as f32 / scale as f32;
                let my = position.y as f32 / scale as f32;
                let next_hover = chrome_menu::hit_test_popup(mx, my);
                if let Some(ref w) = self.menu_window {
                    w.set_cursor(if next_hover.is_some() {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                }
                if next_hover != self.hovered_menu_action {
                    self.hovered_menu_action = next_hover;
                    if let Some(action) = next_hover {
                        self.menu_focused_action = Some(action);
                    }
                    self.menu_needs_redraw = true;
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.hovered_menu_action.is_some() {
                    self.hovered_menu_action = None;
                    self.menu_needs_redraw = true;
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let scale = self
                    .menu_window
                    .as_ref()
                    .map(|w| w.scale_factor())
                    .unwrap_or(self.scale_factor);
                let mx = self.menu_cursor_pos.x as f32 / scale as f32;
                let my = self.menu_cursor_pos.y as f32 / scale as f32;
                if let Some(action) = chrome_menu::hit_test_popup(mx, my) {
                    self.execute_menu_action(event_loop, action);
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let is_shift = ModifierFlags::from_winit(self.modifiers).shift;
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) => {
                        let return_focus = self.menu_return_focus.or(Some(ChromeHit::Menu));
                        let target = self.resolve_toolbar_or_fallback_hit(return_focus);
                        if let Some(hit) = target {
                            self.set_focused_toolbar_btn(Some(hit));
                        } else {
                            self.clear_all_chrome_focus(true);
                        }
                        self.push_main_a11y_focus_sync();
                        self.close_menu_popup(true);
                        if target.is_some() {
                            self.focus_parent_window_now();
                        } else {
                            self.focus_active_webview();
                        }
                        self.request_redraw();
                    }
                    PhysicalKey::Code(KeyCode::ArrowUp | KeyCode::ArrowDown | KeyCode::ArrowLeft | KeyCode::ArrowRight) => {
                        let forward = matches!(event.physical_key, PhysicalKey::Code(KeyCode::ArrowDown | KeyCode::ArrowRight));
                        let next = chrome_menu::keyboard_action(
                            self.menu_focused_action.or(self.hovered_menu_action),
                            forward,
                        );
                        self.menu_focused_action = next;
                        self.hovered_menu_action = next;
                        self.menu_needs_redraw = true;
                    }
                    PhysicalKey::Code(KeyCode::Tab) => {
                        let next = chrome_menu::keyboard_action(
                            self.menu_focused_action.or(self.hovered_menu_action),
                            !is_shift,
                        );
                        self.menu_focused_action = next;
                        self.hovered_menu_action = next;
                        self.menu_needs_redraw = true;
                    }
                    PhysicalKey::Code(KeyCode::Home) => {
                        let first = chrome_menu::keyboard_action(None, true);
                        self.menu_focused_action = first;
                        self.hovered_menu_action = first;
                        self.menu_needs_redraw = true;
                    }
                    PhysicalKey::Code(KeyCode::End) => {
                        let last = chrome_menu::keyboard_action(None, false);
                        self.menu_focused_action = last;
                        self.hovered_menu_action = last;
                        self.menu_needs_redraw = true;
                    }
                    PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space) => {
                        if let Some(action) = self.menu_focused_action.or(self.hovered_menu_action) {
                            self.execute_menu_action(event_loop, action);
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::Focused(false) | WindowEvent::CloseRequested => {
                log::debug!("Menu popup closed via focus loss / close");
                self.close_menu_popup(true);
            }
            _ => {}
        }
    }

    fn current_overflow_max_rows(&self) -> usize {
        let logical_monitor_h = self
            .window
            .as_ref()
            .and_then(|w| {
                w.current_monitor()
                    .map(|m| m.size().height as f32 / w.scale_factor() as f32)
            })
            .unwrap_or(900.0);
        overflow_max_visible_rows_for_height(logical_monitor_h)
    }

    fn current_overflow_actual_max_rows(&self) -> usize {
        let monitor_max = self.current_overflow_max_rows();
        let Some(ref popup) = self.menu_window else {
            return monitor_max;
        };
        let scale = popup.scale_factor() as f32;
        overflow_actual_max_rows(popup.inner_size().height, scale, monitor_max)
    }

    fn handle_bookmarks_overflow_event(&mut self, event: WindowEvent) {
        let max_rows = self.current_overflow_actual_max_rows();
        let total = self.overflow_bookmarks.len();
        if total == 0 {
            self.close_menu_popup(false);
            return;
        }
        match event {
            WindowEvent::RedrawRequested => self.render_menu_popup(),
            WindowEvent::CursorMoved { position, .. } => {
                self.menu_cursor_pos = position;
                let scale = self
                    .menu_window
                    .as_ref()
                    .map(|w| w.scale_factor())
                    .unwrap_or(self.scale_factor);
                let mx = position.x as f32 / scale as f32;
                let my = position.y as f32 / scale as f32;
                let next = match chrome_menu::overflow_menu_row_hit(
                    mx,
                    my,
                    total,
                    self.overflow_scroll,
                    max_rows,
                ) {
                    Some(chrome_menu::OverflowMenuHit::Bookmark(idx)) => Some(idx),
                    Some(chrome_menu::OverflowMenuHit::ManageAll) => Some(total),
                    None => None,
                };
                if let Some(ref w) = self.menu_window {
                    w.set_cursor(if next.is_some() {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                }
                if next != self.overflow_hovered {
                    self.overflow_hovered = next;
                    if let Some(sel) = next {
                        self.overflow_selected = Some(sel);
                    }
                    self.menu_needs_redraw = true;
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.menu_cursor_pos = PhysicalPosition::new(-1.0, -1.0);
                if self.overflow_hovered.is_some() {
                    self.overflow_hovered = None;
                    self.menu_needs_redraw = true;
                }
                if let Some(ref w) = self.menu_window {
                    w.set_cursor(CursorIcon::Default);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let dy = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y,
                    winit::event::MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 24.0,
                };
                let visible = chrome_menu::overflow_menu_visible_rows(total, max_rows);
                let max_scroll = total.saturating_sub(visible);
                let prev = self.overflow_scroll;
                if dy < 0.0 {
                    self.overflow_scroll = (self.overflow_scroll + 1).min(max_scroll);
                } else if dy > 0.0 {
                    self.overflow_scroll = self.overflow_scroll.saturating_sub(1);
                }
                if self.overflow_scroll != prev {
                    self.menu_needs_redraw = true;
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                let scale = self
                    .menu_window
                    .as_ref()
                    .map(|w| w.scale_factor())
                    .unwrap_or(self.scale_factor);
                let mx = self.menu_cursor_pos.x as f32 / scale as f32;
                let my = self.menu_cursor_pos.y as f32 / scale as f32;
                let hit = chrome_menu::overflow_menu_row_hit(
                    mx,
                    my,
                    total,
                    self.overflow_scroll,
                    max_rows,
                );
                let target_url = match hit {
                    Some(chrome_menu::OverflowMenuHit::Bookmark(idx)) => self
                        .overflow_bookmarks
                        .get(idx)
                        .filter(|b| chrome_menu::is_safe_bookmark_url(&b.url))
                        .map(|b| b.url.clone()),
                    Some(chrome_menu::OverflowMenuHit::ManageAll) => {
                        Some("about:bookmarks".to_string())
                    }
                    None => None,
                };
                if let Some(url) = target_url {
                    self.close_menu_popup(true);
                    self.navigate_active(&url);
                    self.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let is_shift = ModifierFlags::from_winit(self.modifiers).shift;
                let update_scroll = |selected: usize, scroll: &mut usize| {
                    let visible = chrome_menu::overflow_menu_visible_rows(total, max_rows);
                    if selected < total {
                        if selected < *scroll {
                            *scroll = selected;
                        } else if selected >= *scroll + visible {
                            *scroll = selected + 1 - visible;
                        }
                    }
                };
                match event.physical_key {
                    PhysicalKey::Code(KeyCode::Escape) => {
                        self.close_menu_and_restore_overflow_focus();
                    }
                    PhysicalKey::Code(KeyCode::ArrowDown | KeyCode::ArrowUp | KeyCode::Tab) => {
                        let forward = match event.physical_key {
                            PhysicalKey::Code(KeyCode::ArrowDown) => true,
                            PhysicalKey::Code(KeyCode::ArrowUp) => false,
                            _ => !is_shift,
                        };
                        if let Some(next) =
                            chrome_menu::keyboard_overflow_step(self.overflow_selected, total, forward)
                        {
                            self.overflow_selected = Some(next);
                            update_scroll(next, &mut self.overflow_scroll);
                            self.menu_needs_redraw = true;
                        }
                    }
                    PhysicalKey::Code(KeyCode::Home) => {
                        if let Some(first) =
                            chrome_menu::keyboard_overflow_step(None, total, true)
                        {
                            self.overflow_selected = Some(first);
                            update_scroll(first, &mut self.overflow_scroll);
                            self.menu_needs_redraw = true;
                        }
                    }
                    PhysicalKey::Code(KeyCode::End) => {
                        if let Some(last) =
                            chrome_menu::keyboard_overflow_step(None, total, false)
                        {
                            self.overflow_selected = Some(last);
                            update_scroll(last, &mut self.overflow_scroll);
                            self.menu_needs_redraw = true;
                        }
                    }
                    PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space) => {
                        let target_url = match self.overflow_selected {
                            Some(idx) if idx < total => self
                                .overflow_bookmarks
                                .get(idx)
                                .filter(|b| chrome_menu::is_safe_bookmark_url(&b.url))
                                .map(|b| b.url.clone()),
                            Some(idx) if idx == total => Some("about:bookmarks".to_string()),
                            _ => None,
                        };
                        if let Some(url) = target_url {
                            self.close_menu_popup(true);
                            self.navigate_active(&url);
                            self.request_redraw();
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::Focused(false) | WindowEvent::CloseRequested => {
                self.close_menu_popup(true);
            }
            _ => {}
        }
    }

    fn render_menu_popup(&mut self) {
        let Some(ref popup) = self.menu_window else {
            return;
        };
        let size = popup.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let scale = popup.scale_factor() as f32;
        let palette = self.active_palette();

        if self.menu_popup_mode == MenuPopupMode::BookmarksOverflow {
            let logical_w = self
                .window
                .as_ref()
                .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
                .unwrap_or(self.window_width);
            let rev = self.lock_browser().bookmarks_revision();
            let cache_key = (rev, logical_w.to_bits());
            let monitor_max_rows = self.current_overflow_max_rows();
            if self.overflow_cache_key != Some(cache_key) {
                let (visible, live_overflow) = {
                    let browser = self.lock_browser();
                    let visible = chrome_menu::layout_bookmarks_bar_visible(
                        CHROME_HEIGHT,
                        logical_w,
                        &browser.profile.data.bookmarks,
                    );
                    let ov = chrome_menu::bookmarks_bar_overflow_from_start(
                        &browser.profile.data.bookmarks,
                        visible.overflow_start,
                    );
                    (visible, ov)
                };
                self.bookmarks_bar_cache =
                    Some((rev, logical_w.to_bits(), CHROME_HEIGHT.to_bits(), visible));
                if live_overflow.is_empty() {
                    self.close_menu_popup(false);
                    return;
                }
                self.overflow_bookmarks = live_overflow;
                self.overflow_cache_key = Some(cache_key);
                let visible_rows = chrome_menu::overflow_menu_visible_rows(
                    self.overflow_bookmarks.len(),
                    monitor_max_rows,
                );
                let max_scroll = self.overflow_bookmarks.len().saturating_sub(visible_rows);
                self.overflow_scroll = self.overflow_scroll.min(max_scroll);
                if let Some(sel) = self.overflow_selected {
                    if sel > self.overflow_bookmarks.len() {
                        self.overflow_selected = Some(self.overflow_bookmarks.len());
                    }
                }
                let desired_h = chrome_menu::overflow_menu_height(
                    self.overflow_bookmarks.len(),
                    monitor_max_rows,
                );
                let cur_h = height as f32 / scale;
                if (desired_h - cur_h).abs() > 1.0 {
                    let _ = popup.request_inner_size(LogicalSize::new(
                        chrome_menu::OVERFLOW_MENU_WIDTH,
                        desired_h,
                    ));
                }
            }
            if self.overflow_bookmarks.is_empty() {
                self.close_menu_popup(false);
                return;
            }
            let max_rows = overflow_actual_max_rows(height, scale, monitor_max_rows);
            if self
                .menu_pixmap
                .as_ref()
                .map(|p| p.width() != width || p.height() != height)
                .unwrap_or(true)
            {
                self.menu_pixmap = Pixmap::new(width, height);
            }
            let Some(ref mut pixmap) = self.menu_pixmap else {
                return;
            };
            chrome_menu::draw_bookmarks_overflow_menu(
                pixmap,
                width,
                height,
                &self.overflow_bookmarks,
                self.overflow_scroll,
                self.overflow_hovered.or(self.overflow_selected),
                max_rows,
                scale,
                &palette,
            );
            if let Some(ref mut surface) = self.menu_surface {
                if let (Some(nz_w), Some(nz_h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
                    let _ = surface.resize(nz_w, nz_h);
                }
                if let Ok(mut buffer) = surface.buffer_mut() {
                    let buf_w = buffer.width().get() as usize;
                    let buf_h = buffer.height().get() as usize;
                    let rows = buf_h.min(height as usize);
                    blit_pixmap_rows_to_xrgb(pixmap, &mut buffer, buf_w, rows);
                    let _ = buffer.present();
                }
            }
            self.sync_overflow_a11y(max_rows, scale as f64);
            return;
        }
        let state = self.build_menu_popup_state();

        if self
            .menu_pixmap
            .as_ref()
            .map(|p| p.width() != width || p.height() != height)
            .unwrap_or(true)
        {
            self.menu_pixmap = Pixmap::new(width, height);
        }
        let Some(ref mut pixmap) = self.menu_pixmap else {
            return;
        };

        chrome_menu::draw_popup_menu(pixmap, width, height, &state, scale, &palette);

        if let Some(ref mut surface) = self.menu_surface {
            if let (Some(nz_w), Some(nz_h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
                let _ = surface.resize(nz_w, nz_h);
            }
            if let Ok(mut buffer) = surface.buffer_mut() {
                let buf_w = buffer.width().get() as usize;
                let buf_h = buffer.height().get() as usize;
                let rows = buf_h.min(height as usize);
                blit_pixmap_rows_to_xrgb(pixmap, &mut buffer, buf_w, rows);
                let _ = buffer.present();
            }
        }
        self.sync_menu_a11y(&state, scale as f64);
    }

    fn toggle_bookmarks_bar(&mut self) {
        self.focused_bookmark_url = None;
        {
            let mut browser = self.lock_browser();
            browser.toggle_bookmarks_bar();
        }
        self.update_webview_bounds();
        self.request_redraw();
    }

    fn execute_menu_action(&mut self, event_loop: &ActiveEventLoop, action: MenuAction) {
        // Yakınlaştır kontrolleri Chrome'daki gibi menüyü açık tutar.
        match action {
            MenuAction::ZoomOut => {
                self.zoom_active(ZoomChange::Out);
                self.menu_needs_redraw = true;
                return;
            }
            MenuAction::ZoomReset => {
                self.zoom_active(ZoomChange::Reset);
                self.menu_needs_redraw = true;
                return;
            }
            MenuAction::ZoomIn => {
                self.zoom_active(ZoomChange::In);
                self.menu_needs_redraw = true;
                return;
            }
            _ => {}
        }

        self.close_menu_popup(true);
        match action {
            MenuAction::NewTab => {
                let url = self.lock_browser().new_tab_target_url();
                self.create_tab(&url);
            }
            MenuAction::IncognitoTab => self.create_incognito_tab(),
            MenuAction::ReopenClosedTab => self.reopen_last_closed_tab(),
            MenuAction::Profile => self.navigate_active("about:account"),
            MenuAction::Vault => self.navigate_active("about:vault"),
            MenuAction::BookmarksBarToggle => {
                self.toggle_bookmarks_bar();
            }
            MenuAction::History => self.open_or_focus_internal_tab("about:history"),
            MenuAction::Downloads => self.open_or_focus_internal_tab("about:downloads"),
            MenuAction::Extensions => self.navigate_active("about:extensions"),
            MenuAction::ClearData => {
                self.lock_browser().clear_browsing_data();
                self.clear_webview_data();
            }
            MenuAction::Find => self.open_find_bar(),
            MenuAction::Fullscreen => self.toggle_fullscreen(),
            MenuAction::SnapLeft => self.snap_window(crate::win_focus::SnapSide::Left),
            MenuAction::SnapRight => self.snap_window(crate::win_focus::SnapSide::Right),
            MenuAction::ToggleTheme => self.cycle_theme_mode(),
            MenuAction::ToggleVerticalTabs => self.toggle_vertical_tabs(),
            MenuAction::ToggleSplitView => self.toggle_split_view(),
            MenuAction::TogglePinTab => self.toggle_pin_active_tab(),
            MenuAction::CommandPalette => self.toggle_palette_with_query("@sekme "),
            MenuAction::Security => self.navigate_active("about:security"),
            MenuAction::Shield => self.navigate_active("about:shield"),
            MenuAction::Performance => self.navigate_active("about:performance"),
            MenuAction::Cookies => self.navigate_active("about:cookies"),
            MenuAction::Settings => self.open_or_focus_internal_tab("about:settings"),
            MenuAction::About => self.navigate_active("about:version"),
            MenuAction::Exit => {
                self.request_exit(event_loop);
            }
            MenuAction::ZoomOut | MenuAction::ZoomReset | MenuAction::ZoomIn => {}
        }
        self.request_redraw();
    }

    fn webview_bounds_and_key_for(
        physical_width: u32,
        physical_height: u32,
        scale: f64,
        logical_chrome: f64,
        sidebar_width: f64,
    ) -> (WryRect, WebViewBoundsKey) {
        let width = (physical_width as f64 / scale - sidebar_width).max(1.0);
        let height = ((physical_height as f64 / scale) - logical_chrome).max(1.0);
        let rect = WryRect {
            position: WryLogicalPosition::new(sidebar_width, logical_chrome).into(),
            size: WryLogicalSize::new(width, height).into(),
        };
        let key = WebViewBoundsKey::from_logical(sidebar_width, logical_chrome, width, height, scale);
        (rect, key)
    }

    #[cfg(test)]
    fn webview_bounds_for(
        physical_width: u32,
        physical_height: u32,
        scale: f64,
        logical_chrome: f64,
        sidebar_width: f64,
    ) -> WryRect {
        Self::webview_bounds_and_key_for(
            physical_width,
            physical_height,
            scale,
            logical_chrome,
            sidebar_width,
        )
        .0
    }

    fn snap_window(&mut self, side: crate::win_focus::SnapSide) {
        self.close_menu_popup(false);
        let (html_tab, _) = self.fullscreen.exit_all();
        if let Some(tab_id) = html_tab {
            self.exit_fullscreen_in_page(tab_id);
        }
        if let Some(ref window) = self.window {
            if window.fullscreen().is_some() {
                window.set_fullscreen(None);
            }
            if window.is_maximized() {
                window.set_maximized(false);
            }
            crate::win_focus::snap_window_to_side(window, side);
            self.is_maximized = false;
        }
        self.update_webview_bounds();
        self.request_redraw();
    }

    fn toggle_fullscreen(&mut self) {
        if self.fullscreen.is_active() {
            self.exit_fullscreen();
        } else {
            self.fullscreen_restore_focus = Some((self.focus_target, self.focused_toolbar_btn));
            let currently_max = self
                .window
                .as_ref()
                .map(|w| w.is_maximized())
                .unwrap_or(self.is_maximized);
            self.fullscreen.enter_user(currently_max);
            self.apply_fullscreen_window(true, false);
        }
    }

    fn exit_fullscreen(&mut self) {
        if !self.fullscreen.is_active() {
            return;
        }
        let (html_tab, restore_max) = self.fullscreen.exit_all();
        if let Some(tab_id) = html_tab {
            self.exit_fullscreen_in_page(tab_id);
        }
        self.apply_fullscreen_window(false, restore_max);
    }

    fn restore_focus_after_fullscreen(&mut self) {
        let Some((prev_target, prev_toolbar)) = self.fullscreen_restore_focus.take() else {
            self.focus_active_webview();
            return;
        };
        match prev_target {
            FocusTarget::UrlBar => {
                self.focus_url_bar_and_select_all();
            }
            FocusTarget::FindBar if self.find_bar.open => {
                self.focus_target = FocusTarget::FindBar;
                if let Some(w) = &self.window {
                    crate::win_focus::focus_parent_window(w);
                }
            }
            _ => {
                if let Some(hit) = prev_toolbar {
                    self.set_focused_toolbar_btn(Some(hit));
                    if let Some(w) = &self.window {
                        crate::win_focus::focus_parent_window(w);
                    }
                } else {
                    self.focus_target = FocusTarget::WebPage;
                    self.focus_active_webview();
                }
            }
        }
    }

    fn apply_fullscreen_window(&mut self, active: bool, restore_maximized: bool) {
        if active {
            self.close_menu_popup(false);
            self.close_quick_panel_popup(false);
            self.close_palette_popup(false);
            self.close_omnibox();
        }
        if let Some(ref window) = self.window {
            if active {
                // winit 0.30 Windows: WS_MAXIMIZE açıkken tam ekrana geçip çıkınca pencere
                // (0,0)-(1920,1080) boyutunda takılı kalabildiğinden önce WS_MAXIMIZE temizlenir.
                if window.is_maximized() {
                    window.set_maximized(false);
                }
                window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
            } else {
                window.set_fullscreen(None);
                if restore_maximized {
                    window.set_maximized(true);
                    self.is_maximized = true;
                } else {
                    self.is_maximized = window.is_maximized();
                }
            }
        }
        self.needs_full_blit = true;
        self.sync_nchittest_geometry();
        self.update_webview_bounds();
        if !active {
            self.restore_focus_after_fullscreen();
        }
        self.request_redraw();
    }

    fn exit_fullscreen_in_page(&self, tab_id: u32) {
        if let Some(wv) = self.webviews.get(&tab_id) {
            let _ = wv.evaluate_script(
                "if (document.fullscreenElement || document.webkitFullscreenElement) { var ex = document.exitFullscreen || document.webkitExitFullscreen; if (ex) ex.call(document); }",
            );
        }
    }

    fn drain_pending_html_fullscreen(&mut self) {
        let update = match self.pending_html_fullscreen.lock() {
            Ok(mut slot) => slot.take(),
            Err(_) => return,
        };
        let Some((tab_id, active)) = update else {
            return;
        };
        let active_tab_id = self.lock_browser().active_tab_id();
        if active_tab_id != Some(tab_id) {
            return;
        }
        let currently_max = self
            .window
            .as_ref()
            .map(|w| w.is_maximized())
            .unwrap_or(self.is_maximized);
        let was_active = self.fullscreen.is_active();
        let (changed, now_active, restore_max) =
            self.fullscreen.set_html(tab_id, active, currently_max);
        if changed {
            if now_active && !was_active {
                self.fullscreen_restore_focus = Some((self.focus_target, self.focused_toolbar_btn));
            }
            self.apply_fullscreen_window(now_active, restore_max);
        }
    }

    fn current_webview_bounds_with_key(&self) -> (WryRect, WebViewBoundsKey) {
        let size = self
            .window
            .as_ref()
            .map(|window| window.inner_size())
            .unwrap_or_else(|| winit::dpi::PhysicalSize::new(1024, 768));
        let top_chrome = if self.fullscreen.is_active() {
            0.0
        } else {
            self.top_chrome_height() as f64
        };
        Self::webview_bounds_and_key_for(
            size.width,
            size.height,
            self.scale_factor,
            top_chrome,
            self.current_sidebar_width() as f64,
        )
    }

    fn current_webview_bounds(&self) -> WryRect {
        self.current_webview_bounds_with_key().0
    }

    fn update_background_memory_for_audio(&mut self, updates: &[(u32, bool)]) {
        for &(tab_id, audible) in updates {
            let Some(webview) = self.webviews.get(&tab_id) else {
                continue;
            };
            let state = self.webview_states.entry(tab_id).or_default();
            if state.visible == Some(false) {
                sync_webview_memory_target(webview, state, should_use_low_memory(false, audible));
            } else if audible {
                sync_webview_memory_target(webview, state, false);
            }
        }
    }

    fn sync_webviews(&mut self) {
        if self.shutting_down {
            return;
        }
        let Some(window) = self.window.clone() else {
            let groups = self.lock_browser().tab_groups.clone();
            self.tab_groups = groups;
            return;
        };

        let prev_split_active = self.split_view.active;
        let prev_split_focused = self.split_view.focused;
        let mut created_any = false;
        let mut visibility_changed = false;

        let (tabs, open_ids, active_id, url_bar_focused, groups) = {
            let browser = self.lock_browser();
            let mut metas = Vec::with_capacity(browser.tabs.len());
            let mut ids = HashSet::with_capacity(browser.tabs.len());
            for tab in &browser.tabs {
                ids.insert(tab.id);
                metas.push(TabWebViewMeta {
                    id: tab.id,
                    zoom_percent: tab.zoom_percent,
                    audible: tab.audible,
                });
            }
            (metas, ids, browser.active_tab_id(), browser.url_bar_focused, browser.tab_groups.clone())
        };
        self.tab_groups = groups;

        let orphan_ids: Vec<u32> = self
            .webviews
            .keys()
            .copied()
            .filter(|id| !open_ids.contains(id))
            .collect();
        let tab_removed = !orphan_ids.is_empty();
        for orphan_id in orphan_ids {
            let _ = self.remove_and_unregister_webview(orphan_id);
            self.clear_media_for_tab(orphan_id);
        }
        self.webview_meta.retain(|id, _| open_ids.contains(id));
        self.webview_states.retain(|id, _| open_ids.contains(id));
        self.tab_last_active.retain(|id, _| open_ids.contains(id));

        if self.split_view.active {
            let open = |id: Option<u32>| id.is_some_and(|id| open_ids.contains(&id));
            if !open(self.split_view.left_tab_id) || !open(self.split_view.right_tab_id) {
                self.split_view.active = false;
                self.split_view.focused = None;
            } else if let Some(id) = active_id {
                self.split_view.select(id);
            }
        }

        let (exit_fs_window, stale_html_tab, restore_max) =
            self.fullscreen.clear_html_if_other_tab(active_id);
        if let Some(fs_tab) = stale_html_tab {
            self.exit_fullscreen_in_page(fs_tab);
        }
        if exit_fs_window {
            self.apply_fullscreen_window(false, restore_max);
        }

        let needed_ids = select_needed_webview_ids(active_id, &self.split_view);

        let now = Instant::now();
        let is_recovering = self.webview_recovery.is_recovering();
        let mut recovery_create_error: Option<String> = None;
        let mut stopped_by_reentrancy = false;
        if !self.shutting_down && self.webview_recovery.can_create_webviews() {
            for id in needed_ids {
                if self.shutting_down {
                    return;
                }
                if !self.webview_recovery.can_create_webviews() {
                    stopped_by_reentrancy = true;
                    break;
                }
                if !self.webviews.contains_key(&id) {
                    self.webview_states.remove(&id);
                    match self.create_webview_for_tab(&window, id) {
                        Ok(created) => {
                            if self.shutting_down {
                                #[cfg(windows)]
                                {
                                    if let Some(tokens) = created.startup_nav_tokens {
                                        remove_startup_navigation_handlers(
                                            &created.webview,
                                            tokens,
                                        );
                                    }
                                    let mut meta = created.meta;
                                    if let Some(token) = meta.take_process_failed_token() {
                                        let _ = remove_process_failed_handler(&created.webview, token);
                                    }
                                    if let Some(token) = meta.take_download_starting_token() {
                                        remove_native_download_starting_handler(
                                            &created.webview,
                                            token,
                                        );
                                    }
                                }
                                if let Some(ref tracker) = created.startup_load_tracker {
                                    abort_startup_view_tracking(
                                        tracker,
                                        &self.ui,
                                        id,
                                        created.meta.instance_id,
                                        created.meta.env_generation,
                                    );
                                }
                                return;
                            }
                            let created_instance_id = created.meta.instance_id;
                            let created_env_generation = created.meta.env_generation;
                            let created_incognito = created.meta.incognito;
                            let created_elapsed_ms = created.created_elapsed_ms;
                            let startup_load_tracker = created.startup_load_tracker;
                            let native_nav_completed_active = created.native_nav_completed_active;
                            #[cfg(windows)]
                            let startup_nav_tokens = created.startup_nav_tokens;
                            self.webviews.insert(id, created.webview);
                            self.webview_meta.insert(id, created.meta);
                            log::debug!(
                                target: "oxibrowser_bench",
                                "view-created id={id} inst={created_instance_id} env_gen={created_env_generation} elapsed_ms={created_elapsed_ms}"
                            );
                            if let Some(tracker) = startup_load_tracker {
                                let recorded_webview =
                                    self.lock_browser().startup_metrics.record_first_webview_at(
                                        id,
                                        created_instance_id,
                                        created_env_generation,
                                        created_elapsed_ms,
                                    );
                                if recorded_webview {
                                    let buffered_ready_ms = tracker
                                        .lock()
                                        .ok()
                                        .and_then(|mut guard| {
                                            guard.activate(native_nav_completed_active)
                                        });
                                    if let Some(ready_ms) = buffered_ready_ms {
                                        commit_startup_page_ready(
                                            &self.ui,
                                            id,
                                            created_instance_id,
                                            created_env_generation,
                                            ready_ms,
                                        );
                                        #[cfg(windows)]
                                        if let (Some(tokens), Some(view)) =
                                            (startup_nav_tokens, self.webviews.get(&id))
                                        {
                                            remove_startup_navigation_handlers(view, tokens);
                                        }
                                    } else {
                                        self.startup_page_ready_tracker = Some(tracker);
                                        #[cfg(windows)]
                                        if let Some(tokens) = startup_nav_tokens {
                                            self.startup_nav_tokens = Some((
                                                id,
                                                created_instance_id,
                                                created_env_generation,
                                                tokens,
                                            ));
                                        }
                                    }
                                } else {
                                    if let Ok(mut guard) = tracker.lock() {
                                        guard.abort();
                                    }
                                    #[cfg(windows)]
                                    if let (Some(tokens), Some(view)) =
                                        (startup_nav_tokens, self.webviews.get(&id))
                                    {
                                        remove_startup_navigation_handlers(view, tokens);
                                    }
                                }
                            }
                            if self.webview_recovery.mark_tab_recovered(id) {
                                log::debug!(target: "oxibrowser_bench", "view-recovered id={id}");
                            }
                            let mut state = WebViewAppliedState::default();
                            #[cfg(windows)]
                            {
                                state.native_audio_supported = created.native_audio_supported;
                                state.native_mute_supported = created.native_mute_supported;
                            }
                            self.webview_states.insert(id, state);
                            self.tab_last_active.insert(id, now);
                            created_any = true;
                            #[cfg(windows)]
                            if !created_incognito && !self.extension_ui.initialized {
                                if let Some(view) = self.webviews.get(&id) {
                                    self.extension_ui
                                        .sync(view, self.active_extensions_dir.as_deref());
                                }
                                match evaluate_post_extension_sync(
                                    self.shutting_down,
                                    self.webview_recovery.can_create_webviews(),
                                    self.webviews.contains_key(&id),
                                    &self.webview_meta,
                                    id,
                                    created_instance_id,
                                    created_env_generation,
                                ) {
                                    PostExtensionSyncAction::Continue => {}
                                    PostExtensionSyncAction::StopCreating => {
                                        stopped_by_reentrancy = true;
                                        break;
                                    }
                                    PostExtensionSyncAction::AbortShutdown => return,
                                }
                            }
                            #[cfg(not(windows))]
                            let _ = (
                                created_instance_id,
                                created_env_generation,
                                created_incognito,
                            );
                        }
                        Err(err) => {
                            if self.shutting_down {
                                return;
                            }
                            if is_recovering {
                                log::warn!(
                                    "recovery_create_error tab={id} env_gen={} err={err:?}",
                                    self.env_generation
                                );
                                recovery_create_error = Some(err);
                                break;
                            }
                            log::warn!(
                                "webview_create_error tab={id} env_gen={} err={err:?}",
                                self.env_generation
                            );
                            let mut browser = self.lock_browser();
                            browser.status_message = format!("WebView oluşturulamadı: {}", err);
                        }
                    }
                }
            }
            if is_recovering && !stopped_by_reentrancy && !self.shutting_down {
                if let Some(err) = recovery_create_error {
                    let decision = self.webview_recovery.on_recovery_create_failed(now);
                    match decision {
                        RecoveryDecision::Suppressed => return,
                        RecoveryDecision::Exhausted => {
                            log::warn!(
                                "recovery_exhausted env_gen={} err={err:?}",
                                self.env_generation
                            );
                        }
                        RecoveryDecision::Scheduled(delay) => {
                            log::warn!(
                                "recovery_scheduled delay_ms={} env_gen={} err={err:?}",
                                delay.as_millis(),
                                self.env_generation
                            );
                        }
                    }
                    let mut browser = self.lock_browser();
                    browser.status_message = match decision {
                        RecoveryDecision::Suppressed => return,
                        RecoveryDecision::Exhausted => {
                            webview_recovery_exhausted_message(is_rtss_hook_loaded_in_host())
                        }
                        RecoveryDecision::Scheduled(_) => {
                            format!("WebView oluşturulamadı: {}", err)
                        }
                    };
                } else {
                    self.webview_recovery.finish_recovery_sync();
                    if created_any {
                        self.lock_browser().status_message = "WebView2 kurtarıldı.".to_string();
                    }
                }
            }
        }

        let live_count = self.webviews.len();
        let total_tabs = tabs.len();
        {
            let mut browser = self.lock_browser();
            browser.live_webview_count = live_count;
            browser.sleeping_tab_count = total_tabs.saturating_sub(live_count);
        }

        let size = window.inner_size();
        let window_has_size = size.width > 0 && size.height > 0;
        let scale = self.scale_factor;
        let logical_w = size.width as f32 / scale as f32;
        let logical_h = size.height as f32 / scale as f32;
        let top_chrome = if self.fullscreen.is_active() {
            0.0
        } else {
            self.top_chrome_height()
        };
        let sidebar_w = self.current_sidebar_width();
        let split_rects = if self.fullscreen.is_active() {
            None
        } else {
            self.split_view
                .compute_split_bounds(logical_w, logical_h, top_chrome, sidebar_w)
        };
        let (single_bounds, single_bounds_key) = self.current_webview_bounds_with_key();

        for tab in &tabs {
            if let Some(webview) = self.webviews.get(&tab.id) {
                let (visible, bounds, bounds_key) = if let Some((lrect, rrect, _)) = split_rects {
                    if self.split_view.left_tab_id == Some(tab.id) {
                        let (x, y, w, h) = (
                            lrect.0 as f64,
                            lrect.1 as f64,
                            lrect.2.max(1.0) as f64,
                            lrect.3.max(1.0) as f64,
                        );
                        (
                            true,
                            WryRect {
                                position: WryLogicalPosition::new(x, y).into(),
                                size: WryLogicalSize::new(w, h).into(),
                            },
                            WebViewBoundsKey::from_logical(x, y, w, h, scale),
                        )
                    } else if self.split_view.right_tab_id == Some(tab.id) {
                        let (x, y, w, h) = (
                            rrect.0 as f64,
                            rrect.1 as f64,
                            rrect.2.max(1.0) as f64,
                            rrect.3.max(1.0) as f64,
                        );
                        (
                            true,
                            WryRect {
                                position: WryLogicalPosition::new(x, y).into(),
                                size: WryLogicalSize::new(w, h).into(),
                            },
                            WebViewBoundsKey::from_logical(x, y, w, h, scale),
                        )
                    } else {
                        (false, single_bounds, single_bounds_key)
                    }
                } else {
                    (active_id == Some(tab.id), single_bounds, single_bounds_key)
                };
                let state = self.webview_states.entry(tab.id).or_default();
                let plan = plan_webview_sync(
                    state,
                    visible,
                    bounds_key,
                    tab.zoom_percent,
                    tab.audible || self.media_registry.is_tab_protected(tab.id),
                );
                if plan.touch_last_active {
                    self.tab_last_active.insert(tab.id, now);
                } else {
                    self.tab_last_active.entry(tab.id).or_insert(now);
                }
                if visible {
                    sync_webview_memory_target(webview, state, plan.want_low_memory);
                    if window_has_size && plan.apply_bounds && webview.set_bounds(bounds).is_ok() {
                        state.bounds = Some(bounds_key);
                    }
                    if plan.apply_zoom
                        && webview.zoom(tab.zoom_percent as f64 / 100.0).is_ok()
                    {
                        state.zoom_percent = Some(tab.zoom_percent);
                    }
                    if let Some(next_visible) = plan.apply_visible {
                        if webview.set_visible(next_visible).is_ok() {
                            state.visible = Some(next_visible);
                            visibility_changed = true;
                        }
                    }
                    if active_id == Some(tab.id)
                        && !url_bar_focused
                        && should_focus_webview_on_sync(
                            plan.apply_visible,
                            prev_split_focused,
                            active_id,
                            self.split_view.active,
                        )
                    {
                        let _ = webview.focus();
                    }
                } else {
                    if let Some(next_visible) = plan.apply_visible {
                        if webview.set_visible(next_visible).is_ok() {
                            state.visible = Some(next_visible);
                            visibility_changed = true;
                        }
                    }
                    if state.visible == Some(false) {
                        sync_webview_memory_target(webview, state, plan.want_low_memory);
                    }
                }
            }
        }
        #[cfg(windows)]
        if should_close_extension_popup_on_sync(
            tab_removed,
            created_any,
            self.split_view.active != prev_split_active,
            visibility_changed,
            self.split_view.active && self.split_view.focused != prev_split_focused,
        ) {
            self.extension_ui.popup = None;
        }
        #[cfg(not(windows))]
        let _ = (prev_split_active, tab_removed, created_any, visibility_changed);
    }

    fn sleep_tabs(&mut self, force_all_background: bool) -> usize {
        let now = Instant::now();
        let (
            active_id,
            memory_saver_enabled,
            threshold_secs,
            tab_meta,
            incognito_ids,
            audible_ids,
            total_tabs,
        ) = {
            let browser = self.lock_browser();
            let mut meta: Vec<(u32, bool, bool)> = Vec::new();
            let mut incognito_ids: HashSet<u32> = HashSet::new();
            let mut audible_ids: Vec<u32> = Vec::new();
            for tab in browser.tabs.iter().filter(|tab| self.webviews.contains_key(&tab.id)) {
                if browser.tab_has_active_download(tab.id) {
                    continue;
                }
                meta.push((tab.id, tab.pinned, tab.loading));
                if tab.incognito {
                    incognito_ids.insert(tab.id);
                }
                if tab.audible {
                    audible_ids.push(tab.id);
                }
            }
            (
                browser.active_tab_id(),
                browser.profile.data.settings.memory_saver_enabled,
                u64::from(browser.profile.data.settings.tab_sleep_minutes) * 60,
                meta,
                incognito_ids,
                audible_ids,
                browser.tabs.len(),
            )
        };

        let mut to_sleep = if force_all_background {
            crate::hw_accel::select_all_sleepable_background_tabs(&tab_meta, active_id)
        } else {
            let candidates: Vec<(u32, bool, bool, u64)> = tab_meta
                .iter()
                .map(|&(id, pinned, loading)| {
                    let idle_secs = self
                        .tab_last_active
                        .get(&id)
                        .map(|t| now.saturating_duration_since(*t).as_secs())
                        .unwrap_or(0);
                    (id, pinned, loading, idle_secs)
                })
                .collect();
            crate::hw_accel::select_tabs_to_sleep(
                &candidates,
                active_id,
                memory_saver_enabled,
                threshold_secs,
            )
        };

        crate::hw_accel::protect_split_panes(&mut to_sleep, &self.split_view);
        let mut protected_media_ids = audible_ids;
        protected_media_ids.extend(self.media_registry.protected_tab_ids());
        crate::hw_accel::protect_audible_tabs(&mut to_sleep, &protected_media_ids);
        let mut slept = 0usize;
        let mut slept_ids: HashSet<u32> = HashSet::new();
        for tab_id in to_sleep {
            let incognito = incognito_ids.contains(&tab_id);
            if let Some(webview) = self.remove_and_unregister_webview(tab_id) {
                log::debug!(target: "oxibrowser_bench", "view-slept id={tab_id}");
                self.webview_states.remove(&tab_id);
                self.tab_last_active.remove(&tab_id);
                self.last_autofill_keys.remove(&tab_id);
                if incognito {
                    let _ = webview.clear_all_browsing_data();
                }
                drop(webview);
                slept_ids.insert(tab_id);
                slept += 1;
            }
        }
        if !slept_ids.is_empty() {
            if let Ok(mut q) = self.pending_media_audio.lock() {
                q.retain(|&(id, _, _)| !slept_ids.contains(&id));
            }
            if let Ok(mut q) = self.pending_audio_resync.lock() {
                q.retain(|id| !slept_ids.contains(id));
            }
            if let Ok(mut q) = self.pending_media_events.lock() {
                q.clear_tabs(&slept_ids);
            }
            if let Ok(mut q) = self.pending_media_positions.lock() {
                q.clear_tabs(&slept_ids);
            }
            if let Ok(mut q) = self.pending_media_resets.lock() {
                q.retain(|id| !slept_ids.contains(id));
            }
            if let Ok(mut q) = self.pending_media_results.lock() {
                q.retain(|r| !slept_ids.contains(&r.tab_id));
            }
            let _ = self.media_position_coordinator.clear_for_tabs(&slept_ids);
            self.sync_active_media_pos_filter();
            let media_cleared = self.media_registry.clear_tabs(&slept_ids);
            if media_cleared
                && self.quick_panel_open
                && self.quick_panel_kind == Some(QuickPanelKind::Media)
            {
                self.refresh_quick_panel_snapshot(QuickPanelKind::Media, None);
                self.sync_media_position_subscription(false);
                if self.quick_panel_needs_redraw {
                    self.quick_panel_needs_redraw = false;
                    if let Some(ref w) = self.quick_panel_window {
                        w.request_redraw();
                    }
                }
            }
        }

        let live_count = self.webviews.len();
        let mut browser = self.lock_browser();
        browser.live_webview_count = live_count;
        browser.sleeping_tab_count = total_tabs.saturating_sub(live_count);
        if slept > 0 {
            browser.status_message = format!("Memory Saver: {} arka plan sekmesi uyutuldu.", slept);
        }
        slept
    }

    fn allocate_webview_instance_id(&mut self) -> u64 {
        let id = self.next_webview_instance_id;
        self.next_webview_instance_id = self.next_webview_instance_id.wrapping_add(1).max(1);
        id
    }

    fn handle_webview_browser_process_exited(
        &mut self,
        tab_id: u32,
        instance_id: u64,
        env_generation: u64,
        browser_process_id: Option<u32>,
    ) {
        if !validate_browser_process_exit_event(
            self.shutting_down,
            &self.webview_meta,
            tab_id,
            instance_id,
            env_generation,
        ) {
            return;
        }
        log::debug!(
            target: "oxibrowser_bench",
            "view-process-failed id={tab_id} kind=browser_process_exited"
        );
        let affected =
            select_affected_webviews(&self.webview_meta, env_generation, browser_process_id);
        let affected_non_incognito = affected
            .iter()
            .any(|id| self.webview_meta.get(id).is_some_and(|m| !m.incognito));
        let rtss_hook_loaded = is_rtss_hook_loaded_in_host();
        if rtss_hook_loaded {
            log::warn!(
                "webview_browser_process_exited: host process has RTSSHooks64.dll/RTSSHooks.dll loaded (correlational only, not proof of root cause); tab={tab_id} env_gen={env_generation} affected_count={}",
                affected.len()
            );
        }
        let affected_set: HashSet<u32> = affected.iter().copied().collect();
        for id in &affected {
            if let Some(webview) = self.remove_and_unregister_webview_with_reason(
                *id,
                DownloadInterruptReason::DownloadProcessCrashed,
            ) {
                drop(webview);
            }
        }
        clear_tabs_runtime_state(
            &affected_set,
            &mut self.webview_states,
            &mut self.tab_last_active,
            &mut self.last_autofill_keys,
            &self.pending_media_audio,
            &self.pending_audio_resync,
            &self.pending_cookie_sweeps,
            &self.pending_favicon_requests,
        );
        if let Ok(mut q) = self.pending_media_events.lock() {
            q.clear_tabs(&affected_set);
        }
        if let Ok(mut q) = self.pending_media_positions.lock() {
            q.clear_tabs(&affected_set);
        }
        if let Ok(mut q) = self.pending_media_resets.lock() {
            q.retain(|id| !affected_set.contains(id));
        }
        if let Ok(mut q) = self.pending_media_results.lock() {
            q.retain(|r| !affected_set.contains(&r.tab_id));
        }
        let _ = self.media_position_coordinator.clear_for_tabs(&affected_set);
        self.sync_active_media_pos_filter();
        if self.media_registry.clear_tabs(&affected_set)
            && self.quick_panel_open
            && self.quick_panel_kind == Some(QuickPanelKind::Media)
        {
            self.refresh_quick_panel_snapshot(QuickPanelKind::Media, None);
            self.sync_media_position_subscription(false);
        }
        #[cfg(windows)]
        if should_reset_extension_ui_after_exit(
            self.extension_ui.initialized,
            affected_non_incognito,
            &self.webview_meta,
        ) {
            self.extension_ui.reset_after_browser_process_exit();
        }
        #[cfg(not(windows))]
        let _ = affected_non_incognito;

        self.env_generation = self.env_generation.wrapping_add(1);
        let decision = self
            .webview_recovery
            .on_browser_process_exited(Instant::now(), &affected);
        match decision {
            RecoveryDecision::Suppressed => return,
            RecoveryDecision::Exhausted => {
                log::warn!(
                    "recovery_exhausted tab={tab_id} env_gen={} affected={affected:?}",
                    self.env_generation
                );
            }
            RecoveryDecision::Scheduled(_) => {}
        }
        let live_count = self.webviews.len();
        {
            let mut browser = self.lock_browser();
            browser.live_webview_count = live_count;
            browser.sleeping_tab_count = browser.tabs.len().saturating_sub(live_count);
            browser.status_message = match decision {
                RecoveryDecision::Suppressed => return,
                RecoveryDecision::Exhausted => {
                    webview_recovery_exhausted_message(rtss_hook_loaded)
                }
                RecoveryDecision::Scheduled(_) => {
                    "WebView2 tarayıcı işlemi kapandı; yeniden başlatılıyor...".to_string()
                }
            };
        }
        self.request_redraw();
    }

    fn create_webview_for_tab(
        &mut self,
        window: &Arc<Window>,
        tab_id: u32,
    ) -> Result<CreatedWebView, String> {
        if self.shutting_down {
            return Err("Uygulama kapanıyor.".to_string());
        }
        // instance_id build_as_child öncesinde tahsis edilir ki ilk başlangıç view kimliği
        // build sırasında gelen PageLoadEvent::Finished geri çağrılarıyla birebir eşleşsin.
        let instance_id = self.allocate_webview_instance_id();
        let env_generation = self.env_generation;
        let is_recovering = self.webview_recovery.is_recovering();
        let (
            target,
            incognito,
            initial_muted,
            adblock_enabled,
            cookie_policy,
            startup_origin,
            is_startup_view,
        ) = {
            let mut browser = self.lock_browser();
            let tab = browser.tab(tab_id);
            let incog = tab.map(|t| t.incognito).unwrap_or(false);
            let muted = tab.map(|t| t.muted).unwrap_or(false);
            let tgt = tab
                .map(|t| browser.navigation_target_for_url(&t.url))
                .unwrap_or_else(|| NavigationTarget::Url("https://example.com".to_string()));
            let origin = browser.startup_metrics.origin();
            let claimed = browser.startup_metrics.try_claim_startup_view(
                tab_id,
                instance_id,
                env_generation,
                is_recovering,
            );
            (
                tgt,
                incog,
                muted,
                browser.profile.data.settings.adblock_ubol_enabled,
                browser.profile.data.settings.cookie_policy,
                origin,
                claimed,
            )
        };
        let startup_load_tracker = if is_startup_view {
            Some(Arc::new(Mutex::new(StartupPageLoadTracker::new(
                tab_id,
                instance_id,
                env_generation,
                StartupTargetKind::from_navigation_target(&target),
            ))))
        } else {
            None
        };
        let startup_load_tracker_for_wry = startup_load_tracker.clone();
        let browser_for_startup_wry = self.ui.clone();

        let browser_for_nav = self.ui.clone();
        let upgrades_for_nav = self.pending_https_upgrades.clone();
        let media_audio_for_nav = self.pending_media_audio.clone();
        let media_events_for_nav = self.pending_media_events.clone();
        let media_positions_for_nav = self.pending_media_positions.clone();
        let media_resets_for_nav = self.pending_media_resets.clone();
        let browser_for_title = self.ui.clone();
        let browser_for_load = self.ui.clone();
        let media_audio_for_load = self.pending_media_audio.clone();
        let media_events_for_load = self.pending_media_events.clone();
        let media_positions_for_load = self.pending_media_positions.clone();
        let media_resets_for_load = self.pending_media_resets.clone();
        let audio_resync_for_load = self.pending_audio_resync.clone();
        let cookie_sweeps_for_load = self.pending_cookie_sweeps.clone();
        let browser_for_new_window = self.ui.clone();
        let browser_for_download_started = self.ui.clone();
        let browser_for_download_finished = self.ui.clone();
        let dl_dirty_started = self.quick_panel_download_dirty.clone();
        let dl_dirty_finished = self.quick_panel_download_dirty.clone();
        let dl_proxy_started = self.a11y_proxy.clone();
        let dl_proxy_finished = self.a11y_proxy.clone();
        let browser_for_ipc = self.ui.clone();
        let shortcuts_for_ipc = self.pending_shortcuts.clone();
        let shortcut_limiter_for_ipc = self.shortcut_limiter.clone();
        let vault_actions_for_ipc = self.pending_vault_actions.clone();
        let bookmark_actions_for_ipc = self.pending_bookmark_actions.clone();
        let copy_texts_for_ipc = self.pending_copy_texts.clone();
        let webview_focus_for_ipc = self.pending_webview_focus.clone();
        let find_results_for_ipc = self.pending_find_results.clone();
        let start_searches_for_ipc = self.pending_start_searches.clone();
        let pick_dl_for_ipc = self.pending_pick_download_dir.clone();
        let download_cancels_for_ipc = self.pending_download_cancels.clone();
        let html_fullscreen_for_ipc = self.pending_html_fullscreen.clone();
        let favicon_reqs_for_ipc = self.pending_favicon_requests.clone();
        let media_audio_for_ipc = self.pending_media_audio.clone();
        let media_events_for_ipc = self.pending_media_events.clone();
        let media_positions_for_ipc = self.pending_media_positions.clone();
        let media_pos_filter_for_ipc = self.active_media_pos_filter.clone();
        let media_results_for_ipc = self.pending_media_results.clone();

        let init_script = build_tab_init_script(adblock_enabled, cookie_policy);

        let bounds = self.current_webview_bounds();
        let launch_args = self.launch_hw_args.clone();
        #[cfg(windows)]
        let store_requests = self.extension_ui.requests.clone();

        let mut builder = WebViewBuilder::new_with_web_context(&mut self.web_context)
            .with_bounds(bounds)
            .with_background_color((255, 255, 255, 255))
            .with_devtools(true)
            .with_incognito(incognito)
            .with_clipboard(true)
            .with_back_forward_navigation_gestures(true)
            .with_hotkeys_zoom(false)
            .with_initialization_script(init_script)
            .with_ipc_handler(move |request| {
                let source_url = request.uri().to_string();
                let Ok(message) = serde_json::from_str::<BrowserIpcMessage>(request.body()) else {
                    return;
                };
                match message.kind.as_str() {
                    #[cfg(windows)]
                    "cws-query" | "cws-install" | "cws-manage" => {
                        if let Some(id) = crate::extensions::store_listing_id(&source_url) {
                            if let Ok(mut queue) = store_requests.lock() {
                                queue.insert(tab_id, (id, message.kind));
                            }
                        }
                    }
                    "password-submit" => {
                        if let (Some(username), Some(password)) =
                            (message.username, message.password)
                        {
                            // Güvenilmeyen JS url alanı yerine WebView'in bildirdiği gerçek source URI kullanılır.
                            if let Ok(mut browser) = browser_for_ipc.lock() {
                                browser.save_password_for_tab(
                                    Some(tab_id),
                                    &source_url,
                                    &username,
                                    &password,
                                );
                            }
                        }
                    }
                    "internal-nav" => {
                        if let Some(target_url) = message.url {
                            if let Ok(mut browser) = browser_for_ipc.lock() {
                                let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                                if is_authorized_internal_nav_ipc(&source_url, tab_url, &target_url) {
                                    browser.queue_internal_nav(tab_id, target_url);
                                }
                            }
                        }
                    }
                    "shortcut" => {
                        let allowed = shortcut_limiter_for_ipc
                            .lock()
                            .map(|mut limiter| limiter.allow())
                            .unwrap_or(false);
                        if !allowed {
                            return;
                        }
                        if let Some(raw_action) = message.action {
                            if let Some(action) = parse_shortcut_action(&raw_action) {
                                if let Ok(mut queue) = shortcuts_for_ipc.lock() {
                                    queue.push(action.to_string());
                                }
                            }
                        }
                    }
                    "vault-action" => {
                        let authorized = browser_for_ipc
                            .lock()
                            .ok()
                            .map(|b| {
                                let tab_url = b.tab(tab_id).map(|t| t.url.as_str());
                                is_authorized_vault_ipc(&source_url, tab_url)
                            })
                            .unwrap_or(false);
                        if authorized {
                            if let Some(payload) = message.payload {
                                if let Ok(mut queue) = vault_actions_for_ipc.lock() {
                                    queue.push((tab_id, source_url, payload));
                                }
                            }
                        }
                    }
                    "bookmark-action" => {
                        let authorized = browser_for_ipc
                            .lock()
                            .ok()
                            .map(|b| {
                                let tab_url = b.tab(tab_id).map(|t| t.url.as_str());
                                is_authorized_bookmarks_ipc(&source_url, tab_url)
                            })
                            .unwrap_or(false);
                        if authorized {
                            if let Some(payload) = message.payload {
                                if let Ok(mut queue) = bookmark_actions_for_ipc.lock() {
                                    if queue.len() >= 64 {
                                        queue.remove(0);
                                    }
                                    queue.push((tab_id, source_url, payload));
                                }
                            }
                        }
                    }
                    "copy-text" => {
                        let authorized = browser_for_ipc
                            .lock()
                            .ok()
                            .map(|b| {
                                let tab_url = b.tab(tab_id).map(|t| t.url.as_str());
                                is_authorized_vault_ipc(&source_url, tab_url)
                            })
                            .unwrap_or(false);
                        if authorized {
                            if let Some(text) = message.text {
                                if text.len() <= MAX_VAULT_COPY_BYTES {
                                    if let Ok(mut queue) = copy_texts_for_ipc.lock() {
                                        queue.push((tab_id, source_url, text));
                                    }
                                }
                            }
                        }
                    }
                    "webview-focus" => {
                        if let Ok(mut flag) = webview_focus_for_ipc.lock() {
                            *flag = Some(tab_id);
                        }
                    }
                    "find-result" => {
                        if let (Some(active), Some(total)) = (message.active, message.total) {
                            if let Ok(mut slot) = find_results_for_ipc.lock() {
                                *slot = Some((tab_id, active, total));
                            }
                        }
                    }
                    "start-search" => {
                        let authorized = browser_for_ipc
                            .lock()
                            .ok()
                            .map(|b| {
                                let tab_url = b.tab(tab_id).map(|t| t.url.as_str());
                                is_authorized_start_page_ipc(&source_url, tab_url)
                            })
                            .unwrap_or(false);
                        if authorized {
                            if let Some(text) = message.text {
                                let clean = text.trim().to_string();
                                if !clean.is_empty() && clean.len() <= 2048 {
                                    if let Ok(mut queue) = start_searches_for_ipc.lock() {
                                        queue.push((tab_id, clean));
                                    }
                                }
                            }
                        }
                    }
                    "pick-download-dir" => {
                        let authorized = browser_for_ipc
                            .lock()
                            .ok()
                            .map(|b| {
                                let tab_url = b.tab(tab_id).map(|t| t.url.as_str());
                                is_authorized_settings_ipc(&source_url, tab_url)
                            })
                            .unwrap_or(false);
                        if authorized {
                            if let Ok(mut flag) = pick_dl_for_ipc.lock() {
                                *flag = true;
                            }
                        }
                    }
                    "download-cancel" => {
                        let authorized = browser_for_ipc
                            .lock()
                            .ok()
                            .map(|b| {
                                let tab_url = b.tab(tab_id).map(|t| t.url.as_str());
                                is_authorized_downloads_ipc(&source_url, tab_url)
                            })
                            .unwrap_or(false);
                        if authorized {
                            if let (Some(op_id), Some(action_key)) = (message.op_id, message.text) {
                                if op_id > 0 && is_valid_download_action_key(&action_key) {
                                    if let Ok(mut queue) = download_cancels_for_ipc.lock() {
                                        if queue.len() >= 32 {
                                            queue.remove(0);
                                        }
                                        queue.push(PendingDownloadCancel { op_id, action_key });
                                    }
                                }
                            }
                        }
                    }
                    "ext-install" => {
                        if let Ok(mut browser) = browser_for_ipc.lock() {
                            let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                            if !incognito && is_authorized_extensions_ipc(&source_url, tab_url) {
                                if let Some(raw) = message.text {
                                    if let Some(ext_id) =
                                        crate::extensions::extract_cws_extension_id_from_input(&raw)
                                    {
                                        browser.queue_cws_extension_install(ext_id);
                                    } else {
                                        browser.status_message = "Geçerli bir Chrome Web Store bağlantısı veya 32 karakterlik uzantı kimliği girin.".to_string();
                                    }
                                }
                            }
                        }
                    }
                    "tracker-blocked" => {
                        if let Ok(mut browser) = browser_for_ipc.lock() {
                            let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                            if crate::tracker_guard::is_authorized_tracker_ipc(&source_url, tab_url) {
                                let reqs = crate::tracker_guard::clamp_tracker_tick(
                                    message.blocked_requests.unwrap_or(0),
                                );
                                let cookies = crate::tracker_guard::clamp_tracker_tick(
                                    message.blocked_cookies.unwrap_or(0),
                                );
                                browser.shield.record_tracker_tick(tab_id, reqs, cookies);
                            }
                        }
                    }
                    "html-fullscreen" => {
                        if is_authorized_html_fullscreen_source(&source_url) {
                            if let Some(active) = message.fullscreen {
                                if let Ok(mut slot) = html_fullscreen_for_ipc.lock() {
                                    *slot = Some((tab_id, active));
                                }
                            }
                        }
                    }
                    "favicon" => {
                        if let Some(fav_url) = message.url {
                            let authorized = source_url.trim().to_ascii_lowercase().starts_with("https://")
                                && favicon_cache::is_safe_favicon_url(&fav_url)
                                && browser_for_ipc
                                    .lock()
                                    .ok()
                                    .and_then(|b| b.tab(tab_id).map(|t| !t.incognito && same_http_origin(&source_url, &t.url)))
                                    .unwrap_or(false);
                            if authorized {
                                if let Ok(mut queue) = favicon_reqs_for_ipc.lock() {
                                    if queue.len() < 32 {
                                        queue.push((tab_id, source_url, fav_url));
                                    }
                                }
                            }
                        }
                    }
                    "media-audio" => {
                        if let Some(audible) = message.audible {
                            let authorized = browser_for_ipc
                                .lock()
                                .ok()
                                .and_then(|b| b.tab(tab_id).map(|t| same_http_origin(&source_url, &t.url)))
                                .unwrap_or(false);
                            if authorized {
                                enqueue_audio_signal(&media_audio_for_ipc, tab_id, audible, false);
                            }
                        }
                    }
                    "media-state" => {
                        let authorized = browser_for_ipc
                            .lock()
                            .ok()
                            .and_then(|b| b.tab(tab_id).map(|t| same_http_origin(&source_url, &t.url)))
                            .unwrap_or(false);
                        if authorized {
                            if let (Some(doc_id), Some(raw_ev), Some(seq)) = (
                                message.doc_id,
                                message.event.as_deref(),
                                message.seq,
                            ) {
                                if let Some(event_kind) = MediaEventKind::from_wire(raw_ev) {
                                    let media_id = message.media_id.unwrap_or_default();
                                    let kind = MediaKind::from_wire(message.media_kind.as_deref())
                                        .unwrap_or(MediaKind::Video);
                                    let is_live = message.is_live.unwrap_or(false);
                                    let duration_ms = if is_live {
                                        None
                                    } else {
                                        media_controls::parse_wire_u64_ms(
                                            message.duration_ms.as_ref(),
                                            media_controls::MEDIA_MAX_DURATION_MS,
                                        )
                                    };
                                    let seekable_ranges =
                                        media_controls::parse_wire_seekable_ranges(
                                            message.seekable.as_ref(),
                                            duration_ms,
                                        );
                                    let ev = MediaIpcEvent {
                                        tab_id,
                                        doc_id,
                                        media_id,
                                        seq,
                                        event: event_kind,
                                        kind,
                                        playing: message.playing.unwrap_or(false),
                                        muted: message.muted.unwrap_or(false),
                                        pip_active: message.pip.unwrap_or(false),
                                        pip_supported: message.pip_supported.unwrap_or(false),
                                        title: media_controls::sanitize_media_text(
                                            message.title.as_deref(),
                                            media_controls::MAX_TITLE_CHARS,
                                        ),
                                        artist: media_controls::sanitize_media_text(
                                            message.artist.as_deref(),
                                            media_controls::MAX_ARTIST_CHARS,
                                        ),
                                        duration_ms,
                                        is_live,
                                        volume_pct: media_controls::parse_wire_volume_pct(
                                            message.volume_pct.as_ref(),
                                        ),
                                        playback_rate_bps: media_controls::parse_wire_rate_bps(
                                            message.playback_rate_bps.as_ref(),
                                        ),
                                        seekable_ranges,
                                    };
                                    if let Ok(mut q) = media_events_for_ipc.lock() {
                                        q.push(ev);
                                    }
                                }
                            }
                        }
                    }
                    "media-position" => {
                        let authorized = browser_for_ipc
                            .lock()
                            .ok()
                            .and_then(|b| b.tab(tab_id).map(|t| same_http_origin(&source_url, &t.url)))
                            .unwrap_or(false);
                        if authorized {
                            if let (Some(doc_id), Some(media_id), Some(sub_id), Some(seq)) = (
                                message.doc_id,
                                message.media_id,
                                message.sub_id,
                                message.seq,
                            ) {
                                if media_controls::is_valid_media_token(&doc_id)
                                    && media_controls::is_valid_media_token(&media_id)
                                    && sub_id > 0
                                    && seq > 0
                                {
                                    let filter_ok = media_pos_filter_for_ipc
                                        .lock()
                                        .ok()
                                        .is_some_and(|f| {
                                            media_controls::should_accept_media_position_filter(
                                                *f, tab_id, sub_id,
                                            )
                                        });
                                    if !filter_ok {
                                        return;
                                    }
                                    let is_live = message.is_live.unwrap_or(false);
                                    let duration_ms = if is_live {
                                        None
                                    } else {
                                        media_controls::parse_wire_u64_ms(
                                            message.duration_ms.as_ref(),
                                            media_controls::MEDIA_MAX_DURATION_MS,
                                        )
                                    };
                                    let position_ms = media_controls::parse_wire_u64_ms(
                                        message.position_ms.as_ref(),
                                        media_controls::MEDIA_MAX_POSITION_MS,
                                    );
                                    let seekable_ranges =
                                        media_controls::parse_wire_seekable_ranges(
                                            message.seekable.as_ref(),
                                            duration_ms,
                                        );
                                    if let Ok(mut q) = media_positions_for_ipc.lock() {
                                        q.push(MediaPositionEvent {
                                            tab_id,
                                            doc_id,
                                            media_id,
                                            sub_id,
                                            seq,
                                            position_ms,
                                            duration_ms,
                                            is_live,
                                            seekable_ranges,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    "media-action-result" => {
                        let authorized = browser_for_ipc
                            .lock()
                            .ok()
                            .and_then(|b| b.tab(tab_id).map(|t| same_http_origin(&source_url, &t.url)))
                            .unwrap_or(false);
                        if authorized {
                            if let (Some(doc_id), Some(media_id), Some(action), Some(ok)) = (
                                message.doc_id,
                                message.media_id,
                                message.action,
                                message.ok,
                            ) {
                                if media_controls::is_valid_media_token(&doc_id)
                                    && (media_id.is_empty()
                                        || media_controls::is_valid_media_token(&media_id))
                                    && media_controls::is_allowed_media_action_name(action.as_str())
                                {
                                    let reason = media_controls::sanitize_media_text(
                                        message.reason.as_deref(),
                                        32,
                                    );
                                    if let Ok(mut q) = media_results_for_ipc.lock() {
                                        if q.len() >= MAX_PENDING_MEDIA_RESULTS {
                                            q.remove(0);
                                        }
                                        q.push(MediaActionResult {
                                            tab_id,
                                            doc_id,
                                            media_id,
                                            action,
                                            ok,
                                            reason,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            })
            .with_navigation_handler(move |url| {
                if url == "about:blank" || url.starts_with("data:") {
                    return true;
                }
                if url.starts_with("about:") {
                    if let Ok(mut browser) = browser_for_nav.lock() {
                        let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                        if allow_internal_navigation(tab_url, &url) {
                            browser.queue_internal_nav(tab_id, url);
                        } else {
                            browser.status_message =
                                "Harici sayfadan iç sayfaya yönlendirme engellendi.".to_string();
                        }
                    }
                    return false;
                }
                let (allow_nav, clear_dom_audio, reset_media, upgrade_url) = if let Ok(mut browser) = browser_for_nav.lock() {
                    let prev_url = browser.tab(tab_id).map(|t| t.url.clone()).unwrap_or_default();
                    let prev_audible = browser.tab(tab_id).is_some_and(|t| t.audible);
                    match browser.shield.evaluate_navigation(tab_id, &url) {
                        NavigationDecision::Block { reason, host } => {
                            browser.status_message = format!("OxiShield: {reason} ({host})");
                            (false, false, false, None)
                        }
                        NavigationDecision::UpgradeHttps(https_url) => {
                            browser.status_message =
                                format!("OxiShield: HTTPS yükseltildi ({https_url})");
                            browser.mark_tab_loading(tab_id, &https_url);
                            let cleared = prev_audible && browser.tab(tab_id).is_some_and(|t| !t.audible);
                            let doc_changed = !media_controls::is_fragment_only_navigation(&prev_url, &https_url);
                            (false, cleared, doc_changed, Some(https_url))
                        }
                        NavigationDecision::Allow => {
                            browser.mark_tab_loading(tab_id, &url);
                            let cleared = prev_audible && browser.tab(tab_id).is_some_and(|t| !t.audible);
                            let doc_changed = !media_controls::is_fragment_only_navigation(&prev_url, &url);
                            (true, cleared, doc_changed, None)
                        }
                    }
                } else {
                    (true, false, false, None)
                };
                if clear_dom_audio {
                    clear_pending_dom_audio_for_tab(&media_audio_for_nav, tab_id);
                }
                if reset_media {
                    if let Ok(mut q) = media_events_for_nav.lock() {
                        q.clear_tab(tab_id);
                    }
                    if let Ok(mut q) = media_positions_for_nav.lock() {
                        q.clear_tab(tab_id);
                    }
                    if let Ok(mut q) = media_resets_for_nav.lock() {
                        q.insert(tab_id);
                    }
                }
                if let Some(https_url) = upgrade_url {
                    if let Ok(mut queue) = upgrades_for_nav.lock() {
                        queue.push((tab_id, https_url));
                    }
                }
                allow_nav
            })
            .with_document_title_changed_handler(move |title| {
                if let Ok(mut browser) = browser_for_title.lock() {
                    browser.update_tab_title(tab_id, &title);
                }
            })
            .with_on_page_load_handler(move |event, url| {
                let event_at = Instant::now();
                if matches!(event, PageLoadEvent::Finished) {
                    if let Some(ref tracker) = startup_load_tracker_for_wry {
                        record_startup_wry_page_load_finished(
                            tracker,
                            &browser_for_startup_wry,
                            startup_origin,
                            &url,
                            event_at,
                        );
                    }
                }
                if url == "about:blank" || url.starts_with("data:") {
                    return;
                }
                let is_http = url.starts_with("http://") || url.starts_with("https://");
                let mut clear_dom_audio = false;
                let mut reset_media = false;
                if let Ok(mut browser) = browser_for_load.lock() {
                    let prev_url = browser.tab(tab_id).map(|t| t.url.clone()).unwrap_or_default();
                    match event {
                        PageLoadEvent::Started => {
                            let prev_audible = browser.tab(tab_id).is_some_and(|t| t.audible);
                            browser.mark_tab_loading(tab_id, &url);
                            clear_dom_audio =
                                prev_audible && browser.tab(tab_id).is_some_and(|t| !t.audible);
                            reset_media = !media_controls::is_fragment_only_navigation(&prev_url, &url);
                        }
                        PageLoadEvent::Finished => {
                            browser.finish_tab_load(tab_id, &url);
                        }
                    }
                }
                if clear_dom_audio {
                    clear_pending_dom_audio_for_tab(&media_audio_for_load, tab_id);
                }
                if reset_media {
                    if let Ok(mut q) = media_events_for_load.lock() {
                        q.clear_tab(tab_id);
                    }
                    if let Ok(mut q) = media_positions_for_load.lock() {
                        q.clear_tab(tab_id);
                    }
                    if let Ok(mut q) = media_resets_for_load.lock() {
                        q.insert(tab_id);
                    }
                }
                if matches!(event, PageLoadEvent::Finished) {
                    if let Ok(mut queue) = audio_resync_for_load.lock() {
                        queue.insert(tab_id);
                    }
                    if is_http {
                        if let Ok(mut queue) = cookie_sweeps_for_load.lock() {
                            queue.insert(tab_id);
                        }
                    }
                }
            })
            .with_new_window_req_handler(move |url, _features| {
                if let Ok(mut browser) = browser_for_new_window.lock() {
                    browser.queue_new_tab_from(tab_id, url);
                }
                NewWindowResponse::Deny
            });

        #[cfg(windows)]
        let bridge_mode = select_download_bridge_mode(true, self.native_downloads_available);
        #[cfg(not(windows))]
        let bridge_mode = select_download_bridge_mode(false, None);

        // Single-owner guarantee: on Windows when using the native WebView2 bridge, do NOT
        // attach wry's download handlers to the same WebView (wry 0.55 listens to
        // DownloadStarting if either callback is set).
        if bridge_mode == DownloadBridgeMode::WryFallback {
            builder = builder
                .with_download_started_handler(move |url, path| {
                    if let Some(ext_id) =
                        crate::extensions::extract_cws_extension_id_from_download_url(&url)
                    {
                        // Only the store listing and the internal installer may initiate installs.
                        // A redirected download from an unrelated site is not user consent.
                        log::debug!("WebView CRX indirmesi durduruldu: {ext_id}");
                        return false;
                    }
                    let downloads_dir = browser_for_download_started
                        .lock()
                        .map(|b| b.effective_download_dir())
                        .unwrap_or_else(|_| {
                            dirs::download_dir()
                                .or_else(dirs::home_dir)
                                .unwrap_or_else(|| PathBuf::from("."))
                        });
                    if let Ok(mut browser) = browser_for_download_started.lock() {
                        let target = browser.available_download_path(download_target_for_url(
                            &url,
                            path,
                            &downloads_dir,
                        ));
                        *path = target.clone();
                        browser.record_download_started_for_tab(tab_id, url, target);
                    } else {
                        return false;
                    }
                    if !incognito {
                        dl_dirty_started.store(true, std::sync::atomic::Ordering::Release);
                        let _ = dl_proxy_started.send_event(AppEvent::DownloadsChanged);
                    }
                    true
                })
                .with_download_completed_handler(move |url, path, success| {
                    if crate::extensions::extract_cws_extension_id_from_download_url(&url).is_some()
                    {
                        return;
                    }
                    if let Ok(mut browser) = browser_for_download_finished.lock() {
                        browser.record_download_finished_for_tab(tab_id, url, path, success);
                    }
                    if !incognito {
                        dl_dirty_finished.store(true, std::sync::atomic::Ordering::Release);
                        let _ = dl_proxy_finished.send_event(AppEvent::DownloadsChanged);
                    }
                });
        }

        builder = match target {
            NavigationTarget::Url(url) => builder.with_url(url),
            NavigationTarget::Html { html, .. } => builder.with_html(html),
        };

        #[cfg(target_os = "windows")]
        {
            use wry::WebViewBuilderExtWindows;
            builder = builder
                .with_additional_browser_args(launch_args)
                .with_browser_extensions_enabled(true);
        }

        let view = match builder.build_as_child(window.as_ref()) {
            Ok(view) => view,
            Err(err) => {
                if let Some(ref tracker) = startup_load_tracker {
                    abort_startup_view_tracking(
                        tracker,
                        &self.ui,
                        tab_id,
                        instance_id,
                        env_generation,
                    );
                }
                log::warn!(
                    "build_as_child failed tab={tab_id} env_gen={env_generation} err={err:?}"
                );
                return Err(err.to_string());
            }
        };
        let created_elapsed_ms = startup_elapsed_ms(startup_origin, Instant::now());
        if self.shutting_down {
            if let Some(ref tracker) = startup_load_tracker {
                abort_startup_view_tracking(tracker, &self.ui, tab_id, instance_id, env_generation);
            }
            return Err("Uygulama kapanıyor.".to_string());
        }
        #[cfg(windows)]
        let download_starting_token = if bridge_mode == DownloadBridgeMode::NativeWebView2 {
            match install_native_download_handler(
                &view,
                tab_id,
                instance_id,
                env_generation,
                incognito,
                self.ui.clone(),
                self.native_downloads.clone(),
                self.download_ui_throttle.clone(),
                self.quick_panel_download_dirty.clone(),
                self.a11y_proxy.clone(),
            ) {
                Ok(token) => {
                    self.native_downloads_available = Some(true);
                    Some(token)
                }
                Err(err) => {
                    log::warn!(
                        "Yerel WebView2 indirme köprüsü kurulamadı; eski Wry akışına dönülüyor: {err}"
                    );
                    self.native_downloads_available = Some(false);
                    drop(view);
                    if let Some(ref tracker) = startup_load_tracker {
                        abort_startup_view_tracking(
                            tracker,
                            &self.ui,
                            tab_id,
                            instance_id,
                            env_generation,
                        );
                    }
                    return self.create_webview_for_tab(window, tab_id);
                }
            }
        } else {
            None
        };
        #[cfg(windows)]
        let startup_nav_tokens = if let Some(ref tracker) = startup_load_tracker {
            let tokens = install_startup_navigation_handlers(
                &view,
                tab_id,
                instance_id,
                env_generation,
                startup_origin,
                tracker.clone(),
                self.ui.clone(),
            );
            if tokens.is_none() {
                log::warn!(
                    "install_startup_navigation_handlers failed tab={tab_id} inst={instance_id} env_gen={env_generation}"
                );
            }
            tokens
        } else {
            None
        };
        // Windows'ta wry'nin add_NavigationCompleted geri çağrısı args.IsSuccess() bilgisini düşürdüğü
        // için build sonrası karar yalnızca native handler'a bırakılır.
        let native_nav_completed_active = cfg!(windows);
        #[cfg(windows)]
        let browser_process_id = query_webview_browser_process_id(&view);
        #[cfg(not(windows))]
        let browser_process_id = None;
        #[cfg(windows)]
        if let Err(err) =
            crate::site_security::install_permission_handler(&view, Arc::downgrade(&self.ui), incognito)
        {
            if let Some(tok) = download_starting_token {
                remove_native_download_starting_handler(&view, tok);
            }
            if let Some(tokens) = startup_nav_tokens {
                remove_startup_navigation_handlers(&view, tokens);
            }
            if let Some(ref tracker) = startup_load_tracker {
                abort_startup_view_tracking(tracker, &self.ui, tab_id, instance_id, env_generation);
            }
            log::warn!(
                "install_permission_handler failed tab={tab_id} inst={instance_id} env_gen={env_generation} err={err:?}"
            );
            return Err(format!("WebView2 izin işleyicisi kurulamadı: {err}"));
        }
        #[cfg(windows)]
        let process_failed_token = install_process_failed_handler(
            &view,
            tab_id,
            instance_id,
            env_generation,
            browser_process_id,
            self.a11y_proxy.clone(),
        );
        #[cfg(windows)]
        if process_failed_token.is_none() {
            log::warn!(
                "install_process_failed_handler failed tab={tab_id} inst={instance_id} env_gen={env_generation}"
            );
        }
        #[cfg(windows)]
        if self.shutting_down {
            if let Some(tok) = download_starting_token {
                remove_native_download_starting_handler(&view, tok);
            }
            if let Some(tokens) = startup_nav_tokens {
                remove_startup_navigation_handlers(&view, tokens);
            }
            if let Some(token) = process_failed_token {
                let _ = remove_process_failed_handler(&view, token);
            }
            if let Some(ref tracker) = startup_load_tracker {
                abort_startup_view_tracking(tracker, &self.ui, tab_id, instance_id, env_generation);
            }
            return Err("Uygulama kapanıyor.".to_string());
        }
        #[cfg(windows)]
        let (native_audio_supported, native_mute_supported) = install_native_audio_and_mute(
            &view,
            tab_id,
            initial_muted,
            self.pending_media_audio.clone(),
        );
        #[cfg(windows)]
        if native_audio_supported {
            let _ = view.evaluate_script(js_set_dom_audio_enabled_script(false));
        }
        #[cfg(windows)]
        let needs_js_mute_resync = initial_muted && !native_mute_supported;
        #[cfg(not(windows))]
        let needs_js_mute_resync = initial_muted;
        if needs_js_mute_resync {
            if let Ok(mut queue) = self.pending_audio_resync.lock() {
                queue.insert(tab_id);
            }
        }
        Ok(CreatedWebView {
            webview: view,
            meta: WebViewMeta {
                instance_id,
                env_generation,
                browser_process_id,
                incognito,
                #[cfg(windows)]
                process_failed_token,
                #[cfg(windows)]
                download_starting_token,
            },
            created_elapsed_ms,
            startup_load_tracker,
            native_nav_completed_active,
            #[cfg(windows)]
            startup_nav_tokens,
            #[cfg(windows)]
            native_audio_supported,
            #[cfg(windows)]
            native_mute_supported,
        })
    }

    fn update_webview_bounds(&mut self) {
        let size = self
            .window
            .as_ref()
            .map(|window| window.inner_size())
            .unwrap_or_else(|| winit::dpi::PhysicalSize::new(1024, 768));
        let active_id = self.lock_browser().active_tab_id();
        let fullscreen = self.fullscreen.is_active();
        let top_chrome = if fullscreen {
            0.0
        } else {
            self.top_chrome_height()
        };
        let sidebar_w = self.current_sidebar_width();
        let updates = plan_webview_geometry_updates(
            &self.split_view,
            active_id,
            fullscreen,
            size.width,
            size.height,
            self.scale_factor,
            top_chrome,
            sidebar_w,
        );
        for (tab_id, bounds, bounds_key) in updates {
            if let Some(webview) = self.webviews.get(&tab_id) {
                let state = self.webview_states.entry(tab_id).or_default();
                if should_apply_bounds(state.visible, state.bounds, bounds_key)
                    && webview.set_bounds(bounds).is_ok()
                {
                    state.bounds = Some(bounds_key);
                }
            }
        }
    }

    fn handle_cookie_page(&mut self, id: u32, input: &str) -> bool {
        let input = input.trim();
        let domain = input.strip_prefix("about:delete-cookies-");
        let clear = input == "about:clear-cookies";
        if domain.is_none() && !clear && input != "about:cookies" { return false; }
        let Some(view) = self.webviews.get(&id) else { return true; };
        let result = (|| {
            let domain = domain.map(|s| crate::cookies::percent_decode_domain(s)
                .filter(|d| !d.trim().is_empty()).ok_or("Geçersiz cookie alan adı")).transpose()?;
            let (remaining, removed, failed) = verify_cookie_deletions(
                || view.cookies().ok(),
                |c| clear || domain.as_ref().is_some_and(|d| {
                    crate::cookies::same_cookie_domain(c.domain().unwrap_or_default(), d)
                }),
                |c| view.delete_cookie(c).is_ok(),
            )?;
            let message = if failed > 0 {
                format!("{removed} çerez silindi. {failed} çerez silinemedi veya doğrulanamadı.")
            } else if clear || domain.is_some() {
                format!("{removed} çerez silindi.")
            } else { format!("{} çerez WebView deposundan okundu.", remaining.len()) };
            Ok::<_, String>((remaining, message))
        })();
        let target = {
            let mut b = self.lock_browser();
            let Some(target) = b.with_temp_active_tab(id, |br| br.finish_cookie_page(result)) else {
                return true;
            };
            b.persist_session_ui();
            target
        };
        apply_navigation_target(view, target);
        self.request_redraw();
        true
    }

    fn navigate_active(&mut self, input: &str) {
        self.close_omnibox();
        let active = self.lock_browser().active_tab_id();
        if active.is_some_and(|id| self.handle_cookie_page(id, input)) { return; }
        let mut maybe_cookies = None;
        let normalized_preview = input.trim();
        if matches!(
            normalized_preview,
            "about:account"
                | "about:profile"
                | "about:settings"
        ) {
            let is_incognito = {
                let browser = self.lock_browser();
                browser
                    .active_tab_id()
                    .and_then(|id| browser.tab(id))
                    .map(|t| t.incognito)
                    .unwrap_or(false)
            };
            if let Some(wv) = self.active_webview() {
                if !is_incognito {
                    if let Ok(raw_cookies) = wv.cookies() {
                        maybe_cookies = Some(
                            raw_cookies
                                .into_iter()
                                .map(|c| CookieItem {
                                    name: c.name().to_string(),
                                    value: String::new(), // Cookie değeri bellekte/sayfada gereksiz açılmaz
                                    domain: c.domain().unwrap_or("").to_string(),
                                    path: c.path().unwrap_or("/").to_string(),
                                    created_at: 0,
                                    expires_at: None,
                                })
                                .collect(),
                        );
                    }
                }
            }
        }
        let (tab_id, target, synced_ext_dir, vertical_tabs_changed) = {
            let mut browser = self.lock_browser();
            if let Some(cookies) = maybe_cookies {
                browser.sync_cookies_from_webview(cookies);
            }
            let source_id = browser.active_tab_id();
            let prev_vertical = browser.profile.data.settings.vertical_tabs;
            let target = browser.plan_navigation(input);
            let next_vertical = browser.profile.data.settings.vertical_tabs;
            let ext_dir = if normalized_preview.starts_with("about:action/ext-")
                || normalized_preview == "about:adblock-toggle"
            {
                Some(crate::extensions::sync_all_active_extensions(
                    &browser.profile_dir(),
                    browser.profile.data.settings.adblock_ubol_enabled,
                    &browser.profile.data.extensions,
                ))
            } else {
                None
            };
            let vt_change = (prev_vertical != next_vertical).then_some(next_vertical);
            (source_id, target, ext_dir, vt_change)
        };
        if let Some(dir) = synced_ext_dir {
            self.active_extensions_dir = dir;
            #[cfg(windows)]
            self.sync_runtime_extensions();
        }

        if self.webview_recovery.is_paused_or_exhausted() {
            self.webview_recovery.request_manual_retry();
        }
        self.sync_webviews();
        if let Some(next_vertical) = vertical_tabs_changed {
            self.sync_vertical_tabs_layout(next_vertical);
        }
        if let Some(tab_id) = tab_id {
            let is_html = matches!(target, NavigationTarget::Html { .. });
            if is_html {
                self.reset_media_for_tab(tab_id);
            }
            if let Some(webview) = self.webviews.get(&tab_id) {
                apply_navigation_target(webview, target);
                if !is_html {
                    let _ = webview.focus();
                }
            }
        }
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    /// Arka plan sekmesinde `plan_navigation` çalıştırıp önceki aktif sekmeyi hem bellekte
    /// hem diskte geri yükler; uzantı/reklam engelleyici durumu değiştiyse çalışma dizinini eşitler.
    fn navigate_background_tab_in_browser(
        browser: &mut Browser,
        tab_id: u32,
        input: &str,
    ) -> Option<(NavigationTarget, Option<Option<PathBuf>>, Option<bool>)> {
        let normalized_preview = input.trim();
        let prev_active = browser.active_tab_id();
        let (target, ext_dir, vt_change) = browser.with_temp_active_tab(tab_id, |br| {
            let prev_vertical = br.profile.data.settings.vertical_tabs;
            let prev_ubol = br.profile.data.settings.adblock_ubol_enabled;
            let prev_exts = br.profile.data.extensions.clone();
            let target = br.plan_navigation(input);
            let next_vertical = br.profile.data.settings.vertical_tabs;
            let ext_changed = br.profile.data.settings.adblock_ubol_enabled != prev_ubol
                || br.profile.data.extensions != prev_exts
                || normalized_preview.starts_with("about:action/ext-")
                || normalized_preview == "about:adblock-toggle";
            let ext_dir = ext_changed.then(|| {
                crate::extensions::sync_all_active_extensions(
                    &br.profile_dir(),
                    br.profile.data.settings.adblock_ubol_enabled,
                    &br.profile.data.extensions,
                )
            });
            let vt_change = (prev_vertical != next_vertical).then_some(next_vertical);
            (target, ext_dir, vt_change)
        })?;
        let is_profile_error_action = normalized_preview.eq_ignore_ascii_case("about:profile-retry")
            || normalized_preview.eq_ignore_ascii_case("about:profile-exit-request")
            || normalized_preview.eq_ignore_ascii_case("about:profile-exit-confirm")
            || normalized_preview.eq_ignore_ascii_case("about:profile-exit-cancel");
        if prev_active.is_some_and(|p| p != tab_id) && !is_profile_error_action {
            browser.persist_session_ui();
        }
        Some((target, ext_dir, vt_change))
    }

    fn navigate_tab(&mut self, tab_id: u32, input: &str) {
        if is_download_page_action(input.trim())
            || input.trim().starts_with("about:action/toggle-toolbar-pin/")
            || input.trim() == "about:action/reset-toolbar-pins"
            || input.trim() == "about:action/toggle-ctrl-tab-mru"
        {
            // The tab can have navigated since the IPC message was queued.
            if !allow_internal_navigation(self.lock_browser().tab(tab_id).map(|t| t.url.as_str()), input) {
                return;
            }
            self.set_focused_toolbar_btn(None);
        }
        let is_active = self.lock_browser().active_tab_id() == Some(tab_id);
        if is_active {
            self.navigate_active(input);
            return;
        }
        if self.handle_cookie_page(tab_id, input) { return; }
        let Some((target, synced_ext_dir, vertical_tabs_changed)) = ({
            let mut browser = self.lock_browser();
            Self::navigate_background_tab_in_browser(&mut browser, tab_id, input)
        }) else {
            return;
        };
        if let Some(dir) = synced_ext_dir {
            self.active_extensions_dir = dir;
            #[cfg(windows)]
            self.sync_runtime_extensions();
        }
        if let Some(next_vertical) = vertical_tabs_changed {
            self.sync_vertical_tabs_layout(next_vertical);
        }
        if matches!(target, NavigationTarget::Html { .. }) {
            self.reset_media_for_tab(tab_id);
        }
        if let Some(webview) = self.webviews.get(&tab_id) {
            apply_navigation_target(webview, target);
        }
        self.request_redraw();
    }

    fn create_tab(&mut self, url: &str) {
        {
            let mut browser = self.lock_browser();
            browser.open_new_tab(Some(url));
            browser.persist_session_ui();
        }
        if self.webview_recovery.is_exhausted() {
            self.webview_recovery.request_manual_retry();
        }
        self.sync_webviews();
        self.tab_scroll_follow_active = true;
        self.sidebar_scroll_follow_active = true;
        self.reconcile_palette_after_tab_change();
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    fn create_incognito_tab(&mut self) {
        {
            let mut browser = self.lock_browser();
            browser.new_incognito_tab("about:welcome");
            browser.persist_session_ui();
        }
        if self.webview_recovery.is_exhausted() {
            self.webview_recovery.request_manual_retry();
        }
        self.sync_webviews();
        self.tab_scroll_follow_active = true;
        self.sidebar_scroll_follow_active = true;
        self.reconcile_palette_after_tab_change();
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    fn close_tab(&mut self, tab_id: u32) {
        let (closed, was_incognito, active_changed) = {
            let mut browser = self.lock_browser();
            let prev_active = browser.active_tab_id();
            let incog = browser
                .tab(tab_id)
                .map(|t| t.incognito)
                .unwrap_or(false);
            let other = self.split_view.other(tab_id);
            let did_close = browser.close_tab_by_id(tab_id);
            if did_close {
                if let Some(id) = other {
                    browser.switch_to_tab_id(id);
                    browser.persist_session_ui();
                }
                browser.autofill.clear_tab(tab_id);
            }
            (did_close, incog, browser.active_tab_id() != prev_active)
        };
        if !closed {
            self.request_redraw();
            return;
        }
        if let Some(webview) = self.remove_and_unregister_webview(tab_id) {
            if was_incognito {
                let _ = webview.clear_all_browsing_data();
            }
            drop(webview);
        }
        clear_tab_runtime_state(
            tab_id,
            &mut self.webview_states,
            &mut self.tab_last_active,
            &mut self.last_autofill_keys,
            &self.pending_media_audio,
            &self.pending_audio_resync,
            &self.pending_cookie_sweeps,
            &self.pending_favicon_requests,
        );
        self.clear_media_for_tab(tab_id);
        self.sync_webviews();
        self.tab_scroll_follow_active = true;
        if active_changed {
            self.sidebar_scroll_follow_active = true;
        }
        self.dismissed_unlock_banners.retain(|(id, _)| *id != tab_id);
        self.last_banner_check_key = None;
        self.reconcile_palette_after_tab_change();
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    fn reopen_last_closed_tab(&mut self) {
        let reopened = {
            let mut browser = self.lock_browser();
            browser.reopen_last_closed_tab()
        };
        if reopened.is_some() {
            self.sync_webviews();
            self.tab_scroll_follow_active = true;
            self.sidebar_scroll_follow_active = true;
            self.reconcile_palette_after_tab_change();
            self.refresh_autofill_banner_force();
            self.request_redraw();
        }
    }

    fn switch_to_tab_index(&mut self, idx: usize) {
        let target = {
            let browser = self.lock_browser();
            browser
                .tabs
                .get(idx)
                .map(|t| (browser.window_owner_id(), t.id))
        };
        if let Some((owner_id, tab_id)) = target {
            self.complete_tab_switch(tab_id, Some(owner_id), false);
        }
    }

    fn switch_to_last_tab(&mut self) {
        let last_idx = {
            let browser = self.lock_browser();
            browser.tabs.len().checked_sub(1)
        };
        if let Some(idx) = last_idx {
            self.switch_to_tab_index(idx);
        }
    }

    fn switch_to_prev_tab(&mut self) {
        let target = {
            let browser = self.lock_browser();
            if browser.tabs.is_empty() {
                None
            } else {
                let prev = if browser.active_tab == 0 {
                    browser.tabs.len() - 1
                } else {
                    browser.active_tab - 1
                };
                browser
                    .tabs
                    .get(prev)
                    .map(|t| (browser.window_owner_id(), t.id))
            }
        };
        if let Some((owner_id, tab_id)) = target {
            self.complete_tab_switch(tab_id, Some(owner_id), false);
        }
    }

    fn switch_to_next_tab(&mut self) {
        let target = {
            let browser = self.lock_browser();
            if browser.tabs.is_empty() {
                None
            } else {
                let next = (browser.active_tab + 1) % browser.tabs.len();
                browser
                    .tabs
                    .get(next)
                    .map(|t| (browser.window_owner_id(), t.id))
            }
        };
        if let Some((owner_id, tab_id)) = target {
            self.complete_tab_switch(tab_id, Some(owner_id), false);
        }
    }

    fn switch_to_previous_active_tab(&mut self, expected_owner_id: Option<u64>) {
        let target = {
            let browser = self.lock_browser();
            if expected_owner_id.is_some_and(|id| id != browser.window_owner_id()) {
                None
            } else {
                browser
                    .previous_active_tab_id()
                    .map(|tab_id| (browser.window_owner_id(), tab_id))
            }
        };
        if let Some((owner_id, tab_id)) = target {
            self.complete_tab_switch(tab_id, Some(owner_id), true);
        }
    }

    fn toggle_toolbar_focus(&mut self) {
        // F6 cycles toolbar -> visible bookmark bar -> visible autofill banner -> web content.
        if self.focused_toolbar_btn.is_some()
            || self.focused_bookmark_url.is_some()
            || self.focused_autofill_btn.is_some()
        {
            let from_toolbar = self.focused_toolbar_btn.is_some();
            let from_bookmarks = self.focused_bookmark_url.is_some();
            let show_bookmarks =
                from_toolbar && self.lock_browser().profile.data.settings.show_bookmarks_bar;
            let show_autofill = (from_toolbar || from_bookmarks)
                && self.active_autofill_banner.is_some();
            self.clear_all_chrome_focus(true);
            if show_bookmarks {
                let bar_y = self.layer_layout().bookmarks_bar_y;
                let width = self
                    .window
                    .as_ref()
                    .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
                    .unwrap_or(self.window_width);
                self.focused_bookmark_url = self
                    .ensure_bookmarks_bar_cache(bar_y, width)
                    .first()
                    .map(|chip| chip.url.clone());
            }
            if self.focused_bookmark_url.is_none() && show_autofill {
                self.focused_autofill_btn =
                    Some(crate::autofill_banner::AutofillBannerHit::PrimaryAction);
            }
            if self.focused_bookmark_url.is_some() || self.focused_autofill_btn.is_some() {
                self.push_main_a11y_focus_sync();
                self.focus_parent_window_now();
            } else {
                self.push_main_a11y_focus_sync();
                self.focus_active_webview();
            }
        } else {
            self.clear_all_chrome_focus(true);
            let next = self.step_toolbar_focus(None, true);
            self.set_focused_toolbar_btn(next);
            self.push_main_a11y_focus_sync();
            self.focus_parent_window_now();
        }
        self.request_redraw();
    }

    fn leave_url_editor(&mut self) {
        self.close_omnibox();
        self.focus_target = FocusTarget::WebPage;
        self.url_input.anchor = None;
        let mut browser = self.lock_browser();
        if browser.url_bar_focused {
            browser.blur_url_bar();
        }
    }

    fn set_focused_toolbar_btn(&mut self, next: Option<ChromeHit>) {
        if next.is_some() {
            self.clear_all_chrome_focus(true);
        }
        self.focused_toolbar_btn = next;
        self.menu_focused = next == Some(ChromeHit::Menu);
    }

    fn step_toolbar_focus(&self, current: Option<ChromeHit>, forward: bool) -> Option<ChromeHit> {
        let (ext_count, pins, can_back, can_forward) = {
            let browser = self.lock_browser();
            let active_tab = browser.active_tab();
            (
                browser
                    .profile
                    .data
                    .extensions
                    .iter()
                    .filter(|e| e.enabled)
                    .take(MAX_TOOLBAR_EXTENSIONS)
                    .count(),
                browser.profile.data.settings.toolbar_pins,
                active_tab.is_some_and(|t| t.history_pos > 0),
                active_tab.is_some_and(|t| t.history_pos + 1 < t.history.len()),
            )
        };
        let logical_width = self
            .window
            .as_ref()
            .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
            .unwrap_or(self.window_width);
        let has_media = self.media_registry.has_toolbar_media();
        let layout = toolbar_layout_for_media(logical_width, ext_count, pins, has_media);
        let (back, next) = self.web_history();
        layout
            .step_focus(current.and_then(ChromeHit::to_nav), forward, can_back || back, can_forward || next)
            .map(ChromeHit::from_nav)
    }

    fn open_or_focus_internal_tab(&mut self, target_url: &str) {
        if self.quick_panel_open {
            self.close_quick_panel_popup(true);
        }
        self.leave_url_editor();
        self.set_focused_toolbar_btn(None);
        let (id, created_new) = {
            let mut browser = self.lock_browser();
            let res = browser.open_or_focus_internal_tab(target_url);
            browser.persist_session_ui();
            res
        };
        if created_new && self.webview_recovery.is_exhausted() {
            self.webview_recovery.request_manual_retry();
        }
        // Existing internal pages are snapshots. Rebuild their contents without
        // creating a second tab or adding a redundant history entry.
        let refresh = !created_new && self.webviews.contains_key(&id);
        self.sync_webviews();
        if refresh {
            if let Some(view) = self.webviews.get(&id) {
                let target = {
                    let browser = self.lock_browser();
                    let url = browser.tab(id).map_or(target_url, |tab| tab.url.as_str());
                    browser.navigation_target_for_url(url)
                };
                apply_navigation_target(view, target);
            }
        }
        self.tab_scroll_follow_active = true;
        self.sidebar_scroll_follow_active = true;
        self.reconcile_palette_after_tab_change();
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    fn activate_toolbar_control(&mut self, event_loop: &ActiveEventLoop, control: ChromeHit) {
        match control {
            ChromeHit::Back => self.go_back_active(),
            ChromeHit::Forward => self.go_forward_active(),
            ChromeHit::Refresh => {
                if !self.stop_loading_active() {
                    self.reload_active();
                }
            }
            ChromeHit::Home => {
                let home = self.lock_browser().profile.data.settings.home_url.clone();
                self.navigate_active(&home);
            }
            ChromeHit::FindToggle => self.toggle_find_bar_with_origin(Some(ChromeHit::FindToggle)),
            ChromeHit::SearchAction => {
                let query = self.url_input.text.trim().to_string();
                if self.focus_target == FocusTarget::UrlBar && !query.is_empty() {
                    self.focus_target = FocusTarget::WebPage;
                    self.url_input.anchor = None;
                    {
                        let mut b = self.lock_browser();
                        b.url_bar_focused = false;
                        b.url_bar_text = query.clone();
                    }
                    self.navigate_active(&query);
                } else {
                    self.focus_url_bar_and_select_all();
                }
            }
            ChromeHit::Bookmark => {
                self.lock_browser().toggle_bookmark_active();
                self.request_redraw();
            }
            ChromeHit::QuickAccess(QuickAction::TabSearch) => {
                self.toggle_palette_with_query_and_origin("@sekme ", Some(control));
            }
            ChromeHit::QuickAccess(QuickAction::Downloads) => {
                self.toggle_quick_panel(QuickPanelKind::Downloads);
            }
            ChromeHit::QuickAccess(QuickAction::Settings) => {
                self.toggle_quick_panel(QuickPanelKind::Settings);
            }
            ChromeHit::Media => {
                self.toggle_quick_panel(QuickPanelKind::Media);
            }
            ChromeHit::QuickAccess(action) => {
                if let Some(target_url) = action.target_url() {
                    self.open_or_focus_internal_tab(target_url);
                }
            }
            ChromeHit::Extension(index) => {
                #[cfg(windows)]
                self.open_extension(event_loop, index, false);
                #[cfg(not(windows))]
                self.open_or_focus_internal_tab("about:extensions");
            }
            ChromeHit::Vault => self.open_or_focus_internal_tab("about:vault"),
            ChromeHit::Profile => self.open_or_focus_internal_tab("about:account"),
            ChromeHit::Menu => self.toggle_menu(),
            _ => {}
        }
    }

    fn complete_tab_switch(
        &mut self,
        tab_id: u32,
        expected_owner_id: Option<u64>,
        focus_if_unchanged: bool,
    ) -> bool {
        let (result, updated_groups, left_url_editor) = {
            let mut browser = self.lock_browser();
            let owner_id = expected_owner_id.unwrap_or_else(|| browser.window_owner_id());
            let res = browser.switch_to_tab_id_for_window(owner_id, tab_id);
            if !res.found {
                drop(browser);
                if focus_if_unchanged {
                    self.focus_active_webview();
                }
                return false;
            }
            let was_url_focused = browser.url_bar_focused || self.focus_target == FocusTarget::UrlBar;
            if was_url_focused {
                browser.blur_url_bar();
            }
            let updated_groups = if res.group_expanded {
                browser.persist_session_ui();
                Some(browser.tab_groups.clone())
            } else {
                if browser.profile.data.settings.ctrl_tab_mru && res.active_changed {
                    browser.persist_session_ui();
                }
                None
            };
            (res, updated_groups, was_url_focused)
        };
        let left_find_bar = self.focus_target == FocusTarget::FindBar;
        if left_url_editor {
            self.close_omnibox();
            self.focus_target = FocusTarget::WebPage;
            self.url_input.anchor = None;
        } else if left_find_bar {
            self.focus_target = FocusTarget::WebPage;
        }
        if let Some(groups) = updated_groups {
            self.tab_groups = groups;
        }
        if result.active_changed || result.group_expanded || left_url_editor || left_find_bar {
            self.set_focused_toolbar_btn(None);
            if self.webview_recovery.is_exhausted() {
                self.webview_recovery.request_manual_retry();
            }
            self.sync_webviews();
            self.tab_scroll_follow_active = true;
            self.sidebar_scroll_follow_active = true;
            self.refresh_autofill_banner_force();
            self.request_redraw();
        } else if focus_if_unchanged {
            self.set_focused_toolbar_btn(None);
            self.focus_active_webview();
        }
        true
    }

    fn switch_to_tab_by_id(&mut self, tab_id: u32) {
        self.complete_tab_switch(tab_id, None, false);
    }

    fn vault_state_tag(state: crate::vault_locker::VaultLockState) -> u8 {
        match state {
            crate::vault_locker::VaultLockState::Uninitialized => 0,
            crate::vault_locker::VaultLockState::Locked => 1,
            crate::vault_locker::VaultLockState::Unlocked => 2,
        }
    }

    fn refresh_autofill_banner(&mut self) {
        let key_opt = {
            let browser = self.lock_browser();
            browser.active_tab().map(|tab| {
                (
                    tab.id,
                    tab.url.clone(),
                    browser.profile.data.passwords.len() + browser.vault_locker.entry_count(),
                    Self::vault_state_tag(browser.vault_locker.state()),
                )
            })
        };
        if key_opt.is_none() || self.last_banner_check_key == key_opt {
            return;
        }
        self.refresh_autofill_banner_force();
    }

    fn refresh_autofill_banner_force(&mut self) {
        let (key_opt, next_banner) = {
            let browser = self.lock_browser();
            let Some(tab) = browser.active_tab() else {
                return;
            };
            let key = (
                tab.id,
                tab.url.clone(),
                browser.profile.data.passwords.len() + browser.vault_locker.entry_count(),
                Self::vault_state_tag(browser.vault_locker.state()),
            );
            let banner = if tab.incognito || !tab.url.starts_with("https://") {
                None
            } else {
                let credentials = browser.credentials_for_url(&tab.url);
                if !credentials.is_empty() {
                    browser
                        .autofill
                        .should_prompt_banner(
                            tab.id,
                            &tab.url,
                            tab.incognito,
                            true,
                            credentials.len(),
                        )
                        .map(|prompt| {
                            let username_preview = credentials
                                .last()
                                .map(|c| c.username.clone())
                                .unwrap_or_default();
                            crate::autofill_banner::AutofillBannerMode::PromptCredentials {
                                tab_id: prompt.tab_id,
                                origin: prompt.origin,
                                username_preview,
                                credential_count: prompt.credential_count,
                            }
                        })
                } else if browser.vault_locked_for_url(&tab.url) {
                    Browser::origin_for_url(&tab.url).and_then(|origin| {
                        if self.dismissed_unlock_banners.contains(&(tab.id, origin.clone())) {
                            None
                        } else {
                            Some(
                                crate::autofill_banner::AutofillBannerMode::PromptUnlockVault {
                                    tab_id: tab.id,
                                    origin,
                                },
                            )
                        }
                    })
                } else {
                    None
                }
            };
            (Some(key), banner)
        };
        self.last_banner_check_key = key_opt;
        if next_banner != self.active_autofill_banner {
            self.active_autofill_banner = next_banner;
            self.hovered_autofill_btn = None;
            self.focused_autofill_btn = None;
            self.update_webview_bounds();
            self.request_redraw();
        }
    }

    fn active_webview(&self) -> Option<&WebView> {
        let id = self.ui.lock().ok()?.active_tab_id()?;
        self.webviews.get(&id)
    }

    fn focus_active_webview(&self) {
        if let Some(webview) = self.active_webview() {
            let _ = webview.focus();
        }
    }

    // SPA history entries can exist only in the native WebView.
    fn web_history(&self) -> (bool, bool) {
        let Some(view) = self.active_webview() else { return (false, false) };
        #[cfg(windows)]
        {
            use wry::WebViewExtWindows;
            let (mut back, mut forward) = (windows::core::BOOL(0), windows::core::BOOL(0));
            // Read WebView2 on the UI thread without holding the browser lock.
            unsafe {
                let native = view.webview();
                let _ = native.CanGoBack(&mut back);
                let _ = native.CanGoForward(&mut forward);
            }
            (back.as_bool(), forward.as_bool())
        }
        #[cfg(not(windows))]
        {
            // Wry does not expose back/forward availability on all platforms.
            view.url().ok().filter(|s| s.starts_with("https:") || s.starts_with("http:"))
                .map_or((false, false), |_| (true, true))
        }
    }

    fn go_back_active(&mut self) {
        let target_opt = {
            let mut browser = self.lock_browser();
            if let Some(tab) = browser.active_tab_mut() {
                if tab.history_pos > 0 {
                    tab.history_pos -= 1;
                    let url = tab.history[tab.history_pos].clone();
                    tab.url = url.clone();
                    let target = browser.navigation_target_for_url(&url);
                    browser.current_url = url.clone();
                    browser.url_bar_text = url;
                    Some((browser.active_tab_id(), target))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((Some(tab_id), target)) = target_opt {
            if matches!(target, NavigationTarget::Html { .. }) {
                self.reset_media_for_tab(tab_id);
            }
            if let Some(webview) = self.webviews.get(&tab_id) {
                apply_navigation_target(webview, target);
            }
        } else if let Some(webview) = self.active_webview() {
            let _ = webview.evaluate_script("history.back()");
        }
        self.request_redraw();
    }

    fn go_forward_active(&mut self) {
        let target_opt = {
            let mut browser = self.lock_browser();
            if let Some(tab) = browser.active_tab_mut() {
                if tab.history_pos + 1 < tab.history.len() {
                    tab.history_pos += 1;
                    let url = tab.history[tab.history_pos].clone();
                    tab.url = url.clone();
                    let target = browser.navigation_target_for_url(&url);
                    browser.current_url = url.clone();
                    browser.url_bar_text = url;
                    Some((browser.active_tab_id(), target))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((Some(tab_id), target)) = target_opt {
            if matches!(target, NavigationTarget::Html { .. }) {
                self.reset_media_for_tab(tab_id);
            }
            if let Some(webview) = self.webviews.get(&tab_id) {
                apply_navigation_target(webview, target);
            }
        } else if let Some(webview) = self.active_webview() {
            let _ = webview.evaluate_script("history.forward()");
        }
        self.request_redraw();
    }

    fn stop_loading_active(&mut self) -> bool {
        let Some(id) = self.lock_browser().active_tab().filter(|tab| tab.loading).map(|t| t.id) else {
            return false;
        };
        let Some(view) = self.webviews.get(&id) else { return false };
        #[cfg(windows)]
        let stopped = {
            use wry::WebViewExtWindows;
            // On the WebView's UI thread, outside the browser mutex.
            unsafe { view.webview().Stop() }.is_ok()
        };
        #[cfg(not(windows))]
        let stopped = view.evaluate_script("window.stop()").is_ok();
        if stopped {
            {
                let mut browser = self.lock_browser();
                if let Some(tab) = browser.active_tab_mut().filter(|t| t.id == id) {
                    // Stop may cancel navigation before a Finished event arrives.
                    tab.loading = false;
                    browser.loading = false;
                }
            }
            self.request_redraw();
        }
        true
    }

    fn reload_active(&mut self) {
        let active_id = self.ui.lock().ok().and_then(|b| b.active_tab_id());
        let active_missing = active_id.is_some_and(|id| !self.webviews.contains_key(&id));
        if active_missing || self.webview_recovery.is_paused_or_exhausted() {
            self.webview_recovery.request_manual_retry();
            self.sync_webviews();
            if !active_missing {
                if let Some(webview) = self.active_webview() {
                    let _ = webview.reload();
                }
            }
            self.request_redraw();
            return;
        }
        if let Some(id) = active_id {
            self.reset_media_for_tab(id);
        }
        if let Some(webview) = self.active_webview() {
            let _ = webview.reload();
        }
        self.request_redraw();
    }

    fn zoom_active(&mut self, change: ZoomChange) {
        let (tab_id, zoom) = {
            let mut browser = self.lock_browser();
            let tab_id = browser.active_tab_id();
            let zoom = match change {
                ZoomChange::In => browser.zoom_in(),
                ZoomChange::Out => browser.zoom_out(),
                ZoomChange::Reset => browser.reset_zoom(),
            };
            (tab_id, zoom)
        };
        if let Some(tab_id) = tab_id {
            if let Some(webview) = self.webviews.get(&tab_id) {
                let state = self.webview_states.entry(tab_id).or_default();
                if webview.zoom(zoom as f64 / 100.0).is_ok() {
                    state.zoom_percent = Some(zoom);
                } else {
                    state.zoom_percent = None;
                    let _ = webview.evaluate_script(&format!(
                        "document.documentElement.style.zoom = '{}%'",
                        zoom
                    ));
                }
            }
        }
        self.request_redraw();
    }

    fn find_in_active_page(&mut self, query: &str, backwards: bool) {
        if query.trim().is_empty() {
            self.find_bar.clear_counts();
        }
        let script = find_bar::build_find_script(query, backwards);
        if let Some(webview) = self.active_webview() {
            let _ = webview.evaluate_script(&script);
        }
        self.request_redraw();
    }

    fn find_next(&mut self) {
        let q = self.find_bar.query().to_string();
        if !q.trim().is_empty() {
            self.lock_browser().set_find_query(q.clone());
            self.find_in_active_page(&q, false);
        }
    }

    fn find_prev(&mut self) {
        let q = self.find_bar.query().to_string();
        if !q.trim().is_empty() {
            self.lock_browser().set_find_query(q.clone());
            self.find_in_active_page(&q, true);
        }
    }

    fn open_devtools(&self) {
        if let Some(webview) = self.active_webview() {
            webview.open_devtools();
        }
    }

    fn clear_webview_data(&mut self) {
        #[cfg(windows)]
        {
            let ops = self.native_downloads.borrow_mut().take_all();
            for entry in ops {
                entry.cancel_and_detach();
            }
        }
        if let Ok(mut queue) = self.pending_download_cancels.lock() {
            queue.clear();
        }
        self.quick_panel_download_dirty.store(true, std::sync::atomic::Ordering::Release);
        for webview in self.webviews.values() {
            let _ = webview.clear_all_browsing_data();
        }
        self.last_autofill_keys.clear();
        self.request_redraw();
    }

    fn focus_url_bar_and_select_all(&mut self) {
        self.clear_all_chrome_focus(false);
        if let Ok(mut pending) = self.pending_webview_focus.lock() { *pending = None; }
        let url_text = {
            let mut b = self.lock_browser();
            b.focus_url_bar(true);
            b.url_bar_text.clone()
        };
        self.url_input.set_text(url_text, true);
        self.close_omnibox();
        self.focus_target = FocusTarget::UrlBar;
        if let Some(w) = &self.window {
            crate::win_focus::focus_parent_window(w);
        }
        self.request_redraw();
    }

    fn open_find_bar(&mut self) {
        self.open_find_bar_with_origin(None);
    }

    fn open_find_bar_with_origin(&mut self, origin: Option<ChromeHit>) {
        let was_open = self.find_bar.open;
        let previous = {
            let mut b = self.lock_browser();
            let prev = b.last_find_query.clone();
            b.url_bar_focused = false;
            b.url_bar_select_all = false;
            b.find_bar_active = true;
            prev
        };
        let preserved_origin = if origin.is_some() {
            origin
        } else if was_open {
            self.find_bar_return_focus
        } else {
            None
        };
        self.clear_all_chrome_focus(true);
        self.find_bar_return_focus = preserved_origin;
        self.find_bar.open_with_last(&previous);
        self.focus_target = FocusTarget::FindBar;
        self.find_bar_focused_hit = Some(FindBarHit::Input);
        self.update_webview_bounds();
        self.push_main_a11y_focus_sync();
        self.focus_parent_window_now();
        self.request_redraw();
    }

    fn close_find_bar(&mut self) {
        let origin = self.find_bar_return_focus.take();
        self.find_bar_focused_hit = None;
        self.find_bar.close();
        {
            let mut b = self.lock_browser();
            b.find_bar_active = false;
        }
        if self.focus_target == FocusTarget::FindBar {
            self.focus_target = FocusTarget::WebPage;
        }
        self.update_webview_bounds();
        if origin.is_some() {
            self.restore_toolbar_or_fallback(origin);
        } else {
            self.push_main_a11y_focus_sync();
            self.focus_active_webview();
            self.request_redraw();
        }
    }

    fn toggle_find_bar_with_origin(&mut self, origin: Option<ChromeHit>) {
        if self.find_bar.open {
            self.close_find_bar();
        } else {
            self.open_find_bar_with_origin(origin);
        }
    }

    fn drain_pending_webview_focus(&mut self) {
        let Some(id) = self.pending_webview_focus.lock().ok().and_then(|mut f| f.take()) else { return; };
        #[cfg(windows)]
        { self.extension_ui.popup = None; }
        if !self.webviews.contains_key(&id) { return; }
        let active = self.lock_browser().active_tab_id();
        if active != Some(id) {
            let Some(w) = &self.window else { return; };
            let s = w.inner_size();
            let scale = self.scale_factor as f32;
            if !self.split_view.contains(id) || self.fullscreen.is_active()
                || self.split_view.compute_split_bounds(s.width as f32 / scale, s.height as f32 / scale,
                    self.top_chrome_height(), self.current_sidebar_width()).is_none()
                || self.lock_browser().tab(id).is_none() { return; }
        }
        self.set_focused_toolbar_btn(None);
        self.focus_target = FocusTarget::WebPage;
        self.url_input.anchor = None;
        self.lock_browser().blur_url_bar();
        if active != Some(id) { self.switch_to_tab_by_id(id); }
        self.request_redraw();
    }

    fn drain_pending_https_upgrades(&mut self) {
        let upgrades: Vec<(u32, String)> = match self.pending_https_upgrades.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => return,
        };
        for (tab_id, https_url) in upgrades {
            if https_url.starts_with("https://") {
                if let Some(webview) = self.webviews.get(&tab_id) {
                    let _ = webview.load_url(&https_url);
                }
            }
        }
    }

    fn sweep_webview_tracker_cookies_with_prepared(
        &mut self,
        tab_id: u32,
        sweep: &mut crate::cookies::PreparedCookieSweep,
        force: bool,
    ) -> usize {
        if sweep.policy() == crate::cookies::CookiePolicyMode::AllowAll {
            return 0;
        }
        let Some(wv) = self.webviews.get(&tab_id) else {
            return 0;
        };
        // Browser kilidi tutulmadan WebView2 çerez yöneticisi sorgulanır (deadlock önleme).
        let result = verify_cookie_deletions(
            || wv.cookies().ok(),
            |c| sweep.should_purge(c.name(), c.domain().unwrap_or_default()),
            |c| wv.delete_cookie(c).is_ok(),
        );

        let mut browser = self.lock_browser();
        let Some(is_incognito) = browser.tab(tab_id).map(|t| t.incognito) else {
            return 0;
        };
        let foreground = browser.active_tab().is_some_and(|t| {
            if is_incognito { t.id == tab_id } else { !t.incognito }
        });
        let (surviving, purged, failed) = match result {
            Ok(result) => result,
            Err(message) => {
                log::warn!("{message}");
                if force && foreground {
                    browser.status_message = message.into();
                }
                return 0;
            }
        };
        if failed > 0 {
            log::warn!("{failed} izleyici çerezinin silinmesi doğrulanamadı.");
        }
        let saved_status = std::mem::take(&mut browser.status_message);
        if is_incognito {
            browser.private_cookies = crate::cookies::sanitize_cookies(surviving);
            browser.record_private_purge(purged);
        } else {
            browser.sync_cookies_from_webview(surviving);
            browser.record_tracker_cookies_purged(purged);
        }
        browser.status_message = if force && foreground && failed > 0 {
            format!("{purged} izleyici çerezi temizlendi. {failed} silme doğrulanamadı.")
        } else if force && foreground {
            format!("{purged} izleyici çerezi temizlendi.")
        } else {
            saved_status
        };
        purged
    }

    #[allow(dead_code)]
    fn sweep_webview_tracker_cookies(
        &mut self,
        tab_id: u32,
        site_url: Option<&str>,
        force: bool,
    ) -> usize {
        let (policy, auto_purge, allowlist) = {
            let browser = self.lock_browser();
            (
                browser.profile.data.settings.cookie_policy,
                browser.profile.data.settings.auto_purge_tracker_cookies,
                browser.profile.data.settings.cookie_allowlist.clone(),
            )
        };
        if !force && !auto_purge {
            return 0;
        }
        if policy == crate::cookies::CookiePolicyMode::AllowAll {
            return 0;
        }
        let site_host = site_url
            .and_then(|u| url::Url::parse(u).ok())
            .and_then(|p| p.host_str().map(str::to_string));
        let mut sweep =
            crate::cookies::PreparedCookieSweep::new(policy, site_host.as_deref(), &allowlist);
        self.sweep_webview_tracker_cookies_with_prepared(tab_id, &mut sweep, force)
    }

    fn drain_pending_cookie_sweeps(&mut self) {
        let queued_tab_ids: Vec<u32> = match self.pending_cookie_sweeps.lock() {
            Ok(mut queue) => queue.drain().collect(),
            Err(_) => return,
        };

        let (pending_global_force, scoped_purges, policy, auto_purge, allowlist) = {
            let mut browser = self.lock_browser();
            let global = browser.pending_cookie_purge;
            browser.pending_cookie_purge = false;
            let scoped = std::mem::take(&mut browser.pending_cookie_purge_requests);
            let has_force = global || !scoped.is_empty();
            if !has_force && queued_tab_ids.is_empty() {
                return;
            }
            let policy = browser.profile.data.settings.cookie_policy;
            let auto_purge = browser.profile.data.settings.auto_purge_tracker_cookies;
            if !has_force
                && (!auto_purge || policy == crate::cookies::CookiePolicyMode::AllowAll)
            {
                return;
            }
            let allowlist = if policy == crate::cookies::CookiePolicyMode::AllowAll {
                Vec::new()
            } else {
                browser.profile.data.settings.cookie_allowlist.clone()
            };
            (global, scoped, policy, auto_purge, allowlist)
        };
        let mut pending_normal_force = false;
        let mut pending_incognito_force = Vec::new();
        for req in scoped_purges {
            match req {
                crate::browser::CookiePurgeScope::Normal => pending_normal_force = true,
                crate::browser::CookiePurgeScope::Incognito(tab_id) => {
                    if !pending_incognito_force.contains(&tab_id) {
                        pending_incognito_force.push(tab_id);
                    }
                }
            }
        }
        let has_force =
            pending_global_force || pending_normal_force || !pending_incognito_force.is_empty();

        let mut total_purged = 0usize;
        if policy != crate::cookies::CookiePolicyMode::AllowAll {
            let auto_queue = if auto_purge {
                queued_tab_ids.as_slice()
            } else {
                &[]
            };
            let mut live_ids: Vec<u32> = self.webviews.keys().copied().collect();
            live_ids.sort_unstable();
            let targets = {
                let browser = self.lock_browser();
                let private: HashSet<u32> = browser
                    .tabs
                    .iter()
                    .filter(|tab| tab.incognito)
                    .map(|tab| tab.id)
                    .collect();
                plan_cookie_sweep_targets(
                    auto_queue,
                    &live_ids,
                    pending_global_force,
                    pending_normal_force,
                    &pending_incognito_force,
                    |id| private.contains(&id),
                )
            };

            if !targets.is_empty() {
                let mut sweep =
                    crate::cookies::PreparedCookieSweep::new(policy, None, &allowlist);
                for (tab_id, force) in targets {
                    // `wry::WebView::cookies()` normal profildeki tüm alan adlarının çerezlerini
                    // döndürdüğü için normal sekmeler tek turda yalnızca bir kez, `None` ile
                    // süpürülür; gizli sekmeler ise birbirleriyle ve normal depoyla
                    // birleştirilmeden ayrı ayrı süpürülür.
                    let purged =
                        self.sweep_webview_tracker_cookies_with_prepared(tab_id, &mut sweep, force);
                    if force {
                        total_purged += purged;
                    }
                }
            }
        }

        if has_force {
            let refresh_target = {
                let browser = self.lock_browser();
                browser.active_tab().and_then(|tab| {
                    let in_scope = pending_global_force
                        || if tab.incognito {
                            pending_incognito_force.contains(&tab.id)
                        } else {
                            pending_normal_force
                        };
                    if in_scope && matches!(tab.url.as_str(), "about:cookies" | "about:settings") {
                        Some((tab.id, browser.navigation_target_for_url(&tab.url)))
                    } else {
                        None
                    }
                })
            };
            if let Some((active_id, target)) = refresh_target {
                if let Some(webview) = self.webviews.get(&active_id) {
                    apply_navigation_target(webview, target);
                }
            }
            if total_purged > 0 {
                self.request_redraw();
            }
        }
    }

    fn drain_pending_find_results(&mut self) {
        let result = match self.pending_find_results.lock() {
            Ok(mut slot) => slot.take(),
            Err(_) => return,
        };
        if let Some((tab_id, active, total)) = result {
            let active_id = self.lock_browser().active_tab_id();
            if self.find_bar.open && active_id == Some(tab_id) {
                let capped_total = total.min(1_000_000);
                self.find_bar.set_match_counts(active, capped_total);
                if capped_total == 0
                    && matches!(
                        self.find_bar_focused_hit,
                        Some(FindBarHit::Prev | FindBarHit::Next)
                    )
                {
                    self.find_bar_focused_hit = Some(FindBarHit::Input);
                    self.push_main_a11y_focus_sync();
                }
                self.request_redraw();
            }
        }
    }

    fn drain_pending_start_searches(&mut self) {
        let queries: Vec<(u32, String)> = match self.pending_start_searches.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => return,
        };
        for (tab_id, query) in queries {
            if self.lock_browser().active_tab_id() == Some(tab_id) {
                self.navigate_active(&query);
            }
        }
    }

    fn drain_pending_pick_download_dir(&mut self) {
        let should_pick = match self.pending_pick_download_dir.lock() {
            Ok(mut flag) => {
                let prev = *flag;
                *flag = false;
                prev
            }
            Err(_) => false,
        };
        if !should_pick {
            return;
        }
        let current_dir = self.lock_browser().effective_download_dir();
        let Some(picked) = crate::win_focus::pick_folder_dialog(Some(&current_dir)) else {
            self.focus_main_window_and_webview();
            return;
        };
        let refresh_target = {
            let mut browser = self.lock_browser();
            if let Err(err) = browser.set_download_dir(Some(picked)) {
                browser.status_message = err;
            }
            let is_settings = browser
                .active_tab()
                .map(|t| t.url == "about:settings")
                .unwrap_or(false);
            if is_settings {
                Some((
                    browser.active_tab_id(),
                    browser.navigation_target_for_url("about:settings"),
                ))
            } else {
                None
            }
        };
        if let Some((Some(tab_id), target)) = refresh_target {
            if let Some(wv) = self.webviews.get(&tab_id) {
                apply_navigation_target(wv, target);
            }
        }
        self.focus_main_window_and_webview();
        self.request_redraw();
    }

    fn drain_pending_shortcuts(&mut self) {
        let actions: Vec<String> = match self.pending_shortcuts.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => return,
        };
        for action in actions {
            match action.as_str() {
                "new-tab" => {
                    let url = self.lock_browser().new_tab_target_url();
                    self.create_tab(&url);
                }
                "incognito-tab" => self.create_incognito_tab(),
                "close-tab" => {
                    let active_id = self.lock_browser().active_tab_id();
                    if let Some(id) = active_id {
                        self.close_tab(id);
                    }
                }
                "focus-url" => self.focus_url_bar_and_select_all(),
                "find" => self.open_find_bar(),
                "reload" => self.reload_active(),
                "bookmark" => {
                    self.lock_browser().toggle_bookmark_active();
                    self.request_redraw();
                }
                "next-tab" => self.handle_ctrl_tab_shortcut(true),
                "prev-tab" => self.handle_ctrl_tab_shortcut(false),
                "ctrl-tab-commit" => self.commit_tab_cycle(),
                "prev-active-tab" => self.switch_to_previous_active_tab(None),
                "reopen-tab" => self.reopen_last_closed_tab(),
                "toggle-bookmarks-bar" => self.toggle_bookmarks_bar(),
                "history" => self.open_or_focus_internal_tab("about:history"),
                "devtools" => self.open_devtools(),
                "tab-1" => self.switch_to_tab_index(0),
                "tab-2" => self.switch_to_tab_index(1),
                "tab-3" => self.switch_to_tab_index(2),
                "tab-4" => self.switch_to_tab_index(3),
                "tab-5" => self.switch_to_tab_index(4),
                "tab-6" => self.switch_to_tab_index(5),
                "tab-7" => self.switch_to_tab_index(6),
                "tab-8" => self.switch_to_tab_index(7),
                "tab-9" => self.switch_to_last_tab(),
                "back" => self.go_back_active(),
                "forward" => self.go_forward_active(),
                "lock-vault" => self.lock_vault_now(),
                "fullscreen" => self.toggle_fullscreen(),
                "menu" => self.toggle_menu(),
                "exit-fullscreen" => {
                    if self.fullscreen.is_active() {
                        self.exit_fullscreen();
                    } else {
                        self.stop_loading_active();
                    }
                }
                "home" => {
                    let url = self.lock_browser().profile.data.settings.home_url.clone();
                    self.navigate_active(&url);
                }
                "move-tab-left" => {
                    if self.lock_browser().move_active_tab_by(-1) {
                        self.tab_scroll_follow_active = true;
                        self.sidebar_scroll_follow_active = true;
                        self.request_redraw();
                    }
                }
                "move-tab-right" => {
                    if self.lock_browser().move_active_tab_by(1) {
                        self.tab_scroll_follow_active = true;
                        self.sidebar_scroll_follow_active = true;
                        self.request_redraw();
                    }
                }
                "command-palette" => self.toggle_command_palette(),
                "tab-search" => self.toggle_palette_with_query("@sekme "),
                "toolbar-focus" => self.toggle_toolbar_focus(),
                "downloads" => self.open_or_focus_internal_tab("about:downloads"),
                "settings" => self.open_or_focus_internal_tab("about:settings"),
                "toggle-vertical-tabs" => self.toggle_vertical_tabs(),
                "toggle-split-view" => self.toggle_split_view(),
                "toggle-media" => {
                    if self.media_registry.has_toolbar_media()
                        || (self.quick_panel_open
                            && self.quick_panel_kind == Some(QuickPanelKind::Media))
                    {
                        self.toggle_quick_panel(QuickPanelKind::Media);
                    }
                }
                _ => {}
            }
        }
    }

    fn lock_vault_now(&mut self) {
        {
            let mut browser = self.lock_browser();
            let was_unlocked = browser.vault_locker.is_unlocked();
            let is_uninitialized = !browser.vault_locker.is_initialized();
            if was_unlocked {
                browser.vault_locker.lock();
                browser.vault_generated_password.clear();
                browser.vault_search_query.clear();
                browser.vault_ui_feedback = Some((true, "OxiVault kilitlendi.".to_string()));
                browser.status_message = "OxiVault kilitlendi.".to_string();
            } else if is_uninitialized {
                browser.status_message = "OxiVault henüz kurulmadı.".to_string();
            } else {
                browser.status_message = "OxiVault zaten kilitli.".to_string();
            }
        }
        self.last_autofill_keys.clear();
        self.refresh_active_if_vault_page();
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    fn refresh_active_if_vault_page(&mut self) {
        let maybe_refresh = {
            let browser = self.lock_browser();
            let active_is_vault = browser
                .active_tab()
                .map(|t| t.url == "about:vault")
                .unwrap_or(false);
            if active_is_vault {
                let id = browser.active_tab_id();
                let target = browser.navigation_target_for_url("about:vault");
                Some((id, target))
            } else {
                None
            }
        };
        if let Some((Some(tab_id), target)) = maybe_refresh {
            if let Some(webview) = self.webviews.get(&tab_id) {
                apply_navigation_target(webview, target);
            }
        }
    }

    fn drain_pending_vault_actions(&mut self) {
        let actions: Vec<(u32, String, serde_json::Value)> = match self.pending_vault_actions.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => return,
        };
        if actions.is_empty() {
            return;
        }
        let mut should_clear_autofill = false;
        let mut affected_tabs: Vec<u32> = Vec::new();
        {
            let mut browser = self.lock_browser();
            for (tab_id, source_url, raw_payload) in actions {
                let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                if !is_authorized_vault_ipc(&source_url, tab_url) {
                    log::warn!(
                        "Yetkisiz vault-action IPC reddedildi (tab={tab_id}, source={source_url}, tab_url={tab_url:?})"
                    );
                    continue;
                }
                if let Ok(payload) =
                    serde_json::from_value::<crate::vault_locker::VaultActionPayload>(raw_payload)
                {
                    if payload.action == "lock" {
                        should_clear_autofill = true;
                    }
                    let _ = browser.handle_vault_action(&payload);
                    if !affected_tabs.contains(&tab_id) {
                        affected_tabs.push(tab_id);
                    }
                }
            }
        }
        if should_clear_autofill {
            self.last_autofill_keys.clear();
        }
        for tab_id in affected_tabs {
            let maybe_target = {
                let browser = self.lock_browser();
                let is_vault = browser
                    .tab(tab_id)
                    .map(|t| t.url == "about:vault")
                    .unwrap_or(false);
                if is_vault {
                    Some(browser.navigation_target_for_url("about:vault"))
                } else {
                    None
                }
            };
            if let Some(target) = maybe_target {
                if let Some(webview) = self.webviews.get(&tab_id) {
                    apply_navigation_target(webview, target);
                }
            }
        }
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    fn drain_pending_bookmark_actions(&mut self) {
        let actions: Vec<(u32, String, serde_json::Value)> =
            match self.pending_bookmark_actions.lock() {
                Ok(mut queue) => queue.drain(..).collect(),
                Err(_) => return,
            };
        if actions.is_empty() {
            return;
        }
        let mut affected_tabs: Vec<u32> = Vec::new();
        let mut touched_dialog = false;
        for (tab_id, source_url, raw_payload) in actions {
            let authorized = {
                let browser = self.lock_browser();
                let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                let is_active = browser.active_tab_id() == Some(tab_id);
                is_active && is_authorized_bookmarks_ipc(&source_url, tab_url)
            };
            if !authorized {
                log::warn!(
                    "Yetkisiz veya arka plan sekmesinden gelen bookmark-action IPC reddedildi (tab={tab_id}, source={source_url})"
                );
                continue;
            }
            let Ok(payload) =
                serde_json::from_value::<crate::browser::BookmarkActionPayload>(raw_payload)
            else {
                continue;
            };
            match payload.action.as_str() {
                "export-html" => {
                    let export_prep = {
                        let mut browser = self.lock_browser();
                        let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                        let is_active = browser.active_tab_id() == Some(tab_id);
                        let cur_rev = browser.bookmarks_revision();
                        if let Err(err) = validate_bookmark_ipc_precondition(
                            &payload.action,
                            is_active,
                            is_authorized_bookmarks_ipc(&source_url, tab_url),
                            payload.rev,
                            cur_rev,
                            None,
                            tab_id,
                        ) {
                            let msg = err.to_string();
                            browser.bookmark_ui_feedback = Some((false, msg.clone()));
                            browser.status_message = msg;
                            None
                        } else {
                            Some((cur_rev, browser.export_bookmarks_netscape_html()))
                        }
                    };
                    if let Some((start_rev, (html, skipped_non_http))) = export_prep {
                        touched_dialog = true;
                        let owner = self.window.clone();
                        if let Some(selected_path) = crate::win_focus::save_file_dialog(
                            owner.as_deref(),
                            "Yer imlerini HTML olarak dışa aktar",
                            "oxibrowser-yer-imleri.html",
                            "html",
                        ) {
                            let still_valid = {
                                let browser = self.lock_browser();
                                let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                                let is_active = browser.active_tab_id() == Some(tab_id);
                                validate_bookmark_ipc_precondition(
                                    "export-html",
                                    is_active,
                                    is_authorized_bookmarks_ipc(&source_url, tab_url),
                                    Some(start_rev),
                                    browser.bookmarks_revision(),
                                    None,
                                    tab_id,
                                )
                            };
                            let feedback = match still_valid {
                                Err(err) => (false, err.to_string()),
                                Ok(()) => match crate::win_focus::validate_bookmark_export_path(
                                    &selected_path,
                                ) {
                                    Ok(valid_path) => match crate::crypto::write_file_atomic(
                                        &valid_path,
                                        html.as_bytes(),
                                        false,
                                    ) {
                                        Ok(()) => {
                                            if skipped_non_http > 0 {
                                                (
                                                    true,
                                                    format!(
                                                        "Yer imleri dışa aktarıldı ({skipped_non_http} HTTP(S) dışı kayıt atlandı): {}",
                                                        valid_path.display()
                                                    ),
                                                )
                                            } else {
                                                (
                                                    true,
                                                    format!(
                                                        "Yer imleri dışa aktarıldı: {}",
                                                        valid_path.display()
                                                    ),
                                                )
                                            }
                                        }
                                        Err(err) => (
                                            false,
                                            format!("Yer imleri dışa aktarılamadı: {err}"),
                                        ),
                                    },
                                    Err(err) => (false, err),
                                },
                            };
                            let mut browser = self.lock_browser();
                            browser.status_message = feedback.1.clone();
                            browser.bookmark_ui_feedback = Some(feedback);
                        }
                    }
                }
                "import-html-pick" => {
                    let start_rev = {
                        let mut browser = self.lock_browser();
                        let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                        let is_active = browser.active_tab_id() == Some(tab_id);
                        let cur_rev = browser.bookmarks_revision();
                        if let Err(err) = validate_bookmark_ipc_precondition(
                            &payload.action,
                            is_active,
                            is_authorized_bookmarks_ipc(&source_url, tab_url),
                            payload.rev,
                            cur_rev,
                            None,
                            tab_id,
                        ) {
                            let msg = err.to_string();
                            browser.bookmark_ui_feedback = Some((false, msg.clone()));
                            browser.status_message = msg;
                            None
                        } else {
                            Some(cur_rev)
                        }
                    };
                    if let Some(start_rev) = start_rev {
                        touched_dialog = true;
                        let owner = self.window.clone();
                        if let Some(selected_path) = crate::win_focus::open_file_dialog(
                            owner.as_deref(),
                            "İçe aktarılacak HTML yer imi dosyasını seçin",
                        ) {
                            let file_res = read_bookmark_import_file_bounded(&selected_path);
                            let mut browser = self.lock_browser();
                            let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                            let is_active = browser.active_tab_id() == Some(tab_id);
                            if let Err(err) = validate_bookmark_ipc_precondition(
                                "import-html-pick",
                                is_active,
                                is_authorized_bookmarks_ipc(&source_url, tab_url),
                                Some(start_rev),
                                browser.bookmarks_revision(),
                                None,
                                tab_id,
                            ) {
                                let msg = err.to_string();
                                browser.status_message = msg.clone();
                                browser.bookmark_ui_feedback = Some((false, msg));
                            } else {
                                match file_res {
                                    Ok(content) => {
                                        let _ = browser
                                            .preview_bookmarks_html_import(tab_id, &content);
                                    }
                                    Err(err) => {
                                        browser.status_message = err.clone();
                                        browser.bookmark_ui_feedback = Some((false, err));
                                    }
                                }
                            }
                        }
                    }
                }
                "import-html-confirm" => {
                    let mut browser = self.lock_browser();
                    let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                    let is_active = browser.active_tab_id() == Some(tab_id);
                    let preview_tab = browser.bookmark_import_preview.as_ref().map(|p| p.tab_id);
                    if let Err(err) = validate_bookmark_ipc_precondition(
                        &payload.action,
                        is_active,
                        is_authorized_bookmarks_ipc(&source_url, tab_url),
                        payload.rev,
                        browser.bookmarks_revision(),
                        preview_tab,
                        tab_id,
                    ) {
                        let msg = err.to_string();
                        browser.status_message = msg.clone();
                        browser.bookmark_ui_feedback = Some((false, msg));
                    } else {
                        let _ = browser.confirm_bookmarks_html_import(tab_id, payload.rev);
                    }
                }
                "import-html-cancel" => {
                    let mut browser = self.lock_browser();
                    let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                    let is_active = browser.active_tab_id() == Some(tab_id);
                    let preview_tab = browser.bookmark_import_preview.as_ref().map(|p| p.tab_id);
                    if let Err(err) = validate_bookmark_ipc_precondition(
                        &payload.action,
                        is_active,
                        is_authorized_bookmarks_ipc(&source_url, tab_url),
                        payload.rev,
                        browser.bookmarks_revision(),
                        preview_tab,
                        tab_id,
                    ) {
                        let msg = err.to_string();
                        browser.status_message = msg.clone();
                        browser.bookmark_ui_feedback = Some((false, msg));
                    } else {
                        let _ = browser.cancel_bookmarks_html_import();
                    }
                }
                _ => {
                    let mut browser = self.lock_browser();
                    let _ = browser.handle_bookmark_action(&payload);
                }
            }
            if !affected_tabs.contains(&tab_id) {
                affected_tabs.push(tab_id);
            }
        }
        for tab_id in affected_tabs {
            let maybe_target = {
                let browser = self.lock_browser();
                let is_bookmarks = browser
                    .tab(tab_id)
                    .is_some_and(|t| navbar::internal_page_matches(&t.url, "about:bookmarks"));
                if is_bookmarks {
                    Some(browser.navigation_target_for_url("about:bookmarks"))
                } else {
                    None
                }
            };
            if let Some(target) = maybe_target {
                if let Some(webview) = self.webviews.get(&tab_id) {
                    apply_navigation_target(webview, target);
                }
            }
        }
        if touched_dialog {
            self.focus_main_window_and_webview();
        }
        self.request_redraw();
    }

    fn drain_pending_copy_texts(&mut self) {
        let items: Vec<(u32, String, String)> = match self.pending_copy_texts.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => return,
        };
        if items.is_empty() {
            return;
        }
        for (tab_id, source_url, text) in items {
            if text.len() > MAX_VAULT_COPY_BYTES {
                continue;
            }
            let authorized = {
                let browser = self.lock_browser();
                let tab_url = browser.tab(tab_id).map(|t| t.url.as_str());
                is_authorized_vault_ipc(&source_url, tab_url)
            };
            if authorized {
                crate::win_focus::clipboard_set_text(&text);
            } else {
                log::warn!("Yetkisiz copy-text IPC reddedildi (tab={tab_id}, source={source_url})");
            }
        }
    }

    fn drain_pending_new_tabs(&mut self) {
        let opened = self.lock_browser().open_pending_new_tabs();
        if opened > 0 {
            self.sync_webviews();
            self.tab_scroll_follow_active = true;
            self.sidebar_scroll_follow_active = true;
            self.reconcile_palette_after_tab_change();
            self.refresh_autofill_banner_force();
            self.request_redraw();
        }
    }

    fn drain_pending_download_cancels(&mut self) {
        let requests: Vec<PendingDownloadCancel> = match self.pending_download_cancels.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => Vec::new(),
        };
        for req in requests {
            self.handle_cancel_download(Some(req.op_id), Some(&req.action_key), None);
        }
    }

    fn handle_cancel_download(
        &mut self,
        op_id: Option<u64>,
        action_key: Option<&str>,
        quick_identity: Option<(usize, quick_panels::DownloadIdentity)>,
    ) {
        let Some(op_id) = op_id else {
            return;
        };
        let valid = {
            let browser = self.lock_browser();
            let id_tuple = quick_identity.as_ref().map(|(idx, id)| {
                (*idx, id.url.as_str(), id.path.as_deref(), id.started_at)
            });
            browser.verify_cancel_download_request(op_id, action_key, id_tuple)
        };
        if !valid {
            self.download_ui_throttle
                .borrow_mut()
                .record_immediate(op_id, Instant::now());
            if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Downloads) {
                self.refresh_quick_panel_snapshot(
                    QuickPanelKind::Downloads,
                    Some("Liste güncellendi, lütfen tekrar deneyin".to_string()),
                );
            }
            return;
        }
        #[cfg(windows)]
        {
            match cancel_native_download_op(&self.native_downloads, op_id) {
                Ok(true) => {
                    // WebView2 emits StateChanged(INTERRUPTED, USER_CANCELED) to finalize cleanly.
                }
                Ok(false) => {}
                Err(()) => {
                    let changed = self
                        .lock_browser()
                        .mark_native_download_uncancelable(op_id);
                    if changed {
                        self.download_ui_throttle
                            .borrow_mut()
                            .record_immediate(op_id, Instant::now());
                    }
                    if self.quick_panel_open
                        && self.quick_panel_kind == Some(QuickPanelKind::Downloads)
                    {
                        self.refresh_quick_panel_snapshot(
                            QuickPanelKind::Downloads,
                            Some("Bu indirme artık iptal edilemiyor".to_string()),
                        );
                    }
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = self
                .lock_browser()
                .mark_native_download_uncancelable(op_id);
            self.download_ui_throttle
                .borrow_mut()
                .record_immediate(op_id, Instant::now());
            if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Downloads) {
                self.refresh_quick_panel_snapshot(
                    QuickPanelKind::Downloads,
                    Some("Bu platformda canlı iptal desteklenmiyor".to_string()),
                );
            }
        }
    }

    fn drain_downloads_live_updates(&mut self) {
        let now = Instant::now();
        let Some((op_ids, _structural)) = self.download_ui_throttle.borrow_mut().take_ready(now)
        else {
            return;
        };
        if op_ids.is_empty() {
            return;
        }
        let (updates, downloads_tabs, badge_changed) = {
            let browser = self.lock_browser();
            let updates = browser.download_live_dom_updates(&op_ids);
            let badge_changed = updates.iter().any(|u| u.state_filter != "active");
            let ids: Vec<_> = browser.tabs.iter()
                .filter(|t| (badge_changed || self.split_view.contains(t.id) || Some(t.id) == browser.active_tab_id())
                    && navbar::internal_page_matches(&t.url, "about:downloads"))
                .map(|t| t.id).collect();
            (updates, ids, badge_changed)
        };
        if updates.is_empty() {
            return;
        }
        if badge_changed {
            self.request_redraw();
        }
        for view in downloads_tabs.iter().filter_map(|id| self.webviews.get(id)) {
            if let Some(payload) = serialize_json_for_script(&updates) {
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('oxi-downloads-live', {{ detail: {payload} }}))"
                );
                let _ = view.evaluate_script(&script);
            }
        }
        if self.quick_panel_open && self.quick_panel_kind == Some(QuickPanelKind::Downloads) {
            if badge_changed {
                let notice = self.quick_panel_downloads.notice.take();
                self.refresh_quick_panel_snapshot(QuickPanelKind::Downloads, notice);
            } else {
                // Progress never needs to revalidate completed paths on disk.
                let browser = self.ui.lock().unwrap_or_else(|e| e.into_inner());
                for row in &mut self.quick_panel_downloads.rows {
                    let Some(id) = row.cancel_op_id else { continue };
                    if !op_ids.contains(&id) { continue; }
                    let Some(item) = browser.profile.data.downloads.get(row.source_idx) else { continue };
                    let Some(live) = browser.live_download_snapshot_for_index(row.source_idx, item) else { continue };
                    if live.op_id != id { continue; }
                    row.live_speed_bps = live.speed_bps;
                    row.live_eta_secs = live.eta_secs;
                    row.can_cancel = live.can_cancel;
                    if let Some(received) = live.received_bytes {
                        row.progress = Some(quick_panels::DownloadProgress::Known {
                            received, total: live.total_bytes,
                        });
                    }
                }
                drop(browser);
                if let Some(window) = &self.quick_panel_window {
                    window.request_redraw();
                }
            }
        }
    }

    fn drain_pending_internal_navs(&mut self) {
        let pending = {
            let mut browser = self.lock_browser();
            browser.take_pending_internal_navs()
        };
        for (tab_id, url) in pending {
            self.navigate_tab(tab_id, &url);
        }
    }

    fn poll_ubol_background_tasks(&mut self) {
        let maybe_install = {
            let mut browser = self.lock_browser();
            if browser.pending_ubol_install && !self.ubol_install_running {
                browser.pending_ubol_install = false;
                browser.ubol_status = crate::adblock::UbolStatus::Installing;
                Some(browser.profile_dir())
            } else {
                None
            }
        };
        if let Some(profile_dir) = maybe_install {
            self.ubol_install_running = true;
            let slot = self.pending_ubol_result.clone();
            if let Err(err) = std::thread::Builder::new()
                .name("oxibrowser-ubol-setup".to_string())
                .spawn(move || {
                    let res = crate::adblock::install_or_update_ubol(&profile_dir);
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(res);
                    }
                }) {
                if let Ok(mut guard) = self.pending_ubol_result.lock() {
                    *guard = Some(Err(format!("uBOL başlatılamadı: {err}")));
                }
            }
        }

        let finished = match self.pending_ubol_result.lock() {
            Ok(mut guard) => guard.take(),
            Err(_) => None,
        };
        if let Some(result) = finished {
            self.ubol_install_running = false;
            let (new_active_dir, refresh_target) = {
                let mut browser = self.lock_browser();
                let profile_dir = browser.profile_dir();
                let enabled = browser.profile.data.settings.adblock_ubol_enabled;
                let updated_dir = match result {
                    Ok(meta) => {
                        browser.status_message = format!(
                            "uBlock Origin Lite v{} kuruldu (yeni sekmelerde etkin).",
                            meta.version
                        );
                        browser.ubol_status = crate::adblock::UbolStatus::Installed(meta);
                        Some(crate::extensions::sync_all_active_extensions(
                            &profile_dir,
                            enabled,
                            &browser.profile.data.extensions,
                        ))
                    }
                    Err(err) => {
                        browser.status_message =
                            format!("uBlock Origin Lite kurulamadı: {err}");
                        browser.ubol_status = crate::adblock::UbolStatus::Error(err);
                        None
                    }
                };
                let active_url = browser.active_tab().map(|t| t.url.clone());
                let tgt = match active_url.as_deref() {
                    Some(u @ ("about:settings" | "about:welcome")) => Some((
                        browser.active_tab_id(),
                        browser.navigation_target_for_url(u),
                    )),
                    _ => None,
                };
                (updated_dir, tgt)
            };
            if let Some(dir) = new_active_dir {
                self.active_extensions_dir = dir;
                #[cfg(windows)]
                self.sync_runtime_extensions();
            }
            if let Some((Some(tab_id), target)) = refresh_target {
                if let Some(wv) = self.webviews.get(&tab_id) {
                    apply_navigation_target(wv, target);
                }
            }
            self.request_redraw();
        }

        let (cws_profile_dir, queued_cws) = {
            let mut browser = self.lock_browser();
            (browser.profile_dir(), browser.take_pending_cws_installs())
        };
        for ext_id in queued_cws {
            if !self.cws_installs_in_flight.insert(ext_id.clone()) {
                continue;
            }
            #[cfg(windows)]
            self.update_store_pages(None);
            self.request_redraw();
            let p_dir = cws_profile_dir.clone();
            let slot = self.pending_cws_install_results.clone();
            let ext_id_for_thread = ext_id.clone();
            if let Err(err) = std::thread::Builder::new()
                .name("oxibrowser-cws-install".to_string())
                .spawn(move || {
                    let res =
                        crate::extensions::install_cws_extension(&p_dir, &ext_id_for_thread);
                    if let Ok(mut guard) = slot.lock() {
                        guard.push((ext_id_for_thread, res));
                    }
                })
            {
                self.pending_cws_install_results.lock().unwrap().push((ext_id, Err(err.to_string())));
            }
        }

        let cws_results: Vec<(String, Result<crate::extensions::InstalledExtension, String>)> =
            match self.pending_cws_install_results.lock() {
                Ok(mut guard) => std::mem::take(&mut *guard),
                Err(_) => Vec::new(),
            };
        for (ext_id, res) in cws_results {
            self.cws_installs_in_flight.remove(&ext_id);
            #[cfg(windows)]
            if let Err(err) = &res {
                self.update_store_pages(Some((&ext_id, err)));
            }
            if let Ok(ext) = &res {
                self.ext_icon_cache.remove(&ext.dir);
            }
            let new_active_dir = {
                let mut browser = self.lock_browser();
                let profile_dir = browser.profile_dir();
                let ubol_enabled = browser.profile.data.settings.adblock_ubol_enabled;
                match res {
                    Ok(ext) => {
                        browser.record_extension_installed(ext.name, ext.dir, &ext.version);
                        Some(crate::extensions::sync_all_active_extensions(
                            &profile_dir,
                            ubol_enabled,
                            &browser.profile.data.extensions,
                        ))
                    }
                    Err(err) => {
                        browser.status_message = format!("Uzantı kurulamadı ({ext_id}): {err}");
                        None
                    }
                }
            };
            if let Some(dir) = new_active_dir {
                self.active_extensions_dir = dir;
                #[cfg(windows)]
                self.sync_runtime_extensions();
            }
            let targets = {
                let browser = self.lock_browser();
                browser.tabs.iter().filter(|tab| tab.url == "about:extensions")
                    .map(|tab| (tab.id, browser.navigation_target_for_url(&tab.url)))
                    .collect::<Vec<_>>()
            };
            for (tab_id, target) in targets {
                if let Some(view) = self.webviews.get(&tab_id) {
                    apply_navigation_target(view, target);
                }
            }
            self.request_redraw();
        }
    }

    fn apply_password_autofill(&mut self) {
        let Some(tab_id) = self
            .ui
            .lock()
            .ok()
            .and_then(|browser| browser.active_tab_id())
        else {
            return;
        };
        let (url, credentials) = {
            let browser = self.lock_browser();
            let Some(tab) = browser.tab(tab_id).cloned() else {
                return;
            };
            // Güvenlik: Gizli sekmede ve HTTPS olmayan sitelerde otomatik doldurma yapma.
            if tab.incognito || !tab.url.starts_with("https://") {
                return;
            }
            // Performans: Kullanıcı onayı yoksa AES-256-GCM decrypt çağırma.
            // Kayıt ipucu zaten `refresh_autofill_banner` ile görsel banner'da gösteriliyor.
            if !browser.autofill.can_autofill(tab_id, &tab.url, tab.incognito) {
                return;
            }
            let credentials = browser.credentials_for_url(&tab.url);
            (tab.url, credentials)
        };
        if url.is_empty() {
            return;
        }
        let Some(credential) = credentials.last() else {
            return;
        };
        let key = format!(
            "{}:{}:{}:{}",
            tab_id, url, credential.username, credential.updated_at
        );
        if self.last_autofill_keys.get(&tab_id) == Some(&key) {
            return;
        }
        if let Some(webview) = self.webviews.get(&tab_id) {
            let script = password_autofill_script(&credential.username, &credential.password);
            if webview.evaluate_script(&script).is_ok() {
                self.last_autofill_keys.insert(tab_id, key);
            }
        }
    }

    fn request_redraw(&mut self) {
        self.needs_redraw = true;
        if let Some(window) = &self.window {
            let size = window.inner_size();
            if crate::hw_accel::is_window_drawable(window.is_minimized(), size.width, size.height) {
                window.request_redraw();
            }
        }
    }

    fn smooth_scroll_by(&mut self, delta: f32) {
        let target = {
            let mut browser = self.lock_browser();
            browser.clamp_scroll_offset();
            let max_scroll = browser.max_scroll_offset();
            let base = if self.scroll_animating {
                self.scroll_target
            } else {
                browser.scroll_offset
            };
            (base + delta).clamp(0.0, max_scroll)
        };
        self.smooth_scroll_to(target);
    }

    fn smooth_scroll_to(&mut self, target: f32) {
        {
            let ui = self.ui.clone();
            let mut browser = ui.lock().unwrap_or_else(|p| p.into_inner());
            browser.clamp_scroll_offset();
            let max_scroll = browser.max_scroll_offset();
            self.scroll_target = target.clamp(0.0, max_scroll);

            if (self.scroll_target - browser.scroll_offset).abs() <= 0.5 {
                browser.scroll_offset = self.scroll_target;
                self.scroll_animating = false;
                self.last_scroll_frame = None;
            } else {
                self.scroll_animating = true;
                self.last_scroll_frame = Some(Instant::now());
            }
        }
        self.request_redraw();
    }

    fn advance_scroll_animation(&mut self, browser: &mut Browser) {
        browser.clamp_scroll_offset();
        let max_scroll = browser.max_scroll_offset();
        self.scroll_target = self.scroll_target.clamp(0.0, max_scroll);

        if !self.scroll_animating {
            self.scroll_target = browser.scroll_offset;
            return;
        }

        let now = Instant::now();
        let dt = self
            .last_scroll_frame
            .map(|last| now.duration_since(last).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .clamp(0.001, 0.050);
        self.last_scroll_frame = Some(now);

        let diff = self.scroll_target - browser.scroll_offset;
        if diff.abs() <= 0.5 {
            browser.scroll_offset = self.scroll_target;
            self.scroll_animating = false;
            self.last_scroll_frame = None;
            return;
        }

        let ease = 1.0 - (-dt / SCROLL_EASE_SECONDS).exp();
        browser.scroll_offset = (browser.scroll_offset + diff * ease).clamp(0.0, max_scroll);
    }

    fn handle_resized_event(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        if self.menu_open {
            self.close_menu_popup(false);
        }
        if self.omnibox_popup_open {
            self.close_omnibox_popup();
        }
        if self.palette_open {
            self.close_palette_popup(false);
        }
        if self.quick_panel_open {
            self.close_quick_panel_popup(false);
        }
        if let Some(ref window) = self.window {
            self.is_maximized = window.is_maximized();
            let os_fs = window.fullscreen().is_some();
            let (exited_fs, html_tab) = self.fullscreen.sync_os_fullscreen(os_fs);
            if let Some(tab_id) = html_tab {
                self.exit_fullscreen_in_page(tab_id);
            }
            if exited_fs {
                self.needs_full_blit = true;
                self.restore_focus_after_fullscreen();
            }
        }
        if size.width > 0 && size.height > 0 {
            self.window_width = size.width as f32 / self.scale_factor as f32;
            self.pixmap = Pixmap::new(size.width, size.height);
            if let Some(ref mut p) = self.pixmap {
                p.fill(tiny_skia::Color::WHITE);
            }
            if let Some(ref mut surface) = self.surface {
                let _ = surface.resize(
                    NonZeroU32::new(size.width).unwrap(),
                    NonZeroU32::new(size.height).unwrap(),
                );
            }
            self.needs_full_blit = true;
            self.sync_nchittest_geometry();
            self.update_webview_bounds();
            self.request_redraw();
        }
    }

    fn handle_mouse_wheel(&mut self, delta: MouseScrollDelta) {
        let logical_mx = self.cursor_pos.x as f32 / self.scale_factor as f32;
        let logical_my = self.cursor_pos.y as f32 / self.scale_factor as f32;
        let scroll_delta: f32 = match delta {
            MouseScrollDelta::LineDelta(_, y) => y * 40.0,
            MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / self.scale_factor as f32,
        };
        let sidebar_w = self.current_sidebar_width();
        let top_chrome = self.top_chrome_height();
        if sidebar_w > 40.0 && logical_mx < sidebar_w && logical_my >= top_chrome {
            self.sidebar_scroll_y = (self.sidebar_scroll_y - scroll_delta).max(0.0);
            self.sidebar_scroll_follow_active = false;
            self.request_redraw();
            return;
        }
        if logical_my < top_chrome {
            if logical_my < TAB_STRIP_HEIGHT {
                let (tab_count, active_idx, vertical_tabs) = {
                    let browser = self.lock_browser();
                    (
                        browser.tabs.len(),
                        browser.active_tab,
                        browser.profile.data.settings.vertical_tabs,
                    )
                };
                if !vertical_tabs {
                    let logical_width = self
                        .window
                        .as_ref()
                        .map(|w| w.inner_size().width as f32 / self.scale_factor as f32)
                        .unwrap_or(self.window_width);
                    let tab_layout = horizontal_tab_layout(
                        tab_count,
                        active_idx,
                        logical_width,
                        self.tab_scroll_first,
                        false,
                    );
                    if tab_layout.overflow {
                        let raw_axis = match delta {
                            MouseScrollDelta::LineDelta(x, y) => {
                                if x.abs() > y.abs() { -x } else { y }
                            }
                            MouseScrollDelta::PixelDelta(pos) => {
                                if pos.x.abs() > pos.y.abs() { -pos.x as f32 } else { pos.y as f32 }
                            }
                        };
                        let step = if raw_axis > 0.0 {
                            -1
                        } else if raw_axis < 0.0 {
                            1
                        } else {
                            0
                        };
                        if step != 0 {
                            let next = tab_layout.scrolled_first(step);
                            if next != self.tab_scroll_first {
                                self.tab_scroll_first = next;
                                self.tab_scroll_follow_active = false;
                                self.request_redraw();
                            }
                        }
                    }
                }
            }
            return;
        }
        self.smooth_scroll_by(-scroll_delta);
    }

    fn render(&mut self) {
        let (width, height) = match &self.pixmap {
            Some(p) => (p.width(), p.height()),
            None => return,
        };

        // Browser'dan render et (tek lock; HiDPI ölçekli)
        let scale = self.scale_factor as f32;
        let layout = self.layer_layout();
        let top_chrome = layout.top_chrome_height;
        let split_active_flag = self.split_view.active;
        let fullscreen_active = self.fullscreen.is_active();
        let logical_width = width as f32 / scale;
        let logical_height = height as f32 / scale;

        let now = Instant::now();
        let dt = self
            .anim_last_frame
            .map(|last| now.duration_since(last).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .clamp(0.001, 0.050);
        self.anim_last_frame = Some(now);

        let prev_sidebar_w = self.sidebar_anim.value();
        let _sidebar_still_animating = self.sidebar_anim.advance(dt);
        let sidebar_w = self.current_sidebar_width();

        // Tam ekranda etkin WebView tüm pencereyi kaplar; gereksiz sekme/chrome/a11y
        // yerleşimi ve sayfa çizimini atlayarak CPU kullanımını düşür.
        if fullscreen_active && self.active_webview().is_some() {
            let next_title = {
                let ui = self.ui.clone();
                let browser = ui.lock().unwrap_or_else(|p| p.into_inner());
                let active_tab = browser.active_tab();
                let title = active_tab
                    .map(|t| t.title.as_str())
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or("Yeni Sekme");
                let incognito = active_tab.is_some_and(|t| t.incognito);
                let zoom = active_tab
                    .map(|t| t.zoom_percent)
                    .unwrap_or(DEFAULT_ZOOM_PERCENT);
                let mode_tag = if incognito { " [Gizli]" } else { "" };
                let zoom_tag = if zoom != DEFAULT_ZOOM_PERCENT {
                    format!(" ({zoom}%)")
                } else {
                    String::new()
                };
                format!("{title} — OxiBrowser{mode_tag}{zoom_tag}")
            };
            if next_title != self.last_window_title {
                if let Some(ref mut window) = self.window {
                    window.set_title(&next_title);
                    self.last_window_title = next_title;
                }
            }
            if (sidebar_w - prev_sidebar_w).abs() > 0.25 {
                self.update_webview_bounds();
            }
            self.loading_anim_started = None;
            self.loading_phase = 0.0;
            self.needs_redraw = false;
            return;
        }

        let (
            frame,
            mut chrome,
            active_tab_id,
            tab_layout,
            sidebar_list,
            pending_a11y_tabs,
            scroll_offset,
            max_scroll,
            page_background,
        ) = {
            let ui = self.ui.clone();
            let mut browser = ui.lock().unwrap_or_else(|p| p.into_inner());
            let chrome_px = (top_chrome * scale).round() as u32;
            let page_height = height.saturating_sub(chrome_px).max(1);
            if browser.layout_result.is_some() {
                browser.ensure_layout(width as f32, page_height as f32);
            } else {
                browser.viewport_height = page_height as f32;
            }
            self.advance_scroll_animation(&mut browser);
            let active_tab_id = browser.active_tab_id();
            let tab_layout = horizontal_tab_layout(
                browser.tabs.len(),
                browser.active_tab,
                logical_width,
                self.tab_scroll_first,
                self.tab_scroll_follow_active,
            );
            self.tab_scroll_first = tab_layout.first_index;
            self.tab_scroll_follow_active = false;

            let vertical_tabs = browser.profile.data.settings.vertical_tabs;
            let tab_ids: Option<Vec<u32>> =
                if vertical_tabs || (!fullscreen_active && sidebar_w >= 60.0) {
                    Some(browser.tabs.iter().map(|t| t.id).collect())
                } else {
                    None
                };
            let sidebar_list = if let Some(ref ids) = tab_ids {
                if vertical_tabs {
                    let follow = self.sidebar_scroll_follow_active;
                    let content_h = (logical_height - (top_chrome + 42.0)).max(0.0);
                    let list = self.tab_groups.sidebar_with_options(
                        ids,
                        active_tab_id,
                        sidebar_w,
                        top_chrome,
                        logical_height,
                        self.sidebar_scroll_y,
                        follow,
                    );
                    self.sidebar_scroll_y = list.scroll;
                    if follow && !fullscreen_active && content_h > 0.0 {
                        self.sidebar_scroll_follow_active = false;
                    }
                    Some(list)
                } else {
                    // Closing transition: match the previously visible scroll without mutating follow state.
                    Some(self.tab_groups.sidebar(
                        ids,
                        active_tab_id,
                        sidebar_w,
                        top_chrome,
                        logical_height,
                        self.sidebar_scroll_y,
                    ))
                }
            } else {
                None
            };

            let mut chrome = ChromeSnapshot::from_browser_visible(
                &browser,
                &tab_layout,
                sidebar_list.as_ref(),
                !fullscreen_active,
                sidebar_w,
            );
            chrome.is_maximized = self.is_maximized;
            chrome.split_view_active = split_active_flag;
            chrome.find_bar_open = self.find_bar.open;
            chrome.palette_open = self.palette_open;
            chrome.quick_panel_kind = if self.quick_panel_open {
                self.quick_panel_kind
            } else {
                None
            };
            chrome.has_media = self.media_registry.has_toolbar_media();
            chrome.media_playing_count = self.media_registry.active_count();
            chrome.media_pip_active = self.media_registry.has_pip();
            chrome.menu_open = self.menu_open;
            chrome.pressed_toolbar_btn = self.pressed_toolbar_btn;
            chrome.focused_toolbar_btn = self.focused_toolbar_btn;
            if chrome.url_bar_focused {
                chrome.url_bar_text = self.url_input.text.clone();
                chrome.url_selection = self.url_input.selection_range();
                chrome.url_cursor_char = self.url_input.cursor;
            }
            let pending_a11y_tabs = prepare_a11y_tabs_update(
                &self.a11y_snapshot,
                &browser.tabs,
                chrome.active_tab_index,
                vertical_tabs,
                &self.tab_groups,
                tab_ids.as_deref(),
                active_tab_id,
                &tab_layout,
                sidebar_w,
                top_chrome,
                logical_height,
                self.sidebar_scroll_y,
            );
            let scroll_offset = browser.scroll_offset;
            let max_scroll = browser.max_scroll_offset();
            let page_background = browser.canvas_background_color();

            let frame = self.page_render_cache.prepare(&browser, width, page_height, page_background);
            (
                frame,
                chrome,
                active_tab_id,
                tab_layout,
                sidebar_list,
                pending_a11y_tabs,
                scroll_offset,
                max_scroll,
                page_background,
            )
        };
        if !fullscreen_active {
            let (back, forward) = self.web_history();
            chrome.can_back |= back;
            chrome.can_forward |= forward;
            if let Some(nav) = self.focused_toolbar_btn.and_then(ChromeHit::to_nav) {
                let layout = toolbar_layout_for_media(
                    logical_width,
                    chrome.toolbar_extensions.len(),
                    chrome.toolbar_pins,
                    chrome.has_media,
                );
                if layout.rect_of(nav).is_none()
                    || (nav == NavControl::Back && !chrome.can_back)
                    || (nav == NavControl::Forward && !chrome.can_forward)
                {
                    self.set_focused_toolbar_btn(None);
                    chrome.focused_toolbar_btn = None;
                }
            }
        }
        // Pikselleri yalnızca önbellek boşsa, tarayıcı kilidi bırakıldıktan sonra çiz.
        let page_pixmap = self.page_render_cache.rasterize(frame);

        if chrome.bookmarks_bar_open && !fullscreen_active {
            let _ = self.ensure_bookmarks_bar_cache(layout.bookmarks_bar_y, logical_width);
        }

        let palette = ThemePalette::resolve(chrome.theme_mode, chrome.incognito);
        self.apply_themed_window_style_if_changed(&palette);
        self.sync_nchittest_geometry();

        let ext_icons: Vec<Option<Arc<Pixmap>>> = chrome
            .toolbar_extensions
            .iter()
            .map(|ext| {
                self.ext_icon_cache
                    .entry(ext.path.clone())
                    .or_insert_with(|| crate::extensions::load_extension_icon_pixmap(&ext.path))
                    .clone()
            })
            .collect();
        if self.ext_icon_cache.len() > chrome.toolbar_extensions.len().saturating_add(16) {
            let keep: HashSet<&PathBuf> =
                chrome.toolbar_extensions.iter().map(|e| &e.path).collect();
            self.ext_icon_cache.retain(|k, _| keep.contains(k));
        }

        let has_active_webview = self.active_webview().is_some();
        let has_page_pixmap = page_pixmap.is_some();
        if (sidebar_w - prev_sidebar_w).abs() > 0.25 {
            self.update_webview_bounds();
        }

        let mut tab_favicons: Vec<Option<Arc<Pixmap>>> = if fullscreen_active {
            Vec::new()
        } else {
            vec![None; chrome.tabs.len()]
        };
        populate_visible_tab_favicons(
            &mut tab_favicons,
            &chrome.tabs,
            chrome.vertical_tabs,
            &tab_layout,
            sidebar_list.as_ref(),
            !fullscreen_active,
            sidebar_w,
            &self.favicon_cache,
        );

        let Some(pixmap) = &mut self.pixmap else {
            return;
        };
        let page_area_top = (top_chrome * scale) as u32;

        if let Some(page_pixmap) = page_pixmap {
            pixmap.fill(page_background.to_tiny_skia());
            blit_scrolled(
                pixmap,
                &page_pixmap,
                0,
                page_area_top,
                scroll_offset * scale,
                max_scroll * scale,
            );
            draw_scrollbar(
                pixmap,
                width,
                height,
                top_chrome,
                scroll_offset * scale,
                max_scroll * scale,
                scale,
            );
        } else if !has_active_webview {
            pixmap.fill(page_background.to_tiny_skia());
            draw_empty_page(pixmap, width, height, top_chrome, page_background, scale);
        }

        let loading_anim_active = if chrome.loading {
            let (started, reset) = crate::hw_accel::resolve_loading_anim_start(
                self.loading_anim_started,
                active_tab_id,
                now,
            );
            if reset {
                self.loading_anim_started = Some((active_tab_id, started));
                self.loading_phase = 0.0;
            }
            crate::hw_accel::loading_animation_remaining(now, started).is_some()
        } else {
            self.loading_anim_started = None;
            false
        };
        if loading_anim_active {
            self.loading_phase = (self.loading_phase + dt * 1.4).fract();
        } else {
            self.loading_phase = 0.0;
        }
        let close_target = if self.hovered_toolbar_btn == Some(ChromeHit::WinClose) {
            1.0
        } else {
            0.0
        };
        let lerp_t = 1.0 - (-dt * 18.0).exp();
        self.close_hover_alpha += (close_target - self.close_hover_alpha) * lerp_t;
        if (self.close_hover_alpha - close_target).abs() <= 0.005 {
            self.close_hover_alpha = close_target;
        }

        let drag_offset = self
            .tab_drag
            .filter(|d| d.dragging)
            .map(|d| (d.tab_id, d.offset_px()));
        let active_drag_offset = match (drag_offset, active_tab_id) {
            (Some((drag_id, off)), Some(aid)) if drag_id == aid => {
                if let Some(slot) = tab_layout
                    .slots
                    .iter()
                    .find(|s| s.index == chrome.active_tab_index)
                {
                    tab_layout.clamp_drag_offset(slot, off)
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };

        if !self.fullscreen.is_active() {
            draw_chrome_shell(
                pixmap,
                width,
                &chrome,
                &tab_layout,
                &tab_favicons,
                &ext_icons,
                &self.tab_groups,
                self.hovered_tab_index,
                self.hovered_close_tab,
                self.hovered_new_tab,
                self.hovered_mute_tab,
                self.hovered_toolbar_btn,
                &self.hovered_link_url,
                self.loading_phase,
                self.close_hover_alpha,
                active_drag_offset,
                scale,
                logical_width,
                &palette,
            );
            #[cfg(windows)]
            self.extension_ui.draw_badges(pixmap, &chrome, logical_width, scale);
        }
        if chrome.bookmarks_bar_open && !self.fullscreen.is_active() {
            let chips = self
                .bookmarks_bar_cache
                .as_ref()
                .map(|c| c.3.chips.as_slice())
                .unwrap_or(&[]);
            chrome_menu::draw_bookmarks_bar_chips_with_focus(
                pixmap,
                width,
                layout.bookmarks_bar_y,
                chips,
                self.hovered_bookmark_url.as_deref(),
                self.focused_bookmark_url.as_deref(),
                scale,
                &palette,
            );
        }
        if self.find_bar.open && !self.fullscreen.is_active() {
            let hovered_find = match self.hovered_toolbar_btn {
                Some(ChromeHit::FindInput) => Some(FindBarHit::Input),
                Some(ChromeHit::FindPrev) => Some(FindBarHit::Prev),
                Some(ChromeHit::FindNext) => Some(FindBarHit::Next),
                Some(ChromeHit::FindClose) => Some(FindBarHit::Close),
                _ => None,
            };
            let focused_find = (self.focus_target == FocusTarget::FindBar)
                .then_some(self.find_bar_focused_hit.unwrap_or(FindBarHit::Input));
            find_bar::draw_find_bar_with_focus(
                pixmap,
                width,
                layout.find_bar_y,
                &self.find_bar,
                focused_find,
                hovered_find,
                scale,
                logical_width,
                &palette,
            );
        }
        if let Some(ref banner_mode) = self.active_autofill_banner {
            if !self.fullscreen.is_active() {
                crate::autofill_banner::draw_autofill_banner(
                    pixmap,
                    width,
                    layout.banner_y,
                    banner_mode,
                    self.hovered_autofill_btn.or(self.focused_autofill_btn),
                    scale,
                    logical_width,
                    &palette,
                );
            }
        }
        if !fullscreen_active && sidebar_w > 1.0 {
            if let Some(ref list) = sidebar_list {
                draw_vertical_sidebar(
                    pixmap,
                    &chrome,
                    &tab_favicons,
                    &self.tab_groups,
                    list,
                    sidebar_w,
                    top_chrome,
                    logical_height,
                    self.hovered_vertical_tab,
                    self.hovered_vertical_close,
                    self.hovered_mute_tab,
                    scale,
                    &palette,
                );
            } else {
                draw_vertical_sidebar_bg(pixmap, sidebar_w, top_chrome, logical_height, scale, &palette);
            }
        }
        if !self.fullscreen.is_active() {
            if let Some((_, _, div_x)) = self.split_view.compute_split_bounds(
                logical_width,
                logical_height,
                top_chrome,
                sidebar_w,
            ) {
                draw_split_divider(
                    pixmap,
                    div_x,
                    top_chrome,
                    logical_height,
                    self.split_dragging,
                    scale,
                    &palette,
                );
            }
        }

        let mode_tag = if chrome.incognito { " [Gizli]" } else { "" };
        let zoom_tag = if chrome.zoom_percent != DEFAULT_ZOOM_PERCENT {
            format!(" ({}%)", chrome.zoom_percent)
        } else {
            String::new()
        };
        let next_title = format!("{} — OxiBrowser{}{}", chrome.title, mode_tag, zoom_tag);
        if next_title != self.last_window_title {
            if let Some(ref mut window) = self.window {
                window.set_title(&next_title);
                self.last_window_title = next_title;
            }
        }

        let is_wv_visible = |id: u32| {
            self.webviews.contains_key(&id)
                && self
                    .webview_states
                    .get(&id)
                    .is_some_and(|s| s.visible == Some(true))
        };
        let mut covered_webviews: Vec<(f32, f32, f32, f32)> = Vec::new();
        if has_active_webview && !has_page_pixmap && !self.fullscreen.is_active() {
            if let Some((lrect, rrect, _)) = self.split_view.compute_split_bounds(
                logical_width,
                logical_height,
                top_chrome,
                sidebar_w,
            ) {
                if self.split_view.left_tab_id.is_some_and(is_wv_visible) {
                    covered_webviews.push(lrect);
                }
                if self.split_view.right_tab_id.is_some_and(is_wv_visible) {
                    covered_webviews.push(rrect);
                }
            } else if active_tab_id.is_some_and(is_wv_visible) {
                let w = logical_width - sidebar_w;
                let h = logical_height - top_chrome;
                if w > 0.0 && h > 0.0 {
                    covered_webviews.push((sidebar_w, top_chrome, w, h));
                }
            }
        }
        // softbuffer: draw only non-WebView regions unless full/resize/custom-renderer fallback is required
        if let Some(ref mut surface) = self.surface {
            if let Ok(mut buffer) = surface.buffer_mut() {
                let buf_w = buffer.width().get() as usize;
                let buf_h = buffer.height().get() as usize;
                let copy_w = buf_w.min(width as usize);
                let copy_h = buf_h.min(height as usize);
                let size_mismatch = buf_w != width as usize || buf_h != height as usize;
                let blit_rects = compute_render_blit_rects(
                    copy_w,
                    copy_h,
                    scale,
                    self.fullscreen.is_active(),
                    has_active_webview,
                    has_page_pixmap,
                    self.needs_full_blit || size_mismatch,
                    &covered_webviews,
                );
                blit_pixmap_rects_to_xrgb(pixmap, &mut buffer, buf_w, &blit_rects);
                if buffer.present().is_ok()
                    && !size_mismatch
                    && !(self.fullscreen.is_active() && has_active_webview)
                {
                    self.needs_full_blit = false;
                }
            }
        }
        self.apply_a11y_tree_update(
            &chrome,
            &tab_layout,
            logical_width,
            logical_height,
            pending_a11y_tabs,
        );
        self.needs_redraw = false;
    }
}

fn extract_tab_host_fast(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let rest = if let Some((scheme, after)) = trimmed.split_once("://") {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            after
        } else if scheme.eq_ignore_ascii_case("about")
            || scheme.eq_ignore_ascii_case("data")
            || scheme.eq_ignore_ascii_case("file")
        {
            return String::new();
        } else {
            return url::Url::parse(trimmed)
                .ok()
                .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
                .unwrap_or_default();
        }
    } else {
        if trimmed
            .get(..6)
            .is_some_and(|p| p.eq_ignore_ascii_case("about:"))
            || trimmed
                .get(..5)
                .is_some_and(|p| p.eq_ignore_ascii_case("data:"))
            || trimmed
                .get(..5)
                .is_some_and(|p| p.eq_ignore_ascii_case("file:"))
        {
            return String::new();
        }
        return url::Url::parse(trimmed)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
            .unwrap_or_default();
    };
    let auth_end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty()
        || !authority.is_ascii()
        || authority
            .bytes()
            .any(|b| matches!(b, b'@' | b'%' | b'[' | b']') || b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return url::Url::parse(trimmed)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
            .unwrap_or_default();
    }
    let host = match authority.split_once(':') {
        Some((h, port)) => {
            if !port.is_empty()
                && (!port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().is_err())
            {
                return url::Url::parse(trimmed)
                    .ok()
                    .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
                    .unwrap_or_default();
            }
            h
        }
        None => authority,
    };
    let bare = host.trim_end_matches('.');
    let is_simple_dns = !bare.is_empty()
        && !bare.starts_with('.')
        && !bare.contains("..")
        && bare
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        && bare
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.as_bytes().first().is_some_and(u8::is_ascii_alphabetic));
    if is_simple_dns {
        host.to_ascii_lowercase()
    } else {
        url::Url::parse(trimmed)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
            .unwrap_or_default()
    }
}

fn favicon_idle_background_wait(
    ubol_install_running: bool,
    cws_installs_pending: bool,
) -> Option<std::time::Duration> {
    crate::hw_accel::background_poll_wait(false, ubol_install_running, cws_installs_pending)
}

fn display_tab_title(raw: &str) -> &str {
    if raw.trim().is_empty() {
        "Yeni Sekme"
    } else {
        raw
    }
}

fn compute_visible_tab_flags(
    tab_count: usize,
    vertical_tabs: bool,
    tab_layout: &tab_drag::TabStripLayout,
    sidebar_list: Option<&crate::tab_groups::Sidebar>,
    draw_chrome: bool,
    sidebar_w: f32,
) -> Vec<bool> {
    let mut visible = vec![false; tab_count];
    if !draw_chrome {
        return visible;
    }
    if !vertical_tabs {
        for slot in &tab_layout.slots {
            if let Some(flag) = visible.get_mut(slot.index) {
                *flag = true;
            }
        }
    }
    if sidebar_w >= 60.0 {
        if let Some(list) = sidebar_list {
            for row in &list.rows {
                if let Some(idx) = row.index {
                    if let Some(flag) = visible.get_mut(idx) {
                        *flag = true;
                    }
                }
            }
        }
    }
    visible
}

#[allow(clippy::too_many_arguments)]
fn populate_visible_tab_favicons(
    tab_favicons: &mut [Option<Arc<Pixmap>>],
    tabs: &[TabInfo],
    vertical_tabs: bool,
    tab_layout: &tab_drag::TabStripLayout,
    sidebar_list: Option<&crate::tab_groups::Sidebar>,
    draw_chrome: bool,
    sidebar_w: f32,
    favicon_cache: &FaviconCache,
) {
    if !draw_chrome {
        return;
    }
    if !vertical_tabs {
        for slot in &tab_layout.slots {
            if let Some(t) = tabs.get(slot.index) {
                if !t.incognito && !t.host.is_empty() {
                    if let Some(dst) = tab_favicons.get_mut(slot.index) {
                        *dst = favicon_cache.peek(&t.host);
                    }
                }
            }
        }
    }
    if sidebar_w >= 60.0 {
        if let Some(list) = sidebar_list {
            for row in &list.rows {
                if let Some(idx) = row.index {
                    if tab_favicons.get(idx).is_some_and(Option::is_none) {
                        if let Some(t) = tabs.get(idx) {
                            if !t.incognito && !t.host.is_empty() {
                                if let Some(dst) = tab_favicons.get_mut(idx) {
                                    *dst = favicon_cache.peek(&t.host);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

impl ChromeSnapshot {
    fn from_browser_visible(
        browser: &Browser,
        tab_layout: &tab_drag::TabStripLayout,
        sidebar_list: Option<&crate::tab_groups::Sidebar>,
        draw_chrome: bool,
        sidebar_w: f32,
    ) -> Self {
        let visible = compute_visible_tab_flags(
            browser.tabs.len(),
            browser.profile.data.settings.vertical_tabs,
            tab_layout,
            sidebar_list,
            draw_chrome,
            sidebar_w,
        );
        Self::from_browser_with_visibility(browser, &visible)
    }

    fn from_browser_with_visibility(browser: &Browser, visible: &[bool]) -> Self {
        let active_tab = browser.tabs.get(browser.active_tab);
        let title = active_tab
            .map(|tab| tab.title.as_str())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or("Yeni Sekme")
            .to_string();
        let url = if !browser.current_url.trim().is_empty() {
            browser.current_url.clone()
        } else {
            active_tab
                .map(|tab| tab.url.clone())
                .filter(|url| !url.trim().is_empty())
                .unwrap_or_else(|| "about:welcome".to_string())
        };
        let can_back = active_tab.map(|tab| tab.history_pos > 0).unwrap_or(false);
        let can_forward = active_tab
            .map(|tab| tab.history_pos + 1 < tab.history.len())
            .unwrap_or(false);
        let incognito = active_tab.map(|tab| tab.incognito).unwrap_or(false);

        let user_profile = browser.user_profile();
        let user_display_name = user_profile.display_name.clone();
        let user_avatar_color = user_profile.avatar_color;
        let user_signed_in = user_profile.signed_in;

        let tabs = browser
            .tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                let is_visible = visible.get(idx).copied().unwrap_or(false);
                let (title, host) = if is_visible {
                    (
                        display_tab_title(&tab.title).to_string(),
                        extract_tab_host_fast(&tab.url),
                    )
                } else {
                    (String::new(), String::new())
                };
                TabInfo {
                    id: tab.id,
                    title,
                    host,
                    loading: tab.loading,
                    incognito: tab.incognito,
                    pinned: tab.pinned,
                    audible: tab.audible,
                    muted: tab.muted,
                }
            })
            .collect();
        let active_download_count = browser
            .profile
            .data
            .downloads
            .iter()
            .filter(|d| d.state == crate::browser::DownloadState::InProgress)
            .count();
        let has_downloads = !browser.profile.data.downloads.is_empty();

        Self {
            title,
            url,
            url_bar_text: if browser.url_bar_focused {
                browser.url_bar_text.clone()
            } else {
                String::new()
            },
            url_bar_focused: browser.url_bar_focused,
            url_selection: None,
            url_cursor_char: 0,
            can_back,
            can_forward,
            loading: browser.loading,
            zoom_percent: active_tab
                .map(|tab| tab.zoom_percent)
                .unwrap_or(DEFAULT_ZOOM_PERCENT),
            bookmarked: browser.is_active_bookmarked(),
            tabs,
            active_tab_index: browser.active_tab,
            incognito,
            user_display_name,
            user_avatar_color,
            user_signed_in,
            vault_state: browser.vault_locker.state(),
            bookmarks_bar_open: browser.profile.data.settings.show_bookmarks_bar,
            toolbar_extensions: browser
                .profile
                .data
                .extensions
                .iter()
                .filter(|e| e.enabled)
                .take(MAX_TOOLBAR_EXTENSIONS)
                .map(|e| ToolbarExtensionInfo {
                    name: e.name.clone(),
                    path: e.path.clone(),
                })
                .collect(),
            is_maximized: false,
            theme_mode: browser.profile.data.settings.theme_mode,
            vertical_tabs: browser.profile.data.settings.vertical_tabs,
            split_view_active: false,
            active_download_count,
            has_downloads,
            has_media: false,
            media_playing_count: 0,
            media_pip_active: false,
            toolbar_pins: browser.profile.data.settings.toolbar_pins,
            find_bar_open: false,
            palette_open: false,
            quick_panel_kind: None,
            menu_open: false,
            pressed_toolbar_btn: None,
            focused_toolbar_btn: None,
        }
    }
}

fn apply_navigation_target(webview: &WebView, target: NavigationTarget) {
    match target {
        NavigationTarget::Url(url) => {
            let _ = webview.load_url(&url);
        }
        NavigationTarget::Html { html, .. } => {
            let _ = webview.load_html(&html);
        }
    }
}

fn is_download_page_action(target: &str) -> bool {
    matches!(target, "about:refresh-downloads" | "about:clear-completed-downloads")
        || target.starts_with("about:show-download-")
        || target.starts_with("about:delete-download-")
}

fn download_target_for_url(url: &str, suggested: &Path, downloads_dir: &Path) -> PathBuf {
    let name = suggested
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.to_string())
        .or_else(|| {
            url::Url::parse(url)
                .ok()
                .and_then(|parsed| {
                    parsed
                        .path_segments()
                        .and_then(|mut segments| segments.next_back().map(|s| s.to_string()))
                })
                .filter(|name| !name.trim().is_empty())
        })
        .unwrap_or_else(|| "download".to_string());

    downloads_dir.join(sanitize_filename(&name))
}

pub(crate) fn blit_pixmap_rows_to_xrgb(src: &Pixmap, dst: &mut [u32], dst_w: usize, rows: usize) {
    let src_w = src.width() as usize;
    let src_h = src.height() as usize;
    if dst_w == 0 || src_w == 0 || src_h == 0 || rows == 0 {
        return;
    }
    let copy_w = src_w.min(dst_w);
    let copy_h = src_h.min(rows);
    let src_data = src.data();
    let src_stride = src_w * 4;
    for y in 0..copy_h {
        let src_row_start = y * src_stride;
        let dst_row_start = y * dst_w;
        if dst_row_start + copy_w > dst.len() {
            break;
        }
        let src_row = &src_data[src_row_start..src_row_start + copy_w * 4];
        let dst_row = &mut dst[dst_row_start..dst_row_start + copy_w];
        for (px, out) in src_row.chunks_exact(4).zip(dst_row.iter_mut()) {
            *out = u32::from(px[2]) | (u32::from(px[1]) << 8) | (u32::from(px[0]) << 16);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BlitRect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

pub(crate) fn subtract_blit_holes(width: usize, height: usize, holes: &[BlitRect]) -> Vec<BlitRect> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let mut remaining = vec![BlitRect { x: 0, y: 0, w: width, h: height }];
    for hole in holes {
        if hole.w == 0 || hole.h == 0 {
            continue;
        }
        let hx0 = hole.x.min(width);
        let hy0 = hole.y.min(height);
        let hx1 = hole.x.saturating_add(hole.w).min(width);
        let hy1 = hole.y.saturating_add(hole.h).min(height);
        if hx1 <= hx0 || hy1 <= hy0 {
            continue;
        }
        let mut next = Vec::with_capacity(remaining.len().saturating_add(3));
        for r in remaining {
            let rx1 = r.x.saturating_add(r.w);
            let ry1 = r.y.saturating_add(r.h);
            let ix0 = r.x.max(hx0);
            let iy0 = r.y.max(hy0);
            let ix1 = rx1.min(hx1);
            let iy1 = ry1.min(hy1);
            if ix1 <= ix0 || iy1 <= iy0 {
                next.push(r);
                continue;
            }
            if iy0 > r.y {
                next.push(BlitRect { x: r.x, y: r.y, w: r.w, h: iy0 - r.y });
            }
            if ry1 > iy1 {
                next.push(BlitRect { x: r.x, y: iy1, w: r.w, h: ry1 - iy1 });
            }
            if ix0 > r.x {
                next.push(BlitRect { x: r.x, y: iy0, w: ix0 - r.x, h: iy1 - iy0 });
            }
            if rx1 > ix1 {
                next.push(BlitRect { x: ix1, y: iy0, w: rx1 - ix1, h: iy1 - iy0 });
            }
        }
        remaining = next;
        if remaining.is_empty() {
            break;
        }
    }
    remaining
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_render_blit_rects(
    phys_w: usize,
    phys_h: usize,
    scale: f32,
    fullscreen: bool,
    has_active_webview: bool,
    has_page_pixmap: bool,
    force_full_blit: bool,
    covered_logical_webviews: &[(f32, f32, f32, f32)],
) -> Vec<BlitRect> {
    if phys_w == 0 || phys_h == 0 || (fullscreen && has_active_webview) {
        return Vec::new();
    }
    if has_page_pixmap
        || !has_active_webview
        || force_full_blit
        || !scale.is_finite()
        || scale <= 0.0
        || covered_logical_webviews.is_empty()
    {
        return vec![BlitRect { x: 0, y: 0, w: phys_w, h: phys_h }];
    }
    // WebView dikdörtgenlerini içe doğru yuvarlayarak kesirli DPI sınırlarındaki 1 px boşlukları koru.
    let mut holes = Vec::with_capacity(covered_logical_webviews.len());
    for &(lx, ly, lw, lh) in covered_logical_webviews {
        if !lx.is_finite() || !ly.is_finite() || !lw.is_finite() || !lh.is_finite() || lw <= 0.0 || lh <= 0.0 {
            continue;
        }
        let x0 = (lx.max(0.0) * scale).ceil().max(0.0) as usize;
        let y0 = (ly.max(0.0) * scale).ceil().max(0.0) as usize;
        let x1 = (((lx + lw).max(0.0) * scale).floor().max(0.0) as usize).min(phys_w);
        let y1 = (((ly + lh).max(0.0) * scale).floor().max(0.0) as usize).min(phys_h);
        if x1 > x0 && y1 > y0 {
            holes.push(BlitRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 });
        }
    }
    if holes.is_empty() {
        return vec![BlitRect { x: 0, y: 0, w: phys_w, h: phys_h }];
    }
    subtract_blit_holes(phys_w, phys_h, &holes)
}

pub(crate) fn blit_pixmap_rect_to_xrgb(src: &Pixmap, dst: &mut [u32], dst_w: usize, rect: BlitRect) {
    let src_w = src.width() as usize;
    let src_h = src.height() as usize;
    if dst_w == 0 || src_w == 0 || src_h == 0 || rect.w == 0 || rect.h == 0 {
        return;
    }
    let max_w = src_w.min(dst_w);
    let x0 = rect.x.min(max_w);
    let x1 = rect.x.saturating_add(rect.w).min(max_w);
    let y0 = rect.y.min(src_h);
    let y1 = rect.y.saturating_add(rect.h).min(src_h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let src_data = src.data();
    let src_stride = src_w * 4;
    let copy_w = x1 - x0;
    for y in y0..y1 {
        let dst_start = y.saturating_mul(dst_w).saturating_add(x0);
        if dst_start.saturating_add(copy_w) > dst.len() {
            break;
        }
        let src_start = y * src_stride + x0 * 4;
        let src_row = &src_data[src_start..src_start + copy_w * 4];
        let dst_row = &mut dst[dst_start..dst_start + copy_w];
        for (px, out) in src_row.chunks_exact(4).zip(dst_row.iter_mut()) {
            *out = u32::from(px[2]) | (u32::from(px[1]) << 8) | (u32::from(px[0]) << 16);
        }
    }
}

pub(crate) fn blit_pixmap_rects_to_xrgb(src: &Pixmap, dst: &mut [u32], dst_w: usize, rects: &[BlitRect]) {
    for &rect in rects {
        blit_pixmap_rect_to_xrgb(src, dst, dst_w, rect);
    }
}

enum TextEditOutcome {
    Unchanged,
    Handled,
    CursorChanged,
    Modified,
    Submit,
    Cancel,
}

fn apply_text_edit_key(
    input: &mut crate::url_input::UrlInputState,
    physical_key: PhysicalKey,
    mods: ModifierFlags,
    printable: Option<&str>,
) -> TextEditOutcome {
    let primary = mods.is_shortcut_primary();
    let is_alt = mods.alt;
    let is_shift = mods.shift;
    match physical_key {
        PhysicalKey::Code(KeyCode::Escape) => TextEditOutcome::Cancel,
        PhysicalKey::Code(KeyCode::Enter) | PhysicalKey::Code(KeyCode::NumpadEnter) => {
            TextEditOutcome::Submit
        }
        PhysicalKey::Code(KeyCode::Backspace) => {
            input.backspace();
            TextEditOutcome::Modified
        }
        PhysicalKey::Code(KeyCode::Delete) if !(primary && is_alt) => {
            input.delete();
            TextEditOutcome::Modified
        }
        PhysicalKey::Code(KeyCode::Space) if !primary => {
            input.insert_str(" ");
            TextEditOutcome::Modified
        }
        PhysicalKey::Code(KeyCode::Home) => {
            input.move_home(is_shift);
            TextEditOutcome::CursorChanged
        }
        PhysicalKey::Code(KeyCode::End) => {
            input.move_end(is_shift);
            TextEditOutcome::CursorChanged
        }
        PhysicalKey::Code(KeyCode::ArrowLeft) if !primary && !is_alt => {
            input.move_left(is_shift);
            TextEditOutcome::CursorChanged
        }
        PhysicalKey::Code(KeyCode::ArrowRight) if !primary && !is_alt => {
            input.move_right(is_shift);
            TextEditOutcome::CursorChanged
        }
        PhysicalKey::Code(KeyCode::KeyA) if primary => {
            input.select_all();
            TextEditOutcome::CursorChanged
        }
        PhysicalKey::Code(KeyCode::KeyC) if primary => {
            if let Some(sel) = input.selected_text() {
                crate::win_focus::clipboard_set_text(&sel);
            }
            TextEditOutcome::Handled
        }
        PhysicalKey::Code(KeyCode::KeyX) if primary => {
            if let Some(sel) = input.selected_text() {
                crate::win_focus::clipboard_set_text(&sel);
                input.delete_selection();
                TextEditOutcome::Modified
            } else {
                TextEditOutcome::Handled
            }
        }
        PhysicalKey::Code(KeyCode::KeyV) if primary => {
            if let Some(clip) = crate::win_focus::clipboard_get_text() {
                let clean = sanitize_pasted_text(&clip);
                input.insert_str(&clean);
                TextEditOutcome::Modified
            } else {
                TextEditOutcome::Handled
            }
        }
        _ if !primary => {
            if let Some(text) = printable {
                input.insert_str(text);
                TextEditOutcome::Modified
            } else {
                TextEditOutcome::Unchanged
            }
        }
        _ => TextEditOutcome::Unchanged,
    }
}

pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_ascii_control() => '_',
            _ => ch,
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "download".to_string();
    }
    let truncated: String = trimmed.chars().take(180).collect();
    let stem = truncated.split('.').next().unwrap_or("").trim_end();
    let stem_upper = stem.to_ascii_uppercase();
    let is_windows_reserved = matches!(
        stem_upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_windows_reserved {
        format!("_{truncated}")
    } else {
        truncated
    }
}

pub fn js_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

pub fn is_internal_ipc_source(source_url: &str) -> bool {
    let trimmed = source_url.trim();
    trimmed.is_empty()
        || trimmed == "about:blank"
        || trimmed.starts_with("about:")
        || trimmed.starts_with("data:")
        || trimmed.starts_with("file://")
}

/// `vault-action` ve `copy-text` IPC mesajları için katı yetki doğrulaması.
/// `file://` ve dış kaynaklar reddedilir; aktif sekmenin gerçek URL'i `about:vault` olmalıdır.
pub fn is_authorized_vault_ipc(source_url: &str, tab_url: Option<&str>) -> bool {
    let trimmed = source_url.trim();
    tab_url == Some("about:vault")
        && is_internal_ipc_source(trimmed)
        && !trimmed.starts_with("file://")
}

/// Giriş sayfası (`about:welcome`) arama IPC mesajı için katı yetki doğrulaması.
pub fn is_authorized_start_page_ipc(source_url: &str, tab_url: Option<&str>) -> bool {
    let trimmed = source_url.trim();
    tab_url == Some("about:welcome")
        && is_internal_ipc_source(trimmed)
        && !trimmed.starts_with("file://")
}

/// Ayarlar (`about:settings`) klasör seçici IPC mesajı için katı yetki doğrulaması.
pub fn is_authorized_settings_ipc(source_url: &str, tab_url: Option<&str>) -> bool {
    let trimmed = source_url.trim();
    tab_url == Some("about:settings")
        && is_internal_ipc_source(trimmed)
        && !trimmed.starts_with("file://")
}

/// Yer imleri (`about:bookmarks`) yönetim IPC mesajları için katı yetki doğrulaması.
/// `file://` ve harici kökenler/iframe'ler reddedilir; aktif sekmenin gerçek URL'i `about:bookmarks` olmalıdır.
pub fn is_authorized_bookmarks_ipc(source_url: &str, tab_url: Option<&str>) -> bool {
    let trimmed = source_url.trim();
    tab_url.is_some_and(|url| navbar::internal_page_matches(url, "about:bookmarks"))
        && is_internal_ipc_source(trimmed)
        && !trimmed.starts_with("file://")
}

/// İndirilenler (`about:downloads`) iptal IPC mesajı için katı yetki doğrulaması.
pub fn is_authorized_downloads_ipc(source_url: &str, tab_url: Option<&str>) -> bool {
    let trimmed = source_url.trim();
    tab_url.is_some_and(|url| navbar::internal_page_matches(url, "about:downloads"))
        && is_internal_ipc_source(trimmed)
        && !trimmed.starts_with("file://")
}

fn is_valid_download_action_key(key: &str) -> bool {
    let Some((idx_part, hash_part)) = key.split_once('-') else {
        return false;
    };
    !idx_part.is_empty()
        && idx_part.bytes().all(|b| b.is_ascii_digit())
        && hash_part.len() == 16
        && hash_part
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn serialize_json_for_script<T: serde::Serialize>(value: &T) -> Option<String> {
    let raw = serde_json::to_string(value).ok()?;
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    Some(out)
}

/// Uzantılar (`about:extensions`) kurulum IPC mesajı için katı yetki doğrulaması.
pub fn is_authorized_extensions_ipc(source_url: &str, tab_url: Option<&str>) -> bool {
    let trimmed = source_url.trim();
    tab_url == Some("about:extensions")
        && is_internal_ipc_source(trimmed)
        && !trimmed.starts_with("file://")
}

/// Yalnızca hâlihazırda bir `about:` iç sayfasında bulunan sekmenin `with_navigation_handler`
/// üzerinden başka bir `about:` rotasına geçmesine izin verir; harici web sayfalarının
/// durum değiştiren iç rotaları (`about:clear-*`, `about:delete-*`, `about:account-*`, vb.)
/// tetiklemesini engeller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuPopupMode {
    Main,
    BookmarksOverflow,
}

fn overflow_max_visible_rows_for_height(logical_monitor_h: f32) -> usize {
    let chrome_offset = CHROME_HEIGHT + BOOKMARKS_BAR_HEIGHT + 24.0;
    let usable = (logical_monitor_h
        - chrome_offset
        - chrome_menu::OVERFLOW_HEADER_H
        - chrome_menu::OVERFLOW_FOOTER_H
        - 12.0)
        .max(chrome_menu::OVERFLOW_ROW_H);
    ((usable / chrome_menu::OVERFLOW_ROW_H).floor() as usize)
        .clamp(1, chrome_menu::OVERFLOW_MAX_VISIBLE_ROWS)
}

fn read_bookmark_import_file_bounded(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    if !path.is_file() {
        return Err("Seçilen yol geçerli bir dosya değil.".to_string());
    }
    let file = std::fs::File::open(path)
        .map_err(|e| format!("HTML dosyası açılamadı: {e}"))?;
    let limit = crate::bookmarks_html::MAX_BOOKMARK_IMPORT_BYTES as u64;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("HTML dosyası okunamadı: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err("HTML dosyası çok büyük (en fazla 16 MiB).".to_string());
    }
    String::from_utf8(bytes)
        .map_err(|_| "HTML dosyası geçerli UTF-8 metin değil.".to_string())
}

fn open_menu_popup_mode_check(mode: MenuPopupMode, anchor_x: f32, main_pos_x: i32, main_size_w: u32, popup_w_px: i32, scale: f64) -> i32 {
    match mode {
        MenuPopupMode::Main => main_pos_x + main_size_w as i32 - popup_w_px - (8.0 * scale).round() as i32,
        MenuPopupMode::BookmarksOverflow => main_pos_x + (anchor_x as f64 * scale).round() as i32,
    }
}

fn clamp_popup_x_to_window(x: i32, main_pos_x: i32, main_size_w: u32, popup_w_px: i32) -> i32 {
    let min_x = main_pos_x + 4;
    let max_x = main_pos_x + main_size_w as i32 - popup_w_px - 4;
    if max_x >= min_x {
        x.clamp(min_x, max_x)
    } else {
        main_pos_x
    }
}

fn overflow_actual_max_rows(popup_height_px: u32, scale: f32, monitor_max_rows: usize) -> usize {
    let safe_scale = scale.max(0.5);
    let logical_h = popup_height_px as f32 / safe_scale;
    let usable = (logical_h
        - chrome_menu::OVERFLOW_HEADER_H
        - chrome_menu::OVERFLOW_FOOTER_H
        - 11.0)
        .max(chrome_menu::OVERFLOW_ROW_H);
    // Tamsayı pencere yüksekliği yuvarlamasında (1.2x/1.25x/1.5x) son satırı kaybetmemek için 1 px tolerans.
    (((usable + 1.0) / chrome_menu::OVERFLOW_ROW_H).floor() as usize)
        .clamp(1, monitor_max_rows.max(1))
}

fn validate_bookmark_ipc_precondition(
    action: &str,
    is_active_tab: bool,
    authorized_source: bool,
    expected_rev: Option<u64>,
    current_rev: u64,
    preview_tab_id: Option<u32>,
    tab_id: u32,
) -> Result<(), &'static str> {
    if !authorized_source || !is_active_tab {
        return Err("Yer imi işlemi yalnızca etkin yer imleri sekmesinden yapılabilir.");
    }
    if expected_rev != Some(current_rev) {
        return Err("Yer imi listesi değişti; lütfen sayfayı yenileyip tekrar deneyin.");
    }
    if matches!(action, "import-html-confirm" | "import-html-cancel")
        && preview_tab_id != Some(tab_id)
    {
        return Err("Bu sekmeye ait etkin bir HTML içe aktarma önizlemesi yok.");
    }
    Ok(())
}

pub fn allow_internal_navigation(tab_url: Option<&str>, target: &str) -> bool {
    let target = target.trim();
    if is_download_page_action(target) {
        return tab_url.is_some_and(|url| navbar::internal_page_matches(url, "about:downloads"));
    }
    if target.starts_with("about:bookmark-") {
        return tab_url.is_some_and(|url| navbar::internal_page_matches(url, "about:bookmarks"));
    }
    if target.starts_with("about:action/toggle-toolbar-pin/")
        || target == "about:action/reset-toolbar-pins"
        || target == "about:action/toggle-ctrl-tab-mru"
    {
        return tab_url.is_some_and(|url| navbar::internal_page_matches(url, "about:settings"));
    }
    if target.starts_with("about:sync-") && tab_url != Some("about:sync") {
        return false;
    }
    if !target.starts_with("about:") || target == "about:blank" {
        return false;
    }
    matches!(tab_url, Some(current) if current.starts_with("about:") && current != "about:blank")
}

/// `internal-nav` IPC mesajları için katı kaynak + aktif sekme doğrulaması.
/// `file://` kökenini ve harici sekmeler içindeki `about:blank`/`data:` iframe'lerini engeller.
pub fn is_authorized_internal_nav_ipc(
    source_url: &str,
    tab_url: Option<&str>,
    target: &str,
) -> bool {
    let trimmed = source_url.trim();
    is_internal_ipc_source(trimmed)
        && !trimmed.starts_with("file://")
        && allow_internal_navigation(tab_url, target)
}

pub fn parse_shortcut_action(action: &str) -> Option<&'static str> {
    match action {
        "incognito-tab" => Some("incognito-tab"),
        "focus-url" => Some("focus-url"),
        "new-tab" => Some("new-tab"),
        "reopen-tab" => Some("reopen-tab"),
        "close-tab" => Some("close-tab"),
        "bookmark" => Some("bookmark"),
        "toggle-bookmarks-bar" => Some("toggle-bookmarks-bar"),
        "history" => Some("history"),
        "devtools" => Some("devtools"),
        "find" => Some("find"),
        "reload" => Some("reload"),
        "next-tab" => Some("next-tab"),
        "prev-tab" => Some("prev-tab"),
        "ctrl-tab-commit" => Some("ctrl-tab-commit"),
        "prev-active-tab" => Some("prev-active-tab"),
        "tab-1" => Some("tab-1"),
        "tab-2" => Some("tab-2"),
        "tab-3" => Some("tab-3"),
        "tab-4" => Some("tab-4"),
        "tab-5" => Some("tab-5"),
        "tab-6" => Some("tab-6"),
        "tab-7" => Some("tab-7"),
        "tab-8" => Some("tab-8"),
        "tab-9" => Some("tab-9"),
        "back" => Some("back"),
        "forward" => Some("forward"),
        "lock-vault" => Some("lock-vault"),
        "fullscreen" => Some("fullscreen"),
        "menu" => Some("menu"),
        "exit-fullscreen" => Some("exit-fullscreen"),
        "move-tab-left" => Some("move-tab-left"),
        "move-tab-right" => Some("move-tab-right"),
        "command-palette" => Some("command-palette"),
        "tab-search" => Some("tab-search"),
        "toolbar-focus" => Some("toolbar-focus"),
        "home" => Some("home"),
        "downloads" => Some("downloads"),
        "settings" => Some("settings"),
        "toggle-vertical-tabs" => Some("toggle-vertical-tabs"),
        "toggle-split-view" => Some("toggle-split-view"),
        "toggle-media" => Some("toggle-media"),
        _ => None,
    }
}

// Both manual deletion and automatic sweeps must reconcile with the live store.
// A failed read returns no snapshot, so the caller keeps its last known state.
fn verify_cookie_deletions(
    mut read: impl FnMut() -> Option<Vec<wry::cookie::Cookie<'static>>>,
    mut matches: impl FnMut(&wry::cookie::Cookie<'_>) -> bool,
    mut delete: impl FnMut(&wry::cookie::Cookie<'_>) -> bool,
) -> Result<(Vec<CookieItem>, usize, usize), &'static str> {
    const READ_ERROR: &str = "Çerez deposu okunamadı. Silme işlemi doğrulanamadı.";
    let describe = |c: &wry::cookie::Cookie<'_>| CookieItem {
        name: c.name().into(),
        domain: c.domain().unwrap_or_default().into(),
        path: c.path().unwrap_or("/").into(),
        value: String::new(),
        created_at: 0,
        expires_at: None,
    };
    let before = read().ok_or(READ_ERROR)?;
    let mut attempted = Vec::new();
    let mut count = 0;
    for cookie in &before {
        if matches(cookie) {
            count += 1;
            if delete(cookie) {
                attempted.push(describe(cookie));
            }
        }
    }
    let after = if count == 0 { before } else { read().ok_or(READ_ERROR)? };
    let remaining: Vec<_> = after.iter().map(describe).collect();
    let removed = crate::cookies::verified_removals(&attempted, &remaining);
    Ok((remaining, removed, count - removed))
}

fn apply_cookie_sweep_prepared<T, M, D>(
    raw_cookies: Vec<T>,
    sweep: &mut crate::cookies::PreparedCookieSweep,
    meta_fn: M,
    mut delete_fn: D,
) -> (Vec<CookieItem>, usize, usize)
where
    M: Fn(&T) -> (String, String, String),
    D: FnMut(&T) -> Result<(), String>,
{
    let mut purged = 0usize;
    let mut failed = 0usize;
    let mut surviving = Vec::with_capacity(raw_cookies.len());

    for raw_cookie in raw_cookies {
        let (name, domain, path) = meta_fn(&raw_cookie);
        let keep = if sweep.should_purge(&name, &domain) {
            match delete_fn(&raw_cookie) {
                Ok(()) => {
                    purged += 1;
                    false
                }
                Err(err) => {
                    log::warn!("Çerez silinemedi ({name} @ {domain}): {err}");
                    failed += 1;
                    true
                }
            }
        } else {
            true
        };
        if keep {
            surviving.push(CookieItem {
                name,
                value: String::new(),
                domain,
                path,
                created_at: 0,
                expires_at: None,
            });
        }
    }

    (surviving, purged, failed)
}

/// In-memory sweep for stores where the callback result is authoritative.
/// WebView deletion requests require a second read via verify_cookie_deletions.
pub fn apply_cookie_sweep<T, M, D>(
    raw_cookies: Vec<T>,
    site_host: Option<&str>,
    policy: crate::cookies::CookiePolicyMode,
    allowlist: &[String],
    meta_fn: M,
    delete_fn: D,
) -> (Vec<CookieItem>, usize, usize)
where
    M: Fn(&T) -> (String, String, String),
    D: FnMut(&T) -> Result<(), String>,
{
    let mut sweep = crate::cookies::PreparedCookieSweep::new(policy, site_host, allowlist);
    apply_cookie_sweep_prepared(raw_cookies, &mut sweep, meta_fn, delete_fn)
}

pub fn build_tab_init_script(
    adblock_enabled: bool,
    cookie_policy: crate::cookies::CookiePolicyMode,
) -> String {
    let mut parts: Vec<String> = vec![
        password_capture_script().to_string(),
        shortcut_forwarder_script().to_string(),
        crate::media_controls::media_controls_script().to_string(),
    ];
    #[cfg(windows)]
    parts.push(include_str!("extension_store.js").to_owned());
    if adblock_enabled {
        parts.push(crate::adblock::cosmetic_adblock_script().to_string());
    }
    let block_js_cookies = cookie_policy != crate::cookies::CookiePolicyMode::AllowAll;
    if adblock_enabled || block_js_cookies {
        parts.push(crate::tracker_guard::tracker_guard_script(block_js_cookies));
    }
    parts.join("\n")
}

fn shortcut_forwarder_script() -> &'static str {
    r#"
(function () {
  if (window.__oxiShortcutForwarderInstalled) return;
  window.__oxiShortcutForwarderInstalled = true;
  function isEditable(el) {
    if (!el) return false;
    var tag = (el.tagName || '').toUpperCase();
    return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || !!el.isContentEditable;
  }
  function notifyFocus() {
    try {
      window.ipc.postMessage(JSON.stringify({ kind: 'webview-focus' }));
    } catch (_) {}
  }
  document.addEventListener('focusin', notifyFocus, true);
  document.addEventListener('pointerdown', notifyFocus, true);
  function syncHtmlFullscreen() {
    if (window.top !== window) return;
    var active = !!(document.fullscreenElement || document.webkitFullscreenElement);
    try {
      window.ipc.postMessage(JSON.stringify({ kind: 'html-fullscreen', fullscreen: active }));
    } catch (_) {}
  }
  document.addEventListener('fullscreenchange', syncHtmlFullscreen, true);
  document.addEventListener('webkitfullscreenchange', syncHtmlFullscreen, true);
  function reportFavicon() {
    if (window.top !== window) return;
    if (!location.href || location.href.indexOf('https://') !== 0) return;
    var link = document.querySelector('link[rel~="icon"], link[rel="shortcut icon"]');
    var raw = link ? link.getAttribute('href') : '/favicon.ico';
    try {
      var resolved = new URL(raw, location.href).href;
      if (resolved.indexOf('https://') === 0) {
        window.ipc.postMessage(JSON.stringify({ kind: 'favicon', url: resolved }));
      }
    } catch (_) {}
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', reportFavicon, { once: true });
  } else {
    reportFavicon();
  }
  window.addEventListener('load', reportFavicon, { once: true });
  var domAudioEnabled = true;
  var lastAudible = false;
  var audioSyncQueued = false;
  var mediaObserver = null;
  function isElementAudible(el) {
    if (!el || el.paused || el.ended) return false;
    var browserMuted = document.__oxiMutedMedia && document.__oxiMutedMedia.has(el);
    return (!el.muted || browserMuted) && el.volume > 0;
  }
  function hasAudibleMedia(root) {
    if (!root || !root.querySelectorAll) return false;
    var els = root.querySelectorAll('audio, video');
    for (var i = 0; i < els.length; i++) {
      if (isElementAudible(els[i])) return true;
    }
    return false;
  }
  function postAudio(audible) {
    try {
      window.ipc.postMessage(JSON.stringify({ kind: 'media-audio', audible: audible }));
    } catch (_) {}
  }
  function stopAudioCheck() {
    if (mediaObserver) mediaObserver.disconnect();
  }
  function syncMediaAudio() {
    audioSyncQueued = false;
    if (!domAudioEnabled) {
      stopAudioCheck();
      return;
    }
    var audible = hasAudibleMedia(document);
    if (audible !== lastAudible) {
      lastAudible = audible;
      if (audible) {
        if (mediaObserver) mediaObserver.observe(document, { childList: true, subtree: true });
      } else {
        stopAudioCheck();
      }
      postAudio(audible);
    }
  }
  function scheduleAudioSync() {
    if (!domAudioEnabled || audioSyncQueued) return;
    audioSyncQueued = true;
    setTimeout(syncMediaAudio, 100);
  }
  window.__oxiSetDomAudioEnabled = function (enabled) {
    domAudioEnabled = !!enabled;
    if (!domAudioEnabled) {
      audioSyncQueued = false;
      lastAudible = false;
      stopAudioCheck();
    } else {
      syncMediaAudio();
    }
  };
  function enforceTabMuteOn(el) {
    if (!document.__oxiTabMuted || !el || el.muted) return;
    var set = document.__oxiMutedMedia;
    if (!set) {
      set = new WeakSet();
      try {
        Object.defineProperty(document, '__oxiMutedMedia', { value: set, configurable: false, enumerable: false });
      } catch (_) {
        document.__oxiMutedMedia = set;
      }
    }
    try {
      el.muted = true;
      set.add(el);
    } catch (_) {}
  }
  document.addEventListener('play', function (e) {
    enforceTabMuteOn(e.target);
    if (domAudioEnabled) syncMediaAudio();
  }, true);
  document.addEventListener('playing', function (e) {
    enforceTabMuteOn(e.target);
    if (domAudioEnabled) syncMediaAudio();
  }, true);
  document.addEventListener('pause', syncMediaAudio, true);
  document.addEventListener('ended', syncMediaAudio, true);
  document.addEventListener('emptied', syncMediaAudio, true);
  document.addEventListener('abort', syncMediaAudio, true);
  document.addEventListener('volumechange', syncMediaAudio, true);
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', syncMediaAudio, { once: true });
  } else {
    syncMediaAudio();
  }
  window.addEventListener('load', syncMediaAudio, { once: true });
  window.addEventListener('pageshow', syncMediaAudio);
  window.addEventListener('pagehide', function () {
    stopAudioCheck();
    if (lastAudible) {
      lastAudible = false;
      postAudio(false);
    }
  });
  // play/playing capture handles dynamically added players. Only watch for
  // removal while a player is active, without walking every added subtree.
  if (typeof MutationObserver !== 'undefined') {
    mediaObserver = new MutationObserver(function (mutations) {
      if (!domAudioEnabled || !lastAudible) return;
      for (var i = 0; i < mutations.length; i++) {
        if (mutations[i].removedNodes.length) {
          scheduleAudioSync();
          return;
        }
      }
    });
  }
  document.addEventListener('keydown', function (e) {
    var altGr = e.ctrlKey && e.altKey && !e.metaKey;
    var editable = isEditable(e.target);
    if (altGr) {
      return;
    }
    var primary = e.ctrlKey || e.metaKey;
    var k = (e.key || '').toLowerCase();
    var action = null;
    if (primary && e.shiftKey && k === 'n') {
      action = 'incognito-tab';
    } else if (primary && e.shiftKey && k === 't') {
      action = 'reopen-tab';
    } else if (primary && e.shiftKey && k === 'b') {
      action = 'toggle-bookmarks-bar';
    } else if (primary && e.shiftKey && k === 'l') {
      action = 'lock-vault';
    } else if (primary && !e.altKey && k === 'k') {
      action = e.shiftKey ? 'tab-search' : 'command-palette';
    } else if (!primary && !e.altKey && e.key === 'F6') {
      action = 'toolbar-focus';
    } else if (primary && !e.altKey && !e.shiftKey && k === 'j') {
      action = 'downloads';
    } else if (primary && !e.altKey && !e.shiftKey && k === ',') {
      action = 'settings';
    } else if (primary && e.shiftKey && !e.altKey && k === 'v') {
      action = 'toggle-vertical-tabs';
    } else if (primary && e.shiftKey && !e.altKey && k === 's') {
      action = 'toggle-split-view';
    } else if (primary && e.shiftKey && !e.altKey && k === 'm') {
      action = 'toggle-media';
    } else if (primary && !e.shiftKey && !e.altKey && k === 'l') {
      action = 'focus-url';
    } else if (primary && !e.shiftKey && !e.altKey && k === 't') {
      action = 'new-tab';
    } else if (primary && !e.shiftKey && !e.altKey && k === 'w') {
      action = 'close-tab';
    } else if (primary && !e.shiftKey && !e.altKey && k === 'd') {
      action = 'bookmark';
    } else if (primary && !e.shiftKey && !e.altKey && (k === 'h' || (k === 'y' && !editable))) {
      action = 'history';
    } else if (e.altKey && !primary && e.key === 'Home') {
      action = 'home';
    } else if (e.key === 'F10') {
      action = 'menu';
    } else if (e.key === 'F11') {
      action = 'fullscreen';
    } else if (e.key === 'Escape' && !e.ctrlKey && !e.altKey && !e.metaKey) {
      window.__oxiCtrlTabPending = false;
      // WebView modal'larını bozmamak için preventDefault() çağrılmaz.
      try {
        window.ipc.postMessage(JSON.stringify({ kind: 'shortcut', action: 'exit-fullscreen' }));
      } catch (_) {}
      return;
    } else if (primary && e.shiftKey && e.key === 'PageUp') {
      action = 'move-tab-left';
    } else if (primary && e.shiftKey && e.key === 'PageDown') {
      action = 'move-tab-right';
    } else if (e.key === 'F12') {
      action = 'devtools';
    } else if (primary && !e.shiftKey && !e.altKey && k === 'f') {
      action = 'find';
    } else if (primary && !e.shiftKey && !e.altKey && k === 'r') {
      action = 'reload';
    } else if (primary && e.shiftKey && !e.altKey && k === 'tab') {
      window.__oxiCtrlTabPending = true;
      action = 'prev-tab';
    } else if (primary && !e.altKey && k === 'tab') {
      window.__oxiCtrlTabPending = true;
      action = 'next-tab';
    } else if (primary && !e.shiftKey && !e.altKey && k >= '1' && k <= '9') {
      action = 'tab-' + k;
    } else if (!editable && (e.altKey || e.ctrlKey) && e.key === 'ArrowLeft') {
      action = 'back';
    } else if (!editable && (e.altKey || e.ctrlKey) && e.key === 'ArrowRight') {
      action = 'forward';
    }
    if (action) {
      e.preventDefault();
      try {
        window.ipc.postMessage(JSON.stringify({ kind: 'shortcut', action: action }));
      } catch (_) {}
    }
  }, true);
  document.addEventListener('keyup', function (e) {
    if (window.__oxiCtrlTabPending && (e.key === 'Control' || e.key === 'Meta')) {
      window.__oxiCtrlTabPending = false;
      try {
        window.ipc.postMessage(JSON.stringify({ kind: 'shortcut', action: 'ctrl-tab-commit' }));
      } catch (_) {}
    }
  }, true);
  window.addEventListener('blur', function () {
    window.__oxiCtrlTabPending = false;
  });
})();
"#
}

fn password_capture_script() -> &'static str {
    r#"
(function () {
  if (window.__oxiPasswordCaptureInstalled) return;
  window.__oxiPasswordCaptureInstalled = true;
  function bestUsername(form, passwordInput) {
    var inputs = Array.prototype.slice.call(form.querySelectorAll('input'));
    var candidates = inputs.filter(function (input) {
      var type = (input.getAttribute('type') || 'text').toLowerCase();
      return input !== passwordInput && (type === 'text' || type === 'email' || type === 'tel' || type === 'username' || type === '');
    });
    var beforePassword = candidates.filter(function (input) {
      return inputs.indexOf(input) < inputs.indexOf(passwordInput);
    });
    var selected = beforePassword.pop() || candidates[0];
    return selected ? selected.value : '';
  }
  document.addEventListener('submit', function (event) {
    var form = event.target;
    if (!form || !form.querySelector) return;
    var passwordInput = form.querySelector('input[type="password"]');
    if (!passwordInput || !passwordInput.value) return;
    var username = bestUsername(form, passwordInput);
    if (!username) return;
    try {
      window.ipc.postMessage(JSON.stringify({
        kind: 'password-submit',
        url: window.location.href,
        username: username,
        password: passwordInput.value
      }));
    } catch (_) {}
  }, true);
})();
"#
}

pub fn password_autofill_script(username: &str, password: &str) -> String {
    format!(
        r#"
(function () {{
  var username = {username};
  var password = {password};
  function fill() {{
    var passwordInput = document.querySelector('input[type="password"]');
    if (!passwordInput || passwordInput.value) return;
    var inputs = Array.prototype.slice.call(document.querySelectorAll('input'));
    var candidates = inputs.filter(function (input) {{
      var type = (input.getAttribute('type') || 'text').toLowerCase();
      return input !== passwordInput && (type === 'text' || type === 'email' || type === 'tel' || type === 'username' || type === '');
    }});
    var beforePassword = candidates.filter(function (input) {{
      return inputs.indexOf(input) < inputs.indexOf(passwordInput);
    }});
    function setNativeValue(el, value) {{
      var descriptor = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value');
      if (descriptor && descriptor.set) {{
        descriptor.set.call(el, value);
      }} else {{
        el.value = value;
      }}
      el.dispatchEvent(new Event('input', {{ bubbles: true }}));
      el.dispatchEvent(new Event('change', {{ bubbles: true }}));
    }}
    var userInput = beforePassword.pop() || candidates[0];
    if (userInput && !userInput.value) {{
      setNativeValue(userInput, username);
    }}
    setNativeValue(passwordInput, password);
  }}
  if (document.readyState === 'loading') {{
    document.addEventListener('DOMContentLoaded', fill, {{ once: true }});
  }} else {{
    fill();
  }}
}})();
"#,
        username = js_string(username),
        password = js_string(password)
    )
}

#[derive(Clone, Copy, PartialEq)]
struct PageRenderKey {
    layout_revision: u64,
    width: u32,
    page_height: u32,
    render_height: u32,
    background: Color,
}

#[derive(Default)]
struct PageRenderCache {
    entry: Option<(PageRenderKey, Arc<Pixmap>)>,
}

enum PageFrame {
    Empty,
    Cached(Arc<Pixmap>),
    Draw(PageRenderKey, Vec<crate::render::DisplayCommand>),
}

impl PageRenderCache {
    fn prepare(
        &self,
        browser: &Browser,
        width: u32,
        page_height: u32,
        background: Color,
    ) -> PageFrame {
        let Some(root) = &browser.layout_result else {
            return PageFrame::Empty;
        };
        // Scroll only changes which rows are copied, not the page pixels.
        let key = PageRenderKey {
            layout_revision: browser.layout_revision,
            width,
            page_height,
            render_height: (page_height as f32 + browser.max_scroll_offset())
                .ceil()
                .max(1.0) as u32,
            background,
        };
        if let Some((cached, pixmap)) = &self.entry {
            if *cached == key {
                return PageFrame::Cached(Arc::clone(pixmap));
            }
        }
        let mut commands = Vec::new();
        crate::render::build_display_list(root, &mut commands);
        PageFrame::Draw(key, commands)
    }

    fn rasterize(&mut self, frame: PageFrame) -> Option<Arc<Pixmap>> {
        match frame {
            PageFrame::Empty => {
                self.entry = None;
                None
            }
            PageFrame::Cached(pixmap) => Some(pixmap),
            PageFrame::Draw(key, commands) => {
                // Release the old full-page allocation before creating its replacement.
                self.entry = None;
                let pixmap = Arc::new(crate::render::render_to_pixmap_with_background(
                    &commands,
                    key.width,
                    key.render_height,
                    key.background,
                ));
                self.entry = Some((key, Arc::clone(&pixmap)));
                Some(pixmap)
            }
        }
    }
}

fn blit_scrolled(
    dest: &mut Pixmap,
    src: &Pixmap,
    x: u32,
    y: u32,
    scroll_offset: f32,
    _max_scroll: f32,
) {
    if x >= dest.width() || y >= dest.height() {
        return;
    }

    let src_start_row = scroll_offset as u32;
    if src_start_row >= src.height() {
        return; // Scrolled past end of content
    }

    let copy_height = src
        .height()
        .saturating_sub(src_start_row)
        .min(dest.height().saturating_sub(y)) as usize;
    let copy_width = src.width().min(dest.width().saturating_sub(x)) as usize;

    if copy_height == 0 || copy_width == 0 {
        return;
    }

    let dest_stride = dest.width() as usize * 4;
    let src_stride = src.width() as usize * 4;
    let dest_x = x as usize * 4;
    let dest_y = y as usize;
    let bytes = copy_width * 4;
    let src_data = src.data();
    let dest_data = dest.data_mut();

    for row in 0..copy_height {
        let src_row = src_start_row as usize + row;
        if src_row >= src.height() as usize {
            break;
        }
        let src_start = src_row * src_stride;
        let dest_start = (dest_y + row) * dest_stride + dest_x;
        let src_end = (src_start + bytes).min(src_data.len());
        let dest_end = (dest_start + bytes).min(dest_data.len());
        let copy_len = (src_end - src_start).min(dest_end - dest_start);
        if copy_len > 0 {
            dest_data[dest_start..dest_start + copy_len]
                .copy_from_slice(&src_data[src_start..src_start + copy_len]);
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_noactivate_ex_style(window: &Window) {
    if let Some(raw_hwnd) = crate::win_focus::raw_hwnd_isize(window) {
        #[link(name = "user32")]
        extern "system" {
            fn GetWindowLongPtrW(hwnd: *mut core::ffi::c_void, index: i32) -> isize;
            fn SetWindowLongPtrW(
                hwnd: *mut core::ffi::c_void,
                index: i32,
                new_long: isize,
            ) -> isize;
        }
        const GWL_EXSTYLE: i32 = -20;
        const WS_EX_NOACTIVATE: isize = 0x0800_0000;
        let hwnd = raw_hwnd as *mut core::ffi::c_void;
        unsafe {
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style | WS_EX_NOACTIVATE);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_noactivate_ex_style(_window: &Window) {}

fn favicon_request_allowed(
    tab: Option<&crate::browser::Tab>,
    is_active: bool,
    source_url: &str,
    favicon_url: &str,
) -> Option<String> {
    if !is_active
        || !source_url.trim().to_ascii_lowercase().starts_with("https://")
        || !favicon_cache::is_safe_favicon_url(favicon_url)
    {
        return None;
    }
    let tab = tab?;
    if tab.incognito || !same_http_origin(source_url, &tab.url) {
        return None;
    }
    url::Url::parse(&tab.url)
        .ok()
        .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
}

fn should_store_favicon_result(tab: Option<&crate::browser::Tab>, host: &str) -> bool {
    let Some(tab) = tab else {
        return false;
    };
    if tab.incognito {
        return false;
    }
    url::Url::parse(&tab.url)
        .ok()
        .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
        .as_deref()
        == Some(host)
}

fn clear_tab_runtime_state(
    tab_id: u32,
    webview_states: &mut HashMap<u32, WebViewAppliedState>,
    tab_last_active: &mut HashMap<u32, Instant>,
    last_autofill_keys: &mut HashMap<u32, String>,
    pending_media_audio: &Arc<Mutex<Vec<(u32, bool, bool)>>>,
    pending_audio_resync: &Arc<Mutex<HashSet<u32>>>,
    pending_cookie_sweeps: &Arc<Mutex<HashSet<u32>>>,
    pending_favicon_requests: &Arc<Mutex<Vec<(u32, String, String)>>>,
) {
    webview_states.remove(&tab_id);
    tab_last_active.remove(&tab_id);
    last_autofill_keys.remove(&tab_id);
    if let Ok(mut q) = pending_media_audio.lock() {
        q.retain(|&(id, _, _)| id != tab_id);
    }
    if let Ok(mut q) = pending_audio_resync.lock() {
        q.remove(&tab_id);
    }
    if let Ok(mut q) = pending_cookie_sweeps.lock() {
        q.remove(&tab_id);
    }
    if let Ok(mut q) = pending_favicon_requests.lock() {
        q.retain(|&(id, _, _)| id != tab_id);
    }
}

#[allow(clippy::too_many_arguments)]
fn clear_tabs_runtime_state(
    tab_ids: &HashSet<u32>,
    webview_states: &mut HashMap<u32, WebViewAppliedState>,
    tab_last_active: &mut HashMap<u32, Instant>,
    last_autofill_keys: &mut HashMap<u32, String>,
    pending_media_audio: &Arc<Mutex<Vec<(u32, bool, bool)>>>,
    pending_audio_resync: &Arc<Mutex<HashSet<u32>>>,
    pending_cookie_sweeps: &Arc<Mutex<HashSet<u32>>>,
    pending_favicon_requests: &Arc<Mutex<Vec<(u32, String, String)>>>,
) {
    if tab_ids.is_empty() {
        return;
    }
    for id in tab_ids {
        webview_states.remove(id);
        tab_last_active.remove(id);
        last_autofill_keys.remove(id);
    }
    if let Ok(mut q) = pending_media_audio.lock() {
        q.retain(|&(id, _, _)| !tab_ids.contains(&id));
    }
    if let Ok(mut q) = pending_audio_resync.lock() {
        q.retain(|id| !tab_ids.contains(id));
    }
    if let Ok(mut q) = pending_cookie_sweeps.lock() {
        q.retain(|id| !tab_ids.contains(id));
    }
    if let Ok(mut q) = pending_favicon_requests.lock() {
        q.retain(|(id, _, _)| !tab_ids.contains(id));
    }
}

/// Tek bir süpürme turunda ortak normal çerez deposunu en fazla bir kez seçer;
/// global ayar değişimi ile tek profil isteklerini ayırır ve gizli sekmeleri birleştirmez.
fn plan_cookie_sweep_targets(
    queued_tab_ids: &[u32],
    live_tab_ids: &[u32],
    pending_global_force: bool,
    pending_normal_force: bool,
    pending_incognito_force: &[u32],
    mut is_incognito: impl FnMut(u32) -> bool,
) -> Vec<(u32, bool)> {
    let live_set: HashSet<u32> = live_tab_ids.iter().copied().collect();
    let mut targets = Vec::new();
    let mut normal_swept = false;
    let mut incognito_swept = HashSet::new();

    if pending_global_force || pending_normal_force {
        for &tab_id in live_tab_ids {
            if !is_incognito(tab_id) {
                normal_swept = true;
                targets.push((tab_id, true));
                break;
            }
        }
    }

    if pending_global_force {
        for &tab_id in live_tab_ids {
            if is_incognito(tab_id) && incognito_swept.insert(tab_id) {
                targets.push((tab_id, true));
            }
        }
    } else {
        for &tab_id in pending_incognito_force {
            if live_set.contains(&tab_id)
                && is_incognito(tab_id)
                && incognito_swept.insert(tab_id)
            {
                targets.push((tab_id, true));
            }
        }
    }

    for &tab_id in queued_tab_ids {
        if !live_set.contains(&tab_id) {
            continue;
        }
        if is_incognito(tab_id) {
            if incognito_swept.insert(tab_id) {
                targets.push((tab_id, false));
            }
        } else if !normal_swept {
            normal_swept = true;
            targets.push((tab_id, false));
        }
    }

    targets
}

fn vertical_tabs_target_width(enabled: bool) -> f32 {
    if enabled {
        VERTICAL_SIDEBAR_WIDTH
    } else {
        0.0
    }
}

fn horizontal_tab_layout(
    tab_count: usize,
    active_idx: usize,
    logical_width: f32,
    first_index: usize,
    ensure_active_visible: bool,
) -> tab_drag::TabStripLayout {
    tab_drag::compute_tab_strip_layout(
        tab_count,
        logical_width,
        CAPTION_AREA_WIDTH + 44.0,
        first_index,
        active_idx,
        ensure_active_visible,
    )
}

fn horizontal_a11y_tab_bounds(
    idx: usize,
    slot: Option<&tab_drag::TabSlot>,
    tab_layout: &tab_drag::TabStripLayout,
) -> (f64, f64, f64, f64) {
    if let Some(slot) = slot {
        (slot.x as f64, slot.y as f64, slot.w as f64, slot.h as f64)
    } else if idx < tab_layout.first_index {
        (
            tab_layout.viewport_left as f64,
            tab_drag::TAB_Y as f64,
            0.0,
            tab_drag::TAB_HEIGHT as f64,
        )
    } else if idx >= tab_layout.first_index.saturating_add(tab_layout.visible_count) {
        (
            tab_layout.viewport_right as f64,
            tab_drag::TAB_Y as f64,
            0.0,
            tab_drag::TAB_HEIGHT as f64,
        )
    } else {
        (
            tab_layout.viewport_left as f64,
            tab_drag::TAB_Y as f64,
            0.0,
            tab_drag::TAB_HEIGHT as f64,
        )
    }
}

trait TabMeta {
    fn tab_id(&self) -> u32;
    fn tab_title(&self) -> &str;
    fn tab_incognito(&self) -> bool;
}

impl TabMeta for TabInfo {
    fn tab_id(&self) -> u32 {
        self.id
    }

    fn tab_title(&self) -> &str {
        &self.title
    }

    fn tab_incognito(&self) -> bool {
        self.incognito
    }
}

impl TabMeta for crate::browser::Tab {
    fn tab_id(&self) -> u32 {
        self.id
    }

    fn tab_title(&self) -> &str {
        display_tab_title(&self.title)
    }

    fn tab_incognito(&self) -> bool {
        self.incognito
    }
}

fn a11y_effective_tab_title<T: TabMeta>(tab: &T) -> &str {
    if tab.tab_incognito() {
        "Gizli sekme"
    } else {
        tab.tab_title()
    }
}

fn a11y_tabs_match_horizontal<T: TabMeta>(
    existing: &[crate::a11y::A11yTabSnapshot],
    tabs: &[T],
    active_tab_index: usize,
    tab_layout: &tab_drag::TabStripLayout,
) -> bool {
    if existing.len() != tabs.len() {
        return false;
    }
    let mut slot_cursor = 0_usize;
    for (idx, (prev, tab)) in existing.iter().zip(tabs.iter()).enumerate() {
        while slot_cursor < tab_layout.slots.len() && tab_layout.slots[slot_cursor].index < idx {
            slot_cursor += 1;
        }
        let slot = tab_layout.slots.get(slot_cursor).filter(|s| s.index == idx);
        let bounds = horizontal_a11y_tab_bounds(idx, slot, tab_layout);
        if prev.is_group
            || prev.id != tab.tab_id()
            || prev.selected != (idx == active_tab_index)
            || prev.bounds != bounds
            || prev.title != a11y_effective_tab_title(tab)
        {
            return false;
        }
    }
    true
}

fn build_horizontal_a11y_tabs<T: TabMeta>(
    tabs: &[T],
    active_tab_index: usize,
    tab_layout: &tab_drag::TabStripLayout,
) -> Vec<crate::a11y::A11yTabSnapshot> {
    let mut out = Vec::with_capacity(tabs.len());
    let mut slot_cursor = 0_usize;
    for (idx, tab) in tabs.iter().enumerate() {
        while slot_cursor < tab_layout.slots.len() && tab_layout.slots[slot_cursor].index < idx {
            slot_cursor += 1;
        }
        let slot = tab_layout.slots.get(slot_cursor).filter(|s| s.index == idx);
        let bounds = horizontal_a11y_tab_bounds(idx, slot, tab_layout);
        out.push(crate::a11y::A11yTabSnapshot {
            id: tab.tab_id(),
            title: a11y_effective_tab_title(tab).to_string(),
            is_group: false,
            selected: idx == active_tab_index,
            bounds,
        });
    }
    out
}

fn vertical_a11y_row_bounds(
    entry_idx: usize,
    pad_x: f32,
    slot_w: f32,
    list_top: f32,
    list_bottom: f32,
    safe_scroll: f32,
) -> (f64, f64, f64, f64) {
    let row_h = crate::tab_groups::VERTICAL_TAB_HEIGHT;
    let row_y = list_top + entry_idx as f32 * row_h - safe_scroll;
    if row_y + row_h <= list_top {
        (pad_x as f64, list_top as f64, slot_w as f64, 0.0)
    } else if row_y >= list_bottom {
        (pad_x as f64, list_bottom as f64, slot_w as f64, 0.0)
    } else {
        let clamped_top = row_y.max(list_top);
        let clamped_bottom = (row_y + row_h).min(list_bottom);
        (
            pad_x as f64,
            clamped_top as f64,
            slot_w as f64,
            (clamped_bottom - clamped_top).max(0.0) as f64,
        )
    }
}

fn a11y_tabs_match_vertical_ungrouped<T: TabMeta>(
    existing: &[crate::a11y::A11yTabSnapshot],
    tabs: &[T],
    active_tab_index: usize,
    sidebar_w: f32,
    list_top: f32,
    list_bottom: f32,
    safe_scroll: f32,
) -> bool {
    if existing.len() != tabs.len() {
        return false;
    }
    let pad_x = 6.0_f32;
    let slot_w = (sidebar_w - pad_x * 2.0).max(0.0);
    for (idx, (prev, tab)) in existing.iter().zip(tabs.iter()).enumerate() {
        let bounds = vertical_a11y_row_bounds(idx, pad_x, slot_w, list_top, list_bottom, safe_scroll);
        if prev.is_group
            || prev.id != tab.tab_id()
            || prev.selected != (idx == active_tab_index)
            || prev.bounds != bounds
            || prev.title != a11y_effective_tab_title(tab)
        {
            return false;
        }
    }
    true
}

fn build_vertical_a11y_tabs_ungrouped<T: TabMeta>(
    tabs: &[T],
    active_tab_index: usize,
    sidebar_w: f32,
    list_top: f32,
    list_bottom: f32,
    safe_scroll: f32,
) -> Vec<crate::a11y::A11yTabSnapshot> {
    let pad_x = 6.0_f32;
    let slot_w = (sidebar_w - pad_x * 2.0).max(0.0);
    let mut out = Vec::with_capacity(tabs.len());
    for (idx, tab) in tabs.iter().enumerate() {
        let bounds = vertical_a11y_row_bounds(idx, pad_x, slot_w, list_top, list_bottom, safe_scroll);
        out.push(crate::a11y::A11yTabSnapshot {
            id: tab.tab_id(),
            is_group: false,
            title: a11y_effective_tab_title(tab).to_string(),
            selected: idx == active_tab_index,
            bounds,
        });
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn a11y_tabs_match_vertical<T: TabMeta>(
    existing: &[crate::a11y::A11yTabSnapshot],
    tabs: &[T],
    active_tab_index: usize,
    tab_groups: &TabGroupRegistry,
    entries: &[crate::tab_groups::SidebarEntry],
    sidebar_w: f32,
    list_top: f32,
    list_bottom: f32,
    safe_scroll: f32,
) -> bool {
    let pad_x = 6.0_f32;
    let slot_w = (sidebar_w - pad_x * 2.0).max(0.0);
    let mut existing_idx = 0_usize;
    for (entry_idx, entry) in entries.iter().enumerate() {
        let bounds = vertical_a11y_row_bounds(entry_idx, pad_x, slot_w, list_top, list_bottom, safe_scroll);
        if let Some(group) = entry.header.and_then(|id| tab_groups.group(id)) {
            let Some(prev) = existing.get(existing_idx) else {
                return false;
            };
            existing_idx += 1;
            if !prev.is_group
                || prev.id != group.id
                || prev.selected != !group.collapsed
                || prev.bounds != bounds
                || prev.title != group.title
            {
                return false;
            }
        } else if let Some(idx) = entry.index {
            if let Some(tab) = tabs.get(idx) {
                let Some(prev) = existing.get(existing_idx) else {
                    return false;
                };
                existing_idx += 1;
                if prev.is_group
                    || prev.id != tab.tab_id()
                    || prev.selected != (idx == active_tab_index)
                    || prev.bounds != bounds
                    || prev.title != a11y_effective_tab_title(tab)
                {
                    return false;
                }
            }
        }
    }
    existing_idx == existing.len()
}

#[allow(clippy::too_many_arguments)]
fn build_vertical_a11y_tabs_from_entries<T: TabMeta>(
    tabs: &[T],
    active_tab_index: usize,
    tab_groups: &TabGroupRegistry,
    entries: &[crate::tab_groups::SidebarEntry],
    sidebar_w: f32,
    list_top: f32,
    list_bottom: f32,
    safe_scroll: f32,
) -> Vec<crate::a11y::A11yTabSnapshot> {
    let pad_x = 6.0_f32;
    let slot_w = (sidebar_w - pad_x * 2.0).max(0.0);
    let mut out = Vec::with_capacity(entries.len());
    for (entry_idx, entry) in entries.iter().enumerate() {
        let bounds = vertical_a11y_row_bounds(entry_idx, pad_x, slot_w, list_top, list_bottom, safe_scroll);
        if let Some(group) = entry.header.and_then(|id| tab_groups.group(id)) {
            out.push(crate::a11y::A11yTabSnapshot {
                id: group.id,
                is_group: true,
                title: group.title.clone(),
                selected: !group.collapsed,
                bounds,
            });
        } else if let Some(idx) = entry.index {
            if let Some(tab) = tabs.get(idx) {
                out.push(crate::a11y::A11yTabSnapshot {
                    id: tab.tab_id(),
                    is_group: false,
                    title: a11y_effective_tab_title(tab).to_string(),
                    selected: idx == active_tab_index,
                    bounds,
                });
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn prepare_a11y_tabs_update(
    a11y_snapshot: &Arc<Mutex<crate::a11y::ChromeA11yState>>,
    tabs: &[crate::browser::Tab],
    active_tab_index: usize,
    vertical_tabs: bool,
    tab_groups: &TabGroupRegistry,
    tab_ids: Option<&[u32]>,
    active_tab_id: Option<u32>,
    tab_layout: &tab_drag::TabStripLayout,
    sidebar_w: f32,
    top_chrome: f32,
    logical_height: f32,
    sidebar_scroll_y: f32,
) -> Option<Vec<crate::a11y::A11yTabSnapshot>> {
    let list_top = top_chrome + 42.0;
    let list_bottom = logical_height.max(list_top);
    let content_h = (list_bottom - list_top).max(0.0);
    let vertical_grouped = vertical_tabs && !tab_groups.groups().is_empty();
    let owned_ids;
    let entries = if vertical_grouped {
        let ids = match tab_ids {
            Some(ids) => ids,
            None => {
                owned_ids = tabs.iter().map(|t| t.id).collect::<Vec<_>>();
                &owned_ids
            }
        };
        Some(tab_groups.sidebar_entries(ids, active_tab_id))
    } else {
        None
    };
    let safe_scroll = if vertical_tabs {
        match &entries {
            Some(entries) => TabGroupRegistry::resolve_sidebar_scroll(
                entries,
                active_tab_id,
                content_h,
                sidebar_scroll_y,
                false,
            ),
            None => {
                let max_scroll =
                    (tabs.len() as f32 * crate::tab_groups::VERTICAL_TAB_HEIGHT - content_h).max(0.0);
                let s = if sidebar_scroll_y.is_finite() {
                    sidebar_scroll_y
                } else {
                    0.0
                };
                s.clamp(0.0, max_scroll)
            }
        }
    } else {
        0.0
    };

    let unchanged = {
        let guard = a11y_snapshot.lock().unwrap_or_else(|p| p.into_inner());
        let existing = &guard.snapshot.tabs;
        if vertical_tabs {
            match &entries {
                Some(entries) => a11y_tabs_match_vertical(
                    existing,
                    tabs,
                    active_tab_index,
                    tab_groups,
                    entries,
                    sidebar_w,
                    list_top,
                    list_bottom,
                    safe_scroll,
                ),
                None => a11y_tabs_match_vertical_ungrouped(
                    existing,
                    tabs,
                    active_tab_index,
                    sidebar_w,
                    list_top,
                    list_bottom,
                    safe_scroll,
                ),
            }
        } else {
            a11y_tabs_match_horizontal(existing, tabs, active_tab_index, tab_layout)
        }
    };
    if unchanged {
        return None;
    }
    Some(if vertical_tabs {
        match &entries {
            Some(entries) => build_vertical_a11y_tabs_from_entries(
                tabs,
                active_tab_index,
                tab_groups,
                entries,
                sidebar_w,
                list_top,
                list_bottom,
                safe_scroll,
            ),
            None => build_vertical_a11y_tabs_ungrouped(
                tabs,
                active_tab_index,
                sidebar_w,
                list_top,
                list_bottom,
                safe_scroll,
            ),
        }
    } else {
        build_horizontal_a11y_tabs(tabs, active_tab_index, tab_layout)
    })
}

#[cfg(test)]
fn build_vertical_a11y_tabs(
    tabs: &[TabInfo],
    active_tab_index: usize,
    tab_groups: &TabGroupRegistry,
    sidebar_w: f32,
    top_chrome: f32,
    logical_height: f32,
    scroll_y: f32,
) -> Vec<crate::a11y::A11yTabSnapshot> {
    let ids: Vec<u32> = tabs.iter().map(|t| t.id).collect();
    let active_id = ids.get(active_tab_index).copied();
    let entries = tab_groups.sidebar_entries(&ids, active_id);
    let list_top = top_chrome + 42.0;
    let list_bottom = logical_height.max(list_top);
    let content_h = (list_bottom - list_top).max(0.0);
    let safe_scroll = TabGroupRegistry::resolve_sidebar_scroll(&entries, active_id, content_h, scroll_y, false);
    build_vertical_a11y_tabs_from_entries(
        tabs,
        active_tab_index,
        tab_groups,
        &entries,
        sidebar_w,
        list_top,
        list_bottom,
        safe_scroll,
    )
}

fn build_horizontal_a11y_scroll_controls(
    vertical_tabs: bool,
    tab_layout: &tab_drag::TabStripLayout,
) -> crate::a11y::A11yTabScrollControls {
    if vertical_tabs || !tab_layout.overflow {
        return crate::a11y::A11yTabScrollControls::default();
    }
    crate::a11y::A11yTabScrollControls {
        left: tab_layout
            .scroll_left_btn
            .map(|(x, y, w, h)| crate::a11y::A11yTabScrollButton {
                bounds: (x as f64, y as f64, w as f64, h as f64),
                enabled: tab_layout.can_scroll_left(),
            }),
        right: tab_layout
            .scroll_right_btn
            .map(|(x, y, w, h)| crate::a11y::A11yTabScrollButton {
                bounds: (x as f64, y as f64, w as f64, h as f64),
                enabled: tab_layout.can_scroll_right(),
            }),
    }
}

#[cfg(test)]
fn should_publish_a11y_state(
    previous: &crate::a11y::ChromeA11yState,
    next: &crate::a11y::ChromeA11yState,
) -> bool {
    previous != next
}

fn filter_pinned_close_hit(hit: Option<ChromeHit>, pinned_flags: &[bool]) -> Option<ChromeHit> {
    match hit {
        Some(ChromeHit::CloseTab(idx)) if pinned_flags.get(idx).copied().unwrap_or(false) => None,
        other => other,
    }
}

fn draw_tab_chevron(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    left: bool,
    scale: f32,
    color: Color,
) {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let dx = 2.6 * scale;
    let dy = 4.5 * scale;
    let mut pb = tiny_skia::PathBuilder::new();
    if left {
        pb.move_to(cx + dx, cy - dy);
        pb.line_to(cx - dx, cy);
        pb.line_to(cx + dx, cy + dy);
    } else {
        pb.move_to(cx - dx, cy - dy);
        pb.line_to(cx + dx, cy);
        pb.line_to(cx - dx, cy + dy);
    }
    if let Some(path) = pb.finish() {
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(color.to_tiny_skia());
        paint.anti_alias = true;
        let stroke = tiny_skia::Stroke {
            width: 1.6 * scale,
            line_cap: tiny_skia::LineCap::Round,
            line_join: tiny_skia::LineJoin::Round,
            ..tiny_skia::Stroke::default()
        };
        pixmap.stroke_path(&path, &paint, &stroke, tiny_skia::Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_chrome_shell(
    pixmap: &mut Pixmap,
    width: u32,
    chrome: &ChromeSnapshot,
    tab_layout: &tab_drag::TabStripLayout,
    tab_favicons: &[Option<Arc<Pixmap>>],
    ext_icons: &[Option<Arc<Pixmap>>],
    tab_groups: &TabGroupRegistry,
    hovered_tab_index: Option<usize>,
    hovered_close_tab: Option<usize>,
    hovered_new_tab: bool,
    hovered_mute_tab: Option<usize>,
    hovered_toolbar_btn: Option<ChromeHit>,
    hovered_link_url: &Option<String>,
    loading_phase: f32,
    close_hover_alpha: f32,
    active_drag_offset: f32,
    scale: f32,
    logical_width: f32,
    palette: &ThemePalette,
) {
    let width = width as f32;
    draw_tab_strip(
        pixmap,
        width,
        chrome,
        tab_layout,
        tab_favicons,
        tab_groups,
        hovered_tab_index,
        hovered_close_tab,
        hovered_new_tab,
        hovered_mute_tab,
        hovered_toolbar_btn,
        close_hover_alpha,
        active_drag_offset,
        scale,
        logical_width,
        palette,
    );
    draw_toolbar(pixmap, width, chrome, ext_icons, hovered_toolbar_btn, scale, logical_width, palette);
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        (CHROME_HEIGHT - 1.0) * scale,
        width,
        1.0 * scale,
        palette.toolbar_border,
    );

    if chrome.loading {
        let bar_w = (width * 0.28).max(80.0 * scale);
        let travel = width + bar_w;
        let bar_x = (loading_phase * travel) - bar_w;
        let clamped_x = bar_x.max(0.0);
        let clamped_right = (bar_x + bar_w).min(width);
        let clamped_w = clamped_right - clamped_x;
        if clamped_w > 0.0 {
            crate::render::fill_solid_rect(
                pixmap,
                clamped_x,
                (CHROME_HEIGHT - 2.0) * scale,
                clamped_w,
                2.0 * scale,
                palette.accent,
            );
        }
    }

    // Show hovered link URL at bottom
    if let Some(link_url) = hovered_link_url {
        if !link_url.is_empty() {
            let label = fit_text_exact(link_url, 10.0, logical_width - 28.0);
            crate::render::draw_ui_text(
                pixmap,
                &label,
                14.0 * scale,
                (CHROME_HEIGHT - 14.0) * scale,
                width - 28.0 * scale,
                10.0 * scale,
                palette.text_muted,
                TextAlign::Left,
            );
        }
    }
}

fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let t = t.clamp(0.0, 1.0);
    (a as f32 + (b as f32 - a as f32) * t).round() as u8
}

#[allow(clippy::too_many_arguments)]
fn draw_tab_strip(
    pixmap: &mut Pixmap,
    width: f32,
    chrome: &ChromeSnapshot,
    tab_layout: &tab_drag::TabStripLayout,
    tab_favicons: &[Option<Arc<Pixmap>>],
    tab_groups: &TabGroupRegistry,
    hovered_tab_index: Option<usize>,
    hovered_close_tab: Option<usize>,
    hovered_new_tab: bool,
    hovered_mute_tab: Option<usize>,
    hovered_toolbar_btn: Option<ChromeHit>,
    close_hover_alpha: f32,
    active_drag_offset: f32,
    scale: f32,
    logical_width: f32,
    palette: &ThemePalette,
) {
    let strip_bg = palette.tab_strip_bg;
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        0.0,
        width,
        TAB_STRIP_HEIGHT * scale,
        strip_bg,
    );

    if chrome.vertical_tabs {
        let app_label = if chrome.incognito {
            "OxiBrowser — Gizli"
        } else {
            "OxiBrowser"
        };
        crate::render::draw_ui_text(
            pixmap,
            app_label,
            14.0 * scale,
            13.0 * scale,
            (logical_width - CAPTION_AREA_WIDTH - 40.0).max(80.0) * scale,
            12.0 * scale,
            palette.text_secondary,
            TextAlign::Left,
        );
    } else {
        let tab_count = chrome.tabs.len();
        let slots = &tab_layout.slots;
        let plus_logical_x = tab_layout.plus_x;

        if tab_layout.overflow {
            if let Some((lx, ly, lw, lh)) = tab_layout.scroll_left_btn {
                let enabled = tab_layout.can_scroll_left();
                if enabled && hovered_toolbar_btn == Some(ChromeHit::TabScrollLeft) {
                    fill_rounded_rect(
                        pixmap,
                        lx * scale,
                        ly * scale,
                        lw * scale,
                        lh * scale,
                        (lh * 0.5) * scale,
                        palette.btn_hover_bg,
                    );
                }
                draw_tab_chevron(
                    pixmap,
                    lx * scale,
                    ly * scale,
                    lw * scale,
                    lh * scale,
                    true,
                    scale,
                    if enabled {
                        palette.icon_default
                    } else {
                        palette.icon_muted
                    },
                );
            }
            if let Some((rx, ry, rw, rh)) = tab_layout.scroll_right_btn {
                let enabled = tab_layout.can_scroll_right();
                if enabled && hovered_toolbar_btn == Some(ChromeHit::TabScrollRight) {
                    fill_rounded_rect(
                        pixmap,
                        rx * scale,
                        ry * scale,
                        rw * scale,
                        rh * scale,
                        (rh * 0.5) * scale,
                        palette.btn_hover_bg,
                    );
                }
                draw_tab_chevron(
                    pixmap,
                    rx * scale,
                    ry * scale,
                    rw * scale,
                    rh * scale,
                    false,
                    scale,
                    if enabled {
                        palette.icon_default
                    } else {
                        palette.icon_muted
                    },
                );
            }
        }

        for slot in slots {
            let idx = slot.index;
            let Some(tab_info) = chrome.tabs.get(idx) else {
                continue;
            };
            let is_active = idx == chrome.active_tab_index;
            let is_dragging_this = is_active && active_drag_offset.abs() > 0.5;
            let draw_x_off = if is_dragging_this {
                active_drag_offset
            } else {
                0.0
            };
            let current_x = (slot.x + draw_x_off) * scale;
            let tab_y = slot.y * scale;
            let tab_w = slot.w * scale;
            let tab_h = slot.h * scale;
            let is_hovered = hovered_tab_index == Some(idx);

            if is_active {
                fill_rounded_rect_top(
                    pixmap,
                    current_x,
                    tab_y,
                    tab_w,
                    tab_h,
                    8.0 * scale,
                    if is_dragging_this {
                        palette.accent_soft
                    } else {
                        palette.active_tab_bg
                    },
                );
                if is_dragging_this {
                    stroke_rounded_rect(
                        pixmap,
                        current_x,
                        tab_y,
                        tab_w,
                        tab_h,
                        8.0 * scale,
                        1.5 * scale,
                        palette.accent,
                    );
                }
            } else if is_hovered {
                fill_rounded_rect(
                    pixmap,
                    current_x + 2.0 * scale,
                    tab_y + 2.0 * scale,
                    (tab_w - 4.0 * scale).max(20.0 * scale),
                    tab_h - 6.0 * scale,
                    8.0 * scale,
                    palette.inactive_tab_hover,
                );
            }

            // Tab group pill indicator on top edge
            if let Some(group) = tab_groups.group_for_tab(tab_info.id) {
                fill_rounded_rect(
                    pixmap,
                    current_x + 8.0 * scale,
                    tab_y + 2.0 * scale,
                    (tab_w - 16.0 * scale).max(12.0 * scale),
                    3.0 * scale,
                    1.5 * scale,
                    group.color.rgb(palette.is_dark),
                );
            }

            // Crisp vertical divider between inactive adjacent tabs
            if !is_active && idx + 1 < tab_count {
                let next_active = idx + 1 == chrome.active_tab_index;
                let next_hovered = hovered_tab_index == Some(idx + 1);
                if !is_hovered && !next_active && !next_hovered {
                    crate::render::fill_solid_rect(
                        pixmap,
                        current_x + tab_w + 0.5 * scale,
                        tab_y + 9.0 * scale,
                        1.0 * scale,
                        16.0 * scale,
                        palette.tab_divider,
                    );
                }
            }

            // Real favicon or monogram badge
            let cached_icon = tab_favicons.get(idx).and_then(|o| o.as_deref());
            favicon_cache::draw_favicon_or_monogram(
                pixmap,
                &tab_info.host,
                cached_icon,
                current_x + 9.0 * scale,
                tab_y + 9.0 * scale,
                16.0 * scale,
                tab_info.incognito,
                palette.is_dark,
            );
            if tab_info.loading {
                fill_rounded_rect(
                    pixmap,
                    current_x + 20.0 * scale,
                    tab_y + 20.0 * scale,
                    6.0 * scale,
                    6.0 * scale,
                    3.0 * scale,
                    palette.accent,
                );
            }

            let show_audio = tab_info.audible || tab_info.muted;
            let audio_reserve = if show_audio { 18.0 } else { 0.0 };

            // Tab title
            let title_max_w = (tab_w - (52.0 + audio_reserve) * scale).max(0.0);
            let tab_title = fit_text_exact(&tab_info.title, 12.0, title_max_w / scale);
            let title_color = if is_active {
                palette.text_primary
            } else {
                palette.text_secondary
            };
            crate::render::draw_ui_text(
                pixmap,
                &tab_title,
                current_x + 29.0 * scale,
                tab_y + 10.0 * scale,
                title_max_w,
                12.0 * scale,
                title_color,
                TextAlign::Left,
            );

            // Audio / mute button
            if show_audio {
                let mute_x = (slot.close_x - 18.0 + draw_x_off) * scale;
                let mute_y = slot.close_y * scale;
                let mute_hovered = hovered_mute_tab == Some(idx);
                if mute_hovered {
                    fill_rounded_rect(
                        pixmap,
                        mute_x,
                        mute_y,
                        16.0 * scale,
                        16.0 * scale,
                        8.0 * scale,
                        palette.btn_hover_bg,
                    );
                }
                icons::draw_icon(
                    pixmap,
                    if tab_info.muted { "volume_off" } else { "volume_up" },
                    mute_x + 2.0 * scale,
                    mute_y + 2.0 * scale,
                    12.0 * scale,
                    if tab_info.muted { palette.danger } else { palette.accent },
                );
            }

            // Close tab button or pinned indicator (live hover feedback)
            let close_x = (slot.close_x + draw_x_off) * scale;
            let close_y = slot.close_y * scale;
            if tab_info.pinned {
                fill_rounded_rect(
                    pixmap,
                    close_x + 5.0 * scale,
                    close_y + 5.0 * scale,
                    6.0 * scale,
                    6.0 * scale,
                    3.0 * scale,
                    palette.accent,
                );
            } else {
                let is_close_hovered = hovered_close_tab == Some(idx);
                if is_close_hovered {
                    fill_rounded_rect(
                        pixmap,
                        close_x,
                        close_y,
                        16.0 * scale,
                        16.0 * scale,
                        8.0 * scale,
                        palette.btn_hover_bg,
                    );
                }
                icons::draw_icon(
                    pixmap,
                    "close",
                    close_x + 2.0 * scale,
                    close_y + 2.0 * scale,
                    12.0 * scale,
                    if is_close_hovered {
                        palette.text_primary
                    } else {
                        palette.icon_muted
                    },
                );
            }
        }

        // New tab button (+)
        let plus_x = plus_logical_x * scale;
        let plus_y = 8.0 * scale;
        if hovered_new_tab {
            fill_rounded_rect(pixmap, plus_x, plus_y, 26.0 * scale, 26.0 * scale, 13.0 * scale, palette.btn_hover_bg);
        }
        icons::draw_icon(
            pixmap,
            "plus",
            plus_x + 6.0 * scale,
            plus_y + 6.0 * scale,
            14.0 * scale,
            palette.icon_default,
        );
    }

    // Incognito indicator
    if chrome.incognito {
        icons::draw_icon(
            pixmap,
            "incognito",
            width - (CAPTION_AREA_WIDTH + 26.0) * scale,
            11.0 * scale,
            18.0 * scale,
            palette.icon_muted,
        );
    }

    // Native Windows 11 caption controls (46x40 logical px each, flush to right edge)
    let btn_w = CAPTION_BTN_WIDTH * scale;
    let btn_h = TAB_STRIP_HEIGHT * scale;
    let cap_start_x = width - CAPTION_AREA_WIDTH * scale;
    let icon_sz = 10.0 * scale;
    let icon_y = (btn_h - icon_sz) * 0.5;
    let icon_x_off = (btn_w - icon_sz) * 0.5;

    // Minimize
    if hovered_toolbar_btn == Some(ChromeHit::WinMinimize) {
        crate::render::fill_solid_rect(
            pixmap,
            cap_start_x,
            0.0,
            btn_w,
            btn_h,
            palette.btn_hover_bg,
        );
    }
    icons::draw_icon(
        pixmap,
        "win_minimize",
        cap_start_x + icon_x_off,
        icon_y,
        icon_sz,
        palette.text_primary,
    );

    // Maximize / Restore
    let max_btn_x = cap_start_x + btn_w;
    if hovered_toolbar_btn == Some(ChromeHit::WinMaximize) {
        crate::render::fill_solid_rect(
            pixmap,
            max_btn_x,
            0.0,
            btn_w,
            btn_h,
            palette.btn_hover_bg,
        );
    }
    icons::draw_icon(
        pixmap,
        if chrome.is_maximized {
            "win_restore"
        } else {
            "win_maximize"
        },
        max_btn_x + icon_x_off,
        icon_y,
        icon_sz,
        palette.text_primary,
    );

    // Close (smooth lerped #c42b1c hover fill)
    let base_r = (strip_bg.r * 255.0).round() as u8;
    let base_g = (strip_bg.g * 255.0).round() as u8;
    let base_b = (strip_bg.b * 255.0).round() as u8;
    let fg_r = (palette.text_primary.r * 255.0).round() as u8;
    let fg_g = (palette.text_primary.g * 255.0).round() as u8;
    let fg_b = (palette.text_primary.b * 255.0).round() as u8;
    let close_btn_x = max_btn_x + btn_w;
    if close_hover_alpha > 0.005 {
        let close_bg = Color::new(
            lerp_u8(base_r, 196, close_hover_alpha),
            lerp_u8(base_g, 43, close_hover_alpha),
            lerp_u8(base_b, 28, close_hover_alpha),
            255,
        );
        crate::render::fill_solid_rect(pixmap, close_btn_x, 0.0, btn_w, btn_h, close_bg);
    }
    let close_fg = Color::new(
        lerp_u8(fg_r, 255, close_hover_alpha),
        lerp_u8(fg_g, 255, close_hover_alpha),
        lerp_u8(fg_b, 255, close_hover_alpha),
        255,
    );
    icons::draw_icon(
        pixmap,
        "win_close",
        close_btn_x + icon_x_off,
        icon_y,
        icon_sz,
        close_fg,
    );
}

fn draw_vertical_sidebar_bg(
    pixmap: &mut Pixmap,
    sidebar_w: f32,
    top_chrome: f32,
    logical_height: f32,
    scale: f32,
    palette: &ThemePalette,
) {
    let sx = 0.0;
    let sy = top_chrome * scale;
    let sw = sidebar_w * scale;
    let sh = (logical_height - top_chrome).max(0.0) * scale;
    crate::render::fill_solid_rect(pixmap, sx, sy, sw, sh, palette.tab_strip_bg);
    crate::render::fill_solid_rect(
        pixmap,
        (sidebar_w - 1.0) * scale,
        sy,
        1.0 * scale,
        sh,
        palette.toolbar_border,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_vertical_sidebar(
    pixmap: &mut Pixmap,
    chrome: &ChromeSnapshot,
    tab_favicons: &[Option<Arc<Pixmap>>],
    tab_groups: &TabGroupRegistry,
    sidebar: &crate::tab_groups::Sidebar,
    sidebar_w: f32,
    top_chrome: f32,
    logical_height: f32,
    hovered_tab: Option<usize>,
    hovered_close: Option<usize>,
    hovered_mute: Option<usize>,
    scale: f32,
    palette: &ThemePalette,
) {
    draw_vertical_sidebar_bg(pixmap, sidebar_w, top_chrome, logical_height, scale, palette);

    if sidebar_w < 60.0 {
        return;
    }

    let sx = 0.0;
    let sy = top_chrome * scale;
    let sw = sidebar_w * scale;
    for row in &sidebar.rows {
        let slot = &row.slot;
        if let Some(group) = row.header.and_then(|id| tab_groups.group(id)) {
            let title = format!("{} {}", if group.collapsed { "+" } else { "−" }, group.title);
            crate::render::draw_ui_text(pixmap, &fit_text_exact(&title, 12.0, slot.w - 12.0),
                (slot.x + 6.0) * scale, (slot.y + 9.0) * scale, (slot.w - 12.0) * scale, 12.0 * scale,
                group.color.rgb(palette.is_dark), TextAlign::Left);
            continue;
        }
        let Some(tab_idx) = row.index else { continue; };
        let Some(tab_info) = chrome.tabs.get(tab_idx) else {
            continue;
        };
        let is_active = tab_idx == chrome.active_tab_index;
        let is_hovered = hovered_tab == Some(tab_idx);
        let ry = slot.y * scale;
        let rh = (slot.h - 2.0) * scale;
        let rx = slot.x * scale;
        let rw = slot.w * scale;

        if is_active {
            fill_rounded_rect(pixmap, rx, ry, rw, rh, 7.0 * scale, palette.active_tab_bg);
            fill_rounded_rect(
                pixmap,
                rx,
                ry + 6.0 * scale,
                3.0 * scale,
                rh - 12.0 * scale,
                1.5 * scale,
                palette.accent,
            );
        } else if is_hovered {
            fill_rounded_rect(pixmap, rx, ry, rw, rh, 7.0 * scale, palette.inactive_tab_hover);
        }

        if let Some(group) = tab_groups.group_for_tab(tab_info.id) {
            fill_rounded_rect(
                pixmap,
                rx + 4.0 * scale,
                ry + 7.0 * scale,
                4.0 * scale,
                rh - 14.0 * scale,
                2.0 * scale,
                group.color.rgb(palette.is_dark),
            );
        }

        let icon_x = rx + 12.0 * scale;
        let cached_icon = tab_favicons.get(tab_idx).and_then(|o| o.as_deref());
        favicon_cache::draw_favicon_or_monogram(
            pixmap,
            &tab_info.host,
            cached_icon,
            icon_x,
            ry + (rh - 16.0 * scale) * 0.5,
            16.0 * scale,
            tab_info.incognito,
            palette.is_dark,
        );

        let show_audio = tab_info.audible || tab_info.muted;
        let right_reserve = if show_audio { 48.0 } else { 28.0 };
        let title_max_w = (slot.w - 34.0 - right_reserve).max(20.0);
        let title = fit_text_exact(&tab_info.title, 11.5, title_max_w);
        crate::render::draw_ui_text(
            pixmap,
            &title,
            rx + 34.0 * scale,
            ry + 9.0 * scale,
            title_max_w * scale,
            11.5 * scale,
            if is_active {
                palette.text_primary
            } else {
                palette.text_secondary
            },
            TextAlign::Left,
        );

        if show_audio {
            let mute_x = (slot.close_x - 22.0) * scale;
            let mute_y = (slot.close_y - 8.0) * scale;
            if hovered_mute == Some(tab_idx) {
                fill_rounded_rect(pixmap, mute_x, mute_y, 16.0 * scale, 16.0 * scale, 8.0 * scale, palette.btn_hover_bg);
            }
            icons::draw_icon(
                pixmap,
                if tab_info.muted { "volume_off" } else { "volume_up" },
                mute_x + 2.0 * scale,
                mute_y + 2.0 * scale,
                12.0 * scale,
                if tab_info.muted { palette.danger } else { palette.accent },
            );
        }

        let close_x = (slot.close_x - 8.0) * scale;
        let close_y = (slot.close_y - 8.0) * scale;
        if tab_info.pinned {
            fill_rounded_rect(
                pixmap,
                close_x + 5.0 * scale,
                close_y + 5.0 * scale,
                6.0 * scale,
                6.0 * scale,
                3.0 * scale,
                palette.accent,
            );
        } else {
            if hovered_close == Some(tab_idx) {
                fill_rounded_rect(pixmap, close_x, close_y, 16.0 * scale, 16.0 * scale, 8.0 * scale, palette.btn_hover_bg);
            }
            icons::draw_icon(
                pixmap,
                "close",
                close_x + 2.0 * scale,
                close_y + 2.0 * scale,
                12.0 * scale,
                if hovered_close == Some(tab_idx) {
                    palette.text_primary
                } else {
                    palette.icon_muted
                },
            );
        }
    }
    crate::render::fill_solid_rect(pixmap, sx, sy, sw - scale, 42.0 * scale, palette.tab_strip_bg);
    // New tab button inside sidebar
    let new_btn_y = (top_chrome + 6.0) * scale;
    fill_rounded_rect(
        pixmap,
        6.0 * scale,
        new_btn_y,
        (sidebar_w - 12.0) * scale,
        30.0 * scale,
        8.0 * scale,
        palette.active_tab_bg,
    );
    stroke_rounded_rect(
        pixmap,
        6.0 * scale,
        new_btn_y,
        (sidebar_w - 12.0) * scale,
        30.0 * scale,
        8.0 * scale,
        1.0 * scale,
        palette.toolbar_border,
    );
    icons::draw_icon(
        pixmap,
        "plus",
        14.0 * scale,
        new_btn_y + 8.0 * scale,
        14.0 * scale,
        palette.icon_default,
    );
    crate::render::draw_ui_text(
        pixmap,
        "Yeni sekme",
        34.0 * scale,
        new_btn_y + 9.0 * scale,
        (sidebar_w - 48.0).max(20.0) * scale,
        11.5 * scale,
        palette.text_primary,
        TextAlign::Left,
    );

}

fn draw_split_divider(
    pixmap: &mut Pixmap,
    div_x: f32,
    top_chrome: f32,
    logical_height: f32,
    dragging: bool,
    scale: f32,
    palette: &ThemePalette,
) {
    crate::render::fill_solid_rect(
        pixmap,
        div_x * scale,
        top_chrome * scale,
        4.0 * scale,
        (logical_height - top_chrome).max(0.0) * scale,
        if dragging {
            palette.accent
        } else {
            palette.toolbar_border
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_toolbar(
    pixmap: &mut Pixmap,
    width: f32,
    chrome: &ChromeSnapshot,
    ext_icons: &[Option<Arc<Pixmap>>],
    hovered_toolbar_btn: Option<ChromeHit>,
    scale: f32,
    logical_width: f32,
    palette: &ThemePalette,
) {
    let y = TAB_STRIP_HEIGHT * scale;
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        y,
        width,
        TOOLBAR_HEIGHT * scale,
        palette.toolbar_bg,
    );

    let layout = toolbar_layout_for_media(
        logical_width,
        chrome.toolbar_extensions.len(),
        chrome.toolbar_pins,
        chrome.has_media,
    );
    let btn_state = |hit: ChromeHit, enabled: bool, selected: bool| ToolbarBtnState {
        enabled,
        hovered: enabled && hovered_toolbar_btn == Some(hit),
        pressed: enabled && chrome.pressed_toolbar_btn == Some(hit),
        focused: enabled && chrome.focused_toolbar_btn == Some(hit),
        selected,
    };

    // Left navigation buttons (32x32 from unified ToolbarLayout)
    draw_toolbar_button(
        pixmap,
        layout.back,
        "back",
        btn_state(ChromeHit::Back, chrome.can_back, false),
        scale,
        palette,
    );
    draw_toolbar_button(
        pixmap,
        layout.forward,
        "forward",
        btn_state(ChromeHit::Forward, chrome.can_forward, false),
        scale,
        palette,
    );
    draw_toolbar_button(
        pixmap,
        layout.refresh,
        if chrome.loading { "close" } else { "refresh" },
        btn_state(ChromeHit::Refresh, true, chrome.loading),
        scale,
        palette,
    );
    if let Some(home_rect) = layout.home {
        draw_toolbar_button(
            pixmap,
            home_rect,
            "home",
            btn_state(ChromeHit::Home, true, false),
            scale,
            palette,
        );
    }
    if let Some(find_rect) = layout.find_toggle {
        draw_toolbar_button(
            pixmap,
            find_rect,
            "search",
            btn_state(ChromeHit::FindToggle, true, chrome.find_bar_open),
            scale,
            palette,
        );
    }

    // URL bar (single consistent layout rect)
    let address_x = layout.url_bar.x * scale;
    let address_w = layout.url_bar.w * scale;
    let url_y = layout.url_bar.y * scale;
    let url_h = layout.url_bar.h * scale;
    let url_r = 16.0 * scale;

    if layout.url_bar.w > 0.0 {
        let url_bg = if chrome.url_bar_focused {
            palette.popup_card_bg
        } else {
            palette.url_bar_bg
        };
        fill_rounded_rect(pixmap, address_x, url_y, address_w, url_h, url_r, url_bg);
        stroke_rounded_rect(
            pixmap,
            address_x,
            url_y,
            address_w,
            url_h,
            url_r,
            if chrome.url_bar_focused {
                1.5 * scale
            } else {
                1.0 * scale
            },
            if chrome.url_bar_focused {
                palette.url_bar_focus_border
            } else {
                palette.url_bar_border
            },
        );

        // Lock / security indicator
        let is_start_placeholder = !chrome.url_bar_focused
            && (chrome.url.is_empty()
                || chrome.url == "about:welcome"
                || chrome.url == "about:blank");
        let is_https = chrome.url.starts_with("https://");
        let is_http = chrome.url.starts_with("http://");
        let lock_color = if is_https {
            palette.success
        } else {
            palette.icon_muted
        };
        let lock_icon_name = if is_https {
            "lock"
        } else if is_http {
            "globe"
        } else {
            "search"
        };
        if layout.url_bar.w >= 40.0 {
            icons::draw_icon(
                pixmap,
                lock_icon_name,
                address_x + 10.0 * scale,
                url_y + 8.5 * scale,
                15.0 * scale,
                lock_color,
            );
        }

        // Optional in-bar Turkish action tooltip pill for hovered/focused toolbar buttons
        let tooltip_info = if !chrome.url_bar_focused && layout.url_bar.w >= 260.0 {
            chrome
                .focused_toolbar_btn
                .or(hovered_toolbar_btn)
                .filter(|&hit| hit != ChromeHit::UrlBar)
                .and_then(ChromeHit::to_nav)
                .map(|nav| layout.tooltip_for(nav, chrome.active_download_count, chrome.loading))
        } else {
            None
        };
        let has_zoom_pill =
            chrome.zoom_percent != DEFAULT_ZOOM_PERCENT && layout.can_show_zoom();
        let (text_x_logical, mut max_text_w_logical) = layout.url_text_bounds(has_zoom_pill);
        let tip_pill = tooltip_info.as_deref().and_then(|label| {
            let max_pill_w = (max_text_w_logical - 90.0).min(220.0);
            if max_pill_w < 84.0 {
                return None;
            }
            let fitted = fit_text_exact(label, 10.5, max_pill_w - 14.0);
            let pill_w =
                (crate::render::measure_ui_text_width(&fitted, 10.5) + 14.0).clamp(54.0, max_pill_w);
            let right_edge = text_x_logical + max_text_w_logical;
            let pill_x = right_edge - pill_w;
            max_text_w_logical = (max_text_w_logical - pill_w - 8.0).max(0.0);
            Some((fitted, pill_x, pill_w))
        });

        let url_display = if chrome.url_bar_focused {
            chrome.url_bar_text.as_str()
        } else if is_start_placeholder {
            "Arama yapın veya URL girin"
        } else {
            chrome.url.as_str()
        };
        let url_color = if chrome.url_bar_focused {
            palette.text_primary
        } else if is_start_placeholder {
            palette.text_muted
        } else {
            palette.text_secondary
        };
        let text_x = text_x_logical * scale;
        let text_y = url_y + 9.0 * scale;
        let max_text_w = max_text_w_logical * scale;
        let font_px = 13.0 * scale;
        if max_text_w > 8.0 * scale {
            let (offset, url_text) = if chrome.url_bar_focused {
                let (offset, view) = crate::url_input::address_view(
                    url_display,
                    chrome.url_cursor_char,
                    (max_text_w - 2.0 * scale).max(0.0),
                    |s| crate::render::measure_ui_text_width(s, font_px),
                );
                (offset, view.to_string())
            } else {
                (0, fit_text_exact(url_display, 13.0, max_text_w / scale))
            };

            if chrome.url_bar_focused {
                if let Some((sel_start, sel_end)) = chrome.url_selection {
                    let sel_start = sel_start.saturating_sub(offset);
                    let sel_end = sel_end.saturating_sub(offset);
                    let before_sel: String = url_text.chars().take(sel_start).collect();
                    let selected_str: String = url_text
                        .chars()
                        .skip(sel_start)
                        .take(sel_end.saturating_sub(sel_start))
                        .collect();
                    let sx =
                        crate::render::measure_ui_text_width(&before_sel, font_px).min(max_text_w);
                    let sw = crate::render::measure_ui_text_width(&selected_str, font_px)
                        .min((max_text_w - sx).max(0.0));
                    if sw > 0.0 {
                        crate::render::fill_solid_rect(
                            pixmap,
                            text_x + sx,
                            text_y - 1.0 * scale,
                            sw,
                            16.0 * scale,
                            if palette.is_dark {
                                palette.accent_soft
                            } else {
                                Color::new(174, 203, 250, 180)
                            },
                        );
                    }
                }
            }

            crate::render::draw_ui_text(
                pixmap,
                &url_text,
                text_x,
                text_y,
                max_text_w,
                font_px,
                url_color,
                TextAlign::Left,
            );

            if chrome.url_bar_focused {
                let before_cursor: String = url_text
                    .chars()
                    .take(chrome.url_cursor_char.saturating_sub(offset))
                    .collect();
                let caret_offset =
                    crate::render::measure_ui_text_width(&before_cursor, font_px).min(max_text_w);
                crate::render::fill_solid_rect(
                    pixmap,
                    text_x + caret_offset,
                    text_y,
                    1.5 * scale,
                    14.0 * scale,
                    palette.text_primary,
                );
            }
        }

        if let Some((label, pill_x, pill_w)) = tip_pill {
            let py = url_y + 6.0 * scale;
            let ph = 20.0 * scale;
            fill_rounded_rect(
                pixmap,
                pill_x * scale,
                py,
                pill_w * scale,
                ph,
                10.0 * scale,
                palette.popup_card_bg,
            );
            stroke_rounded_rect(
                pixmap,
                pill_x * scale,
                py,
                pill_w * scale,
                ph,
                10.0 * scale,
                1.0 * scale,
                palette.popup_border,
            );
            crate::render::draw_ui_text(
                pixmap,
                &label,
                pill_x * scale,
                py + 4.5 * scale,
                pill_w * scale,
                10.5 * scale,
                palette.text_primary,
                TextAlign::Center,
            );
        }

        // Zoom pill inside URL bar (left of search button) when zoom != 100%
        if let Some(search_rect) = layout.search_action {
            if has_zoom_pill {
                let zoom_label = format!("{}%", chrome.zoom_percent);
                crate::render::draw_ui_text(
                    pixmap,
                    &zoom_label,
                    (search_rect.x - 44.0) * scale,
                    url_y + 10.5 * scale,
                    40.0 * scale,
                    11.0 * scale,
                    palette.accent,
                    TextAlign::Right,
                );
            }

            // Search action button inside URL bar (32x32)
            draw_toolbar_button_tinted(
                pixmap,
                search_rect,
                "search",
                btn_state(ChromeHit::SearchAction, true, false),
                Some(palette.icon_muted),
                true,
                scale,
                palette,
            );
        }

        // Bookmark star button inside URL bar (32x32)
        if let Some(bm_rect) = layout.bookmark {
            let star_tint = if chrome.bookmarked {
                Some(Color::new(251, 188, 4, 255))
            } else {
                Some(palette.icon_muted)
            };
            draw_toolbar_button_tinted(
                pixmap,
                bm_rect,
                if chrome.bookmarked {
                    "star"
                } else {
                    "star_outline"
                },
                btn_state(ChromeHit::Bookmark, true, false),
                star_tint,
                true,
                scale,
                palette,
            );
        }
    }

    // Subtle vertical divider between URL bar and quick access buttons
    if let Some(div_x) = layout.divider_after_url {
        crate::render::fill_solid_rect(
            pixmap,
            div_x * scale,
            y + 13.0 * scale,
            1.0 * scale,
            20.0 * scale,
            palette.toolbar_border,
        );
    }

    // Customizable quick access buttons immediately to the right of the URL bar
    let mut downloads_visible = false;
    for &(action, rect) in &layout.quick_actions {
        if action == QuickAction::Downloads {
            downloads_visible = true;
        }
        let selected = match action {
            QuickAction::TabSearch => chrome.palette_open,
            QuickAction::Downloads => {
                chrome.quick_panel_kind == Some(QuickPanelKind::Downloads)
                    || action
                        .target_url()
                        .is_some_and(|target| navbar::internal_page_matches(&chrome.url, target))
            }
            QuickAction::Settings => {
                chrome.quick_panel_kind == Some(QuickPanelKind::Settings)
                    || action
                        .target_url()
                        .is_some_and(|target| navbar::internal_page_matches(&chrome.url, target))
            }
            _ => action
                .target_url()
                .is_some_and(|target| navbar::internal_page_matches(&chrome.url, target)),
        };
        let state = btn_state(ChromeHit::QuickAccess(action), true, selected);
        draw_toolbar_button(pixmap, rect, action.icon_name(), state, scale, palette);

        if action == QuickAction::Downloads {
            if let Some(badge) = navbar::format_download_badge(chrome.active_download_count) {
                let badge_w = if badge.len() > 1 { 17.0 } else { 14.0 };
                let badge_h = 13.0;
                let bx = (rect.right() - badge_w + 1.0) * scale;
                let by = (rect.y + 1.0) * scale;
                fill_rounded_rect(
                    pixmap,
                    bx,
                    by,
                    badge_w * scale,
                    badge_h * scale,
                    6.5 * scale,
                    palette.accent,
                );
                let ink = crate::theme::contrast_text_on(palette.accent);
                crate::render::draw_ui_text(
                    pixmap,
                    &badge,
                    bx,
                    by + 1.5 * scale,
                    badge_w * scale,
                    9.5 * scale,
                    ink,
                    TextAlign::Center,
                );
            } else if chrome.has_downloads {
                fill_rounded_rect(
                    pixmap,
                    (rect.right() - 8.0) * scale,
                    (rect.y + 3.0) * scale,
                    6.0 * scale,
                    6.0 * scale,
                    3.0 * scale,
                    palette.success,
                );
            }
        }
    }

    // Active media control button (shown only while playing or PiP is active)
    if let Some(media_rect) = layout.media {
        let selected = chrome.quick_panel_kind == Some(QuickPanelKind::Media);
        let icon = if chrome.media_pip_active {
            "pip"
        } else {
            "media_player"
        };
        let state = btn_state(ChromeHit::Media, true, selected);
        draw_toolbar_button_tinted(
            pixmap,
            media_rect,
            icon,
            state,
            if chrome.media_pip_active || selected {
                Some(palette.accent)
            } else {
                None
            },
            false,
            scale,
            palette,
        );
        if chrome.media_playing_count > 1 {
            let badge = if chrome.media_playing_count > 9 {
                "9+".to_string()
            } else {
                chrome.media_playing_count.to_string()
            };
            let badge_w = if badge.len() > 1 { 17.0 } else { 14.0 };
            let badge_h = 13.0;
            let bx = (media_rect.right() - badge_w + 1.0) * scale;
            let by = (media_rect.y + 1.0) * scale;
            fill_rounded_rect(
                pixmap,
                bx,
                by,
                badge_w * scale,
                badge_h * scale,
                6.5 * scale,
                palette.accent,
            );
            let ink = crate::theme::contrast_text_on(palette.accent);
            crate::render::draw_ui_text(
                pixmap,
                &badge,
                bx,
                by + 1.5 * scale,
                badge_w * scale,
                9.5 * scale,
                ink,
                TextAlign::Center,
            );
        } else if chrome.media_pip_active {
            fill_rounded_rect(
                pixmap,
                (media_rect.right() - 8.0) * scale,
                (media_rect.y + 3.0) * scale,
                6.0 * scale,
                6.0 * scale,
                3.0 * scale,
                palette.accent,
            );
        }
    }

    // Installed & enabled extension buttons (32x32 from unified ToolbarLayout)
    for (idx, &rect) in layout.extensions.iter().enumerate() {
        let state = btn_state(ChromeHit::Extension(idx), true, false);
        draw_toolbar_button_surface(pixmap, rect, state, false, scale, palette);
        let press_y = if state.pressed { 1.0 * scale } else { 0.0 };
        let draw_size = EXT_ICON_DRAW_SIZE * scale;
        let icon_x = rect.x * scale + (rect.w * scale - draw_size) * 0.5;
        let icon_y = rect.y * scale + (rect.h * scale - draw_size) * 0.5 + press_y;
        if let Some(Some(icon_pm)) = ext_icons.get(idx) {
            let sx = draw_size / icon_pm.width().max(1) as f32;
            let sy = draw_size / icon_pm.height().max(1) as f32;
            let paint = tiny_skia::PixmapPaint {
                quality: tiny_skia::FilterQuality::Bilinear,
                ..tiny_skia::PixmapPaint::default()
            };
            pixmap.draw_pixmap(
                0,
                0,
                icon_pm.as_ref().as_ref(),
                &paint,
                tiny_skia::Transform::from_scale(sx, sy).post_translate(icon_x, icon_y),
                None,
            );
        } else {
            let ext_name = chrome
                .toolbar_extensions
                .get(idx)
                .map(|e| e.name.as_str())
                .unwrap_or("E");
            favicon_cache::draw_favicon_or_monogram(
                pixmap,
                ext_name,
                None,
                icon_x,
                icon_y,
                draw_size,
                chrome.incognito,
                palette.is_dark,
            );
        }
    }

    // Subtle vertical divider before core right controls
    if let Some(div_x) = layout.divider_before_right {
        crate::render::fill_solid_rect(
            pixmap,
            div_x * scale,
            y + 13.0 * scale,
            1.0 * scale,
            20.0 * scale,
            palette.toolbar_border,
        );
    }

    // Vault button (OxiVault key icon, 32x32)
    let vault_color = match chrome.vault_state {
        crate::vault_locker::VaultLockState::Unlocked => palette.success,
        crate::vault_locker::VaultLockState::Locked => Color::new(217, 119, 6, 255),
        crate::vault_locker::VaultLockState::Uninitialized => palette.icon_muted,
    };
    draw_toolbar_button_tinted(
        pixmap,
        layout.vault,
        "key",
        btn_state(
            ChromeHit::Vault,
            true,
            navbar::internal_page_matches(&chrome.url, "about:vault"),
        ),
        Some(vault_color),
        false,
        scale,
        palette,
    );

    // Profile button (32x32)
    let prof_state = btn_state(
        ChromeHit::Profile,
        true,
        navbar::internal_page_matches(&chrome.url, "about:account"),
    );
    let prof_rect = layout.profile;
    let prof_x = prof_rect.x * scale;
    let prof_y = prof_rect.y * scale;
    let prof_s = prof_rect.w * scale;
    let avatar_pad = 2.0 * scale;
    let avatar_d = (prof_rect.w - 4.0) * scale;
    if chrome.user_signed_in {
        let avatar_r = ((chrome.user_avatar_color >> 16) & 0xFF) as u8;
        let avatar_g = ((chrome.user_avatar_color >> 8) & 0xFF) as u8;
        let avatar_b = (chrome.user_avatar_color & 0xFF) as u8;
        let delta = if prof_state.pressed {
            34
        } else if prof_state.hovered {
            18
        } else {
            0
        };
        let prof_bg = Color::new(
            avatar_r.saturating_sub(delta),
            avatar_g.saturating_sub(delta),
            avatar_b.saturating_sub(delta),
            255,
        );
        fill_rounded_rect(
            pixmap,
            prof_x + avatar_pad,
            prof_y + avatar_pad,
            avatar_d,
            avatar_d,
            avatar_d * 0.5,
            prof_bg,
        );
        let initial = chrome
            .user_display_name
            .chars()
            .next()
            .unwrap_or('K')
            .to_uppercase()
            .to_string();
        let press_y = if prof_state.pressed { 1.0 * scale } else { 0.0 };
        crate::render::draw_ui_text(
            pixmap,
            &initial,
            prof_x,
            prof_y + 4.5 * scale + press_y,
            prof_s,
            13.5 * scale,
            crate::theme::contrast_text_on(prof_bg),
            TextAlign::Center,
        );
        if prof_state.focused {
            stroke_rounded_rect(
                pixmap,
                prof_x,
                prof_y,
                prof_s,
                prof_s,
                16.0 * scale,
                2.0 * scale,
                palette.url_bar_focus_border,
            );
        } else if prof_state.selected {
            stroke_rounded_rect(
                pixmap,
                prof_x,
                prof_y,
                prof_s,
                prof_s,
                16.0 * scale,
                1.5 * scale,
                palette.accent,
            );
        }
    } else {
        draw_toolbar_button_tinted(
            pixmap,
            prof_rect,
            "person",
            prof_state,
            Some(palette.icon_muted),
            false,
            scale,
            palette,
        );
    }

    // Menu ("Diğer") button (32x32)
    draw_toolbar_button(
        pixmap,
        layout.menu,
        "more_vert",
        btn_state(ChromeHit::Menu, true, chrome.menu_open),
        scale,
        palette,
    );
    if !downloads_visible && (chrome.active_download_count > 0 || chrome.has_downloads) {
        let dot_color = if chrome.active_download_count > 0 {
            palette.accent
        } else {
            palette.success
        };
        fill_rounded_rect(
            pixmap,
            (layout.menu.right() - 8.0) * scale,
            (layout.menu.y + 3.0) * scale,
            6.5 * scale,
            6.5 * scale,
            3.25 * scale,
            dot_color,
        );
    } else if !layout.overflow_actions.is_empty() {
        let dx = (layout.menu.right() - 8.5) * scale;
        let dy = (layout.menu.y + 3.0) * scale;
        fill_rounded_rect(
            pixmap,
            dx,
            dy,
            6.0 * scale,
            6.0 * scale,
            3.0 * scale,
            palette.accent,
        );
        stroke_rounded_rect(
            pixmap,
            dx,
            dy,
            6.0 * scale,
            6.0 * scale,
            3.0 * scale,
            1.0 * scale,
            palette.toolbar_bg,
        );
    }
}

fn draw_scrollbar(
    pixmap: &mut Pixmap,
    width: u32,
    height: u32,
    top_chrome: f32,
    scroll_offset: f32,
    max_scroll: f32,
    scale: f32,
) {
    let page_height = (height as f32 - (top_chrome * scale)) as f32;
    if page_height <= 0.0 || max_scroll <= 0.0 {
        return;
    }

    let sb_x = width as f32 - (SCROLLBAR_WIDTH + 2.0) * scale;
    let sb_y = top_chrome * scale;
    let sb_h = page_height;

    // Track background
    crate::render::fill_solid_rect(
        pixmap,
        sb_x,
        sb_y,
        SCROLLBAR_WIDTH * scale,
        sb_h,
        Color::new(241, 243, 244, 255),
    );

    // Thumb
    let total_height = page_height + max_scroll;
    let thumb_h = (page_height / total_height * sb_h).max(20.0 * scale).min(sb_h);
    let thumb_y = sb_y + (scroll_offset / max_scroll) * (sb_h - thumb_h);

    fill_rounded_rect(
        pixmap,
        sb_x + 1.0 * scale,
        thumb_y,
        (SCROLLBAR_WIDTH - 2.0) * scale,
        thumb_h,
        3.0 * scale,
        Color::new(188, 192, 196, 255),
    );
}

fn draw_empty_page(
    pixmap: &mut Pixmap,
    width: u32,
    height: u32,
    top_chrome: f32,
    background: Color,
    scale: f32,
) {
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        top_chrome * scale,
        width as f32,
        (height as f32 - top_chrome * scale).max(0.0),
        background,
    );
}

fn draw_toolbar_button_surface(
    pixmap: &mut Pixmap,
    rect: navbar::NavRect,
    state: ToolbarBtnState,
    round_pill: bool,
    scale: f32,
    palette: &ThemePalette,
) {
    let x = rect.x * scale;
    let y = rect.y * scale;
    let w = rect.w * scale;
    let h = rect.h * scale;
    let radius = if round_pill { 14.0 * scale } else { 8.0 * scale };
    let inset = if round_pill { 3.0 * scale } else { 1.0 * scale };
    let sx = x + inset;
    let sy = y + inset;
    let sw = (w - inset * 2.0).max(0.0);
    let sh = (h - inset * 2.0).max(0.0);

    if state.enabled {
        if state.pressed {
            fill_rounded_rect(pixmap, sx, sy, sw, sh, radius, palette.btn_pressed_bg);
            stroke_rounded_rect(pixmap, sx, sy, sw, sh, radius, 1.0 * scale, palette.toolbar_border);
        } else if state.selected {
            fill_rounded_rect(pixmap, sx, sy, sw, sh, radius, palette.accent_soft);
            stroke_rounded_rect(pixmap, sx, sy, sw, sh, radius, 1.0 * scale, palette.accent);
            // Durumu yalnızca renkle anlatmamak için alt aktif gösterge çubuğu.
            let bar_w = 14.0 * scale;
            fill_rounded_rect(
                pixmap,
                x + (w - bar_w) * 0.5,
                y + h - 3.5 * scale,
                bar_w,
                2.0 * scale,
                1.0 * scale,
                palette.accent,
            );
        } else if state.hovered {
            fill_rounded_rect(pixmap, sx, sy, sw, sh, radius, palette.popup_hover_bg);
            stroke_rounded_rect(pixmap, sx, sy, sw, sh, radius, 1.0 * scale, palette.toolbar_border);
        }
    }

    if state.focused && state.enabled {
        stroke_rounded_rect(
            pixmap,
            x,
            y,
            w,
            h,
            if round_pill { 16.0 * scale } else { 9.0 * scale },
            2.0 * scale,
            palette.url_bar_focus_border,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_toolbar_button_tinted(
    pixmap: &mut Pixmap,
    rect: navbar::NavRect,
    icon: &str,
    state: ToolbarBtnState,
    tint: Option<Color>,
    round_pill: bool,
    scale: f32,
    palette: &ThemePalette,
) {
    draw_toolbar_button_surface(pixmap, rect, state, round_pill, scale, palette);
    let fg = if !state.enabled {
        palette.tab_divider
    } else if state.selected {
        palette.accent
    } else if state.hovered || state.pressed {
        palette.text_primary
    } else {
        tint.unwrap_or(palette.icon_default)
    };
    let icon_size = 17.0 * scale;
    let press_y = if state.enabled && state.pressed {
        1.0 * scale
    } else {
        0.0
    };
    icons::draw_icon(
        pixmap,
        icon,
        rect.x * scale + (rect.w * scale - icon_size) * 0.5,
        rect.y * scale + (rect.h * scale - icon_size) * 0.5 + press_y,
        icon_size,
        fg,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_toolbar_button(
    pixmap: &mut Pixmap,
    rect: navbar::NavRect,
    icon: &str,
    state: ToolbarBtnState,
    scale: f32,
    palette: &ThemePalette,
) {
    draw_toolbar_button_tinted(pixmap, rect, icon, state, None, false, scale, palette);
}

/// Detects frameless window resize edge/corner in logical coordinates.
fn hit_test_resize_edge(
    mx: f32,
    my: f32,
    logical_w: f32,
    logical_h: f32,
    is_maximized: bool,
) -> Option<ResizeDirection> {
    if is_maximized || logical_w <= 0.0 || logical_h <= 0.0 {
        return None;
    }
    // Keep top-right caption buttons effortless to click
    if mx >= logical_w - CAPTION_AREA_WIDTH && mx < logical_w - 2.0 && my >= 2.0 && my < TAB_STRIP_HEIGHT {
        return None;
    }
    let left = mx < RESIZE_BORDER;
    let right = mx >= logical_w - RESIZE_BORDER;
    let top = my < RESIZE_BORDER;
    let bottom = my >= logical_h - RESIZE_BORDER;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some(ResizeDirection::NorthWest),
        (_, true, true, _) => Some(ResizeDirection::NorthEast),
        (true, _, _, true) => Some(ResizeDirection::SouthWest),
        (_, true, _, true) => Some(ResizeDirection::SouthEast),
        (true, _, _, _) => Some(ResizeDirection::West),
        (_, true, _, _) => Some(ResizeDirection::East),
        (_, _, true, _) => Some(ResizeDirection::North),
        (_, _, _, true) => Some(ResizeDirection::South),
        _ => None,
    }
}

/// Returns true when `(mx, my)` sits on empty draggable tab-strip space.
#[cfg(test)]
fn is_tab_strip_drag_zone(
    mx: f32,
    my: f32,
    logical_w: f32,
    tab_count: usize,
    active_tab: usize,
) -> bool {
    is_tab_strip_drag_zone_with_scroll(mx, my, logical_w, tab_count, active_tab, 0, true)
}

fn is_tab_strip_drag_zone_with_scroll(
    mx: f32,
    my: f32,
    logical_w: f32,
    tab_count: usize,
    active_tab: usize,
    first_index: usize,
    ensure_active_visible: bool,
) -> bool {
    if my < 0.0 || my >= TAB_STRIP_HEIGHT || mx < 0.0 || mx >= logical_w - CAPTION_AREA_WIDTH {
        return false;
    }
    let tab_layout = horizontal_tab_layout(
        tab_count,
        active_tab,
        logical_w,
        first_index,
        ensure_active_visible,
    );
    if tab_drag::hit_test_tab_slots(mx, my, &tab_layout.slots).is_some() {
        return false;
    }
    !matches!(
        hit_test_at_with_scroll(
            mx,
            my,
            logical_w,
            tab_count,
            active_tab,
            false,
            CHROME_HEIGHT,
            0,
            tab_layout.first_index,
            false,
        ),
        Some(
            ChromeHit::NewTab
                | ChromeHit::CloseTab(_)
                | ChromeHit::TabScrollLeft
                | ChromeHit::TabScrollRight
                | ChromeHit::WinMinimize
                | ChromeHit::WinMaximize
                | ChromeHit::WinClose
        )
    )
}

/// Hit test for tab strip - returns tab index if hovering over a tab
#[cfg(test)]
fn hit_test_tab(mx: f32, my: f32, tab_count: usize, _active_tab: usize, logical_width: f32) -> Option<usize> {
    let (slots, _) =
        tab_drag::compute_tab_slots(tab_count, logical_width, CAPTION_AREA_WIDTH + 44.0);
    tab_drag::hit_test_tab_slots(mx, my, &slots)
}

fn native_max_rect(width: u32, scale: f32) -> crate::win_focus::NcRect {
    // Round both half-open edges independently at fractional DPI.
    let edge = |n: f32| (width as f32 - n * CAPTION_BTN_WIDTH * scale).ceil() as i32;
    crate::win_focus::NcRect {
        x: edge(2.0),
        y: 0,
        w: edge(1.0) - edge(2.0),
        h: (TAB_STRIP_HEIGHT * scale).ceil() as i32,
    }
}

/// Hit test for chrome UI elements (logical coordinates, layered Find Bar Y)
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn hit_test_at(
    mx: f32,
    my: f32,
    logical_width: f32,
    tab_count: usize,
    active_tab: usize,
    find_bar_open: bool,
    find_bar_y: f32,
    ext_count: usize,
) -> Option<ChromeHit> {
    hit_test_at_with_scroll(
        mx,
        my,
        logical_width,
        tab_count,
        active_tab,
        find_bar_open,
        find_bar_y,
        ext_count,
        0,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn hit_test_at_with_scroll(
    mx: f32,
    my: f32,
    logical_width: f32,
    tab_count: usize,
    active_tab: usize,
    find_bar_open: bool,
    find_bar_y: f32,
    ext_count: usize,
    first_index: usize,
    ensure_active_visible: bool,
) -> Option<ChromeHit> {
    hit_test_at_with_pins(
        mx,
        my,
        logical_width,
        tab_count,
        active_tab,
        find_bar_open,
        find_bar_y,
        ext_count,
        ToolbarPins::default(),
        first_index,
        ensure_active_visible,
    )
}

#[allow(clippy::too_many_arguments)]
fn hit_test_at_with_pins(
    mx: f32,
    my: f32,
    logical_width: f32,
    tab_count: usize,
    active_tab: usize,
    find_bar_open: bool,
    find_bar_y: f32,
    ext_count: usize,
    toolbar_pins: ToolbarPins,
    first_index: usize,
    ensure_active_visible: bool,
) -> Option<ChromeHit> {
    hit_test_at_with_pins_and_media(
        mx,
        my,
        logical_width,
        tab_count,
        active_tab,
        find_bar_open,
        find_bar_y,
        ext_count,
        toolbar_pins,
        false,
        first_index,
        ensure_active_visible,
    )
}

#[allow(clippy::too_many_arguments)]
fn hit_test_at_with_pins_and_media(
    mx: f32,
    my: f32,
    logical_width: f32,
    tab_count: usize,
    active_tab: usize,
    find_bar_open: bool,
    find_bar_y: f32,
    ext_count: usize,
    toolbar_pins: ToolbarPins,
    has_media: bool,
    first_index: usize,
    ensure_active_visible: bool,
) -> Option<ChromeHit> {
    // Native Windows 11 caption controls (46x40 logical px each, flush to right edge)
    if my >= 0.0 && my < TAB_STRIP_HEIGHT {
        // Physical width and cursor x are divided independently at fractional DPI.
        let distance = logical_width - mx;
        let tolerance = logical_width * f32::EPSILON;
        if distance > 0.0 && distance <= CAPTION_AREA_WIDTH + tolerance {
            return Some(if distance <= CAPTION_BTN_WIDTH + tolerance {
                ChromeHit::WinClose
            } else if distance <= 2.0 * CAPTION_BTN_WIDTH + tolerance {
                ChromeHit::WinMaximize
            } else {
                ChromeHit::WinMinimize
            });
        }
    }

    if find_bar_open {
        if let Some(find_hit) = find_bar::hit_test(mx, my, logical_width, find_bar_y) {
            return Some(match find_hit {
                FindBarHit::Input => ChromeHit::FindInput,
                FindBarHit::Prev => ChromeHit::FindPrev,
                FindBarHit::Next => ChromeHit::FindNext,
                FindBarHit::Close => ChromeHit::FindClose,
            });
        }
    }

    // Toolbar buttons & URL bar computed from the exact same ToolbarLayout as draw_toolbar
    let nav_layout = toolbar_layout_for_media(logical_width, ext_count, toolbar_pins, has_media);
    if let Some(nav_hit) = nav_layout.hit_test(mx, my) {
        return Some(ChromeHit::from_nav(nav_hit));
    }

    // Tab strip buttons computed with exact same geometry as draw_tab_strip
    let tab_layout = horizontal_tab_layout(
        tab_count,
        active_tab,
        logical_width,
        first_index,
        ensure_active_visible,
    );
    if tab_layout.overflow {
        if tab_layout.hit_scroll_left(mx, my) {
            return Some(ChromeHit::TabScrollLeft);
        }
        if tab_layout.hit_scroll_right(mx, my) {
            return Some(ChromeHit::TabScrollRight);
        }
    }
    if let Some(idx) = tab_drag::hit_test_tab_close_slots(mx, my, &tab_layout.slots) {
        return Some(ChromeHit::CloseTab(idx));
    }
    if mx >= tab_layout.plus_x
        && mx < tab_layout.plus_x + tab_drag::NEW_TAB_BTN_SIZE
        && my >= 8.0
        && my < 8.0 + tab_drag::NEW_TAB_BTN_SIZE
    {
        return Some(ChromeHit::NewTab);
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_max_matches_caption_at_fractional_dpi() {
        for width in [640, 1199, 1200, 1921, 3840] {
            for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0] {
                let r = native_max_rect(width, scale);
                for x in r.x - 2..=r.x + r.w + 2 {
                    for y in [0, r.h - 1, r.h] {
                        let hit = hit_test(x as f32 / scale, y as f32 / scale, width as f32 / scale, 1, 0, false);
                        assert_eq!(r.contains(x, y), hit == Some(ChromeHit::WinMaximize),
                            "width={width} scale={scale} x={x} y={y}");
                    }
                }
            }
        }
    }

    #[test]
    fn toolbar_capacity_and_hits_at_every_width() {
        for width in 320..=2048 {
            let w = width as f32;
            for total in [0, 1, 2, 7, 8, 9, usize::MAX] {
                let n = visible_toolbar_ext_count(w, total);
                assert!(n <= total.min(MAX_TOOLBAR_EXTENSIONS));
                for i in 0..n {
                    let (x, y, bw, bh) = extension_btn_rect(w, n, i);
                    assert!(x >= url_bar_right_edge(w, total) && x + bw <= w - 120.0);
                    assert_eq!(extension_hit(w, total, x, y), Some(i));
                    assert_eq!(extension_hit(w, total, x + bw, y), None);
                    assert_eq!(extension_hit(w, total, x, y + bh), None);
                }
            }
        }
    }

    #[test]
    fn hit_test_matches_toolbar_extensions_and_shifts_url_bar() {
        let w = 1200.0;
        let layout = toolbar_layout(w, 2, ToolbarPins::default());
        let url_right = url_bar_right_edge(w, 2);
        assert_eq!(url_right, layout.url_bar.right());

        let (e0x, e0y, e0w, e0h) = extension_btn_rect(w, 2, 0);
        let (e1x, e1y, e1w, e1h) = extension_btn_rect(w, 2, 1);
        assert_eq!(
            hit_test_at(e0x + e0w * 0.5, e0y + e0h * 0.5, w, 1, 0, false, CHROME_HEIGHT, 2),
            Some(ChromeHit::Extension(0))
        );
        assert_eq!(
            hit_test_at(e1x + e1w * 0.5, e1y + e1h * 0.5, w, 1, 0, false, CHROME_HEIGHT, 2),
            Some(ChromeHit::Extension(1))
        );
        assert_eq!(
            hit_test_at(url_right - 16.0, TAB_STRIP_HEIGHT + 23.0, w, 1, 0, false, CHROME_HEIGHT, 2),
            Some(ChromeHit::Bookmark)
        );
        assert_eq!(
            hit_test_at(
                layout.vault.x + layout.vault.w * 0.5,
                layout.vault.y + layout.vault.h * 0.5,
                w,
                1,
                0,
                false,
                CHROME_HEIGHT,
                2
            ),
            Some(ChromeHit::Vault)
        );
        // Very narrow window hides overflow extensions so URL bar stays usable
        assert_eq!(visible_toolbar_ext_count(530.0, 5), 2);
        assert_eq!(visible_toolbar_ext_count(420.0, 5), 1);
        assert_eq!(visible_toolbar_ext_count(360.0, 5), 0);
    }

    #[test]
    fn hit_test_matches_toolbar_controls() {
        let w = 1200.0;
        let layout = toolbar_layout(w, 0, ToolbarPins::default());
        let center = |r: navbar::NavRect| (r.x + r.w * 0.5, r.y + r.h * 0.5);
        for (rect, expected) in [
            (layout.back, ChromeHit::Back),
            (layout.forward, ChromeHit::Forward),
            (layout.refresh, ChromeHit::Refresh),
            (layout.home.unwrap(), ChromeHit::Home),
            (layout.find_toggle.unwrap(), ChromeHit::FindToggle),
            (layout.search_action.unwrap(), ChromeHit::SearchAction),
            (layout.bookmark.unwrap(), ChromeHit::Bookmark),
            (layout.vault, ChromeHit::Vault),
            (layout.profile, ChromeHit::Profile),
            (layout.menu, ChromeHit::Menu),
        ] {
            let (cx, cy) = center(rect);
            assert_eq!(hit_test(cx, cy, w, 1, 0, false), Some(expected));
        }
        assert_eq!(
            hit_test(layout.url_bar.x + 24.0, layout.url_bar.y + 16.0, w, 1, 0, false),
            Some(ChromeHit::UrlBar)
        );
        for &(action, rect) in &layout.quick_actions {
            let (cx, cy) = center(rect);
            assert_eq!(
                hit_test(cx, cy, w, 1, 0, false),
                Some(ChromeHit::QuickAccess(action))
            );
        }
    }

    #[test]
    fn toolbar_draw_and_hit_align_for_quick_access_and_button_states() {
        let pins = ToolbarPins {
            tab_search: true,
            downloads: true,
            settings: true,
            history: true,
        };
        let palette_light = ThemePalette::light();
        let palette_dark = ThemePalette::dark();
        for w in [800.0_f32, 1024.0, 1366.0] {
            for ext_count in [0usize, 8] {
                let layout = toolbar_layout(w, ext_count, pins);
                for &(action, rect) in &layout.quick_actions {
                    assert_eq!(
                        hit_test_at_with_pins(
                            rect.x + rect.w * 0.5,
                            rect.y + rect.h * 0.5,
                            w,
                            1,
                            0,
                            false,
                            CHROME_HEIGHT,
                            ext_count,
                            pins,
                            0,
                            true,
                        ),
                        Some(ChromeHit::QuickAccess(action))
                    );
                }
                let chrome = ChromeSnapshot {
                    title: "Test".to_string(),
                    url: "about:downloads".to_string(),
                    url_bar_text: String::new(),
                    url_bar_focused: false,
                    url_selection: None,
                    url_cursor_char: 0,
                    can_back: false,
                    can_forward: true,
                    loading: false,
                    zoom_percent: 125,
                    bookmarked: true,
                    tabs: Vec::new(),
                    active_tab_index: 0,
                    incognito: false,
                    user_display_name: "Kutay".to_string(),
                    user_avatar_color: 0x4285F4,
                    user_signed_in: true,
                    vault_state: crate::vault_locker::VaultLockState::Unlocked,
                    bookmarks_bar_open: false,
                    toolbar_extensions: (0..ext_count)
                        .map(|i| ToolbarExtensionInfo {
                            name: format!("Ext {i}"),
                            path: PathBuf::new(),
                        })
                        .collect(),
                    is_maximized: false,
                    theme_mode: crate::theme::ThemeMode::Light,
                    vertical_tabs: false,
                    split_view_active: false,
                    active_download_count: 2,
                    has_downloads: true,
                    has_media: false,
                    media_playing_count: 0,
                    media_pip_active: false,
                    toolbar_pins: pins,
                    find_bar_open: true,
                    palette_open: false,
                    quick_panel_kind: None,
                    menu_open: false,
                    pressed_toolbar_btn: Some(ChromeHit::QuickAccess(QuickAction::Settings)),
                    focused_toolbar_btn: Some(ChromeHit::QuickAccess(QuickAction::Downloads)),
                };
                for palette in [&palette_light, &palette_dark] {
                    let mut pm = Pixmap::new(w as u32, CHROME_HEIGHT as u32).unwrap();
                    draw_toolbar(
                        &mut pm,
                        w,
                        &chrome,
                        &[],
                        Some(ChromeHit::QuickAccess(QuickAction::Settings)),
                        1.0,
                        w,
                        palette,
                    );
                    let painted = pm.pixels().iter().any(|p| p.alpha() > 0);
                    assert!(painted);
                }
            }
        }
    }

    #[test]
    fn a11y_toolbar_controls_map_real_layout_and_skip_stale_or_disabled_actions() {
        use crate::a11y::*;
        use std::collections::HashSet;

        for hit in [
            ChromeHit::Back,
            ChromeHit::Forward,
            ChromeHit::Refresh,
            ChromeHit::Home,
            ChromeHit::FindToggle,
            ChromeHit::SearchAction,
            ChromeHit::Bookmark,
            ChromeHit::QuickAccess(QuickAction::TabSearch),
            ChromeHit::QuickAccess(QuickAction::Downloads),
            ChromeHit::QuickAccess(QuickAction::Settings),
            ChromeHit::QuickAccess(QuickAction::History),
            ChromeHit::Media,
            ChromeHit::Extension(0),
            ChromeHit::Extension(7),
            ChromeHit::Vault,
            ChromeHit::Profile,
            ChromeHit::Menu,
        ] {
            let id = hit.a11y_node_id().expect("node id mapped");
            assert_eq!(BrowserApp::a11y_node_to_chrome_hit(id), Some(hit));
        }
        assert_eq!(ChromeHit::Extension(8).a11y_node_id(), None);
        assert_eq!(BrowserApp::a11y_node_to_chrome_hit(EXT_ID_BASE + EXT_ID_COUNT), None);

        let pins = ToolbarPins::default();
        let wide_layout = toolbar_layout(1024.0, 8, pins);
        let chrome = ChromeSnapshot {
            title: "Test".to_string(),
            url: "https://example.com".to_string(),
            url_bar_text: String::new(),
            url_bar_focused: false,
            url_selection: None,
            url_cursor_char: 0,
            can_back: false,
            can_forward: true,
            loading: false,
            zoom_percent: DEFAULT_ZOOM_PERCENT,
            bookmarked: true,
            tabs: Vec::new(),
            active_tab_index: 0,
            incognito: false,
            user_display_name: "Kutay".to_string(),
            user_avatar_color: 0x4285F4,
            user_signed_in: false,
            vault_state: crate::vault_locker::VaultLockState::Uninitialized,
            bookmarks_bar_open: false,
            toolbar_extensions: (0..8)
                .map(|i| ToolbarExtensionInfo {
                    name: if i == 0 {
                        "uBlock Origin".to_string()
                    } else {
                        format!("Ext {i}")
                    },
                    path: PathBuf::new(),
                })
                .collect(),
            is_maximized: false,
            theme_mode: crate::theme::ThemeMode::Light,
            vertical_tabs: false,
            split_view_active: false,
            active_download_count: 1,
            has_downloads: true,
            has_media: false,
            media_playing_count: 0,
            media_pip_active: false,
            toolbar_pins: pins,
            find_bar_open: false,
            palette_open: false,
            quick_panel_kind: None,
            menu_open: false,
            pressed_toolbar_btn: None,
            focused_toolbar_btn: Some(ChromeHit::Extension(0)),
        };

        let controls = BrowserApp::build_a11y_toolbar_controls(
            &chrome,
            &wide_layout,
            chrome.focused_toolbar_btn,
        );
        let unique_ids: HashSet<u64> = controls.iter().map(|c| c.id).collect();
        assert_eq!(unique_ids.len(), controls.len());

        let search_ctrl = controls.iter().find(|c| c.id == BTN_SEARCH_ACTION_ID).unwrap();
        assert_eq!(search_ctrl.bounds, wide_layout.search_action.unwrap().to_f64_tuple());
        let bm_ctrl = controls.iter().find(|c| c.id == BTN_BOOKMARK_ID).unwrap();
        assert_eq!(bm_ctrl.bounds, wide_layout.bookmark.unwrap().to_f64_tuple());
        assert!(bm_ctrl.selected);
        assert!(bm_ctrl.label.contains("Yer iminden kaldır"));
        let ext0 = controls.iter().find(|c| c.id == EXT_ID_BASE).unwrap();
        assert_eq!(ext0.label, "Uzantı: uBlock Origin");
        assert_eq!(ext0.bounds, wide_layout.extensions[0].to_f64_tuple());
        assert!(ext0.focused);

        let state = ChromeA11yState {
            snapshot: ChromeA11ySnapshot {
                scale: 1.0,
                menu_focused: false,
                window_title: "OxiBrowser".to_string(),
                url_value: chrome.url.clone(),
                url_focused: false,
                url_bounds: wide_layout.url_bar.to_f64_tuple(),
                tabs: Vec::new(),
                back_bounds: wide_layout.back.to_f64_tuple(),
                forward_bounds: wide_layout.forward.to_f64_tuple(),
                reload_bounds: wide_layout.refresh.to_f64_tuple(),
                home_bounds: wide_layout.home.unwrap().to_f64_tuple(),
                new_tab_bounds: (0.0, 8.0, 28.0, 28.0),
                menu_bounds: wide_layout.menu.to_f64_tuple(),
                tablist_bounds: (0.0, 0.0, 800.0, TAB_STRIP_HEIGHT as f64),
            },
            tab_scroll: A11yTabScrollControls {
                left: Some(A11yTabScrollButton {
                    bounds: (10.0, 10.0, 24.0, 24.0),
                    enabled: false,
                }),
                right: Some(A11yTabScrollButton {
                    bounds: (700.0, 10.0, 24.0, 24.0),
                    enabled: true,
                }),
            },
            toolbar_controls: controls,
            focused_node_id: Some(EXT_ID_BASE),
        };
        assert!(!BrowserApp::is_actionable_a11y_toolbar_control(&state, BTN_BACK_ID));
        assert!(!BrowserApp::is_actionable_a11y_toolbar_control(&state, BTN_QUICK_HISTORY_ID));
        assert!(BrowserApp::is_actionable_a11y_toolbar_control(&state, BTN_SEARCH_ACTION_ID));
        assert!(BrowserApp::is_actionable_a11y_toolbar_control(&state, BTN_BOOKMARK_ID));
        assert!(BrowserApp::is_actionable_a11y_toolbar_control(&state, EXT_ID_BASE));
        assert!(!BrowserApp::is_actionable_a11y_tab_scroll(&state, BTN_TAB_SCROLL_LEFT_ID));
        assert!(BrowserApp::is_actionable_a11y_tab_scroll(&state, BTN_TAB_SCROLL_RIGHT_ID));

        // Narrow layout hides TabSearch & Extension(7): no dangling focus in emitted tree.
        let narrow_layout = toolbar_layout(800.0, 8, pins);
        let narrow_controls = BrowserApp::build_a11y_toolbar_controls(
            &chrome,
            &narrow_layout,
            Some(ChromeHit::Extension(7)),
        );
        assert!(!narrow_controls.iter().any(|c| c.id == EXT_ID_BASE + 7));
        assert!(!narrow_controls.iter().any(|c| c.id == BTN_QUICK_TAB_SEARCH_ID));
        let narrow_state = ChromeA11yState {
            toolbar_controls: narrow_controls,
            focused_node_id: Some(EXT_ID_BASE + 7),
            ..state
        };
        let tree = build_chrome_a11y_tree_full(&narrow_state);
        assert!(tree.nodes.iter().any(|(id, _)| *id == tree.focus));
        assert_ne!(tree.focus, accesskit::NodeId(EXT_ID_BASE + 7));
    }

    #[test]
    fn hit_test_matches_find_bar_when_open_and_ignores_when_closed() {
        let w = 1200.0;
        let r = find_bar::FindBarRects::compute(w, CHROME_HEIGHT);

        assert_eq!(
            hit_test(r.input_x + 12.0, r.input_y + 12.0, w, 1, 0, false),
            None
        );
        assert_eq!(
            hit_test(r.input_x + 12.0, r.input_y + 12.0, w, 1, 0, true),
            Some(ChromeHit::FindInput)
        );
        assert_eq!(
            hit_test(r.prev_x + 10.0, r.prev_y + 10.0, w, 1, 0, true),
            Some(ChromeHit::FindPrev)
        );
        assert_eq!(
            hit_test(r.next_x + 10.0, r.next_y + 10.0, w, 1, 0, true),
            Some(ChromeHit::FindNext)
        );
        assert_eq!(
            hit_test(r.close_x + 10.0, r.close_y + 10.0, w, 1, 0, true),
            Some(ChromeHit::FindClose)
        );
    }

    #[test]
    fn hit_test_matches_multiple_tab_close_and_new_tab_buttons() {
        let w = 1200.0;
        // max_tab_w = clamp(264, 120, 220) = 220, tab 0: 10..230, tab 1: 232..452, plus: 456..482
        assert_eq!(hit_test(216.0, 20.0, w, 2, 1, false), Some(ChromeHit::CloseTab(0)));
        assert_eq!(hit_test(438.0, 20.0, w, 2, 1, false), Some(ChromeHit::CloseTab(1)));
        assert_eq!(hit_test(468.0, 20.0, w, 2, 1, false), Some(ChromeHit::NewTab));
        assert_eq!(hit_test_tab(80.0, 20.0, 2, 1, w), Some(0));
        assert_eq!(hit_test_tab(300.0, 20.0, 2, 1, w), Some(1));
    }

    #[test]
    fn hit_test_matches_win11_caption_controls() {
        let w = 1200.0;
        let cap_start = w - CAPTION_AREA_WIDTH;
        assert_eq!(hit_test(cap_start + 10.0, 20.0, w, 1, 0, false), Some(ChromeHit::WinMinimize));
        assert_eq!(
            hit_test(cap_start + CAPTION_BTN_WIDTH + 10.0, 20.0, w, 1, 0, false),
            Some(ChromeHit::WinMaximize)
        );
        assert_eq!(
            hit_test(cap_start + CAPTION_BTN_WIDTH * 2.0 + 10.0, 20.0, w, 1, 0, false),
            Some(ChromeHit::WinClose)
        );
        // Below tab strip should not match caption buttons
        assert_ne!(hit_test(w - 10.0, TAB_STRIP_HEIGHT + 10.0, w, 1, 0, false), Some(ChromeHit::WinClose));
    }

    #[test]
    fn hit_test_resize_edge_detects_edges_and_respects_maximized_and_caption_zone() {
        let w = 1200.0;
        let h = 800.0;
        assert_eq!(hit_test_resize_edge(0.0, 0.0, w, h, true), None);
        assert_eq!(hit_test_resize_edge(2.0, 2.0, w, h, false), Some(ResizeDirection::NorthWest));
        assert_eq!(hit_test_resize_edge(2.0, 400.0, w, h, false), Some(ResizeDirection::West));
        assert_eq!(hit_test_resize_edge(1198.0, 400.0, w, h, false), Some(ResizeDirection::East));
        assert_eq!(hit_test_resize_edge(600.0, 2.0, w, h, false), Some(ResizeDirection::North));
        assert_eq!(hit_test_resize_edge(600.0, 798.0, w, h, false), Some(ResizeDirection::South));
        assert_eq!(hit_test_resize_edge(2.0, 798.0, w, h, false), Some(ResizeDirection::SouthWest));
        assert_eq!(hit_test_resize_edge(1198.0, 798.0, w, h, false), Some(ResizeDirection::SouthEast));
        // Top-right caption zone stays clickable (not resize)
        assert_eq!(hit_test_resize_edge(w - 20.0, 3.0, w, h, false), None);
        assert_eq!(hit_test_resize_edge(600.0, 400.0, w, h, false), None);
    }

    #[test]
    fn tab_strip_drag_zone_allows_empty_space_and_blocks_controls() {
        let w = 1200.0;
        assert!(is_tab_strip_drag_zone(700.0, 20.0, w, 2, 0));
        // Over tab 0
        assert!(!is_tab_strip_drag_zone(80.0, 20.0, w, 2, 0));
        // Over '+' new tab button
        assert!(!is_tab_strip_drag_zone(468.0, 20.0, w, 2, 0));
        // Over caption controls
        assert!(!is_tab_strip_drag_zone(w - 20.0, 20.0, w, 2, 0));
        // Below tab strip
        assert!(!is_tab_strip_drag_zone(700.0, TAB_STRIP_HEIGHT + 5.0, w, 2, 0));
    }

    #[test]
    fn webview_bounds_scale_properly_on_hidpi() {
        let rect = BrowserApp::webview_bounds_for(2400, 1600, 2.0, CHROME_HEIGHT as f64, 0.0);
        let pos: WryLogicalPosition<f64> = rect.position.to_logical(1.0);
        let size: WryLogicalSize<f64> = rect.size.to_logical(1.0);
        assert!((pos.x - 0.0).abs() < 0.01);
        assert!((pos.y - CHROME_HEIGHT as f64).abs() < 0.01);
        assert!((size.width - 1200.0).abs() < 0.01);
        assert!((size.height - (800.0 - CHROME_HEIGHT as f64)).abs() < 0.01);
    }

    #[test]
    fn webview_bounds_reserve_logical_sidebar_width_on_hidpi() {
        let rect = BrowserApp::webview_bounds_for(2400, 1600, 2.0, 0.0, 180.0);
        let pos: WryLogicalPosition<f64> = rect.position.to_logical(1.0);
        let size: WryLogicalSize<f64> = rect.size.to_logical(1.0);
        assert_eq!(pos.x, 180.0);
        assert_eq!(size.width, 1020.0);
    }

    #[test]
    fn webview_bounds_adjust_for_find_bar_and_autofill_banner() {
        let closed = BrowserApp::webview_bounds_for(1200, 800, 1.0, CHROME_HEIGHT as f64, 0.0);
        let find_only = BrowserApp::webview_bounds_for(
            1200,
            800,
            1.0,
            (CHROME_HEIGHT + FIND_BAR_HEIGHT) as f64,
            0.0,
        );
        let bh = crate::autofill_banner::AUTOFILL_BANNER_HEIGHT;
        let both = BrowserApp::webview_bounds_for(
            1200,
            800,
            1.0,
            (CHROME_HEIGHT + FIND_BAR_HEIGHT + bh) as f64,
            0.0,
        );
        let closed_pos: WryLogicalPosition<f64> = closed.position.to_logical(1.0);
        let closed_size: WryLogicalSize<f64> = closed.size.to_logical(1.0);
        let find_pos: WryLogicalPosition<f64> = find_only.position.to_logical(1.0);
        let find_size: WryLogicalSize<f64> = find_only.size.to_logical(1.0);
        let both_pos: WryLogicalPosition<f64> = both.position.to_logical(1.0);
        let both_size: WryLogicalSize<f64> = both.size.to_logical(1.0);

        assert!((find_pos.y - closed_pos.y - FIND_BAR_HEIGHT as f64).abs() < 0.01);
        assert!((closed_size.height - find_size.height - FIND_BAR_HEIGHT as f64).abs() < 0.01);
        assert!((both_pos.y - (CHROME_HEIGHT + FIND_BAR_HEIGHT + bh) as f64).abs() < 0.01);
        assert!(
            (both_size.height - (800.0 - (CHROME_HEIGHT + FIND_BAR_HEIGHT + bh) as f64)).abs()
                < 0.01
        );
    }

    #[test]
    fn internal_ipc_source_rejects_external_origins() {
        assert!(is_internal_ipc_source(""));
        assert!(is_internal_ipc_source("about:blank"));
        assert!(is_internal_ipc_source("data:text/html,hi"));
        assert!(!is_internal_ipc_source("https://example.com"));
        assert!(!is_internal_ipc_source("http://evil.example/page"));
    }

    #[test]
    fn html_fullscreen_state_handles_html_user_tab_switch_and_maximize_restore() {
        let mut st = FullscreenState::default();
        assert!(!st.is_active());

        // Büyütülmüş pencereden HTML5 fullscreen'e giriş/çıkış maximize durumunu korur
        assert_eq!(st.set_html(1, true, true), (true, true, false));
        assert!(st.is_active());
        assert_eq!(st.set_html(1, false, false), (true, false, true));
        assert!(!st.is_active());

        // F11 açıkken HTML5 çıkışı F11'i kapatmaz
        st.enter_user(true);
        assert_eq!(st.set_html(2, true, false), (false, true, false));
        assert_eq!(st.set_html(2, false, false), (false, true, false));
        assert!(st.is_active());
        assert_eq!(st.exit_all(), (None, true));
        assert!(!st.is_active());

        // Başka sekmeye geçişte yalnızca HTML5 tam ekranı kapanır
        assert_eq!(st.set_html(3, true, true), (true, true, false));
        assert_eq!(st.clear_html_if_other_tab(Some(3)), (false, None, false));
        assert_eq!(st.clear_html_if_other_tab(Some(4)), (true, Some(3), true));
        assert!(!st.is_active());

        // Arka plan sekmesi çıkış sinyali aktif sekmenin tam ekranını bozmaz
        assert_eq!(st.set_html(5, true, false), (true, true, false));
        assert_eq!(st.set_html(6, false, false), (false, true, false));
        assert!(st.is_active());
    }

    #[test]
    fn html_fullscreen_source_and_init_script_guards() {
        assert!(is_authorized_html_fullscreen_source("https://www.youtube.com/watch?v=abc"));
        assert!(is_authorized_html_fullscreen_source("http://127.0.0.1:8080/video"));
        assert!(!is_authorized_html_fullscreen_source("file:///C:/evil.html"));
        assert!(!is_authorized_html_fullscreen_source("javascript:alert(1)"));
        let script = build_tab_init_script(false, crate::cookies::CookiePolicyMode::AllowAll);
        assert!(script.contains("fullscreenchange"));
        assert!(script.contains("webkitfullscreenchange"));
        assert!(script.contains("html-fullscreen"));
    }

    #[test]
    fn authorized_vault_ipc_requires_about_vault_tab_and_blocks_file_origin() {
        assert!(is_authorized_vault_ipc("", Some("about:vault")));
        assert!(is_authorized_vault_ipc("about:blank", Some("about:vault")));
        assert!(is_authorized_vault_ipc("data:text/html,ok", Some("about:vault")));
        assert!(!is_authorized_vault_ipc("file:///C:/evil.html", Some("about:vault")));
        assert!(!is_authorized_vault_ipc("https://evil.example", Some("about:vault")));
        assert!(!is_authorized_vault_ipc("data:text/html,evil", Some("about:welcome")));
        assert!(!is_authorized_vault_ipc("about:blank", Some("https://example.com")));
        assert!(!is_authorized_vault_ipc("", None));
    }

    #[test]
    fn start_page_and_settings_ipc_and_custom_download_target_work() {
        assert!(is_authorized_start_page_ipc("about:blank", Some("about:welcome")));
        assert!(is_authorized_start_page_ipc("", Some("about:welcome")));
        assert!(!is_authorized_start_page_ipc("file:///C:/a.html", Some("about:welcome")));
        assert!(!is_authorized_start_page_ipc("https://evil.com", Some("about:welcome")));
        assert!(!is_authorized_start_page_ipc("about:blank", Some("https://evil.com")));
        assert!(!is_authorized_start_page_ipc("about:blank", Some("about:settings")));

        assert!(is_authorized_settings_ipc("about:blank", Some("about:settings")));
        assert!(!is_authorized_settings_ipc("file:///C:/a.html", Some("about:settings")));
        assert!(is_authorized_extensions_ipc("about:blank", Some("about:extensions")));
        assert!(!is_authorized_extensions_ipc("https://chromewebstore.google.com/", Some("about:extensions")));
        assert!(!is_authorized_extensions_ipc("about:blank", Some("about:settings")));
        assert!(!is_authorized_settings_ipc("about:blank", Some("about:welcome")));
        assert!(!is_authorized_settings_ipc("about:blank", None));

        let custom_dir = PathBuf::from(r"C:\CustomDownloads");
        let target = download_target_for_url(
            "https://example.com/files/doc.pdf",
            Path::new("doc.pdf"),
            &custom_dir,
        );
        assert_eq!(target, custom_dir.join("doc.pdf"));
    }

    #[test]
    fn toolbar_pin_actions_require_settings_context() {
        for action in ["about:action/toggle-toolbar-pin/history", "about:action/reset-toolbar-pins"] {
            assert!(is_authorized_internal_nav_ipc("about:blank", Some("about:settings"), action));
            for url in ["about:welcome", "about:settings2", "https://example.org/"] {
                assert!(!allow_internal_navigation(Some(url), action));
            }
        }
    }

    #[test]
    fn allow_internal_navigation_blocks_external_tabs_and_allows_about_tabs() {
        for action in ["about:show-download-1-key", "about:delete-download-0-key",
                       "about:refresh-downloads", "about:clear-completed-downloads"] {
            assert!(allow_internal_navigation(Some("about:downloads"), action));
            assert!(!allow_internal_navigation(Some("about:settings"), action));
            assert!(!allow_internal_navigation(Some("https://example.org/"), action));
        }
        assert!(allow_internal_navigation(Some("about:welcome"), "about:history"));
        assert!(allow_internal_navigation(Some("about:history?q=rust"), "about:clear-history-hour"));
        assert!(allow_internal_navigation(Some("about:account"), "about:account-signout"));
        assert!(!allow_internal_navigation(Some("https://evil.example"), "about:clear-history-all"));
        assert!(!allow_internal_navigation(Some("http://localhost:8080"), "about:account-signout"));
        assert!(!allow_internal_navigation(Some("file:///C:/evil.html"), "about:clear-passwords"));
        assert!(!allow_internal_navigation(Some("https://evil.example/about:welcome"), "about:delete-password-0"));
        assert!(!allow_internal_navigation(Some("data:text/html,hi"), "about:clear-cookies"));
        assert!(!allow_internal_navigation(None, "about:clear-history"));
        assert!(!allow_internal_navigation(Some("about:welcome"), "https://example.com"));
        assert!(!allow_internal_navigation(Some("about:welcome"), "about:blank"));
        assert!(!allow_internal_navigation(Some("about:blank"), "about:history"));
    }

    #[test]
    fn authorized_internal_nav_ipc_blocks_file_and_external_iframes() {
        assert!(is_authorized_internal_nav_ipc(
            "about:blank",
            Some("about:account"),
            "about:account-signout"
        ));
        assert!(is_authorized_internal_nav_ipc(
            "",
            Some("about:import"),
            "about:import-all-0"
        ));
        assert!(!is_authorized_internal_nav_ipc(
            "file:///C:/evil.html",
            Some("about:welcome"),
            "about:clear-history-all"
        ));
        assert!(!is_authorized_internal_nav_ipc(
            "about:blank",
            Some("https://evil.com"),
            "about:clear-history-all"
        ));
        assert!(!is_authorized_internal_nav_ipc(
            "data:text/html,x",
            Some("https://evil.com"),
            "about:import-all-0"
        ));
        assert!(!is_authorized_internal_nav_ipc(
            "https://evil.com",
            Some("about:welcome"),
            "about:clear-history-all"
        ));
        assert!(!is_authorized_internal_nav_ipc(
            "about:blank",
            Some("about:blank"),
            "about:clear-history-all"
        ));
        assert!(is_authorized_internal_nav_ipc(
            "about:blank",
            Some("about:downloads"),
            "about:delete-download-0-0123456789abcdef"
        ));
        assert!(is_authorized_downloads_ipc("about:blank", Some("about:downloads")));
        assert!(is_authorized_downloads_ipc("", Some("about:downloads")));
        assert!(is_authorized_downloads_ipc("data:text/html,ok", Some("about:downloads")));
        assert!(!is_authorized_downloads_ipc("file:///C:/evil.html", Some("about:downloads")));
        assert!(!is_authorized_downloads_ipc("https://evil.example/", Some("about:downloads")));
        assert!(!is_authorized_downloads_ipc("about:blank", Some("about:settings")));
        assert!(!is_authorized_downloads_ipc("about:blank", Some("https://evil.example/")));
        assert!(!is_authorized_downloads_ipc("about:blank", None));
        // Faz 50: about:bookmarks kaynak sayfa ve dış çerçeve ret testleri
        assert!(allow_internal_navigation(Some("about:bookmarks"), "about:bookmark-edit"));
        assert!(!allow_internal_navigation(Some("about:settings"), "about:bookmark-edit"));
        assert!(!allow_internal_navigation(Some("about:history"), "about:bookmark-edit"));
        assert!(!allow_internal_navigation(Some("https://evil.example/"), "about:bookmark-edit"));
        assert!(!allow_internal_navigation(Some("about:blank"), "about:bookmark-edit"));
        assert!(is_authorized_internal_nav_ipc("about:blank", Some("about:bookmarks"), "about:bookmark-edit"));
        assert!(!is_authorized_internal_nav_ipc("about:blank", Some("about:settings"), "about:bookmark-edit"));
        assert!(!is_authorized_internal_nav_ipc("file:///C:/evil.html", Some("about:bookmarks"), "about:bookmark-edit"));
        assert!(!is_authorized_internal_nav_ipc("data:text/html,hi", Some("https://evil.example/"), "about:bookmark-edit"));
        assert!(is_authorized_bookmarks_ipc("about:blank", Some("about:bookmarks")));
        assert!(is_authorized_bookmarks_ipc("", Some("about:bookmarks")));
        assert!(is_authorized_bookmarks_ipc("data:text/html,ok", Some("about:bookmarks")));
        assert!(!is_authorized_bookmarks_ipc("file:///C:/evil.html", Some("about:bookmarks")));
        assert!(!is_authorized_bookmarks_ipc("https://evil.example/", Some("about:bookmarks")));
        assert!(!is_authorized_bookmarks_ipc("about:blank", Some("about:settings")));
        assert!(!is_authorized_bookmarks_ipc("about:blank", Some("https://evil.example/")));
        assert!(!is_authorized_bookmarks_ipc("about:blank", None));
        // Etkin sekme, güncel revizyon ve preview.tab_id doğrulaması
        assert!(validate_bookmark_ipc_precondition("import-html-pick", true, true, Some(3), 3, None, 7).is_ok());
        assert!(validate_bookmark_ipc_precondition("import-html-pick", true, true, Some(2), 3, None, 7).is_err());
        assert!(validate_bookmark_ipc_precondition("import-html-pick", true, true, None, 3, None, 7).is_err());
        assert!(validate_bookmark_ipc_precondition("import-html-pick", false, true, Some(3), 3, None, 7).is_err());
        assert!(validate_bookmark_ipc_precondition("import-html-cancel", true, true, Some(3), 3, Some(7), 7).is_ok());
        assert!(validate_bookmark_ipc_precondition("import-html-cancel", true, true, Some(3), 3, Some(9), 7).is_err());
        assert!(validate_bookmark_ipc_precondition("import-html-cancel", true, true, Some(3), 3, None, 7).is_err());
        assert!(validate_bookmark_ipc_precondition("import-html-cancel", true, true, Some(2), 3, Some(7), 7).is_err());
        assert!(validate_bookmark_ipc_precondition("export-html", false, true, Some(3), 3, None, 7).is_err());
        assert!(validate_bookmark_ipc_precondition("export-html", true, false, Some(3), 3, None, 7).is_err());
        // Taşma penceresi pencere sınırına sıkıştırma ve gerçek satır sayısı hesabı
        assert_eq!(clamp_popup_x_to_window(900, 100, 800, 280), 616);
        assert_eq!(clamp_popup_x_to_window(50, 100, 800, 280), 104);
        assert_eq!(clamp_popup_x_to_window(120, 100, 200, 280), 100);
        let h_10 = chrome_menu::overflow_menu_height(10, 20);
        assert_eq!(overflow_actual_max_rows(h_10 as u32, 1.0, 20), 10);
        assert_eq!(overflow_actual_max_rows((h_10 * 1.5).round() as u32, 1.5, 20), 10);
        assert_eq!(overflow_actual_max_rows(120, 1.0, 20), 1);
        assert_eq!(overflow_actual_max_rows(445, 1.2, 20), 10);
        assert!(is_valid_download_action_key("0-0123456789abcdef"));
        assert!(is_valid_download_action_key("123-fedcba9876543210"));
        assert!(!is_valid_download_action_key("0-0123456789ABCDEF"));
        assert!(!is_valid_download_action_key("0-short"));
        assert!(!is_valid_download_action_key("-0123456789abcdef"));
        assert!(!is_valid_download_action_key("0-0123456789abcdef;alert(1)"));
        assert_eq!(select_download_bridge_mode(true, None), DownloadBridgeMode::NativeWebView2);
        assert_eq!(select_download_bridge_mode(true, Some(true)), DownloadBridgeMode::NativeWebView2);
        assert_eq!(select_download_bridge_mode(true, Some(false)), DownloadBridgeMode::WryFallback);
        assert_eq!(select_download_bridge_mode(false, Some(true)), DownloadBridgeMode::WryFallback);
        let escaped_json = serialize_json_for_script(&"</script>\u{2028}\u{2029}").unwrap();
        assert!(!escaped_json.contains('<'));
        assert!(!escaped_json.contains('\u{2028}'));
        assert!(!escaped_json.contains('\u{2029}'));
        #[cfg(windows)]
        {
            assert_eq!(
                simplify_windows_path(Path::new(r"\\?\C:\Downloads\file.bin")).as_ref(),
                Path::new(r"C:\Downloads\file.bin")
            );
            assert_eq!(
                simplify_windows_path(Path::new(r"C:\Downloads\file.bin")).as_ref(),
                Path::new(r"C:\Downloads\file.bin")
            );
            use webview2_com::Microsoft::Web::WebView2::Win32::*;
            assert_eq!(
                map_webview2_interrupt_reason(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED),
                DownloadInterruptReason::UserCanceled
            );
            assert_eq!(
                map_webview2_interrupt_reason(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED),
                DownloadInterruptReason::NetworkDisconnected
            );
            assert_eq!(
                map_webview2_interrupt_reason(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE),
                DownloadInterruptReason::FileNoSpace
            );
            assert_eq!(
                map_webview2_interrupt_reason(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_DOWNLOAD_PROCESS_CRASHED),
                DownloadInterruptReason::DownloadProcessCrashed
            );
        }
    }

    #[test]
    fn background_navigate_tab_restores_active_tab_on_disk_and_syncs_extensions() {
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-ui-bg-nav-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let profile_path = dir.join("profile.json");

        let mut browser = Browser::with_profile(
            crate::browser::ProfileStore::load_from_path(profile_path.clone()),
        );
        let bg_id = browser.new_tab("about:settings");
        let active_id = browser.new_tab("about:history");
        browser.switch_to_tab_id(active_id);
        browser.persist_session();
        browser.profile.flush().unwrap();
        assert_eq!(browser.profile.data.active_tab, 1);

        let res = BrowserApp::navigate_background_tab_in_browser(&mut browser, bg_id, "about:adblock-toggle");
        let (target, synced_ext_dir, vt_change) = res.expect("arka plan gezinme başarılı olmalı");
        assert!(matches!(target, NavigationTarget::Html { url, .. } if url == "about:settings"));
        assert!(synced_ext_dir.is_some(), "uzantı/uBOL durumu değiştiğinde dizin eşitlenmeli");
        assert!(vt_change.is_none());
        assert_eq!(browser.active_tab_id(), Some(active_id));
        assert_eq!(browser.profile.data.active_tab, 1);

        browser.profile.flush().unwrap();
        let reloaded = crate::browser::ProfileStore::load_from_path(profile_path);
        assert_eq!(reloaded.data.active_tab, 1);
        assert_eq!(reloaded.data.session_tabs.len(), 2);
        assert_eq!(reloaded.data.session_tabs[0].url, "about:settings");
        assert_eq!(reloaded.data.session_tabs[1].url, "about:history");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn js_string_escapes_script_and_line_separators() {
        let escaped = js_string("a\"b\\c\n</script>\u{2028}\u{2029}");
        assert!(!escaped.contains("</script>"));
        assert!(escaped.contains("\\u003c/script>"));
        assert!(escaped.contains("\\u2028"));
        assert!(escaped.contains("\\u2029"));
    }

    #[test]
    fn sanitize_filename_strips_windows_reserved_chars() {
        assert_eq!(sanitize_filename("a/b\\c:d*e?f\"g<h>i|j.pdf"), "a_b_c_d_e_f_g_h_i_j.pdf");
        assert_eq!(sanitize_filename("   "), "download");
        assert_eq!(sanitize_filename("."), "download");
        assert_eq!(sanitize_filename(".."), "download");
        assert_eq!(sanitize_filename("..."), "download");
        assert_eq!(sanitize_filename("CON"), "_CON");
        assert_eq!(sanitize_filename("con.txt"), "_con.txt");
        assert_eq!(sanitize_filename("CON .txt"), "_CON .txt");
        assert_eq!(sanitize_filename("nul .doc"), "_nul .doc");
        assert_eq!(sanitize_filename("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_filename("LPT9.log"), "_LPT9.log");
        assert_eq!(sanitize_filename("file\x00\x1f\x7fname.bin"), "file___name.bin");
        assert_eq!(sanitize_filename("../../etc/passwd"), "_.._etc_passwd");
    }

    #[test]
    fn sanitize_filename_truncates_utf8_safely() {
        let long = "ş".repeat(250);
        let out = sanitize_filename(&long);
        assert_eq!(out.chars().count(), 180);
    }

    #[test]
    fn blit_pixmap_rows_to_xrgb_packs_rgb_and_respects_row_limit() {
        let mut src = Pixmap::new(3, 3).unwrap();
        // Set pixel (0,0) = (R=0x11, G=0x22, B=0x33, A=0xFF)
        let data = src.data_mut();
        data[0] = 0x11;
        data[1] = 0x22;
        data[2] = 0x33;
        data[3] = 0xFF;
        // Set pixel (0,2) = (R=0xAA, G=0xBB, B=0xCC, A=0xFF)
        let row2 = 2 * 3 * 4;
        data[row2] = 0xAA;
        data[row2 + 1] = 0xBB;
        data[row2 + 2] = 0xCC;
        data[row2 + 3] = 0xFF;

        let mut dst = vec![0xDEADBEEFu32; 4 * 3];
        blit_pixmap_rows_to_xrgb(&src, &mut dst, 4, 2);

        assert_eq!(dst[0], 0x00112233);
        // Row 2 was excluded by `rows = 2`
        assert_eq!(dst[2 * 4], 0xDEADBEEF);
    }

    #[cfg(test)]
    fn hit_test(
        mx: f32,
        my: f32,
        logical_width: f32,
        tab_count: usize,
        active_tab: usize,
        find_bar_open: bool,
    ) -> Option<ChromeHit> {
        hit_test_at(mx, my, logical_width, tab_count, active_tab, find_bar_open, CHROME_HEIGHT, 0)
    }

    #[test]
    fn parse_shortcut_action_accepts_known_actions() {
        let known = [
            "incognito-tab",
            "focus-url",
            "new-tab",
            "reopen-tab",
            "close-tab",
            "bookmark",
            "toggle-bookmarks-bar",
            "history",
            "devtools",
            "find",
            "reload",
            "next-tab",
            "prev-tab",
            "tab-1",
            "tab-2",
            "tab-3",
            "tab-4",
            "tab-5",
            "tab-6",
            "tab-7",
            "tab-8",
            "tab-9",
            "back",
            "forward",
            "lock-vault",
            "command-palette",
            "tab-search",
            "toolbar-focus",
            "downloads",
            "settings",
            "toggle-vertical-tabs",
            "toggle-split-view",
        ];
        for action in known {
            assert_eq!(parse_shortcut_action(action), Some(action));
        }
    }

    #[test]
    fn chrome_layer_layout_keeps_top_chrome_constant_for_floating_omnibox() {
        let base = ChromeLayerLayout::compute(false, false, 0, false, false);
        assert!((base.top_chrome_height - CHROME_HEIGHT).abs() < 0.01);

        let with_omnibox = ChromeLayerLayout::compute(false, false, 5, false, false);
        assert!((with_omnibox.top_chrome_height - CHROME_HEIGHT).abs() < 0.01);
        assert!((with_omnibox.find_bar_y - CHROME_HEIGHT).abs() < 0.01);

        let full = ChromeLayerLayout::compute(true, true, 3, true, true);
        let banner_h = crate::autofill_banner::AUTOFILL_BANNER_HEIGHT;

        assert!((full.bookmarks_bar_y - CHROME_HEIGHT).abs() < 0.01);
        assert!((full.menu_y - (CHROME_HEIGHT + BOOKMARKS_BAR_HEIGHT)).abs() < 0.01);
        assert!((full.omnibox_y - full.menu_y).abs() < 0.01);
        assert!((full.find_bar_y - full.omnibox_y).abs() < 0.01);
        assert!((full.banner_y - (full.find_bar_y + FIND_BAR_HEIGHT)).abs() < 0.01);
        assert!((full.top_chrome_height - (full.banner_y + banner_h)).abs() < 0.01);
    }

    #[test]
    fn parse_shortcut_action_rejects_unknown_actions() {
        assert_eq!(parse_shortcut_action(""), None);
        assert_eq!(parse_shortcut_action("exec-shell"), None);
        assert_eq!(parse_shortcut_action("clear-data"), None);
        assert_eq!(parse_shortcut_action("FOCUS-URL"), None);
        assert_eq!(parse_shortcut_action("javascript:alert(1)"), None);
    }

    #[test]
    fn same_http_origin_allows_matching_origin_and_blocks_spoofing() {
        assert!(same_http_origin(
            "https://example.com/page?a=1",
            "https://example.com/other"
        ));
        assert!(same_http_origin(
            "https://example.com:443/",
            "https://example.com/dashboard"
        ));
        assert!(same_http_origin(
            "http://localhost:8080/a",
            "http://localhost:8080/b"
        ));

        let blocked = [
            ("https://evil.com/", "https://example.com/"),
            ("https://evil.example.com/", "https://example.com/"),
            ("https://example.com:8443/", "https://example.com/"),
            ("http://example.com/", "https://example.com/"),
            ("file:///C:/evil.html", "https://example.com/"),
            ("data:text/html,<script>alert(1)</script>", "https://example.com/"),
            ("about:blank", "https://example.com/"),
            ("javascript:alert(1)", "https://example.com/"),
            ("https://example.com/", "about:settings"),
            ("", "https://example.com/"),
        ];
        for (src, tab) in blocked {
            assert!(
                !same_http_origin(src, tab),
                "expected blocked: src={src:?}, tab={tab:?}"
            );
        }
    }

    #[test]
    fn build_tab_init_script_decouples_cookie_guard_from_adblock() {
        use crate::cookies::CookiePolicyMode;

        let both = build_tab_init_script(true, CookiePolicyMode::StandardBlockTrackers);
        assert!(both.contains("data-oxibrowser-adblock"));
        assert!(both.contains("__oxiTrackerGuardInstalled"));
        assert!(both.contains("TRACKER_COOKIE_PREFIXES"));

        let cookies_only = build_tab_init_script(false, CookiePolicyMode::StandardBlockTrackers);
        assert!(!cookies_only.contains("data-oxibrowser-adblock"));
        assert!(cookies_only.contains("__oxiTrackerGuardInstalled"));
        assert!(cookies_only.contains("TRACKER_COOKIE_PREFIXES"));

        let adblock_only = build_tab_init_script(true, CookiePolicyMode::AllowAll);
        assert!(adblock_only.contains("data-oxibrowser-adblock"));
        assert!(adblock_only.contains("__oxiTrackerGuardInstalled"));
        assert!(!adblock_only.contains("TRACKER_COOKIE_PREFIXES"));

        let none = build_tab_init_script(false, CookiePolicyMode::AllowAll);
        assert!(!none.contains("data-oxibrowser-adblock"));
        assert!(!none.contains("__oxiTrackerGuardInstalled"));
        assert!(!none.contains("TRACKER_COOKIE_PREFIXES"));
    }

    #[test]
    fn media_toolbar_draw_hit_and_a11y_align() {
        let pins = ToolbarPins::default();
        for w in [800.0_f32, 1024.0, 1366.0] {
            for ext_count in [0usize, 8] {
                let layout = toolbar_layout_for_media(w, ext_count, pins, true);
                let media_rect = layout.media.expect("media rect expected");
                assert_eq!(
                    hit_test_at_with_pins_and_media(
                        media_rect.x + 16.0,
                        media_rect.y + 16.0,
                        w,
                        1,
                        0,
                        false,
                        CHROME_HEIGHT,
                        ext_count,
                        pins,
                        true,
                        0,
                        true,
                    ),
                    Some(ChromeHit::Media)
                );
                let chrome = ChromeSnapshot {
                    title: "Video Test".to_string(),
                    url: "https://example.org/watch".to_string(),
                    url_bar_text: String::new(),
                    url_bar_focused: false,
                    url_selection: None,
                    url_cursor_char: 0,
                    can_back: true,
                    can_forward: false,
                    loading: false,
                    zoom_percent: DEFAULT_ZOOM_PERCENT,
                    bookmarked: false,
                    tabs: Vec::new(),
                    active_tab_index: 0,
                    incognito: false,
                    user_display_name: "Kutay".to_string(),
                    user_avatar_color: 0x4285F4,
                    user_signed_in: false,
                    vault_state: crate::vault_locker::VaultLockState::Unlocked,
                    bookmarks_bar_open: false,
                    toolbar_extensions: (0..ext_count)
                        .map(|i| ToolbarExtensionInfo {
                            name: format!("Ext {i}"),
                            path: PathBuf::new(),
                        })
                        .collect(),
                    is_maximized: false,
                    theme_mode: crate::theme::ThemeMode::Dark,
                    vertical_tabs: false,
                    split_view_active: false,
                    active_download_count: 0,
                    has_downloads: false,
                    has_media: true,
                    media_playing_count: 2,
                    media_pip_active: true,
                    toolbar_pins: pins,
                    find_bar_open: false,
                    palette_open: false,
                    quick_panel_kind: Some(QuickPanelKind::Media),
                    menu_open: false,
                    pressed_toolbar_btn: None,
                    focused_toolbar_btn: Some(ChromeHit::Media),
                };
                let controls = BrowserApp::build_a11y_toolbar_controls(
                    &chrome,
                    &layout,
                    Some(ChromeHit::Media),
                );
                let media_ctrl = controls
                    .iter()
                    .find(|c| c.id == crate::a11y::BTN_MEDIA_ID)
                    .expect("a11y media node expected");
                assert!(media_ctrl.selected);
                assert!(media_ctrl.focused);
                assert!(media_ctrl.label.contains("PiP"));
                let mut pm = Pixmap::new(w as u32, CHROME_HEIGHT as u32).unwrap();
                draw_toolbar(
                    &mut pm,
                    w,
                    &chrome,
                    &[],
                    Some(ChromeHit::Media),
                    1.0,
                    w,
                    &ThemePalette::dark(),
                );
                assert!(pm.pixels().iter().any(|p| p.alpha() > 0));
            }
        }
    }

    #[test]
    fn phase48_review_fixes_panel_noop_resize_os_fullscreen_and_shortcut() {
        assert_eq!(
            panel_resize_move_needed((418, 260), (418, 260), Some((100, 90)), Some((100, 90))),
            (false, false)
        );
        assert_eq!(
            panel_resize_move_needed((418, 260), (419, 259), Some((100, 90)), Some((101, 89))),
            (false, false)
        );
        assert_eq!(
            panel_resize_move_needed((418, 260), (418, 350), Some((100, 90)), Some((120, 90))),
            (true, true)
        );
        assert_eq!(
            panel_resize_move_needed((418, 260), (418, 260), None, Some((100, 90))),
            (false, true)
        );

        let mut fs = FullscreenState::default();
        assert_eq!(fs.sync_os_fullscreen(false), (false, None));
        fs.enter_user(true);
        assert_eq!(fs.sync_os_fullscreen(false), (true, None));
        assert!(!fs.is_active());
        assert_eq!(fs.set_html(7, true, false), (true, true, false));
        assert_eq!(fs.sync_os_fullscreen(false), (true, Some(7)));
        assert!(!fs.is_active());

        assert_eq!(parse_shortcut_action("toggle-media"), Some("toggle-media"));
        assert!(shortcut_forwarder_script().contains("'toggle-media'"));
    }

    #[test]
    #[ignore = "optional PNG captures for Phase 48 media toolbar button and panel"]
    fn capture_phase48_media_ui_pngs() {
        let out_dir = std::env::var_os("OXI_MEDIA_CAPTURE_DIR").map(PathBuf::from);
        if let Some(ref dir) = out_dir {
            std::fs::create_dir_all(dir).expect("capture dir");
        }
        let pins = ToolbarPins::default();
        let mut reg = MediaRegistry::default();
        let now = Instant::now();
        reg.apply_event(
            MediaIpcEvent {
                tab_id: 1,
                doc_id: "d_video1".to_string(),
                media_id: "m_1".to_string(),
                seq: 1,
                event: MediaEventKind::Update,
                kind: MediaKind::Video,
                playing: true,
                muted: false,
                pip_active: true,
                pip_supported: true,
                title: "1080p60 Örnek Belgesel".to_string(),
                artist: "Oxi Studio".to_string(),
                duration_ms: Some(180_000),
                is_live: false,
                volume_pct: Some(85),
                playback_rate_bps: Some(100),
                seekable_ranges: vec![media_controls::SeekableRangeMs {
                    start_ms: 0,
                    end_ms: 180_000,
                }],
            },
            true,
            now,
        );
        reg.apply_event(
            MediaIpcEvent {
                tab_id: 2,
                doc_id: "d_video2".to_string(),
                media_id: "m_2".to_string(),
                seq: 1,
                event: MediaEventKind::Update,
                kind: MediaKind::Video,
                playing: true,
                muted: true,
                pip_active: false,
                pip_supported: true,
                title: "Sessiz Arka Plan Klibi".to_string(),
                artist: String::new(),
                duration_ms: Some(60_000),
                is_live: false,
                volume_pct: Some(0),
                playback_rate_bps: Some(125),
                seekable_ranges: vec![media_controls::SeekableRangeMs {
                    start_ms: 0,
                    end_ms: 60_000,
                }],
            },
            true,
            now,
        );
        reg.apply_event(
            MediaIpcEvent {
                tab_id: 3,
                doc_id: "d_audio1".to_string(),
                media_id: "m_3".to_string(),
                seq: 1,
                event: MediaEventKind::Update,
                kind: MediaKind::Audio,
                playing: true,
                muted: false,
                pip_active: false,
                pip_supported: false,
                title: "Canlı Podcast Yayını".to_string(),
                artist: "Radyo Oxi".to_string(),
                duration_ms: None,
                is_live: true,
                volume_pct: Some(70),
                playback_rate_bps: Some(100),
                seekable_ranges: Vec::new(),
            },
            true,
            now,
        );

        let snap = reg.build_snapshot(
            Some(1),
            Some(media_controls::media_action_failure_message_tr(
                "toggle-pip",
                "user-activation",
            )),
            |id| {
                Some(MediaTabMeta {
                    title: format!("Sekme {id}"),
                    host: match id {
                        1 => "video.local".to_string(),
                        2 => "clips.example".to_string(),
                        _ => "radyo.example".to_string(),
                    },
                    incognito: id == 3,
                    tab_muted: false,
                })
            },
        );
        let empty_snap = MediaPanelSnapshot::default();
        let panel_layout = media_controls::media_panel_layout(&snap, 0.0);
        let empty_layout = media_controls::media_panel_layout(&empty_snap, 0.0);

        for (theme_name, palette) in [("light", ThemePalette::light()), ("dark", ThemePalette::dark())] {
            let mut panel_pm = Pixmap::new(
                panel_layout.width.ceil() as u32,
                panel_layout.height.ceil() as u32,
            )
            .unwrap();
            media_controls::draw_media_panel(
                &mut panel_pm,
                &snap,
                0.0,
                Some(MediaTarget::Pip(1)),
                Some(MediaTarget::PlayPause(0)),
                1.0,
                &palette,
                &mut None,
            );
            assert!(panel_pm.pixels().iter().any(|p| p.alpha() > 0));
            if let Some(ref dir) = out_dir {
                panel_pm
                    .save_png(dir.join(format!("media-panel-multi-{theme_name}.png")))
                    .expect("save panel png");
            }

            let w = 1024.0_f32;
            let chrome = ChromeSnapshot {
                title: "1080p60 Örnek Belgesel".to_string(),
                url: "https://video.local/watch".to_string(),
                url_bar_text: String::new(),
                url_bar_focused: false,
                url_selection: None,
                url_cursor_char: 0,
                can_back: true,
                can_forward: false,
                loading: false,
                zoom_percent: DEFAULT_ZOOM_PERCENT,
                bookmarked: true,
                tabs: Vec::new(),
                active_tab_index: 0,
                incognito: false,
                user_display_name: "Kutay".to_string(),
                user_avatar_color: 0x4285F4,
                user_signed_in: true,
                vault_state: crate::vault_locker::VaultLockState::Unlocked,
                bookmarks_bar_open: false,
                toolbar_extensions: Vec::new(),
                is_maximized: false,
                theme_mode: if palette.is_dark {
                    crate::theme::ThemeMode::Dark
                } else {
                    crate::theme::ThemeMode::Light
                },
                vertical_tabs: false,
                split_view_active: false,
                active_download_count: 1,
                has_downloads: true,
                has_media: true,
                media_playing_count: 3,
                media_pip_active: true,
                toolbar_pins: pins,
                find_bar_open: false,
                palette_open: false,
                quick_panel_kind: Some(QuickPanelKind::Media),
                menu_open: false,
                pressed_toolbar_btn: None,
                focused_toolbar_btn: Some(ChromeHit::Media),
            };
            let mut nav_pm = Pixmap::new(w as u32, CHROME_HEIGHT as u32).unwrap();
            draw_toolbar(
                &mut nav_pm,
                w,
                &chrome,
                &[],
                Some(ChromeHit::Media),
                1.0,
                w,
                &palette,
            );
            assert!(nav_pm.pixels().iter().any(|p| p.alpha() > 0));
            if let Some(ref dir) = out_dir {
                let rect = tiny_skia::IntRect::from_xywh(
                    0,
                    TAB_STRIP_HEIGHT as i32,
                    w as u32,
                    TOOLBAR_HEIGHT as u32,
                )
                .unwrap();
                nav_pm
                    .clone_rect(rect)
                    .unwrap()
                    .save_png(dir.join(format!("media-navbar-{theme_name}.png")))
                    .expect("save navbar png");
            }
        }
        let mut empty_pm = Pixmap::new(
            empty_layout.width.ceil() as u32,
            empty_layout.height.ceil() as u32,
        )
        .unwrap();
        media_controls::draw_media_panel(
            &mut empty_pm,
            &empty_snap,
            0.0,
            None,
            Some(MediaTarget::Close),
            1.0,
            &ThemePalette::light(),
            &mut None,
        );
        assert!(empty_pm.pixels().iter().any(|p| p.alpha() > 0));
        if let Some(ref dir) = out_dir {
            empty_pm
                .save_png(dir.join("media-panel-empty-light.png"))
                .expect("save empty png");
        }
    }

    #[test]
    fn shortcut_forwarder_script_tracks_dynamic_media_and_page_lifecycle() {
        let script = shortcut_forwarder_script();
        assert!(script.contains("addEventListener('playing'"));
        assert!(script.contains("addEventListener('emptied'"));
        assert!(script.contains("addEventListener('abort'"));
        assert!(script.contains("addEventListener('pagehide'"));
        assert!(script.contains("addEventListener('pageshow'"));
        assert!(script.contains("mediaObserver.disconnect()"));
        assert!(!script.contains("node.querySelector('audio, video')"));
        assert!(script.contains("__oxiMutedMedia"));
        assert!(script.contains("__oxiTabMuted"));
        assert!(script.contains("__oxiSetDomAudioEnabled"));
        assert!(script.contains("if (!domAudioEnabled)"));
        assert!(script.contains("if (!domAudioEnabled || !lastAudible) return;"));
        assert!(!script.contains("setInterval(syncMediaAudio"));
        assert!(script.contains("mediaObserver.disconnect()"));
    }

    #[test]
    fn live_cookie_deletions_reconcile_against_the_second_read() {
        let cookie = |name| wry::cookie::Cookie::build((name, "private"))
            .domain("example.test").path("/").build();
        let mut reads = [
            vec![cookie("_ga"), cookie("_fbp"), cookie("_gid")],
            vec![cookie("_ga"), cookie("new")],
        ].into_iter();
        let (remaining, removed, failed) = verify_cookie_deletions(
            || reads.next(),
            |_| true,
            |c| c.name() != "_fbp",
        ).unwrap();
        // _ga survived a successful call, _fbp disappeared despite an error.
        assert_eq!((removed, failed), (1, 2));
        assert_eq!(remaining.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["_ga", "new"]);
        assert!(remaining.iter().all(|c| c.value.is_empty()));
    }

    #[test]
    fn live_cookie_deletions_require_readback_only_after_a_request() {
        let mut initial = Some(vec![wry::cookie::Cookie::new("_ga", "")]);
        assert!(verify_cookie_deletions(|| initial.take(), |_| true, |_| true).is_err());
        let mut initial = Some(vec![wry::cookie::Cookie::new("session", "")]);
        let (remaining, removed, failed) = verify_cookie_deletions(
            || initial.take(), |_| false, |_| panic!("unexpected delete"),
        ).unwrap();
        assert_eq!((remaining.len(), removed, failed), (1, 0, 0));
    }

    #[test]
    fn apply_cookie_sweep_counts_only_successful_deletes_and_keeps_failed() {
        use crate::cookies::CookiePolicyMode;
        let sample = vec![
            ("SAPISID", ".google.com", "/"),
            ("_ga", ".example.com", "/"),
            ("_fbp", ".example.com", "/"),
        ];
        let (surviving, purged, failed) = apply_cookie_sweep(
            sample,
            Some("example.com"),
            CookiePolicyMode::StandardBlockTrackers,
            &[],
            |&(n, d, p)| (n.to_string(), d.to_string(), p.to_string()),
            |&(n, _, _)| {
                if n == "_fbp" {
                    Err("mock delete failure".to_string())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(purged, 1);
        assert_eq!(failed, 1);
        let names: Vec<&str> = surviving.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["SAPISID", "_fbp"]);

        let allowlist = vec![" .Example.COM. ".to_string(), "   ".to_string()];
        let (allow_surviving, allow_purged, allow_failed) = apply_cookie_sweep(
            vec![
                ("_ga", ".sub.example.com", "/"),
                ("_fbp", "other.example", "/"),
                ("SAPISID", ".google.com", "/"),
            ],
            None,
            CookiePolicyMode::StandardBlockTrackers,
            &allowlist,
            |&(n, d, p)| (n.to_string(), d.to_string(), p.to_string()),
            |_| Ok(()),
        );
        assert_eq!(allow_purged, 1);
        assert_eq!(allow_failed, 0);
        let allow_names: Vec<&str> = allow_surviving.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(allow_names, vec!["_ga", "SAPISID"]);
    }

    #[test]
    fn clear_tab_runtime_state_matches_sleep_cleanup_and_preserves_other_tabs() {
        let mut webview_states = HashMap::new();
        webview_states.insert(1, WebViewAppliedState::default());
        webview_states.insert(2, WebViewAppliedState::default());
        let mut tab_last_active = HashMap::new();
        let now = Instant::now();
        tab_last_active.insert(1, now);
        tab_last_active.insert(2, now);
        let mut last_autofill_keys = HashMap::new();
        last_autofill_keys.insert(1, "k1".to_string());
        last_autofill_keys.insert(2, "k2".to_string());
        let pending_media_audio = Arc::new(Mutex::new(vec![(1, true, false), (1, false, true), (2, true, true)]));
        let pending_audio_resync = Arc::new(Mutex::new([1u32, 2u32].into_iter().collect()));
        let pending_cookie_sweeps = Arc::new(Mutex::new([1u32, 2u32].into_iter().collect()));
        let pending_favicon_requests = Arc::new(Mutex::new(vec![
            (1, "https://a.example".to_string(), "https://a.example/favicon.ico".to_string()),
            (2, "https://b.example".to_string(), "https://b.example/favicon.ico".to_string()),
        ]));

        clear_tab_runtime_state(
            1,
            &mut webview_states,
            &mut tab_last_active,
            &mut last_autofill_keys,
            &pending_media_audio,
            &pending_audio_resync,
            &pending_cookie_sweeps,
            &pending_favicon_requests,
        );

        assert!(!webview_states.contains_key(&1));
        assert!(webview_states.contains_key(&2));
        assert!(!tab_last_active.contains_key(&1));
        assert!(tab_last_active.contains_key(&2));
        assert!(!last_autofill_keys.contains_key(&1));
        assert!(last_autofill_keys.contains_key(&2));
        assert_eq!(*pending_media_audio.lock().unwrap(), vec![(2, true, true)]);
        assert_eq!(*pending_audio_resync.lock().unwrap(), [2u32].into_iter().collect());
        assert_eq!(*pending_cookie_sweeps.lock().unwrap(), [2u32].into_iter().collect());
        assert_eq!(pending_favicon_requests.lock().unwrap().len(), 1);
        assert_eq!(pending_favicon_requests.lock().unwrap()[0].0, 2);
    }

    #[test]
    fn clear_tabs_runtime_state_batches_affected_tabs_and_preserves_unrelated_tabs() {
        let mut webview_states = HashMap::new();
        let mut tab_last_active = HashMap::new();
        let mut last_autofill_keys = HashMap::new();
        let now = Instant::now();
        for id in [1_u32, 2, 3, 4] {
            webview_states.insert(id, WebViewAppliedState::default());
            tab_last_active.insert(id, now);
            last_autofill_keys.insert(id, format!("k{id}"));
        }
        let pending_media_audio = Arc::new(Mutex::new(vec![
            (1, true, false),
            (1, false, true),
            (2, true, true),
            (3, false, false),
            (4, true, false),
        ]));
        let pending_audio_resync = Arc::new(Mutex::new([1_u32, 2, 3, 4].into_iter().collect()));
        let pending_cookie_sweeps = Arc::new(Mutex::new([1_u32, 2, 3, 4].into_iter().collect()));
        let pending_favicon_requests = Arc::new(Mutex::new(vec![
            (1, "https://a.example".to_string(), "https://a.example/favicon.ico".to_string()),
            (2, "https://b.example".to_string(), "https://b.example/favicon.ico".to_string()),
            (3, "https://c.example".to_string(), "https://c.example/favicon.ico".to_string()),
            (3, "https://c.example/2".to_string(), "https://c.example/icon2.png".to_string()),
            (4, "https://d.example".to_string(), "https://d.example/favicon.ico".to_string()),
        ]));

        let empty = HashSet::new();
        clear_tabs_runtime_state(
            &empty,
            &mut webview_states,
            &mut tab_last_active,
            &mut last_autofill_keys,
            &pending_media_audio,
            &pending_audio_resync,
            &pending_cookie_sweeps,
            &pending_favicon_requests,
        );
        assert_eq!(webview_states.len(), 4);
        assert_eq!(pending_cookie_sweeps.lock().unwrap().len(), 4);
        assert_eq!(pending_favicon_requests.lock().unwrap().len(), 5);

        let affected: HashSet<u32> = [1_u32, 3].into_iter().collect();
        clear_tabs_runtime_state(
            &affected,
            &mut webview_states,
            &mut tab_last_active,
            &mut last_autofill_keys,
            &pending_media_audio,
            &pending_audio_resync,
            &pending_cookie_sweeps,
            &pending_favicon_requests,
        );

        let mut remaining_state_ids: Vec<u32> = webview_states.keys().copied().collect();
        remaining_state_ids.sort_unstable();
        assert_eq!(remaining_state_ids, vec![2, 4]);
        let mut remaining_active_ids: Vec<u32> = tab_last_active.keys().copied().collect();
        remaining_active_ids.sort_unstable();
        assert_eq!(remaining_active_ids, vec![2, 4]);
        let mut remaining_autofill_ids: Vec<u32> = last_autofill_keys.keys().copied().collect();
        remaining_autofill_ids.sort_unstable();
        assert_eq!(remaining_autofill_ids, vec![2, 4]);
        assert_eq!(
            *pending_media_audio.lock().unwrap(),
            vec![(2, true, true), (4, true, false)]
        );
        assert_eq!(
            *pending_audio_resync.lock().unwrap(),
            [2_u32, 4].into_iter().collect::<HashSet<u32>>()
        );
        assert_eq!(
            *pending_cookie_sweeps.lock().unwrap(),
            [2_u32, 4].into_iter().collect::<HashSet<u32>>()
        );
        let remaining_fav_ids: Vec<u32> = pending_favicon_requests
            .lock()
            .unwrap()
            .iter()
            .map(|(id, _, _)| *id)
            .collect();
        assert_eq!(remaining_fav_ids, vec![2, 4]);
    }

    #[test]
    fn webview_recovery_exhausted_message_only_adds_rtss_hint_when_loaded() {
        let normal = webview_recovery_exhausted_message(false);
        assert_eq!(normal, WEBVIEW_RECOVERY_EXHAUSTED_MSG);
        assert!(!normal.contains("RTSS"));

        let with_rtss = webview_recovery_exhausted_message(true);
        assert!(with_rtss.starts_with(WEBVIEW_RECOVERY_EXHAUSTED_MSG));
        assert!(with_rtss.contains("RTSS"));
        assert!(with_rtss.contains("kesin değildir"));
    }

    #[test]
    fn plan_cookie_sweep_targets_sweeps_normal_once_and_keeps_incognito_separate() {
        let is_incog = |id: u32| matches!(id, 10 | 11 | 99);

        // Normal kuyrukta birden çok sekme (ve kapalı sekme 77) olsa da ortak normal depo bir kez süpürülür.
        assert_eq!(
            plan_cookie_sweep_targets(&[77, 1, 2, 3, 10, 10, 11], &[1, 2, 3, 10, 11], false, false, &[], is_incog),
            vec![(1, false), (10, false), (11, false)]
        );

        // Global politika değişikliğinde ortak normal depo tek kez force=true ile süpürülür; gizli sekmeler ayrı kalır.
        assert_eq!(
            plan_cookie_sweep_targets(&[2, 3, 10], &[1, 2, 3, 10, 11], true, false, &[], is_incog),
            vec![(1, true), (10, true), (11, true)]
        );

        // Normal profil tekil isteği gizli sekmeleri zorlamaz; kuyruğa düşen gizli sekme kendi force=false turunda kalır.
        assert_eq!(
            plan_cookie_sweep_targets(&[2, 11], &[1, 2, 10, 11], false, true, &[], is_incog),
            vec![(1, true), (11, false)]
        );

        // Yalnızca gizli sekmeler açıkken normal profil isteği gizli sekmeleri süpürmez.
        assert_eq!(
            plan_cookie_sweep_targets(&[], &[10, 11], false, true, &[], is_incog),
            Vec::<(u32, bool)>::new()
        );

        // Gizli profil tekil isteği normal depoyu veya diğer gizli sekmeyi zorlamaz;
        // bilinmeyen veya normal kimlikleri yok sayar ve aynı gizli sekmeyi iki kez süpürmez.
        assert_eq!(
            plan_cookie_sweep_targets(&[10, 11], &[1, 2, 10, 11], false, false, &[10, 2, 77], is_incog),
            vec![(10, true), (11, false)]
        );

        // Global + normal + gizli aynı turda gelse de ortak normal depo yine tek kez süpürülür.
        assert_eq!(
            plan_cookie_sweep_targets(&[2, 3, 10], &[1, 2, 10, 11], true, true, &[10], is_incog),
            vec![(1, true), (10, true), (11, true)]
        );

        // Bilinmeyen sekme (99 -> gizli gibi korunur) normal yuvayı tüketmez.
        assert_eq!(
            plan_cookie_sweep_targets(&[99, 2, 3], &[2, 3, 99], false, false, &[], is_incog),
            vec![(99, false), (2, false)]
        );
    }

    #[test]
    fn favicon_request_and_result_skip_incognito_and_mismatched_tabs() {
        let make_tab = |id: u32, url: &str, incognito: bool| crate::browser::Tab {
            id,
            title: String::new(),
            url: url.to_string(),
            history: vec![url.to_string()],
            history_pos: 0,
            zoom_percent: DEFAULT_ZOOM_PERCENT,
            loading: false,
            incognito,
            pinned: false,
            group_id: None,
            audible: false,
            muted: false,
            favicon_url: None,
        };
        let normal = make_tab(1, "https://Example.COM/page", false);
        let incog = make_tab(2, "https://example.com/private", true);

        assert_eq!(
            favicon_request_allowed(
                Some(&normal),
                true,
                "https://example.com/page",
                "https://example.com/favicon.ico",
            ),
            Some("example.com".to_string())
        );
        assert_eq!(
            favicon_request_allowed(
                Some(&incog),
                true,
                "https://example.com/private",
                "https://example.com/favicon.ico",
            ),
            None
        );
        assert_eq!(
            favicon_request_allowed(
                Some(&normal),
                false,
                "https://example.com/page",
                "https://example.com/favicon.ico",
            ),
            None
        );
        assert_eq!(
            favicon_request_allowed(
                Some(&normal),
                true,
                "https://other.example/page",
                "https://example.com/favicon.ico",
            ),
            None
        );
        assert!(should_store_favicon_result(Some(&normal), "example.com"));
        assert!(!should_store_favicon_result(Some(&incog), "example.com"));
        assert!(!should_store_favicon_result(Some(&normal), "other.example"));
        assert!(!should_store_favicon_result(None, "example.com"));
    }

    #[test]
    fn page_render_cache_reuses_on_scroll_and_invalidates_on_changes() {
        static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-ui-cache-test-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let profile = crate::browser::ProfileStore::load_from_path(dir.join("profile.json"));
        let mut browser = Browser::with_profile(profile);
        browser.new_tab("");

        let mut cache = PageRenderCache::default();
        browser.parse_and_render(
            r#"<html><body style="background-color:#ff0000;height:1200px;">Tall</body></html>"#,
            "about:one",
        );
        browser.ensure_layout(400.0, 200.0);
        let bg = browser.canvas_background_color();
        let first = cache
            .rasterize(cache.prepare(&browser, 400, 200, bg))
            .unwrap();

        browser.scroll_by(120.0);
        assert!(browser.scroll_offset > 0.0);
        browser.ensure_layout(400.0, 200.0);
        let scrolled = cache
            .rasterize(cache.prepare(&browser, 400, 200, bg))
            .unwrap();
        assert!(Arc::ptr_eq(&first, &scrolled));

        browser.ensure_layout(600.0, 200.0);
        let resized = cache
            .rasterize(cache.prepare(&browser, 600, 200, bg))
            .unwrap();
        assert_eq!(resized.width(), 600);
        let blue = cache
            .rasterize(cache.prepare(&browser, 600, 200, Color::BLUE))
            .unwrap();
        assert!(!Arc::ptr_eq(&resized, &blue));

        // Keep the dimensions and background identical to isolate content invalidation.
        browser.parse_and_render(
            r#"<html><body style="background-color:#ff0000;height:1200px;">Next</body></html>"#,
            "about:two",
        );
        browser.ensure_layout(600.0, 200.0);
        let next = cache
            .rasterize(cache.prepare(&browser, 600, 200, Color::BLUE))
            .unwrap();
        assert_eq!(blue.height(), next.height());
        assert!(blue.data() != next.data(), "page content must refresh");

        browser.layout_result = None;
        assert!(cache
            .rasterize(cache.prepare(&browser, 600, 200, bg))
            .is_none());
        assert!(cache.entry.is_none());
        drop(browser);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn horizontal_overflow_hits_a11y_and_drag_zone_stay_consistent() {
        let w = 900.0;
        let tabs: Vec<TabInfo> = (0..20)
            .map(|i| TabInfo {
                id: (i + 1) as u32,
                title: format!("Sekme {i}"),
                host: "example.com".to_string(),
                loading: false,
                incognito: false,
                pinned: i == 0,
                audible: false,
                muted: false,
            })
        .collect();
        let layout = horizontal_tab_layout(tabs.len(), 19, w, 0, true);
        assert!(layout.overflow);
        let (lx, ly, lw, lh) = layout.scroll_left_btn.unwrap();
        let (rx, ry, rw, rh) = layout.scroll_right_btn.unwrap();

        assert_eq!(
            hit_test_at_with_scroll(
                lx + lw * 0.5,
                ly + lh * 0.5,
                w,
                tabs.len(),
                19,
                false,
                CHROME_HEIGHT,
                0,
                layout.first_index,
                false,
            ),
            Some(ChromeHit::TabScrollLeft)
        );
        assert_eq!(
            hit_test_at_with_scroll(
                rx + rw * 0.5,
                ry + rh * 0.5,
                w,
                tabs.len(),
                19,
                false,
                CHROME_HEIGHT,
                0,
                layout.first_index,
                false,
            ),
            Some(ChromeHit::TabScrollRight)
        );
        assert!(!is_tab_strip_drag_zone_with_scroll(
            lx + lw * 0.5,
            ly + lh * 0.5,
            w,
            tabs.len(),
            19,
            layout.first_index,
            false,
        ));
        assert!(!is_tab_strip_drag_zone_with_scroll(
            rx + rw * 0.5,
            ry + rh * 0.5,
            w,
            tabs.len(),
            19,
            layout.first_index,
            false,
        ));

        let a11y_tabs = build_horizontal_a11y_tabs(&tabs, 19, &layout);
        assert_eq!(a11y_tabs.len(), tabs.len());
        assert!(a11y_tabs[19].selected && a11y_tabs[19].bounds.2 > 0.0);
        assert_eq!(a11y_tabs[0].bounds.2, 0.0);
        assert_eq!(a11y_tabs[0].bounds.0, layout.viewport_left as f64);

        let chrome = ChromeSnapshot {
            title: "OxiBrowser".to_string(),
            url: "https://example.com".to_string(),
            url_bar_text: "https://example.com".to_string(),
            url_bar_focused: false,
            url_selection: None,
            url_cursor_char: 0,
            can_back: false,
            can_forward: false,
            loading: false,
            zoom_percent: DEFAULT_ZOOM_PERCENT,
            bookmarked: false,
            tabs,
            active_tab_index: 19,
            incognito: false,
            user_display_name: "Kullanıcı".to_string(),
            user_avatar_color: 0x4285F4,
            user_signed_in: false,
            vault_state: crate::vault_locker::VaultLockState::Uninitialized,
            bookmarks_bar_open: false,
            toolbar_extensions: Vec::new(),
            is_maximized: false,
            theme_mode: crate::theme::ThemeMode::Light,
            vertical_tabs: false,
            split_view_active: false,
            active_download_count: 0,
            has_downloads: false,
            has_media: false,
            media_playing_count: 0,
            media_pip_active: false,
            toolbar_pins: ToolbarPins::default(),
            find_bar_open: false,
            palette_open: false,
            quick_panel_kind: None,
            menu_open: false,
            pressed_toolbar_btn: None,
            focused_toolbar_btn: None,
        };
        let mut pixmap = Pixmap::new(w as u32, TAB_STRIP_HEIGHT as u32).unwrap();
        let palette = ThemePalette::light();
        let empty_icons = vec![None; 20];
        let groups = TabGroupRegistry::default();
        draw_tab_strip(
            &mut pixmap,
            w,
            &chrome,
            &layout,
            &empty_icons,
            &groups,
            None,
            None,
            false,
            None,
            Some(ChromeHit::TabScrollLeft),
            0.0,
            0.0,
            1.0,
            w,
            &palette,
        );
        assert!(pixmap.pixel((lx + lw * 0.5) as u32, (ly + lh * 0.5) as u32).unwrap().alpha() > 0);
        assert_eq!(vertical_tabs_target_width(true), VERTICAL_SIDEBAR_WIDTH);
        assert_eq!(vertical_tabs_target_width(false), 0.0);
    }

    #[test]
    fn vertical_a11y_tabs_include_offscreen_and_groups_and_scroll_controls_follow_overflow() {
        let tabs: Vec<TabInfo> = (0..50)
            .map(|i| TabInfo {
                id: (i + 1) as u32,
                title: format!("Dikey {i}"),
                host: "example.com".to_string(),
                loading: false,
                incognito: false,
                pinned: i == 0,
                audible: false,
                muted: false,
            })
            .collect();
        let mut groups = TabGroupRegistry::default();
        let gid = groups.create_group("Grup", TabGroupColor::Blue);
        for id in 1..=5 {
            groups.assign_tab(id, gid);
        }
        let vtabs = build_vertical_a11y_tabs(&tabs, 49, &groups, VERTICAL_SIDEBAR_WIDTH, 86.0, 500.0, 9999.0);
        assert_eq!(vtabs.len(), 51); // 1 grup başlığı + 50 sekme (ekran dışı dahil)
        assert_eq!(vtabs[0].is_group, true);
        assert_eq!(vtabs[1].id, 1);
        assert_eq!(vtabs[1].bounds.3, 0.0); // ekran üstünde sıfır yükseklikle erişilebilir
        assert_eq!(vtabs[50].id, 50);
        assert!(vtabs[50].selected && vtabs[50].bounds.3 > 0.0);

        let tree = crate::a11y::build_chrome_a11y_tree(&crate::a11y::ChromeA11ySnapshot {
            scale: 1.0,
            menu_focused: false,
            window_title: "OxiBrowser".to_string(),
            url_value: "https://example.com".to_string(),
            url_focused: false,
            url_bounds: (194.0, 47.0, 600.0, 32.0),
            tabs: vtabs.clone(),
            back_bounds: (12.0, 48.0, 30.0, 30.0),
            forward_bounds: (48.0, 48.0, 30.0, 30.0),
            reload_bounds: (84.0, 48.0, 30.0, 30.0),
            home_bounds: (120.0, 48.0, 30.0, 30.0),
            new_tab_bounds: (6.0, 92.0, 208.0, 30.0),
            menu_bounds: (1158.0, 48.0, 30.0, 30.0),
            tablist_bounds: (0.0, 128.0, 220.0, 372.0),
        });
        let offscreen_node = &tree
            .nodes
            .iter()
            .find(|(id, _)| id.0 == crate::a11y::TAB_ID_BASE + 1)
            .unwrap()
            .1;
        assert!(offscreen_node.supports_action(accesskit::Action::Click));
        assert!(offscreen_node.supports_action(accesskit::Action::Focus));

        let overflow_layout = horizontal_tab_layout(20, 19, 900.0, 0, true);
        let controls = build_horizontal_a11y_scroll_controls(false, &overflow_layout);
        assert!(controls.left.is_some_and(|b| b.enabled));
        assert!(controls.right.is_some_and(|b| !b.enabled));
        let disabled_in_vertical = build_horizontal_a11y_scroll_controls(true, &overflow_layout);
        assert!(disabled_in_vertical.left.is_none() && disabled_in_vertical.right.is_none());

        let s1 = crate::a11y::ChromeA11yState {
            snapshot: crate::a11y::ChromeA11ySnapshot {
                scale: 1.0,
                menu_focused: false,
                window_title: "OxiBrowser".to_string(),
                url_value: "https://example.com".to_string(),
                url_focused: false,
                url_bounds: (194.0, 47.0, 600.0, 32.0),
                tabs: vtabs,
                back_bounds: (12.0, 48.0, 30.0, 30.0),
                forward_bounds: (48.0, 48.0, 30.0, 30.0),
                reload_bounds: (84.0, 48.0, 30.0, 30.0),
                home_bounds: (120.0, 48.0, 30.0, 30.0),
                new_tab_bounds: (6.0, 92.0, 208.0, 30.0),
                menu_bounds: (1158.0, 48.0, 30.0, 30.0),
                tablist_bounds: (0.0, 128.0, 220.0, 372.0),
            },
            tab_scroll: controls,
            toolbar_controls: Vec::new(),
            focused_node_id: None,
        };
        assert!(!should_publish_a11y_state(&s1, &s1.clone()));
        let mut s2 = s1.clone();
        s2.tab_scroll.right.as_mut().unwrap().enabled = true;
        assert!(should_publish_a11y_state(&s1, &s2));
    }

    #[test]
    fn extract_tab_host_fast_matches_url_parse_and_a11y_matchers_detect_changes() {
        let urls = [
            "",
            "about:welcome",
            "about:blank",
            "ABOUT:SETTINGS",
            "data:text/html,<h1>Hi</h1>",
            "file:///C:/temp/index.html",
            "https://EXAMPLE.COM/Doc?A=1",
            "https://example.com:8443/path",
            "https://example.com./a",
            "https://example.com:/a",
            "https://localhost:3000/",
            "https://127.0.0.1:8080/x",
            "https://[::1]:8080/x",
            "https://user:pass@EXAMPLE.COM/x",
            "https://example.com:99999/bad",
            "https://münchen.de/",
            "not a url",
        ];
        for raw in urls {
            let expected = url::Url::parse(raw)
                .ok()
                .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
                .unwrap_or_default();
            assert_eq!(extract_tab_host_fast(raw), expected, "host mismatch for {raw:?}");
        }

        let mut tabs: Vec<TabInfo> = (0..20)
            .map(|i| TabInfo {
                id: (i + 1) as u32,
                title: format!("Sekme {i}"),
                host: "example.com".to_string(),
                loading: false,
                incognito: false,
                pinned: false,
                audible: false,
                muted: false,
            })
            .collect();
        let layout = horizontal_tab_layout(tabs.len(), 19, 900.0, 0, true);
        let built_h = build_horizontal_a11y_tabs(&tabs, 19, &layout);
        assert!(a11y_tabs_match_horizontal(&built_h, &tabs, 19, &layout));
        assert!(!a11y_tabs_match_horizontal(&built_h, &tabs, 18, &layout));
        tabs[0].title = "Değişti".to_string();
        assert!(!a11y_tabs_match_horizontal(&built_h, &tabs, 19, &layout));

        let mut groups = TabGroupRegistry::default();
        let gid = groups.create_group("Grup", TabGroupColor::Teal);
        groups.assign_tab(1, gid);
        let ids: Vec<u32> = tabs.iter().map(|t| t.id).collect();
        let entries = groups.sidebar_entries(&ids, Some(20));
        let built_v = build_vertical_a11y_tabs_from_entries(
            &tabs,
            19,
            &groups,
            &entries,
            VERTICAL_SIDEBAR_WIDTH,
            128.0,
            500.0,
            120.0,
        );
        assert!(a11y_tabs_match_vertical(
            &built_v,
            &tabs,
            19,
            &groups,
            &entries,
            VERTICAL_SIDEBAR_WIDTH,
            128.0,
            500.0,
            120.0,
        ));
        assert!(!a11y_tabs_match_vertical(
            &built_v,
            &tabs,
            19,
            &groups,
            &entries,
            VERTICAL_SIDEBAR_WIDTH,
            128.0,
            500.0,
            140.0,
        ));
    }

    #[test]
    fn pinned_tab_close_is_blocked_horizontally_and_not_drawn_vertically() {
        assert_eq!(filter_pinned_close_hit(Some(ChromeHit::CloseTab(0)), &[true, false]), None);
        assert_eq!(
            filter_pinned_close_hit(Some(ChromeHit::CloseTab(1)), &[true, false]),
            Some(ChromeHit::CloseTab(1))
        );
        assert_eq!(
            filter_pinned_close_hit(Some(ChromeHit::NewTab), &[true]),
            Some(ChromeHit::NewTab)
        );

        let chrome = ChromeSnapshot {
            title: "OxiBrowser".to_string(),
            url: "https://example.com".to_string(),
            url_bar_text: String::new(),
            url_bar_focused: false,
            url_selection: None,
            url_cursor_char: 0,
            can_back: false,
            can_forward: false,
            loading: false,
            zoom_percent: DEFAULT_ZOOM_PERCENT,
            bookmarked: false,
            tabs: vec![
                TabInfo {
                    id: 1,
                    title: "Sabit".to_string(),
                    host: "example.com".to_string(),
                    loading: false,
                    incognito: false,
                    pinned: true,
                    audible: false,
                    muted: false,
                },
                TabInfo {
                    id: 2,
                    title: "Normal".to_string(),
                    host: "example.com".to_string(),
                    loading: false,
                    incognito: false,
                    pinned: false,
                    audible: false,
                    muted: false,
                },
            ],
            active_tab_index: 1,
            incognito: false,
            user_display_name: "Kullanıcı".to_string(),
            user_avatar_color: 0x4285F4,
            user_signed_in: false,
            vault_state: crate::vault_locker::VaultLockState::Uninitialized,
            bookmarks_bar_open: false,
            toolbar_extensions: Vec::new(),
            is_maximized: false,
            theme_mode: crate::theme::ThemeMode::Light,
            vertical_tabs: true,
            split_view_active: false,
            active_download_count: 0,
            has_downloads: false,
            has_media: false,
            media_playing_count: 0,
            media_pip_active: false,
            toolbar_pins: ToolbarPins::default(),
            find_bar_open: false,
            palette_open: false,
            quick_panel_kind: None,
            menu_open: false,
            pressed_toolbar_btn: None,
            focused_toolbar_btn: None,
        };
        let palette = ThemePalette::light();
        let groups = TabGroupRegistry::default();
        let list = groups.sidebar(&[1, 2], Some(2), VERTICAL_SIDEBAR_WIDTH, 86.0, 400.0, 0.0);
        let pinned_slot = list.rows[0].slot;
        let normal_slot = list.rows[1].slot;
        let mut pixmap = Pixmap::new(VERTICAL_SIDEBAR_WIDTH as u32, 400).unwrap();
        let empty_icons = vec![None; 2];
        draw_vertical_sidebar(
            &mut pixmap,
            &chrome,
            &empty_icons,
            &groups,
            &list,
            VERTICAL_SIDEBAR_WIDTH,
            86.0,
            400.0,
            Some(0),
            Some(0),
            None,
            1.0,
            &palette,
        );
        // Sabit sekmede merkezde accent noktası çizilir, köşede X çizgisi bulunmaz.
        let p_center = pixmap.pixel(pinned_slot.close_x as u32, pinned_slot.close_y as u32).unwrap();
        let accent = palette.accent;
        assert_eq!(p_center.red(), (accent.r * 255.0).round() as u8);
        assert_eq!(p_center.blue(), (accent.b * 255.0).round() as u8);
        let hover_bg = palette.inactive_tab_hover;
        for d in [-5.0_f32, -4.0, 4.0, 5.0] {
            for (ox, oy) in [(d, d), (d, -d)] {
                let px = pixmap
                    .pixel((pinned_slot.close_x + ox) as u32, (pinned_slot.close_y + oy) as u32)
                    .unwrap();
                assert_eq!(px.red(), (hover_bg.r * 255.0).round() as u8);
                assert_eq!(px.green(), (hover_bg.g * 255.0).round() as u8);
                assert_eq!(px.blue(), (hover_bg.b * 255.0).round() as u8);
            }
        }
        // Normal sekmede X ikonu merkezden uzak köşelerde çizilir (en az bir opak ikon pikseli farklıdır).
        let n_corner_diff = (-5..=5).any(|dx| {
            let px = pixmap
                .pixel((normal_slot.close_x + dx as f32) as u32, (normal_slot.close_y + dx as f32) as u32)
                .unwrap();
            let bg = palette.active_tab_bg;
            px.red() != (bg.r * 255.0).round() as u8
                || px.green() != (bg.g * 255.0).round() as u8
                || px.blue() != (bg.b * 255.0).round() as u8
        });
        assert!(n_corner_diff);
    }

    #[test]
    fn compute_render_blit_rects_skips_webviews_and_preserves_chrome_sidebar_divider_and_fallbacks() {
        // Dikey + split + banner: üst şerit (banner dahil), dikey çubuk ve ayırıcı kopyalanır, WebView içleri atlanır
        let w = 1200usize;
        let h = 800usize;
        let top = 126.0_f32;
        let side = VERTICAL_SIDEBAR_WIDTH;
        let left_wv = (side, top, 488.0, h as f32 - top);
        let right_wv = (side + 492.0, top, 488.0, h as f32 - top);
        let rects = compute_render_blit_rects(w, h, 1.0, false, true, false, false, &[left_wv, right_wv]);
        let copied_pixels: usize = rects.iter().map(|r| r.w * r.h).sum();
        assert!(copied_pixels < (w * h) / 2, "WebView alanları kopyalanmamalı: {copied_pixels}");

        let mut src = Pixmap::new(w as u32, h as u32).unwrap();
        for px in src.data_mut().chunks_exact_mut(4) {
            px[0] = 0x12;
            px[1] = 0x34;
            px[2] = 0x56;
            px[3] = 0xFF;
        }
        let mut dst = vec![0xDEADBEEFu32; w * h];
        blit_pixmap_rects_to_xrgb(&src, &mut dst, w, &rects);

        // Banner/chrome, dikey kenar çubuğu ve divider pikselleri kopyalanmış olmalı
        assert_eq!(dst[120 * w + 600], 0x00123456);
        assert_eq!(dst[400 * w + 100], 0x00123456);
        assert_eq!(dst[400 * w + 709], 0x00123456);
        // Sol ve sağ WebView iç pikselleri dokunulmamış olmalı
        assert_eq!(dst[400 * w + 400], 0xDEADBEEF);
        assert_eq!(dst[400 * w + 900], 0xDEADBEEF);

        // Kesirli DPI (1.5x): sınır pikselleri içe doğru yuvarlandığı için boşluk kalmaz
        let dpi_rects = compute_render_blit_rects(1500, 1000, 1.5, false, true, false, false, &[(220.5, 86.5, 279.0, 500.0)]);
        let mut dpi_dst = vec![0xCAFEBABEu32; 1500 * 1000];
        let mut dpi_src = Pixmap::new(1500, 1000).unwrap();
        for px in dpi_src.data_mut().chunks_exact_mut(4) {
            px[0] = 0xAA;
            px[1] = 0xBB;
            px[2] = 0xCC;
            px[3] = 0xFF;
        }
        blit_pixmap_rects_to_xrgb(&dpi_src, &mut dpi_dst, 1500, &dpi_rects);
        assert_eq!(dpi_dst[130 * 1500 + 330], 0x00AABBCC); // ceil(220.5*1.5)=331 -> x=330 kopyalanır
        assert_eq!(dpi_dst[500 * 1500 + 750], 0x00AABBCC); // floor(499.5*1.5)=749 -> x=750 kopyalanır
        assert_eq!(dpi_dst[500 * 1500 + 500], 0xCAFEBABE); // WebView içi atlanır

        // Sağ split WebView henüz görünür değilse sağ panel de kopyalanır
        let partial_split = compute_render_blit_rects(w, h, 1.0, false, true, false, false, &[left_wv]);
        let mut p_dst = vec![0x11111111u32; w * h];
        blit_pixmap_rects_to_xrgb(&src, &mut p_dst, w, &partial_split);
        assert_eq!(p_dst[400 * w + 400], 0x11111111);
        assert_eq!(p_dst[400 * w + 900], 0x00123456);

        // Özel renderer, WebView yok ve resize fallback tam blit döndürür; tam ekran WebView 0 rect döndürür
        let full = vec![BlitRect { x: 0, y: 0, w, h }];
        assert_eq!(compute_render_blit_rects(w, h, 1.0, false, true, true, false, &[left_wv, right_wv]), full);
        assert_eq!(compute_render_blit_rects(w, h, 1.0, false, false, false, false, &[left_wv, right_wv]), full);
        assert_eq!(compute_render_blit_rects(w, h, 1.0, false, true, false, true, &[left_wv, right_wv]), full);
        assert!(compute_render_blit_rects(w, h, 1.0, true, true, false, false, &[left_wv, right_wv]).is_empty());
    }

    #[test]
    fn instance_mailbox_idle_scheduling_waits_when_watching_and_polls_on_fallback() {
        let now = Instant::now();
        let poll = crate::instance::MAILBOX_POLL_INTERVAL;

        // Sağlıklı watcher ve boş kuyruk -> instance_wait=None -> ControlFlow::Wait.
        let watching_idle = compute_instance_mailbox_wait(
            true,
            InstanceMailboxMode::Watching,
            false,
            false,
            false,
            Some(now),
            now,
        );
        assert_eq!(watching_idle, None);
        assert_eq!(
            crate::hw_accel::next_wait_deadline(now, &[None, watching_idle, None, None, None]),
            None
        );

        // İlk tarama, wake_pending veya has_more devamında (Watching modunda bile) anlık uyanma.
        assert_eq!(
            compute_instance_mailbox_wait(
                true,
                InstanceMailboxMode::Watching,
                true,
                false,
                false,
                Some(now),
                now,
            ),
            Some(std::time::Duration::ZERO)
        );
        assert_eq!(
            compute_instance_mailbox_wait(
                true,
                InstanceMailboxMode::Watching,
                false,
                true,
                false,
                Some(now),
                now,
            ),
            Some(std::time::Duration::ZERO)
        );
        assert_eq!(
            compute_instance_mailbox_wait(
                true,
                InstanceMailboxMode::Watching,
                false,
                false,
                true,
                Some(now),
                now,
            ),
            Some(std::time::Duration::ZERO)
        );

        // Fallback modunda ilk tarama/wake anında, sonra kalan 400ms aralığında bekler.
        assert_eq!(
            compute_instance_mailbox_wait(
                true,
                InstanceMailboxMode::PollingFallback,
                false,
                false,
                false,
                None,
                now,
            ),
            Some(std::time::Duration::ZERO)
        );
        let elapsed = std::time::Duration::from_millis(120);
        assert_eq!(
            compute_instance_mailbox_wait(
                true,
                InstanceMailboxMode::PollingFallback,
                false,
                true,
                false,
                Some(now),
                now + elapsed,
            ),
            Some(std::time::Duration::ZERO)
        );
        assert_eq!(
            compute_instance_mailbox_wait(
                true,
                InstanceMailboxMode::PollingFallback,
                false,
                false,
                false,
                Some(now),
                now + elapsed,
            ),
            Some(poll - elapsed)
        );
        assert_eq!(
            compute_instance_mailbox_wait(
                true,
                InstanceMailboxMode::PollingFallback,
                false,
                false,
                false,
                Some(now),
                now + poll + std::time::Duration::from_millis(10),
            ),
            Some(std::time::Duration::ZERO)
        );

        // Mailbox yok veya Disabled -> None.
        assert_eq!(
            compute_instance_mailbox_wait(
                false,
                InstanceMailboxMode::PollingFallback,
                true,
                true,
                true,
                None,
                now,
            ),
            None
        );
        assert_eq!(
            compute_instance_mailbox_wait(
                true,
                InstanceMailboxMode::Disabled,
                true,
                true,
                true,
                None,
                now,
            ),
            None
        );

        // should_drain_instance_mailbox tüm geçişleri doğru ayırt etmeli.
        assert!(!should_drain_instance_mailbox(
            InstanceMailboxMode::Disabled,
            true,
            true,
            true,
            None,
            now,
        ));
        assert!(!should_drain_instance_mailbox(
            InstanceMailboxMode::Watching,
            false,
            false,
            false,
            None,
            now,
        ));
        assert!(should_drain_instance_mailbox(
            InstanceMailboxMode::Watching,
            true,
            false,
            false,
            Some(now),
            now,
        ));
        assert!(should_drain_instance_mailbox(
            InstanceMailboxMode::Watching,
            false,
            true,
            false,
            Some(now),
            now,
        ));
        assert!(should_drain_instance_mailbox(
            InstanceMailboxMode::Watching,
            false,
            false,
            true,
            Some(now),
            now,
        ));
        assert!(should_drain_instance_mailbox(
            InstanceMailboxMode::PollingFallback,
            false,
            false,
            false,
            None,
            now,
        ));
        assert!(!should_drain_instance_mailbox(
            InstanceMailboxMode::PollingFallback,
            false,
            false,
            false,
            Some(now),
            now + std::time::Duration::from_millis(100),
        ));
        assert!(should_drain_instance_mailbox(
            InstanceMailboxMode::PollingFallback,
            false,
            false,
            false,
            Some(now),
            now + poll,
        ));
    }

    #[test]
    fn browser_process_exit_kind_ignores_other_process_failures() {
        #[cfg(windows)]
        {
            use webview2_com::Microsoft::Web::WebView2::Win32::*;
            assert!(is_browser_process_exited_kind(
                COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED.0
            ));
            assert!(!is_browser_process_exited_kind(
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED.0
            ));
            assert!(!is_browser_process_exited_kind(
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE.0
            ));
            assert!(!is_browser_process_exited_kind(
                COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED.0
            ));
            assert!(!is_browser_process_exited_kind(
                COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED.0
            ));
            assert!(!is_browser_process_exited_kind(
                COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED.0
            ));
            assert!(!is_browser_process_exited_kind(
                COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED.0
            ));
        }
        #[cfg(not(windows))]
        {
            assert!(is_browser_process_exited_kind(0));
            assert!(!is_browser_process_exited_kind(1));
            assert!(!is_browser_process_exited_kind(2));
        }
    }

    #[test]
    fn browser_process_exit_filtering_blocks_stale_duplicate_shutdown_and_unaffected_envs() {
        let mut meta = HashMap::new();
        meta.insert(
            1,
            WebViewMeta {
                instance_id: 10,
                env_generation: 2,
                browser_process_id: Some(4200),
                incognito: false,
                #[cfg(windows)]
                download_starting_token: None,
                #[cfg(windows)]
                process_failed_token: Some(101),
            },
        );
        meta.insert(
            2,
            WebViewMeta {
                instance_id: 11,
                env_generation: 2,
                browser_process_id: Some(4200),
                incognito: true,
                #[cfg(windows)]
                download_starting_token: None,
                #[cfg(windows)]
                process_failed_token: Some(102),
            },
        );
        meta.insert(
            3,
            WebViewMeta {
                instance_id: 12,
                env_generation: 2,
                browser_process_id: None,
                incognito: false,
                #[cfg(windows)]
                download_starting_token: None,
                #[cfg(windows)]
                process_failed_token: Some(103),
            },
        );
        meta.insert(
            4,
            WebViewMeta {
                instance_id: 13,
                env_generation: 2,
                browser_process_id: Some(9900),
                incognito: false,
                #[cfg(windows)]
                download_starting_token: None,
                #[cfg(windows)]
                process_failed_token: Some(104),
            },
        );
        meta.insert(
            5,
            WebViewMeta {
                instance_id: 14,
                env_generation: 3,
                browser_process_id: None,
                incognito: false,
                #[cfg(windows)]
                download_starting_token: None,
                #[cfg(windows)]
                process_failed_token: Some(105),
            },
        );
        meta.insert(
            6,
            WebViewMeta {
                instance_id: 15,
                env_generation: 3,
                browser_process_id: Some(4200),
                incognito: false,
                #[cfg(windows)]
                download_starting_token: None,
                #[cfg(windows)]
                process_failed_token: Some(106),
            },
        );

        assert!(validate_browser_process_exit_event(false, &meta, 1, 10, 2));
        // Wrong instance_id (late/duplicate callback for replaced WebView).
        assert!(!validate_browser_process_exit_event(false, &meta, 1, 9, 2));
        // Old env_generation.
        assert!(!validate_browser_process_exit_event(false, &meta, 1, 10, 1));
        // Missing tab_id (already dropped/closed/slept).
        assert!(!validate_browser_process_exit_event(false, &meta, 99, 10, 2));
        // Shutdown ignores valid event too.
        assert!(!validate_browser_process_exit_event(true, &meta, 1, 10, 2));

        // Some(dead_pid): removes same dead PID (env_generation <= event) and None with same gen only.
        assert_eq!(select_affected_webviews(&meta, 2, Some(4200)), vec![1, 2, 3]);
        // Duplicate event after removal finds nothing valid.
        meta.remove(&1);
        meta.remove(&2);
        meta.remove(&3);
        assert!(!validate_browser_process_exit_event(false, &meta, 1, 10, 2));
        // Remaining unaffected env (tab 4) and newer generation (tabs 5, 6) stay intact.
        assert!(meta.contains_key(&4));
        assert!(meta.contains_key(&5));
        assert!(meta.contains_key(&6));

        // None browser_process_id: removes only matching env_generation.
        assert_eq!(select_affected_webviews(&meta, 2, None), vec![4]);
        assert_eq!(select_affected_webviews(&meta, 3, None), vec![5, 6]);
    }

    #[test]
    fn webview_recovery_state_enforces_backoff_budget_window_manual_retry_and_cancel() {
        let mut recovery = WebViewRecoveryState::default();
        let t0 = Instant::now();
        assert!(recovery.can_create_webviews());
        assert_eq!(recovery.next_wait(t0), None);

        // Attempt 1: 250ms backoff.
        assert_eq!(
            recovery.on_browser_process_exited(t0, &[1, 2]),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(250))
        );
        assert!(!recovery.can_create_webviews());
        assert!(!recovery.poll_due(t0 + std::time::Duration::from_millis(249)));
        assert_eq!(
            recovery.next_wait(t0 + std::time::Duration::from_millis(100)),
            Some(std::time::Duration::from_millis(150))
        );
        assert!(recovery.poll_due(t0 + std::time::Duration::from_millis(250)));
        assert!(recovery.can_create_webviews());
        assert!(recovery.is_recovering());
        assert!(recovery.mark_tab_recovered(1));
        assert!(!recovery.mark_tab_recovered(1));
        recovery.finish_recovery_sync();
        assert!(recovery.can_create_webviews());
        assert!(!recovery.is_recovering());
        // Passive tab 2 must not emit stale recovery once sync completed.
        assert!(!recovery.mark_tab_recovered(2));

        // Attempt 2: 600ms backoff.
        let t1 = t0 + std::time::Duration::from_secs(2);
        assert_eq!(
            recovery.on_browser_process_exited(t1, &[1]),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(600))
        );
        assert!(recovery.poll_due(t1 + std::time::Duration::from_millis(600)));

        // Failure during recovery consumes Attempt 3: 1200ms backoff.
        assert_eq!(
            recovery.on_recovery_create_failed(t1 + std::time::Duration::from_millis(600)),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(1200))
        );
        assert!(!recovery.can_create_webviews());
        assert!(recovery.poll_due(t1 + std::time::Duration::from_millis(1800)));

        // Further failure within rolling 30s window exhausts the budget (no infinite loop).
        assert_eq!(
            recovery.on_recovery_create_failed(t1 + std::time::Duration::from_millis(1800)),
            RecoveryDecision::Exhausted
        );
        assert!(recovery.is_exhausted());
        assert!(!recovery.can_create_webviews());
        assert_eq!(recovery.next_wait(t1 + std::time::Duration::from_secs(5)), None);
        assert!(!recovery.poll_due(t1 + std::time::Duration::from_secs(60)));

        // Manual retry clears exhaustion and allows recreating unrecovered tab 1.
        assert!(recovery.request_manual_retry());
        assert!(!recovery.is_exhausted());
        assert!(recovery.can_create_webviews());
        assert!(recovery.is_recovering());
        assert!(recovery.mark_tab_recovered(1));
        recovery.finish_recovery_sync();

        // After rolling 30s window expires, a fresh budget starts at 250ms again.
        let t_later = t1 + WEBVIEW_RECOVERY_WINDOW + std::time::Duration::from_secs(1);
        assert_eq!(
            recovery.on_browser_process_exited(t_later, &[1]),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(250))
        );

        // Cancel during shutdown clears backoff and pending recovery IDs.
        recovery.cancel();
        assert!(recovery.can_create_webviews());
        assert_eq!(recovery.next_wait(t_later), None);
        assert!(!recovery.mark_tab_recovered(1));

        // Exhausted budget resets after rolling window elapses on a fresh crash.
        let mut r2 = WebViewRecoveryState::default();
        assert_eq!(
            r2.on_browser_process_exited(t0, &[1]),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(250))
        );
        assert_eq!(
            r2.on_browser_process_exited(t0 + std::time::Duration::from_secs(1), &[1]),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(600))
        );
        assert_eq!(
            r2.on_browser_process_exited(t0 + std::time::Duration::from_secs(2), &[1]),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(1200))
        );
        assert_eq!(
            r2.on_browser_process_exited(t0 + std::time::Duration::from_secs(3), &[1]),
            RecoveryDecision::Exhausted
        );
        assert_eq!(
            r2.on_browser_process_exited(
                t0 + WEBVIEW_RECOVERY_WINDOW + std::time::Duration::from_secs(5),
                &[1],
            ),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(250))
        );
    }

    #[test]
    fn recovery_preserves_lazy_background_tabs_history_and_session_tabs() {
        let mut split = SplitViewState::default();
        assert_eq!(select_needed_webview_ids(Some(2), &split), vec![2]);

        split.active = true;
        split.left_tab_id = Some(2);
        split.right_tab_id = Some(4);
        assert_eq!(select_needed_webview_ids(Some(2), &split), vec![2, 4]);
        // Active tab 2 + split panes 2, 4 only; passive tabs 1 and 3 remain lazy.
        assert_eq!(select_needed_webview_ids(Some(1), &split), vec![1, 2, 4]);

        // Browser tabs, history, incognito flags remain untouched across recovery selection.
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-recovery-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let profile = crate::browser::ProfileStore::load_from_path(dir.join("profile.json"));
        let mut browser = Browser::with_profile(profile);
        let tab1 = browser.new_tab("https://one.example");
        let tab2 = browser.new_tab("https://two.example");
        let tab3 = browser.new_incognito_tab("https://three.example");
        let before_tabs: Vec<(u32, String, Vec<String>, bool)> = browser
            .tabs
            .iter()
            .map(|t| (t.id, t.url.clone(), t.history.clone(), t.incognito))
            .collect();
        let before_history_len = browser.profile.data.history.len();

        let mut split_recovery = SplitViewState::default();
        split_recovery.active = true;
        split_recovery.left_tab_id = Some(tab1);
        split_recovery.right_tab_id = Some(tab2);
        let needed = select_needed_webview_ids(Some(tab1), &split_recovery);
        assert_eq!(needed, vec![tab1, tab2]);
        assert!(!needed.contains(&tab3));

        let after_tabs: Vec<(u32, String, Vec<String>, bool)> = browser
            .tabs
            .iter()
            .map(|t| (t.id, t.url.clone(), t.history.clone(), t.incognito))
            .collect();
        assert_eq!(before_tabs, after_tabs);
        assert_eq!(browser.profile.data.history.len(), before_history_len);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn make_meta(
        instance_id: u64,
        env_generation: u64,
        browser_process_id: Option<u32>,
        incognito: bool,
        #[cfg_attr(not(windows), allow(unused_variables))] token: Option<i64>,
    ) -> WebViewMeta {
        WebViewMeta {
            instance_id,
            env_generation,
            browser_process_id,
            incognito,
            #[cfg(windows)]
            download_starting_token: None,
            #[cfg(windows)]
            process_failed_token: token,
        }
    }

    #[test]
    fn shutdown_gates_block_recovery_scheduling_poll_due_manual_retry_and_creation() {
        let t0 = Instant::now();

        // Paused state -> begin_shutdown permanently closes creation and retry gates.
        let mut paused = WebViewRecoveryState::default();
        assert_eq!(
            paused.on_browser_process_exited(t0, &[1, 2]),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(250))
        );
        paused.begin_shutdown();
        assert!(!paused.can_create_webviews());
        assert!(!paused.is_recovering());
        assert!(!paused.is_exhausted());
        assert!(!paused.is_paused_or_exhausted());
        assert_eq!(paused.next_wait(t0), None);
        assert!(!paused.poll_due(t0 + std::time::Duration::from_secs(10)));
        assert!(!paused.request_manual_retry());
        assert!(!paused.mark_tab_recovered(1));
        assert_eq!(
            paused.on_browser_process_exited(t0 + std::time::Duration::from_secs(1), &[3]),
            RecoveryDecision::Suppressed
        );
        assert_eq!(
            paused.on_recovery_create_failed(t0 + std::time::Duration::from_secs(2)),
            RecoveryDecision::Suppressed
        );
        assert!(!paused.can_create_webviews());

        // Exhausted state -> begin_shutdown blocks manual retry and fresh crash scheduling.
        let mut exhausted = WebViewRecoveryState::default();
        let _ = exhausted.on_browser_process_exited(t0, &[1]);
        let _ = exhausted.on_browser_process_exited(t0 + std::time::Duration::from_secs(1), &[1]);
        let _ = exhausted.on_browser_process_exited(t0 + std::time::Duration::from_secs(2), &[1]);
        assert_eq!(
            exhausted.on_browser_process_exited(t0 + std::time::Duration::from_secs(3), &[1]),
            RecoveryDecision::Exhausted
        );
        exhausted.begin_shutdown();
        assert!(!exhausted.is_exhausted());
        assert!(!exhausted.can_create_webviews());
        assert!(!exhausted.request_manual_retry());
        assert_eq!(
            exhausted.on_browser_process_exited(
                t0 + WEBVIEW_RECOVERY_WINDOW + std::time::Duration::from_secs(5),
                &[1],
            ),
            RecoveryDecision::Suppressed
        );

        // validate_browser_process_exit_event rejects valid views once shutting_down is true.
        let mut meta = HashMap::new();
        meta.insert(1, make_meta(10, 0, Some(4200), false, Some(1)));
        assert!(validate_browser_process_exit_event(false, &meta, 1, 10, 0));
        assert!(!validate_browser_process_exit_event(true, &meta, 1, 10, 0));
    }

    #[cfg(windows)]
    #[test]
    fn process_failed_token_take_is_idempotent_and_preserves_zero_token() {
        let mut zero_token = make_meta(1, 0, Some(4200), false, Some(0));
        assert_eq!(zero_token.take_process_failed_token(), Some(0));
        assert_eq!(zero_token.take_process_failed_token(), None);

        let mut nonzero_token = make_meta(2, 0, Some(4200), false, Some(77));
        assert_eq!(nonzero_token.take_process_failed_token(), Some(77));
        assert_eq!(nonzero_token.take_process_failed_token(), None);

        let mut missing_token = make_meta(3, 0, None, false, None);
        assert_eq!(missing_token.take_process_failed_token(), None);
    }

    #[test]
    fn post_extension_sync_checks_identity_recovery_and_shutdown() {
        let mut meta = HashMap::new();
        meta.insert(1, make_meta(10, 2, Some(5000), false, Some(11)));

        assert_eq!(
            evaluate_post_extension_sync(false, true, true, &meta, 1, 10, 2),
            PostExtensionSyncAction::Continue
        );
        // Shutdown during wait_with_pump always aborts even with matching identity.
        assert_eq!(
            evaluate_post_extension_sync(true, true, true, &meta, 1, 10, 2),
            PostExtensionSyncAction::AbortShutdown
        );
        // View removed from self.webviews while meta still present.
        assert_eq!(
            evaluate_post_extension_sync(false, true, false, &meta, 1, 10, 2),
            PostExtensionSyncAction::StopCreating
        );
        // View crashed/replaced with new instance_id or env_generation.
        assert_eq!(
            evaluate_post_extension_sync(false, true, true, &meta, 1, 9, 2),
            PostExtensionSyncAction::StopCreating
        );
        assert_eq!(
            evaluate_post_extension_sync(false, true, true, &meta, 1, 10, 1),
            PostExtensionSyncAction::StopCreating
        );
        // Unrelated PID crashed and paused recovery while view 1 survived.
        assert_eq!(
            evaluate_post_extension_sync(false, false, true, &meta, 1, 10, 2),
            PostExtensionSyncAction::StopCreating
        );
        // Missing meta entry (view crashed/closed/slept during wait_with_pump).
        meta.remove(&1);
        assert_eq!(
            evaluate_post_extension_sync(false, true, true, &meta, 1, 10, 2),
            PostExtensionSyncAction::StopCreating
        );
    }

    #[test]
    fn browser_process_exit_dedup_none_pid_split_view_and_extension_reset() {
        let t0 = Instant::now();
        let mut recovery = WebViewRecoveryState::default();
        let mut meta = HashMap::new();
        // Split-view tabs 1 & 2 share dead PID 4200 in env_gen 0; tab 3 has None PID in env_gen 0;
        // tab 4 is an unaffected incognito view on PID 9900 in env_gen 0.
        meta.insert(1, make_meta(1, 0, Some(4200), false, Some(1)));
        meta.insert(2, make_meta(2, 0, Some(4200), false, Some(2)));
        meta.insert(3, make_meta(3, 0, None, false, Some(3)));
        meta.insert(4, make_meta(4, 0, Some(9900), true, Some(4)));

        // First event for tab 1 removes [1, 2, 3] and leaves tab 4 alive.
        assert!(validate_browser_process_exit_event(false, &meta, 1, 1, 0));
        let affected = select_affected_webviews(&meta, 0, Some(4200));
        assert_eq!(affected, vec![1, 2, 3]);
        let affected_non_incognito = affected
            .iter()
            .any(|id| meta.get(id).is_some_and(|m| !m.incognito));
        for id in &affected {
            meta.remove(id);
        }
        assert!(should_reset_extension_ui_after_exit(
            true,
            affected_non_incognito,
            &meta
        ));
        assert_eq!(
            recovery.on_browser_process_exited(t0, &affected),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(250))
        );

        // Duplicate events for tab 2 (same dead PID) and tab 3 (None PID) are rejected
        // and must NOT consume another retry attempt.
        assert!(!validate_browser_process_exit_event(false, &meta, 2, 2, 0));
        assert!(!validate_browser_process_exit_event(false, &meta, 3, 3, 0));
        assert_eq!(recovery.attempt_timestamps.len(), 1);

        // Recreate tab 1 in env_gen 1 reusing OS PID 4200; stale callback from old inst/gen is ignored.
        meta.insert(1, make_meta(10, 1, Some(4200), false, Some(10)));
        assert!(!validate_browser_process_exit_event(false, &meta, 1, 1, 0));
        assert!(meta.contains_key(&1));

        // Incognito crash on tab 4 while normal tab 1 remains alive must NOT reset extension_ui.
        assert!(validate_browser_process_exit_event(false, &meta, 4, 4, 0));
        let affected_incog = select_affected_webviews(&meta, 0, Some(9900));
        assert_eq!(affected_incog, vec![4]);
        let incog_non_private = affected_incog
            .iter()
            .any(|id| meta.get(id).is_some_and(|m| !m.incognito));
        for id in &affected_incog {
            meta.remove(id);
        }
        assert!(!incog_non_private);
        assert!(!should_reset_extension_ui_after_exit(true, false, &meta));
        assert!(meta.contains_key(&1));
        assert_eq!(
            recovery.on_browser_process_exited(t0 + std::time::Duration::from_secs(1), &affected_incog),
            RecoveryDecision::Scheduled(std::time::Duration::from_millis(600))
        );

        // Unknown-PID crash removes only matching generation and resets extension_ui once no normal tab remains.
        meta.insert(5, make_meta(11, 2, Some(7700), false, Some(11)));
        meta.insert(6, make_meta(12, 1, None, true, Some(12)));
        assert_eq!(select_affected_webviews(&meta, 1, None), vec![1, 6]);
        meta.remove(&1);
        meta.remove(&6);
        // If only tab 6 (incognito) had crashed and no normal tabs existed, extension_ui still resets.
        let mut only_none = HashMap::new();
        only_none.insert(6, make_meta(12, 1, None, true, Some(12)));
        only_none.remove(&6);
        assert!(should_reset_extension_ui_after_exit(true, false, &only_none));
        // Tab 5 in newer env_gen 2 stays intact.
        assert!(meta.contains_key(&5));
    }

    #[test]
    fn startup_target_kind_matches_expected_schemes_and_rejects_spurious_blank() {
        let data_target = StartupTargetKind::from_navigation_target(&NavigationTarget::Url(
            "data:text/html;charset=utf-8,%3Ctitle%3EBench%3C%2Ftitle%3E".to_string(),
        ));
        assert_eq!(data_target, StartupTargetKind::DataUrl);
        assert!(data_target.matches_loaded_url("data:text/html,ok"));
        assert!(data_target.matches_loaded_url("DATA:text/html,ok"));
        assert!(!data_target.matches_loaded_url("about:blank"));
        assert!(!data_target.matches_loaded_url("https://example.com"));

        let http_target = StartupTargetKind::from_navigation_target(&NavigationTarget::Url(
            "https://example.com/start".to_string(),
        ));
        assert_eq!(http_target, StartupTargetKind::HttpUrl);
        assert!(http_target.matches_loaded_url("https://example.com/start"));
        assert!(http_target.matches_loaded_url("http://example.com/redirect"));
        assert!(!http_target.matches_loaded_url("about:blank"));
        assert!(!http_target.matches_loaded_url("data:text/html,nope"));
        assert!(!http_target.matches_loaded_url("edge://newtab"));

        let html_target = StartupTargetKind::from_navigation_target(&NavigationTarget::Html {
            url: "about:welcome".to_string(),
            html: "<h1>Welcome</h1>".to_string(),
        });
        assert_eq!(html_target, StartupTargetKind::Html);
        assert!(html_target.matches_loaded_url("about:blank"));
        assert!(html_target.matches_loaded_url("data:text/html,welcome"));
        assert!(!html_target.matches_loaded_url("https://example.com"));

        let other_target = StartupTargetKind::from_navigation_target(&NavigationTarget::Url(
            "file:///C:/test.html".to_string(),
        ));
        assert_eq!(other_target, StartupTargetKind::Other);
        assert!(!other_target.matches_loaded_url("about:blank"));
        assert!(!other_target.matches_loaded_url("file:///C:/test.html"));
    }

    #[test]
    fn startup_page_load_tracker_buffers_during_build_without_clamping_or_polluting_on_error() {
        // build_as_child sırasında gelen ara about:blank reddedilir; gerçek data: tamponlanır.
        let mut ok_tracker = StartupPageLoadTracker::new(2, 1, 0, StartupTargetKind::DataUrl);
        assert_eq!(ok_tracker.on_wry_page_load_finished("about:blank", 110), None);
        assert_eq!(
            ok_tracker.on_wry_page_load_finished("data:text/html,bench", 132),
            None
        );
        // Daha sonra gelen ikinci olay ilk gerçek timestamp'in üzerine yazmaz.
        assert_eq!(
            ok_tracker.on_wry_page_load_finished("data:text/html,second", 140),
            None
        );
        // build 150ms'de dönse bile buffered ready_ms=132 clamp edilmeden döner.
        let buffered_ready = ok_tracker.activate(true);
        assert_eq!(buffered_ready, Some(132));
        // Yayınlandıktan sonra sonraki navigasyonlar yoksayılır.
        assert_eq!(
            ok_tracker.on_native_navigation_completed("data:text/html,later", true, false, 999),
            None
        );
        assert_eq!(
            ok_tracker.on_wry_page_load_finished("data:text/html,later", 999),
            None
        );

        // build_as_child başarısız olursa tamponlanan değer asla yayınlanmaz.
        let mut failed_tracker = StartupPageLoadTracker::new(2, 1, 0, StartupTargetKind::DataUrl);
        assert_eq!(
            failed_tracker.on_wry_page_load_finished("data:text/html,bench", 120),
            None
        );
        failed_tracker.abort();
        assert_eq!(failed_tracker.activate(true), None);
        assert_eq!(
            failed_tracker.on_native_navigation_completed("data:text/html,bench", true, false, 200),
            None
        );
    }

    #[test]
    fn startup_page_load_tracker_native_success_failure_cancel_and_wry_suppression() {
        // Windows native handler aktifken wry callback'i IsSuccess belirsiz olduğu için yoksayılır.
        let mut win_tracker = StartupPageLoadTracker::new(1, 1, 0, StartupTargetKind::HttpUrl);
        assert_eq!(win_tracker.activate(true), None);
        assert_eq!(
            win_tracker.on_wry_page_load_finished("https://example.com", 180),
            None
        );
        // Ara about:blank reddedilir ama tracker açık kalır.
        assert_eq!(
            win_tracker.on_native_navigation_completed("about:blank", true, false, 185),
            None
        );
        // İptal edilmiş ara navigasyon (örn. OxiShield HTTPS upgrade) tracker'ı kapatmaz.
        assert_eq!(
            win_tracker.on_native_navigation_completed("", false, true, 190),
            None
        );
        assert_eq!(
            win_tracker.on_native_navigation_completed("https://example.com", true, false, 245),
            Some(245)
        );
        // İkinci yükleme yoksayılır.
        assert_eq!(
            win_tracker.on_native_navigation_completed("https://example.com/next", true, false, 400),
            None
        );

        // İptal olmayan hata (DNS / bağlantı hatası) tracker'ı kapatır; sonraki manuel sayfa kirletemez.
        let mut err_tracker = StartupPageLoadTracker::new(1, 1, 0, StartupTargetKind::HttpUrl);
        assert_eq!(err_tracker.activate(true), None);
        assert_eq!(
            err_tracker.on_native_navigation_completed("", false, false, 210),
            None
        );
        assert_eq!(
            err_tracker.on_native_navigation_completed("https://later.example", true, false, 900),
            None
        );

        // native handler olmayan platformlarda wry callback'i hedef eşleşmesiyle çalışır.
        let mut wry_tracker = StartupPageLoadTracker::new(1, 1, 0, StartupTargetKind::Html);
        assert_eq!(wry_tracker.activate(false), None);
        assert_eq!(
            wry_tracker.on_wry_page_load_finished("https://unrelated.invalid", 100),
            None
        );
        assert_eq!(
            wry_tracker.on_wry_page_load_finished("about:blank", 155),
            Some(155)
        );
        assert_eq!(
            wry_tracker.on_wry_page_load_finished("data:text/html,again", 220),
            None
        );
    }

    #[test]
    fn startup_tracker_identity_and_non_recovery_end_to_end() {
        let origin = Instant::now();
        let mut metrics = crate::telemetry::StartupMetrics::new();
        metrics.set_origin(origin);

        // İlk view env_gen=0, !recovering ile sahiplenilir; ready_ms build sırasında < created_ms gelir.
        assert!(metrics.try_claim_startup_view(2, 1, 0, false));
        let mut tracker = StartupPageLoadTracker::new(2, 1, 0, StartupTargetKind::DataUrl);
        assert_eq!(
            tracker.on_wry_page_load_finished("data:text/html,tab2", 140),
            None
        );
        assert!(metrics.record_first_webview_at(2, 1, 0, 150));
        let ready_ms = tracker.activate(true).expect("buffered ready");
        assert!(metrics.record_first_page_ready_at(2, 1, 0, ready_ms));
        assert_eq!(metrics.first_webview_ms, Some(150));
        assert_eq!(metrics.first_page_ready_ms, Some(140));

        // İkinci sekme ve recovery view'i ilk açılış metriklerini değiştiremez.
        assert!(!metrics.try_claim_startup_view(3, 2, 0, false));
        assert!(!metrics.try_claim_startup_view(2, 3, 1, true));
        assert!(!metrics.record_first_webview_at(3, 2, 0, 300));
        assert!(!metrics.record_first_page_ready_at(2, 3, 1, 400));
        assert_eq!(metrics.first_webview_ms, Some(150));
        assert_eq!(metrics.first_page_ready_ms, Some(140));
    }

    #[test]
    fn startup_tracker_correlates_webview2_empty_source_for_data_url_by_navigation_id() {
        let mut data_tracker = StartupPageLoadTracker::new(2, 1, 0, StartupTargetKind::DataUrl);
        assert_eq!(data_tracker.activate(true), None);
        // Ara about:blank (nav_id=1) boş Source ile gelse bile reddedilir.
        data_tracker.on_native_navigation_starting(1, "about:blank");
        assert_eq!(
            data_tracker.on_native_navigation_completed_with_id(Some(1), "", true, false, 180),
            None
        );
        // Bilinmeyen nav_id + boş Source reddedilir.
        assert_eq!(
            data_tracker.on_native_navigation_completed_with_id(Some(99), "", true, false, 185),
            None
        );
        // Başarısız/iptal data: navigasyonu reddedilir.
        data_tracker.on_native_navigation_starting(2, "data:text/html;charset=utf-8,retry");
        assert_eq!(
            data_tracker.on_native_navigation_completed_with_id(Some(2), "", false, true, 190),
            None
        );
        // Gerçek başarılı data: navigasyonu (nav_id=3) boş Source ile gelse dahi kabul edilir.
        data_tracker.on_native_navigation_starting(
            3,
            "data:text/html;charset=utf-8,%3Ctitle%3EBench%20Tab%202%3C%2Ftitle%3E",
        );
        assert_eq!(
            data_tracker.on_native_navigation_completed_with_id(Some(3), "", true, false, 240),
            Some(240)
        );

        // HttpUrl veya Html hedefi boş Source'u hiçbir zaman kabul etmez.
        let mut http_tracker = StartupPageLoadTracker::new(1, 1, 0, StartupTargetKind::HttpUrl);
        assert_eq!(http_tracker.activate(true), None);
        http_tracker.on_native_navigation_starting(1, "data:text/html,nope");
        assert_eq!(
            http_tracker.on_native_navigation_completed_with_id(Some(1), "", true, false, 150),
            None
        );
        http_tracker.on_native_navigation_starting(2, "https://example.com");
        assert_eq!(
            http_tracker.on_native_navigation_completed_with_id(Some(2), "", true, false, 200),
            None
        );
        let mut html_tracker = StartupPageLoadTracker::new(1, 1, 0, StartupTargetKind::Html);
        assert_eq!(html_tracker.activate(true), None);
        html_tracker.on_native_navigation_starting(1, "data:text/html,nope");
        assert_eq!(
            html_tracker.on_native_navigation_completed_with_id(Some(1), "", true, false, 210),
            None
        );
    }

    #[test]
    fn visible_metadata_flags_transition_favicons_and_offscreen_a11y_stay_consistent() {
        let layout = horizontal_tab_layout(40, 39, 900.0, 0, true);
        let ids: Vec<u32> = (1..=40).collect();
        let mut groups = TabGroupRegistry::default();
        let gid = groups.create_group("İş", TabGroupColor::Blue);
        groups.assign_tab(1, gid);
        groups.assign_tab(2, gid);
        let sidebar = groups.sidebar(&ids, Some(40), VERTICAL_SIDEBAR_WIDTH, 86.0, 260.0, 0.0);
        assert!(sidebar.rows.iter().any(|r| r.index == Some(0)));
        assert!(layout.slots.iter().all(|s| s.index != 0));

        // Closing transition (!vertical_tabs && sidebar_w >= 60): both horizontal slots and sidebar rows are visible.
        let trans_flags = compute_visible_tab_flags(40, false, &layout, Some(&sidebar), true, VERTICAL_SIDEBAR_WIDTH);
        assert!(trans_flags[0]);
        assert!(trans_flags[39]);
        assert!(!trans_flags[15]);

        // Fullscreen hides all chrome metadata & favicon work.
        let fs_flags = compute_visible_tab_flags(40, false, &layout, Some(&sidebar), false, VERTICAL_SIDEBAR_WIDTH);
        assert!(fs_flags.iter().all(|&f| !f));

        // Opening transition (vertical_tabs && sidebar_w < 60): neither strip nor rows are drawn.
        let open_flags = compute_visible_tab_flags(40, true, &layout, Some(&sidebar), true, 40.0);
        assert!(open_flags.iter().all(|&f| !f));

        // Favicons respect transition visibility and keep incognito isolated.
        let mut cache = FaviconCache::new();
        let icon = Arc::new(Pixmap::new(1, 1).unwrap());
        cache.insert("site.example", Arc::clone(&icon));
        let tabs: Vec<TabInfo> = (0..40)
            .map(|i| TabInfo {
                id: (i + 1) as u32,
                title: String::new(),
                host: "site.example".to_string(),
                loading: false,
                incognito: i == 1,
                pinned: false,
                audible: false,
                muted: false,
            })
            .collect();
        let mut favs = vec![None; 40];
        populate_visible_tab_favicons(
            &mut favs,
            &tabs,
            false,
            &layout,
            Some(&sidebar),
            true,
            VERTICAL_SIDEBAR_WIDTH,
            &cache,
        );
        assert!(favs[0].is_some()); // visible in closing sidebar
        assert!(favs[1].is_none()); // incognito stays isolated
        assert!(favs[39].is_some()); // visible in horizontal strip
        assert!(favs[15].is_none()); // offscreen skipped

        // Offscreen a11y reads real titles from browser::Tab (including empty -> "Yeni Sekme") and detects changes.
        let mut raw_tabs: Vec<crate::browser::Tab> = (0..40)
            .map(|i| crate::browser::Tab {
                id: (i + 1) as u32,
                title: if i == 0 { String::new() } else { format!("Başlık {i}") },
                url: format!("https://site{i}.example/"),
                history: vec![format!("https://site{i}.example/")],
                history_pos: 0,
                zoom_percent: DEFAULT_ZOOM_PERCENT,
                loading: false,
                incognito: false,
                pinned: false,
                group_id: (i < 2).then_some(gid),
                audible: false,
                muted: false,
                favicon_url: None,
            })
            .collect();
        let a11y_state = Arc::new(Mutex::new(crate::a11y::ChromeA11yState {
            snapshot: crate::a11y::ChromeA11ySnapshot {
                scale: 1.0,
                menu_focused: false,
                window_title: "OxiBrowser".to_string(),
                url_value: String::new(),
                url_focused: false,
                url_bounds: (0.0, 0.0, 0.0, 0.0),
                tabs: Vec::new(),
                back_bounds: (0.0, 0.0, 0.0, 0.0),
                forward_bounds: (0.0, 0.0, 0.0, 0.0),
                reload_bounds: (0.0, 0.0, 0.0, 0.0),
                home_bounds: (0.0, 0.0, 0.0, 0.0),
                new_tab_bounds: (0.0, 0.0, 0.0, 0.0),
                menu_bounds: (0.0, 0.0, 0.0, 0.0),
                tablist_bounds: (0.0, 0.0, 0.0, 0.0),
            },
            tab_scroll: crate::a11y::A11yTabScrollControls::default(),
            toolbar_controls: Vec::new(),
            focused_node_id: None,
        }));
        let built_h = prepare_a11y_tabs_update(
            &a11y_state,
            &raw_tabs,
            39,
            false,
            &groups,
            None,
            Some(40),
            &layout,
            0.0,
            CHROME_HEIGHT,
            600.0,
            0.0,
        )
        .expect("initial horizontal a11y tabs");
        assert_eq!(built_h.len(), 40);
        assert_eq!(built_h[0].title, "Yeni Sekme");
        assert_eq!(built_h[15].title, "Başlık 15");
        a11y_state.lock().unwrap().snapshot.tabs = built_h;
        assert!(prepare_a11y_tabs_update(
            &a11y_state,
            &raw_tabs,
            39,
            false,
            &groups,
            None,
            Some(40),
            &layout,
            0.0,
            CHROME_HEIGHT,
            600.0,
            0.0,
        )
        .is_none());
        raw_tabs[0].title = "Güncellendi".to_string();
        let updated_h = prepare_a11y_tabs_update(
            &a11y_state,
            &raw_tabs,
            39,
            false,
            &groups,
            None,
            Some(40),
            &layout,
            0.0,
            CHROME_HEIGHT,
            600.0,
            0.0,
        )
        .expect("offscreen title update must refresh a11y");
        assert_eq!(updated_h[0].title, "Güncellendi");

        let vertical = |tabs: &[crate::browser::Tab], registry: &TabGroupRegistry, scroll| {
            prepare_a11y_tabs_update(
                &a11y_state, tabs, 39, true, registry, Some(&ids), Some(40), &layout,
                VERTICAL_SIDEBAR_WIDTH, CHROME_HEIGHT, 260.0, scroll,
            )
        };
        let plain = TabGroupRegistry::default();
        let ungrouped = vertical(&raw_tabs, &plain, 0.0).unwrap();
        assert_eq!(ungrouped.len(), 40);
        a11y_state.lock().unwrap().snapshot.tabs = ungrouped;
        assert!(vertical(&raw_tabs, &plain, 0.0).is_none());
        assert!(vertical(&raw_tabs, &plain, 34.0).is_some());

        let expanded = vertical(&raw_tabs, &groups, 0.0).unwrap();
        assert_eq!(expanded.len(), 41);
        assert!(expanded[0].is_group && expanded[0].selected);
        a11y_state.lock().unwrap().snapshot.tabs = expanded;
        assert!(vertical(&raw_tabs, &groups, 0.0).is_none());
        groups.toggle_collapse(gid);
        let collapsed = vertical(&raw_tabs, &groups, 0.0).unwrap();
        assert_eq!(collapsed.len(), 39);
        assert!(collapsed[0].is_group && !collapsed[0].selected);
        a11y_state.lock().unwrap().snapshot.tabs = collapsed;
        raw_tabs[35].title = "Dikey".to_string();
        let changed = vertical(&raw_tabs, &groups, 0.0).unwrap();
        assert_eq!(changed.iter().find(|t| t.id == 36).unwrap().title, "Dikey");
    }

    #[test]
    fn favicon_idle_background_wait_skips_favicon_and_preserves_installers() {
        let now = Instant::now();
        let idle = favicon_idle_background_wait(false, false);
        assert_eq!(idle, None);
        assert_eq!(
            crate::hw_accel::next_wait_deadline(now, &[idle, None, None, None, None, None]),
            None
        );
        assert_eq!(
            favicon_idle_background_wait(true, false),
            Some(crate::hw_accel::BACKGROUND_POLL_INTERVAL)
        );
        assert_eq!(
            favicon_idle_background_wait(false, true),
            Some(crate::hw_accel::BACKGROUND_POLL_INTERVAL)
        );
    }

    #[test]
    fn phase_47_tab_cycle_state_keeps_identity_across_close_and_rejects_wrong_window() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("oxi-p47-cycle-{}-{nonce}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut b1 = Browser::with_profile(crate::browser::ProfileStore::load_from_path(
            dir.join("p1.json"),
        ));
        let mut b2 = Browser::with_profile(crate::browser::ProfileStore::load_from_path(
            dir.join("p2.json"),
        ));
        let t1 = b1.new_tab("https://a.example/");
        let t2 = b1.new_tab("https://b.example/");
        let t3 = b1.new_tab("https://c.example/");
        let t4 = b1.new_tab("https://d.example/");
        let _ = b2.new_tab("https://other.example/");

        assert!(b1.switch_to_tab_id(t2));
        assert!(b1.switch_to_tab_id(t1));
        assert_eq!(b1.mru_tab_ids(), vec![t1, t2, t4, t3]);

        // Start forward cycle -> highlights t2 (previous active).
        let mut cycle = TabCycleState::start(b1.window_owner_id(), b1.mru_tab_ids(), true).unwrap();
        assert_eq!(cycle.selected_id(), Some(t2));
        // Step forward -> t4.
        assert_eq!(cycle.step(&[t1, t2, t3, t4], true), Some(t4));
        // Earlier tab (t2) closes while t4 is selected -> keeps t4 selected.
        cycle.prune(&[t1, t3, t4]);
        assert_eq!(cycle.selected_id(), Some(t4));
        // Selected tab (t4) closes -> clamps safely to remaining open tab t3.
        cycle.prune(&[t1, t3]);
        assert_eq!(cycle.selected_id(), Some(t3));
        assert_eq!(cycle.resolve_commit(&b1), Some(t3));
        // Wrong window (b2) rejects commit even if tab IDs collide.
        assert_eq!(cycle.resolve_commit(&b2), None);
        // Closing all remaining tabs returns None safely.
        cycle.prune(&[]);
        assert_eq!(cycle.resolve_commit(&b1), None);
        assert!(TabCycleState::start(b1.window_owner_id(), vec![t1], true).is_none());

        // Shortcut allowlist & JS keyup commit hook & settings action guard.
        assert_eq!(parse_shortcut_action("ctrl-tab-commit"), Some("ctrl-tab-commit"));
        assert_eq!(parse_shortcut_action("prev-active-tab"), Some("prev-active-tab"));
        let js = shortcut_forwarder_script();
        assert!(js.contains("__oxiCtrlTabPending"));
        assert!(js.contains("ctrl-tab-commit"));
        assert!(js.contains("addEventListener('blur'"));
        assert!(js.contains("primary && !e.altKey && k === 'tab'"));
        assert!(allow_internal_navigation(Some("about:settings"), "about:action/toggle-ctrl-tab-mru"));
        assert!(!allow_internal_navigation(Some("https://evil.example/"), "about:action/toggle-ctrl-tab-mru"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn phase_47_horizontal_and_vertical_switch_reveal_collapsed_group_and_stay_consistent() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("oxi-p47-layout-{}-{nonce}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut b = Browser::with_profile(crate::browser::ProfileStore::load_from_path(
            dir.join("layout.json"),
        ));
        let gid = b.tab_groups.create_group("İş", TabGroupColor::Amber);
        let mut ids = Vec::with_capacity(50);
        for i in 0..50 {
            let id = b.new_tab(&format!("https://s{}.example/{i}", i % 5));
            b.tab_mut(id).unwrap().title = format!("Tab {i}");
            if i < 10 {
                b.tab_mut(id).unwrap().group_id = Some(gid);
                b.tab_groups.assign_tab(id, gid);
            }
            ids.push(id);
        }
        assert!(b.tab_groups.toggle_collapse(gid));
        // Currently active is tab 49 (outside collapsed group).
        let collapsed_entries = b.tab_groups.sidebar_entries(&ids, b.active_tab_id());
        assert!(!collapsed_entries.iter().any(|e| e.tab_id == Some(ids[3])));

        // Switch via stable ID to tab 3 inside collapsed group -> reveals in BOTH layouts.
        let res = b.switch_to_tab_id_for_window(b.window_owner_id(), ids[3]);
        assert!(res.found && res.active_changed && res.group_expanded);
        assert!(!b.tab_groups.group(gid).unwrap().collapsed);
        let h_layout = horizontal_tab_layout(b.tabs.len(), b.active_tab, 1200.0, 40, true);
        assert!(h_layout.slots.iter().any(|s| s.index == 3));
        let v_list = b.tab_groups.sidebar_with_options(
            &ids,
            b.active_tab_id(),
            VERTICAL_SIDEBAR_WIDTH,
            CHROME_HEIGHT,
            720.0,
            9999.0,
            true,
        );
        assert!(v_list.rows.iter().any(|r| r.tab_id == Some(ids[3])));
        assert_eq!(b.current_url, "https://s3.example/3");
        assert_eq!(b.url_bar_text, "https://s3.example/3");
        assert_eq!(b.page_title, "Tab 3");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn phase_47_background_nav_preserves_mru_and_collapsed_group() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("oxi-p47-bg-{}-{nonce}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut b = Browser::with_profile(crate::browser::ProfileStore::load_from_path(
            dir.join("bg.json"),
        ));
        let t1 = b.new_tab("https://one.example/");
        let t2 = b.new_tab("about:settings");
        let t3 = b.new_tab("https://three.example/");
        let gid = b.tab_groups.create_group("Arka Plan", TabGroupColor::Teal);
        assert!(b.tab_groups.assign_tab(t2, gid));
        b.tab_mut(t2).unwrap().group_id = Some(gid);
        assert!(b.tab_groups.toggle_collapse(gid));
        assert!(b.switch_to_tab_id(t1));
        assert!(b.switch_to_tab_id(t3));
        let mru_before = b.mru_tab_ids();

        let res = BrowserApp::navigate_background_tab_in_browser(
            &mut b,
            t2,
            "about:action/set-theme/dark",
        );
        assert!(res.is_some());
        assert_eq!(b.active_tab_id(), Some(t3));
        assert_eq!(b.previous_active_tab_id(), Some(t1));
        assert_eq!(b.mru_tab_ids(), mru_before);
        assert!(b.tab_groups.group(gid).unwrap().collapsed);
        assert_eq!(b.profile.data.settings.theme_mode, crate::theme::ThemeMode::Dark);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn phase_51_restore_focus_and_popup_policy_cover_missing_origin() {
        use crate::a11y::{
            resolve_restore_focus, validate_popup_action_request, A11ySurfaceKind,
            RestoreFocusOutcome,
        };
        assert_eq!(resolve_restore_focus(true, true), RestoreFocusOutcome::Origin);
        assert_eq!(resolve_restore_focus(false, true), RestoreFocusOutcome::MenuFallback);
        assert_eq!(resolve_restore_focus(false, false), RestoreFocusOutcome::WebViewFallback);
        assert!(!A11ySurfaceKind::OmniboxOverlay.allows_own_adapter());
        for kind in [
            A11ySurfaceKind::ChromeMenu,
            A11ySurfaceKind::BookmarksOverflow,
            A11ySurfaceKind::CommandPalette,
            A11ySurfaceKind::DownloadsPanel,
            A11ySurfaceKind::SettingsPanel,
            A11ySurfaceKind::MediaPanel,
        ] {
            assert!(kind.allows_own_adapter());
            assert!(kind.is_focusable_popup());
            assert!(validate_popup_action_request(
                accesskit::TreeId::ROOT,
                kind,
                Some(kind),
                9,
                Some(9),
            ));
            assert!(!validate_popup_action_request(
                accesskit::TreeId::ROOT,
                kind,
                None,
                9,
                None,
            ));
        }
    }

    #[test]
    fn phase_51_find_bar_and_bookmarks_bar_draw_focus_and_a11y_match() {
        let mut find_state = FindBarState::new();
        find_state.open_with_last("istanbul");
        find_state.set_match_counts(2, 4);
        let r = find_bar::FindBarRects::compute(1024.0, CHROME_HEIGHT);
        let palette = ThemePalette::resolve(crate::theme::ThemeMode::Light, false);
        let dark = ThemePalette::resolve(crate::theme::ThemeMode::Dark, false);
        for (scale, pal) in [(1.0_f32, &palette), (1.25, &dark), (1.5, &palette)] {
            let mut pm = Pixmap::new((1024.0 * scale) as u32, (FIND_BAR_HEIGHT * scale) as u32).unwrap();
            let width = pm.width();
            find_bar::draw_find_bar_with_focus(
                &mut pm,
                width,
                0.0,
                &find_state,
                Some(FindBarHit::Next),
                None,
                scale,
                1024.0,
                pal,
            );
            assert!(pm.data().iter().any(|&b| b != 0));
        }
        assert_eq!(FindBarHit::step_focus(Some(FindBarHit::Input), true), FindBarHit::Prev);
        assert_eq!(FindBarHit::step_focus(Some(FindBarHit::Close), true), FindBarHit::Input);
        assert_eq!(FindBarHit::step_focus(Some(FindBarHit::Input), false), FindBarHit::Close);

        let chips = vec![
            chrome_menu::BookmarksBarChip {
                label: "OxiVault".to_string(),
                url: "about:vault".to_string(),
                x: 12.0,
                y: 4.0,
                w: 78.0,
                h: 22.0,
                is_overflow: false,
            },
            chrome_menu::BookmarksBarChip {
                label: "Diğer yer imleri ▾".to_string(),
                url: chrome_menu::BOOKMARKS_OVERFLOW_SENTINEL.to_string(),
                x: 96.0,
                y: 4.0,
                w: 132.0,
                h: 22.0,
                is_overflow: true,
            },
        ];
        let mut bm_pm = Pixmap::new(1024, BOOKMARKS_BAR_HEIGHT as u32).unwrap();
        chrome_menu::draw_bookmarks_bar_chips_with_focus(
            &mut bm_pm,
            1024,
            0.0,
            &chips,
            None,
            Some(chrome_menu::BOOKMARKS_OVERFLOW_SENTINEL),
            1.0,
            &dark,
        );
        assert!(bm_pm.data().iter().any(|&b| b != 0));
        assert!(r.next_x + r.next_w <= r.close_x);
    }

    #[test]
    fn phase_51_incognito_tab_titles_redacted_in_main_a11y_builders() {
        let mut inc = crate::browser::Tab {
            id: 42,
            title: "Gizli Banka Hesabı".to_string(),
            url: "https://private-bank.example".to_string(),
            history: Vec::new(),
            history_pos: 0,
            zoom_percent: DEFAULT_ZOOM_PERCENT,
            loading: false,
            incognito: true,
            pinned: false,
            group_id: None,
            audible: false,
            muted: false,
            favicon_url: None,
        };
        let pub_tab = crate::browser::Tab {
            id: 43,
            title: "Açık Sayfa".to_string(),
            incognito: false,
            ..inc.clone()
        };
        let tabs = [inc.clone(), pub_tab];
        let layout = horizontal_tab_layout(tabs.len(), 0, 1024.0, 0, true);
        let h_a11y = build_horizontal_a11y_tabs(&tabs, 0, &layout);
        assert_eq!(h_a11y[0].title, "Gizli sekme");
        assert_eq!(h_a11y[1].title, "Açık Sayfa");
        assert!(a11y_tabs_match_horizontal(&h_a11y, &tabs, 0, &layout));

        let v_a11y = build_vertical_a11y_tabs_ungrouped(&tabs, 0, 220.0, 86.0, 500.0, 0.0);
        assert_eq!(v_a11y[0].title, "Gizli sekme");
        assert_eq!(v_a11y[1].title, "Açık Sayfa");
        assert!(a11y_tabs_match_vertical_ungrouped(&v_a11y, &tabs, 0, 220.0, 86.0, 500.0, 0.0));

        inc.title = "Farklı Gizli Başlık".to_string();
        assert!(a11y_tabs_match_horizontal(&h_a11y, &[inc, tabs[1].clone()], 0, &layout));
    }
}
