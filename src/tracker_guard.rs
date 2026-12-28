//! Faz 8B: İstemci tarafı Tracker Guard (fetch / XHR / sendBeacon / izleyici çerezi engelleme),
//! GPC/DNT sinyali ve WebView2 gizlilik tercihleri (`Preferences`) yöneticisi.

use std::path::{Path, PathBuf};

/// Tek bir `tracker-blocked` IPC mesajında kabul edilen en yüksek sayaç değeri.
pub const MAX_TRACKER_TICK_BATCH: u64 = 64;

/// Güvenli izin listesi (hiçbir koşulda engellenmez; alt alan adları dahil).
const SAFE_ALLOW_HOSTS: &[&str] = &[
    "googlevideo.com",
    "ytimg.com",
    "ggpht.com",
    "wikimedia.org",
    "wikipedia.org",
    "1.1.1.1",
    "cloudflare-dns.com",
    "accounts.google.com",
    "gstatic.com",
    "fonts.googleapis.com",
];

/// YouTube üzerinde asla engellenmeyecek zorunlu oynatma/gezinme yol önekleri.
const YOUTUBE_SAFE_PATHS: &[&str] = &[
    "/watch",
    "/s/player/",
    "/youtubei/v1/player",
    "/youtubei/v1/next",
    "/youtubei/v1/browse",
    "/youtubei/v1/search",
    "/api/timedtext",
    "/api/stats/playback",
    "/api/stats/watchtime",
];

/// YouTube üzerinde engellenen aynı-kökenli reklam/telemetri yol önekleri.
const YOUTUBE_BLOCKED_PATHS: &[&str] = &[
    "/api/stats/ads",
    "/api/stats/atr",
    "/pagead/",
    "/ptracking",
    "/get_midroll_info",
    "/youtubei/v1/log_event",
];

/// Google üzerinde asla engellenmeyecek arama/otomatik tamamlama yol önekleri.
const GOOGLE_SAFE_PATHS: &[&str] = &["/search", "/complete/"];

/// Google üzerinde engellenen aynı-kökenli reklam/telemetri yol önekleri.
const GOOGLE_BLOCKED_PATHS: &[&str] = &["/pagead/", "/gen_204", "/client_204", "/csi"];

/// Gelen IPC sayaç artışını `MAX_TRACKER_TICK_BATCH` ile sınırlar.
pub fn clamp_tracker_tick(n: u64) -> u64 {
    n.min(MAX_TRACKER_TICK_BATCH)
}

fn is_http_or_https(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        || trimmed
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
}

/// `tracker-blocked` IPC mesajının yalnızca gerçek `http://` veya `https://` sayfa/sekme
/// çiftinden gelmesini zorunlu kılar (`about:`, `file:`, `data:`, boş, `None` reddedilir).
pub fn is_authorized_tracker_ipc(source_url: &str, tab_url: Option<&str>) -> bool {
    let Some(tab) = tab_url else {
        return false;
    };
    is_http_or_https(source_url) && is_http_or_https(tab)
}

fn host_matches_domain(host: &str, domain: &str) -> bool {
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

fn parse_request_url(raw_url: &str, page_host: Option<&str>) -> Option<url::Url> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        return Some(parsed);
    }
    if trimmed.starts_with("//") {
        return url::Url::parse(&format!("https:{trimmed}")).ok();
    }
    let host = page_host?.trim().trim_end_matches('.');
    if host.is_empty() {
        return None;
    }
    let base = if host.contains("://") {
        url::Url::parse(host).ok()?
    } else {
        url::Url::parse(&format!("https://{host}/")).ok()?
    };
    base.join(trimmed).ok()
}

