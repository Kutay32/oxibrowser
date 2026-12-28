//! Linux masaüstü platform notları ve başlatma kancası.
//!
//! - Pano: `WAYLAND_DISPLAY` varsa `wl-paste`/`wl-copy`, `DISPLAY` varsa `xclip` veya `xsel`
//!   güvenli `stdin`/`stdout` borularıyla çağrılır (shell kullanılmaz).
//! - Klasörde göster: `dbus-send` ile `org.freedesktop.FileManager1.ShowItems`,
//!   servis yoksa indirilen dosyayı çalıştırmadan yalnızca üst klasörü `xdg-open` ile açar.
//! - Klasör seçici: `zenity` (kurulu değilse `kdialog`).
//! - Desteklenmeyen özellikler: Windows 11 DWM frameless/Snap Layouts, görev çubuğunu dışlayan
//!   `rcWork` pencere yaslama, WebView2 uzantı açılır menüsü ve WebView2 izin işleyicisi.

pub fn init_linux() {
    // WebKitGTK ve pencere döngüsü winit/wry tarafından başlatılır.
}
