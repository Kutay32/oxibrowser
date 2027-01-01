#![cfg_attr(target_os = "ios", allow(unused_imports))]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! OxiBrowser - Rust shell + native WebView web tarayıcısı
//!
//! # Mimarisi
//! - Browser shell: `winit` + `softbuffer` + `tiny-skia`
//! - Page engine: `wry` / native WebView (`WKWebView` / `WebView2` / `WebKitGTK`)
//! - Security: `crypto` (`AES-256-GCM`, `SHA-256`, `PBKDF2-HMAC-SHA256`, Windows DPAPI)
//! - Profile persistence: JSON state (`profile.json`, `vault.key`)

#[cfg(not(target_os = "ios"))]
use oxibrowser_lib::browser::{default_profile_path, Browser};
#[cfg(not(target_os = "ios"))]
use oxibrowser_lib::instance::{acquire_or_forward_for_profile_path, LaunchOutcome};
#[cfg(target_os = "macos")]
use oxibrowser_lib::platform;
#[cfg(not(target_os = "ios"))]
use oxibrowser_lib::ui::BrowserUI;

#[cfg(target_os = "macos")]
fn setup_macos_app() {
    platform::init_platform();
    platform::macos::setup_application_menu();
}

#[cfg(not(target_os = "macos"))]
fn setup_macos_app() {}

#[cfg(target_os = "ios")]
fn main() {
    println!("OxiBrowser iOS - build with Xcode or cargo-xcode");
}

#[cfg(windows)]
fn check_webview2() {
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, SW_SHOWNORMAL,
    };

    if wry::webview_version().is_ok_and(|v| !v.trim().is_empty() && v != "0.0.0.0") {
        return;
    }
    // Only open the fixed Microsoft URL after the user explicitly agrees.
    unsafe {
        let choice = MessageBoxW(
            None,
            w!("OxiBrowser için Microsoft Edge WebView2 Runtime gerekiyor.\n\nMicrosoft’un indirme sayfası açılsın mı? Evergreen Runtime kurulumundan sonra OxiBrowser’ı yeniden açın."),
            w!("OxiBrowser · WebView2 bulunamadı"),
            MB_ICONWARNING | MB_YESNO | MB_DEFBUTTON2,
        );
        if choice == IDYES {
            ShellExecuteW(
                None,
                w!("open"),
                w!("https://developer.microsoft.com/microsoft-edge/webview2/#download-section"),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }
    std::process::exit(1);
}

#[cfg(not(target_os = "ios"))]
fn main() {
    let startup_origin = std::time::Instant::now();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    log::info!("OxiBrowser {} başlatılıyor...", env!("CARGO_PKG_VERSION"));
    log::info!(
        "Rust alt sürüm (MSRV): {}",
        option_env!("CARGO_PKG_RUST_VERSION").unwrap_or("bilinmiyor")
    );

    #[cfg(windows)]
    check_webview2();

    let startup_url = std::env::args()
        .nth(1)
        .filter(|arg| !arg.trim().is_empty())
        .map(|arg| oxibrowser_lib::net::normalize_url(&arg));

    let profile_path = default_profile_path();
    let instance_lock =
        match acquire_or_forward_for_profile_path(&profile_path, startup_url.as_deref()) {
            Ok(LaunchOutcome::Primary(lock)) => lock,
            Ok(LaunchOutcome::Forwarded) => {
                log::info!("İstek aynı profilde çalışan OxiBrowser örneğine yönlendirildi.");
                return;
            }
            Err(err) => {
                log::error!("Tek-yazıcı profil kilidi alınamadı: {err}");
                eprintln!("OxiBrowser hatası: {err}");
                std::process::exit(1);
            }
        };

    setup_macos_app();

    let mut browser = Browser::new();
    browser.startup_metrics.set_origin(startup_origin);

    browser.restore_session_or_welcome(startup_url.as_deref());

    if browser.tabs.is_empty() {
        browser.new_tab("");
    }

    log::info!("UI başlatılıyor...");

    let mut browser_ui = BrowserUI::new(browser);
    browser_ui.set_instance_mailbox(instance_lock.mailbox_dir().to_path_buf());
    match browser_ui.run() {
        Ok(()) => {
            log::info!("OxiBrowser kapatıldı.");
        }
        Err(e) => {
            log::error!("UI hatası: {}", e);
            eprintln!("OxiBrowser hatası: {}", e);
        }
    }
    drop(browser_ui);
    drop(instance_lock);
}
