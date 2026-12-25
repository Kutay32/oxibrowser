//! O(labels) izleyici, reklam ve phishing/malware engelleme kalkanı.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Küratörlü tracker, reklam ve test phishing/malware alan adları.
fn builtin_blocklist() -> &'static HashSet<&'static str> {
    static BLOCKLIST: OnceLock<HashSet<&'static str>> = OnceLock::new();
    BLOCKLIST.get_or_init(|| {
        [
            // Existing 22 core domains (kept verbatim)
            "doubleclick.net",
            "googlesyndication.com",
            "google-analytics.com",
            "googletagmanager.com",
            "facebook.net",
            "connect.facebook.net",
            "adservice.google.com",
            "ads.yahoo.com",
            "taboola.com",
            "outbrain.com",
            "criteo.com",
            "scorecardresearch.com",
            "hotjar.com",
            "mixpanel.com",
            "segment.io",
            "amazon-adsystem.com",
            "adnxs.com",
            "pubmatic.com",
            "rubiconproject.com",
            "openx.net",
            "phishing.test.oxibrowser",
            "malware.test.oxibrowser",
            // Additional curated ad / tracker / telemetry domains
            "2mdn.net",
            "adcolony.com",
            "addthis.com",
            "adform.net",
            "admob.com",
            "adroll.com",
            "adsafeprotected.com",
            "adsrvr.org",
            "adtechus.com",
            "advertising.com",
            "amplitude.com",
            "analytics.tiktok.com",
            "analytics.twitter.com",
            "applovin.com",
            "appsflyer.com",
            "bat.bing.com",
            "bidswitch.net",
            "bounceexchange.com",
            "braze.com",
            "branch.io",
            "casalemedia.com",
            "chartbeat.com",
            "chartbeat.net",
            "clicktale.net",
            "clarity.ms",
            "contextweb.com",
            "crazyegg.com",
            "crwdcntrl.net",
            "ct.pinterest.com",
            "demdex.net",
            "doubleverify.com",
            "everesttech.net",
            "exelator.com",
            "fullstory.com",
            "googleadservices.com",
            "heapanalytics.com",
            "imrworldwide.com",
            "indexww.com",
            "innovid.com",
            "krxd.net",
            "lijit.com",
            "liveintent.com",
            "mathtag.com",
            "media.net",
            "mgid.com",
            "moatads.com",
            "mouseflow.com",
            "newrelic.com",
            "omtrdc.net",
            "parsely.com",
            "quantserve.com",
            "revcontent.com",
            "rlcdn.com",
            "sharethrough.com",
            "smartadserver.com",
            "spotxchange.com",
            "stickyadstv.com",
            "teads.tv",
            "triplelift.com",
            "yieldmo.com",
            "zemanta.com",
            // Faz 8B additional curated tracker / telemetry / pixel domains
            "sentry.io",
            "browser-intake-datadoghq.com",
            "bam.nr-data.net",
            "px.ads.linkedin.com",
            "snap.licdn.com",
            "sc-static.net",
            "tr.facebook.com",
            "pixel.facebook.com",
            "pagead2.googlesyndication.com",
            "stats.g.doubleclick.net",
            "log.pinterest.com",
            "trk.pinterest.com",
            "events.reddit.com",
            "alb.reddit.com",
        ]
        .into_iter()
        .collect()
    })
}

/// Navigasyon kalkanı kararı.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavigationDecision {
    Allow,
    UpgradeHttps(String),
    Block { reason: &'static str, host: String },
}

/// Hızlı `O(labels)` Privacy & Phishing Shield.
#[derive(Debug, Clone)]
pub struct PrivacyShield {
    pub enabled: bool,
    pub https_only: bool,
    pub total_blocked: u64,
    pub subresource_blocked: u64,
    pub js_tracker_cookies_blocked: u64,
    pub per_tab_blocked: HashMap<u32, u32>,
    pub custom_blocked: HashSet<String>,
    pub allowlist: HashSet<String>,
}

impl Default for PrivacyShield {
    fn default() -> Self {
        Self::new()
    }
}

