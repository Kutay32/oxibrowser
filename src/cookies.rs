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
}
