use crate::browser::CookieItem;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CookieCategory {
    Essential,
    Functional,
    Tracker,
}

impl CookieCategory {
    pub fn label_tr(&self) -> &'static str {
        match self {
            Self::Essential => "Zorunlu",
            Self::Functional => "İşlevsel",
            Self::Tracker => "İzleyici",
        }
    }

    pub fn badge_class(&self) -> &'static str {
        match self {
            Self::Essential => "badge-ok",
            Self::Functional => "badge-warn",
            Self::Tracker => "badge-err",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CookiePolicyMode {
    EssentialOnly,
    #[default]
    StandardBlockTrackers,
    AllowAll,
}

impl CookiePolicyMode {
    pub const ALL: [Self; 3] = [Self::EssentialOnly, Self::StandardBlockTrackers, Self::AllowAll];

    pub fn key(&self) -> &'static str {
        match self {
            Self::EssentialOnly => "essential-only",
            Self::StandardBlockTrackers => "standard",
            Self::AllowAll => "allow-all",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "essential-only" => Some(Self::EssentialOnly),
            "standard" => Some(Self::StandardBlockTrackers),
            "allow-all" => Some(Self::AllowAll),
            _ => None,
        }
    }

    pub fn label_tr(&self) -> &'static str {
        match self {
            Self::EssentialOnly => "Yalnızca Zorunlu",
            Self::StandardBlockTrackers => "Standart (İzleyici Engelle)",
            Self::AllowAll => "Tümüne İzin Ver",
        }
    }

    pub fn description_tr(&self) -> &'static str {
        match self {
            Self::EssentialOnly => {
                "Yalnızca oturum, güvenlik, onay ve anti-bot için zorunlu çerezleri korur; işlevsel ve izleyici çerezlerini temizler."
            }
            Self::StandardBlockTrackers => {
                "Zorunlu ve birinci taraf işlevsel çerezleri korur; bilinen izleyici ve reklam çerezlerini otomatik temizler."
            }
            Self::AllowAll => {
                "Otomatik çerez temizliğini devre dışı bırakır; tüm çerezlere izin verilir."
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CookieCategoryCounts {
    pub essential: usize,
    pub functional: usize,
    pub tracker: usize,
}

const MULTI_PART_SUFFIXES: &[&str] = &[
    "co.uk", "com.tr", "org.tr", "gov.tr", "edu.tr", "co.jp", "com.au",
];

const COMPANION_HOSTS: &[&str] = &[
    "google.com",
    "youtube.com",
    "wikimedia.org",
    "wikipedia.org",
    "cloudflare.com",
    "googleapis.com",
    "gstatic.com",
];

const GOOGLE_YT_ESSENTIAL_NAMES: &[&str] = &[
    "SID",
    "HSID",
    "SSID",
    "APISID",
    "SAPISID",
    "SIDCC",
    "OSID",
    "LSID",
    "__Secure-1PSID",
    "__Secure-3PSID",
    "__Secure-1PAPISID",
    "__Secure-3PAPISID",
    "__Secure-1PSIDTS",
    "__Secure-3PSIDTS",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
    "__Secure-ENID",
    "__Secure-BUCKET",
    "LOGIN_INFO",
    "CONSENT",
    "SOCS",
    "AEC",
    "PREF",
    "YSC",
    "VISITOR_INFO1_LIVE",
    "VISITOR_PRIVACY_METADATA",
    "GPS",
    "NID",
    "DV",
];

const WIKIMEDIA_ESSENTIAL_NAMES: &[&str] = &[
    "WMF-Last-Access",
    "WMF-Last-Access-Global",
    "WMF-DP",
    "GeoIP",
    "NetworkProbeLimit",
];

const WIKIMEDIA_ESSENTIAL_SUFFIXES: &[&str] = &[
    "wikiSession",
    "wikiUserID",
    "wikiUserName",
    "wikiToken",
];

const CLOUDFLARE_ESSENTIAL_NAMES: &[&str] = &[
    "cf_clearance",
    "__cf_bm",
    "__cflb",
    "cf_ob_info",
    "cf_use_ob",
];

const MAX_SWEEP_DOMAIN_CACHE: usize = 2048;

const TRACKER_EXACT_NAMES: &[&str] = &[
    "_ga",
    "_gat",
    "_gid",
    "IDE",
    "DSID",
    "RUL",
    "test_cookie",
    "MUID",
    "fr",
    "uuid2",
    "anj",
    "tuuid",
    "1P_JAR",
];

const TRACKER_UNDERSCORE_PREFIXES: &[&str] = &[
    "_ga_",
    "_gat_",
    "_gcl_",
    "_gac_",
    "_fbp",
    "_fbc",
    "_uetvid",
    "_uetsid",
    "_ttp",
    "_tt_enable_cookie",
    "_hj",
    "__utm",
    "_clck",
    "_clsk",
    "_ym_",
    "_pin_unauth",
    "_rdt_uuid",
    "_scid",
    "_sctr",
    "__hssc",
    "__hssrc",
    "__hstc",
    "_mkto_trk",
    "_dc_gtm_",
    "_vwo_",
    "_vis_opt_",
];

fn normalize_domain_cow(domain: &str) -> Cow<'_, str> {
    let trimmed = domain.trim().trim_matches('.');
    if trimmed.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(trimmed.to_ascii_lowercase())
    } else {
        Cow::Borrowed(trimmed)
    }
}

