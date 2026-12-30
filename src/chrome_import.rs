//! Chrome / Edge yerel profil tespiti, salt-okunur SQLite geçmiş ve yer imi içe aktarma.

use crate::browser::HistoryEntry;
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{types::Value, Connection, OpenFlags};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const MAX_CHROME_HISTORY_ROWS: usize = crate::browser::MAX_HISTORY_ENTRIES;
pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_URL_CHARS: usize = 2048;
pub const CHROME_OPEN_ERROR: &str = "Chrome açıkken okunamadı; Chrome'u kapatıp tekrar deneyin";
const CHROME_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;
const TEMP_DIR_MAX_RETRIES: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserProfile {
    pub browser: &'static str,
    pub dir_name: String,
    pub display_name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportActionKind {
    History,
    Bookmarks,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HistoryImportReport {
    pub added: usize,
    pub skipped: usize,
    pub evicted_existing: usize,
    pub skipped_over_limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportStats {
    pub browser: String,
    pub profile_name: String,
    pub history_added: usize,
    pub history_skipped: usize,
    pub history_evicted_existing: usize,
    pub history_skipped_over_limit: usize,
    pub bookmarks_added: usize,
    pub bookmarks_skipped: usize,
}

impl ImportStats {
    pub fn history_retention_note(&self) -> String {
        if self.history_evicted_existing == 0 && self.history_skipped_over_limit == 0 {
            return String::new();
        }
        format!(
            " (ortak {} kayıt sınırı: {} eski kayıt çıkarıldı, {} içe aktarılan kayıt sınır nedeniyle atlandı)",
            MAX_CHROME_HISTORY_ROWS, self.history_evicted_existing, self.history_skipped_over_limit
        )
    }

    pub fn summary_message(&self, kind: ImportActionKind) -> String {
        let retention_note = self.history_retention_note();
        match kind {
            ImportActionKind::History => format!(
                "{} — {}: {} geçmiş kaydı eklendi, {} atlandı.{retention_note}",
                self.browser, self.profile_name, self.history_added, self.history_skipped
            ),
            ImportActionKind::Bookmarks => format!(
                "{} — {}: {} yer imi eklendi, {} atlandı.",
                self.browser, self.profile_name, self.bookmarks_added, self.bookmarks_skipped
            ),
            ImportActionKind::All => format!(
                "{} — {}: {} geçmiş ({} atlandı) ve {} yer imi ({} atlandı) içe aktarıldı.{retention_note}",
                self.browser,
                self.profile_name,
                self.history_added,
                self.history_skipped,
                self.bookmarks_added,
                self.bookmarks_skipped
            ),
        }
    }
}

struct TempCopyDir {
    dir: PathBuf,
}

fn random_hex_128() -> std::io::Result<String> {
    let mut buf = [0u8; 16];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "RNG başarısız"))?;
    let mut hex = String::with_capacity(32);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn cleanup_temp_copy_dir(dir: &Path) -> std::io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::thread::sleep(std::time::Duration::from_millis(20));
            std::fs::remove_dir_all(dir)
        }
    }
}

impl TempCopyDir {
    fn new() -> std::io::Result<Self> {
        let base = std::env::temp_dir();
        for _ in 0..TEMP_DIR_MAX_RETRIES {
            let suffix = random_hex_128()?;
            let dir = base.join(format!("oxibrowser-chrome-import-{suffix}"));
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&dir) {
                Ok(()) => return Ok(Self { dir }),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "Benzersiz geçici içe aktarma dizini oluşturulamadı",
        ))
    }

    fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempCopyDir {
    fn drop(&mut self) {
        if let Err(err) = cleanup_temp_copy_dir(&self.dir) {
            log::warn!(
                "Geçici Chrome içe aktarma dizini temizlenemedi ({}): {}",
                self.dir.display(),
                err
            );
        }
    }
}