impl PrivacyShield {
    pub fn new() -> Self {
        Self {
            enabled: true,
            https_only: false,
            total_blocked: 0,
            subresource_blocked: 0,
            js_tracker_cookies_blocked: 0,
            per_tab_blocked: HashMap::new(),
            custom_blocked: HashSet::new(),
            allowlist: HashSet::new(),
        }
    }

    pub fn builtin_rule_count() -> usize {
        builtin_blocklist().len()
    }

    pub fn blocked_for_tab(&self, tab_id: u32) -> u32 {
        self.per_tab_blocked.get(&tab_id).copied().unwrap_or(0)
    }

    pub fn clear_tab(&mut self, tab_id: u32) {
        self.per_tab_blocked.remove(&tab_id);
    }

    pub fn add_allowlist(&mut self, host: &str) {
        let norm = normalize_host(host);
        if !norm.is_empty() {
            self.allowlist.insert(norm);
        }
    }

    pub fn add_custom_block(&mut self, host: &str) {
        let norm = normalize_host(host);
        if !norm.is_empty() {
            self.custom_blocked.insert(norm);
        }
    }

    fn host_matches_set<'a>(
        host: &str,
        contains: impl Fn(&str) -> bool,
    ) -> bool {
        let mut candidate = host;
        loop {
            if contains(candidate) {
                return true;
            }
            match candidate.find('.') {
                Some(idx) => {
                    candidate = &candidate[idx + 1..];
                    if candidate.is_empty() {
                        return false;
                    }
                }
                None => return false,
            }
        }
    }

    pub fn is_allowlisted(&self, host: &str) -> bool {
        if self.allowlist.is_empty() {
            return false;
        }
        let norm = normalize_host(host);
        if norm.is_empty() {
            return false;
        }
        Self::host_matches_set(&norm, |c| self.allowlist.contains(c))
    }

    /// `O(labels)` suffix yürüyüşü: `ads.doubleclick.net` engellenir,
    /// `notdoubleclick.net` asla yanlış engellenmez.
    pub fn is_blocked_host(&self, host: &str) -> bool {
        let norm = normalize_host(host);
        if norm.is_empty() {
            return false;
        }
        let builtins = builtin_blocklist();
        Self::host_matches_set(&norm, |c| builtins.contains(c) || self.custom_blocked.contains(c))
    }

    fn record_block(&mut self, tab_id: u32) {
        self.total_blocked = self.total_blocked.saturating_add(1);
        *self.per_tab_blocked.entry(tab_id).or_insert(0) += 1;
    }

    pub fn record_tracker_tick(&mut self, tab_id: u32, reqs: u64, cookies: u64) {
        self.subresource_blocked = self.subresource_blocked.saturating_add(reqs);
        self.js_tracker_cookies_blocked = self.js_tracker_cookies_blocked.saturating_add(cookies);
        let delta = reqs.saturating_add(cookies);
        if delta == 0 {
            return;
        }
        self.total_blocked = self.total_blocked.saturating_add(delta);
        let entry = self.per_tab_blocked.entry(tab_id).or_insert(0);
        let delta_u32 = u32::try_from(delta).unwrap_or(u32::MAX);
        *entry = entry.saturating_add(delta_u32);
    }

    /// Navigasyon kararını değerlendirir.
    /// - `javascript:` ve `vbscript:` şemaları kalkan kapalı olsa bile HER ZAMAN engellenir.
    /// - `enabled` iken allowlist kontrol edilir, ardından `is_blocked_host`.
    /// - `https_only` iken `http://` -> `https://` yükseltilir (`localhost`, `127.0.0.1`, `[::1]` muaf).
    pub fn evaluate_navigation(&mut self, tab_id: u32, url: &str) -> NavigationDecision {
        let trimmed = url.trim();
        if let Some((raw_scheme, _)) = trimmed.split_once(':') {
            let compact_scheme: String = raw_scheme
                .chars()
                .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if compact_scheme == "javascript" {
                self.record_block(tab_id);
                return NavigationDecision::Block {
                    reason: "Tehlikeli şema (javascript:)",
                    host: "javascript:".to_string(),
                };
            }
            if compact_scheme == "vbscript" {
                self.record_block(tab_id);
                return NavigationDecision::Block {
                    reason: "Tehlikeli şema (vbscript:)",
                    host: "vbscript:".to_string(),
                };
            }
        }

        let Some((scheme, host)) = extract_scheme_and_host(trimmed) else {
            return NavigationDecision::Allow;
        };

        if self.enabled && !self.is_allowlisted(&host) && self.is_blocked_host(&host) {
            self.record_block(tab_id);
            let reason = if host.contains("phishing.") {
                "Phishing uyarısı"
            } else if host.contains("malware.") {
                "Zararlı yazılım uyarısı"
            } else {
                "İzleyici / reklam engellendi"
            };
            return NavigationDecision::Block { reason, host };
        }

        if self.https_only && scheme == "http" && !is_local_host(&host) {
            if let Some(rest) = trimmed.get(7..) {
                return NavigationDecision::UpgradeHttps(format!("https://{rest}"));
            }
        }

        NavigationDecision::Allow
    }
}