fn registrable_domain_normalized<'a>(normalized: &'a str) -> Cow<'a, str> {
    if normalized.is_empty() {
        return Cow::Borrowed("");
    }
    if normalized.contains("..") {
        let labels: Vec<&str> = normalized.split('.').filter(|p| !p.is_empty()).collect();
        if labels.len() <= 2 {
            return Cow::Owned(labels.join("."));
        }
        if labels.len() == 4
            && labels
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        {
            return Cow::Owned(labels.join("."));
        }
        let last_two = format!("{}.{}", labels[labels.len() - 2], labels[labels.len() - 1]);
        if MULTI_PART_SUFFIXES.contains(&last_two.as_str()) {
            if labels.len() >= 3 {
                return Cow::Owned(format!("{}.{}", labels[labels.len() - 3], last_two));
            }
            return Cow::Owned(last_two);
        }
        return Cow::Owned(last_two);
    }

    let mut dots = normalized.rmatch_indices('.');
    let Some((last_dot, _)) = dots.next() else {
        return Cow::Borrowed(normalized);
    };
    let Some((prev_dot, _)) = dots.next() else {
        return Cow::Borrowed(normalized);
    };
    // 3+ labels without consecutive dots
    if let Some((third_dot, _)) = dots.next() {
        if dots.next().is_none() {
            let p1 = &normalized[..third_dot];
            let p2 = &normalized[third_dot + 1..prev_dot];
            let p3 = &normalized[prev_dot + 1..last_dot];
            let p4 = &normalized[last_dot + 1..];
            if !p1.is_empty()
                && !p2.is_empty()
                && !p3.is_empty()
                && !p4.is_empty()
                && p1.bytes().all(|b| b.is_ascii_digit())
                && p2.bytes().all(|b| b.is_ascii_digit())
                && p3.bytes().all(|b| b.is_ascii_digit())
                && p4.bytes().all(|b| b.is_ascii_digit())
            {
                return Cow::Borrowed(normalized);
            }
        }
        let last_two = &normalized[prev_dot + 1..];
        if MULTI_PART_SUFFIXES.contains(&last_two) {
            return Cow::Borrowed(&normalized[third_dot + 1..]);
        }
        return Cow::Borrowed(last_two);
    }
    // Exactly 3 labels
    let last_two = &normalized[prev_dot + 1..];
    if MULTI_PART_SUFFIXES.contains(&last_two) {
        Cow::Borrowed(normalized)
    } else {
        Cow::Borrowed(last_two)
    }
}

/// Host adını normalize edip yaygın çok parçalı uzantıları da kapsayan eTLD+1 döndürür.
pub fn registrable_domain(host: &str) -> String {
    let norm = normalize_domain_cow(host);
    registrable_domain_normalized(&norm).into_owned()
}

fn is_google_or_youtube_domain(reg_domain: &str) -> bool {
    matches!(
        reg_domain,
        "google.com"
            | "youtube.com"
            | "google.com.tr"
            | "google.co.uk"
            | "google.de"
            | "google.fr"
            | "google.co.jp"
            | "google.com.au"
    )
}

fn is_wikimedia_domain(reg_domain: &str) -> bool {
    matches!(
        reg_domain,
        "wikipedia.org" | "wikimedia.org" | "wikidata.org" | "wiktionary.org" | "mediawiki.org"
    )
}

fn is_companion_host(reg_domain: &str) -> bool {
    COMPANION_HOSTS.contains(&reg_domain)
}

fn normalize_domain_entry(domain: &str) -> String {
    domain.trim().trim_matches('.').to_ascii_lowercase()
}