pub fn escape_html(text: &str) -> String {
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

pub fn is_chromium_profile_dir_name(name: &str) -> bool {
    if name == "Default" {
        return true;
    }
    if let Some(num) = name.strip_prefix("Profile ") {
        return !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn profile_sort_key(dir_name: &str) -> (u8, u64, &str) {
    if dir_name == "Default" {
        (0, 0, dir_name)
    } else if let Some(num) = dir_name
        .strip_prefix("Profile ")
        .and_then(|s| s.parse::<u64>().ok())
    {
        (1, num, dir_name)
    } else {
        (2, u64::MAX, dir_name)
    }
}

fn parse_local_state_display_names(local_state_path: &Path) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let Ok(content) = std::fs::read_to_string(local_state_path) else {
        return names;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&content) else {
        return names;
    };
    let Some(info_cache) = json
        .get("profile")
        .and_then(|p| p.get("info_cache"))
        .and_then(|c| c.as_object())
    else {
        return names;
    };
    for (dir_name, entry) in info_cache {
        // Yalnızca profil görünen adını oku; e-posta (user_name) asla saklanmaz/gösterilmez.
        let raw_name = entry
            .get("name")
            .and_then(|v| v.as_str())
            .or_else(|| entry.get("shortcut_name").and_then(|v| v.as_str()))
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.contains('@'));
        if let Some(clean_name) = raw_name {
            names.insert(dir_name.clone(), clean_name.to_string());
        }
    }
    names
}

pub fn detect_profiles_in_user_data_dir(
    browser: &'static str,
    user_data_dir: &Path,
) -> Vec<BrowserProfile> {
    if !user_data_dir.is_dir() {
        return Vec::new();
    }
    let display_names = parse_local_state_display_names(&user_data_dir.join("Local State"));
    let Ok(entries) = std::fs::read_dir(user_data_dir) else {
        return Vec::new();
    };
    let mut profiles = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Some(dir_name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !is_chromium_profile_dir_name(&dir_name) {
            continue;
        }
        let display_name = display_names
            .get(&dir_name)
            .cloned()
            .unwrap_or_else(|| dir_name.clone());
        profiles.push(BrowserProfile {
            browser,
            dir_name,
            display_name,
            path: entry.path(),
        });
    }
    profiles.sort_by(|a, b| profile_sort_key(&a.dir_name).cmp(&profile_sort_key(&b.dir_name)));
    profiles
}

pub fn detect_chromium_profiles() -> Vec<BrowserProfile> {
    let mut candidates: Vec<(&'static str, PathBuf)> = Vec::new();
    #[cfg(target_os = "windows")]
    if let Some(local) = dirs::data_local_dir() {
        candidates.push(("Chrome", local.join("Google").join("Chrome").join("User Data")));
        candidates.push(("Edge", local.join("Microsoft").join("Edge").join("User Data")));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = dirs::home_dir() {
        let app_support = home.join("Library").join("Application Support");
        candidates.push(("Chrome", app_support.join("Google").join("Chrome")));
        candidates.push(("Edge", app_support.join("Microsoft Edge")));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(config) = dirs::config_dir() {
        candidates.push(("Chrome", config.join("google-chrome")));
        candidates.push(("Edge", config.join("microsoft-edge")));
    }

    let mut all = Vec::new();
    for (browser, base_dir) in candidates {
        all.extend(detect_profiles_in_user_data_dir(browser, &base_dir));
    }
    all
}

pub fn chrome_time_to_unix_secs(chrome_micros: i64) -> u64 {
    if chrome_micros <= 0 {
        return 0;
    }
    (chrome_micros / 1_000_000)
        .saturating_sub(CHROME_EPOCH_OFFSET_SECS)
        .max(0) as u64
}

pub fn is_safe_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.len() <= max_chars {
        text.to_string()
    } else {
        text.chars().take(max_chars).collect()
    }
}

fn sqlite_ro_immutable_uri(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    let normalized = raw.replace('\\', "/");
    let mut encoded = String::with_capacity(normalized.len() + 16);
    for ch in normalized.chars() {
        match ch {
            '%' => encoded.push_str("%25"),
            '?' => encoded.push_str("%3F"),
            '#' => encoded.push_str("%23"),
            ' ' => encoded.push_str("%20"),
            _ => encoded.push(ch),
        }
    }
    let prefix = if encoded.starts_with('/') {
        "file://"
    } else {
        "file:///"
    };
    Some(format!("{prefix}{encoded}?mode=ro&immutable=1"))
}

fn query_history_rows(conn: &Connection) -> rusqlite::Result<Vec<(String, String, u64)>> {
    let mut stmt = conn.prepare(
        "SELECT url, title, last_visit_time FROM urls WHERE hidden = 0 ORDER BY last_visit_time DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([MAX_CHROME_HISTORY_ROWS as i64], |row| {
        let url: Option<String> = row.get(0)?;
        let title: Option<String> = row.get(1)?;
        let raw_time: Value = row.get(2)?;
        let visited_at = match raw_time {
            Value::Integer(t) => chrome_time_to_unix_secs(t),
            _ => 0,
        };
        Ok((url.unwrap_or_default(), title.unwrap_or_default(), visited_at))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn read_history_rows_from_db(history_path: &Path) -> Result<Vec<(String, String, u64)>, String> {
    let wal_src = PathBuf::from(format!("{}-wal", history_path.display()));
    let has_nonempty_wal = wal_src.metadata().map(|m| m.len() > 0).unwrap_or(false);

    if !has_nonempty_wal {
        if let Some(uri) = sqlite_ro_immutable_uri(history_path) {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            if let Ok(conn) = Connection::open_with_flags(&uri, flags) {
                if let Ok(rows) = query_history_rows(&conn) {
                    return Ok(rows);
                }
            }
        }
    }

    if !history_path.is_file() {
        return Err(CHROME_OPEN_ERROR.to_string());
    }

    let temp_dir = TempCopyDir::new().map_err(|_| CHROME_OPEN_ERROR.to_string())?;
    let temp_history = temp_dir.path().join("History");
    std::fs::copy(history_path, &temp_history).map_err(|_| CHROME_OPEN_ERROR.to_string())?;

    if wal_src.is_file() {
        std::fs::copy(&wal_src, temp_dir.path().join("History-wal"))
            .map_err(|_| CHROME_OPEN_ERROR.to_string())?;
    }

    let conn = Connection::open(&temp_history).map_err(|_| CHROME_OPEN_ERROR.to_string())?;
    query_history_rows(&conn).map_err(|_| CHROME_OPEN_ERROR.to_string())
}

pub fn import_chrome_history_from_path_with_report<H>(
    history_path: &Path,
    existing_history: &mut H,
) -> Result<HistoryImportReport, String>
where
    H: AsRef<[HistoryEntry]> + Default + IntoIterator<Item = HistoryEntry> + Extend<HistoryEntry>,
{
    let rows = read_history_rows_from_db(history_path)?;
    let mut existing_urls: HashSet<String> =
        existing_history.as_ref().iter().map(|e| e.url.clone()).collect();
    let mut accepted = Vec::new();
    let mut skipped = 0usize;

    for (raw_url, raw_title, visited_at) in rows {
        let trimmed_url = raw_url.trim();
        if !is_safe_http_url(trimmed_url) {
            skipped += 1;
            continue;
        }
        let capped_url = truncate_chars(trimmed_url, MAX_URL_CHARS);
        if existing_urls.contains(&capped_url) {
            skipped += 1;
            continue;
        }
        let trimmed_title = raw_title.trim();
        let capped_title = if trimmed_title.is_empty() {
            capped_url.clone()
        } else {
            truncate_chars(trimmed_title, MAX_TITLE_CHARS)
        };
        existing_urls.insert(capped_url.clone());
        accepted.push(HistoryEntry {
            title: capped_title,
            url: capped_url,
            visited_at,
        });
    }

    let accepted_count = accepted.len();
    if accepted_count == 0 {
        return Ok(HistoryImportReport {
            added: 0,
            skipped,
            evicted_existing: 0,
            skipped_over_limit: 0,
        });
    }

    // Sorgu DESC döner; eski -> yeni kronolojik sırayı ve ortak saklama sınırını birlikte uygula.
    accepted.reverse();
    let mut combined: Vec<(bool, HistoryEntry)> =
        Vec::with_capacity(existing_history.as_ref().len().saturating_add(accepted_count));
    combined.extend(std::mem::take(existing_history).into_iter().map(|entry| (false, entry)));
    combined.extend(accepted.into_iter().map(|entry| (true, entry)));
    combined.sort_by_key(|(_, e)| e.visited_at);

    let mut evicted_existing = 0usize;
    let mut skipped_over_limit = 0usize;
    if combined.len() > MAX_CHROME_HISTORY_ROWS {
        let extra = combined.len() - MAX_CHROME_HISTORY_ROWS;
        for (is_imported, _) in combined.drain(0..extra) {
            if is_imported {
                skipped_over_limit += 1;
            } else {
                evicted_existing += 1;
            }
        }
    }

    existing_history.extend(combined.into_iter().map(|(_, entry)| entry));
    let added = accepted_count.saturating_sub(skipped_over_limit);
    skipped = skipped.saturating_add(skipped_over_limit);

    Ok(HistoryImportReport {
        added,
        skipped,
        evicted_existing,
        skipped_over_limit,
    })
}

pub fn import_chrome_history_from_path<H>(
    history_path: &Path,
    existing_history: &mut H,
) -> Result<(usize, usize), String>
where
    H: AsRef<[HistoryEntry]> + Default + IntoIterator<Item = HistoryEntry> + Extend<HistoryEntry>,
{
    let report = import_chrome_history_from_path_with_report(history_path, existing_history)?;
    Ok((report.added, report.skipped))
}

pub fn parse_import_action_url(url: &str) -> Option<(ImportActionKind, usize)> {
    let (kind, idx_str) = if let Some(s) = url.strip_prefix("about:import-history-") {
        (ImportActionKind::History, s)
    } else if let Some(s) = url.strip_prefix("about:import-bookmarks-") {
        (ImportActionKind::Bookmarks, s)
    } else if let Some(s) = url.strip_prefix("about:import-all-") {
        (ImportActionKind::All, s)
    } else {
        return None;
    };
    if idx_str.is_empty() || !idx_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let idx = idx_str.parse::<usize>().ok()?;
    Some((kind, idx))
}

pub fn import_page_html(
    profiles: &[BrowserProfile],
    feedback: Option<(bool, &str)>,
    internal_nav_script: &str,
) -> String {
    let banner_html = match feedback {
        Some((true, msg)) => format!(
            r#"<div class="banner banner-ok">{}</div>"#,
            escape_html(msg)
        ),
        Some((false, msg)) => format!(
            r#"<div class="banner banner-err">{}</div>"#,
            escape_html(msg)
        ),
        None => String::new(),
    };

    let profiles_html = if profiles.is_empty() {
        r#"
        <div class="empty-card">
            <strong>Bilgisayarınızda Chrome veya Edge profili bulunamadı.</strong>
            <p>Yerel tarayıcı profili tespit edilemedi. Yedeklenmiş yer imleri veya profil verisi için <a href="about:import-bookmarks">klasik yer imi aktarıcıyı</a> ya da <a href="about:sync">about:sync</a> sayfasını kullanabilirsiniz.</p>
        </div>
        "#
        .to_string()
    } else {
        let mut list = String::from(r#"<ul class="profile-list">"#);
        for (idx, profile) in profiles.iter().enumerate() {
            let label = format!("{} — {}", profile.browser, profile.display_name);
            list.push_str(&format!(
                r#"
                <li class="profile-row">
                    <div class="profile-meta">
                        <strong>{label}</strong>
                        <small>{dir_name}</small>
                    </div>
                    <div class="action-links">
                        <a class="action-btn" href="about:import-history-{idx}">Geçmişi İçe Aktar</a>
                        <a class="action-btn" href="about:import-bookmarks-{idx}">Yer İmlerini İçe Aktar</a>
                        <a class="action-btn action-primary" href="about:import-all-{idx}">Hepsini İçe Aktar</a>
                    </div>
                </li>
                "#,
                label = escape_html(&label),
                dir_name = escape_html(&profile.dir_name),
                idx = idx,
            ));
        }
        list.push_str("</ul>");
        list
    };

    format!(
        r#"<!DOCTYPE html>
<html>
<head>
    <meta charset="utf-8">
    <title>Tarayıcıdan İçe Aktar</title>
    <style>
        {base_css}
        .banner {{ padding: 11px 14px; border-radius: 8px; font-size: 13.5px; margin-bottom: 16px; border: 1px solid #cbd5e1; }}
        .banner-ok {{ background: #f0fdf4; border-color: #86efac; color: #166534; }}
        .banner-err {{ background: #fef2f2; border-color: #fca5a5; color: #991b1b; }}
        .notice-box {{ background: #fffbeb; border: 1px solid #fde68a; color: #78350f; border-radius: 8px; padding: 12px 16px; margin-bottom: 18px; font-size: 13.5px; line-height: 1.5; }}
        .notice-box a {{ color: #0f766e; font-weight: 700; }}
        .empty-card {{ background: #ffffff; border: 1px solid #d7dee8; border-radius: 8px; padding: 18px 20px; }}
        .empty-card p {{ margin: 8px 0 0 0; }}
        .profile-row {{ display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; }}
        .profile-meta strong {{ color: #0f172a; font-size: 15px; }}
        .action-links {{ display: flex; flex-wrap: wrap; gap: 8px; }}
        .action-btn {{ display: inline-block; padding: 7px 12px; border-radius: 6px; border: 1px solid #cbd5e1; background: #f8fafc; color: #0f172a; font-size: 12.5px; font-weight: 600; text-decoration: none; }}
        .action-btn:hover {{ background: #e2e8f0; text-decoration: none; }}
        .action-primary {{ background: #0f766e; border-color: #0f766e; color: #ffffff; }}
        .action-primary:hover {{ background: #115e59; color: #ffffff; }}
    </style>
</head>
<body>
    <main>
        <h1>Chrome ve Edge'den İçe Aktar</h1>
        <p>Geçmiş ve yer imlerinizi salt-okunur olarak OxiBrowser profilinize aktarın.</p>
        {banner_html}
        <div class="notice-box">
            Geçmiş saklama sınırı OxiBrowser genelinde en yeni {max_history} kayıttır; sınırı aşan en eski kayıtlar çıkarılır ve raporlanır. Çerezler, şifreler ve site izinleri aktarılmaz (Chrome bunları uygulama-bağlı şifreleme ile korur). Google hesabınıza OxiBrowser içinde tekrar giriş yapın:
            <a href="https://accounts.google.com/ServiceLogin?continue=https://www.google.com/">Google hesabına giriş yap</a>
        </div>
        {profiles_html}
        <div class="footer-links">
            <a href="about:history">Geçmiş</a>
            <a href="about:bookmarks">Yer İmleri</a>
            <a href="about:settings">Ayarlar</a>
            <a href="about:welcome">Ana Sayfa</a>
        </div>
    </main>
    {internal_nav_script}
</body>
</html>"#,
        base_css = crate::page_styles::list_page_css(),
        max_history = MAX_CHROME_HISTORY_ROWS,
        banner_html = banner_html,
        profiles_html = profiles_html,
        internal_nav_script = internal_nav_script,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::{Browser, ProfileStore};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TestTempDir {
        dir: PathBuf,
    }

    impl TestTempDir {
        fn new(name: &str) -> Self {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "oxibrowser-chrome-import-test-{name}-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::create_dir_all(&dir);
            Self { dir }
        }

        fn path(&self) -> &Path {
            &self.dir
        }

        fn browser(&self) -> Browser {
            Browser::with_profile(ProfileStore::load_from_path(self.dir.join("profile.json")))
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn create_synthetic_history_db(db_path: &Path, rows: &[(&str, &str, i64, i64)]) {
        let conn = Connection::open(db_path).expect("sqlite create");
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
        .expect("create urls table");
        for (url, title, last_visit_time, hidden) in rows {
            conn.execute(
                "INSERT INTO urls (url, title, visit_count, typed_count, last_visit_time, hidden) VALUES (?1, ?2, 1, 0, ?3, ?4)",
                rusqlite::params![url, title, last_visit_time, hidden],
            )
            .expect("insert url row");
        }
    }

    #[test]
    fn chrome_time_conversion_known_value_and_clamping() {
        // 13_000_000_000_000_000 µs -> 13_000_000_000 - 11_644_473_600 = 1_355_526_400
        assert_eq!(chrome_time_to_unix_secs(13_000_000_000_000_000), 1_355_526_400);
        assert_eq!(chrome_time_to_unix_secs(0), 0);
        assert_eq!(chrome_time_to_unix_secs(-500_000), 0);
        assert_eq!(chrome_time_to_unix_secs(1_000_000), 0);
        assert_eq!(chrome_time_to_unix_secs(i64::MIN), 0);
    }

    #[test]
    fn synthetic_sqlite_history_import_filters_caps_dedupes_and_orders() {
        let tmp = TestTempDir::new("history_sqlite");
        let db_path = tmp.path().join("History");
        let huge_title = "Başlık".repeat(60); // > 200 char
        let huge_url = format!("https://long.example/{}", "a".repeat(2200));

        create_synthetic_history_db(
            &db_path,
            &[
                ("chrome://settings", "Settings", 13_300_000_000_000_000, 0),
                ("javascript:alert(1)", "XSS", 13_300_000_000_000_000, 0),
                ("data:text/html,hi", "Data", 13_300_000_000_000_000, 0),
                ("file:///C:/Windows/win.ini", "File", 13_300_000_000_000_000, 0),
                ("about:blank", "About", 13_300_000_000_000_000, 0),
                ("view-source:https://example.com", "ViewSource", 13_300_000_000_000_000, 0),
                ("https://hidden.example/", "Hidden", 13_300_000_000_000_000, 1),
                ("https://existing.example/", "ExistingDup", 13_200_000_000_000_000, 0),
                ("https://older.example/", "Older", 13_000_000_000_000_000, 0),
                ("https://newer.example/", &huge_title, 13_400_000_000_000_000, 0),
                ("https://newer.example/", "BatchDup", 13_100_000_000_000_000, 0),
                (&huge_url, "", -999, 0),
            ],
        );

        let mut existing = vec![HistoryEntry {
            title: "Existing".to_string(),
            url: "https://existing.example/".to_string(),
            visited_at: 1_500_000_000,
        }];

        let (added, skipped) =
            import_chrome_history_from_path(&db_path, &mut existing).expect("history import ok");
        assert_eq!(added, 3);
        // 6 unsafe schemes + 1 existing dup + 1 batch dup = 8 skipped (hidden=1 SQL'de elenir)
        assert_eq!(skipped, 8);
        assert_eq!(existing.len(), 4);

        // Kronolojik artan sıra (sonraki indeks = daha yeni)
        assert_eq!(existing[0].url.len(), MAX_URL_CHARS);
        assert_eq!(existing[0].visited_at, 0);
        assert_eq!(existing[0].title.len(), MAX_URL_CHARS);
        assert_eq!(existing[1].url, "https://older.example/");
        assert_eq!(existing[1].visited_at, 1_355_526_400);
        assert_eq!(existing[2].url, "https://existing.example/");
        assert_eq!(existing[2].visited_at, 1_500_000_000);
        assert_eq!(existing[3].url, "https://newer.example/");
        assert_eq!(existing[3].title.chars().count(), MAX_TITLE_CHARS);
    }

    #[test]
    fn missing_history_file_returns_friendly_error() {
        let tmp = TestTempDir::new("missing_history");
        let missing = tmp.path().join("History");
        let mut history = Vec::new();
        let err = import_chrome_history_from_path(&missing, &mut history)
            .expect_err("eksik dosya dostça hata döndürmeli");
        assert_eq!(err, CHROME_OPEN_ERROR);
    }

    #[test]
    fn local_state_parsing_and_profile_detection_hide_emails() {
        let tmp = TestTempDir::new("profile_detect");
        let user_data = tmp.path().join("User Data");
        std::fs::create_dir_all(user_data.join("Default")).unwrap();
        std::fs::create_dir_all(user_data.join("Profile 1")).unwrap();
        std::fs::create_dir_all(user_data.join("Profile 2")).unwrap();
        std::fs::create_dir_all(user_data.join("System Profile")).unwrap();

        let local_state = serde_json::json!({
            "profile": {
                "info_cache": {
                    "Default": {
                        "name": "Kişi 1",
                        "user_name": "secret.person@gmail.com"
                    },
                    "Profile 1": {
                        "name": "alice@example.com",
                        "user_name": "alice@example.com"
                    }
                }
            }
        });
        std::fs::write(
            user_data.join("Local State"),
            serde_json::to_string(&local_state).unwrap(),
        )
        .unwrap();

        let detected = detect_profiles_in_user_data_dir("Chrome", &user_data);
        assert_eq!(detected.len(), 3);
        assert_eq!(detected[0].dir_name, "Default");
        assert_eq!(detected[0].display_name, "Kişi 1");
        assert_eq!(detected[1].dir_name, "Profile 1");
        // E-posta içeren ad gösterilmez/saklanmaz, dir_name'e düşer
        assert_eq!(detected[1].display_name, "Profile 1");
        assert_eq!(detected[2].dir_name, "Profile 2");
        assert_eq!(detected[2].display_name, "Profile 2");
    }

    #[test]
    fn about_import_html_escapes_malicious_display_name_and_empty_state() {
        let empty_html = import_page_html(&[], None, "");
        assert!(empty_html.contains("bulunamadı"));
        assert!(empty_html.contains("https://accounts.google.com/ServiceLogin?continue=https://www.google.com/"));

        let profiles = vec![BrowserProfile {
            browser: "Chrome",
            dir_name: "Profile <1>".to_string(),
            display_name: r#"<script>alert("xss")</script>"#.to_string(),
            path: PathBuf::from("C:\\fake"),
        }];
        let html = import_page_html(
            &profiles,
            Some((false, r#"<img src=x onerror=alert(1)>"#)),
            "",
        );
        assert!(!html.contains("<script>alert"));
        assert!(!html.contains("<img src=x"));
        assert!(html.contains("&lt;script&gt;alert(&quot;xss&quot;)&lt;/script&gt;"));
        assert!(html.contains("about:import-history-0"));
        assert!(html.contains("about:import-bookmarks-0"));
        assert!(html.contains("about:import-all-0"));
        assert!(html.contains("Çerezler, şifreler ve site izinleri aktarılmaz"));
    }

    #[test]
    fn import_action_index_parsing_and_bounds_check() {
        assert_eq!(
            parse_import_action_url("about:import-history-0"),
            Some((ImportActionKind::History, 0))
        );
        assert_eq!(
            parse_import_action_url("about:import-bookmarks-2"),
            Some((ImportActionKind::Bookmarks, 2))
        );
        assert_eq!(
            parse_import_action_url("about:import-all-12"),
            Some((ImportActionKind::All, 12))
        );
        assert_eq!(parse_import_action_url("about:import-history--1"), None);
        assert_eq!(parse_import_action_url("about:import-history-+1"), None);
        assert_eq!(
            parse_import_action_url("about:import-history-99999999999999999999999999999"),
            None
        );
        assert_eq!(parse_import_action_url("about:import-all-abc"), None);

        let tmp = TestTempDir::new("bounds_check");
        let prof_dir = tmp.path().join("Default");
        std::fs::create_dir_all(&prof_dir).unwrap();
        create_synthetic_history_db(
            &prof_dir.join("History"),
            &[("https://safe.example/", "Safe", 13_300_000_000_000_000, 0)],
        );
        let profiles = vec![BrowserProfile {
            browser: "Chrome",
            dir_name: "Default".to_string(),
            display_name: "Kişi 1".to_string(),
            path: prof_dir,
        }];

        let mut browser = tmp.browser();
        let (ok, _) =
            browser.handle_import_action_with_profiles("about:import-history-99", &profiles);
        assert!(!ok);
        assert!(browser.profile.data.history.is_empty());

        let (ok_neg, _) =
            browser.handle_import_action_with_profiles("about:import-all--1", &profiles);
        assert!(!ok_neg);
        assert!(browser.profile.data.history.is_empty());

        let (ok_valid, _) =
            browser.handle_import_action_with_profiles("about:import-history-0", &profiles);
        assert!(ok_valid);
        assert_eq!(browser.profile.data.history.len(), 1);
    }

    #[test]
    fn wal_fallback_reads_uncheckpointed_history_and_bookmarks_from_profile() {
        let tmp = TestTempDir::new("wal_fallback");
        let prof_dir = tmp.path().join("Default");
        std::fs::create_dir_all(&prof_dir).unwrap();
        let db_path = prof_dir.join("History");

        // WAL modunda açık bağlantı tut ve checkpoint yapma -> immutable=1 urls tablosunu göremez,
        // fallback History + History-wal kopyalayıp WAL'ı oynatarak veriyi okumalı.
        let conn = Connection::open(&db_path).expect("open wal db");
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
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
            INSERT INTO urls (url, title, last_visit_time, hidden)
            VALUES ('https://wal.example/', 'WAL Entry', 13300000000000000, 0);",
        )
        .unwrap();
        assert!(prof_dir.join("History-wal").is_file());

        let bm_json = r#"{
            "roots": {
                "bookmark_bar": {
                    "type": "folder",
                    "children": [
                        { "type": "url", "name": "Rust", "url": "https://www.rust-lang.org/" },
                        { "type": "url", "name": "Bad", "url": "javascript:alert(1)" }
                    ]
                }
            }
        }"#;
        std::fs::write(prof_dir.join("Bookmarks"), bm_json).unwrap();

        let profiles = vec![BrowserProfile {
            browser: "Edge",
            dir_name: "Default".to_string(),
            display_name: "İş".to_string(),
            path: prof_dir,
        }];
        let mut browser = tmp.browser();
        let (ok_all, msg) =
            browser.handle_import_action_with_profiles("about:import-all-0", &profiles);
        assert!(ok_all, "WAL fallback ve yer imleri başarılı olmalı: {msg}");
        assert_eq!(browser.profile.data.history.len(), 1);
        assert_eq!(browser.profile.data.history[0].url, "https://wal.example/");
        assert_eq!(browser.profile.data.bookmarks.len(), 1);
        assert_eq!(
            browser.profile.data.bookmarks[0].url,
            "https://www.rust-lang.org/"
        );
        drop(conn);
    }

    #[test]
    fn history_import_enforces_common_cap_and_reports_evictions_truthfully() {
        let tmp = TestTempDir::new("history_common_cap");
        let db_path = tmp.path().join("History");
        let conn = Connection::open(&db_path).expect("sqlite create");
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
        let base_unix = 1_700_000_000i64;
        for i in 0..MAX_CHROME_HISTORY_ROWS {
            let chrome_micros = (base_unix + i as i64 + CHROME_EPOCH_OFFSET_SECS) * 1_000_000;
            conn.execute(
                "INSERT INTO urls (url, title, visit_count, typed_count, last_visit_time, hidden) VALUES (?1, ?2, 1, 0, ?3, 0)",
                rusqlite::params![format!("https://imp-{i}.example/"), format!("Imp {i}"), chrome_micros],
            )
            .unwrap();
        }
        conn.execute_batch("COMMIT;").unwrap();
        drop(conn);

        // 100 eski kayıt + 100 daha yeni kayıt mevcut olsun:
        // en eski 100 mevcut kayıt çıkarılır, en eski 100 içe aktarılan kayıt sınır nedeniyle atlanır.
        let mut history = Vec::new();
        for i in 0..100 {
            history.push(HistoryEntry {
                title: format!("Old {i}"),
                url: format!("https://old-{i}.example/"),
                visited_at: (base_unix - 10_000 + i as i64) as u64,
            });
        }
        for i in 0..100 {
            history.push(HistoryEntry {
                title: format!("New {i}"),
                url: format!("https://new-{i}.example/"),
                visited_at: (base_unix + 10_000 + i as i64) as u64,
            });
        }

        let report = import_chrome_history_from_path_with_report(&db_path, &mut history)
            .expect("cap report ok");
        assert_eq!(history.len(), MAX_CHROME_HISTORY_ROWS);
        assert_eq!(report.added, MAX_CHROME_HISTORY_ROWS - 100);
        assert_eq!(report.skipped, 100);
        assert_eq!(report.evicted_existing, 100);
        assert_eq!(report.skipped_over_limit, 100);

        let stats = ImportStats {
            browser: "Chrome".to_string(),
            profile_name: "Default".to_string(),
            history_added: report.added,
            history_skipped: report.skipped,
            history_evicted_existing: report.evicted_existing,
            history_skipped_over_limit: report.skipped_over_limit,
            ..Default::default()
        };
        let summary = stats.summary_message(ImportActionKind::History);
        assert!(summary.contains(&MAX_CHROME_HISTORY_ROWS.to_string()));
        assert!(summary.contains("100 eski kayıt çıkarıldı"));
        assert!(summary.contains("100 içe aktarılan kayıt sınır nedeniyle atlandı"));
    }

    #[test]
    fn temp_copy_dir_is_unique_isolated_and_cleaned_on_drop() {
        let d1 = TempCopyDir::new().expect("temp dir 1");
        let d2 = TempCopyDir::new().expect("temp dir 2");
        assert_ne!(d1.path(), d2.path());
        assert!(d1.path().is_dir());
        assert!(d2.path().is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(d1.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }

        let p1 = d1.path().to_path_buf();
        let p2 = d2.path().to_path_buf();
        drop(d1);
        drop(d2);
        assert!(!p1.exists());
        assert!(!p2.exists());
    }
}
