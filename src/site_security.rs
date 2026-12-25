//! Site izinleri, indirme risk değerlendirmesi ve salt-okunur WebView2 Runtime sürüm kontrolü.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionKind {
    Camera,
    Microphone,
    Notifications,
    Geolocation,
}

impl PermissionKind {
    pub const ALL: [Self; 4] = [
        Self::Camera,
        Self::Microphone,
        Self::Notifications,
        Self::Geolocation,
    ];

    pub fn key(&self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Notifications => "notifications",
            Self::Geolocation => "geolocation",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "camera" => Some(Self::Camera),
            "microphone" => Some(Self::Microphone),
            "notifications" => Some(Self::Notifications),
            "geolocation" => Some(Self::Geolocation),
            _ => None,
        }
    }

    pub fn label_tr(&self) -> &'static str {
        match self {
            Self::Camera => "Kamera",
            Self::Microphone => "Mikrofon",
            Self::Notifications => "Bildirimler",
            Self::Geolocation => "Konum",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PermissionDecision {
    #[default]
    Ask,
    Allow,
    Block,
}

#[cfg(windows)]
pub fn install_permission_handler(
    view: &wry::WebView,
    browser: std::sync::Weak<std::sync::Mutex<crate::browser::Browser>>,
    private: bool,
) -> windows::core::Result<()> {
    use webview2_com::{Microsoft::Web::WebView2::Win32::*, PermissionRequestedEventHandler};
    use windows::core::{Interface, PWSTR};
    use wry::WebViewExtWindows;
    let mut token = 0;
    // WebView2 owns the callback and invokes it on the UI thread. Release the
    // browser lock before calling COM again to permit reentrant messages.
    unsafe {
        view.webview().add_PermissionRequested(&PermissionRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()); };
            let mut raw = COREWEBVIEW2_PERMISSION_KIND::default();
            args.PermissionKind(&mut raw)?;
            let kind = match raw {
                COREWEBVIEW2_PERMISSION_KIND_CAMERA => PermissionKind::Camera,
                COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => PermissionKind::Microphone,
                COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => PermissionKind::Notifications,
                COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => PermissionKind::Geolocation,
                _ => return Ok(()),
            };
            let mut uri = PWSTR::null();
            args.Uri(&mut uri)?;
            let url = webview2_com::take_pwstr(uri);
            let decision = browser.upgrade().and_then(|b| b.try_lock().ok()
                .map(|b| b.permission_for_request(&url, kind, private))).unwrap_or(PermissionDecision::Block);
            if let Ok(options) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                options.SetSavesInProfile(false)?;
            }
            let state = match decision {
                PermissionDecision::Allow => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                PermissionDecision::Block => COREWEBVIEW2_PERMISSION_STATE_DENY,
                PermissionDecision::Ask => COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
            };
            args.SetState(state)
        })), &mut token)
    }
}

