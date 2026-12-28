//! macOS platform notları ve başlatma kancası.
//!
//! - Pano: `/usr/bin/pbpaste` ve `/usr/bin/pbcopy` (`stdin`/`stdout` borularıyla).
//! - Klasörde göster: `/usr/bin/open -R <mutlak-dosya-yolu>`.
//! - Klasör seçici: `/usr/bin/osascript` (`on run argv` + `choose folder`, enjeksiyonsuz).
//! - Desteklenmeyen özellikler: özel `NSMenu`/`NSPasteboard`/`NSOpenPanel` Objective-C
//!   bağlamaları, Windows 11 DWM/Snap Layouts, `rcWork` pencere yaslama, WebView2 uzantı
//!   araç çubuğu açılır penceresi ve WebView2 izin işleyicisi.

pub fn init_macos() {
    // macOS initialization is handled by winit/wry internally.
    // winit sets up NSApplication and the event loop.
    // wry handles WKWebView configuration.
}

pub fn setup_application_menu() {
    // winit creates the basic application menu automatically.
    // Custom NSMenu/NSMenuItem setup can be added via objc2-app-kit.
}