fn allowlist_set_contains(allowlist: &HashSet<String>, norm_domain: &str) -> bool {
    if norm_domain.is_empty() || allowlist.is_empty() {
        return false;
    }
    let mut candidate = norm_domain;
    loop {
        if allowlist.contains(candidate) {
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

fn domain_matches_allowlist(norm_domain: &str, allowlist: &[String]) -> bool {
    if norm_domain.is_empty() || allowlist.is_empty() {
        return false;
    }
    allowlist.iter().any(|entry| {
        let trimmed = entry.trim().trim_matches('.');
        if trimmed.is_empty() {
            return false;
        }
        let norm_entry = normalize_domain_cow(trimmed);
        norm_domain == norm_entry.as_ref()
            || norm_domain
                .strip_suffix(norm_entry.as_ref())
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

fn starts_with_ignore_ascii_case(haystack: &[u8], needle_lower: &[u8]) -> bool {
    haystack.len() >= needle_lower.len()
        && haystack[..needle_lower.len()].eq_ignore_ascii_case(needle_lower)
}

fn has_generic_essential_substring(name: &str) -> bool {
    let bytes = name.as_bytes();
    let mut saw_auth = false;
    let mut saw_unauth = false;
    for i in 0..bytes.len() {
        match bytes[i] | 0x20 {
            b'c' => {
                let rest = &bytes[i..];
                if starts_with_ignore_ascii_case(rest, b"csrf")
                    || starts_with_ignore_ascii_case(rest, b"consent")
                    || starts_with_ignore_ascii_case(rest, b"connect.sid")
                {
                    return true;
                }
            }
            b'x' if starts_with_ignore_ascii_case(&bytes[i..], b"xsrf") => {
                return true;
            }
            b's' => {
                let rest = &bytes[i..];
                if starts_with_ignore_ascii_case(rest, b"session")
                    || starts_with_ignore_ascii_case(rest, b"sessid")
                {
                    return true;
                }
            }
            b'a' if !saw_auth && starts_with_ignore_ascii_case(&bytes[i..], b"auth") => {
                saw_auth = true;
            }
            b'u' if !saw_unauth && starts_with_ignore_ascii_case(&bytes[i..], b"unauth") => {
                saw_unauth = true;
            }
            _ => {}
        }
    }
    saw_auth && !saw_unauth
}

fn is_essential_name_for_reg(trimmed_name: &str, reg: &str) -> bool {
    if trimmed_name.is_empty() {
        return false;
    }

    // Cloudflare anti-bot ve yönlendirme çerezleri korunan herhangi bir sitede bulunabilir
    if matches!(trimmed_name.as_bytes()[0], b'c' | b'_')
        && CLOUDFLARE_ESSENTIAL_NAMES.contains(&trimmed_name)
    {
        return true;
    }

    // Google / YouTube giriş, onay, anti-bot ve oynatma çerezleri
    if is_google_or_youtube_domain(reg)
        && (trimmed_name.starts_with("ST-") || GOOGLE_YT_ESSENTIAL_NAMES.contains(&trimmed_name))
    {
        return true;
    }

    // Wikipedia / Wikimedia oturum ve yerel erişim çerezleri
    if is_wikimedia_domain(reg)
        && (trimmed_name.starts_with("centralauth_")
            || WIKIMEDIA_ESSENTIAL_NAMES.contains(&trimmed_name)
            || WIKIMEDIA_ESSENTIAL_SUFFIXES
                .iter()
                .any(|suffix| trimmed_name.ends_with(suffix)))
    {
        return true;
    }

    // Genel güvenlik / oturum / onay önek ve kalıpları
    if trimmed_name.starts_with("__Host-") {
        return true;
    }

    // Bilinen Hotjar (_hjSession...) ve Pinterest (_pin_unauth) izleyicileri
    // genel `session` / `auth` eşleşmesine yanlışlıkla takılmamalıdır.
    if trimmed_name.starts_with("_hj") {
        return false;
    }

    has_generic_essential_substring(trimmed_name)
}

fn is_tracker_name(trimmed_name: &str) -> bool {
    if TRACKER_EXACT_NAMES.contains(&trimmed_name) {
        return true;
    }
    let Some(&first) = trimmed_name.as_bytes().first() else {
        return false;
    };
    match first {
        b'_' => TRACKER_UNDERSCORE_PREFIXES
            .iter()
            .any(|prefix| trimmed_name.starts_with(prefix)),
        b'a' => trimmed_name.starts_with("ajs_") || trimmed_name.starts_with("amplitude_"),
        b'm' => trimmed_name.starts_with("mp_"),
        b'c' => trimmed_name.starts_with("cto_"),
        b'h' => trimmed_name.starts_with("hubspotutk"),
        b'F' => {
            trimmed_name.starts_with("FPLC")
                || trimmed_name.starts_with("FPID")
                || trimmed_name.starts_with("FPAU")
        }
        b'o' => trimmed_name.starts_with("optimizelyEndUserId"),
        b'p' => trimmed_name.starts_with("ph_"),
        b'l' => trimmed_name.starts_with("li_fat_id") || trimmed_name.starts_with("ln_or"),
        b'i' => trimmed_name.starts_with("intercom-id-"),
        _ => false,
    }
}

/// Tek bir süpürme turu için istisna listesini, hedef siteyi ve kalkanı önceden hazırlar.
pub struct PreparedCookieSweep {
    policy: CookiePolicyMode,
    site_registrable: Option<String>,
    allowlist: HashSet<String>,
    shield: crate::shield::PrivacyShield,
    blocked_host_cache: HashMap<String, bool>,
}

impl PreparedCookieSweep {
    pub fn new(
        policy: CookiePolicyMode,
        current_site_host: Option<&str>,
        allowlist: &[String],
    ) -> Self {
        let mut normalized_allowlist = HashSet::new();
        if policy != CookiePolicyMode::AllowAll {
            normalized_allowlist.reserve(allowlist.len());
            for entry in allowlist {
                let norm = normalize_domain_entry(entry);
                if !norm.is_empty() {
                    normalized_allowlist.insert(norm);
                }
            }
        }
        let site_registrable = if policy == CookiePolicyMode::StandardBlockTrackers {
            current_site_host
                .map(registrable_domain)
                .filter(|s| !s.is_empty())
        } else {
            None
        };
        Self {
            policy,
            site_registrable,
            allowlist: normalized_allowlist,
            shield: crate::shield::PrivacyShield::new(),
            blocked_host_cache: HashMap::new(),
        }
    }

    pub fn policy(&self) -> CookiePolicyMode {
        self.policy
    }

    fn is_blocked_host_cached(&mut self, norm_domain: &str) -> bool {
        if norm_domain.is_empty() {
            return false;
        }
        if let Some(&blocked) = self.blocked_host_cache.get(norm_domain) {
            return blocked;
        }
        let blocked = self.shield.is_blocked_host(norm_domain);
        if self.blocked_host_cache.len() < MAX_SWEEP_DOMAIN_CACHE {
            self.blocked_host_cache
                .insert(norm_domain.to_owned(), blocked);
        }
        blocked
    }

    pub fn classify(&mut self, name: &str, domain: &str) -> CookieCategory {
        let trimmed_name = name.trim();
        let norm_domain = normalize_domain_cow(domain);
        let reg = registrable_domain_normalized(&norm_domain);
        if is_essential_name_for_reg(trimmed_name, &reg) {
            CookieCategory::Essential
        } else if is_tracker_name(trimmed_name) || self.is_blocked_host_cached(&norm_domain) {
            CookieCategory::Tracker
        } else {
            CookieCategory::Functional
        }
    }

    pub fn should_purge(&mut self, name: &str, domain: &str) -> bool {
        if self.policy == CookiePolicyMode::AllowAll {
            return false;
        }
        let norm_domain = normalize_domain_cow(domain);
        if allowlist_set_contains(&self.allowlist, &norm_domain) {
            return false;
        }
        let trimmed_name = name.trim();
        let reg = registrable_domain_normalized(&norm_domain);
        if is_essential_name_for_reg(trimmed_name, &reg) {
            return false;
        }
        if is_tracker_name(trimmed_name) || self.is_blocked_host_cached(&norm_domain) {
            return true;
        }
        match self.policy {
            CookiePolicyMode::EssentialOnly => true,
            CookiePolicyMode::StandardBlockTrackers => {
                let Some(site_reg) = self.site_registrable.as_deref() else {
                    return false;
                };
                !norm_domain.is_empty()
                    && !reg.is_empty()
                    && reg.as_ref() != site_reg
                    && !is_companion_host(&reg)
            }
            CookiePolicyMode::AllowAll => false,
        }
    }
}

pub fn is_essential_cookie(name: &str, domain: &str) -> bool {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
        return false;
    }
    let norm_domain = normalize_domain_cow(domain);
    let reg = registrable_domain_normalized(&norm_domain);
    is_essential_name_for_reg(trimmed_name, &reg)
}

pub fn is_tracker_cookie(name: &str, domain: &str) -> bool {
    let trimmed_name = name.trim();
    let norm_domain = normalize_domain_cow(domain);
    let reg = registrable_domain_normalized(&norm_domain);
    if is_essential_name_for_reg(trimmed_name, &reg) {
        return false;
    }
    is_tracker_name(trimmed_name)
        || (!norm_domain.is_empty()
            && crate::shield::PrivacyShield::new().is_blocked_host(&norm_domain))
}

pub fn classify_cookie(
    name: &str,
    domain: &str,
    _current_site_host: Option<&str>,
) -> CookieCategory {
    let trimmed_name = name.trim();
    let norm_domain = normalize_domain_cow(domain);
    let reg = registrable_domain_normalized(&norm_domain);
    if is_essential_name_for_reg(trimmed_name, &reg) {
        CookieCategory::Essential
    } else if is_tracker_name(trimmed_name)
        || (!norm_domain.is_empty()
            && crate::shield::PrivacyShield::new().is_blocked_host(&norm_domain))
    {
        CookieCategory::Tracker
    } else {
        CookieCategory::Functional
    }
}

pub fn should_purge_cookie(
    name: &str,
    domain: &str,
    current_site_host: Option<&str>,
    policy: CookiePolicyMode,
    allowlist: &[String],
) -> bool {
    if policy == CookiePolicyMode::AllowAll {
        return false;
    }
    let norm_domain = normalize_domain_cow(domain);
    if domain_matches_allowlist(&norm_domain, allowlist) {
        return false;
    }
    let trimmed_name = name.trim();
    let reg = registrable_domain_normalized(&norm_domain);
    if is_essential_name_for_reg(trimmed_name, &reg) {
        return false;
    }
    if is_tracker_name(trimmed_name)
        || (!norm_domain.is_empty()
            && crate::shield::PrivacyShield::new().is_blocked_host(&norm_domain))
    {
        return true;
    }
    match policy {
        CookiePolicyMode::EssentialOnly => true,
        CookiePolicyMode::StandardBlockTrackers => {
            let Some(site) = current_site_host else {
                return false;
            };
            if norm_domain.is_empty() || site.trim().is_empty() {
                return false;
            }
            let site_reg = registrable_domain(site);
            !reg.is_empty()
                && !site_reg.is_empty()
                && reg.as_ref() != site_reg
                && !is_companion_host(&reg)
        }
        CookiePolicyMode::AllowAll => false,
    }
}

pub fn summarize_by_category(cookies: &[CookieItem]) -> CookieCategoryCounts {
    let mut sweep = PreparedCookieSweep::new(CookiePolicyMode::StandardBlockTrackers, None, &[]);
    let mut counts = CookieCategoryCounts::default();
    for cookie in cookies {
        match sweep.classify(&cookie.name, &cookie.domain) {
            CookieCategory::Essential => counts.essential += 1,
            CookieCategory::Functional => counts.functional += 1,
            CookieCategory::Tracker => counts.tracker += 1,
        }
    }
    counts
}

pub fn purge_tracker_cookies_in_memory(
    cookies: &mut Vec<CookieItem>,
    policy: CookiePolicyMode,
    allowlist: &[String],
) -> usize {
    if policy == CookiePolicyMode::AllowAll {
        return 0;
    }
    let mut sweep = PreparedCookieSweep::new(policy, None, allowlist);
    let before = cookies.len();
    cookies.retain(|c| !sweep.should_purge(&c.name, &c.domain));
    before - cookies.len()
}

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

pub fn same_cookie_domain(cookie_domain: &str, domain: &str) -> bool {
    !domain.trim().is_empty() && cookie_domain.trim().eq_ignore_ascii_case(domain.trim())
}

pub fn verified_removals(attempted: &[CookieItem], remaining: &[CookieItem]) -> usize {
    fn key(c: &CookieItem) -> (&str, String, &str) {
        (&c.name, c.domain.trim().to_ascii_lowercase(), &c.path)
    }
    // Count each identifiable key at most once. A successful API call alone
    // does not prove removal, and an absent domain cannot identify a store key.
    let mut pending: HashSet<_> = attempted.iter()
        .filter(|c| !c.domain.trim().is_empty())
        .map(key)
        .collect();
    for cookie in remaining {
        if pending.is_empty() {
            break;
        }
        pending.remove(&key(cookie));
    }
    pending.len()
}

pub fn remove_by_domain(cookies: &mut Vec<CookieItem>, domain: &str) -> usize {
    let target = domain.trim().to_ascii_lowercase();
    if target.is_empty() {
        return 0;
    }
    let before = cookies.len();
    cookies.retain(|c| !same_cookie_domain(&c.domain, &target));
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
    fn deletion_counts_only_confirmed_cookie_keys() {
        let a = cookie("a", "", "site.test", None);
        let b = cookie("b", "", "SITE.test", None);
        let other = cookie("a", "", "sub.site.test", None);
        assert_eq!(verified_removals(&[a,b.clone()], &[b,other]), 1);
        assert!(!same_cookie_domain("sub.site.test", "site.test"));
        let a = cookie("a", "", "SITE.test", None);
        let mut different_path = a.clone();
        different_path.path = "/other".into();
        let unknown = cookie("missing", "", "", None);
        assert_eq!(verified_removals(&[a.clone(), a.clone(), unknown], &[different_path]), 1);
        assert_eq!(verified_removals(&[a], &[cookie("a", "", " site.test ", None)]), 0);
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

    #[test]
    fn registrable_domain_handles_standard_and_multipart_suffixes() {
        assert_eq!(registrable_domain(".sub.example.com."), "example.com");
        assert_eq!(registrable_domain("WWW.EXAMPLE.COM"), "example.com");
        assert_eq!(registrable_domain("mail.google.com"), "google.com");
        assert_eq!(registrable_domain("shop.example.com.tr"), "example.com.tr");
        assert_eq!(registrable_domain("example.org.tr"), "example.org.tr");
        assert_eq!(registrable_domain("a.b.gov.tr"), "b.gov.tr");
        assert_eq!(registrable_domain("news.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(registrable_domain("www.example.co.jp"), "example.co.jp");
        assert_eq!(registrable_domain("portal.example.com.au"), "example.com.au");
        assert_eq!(registrable_domain("localhost"), "localhost");
        assert_eq!(registrable_domain("127.0.0.1"), "127.0.0.1");
        assert_eq!(registrable_domain("  .  "), "");
    }

    #[test]
    fn essential_cookies_preserved_for_google_youtube_wikipedia_cloudflare_and_generic() {
        // Google & YouTube zorunlu çerezleri
        for name in [
            "SID",
            "HSID",
            "SSID",
            "APISID",
            "SAPISID",
            "SIDCC",
            "OSID",
            "LSID",
            "__Secure-1PSID",
            "__Secure-3PSID",
            "__Secure-1PAPISID",
            "__Secure-3PAPISID",
            "__Secure-1PSIDTS",
            "__Secure-3PSIDTS",
            "__Secure-1PSIDCC",
            "__Secure-3PSIDCC",
            "__Secure-ENID",
            "__Secure-BUCKET",
            "LOGIN_INFO",
            "CONSENT",
            "SOCS",
            "AEC",
            "PREF",
            "YSC",
            "VISITOR_INFO1_LIVE",
            "VISITOR_PRIVACY_METADATA",
            "GPS",
            "NID",
            "DV",
            "ST-12345",
        ] {
            assert!(
                is_essential_cookie(name, ".google.com"),
                "Google essential failed: {name}"
            );
            assert!(
                !is_tracker_cookie(name, ".google.com"),
                "Google essential misclassified as tracker: {name}"
            );
            assert_eq!(
                classify_cookie(name, ".youtube.com", Some("youtube.com")),
                CookieCategory::Essential
            );
        }

        // Wikipedia / Wikimedia
        for name in [
            "WMF-Last-Access",
            "WMF-Last-Access-Global",
            "WMF-DP",
            "GeoIP",
            "NetworkProbeLimit",
            "centralauth_User",
            "enwikiSession",
            "trwikiUserID",
            "trwikiUserName",
            "enwikiToken",
        ] {
            assert!(
                is_essential_cookie(name, ".wikipedia.org"),
                "Wikipedia essential failed: {name}"
            );
            assert_eq!(
                classify_cookie(name, ".wikimedia.org", Some("wikipedia.org")),
                CookieCategory::Essential
            );
        }

        // Cloudflare çerezleri herhangi bir alan adında korunur
        for name in ["cf_clearance", "__cf_bm", "__cflb", "cf_ob_info", "cf_use_ob"] {
            assert!(is_essential_cookie(name, "korunansite.example"));
            assert!(!is_tracker_cookie(name, "korunansite.example"));
        }

        // Genel güvenlik / oturum / onay
        for name in [
            "__Host-id",
            "csrftoken",
            "XSRF-TOKEN",
            "my_session",
            "PHPSESSID",
            "JSESSIONID",
            "connect.sid",
            "auth_token",
            "cookieconsent_status",
            "OptanonConsent",
        ] {
            assert!(
                is_essential_cookie(name, "example.com"),
                "Generic essential failed: {name}"
            );
        }
    }

    #[test]
    fn tracker_cookies_detected_and_essential_always_wins() {
        for name in [
            "_ga",
            "_ga_XYZ123",
            "_gid",
            "_gat",
            "_gat_gtag_UA_1",
            "_gcl_au",
            "_gac_UA_1",
            "_fbp",
            "_fbc",
            "_uetvid",
            "_uetsid",
            "_ttp",
            "_tt_enable_cookie",
            "_hjid",
            "_hjSessionUser_999",
            "__utma",
            "ajs_anonymous_id",
            "mp_123_mixpanel",
            "amplitude_id",
            "cto_bundle",
            "_clck",
            "_clsk",
            "_ym_uid",
            "_pin_unauth",
            "_rdt_uuid",
            "_scid",
            "_sctr",
            "hubspotutk",
            "__hssc",
            "__hssrc",
            "__hstc",
            "_mkto_trk",
            "FPLC",
            "FPID",
            "FPAU",
            "_dc_gtm_UA-1",
            "_vwo_uuid_v2",
            "_vis_opt_s",
            "optimizelyEndUserId",
            "ph_abc_posthog",
            "li_fat_id",
            "ln_or",
            "intercom-id-xyz",
            "IDE",
            "DSID",
            "RUL",
            "test_cookie",
            "MUID",
            "fr",
            "uuid2",
            "anj",
            "tuuid",
            "1P_JAR",
        ] {
            assert!(
                is_tracker_cookie(name, "example.com"),
                "Tracker detection failed: {name}"
            );
            assert_eq!(
                classify_cookie(name, "example.com", Some("example.com")),
                CookieCategory::Tracker
            );
        }

        // İzleyici alan adı altındaki zorunlu olmayan çerezler izleyici sayılır
        assert!(is_tracker_cookie("custom_uid", ".doubleclick.net"));
        assert!(is_tracker_cookie("NID", ".doubleclick.net"));
        // Zorunlu çerez her zaman kazanır (engelli host olsa bile)
        assert!(!is_tracker_cookie("cf_clearance", ".doubleclick.net"));
        assert!(!is_tracker_cookie("csrftoken", ".google-analytics.com"));
        // Google üzerindeki _ga izleyicidir; SAPISID zorunludur
        assert!(is_tracker_cookie("_ga", ".google.com"));
        assert!(!is_tracker_cookie("SAPISID", ".google.com"));
        // Normal birinci taraf tercih çerezi işlevseldir
        assert_eq!(
            classify_cookie("theme", "example.com", Some("example.com")),
            CookieCategory::Functional
        );
        // `_gat` tam eşleşme, `_gat_` önek olduğu için `_gateway_*` yanlış pozitif olmamalı
        assert!(!is_tracker_cookie("_gateway_session", "example.com"));
        assert!(!is_tracker_cookie("_gateway_mode", "example.com"));
        assert_eq!(
            classify_cookie("_gateway_mode", "example.com", Some("example.com")),
            CookieCategory::Functional
        );
    }

    #[test]
    fn policy_modes_allowlist_and_third_party_rules_work() {
        let allowlist = vec!["trusted.example".to_string()];

        // AllowAll hiçbir çerezi silmez
        assert!(!should_purge_cookie(
            "_ga",
            "example.com",
            Some("example.com"),
            CookiePolicyMode::AllowAll,
            &[],
        ));

        // İstisna listesindeki alan adı ve alt alan adları korunur
        assert!(!should_purge_cookie(
            "_ga",
            ".sub.trusted.example",
            Some("example.com"),
            CookiePolicyMode::StandardBlockTrackers,
            &allowlist,
        ));
        assert!(!should_purge_cookie(
            "theme",
            "trusted.example",
            Some("example.com"),
            CookiePolicyMode::EssentialOnly,
            &allowlist,
        ));
        // Benzer sonek yanlışlıkla istisnaya girmemeli
        assert!(should_purge_cookie(
            "_ga",
            "nottrusted.example",
            Some("example.com"),
            CookiePolicyMode::StandardBlockTrackers,
            &allowlist,
        ));

        // StandardBlockTrackers
        assert!(!should_purge_cookie(
            "SAPISID",
            ".google.com",
            Some("youtube.com"),
            CookiePolicyMode::StandardBlockTrackers,
            &[],
        ));
        assert!(should_purge_cookie(
            "_fbp",
            "example.com",
            Some("example.com"),
            CookiePolicyMode::StandardBlockTrackers,
            &[],
        ));
        // Birinci taraf işlevsel korunur
        assert!(!should_purge_cookie(
            "lang",
            "sub.example.com",
            Some("example.com"),
            CookiePolicyMode::StandardBlockTrackers,
            &[],
        ));
        // Eşlik eden (companion) host işlevsel çerezleri korunur
        assert!(!should_purge_cookie(
            "ui_lang",
            "fonts.gstatic.com",
            Some("example.com"),
            CookiePolicyMode::StandardBlockTrackers,
            &[],
        ));
        // Üçüncü taraf işlevsel (companion olmayan) temizlenir
        assert!(should_purge_cookie(
            "widget_pref",
            "other-widget.net",
            Some("example.com"),
            CookiePolicyMode::StandardBlockTrackers,
            &[],
        ));
        // site_host None iken genel depo süpürmesi diğer sitelerin işlevsel çerezlerini korur
        assert!(!should_purge_cookie(
            "widget_pref",
            "other-widget.net",
            None,
            CookiePolicyMode::StandardBlockTrackers,
            &[],
        ));

        // EssentialOnly işlevsel çerezi siler, zorunluyu korur
        assert!(should_purge_cookie(
            "theme",
            "example.com",
            Some("example.com"),
            CookiePolicyMode::EssentialOnly,
            &[],
        ));
        assert!(!should_purge_cookie(
            "cf_clearance",
            "example.com",
            Some("example.com"),
            CookiePolicyMode::EssentialOnly,
            &[],
        ));
    }

    #[test]
    fn summarize_and_purge_in_memory_counts_accurately() {
        let mut cookies = vec![
            cookie("SAPISID", "", ".google.com", None),
            cookie("cf_clearance", "", "site.com", None),
            cookie("theme", "", "site.com", None),
            cookie("_ga", "", "site.com", None),
            cookie("IDE", "", ".doubleclick.net", None),
            cookie("_fbp", "", "trusted.com", None),
        ];

        let counts = summarize_by_category(&cookies);
        assert_eq!(
            counts,
            CookieCategoryCounts {
                essential: 2,
                functional: 1,
                tracker: 3,
            }
        );

        let allowlist = vec!["trusted.com".to_string()];
        let removed = purge_tracker_cookies_in_memory(
            &mut cookies,
            CookiePolicyMode::StandardBlockTrackers,
            &allowlist,
        );
        assert_eq!(removed, 2);
        let remaining: Vec<&str> = cookies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(remaining, vec!["SAPISID", "cf_clearance", "theme", "_fbp"]);

        let removed_more = purge_tracker_cookies_in_memory(
            &mut cookies,
            CookiePolicyMode::EssentialOnly,
            &allowlist,
        );
        assert_eq!(removed_more, 1);
        let remaining2: Vec<&str> = cookies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(remaining2, vec!["SAPISID", "cf_clearance", "_fbp"]);
    }

    #[test]
    fn prepared_cookie_sweep_matches_single_cookie_rules_at_scale() {
        let allowlist: Vec<String> = (0..100)
            .map(|i| format!(" .ALLOW-{i}.EXAMPLE. "))
            .chain(["   ".to_string(), "...".to_string()])
            .collect();
        let names = [
            "SAPISID",
            "cf_clearance",
            "CSRF_TOKEN",
            "theme",
            "unauth_flag",
            "auth_token",
            "_auth_unauth",
            "_hjSessionUser_1",
            "_ga",
            "_fbp",
            "FPLC",
            "intercom-id-9",
            "custom_uid",
            "_gateway_mode",
        ];
        let domains = [
            "site.example",
            ".sub.allow-7.example.",
            "notallow-7.example",
            ".google.com",
            "ads.doubleclick.net",
            "fonts.gstatic.com",
            "other-widget.net",
            "shop..sub.example.com.tr",
            "127.0.0.1",
            "",
        ];
        for policy in CookiePolicyMode::ALL {
            for site in [None, Some("site.example"), Some("shop.example.com.tr")] {
                let mut prepared = PreparedCookieSweep::new(policy, site, &allowlist);
                for name in names {
                    for domain in domains {
                        assert_eq!(
                            prepared.should_purge(name, domain),
                            should_purge_cookie(name, domain, site, policy, &allowlist),
                            "mismatch for policy={policy:?} site={site:?} name={name} domain={domain}"
                        );
                    }
                }
            }
        }

        // 5k cookies / 100 allowlist deterministic count verification
        let mut cookies = Vec::with_capacity(5_000);
        for i in 0..5_000usize {
            let domain = if i % 10 == 0 {
                format!(".sub.allow-{}.example.", i % 100)
            } else if i % 5 == 0 {
                ".doubleclick.net".to_string()
            } else {
                format!("site-{}.example", i % 50)
            };
            let name = match i % 4 {
                0 => "_ga",
                1 => "CSRF_token",
                2 => "theme",
                _ => "_fbp",
            };
            cookies.push(cookie(name, "", &domain, None));
        }
        let expected_kept = cookies
            .iter()
            .filter(|c| {
                !should_purge_cookie(
                    &c.name,
                    &c.domain,
                    None,
                    CookiePolicyMode::StandardBlockTrackers,
                    &allowlist,
                )
            })
            .count();
        let removed = purge_tracker_cookies_in_memory(
            &mut cookies,
            CookiePolicyMode::StandardBlockTrackers,
            &allowlist,
        );
        assert_eq!(cookies.len(), expected_kept);
        assert_eq!(removed, 5_000 - expected_kept);
    }

    #[test]
    fn policy_mode_keys_and_labels_roundtrip() {
        for mode in CookiePolicyMode::ALL {
            assert_eq!(CookiePolicyMode::from_key(mode.key()), Some(mode));
            assert!(!mode.label_tr().is_empty());
            assert!(!mode.description_tr().is_empty());
        }
        assert_eq!(CookiePolicyMode::from_key("invalid"), None);
        assert_eq!(
            CookieCategory::Essential.badge_class(),
            "badge-ok"
        );
        assert_eq!(
            CookieCategory::Functional.badge_class(),
            "badge-warn"
        );
        assert_eq!(
            CookieCategory::Tracker.badge_class(),
            "badge-err"
        );
        assert_eq!(CookieCategory::Essential.label_tr(), "Zorunlu");
        assert_eq!(CookieCategory::Functional.label_tr(), "İşlevsel");
        assert_eq!(CookieCategory::Tracker.label_tr(), "İzleyici");
    }
}
