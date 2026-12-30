use super::*;
use crate::extensions::{
    active_folder_name_for_item, extension_page, managed_extension_id_from_path, store_listing_id,
};
use std::sync::mpsc;
use webview2_com::{
    BrowserExtensionRemoveCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    ProfileAddBrowserExtensionCompletedHandler,
};
use windows::core::{Interface, HSTRING, PWSTR};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO},
};
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ExtensionBadge {
    pub text: String,
    pub color: Option<[u8; 4]>,
}

fn badge_rgba(value: &serde_json::Value) -> Option<[u8; 4]> {
    if let Some(text) = value.as_str() {
        if let crate::css::CssDeclarationValue::ColorValue(r, g, b, a) = crate::css::parse_color(text)? {
            return Some([r, g, b, a]);
        }
        return None;
    }
    let channels = value.as_array()?;
    if channels.len() != 4 {
        return None;
    }
    let mut rgba = [0; 4];
    for (channel, number) in rgba.iter_mut().zip(channels) {
        *channel = u8::try_from(number.as_u64()?).ok()?;
    }
    Some(rgba)
}

#[derive(Debug, Clone)]
pub(super) enum PopupHostAction {
    OpenOptions { folder_key: String, ext_index: usize },
    OpenSidePanel { folder_key: String, ext_index: usize },
    SetBadge { folder_key: String, text: String },
    SetBadgeColor { folder_key: String, color: [u8; 4] },
}

#[derive(Default)]
pub(super) struct ExtensionUi {
    pub requests: Arc<Mutex<HashMap<u32, (String, String)>>>,
    pub popup_actions: Arc<Mutex<Vec<PopupHostAction>>>,
    pub badges: HashMap<String, ExtensionBadge>,
    // WebView2 assigns unpacked extensions a runtime ID different from the store ID.
    loaded: HashMap<String, (String, ICoreWebView2BrowserExtension)>,
    errors: HashMap<String, String>,
    generation: u64,
    pub initialized: bool,
    pub popup: Option<(WebView, Window)>,
}

fn popup_message_allowed(origin: &str, uri: &str, body: &str) -> bool {
    body.len() <= 512 && uri.starts_with(origin)
}

fn register(
    view: &WebView,
    path: &Path,
) -> Result<(String, ICoreWebView2BrowserExtension), String> {
    let (tx, rx) = mpsc::channel();
    let handler =
        ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, ext| {
            let result = result.map_err(|e| e.to_string()).and_then(|_| {
                let ext = ext.ok_or("WebView2 uzantıyı yüklemedi.")?;
                let mut raw = PWSTR::null();
                unsafe { ext.Id(&mut raw) }.map_err(|e| e.to_string())?;
                Ok((webview2_com::take_pwstr(raw), ext))
            });
            let _ = tx.send(result);
            Ok(())
        }));
    // COM callbacks run on this UI thread. Pump messages without holding the browser lock.
    unsafe {
        view.webview()
            .cast::<ICoreWebView2_13>()
            .and_then(|v| v.Profile())
            .and_then(|p| p.cast::<ICoreWebView2Profile7>())
            .and_then(|p| p.AddBrowserExtension(&HSTRING::from(path), &handler))
            .map_err(|e| e.to_string())?;
    }
    webview2_com::wait_with_pump(rx).map_err(|e| e.to_string())?
}

