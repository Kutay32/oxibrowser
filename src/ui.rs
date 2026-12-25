/// Browser UI - winit + softbuffer ile pencere yönetimi
use crate::browser::{Browser, CookieItem, NavigationTarget, DEFAULT_ZOOM_PERCENT};
use crate::chrome_menu::{
    self, MenuAction, MenuPopupState, BOOKMARKS_BAR_HEIGHT, POPUP_MENU_HEIGHT, POPUP_MENU_WIDTH,
};
use crate::find_bar::{self, FindBarHit, FindBarState, FIND_BAR_HEIGHT};
use crate::icons;
use crate::input::{
    extract_printable_text, sanitize_pasted_text, FocusTarget, ModifierFlags, ShortcutRateLimiter,
};
use crate::omnibox::{self, OmniboxSuggestion};
use crate::render::{fill_rounded_rect, fill_rounded_rect_top, fit_text_exact, stroke_rounded_rect};
use crate::shield::NavigationDecision;
use crate::tab_drag::{self, TabDragState};
use crate::types::{Color, TextAlign};
use serde::Deserialize;
use softbuffer::Surface;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorIcon, ResizeDirection, Window, WindowAttributes};
use wry::dpi::{LogicalPosition as WryLogicalPosition, LogicalSize as WryLogicalSize};
use wry::{NewWindowResponse, PageLoadEvent, Rect as WryRect, WebView, WebViewBuilder};

const TAB_STRIP_HEIGHT: f32 = 40.0;
const TOOLBAR_HEIGHT: f32 = 46.0;
const CHROME_HEIGHT: f32 = TAB_STRIP_HEIGHT + TOOLBAR_HEIGHT + 1.0;
const CAPTION_BTN_WIDTH: f32 = 46.0;
const CAPTION_AREA_WIDTH: f32 = CAPTION_BTN_WIDTH * 3.0;
const RESIZE_BORDER: f32 = 6.0;
const SCROLLBAR_WIDTH: f32 = 8.0;
const SCROLL_EASE_SECONDS: f32 = 0.10;
const MAX_VAULT_COPY_BYTES: usize = 8192;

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
    NewTab,
    CloseTab(usize),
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

enum ZoomChange {
    In,
    Out,
    Reset,
}

/// Browser UI yöneticisi
pub struct BrowserUI {
    browser: Arc<Mutex<Browser>>,
}

impl BrowserUI {
    pub fn new(browser: Browser) -> Self {
        Self {
            browser: Arc::new(Mutex::new(browser)),
        }
    }

    pub fn run(&mut self) -> Result<(), String> {
        let event_loop =
            EventLoop::new().map_err(|e| format!("Event loop oluşturulamadı: {}", e))?;

        let (profile_dir, hw_profile, dns_provider, ubol_enabled, cookie_policy) = self
            .browser
            .lock()
            .map(|b| {
                (
                    b.profile_dir(),
                    b.profile.data.settings.hw_accel_profile,
                    b.profile.data.settings.dns_provider,
                    b.profile.data.settings.adblock_ubol_enabled,
                    b.profile.data.settings.cookie_policy,
                )
            })
            .unwrap_or_else(|_| {
                (
                    std::env::temp_dir().join("oxibrowser-fallback"),
                    crate::hw_accel::HwAccelProfile::Auto,
                    crate::dns::DnsProvider::Cloudflare,
                    true,
                    crate::cookies::CookiePolicyMode::StandardBlockTrackers,
                )
            });

        let webview_data_dir = profile_dir.join("webview2-data");
        let _ = crate::dns::apply_doh_to_webview_local_state(&webview_data_dir, dns_provider);
        let _ = crate::tracker_guard::apply_privacy_prefs_to_webview(
            &webview_data_dir,
            cookie_policy != crate::cookies::CookiePolicyMode::AllowAll,
        );
        let launch_hw_args = crate::hw_accel::build_browser_launch_args(hw_profile, dns_provider);
        let active_extensions_dir =
            crate::adblock::sync_active_extensions_dir(&profile_dir, ubol_enabled);
        let web_context = wry::WebContext::new(Some(webview_data_dir));
        let pending_ubol_result: Arc<
            Mutex<Option<Result<crate::adblock::UbolMetadata, String>>>,
        > = Arc::new(Mutex::new(None));
        let mut ubol_install_running = false;

        if ubol_enabled
            && active_extensions_dir.is_none()
            && std::env::var_os("OXIBROWSER_OFFLINE").is_none()
        {
            if let Ok(mut b) = self.browser.lock() {
                b.ubol_status = crate::adblock::UbolStatus::Installing;
            }
            ubol_install_running = true;
            let p_dir = profile_dir.clone();
            let slot = pending_ubol_result.clone();
            let _ = std::thread::Builder::new()
                .name("oxibrowser-ubol-setup".to_string())
                .spawn(move || {
                    let res = crate::adblock::install_or_update_ubol(&p_dir);
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(res);
                    }
                });
        }

        let mut app = BrowserApp {
            ui: self.browser.clone(),
            pixmap: None,
            window: None,
            context: None,
            surface: None,
            cursor_pos: PhysicalPosition::new(0.0, 0.0),
            mouse_down: false,
            modifiers: winit::keyboard::ModifiersState::empty(),
            webviews: HashMap::new(),
            last_autofill_keys: HashMap::new(),
            launch_hw_args,
            web_context,
            active_extensions_dir,
            ubol_install_running,
            pending_ubol_result,
            tab_last_active: HashMap::new(),
            last_sleep_sweep: Instant::now(),
            scroll_target: 0.0,
            scroll_animating: false,
            last_scroll_frame: None,
            needs_redraw: true,
            hovered_tab_index: None,
            hovered_close_tab: None,
            hovered_new_tab: false,
            hovered_toolbar_btn: None,
            menu_open: false,
            hovered_menu_action: None,
            menu_window: None,
            menu_surface: None,
            menu_pixmap: None,
            menu_cursor_pos: PhysicalPosition::new(0.0, 0.0),
            menu_needs_open: false,
            menu_needs_redraw: false,
            menu_closed_at: None,
            omnibox_suggestions: Vec::new(),
            omnibox_selected: None,
            hovered_omnibox_row: None,
            hovered_bookmark_url: None,
            active_autofill_banner: None,
            hovered_autofill_btn: None,
            last_banner_check_key: None,
            dismissed_unlock_banners: HashSet::new(),
            hovered_link_url: None,
            window_width: 1024.0,
            scale_factor: 1.0,
            url_input: crate::url_input::UrlInputState::new(),
            focus_target: FocusTarget::WebPage,
            find_bar: FindBarState::new(),
            shortcut_limiter: Arc::new(Mutex::new(ShortcutRateLimiter::default())),
            pending_shortcuts: Arc::new(Mutex::new(Vec::new())),
            pending_vault_actions: Arc::new(Mutex::new(Vec::new())),
            pending_copy_texts: Arc::new(Mutex::new(Vec::new())),
            pending_webview_focus: Arc::new(Mutex::new(false)),
            pending_find_results: Arc::new(Mutex::new(None)),
            pending_https_upgrades: Arc::new(Mutex::new(Vec::new())),
            pending_cookie_sweeps: Arc::new(Mutex::new(Vec::new())),
            pending_start_searches: Arc::new(Mutex::new(Vec::new())),
            pending_pick_download_dir: Arc::new(Mutex::new(false)),
            pending_html_fullscreen: Arc::new(Mutex::new(None)),
            last_window_title: String::new(),
            last_titlebar_click: None,
            anim_last_frame: None,
            loading_phase: 0.0,
            close_hover_alpha: 0.0,
            is_maximized: false,
            fullscreen: FullscreenState::default(),
            tab_drag: None,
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
    pixmap: Option<Pixmap>,
    window: Option<Arc<Window>>,
    context: Option<softbuffer::Context<Arc<Window>>>,
    surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    cursor_pos: PhysicalPosition<f64>,
    mouse_down: bool,
    modifiers: winit::keyboard::ModifiersState,
    webviews: HashMap<u32, WebView>,
    last_autofill_keys: HashMap<u32, String>,
    launch_hw_args: String,
    web_context: wry::WebContext,
    active_extensions_dir: Option<PathBuf>,
    ubol_install_running: bool,
    pending_ubol_result: Arc<Mutex<Option<Result<crate::adblock::UbolMetadata, String>>>>,
    tab_last_active: HashMap<u32, Instant>,
    last_sleep_sweep: Instant,
    scroll_target: f32,
    scroll_animating: bool,
    last_scroll_frame: Option<Instant>,
    needs_redraw: bool,
    hovered_tab_index: Option<usize>,
    hovered_close_tab: Option<usize>,
    hovered_new_tab: bool,
    hovered_toolbar_btn: Option<ChromeHit>,
    menu_open: bool,
    hovered_menu_action: Option<MenuAction>,
    menu_window: Option<Arc<Window>>,
    menu_surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    menu_pixmap: Option<Pixmap>,
    menu_cursor_pos: PhysicalPosition<f64>,
    menu_needs_open: bool,
    menu_needs_redraw: bool,
    menu_closed_at: Option<Instant>,
    omnibox_suggestions: Vec<OmniboxSuggestion>,
    omnibox_selected: Option<usize>,
    hovered_omnibox_row: Option<usize>,
    hovered_bookmark_url: Option<String>,
    active_autofill_banner: Option<crate::autofill_banner::AutofillBannerMode>,
    hovered_autofill_btn: Option<crate::autofill_banner::AutofillBannerHit>,
    last_banner_check_key: Option<(u32, String, usize, u8)>,
    dismissed_unlock_banners: HashSet<(u32, String)>,
    hovered_link_url: Option<String>,
    window_width: f32,
    scale_factor: f64,
    url_input: crate::url_input::UrlInputState,
    focus_target: FocusTarget,
    find_bar: FindBarState,
    shortcut_limiter: Arc<Mutex<ShortcutRateLimiter>>,
    pending_shortcuts: Arc<Mutex<Vec<String>>>,
    pending_vault_actions: Arc<Mutex<Vec<(u32, String, serde_json::Value)>>>,
    pending_copy_texts: Arc<Mutex<Vec<(u32, String, String)>>>,
    pending_webview_focus: Arc<Mutex<bool>>,
    pending_find_results: Arc<Mutex<Option<(u32, usize, usize)>>>,
    pending_https_upgrades: Arc<Mutex<Vec<(u32, String)>>>,
    pending_cookie_sweeps: Arc<Mutex<Vec<(u32, String)>>>,
    pending_start_searches: Arc<Mutex<Vec<String>>>,
    pending_pick_download_dir: Arc<Mutex<bool>>,
    pending_html_fullscreen: Arc<Mutex<Option<(u32, bool)>>>,
    last_window_title: String,
    last_titlebar_click: Option<(Instant, f32, f32)>,
    anim_last_frame: Option<Instant>,
    loading_phase: f32,
    close_hover_alpha: f32,
    is_maximized: bool,
    fullscreen: FullscreenState,
    tab_drag: Option<TabDragState>,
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

    fn sync_os_fullscreen(&mut self, os_active: bool) -> Option<u32> {
        if !os_active && self.is_active() {
            let html_tab = self.html_tab_id.take();
            self.user_fullscreen = false;
            self.restore_maximized = false;
            return html_tab;
        }
        None
    }
}

pub fn is_authorized_html_fullscreen_source(source_url: &str) -> bool {
    let lower = source_url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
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
    active: Option<usize>,
    total: Option<usize>,
    blocked_requests: Option<u64>,
    blocked_cookies: Option<u64>,
    fullscreen: Option<bool>,
}

#[derive(Clone)]
struct ChromeSnapshot {
    title: String,
    url: String,
    url_bar_text: String,
    url_bar_focused: bool,
    url_selection: Option<(usize, usize)>,
    url_cursor_char: usize,
    status: String,
    can_back: bool,
    can_forward: bool,
    loading: bool,
    tab_count: usize,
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
    bookmarks: Vec<crate::browser::Bookmark>,
    is_maximized: bool,
}

#[derive(Clone)]
struct TabInfo {
    title: String,
    loading: bool,
    incognito: bool,
    pinned: bool,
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
        // Açılır menü bağımsız floating popup penceresinde çizildiği için web alanını kaydırmaz.
        let _ = menu_open;
        let menu_h = 0.0;
        let omnibox_y = menu_y + menu_h;
        let omnibox_h = omnibox::omnibox_height(omnibox_count);
        let find_bar_y = omnibox_y + omnibox_h;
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

impl ApplicationHandler for BrowserApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window_attrs = WindowAttributes::default()
            .with_title("OxiBrowser")
            .with_window_icon(winit::window::Icon::from_rgba(icons::create_app_icon_rgba(64), 64, 64).ok())
            .with_inner_size(LogicalSize::new(1200.0, 800.0))
            .with_position(winit::dpi::LogicalPosition::new(100.0, 50.0))
            .with_visible(true)
            .with_resizable(true)
            .with_decorations(false);

