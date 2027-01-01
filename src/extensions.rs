//! Chrome Web Store (CRX2/CRX3) uzantı indirici, güvenli arşiv çıkarıcı ve
//! WebView2 `extensions-active/` senkronizasyon yöneticisi.
//!
//! Microsoft Edge WebView2, Chrome Web Store'un `clients2.google.com` güncelleme
//! adresini `https://permanently-removed.invalid/` olarak değiştirir ve doğrudan
//! `.crx` kurulumunu keser (`Download interrupted`). Bu modül o indirme isteğindeki
//! 32 karakterlik uzantı kimliğini ayıklar, resmi CRX3 paketini HTTPS allowlist
//! altında indirir, `Cr24` başlığını doğrulayıp çıkarır ve WebView2'nin
//! `AddBrowserExtension` API'sine uygun unpacked klasör olarak hazırlar.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const ALLOWED_CWS_HOSTS: &[&str] = &[
    "clients2.google.com",
    "clients2.googleusercontent.com",
];
pub const MAX_CRX_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_UNPACKED_FILES: usize = 3000;
pub const MAX_UNPACKED_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
pub const CWS_DIR_PREFIX: &str = "cws-";
pub const CWS_META_FILE: &str = "cws-meta.json";
const MAX_LOCALES_FILE_BYTES: u64 = 512 * 1024;
const MAX_CWS_META_BYTES: u64 = 64 * 1024;

