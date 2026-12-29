//! Yerleşik uBlock Origin Lite (MV3) uzantı yöneticisi ve hafif kozmetik reklam gizleyici.
//!
//! Lisans izolasyonu: uBlock Origin Lite (`GPL-3.0`) OxiBrowser deposuna/ikilisine
//! gömülmez; çalışma zamanında resmi GitHub sürümünden kullanıcı profiline indirilir
//! ve WebView2'nin bağımsız `AddBrowserExtension` arayüzüyle yüklenir.

use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const UBOL_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/uBlockOrigin/uBOL-home/releases/latest";
pub const ALLOWED_UBOL_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
pub const MAX_ZIP_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_UNPACKED_FILES: usize = 3000;
pub const MAX_UNPACKED_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
pub const UBOL_DIR_NAME: &str = "ublock-origin-lite";
pub const UBOL_META_FILE: &str = "ubol-meta.json";

static STAGING_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UbolMetadata {
    pub version: String,
    pub sha256: String,
    pub installed_at: u64,
    pub source_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UbolStatus {
    Installed(UbolMetadata),
    Installing,
    NotInstalled,
    Error(String),
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Yalnızca HTTPS ve resmi GitHub / release CDN alan adlarına izin verir.
pub fn is_allowed_ubol_url(raw_url: &str) -> bool {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host_lc = host.trim_end_matches('.').to_ascii_lowercase();
    ALLOWED_UBOL_HOSTS.iter().any(|allowed| *allowed == host_lc)
}

/// GitHub Release JSON yanıtından `.edge.zip` (yedek: `.chromium.zip`) paketini seçer.
pub fn select_ubol_release_asset(release_json: &serde_json::Value) -> Option<(String, String)> {
    let tag = release_json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let assets = release_json.get("assets")?.as_array()?;

    for suffix in [".edge.zip", ".chromium.zip"] {
        for asset in assets {
            let Some(name) = asset.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            if !name.ends_with(suffix) {
                continue;
            }
            let Some(dl_url) = asset.get("browser_download_url").and_then(|v| v.as_str()) else {
                continue;
            };
            if is_allowed_ubol_url(dl_url) {
                let label = if tag.is_empty() {
                    name.to_string()
                } else {
                    tag
                };
                return Some((label, dl_url.to_string()));
            }
        }
    }
    None
}

fn read_mv3_manifest_version(dir: &Path) -> Result<String, String> {
    let manifest_path = dir.join("manifest.json");
    let raw = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("manifest.json okunamadı: {e}"))?;
    let json: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("manifest.json JSON hatası: {e}"))?;
    let mv = json
        .get("manifest_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if mv != 3 {
        return Err(format!("Yalnızca Manifest V3 desteklenir (bulunan: {mv})"));
    }
    let version = json
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("bilinmiyor")
        .to_string();
    Ok(version)
}