impl ExtensionUi {
    pub(super) fn draw_badges(&self, pixmap: &mut Pixmap, chrome: &ChromeSnapshot, width: f32, scale: f32) {
        if chrome.incognito || self.badges.is_empty() {
            return;
        }
        let layout = toolbar_layout(width, chrome.toolbar_extensions.len(), chrome.toolbar_pins);
        for (rect, item) in layout.extensions.iter().zip(&chrome.toolbar_extensions) {
            let Some(key) = active_folder_name_for_item(&item.path) else { continue };
            let Some(badge) = self.badges.get(&key).filter(|b| !b.text.is_empty()) else { continue };
            let [r, g, b, a] = badge.color.unwrap_or([38, 94, 186, 255]);
            let ink = if 299 * r as u32 + 587 * g as u32 + 114 * b as u32 > 145000 {
                Color::BLACK
            } else {
                Color::WHITE
            };
            let (x, y, w, h) = (rect.x, rect.y, rect.w, rect.h);
            let label = crate::render::fit_text_exact(&badge.text, 9.0, 21.0);
            let bw = (crate::render::measure_ui_text_width(&label, 9.0) + 4.0).clamp(13.0, 25.0);
            let left = (x + w - bw) * scale;
            let top = (y + h - 11.0) * scale;
            fill_rounded_rect(pixmap, left, top, bw * scale, 13.0 * scale, 4.0 * scale, Color::new(r, g, b, a));
            crate::render::draw_ui_text(pixmap, &label, left, top + scale, bw * scale, 9.0 * scale, ink, TextAlign::Center);
        }
    }

    pub(super) fn reset_after_browser_process_exit(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.loaded.clear();
        self.popup = None;
        self.initialized = false;
    }

    fn sync_still_valid(&self, sync_gen: u64) -> bool {
        self.initialized && self.generation == sync_gen
    }

    pub fn sync(&mut self, view: &WebView, root: Option<&Path>) {
        self.generation = self.generation.wrapping_add(1);
        let sync_gen = self.generation;
        self.initialized = true;
        self.popup = None;
        self.loaded.retain(|name, (_, ext)| {
            if root.is_some_and(|dir| dir.join(name).join("manifest.json").is_file()) {
                return true;
            }
            let handler = BrowserExtensionRemoveCompletedHandler::create(Box::new(|result| result));
            if let Err(e) = unsafe { ext.Remove(&handler) } {
                log::warn!("Uzantı kaldırılamadı: {e}");
            }
            false
        });
        self.badges.retain(|key, _| self.loaded.contains_key(key));
        self.errors.clear();
        let Some(entries) = root.and_then(|dir| dir.read_dir().ok()) else {
            return;
        };
        for entry in entries.flatten() {
            if !self.sync_still_valid(sync_gen) {
                return;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if self.loaded.contains_key(&name) || !entry.path().join("manifest.json").is_file() {
                continue;
            }
            match register(view, &entry.path()) {
                Ok(runtime) => {
                    if !self.sync_still_valid(sync_gen) {
                        return;
                    }
                    self.loaded.insert(name, runtime);
                }
                Err(err) => {
                    if !self.sync_still_valid(sync_gen) {
                        return;
                    }
                    log::warn!("WebView2 uzantı yükleme hatası ({name}): {err}");
                    self.errors.insert(name, err);
                }
            }
        }
    }
}

impl BrowserApp {
    fn show_extension_details(&mut self, url: &str) {
        let existing = self
            .lock_browser()
            .tabs
            .iter()
            .find(|t| !t.incognito && t.url == url)
            .map(|t| t.id);
        if let Some(id) = existing {
            self.switch_to_tab_by_id(id);
            self.navigate_active(url);
        } else {
            self.create_tab(url);
        }
    }

    pub(super) fn sync_runtime_extensions(&mut self) {
        if self.shutting_down {
            return;
        }
        let normal = {
            let b = self.lock_browser();
            self.webviews
                .keys()
                .copied()
                .find(|&id| b.tab(id).is_some_and(|t| !t.incognito))
        };
        if let Some(id) = normal {
            let identity = self
                .webview_meta
                .get(&id)
                .map(|meta| (meta.instance_id, meta.env_generation));
            if let Some(view) = self.webviews.get(&id) {
                self.extension_ui
                    .sync(view, self.active_extensions_dir.as_deref());
            }
            if let Some((instance_id, env_generation)) = identity {
                if evaluate_post_extension_sync(
                    self.shutting_down,
                    self.webview_recovery.can_create_webviews(),
                    self.webviews.contains_key(&id),
                    &self.webview_meta,
                    id,
                    instance_id,
                    env_generation,
                ) != PostExtensionSyncAction::Continue
                {
                    return;
                }
            } else if self.shutting_down {
                return;
            }
            let items = self.lock_browser().profile.data.extensions.clone();
            for item in items.iter().filter(|item| item.enabled) {
                let Some(key) = active_folder_name_for_item(&item.path) else {
                    continue;
                };
                if !self.extension_ui.loaded.contains_key(&key) {
                    let err = self.extension_ui.errors.entry(key).or_insert_with(|| {
                        "Uzantı dosyaları etkin dizine kopyalanamadı.".to_owned()
                    });
                    let status = format!("{} yüklenemedi: {err}", item.name);
                    self.lock_browser().status_message = status;
                }
            }
        } else {
            self.extension_ui.initialized = false;
        }
        self.update_store_pages(None);
    }

