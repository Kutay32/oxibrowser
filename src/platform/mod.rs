pub mod macos;
pub mod ios;
pub mod linux;

/// Çalışma zamanı platform yetenek özeti (desteklenmeyen özellikleri açıkça raporlamak için).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformCapabilities {
    pub clipboard_backend: &'static str,
    pub show_in_folder_backend: &'static str,
    pub folder_picker_backend: &'static str,
    pub native_frameless_dwm: bool,
    pub taskbar_aware_snap: bool,
    pub extension_toolbar_popup: bool,
    pub webview_permissions_handler: bool,
    pub media_control_backend: &'static str,
}

pub fn current_capabilities() -> PlatformCapabilities {
    #[cfg(windows)]
    {
        PlatformCapabilities {
            clipboard_backend: "Win32 CF_UNICODETEXT",
            show_in_folder_backend: "explorer.exe /select",
            folder_picker_backend: "IFileOpenDialog (FOS_PICKFOLDERS)",
            native_frameless_dwm: true,
            taskbar_aware_snap: true,
            extension_toolbar_popup: true,
            webview_permissions_handler: true,
            media_control_backend: "WebView2 DOM / Video PiP (kullanıcı tıklaması gerekebilir)",
        }
    }
    #[cfg(target_os = "macos")]
    {
        PlatformCapabilities {
            clipboard_backend: "/usr/bin/pbpaste & /usr/bin/pbcopy",
            show_in_folder_backend: "/usr/bin/open -R",
            folder_picker_backend: "/usr/bin/osascript (choose folder)",
            native_frameless_dwm: false,
            taskbar_aware_snap: false,
            extension_toolbar_popup: false,
            webview_permissions_handler: false,
            media_control_backend: "WKWebView DOM / Video PiP (desteğe bağlı)",
        }
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))]
    {
        PlatformCapabilities {
            clipboard_backend: "wl-paste/wl-copy, xclip veya xsel",
            show_in_folder_backend: "org.freedesktop.FileManager1.ShowItems / xdg-open (üst klasör)",
            folder_picker_backend: "zenity veya kdialog",
            native_frameless_dwm: false,
            taskbar_aware_snap: false,
            extension_toolbar_popup: false,
            webview_permissions_handler: false,
            media_control_backend: "WebKitGTK DOM / Video PiP (desteğe bağlı)",
        }
    }
    #[cfg(not(any(windows, all(unix, not(target_os = "ios"), not(target_os = "android")))))]
    {
        PlatformCapabilities {
            clipboard_backend: "Desteklenmiyor",
            show_in_folder_backend: "Desteklenmiyor",
            folder_picker_backend: "Desteklenmiyor",
            native_frameless_dwm: false,
            taskbar_aware_snap: false,
            extension_toolbar_popup: false,
            webview_permissions_handler: false,
            media_control_backend: "Desteklenmiyor",
        }
    }
}

pub fn init_platform() {
    #[cfg(target_os = "macos")]
    macos::init_macos();
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))]
    linux::init_linux();
}

pub fn handle_apple_events() {
    #[cfg(target_os = "ios")]
    ios::handle_ios_events();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_capabilities_reports_non_empty_backends() {
        let caps = current_capabilities();
        assert!(!caps.clipboard_backend.is_empty());
        assert!(!caps.show_in_folder_backend.is_empty());
        assert!(!caps.folder_picker_backend.is_empty());
        assert!(!caps.media_control_backend.is_empty());
    }
}