fn normalize_host(host: &str) -> String {
    host.trim()
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn is_local_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1")
}

fn extract_scheme_and_host(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme_lower = scheme.to_ascii_lowercase();
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(after_open) = host_port.strip_prefix('[') {
        let end = after_open.find(']')?;
        format!("[{}]", &after_open[..end])
    } else {
        host_port.split(':').next().unwrap_or("").to_string()
    };
    let norm = normalize_host(&host);
    if norm.is_empty() {
        None
    } else {
        Some((scheme_lower, norm))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_and_subdomain_blocking_work() {
        let shield = PrivacyShield::new();
        assert!(shield.is_blocked_host("doubleclick.net"));
        assert!(shield.is_blocked_host("DOUBLECLICK.NET."));
        assert!(shield.is_blocked_host("ads.doubleclick.net"));
        assert!(shield.is_blocked_host("a.b.c.googlesyndication.com"));
        assert!(shield.is_blocked_host("phishing.test.oxibrowser"));
        assert!(shield.is_blocked_host("malware.test.oxibrowser"));
    }

    #[test]
    fn lookalike_domains_are_never_false_positives() {
        let shield = PrivacyShield::new();
        assert!(!shield.is_blocked_host("notdoubleclick.net"));
        assert!(!shield.is_blocked_host("my-google-analytics.com"));
        assert!(!shield.is_blocked_host("example.com"));
        assert!(!shield.is_blocked_host("doubleclick.net.example.com"));
    }

    #[test]
    fn dangerous_schemes_blocked_even_when_shield_disabled() {
        let mut shield = PrivacyShield::new();
        shield.enabled = false;
        for url in [
            "javascript:alert(1)",
            "  JaVaScRiPt:void(0)",
            "java\tscript:alert(1)",
            "vb\nscript:x",
            "v b\rscript:msgbox(1)",
            "vbscript:msgbox(1)",
        ] {
            assert!(
                matches!(shield.evaluate_navigation(1, url), NavigationDecision::Block { .. }),
                "expected block for {url:?}"
            );
        }
        assert_eq!(shield.total_blocked, 6);
        assert_eq!(shield.blocked_for_tab(1), 6);
    }

    #[test]
    fn allowlist_overrides_builtin_and_custom_rules() {
        let mut shield = PrivacyShield::new();
        shield.add_custom_block("tracker.example");
        assert!(matches!(
            shield.evaluate_navigation(2, "https://sub.tracker.example/pixel"),
            NavigationDecision::Block { .. }
        ));
        shield.add_allowlist("doubleclick.net");
        shield.add_allowlist("tracker.example");
        assert_eq!(
            shield.evaluate_navigation(2, "https://ads.doubleclick.net/x"),
            NavigationDecision::Allow
        );
        assert_eq!(
            shield.evaluate_navigation(2, "https://sub.tracker.example/pixel"),
            NavigationDecision::Allow
        );
    }

    #[test]
    fn https_only_upgrades_remote_http_but_exempts_localhost() {
        let mut shield = PrivacyShield::new();
        shield.https_only = true;
        assert_eq!(
            shield.evaluate_navigation(1, "http://example.com/path?a=1"),
            NavigationDecision::UpgradeHttps("https://example.com/path?a=1".to_string())
        );
        assert_eq!(
            shield.evaluate_navigation(1, "http://localhost:8080/api"),
            NavigationDecision::Allow
        );
        assert_eq!(
            shield.evaluate_navigation(1, "http://127.0.0.1:3000/"),
            NavigationDecision::Allow
        );
        assert_eq!(
            shield.evaluate_navigation(1, "http://[::1]:9000/test"),
            NavigationDecision::Allow
        );
        assert_eq!(
            shield.evaluate_navigation(1, "https://example.com/"),
            NavigationDecision::Allow
        );
    }

    #[test]
    fn per_tab_counters_track_and_clear_independently() {
        let mut shield = PrivacyShield::new();
        let _ = shield.evaluate_navigation(10, "https://ads.doubleclick.net/");
        let _ = shield.evaluate_navigation(10, "https://www.google-analytics.com/g/collect");
        let _ = shield.evaluate_navigation(20, "https://phishing.test.oxibrowser/login");
        assert_eq!(shield.blocked_for_tab(10), 2);
        assert_eq!(shield.blocked_for_tab(20), 1);
        assert_eq!(shield.total_blocked, 3);

        shield.clear_tab(10);
        assert_eq!(shield.blocked_for_tab(10), 0);
        assert_eq!(shield.blocked_for_tab(20), 1);
        assert_eq!(shield.total_blocked, 3);
    }

    #[test]
    fn disabled_shield_allows_regular_tracker_urls() {
        let mut shield = PrivacyShield::new();
        shield.enabled = false;
        assert_eq!(
            shield.evaluate_navigation(1, "https://doubleclick.net/ad"),
            NavigationDecision::Allow
        );
        assert_eq!(shield.total_blocked, 0);
    }

    #[test]
    fn userinfo_and_port_in_url_are_parsed_correctly() {
        let mut shield = PrivacyShield::new();
        assert!(matches!(
            shield.evaluate_navigation(5, "https://good.com@ads.doubleclick.net:443/x"),
            NavigationDecision::Block { host, .. } if host == "ads.doubleclick.net"
        ));
    }

    #[test]
    fn faz8b_extra_tracker_domains_are_blocked() {
        let shield = PrivacyShield::new();
        for domain in [
            "sentry.io",
            "o123.ingest.sentry.io",
            "browser-intake-datadoghq.com",
            "bam.nr-data.net",
            "px.ads.linkedin.com",
            "snap.licdn.com",
            "sc-static.net",
            "tr.facebook.com",
            "pixel.facebook.com",
            "pagead2.googlesyndication.com",
            "stats.g.doubleclick.net",
            "log.pinterest.com",
            "trk.pinterest.com",
            "events.reddit.com",
            "alb.reddit.com",
        ] {
            assert!(
                shield.is_blocked_host(domain),
                "expected {domain} to be blocked"
            );
        }
        assert!(!shield.is_blocked_host("notsentry.io"));
        assert!(!shield.is_blocked_host("reddit.com"));
        assert!(!shield.is_blocked_host("linkedin.com"));
    }

    #[test]
    fn record_tracker_tick_updates_all_counters_with_saturation() {
        let mut shield = PrivacyShield::new();
        shield.record_tracker_tick(7, 3, 2);
        assert_eq!(shield.subresource_blocked, 3);
        assert_eq!(shield.js_tracker_cookies_blocked, 2);
        assert_eq!(shield.total_blocked, 5);
        assert_eq!(shield.blocked_for_tab(7), 5);

        // Zero tick is a no-op and creates no per-tab entry.
        shield.record_tracker_tick(9, 0, 0);
        assert_eq!(shield.total_blocked, 5);
        assert!(!shield.per_tab_blocked.contains_key(&9));

        // Saturation protects against overflow.
        shield.record_tracker_tick(7, u64::MAX, 4);
        assert_eq!(shield.subresource_blocked, u64::MAX);
        assert_eq!(shield.js_tracker_cookies_blocked, 6);
        assert_eq!(shield.total_blocked, u64::MAX);
        assert_eq!(shield.blocked_for_tab(7), u32::MAX);
    }
}
