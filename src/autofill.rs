use crate::browser::Browser;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAutofillPrompt {
    pub tab_id: u32,
    pub origin: String,
    pub credential_count: usize,
}

#[derive(Debug, Default)]
pub struct AutofillConsentManager {
    approved: HashSet<(u32, String)>,
    denied: HashSet<(u32, String)>,
    hinted: HashSet<(u32, String)>,
}

impl AutofillConsentManager {
    pub fn new() -> Self {
        Self::default()
    }

    fn https_origin(url: &str) -> Option<String> {
        if !url.starts_with("https://") {
            return None;
        }
        Browser::origin_for_url(url)
    }

    pub fn can_autofill(&self, tab_id: u32, url: &str, incognito: bool) -> bool {
        if incognito {
            return false;
        }
        let Some(origin) = Self::https_origin(url) else {
            return false;
        };
        self.approved.contains(&(tab_id, origin))
    }

    pub fn approve(&mut self, tab_id: u32, url: &str) -> bool {
        let Some(origin) = Self::https_origin(url) else {
            return false;
        };
        let key = (tab_id, origin);
        self.denied.remove(&key);
        self.approved.insert(key);
        true
    }

    pub fn deny(&mut self, tab_id: u32, url: &str) {
        let Some(origin) = Self::https_origin(url) else {
            return;
        };
        let key = (tab_id, origin);
        self.approved.remove(&key);
        self.denied.insert(key);
    }

    pub fn is_denied(&self, tab_id: u32, url: &str) -> bool {
        let Some(origin) = Self::https_origin(url) else {
            return false;
        };
        self.denied.contains(&(tab_id, origin))
    }

    pub fn mark_hinted(&mut self, tab_id: u32, url: &str) -> bool {
        let Some(origin) = Self::https_origin(url) else {
            return false;
        };
        self.hinted.insert((tab_id, origin))
    }

    pub fn clear_tab(&mut self, tab_id: u32) {
        self.approved.retain(|(id, _)| *id != tab_id);
        self.denied.retain(|(id, _)| *id != tab_id);
        self.hinted.retain(|(id, _)| *id != tab_id);
    }

