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
use std::collections::{HashMap, HashSet};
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
const MAX_EXT_NAME_CHARS: usize = 120;
const MAX_MSG_LOOKUPS: usize = 32;
const MAX_MSG_KEY_LEN: usize = 128;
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

fn is_safe_locale_name(locale: &str) -> bool {
    !locale.is_empty()
        && locale.len() <= 32
        && locale != "."
        && locale != ".."
        && locale
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn push_unique_locale(candidates: &mut Vec<String>, locale: &str) {
    if is_safe_locale_name(locale)
        && !candidates
            .iter()
            .any(|c| if cfg!(windows) { c.eq_ignore_ascii_case(locale) } else { c == locale })
    {
        candidates.push(locale.to_string());
    }
}

fn build_locale_candidates(manifest: &serde_json::Value) -> Vec<String> {
    let mut candidates = Vec::new();
    push_unique_locale(&mut candidates, "tr");
    push_unique_locale(&mut candidates, "tr_TR");
    push_unique_locale(&mut candidates, "tr-TR");
    if let Some(def) = manifest.get("default_locale").and_then(|v| v.as_str()) {
        let d = def.trim();
        if is_safe_locale_name(d) {
            push_unique_locale(&mut candidates, d);
            push_unique_locale(&mut candidates, &d.replace('-', "_"));
            push_unique_locale(&mut candidates, &d.replace('_', "-"));
            if let Some(parent) = d.split(['_', '-']).next() {
                push_unique_locale(&mut candidates, parent);
            }
        }
    }
    push_unique_locale(&mut candidates, "en");
    push_unique_locale(&mut candidates, "en_US");
    push_unique_locale(&mut candidates, "en-US");
    candidates
}

fn collect_needed_msg_keys(raw: &str, needed: &mut HashSet<String>) {
    let mut rest = raw;
    let mut count = 0usize;
    while count < MAX_MSG_LOOKUPS {
        let Some(pos) = rest.find("__MSG_") else {
            break;
        };
        rest = &rest[pos + "__MSG_".len()..];
        let Some(end) = rest.find("__") else {
            break;
        };
        let key = &rest[..end];
        if !is_valid_msg_key(key) {
            break;
        }
        needed.insert(key.to_ascii_lowercase());
        count += 1;
        rest = &rest[end + 2..];
    }
}

fn load_needed_locale_messages(
    dir: &Path,
    locale: &str,
    unresolved: &mut HashSet<String>,
    resolved: &mut HashMap<String, String>,
) {
    if unresolved.is_empty() || !is_safe_locale_name(locale) {
        return;
    }
    let rel = format!("_locales/{locale}/messages.json");
    let Some(path) = safe_join_extension_file(dir, &rel, MAX_LOCALES_FILE_BYTES) else {
        return;
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return;
    };
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let Ok(json) = serde_json::from_str::<serde_json::Value>(raw) else {
        return;
    };
    let Some(obj) = json.as_object() else {
        return;
    };
    for (k, v) in obj {
        if unresolved.is_empty() {
            break;
        }
        let key_lc = k.to_ascii_lowercase();
        if !unresolved.contains(&key_lc) {
            continue;
        }
        let Some(msg) = v.get("message").and_then(|m| m.as_str()) else {
            continue;
        };
        if !msg.trim().is_empty() {
            resolved.insert(
                key_lc.clone(),
                msg.chars().take(MAX_EXT_NAME_CHARS).collect(),
            );
            unresolved.remove(&key_lc);
        }
    }
}

fn is_valid_msg_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_MSG_KEY_LEN
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'@' | b'.'))
}

fn push_bounded(out: &mut String, out_chars: &mut usize, text: &str, max_chars: usize) {
    if *out_chars >= max_chars {
        return;
    }
    let remaining = max_chars - *out_chars;
    for ch in text.chars().take(remaining) {
        out.push(ch);
        *out_chars += 1;
    }
}

