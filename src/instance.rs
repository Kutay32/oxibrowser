//! Profil bazlı tek-yazıcı kilidi ve güvenli yerel URL yönlendirme posta kutusu.
//!
//! - Ağ soketi veya WebView IPC kanalı açılmaz.
//! - Kilit `std::fs::File::try_lock` (Rust 1.89+) ile uygulama ömrü boyunca tutulur.
//! - İkinci örnekler yalnızca dar doğrulanmış `activate` veya `open-url` mesajı bırakır.

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const INSTANCE_LOCK_FILENAME: &str = "instance.lock";
pub const INSTANCE_MAILBOX_DIRNAME: &str = "instance-mailbox";
pub const INSTANCE_PROTOCOL_VERSION: u32 = 1;
pub const MAX_MAILBOX_MESSAGE_BYTES: usize = 8192;
pub const MAX_FORWARDED_URL_BYTES: usize = 4096;
pub const MAILBOX_MAX_AGE_SECS: u64 = 30;
pub const MAILBOX_MAX_FUTURE_SKEW_SECS: u64 = 60;
pub const MAX_MESSAGES_PER_DRAIN: usize = 16;
pub const MAILBOX_POLL_INTERVAL: Duration = Duration::from_millis(400);

const SECONDARY_WAIT_TIMEOUT: Duration = Duration::from_millis(800);
const SECONDARY_WAIT_STEP: Duration = Duration::from_millis(20);

const ALLOWED_ABOUT_PAGES: &[&str] = &[
    "about:welcome",
    "about:blank",
    "about:settings",
    "about:history",
    "about:bookmarks",
    "about:downloads",
    "about:passwords",
    "about:vault",
    "about:cookies",
    "about:sync",
    "about:extensions",
    "about:devtools",
    "about:account",
    "about:profile",
    "about:search-engines",
    "about:import",
    "about:import-bookmarks",
    "about:security",
    "about:shield",
    "about:performance",
    "about:permissions",
    "about:version",
];