    pub fn should_prompt_banner(
        &self,
        tab_id: u32,
        url: &str,
        incognito: bool,
        has_credentials: bool,
        credential_count: usize,
    ) -> Option<PendingAutofillPrompt> {
        if incognito || !has_credentials || credential_count == 0 {
            return None;
        }
        let origin = Self::https_origin(url)?;
        if self.can_autofill(tab_id, url, incognito) || self.is_denied(tab_id, url) {
            return None;
        }
        Some(PendingAutofillPrompt {
            tab_id,
            origin,
            credential_count,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_deny_blocks_unapproved_https() {
        let mgr = AutofillConsentManager::new();
        assert!(!mgr.can_autofill(1, "https://example.com/login", false));
        assert!(!mgr.is_denied(1, "https://example.com/login"));
    }

    #[test]
    fn http_urls_are_always_rejected() {
        let mut mgr = AutofillConsentManager::new();
        assert!(!mgr.approve(1, "http://example.com/login"));
        assert!(!mgr.approve(1, "http://localhost:3000/login"));
        assert!(!mgr.can_autofill(1, "http://example.com/login", false));
        assert!(!mgr.mark_hinted(1, "http://example.com/login"));
    }

    #[test]
    fn incognito_tabs_are_rejected_even_when_approved() {
        let mut mgr = AutofillConsentManager::new();
        assert!(mgr.approve(1, "https://example.com/login"));
        assert!(!mgr.can_autofill(1, "https://example.com/login", true));
        assert!(mgr.can_autofill(1, "https://example.com/login", false));
    }

    #[test]
    fn approve_enables_autofill_only_for_matching_tab_and_origin() {
        let mut mgr = AutofillConsentManager::new();
        assert!(mgr.approve(1, "https://example.com/login"));
        assert!(mgr.can_autofill(1, "https://example.com/account", false));
        assert!(!mgr.can_autofill(1, "https://other.example/login", false));
        assert!(!mgr.can_autofill(1, "https://example.com:8443/login", false));
    }

    #[test]
    fn other_tab_stays_denied_after_first_tab_approved() {
        let mut mgr = AutofillConsentManager::new();
        assert!(mgr.approve(1, "https://example.com/login"));
        assert!(!mgr.can_autofill(2, "https://example.com/login", false));
    }

    #[test]
    fn deny_revokes_previous_approval_and_approve_clears_deny() {
        let mut mgr = AutofillConsentManager::new();
        assert!(mgr.approve(1, "https://example.com/login"));
        assert!(mgr.can_autofill(1, "https://example.com/login", false));

        mgr.deny(1, "https://example.com/settings");
        assert!(!mgr.can_autofill(1, "https://example.com/login", false));
        assert!(mgr.is_denied(1, "https://example.com/login"));

        assert!(mgr.approve(1, "https://example.com/login"));
        assert!(!mgr.is_denied(1, "https://example.com/login"));
        assert!(mgr.can_autofill(1, "https://example.com/login", false));
    }

    #[test]
    fn clear_tab_removes_only_matching_tab_entries() {
        let mut mgr = AutofillConsentManager::new();
        mgr.approve(1, "https://example.com/a");
        mgr.deny(1, "https://denied.example/b");
        mgr.mark_hinted(1, "https://hint.example/c");

        mgr.approve(2, "https://example.com/a");
        mgr.deny(2, "https://denied.example/b");
        mgr.mark_hinted(2, "https://hint.example/c");

        mgr.clear_tab(1);

        assert!(!mgr.can_autofill(1, "https://example.com/a", false));
        assert!(!mgr.is_denied(1, "https://denied.example/b"));
        assert!(mgr.mark_hinted(1, "https://hint.example/c"));

        assert!(mgr.can_autofill(2, "https://example.com/a", false));
        assert!(mgr.is_denied(2, "https://denied.example/b"));
        assert!(!mgr.mark_hinted(2, "https://hint.example/c"));
    }

    #[test]
    fn mark_hinted_returns_true_only_once_per_tab_origin() {
        let mut mgr = AutofillConsentManager::new();
        assert!(mgr.mark_hinted(1, "https://example.com/login"));
        assert!(!mgr.mark_hinted(1, "https://example.com/dashboard"));
        assert!(mgr.mark_hinted(2, "https://example.com/login"));
        assert!(mgr.mark_hinted(1, "https://other.example/login"));
    }

    #[test]
    fn should_prompt_banner_returns_prompt_for_unapproved_https_with_credentials() {
        let mgr = AutofillConsentManager::new();
        let prompt = mgr.should_prompt_banner(7, "https://example.com/login", false, true, 3);
        assert_eq!(
            prompt,
            Some(PendingAutofillPrompt {
                tab_id: 7,
                origin: "https://example.com".to_string(),
                credential_count: 3,
            })
        );
    }

    #[test]
    fn should_prompt_banner_rejects_http_incognito_approved_denied_and_empty() {
        let mut mgr = AutofillConsentManager::new();
        assert_eq!(
            mgr.should_prompt_banner(1, "http://example.com/login", false, true, 1),
            None
        );
        assert_eq!(
            mgr.should_prompt_banner(1, "https://example.com/login", true, true, 1),
            None
        );
        assert_eq!(
            mgr.should_prompt_banner(1, "https://example.com/login", false, false, 0),
            None
        );
        assert_eq!(
            mgr.should_prompt_banner(1, "https://example.com/login", false, true, 0),
            None
        );
        assert!(mgr.approve(1, "https://example.com/login"));
        assert_eq!(
            mgr.should_prompt_banner(1, "https://example.com/login", false, true, 1),
            None
        );
        mgr.deny(2, "https://example.com/login");
        assert_eq!(
            mgr.should_prompt_banner(2, "https://example.com/login", false, true, 1),
            None
        );
    }
}