/// Verilen istek URL'sinin güvenli izin listesi dikkate alınarak izleyici/reklam olarak
/// engellenip engellenmeyeceğini döndürür.
pub fn is_tracker_request_url(url: &str, page_host: Option<&str>) -> bool {
    let Some(parsed) = parse_request_url(url, page_host) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(raw_host) = parsed.host_str() else {
        return false;
    };
    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    let path = parsed.path().to_ascii_lowercase();

    // 1. Güvenli izin listesi HER ZAMAN önce değerlendirilir (sıfır yanlış pozitif).
    if SAFE_ALLOW_HOSTS
        .iter()
        .any(|allowed| host_matches_domain(&host, allowed))
    {
        return false;
    }
    if host_matches_domain(&host, "youtube.com")
        && YOUTUBE_SAFE_PATHS.iter().any(|p| path.starts_with(p))
    {
        return false;
    }
    if host_matches_domain(&host, "google.com")
        && GOOGLE_SAFE_PATHS.iter().any(|p| path.starts_with(p))
    {
        return false;
    }

    // 2. PrivacyShield yerleşik alan adı listesi (`O(labels)`).
    if crate::shield::PrivacyShield::new().is_blocked_host(&host) {
        return true;
    }

    // 3. Aynı-kökenli bilinen reklam/telemetri yolları.
    if host_matches_domain(&host, "youtube.com")
        && YOUTUBE_BLOCKED_PATHS.iter().any(|p| path.starts_with(p))
    {
        return true;
    }
    if host_matches_domain(&host, "google.com")
        && GOOGLE_BLOCKED_PATHS.iter().any(|p| path.starts_with(p))
    {
        return true;
    }

    false
}

/// Sayfaya enjekte edilen hafif Tracker Guard (ES2019+, sıfır dış bağımlılık).
///
/// `block_tracker_cookies` `true` olduğunda `Document.prototype.cookie` yazıcısı
/// yalnızca kesin izleyici çerez adlarını sessizce düşürür; oturum çerezlerine dokunmaz.
pub fn tracker_guard_script(block_tracker_cookies: bool) -> String {
    let cookie_block_js = if block_tracker_cookies {
        COOKIE_BLOCKER_JS
    } else {
        ""
    };
    TRACKER_GUARD_TEMPLATE.replace("/*__COOKIE_BLOCKER__*/", cookie_block_js)
}

const COOKIE_BLOCKER_JS: &str = r#"
  var TRACKER_COOKIE_PREFIXES = [
    '_ga_', '_gid', '_gat_', '_gcl_', '_gac_',
    '_fbp', '_fbc', '_uetvid', '_uetsid', '_ttp', '_tt_enable_cookie',
    '_hj', '__utm', 'ajs_', 'mp_', 'amplitude_', 'cto_',
    '_clck', '_clsk', '_ym_', '_pin_unauth', '_rdt_uuid',
    '_scid', '_sctr', 'hubspotutk', '__hssc', '__hssrc', '__hstc',
    '_mkto_trk', 'FPLC', 'FPID', 'FPAU', '_dc_gtm_', '_vwo_',
    '_vis_opt_', 'intercom-id-'
  ];
  var TRACKER_COOKIE_EXACT = new Set([
    '_ga', '_gat', 'optimizelyEndUserId', 'IDE', 'DSID', 'RUL', 'test_cookie',
    'MUID', 'uuid2', 'anj', 'tuuid', 'li_fat_id', 'ln_or', '1P_JAR'
  ]);
  function isTrackerCookieName(name) {
    if (TRACKER_COOKIE_EXACT.has(name)) return true;
    for (var i = 0; i < TRACKER_COOKIE_PREFIXES.length; i++) {
      if (name.indexOf(TRACKER_COOKIE_PREFIXES[i]) === 0) return true;
    }
    return false;
  }
  try {
    var cookieDesc = Object.getOwnPropertyDescriptor(Document.prototype, 'cookie');
    if (cookieDesc && typeof cookieDesc.get === 'function' && typeof cookieDesc.set === 'function') {
      var origCookieGet = cookieDesc.get;
      var origCookieSet = cookieDesc.set;
      Object.defineProperty(Document.prototype, 'cookie', {
        configurable: true,
        enumerable: cookieDesc.enumerable,
        get: function () {
          return origCookieGet.call(this);
        },
        set: function (val) {
          try {
            var raw = String(val);
            var eq = raw.indexOf('=');
            var name = (eq === -1 ? raw : raw.slice(0, eq)).trim();
            if (name && isTrackerCookieName(name)) {
              recordCookie();
              return;
            }
          } catch (e) {}
          return origCookieSet.call(this, val);
        }
      });
    }
  } catch (e) {}
"#;

