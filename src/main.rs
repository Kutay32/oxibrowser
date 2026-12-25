#![cfg_attr(target_os = "ios", allow(unused_imports))]

//! OxiBrowser - Rust shell + native WebView web tarayıcısı
//!
//! # Mimarisi
//! - Browser shell: `winit` + `softbuffer` + `tiny-skia`
//! - Page engine: `wry` / native WebView (`WKWebView` / `WebView2` / `WebKitGTK`)
//! - Security: `crypto` (`AES-256-GCM`, `SHA-256`, `PBKDF2-HMAC-SHA256`, Windows DPAPI)
//! - Profile persistence: JSON state (`profile.json`, `vault.key`)

#[cfg(not(target_os = "ios"))]
use oxibrowser_lib::browser::Browser;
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

#[cfg(not(target_os = "ios"))]
fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    log::info!("OxiBrowser {} başlatılıyor...", env!("CARGO_PKG_VERSION"));
    log::info!(
        "Rust alt sürüm (MSRV): {}",
        option_env!("CARGO_PKG_RUST_VERSION").unwrap_or("bilinmiyor")
    );

    setup_macos_app();

    let mut browser = Browser::new();

    let args: Vec<String> = std::env::args().collect();
    let startup_url = args.get(1).map(|url| {
        log::info!("URL yükleniyor: {}", url);
        url.as_str()
    });
    browser.restore_session_or_welcome(startup_url);

    if browser.tabs.is_empty() {
        browser.new_tab("");
    }

    log::info!("UI başlatılıyor...");

    let mut browser_ui = BrowserUI::new(browser);
    match browser_ui.run() {
        Ok(()) => {
            log::info!("OxiBrowser kapatıldı.");
        }
        Err(e) => {
            log::error!("UI hatası: {}", e);
            eprintln!("OxiBrowser hatası: {}", e);
        }
    }
}