static STAGING_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CwsExtensionMetadata {
    pub id: String,
    pub name: String,
    pub version: String,
    pub sha256: String,
    pub installed_at: u64,
    pub source_url: String,
    #[serde(default)]
    pub public_key_b64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledExtension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
    pub source_url: String,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Chrome uzantı kimliğinin tam 32 karakter ve yalnızca `a..=p` olduğunu doğrular.
pub fn is_valid_extension_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// Yalnızca HTTPS ve resmi Google CRX CDN alan adlarına izin verir (SSRF koruması).
pub fn is_allowed_cws_download_url(raw_url: &str) -> bool {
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
    ALLOWED_CWS_HOSTS.iter().any(|allowed| *allowed == host_lc)
}

fn extract_id_from_x_param(x_value: &str) -> Option<String> {
    for part in x_value.split('&') {
        if let Some(id_val) = part.strip_prefix("id=") {
            let candidate = id_val.trim().to_ascii_lowercase();
            if is_valid_extension_id(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// WebView2'nin başlattığı Chrome Web Store CRX indirme URL'sinden uzantı kimliğini ayıklar.
/// Hem Edge'in maskelediği `permanently-removed.invalid` adresini hem de doğrudan
/// `clients2.google.com` / `clients2.googleusercontent.com` adreslerini yakalar.
pub fn extract_cws_extension_id_from_download_url(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    let host = parsed.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    let path_lc = parsed.path().to_ascii_lowercase();

    let is_edge_scrubbed = host == "permanently-removed.invalid"
        && parsed.query_pairs().any(|(k, v)| {
            let k_lc = k.to_ascii_lowercase();
            let v_lc = v.to_ascii_lowercase();
            (k_lc == "prod" && v_lc == "chromiumcrx")
                || (k_lc == "acceptformat" && v_lc.contains("crx"))
        });

    let is_clients2_update = host == "clients2.google.com"
        && path_lc.starts_with("/service/update2/crx");

    if is_edge_scrubbed || is_clients2_update {
        for (k, v) in parsed.query_pairs() {
            if k.eq_ignore_ascii_case("x") {
                if let Some(id) = extract_id_from_x_param(&v) {
                    return Some(id);
                }
            }
            if k.eq_ignore_ascii_case("id") {
                let candidate = v.trim().to_ascii_lowercase();
                if is_valid_extension_id(&candidate) {
                    return Some(candidate);
                }
            }
        }
        return None;
    }

    if host == "clients2.googleusercontent.com" && path_lc.starts_with("/crx/blobs/") {
        if let Some(last) = parsed.path_segments().and_then(|mut s| s.next_back()) {
            let last_lc = last.to_ascii_lowercase();
            if last_lc.ends_with(".crx") {
                let stem = last_lc.trim_end_matches(".crx");
                let candidate = stem.split('_').next().unwrap_or(stem);
                if is_valid_extension_id(candidate) {
                    return Some(candidate.to_string());
                }
            }
        }
    }

    None
}

/// Mağaza IPC'sinde kimliği yalnızca WebView'in bildirdiği ürün adresinden al.
pub fn store_listing_id(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw).ok()?;
    if url.scheme() != "https" || url.host_str() != Some("chromewebstore.google.com")
        || url.port().is_some() || !url.username().is_empty() || url.password().is_some()
    {
        return None;
    }
    let path = url.path().strip_prefix("/detail/")?.trim_end_matches('/');
    let id = path.rsplit('/').next()?;
    is_valid_extension_id(id).then(|| id.to_owned())
}

/// Kullanıcının `about:extensions` kutusuna yapıştırdığı doğrudan kimlikten,
/// Chrome Web Store mağaza bağlantısından veya CRX indirme bağlantısından kimliği çözer.
pub fn extract_cws_extension_id_from_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }

    let bare = trimmed.to_ascii_lowercase();
    if is_valid_extension_id(&bare) {
        return Some(bare);
    }

    if let Some(id) = extract_cws_extension_id_from_download_url(trimmed) {
        return Some(id);
    }

    let parsed = url::Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    let is_cws_page = (host == "chromewebstore.google.com" && parsed.path().starts_with("/detail/"))
        || (host == "chrome.google.com" && parsed.path().starts_with("/webstore/detail/"));
    if !is_cws_page {
        return None;
    }

    for seg in parsed.path_segments()? {
        let cand = seg.trim().to_ascii_lowercase();
        if is_valid_extension_id(&cand) {
            return Some(cand);
        }
    }
    None
}

/// Geçerli uzantı kimliği için resmi Google CRX3 indirme adresini oluşturur.
pub fn build_cws_crx_download_url(ext_id: &str) -> Option<String> {
    let id = ext_id.trim().to_ascii_lowercase();
    if !is_valid_extension_id(&id) {
        return None;
    }
    Some(format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&os=win&arch=x64&prod=chromiumcrx&prodchannel=unknown&prodversion=131.0.0.0&acceptformat=crx2,crx3&x=id%3D{id}%26installsource%3Dondemand%26uc"
    ))
}

/// Yönetilen uzantı dizin yolundan (örn. `.../extensions/cws-<id>`) uzantı kimliğini okur.
pub fn managed_extension_id_from_path(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let id = name.strip_prefix(CWS_DIR_PREFIX)?;
    if is_valid_extension_id(id) {
        Some(id.to_string())
    } else {
        None
    }
}

/// CRX2 veya CRX3 başlığını doğrulayıp gömülü ZIP dilimini döndürür.
/// Ham ZIP (`PK\x03\x04`) verisi gelirse doğrudan olduğu gibi kabul eder.
pub fn strip_crx_header_to_zip(bytes: &[u8]) -> Result<&[u8], String> {
    if bytes.len() > MAX_CRX_BYTES {
        return Err(format!(
            "Uzantı paketi boyut sınırını aştı ({} > {} bayt)",
            bytes.len(),
            MAX_CRX_BYTES
        ));
    }
    if bytes.len() < 4 {
        return Err("Uzantı paketi çok kısa veya bozuk".to_string());
    }

    if &bytes[0..4] == b"PK\x03\x04" || &bytes[0..4] == b"PK\x05\x06" {
        return Ok(bytes);
    }

    if &bytes[0..4] != b"Cr24" {
        return Err("Geçersiz CRX başlığı (Cr24 bekleniyordu)".to_string());
    }
    if bytes.len() < 12 {
        return Err("Eksik CRX başlığı".to_string());
    }

    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let zip_offset: usize = match version {
        3 => {
            let header_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            12usize
                .checked_add(header_len)
                .ok_or_else(|| "CRX3 başlık uzunluğu taşma yaptı".to_string())?
        }
        2 => {
            if bytes.len() < 16 {
                return Err("Eksik CRX2 başlığı".to_string());
            }
            let pubkey_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
            let sig_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
            16usize
                .checked_add(pubkey_len)
                .and_then(|v| v.checked_add(sig_len))
                .ok_or_else(|| "CRX2 başlık uzunluğu taşma yaptı".to_string())?
        }
        other => return Err(format!("Desteklenmeyen CRX sürümü: {other}")),
    };

    if zip_offset >= bytes.len() {
        return Err("CRX başlık uzunluğu dosya boyutunu aşıyor".to_string());
    }
    let payload = &bytes[zip_offset..];
    if payload.len() < 4 || (&payload[0..4] != b"PK\x03\x04" && &payload[0..4] != b"PK\x05\x06") {
        return Err("CRX içinde geçerli ZIP verisi bulunamadı".to_string());
    }
    Ok(payload)
}

fn read_locale_message(dir: &Path, locale: &str, key: &str) -> Option<String> {
    if locale.is_empty()
        || locale.contains(['/', '\\', '\0'])
        || locale == "."
        || locale == ".."
    {
        return None;
    }
    let path = dir.join("_locales").join(locale).join("messages.json");
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_LOCALES_FILE_BYTES {
        return None;
    }
    let raw = std::fs::read_to_string(&path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let obj = json.as_object()?;
    for (k, v) in obj {
        if k.eq_ignore_ascii_case(key) {
            let msg = v.get("message").and_then(|m| m.as_str())?.trim();
            if !msg.is_empty() {
                return Some(msg.chars().take(120).collect());
            }
        }
    }
    None
}

fn resolve_manifest_name(dir: &Path, manifest: &serde_json::Value, fallback_name: &str) -> String {
    let raw_name = manifest
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if raw_name.is_empty() {
        return fallback_name.to_string();
    }

    if let Some(key) = raw_name
        .strip_prefix("__MSG_")
        .and_then(|s| s.strip_suffix("__"))
    {
        let mut candidates = vec!["tr".to_string()];
        if let Some(def) = manifest.get("default_locale").and_then(|v| v.as_str()) {
            let d = def.trim();
            if !d.is_empty() && d != "tr" {
                candidates.push(d.to_string());
            }
        }
        if !candidates.iter().any(|c| c == "en") {
            candidates.push("en".to_string());
        }
        for locale in candidates {
            if let Some(msg) = read_locale_message(dir, &locale, key) {
                return msg;
            }
        }
        return fallback_name.to_string();
    }

    raw_name.chars().take(120).collect()
}

fn read_extension_manifest(dir: &Path, fallback_name: &str) -> Result<(String, String), String> {
    let manifest_path = dir.join("manifest.json");
    let raw = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("manifest.json okunamadı: {e}"))?;
    let json: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("manifest.json JSON hatası: {e}"))?;
    let (tier, _warnings, blockers) =
        crate::extension_compat::inspect_manifest_compatibility(&json);
    if tier == crate::extension_compat::CompatTier::Incompatible {
        let reason = if blockers.is_empty() {
            "Uzantı manifesti WebView2 ile uyumsuz.".to_string()
        } else {
            blockers.join(" ")
        };
        return Err(reason);
    }
    let name = resolve_manifest_name(dir, &json, fallback_name);
    let version = json
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("bilinmiyor")
        .chars()
        .take(40)
        .collect();
    Ok((name, version))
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
    Err("Uzantı arşivi içinde geçerli manifest.json bulunamadı".to_string())
}

