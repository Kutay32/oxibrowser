//! Faz 9 — Sık kullanılan siteler uyumluluk, izin, indirme riski ve regresyon test paketi.

use oxibrowser_lib::browser::{Browser, DownloadItem, DownloadState, NavigationTarget, ProfileStore};
use oxibrowser_lib::cookies::{is_essential_cookie, is_tracker_cookie, should_purge_cookie, CookiePolicyMode};
use oxibrowser_lib::shield::{NavigationDecision, PrivacyShield};
use oxibrowser_lib::site_security::{
    assess_download_risk, normalize_permission_origin, webview2_freshness_note, DownloadRiskLevel,
    PermissionDecision, PermissionKind,
};
use oxibrowser_lib::tracker_guard::is_tracker_request_url;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempProfile {
    dir: PathBuf,
}

impl TempProfile {
    fn new(label: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-site-compat-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self { dir }
    }

    fn browser(&self) -> Browser {
        let store = ProfileStore::load_from_path(self.dir.join("profile.json"));
        Browser::with_profile(store)
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn top_10_sites_and_companion_cdns_have_zero_shield_false_positives() {
    let mut shield = PrivacyShield::new();
    let urls = [
        "https://tr.wikipedia.org/wiki/Rust_(programlama_dili)",
        "https://upload.wikimedia.org/wikipedia/commons/thumb/d/d5/Rust_programming_language_black_logo.svg/240px-Rust_programming_language_black_logo.svg.png",
        "https://1.1.1.1/help",
        "https://cloudflare-dns.com/dns-query",
        "https://cdnjs.cloudflare.com/ajax/libs/highlight.js/11.9.0/highlight.min.js",
        "https://www.google.com/",
        "https://accounts.google.com/ServiceLogin",
        "https://www.youtube.com/watch?v=jNQXAC9IVRw",
        "https://rr1---sn-4g5e6ns7.googlevideo.com/videoplayback",
        "https://i.ytimg.com/vi/jNQXAC9IVRw/hqdefault.jpg",
        "https://github.com/",
        "https://github.githubassets.com/assets/app.js",
        "https://raw.githubusercontent.com/Kutay32/oxibrowser/master/README.md",
        "https://stackoverflow.com/questions",
        "https://cdn.sstatic.net/Sites/stackoverflow/Img/favicon.ico",
        "https://developer.mozilla.org/en-US/docs/Web/JavaScript",
        "https://www.reddit.com/",
        "https://www.twitch.tv/",
    ];
    for url in urls {
        assert_eq!(
            shield.evaluate_navigation(1, url),
            NavigationDecision::Allow,
            "site yanlış engellendi: {url}"
        );
    }
}

#[test]
fn tracker_guard_and_cookie_rules_protect_top_sites_while_blocking_trackers() {
    // Kritik site istekleri korunur
    assert!(!is_tracker_request_url(
        "https://www.youtube.com/youtubei/v1/player",
        Some("www.youtube.com")
    ));
    assert!(!is_tracker_request_url(
        "https://www.google.com/search?q=oxibrowser",
        Some("www.google.com")
    ));
    assert!(!is_tracker_request_url(
        "https://tr.wikipedia.org/w/api.php",
        Some("tr.wikipedia.org")
    ));
    assert!(!is_tracker_request_url(
        "https://1.1.1.1/cdn-cgi/trace",
        Some("1.1.1.1")
    ));

    // Bilinen izleyiciler engellenir
    assert!(is_tracker_request_url(
        "https://www.youtube.com/api/stats/ads?ns=yt",
        Some("www.youtube.com")
    ));
    assert!(is_tracker_request_url(
        "https://www.google-analytics.com/g/collect",
        Some("github.com")
    ));
    assert!(is_tracker_request_url(
        "https://stats.g.doubleclick.net/r/collect",
        Some("stackoverflow.com")
    ));

    // Zorunlu çerezler korunur, izleyici çerezler silinir
    assert!(is_essential_cookie("YSC", ".youtube.com"));
    assert!(is_essential_cookie("WMF-Last-Access", "tr.wikipedia.org"));
    assert!(is_essential_cookie("cf_clearance", ".cloudflare.com"));
    assert!(is_essential_cookie("SAPISID", ".google.com"));
    assert!(is_tracker_cookie("_ga_12345", ".github.com"));
    assert!(should_purge_cookie(
        "_fbp",
        ".reddit.com",
        Some("www.reddit.com"),
        CookiePolicyMode::StandardBlockTrackers,
        &[]
    ));
    assert!(!should_purge_cookie(
        "_gateway_session",
        ".github.com",
        Some("github.com"),
        CookiePolicyMode::StandardBlockTrackers,
        &[]
    ));
}

#[test]
fn site_permissions_routes_persist_and_escape_xss() {
    let tmp = TempProfile::new("perms");
    let mut browser = tmp.browser();
    browser.new_tab("about:permissions");

    let _ = browser.plan_navigation(
        "about:set-perm?origin=https%3A%2F%2Fexample.com&kind=camera&decision=block",
    );
    let perms = browser
        .profile
        .data
        .settings
        .site_permissions
        .get("https://example.com")
        .expect("saved permission");
    assert_eq!(perms.get(PermissionKind::Camera), PermissionDecision::Block);

    // Kötü şema ve XSS girişimleri reddedilir
    assert_eq!(normalize_permission_origin("javascript:alert(1)"), None);
    let _ = browser.plan_navigation(
        "about:set-perm?origin=%3Cscript%3Ealert(1)%3C%2Fscript%3E&kind=camera&decision=allow",
    );
    if let NavigationTarget::Html { html, .. } = browser.plan_navigation("about:permissions") {
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("https://example.com"));
    } else {
        panic!("about:permissions HTML dönmeli");
    }

    // Varsayılana sıfırlama kaydı kaldırır
    let _ = browser.plan_navigation("about:reset-perm?origin=https%3A%2F%2Fexample.com");
    assert!(!browser
        .profile
        .data
        .settings
        .site_permissions
        .contains_key("https://example.com"));
}

#[test]
fn downloads_and_security_pages_surface_risk_badges_and_webview2_note() {
    let tmp = TempProfile::new("dl-sec");
    let mut browser = tmp.browser();
    browser.profile.data.downloads.push(DownloadItem {
        url: "https://example.com/fatura.pdf.exe".to_string(),
        path: Some(PathBuf::from("C:\\Downloads\\fatura.pdf.exe")),
        state: DownloadState::Completed,
        started_at: 1,
        finished_at: Some(2),
    });
    assert_eq!(
        assess_download_risk("https://example.com/fatura.pdf.exe", "fatura.pdf.exe").level,
        DownloadRiskLevel::High
    );
    if let NavigationTarget::Html { html, .. } = browser.plan_navigation("about:downloads") {
        assert!(html.contains("Yüksek Risk"));
        assert!(html.contains("çift uzantı"));
    } else {
        panic!("about:downloads HTML dönmeli");
    }

    assert!(webview2_freshness_note(Some("136.0.3240.50")).contains("güncel kanal"));
    if let NavigationTarget::Html { html, .. } = browser.plan_navigation("about:security") {
        assert!(html.contains("WebView2 Runtime güncelliği"));
        assert!(html.contains("about:permissions"));
    } else {
        panic!("about:security HTML dönmeli");
    }

    if let NavigationTarget::Html { html, .. } = browser.plan_navigation("about:performance") {
        assert!(html.contains("Açılış ve Bellek Gözlemi"));
        assert!(html.contains("bench_startup_memory.ps1"));
    } else {
        panic!("about:performance HTML dönmeli");
    }
}
