use crate::browser::CookieItem;
use std::collections::HashMap;

pub fn sanitize_cookies(mut cookies: Vec<CookieItem>) -> Vec<CookieItem> {
    for cookie in &mut cookies {
        cookie.value.clear();
    }
    cookies
}

pub fn domain_summary(cookies: &[CookieItem]) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for cookie in cookies {
        let normalized = cookie.domain.trim().to_ascii_lowercase();
        let key = if normalized.is_empty() {
            "(bilinmeyen)".to_string()
        } else {
            normalized
        };
        *counts.entry(key).or_insert(0) += 1;
    }
    let mut summary: Vec<(String, usize)> = counts.into_iter().collect();
    summary.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    summary
}

pub fn remove_by_domain(cookies: &mut Vec<CookieItem>, domain: &str) -> usize {
    let target = domain.trim().to_ascii_lowercase();
    if target.is_empty() {
        return 0;
    }
    let before = cookies.len();
    cookies.retain(|c| c.domain.trim().to_ascii_lowercase() != target);
    before - cookies.len()
}

pub fn purge_expired(cookies: &mut Vec<CookieItem>, now_secs: u64) -> usize {
    let before = cookies.len();
    cookies.retain(|c| match c.expires_at {
        Some(exp) if exp > 0 && exp <= now_secs => false,
        _ => true,
    });
    before - cookies.len()
}

/// Senkronize edilen çerez adları üzerinden (`SAPISID` veya `__Secure-3PSID`)
/// aktif bir `google.com` oturumu olup olmadığını tespit eder. Çerez değerleri okunmaz/saklanmaz.
pub fn has_google_session_cookie(cookies: &[CookieItem], now_secs: u64) -> bool {
    cookies.iter().any(|c| {
        let name = c.name.trim();
        if name != "SAPISID" && name != "__Secure-3PSID" {
            return false;
        }
        let domain = c.domain.trim().trim_start_matches('.').to_ascii_lowercase();
        let is_google_domain = domain == "google.com" || domain.ends_with(".google.com");
        if !is_google_domain {
            return false;
        }
        match c.expires_at {
            Some(exp) if exp > 0 && exp <= now_secs => false,
            _ => true,
        }
    })
}