struct StagingCleanup(PathBuf);
impl Drop for StagingCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Zip-Slip, sembolik bağlantı ve zip-bomb korumalı uzantı ZIP çıkarıcı.
/// Başarı durumunda `(uzantı_adı, sürüm)` döndürür.
pub fn extract_extension_zip_safely(
    zip_bytes: &[u8],
    dest_dir: &Path,
    fallback_name: &str,
) -> Result<(String, String), String> {
    if zip_bytes.len() > MAX_CRX_BYTES {
        return Err(format!(
            "Arşiv boyutu üst sınırı aştı ({} > {} bayt)",
            zip_bytes.len(),
            MAX_CRX_BYTES
        ));
    }

    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("Uzantı ZIP arşivi açılamadı: {e}"))?;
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
    let staging = parent.join(format!(".cws-staging-{}-{seq}", std::process::id()));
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
            return Err(
                "Açılmış uzantı toplam boyut üst sınırını aştı (zip-bomb koruması)".to_string(),
            );
        }
    }

    let manifest_root = find_manifest_root(&staging)?;
    let (name, version) = read_extension_manifest(&manifest_root, fallback_name)?;

    let backup = parent.join(format!(".cws-old-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&backup);
    if dest_dir.exists() {
        std::fs::rename(dest_dir, &backup)
            .map_err(|e| format!("Mevcut uzantı dizini taşınamadı: {e}"))?;
    }

    let place_res = std::fs::rename(&manifest_root, dest_dir).map_err(|e| e.to_string());
    if let Err(err) = place_res {
        if backup.exists() && !dest_dir.exists() {
            let _ = std::fs::rename(&backup, dest_dir);
        }
        return Err(format!("Uzantı dizini yerleştirilemedi: {err}"));
    }

    let _ = std::fs::remove_dir_all(&backup);
    Ok((name, version))
}

/// İndirilmiş CRX baytlarını profilin `extensions/cws-<id>/` klasörüne güvenli biçimde kurar.
pub fn install_cws_extension_from_bytes(
    profile_dir: &Path,
    ext_id: &str,
    crx_bytes: &[u8],
    source_url: &str,
) -> Result<InstalledExtension, String> {
    let id = ext_id.trim().to_ascii_lowercase();
    if !is_valid_extension_id(&id) {
        return Err("Geçersiz Chrome uzantı kimliği".to_string());
    }
    let zip_bytes = strip_crx_header_to_zip(crx_bytes)?;
    let sha256 = crate::crypto::sha256_hex(crx_bytes);
    let dest_dir = profile_dir
        .join("extensions")
        .join(format!("{CWS_DIR_PREFIX}{id}"));
    let (name, version) = extract_extension_zip_safely(zip_bytes, &dest_dir, &id)?;

    let public_key_b64 =
        crate::extension_compat::extract_verified_crx_public_key_b64(crx_bytes, &id);
    let meta = CwsExtensionMetadata {
        id: id.clone(),
        name: name.clone(),
        version: version.clone(),
        sha256,
        installed_at: now_secs(),
        source_url: source_url.to_string(),
        public_key_b64,
    };
    let meta_json = serde_json::to_vec_pretty(&meta)
        .map_err(|e| format!("Uzantı metadata serileştirilemedi: {e}"))?;
    crate::crypto::write_file_atomic(&dest_dir.join(CWS_META_FILE), &meta_json, false)?;

    Ok(InstalledExtension {
        id,
        name,
        version,
        dir: dest_dir,
        source_url: source_url.to_string(),
    })
}

/// Resmi Google `clients2.google.com` uç noktasından CRX3 indirip profil dizinine kurar.
pub fn install_cws_extension(profile_dir: &Path, ext_id: &str) -> Result<InstalledExtension, String> {
    let id = ext_id.trim().to_ascii_lowercase();
    let dl_url = build_cws_crx_download_url(&id)
        .ok_or_else(|| "Geçersiz Chrome uzantı kimliği".to_string())?;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("Tokio runtime oluşturulamadı: {e}"))?;

    let crx_bytes = rt.block_on(async {
        let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 5 {
                return attempt.error("Çok fazla yönlendirme");
            }
            if is_allowed_cws_download_url(attempt.url().as_str()) {
                attempt.follow()
            } else {
                attempt.error("İzin verilmeyen yönlendirme hedefi")
            }
        });

        let client = reqwest::Client::builder()
            .user_agent(concat!("OxiBrowser/", env!("CARGO_PKG_VERSION"), " (Rust)"))
            .min_tls_version(reqwest::tls::Version::TLS_1_2)
            .redirect(redirect_policy)
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| format!("İstemci oluşturulamadı: {e}"))?;

        let mut resp = client
            .get(&dl_url)
            .send()
            .await
            .map_err(|e| format!("Uzantı indirilemedi: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Uzantı indirme HTTP {}", resp.status()));
        }
        if let Some(len) = resp.content_length() {
            if len > MAX_CRX_BYTES as u64 {
                return Err("Uzantı paketi boyut sınırını aşıyor".to_string());
            }
        }

        let mut out = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Uzantı verisi okunamadı: {e}"))?
        {
            if out.len().saturating_add(chunk.len()) > MAX_CRX_BYTES {
                return Err("Uzantı paketi boyut sınırını aşıyor".to_string());
            }
            out.extend_from_slice(&chunk);
        }
        Ok::<Vec<u8>, String>(out)
    })?;

    install_cws_extension_from_bytes(profile_dir, &id, &crx_bytes, &dl_url)
}

pub fn active_folder_name_for_item(path: &Path) -> Option<String> {
    if let Some(id) = managed_extension_id_from_path(path) {
        return Some(format!("{CWS_DIR_PREFIX}{id}"));
    }
    let canon = path.to_string_lossy();
    let hash = crate::crypto::sha256_hex(canon.as_bytes());
    let prefix: String = hash.chars().take(12).collect();
    Some(format!("user-{prefix}"))
}

fn read_cws_public_key_b64(ext_dir: &Path) -> Option<String> {
    if managed_extension_id_from_path(ext_dir).is_none() {
        return None;
    }
    let meta_path = ext_dir.join(CWS_META_FILE);
    let meta_fs = std::fs::symlink_metadata(&meta_path).ok()?;
    if meta_fs.file_type().is_symlink() || !meta_fs.is_file() || meta_fs.len() > MAX_CWS_META_BYTES
    {
        return None;
    }
    let bytes = std::fs::read(meta_path).ok()?;
    let meta: CwsExtensionMetadata = serde_json::from_slice(&bytes).ok()?;
    meta.public_key_b64
}

