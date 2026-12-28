//! Güvenli DNS (DNS-over-HTTPS / Cloudflare 1.1.1.1) sağlayıcıları ve WebView2 yapılandırması.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Desteklenen Güvenli DNS (DoH) sağlayıcıları. Varsayılan: Cloudflare `1.1.1.1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DnsProvider {
    /// İşletim sistemi varsayılan DNS ayarları.
    System,
    /// Cloudflare 1.1.1.1 hızlı ve gizlilik odaklı DoH (varsayılan).
    #[default]
    Cloudflare,
    /// Cloudflare 1.1.1.2 kötü amaçlı yazılım engelleyen DoH.
    CloudflareMalware,
    /// Cloudflare 1.1.1.3 aile koruması DoH.
    CloudflareFamily,
    /// Google Public DNS DoH.
    Google,
    /// Quad9 güvenlik odaklı DoH.
    Quad9,
}

impl DnsProvider {
    pub const ALL: [Self; 6] = [
        Self::Cloudflare,
        Self::CloudflareMalware,
        Self::CloudflareFamily,
        Self::Google,
        Self::Quad9,
        Self::System,
    ];

    pub fn key(&self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Cloudflare => "cloudflare",
            Self::CloudflareMalware => "cloudflare-malware",
            Self::CloudflareFamily => "cloudflare-family",
            Self::Google => "google",
            Self::Quad9 => "quad9",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "system" => Some(Self::System),
            "cloudflare" | "1.1.1.1" => Some(Self::Cloudflare),
            "cloudflare-malware" | "1.1.1.2" => Some(Self::CloudflareMalware),
            "cloudflare-family" | "1.1.1.3" => Some(Self::CloudflareFamily),
            "google" | "8.8.8.8" => Some(Self::Google),
            "quad9" | "9.9.9.9" => Some(Self::Quad9),
            _ => None,
        }
    }

    pub fn label_tr(&self) -> &'static str {
        match self {
            Self::System => "Sistem DNS",
            Self::Cloudflare => "Cloudflare 1.1.1.1",
            Self::CloudflareMalware => "Cloudflare Güvenlik (1.1.1.2)",
            Self::CloudflareFamily => "Cloudflare Aile (1.1.1.3)",
            Self::Google => "Google DNS (8.8.8.8)",
            Self::Quad9 => "Quad9 (9.9.9.9)",
        }
    }

    pub fn short_badge_tr(&self) -> &'static str {
        match self {
            Self::System => "Sistem DNS",
            Self::Cloudflare => "1.1.1.1 DoH",
            Self::CloudflareMalware => "1.1.1.2 DoH",
            Self::CloudflareFamily => "1.1.1.3 DoH",
            Self::Google => "8.8.8.8 DoH",
            Self::Quad9 => "9.9.9.9 DoH",
        }
    }

    pub fn description_tr(&self) -> &'static str {
        match self {
            Self::System => "İşletim sisteminin tanımlı DNS sunucularını kullanır.",
            Self::Cloudflare => "Hızlı ve şifreli DNS-over-HTTPS (kayıt tutmama odaklı).",
            Self::CloudflareMalware => "Cloudflare DoH + zararlı yazılım/phishing engelleme.",
            Self::CloudflareFamily => "Cloudflare DoH + zararlı ve yetişkin içerik engelleme.",
            Self::Google => "Google Public DNS üzerinden şifreli DNS-over-HTTPS.",
            Self::Quad9 => "Quad9 tehdit istihbaratı destekli şifreli DNS-over-HTTPS.",
        }
    }

    pub fn doh_template(&self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::Cloudflare => Some("https://cloudflare-dns.com/dns-query"),
            Self::CloudflareMalware => Some("https://security.cloudflare-dns.com/dns-query"),
            Self::CloudflareFamily => Some("https://family.cloudflare-dns.com/dns-query"),
            Self::Google => Some("https://dns.google/dns-query"),
            Self::Quad9 => Some("https://dns.quad9.net/dns-query"),
        }
    }

    pub fn server_ips(&self) -> &'static str {
        match self {
            Self::System => "İşletim sistemi varsayılanı",
            Self::Cloudflare => "1.1.1.1 / 1.0.0.1",
            Self::CloudflareMalware => "1.1.1.2 / 1.0.0.2",
            Self::CloudflareFamily => "1.1.1.3 / 1.0.0.3",
            Self::Google => "8.8.8.8 / 8.8.4.4",
            Self::Quad9 => "9.9.9.9 / 149.112.112.112",
        }
    }
}