const TRACKER_GUARD_TEMPLATE: &str = r#"(function () {
  if (!/^https?:$/i.test(window.location.protocol)) return;
  if (window.__oxiTrackerGuardInstalled) return;
  window.__oxiTrackerGuardInstalled = true;

  try {
    Object.defineProperty(navigator, 'globalPrivacyControl', {
      get: function () { return true; },
      configurable: false
    });
  } catch (e) {}
  try {
    Object.defineProperty(navigator, 'doNotTrack', {
      get: function () { return '1'; },
      configurable: false
    });
  } catch (e) {}

  var SAFE_HOSTS = new Set([
    'googlevideo.com', 'ytimg.com', 'ggpht.com',
    'wikimedia.org', 'wikipedia.org',
    '1.1.1.1', 'cloudflare-dns.com',
    'accounts.google.com', 'gstatic.com', 'fonts.googleapis.com'
  ]);
  var YT_SAFE_PATHS = [
    '/watch', '/s/player/', '/youtubei/v1/player', '/youtubei/v1/next',
    '/youtubei/v1/browse', '/youtubei/v1/search', '/api/timedtext',
    '/api/stats/playback', '/api/stats/watchtime'
  ];
  var YT_BLOCKED_PATHS = [
    '/api/stats/ads', '/api/stats/atr', '/pagead/',
    '/ptracking', '/get_midroll_info', '/youtubei/v1/log_event'
  ];
  var GOOGLE_SAFE_PATHS = ['/search', '/complete/'];
  var GOOGLE_BLOCKED_PATHS = ['/pagead/', '/gen_204', '/client_204', '/csi'];
  var TRACKER_HOSTS = new Set([
    'doubleclick.net', 'googlesyndication.com', 'google-analytics.com',
    'googletagmanager.com', 'facebook.net', 'connect.facebook.net',
    'adservice.google.com', 'ads.yahoo.com', 'taboola.com', 'outbrain.com',
    'criteo.com', 'scorecardresearch.com', 'hotjar.com', 'mixpanel.com',
    'segment.io', 'amazon-adsystem.com', 'adnxs.com', 'pubmatic.com',
    'rubiconproject.com', 'openx.net',
    '2mdn.net', 'adcolony.com', 'addthis.com', 'adform.net', 'admob.com',
    'adroll.com', 'adsafeprotected.com', 'adsrvr.org', 'adtechus.com',
    'advertising.com', 'amplitude.com', 'analytics.tiktok.com',
    'analytics.twitter.com', 'applovin.com', 'appsflyer.com', 'bat.bing.com',
    'bidswitch.net', 'bounceexchange.com', 'braze.com', 'branch.io',
    'casalemedia.com', 'chartbeat.com', 'chartbeat.net', 'clicktale.net',
    'clarity.ms', 'contextweb.com', 'crazyegg.com', 'crwdcntrl.net',
    'ct.pinterest.com', 'demdex.net', 'doubleverify.com', 'everesttech.net',
    'exelator.com', 'fullstory.com', 'googleadservices.com',
    'heapanalytics.com', 'imrworldwide.com', 'indexww.com', 'innovid.com',
    'krxd.net', 'lijit.com', 'liveintent.com', 'mathtag.com', 'media.net',
    'mgid.com', 'moatads.com', 'mouseflow.com', 'newrelic.com', 'omtrdc.net',
    'parsely.com', 'quantserve.com', 'revcontent.com', 'rlcdn.com',
    'sharethrough.com', 'smartadserver.com', 'spotxchange.com',
    'stickyadstv.com', 'teads.tv', 'triplelift.com', 'yieldmo.com',
    'zemanta.com',
    'sentry.io', 'browser-intake-datadoghq.com', 'bam.nr-data.net',
    'px.ads.linkedin.com', 'snap.licdn.com', 'sc-static.net',
    'tr.facebook.com', 'pixel.facebook.com', 'pagead2.googlesyndication.com',
    'stats.g.doubleclick.net', 'log.pinterest.com', 'trk.pinterest.com',
    'events.reddit.com', 'alb.reddit.com'
  ]);

  function hostInSet(host, set) {
    var c = host;
    while (c) {
      if (set.has(c)) return true;
      var dot = c.indexOf('.');
      if (dot === -1) break;
      c = c.slice(dot + 1);
    }
    return false;
  }

  function isSubdomainOf(host, domain) {
    return host === domain ||
      (host.length > domain.length && host.slice(-domain.length - 1) === '.' + domain);
  }

  function startsWithAny(path, prefixes) {
    for (var i = 0; i < prefixes.length; i++) {
      if (path.indexOf(prefixes[i]) === 0) return true;
    }
    return false;
  }

  function isTrackerUrl(rawUrl) {
    if (rawUrl === null || rawUrl === undefined) return false;
    var parsed;
    try {
      parsed = new URL(String(rawUrl), window.location.href);
    } catch (e) {
      return false;
    }
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return false;
    var host = parsed.hostname.toLowerCase().replace(/\.+$/, '');
    if (!host) return false;
    var path = parsed.pathname.toLowerCase();

    if (hostInSet(host, SAFE_HOSTS)) return false;
    if (isSubdomainOf(host, 'youtube.com') && startsWithAny(path, YT_SAFE_PATHS)) return false;
    if (isSubdomainOf(host, 'google.com') && startsWithAny(path, GOOGLE_SAFE_PATHS)) return false;

    if (hostInSet(host, TRACKER_HOSTS)) return true;
    if (isSubdomainOf(host, 'youtube.com') && startsWithAny(path, YT_BLOCKED_PATHS)) return true;
    if (isSubdomainOf(host, 'google.com') && startsWithAny(path, GOOGLE_BLOCKED_PATHS)) return true;
    return false;
  }

  var pendingReq = 0;
  var pendingCookie = 0;
  var flushTimer = null;

  function scheduleFlush() {
    if (flushTimer !== null) return;
    flushTimer = setTimeout(function () {
      flushTimer = null;
      var r = pendingReq;
      var c = pendingCookie;
      if (r > 0 || c > 0) {
        pendingReq = 0;
        pendingCookie = 0;
        try {
          if (window.ipc && typeof window.ipc.postMessage === 'function') {
            window.ipc.postMessage(JSON.stringify({
              kind: 'tracker-blocked',
              blocked_requests: r,
              blocked_cookies: c
            }));
          }
        } catch (e) {}
      }
    }, 1000);
  }

  function recordReq() {
    pendingReq += 1;
    scheduleFlush();
  }

  function recordCookie() {
    pendingCookie += 1;
    scheduleFlush();
  }

  try {
    if (typeof navigator.sendBeacon === 'function') {
      var origBeacon = navigator.sendBeacon;
      navigator.sendBeacon = function (url) {
        try {
          if (isTrackerUrl(url)) {
            recordReq();
            return true;
          }
        } catch (e) {}
        return origBeacon.apply(this, arguments);
      };
    }
  } catch (e) {}

  try {
    if (typeof window.fetch === 'function') {
      var origFetch = window.fetch;
      window.fetch = function (input) {
        try {
          var reqUrl = '';
          if (typeof input === 'string') {
            reqUrl = input;
          } else if (input && typeof input.url === 'string') {
            reqUrl = input.url;
          } else if (input && typeof input.toString === 'function') {
            reqUrl = input.toString();
          }
          if (reqUrl && isTrackerUrl(reqUrl)) {
            recordReq();
            return Promise.resolve(new Response('', { status: 204, statusText: 'No Content' }));
          }
        } catch (e) {}
        return origFetch.apply(this, arguments);
      };
    }
  } catch (e) {}

  try {
    if (typeof XMLHttpRequest === 'function' && XMLHttpRequest.prototype) {
      var origOpen = XMLHttpRequest.prototype.open;
      var origSend = XMLHttpRequest.prototype.send;
      var origSetHeader = XMLHttpRequest.prototype.setRequestHeader;
      var origAbort = XMLHttpRequest.prototype.abort;

      XMLHttpRequest.prototype.open = function (method, url) {
        try {
          this.__oxiBlocked = isTrackerUrl(url);
          this.__oxiBlockedAsync = arguments.length < 3 ? true : Boolean(arguments[2]);
        } catch (e) {
          this.__oxiBlocked = false;
        }
        if (this.__oxiBlocked) {
          return;
        }
        if (this.__oxiHadBlockedProps) {
          try {
            delete this.readyState;
            delete this.status;
            delete this.statusText;
            delete this.responseText;
            delete this.response;
          } catch (e) {}
          this.__oxiHadBlockedProps = false;
        }
        return origOpen.apply(this, arguments);
      };

      if (typeof origSetHeader === 'function') {
        XMLHttpRequest.prototype.setRequestHeader = function () {
          if (this.__oxiBlocked) return;
          return origSetHeader.apply(this, arguments);
        };
      }

      if (typeof origAbort === 'function') {
        XMLHttpRequest.prototype.abort = function () {
          if (this.__oxiBlocked) {
            this.__oxiBlocked = false;
            return;
          }
          return origAbort.apply(this, arguments);
        };
      }

      XMLHttpRequest.prototype.send = function () {
        if (this.__oxiBlocked) {
          recordReq();
          var xhr = this;
          try {
            Object.defineProperty(xhr, 'readyState', { value: 4, configurable: true });
            Object.defineProperty(xhr, 'status', { value: 204, configurable: true });
            Object.defineProperty(xhr, 'statusText', { value: 'No Content', configurable: true });
            Object.defineProperty(xhr, 'responseText', { value: '', configurable: true });
            Object.defineProperty(xhr, 'response', { value: '', configurable: true });
            xhr.__oxiHadBlockedProps = true;
          } catch (e) {}
          var dispatch = function () {
            try {
              if (typeof xhr.onreadystatechange === 'function') xhr.onreadystatechange();
            } catch (e) {}
            try {
              xhr.dispatchEvent(new Event('readystatechange'));
              xhr.dispatchEvent(new Event('load'));
              xhr.dispatchEvent(new Event('loadend'));
            } catch (e) {}
          };
          if (xhr.__oxiBlockedAsync === false) {
            dispatch();
          } else {
            setTimeout(dispatch, 0);
          }
          return;
        }
        return origSend.apply(this, arguments);
      };
    }
  } catch (e) {}