impl PermissionDecision {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Allow => "allow",
            Self::Block => "block",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "ask" => Some(Self::Ask),
            "allow" => Some(Self::Allow),
            "block" => Some(Self::Block),
            _ => None,
        }
    }

    pub fn label_tr(&self) -> &'static str {
        match self {
            Self::Ask => "Sor",
            Self::Allow => "İzin Ver",
            Self::Block => "Engelle",
        }
    }

    pub fn badge_class(&self) -> &'static str {
        match self {
            Self::Ask => "badge-warn",
            Self::Allow => "badge-ok",
            Self::Block => "badge-err",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SitePermissions {
    #[serde(default)]
    pub camera: PermissionDecision,
    #[serde(default)]
    pub microphone: PermissionDecision,
    #[serde(default)]
    pub notifications: PermissionDecision,
    #[serde(default)]
    pub geolocation: PermissionDecision,
}

impl SitePermissions {
    pub fn get(&self, kind: PermissionKind) -> PermissionDecision {
        match kind {
            PermissionKind::Camera => self.camera,
            PermissionKind::Microphone => self.microphone,
            PermissionKind::Notifications => self.notifications,
            PermissionKind::Geolocation => self.geolocation,
        }
    }

    pub fn set(&mut self, kind: PermissionKind, decision: PermissionDecision) {
        match kind {
            PermissionKind::Camera => self.camera = decision,
            PermissionKind::Microphone => self.microphone = decision,
            PermissionKind::Notifications => self.notifications = decision,
            PermissionKind::Geolocation => self.geolocation = decision,
        }
    }

    pub fn is_all_default(&self) -> bool {
        self.camera == PermissionDecision::Ask
            && self.microphone == PermissionDecision::Ask
            && self.notifications == PermissionDecision::Ask
            && self.geolocation == PermissionDecision::Ask
    }
}

/// `http`/`https` URL veya çıplak alan adından güvenli, normalize edilmiş origin çıkarır.
/// Tehlikeli şemaları (`javascript:`, `file:`, `data:`), kontrol karakterlerini ve boş girdiyi reddeder.
pub fn normalize_permission_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 255 {
        return None;
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else if trimmed.contains(':') && !trimmed.starts_with('[') {
        // Bilinmeyen şema (`javascript:...`, `data:...`, `file:...`) reddedilir.
        if !trimmed
            .split_once(':')
            .map(|(_, port)| !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(false)
        {
            return None;
        }
        format!("https://{trimmed}")
    } else {
        format!("https://{trimmed}")
    };
    let parsed = url::Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || host.contains('<') || host.contains('>') {
        return None;
    }
    match parsed.port() {
        Some(port) => Some(format!("{}://{}:{}", parsed.scheme(), host, port)),
        None => Some(format!("{}://{}", parsed.scheme(), host)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadRiskLevel {
    Safe,
    Warning,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadRiskAssessment {
    pub level: DownloadRiskLevel,
    pub label_tr: &'static str,
    pub badge_class: &'static str,
    pub reason: &'static str,
}

const HIGH_RISK_EXTS: &[&str] = &[
    "bat", "cmd", "ps1", "vbs", "vbe", "jse", "hta", "scr", "pif", "com", "reg", "wsf",
];
const EXEC_WARNING_EXTS: &[&str] = &["exe", "msi", "msix", "jar", "dll", "js", "apk", "dmg", "sh"];
const DECOY_EXTS: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "jpg", "jpeg", "png", "txt", "zip", "mp4",
    "mp3",
];

fn extension_lower(name: &str) -> Option<String> {
    Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
}

fn has_double_decoy_extension(name: &str) -> bool {
    let parts: Vec<String> = name
        .rsplit('.')
        .take(3)
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if parts.len() < 3 {
        return false;
    }
    let last = parts[0].as_str();
    let prev = parts[1].as_str();
    (HIGH_RISK_EXTS.contains(&last) || EXEC_WARNING_EXTS.contains(&last))
        && DECOY_EXTS.contains(&prev)
}

/// İndirilen dosyanın uzantı ve taşıma güvenliğini değerlendirir.
pub fn assess_download_risk(url: &str, file_name: &str) -> DownloadRiskAssessment {
    let url_lower = url.trim().to_ascii_lowercase();
    let is_plain_http = url_lower.starts_with("http://")
        && !url_lower.starts_with("http://localhost")
        && !url_lower.starts_with("http://127.0.0.1");

    if has_double_decoy_extension(file_name) {
        return DownloadRiskAssessment {
            level: DownloadRiskLevel::High,
            label_tr: "Yüksek Risk",
            badge_class: "badge-err",
            reason: "Gizli çift uzantı tespit edildi (ör. belge görünümlü çalıştırılabilir dosya).",
        };
    }

    if let Some(ext) = extension_lower(file_name) {
        if HIGH_RISK_EXTS.contains(&ext.as_str()) {
            return DownloadRiskAssessment {
                level: DownloadRiskLevel::High,
                label_tr: "Yüksek Risk",
                badge_class: "badge-err",
                reason: "Betik veya sistem komutu dosyası; yalnızca güvendiğiniz kaynaklardan açın.",
            };
        }
        if EXEC_WARNING_EXTS.contains(&ext.as_str()) {
            return DownloadRiskAssessment {
                level: if is_plain_http {
                    DownloadRiskLevel::High
                } else {
                    DownloadRiskLevel::Warning
                },
                label_tr: if is_plain_http {
                    "Yüksek Risk"
                } else {
                    "Dikkat"
                },
                badge_class: if is_plain_http {
                    "badge-err"
                } else {
                    "badge-warn"
                },
                reason: if is_plain_http {
                    "Şifresiz HTTP üzerinden indirilen çalıştırılabilir dosya."
                } else {
                    "Çalıştırılabilir dosya; açmadan önce kaynağını ve imzasını doğrulayın."
                },
            };
        }
    }

    if is_plain_http {
        return DownloadRiskAssessment {
            level: DownloadRiskLevel::Warning,
            label_tr: "HTTP Uyarısı",
            badge_class: "badge-warn",
            reason: "Şifresiz HTTP bağlantısı üzerinden indirildi.",
        };
    }

    DownloadRiskAssessment {
        level: DownloadRiskLevel::Safe,
        label_tr: "Güvenli",
        badge_class: "badge-ok",
        reason: "HTTPS ve zararsız uzantı profili.",
    }
}

/// Windows kayıt defterinden kurulu WebView2 Evergreen Runtime sürümünü salt-okunur okur.
/// Kayıt defterine hiçbir zaman yazmaz.
pub fn detect_webview2_runtime_version() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        const KEYS: &[&str] = &[
            r"HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
            r"HKLM\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
            r"HKCU\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        ];
        for key in KEYS {
            let output = std::process::Command::new("reg")
                .args(["query", key, "/v", "pv"])
                .output()
                .ok()?;
            if !output.status.success() {
                continue;
            }
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 3 && parts[0].eq_ignore_ascii_case("pv") {
                    let ver = parts[2].trim();
                    if !ver.is_empty() && ver != "0.0.0.0" {
                        return Some(ver.to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn webview2_freshness_note(version: Option<&str>) -> String {
    let Some(ver) = version else {
        return "WebView2 sürümü tespit edilemedi (Windows dışı ortam veya sistem sorgusu kapalı).".to_string();
    };
    let major = ver
        .split('.')
        .next()
        .and_then(|m| m.parse::<u32>().ok())
        .unwrap_or(0);
    if major >= 130 {
        format!("WebView2 Evergreen v{ver} (güncel kanal — Microsoft Edge Update ile otomatik güncellenir).")
    } else if major > 0 {
        format!("WebView2 v{ver} — güvenlik yamaları için Microsoft Edge WebView2 Runtime güncellemesi önerilir.")
    } else {
        format!("WebView2 v{ver} (sürüm biçimi ayrıştırılamadı).")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_permission_origin_accepts_http_https_and_rejects_unsafe() {
        assert_eq!(
            normalize_permission_origin("https://Example.COM/path?a=1"),
            Some("https://example.com".to_string())
        );
        assert_eq!(
            normalize_permission_origin("github.com"),
            Some("https://github.com".to_string())
        );
        assert_eq!(
            normalize_permission_origin("http://localhost:8080/app"),
            Some("http://localhost:8080".to_string())
        );
        for bad in [
            "",
            "javascript:alert(1)",
            "file:///C:/Windows/win.ini",
            "data:text/html,hi",
            "https://evil.com/\nheader",
            "https://a b.com",
        ] {
            assert_eq!(normalize_permission_origin(bad), None, "rejected {bad:?}");
        }
    }

    #[test]
    fn download_risk_assessment_flags_executables_double_exts_and_http() {
        assert_eq!(
            assess_download_risk("https://example.com/report.pdf", "report.pdf").level,
            DownloadRiskLevel::Safe
        );
        assert_eq!(
            assess_download_risk("https://example.com/setup.exe", "setup.exe").level,
            DownloadRiskLevel::Warning
        );
        assert_eq!(
            assess_download_risk("http://example.com/setup.exe", "setup.exe").level,
            DownloadRiskLevel::High
        );
        assert_eq!(
            assess_download_risk("https://example.com/fatura.pdf.exe", "fatura.pdf.exe").level,
            DownloadRiskLevel::High
        );
        assert_eq!(
            assess_download_risk("https://example.com/run.ps1", "run.ps1").level,
            DownloadRiskLevel::High
        );
        assert_eq!(
            assess_download_risk("http://example.com/notes.txt", "notes.txt").level,
            DownloadRiskLevel::Warning
        );
        assert_eq!(
            assess_download_risk("http://localhost:8080/notes.txt", "notes.txt").level,
            DownloadRiskLevel::Safe
        );
    }

    #[test]
    fn webview2_freshness_note_classifies_major_version() {
        assert!(webview2_freshness_note(Some("135.0.3179.54")).contains("güncel kanal"));
        assert!(webview2_freshness_note(Some("118.0.2088.76")).contains("güncellemesi önerilir"));
        assert!(webview2_freshness_note(None).contains("tespit edilemedi"));
    }

    #[test]
    fn site_permissions_default_and_mutation_roundtrip() {
        let mut perms = SitePermissions::default();
        assert!(perms.is_all_default());
        perms.set(PermissionKind::Camera, PermissionDecision::Block);
        assert_eq!(perms.get(PermissionKind::Camera), PermissionDecision::Block);
        assert!(!perms.is_all_default());
    }
}