fn find_manifest_root(staging_dir: &Path) -> Result<PathBuf, String> {
    if staging_dir.join("manifest.json").is_file() {
        return Ok(staging_dir.to_path_buf());
    }
    let mut subdirs = Vec::new();
    for entry in std::fs::read_dir(staging_dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let p = entry.path();
        if p.is_dir() {
            subdirs.push(p);
        }
    }
    if subdirs.len() == 1 && subdirs[0].join("manifest.json").is_file() {
        return Ok(subdirs.remove(0));
    }
    Err("Arşiv içinde geçerli manifest.json bulunamadı".to_string())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if file_type.is_symlink() {
            continue;
        }
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if file_type.is_file() {
            std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

struct StagingCleanup(PathBuf);
impl Drop for StagingCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Zip-Slip, sembolik bağlantı ve zip-bomb korumalı uBlock Origin Lite arşiv çıkarıcı.
/// Başarı durumunda `manifest.json` içindeki `version` değerini döndürür.
pub fn extract_ubol_zip_safely(zip_bytes: &[u8], dest_dir: &Path) -> Result<String, String> {
    if zip_bytes.len() > MAX_ZIP_BYTES {
        return Err(format!(
            "Arşiv boyutu üst sınırı aştı ({} > {} bayt)",
            zip_bytes.len(),
            MAX_ZIP_BYTES
        ));
    }

    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("ZIP arşivi açılamadı: {e}"))?;
    if archive.len() > MAX_UNPACKED_FILES {
        return Err(format!(
            "Arşiv dosya sayısı üst sınırı aştı ({} > {})",
            archive.len(),
            MAX_UNPACKED_FILES
        ));
    }

    let parent = dest_dir
        .parent()
        .ok_or_else(|| "Hedef uzantı dizininin üst dizini bulunamadı".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| format!("Uzantı dizini oluşturulamadı: {e}"))?;

    let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    let staging = parent.join(format!(".ubol-staging-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("Geçici dizin oluşturulamadı: {e}"))?;
    let _cleanup = StagingCleanup(staging.clone());

    let mut total_written: u64 = 0;

    for i in 0..archive.len() {
        let file = archive
            .by_index(i)
            .map_err(|e| format!("Arşiv öğesi okunamadı: {e}"))?;

        if let Some(mode) = file.unix_mode() {
            if (mode & 0o170000) == 0o120000 {
                return Err("Arşivde izin verilmeyen sembolik bağlantı saptandı".to_string());
            }
        }

        let Some(rel_path) = file.enclosed_name() else {
            return Err(format!("Güvensiz arşiv yolu reddedildi: {}", file.name()));
        };
        let out_path = staging.join(rel_path);

        if file.is_dir() {
            std::fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
            continue;
        }

        if let Some(p) = out_path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }

        let remaining = MAX_UNPACKED_TOTAL_BYTES.saturating_sub(total_written);
        let mut bounded = file.take(remaining.saturating_add(1));
        let mut out_file = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
        let written = std::io::copy(&mut bounded, &mut out_file).map_err(|e| e.to_string())?;
        total_written = total_written.saturating_add(written);
        if total_written > MAX_UNPACKED_TOTAL_BYTES {
            return Err("Açılmış arşiv toplam boyut üst sınırını aştı (zip-bomb koruması)".to_string());
        }
    }

    let manifest_root = find_manifest_root(&staging)?;
    let version = read_mv3_manifest_version(&manifest_root)?;

    let backup = parent.join(format!(".ubol-old-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&backup);
    if dest_dir.exists() {
        std::fs::rename(dest_dir, &backup)
            .map_err(|e| format!("Mevcut uzantı dizini taşınamadı: {e}"))?;
    }

    let place_res = if manifest_root == staging {
        std::fs::rename(&staging, dest_dir).map_err(|e| e.to_string())
    } else {
        std::fs::rename(&manifest_root, dest_dir).map_err(|e| e.to_string())
    };

    if let Err(err) = place_res {
        if backup.exists() && !dest_dir.exists() {
            let _ = std::fs::rename(&backup, dest_dir);
        }
        return Err(format!("Uzantı dizini yerleştirilemedi: {err}"));
    }

    let _ = std::fs::remove_dir_all(&backup);
    Ok(version)
}

fn read_metadata_or_synthesize(dir: &Path) -> Option<UbolMetadata> {
    let version = read_mv3_manifest_version(dir).ok()?;
    let meta_path = dir.join(UBOL_META_FILE);
    if let Ok(raw) = std::fs::read_to_string(&meta_path) {
        if let Ok(meta) = serde_json::from_str::<UbolMetadata>(&raw) {
            return Some(meta);
        }
    }
    Some(UbolMetadata {
        version,
        sha256: String::new(),
        installed_at: 0,
        source_url: String::new(),
    })
}

/// Profil dizininde veya taşınabilir exe dizininde kurulu uBlock Origin Lite'ı bulur.
pub fn detect_installed_ubol(profile_dir: &Path) -> Option<(PathBuf, UbolMetadata)> {
    let mut candidates = vec![profile_dir.join("extensions").join(UBOL_DIR_NAME)];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join("extensions").join(UBOL_DIR_NAME));
        }
    }

    for dir in candidates {
        if dir.join("manifest.json").is_file() {
            if let Some(meta) = read_metadata_or_synthesize(&dir) {
                return Some((dir, meta));
            }
        }
    }
    None
}

/// WebView2 `with_extensions_path` için temiz `extensions-active/` dizinini senkronize eder.
/// `wry 0.55.1` klasördeki her girdiyi `AddBrowserExtension`'a ilettiği için gevşek dosyalar
/// her zaman temizlenir.
pub fn sync_active_extensions_dir(profile_dir: &Path, enabled: bool) -> Option<PathBuf> {
    let active_root = profile_dir.join("extensions-active");
    let active_ubol = active_root.join(UBOL_DIR_NAME);

    if active_root.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&active_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }

    if !enabled {
        let _ = std::fs::remove_dir_all(&active_ubol);
        return None;
    }

    let (src_dir, src_meta) = detect_installed_ubol(profile_dir)?;
    let needs_copy = match read_metadata_or_synthesize(&active_ubol) {
        Some(active_meta) => active_meta.version != src_meta.version,
        None => true,
    };

    if needs_copy {
        let _ = std::fs::remove_dir_all(&active_ubol);
        if std::fs::create_dir_all(&active_root).is_err() {
            return None;
        }
        if copy_dir_recursive(&src_dir, &active_ubol).is_err() {
            let _ = std::fs::remove_dir_all(&active_ubol);
            return None;
        }
    }

    if active_ubol.join("manifest.json").is_file() {
        Some(active_root)
    } else {
        None
    }
}