/// Hem uBlock Origin Lite hem kullanıcı uzantıları için `extensions-active/` dizinini senkronize eder.
/// WebView2'ye yüklenecek en az bir etkin uzantı varsa `Some(extensions_active_dir)` döndürür.
pub fn sync_all_active_extensions(
    profile_dir: &Path,
    ubol_enabled: bool,
    items: &[crate::browser::ExtensionItem],
) -> Option<PathBuf> {
    let ubol_active = crate::adblock::sync_active_extensions_dir(profile_dir, ubol_enabled);
    let active_root = profile_dir.join("extensions-active");
    let mut keep_dirs: HashSet<String> = HashSet::new();
    if ubol_active.is_some() {
        keep_dirs.insert(crate::adblock::UBOL_DIR_NAME.to_string());
    }

    for item in items {
        if !item.enabled {
            continue;
        }
        if !item.path.join("manifest.json").is_file() {
            continue;
        }
        let Some(active_name) = active_folder_name_for_item(&item.path) else {
            continue;
        };
        if active_name == crate::adblock::UBOL_DIR_NAME || keep_dirs.contains(&active_name) {
            continue;
        }
        let dst = active_root.join(&active_name);
        let key_b64 = read_cws_public_key_b64(&item.path);
        match crate::extension_compat::compile_extension_to_active_dir(
            &item.path,
            &dst,
            key_b64.as_deref(),
        ) {
            Ok(_) => {
                if dst.join("manifest.json").is_file() {
                    keep_dirs.insert(active_name);
                }
            }
            Err(err) => {
                log::warn!("Uzantı uyumluluk derleme hatası ({active_name}): {err}");
            }
        }
    }

    if active_root.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&active_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_file() {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                let name = entry.file_name().to_string_lossy().to_string();
                if ft.is_dir() && !keep_dirs.contains(&name) {
                    let _ = std::fs::remove_dir_all(&path);
                }
            }
        }
    }

    if keep_dirs.is_empty() {
        None
    } else {
        Some(active_root)
    }
}

/// Yönetilen (`profile_dir/extensions/cws-<id>`) uzantı klasörünü güvenli şekilde siler.
/// Kullanıcı tarafından dışarıdan eklenmiş rastgele klasörlere dokunmaz.
pub fn remove_managed_extension_dir(profile_dir: &Path, path: &Path) -> bool {
    let Some(id) = managed_extension_id_from_path(path) else {
        return false;
    };
    let expected = profile_dir
        .join("extensions")
        .join(format!("{CWS_DIR_PREFIX}{id}"));
    if path != expected {
        return false;
    }
    let _ = std::fs::remove_dir_all(&expected);
    let _ = std::fs::remove_dir_all(
        profile_dir
            .join("extensions-active")
            .join(format!("{CWS_DIR_PREFIX}{id}")),
    );
    true
}

const MAX_EXT_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_EXT_ICON_BYTES: u64 = crate::favicon_cache::MAX_FAVICON_BYTES as u64;
const PREFERRED_ICON_SIZES: &[u32] = &[32, 48, 38, 64, 128, 19, 16];

fn pick_icon_rel_path(val: &serde_json::Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let map = val.as_object()?;
    for size in PREFERRED_ICON_SIZES {
        let key = size.to_string();
        if let Some(s) = map.get(&key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    map.iter()
        .filter_map(|(k, v)| {
            let size = k.parse::<u32>().ok()?;
            let s = v.as_str()?.trim();
            (!s.is_empty()).then_some((size, s))
        })
        .min_by_key(|(size, _)| size.abs_diff(32))
        .map(|(_, s)| s.to_string())
}

fn safe_join_extension_file(ext_dir: &Path, rel: &str, limit: u64) -> Option<PathBuf> {
    let trimmed = rel.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return None;
    }
    let mut joined = ext_dir.to_path_buf();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return None;
        }
        joined.push(seg);
    }
    let meta = std::fs::symlink_metadata(&joined).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > limit {
        return None;
    }
    let canon_root = std::fs::canonicalize(ext_dir).ok()?;
    let canon_file = std::fs::canonicalize(&joined).ok()?;
    if !canon_file.starts_with(&canon_root) {
        return None;
    }
    Some(canon_file)
}