/*__COOKIE_BLOCKER__*/
})();"#;

/// WebView2 `EBWebView\Default\Preferences` dosyasına 3. taraf çerez engelleme, DNT ve
/// Privacy Sandbox kapatma tercihlerini mevcut tüm anahtarları koruyarak atomik yazar.
pub fn apply_privacy_prefs_to_webview(
    webview_data_dir: &Path,
    block_third_party_cookies: bool,
) -> Result<PathBuf, String> {
    let default_dir = webview_data_dir.join("EBWebView").join("Default");
    let prefs_path = default_dir.join("Preferences");
    let desired_mode = u64::from(block_third_party_cookies);

    let mut root = match std::fs::read_to_string(&prefs_path) {
        Ok(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(serde_json::Value::Object(map)) => {
                let profile_matches = map
                    .get("profile")
                    .and_then(|v| v.as_object())
                    .is_some_and(|p| {
                        p.get("cookie_controls_mode").and_then(|v| v.as_u64())
                            == Some(desired_mode)
                            && p.get("block_third_party_cookies").and_then(|v| v.as_bool())
                                == Some(block_third_party_cookies)
                    });
                let dnt_matches = map.get("enable_do_not_track").and_then(|v| v.as_bool())
                    == Some(true);
                let ps_matches = map
                    .get("privacy_sandbox")
                    .and_then(|v| v.as_object())
                    .and_then(|ps| ps.get("m1"))
                    .and_then(|v| v.as_object())
                    .is_some_and(|m1| {
                        m1.get("topics_enabled").and_then(|v| v.as_bool()) == Some(false)
                            && m1.get("fledge_enabled").and_then(|v| v.as_bool()) == Some(false)
                            && m1.get("ad_measurement_enabled").and_then(|v| v.as_bool())
                                == Some(false)
                    });
                if profile_matches && dnt_matches && ps_matches {
                    return Ok(prefs_path);
                }
                map
            }
            _ => serde_json::Map::new(),
        },
        Err(_) => serde_json::Map::new(),
    };

    std::fs::create_dir_all(&default_dir)
        .map_err(|e| format!("WebView2 Preferences dizini oluşturulamadı: {e}"))?;

    let mut profile_obj = root
        .get("profile")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    profile_obj.insert(
        "cookie_controls_mode".to_string(),
        serde_json::json!(desired_mode),
    );
    profile_obj.insert(
        "block_third_party_cookies".to_string(),
        serde_json::json!(block_third_party_cookies),
    );
    root.insert("profile".to_string(), serde_json::Value::Object(profile_obj));

    root.insert("enable_do_not_track".to_string(), serde_json::json!(true));

    let mut ps_obj = root
        .get("privacy_sandbox")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mut m1_obj = ps_obj
        .get("m1")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    m1_obj.insert("topics_enabled".to_string(), serde_json::json!(false));
    m1_obj.insert("fledge_enabled".to_string(), serde_json::json!(false));
    m1_obj.insert(
        "ad_measurement_enabled".to_string(),
        serde_json::json!(false),
    );
    ps_obj.insert("m1".to_string(), serde_json::Value::Object(m1_obj));
    root.insert(
        "privacy_sandbox".to_string(),
        serde_json::Value::Object(ps_obj),
    );

    let bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
        .map_err(|e| format!("Preferences JSON serileştirilemedi: {e}"))?;
    crate::crypto::write_file_atomic(&prefs_path, &bytes, false)?;
    Ok(prefs_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard {
        dir: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let dir = std::env::temp_dir()
                .join(format!("oxibrowser-tracker-test-{prefix}-{pid}-{seq}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("geçici test dizini oluşturulmalı");
            Self { dir }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn youtube_playback_video_and_thumbnails_are_never_blocked() {
        for url in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/s/player/abc123/player_ias.vflset/tr_TR/base.js",
            "https://www.youtube.com/youtubei/v1/player?key=abc",
            "https://www.youtube.com/youtubei/v1/next?key=abc",
            "https://www.youtube.com/youtubei/v1/browse?key=abc",
            "https://www.youtube.com/youtubei/v1/search?key=abc",
            "https://www.youtube.com/api/timedtext?v=123",
            "https://www.youtube.com/api/stats/playback?cl=1",
            "https://www.youtube.com/api/stats/watchtime?ns=yt",
            "https://rr1---sn-abcd.googlevideo.com/videoplayback?expire=999",
            "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg",
            "https://yt3.ggpht.com/ytc/avatar=s88",
        ] {
            assert!(
                !is_tracker_request_url(url, Some("www.youtube.com")),
                "YouTube temel URL yanlışlıkla engellendi: {url}"
            );
        }
        assert!(!is_tracker_request_url(
            "/api/stats/playback?ns=yt",
            Some("www.youtube.com")
        ));
    }

    #[test]
    fn google_search_login_wikipedia_and_cloudflare_are_never_blocked() {
        for url in [
            "https://www.google.com/search?q=oxibrowser",
            "https://www.google.com/complete/search?q=oxi",
            "https://accounts.google.com/ServiceLogin?hl=tr",
            "https://www.gstatic.com/images/branding/product/2x/logo.png",
            "https://fonts.googleapis.com/css2?family=Inter:wght@400;600",
            "https://en.wikipedia.org/wiki/Rust_(programming_language)",
            "https://upload.wikimedia.org/wikipedia/commons/thumb/a.png",
            "https://1.1.1.1/help",
            "https://cloudflare-dns.com/dns-query?name=example.com",
        ] {
            assert!(
                !is_tracker_request_url(url, None),
                "Güvenli URL yanlışlıkla engellendi: {url}"
            );
        }
    }

    #[test]
    fn tracker_domains_and_same_origin_ad_paths_are_blocked() {
        for (url, page_host) in [
            ("https://www.google-analytics.com/g/collect?v=2", Some("example.com")),
            ("https://stats.g.doubleclick.net/r/collect", Some("example.com")),
            ("https://adservice.google.com/adsid/google/ui", Some("www.google.com")),
            ("https://sentry.io/api/123/envelope/", Some("app.example.com")),
            ("https://o1.ingest.sentry.io/api/99/store/", None),
            ("https://browser-intake-datadoghq.com/api/v2/rum", None),
            ("https://px.ads.linkedin.com/collect", None),
            ("https://tr.facebook.com/tr/?id=1", None),
            ("https://events.reddit.com/v2/a", None),
            ("https://www.youtube.com/api/stats/ads?ns=yt", Some("www.youtube.com")),
            ("/api/stats/ads?ns=yt", Some("www.youtube.com")),
            ("/api/stats/atr?ns=yt", Some("www.youtube.com")),
            ("/pagead/adview?ai=1", Some("www.youtube.com")),
            ("/ptracking?ei=1", Some("www.youtube.com")),
            ("/get_midroll_info?v=1", Some("www.youtube.com")),
            ("/youtubei/v1/log_event", Some("www.youtube.com")),
            ("https://www.google.com/pagead/1p-user-list/", Some("www.google.com")),
            ("/gen_204?atyp=i", Some("www.google.com")),
            ("/client_204?ct=1", Some("www.google.com")),
            ("/csi?v=3", Some("www.google.com")),
            ("//doubleclick.net/pixel.gif", Some("example.com")),
        ] {
            assert!(
                is_tracker_request_url(url, page_host),
                "İzleyici/reklam URL engellenmedi: {url} (page_host={page_host:?})"
            );
        }

        // Non-HTTP(S) schemes must never be flagged as tracker requests.
        assert!(!is_tracker_request_url("data:image/gif;base64,R0lGODlh", None));
        assert!(!is_tracker_request_url("about:blank", None));
        assert!(!is_tracker_request_url("javascript:void(0)", None));
        assert!(!is_tracker_request_url("", Some("www.youtube.com")));
    }

    #[test]
    fn tracker_guard_script_invariants_and_cookie_toggle() {
        let with_cookies = tracker_guard_script(true);
        let without_cookies = tracker_guard_script(false);

        for script in [&with_cookies, &without_cookies] {
            assert!(script.contains("if (!/^https?:$/i.test(window.location.protocol)) return;"));
            assert!(script.contains("window.__oxiTrackerGuardInstalled"));
            assert!(script.contains("globalPrivacyControl"));
            assert!(script.contains("doNotTrack"));
            assert!(script.contains("navigator.sendBeacon"));
            assert!(script.contains("window.fetch"));
            assert!(script.contains("XMLHttpRequest.prototype.open"));
            assert!(script.contains("XMLHttpRequest.prototype.send"));
            assert!(script.contains("kind: 'tracker-blocked'"));
            assert!(script.contains("1000"));
            assert!(script.contains("googlevideo.com"));
            assert!(script.contains("status: 204"));
        }

        assert!(with_cookies.contains("Object.getOwnPropertyDescriptor(Document.prototype, 'cookie')"));
        let prefixes_block = with_cookies
            .split("TRACKER_COOKIE_PREFIXES = [")
            .nth(1)
            .and_then(|s| s.split("];").next())
            .expect("TRACKER_COOKIE_PREFIXES bloğu bulunmalı");
        let exact_block = with_cookies
            .split("TRACKER_COOKIE_EXACT = new Set([")
            .nth(1)
            .and_then(|s| s.split("]);").next())
            .expect("TRACKER_COOKIE_EXACT bloğu bulunmalı");
        assert!(prefixes_block.contains("'_ga_'"));
        assert!(!prefixes_block.contains("'_ga',"));
        assert!(exact_block.contains("'_ga'"));
        assert!(prefixes_block.contains("'_gat_'"));
        assert!(!prefixes_block.contains("'_gat',"));
        assert!(exact_block.contains("'_gat'"));
        assert!(exact_block.contains("'IDE'"));
        assert!(exact_block.contains("'1P_JAR'"));
        assert!(!with_cookies.contains("'VISITOR_INFO1_LIVE'"));
        assert!(!with_cookies.contains("'LOGIN_INFO'"));
        assert!(!with_cookies.contains("'cf_clearance'"));

        assert!(!without_cookies.contains("Document.prototype, 'cookie'"));
        assert!(!without_cookies.contains("TRACKER_COOKIE_PREFIXES"));
    }

    #[test]
    fn authorization_and_clamp_helpers_work_strictly() {
        assert_eq!(clamp_tracker_tick(0), 0);
        assert_eq!(clamp_tracker_tick(12), 12);
        assert_eq!(clamp_tracker_tick(MAX_TRACKER_TICK_BATCH), 64);
        assert_eq!(clamp_tracker_tick(9999), MAX_TRACKER_TICK_BATCH);

        assert!(is_authorized_tracker_ipc(
            "https://example.com/page",
            Some("https://example.com/page")
        ));
        assert!(is_authorized_tracker_ipc(
            "  HTTP://example.com/ ",
            Some("HTTPS://example.com/")
        ));
        assert!(!is_authorized_tracker_ipc(
            "about:settings",
            Some("about:settings")
        ));
        assert!(!is_authorized_tracker_ipc(
            "file:///C:/evil.html",
            Some("https://example.com/")
        ));
        assert!(!is_authorized_tracker_ipc(
            "data:text/html,<script>",
            Some("https://example.com/")
        ));
        assert!(!is_authorized_tracker_ipc(
            "https://example.com/",
            Some("about:welcome")
        ));
        assert!(!is_authorized_tracker_ipc("https://example.com/", None));
        assert!(!is_authorized_tracker_ipc("", Some("https://example.com/")));
    }

    #[test]
    fn apply_privacy_prefs_preserves_existing_keys_and_handles_malformed_json() {
        let guard = TempDirGuard::new("prefs");
        let prefs_path = guard
            .dir
            .join("EBWebView")
            .join("Default")
            .join("Preferences");
        std::fs::create_dir_all(prefs_path.parent().unwrap()).unwrap();
        std::fs::write(
            &prefs_path,
            r#"{
                "custom_top": "keep-me",
                "profile": { "name": "Kişisel", "cookie_controls_mode": 0 },
                "privacy_sandbox": { "custom_ps": 42, "m1": { "other": true } }
            }"#,
        )
        .unwrap();

        let written = apply_privacy_prefs_to_webview(&guard.dir, true).unwrap();
        assert_eq!(written, prefs_path);
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&written).unwrap()).unwrap();
        assert_eq!(parsed["custom_top"], "keep-me");
        assert_eq!(parsed["profile"]["name"], "Kişisel");
        assert_eq!(parsed["profile"]["cookie_controls_mode"], 1);
        assert_eq!(parsed["profile"]["block_third_party_cookies"], true);
        assert_eq!(parsed["enable_do_not_track"], true);
        assert_eq!(parsed["privacy_sandbox"]["custom_ps"], 42);
        assert_eq!(parsed["privacy_sandbox"]["m1"]["other"], true);
        assert_eq!(parsed["privacy_sandbox"]["m1"]["topics_enabled"], false);
        assert_eq!(parsed["privacy_sandbox"]["m1"]["fledge_enabled"], false);
        assert_eq!(
            parsed["privacy_sandbox"]["m1"]["ad_measurement_enabled"],
            false
        );

        // Toggle off preserves privacy_sandbox off and sets cookie_controls_mode=0.
        apply_privacy_prefs_to_webview(&guard.dir, false).unwrap();
        let parsed_off: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&written).unwrap()).unwrap();
        assert_eq!(parsed_off["profile"]["cookie_controls_mode"], 0);
        assert_eq!(parsed_off["profile"]["block_third_party_cookies"], false);
        assert_eq!(parsed_off["privacy_sandbox"]["m1"]["topics_enabled"], false);

        // Malformed JSON is cleanly replaced.
        std::fs::write(&prefs_path, "{broken json").unwrap();
        apply_privacy_prefs_to_webview(&guard.dir, true).unwrap();
        let recovered: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&written).unwrap()).unwrap();
        assert_eq!(recovered["profile"]["block_third_party_cookies"], true);
        assert_eq!(recovered["enable_do_not_track"], true);

        // Missing file & parent dirs are created automatically.
        let fresh_dir = guard.dir.join("fresh");
        let fresh_path = apply_privacy_prefs_to_webview(&fresh_dir, true).unwrap();
        assert!(fresh_path.exists());
    }

    #[test]
    fn apply_privacy_prefs_skips_write_when_unchanged_and_fixes_wrong_types() {
        let guard = TempDirGuard::new("prefs-noop");
        let prefs_path = guard
            .dir
            .join("EBWebView")
            .join("Default")
            .join("Preferences");
        std::fs::create_dir_all(prefs_path.parent().unwrap()).unwrap();
        let compact = r#"{"profile":{"cookie_controls_mode":1,"block_third_party_cookies":true},"enable_do_not_track":true,"privacy_sandbox":{"m1":{"topics_enabled":false,"fledge_enabled":false,"ad_measurement_enabled":false}}}"#;
        std::fs::write(&prefs_path, compact).unwrap();

        apply_privacy_prefs_to_webview(&guard.dir, true).unwrap();
        assert_eq!(std::fs::read_to_string(&prefs_path).unwrap(), compact);

        // Yanlış tip (string "1") yazımı tetiklemeli.
        let wrong_type = compact.replace(":1,", r#":"1","#);
        std::fs::write(&prefs_path, &wrong_type).unwrap();
        apply_privacy_prefs_to_webview(&guard.dir, true).unwrap();
        let fixed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&prefs_path).unwrap()).unwrap();
        assert_eq!(fixed["profile"]["cookie_controls_mode"], 1);
    }
}