fn resolve_localized_string(raw: &str, messages: &HashMap<String, String>) -> Option<String> {
    if !raw.contains("__MSG_") {
        return Some(raw.chars().take(MAX_EXT_NAME_CHARS).collect());
    }
    let mut out = String::new();
    let mut out_chars = 0usize;
    let mut lookups = 0usize;
    let mut resolved_any = false;
    let mut rest = raw;

    while !rest.is_empty() && out_chars < MAX_EXT_NAME_CHARS {
        let Some(pos) = rest.find("__MSG_") else {
            push_bounded(&mut out, &mut out_chars, rest, MAX_EXT_NAME_CHARS);
            break;
        };
        push_bounded(&mut out, &mut out_chars, &rest[..pos], MAX_EXT_NAME_CHARS);
        rest = &rest[pos + "__MSG_".len()..];
        if out_chars >= MAX_EXT_NAME_CHARS {
            break;
        }
        if lookups >= MAX_MSG_LOOKUPS {
            return None;
        }
        let Some(end) = rest.find("__") else {
            return None;
        };
        let key = &rest[..end];
        if !is_valid_msg_key(key) {
            return None;
        }
        lookups += 1;
        let msg = messages.get(&key.to_ascii_lowercase())?;
        resolved_any = true;
        push_bounded(&mut out, &mut out_chars, msg, MAX_EXT_NAME_CHARS);
        rest = &rest[end + 2..];
    }

    if !resolved_any {
        return None;
    }
    let trimmed = out.trim();
    (!trimmed.is_empty()).then(|| trimmed.chars().take(MAX_EXT_NAME_CHARS).collect())
}

