//! Chrome Web Store (CRX2/CRX3) uzantıları için kurulum/senkron anında çalışan
//! (AOT — Ahead-of-Time) sıfır çalışma zamanı maliyetli WebView2 uyumluluk derleyicisi.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicU64;

pub const COMPAT_COMPILER_VERSION: u32 = 1;
pub const COMPAT_STAMP_FILE: &str = "oxi-compat.json";
pub const COMPAT_SHIM_FILE: &str = "_oxi_compat.js";
pub const COMPAT_MV2_SW_FILE: &str = "_oxi_mv2_sw.js";

const MAX_CRX_HEADER_BYTES: usize = 1024 * 1024;
#[allow(dead_code)]
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
#[allow(dead_code)]
const MAX_PATCHABLE_FILE_BYTES: u64 = 2 * 1024 * 1024;
#[allow(dead_code)]
const MAX_SCAN_JS_FILES: usize = 64;
#[allow(dead_code)]
const MAX_SCAN_TOTAL_BYTES: u64 = 4 * 1024 * 1024;
#[allow(dead_code)]
const MAX_STAMP_BYTES: u64 = 64 * 1024;

#[allow(dead_code)]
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
}
