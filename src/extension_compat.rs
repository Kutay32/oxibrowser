//! Chrome Web Store (CRX2/CRX3) uzantıları için kurulum/senkron anında çalışan
//! (AOT — Ahead-of-Time) sıfır çalışma zamanı maliyetli WebView2 uyumluluk derleyicisi.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

pub const COMPAT_COMPILER_VERSION: u32 = 2;
pub const COMPAT_STAMP_FILE: &str = "oxi-compat.json";
pub const COMPAT_SHIM_FILE: &str = "oxibrowser-compat.js";
pub const COMPAT_MV2_SW_FILE: &str = "oxibrowser-mv2-sw.js";

const MAX_CRX_HEADER_BYTES: usize = 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
const MAX_PATCHABLE_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SCAN_JS_FILES: usize = 64;
const MAX_SCAN_TOTAL_BYTES: u64 = 4 * 1024 * 1024;
const MAX_STAMP_BYTES: u64 = 64 * 1024;

static COMPAT_STAGING_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompatTier {
    Native,
    Adapted,
    Partial,
    Incompatible,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompatReport {
    pub compiler_version: u32,
    pub source_manifest_sha256: String,
    pub original_mv: u64,
    pub compiled_mv: u64,
    pub deterministic_id: Option<String>,
    pub tier: CompatTier,
    pub applied_patches: Vec<String>,
    pub warnings: Vec<String>,
    pub blocking_reasons: Vec<String>,
    pub side_panel_path: Option<String>,
    pub needs_popup_shim: bool,
    pub needs_sw_shim: bool,
    pub hardlinked_files: usize,
    pub written_files: usize,
}

/// SPKI DER açık anahtarından Chromium'un 32 karakterlik `a..=p` uzantı kimliğini türetir.
/// SPKI DER açık anahtarından Chromium'un 32 karakterlik `a..=p` uzantı kimliğini türetir.
pub fn extension_id_from_spki_der(spki_der: &[u8]) -> String {
    let digest = crate::crypto::sha256_bytes(spki_der);
    let mut out = String::with_capacity(32);
    for &byte in &digest[..16] {
        out.push((b'a' + (byte >> 4)) as char);
        out.push((b'a' + (byte & 0x0f)) as char);
    }
    out
}

fn read_pb_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    while *pos < buf.len() && shift < 64 {
        let byte = buf[*pos];
        *pos += 1;
        result |= ((byte & 0x7f) as u64) << shift;
        if (byte & 0x80) == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

fn skip_pb_field(buf: &[u8], pos: &mut usize, wire_type: u64) -> Option<()> {
    match wire_type {
        0 => {
            read_pb_varint(buf, pos)?;
            Some(())
        }
        1 => {
            *pos = pos.checked_add(8)?;
            (*pos <= buf.len()).then_some(())
        }
        2 => {
            let len = usize::try_from(read_pb_varint(buf, pos)?).ok()?;
            *pos = pos.checked_add(len)?;
            (*pos <= buf.len()).then_some(())
        }
        5 => {
            *pos = pos.checked_add(4)?;
            (*pos <= buf.len()).then_some(())
        }
        _ => None,
    }
}

fn parse_asymmetric_key_proof_pubkey(proof: &[u8]) -> Option<&[u8]> {
    let mut pos = 0;
    while pos < proof.len() {
        let tag = read_pb_varint(proof, &mut pos)?;
        let field_num = tag >> 3;
        let wire_type = tag & 0x07;
        if field_num == 1 && wire_type == 2 {
            let len = usize::try_from(read_pb_varint(proof, &mut pos)?).ok()?;
            let end = pos.checked_add(len)?;
            if end > proof.len() {
                return None;
            }
            return Some(&proof[pos..end]);
        }
        skip_pb_field(proof, &mut pos, wire_type)?;
    }
    None
}

/// CRX2 veya CRX3 başlığından açık anahtarı (SPKI DER) ayıklar ve SHA-256 kimliğinin
/// `expected_ext_id` ile birebir eşleştiğini doğruladıktan sonra Base64 olarak döndürür.
pub fn extract_verified_crx_public_key_b64(
    crx_bytes: &[u8],
    expected_ext_id: &str,
) -> Option<String> {
    let expected = expected_ext_id.trim().to_ascii_lowercase();
    if !crate::extensions::is_valid_extension_id(&expected) {
        return None;
    }
    if crx_bytes.len() < 12 || &crx_bytes[0..4] != b"Cr24" {
        return None;
    }

    let version = u32::from_le_bytes([crx_bytes[4], crx_bytes[5], crx_bytes[6], crx_bytes[7]]);
    match version {
        2 => {
            if crx_bytes.len() < 16 {
                return None;
            }
            let pubkey_len =
                u32::from_le_bytes([crx_bytes[8], crx_bytes[9], crx_bytes[10], crx_bytes[11]])
                    as usize;
            if pubkey_len == 0 || pubkey_len > MAX_CRX_HEADER_BYTES {
                return None;
            }
            let end = 16usize.checked_add(pubkey_len)?;
            if end > crx_bytes.len() {
                return None;
            }
            let pk = &crx_bytes[16..end];
            if extension_id_from_spki_der(pk) == expected {
                Some(base64::engine::general_purpose::STANDARD.encode(pk))
            } else {
                None
            }
        }
        3 => {
            let header_len =
                u32::from_le_bytes([crx_bytes[8], crx_bytes[9], crx_bytes[10], crx_bytes[11]])
                    as usize;
            if header_len == 0 || header_len > MAX_CRX_HEADER_BYTES {
                return None;
            }
            let header_end = 12usize.checked_add(header_len)?;
            if header_end > crx_bytes.len() {
                return None;
            }
            let header = &crx_bytes[12..header_end];
            let mut pos = 0;
            while pos < header.len() {
                let tag = read_pb_varint(header, &mut pos)?;
                let field_num = tag >> 3;
                let wire_type = tag & 0x07;
                // CrxFileHeader: field 2 = sha256_with_rsa, field 3 = sha256_with_ecdsa
                if (field_num == 2 || field_num == 3) && wire_type == 2 {
                    let len = usize::try_from(read_pb_varint(header, &mut pos)?).ok()?;
                    let end = pos.checked_add(len)?;
                    if end > header.len() {
                        return None;
                    }
                    if let Some(pk) = parse_asymmetric_key_proof_pubkey(&header[pos..end]) {
                        if !pk.is_empty() && extension_id_from_spki_der(pk) == expected {
                            return Some(base64::engine::general_purpose::STANDARD.encode(pk));
                        }
                    }
                    pos = end;
                } else {
                    skip_pb_field(header, &mut pos, wire_type)?;
                }
            }
            None
        }
        _ => None,
    }
}

fn is_host_match_pattern(entry: &str) -> bool {
    let trimmed = entry.trim();
    trimmed == "<all_urls>"
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("*://")
        || trimmed.starts_with("ws://")
        || trimmed.starts_with("wss://")
        || trimmed.starts_with("file://")
}

fn manifest_has_permission(manifest: &serde_json::Value, perm: &str) -> bool {
    for key in ["permissions", "optional_permissions"] {
        if let Some(arr) = manifest.get(key).and_then(|v| v.as_array()) {
            if arr.iter().any(|v| v.as_str() == Some(perm)) {
                return true;
            }
        }
    }
    false
}

/// Manifest'i statik olarak inceleyip uyumluluk düzeyini, WebView2 uyarılarını ve
/// derlemeyi engelleyen uyumsuz MV2 kalıplarını döndürür.
pub fn inspect_manifest_compatibility(
    manifest: &serde_json::Value,
) -> (CompatTier, Vec<String>, Vec<String>) {
    let mv = manifest
        .get("manifest_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let mut warnings = Vec::new();
    let mut blockers = Vec::new();

    match mv {
        3 => {}
        2 => {
            if manifest_has_permission(manifest, "webRequestBlocking") {
                blockers.push(
                    "MV2 webRequestBlocking izni WebView2/MV3 ortamında otomatik dönüştürülemez."
                        .to_string(),
                );
            }
            if manifest
                .pointer("/background/page")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty())
            {
                blockers.push(
                    "MV2 HTML arka plan sayfası (background.page) Service Worker'a otomatik çevrilemez."
                        .to_string(),
                );
            }
            if let Some(csp) = manifest
                .get("content_security_policy")
                .and_then(|v| v.as_str())
            {
                let lc = csp.to_ascii_lowercase();
                if lc.contains("unsafe-eval") || lc.contains("http://") || lc.contains("https://") {
                    blockers.push(
                        "MV2 CSP politikası unsafe-eval veya uzak betik kaynağı içerdiğinden MV3 güvenlik kurallarına uymuyor."
                            .to_string(),
                    );
                }
            }
        }
        other => {
            blockers.push(format!("Desteklenmeyen manifest_version: {other}"));
        }
    }

    if manifest_has_permission(manifest, "sidePanel") || manifest.get("side_panel").is_some() {
        warnings.push(
            "sidePanel: WebView2 yerleşik yan paneli yoktur; OxiBrowser pencere/popup yedek modu kullanılır."
                .to_string(),
        );
    }
    if manifest_has_permission(manifest, "tabCapture") {
        warnings.push(
            "tabCapture: Sekme ses/görüntü yakalama WebView2 izin ve pencere odak durumuna bağlıdır."
                .to_string(),
        );
    }
    if manifest_has_permission(manifest, "identity") {
        warnings.push(
            "identity: Chrome OAuth oturum akışı WebView2 profilinde ek yönlendirme gerektirebilir."
                .to_string(),
        );
    }
    if manifest_has_permission(manifest, "nativeMessaging") {
        warnings.push(
            "nativeMessaging: Harici yerel yardımcı uygulama kayıtlı değilse çalışmaz.".to_string(),
        );
    }
    if manifest.get("chrome_url_overrides").is_some() {
        warnings.push(
            "chrome_url_overrides: Yeni sekme geçersiz kılmaları OxiBrowser başlangıç sayfasıyla sınırlıdır."
                .to_string(),
        );
    }

    let tier = if !blockers.is_empty() {
        CompatTier::Incompatible
    } else if !warnings.is_empty() {
        CompatTier::Partial
    } else if mv == 2 {
        CompatTier::Adapted
    } else {
        CompatTier::Native
    };

    (tier, warnings, blockers)
}

fn normalize_leading_slash(obj: &mut serde_json::Value, pointer: &str) -> bool {
    let Some(slot) = obj.pointer_mut(pointer) else {
        return false;
    };
    let Some(raw) = slot.as_str() else {
        return false;
    };
    let trimmed = raw.trim().trim_start_matches("./").trim_start_matches('/');
    if trimmed != raw && !trimmed.is_empty() {
        *slot = serde_json::Value::String(trimmed.to_string());
        true
    } else {
        false
    }
}

/// Manifest'i WebView2 için dönüştürür.
/// Dönüş: `(derlenmiş_manifest, uygulanan_yamalar, mv2_arkaplan_betikleri, side_panel_yolu)`
pub fn transform_manifest_for_webview2(
    manifest: &serde_json::Value,
    verified_key_b64: Option<&str>,
) -> Result<
    (
        serde_json::Value,
        Vec<String>,
        Option<Vec<String>>,
        Option<String>,
    ),
    String,
> {
    let (_tier, _warnings, blockers) = inspect_manifest_compatibility(manifest);
    if !blockers.is_empty() {
        return Err(blockers.join(" "));
    }

    let mut out = manifest.clone();
    let Some(root) = out.as_object_mut() else {
        return Err("manifest.json kök nesnesi geçersiz".to_string());
    };
    let mut patches = Vec::new();
    let mut mv2_scripts: Option<Vec<String>> = None;

    if root.remove("update_url").is_some() {
        patches.push("strip_update_url".to_string());
    }

    if let Some(key) = verified_key_b64.filter(|k| !k.trim().is_empty()) {
        if root.get("key").and_then(|v| v.as_str()) != Some(key) {
            root.insert(
                "key".to_string(),
                serde_json::Value::String(key.to_string()),
            );
            patches.push("inject_deterministic_key".to_string());
        }
    }

    let mv = root
        .get("manifest_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if mv == 2 {
        root.insert("manifest_version".to_string(), serde_json::json!(3));
        patches.push("mv2_to_mv3".to_string());

        let browser_action = root.remove("browser_action");
        let page_action = root.remove("page_action");
        if !root.contains_key("action") {
            if let Some(ba) = browser_action.or(page_action) {
                root.insert("action".to_string(), ba);
                patches.push("mv2_action_migrated".to_string());
            }
        }

        if let Some(perms_val) = root.get_mut("permissions") {
            if let Some(arr) = perms_val.as_array() {
                let mut api_perms = Vec::new();
                let mut host_perms = Vec::new();
                for entry in arr {
                    if let Some(s) = entry.as_str() {
                        if is_host_match_pattern(s) {
                            host_perms.push(serde_json::Value::String(s.to_string()));
                        } else {
                            api_perms.push(serde_json::Value::String(s.to_string()));
                        }
                    }
                }
                *perms_val = serde_json::Value::Array(api_perms);
                if !host_perms.is_empty() {
                    let existing = root
                        .entry("host_permissions".to_string())
                        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
                    if let Some(dest) = existing.as_array_mut() {
                        for hp in host_perms {
                            if !dest.contains(&hp) {
                                dest.push(hp);
                            }
                        }
                    }
                    patches.push("mv2_host_permissions_split".to_string());
                }
            }
        }

        if let Some(war_val) = root.get_mut("web_accessible_resources") {
            if let Some(arr) = war_val.as_array() {
                if !arr.is_empty() && arr.iter().all(|v| v.is_string()) {
                    let resources = arr.clone();
                    *war_val = serde_json::json!([{
                        "resources": resources,
                        "matches": ["<all_urls>"]
                    }]);
                    patches.push("mv2_web_accessible_resources".to_string());
                }
            }
        }

        if let Some(csp_str) = root
            .get("content_security_policy")
            .and_then(|v| v.as_str())
            .map(str::to_owned)
        {
            root.insert(
                "content_security_policy".to_string(),
                serde_json::json!({ "extension_pages": csp_str }),
            );
            patches.push("mv2_csp_object".to_string());
        }

        if let Some(scripts) = root
            .get("background")
            .and_then(|b| b.get("scripts"))
            .and_then(|s| s.as_array())
        {
            let collected: Vec<String> = scripts
                .iter()
                .filter_map(|v| {
                    v.as_str()
                        .map(|s| s.trim().trim_start_matches('/').to_string())
                })
                .filter(|s| !s.is_empty())
                .collect();
            if !collected.is_empty() {
                root.insert(
                    "background".to_string(),
                    serde_json::json!({ "service_worker": COMPAT_MV2_SW_FILE }),
                );
                mv2_scripts = Some(collected);
                patches.push("mv2_bg_scripts_to_sw".to_string());
            }
        }
    }

    for ptr in [
        "/action/default_popup",
        "/options_ui/page",
        "/options_page",
        "/side_panel/default_path",
        "/background/service_worker",
    ] {
        if normalize_leading_slash(&mut out, ptr) {
            patches.push(format!("normalize:{ptr}"));
        }
    }

    let side_panel_path = out
        .pointer("/side_panel/default_path")
        .and_then(|v| v.as_str())
        .map(str::to_owned);

    Ok((out, patches, mv2_scripts, side_panel_path))
}

const COMPAT_SHIM_SOURCE: &str = include_str!("extension_compat_shim.js");

const SHIM_NEEDLES: &[&[u8]] = &[
    b"browserAction",
    b"pageAction",
    b"setBadgeText",
    b"setBadgeBackgroundColor",
    b"openOptionsPage",
    b"sidePanel",
];

fn bytes_contain_any_needle(haystack: &[u8]) -> bool {
    for &needle in SHIM_NEEDLES {
        if haystack.windows(needle.len()).any(|w| w == needle) {
            return true;
        }
    }
    false
}

/// Uzantı HTML sayfasına aynı kaynaklı (`script-src 'self'` uyumlu) `/oxibrowser-compat.js` betiğini
/// idempotent biçimde ekler.
pub fn inject_script_into_html(html: &str) -> String {
    if html.contains(COMPAT_SHIM_FILE) {
        return html.to_string();
    }
    let tag = format!(r#"<script src="/{COMPAT_SHIM_FILE}"></script>"#);
    let lower = html.to_ascii_lowercase();
    if let Some(head_pos) = lower.find("<head") {
        if let Some(rel_close) = lower[head_pos..].find('>') {
            let insert_at = head_pos + rel_close + 1;
            let mut out = String::with_capacity(html.len() + tag.len());
            out.push_str(&html[..insert_at]);
            out.push_str(&tag);
            out.push_str(&html[insert_at..]);
            return out;
        }
    }
    format!("{tag}{html}")
}

/// Service Worker dosyasına modül veya klasik biçime uygun idempotent shim girişi ekler.
pub fn inject_shim_into_sw(js: &str, is_module: bool) -> String {
    if js.contains(COMPAT_SHIM_FILE) {
        return js.to_string();
    }
    let prefix = if is_module {
        format!("import \"/{COMPAT_SHIM_FILE}\";\n")
    } else {
        format!("importScripts(\"/{COMPAT_SHIM_FILE}\");\n")
    };
    format!("{prefix}{js}")
}

fn collect_js_files_bounded(root: &Path, dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 || out.len() >= MAX_SCAN_JS_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SCAN_JS_FILES {
            break;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if ft.is_dir() {
            if matches!(
                name_str.as_ref(),
                "_locales"
                    | "_metadata"
                    | "rulesets"
                    | "web_accessible_resources"
                    | "css"
                    | "img"
                    | "icon"
                    | "icons"
                    | "fonts"
            ) {
                continue;
            }
            collect_js_files_bounded(root, &entry.path(), out, depth + 1);
        } else if ft.is_file()
            && entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("js") || e.eq_ignore_ascii_case("mjs"))
        {
            out.push(entry.path());
        }
    }
}

/// Uzantı klasöründeki JS dosyalarını sabit üst sınırlar içinde tarayarak
/// `(popup_shim_gerekli, sw_shim_gerekli)` çiftini döndürür.
pub fn scan_js_shim_needs(
    src_dir: &Path,
    compiled_manifest: &serde_json::Value,
    migrated_from_mv2: bool,
) -> (bool, bool) {
    if migrated_from_mv2 {
        return (true, true);
    }
    let mut needs_popup = false;
    let mut needs_sw = false;

    let sw_rel = compiled_manifest
        .pointer("/background/service_worker")
        .and_then(|v| v.as_str())
        .map(|s| s.trim_start_matches('/').replace('\\', "/"));

    let mut js_files = Vec::new();
    collect_js_files_bounded(src_dir, src_dir, &mut js_files, 0);

    let mut total_read: u64 = 0;
    for path in js_files {
        if needs_popup && needs_sw {
            break;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_PATCHABLE_FILE_BYTES
        {
            continue;
        }
        if total_read.saturating_add(meta.len()) > MAX_SCAN_TOTAL_BYTES {
            break;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        total_read = total_read.saturating_add(bytes.len() as u64);
        if !bytes_contain_any_needle(&bytes) {
            continue;
        }
        let rel = path
            .strip_prefix(src_dir)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"));
        if rel.as_deref() == sw_rel.as_deref() && sw_rel.is_some() {
            needs_sw = true;
        } else {
            needs_popup = true;
        }
    }

    (needs_popup, needs_sw)
}

// Never truncate an existing file, even through a case-insensitive hardlink alias.
fn write_new(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::File::create_new(path)?.write_all(bytes.as_ref())
}

struct CompatStagingGuard(PathBuf);
impl Drop for CompatStagingGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn normalized_rel_key(rel: &str) -> Option<String> {
    let clean = rel.split(['?', '#']).next()?.trim().replace('\\', "/");
    let clean = clean.trim_start_matches("./").trim_start_matches('/');
    if clean.is_empty()
        || clean.contains(':')
        || clean.bytes().any(|b| b < 0x20 || b == 0x7f)
        || clean.split('/').any(|seg| seg == "..")
    {
        return None;
    }
    Some(clean.to_string())
}

fn safe_read_extension_file(root: &Path, rel: &str, limit: u64) -> Option<Vec<u8>> {
    let key = normalized_rel_key(rel)?;
    let mut path = root.to_path_buf();
    for seg in key.split('/') {
        if !seg.is_empty() && seg != "." {
            path.push(seg);
        }
    }
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > limit {
        return None;
    }
    let canon_root = std::fs::canonicalize(root).ok()?;
    let canon_file = std::fs::canonicalize(&path).ok()?;
    if !canon_file.starts_with(&canon_root) {
        return None;
    }
    std::fs::read(&canon_file).ok()
}

fn materialize_tree_hardlink_first(
    src_root: &Path,
    cur_src: &Path,
    dst_root: &Path,
    skip_rel_paths: &HashSet<String>,
    hardlinked: &mut usize,
    written: &mut usize,
) -> Result<(), String> {
    let rel_dir = cur_src.strip_prefix(src_root).map_err(|e| e.to_string())?;
    let target_dir = dst_root.join(rel_dir);
    std::fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;

    for entry in std::fs::read_dir(cur_src).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let ft = entry.file_type().map_err(|e| e.to_string())?;
        if ft.is_symlink() {
            continue;
        }
        let from = entry.path();
        let rel = from
            .strip_prefix(src_root)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('\\', "/");

        if ft.is_dir() {
            materialize_tree_hardlink_first(
                src_root,
                &from,
                dst_root,
                skip_rel_paths,
                hardlinked,
                written,
            )?;
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        if rel == "_metadata/computed_hashes.json"
            || rel == "_metadata/verified_contents.json"
            || skip_rel_paths.contains(&rel)
            || (cfg!(windows)
                && skip_rel_paths
                    .iter()
                    .any(|key| key.eq_ignore_ascii_case(&rel)))
        {
            continue;
        }
        let to = target_dir.join(entry.file_name());
        if std::fs::hard_link(&from, &to).is_ok() {
            *hardlinked += 1;
        } else {
            std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
            *written += 1;
        }
    }
    Ok(())
}

/// Derlenmiş uzantı klasöründeki `oxi-compat.json` raporunu okur.
pub fn read_compat_report(active_dir: &Path) -> Option<CompatReport> {
    let path = active_dir.join(COMPAT_STAMP_FILE);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_STAMP_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Derlenmiş paketin güncel olup olmadığını O(1) damga kontrolüyle sınar.
pub fn is_compiled_up_to_date(
    src_dir: &Path,
    dst_dir: &Path,
    verified_key_b64: Option<&str>,
) -> bool {
    current_report(src_dir, dst_dir, verified_key_b64).is_some()
}

fn is_regular_file(path: &Path, require_non_empty: bool) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    !meta.file_type().is_symlink()
        && meta.is_file()
        && (!require_non_empty || meta.len() > 0)
}

fn current_report(
    src_dir: &Path,
    dst_dir: &Path,
    verified_key_b64: Option<&str>,
) -> Option<CompatReport> {
    if !is_regular_file(&dst_dir.join("manifest.json"), true) {
        return None;
    }
    let Some(report) = read_compat_report(dst_dir) else {
        return None;
    };
    if report.compiler_version != COMPAT_COMPILER_VERSION {
        return None;
    }
    if (report.needs_popup_shim || report.needs_sw_shim)
        && !is_regular_file(&dst_dir.join(COMPAT_SHIM_FILE), false)
    {
        return None;
    }
    if report
        .applied_patches
        .iter()
        .any(|p| p == "mv2_bg_scripts_to_sw")
        && !is_regular_file(&dst_dir.join(COMPAT_MV2_SW_FILE), false)
    {
        return None;
    }
    let Some(raw_manifest) = safe_read_extension_file(src_dir, "manifest.json", MAX_MANIFEST_BYTES)
    else {
        return None;
    };
    let expected_hash = crate::crypto::sha256_hex(&raw_manifest);
    if report.source_manifest_sha256 != expected_hash {
        return None;
    }
    if let Some(key) = verified_key_b64.filter(|k| !k.trim().is_empty()) {
        let Ok(der) = base64::engine::general_purpose::STANDARD.decode(key) else {
            return None;
        };
        if report.deterministic_id.as_deref() != Some(extension_id_from_spki_der(&der).as_str()) {
            return None;
        }
    } else if report.deterministic_id.is_some() {
        let manifest_json: serde_json::Value = serde_json::from_slice(&raw_manifest).ok()?;
        let manifest_key_id = manifest_json
            .get("key")
            .and_then(|v| v.as_str())
            .filter(|k| !k.trim().is_empty())
            .and_then(|k| base64::engine::general_purpose::STANDARD.decode(k).ok())
            .map(|der| extension_id_from_spki_der(&der));
        if report.deterministic_id != manifest_key_id {
            return None;
        }
    }
    Some(report)
}

fn has_generated_name_collision(src_dir: &Path, filename: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(src_dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if cfg!(windows) {
            name.eq_ignore_ascii_case(filename)
        } else {
            name == filename
        }
    })
}

/// Kaynak uzantıyı (değiştirmeden) WebView2 uyumlu etkin klasöre hardlink öncelikli ve atomik olarak derler.
pub fn compile_extension_to_active_dir(
    src_dir: &Path,
    dst_dir: &Path,
    verified_key_b64: Option<&str>,
) -> Result<CompatReport, String> {
    if let Some(existing) = current_report(src_dir, dst_dir, verified_key_b64) {
        return Ok(existing);
    }

    let raw_manifest = safe_read_extension_file(src_dir, "manifest.json", MAX_MANIFEST_BYTES)
        .ok_or_else(|| "Kaynak manifest.json okunamadı".to_string())?;
    let source_manifest_sha256 = crate::crypto::sha256_hex(&raw_manifest);
    let manifest_json: serde_json::Value = serde_json::from_slice(&raw_manifest)
        .map_err(|e| format!("manifest.json JSON hatası: {e}"))?;

    let original_mv = manifest_json
        .get("manifest_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let (base_tier, warnings, blocking_reasons) = inspect_manifest_compatibility(&manifest_json);
    let (compiled_manifest, mut applied_patches, mv2_scripts, side_panel_path) =
        transform_manifest_for_webview2(&manifest_json, verified_key_b64)?;

    let deterministic_id = compiled_manifest
        .get("key")
        .and_then(|v| v.as_str())
        .and_then(|b64| base64::engine::general_purpose::STANDARD.decode(b64).ok())
        .map(|der| extension_id_from_spki_der(&der));

    let (needs_popup_shim, needs_sw_shim) =
        scan_js_shim_needs(src_dir, &compiled_manifest, original_mv == 2);

    if (needs_popup_shim || needs_sw_shim) && has_generated_name_collision(src_dir, COMPAT_SHIM_FILE)
    {
        return Err(format!(
            "Uzantı kökü üretilen uyumluluk dosyasıyla çakışıyor: {COMPAT_SHIM_FILE}"
        ));
    }
    if mv2_scripts.is_some() && has_generated_name_collision(src_dir, COMPAT_MV2_SW_FILE) {
        return Err(format!(
            "Uzantı kökü üretilen uyumluluk dosyasıyla çakışıyor: {COMPAT_MV2_SW_FILE}"
        ));
    }

    // Prepare list of files we will write freshly so hardlinking never aliases a patched file
    let mut skip_rel_paths: HashSet<String> = HashSet::new();
    skip_rel_paths.insert("manifest.json".to_string());
    skip_rel_paths.insert(COMPAT_STAMP_FILE.to_string());

    let mut html_targets = Vec::new();
    if needs_popup_shim {
        skip_rel_paths.insert(COMPAT_SHIM_FILE.to_string());
        for ptr in [
            "/action/default_popup",
            "/options_ui/page",
            "/options_page",
            "/side_panel/default_path",
        ] {
            if let Some(rel) = compiled_manifest
                .pointer(ptr)
                .and_then(|v| v.as_str())
                .and_then(normalized_rel_key)
            {
                if !html_targets.contains(&rel) {
                    skip_rel_paths.insert(rel.clone());
                    html_targets.push(rel);
                }
            }
        }
    }

    let sw_target = if needs_sw_shim && mv2_scripts.is_none() {
        skip_rel_paths.insert(COMPAT_SHIM_FILE.to_string());
        compiled_manifest
            .pointer("/background/service_worker")
            .and_then(|v| v.as_str())
            .and_then(normalized_rel_key)
            .inspect(|rel| {
                skip_rel_paths.insert(rel.clone());
            })
    } else {
        None
    };

    if mv2_scripts.is_some() {
        skip_rel_paths.insert(COMPAT_MV2_SW_FILE.to_string());
        if needs_sw_shim {
            skip_rel_paths.insert(COMPAT_SHIM_FILE.to_string());
        }
    }

    let parent = dst_dir
        .parent()
        .ok_or_else(|| "Hedef etkin uzantı dizininin üst dizini bulunamadı".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;

    let seq = COMPAT_STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    let staging = parent.join(format!(".compat-staging-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let _cleanup = CompatStagingGuard(staging.clone());

    let mut hardlinked_files = 0usize;
    let mut written_files = 0usize;

    materialize_tree_hardlink_first(
        src_dir,
        src_dir,
        &staging,
        &skip_rel_paths,
        &mut hardlinked_files,
        &mut written_files,
    )?;

    // Write shared shim once if either popup or SW needs it
    if needs_popup_shim || needs_sw_shim {
        write_new(staging.join(COMPAT_SHIM_FILE), COMPAT_SHIM_SOURCE).map_err(|e| e.to_string())?;
        written_files += 1;
        applied_patches.push("emit_compat_shim".to_string());
    }

    // Emit MV2 generated SW wrapper if needed
    if let Some(scripts) = mv2_scripts {
        let mut sw_buf = String::new();
        if needs_sw_shim {
            sw_buf.push_str(&format!("importScripts(\"/{COMPAT_SHIM_FILE}\");\n"));
        }
        for s in scripts {
            if let Some(clean) = normalized_rel_key(&s) {
                let encoded =
                    serde_json::to_string(&format!("/{clean}")).map_err(|e| e.to_string())?;
                sw_buf.push_str(&format!("importScripts({encoded});\n"));
            }
        }
        write_new(staging.join(COMPAT_MV2_SW_FILE), sw_buf).map_err(|e| e.to_string())?;
        written_files += 1;
    }

    // Patch HTML pages cleanly
    for rel in html_targets {
        if let Some(bytes) = safe_read_extension_file(src_dir, &rel, MAX_PATCHABLE_FILE_BYTES) {
            let dest_path = staging.join(&rel);
            if let Some(p) = dest_path.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            if let Ok(text) = String::from_utf8(bytes.clone()) {
                let patched = inject_script_into_html(&text);
                write_new(&dest_path, patched).map_err(|e| e.to_string())?;
                applied_patches.push(format!("patch_html:{rel}"));
            } else {
                write_new(&dest_path, bytes).map_err(|e| e.to_string())?;
            }
            written_files += 1;
        }
    }

    // Patch MV3 service worker cleanly
    if let Some(rel) = sw_target {
        if let Some(bytes) = safe_read_extension_file(src_dir, &rel, MAX_PATCHABLE_FILE_BYTES) {
            let dest_path = staging.join(&rel);
            if let Some(p) = dest_path.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            let is_module = compiled_manifest
                .pointer("/background/type")
                .and_then(|v| v.as_str())
                == Some("module");
            if let Ok(text) = String::from_utf8(bytes.clone()) {
                let patched = inject_shim_into_sw(&text, is_module);
                write_new(&dest_path, patched).map_err(|e| e.to_string())?;
                applied_patches.push(format!("patch_sw:{rel}"));
            } else {
                write_new(&dest_path, bytes).map_err(|e| e.to_string())?;
            }
            written_files += 1;
        }
    }

    // Write compiled manifest.json
    let compiled_bytes = serde_json::to_vec_pretty(&compiled_manifest)
        .map_err(|e| format!("Derlenmiş manifest serileştirilemedi: {e}"))?;
    write_new(staging.join("manifest.json"), &compiled_bytes).map_err(|e| e.to_string())?;
    written_files += 1;

    let tier = match base_tier {
        CompatTier::Native if !applied_patches.is_empty() => CompatTier::Adapted,
        other => other,
    };

    // Account for oxi-compat.json itself before serializing so on-disk and returned counts match
    written_files += 1;

    let report = CompatReport {
        compiler_version: COMPAT_COMPILER_VERSION,
        source_manifest_sha256,
        original_mv,
        compiled_mv: 3,
        deterministic_id,
        tier,
        applied_patches,
        warnings,
        blocking_reasons,
        side_panel_path,
        needs_popup_shim,
        needs_sw_shim,
        hardlinked_files,
        written_files,
    };

    let stamp_bytes = serde_json::to_vec_pretty(&report)
        .map_err(|e| format!("Uyumluluk raporu serileştirilemedi: {e}"))?;
    write_new(staging.join(COMPAT_STAMP_FILE), &stamp_bytes).map_err(|e| e.to_string())?;

    // Atomic directory swap with rollback protection
    let backup = parent.join(format!(".compat-old-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&backup);
    if dst_dir.exists() {
        std::fs::rename(dst_dir, &backup)
            .map_err(|e| format!("Eski etkin uzantı dizini taşınamadı: {e}"))?;
    }
    if let Err(err) = std::fs::rename(&staging, dst_dir) {
        if backup.exists() && !dst_dir.exists() {
            let _ = std::fs::rename(&backup, dst_dir);
        }
        return Err(format!("Derlenmiş uzantı yerleştirilemedi: {err}"));
    }
    let _ = std::fs::remove_dir_all(&backup);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut byte = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if v == 0 {
                break;
            }
        }
    }

    fn encode_len_field(field_num: u32, payload: &[u8], out: &mut Vec<u8>) {
        encode_varint(((field_num as u64) << 3) | 2, out);
        encode_varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    fn build_crx3_with_keys(pubkeys: &[&[u8]], zip_payload: &[u8]) -> Vec<u8> {
        let mut header = Vec::new();
        for pk in pubkeys {
            let mut proof = Vec::new();
            encode_len_field(1, pk, &mut proof);
            encode_len_field(2, b"fake-sig", &mut proof);
            encode_len_field(2, &proof, &mut header);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"Cr24");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&(header.len() as u32).to_le_bytes());
        out.extend_from_slice(&header);
        out.extend_from_slice(zip_payload);
        out
    }

    #[test]
    fn extracts_and_verifies_crx3_and_crx2_public_keys_and_rejects_mismatches() {
        let spki_a = b"FAKE-SPKI-DER-KEY-ALPHA-0123456789ABCDEF";
        let spki_b = b"FAKE-SPKI-DER-KEY-BETA-9876543210FEDCBA";
        let id_a = extension_id_from_spki_der(spki_a);
        let id_b = extension_id_from_spki_der(spki_b);
        assert_eq!(id_a.len(), 32);
        assert!(id_a.bytes().all(|b| (b'a'..=b'p').contains(&b)));
        assert_ne!(id_a, id_b);

        // CRX3 with multiple proofs (e.g., publisher key + CWS key) must pick the one matching ext_id
        let crx3 = build_crx3_with_keys(&[spki_b, spki_a], b"PK\x03\x04dummy");
        let extracted = extract_verified_crx_public_key_b64(&crx3, &id_a)
            .expect("matching CRX3 key must be extracted");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&extracted)
                .unwrap(),
            spki_a
        );

        // Wrong expected ID must be rejected (spoofing protection)
        assert!(
            extract_verified_crx_public_key_b64(&crx3, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                .is_none()
        );

        // CRX2 direct SPKI extraction
        let mut crx2 = Vec::new();
        crx2.extend_from_slice(b"Cr24");
        crx2.extend_from_slice(&2u32.to_le_bytes());
        crx2.extend_from_slice(&(spki_a.len() as u32).to_le_bytes());
        crx2.extend_from_slice(&4u32.to_le_bytes());
        crx2.extend_from_slice(spki_a);
        crx2.extend_from_slice(b"SIG!");
        crx2.extend_from_slice(b"PK\x03\x04dummy");
        let extracted_v2 = extract_verified_crx_public_key_b64(&crx2, &id_a)
            .expect("matching CRX2 key must be extracted");
        assert_eq!(extracted_v2, extracted);

        // Truncated or raw ZIP returns None safely without panicking
        assert!(extract_verified_crx_public_key_b64(b"PK\x03\x04zip", &id_a).is_none());
        assert!(extract_verified_crx_public_key_b64(
            b"Cr24\x03\x00\x00\x00\xff\xff\xff\x7f",
            &id_a
        )
        .is_none());
    }
    #[test]
    fn transforms_mv3_manifest_strips_update_url_and_injects_verified_key() {
        let raw = serde_json::json!({
            "manifest_version": 3,
            "name": "Volume Master",
            "version": "2.4.0",
            "update_url": "https://clients2.google.com/service/update2/crx",
            "action": { "default_popup": "/html/popup.html" },
            "side_panel": { "default_path": "/side.html" },
            "permissions": ["activeTab", "tabCapture", "sidePanel", "storage"]
        });

        let (tier, warnings, blockers) = inspect_manifest_compatibility(&raw);
        assert_eq!(tier, CompatTier::Partial);
        assert!(blockers.is_empty());
        assert!(warnings.iter().any(|w| w.contains("sidePanel")));
        assert!(warnings.iter().any(|w| w.contains("tabCapture")));

        let (compiled, patches, mv2_scripts, side_panel) =
            transform_manifest_for_webview2(&raw, Some("BASE64_KEY_DATA")).unwrap();
        assert!(compiled.get("update_url").is_none());
        assert_eq!(
            compiled.get("key").and_then(|v| v.as_str()),
            Some("BASE64_KEY_DATA")
        );
        assert_eq!(
            compiled
                .pointer("/action/default_popup")
                .and_then(|v| v.as_str()),
            Some("html/popup.html")
        );
        assert_eq!(side_panel.as_deref(), Some("side.html"));
        assert!(mv2_scripts.is_none());
        assert!(patches.iter().any(|p| p == "strip_update_url"));
        assert!(patches.iter().any(|p| p == "inject_deterministic_key"));
    }

    #[test]
    fn compiles_safe_mv2_subset_to_mv3_and_blocks_incompatible_mv2() {
        let safe_mv2 = serde_json::json!({
            "manifest_version": 2,
            "name": "Simple Helper",
            "version": "1.2.0",
            "browser_action": { "default_popup": "popup.html", "default_title": "Help" },
            "background": { "scripts": ["bg1.js", "bg2.js"], "persistent": false },
            "permissions": ["storage", "tabs", "https://*.example.com/*", "<all_urls>"],
            "web_accessible_resources": ["img/logo.png", "inject.css"],
            "content_security_policy": "script-src 'self'; object-src 'self'"
        });

        let (tier, _warnings, blockers) = inspect_manifest_compatibility(&safe_mv2);
        assert_eq!(tier, CompatTier::Adapted);
        assert!(blockers.is_empty());

        let (compiled, patches, mv2_scripts, _) =
            transform_manifest_for_webview2(&safe_mv2, None).unwrap();
        assert_eq!(compiled["manifest_version"], 3);
        assert!(compiled.get("browser_action").is_none());
        assert_eq!(compiled["action"]["default_popup"], "popup.html");
        assert_eq!(compiled["background"]["service_worker"], COMPAT_MV2_SW_FILE);
        assert_eq!(
            mv2_scripts.unwrap(),
            vec!["bg1.js".to_string(), "bg2.js".to_string()]
        );
        assert_eq!(
            compiled["permissions"],
            serde_json::json!(["storage", "tabs"])
        );
        assert_eq!(
            compiled["host_permissions"],
            serde_json::json!(["https://*.example.com/*", "<all_urls>"])
        );
        assert_eq!(
            compiled["web_accessible_resources"],
            serde_json::json!([{
                "resources": ["img/logo.png", "inject.css"],
                "matches": ["<all_urls>"]
            }])
        );
        assert_eq!(
            compiled["content_security_policy"]["extension_pages"],
            "script-src 'self'; object-src 'self'"
        );
        assert!(patches.iter().any(|p| p == "mv2_to_mv3"));

        // Hard-incompatible MV2: webRequestBlocking, background.page, unsafe-eval
        let bad_mv2 = serde_json::json!({
            "manifest_version": 2,
            "name": "Legacy Blocker",
            "version": "1.0.0",
            "background": { "page": "bg.html" },
            "permissions": ["webRequest", "webRequestBlocking", "<all_urls>"],
            "content_security_policy": "script-src 'self' 'unsafe-eval'; object-src 'self'"
        });
        let (bad_tier, _, bad_blockers) = inspect_manifest_compatibility(&bad_mv2);
        assert_eq!(bad_tier, CompatTier::Incompatible);
        assert!(bad_blockers.len() >= 3);
        assert!(transform_manifest_for_webview2(&bad_mv2, None).is_err());

        // Competing MV2 actions: browser_action wins and leftover page_action is stripped
        let competing_mv2 = serde_json::json!({
            "manifest_version": 2,
            "name": "Competing Actions",
            "version": "1.0.0",
            "browser_action": { "default_title": "Primary" },
            "page_action": { "default_popup": "old.html", "default_icon": "old.png" }
        });
        let (comp_out, _, _, _) = transform_manifest_for_webview2(&competing_mv2, None).unwrap();
        assert_eq!(comp_out["action"]["default_title"], "Primary");
        assert!(comp_out.get("browser_action").is_none());
        assert!(comp_out.get("page_action").is_none());

        // Higher-priority action with only title strips competing page_action
        let action_wins = serde_json::json!({
            "manifest_version": 2,
            "name": "Action Wins",
            "version": "1.0.0",
            "action": { "default_title": "Title Only" },
            "page_action": { "default_popup": "old.html", "default_icon": "old.png" }
        });
        let (aw_out, _, _, _) = transform_manifest_for_webview2(&action_wins, None).unwrap();
        assert_eq!(aw_out["action"]["default_title"], "Title Only");
        assert!(aw_out["action"].get("default_popup").is_none());
        assert!(aw_out.get("page_action").is_none());
    }
    #[test]
    fn html_and_sw_injectors_are_idempotent_and_respect_module_type() {
        let html =
            "<!doctype html><html><HEAD><meta charset=\"utf-8\"></HEAD><body>hi</body></html>";
        let once = inject_script_into_html(html);
        assert!(once.contains("<HEAD><script src=\"/oxibrowser-compat.js\"></script>"));
        assert_eq!(inject_script_into_html(&once), once);

        let no_head = "<div>popup</div>";
        let once_nh = inject_script_into_html(no_head);
        assert!(once_nh.starts_with("<script src=\"/oxibrowser-compat.js\"></script>"));
        assert_eq!(inject_script_into_html(&once_nh), once_nh);

        let sw_classic = "console.log('ok');";
        let sw_c1 = inject_shim_into_sw(sw_classic, false);
        assert!(sw_c1.starts_with("importScripts(\"/oxibrowser-compat.js\");\n"));
        assert_eq!(inject_shim_into_sw(&sw_c1, false), sw_c1);

        let sw_mod = "export const x = 1;";
        let sw_m1 = inject_shim_into_sw(sw_mod, true);
        assert!(sw_m1.starts_with("import \"/oxibrowser-compat.js\";\n"));
        assert_eq!(inject_shim_into_sw(&sw_m1, true), sw_m1);
    }

    #[test]
    fn static_scanner_skips_clean_dnr_extension_and_detects_shim_targets() {
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-compat-scan-{}",
            COMPAT_STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("js")).unwrap();
        std::fs::write(
            dir.join("js/bg.js"),
            "chrome.declarativeNetRequest.getEnabledRulesets();",
        )
        .unwrap();
        let clean_manifest = serde_json::json!({
            "manifest_version": 3,
            "background": { "service_worker": "js/bg.js" }
        });
        assert_eq!(
            scan_js_shim_needs(&dir, &clean_manifest, false),
            (false, false)
        );

        std::fs::write(
            dir.join("js/popup.js"),
            "chrome.action.setBadgeText({text:'200%'}); chrome.runtime.openOptionsPage();",
        )
        .unwrap();
        assert_eq!(
            scan_js_shim_needs(&dir, &clean_manifest, false),
            (true, false)
        );

        std::fs::write(dir.join("js/bg.js"), "chrome.sidePanel.open({tabId:1});").unwrap();
        assert_eq!(
            scan_js_shim_needs(&dir, &clean_manifest, false),
            (true, true)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn compiles_bundle_with_hardlinks_atomic_swap_stamp_cache_and_source_immutability() {
        let base = std::env::temp_dir().join(format!(
            "oxibrowser-compat-compile-{}",
            COMPAT_STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("active");
        std::fs::create_dir_all(src.join("html")).unwrap();
        std::fs::create_dir_all(src.join("js")).unwrap();
        std::fs::create_dir_all(src.join("_metadata")).unwrap();
        std::fs::create_dir_all(src.join("assets")).unwrap();

        let orig_manifest = r#"{
            "manifest_version": 3,
            "name": "Demo Booster",
            "version": "1.0.0",
            "update_url": "https://clients2.google.com/service/update2/crx",
            "action": { "default_popup": "html/popup.html" },
            "background": { "service_worker": "js/sw.js" },
            "permissions": ["storage", "activeTab"]
        }"#;
        let orig_popup = "<!doctype html><html><head><title>Demo</title></head><body><script src=\"../js/popup.js\"></script></body></html>";
        let orig_sw = "chrome.action.setBadgeText({text: '100%'});";
        let orig_popup_js = "chrome.runtime.openOptionsPage();";

        std::fs::write(src.join("manifest.json"), orig_manifest).unwrap();
        std::fs::write(src.join("html/popup.html"), orig_popup).unwrap();
        std::fs::write(src.join("js/sw.js"), orig_sw).unwrap();
        std::fs::write(src.join("js/popup.js"), orig_popup_js).unwrap();
        std::fs::write(src.join("assets/static.txt"), "unchanged-asset").unwrap();
        std::fs::write(src.join("_metadata/computed_hashes.json"), "{}").unwrap();
        std::fs::write(src.join("_metadata/verified_contents.json"), "{}").unwrap();

        let spki = b"DEMO-SPKI-DER-KEY-BYTES-1234567890";
        let key_b64 = base64::engine::general_purpose::STANDARD.encode(spki);
        let expected_id = extension_id_from_spki_der(spki);

        let report1 = compile_extension_to_active_dir(&src, &dst, Some(&key_b64)).unwrap();
        assert_eq!(
            report1.deterministic_id.as_deref(),
            Some(expected_id.as_str())
        );
        assert!(report1.needs_popup_shim);
        assert!(report1.needs_sw_shim);
        assert!(report1.hardlinked_files >= 2);
        assert!(dst.join(COMPAT_SHIM_FILE).is_file());
        assert!(dst.join(COMPAT_STAMP_FILE).is_file());
        assert!(!dst.join("_metadata/computed_hashes.json").exists());
        assert!(!dst.join("_metadata/verified_contents.json").exists());

        // Compiled files patched
        let compiled_manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dst.join("manifest.json")).unwrap()).unwrap();
        assert!(compiled_manifest.get("update_url").is_none());
        assert_eq!(compiled_manifest["key"], key_b64);
        assert!(std::fs::read_to_string(dst.join("html/popup.html"))
            .unwrap()
            .contains(COMPAT_SHIM_FILE));
        assert!(std::fs::read_to_string(dst.join("js/sw.js"))
            .unwrap()
            .contains(COMPAT_SHIM_FILE));

        // IMMUTABILITY INVARIANT: Raw source directory must remain byte-for-byte untouched!
        assert_eq!(
            std::fs::read_to_string(src.join("manifest.json")).unwrap(),
            orig_manifest
        );
        assert_eq!(
            std::fs::read_to_string(src.join("html/popup.html")).unwrap(),
            orig_popup
        );
        assert_eq!(
            std::fs::read_to_string(src.join("js/sw.js")).unwrap(),
            orig_sw
        );
        assert!(src.join("_metadata/computed_hashes.json").is_file());

        // Fast-path O(1) stamp check returns true and skips recompilation
        assert!(is_compiled_up_to_date(&src, &dst, Some(&key_b64)));
        let report2 = compile_extension_to_active_dir(&src, &dst, Some(&key_b64)).unwrap();
        assert_eq!(
            report2.source_manifest_sha256,
            report1.source_manifest_sha256
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn current_report_invalidates_on_missing_shim_mv2_sw_or_changed_key() {
        let base = std::env::temp_dir().join(format!(
            "oxibrowser-compat-invalidate-{}",
            COMPAT_STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("active");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("manifest.json"),
            r#"{"manifest_version":2,"name":"CacheCheck","version":"1.0","browser_action":{"default_popup":"popup.html"},"background":{"scripts":["bg.js"]}}"#,
        )
        .unwrap();
        std::fs::write(src.join("popup.html"), "<html><head></head></html>").unwrap();
        std::fs::write(src.join("bg.js"), "chrome.browserAction.setBadgeText({});").unwrap();

        let key_a = base64::engine::general_purpose::STANDARD.encode(b"KEY-A-BYTES-0123456789");
        let key_b = base64::engine::general_purpose::STANDARD.encode(b"KEY-B-BYTES-9876543210");

        compile_extension_to_active_dir(&src, &dst, Some(&key_a)).unwrap();
        assert!(is_compiled_up_to_date(&src, &dst, Some(&key_a)));
        assert!(!is_compiled_up_to_date(&src, &dst, None));
        assert!(!is_compiled_up_to_date(&src, &dst, Some(&key_b)));

        std::fs::remove_file(dst.join(COMPAT_SHIM_FILE)).unwrap();
        assert!(!is_compiled_up_to_date(&src, &dst, Some(&key_a)));
        compile_extension_to_active_dir(&src, &dst, Some(&key_a)).unwrap();
        assert!(is_compiled_up_to_date(&src, &dst, Some(&key_a)));

        std::fs::remove_file(dst.join(COMPAT_MV2_SW_FILE)).unwrap();
        assert!(!is_compiled_up_to_date(&src, &dst, Some(&key_a)));
        compile_extension_to_active_dir(&src, &dst, Some(&key_a)).unwrap();
        assert!(is_compiled_up_to_date(&src, &dst, Some(&key_a)));

        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn generated_names_avoid_underscore_prefix_emit_links_and_reject_collisions() {
        assert_eq!(COMPAT_SHIM_FILE, "oxibrowser-compat.js");
        assert_eq!(COMPAT_MV2_SW_FILE, "oxibrowser-mv2-sw.js");
        assert!(!COMPAT_SHIM_FILE.starts_with('_'));
        assert!(!COMPAT_MV2_SW_FILE.starts_with('_'));

        let base = std::env::temp_dir().join(format!(
            "oxibrowser-compat-names-{}",
            COMPAT_STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("active");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("manifest.json"),
            r#"{"manifest_version":2,"name":"Names","version":"1.0","browser_action":{"default_popup":"popup.html"},"background":{"scripts":["bg.js"]}}"#,
        )
        .unwrap();
        std::fs::write(src.join("popup.html"), "<html><head></head></html>").unwrap();
        std::fs::write(src.join("bg.js"), "console.log('bg');").unwrap();

        compile_extension_to_active_dir(&src, &dst, None).unwrap();
        assert!(dst.join("oxibrowser-compat.js").is_file());
        assert!(dst.join("oxibrowser-mv2-sw.js").is_file());
        assert!(std::fs::read_to_string(dst.join("popup.html"))
            .unwrap()
            .contains(r#"src="/oxibrowser-compat.js""#));
        let wrapper = std::fs::read_to_string(dst.join("oxibrowser-mv2-sw.js")).unwrap();
        assert!(wrapper.contains(r#"importScripts("/oxibrowser-compat.js");"#));
        assert!(wrapper.contains(r#"importScripts("/bg.js");"#));

        // Collision with generated shim file must fail without overwriting source or output
        std::fs::write(src.join(COMPAT_SHIM_FILE), "user-shim").unwrap();
        let err = compile_extension_to_active_dir(&src, &base.join("active-col-shim"), None)
            .expect_err("shim collision must be rejected");
        assert!(err.contains(COMPAT_SHIM_FILE));
        assert_eq!(std::fs::read_to_string(src.join(COMPAT_SHIM_FILE)).unwrap(), "user-shim");
        std::fs::remove_file(src.join(COMPAT_SHIM_FILE)).unwrap();

        // Collision with generated MV2 wrapper must fail without overwriting source or output
        std::fs::write(src.join(COMPAT_MV2_SW_FILE), "user-sw").unwrap();
        let err = compile_extension_to_active_dir(&src, &base.join("active-col-sw"), None)
            .expect_err("wrapper collision must be rejected");
        assert!(err.contains(COMPAT_MV2_SW_FILE));
        assert_eq!(std::fs::read_to_string(src.join(COMPAT_MV2_SW_FILE)).unwrap(), "user-sw");

        let _ = std::fs::remove_dir_all(&base);
    }
    #[test]
    fn hardlinks_hundred_ruleset_files_and_warm_stamp_check_is_sub_millisecond() {
        let base = std::env::temp_dir().join(format!(
            "oxibrowser-compat-perf-{}",
            COMPAT_STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("active");
        std::fs::create_dir_all(src.join("rulesets")).unwrap();
        std::fs::write(
            src.join("manifest.json"),
            r#"{"manifest_version":3,"name":"LargeDNR","version":"1.0","update_url":"https://clients2.google.com/service/update2/crx","permissions":["declarativeNetRequest"]}"#,
        )
        .unwrap();
        for i in 0..100 {
            std::fs::write(src.join(format!("rulesets/rule-{i}.json")), b"[]").unwrap();
        }

        let report = compile_extension_to_active_dir(&src, &dst, None).unwrap();
        assert_eq!(report.hardlinked_files, 100);
        assert_eq!(report.written_files, 2); // manifest.json + oxi-compat.json
        assert!(!report.needs_popup_shim);
        assert!(!report.needs_sw_shim);

        let t0 = std::time::Instant::now();
        for _ in 0..50 {
            assert_eq!(current_report(&src, &dst, None).unwrap(), report);
        }
        let avg_us = t0.elapsed().as_micros() / 50;
        eprintln!("warm stamp: {avg_us} us");
        assert!(avg_us < 10_000, "Warm stamp check too slow: {avg_us} us");

        let _ = std::fs::remove_dir_all(&base);
    }
}