    pub(super) fn update_store_pages(&self, failure: Option<(&str, &str)>) {
        for (&tab_id, view) in &self.webviews {
            let Some(id) = view.url().ok().and_then(|u| store_listing_id(&u)) else {
                continue;
            };
            let (private, installed) = {
                let b = self.lock_browser();
                (
                    b.tab(tab_id).is_none_or(|tab| tab.incognito),
                    b.profile
                        .data
                        .extensions
                        .iter()
                        .any(|e| managed_extension_id_from_path(&e.path).as_ref() == Some(&id)),
                )
            };
            let folder = format!("cws-{id}");
            let error = failure
                .filter(|(failed, _)| *failed == id)
                .map(|(_, msg)| msg)
                .or_else(|| self.extension_ui.errors.get(&folder).map(String::as_str));
            let state = if private {
                "private"
            } else if self.cws_installs_in_flight.contains(&id) {
                "busy"
            } else if error.is_some() {
                "failed"
            } else if installed {
                "installed"
            } else {
                "ready"
            };
            let detail =
                serde_json::json!({"id":id,"state":state,"error":error.unwrap_or_default()});
            let _ = view.evaluate_script(&format!(
                "window.dispatchEvent(new CustomEvent('oxi-store-state',{{detail:{detail}}}))"
            ));
        }
    }

    pub(super) fn drain_store_requests(&mut self) {
        let requests = std::mem::take(&mut *self.extension_ui.requests.lock().unwrap());
        if requests.is_empty() {
            return;
        }
        for (tab, (id, kind)) in requests {
            if kind == "cws-query" {
                continue;
            }
            let Some(view) = self.webviews.get(&tab) else {
                continue;
            };
            let Ok(url) = view.url() else { continue };
            if store_listing_id(&url).as_ref() != Some(&id)
                || self.cws_installs_in_flight.contains(&id)
            {
                continue;
            }
            let installed = {
                let b = self.lock_browser();
                if !b.active_tab().is_some_and(|t| t.id == tab && !t.incognito) {
                    continue;
                }
                b.profile
                    .data
                    .extensions
                    .iter()
                    .any(|e| managed_extension_id_from_path(&e.path).as_ref() == Some(&id))
            };
            if installed && kind == "cws-manage" {
                self.show_extension_details(&format!("about:extensions/{id}"));
            } else if kind == "cws-install" {
                let owner = self
                    .window
                    .as_ref()
                    .and_then(|w| crate::win_focus::raw_hwnd_isize(w))
                    .map(|h| HWND(h as _));
                let slug = url::Url::parse(&url)
                    .ok()
                    .and_then(|u| u.path_segments()?.nth(1).map(str::to_owned))
                    .unwrap_or_default();
                let message = HSTRING::from(format!("Chrome Web Mağazası’ndan {slug} uzantısı kurulsun mu?\n\nKimlik: {id}\n\nUzantılar ziyaret ettiğiniz sitelerdeki verilere erişebilir. Yalnızca güvendiğiniz uzantıları kurun."));
                let choice = unsafe {
                    MessageBoxW(
                        owner,
                        &message,
                        &HSTRING::from("OxiBrowser • Uzantı kurulumu"),
                        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                    )
                };
                if choice == IDYES {
                    self.lock_browser().queue_cws_extension_install(id);
                }
            }
        }
        self.update_store_pages(None);
    }

