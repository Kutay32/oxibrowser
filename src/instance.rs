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
use std::sync::atomic::{AtomicU64, Ordering};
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

/// Posta kutusundaki geçerli ve güncel mesajları sırayla okuyup tüketir.
/// Hatalı, süresi dolmuş, aşırı büyük veya sembolik bağ girdileri güvenli biçimde elenir.
pub fn drain_mailbox(mailbox_dir: &Path, now: u64) -> Vec<InstanceAction> {
    let Ok(dir_meta) = std::fs::symlink_metadata(mailbox_dir) else {
        return Vec::new();
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        log::warn!(
            "Güvensiz posta kutusu dizini atlandı: {}",
            mailbox_dir.display()
        );
        return Vec::new();
    }

    let Ok(entries) = std::fs::read_dir(mailbox_dir) else {
        return Vec::new();
    };

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !is_mailbox_message_filename(&name) {
            continue;
        }
        files.push((name, entry.path()));
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut actions = Vec::new();
    for (_, path) in files.into_iter().take(MAX_MESSAGES_PER_DRAIN) {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            log::warn!("Posta kutusundaki sembolik bağ veya özel dosya reddedildi.");
            continue;
        }
        if meta.len() > MAX_MAILBOX_MESSAGE_BYTES as u64 {
            let _ = std::fs::remove_file(&path);
            log::warn!("Aşırı büyük posta kutusu mesajı reddedildi.");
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
        let _ = std::fs::remove_file(&path);

        let Ok(bytes) = read_res else {
            log::warn!("Posta kutusu mesajı okunamadı.");
            continue;
        };
        match parse_and_validate_message(&bytes, now) {
            Ok(action) => actions.push(action),
            Err(err) => log::warn!("Geçersiz posta kutusu mesajı atıldı: {err}"),
        }
    }
    actions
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
}