fn append_bounded(bytes: &mut Vec<u8>, chunk: &[u8], limit: usize) -> Result<(), String> {
    if chunk.len() > limit.saturating_sub(bytes.len()) {
        return Err("İndirilen veri boyut sınırını aşıyor".into());
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

async fn read_bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    if response.content_length().is_some_and(|len| len > limit as u64) {
        return Err("İndirilen veri boyut sınırını aşıyor".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| format!("Veri okunamadı: {e}"))? {
        append_bounded(&mut bytes, &chunk, limit)?;
    }
    Ok(bytes)
}

/// Resmi GitHub sürümünden uBlock Origin Lite'ı indirir, doğrular ve profile kurar.
pub fn install_or_update_ubol(profile_dir: &Path) -> Result<UbolMetadata, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Tokio runtime oluşturulamadı: {e}"))?;

    let (download_url, zip_bytes) = rt.block_on(async {
        let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("Çok fazla yönlendirme");
            }
            let url_str = attempt.url().as_str();
            if is_allowed_ubol_url(url_str) {
                attempt.follow()
            } else {
                attempt.error("İzin verilmeyen yönlendirme hedefi")
            }
        });

        let client = reqwest::Client::builder()
            .user_agent(concat!("OxiBrowser/", env!("CARGO_PKG_VERSION"), " (Rust)"))
            .min_tls_version(reqwest::tls::Version::TLS_1_2)
            .redirect(redirect_policy)
            .timeout(std::time::Duration::from_secs(45))
            .build()
            .map_err(|e| format!("İstemci oluşturulamadı: {e}"))?;

        let release_resp = client
            .get(UBOL_LATEST_RELEASE_API)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| format!("GitHub sürüm bilgisi alınamadı: {e}"))?;
        if !release_resp.status().is_success() {
            return Err(format!("GitHub API HTTP {}", release_resp.status()));
        }

        let release_bytes = read_bounded(release_resp, 2 * 1024 * 1024).await?;
        let release_json: serde_json::Value = serde_json::from_slice(&release_bytes)
            .map_err(|e| format!("GitHub sürüm JSON hatası: {e}"))?;
        let (_tag, dl_url) = select_ubol_release_asset(&release_json)
            .ok_or_else(|| "Uygun uBlock Origin Lite MV3 paketi bulunamadı".to_string())?;

        let zip_resp = client
            .get(&dl_url)
            .send()
            .await
            .map_err(|e| format!("uBlock Origin Lite indirilemedi: {e}"))?;
        if !zip_resp.status().is_success() {
            return Err(format!("İndirme HTTP {}", zip_resp.status()));
        }
        let bytes = read_bounded(zip_resp, MAX_ZIP_BYTES).await?;
        Ok::<(String, Vec<u8>), String>((dl_url, bytes))
    })?;

    let sha256 = crate::crypto::sha256_hex(&zip_bytes);
    let dest_dir = profile_dir.join("extensions").join(UBOL_DIR_NAME);
    let version = extract_ubol_zip_safely(&zip_bytes, &dest_dir)?;

    let meta = UbolMetadata {
        version,
        sha256,
        installed_at: now_secs(),
        source_url: download_url,
    };
    let meta_json = serde_json::to_vec_pretty(&meta)
        .map_err(|e| format!("Metadata serileştirilemedi: {e}"))?;
    crate::crypto::write_file_atomic(&dest_dir.join(UBOL_META_FILE), &meta_json, false)?;
    let _ = sync_active_extensions_dir(profile_dir, true);
    Ok(meta)
}