/// RFC 3986 unreserved (`A-Z a-z 0-9 - . _ ~`) dışındaki tüm baytları `%XX` (büyük hex) ile kodlar.
pub fn percent_encode_domain(domain: &str) -> String {
    let mut out = String::with_capacity(domain.len());
    for byte in domain.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            let hi = (byte >> 4) & 0x0f;
            let lo = byte & 0x0f;
            out.push(hex_upper(hi));
            out.push(hex_upper(lo));
        }
    }
    out
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => '0',
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Geçerli `%XX` dizilerini çözer. Bozuk hex, geçersiz UTF-8, boş sonuç veya kontrol/boşluk
/// karakteri içeriyorsa `None` döner.
pub fn percent_decode_domain(encoded: &str) -> Option<String> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    if decoded.is_empty() || decoded.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    Some(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, value: &str, domain: &str, expires_at: Option<u64>) -> CookieItem {
        CookieItem {
            name: name.to_string(),
            value: value.to_string(),
            domain: domain.to_string(),
            path: "/".to_string(),
            created_at: 1,
            expires_at,
        }
    }

    #[test]
    fn sanitize_cookies_strips_all_values() {
        let input = vec![
            cookie("sid", "secret-token-1", "example.com", None),
            cookie("csrf", "secret-token-2", "rust-lang.org", Some(9999)),
        ];
        let sanitized = sanitize_cookies(input);
        assert_eq!(sanitized.len(), 2);
        assert!(sanitized.iter().all(|c| c.value.is_empty()));
        assert_eq!(sanitized[0].name, "sid");
        assert_eq!(sanitized[0].domain, "example.com");
    }

    #[test]
    fn domain_summary_groups_normalizes_and_sorts() {
        let input = vec![
            cookie("a", "", "Example.COM", None),
            cookie("b", "", " example.com ", None),
            cookie("c", "", "beta.org", None),
            cookie("d", "", "alpha.org", None),
            cookie("e", "", "   ", None),
        ];
        let summary = domain_summary(&input);
        assert_eq!(
            summary,
            vec![
                ("example.com".to_string(), 2),
                ("(bilinmeyen)".to_string(), 1),
                ("alpha.org".to_string(), 1),
                ("beta.org".to_string(), 1),
            ]
        );
    }

    #[test]
    fn remove_by_domain_matches_exact_case_insensitive() {
        let mut cookies = vec![
            cookie("a", "", "Example.com", None),
            cookie("b", "", "example.com", None),
            cookie("c", "", "sub.example.com", None),
            cookie("d", "", "other.com", None),
        ];
        let removed = remove_by_domain(&mut cookies, "EXAMPLE.COM");
        assert_eq!(removed, 2);
        assert_eq!(cookies.len(), 2);
        assert!(cookies.iter().any(|c| c.domain == "sub.example.com"));
        assert!(cookies.iter().any(|c| c.domain == "other.com"));
    }

    #[test]
    fn remove_by_domain_ignores_empty_target() {
        let mut cookies = vec![cookie("a", "", "", None), cookie("b", "", "example.com", None)];
        assert_eq!(remove_by_domain(&mut cookies, "   "), 0);
        assert_eq!(cookies.len(), 2);
    }

    #[test]
    fn purge_expired_removes_only_non_session_expired_cookies() {
        let mut cookies = vec![
            cookie("session", "", "a.com", Some(0)),
            cookie("persistent", "", "a.com", None),
            cookie("expired_old", "", "b.com", Some(50)),
            cookie("expired_now", "", "b.com", Some(100)),
            cookie("valid_future", "", "c.com", Some(101)),
        ];
        let removed = purge_expired(&mut cookies, 100);
        assert_eq!(removed, 2);
        let names: Vec<&str> = cookies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["session", "persistent", "valid_future"]);
    }

    #[test]
    fn percent_encode_and_decode_domain_roundtrip_and_reject_invalid() {
        assert_eq!(percent_encode_domain("example.com"), "example.com");
        assert_eq!(
            percent_decode_domain("example.com"),
            Some("example.com".to_string())
        );
        assert_eq!(
            percent_encode_domain("sub-1.example_2.com~"),
            "sub-1.example_2.com~"
        );
        // Özel karakterler ve XSS girişimi encode edilir
        let special = "evil%#?<script>alert(1)</script>.com";
        let enc = percent_encode_domain(special);
        assert!(!enc.contains('<'));
        assert!(!enc.contains('>'));
        assert!(!enc.contains('#'));
        assert!(!enc.contains('?'));
        assert!(enc.contains("%25"));
        assert!(enc.contains("%3C"));
        assert_eq!(percent_decode_domain(&enc), Some(special.to_string()));

        // Boşluk içeren alan adı encode edilir, decode kontrolü reddeder
        assert_eq!(percent_encode_domain("a b.com"), "a%20b.com");
        assert_eq!(percent_decode_domain("a%20b.com"), None);
        // Kontrol karakteri reddi
        assert_eq!(percent_decode_domain("a%0Ab.com"), None);
        // Bozuk hex ve eksik % kaçışı reddi
        assert_eq!(percent_decode_domain("example.%ZZ"), None);
        assert_eq!(percent_decode_domain("example.%2"), None);
        assert_eq!(percent_decode_domain("example.%"), None);
        // Geçersiz UTF-8 reddi
        assert_eq!(percent_decode_domain("%FF%FE"), None);
        // Boş girdi reddi
        assert_eq!(percent_decode_domain(""), None);
    }

    #[test]
    fn google_session_cookie_detection_checks_names_domains_and_expiry() {
        let now = 1_000_000u64;
        // Farklı isimler veya benzer alan adları eşleşmemeli
        assert!(!has_google_session_cookie(
            &[
                cookie("SID", "", ".google.com", None),
                cookie("SAPISID", "", "evilgoogle.com", None),
                cookie("SAPISID", "", ".google.com", Some(now - 10)),
            ],
            now
        ));

        // Geçerli SAPISID veya __Secure-3PSID google.com altında tespit edilmeli
        assert!(has_google_session_cookie(
            &[cookie("SAPISID", "", ".google.com", None)],
            now
        ));
        assert!(has_google_session_cookie(
            &[cookie("__Secure-3PSID", "", "accounts.google.com", Some(now + 3600))],
            now
        ));
        assert!(has_google_session_cookie(
            &[cookie("__Secure-3PSID", "", "google.com", Some(0))],
            now
        ));
    }
}
