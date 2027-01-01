mod history;
mod profile_load;
use self::profile_load::WriteBlock;
pub use self::history::HistoryBuffer;
use self::history::HistorySnapshot;

/// Browser - ana browser durumu ve işlemleri
use crate::crypto::{self, VaultCipher};
use crate::css;
use crate::dom::Node;
use crate::html;
use crate::layout::{self, LayoutBox};
use crate::net;
use crate::style;
use crate::types::Color;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_ZOOM_PERCENT: u16 = 100;
pub const MAX_CLOSED_TABS: usize = 25;
pub const ZOOM_PRESETS: &[u16] = &[
    25, 33, 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 500,
];

#[derive(Debug, Clone, PartialEq)]
pub enum NavigationTarget {
    Url(String),
    Html { url: String, html: String },
}

/// Sekme bilgisi
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tab {
    pub id: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub history: Vec<String>,
    #[serde(default)]
    pub history_pos: usize,
    #[serde(default = "default_zoom_percent")]
    pub zoom_percent: u16,
    #[serde(skip)]
    pub loading: bool,
    #[serde(default)]
    pub incognito: bool,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub group_id: Option<u32>,
    #[serde(skip)]
    pub audible: bool,
    #[serde(skip)]
    pub muted: bool,
    #[serde(skip)]
    pub favicon_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedTab {
    pub title: String,
    pub url: String,
    pub zoom_percent: u16,
    pub pinned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabSwitchResult {
    pub found: bool,
    pub active_changed: bool,
    pub group_expanded: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bookmark {
    #[serde(default, skip_serializing_if = "crate::bookmarks_html::is_zero_u64")]
    pub id: u64,
    pub title: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    pub created_at: u64,
}

// DOM identifiers are strings to avoid losing precision above 2^53.
fn deserialize_bookmark_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    use serde::de::Error;
    match Option::<serde_json::Value>::deserialize(d)? {
        None => Ok(None),
        Some(serde_json::Value::String(s)) => s.parse().map(Some).map_err(D::Error::custom),
        Some(v) => v.as_u64().map(Some).ok_or_else(|| D::Error::custom("Geçersiz yer imi kimliği")),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct BookmarkActionPayload {
    pub action: String,
    #[serde(default)]
    pub rev: Option<u64>,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_bookmark_id")]
    pub id: Option<u64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookmarkUndoEntry {
    Deleted { index: usize, bookmark: Bookmark },
    Updated { id: u64, previous: Bookmark },
    Added { id: u64 },
}

pub struct BookmarkImportPreview {
    pub tab_id: u32,
    pub items: Vec<crate::bookmarks_html::ParsedNetscapeBookmark>,
    pub skipped_unsafe: usize,
    pub skipped_duplicate: usize,
    pub flattened_folders: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryEntry {
    pub title: String,
    pub url: String,
    pub visited_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum DownloadState {
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct DownloadItem {
    pub url: String,
    pub path: Option<PathBuf>,
    pub state: DownloadState,
    pub started_at: u64,
    pub finished_at: Option<u64>,
}

/// WebView2 veya uygulama kaynaklı kesilme/başarısızlık nedenleri.
/// `DownloadItem` dışında bellekte tutulur; profil şeması ve `action_key` değişmez.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DownloadInterruptReason {
    #[default]
    None,
    Interrupted,
    UserCanceled,
    UserPaused,
    UserShutdown,
    DownloadProcessCrashed,
    FileFailed,
    FileAccessDenied,
    FileNoSpace,
    FileNameTooLong,
    FileTooLarge,
    FileMalicious,
    FileTransientError,
    FileBlockedByPolicy,
    FileSecurityCheckFailed,
    FileTooShort,
    FileHashMismatch,
    NetworkFailed,
    NetworkTimeout,
    NetworkDisconnected,
    NetworkServerDown,
    NetworkInvalidRequest,
    ServerFailed,
    ServerNoRange,
    ServerBadContent,
    ServerUnauthorized,
    ServerCertificateProblem,
    ServerForbidden,
    ServerUnexpectedResponse,
    ServerContentLengthMismatch,
    ServerCrossOriginRedirect,
    Unknown(i32),
}

impl DownloadInterruptReason {
    pub fn label_tr(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Interrupted => Some("Kesildi"),
            Self::UserCanceled => Some("İptal edildi"),
            Self::UserPaused => Some("Duraklatıldı"),
            Self::UserShutdown => Some("Uygulama kapatıldığı için kesildi"),
            Self::DownloadProcessCrashed => Some("İndirme işlemi çöktü"),
            Self::FileFailed => Some("Dosya yazılamadı"),
            Self::FileAccessDenied => Some("Dosya erişimi reddedildi"),
            Self::FileNoSpace => Some("Diskte yeterli alan yok"),
            Self::FileNameTooLong => Some("Dosya adı çok uzun"),
            Self::FileTooLarge => Some("Dosya boyut sınırını aşıyor"),
            Self::FileMalicious => Some("Zararlı dosya olarak engellendi"),
            Self::FileTransientError => Some("Geçici dosya hatası"),
            Self::FileBlockedByPolicy => Some("İlke nedeniyle engellendi"),
            Self::FileSecurityCheckFailed => Some("Güvenlik denetimi başarısız"),
            Self::FileTooShort => Some("Dosya eksik alındı"),
            Self::FileHashMismatch => Some("Dosya doğrulaması eşleşmedi"),
            Self::NetworkFailed => Some("Ağ hatası"),
            Self::NetworkTimeout => Some("Bağlantı zaman aşımına uğradı"),
            Self::NetworkDisconnected => Some("Ağ bağlantısı kesildi"),
            Self::NetworkServerDown => Some("Sunucuya ulaşılamıyor"),
            Self::NetworkInvalidRequest => Some("Geçersiz ağ isteği"),
            Self::ServerFailed => Some("Sunucu hatası"),
            Self::ServerNoRange => Some("Sunucu parça devamını desteklemiyor"),
            Self::ServerBadContent => Some("Sunucu geçersiz içerik döndürdü"),
            Self::ServerUnauthorized => Some("Yetkilendirme gerekiyor"),
            Self::ServerCertificateProblem => Some("Sunucu sertifika hatası"),
            Self::ServerForbidden => Some("Erişim yasaklandı (403)"),
            Self::ServerUnexpectedResponse => Some("Beklenmeyen sunucu yanıtı"),
            Self::ServerContentLengthMismatch => Some("Sunucu içerik boyutu uyuşmadı"),
            Self::ServerCrossOriginRedirect => Some("Farklı kaynak yönlendirmesi engellendi"),
            Self::Unknown(_) => Some("Bilinmeyen indirme hatası"),
        }
    }

    pub fn badge_label_tr(self) -> &'static str {
        match self {
            Self::Interrupted => "Kesildi",
            Self::UserCanceled => "İptal edildi",
            _ => "Başarısız",
        }
    }
}

/// `DownloadItem` dışında bellekte tutulan canlı ilerleme ve iptal özeti.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadLiveSnapshot {
    pub op_id: u64,
    pub received_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bps: Option<u64>,
    pub eta_secs: Option<u64>,
    pub can_cancel: bool,
    pub interrupt_reason: DownloadInterruptReason,
}

/// `about:downloads` sayfasını yeniden yüklemeden ve filtreyi kaybetmeden
/// yalnızca değişen satırları güncellemek için kullanılan yük.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DownloadLiveDomUpdate {
    pub key: String,
    pub op_id: u64,
    pub state_filter: &'static str,
    pub badge_cls: &'static str,
    pub badge_text: &'static str,
    pub reason_text: Option<&'static str>,
    pub progress_text: String,
    pub progress_pct: Option<u32>,
    pub show_progress: bool,
    pub show_cancel: bool,
    pub can_show: bool,
}

#[derive(Debug, Clone)]
pub struct DownloadSpeedEstimator {
    first_at: Instant,
    last_at: Instant,
    last_bytes: u64,
    ema_bps: Option<f64>,
    sample_count: u32,
    stable_samples: u32,
}

impl DownloadSpeedEstimator {
    pub fn new(now: Instant, initial_bytes: u64) -> Self {
        Self {
            first_at: now,
            last_at: now,
            last_bytes: initial_bytes,
            ema_bps: None,
            sample_count: 0,
            stable_samples: 0,
        }
    }

    /// `(speed_bps, is_stable)` döner. Hız yeterince kararlı değilse ETA gösterilmemelidir.
    pub fn update(&mut self, received_bytes: u64, now: Instant) -> (Option<u64>, bool) {
        if received_bytes < self.last_bytes {
            *self = Self::new(now, received_bytes);
            return (None, false);
        }
        let dt = now.saturating_duration_since(self.last_at).as_secs_f64();
        if dt < 0.2 {
            return (self.current_speed_bps(), self.is_stable(now));
        }
        if received_bytes == self.last_bytes {
            if dt >= 4.0 {
                self.ema_bps = None;
                self.stable_samples = 0;
                return (None, false);
            }
            return (self.current_speed_bps(), self.is_stable(now));
        }
        let inst_bps = (received_bytes - self.last_bytes) as f64 / dt;
        if let Some(prev) = self.ema_bps {
            let rel_delta = (inst_bps - prev).abs() / prev.max(1.0);
            if rel_delta <= 0.6 {
                self.stable_samples = self.stable_samples.saturating_add(1);
            } else {
                self.stable_samples = 0;
            }
            self.ema_bps = Some(prev * 0.65 + inst_bps * 0.35);
        } else {
            self.ema_bps = Some(inst_bps);
        }
        self.sample_count = self.sample_count.saturating_add(1);
        self.last_at = now;
        self.last_bytes = received_bytes;
        (self.current_speed_bps(), self.is_stable(now))
    }

    fn current_speed_bps(&self) -> Option<u64> {
        self.ema_bps
            .filter(|&v| v.is_finite() && v >= 1.0)
            .map(|v| v.round() as u64)
    }

    fn is_stable(&self, now: Instant) -> bool {
        self.ema_bps.is_some_and(|v| v.is_finite() && v >= 1.0)
            && self.sample_count >= 2
            && self.stable_samples >= 1
            && now.saturating_duration_since(self.first_at).as_secs_f64() >= 1.0
    }
}

struct DownloadLiveEntry {
    op_id: u64,
    record_idx: Option<usize>,
    url: String,
    path: Option<PathBuf>,
    started_at: u64,
    received_bytes: Option<u64>,
    total_bytes: Option<u64>,
    speed_bps: Option<u64>,
    eta_secs: Option<u64>,
    can_cancel: bool,
    interrupt_reason: DownloadInterruptReason,
    estimator: Option<DownloadSpeedEstimator>,
}

impl DownloadLiveEntry {
    fn snapshot(&self) -> DownloadLiveSnapshot {
        DownloadLiveSnapshot {
            op_id: self.op_id,
            received_bytes: self.received_bytes,
            total_bytes: self.total_bytes,
            speed_bps: self.speed_bps,
            eta_secs: self.eta_secs,
            can_cancel: self.can_cancel,
            interrupt_reason: self.interrupt_reason,
        }
    }

    fn matches_item(&self, item: &DownloadItem) -> bool {
        self.url == item.url
            && self.path == item.path
            && self.started_at == item.started_at
    }
}

struct DownloadRowDescriptor {
    key: String,
    op_id: u64,
    state_filter: &'static str,
    badge_cls: &'static str,
    badge_text: &'static str,
    reason_text: Option<&'static str>,
    progress_text: String,
    progress_pct: Option<u32>,
    show_progress: bool,
    show_cancel: bool,
    can_show: bool,
}

impl DownloadItem {
    // A stale page must not operate on a different record after the list shifts.
    // This key detects changes only. The UI independently verifies the IPC source.
    fn action_key(&self, idx: usize) -> String {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        self.hash(&mut hash);
        format!("{idx}-{:016x}", hash.finish())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PasswordCredential {
    pub origin: String,
    pub username: String,
    pub password: String,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtensionItem {
    pub name: String,
    pub path: PathBuf,
    pub enabled: bool,
    pub installed_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CookieItem {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub created_at: u64,
    pub expires_at: Option<u64>,
}

fn default_display_name() -> String {
    "Kullanıcı".to_string()
}

fn default_avatar_color() -> u32 {
    0x4285F4
}

#[derive(PartialEq, Debug, Clone, Serialize, Deserialize)]
pub struct UserProfile {
    #[serde(default = "default_display_name")]
    pub display_name: String,
    #[serde(default = "default_avatar_color")]
    pub avatar_color: u32,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub signed_in: bool,
    #[serde(default)]
    pub email: String,
}

impl Default for UserProfile {
    fn default() -> Self {
        Self {
            display_name: default_display_name(),
            avatar_color: default_avatar_color(),
            created_at: now_secs(),
            signed_in: false,
            email: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryClearRange {
    LastHour,
    Today,
    All,
}

#[derive(PartialEq, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserSettings {
    pub default_search_url: String,
    pub restore_session: bool,
    pub home_url: String,
    #[serde(default)]
    pub sync_snapshot_path: Option<PathBuf>,
    #[serde(default = "default_extension_store_url")]
    pub extension_store_url: String,
    #[serde(default)]
    pub user_profile: Option<UserProfile>,
    #[serde(default)]
    pub show_bookmarks_bar: bool,
    #[serde(default)]
    pub hw_accel_profile: crate::hw_accel::HwAccelProfile,
    #[serde(default = "default_true")]
    pub memory_saver_enabled: bool,
    #[serde(default = "default_tab_sleep_minutes")]
    pub tab_sleep_minutes: u16,
    #[serde(default)]
    pub dns_provider: crate::dns::DnsProvider,
    #[serde(default = "default_true")]
    pub adblock_ubol_enabled: bool,
    #[serde(default)]
    pub download_dir: Option<PathBuf>,
    #[serde(default)]
    pub new_tab_uses_home: bool,
    #[serde(default)]
    pub cookie_policy: crate::cookies::CookiePolicyMode,
    #[serde(default = "default_true")]
    pub auto_purge_tracker_cookies: bool,
    #[serde(default)]
    pub cookie_allowlist: Vec<String>,
    #[serde(default)]
    pub site_permissions: HashMap<String, crate::site_security::SitePermissions>,
    #[serde(default)]
    pub theme_mode: crate::theme::ThemeMode,
    #[serde(default)]
    pub vertical_tabs: bool,
    #[serde(default)]
    pub ctrl_tab_mru: bool,
    #[serde(default)]
    pub toolbar_pins: crate::navbar::ToolbarPins,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shield_enabled: Option<bool>,
    #[serde(default)]
    pub shield_https_only: bool,
}

impl Default for BrowserSettings {
    fn default() -> Self {
        Self {
            default_search_url: "https://www.google.com/search?q={query}".to_string(),
            restore_session: true,
            home_url: "about:welcome".to_string(),
            sync_snapshot_path: None,
            extension_store_url: default_extension_store_url(),
            user_profile: None,
            show_bookmarks_bar: false,
            hw_accel_profile: crate::hw_accel::HwAccelProfile::Auto,
            memory_saver_enabled: true,
            tab_sleep_minutes: default_tab_sleep_minutes(),
            dns_provider: crate::dns::DnsProvider::Cloudflare,
            adblock_ubol_enabled: true,
            download_dir: None,
            new_tab_uses_home: false,
            cookie_policy: crate::cookies::CookiePolicyMode::StandardBlockTrackers,
            auto_purge_tracker_cookies: true,
            cookie_allowlist: Vec::new(),
            site_permissions: HashMap::new(),
            theme_mode: crate::theme::ThemeMode::System,
            vertical_tabs: false,
            ctrl_tab_mru: false,
            toolbar_pins: crate::navbar::ToolbarPins::default(),
            shield_enabled: None,
            shield_https_only: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProfileData {
    #[serde(default)]
    pub tab_groups: Vec<crate::tab_groups::TabGroup>,
    #[serde(default)]
    pub settings: BrowserSettings,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub history: HistoryBuffer,
    #[serde(default)]
    pub downloads: Vec<DownloadItem>,
    #[serde(default)]
    pub passwords: Vec<PasswordCredential>,
    #[serde(default)]
    pub cookies: Vec<CookieItem>,
    #[serde(default)]
    pub extensions: Vec<ExtensionItem>,
    #[serde(default)]
    pub session_tabs: Vec<Tab>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_tab_mru: Vec<u32>,
    #[serde(default)]
    pub active_tab: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncSnapshotEnvelope {
    pub version: u32,
    pub exported_at: u64,
    pub sha256: String,
    pub data: ProfileData,
}

struct SyncPreview {
    tab_id: u32,
    data: ProfileData,
    summary: String,
}

enum HistoryMergePlan {
    Append(Vec<usize>),
    Replace(Vec<(bool, usize)>),
}

struct LibraryMergePlan {
    bookmark_indices: Vec<usize>,
    history: HistoryMergePlan,
    bookmarks_added: usize,
    history_added: usize,
    history_evicted: usize,
}

// Eski yedekler verinin boşluksuz JSON özetiyle yazıldı. Alan sırasını
// ve dizgileri koruyarak doğrula, sonra eksik alanlara varsayılanları uygula.
fn compact_snapshot_json(raw: &str) -> String {
    let mut result = String::with_capacity(raw.len());
    let mut quoted = false;
    let mut escaped = false;
    for ch in raw.chars() {
        if quoted {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
        } else if ch == '"' {
            quoted = true;
        } else if ch.is_ascii_whitespace() {
            continue;
        }
        result.push(ch);
    }
    result
}

struct Shared<T: ?Sized>(Arc<T>);

impl<T: ?Sized> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: ?Sized + Serialize> Serialize for Shared<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

fn empty_shared_slice<T>() -> Shared<[T]> {
    Shared(Arc::from(Vec::<T>::new()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SliceStamp {
    rev: u64,
    len: usize,
    ptr: usize,
}

impl SliceStamp {
    fn from_slice<T>(rev: u64, slice: &[T]) -> Self {
        Self {
            rev,
            len: slice.len(),
            ptr: slice.as_ptr() as usize,
        }
    }
}

struct TrackedSlice<T> {
    shared: Shared<[T]>,
    stamp: Option<SliceStamp>,
}

impl<T> Default for TrackedSlice<T> {
    fn default() -> Self {
        Self {
            shared: empty_shared_slice(),
            stamp: None,
        }
    }
}

fn refresh_shared_slice<T: Clone + PartialEq>(
    slot: &mut Shared<[T]>,
    current: &[T],
) -> Shared<[T]> {
    if slot.0.as_ref() != current {
        slot.0 = Arc::from(current);
    }
    slot.clone()
}

fn refresh_tracked_slice_full<T: Clone + PartialEq>(
    slot: &mut TrackedSlice<T>,
    current: &[T],
    keep_rev: bool,
) -> Shared<[T]> {
    if slot.shared.0.as_ref() != current {
        slot.shared.0 = Arc::from(current);
    }
    slot.stamp = if keep_rev {
        slot.stamp.map(|s| SliceStamp::from_slice(s.rev, current))
    } else {
        None
    };
    slot.shared.clone()
}

fn refresh_tracked_slice_fast<T: Clone + PartialEq>(
    slot: &mut TrackedSlice<T>,
    current: &[T],
    rev: u64,
    skipped_non_empty: &mut bool,
) -> Shared<[T]> {
    let stamp = SliceStamp::from_slice(rev, current);
    if slot.stamp == Some(stamp) {
        if !current.is_empty() {
            *skipped_non_empty = true;
        }
        return slot.shared.clone();
    }
    if slot.shared.0.as_ref() != current {
        slot.shared.0 = Arc::from(current);
    }
    slot.stamp = Some(stamp);
    slot.shared.clone()
}

fn verify_tracked_slice<T: Clone + PartialEq>(
    slot: &mut TrackedSlice<T>,
    current: &[T],
) -> bool {
    let changed = slot.shared.0.as_ref() != current;
    if changed {
        slot.shared.0 = Arc::from(current);
    }
    if let Some(stamp) = &mut slot.stamp {
        stamp.len = current.len();
        stamp.ptr = current.as_ptr() as usize;
    }
    changed
}

struct TrackedHistory {
    snapshot: HistorySnapshot,
    stamp: Option<SliceStamp>,
}

impl Default for TrackedHistory {
    fn default() -> Self {
        Self {
            snapshot: HistorySnapshot::empty(),
            stamp: None,
        }
    }
}

fn refresh_tracked_history_full(
    slot: &mut TrackedHistory,
    current: &[HistoryEntry],
    keep_rev: bool,
) -> HistorySnapshot {
    let unchanged = slot.snapshot.eq_slice(current);
    if !unchanged {
        slot.snapshot = HistorySnapshot::from_slice(current);
    }
    // A full save has no revision token for newly supplied contents.
    slot.stamp = if keep_rev && unchanged {
        slot.stamp.map(|s| SliceStamp::from_slice(s.rev, current))
    } else {
        None
    };
    slot.snapshot.clone()
}

fn refresh_tracked_history_fast(
    slot: &mut TrackedHistory,
    current: &[HistoryEntry],
    rev: u64,
    last_history_append: Option<(u64, usize)>,
    skipped_non_empty: &mut bool,
) -> HistorySnapshot {
    let stamp = SliceStamp::from_slice(rev, current);
    if slot.stamp == Some(stamp) {
        if !current.is_empty() {
            *skipped_non_empty = true;
        }
        return slot.snapshot.clone();
    }
    if let (Some(prev_stamp), Some((append_rev, evicted))) = (slot.stamp, last_history_append) {
        let expected_len = slot
            .snapshot
            .len()
            .checked_add(1)
            .and_then(|n| n.checked_sub(evicted));
        if append_rev == rev
            && prev_stamp.rev.wrapping_add(1) == rev
            && evicted <= slot.snapshot.len()
            && expected_len == Some(current.len())
        {
            if let Some(appended) = current.last() {
                let reused_existing = slot.snapshot.len() > evicted;
                if let Some(next) = slot.snapshot.apply_single_append(evicted, appended) {
                    if reused_existing {
                        *skipped_non_empty = true;
                    }
                    slot.snapshot = next;
                    slot.stamp = Some(stamp);
                    return slot.snapshot.clone();
                }
            }
        }
    }
    if !slot.snapshot.eq_slice(current) {
        slot.snapshot = HistorySnapshot::from_slice(current);
    }
    slot.stamp = Some(stamp);
    slot.snapshot.clone()
}

fn verify_tracked_history(slot: &mut TrackedHistory, current: &[HistoryEntry]) -> bool {
    let changed = !slot.snapshot.eq_slice(current);
    if changed {
        slot.snapshot = HistorySnapshot::from_slice(current);
        slot.stamp = None;
    } else if let Some(stamp) = &mut slot.stamp {
        stamp.len = current.len();
        stamp.ptr = current.as_ptr() as usize;
    }
    changed
}

#[derive(Clone, Serialize)]
struct TabSnapshot {
    id: u32,
    title: Shared<str>,
    url: Shared<str>,
    history: Shared<[String]>,
    history_pos: usize,
    zoom_percent: u16,
    incognito: bool,
    pinned: bool,
    group_id: Option<u32>,
}

fn shared_slice_is_empty<T>(slice: &Shared<[T]>) -> bool {
    slice.0.is_empty()
}

#[derive(Serialize)]
struct ProfileSnapshot {
    tab_groups: Shared<[crate::tab_groups::TabGroup]>,
    settings: Shared<BrowserSettings>,
    bookmarks: Shared<[Bookmark]>,
    #[serde(serialize_with = "history::serialize_profile_compact")]
    history: HistorySnapshot,
    downloads: Shared<[DownloadItem]>,
    passwords: Shared<[PasswordCredential]>,
    cookies: Shared<[CookieItem]>,
    extensions: Shared<[ExtensionItem]>,
    session_tabs: Shared<[TabSnapshot]>,
    #[serde(skip_serializing_if = "shared_slice_is_empty")]
    session_tab_mru: Shared<[u32]>,
    active_tab: usize,
}

fn serialize_profile_snapshot(snapshot: &ProfileSnapshot) -> Result<Vec<u8>, String> {
    let compact = snapshot.history.len() >= history::HISTORY_CACHE_MIN_ENTRIES;
    #[cfg(test)]
    if crate::flush_bench::current()
        .is_some_and(|probe| probe.lock().unwrap().uncached_history)
    {
        let bytes = if compact {
            serde_json::to_vec(snapshot)
        } else {
            serde_json::to_vec_pretty(snapshot)
        };
        return bytes.map_err(|e| format!("Profil JSON yazılamadı: {e}"));
    }
    let bytes = if compact {
        history::with_compact_chunk_cache(|| serde_json::to_vec(snapshot))
    } else {
        serde_json::to_vec_pretty(snapshot)
    };
    bytes.map_err(|e| format!("Profil JSON yazılamadı: {e}"))
}

struct CachedProfileSnapshot {
    last_store_id: Option<u64>,
    unverified_fast_save: bool,
    tab_groups: Shared<[crate::tab_groups::TabGroup]>,
    settings: Option<Shared<BrowserSettings>>,
    bookmarks: TrackedSlice<Bookmark>,
    history: TrackedHistory,
    downloads: TrackedSlice<DownloadItem>,
    passwords: TrackedSlice<PasswordCredential>,
    cookies: TrackedSlice<CookieItem>,
    extensions: TrackedSlice<ExtensionItem>,
    session_tabs: Shared<[TabSnapshot]>,
    session_tab_mru: Shared<[u32]>,
    active_tab: usize,
}

impl Default for CachedProfileSnapshot {
    fn default() -> Self {
        Self {
            last_store_id: None,
            unverified_fast_save: false,
            tab_groups: empty_shared_slice(),
            settings: None,
            bookmarks: TrackedSlice::default(),
            history: TrackedHistory::default(),
            downloads: TrackedSlice::default(),
            passwords: TrackedSlice::default(),
            cookies: TrackedSlice::default(),
            extensions: TrackedSlice::default(),
            session_tabs: empty_shared_slice(),
            session_tab_mru: empty_shared_slice(),
            active_tab: 0,
        }
    }
}

fn diff_tab_snapshot(prev: &TabSnapshot, tab: &Tab) -> Option<TabSnapshot> {
    let title_eq = prev.title.0.as_ref() == tab.title.as_str();
    let url_eq = prev.url.0.as_ref() == tab.url.as_str();
    let scalars_eq = prev.id == tab.id
        && prev.history_pos == tab.history_pos
        && prev.zoom_percent == tab.zoom_percent
        && prev.incognito == tab.incognito
        && prev.pinned == tab.pinned
        && prev.group_id == tab.group_id;
    let history_eq = prev.history.0.as_ref() == tab.history.as_slice();
    if scalars_eq && title_eq && url_eq && history_eq {
        return None;
    }
    Some(TabSnapshot {
        id: tab.id,
        title: if title_eq {
            prev.title.clone()
        } else {
            Shared(Arc::from(tab.title.as_str()))
        },
        url: if url_eq {
            prev.url.clone()
        } else {
            Shared(Arc::from(tab.url.as_str()))
        },
        history: if history_eq {
            prev.history.clone()
        } else {
            Shared(Arc::from(tab.history.as_slice()))
        },
        history_pos: tab.history_pos,
        zoom_percent: tab.zoom_percent,
        incognito: tab.incognito,
        pinned: tab.pinned,
        group_id: tab.group_id,
    })
}

fn build_tab_snapshot(tab: &Tab, prev: Option<&TabSnapshot>) -> TabSnapshot {
    match prev {
        Some(p) => diff_tab_snapshot(p, tab).unwrap_or_else(|| p.clone()),
        None => TabSnapshot {
            id: tab.id,
            title: Shared(Arc::from(tab.title.as_str())),
            url: Shared(Arc::from(tab.url.as_str())),
            history: Shared(Arc::from(tab.history.as_slice())),
            history_pos: tab.history_pos,
            zoom_percent: tab.zoom_percent,
            incognito: tab.incognito,
            pinned: tab.pinned,
            group_id: tab.group_id,
        },
    }
}

fn refresh_session_tabs_checked(
    slot: &mut Shared<[TabSnapshot]>,
    current: &[Tab],
) -> (Shared<[TabSnapshot]>, bool) {
    let rebuilt = {
        let prev_tabs = slot.0.as_ref();
        let ids_match = prev_tabs.len() == current.len()
            && prev_tabs
                .iter()
                .zip(current.iter())
                .all(|(snap, tab)| snap.id == tab.id);
        if ids_match {
            let mut next: Option<Vec<TabSnapshot>> = None;
            for (idx, (snap, tab)) in prev_tabs.iter().zip(current.iter()).enumerate() {
                if let Some(updated) = diff_tab_snapshot(snap, tab) {
                    let vec = next.get_or_insert_with(|| prev_tabs.to_vec());
                    vec[idx] = updated;
                }
            }
            next
        } else {
            let prev_by_id: HashMap<u32, &TabSnapshot> =
                prev_tabs.iter().map(|snap| (snap.id, snap)).collect();
            Some(
                current
                    .iter()
                    .map(|tab| {
                        let prev = prev_by_id.get(&tab.id).copied();
                        build_tab_snapshot(tab, prev)
                    })
                    .collect::<Vec<_>>(),
            )
        }
    };
    let changed = rebuilt.is_some();
    if let Some(rebuilt) = rebuilt {
        slot.0 = Arc::from(rebuilt);
    }
    (slot.clone(), changed)
}

fn refresh_session_tabs(
    slot: &mut Shared<[TabSnapshot]>,
    current: &[Tab],
) -> Shared<[TabSnapshot]> {
    refresh_session_tabs_checked(slot, current).0
}

impl CachedProfileSnapshot {
    #[cfg(test)]
    fn snapshot(&mut self, data: &ProfileData) -> ProfileSnapshot {
        self.snapshot_for_store(data, None)
    }

    fn snapshot_for_store(&mut self, data: &ProfileData, store_id: Option<u64>) -> ProfileSnapshot {
        let keep_rev = store_id.is_some() && self.last_store_id == store_id;
        let settings = match &self.settings {
            Some(prev) if prev.0.as_ref() == &data.settings => prev.clone(),
            _ => {
                let next = Shared(Arc::new(data.settings.clone()));
                self.settings = Some(next.clone());
                next
            }
        };
        let snapshot = ProfileSnapshot {
            tab_groups: refresh_shared_slice(&mut self.tab_groups, &data.tab_groups),
            settings,
            bookmarks: refresh_tracked_slice_full(&mut self.bookmarks, &data.bookmarks, keep_rev),
            history: refresh_tracked_history_full(&mut self.history, data.history.as_slice(), keep_rev),
            downloads: refresh_tracked_slice_full(&mut self.downloads, &data.downloads, keep_rev),
            passwords: refresh_tracked_slice_full(&mut self.passwords, &data.passwords, keep_rev),
            cookies: refresh_tracked_slice_full(&mut self.cookies, &data.cookies, keep_rev),
            extensions: refresh_tracked_slice_full(&mut self.extensions, &data.extensions, keep_rev),
            session_tabs: refresh_session_tabs(&mut self.session_tabs, &data.session_tabs),
            session_tab_mru: refresh_shared_slice(&mut self.session_tab_mru, &data.session_tab_mru),
            active_tab: data.active_tab,
        };
        self.active_tab = data.active_tab;
        self.last_store_id = store_id;
        self.unverified_fast_save = false;
        snapshot
    }

    fn record_fast_stamps(
        &mut self,
        data: &ProfileData,
        bookmarks_rev: u64,
        history_rev: u64,
        cookies_rev: u64,
    ) {
        self.bookmarks.stamp = Some(SliceStamp::from_slice(bookmarks_rev, &data.bookmarks));
        self.history.stamp = Some(SliceStamp::from_slice(history_rev, data.history.as_slice()));
        self.downloads.stamp = Some(SliceStamp::from_slice(0, &data.downloads));
        self.passwords.stamp = Some(SliceStamp::from_slice(0, &data.passwords));
        self.cookies.stamp = Some(SliceStamp::from_slice(cookies_rev, &data.cookies));
        self.extensions.stamp = Some(SliceStamp::from_slice(0, &data.extensions));
    }

    fn snapshot_session_fast(
        &mut self,
        data: &ProfileData,
        store_id: u64,
        bookmarks_rev: u64,
        history_rev: u64,
        cookies_rev: u64,
        last_history_append: Option<(u64, usize)>,
    ) -> ProfileSnapshot {
        if self.last_store_id != Some(store_id) || self.settings.is_none() {
            let snap = self.snapshot_for_store(data, Some(store_id));
            self.record_fast_stamps(data, bookmarks_rev, history_rev, cookies_rev);
            return snap;
        }
        let settings = match &self.settings {
            Some(prev) if prev.0.as_ref() == &data.settings => prev.clone(),
            _ => {
                let next = Shared(Arc::new(data.settings.clone()));
                self.settings = Some(next.clone());
                next
            }
        };
        let mut skipped_non_empty = false;
        let snapshot = ProfileSnapshot {
            tab_groups: refresh_shared_slice(&mut self.tab_groups, &data.tab_groups),
            settings,
            bookmarks: refresh_tracked_slice_fast(
                &mut self.bookmarks,
                &data.bookmarks,
                bookmarks_rev,
                &mut skipped_non_empty,
            ),
            history: refresh_tracked_history_fast(
                &mut self.history,
                data.history.as_slice(),
                history_rev,
                last_history_append,
                &mut skipped_non_empty,
            ),
            downloads: refresh_tracked_slice_fast(
                &mut self.downloads,
                &data.downloads,
                0,
                &mut skipped_non_empty,
            ),
            passwords: refresh_tracked_slice_fast(
                &mut self.passwords,
                &data.passwords,
                0,
                &mut skipped_non_empty,
            ),
            cookies: refresh_tracked_slice_fast(
                &mut self.cookies,
                &data.cookies,
                cookies_rev,
                &mut skipped_non_empty,
            ),
            extensions: refresh_tracked_slice_fast(
                &mut self.extensions,
                &data.extensions,
                0,
                &mut skipped_non_empty,
            ),
            session_tabs: refresh_session_tabs(&mut self.session_tabs, &data.session_tabs),
            session_tab_mru: refresh_shared_slice(&mut self.session_tab_mru, &data.session_tab_mru),
            active_tab: data.active_tab,
        };
        self.active_tab = data.active_tab;
        self.unverified_fast_save |= skipped_non_empty;
        snapshot
    }

    fn verify_and_refresh(&mut self, data: &ProfileData) -> Option<ProfileSnapshot> {
        let mut changed = false;
        match &self.settings {
            Some(prev) if prev.0.as_ref() == &data.settings => {}
            _ => {
                self.settings = Some(Shared(Arc::new(data.settings.clone())));
                changed = true;
            }
        }
        if self.tab_groups.0.as_ref() != data.tab_groups.as_slice() {
            self.tab_groups.0 = Arc::from(data.tab_groups.as_slice());
            changed = true;
        }
        changed |= verify_tracked_slice(&mut self.bookmarks, &data.bookmarks);
        changed |= verify_tracked_history(&mut self.history, data.history.as_slice());
        changed |= verify_tracked_slice(&mut self.downloads, &data.downloads);
        changed |= verify_tracked_slice(&mut self.passwords, &data.passwords);
        changed |= verify_tracked_slice(&mut self.cookies, &data.cookies);
        changed |= verify_tracked_slice(&mut self.extensions, &data.extensions);
        let (_, tabs_changed) = refresh_session_tabs_checked(&mut self.session_tabs, &data.session_tabs);
        changed |= tabs_changed;
        if self.session_tab_mru.0.as_ref() != data.session_tab_mru.as_slice() {
            self.session_tab_mru.0 = Arc::from(data.session_tab_mru.as_slice());
            changed = true;
        }
        if self.active_tab != data.active_tab {
            self.active_tab = data.active_tab;
            changed = true;
        }
        self.unverified_fast_save = false;
        changed.then(|| self.current_snapshot())
    }

    // A title event leaves the session structure and all history slices intact.
    fn with_title(&mut self, data: &ProfileData, store_id: u64, id: u32, title: &str) -> ProfileSnapshot {
        if self.last_store_id != Some(store_id) || self.settings.is_none() {
            return self.snapshot_for_store(data, Some(store_id));
        }
        let Some(index) = self.session_tabs.0.iter().position(|t| t.id == id) else {
            return self.snapshot_for_store(data, Some(store_id));
        };
        Arc::make_mut(&mut self.session_tabs.0)[index].title = Shared(Arc::from(title));
        self.current_snapshot()
    }

    fn current_snapshot(&self) -> ProfileSnapshot {
        ProfileSnapshot {
            tab_groups: self.tab_groups.clone(),
            settings: self
                .settings
                .clone()
                .unwrap_or_else(|| Shared(Arc::new(BrowserSettings::default()))),
            bookmarks: self.bookmarks.shared.clone(),
            history: self.history.snapshot.clone(),
            downloads: self.downloads.shared.clone(),
            passwords: self.passwords.shared.clone(),
            cookies: self.cookies.shared.clone(),
            extensions: self.extensions.shared.clone(),
            session_tabs: self.session_tabs.clone(),
            session_tab_mru: self.session_tab_mru.clone(),
            active_tab: self.active_tab,
        }
    }

}

static NEXT_PROFILE_STORE_ID: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

fn next_profile_store_id() -> u64 {
    NEXT_PROFILE_STORE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

struct ProfileWriterState {
    writer: crate::hw_accel::AsyncProfileWriter,
    cache: std::sync::Mutex<CachedProfileSnapshot>,
}

pub struct ProfileStore {
    pub path: PathBuf,
    pub data: ProfileData,
    pub vault: VaultCipher,
    store_id: u64,
    write_block: Option<WriteBlock>,
    bg_writer: Arc<OnceLock<ProfileWriterState>>,
}

impl Clone for ProfileStore {
    fn clone(&self) -> Self {
        Self {
            path: self.path.clone(),
            data: self.data.clone(),
            vault: self.vault.clone(),
            store_id: next_profile_store_id(),
            write_block: self.write_block,
            bg_writer: Arc::clone(&self.bg_writer),
        }
    }
}

impl Drop for ProfileStore {
    fn drop(&mut self) {
        let Some(state) = self.bg_writer.get() else {
            return;
        };
        let corrected = {
            let mut cache = state.cache.lock().unwrap_or_else(|p| p.into_inner());
            if cache.last_store_id == Some(self.store_id) && cache.unverified_fast_save {
                cache.verify_and_refresh(&self.data)
            } else {
                None
            }
        };
        if let Some(snapshot) = corrected {
            let _ = state
                .writer
                .enqueue_verified(self.store_id, move || serialize_profile_snapshot(&snapshot));
        }
    }
}

impl std::fmt::Debug for ProfileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileStore")
            .field("path", &self.path)
            .field("data", &self.data)
            .field("vault", &self.vault)
            .field("bg_writer", &self.bg_writer.get().is_some())
            .finish()
    }
}

impl ProfileStore {
    pub fn load_default() -> Self {
        let path = default_profile_path();
        Self::load_from_path(path)
    }

    pub fn load_from_path(path: PathBuf) -> Self {
        let profile_load::Loaded { data, raw: raw_text, vault, block } =
            profile_load::Loaded::open(&path);
        let mut store = Self {
            path,
            data,
            vault,
            store_id: next_profile_store_id(),
            write_block: block,
            bg_writer: Arc::default(),
        };
        if let Some(reason) = block {
            log::warn!("{}", reason.message());
            // Never migrate credentials or start a writer with a temporary key.
            store.data.passwords.clear();
            return store;
        }
        // Eski düz metin parolaları otomatik olarak AES-256-GCM biçimine yükselt.
        let mut migrated_passwords = false;
        for cred in &mut store.data.passwords {
            if !VaultCipher::is_encrypted(&cred.password) {
                let aad = VaultCipher::credential_aad(&cred.origin, &cred.username);
                if let Ok(enc) = store.vault.encrypt(&cred.password, &aad) {
                    cred.password = enc;
                    migrated_passwords = true;
                }
            }
        }
        // Eski profillerdeki yer imlerine kalıcı benzersiz kimlik ata (klasör varsayılan boş).
        // Göç öncesi ham dosya bir kez yedeklenir; yedek yazılamazsa disk dosyası ezilmez.
        let migrated_bookmarks =
            crate::bookmarks_html::ensure_bookmark_ids(&mut store.data.bookmarks);
        let mut can_save_migrated_bookmarks = !migrated_bookmarks;
        if migrated_bookmarks {
            if let Some(orig_text) = raw_text.as_deref() {
                let mut backup_os = store.path.as_os_str().to_os_string();
                backup_os.push(".pre-phase50.bak");
                let backup_path = PathBuf::from(backup_os);
                if backup_path.is_file() {
                    can_save_migrated_bookmarks = true;
                } else {
                    // Never duplicate legacy plaintext passwords in a migration file.
                    let backup = if store.data.passwords.is_empty() {
                        Ok(orig_text.as_bytes().to_vec())
                    } else {
                        serde_json::from_str::<serde_json::Value>(orig_text).and_then(|mut data| {
                            data["passwords"] = serde_json::Value::Array(Vec::new());
                            serde_json::to_vec(&data)
                        }).map_err(|e| e.to_string())
                    };
                    match backup.and_then(|bytes| crypto::write_file_atomic(&backup_path, &bytes, true).map_err(|e| e.to_string())) {
                        Ok(()) => {
                            can_save_migrated_bookmarks = true;
                        }
                        Err(err) => {
                            log::warn!(
                                "Yer imi göç öncesi yedeği oluşturulamadı ({}): {err}",
                                backup_path.display()
                            );
                        }
                    }
                }
            }
        }
        if !can_save_migrated_bookmarks {
            store.write_block = Some(WriteBlock::Migration);
        } else if migrated_passwords || migrated_bookmarks {
            let _ = store.save();
        }
        store
    }

    fn writer_state(&self) -> &ProfileWriterState {
        self.bg_writer.get_or_init(|| ProfileWriterState {
            writer: crate::hw_accel::AsyncProfileWriter::new(self.path.clone()),
            cache: std::sync::Mutex::new(CachedProfileSnapshot::default()),
        })
    }

    fn ensure_writable(&self) -> Result<(), String> {
        match self.write_block {
            Some(reason) => Err(reason.message().to_owned()),
            None => Ok(()),
        }
    }

    fn queue_save(&self) -> Result<(), String> {
        self.ensure_writable()?;
        let state = self.writer_state();
        let snapshot = state
            .cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .snapshot_for_store(&self.data, Some(self.store_id));
        state
            .writer
            .enqueue_verified(self.store_id, move || serialize_profile_snapshot(&snapshot))
    }

    fn save_session_background(
        &mut self,
        bookmarks_rev: u64,
        history_rev: u64,
        cookies_rev: u64,
        last_history_append: Option<(u64, usize)>,
    ) {
        if self.write_block.is_some() { return; }
        let state = self.writer_state();
        let snapshot = state
            .cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .snapshot_session_fast(
                &self.data,
                self.store_id,
                bookmarks_rev,
                history_rev,
                cookies_rev,
                last_history_append,
            );
        let _ = state
            .writer
            .enqueue_snapshot(self.store_id, move || serialize_profile_snapshot(&snapshot));
    }

    fn save_title_deferred(&self, tab_id: u32, title: &str) -> Result<(), String> {
        self.ensure_writable()?;
        let state = self.writer_state();
        let snapshot = state
            .cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .with_title(&self.data, self.store_id, tab_id, title);
        // Snapshot ownership is independent from the writer. Otherwise the
        // worker can drop its last owner while trying to join its own thread.
        state.writer.enqueue_deferred_snapshot(
            self.store_id,
            crate::hw_accel::TITLE_SAVE_DEBOUNCE,
            crate::hw_accel::TITLE_SAVE_MAX_DELAY,
            move || serialize_profile_snapshot(&snapshot),
        )
    }

    pub fn save(&self) -> Result<(), String> {
        self.queue_save()?;
        self.flush()
    }

    pub fn save_background(&mut self) {
        let _ = self.queue_save();
    }

    pub fn flush(&self) -> Result<(), String> {
        self.ensure_writable()?;
        let Some(state) = self.bg_writer.get() else {
            return Ok(());
        };
        let corrected = {
            let mut cache = state.cache.lock().unwrap_or_else(|p| p.into_inner());
            if cache.last_store_id == Some(self.store_id) && cache.unverified_fast_save {
                #[cfg(test)]
                let start = std::time::Instant::now();
                let snapshot = cache.verify_and_refresh(&self.data);
                #[cfg(test)]
                crate::flush_bench::record(start, |s, t| s.compare += t);
                snapshot
            } else {
                None
            }
        };
        if let Some(snapshot) = corrected {
            state
                .writer
                .enqueue_verified(self.store_id, move || serialize_profile_snapshot(&snapshot))?;
        }
        #[cfg(test)]
        let start = std::time::Instant::now();
        let result = state.writer.flush();
        #[cfg(test)]
        crate::flush_bench::record(start, |s, t| s.barrier += t);
        result
    }

    pub fn last_write_error(&self) -> Option<String> {
        self.write_block.map(|why| why.message().to_owned())
            .or_else(|| self.bg_writer.get().and_then(|s| s.writer.last_error()))
    }
}

fn default_true() -> bool {
    true
}

/// Ortak geçmiş saklama sınırı (Chrome içe aktarma ve yeni ziyaret budaması aynı sınırı kullanır).
pub const MAX_HISTORY_ENTRIES: usize = 10_000;

fn default_tab_sleep_minutes() -> u16 {
    15
}

pub fn default_profile_path() -> PathBuf {
    if let Ok(custom_dir) = std::env::var("OXIBROWSER_PROFILE_DIR") {
        let trimmed = custom_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("profile.json");
        }
    }
    dirs::data_local_dir()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .join("OxiBrowser")
        .join("profile.json")
}

fn default_sync_snapshot_path() -> PathBuf {
    default_profile_path()
        .parent()
        .map(|path| path.join("profile-sync.json"))
        .unwrap_or_else(|| PathBuf::from("profile-sync.json"))
}

fn default_extension_store_url() -> String {
    "https://chromewebstore.google.com/".to_string()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn format_history_day_label(visited_at: u64, now: u64) -> String {
    if visited_at == 0 {
        return "Tarih bilinmiyor".to_string();
    }
    let entry_day = visited_at / 86_400;
    let today_day = now / 86_400;
    if entry_day >= today_day {
        return "Bugün".to_string();
    }
    if today_day - entry_day == 1 {
        return "Dün".to_string();
    }
    // Howard Hinnant civil_from_days
    let z = entry_day as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{d:02}.{m:02}.{year:04}")
}

fn download_display_parts(item: &DownloadItem) -> (String, String) {
    if let Some(ref path) = item.path {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| path.display().to_string());
        let folder = path
            .parent()
            .map(|p| p.display().to_string())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Konum bilinmiyor".to_string());
        (file_name, folder)
    } else {
        let file_name = url::Url::parse(&item.url)
            .ok()
            .and_then(|u| {
                u.path_segments()
                    .and_then(|segs| segs.filter(|s| !s.is_empty()).last().map(str::to_string))
            })
            .unwrap_or_else(|| item.url.clone());
        (file_name, "Konum bilinmiyor".to_string())
    }
}

fn title_for_url(url: &str) -> String {
    if url == "about:history" || url.starts_with("about:history?") {
        return "Geçmiş".to_string();
    }
    match url {
        "about:welcome" => "Yeni Sekme".to_string(),
        "about:blank" => "Yeni Sekme".to_string(),
        "about:history" => "Geçmiş".to_string(),
        "about:downloads" => "İndirilenler".to_string(),
        "about:bookmarks" => "Yer İmleri".to_string(),
        "about:settings" => "Ayarlar".to_string(),
        "about:passwords" => "Şifreler".to_string(),
        "about:vault" => "OxiVault — Şifre Kasası".to_string(),
        "about:cookies" => "Cookie'ler".to_string(),
        "about:sync" => "Sync".to_string(),
        "about:extensions" => "Uzantılar".to_string(),
        "about:devtools" => "DevTools".to_string(),
        "about:account" | "about:profile" => "Hesap".to_string(),
        "about:search-engines" => "Arama Motorları".to_string(),
        "about:import" => "İçe Aktar".to_string(),
        "about:import-bookmarks" => "İçe Aktar".to_string(),
        "about:security" => "Güvenlik ve TLS".to_string(),
        "about:shield" => "OxiShield — Gizlilik Kalkanı".to_string(),
        "about:performance" => "Performans ve Bellek".to_string(),
        "about:permissions" => "Site İzinleri".to_string(),
        _ => url.to_string(),
    }
}

pub fn nearest_zoom_preset(value: u16) -> u16 {
    ZOOM_PRESETS
        .iter()
        .copied()
        .min_by_key(|preset| preset.abs_diff(value))
        .unwrap_or(DEFAULT_ZOOM_PERCENT)
}

fn default_zoom_percent() -> u16 {
    DEFAULT_ZOOM_PERCENT
}

pub struct PendingTab {
    pub source_tab_id: u32,
    pub url: String,
    pub incognito: bool,
}

struct PendingDownload {
    id: u64,
    tab_id: u32,
    url: String,
    path: PathBuf,
    incognito: bool,
}

struct AmbiguousDownloadFailure {
    tab_id: u32,
    url: String,
    incognito: bool,
    candidate_ids: Vec<u64>,
    finished_at: u64,
}

/// Tek profil kapsamlı `about:purge-tracker-cookies` isteği.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CookiePurgeScope {
    Normal,
    Incognito(u32),
}

static NEXT_SEARCH_OWNER_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Browser ana durumu
pub struct Browser {
    search_owner_id: u64,
    bookmarks_rev: u64,
    history_rev: u64,
    last_history_append: Option<(u64, usize)>,
    cookies_rev: u64,
    ui_managed_fast_persist: bool,
    private_permissions: HashMap<String, crate::site_security::SitePermissions>,
    pub(crate) private_cookies: Vec<CookieItem>,
    pub tab_groups: crate::tab_groups::TabGroupRegistry,
    sync_preview: Option<SyncPreview>,
    pub tabs: Vec<Tab>,
    pub(crate) tab_mru: Vec<u32>,
    pub active_tab: usize,
    pub current_url: String,
    pub page_title: String,
    pub dom_tree: Option<Node>,
    pub stylesheet: css::Stylesheet,
    pub layout_result: Option<LayoutBox>,
    pub(crate) layout_revision: u64,
    last_layout_viewport: Option<(f32, f32)>,
    pub styles: HashMap<crate::dom::NodeId, style::ComputedStyle>,
    pub loading: bool,
    pub status_message: String,
    pub next_tab_id: u32,
    /// Scroll offset (pixels scrolled down from top)
    pub scroll_offset: f32,
    /// URL bar interaction state
    pub url_bar_focused: bool,
    pub url_bar_text: String,
    pub url_bar_select_all: bool,
    /// Viewport height for scroll calculations
    pub viewport_height: f32,
    pub profile: ProfileStore,
    pub pending_new_tabs: Vec<PendingTab>,
    pending_downloads: Vec<PendingDownload>,
    ambiguous_download_failures: Vec<AmbiguousDownloadFailure>,
    next_download_id: u64,
    download_live_by_op: HashMap<u64, DownloadLiveEntry>,
    download_live_by_idx: HashMap<usize, u64>,
    pub pending_internal_navs: Vec<(u32, String)>,
    pub last_find_query: String,
    pub find_bar_active: bool,
    pub autofill: crate::autofill::AutofillConsentManager,
    pub vault_locker: crate::vault_locker::VaultLocker,
    pub vault_ui_feedback: Option<(bool, String)>,
    pub import_ui_feedback: Option<(bool, String)>,
    pub bookmark_ui_feedback: Option<(bool, String)>,
    pub last_bookmark_undo: Option<BookmarkUndoEntry>,
    pub bookmark_import_preview: Option<BookmarkImportPreview>,
    pub vault_search_query: String,
    pub vault_generated_password: String,
    pub shield: crate::shield::PrivacyShield,
    pub closed_tabs: Vec<ClosedTab>,
    pub live_webview_count: usize,
    pub sleeping_tab_count: usize,
    pub pending_sleep_now: bool,
    pub profile_exit_confirm_pending: bool,
    pub pending_exit_without_saving: bool,
    pub ubol_status: crate::adblock::UbolStatus,
    pub pending_ubol_install: bool,
    pub pending_cws_installs: Vec<String>,
    pub tracker_cookies_purged: u64,
    private_tracker_cookies_purged: u64,
    pub pending_cookie_purge: bool,
    pub pending_cookie_purge_requests: Vec<CookiePurgeScope>,
    pub startup_metrics: crate::telemetry::StartupMetrics,
}

impl Browser {
    pub fn new() -> Self {
        let startup_metrics = crate::telemetry::StartupMetrics::new();
        let mut browser = Self::with_profile(ProfileStore::load_default());
        browser.startup_metrics = startup_metrics;
        browser
    }

    pub fn with_profile(mut profile: ProfileStore) -> Self {
        let interrupted_at = now_secs();
        let mut interrupted_downloads = false;
        let mut next_download_id = 1_u64;
        let mut download_live_by_op = HashMap::new();
        let mut download_live_by_idx = HashMap::new();
        for (idx, item) in profile.data.downloads.iter_mut().enumerate() {
            if item.state == DownloadState::InProgress {
                item.state = DownloadState::Failed;
                item.finished_at.get_or_insert(interrupted_at);
                interrupted_downloads = true;
                let op_id = next_download_id;
                next_download_id = next_download_id.saturating_add(1);
                download_live_by_op.insert(
                    op_id,
                    DownloadLiveEntry {
                        op_id,
                        record_idx: Some(idx),
                        url: item.url.clone(),
                        path: item.path.clone(),
                        started_at: item.started_at,
                        received_bytes: None,
                        total_bytes: None,
                        speed_bps: None,
                        eta_secs: None,
                        can_cancel: false,
                        interrupt_reason: DownloadInterruptReason::Interrupted,
                        estimator: None,
                    },
                );
                download_live_by_idx.insert(idx, op_id);
            }
        }
        if interrupted_downloads {
            profile.save_background();
        }
        let vault_locker = crate::vault_locker::VaultLocker::load_for_profile(&profile.path);
        let profile_dir = profile
            .path
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let ubol_status = match crate::adblock::detect_installed_ubol(&profile_dir) {
            Some((_, meta)) => crate::adblock::UbolStatus::Installed(meta),
            None => crate::adblock::UbolStatus::NotInstalled,
        };
        let mut shield = crate::shield::PrivacyShield::new();
        shield.enabled = profile
            .data
            .settings
            .shield_enabled
            .unwrap_or(profile.data.settings.adblock_ubol_enabled);
        shield.https_only = profile.data.settings.shield_https_only;
        Self {
            search_owner_id: NEXT_SEARCH_OWNER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            bookmarks_rev: 0,
            history_rev: 0,
            last_history_append: None,
            cookies_rev: 0,
            ui_managed_fast_persist: false,
            tabs: Vec::new(),
            tab_mru: Vec::new(),
            tab_groups: Default::default(),
            private_permissions: HashMap::new(),
            private_cookies: Vec::new(),
            active_tab: 0,
            current_url: String::new(),
            page_title: String::new(),
            dom_tree: None,
            stylesheet: css::Stylesheet::empty(),
            layout_result: None,
            layout_revision: 0,
            last_layout_viewport: None,
            styles: HashMap::new(),
            loading: false,
            status_message: "OxiBrowser'a hoş geldiniz!".to_string(),
            next_tab_id: 1,
            scroll_offset: 0.0,
            url_bar_focused: false,
            url_bar_text: String::new(),
            url_bar_select_all: false,
            viewport_height: 600.0,
            profile,
            pending_new_tabs: Vec::new(),
            pending_downloads: Vec::new(),
            ambiguous_download_failures: Vec::new(),
            next_download_id,
            download_live_by_op,
            download_live_by_idx,
            pending_internal_navs: Vec::new(),
            sync_preview: None,
            last_find_query: String::new(),
            find_bar_active: false,
            autofill: crate::autofill::AutofillConsentManager::new(),
            vault_locker,
            vault_ui_feedback: None,
            import_ui_feedback: None,
            bookmark_ui_feedback: None,
            last_bookmark_undo: None,
            bookmark_import_preview: None,
            vault_search_query: String::new(),
            vault_generated_password: String::new(),
            shield,
            closed_tabs: Vec::new(),
            live_webview_count: 0,
            sleeping_tab_count: 0,
            pending_sleep_now: false,
            profile_exit_confirm_pending: false,
            pending_exit_without_saving: false,
            ubol_status,
            pending_ubol_install: false,
            pending_cws_installs: Vec::new(),
            tracker_cookies_purged: 0,
            private_tracker_cookies_purged: 0,
            pending_cookie_purge: false,
            pending_cookie_purge_requests: Vec::new(),
            startup_metrics: crate::telemetry::StartupMetrics::new(),
        }
    }

    pub fn profile_dir(&self) -> PathBuf {
        self.profile
            .path
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn bookmarks_revision(&self) -> u64 {
        self.bookmarks_rev
    }

    pub fn history_revision(&self) -> u64 {
        self.history_rev
    }

    pub fn search_data_revision(&self) -> (u64, u64) {
        (self.bookmarks_rev, self.history_rev)
    }

    pub(crate) fn search_data_owner_id(&self) -> u64 {
        self.search_owner_id
    }

    pub fn window_owner_id(&self) -> u64 {
        self.search_owner_id
    }

    pub fn mru_tab_ids_with_visited_len(&self, out: &mut Vec<u32>) -> usize {
        out.clear();
        out.reserve(self.tabs.len());
        if self.tabs.is_empty() {
            return 0;
        }
        let use_set = self.tabs.len() > 16;
        let open_ids: Option<std::collections::HashSet<u32>> =
            use_set.then(|| self.tabs.iter().map(|t| t.id).collect());
        let mut seen: Option<std::collections::HashSet<u32>> =
            use_set.then(|| std::collections::HashSet::with_capacity(self.tabs.len()));
        if let Some(active_id) = self.active_tab_id() {
            if self.tab_mru.contains(&active_id) {
                out.push(active_id);
                if let Some(ref mut s) = seen {
                    s.insert(active_id);
                }
            }
        }
        for &id in &self.tab_mru {
            let is_open = match &open_ids {
                Some(set) => set.contains(&id),
                None => self.tabs.iter().any(|t| t.id == id),
            };
            if !is_open {
                continue;
            }
            let is_new = match &mut seen {
                Some(s) => s.insert(id),
                None => !out.contains(&id),
            };
            if is_new {
                out.push(id);
            }
        }
        let visited_len = out.len();
        if let Some(active_id) = self.active_tab_id() {
            let is_new = match &mut seen {
                Some(s) => s.insert(active_id),
                None => !out.contains(&active_id),
            };
            if is_new {
                out.push(active_id);
            }
        }
        for tab in &self.tabs {
            let is_new = match &mut seen {
                Some(s) => s.insert(tab.id),
                None => !out.contains(&tab.id),
            };
            if is_new {
                out.push(tab.id);
            }
        }
        visited_len
    }

    pub fn mru_tab_ids_into(&self, out: &mut Vec<u32>) {
        let _ = self.mru_tab_ids_with_visited_len(out);
    }

    pub fn mru_tab_ids(&self) -> Vec<u32> {
        let mut out = Vec::new();
        self.mru_tab_ids_into(&mut out);
        out
    }

    pub fn previous_active_tab_id(&self) -> Option<u32> {
        let active_id = self.active_tab_id();
        self.tab_mru
            .iter()
            .copied()
            .find(|&id| Some(id) != active_id && self.tabs.iter().any(|t| t.id == id))
    }

    fn expand_active_tab_group(&mut self) -> bool {
        let Some((id, group_id)) = self.active_tab().map(|t| (t.id, t.group_id)) else {
            return false;
        };
        let by_tab = self.tab_groups.expand_group_for_tab(id);
        let by_field = group_id.is_some_and(|gid| self.tab_groups.expand_group(gid));
        by_tab || by_field
    }

    pub(crate) fn with_temp_active_tab<R>(
        &mut self,
        tab_id: u32,
        f: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        let prev_idx = self.active_tab;
        let prev_id = self.active_tab_id();
        let prev_url = self.current_url.clone();
        let prev_url_bar = self.url_bar_text.clone();
        let prev_title = self.page_title.clone();
        let prev_loading = self.loading;
        let target_idx = self.tabs.iter().position(|t| t.id == tab_id)?;
        self.active_tab = target_idx;
        self.sync_active_tab_globals_without_mru();
        let out = f(self);
        if let Some(id) = prev_id {
            if let Some(pos) = self.tabs.iter().position(|t| t.id == id) {
                self.active_tab = pos;
                self.sync_active_tab_globals_without_mru();
            } else {
                self.active_tab = prev_idx.min(self.tabs.len().saturating_sub(1));
                self.sync_active_tab_globals_without_mru();
            }
        } else {
            self.active_tab = prev_idx.min(self.tabs.len().saturating_sub(1));
            self.current_url = prev_url;
            self.url_bar_text = prev_url_bar;
            self.page_title = prev_title;
            self.loading = prev_loading;
        }
        Some(out)
    }

    fn record_tab_mru(&mut self, id: u32) {
        if self.tab_mru.first() == Some(&id) {
            return;
        }
        if let Some(pos) = self.tab_mru.iter().position(|&existing| existing == id) {
            self.tab_mru.remove(pos);
        }
        self.tab_mru.insert(0, id);
    }

    fn sanitize_session_tab_mru(
        dst: &mut Vec<u32>,
        session_tabs: &[Tab],
        source_mru: &[u32],
        persist_mru: bool,
    ) {
        dst.clear();
        if !persist_mru || session_tabs.is_empty() {
            return;
        }
        let use_set = session_tabs.len() > 16 || source_mru.len() > 16;
        let open_ids: Option<std::collections::HashSet<u32>> =
            use_set.then(|| session_tabs.iter().map(|t| t.id).collect());
        let mut seen: Option<std::collections::HashSet<u32>> =
            use_set.then(|| std::collections::HashSet::with_capacity(session_tabs.len()));
        dst.reserve(source_mru.len().min(session_tabs.len()));
        for &id in source_mru {
            let is_open = match &open_ids {
                Some(set) => set.contains(&id),
                None => session_tabs.iter().any(|t| t.id == id),
            };
            if !is_open {
                continue;
            }
            let is_new = match &mut seen {
                Some(s) => s.insert(id),
                None => !dst.contains(&id),
            };
            if is_new {
                dst.push(id);
            }
        }
    }

    pub(crate) fn last_history_append(&self) -> Option<(u64, usize)> {
        self.last_history_append
    }

    fn bump_bookmarks_rev(&mut self) {
        self.bookmarks_rev = self.bookmarks_rev.wrapping_add(1);
    }

    fn bump_history_rev(&mut self) {
        self.history_rev = self.history_rev.wrapping_add(1);
        self.last_history_append = None;
    }

    fn bump_cookies_rev(&mut self) {
        self.cookies_rev = self.cookies_rev.wrapping_add(1);
    }

    fn clear_cookie_records(&mut self) {
        if !self.profile.data.cookies.is_empty() {
            self.profile.data.cookies.clear();
            self.bump_cookies_rev();
        }
    }

    pub fn set_dns_provider(&mut self, provider: crate::dns::DnsProvider) {
        self.profile.data.settings.dns_provider = provider;
        let webview_dir = self.profile_dir().join("webview2-data");
        let _ = crate::dns::apply_doh_to_webview_local_state(&webview_dir, provider);
        let _ = self.profile.save();
        self.status_message = format!("DNS: {} (yeni açılışta tam uygulanır)", provider.label_tr());
    }

    pub fn set_cookie_policy(&mut self, policy: crate::cookies::CookiePolicyMode) {
        self.profile.data.settings.cookie_policy = policy;
        if matches!(
            policy,
            crate::cookies::CookiePolicyMode::StandardBlockTrackers
                | crate::cookies::CookiePolicyMode::EssentialOnly
        ) {
            self.pending_cookie_purge = true;
        }
        let _ = crate::tracker_guard::apply_privacy_prefs_to_webview(
            &self.profile_dir().join("webview2-data"),
            policy != crate::cookies::CookiePolicyMode::AllowAll,
        );
        let _ = self.profile.save();
        self.status_message = format!("Çerez politikası güncellendi: {}", policy.label_tr());
    }

    pub fn toggle_auto_purge_tracker_cookies(&mut self) {
        let next = !self.profile.data.settings.auto_purge_tracker_cookies;
        self.profile.data.settings.auto_purge_tracker_cookies = next;
        self.profile.save_background();
        self.status_message = if next {
            "Otomatik izleyici çerez temizliği açıldı.".to_string()
        } else {
            "Otomatik izleyici çerez temizliği kapatıldı.".to_string()
        };
    }

    pub fn allow_cookie_domain(&mut self, domain: &str) {
        let norm = domain.trim().trim_matches('.').to_ascii_lowercase();
        if norm.is_empty() || norm.chars().any(|c| c.is_control() || c.is_whitespace()) {
            self.status_message = "Geçersiz cookie istisna alan adı.".to_string();
            return;
        }
        if !self.profile.data.settings.cookie_allowlist.contains(&norm) {
            self.profile.data.settings.cookie_allowlist.push(norm.clone());
            self.profile.data.settings.cookie_allowlist.sort();
            let _ = self.profile.save();
            self.status_message = format!("{norm} çerez istisna listesine eklendi.");
        } else {
            self.status_message = format!("{norm} zaten istisna listesinde.");
        }
    }

    pub fn unallow_cookie_domain(&mut self, domain: &str) {
        let norm = domain.trim().trim_matches('.').to_ascii_lowercase();
        let before = self.profile.data.settings.cookie_allowlist.len();
        self.profile
            .data
            .settings
            .cookie_allowlist
            .retain(|d| d.trim().trim_matches('.').to_ascii_lowercase() != norm);
        if self.profile.data.settings.cookie_allowlist.len() != before {
            let _ = self.profile.save();
            self.status_message = format!("{norm} çerez istisna listesinden kaldırıldı.");
        } else {
            self.status_message = format!("{norm} istisna listesinde bulunamadı.");
        }
    }

    fn visible_purge_count(&self) -> u64 {
        if self.active_tab().is_some_and(|t| t.incognito) {
            self.private_tracker_cookies_purged
        } else {
            self.tracker_cookies_purged
        }
    }

    pub(crate) fn record_private_purge(&mut self, count: usize) {
        self.private_tracker_cookies_purged =
            self.private_tracker_cookies_purged.saturating_add(count as u64);
    }

    pub fn record_tracker_cookies_purged(&mut self, count: usize) {
        self.tracker_cookies_purged = self.tracker_cookies_purged.saturating_add(count as u64);
        if count > 0 {
            self.status_message = format!("{count} izleyici çerez otomatik temizlendi.");
        }
    }

    fn toggle_ubol_adblock_state(&mut self) -> bool {
        let next = !self.profile.data.settings.adblock_ubol_enabled;
        self.profile.data.settings.adblock_ubol_enabled = next;
        self.profile.data.settings.shield_enabled = Some(next);
        self.shield.enabled = next;
        self.status_message = if next {
            "Reklam engelleyici (uBlock Origin Lite + OxiShield) açıldı.".to_string()
        } else {
            "Reklam engelleyici kapatıldı (tehlikeli şemalar hâlâ engellenir).".to_string()
        };
        next
    }

    pub fn toggle_ubol_adblock(&mut self) -> bool {
        let next = self.toggle_ubol_adblock_state();
        let _ = crate::extensions::sync_all_active_extensions(
            &self.profile_dir(),
            next,
            &self.profile.data.extensions,
        );
        self.profile.save_background();
        next
    }

    /// Ana sayfa URL'sini doğrular: boş veya `about:welcome` kabul edilir;
    /// bunun dışında yalnızca geçerli `http://` veya `https://` adresleri kabul edilir.
    pub fn validate_home_url(raw: &str) -> Result<String, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:welcome") {
            return Ok("about:welcome".to_string());
        }
        if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Err("Ana sayfa adresi geçersiz kontrol karakteri içeriyor.".to_string());
        }
        let parsed = url::Url::parse(trimmed)
            .map_err(|_| "Ana sayfa için geçerli bir http:// veya https:// adresi girin.".to_string())?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err("Yalnızca http://, https:// veya Giriş Sayfası kullanılabilir.".to_string());
        }
        Ok(parsed.to_string())
    }

    pub fn set_home_url(&mut self, raw: &str) -> Result<String, String> {
        let valid = Self::validate_home_url(raw)?;
        self.profile.data.settings.home_url = valid.clone();
        self.save_ordinary_profile_change();
        self.status_message = if valid == "about:welcome" {
            "Ana sayfa OxiBrowser Giriş Sayfası olarak ayarlandı.".to_string()
        } else {
            format!("Ana sayfa güncellendi: {valid}")
        };
        Ok(valid)
    }

    pub fn new_tab_target_url(&self) -> String {
        if self.profile.data.settings.new_tab_uses_home {
            self.profile.data.settings.home_url.clone()
        } else {
            "about:welcome".to_string()
        }
    }

    pub fn toggle_new_tab_uses_home(&mut self) -> bool {
        let next = !self.profile.data.settings.new_tab_uses_home;
        self.profile.data.settings.new_tab_uses_home = next;
        self.profile.save_background();
        self.status_message = if next {
            "Yeni sekmeler artık ana sayfa adresini açacak.".to_string()
        } else {
            "Yeni sekmeler artık Giriş Sayfasını açacak.".to_string()
        };
        next
    }

    pub fn effective_download_dir(&self) -> PathBuf {
        if let Some(ref custom) = self.profile.data.settings.download_dir {
            if custom.is_dir() {
                return custom.clone();
            }
        }
        dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    pub fn set_download_dir(&mut self, dir: Option<PathBuf>) -> Result<PathBuf, String> {
        match dir {
            None => {
                self.profile.data.settings.download_dir = None;
                self.save_ordinary_profile_change();
                let eff = self.effective_download_dir();
                self.status_message = format!("İndirme klasörü varsayılana döndürüldü: {}", eff.display());
                Ok(eff)
            }
            Some(path) => {
                let valid = crate::win_focus::validate_download_dir(&path)?;
                self.profile.data.settings.download_dir = Some(valid.clone());
                self.save_ordinary_profile_change();
                self.status_message = format!("İndirme klasörü güncellendi: {}", valid.display());
                Ok(valid)
            }
        }
    }

    /// Yeni sekme aç
    pub fn new_tab(&mut self, url: &str) -> u32 {
        self.new_tab_with_options(url, false)
    }

    /// Yeni sekme aç (incognito seçeneği ile)
    pub fn new_tab_with_options(&mut self, url: &str, incognito: bool) -> u32 {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let initial_url = if url.trim().is_empty() {
            "about:welcome".to_string()
        } else {
            net::normalize_url(url)
        };

        let tab = Tab {
            id,
            title: if initial_url == "about:welcome" {
                if incognito {
                    "Gizli Sekme".to_string()
                } else {
                    "Yeni Sekme".to_string()
                }
            } else {
                initial_url.clone()
            },
            url: initial_url.clone(),
            history: vec![initial_url],
            history_pos: 0,
            zoom_percent: DEFAULT_ZOOM_PERCENT,
            loading: false,
            incognito,
            pinned: false,
            group_id: None,
            audible: false,
            muted: false,
            favicon_url: None,
        };

        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.sync_active_tab_to_globals();
        id
    }

    pub fn new_incognito_tab(&mut self, url: &str) -> u32 {
        self.new_tab_with_options(url, true)
    }

    /// Yeni sekme aç ve içeriğini hazırla.
    pub fn open_new_tab(&mut self, url: Option<&str>) -> u32 {
        self.new_tab(url.unwrap_or(""))
    }

    pub fn restore_session_or_welcome(&mut self, initial_url: Option<&str>) {
        if let Some(url) = initial_url {
            if !self.profile.data.settings.restore_session {
                self.tabs.clear();
                self.tab_mru.clear();
                self.active_tab = 0;
                self.new_tab(url);
                self.sync_active_tab_to_globals();
                return;
            }
        }

        if self.profile.data.settings.restore_session && !self.profile.data.session_tabs.is_empty()
        {
            self.tabs = self.profile.data.session_tabs.clone();
            for tab in &mut self.tabs {
                if tab.url.trim().is_empty() {
                    if let Some(recovered) = tab
                        .history
                        .get(tab.history_pos)
                        .filter(|url| !url.trim().is_empty())
                        .cloned()
                    {
                        tab.url = recovered;
                    }
                }
            }
            self.tabs.retain(|t| !t.incognito && t.url != "about:profile-save");
            self.tab_groups = crate::tab_groups::TabGroupRegistry::restore(
                &self.profile.data.tab_groups, &mut self.tabs,
            );
            Self::sanitize_session_tab_mru(
                &mut self.tab_mru,
                &self.tabs,
                &self.profile.data.session_tab_mru,
                self.profile.data.settings.ctrl_tab_mru,
            );
            self.active_tab = self
                .profile
                .data
                .active_tab
                .min(self.tabs.len().saturating_sub(1));
            self.next_tab_id = self
                .tabs
                .iter()
                .map(|tab| tab.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            if initial_url.is_some() {
                if let Some(restored_active_id) = self.active_tab_id() {
                    self.record_tab_mru(restored_active_id);
                }
            }
        } else {
            self.tab_mru.clear();
        }

        if let Some(url) = initial_url {
            self.new_tab(url);
        } else if self.tabs.is_empty() {
            let home = self.profile.data.settings.home_url.clone();
            self.new_tab(&home);
        }

        self.expand_active_tab_group();
        self.sync_active_tab_to_globals();
    }

    pub fn active_tab_id(&self) -> Option<u32> {
        self.tabs.get(self.active_tab).map(|tab| tab.id)
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active_tab)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active_tab)
    }

    pub fn tab(&self, id: u32) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn tab_mut(&mut self, id: u32) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn switch_to_tab_id_detailed(&mut self, id: u32) -> TabSwitchResult {
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
            let group_id = self.tabs[index].group_id;
            let expanded_by_tab = self.tab_groups.expand_group_for_tab(id);
            let expanded_by_field = group_id.is_some_and(|gid| self.tab_groups.expand_group(gid));
            let active_changed = self.active_tab != index;
            self.active_tab = index;
            self.sync_active_tab_to_globals();
            TabSwitchResult {
                found: true,
                active_changed,
                group_expanded: expanded_by_tab || expanded_by_field,
            }
        } else {
            TabSwitchResult {
                found: false,
                active_changed: false,
                group_expanded: false,
            }
        }
    }

    pub fn switch_to_tab_id_for_window(
        &mut self,
        expected_window_id: u64,
        id: u32,
    ) -> TabSwitchResult {
        if expected_window_id != self.search_owner_id {
            return TabSwitchResult {
                found: false,
                active_changed: false,
                group_expanded: false,
            };
        }
        self.switch_to_tab_id_detailed(id)
    }

    pub fn switch_to_tab_id(&mut self, id: u32) -> bool {
        self.switch_to_tab_id_detailed(id).found
    }

    pub fn switch_to_previous_active_tab(&mut self) -> Option<u32> {
        let prev_id = self.previous_active_tab_id()?;
        self.switch_to_tab_id(prev_id).then_some(prev_id)
    }

    pub fn close_tab_by_id(&mut self, id: u32) -> bool {
        if self.tabs.len() <= 1 {
            return false;
        }
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return false;
        };
        if self.tabs[index].pinned {
            self.status_message = "Sabitlenmiş sekme kapatılamaz (önce sabitlemeyi kaldırın).".to_string();
            return false;
        }
        self.shield.clear_tab(id);
        let removed = self.tabs.remove(index);
        self.tab_mru.retain(|&existing| existing != id);
        if index < self.active_tab { self.active_tab -= 1; }
        if removed.incognito && !self.tabs.iter().any(|tab| tab.incognito) {
            self.private_permissions.clear();
            self.private_cookies.clear();
            self.private_tracker_cookies_purged = 0;
        }
        if !removed.incognito && removed.url != "about:blank" {
            self.closed_tabs.push(ClosedTab {
                title: removed.title,
                url: removed.url,
                zoom_percent: removed.zoom_percent,
                pinned: removed.pinned,
            });
            if self.closed_tabs.len() > MAX_CLOSED_TABS {
                let overflow = self.closed_tabs.len() - MAX_CLOSED_TABS;
                self.closed_tabs.drain(0..overflow);
            }
        }
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len().saturating_sub(1);
        }
        self.expand_active_tab_group();
        self.sync_active_tab_to_globals();
        self.persist_session_internal();
        true
    }

    pub fn reopen_last_closed_tab(&mut self) -> Option<u32> {
        let closed = self.closed_tabs.pop()?;
        let id = self.new_tab_with_options(&closed.url, false);
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            if !closed.title.is_empty() {
                tab.title = closed.title;
            }
            tab.zoom_percent = closed.zoom_percent;
            tab.pinned = closed.pinned;
        }
        if closed.pinned {
            self.tabs.sort_by_key(|t| !t.pinned);
            if let Some(idx) = self.tabs.iter().position(|t| t.id == id) {
                self.active_tab = idx;
            }
        }
        self.sync_active_tab_to_globals();
        self.persist_session_internal();
        Some(id)
    }

    pub fn toggle_pin_tab(&mut self, id: u32) -> bool {
        let active_id = self.active_tab_id();
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        tab.pinned = !tab.pinned;
        let now_pinned = tab.pinned;
        self.tabs.sort_by_key(|t| !t.pinned);
        if let Some(aid) = active_id {
            if let Some(idx) = self.tabs.iter().position(|t| t.id == aid) {
                self.active_tab = idx;
            }
        }
        self.sync_active_tab_to_globals();
        self.persist_session_internal();
        now_pinned
    }

    pub fn switch_to_tab_index(&mut self, idx: usize) -> bool {
        let Some(id) = self.tabs.get(idx).map(|t| t.id) else {
            return false;
        };
        self.switch_to_tab_id(id)
    }

    /// Sekmeyi yeni indekse taşır; sabitlenmiş (pinned) / normal grup sınırını korur
    /// ve `active_tab` indeksinin aynı sekmeyi izlemesini sağlar.
    pub fn move_tab(&mut self, from_idx: usize, to_idx: usize) -> bool {
        let pinned_flags: Vec<bool> = self.tabs.iter().map(|t| t.pinned).collect();
        let Some(dest) = crate::tab_drag::clamp_tab_destination(&pinned_flags, from_idx, to_idx)
        else {
            return false;
        };
        if dest == from_idx {
            return false;
        }
        let active_id = self.active_tab_id();
        let tab = self.tabs.remove(from_idx);
        self.tabs.insert(dest, tab);
        if let Some(aid) = active_id {
            if let Some(pos) = self.tabs.iter().position(|t| t.id == aid) {
                self.active_tab = pos;
            }
        }
        self.sync_active_tab_to_globals();
        self.persist_session_internal();
        true
    }

    pub fn move_active_tab_by(&mut self, delta: isize) -> bool {
        if self.tabs.len() <= 1 || delta == 0 {
            return false;
        }
        let from = self.active_tab;
        let raw_to = (from as isize + delta).clamp(0, (self.tabs.len() - 1) as isize) as usize;
        self.move_tab(from, raw_to)
    }

    pub fn switch_to_prev_tab(&mut self) -> Option<u32> {
        if self.tabs.is_empty() {
            return None;
        }
        let idx = if self.active_tab == 0 {
            self.tabs.len() - 1
        } else {
            self.active_tab - 1
        };
        let id = self.tabs[idx].id;
        self.switch_to_tab_id(id).then_some(id)
    }

    pub fn toggle_bookmarks_bar(&mut self) -> bool {
        let next = !self.profile.data.settings.show_bookmarks_bar;
        self.profile.data.settings.show_bookmarks_bar = next;
        self.profile.save_background();
        next
    }

    pub fn set_theme_mode(&mut self, mode: crate::theme::ThemeMode) {
        self.profile.data.settings.theme_mode = mode;
        self.profile.save_background();
        self.status_message = format!("Tema: {}", mode.label_tr());
    }

    pub fn cycle_theme_mode(&mut self) -> crate::theme::ThemeMode {
        let next = match self.profile.data.settings.theme_mode {
            crate::theme::ThemeMode::System => crate::theme::ThemeMode::Light,
            crate::theme::ThemeMode::Light => crate::theme::ThemeMode::Dark,
            crate::theme::ThemeMode::Dark => crate::theme::ThemeMode::System,
        };
        self.set_theme_mode(next);
        next
    }

    pub fn toggle_ctrl_tab_mru(&mut self) -> bool {
        let next = !self.profile.data.settings.ctrl_tab_mru;
        self.profile.data.settings.ctrl_tab_mru = next;
        self.status_message = if next {
            "Ctrl+Tab sırası: Son kullanım (MRU).".to_string()
        } else {
            "Ctrl+Tab sırası: Sıralı sekme düzeni.".to_string()
        };
        self.persist_session_internal();
        next
    }

    pub fn toggle_vertical_tabs(&mut self) -> bool {
        let next = !self.profile.data.settings.vertical_tabs;
        self.profile.data.settings.vertical_tabs = next;
        self.profile.save_background();
        self.status_message = if next {
            "Dikey sekmeler açıldı.".to_string()
        } else {
            "Dikey sekmeler kapatıldı.".to_string()
        };
        next
    }

    pub fn toggle_toolbar_pin(&mut self, action: crate::navbar::QuickAction) -> bool {
        let next = self.profile.data.settings.toolbar_pins.toggle(action);
        self.profile.save_background();
        self.status_message = if next {
            format!("{} araç çubuğuna sabitlendi.", action.label_tr())
        } else {
            format!("{} araç çubuğundan gizlendi.", action.label_tr())
        };
        next
    }

    pub fn set_toolbar_pin(&mut self, action: crate::navbar::QuickAction, pinned: bool) {
        self.profile.data.settings.toolbar_pins.set_pinned(action, pinned);
        self.profile.save_background();
        self.status_message = if pinned {
            format!("{} araç çubuğuna sabitlendi.", action.label_tr())
        } else {
            format!("{} araç çubuğundan gizlendi.", action.label_tr())
        };
    }

    pub fn reset_toolbar_pins(&mut self) {
        self.profile.data.settings.toolbar_pins = crate::navbar::ToolbarPins::default();
        self.profile.save_background();
        self.status_message = "Araç çubuğu kısayolları varsayılana döndürüldü.".to_string();
    }

    /// Aynı pencerede ve aynı gizlilik modunda eşleşen iç sayfa sekmesi varsa ona geçer,
    /// yoksa mevcut sekme içeriğini değiştirmeden aynı gizlilik modunda yeni sekme açar.
    /// `(tab_id, created_new)` döndürür.
    pub fn open_or_focus_internal_tab(&mut self, target_url: &str) -> (u32, bool) {
        let refs: Vec<(u32, &str, bool)> = self
            .tabs
            .iter()
            .map(|t| (t.id, t.url.as_str(), t.incognito))
            .collect();
        match crate::navbar::plan_internal_tab_open(&refs, self.active_tab, target_url) {
            crate::navbar::InternalTabOpenPlan::FocusExisting(id) => {
                self.switch_to_tab_id(id);
                (id, false)
            }
            crate::navbar::InternalTabOpenPlan::OpenNew { incognito } => {
                let id = self.new_tab_with_options(target_url, incognito);
                (id, true)
            }
        }
    }

    pub fn queue_cws_extension_install(&mut self, ext_id: String) -> bool {
        let id = ext_id.trim().to_ascii_lowercase();
        if !crate::extensions::is_valid_extension_id(&id) {
            self.status_message = "Geçersiz Chrome uzantı kimliği.".to_string();
            return false;
        }
        if self.pending_cws_installs.iter().any(|existing| existing == &id) {
            self.status_message = format!("Uzantı zaten indiriliyor ({id})...");
            return false;
        }
        if self.pending_cws_installs.len() >= 8 {
            self.status_message = "Uzantı kurulum kuyruğu dolu; lütfen bekleyin.".to_string();
            return false;
        }
        self.pending_cws_installs.push(id.clone());
        self.status_message = format!("Uzantı Chrome Web Store'dan indiriliyor ({id})...");
        true
    }

    pub fn take_pending_cws_installs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_cws_installs)
    }

    pub fn record_extension_installed(&mut self, name: String, path: PathBuf, version: &str) {
        let clean_name: String = name.trim().chars().take(120).collect();
        let display_name = if clean_name.is_empty() {
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Uzantı")
                .to_string()
        } else {
            clean_name
        };
        if let Some(existing) = self
            .profile
            .data
            .extensions
            .iter_mut()
            .find(|ext| ext.path == path)
        {
            existing.name = display_name.clone();
            existing.enabled = true;
            existing.installed_at = now_secs();
        } else {
            self.profile.data.extensions.push(ExtensionItem {
                name: display_name.clone(),
                path,
                enabled: true,
                installed_at: now_secs(),
            });
        }
        let _ = self.profile.save();
        self.status_message = format!("{display_name} v{version} kuruldu (yeni sekmelerde etkin).");
    }

    pub fn toggle_extension_at(&mut self, index: usize) {
        let Some(item) = self.profile.data.extensions.get_mut(index) else {
            self.status_message = "Geçersiz uzantı indeksi.".to_string();
            return;
        };
        item.enabled = !item.enabled;
        let name = item.name.clone();
        let enabled = item.enabled;
        self.profile.save_background();
        self.status_message = if enabled {
            format!("{name} etkinleştirildi (yeni sekmelerde yüklenir).")
        } else {
            format!("{name} devre dışı bırakıldı (yeni sekmelerde yüklenmez).")
        };
    }

    pub fn remove_extension_at(&mut self, index: usize) {
        if index >= self.profile.data.extensions.len() {
            self.status_message = "Geçersiz uzantı indeksi.".to_string();
            return;
        }
        let removed = self.profile.data.extensions.remove(index);
        let _ = crate::extensions::remove_managed_extension_dir(&self.profile_dir(), &removed.path);
        let _ = self.profile.save();
        self.status_message = format!("{} kaldırıldı.", removed.name);
    }

    pub fn handle_about_action(&mut self, action_url: &str) -> Option<NavigationTarget> {
        if let Some(raw_idx) = action_url.strip_prefix("about:action/ext-toggle/") {
            if let Ok(idx) = raw_idx.parse::<usize>() {
                self.toggle_extension_at(idx);
            } else {
                self.status_message = "Geçersiz uzantı indeksi.".to_string();
            }
            return Some(self.finish_internal_action("about:extensions"));
        }
        if let Some(raw_idx) = action_url.strip_prefix("about:action/ext-remove/") {
            if let Ok(idx) = raw_idx.parse::<usize>() {
                self.remove_extension_at(idx);
            } else {
                self.status_message = "Geçersiz uzantı indeksi.".to_string();
            }
            return Some(self.finish_internal_action("about:extensions"));
        }
        if let Some(raw_key) = action_url.strip_prefix("about:action/toggle-toolbar-pin/") {
            if let Some(action) = crate::navbar::QuickAction::from_key(raw_key) {
                self.toggle_toolbar_pin(action);
                return Some(self.finish_internal_action("about:settings"));
            }
            return None;
        }
        match action_url {
            "about:action/set-theme/system" => {
                self.set_theme_mode(crate::theme::ThemeMode::System);
                Some(self.finish_internal_action("about:settings"))
            }
            "about:action/set-theme/light" => {
                self.set_theme_mode(crate::theme::ThemeMode::Light);
                Some(self.finish_internal_action("about:settings"))
            }
            "about:action/set-theme/dark" => {
                self.set_theme_mode(crate::theme::ThemeMode::Dark);
                Some(self.finish_internal_action("about:settings"))
            }
            "about:action/toggle-vertical-tabs" => {
                self.toggle_vertical_tabs();
                Some(self.finish_internal_action("about:settings"))
            }
            "about:action/toggle-ctrl-tab-mru" => {
                self.toggle_ctrl_tab_mru();
                Some(self.finish_internal_action("about:settings"))
            }
            "about:action/reset-toolbar-pins" => {
                self.reset_toolbar_pins();
                Some(self.finish_internal_action("about:settings"))
            }
            _ => None,
        }
    }

    fn handle_performance_action(&mut self, url: &str) -> Option<NavigationTarget> {
        let profile = match url {
            "about:perf-hw-auto" => Some(crate::hw_accel::HwAccelProfile::Auto),
            "about:perf-hw-gpu" => Some(crate::hw_accel::HwAccelProfile::PerformanceGpu),
            "about:perf-hw-lowend" => Some(crate::hw_accel::HwAccelProfile::LowEnd15Yr),
            "about:perf-hw-software" => Some(crate::hw_accel::HwAccelProfile::SoftwareSafe),
            _ => None,
        };
        if let Some(profile) = profile {
            self.profile.data.settings.hw_accel_profile = profile;
            self.profile.data.settings.tab_sleep_minutes = profile.default_sleep_minutes();
            self.status_message = format!(
                "Donanım profili: {} (bir sonraki açılışta uygulanır).",
                profile.label_tr()
            );
        } else {
            match url {
                "about:perf-memory-saver-toggle" => {
                    self.profile.data.settings.memory_saver_enabled =
                        !self.profile.data.settings.memory_saver_enabled;
                    self.status_message = if self.profile.data.settings.memory_saver_enabled {
                        "Memory Saver açıldı.".to_string()
                    } else {
                        "Memory Saver kapatıldı.".to_string()
                    };
                }
                "about:perf-sleep-now" => {
                    self.pending_sleep_now = true;
                    self.status_message =
                        "Uyutulabilir arka plan sekmeleri uyutuluyor...".to_string();
                }
                _ => return None,
            }
        }
        // The UI session snapshot below already includes the updated settings.
        if !self.ui_managed_fast_persist {
            let _ = self.profile.save();
        }
        self.current_url = "about:performance".to_string();
        self.url_bar_text = self.current_url.clone();
        self.url_bar_focused = false;
        self.url_bar_select_all = false;
        self.find_bar_active = false;
        self.loading = false;
        self.scroll_offset = 0.0;
        if let Some(tab) = self.active_tab_mut() {
            tab.loading = false;
            tab.url = "about:performance".to_string();
            tab.title = title_for_url("about:performance");
        }
        self.persist_session_internal();
        Some(NavigationTarget::Html {
            html: self.about_page_html("about:performance"),
            url: "about:performance".to_string(),
        })
    }

    pub fn plan_navigation(&mut self, input: &str) -> NavigationTarget {
        let search_template = self.profile.data.settings.default_search_url.clone();
        let url = net::normalize_url_with_search(input, &search_template);
        if matches!(
            url.as_str(),
            "about:profile-retry"
                | "about:profile-exit-request"
                | "about:profile-exit-cancel"
                | "about:profile-exit-confirm"
        ) && self.current_url == "about:profile-save"
        {
            match url.as_str() {
                "about:profile-retry" => {
                    self.profile_exit_confirm_pending = false;
                    self.pending_exit_without_saving = false;
                    if self.profile.write_block == Some(WriteBlock::Directory)
                        && matches!(std::fs::symlink_metadata(&self.profile.path),
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                    {
                        self.profile.write_block = None;
                    }
                    self.status_message = match self.profile.save() {
                        Ok(()) => "Profil kaydedildi.".into(),
                        Err(err) => format!("Kaydedilemedi: {err}"),
                    };
                }
                "about:profile-exit-request" => {
                    if self.profile.last_write_error().is_some() {
                        self.profile_exit_confirm_pending = true;
                        self.pending_exit_without_saving = false;
                        self.status_message =
                            "Kaydetmeden çıkış için açık onay bekleniyor.".into();
                    } else {
                        self.profile_exit_confirm_pending = false;
                        self.status_message = "Profil zaten kaydedildi.".into();
                    }
                }
                "about:profile-exit-cancel" => {
                    self.profile_exit_confirm_pending = false;
                    self.pending_exit_without_saving = false;
                    self.status_message = "Kaydetmeden çıkış iptal edildi.".into();
                }
                "about:profile-exit-confirm" => {
                    if self.profile_exit_confirm_pending
                        && self.profile.last_write_error().is_some()
                    {
                        self.profile_exit_confirm_pending = false;
                        self.pending_exit_without_saving = true;
                        self.status_message = "Kaydetmeden çıkılıyor...".into();
                    } else {
                        self.profile_exit_confirm_pending = false;
                        self.pending_exit_without_saving = false;
                        self.status_message =
                            "Önce kaydetmeden çıkış uyarısını onaylayın.".into();
                    }
                }
                _ => {}
            }
            self.loading = false;
            if let Some(tab) = self.active_tab_mut() {
                tab.loading = false;
            }
            return self.navigation_target_for_url("about:profile-save");
        }
        if self.profile_exit_confirm_pending && !url.starts_with("about:profile-") {
            self.profile_exit_confirm_pending = false;
        }
        if self.sync_preview.as_ref().is_some_and(|preview| {
            Some(preview.tab_id) == self.active_tab_id() && !url.starts_with("about:sync-")
        }) {
            self.sync_preview = None;
        }
        if self.bookmark_import_preview.as_ref().is_some_and(|preview| {
            Some(preview.tab_id) == self.active_tab_id() && url != "about:bookmarks"
        }) {
            self.bookmark_import_preview = None;
        }
        if let Some(target) = self.handle_about_action(&url) {
            return target;
        }
        if let Some(target) = self.handle_performance_action(&url) {
            return target;
        }

        if matches!(url.as_str(), "about:shield-toggle" | "about:shield-https-toggle") {
            if url == "about:shield-toggle" {
                self.shield.enabled = !self.shield.enabled;
                self.profile.data.settings.shield_enabled = Some(self.shield.enabled);
                self.status_message = if self.shield.enabled {
                    "OxiShield etkinleştirildi.".to_string()
                } else {
                    "OxiShield devre dışı bırakıldı (tehlikeli şemalar hâlâ engellenir).".to_string()
                };
            } else {
                self.shield.https_only = !self.shield.https_only;
                self.profile.data.settings.shield_https_only = self.shield.https_only;
                self.status_message = if self.shield.https_only {
                    "HTTPS-Only modu açıldı (localhost muaf).".to_string()
                } else {
                    "HTTPS-Only modu kapatıldı.".to_string()
                };
            }
            let target_page = if url == "about:shield-https-toggle"
                && self.current_url == "about:settings"
            {
                "about:settings"
            } else {
                "about:shield"
            };
            return self.finish_internal_action(target_page);
        }

        if matches!(url.as_str(), "about:sync-export" | "about:sync-import"
            | "about:sync-import-tabs" | "about:sync-import-confirm" | "about:sync-cancel")
        {
            if self.current_url != "about:sync" {
                return self.navigation_target_for_url(&self.current_url);
            }
            let result = self.sync_action(&url);
            self.status_message = result.unwrap_or_else(|err| err);
            self.loading = false;
            if let Some(tab) = self.active_tab_mut() {
                tab.loading = false;
            }
            return self.navigation_target_for_url("about:sync");
        }

        if url == "about:clear-passwords" {
            self.clear_passwords();
            self.current_url = "about:passwords".to_string();
            self.url_bar_text = self.current_url.clone();
            self.url_bar_focused = false;
            self.url_bar_select_all = false;
            self.find_bar_active = false;
            self.loading = false;
            if let Some(tab) = self.active_tab_mut() {
                tab.loading = false;
                tab.url = "about:passwords".to_string();
                tab.title = title_for_url("about:passwords");
            }
            self.persist_session_internal();
            return NavigationTarget::Html {
                html: self.about_page_html("about:passwords"),
                url: "about:passwords".to_string(),
            };
        }

        if let Some(idx_str) = url.strip_prefix("about:delete-password-") {
            if let Ok(idx) = idx_str.trim().parse::<usize>() {
                self.delete_password_at(idx);
            } else {
                self.status_message = "Geçersiz şifre kaydı indeksi".to_string();
            }
            self.current_url = "about:passwords".to_string();
            self.url_bar_text = self.current_url.clone();
            self.url_bar_focused = false;
            self.url_bar_select_all = false;
            self.find_bar_active = false;
            self.loading = false;
            if let Some(tab) = self.active_tab_mut() {
                tab.loading = false;
                tab.url = "about:passwords".to_string();
                tab.title = title_for_url("about:passwords");
            }
            self.persist_session_internal();
            return NavigationTarget::Html {
                html: self.about_page_html("about:passwords"),
                url: "about:passwords".to_string(),
            };
        }

        if let Some(domain_raw) = url.strip_prefix("about:delete-cookies-") {
            if let Some(domain) = crate::cookies::percent_decode_domain(domain_raw) {
                self.delete_cookies_for_domain(&domain);
            } else {
                self.status_message = "Geçersiz cookie alan adı".to_string();
            }
            self.current_url = "about:cookies".to_string();
            self.url_bar_text = self.current_url.clone();
            self.url_bar_focused = false;
            self.url_bar_select_all = false;
            self.find_bar_active = false;
            self.loading = false;
            if let Some(tab) = self.active_tab_mut() {
                tab.loading = false;
                tab.url = "about:cookies".to_string();
                tab.title = title_for_url("about:cookies");
            }
            self.persist_session_internal();
            return NavigationTarget::Html {
                html: self.about_page_html("about:cookies"),
                url: "about:cookies".to_string(),
            };
        }

        if url == "about:clear-cookies" {
            self.clear_cookies();
            self.current_url = "about:cookies".to_string();
            self.url_bar_text = self.current_url.clone();
            self.url_bar_focused = false;
            self.url_bar_select_all = false;
            self.find_bar_active = false;
            self.loading = false;
            if let Some(tab) = self.active_tab_mut() {
                tab.loading = false;
                tab.url = "about:cookies".to_string();
                tab.title = title_for_url("about:cookies");
            }
            self.persist_session_internal();
            return NavigationTarget::Html {
                html: self.about_page_html("about:cookies"),
                url: "about:cookies".to_string(),
            };
        }

        if let Some(policy_key) = url.strip_prefix("about:set-cookie-policy-") {
            if let Some(policy) = crate::cookies::CookiePolicyMode::from_key(policy_key) {
                self.set_cookie_policy(policy);
            } else {
                self.status_message = "Geçersiz çerez politikası.".to_string();
            }
            let target_page = if self.current_url == "about:settings" {
                "about:settings"
            } else {
                "about:cookies"
            };
            return self.finish_internal_action(target_page);
        }

        if url == "about:toggle-cookie-autopurge" {
            self.toggle_auto_purge_tracker_cookies();
            let target_page = if self.current_url == "about:settings" {
                "about:settings"
            } else {
                "about:cookies"
            };
            return self.finish_internal_action(target_page);
        }

        if url == "about:purge-tracker-cookies" {
            let active_incognito_id = self
                .active_tab()
                .filter(|t| t.incognito)
                .map(|t| t.id);
            let is_incognito = active_incognito_id.is_some();
            // A live WebView reports actual deletions in drain_pending_cookie_sweeps.
            // Only fall back to the saved list when there is no live browser store.
            if self.live_webview_count == 0 {
                let cookies = if is_incognito {
                    &mut self.private_cookies
                } else {
                    &mut self.profile.data.cookies
                };
                let purged = crate::cookies::purge_tracker_cookies_in_memory(
                    cookies,
                    self.profile.data.settings.cookie_policy,
                    &self.profile.data.settings.cookie_allowlist,
                );
                if purged > 0 {
                    if is_incognito {
                        self.record_private_purge(purged);
                        self.status_message = format!("{purged} gizli izleyici çerez temizlendi.");
                    } else {
                        self.bump_cookies_rev();
                        self.record_tracker_cookies_purged(purged);
                    }
                } else {
                    self.status_message = "Temizlenecek izleyici çerezi bulunamadı.".to_string();
                }
            }
            let scope = match active_incognito_id {
                Some(tab_id) => CookiePurgeScope::Incognito(tab_id),
                None => CookiePurgeScope::Normal,
            };
            if !self.pending_cookie_purge_requests.contains(&scope) {
                self.pending_cookie_purge_requests.push(scope);
            }
            let target_page = if self.current_url == "about:settings" {
                "about:settings"
            } else {
                "about:cookies"
            };
            return self.finish_internal_action(target_page);
        }

        if let Some(domain_raw) = url.strip_prefix("about:cookie-allow-") {
            if let Some(domain) = crate::cookies::percent_decode_domain(domain_raw) {
                self.allow_cookie_domain(&domain);
            } else {
                self.status_message = "Geçersiz cookie istisna alan adı.".to_string();
            }
            return self.finish_internal_action("about:cookies");
        }

        if let Some(domain_raw) = url.strip_prefix("about:cookie-unallow-") {
            if let Some(domain) = crate::cookies::percent_decode_domain(domain_raw) {
                self.unallow_cookie_domain(&domain);
            } else {
                self.status_message = "Geçersiz cookie istisna alan adı.".to_string();
            }
            return self.finish_internal_action("about:cookies");
        }

        if url.starts_with("about:set-search-") {
            let engine = url.trim_start_matches("about:set-search-");
            self.set_default_search_engine(engine);
            let target_page = if self.current_url == "about:search-engines" {
                "about:search-engines"
            } else {
                "about:settings"
            };
            return self.finish_internal_action(target_page);
        }

        if url.starts_with("about:set-avatar-") {
            let color_str = url
                .trim_start_matches("about:set-avatar-")
                .trim()
                .trim_start_matches("0x")
                .trim_start_matches("0X")
                .trim_start_matches('#');
            let avatar_color = u32::from_str_radix(color_str, 16).unwrap_or(0x4285F4);
            let current_name = self.user_profile().display_name.clone();
            self.update_user_profile(&current_name, avatar_color);
            return self.finish_internal_action("about:account");
        }

        if url == "about:account-signout" {
            self.sign_out_account();
            return self.finish_internal_action("about:account");
        }

        if url == "about:account-create" || url.starts_with("about:account-create?") {
            let fallback_color = self.user_profile().avatar_color;
            let (name, color, email) = Self::parse_account_create_params(&url, fallback_color);
            self.create_local_account(&name, color, &email);
            return self.finish_internal_action("about:account");
        }

        if matches!(
            url.as_str(),
            "about:clear-history"
                | "about:clear-history-all"
                | "about:clear-history-hour"
                | "about:clear-history-today"
        ) {
            let range = match url.as_str() {
                "about:clear-history-hour" => HistoryClearRange::LastHour,
                "about:clear-history-today" => HistoryClearRange::Today,
                _ => HistoryClearRange::All,
            };
            self.clear_history_range(range);
            return self.finish_internal_action("about:history");
        }

        if let Some(idx_str) = url.strip_prefix("about:delete-history-") {
            if let Ok(idx) = idx_str.trim().parse::<usize>() {
                self.delete_history_at(idx);
            } else {
                self.status_message = "Geçersiz geçmiş kaydı indeksi".to_string();
            }
            return self.finish_internal_action("about:history");
        }

        if url == "about:refresh-downloads" {
            return self.finish_internal_action("about:downloads");
        }
        if url == "about:clear-completed-downloads" {
            self.clear_completed_downloads();
            return self.finish_internal_action("about:downloads");
        }

        if let Some(key) = url.strip_prefix("about:delete-download-") {
            if let Some(idx) = self.current_download_index(key) {
                self.delete_download_at(idx);
            } else {
                self.status_message = "İndirme listesi değişti. Kaydı tekrar seçin.".into();
            }
            return self.finish_internal_action("about:downloads");
        }

        if let Some(dns_key) = url.strip_prefix("about:set-dns-") {
            if let Some(provider) = crate::dns::DnsProvider::from_key(dns_key) {
                self.set_dns_provider(provider);
            } else {
                self.status_message = "Geçersiz DNS sağlayıcısı.".to_string();
            }
            return self.finish_internal_action("about:settings");
        }

        if url == "about:adblock-toggle" {
            self.toggle_ubol_adblock_state();
            return self.finish_internal_action("about:settings");
        }

        if url == "about:adblock-install" {
            self.pending_ubol_install = true;
            self.ubol_status = crate::adblock::UbolStatus::Installing;
            self.status_message = "uBlock Origin Lite indiriliyor...".to_string();
            return self.finish_internal_action("about:settings");
        }

        if url == "about:set-home" || url.starts_with("about:set-home?") {
            let mut raw = String::new();
            if let Some(qs) = url.strip_prefix("about:set-home?") {
                for (k, v) in url::form_urlencoded::parse(qs.as_bytes()) {
                    if k == "url" {
                        raw = v.into_owned();
                        break;
                    }
                }
            }
            if let Err(err) = self.set_home_url(&raw) {
                self.status_message = err;
            }
            return self.finish_internal_action("about:settings");
        }

        if url == "about:toggle-newtab-home" {
            self.toggle_new_tab_uses_home();
            return self.finish_internal_action("about:settings");
        }

        if url == "about:set-download-dir" || url.starts_with("about:set-download-dir?") {
            let mut raw = String::new();
            if let Some(qs) = url.strip_prefix("about:set-download-dir?") {
                for (k, v) in url::form_urlencoded::parse(qs.as_bytes()) {
                    if k == "path" {
                        raw = v.into_owned();
                        break;
                    }
                }
            }
            if let Err(err) = self.set_download_dir(Some(PathBuf::from(raw.trim()))) {
                self.status_message = err;
            }
            return self.finish_internal_action("about:settings");
        }

        if url == "about:reset-download-dir" {
            let _ = self.set_download_dir(None);
            return self.finish_internal_action("about:settings");
        }

        if url == "about:set-perm" || url.starts_with("about:set-perm?") {
            let (mut origin_raw, mut kind_raw, mut dec_raw) =
                (String::new(), String::new(), String::new());
            if let Some(qs) = url.strip_prefix("about:set-perm?") {
                for (k, v) in url::form_urlencoded::parse(qs.as_bytes()) {
                    match k.as_ref() {
                        "origin" => origin_raw = v.into_owned(),
                        "kind" => kind_raw = v.into_owned(),
                        "decision" => dec_raw = v.into_owned(),
                        _ => {}
                    }
                }
            }
            if let (Some(origin), Some(kind), Some(decision)) = (
                crate::site_security::normalize_permission_origin(&origin_raw),
                crate::site_security::PermissionKind::from_key(&kind_raw),
                crate::site_security::PermissionDecision::from_key(&dec_raw),
            ) {
                self.set_site_permission(&origin, kind, decision);
            } else {
                self.status_message = "Geçersiz site izni parametresi.".to_string();
            }
            return self.finish_internal_action("about:permissions");
        }

        if url == "about:reset-perm" || url.starts_with("about:reset-perm?") {
            let mut origin_raw = String::new();
            if let Some(qs) = url.strip_prefix("about:reset-perm?") {
                for (k, v) in url::form_urlencoded::parse(qs.as_bytes()) {
                    if k == "origin" {
                        origin_raw = v.into_owned();
                        break;
                    }
                }
            }
            if let Some(origin) = crate::site_security::normalize_permission_origin(&origin_raw) {
                self.reset_site_permissions(&origin);
            } else {
                self.status_message = "Geçersiz site adresi.".to_string();
            }
            return self.finish_internal_action("about:permissions");
        }

        if let Some(key) = url.strip_prefix("about:show-download-") {
            if let Some(idx) = self.current_download_index(key) {
                self.reveal_download_in_folder(idx);
            } else {
                self.status_message = "İndirme listesi değişti. Kaydı tekrar seçin.".into();
            }
            return self.finish_internal_action("about:downloads");
        }

        if url.starts_with("about:import-history-")
            || url.starts_with("about:import-bookmarks-")
            || url.starts_with("about:import-all-")
        {
            let profiles = crate::chrome_import::detect_chromium_profiles();
            let feedback = self.handle_import_action_with_profiles(&url, &profiles);
            self.import_ui_feedback = Some(feedback.clone());
            self.status_message = feedback.1;
            self.current_url = "about:import".to_string();
            self.url_bar_text = self.current_url.clone();
            self.url_bar_focused = false;
            self.url_bar_select_all = false;
            self.find_bar_active = false;
            self.loading = false;
            if let Some(tab) = self.active_tab_mut() {
                tab.loading = false;
                tab.url = "about:import".to_string();
                tab.title = title_for_url("about:import");
            }
            self.persist_session_internal();
            return NavigationTarget::Html {
                html: self.about_page_html("about:import"),
                url: "about:import".to_string(),
            };
        }

        if url == "about:import-trigger" {
            self.status_message = match self.import_chrome_bookmarks_default() {
                Ok(count) => format!("Chrome'dan {count} yeni yer imi içe aktarıldı."),
                Err(err) => err,
            };
            self.current_url = "about:import-bookmarks".to_string();
            self.url_bar_text = self.current_url.clone();
            self.url_bar_focused = false;
            self.url_bar_select_all = false;
            self.find_bar_active = false;
            self.loading = false;
            if let Some(tab) = self.active_tab_mut() {
                tab.loading = false;
                tab.url = "about:import-bookmarks".to_string();
                tab.title = title_for_url("about:import-bookmarks");
            }
            self.persist_session_internal();
            return NavigationTarget::Html {
                html: self.about_page_html("about:import-bookmarks"),
                url: "about:import-bookmarks".to_string(),
            };
        }

        if url.starts_with("about:set-name-") {
            let name = url.trim_start_matches("about:set-name-");
            let current_color = self.user_profile().avatar_color;
            self.update_user_profile(name, current_color);
            return self.finish_internal_action("about:account");
        }

        let is_about = url.starts_with("about:");
        self.loading = !is_about;
        self.status_message = if is_about {
            "Hazır".to_string()
        } else {
            format!("{} yükleniyor...", url)
        };
        self.current_url = url.clone();
        self.url_bar_text = url.clone();
        self.url_bar_focused = false;
        self.url_bar_select_all = false;
        self.find_bar_active = false;
        self.scroll_offset = 0.0;

        let title = title_for_url(&url);
        if let Some(tab) = self.active_tab_mut() {
            tab.loading = !is_about;
            tab.url = url.clone();
            tab.title = title;
            let already_current = tab
                .history
                .get(tab.history_pos)
                .map(|current| current == &url)
                .unwrap_or(false);
            if !already_current {
                tab.history.truncate(tab.history_pos + 1);
                tab.history.push(url.clone());
                tab.history_pos = tab.history.len().saturating_sub(1);
            }
        }
        self.persist_session_internal();

        if is_about {
            NavigationTarget::Html {
                html: self.about_page_html(&url),
                url,
            }
        } else {
            NavigationTarget::Url(url)
        }
    }

    pub fn active_navigation_target(&self) -> NavigationTarget {
        let url = self
            .active_tab()
            .map(|tab| tab.url.clone())
            .unwrap_or_else(|| "about:welcome".to_string());
        self.navigation_target_for_url(&url)
    }

    pub fn navigation_target_for_url(&self, url: &str) -> NavigationTarget {
        if url.starts_with("about:") {
            NavigationTarget::Html {
                html: self.about_page_html(&url),
                url: url.to_string(),
            }
        } else {
            NavigationTarget::Url(url.to_string())
        }
    }

    fn is_fragment_only_navigation(prev_url: &str, next_url: &str) -> bool {
        let (Ok(prev), Ok(next)) = (url::Url::parse(prev_url), url::Url::parse(next_url)) else {
            return false;
        };
        next.fragment().is_some()
            && prev.fragment() != next.fragment()
            && prev.scheme() == next.scheme()
            && prev.host_str() == next.host_str()
            && prev.port_or_known_default() == next.port_or_known_default()
            && prev.path() == next.path()
            && prev.query() == next.query()
    }

    fn is_same_document_url(prev_url: &str, next_url: &str) -> bool {
        if Self::is_fragment_only_navigation(prev_url, next_url) {
            return true;
        }
        match (url::Url::parse(prev_url), url::Url::parse(next_url)) {
            (Ok(prev), Ok(next)) => prev == next,
            _ => prev_url == next_url,
        }
    }

    pub fn mark_tab_loading(&mut self, tab_id: u32, url: &str) {
        let has_url = !url.trim().is_empty();
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
            tab.loading = true;
            if has_url {
                if !Self::is_fragment_only_navigation(&tab.url, url) {
                    tab.audible = false;
                }
                tab.url = url.to_string();
                let already_current = tab
                    .history
                    .get(tab.history_pos)
                    .map(|current| current == url)
                    .unwrap_or(false);
                if !already_current {
                    tab.history.truncate(tab.history_pos + 1);
                    tab.history.push(url.to_string());
                    tab.history_pos = tab.history.len().saturating_sub(1);
                }
            }
        }
        if self.active_tab_id() == Some(tab_id) {
            if has_url {
                self.current_url = url.to_string();
                self.url_bar_text = url.to_string();
                self.status_message = format!("{} yükleniyor...", url);
            } else {
                let status_url = if !self.current_url.trim().is_empty() {
                    Some(self.current_url.as_str())
                } else {
                    self.tabs
                        .iter()
                        .find(|tab| tab.id == tab_id)
                        .map(|tab| tab.url.as_str())
                        .filter(|existing| !existing.trim().is_empty())
                };
                self.status_message = match status_url {
                    Some(existing) => format!("{} yükleniyor...", existing),
                    None => "Yükleniyor...".to_string(),
                };
            }
            self.loading = true;
        }
    }

    pub fn finish_tab_load(&mut self, tab_id: u32, url: &str) {
        let has_url = !url.trim().is_empty();
        let mut title_for_history = String::new();
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
            tab.loading = false;
            if has_url {
                if !Self::is_same_document_url(&tab.url, url) {
                    tab.audible = false;
                }
                tab.url = url.to_string();
                if let Some(current) = tab.history.get_mut(tab.history_pos) {
                    *current = url.to_string();
                }
            }
            title_for_history = tab.title.clone();
        }

        if self.active_tab_id() == Some(tab_id) {
            if has_url {
                self.current_url = url.to_string();
                self.url_bar_text = url.to_string();
            }
            self.loading = false;
            self.status_message = "Hazır".to_string();
        }

        if has_url && !url.starts_with("about:") {
            self.push_history_entry_for_tab(tab_id, title_for_history, url.to_string());
        }
        self.persist_session_internal();
    }

    pub fn update_tab_title(&mut self, tab_id: u32, title: &str) {
        let clean = title.trim();
        if clean.is_empty() {
            return;
        }
        let mut tab_title_changed = false;
        let mut should_persist = false;
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
            should_persist = !tab.incognito && tab.url != "about:profile-save";
            if tab.title != clean {
                tab.title.clear();
                tab.title.push_str(clean);
                tab_title_changed = true;
            }
        }
        if self.active_tab_id() == Some(tab_id) && self.page_title != clean {
            self.page_title.clear();
            self.page_title.push_str(clean);
        }
        if !tab_title_changed || !should_persist {
            return;
        }
        if let Some(saved_tab) = self
            .profile
            .data
            .session_tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id && !tab.incognito && tab.url != "about:profile-save")
        {
            if saved_tab.title != clean {
                saved_tab.title.clear();
                saved_tab.title.push_str(clean);
                let _ = self.profile.save_title_deferred(tab_id, clean);
            }
        } else {
            self.persist_session_internal();
        }
    }

    pub fn queue_new_tab(&mut self, url: String) {
        if let Some(id) = self.active_tab_id() {
            self.queue_new_tab_from(id, url);
        }
    }

    pub fn queue_new_tab_from(&mut self, source_tab_id: u32, url: String) {
        let Some(source) = self.tab(source_tab_id) else {
            return;
        };
        self.pending_new_tabs.push(PendingTab {
            source_tab_id,
            url,
            incognito: source.incognito,
        });
    }

    pub fn open_pending_new_tabs(&mut self) -> usize {
        let pending = std::mem::take(&mut self.pending_new_tabs);
        let count = pending.len();
        for request in pending {
            self.new_tab_with_options(&request.url, request.incognito);
        }
        if count > 0 {
            self.persist_session_internal();
        }
        count
    }

    pub fn queue_internal_nav(&mut self, tab_id: u32, url: String) {
        if url.starts_with("about:") && url != "about:blank" {
            self.pending_internal_navs.push((tab_id, url));
        }
    }

    pub fn take_pending_internal_navs(&mut self) -> Vec<(u32, String)> {
        std::mem::take(&mut self.pending_internal_navs)
    }

    pub fn sync_cookies_from_webview(&mut self, cookies: Vec<CookieItem>) {
        let cookies = crate::cookies::sanitize_cookies(cookies);
        if self.profile.data.cookies != cookies {
            self.profile.data.cookies = cookies;
            self.bump_cookies_rev();
        }
        self.status_message = format!(
            "{} cookie WebView deposundan yenilendi",
            self.profile.data.cookies.len()
        );
    }

    pub fn zoom_in(&mut self) -> u16 {
        let current = self
            .active_tab()
            .map(|tab| tab.zoom_percent)
            .unwrap_or(DEFAULT_ZOOM_PERCENT);
        let next = ZOOM_PRESETS
            .iter()
            .copied()
            .find(|preset| *preset > current)
            .unwrap_or(*ZOOM_PRESETS.last().unwrap_or(&DEFAULT_ZOOM_PERCENT));
        self.set_active_zoom(next)
    }

    pub fn zoom_out(&mut self) -> u16 {
        let current = self
            .active_tab()
            .map(|tab| tab.zoom_percent)
            .unwrap_or(DEFAULT_ZOOM_PERCENT);
        let next = ZOOM_PRESETS
            .iter()
            .rev()
            .copied()
            .find(|preset| *preset < current)
            .unwrap_or(*ZOOM_PRESETS.first().unwrap_or(&DEFAULT_ZOOM_PERCENT));
        self.set_active_zoom(next)
    }

    pub fn reset_zoom(&mut self) -> u16 {
        self.set_active_zoom(DEFAULT_ZOOM_PERCENT)
    }

    pub fn set_active_zoom(&mut self, zoom_percent: u16) -> u16 {
        let zoom_percent = nearest_zoom_preset(zoom_percent);
        if let Some(tab) = self.active_tab_mut() {
            tab.zoom_percent = zoom_percent;
        }
        self.status_message = format!("Yakınlaştırma: {}%", zoom_percent);
        self.persist_session_internal();
        zoom_percent
    }

    pub fn toggle_bookmark_active(&mut self) -> bool {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return false;
        };
        if tab.incognito {
            self.status_message = "Gizli sekmede yer imi değiştirilemez.".into();
            return false;
        }
        let added = if let Some(index) = self
            .profile
            .data
            .bookmarks
            .iter()
            .position(|bookmark| bookmark.url == tab.url)
        {
            self.profile.data.bookmarks.remove(index);
            false
        } else {
            let id = crate::bookmarks_html::next_bookmark_id(&self.profile.data.bookmarks);
            self.profile.data.bookmarks.push(Bookmark {
                id,
                title: tab.title.clone(),
                url: tab.url.clone(),
                folder: String::new(),
                created_at: now_secs(),
            });
            true
        };
        self.last_bookmark_undo = None;
        self.bump_bookmarks_rev();
        self.status_message = match self.profile.queue_save() {
            Ok(()) => {
                if added {
                    "Yer imi eklendi".to_string()
                } else {
                    "Yer imi kaldırıldı".to_string()
                }
            }
            Err(err) => {
                log::warn!("Yer imi kaydedilemedi: {err}");
                "Yer imi kaydedilemedi.".to_string()
            }
        };
        added
    }

    pub fn is_active_bookmarked(&self) -> bool {
        self.active_tab()
            .map(|tab| {
                self.profile
                    .data
                    .bookmarks
                    .iter()
                    .any(|bookmark| bookmark.url == tab.url)
            })
            .unwrap_or(false)
    }

    pub fn permission_for_request(&self, url: &str, kind: crate::site_security::PermissionKind, private: bool)
        -> crate::site_security::PermissionDecision
    {
        let rules = if private { &self.private_permissions } else { &self.profile.data.settings.site_permissions };
        Self::origin_for_url(url).and_then(|origin| crate::site_security::normalize_permission_origin(&origin))
            .and_then(|origin| rules.get(&origin)).map(|p| p.get(kind)).unwrap_or_default()
    }

    pub fn set_site_permission(
        &mut self,
        origin: &str,
        kind: crate::site_security::PermissionKind,
        decision: crate::site_security::PermissionDecision,
    ) {
        let private = self.active_tab().is_some_and(|t| t.incognito);
        let rules = if private { &mut self.private_permissions } else { &mut self.profile.data.settings.site_permissions };
        let entry = rules.entry(origin.to_string()).or_default();
        entry.set(kind, decision);
        if entry.is_all_default() {
            rules.remove(origin);
        }
        self.status_message = format!(
            "{} için {} izni '{}' olarak güncellendi.",
            origin,
            kind.label_tr(),
            decision.label_tr()
        );
        if !private { self.profile.save_background(); }
    }

    pub fn reset_site_permissions(&mut self, origin: &str) {
        if self.active_tab().is_some_and(|t| t.incognito) {
            self.private_permissions.remove(origin);
        } else {
            self.profile.data.settings.site_permissions.remove(origin);
            self.profile.save_background();
        }
        self.status_message = format!("{origin} site izinleri varsayılana (Sor) sıfırlandı.");
    }

    pub fn available_download_path(&self, path: PathBuf) -> PathBuf {
        let occupied = |candidate: &std::path::Path| {
            candidate.exists() || self.pending_downloads.iter().any(|d| d.path == candidate)
        };
        if !occupied(&path) {
            return path;
        }
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let suffix = path.extension().map(|ext| format!(".{}", ext.to_string_lossy())).unwrap_or_default();
        for i in 1.. {
            let candidate = path.with_file_name(format!("{stem} ({i}){suffix}"));
            if !occupied(&candidate) {
                return candidate;
            }
        }
        unreachable!()
    }

    pub fn record_download_started_for_tab(&mut self, tab_id: u32, url: String, path: PathBuf) {
        let Some(tab) = self.tab(tab_id) else {
            return;
        };
        let incognito = tab.incognito;
        let id = self.next_download_id;
        self.next_download_id = self.next_download_id.saturating_add(1);
        self.pending_downloads.push(PendingDownload {
            id,
            tab_id,
            url: url.clone(),
            path: path.clone(),
            incognito,
        });
        if incognito {
            self.status_message = "Gizli indirme başladı".to_string();
            return;
        }
        let _ = self.record_normal_download_started(url, path);
    }

    /// Yerel WebView2 indirme köprüsü için oturuma özgü kimlik üretir, bekleyen kaydı
    /// ve (gizli olmayan sekmelerde) canlı telemetri girdisini oluşturur.
    pub fn record_native_download_started(
        &mut self,
        tab_id: u32,
        url: String,
        path: PathBuf,
    ) -> Option<u64> {
        let tab = self.tab(tab_id)?;
        let incognito = tab.incognito;
        let op_id = self.next_download_id;
        self.next_download_id = self.next_download_id.saturating_add(1);
        self.pending_downloads.push(PendingDownload {
            id: op_id,
            tab_id,
            url: url.clone(),
            path: path.clone(),
            incognito,
        });
        if incognito {
            self.status_message = "Gizli indirme başladı".to_string();
            return Some(op_id);
        }
        let idx = self.record_normal_download_started(url.clone(), path.clone());
        let started_at = self.profile.data.downloads[idx].started_at;
        self.download_live_by_op.insert(
            op_id,
            DownloadLiveEntry {
                op_id,
                record_idx: Some(idx),
                url,
                path: Some(path),
                started_at,
                received_bytes: None,
                total_bytes: None,
                speed_bps: None,
                eta_secs: None,
                can_cancel: true,
                interrupt_reason: DownloadInterruptReason::None,
                estimator: Some(DownloadSpeedEstimator::new(Instant::now(), 0)),
            },
        );
        self.download_live_by_idx.insert(idx, op_id);
        Some(op_id)
    }

    /// Canlı ilerlemeyi yalnızca bellekte günceller (parça başına disk yazımı yapmaz).
    /// Gizli veya listeden kaldırılmış kayıtlar için `false` döner.
    pub fn update_native_download_progress(
        &mut self,
        op_id: u64,
        received_bytes: u64,
        total_bytes: Option<u64>,
        now: Instant,
    ) -> bool {
        let Some(entry) = self.download_live_by_op.get_mut(&op_id) else {
            return false;
        };
        let normalized_total = total_bytes.filter(|&t| t > 0);
        let clamped_received = normalized_total
            .map_or(received_bytes, |t| received_bytes.min(t));
        let estimator = entry
            .estimator
            .get_or_insert_with(|| DownloadSpeedEstimator::new(now, clamped_received));
        let (speed_bps, is_stable) = estimator.update(clamped_received, now);
        let eta_secs = match (is_stable, speed_bps, normalized_total) {
            (true, Some(bps), Some(total)) if bps > 0 && total > clamped_received => {
                let remaining = total.saturating_sub(clamped_received);
                Some((remaining as f64 / bps as f64).ceil() as u64)
            }
            _ => None,
        };
        let changed = entry.received_bytes != Some(clamped_received)
            || entry.total_bytes != normalized_total
            || entry.speed_bps != speed_bps
            || entry.eta_secs != eta_secs;
        entry.received_bytes = Some(clamped_received);
        entry.total_bytes = normalized_total;
        entry.speed_bps = speed_bps;
        entry.eta_secs = eta_secs;
        changed && entry.record_idx.is_some()
    }

    /// Yerel WebView2 indirme işlemini oturuma özgü `op_id` ile kesinleştirir.
    /// Disk yazımı yalnızca normal sekme durum geçişinde bir kez yapılır.
    pub fn record_native_download_finished(
        &mut self,
        op_id: u64,
        path: Option<PathBuf>,
        success: bool,
        interrupt_reason: DownloadInterruptReason,
        received_bytes: Option<u64>,
        total_bytes: Option<u64>,
    ) -> bool {
        let Some(pending_pos) = self.pending_downloads.iter().position(|d| d.id == op_id) else {
            return false;
        };
        let download = self.pending_downloads.remove(pending_pos);
        let _ = self.resolve_download_id_in_ambiguous(
            download.tab_id,
            &download.url,
            download.incognito,
            download.id,
        );
        if download.incognito {
            self.status_message = if success {
                "Gizli indirme tamamlandı".to_string()
            } else {
                "Gizli indirme başarısız".to_string()
            };
            return false;
        }
        let target_state = if success {
            DownloadState::Completed
        } else {
            DownloadState::Failed
        };
        let effective_reason = if success {
            DownloadInterruptReason::None
        } else if interrupt_reason == DownloadInterruptReason::None {
            DownloadInterruptReason::Unknown(-1)
        } else {
            interrupt_reason
        };
        let finished_at = now_secs();
        let mut normal_changed = false;
        let bound_idx = self
            .download_live_by_op
            .get(&op_id)
            .and_then(|entry| entry.record_idx);
        if let Some(idx) = bound_idx {
            let matches_entry = self.download_live_by_op.get(&op_id).is_some_and(|entry| {
                self.profile.data.downloads.get(idx).is_some_and(|item| {
                    item.state == DownloadState::InProgress && entry.matches_item(item)
                })
            });
            if matches_entry {
                if let Some(item) = self.profile.data.downloads.get_mut(idx) {
                    item.state = target_state;
                    item.finished_at = Some(finished_at);
                    normal_changed = true;
                }
            }
        }
        if success && normal_changed {
            if let (Some(idx), Some(path)) = (bound_idx, path.filter(|p| p.is_absolute())) {
                self.profile.data.downloads[idx].path = Some(path.clone());
                if let Some(entry) = self.download_live_by_op.get_mut(&op_id) {
                    entry.path = Some(path);
                }
            }
        }
        let mut drop_unbound = false;
        if let Some(entry) = self.download_live_by_op.get_mut(&op_id) {
            entry.can_cancel = false;
            entry.interrupt_reason = effective_reason;
            entry.speed_bps = None;
            entry.eta_secs = None;
            entry.estimator = None;
            if let Some(total) = total_bytes.filter(|&t| t > 0) {
                entry.total_bytes = Some(total);
            }
            if let Some(received) = received_bytes {
                entry.received_bytes = Some(entry.total_bytes.map_or(received, |t| received.min(t)));
            } else if success {
                if let Some(total) = entry.total_bytes {
                    entry.received_bytes = Some(total);
                }
            }
            drop_unbound = entry.record_idx.is_none();
        }
        if drop_unbound {
            self.download_live_by_op.remove(&op_id);
        }
        if !normal_changed {
            return false;
        }
        self.status_message = match (success, effective_reason) {
            (true, _) => "İndirme tamamlandı".to_string(),
            (false, DownloadInterruptReason::UserCanceled) => "İndirme iptal edildi".to_string(),
            (false, DownloadInterruptReason::Interrupted) => "İndirme kesildi".to_string(),
            (false, reason) => match reason.label_tr() {
                Some(label) => format!("İndirme başarısız: {label}"),
                None => "İndirme başarısız".to_string(),
            },
        };
        self.profile.save_background();
        true
    }

    /// Sekme kapanışı, uyku veya tarayıcı işlemi kaybında yerel COM abonelikleri temizlenen
    /// işlemleri `pending_downloads`'tan çıkarır ve normal kaydı verilen Türkçe nedenle sonlandırır.
    pub fn detach_native_downloads(
        &mut self,
        op_ids: &[u64],
        reason: DownloadInterruptReason,
    ) -> Vec<u64> {
        let mut updated_normal = Vec::new();
        let finished_at = now_secs();
        let mut any_saved = false;
        for &op_id in op_ids {
            let Some(pos) = self.pending_downloads.iter().position(|d| d.id == op_id) else {
                continue;
            };
            let download = self.pending_downloads.remove(pos);
            let _ = self.resolve_download_id_in_ambiguous(
                download.tab_id,
                &download.url,
                download.incognito,
                download.id,
            );
            if download.incognito {
                continue;
            }
            let mut changed = false;
            let mut drop_unbound = false;
            if let Some(entry) = self.download_live_by_op.get_mut(&op_id) {
                entry.can_cancel = false;
                entry.speed_bps = None;
                entry.eta_secs = None;
                entry.estimator = None;
                entry.interrupt_reason = reason;
                if let Some(idx) = entry.record_idx {
                    if let Some(item) = self.profile.data.downloads.get_mut(idx) {
                        if item.state == DownloadState::InProgress && entry.matches_item(item) {
                            item.state = DownloadState::Failed;
                            item.finished_at = Some(finished_at);
                            changed = true;
                        }
                    }
                } else {
                    drop_unbound = true;
                }
            }
            if drop_unbound {
                self.download_live_by_op.remove(&op_id);
            }
            if changed {
                updated_normal.push(op_id);
                any_saved = true;
            }
        }
        if any_saved {
            self.status_message = match reason {
                DownloadInterruptReason::DownloadProcessCrashed => "İndirme işlemi çöktü".to_string(),
                _ => "İndirme kesildi".to_string(),
            };
            self.profile.save_background();
        }
        updated_normal
    }

    pub fn mark_native_download_uncancelable(&mut self, op_id: u64) -> bool {
        let Some(entry) = self.download_live_by_op.get_mut(&op_id) else {
            return false;
        };
        if !entry.can_cancel {
            return false;
        }
        entry.can_cancel = false;
        true
    }

    pub fn live_download_snapshot_for_index(
        &self,
        idx: usize,
        item: &DownloadItem,
    ) -> Option<DownloadLiveSnapshot> {
        if self.download_live_by_idx.is_empty() {
            return None;
        }
        let &op_id = self.download_live_by_idx.get(&idx)?;
        let entry = self.download_live_by_op.get(&op_id)?;
        if entry.record_idx != Some(idx) || !entry.matches_item(item) {
            return None;
        }
        Some(entry.snapshot())
    }

    /// İptal isteğini işlem kimliği, satır sürümü/parmak izi ve güncel durum üzerinden doğrular.
    pub fn verify_cancel_download_request(
        &self,
        op_id: u64,
        action_key: Option<&str>,
        quick_identity: Option<(usize, &str, Option<&std::path::Path>, u64)>,
    ) -> bool {
        let Some(entry) = self.download_live_by_op.get(&op_id) else {
            return false;
        };
        if !entry.can_cancel {
            return false;
        }
        let Some(idx) = entry.record_idx else {
            return false;
        };
        let Some(item) = self.profile.data.downloads.get(idx) else {
            return false;
        };
        if item.state != DownloadState::InProgress || !entry.matches_item(item) {
            return false;
        }
        if let Some(expected_key) = action_key {
            if item.action_key(idx) != expected_key {
                return false;
            }
        }
        if let Some((source_idx, url, path, started_at)) = quick_identity {
            if source_idx != idx
                || item.url != url
                || item.path.as_deref() != path
                || item.started_at != started_at
            {
                return false;
            }
        }
        self.pending_downloads.iter().any(|p| {
            p.id == op_id
                && !p.incognito
                && p.url == item.url
                && item.path.as_ref().is_some_and(|path| path == &p.path)
        })
    }

    fn describe_download_row(
        idx: usize,
        item: &DownloadItem,
        live: Option<DownloadLiveSnapshot>,
    ) -> DownloadRowDescriptor {
        let key = item.action_key(idx);
        let state_filter = match item.state {
            DownloadState::InProgress => "active",
            DownloadState::Completed => "complete",
            DownloadState::Failed => "failed",
        };
        let (badge_cls, badge_text) = match item.state {
            DownloadState::InProgress => ("badge-warn", "İndiriliyor"),
            DownloadState::Completed => ("badge-ok", "Tamamlandı"),
            DownloadState::Failed => (
                "badge-err",
                live.map(|info| info.interrupt_reason.badge_label_tr())
                    .unwrap_or("Başarısız"),
            ),
        };
        let reason_text = match item.state {
            DownloadState::Failed => live.and_then(|info| match info.interrupt_reason {
                DownloadInterruptReason::None
                | DownloadInterruptReason::Interrupted
                | DownloadInterruptReason::UserCanceled => None,
                other => other.label_tr(),
            }),
            _ => None,
        };
        let (progress_text, progress_pct, show_progress, show_cancel, op_id) = match item.state {
            DownloadState::InProgress => {
                let (prog, speed_bps, eta_secs, can_cancel, op_id) = match live {
                    Some(info) => {
                        let prog = match info.received_bytes {
                            Some(received) => crate::quick_panels::DownloadProgress::Known {
                                received,
                                total: info.total_bytes,
                            },
                            None => crate::quick_panels::DownloadProgress::Indeterminate,
                        };
                        (prog, info.speed_bps, info.eta_secs, info.can_cancel, info.op_id)
                    }
                    None => (
                        crate::quick_panels::DownloadProgress::Indeterminate,
                        None,
                        None,
                        false,
                        0,
                    ),
                };
                let (label, frac) = crate::quick_panels::format_live_download_progress(
                    prog, speed_bps, eta_secs,
                );
                let pct = frac.map(|f| (f * 100.0).round() as u32);
                (label, pct, true, can_cancel, op_id)
            }
            _ => (String::new(), None, false, false, live.map_or(0, |l| l.op_id)),
        };
        let can_show = item.state == DownloadState::Completed && item.path.is_some();
        DownloadRowDescriptor {
            key,
            op_id,
            state_filter,
            badge_cls,
            badge_text,
            reason_text,
            progress_text,
            progress_pct,
            show_progress,
            show_cancel,
            can_show,
        }
    }

    /// Yalnızca verilen oturum işlem kimliklerine ait `about:downloads` satır güncellemelerini üretir.
    pub fn download_live_dom_updates(&self, op_ids: &[u64]) -> Vec<DownloadLiveDomUpdate> {
        let mut updates = Vec::with_capacity(op_ids.len());
        for &op_id in op_ids {
            let Some(entry) = self.download_live_by_op.get(&op_id) else {
                continue;
            };
            let Some(idx) = entry.record_idx else {
                continue;
            };
            let Some(item) = self.profile.data.downloads.get(idx) else {
                continue;
            };
            if !entry.matches_item(item) {
                continue;
            }
            let desc = Self::describe_download_row(idx, item, Some(entry.snapshot()));
            updates.push(DownloadLiveDomUpdate {
                key: desc.key,
                op_id: desc.op_id,
                state_filter: desc.state_filter,
                badge_cls: desc.badge_cls,
                badge_text: desc.badge_text,
                reason_text: desc.reason_text,
                progress_text: desc.progress_text,
                progress_pct: desc.progress_pct,
                show_progress: desc.show_progress,
                show_cancel: desc.show_cancel,
                can_show: desc.can_show,
            });
        }
        updates
    }

    pub fn record_download_started(&mut self, url: String, path: PathBuf) {
        if let Some(tab_id) = self.active_tab_id() {
            self.record_download_started_for_tab(tab_id, url, path);
        }
    }

    fn record_normal_download_started(&mut self, url: String, path: PathBuf) -> usize {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("dosya")
            .to_string();
        let risk = crate::site_security::assess_download_risk(&url, &file_name);
        let idx = self.profile.data.downloads.len();
        self.profile.data.downloads.push(DownloadItem {
            url: url.clone(),
            path: Some(path),
            state: DownloadState::InProgress,
            started_at: now_secs(),
            finished_at: None,
        });
        self.status_message = match risk.level {
            crate::site_security::DownloadRiskLevel::Safe => {
                format!("İndirme başladı: {}", url)
            }
            _ => format!("İndirme uyarısı ({}) — {}: {}", risk.label_tr, file_name, risk.reason),
        };
        self.profile.save_background();
        idx
    }

    fn mark_normal_download_state(
        &mut self,
        url: &str,
        path: &std::path::Path,
        state: DownloadState,
        finished_at: u64,
    ) -> bool {
        let Some(item) = self
            .profile
            .data
            .downloads
            .iter_mut()
            .rev()
            .find(|item| {
                item.url == url
                    && item.state == DownloadState::InProgress
                    && item.path.as_ref().is_some_and(|p| p == path)
            })
        else {
            return false;
        };
        item.state = state;
        item.finished_at = Some(finished_at);
        true
    }

    fn reconcile_ambiguous_download_failures(
        &mut self,
        tab_id: u32,
        url: &str,
        incognito: bool,
    ) -> (usize, bool) {
        let mut failed_count = 0usize;
        let mut normal_changed = false;
        loop {
            let mut group: Vec<(usize, usize)> = self
                .ambiguous_download_failures
                .iter()
                .enumerate()
                .filter(|(_, f)| f.tab_id == tab_id && f.url == url && f.incognito == incognito)
                .map(|(idx, f)| (idx, f.candidate_ids.len()))
                .collect();
            if group.is_empty() {
                break;
            }
            group.sort_by_key(|&(idx, len)| (len, idx));

            let mut union: Vec<u64> = Vec::new();
            let mut resolved_failure_indices: Vec<usize> = Vec::new();
            let mut resolved_finished_at = 0u64;
            for (k, &(idx, _)) in group.iter().enumerate() {
                let failure = &self.ambiguous_download_failures[idx];
                resolved_finished_at = resolved_finished_at.max(failure.finished_at);
                for &cid in &failure.candidate_ids {
                    if !union.contains(&cid) {
                        union.push(cid);
                    }
                }
                if !union.is_empty() && k + 1 >= union.len() {
                    resolved_failure_indices = group[..=k].iter().map(|&(i, _)| i).collect();
                    break;
                }
            }
            if resolved_failure_indices.is_empty() {
                break;
            }

            resolved_failure_indices.sort_unstable_by(|a, b| b.cmp(a));
            for idx in resolved_failure_indices {
                self.ambiguous_download_failures.remove(idx);
            }
            for failure in &mut self.ambiguous_download_failures {
                if failure.tab_id == tab_id && failure.url == url && failure.incognito == incognito
                {
                    failure.candidate_ids.retain(|id| !union.contains(id));
                }
            }
            self.ambiguous_download_failures
                .retain(|f| !f.candidate_ids.is_empty());

            for cid in union {
                if let Some(pos) = self.pending_downloads.iter().position(|d| {
                    d.id == cid
                        && d.tab_id == tab_id
                        && d.url == url
                        && d.incognito == incognito
                }) {
                    let removed = self.pending_downloads.remove(pos);
                    failed_count += 1;
                    if !removed.incognito
                        && self.mark_normal_download_state(
                            &removed.url,
                            &removed.path,
                            DownloadState::Failed,
                            resolved_finished_at,
                        )
                    {
                        normal_changed = true;
                    }
                }
            }
        }
        (failed_count, normal_changed)
    }

    fn resolve_download_id_in_ambiguous(
        &mut self,
        tab_id: u32,
        url: &str,
        incognito: bool,
        resolved_id: u64,
    ) -> (usize, bool) {
        for failure in &mut self.ambiguous_download_failures {
            if failure.tab_id == tab_id && failure.url == url && failure.incognito == incognito {
                failure.candidate_ids.retain(|&id| id != resolved_id);
            }
        }
        self.ambiguous_download_failures
            .retain(|f| !f.candidate_ids.is_empty());
        self.reconcile_ambiguous_download_failures(tab_id, url, incognito)
    }

    fn drop_deleted_download_from_ambiguous(
        &mut self,
        tab_id: u32,
        url: &str,
        incognito: bool,
        deleted_id: u64,
    ) -> bool {
        let drop_idx = self
            .ambiguous_download_failures
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                f.tab_id == tab_id
                    && f.url == url
                    && f.incognito == incognito
                    && f.candidate_ids.contains(&deleted_id)
            })
            .min_by_key(|&(idx, f)| (f.candidate_ids.len(), idx))
            .map(|(idx, _)| idx);
        if let Some(idx) = drop_idx {
            self.ambiguous_download_failures.remove(idx);
        }
        self.resolve_download_id_in_ambiguous(tab_id, url, incognito, deleted_id)
            .1
    }

    pub fn record_download_finished_for_tab(
        &mut self,
        tab_id: u32,
        url: String,
        path: Option<PathBuf>,
        success: bool,
    ) {
        // Wry başarısız indirmelerde dosya yolunu bildirmiyor.
        let matching_indices: Vec<usize> = self
            .pending_downloads
            .iter()
            .enumerate()
            .filter(|(_, download)| {
                download.tab_id == tab_id
                    && download.url == url
                    && path.as_ref().is_none_or(|p| *p == download.path)
            })
            .map(|(idx, _)| idx)
            .collect();
        if matching_indices.is_empty() {
            return;
        }
        if matching_indices.len() > 1 {
            if success || path.is_some() {
                return;
            }
            let incognito = self.pending_downloads[matching_indices[0]].incognito;
            if matching_indices
                .iter()
                .any(|&idx| self.pending_downloads[idx].incognito != incognito)
            {
                return;
            }
            let candidate_ids: Vec<u64> = matching_indices
                .iter()
                .map(|&idx| self.pending_downloads[idx].id)
                .collect();
            self.ambiguous_download_failures.push(AmbiguousDownloadFailure {
                tab_id,
                url: url.clone(),
                incognito,
                candidate_ids,
                finished_at: now_secs(),
            });
            let (_, normal_changed) =
                self.reconcile_ambiguous_download_failures(tab_id, &url, incognito);
            self.status_message = if incognito {
                "Gizli indirme başarısız".to_string()
            } else {
                "İndirme başarısız".to_string()
            };
            if normal_changed {
                self.profile.save_background();
            }
            return;
        }
        let download = self.pending_downloads.remove(matching_indices[0]);
        let mut normal_changed = false;
        let finished_at = now_secs();
        if !download.incognito {
            let state = if success {
                DownloadState::Completed
            } else {
                DownloadState::Failed
            };
            normal_changed = self.mark_normal_download_state(&url, &download.path, state, finished_at);
        }
        let (reconciled_failures, reconciled_normal_changed) = self
            .resolve_download_id_in_ambiguous(
                download.tab_id,
                &download.url,
                download.incognito,
                download.id,
            );
        if download.incognito {
            self.status_message = match (success, reconciled_failures) {
                (true, 0) => "Gizli indirme tamamlandı".to_string(),
                (true, n) => format!("Gizli indirme tamamlandı ({n} indirme başarısız)"),
                (false, _) => "Gizli indirme başarısız".to_string(),
            };
            return;
        }
        if !normal_changed && !reconciled_normal_changed {
            return;
        }
        if normal_changed {
            self.status_message = match (success, reconciled_failures) {
                (true, 0) => "İndirme tamamlandı".to_string(),
                (true, n) => format!("İndirme tamamlandı ({n} indirme başarısız)"),
                (false, _) => "İndirme başarısız".to_string(),
            };
        } else {
            self.status_message = "İndirme başarısız".to_string();
        }
        self.profile.save_background();
    }

    pub fn record_download_finished(&mut self, url: String, path: Option<PathBuf>, success: bool) {
        if let Some(tab_id) = self.active_tab_id() {
            self.record_download_finished_for_tab(tab_id, url, path, success);
        }
    }

    pub fn clear_browsing_data(&mut self) {
        if !self.profile.data.history.is_empty() {
            self.profile.data.history.clear();
            self.bump_history_rev();
        }
        self.profile.data.downloads.clear();
        self.pending_downloads.clear();
        self.ambiguous_download_failures.clear();
        self.download_live_by_op.clear();
        self.download_live_by_idx.clear();
        self.clear_cookie_records();
        self.status_message = "Geçmiş, indirme ve cookie kayıtları temizlendi".to_string();
        let _ = self.profile.save();
    }

    pub fn add_cookie(&mut self, name: &str, _value: &str, domain: &str, path: &str, expires: Option<u64>) {
        // Remove existing cookie with same name/domain/path
        self.profile.data.cookies.retain(|c| {
            !(c.name == name && c.domain == domain && c.path == path)
        });
        // Güvenlik: Ham cookie değerleri asla profile.json içine düz metin olarak yazılmaz.
        self.profile.data.cookies.push(CookieItem {
            name: name.to_string(),
            value: String::new(),
            domain: domain.to_string(),
            path: path.to_string(),
            created_at: now_secs(),
            expires_at: expires,
        });
        self.bump_cookies_rev();
        let _ = self.profile.save();
    }

    pub fn cookies_for_domain(&self, domain: &str) -> Vec<&CookieItem> {
        let now = now_secs();
        self.profile.data.cookies
            .iter()
            .filter(|c| {
                c.domain == domain || domain.ends_with(&c.domain)
            })
            .filter(|c| {
                c.expires_at.map(|exp| exp > now).unwrap_or(true)
            })
            .collect()
    }

    pub fn delete_cookies_for_domain(&mut self, domain: &str) -> usize {
        let removed = crate::cookies::remove_by_domain(&mut self.profile.data.cookies, domain);
        if removed > 0 {
            self.bump_cookies_rev();
            self.status_message = format!("{} için {} cookie silindi", domain.trim(), removed);
            let _ = self.profile.save();
        } else {
            self.status_message = format!("{} için silinecek cookie bulunamadı", domain.trim());
        }
        removed
    }

    pub fn clear_cookies(&mut self) {
        self.clear_cookie_records();
        self.status_message = "Cookie'ler temizlendi".to_string();
        let _ = self.profile.save();
    }

    pub fn expired_cookies_cleanup(&mut self) {
        let now = now_secs();
        let before = self.profile.data.cookies.len();
        self.profile.data.cookies.retain(|c| {
            c.expires_at.map(|exp| exp > now).unwrap_or(true)
        });
        if self.profile.data.cookies.len() != before {
            self.bump_cookies_rev();
        }
        let _ = self.profile.save();
    }

    pub fn user_profile(&self) -> &UserProfile {
        self.profile.data.settings.user_profile.as_ref().unwrap_or_else(|| {
            // Return a temporary default if not set
            static DEFAULT: std::sync::OnceLock<UserProfile> = std::sync::OnceLock::new();
            DEFAULT.get_or_init(UserProfile::default)
        })
    }

    pub fn update_user_profile(&mut self, display_name: &str, avatar_color: u32) {
        let existing = self.profile.data.settings.user_profile.clone();
        self.profile.data.settings.user_profile = Some(UserProfile {
            display_name: display_name.to_string(),
            avatar_color,
            created_at: existing.as_ref().map(|p| p.created_at).unwrap_or_else(now_secs),
            signed_in: existing.as_ref().map(|p| p.signed_in).unwrap_or(false),
            email: existing.map(|p| p.email).unwrap_or_default(),
        });
        self.status_message = format!("Profil güncellendi: {}", display_name);
        let _ = self.profile.save();
    }

    pub fn create_local_account(&mut self, display_name: &str, avatar_color: u32, email: &str) {
        let clean_name = display_name.trim();
        let final_name = if clean_name.is_empty() {
            default_display_name()
        } else {
            clean_name.chars().take(64).collect()
        };
        let clean_email: String = email.trim().chars().take(128).collect();
        let created_at = self
            .profile
            .data
            .settings
            .user_profile
            .as_ref()
            .map(|p| p.created_at)
            .unwrap_or_else(now_secs);
        self.profile.data.settings.user_profile = Some(UserProfile {
            display_name: final_name.clone(),
            avatar_color,
            created_at,
            signed_in: true,
            email: clean_email,
        });
        self.status_message = format!("Yerel hesap etkinleştirildi: {}", final_name);
        let _ = self.profile.save();
    }

    pub fn sign_out_account(&mut self) {
        if let Some(ref mut profile) = self.profile.data.settings.user_profile {
            profile.signed_in = false;
        }
        self.status_message = "Hesaptan çıkış yapıldı; misafir modundasınız.".to_string();
        let _ = self.profile.save();
    }

    pub fn has_google_session_hint(&self) -> bool {
        crate::cookies::has_google_session_cookie(&self.profile.data.cookies, now_secs())
    }

    pub fn delete_history_at(&mut self, idx: usize) -> bool {
        if idx >= self.profile.data.history.len() {
            self.status_message = "Geçersiz geçmiş kaydı indeksi".to_string();
            return false;
        }
        self.profile.data.history.remove(idx);
        self.bump_history_rev();
        self.status_message = "Geçmiş kaydı silindi".to_string();
        let _ = self.profile.save();
        true
    }

    pub fn clear_history_range(&mut self, range: HistoryClearRange) -> usize {
        self.clear_history_range_at(range, now_secs())
    }

    pub fn clear_history_range_at(&mut self, range: HistoryClearRange, now: u64) -> usize {
        let before = self.profile.data.history.len();
        match range {
            HistoryClearRange::LastHour => {
                let cutoff = now.saturating_sub(3_600);
                self.profile
                    .data
                    .history
                    .retain(|entry| entry.visited_at < cutoff);
            }
            HistoryClearRange::Today => {
                let today_day = now / 86_400;
                self.profile
                    .data
                    .history
                    .retain(|entry| entry.visited_at / 86_400 < today_day);
            }
            HistoryClearRange::All => {
                self.profile.data.history.clear();
            }
        }
        let removed = before.saturating_sub(self.profile.data.history.len());
        if removed > 0 {
            self.bump_history_rev();
        }
        self.status_message = match range {
            HistoryClearRange::LastHour => format!("Son 1 saatteki {removed} geçmiş kaydı silindi"),
            HistoryClearRange::Today => format!("Bugünkü {removed} geçmiş kaydı silindi"),
            HistoryClearRange::All => format!("Tüm geçmiş temizlendi ({removed} kayıt)"),
        };
        let _ = self.profile.save();
        removed
    }

    pub fn tab_has_active_download(&self, tab_id: u32) -> bool {
        self.pending_downloads.iter().any(|item| item.tab_id == tab_id)
    }

    pub fn delete_download_at(&mut self, idx: usize) -> bool {
        if idx >= self.profile.data.downloads.len() {
            self.status_message = "Geçersiz indirme kaydı indeksi".to_string();
            return false;
        }
        if self.download_live_by_idx.contains_key(&idx)
            && self.profile.data.downloads[idx].state == DownloadState::InProgress
        {
            self.status_message = "Önce indirmeyi iptal edin".into();
            return false;
        }
        let removed = self.profile.data.downloads.remove(idx);
        let mut next_live_by_idx = HashMap::with_capacity(self.download_live_by_idx.len());
        let mut dropped_ops = Vec::new();
        for (&old_idx, &op_id) in &self.download_live_by_idx {
            if old_idx == idx {
                if let Some(entry) = self.download_live_by_op.get_mut(&op_id) {
                    entry.record_idx = None;
                    entry.can_cancel = false;
                    dropped_ops.push(op_id);
                }
            } else {
                let new_idx = if old_idx > idx { old_idx - 1 } else { old_idx };
                if let Some(entry) = self.download_live_by_op.get_mut(&op_id) {
                    entry.record_idx = Some(new_idx);
                }
                next_live_by_idx.insert(new_idx, op_id);
            }
        }
        self.download_live_by_idx = next_live_by_idx;
        for op_id in dropped_ops {
            self.download_live_by_op.remove(&op_id);
        }
        if removed.state == DownloadState::InProgress {
            let mut removed_ids = Vec::new();
            self.pending_downloads.retain(|pending| {
                let drop_pending = !pending.incognito
                    && pending.url == removed.url
                    && removed.path.as_ref() == Some(&pending.path);
                if drop_pending {
                    removed_ids.push((pending.tab_id, pending.url.clone(), pending.id));
                }
                !drop_pending
            });
            for (tab_id, url, id) in removed_ids {
                self.drop_deleted_download_from_ambiguous(tab_id, &url, false, id);
            }
        }
        self.status_message = "İndirme kaydı listeden kaldırıldı".to_string();
        let _ = self.profile.save();
        true
    }

    pub fn clear_completed_downloads(&mut self) -> usize {
        let before = self.profile.data.downloads.len();
        let mut next_live_by_idx = HashMap::new();
        let mut dropped_ops = Vec::new();
        let mut old_idx = 0usize;
        let mut new_idx = 0usize;
        let live_by_idx = &self.download_live_by_idx;
        let live_by_op = &mut self.download_live_by_op;
        self.profile.data.downloads.retain(|item| {
            let keep = item.state != DownloadState::Completed;
            if let Some(&op_id) = live_by_idx.get(&old_idx) {
                if keep {
                    if let Some(entry) = live_by_op.get_mut(&op_id) {
                        entry.record_idx = Some(new_idx);
                    }
                    next_live_by_idx.insert(new_idx, op_id);
                } else if let Some(entry) = live_by_op.get_mut(&op_id) {
                    entry.record_idx = None;
                    if !entry.can_cancel {
                        dropped_ops.push(op_id);
                    }
                }
            }
            old_idx += 1;
            if keep {
                new_idx += 1;
            }
            keep
        });
        self.download_live_by_idx = next_live_by_idx;
        for op_id in dropped_ops {
            self.download_live_by_op.remove(&op_id);
        }
        let removed = before.saturating_sub(self.profile.data.downloads.len());
        self.status_message = format!("{removed} tamamlanan indirme kaydı temizlendi");
        let _ = self.profile.save();
        removed
    }

    fn current_download_index(&self, key: &str) -> Option<usize> {
        let idx = key.split_once('-')?.0.parse::<usize>().ok()?;
        let item = self.profile.data.downloads.get(idx)?;
        (item.action_key(idx) == key).then_some(idx)
    }

    pub fn download_path_for_reveal(&self, idx: usize) -> Option<PathBuf> {
        let item = self.profile.data.downloads.get(idx)?;
        if item.state != DownloadState::Completed {
            return None;
        }
        let path = item.path.as_ref()?;
        crate::win_focus::validate_existing_file_path(path)
    }

    pub fn reveal_download_in_folder(&mut self, idx: usize) -> bool {
        let Some(item) = self.profile.data.downloads.get(idx) else {
            self.status_message = "Geçersiz indirme kaydı indeksi".to_string();
            return false;
        };
        if item.state != DownloadState::Completed {
            self.status_message = "Yalnızca tamamlanan indirmeler klasörde gösterilebilir.".into();
            return false;
        }
        let Some(path) = item.path.as_deref() else {
            self.status_message = "Bu indirme için dosya yolu kayıtlı değil".to_string();
            return false;
        };
        if crate::win_focus::show_in_folder(path) {
            self.status_message = "Dosya klasörde gösteriliyor".to_string();
            true
        } else {
            self.status_message = "Dosya diskte bulunamadı veya klasörde gösterilemedi".to_string();
            false
        }
    }

    pub(crate) fn finish_cookie_page(&mut self, result: Result<(Vec<CookieItem>, String), String>) -> NavigationTarget {
        self.status_message = match result {
            Ok((cookies, message)) => {
                if self.active_tab().is_some_and(|t| t.incognito) {
                    self.private_cookies = crate::cookies::sanitize_cookies(cookies);
                } else {
                    self.sync_cookies_from_webview(cookies);
                }
                message
            }
            Err(message) => message,
        };
        self.finish_internal_action("about:cookies")
    }

    fn finish_internal_action(&mut self, page_url: &str) -> NavigationTarget {
        self.current_url = page_url.to_string();
        self.url_bar_text = self.current_url.clone();
        self.url_bar_focused = false;
        self.url_bar_select_all = false;
        self.find_bar_active = false;
        self.loading = false;
        self.scroll_offset = 0.0;
        if let Some(tab) = self.active_tab_mut() {
            tab.loading = false;
            tab.url = page_url.to_string();
            tab.title = title_for_url(page_url);
        }
        self.persist_session_internal();
        NavigationTarget::Html {
            html: self.about_page_html(page_url),
            url: page_url.to_string(),
        }
    }

    pub fn parse_about_history_query(url: &str) -> Option<String> {
        let qs = url.strip_prefix("about:history?")?;
        for (k, v) in url::form_urlencoded::parse(qs.as_bytes()) {
            if k == "q" {
                return Some(v.into_owned());
            }
        }
        Some(String::new())
    }

    fn parse_account_create_params(url: &str, fallback_color: u32) -> (String, u32, String) {
        let mut name = String::new();
        let mut color = fallback_color;
        let mut email = String::new();
        if let Some(qs) = url.strip_prefix("about:account-create?") {
            for (k, v) in url::form_urlencoded::parse(qs.as_bytes()) {
                match k.as_ref() {
                    "name" => name = v.into_owned(),
                    "email" => email = v.into_owned(),
                    "color" => {
                        let hex = v
                            .trim()
                            .trim_start_matches("0x")
                            .trim_start_matches("0X")
                            .trim_start_matches('#');
                        if let Ok(parsed) = u32::from_str_radix(hex, 16) {
                            color = parsed;
                        }
                    }
                    _ => {}
                }
            }
        }
        (name, color, email)
    }

    pub fn set_default_search_engine(&mut self, engine: &str) {
        let url = match engine {
            "google" => "https://www.google.com/search?q={query}",
            "bing" => "https://www.bing.com/search?q={query}",
            "duckduckgo" => "https://duckduckgo.com/?q={query}",
            "yahoo" => "https://search.yahoo.com/search?p={query}",
            _ => "https://www.google.com/search?q={query}",
        };
        self.profile.data.settings.default_search_url = url.to_string();
        self.status_message = format!("Arama motoru: {}", engine);
        self.save_ordinary_profile_change();
    }

    pub fn is_secure_credential_origin(origin: &str) -> bool {
        origin.starts_with("https://")
            || origin.starts_with("http://localhost")
            || origin.starts_with("http://127.0.0.1")
            || origin.starts_with("http://[::1]")
    }

    pub fn save_password_for_tab(
        &mut self,
        tab_id: Option<u32>,
        url: &str,
        username: &str,
        password: &str,
    ) -> bool {
        if let Some(why) = self.profile.write_block {
            self.status_message = why.message().to_owned();
            return false;
        }
        // Gizli sekme kontrolü aktif sekme yerine gerçek kaynak sekme üzerinden yapılır.
        if let Some(tid) = tab_id {
            if self.tab(tid).is_none_or(|tab| tab.incognito) {
                return false;
            }
        } else if self.active_tab().map(|t| t.incognito).unwrap_or(false) {
            return false;
        }

        let Some(origin) = Self::origin_for_url(url) else {
            return false;
        };
        if !Self::is_secure_credential_origin(&origin) {
            self.status_message = "Güvenli olmayan HTTP sayfasında şifre kaydedilmedi".to_string();
            return false;
        }

        let username = username.trim();
        if username.is_empty() || password.is_empty() {
            return false;
        }

        let aad = VaultCipher::credential_aad(&origin, username);
        let Ok(encrypted) = self.profile.vault.encrypt(password, &aad) else {
            self.status_message = "Şifre şifrelenemedi; kayıt yapılmadı".to_string();
            return false;
        };

        if let Some(existing) = self
            .profile
            .data
            .passwords
            .iter_mut()
            .find(|item| item.origin == origin && item.username == username)
        {
            existing.password = encrypted;
            existing.updated_at = now_secs();
        } else {
            self.profile.data.passwords.push(PasswordCredential {
                origin,
                username: username.to_string(),
                password: encrypted,
                updated_at: now_secs(),
            });
        }
        self.status_message = "Şifre AES-256-GCM ile kasaya kaydedildi".to_string();
        let _ = self.profile.save();
        true
    }

    pub fn save_password_for_url(&mut self, url: &str, username: &str, password: &str) -> bool {
        let active_id = self.active_tab_id();
        self.save_password_for_tab(active_id, url, username, password)
    }

    pub fn credentials_for_url(&self, url: &str) -> Vec<PasswordCredential> {
        let Some(origin) = Self::origin_for_url(url) else {
            return Vec::new();
        };
        let mut out: Vec<PasswordCredential> = Vec::new();
        let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();

        // Kasa yalnızca açıkken eşleşen Login kayıtlarını döndürür (öncelikli kaynak).
        if self.vault_locker.is_unlocked() {
            for entry in self.vault_locker.credentials_for_origin(&origin) {
                let key = (entry.origin.clone(), entry.username.clone());
                if seen.insert(key) {
                    out.push(PasswordCredential {
                        origin: entry.origin.clone(),
                        username: entry.username.clone(),
                        password: entry.password.clone(),
                        updated_at: entry.updated_at,
                    });
                }
            }
        }

        // Eski profil şifreleriyle (origin, username) tekilleştirerek birleştir.
        for item in &self.profile.data.passwords {
            if item.origin != origin {
                continue;
            }
            let key = (item.origin.clone(), item.username.clone());
            if seen.contains(&key) {
                continue;
            }
            let aad = VaultCipher::credential_aad(&item.origin, &item.username);
            if let Ok((plain, _)) = self.profile.vault.decrypt_or_legacy(&item.password, &aad) {
                seen.insert(key);
                out.push(PasswordCredential {
                    origin: item.origin.clone(),
                    username: item.username.clone(),
                    password: plain,
                    updated_at: item.updated_at,
                });
            }
        }
        out
    }

    pub fn vault_locked_for_url(&self, url: &str) -> bool {
        self.vault_locker.state() == crate::vault_locker::VaultLockState::Locked
            && Self::origin_for_url(url)
                .map(|origin| self.vault_locker.has_entries_for_origin(&origin))
                .unwrap_or(false)
    }

    pub fn handle_vault_action(
        &mut self,
        payload: &crate::vault_locker::VaultActionPayload,
    ) -> Result<String, String> {
        use crate::vault_locker::{PasswordGenOptions, VaultCategory, VaultLocker};

        let result: Result<String, String> = match payload.action.as_str() {
            "init" => {
                let pw = payload.master_password.as_deref().unwrap_or("");
                let confirm = payload.confirm.as_deref().unwrap_or("");
                self.vault_locker
                    .initialize(pw, confirm)
                    .map(|_| "OxiVault kasası oluşturuldu ve açıldı.".to_string())
            }
            "unlock" => {
                let pw = payload.master_password.as_deref().unwrap_or("");
                self.vault_locker
                    .unlock(pw)
                    .map(|_| "OxiVault kilidi açıldı.".to_string())
            }
            "lock" => {
                self.vault_locker.lock();
                self.vault_generated_password.clear();
                self.vault_search_query.clear();
                Ok("OxiVault kilitlendi.".to_string())
            }
            "add" => {
                let title = payload.title.as_deref().unwrap_or("");
                let category = payload
                    .category
                    .as_deref()
                    .map(VaultCategory::from_str_lossy)
                    .unwrap_or(VaultCategory::Login);
                let origin = payload.origin.as_deref().unwrap_or("");
                let username = payload.username.as_deref().unwrap_or("");
                let password = payload.password.as_deref().unwrap_or("");
                let notes = payload.notes.as_deref().unwrap_or("");
                let tags = payload
                    .tags
                    .as_deref()
                    .unwrap_or("")
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let favorite = payload.favorite.unwrap_or(false);
                self.vault_locker
                    .add_entry(title, category, origin, username, password, notes, tags, favorite)
                    .map(|_| {
                        self.vault_generated_password.clear();
                        "Yeni kayıt OxiVault kasasına şifrelenerek eklendi.".to_string()
                    })
            }
            "delete" => {
                let id = payload.id.as_deref().unwrap_or("");
                match self.vault_locker.delete_entry(id) {
                    Ok(true) => Ok("Kayıt kasadan silindi.".to_string()),
                    Ok(false) => Err("Silinecek kayıt bulunamadı.".to_string()),
                    Err(e) => Err(e),
                }
            }
            "toggle-fav" => {
                let id = payload.id.as_deref().unwrap_or("");
                match self.vault_locker.toggle_favorite(id) {
                    Ok(true) => Ok("Favori durumu güncellendi.".to_string()),
                    Ok(false) => Err("Kayıt bulunamadı.".to_string()),
                    Err(e) => Err(e),
                }
            }
            "search" => {
                self.vault_search_query = payload.query.as_deref().unwrap_or("").trim().to_string();
                self.vault_locker.touch_activity();
                if self.vault_search_query.is_empty() {
                    Ok("Tüm kayıtlar gösteriliyor.".to_string())
                } else {
                    Ok(format!("\"{}\" için arama sonuçları.", self.vault_search_query))
                }
            }
            "generate" => {
                let opts = PasswordGenOptions {
                    length: payload.length.unwrap_or(20),
                    uppercase: payload.uppercase.unwrap_or(true),
                    lowercase: payload.lowercase.unwrap_or(true),
                    digits: payload.digits.unwrap_or(true),
                    symbols: payload.symbols.unwrap_or(true),
                };
                match VaultLocker::generate_password(&opts) {
                    Ok(pw) => {
                        let strength = VaultLocker::evaluate_password_strength(&pw);
                        self.vault_generated_password = pw;
                        self.vault_locker.touch_activity();
                        Ok(format!(
                            "Güçlü parola üretildi ({} · {:.0} bit entropi).",
                            strength.label, strength.entropy_bits
                        ))
                    }
                    Err(e) => Err(e),
                }
            }
            "migrate-legacy" => {
                if !self.vault_locker.is_unlocked() {
                    Err("Aktarım için önce OxiVault kilidini açın.".to_string())
                } else {
                    let mut existing_keys: std::collections::HashSet<(String, String)> = self
                        .vault_locker
                        .list_entries("")
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|e| e.category == VaultCategory::Login)
                        .map(|e| (e.origin.clone(), e.username.clone()))
                        .collect();
                    let legacy_items = self.profile.data.passwords.clone();
                    let mut migrated = 0usize;
                    let mut skipped = 0usize;
                    for item in legacy_items {
                        let norm_origin =
                            Self::origin_for_url(&item.origin).unwrap_or_else(|| item.origin.trim().to_string());
                        let norm_user = item.username.trim().to_string();
                        let dedupe_key = (norm_origin.clone(), norm_user.clone());
                        if existing_keys.contains(&dedupe_key) {
                            skipped += 1;
                            continue;
                        }
                        let aad = VaultCipher::credential_aad(&item.origin, &item.username);
                        let Ok((plain, _)) = self.profile.vault.decrypt_or_legacy(&item.password, &aad) else {
                            continue;
                        };
                        let title = if norm_origin.is_empty() {
                            "Eski Giriş".to_string()
                        } else {
                            norm_origin.clone()
                        };
                        if self
                            .vault_locker
                            .add_entry(
                                &title,
                                VaultCategory::Login,
                                &norm_origin,
                                &norm_user,
                                &plain,
                                "Eski parola kasasından aktarıldı",
                                vec!["aktarildi".to_string()],
                                false,
                            )
                            .is_ok()
                        {
                            existing_keys.insert(dedupe_key);
                            migrated += 1;
                        }
                    }
                    if skipped > 0 {
                        Ok(format!(
                            "{migrated} eski şifre aktarıldı ({skipped} mükerrer atlandı)."
                        ))
                    } else {
                        Ok(format!("{migrated} eski şifre OxiVault kasasına aktarıldı."))
                    }
                }
            }
            "change-master" => {
                let current_pw = payload.current_password.as_deref().unwrap_or("");
                let new_pw = payload.master_password.as_deref().unwrap_or("");
                let confirm = payload.confirm.as_deref().unwrap_or("");
                self.vault_locker
                    .change_master_password(current_pw, new_pw, confirm)
                    .map(|_| "Ana parola güncellendi ve kasa anahtarı yeniden sarıldı.".to_string())
            }
            other => Err(format!("Bilinmeyen OxiVault işlemi: {other}")),
        };

        match &result {
            Ok(msg) => {
                self.vault_ui_feedback = Some((true, msg.clone()));
                self.status_message = msg.clone();
            }
            Err(err) => {
                self.vault_ui_feedback = Some((false, err.clone()));
                self.status_message = err.clone();
            }
        }
        result
    }

    pub fn delete_password_at(&mut self, index: usize) -> bool {
        if index >= self.profile.data.passwords.len() {
            return false;
        }
        let removed = self.profile.data.passwords.remove(index);
        self.status_message = format!("{} için kayıtlı şifre silindi", removed.origin);
        let _ = self.profile.save();
        true
    }

    pub fn clear_passwords(&mut self) {
        self.profile.data.passwords.clear();
        self.status_message = "Kayıtlı şifreler temizlendi".to_string();
        let _ = self.profile.save();
    }

    fn snapshot_path(&self) -> PathBuf {
        self.profile.data.settings.sync_snapshot_path.clone()
            .unwrap_or_else(default_sync_snapshot_path)
    }

    pub fn export_sync_snapshot(&mut self) -> Result<String, String> {
        let path = self.snapshot_path();
        let mut data = self.profile.data.clone();
        if !self.tabs.is_empty() {
            Self::store_session(&mut data, &self.tabs, self.active_tab, &self.tab_groups, &self.tab_mru);
        }
        data.passwords.clear();
        data.session_tabs.retain(|tab| !tab.incognito);
        let prev_mru = data.session_tab_mru.clone();
        Self::sanitize_session_tab_mru(
            &mut data.session_tab_mru,
            &data.session_tabs,
            &prev_mru,
            data.settings.ctrl_tab_mru,
        );
        data.cookies.clear();
        data.extensions.clear();
        let bytes = serde_json::to_vec(&data).map_err(|e| e.to_string())?;
        let envelope = SyncSnapshotEnvelope {
            version: 1,
            exported_at: now_secs(),
            sha256: crypto::sha256_hex(&bytes),
            data,
        };
        let json = serde_json::to_vec_pretty(&envelope).map_err(|e| e.to_string())?;
        crypto::write_file_atomic(&path, &json, true)?;
        Ok(format!("Yerel yedek kaydedildi: {}", path.display()))
    }

    fn read_snapshot(&self) -> Result<ProfileData, String> {
        #[derive(Deserialize)]
        struct SnapshotFile {
            version: u32,
            sha256: String,
            data: Box<serde_json::value::RawValue>,
        }
        let text = std::fs::read_to_string(self.snapshot_path())
            .map_err(|e| format!("Yedek okunamadı: {e}"))?;
        let file: SnapshotFile = serde_json::from_str(&text)
            .map_err(|e| format!("Yedek bozuk: {e}"))?;
        if file.version != 1 {
            return Err("Desteklenmeyen yedek sürümü.".into());
        }
        let compact = compact_snapshot_json(file.data.get());
        if crypto::sha256_hex(compact.as_bytes()) != file.sha256 {
            return Err("Yedek bütünlüğü doğrulanamadı.".into());
        }
        serde_json::from_str(&compact).map_err(|e| format!("Yedek verisi bozuk: {e}"))
    }

    fn sync_action(&mut self, url: &str) -> Result<String, String> {
        let tab = self.active_tab().filter(|tab| tab.url == "about:sync" && !tab.incognito)
            .ok_or("Yedek işlemi için normal bir sekmede Sync sayfasını açın.")?;
        let tab_id = tab.id;
        let preview = self.sync_preview.take();
        match url {
            "about:sync-export" => self.export_sync_snapshot(),
            "about:sync-import" => {
                let data = self.read_snapshot()?;
                let summary = self.snapshot_summary(&data);
                self.sync_preview = Some(SyncPreview { tab_id, data, summary });
                Ok("Yedek doğrulandı. İçe aktarma seçeneğini belirleyin.".into())
            }
            "about:sync-cancel" => Ok("İçe aktarma iptal edildi.".into()),
            _ => {
                let preview = preview.filter(|p| p.tab_id == tab_id)
                    .ok_or("Önce yedeği önizleyin.")?;
                self.apply_snapshot(preview.data, url == "about:sync-import-tabs")
            }
        }
    }

    pub fn import_sync_snapshot(&mut self) -> Result<String, String> {
        let data = self.read_snapshot()?;
        self.apply_snapshot(data, true)
    }

    fn snapshot_summary(&self, data: &ProfileData) -> String {
        let plan = Self::plan_library_merge(&self.profile.data, data);
        let added = plan.bookmarks_added + plan.history_added;
        let tabs = self.snapshot_tabs(data).iter().filter(|(_, existing)| existing.is_none()).count();
        let total = data.bookmarks.len() + data.history.len() + data.session_tabs.len()
            + data.extensions.len() + data.downloads.len() + data.cookies.len() + data.passwords.len();
        let skipped = total.saturating_sub(added + tabs);
        format!("{added} yer imi ve geçmiş kaydı, {tabs} sekme eklenebilir. {skipped} kayıt atlanacak.")
    }

    // Aynı adresi taşıyan ayrı sekmelerin sayısını ve sırasını koru.
    fn snapshot_tabs(&self, data: &ProfileData) -> Vec<(usize, Option<usize>)> {
        let mut positions: HashMap<&str, std::collections::VecDeque<usize>> = HashMap::new();
        for (index, tab) in self.tabs.iter().enumerate().filter(|(_, tab)| !tab.incognito) {
            positions.entry(&tab.url).or_default().push_back(index);
        }
        data.session_tabs.iter().enumerate()
            .filter(|(_, tab)| !tab.incognito && Self::can_restore_url(&tab.url))
            .map(|(index, tab)| {
                let existing = positions.get_mut(tab.url.as_str()).and_then(|list| list.pop_front());
                (index, existing)
            }).collect()
    }

    fn can_restore_url(url: &str) -> bool {
        Self::origin_for_url(url).is_some() || matches!(url,
            "about:welcome" | "about:settings" | "about:bookmarks" | "about:history"
            | "about:downloads" | "about:version" | "about:security" | "about:shield")
    }

    fn plan_library_merge(target: &ProfileData, source: &ProfileData) -> LibraryMergePlan {
        let mut seen_bookmarks: std::collections::HashSet<&str> =
            std::collections::HashSet::with_capacity(target.bookmarks.len());
        for bookmark in &target.bookmarks {
            seen_bookmarks.insert(bookmark.url.as_str());
        }
        let mut bookmark_indices = Vec::new();
        for (idx, bookmark) in source.bookmarks.iter().enumerate() {
            if Self::can_restore_url(&bookmark.url)
                && seen_bookmarks.insert(bookmark.url.as_str())
            {
                bookmark_indices.push(idx);
            }
        }
        let bookmarks_added = bookmark_indices.len();

        let mut seen_history: std::collections::HashSet<(&str, u64)> =
            std::collections::HashSet::with_capacity(target.history.len());
        for entry in &target.history {
            seen_history.insert((entry.url.as_str(), entry.visited_at));
        }
        let mut source_history_indices = Vec::new();
        for (idx, entry) in source.history.iter().enumerate() {
            if Self::origin_for_url(&entry.url).is_some()
                && seen_history.insert((entry.url.as_str(), entry.visited_at))
            {
                source_history_indices.push(idx);
            }
        }

        let total = target.history.len() + source_history_indices.len();
        if total <= MAX_HISTORY_ENTRIES {
            let history_added = source_history_indices.len();
            return LibraryMergePlan {
                bookmark_indices,
                history: HistoryMergePlan::Append(source_history_indices),
                bookmarks_added,
                history_added,
                history_evicted: 0,
            };
        }

        let mut candidates: Vec<(u64, bool, usize)> = Vec::with_capacity(total);
        for (idx, entry) in target.history.iter().enumerate() {
            candidates.push((entry.visited_at, false, idx));
        }
        for idx in source_history_indices {
            candidates.push((source.history[idx].visited_at, true, idx));
        }
        // Kronolojik artan sıra: en eski önde (elenir), en yeni sonda (korunur).
        // Eşit visited_at durumunda kaynak (!true = false) hedeften (!false = true)
        // önce sıralanır; böylece mevcut hedef kayıtları deterministik olarak korunur.
        candidates.sort_unstable_by_key(|&(visited_at, is_source, idx)| (visited_at, !is_source, idx));
        let drop_count = total - MAX_HISTORY_ENTRIES;
        let kept: Vec<(bool, usize)> = candidates[drop_count..]
            .iter()
            .map(|&(_, is_source, idx)| (is_source, idx))
            .collect();
        let history_added = kept.iter().filter(|&&(is_source, _)| is_source).count();
        let kept_target = kept.len() - history_added;
        let history_evicted = target.history.len() - kept_target;
        let history = if history_added == 0 && history_evicted == 0 {
            HistoryMergePlan::Append(Vec::new())
        } else {
            HistoryMergePlan::Replace(kept)
        };

        LibraryMergePlan {
            bookmark_indices,
            history,
            bookmarks_added,
            history_added,
            history_evicted,
        }
    }

    fn apply_library_merge(
        target: &mut ProfileData,
        source: &ProfileData,
        plan: LibraryMergePlan,
    ) {
        let mut used_ids: std::collections::HashSet<u64> = target
            .bookmarks
            .iter()
            .map(|b| b.id)
            .filter(|&id| id > 0)
            .collect();
        let mut next_id = target
            .bookmarks
            .iter()
            .map(|b| b.id)
            .filter(|&id| id > 0 && id < u64::MAX)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        target.bookmarks.reserve(plan.bookmark_indices.len());
        for idx in plan.bookmark_indices {
            let mut bm = source.bookmarks[idx].clone();
            bm.folder = crate::bookmarks_html::normalize_bookmark_folder(&bm.folder);
            if bm.id == 0 || !used_ids.insert(bm.id) {
                while next_id == 0 || used_ids.contains(&next_id) {
                    next_id = next_id.checked_add(1).unwrap_or(1);
                }
                bm.id = next_id;
                used_ids.insert(next_id);
                next_id = next_id.checked_add(1).unwrap_or(1);
            }
            target.bookmarks.push(bm);
        }
        match plan.history {
            HistoryMergePlan::Append(indices) => {
                target.history.reserve(indices.len());
                for idx in indices {
                    target.history.push(source.history[idx].clone());
                }
            }
            HistoryMergePlan::Replace(kept) => {
                let mut old_slots: Vec<Option<HistoryEntry>> = target
                    .history
                    .take_vec()
                    .into_iter()
                    .map(Some)
                    .collect();
                let mut merged = Vec::with_capacity(kept.len());
                for (is_source, idx) in kept {
                    if is_source {
                        merged.push(source.history[idx].clone());
                    } else if let Some(entry) = old_slots[idx].take() {
                        merged.push(entry);
                    }
                }
                target.history = HistoryBuffer::from(merged);
            }
        }
    }

    #[cfg(test)]
    #[allow(dead_code)]
    fn merge_library(target: &mut ProfileData, source: &ProfileData) -> usize {
        let plan = Self::plan_library_merge(target, source);
        let added = plan.bookmarks_added + plan.history_added;
        Self::apply_library_merge(target, source, plan);
        added
    }

    fn apply_snapshot(&mut self, source: ProfileData, open_tabs: bool) -> Result<String, String> {
        let mut staged = self.profile.clone();
        let plan = Self::plan_library_merge(&staged.data, &source);
        let bookmarks_added = plan.bookmarks_added;
        let history_added = plan.history_added;
        let history_evicted = plan.history_evicted;
        Self::apply_library_merge(&mut staged.data, &source, plan);
        let added = bookmarks_added + history_added;
        let mut tabs = self.tabs.clone();
        let mut next_id = self.next_tab_id;
        let mut active = self.active_tab;
        let mut groups = self.tab_groups.clone();
        let mut remapped = std::collections::HashMap::new();
        if open_tabs {
            for (index, existing) in self.snapshot_tabs(&source) {
                let tab = &source.session_tabs[index];
                let position = match existing {
                    Some(position) => position,
                    None => {
                        let mut new_tab = tab.clone();
                        new_tab.id = next_id;
                        next_id = next_id.checked_add(1).ok_or("Sekme sınırı aşıldı.")?;
                        new_tab.loading = false;
                        new_tab.history = vec![tab.url.clone()];
                        new_tab.history_pos = 0;
                        new_tab.group_id = tab.group_id.and_then(|id| {
                            let g = source.tab_groups.iter().find(|g| g.id == id)?;
                            Some(*remapped.entry(id).or_insert_with(|| {
                                let assigned = groups.create_group(&g.title, g.color);
                                if g.collapsed { groups.toggle_collapse(assigned); }
                                assigned
                            }))
                        });
                        tabs.push(new_tab);
                        tabs.len() - 1
                    }
                };
                if index == source.active_tab {
                    active = position;
                }
            }
        }
        let new_count = tabs.len() - self.tabs.len();
        let mut next_mru = Vec::new();
        if !tabs.is_empty() {
            if let Some(active_tab) = tabs.get(active) {
                let _ = groups.expand_group_for_tab(active_tab.id);
                if let Some(gid) = active_tab.group_id {
                    let _ = groups.expand_group(gid);
                }
            }
            Self::sanitize_session_tab_mru(&mut next_mru, &tabs, &self.tab_mru, true);
            if let Some(active_id) = tabs.get(active).map(|t| t.id) {
                if next_mru.first() != Some(&active_id) {
                    if let Some(pos) = next_mru.iter().position(|&id| id == active_id) {
                        next_mru.remove(pos);
                    }
                    next_mru.insert(0, active_id);
                }
            }
            Self::store_session(&mut staged.data, &tabs, active, &groups, &next_mru);
        }
        staged.save()?;
        let bm_len_changed = self.profile.data.bookmarks.len() != staged.data.bookmarks.len();
        let hist_len_changed = self.profile.data.history.len() != staged.data.history.len();
        self.profile.data = std::mem::take(&mut staged.data);
        if bookmarks_added > 0 || bm_len_changed {
            self.last_bookmark_undo = None;
            self.bump_bookmarks_rev();
        }
        if history_added > 0 || history_evicted > 0 || hist_len_changed {
            self.bump_history_rev();
        }
        self.tab_groups = crate::tab_groups::TabGroupRegistry::restore(groups.groups(), &mut tabs);
        self.tabs = tabs;
        self.active_tab = active;
        self.next_tab_id = next_id;
        self.tab_mru = next_mru;
        self.expand_active_tab_group();
        self.sync_active_tab_to_globals();
        Ok(format!("{added} yer imi ve geçmiş kaydı, {new_count} sekme eklendi."))
    }

    pub fn import_chrome_bookmarks_default(&mut self) -> Result<usize, String> {
        let Some(path) = Self::chrome_bookmarks_path() else {
            return Err("Chrome yer imi dosya yolu bulunamadı.".to_string());
        };
        if !path.exists() {
            return Err(format!("Chrome Bookmarks dosyası bulunamadı: {}", path.display()));
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("Chrome Bookmarks okunamadı: {e}"))?;
        self.import_bookmarks_from_chrome_json(&content)
    }

    pub fn chrome_bookmarks_path() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            return dirs::data_local_dir()
                .map(|d| d.join("Google").join("Chrome").join("User Data").join("Default").join("Bookmarks"));
        }
        #[cfg(target_os = "macos")]
        {
            return dirs::home_dir().map(|h| {
                h.join("Library")
                    .join("Application Support")
                    .join("Google")
                    .join("Chrome")
                    .join("Default")
                    .join("Bookmarks")
            });
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            return dirs::config_dir().map(|c| c.join("google-chrome").join("Default").join("Bookmarks"));
        }
    }

    pub fn import_bookmarks_from_chrome_json(&mut self, json: &str) -> Result<usize, String> {
        self.import_bookmarks_from_chrome_json_with_stats(json)
            .map(|(added, _)| added)
    }

    pub fn import_bookmarks_from_chrome_json_with_stats(
        &mut self,
        json: &str,
    ) -> Result<(usize, usize), String> {
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|e| format!("Chrome Bookmarks JSON bozuk: {e}"))?;
        let mut collected = Vec::new();
        let mut skipped_unsafe = 0usize;
        if let Some(roots) = value.get("roots").and_then(|r| r.as_object()) {
            for root in roots.values() {
                Self::collect_chrome_bookmark_nodes(root, &mut collected, &mut skipped_unsafe);
            }
        }
        let (added, skipped_dup) = self.add_imported_bookmarks_with_stats(collected);
        Ok((added, skipped_unsafe + skipped_dup))
    }

    fn collect_chrome_bookmark_nodes(
        node: &serde_json::Value,
        out: &mut Vec<(String, String)>,
        skipped_unsafe: &mut usize,
    ) {
        if node.get("type").and_then(|t| t.as_str()) == Some("url") {
            if let Some(url) = node.get("url").and_then(|u| u.as_str()) {
                let title = node
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or(url)
                    .to_string();
                if url.starts_with("http://") || url.starts_with("https://") {
                    out.push((title, url.to_string()));
                } else {
                    *skipped_unsafe += 1;
                }
            }
        }
        if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
            for child in children {
                Self::collect_chrome_bookmark_nodes(child, out, skipped_unsafe);
            }
        }
    }

    pub fn import_bookmarks_from_chrome_html(&mut self, html_text: &str) -> usize {
        let parsed = crate::bookmarks_html::parse_netscape_bookmarks_html(html_text, now_secs());
        let items: Vec<(String, String, String, u64)> = parsed
            .items
            .into_iter()
            .map(|it| (it.title, it.url, it.folder, it.created_at))
            .collect();
        self.add_imported_bookmarks_with_folders_and_stats(items).0
    }

    pub fn preview_bookmarks_html_import(
        &mut self,
        tab_id: u32,
        html_text: &str,
    ) -> Result<String, String> {
        let parsed = crate::bookmarks_html::parse_netscape_bookmarks_html(html_text, now_secs());
        let seen: std::collections::HashSet<&str> = self
            .profile
            .data
            .bookmarks
            .iter()
            .map(|b| b.url.as_str())
            .collect();
        let mut accepted = Vec::new();
        let mut seen_new: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut skipped_duplicate = 0usize;
        for item in parsed.items {
            if seen.contains(item.url.as_str()) || !seen_new.insert(item.url.clone()) {
                skipped_duplicate += 1;
                continue;
            }
            accepted.push(item);
        }
        let add_count = accepted.len();
        let msg = if add_count == 0 {
            format!(
                "İçe aktarılacak yeni HTTP(S) yer imi bulunamadı ({} tekrar, {} güvensiz/desteklenmeyen adres atlandı).",
                skipped_duplicate, parsed.skipped_unsafe
            )
        } else {
            format!(
                "Önizleme hazır: {add_count} yeni yer imi eklenecek ({} tekrar, {} güvensiz adres atlandı).",
                skipped_duplicate, parsed.skipped_unsafe
            )
        };
        self.bookmark_import_preview = Some(BookmarkImportPreview {
            tab_id,
            items: accepted,
            skipped_unsafe: parsed.skipped_unsafe,
            skipped_duplicate,
            flattened_folders: parsed.flattened_folders,
        });
        self.bookmark_ui_feedback = Some((true, msg.clone()));
        self.status_message = msg.clone();
        Ok(msg)
    }

    pub fn cancel_bookmarks_html_import(&mut self) -> String {
        self.bookmark_import_preview = None;
        let msg = "HTML içe aktarma iptal edildi.".to_string();
        self.bookmark_ui_feedback = Some((true, msg.clone()));
        self.status_message = msg.clone();
        msg
    }

    pub fn confirm_bookmarks_html_import(
        &mut self,
        tab_id: u32,
        expected_rev: Option<u64>,
    ) -> Result<String, String> {
        if expected_rev != Some(self.bookmarks_rev) {
            let err = "Yer imi listesi değişti; lütfen sayfayı yenileyip tekrar deneyin.".to_string();
            self.bookmark_ui_feedback = Some((false, err.clone()));
            self.status_message = err.clone();
            return Err(err);
        }
        let Some(preview) = self.bookmark_import_preview.take() else {
            let err = "Önce bir HTML yer imi dosyası seçip önizleyin.".to_string();
            self.bookmark_ui_feedback = Some((false, err.clone()));
            self.status_message = err.clone();
            return Err(err);
        };
        if preview.tab_id != tab_id {
            self.bookmark_import_preview = Some(preview);
            let err = "İçe aktarma önizlemesi başka bir sekmeye ait.".to_string();
            self.bookmark_ui_feedback = Some((false, err.clone()));
            self.status_message = err.clone();
            return Err(err);
        }
        let prev_len = self.profile.data.bookmarks.len();
        let existing_urls: std::collections::HashSet<String> = self
            .profile
            .data
            .bookmarks
            .iter()
            .map(|b| b.url.clone())
            .collect();
        let mut used_ids: std::collections::HashSet<u64> = self
            .profile
            .data
            .bookmarks
            .iter()
            .map(|b| b.id)
            .filter(|&id| id > 0)
            .collect();
        let mut next_id = crate::bookmarks_html::next_bookmark_id(&self.profile.data.bookmarks);
        let mut added = 0usize;
        let mut skipped_dup = preview.skipped_duplicate;
        let mut seen_new = std::collections::HashSet::new();
        for item in &preview.items {
            if !crate::chrome_import::is_safe_http_url(&item.url)
                || existing_urls.contains(&item.url)
                || !seen_new.insert(item.url.clone())
            {
                skipped_dup += 1;
                continue;
            }
            while next_id == 0 || used_ids.contains(&next_id) {
                next_id = next_id.checked_add(1).unwrap_or(1);
            }
            let id = next_id;
            used_ids.insert(id);
            next_id = next_id.checked_add(1).unwrap_or(1);
            self.profile.data.bookmarks.push(Bookmark {
                id,
                title: crate::bookmarks_html::normalize_bookmark_title(&item.title, &item.url),
                url: item.url.clone(),
                folder: crate::bookmarks_html::normalize_bookmark_folder(&item.folder),
                created_at: item.created_at,
            });
            added += 1;
        }
        if added > 0 {
            if let Err(err) = self.profile.save() {
                self.profile.data.bookmarks.truncate(prev_len);
                let msg = format!("Yer imleri kaydedilemedi: {err}");
                self.bookmark_ui_feedback = Some((false, msg.clone()));
                self.status_message = msg.clone();
                return Err(msg);
            }
            self.last_bookmark_undo = None;
            self.bump_bookmarks_rev();
        }
        let msg = format!(
            "{added} yer imi içe aktarıldı ({skipped_dup} tekrar, {} güvensiz adres atlandı).",
            preview.skipped_unsafe
        );
        self.bookmark_ui_feedback = Some((true, msg.clone()));
        self.status_message = msg.clone();
        Ok(msg)
    }

    pub fn export_bookmarks_netscape_html(&self) -> (String, usize) {
        crate::bookmarks_html::export_bookmarks_netscape_html(&self.profile.data.bookmarks)
    }

    pub fn handle_bookmark_action(
        &mut self,
        payload: &BookmarkActionPayload,
    ) -> Result<String, String> {
        let result = match payload.action.as_str() {
            "add" => self.bm_add_action(payload),
            "edit" => self.bm_edit_action(payload),
            "delete" => self.bm_delete_action(payload),
            "undo" => self.bm_undo_action(payload),
            _ => Err("Bilinmeyen yer imi işlemi.".to_string()),
        };
        match &result {
            Ok(msg) => {
                self.bookmark_ui_feedback = Some((true, msg.clone()));
                self.status_message = msg.clone();
            }
            Err(err) => {
                self.bookmark_ui_feedback = Some((false, err.clone()));
                self.status_message = err.clone();
            }
        }
        result
    }

    fn verify_bookmark_rev(&self, expected_rev: Option<u64>) -> Result<(), String> {
        if expected_rev == Some(self.bookmarks_rev) {
            Ok(())
        } else {
            Err("Yer imi listesi değişti; lütfen sayfayı yenileyip tekrar deneyin.".to_string())
        }
    }

    fn bm_add_action(&mut self, payload: &BookmarkActionPayload) -> Result<String, String> {
        self.verify_bookmark_rev(payload.rev)?;
        let url_raw = payload.url.as_deref().unwrap_or("").trim();
        if url_raw.len() > crate::chrome_import::MAX_URL_CHARS
            || !crate::chrome_import::is_safe_http_url(url_raw)
        {
            return Err("Yalnızca geçerli http:// veya https:// adresleri eklenebilir.".to_string());
        }
        if self.profile.data.bookmarks.iter().any(|b| b.url == url_raw) {
            return Err("Bu adres zaten yer imlerinizde kayıtlı.".to_string());
        }
        let title = crate::bookmarks_html::normalize_bookmark_title(
            payload.title.as_deref().unwrap_or(""),
            url_raw,
        );
        let folder = crate::bookmarks_html::normalize_bookmark_folder(
            payload.folder.as_deref().unwrap_or(""),
        );
        let id = crate::bookmarks_html::next_bookmark_id(&self.profile.data.bookmarks);
        self.profile.data.bookmarks.push(Bookmark {
            id,
            title,
            url: url_raw.to_string(),
            folder,
            created_at: now_secs(),
        });
        if let Err(err) = self.profile.save() {
            self.profile.data.bookmarks.pop();
            return Err(format!("Yer imi kaydedilemedi: {err}"));
        }
        self.last_bookmark_undo = Some(BookmarkUndoEntry::Added { id });
        self.bump_bookmarks_rev();
        Ok("Yer imi eklendi.".to_string())
    }

    fn bm_edit_action(&mut self, payload: &BookmarkActionPayload) -> Result<String, String> {
        self.verify_bookmark_rev(payload.rev)?;
        let Some(id) = payload.id.filter(|&v| v > 0) else {
            return Err("Geçersiz yer imi kimliği.".to_string());
        };
        let Some(idx) = self.profile.data.bookmarks.iter().position(|b| b.id == id) else {
            return Err("Yer imi bulunamadı; liste değişmiş olabilir.".to_string());
        };
        let url_raw = payload.url.as_deref().unwrap_or("").trim();
        if url_raw.len() > crate::chrome_import::MAX_URL_CHARS
            || !crate::chrome_import::is_safe_http_url(url_raw)
        {
            return Err("Yalnızca geçerli http:// veya https:// adresleri kaydedilebilir.".to_string());
        }
        if self
            .profile
            .data
            .bookmarks
            .iter()
            .any(|b| b.id != id && b.url == url_raw)
        {
            return Err("Bu adres zaten başka bir yer iminde kayıtlı.".to_string());
        }
        let title = crate::bookmarks_html::normalize_bookmark_title(
            payload.title.as_deref().unwrap_or(""),
            url_raw,
        );
        let folder = crate::bookmarks_html::normalize_bookmark_folder(
            payload.folder.as_deref().unwrap_or(""),
        );
        let previous = self.profile.data.bookmarks[idx].clone();
        self.profile.data.bookmarks[idx].title = title;
        self.profile.data.bookmarks[idx].url = url_raw.to_string();
        self.profile.data.bookmarks[idx].folder = folder;
        if let Err(err) = self.profile.save() {
            self.profile.data.bookmarks[idx] = previous;
            return Err(format!("Yer imi güncellenemedi: {err}"));
        }
        self.last_bookmark_undo = Some(BookmarkUndoEntry::Updated { id, previous });
        self.bump_bookmarks_rev();
        Ok("Yer imi güncellendi.".to_string())
    }

    fn bm_delete_action(&mut self, payload: &BookmarkActionPayload) -> Result<String, String> {
        self.verify_bookmark_rev(payload.rev)?;
        let Some(id) = payload.id.filter(|&v| v > 0) else {
            return Err("Geçersiz yer imi kimliği.".to_string());
        };
        let Some(index) = self.profile.data.bookmarks.iter().position(|b| b.id == id) else {
            return Err("Yer imi bulunamadı; liste değişmiş olabilir.".to_string());
        };
        let removed = self.profile.data.bookmarks.remove(index);
        if let Err(err) = self.profile.save() {
            self.profile.data.bookmarks.insert(index, removed);
            return Err(format!("Yer imi silinemedi: {err}"));
        }
        self.last_bookmark_undo = Some(BookmarkUndoEntry::Deleted {
            index,
            bookmark: removed,
        });
        self.bump_bookmarks_rev();
        Ok("Yer imi silindi. Geri alabilirsiniz.".to_string())
    }

    fn bm_undo_action(&mut self, payload: &BookmarkActionPayload) -> Result<String, String> {
        self.verify_bookmark_rev(payload.rev)?;
        let Some(entry) = self.last_bookmark_undo.take() else {
            return Err("Geri alınacak işlem yok.".to_string());
        };
        match entry.clone() {
            BookmarkUndoEntry::Deleted { index, mut bookmark } => {
                if self
                    .profile
                    .data
                    .bookmarks
                    .iter()
                    .any(|b| b.url == bookmark.url)
                {
                    return Err("Aynı adres yeniden eklendiği için silme geri alınamadı.".to_string());
                }
                if bookmark.id == 0
                    || self.profile.data.bookmarks.iter().any(|b| b.id == bookmark.id)
                {
                    bookmark.id =
                        crate::bookmarks_html::next_bookmark_id(&self.profile.data.bookmarks);
                }
                let insert_at = index.min(self.profile.data.bookmarks.len());
                self.profile.data.bookmarks.insert(insert_at, bookmark);
                if let Err(err) = self.profile.save() {
                    self.profile.data.bookmarks.remove(insert_at);
                    self.last_bookmark_undo = Some(entry);
                    return Err(format!("Geri alma kaydedilemedi: {err}"));
                }
                self.bump_bookmarks_rev();
                Ok("Silinen yer imi geri yüklendi.".to_string())
            }
            BookmarkUndoEntry::Updated { id, previous } => {
                let Some(idx) = self.profile.data.bookmarks.iter().position(|b| b.id == id) else {
                    return Err("Düzenlenen yer imi artık bulunamadığı için geri alınamadı.".to_string());
                };
                if self
                    .profile
                    .data
                    .bookmarks
                    .iter()
                    .any(|b| b.id != id && b.url == previous.url)
                {
                    return Err("Önceki adres başka bir kayıtta olduğu için geri alınamadı.".to_string());
                }
                let current = std::mem::replace(&mut self.profile.data.bookmarks[idx], previous);
                if let Err(err) = self.profile.save() {
                    self.profile.data.bookmarks[idx] = current;
                    self.last_bookmark_undo = Some(entry);
                    return Err(format!("Geri alma kaydedilemedi: {err}"));
                }
                self.bump_bookmarks_rev();
                Ok("Son düzenleme geri alındı.".to_string())
            }
            BookmarkUndoEntry::Added { id } => {
                let Some(idx) = self.profile.data.bookmarks.iter().position(|b| b.id == id) else {
                    return Err("Eklenen yer imi artık bulunamadığı için geri alınamadı.".to_string());
                };
                let removed = self.profile.data.bookmarks.remove(idx);
                if let Err(err) = self.profile.save() {
                    self.profile.data.bookmarks.insert(idx, removed);
                    self.last_bookmark_undo = Some(entry);
                    return Err(format!("Geri alma kaydedilemedi: {err}"));
                }
                self.bump_bookmarks_rev();
                Ok("Son ekleme geri alındı.".to_string())
            }
        }
    }

    fn add_imported_bookmarks_with_stats(&mut self, items: Vec<(String, String)>) -> (usize, usize) {
        let ts = now_secs();
        let with_folders = items
            .into_iter()
            .map(|(title, url)| (title, url, String::new(), ts))
            .collect();
        self.add_imported_bookmarks_with_folders_and_stats(with_folders)
    }

    fn add_imported_bookmarks_with_folders_and_stats(
        &mut self,
        items: Vec<(String, String, String, u64)>,
    ) -> (usize, usize) {
        if items.is_empty() {
            return (0, 0);
        }
        // Borrow the original URLs while marking first occurrences. Only then
        // move accepted strings into the profile, without cloning or reordering.
        let existing = &self.profile.data.bookmarks;
        let mut seen = std::collections::HashSet::with_capacity(existing.len() + items.len());
        seen.extend(existing.iter().map(|b| b.url.as_str()));
        let initial = seen.len();
        let keep: Vec<_> = items.iter().map(|(_, url, _, _)| seen.insert(url.as_str())).collect();
        let added = seen.len() - initial;
        let skipped = items.len() - added;
        drop(seen);
        if added > 0 {
            let mut used_ids: std::collections::HashSet<u64> = self
                .profile
                .data
                .bookmarks
                .iter()
                .map(|b| b.id)
                .filter(|&id| id > 0)
                .collect();
            let mut next_id =
                crate::bookmarks_html::next_bookmark_id(&self.profile.data.bookmarks);
            self.profile.data.bookmarks.reserve(added);
            for ((title, url, folder, ts), should_add) in items.into_iter().zip(keep) {
                if should_add {
                    while next_id == 0 || used_ids.contains(&next_id) {
                        next_id = next_id.checked_add(1).unwrap_or(1);
                    }
                    let id = next_id;
                    used_ids.insert(id);
                    next_id = next_id.checked_add(1).unwrap_or(1);
                    self.profile.data.bookmarks.push(Bookmark {
                        id,
                        title,
                        url,
                        folder: crate::bookmarks_html::normalize_bookmark_folder(&folder),
                        created_at: ts,
                    });
                }
            }
            self.last_bookmark_undo = None;
            self.bump_bookmarks_rev();
            self.save_ordinary_profile_change();
        }
        (added, skipped)
    }

    pub fn import_chrome_bookmarks_from_profile(
        &mut self,
        profile_dir: &std::path::Path,
    ) -> Result<(usize, usize), String> {
        let path = profile_dir.join("Bookmarks");
        if !path.is_file() {
            return Err(format!("Yer imleri dosyası bulunamadı: {}", path.display()));
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("Bookmarks dosyası okunamadı: {e}"))?;
        self.import_bookmarks_from_chrome_json_with_stats(&content)
    }

    pub fn import_chrome_history_report_from_profile(
        &mut self,
        profile_dir: &std::path::Path,
    ) -> Result<crate::chrome_import::HistoryImportReport, String> {
        let history_path = profile_dir.join("History");
        let report = crate::chrome_import::import_chrome_history_from_path_with_report(
            &history_path,
            &mut self.profile.data.history,
        )?;
        if report.added > 0 || report.evicted_existing > 0 || report.skipped_over_limit > 0 {
            self.bump_history_rev();
        }
        if report.added > 0 || report.evicted_existing > 0 {
            self.save_ordinary_profile_change();
        }
        Ok(report)
    }

    pub fn import_chrome_history_from_profile(
        &mut self,
        profile_dir: &std::path::Path,
    ) -> Result<(usize, usize), String> {
        let report = self.import_chrome_history_report_from_profile(profile_dir)?;
        Ok((report.added, report.skipped))
    }

    pub fn handle_import_action_with_profiles(
        &mut self,
        url: &str,
        profiles: &[crate::chrome_import::BrowserProfile],
    ) -> (bool, String) {
        use crate::chrome_import::{parse_import_action_url, ImportActionKind, ImportStats};

        let Some((kind, idx)) = parse_import_action_url(url) else {
            return (false, "Geçersiz içe aktarma komutu.".to_string());
        };
        let Some(profile) = profiles.get(idx) else {
            return (false, "Geçersiz veya kapsam dışı profil indeksi.".to_string());
        };

        let mut stats = ImportStats {
            browser: profile.browser.to_string(),
            profile_name: profile.display_name.clone(),
            ..Default::default()
        };

        match kind {
            ImportActionKind::History => match self.import_chrome_history_report_from_profile(&profile.path) {
                Ok(report) => {
                    stats.history_added = report.added;
                    stats.history_skipped = report.skipped;
                    stats.history_evicted_existing = report.evicted_existing;
                    stats.history_skipped_over_limit = report.skipped_over_limit;
                    (true, stats.summary_message(kind))
                }
                Err(err) => (false, err),
            },
            ImportActionKind::Bookmarks => {
                match self.import_chrome_bookmarks_from_profile(&profile.path) {
                    Ok((added, skipped)) => {
                        stats.bookmarks_added = added;
                        stats.bookmarks_skipped = skipped;
                        (true, stats.summary_message(kind))
                    }
                    Err(err) => (false, err),
                }
            }
            ImportActionKind::All => {
                let hist_res = self.import_chrome_history_report_from_profile(&profile.path);
                let bm_res = self.import_chrome_bookmarks_from_profile(&profile.path);
                match (hist_res, bm_res) {
                    (Ok(report), Ok((ba, bs))) => {
                        stats.history_added = report.added;
                        stats.history_skipped = report.skipped;
                        stats.history_evicted_existing = report.evicted_existing;
                        stats.history_skipped_over_limit = report.skipped_over_limit;
                        stats.bookmarks_added = ba;
                        stats.bookmarks_skipped = bs;
                        (true, stats.summary_message(kind))
                    }
                    (Ok(report), Err(e)) => {
                        stats.history_evicted_existing = report.evicted_existing;
                        stats.history_skipped_over_limit = report.skipped_over_limit;
                        let retention_note = stats.history_retention_note();
                        (
                            true,
                            format!(
                                "{} — {}: {} geçmiş aktarıldı ({} atlandı){retention_note}; yer imleri atlandı ({e}).",
                                profile.browser, profile.display_name, report.added, report.skipped
                            ),
                        )
                    }
                    (Err(e), Ok((ba, bs))) => (
                        true,
                        format!(
                            "{} — {}: {} yer imi aktarıldı ({} atlandı); geçmiş atlandı ({e}).",
                            profile.browser, profile.display_name, ba, bs
                        ),
                    ),
                    (Err(e_h), Err(e_b)) => (false, format!("{e_h} | {e_b}")),
                }
            }
        }
    }

    pub fn set_find_query(&mut self, query: String) {
        self.last_find_query = query;
    }

    pub(crate) fn enable_ui_managed_fast_persist(&mut self) {
        self.ui_managed_fast_persist = true;
    }

    pub fn persist_session(&mut self) {
        self.tab_groups.sync_with_tabs(&mut self.tabs);
        Self::store_session(&mut self.profile.data, &self.tabs, self.active_tab, &self.tab_groups, &self.tab_mru);
        self.profile.save_background();
    }

    pub(crate) fn persist_session_ui(&mut self) {
        self.tab_groups.sync_with_tabs(&mut self.tabs);
        Self::store_session(&mut self.profile.data, &self.tabs, self.active_tab, &self.tab_groups, &self.tab_mru);
        self.profile.save_session_background(
            self.bookmarks_rev,
            self.history_rev,
            self.cookies_rev,
            self.last_history_append,
        );
    }

    fn persist_session_internal(&mut self) {
        if self.ui_managed_fast_persist {
            self.persist_session_ui();
        } else {
            self.persist_session();
        }
    }

    fn save_ordinary_profile_change(&mut self) {
        if self.ui_managed_fast_persist {
            self.profile.save_background();
        } else {
            let _ = self.profile.save();
        }
    }

    fn sync_string_vec_in_place(dst: &mut Vec<String>, src: &[String]) {
        let common = dst.len().min(src.len());
        for i in 0..common {
            if dst[i] != src[i] {
                dst[i].clone_from(&src[i]);
            }
        }
        if dst.len() > src.len() {
            dst.truncate(src.len());
        } else if dst.len() < src.len() {
            dst.extend(src[common..].iter().cloned());
        }
    }

    fn sync_tab_in_place(dst: &mut Tab, src: &Tab) {
        dst.id = src.id;
        if dst.title != src.title {
            dst.title.clone_from(&src.title);
        }
        if dst.url != src.url {
            dst.url.clone_from(&src.url);
        }
        Self::sync_string_vec_in_place(&mut dst.history, &src.history);
        dst.history_pos = src.history_pos;
        dst.zoom_percent = src.zoom_percent;
        dst.loading = src.loading;
        dst.incognito = src.incognito;
        dst.pinned = src.pinned;
        dst.group_id = src.group_id;
        dst.audible = src.audible;
        dst.muted = src.muted;
        if dst.favicon_url != src.favicon_url {
            dst.favicon_url.clone_from(&src.favicon_url);
        }
    }

    fn store_session(
        data: &mut ProfileData,
        tabs: &[Tab],
        active: usize,
        groups: &crate::tab_groups::TabGroupRegistry,
        tab_mru: &[u32],
    ) {
        let mut pos = 0usize;
        for tab in tabs.iter().filter(|tab| !tab.incognito && tab.url != "about:profile-save") {
            if let Some(dst) = data.session_tabs.get_mut(pos) {
                Self::sync_tab_in_place(dst, tab);
            } else {
                data.session_tabs.push(tab.clone());
            }
            pos += 1;
        }
        data.session_tabs.truncate(pos);
        Self::sanitize_session_tab_mru(
            &mut data.session_tab_mru,
            &data.session_tabs,
            tab_mru,
            data.settings.ctrl_tab_mru,
        );
        data.active_tab = tabs.get(active)
            .and_then(|selected| data.session_tabs.iter().position(|tab| tab.id == selected.id))
            .unwrap_or_else(|| active.min(data.session_tabs.len().saturating_sub(1)));
        let mut group_pos = 0usize;
        let group_list = groups.groups();
        if !group_list.is_empty() {
            let used_set: Option<std::collections::HashSet<u32>> = if group_list.len() > 8 {
                Some(data.session_tabs.iter().filter_map(|t| t.group_id).collect())
            } else {
                None
            };
            for g in group_list {
                let used = match &used_set {
                    Some(set) => set.contains(&g.id),
                    None => data.session_tabs.iter().any(|t| t.group_id == Some(g.id)),
                };
                if used {
                    if let Some(dst) = data.tab_groups.get_mut(group_pos) {
                        if dst != g {
                            dst.clone_from(g);
                        }
                    } else {
                        data.tab_groups.push(g.clone());
                    }
                    group_pos += 1;
                }
            }
        }
        data.tab_groups.truncate(group_pos);
    }

    pub fn origin_for_url(url: &str) -> Option<String> {
        let parsed = url::Url::parse(url).ok()?;
        match parsed.scheme() {
            "http" | "https" => {
                let host = parsed.host_str()?;
                let port = parsed.port().map(|p| format!(":{}", p)).unwrap_or_default();
                Some(format!("{}://{}{}", parsed.scheme(), host, port))
            }
            _ => None,
        }
    }

    fn sync_active_tab_globals_without_mru(&mut self) {
        if let Some(tab) = self.active_tab() {
            let url = tab.url.clone();
            let title = tab.title.clone();
            let loading = tab.loading;
            self.current_url = url.clone();
            self.url_bar_text = url;
            self.page_title = title;
            self.loading = loading;
        }
    }

    fn sync_active_tab_to_globals(&mut self) {
        if let Some(id) = self.active_tab_id() {
            self.sync_active_tab_globals_without_mru();
            self.record_tab_mru(id);
        } else {
            self.tab_mru.clear();
        }
    }

    pub(crate) fn enforce_history_retention(history: &mut HistoryBuffer) -> usize {
        if history.len() <= MAX_HISTORY_ENTRIES {
            return 0;
        }
        let extra = history.len() - MAX_HISTORY_ENTRIES;
        history.evict_front(extra)
    }

    fn push_history_entry_for_tab(&mut self, tab_id: u32, title: String, url: String) {
        if url.trim().is_empty() {
            return;
        }

        // Gizli sekmenin kendi incognito bayrağını kontrol et
        if self.tab(tab_id).is_none_or(|tab| tab.incognito) {
            return;
        }

        if self
            .profile
            .data
            .history
            .last()
            .map(|entry| entry.url == url)
            .unwrap_or(false)
        {
            return;
        }
        self.profile.data.history.push(HistoryEntry {
            title: if title.trim().is_empty() {
                url.clone()
            } else {
                title
            },
            url,
            visited_at: now_secs(),
        });
        let evicted = Self::enforce_history_retention(&mut self.profile.data.history);
        self.bump_history_rev();
        self.last_history_append = Some((self.history_rev, evicted));
    }

    fn profile_save_html(&self) -> String {
        match self.profile.last_write_error() {
            None => self.list_page_html(
                "Profil kaydı",
                "Son değişiklikler",
                r#"<li><strong>Kaydedildi</strong><div class="item-actions"><a href="about:profile-retry">Yeniden dene</a></div></li>"#,
            ),
            Some(err) => {
                let escaped_err = Self::escape_html(&err);
                let protected = matches!(self.profile.write_block, Some(why) if why != WriteBlock::Directory);
                let retry = if protected { "" } else {
                    r#"<a href="about:profile-retry">Yeniden dene</a> "#
                };
                let (heading, hint, actions) = if self.profile_exit_confirm_pending {
                    (
                        "Kaydetmeden çıkış onayı",
                        "Kaydedilmemiş değişiklikler kaybolacak. Profil dosyası değiştirilmeden çıkılsın mı?",
                        r#"<a href="about:profile-exit-confirm">Evet, kaydetmeden çık</a> <a href="about:profile-exit-cancel">Vazgeç</a>"#,
                    )
                } else {
                    let (heading, hint) = if protected {
                        ("Profil korunuyor", "Bu oturumdaki değişiklikler profile kaydedilmeyecek. Tarayıcıyı kapatın, dosyaları kontrol edin ve yeniden açın.")
                    } else {
                        ("Profil diske kaydedilemedi", "Kaydetmeyi yeniden deneyebilir veya kaydetmeden çıkabilirsiniz.")
                    };
                    (heading, hint, r#"<a href="about:profile-exit-request">Kaydetmeden çık</a>"#)
                };
                self.list_page_html(
                    "Profil kaydı",
                    heading,
                    &format!(
                        r#"<li><strong>Kaydedilemedi</strong><small>{escaped_err}</small><p>{hint}</p><div class="item-actions">{retry}{actions}</div></li>"#
                    ),
                )
            }
        }
    }


    fn about_page_html(&self, url: &str) -> String {
        if let Some(query) = Self::parse_about_history_query(url) {
            return self.history_html(&query);
        }
        match url {
            "about:blank" => {
                "<html><head><title>Yeni Sekme</title></head><body></body></html>".to_string()
            }
            "about:version" => self.about_version_html(),
            "about:history" => self.history_html(""),
            "about:downloads" => self.downloads_html(),
            "about:bookmarks" => self.bookmarks_html(),
            "about:settings" => self.settings_html(),
            "about:passwords" => self.passwords_html(),
            "about:vault" => self.vault_html(),
            "about:cookies" => self.cookies_html(),
            "about:sync" => self.sync_html(),
            "about:profile-save" => self.profile_save_html(),
            "about:extensions" => self.extensions_html(),
            _ if url.starts_with("about:extensions/") => {
                self.extension_details_html(&url["about:extensions/".len()..])
            }
            "about:devtools" => self.devtools_html(),
            "about:welcome" => self.welcome_html(),
            "about:account" | "about:profile" => self.account_html(),
            "about:search-engines" => self.search_engines_html(),
            "about:import" => self.import_html(),
            "about:import-bookmarks" => self.import_bookmarks_html(),
            "about:security" => self.security_html(),
            "about:shield" => self.shield_html(),
            "about:performance" => self.performance_html(),
            "about:permissions" => self.permissions_html(),
            _ => self.error_page_html("Bilinmeyen about sayfası", url, "Bu iç sayfa bulunamadı."),
        }
    }

    /// URL'ye git
    pub fn navigate(&mut self, url_str: &str) {
        let normalized = net::normalize_url(url_str);
        self.current_url = normalized.clone();
        self.url_bar_text = normalized.clone();
        self.loading = true;
        self.status_message = format!("{} yükleniyor...", normalized);
    }

    /// Sayfayı yükle (senkron)
    pub fn load_url_sync(&mut self, url_str: &str) {
        self.load_url_sync_with_history(url_str, true);
    }

    fn load_url_sync_without_history(&mut self, url_str: &str) {
        self.load_url_sync_with_history(url_str, false);
    }

    fn load_url_sync_with_history(&mut self, url_str: &str, update_history: bool) {
        self.navigate(url_str);

        let url = net::normalize_url(url_str);
        self.scroll_offset = 0.0;
        self.status_message = format!("{} yükleniyor...", url);

        if url.is_empty() || url == "about:welcome" {
            self.render_about_page("about:welcome", update_history);
            return;
        }

        if url.starts_with("about:") {
            self.render_about_page(&url, update_history);
            return;
        }

        if url.starts_with("file://") {
            self.load_response_result(net::load_file_url(&url), &url, update_history);
            return;
        }

        // Blocking HTTP isteği
        let response = match Self::blocking_fetch(&url) {
            Ok(resp) => resp,
            Err(e) => {
                self.status_message = format!("Hata: {}", e);
                self.loading = false;
                // Hata sayfası oluştur
                let error_html = self.error_page_html("Bağlantı Hatası", &url, &e);
                self.parse_and_render(&error_html, &url);
                self.finish_navigation(&url, update_history);
                return;
            }
        };

        self.load_response_result(Ok(response), &url, update_history);
    }

    fn load_response_result(
        &mut self,
        result: Result<net::HttpResponse, String>,
        requested_url: &str,
        update_history: bool,
    ) {
        let response = match result {
            Ok(response) => response,
            Err(e) => {
                self.status_message = format!("Hata: {}", e);
                self.loading = false;
                let error_html = self.error_page_html("Sayfa Açılamadı", requested_url, &e);
                self.parse_and_render(&error_html, requested_url);
                self.finish_navigation(requested_url, update_history);
                return;
            }
        };

        self.status_message = format!("Durum: {}", response.status);
        let final_url = response.url.clone();

        // Content-Type kontrol et
        let is_html = response
            .headers
            .get("content-type")
            .map(|ct| ct.contains("text/html") || ct.contains("text/plain"))
            .unwrap_or(true);

        if is_html || response.body.trim().starts_with('<') {
            self.parse_and_render(&response.body, &final_url);
        } else {
            // HTML değil - metin olarak göster
            let wrapped = format!(
                "<html><body><pre>{}</pre></body></html>",
                Self::escape_html(&response.body.chars().take(10000).collect::<String>())
            );
            self.parse_and_render(&wrapped, &final_url);
        }

        self.current_url = final_url;
        self.url_bar_text = self.current_url.clone();
        self.loading = false;
        let current_url = self.current_url.clone();
        self.finish_navigation(&current_url, update_history);
    }

    /// Varsayılan hoş geldin sayfasını yükle.
    pub fn load_welcome_page(&mut self) {
        self.render_about_page("about:welcome", false);
    }

    /// Blocking HTTP isteği
    fn blocking_fetch(url: &str) -> Result<net::HttpResponse, String> {
        // Tokio runtime ile blocking fetch
        let rt = tokio::runtime::Runtime::new().map_err(|e| format!("Runtime: {}", e))?;
        rt.block_on(net::fetch_url(url))
    }

    /// HTML'i parse et, stilleri uygula, layout ve render
    pub fn parse_and_render(&mut self, html_text: &str, base_url: &str) {
        self.current_url = base_url.to_string();
        self.url_bar_text = base_url.to_string();
        self.url_bar_select_all = false;

        // HTML parse et
        self.dom_tree = Some(html::parse_html_simple(html_text));

        let dom = self.dom_tree.as_ref().unwrap();

        // Sayfa başlığını bul
        self.page_title = Self::extract_title(dom);

        // Satır içi CSS'i bul
        let inline_css = Self::extract_styles(dom);
        self.stylesheet = css::parse_css(&inline_css);

        // Stilleri uygula
        self.styles = style::apply_stylesheet(dom, &self.stylesheet);

        // Layout ağacı oluştur
        self.layout_result = layout::build_layout_tree(dom, &self.styles);

        // Layout hesapla
        if let Some(ref mut layout_root) = self.layout_result {
            layout::layout_document(layout_root, 1024.0, 2000.0);
            self.last_layout_viewport = Some((1024.0, 2000.0));
        } else {
            self.last_layout_viewport = None;
        }
        self.layout_revision = self.layout_revision.wrapping_add(1);

        // Sekme başlığını güncelle
        if !self.tabs.is_empty() {
            let tab = &mut self.tabs[self.active_tab];
            tab.title = self.page_title.clone();
            tab.url = base_url.to_string();
        }
    }

    /// Çizim sırasında, boyut değişmediyse mevcut yerleşimi kullan.
    pub(crate) fn ensure_layout(&mut self, width: f32, height: f32) {
        if self.last_layout_viewport != Some((width, height)) {
            self.relayout(width, height);
        } else {
            self.viewport_height = height;
            self.clamp_scroll_offset();
        }
    }

    /// Yerleşim ağacını elle değiştiren çağıranlar aynı boyutta da yeniden hesaplatabilir.
    pub fn relayout(&mut self, viewport_width: f32, viewport_height: f32) {
        self.viewport_height = viewport_height;
        if let Some(ref mut layout_root) = self.layout_result {
            layout::layout_document(layout_root, viewport_width, viewport_height);
            self.last_layout_viewport = Some((viewport_width, viewport_height));
            self.layout_revision = self.layout_revision.wrapping_add(1);
        } else {
            self.last_layout_viewport = None;
        }
        self.clamp_scroll_offset();
    }

    /// Sayfayı kaydır (delta pixels, pozitif = aşağı)
    pub fn scroll_by(&mut self, delta: f32) {
        self.scroll_offset += delta;
        self.clamp_scroll_offset();
    }

    /// Mevcut kaydırma konumunu sayfanın geçerli sınırlarına sabitle.
    pub fn clamp_scroll_offset(&mut self) {
        let max_scroll = self.max_scroll_offset();
        self.scroll_offset = self.scroll_offset.clamp(0.0, max_scroll);
    }

    /// Maksimum kaydırma mesafesi
    pub fn max_scroll_offset(&self) -> f32 {
        if let Some(ref layout_root) = self.layout_result {
            let content_h = layout_root.dimensions.margin_box().bottom();
            let viewport_h = self.viewport_height.max(100.0);
            (content_h - viewport_h).max(0.0)
        } else {
            0.0
        }
    }

    /// Viewport'un tamamına uygulanacak canvas arka plan rengini bul.
    pub fn canvas_background_color(&self) -> Color {
        self.first_element_background("body")
            .or_else(|| self.first_element_background("html"))
            .unwrap_or(Color::WHITE)
    }

    fn first_element_background(&self, tag: &str) -> Option<Color> {
        let dom = self.dom_tree.as_ref()?;
        for node in dom.elements_by_tag(tag) {
            if let Some(style) = self.styles.get(&node.id) {
                let color = style.background_color;
                if color.a > 0.0 {
                    return Some(color);
                }
            }
        }
        None
    }

    /// URL bar metnini güncelle
    pub fn set_url_bar_text(&mut self, text: &str) {
        self.url_bar_text = text.to_string();
        self.url_bar_select_all = false;
    }

    /// URL bar'ı odakla.
    pub fn focus_url_bar(&mut self, select_all: bool) {
        self.url_bar_focused = true;
        self.url_bar_select_all = select_all;
        self.find_bar_active = false;
        self.url_bar_text = if self.current_url == "about:welcome" || self.current_url == "about:blank" {
            String::new()
        } else {
            self.current_url.clone()
        };
    }

    /// URL bar odaktan çıksın.
    pub fn blur_url_bar(&mut self) {
        self.url_bar_focused = false;
        self.url_bar_select_all = false;
        self.find_bar_active = false;
        self.url_bar_text = self.current_url.clone();
    }

    /// URL bar'a yazı ekle.
    pub fn push_url_bar_text(&mut self, text: &str) {
        if self.url_bar_select_all {
            self.url_bar_text.clear();
            self.url_bar_select_all = false;
        }
        self.url_bar_text.push_str(text);
    }

    /// URL bar'dan karakter sil.
    pub fn backspace_url_bar(&mut self) {
        if self.url_bar_select_all {
            self.url_bar_text.clear();
            self.url_bar_select_all = false;
        } else {
            self.url_bar_text.pop();
        }
    }

    /// URL bar'dan navigasyon yap
    pub fn navigate_from_url_bar(&mut self) {
        let url = self.url_bar_text.clone();
        if !url.is_empty() {
            self.scroll_offset = 0.0;
            self.load_url_sync(&url);
        }
    }

    /// Sayfa koordinatındaki link hedefini bul.
    pub fn link_at(&self, x: f32, y: f32) -> Option<String> {
        let dom = self.dom_tree.as_ref()?;
        let layout_root = self.layout_result.as_ref()?;
        let mut link_targets = HashMap::new();
        Self::collect_link_targets(dom, None, &mut link_targets);
        Self::hit_test_link(layout_root, x, y, &link_targets)
            .map(|href| net::resolve_url(&self.current_url, &href))
    }

    /// HTML'den başlık çıkar
    fn extract_title(dom: &Node) -> String {
        if let Some(title_node) = dom.get_element_by_id("title") {
            let text = title_node.text_content().trim().to_string();
            if !text.is_empty() {
                return text;
            }
        }

        // title tag'ini ara
        let titles: Vec<&Node> = dom.elements_by_tag("title");
        if let Some(title) = titles.first() {
            let text = title.text_content().trim().to_string();
            if !text.is_empty() {
                return text;
            }
        }

        // h1 tag'ini ara
        let h1s: Vec<&Node> = dom.elements_by_tag("h1");
        if let Some(h1) = h1s.first() {
            let text = h1.text_content().trim().to_string();
            if !text.is_empty() {
                return text;
            }
        }

        "OxiBrowser".to_string()
    }

    /// Satır içi CSS stillerini çıkar
    fn extract_styles(dom: &Node) -> String {
        let mut css_text = String::new();
        let styles: Vec<&Node> = dom.elements_by_tag("style");
        for style_node in &styles {
            css_text.push_str(&style_node.text_content());
            css_text.push('\n');
        }
        css_text
    }

    /// Sayfayı yenile
    pub fn refresh(&mut self) {
        let url = self.current_url.clone();
        if !url.is_empty() {
            self.load_url_sync_without_history(&url);
        }
    }

    /// Geri git
    pub fn go_back(&mut self) -> bool {
        if self.tabs.is_empty() {
            return false;
        }
        let tab = &mut self.tabs[self.active_tab];
        if tab.history_pos > 0 {
            tab.history_pos -= 1;
            let url = tab.history[tab.history_pos].clone();
            self.load_url_sync_without_history(&url);
            true
        } else {
            false
        }
    }

    /// İleri git
    pub fn go_forward(&mut self) -> bool {
        if self.tabs.is_empty() {
            return false;
        }
        let tab = &mut self.tabs[self.active_tab];
        if tab.history_pos < tab.history.len().saturating_sub(1) {
            tab.history_pos += 1;
            let url = tab.history[tab.history_pos].clone();
            self.load_url_sync_without_history(&url);
            true
        } else {
            false
        }
    }

    /// Sekmeyi kapat
    pub fn close_tab(&mut self, index: usize) {
        if index < self.tabs.len() && self.tabs.len() > 1 {
            let removed = self.tabs.remove(index);
            self.tab_mru.retain(|&existing| existing != removed.id);
            self.shield.clear_tab(removed.id);
            if index < self.active_tab {
                self.active_tab -= 1;
            }
            if self.active_tab >= self.tabs.len() {
                self.active_tab = self.tabs.len() - 1;
            }
            self.expand_active_tab_group();
            if let Some(id) = self.active_tab_id() {
                self.record_tab_mru(id);
            }
            self.reload_active_tab_without_history();
        }
    }

    /// Sıradaki sekmeye geç.
    pub fn switch_to_next_tab(&mut self) {
        if self.tabs.len() > 1 {
            self.active_tab = (self.active_tab + 1) % self.tabs.len();
            self.expand_active_tab_group();
            if let Some(id) = self.active_tab_id() {
                self.record_tab_mru(id);
            }
            self.reload_active_tab_without_history();
        }
    }

    fn reload_active_tab_without_history(&mut self) {
        if let Some(tab) = self.tabs.get(self.active_tab) {
            let url = tab.url.clone();
            self.load_url_sync_without_history(&url);
        }
    }

    fn finish_navigation(&mut self, url: &str, update_history: bool) {
        self.current_url = url.to_string();
        self.url_bar_text = url.to_string();
        self.url_bar_select_all = false;
        self.loading = false;

        if self.tabs.is_empty() {
            return;
        }

        let tab = &mut self.tabs[self.active_tab];
        tab.url = url.to_string();
        tab.loading = false;
        if !self.page_title.trim().is_empty() {
            tab.title = self.page_title.clone();
        }

        if update_history {
            let already_current = tab
                .history
                .get(tab.history_pos)
                .map(|current| current == url)
                .unwrap_or(false);
            if !already_current {
                tab.history.truncate(tab.history_pos + 1);
                tab.history.push(url.to_string());
                tab.history_pos = tab.history.len().saturating_sub(1);
            }
        }
    }

    fn render_about_page(&mut self, url: &str, update_history: bool) {
        let html = self.about_page_html(url);

        self.status_message = "Hazır".to_string();
        self.parse_and_render(&html, url);
        self.finish_navigation(url, update_history);
    }

    fn collect_link_targets(
        node: &Node,
        current_href: Option<String>,
        targets: &mut HashMap<crate::dom::NodeId, String>,
    ) {
        let href = match node.as_element() {
            Some(el) if el.tag_name == "a" => el
                .attributes
                .get("href")
                .filter(|href| !href.trim().is_empty())
                .cloned()
                .or(current_href),
            _ => current_href,
        };

        if let Some(ref href) = href {
            targets.insert(node.id, href.clone());
        }

        for child in &node.children {
            Self::collect_link_targets(child, href.clone(), targets);
        }
    }

    fn hit_test_link(
        layout_box: &LayoutBox,
        x: f32,
        y: f32,
        targets: &HashMap<crate::dom::NodeId, String>,
    ) -> Option<String> {
        for child in layout_box.children.iter().rev() {
            if let Some(url) = Self::hit_test_link(child, x, y, targets) {
                return Some(url);
            }
        }

        let rect = layout_box.dimensions.border_box();
        if rect.contains(x, y) {
            return targets.get(&layout_box.node_id).cloned();
        }

        None
    }

    fn internal_nav_script() -> &'static str {
        r#"<script>
document.addEventListener('click', function (e) {
  var a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
  if (!a) return;
  var href = a.getAttribute('href') || '';
  if (href.indexOf('about:') === 0 && window.ipc && window.ipc.postMessage) {
    e.preventDefault();
    window.ipc.postMessage(JSON.stringify({ kind: 'internal-nav', url: href }));
  }
}, true);
</script>"#
    }

    fn search_engine_label(&self) -> &'static str {
        let tmpl = self.profile.data.settings.default_search_url.to_ascii_lowercase();
        if tmpl.contains("duckduckgo") {
            "DuckDuckGo"
        } else if tmpl.contains("bing.com") {
            "Bing"
        } else if tmpl.contains("yahoo.com") {
            "Yahoo"
        } else {
            "Google"
        }
    }

    fn welcome_html(&self) -> String {
        let settings = &self.profile.data.settings;
        let engine_label = self.search_engine_label();
        let placeholder = format!("{engine_label} ile arayın veya adres yazın");

        let (adblock_pill_cls, adblock_pill_text) = if !settings.adblock_ubol_enabled {
            if self.shield.enabled {
                ("status-pill", "uBOL kapalı · OxiShield Aktif")
            } else {
                ("status-pill status-pill-muted", "Reklam Kalkanı: Kapalı")
            }
        } else {
            match &self.ubol_status {
                crate::adblock::UbolStatus::Installed(_) => {
                    if self.shield.enabled {
                        ("status-pill", "uBlock Origin Lite")
                    } else {
                        ("status-pill", "uBOL · OxiShield Kapalı")
                    }
                }
                crate::adblock::UbolStatus::Installing => {
                    if self.shield.enabled {
                        ("status-pill", "OxiShield · uBOL kuruluyor")
                    } else {
                        ("status-pill status-pill-muted", "OxiShield Kapalı · uBOL kuruluyor")
                    }
                }
                _ => {
                    if self.shield.enabled {
                        ("status-pill", "OxiShield Aktif")
                    } else {
                        ("status-pill status-pill-muted", "OxiShield Kapalı")
                    }
                }
            }
        };
        let dns_badge = settings.dns_provider.short_badge_tr();
        let dns_pill_cls = if settings.dns_provider == crate::dns::DnsProvider::System {
            "status-pill status-pill-muted"
        } else {
            "status-pill"
        };
        let total_blocked_trackers = self
            .shield
            .subresource_blocked
            .saturating_add(self.shield.js_tracker_cookies_blocked)
            .saturating_add(self.visible_purge_count());
        let (cookie_pill_cls, cookie_pill_text) =
            if settings.cookie_policy == crate::cookies::CookiePolicyMode::AllowAll {
                (
                    "status-pill status-pill-muted",
                    "Çerez Koruması: Kapalı".to_string(),
                )
            } else if total_blocked_trackers > 0 {
                (
                    "status-pill",
                    format!("İzleyici Engeli: {total_blocked_trackers}"),
                )
            } else {
                ("status-pill", "Çerez Koruması: Aktif".to_string())
            };

        // Speed dial: önce kullanıcının http/https yer imleri (en fazla 8), azsa temiz varsayılanlarla tamamla
        let palette = [
            "#0f766e", "#2563eb", "#dc2626", "#7c3aed",
            "#ea580c", "#16a34a", "#0284c7", "#475569",
        ];
        let mut tiles: Vec<(String, String)> = Vec::new();
        let mut seen_urls = std::collections::HashSet::new();
        for bm in &self.profile.data.bookmarks {
            let trimmed = bm.url.trim();
            if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
                continue;
            }
            if seen_urls.insert(trimmed.to_ascii_lowercase()) {
                tiles.push((bm.title.trim().to_string(), trimmed.to_string()));
                if tiles.len() >= 8 {
                    break;
                }
            }
        }
        if tiles.len() < 4 {
            for (title, url) in [
                ("Google", "https://www.google.com/"),
                ("YouTube", "https://www.youtube.com/"),
                ("GitHub", "https://github.com/"),
                ("Wikipedia", "https://tr.wikipedia.org/"),
            ] {
                if seen_urls.insert(url.to_ascii_lowercase()) {
                    tiles.push((title.to_string(), url.to_string()));
                    if tiles.len() >= 4 {
                        break;
                    }
                }
            }
        }

        let mut grid_html = String::new();
        for (idx, (title, url)) in tiles.iter().enumerate() {
            let host = url::Url::parse(url)
                .ok()
                .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
                .unwrap_or_else(|| url.clone());
            let display_title = if title.is_empty() { host.clone() } else { title.clone() };
            let monogram: String = display_title
                .chars()
                .next()
                .unwrap_or('•')
                .to_uppercase()
                .to_string();
            let color = palette[idx % palette.len()];
            grid_html.push_str(&format!(
                r#"<a class="shortcut-tile" href="{url}"><span class="shortcut-icon" style="background:{color};">{mono}</span><span class="shortcut-title">{title}</span><span class="shortcut-host">{host}</span></a>"#,
                url = Self::escape_html(url),
                color = color,
                mono = Self::escape_html(&monogram),
                title = Self::escape_html(&display_title),
                host = Self::escape_html(&host),
            ));
        }

        let start_script = r#"<script>
(function () {
  var clk = document.getElementById('oxi-clock');
  function tick() {
    if (!clk) return;
    var d = new Date();
    var hh = String(d.getHours()).padStart(2, '0');
    var mm = String(d.getMinutes()).padStart(2, '0');
    clk.textContent = hh + ':' + mm;
  }
  tick();
  setInterval(tick, 30000);
  var form = document.getElementById('start-search-form');
  var inp = document.getElementById('start-search-input');
  if (form) {
    form.addEventListener('submit', function (e) {
      e.preventDefault();
      var q = inp ? inp.value.trim() : '';
      if (q && window.ipc && window.ipc.postMessage) {
        window.ipc.postMessage(JSON.stringify({ kind: 'start-search', text: q }));
      }
    });
  }
})();
</script>"#;

        format!(
            r#"<!DOCTYPE html>
<html>
<head>
    <meta charset="utf-8">
    <title>Yeni Sekme</title>
    <style>{css}</style>
</head>
<body>
    <div class="start-shell">
        <div class="start-top">
            <div class="start-brand">
                <span class="start-logo">O</span>
                <span class="start-wordmark">OxiBrowser</span>
                <span class="start-clock" id="oxi-clock"></span>
            </div>
            <div class="start-pills">
                <a class="{adblock_pill_cls}" href="about:settings">{adblock_pill_text}</a>
                <a class="{cookie_pill_cls}" href="about:settings">{cookie_pill_text}</a>
                <a class="{dns_pill_cls}" href="about:settings">DNS: {dns_badge}</a>
            </div>
        </div>
        <div class="start-hero">
            <h1 class="start-greeting">Nereye gitmek istersiniz?</h1>
            <form class="search-form" id="start-search-form" autocomplete="off">
                <input id="start-search-input" type="text" placeholder="{placeholder}" autofocus>
                <button type="submit">Ara</button>
            </form>
        </div>
        <div class="shortcut-grid">{grid_html}</div>
        <div class="start-footer">
            <a href="about:history">Geçmiş</a>
            <a href="about:downloads">İndirilenler</a>
            <a href="about:bookmarks">Yer İmleri</a>
            <a href="about:settings">Ayarlar</a>
        </div>
    </div>
    {script}
    {start_script}
</body>
</html>"#,
            css = crate::page_styles::welcome_css(),
            adblock_pill_cls = adblock_pill_cls,
            adblock_pill_text = Self::escape_html(adblock_pill_text),
            cookie_pill_cls = cookie_pill_cls,
            cookie_pill_text = Self::escape_html(&cookie_pill_text),
            dns_pill_cls = dns_pill_cls,
            dns_badge = Self::escape_html(dns_badge),
            placeholder = Self::escape_html(&placeholder),
            grid_html = grid_html,
            script = Self::internal_nav_script(),
            start_script = start_script,
        )
    }

    fn history_html(&self, query: &str) -> String {
        let now = now_secs();
        let q_trimmed = query.trim();
        let q_lc = q_trimmed.to_lowercase();
        let mut items = String::new();
        let mut current_group: Option<String> = None;
        let mut rendered = 0usize;

        for (idx, entry) in self.profile.data.history.iter().enumerate().rev() {
            if !q_lc.is_empty()
                && !entry.title.to_lowercase().contains(&q_lc)
                && !entry.url.to_lowercase().contains(&q_lc)
            {
                continue;
            }
            let day_label = format_history_day_label(entry.visited_at, now);
            if current_group.as_deref() != Some(day_label.as_str()) {
                items.push_str(&format!(
                    r#"<li class="group-hdr">{}</li>"#,
                    Self::escape_html(&day_label)
                ));
                current_group = Some(day_label);
            }
            items.push_str(&format!(
                r#"<li><a href="{url}">{title}</a><small>{url}</small><div class="item-actions"><a href="about:delete-history-{idx}">Sil</a></div></li>"#,
                title = Self::escape_html(&entry.title),
                url = Self::escape_html(&entry.url),
                idx = idx
            ));
            rendered += 1;
            if rendered >= 500 {
                break;
            }
        }
        if rendered == 0 {
            let empty_msg = if q_trimmed.is_empty() {
                "Henüz geçmiş yok."
            } else {
                "Aramanızla eşleşen geçmiş kaydı yok."
            };
            items.push_str(&format!("<li>{empty_msg}</li>"));
        }

        let reset_link = if q_trimmed.is_empty() {
            String::new()
        } else {
            r#"<a href="about:history">Aramayı temizle</a>"#.to_string()
        };
        let controls = format!(
            r#"<div class="toolbar-row"><input id="history-search" type="search" value="{q}" placeholder="Geçmişte ara (başlık veya URL)"><button id="history-search-btn" class="btn-primary" type="button">Ara</button>{reset_link}<a href="about:clear-history-hour">Son 1 saati temizle</a><a href="about:clear-history-today">Bugünü temizle</a><a href="about:clear-history-all">Tümünü temizle</a></div>"#,
            q = Self::escape_html(q_trimmed),
            reset_link = reset_link
        );
        let search_script = r#"<script>
(function () {
  var inp = document.getElementById('history-search');
  var btn = document.getElementById('history-search-btn');
  function go() {
    var q = inp ? inp.value.trim() : '';
    var target = q ? ('about:history?q=' + encodeURIComponent(q)) : 'about:history';
    if (window.ipc && window.ipc.postMessage) {
      window.ipc.postMessage(JSON.stringify({ kind: 'internal-nav', url: target }));
    }
  }
  if (btn) btn.addEventListener('click', go);
  if (inp) inp.addEventListener('keydown', function (e) { if (e.key === 'Enter') go(); });
})();
</script>"#;
        self.list_page_html_with_extra(
            "Geçmiş",
            "Ziyaret edilen sayfalar (en yeni 500 kayıt, gizli sekmeler kaydedilmez)",
            &controls,
            &items,
            search_script,
        )
    }

    fn downloads_html(&self) -> String {
        let mut items = String::new();
        for (idx, item) in self.profile.data.downloads.iter().enumerate().rev() {
            let live = self.live_download_snapshot_for_index(idx, item);
            let desc = Self::describe_download_row(idx, item, live);
            let (file_name, folder) = download_display_parts(item);
            let risk = crate::site_security::assess_download_risk(&item.url, &file_name);
            let risk_badge = format!(
                r#"<span class="{}">{}</span>"#,
                risk.badge_class,
                Self::escape_html(risk.label_tr)
            );
            let risk_note = if risk.level != crate::site_security::DownloadRiskLevel::Safe {
                format!(
                    r#"<small style="color:#b45309;">Güvenlik notu: {}</small>"#,
                    Self::escape_html(risk.reason)
                )
            } else {
                String::new()
            };
            let key_escaped = Self::escape_html(&desc.key);
            let show_link = if desc.can_show {
                format!(r#"<a href="about:show-download-{key_escaped}">Klasörde göster</a>"#)
            } else {
                String::new()
            };
            let cancel_btn = if desc.show_cancel {
                format!(
                    r#"<button type="button" class="dl-cancel-btn" data-cancel-op="{}" data-action-key="{key_escaped}">İptal et</button>"#,
                    desc.op_id
                )
            } else {
                String::new()
            };
            let reason_html = match desc.reason_text {
                Some(reason) => format!(
                    r#"<small class="dl-reason">Neden: {}</small>"#,
                    Self::escape_html(reason)
                ),
                None => r#"<small class="dl-reason" hidden></small>"#.to_string(),
            };
            let progress_html = {
                let hidden_attr = if desc.show_progress { "" } else { " hidden" };
                let bar_html = match desc.progress_pct {
                    Some(pct) => format!(r#"<progress max="100" value="{pct}"></progress>"#),
                    None => "<progress></progress>".to_string(),
                };
                format!(
                    r#"<div class="dl-progress"{hidden_attr}>{bar_html}<small class="dl-progress-text">{}</small></div>"#,
                    Self::escape_html(&desc.progress_text)
                )
            };
            items.push_str(&format!(
                r#"<li data-download="{filter}" data-key="{key_escaped}" data-op-id="{op_id}"><strong>{file_name} <span class="dl-badge {badge_cls}">{state}</span> {risk_badge}</strong><small>Klasör: {folder}</small>{reason_html}{progress_html}{risk_note}<small><a href="{url}">{url}</a></small><div class="item-actions">{show_link}{cancel_btn}<a href="about:delete-download-{key_escaped}">Kayıttan kaldır</a></div></li>"#,
                filter = desc.state_filter,
                op_id = desc.op_id,
                file_name = Self::escape_html(&file_name),
                badge_cls = desc.badge_cls,
                state = desc.badge_text,
                risk_badge = risk_badge,
                folder = Self::escape_html(&folder),
                url = Self::escape_html(&item.url),
            ));
        }
        if items.is_empty() {
            items.push_str("<li>Henüz indirme yok.</li>");
        }
        let controls = format!(
            r#"<div class="toolbar-row">
                <input type="search" id="download-search" placeholder="Dosya, klasör veya adres ara" aria-label="İndirmelerde ara">
                <select id="download-state" aria-label="İndirme durumu">
                    <option value="">Tüm durumlar</option><option value="active">İndiriliyor</option>
                    <option value="complete">Tamamlandı</option><option value="failed">Başarısız</option>
                </select>
                <a href="about:clear-completed-downloads">Tamamlananları listeden kaldır</a>
            </div><p role="status">{status}</p><p id="download-empty" hidden role="status">Eşleşen indirme yok.</p>
            <p id="download-update" hidden role="status">İndirmeler değişti. <a href="about:refresh-downloads">Listeyi yenile</a></p>"#,
            status = if self.status_message.starts_with("Gizli indirme") {
                String::new()
            } else {
                Self::escape_html(&self.status_message)
            }
        );
        self.list_page_html_with_extra(
            "İndirilenler",
            "Listeden kaldırmak diskteki dosyayı silmez ve devam eden indirmeyi durdurmaz.",
            &controls,
            &items,
            include_str!("browser/download_filter.html"),
        )
    }

    fn escape_json_for_html_script(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        for ch in raw.chars() {
            match ch {
                '<' => out.push_str("\\u003c"),
                '>' => out.push_str("\\u003e"),
                '&' => out.push_str("\\u0026"),
                '\'' => out.push_str("\\u0027"),
                '\u{2028}' => out.push_str("\\u2028"),
                '\u{2029}' => out.push_str("\\u2029"),
                _ => out.push(ch),
            }
        }
        out
    }

    fn bookmarks_html(&self) -> String {
        let mut folders: Vec<String> = Vec::new();
        let mut seen_folders: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for bm in &self.profile.data.bookmarks {
            let f = bm.folder.trim();
            if !f.is_empty() && seen_folders.insert(f) {
                folders.push(f.to_string());
            }
        }
        folders.sort_by(|a, b| {
            crate::bookmarks_html::fold_turkish_search(a)
                .cmp(&crate::bookmarks_html::fold_turkish_search(b))
        });

        let mut folder_options = String::from(
            r#"<option value="__ALL__">Tüm klasörler</option><option value="">Klasörsüz</option>"#,
        );
        let mut datalist_options = String::new();
        for f in &folders {
            let ef = Self::escape_html(f);
            folder_options.push_str(&format!(r#"<option value="{ef}">{ef}</option>"#));
            datalist_options.push_str(&format!(r#"<option value="{ef}"></option>"#));
        }

        let feedback_html = match &self.bookmark_ui_feedback {
            Some((true, msg)) => format!(
                r#"<div class="bm-banner bm-banner-ok" role="status">{}</div>"#,
                Self::escape_html(msg)
            ),
            Some((false, msg)) => format!(
                r#"<div class="bm-banner bm-banner-err" role="alert">{}</div>"#,
                Self::escape_html(msg)
            ),
            None => String::new(),
        };

        let preview_html = if let Some(preview) = self.bookmark_import_preview.as_ref().filter(|p| Some(p.tab_id) == self.active_tab_id()) {
            let mut flatten_list = String::new();
            if !preview.flattened_folders.is_empty() {
                flatten_list.push_str("<p style=\"margin:8px 0 4px 0;color:#78350f;\"><strong>İç içe klasörler tek seviyeye düzleştirilecek:</strong></p><ul>");
                for (orig, flat) in preview.flattened_folders.iter().take(50) {
                    flatten_list.push_str(&format!(
                        "<li>{} &rarr; <strong>{}</strong></li>",
                        Self::escape_html(orig),
                        Self::escape_html(flat)
                    ));
                }
                if preview.flattened_folders.len() > 50 {
                    flatten_list.push_str(&format!(
                        "<li>... ve {} klasör yolu daha</li>",
                        preview.flattened_folders.len() - 50
                    ));
                }
                flatten_list.push_str("</ul>");
            }
            let confirm_disabled = if preview.items.is_empty() {
                " disabled"
            } else {
                ""
            };
            format!(
                r#"<section class="bm-preview" aria-label="HTML içe aktarma önizlemesi">
                    <strong>HTML içe aktarma önizlemesi:</strong> {add} eklenecek, {dup} tekrar atlandı, {unsafe_n} güvensiz/desteklenmeyen adres atlandı.
                    {flatten_list}
                    <div class="bm-actions" style="margin-top:8px;">
                        <button type="button" id="bm-import-confirm" class="bm-btn bm-btn-primary"{confirm_disabled}>İçe aktarmayı onayla</button>
                        <button type="button" id="bm-import-cancel" class="bm-btn">İptal</button>
                    </div>
                </section>"#,
                add = preview.items.len(),
                dup = preview.skipped_duplicate,
                unsafe_n = preview.skipped_unsafe,
            )
        } else {
            String::new()
        };

        let undo_hidden = if self.last_bookmark_undo.is_some() {
            ""
        } else {
            " hidden"
        };

        #[derive(Serialize)]
        struct BmRowJson<'a> {
            id: String,
            title: &'a str,
            url: &'a str,
            folder: &'a str,
        }
        let rows_json: Vec<BmRowJson<'_>> = self
            .profile
            .data
            .bookmarks
            .iter()
            .rev()
            .map(|b| BmRowJson {
                id: b.id.to_string(),
                title: &b.title,
                url: &b.url,
                folder: b.folder.trim(),
            })
            .collect();
        let serialized_rows = serde_json::to_string(&rows_json).unwrap_or_else(|_| "[]".to_string());
        let safe_json = Self::escape_json_for_html_script(&serialized_rows);

        let mut initial_items = String::new();
        for bookmark in self.profile.data.bookmarks.iter().rev().take(100) {
            let esc_title = Self::escape_html(&bookmark.title);
            let esc_url = Self::escape_html(&bookmark.url);
            let folder_chip = if bookmark.folder.trim().is_empty() {
                String::new()
            } else {
                format!(
                    r#"<span class="bm-folder-chip">{}</span>"#,
                    Self::escape_html(bookmark.folder.trim())
                )
            };
            let title_node = if crate::chrome_menu::is_safe_bookmark_url(&bookmark.url) {
                format!(r#"<a href="{esc_url}">{esc_title}</a>"#)
            } else {
                format!(r#"<strong>{esc_title}</strong>"#)
            };
            initial_items.push_str(&format!(
                r#"<li class="bm-row" data-bm-id="{id}"><div class="bm-row-top"><div class="bm-row-main">{title_node}{folder_chip}<small>{esc_url}</small></div></div></li>"#,
                id = bookmark.id,
            ));
        }

        let total = self.profile.data.bookmarks.len();
        let empty_hidden = if total == 0 { "" } else { " hidden" };
        let controls = format!(
            r#"<div id="bm-app" data-rev="{rev}">
                {feedback_html}
                {preview_html}
                <div class="bm-toolbar">
                    <input id="bm-search" type="search" aria-label="Yer imlerinde ara" placeholder="Başlık, adres veya klasörde ara (/)">
                    <select id="bm-folder-filter" aria-label="Klasöre göre filtrele">{folder_options}</select>
                    <button type="button" id="bm-add-toggle" class="bm-btn bm-btn-primary">Yeni yer imi</button>
                    <button type="button" id="bm-undo-btn" class="bm-btn"{undo_hidden} aria-label="Son işlemi geri al">Geri al</button>
                    <button type="button" id="bm-import-btn" class="bm-btn">HTML içe aktar</button>
                    <button type="button" id="bm-export-btn" class="bm-btn">HTML dışa aktar</button>
                </div>
                <datalist id="bm-folders-datalist">{datalist_options}</datalist>
                <section id="bm-add-card" class="bm-form-card" hidden aria-label="Yeni yer imi ekle">
                    <form id="bm-add-form">
                        <div class="bm-fields">
                            <label>Başlık<input id="bm-new-title" type="text" maxlength="200" required placeholder="Örnek Site"></label>
                            <label>Adres (http/https)<input id="bm-new-url" type="url" maxlength="2048" required placeholder="https://ornek.com"></label>
                            <label>Klasör (tek seviye)<input id="bm-new-folder" type="text" maxlength="120" list="bm-folders-datalist" placeholder="Klasörsüz"></label>
                        </div>
                        <div class="bm-actions">
                            <button type="submit" id="bm-add-submit" class="bm-btn bm-btn-primary">Ekle</button>
                            <button type="button" id="bm-add-cancel" class="bm-btn">İptal</button>
                        </div>
                    </form>
                </section>
                <div class="bm-meta-row">
                    <span id="bm-count">{total} yer imi</span>
                    <span>Kısayollar: / ara · Ctrl+Z geri al · Esc iptal</span>
                </div>
                <p id="bm-live-status" class="bm-meta-row" role="status" aria-live="polite" style="margin:0 0 6px 0;"></p>
                <p id="bm-empty"{empty_hidden} role="status">Gösterilecek yer imi yok.</p>
            </div>"#,
            rev = self.bookmarks_rev,
        );
        let extra_script = format!(
            r#"<div class="bm-more-wrap"><button type="button" id="bm-more-btn" class="bm-btn" hidden>Daha fazla göster</button></div>
            <script id="bm-data" type="application/json">{safe_json}</script>
            {ui_asset}"#,
            ui_asset = include_str!("browser/bookmarks_ui.html")
        );
        self.list_page_html_with_extra(
            "Yer İmleri",
            "Kaydedilen sayfaları arayın, düzenleyin, tek seviyeli klasörlere taşıyın ve HTML olarak aktarın.",
            &controls,
            &initial_items,
            &extra_script,
        )
    }

    fn settings_html(&self) -> String {
        let settings = &self.profile.data.settings;
        let profile = self.user_profile();
        let avatar_color = format!("#{:06X}", profile.avatar_color);
        let current_home_label = if settings.home_url == "about:welcome" {
            "OxiBrowser Giriş Sayfası".to_string()
        } else {
            settings.home_url.clone()
        };
        let home_input_val = if settings.home_url == "about:welcome" {
            ""
        } else {
            settings.home_url.as_str()
        };
        let newtab_label = if settings.new_tab_uses_home {
            "Yeni sekme ana sayfayı açar (Giriş Sayfasına dön)"
        } else {
            "Yeni sekme Giriş Sayfasını açar (Ana sayfayı açması için tıkla)"
        };

        let active_engine = self.search_engine_label();
        let mut search_pills = String::new();
        for (key, label) in [
            ("google", "Google"),
            ("duckduckgo", "DuckDuckGo"),
            ("bing", "Bing"),
            ("yahoo", "Yahoo"),
        ] {
            let cls = if active_engine == label {
                "pill-link pill-active"
            } else {
                "pill-link"
            };
            search_pills.push_str(&format!(
                r#"<a class="{cls}" href="about:set-search-{key}">{label}</a>"#
            ));
        }

        let ubol_badge = match &self.ubol_status {
            crate::adblock::UbolStatus::Installed(meta) => format!(
                r#"<span class="badge-ok">uBlock Origin Lite v{} kurulu</span>"#,
                Self::escape_html(&meta.version)
            ),
            crate::adblock::UbolStatus::Installing => {
                r#"<span class="badge-warn">uBlock Origin Lite indiriliyor...</span>"#.to_string()
            }
            crate::adblock::UbolStatus::NotInstalled => {
                if self.shield.enabled {
                    r#"<span class="badge-warn">uBOL henüz kurulmadı (OxiShield aktif)</span>"#.to_string()
                } else {
                    r#"<span class="badge-warn">uBOL henüz kurulmadı (OxiShield kapalı)</span>"#.to_string()
                }
            }
            crate::adblock::UbolStatus::Error(err) => format!(
                r#"<span class="badge-err">uBOL hatası: {}</span>"#,
                Self::escape_html(err)
            ),
        };
        let adblock_state_badge = if settings.adblock_ubol_enabled {
            r#"<span class="badge-ok">Açık</span>"#
        } else {
            r#"<span class="badge-err">Kapalı</span>"#
        };
        let shield_state = if self.shield.enabled { "Açık" } else { "Kapalı" };
        let https_state = if self.shield.https_only { "Açık" } else { "Kapalı" };

        let mut dns_pills = String::new();
        for provider in crate::dns::DnsProvider::ALL {
            let cls = if settings.dns_provider == provider {
                "pill-link pill-active"
            } else {
                "pill-link"
            };
            dns_pills.push_str(&format!(
                r#"<a class="{cls}" href="about:set-dns-{key}">{label}</a>"#,
                key = provider.key(),
                label = Self::escape_html(provider.label_tr()),
            ));
        }

        let mut cookie_policy_pills = String::new();
        for mode in crate::cookies::CookiePolicyMode::ALL {
            let cls = if settings.cookie_policy == mode {
                "pill-link pill-active"
            } else {
                "pill-link"
            };
            cookie_policy_pills.push_str(&format!(
                r#"<a class="{cls}" href="about:set-cookie-policy-{key}">{label}</a>"#,
                key = mode.key(),
                label = Self::escape_html(mode.label_tr()),
            ));
        }
        let cookie_counts = crate::cookies::summarize_by_category(&self.profile.data.cookies);
        let cookie_policy_badge = match settings.cookie_policy {
            crate::cookies::CookiePolicyMode::AllowAll => r#"<span class="badge-err">Kapalı</span>"#,
            crate::cookies::CookiePolicyMode::StandardBlockTrackers => {
                r#"<span class="badge-ok">Aktif</span>"#
            }
            crate::cookies::CookiePolicyMode::EssentialOnly => {
                r#"<span class="badge-warn">Sıkı</span>"#
            }
        };
        let autopurge_label = if settings.auto_purge_tracker_cookies {
            "Otomatik temizlik: Açık (kapat)"
        } else {
            "Otomatik temizlik: Kapalı (aç)"
        };

        let eff_dl_dir = self.effective_download_dir();
        let eff_dl_str = eff_dl_dir.display().to_string();
        let dl_is_custom = settings.download_dir.is_some();

        let mut toolbar_pin_pills = String::new();
        for action in crate::navbar::QuickAction::ALL {
            let pinned = settings.toolbar_pins.is_pinned(action);
            let cls = if pinned {
                "pill-link pill-active"
            } else {
                "pill-link"
            };
            let mark = if pinned { "✓" } else { "○" };
            let state_text = if pinned { "Sabit" } else { "Gizli" };
            toolbar_pin_pills.push_str(&format!(
                r#"<a class="{cls}" aria-pressed="{pressed}" href="about:action/toggle-toolbar-pin/{key}">{mark} {label} ({shortcut}) — {state_text}</a>"#,
                pressed = if pinned { "true" } else { "false" },
                key = action.key(),
                label = Self::escape_html(action.label_tr()),
                shortcut = Self::escape_html(action.shortcut()),
            ));
        }

        let status_banner = format!(
            r#"<div class="toolbar-row"><small style="margin:0;">{}</small></div>"#,
            Self::escape_html(&self.status_message)
        );

        let items = format!(
            r#"
            <li class="section-hdr">Görünüm</li>
            <li>
                <strong>Tema: {theme_label}</strong>
                <div class="pill-row">
                    <a class="pill-link {cls_theme_system}" href="about:action/set-theme/system">Sistem</a>
                    <a class="pill-link {cls_theme_light}" href="about:action/set-theme/light">Açık</a>
                    <a class="pill-link {cls_theme_dark}" href="about:action/set-theme/dark">Koyu</a>
                </div>
                <div class="item-actions"><a href="about:action/toggle-vertical-tabs">{vertical_tabs_label}</a><a href="about:action/toggle-ctrl-tab-mru">{ctrl_tab_mru_label}</a></div>
            </li>
            <li>
                <strong>Araç çubuğu kısayolları</strong>
                <small>Sabitlenen simgeler adres çubuğunun sağında görünür. Dar pencerede sığmayan ikincil simgeler Diğer menüsüne (⋮) taşınır.</small>
                <div class="pill-row">{toolbar_pin_pills}</div>
                <div class="item-actions"><a href="about:action/reset-toolbar-pins">Varsayılanlara döndür</a></div>
            </li>
            <li class="section-hdr">Başlangıç ve Ana Sayfa</li>
            <li>
                <strong>Mevcut ana sayfa: {home_label}</strong>
                <div class="pill-row">
                    <a class="pill-link {cls_welcome}" href="about:set-home?url=about%3Awelcome">Giriş Sayfası</a>
                    <a class="pill-link {cls_google}" href="about:set-home?url=https%3A%2F%2Fwww.google.com%2F">Google</a>
                    <a class="pill-link {cls_ddg}" href="about:set-home?url=https%3A%2F%2Fduckduckgo.com%2F">DuckDuckGo</a>
                    <a class="pill-link {cls_yt}" href="about:set-home?url=https%3A%2F%2Fwww.youtube.com%2F">YouTube</a>
                </div>
                <div class="toolbar-row" style="margin-top:10px;margin-bottom:4px;">
                    <input id="home-url-input" type="text" value="{home_input_val}" placeholder="https://ornek.com">
                    <button id="home-url-save" class="btn-primary" type="button">Ana Sayfayı Kaydet</button>
                </div>
                <div class="item-actions"><a href="about:toggle-newtab-home">{newtab_label}</a></div>
            </li>
            <li class="section-hdr">Arama Motoru</li>
            <li>
                <strong>Varsayılan arama motoru: {active_engine}</strong>
                <div class="pill-row">{search_pills}</div>
            </li>
            <li class="section-hdr">Reklam Engelleyici (uBlock Origin Lite + OxiShield)</li>
            <li>
                <strong>Durum: {adblock_state_badge} {ubol_badge}</strong>
                <small>OxiShield: {shield_state} · Engellenen istek: {blocked_count} · HTTPS-Only modu: {https_state}. uBlock Origin Lite (GPL-3.0) resmi GitHub sürümünden kullanıcı profiline bağımsız MV3 uzantısı olarak indirilir.</small>
                <div class="item-actions">
                    <a href="about:adblock-toggle">Reklam engelleyiciyi aç / kapat</a>
                    <a href="about:adblock-install">uBlock Origin Lite kur / güncelle</a>
                    <a href="about:shield-https-toggle">HTTPS-Only aç / kapat</a>
                </div>
            </li>
            <li class="section-hdr">Çerez ve İzleyici Koruması</li>
            <li>
                <strong>Aktif politika: {cookie_policy_label} {cookie_policy_badge}</strong>
                <div class="pill-row">{cookie_policy_pills}</div>
                <small>Zorunlu: {cookie_essential} · İşlevsel: {cookie_functional} · İzleyici: {cookie_tracker}</small>
                <small>Temizlenen izleyici çerezi: {tracker_cookies_purged} · Engellenen izleyici isteği: {subresource_blocked} · Engellenen JS izleyici çerezi: {js_tracker_cookies_blocked}</small>
                <div class="item-actions">
                    <a href="about:toggle-cookie-autopurge">{autopurge_label}</a>
                    <a href="about:purge-tracker-cookies">İzleyici Çerezlerini Şimdi Temizle</a>
                    <a href="about:cookies">Çerez yönetimi ({cookie_total})</a>
                </div>
            </li>
            <li class="section-hdr">Güvenli DNS (Cloudflare 1.1.1.1 DoH)</li>
            <li>
                <strong>Aktif DNS: {dns_label} <span class="badge-ok">{dns_badge}</span></strong>
                <small>{dns_desc} ({dns_ips}) — Değişiklikler bir sonraki açılışta tüm WebView2 bağlantılarında tam etkinleşir.</small>
                <div class="pill-row">{dns_pills}</div>
                <div class="item-actions"><a href="https://1.1.1.1/help">Cloudflare 1.1.1.1/help ile doğrula</a></div>
            </li>
            <li class="section-hdr">İndirmeler</li>
            <li>
                <strong>İndirme klasörü {dl_mode_badge}</strong>
                <small>{eff_dl_str}</small>
                <div class="toolbar-row" style="margin-top:8px;margin-bottom:4px;">
                    <button id="pick-download-dir-btn" class="btn-secondary" type="button">Klasör Seç...</button>
                    <input id="download-dir-input" type="text" value="{eff_dl_str}" placeholder="C:\Users\...\Downloads">
                    <button id="save-download-dir-btn" class="btn-primary" type="button">Kaydet</button>
                </div>
                <div class="item-actions"><a href="about:reset-download-dir">Varsayılan klasöre dön</a></div>
            </li>
            <li class="section-hdr">Hesap ve Veri</li>
            <li>
                <strong><span style="display:inline-block;width:14px;height:14px;border-radius:50%;background:{avatar_color};vertical-align:middle;margin-right:6px;"></span>{name}</strong>
                <div class="item-actions">
                    <a href="about:account">Hesap ve profil</a>
                    <a href="about:import">Chrome ve Edge'den içe aktar</a>
                    <a href="about:vault">OxiVault Şifre Kasası ({vault_count})</a>
                    <a href="about:bookmarks">Yer İmleri ({bookmark_count})</a>
                    <a href="about:history">Geçmiş</a>
                    <a href="about:downloads">İndirilenler</a>
                </div>
            </li>
            "#,
            home_label = Self::escape_html(&current_home_label),
            theme_label = Self::escape_html(settings.theme_mode.label_tr()),
            cls_theme_system = if settings.theme_mode == crate::theme::ThemeMode::System { "pill-active" } else { "" },
            cls_theme_light = if settings.theme_mode == crate::theme::ThemeMode::Light { "pill-active" } else { "" },
            cls_theme_dark = if settings.theme_mode == crate::theme::ThemeMode::Dark { "pill-active" } else { "" },
            vertical_tabs_label = if settings.vertical_tabs {
                "Dikey sekmeler: Açık (yatay sekmelere dön)"
            } else {
                "Dikey sekmeler: Kapalı (sol kenar çubuğunu aç)"
            },
            ctrl_tab_mru_label = if settings.ctrl_tab_mru {
                "Ctrl+Tab sırası: Son kullanım (sıralıya dön)"
            } else {
                "Ctrl+Tab sırası: Sıralı (son kullanım MRU aç)"
            },
            cls_welcome = if settings.home_url == "about:welcome" { "pill-active" } else { "" },
            cls_google = if settings.home_url == "https://www.google.com/" { "pill-active" } else { "" },
            cls_ddg = if settings.home_url == "https://duckduckgo.com/" { "pill-active" } else { "" },
            cls_yt = if settings.home_url == "https://www.youtube.com/" { "pill-active" } else { "" },
            home_input_val = Self::escape_html(home_input_val),
            newtab_label = newtab_label,
            active_engine = active_engine,
            search_pills = search_pills,
            adblock_state_badge = adblock_state_badge,
            ubol_badge = ubol_badge,
            blocked_count = self.shield.total_blocked,
            shield_state = shield_state,
            https_state = https_state,
            cookie_policy_label = Self::escape_html(settings.cookie_policy.label_tr()),
            cookie_policy_badge = cookie_policy_badge,
            cookie_policy_pills = cookie_policy_pills,
            cookie_essential = cookie_counts.essential,
            cookie_functional = cookie_counts.functional,
            cookie_tracker = cookie_counts.tracker,
            tracker_cookies_purged = self.visible_purge_count(),
            subresource_blocked = self.shield.subresource_blocked,
            js_tracker_cookies_blocked = self.shield.js_tracker_cookies_blocked,
            autopurge_label = autopurge_label,
            cookie_total = self.profile.data.cookies.len(),
            dns_label = Self::escape_html(settings.dns_provider.label_tr()),
            dns_badge = Self::escape_html(settings.dns_provider.short_badge_tr()),
            dns_desc = Self::escape_html(settings.dns_provider.description_tr()),
            dns_ips = Self::escape_html(settings.dns_provider.server_ips()),
            dns_pills = dns_pills,
            dl_mode_badge = if dl_is_custom {
                r#"<span class="badge-ok">Özel</span>"#
            } else {
                r#"<span class="badge-warn">Varsayılan</span>"#
            },
            eff_dl_str = Self::escape_html(&eff_dl_str),
            avatar_color = avatar_color,
            name = Self::escape_html(&profile.display_name),
            vault_count = self.vault_locker.entry_count(),
            bookmark_count = self.profile.data.bookmarks.len(),
            toolbar_pin_pills = toolbar_pin_pills,
        );

        let advanced_html = format!(
            r#"{items}</ul>
        <details class="adv-box">
            <summary>Gelişmiş ve Sistem Sayfaları (about:*)</summary>
            <div class="adv-grid">
                <a href="about:security">Güvenlik ve TLS</a>
                <a href="about:permissions">Site İzinleri</a>
                <a href="about:performance">Performans ve Donanım</a>
                <a href="about:shield">OxiShield Ayrıntıları</a>
                <a href="about:cookies">Cookie Yönetimi ({cookie_count})</a>
                <a href="about:passwords">Klasik Şifreler ({password_count})</a>
                <a href="about:sync">Sync Snapshot</a>
                <a href="about:extensions">Uzantılar</a>
                <a href="about:devtools">DevTools</a>
                <a href="about:version">Sürüm Bilgisi</a>
                <a href="about:import-bookmarks">Klasik Yer İmi İçe Aktarıcı</a>
            </div>
            <small style="margin-top:10px;">Profil dosyası: {profile_path} · Oturum geri yükleme: {restore}</small>
        </details>
        <ul style="display:none;">"#,
            items = items,
            cookie_count = self.profile.data.cookies.len(),
            password_count = self.profile.data.passwords.len(),
            profile_path = Self::escape_html(&self.profile.path.display().to_string()),
            restore = if settings.restore_session { "Açık" } else { "Kapalı" },
        );

        let settings_script = r#"<script>
(function () {
  function postNav(target) {
    if (window.ipc && window.ipc.postMessage) {
      window.ipc.postMessage(JSON.stringify({ kind: 'internal-nav', url: target }));
    }
  }
  var homeBtn = document.getElementById('home-url-save');
  var homeInp = document.getElementById('home-url-input');
  function saveHome() {
    var v = homeInp ? homeInp.value.trim() : '';
    postNav('about:set-home?url=' + encodeURIComponent(v));
  }
  if (homeBtn) homeBtn.addEventListener('click', saveHome);
  if (homeInp) homeInp.addEventListener('keydown', function (e) { if (e.key === 'Enter') saveHome(); });

  var pickBtn = document.getElementById('pick-download-dir-btn');
  if (pickBtn) {
    pickBtn.addEventListener('click', function () {
      if (window.ipc && window.ipc.postMessage) {
        window.ipc.postMessage(JSON.stringify({ kind: 'pick-download-dir' }));
      }
    });
  }
  var dlBtn = document.getElementById('save-download-dir-btn');
  var dlInp = document.getElementById('download-dir-input');
  function saveDl() {
    var p = dlInp ? dlInp.value.trim() : '';
    if (p) postNav('about:set-download-dir?path=' + encodeURIComponent(p));
  }
  if (dlBtn) dlBtn.addEventListener('click', saveDl);
  if (dlInp) dlInp.addEventListener('keydown', function (e) { if (e.key === 'Enter') saveDl(); });
})();
</script>"#;

        self.list_page_html_with_extra(
            "Ayarlar",
            "Başlangıç, reklam engelleyici, güvenli DNS ve indirme tercihleri",
            &status_banner,
            &advanced_html,
            &format!("{settings_script}{}", include_str!("browser/settings_nav.html")),
        )
    }

    fn passwords_html(&self) -> String {
        let mut items = String::new();
        items.push_str(&format!(
            r#"<li style="background:#f0fdfa;border-left:4px solid #0f766e;"><a href="about:vault">🔐 OxiVault Ana Parolalı Şifre Kasasını Aç</a><small>1Password mantığında kilitlenebilir yerel kasa ({vault_count} kayıt · PBKDF2-HMAC-SHA256 + AES-256-GCM).</small></li>"#,
            vault_count = self.vault_locker.entry_count()
        ));
        items.push_str(
            r#"<li><strong>Onaylı Otomatik Doldurma</strong><small>Ctrl+Shift+A ile onaylı doldurma — otomatik sessiz doldurma kapalıdır.</small></li>"#,
        );
        for (idx, credential) in self.profile.data.passwords.iter().enumerate().rev() {
            let masked = "•".repeat(credential.password.chars().count().clamp(8, 24));
            items.push_str(&format!(
                r#"<li><strong>{origin}</strong><small>{username} · {masked}</small><small><a href="about:delete-password-{idx}">Sil</a></small></li>"#,
                origin = Self::escape_html(&credential.origin),
                username = Self::escape_html(&credential.username),
                masked = masked,
                idx = idx
            ));
        }
        if self.profile.data.passwords.is_empty() {
            items.push_str("<li>Henüz kayıtlı şifre yok. Bir web formunda giriş yaptığında OxiBrowser yerel kasaya kaydeder.</li>");
        }
        items.push_str(
            r#"<li><a href="about:clear-passwords">Tüm kayıtlı şifreleri temizle</a><small>Bu işlem yerel profil JSON kasasını boşaltır.</small></li>"#,
        );
        self.list_page_html(
            "Şifreler",
            "AES-256-GCM ile şifrelenip işletim sistemi anahtar korumasıyla (DPAPI / 0600) saklanan girişler",
            &items,
        )
    }

    fn cookies_html(&self) -> String {
        let cookies = if self.active_tab().is_some_and(|t| t.incognito) {
            &self.private_cookies
        } else { &self.profile.data.cookies };
        let mut items = format!("<li role=\"status\">{}</li>", Self::escape_html(&self.status_message));
        let settings = &self.profile.data.settings;
        let counts = crate::cookies::summarize_by_category(cookies);

        let mut policy_pills = String::new();
        for mode in crate::cookies::CookiePolicyMode::ALL {
            let cls = if settings.cookie_policy == mode {
                "pill-link pill-active"
            } else {
                "pill-link"
            };
            policy_pills.push_str(&format!(
                r#"<a class="{cls}" href="about:set-cookie-policy-{key}">{label}</a>"#,
                key = mode.key(),
                label = Self::escape_html(mode.label_tr()),
            ));
        }

        let autopurge_badge = if settings.auto_purge_tracker_cookies {
            r#"<span class="badge-ok">Açık</span>"#
        } else {
            r#"<span class="badge-warn">Kapalı</span>"#
        };
        let autopurge_action = if settings.auto_purge_tracker_cookies {
            "Otomatik temizliği kapat"
        } else {
            "Otomatik temizliği aç"
        };

        items.push_str(&format!(
            r#"<li class="section-hdr">Çerez Yönetişimi ve İzleyici Koruması</li>
            <li>
                <strong>Zorunlu: {essential} · İşlevsel: {functional} · İzleyici: {tracker} · Otomatik temizlenen izleyici çerezi: {purged}</strong>
                <small>{policy_desc}</small>
                <div class="pill-row">{policy_pills}</div>
                <div class="item-actions">
                    <span>Otomatik temizlik: {autopurge_badge}</span>
                    <a href="about:toggle-cookie-autopurge">{autopurge_action}</a>
                    <a href="about:purge-tracker-cookies">İzleyici Çerezlerini Şimdi Temizle</a>
                    <a href="about:clear-cookies">Tüm cookie&#39;leri temizle</a>
                </div>
            </li>"#,
            essential = counts.essential,
            functional = counts.functional,
            tracker = counts.tracker,
            purged = self.visible_purge_count(),
            policy_desc = Self::escape_html(settings.cookie_policy.description_tr()),
            policy_pills = policy_pills,
            autopurge_badge = autopurge_badge,
            autopurge_action = autopurge_action,
        ));

        if !settings.cookie_allowlist.is_empty() {
            items.push_str(
                r#"<li class="section-hdr">İstisna Listesi (Otomatik Temizlemeden Muaf)</li>"#,
            );
            for allowed in &settings.cookie_allowlist {
                let escaped_allowed = Self::escape_html(allowed);
                let encoded_allowed =
                    Self::escape_html(&crate::cookies::percent_encode_domain(allowed));
                items.push_str(&format!(
                    r#"<li><strong>{escaped_allowed} <span class="badge-ok">İstisna</span></strong><div class="item-actions"><a href="about:cookie-unallow-{encoded_allowed}">İstisnayı kaldır</a></div></li>"#
                ));
            }
        }

        let summary = crate::cookies::domain_summary(cookies);
        if !summary.is_empty() {
            items.push_str(r#"<li class="section-hdr">Alan Adı Özeti</li>"#);
            for (domain, count) in summary {
                let escaped_domain = Self::escape_html(&domain);
                if domain == "(bilinmeyen)" {
                    items.push_str(&format!(
                        r#"<li><strong>{escaped_domain}</strong><small>{count} cookie</small></li>"#
                    ));
                } else {
                    let encoded_domain =
                        Self::escape_html(&crate::cookies::percent_encode_domain(&domain));
                    let norm_domain = domain.trim().trim_matches('.').to_ascii_lowercase();
                    let is_allowed = settings
                        .cookie_allowlist
                        .iter()
                        .any(|d| d.trim().trim_matches('.').to_ascii_lowercase() == norm_domain);
                    let allow_action = if is_allowed {
                        format!(
                            r#"<a href="about:cookie-unallow-{encoded_domain}">İstisnayı kaldır</a>"#
                        )
                    } else {
                        format!(
                            r#"<a href="about:cookie-allow-{encoded_domain}">İstisna ekle</a>"#
                        )
                    };
                    let allow_badge = if is_allowed {
                        r#" <span class="badge-ok">İstisna</span>"#
                    } else {
                        ""
                    };
                    items.push_str(&format!(
                        r#"<li><strong>{escaped_domain}{allow_badge}</strong><small>{count} cookie</small><div class="item-actions"><a href="about:delete-cookies-{encoded_domain}">Bu alanın cookie&#39;lerini sil</a>{allow_action}</div></li>"#
                    ));
                }
            }
        }

        if !cookies.is_empty() {
            items.push_str(r#"<li class="section-hdr">Kayıtlı Çerezler</li>"#);
        }
        for cookie in cookies.iter().rev().take(200) {
            let category = crate::cookies::classify_cookie(&cookie.name, &cookie.domain, None);
            let expires = cookie
                .expires_at
                .map(|exp| {
                    if exp == 0 {
                        "Oturum sonunda".to_string()
                    } else {
                        format!("Süre: {}sn", exp.saturating_sub(now_secs()))
                    }
                })
                .unwrap_or_else(|| "Kalıcı".to_string());
            items.push_str(&format!(
                r#"<li><strong>{name} <span class="{badge_cls}">{badge_label}</span></strong><small>{domain}{path} · {expires}</small></li>"#,
                name = Self::escape_html(&cookie.name),
                badge_cls = category.badge_class(),
                badge_label = category.label_tr(),
                domain = Self::escape_html(&cookie.domain),
                path = Self::escape_html(&cookie.path),
                expires = expires
            ));
        }
        if cookies.is_empty() {
            items.push_str("<li>Henüz kayıtlı cookie yok. Web siteleri ziyaret edildiğinde cookie'ler yerel olarak saklanır.</li>");
        }
        self.list_page_html(
            "Cookie'ler",
            "Zorunlu oturum ve güvenlik çerezlerini koruyan, izleyici çerezleri otomatik temizleyen yerel çerez yöneticisi",
            &items,
        )
    }

    fn sync_html(&self) -> String {
        let preview = self.sync_preview.as_ref().filter(|p| Some(p.tab_id) == self.active_tab_id());
        let actions = if let Some(preview) = preview {
            format!(r#"<li><strong>Önizleme</strong><small>{}</small>
                <a href="about:sync-import-tabs">İçe aktar ve sekmeleri de aç</a> ·
                <a href="about:sync-import-confirm">Yalnız yer imleri ve geçmişi aktar</a> ·
                <a href="about:sync-cancel">İptal</a></li>"#, Self::escape_html(&preview.summary))
        } else {
            r#"<li><a href="about:sync-import">Yedeği önizle</a></li>"#.to_string()
        };
        let items = format!(r#"
            <li><a href="about:sync-export">Yedeği kaydet</a><small>{}</small></li>
            {actions}
            <li><strong>Durum</strong><small>{}</small></li>"#,
            Self::escape_html(&self.snapshot_path().display().to_string()),
            Self::escape_html(&self.status_message));
        self.list_page_html("Sync", "Yerel JSON yedeği · Yer imleri, geçmiş ve normal sekmeler içe aktarılabilir. İndirme kayıtları yalnız dışa aktarılır. Parolalar taşınmaz.", &items)
    }

    fn extension_details_html(&self, id: &str) -> String {
        let Some((idx, ext)) = self.profile.data.extensions.iter().enumerate().find(|(_, ext)| {
            crate::extensions::managed_extension_id_from_path(&ext.path).as_deref() == Some(id)
        }) else {
            return self.error_page_html("Uzantı bulunamadı", id, "Bu uzantı artık kurulu değil.");
        };
        let compat_html = self.extension_compat_summary_html(&ext.path);
        let toggle = if ext.enabled { "Devre dışı bırak" } else { "Etkinleştir" };
        let mut items = String::new();
        if let Some((key, name)) = crate::extensions::extension_search_engine(&ext.path) {
            items.push_str(&format!(
                r#"<li><strong>Adres çubuğunda arama</strong><small>Geçerli arama motoru: {}</small>
                <a href="about:set-search-{key}">{name} varsayılan arama motorum olsun</a></li>"#,
                self.search_engine_label()
            ));
        }
        items.push_str(&format!(
            r#"<li>{compat_html}<a href="about:action/ext-toggle/{idx}">{toggle}</a>
            <a href="about:action/ext-remove/{idx}">Kaldır</a></li>
            <li><a href="about:extensions">Tüm uzantıları yönet</a></li>"#
        ));
        self.list_page_html(&ext.name, "Uzantı ayarları", &items)
    }

    fn extension_compat_summary_html(&self, ext_path: &std::path::Path) -> String {
        let Some(folder) = crate::extensions::active_folder_name_for_item(ext_path) else {
            return String::new();
        };
        let active_dir = self.profile_dir().join("extensions-active").join(folder);
        let Some(report) = crate::extension_compat::read_compat_report(&active_dir) else {
            return String::new();
        };
        let label = match report.tier {
            crate::extension_compat::CompatTier::Native => "Tam uyumlu",
            crate::extension_compat::CompatTier::Adapted => "Otomatik uyarlandı",
            crate::extension_compat::CompatTier::Partial => "Kısmi uyumlu",
            crate::extension_compat::CompatTier::Incompatible => "Uyumsuz",
        };
        let patches = if report.applied_patches.is_empty() {
            String::new()
        } else {
            format!(" · Yamalar: {}", report.applied_patches.join(", "))
        };
        let warnings = if report.warnings.is_empty() {
            String::new()
        } else {
            format!(" · Not: {}", report.warnings.join(" "))
        };
        format!(
            r#"<small>WebView2 Uyumluluk: {label}{patches}{warnings}</small>"#,
            label = Self::escape_html(label),
            patches = Self::escape_html(&patches),
            warnings = Self::escape_html(&warnings),
        )
    }

    fn extensions_html(&self) -> String {
        let mut items = String::new();
        items.push_str(&format!(
            r#"<li><a href="{store}">Chrome Web Mağazası’nı aç</a><small>Windows’ta mağaza sayfasından “OxiBrowser’a ekle”yi seçin. Uzantıyı açmak için araç çubuğundaki simgesine tıklayın. Ayarları için sağ tıklayın.</small></li>"#,
            store = Self::escape_html(&self.profile.data.settings.extension_store_url)
        ));
        items.push_str(
            r#"<li><strong>Kimlik veya mağaza bağlantısıyla kur</strong><div class="toolbar-row" style="margin-top:8px;margin-bottom:4px;"><input id="ext-install-input" type="text" maxlength="512" placeholder="https://chromewebstore.google.com/detail/... veya 32 karakterlik kimlik"><button id="ext-install-btn" class="btn-primary" type="button">Kur</button></div><small>Yalnızca Manifest V3 uzantılar desteklenir. Kurulan veya değiştirilen uzantılar yeni açılan sekmelerde etkinleşir.</small></li>"#,
        );
        if !self.status_message.trim().is_empty() {
            items.push_str(&format!(
                r#"<li><strong>Durum</strong><small>{status}</small></li>"#,
                status = Self::escape_html(&self.status_message)
            ));
        }
        for (idx, extension) in self.profile.data.extensions.iter().enumerate() {
            let (badge_cls, state_label, toggle_label) = if extension.enabled {
                ("badge-ok", "Etkin", "Devre dışı bırak")
            } else {
                ("badge-warn", "Kapalı", "Etkinleştir")
            };
            let icon_html = crate::extensions::load_extension_icon_data_url(&extension.path)
                .map(|src| {
                    format!(
                        r#"<img src="{src}" alt="" width="20" height="20" style="width:20px;height:20px;border-radius:4px;flex-shrink:0;vertical-align:middle;">"#
                    )
                })
                .unwrap_or_default();
            let compat_html = self.extension_compat_summary_html(&extension.path);
            items.push_str(&format!(
                r#"<li><strong style="display:inline-flex;align-items:center;gap:8px;">{icon_html}<span>{name}</span> <span class="{badge_cls}">{state_label}</span></strong><small>{path}</small>{compat_html}<div class="item-actions"><a href="about:action/ext-toggle/{idx}">{toggle_label}</a><a href="about:action/ext-remove/{idx}">Kaldır</a></div></li>"#,
                icon_html = icon_html,
                name = Self::escape_html(&extension.name),
                badge_cls = badge_cls,
                state_label = state_label,
                path = Self::escape_html(&extension.path.display().to_string()),
                idx = idx,
                toggle_label = toggle_label
            ));
        }
        if self.profile.data.extensions.is_empty() {
            items.push_str("<li>Henüz kurulu uzantı yok.</li>");
        }
        let ext_script = r#"<script>
(function () {
  var inp = document.getElementById('ext-install-input');
  var btn = document.getElementById('ext-install-btn');
  function submit() {
    var val = inp ? inp.value.trim() : '';
    if (!val) return;
    if (window.ipc && window.ipc.postMessage) {
      window.ipc.postMessage(JSON.stringify({ kind: 'ext-install', text: val }));
    }
  }
  if (btn) btn.addEventListener('click', submit);
  if (inp) inp.addEventListener('keydown', function (e) { if (e.key === 'Enter') submit(); });
})();
</script>"#;
        self.list_page_html_with_extra(
            "Uzantılar",
            "Chrome Web Store CRX3 indirme köprüsü ve WebView2 unpacked uzantı yöneticisi",
            "",
            &items,
            ext_script,
        )
    }

    fn devtools_html(&self) -> String {
        let items = r#"
            <li><strong>DevTools kısayolu</strong><small>Cmd/Ctrl + Alt + I aktif sekmenin WebView DevTools penceresini açar.</small></li>
            <li><strong>Motor</strong><small>macOS'ta WKWebView inspector, Windows'ta WebView2 DevTools, Linux'ta WebKitGTK inspector kullanılır.</small></li>
        "#;
        self.list_page_html(
            "DevTools",
            "Native WebView motorunun geliştirici araçları",
            items,
        )
    }

    fn account_html(&self) -> String {
        let profile = self.user_profile();
        let avatar_color = format!("#{:06X}", profile.avatar_color);
        let color_hex = format!("{:06X}", profile.avatar_color);
        let colors = [
            ("0x4285F4", "Mavi"), ("0xEA4335", "Kırmızı"), ("0xFBBC04", "Sarı"),
            ("0x34A853", "Yeşil"), ("0x8E44AD", "Mor"), ("0xE67E22", "Turuncu"),
            ("0x1ABC9C", "Turkuaz"), ("0xE91E63", "Pembe"), ("0x607D8B", "Gri"),
        ];
        let mut color_buttons = String::new();
        for (color, name) in &colors {
            let hex = format!("#{}", &color[2..]);
            let selected = hex.eq_ignore_ascii_case(&avatar_color);
            color_buttons.push_str(&format!(
                r#"<a href="about:set-avatar-{}" style="display:inline-block;width:28px;height:28px;border-radius:50%;background:{};margin:4px;border:3px solid {};" title="{}"></a>"#,
                &color[2..], hex, if selected { "#0f172a" } else { "transparent" }, name
            ));
        }

        let honest_note = "Google, üçüncü taraf tarayıcılara Chrome Sync API'sini açmaz; geçmiş/yer imleri Chrome'dan içe aktarılır, Google hesabınıza OxiBrowser içinde tekrar giriş yaparsınız.";
        let google_login_url = "https://accounts.google.com/ServiceLogin?continue=https://www.google.com/";
        let escaped_name = Self::escape_html(&profile.display_name);
        let escaped_email = Self::escape_html(&profile.email);
        let google_badge = if self.has_google_session_hint() {
            r#"<span class="badge-ok">Google oturumu açık</span>"#
        } else {
            r#"<span class="badge-warn">Google oturumu yok</span>"#
        };

        let items = if profile.signed_in {
            let initial = profile
                .display_name
                .chars()
                .next()
                .unwrap_or('K')
                .to_uppercase()
                .to_string();
            let email_line = if profile.email.is_empty() {
                String::new()
            } else {
                format!(r#"<small>{escaped_email}</small>"#)
            };
            format!(
                r#"
                <li><strong><span style="display:inline-flex;align-items:center;justify-content:center;width:28px;height:28px;border-radius:50%;background:{avatar_color};color:#ffffff;font-size:13px;font-weight:700;vertical-align:middle;margin-right:8px;">{initial}</span>{name} <span class="badge-ok">Yerel Hesap</span></strong>{email_line}<div class="item-actions"><a href="about:account-signout">Çıkış yap</a></div><small>Çıkış yaptığınızda misafir moduna dönersiniz; yer imleri, geçmiş, indirmeler ve parolalarınız korunur.</small></li>
                <li><strong>Ad ve avatar rengini güncelle</strong><div class="toolbar-row" style="margin-top:8px;margin-bottom:6px;"><input id="account-name-input" type="text" maxlength="64" value="{name}" placeholder="Görünen ad"><button id="account-create-btn" class="btn-primary" type="button" data-color="{color_hex}">Güncelle</button></div><small>{colors}</small></li>
                <li><strong>Google Oturumu: {google_badge}</strong><small>WebView2 çerez adları (SAPISID / __Secure-3PSID) üzerinden kontrol edilir; değerler asla saklanmaz.</small><div class="item-actions"><a href="{google_login_url}">Google ile giriş yap</a><a href="about:cookies">Çerezleri yönet</a><a href="about:clear-cookies">Tüm çerezleri temizle</a></div></li>
                <li><a href="about:import">Chrome'dan içe aktar</a><small>Yer imleri ve geçmişinizi yerel Chrome profilinden içe aktarın.</small></li>
                <li><strong>Bilgi</strong><small>{honest_note}</small></li>
                "#,
                avatar_color = avatar_color,
                initial = Self::escape_html(&initial),
                name = escaped_name,
                email_line = email_line,
                color_hex = color_hex,
                colors = color_buttons,
                google_badge = google_badge,
                google_login_url = google_login_url,
                honest_note = honest_note
            )
        } else {
            format!(
                r#"
                <li><strong>Misafir Modu</strong><small>Hesapsız kullanıyorsunuz — tüm özellikler çalışır.</small></li>
                <li><strong>Yerel hesap oluştur</strong><small>İsteğe bağlı olarak adınız ve avatar renginizle yerel profil oluşturun.</small><div class="toolbar-row" style="margin-top:8px;margin-bottom:6px;"><input id="account-name-input" type="text" maxlength="64" value="" placeholder="Adınız (ör. Kutay)"><button id="account-create-btn" class="btn-primary" type="button" data-color="{color_hex}">Yerel hesap oluştur</button></div><small>Avatar rengi: {colors}</small></li>
                <li><strong>Google Oturumu: {google_badge}</strong><small>Mevcut sekmede Google oturum açma sayfasını açar; çerezler yalnızca WebView2 profilinizde saklanır.</small><div class="item-actions"><a href="{google_login_url}">Google ile giriş yap</a><a href="about:cookies">Çerezleri yönet</a><a href="about:clear-cookies">Tüm çerezleri temizle</a></div></li>
                <li><a href="about:import">Chrome'dan içe aktar</a><small>Yer imleri ve tarama verilerini Chrome'dan aktarın.</small></li>
                <li><strong>Bilgi</strong><small>{honest_note}</small></li>
                "#,
                color_hex = color_hex,
                colors = color_buttons,
                google_badge = google_badge,
                google_login_url = google_login_url,
                honest_note = honest_note
            )
        };

        let account_script = r#"<script>
(function () {
  var inp = document.getElementById('account-name-input');
  var btn = document.getElementById('account-create-btn');
  function createAccount() {
    var name = inp ? inp.value.trim() : '';
    var color = btn ? (btn.getAttribute('data-color') || '4285F4') : '4285F4';
    var target = 'about:account-create?name=' + encodeURIComponent(name) + '&color=' + encodeURIComponent(color);
    if (window.ipc && window.ipc.postMessage) {
      window.ipc.postMessage(JSON.stringify({ kind: 'internal-nav', url: target }));
    }
  }
  if (btn) btn.addEventListener('click', createAccount);
  if (inp) inp.addEventListener('keydown', function (e) { if (e.key === 'Enter') createAccount(); });
})();
</script>"#;

        self.list_page_html_with_extra(
            "Hesap",
            "İsteğe bağlı yerel hesap ve Google oturum durumu",
            "",
            &items,
            account_script,
        )
    }

    fn search_engines_html(&self) -> String {
        let current = &self.profile.data.settings.default_search_url;
        let engines = [
            ("google", "Google", "https://www.google.com"),
            ("bing", "Bing", "https://www.bing.com"),
            ("duckduckgo", "DuckDuckGo", "https://duckduckgo.com"),
            ("yahoo", "Yahoo", "https://search.yahoo.com"),
        ];
        let mut items = String::new();
        for (key, name, url) in &engines {
            let is_active = current.contains(key);
            let badge = if is_active { " ✓ Aktif" } else { "" };
            items.push_str(&format!(
                r#"<li><a href="about:set-search-{}">{}</a><small>{} {}</small></li>"#,
                key, name, url, badge
            ));
        }
        self.list_page_html(
            "Arama Motorları",
            "Varsayılan arama motorunu seçin",
            &items,
        )
    }

    fn import_html(&self) -> String {
        let profiles = crate::chrome_import::detect_chromium_profiles();
        let feedback = self
            .import_ui_feedback
            .as_ref()
            .map(|(ok, msg)| (*ok, msg.as_str()));
        crate::chrome_import::import_page_html(&profiles, feedback, Self::internal_nav_script())
    }

    fn import_bookmarks_html(&self) -> String {
        let path_hint = Self::chrome_bookmarks_path()
            .map(|p| Self::escape_html(&p.display().to_string()))
            .unwrap_or_else(|| "Bulunamadı".to_string());
        let items = format!(
            r#"
            <li><strong>Kaynak dosya</strong><small>{path_hint}</small></li>
            <li><a href="about:import-trigger">Chrome yer imlerini şimdi içe aktar</a><small>Yerel Chrome Bookmarks JSON dosyası salt-okunur okunur ve mevcut yer imleriyle birleştirilir.</small></li>
            <li><strong>Durum</strong><small>{status}</small></li>
            <li><strong>Not</strong><small>Taşınabilir profil yedekleri için <a href="about:sync">about:sync</a> sayfasını kullanabilirsiniz.</small></li>
            "#,
            path_hint = path_hint,
            status = Self::escape_html(&self.status_message)
        );
        self.list_page_html(
            "Chrome'dan İçe Aktar",
            "Chrome yer imlerini OxiBrowser'a aktarın",
            &items,
        )
    }

    fn vault_html(&self) -> String {
        use crate::vault_locker::VaultLockState;

        let feedback_html = match &self.vault_ui_feedback {
            Some((true, msg)) => format!(
                r#"<div class="banner banner-ok">{}</div>"#,
                Self::escape_html(msg)
            ),
            Some((false, msg)) => format!(
                r#"<div class="banner banner-err">{}</div>"#,
                Self::escape_html(msg)
            ),
            None => String::new(),
        };

        let body = match self.vault_locker.state() {
            VaultLockState::Uninitialized => format!(
                r#"
                <div class="lock-card">
                    <div class="lock-icon">🛡️</div>
                    <h1>OxiVault</h1>
                    <p>1Password mantığında yerel, ana parolalı ve <strong>AES-256-GCM</strong> şifreli kasa. Ana parolanız diske asla yazılmaz.</p>
                    <span class="status-badge status-init">Henüz Kurulmadı</span>
                    {feedback_html}
                    <div class="field" style="margin-top:16px;">
                        <label for="vault-init-pw">Ana Parola (en az 8 karakter)</label>
                        <input id="vault-init-pw" type="password" autocomplete="new-password" placeholder="Güçlü bir ana parola girin" autofocus>
                    </div>
                    <div class="field">
                        <label for="vault-init-confirm">Ana Parola (Tekrar)</label>
                        <input id="vault-init-confirm" type="password" autocomplete="new-password" placeholder="Ana parolayı tekrar girin">
                    </div>
                    <button id="vault-init-btn" class="btn-primary" style="width:100%;margin-top:6px;">OxiVault Kasasını Oluştur</button>
                    <p style="margin-top:14px;font-size:12.5px;"><a href="about:passwords">Eski şifre yöneticisine dön</a> · <a href="about:welcome">Ana sayfa</a></p>
                </div>
                "#
            ),
            VaultLockState::Locked => format!(
                r#"
                <div class="lock-card">
                    <div class="lock-icon">🔒</div>
                    <h1>OxiVault Kilitli</h1>
                    <p>Kayıtları görüntülemek ve otomatik doldurmak için ana parolanızı girin.</p>
                    <div style="margin:10px 0 14px 0;">
                        <span class="status-badge status-locked">Kilitli</span>
                        <span class="lock-meta">{count} kayıt</span>
                    </div>
                    {feedback_html}
                    <div class="field">
                        <label for="vault-unlock-pw">Ana Parola</label>
                        <input id="vault-unlock-pw" type="password" autocomplete="current-password" placeholder="Ana parola" autofocus>
                    </div>
                    <button id="vault-unlock-btn" class="btn-primary" style="width:100%;margin-top:6px;">Kilidi Aç</button>
                    <p style="margin-top:14px;font-size:12.5px;"><a href="about:welcome">Ana sayfa</a> · <a href="about:security">Güvenlik raporu</a></p>
                </div>
                "#,
                count = self.vault_locker.entry_count()
            ),
            VaultLockState::Unlocked => {
                let (entries, unreadable) = self
                    .vault_locker
                    .list_entries_with_unreadable_count(&self.vault_search_query)
                    .unwrap_or_default();
                let warning_html = if unreadable > 0 {
                    format!(r#"<div class="banner banner-err" role="alert">{unreadable} kayıt okunamadı.</div>"#)
                } else {
                    String::new()
                };
                let migrate_btn = if !self.profile.data.passwords.is_empty() {
                    format!(
                        r#"<button id="vault-migrate-btn" class="btn-secondary">Eski Şifreleri Aktar ({})</button>"#,
                        self.profile.data.passwords.len()
                    )
                } else {
                    String::new()
                };

                let gen_val = Self::escape_html(&self.vault_generated_password);
                let gen_preview = if self.vault_generated_password.is_empty() {
                    "Üretmek için 🎲 Şifre Üret butonuna tıklayın".to_string()
                } else {
                    gen_val.clone()
                };

                let mut cards_html = String::new();
                for entry in &entries {
                    let fav_class = if entry.favorite { " is-fav" } else { "" };
                    let fav_icon = if entry.favorite { "★" } else { "☆" };
                    let id_esc = Self::escape_html(&entry.id);
                    let title_esc = Self::escape_html(&entry.title);
                    let cat_label = Self::escape_html(entry.category.label());
                    let origin_esc = Self::escape_html(&entry.origin);
                    let user_esc = Self::escape_html(&entry.username);
                    let pw_esc = Self::escape_html(&entry.password);
                    let masked = "•".repeat(entry.password.chars().count().clamp(8, 24));
                    let notes_html = if entry.notes.is_empty() {
                        String::new()
                    } else {
                        format!(
                            r#"<div class="notes-box">{}</div>"#,
                            Self::escape_html(&entry.notes)
                        )
                    };
                    let mut tags_html = String::new();
                    for tag in &entry.tags {
                        tags_html.push_str(&format!(
                            r#"<span class="tag-chip">#{}</span>"#,
                            Self::escape_html(tag)
                        ));
                    }
                    let secret_row = if entry.password.is_empty() {
                        String::new()
                    } else {
                        format!(
                            r#"<div class="secret-row">
                                <span class="secret-val" data-secret="{pw_esc}" data-masked="{masked}" data-visible="0">{masked}</span>
                                <button type="button" class="btn-secondary btn-sm js-toggle-secret">Göster</button>
                                <button type="button" class="btn-secondary btn-sm js-copy-text" data-copy="{pw_esc}">📋 Kopyala</button>
                            </div>"#
                        )
                    };

                    cards_html.push_str(&format!(
                        r#"
                        <article class="entry-card{fav_class}">
                            <div class="entry-top">
                                <div>
                                    <div class="entry-title">{title_esc}<span class="cat-chip">{cat_label}</span></div>
                                    <div class="entry-meta">{origin_esc}{sep}{user_esc}</div>
                                    <div>{tags_html}</div>
                                </div>
                                <div class="vault-actions">
                                    <button type="button" class="btn-secondary btn-sm js-toggle-fav" data-id="{id_esc}" title="Favori">{fav_icon}</button>
                                    <button type="button" class="btn-danger btn-sm js-delete-entry" data-id="{id_esc}">🗑️ Sil</button>
                                </div>
                            </div>
                            {secret_row}
                            {notes_html}
                        </article>
                        "#,
                        sep = if !entry.origin.is_empty() && !entry.username.is_empty() {
                            " · "
                        } else {
                            ""
                        },
                    ));
                }

                if cards_html.is_empty() {
                    cards_html.push_str(
                        r#"<div class="vault-empty">Henüz eşleşen kasa kaydı yok. Yukarıdaki formdan yeni kayıt ekleyebilirsiniz.</div>"#,
                    );
                }

                format!(
                    r#"
                    <div class="vault-header">
                        <div class="vault-title-row">
                            <h1>OxiVault</h1>
                            <span class="status-badge status-unlocked">Açık</span>
                            <span class="lock-meta" style="margin:0;">{total} kayıt</span>
                        </div>
                        <div class="vault-actions">
                            {migrate_btn}
                            <button id="vault-lock-btn" class="btn-danger">🔒 Kilitle (Ctrl+Shift+L)</button>
                        </div>
                    </div>
                    {feedback_html}
                    {warning_html}
                    <section class="panel">
                        <h2>Yeni Kayıt Ekle</h2>
                        <div class="form-grid">
                            <div class="field">
                                <label for="vault-title">Başlık *</label>
                                <input id="vault-title" type="text" placeholder="Örn: GitHub">
                            </div>
                            <div class="field">
                                <label for="vault-category">Kategori</label>
                                <select id="vault-category">
                                    <option value="login">Giriş</option>
                                    <option value="securenote">Güvenli Not</option>
                                    <option value="card">Kart</option>
                                    <option value="identity">Kimlik</option>
                                </select>
                            </div>
                            <div class="field">
                                <label for="vault-origin">URL / Origin</label>
                                <input id="vault-origin" type="text" placeholder="https://example.com">
                            </div>
                            <div class="field">
                                <label for="vault-username">Kullanıcı Adı / E-posta</label>
                                <input id="vault-username" type="text" placeholder="kullanici@example.com">
                            </div>
                            <div class="field">
                                <label for="vault-password">Parola</label>
                                <input id="vault-password" type="password" value="{gen_val}" placeholder="Şifre">
                            </div>
                            <div class="field">
                                <label for="vault-tags">Etiketler (virgülle)</label>
                                <input id="vault-tags" type="text" placeholder="is, finans, dev">
                            </div>
                            <div class="field field-full">
                                <label for="vault-notes">Notlar</label>
                                <textarea id="vault-notes" placeholder="Şifreli özel notlar..."></textarea>
                            </div>
                        </div>
                        <div class="gen-bar">
                            <span class="gen-preview">{gen_preview}</span>
                            <button id="vault-gen-btn" type="button" class="btn-secondary btn-sm">🎲 Şifre Üret</button>
                            <button id="vault-add-btn" type="button" class="btn-primary">Kaydı Ekle</button>
                        </div>
                        <label style="display:inline-flex;align-items:center;gap:6px;cursor:pointer;">
                            <input id="vault-fav" type="checkbox" style="width:auto;"> Favori olarak işaretle
                        </label>
                    </section>
                    <div class="search-bar">
                        <input id="vault-search-input" type="text" value="{search_val}" placeholder="Başlık, origin, kullanıcı veya etiket ara...">
                        <button id="vault-search-btn" type="button" class="btn-secondary">Ara</button>
                    </div>
                    <section class="entry-list">{cards_html}</section>
                    <p style="margin-top:20px;font-size:12.5px;"><a href="about:passwords">Eski şifreler</a> · <a href="about:security">Güvenlik raporu</a> · <a href="about:welcome">Ana sayfa</a></p>
                    "#,
                    total = self.vault_locker.entry_count(),
                    search_val = Self::escape_html(&self.vault_search_query),
                )
            }
        };

        format!(
            r#"<!DOCTYPE html>
<html>
<head>
    <meta charset="utf-8">
    <title>OxiVault — Şifre Kasası</title>
    <style>{css}</style>
</head>
<body>
    <main>{body}</main>
    {nav_script}
    {vault_script}
</body>
</html>"#,
            css = crate::page_styles::vault_css(),
            nav_script = Self::internal_nav_script(),
            vault_script = Self::vault_script(),
        )
    }

    fn vault_script() -> &'static str {
        r#"<script>
(function () {
  function sendVault(payload) {
    try {
      window.ipc.postMessage(JSON.stringify({ kind: 'vault-action', payload: payload }));
    } catch (_) {}
  }
  function sendCopy(text) {
    try {
      window.ipc.postMessage(JSON.stringify({ kind: 'copy-text', text: text }));
    } catch (_) {}
  }
  function byId(id) { return document.getElementById(id); }

  var initBtn = byId('vault-init-btn');
  var initPw = byId('vault-init-pw');
  var initConfirm = byId('vault-init-confirm');
  if (initBtn) {
    var doInit = function () {
      sendVault({
        action: 'init',
        master_password: initPw ? initPw.value : '',
        confirm: initConfirm ? initConfirm.value : ''
      });
    };
    initBtn.addEventListener('click', doInit);
    [initPw, initConfirm].forEach(function (el) {
      if (el) {
        el.addEventListener('keydown', function (e) {
          if (e.key === 'Enter') doInit();
        });
      }
    });
  }

  var unlockBtn = byId('vault-unlock-btn');
  var unlockPw = byId('vault-unlock-pw');
  if (unlockBtn) {
    var doUnlock = function () {
      sendVault({
        action: 'unlock',
        master_password: unlockPw ? unlockPw.value : ''
      });
    };
    unlockBtn.addEventListener('click', doUnlock);
    if (unlockPw) {
      unlockPw.addEventListener('keydown', function (e) {
        if (e.key === 'Enter') doUnlock();
      });
    }
  }

  var lockBtn = byId('vault-lock-btn');
  if (lockBtn) {
    lockBtn.addEventListener('click', function () { sendVault({ action: 'lock' }); });
  }

  var migrateBtn = byId('vault-migrate-btn');
  if (migrateBtn) {
    migrateBtn.addEventListener('click', function () { sendVault({ action: 'migrate-legacy' }); });
  }

  var genBtn = byId('vault-gen-btn');
  if (genBtn) {
    genBtn.addEventListener('click', function () {
      sendVault({ action: 'generate', length: 20, uppercase: true, lowercase: true, digits: true, symbols: true });
    });
  }

  var addBtn = byId('vault-add-btn');
  if (addBtn) {
    addBtn.addEventListener('click', function () {
      sendVault({
        action: 'add',
        title: (byId('vault-title') || {}).value || '',
        category: (byId('vault-category') || {}).value || 'login',
        origin: (byId('vault-origin') || {}).value || '',
        username: (byId('vault-username') || {}).value || '',
        password: (byId('vault-password') || {}).value || '',
        notes: (byId('vault-notes') || {}).value || '',
        tags: (byId('vault-tags') || {}).value || '',
        favorite: Boolean((byId('vault-fav') || {}).checked)
      });
    });
  }

  var searchBtn = byId('vault-search-btn');
  var searchInput = byId('vault-search-input');
  if (searchBtn) {
    var doSearch = function () {
      sendVault({ action: 'search', query: searchInput ? searchInput.value : '' });
    };
    searchBtn.addEventListener('click', doSearch);
    if (searchInput) {
      searchInput.addEventListener('keydown', function (e) {
        if (e.key === 'Enter') doSearch();
      });
    }
  }

  document.addEventListener('click', function (e) {
    var btn = e.target.closest('button');
    if (!btn) return;
    if (btn.classList.contains('js-toggle-secret')) {
      var row = btn.closest('.secret-row');
      var span = row ? row.querySelector('.secret-val') : null;
      if (!span) return;
      var showing = span.getAttribute('data-visible') === '1';
      span.textContent = showing ? span.getAttribute('data-masked') : span.getAttribute('data-secret');
      span.setAttribute('data-visible', showing ? '0' : '1');
      btn.textContent = showing ? 'Göster' : 'Gizle';
    } else if (btn.classList.contains('js-copy-text')) {
      sendCopy(btn.getAttribute('data-copy') || '');
      btn.textContent = '✓ Kopyalandı';
      setTimeout(function () { btn.textContent = '📋 Kopyala'; }, 1200);
    } else if (btn.classList.contains('js-toggle-fav')) {
      sendVault({ action: 'toggle-fav', id: btn.getAttribute('data-id') || '' });
    } else if (btn.classList.contains('js-delete-entry')) {
      sendVault({ action: 'delete', id: btn.getAttribute('data-id') || '' });
    }
  });
})();
</script>"#
    }

    fn security_html(&self) -> String {
        let caps = crypto::security_capabilities();
        let sha_badge = if caps.sha256_self_test_ok {
            "BAŞARILI"
        } else {
            "BAŞARISIZ"
        };
        let key_backend = Self::escape_html(self.profile.vault.key_backend());
        let encrypted_count = self
            .profile
            .data
            .passwords
            .iter()
            .filter(|c| VaultCipher::is_encrypted(&c.password))
            .count();
        let wv2_version = crate::site_security::detect_webview2_runtime_version();
        let wv2_note = crate::site_security::webview2_freshness_note(wv2_version.as_deref());
        let items = format!(
            r#"
            <li><strong>Rust ağ / TLS yığını</strong><small>{rust_tls}</small></li>
            <li><strong>WebView TLS motoru</strong><small>{webview_tls}</small></li>
            <li><strong>WebView2 Runtime güncelliği</strong><small>{wv2_note}</small></li>
            <li><strong>Site izinleri</strong><small>Varsayılan: Sor (kamera, mikrofon, bildirimler, konum). <a href="about:permissions">İzinleri yönet</a></small></li>
            <li><strong>Parola şifreleme</strong><small>{vault_cipher} · Anahtar koruması: {key_backend} · Şifreli kayıt: {encrypted_count}/{total_pw}</small></li>
            <li><strong>Özet / KDF algoritmaları</strong><small>{hash_alg}</small></li>
            <li><strong>SHA-256 öz-testi (NIST &quot;{vec_in}&quot;)</strong><small>{sha_badge} · {digest}</small></li>
            <li><strong>Gizli Mod izolasyonu</strong><small>wry .with_incognito(true) (Windows WebView2 InPrivate), geçmiş/parola/oturum diske yazılmaz.</small></li>
            <li><strong>Sync bütünlüğü</strong><small>SHA-256 zarf doğrulamalı JSON snapshot; parolalar taşınabilir snapshot'a düz metin olarak eklenmez.</small></li>
            <li><strong>Lisans</strong><small>{license} · <a href="about:version">Lisans ve üçüncü taraf bildirimleri</a></small></li>
            <li><a href="about:vault">OxiVault — Ana Parolalı Şifre Kasası</a><small>PBKDF2-HMAC-SHA256 (120.000 iterasyon) + AES-256-GCM anahtar sarma ve otomatik kilitleme.</small></li>
            <li><a href="about:shield">OxiShield — Gizlilik ve Phishing Kalkanı</a><small>O(labels) izleyici/reklam/phishing engelleme, javascript:/vbscript: koruması ve HTTPS-Only modu.</small></li>
            <li><a href="https://example.com">Canlı HTTPS testi aç (example.com)</a><small>Yeşil kilit ikonu ve WebView2 TLS el sıkışmasını doğrulayın.</small></li>
            <li><a href="about:welcome">Başlangıç sayfasına dön</a></li>
            "#,
            rust_tls = Self::escape_html(caps.rust_tls_stack),
            webview_tls = Self::escape_html(caps.webview_tls_stack),
            wv2_note = Self::escape_html(&wv2_note),
            vault_cipher = Self::escape_html(caps.vault_cipher),
            key_backend = key_backend,
            encrypted_count = encrypted_count,
            total_pw = self.profile.data.passwords.len(),
            hash_alg = Self::escape_html(caps.hash_algorithms),
            vec_in = Self::escape_html(caps.sha256_self_test_input),
            sha_badge = sha_badge,
            digest = Self::escape_html(&caps.sha256_self_test_digest),
            license = Self::escape_html(caps.license)
        );
        self.list_page_html(
            "Güvenlik, TLS ve Şifreleme",
            "OxiBrowser kriptografik ve taşıma katmanı güvenlik özeti",
            &items,
        )
    }

    fn shield_html(&self) -> String {
        let shield_state = if self.shield.enabled { "AÇIK" } else { "KAPALI" };
        let https_state = if self.shield.https_only { "AÇIK" } else { "KAPALI" };
        let active_blocked = self
            .active_tab_id()
            .map(|id| self.shield.blocked_for_tab(id))
            .unwrap_or(0);
        let nav_blocked = self.shield.total_blocked.saturating_sub(
            self.shield
                .subresource_blocked
                .saturating_add(self.shield.js_tracker_cookies_blocked),
        );
        let items = format!(
            r#"
            <li><strong>OxiShield Durumu: {shield_state}</strong><small>Yerleşik kural sayısı: {rule_count} (O(labels) suffix eşleşme) · Özel engellenen: {custom_count} · İzin verilen: {allow_count}</small></li>
            <li><a href="about:shield-toggle">OxiShield'ı {toggle_shield_label}</a><small>İzleyici, reklam ve phishing/malware alan adlarını engeller. (javascript:/vbscript: her zaman engellenir.)</small></li>
            <li><strong>HTTPS-Only Modu: {https_state}</strong><small>Uzak http:// isteklerini otomatik https:// adresine yükseltir (localhost, 127.0.0.1 ve [::1] muaf).</small></li>
            <li><a href="about:shield-https-toggle">HTTPS-Only modunu {toggle_https_label}</a><small>Yerel geliştirme sunucuları etkilenmez.</small></li>
            <li><strong>Canlı Engelleme İstatistiği</strong><small>Bu oturumda toplam: {total_blocked} · Aktif sekmede: {active_blocked}</small><small>Navigasyon engeli: {nav_blocked} · Alt-kaynak izleyici engeli: {subresource_blocked} · JS izleyici çerez engeli: {js_tracker_cookies_blocked} · WebView2 temizlenen izleyici çerezi: {tracker_cookies_purged}</small></li>
            <li><a href="about:security">Güvenlik ve TLS raporu</a> · <a href="about:cookies">Çerez yönetimi</a> · <a href="about:welcome">Başlangıç sayfasına dön</a></li>
            "#,
            shield_state = shield_state,
            rule_count = crate::shield::PrivacyShield::builtin_rule_count(),
            custom_count = self.shield.custom_blocked.len(),
            allow_count = self.shield.allowlist.len(),
            toggle_shield_label = if self.shield.enabled { "kapat" } else { "aç" },
            https_state = https_state,
            toggle_https_label = if self.shield.https_only { "kapat" } else { "aç" },
            total_blocked = self.shield.total_blocked,
            active_blocked = active_blocked,
            nav_blocked = nav_blocked,
            subresource_blocked = self.shield.subresource_blocked,
            js_tracker_cookies_blocked = self.shield.js_tracker_cookies_blocked,
            tracker_cookies_purged = self.visible_purge_count(),
        );
        self.list_page_html(
            "OxiShield — Gizlilik Kalkanı",
            "Hızlı O(labels) izleyici, reklam, phishing ve tehlikeli şema koruması",
            &items,
        )
    }

    fn permissions_html(&self) -> String {
        let private = self.active_tab().is_some_and(|t| t.incognito);
        let rules = if private { &self.private_permissions } else { &self.profile.data.settings.site_permissions };
        let mut entries: Vec<_> = rules.iter().collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));

        let mut items = String::new();
        items.push_str(&format!(
            r#"<li class="section-hdr">Varsayılan Politika</li>
            <li><strong>Kamera, Mikrofon, Bildirimler ve Konum</strong><small>Tüm yeni siteler varsayılan olarak <strong>Sor</strong> durumundadır. Durum: {}</small></li>
            <li class="section-hdr">Kayıtlı Site İzinleri</li>"#,
            Self::escape_html(&self.status_message)
        ));

        items.push_str(if cfg!(windows) {
            "<li>WebView2 bu dört izni siteye göre uygular. Diğer izinleri sistem yönetir. İşletim sistemi erişimi ayrıca kısıtlayabilir.</li>"
        } else {
            "<li>Bu platformda izinleri tarayıcı motoru ve işletim sistemi yönetir. Kaydedilen tercihler motora iletilmez.</li>"
        });
        if private { items.push_str("<li>Gizli tercihler son gizli sekme kapandığında silinir.</li>"); }
        for (origin, perms) in entries {
            let escaped_origin = Self::escape_html(origin);
            let encoded_origin: String =
                url::form_urlencoded::byte_serialize(origin.as_bytes()).collect();
            let mut row_html = String::new();
            for kind in crate::site_security::PermissionKind::ALL {
                let dec = perms.get(kind);
                row_html.push_str(&format!(
                    r#"<span class="{cls}">{kind}: {dec}</span> "#,
                    cls = dec.badge_class(),
                    kind = kind.label_tr(),
                    dec = dec.label_tr()
                ));
            }
            items.push_str(&format!(
                r#"<li><strong>{escaped_origin}</strong><div class="pill-row">{row_html}</div><div class="item-actions"><a href="about:reset-perm?origin={encoded_origin}">Varsayılana (Sor) sıfırla</a></div></li>"#
            ));
        }
        if rules.is_empty() {
            items.push_str("<li>Henüz özelleştirilmiş site izni yok. Aşağıdaki formdan örnek bir site için kural tanımlayabilirsiniz.</li>");
        }

        let controls = r#"<div class="toolbar-row">
            <input id="perm-origin-input" type="text" placeholder="https://ornek.com">
            <select id="perm-kind-select">
                <option value="camera">Kamera</option>
                <option value="microphone">Mikrofon</option>
                <option value="notifications">Bildirimler</option>
                <option value="geolocation">Konum</option>
            </select>
            <select id="perm-decision-select">
                <option value="block">Engelle</option>
                <option value="allow">İzin Ver</option>
                <option value="ask">Sor</option>
            </select>
            <button id="perm-save-btn" class="btn-primary" type="button">Kaydet</button>
        </div>"#;

        let script = r#"<script>
(function () {
  var btn = document.getElementById('perm-save-btn');
  if (!btn) return;
  btn.addEventListener('click', function () {
    var o = (document.getElementById('perm-origin-input') || {}).value || '';
    var k = (document.getElementById('perm-kind-select') || {}).value || 'camera';
    var d = (document.getElementById('perm-decision-select') || {}).value || 'block';
    if (o.trim() && window.ipc && window.ipc.postMessage) {
      var target = 'about:set-perm?origin=' + encodeURIComponent(o.trim()) + '&kind=' + encodeURIComponent(k) + '&decision=' + encodeURIComponent(d);
      window.ipc.postMessage(JSON.stringify({ kind: 'internal-nav', url: target }));
    }
  });
})();
</script>"#;

        self.list_page_html_with_extra(
            "Site İzinleri",
            "Kamera, mikrofon, bildirim ve konum erişim kuralları",
            controls,
            &items,
            script,
        )
    }

    fn performance_html(&self) -> String {
        let settings = &self.profile.data.settings;
        let active_profile = settings.hw_accel_profile;
        let memory_saver_state = if settings.memory_saver_enabled {
            "AÇIK"
        } else {
            "KAPALI"
        };
        let toggle_label = if settings.memory_saver_enabled {
            "kapat"
        } else {
            "aç"
        };
        let args_escaped = Self::escape_html(&active_profile.additional_browser_args());

        let profile_links = [
            (crate::hw_accel::HwAccelProfile::Auto, "about:perf-hw-auto"),
            (
                crate::hw_accel::HwAccelProfile::PerformanceGpu,
                "about:perf-hw-gpu",
            ),
            (
                crate::hw_accel::HwAccelProfile::LowEnd15Yr,
                "about:perf-hw-lowend",
            ),
            (
                crate::hw_accel::HwAccelProfile::SoftwareSafe,
                "about:perf-hw-software",
            ),
        ]
        .iter()
        .map(|(profile, route)| {
            let badge = if *profile == active_profile {
                r#" <span class="badge-ok">Aktif</span>"#
            } else {
                ""
            };
            format!(
                r#"<li><a href="{route}">{label}{badge}</a><small>{desc} · Varsayılan uyutma: {mins} dk</small></li>"#,
                route = route,
                label = Self::escape_html(profile.label_tr()),
                badge = badge,
                desc = Self::escape_html(profile.description_tr()),
                mins = profile.default_sleep_minutes(),
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

        let startup_summary = self.startup_metrics.summary_tr();
        let shell_mb = crate::telemetry::current_shell_rss_mb();
        let shell_mb_str = shell_mb
            .map(|m| format!("{m:.1} MB"))
            .unwrap_or_else(|| "—".to_string());
        let per_tab_str = crate::telemetry::estimate_shell_mb_per_live_tab(shell_mb, self.live_webview_count)
            .map(|m| format!("{m:.1} MB / canlı WebView"))
            .unwrap_or_else(|| "—".to_string());
        let items = format!(
            r#"
            <li><strong>Açılış ve Bellek Gözlemi (yerel)</strong><small>{startup_summary}</small><small>Kabuk RSS: {shell_mb_str} · Oran: {per_tab_str} (WebView2 alt süreç toplamı için: <code>scripts/bench_startup_memory.ps1</code>)</small></li>
            <li><strong>Aktif Donanım Profili: {active_label}</strong><small>WebView2 GPU ve süreç bayrakları bir sonraki açılışta uygulanır; Memory Saver canlı olarak çalışır.</small><small><code>{args_escaped}</code></small></li>
            {profile_links}
            <li><strong>Memory Saver: {memory_saver_state}</strong><small>Aktif WebView: {live} · Uyuyan Sekme: {sleeping} · Boşta uyutma süresi: {sleep_mins} dk</small></li>
            <li><a href="about:perf-memory-saver-toggle">Memory Saver'ı {toggle_label}</a><small>Arka planda boşta kalan (sabitlenmemiş ve yüklenmeyen) sekmelerin WebView belleğini otomatik boşaltır.</small></li>
            <li><a href="about:perf-sleep-now">Arka Plan Sekmelerini Şimdi Uyut</a><small>Aktif, sabitlenmiş ve yüklenen sekmeler korunarak diğer arka plan WebView'leri hemen kapatılır.</small></li>
            <li><strong>Asenkron Birleştirilmiş Disk I/O</strong><small>Etkin — indirme ve gezinmede UI donmaz (tek <code>oxibrowser-io</code> iş parçacığı, atomik yazım).</small></li>
            <li><div class="footer-links"><a href="about:settings">Ayarlar</a><a href="about:security">Güvenlik ve TLS</a><a href="about:shield">OxiShield</a><a href="about:welcome">Başlangıç sayfası</a></div></li>
            "#,
            active_label = Self::escape_html(active_profile.label_tr()),
            startup_summary = Self::escape_html(&startup_summary),
            shell_mb_str = Self::escape_html(&shell_mb_str),
            per_tab_str = Self::escape_html(&per_tab_str),
            args_escaped = args_escaped,
            profile_links = profile_links,
            memory_saver_state = memory_saver_state,
            live = self.live_webview_count,
            sleeping = self.sleeping_tab_count,
            sleep_mins = settings.tab_sleep_minutes,
            toggle_label = toggle_label,
        );
        self.list_page_html(
            "Performans ve Bellek",
            "Donanım hızlandırma profilleri, Memory Saver ve asenkron disk yazımı",
            &items,
        )
    }

    fn list_page_html(&self, title: &str, subtitle: &str, items: &str) -> String {
        self.list_page_html_with_extra(title, subtitle, "", items, "")
    }

    fn list_page_html_with_extra(
        &self,
        title: &str,
        subtitle: &str,
        controls: &str,
        items: &str,
        extra_script: &str,
    ) -> String {
        format!(
            r#"
<!DOCTYPE html>
<html>
<head>
    <title>{title}</title>
    <style>{css}</style>
</head>
<body>
    <main>
        <h1>{title}</h1>
        <p>{subtitle}</p>
        {controls}
        <ul>{items}</ul>
    </main>
    {script}
    {extra_script}
</body>
</html>
"#,
            css = crate::page_styles::list_page_css(),
            title = Self::escape_html(title),
            subtitle = Self::escape_html(subtitle),
            controls = controls,
            items = items,
            script = Self::internal_nav_script(),
            extra_script = extra_script
        )
    }

    fn about_version_html(&self) -> String {
        format!(
            r#"
<html>
<head>
    <title>OxiBrowser Sürüm</title>
    <style>{css}</style>
</head>
<body>
    <div class="box">
        <h1>OxiBrowser {version}</h1>
        <details>
            <summary>MIT lisansı ve üçüncü taraf bildirimleri</summary>
            <pre style="white-space:pre-wrap;overflow-wrap:anywhere">{license}

{notices}</pre>
        </details>
        <p><strong>Motor ve Kabuk:</strong> Rust, <code>winit</code> / <code>softbuffer</code> / <code>tiny-skia</code> kabuğu ve Wry native WebView motoru.</p>
        <p><strong>Güvenlik ve Gizlilik Yığını:</strong> <code>rustls + ring</code> TLS 1.2/1.3, <code>AES-256-GCM</code> + DPAPI/0600 yerel kasa koruması, Cloudflare <code>1.1.1.1</code> DoH Güvenli DNS, uBlock Origin Lite (MV3), OxiShield ve Tracker Guard.</p>
        <p><a href="about:settings">Ayarlar</a> · <a href="about:cookies">Çerezler</a> · <a href="about:shield">Kalkan</a> · <a href="about:security">Güvenlik</a> · <a href="about:welcome">Başlangıç</a></p>
    </div>
    {script}
</body>
</html>
"#,
            css = crate::page_styles::version_css(),
            license = Self::escape_html(include_str!("../LICENSE")),
            notices = Self::escape_html(include_str!("../THIRD_PARTY_NOTICES.md")),
            version = Self::escape_html(env!("CARGO_PKG_VERSION")),
            script = Self::internal_nav_script()
        )
    }

    fn error_page_html(&self, title: &str, url: &str, message: &str) -> String {
        format!(
            r#"
<html>
<head>
    <title>{title}</title>
    <style>{css}</style>
</head>
<body>
    <div class="box">
        <h1>{title}</h1>
        <p><code>{url}</code></p>
        <p>{message}</p>
        <p><a href="about:welcome">Başlangıç sayfasına dön</a></p>
    </div>
    {script}
</body>
</html>
"#,
            css = crate::page_styles::error_css(),
            title = Self::escape_html(title),
            url = Self::escape_html(url),
            message = Self::escape_html(message),
            script = Self::internal_nav_script()
        )
    }

    fn escape_html(text: &str) -> String {
        let mut escaped = String::with_capacity(text.len());
        for ch in text.chars() {
            match ch {
                '&' => escaped.push_str("&amp;"),
                '<' => escaped.push_str("&lt;"),
                '>' => escaped.push_str("&gt;"),
                '"' => escaped.push_str("&quot;"),
                '\'' => escaped.push_str("&#39;"),
                _ => escaped.push(ch),
            }
        }
        escaped
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn about_extensions_displays_compat_report_badge_and_escapes_xss() {
        let guard = TempProfileGuard::new("ext-compat-html");
        let mut browser = guard.browser();
        let id = "jghecgabfgfdldnmbfkhmffcabddioke";
        let ext_dir = browser
            .profile_dir()
            .join("extensions")
            .join(format!("cws-{id}"));
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(
            ext_dir.join("manifest.json"),
            r#"{"manifest_version":3,"name":"CompatExt","version":"1.0","update_url":"https://clients2.google.com/service/update2/crx","permissions":["storage","sidePanel"]}"#,
        )
        .unwrap();
        browser.record_extension_installed("CompatExt".to_string(), ext_dir.clone(), "1.0");
        let active_dir = browser
            .profile_dir()
            .join("extensions-active")
            .join(format!("cws-{id}"));
        crate::extension_compat::compile_extension_to_active_dir(&ext_dir, &active_dir, None)
            .unwrap();

        let mut report = crate::extension_compat::read_compat_report(&active_dir).unwrap();
        report.warnings.push("<tag>".into());
        std::fs::write(active_dir.join(crate::extension_compat::COMPAT_STAMP_FILE),
            serde_json::to_vec(&report).unwrap()).unwrap();
        let html = browser.extensions_html();
        for page in [&html, &browser.extension_details_html(id)] {
            assert!(page.contains("Kısmi uyumlu · Yamalar:"));
            assert!(page.contains(" · Not: "));
            assert!(page.contains("&lt;tag&gt;"));
            assert!(!page.contains("<tag>"));
        }
        report.tier = crate::extension_compat::CompatTier::Adapted;
        std::fs::write(
            active_dir.join(crate::extension_compat::COMPAT_STAMP_FILE),
            serde_json::to_vec(&report).unwrap(),
        )
        .unwrap();
        assert!(browser.extension_details_html(id).contains("Otomatik uyarlandı"));
        assert!(html.contains("strip_update_url"));
        assert!(html.contains("sidePanel"));
    }

    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempProfileGuard {
        dir: PathBuf,
        path: PathBuf,
    }

    impl TempProfileGuard {
        fn new(name: &str) -> Self {
            let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "oxibrowser-test-{name}-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join("profile.json");
            Self { dir, path }
        }

        fn browser(&self) -> Browser {
            Browser::with_profile(ProfileStore::load_from_path(self.path.clone()))
        }

        fn sync_path(&self) -> PathBuf {
            self.dir.join("profile-sync.json")
        }
    }

    impl Drop for TempProfileGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn about_navigation_updates_history() {
        let g = TempProfileGuard::new("about_nav");
        let mut browser = g.browser();
        browser.new_tab("");

        browser.load_url_sync("about:welcome");
        browser.load_url_sync("about:version");

        assert_eq!(browser.current_url, "about:version");
        assert!(browser.go_back());
        assert_eq!(browser.current_url, "about:welcome");
        assert!(browser.go_forward());
        assert_eq!(browser.current_url, "about:version");
    }

    #[test]
    fn link_hit_testing_resolves_relative_href() {
        let g = TempProfileGuard::new("link_hit");
        let mut browser = g.browser();
        browser.new_tab("");
        browser.parse_and_render(
            r#"<html><body><p><a href="/docs">Docs</a></p></body></html>"#,
            "https://example.com/start",
        );

        let mut href = None;
        for y in 0..120 {
            for x in 0..220 {
                href = browser.link_at(x as f32, y as f32);
                if href.is_some() {
                    break;
                }
            }
            if href.is_some() {
                break;
            }
        }

        assert_eq!(href.as_deref(), Some("https://example.com/docs"));
    }

    #[test]
    fn stylesheet_is_reset_between_pages() {
        let g = TempProfileGuard::new("css_reset");
        let mut browser = g.browser();
        browser.new_tab("");
        browser.parse_and_render(
            "<html><head><style>body { background: red; }</style></head><body>One</body></html>",
            "about:first",
        );
        assert!(!browser.stylesheet.rules.is_empty());

        browser.parse_and_render("<html><body>Two</body></html>", "about:second");
        assert!(browser.stylesheet.rules.is_empty());
    }

    #[test]
    fn canvas_background_prefers_body_over_html() {
        let g = TempProfileGuard::new("bg_body");
        let mut browser = g.browser();
        browser.new_tab("");
        browser.parse_and_render(
            r#"
            <html>
                <head><style>html { background: #010203; } body { background: #f8fafc; }</style></head>
                <body>Welcome</body>
            </html>
            "#,
            "about:test",
        );

        assert_eq!(
            browser.canvas_background_color(),
            Color::new(248, 250, 252, 255)
        );
    }

    #[test]
    fn canvas_background_uses_html_when_body_is_transparent() {
        let g = TempProfileGuard::new("bg_html");
        let mut browser = g.browser();
        browser.new_tab("");
        browser.parse_and_render(
            r#"
            <html>
                <head><style>html { background: #0a141e; } body { background: transparent; }</style></head>
                <body>Welcome</body>
            </html>
            "#,
            "about:test",
        );

        assert_eq!(
            browser.canvas_background_color(),
            Color::new(10, 20, 30, 255)
        );
    }

    #[test]
    fn canvas_background_falls_back_to_white() {
        let g = TempProfileGuard::new("bg_white");
        let mut browser = g.browser();
        browser.new_tab("");
        browser.parse_and_render("<html><body>Welcome</body></html>", "about:test");

        assert_eq!(browser.canvas_background_color(), Color::WHITE);
    }

    #[test]
    fn relayout_clamps_scroll_offset_to_new_viewport() {
        let g = TempProfileGuard::new("relayout");
        let mut browser = g.browser();
        browser.new_tab("");
        browser.parse_and_render(
            r#"<html><body style="height: 1000px;">Tall page</body></html>"#,
            "about:test",
        );

        browser.relayout(400.0, 200.0);
        browser.scroll_by(900.0);
        assert!(browser.scroll_offset > 0.0);

        browser.relayout(400.0, 2000.0);
        assert_eq!(browser.scroll_offset, 0.0);
    }

    #[test]
    fn zoom_presets_step_like_chrome() {
        let g = TempProfileGuard::new("zoom");
        let mut browser = g.browser();
        browser.new_tab("about:welcome");

        assert_eq!(browser.zoom_in(), 110);
        assert_eq!(browser.zoom_out(), 100);
        assert_eq!(browser.set_active_zoom(126), 125);
        assert_eq!(browser.reset_zoom(), DEFAULT_ZOOM_PERCENT);
    }

    #[test]
    fn bookmark_toggle_dedupes_by_url() {
        let g = TempProfileGuard::new("bookmark");
        let mut browser = g.browser();
        browser.new_tab("https://example.com");

        assert!(browser.toggle_bookmark_active());
        assert_eq!(browser.profile.data.bookmarks.len(), 1);
        assert_eq!(browser.status_message, "Yer imi eklendi");
        browser.profile.flush().unwrap();
        assert_eq!(ProfileStore::load_from_path(g.path.clone()).data.bookmarks.len(), 1);

        assert!(!browser.toggle_bookmark_active());
        assert!(browser.profile.data.bookmarks.is_empty());
        assert_eq!(browser.status_message, "Yer imi kaldırıldı");
        browser.profile.flush().unwrap();
        assert!(ProfileStore::load_from_path(g.path.clone()).data.bookmarks.is_empty());

        browser.new_incognito_tab("https://secret.example");
        assert!(!browser.toggle_bookmark_active());
        assert!(browser.profile.data.bookmarks.is_empty());
    }

    #[test]
    fn bookmark_toggle_reports_background_write_errors() {
        let g = TempProfileGuard::new("bookmark_err");
        let mut browser = g.browser();
        let tab_id = browser.new_tab("https://example.com");
        if let Some(tab) = browser.tab_mut(tab_id) {
            tab.history = (0..10).map(|i| format!("https://example.com/{i}")).collect();
        }
        // Dizin engeli ile arka plan yazım hatasını ve sonraki kurtarmayı doğrula.
        let _ = std::fs::remove_file(&g.path);
        std::fs::create_dir_all(&g.path).unwrap();
        assert!(browser.toggle_bookmark_active());
        assert!(browser.profile.flush().is_err());
        assert!(browser.profile.last_write_error().is_some());
        std::fs::remove_dir_all(&g.path).unwrap();
        assert!(browser.profile.save().is_ok());
        assert!(browser.profile.last_write_error().is_none());
    }

    #[test]
    fn profile_store_orders_background_and_explicit_saves() {
        let guard = TempProfileGuard::new("ordered_saves");
        let mut browser = guard.browser();
        for index in 0..100 {
            browser.new_tab(&format!("https://example.test/{index}"));
            browser.persist_session();
            browser.profile.data.settings.home_url = format!("https://home.test/{index}");
            browser.profile.save().unwrap();
        }
        browser.profile.flush().unwrap();
        let mut restored = guard.browser();
        restored.restore_session_or_welcome(None);
        assert_eq!(restored.tabs.len(), 100);
        assert_eq!(restored.current_url, "https://example.test/99");
        assert_eq!(restored.profile.data.settings.home_url, "https://home.test/99");
    }

    #[cfg(windows)]
    #[test]
    fn profile_store_preserves_previous_file_on_write_error_and_retries() {
        use std::os::windows::fs::OpenOptionsExt;

        let guard = TempProfileGuard::new("retry_save");
        let mut store = ProfileStore::load_from_path(guard.path.clone());
        store.save().unwrap();
        let previous = std::fs::read(&guard.path).unwrap();
        // FILE_SHARE_READ izin verir, yazma ve dosya değişimini engeller.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&guard.path)
            .unwrap();
        store.data.settings.home_url = "https://home.test/".to_string();
        store.save_background();
        assert!(store.flush().is_err());
        assert!(store.last_write_error().is_some());
        assert_eq!(std::fs::read(&guard.path).unwrap(), previous);
        drop(held);
        store.save().unwrap();
        assert!(store.last_write_error().is_none());
        assert_eq!(guard.browser().profile.data.settings.home_url, "https://home.test/");
    }

    fn assert_profile_protected(path: &std::path::Path, expected: &[u8]) {
        let mut store = ProfileStore::load_from_path(path.to_owned());
        assert!(store.last_write_error().is_some());
        assert!(store.save().is_err());
        assert!(store.clone().save().is_err());
        store.save_background();
        store.save_session_background(1, 1, 1, None);
        assert!(store.save_title_deferred(1, "test").is_err());
        assert!(store.flush().is_err());
        assert!(store.bg_writer.get().is_none());
        drop(store);
        assert_eq!(std::fs::read(path).unwrap(), expected);
    }

    #[test]
    fn profile_guard_rejects_corrupt_or_incompatible_input_without_renaming() {
        let g = TempProfileGuard::new("guard_bad");
        for input in [&b""[..], b"{", b"\xff\xfe", b"null", b"[]", br#"{"tabs":1,"bookmarks":"wrong"}"#] {
            std::fs::write(&g.path, input).unwrap();
            assert_profile_protected(&g.path, input);
            assert!(!crypto::key_path_for_profile(&g.path).exists());
        }
    }

    #[test]
    fn profile_guard_does_not_overwrite_repaired_file_until_reopened() {
        let g = TempProfileGuard::new("guard_reopen");
        std::fs::write(&g.path, b"broken").unwrap();
        let mut browser = g.browser();
        let id = browser.new_tab("about:profile-save");
        browser.switch_to_tab_id(id);
        let html = browser.profile_save_html();
        assert!(html.contains("Kaydedilemedi"));
        assert!(html.contains("about:profile-exit-request"));
        assert!(!html.contains("about:profile-retry"));
        let good = br#"{"settings":{"home_url":"https://restored.test/"}}"#;
        std::fs::write(&g.path, good).unwrap();
        browser.plan_navigation("about:profile-retry");
        assert!(browser.profile.flush().is_err());
        browser.plan_navigation("about:profile-exit-confirm");
        assert!(!browser.pending_exit_without_saving);
        browser.plan_navigation("about:profile-exit-request");
        browser.plan_navigation("about:profile-exit-confirm");
        assert!(browser.pending_exit_without_saving);
        drop(browser);
        assert_eq!(std::fs::read(&g.path).unwrap(), good);
        let reopened = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reopened.data.settings.home_url, "https://restored.test/");
        reopened.save().unwrap();
    }

    #[test]
    fn profile_guard_preserves_data_if_key_is_invalid_or_missing() {
        let g = TempProfileGuard::new("guard_key");
        let key = crypto::key_path_for_profile(&g.path);
        let profile = br#"{"passwords":[{"origin":"https://example.test","username":"demo","password":"enc:v1:fixture","updated_at":1}]}"#;
        std::fs::write(&g.path, profile).unwrap();
        assert_profile_protected(&g.path, profile);
        assert!(!key.exists());
        std::fs::write(&key, b"bad-key").unwrap();
        assert_profile_protected(&g.path, profile);
        assert_eq!(std::fs::read(&key).unwrap(), b"bad-key");
    }

    #[test]
    fn profile_guard_allows_normal_use_after_the_original_key_returns() {
        let g = TempProfileGuard::new("guard_restore_key");
        let key = crypto::key_path_for_profile(&g.path);
        let mut store = ProfileStore::load_from_path(g.path.clone());
        let aad = VaultCipher::credential_aad("https://example.test", "test");
        store.data.passwords.push(PasswordCredential {
            origin: "https://example.test".into(),
            username: "test".into(),
            password: store.vault.encrypt("fixture", &aad).unwrap(),
            updated_at: 1,
        });
        store.save().unwrap();
        drop(store);
        let moved = g.dir.join("held.key");
        std::fs::rename(&key, &moved).unwrap();
        let original = std::fs::read(&g.path).unwrap();
        let mut browser = g.browser();
        assert!(browser.profile.data.passwords.is_empty());
        assert!(!browser.save_password_for_url("https://example.test", "test", "temporary"));
        std::fs::rename(&moved, &key).unwrap();
        assert!(browser.profile.save().is_err());
        drop(browser);
        assert_eq!(std::fs::read(&g.path).unwrap(), original);
        let reopened = ProfileStore::load_from_path(g.path.clone());
        let saved = &reopened.data.passwords[0].password;
        assert_eq!(reopened.vault.decrypt_or_legacy(saved, &aad).unwrap().0, "fixture");
        reopened.save().unwrap();
    }

    #[test]
    fn profile_guard_does_not_replace_a_file_that_replaced_a_directory() {
        let g = TempProfileGuard::new("guard_directory");
        std::fs::create_dir(&g.path).unwrap();
        let mut browser = g.browser();
        browser.new_tab("about:profile-save");
        std::fs::remove_dir(&g.path).unwrap();
        std::fs::write(&g.path, b"{}").unwrap();
        browser.plan_navigation("about:profile-retry");
        assert!(browser.profile.save().is_err());
        drop(browser);
        assert_eq!(std::fs::read(&g.path).unwrap(), b"{}");
    }

    #[cfg(unix)]
    #[test]
    fn profile_guard_does_not_replace_dangling_symlink() {
        let g = TempProfileGuard::new("guard_link");
        let target = g.dir.join("missing.json");
        std::os::unix::fs::symlink(&target, &g.path).unwrap();
        let store = ProfileStore::load_from_path(g.path.clone());
        assert!(store.save().is_err());
        assert_eq!(std::fs::read_link(&g.path).unwrap(), target);
        assert!(!target.exists());
    }

    #[cfg(windows)]
    #[test]
    fn profile_guard_preserves_file_after_read_lock_is_released() {
        use std::os::windows::fs::OpenOptionsExt;
        let g = TempProfileGuard::new("guard_lock");
        std::fs::write(&g.path, b"{}").unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&g.path).unwrap();
        let store = ProfileStore::load_from_path(g.path.clone());
        drop(lock);
        assert!(store.save().is_err());
        assert_eq!(std::fs::read(&g.path).unwrap(), b"{}");
    }

    #[test]
    fn profile_store_loads_saved_json_and_falls_back_on_bad_json() {
        let g = TempProfileGuard::new("profile_store");
        let store = ProfileStore {
            path: g.path.clone(),
            data: ProfileData {
                bookmarks: vec![Bookmark {
                    id: 1,
                    title: "Example".to_string(),
                    url: "https://example.com".to_string(),
                    folder: String::new(),
                    created_at: 1,
                }],
                ..ProfileData::default()
            },
            vault: VaultCipher::load_or_create_for_profile(&g.path).unwrap(),
            store_id: next_profile_store_id(),
            write_block: None,
            bg_writer: Arc::default(),
        };
        store.save().unwrap();

        let loaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(loaded.data.bookmarks.len(), 1);

        std::fs::write(&g.path, "{not json").unwrap();
        let fallback = ProfileStore::load_from_path(g.path.clone());
        assert!(fallback.data.bookmarks.is_empty());
    }

    #[test]
    #[ignore = "local profile I/O timing, run with --ignored --nocapture"]
    fn benchmark_profile_flush_stages() {
        let g = TempProfileGuard::new("flush_bench");
        crate::flush_bench::run(|| g.browser());
    }

    #[test]
    fn profile_store_background_save_serializes_pretty_json_and_flushes_on_drop() {
        let g = TempProfileGuard::new("bg_pretty_drop");
        let expected_pretty = {
            let mut store = ProfileStore::load_from_path(g.path.clone());
            store.data.bookmarks.push(Bookmark {
                id: 1,
                title: "Rust".to_string(),
                url: "https://www.rust-lang.org".to_string(),
                folder: String::new(),
                created_at: 42,
            });
            let expected = serde_json::to_string_pretty(&store.data).unwrap();
            store.save_background();
            expected
        };

        let on_disk = std::fs::read_to_string(&g.path).expect("profil dosyası yazılmış olmalı");
        assert_eq!(on_disk, expected_pretty);
        let loaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(loaded.data.bookmarks.len(), 1);
        assert_eq!(loaded.data.bookmarks[0].title, "Rust");
    }

    #[test]
    fn profile_snapshot_reuses_unchanged_arcs_and_matches_pretty_json() {
        let g = TempProfileGuard::new("snapshot_share");
        let mut browser = g.browser();
        let t1 = browser.new_tab("https://one.example");
        let t2 = browser.new_tab("https://two.example");
        browser.new_incognito_tab("https://secret.example");
        browser.new_tab("about:profile-save");
        if let Some(tab) = browser.tab_mut(t1) {
            tab.history = (0..20).map(|i| format!("https://one.example/{i}")).collect();
            tab.history_pos = 19;
        }
        if let Some(tab) = browser.tab_mut(t2) {
            tab.history = (0..10).map(|i| format!("https://two.example/{i}")).collect();
            tab.history_pos = 9;
        }
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Rust".to_string(),
            url: "https://www.rust-lang.org".to_string(),
            folder: String::new(),
            created_at: 1,
        });
        browser.profile.data.history.push(HistoryEntry {
            title: "One".to_string(),
            url: "https://one.example/19".to_string(),
            visited_at: 2,
        });
        browser.profile.data.settings.shield_enabled = Some(true);
        browser.persist_session();
        browser.profile.flush().unwrap();

        let mut cache = CachedProfileSnapshot::default();
        let first = cache.snapshot(&browser.profile.data);
        let first_json = serde_json::to_string_pretty(&first).unwrap();
        let expected_first = serde_json::to_string_pretty(&browser.profile.data).unwrap();
        assert_eq!(first_json, expected_first);
        assert_eq!(first.session_tabs.0.len(), 2);

        browser.update_tab_title(t1, "Güncel Başlık");
        browser.profile.flush().unwrap();

        let second = cache.snapshot(&browser.profile.data);
        assert!(Arc::ptr_eq(&first.bookmarks.0, &second.bookmarks.0));
        assert!(first.history.chunks_ptr_eq(&second.history));
        assert!(Arc::ptr_eq(&first.settings.0, &second.settings.0));
        assert!(Arc::ptr_eq(&first.tab_groups.0, &second.tab_groups.0));
        assert!(Arc::ptr_eq(&first.session_tabs.0[0].url.0, &second.session_tabs.0[0].url.0));
        assert!(Arc::ptr_eq(
            &first.session_tabs.0[0].history.0,
            &second.session_tabs.0[0].history.0
        ));
        assert!(Arc::ptr_eq(
            &first.session_tabs.0[1].title.0,
            &second.session_tabs.0[1].title.0
        ));
        assert!(Arc::ptr_eq(
            &first.session_tabs.0[1].history.0,
            &second.session_tabs.0[1].history.0
        ));
        assert!(!Arc::ptr_eq(
            &first.session_tabs.0[0].title.0,
            &second.session_tabs.0[0].title.0
        ));
        assert_eq!(second.session_tabs.0[0].title.0.as_ref(), "Güncel Başlık");

        let disk = std::fs::read_to_string(&g.path).unwrap();
        let expected_second = serde_json::to_string_pretty(&browser.profile.data).unwrap();
        assert_eq!(disk, expected_second);
        assert!(!disk.contains("secret.example"));
        assert!(!disk.contains("about:profile-save"));
    }

    #[test]
    fn title_updates_skip_private_and_profile_error_and_avoid_full_snapshots() {
        let g = TempProfileGuard::new("title_coalesce");
        let mut browser = g.browser();
        let normal = browser.new_tab("https://one.example");
        let private = browser.new_incognito_tab("https://secret.example");
        let error_tab = browser.new_tab("about:profile-save");
        browser.persist_session();
        browser.profile.flush().unwrap();

        let history = browser.profile.writer_state().cache.lock().unwrap()
            .session_tabs.0[0].history.0.clone();
        let before = std::fs::read(&g.path).unwrap();
        browser.update_tab_title(private, "Gizli Başlık");
        browser.update_tab_title(error_tab, "Hata Başlığı");
        browser.profile.flush().unwrap();
        assert_eq!(std::fs::read(&g.path).unwrap(), before);
        assert_eq!(browser.tab(private).unwrap().title, "Gizli Başlık");
        assert_eq!(browser.tab(error_tab).unwrap().title, "Hata Başlığı");

        // 25 normal başlık güncellemesi tam snapshot almadan birleştirilir ve flush son değeri yazar.
        for i in 0..25 {
            browser.update_tab_title(normal, &format!("Başlık {i}"));
        }
        assert!(Arc::ptr_eq(&history, &browser.profile.writer_state().cache.lock().unwrap()
            .session_tabs.0[0].history.0));
        browser.profile.flush().unwrap();
        let disk = std::fs::read_to_string(&g.path).unwrap();
        assert_eq!(disk, serde_json::to_string_pretty(&browser.profile.data).unwrap());
        assert!(disk.contains("Başlık 24"));
        assert!(!disk.contains("Gizli Başlık"));
        assert!(!disk.contains("Hata Başlığı"));

        // Acil kayıt hemen ardından başlık A->B->A salınımı yapsa bile acil veri kaybolmaz.
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Acil".to_string(),
            url: "https://urgent.example".to_string(),
            folder: String::new(),
            created_at: 7,
        });
        browser.profile.save_background();
        browser.update_tab_title(normal, "Geçici");
        browser.update_tab_title(normal, "Başlık 24");
        browser.profile.flush().unwrap();
        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.bookmarks.len(), 1);
        assert_eq!(reloaded.data.bookmarks[0].url, "https://urgent.example");
        assert_eq!(reloaded.data.session_tabs[0].title, "Başlık 24");
    }

    #[test]
    fn dropping_browser_flushes_the_latest_deferred_title() {
        let g = TempProfileGuard::new("drop_flush_title");
        {
            let mut browser = g.browser();
            let id = browser.new_tab("about:welcome");
            browser.persist_session();
            browser.update_tab_title(id, "Last title");
        }
        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.session_tabs[0].title, "Last title");
    }

    #[test]
    fn refresh_session_tabs_reorders_and_sync_tab_in_place_reuses_history_prefix() {
        let g = TempProfileGuard::new("reorder_history");
        let mut browser = g.browser();
        let t1 = browser.new_tab("https://one.example");
        let t2 = browser.new_tab("https://two.example");
        if let Some(tab) = browser.tab_mut(t1) {
            tab.history = vec!["https://one.example/0".into(), "https://one.example/1".into()];
            tab.history_pos = 1;
        }
        browser.persist_session();
        let mut cache = CachedProfileSnapshot::default();
        let first = cache.snapshot(&browser.profile.data);
        let t1_hist_ptr = first.session_tabs.0[0].history.0.clone();

        // Sıra değişimi sonrası t1'in history Arc'ı korunmalı.
        browser.tabs.swap(0, 1);
        browser.persist_session();
        let reordered = cache.snapshot(&browser.profile.data);
        assert_eq!(reordered.session_tabs.0[0].id, t2);
        assert_eq!(reordered.session_tabs.0[1].id, t1);
        assert!(Arc::ptr_eq(&reordered.session_tabs.0[1].history.0, &t1_hist_ptr));

        // Genel mutable alan değişikliği açık persist_session çağrısında yansıtılmalı.
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Doğrudan".into(),
            url: "https://direct.example".into(),
            folder: String::new(),
            created_at: 9,
        });
        browser.persist_session();
        browser.profile.flush().unwrap();
        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.bookmarks.len(), 1);
        assert_eq!(reloaded.data.session_tabs[0].id, t2);

        // sync_tab_in_place önek String tamponlarını koruyup ekleme ve kısaltmayı doğru uygular.
        let mut dst = test_tab(10, "https://a.example");
        dst.history = vec!["https://a.example/0".into(), "https://a.example/1".into()];
        let prefix_ptr = dst.history[0].as_ptr();
        let mut src = dst.clone();
        src.history.push("https://a.example/2".into());
        Browser::sync_tab_in_place(&mut dst, &src);
        assert_eq!(dst.history, src.history);
        assert_eq!(dst.history[0].as_ptr(), prefix_ptr);
        src.history.truncate(1);
        Browser::sync_tab_in_place(&mut dst, &src);
        assert_eq!(dst.history, vec!["https://a.example/0".to_string()]);
    }

    #[test]
    fn finish_tab_load_persists_history_and_session_together() {
        let g = TempProfileGuard::new("finish_load_history");
        let mut browser = g.browser();
        let tab_id = browser.new_tab("about:welcome");
        browser.update_tab_title(tab_id, "Örnek Sayfa");
        browser.finish_tab_load(tab_id, "https://example.test/page");
        browser.profile.flush().unwrap();

        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.history.len(), 1);
        assert_eq!(reloaded.data.history[0].url, "https://example.test/page");
        assert_eq!(reloaded.data.session_tabs.len(), 1);
        assert_eq!(reloaded.data.session_tabs[0].url, "https://example.test/page");
        assert_eq!(reloaded.data.session_tabs[0].title, "Örnek Sayfa");
    }

    #[test]
    fn interactive_preferences_persist_after_flush() {
        let g = TempProfileGuard::new("interactive_prefs_flush");
        let mut browser = g.browser();
        browser.set_theme_mode(crate::theme::ThemeMode::Dark);
        assert!(browser.toggle_vertical_tabs());
        assert!(browser.toggle_bookmarks_bar());
        assert!(browser.toggle_new_tab_uses_home());
        browser.toggle_auto_purge_tracker_cookies();
        assert!(!browser.toggle_ubol_adblock());
        browser.profile.flush().unwrap();

        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.settings.theme_mode, crate::theme::ThemeMode::Dark);
        assert!(reloaded.data.settings.vertical_tabs);
        assert!(reloaded.data.settings.show_bookmarks_bar);
        assert!(reloaded.data.settings.new_tab_uses_home);
        assert!(!reloaded.data.settings.auto_purge_tracker_cookies);
        assert!(!reloaded.data.settings.adblock_ubol_enabled);
        assert_eq!(reloaded.data.settings.shield_enabled, Some(false));
    }

    #[test]
    fn restore_session_rehydrates_tabs_and_active_index() {
        let g = TempProfileGuard::new("session_restore");
        let mut browser = g.browser();
        browser.profile.data.session_tabs = vec![
            test_tab(7, "https://one.example"),
            test_tab(8, "https://two.example"),
        ];
        browser.profile.data.active_tab = 1;

        browser.restore_session_or_welcome(None);

        assert_eq!(browser.tabs.len(), 2);
        assert_eq!(browser.active_tab_id(), Some(8));
        assert_eq!(browser.current_url, "https://two.example");
        assert_eq!(browser.next_tab_id, 9);
    }

    #[test]
    fn restore_session_with_initial_url_preserves_normal_pinned_and_grouped_tabs() {
        use crate::tab_groups::TabGroupColor;
        let g = TempProfileGuard::new("session_restore_cli");
        let mut b = g.browser();
        b.profile.data.settings.restore_session = true;
        let normal_id = b.new_tab("https://normal.example");
        let pinned_id = b.new_tab("https://pinned.example");
        b.tab_mut(pinned_id).unwrap().pinned = true;
        let grouped_id = b.new_tab("https://grouped.example");
        let gid = b.tab_groups.create_group("İş", TabGroupColor::Teal);
        b.tab_mut(grouped_id).unwrap().group_id = Some(gid);
        let _incog_id = b.new_incognito_tab("https://private.example");
        b.persist_session();
        b.profile.flush().unwrap();

        let mut restored = g.browser();
        restored.restore_session_or_welcome(Some("https://cli.example"));

        assert_eq!(restored.tabs.len(), 4);
        assert_eq!(restored.tabs[0].id, normal_id);
        assert_eq!(restored.tabs[0].url, "https://normal.example");
        assert_eq!(restored.tabs[1].id, pinned_id);
        assert!(restored.tabs[1].pinned);
        assert_eq!(restored.tabs[2].id, grouped_id);
        assert_eq!(
            restored.tab_groups.group_for_tab(grouped_id).unwrap().title,
            "İş"
        );
        assert_eq!(restored.active_tab, 3);
        assert_eq!(restored.current_url, "https://cli.example");
        assert!(!restored.tabs.iter().any(|t| t.incognito));

        // restore_session kapalıyken yalnızca komut satırı URL'si açılır.
        let mut disabled = g.browser();
        disabled.profile.data.settings.restore_session = false;
        disabled.restore_session_or_welcome(Some("https://only-cli.example"));
        assert_eq!(disabled.tabs.len(), 1);
        assert_eq!(disabled.current_url, "https://only-cli.example");
        assert_eq!(disabled.active_tab, 0);
    }

    #[test]
    fn password_manager_encrypts_at_rest_and_dedupes() {
        let g = TempProfileGuard::new("password_enc");
        let mut browser = g.browser();

        assert!(browser.save_password_for_url(
            "https://example.com/login",
            "kutay@example.com",
            "SuperSecretOne"
        ));
        assert!(browser.save_password_for_url(
            "https://example.com/account",
            "kutay@example.com",
            "SuperSecretTwo"
        ));

        let raw_json = std::fs::read_to_string(&g.path).unwrap();
        assert!(!raw_json.contains("SuperSecretTwo"));
        assert!(raw_json.contains(crypto::ENC_PREFIX));

        let credentials = browser.credentials_for_url("https://example.com/dashboard");
        assert_eq!(credentials.len(), 1);
        assert_eq!(credentials[0].origin, "https://example.com");
        assert_eq!(credentials[0].password, "SuperSecretTwo");
        assert!(browser
            .credentials_for_url("https://other.example")
            .is_empty());
    }

    #[test]
    fn password_manager_rejects_insecure_http_and_background_incognito() {
        let g = TempProfileGuard::new("password_sec");
        let mut browser = g.browser();
        let normal_id = browser.new_tab("https://normal.example");
        let incog_id = browser.new_incognito_tab("https://secret.example");

        // İstemci HTTP (localhost dışı) reddedilmeli
        assert!(!browser.save_password_for_tab(Some(normal_id), "http://insecure.example/login", "u", "p"));
        // Gizli sekmeden gelen kayıt aktif sekme normal olsa bile reddedilmeli
        browser.switch_to_tab_id(normal_id);
        assert!(!browser.save_password_for_tab(Some(incog_id), "https://secret.example/login", "u", "p"));
        // Localhost HTTP geliştirme amaçlı izinli
        assert!(browser.save_password_for_tab(Some(normal_id), "http://localhost:3000/login", "dev", "pw"));
    }

    #[test]
    fn queued_children_keep_source_mode_after_parent_closes() {
        let guard = TempProfileGuard::new("queued_children");
        let mut browser = guard.browser();
        let normal = browser.new_tab("https://normal.example");
        let private = browser.new_incognito_tab("https://private.example");
        browser.queue_new_tab_from(normal, "https://normal.example/child".into());
        browser.queue_new_tab_from(private, "https://private.example/child".into());
        assert!(browser.close_tab_by_id(private));
        assert!(!browser.close_tab_by_id(normal));
        assert_eq!(browser.open_pending_new_tabs(), 2);
        assert!(!browser.tabs[1].incognito);
        assert!(browser.tabs[2].incognito);
        let child = browser.tabs[2].id;
        assert!(browser.close_tab_by_id(child));
        browser.finish_tab_load(child, "https://private.example/late");
        assert!(browser.profile.data.history.is_empty());
        assert!(browser.closed_tabs.is_empty());
        browser.profile.flush().unwrap();
        let disk = std::fs::read_to_string(&guard.path).unwrap();
        assert!(disk.contains("normal.example/child"));
        assert!(!disk.contains("private.example"));
    }

    #[test]
    fn download_completion_uses_source_and_target_when_urls_match() {
        let guard = TempProfileGuard::new("download_identity");
        let mut browser = guard.browser();
        let first = browser.new_tab("https://one.example");
        let second = browser.new_tab("https://two.example");
        let url = "https://files.example/report.pdf";
        let path_a = guard.dir.join("a.pdf");
        let path_b = guard.dir.join("b.pdf");
        browser.record_download_started_for_tab(first, url.into(), path_a.clone());
        browser.record_download_started_for_tab(second, url.into(), path_b.clone());
        browser.record_download_finished_for_tab(first, url.into(), Some(path_a), true);
        browser.record_download_finished_for_tab(second, url.into(), None, false);
        assert_eq!(browser.profile.data.downloads[0].state, DownloadState::Completed);
        assert_eq!(browser.profile.data.downloads[1].state, DownloadState::Failed);
        assert_eq!(browser.profile.data.downloads[1].path, Some(path_b));
    }

    #[test]
    fn duplicate_same_tab_downloads_reconcile_ambiguous_failures_and_release_paths() {
        let guard = TempProfileGuard::new("download_ambiguous");
        let mut browser = guard.browser();
        let tab = browser.new_tab("https://one.example");
        let other_tab = browser.new_tab("https://two.example");
        let private_tab = browser.new_incognito_tab("https://secret.example");
        let url = "https://files.example/report.pdf";
        let path_1 = guard.dir.join("report.pdf");
        let path_2 = guard.dir.join("report (1).pdf");
        let path_3 = guard.dir.join("report (2).pdf");
        let other_path = guard.dir.join("other.pdf");
        let private_1 = guard.dir.join("priv1.pdf");
        let private_2 = guard.dir.join("priv2.pdf");

        // 1) One no-path failure followed by path-based completion reconciles the other
        //    same-tab download to Failed without touching other tabs or private tabs.
        browser.record_download_started_for_tab(tab, url.into(), path_1.clone());
        browser.record_download_started_for_tab(tab, url.into(), path_2.clone());
        browser.record_download_started_for_tab(other_tab, url.into(), other_path.clone());
        browser.record_download_started_for_tab(private_tab, url.into(), private_1.clone());
        browser.record_download_started_for_tab(private_tab, url.into(), private_2.clone());

        browser.record_download_finished_for_tab(tab, url.into(), None, false);
        assert_eq!(browser.profile.data.downloads[0].state, DownloadState::InProgress);
        assert_eq!(browser.profile.data.downloads[1].state, DownloadState::InProgress);
        assert_eq!(browser.profile.data.downloads[2].state, DownloadState::InProgress);

        // A third download started after the failure must not be blamed for it.
        browser.record_download_started_for_tab(tab, url.into(), path_3.clone());
        browser.record_download_finished_for_tab(tab, url.into(), Some(path_1.clone()), true);
        assert_eq!(browser.profile.data.downloads[0].state, DownloadState::Completed);
        assert_eq!(browser.profile.data.downloads[1].state, DownloadState::Failed);
        assert!(browser.profile.data.downloads[1].finished_at.is_some());
        assert_eq!(browser.profile.data.downloads[2].state, DownloadState::InProgress);
        assert_eq!(browser.profile.data.downloads[3].state, DownloadState::InProgress);
        // Released target path is reusable once reconciled.
        assert_eq!(browser.available_download_path(path_2.clone()), path_2);

        // Private ambiguous failures resolve independently without entering profile downloads.
        browser.record_download_finished_for_tab(private_tab, url.into(), None, false);
        browser.record_download_finished_for_tab(private_tab, url.into(), None, false);
        assert_eq!(browser.available_download_path(private_1.clone()), private_1);
        assert_eq!(browser.available_download_path(private_2.clone()), private_2);
        assert_eq!(browser.profile.data.downloads.len(), 4);

        // Remaining normal downloads on tab 1 & tab 2 remain unaffected.
        browser.record_download_finished_for_tab(tab, url.into(), Some(path_3), true);
        browser.record_download_finished_for_tab(other_tab, url.into(), Some(other_path), true);
        assert_eq!(browser.profile.data.downloads[2].state, DownloadState::Completed);
        assert_eq!(browser.profile.data.downloads[3].state, DownloadState::Completed);
        assert!(browser.pending_downloads.is_empty());
        assert!(browser.ambiguous_download_failures.is_empty());

        // 2) All no-path failures resolve immediately when failure count reaches pending count.
        let p_a = guard.dir.join("dup_a.bin");
        let p_b = guard.dir.join("dup_b.bin");
        let dup_url = "https://files.example/dup.bin";
        browser.record_download_started_for_tab(tab, dup_url.into(), p_a.clone());
        browser.record_download_started_for_tab(tab, dup_url.into(), p_b.clone());
        browser.record_download_finished_for_tab(tab, dup_url.into(), None, false);
        browser.record_download_finished_for_tab(tab, dup_url.into(), None, false);
        assert_eq!(browser.profile.data.downloads[4].state, DownloadState::Failed);
        assert_eq!(browser.profile.data.downloads[5].state, DownloadState::Failed);
        assert_eq!(browser.available_download_path(p_a.clone()), p_a);
        assert_eq!(browser.available_download_path(p_b.clone()), p_b);
        assert!(browser.pending_downloads.is_empty());
        assert!(browser.ambiguous_download_failures.is_empty());

        // 3) Deleting one in-progress download does not falsely fail its healthy sibling.
        let d_a = guard.dir.join("del_a.bin");
        let d_b = guard.dir.join("del_b.bin");
        let del_url = "https://files.example/del.bin";
        browser.record_download_started_for_tab(tab, del_url.into(), d_a);
        browser.record_download_started_for_tab(tab, del_url.into(), d_b.clone());
        browser.record_download_finished_for_tab(tab, del_url.into(), None, false);
        assert!(browser.delete_download_at(6));
        assert_eq!(browser.profile.data.downloads[6].state, DownloadState::InProgress);
        browser.record_download_finished_for_tab(tab, del_url.into(), Some(d_b), true);
        assert_eq!(browser.profile.data.downloads[6].state, DownloadState::Completed);
        assert!(browser.pending_downloads.is_empty());
        assert!(browser.ambiguous_download_failures.is_empty());
    }

    #[test]
    fn with_profile_marks_interrupted_downloads_failed_after_restart() {
        let guard = TempProfileGuard::new("download_restart");
        {
            let mut browser = guard.browser();
            browser.profile.data.downloads.push(DownloadItem {
                url: "https://files.example/unfinished.zip".to_string(),
                path: Some(guard.dir.join("unfinished.zip")),
                state: DownloadState::InProgress,
                started_at: 100,
                finished_at: None,
            });
            browser.profile.data.downloads.push(DownloadItem {
                url: "https://files.example/done.zip".to_string(),
                path: Some(guard.dir.join("done.zip")),
                state: DownloadState::Completed,
                started_at: 101,
                finished_at: Some(102),
            });
            browser.profile.save().unwrap();
        }
        let restarted = guard.browser();
        assert_eq!(restarted.profile.data.downloads[0].state, DownloadState::Failed);
        assert!(restarted.profile.data.downloads[0].finished_at.is_some());
        assert_eq!(restarted.profile.data.downloads[1].state, DownloadState::Completed);
        assert_eq!(restarted.profile.data.downloads[1].finished_at, Some(102));
        restarted.profile.flush().unwrap();
        let disk = std::fs::read_to_string(&guard.path).unwrap();
        assert!(disk.contains("\"Failed\""));
        assert!(!disk.contains("\"InProgress\""));
        let html = restarted.downloads_html();
        assert!(html.contains("Kesildi"));
    }

    #[test]
    fn phase49_native_live_progress_stability_duplicate_urls_and_incognito() {
        let guard = TempProfileGuard::new("phase49_native_live");
        let mut browser = guard.browser();
        let normal_tab = browser.new_tab("https://dl.example/page");
        let incog_tab = browser.new_incognito_tab("https://private.example/page");
        let shared_url = "https://cdn.example/archive.bin";
        let path_a = browser.available_download_path(guard.dir.join("archive.bin"));
        let op_a = browser
            .record_native_download_started(normal_tab, shared_url.to_string(), path_a.clone())
            .unwrap();
        let path_b = browser.available_download_path(guard.dir.join("archive.bin"));
        assert_ne!(path_a, path_b);
        let op_b = browser
            .record_native_download_started(normal_tab, shared_url.to_string(), path_b.clone())
            .unwrap();
        assert_ne!(op_a, op_b);

        let incog_path = guard.dir.join("secret-archive.bin");
        let op_incog = browser
            .record_native_download_started(incog_tab, shared_url.to_string(), incog_path.clone())
            .unwrap();
        assert_eq!(browser.profile.data.downloads.len(), 2);
        assert!(!browser.update_native_download_progress(
            op_incog,
            512,
            Some(1024),
            Instant::now()
        ));
        assert!(!browser.verify_cancel_download_request(op_incog, None, None));

        // action_key remains unchanged across live byte/speed/ETA updates.
        browser.profile.flush().unwrap();
        let initial_disk = std::fs::read_to_string(&guard.path).unwrap();
        assert!(browser.tab_has_active_download(normal_tab));
        assert!(!browser.delete_download_at(0));
        assert!(browser.downloads_html().contains(&format!(r#"data-op-id="{op_a}""#)));
        let key_a_before = browser.profile.data.downloads[0].action_key(0);
        let key_b_before = browser.profile.data.downloads[1].action_key(1);
        let t0 = Instant::now();
        // Use the same clock origin regardless of profile flush latency.
        browser.download_live_by_op.get_mut(&op_a).unwrap().estimator =
            Some(DownloadSpeedEstimator::new(t0, 1024 * 1024));
        let total_a = 10 * 1024 * 1024_u64;
        assert!(browser.update_native_download_progress(op_a, 1024 * 1024, Some(total_a), t0));
        // Unstable initial sample: speed may appear after >=200ms, ETA waits for stability.
        assert!(browser.update_native_download_progress(
            op_a,
            2 * 1024 * 1024,
            Some(total_a),
            t0 + std::time::Duration::from_millis(500)
        ));
        let early_snap = browser
            .live_download_snapshot_for_index(0, &browser.profile.data.downloads[0])
            .unwrap();
        assert_eq!(early_snap.received_bytes, Some(2 * 1024 * 1024));
        assert_eq!(early_snap.total_bytes, Some(total_a));
        assert!(early_snap.speed_bps.is_some());
        assert!(early_snap.eta_secs.is_none());

        assert!(browser.update_native_download_progress(
            op_a,
            3 * 1024 * 1024,
            Some(total_a),
            t0 + std::time::Duration::from_millis(1200)
        ));
        let stable_snap = browser
            .live_download_snapshot_for_index(0, &browser.profile.data.downloads[0])
            .unwrap();
        assert!(stable_snap.speed_bps.is_some());
        assert!(stable_snap.eta_secs.is_some());
        assert_eq!(browser.profile.data.downloads[0].action_key(0), key_a_before);
        assert_eq!(browser.profile.data.downloads[1].action_key(1), key_b_before);

        // No per-chunk disk writes during progress updates.
        assert_eq!(std::fs::read_to_string(&guard.path).unwrap(), initial_disk);

        // Unknown total size on op_b never invents a percentage or ETA.
        assert!(browser.update_native_download_progress(
            op_b,
            4096,
            None,
            t0 + std::time::Duration::from_millis(500)
        ));
        let b_updates = browser.download_live_dom_updates(&[op_b]);
        assert_eq!(b_updates.len(), 1);
        assert_eq!(b_updates[0].progress_pct, None);
        assert!(b_updates[0].show_cancel);

        // Cancel verification distinguishes simultaneous same-URL rows and rejects stale keys.
        assert!(browser.verify_cancel_download_request(op_a, Some(&key_a_before), None));
        assert!(!browser.verify_cancel_download_request(op_a, Some(&key_b_before), None));
        assert!(!browser.verify_cancel_download_request(op_b, Some(&key_a_before), None));

        // Canceling op_a leaves op_b in progress.
        assert!(browser.record_native_download_finished(
            op_a,
            None,
            false,
            DownloadInterruptReason::UserCanceled,
            Some(3 * 1024 * 1024),
            Some(total_a),
        ));
        assert_eq!(browser.profile.data.downloads[0].state, DownloadState::Failed);
        assert_eq!(browser.profile.data.downloads[1].state, DownloadState::InProgress);
        assert!(!browser.verify_cancel_download_request(op_a, Some(&key_a_before), None));
        let a_updates = browser.download_live_dom_updates(&[op_a]);
        assert_ne!(a_updates[0].key, key_a_before);
        assert_eq!(a_updates[0].op_id, op_a);
        assert_eq!(a_updates[0].badge_text, "İptal edildi");
        assert!(!a_updates[0].show_cancel);

        // Deleting row 0 shifts row 1 -> index 0 while preserving op_b live state and cancelability.
        assert!(browser.delete_download_at(0));
        let shifted_key_b = browser.profile.data.downloads[0].action_key(0);
        assert!(!browser.verify_cancel_download_request(op_b, Some(&key_b_before), None));
        assert!(browser.verify_cancel_download_request(op_b, Some(&shifted_key_b), None));

        // Network disconnect reports Turkish reason.
        assert!(browser.record_native_download_finished(
            op_b,
            None,
            false,
            DownloadInterruptReason::NetworkDisconnected,
            Some(4096),
            None,
        ));
        let html = browser.downloads_html();
        assert!(html.contains("Ağ bağlantısı kesildi"));
        assert!(!html.contains("class=\"dl-cancel-btn\""));

        assert!(!browser.tab_has_active_download(normal_tab));
        let final_path = guard.dir.join("renamed.bin");
        let op = browser.record_native_download_started(normal_tab, shared_url.into(), path_a.clone()).unwrap();
        assert!(browser.record_native_download_finished(op, Some(final_path.clone()), true,
            DownloadInterruptReason::None, None, None));
        assert_eq!(browser.profile.data.downloads.last().unwrap().path.as_ref(), Some(&final_path));
        assert!(browser.download_live_dom_updates(&[op])[0].can_show);
        assert!(browser.delete_download_at(1));

        // Incognito completion never leaks to profile or HTML.
        assert!(!browser.record_native_download_finished(
            op_incog,
            Some(incog_path),
            true,
            DownloadInterruptReason::None,
            Some(1024),
            Some(1024),
        ));
        assert_eq!(browser.profile.data.downloads.len(), 1);
        assert!(!browser.downloads_html().contains("secret-archive"));

        // Detaching on tab close/crash marks active download interrupted and uncancelable.
        let path_c = guard.dir.join("detached.bin");
        let op_c = browser
            .record_native_download_started(normal_tab, "https://cdn.example/c.bin".into(), path_c)
            .unwrap();
        let detached = browser.detach_native_downloads(&[op_c], DownloadInterruptReason::Interrupted);
        assert_eq!(detached, vec![op_c]);
        assert_eq!(browser.profile.data.downloads[1].state, DownloadState::Failed);
        assert!(!browser.verify_cancel_download_request(op_c, None, None));
        assert!(browser.downloads_html().contains("Kesildi"));
    }

    #[test]
    fn incognito_tabs_are_excluded_from_persisted_session_and_history() {
        let g = TempProfileGuard::new("incog_persist");
        let mut browser = g.browser();
        browser.new_tab("https://normal.example");
        let incog_id = browser.new_incognito_tab("https://private.example");

        browser.finish_tab_load(incog_id, "https://private.example/secret");
        assert!(browser.profile.data.history.is_empty());

        browser.persist_session();
        let _ = browser.profile.flush();
        let disk = std::fs::read_to_string(&g.path).unwrap();
        assert!(!disk.contains("private.example"));
        assert!(disk.contains("normal.example"));
    }

    #[test]
    fn sync_import_handles_legacy_profile_and_preserves_duplicate_tabs() {
        let src = TempProfileGuard::new("legacy_sync");
        let dst = TempProfileGuard::new("legacy_profile");
        let legacy = serde_json::json!({
            "settings": {"restore_session": true, "home_url": "about:welcome"},
            "session_tabs": [
                {"id": 12, "url": "https://old.example/a"},
                {"id": 13, "url": "https://old.example/a"},
                {"id": 14, "url": "https://private.example/", "incognito": true}
            ],
            "active_tab": 1
        });
        let digest = crypto::sha256_hex(&serde_json::to_vec(&legacy).unwrap());
        let envelope = serde_json::json!({"version": 1, "sha256": digest, "data": legacy});
        std::fs::write(src.sync_path(), serde_json::to_vec_pretty(&envelope).unwrap()).unwrap();
        let mut browser = dst.browser();
        browser.profile.data.settings.sync_snapshot_path = Some(src.sync_path());
        browser.new_tab("about:sync");
        browser.import_sync_snapshot().unwrap();
        browser.import_sync_snapshot().unwrap();
        assert_eq!(browser.tabs.len(), 3);
        assert_eq!(browser.active_tab, 2);
        assert!(!std::fs::read_to_string(&dst.path).unwrap().contains("private.example"));
    }

    #[test]
    fn imported_groups_remap_collisions_and_deduplicate() {
        use crate::tab_groups::TabGroupColor;
        let guard = TempProfileGuard::new("group_remap");
        let mut b = guard.browser();
        b.new_tab("https://local.example");
        let gid = b.tab_groups.create_group("Yerel", TabGroupColor::Blue);
        b.active_tab_mut().unwrap().group_id = Some(gid);
        b.persist_session();
        let mut snapshot = b.profile.data.clone();
        snapshot.session_tabs[0].url = "https://import.example".into();
        snapshot.tab_groups[0].title = "Yeni".into();
        b.apply_snapshot(snapshot.clone(), true).unwrap();
        b.apply_snapshot(snapshot, true).unwrap();
        assert_eq!(b.tabs.len(), 2);
        assert_ne!(b.tabs[0].group_id, b.tabs[1].group_id);
        assert_eq!(b.tab_groups.group_for_tab(b.tabs[1].id).unwrap().title, "Yeni");
        assert_eq!(b.tab_groups.groups().len(), 2);
    }

    #[test]
    fn webview_permissions_are_scoped_resettable_and_private() {
        use crate::site_security::{PermissionKind,PermissionDecision::*};
        let guard = TempProfileGuard::new("permission_scope");
        let mut b = guard.browser();
        b.new_tab("about:permissions");
        for origin in ["http://127.0.0.1:8080", "http://localhost:8081"] {
            for kind in PermissionKind::ALL {
                for decision in [Allow, Block, Ask] {
                    b.set_site_permission(origin, kind, decision);
                    assert_eq!(b.permission_for_request(&format!("{origin}/check"), kind, false), decision);
                    assert_eq!(b.permission_for_request(origin, kind, true), Ask);
                    assert_eq!(b.permission_for_request("http://localhost:9999", kind, false), Ask);
                }
            }
            b.set_site_permission(origin, PermissionKind::Camera, Block);
            b.reset_site_permissions(origin);
            assert_eq!(b.permission_for_request(origin, PermissionKind::Camera, false), Ask);
        }
        let private = b.new_incognito_tab("about:permissions");
        let origin = "https://private.example";
        b.set_site_permission(origin, PermissionKind::Camera, Allow);
        assert_eq!(b.permission_for_request(origin, PermissionKind::Camera, true), Allow);
        assert_eq!(b.permission_for_request(origin, PermissionKind::Camera, false), Ask);
        assert!(!b.profile.data.settings.site_permissions.contains_key(origin));
        b.close_tab_by_id(private);
        assert_eq!(b.permission_for_request(origin, PermissionKind::Camera, true), Ask);
    }

    #[test]
    fn closing_an_earlier_background_tab_keeps_the_same_active_id() {
        let guard = TempProfileGuard::new("close_background");
        let mut b = guard.browser();
        let before = b.new_tab("about:welcome");
        let selected = b.new_tab("about:history");
        b.new_tab("about:downloads");
        b.switch_to_tab_id(selected);
        assert!(b.close_tab_by_id(before));
        assert_eq!(b.active_tab_id(), Some(selected));
    }

    #[test]
    fn groups_survive_restore_without_private_or_missing_members() {
        use crate::tab_groups::TabGroupColor;
        let guard = TempProfileGuard::new("groups");
        let mut b = guard.browser();
        let gid = b.tab_groups.create_group("Araştırma", TabGroupColor::Teal);
        b.tab_groups.toggle_collapse(gid);
        for i in 1..=3 {
            let id = b.new_tab(&format!("https://study.example/{i}"));
            b.tab_mut(id).unwrap().group_id = Some(gid);
        }
        b.active_tab_mut().unwrap().group_id = None;
        let private = b.new_tab_with_options("https://hidden.example", true);
        let hidden = b.tab_groups.create_group("Gizli", TabGroupColor::Blue);
        b.tab_mut(private).unwrap().group_id = Some(hidden);
        b.persist_session();
        b.profile.flush().unwrap();
        assert_eq!(b.profile.data.tab_groups.len(), 1);
        let mut restored = guard.browser();
        restored.restore_session_or_welcome(None);
        assert_eq!(restored.tabs.len(), 3);
        assert_eq!(restored.tabs[2].group_id, None);
        for tab in &restored.tabs[..2] {
            let g = restored.tab_groups.group_for_tab(tab.id).unwrap();
            assert!(g.collapsed && g.title == "Araştırma" && g.color == TabGroupColor::Teal);
        }
        let mut legacy: ProfileData = serde_json::from_str("{}").unwrap();
        legacy.session_tabs = b.profile.data.session_tabs.clone();
        b.profile.data = legacy;
        b.restore_session_or_welcome(None);
        assert!(b.tabs.iter().all(|t| t.group_id.is_none()));
    }

    #[test]
    fn sync_import_keeps_tabs_after_restart() {
        let src = TempProfileGuard::new("sync_src");
        let dst = TempProfileGuard::new("sync_dst");
        let mut a = src.browser();
        a.profile.data.settings.sync_snapshot_path = Some(src.sync_path());
        let urls = ["https://study.example/one", "https://study.example/two"];
        for url in urls {
            a.new_tab(url);
        }
        a.persist_session();
        a.profile.flush().unwrap();
        a.export_sync_snapshot().unwrap();

        let mut b = dst.browser();
        b.profile.data.settings.sync_snapshot_path = Some(src.sync_path());
        b.new_tab("https://existing.example/");
        b.new_tab("about:sync");
        let _ = b.plan_navigation("about:sync-import");
        assert!(b.sync_html().contains("2 sekme"));
        assert_eq!(b.tabs.len(), 2);
        let _ = b.plan_navigation("about:sync-import-tabs");
        assert_eq!(b.current_url, urls[1]);
        assert_eq!(b.tabs.len(), 4);
        assert_eq!(b.tabs[0].url, "https://existing.example/");
        assert_eq!(b.tabs.iter().map(|t| t.id).collect::<std::collections::HashSet<_>>().len(), 4);
        b.switch_to_tab_id(2);
        let _ = b.plan_navigation("about:sync-import");
        let _ = b.plan_navigation("about:sync-import-tabs");
        assert_eq!(b.tabs.len(), 4);
        assert_eq!(b.current_url, urls[1]);
        b.profile.flush().unwrap();
        drop(b);

        let mut reopened = dst.browser();
        reopened.restore_session_or_welcome(None);
        assert_eq!(reopened.current_url, urls[1]);
        let restored: Vec<_> = reopened.tabs.iter()
            .map(|tab| tab.url.as_str())
            .filter(|url| urls.contains(url))
            .collect();
        assert_eq!(restored, urls);
    }

    #[test]
    fn sync_import_requires_confirmation_and_keeps_target_on_cancel_or_error() {
        let src = TempProfileGuard::new("sync_cancel");
        let dst = TempProfileGuard::new("sync_target");
        let mut a = src.browser();
        a.profile.data.settings.sync_snapshot_path = Some(src.sync_path());
        a.new_tab("https://study.example/one");
        a.export_sync_snapshot().unwrap();
        let mut b = dst.browser();
        b.profile.data.settings.sync_snapshot_path = Some(src.sync_path());
        b.new_tab("about:sync");
        b.persist_session();
        b.profile.flush().unwrap();
        let before = std::fs::read(&dst.path).unwrap();
        b.plan_navigation("about:sync-import");
        b.plan_navigation("about:sync-cancel");
        b.plan_navigation("about:sync-import-tabs");
        assert_eq!(b.tabs.len(), 1);
        let text = std::fs::read_to_string(src.sync_path()).unwrap();
        std::fs::write(src.sync_path(), text.replace("\"version\": 1", "\"version\": 99")).unwrap();
        assert!(b.import_sync_snapshot().is_err());
        b.plan_navigation("about:sync-import");
        b.plan_navigation("about:sync-import-tabs");
        b.profile.flush().unwrap();
        assert_eq!(std::fs::read(&dst.path).unwrap(), before);
    }

    #[test]
    fn sync_snapshot_verifies_sha256_and_omits_passwords() {
        let g = TempProfileGuard::new("sync_snapshot");
        let sync_path = g.sync_path();
        let mut source = g.browser();
        source.profile.data.settings.sync_snapshot_path = Some(sync_path.clone());
        source.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Example".to_string(),
            url: "https://example.com".to_string(),
            folder: String::new(),
            created_at: 1,
        });
        source.save_password_for_url("https://example.com/login", "user", "NeverExportMe");

        source.export_sync_snapshot().unwrap();
        let exported_text = std::fs::read_to_string(&sync_path).unwrap();
        assert!(!exported_text.contains("NeverExportMe"));
        assert!(exported_text.contains("\"sha256\""));

        let g2 = TempProfileGuard::new("sync_target");
        let mut target = g2.browser();
        target.profile.data.settings.sync_snapshot_path = Some(sync_path.clone());
        target.import_sync_snapshot().unwrap();
        assert_eq!(target.profile.data.bookmarks.len(), 1);
        assert!(target.credentials_for_url("https://example.com").is_empty());

        // Kurcalanmış snapshot SHA-256 doğrulamasında reddedilmeli
        let tampered = exported_text.replace("https://example.com", "https://evil.example");
        std::fs::write(&sync_path, tampered).unwrap();
        assert!(target.import_sync_snapshot().is_err());
    }

    #[test]
    fn avatar_color_and_search_engine_navigation_work() {
        let g = TempProfileGuard::new("avatar_search");
        let mut browser = g.browser();
        browser.new_tab("about:profile");

        let _ = browser.plan_navigation("about:set-avatar-0xEA4335");
        assert_eq!(browser.user_profile().avatar_color, 0xEA4335);

        let _ = browser.plan_navigation("about:set-search-duckduckgo");
        match browser.plan_navigation("rust webview") {
            NavigationTarget::Url(u) => assert!(u.starts_with("https://duckduckgo.com/?q=")),
            NavigationTarget::Html { .. } => panic!("Arama sorgusu URL'ye yönlenmeli"),
        }
    }

    #[test]
    fn chrome_bookmark_json_and_html_importers_work() {
        let g = TempProfileGuard::new("bm_import");
        let mut browser = g.browser();
        let json = r#"{
            "roots": {
                "bookmark_bar": {
                    "type": "folder",
                    "children": [
                        {"type": "url", "name": "Rust", "url": "https://www.rust-lang.org/"},
                        {"type": "url", "name": "JS", "url": "javascript:alert(1)"}
                    ]
                }
            }
        }"#;
        assert_eq!(browser.import_bookmarks_from_chrome_json(json).unwrap(), 1);
        assert_eq!(
            browser.import_bookmarks_from_chrome_html(
                r#"<DL><DT><A HREF="https://example.org">Example</A></DT><DT><A HREF="https://www.rust-lang.org/">Dup</A></DT></DL>"#
            ),
            1
        );
        assert_eq!(browser.profile.data.bookmarks.len(), 2);
    }

    #[test]
    fn add_imported_bookmarks_dedups_exact_preserves_order_and_skips_noop_save() {
        let g = TempProfileGuard::new("bm_import_dedup_hashset");
        let mut browser = g.browser();
        let profile_path = browser.profile.path.clone();

        // Boş içe aktarma revizyon artırmamalı ve disk yazmamalı.
        assert_eq!(browser.add_imported_bookmarks_with_stats(Vec::new()), (0, 0));
        assert_eq!(browser.bookmarks_revision(), 0);
        assert!(!profile_path.exists());

        // Mevcut yer imi kaydedilmemişken yalnız tekrar içe aktarma noop olmalı.
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Mevcut İlk".to_string(),
            url: "https://example.com/Doc".to_string(),
            folder: String::new(),
            created_at: 1,
        });
        assert_eq!(
            browser.add_imported_bookmarks_with_stats(vec![(
                "Tekrar".to_string(),
                "https://example.com/Doc".to_string(),
            )]),
            (0, 1)
        );
        assert_eq!(browser.bookmarks_revision(), 0);
        assert!(!profile_path.exists());

        // Parti içi tekrarlar, birebir URL (büyük/küçük harf duyarlı) ve ilk-kazanır sırası.
        let mut items = vec![
            ("İlk Büyük Host".to_string(), "https://Example.com/Doc".to_string()),
            ("İkinci Büyük Host".to_string(), "https://Example.com/Doc".to_string()),
            ("Mevcut Tekrar".to_string(), "https://example.com/Doc".to_string()),
            ("Küçük Yol".to_string(), "https://example.com/doc".to_string()),
            ("Sondaki Slash".to_string(), "https://example.com/doc/".to_string()),
        ];
        for i in 0..300 {
            items.push((format!("Yeni {i}"), format!("https://imp-{i}.example/")));
            items.push((format!("Tekrar {i}"), format!("https://imp-{i}.example/")));
        }
        assert_eq!(browser.add_imported_bookmarks_with_stats(items), (303, 302));
        assert_eq!(browser.bookmarks_revision(), 1);
        assert!(profile_path.exists());

        let reloaded = ProfileStore::load_from_path(profile_path.clone());
        assert_eq!(reloaded.data.bookmarks.len(), 304);
        assert_eq!(reloaded.data.bookmarks[0].title, "Mevcut İlk");
        assert_eq!(reloaded.data.bookmarks[1].title, "İlk Büyük Host");
        assert_eq!(reloaded.data.bookmarks[1].url, "https://Example.com/Doc");
        assert_eq!(reloaded.data.bookmarks[2].url, "https://example.com/doc");
        assert_eq!(reloaded.data.bookmarks[3].url, "https://example.com/doc/");
        assert_eq!(reloaded.data.bookmarks[4].url, "https://imp-0.example/");
        assert_eq!(reloaded.data.bookmarks[303].url, "https://imp-299.example/");
    }

    #[test]
    fn chrome_bookmark_json_and_html_duplicate_counts_and_persistence() {
        let g = TempProfileGuard::new("bm_import_json_html_dups");
        let mut browser = g.browser();
        let json = r#"{
            "roots": {
                "bookmark_bar": {
                    "type": "folder",
                    "children": [
                        {"type": "url", "name": "İlk", "url": "https://dup.example/Path"},
                        {"type": "url", "name": "İkinci", "url": "https://dup.example/Path"},
                        {"type": "url", "name": "Farklı Harf", "url": "https://dup.example/path"},
                        {"type": "url", "name": "Güvensiz", "url": "javascript:alert(1)"}
                    ]
                }
            }
        }"#;
        assert_eq!(
            browser.import_bookmarks_from_chrome_json_with_stats(json).unwrap(),
            (2, 2)
        );
        assert_eq!(browser.bookmarks_revision(), 1);
        assert_eq!(
            browser.import_bookmarks_from_chrome_html(
                r#"<DL><DT><A HREF="https://dup.example/Path">Tekrar</A></DT><DT><A HREF="https://html.example/">Bir</A></DT><DT><A HREF="https://html.example/">İki</A></DT></DL>"#
            ),
            1
        );
        assert_eq!(browser.bookmarks_revision(), 2);
        let reloaded = ProfileStore::load_from_path(browser.profile.path.clone());
        let pairs: Vec<(&str, &str)> = reloaded
            .data
            .bookmarks
            .iter()
            .map(|b| (b.title.as_str(), b.url.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("İlk", "https://dup.example/Path"),
                ("Farklı Harf", "https://dup.example/path"),
                ("Bir", "https://html.example/"),
            ]
        );
    }

    #[test]
    fn chrome_history_import_5000_preserved_on_first_new_visit_with_common_cap() {
        let g = TempProfileGuard::new("hist_import_5000_visit");
        let prof_dir = g.dir.join("chrome-prof");
        std::fs::create_dir_all(&prof_dir).unwrap();
        let db_path = prof_dir.join("History");
        let conn = rusqlite::Connection::open(&db_path).expect("sqlite create");
        conn.execute_batch(
            "CREATE TABLE urls (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url LONGVARCHAR,
                title LONGVARCHAR,
                visit_count INTEGER DEFAULT 0 NOT NULL,
                typed_count INTEGER DEFAULT 0 NOT NULL,
                last_visit_time INTEGER NOT NULL,
                hidden INTEGER DEFAULT 0 NOT NULL
            );
            BEGIN;",
        )
        .unwrap();
        const CHROME_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;
        let base_unix = now_secs().saturating_sub(10_000) as i64;
        for i in 0..5000 {
            let chrome_micros = (base_unix + i as i64 + CHROME_EPOCH_OFFSET_SECS) * 1_000_000;
            conn.execute(
                "INSERT INTO urls (url, title, visit_count, typed_count, last_visit_time, hidden) VALUES (?1, ?2, 1, 0, ?3, 0)",
                rusqlite::params![format!("https://imp-{i}.example/"), format!("Imp {i}"), chrome_micros],
            )
            .unwrap();
        }
        conn.execute_batch("COMMIT;").unwrap();
        drop(conn);

        let mut browser = g.browser();
        let (added, skipped) = browser.import_chrome_history_from_profile(&prof_dir).unwrap();
        assert_eq!(added, 5000);
        assert_eq!(skipped, 0);
        assert_eq!(browser.profile.data.history.len(), 5000);

        let tab_id = browser.new_tab("about:welcome");
        browser.update_tab_title(tab_id, "Yeni Ziyaret");
        browser.finish_tab_load(tab_id, "https://after-import.example/");
        browser.profile.flush().unwrap();

        assert_eq!(browser.profile.data.history.len(), 5001);
        assert_eq!(
            browser.profile.data.history.last().unwrap().url,
            "https://after-import.example/"
        );
        assert_eq!(
            browser.profile.data.history.first().unwrap().url,
            "https://imp-0.example/"
        );
        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.history.len(), 5001);
    }

    #[test]
    fn restore_session_preserves_settings_and_history_tabs_and_drops_profile_save() {
        let g = TempProfileGuard::new("restore_settings_history");
        let mut browser = g.browser();
        browser.profile.data.settings.restore_session = true;
        browser.profile.data.session_tabs = vec![
            test_tab(1, "about:settings"),
            test_tab(2, "about:profile-save"),
            test_tab(3, "about:history"),
        ];
        browser.profile.data.active_tab = 2;

        browser.restore_session_or_welcome(None);
        let urls: Vec<&str> = browser.tabs.iter().map(|t| t.url.as_str()).collect();
        assert_eq!(urls, vec!["about:settings", "about:history"]);
    }

    #[test]
    fn profile_write_error_requires_confirmed_discard_and_retry_resets_state() {
        let g = TempProfileGuard::new("profile_error_confirm");
        std::fs::create_dir_all(&g.path).unwrap();
        let mut browser = g.browser();
        let tab_id = browser.new_tab("about:profile-save");
        browser.switch_to_tab_id(tab_id);
        browser.persist_session();
        assert!(browser.profile.flush().is_err());
        assert!(browser.profile.last_write_error().is_some());

        // Ön onay olmadan doğrudan confirm çıkış tetiklememeli.
        let _ = browser.plan_navigation("about:profile-exit-confirm");
        assert!(!browser.pending_exit_without_saving);

        match browser.navigation_target_for_url("about:profile-save") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("Kaydedilemedi"));
                assert!(html.contains("about:profile-retry"));
                assert!(html.contains("about:profile-exit-request"));
                assert!(!html.contains("about:profile-exit-confirm"));
            }
            NavigationTarget::Url(_) => panic!("about:profile-save HTML dönmeli"),
        }

        // İlk adım yalnızca onay ister.
        let _ = browser.plan_navigation("about:profile-exit-request");
        assert!(browser.profile_exit_confirm_pending);
        assert!(!browser.pending_exit_without_saving);

        // Vazgeç onay durumunu temizler.
        let _ = browser.plan_navigation("about:profile-exit-cancel");
        assert!(!browser.profile_exit_confirm_pending);
        assert!(!browser.pending_exit_without_saving);

        // Sayfadan ayrılmak bekleyen onayı sıfırlar.
        let _ = browser.plan_navigation("about:profile-exit-request");
        assert!(browser.profile_exit_confirm_pending);
        let _ = browser.plan_navigation("about:settings");
        assert!(!browser.profile_exit_confirm_pending);

        // Başarısız yeniden deneme onayı sıfırlar ve hatayı korur.
        browser.switch_to_tab_id(tab_id);
        browser.current_url = "about:profile-save".to_string();
        let _ = browser.plan_navigation("about:profile-exit-request");
        assert!(browser.profile_exit_confirm_pending);
        let _ = browser.plan_navigation("about:profile-retry");
        assert!(!browser.profile_exit_confirm_pending);
        assert!(browser.profile.last_write_error().is_some());

        // Açık onay kaydetmeden çıkış bayrağını ayarlar, diski değiştirmez.
        let _ = browser.plan_navigation("about:profile-exit-request");
        let _ = browser.plan_navigation("about:profile-exit-confirm");
        assert!(browser.pending_exit_without_saving);
        assert!(!browser.profile_exit_confirm_pending);
        assert!(g.path.is_dir());

        // Engel kalktığında yeniden deneme başarılı olur ve bayrakları temizler.
        std::fs::remove_dir(&g.path).unwrap();
        let _ = browser.plan_navigation("about:profile-retry");
        assert!(browser.profile.last_write_error().is_none());
        assert!(!browser.pending_exit_without_saving);
        assert!(!browser.profile_exit_confirm_pending);
        assert!(g.path.is_file());
    }

    #[test]
    fn chrome_tools_and_security_about_pages_are_available() {
        let g = TempProfileGuard::new("about_pages");
        let browser = g.browser();

        for url in [
            "about:passwords",
            "about:sync",
            "about:extensions",
            "about:devtools",
            "about:security",
            "about:profile",
            "about:import-bookmarks",
        ] {
            match browser.navigation_target_for_url(url) {
                NavigationTarget::Html { html, .. } => {
                    assert!(html.contains("<html>") || html.contains("<!DOCTYPE html>"));
                    assert!(html.contains("internal-nav"));
                }
                NavigationTarget::Url(_) => panic!("{url} should be an internal page"),
            }
        }
    }

    #[test]
    fn delete_password_at_removes_entry_and_handles_oob() {
        let g = TempProfileGuard::new("delete_pw_at");
        let mut browser = g.browser();
        assert!(browser.save_password_for_url("https://one.example/login", "u1", "pw1"));
        assert!(browser.save_password_for_url("https://two.example/login", "u2", "pw2"));

        assert!(!browser.delete_password_at(9));
        assert!(browser.delete_password_at(0));
        assert_eq!(browser.profile.data.passwords.len(), 1);
        assert_eq!(browser.profile.data.passwords[0].origin, "https://two.example");
    }

    #[test]
    fn cookie_revisions_track_replacements_removals_and_noops() {
        let g = TempProfileGuard::new("cookie_rev");
        let mut browser = g.browser();
        browser.add_cookie("key", "", "site.test", "/", None);
        assert_eq!(browser.cookies_rev, 1);
        browser.add_cookie("key", "", "site.test", "/", Some(1));
        assert_eq!(browser.profile.data.cookies.len(), 1);
        assert_eq!(browser.cookies_rev, 2);
        let mut same = browser.profile.data.cookies.clone();
        same[0].value = "discarded".into();
        browser.sync_cookies_from_webview(same);
        browser.delete_cookies_for_domain("other.test");
        assert_eq!(browser.cookies_rev, 2);
        browser.expired_cookies_cleanup();
        browser.expired_cookies_cleanup();
        assert_eq!(browser.cookies_rev, 3);
        browser.add_cookie("key", "", "site.test", "/", None);
        browser.delete_cookies_for_domain("site.test");
        assert_eq!(browser.cookies_rev, 5);
        browser.add_cookie("key", "", "site.test", "/", None);
        browser.clear_cookies();
        browser.clear_cookies();
        assert_eq!(browser.cookies_rev, 7);
        browser.add_cookie("key", "", "site.test", "/", None);
        browser.clear_browsing_data();
        assert_eq!(browser.cookies_rev, 9);
        assert!(ProfileStore::load_from_path(g.path.clone()).data.cookies.is_empty());
    }

    #[test]
    fn delete_cookies_for_domain_and_sync_sanitization_work() {
        let g = TempProfileGuard::new("delete_cookies");
        let mut browser = g.browser();
        browser.sync_cookies_from_webview(vec![
            CookieItem {
                name: "sid".to_string(),
                value: "secret-1".to_string(),
                domain: "Example.com".to_string(),
                path: "/".to_string(),
                created_at: 1,
                expires_at: None,
            },
            CookieItem {
                name: "pref".to_string(),
                value: "secret-2".to_string(),
                domain: "other.example".to_string(),
                path: "/".to_string(),
                created_at: 1,
                expires_at: None,
            },
        ]);

        assert!(browser.profile.data.cookies.iter().all(|c| c.value.is_empty()));
        assert_eq!(browser.delete_cookies_for_domain("example.com"), 1);
        assert_eq!(browser.profile.data.cookies.len(), 1);
        assert_eq!(browser.profile.data.cookies[0].domain, "other.example");
    }

    #[test]
    fn about_delete_actions_and_html_links_work() {
        let g = TempProfileGuard::new("about_delete_actions");
        let mut browser = g.browser();
        browser.new_tab("about:passwords");
        assert!(browser.save_password_for_url("https://example.com/login", "kutay", "Secret123"));
        browser.add_cookie("session", "val", "example.com", "/", None);

        match browser.navigation_target_for_url("about:passwords") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("about:delete-password-0"));
                assert!(html.contains("Ctrl+Shift+A"));
            }
            NavigationTarget::Url(_) => panic!("about:passwords must return HTML"),
        }

        match browser.navigation_target_for_url("about:cookies") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("about:delete-cookies-example.com"));
            }
            NavigationTarget::Url(_) => panic!("about:cookies must return HTML"),
        }

        match browser.plan_navigation("about:delete-password-0") {
            NavigationTarget::Html { url, .. } => assert_eq!(url, "about:passwords"),
            NavigationTarget::Url(_) => panic!("delete-password must return HTML"),
        }
        assert!(browser.profile.data.passwords.is_empty());

        match browser.plan_navigation("about:delete-cookies-example.com") {
            NavigationTarget::Html { url, .. } => assert_eq!(url, "about:cookies"),
            NavigationTarget::Url(_) => panic!("delete-cookies must return HTML"),
        }
        assert!(browser.profile.data.cookies.is_empty());
    }

    #[test]
    fn vault_page_counts_unreadable_entries_without_exposing_them() {
        use crate::vault_locker::{VaultCategory, VaultDiskData};

        let guard = TempProfileGuard::new("unreadable_entries");
        let mut browser = guard.browser();
        let vault = &mut browser.vault_locker;
        vault.initialize("TestPassword123", "TestPassword123").unwrap();
        for title in ["Bir", "İki", "Gizli başlık"] {
            vault.add_entry(title, VaultCategory::Login, "https://example.test",
                "test", "password", "", Vec::new(), false).unwrap();
        }
        let path = vault.path().to_path_buf();
        vault.lock();
        let mut disk: VaultDiskData = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        disk.entries[2].password_enc = "invalid".to_string();
        let bytes = serde_json::to_vec(&disk).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let mut browser = guard.browser();
        assert!(!browser.vault_html().contains("kayıt okunamadı"));
        browser.vault_locker.unlock("TestPassword123").unwrap();
        let html = browser.vault_html();
        assert_eq!(html.matches("class=\"entry-card\"").count(), 2);
        assert!(html.contains("1 kayıt okunamadı"));
        assert!(!html.contains("Gizli başlık"));
        browser.vault_search_query = "Bir".to_string();
        assert!(browser.vault_html().contains("1 kayıt okunamadı"));
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn about_vault_renders_all_three_states() {
        let g = TempProfileGuard::new("vault_three_states");
        let mut browser = g.browser();
        browser.vault_locker = crate::vault_locker::VaultLocker::load_from_path_with_kdf(
            g.path.with_file_name(crate::vault_locker::VAULT_FILENAME),
            1_000,
        );

        match browser.navigation_target_for_url("about:vault") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("OxiVault Kasasını Oluştur"));
                assert!(html.contains("Henüz Kurulmadı"));
            }
            NavigationTarget::Url(_) => panic!("about:vault must return HTML"),
        }

        browser
            .handle_vault_action(&crate::vault_locker::VaultActionPayload {
                action: "init".to_string(),
                master_password: Some("StrongMaster!99".to_string()),
                confirm: Some("StrongMaster!99".to_string()),
                ..Default::default()
            })
            .unwrap();
        match browser.navigation_target_for_url("about:vault") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("Yeni Kayıt Ekle"));
                assert!(html.contains("Kilitle (Ctrl+Shift+L)"));
            }
            NavigationTarget::Url(_) => panic!("about:vault must return HTML"),
        }

        browser
            .handle_vault_action(&crate::vault_locker::VaultActionPayload {
                action: "lock".to_string(),
                ..Default::default()
            })
            .unwrap();
        match browser.navigation_target_for_url("about:vault") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("OxiVault Kilitli"));
                assert!(html.contains("Kilidi Aç"));
            }
            NavigationTarget::Url(_) => panic!("about:vault must return HTML"),
        }
    }

    #[test]
    fn handle_vault_action_full_lifecycle_and_legacy_migration() {
        let g = TempProfileGuard::new("vault_lifecycle");
        let mut browser = g.browser();
        browser.vault_locker = crate::vault_locker::VaultLocker::load_from_path_with_kdf(
            g.path.with_file_name(crate::vault_locker::VAULT_FILENAME),
            1_000,
        );
        browser.new_tab("about:vault");
        assert!(browser.save_password_for_url("https://legacy.example/login", "olduser", "OldPass!123"));

        browser
            .handle_vault_action(&crate::vault_locker::VaultActionPayload {
                action: "init".to_string(),
                master_password: Some("VaultPass!2026".to_string()),
                confirm: Some("VaultPass!2026".to_string()),
                ..Default::default()
            })
            .unwrap();

        browser
            .handle_vault_action(&crate::vault_locker::VaultActionPayload {
                action: "migrate-legacy".to_string(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(browser.vault_locker.entry_count(), 1);

        let msg_second = browser
            .handle_vault_action(&crate::vault_locker::VaultActionPayload {
                action: "migrate-legacy".to_string(),
                ..Default::default()
            })
            .unwrap();
        assert!(msg_second.contains("mükerrer atlandı"));
        assert_eq!(browser.vault_locker.entry_count(), 1);

        let gen_msg = browser
            .handle_vault_action(&crate::vault_locker::VaultActionPayload {
                action: "generate".to_string(),
                length: Some(24),
                uppercase: Some(true),
                lowercase: Some(true),
                digits: Some(true),
                symbols: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert!(gen_msg.contains("bit entropi"));
        assert_eq!(browser.vault_generated_password.len(), 24);

        browser
            .handle_vault_action(&crate::vault_locker::VaultActionPayload {
                action: "add".to_string(),
                title: Some("GitHub".to_string()),
                category: Some("login".to_string()),
                origin: Some("https://github.com/login".to_string()),
                username: Some("kutay".to_string()),
                password: Some("GhSecret!2026".to_string()),
                notes: Some("kurtarma".to_string()),
                tags: Some("dev, kod".to_string()),
                favorite: Some(true),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(browser.vault_locker.entry_count(), 2);

        browser
            .handle_vault_action(&crate::vault_locker::VaultActionPayload {
                action: "lock".to_string(),
                ..Default::default()
            })
            .unwrap();
        assert!(!browser.vault_locker.is_unlocked());

        browser
            .handle_vault_action(&crate::vault_locker::VaultActionPayload {
                action: "unlock".to_string(),
                master_password: Some("VaultPass!2026".to_string()),
                ..Default::default()
            })
            .unwrap();
        assert!(browser.vault_locker.is_unlocked());
    }

    #[test]
    fn locked_vault_hides_credentials_and_sets_locked_flag() {
        let g = TempProfileGuard::new("vault_locked_creds");
        let mut browser = g.browser();
        browser.vault_locker = crate::vault_locker::VaultLocker::load_from_path_with_kdf(
            g.path.with_file_name(crate::vault_locker::VAULT_FILENAME),
            1_000,
        );
        browser
            .vault_locker
            .initialize("SecretMaster!1", "SecretMaster!1")
            .unwrap();
        browser
            .vault_locker
            .add_entry(
                "VaultSite",
                crate::vault_locker::VaultCategory::Login,
                "https://vault.example/login",
                "alice",
                "VaultOnlyPass!9",
                "",
                vec![],
                false,
            )
            .unwrap();

        assert!(!browser.vault_locked_for_url("https://vault.example/login"));
        assert_eq!(browser.credentials_for_url("https://vault.example/login").len(), 1);

        browser.vault_locker.lock();
        assert!(browser.vault_locked_for_url("https://vault.example/login"));
        assert!(browser.credentials_for_url("https://vault.example/login").is_empty());
    }

    #[test]
    fn about_vault_escapes_xss_in_entry_fields() {
        let g = TempProfileGuard::new("vault_xss");
        let mut browser = g.browser();
        browser.vault_locker = crate::vault_locker::VaultLocker::load_from_path_with_kdf(
            g.path.with_file_name(crate::vault_locker::VAULT_FILENAME),
            1_000,
        );
        browser
            .vault_locker
            .initialize("XssTestPass!1", "XssTestPass!1")
            .unwrap();
        browser
            .vault_locker
            .add_entry(
                "<script>alert(1)</script>",
                crate::vault_locker::VaultCategory::Login,
                "https://xss.example",
                "<img src=x onerror=alert(2)>",
                "pw\"'><script>alert(3)</script>",
                "<b>not</b><script>alert(4)</script>",
                vec!["<tag>".to_string()],
                false,
            )
            .unwrap();

        match browser.navigation_target_for_url("about:vault") {
            NavigationTarget::Html { html, .. } => {
                assert!(!html.contains("<script>alert(1)</script>"));
                assert!(!html.contains("<img src=x onerror=alert(2)>"));
                assert!(!html.contains("<script>alert(3)</script>"));
                assert!(!html.contains("<script>alert(4)</script>"));
                assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
            }
            NavigationTarget::Url(_) => panic!("about:vault must return HTML"),
        }
    }

    #[test]
    fn delete_cookies_percent_encoded_and_invalid_escape() {
        let guard = TempProfileGuard::new("cookies_pct");
        let mut browser = guard.browser();
        browser.new_tab("about:cookies");
        browser.add_cookie("sid", "v", "sub#1.example.com", "/", None);

        let html = browser.cookies_html();
        assert!(html.contains("about:delete-cookies-sub%231.example.com"));

        // Bozuk % kaçışı güvenli şekilde reddedilir ve cookie silinmez
        match browser.plan_navigation("about:delete-cookies-sub%ZZ.example.com") {
            NavigationTarget::Html { url, .. } => assert_eq!(url, "about:cookies"),
            NavigationTarget::Url(_) => panic!("delete-cookies must return HTML"),
        }
        assert_eq!(browser.status_message, "Geçersiz cookie alan adı");
        assert_eq!(browser.profile.data.cookies.len(), 1);

        // Geçerli percent-encoded domain silinir
        match browser.plan_navigation("about:delete-cookies-sub%231.example.com") {
            NavigationTarget::Html { url, .. } => assert_eq!(url, "about:cookies"),
            NavigationTarget::Url(_) => panic!("delete-cookies must return HTML"),
        }
        assert!(browser.profile.data.cookies.is_empty());
        drop(guard);
    }

    fn test_tab(id: u32, url: &str) -> Tab {
        Tab {
            id,
            title: url.to_string(),
            url: url.to_string(),
            history: vec![url.to_string()],
            history_pos: 0,
            zoom_percent: DEFAULT_ZOOM_PERCENT,
            loading: false,
            incognito: false,
            pinned: false,
            group_id: None,
            audible: false,
            muted: false,
            favicon_url: None,
        }
    }

    #[test]
    fn reopen_closed_tab_is_lifo_and_restores_zoom() {
        let guard = TempProfileGuard::new("reopen_lifo");
        let mut browser = guard.browser();
        let _t1 = browser.new_tab("https://a.example");
        let t2 = browser.new_tab("https://b.example");
        let t3 = browser.new_tab("https://c.example");
        if let Some(tab) = browser.tabs.iter_mut().find(|t| t.id == t2) {
            tab.zoom_percent = 125;
            tab.title = "B Sayfası".to_string();
        }
        assert!(browser.close_tab_by_id(t2));
        assert!(browser.close_tab_by_id(t3));

        let r1 = browser.reopen_last_closed_tab().expect("c should reopen first");
        assert_eq!(browser.tab(r1).unwrap().url, "https://c.example");

        let r2 = browser.reopen_last_closed_tab().expect("b should reopen second");
        let tab_b = browser.tab(r2).unwrap();
        assert_eq!(tab_b.url, "https://b.example");
        assert_eq!(tab_b.title, "B Sayfası");
        assert_eq!(tab_b.zoom_percent, 125);
        assert!(browser.reopen_last_closed_tab().is_none());
    }

    #[test]
    fn incognito_and_blank_tabs_never_enter_closed_tabs() {
        let guard = TempProfileGuard::new("closed_incog");
        let mut browser = guard.browser();
        let _base = browser.new_tab("https://base.example");
        let incog = browser.new_incognito_tab("https://secret.example");
        let blank = browser.new_tab("about:blank");

        assert!(browser.close_tab_by_id(incog));
        assert!(browser.close_tab_by_id(blank));
        assert!(browser.closed_tabs.is_empty());
        assert!(browser.reopen_last_closed_tab().is_none());
    }

    #[test]
    fn closed_tabs_capped_at_max_25_dropping_oldest() {
        let guard = TempProfileGuard::new("closed_cap");
        let mut browser = guard.browser();
        let _base = browser.new_tab("https://base.example");
        for i in 0..30 {
            let id = browser.new_tab(&format!("https://site{i}.example"));
            assert!(browser.close_tab_by_id(id));
        }
        assert_eq!(browser.closed_tabs.len(), MAX_CLOSED_TABS);
        assert_eq!(browser.closed_tabs.first().unwrap().url, "https://site5.example");
        assert_eq!(browser.closed_tabs.last().unwrap().url, "https://site29.example");
    }

    #[test]
    fn pinned_tab_cannot_be_closed_and_moves_left_keeping_active_tab() {
        let guard = TempProfileGuard::new("pin_tab");
        let mut browser = guard.browser();
        let t1 = browser.new_tab("https://one.example");
        let t2 = browser.new_tab("https://two.example");
        let t3 = browser.new_tab("https://three.example");
        assert!(browser.switch_to_tab_id(t2));

        // t3'ü sabitle → sola taşınmalı, aktif sekme hâlâ t2 kalmalı
        assert!(browser.toggle_pin_tab(t3));
        assert_eq!(browser.tabs[0].id, t3);
        assert_eq!(browser.tabs[1].id, t1);
        assert_eq!(browser.tabs[2].id, t2);
        assert_eq!(browser.active_tab_id(), Some(t2));

        // Sabit sekme kapatılamaz
        assert!(!browser.close_tab_by_id(t3));
        assert!(browser.status_message.contains("Sabitlenmiş"));
        assert!(browser.tab(t3).is_some());

        // Sabitlemeyi kaldır → artık kapatılabilir
        assert!(!browser.toggle_pin_tab(t3));
        assert!(browser.close_tab_by_id(t3));
        assert!(browser.tab(t3).is_none());
    }

    #[test]
    fn switch_to_tab_index_checks_bounds() {
        let guard = TempProfileGuard::new("tab_idx");
        let mut browser = guard.browser();
        let t1 = browser.new_tab("https://one.example");
        let t2 = browser.new_tab("https://two.example");

        assert!(browser.switch_to_tab_index(0));
        assert_eq!(browser.active_tab_id(), Some(t1));
        assert!(browser.switch_to_tab_index(1));
        assert_eq!(browser.active_tab_id(), Some(t2));
        assert!(!browser.switch_to_tab_index(2));
        assert_eq!(browser.active_tab_id(), Some(t2));
    }

    #[test]
    fn move_tab_reorders_respects_pinned_and_keeps_active_id() {
        let guard = TempProfileGuard::new("move_tab");
        let mut browser = guard.browser();
        let t1 = browser.new_tab("https://one.example");
        let t2 = browser.new_tab("https://two.example");
        let t3 = browser.new_tab("https://three.example");

        // Yeni sekme (t3) başa taşınır
        assert_eq!(browser.active_tab_id(), Some(t3));
        assert!(browser.move_tab(2, 0));
        let ids: Vec<u32> = browser.tabs.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![t3, t1, t2]);
        assert_eq!(browser.active_tab, 0);
        assert_eq!(browser.active_tab_id(), Some(t3));

        // Klavye kısayolu ile sağa/sola taşıma
        assert!(browser.move_active_tab_by(1));
        assert_eq!(browser.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), vec![t1, t3, t2]);
        assert!(browser.move_active_tab_by(-1));
        assert_eq!(browser.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), vec![t3, t1, t2]);

        // Sabitlenmiş sekme sınırı korunur
        assert!(browser.toggle_pin_tab(t1));
        let t2_idx = browser.tabs.iter().position(|t| t.id == t2).unwrap();
        assert!(browser.move_tab(t2_idx, 0));
        assert_eq!(browser.tabs[0].id, t1);
        assert_eq!(browser.tabs[1].id, t2);
        assert!(!browser.move_tab(0, 2));
    }

    #[test]
    fn switch_to_prev_tab_wraps_around() {
        let guard = TempProfileGuard::new("prev_tab");
        let mut browser = guard.browser();
        let t1 = browser.new_tab("https://one.example");
        let t2 = browser.new_tab("https://two.example");
        let t3 = browser.new_tab("https://three.example");

        assert_eq!(browser.active_tab_id(), Some(t3));
        assert_eq!(browser.switch_to_prev_tab(), Some(t2));
        assert_eq!(browser.switch_to_prev_tab(), Some(t1));
        assert_eq!(browser.switch_to_prev_tab(), Some(t3));
    }

    #[test]
    fn toggle_bookmarks_bar_persists_to_disk() {
        let guard = TempProfileGuard::new("bbar_persist");
        {
            let mut browser = guard.browser();
            assert!(!browser.profile.data.settings.show_bookmarks_bar);
            assert!(browser.toggle_bookmarks_bar());
            assert!(browser.profile.data.settings.show_bookmarks_bar);
        }
        let reloaded = guard.browser();
        assert!(reloaded.profile.data.settings.show_bookmarks_bar);
    }

    #[test]
    fn browser_settings_deserializes_legacy_json_without_perf_fields() {
        let legacy_json = r#"{
            "default_search_url": "https://duckduckgo.com/?q={query}",
            "restore_session": false,
            "home_url": "about:welcome"
        }"#;
        let parsed: BrowserSettings =
            serde_json::from_str(legacy_json).expect("eski JSON ayarları çözülmeli");
        assert_eq!(
            parsed.hw_accel_profile,
            crate::hw_accel::HwAccelProfile::Auto
        );
        assert!(parsed.memory_saver_enabled);
        assert_eq!(parsed.tab_sleep_minutes, 15);
    }

    #[test]
    fn about_performance_page_and_actions_work() {
        let guard = TempProfileGuard::new("about_perf");
        let mut browser = guard.browser();
        browser.new_tab("about:welcome");
        browser.live_webview_count = 2;
        browser.sleeping_tab_count = 3;

        let target = browser.plan_navigation("about:performance");
        match target {
            NavigationTarget::Html { url, html } => {
                assert_eq!(url, "about:performance");
                assert!(html.contains("Aktif WebView: 2"));
                assert!(html.contains("Uyuyan Sekme: 3"));
                assert!(html.contains("oxibrowser-io"));
                assert!(html.contains("footer-links"));
            }
            other => panic!("about:performance Html dönmeliydi, dönen: {:?}", other),
        }

        let _ = browser.plan_navigation("about:perf-hw-lowend");
        assert_eq!(
            browser.profile.data.settings.hw_accel_profile,
            crate::hw_accel::HwAccelProfile::LowEnd15Yr
        );
        assert_eq!(browser.profile.data.settings.tab_sleep_minutes, 5);

        let _ = browser.plan_navigation("about:perf-memory-saver-toggle");
        assert!(!browser.profile.data.settings.memory_saver_enabled);

        assert!(!browser.pending_sleep_now);
        let _ = browser.plan_navigation("about:perf-sleep-now");
        assert!(browser.pending_sleep_now);
    }

    #[test]
    fn history_search_day_grouping_cap_delete_and_clear_ranges() {
        let now = now_secs();
        assert_eq!(format_history_day_label(0, now), "Tarih bilinmiyor");
        assert_eq!(format_history_day_label(now, now), "Bugün");
        assert_eq!(format_history_day_label(now.saturating_sub(86_400), now), "Dün");
        // 2024-02-29 artık yıl günü (Unix day 19782)
        assert_eq!(
            format_history_day_label(19_782 * 86_400 + 3600, now),
            "29.02.2024"
        );

        let guard = TempProfileGuard::new("history_faz6a");
        let mut browser = guard.browser();
        browser.new_tab("about:history");

        // 520 kayıt ekle → render sınırı en yeni 500 olmalı
        for i in 0..520 {
            browser.profile.data.history.push(HistoryEntry {
                title: if i == 519 {
                    "Rust Kılavuzu".to_string()
                } else {
                    format!("Sayfa {i}")
                },
                url: format!("https://site-{i}.example"),
                visited_at: now.saturating_sub(7_200),
            });
        }

        match browser.navigation_target_for_url("about:history") {
            NavigationTarget::Html { html, .. } => {
                assert_eq!(html.matches("about:delete-history-").count(), 500);
            }
            NavigationTarget::Url(_) => panic!("about:history HTML dönmeli"),
        }

        // Arama: büyük/küçük harf duyarsız ve XSS kaçışlı
        match browser.navigation_target_for_url("about:history?q=rUsT") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("Rust Kılavuzu"));
                assert_eq!(html.matches("about:delete-history-").count(), 1);
            }
            NavigationTarget::Url(_) => panic!("about:history?q= HTML dönmeli"),
        }

        // Tek kayıt silme ve sınır dışı indeks reddi
        assert!(!browser.delete_history_at(9999));
        let prev_len = browser.profile.data.history.len();
        let _ = browser.plan_navigation("about:delete-history-0");
        assert_eq!(browser.profile.data.history.len(), prev_len - 1);

        // Zaman aralığı temizleme (son 1 saat / bugün / tümü)
        browser.profile.data.history.clear();
        let fixed_now = 20_000 * 86_400 + 10_000;
        browser.profile.data.history.push(HistoryEntry {
            title: "Eski".to_string(),
            url: "https://old.example".to_string(),
            visited_at: fixed_now - 2 * 86_400,
        });
        browser.profile.data.history.push(HistoryEntry {
            title: "Bugün sabah".to_string(),
            url: "https://today.example".to_string(),
            visited_at: fixed_now - 7_200,
        });
        browser.profile.data.history.push(HistoryEntry {
            title: "Son saat".to_string(),
            url: "https://hour.example".to_string(),
            visited_at: fixed_now - 300,
        });
        assert_eq!(
            browser.clear_history_range_at(HistoryClearRange::LastHour, fixed_now),
            1
        );
        assert_eq!(browser.profile.data.history.len(), 2);
        assert_eq!(
            browser.clear_history_range_at(HistoryClearRange::Today, fixed_now),
            1
        );
        assert_eq!(browser.profile.data.history.len(), 1);
        assert_eq!(browser.profile.data.history[0].url, "https://old.example");
        assert_eq!(
            browser.clear_history_range_at(HistoryClearRange::All, fixed_now),
            1
        );
        assert!(browser.profile.data.history.is_empty());

        // Gizli sekmede gezinme geçmişe yazılmaz
        let inc_id = browser.new_incognito_tab("https://secret-incog.example");
        browser.finish_tab_load(inc_id, "https://secret-incog.example");
        assert!(browser.profile.data.history.is_empty());
    }

    #[test]
    fn download_actions_reject_shifted_rows_and_private_status() {
        let guard = TempProfileGuard::new("download_actions");
        let mut browser = guard.browser();
        browser.new_tab("about:downloads");
        assert!(browser.downloads_html().contains("Henüz indirme yok"));
        let path = guard.dir.join("report.pdf");
        std::fs::write(&path, b"test").unwrap();
        for started_at in 1..=2 {
            browser.profile.data.downloads.push(DownloadItem {
                url: "https://example.org/report.pdf".into(),
                path: Some(path.clone()),
                state: DownloadState::Failed,
                started_at,
                finished_at: Some(started_at + 1),
            });
        }
        assert!(browser.download_path_for_reveal(0).is_none());
        assert!(!browser.reveal_download_in_folder(0));
        let old = browser.profile.data.downloads[0].action_key(0);
        assert_eq!(browser.current_download_index(&old), Some(0));
        browser.delete_download_at(0);
        browser.plan_navigation(&format!("about:delete-download-{old}"));
        assert_eq!(browser.profile.data.downloads.len(), 1);
        assert!(browser.current_download_index("0").is_none());
        assert!(path.exists());
        browser.status_message = "Gizli indirme başladı".into();
        assert!(!browser.downloads_html().contains("Gizli indirme"));
    }

    #[test]
    fn downloads_badges_delete_clear_completed_and_reveal_validation() {
        let guard = TempProfileGuard::new("downloads_faz6a");
        let existing_file = guard.dir.join("rapor.pdf");
        std::fs::write(&existing_file, b"pdf-stub").unwrap();
        let missing_file = guard.dir.join("yok.bin");

        let mut browser = guard.browser();
        browser.new_tab("about:downloads");
        browser.profile.data.downloads.push(DownloadItem {
            url: "https://dl.example/files/rapor.pdf".to_string(),
            path: Some(existing_file.clone()),
            state: DownloadState::Completed,
            started_at: 1,
            finished_at: Some(2),
        });
        browser.profile.data.downloads.push(DownloadItem {
            url: "https://dl.example/files/suruyor.zip".to_string(),
            path: None,
            state: DownloadState::InProgress,
            started_at: 3,
            finished_at: None,
        });
        browser.profile.data.downloads.push(DownloadItem {
            url: "https://dl.example/files/hata.tar".to_string(),
            path: Some(missing_file),
            state: DownloadState::Failed,
            started_at: 4,
            finished_at: Some(5),
        });

        match browser.navigation_target_for_url("about:downloads") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("Tamamlandı"));
                assert!(html.contains("İndiriliyor"));
                assert!(html.contains("Başarısız"));
                assert!(html.contains("rapor.pdf"));
                assert!(html.contains("about:show-download-0"));
                assert!(!html.contains("about:show-download-2"));
                for state in ["active", "complete", "failed"] {
                    assert!(html.contains(&format!("data-download=\"{state}\"")));
                }
                assert!(html.contains("id=\"download-search\""));
                assert!(html.contains("about:delete-download-0"));
                assert!(html.contains("about:clear-completed-downloads"));
            }
            NavigationTarget::Url(_) => panic!("about:downloads HTML dönmeli"),
        }

        // Dosya yolu doğrulama
        assert!(browser.download_path_for_reveal(0).is_some());
        assert!(browser.download_path_for_reveal(1).is_none());
        assert!(browser.download_path_for_reveal(2).is_none());
        assert!(browser.download_path_for_reveal(99).is_none());

        // Dizin yolu reddedilmeli
        browser.profile.data.downloads.push(DownloadItem {
            url: "https://dl.example/dir".to_string(),
            path: Some(guard.dir.clone()),
            state: DownloadState::Completed,
            started_at: 6,
            finished_at: Some(7),
        });
        assert!(browser.download_path_for_reveal(3).is_none());

        // Tamamlananları temizle → InProgress ve Failed korunur
        assert_eq!(browser.clear_completed_downloads(), 2);
        assert_eq!(browser.profile.data.downloads.len(), 2);
        assert!(browser.delete_download_at(0));
        assert!(!browser.delete_download_at(99));
        assert_eq!(browser.profile.data.downloads.len(), 1);
        assert_eq!(browser.profile.data.downloads[0].state, DownloadState::Failed);
    }

    #[test]
    fn optional_account_guest_create_signout_legacy_deserialize_and_google_hint() {
        let legacy: UserProfile =
            serde_json::from_str(r#"{"display_name":"Eski","avatar_color":4359668,"created_at":10}"#)
                .expect("eski UserProfile JSON çözülmeli");
        assert!(!legacy.signed_in);
        assert!(legacy.email.is_empty());

        let guard = TempProfileGuard::new("account_faz6a");
        let mut browser = guard.browser();
        browser.new_tab("about:account");

        // Misafir durumu (hem about:account hem about:profile)
        for route in ["about:account", "about:profile"] {
            match browser.navigation_target_for_url(route) {
                NavigationTarget::Html { html, .. } => {
                    assert!(html.contains("Misafir Modu"));
                    assert!(html.contains("Google ile giriş yap"));
                    assert!(html.contains("Chrome&#39;dan içe aktar") || html.contains("Chrome'dan içe aktar"));
                    assert!(html.contains("Chrome Sync API"));
                    assert!(html.contains("Google oturumu yok"));
                }
                NavigationTarget::Url(_) => panic!("{route} HTML dönmeli"),
            }
        }

        // Yerel veri ekle (çıkış sonrası korunmalı)
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Rust".to_string(),
            url: "https://www.rust-lang.org".to_string(),
            folder: String::new(),
            created_at: 1,
        });
        browser.profile.data.history.push(HistoryEntry {
            title: "Example".to_string(),
            url: "https://example.com".to_string(),
            visited_at: now_secs(),
        });
        browser.profile.data.downloads.push(DownloadItem {
            url: "https://example.com/a.bin".to_string(),
            path: None,
            state: DownloadState::Completed,
            started_at: 1,
            finished_at: Some(2),
        });
        assert!(browser.save_password_for_url("https://example.com/login", "u", "Secret!12"));

        // Yerel hesap oluştur → kalıcı olmalı
        let _ = browser.plan_navigation("about:account-create?name=Kutay&color=EA4335");
        assert!(browser.user_profile().signed_in);
        assert_eq!(browser.user_profile().display_name, "Kutay");
        assert_eq!(browser.user_profile().avatar_color, 0xEA4335);

        let reloaded = guard.browser();
        assert!(reloaded.user_profile().signed_in);
        assert_eq!(reloaded.user_profile().display_name, "Kutay");

        // Google oturum ipucu (sadece çerez adı, değer boş)
        browser.sync_cookies_from_webview(vec![CookieItem {
            name: "SAPISID".to_string(),
            value: "never-stored".to_string(),
            domain: ".google.com".to_string(),
            path: "/".to_string(),
            created_at: 1,
            expires_at: None,
        }]);
        match browser.navigation_target_for_url("about:account") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("Google oturumu açık"));
                assert!(html.contains("about:cookies"));
                assert!(html.contains("about:clear-cookies"));
                assert!(!html.contains("never-stored"));
            }
            NavigationTarget::Url(_) => panic!("about:account HTML dönmeli"),
        }

        // Çıkış yap → misafir moduna döner, yerel veriler korunur
        let _ = browser.plan_navigation("about:account-signout");
        assert!(!browser.user_profile().signed_in);
        assert_eq!(browser.profile.data.bookmarks.len(), 1);
        assert_eq!(browser.profile.data.history.len(), 1);
        assert_eq!(browser.profile.data.downloads.len(), 1);
        assert_eq!(browser.profile.data.passwords.len(), 1);
    }

    #[test]
    fn faz7b_legacy_settings_defaults_and_consumer_start_page() {
        let legacy: BrowserSettings = serde_json::from_str(
            r#"{"default_search_url":"https://www.google.com/search?q={query}","restore_session":true,"home_url":"about:welcome"}"#,
        )
        .expect("legacy BrowserSettings JSON çözülmeli");
        assert_eq!(legacy.dns_provider, crate::dns::DnsProvider::Cloudflare);
        assert!(legacy.adblock_ubol_enabled);
        assert!(legacy.download_dir.is_none());
        assert!(!legacy.new_tab_uses_home);

        let guard = TempProfileGuard::new("start_page_faz7b");
        let mut browser = guard.browser();
        browser.new_tab("about:welcome");
        browser.focus_url_bar(true);
        assert!(browser.url_bar_text.is_empty());

        match browser.navigation_target_for_url("about:welcome") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("start-search-form"));
                assert!(html.contains("shortcut-grid"));
                assert!(html.contains("Geçmiş"));
                assert!(html.contains("İndirilenler"));
                assert!(html.contains("Yer İmleri"));
                assert!(html.contains("Ayarlar"));
                assert!(html.contains("1.1.1.1 DoH"));
                // Tüketici giriş sayfasında teknik about:* isimleri görünmez
                assert!(!html.contains("about:security"));
                assert!(!html.contains("about:devtools"));
                assert!(!html.contains("about:welcome"));
            }
            NavigationTarget::Url(_) => panic!("about:welcome HTML dönmeli"),
        }
    }

    #[test]
    fn faz7b_categorized_settings_home_download_dns_and_adblock() {
        let guard = TempProfileGuard::new("settings_faz7b");
        let mut browser = guard.browser();
        browser.new_tab("about:settings");

        match browser.navigation_target_for_url("about:settings") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("Başlangıç ve Ana Sayfa"));
                assert!(html.contains("Arama Motoru"));
                assert!(html.contains("Reklam Engelleyici"));
                assert!(html.contains("Güvenli DNS"));
                assert!(html.contains("İndirmeler"));
                assert!(html.contains("<details class=\"adv-box\">"));
                assert!(html.contains("Gelişmiş ve Sistem Sayfaları (about:*)"));
                assert!(html.contains("pick-download-dir-btn"));
            }
            NavigationTarget::Url(_) => panic!("about:settings HTML dönmeli"),
        }

        // Ana sayfa doğrulama
        assert!(browser.set_home_url("https://www.wikipedia.org/").is_ok());
        assert_eq!(browser.profile.data.settings.home_url, "https://www.wikipedia.org/");
        assert_eq!(browser.new_tab_target_url(), "about:welcome");
        let _ = browser.plan_navigation("about:toggle-newtab-home");
        assert_eq!(browser.new_tab_target_url(), "https://www.wikipedia.org/");
        assert!(browser.set_home_url("javascript:alert(1)").is_err());
        assert!(browser.set_home_url("about:clear-history-all").is_err());

        // Özel indirme klasörü
        let dl_dir = guard.dir.join("ozel-indirmeler");
        let encoded_dl: String =
            url::form_urlencoded::byte_serialize(dl_dir.to_string_lossy().as_bytes()).collect();
        let _ = browser.plan_navigation(&format!("about:set-download-dir?path={encoded_dl}"));
        assert!(browser.profile.data.settings.download_dir.is_some());
        assert!(dl_dir.is_dir());
        let _ = browser.plan_navigation("about:reset-download-dir");
        assert!(browser.profile.data.settings.download_dir.is_none());

        // DNS & uBOL toggle
        let _ = browser.plan_navigation("about:set-dns-quad9");
        assert_eq!(browser.profile.data.settings.dns_provider, crate::dns::DnsProvider::Quad9);
        let _ = browser.plan_navigation("about:adblock-toggle");
        assert!(!browser.profile.data.settings.adblock_ubol_enabled);
        assert!(!browser.shield.enabled);
    }

    #[test]
    fn about_version_html_displays_v020_and_links() {
        let guard = TempProfileGuard::new("about_version_v020");
        let browser = guard.browser();
        let html = browser.about_version_html();

        assert!(html.contains(&format!("OxiBrowser {}", env!("CARGO_PKG_VERSION"))));
        assert!(html.contains(&Browser::escape_html(include_str!("../LICENSE"))));
        assert!(html.contains(&Browser::escape_html(include_str!("../THIRD_PARTY_NOTICES.md"))));
        assert!(html.contains("about:settings"));
        assert!(html.contains("about:cookies"));
        assert!(html.contains("about:shield"));
        assert!(html.contains("about:security"));
        assert!(html.contains("about:welcome"));
    }

    #[test]
    fn faz8a_cookie_governance_routes_and_allowlist_work() {
        let guard = TempProfileGuard::new("cookie_gov_faz8a");
        let mut browser = guard.browser();
        browser.new_tab("about:cookies");

        browser.sync_cookies_from_webview(vec![
            CookieItem {
                name: "SAPISID".to_string(),
                value: String::new(),
                domain: ".google.com".to_string(),
                path: "/".to_string(),
                created_at: 1,
                expires_at: None,
            },
            CookieItem {
                name: "_ga".to_string(),
                value: String::new(),
                domain: "example.com".to_string(),
                path: "/".to_string(),
                created_at: 1,
                expires_at: None,
            },
            CookieItem {
                name: "_fbp".to_string(),
                value: String::new(),
                domain: "trusted.example".to_string(),
                path: "/".to_string(),
                created_at: 1,
                expires_at: None,
            },
            CookieItem {
                name: "theme".to_string(),
                value: String::new(),
                domain: "example.com".to_string(),
                path: "/".to_string(),
                created_at: 1,
                expires_at: None,
            },
        ]);

        // HTML özet, rozet ve yönetim bağlantılarını içermeli
        match browser.navigation_target_for_url("about:cookies") {
            NavigationTarget::Html { html, .. } => {
                assert!(html.contains("Zorunlu: 1"));
                assert!(html.contains("İşlevsel: 1"));
                assert!(html.contains("İzleyici: 2"));
                assert!(html.contains("Otomatik temizlenen izleyici çerezi: 0"));
                assert!(html.contains("about:set-cookie-policy-essential-only"));
                assert!(html.contains("about:set-cookie-policy-standard"));
                assert!(html.contains("about:set-cookie-policy-allow-all"));
                assert!(html.contains("about:toggle-cookie-autopurge"));
                assert!(html.contains("about:purge-tracker-cookies"));
                assert!(html.contains("about:cookie-allow-trusted.example"));
                assert!(html.contains("badge-ok"));
                assert!(html.contains("badge-warn"));
                assert!(html.contains("badge-err"));
            }
            NavigationTarget::Url(_) => panic!("about:cookies HTML dönmeli"),
        }

        // İstisna ekle -> _fbp korunmalı, _ga temizlenmeli
        let _ = browser.plan_navigation("about:cookie-allow-trusted.example");
        assert!(browser
            .profile
            .data
            .settings
            .cookie_allowlist
            .contains(&"trusted.example".to_string()));
        // Geçersiz escape reddedilir
        let _ = browser.plan_navigation("about:cookie-allow-bad%ZZ.com");
        assert_eq!(browser.profile.data.settings.cookie_allowlist.len(), 1);

        // Tek tık izleyici temizleme (global ayar bayrağından ayrı, normal kapsamlı)
        let _ = browser.plan_navigation("about:purge-tracker-cookies");
        assert!(!browser.pending_cookie_purge);
        assert_eq!(
            browser.pending_cookie_purge_requests,
            vec![CookiePurgeScope::Normal]
        );
        assert_eq!(browser.tracker_cookies_purged, 1);
        let remaining: Vec<&str> = browser
            .profile
            .data
            .cookies
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(remaining, vec!["SAPISID", "_fbp", "theme"]);

        // İstisnayı kaldır
        let _ = browser.plan_navigation("about:cookie-unallow-trusted.example");
        assert!(browser.profile.data.settings.cookie_allowlist.is_empty());

        // Politika değiştirme (about:cookies ve about:settings dönüş kontrolü)
        browser.pending_cookie_purge = false;
        match browser.plan_navigation("about:set-cookie-policy-essential-only") {
            NavigationTarget::Html { url, .. } => assert_eq!(url, "about:cookies"),
            NavigationTarget::Url(_) => panic!("HTML dönmeli"),
        }
        assert_eq!(
            browser.profile.data.settings.cookie_policy,
            crate::cookies::CookiePolicyMode::EssentialOnly
        );
        assert!(browser.pending_cookie_purge);

        // about:settings üzerinden çağrılınca about:settings'e dönmeli
        let _ = browser.plan_navigation("about:settings");
        match browser.plan_navigation("about:set-cookie-policy-allow-all") {
            NavigationTarget::Html { url, .. } => assert_eq!(url, "about:settings"),
            NavigationTarget::Url(_) => panic!("HTML dönmeli"),
        }
        match browser.plan_navigation("about:toggle-cookie-autopurge") {
            NavigationTarget::Html { url, .. } => assert_eq!(url, "about:settings"),
            NavigationTarget::Url(_) => panic!("HTML dönmeli"),
        }
        assert!(!browser.profile.data.settings.auto_purge_tracker_cookies);
    }

    #[test]
    fn incognito_purge_tracker_cookies_is_scoped_and_preserves_normal_state() {
        let guard = TempProfileGuard::new("cookie_gov_incognito_scope");
        let mut browser = guard.browser();
        browser.new_tab("about:cookies");
        browser.sync_cookies_from_webview(vec![CookieItem {
            name: "_ga".to_string(),
            value: String::new(),
            domain: "normal.example".to_string(),
            path: "/".to_string(),
            created_at: 1,
            expires_at: None,
        }]);

        let normal_revision = browser.cookies_rev;
        let incog_id = browser.new_incognito_tab("about:cookies");
        browser.private_cookies = vec![
            CookieItem {
                name: "_fbp".to_string(),
                value: String::new(),
                domain: "private.example".to_string(),
                path: "/".to_string(),
                created_at: 1,
                expires_at: None,
            },
            CookieItem {
                name: "SAPISID".to_string(),
                value: String::new(),
                domain: ".google.com".to_string(),
                path: "/".to_string(),
                created_at: 1,
                expires_at: None,
            },
        ];

        let _ = browser.plan_navigation("about:purge-tracker-cookies");
        assert!(!browser.pending_cookie_purge);
        assert_eq!(
            browser.pending_cookie_purge_requests,
            vec![CookiePurgeScope::Incognito(incog_id)]
        );
        assert_eq!(browser.tracker_cookies_purged, 0);
        assert_eq!(browser.cookies_rev, normal_revision);
        assert_eq!(browser.profile.data.cookies.len(), 1);
        assert_eq!(browser.profile.data.cookies[0].name, "_ga");
        assert_eq!(browser.private_cookies.len(), 1);
        assert_eq!(browser.private_cookies[0].name, "SAPISID");
        assert_eq!(browser.visible_purge_count(), 1);
        assert!(browser.status_message.contains("1 gizli izleyici çerez temizlendi."));
    }

    #[test]
    fn legacy_settings_and_tab_serde_defaults_for_theme_and_vertical_tabs() {
        let legacy_settings = r#"{
            "default_search_url": "https://www.google.com/search?q={query}",
            "restore_session": true,
            "home_url": "about:welcome"
        }"#;
        let parsed: BrowserSettings = serde_json::from_str(legacy_settings).unwrap();
        assert_eq!(parsed.theme_mode, crate::theme::ThemeMode::System);
        assert!(!parsed.vertical_tabs);
        assert_eq!(parsed.shield_enabled, None);
        assert!(!parsed.shield_https_only);

        let legacy_adblock_off = r#"{
            "default_search_url": "https://www.google.com/search?q={query}",
            "restore_session": true,
            "home_url": "about:welcome",
            "adblock_ubol_enabled": false
        }"#;
        let guard = TempProfileGuard::new("legacy_shield_fallback");
        let wrapped = format!(r#"{{"settings": {legacy_adblock_off}}}"#);
        std::fs::write(&guard.path, wrapped).unwrap();
        let loaded = Browser::with_profile(ProfileStore::load_from_path(guard.path.clone()));
        assert!(!loaded.shield.enabled);
        assert!(!loaded.shield.https_only);

        let legacy_tab = r#"{ "id": 7, "title": "Eski", "url": "https://example.com" }"#;
        let tab: Tab = serde_json::from_str(legacy_tab).unwrap();
        assert_eq!(tab.group_id, None);
        assert!(!tab.audible);
        assert!(!tab.muted);
        assert_eq!(tab.favicon_url, None);
    }

    #[test]
    fn about_action_theme_and_vertical_tabs_persist_and_render_in_settings() {
        let guard = TempProfileGuard::new("appearance_actions");
        let mut browser = guard.browser();

        match browser.plan_navigation("about:action/set-theme/dark") {
            NavigationTarget::Html { url, html } => {
                assert_eq!(url, "about:settings");
                assert!(html.contains("Görünüm"));
                assert!(html.contains("about:action/set-theme/system"));
                assert!(html.contains("about:action/set-theme/light"));
                assert!(html.contains("about:action/set-theme/dark"));
                assert!(html.contains("about:action/toggle-vertical-tabs"));
            }
            NavigationTarget::Url(_) => panic!("about:settings HTML bekleniyordu"),
        }
        assert_eq!(
            browser.profile.data.settings.theme_mode,
            crate::theme::ThemeMode::Dark
        );

        let _ = browser.plan_navigation("about:action/set-theme/light");
        assert_eq!(
            browser.profile.data.settings.theme_mode,
            crate::theme::ThemeMode::Light
        );

        let _ = browser.plan_navigation("about:action/set-theme/system");
        assert_eq!(
            browser.profile.data.settings.theme_mode,
            crate::theme::ThemeMode::System
        );

        assert!(browser.handle_about_action("about:action/set-theme/hacker").is_none());

        let _ = browser.plan_navigation("about:action/toggle-vertical-tabs");
        assert!(browser.profile.data.settings.vertical_tabs);
        browser.profile.flush().unwrap();

        let reloaded = ProfileStore::load_from_path(guard.path.clone());
        assert!(reloaded.data.settings.vertical_tabs);
        assert_eq!(reloaded.data.settings.theme_mode, crate::theme::ThemeMode::System);
        drop(guard);
    }

    #[test]
    fn toolbar_pins_default_for_legacy_profile_and_persist_via_settings_actions() {
        let guard = TempProfileGuard::new("toolbar_pins_persist");
        // Eski profil dosyasında toolbar_pins alanı bulunmadığında varsayılanlar uygulanmalı.
        std::fs::write(
            &guard.path,
            r#"{"settings":{"home_url":"about:welcome","vertical_tabs":false}}"#,
        )
        .unwrap();
        let legacy = ProfileStore::load_from_path(guard.path.clone());
        assert_eq!(legacy.data.settings.toolbar_pins, crate::navbar::ToolbarPins::default());

        let mut browser = Browser::with_profile(legacy);
        assert!(browser.handle_about_action("about:action/toggle-toolbar-pin/invalid").is_none());

        let html = match browser.plan_navigation("about:action/toggle-toolbar-pin/history") {
            NavigationTarget::Html { url, html } => {
                assert_eq!(url, "about:settings");
                html
            }
            NavigationTarget::Url(_) => panic!("about:settings HTML bekleniyordu"),
        };
        assert!(browser.profile.data.settings.toolbar_pins.history);
        assert!(html.contains("Araç çubuğu kısayolları"));
        assert!(html.contains("id=\"settings-search\""));
        assert!(html.contains("id=\"settings-category\""));
        assert!(html.contains("about:action/toggle-toolbar-pin/tab_search"));
        assert!(html.contains("about:action/toggle-toolbar-pin/downloads"));
        assert!(html.contains("about:action/toggle-toolbar-pin/settings"));
        assert!(html.contains("about:action/toggle-toolbar-pin/history"));
        assert!(html.contains("✓ Geçmiş (Ctrl+Y) — Sabit"));

        let _ = browser.plan_navigation("about:action/toggle-toolbar-pin/downloads");
        assert!(!browser.profile.data.settings.toolbar_pins.downloads);
        browser.profile.flush().unwrap();

        let reloaded = ProfileStore::load_from_path(guard.path.clone());
        assert!(reloaded.data.settings.toolbar_pins.history);
        assert!(!reloaded.data.settings.toolbar_pins.downloads);
        assert!(reloaded.data.settings.toolbar_pins.tab_search);
        assert!(reloaded.data.settings.toolbar_pins.settings);

        let mut reset_browser = Browser::with_profile(reloaded);
        let _ = reset_browser.plan_navigation("about:action/reset-toolbar-pins");
        assert_eq!(
            reset_browser.profile.data.settings.toolbar_pins,
            crate::navbar::ToolbarPins::default()
        );
        drop(guard);
    }

    #[test]
    fn open_or_focus_internal_tab_preserves_active_page_and_privacy_boundary() {
        let guard = TempProfileGuard::new("safe_internal_opener");
        let mut browser = guard.browser();
        let active_id = browser.new_tab("https://example.com/article");
        let dl_normal = browser.new_tab("about:downloads");
        assert!(browser.switch_to_tab_id(active_id));

        // Normal sekmede açık İndirilenler'e odaklanır, aktif sayfa korunur.
        let (focused_id, created) = browser.open_or_focus_internal_tab("about:downloads");
        assert_eq!(focused_id, dl_normal);
        assert!(!created);
        assert_eq!(browser.tab(active_id).unwrap().url, "https://example.com/article");

        // Normal sekmede Ayarlar açık değilse aktif sayfa ezilmeden yeni normal sekme açılır.
        assert!(browser.switch_to_tab_id(active_id));
        let (settings_normal, created_settings) = browser.open_or_focus_internal_tab("about:settings");
        assert!(created_settings);
        assert_ne!(settings_normal, active_id);
        assert!(!browser.tab(settings_normal).unwrap().incognito);
        assert_eq!(browser.tab(active_id).unwrap().url, "https://example.com/article");

        // Gizli sekmeden İndirilenler açıldığında normal sekmeye sıçramaz, yeni gizli sekme açar.
        let incog_site = browser.new_incognito_tab("https://private.example/");
        let (dl_incog, created_dl_incog) = browser.open_or_focus_internal_tab("about:downloads");
        assert!(created_dl_incog);
        assert_ne!(dl_incog, dl_normal);
        assert!(browser.tab(dl_incog).unwrap().incognito);
        assert_eq!(browser.tab(incog_site).unwrap().url, "https://private.example/");

        // Tekrar gizli İndirilenler istendiğinde aynı gizli sekmeye odaklanır.
        assert!(browser.switch_to_tab_id(incog_site));
        let (dl_incog_again, created_again) = browser.open_or_focus_internal_tab("about:downloads");
        assert_eq!(dl_incog_again, dl_incog);
        assert!(!created_again);
        drop(guard);
    }

    #[test]
    fn shield_enabled_and_https_only_persist_across_reload() {
        let guard = TempProfileGuard::new("shield_persist");
        let mut browser = guard.browser();
        assert!(browser.shield.enabled);
        assert!(!browser.shield.https_only);

        // Toggle OxiShield off independently from uBOL and enable HTTPS-Only
        let _ = browser.plan_navigation("about:shield-toggle");
        let _ = browser.plan_navigation("about:shield-https-toggle");
        assert!(!browser.shield.enabled);
        assert!(browser.shield.https_only);
        assert!(browser.profile.data.settings.adblock_ubol_enabled);
        assert_eq!(browser.profile.data.settings.shield_enabled, Some(false));
        assert!(browser.profile.data.settings.shield_https_only);
        browser.profile.flush().unwrap();

        let reloaded = Browser::with_profile(ProfileStore::load_from_path(guard.path.clone()));
        assert!(!reloaded.shield.enabled);
        assert!(reloaded.shield.https_only);

        // Re-enable OxiShield and disable HTTPS-Only, verify persistence again
        let mut browser = reloaded;
        let _ = browser.plan_navigation("about:shield-toggle");
        let _ = browser.plan_navigation("about:shield-https-toggle");
        browser.profile.flush().unwrap();
        let reloaded2 = Browser::with_profile(ProfileStore::load_from_path(guard.path.clone()));
        assert!(reloaded2.shield.enabled);
        assert!(!reloaded2.shield.https_only);
    }

    #[test]
    fn welcome_and_settings_do_not_report_oxishield_active_when_disabled() {
        let guard = TempProfileGuard::new("shield_indicators");
        let mut browser = guard.browser();
        browser.profile.data.settings.adblock_ubol_enabled = true;
        browser.profile.data.settings.shield_enabled = Some(false);
        browser.shield.enabled = false;
        browser.shield.https_only = true;
        browser.profile.data.settings.shield_https_only = true;
        browser.profile.data.settings.cookie_policy =
            crate::cookies::CookiePolicyMode::EssentialOnly;
        browser.ubol_status = crate::adblock::UbolStatus::NotInstalled;

        let welcome = browser.welcome_html();
        assert!(!welcome.contains("OxiShield Aktif"));
        assert!(welcome.contains("OxiShield Kapalı"));

        let settings = browser.settings_html();
        assert!(!settings.contains("OxiShield aktif"));
        assert!(settings.contains("OxiShield kapalı"));
        assert!(settings.contains("OxiShield: Kapalı"));
        assert!(settings.contains("HTTPS-Only modu: Açık"));
        assert!(settings.contains("Sıkı"));

        browser.ubol_status = crate::adblock::UbolStatus::Installing;
        let welcome_installing = browser.welcome_html();
        assert!(!welcome_installing.contains("OxiShield · uBOL kuruluyor"));
        assert!(welcome_installing.contains("OxiShield Kapalı · uBOL kuruluyor"));

        browser.ubol_status = crate::adblock::UbolStatus::Installed(crate::adblock::UbolMetadata {
            version: "1.0.0".to_string(),
            source_url: "https://example.com".to_string(),
            sha256: "0".repeat(64),
            installed_at: 1,
        });
        let welcome_ubol = browser.welcome_html();
        assert!(!welcome_ubol.contains("OxiShield Aktif"));
        assert!(welcome_ubol.contains("uBOL · OxiShield Kapalı"));
    }

    #[test]
    fn extension_toolbar_details_offer_search_choice_only_for_selected_provider() {
        let guard = TempProfileGuard::new("ext-details");
        let mut browser = Browser::with_profile(ProfileStore::load_from_path(guard.path.clone()));
        let id = "jhagicoeeifaamcacdeifbjacnbgbeip";
        let dir = browser.profile_dir().join("extensions").join(format!("cws-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), r#"{"manifest_version":3,
            "chrome_settings_overrides":{"search_provider":{"search_url":"https://duckduckgo.com/?q={searchTerms}"}}}"#).unwrap();
        browser.record_extension_installed("DuckDuckGo Search".into(), dir, "1");
        let html = browser.about_page_html(&format!("about:extensions/{id}"));
        assert!(html.contains("DuckDuckGo Search"));
        assert!(html.contains("about:set-search-duckduckgo"));
        assert!(html.contains("about:action/ext-toggle/0"));
        assert!(!browser.about_page_html("about:extensions/missing").contains("ext-toggle/0"));
    }

    #[test]
    fn cws_extension_queue_toggle_remove_and_xss_escape_work() {
        let guard = TempProfileGuard::new("cws-ext");
        let mut browser = Browser::with_profile(ProfileStore::load_from_path(guard.path.clone()));
        let valid_id = "jghecgabfgfdldnmbfkhmffcabddioke";

        assert!(!browser.queue_cws_extension_install("../../evil".to_string()));
        assert!(browser.queue_cws_extension_install(valid_id.to_string()));
        assert!(!browser.queue_cws_extension_install(valid_id.to_string()));
        assert_eq!(browser.take_pending_cws_installs(), vec![valid_id.to_string()]);
        assert!(browser.take_pending_cws_installs().is_empty());

        let ext_dir = browser.profile_dir().join("extensions").join(format!("cws-{valid_id}"));
        std::fs::create_dir_all(&ext_dir).unwrap();
        std::fs::write(
            ext_dir.join("manifest.json"),
            r#"{"manifest_version":3,"name":"<script>alert(1)</script>","version":"2.4.0"}"#,
        )
        .unwrap();
        browser.record_extension_installed("<script>alert(1)</script>".to_string(), ext_dir.clone(), "2.4.0");
        assert_eq!(browser.profile.data.extensions.len(), 1);
        assert!(browser.profile.data.extensions[0].enabled);

        let html = browser.extensions_html();
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("ext-install-btn"));
        assert!(html.contains("about:action/ext-toggle/0"));
        assert!(html.contains("about:action/ext-remove/0"));

        let _ = browser.plan_navigation("about:action/ext-toggle/0");
        assert!(!browser.profile.data.extensions[0].enabled);

        let _ = browser.plan_navigation("about:action/ext-remove/0");
        assert!(browser.profile.data.extensions.is_empty());
        assert!(!ext_dir.exists());
        drop(guard);
    }

    #[test]
    fn ensure_layout_skips_unchanged_viewport_and_bumps_on_resize_or_navigation() {
        let g = TempProfileGuard::new("relayout_rev");
        let mut browser = g.browser();
        browser.new_tab("");

        browser.parse_and_render(
            r#"<html><body style="height: 1000px;">Tall</body></html>"#,
            "about:one",
        );
        let rev_after_load = browser.layout_revision;
        assert!(rev_after_load > 0);

        browser.ensure_layout(400.0, 200.0);
        let rev_after_resize = browser.layout_revision;
        assert_eq!(rev_after_resize, rev_after_load + 1);

        browser.scroll_by(120.0);
        browser.ensure_layout(400.0, 200.0);
        assert_eq!(browser.layout_revision, rev_after_resize);

        browser.ensure_layout(640.0, 200.0);
        assert_eq!(browser.layout_revision, rev_after_resize + 1);

        browser.parse_and_render("<html><body>Second</body></html>", "about:two");
        assert_eq!(browser.layout_revision, rev_after_resize + 2);
    }

    #[test]
    fn handle_performance_action_updates_settings_and_returns_page() {
        let g = TempProfileGuard::new("perf_action");
        let mut browser = g.browser();
        browser.new_tab("about:performance");

        let before_saver = browser.profile.data.settings.memory_saver_enabled;
        let target = browser.plan_navigation("about:perf-memory-saver-toggle");
        assert_eq!(
            browser.profile.data.settings.memory_saver_enabled,
            !before_saver
        );
        assert!(matches!(target, NavigationTarget::Html { url, .. } if url == "about:performance"));

        let _ = browser.plan_navigation("about:perf-hw-lowend");
        assert_eq!(
            browser.profile.data.settings.hw_accel_profile,
            crate::hw_accel::HwAccelProfile::LowEnd15Yr
        );

        let _ = browser.plan_navigation("about:perf-sleep-now");
        assert!(browser.pending_sleep_now);
    }

    #[test]
    fn internal_navigation_actions_clear_global_and_tab_loading() {
        let g = TempProfileGuard::new("internal_loading_reset");
        let mut browser = g.browser();
        let tab_id = browser.new_tab("about:welcome");
        assert!(browser.save_password_for_url("https://example.com/login", "kutay", "Secret123"));
        browser.add_cookie("session", "val", "example.com", "/", None);

        for action in [
            "about:action/set-theme/dark",
            "about:perf-memory-saver-toggle",
            "about:delete-password-0",
            "about:clear-passwords",
            "about:delete-cookies-example.com",
            "about:clear-cookies",
        ] {
            browser.mark_tab_loading(tab_id, "https://example.com");
            assert!(browser.loading, "{action} öncesi genel loading true olmalı");
            assert!(
                browser.active_tab().unwrap().loading,
                "{action} öncesi aktif sekme loading true olmalı"
            );

            let target = browser.plan_navigation(action);
            assert!(matches!(target, NavigationTarget::Html { .. }), "{action} Html dönmeli");
            assert!(!browser.loading, "{action} sonrası genel loading false olmalı");
            assert!(
                !browser.active_tab().unwrap().loading,
                "{action} sonrası aktif sekme loading false olmalı"
            );
        }

        for (page, action) in [
            ("about:profile-save", "about:profile-retry"),
            ("about:sync", "about:sync-cancel"),
        ] {
            browser.current_url = page.to_string();
            browser.loading = true;
            if let Some(tab) = browser.active_tab_mut() {
                tab.url = page.to_string();
                tab.loading = true;
            }
            let target = browser.plan_navigation(action);
            assert!(matches!(target, NavigationTarget::Html { url, .. } if url == page));
            assert!(!browser.loading, "{action} sonrası genel loading false olmalı");
            assert!(
                !browser.active_tab().unwrap().loading,
                "{action} sonrası aktif sekme loading false olmalı"
            );
        }
    }

    #[test]
    fn tab_loading_is_transient_and_not_restored_from_legacy_json() {
        let legacy_tab = r#"{ "id": 12, "title": "Eski Yüklenen", "url": "https://example.com", "loading": true }"#;
        let tab: Tab = serde_json::from_str(legacy_tab).unwrap();
        assert!(!tab.loading);

        let mut active_loading = tab;
        active_loading.loading = true;
        let encoded = serde_json::to_string(&active_loading).unwrap();
        assert!(!encoded.contains("\"loading\""));
    }

    #[test]
    fn navigation_resets_stale_audible_and_preserves_mute_and_fragment_jumps() {
        let g = TempProfileGuard::new("audio_nav_reset");
        let mut browser = g.browser();
        let tab_id = browser.new_tab("https://a.example/page");
        {
            let tab = browser.tab_mut(tab_id).unwrap();
            tab.audible = true;
            tab.muted = true;
        }

        // Aynı belge içi hash geçişinde sesli bayrağı korunur.
        browser.mark_tab_loading(tab_id, "https://a.example/page#bolum2");
        assert!(browser.tab(tab_id).unwrap().audible);
        assert!(browser.tab(tab_id).unwrap().muted);

        // Farklı belgeye geçişte eski audible sıfırlanır, muted korunur.
        browser.mark_tab_loading(tab_id, "https://b.example/other");
        assert!(!browser.tab(tab_id).unwrap().audible);
        assert!(browser.tab(tab_id).unwrap().muted);

        // Aynı URL yeniden yüklemesinde eski audible sıfırlanır.
        browser.tab_mut(tab_id).unwrap().audible = true;
        browser.mark_tab_loading(tab_id, "https://b.example/other");
        assert!(!browser.tab(tab_id).unwrap().audible);
        assert!(browser.tab(tab_id).unwrap().muted);

        // finish_tab_load yalnız sondaki eğik çizgi normalleşmesinde audible'ı korur.
        browser.tab_mut(tab_id).unwrap().url = "https://b.example".to_string();
        browser.tab_mut(tab_id).unwrap().audible = true;
        browser.finish_tab_load(tab_id, "https://b.example/");
        assert!(browser.tab(tab_id).unwrap().audible);

        // finish_tab_load beklenmedik farklı belge URL'sinde eski audible'ı sıfırlar.
        browser.finish_tab_load(tab_id, "https://c.example/redirected");
        assert!(!browser.tab(tab_id).unwrap().audible);
        assert!(browser.tab(tab_id).unwrap().muted);
    }

    #[test]
    fn search_data_revisions_and_caches_track_all_browser_mutations() {
        use crate::command_palette::{CommandAction, PaletteCache, PALETTE_MAX_ITEMS};
        use crate::omnibox::{OmniboxCache, OMNIBOX_MAX_ITEMS};
        use rusqlite::Connection;

        let g = TempProfileGuard::new("search_rev_all_mutations");
        let mut browser = g.browser();
        let mut omni = OmniboxCache::new();
        let mut pal = PaletteCache::new();

        // ProfileData JSON biçimi yeni revizyon alanları içermemeli.
        let encoded = serde_json::to_string(&browser.profile.data).unwrap();
        assert!(!encoded.contains("bookmarks_rev"));
        assert!(!encoded.contains("history_rev"));
        assert!(!encoded.contains("search_owner_id"));
        assert_eq!(browser.search_data_revision(), (0, 0));

        let tab_id = browser.new_tab("https://alpha-bm.example/page");
        browser.tab_mut(tab_id).unwrap().title = "Alpha Yer İmi".to_string();

        // İlk sorgu indeks kurar, veri değişmezse aynı indeks yeniden kullanılır.
        assert!(omni.suggest_for_browser("alpha", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert_eq!(omni.build_count(), 1);
        assert!(omni.suggest_for_browser("alpha", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert_eq!(omni.build_count(), 1);

        assert!(pal.filter_for_browser("alpha-bm", &browser, PALETTE_MAX_ITEMS).iter().any(|i| matches!(i.action, CommandAction::SwitchTab(_))));
        assert_eq!(pal.build_count(), 1);
        let _ = pal.filter_for_browser("alpha-bm", &browser, PALETTE_MAX_ITEMS);
        assert_eq!(pal.build_count(), 1);

        // 1) Yer imi ekleme
        assert!(browser.toggle_bookmark_active());
        assert_eq!(browser.bookmarks_revision(), 1);
        let bm_omni = omni.suggest_for_browser("alpha", &browser, OMNIBOX_MAX_ITEMS);
        assert!(bm_omni.iter().any(|s| s.url == "https://alpha-bm.example/page"));
        assert_eq!(omni.build_count(), 2);
        let bm_pal = pal.filter_for_browser("Alpha Yer İmi", &browser, PALETTE_MAX_ITEMS);
        assert!(bm_pal.iter().any(|i| i.badge == "Yer İmi"));
        assert_eq!(pal.build_count(), 2);

        // 2) Eşit uzunlukta yer imi sil + farklı yer imi ekle (len == 1 -> 0 -> 1)
        assert!(!browser.toggle_bookmark_active());
        assert_eq!(browser.bookmarks_revision(), 2);
        browser.tab_mut(tab_id).unwrap().url = "https://beta-bm.example/page".to_string();
        browser.tab_mut(tab_id).unwrap().title = "Beta Yer İmi".to_string();
        assert!(browser.toggle_bookmark_active());
        assert_eq!(browser.bookmarks_revision(), 3);
        assert_eq!(browser.profile.data.bookmarks.len(), 1);
        assert!(omni.suggest_for_browser("alpha-bm", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert!(omni.suggest_for_browser("beta-bm", &browser, OMNIBOX_MAX_ITEMS).iter().any(|s| s.url == "https://beta-bm.example/page"));
        assert!(pal.filter_for_browser("beta-bm", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Yer İmi"));
        assert!(!pal.filter_for_browser("alpha-bm", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Yer İmi"));

        // 3) Geçmiş ekleme (push_history_entry_for_tab)
        let hrev0 = browser.history_revision();
        browser.push_history_entry_for_tab(tab_id, "İlk Geçmiş".to_string(), "https://hist-one.example/".to_string());
        assert_eq!(browser.history_revision(), hrev0.wrapping_add(1));
        assert!(omni.suggest_for_browser("hist-one", &browser, OMNIBOX_MAX_ITEMS).iter().any(|s| s.url == "https://hist-one.example/"));
        assert!(pal.filter_for_browser("hist-one", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Geçmiş"));

        // 4) Tekil geçmiş silme
        let hrev1 = browser.history_revision();
        assert!(browser.delete_history_at(0));
        assert_eq!(browser.history_revision(), hrev1.wrapping_add(1));
        assert!(omni.suggest_for_browser("hist-one", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert!(pal.filter_for_browser("hist-one", &browser, PALETTE_MAX_ITEMS).is_empty());

        // 5) Aralıklı geçmiş temizleme
        let now = 1_800_000_000u64;
        browser.profile.data.history = HistoryBuffer::from(vec![
            HistoryEntry { title: "Eski".to_string(), url: "https://old-h.example/".to_string(), visited_at: now - 90_000 },
            HistoryEntry { title: "Bugün".to_string(), url: "https://today-h.example/".to_string(), visited_at: now - 60 },
        ]);
        browser.bump_history_rev();
        assert_eq!(browser.clear_history_range_at(HistoryClearRange::LastHour, now), 1);
        assert!(omni.suggest_for_browser("today-h", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert!(omni.suggest_for_browser("old-h", &browser, OMNIBOX_MAX_ITEMS).iter().any(|s| s.url == "https://old-h.example/"));
        assert!(!pal.filter_for_browser("today-h", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Geçmiş"));
        assert!(pal.filter_for_browser("old-h", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Geçmiş"));

        // 6) clear_browsing_data
        let hrev_clear = browser.history_revision();
        browser.clear_browsing_data();
        assert_eq!(browser.history_revision(), hrev_clear.wrapping_add(1));
        assert!(omni.suggest_for_browser("old-h", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert!(pal.filter_for_browser("old-h", &browser, PALETTE_MAX_ITEMS).is_empty());

        // 7) 10k sınırında ekleme + budama (uzunluk 10_000 sabit kalır)
        browser.profile.data.history = (0..MAX_HISTORY_ENTRIES)
            .map(|i| HistoryEntry {
                title: format!("Kayıt {i}"),
                url: format!("https://cap-{i}.example/"),
                visited_at: 1_700_000_000 + i as u64,
            })
            .collect();
        browser.bump_history_rev();
        let hrev_cap = browser.history_revision();
        browser.push_history_entry_for_tab(
            tab_id,
            "On Bin Birinci".to_string(),
            "https://cap-new-10000.example/".to_string(),
        );
        assert_eq!(browser.profile.data.history.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(browser.history_revision(), hrev_cap.wrapping_add(1));
        assert!(omni.suggest_for_browser("cap-0.example", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert!(omni.suggest_for_browser("cap-new-10000", &browser, OMNIBOX_MAX_ITEMS).iter().any(|s| s.url == "https://cap-new-10000.example/"));
        assert!(pal.filter_for_browser("cap-new-10000", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Geçmiş"));

        // 8) Chrome yer imi ve geçmiş içe aktarma
        let import_dir = g.dir.join("chrome-prof");
        std::fs::create_dir_all(&import_dir).unwrap();
        let bm_json = r#"{
            "roots": {
                "bookmark_bar": {
                    "type": "folder",
                    "children": [
                        { "type": "url", "name": "Chrome Şifre Rehberi", "url": "https://chrome-bm.example/sifre" }
                    ]
                }
            }
        }"#;
        std::fs::write(import_dir.join("Bookmarks"), bm_json).unwrap();
        let conn = Connection::open(import_dir.join("History")).unwrap();
        conn.execute_batch(
            "CREATE TABLE urls (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url LONGVARCHAR,
                title LONGVARCHAR,
                visit_count INTEGER DEFAULT 0 NOT NULL,
                typed_count INTEGER DEFAULT 0 NOT NULL,
                last_visit_time INTEGER NOT NULL,
                hidden INTEGER DEFAULT 0 NOT NULL
            );
            INSERT INTO urls (url, title, visit_count, typed_count, last_visit_time, hidden)
            VALUES ('https://chrome-hist.example/', 'Chrome Geçmiş', 1, 0, 14000000000000000, 0);",
        )
        .unwrap();
        drop(conn);

        let brev_imp = browser.bookmarks_revision();
        let (ba, _) = browser.import_chrome_bookmarks_from_profile(&import_dir).unwrap();
        assert_eq!(ba, 1);
        assert_eq!(browser.bookmarks_revision(), brev_imp.wrapping_add(1));
        assert!(omni.suggest_for_browser("chrome-bm", &browser, OMNIBOX_MAX_ITEMS).iter().any(|s| s.url == "https://chrome-bm.example/sifre"));
        assert!(pal.filter_for_browser("chrome-bm", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Yer İmi"));

        let hrev_imp = browser.history_revision();
        let report = browser.import_chrome_history_report_from_profile(&import_dir).unwrap();
        assert_eq!(report.added, 1);
        assert_eq!(report.evicted_existing, 1);
        assert_eq!(browser.profile.data.history.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(browser.history_revision(), hrev_imp.wrapping_add(1));
        assert!(omni.suggest_for_browser("chrome-hist", &browser, OMNIBOX_MAX_ITEMS).iter().any(|s| s.url == "https://chrome-hist.example/"));
        assert!(pal.filter_for_browser("chrome-hist", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Geçmiş"));

        // 9) Sync snapshot uygulama (apply_snapshot)
        let mut snapshot = ProfileData::default();
        snapshot.bookmarks.push(Bookmark {
            id: 1,
            title: "Yedek Yer İmi".to_string(),
            url: "https://sync-bm.example/".to_string(),
            folder: String::new(),
            created_at: 1,
        });
        snapshot.history.push(HistoryEntry {
            title: "Yedek Geçmiş".to_string(),
            url: "https://sync-hist.example/".to_string(),
            visited_at: 1_900_000_000,
        });
        let brev_sync = browser.bookmarks_revision();
        let hrev_sync = browser.history_revision();
        let _ = browser.apply_snapshot(snapshot, false).unwrap();
        assert_eq!(browser.bookmarks_revision(), brev_sync.wrapping_add(1));
        assert_eq!(browser.history_revision(), hrev_sync.wrapping_add(1));
        assert!(omni.suggest_for_browser("sync-bm", &browser, OMNIBOX_MAX_ITEMS).iter().any(|s| s.url == "https://sync-bm.example/"));
        assert!(omni.suggest_for_browser("sync-hist", &browser, OMNIBOX_MAX_ITEMS).iter().any(|s| s.url == "https://sync-hist.example/"));
        assert!(pal.filter_for_browser("sync-bm", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Yer İmi"));
        assert!(pal.filter_for_browser("sync-hist", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Geçmiş"));

        // Veri değişmeden arka arkaya sorgularda yeniden indeks kurulmamalı.
        let omni_builds = omni.build_count();
        let pal_builds = pal.build_count();
        for q in ["sync-bm", "sync-hist", "chrome-bm", "yok-boyle-bir-sey"] {
            let _ = omni.suggest_for_browser(q, &browser, OMNIBOX_MAX_ITEMS);
            let _ = pal.filter_for_browser(q, &browser, PALETTE_MAX_ITEMS);
        }
        assert_eq!(omni.build_count(), omni_builds);
        assert_eq!(pal.build_count(), pal_builds);
    }

    #[test]
    fn search_caches_reuse_bookmarks_on_single_visit_and_10k_rollover() {
        use crate::command_palette::{filter_commands, PaletteCache, PALETTE_MAX_ITEMS};
        use crate::omnibox::{suggest, OmniboxCache, OMNIBOX_MAX_ITEMS};

        let g = TempProfileGuard::new("search_split_10k_rollover");
        let mut browser = g.browser();
        let tab_id = browser.new_tab("https://active.example/");
        browser.profile.data.bookmarks = (0..50)
            .map(|i| Bookmark {
                id: i + 1,
                title: format!("Yer İmi {i}"),
                url: format!("https://bm-{i}.example/"),
                folder: String::new(),
                created_at: 1,
            })
            .collect();
        browser.profile.data.history = (0..MAX_HISTORY_ENTRIES)
            .map(|i| HistoryEntry {
                title: format!("Geçmiş {i}"),
                url: format!("https://h-{i}.example/"),
                visited_at: 1_700_000_000 + i as u64,
            })
            .collect();

        let mut omni = OmniboxCache::new();
        let mut pal = PaletteCache::new();
        assert!(omni.suggest_for_browser("bm-10", &browser, OMNIBOX_MAX_ITEMS).iter().any(|s| s.url == "https://bm-10.example/"));
        assert!(pal.filter_for_browser("bm-10", &browser, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Yer İmi"));
        assert_eq!(omni.bookmark_build_count(), 1);
        assert_eq!(omni.history_build_count(), 1);
        assert_eq!(omni.history_incremental_count(), 0);
        assert_eq!(pal.bookmark_build_count(), 1);
        assert_eq!(pal.history_build_count(), 1);

        // 10k sınırında tek ziyaret: bookmark yeniden indekslenmemeli, omnibox artımlı güncellenmeli.
        browser.push_history_entry_for_tab(
            tab_id,
            "Yeni Rollover".to_string(),
            "https://rollover-new.example/".to_string(),
        );
        assert_eq!(browser.profile.data.history.len(), MAX_HISTORY_ENTRIES);
        assert!(omni.suggest_for_browser("h-0.example", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert_eq!(
            omni.suggest_for_browser("rollover-new", &browser, OMNIBOX_MAX_ITEMS),
            suggest(
                "rollover-new",
                &browser.profile.data.bookmarks,
                &browser.profile.data.history,
                OMNIBOX_MAX_ITEMS,
            )
        );
        assert_eq!(omni.bookmark_build_count(), 1);
        assert_eq!(omni.history_build_count(), 1);
        assert_eq!(omni.history_incremental_count(), 1);

        let pal_res = pal.filter_for_browser("rollover-new", &browser, PALETTE_MAX_ITEMS);
        let tabs_owned: Vec<(u32, String, String)> = browser
            .tabs
            .iter()
            .map(|t| (t.id, t.title.clone(), t.url.clone()))
            .collect();
        let bm_owned: Vec<(String, String)> = browser
            .profile
            .data
            .bookmarks
            .iter()
            .map(|b| (b.title.clone(), b.url.clone()))
            .collect();
        let hist_owned: Vec<(String, String)> = browser
            .profile
            .data
            .history
            .iter()
            .rev()
            .take(100)
            .map(|h| (h.title.clone(), h.url.clone()))
            .collect();
        assert_eq!(
            pal_res,
            filter_commands("rollover-new", &tabs_owned, &bm_owned, &hist_owned, PALETTE_MAX_ITEMS)
        );
        assert_eq!(pal.bookmark_build_count(), 1);
        assert_eq!(pal.history_build_count(), 2);

        // Tekil geçmiş silme last_history_append bilgisini sıfırlamalı ve tam geçmiş yenilemesi yapmalı (yer imine dokunmadan).
        assert!(browser.delete_history_at(0));
        assert!(omni.suggest_for_browser("h-1.example", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert_eq!(omni.bookmark_build_count(), 1);
        assert_eq!(omni.history_build_count(), 2);
        assert_eq!(omni.history_incremental_count(), 1);

        // 10k altına indikten sonra tek ziyaret (evicted == 0) tekrar artımlı güncellenmeli.
        browser.push_history_entry_for_tab(
            tab_id,
            "On Bininci".to_string(),
            "https://append-grow.example/".to_string(),
        );
        assert_eq!(
            omni.suggest_for_browser("append-grow", &browser, OMNIBOX_MAX_ITEMS),
            suggest(
                "append-grow",
                &browser.profile.data.bookmarks,
                &browser.profile.data.history,
                OMNIBOX_MAX_ITEMS,
            )
        );
        assert_eq!(omni.bookmark_build_count(), 1);
        assert_eq!(omni.history_build_count(), 2);
        assert_eq!(omni.history_incremental_count(), 2);
    }

    #[test]
    fn persist_session_fast_path_reuses_arcs_and_catches_direct_edits_on_flush_and_drop() {
        let g = TempProfileGuard::new("fast_path_verify");
        let mut browser = g.browser();
        let tab_id = browser.new_tab("https://fast.example/");
        browser.profile.data.bookmarks = (0..200)
            .map(|i| Bookmark {
                id: (i as u64) + 1,
                title: format!("BM {i}"),
                url: format!("https://bm-{i}.example/"),
                folder: String::new(),
                created_at: i as u64,
            })
            .collect();
        browser.profile.data.history = (0..1000)
            .map(|i| HistoryEntry {
                title: format!("Hist {i}"),
                url: format!("https://hist-{i}.example/"),
                visited_at: 1_000 + i as u64,
            })
            .collect();
        browser.profile.data.downloads.push(DownloadItem {
            url: "https://dl.example/file.bin".to_string(),
            path: None,
            state: DownloadState::Completed,
            started_at: 10,
            finished_at: Some(20),
        });
        browser.profile.data.passwords.push(PasswordCredential {
            origin: "https://pw.example".to_string(),
            username: "u".to_string(),
            password: "enc".to_string(),
            updated_at: 30,
        });
        browser.profile.data.cookies.push(CookieItem {
            name: "sid".to_string(),
            value: String::new(),
            domain: "ck.example".to_string(),
            path: "/".to_string(),
            created_at: 40,
            expires_at: None,
        });
        browser.profile.data.extensions.push(ExtensionItem {
            name: "Ext".to_string(),
            path: PathBuf::from("ext"),
            enabled: true,
            installed_at: 50,
        });

        // İlk persist_session_ui damgaları kurar (tam tarama), ikinci persist_session_ui hızlı yolu kullanır.
        browser.enable_ui_managed_fast_persist();
        browser.persist_session_ui();
        let (bm0, hist0, dl0, pw0, ck0, ext0) = {
            let cache = browser.profile.writer_state().cache.lock().unwrap();
            assert!(!cache.unverified_fast_save);
            (
                cache.bookmarks.shared.0.clone(),
                cache.history.snapshot.clone(),
                cache.downloads.shared.0.clone(),
                cache.passwords.shared.0.clone(),
                cache.cookies.shared.0.clone(),
                cache.extensions.shared.0.clone(),
            )
        };

        browser.update_tab_title(tab_id, "Yeni Başlık");
        browser.persist_session_ui();
        {
            let cache = browser.profile.writer_state().cache.lock().unwrap();
            assert!(cache.unverified_fast_save);
            assert!(Arc::ptr_eq(&bm0, &cache.bookmarks.shared.0));
            assert!(hist0.chunks_ptr_eq(&cache.history.snapshot));
            assert!(Arc::ptr_eq(&dl0, &cache.downloads.shared.0));
            assert!(Arc::ptr_eq(&pw0, &cache.passwords.shared.0));
            assert!(Arc::ptr_eq(&ck0, &cache.cookies.shared.0));
            assert!(Arc::ptr_eq(&ext0, &cache.extensions.shared.0));
        }

        // UI-sahipli hızlı yol üzerinden cookies_rev, history_rev ve bookmarks_rev değişimleri hemen yansır.
        browser.sync_cookies_from_webview(vec![CookieItem {
            name: "fresh".to_string(),
            value: String::new(),
            domain: "fresh.example".to_string(),
            path: "/".to_string(),
            created_at: 99,
            expires_at: None,
        }]);
        browser.persist_session_ui();
        {
            let cache = browser.profile.writer_state().cache.lock().unwrap();
            assert!(!Arc::ptr_eq(&ck0, &cache.cookies.shared.0));
            assert_eq!(cache.cookies.shared.0[0].name, "fresh");
            assert!(Arc::ptr_eq(&bm0, &cache.bookmarks.shared.0));
            assert!(hist0.chunks_ptr_eq(&cache.history.snapshot));
        }
        let ck1 = browser.profile.writer_state().cache.lock().unwrap().cookies.shared.0.clone();

        // Eşit uzunlukta history_rev ve bookmarks_rev değişimleri de hızlı yolda hemen güncellenir.
        browser.profile.data.history[0].title = "Rev History".to_string();
        browser.bump_history_rev();
        browser.profile.data.bookmarks[0].title = "Rev Bookmark".to_string();
        browser.bump_bookmarks_rev();
        browser.persist_session_internal();
        {
            let cache = browser.profile.writer_state().cache.lock().unwrap();
            assert!(!hist0.chunks_ptr_eq(&cache.history.snapshot));
            assert_eq!(cache.history.snapshot.iter().next().unwrap().title, "Rev History");
            assert!(!Arc::ptr_eq(&bm0, &cache.bookmarks.shared.0));
            assert_eq!(cache.bookmarks.shared.0[0].title, "Rev Bookmark");
            assert!(Arc::ptr_eq(&ck1, &cache.cookies.shared.0));
            assert!(Arc::ptr_eq(&dl0, &cache.downloads.shared.0));
            assert!(Arc::ptr_eq(&pw0, &cache.passwords.shared.0));
            assert!(Arc::ptr_eq(&ext0, &cache.extensions.shared.0));
        }

        // Doğrudan pub data eklemesi (uzunluk değişimi) persist_session_ui tarafından hemen görülür.
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Eklenen".to_string(),
            url: "https://bm-added.example/".to_string(),
            folder: String::new(),
            created_at: 999,
        });
        browser.persist_session_ui();
        browser.profile.flush().unwrap();
        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.bookmarks.len(), 201);
        assert_eq!(reloaded.data.bookmarks.last().unwrap().url, "https://bm-added.example/");

        // Savunma derinliği: eşit uzunlukta doğrudan yerinde düzenleme flush() ile korunur.
        browser.persist_session_ui();
        browser.profile.data.bookmarks[0].title = "Yerinde Flush Düzenlemesi".to_string();
        browser.profile.data.cookies[0].path = "/changed".into();
        browser.profile.data.downloads[0].state = DownloadState::Failed;
        browser.persist_session_ui();
        browser.profile.flush().unwrap();
        let disk_after_flush = std::fs::read_to_string(&g.path).unwrap();
        assert_eq!(
            disk_after_flush,
            serde_json::to_string(&browser.profile.data).unwrap()
        );
        assert_eq!(
            ProfileStore::load_from_path(g.path.clone()).data.bookmarks[0].title,
            "Yerinde Flush Düzenlemesi"
        );
        assert_eq!(
            ProfileStore::load_from_path(g.path.clone()).data.downloads[0].state,
            DownloadState::Failed
        );

        // Savunma derinliği: eşit uzunlukta doğrudan yerinde düzenleme yalnız Drop ile korunur.
        browser.profile.data.history[0].title = "Yerinde Drop Düzenlemesi".to_string();
        browser.profile.data.cookies[0].path = "/drop".into();
        browser.profile.data.passwords[0].username = "drop_user".to_string();
        browser.profile.data.extensions[0].enabled = false;
        browser.persist_session_ui();
        browser.update_tab_title(tab_id, "Drop Başlığı");
        let expected_compact = serde_json::to_string(&browser.profile.data).unwrap();
        drop(browser);

        let disk_after_drop = std::fs::read_to_string(&g.path).unwrap();
        assert_eq!(disk_after_drop, expected_compact);
        let after_drop = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(after_drop.data.history[0].title, "Yerinde Drop Düzenlemesi");
        assert_eq!(after_drop.data.passwords[0].username, "drop_user");
        assert!(!after_drop.data.extensions[0].enabled);
        assert_eq!(after_drop.data.session_tabs[0].title, "Drop Başlığı");
    }

    #[test]
    fn profile_store_clone_and_failed_staged_save_do_not_poison_main_store() {
        let g = TempProfileGuard::new("clone_poison");
        let mut browser = g.browser();
        let tab_id = browser.new_tab("https://main.example/");
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Ana Kayıt".to_string(),
            url: "https://main-bm.example/".to_string(),
            folder: String::new(),
            created_at: 1,
        });
        browser.persist_session();
        browser.profile.flush().unwrap();

        // Başarısız staged.save() ana önbelleği zehirlememeli.
        let _ = std::fs::remove_file(&g.path);
        std::fs::create_dir_all(&g.path).unwrap();
        let mut staged = browser.profile.clone();
        assert_ne!(staged.store_id, browser.profile.store_id);
        staged.data.bookmarks.push(Bookmark {
            id: 2,
            title: "Zehirli Staged".to_string(),
            url: "https://poison.example/".to_string(),
            folder: String::new(),
            created_at: 2,
        });
        assert!(staged.save().is_err());
        drop(staged);

        // Engel kaldırıldıktan sonra önce save_title_deferred, sonra persist_session ana veriyi yazmalı.
        std::fs::remove_dir_all(&g.path).unwrap();
        browser.update_tab_title(tab_id, "Ana Başlık Sonra");
        browser.profile.flush().unwrap();
        let after_title = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(after_title.data.bookmarks.len(), 1);
        assert_eq!(after_title.data.bookmarks[0].url, "https://main-bm.example/");
        assert_eq!(after_title.data.session_tabs[0].title, "Ana Başlık Sonra");

        // Aynı senaryoyu persist_session ile de doğrula.
        let _ = std::fs::remove_file(&g.path);
        std::fs::create_dir_all(&g.path).unwrap();
        let mut staged2 = browser.profile.clone();
        staged2.data.bookmarks.push(Bookmark {
            id: 3,
            title: "Zehirli Staged 2".to_string(),
            url: "https://poison-2.example/".to_string(),
            folder: String::new(),
            created_at: 3,
        });
        assert!(staged2.save().is_err());
        drop(staged2);

        std::fs::remove_dir_all(&g.path).unwrap();
        browser.persist_session();
        browser.profile.flush().unwrap();
        let final_store = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(final_store.data.bookmarks.len(), 1);
        assert_eq!(final_store.data.bookmarks[0].url, "https://main-bm.example/");
        assert!(final_store.last_write_error().is_none());
    }

    #[test]
    fn sync_preview_and_apply_use_hashset_newest_10k_and_invalidate_search_caches() {
        use crate::command_palette::{PaletteCache, PALETTE_MAX_ITEMS};
        use crate::omnibox::{OmniboxCache, OMNIBOX_MAX_ITEMS};

        let g = TempProfileGuard::new("sync_10k_hashset");
        let mut browser = g.browser();
        let mut omni = OmniboxCache::new();
        let mut pal = PaletteCache::new();

        // Hedef: sırasız 10.000 geçmiş kaydı (visited_at 1000..11000).
        // En eski 5 kayıt çıkarılacak; sınırda eşit visited_at=1005 kaydı korunacak.
        let mut target_history: Vec<HistoryEntry> = (0..MAX_HISTORY_ENTRIES)
            .map(|i| HistoryEntry {
                title: format!("Hedef Kayıt {i}"),
                url: format!("https://target-{i}.example/"),
                visited_at: 1_000 + i as u64,
            })
            .collect();
        target_history.reverse();
        browser.profile.data.history = HistoryBuffer::from(target_history);
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Mevcut Yer İmi".to_string(),
            url: "https://existing-bm.example/".to_string(),
            folder: String::new(),
            created_at: 1,
        });
        browser.bump_history_rev();
        browser.bump_bookmarks_rev();

        // Arama önbelleklerini ısıt ve çıkarılacak kaydın şu an eşleştiğini doğrula.
        assert!(omni
            .suggest_for_browser("target-0.example", &browser, OMNIBOX_MAX_ITEMS)
            .iter()
            .any(|s| s.url == "https://target-0.example/"));
        assert!(pal
            .filter_for_browser("target-0.example", &browser, PALETTE_MAX_ITEMS)
            .iter()
            .any(|i| i.badge == "Geçmiş"));

        // Kaynak: geçersiz URL, hedefle ve kaynak-içi yinelenenler, 4 eski kayıt,
        // eşit visited_at (1006) sınır kaydı, 5 daha yeni kayıt + aynı URL farklı visited_at (sırasız).
        let mut source = ProfileData::default();
        source.bookmarks.push(Bookmark {
            id: 1,
            title: "Dup Mevcut".to_string(),
            url: "https://existing-bm.example/".to_string(),
            folder: String::new(),
            created_at: 2,
        });
        source.bookmarks.push(Bookmark {
            id: 2,
            title: "Yeni BM".to_string(),
            url: "https://new-bm.example/".to_string(),
            folder: String::new(),
            created_at: 3,
        });
        source.bookmarks.push(Bookmark {
            id: 3,
            title: "Dup Yeni BM".to_string(),
            url: "https://new-bm.example/".to_string(),
            folder: String::new(),
            created_at: 4,
        });
        source.bookmarks.push(Bookmark {
            id: 4,
            title: "Geçersiz".to_string(),
            url: "javascript:alert(1)".to_string(),
            folder: String::new(),
            created_at: 5,
        });
        source.history = HistoryBuffer::from(vec![
            // En yeni 5 kayıt (sırasız) -> eklenmeli (5)
            HistoryEntry { title: "Yeni 3".to_string(), url: "https://new-3.example/".to_string(), visited_at: 20_003 },
            HistoryEntry { title: "Yeni 0".to_string(), url: "https://new-0.example/".to_string(), visited_at: 20_000 },
            // Kaynak içi yineleme -> atlanmalı (1)
            HistoryEntry { title: "Yeni 0 Dup".to_string(), url: "https://new-0.example/".to_string(), visited_at: 20_000 },
            // Hedefle aynı URL + aynı visited_at -> atlanmalı (1)
            HistoryEntry { title: "Target Dup".to_string(), url: "https://target-500.example/".to_string(), visited_at: 1_500 },
            // Aynı URL ama FARKLI visited_at (daha yeni) -> eklenmeli (1); toplam 6 yeni,
            // en eski 6 kayıt (target-0..=5) çıkarılacak.
            HistoryEntry { title: "Target 500 Tekrar".to_string(), url: "https://target-500.example/".to_string(), visited_at: 20_010 },
            // Geçersiz URL -> atlanmalı (1)
            HistoryEntry { title: "Bad".to_string(), url: "about:blank".to_string(), visited_at: 30_000 },
            // Eski 4 kayıt (10k sınırı nedeniyle elenmeli) -> atlanmalı (4)
            HistoryEntry { title: "Eski 1".to_string(), url: "https://old-1.example/".to_string(), visited_at: 10 },
            HistoryEntry { title: "Eski 2".to_string(), url: "https://old-2.example/".to_string(), visited_at: 20 },
            HistoryEntry { title: "Eski 3".to_string(), url: "https://old-3.example/".to_string(), visited_at: 30 },
            HistoryEntry { title: "Eski 4".to_string(), url: "https://old-4.example/".to_string(), visited_at: 40 },
            // Sınırda eşit visited_at=1006 (target-6 ile aynı) -> hedef deterministik korunur, bu atlanır (1)
            HistoryEntry { title: "Tie Source".to_string(), url: "https://tie-source.example/".to_string(), visited_at: 1_006 },
            HistoryEntry { title: "Yeni 4".to_string(), url: "https://new-4.example/".to_string(), visited_at: 20_004 },
            HistoryEntry { title: "Yeni 1".to_string(), url: "https://new-1.example/".to_string(), visited_at: 20_001 },
            HistoryEntry { title: "Yeni 2".to_string(), url: "https://new-2.example/".to_string(), visited_at: 20_002 },
        ]);
        // Toplam kaynak: 4 bm + 14 hist = 18.
        // Eklenen: 1 bm + 6 hist = 7. Atlanan: 18 - 7 = 11.
        let summary = browser.snapshot_summary(&source);
        assert_eq!(
            summary,
            "7 yer imi ve geçmiş kaydı, 0 sekme eklenebilir. 11 kayıt atlanacak."
        );

        let brev_before = browser.bookmarks_revision();
        let hrev_before = browser.history_revision();
        let applied = browser.apply_snapshot(source, false).unwrap();
        assert_eq!(applied, "7 yer imi ve geçmiş kaydı, 0 sekme eklendi.");
        assert_eq!(browser.bookmarks_revision(), brev_before.wrapping_add(1));
        assert_eq!(browser.history_revision(), hrev_before.wrapping_add(1));
        assert_eq!(browser.profile.data.bookmarks.len(), 2);
        assert_eq!(browser.profile.data.history.len(), MAX_HISTORY_ENTRIES);

        // Kronolojik artan sıra: en eski önde (target-6, ts=1006), en yeni sonda (target-500 tekrar, ts=20010).
        assert_eq!(browser.profile.data.history.first().unwrap().url, "https://target-6.example/");
        assert_eq!(browser.profile.data.history.first().unwrap().visited_at, 1_006);
        assert_eq!(browser.profile.data.history.last().unwrap().url, "https://target-500.example/");
        assert_eq!(browser.profile.data.history.last().unwrap().visited_at, 20_010);
        assert!(browser
            .profile
            .data
            .history
            .windows(2)
            .all(|w| w[0].visited_at <= w[1].visited_at));
        assert!(!browser
            .profile
            .data
            .history
            .iter()
            .any(|h| h.url == "https://tie-source.example/" || h.url == "https://old-1.example/"));

        // İkinci kez aynı 10k -> 10k yedeğinde eşit visited_at=1006 için yalnız hedef kayıtlar korunur,
        // yalnızca yeni bookmark olmadığı ve yeni history olmadığı için revizyonlar değişmez.
        let mut tie_only = ProfileData::default();
        tie_only.history.push(HistoryEntry {
            title: "Tie Again".to_string(),
            url: "https://tie-again.example/".to_string(),
            visited_at: 1_006,
        });
        assert_eq!(
            browser.snapshot_summary(&tie_only),
            "0 yer imi ve geçmiş kaydı, 0 sekme eklenebilir. 1 kayıt atlanacak."
        );
        let brev_same = browser.bookmarks_revision();
        let hrev_same = browser.history_revision();
        assert_eq!(
            browser.apply_snapshot(tie_only, false).unwrap(),
            "0 yer imi ve geçmiş kaydı, 0 sekme eklendi."
        );
        assert_eq!(browser.bookmarks_revision(), brev_same);
        assert_eq!(browser.history_revision(), hrev_same);

        // Tam 10k -> 10k (yer imi eklemeden!) değişikliği bookmarks_rev artırmadan history_rev artırır
        // ve OmniboxCache + PaletteCache üzerinde eski çıkarılan kaydı düşürüp yeniyi eşler.
        let mut replace_one = ProfileData::default();
        replace_one.history.push(HistoryEntry {
            title: "En Yeni Yer Değiştiren".to_string(),
            url: "https://replace-10k.example/".to_string(),
            visited_at: 25_000,
        });
        assert_eq!(
            browser.snapshot_summary(&replace_one),
            "1 yer imi ve geçmiş kaydı, 0 sekme eklenebilir. 0 kayıt atlanacak."
        );
        let brev_r = browser.bookmarks_revision();
        let hrev_r = browser.history_revision();
        assert_eq!(
            browser.apply_snapshot(replace_one, false).unwrap(),
            "1 yer imi ve geçmiş kaydı, 0 sekme eklendi."
        );
        assert_eq!(browser.bookmarks_revision(), brev_r);
        assert_eq!(browser.history_revision(), hrev_r.wrapping_add(1));
        assert_eq!(browser.profile.data.history.len(), MAX_HISTORY_ENTRIES);

        // Çıkarılan kayıtlar (target-0 ve target-6) artık eşleşmemeli; yeni kayıtlar eşleşmeli.
        assert!(omni.suggest_for_browser("target-0.example", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert!(omni.suggest_for_browser("target-6.example", &browser, OMNIBOX_MAX_ITEMS).is_empty());
        assert!(omni
            .suggest_for_browser("replace-10k.example", &browser, OMNIBOX_MAX_ITEMS)
            .iter()
            .any(|s| s.url == "https://replace-10k.example/"));
        assert!(pal.filter_for_browser("target-0.example", &browser, PALETTE_MAX_ITEMS).is_empty());
        assert!(pal.filter_for_browser("target-6.example", &browser, PALETTE_MAX_ITEMS).is_empty());
        assert!(pal
            .filter_for_browser("replace-10k.example", &browser, PALETTE_MAX_ITEMS)
            .iter()
            .any(|i| i.badge == "Geçmiş"));

        // merge_library yardımcısının doğrudan çağrısında da yinelenenler elenir.
        let mut t = ProfileData::default();
        let mut s = ProfileData::default();
        s.bookmarks.push(Bookmark { id: 1, title: "A".into(), url: "https://a.example/".into(), folder: String::new(), created_at: 1 });
        s.bookmarks.push(Bookmark { id: 2, title: "A2".into(), url: "https://a.example/".into(), folder: String::new(), created_at: 2 });
        s.history.push(HistoryEntry { title: "H".into(), url: "https://h.example/".into(), visited_at: 10 });
        s.history.push(HistoryEntry { title: "Hdup".into(), url: "https://h.example/".into(), visited_at: 10 });
        s.history.push(HistoryEntry { title: "Hdiff".into(), url: "https://h.example/".into(), visited_at: 11 });
        assert_eq!(Browser::merge_library(&mut t, &s), 3);
        assert_eq!(t.bookmarks.len(), 1);
        assert_eq!(t.history.len(), 2);
    }

    #[test]
    fn public_persist_session_writes_same_length_direct_edit_without_flush_or_drop() {
        let g = TempProfileGuard::new("public_persist_no_flush");
        let mut browser = g.browser();
        assert!(!browser.ui_managed_fast_persist);
        browser.new_tab("https://public.example/");
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Eski".to_string(),
            url: "https://bm.example/".to_string(),
            folder: String::new(),
            created_at: 1,
        });
        browser.persist_session();
        browser.profile.flush().unwrap();

        // Eşit uzunlukta doğrudan düzenleme sonrası YALNIZ public persist_session() çağrılır.
        browser.profile.data.bookmarks[0].title = "Yeni".to_string();
        browser.persist_session();
        assert!(!browser.profile.writer_state().cache.lock().unwrap().unverified_fast_save);

        let expected = serde_json::to_string_pretty(&browser.profile.data).unwrap();
        let started = std::time::Instant::now();
        let mut matched = false;
        while started.elapsed() < std::time::Duration::from_secs(5) {
            if std::fs::read_to_string(&g.path).ok().as_deref() == Some(expected.as_str()) {
                matched = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            matched,
            "public persist_session() flush/drop olmadan eşit uzunlukta değişikliği diske yazmalı"
        );
    }

    #[test]
    fn sync_save_overrides_pending_deferred_title_without_stale_overwrite() {
        let g = TempProfileGuard::new("save_overrides_deferred");
        let mut browser = g.browser();
        let tab_id = browser.new_tab("https://prio.example/");
        browser.persist_session();
        browser.profile.flush().unwrap();

        // Uzun debounce'lu ertelenmiş başlık kuyruğa alınır.
        browser.update_tab_title(tab_id, "Eski Ertelenmiş Başlık");
        // Ardından senkron save() hem yeni veri hem güncel başlık yazar; eski ertelenmiş iş ezilmelidir.
        browser.profile.data.bookmarks.push(Bookmark {
            id: 1,
            title: "Senkron BM".to_string(),
            url: "https://sync-bm.example/".to_string(),
            folder: String::new(),
            created_at: 42,
        });
        browser.tab_mut(tab_id).unwrap().title = "Güncel Senkron Başlık".to_string();
        browser.profile.data.session_tabs[0].title = "Güncel Senkron Başlık".to_string();
        browser.profile.save().unwrap();

        assert_eq!(browser.profile.writer_state().writer.pending_counts(), (0, 0, 0));
        let disk_now = std::fs::read_to_string(&g.path).unwrap();
        assert_eq!(disk_now, serde_json::to_string_pretty(&browser.profile.data).unwrap());
        assert!(disk_now.contains("Güncel Senkron Başlık"));
        assert!(!disk_now.contains("Eski Ertelenmiş Başlık"));

        // Ek flush() ve drop() sonrası da eski ertelenmiş başlık geri dönmemeli.
        browser.profile.flush().unwrap();
        drop(browser);
        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.bookmarks.len(), 1);
        assert_eq!(reloaded.data.bookmarks[0].url, "https://sync-bm.example/");
        assert_eq!(reloaded.data.session_tabs[0].title, "Güncel Senkron Başlık");
    }

    #[test]
    fn sync_merge_unordered_10k_noop_preserves_order_and_newer_sorts_chronologically() {
        let g = TempProfileGuard::new("sync_unordered_10k_noop");
        let mut browser = g.browser();
        let original_history: Vec<HistoryEntry> = (0..MAX_HISTORY_ENTRIES)
            .rev()
            .map(|i| HistoryEntry {
                title: format!("Hedef {i}"),
                url: format!("https://u-{i}.example/"),
                visited_at: 1_000 + i as u64,
            })
            .collect();
        browser.profile.data.history = HistoryBuffer::from(original_history.clone());
        browser.bump_history_rev();

        // 0 ekleme / 0 çıkarma: yalnızca daha eski ve eşit sınır kayıtları gelir.
        let mut older_source = ProfileData::default();
        older_source.history = HistoryBuffer::from(vec![
            HistoryEntry { title: "Eski A".into(), url: "https://old-a.example/".into(), visited_at: 10 },
            HistoryEntry { title: "Eski B".into(), url: "https://old-b.example/".into(), visited_at: 20 },
            HistoryEntry { title: "Sınır Eşit".into(), url: "https://tie.example/".into(), visited_at: 1_000 },
        ]);
        assert_eq!(
            browser.snapshot_summary(&older_source),
            "0 yer imi ve geçmiş kaydı, 0 sekme eklenebilir. 3 kayıt atlanacak."
        );
        let hrev0 = browser.history_revision();
        assert_eq!(
            browser.apply_snapshot(older_source, false).unwrap(),
            "0 yer imi ve geçmiş kaydı, 0 sekme eklendi."
        );
        assert_eq!(browser.history_revision(), hrev0);
        assert_eq!(browser.profile.data.history, original_history);

        // Daha yeni sırasız kayıtlar geldiğinde en yeni 10k kronolojik artan sırada korunur.
        let mut newer_source = ProfileData::default();
        newer_source.history = HistoryBuffer::from(vec![
            HistoryEntry { title: "Eski C".into(), url: "https://old-c.example/".into(), visited_at: 50 },
            HistoryEntry { title: "Yeni 5".into(), url: "https://n-5.example/".into(), visited_at: 20_005 },
            HistoryEntry { title: "Yeni 1".into(), url: "https://n-1.example/".into(), visited_at: 20_001 },
            HistoryEntry { title: "Yeni 3".into(), url: "https://n-3.example/".into(), visited_at: 20_003 },
        ]);
        assert_eq!(
            browser.snapshot_summary(&newer_source),
            "3 yer imi ve geçmiş kaydı, 0 sekme eklenebilir. 1 kayıt atlanacak."
        );
        assert_eq!(
            browser.apply_snapshot(newer_source, false).unwrap(),
            "3 yer imi ve geçmiş kaydı, 0 sekme eklendi."
        );
        assert_eq!(browser.history_revision(), hrev0.wrapping_add(1));
        assert_eq!(browser.profile.data.history.len(), MAX_HISTORY_ENTRIES);
        assert!(browser
            .profile
            .data
            .history
            .windows(2)
            .all(|w| w[0].visited_at <= w[1].visited_at));
        assert_eq!(browser.profile.data.history.first().unwrap().url, "https://u-3.example/");
        assert_eq!(browser.profile.data.history.last().unwrap().url, "https://n-5.example/");
    }

    #[test]
    fn empty_and_whitespace_load_callbacks_preserve_tab_globals_and_history() {
        let g = TempProfileGuard::new("empty_load_callbacks");
        let mut browser = g.browser();
        let https_url = "https://active.example/page";
        let data_url = "data:text/html,<title>Data</title><p>ok</p>";
        let next_url = "https://next.example/article";

        let https_id = browser.new_tab(https_url);
        let data_id = browser.new_tab(data_url);
        browser.finish_tab_load(https_id, https_url);
        browser.finish_tab_load(data_id, data_url);
        browser.tab_mut(https_id).unwrap().audible = true;
        browser.tab_mut(data_id).unwrap().audible = true;

        let history_before = browser.profile.data.history.clone();
        let https_history_before = browser.tab(https_id).unwrap().history.clone();
        let data_history_before = browser.tab(data_id).unwrap().history.clone();
        assert_eq!(browser.profile.data.session_tabs.len(), 2);

        // Aktif sekme https, arka plan sekme data:text/html iken; sonra tersi.
        for (active_id, active_url, bg_id, bg_url, active_idx, bg_idx, active_hist, bg_hist) in [
            (
                https_id,
                https_url,
                data_id,
                data_url,
                0usize,
                1usize,
                &https_history_before,
                &data_history_before,
            ),
            (
                data_id,
                data_url,
                https_id,
                https_url,
                1usize,
                0usize,
                &data_history_before,
                &https_history_before,
            ),
        ] {
            browser.switch_to_tab_id(active_id);
            for bad_url in ["", "   \t\n"] {
                browser.mark_tab_loading(active_id, bad_url);
                let active_tab = browser.tab(active_id).unwrap();
                assert!(active_tab.loading);
                assert_eq!(active_tab.url, active_url);
                assert_eq!(&active_tab.history, active_hist);
                assert_eq!(active_tab.history[active_tab.history_pos], active_url);
                assert!(active_tab.audible);
                assert_eq!(browser.current_url, active_url);
                assert_eq!(browser.url_bar_text, active_url);
                assert!(browser.loading);
                assert_eq!(browser.status_message, format!("{} yükleniyor...", active_url));
                assert_eq!(browser.profile.data.session_tabs[active_idx].url, active_url);
                assert_eq!(browser.profile.data.history, history_before);

                browser.mark_tab_loading(bg_id, bad_url);
                let bg_tab = browser.tab(bg_id).unwrap();
                assert!(bg_tab.loading);
                assert_eq!(bg_tab.url, bg_url);
                assert_eq!(&bg_tab.history, bg_hist);
                assert_eq!(bg_tab.history[bg_tab.history_pos], bg_url);
                assert!(bg_tab.audible);
                assert_eq!(browser.current_url, active_url);
                assert_eq!(browser.url_bar_text, active_url);
                assert_eq!(browser.profile.data.session_tabs[bg_idx].url, bg_url);
                assert_eq!(browser.profile.data.history, history_before);
            }

            for bad_url in ["", "  "] {
                browser.finish_tab_load(active_id, bad_url);
                let active_tab = browser.tab(active_id).unwrap();
                assert!(!active_tab.loading);
                assert_eq!(active_tab.url, active_url);
                assert_eq!(&active_tab.history, active_hist);
                assert_eq!(active_tab.history[active_tab.history_pos], active_url);
                assert!(active_tab.audible);
                assert_eq!(browser.current_url, active_url);
                assert_eq!(browser.url_bar_text, active_url);
                assert!(!browser.loading);
                assert_eq!(browser.status_message, "Hazır");
                assert_eq!(browser.profile.data.session_tabs[active_idx].url, active_url);
                assert_eq!(browser.profile.data.history, history_before);

                browser.finish_tab_load(bg_id, bad_url);
                let bg_tab = browser.tab(bg_id).unwrap();
                assert!(!bg_tab.loading);
                assert_eq!(bg_tab.url, bg_url);
                assert_eq!(&bg_tab.history, bg_hist);
                assert_eq!(bg_tab.history[bg_tab.history_pos], bg_url);
                assert!(bg_tab.audible);
                assert_eq!(browser.current_url, active_url);
                assert_eq!(browser.url_bar_text, active_url);
                assert_eq!(browser.profile.data.session_tabs[bg_idx].url, bg_url);
                assert_eq!(browser.profile.data.history, history_before);
            }
        }

        // Geçerli URL geldiğinde normal güncelleme ve kalıcılık sürer.
        browser.switch_to_tab_id(https_id);
        browser.mark_tab_loading(https_id, next_url);
        let tab = browser.tab(https_id).unwrap();
        assert_eq!(tab.url, next_url);
        assert_eq!(tab.history_pos, 1);
        assert_eq!(tab.history[1], next_url);
        assert!(!tab.audible);
        assert_eq!(browser.current_url, next_url);
        assert_eq!(browser.url_bar_text, next_url);
        assert_eq!(browser.status_message, format!("{} yükleniyor...", next_url));

        browser.finish_tab_load(https_id, next_url);
        assert_eq!(browser.current_url, next_url);
        assert_eq!(browser.url_bar_text, next_url);
        assert_eq!(browser.status_message, "Hazır");
        assert_eq!(browser.profile.data.session_tabs[0].url, next_url);
        assert_eq!(browser.profile.data.session_tabs[1].url, data_url);
        assert_eq!(browser.profile.data.history.last().unwrap().url, next_url);
        browser.profile.flush().unwrap();

        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.session_tabs[0].url, next_url);
        assert_eq!(reloaded.data.session_tabs[1].url, data_url);
        assert_eq!(reloaded.data.history.last().unwrap().url, next_url);

        // Mevcut URL de boşsa bozuk " yükleniyor..." yerine "Yükleniyor..." üretilir.
        browser.tab_mut(https_id).unwrap().url.clear();
        browser.current_url.clear();
        browser.mark_tab_loading(https_id, "   ");
        assert_eq!(browser.status_message, "Yükleniyor...");
    }

    #[test]
    fn restore_session_recovers_empty_url_from_history_pos() {
        let g = TempProfileGuard::new("restore_empty_url");
        let mut browser = g.browser();
        let mut recovered = test_tab(1, "");
        recovered.history = vec![
            "https://old.example".to_string(),
            "https://recovered.example".to_string(),
        ];
        recovered.history_pos = 1;

        let mut profile_save = test_tab(2, "   \t");
        profile_save.history = vec!["about:profile-save".to_string()];
        profile_save.history_pos = 0;

        let mut blank_history = test_tab(3, "");
        blank_history.history = vec!["   ".to_string()];
        blank_history.history_pos = 0;

        browser.profile.data.settings.restore_session = true;
        browser.profile.data.session_tabs = vec![recovered, profile_save, blank_history];
        browser.profile.data.active_tab = 0;

        browser.restore_session_or_welcome(None);
        assert_eq!(browser.tabs.len(), 2);
        assert_eq!(browser.tabs[0].url, "https://recovered.example");
        assert_eq!(browser.current_url, "https://recovered.example");
        assert_eq!(browser.url_bar_text, "https://recovered.example");
        assert_eq!(browser.tabs[1].url, "");
    }

    #[test]
    fn session_plus_deferred_title_writes_once() {
        use std::sync::{mpsc, Mutex};
        struct Detach;
        impl Drop for Detach {
            fn drop(&mut self) {
                crate::flush_bench::attach(None);
            }
        }
        let probe = Arc::new(Mutex::new(crate::flush_bench::Sample::default()));
        crate::flush_bench::attach(Some(Arc::clone(&probe)));
        let _detach = Detach;
        let g = TempProfileGuard::new("coalesce_session_title");
        let mut browser = g.browser();
        browser.enable_ui_managed_fast_persist();
        let tab_id = browser.new_tab("https://coalesce.example/");
        browser.persist_session_ui();
        browser.profile.flush().unwrap();
        let (in_tx, in_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        browser
            .profile
            .writer_state()
            .writer
            .enqueue_serialize(move || {
                let _ = in_tx.send(());
                go_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                Err("gate".to_string())
            })
            .unwrap();
        in_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        *probe.lock().unwrap() = crate::flush_bench::Sample::default();
        browser.persist_session_ui();
        browser.update_tab_title(tab_id, "Birleşik Başlık");
        assert_eq!(browser.profile.writer_state().writer.pending_counts(), (1, 0, 0));
        go_tx.send(()).unwrap();
        browser.profile.flush().unwrap();
        assert_eq!(probe.lock().unwrap().writes, 1);
        assert_eq!(
            std::fs::read(&g.path).unwrap(),
            serde_json::to_vec_pretty(&browser.profile.data).unwrap()
        );
        assert_eq!(browser.profile.last_write_error(), None);
    }

    #[test]
    #[ignore = "local interactive profile timing"]
    fn benchmark_interactive_profile_saves() {
        let sync = TempProfileGuard::new("sync_bench");
        let ui = TempProfileGuard::new("ui_bench");
        crate::flush_bench::interactive(sync.browser(), ui.browser());
    }

    fn import_and_download_dirs(g: &TempProfileGuard) -> (PathBuf, PathBuf) {
        let prof_dir = g.dir.join("chrome-prof");
        std::fs::create_dir_all(&prof_dir).unwrap();
        let db_path = prof_dir.join("History");
        let conn = rusqlite::Connection::open(&db_path).expect("sqlite create");
        conn.execute_batch(
            "CREATE TABLE urls (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url LONGVARCHAR,
                title LONGVARCHAR,
                visit_count INTEGER DEFAULT 0 NOT NULL,
                typed_count INTEGER DEFAULT 0 NOT NULL,
                last_visit_time INTEGER NOT NULL,
                hidden INTEGER DEFAULT 0 NOT NULL
            );",
        )
        .unwrap();
        const CHROME_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;
        let chrome_micros =
            (now_secs().saturating_sub(100) as i64 + CHROME_EPOCH_OFFSET_SECS) * 1_000_000;
        conn.execute(
            "INSERT INTO urls (url, title, visit_count, typed_count, last_visit_time, hidden) VALUES (?1, ?2, 1, 0, ?3, 0)",
            rusqlite::params!["https://ui-hist.example/", "UI Hist", chrome_micros],
        )
        .unwrap();
        drop(conn);

        let dl_dir = g.dir.join("downloads");
        std::fs::create_dir_all(&dl_dir).unwrap();
        (prof_dir, dl_dir)
    }

    fn pause_writer(browser: &Browser) -> std::sync::mpsc::Sender<()> {
        use std::sync::mpsc;
        let (in_tx, in_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        browser
            .profile
            .writer_state()
            .writer
            .enqueue_serialize(move || {
                let _ = in_tx.send(());
                go_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                Err("gate".to_string())
            })
            .unwrap();
        in_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        go_tx
    }

    #[test]
    fn ui_managed_ordinary_changes_defer_and_preserve_mixed_session_and_title() {
        let g = TempProfileGuard::new("ui_ordinary_defer");
        let (prof_dir, dl_dir) = import_and_download_dirs(&g);
        let mut browser = g.browser();
        browser.enable_ui_managed_fast_persist();
        let tab_id = browser.new_tab("https://ui-ordinary.example/");
        browser.persist_session_ui();
        browser.profile.flush().unwrap();

        let go_tx = pause_writer(&browser);
        browser.persist_session_ui();
        browser.update_tab_title(tab_id, "İlk Başlık");
        browser.set_home_url("https://home.example/").unwrap();
        browser.set_download_dir(Some(dl_dir)).unwrap();
        browser.set_default_search_engine("bing");
        assert_eq!(
            browser.add_imported_bookmarks_with_stats(vec![(
                "BM".to_string(),
                "https://bm.example/".to_string(),
            )]),
            (1, 0)
        );
        let report = browser
            .import_chrome_history_report_from_profile(&prof_dir)
            .unwrap();
        assert_eq!(report.added, 1);
        assert_eq!(
            browser.profile.writer_state().writer.pending_counts(),
            (1, 0, 0)
        );
        assert!(
            !browser
                .profile
                .writer_state()
                .cache
                .lock()
                .unwrap()
                .unverified_fast_save
        );

        let _ = browser.handle_performance_action("about:perf-hw-lowend");
        assert_eq!(
            browser.profile.writer_state().writer.pending_counts(),
            (1, 0, 0)
        );

        go_tx.send(()).unwrap();
        browser.profile.flush().unwrap();
        assert_eq!(
            std::fs::read(&g.path).unwrap(),
            serde_json::to_vec_pretty(&browser.profile.data).unwrap()
        );
        assert_eq!(browser.profile.last_write_error(), None);

        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.settings.home_url, "https://home.example/");
        assert!(reloaded.data.settings.download_dir.is_some());
        assert_eq!(
            reloaded.data.settings.default_search_url,
            "https://www.bing.com/search?q={query}"
        );
        assert_eq!(
            reloaded.data.settings.hw_accel_profile,
            crate::hw_accel::HwAccelProfile::LowEnd15Yr
        );
        assert_eq!(reloaded.data.bookmarks.len(), 1);
        assert_eq!(reloaded.data.bookmarks[0].url, "https://bm.example/");
        assert_eq!(reloaded.data.history.len(), 1);
        assert_eq!(reloaded.data.history[0].url, "https://ui-hist.example/");
        assert_eq!(reloaded.data.session_tabs[0].url, "about:performance");

        // İkinci faz: set_download_dir(None) tam anlık görüntü kuyruğa alır;
        // ardından gelen ertelenmiş başlık değişikliği yeni ayarlarla birlikte korunur.
        let go_tx2 = pause_writer(&browser);
        browser.set_download_dir(None).unwrap();
        assert_eq!(
            browser.profile.writer_state().writer.pending_counts(),
            (1, 0, 0)
        );
        assert!(
            !browser
                .profile
                .writer_state()
                .cache
                .lock()
                .unwrap()
                .unverified_fast_save
        );
        browser.update_tab_title(tab_id, "Son Başlık");
        assert_eq!(
            browser.profile.writer_state().writer.pending_counts(),
            (1, 1, 0)
        );

        go_tx2.send(()).unwrap();
        browser.profile.flush().unwrap();
        assert_eq!(
            std::fs::read(&g.path).unwrap(),
            serde_json::to_vec_pretty(&browser.profile.data).unwrap()
        );
        assert_eq!(browser.profile.last_write_error(), None);

        let reloaded2 = ProfileStore::load_from_path(g.path.clone());
        assert!(reloaded2.data.settings.download_dir.is_none());
        assert_eq!(reloaded2.data.settings.home_url, "https://home.example/");
        assert_eq!(
            reloaded2.data.settings.default_search_url,
            "https://www.bing.com/search?q={query}"
        );
        assert_eq!(reloaded2.data.bookmarks.len(), 1);
        assert_eq!(reloaded2.data.history.len(), 1);
        assert_eq!(reloaded2.data.session_tabs[0].title, "Son Başlık");
    }

    #[test]
    fn non_ui_ordinary_changes_write_immediately_to_disk() {
        let g = TempProfileGuard::new("non_ui_ordinary_sync");
        let (prof_dir, dl_dir) = import_and_download_dirs(&g);
        let mut browser = g.browser();
        assert!(!browser.ui_managed_fast_persist);
        let _ = browser.new_tab("https://sync-ordinary.example/");
        let assert_saved = |browser: &Browser| {
            assert_eq!(
                browser.profile.writer_state().writer.pending_counts(),
                (0, 0, 0)
            );
            assert_eq!(
                std::fs::read(&g.path).unwrap(),
                serde_json::to_vec_pretty(&browser.profile.data).unwrap()
            );
        };

        browser.set_home_url("https://sync-home.example/").unwrap();
        assert_saved(&browser);

        browser.set_download_dir(Some(dl_dir)).unwrap();
        assert_saved(&browser);

        browser.set_download_dir(None).unwrap();
        assert_saved(&browser);

        browser.set_default_search_engine("duckduckgo");
        assert_saved(&browser);

        assert_eq!(
            browser.add_imported_bookmarks_with_stats(vec![(
                "Sync BM".to_string(),
                "https://sync-bm.example/".to_string(),
            )]),
            (1, 0)
        );
        assert_saved(&browser);

        let report = browser
            .import_chrome_history_report_from_profile(&prof_dir)
            .unwrap();
        assert_eq!(report.added, 1);
        assert_saved(&browser);

        let before_saver = browser.profile.data.settings.memory_saver_enabled;
        let _ = browser.handle_performance_action("about:perf-memory-saver-toggle");
        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.settings.memory_saver_enabled, !before_saver);
        assert_eq!(reloaded.data.settings.home_url, "https://sync-home.example/");
        assert!(reloaded.data.settings.download_dir.is_none());
        assert_eq!(
            reloaded.data.settings.default_search_url,
            "https://duckduckgo.com/?q={query}"
        );
        assert_eq!(reloaded.data.bookmarks.len(), 1);
        assert_eq!(reloaded.data.history.len(), 1);
    }

    #[test]
    fn history_full_refresh_must_not_replay_an_already_saved_rollover() {
        let entry = |i: u64| HistoryEntry {
            title: i.to_string(),
            url: format!("https://history.example/{i}"),
            visited_at: i,
        };
        let mut cache = TrackedHistory::default();
        let before = [entry(1), entry(2)];
        let after = [entry(2), entry(3)];
        for verify in [false, true] {
            let mut skipped = false;
            refresh_tracked_history_fast(&mut cache, &before, 1, None, &mut skipped);
            if verify {
                assert!(verify_tracked_history(&mut cache, &after));
            } else {
                refresh_tracked_history_full(&mut cache, &after, true);
            }
            let next = refresh_tracked_history_fast(
                &mut cache, &after, 2, Some((2, 1)), &mut skipped,
            );
            assert!(next.eq_slice(&after));
        }
    }

    #[test]
    fn history_snapshot_fast_append_fallback_and_flush_reload() {
        use super::history::HISTORY_CHUNK_SIZE;

        let g = TempProfileGuard::new("history_chunk_snapshot");
        let mut browser = g.browser();
        let tab_id = browser.new_tab("https://start.example/");
        browser.profile.data.history = (0..MAX_HISTORY_ENTRIES)
            .map(|i| HistoryEntry {
                title: format!("H {i}"),
                url: format!("https://h-{i}.example/"),
                visited_at: 1_000 + i as u64,
            })
            .collect();
        browser.enable_ui_managed_fast_persist();
        browser.persist_session_ui();

        let expected_chunks = MAX_HISTORY_ENTRIES.div_ceil(HISTORY_CHUNK_SIZE);
        let s0 = browser
            .profile
            .writer_state()
            .cache
            .lock()
            .unwrap()
            .history
            .snapshot
            .clone();
        let s0_json = serde_json::to_string(&s0).unwrap();
        assert_eq!(s0.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(s0.chunk_count(), expected_chunks);
        assert_eq!(s0.first_offset(), 0);

        // Single rolling append shares unchanged chunks, advances first_offset, keeps s0 immutable.
        browser.push_history_entry_for_tab(
            tab_id,
            "Roll 1".to_string(),
            "https://roll-1.example/".to_string(),
        );
        browser.persist_session_ui();
        let (s1, unverified) = {
            let cache = browser.profile.writer_state().cache.lock().unwrap();
            (cache.history.snapshot.clone(), cache.unverified_fast_save)
        };
        assert!(unverified);
        assert_eq!(browser.profile.data.history.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(s1.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(s1.chunk_count(), expected_chunks);
        assert_eq!(s1.first_offset(), 1);
        assert!(s0.chunk_ptr_eq(0, &s1, 0));
        assert!(s0.chunk_ptr_eq(1, &s1, 1));
        assert!(!s0.chunk_ptr_eq(expected_chunks - 1, &s1, expected_chunks - 1));
        assert_eq!(serde_json::to_string(&s0).unwrap(), s0_json);

        // Non-append revision bump triggers full fallback.
        browser.profile.data.history[0].title = "Stale Fallback".to_string();
        browser.bump_history_rev();
        browser.persist_session_ui();
        let s2 = browser
            .profile
            .writer_state()
            .cache
            .lock()
            .unwrap()
            .history
            .snapshot
            .clone();
        assert!(!s1.chunks_ptr_eq(&s2));
        assert_eq!(s2.first_offset(), 0);
        assert_eq!(s2.iter().next().unwrap().title, "Stale Fallback");

        // Two appends before persist (stale previous revision) trigger full fallback.
        browser.push_history_entry_for_tab(
            tab_id,
            "Roll A".to_string(),
            "https://roll-a.example/".to_string(),
        );
        browser.push_history_entry_for_tab(
            tab_id,
            "Roll B".to_string(),
            "https://roll-b.example/".to_string(),
        );
        browser.persist_session_ui();
        let s3 = browser
            .profile
            .writer_state()
            .cache
            .lock()
            .unwrap()
            .history
            .snapshot
            .clone();
        assert!(!s2.chunks_ptr_eq(&s3));
        assert_eq!(s3.first_offset(), 0);
        assert_eq!(s3.iter().last().unwrap().url, "https://roll-b.example/");

        // Profile switch (cloned store with distinct store_id) and direct unverified edit on flush.
        let staged = browser.profile.clone();
        staged.save().unwrap();
        drop(staged);
        browser.persist_session_ui();
        assert_eq!(
            browser.profile.writer_state().cache.lock().unwrap().last_store_id,
            Some(browser.profile.store_id)
        );
        browser.profile.data.history[0].title = "Flush Reload".to_string();
        browser.persist_session_ui();
        browser.profile.flush().unwrap();

        let reloaded = ProfileStore::load_from_path(g.path.clone());
        assert_eq!(reloaded.data.history.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(reloaded.data.history[0].title, "Flush Reload");
        assert_eq!(reloaded.data.history.last().unwrap().url, "https://roll-b.example/");
        assert_eq!(
            std::fs::read(&g.path).unwrap(),
            serde_json::to_vec(&browser.profile.data).unwrap()
        );
    }

    #[test]
    fn profile_snapshot_compact_cache_matches_profile_data_bytes() {
        use super::history::{HISTORY_CACHE_MIN_ENTRIES, HISTORY_CHUNK_SIZE};

        let mut data = ProfileData::default();
        let len = HISTORY_CACHE_MIN_ENTRIES + HISTORY_CHUNK_SIZE + 3;
        data.history = (0..len)
            .map(|i| HistoryEntry {
                title: format!("Title {i}\n\"q\" \\ \t\r\u{0008}\u{001f} ğüşiöç \u{2028}\u{2029}🦊"),
                url: format!("https://p-{i}.example/path?k=ğ\u{2028}v"),
                visited_at: 2_000 + i as u64,
            })
            .collect();

        let mut cache = CachedProfileSnapshot::default();
        let snap = cache.snapshot(&data);
        let expected = serde_json::to_vec(&data).unwrap();
        let expected_pretty = serde_json::to_vec_pretty(&data).unwrap();

        assert_eq!(serialize_profile_snapshot(&snap).unwrap(), expected);
        assert!(!snap.history.chunk_is_cached(0));

        assert_eq!(serialize_profile_snapshot(&snap).unwrap(), expected);
        assert!(snap.history.chunk_is_cached(0));
        assert!(!snap.history.chunk_cache_evaluated(snap.history.chunk_count() - 1));
        let ptr = snap.history.chunk_cache_ptr(0).unwrap();

        assert_eq!(serialize_profile_snapshot(&snap).unwrap(), expected);
        assert_eq!(snap.history.chunk_cache_ptr(0), Some(ptr));
        assert_eq!(serde_json::to_vec_pretty(&snap).unwrap(), expected_pretty);
        assert_eq!(serde_json::to_vec(&snap).unwrap(), expected);

        struct Detach;
        impl Drop for Detach {
            fn drop(&mut self) {
                crate::flush_bench::attach(None);
            }
        }
        let uncached_probe = Arc::new(std::sync::Mutex::new(crate::flush_bench::Sample {
            uncached_history: true,
            ..crate::flush_bench::Sample::default()
        }));
        crate::flush_bench::attach(Some(uncached_probe));
        let _detach = Detach;
        let fresh_snap = CachedProfileSnapshot::default().snapshot(&data);
        assert_eq!(serialize_profile_snapshot(&fresh_snap).unwrap(), expected);
        assert_eq!(serialize_profile_snapshot(&fresh_snap).unwrap(), expected);
        assert!(!fresh_snap.history.chunk_cache_evaluated(0));
    }

    #[test]
    fn profile_writer_threshold_keeps_small_pretty_and_roundtrips_legacy_large() {
        use super::history::HISTORY_CACHE_MIN_ENTRIES;

        let make_history = |count: usize| -> HistoryBuffer {
            (0..count)
                .map(|i| HistoryEntry {
                    title: format!("Visit {i} \"q\" \\ \n\tğüşiöç \u{2028}\u{2029}🦊"),
                    url: format!("https://legacy-{i}.example/p?x=ğ"),
                    visited_at: 5_000 + i as u64,
                })
                .collect()
        };

        let small_guard = TempProfileGuard::new("threshold_small_pretty");
        let mut small = small_guard.browser();
        small.profile.data.history = make_history(HISTORY_CACHE_MIN_ENTRIES - 1);
        small.profile.save().unwrap();
        assert_eq!(
            std::fs::read(&small_guard.path).unwrap(),
            serde_json::to_vec_pretty(&small.profile.data).unwrap()
        );

        let large_guard = TempProfileGuard::new("threshold_large_legacy_roundtrip");
        let mut legacy = ProfileData::default();
        legacy.bookmarks.push(Bookmark {
            id: 1,
            title: "Legacy BM".to_string(),
            url: "https://bm.example/".to_string(),
            folder: String::new(),
            created_at: 11,
        });
        legacy.history = make_history(HISTORY_CACHE_MIN_ENTRIES);
        legacy.settings.home_url = "https://home.example/".to_string();
        legacy.active_tab = 0;

        let legacy_pretty = serde_json::to_vec_pretty(&legacy).unwrap();
        std::fs::write(&large_guard.path, &legacy_pretty).unwrap();

        let loaded = ProfileStore::load_from_path(large_guard.path.clone());
        assert_eq!(loaded.data.bookmarks, legacy.bookmarks);
        assert_eq!(loaded.data.history, legacy.history);
        assert_eq!(loaded.data.settings, legacy.settings);
        assert_eq!(loaded.data.active_tab, legacy.active_tab);

        loaded.save().unwrap();
        let disk_compact = std::fs::read(&large_guard.path).unwrap();
        assert_eq!(disk_compact, serde_json::to_vec(&legacy).unwrap());
        assert!(disk_compact.len() < legacy_pretty.len());

        let reloaded = ProfileStore::load_from_path(large_guard.path.clone());
        assert_eq!(reloaded.data.bookmarks, legacy.bookmarks);
        assert_eq!(reloaded.data.history, legacy.history);
        assert_eq!(reloaded.data.settings, legacy.settings);
        assert_eq!(reloaded.data.active_tab, legacy.active_tab);
    }

    #[test]
    fn phase_47_mru_persistence_window_guard_and_collapsed_group_reveal() {
        let guard = TempProfileGuard::new("phase47_mru");
        // Legacy profile without ctrl_tab_mru or session_tab_mru defaults to sequential Ctrl+Tab.
        std::fs::write(
            &guard.path,
            r#"{"settings":{"restore_session":true,"home_url":"about:welcome"}}"#,
        )
        .unwrap();
        let legacy = ProfileStore::load_from_path(guard.path.clone());
        assert!(!legacy.data.settings.ctrl_tab_mru);
        assert!(legacy.data.session_tab_mru.is_empty());

        let mut b = Browser::with_profile(legacy);
        let t1 = b.new_tab("https://one.example/");
        let t2 = b.new_tab("https://two.example/");
        let t3 = b.new_tab("https://three.example/");
        let incog = b.new_tab_with_options("https://secret.example/", true);
        let gid = b.tab_groups.create_group("Araştırma", crate::tab_groups::TabGroupColor::Teal);
        assert!(b.tab_groups.assign_tab(t2, gid));
        b.tab_mut(t2).unwrap().group_id = Some(gid);
        assert!(b.tab_groups.toggle_collapse(gid));

        assert!(b.switch_to_tab_id(t1));
        assert!(b.switch_to_tab_id(t3));
        assert_eq!(b.previous_active_tab_id(), Some(t1));
        assert_eq!(b.switch_to_previous_active_tab(), Some(t1));
        assert_eq!(b.previous_active_tab_id(), Some(t3));

        // Closing previous active tab falls back cleanly to next open MRU entry.
        assert!(b.switch_to_tab_id(incog));
        assert!(b.switch_to_tab_id(t3));
        assert_eq!(b.previous_active_tab_id(), Some(incog));
        assert!(b.close_tab_by_id(incog));
        assert_eq!(b.previous_active_tab_id(), Some(t1));

        // Wrong window owner or closed tab ID never switches.
        let other_guard = TempProfileGuard::new("phase47_other_win");
        let other = other_guard.browser();
        assert_ne!(b.window_owner_id(), other.window_owner_id());
        let wrong_win = b.switch_to_tab_id_for_window(other.window_owner_id(), t1);
        assert!(!wrong_win.found && !wrong_win.active_changed);
        let closed_res = b.switch_to_tab_id_for_window(b.window_owner_id(), incog);
        assert!(!closed_res.found && !closed_res.active_changed);
        assert_eq!(b.active_tab_id(), Some(t3));

        // Switching to a tab in a collapsed group expands it and reveals it.
        let reveal_res = b.switch_to_tab_id_for_window(b.window_owner_id(), t2);
        assert!(reveal_res.found && reveal_res.active_changed && reveal_res.group_expanded);
        assert!(!b.tab_groups.group(gid).unwrap().collapsed);
        assert_eq!(b.active_tab_id(), Some(t2));
        assert_eq!(b.previous_active_tab_id(), Some(t3));

        // Default mode does not persist session_tab_mru.
        b.persist_session();
        assert!(b.profile.data.session_tab_mru.is_empty());

        // Enabling ctrl_tab_mru persists sanitized MRU without incognito IDs.
        let incog2 = b.new_tab_with_options("https://private2.example/", true);
        assert!(b.toggle_ctrl_tab_mru());
        assert!(b.switch_to_tab_id(t1));
        b.persist_session();
        assert!(!b.profile.data.session_tab_mru.contains(&incog2));
        assert_eq!(b.profile.data.session_tab_mru, vec![t1, t2, t3]);
        b.profile.flush().unwrap();

        let mut restored = Browser::with_profile(ProfileStore::load_from_path(guard.path.clone()));
        assert!(restored.profile.data.settings.ctrl_tab_mru);
        restored.restore_session_or_welcome(None);
        assert_eq!(restored.active_tab_id(), Some(t1));
        assert_eq!(restored.previous_active_tab_id(), Some(t2));

        // Settings action toggles ctrl_tab_mru off and clears persisted MRU.
        let html = match restored.plan_navigation("about:action/toggle-ctrl-tab-mru") {
            NavigationTarget::Html { url, html } => {
                assert_eq!(url, "about:settings");
                html
            }
            NavigationTarget::Url(_) => panic!("about:settings HTML bekleniyordu"),
        };
        assert!(!restored.profile.data.settings.ctrl_tab_mru);
        assert!(restored.profile.data.session_tab_mru.is_empty());
        assert!(html.contains("about:action/toggle-ctrl-tab-mru"));
        restored.profile.flush().unwrap();
        let disk_json = std::fs::read_to_string(&guard.path).unwrap();
        assert!(!disk_json.contains("session_tab_mru"));
    }

    #[test]
    fn phase_47_temp_active_tab_restore_initial_url_and_group_reveal_on_close() {
        let guard = TempProfileGuard::new("phase47_review_fixes");
        let mut b = guard.browser();
        let t1 = b.new_tab("https://one.example/");
        let t2 = b.new_tab("https://two.example/");
        let t3 = b.new_tab("https://three.example/");
        let gid = b.tab_groups.create_group("Gizli Grup", crate::tab_groups::TabGroupColor::Rose);
        assert!(b.tab_groups.assign_tab(t2, gid));
        b.tab_mut(t2).unwrap().group_id = Some(gid);
        assert!(b.tab_groups.toggle_collapse(gid));

        assert!(b.switch_to_tab_id(t1));
        assert!(b.switch_to_tab_id(t3));
        let mru_before = b.mru_tab_ids();
        // with_temp_active_tab must not pollute MRU or expand collapsed group t2.
        let url_seen = b.with_temp_active_tab(t2, |br| br.current_url.clone()).unwrap();
        assert_eq!(url_seen, "https://two.example/");
        assert_eq!(b.active_tab_id(), Some(t3));
        assert_eq!(b.mru_tab_ids(), mru_before);
        assert!(b.tab_groups.group(gid).unwrap().collapsed);
        assert!(b.with_temp_active_tab(9999, |_| ()).is_none());

        // Legacy close_tab(index) before active_tab keeps active tab identity in MRU.
        assert!(b.switch_to_tab_id(t3));
        b.close_tab(0); // removes t1 before active t3; t2 remains the previous visited tab
        assert_eq!(b.active_tab_id(), Some(t3));
        assert_eq!(b.previous_active_tab_id(), Some(t2));
        // Closing active t3 now falls back to t2 and reveals its collapsed group.
        assert!(b.close_tab_by_id(t3));
        assert_eq!(b.active_tab_id(), Some(t2));
        assert!(!b.tab_groups.group(gid).unwrap().collapsed);

        // restore_session_or_welcome with initial_url records restored active tab as previous MRU.
        let r_guard = TempProfileGuard::new("phase47_restore_cli");
        let mut r_save = r_guard.browser();
        let rt1 = r_save.new_tab("https://saved1.example/");
        let rt2 = r_save.new_tab("https://saved2.example/");
        let r_gid = r_save.tab_groups.create_group("Daraltılmış", crate::tab_groups::TabGroupColor::Blue);
        assert!(r_save.tab_groups.assign_tab(rt2, r_gid));
        r_save.tab_mut(rt2).unwrap().group_id = Some(r_gid);
        assert!(r_save.tab_groups.toggle_collapse(r_gid));
        assert!(r_save.switch_to_tab_id(rt1));
        r_save.profile.data.settings.restore_session = true;
        r_save.profile.data.settings.ctrl_tab_mru = false;
        r_save.persist_session();
        r_save.profile.flush().unwrap();

        let mut r_load = Browser::with_profile(ProfileStore::load_from_path(r_guard.path.clone()));
        r_load.restore_session_or_welcome(Some("https://cli.example/"));
        assert_eq!(r_load.previous_active_tab_id(), Some(rt1));
        let mut mru_buf = Vec::new();
        let visited_len = r_load.mru_tab_ids_with_visited_len(&mut mru_buf);
        assert_eq!(visited_len, 2); // cli + saved1 visited; saved2 is unvisited
        assert_eq!(mru_buf[1], rt1);
        assert_eq!(mru_buf[2], rt2);
    }

    #[test]
    fn phase_50_legacy_profile_and_v1_backup_migrate_ids_preserve_backup_and_downgrade() {
        let guard = TempProfileGuard::new("phase50_legacy_bm");
        let legacy_json = r#"{
            "bookmarks": [
                {"title": "İlk", "url": "https://one.example/", "created_at": 10},
                {"title": "İkinci", "url": "https://two.example/", "created_at": 20}
            ]
        }"#;
        std::fs::write(&guard.path, legacy_json).unwrap();

        let loaded = ProfileStore::load_from_path(guard.path.clone());
        assert_eq!(loaded.data.bookmarks.len(), 2);
        assert!(loaded.data.bookmarks[0].id > 0);
        assert!(loaded.data.bookmarks[1].id > 0);
        assert_ne!(loaded.data.bookmarks[0].id, loaded.data.bookmarks[1].id);
        assert_eq!(loaded.data.bookmarks[0].folder, "");
        assert_eq!(loaded.data.bookmarks[1].folder, "");

        let mut backup_os = guard.path.as_os_str().to_os_string();
        backup_os.push(".pre-phase50.bak");
        let backup_path = PathBuf::from(backup_os);
        assert_eq!(std::fs::read_to_string(&backup_path).unwrap(), legacy_json);

        // Tekrar yüklemede kimlikler kalıcı olmalı
        let reloaded = ProfileStore::load_from_path(guard.path.clone());
        assert_eq!(reloaded.data.bookmarks[0].id, loaded.data.bookmarks[0].id);
        assert_eq!(reloaded.data.bookmarks[1].id, loaded.data.bookmarks[1].id);

        // Eski sürüm yeni alanları kaybederek yeniden yazarsa tekrar yükleme güvenle kimlik atamalı
        // ve ilk göç öncesi yedek bozulmamalı.
        let downgraded_json = r#"{
            "bookmarks": [
                {"title": "İlk", "url": "https://one.example/", "created_at": 10},
                {"title": "Üçüncü", "url": "https://three.example/", "created_at": 30}
            ]
        }"#;
        std::fs::write(&guard.path, downgraded_json).unwrap();
        let after_downgrade = ProfileStore::load_from_path(guard.path.clone());
        assert!(after_downgrade.data.bookmarks[0].id > 0);
        assert!(after_downgrade.data.bookmarks[1].id > 0);
        assert_ne!(
            after_downgrade.data.bookmarks[0].id,
            after_downgrade.data.bookmarks[1].id
        );
        assert_eq!(std::fs::read_to_string(&backup_path).unwrap(), legacy_json);

        // v1 SyncSnapshotEnvelope yedeği (id/folder alanları yok) bütünlük doğrulamasından geçip çakışmasız birleşmeli.
        let v1_data_raw = r#"{"bookmarks":[{"title":"Yedek","url":"https://v1.example/","created_at":40},{"title":"Çakışan","url":"https://one.example/","created_at":10}]}"#;
        let sha = crypto::sha256_hex(v1_data_raw.as_bytes());
        let snap_path = guard.dir.join("v1-backup.json");
        let snap_file = format!(r#"{{"version":1,"exported_at":99,"sha256":"{sha}","data":{v1_data_raw}}}"#);
        std::fs::write(&snap_path, snap_file).unwrap();

        let mut browser = Browser::with_profile(after_downgrade);
        browser.profile.data.settings.sync_snapshot_path = Some(snap_path);
        browser.import_sync_snapshot().unwrap();
        assert_eq!(browser.profile.data.bookmarks.len(), 3);
        let ids: std::collections::HashSet<u64> =
            browser.profile.data.bookmarks.iter().map(|b| b.id).collect();
        assert_eq!(ids.len(), 3);
        assert!(ids.iter().all(|&id| id > 0));
    }

    #[test]
    fn phase_50_backup_failure_preserves_old_profile_and_ids_are_lossless() {
        let guard = TempProfileGuard::new("phase50_guard");
        let raw = r#"{"bookmarks":[{"title":"A","url":"https://a.example/","created_at":1}]}"#;
        std::fs::write(&guard.path, raw).unwrap();
        let bak = PathBuf::from(format!("{}.pre-phase50.bak", guard.path.display()));
        std::fs::create_dir(&bak).unwrap();
        let mut store = ProfileStore::load_from_path(guard.path.clone());
        assert!(store.save().is_err());
        store.save_session_background(1, 1, 1, None);
        assert!(store.save_title_deferred(1, "test").is_err());
        drop(store);
        assert_eq!(std::fs::read_to_string(&guard.path).unwrap(), raw);
        let payload: BookmarkActionPayload = serde_json::from_str(
            r#"{"action":"delete","id":"18446744073709551615"}"#).unwrap();
        assert_eq!(payload.id, Some(u64::MAX));
    }

    #[test]
    fn phase_50_bookmark_crud_dedup_stale_rev_undo_and_save_error_rollback() {
        let guard = TempProfileGuard::new("phase50_crud");
        let mut browser = guard.browser();
        let rev0 = browser.bookmarks_revision();

        // HTTP(S) dışı adres reddedilir.
        let bad = BookmarkActionPayload {
            action: "add".to_string(),
            rev: Some(rev0),
            id: None,
            title: Some("İç".to_string()),
            url: Some("about:settings".to_string()),
            folder: None,
        };
        assert!(browser.handle_bookmark_action(&bad).is_err());
        assert_eq!(browser.bookmarks_revision(), rev0);

        // Geçerli ekleme
        let add1 = BookmarkActionPayload {
            action: "add".to_string(),
            rev: Some(rev0),
            id: None,
            title: Some("Rust".to_string()),
            url: Some("https://www.rust-lang.org/".to_string()),
            folder: Some("Geliştirme".to_string()),
        };
        assert!(browser.handle_bookmark_action(&add1).is_ok());
        let rev1 = browser.bookmarks_revision();
        assert_eq!(rev1, rev0 + 1);
        let id1 = browser.profile.data.bookmarks[0].id;
        assert_eq!(browser.profile.data.bookmarks[0].folder, "Geliştirme");

        // Eski sürüm reddedilir
        let stale = BookmarkActionPayload {
            action: "delete".to_string(),
            rev: Some(rev0),
            id: Some(id1),
            title: None,
            url: None,
            folder: None,
        };
        assert!(browser.handle_bookmark_action(&stale).is_err());
        assert_eq!(browser.profile.data.bookmarks.len(), 1);

        // İkinci yer imi ekle ve aynı URL'ye düzenlemeyi reddet
        let add2 = BookmarkActionPayload {
            action: "add".to_string(),
            rev: Some(rev1),
            id: None,
            title: Some("Example".to_string()),
            url: Some("https://example.org/".to_string()),
            folder: Some("".to_string()),
        };
        assert!(browser.handle_bookmark_action(&add2).is_ok());
        let rev2 = browser.bookmarks_revision();
        let id2 = browser.profile.data.bookmarks[1].id;

        let dup_edit = BookmarkActionPayload {
            action: "edit".to_string(),
            rev: Some(rev2),
            id: Some(id2),
            title: Some("Dup".to_string()),
            url: Some("https://www.rust-lang.org/".to_string()),
            folder: Some("".to_string()),
        };
        assert!(browser.handle_bookmark_action(&dup_edit).is_err());

        // Başarılı düzenleme + klasöre taşıma
        let edit_ok = BookmarkActionPayload {
            action: "edit".to_string(),
            rev: Some(rev2),
            id: Some(id2),
            title: Some("Örnek Güncel".to_string()),
            url: Some("https://example.org/docs".to_string()),
            folder: Some("Kaynaklar".to_string()),
        };
        assert!(browser.handle_bookmark_action(&edit_ok).is_ok());
        let rev3 = browser.bookmarks_revision();
        assert_eq!(browser.profile.data.bookmarks[1].title, "Örnek Güncel");
        assert_eq!(browser.profile.data.bookmarks[1].folder, "Kaynaklar");

        // Silme ve tek adım geri alma
        let del = BookmarkActionPayload {
            action: "delete".to_string(),
            rev: Some(rev3),
            id: Some(id1),
            title: None,
            url: None,
            folder: None,
        };
        assert!(browser.handle_bookmark_action(&del).is_ok());
        let rev4 = browser.bookmarks_revision();
        assert_eq!(browser.profile.data.bookmarks.len(), 1);

        let undo = BookmarkActionPayload {
            action: "undo".to_string(),
            rev: Some(rev4),
            id: None,
            title: None,
            url: None,
            folder: None,
        };
        assert!(browser.handle_bookmark_action(&undo).is_ok());
        assert_eq!(browser.profile.data.bookmarks.len(), 2);
        assert_eq!(browser.profile.data.bookmarks[0].url, "https://www.rust-lang.org/");
        assert_eq!(browser.profile.data.bookmarks[0].id, id1);

        // Kaydetme hatasında bellek durumu geri sarılmalı ve revizyon artmamalı.
        let fail_guard = TempProfileGuard::new("phase50_save_fail");
        let dir_as_profile = fail_guard.dir.join("profile_is_dir.json");
        std::fs::create_dir_all(&dir_as_profile).unwrap();
        let mut fail_browser =
            Browser::with_profile(ProfileStore::load_from_path(dir_as_profile));
        let fail_rev = fail_browser.bookmarks_revision();
        let fail_add = BookmarkActionPayload {
            action: "add".to_string(),
            rev: Some(fail_rev),
            id: None,
            title: Some("Başarısız".to_string()),
            url: Some("https://fail.example/".to_string()),
            folder: None,
        };
        assert!(fail_browser.handle_bookmark_action(&fail_add).is_err());
        assert!(fail_browser.profile.data.bookmarks.is_empty());
        assert_eq!(fail_browser.bookmarks_revision(), fail_rev);
    }

    #[test]
    fn phase_50_bookmark_html_import_preview_flatten_and_roundtrip() {
        let guard = TempProfileGuard::new("phase50_html_import");
        let mut browser = guard.browser();
        let tab_id = browser.new_tab("about:bookmarks");

        let netscape = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
        <DL><p>
            <DT><H3>İş</H3>
            <DL><p>
                <DT><H3>Türkçe ğüşıöç</H3>
                <DL><p>
                    <DT><A HREF="https://a.example/?x=1&amp;y=2" ADD_DATE="123">&lt;b&gt;Başlık&lt;/b&gt;</A>
                </DL><p>
            </DL><p>
            <DT><A HREF="about:settings">İç</A>
            <DT><A HREF="https://a.example/?x=1&amp;y=2">Tekrar</A>
        </DL><p>"#;

        let msg = browser.preview_bookmarks_html_import(tab_id, netscape).unwrap();
        assert!(msg.contains("1 yeni yer imi"));
        let preview_html = browser.bookmarks_html();
        assert!(preview_html.contains("İş &gt; Türkçe ğüşıöç"));
        assert!(preview_html.contains("İş / Türkçe ğüşıöç"));

        let rev = browser.bookmarks_revision();
        assert!(browser.confirm_bookmarks_html_import(tab_id, Some(rev)).is_ok());
        assert_eq!(browser.profile.data.bookmarks.len(), 1);
        let bm = &browser.profile.data.bookmarks[0];
        assert_eq!(bm.title, "<b>Başlık</b>");
        assert_eq!(bm.url, "https://a.example/?x=1&y=2");
        assert_eq!(bm.folder, "İş / Türkçe ğüşıöç");
        assert_eq!(bm.created_at, 123);

        // HTML gidiş dönüş
        let (exported, skipped) = browser.export_bookmarks_netscape_html();
        assert_eq!(skipped, 0);
        let reimported = crate::bookmarks_html::parse_netscape_bookmarks_html(&exported, 0);
        assert_eq!(reimported.items.len(), 1);
        assert_eq!(reimported.items[0].title, bm.title);
        assert_eq!(reimported.items[0].url, bm.url);
        assert_eq!(reimported.items[0].folder, bm.folder);
        assert_eq!(reimported.items[0].created_at, bm.created_at);
    }
}