    pub(super) fn drain_extension_popup_actions(&mut self, event_loop: &ActiveEventLoop) {
        let actions = match self.extension_ui.popup_actions.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => return,
        };
        if actions.is_empty() {
            return;
        }
        let mut redraw = false;
        for action in actions {
            match action {
                PopupHostAction::OpenOptions { ext_index, folder_key } => {
                    self.open_extension_page(event_loop, ext_index, true, Some((&folder_key, false)));
                }
                PopupHostAction::OpenSidePanel { ext_index, folder_key } => {
                    self.open_extension_page(event_loop, ext_index, false, Some((&folder_key, true)));
                }
                PopupHostAction::SetBadge { folder_key, text } => {
                    if !self.extension_ui.loaded.contains_key(&folder_key) { continue; }
                    let entry = self.extension_ui.badges.entry(folder_key).or_default();
                    if entry.text != text {
                        entry.text = text;
                        redraw = true;
                    }
                }
                PopupHostAction::SetBadgeColor { folder_key, color } => {
                    if !self.extension_ui.loaded.contains_key(&folder_key) { continue; }
                    let entry = self.extension_ui.badges.entry(folder_key).or_default();
                    if entry.color != Some(color) {
                        entry.color = Some(color);
                        redraw = true;
                    }
                }
            }
        }
        if redraw {
            self.request_redraw();
        }
    }

    pub(super) fn open_extension(
        &mut self,
        event_loop: &ActiveEventLoop,
        index: usize,
        settings: bool,
    ) {
        self.open_extension_page(event_loop, index, settings, None);
    }