fn resolve_manifest_name(dir: &Path, manifest: &serde_json::Value, fallback_name: &str) -> String {
    let fields: Vec<&str> = ["name", "short_name"]
        .into_iter()
        .filter_map(|field| {
            manifest
                .get(field)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .collect();

    let mut needed = HashSet::new();
    for raw in &fields {
        if raw.contains("__MSG_") {
            collect_needed_msg_keys(raw, &mut needed);
        }
    }

    let mut resolved = HashMap::new();
    if !needed.is_empty() {
        let mut unresolved = needed;
        for locale in build_locale_candidates(manifest) {
            if unresolved.is_empty() {
                break;
            }
            load_needed_locale_messages(dir, &locale, &mut unresolved, &mut resolved);
        }
    }

    for raw in fields {
        if let Some(name) = resolve_localized_string(raw, &resolved) {
            return name;
        }
    }
    fallback_name.to_string()
}

fn read_extension_manifest(dir: &Path, fallback_name: &str) -> Result<(String, String), String> {
    let manifest_path = dir.join("manifest.json");
    let meta = std::fs::symlink_metadata(&manifest_path)
        .map_err(|e| format!("manifest.json okunamadı: {e}"))?;
    if !meta.is_file() || meta.len() > MAX_EXT_MANIFEST_BYTES {
        return Err(format!(
            "manifest.json okunamadı: dosya boyutu üst sınırı ({MAX_EXT_MANIFEST_BYTES} bayt) aştı"
        ));
    }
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

fn normalize_extension_rel_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.contains('\\')
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return None;
    }
    let mut rel = trimmed;
    if let Some(stripped) = rel.strip_prefix('/') {
        rel = stripped;
    }
    while let Some(stripped) = rel.strip_prefix("./") {
        rel = stripped;
    }
    if rel.is_empty() || rel.starts_with('/') {
        return None;
    }
    Some(rel.to_string())
}

pub fn extension_side_panel(dir: &Path) -> Option<String> {
    let json = manifest_json(dir)?;
    validated_manifest_page(dir, json.pointer("/side_panel/default_path"))
}

fn primary_action(json: &serde_json::Value) -> Option<&serde_json::Value> {
    json.get("action")
        .or_else(|| json.get("browser_action"))
        .or_else(|| json.get("page_action"))
}

fn validated_manifest_page(dir: &Path, value: Option<&serde_json::Value>) -> Option<String> {
    let page = normalize_extension_rel_path(value?.as_str()?)?;
    // safe_join_extension_file validates the path only. Query strings and
    // fragments may contain colons, e.g. "?q=tr:TR".
    let file = page.split(['?', '#']).next()?;
    if !file.is_empty()
        && !file.contains(['%', '\\'])
        && safe_join_extension_file(dir, file, MAX_UNPACKED_TOTAL_BYTES).is_some()
    {
        Some(page)
    } else {
        None
    }
}

pub fn extension_page(dir: &Path, options_only: bool) -> Option<String> {
    let json = manifest_json(dir)?;
    if !options_only {
        if let Some(page) = validated_manifest_page(
            dir,
            primary_action(&json).and_then(|a| a.get("default_popup")),
        ) {
            return Some(page);
        }
        if let Some(page) = validated_manifest_page(dir, json.pointer("/side_panel/default_path")) {
            return Some(page);
        }
    }
    for key in ["/options_ui/page", "/options_page"] {
        if let Some(page) = validated_manifest_page(dir, json.pointer(key)) {
            return Some(page);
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
        primary_action(&json).and_then(|a| a.get("default_icon")),
        json.get("icons"),
    ];
    for candidate in candidates.into_iter().flatten() {
        if let Some(rel) =
            pick_icon_rel_path(candidate).and_then(|r| normalize_extension_rel_path(&r))
        {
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

        let oversized = vec![b' '; MAX_EXT_MANIFEST_BYTES as usize + 1];
        std::fs::write(g.0.join("manifest.json"), oversized).unwrap();
        let size_err =
            read_extension_manifest(&g.0, "demo").expect_err("büyük manifest hata vermeli");
        assert!(size_err.starts_with("manifest.json okunamadı:"));
    }

    #[test]
    fn localized_name_preserves_join_whitespace_and_cross_locale_fallback() {
        let g = TempDirGuard::new("loc-ws-cross");
        std::fs::create_dir_all(g.0.join("_locales/tr")).unwrap();
        std::fs::create_dir_all(g.0.join("_locales/en")).unwrap();
        std::fs::write(
            g.0.join("_locales/tr/messages.json"),
            r#"{"left":{"message":"  Oxi "}}"#,
        )
        .unwrap();
        std::fs::write(
            g.0.join("_locales/en/messages.json"),
            r#"{"right":{"message":"Tool  "}}"#,
        )
        .unwrap();
        let manifest = serde_json::json!({
            "name": "__MSG_left____MSG_right__",
            "default_locale": "en"
        });
        assert_eq!(resolve_manifest_name(&g.0, &manifest, "fb"), "Oxi Tool");
    }

    #[test]
    fn normalizes_extension_root_and_dot_slash_paths_safely() {
        let g = TempDirGuard::new("rel-norm");
        std::fs::write(g.0.join("popup.html"), "ok").unwrap();
        let mut pm = tiny_skia::Pixmap::new(16, 16).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(10, 20, 30, 255));
        std::fs::write(g.0.join("icon.png"), pm.encode_png().unwrap()).unwrap();

        std::fs::write(
            g.0.join("manifest.json"),
            r#"{"manifest_version":3,"name":"Rel","version":"1.0",
                "action":{"default_popup":" ./popup.html?q=tr:TR#section ","default_icon":"/icon.png"}}"#,
        )
        .unwrap();
        assert_eq!(
            extension_page(&g.0, false).as_deref(),
            Some("popup.html?q=tr:TR#section")
        );
        assert!(resolve_extension_icon_path(&g.0).unwrap().ends_with("icon.png"));

        for bad in ["//evil.example/icon.png", "/../icon.png", "sub\\icon.png", "https://evil.example/icon.png"] {
            std::fs::write(
                g.0.join("manifest.json"),
                serde_json::json!({
                    "manifest_version": 3,
                    "name": "BadRel",
                    "version": "1.0",
                    "action": {"default_popup": bad, "default_icon": bad}
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(extension_page(&g.0, false), None, "popup should reject {bad}");
            assert_eq!(resolve_extension_icon_path(&g.0), None, "icon should reject {bad}");
        }
    }

    #[test]
    fn localized_name_supports_mixed_text_case_insensitive_keys_and_bom() {
        let g = TempDirGuard::new("loc-mixed-bom");
        let tr_dir = g.0.join("_locales").join("tr");
        std::fs::create_dir_all(&tr_dir).unwrap();
        let mut bom_json = Vec::from(b"\xef\xbb\xbf".as_slice());
        bom_json.extend_from_slice(
            r#"{"appname":{"message":"Ses"},"TAGLINE":{"message":"Yönetici"}}"#.as_bytes(),
        );
        std::fs::write(tr_dir.join("messages.json"), bom_json).unwrap();

        let manifest = serde_json::json!({
            "name": "Oxi __MSG_AppName__ — __MSG_tagline__",
            "default_locale": "en"
        });
        assert_eq!(
            resolve_manifest_name(&g.0, &manifest, "fallback"),
            "Oxi Ses — Yönetici"
        );
    }

    #[test]
    fn localized_name_respects_locale_fallback_order_and_short_name() {
        let g = TempDirGuard::new("loc-fallback");
        let write_locale = |loc: &str, body: &str| {
            let d = g.0.join("_locales").join(loc);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("messages.json"), body).unwrap();
        };

        // en_US fallback when only en_US exists
        write_locale("en_US", r#"{"app_name":{"message":"From en_US"}}"#);
        let m_en = serde_json::json!({"name": "__MSG_app_name__", "default_locale": "de"});
        assert_eq!(resolve_manifest_name(&g.0, &m_en, "fb"), "From en_US");

        // en wins over en_US
        write_locale("en", r#"{"app_name":{"message":"From en"}}"#);
        assert_eq!(resolve_manifest_name(&g.0, &m_en, "fb"), "From en");

        // default_locale parent language wins over en (fr_CA -> fr)
        write_locale("fr", r#"{"app_name":{"message":"From fr parent"}}"#);
        let m_fr = serde_json::json!({"name": "__MSG_app_name__", "default_locale": "fr_CA"});
        assert_eq!(resolve_manifest_name(&g.0, &m_fr, "fb"), "From fr parent");

        // default_locale hyphen/underscore normalization (de-DE -> de_DE)
        write_locale("de_DE", r#"{"app_name":{"message":"From de_DE"}}"#);
        let m_de = serde_json::json!({"name": "__MSG_app_name__", "default_locale": "de-DE"});
        assert_eq!(resolve_manifest_name(&g.0, &m_de, "fb"), "From de_DE");

        // tr_TR wins over default_locale
        write_locale("tr_TR", r#"{"app_name":{"message":"From tr_TR"}}"#);
        assert_eq!(resolve_manifest_name(&g.0, &m_de, "fb"), "From tr_TR");

        // tr wins over tr_TR
        write_locale("tr", r#"{"app_name":{"message":"From tr"}}"#);
        assert_eq!(resolve_manifest_name(&g.0, &m_de, "fb"), "From tr");

        // short_name fallback when name key cannot resolve (localized short_name)
        write_locale("tr", r#"{"short_key":{"message":"Kısa Ad"}}"#);
        let m_short = serde_json::json!({
            "name": "__MSG_missing_name__",
            "short_name": "__MSG_short_key__",
            "default_locale": "en"
        });
        assert_eq!(resolve_manifest_name(&g.0, &m_short, "fb"), "Kısa Ad");

        // plain short_name fallback
        let m_short_plain = serde_json::json!({
            "name": "Ön __MSG_missing_name__",
            "short_name": "Plain Short"
        });
        assert_eq!(resolve_manifest_name(&g.0, &m_short_plain, "fb"), "Plain Short");

        // partially resolved name falls back to short_name instead of leaking raw token
        let m_partial = serde_json::json!({
            "name": "__MSG_app_name__ __MSG_missing_name__",
            "short_name": "Clean Short"
        });
        assert_eq!(resolve_manifest_name(&g.0, &m_partial, "fb"), "Clean Short");

        // fallback_name when neither name nor short_name resolves
        let m_none = serde_json::json!({
            "name": "__MSG_nope__",
            "short_name": "__MSG_still_nope__"
        });
        assert_eq!(resolve_manifest_name(&g.0, &m_none, "fb"), "fb");
    }

    #[test]
    fn localized_name_preserves_plain_bounds_unicode_and_blocks_recursion_and_traversal() {
        let g = TempDirGuard::new("loc-safety");
        let tr_dir = g.0.join("_locales").join("tr");
        std::fs::create_dir_all(&tr_dir).unwrap();
        std::fs::write(
            tr_dir.join("messages.json"),
            r#"{"a":{"message":"__MSG_b__"},"b":{"message":"Expanded"},"wide":{"message":"ğşİöüçĞŞıÖÜÇ"}}"#,
        )
        .unwrap();

        // Plain name preserved verbatim (trimmed, bounded to 120 chars)
        let plain = serde_json::json!({"name": "Plain Tool"});
        assert_eq!(resolve_manifest_name(&g.0, &plain, "fb"), "Plain Tool");

        // Unicode 120-char bound
        let long_unicode: String = std::iter::repeat('ğ').take(150).collect();
        let m_long = serde_json::json!({"name": long_unicode});
        let got_long = resolve_manifest_name(&g.0, &m_long, "fb");
        assert_eq!(got_long.chars().count(), 120);

        // No recursive expansion
        let m_rec = serde_json::json!({"name": "__MSG_a__"});
        assert_eq!(resolve_manifest_name(&g.0, &m_rec, "fb"), "__MSG_b__");

        // Unbounded amplification prevented
        let repeated = "__MSG_wide__".repeat(500);
        let m_amp = serde_json::json!({"name": repeated});
        let got_amp = resolve_manifest_name(&g.0, &m_amp, "fb");
        assert_eq!(got_amp.chars().count(), 120);

        // Path traversal in default_locale rejected safely
        let evil_parent = g.0.join("evil");
        std::fs::create_dir_all(&evil_parent).unwrap();
        std::fs::write(
            evil_parent.join("messages.json"),
            r#"{"secret":{"message":"PWNED"}}"#,
        )
        .unwrap();
        let m_trav = serde_json::json!({
            "name": "__MSG_secret__",
            "default_locale": "../../evil"
        });
        assert_eq!(resolve_manifest_name(&g.0, &m_trav, "fb"), "fb");
    }

    #[test]
    fn page_action_popup_and_icon_follow_migration_order_and_preserve_guards() {
        let g = TempDirGuard::new("page-action");
        for f in ["act.html", "ba.html", "pa.html", "sp.html", "opt.html"] {
            std::fs::write(g.0.join(f), "ok").unwrap();
        }
        let mut pm = tiny_skia::Pixmap::new(16, 16).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(0, 128, 255, 255));
        let png = pm.encode_png().unwrap();
        for f in ["act.png", "ba.png", "pa.png", "root.png"] {
            std::fs::write(g.0.join(f), &png).unwrap();
        }

        // page_action used when action and browser_action absent; wins over side_panel
        std::fs::write(
            g.0.join("manifest.json"),
            r#"{"manifest_version":2,"name":"PA","version":"1.0",
                "page_action":{"default_popup":"pa.html","default_icon":{"32":"pa.png"}},
                "side_panel":{"default_path":"sp.html"},
                "options_page":"opt.html",
                "icons":{"32":"root.png"}}"#,
        )
        .unwrap();
        assert_eq!(extension_page(&g.0, false).as_deref(), Some("pa.html"));
        assert_eq!(extension_page(&g.0, true).as_deref(), Some("opt.html"));
        assert_eq!(extension_side_panel(&g.0).as_deref(), Some("sp.html"));
        assert!(resolve_extension_icon_path(&g.0).unwrap().ends_with("pa.png"));

        // browser_action wins over page_action
        std::fs::write(
            g.0.join("manifest.json"),
            r#"{"manifest_version":2,"name":"PA","version":"1.0",
                "browser_action":{"default_popup":"ba.html","default_icon":"ba.png"},
                "page_action":{"default_popup":"pa.html","default_icon":"pa.png"}}"#,
        )
        .unwrap();
        assert_eq!(extension_page(&g.0, false).as_deref(), Some("ba.html"));
        assert!(resolve_extension_icon_path(&g.0).unwrap().ends_with("ba.png"));

        // action wins over browser_action and page_action
        std::fs::write(
            g.0.join("manifest.json"),
            r#"{"manifest_version":3,"name":"PA","version":"1.0",
                "action":{"default_popup":"act.html","default_icon":"act.png"},
                "browser_action":{"default_popup":"ba.html","default_icon":"ba.png"},
                "page_action":{"default_popup":"pa.html","default_icon":"pa.png"}}"#,
        )
        .unwrap();
        assert_eq!(extension_page(&g.0, false).as_deref(), Some("act.html"));
        assert!(resolve_extension_icon_path(&g.0).unwrap().ends_with("act.png"));

        // Higher-priority action with only title must NOT fall through to page_action
        let mv2_manifest = serde_json::json!({
            "manifest_version": 2,
            "name": "TitleOnlyAction",
            "version": "1.0",
            "action": {"default_title": "Only Title"},
            "page_action": {"default_popup": "pa.html", "default_icon": "pa.png"},
            "options_page": "opt.html",
            "icons": {"32": "root.png"}
        });
        std::fs::write(g.0.join("manifest.json"), mv2_manifest.to_string()).unwrap();
        assert_eq!(extension_page(&g.0, false).as_deref(), Some("opt.html"));
        assert!(resolve_extension_icon_path(&g.0).unwrap().ends_with("root.png"));

        // Same result after MV2 compiler transform
        let compiled_dir = g.0.join("compiled");
        std::fs::create_dir_all(&compiled_dir).unwrap();
        for f in ["opt.html", "root.png", "pa.html", "pa.png"] {
            std::fs::copy(g.0.join(f), compiled_dir.join(f)).unwrap();
        }
        let (compiled_json, _, _, _) =
            crate::extension_compat::transform_manifest_for_webview2(&mv2_manifest, None).unwrap();
        std::fs::write(compiled_dir.join("manifest.json"), compiled_json.to_string()).unwrap();
        assert_eq!(extension_page(&compiled_dir, false).as_deref(), Some("opt.html"));
        assert!(resolve_extension_icon_path(&compiled_dir).unwrap().ends_with("root.png"));

        // Higher-priority empty browser_action must NOT fall through to page_action
        std::fs::write(
            g.0.join("manifest.json"),
            r#"{"manifest_version":2,"name":"EmptyBA","version":"1.0",
                "browser_action":{},
                "page_action":{"default_popup":"pa.html","default_icon":"pa.png"},
                "options_page":"opt.html",
                "icons":{"32":"root.png"}}"#,
        )
        .unwrap();
        assert_eq!(extension_page(&g.0, false).as_deref(), Some("opt.html"));
        assert!(resolve_extension_icon_path(&g.0).unwrap().ends_with("root.png"));

        // URL/path restrictions preserved for page_action
        for bad in [
            "../pa.html",
            "https://example.org/pa.html",
            "pa%2ehtml",
            "sub\\pa.html",
        ] {
            std::fs::write(
                g.0.join("manifest.json"),
                serde_json::json!({
                    "manifest_version": 2,
                    "name": "BadPA",
                    "version": "1.0",
                    "page_action": {"default_popup": bad}
                })
                .to_string(),
            )
            .unwrap();
            assert_eq!(extension_page(&g.0, false), None, "should reject {bad}");
        }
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