/// Standart üçüncü parti reklam yuvalarını gizleyen hafif kozmetik CSS enjeksiyonu.
/// Video oynatıcılarına veya yapay zeka sohbet uygulamalarına dokunmaz; yalnızca `http:`/`https:`
/// sayfalarında çalışır.
pub fn cosmetic_adblock_script() -> &'static str {
    r#"(function () {
  if (location.protocol !== 'http:' && location.protocol !== 'https:') return;
  if (document.querySelector('style[data-oxibrowser-adblock]')) return;
  var style = document.createElement('style');
  style.setAttribute('data-oxibrowser-adblock', '1');
  style.textContent = [
    'ins.adsbygoogle',
    '[id^="google_ads_iframe"]',
    'iframe[src*="doubleclick.net"]',
    'iframe[src*="googlesyndication.com"]',
    'iframe[src*="adnxs.com"]',
    '.taboola-container',
    '#taboola-below-article-thumbnails',
    '.OUTBRAIN'
  ].join(',') + '{display:none!important;}';
  (document.head || document.documentElement).appendChild(style);
})();"#
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn chunks_without_content_length_cannot_cross_limit() {
        let mut buf = Vec::new();
        append_bounded(&mut buf, b"abc", 5).unwrap();
        append_bounded(&mut buf, b"de", 5).unwrap();
        assert!(append_bounded(&mut buf, b"f", 5).is_err());
        assert_eq!(buf, b"abcde");
    }

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(name: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(1);
            let dir = std::env::temp_dir().join(format!(
                "oxibrowser-adblock-{name}-{}-{}",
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

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();
            for (name, content) in entries {
                writer.start_file(*name, opts).unwrap();
                writer.write_all(content).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn allowed_ubol_url_enforces_https_and_github_allowlist() {
        assert!(is_allowed_ubol_url(UBOL_LATEST_RELEASE_API));
        assert!(is_allowed_ubol_url(
            "https://github.com/uBlockOrigin/uBOL-home/releases/download/1/uBOLite.edge.zip"
        ));
        assert!(is_allowed_ubol_url(
            "https://objects.githubusercontent.com/some/path.zip"
        ));
        assert!(is_allowed_ubol_url(
            "https://release-assets.githubusercontent.com/some/path.zip"
        ));
        assert!(!is_allowed_ubol_url("http://github.com/uBlockOrigin/uBOL-home"));
        assert!(!is_allowed_ubol_url("https://evil.com/uBOLite.edge.zip"));
        assert!(!is_allowed_ubol_url("https://github.com.evil.com/a.zip"));
        assert!(!is_allowed_ubol_url("https://user@github.com/a.zip"));
        assert!(!is_allowed_ubol_url("https://github.com/\r\nbad"));
    }

    #[test]
    fn select_ubol_release_asset_prefers_edge_zip() {
        let json = serde_json::json!({
            "tag_name": "2026.1223.54",
            "assets": [
                {
                    "name": "uBOLite_2026.1223.54.chromium.zip",
                    "browser_download_url": "https://github.com/uBlockOrigin/uBOL-home/releases/download/2026.1223.54/uBOLite_2026.1223.54.chromium.zip"
                },
                {
                    "name": "uBOLite_2026.1223.54.edge.zip",
                    "browser_download_url": "https://github.com/uBlockOrigin/uBOL-home/releases/download/2026.1223.54/uBOLite_2026.1223.54.edge.zip"
                }
            ]
        });
        let (tag, url) = select_ubol_release_asset(&json).expect("edge.zip seçilmeli");
        assert_eq!(tag, "2026.1223.54");
        assert!(url.ends_with(".edge.zip"));
    }

    #[test]
    fn extract_ubol_zip_safely_valid_mv3_and_blocks_zip_slip_and_non_mv3() {
        let g = TempDirGuard::new("zip-extract");
        let dest = g.0.join("extensions").join(UBOL_DIR_NAME);

        // Geçerli MV3 arşivi (wrapper klasörlü)
        let valid_zip = build_zip(&[
            ("uBOLite/manifest.json", br#"{"manifest_version":3,"version":"2026.1.1"}"#),
            ("uBOLite/rules.json", br#"[]"#),
        ]);
        let ver = extract_ubol_zip_safely(&valid_zip, &dest).expect("geçerli MV3 çıkmalı");
        assert_eq!(ver, "2026.1.1");
        assert!(dest.join("manifest.json").is_file());

        // Zip-Slip engeli
        let slip_zip = build_zip(&[
            ("../escape.txt", b"pwned"),
            ("manifest.json", br#"{"manifest_version":3,"version":"1.0"}"#),
        ]);
        let dest_slip = g.0.join("extensions").join("slip");
        assert!(extract_ubol_zip_safely(&slip_zip, &dest_slip).is_err());
        assert!(!g.0.join("extensions").join("escape.txt").exists());

        // Manifest V2 reddi
        let mv2_zip = build_zip(&[("manifest.json", br#"{"manifest_version":2,"version":"1.0"}"#)]);
        let dest_mv2 = g.0.join("extensions").join("mv2");
        assert!(extract_ubol_zip_safely(&mv2_zip, &dest_mv2).is_err());
    }

    #[test]
    fn sync_active_extensions_dir_toggles_cleanly_and_cleans_loose_files() {
        let g = TempDirGuard::new("sync-active");
        let ext_dir = g.0.join("extensions").join(UBOL_DIR_NAME);
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(
            ext_dir.join("manifest.json"),
            r#"{"manifest_version":3,"version":"2026.12.25"}"#,
        )
        .unwrap();

        let active_root = g.0.join("extensions-active");
        std::fs::create_dir_all(&active_root).unwrap();
        let loose_file = active_root.join("stray.txt");
        std::fs::write(&loose_file, b"junk").unwrap();

        let synced = sync_active_extensions_dir(&g.0, true).expect("active dir dönmeli");
        assert_eq!(synced, active_root);
        assert!(!loose_file.exists());
        assert!(active_root.join(UBOL_DIR_NAME).join("manifest.json").is_file());

        assert!(sync_active_extensions_dir(&g.0, false).is_none());
        assert!(!active_root.join(UBOL_DIR_NAME).exists());
    }
}
