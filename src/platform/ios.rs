//! iOS platform notları.
//!
//! Masaüstü pano (`clipboard_get_text`/`clipboard_set_text`), dosya yöneticisinde
//! gösterme (`show_in_folder`) ve klasör seçici (`pick_folder_dialog`) iOS'ta
//! desteklenmez (`None` / `false` döner).

pub fn handle_ios_events() {
}

pub fn init_ios() {
    setup_webview_config();
}

fn setup_webview_config() {
}

pub fn is_running_on_ios() -> bool {
    #[cfg(target_os = "ios")]
    { true }
    #[cfg(not(target_os = "ios"))]
    { false }
}