/// Chromium `--force-fieldtrial-params` değeri için güvenli percent-encoding.
/// `:`, `/`, `.`, `%`, `?`, `&`, `=`, `,` ve boşluk karakterlerini kodlar.
pub fn encode_doh_field_trial_param(template: &str) -> String {
    let mut out = String::with_capacity(template.len() * 2);
    for byte in template.bytes() {
        let needs_encode = matches!(
            byte,
            b':' | b'/' | b'.' | b'%' | b'?' | b'&' | b'=' | b',' | b' ' | b'<' | b'>' | b'"'
        ) || byte < 0x20
            || byte >= 0x7f;
        if needs_encode {
            out.push_str(&format!("%{byte:02X}"));
        } else {
            out.push(byte as char);
        }
    }
    out
}

/// Seçilen DNS-over-HTTPS yapılandırmasını WebView2 profilinin `EBWebView\Local State`
/// dosyasına atomik olarak yazar (mevcut diğer tüm JSON anahtarlarını korur).
pub fn apply_doh_to_webview_local_state(
    webview_data_dir: &Path,
    provider: DnsProvider,
) -> Result<PathBuf, String> {
    let eb_dir = webview_data_dir.join("EBWebView");
    let local_state_path = eb_dir.join("Local State");
    let (desired_mode, desired_templates) = match provider.doh_template() {
        Some(template) => ("secure", template),
        None => ("automatic", ""),
    };

    let mut root = match std::fs::read_to_string(&local_state_path) {
        Ok(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(serde_json::Value::Object(map)) => {
                if let Some(doh) = map.get("dns_over_https").and_then(|v| v.as_object()) {
                    if doh.get("mode").and_then(|v| v.as_str()) == Some(desired_mode)
                        && doh.get("templates").and_then(|v| v.as_str()) == Some(desired_templates)
                    {
                        return Ok(local_state_path);
                    }
                }
                map
            }
            _ => serde_json::Map::new(),
        },
        Err(_) => serde_json::Map::new(),
    };

    std::fs::create_dir_all(&eb_dir)
        .map_err(|e| format!("WebView2 Local State dizini oluşturulamadı: {e}"))?;

    let mut doh_obj = root
        .get("dns_over_https")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    doh_obj.insert("mode".to_string(), serde_json::json!(desired_mode));
    doh_obj.insert(
        "templates".to_string(),
        serde_json::json!(desired_templates),
    );
    root.insert("dns_over_https".to_string(), serde_json::Value::Object(doh_obj));

    let bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
        .map_err(|e| format!("Local State JSON serileştirilemedi: {e}"))?;
    crate::crypto::write_file_atomic(&local_state_path, &bytes, false)?;
    Ok(local_state_path)
}