fn manifest_json(ext_dir: &Path) -> Option<serde_json::Value> {
    let path = safe_join_extension_file(ext_dir, "manifest.json", MAX_EXT_MANIFEST_BYTES)?;
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn extension_side_panel(dir: &Path) -> Option<String> {
    let json = manifest_json(dir)?;
    let page = json.pointer("/side_panel/default_path")?.as_str()?;
    let page = page.strip_prefix('/').unwrap_or(page);
    let file = page.split(['?', '#']).next()?;
    if file.contains(['%', '\\']) {
        return None;
    }
    safe_join_extension_file(dir, file, MAX_UNPACKED_TOTAL_BYTES)?;
    Some(page.to_owned())
}

pub fn extension_page(dir: &Path, options_only: bool) -> Option<String> {
    let json = manifest_json(dir)?;
    for key in [
        "/action/default_popup",
        "/browser_action/default_popup",
        "/side_panel/default_path",
        "/options_ui/page",
        "/options_page",
    ] {
        if options_only
            && matches!(
                key,
                "/action/default_popup" | "/browser_action/default_popup" | "/side_panel/default_path"
            )
        {
            continue;
        }
        let Some(page) = json.pointer(key).and_then(|v| v.as_str()) else { continue };
        let page = page.strip_prefix('/').unwrap_or(page);
        let file = page.split(['?', '#']).next()?;
        if !file.contains(['%', '\\'])
            && safe_join_extension_file(dir, file, MAX_UNPACKED_TOTAL_BYTES).is_some()
        {
            return Some(page.to_owned());
        }
    }
    None
}

pub fn extension_search_engine(dir: &Path) -> Option<(&'static str, &'static str)> {
    let json = manifest_json(dir)?;
    let url = url::Url::parse(json.pointer("/chrome_settings_overrides/search_provider/search_url")?.as_str()?).ok()?;
    if url.scheme() != "https" { return None; }
    match url.host_str()? {
        "duckduckgo.com" | "www.duckduckgo.com" => Some(("duckduckgo", "DuckDuckGo")),
        "www.google.com" => Some(("google", "Google")),
        "www.bing.com" => Some(("bing", "Bing")),
        "search.yahoo.com" => Some(("yahoo", "Yahoo")),
        _ => None,
    }
}

/// Uzantı `manifest.json` dosyasından en uygun ikon yolunu güvenli şekilde çözer.
pub fn resolve_extension_icon_path(ext_dir: &Path) -> Option<PathBuf> {
    let json = manifest_json(ext_dir)?;
    let candidates = [
        json.get("action").and_then(|a| a.get("default_icon")),
        json.get("browser_action")
            .and_then(|a| a.get("default_icon")),
        json.get("icons"),
    ];
    for candidate in candidates.into_iter().flatten() {
        if let Some(rel) = pick_icon_rel_path(candidate) {
            if let Some(path) = safe_join_extension_file(ext_dir, &rel, MAX_EXT_ICON_BYTES) {
                return Some(path);
            }
        }
    }
    None
}

/// Uzantı ikonunu güvenli biçimde okuyup `tiny_skia::Pixmap` olarak döndürür.
pub fn load_extension_icon_pixmap(ext_dir: &Path) -> Option<std::sync::Arc<tiny_skia::Pixmap>> {
    let path = resolve_extension_icon_path(ext_dir)?;
    let bytes = std::fs::read(path).ok()?;
    let pixmap = crate::favicon_cache::decode_favicon_png_or_ico(&bytes)?;
    Some(std::sync::Arc::new(pixmap))
}

/// Uzantı PNG ikonunu `about:extensions` sayfasında göstermek için `data:image/png;base64,...`
/// biçiminde döndürür. PNG imzası ve boyut sınırı zorunludur.
pub fn load_extension_icon_data_url(ext_dir: &Path) -> Option<String> {
    use base64::Engine as _;
    let path = resolve_extension_icon_path(ext_dir)?;
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 8
        || bytes.len() as u64 > MAX_EXT_ICON_BYTES
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return None;
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Some(format!("data:image/png;base64,{encoded}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn installs_safe_mv2_compiles_to_mv3_active_bundle_and_resolves_side_panel() {
        let g = TempDirGuard::new("mv2-compat");
        let id = "jghecgabfgfdldnmbfkhmffcabddioke";
        let manifest = br#"{
            "manifest_version": 2,
            "name": "Safe MV2 Tool",
            "version": "1.1.0",
            "update_url": "https://clients2.google.com/service/update2/crx",
            "browser_action": { "default_popup": "popup.html" },
            "background": { "scripts": ["bg.js"] },
            "permissions": ["storage", "<all_urls>"]
        }"#;
        let zip = build_zip(&[
            ("manifest.json", manifest),
            ("popup.html", b"<!doctype html><html><head></head><body>ok</body></html>"),
            ("bg.js", b"chrome.browserAction.setBadgeText({text:'1'});"),
        ]);
        let crx = wrap_crx3(&[0u8; 16], &zip);

        let installed =
            install_cws_extension_from_bytes(&g.0, id, &crx, "https://clients2.google.com/")
                .expect("safe MV2 subset should install");
        assert_eq!(installed.name, "Safe MV2 Tool");

        let item = crate::browser::ExtensionItem {
            name: installed.name.clone(),
            path: installed.dir.clone(),
            enabled: true,
            installed_at: 1,
        };
        let active = sync_all_active_extensions(&g.0, false, &[item])
            .expect("compiled active dir should be created");
        let compiled_dir = active.join(format!("{CWS_DIR_PREFIX}{id}"));
        let compiled_manifest: serde_json::Value = serde_json::from_slice(
            &std::fs::read(compiled_dir.join("manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(compiled_manifest["manifest_version"], 3);
        assert!(compiled_manifest.get("update_url").is_none());
        assert_eq!(
            compiled_manifest["background"]["service_worker"],
            crate::extension_compat::COMPAT_MV2_SW_FILE
        );
        assert!(compiled_dir.join(crate::extension_compat::COMPAT_STAMP_FILE).is_file());

        // Side-panel-only extension page fallback
        let sp_dir = g.0.join("sp-ext");
        std::fs::create_dir_all(&sp_dir).unwrap();
        std::fs::write(
            sp_dir.join("manifest.json"),
            br#"{"manifest_version":3,"name":"SP","version":"1.0","side_panel":{"default_path":"panel.html"}}"#,
        )
        .unwrap();
        std::fs::write(sp_dir.join("panel.html"), b"<html>panel</html>").unwrap();
        assert_eq!(extension_page(&sp_dir, false).as_deref(), Some("panel.html"));
    }

    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "oxibrowser-ext-test-{label}-{}-{}",
                std::process::id(),
                STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let buf = Vec::new();
        let mut writer = zip::ZipWriter::new(Cursor::new(buf));
        let opts = SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn wrap_crx3(header_payload: &[u8], zip: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"Cr24");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&(header_payload.len() as u32).to_le_bytes());
        out.extend_from_slice(header_payload);
        out.extend_from_slice(zip);
        out
    }

    #[test]
    fn store_install_is_bound_to_the_current_listing() {
        let id = "jhagicoeeifaamcacdeifbjacnbgbeip";
        let url = format!("https://chromewebstore.google.com/detail/duckduckgo-search/{id}?hl=tr");
        assert_eq!(store_listing_id(&url).as_deref(), Some(id));
        for bad in [
            url.replace("https:", "http:"),
            url.replace(".com/", ".com.evil/"),
            url.replace(".com/", ".com:8443/"),
            url.replace("/detail/", "/category/"),
            url.replace("?hl=tr", "/other"),
            build_cws_crx_download_url(id).unwrap(),
        ] {
            assert_eq!(store_listing_id(&bad), None);
        }
    }

    #[test]
    fn extension_toolbar_resolves_only_local_popup_and_options() {
        let dir = TempDirGuard::new("toolbar");
        std::fs::write(dir.0.join("popup.html"), "popup").unwrap();
        std::fs::write(dir.0.join("settings.html"), "settings").unwrap();
        let manifest = dir.0.join("manifest.json");
        std::fs::write(&manifest, r#"{"action":{"default_popup":"popup.html"},
            "options_ui":{"page":"settings.html"}}"#).unwrap();
        assert_eq!(extension_page(&dir.0, false).as_deref(), Some("popup.html"));
        assert_eq!(extension_page(&dir.0, true).as_deref(), Some("settings.html"));
        std::fs::write(&manifest, r#"{"action":{"default_popup":"../popup.html"},
            "options_page":"settings.html"}"#).unwrap();
        assert_eq!(extension_page(&dir.0, false).as_deref(), Some("settings.html"));
        std::fs::write(&manifest, r#"{"options_page":"https://example.org/"}"#).unwrap();
        assert_eq!(extension_page(&dir.0, true), None);
    }

    #[test]
    fn extracts_id_from_edge_scrubbed_and_google_crx_urls() {
        let real_edge_url = "https://permanently-removed.invalid/?response=redirect&os=win&arch=x64&prod=chromiumcrx&prodchannel=&prodversion=159.0.4402.78&lang=tr&acceptformat=crx3,puff&x=id%3Djghecgabfgfdldnmbfkhmffcabddioke%26installsource%3Dondemand%26uc";
        assert_eq!(
            extract_cws_extension_id_from_download_url(real_edge_url).as_deref(),
            Some("jghecgabfgfdldnmbfkhmffcabddioke")
        );

        let clients2_url = "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=131.0&acceptformat=crx3&x=id%3Djghecgabfgfdldnmbfkhmffcabddioke%26uc";
        assert_eq!(
            extract_cws_extension_id_from_download_url(clients2_url).as_deref(),
            Some("jghecgabfgfdldnmbfkhmffcabddioke")
        );

        let blob_url = "https://clients2.googleusercontent.com/crx/blobs/AVFY1MMSqQ/JGHECGABFGFDLDNMBFKHMFFCABDDIOKE_2_4_0_0.crx";
        assert_eq!(
            extract_cws_extension_id_from_download_url(blob_url).as_deref(),
            Some("jghecgabfgfdldnmbfkhmffcabddioke")
        );

        // İlgisiz indirme ve kötü niyetli host/kimlik reddedilmeli
        assert!(extract_cws_extension_id_from_download_url("https://example.com/file.crx").is_none());
        assert!(extract_cws_extension_id_from_download_url("https://permanently-removed.invalid/foo.exe").is_none());
        assert!(extract_cws_extension_id_from_download_url(
            "https://clients2.google.com/service/update2/crx?x=id%3D../../evil"
        )
        .is_none());
    }

    #[test]
    fn extracts_id_from_store_page_url_and_bare_id() {
        let id = "jghecgabfgfdldnmbfkhmffcabddioke";
        assert_eq!(extract_cws_extension_id_from_input(id).as_deref(), Some(id));
        assert_eq!(
            extract_cws_extension_id_from_input(
                "https://chromewebstore.google.com/detail/volume-master/jghecgabfgfdldnmbfkhmffcabddioke?hl=tr"
            )
            .as_deref(),
            Some(id)
        );
        assert_eq!(
            extract_cws_extension_id_from_input(
                "https://chrome.google.com/webstore/detail/volume-master/jghecgabfgfdldnmbfkhmffcabddioke"
            )
            .as_deref(),
            Some(id)
        );
        assert!(extract_cws_extension_id_from_input("https://evil.example/detail/volume-master/jghecgabfgfdldnmbfkhmffcabddioke").is_none());
        assert!(extract_cws_extension_id_from_input("http://chromewebstore.google.com/detail/x/jghecgabfgfdldnmbfkhmffcabddioke").is_none());
        assert!(extract_cws_extension_id_from_input("not-an-id").is_none());
    }

    #[test]
    fn validates_allowed_cws_download_hosts_strictly() {
        assert!(is_allowed_cws_download_url("https://clients2.google.com/service/update2/crx"));
        assert!(is_allowed_cws_download_url("https://clients2.googleusercontent.com/crx/blobs/abc.crx"));
        assert!(!is_allowed_cws_download_url("http://clients2.google.com/service/update2/crx"));
        assert!(!is_allowed_cws_download_url("https://user:pass@clients2.google.com/service/update2/crx"));
        assert!(!is_allowed_cws_download_url("https://clients2.google.com.evil.test/x"));
        assert!(!is_allowed_cws_download_url("https://127.0.0.1/x"));
    }

    #[test]
    fn strips_crx3_and_crx2_headers_and_rejects_corrupt_data() {
        let zip = build_zip(&[("manifest.json", br#"{"manifest_version":3,"name":"Demo","version":"1.0"}"#)]);
        let crx3 = wrap_crx3(&[1u8; 64], &zip);
        assert_eq!(strip_crx_header_to_zip(&crx3).unwrap(), zip.as_slice());

        let mut crx2 = Vec::new();
        crx2.extend_from_slice(b"Cr24");
        crx2.extend_from_slice(&2u32.to_le_bytes());
        crx2.extend_from_slice(&10u32.to_le_bytes());
        crx2.extend_from_slice(&20u32.to_le_bytes());
        crx2.extend_from_slice(&[0u8; 30]);
        crx2.extend_from_slice(&zip);
        assert_eq!(strip_crx_header_to_zip(&crx2).unwrap(), zip.as_slice());

        assert_eq!(strip_crx_header_to_zip(&zip).unwrap(), zip.as_slice());
        assert!(strip_crx_header_to_zip(b"NOPE1234567890").is_err());
        assert!(strip_crx_header_to_zip(&[b'C', b'r', b'2', b'4', 3, 0, 0, 0, 0xff, 0xff, 0xff, 0x7f]).is_err());
        assert!(strip_crx_header_to_zip(&[b'C', b'r', b'2', b'4', 9, 0, 0, 0, 0, 0, 0, 0, 0]).is_err());
    }

    #[test]
    fn installs_crx3_resolves_locale_and_blocks_zip_slip_and_mv2() {
        let g = TempDirGuard::new("install");
        let id = "jghecgabfgfdldnmbfkhmffcabddioke";
        let manifest = br#"{
            "manifest_version": 3,
            "name": "__MSG_app_name__",
            "default_locale": "en",
            "version": "2.4.0"
        }"#;
        let locale_en = br#"{"app_name":{"message":"Volume Master"}}"#;
        let zip = build_zip(&[
            ("manifest.json", manifest),
            ("_locales/en/messages.json", locale_en),
        ]);
        let crx = wrap_crx3(&[0u8; 16], &zip);

        let installed = install_cws_extension_from_bytes(&g.0, id, &crx, "https://clients2.google.com/").unwrap();
        assert_eq!(installed.name, "Volume Master");
        assert_eq!(installed.version, "2.4.0");
        assert!(installed.dir.join("manifest.json").is_file());
        assert!(installed.dir.join(CWS_META_FILE).is_file());

        // Zip-Slip engellenmeli
        let slip_zip = build_zip(&[
            ("manifest.json", br#"{"manifest_version":3,"name":"Bad","version":"1.0"}"#),
            ("../escape.txt", b"boom"),
        ]);
        assert!(extract_extension_zip_safely(&slip_zip, &g.0.join("extensions").join("cws-slip"), "slip").is_err());
        assert!(!g.0.join("extensions").join("escape.txt").exists());

        // MV2 reddedilmeli
        let mv2_zip = build_zip(&[("manifest.json", br#"{"manifest_version":2,"name":"Old","version":"1.0","permissions":["webRequest","webRequestBlocking"]}"#)]);
        assert!(extract_extension_zip_safely(&mv2_zip, &g.0.join("extensions").join("cws-mv2"), "mv2").is_err());
    }

    #[test]
    fn sync_all_active_extensions_coexists_with_ubol_and_cleans_disabled() {
        let g = TempDirGuard::new("sync");
        let id = "jghecgabfgfdldnmbfkhmffcabddioke";
        let manifest = br#"{"manifest_version":3,"name":"Volume Master","version":"2.4.0"}"#;
        let crx = wrap_crx3(&[0u8; 8], &build_zip(&[("manifest.json", manifest)]));
        let installed = install_cws_extension_from_bytes(&g.0, id, &crx, "test").unwrap();

        let item = crate::browser::ExtensionItem {
            name: installed.name.clone(),
            path: installed.dir.clone(),
            enabled: true,
            installed_at: 1,
        };

        // uBOL kapalı olsa bile kullanıcı uzantısı aktif dizine senkronlanmalı
        let active = sync_all_active_extensions(&g.0, false, std::slice::from_ref(&item))
            .expect("kullanıcı uzantısı varken active_dir dönmeli");
        assert!(active.join(format!("{CWS_DIR_PREFIX}{id}")).join("manifest.json").is_file());

        // Devre dışı bırakıldığında silinmeli
        let mut disabled = item.clone();
        disabled.enabled = false;
        assert!(sync_all_active_extensions(&g.0, false, &[disabled]).is_none());
        assert!(!active.join(format!("{CWS_DIR_PREFIX}{id}")).exists());

        // Kaldırma yardımcısı yalnızca yönetilen cws-<id> dizinini silmeli
        let foreign = g.0.join("my-custom-ext");
        std::fs::create_dir_all(&foreign).unwrap();
        assert!(!remove_managed_extension_dir(&g.0, &foreign));
        assert!(foreign.exists());
        assert!(remove_managed_extension_dir(&g.0, &installed.dir));
        assert!(!installed.dir.exists());
    }

    #[test]
    fn read_cws_public_key_skips_unmanaged_and_oversized_meta_and_sync_dedupes() {
        let g = TempDirGuard::new("cws-meta-sync");
        let id = "jghecgabfgfdldnmbfkhmffcabddioke";

        // Yönetilmeyen kullanıcı uzantısında cws-meta.json okunmamalı.
        let user_ext = g.0.join("my-user-ext");
        std::fs::create_dir_all(&user_ext).unwrap();
        std::fs::write(
            user_ext.join("manifest.json"),
            br#"{"manifest_version":3,"name":"UserExt","version":"1.0"}"#,
        )
        .unwrap();
        std::fs::write(
            user_ext.join(CWS_META_FILE),
            format!(
                r#"{{"id":"{id}","name":"Fake","version":"1.0","sha256":"","installed_at":0,"source_url":"","public_key_b64":"SHOULD_IGNORE"}}"#
            ),
        )
        .unwrap();
        assert_eq!(read_cws_public_key_b64(&user_ext), None);

        // Yönetilen uzantıda geçerli meta okunmalı, sınır üstü meta reddedilmeli.
        let managed = g.0.join("extensions").join(format!("{CWS_DIR_PREFIX}{id}"));
        std::fs::create_dir_all(&managed).unwrap();
        std::fs::write(
            managed.join(CWS_META_FILE),
            format!(
                r#"{{"id":"{id}","name":"Valid","version":"1.0","sha256":"","installed_at":0,"source_url":"","public_key_b64":"VALID_KEY"}}"#
            ),
        )
        .unwrap();
        assert_eq!(
            read_cws_public_key_b64(&managed).as_deref(),
            Some("VALID_KEY")
        );
        std::fs::write(managed.join(CWS_META_FILE), vec![b' '; MAX_CWS_META_BYTES as usize + 1])
            .unwrap();
        assert_eq!(read_cws_public_key_b64(&managed), None);

        // Yinelenen etkin kayıtlar tek bir etkin klasöre senkronlanmalı.
        let item = crate::browser::ExtensionItem {
            name: "UserExt".to_string(),
            path: user_ext.clone(),
            enabled: true,
            installed_at: 1,
        };
        let active = sync_all_active_extensions(&g.0, false, &[item.clone(), item])
            .expect("active dir dönmeli");
        let entries: Vec<_> = std::fs::read_dir(&active)
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn icon_and_manifest_byte_limits_are_inclusive() {
        let g = TempDirGuard::new("icon-limits");
        let mut manifest = br#"{"icons":{"32":"logo.png"}}"#.to_vec();
        let icon = g.0.join("logo.png");
        let path = g.0.join("manifest.json");
        manifest.resize(MAX_EXT_MANIFEST_BYTES as usize, b' ');
        std::fs::write(&path, &manifest).unwrap();
        std::fs::write(&icon, vec![0u8; MAX_EXT_ICON_BYTES as usize]).unwrap();
        assert!(resolve_extension_icon_path(&g.0).is_some());
        assert!(load_extension_icon_pixmap(&g.0).is_none());
        assert!(load_extension_icon_data_url(&g.0).is_none());
        std::fs::write(&icon, vec![0u8; MAX_EXT_ICON_BYTES as usize + 1]).unwrap();
        assert!(resolve_extension_icon_path(&g.0).is_none());
        std::fs::write(&icon, b"small").unwrap();
        manifest.push(b' ');
        std::fs::write(path, manifest).unwrap();
        assert!(resolve_extension_icon_path(&g.0).is_none());
    }

    #[test]
    fn resolves_and_loads_extension_icon_safely() {
        let g = TempDirGuard::new("icon");
        let icon_dir = g.0.join("img");
        std::fs::create_dir_all(&icon_dir).unwrap();
        let mut pm = tiny_skia::Pixmap::new(16, 16).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(16, 185, 129, 255));
        let png = pm.encode_png().unwrap();
        std::fs::write(icon_dir.join("icon_16.png"), &png).unwrap();
        std::fs::write(icon_dir.join("icon_32.png"), &png).unwrap();
        std::fs::write(
            g.0.join("manifest.json"),
            br#"{"manifest_version":3,"name":"Demo","version":"1.0","action":{"default_icon":{"16":"img/icon_16.png","32":"img/icon_32.png"}}}"#,
        )
        .unwrap();

        let resolved = resolve_extension_icon_path(&g.0).expect("ikon bulunmalı");
        assert!(resolved.ends_with("icon_32.png"));
        assert!(load_extension_icon_pixmap(&g.0).is_some());
        let data_url = load_extension_icon_data_url(&g.0).expect("data url dönmeli");
        assert!(data_url.starts_with("data:image/png;base64,"));

        // Path traversal reddedilmeli
        let evil_dir = g.0.join("evil");
        std::fs::create_dir_all(&evil_dir).unwrap();
        std::fs::write(
            evil_dir.join("manifest.json"),
            br#"{"manifest_version":3,"name":"Evil","version":"1.0","action":{"default_icon":"../img/icon_32.png"}}"#,
        )
        .unwrap();
        assert!(resolve_extension_icon_path(&evil_dir).is_none());
        assert!(load_extension_icon_pixmap(&evil_dir).is_none());
        assert!(load_extension_icon_data_url(&evil_dir).is_none());

        // String icons fallback çalışmalı
        let fb_dir = g.0.join("fallback");
        let fb_icon_dir = fb_dir.join("icons");
        std::fs::create_dir_all(&fb_icon_dir).unwrap();
        std::fs::write(fb_icon_dir.join("logo.png"), &png).unwrap();
        std::fs::write(
            fb_dir.join("manifest.json"),
            br#"{"manifest_version":3,"name":"FB","version":"1.0","icons":{"128":"icons/logo.png"}}"#,
        )
        .unwrap();
        assert!(resolve_extension_icon_path(&fb_dir)
            .expect("fallback ikon bulunmalı")
            .ends_with("logo.png"));
    }

    #[test]
    fn manifest_errors_use_valid_turkish_utf8() {
        let g = TempDirGuard::new("turkish-manifest-err");

        let missing_err =
            read_extension_manifest(&g.0, "demo").expect_err("eksik manifest hata vermeli");
        assert!(missing_err.starts_with("manifest.json okunamadı:"));

        std::fs::write(g.0.join("manifest.json"), b"{invalid").unwrap();
        let json_err =
            read_extension_manifest(&g.0, "demo").expect_err("bozuk JSON hata vermeli");
        assert!(json_err.starts_with("manifest.json JSON hatası:"));
    }

    #[test]
    #[ignore = "canlı clients2.google.com ağ bağlantısı gerektirir"]
    fn live_cws_volume_master_install_and_sync() {
        let g = TempDirGuard::new("live-volmaster");
        let id = "jghecgabfgfdldnmbfkhmffcabddioke";
        let installed = install_cws_extension(&g.0, id).expect("Volume Master kurulabilmeli");
        assert_eq!(installed.id, id);
        assert!(
            installed.name.to_ascii_lowercase().contains("volume"),
            "Beklenmeyen uzantı adı: {}",
            installed.name
        );
        assert!(installed.dir.join("manifest.json").is_file());
        let item = crate::browser::ExtensionItem {
            name: installed.name.clone(),
            path: installed.dir.clone(),
            enabled: true,
            installed_at: 1,
        };
        let active = sync_all_active_extensions(&g.0, false, &[item])
            .expect("extensions-active dizini oluşturulmalı");
        assert!(active.join(format!("{CWS_DIR_PREFIX}{id}")).join("manifest.json").is_file());
        println!(
            "LIVE_CWS_OK id={} name={} version={}",
            installed.id, installed.name, installed.version
        );
    }
}