        let window = event_loop
            .create_window(window_attrs)
            .expect("Pencere oluşturulamadı");
        window.set_ime_allowed(true);
        crate::win_focus::apply_win11_frameless_style(&window);

        let window = Arc::new(window);

        let context = softbuffer::Context::new(window.clone()).ok();
        self.context = context;

        if let Some(ref context) = self.context {
            let surface = Surface::new(context, window.clone()).ok();
            self.surface = surface;
        }

        self.window = Some(window.clone());
        self.lock_browser().startup_metrics.record_window_ready();

        let size = window.inner_size();
        self.scale_factor = window.scale_factor();
        self.pixmap = Pixmap::new(size.width.max(1), size.height.max(1));
        if let Some(ref mut p) = self.pixmap {
            p.fill(tiny_skia::Color::WHITE);
        }
        self.needs_redraw = true;
        self.sync_webviews();
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        if self.menu_window.as_ref().map(|w| w.id()) == Some(window_id) {
            self.handle_menu_window_event(event_loop, event);
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                self.close_menu_popup(false);
                if let Ok(mut browser) = self.ui.lock() {
                    browser.persist_session();
                    if let Err(err) = browser.profile.flush() {
                        log::warn!("Çıkışta profil diske yazılamadı: {err}");
                    }
                }
                event_loop.exit();
            }
            WindowEvent::Focused(false) => {
                self.mouse_down = false;
                self.tab_drag = None;
            }
            WindowEvent::Moved(_) => {
                if self.menu_open {
                    self.close_menu_popup(false);
                }
            }
            WindowEvent::Resized(size) => {
                if self.menu_open {
                    self.close_menu_popup(false);
                }
                if let Some(ref window) = self.window {
                    self.is_maximized = window.is_maximized();
                    let os_fs = window.fullscreen().is_some();
                    if let Some(html_tab) = self.fullscreen.sync_os_fullscreen(os_fs) {
                        self.exit_fullscreen_in_page(html_tab);
                    }
                }
                if size.width > 0 && size.height > 0 {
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
                    self.update_webview_bounds();
                    self.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.render();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let prev_hovered_tab = self.hovered_tab_index;
                let prev_hovered_close = self.hovered_close_tab;
                let prev_hovered_new = self.hovered_new_tab;
                let prev_hovered_btn = self.hovered_toolbar_btn;
                let prev_hovered_omnibox = self.hovered_omnibox_row;
                let prev_hovered_bookmark = self.hovered_bookmark_url.clone();
                let prev_hovered_autofill = self.hovered_autofill_btn;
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

                // Update tab hover & snapshot bookmarks
                let (tab_count, active_idx, bookmarks_bar_open, bookmarks) = {
                    let browser = self.lock_browser();
                    (
                        browser.tabs.len(),
                        browser.active_tab,
                        browser.profile.data.settings.show_bookmarks_bar,
                        if browser.profile.data.settings.show_bookmarks_bar {
                            browser
                                .profile
                                .data
                                .bookmarks
                                .iter()
                                .filter(|b| chrome_menu::is_safe_bookmark_url(&b.url))
                                .take(8)
                                .cloned()
                                .collect()
                        } else {
                            Vec::new()
                        },
                    )
                };
                let layout = ChromeLayerLayout::compute(
                    bookmarks_bar_open,
                    self.menu_open,
                    self.omnibox_suggestions.len(),
                    self.find_bar.open,
                    self.active_autofill_banner.is_some(),
                );
                // Sekme sürükle-bırak ile canlı yeniden sıralama
                if let Some(mut drag) = self.tab_drag {
                    if self.mouse_down {
                        drag.update(logical_mx);
                        let (slots, _) = tab_drag::compute_tab_slots(
                            tab_count,
                            logical_width,
                            CAPTION_AREA_WIDTH + 44.0,
                        );
                        let moved = {
                            let mut browser = self.lock_browser();
                            if let Some(cur_idx) =
                                browser.tabs.iter().position(|t| t.id == drag.tab_id)
                            {
                                let pinned_flags: Vec<bool> =
                                    browser.tabs.iter().map(|t| t.pinned).collect();
                                if let Some(target_idx) =
                                    drag.target_index(cur_idx, &slots, &pinned_flags)
                                {
                                    if browser.move_tab(cur_idx, target_idx) {
                                        if let Some(new_slot) =
                                            slots.iter().find(|s| s.index == target_idx)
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
                    }
                }

                self.hovered_tab_index = hit_test_tab(
                    logical_mx,
                    logical_my,
                    tab_count,
                    active_idx,
                    logical_width,
                );

                // Update toolbar & tab-strip control hover
                let hit = hit_test_at(
                    logical_mx,
                    logical_my,
                    logical_width,
                    tab_count,
                    active_idx,
                    self.find_bar.open,
                    layout.find_bar_y,
                );
                self.hovered_toolbar_btn = hit;
                self.hovered_close_tab = match hit {
                    Some(ChromeHit::CloseTab(idx)) => Some(idx),
                    _ => None,
                };
                self.hovered_new_tab = hit == Some(ChromeHit::NewTab);

                // Bookmarks bar / 3-Dot menu / Omnibox hover
                self.hovered_bookmark_url = if bookmarks_bar_open {
                    chrome_menu::hit_test_bookmarks_bar(
                        logical_mx,
                        logical_my,
                        layout.bookmarks_bar_y,
                        logical_width,
                        &bookmarks,
                    )
                } else {
                    None
                };
                self.hovered_omnibox_row = if !self.omnibox_suggestions.is_empty() {
                    omnibox::hit_test(
                        logical_mx,
                        logical_my,
                        layout.omnibox_y,
                        logical_width,
                        self.omnibox_suggestions.len(),
                    )
                } else {
                    None
                };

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
                    } else if matches!(hit, Some(ChromeHit::UrlBar | ChromeHit::FindInput)) {
                        CursorIcon::Text
                    } else if hit.is_some()
                        || self.hovered_tab_index.is_some()
                        || self.hovered_bookmark_url.is_some()
                        || self.hovered_omnibox_row.is_some()
                        || self.hovered_autofill_btn.is_some()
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
                {
                    self.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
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
                let logical_my = self.cursor_pos.y as f32 / self.scale_factor as f32;
                if logical_my < self.top_chrome_height() {
                    return;
                }
                let scroll_delta: f32 = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 40.0,
                    MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / self.scale_factor as f32,
                };
                self.smooth_scroll_by(-scroll_delta);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                // Orta-tık ile sekme kapatma
                if button == MouseButton::Middle && state == ElementState::Pressed {
                    let scale = self.scale_factor as f32;
                    let logical_width = self
                        .window
                        .as_ref()
                        .map(|w| w.inner_size().width)
                        .unwrap_or(1024) as f32
                        / scale;
                    let logical_mx = self.cursor_pos.x as f32 / scale;
                    let logical_my = self.cursor_pos.y as f32 / scale;
                    let target_id = {
                        let browser = self.lock_browser();
                        hit_test_tab(
                            logical_mx,
                            logical_my,
                            browser.tabs.len(),
                            browser.active_tab,
                            logical_width,
                        )
                        .and_then(|idx| browser.tabs.get(idx).map(|t| t.id))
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
                    let (tab_count, active_idx, bookmarks_bar_open, bookmarks) = {
                        let browser = self.lock_browser();
                        (
                            browser.tabs.len(),
                            browser.active_tab,
                            browser.profile.data.settings.show_bookmarks_bar,
                            if browser.profile.data.settings.show_bookmarks_bar {
                                browser
                                    .profile
                                    .data
                                    .bookmarks
                                    .iter()
                                    .filter(|b| chrome_menu::is_safe_bookmark_url(&b.url))
                                    .take(8)
                                    .cloned()
                                    .collect()
                            } else {
                                Vec::new()
                            },
                        )
                    };
                    let layout = ChromeLayerLayout::compute(
                        bookmarks_bar_open,
                        self.menu_open,
                        self.omnibox_suggestions.len(),
                        self.find_bar.open,
                        self.active_autofill_banner.is_some(),
                    );

                    // Omnibox suggestion click
                    if !self.omnibox_suggestions.is_empty() {
                        if let Some(row) = omnibox::hit_test(
                            logical_mx,
                            logical_my,
                            layout.omnibox_y,
                            logical_width,
                            self.omnibox_suggestions.len(),
                        ) {
                            if let Some(url) =
                                self.omnibox_suggestions.get(row).map(|s| s.url.clone())
                            {
                                self.focus_target = FocusTarget::WebPage;
                                self.url_input.anchor = None;
                                self.close_omnibox();
                                self.navigate_active(&url);
                                self.focus_active_webview();
                                return;
                            }
                        }
                    }

                    // Bookmarks Bar click
                    if bookmarks_bar_open {
                        if let Some(url) = chrome_menu::hit_test_bookmarks_bar(
                            logical_mx,
                            logical_my,
                            layout.bookmarks_bar_y,
                            logical_width,
                            &bookmarks,
                        ) {
                            self.close_omnibox();
                            self.navigate_active(&url);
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
                    let hit = banner_hit.or_else(|| {
                        hit_test_at(
                            logical_mx,
                            logical_my,
                            logical_width,
                            tab_count,
                            active_idx,
                            self.find_bar.open,
                            layout.find_bar_y,
                        )
                    });
                    log::debug!(
                        "MouseInput logical=({:.1},{:.1}) width={:.1} tabs={} active={} hit={:?}",
                        logical_mx,
                        logical_my,
                        logical_width,
                        tab_count,
                        active_idx,
                        hit
                    );

                    match hit {
                        Some(ChromeHit::Back) => {
                            self.go_back_active();
                        }
                        Some(ChromeHit::Forward) => {
                            self.go_forward_active();
                        }
                        Some(ChromeHit::Refresh) => {
                            self.reload_active();
                        }
                        Some(ChromeHit::Home) => {
                            let home = self.lock_browser().profile.data.settings.home_url.clone();
                            self.navigate_active(&home);
                        }
                        Some(ChromeHit::FindToggle) => {
                            self.toggle_find_bar();
                        }
                        Some(ChromeHit::SearchAction) => {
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
                        Some(ChromeHit::UrlBar) => {
                            self.focus_url_bar_and_select_all();
                        }
                        Some(ChromeHit::FindInput) => {
                            self.focus_target = FocusTarget::FindBar;
                            {
                                let mut b = self.lock_browser();
                                if b.url_bar_focused {
                                    b.blur_url_bar();
                                }
                            }
                            if let Some(w) = &self.window {
                                crate::win_focus::focus_parent_window(w);
                            }
                            self.request_redraw();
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
                        Some(ChromeHit::Bookmark) => {
                            {
                                let mut b = self.lock_browser();
                                b.toggle_bookmark_active();
                            }
                            self.request_redraw();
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
                        Some(ChromeHit::Vault) => {
                            self.navigate_active("about:vault");
                        }
                        Some(ChromeHit::Profile) => {
                            self.navigate_active("about:account");
                        }
                        Some(ChromeHit::Menu) => {
                            self.toggle_menu();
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
                            if let Ok(mut browser) = self.ui.lock() {
                                browser.persist_session();
                                if let Err(err) = browser.profile.flush() {
                        log::warn!("Çıkışta profil diske yazılamadı: {err}");
                    }
                            }
                            event_loop.exit();
                        }
                        Some(ChromeHit::AutofillApprove) => {
                            let active_info = self
                                .active_autofill_banner
                                .as_ref()
                                .and_then(|mode| match mode {
                                    crate::autofill_banner::AutofillBannerMode::PromptCredentials {
                                        tab_id,
                                        ..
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
                            self.last_banner_check_key = None;
                            self.update_webview_bounds();
                            self.apply_password_autofill();
                            self.request_redraw();
                        }
                        Some(ChromeHit::AutofillDeny) => {
                            let mode_opt = self.active_autofill_banner.clone();
                            match mode_opt {
                                Some(
                                    crate::autofill_banner::AutofillBannerMode::PromptCredentials {
                                        tab_id,
                                        ..
                                    },
                                ) => {
                                    let url_opt = {
                                        let browser = self.lock_browser();
                                        browser.tab(tab_id).map(|t| t.url.clone())
                                    };
                                    if let Some(url) = url_opt {
                                        let mut browser = self.lock_browser();
                                        browser.autofill.deny(tab_id, &url);
                                    }
                                }
                                Some(
                                    crate::autofill_banner::AutofillBannerMode::PromptUnlockVault {
                                        tab_id,
                                        origin,
                                    },
                                ) => {
                                    self.dismissed_unlock_banners.insert((tab_id, origin));
                                }
                                None => {}
                            }
                            self.active_autofill_banner = None;
                            self.hovered_autofill_btn = None;
                            self.last_banner_check_key = None;
                            self.update_webview_bounds();
                            self.request_redraw();
                        }
                        Some(ChromeHit::AutofillUnlockVault) => {
                            self.active_autofill_banner = None;
                            self.hovered_autofill_btn = None;
                            self.last_banner_check_key = None;
                            self.update_webview_bounds();
                            self.navigate_active("about:vault");
                        }
                        _ => {
                            // Check if clicking on a tab for switching
                            let clicked_tab = hit_test_tab(
                                logical_mx,
                                logical_my,
                                tab_count,
                                active_idx,
                                logical_width,
                            );
                            if let Some(tab_idx) = clicked_tab {
                                let tab_id = {
                                    let browser = self.lock_browser();
                                    browser.tabs.get(tab_idx).map(|t| t.id)
                                };
                                if let Some(id) = tab_id {
                                    self.switch_to_tab_by_id(id);
                                    self.tab_drag = Some(TabDragState::start(id, logical_mx));
                                }
                            } else if is_tab_strip_drag_zone(
                                logical_mx,
                                logical_my,
                                logical_width,
                                tab_count,
                                active_idx,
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
                    self.tab_drag = None;
                    self.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    let mods = ModifierFlags::from_winit(self.modifiers);
                    let primary = mods.is_shortcut_primary();
                    let is_alt = mods.alt;
                    let is_shift = mods.shift;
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
                                    self.request_redraw();
                                    return;
                                }
                                PhysicalKey::Code(KeyCode::ArrowUp) => {
                                    let len = self.omnibox_suggestions.len();
                                    self.omnibox_selected = Some(match self.omnibox_selected {
                                        Some(0) | None => len - 1,
                                        Some(idx) => idx - 1,
                                    });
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
                        PhysicalKey::Code(KeyCode::Tab) if primary && is_shift => {
                            self.switch_to_prev_tab();
                        }
                        PhysicalKey::Code(KeyCode::Tab) if primary => {
                            self.switch_to_next_tab();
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
                            self.navigate_active("about:history");
                        }
                        PhysicalKey::Code(KeyCode::KeyY) if primary => {
                            self.navigate_active("about:history");
                        }
                        PhysicalKey::Code(KeyCode::KeyJ) if primary => {
                            self.navigate_active("about:downloads");
                        }
                        PhysicalKey::Code(KeyCode::Comma) if primary => {
                            self.navigate_active("about:settings");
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
                        PhysicalKey::Code(KeyCode::KeyS) if primary && is_shift => {
                            self.navigate_active("about:sync");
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
                self.scale_factor = scale_factor;
                self.request_redraw();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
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
        self.drain_pending_new_tabs();
        self.drain_pending_internal_navs();
        self.drain_pending_https_upgrades();
        self.drain_pending_cookie_sweeps();
        self.drain_pending_shortcuts();
        self.drain_pending_html_fullscreen();
        self.drain_pending_vault_actions();
        self.drain_pending_copy_texts();
        self.poll_ubol_background_tasks();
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
        if self.last_sleep_sweep.elapsed() >= std::time::Duration::from_secs(30) {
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
        let browser_loading = self
            .ui
            .lock()
            .map(|browser| browser.loading)
            .unwrap_or(false);
        let close_hovered = self.hovered_toolbar_btn == Some(ChromeHit::WinClose);
        let close_hover_target = if close_hovered { 1.0 } else { 0.0 };
        let close_hover_animating = (self.close_hover_alpha - close_hover_target).abs() > 0.01;
        if self.needs_redraw || self.scroll_animating || browser_loading || close_hover_animating {
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        } else {
            self.anim_last_frame = None;
        }
    }
}

impl BrowserApp {
    fn lock_browser(&self) -> std::sync::MutexGuard<'_, Browser> {
        self.ui.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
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

    fn close_omnibox(&mut self) {
        let had = !self.omnibox_suggestions.is_empty()
            || self.omnibox_selected.is_some()
            || self.hovered_omnibox_row.is_some();
        self.omnibox_suggestions.clear();
        self.omnibox_selected = None;
        self.hovered_omnibox_row = None;
        if had {
            self.update_webview_bounds();
        }
    }

    fn update_omnibox_suggestions(&mut self) {
        let query = self.url_input.text.clone();
        let next = {
            let browser = self.lock_browser();
            omnibox::suggest(
                &query,
                &browser.profile.data.bookmarks,
                &browser.profile.data.history,
                omnibox::OMNIBOX_MAX_ITEMS,
            )
        };
        let height_changed =
            omnibox::omnibox_height(next.len()) != omnibox::omnibox_height(self.omnibox_suggestions.len());
        self.omnibox_suggestions = next;
        self.omnibox_selected = None;
        self.hovered_omnibox_row = None;
        if height_changed {
            self.update_webview_bounds();
        }
        self.request_redraw();
    }

    fn toggle_menu(&mut self) {
        if self.menu_open {
            self.close_menu_popup(true);
            return;
        }
        // Popup odaktan çıktığında ana penceredeki 3-nokta tıklaması aynı anda gelir; hemen tekrar açılmasını önle.
        if let Some(closed_at) = self.menu_closed_at {
            if closed_at.elapsed() < std::time::Duration::from_millis(220) {
                return;
            }
        }
        self.close_omnibox();
        self.menu_needs_open = true;
    }

    fn close_menu_popup(&mut self, record_timestamp: bool) {
        self.menu_needs_open = false;
        self.menu_needs_redraw = false;
        let was_open = self.menu_open || self.menu_window.is_some();
        self.menu_open = false;
        self.hovered_menu_action = None;
        self.menu_surface = None;
        self.menu_pixmap = None;
        self.menu_window = None;
        if was_open && record_timestamp {
            self.menu_closed_at = Some(Instant::now());
        }
        if was_open {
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

        let popup_w_px = (POPUP_MENU_WIDTH as f64 * scale).round() as i32;
        let popup_h_px = (POPUP_MENU_HEIGHT as f64 * scale).round() as i32;
        let mut x = main_pos.x + main_size.width as i32 - popup_w_px - (8.0 * scale).round() as i32;
        let mut y = main_pos.y + ((CHROME_HEIGHT - 2.0) as f64 * scale).round() as i32;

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
            .with_title("OxiBrowser Menü")
            .with_decorations(false)
            .with_resizable(false)
            .with_visible(true)
            .with_inner_size(LogicalSize::new(POPUP_MENU_WIDTH, POPUP_MENU_HEIGHT))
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
        crate::win_focus::apply_win11_frameless_style(&popup);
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
        self.hovered_menu_action = None;
        self.menu_cursor_pos = PhysicalPosition::new(-1.0, -1.0);
        crate::win_focus::focus_parent_window(&popup);
        popup.request_redraw();
        self.request_redraw();
    }

    fn handle_menu_window_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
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
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed
                    && event.physical_key == PhysicalKey::Code(KeyCode::Escape) =>
            {
                log::debug!("Menu popup closed via Escape");
                self.close_menu_popup(true);
                self.focus_active_webview();
            }
            WindowEvent::Focused(false) | WindowEvent::CloseRequested => {
                log::debug!("Menu popup closed via focus loss / close");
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

        let state = {
            let browser = self.lock_browser();
            let profile = browser.user_profile();
            let zoom_percent = browser
                .active_tab()
                .map(|t| t.zoom_percent)
                .unwrap_or(DEFAULT_ZOOM_PERCENT);
            MenuPopupState {
                user_display_name: profile.display_name.clone(),
                user_avatar_color: profile.avatar_color,
                user_signed_in: profile.signed_in,
                zoom_percent,
                bookmarks_bar_open: browser.profile.data.settings.show_bookmarks_bar,
                hovered: self.hovered_menu_action,
            }
        };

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

        chrome_menu::draw_popup_menu(pixmap, width, height, &state, scale);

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
    }

    fn toggle_bookmarks_bar(&mut self) {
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
            MenuAction::History => self.navigate_active("about:history"),
            MenuAction::Downloads => self.navigate_active("about:downloads"),
            MenuAction::Extensions => self.navigate_active("about:extensions"),
            MenuAction::ClearData => {
                self.lock_browser().clear_browsing_data();
                self.clear_webview_data();
            }
            MenuAction::Find => self.open_find_bar(),
            MenuAction::Fullscreen => self.toggle_fullscreen(),
            MenuAction::SnapLeft => self.snap_window(crate::win_focus::SnapSide::Left),
            MenuAction::SnapRight => self.snap_window(crate::win_focus::SnapSide::Right),
            MenuAction::Security => self.navigate_active("about:security"),
            MenuAction::Shield => self.navigate_active("about:shield"),
            MenuAction::Performance => self.navigate_active("about:performance"),
            MenuAction::Cookies => self.navigate_active("about:cookies"),
            MenuAction::Settings => self.navigate_active("about:settings"),
            MenuAction::About => self.navigate_active("about:version"),
            MenuAction::Exit => {
                if let Ok(mut browser) = self.ui.lock() {
                    browser.persist_session();
                    if let Err(err) = browser.profile.flush() {
                        log::warn!("Çıkışta profil diske yazılamadı: {err}");
                    }
                }
                event_loop.exit();
            }
            MenuAction::ZoomOut | MenuAction::ZoomReset | MenuAction::ZoomIn => {}
        }
        self.request_redraw();
    }

    fn webview_bounds_for_chrome_height(
        physical_width: u32,
        physical_height: u32,
        scale: f64,
        logical_chrome: f64,
    ) -> WryRect {
        WryRect {
            position: WryLogicalPosition::new(0.0, logical_chrome).into(),
            size: WryLogicalSize::new(
                (physical_width as f64 / scale).max(1.0),
                ((physical_height as f64 / scale) - logical_chrome).max(1.0),
            )
            .into(),
        }
    }

    fn webview_bounds_for(physical_width: u32, physical_height: u32, scale: f64) -> WryRect {
        Self::webview_bounds_for_chrome_height(
            physical_width,
            physical_height,
            scale,
            CHROME_HEIGHT as f64,
        )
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

    fn apply_fullscreen_window(&mut self, active: bool, restore_maximized: bool) {
        if active {
            self.close_menu_popup(false);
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
        self.update_webview_bounds();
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
        let (changed, now_active, restore_max) =
            self.fullscreen.set_html(tab_id, active, currently_max);
        if changed {
            self.apply_fullscreen_window(now_active, restore_max);
        }
    }

    fn current_webview_bounds(&self) -> WryRect {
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
        Self::webview_bounds_for_chrome_height(
            size.width,
            size.height,
            self.scale_factor,
            top_chrome,
        )
    }

    fn sync_webviews(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };

        let (tabs, active_id, url_bar_focused) = {
            let browser = self.lock_browser();
            (browser.tabs.clone(), browser.active_tab_id(), browser.url_bar_focused)
        };

        self.webviews
            .retain(|id, _| tabs.iter().any(|tab| tab.id == *id));
        self.tab_last_active
            .retain(|id, _| tabs.iter().any(|tab| tab.id == *id));

        let (exit_fs_window, stale_html_tab, restore_max) =
            self.fullscreen.clear_html_if_other_tab(active_id);
        if let Some(fs_tab) = stale_html_tab {
            self.exit_fullscreen_in_page(fs_tab);
        }
        if exit_fs_window {
            self.apply_fullscreen_window(false, restore_max);
        }

        if let Some(active_tab_id) = active_id {
            self.tab_last_active.insert(active_tab_id, Instant::now());
            if !self.webviews.contains_key(&active_tab_id) {
                match self.create_webview_for_tab(&window, active_tab_id) {
                    Ok(webview) => {
                        self.webviews.insert(active_tab_id, webview);
                    }
                    Err(err) => {
                        let mut browser = self.lock_browser();
                        browser.status_message = format!("WebView oluşturulamadı: {}", err);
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

        let bounds = self.current_webview_bounds();
        for tab in &tabs {
            if let Some(webview) = self.webviews.get(&tab.id) {
                let visible = active_id == Some(tab.id);
                let _ = webview.set_visible(visible);
                let _ = webview.set_bounds(bounds);
                let _ = webview.zoom(tab.zoom_percent as f64 / 100.0);
                if visible && !url_bar_focused {
                    let _ = webview.focus();
                }
            }
        }
    }

    fn sleep_tabs(&mut self, force_all_background: bool) -> usize {
        let now = Instant::now();
        let (active_id, memory_saver_enabled, threshold_secs, tab_meta, total_tabs) = {
            let browser = self.lock_browser();
            let meta: Vec<(u32, bool, bool, bool)> = browser
                .tabs
                .iter()
                .filter(|tab| self.webviews.contains_key(&tab.id))
                .map(|tab| (tab.id, tab.pinned, tab.loading, tab.incognito))
                .collect();
            (
                browser.active_tab_id(),
                browser.profile.data.settings.memory_saver_enabled,
                u64::from(browser.profile.data.settings.tab_sleep_minutes) * 60,
                meta,
                browser.tabs.len(),
            )
        };

        let to_sleep = if force_all_background {
            let candidates: Vec<(u32, bool, bool)> = tab_meta
                .iter()
                .map(|&(id, pinned, loading, _)| (id, pinned, loading))
                .collect();
            crate::hw_accel::select_all_sleepable_background_tabs(&candidates, active_id)
        } else {
            let candidates: Vec<(u32, bool, bool, u64)> = tab_meta
                .iter()
                .map(|&(id, pinned, loading, _)| {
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

        let mut slept = 0usize;
        for tab_id in to_sleep {
            let incognito = tab_meta
                .iter()
                .find(|&&(id, _, _, _)| id == tab_id)
                .map(|&(_, _, _, incog)| incog)
                .unwrap_or(false);
            if let Some(webview) = self.webviews.remove(&tab_id) {
                if incognito {
                    let _ = webview.clear_all_browsing_data();
                }
                drop(webview);
                slept += 1;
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

    fn create_webview_for_tab(&mut self, window: &Arc<Window>, tab_id: u32) -> Result<WebView, String> {
        let (target, incognito, adblock_enabled, cookie_policy) = {
            let mut browser = self.lock_browser();
            browser.startup_metrics.record_first_webview();
            let tab = browser.tab(tab_id);
            let incog = tab.map(|t| t.incognito).unwrap_or(false);
            let tgt = tab
                .map(|t| browser.navigation_target_for_url(&t.url))
                .unwrap_or_else(|| NavigationTarget::Url("https://example.com".to_string()));
            (
                tgt,
                incog,
                browser.profile.data.settings.adblock_ubol_enabled,
                browser.profile.data.settings.cookie_policy,
            )
        };

        let browser_for_nav = self.ui.clone();
        let upgrades_for_nav = self.pending_https_upgrades.clone();
        let browser_for_title = self.ui.clone();
        let browser_for_load = self.ui.clone();
        let cookie_sweeps_for_load = self.pending_cookie_sweeps.clone();
        let browser_for_new_window = self.ui.clone();
        let browser_for_download_started = self.ui.clone();
        let browser_for_download_finished = self.ui.clone();
        let browser_for_ipc = self.ui.clone();
        let shortcuts_for_ipc = self.pending_shortcuts.clone();
        let shortcut_limiter_for_ipc = self.shortcut_limiter.clone();
        let vault_actions_for_ipc = self.pending_vault_actions.clone();
        let copy_texts_for_ipc = self.pending_copy_texts.clone();
        let webview_focus_for_ipc = self.pending_webview_focus.clone();
        let find_results_for_ipc = self.pending_find_results.clone();
        let start_searches_for_ipc = self.pending_start_searches.clone();
        let pick_dl_for_ipc = self.pending_pick_download_dir.clone();
        let html_fullscreen_for_ipc = self.pending_html_fullscreen.clone();

        let init_script = build_tab_init_script(adblock_enabled, cookie_policy);

        let bounds = self.current_webview_bounds();
        let launch_args = self.launch_hw_args.clone();
        let active_ext_dir = if adblock_enabled {
            self.active_extensions_dir.clone()
        } else {
            None
        };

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
                            *flag = true;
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
                                        queue.push(clean);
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
                if let Ok(mut browser) = browser_for_nav.lock() {
                    match browser.shield.evaluate_navigation(tab_id, &url) {
                        NavigationDecision::Block { reason, host } => {
                            browser.status_message = format!("OxiShield: {reason} ({host})");
                            return false;
                        }
                        NavigationDecision::UpgradeHttps(https_url) => {
                            browser.status_message =
                                format!("OxiShield: HTTPS yükseltildi ({https_url})");
                            browser.mark_tab_loading(tab_id, &https_url);
                            if let Ok(mut queue) = upgrades_for_nav.lock() {
                                queue.push((tab_id, https_url));
                            }
                            return false;
                        }
                        NavigationDecision::Allow => {
                            browser.mark_tab_loading(tab_id, &url);
                        }
                    }
                }
                true
            })
            .with_document_title_changed_handler(move |title| {
                if let Ok(mut browser) = browser_for_title.lock() {
                    browser.update_tab_title(tab_id, &title);
                }
            })
            .with_on_page_load_handler(move |event, url| {
                if url == "about:blank" || url.starts_with("data:") {
                    return;
                }
                let is_http = url.starts_with("http://") || url.starts_with("https://");
                if let Ok(mut browser) = browser_for_load.lock() {
                    match event {
                        PageLoadEvent::Started => browser.mark_tab_loading(tab_id, &url),
                        PageLoadEvent::Finished => {
                            browser.startup_metrics.record_first_page_ready();
                            browser.finish_tab_load(tab_id, &url);
                        }
                    }
                }
                if matches!(event, PageLoadEvent::Finished) && is_http {
                    if let Ok(mut queue) = cookie_sweeps_for_load.lock() {
                        queue.push((tab_id, url));
                    }
                }
            })
            .with_new_window_req_handler(move |url, _features| {
                if let Ok(mut browser) = browser_for_new_window.lock() {
                    browser.queue_new_tab(url);
                }
                NewWindowResponse::Deny
            })
            .with_download_started_handler(move |url, path| {
                let downloads_dir = browser_for_download_started
                    .lock()
                    .map(|b| b.effective_download_dir())
                    .unwrap_or_else(|_| {
                        dirs::download_dir()
                            .or_else(dirs::home_dir)
                            .unwrap_or_else(|| PathBuf::from("."))
                    });
                let target = download_target_for_url(&url, path, &downloads_dir);
                *path = target.clone();
                if let Ok(mut browser) = browser_for_download_started.lock() {
                    browser.record_download_started(url, target);
                }
                true
            })
            .with_download_completed_handler(move |url, path, success| {
                if let Ok(mut browser) = browser_for_download_finished.lock() {
                    browser.record_download_finished(url, path, success);
                }
            });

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
            if let Some(ext_dir) = active_ext_dir {
                builder = builder.with_extensions_path(ext_dir);
            }
        }

        builder
            .build_as_child(window.as_ref())
            .map_err(|err| err.to_string())
    }

    fn update_webview_bounds(&mut self) {
        let bounds = self.current_webview_bounds();
        for webview in self.webviews.values() {
            let _ = webview.set_bounds(bounds);
        }
    }

    fn navigate_active(&mut self, input: &str) {
        self.close_omnibox();
        let mut maybe_cookies = None;
        let mut wv_purged = 0usize;
        let normalized_preview = input.trim();
        if normalized_preview == "about:purge-tracker-cookies" {
            let active_id = self.lock_browser().active_tab_id();
            if let Some(tab_id) = active_id {
                wv_purged = self.sweep_webview_tracker_cookies(tab_id, None, true);
            }
        } else if matches!(
            normalized_preview,
            "about:cookies"
                | "about:clear-cookies"
                | "about:account"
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
                if normalized_preview == "about:clear-cookies" {
                    let _ = wv.clear_all_browsing_data();
                } else if !is_incognito {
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
        let (tab_id, target) = {
            let mut browser = self.lock_browser();
            if let Some(cookies) = maybe_cookies {
                browser.sync_cookies_from_webview(cookies);
            }
            let target = browser.plan_navigation(input);
            if normalized_preview == "about:purge-tracker-cookies" && wv_purged > 0 {
                browser.status_message = format!("{wv_purged} izleyici çerez otomatik temizlendi.");
            }
            (browser.active_tab_id(), target)
        };

        self.sync_webviews();
        if let Some(tab_id) = tab_id {
            if let Some(webview) = self.webviews.get(&tab_id) {
                let is_html = matches!(target, NavigationTarget::Html { .. });
                apply_navigation_target(webview, target);
                if !is_html {
                    let _ = webview.focus();
                }
            }
        }
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    fn navigate_tab(&mut self, tab_id: u32, input: &str) {
        let is_active = self.lock_browser().active_tab_id() == Some(tab_id);
        if is_active {
            self.navigate_active(input);
            return;
        }
        let target = {
            let mut browser = self.lock_browser();
            let prev_active = browser.active_tab_id();
            browser.switch_to_tab_id(tab_id);
            let target = browser.plan_navigation(input);
            if let Some(prev) = prev_active {
                browser.switch_to_tab_id(prev);
            }
            target
        };
        if let Some(webview) = self.webviews.get(&tab_id) {
            apply_navigation_target(webview, target);
        }
        self.request_redraw();
    }

    fn create_tab(&mut self, url: &str) {
        {
            let mut browser = self.lock_browser();
            browser.open_new_tab(Some(url));
            browser.persist_session();
        }
        self.sync_webviews();
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    fn create_incognito_tab(&mut self) {
        {
            let mut browser = self.lock_browser();
            browser.new_incognito_tab("about:welcome");
            browser.persist_session();
        }
        self.sync_webviews();
        self.refresh_autofill_banner_force();
        self.request_redraw();
    }

    fn close_tab(&mut self, tab_id: u32) {
        let (closed, was_incognito) = {
            let mut browser = self.lock_browser();
            let incog = browser
                .tab(tab_id)
                .map(|t| t.incognito)
                .unwrap_or(false);
            let did_close = browser.close_tab_by_id(tab_id);
            if did_close {
                browser.autofill.clear_tab(tab_id);
            }
            (did_close, incog)
        };
        if !closed {
            self.request_redraw();
            return;
        }
        if let Some(webview) = self.webviews.remove(&tab_id) {
            if was_incognito {
                let _ = webview.clear_all_browsing_data();
            }
        }
        self.sync_webviews();
        self.dismissed_unlock_banners.retain(|(id, _)| *id != tab_id);
        self.last_banner_check_key = None;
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
            self.refresh_autofill_banner_force();
            self.request_redraw();
        }
    }

    fn switch_to_tab_index(&mut self, idx: usize) {
        let switched = {
            let mut browser = self.lock_browser();
            browser.switch_to_tab_index(idx)
        };
        if switched {
            self.sync_webviews();
            self.refresh_autofill_banner_force();
            self.request_redraw();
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
        let prev = {
            let mut browser = self.lock_browser();
            browser.switch_to_prev_tab()
        };
        if prev.is_some() {
            self.sync_webviews();
            self.refresh_autofill_banner_force();
            self.request_redraw();
        }
    }

    fn switch_to_next_tab(&mut self) {
        let next_id = {
            let browser = self.lock_browser();
            if browser.tabs.is_empty() {
                None
            } else {
                let next = (browser.active_tab + 1) % browser.tabs.len();
                browser.tabs.get(next).map(|tab| tab.id)
            }
        };
        if let Some(id) = next_id {
            let mut browser = self.lock_browser();
            browser.switch_to_tab_id(id);
            drop(browser);
            self.sync_webviews();
            self.request_redraw();
        }
    }

    fn switch_to_tab_by_id(&mut self, tab_id: u32) {
        let mut browser = self.lock_browser();
        if browser.switch_to_tab_id(tab_id) {
            drop(browser);
            self.sync_webviews();
            self.refresh_autofill_banner_force();
            self.request_redraw();
        }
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
            if let Some(webview) = self.webviews.get(&tab_id) {
                apply_navigation_target(webview, target);
            }
        } else if let Some(webview) = self.active_webview() {
            let _ = webview.evaluate_script("history.forward()");
        }
        self.request_redraw();
    }

    fn reload_active(&mut self) {
        if let Some(webview) = self.active_webview() {
            let _ = webview.reload();
        }
        self.request_redraw();
    }

    fn zoom_active(&mut self, change: ZoomChange) {
        let zoom = {
            let mut browser = self.lock_browser();
            match change {
                ZoomChange::In => browser.zoom_in(),
                ZoomChange::Out => browser.zoom_out(),
                ZoomChange::Reset => browser.reset_zoom(),
            }
        };
        if let Some(webview) = self.active_webview() {
            if webview.zoom(zoom as f64 / 100.0).is_err() {
                let _ = webview.evaluate_script(&format!(
                    "document.documentElement.style.zoom = '{}%'",
                    zoom
                ));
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
        for webview in self.webviews.values() {
            let _ = webview.clear_all_browsing_data();
        }
        self.last_autofill_keys.clear();
        self.request_redraw();
    }

    fn focus_url_bar_and_select_all(&mut self) {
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
        let previous = {
            let mut b = self.lock_browser();
            let prev = b.last_find_query.clone();
            b.url_bar_focused = false;
            b.url_bar_select_all = false;
            b.find_bar_active = true;
            prev
        };
        self.find_bar.open_with_last(&previous);
        self.focus_target = FocusTarget::FindBar;
        self.update_webview_bounds();
        if let Some(w) = &self.window {
            crate::win_focus::focus_parent_window(w);
        }
        self.request_redraw();
    }

    fn close_find_bar(&mut self) {
        self.find_bar.close();
        {
            let mut b = self.lock_browser();
            b.find_bar_active = false;
        }
        if self.focus_target == FocusTarget::FindBar {
            self.focus_target = FocusTarget::WebPage;
        }
        self.update_webview_bounds();
        self.focus_active_webview();
        self.request_redraw();
    }

    fn toggle_find_bar(&mut self) {
        if self.find_bar.open {
            self.close_find_bar();
        } else {
            self.open_find_bar();
        }
    }

    fn drain_pending_webview_focus(&mut self) {
        let focused = match self.pending_webview_focus.lock() {
            Ok(mut flag) => {
                let prev = *flag;
                *flag = false;
                prev
            }
            Err(_) => false,
        };
        if focused {
            let changed = self.focus_target != FocusTarget::WebPage
                || self.lock_browser().url_bar_focused;
            if changed {
                self.focus_target = FocusTarget::WebPage;
                self.url_input.anchor = None;
                self.lock_browser().blur_url_bar();
                self.request_redraw();
            }
        }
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

        let Some(wv) = self.webviews.get(&tab_id) else {
            return 0;
        };
        // Browser kilidi tutulmadan WebView2 çerez yöneticisi sorgulanır (deadlock önleme).
        let Ok(raw_cookies) = wv.cookies() else {
            return 0;
        };

        let (surviving, purged, failed) = apply_cookie_sweep(
            raw_cookies,
            site_host.as_deref(),
            policy,
            &allowlist,
            |c| (c.name().to_string(), c.domain().unwrap_or("").to_string(), c.path().unwrap_or("/").to_string()),
            |c| wv.delete_cookie(c).map_err(|e| e.to_string()),
        );
        if failed > 0 {
            log::warn!("{} izleyici çerezi silinemedi (sayaç artırılmadı)", failed);
        }

        let mut browser = self.lock_browser();
        let is_incognito = browser.tab(tab_id).map(|t| t.incognito).unwrap_or(false);
        if !is_incognito {
            browser.sync_cookies_from_webview(surviving);
        }
        if purged > 0 {
            browser.record_tracker_cookies_purged(purged);
        }
        purged
    }

    fn drain_pending_cookie_sweeps(&mut self) {
        let sweeps: Vec<(u32, String)> = match self.pending_cookie_sweeps.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => return,
        };
        let mut swept_tabs = HashSet::new();
        for (tab_id, _url) in sweeps {
            if swept_tabs.insert(tab_id) {
                // `wry::WebView::cookies()` profildeki tüm alan adlarının çerezlerini döndürdüğü
                // için burada `None` geçilir; böylece diğer açık sekmelerin işlevsel çerezleri korunur.
                let _ = self.sweep_webview_tracker_cookies(tab_id, None, false);
            }
        }

        let pending_force = {
            let mut browser = self.lock_browser();
            let flag = browser.pending_cookie_purge;
            browser.pending_cookie_purge = false;
            flag
        };
        if pending_force {
            let mut live_ids: Vec<u32> = self.webviews.keys().copied().collect();
            live_ids.sort_unstable();
            let mut total_purged = 0usize;
            for tab_id in live_ids {
                total_purged += self.sweep_webview_tracker_cookies(tab_id, None, true);
            }
            let refresh_target = {
                let browser = self.lock_browser();
                browser.active_tab().and_then(|tab| {
                    if matches!(tab.url.as_str(), "about:cookies" | "about:settings") {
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
                self.request_redraw();
            }
        }
    }

    fn drain_pending_start_searches(&mut self) {
        let queries: Vec<String> = match self.pending_start_searches.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => return,
        };
        for query in queries {
            self.navigate_active(&query);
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
                "next-tab" => self.switch_to_next_tab(),
                "prev-tab" => self.switch_to_prev_tab(),
                "reopen-tab" => self.reopen_last_closed_tab(),
                "toggle-bookmarks-bar" => self.toggle_bookmarks_bar(),
                "history" => self.navigate_active("about:history"),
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
                "exit-fullscreen" => {
                    self.exit_fullscreen();
                }
                "move-tab-left" => {
                    if self.lock_browser().move_active_tab_by(-1) {
                        self.request_redraw();
                    }
                }
                "move-tab-right" => {
                    if self.lock_browser().move_active_tab_by(1) {
                        self.request_redraw();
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
        let pending = {
            let mut browser = self.lock_browser();
            browser.take_pending_new_tabs()
        };
        for url in pending {
            self.create_tab(&url);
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
            let _ = std::thread::Builder::new()
                .name("oxibrowser-ubol-setup".to_string())
                .spawn(move || {
                    let res = crate::adblock::install_or_update_ubol(&profile_dir);
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(res);
                    }
                });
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
                        Some(crate::adblock::sync_active_extensions_dir(
                            &profile_dir,
                            enabled,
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
            }
            if let Some((Some(tab_id), target)) = refresh_target {
                if let Some(wv) = self.webviews.get(&tab_id) {
                    apply_navigation_target(wv, target);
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
            window.request_redraw();
        }
    }

    fn sync_scroll_target_to_browser(&mut self) {
        let offset = {
            let mut browser = self.lock_browser();
            browser.clamp_scroll_offset();
            browser.scroll_offset
        };
        self.scroll_target = offset;
        self.scroll_animating = false;
        self.last_scroll_frame = None;
        self.request_redraw();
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

    fn render(&mut self) {
        let (width, height) = match &self.pixmap {
            Some(p) => (p.width(), p.height()),
            None => return,
        };

        // Browser'dan render et (tek lock; HiDPI ölçekli)
        let scale = self.scale_factor as f32;
        let layout = self.layer_layout();
        let top_chrome = layout.top_chrome_height;
        let (page_pixmap, chrome, scroll_offset, max_scroll, page_background) = {
            let ui = self.ui.clone();
            let mut browser = ui.lock().unwrap_or_else(|p| p.into_inner());
            let chrome_px = (top_chrome * scale).round() as u32;
            let page_height = height.saturating_sub(chrome_px).max(1);
            if browser.layout_result.is_some() {
                browser.relayout(width as f32, page_height as f32);
            } else {
                browser.viewport_height = page_height as f32;
            }
            self.advance_scroll_animation(&mut browser);
            let mut chrome = ChromeSnapshot::from_browser(&browser);
            chrome.is_maximized = self.is_maximized;
            if chrome.url_bar_focused {
                chrome.url_bar_text = self.url_input.text.clone();
                chrome.url_selection = self.url_input.selection_range();
                chrome.url_cursor_char = self.url_input.cursor;
            }
            let scroll_offset = browser.scroll_offset;
            let max_scroll = browser.max_scroll_offset();
            let page_background = browser.canvas_background_color();

            let page_pixmap = if let Some(layout_root) = &browser.layout_result {
                let mut commands = Vec::new();
                crate::render::build_display_list(layout_root, &mut commands);
                let render_height = (page_height as f32 + max_scroll).ceil() as u32;
                Some(crate::render::render_to_pixmap_with_background(
                    &commands,
                    width,
                    render_height.max(1),
                    page_background,
                ))
            } else {
                None
            };

            (
                page_pixmap,
                chrome,
                scroll_offset,
                max_scroll,
                page_background,
            )
        };

        let has_active_webview = self.active_webview().is_some();
        let active_tab_id = self.lock_browser().active_tab_id();
        let has_page_pixmap = page_pixmap.is_some();
        let chrome_px = (top_chrome * scale).ceil() as usize;

        let Some(pixmap) = &mut self.pixmap else {
            return;
        };

        let logical_width = width as f32 / scale;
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
        let now = Instant::now();
        let dt = self
            .anim_last_frame
            .map(|last| now.duration_since(last).as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .clamp(0.001, 0.050);
        self.anim_last_frame = Some(now);

        if chrome.loading {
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
            (Some((drag_id, off)), Some(aid)) if drag_id == aid => off.clamp(-120.0, 120.0),
            _ => 0.0,
        };

        if !self.fullscreen.is_active() {
            draw_chrome_shell(
                pixmap,
                width,
                &chrome,
                self.hovered_tab_index,
                self.hovered_close_tab,
                self.hovered_new_tab,
                self.hovered_toolbar_btn,
                &self.hovered_link_url,
                self.loading_phase,
                self.close_hover_alpha,
                active_drag_offset,
                scale,
                logical_width,
            );
        }
        if chrome.bookmarks_bar_open {
            chrome_menu::draw_bookmarks_bar(
                pixmap,
                width,
                layout.bookmarks_bar_y,
                &chrome.bookmarks,
                self.hovered_bookmark_url.as_deref(),
                scale,
                logical_width,
            );
        }
        if !self.omnibox_suggestions.is_empty() {
            omnibox::draw_omnibox(
                pixmap,
                width,
                layout.omnibox_y,
                &self.omnibox_suggestions,
                self.omnibox_selected,
                self.hovered_omnibox_row,
                scale,
                logical_width,
            );
        }
        if self.find_bar.open {
            let hovered_find = match self.hovered_toolbar_btn {
                Some(ChromeHit::FindInput) => Some(FindBarHit::Input),
                Some(ChromeHit::FindPrev) => Some(FindBarHit::Prev),
                Some(ChromeHit::FindNext) => Some(FindBarHit::Next),
                Some(ChromeHit::FindClose) => Some(FindBarHit::Close),
                _ => None,
            };
            find_bar::draw_find_bar(
                pixmap,
                width,
                layout.find_bar_y,
                &self.find_bar,
                self.focus_target == FocusTarget::FindBar,
                hovered_find,
                scale,
                logical_width,
            );
        }
        if let Some(ref banner_mode) = self.active_autofill_banner {
            crate::autofill_banner::draw_autofill_banner(
                pixmap,
                width,
                layout.banner_y,
                banner_mode,
                self.hovered_autofill_btn,
                scale,
                logical_width,
            );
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

        // softbuffer: draw to screen
        if let Some(ref mut surface) = self.surface {
            if let Ok(mut buffer) = surface.buffer_mut() {
                let buf_w = buffer.width().get() as usize;
                let buf_h = buffer.height().get() as usize;
                let max_rows = buf_h.min(height as usize);
                let rows_to_blit = if self.fullscreen.is_active() && has_active_webview {
                    0
                } else if has_active_webview && !has_page_pixmap {
                    max_rows.min(chrome_px)
                } else {
                    max_rows
                };
                blit_pixmap_rows_to_xrgb(pixmap, &mut buffer, buf_w, rows_to_blit);
                let _ = buffer.present();
            }
        }
        self.needs_redraw = false;
    }
}

impl ChromeSnapshot {
    fn from_browser(browser: &Browser) -> Self {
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
            .map(|tab| TabInfo {
                title: if tab.title.trim().is_empty() {
                    "Yeni Sekme".to_string()
                } else {
                    tab.title.clone()
                },
                loading: tab.loading,
                incognito: tab.incognito,
                pinned: tab.pinned,
            })
            .collect();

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
            status: browser.status_message.clone(),
            can_back,
            can_forward,
            loading: browser.loading,
            tab_count: browser.tabs.len().max(1),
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
            bookmarks: if browser.profile.data.settings.show_bookmarks_bar {
                browser
                    .profile
                    .data
                    .bookmarks
                    .iter()
                    .filter(|b| chrome_menu::is_safe_bookmark_url(&b.url))
                    .take(8)
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            },
            is_maximized: false,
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

/// Yalnızca hâlihazırda bir `about:` iç sayfasında bulunan sekmenin `with_navigation_handler`
/// üzerinden başka bir `about:` rotasına geçmesine izin verir; harici web sayfalarının
/// durum değiştiren iç rotaları (`about:clear-*`, `about:delete-*`, `about:account-*`, vb.)
/// tetiklemesini engeller.
pub fn allow_internal_navigation(tab_url: Option<&str>, target: &str) -> bool {
    let target = target.trim();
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
        "exit-fullscreen" => Some("exit-fullscreen"),
        "move-tab-left" => Some("move-tab-left"),
        "move-tab-right" => Some("move-tab-right"),
        _ => None,
    }
}

pub fn apply_cookie_sweep<T, M, D>(
    raw_cookies: Vec<T>,
    site_host: Option<&str>,
    policy: crate::cookies::CookiePolicyMode,
    allowlist: &[String],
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
        let keep = if crate::cookies::should_purge_cookie(
            &name,
            &domain,
            site_host,
            policy,
            allowlist,
        ) {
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

pub fn build_tab_init_script(
    adblock_enabled: bool,
    cookie_policy: crate::cookies::CookiePolicyMode,
) -> String {
    let mut parts: Vec<String> = vec![
        password_capture_script().to_string(),
        shortcut_forwarder_script().to_string(),
    ];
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
    } else if (primary && !e.shiftKey && !e.altKey && k === 'l') {
      action = 'focus-url';
    } else if (primary && !e.shiftKey && !e.altKey && k === 't') {
      action = 'new-tab';
    } else if (primary && !e.shiftKey && !e.altKey && k === 'w') {
      action = 'close-tab';
    } else if (primary && !e.shiftKey && !e.altKey && k === 'd') {
      action = 'bookmark';
    } else if (primary && !e.shiftKey && !e.altKey && k === 'h') {
      action = 'history';
    } else if (e.key === 'F11') {
      action = 'fullscreen';
    } else if (e.key === 'Escape' && !e.ctrlKey && !e.altKey && !e.metaKey) {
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
    } else if (primary && e.shiftKey && k === 'tab') {
      action = 'prev-tab';
    } else if (primary && k === 'tab') {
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

fn draw_chrome_shell(
    pixmap: &mut Pixmap,
    width: u32,
    chrome: &ChromeSnapshot,
    hovered_tab_index: Option<usize>,
    hovered_close_tab: Option<usize>,
    hovered_new_tab: bool,
    hovered_toolbar_btn: Option<ChromeHit>,
    hovered_link_url: &Option<String>,
    loading_phase: f32,
    close_hover_alpha: f32,
    active_drag_offset: f32,
    scale: f32,
    logical_width: f32,
) {
    let width = width as f32;
    draw_tab_strip(
        pixmap,
        width,
        chrome,
        hovered_tab_index,
        hovered_close_tab,
        hovered_new_tab,
        hovered_toolbar_btn,
        close_hover_alpha,
        active_drag_offset,
        scale,
        logical_width,
    );
    draw_toolbar(pixmap, width, chrome, hovered_toolbar_btn, scale, logical_width);
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        (CHROME_HEIGHT - 1.0) * scale,
        width,
        1.0 * scale,
        Color::new(225, 227, 232, 255),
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
                Color::new(26, 115, 232, 255),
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
                Color::new(95, 99, 104, 255),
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
    hovered_tab_index: Option<usize>,
    hovered_close_tab: Option<usize>,
    hovered_new_tab: bool,
    hovered_toolbar_btn: Option<ChromeHit>,
    close_hover_alpha: f32,
    active_drag_offset: f32,
    scale: f32,
    logical_width: f32,
) {
    let strip_bg = Color::new(223, 227, 235, 255); // #dfe3eb Windows 11 Chrome Refresh
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        0.0,
        width,
        TAB_STRIP_HEIGHT * scale,
        strip_bg,
    );

    let tab_count = chrome.tabs.len();
    let (slots, plus_logical_x) =
        tab_drag::compute_tab_slots(tab_count, logical_width, CAPTION_AREA_WIDTH + 44.0);

    for slot in &slots {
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
                    Color::new(241, 246, 255, 255)
                } else {
                    Color::new(255, 255, 255, 255)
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
                    Color::new(26, 115, 232, 255),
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
                Color::new(209, 214, 224, 255), // #d1d6e0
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
                    Color::new(188, 194, 204, 255), // #bcc2cc
                );
            }
        }

        // Tab favicon
        let favicon_color = if tab_info.incognito {
            Color::new(95, 99, 104, 255)
        } else if tab_info.loading {
            Color::new(26, 115, 232, 255)
        } else if tab_info.pinned {
            Color::new(0, 150, 136, 255)
        } else {
            Color::new(66, 133, 244, 255)
        };
        fill_rounded_rect(
            pixmap,
            current_x + 10.0 * scale,
            tab_y + 10.0 * scale,
            14.0 * scale,
            14.0 * scale,
            7.0 * scale,
            favicon_color,
        );
        if tab_info.loading {
            fill_rounded_rect(
                pixmap,
                current_x + 14.0 * scale,
                tab_y + 14.0 * scale,
                6.0 * scale,
                6.0 * scale,
                3.0 * scale,
                Color::new(255, 255, 255, 255),
            );
        }

        // Tab title
        let title_max_w = (tab_w - 52.0 * scale).max(0.0);
        let tab_title = fit_text_exact(&tab_info.title, 12.0, title_max_w / scale);
        let title_color = if is_active {
            Color::new(31, 31, 31, 255)
        } else {
            Color::new(71, 75, 82, 255)
        };
        crate::render::draw_ui_text(
            pixmap,
            &tab_title,
            current_x + 28.0 * scale,
            tab_y + 10.0 * scale,
            title_max_w,
            12.0 * scale,
            title_color,
            TextAlign::Left,
        );

        // Close tab button (live hover feedback)
        let close_x = (slot.close_x + draw_x_off) * scale;
        let close_y = slot.close_y * scale;
        let is_close_hovered = hovered_close_tab == Some(idx);
        if is_close_hovered {
            fill_rounded_rect(
                pixmap,
                close_x,
                close_y,
                16.0 * scale,
                16.0 * scale,
                8.0 * scale,
                Color::new(212, 216, 222, 255),
            );
        }
        icons::draw_icon(
            pixmap,
            "close",
            close_x + 2.0 * scale,
            close_y + 2.0 * scale,
            12.0 * scale,
            if is_close_hovered {
                Color::new(31, 31, 31, 255)
            } else {
                Color::new(95, 99, 104, 255)
            },
        );
    }

    // New tab button (+)
    let plus_x = plus_logical_x * scale;
    let plus_y = 8.0 * scale;
    let plus_bg = if hovered_new_tab {
        Color::new(207, 212, 221, 255)
    } else {
        strip_bg
    };
    if hovered_new_tab {
        fill_rounded_rect(pixmap, plus_x, plus_y, 26.0 * scale, 26.0 * scale, 13.0 * scale, plus_bg);
    }
    icons::draw_icon(
        pixmap,
        "plus",
        plus_x + 6.0 * scale,
        plus_y + 6.0 * scale,
        14.0 * scale,
        Color::new(45, 48, 53, 255),
    );

    // Incognito indicator
    if chrome.incognito {
        icons::draw_icon(
            pixmap,
            "incognito",
            width - (CAPTION_AREA_WIDTH + 26.0) * scale,
            11.0 * scale,
            18.0 * scale,
            Color::new(95, 99, 104, 255),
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
            Color::new(207, 212, 221, 255), // #cfd4dd
        );
    }
    icons::draw_icon(
        pixmap,
        "win_minimize",
        cap_start_x + icon_x_off,
        icon_y,
        icon_sz,
        Color::new(31, 31, 31, 255),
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
            Color::new(207, 212, 221, 255), // #cfd4dd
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
        Color::new(31, 31, 31, 255),
    );

    // Close (smooth lerped #c42b1c hover fill)
    let close_btn_x = max_btn_x + btn_w;
    if close_hover_alpha > 0.005 {
        let close_bg = Color::new(
            lerp_u8(223, 196, close_hover_alpha),
            lerp_u8(227, 43, close_hover_alpha),
            lerp_u8(235, 28, close_hover_alpha),
            255,
        );
        crate::render::fill_solid_rect(pixmap, close_btn_x, 0.0, btn_w, btn_h, close_bg);
    }
    let close_fg = Color::new(
        lerp_u8(31, 255, close_hover_alpha),
        lerp_u8(31, 255, close_hover_alpha),
        lerp_u8(31, 255, close_hover_alpha),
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

fn draw_toolbar(
    pixmap: &mut Pixmap,
    width: f32,
    chrome: &ChromeSnapshot,
    hovered_toolbar_btn: Option<ChromeHit>,
    scale: f32,
    logical_width: f32,
) {
    let y = TAB_STRIP_HEIGHT * scale;
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        y,
        width,
        TOOLBAR_HEIGHT * scale,
        Color::new(255, 255, 255, 255),
    );

    let btn_y = y + 8.0 * scale;

    // Back button
    let back_hover = hovered_toolbar_btn == Some(ChromeHit::Back);
    draw_nav_button(pixmap, 12.0 * scale, btn_y, "back", chrome.can_back, back_hover, scale);
    // Forward button
    let fwd_hover = hovered_toolbar_btn == Some(ChromeHit::Forward);
    draw_nav_button(pixmap, 48.0 * scale, btn_y, "forward", chrome.can_forward, fwd_hover, scale);
    // Refresh button
    let refresh_hover = hovered_toolbar_btn == Some(ChromeHit::Refresh);
    draw_nav_button(
        pixmap,
        84.0 * scale,
        btn_y,
        if chrome.loading { "close" } else { "refresh" },
        true,
        refresh_hover,
        scale,
    );
    // Home button
    let home_hover = hovered_toolbar_btn == Some(ChromeHit::Home);
    draw_nav_button(pixmap, 120.0 * scale, btn_y, "home", true, home_hover, scale);
    // Find toggle button (Ctrl+F)
    let find_hover = hovered_toolbar_btn == Some(ChromeHit::FindToggle);
    draw_nav_button(
        pixmap,
        156.0 * scale,
        btn_y,
        "search",
        true,
        find_hover,
        scale,
    );

    // URL bar (Chrome Refresh pill)
    let address_x = 194.0 * scale;
    let address_w = (logical_width - 194.0 - 126.0).max(140.0) * scale;
    let url_y = y + 7.0 * scale;
    let url_h = 32.0 * scale;
    let url_r = 16.0 * scale;

    // URL bar background
    let url_bg = if chrome.url_bar_focused {
        Color::new(255, 255, 255, 255)
    } else {
        Color::new(237, 242, 250, 255) // #edf2fa
    };
    fill_rounded_rect(pixmap, address_x, url_y, address_w, url_h, url_r, url_bg);

    // Focus border
    if chrome.url_bar_focused {
        draw_rounded_rect_border(
            pixmap,
            address_x,
            url_y,
            address_w,
            url_h,
            url_r,
            Color::new(26, 115, 232, 255), // #1a73e8
            1.5 * scale,
        );
    }

    // Lock/security icon
    let is_https = chrome.url.starts_with("https://");
    let lock_color = if is_https {
        Color::new(52, 168, 83, 255)
    } else {
        Color::new(95, 99, 104, 255)
    };
    let lock_icon_name = if is_https { "lock" } else { "search" };
    icons::draw_icon(
        pixmap,
        lock_icon_name,
        address_x + 11.0 * scale,
        y + 15.0 * scale,
        15.0 * scale,
        lock_color,
    );

    // URL text - show typed text when focused, hide raw about:welcome / about:blank as placeholder
    let is_start_placeholder = !chrome.url_bar_focused
        && (chrome.url.is_empty()
            || chrome.url == "about:welcome"
            || chrome.url == "about:blank");
    let url_display = if chrome.url_bar_focused {
        chrome.url_bar_text.as_str()
    } else if is_start_placeholder {
        "Arama yapın veya URL girin"
    } else {
        chrome.url.as_str()
    };
    let url_color = if chrome.url_bar_focused {
        Color::new(31, 31, 31, 255)
    } else if is_start_placeholder {
        Color::new(115, 118, 125, 255)
    } else {
        Color::new(60, 64, 67, 255)
    };
    let text_x = address_x + 32.0 * scale;
    let text_y = y + 16.0 * scale;
    let max_text_w = (address_w - 110.0 * scale).max(0.0);
    let font_px = 13.0 * scale;
    let url_text = fit_text_exact(url_display, 13.0, max_text_w / scale);

    // Selection highlight behind text when focused
    if chrome.url_bar_focused {
        if let Some((sel_start, sel_end)) = chrome.url_selection {
            let before_sel: String = url_display.chars().take(sel_start).collect();
            let selected_str: String = url_display
                .chars()
                .skip(sel_start)
                .take(sel_end.saturating_sub(sel_start))
                .collect();
            let sx = crate::render::measure_ui_text_width(&before_sel, font_px).min(max_text_w);
            let sw = crate::render::measure_ui_text_width(&selected_str, font_px)
                .min((max_text_w - sx).max(0.0));
            if sw > 0.0 {
                crate::render::fill_solid_rect(
                    pixmap,
                    text_x + sx,
                    text_y - 1.0 * scale,
                    sw,
                    16.0 * scale,
                    Color::new(174, 203, 250, 180),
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

    // Cursor indicator when focused (accurate ab_glyph width)
    if chrome.url_bar_focused {
        let before_cursor: String = url_display.chars().take(chrome.url_cursor_char).collect();
        let caret_offset =
            crate::render::measure_ui_text_width(&before_cursor, font_px).min(max_text_w);
        crate::render::fill_solid_rect(
            pixmap,
            text_x + caret_offset,
            text_y,
            1.5 * scale,
            14.0 * scale,
            Color::new(31, 31, 31, 255),
        );
    }

    // Search action button inside URL bar (left of bookmark star)
    let search_hover = hovered_toolbar_btn == Some(ChromeHit::SearchAction);
    let search_x = address_x + address_w - 68.0 * scale;
    let search_y = y + 11.0 * scale;
    if search_hover {
        fill_rounded_rect(
            pixmap,
            search_x,
            search_y,
            24.0 * scale,
            24.0 * scale,
            12.0 * scale,
            Color::new(220, 226, 236, 255),
        );
    }
    let search_icon_color = if search_hover {
        Color::new(31, 31, 31, 255)
    } else {
        Color::new(95, 99, 104, 255)
    };
    icons::draw_icon(
        pixmap,
        "search",
        search_x + 4.0 * scale,
        search_y + 4.0 * scale,
        16.0 * scale,
        search_icon_color,
    );

    // Star/bookmark button
    let star_hover = hovered_toolbar_btn == Some(ChromeHit::Bookmark);
    let star_color = if chrome.bookmarked {
        Color::new(251, 188, 4, 255)
    } else if star_hover {
        Color::new(60, 64, 67, 255)
    } else {
        Color::new(95, 99, 104, 255)
    };
    icons::draw_icon(
        pixmap,
        if chrome.bookmarked { "star" } else { "star_outline" },
        address_x + address_w - 34.0 * scale,
        y + 14.0 * scale,
        18.0 * scale,
        star_color,
    );

    // Vault button (OxiVault key icon)
    let vault_x = width - 114.0 * scale;
    let vault_hover = hovered_toolbar_btn == Some(ChromeHit::Vault);
    if vault_hover {
        fill_rounded_rect(
            pixmap,
            vault_x,
            y + 9.0 * scale,
            28.0 * scale,
            28.0 * scale,
            14.0 * scale,
            Color::new(237, 242, 250, 255),
        );
    }
    let vault_color = match chrome.vault_state {
        crate::vault_locker::VaultLockState::Unlocked => Color::new(52, 168, 83, 255),
        crate::vault_locker::VaultLockState::Locked => Color::new(217, 119, 6, 255),
        crate::vault_locker::VaultLockState::Uninitialized => Color::new(95, 99, 104, 255),
    };
    icons::draw_icon(
        pixmap,
        "key",
        vault_x + 4.0 * scale,
        y + 13.0 * scale,
        20.0 * scale,
        vault_color,
    );

    // Profile button
    let prof_x = width - 78.0 * scale;
    let prof_hover = hovered_toolbar_btn == Some(ChromeHit::Profile);
    if chrome.user_signed_in {
        let avatar_r = ((chrome.user_avatar_color >> 16) & 0xFF) as u8;
        let avatar_g = ((chrome.user_avatar_color >> 8) & 0xFF) as u8;
        let avatar_b = (chrome.user_avatar_color & 0xFF) as u8;
        let prof_bg = if prof_hover {
            Color::new(
                avatar_r.saturating_sub(20),
                avatar_g.saturating_sub(20),
                avatar_b.saturating_sub(20),
                255,
            )
        } else {
            Color::new(avatar_r, avatar_g, avatar_b, 255)
        };
        fill_rounded_rect(pixmap, prof_x, y + 9.0 * scale, 28.0 * scale, 28.0 * scale, 14.0 * scale, prof_bg);
        // Show first letter of display name as avatar
        let initial = chrome
            .user_display_name
            .chars()
            .next()
            .unwrap_or('K')
            .to_uppercase()
            .to_string();
        crate::render::draw_ui_text(
            pixmap,
            &initial,
            prof_x,
            y + 12.0 * scale,
            28.0 * scale,
            14.0 * scale,
            Color::new(255, 255, 255, 255),
            TextAlign::Center,
        );
    } else {
        let prof_bg = if prof_hover {
            Color::new(212, 216, 222, 255)
        } else {
            Color::new(232, 234, 237, 255)
        };
        fill_rounded_rect(pixmap, prof_x, y + 9.0 * scale, 28.0 * scale, 28.0 * scale, 14.0 * scale, prof_bg);
        crate::icons::draw_icon(
            pixmap,
            "person",
            prof_x + 5.0 * scale,
            y + 14.0 * scale,
            18.0 * scale,
            Color::new(95, 99, 104, 255),
        );
    }

    // Menu button (3-nokta Chrome tarzı açılır menü)
    let menu_hover = hovered_toolbar_btn == Some(ChromeHit::Menu);
    draw_nav_button(pixmap, width - 42.0 * scale, btn_y, "more_vert", true, menu_hover, scale);

    // Zoom pill inside URL bar (right side, left of search button) when zoom != 100%
    if chrome.zoom_percent != DEFAULT_ZOOM_PERCENT {
        let zoom_label = format!("{}%", chrome.zoom_percent);
        crate::render::draw_ui_text(
            pixmap,
            &zoom_label,
            address_x + address_w - 112.0 * scale,
            y + 18.0 * scale,
            40.0 * scale,
            11.0 * scale,
            Color::new(15, 118, 110, 255),
            TextAlign::Right,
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

fn draw_nav_button(pixmap: &mut Pixmap, x: f32, y: f32, icon: &str, enabled: bool, hover: bool, scale: f32) {
    let bg = if hover {
        Color::new(241, 243, 244, 255)
    } else {
        Color::new(255, 255, 255, 255)
    };
    let fg = if enabled {
        Color::new(60, 64, 67, 255)
    } else {
        Color::new(200, 204, 208, 255)
    };

    fill_rounded_rect(pixmap, x, y, 30.0 * scale, 30.0 * scale, 15.0 * scale, bg);
    icons::draw_icon(pixmap, icon, x + 7.0 * scale, y + 7.0 * scale, 16.0 * scale, fg);
}

fn draw_rounded_rect_border(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    color: Color,
    stroke_width: f32,
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }

    let r = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let sw = stroke_width;

    // Draw outer rounded rect (border color)
    let mut paint = Paint::default();
    paint.set_color_rgba8(
        (color.r * 255.0) as u8,
        (color.g * 255.0) as u8,
        (color.b * 255.0) as u8,
        (color.a * 255.0) as u8,
    );

    let mut outer = PathBuilder::new();
    outer.move_to(x - sw + r, y - sw);
    outer.line_to(x + width - r + sw, y - sw);
    outer.quad_to(x + width + sw, y - sw, x + width + sw, y - sw + r);
    outer.line_to(x + width + sw, y + height - r + sw);
    outer.quad_to(x + width + sw, y + height + sw, x + width - r + sw, y + height + sw);
    outer.line_to(x - sw + r, y + height + sw);
    outer.quad_to(x - sw, y + height + sw, x - sw, y + height - r + sw);
    outer.line_to(x - sw, y - sw + r);
    outer.quad_to(x - sw, y - sw, x - sw + r, y - sw);
    outer.close();

    if let Some(path) = outer.finish() {
        pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }

    // Draw inner rounded rect (white to create hollow effect)
    let mut inner_paint = Paint::default();
    inner_paint.set_color_rgba8(255, 255, 255, 255);

    let mut inner = PathBuilder::new();
    inner.move_to(x + r, y);
    inner.line_to(x + width - r, y);
    inner.quad_to(x + width, y, x + width, y + r);
    inner.line_to(x + width, y + height - r);
    inner.quad_to(x + width, y + height, x + width - r, y + height);
    inner.line_to(x + r, y + height);
    inner.quad_to(x, y + height, x, y + height - r);
    inner.line_to(x, y + r);
    inner.quad_to(x, y, x + r, y);
    inner.close();

    if let Some(path) = inner.finish() {
        pixmap.fill_path(&path, &inner_paint, FillRule::Winding, Transform::identity(), None);
    }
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
fn is_tab_strip_drag_zone(
    mx: f32,
    my: f32,
    logical_w: f32,
    tab_count: usize,
    active_tab: usize,
) -> bool {
    if my < 0.0 || my >= TAB_STRIP_HEIGHT || mx < 0.0 || mx >= logical_w - CAPTION_AREA_WIDTH {
        return false;
    }
    if hit_test_tab(mx, my, tab_count, active_tab, logical_w).is_some() {
        return false;
    }
    !matches!(
        hit_test_at(mx, my, logical_w, tab_count, active_tab, false, CHROME_HEIGHT),
        Some(
            ChromeHit::NewTab
                | ChromeHit::CloseTab(_)
                | ChromeHit::WinMinimize
                | ChromeHit::WinMaximize
                | ChromeHit::WinClose
        )
    )
}

/// Hit test for tab strip - returns tab index if hovering over a tab
fn hit_test_tab(mx: f32, my: f32, tab_count: usize, _active_tab: usize, logical_width: f32) -> Option<usize> {
    let (slots, _) =
        tab_drag::compute_tab_slots(tab_count, logical_width, CAPTION_AREA_WIDTH + 44.0);
    tab_drag::hit_test_tab_slots(mx, my, &slots)
}

/// Hit test for chrome UI elements (logical coordinates, layered Find Bar Y)
fn hit_test_at(
    mx: f32,
    my: f32,
    logical_width: f32,
    tab_count: usize,
    _active_tab: usize,
    find_bar_open: bool,
    find_bar_y: f32,
) -> Option<ChromeHit> {
    // Native Windows 11 caption controls (46x40 logical px each, flush to right edge)
    if my >= 0.0 && my < TAB_STRIP_HEIGHT {
        let cap_start_x = logical_width - CAPTION_AREA_WIDTH;
        if mx >= cap_start_x && mx < cap_start_x + CAPTION_BTN_WIDTH {
            return Some(ChromeHit::WinMinimize);
        }
        if mx >= cap_start_x + CAPTION_BTN_WIDTH && mx < cap_start_x + CAPTION_BTN_WIDTH * 2.0 {
            return Some(ChromeHit::WinMaximize);
        }
        if mx >= cap_start_x + CAPTION_BTN_WIDTH * 2.0 && mx < logical_width {
            return Some(ChromeHit::WinClose);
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

    let toolbar_y = TAB_STRIP_HEIGHT;

    // Back button: x=12..42, y=toolbar_y+8..toolbar_y+38
    if mx >= 12.0 && mx < 42.0 && my >= toolbar_y + 8.0 && my < toolbar_y + 38.0 {
        return Some(ChromeHit::Back);
    }
    // Forward: x=48..78
    if mx >= 48.0 && mx < 78.0 && my >= toolbar_y + 8.0 && my < toolbar_y + 38.0 {
        return Some(ChromeHit::Forward);
    }
    // Refresh: x=84..114
    if mx >= 84.0 && mx < 114.0 && my >= toolbar_y + 8.0 && my < toolbar_y + 38.0 {
        return Some(ChromeHit::Refresh);
    }
    // Home button: x=120..150
    if mx >= 120.0 && mx < 150.0 && my >= toolbar_y + 8.0 && my < toolbar_y + 38.0 {
        return Some(ChromeHit::Home);
    }
    // Find toggle button (Ctrl+F): x=156..186
    if mx >= 156.0 && mx < 186.0 && my >= toolbar_y + 8.0 && my < toolbar_y + 38.0 {
        return Some(ChromeHit::FindToggle);
    }

    // URL bar: x=194..width-126, y=toolbar_y+7..toolbar_y+39
    let url_x = 194.0;
    let url_right = (logical_width - 126.0).max(url_x + 100.0);
    // Search action icon inside URL bar, left of bookmark star
    if mx >= url_right - 68.0
        && mx < url_right - 42.0
        && my >= toolbar_y + 7.0
        && my < toolbar_y + 39.0
    {
        return Some(ChromeHit::SearchAction);
    }
    // Bookmark star at the right side of URL bar
    if mx >= url_right - 42.0
        && mx < url_right - 10.0
        && my >= toolbar_y + 7.0
        && my < toolbar_y + 39.0
    {
        return Some(ChromeHit::Bookmark);
    }
    if mx >= url_x && mx < url_right && my >= toolbar_y + 7.0 && my < toolbar_y + 39.0 {
        return Some(ChromeHit::UrlBar);
    }

    // Vault: x=width-114..width-86
    if mx >= logical_width - 114.0
        && mx < logical_width - 86.0
        && my >= toolbar_y + 9.0
        && my < toolbar_y + 37.0
    {
        return Some(ChromeHit::Vault);
    }

    // Profile: x=width-78..width-50
    if mx >= logical_width - 78.0
        && mx < logical_width - 50.0
        && my >= toolbar_y + 9.0
        && my < toolbar_y + 37.0
    {
        return Some(ChromeHit::Profile);
    }
    // Menu: x=width-42..width-12
    if mx >= logical_width - 42.0
        && mx < logical_width - 12.0
        && my >= toolbar_y + 8.0
        && my < toolbar_y + 38.0
    {
        return Some(ChromeHit::Menu);
    }

    // Tab strip buttons computed with exact same geometry as draw_tab_strip
    let (slots, plus_x) =
        tab_drag::compute_tab_slots(tab_count, logical_width, CAPTION_AREA_WIDTH + 44.0);
    if let Some(idx) = tab_drag::hit_test_tab_close_slots(mx, my, &slots) {
        return Some(ChromeHit::CloseTab(idx));
    }
    if mx >= plus_x
        && mx < plus_x + tab_drag::NEW_TAB_BTN_SIZE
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
    fn hit_test_matches_toolbar_controls() {
        let w = 1200.0;
        let url_right = w - 126.0;
        assert_eq!(hit_test(25.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false), Some(ChromeHit::Back));
        assert_eq!(hit_test(60.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false), Some(ChromeHit::Forward));
        assert_eq!(hit_test(95.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false), Some(ChromeHit::Refresh));
        assert_eq!(hit_test(135.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false), Some(ChromeHit::Home));
        assert_eq!(hit_test(170.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false), Some(ChromeHit::FindToggle));
        assert_eq!(hit_test(300.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false), Some(ChromeHit::UrlBar));
        assert_eq!(
            hit_test(url_right - 55.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false),
            Some(ChromeHit::SearchAction)
        );
        assert_eq!(
            hit_test(w - 152.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false),
            Some(ChromeHit::Bookmark)
        );
        assert_eq!(
            hit_test(w - 100.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false),
            Some(ChromeHit::Vault)
        );
        assert_eq!(
            hit_test(w - 64.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false),
            Some(ChromeHit::Profile)
        );
        assert_eq!(
            hit_test(w - 28.0, TAB_STRIP_HEIGHT + 25.0, w, 1, 0, false),
            Some(ChromeHit::Menu)
        );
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
        let rect = BrowserApp::webview_bounds_for(2400, 1600, 2.0);
        let pos: WryLogicalPosition<f64> = rect.position.to_logical(1.0);
        let size: WryLogicalSize<f64> = rect.size.to_logical(1.0);
        assert!((pos.x - 0.0).abs() < 0.01);
        assert!((pos.y - CHROME_HEIGHT as f64).abs() < 0.01);
        assert!((size.width - 1200.0).abs() < 0.01);
        assert!((size.height - (800.0 - CHROME_HEIGHT as f64)).abs() < 0.01);
    }

    #[test]
    fn webview_bounds_adjust_for_find_bar_and_autofill_banner() {
        let closed = BrowserApp::webview_bounds_for_chrome_height(1200, 800, 1.0, CHROME_HEIGHT as f64);
        let find_only = BrowserApp::webview_bounds_for_chrome_height(
            1200,
            800,
            1.0,
            (CHROME_HEIGHT + FIND_BAR_HEIGHT) as f64,
        );
        let bh = crate::autofill_banner::AUTOFILL_BANNER_HEIGHT;
        let both = BrowserApp::webview_bounds_for_chrome_height(
            1200,
            800,
            1.0,
            (CHROME_HEIGHT + FIND_BAR_HEIGHT + bh) as f64,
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
    fn allow_internal_navigation_blocks_external_tabs_and_allows_about_tabs() {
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
        hit_test_at(mx, my, logical_width, tab_count, active_tab, find_bar_open, CHROME_HEIGHT)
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
        ];
        for action in known {
            assert_eq!(parse_shortcut_action(action), Some(action));
        }
    }

    #[test]
    fn chrome_layer_layout_stacks_all_bars_without_overlap() {
        let base = ChromeLayerLayout::compute(false, false, 0, false, false);
        assert!((base.top_chrome_height - CHROME_HEIGHT).abs() < 0.01);

        let full = ChromeLayerLayout::compute(true, true, 3, true, true);
        let omnibox_h = omnibox::omnibox_height(3);
        let banner_h = crate::autofill_banner::AUTOFILL_BANNER_HEIGHT;

        assert!((full.bookmarks_bar_y - CHROME_HEIGHT).abs() < 0.01);
        assert!((full.menu_y - (CHROME_HEIGHT + BOOKMARKS_BAR_HEIGHT)).abs() < 0.01);
        assert!((full.omnibox_y - full.menu_y).abs() < 0.01);
        assert!((full.find_bar_y - (full.omnibox_y + omnibox_h)).abs() < 0.01);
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
    }
}