/// DoH uç noktasını `Accept: application/dns-json` ile canlı doğrular (`example.com` A kaydı).
pub fn verify_doh_endpoint_sync(provider: DnsProvider) -> Result<Vec<String>, String> {
    let template = provider
        .doh_template()
        .ok_or_else(|| "Sistem DNS seçili; DoH uç noktası yok.".to_string())?;
    let query_url = format!("{template}?name=example.com&type=A");

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Tokio runtime oluşturulamadı: {e}"))?;

    rt.block_on(async {
        let client = reqwest::Client::builder()
            .user_agent(concat!("OxiBrowser/", env!("CARGO_PKG_VERSION"), " (Rust)"))
            .min_tls_version(reqwest::tls::Version::TLS_1_2)
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|e| format!("DoH istemcisi oluşturulamadı: {e}"))?;

        let resp = client
            .get(&query_url)
            .header("Accept", "application/dns-json")
            .send()
            .await
            .map_err(|e| format!("DoH isteği başarısız: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("DoH HTTP hata durumu: {}", resp.status()));
        }

        let resp_bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("DoH yanıtı okunamadı: {e}"))?;
        let json: serde_json::Value = serde_json::from_slice(&resp_bytes)
            .map_err(|e| format!("DoH JSON ayrıştırılamadı: {e}"))?;

        let ips: Vec<String> = json
            .get("Answer")
            .and_then(|a| a.as_array())
            .map(|arr| {
                arr.iter()
                    .filter(|entry| entry.get("type").and_then(|t| t.as_u64()) == Some(1))
                    .filter_map(|entry| entry.get("data").and_then(|d| d.as_str()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        if ips.is_empty() {
            return Err("DoH yanıtında A kaydı bulunamadı.".to_string());
        }
        Ok(ips)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(name: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(1);
            let dir = std::env::temp_dir().join(format!(
                "oxibrowser-dns-{name}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn dns_provider_keys_templates_and_default_is_cloudflare() {
        assert_eq!(DnsProvider::default(), DnsProvider::Cloudflare);
        assert_eq!(
            DnsProvider::Cloudflare.doh_template(),
            Some("https://cloudflare-dns.com/dns-query")
        );
        assert_eq!(DnsProvider::System.doh_template(), None);

        for provider in DnsProvider::ALL {
            assert_eq!(DnsProvider::from_key(provider.key()), Some(provider));
            assert!(!provider.label_tr().is_empty());
            assert!(!provider.short_badge_tr().is_empty());
        }

        assert_eq!(
            encode_doh_field_trial_param("https://cloudflare-dns.com/dns-query"),
            "https%3A%2F%2Fcloudflare-dns%2Ecom%2Fdns-query"
        );
    }

    #[test]
    fn apply_doh_to_webview_local_state_creates_and_preserves_existing_keys() {
        let g = TempDirGuard::new("local-state");
        let eb_dir = g.0.join("EBWebView");
        std::fs::create_dir_all(&eb_dir).unwrap();
        let state_path = eb_dir.join("Local State");
        std::fs::write(
            &state_path,
            r#"{"profile":{"existing_flag":true},"custom":"keep-me"}"#,
        )
        .unwrap();

        let written =
            apply_doh_to_webview_local_state(&g.0, DnsProvider::Cloudflare).expect("yazılmalı");
        assert_eq!(written, state_path);

        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(parsed["custom"], "keep-me");
        assert_eq!(parsed["profile"]["existing_flag"], true);
        assert_eq!(parsed["dns_over_https"]["mode"], "secure");
        assert_eq!(
            parsed["dns_over_https"]["templates"],
            "https://cloudflare-dns.com/dns-query"
        );

        apply_doh_to_webview_local_state(&g.0, DnsProvider::System).expect("system yazılmalı");
        let parsed_sys: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(parsed_sys["custom"], "keep-me");
        assert_eq!(parsed_sys["dns_over_https"]["mode"], "automatic");
        assert_eq!(parsed_sys["dns_over_https"]["templates"], "");
    }

    #[test]
    fn apply_doh_to_webview_local_state_skips_write_when_unchanged() {
        let g = TempDirGuard::new("local-state-noop");
        let eb_dir = g.0.join("EBWebView");
        std::fs::create_dir_all(&eb_dir).unwrap();
        let state_path = eb_dir.join("Local State");
        let compact = r#"{"custom":1,"dns_over_https":{"mode":"secure","templates":"https://cloudflare-dns.com/dns-query"}}"#;
        std::fs::write(&state_path, compact).unwrap();

        apply_doh_to_webview_local_state(&g.0, DnsProvider::Cloudflare).expect("noop");
        assert_eq!(std::fs::read_to_string(&state_path).unwrap(), compact);
    }

    #[test]
    #[ignore = "Canlı ağ erişimi gerektirir"]
    fn live_cloudflare_doh_resolves_example_com() {
        let ips = verify_doh_endpoint_sync(DnsProvider::Cloudflare)
            .expect("Cloudflare DoH example.com A kaydını döndürmeli");
        println!("Cloudflare DoH example.com IPs: {ips:?}");
        assert!(!ips.is_empty());
    }
}