    fn open_extension_page(
        &mut self,
        event_loop: &ActiveEventLoop,
        index: usize,
        settings: bool,
        request: Option<(&str, bool)>,
    ) {
        if self.shutting_down {
            return;
        }
        let (item, active_url, private) = {
            let b = self.lock_browser();
            let Some(item) = b
                .profile
                .data
                .extensions
                .iter()
                .filter(|e| e.enabled)
                .nth(index)
            else {
                return;
            };
            let Some(tab) = b.active_tab() else { return };
            (item.clone(), tab.url.clone(), tab.incognito)
        };
        let details = managed_extension_id_from_path(&item.path)
            .map(|id| format!("about:extensions/{id}"))
            .unwrap_or_else(|| "about:extensions".into());
        if let Some((folder, _)) = request {
            if active_folder_name_for_item(&item.path).as_deref() != Some(folder) {
                return;
            }
        }
        let page = if matches!(request, Some((_, true))) {
            crate::extensions::extension_side_panel(&item.path)
        } else {
            extension_page(&item.path, settings)
        };
        let runtime = active_folder_name_for_item(&item.path)
            .and_then(|key| self.extension_ui.loaded.get(&key));
        let (false, Some(page), Some((id, _))) = (private, page, runtime) else {
            self.show_extension_details(&details);
            return;
        };
        let url = format!("chrome-extension://{id}/{page}");
        let Some(main) = self.window.as_ref() else {
            return;
        };
        let scale = main.scale_factor();
        let size = main.inner_size().to_logical::<f64>(scale);
        let pos = main.inner_position().unwrap_or(PhysicalPosition::new(0, 0));
        let w = if settings { 920.0_f64 } else { 400.0_f64 }.min(size.width);
        let h = if settings { 700.0_f64 } else { 540.0_f64 }
            .min((size.height - CHROME_HEIGHT as f64).max(1.0));
        use winit::platform::windows::WindowAttributesExtWindows;
        let mut attrs = WindowAttributes::default()
            .with_title(&item.name)
            .with_skip_taskbar(true)
            .with_visible(false)
            .with_inner_size(LogicalSize::new(w, h))
            .with_position(PhysicalPosition::new(
                pos.x + ((size.width - w - 10.0).max(0.0) * scale) as i32,
                pos.y + (CHROME_HEIGHT as f64 * scale) as i32,
            ));
        if let Some(owner) = crate::win_focus::raw_hwnd_isize(main) {
            attrs = attrs.with_owner_window(owner);
        }
        let Ok(window) = event_loop.create_window(attrs) else {
            self.create_tab(&details);
            return;
        };
        let script =
            include_str!("extension_popup.js").replace("__ACTIVE_URL__", &js_string(&active_url));
        let prefix = format!("chrome-extension://{id}/");
        let actions_queue = self.extension_ui.popup_actions.clone();
        let expected_origin = format!("chrome-extension://{id}/");
        let folder_key = active_folder_name_for_item(&item.path).unwrap_or_default();
        let ext_index = index;
        let popup = WebViewBuilder::new_with_web_context(&mut self.web_context)
            .with_additional_browser_args(self.launch_hw_args.clone())
            .with_browser_extensions_enabled(true)
            .with_navigation_handler(move |target| target.starts_with(&prefix))
            .with_ipc_handler(move |req| {
                let uri = req.uri().to_string();
                if !popup_message_allowed(&expected_origin, &uri, req.body()) {
                    return;
                }
                let Ok(v) = serde_json::from_str::<serde_json::Value>(req.body()) else {
                    return;
                };
                let action = match v.get("kind").and_then(|k| k.as_str()) {
                    Some("ext-open-options") => PopupHostAction::OpenOptions {
                        folder_key: folder_key.clone(),
                        ext_index,
                    },
                    Some("ext-open-sidepanel") => PopupHostAction::OpenSidePanel {
                        folder_key: folder_key.clone(),
                        ext_index,
                    },
                    Some("ext-badge") => {
                        let text = v
                            .get("text")
                            .and_then(|t| t.as_str())
                            .unwrap_or("")
                            .chars()
                            .take(6)
                            .collect();
                        PopupHostAction::SetBadge {
                            folder_key: folder_key.clone(),
                            text,
                        }
                    }
                    Some("ext-badge-color") => {
                        let Some(color) = v.get("color").and_then(badge_rgba) else { return };
                        PopupHostAction::SetBadgeColor {
                            folder_key: folder_key.clone(),
                            color,
                        }
                    }
                    _ => return,
                };
                if let Ok(mut q) = actions_queue.lock() {
                    if q.len() < 32 {
                        q.push(action);
                    }
                }
            })
            .with_initialization_script(script)
            .with_url(url)
            .build(&window);
        match popup {
            Ok(view) => {
                window.set_visible(true);
                let _ = view.focus();
                self.extension_ui.popup = Some((view, window));
            }
            Err(e) => {
                log::warn!("Uzantı penceresi açılamadı: {e}");
                self.create_tab(&details);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn badge_supports_css_and_chrome_rgba_arrays() {
    use serde_json::json;
    assert_eq!(badge_rgba(&json!("#ff8000")), Some([255, 128, 0, 255]));
    assert_eq!(badge_rgba(&json!([20, 50, 200, 230])), Some([20, 50, 200, 230]));
    assert_eq!(badge_rgba(&json!([1, 2, 3, 256])), None);
    assert_eq!(badge_rgba(&json!([1, 2, 3])), None);
}

#[cfg(test)]
#[test]
fn popup_accepts_only_bounded_messages_from_its_extension() {
    let origin = "chrome-extension://abc/";
    assert!(popup_message_allowed(origin, "chrome-extension://abc/page", "ok"));
    assert!(!popup_message_allowed(origin, "https://abc/page", "ok"));
    assert!(!popup_message_allowed(origin, origin, &"a".repeat(513)));
}

#[cfg(test)]
#[test]
fn extension_ui_reset_invalidates_inflight_sync_generation() {
    let mut ui = ExtensionUi::default();
    ui.generation = ui.generation.wrapping_add(1);
    ui.initialized = true;
    let sync_gen = ui.generation;
    assert!(ui.sync_still_valid(sync_gen));

    ui.reset_after_browser_process_exit();
    assert!(!ui.initialized);
    assert!(!ui.sync_still_valid(sync_gen));

    ui.generation = ui.generation.wrapping_add(1);
    ui.initialized = true;
    let next_gen = ui.generation;
    assert_ne!(next_gen, sync_gen);
    assert!(!ui.sync_still_valid(sync_gen));
    assert!(ui.sync_still_valid(next_gen));
}