static MAILBOX_MSG_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceAction {
    Activate,
    OpenUrl { url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInstanceMessage {
    version: u32,
    action: RawInstanceAction,
    created_at_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInstanceAction {
    kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MailboxDrainResult {
    pub actions: Vec<InstanceAction>,
    pub has_more: bool,
}

pub type MailboxWakeCallback = Arc<dyn Fn() + Send + Sync + 'static>;

#[cfg(windows)]
struct OwnedStopEvent(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for OwnedStopEvent {}

#[cfg(windows)]
unsafe impl Sync for OwnedStopEvent {}

#[cfg(windows)]
impl Drop for OwnedStopEvent {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
struct OwnedChangeHandle(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
unsafe impl Send for OwnedChangeHandle {}

#[cfg(windows)]
impl Drop for OwnedChangeHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Storage::FileSystem::FindCloseChangeNotification(self.0);
        }
    }
}

struct WatcherShared {
    stop_requested: AtomicBool,
    pending: AtomicBool,
    failed: AtomicBool,
    callback: Mutex<Option<MailboxWakeCallback>>,
    #[cfg(windows)]
    stop_event: OwnedStopEvent,
}

impl WatcherShared {
    #[cfg(any(windows, test))]
    fn new(
        callback: MailboxWakeCallback,
        #[cfg(windows)] stop_event: OwnedStopEvent,
    ) -> Self {
        Self {
            stop_requested: AtomicBool::new(false),
            pending: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            callback: Mutex::new(Some(callback)),
            #[cfg(windows)]
            stop_event,
        }
    }

    fn clear_pending(&self) {
        self.pending.store(false, Ordering::SeqCst);
    }

    fn has_failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    #[cfg(any(windows, test))]
    fn invoke_callback_if_running(&self) {
        if self.stop_requested.load(Ordering::SeqCst) {
            return;
        }
        let cb = {
            let guard = match self.callback.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.as_ref().map(Arc::clone)
        };
        if self.stop_requested.load(Ordering::SeqCst) {
            return;
        }
        if let Some(cb) = cb {
            cb();
        }
    }

    #[cfg(any(windows, test))]
    fn notify_wake(&self) {
        if self.stop_requested.load(Ordering::SeqCst) {
            return;
        }
        if !self.pending.swap(true, Ordering::SeqCst) {
            if self.stop_requested.load(Ordering::SeqCst) {
                self.pending.store(false, Ordering::SeqCst);
                return;
            }
            self.invoke_callback_if_running();
        }
    }

    #[cfg(any(windows, test))]
    fn notify_failure(&self) {
        self.failed.store(true, Ordering::SeqCst);
        self.pending.store(true, Ordering::SeqCst);
        if !self.stop_requested.load(Ordering::SeqCst) {
            self.invoke_callback_if_running();
        }
    }

    #[cfg(windows)]
    fn signal_stop_event(&self) {
        unsafe {
            if let Err(err) = windows::Win32::System::Threading::SetEvent(self.stop_event.0) {
                log::warn!("Posta kutusu izleyici stop event işaretlenemedi: {err}");
            }
        }
    }
}

#[cfg(any(windows, test))]
enum WatchEvent {
    Stop,
    Change,
    Error(String),
}

#[cfg(any(windows, test))]
fn run_watch_loop<W, R>(shared: &WatcherShared, mut wait_next: W, mut rearm: R)
where
    W: FnMut() -> WatchEvent,
    R: FnMut() -> Result<(), String>,
{
    loop {
        if shared.stop_requested.load(Ordering::SeqCst) {
            break;
        }
        match wait_next() {
            WatchEvent::Stop => break,
            WatchEvent::Change => {
                if shared.stop_requested.load(Ordering::SeqCst) {
                    break;
                }
                // Yarışsız sıralama: önce yeniden kur, sonra UI bildirimini gönder.
                if let Err(err) = rearm() {
                    if !shared.stop_requested.load(Ordering::SeqCst) {
                        log::warn!("Posta kutusu izleyici yeniden kurulamadı: {err}");
                        shared.notify_failure();
                    }
                    break;
                }
                if shared.stop_requested.load(Ordering::SeqCst) {
                    break;
                }
                shared.notify_wake();
            }
            WatchEvent::Error(err) => {
                if !shared.stop_requested.load(Ordering::SeqCst) {
                    log::warn!("Posta kutusu izleyici bekleme hatası: {err}");
                    shared.notify_failure();
                }
                break;
            }
        }
    }
}

/// Posta kutusu dizinindeki değişiklikleri Windows üzerinde olay tabanlı izler.
/// Watcher thread asla `Mutex<Browser>` veya UI kilidi tutmaz.
pub struct MailboxWatcher {
    shared: Arc<WatcherShared>,
    thread: Option<JoinHandle<()>>,
}

impl MailboxWatcher {
    #[cfg(windows)]
    pub fn start<F>(mailbox_dir: &Path, on_change: F) -> Result<Self, String>
    where
        F: Fn() + Send + Sync + 'static,
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_FAILED};
        use windows::Win32::Storage::FileSystem::{
            FindFirstChangeNotificationW, FindNextChangeNotification,
            FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
            FILE_NOTIFY_CHANGE_SIZE,
        };
        use windows::Win32::System::Threading::{
            CreateEventW, WaitForMultipleObjects, INFINITE,
        };

        let meta = std::fs::symlink_metadata(mailbox_dir)
            .map_err(|e| format!("Posta kutusu dizini doğrulanamadı: {e}"))?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(format!(
                "Posta kutusu dizini güvenli bir klasör değil: {}",
                mailbox_dir.display()
            ));
        }

        let mut wide_path: Vec<u16> = mailbox_dir.as_os_str().encode_wide().collect();
        if wide_path.contains(&0) {
            return Err("Posta kutusu yolu geçersiz NUL karakteri içeriyor.".to_string());
        }
        wide_path.push(0);

        let notify_filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE;
        let change_handle = unsafe {
            FindFirstChangeNotificationW(PCWSTR(wide_path.as_ptr()), false, notify_filter)
        }
        .map(OwnedChangeHandle)
        .map_err(|e| format!("FindFirstChangeNotificationW başarısız: {e}"))?;

        let stop_event = unsafe { CreateEventW(None, true, false, None) }
            .map(OwnedStopEvent)
            .map_err(|e| format!("CreateEventW başarısız: {e}"))?;

        let shared = Arc::new(WatcherShared::new(Arc::new(on_change), stop_event));
        let thread_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("oxibrowser-mailbox-watcher".to_string())
            .spawn(move || {
                // Disjoint capture `change_handle.0` yerine sarmalayıcıyı taşı.
                let change_handle = change_handle;
                // stop_event indeks 0'da tutulur ki kapanış her zaman öncelikli olsun.
                let handles = [thread_shared.stop_event.0, change_handle.0];
                run_watch_loop(
                    &thread_shared,
                    || {
                        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                        if wait == WAIT_OBJECT_0 {
                            WatchEvent::Stop
                        } else if wait.0 == WAIT_OBJECT_0.0 + 1 {
                            WatchEvent::Change
                        } else if wait == WAIT_FAILED {
                            WatchEvent::Error(format!(
                                "WaitForMultipleObjects WAIT_FAILED: {}",
                                std::io::Error::last_os_error()
                            ))
                        } else {
                            WatchEvent::Error(format!(
                                "WaitForMultipleObjects beklenmeyen sonuç: {}",
                                wait.0
                            ))
                        }
                    },
                    || {
                        unsafe { FindNextChangeNotification(change_handle.0) }
                            .map_err(|e| format!("FindNextChangeNotification başarısız: {e}"))
                    },
                );
            })
            .map_err(|e| format!("Posta kutusu izleyici thread başlatılamadı: {e}"))?;

        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    #[cfg(not(windows))]
    pub fn start<F>(_mailbox_dir: &Path, _on_change: F) -> Result<Self, String>
    where
        F: Fn() + Send + Sync + 'static,
    {
        Err("Olay tabanlı posta kutusu izleyici bu platformda desteklenmiyor.".to_string())
    }

    pub fn clear_pending(&self) {
        self.shared.clear_pending();
    }

    pub fn has_failed(&self) -> bool {
        self.shared.has_failed()
    }

    pub fn stop(&mut self) {
        self.shared.stop_requested.store(true, Ordering::SeqCst);
        #[cfg(windows)]
        self.shared.signal_stop_event();
        let dropped_cb = {
            let mut guard = match self.shared.callback.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.take()
        };
        drop(dropped_cb);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for MailboxWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct InstanceLock {
    _lock_file: File,
    profile_dir: PathBuf,
    mailbox_dir: PathBuf,
}

impl InstanceLock {
    pub fn profile_dir(&self) -> &Path {
        &self.profile_dir
    }

    pub fn mailbox_dir(&self) -> &Path {
        &self.mailbox_dir
    }

    pub fn drain_messages(&self) -> Vec<InstanceAction> {
        drain_mailbox(&self.mailbox_dir, now_secs())
    }

    pub fn drain_messages_batch(&self) -> MailboxDrainResult {
        drain_mailbox_batch(&self.mailbox_dir, now_secs())
    }
}

pub enum LaunchOutcome {
    Primary(InstanceLock),
    Forwarded,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random_hex_128() -> Result<String, String> {
    let mut buf = [0u8; 16];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "Rastgele mesaj kimliği üretilemedi".to_string())?;
    let mut hex = String::with_capacity(32);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

pub fn profile_dir_for_path(profile_path: &Path) -> PathBuf {
    profile_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Yerel süreçler arası yönlendirilen veya başlangıçta verilen URL'leri doğrular.
/// Yalnızca `http://`, `https://` ve salt-okunur `about:` sayfalarına izin verilir;
/// durum değiştiren/ayrıcalıklı `about:` rotaları ve tehlikeli şemalar reddedilir.
pub fn validate_forwarded_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL boş olamaz.".to_string());
    }
    if trimmed.len() > MAX_FORWARDED_URL_BYTES {
        return Err("URL izin verilen uzunluk sınırını aşıyor.".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("URL geçersiz kontrol karakteri içeriyor.".to_string());
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("about:") {
        if ALLOWED_ABOUT_PAGES.contains(&lower.as_str()) {
            return Ok(lower);
        }
        return Err("İzin verilmeyen veya ayrıcalıklı about: adresi reddedildi.".to_string());
    }

    let parsed = url::Url::parse(trimmed)
        .map_err(|_| "Geçerli bir http:// veya https:// URL'si gerekli.".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(
            "Yalnızca http://, https:// veya güvenli about: adresleri yönlendirilebilir."
                .to_string(),
        );
    }
    let normalized = parsed.to_string();
    if normalized.len() > MAX_FORWARDED_URL_BYTES || normalized.chars().any(char::is_control) {
        return Err("Normalize edilmiş URL sınırları aşıyor.".to_string());
    }
    Ok(normalized)
}

fn build_raw_message(
    action: &InstanceAction,
    created_at_secs: u64,
) -> Result<RawInstanceMessage, String> {
    let raw_action = match action {
        InstanceAction::Activate => RawInstanceAction {
            kind: "activate".to_string(),
            url: None,
        },
        InstanceAction::OpenUrl { url } => RawInstanceAction {
            kind: "open-url".to_string(),
            url: Some(validate_forwarded_url(url)?),
        },
    };
    Ok(RawInstanceMessage {
        version: INSTANCE_PROTOCOL_VERSION,
        action: raw_action,
        created_at_secs,
    })
}

fn parse_and_validate_message(bytes: &[u8], now: u64) -> Result<InstanceAction, String> {
    if bytes.len() > MAX_MAILBOX_MESSAGE_BYTES {
        return Err("Posta kutusu mesajı boyut sınırını aşıyor.".to_string());
    }
    let raw: RawInstanceMessage = serde_json::from_slice(bytes)
        .map_err(|e| format!("Posta kutusu mesajı çözümlenemedi: {e}"))?;
    if raw.version != INSTANCE_PROTOCOL_VERSION {
        return Err("Desteklenmeyen posta kutusu protokol sürümü.".to_string());
    }
    if now.saturating_sub(raw.created_at_secs) > MAILBOX_MAX_AGE_SECS {
        return Err("Posta kutusu mesajının süresi doldu.".to_string());
    }
    if raw.created_at_secs > now.saturating_add(MAILBOX_MAX_FUTURE_SKEW_SECS) {
        return Err("Posta kutusu mesaj zaman damgası geçersiz.".to_string());
    }
    match raw.action.kind.as_str() {
        "activate" => {
            if raw.action.url.is_some() {
                return Err("activate mesajı URL içeremez.".to_string());
            }
            Ok(InstanceAction::Activate)
        }
        "open-url" => {
            let Some(url) = raw.action.url else {
                return Err("open-url mesajı URL alanı gerektiriyor.".to_string());
            };
            Ok(InstanceAction::OpenUrl {
                url: validate_forwarded_url(&url)?,
            })
        }
        _ => Err("İzin verilmeyen posta kutusu eylemi.".to_string()),
    }
}

fn ensure_dir(dir: &Path, _private: bool) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(format!(
                    "Profil dizini güvenli bir klasör değil: {}",
                    dir.display()
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if _private && meta.permissions().mode() & 0o077 != 0 {
                    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                        .map_err(|e| format!("Dizin izinleri (0700) sıkılaştırılamadı: {e}"))?;
                }
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = dir.parent() {
                if !parent.as_os_str().is_empty() && !parent.exists() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("Üst profil dizini oluşturulamadı: {e}"))?;
                }
            }
            let mut builder = DirBuilder::new();
            builder.recursive(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(dir) {
                Ok(()) => Ok(()),
                Err(create_err) if create_err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let meta = std::fs::symlink_metadata(dir)
                        .map_err(|e| format!("Dizin doğrulanamadı: {e}"))?;
                    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                        return Err(format!(
                            "Profil dizini güvenli bir klasör değil: {}",
                            dir.display()
                        ));
                    }
                    Ok(())
                }
                Err(create_err) => Err(format!("Profil dizini oluşturulamadı: {create_err}")),
            }
        }
        Err(err) => Err(format!("Profil dizini okunamadı: {err}")),
    }
}

fn try_acquire_lock_file(lock_path: &Path) -> Result<Option<File>, String> {
    if let Ok(meta) = std::fs::symlink_metadata(lock_path) {
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(format!(
                "Profil kilit yolu güvenli bir dosya değil: {}",
                lock_path.display()
            ));
        }
    }

    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts
        .open(lock_path)
        .map_err(|e| format!("Profil kilit dosyası açılamadı: {e}"))?;

    let meta = file
        .metadata()
        .map_err(|e| format!("Profil kilit dosyası doğrulanamadı: {e}"))?;
    if !meta.file_type().is_file() {
        return Err(format!(
            "Profil kilit yolu normal bir dosya değil: {}",
            lock_path.display()
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
    }

    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(format!("Profil kilit dosyası kilitlenemedi: {err}")),
    }
}

fn write_mailbox_message_at(
    mailbox_dir: &Path,
    action: &InstanceAction,
    created_at_secs: u64,
) -> Result<PathBuf, String> {
    ensure_dir(mailbox_dir, true)?;
    let raw = build_raw_message(action, created_at_secs)?;
    let bytes = serde_json::to_vec(&raw)
        .map_err(|e| format!("Posta kutusu mesajı serileştirilemedi: {e}"))?;
    if bytes.len() > MAX_MAILBOX_MESSAGE_BYTES {
        return Err("Posta kutusu mesajı boyut sınırını aşıyor.".to_string());
    }
    let seq = MAILBOX_MSG_SEQ.fetch_add(1, Ordering::Relaxed);
    let hex = random_hex_128()?;
    let file_name = format!(
        "req-{created_at_secs:020}-{seq:06}-{}-{hex}.json",
        std::process::id()
    );
    let msg_path = mailbox_dir.join(file_name);
    crate::crypto::write_file_atomic(&msg_path, &bytes, true)?;
    Ok(msg_path)
}

fn is_mailbox_message_filename(name: &str) -> bool {
    name.starts_with("req-") && name.ends_with(".json")
}

/// Posta kutusundaki geçerli ve güncel mesajları sırayla okuyup tüketir ve kalan iş durumunu bildirir.
/// Hatalı, süresi dolmuş, aşırı büyük, kilitli/silinemeyen veya sembolik bağ/dizin girdileri güvenli biçimde elenir.
pub fn drain_mailbox_batch(mailbox_dir: &Path, now: u64) -> MailboxDrainResult {
    let Ok(dir_meta) = std::fs::symlink_metadata(mailbox_dir) else {
        return MailboxDrainResult::default();
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        log::warn!(
            "Güvensiz posta kutusu dizini atlandı: {}",
            mailbox_dir.display()
        );
        return MailboxDrainResult::default();
    }

    let Ok(entries) = std::fs::read_dir(mailbox_dir) else {
        return MailboxDrainResult::default();
    };

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let mut skipped_non_file = 0usize;

    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !is_mailbox_message_filename(&name) {
            continue;
        }
        match entry.file_type() {
            Ok(ft) if !ft.is_symlink() && ft.is_file() => {
                files.push((name, entry.path()));
            }
            _ => {
                skipped_non_file += 1;
            }
        }
    }
    if skipped_non_file > 0 {
        log::warn!(
            "Posta kutusundaki {skipped_non_file} sembolik bağ, dizin veya özel girdi atlandı."
        );
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut actions = Vec::new();
    let mut removed_count = 0usize;
    let mut has_remaining = false;

    for (_, path) in files {
        if removed_count >= MAX_MESSAGES_PER_DRAIN {
            has_remaining = true;
            break;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            log::warn!("Posta kutusundaki sembolik bağ veya özel dosya reddedildi.");
            continue;
        }
        if meta.len() > MAX_MAILBOX_MESSAGE_BYTES as u64 {
            match std::fs::remove_file(&path) {
                Ok(()) => {
                    removed_count += 1;
                    log::warn!("Aşırı büyük posta kutusu mesajı reddedildi.");
                }
                Err(err) => {
                    log::warn!("Aşırı büyük posta kutusu mesajı kaldırılamadı: {err}");
                }
            }
            continue;
        }

        let read_res = (|| -> Result<Vec<u8>, String> {
            let file = File::open(&path).map_err(|e| e.to_string())?;
            let fmeta = file.metadata().map_err(|e| e.to_string())?;
            if !fmeta.file_type().is_file() || fmeta.len() > MAX_MAILBOX_MESSAGE_BYTES as u64 {
                return Err("Geçersiz mesaj dosyası".to_string());
            }
            let mut buf = Vec::new();
            file.take(MAX_MAILBOX_MESSAGE_BYTES as u64 + 1)
                .read_to_end(&mut buf)
                .map_err(|e| e.to_string())?;
            Ok(buf)
        })();

        // Dosya tanıtıcısı kapandıktan sonra mesajı kaldır (Windows kilit uyumu).
        // Silinemeyen dosya aynı eylemi sonsuza dek tekrar çalıştırmasın diye işlenmez.
        if let Err(err) = std::fs::remove_file(&path) {
            log::warn!("Posta kutusu mesajı kaldırılamadı; tekrar çalıştırılmadan atlandı: {err}");
            continue;
        }
        removed_count += 1;

        let Ok(bytes) = read_res else {
            log::warn!("Posta kutusu mesajı okunamadı.");
            continue;
        };
        match parse_and_validate_message(&bytes, now) {
            Ok(action) => actions.push(action),
            Err(err) => log::warn!("Geçersiz posta kutusu mesajı atıldı: {err}"),
        }
    }

    // İlerleme (kaldırılan dosya sayısı > 0) yoksa asla has_more = true dönme.
    let has_more = removed_count > 0 && has_remaining;
    MailboxDrainResult { actions, has_more }
}

/// Posta kutusundaki geçerli ve güncel mesajları sırayla okuyup tüketir.
/// Hatalı, süresi dolmuş, aşırı büyük veya sembolik bağ girdileri güvenli biçimde elenir.
pub fn drain_mailbox(mailbox_dir: &Path, now: u64) -> Vec<InstanceAction> {
    drain_mailbox_batch(mailbox_dir, now).actions
}

fn action_from_raw_url(raw_url: Option<&str>) -> Result<InstanceAction, String> {
    match raw_url.map(str::trim).filter(|s| !s.is_empty()) {
        Some(url) => Ok(InstanceAction::OpenUrl {
            // Local files can only be opened on initial launch. Message encoding
            // always validates the URL again and rejects file: for forwarding.
            url: if url.starts_with("file://") {
                url.to_owned()
            } else {
                validate_forwarded_url(url)?
            },
        }),
        None => Ok(InstanceAction::Activate),
    }
}

fn acquire_or_forward_with_wait(
    profile_dir: &Path,
    action: &InstanceAction,
    wait_timeout: Duration,
) -> Result<LaunchOutcome, String> {
    ensure_dir(profile_dir, false)?;
    let lock_path = profile_dir.join(INSTANCE_LOCK_FILENAME);
    let mailbox_dir = profile_dir.join(INSTANCE_MAILBOX_DIRNAME);

    if let Some(lock_file) = try_acquire_lock_file(&lock_path)? {
        ensure_dir(&mailbox_dir, true)?;
        return Ok(LaunchOutcome::Primary(InstanceLock {
            _lock_file: lock_file,
            profile_dir: profile_dir.to_path_buf(),
            mailbox_dir,
        }));
    }

    let msg_path = write_mailbox_message_at(&mailbox_dir, action, now_secs())?;
    let deadline = std::time::Instant::now() + wait_timeout;
    loop {
        if !msg_path.exists() {
            return Ok(LaunchOutcome::Forwarded);
        }
        // Önceki birincil süreç mesajı tüketmeden kapandıysa kilidi devral.
        if let Some(lock_file) = try_acquire_lock_file(&lock_path)? {
            let _ = std::fs::remove_file(&msg_path);
            ensure_dir(&mailbox_dir, true)?;
            return Ok(LaunchOutcome::Primary(InstanceLock {
                _lock_file: lock_file,
                profile_dir: profile_dir.to_path_buf(),
                mailbox_dir,
            }));
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return Ok(LaunchOutcome::Forwarded);
        }
        std::thread::sleep(SECONDARY_WAIT_STEP.min(deadline - now));
    }
}

/// `Browser::new()` çağrısından önce profil başına tek-yazıcı kilidini alır.
/// Profil zaten açıksa güvenli eylemi çalışan örneğin posta kutusuna bırakır.
pub fn acquire_or_forward_for_profile_path(
    profile_path: &Path,
    raw_url: Option<&str>,
) -> Result<LaunchOutcome, String> {
    let profile_dir = profile_dir_for_path(profile_path);
    let action = action_from_raw_url(raw_url)?;
    acquire_or_forward_with_wait(&profile_dir, &action, SECONDARY_WAIT_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempProfileDir {
        dir: PathBuf,
    }

    impl TempProfileDir {
        fn new(name: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "oxibrowser-instance-test-{name}-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }

        fn profile_path(&self) -> PathBuf {
            self.dir.join("profile.json")
        }
    }

    impl Drop for TempProfileDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn single_writer_forwards_url_and_activate_and_releases_on_drop() {
        let tmp = TempProfileDir::new("single_writer");
        let path = tmp.profile_path();

        let first = acquire_or_forward_with_wait(
            &tmp.dir,
            &InstanceAction::OpenUrl {
                url: "about:settings".to_string(),
            },
            Duration::from_millis(40),
        )
        .unwrap();
        let lock = match first {
            LaunchOutcome::Primary(lock) => lock,
            LaunchOutcome::Forwarded => panic!("ilk örnek birincil olmalı"),
        };

        let second = acquire_or_forward_with_wait(
            &tmp.dir,
            &InstanceAction::OpenUrl {
                url: "about:history".to_string(),
            },
            Duration::from_millis(40),
        )
        .unwrap();
        assert!(matches!(second, LaunchOutcome::Forwarded));

        let third = acquire_or_forward_with_wait(
            &tmp.dir,
            &InstanceAction::Activate,
            Duration::from_millis(40),
        )
        .unwrap();
        assert!(matches!(third, LaunchOutcome::Forwarded));

        let drained = lock.drain_messages();
        assert_eq!(
            drained,
            vec![
                InstanceAction::OpenUrl {
                    url: "about:history".to_string()
                },
                InstanceAction::Activate,
            ]
        );
        assert!(lock.drain_messages().is_empty());

        drop(lock);

        let restarted =
            acquire_or_forward_for_profile_path(&path, Some("about:bookmarks")).unwrap();
        assert!(matches!(restarted, LaunchOutcome::Primary(_)));
    }

    #[test]
    fn local_files_are_never_forwarded() {
        let p = TempProfileDir::new("local_file");
        let path = p.profile_path();
        let url = Some("file:///tmp/index.html");
        let first = acquire_or_forward_for_profile_path(&path, url).unwrap();
        assert!(matches!(first, LaunchOutcome::Primary(_)));
        assert!(acquire_or_forward_for_profile_path(&path, url).is_err());
    }

    #[test]
    fn distinct_profiles_stay_independent() {
        let p1 = TempProfileDir::new("indep_a");
        let p2 = TempProfileDir::new("indep_b");

        let l1 =
            match acquire_or_forward_for_profile_path(&p1.profile_path(), Some("about:settings"))
                .unwrap()
            {
                LaunchOutcome::Primary(lock) => lock,
                LaunchOutcome::Forwarded => panic!("profil 1 birincil olmalı"),
            };
        let l2 =
            match acquire_or_forward_for_profile_path(&p2.profile_path(), Some("about:history"))
                .unwrap()
            {
                LaunchOutcome::Primary(lock) => lock,
                LaunchOutcome::Forwarded => panic!("profil 2 bağımsız olarak birincil olmalı"),
            };

        let fwd_p2 = acquire_or_forward_with_wait(
            &p2.dir,
            &InstanceAction::Activate,
            Duration::from_millis(30),
        )
        .unwrap();
        assert!(matches!(fwd_p2, LaunchOutcome::Forwarded));
        assert!(l1.drain_messages().is_empty());
        assert_eq!(l2.drain_messages(), vec![InstanceAction::Activate]);
    }

    #[test]
    fn concurrent_startup_elects_single_primary_and_keeps_all_forwarded_urls() {
        let tmp = TempProfileDir::new("concurrent_race");
        let dir = Arc::new(tmp.dir.clone());
        let workers = 8usize;
        let barrier = Arc::new(Barrier::new(workers));

        let handles: Vec<_> = (0..workers)
            .map(|i| {
                let dir = Arc::clone(&dir);
                let barrier = Arc::clone(&barrier);
                let url = if i == 0 {
                    "about:settings".to_string()
                } else {
                    format!("https://example.com/tab-{i}")
                };
                std::thread::spawn(move || {
                    barrier.wait();
                    let action = InstanceAction::OpenUrl { url: url.clone() };
                    let outcome =
                        acquire_or_forward_with_wait(&dir, &action, Duration::from_millis(80))
                            .expect("concurrent launch ok");
                    (url, outcome)
                })
            })
            .collect();

        let mut primaries = Vec::new();
        let mut forwarded_urls = Vec::new();
        for h in handles {
            match h.join().unwrap() {
                (url, LaunchOutcome::Primary(lock)) => primaries.push((url, lock)),
                (url, LaunchOutcome::Forwarded) => forwarded_urls.push(url),
            }
        }

        assert_eq!(primaries.len(), 1, "tam olarak bir örnek kilidi almalı");
        assert_eq!(forwarded_urls.len(), workers - 1);

        let (_, primary_lock) = primaries.pop().unwrap();
        let mut received: Vec<String> = primary_lock
            .drain_messages()
            .into_iter()
            .map(|a| match a {
                InstanceAction::OpenUrl { url } => url,
                InstanceAction::Activate => panic!("beklenmeyen activate"),
            })
            .collect();
        forwarded_urls.sort();
        received.sort();
        assert_eq!(received, forwarded_urls);
    }

    #[test]
    fn shutdown_race_promotes_secondary_without_duplicating_own_message() {
        let tmp = TempProfileDir::new("shutdown_race");
        let primary = match acquire_or_forward_with_wait(
            &tmp.dir,
            &InstanceAction::Activate,
            Duration::from_millis(20),
        )
        .unwrap()
        {
            LaunchOutcome::Primary(lock) => lock,
            LaunchOutcome::Forwarded => panic!("ilk örnek birincil olmalı"),
        };

        let dir = tmp.dir.clone();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(45));
            drop(primary);
        });

        let outcome = acquire_or_forward_with_wait(
            &dir,
            &InstanceAction::OpenUrl {
                url: "about:history".to_string(),
            },
            Duration::from_millis(500),
        )
        .unwrap();
        releaser.join().unwrap();

        match outcome {
            LaunchOutcome::Primary(new_lock) => {
                assert!(new_lock.drain_messages().is_empty());
            }
            LaunchOutcome::Forwarded => panic!("kilit bırakılınca ikincil devralmalı"),
        }
    }

    #[test]
    fn validates_urls_and_rejects_privileged_or_malformed_messages() {
        assert_eq!(
            validate_forwarded_url("about:history").unwrap(),
            "about:history"
        );
        assert_eq!(
            validate_forwarded_url("ABOUT:SETTINGS").unwrap(),
            "about:settings"
        );
        assert_eq!(
            validate_forwarded_url("https://example.com/a?b=1").unwrap(),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            validate_forwarded_url("http://127.0.0.1:8080/").unwrap(),
            "http://127.0.0.1:8080/"
        );

        for rejected in [
            "",
            "javascript:alert(1)",
            "data:text/html,hi",
            "file:///C:/Windows/win.ini",
            "vbscript:msgbox(1)",
            "chrome://settings",
            "about:clear-history-all",
            "about:delete-password-0",
            "about:profile-retry",
            "about:profile-exit-request",
            "about:profile-exit-confirm",
            "about:profile-save",
            "about:action/ext-toggle/0",
            "about:adblock-toggle",
            "about:import-all-0",
            "about:sync-import-confirm",
            "https://example.com/\r\nbad",
        ] {
            assert!(
                validate_forwarded_url(rejected).is_err(),
                "{rejected} reddedilmeli"
            );
        }
        let too_long = format!(
            "https://example.com/{}",
            "a".repeat(MAX_FORWARDED_URL_BYTES)
        );
        assert!(validate_forwarded_url(&too_long).is_err());

        let now = now_secs();
        let bad_payloads = [
            serde_json::json!({"version": 99, "action": {"kind": "activate"}, "created_at_secs": now}),
            serde_json::json!({"version": 1, "action": {"kind": "activate", "url": "about:history"}, "created_at_secs": now}),
            serde_json::json!({"version": 1, "action": {"kind": "open-url", "url": "about:clear-history-all"}, "created_at_secs": now}),
            serde_json::json!({"version": 1, "action": {"kind": "exec", "cmd": "whoami"}, "created_at_secs": now}),
            serde_json::json!({"version": 1, "action": {"kind": "activate"}, "created_at_secs": now, "extra": true}),
            serde_json::json!({"version": 1, "action": {"kind": "activate"}, "created_at_secs": now.saturating_sub(MAILBOX_MAX_AGE_SECS + 5)}),
            serde_json::json!({"version": 1, "action": {"kind": "activate"}, "created_at_secs": now.saturating_add(MAILBOX_MAX_FUTURE_SKEW_SECS + 5)}),
        ];

        let tmp = TempProfileDir::new("mailbox_validation");
        let mailbox = tmp.dir.join(INSTANCE_MAILBOX_DIRNAME);
        std::fs::create_dir_all(&mailbox).unwrap();
        for (i, payload) in bad_payloads.iter().enumerate() {
            std::fs::write(
                mailbox.join(format!("req-{now:020}-{i:06}-0-deadbeef.json")),
                serde_json::to_vec(payload).unwrap(),
            )
            .unwrap();
        }
        // Yarım kalmış geçici dosya yok sayılmalı ve silinmemeli.
        let tmp_file = mailbox.join(".req-partial.json.tmp-1-1");
        std::fs::write(&tmp_file, b"{partial").unwrap();
        // Aşırı büyük mesaj reddedilip temizlenmeli.
        let huge_file = mailbox.join(format!("req-{now:020}-000099-0-huge.json"));
        std::fs::write(&huge_file, vec![b'x'; MAX_MAILBOX_MESSAGE_BYTES + 16]).unwrap();

        let good_path = write_mailbox_message_at(
            &mailbox,
            &InstanceAction::OpenUrl {
                url: "about:history".to_string(),
            },
            now,
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&mailbox).unwrap().permissions().mode() & 0o777;
            let file_mode = std::fs::metadata(&good_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
        let _ = good_path;

        let actions = drain_mailbox(&mailbox, now);
        assert_eq!(
            actions,
            vec![InstanceAction::OpenUrl {
                url: "about:history".to_string()
            }]
        );
        assert!(tmp_file.exists());
        assert!(!huge_file.exists());
    }

    fn make_test_shared(callback: MailboxWakeCallback) -> Arc<WatcherShared> {
        #[cfg(windows)]
        let stop_event = {
            unsafe { windows::Win32::System::Threading::CreateEventW(None, true, false, None) }
                .map(OwnedStopEvent)
                .expect("test stop event oluşturulabilmeli")
        };
        Arc::new(WatcherShared::new(
            callback,
            #[cfg(windows)]
            stop_event,
        ))
    }

    #[test]
    fn batch_drain_handles_twenty_five_and_exact_boundary_queues() {
        let tmp = TempProfileDir::new("batch_25");
        let mailbox = tmp.dir.join(INSTANCE_MAILBOX_DIRNAME);
        std::fs::create_dir_all(&mailbox).unwrap();
        let now = now_secs();

        let total = 25usize;
        let mut expected = Vec::with_capacity(total);
        for i in 0..total {
            let url = format!("https://example.com/msg-{i:02}");
            write_mailbox_message_at(
                &mailbox,
                &InstanceAction::OpenUrl { url: url.clone() },
                now,
            )
            .unwrap();
            expected.push(InstanceAction::OpenUrl { url });
        }

        let first = drain_mailbox_batch(&mailbox, now);
        assert_eq!(first.actions.len(), MAX_MESSAGES_PER_DRAIN);
        assert!(first.has_more);

        let second = drain_mailbox_batch(&mailbox, now);
        assert_eq!(second.actions.len(), total - MAX_MESSAGES_PER_DRAIN);
        assert!(!second.has_more);

        let mut received = first.actions;
        received.extend(second.actions);
        assert_eq!(received, expected);

        // Tam sınır (16 mesaj) sonrası has_more=false olmalı.
        for i in 0..MAX_MESSAGES_PER_DRAIN {
            write_mailbox_message_at(
                &mailbox,
                &InstanceAction::OpenUrl {
                    url: format!("https://example.com/boundary-{i:02}"),
                },
                now,
            )
            .unwrap();
        }
        let boundary = drain_mailbox_batch(&mailbox, now);
        assert_eq!(boundary.actions.len(), MAX_MESSAGES_PER_DRAIN);
        assert!(!boundary.has_more);

        // 32 mesaj (2 * 16) ilk turda has_more=true, ikinci turda has_more=false olmalı.
        for i in 0..(MAX_MESSAGES_PER_DRAIN * 2) {
            write_mailbox_message_at(
                &mailbox,
                &InstanceAction::OpenUrl {
                    url: format!("https://example.com/double-{i:02}"),
                },
                now,
            )
            .unwrap();
        }
        let d1 = drain_mailbox_batch(&mailbox, now);
        assert_eq!(d1.actions.len(), MAX_MESSAGES_PER_DRAIN);
        assert!(d1.has_more);
        let d2 = drain_mailbox_batch(&mailbox, now);
        assert_eq!(d2.actions.len(), MAX_MESSAGES_PER_DRAIN);
        assert!(!d2.has_more);
    }

    #[test]
    fn directories_do_not_starve_valid_messages_or_loop() {
        let tmp = TempProfileDir::new("dir_starvation");
        let mailbox = tmp.dir.join(INSTANCE_MAILBOX_DIRNAME);
        std::fs::create_dir_all(&mailbox).unwrap();
        let now = now_secs();

        // Geçerli mesajlardan önce sıralanan 30 adet dizin oluştur.
        for i in 0..30usize {
            std::fs::create_dir(mailbox.join(format!("req-00000000000000000000-{i:06}-0.json")))
                .unwrap();
        }
        // Desteklenen ortamlarda sembolik bağ da test et.
        #[cfg(windows)]
        let _ = std::os::windows::fs::symlink_file(
            tmp.dir.join("missing-target.json"),
            mailbox.join("req-00000000000000000000-000099-sym.json"),
        );

        let valid_url = "https://example.com/after-dirs".to_string();
        write_mailbox_message_at(
            &mailbox,
            &InstanceAction::OpenUrl {
                url: valid_url.clone(),
            },
            now.saturating_add(1),
        )
        .unwrap();

        let res = drain_mailbox_batch(&mailbox, now);
        assert_eq!(
            res.actions,
            vec![InstanceAction::OpenUrl { url: valid_url }]
        );
        assert!(!res.has_more);

        // Tekrar tarandığında ilerleme olmadığı için has_more=false kalmalı.
        let again = drain_mailbox_batch(&mailbox, now);
        assert!(again.actions.is_empty());
        assert!(!again.has_more);
    }

    #[test]
    fn valid_message_after_many_junk_dirs_is_drained_without_looping() {
        let tmp = TempProfileDir::new("many_junk_dirs");
        let mailbox = tmp.dir.join(INSTANCE_MAILBOX_DIRNAME);
        std::fs::create_dir_all(&mailbox).unwrap();
        let now = now_secs();

        // 1024'ten fazla alakasız çöp dizin olsa bile geçerli mesaj tüketilmeli.
        for i in 0..1100usize {
            std::fs::create_dir(mailbox.join(format!("junk-dir-{i:05}"))).unwrap();
        }
        let valid_url = "https://example.com/after-junk".to_string();
        write_mailbox_message_at(
            &mailbox,
            &InstanceAction::OpenUrl {
                url: valid_url.clone(),
            },
            now,
        )
        .unwrap();

        let res = drain_mailbox_batch(&mailbox, now);
        assert_eq!(
            res.actions,
            vec![InstanceAction::OpenUrl { url: valid_url }]
        );
        assert!(!res.has_more);

        let again = drain_mailbox_batch(&mailbox, now);
        assert!(again.actions.is_empty());
        assert!(!again.has_more);
    }

    #[cfg(windows)]
    #[test]
    fn locked_undeletable_file_does_not_repeat_action_or_loop() {
        use std::os::windows::fs::OpenOptionsExt;

        let tmp = TempProfileDir::new("locked_file");
        let mailbox = tmp.dir.join(INSTANCE_MAILBOX_DIRNAME);
        std::fs::create_dir_all(&mailbox).unwrap();
        let now = now_secs();

        let locked_path = write_mailbox_message_at(
            &mailbox,
            &InstanceAction::OpenUrl {
                url: "https://example.com/locked".to_string(),
            },
            now,
        )
        .unwrap();
        let huge_locked_path = mailbox.join(format!("req-{now:020}-000099-0-huge-locked.json"));
        std::fs::write(&huge_locked_path, vec![b'z'; MAX_MAILBOX_MESSAGE_BYTES + 32]).unwrap();

        // FILE_SHARE_READ (1): dosya okunabilir ama FILE_SHARE_DELETE olmadığı için silinemez.
        let _locked_handle = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&locked_path)
            .unwrap();
        let _huge_handle = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&huge_locked_path)
            .unwrap();

        let valid_url = "https://example.com/after-locked".to_string();
        write_mailbox_message_at(
            &mailbox,
            &InstanceAction::OpenUrl {
                url: valid_url.clone(),
            },
            now.saturating_add(1),
        )
        .unwrap();

        let first = drain_mailbox_batch(&mailbox, now);
        assert_eq!(
            first.actions,
            vec![InstanceAction::OpenUrl { url: valid_url }]
        );
        assert!(!first.has_more);

        // İkinci taramada kilitli dosya aynı eylemi yeniden çalıştırmamalı ve has_more=false dönmeli.
        let second = drain_mailbox_batch(&mailbox, now);
        assert!(second.actions.is_empty());
        assert!(!second.has_more);
        assert!(locked_path.exists());
        assert!(huge_locked_path.exists());
    }

    #[test]
    fn watch_loop_rearms_before_notify_and_propagates_errors() {
        let log = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let cb_log = Arc::clone(&log);
        let shared = make_test_shared(Arc::new(move || {
            cb_log.lock().unwrap().push("notify");
        }));

        let mut step = 0usize;
        let rearm_log = Arc::clone(&log);
        let shared_for_wait = Arc::clone(&shared);
        run_watch_loop(
            &shared,
            || {
                step += 1;
                match step {
                    1 => WatchEvent::Change,
                    2 => {
                        shared_for_wait.clear_pending();
                        WatchEvent::Change
                    }
                    _ => WatchEvent::Stop,
                }
            },
            || {
                rearm_log.lock().unwrap().push("rearm");
                Ok(())
            },
        );
        assert_eq!(*log.lock().unwrap(), vec!["rearm", "notify", "rearm", "notify"]);
        assert!(!shared.has_failed());

        // Wait error -> failed=true ve UI uyandırma çağrısı.
        let err_wakes = Arc::new(AtomicU64::new(0));
        let err_wakes_cb = Arc::clone(&err_wakes);
        let err_shared = make_test_shared(Arc::new(move || {
            err_wakes_cb.fetch_add(1, Ordering::SeqCst);
        }));
        run_watch_loop(
            &err_shared,
            || WatchEvent::Error("simüle wait hatası".to_string()),
            || Ok(()),
        );
        assert!(err_shared.has_failed());
        assert_eq!(err_wakes.load(Ordering::SeqCst), 1);

        // Rearm (FindNextChangeNotification) error -> failed=true ve UI uyandırma çağrısı.
        let rearm_wakes = Arc::new(AtomicU64::new(0));
        let rearm_wakes_cb = Arc::clone(&rearm_wakes);
        let rearm_shared = make_test_shared(Arc::new(move || {
            rearm_wakes_cb.fetch_add(1, Ordering::SeqCst);
        }));
        run_watch_loop(
            &rearm_shared,
            || WatchEvent::Change,
            || Err("simüle rearm hatası".to_string()),
        );
        assert!(rearm_shared.has_failed());
        assert_eq!(rearm_wakes.load(Ordering::SeqCst), 1);

        // Stop isteği sonrası rearm veya notify çağrılmaz.
        let stop_called = Arc::new(AtomicBool::new(false));
        let stop_called_cb = Arc::clone(&stop_called);
        let stop_shared = make_test_shared(Arc::new(move || {
            stop_called_cb.store(true, Ordering::SeqCst);
        }));
        stop_shared.stop_requested.store(true, Ordering::SeqCst);
        let mut rearm_called = false;
        run_watch_loop(
            &stop_shared,
            || WatchEvent::Change,
            || {
                rearm_called = true;
                Ok(())
            },
        );
        assert!(!rearm_called);
        assert!(!stop_called.load(Ordering::SeqCst));
    }

    #[test]
    fn notify_failure_wakes_ui_even_when_pending_is_already_true() {
        let wakes = Arc::new(AtomicU64::new(0));
        let wakes_cb = Arc::clone(&wakes);
        let shared = make_test_shared(Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::SeqCst);
        }));
        shared.pending.store(true, Ordering::SeqCst);
        run_watch_loop(
            &shared,
            || WatchEvent::Error("pending=true sırasında hata".to_string()),
            || Ok(()),
        );
        assert!(shared.has_failed());
        assert!(shared.pending.load(Ordering::SeqCst));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);

        let rearm_wakes = Arc::new(AtomicU64::new(0));
        let rearm_wakes_cb = Arc::clone(&rearm_wakes);
        let rearm_shared = make_test_shared(Arc::new(move || {
            rearm_wakes_cb.fetch_add(1, Ordering::SeqCst);
        }));
        rearm_shared.pending.store(true, Ordering::SeqCst);
        run_watch_loop(
            &rearm_shared,
            || WatchEvent::Change,
            || Err("pending=true sırasında rearm hatası".to_string()),
        );
        assert!(rearm_shared.has_failed());
        assert!(rearm_shared.pending.load(Ordering::SeqCst));
        assert_eq!(rearm_wakes.load(Ordering::SeqCst), 1);

        // stop_requested=true iken notify_failure callback çağırmamalı.
        let stopped_wakes = Arc::new(AtomicU64::new(0));
        let stopped_wakes_cb = Arc::clone(&stopped_wakes);
        let stopped_shared = make_test_shared(Arc::new(move || {
            stopped_wakes_cb.fetch_add(1, Ordering::SeqCst);
        }));
        stopped_shared.pending.store(true, Ordering::SeqCst);
        stopped_shared.stop_requested.store(true, Ordering::SeqCst);
        stopped_shared.notify_failure();
        assert!(stopped_shared.has_failed());
        assert_eq!(stopped_wakes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stop_does_not_deadlock_while_callback_is_running() {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let release_rx = Arc::new(Mutex::new(release_rx));
        let cb_slot_holder: Arc<Mutex<Option<Arc<WatcherShared>>>> = Arc::new(Mutex::new(None));
        let cb_holder_ref = Arc::clone(&cb_slot_holder);

        let shared = make_test_shared(Arc::new(move || {
            // Callback çalışırken WatcherShared.callback kilidi tutulmamalı.
            if let Some(ref s) = *cb_holder_ref.lock().unwrap() {
                assert!(
                    s.callback.try_lock().is_ok(),
                    "callback çalışırken mutex tutulmamalı"
                );
            }
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
        }));
        *cb_slot_holder.lock().unwrap() = Some(Arc::clone(&shared));

        let worker_shared = Arc::clone(&shared);
        let worker = std::thread::spawn(move || {
            worker_shared.notify_wake();
        });

        entered_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("callback başlamalı");

        let mut watcher = MailboxWatcher {
            shared: Arc::clone(&shared),
            thread: Some(worker),
        };
        let (stop_done_tx, stop_done_rx) = std::sync::mpsc::channel::<()>();
        let stopper = std::thread::spawn(move || {
            watcher.stop();
            let _ = stop_done_tx.send(());
        });

        // Callback henüz blokluyken stop() kilitlenmeden callback slot'unu temizleyebilmeli.
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        loop {
            let cleared = shared.stop_requested.load(Ordering::SeqCst)
                && shared.callback.try_lock().is_ok_and(|g| g.is_none());
            if cleared {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "callback blokluyken stop() callback slot'unu kilitlenmeden temizlemeli"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        // Callback serbest bırakıldığında stop() join ile temiz biçimde tamamlanmalı.
        release_tx.send(()).unwrap();
        stop_done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("stop() deadlock olmadan tamamlanmalı");
        stopper.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_watcher_wakes_fast_coalesces_scans_initial_and_stops_cleanly() {
        let tmp = TempProfileDir::new("win_watcher");
        let mailbox = tmp.dir.join(INSTANCE_MAILBOX_DIRNAME);
        std::fs::create_dir_all(&mailbox).unwrap();
        let now = now_secs();

        // İzleyici açılmadan önce bırakılan mesaj ilk taramada yakalanmalı.
        write_mailbox_message_at(
            &mailbox,
            &InstanceAction::OpenUrl {
                url: "https://example.com/before-watcher".to_string(),
            },
            now,
        )
        .unwrap();

        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let wake_count = Arc::new(AtomicU64::new(0));
        let wake_count_cb = Arc::clone(&wake_count);
        let mut watcher = MailboxWatcher::start(&mailbox, move || {
            wake_count_cb.fetch_add(1, Ordering::SeqCst);
            let _ = tx.send(());
        })
        .expect("Windows watcher başlamalı");

        // İlk tarama olayı beklemeden başlangıç mesajını tüketmeli.
        let initial = drain_mailbox_batch(&mailbox, now);
        assert_eq!(
            initial.actions,
            vec![InstanceAction::OpenUrl {
                url: "https://example.com/before-watcher".to_string()
            }]
        );
        assert!(!initial.has_more);
        // İlk mesaj silme bildiriminin oturmasını bekleyip ölçümü temiz başlat.
        std::thread::sleep(Duration::from_millis(50));
        watcher.clear_pending();
        while rx.try_recv().is_ok() {}
        let baseline_wakes = wake_count.load(Ordering::SeqCst);

        // Olay tabanlı uyanma 400ms polling aralığını beklemeden gerçekleşmeli.
        let start = std::time::Instant::now();
        write_mailbox_message_at(
            &mailbox,
            &InstanceAction::OpenUrl {
                url: "https://example.com/fast-wake".to_string(),
            },
            now,
        )
        .unwrap();
        rx.recv_timeout(Duration::from_millis(300))
            .expect("watcher 400ms beklemeden uyanmalı");
        let elapsed = start.elapsed();
        assert!(
            elapsed < MAILBOX_POLL_INTERVAL,
            "uyanma çok yavaş: {elapsed:?}"
        );

        // Coalescing: clear_pending çağrılmadan ardışık yazımlar tek bildirimde birleşmeli.
        for i in 0..8usize {
            write_mailbox_message_at(
                &mailbox,
                &InstanceAction::OpenUrl {
                    url: format!("https://example.com/coalesce-{i}"),
                },
                now,
            )
            .unwrap();
        }
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(wake_count.load(Ordering::SeqCst), baseline_wakes + 1);

        // clear_pending sonrası yeni yazım tekrar bildirim üretmeli.
        watcher.clear_pending();
        let drained = drain_mailbox_batch(&mailbox, now);
        assert_eq!(drained.actions.len(), 9);
        assert!(!drained.has_more);
        // Dosya silme bildiriminin oturması için kısa bekleyip kuyruğu sıfırla.
        std::thread::sleep(Duration::from_millis(50));
        watcher.clear_pending();
        while rx.try_recv().is_ok() {}
        let before_second_wake = wake_count.load(Ordering::SeqCst);

        write_mailbox_message_at(&mailbox, &InstanceAction::Activate, now).unwrap();
        rx.recv_timeout(Duration::from_millis(300))
            .expect("clear_pending sonrası ikinci uyanma gelmeli");
        assert_eq!(wake_count.load(Ordering::SeqCst), before_second_wake + 1);

        // Güvenli kapanış: stop sonrası callback çağrılmamalı ve deadlock olmamalı.
        let stop_started = std::time::Instant::now();
        watcher.stop();
        assert!(stop_started.elapsed() < Duration::from_millis(500));
        let wakes_at_stop = wake_count.load(Ordering::SeqCst);

        for _ in 0..5 {
            write_mailbox_message_at(&mailbox, &InstanceAction::Activate, now).unwrap();
        }
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(wake_count.load(Ordering::SeqCst), wakes_at_stop);
        // Tekrar stop idempotent olmalı.
        watcher.stop();
    }

    #[cfg(windows)]
    #[test]
    fn windows_watcher_setup_fails_on_missing_dir_or_file() {
        let tmp = TempProfileDir::new("win_watcher_fail");
        let missing = tmp.dir.join("does-not-exist");
        assert!(MailboxWatcher::start(&missing, || {}).is_err());

        let file_path = tmp.dir.join("not-a-dir.txt");
        std::fs::write(&file_path, b"hello").unwrap();
        assert!(MailboxWatcher::start(&file_path, || {}).is_err());
    }
}
