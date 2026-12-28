//! 1Password mantığında yerel Password Locker / Vault (`vault.json`).
//!
//! Güvenlik özellikleri:
//! - Ana paroladan `PBKDF2-HMAC-SHA256` (varsayılan 120.000 iterasyon + 128-bit rastgele tuz) ile
//!   Master Unlock Key (MUK) türetilir.
//! - Rastgele 256-bit Vault Key (VK), MUK ve `VAULT_KEY_AAD` ile `AES-256-GCM` sarılarak saklanır.
//! - Her kasa kaydının `password` ve `notes` alanları VK ve kayda özgü AAD
//!   (`oxibrowser:vault-entry:v1:{id}:password|notes`) ile ayrı ayrı şifrelenir.
//! - `VaultDecryptedEntry` asla `Serialize` türetmez; kilitlendiğinde `active_cipher = None`
//!   olarak `Zeroizing` bellek sıfırlaması yapılır.

use crate::browser::Browser;
use crate::crypto::{derive_key_pbkdf2_sha256, VaultCipher};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, Zeroizing};

pub const VAULT_FILENAME: &str = "vault.json";
pub const DEFAULT_KDF_ITERATIONS: u32 = 120_000;
pub const DEFAULT_AUTO_LOCK_MINS: u32 = 15;
pub const MIN_MASTER_PASSWORD_LEN: usize = 8;
pub const VAULT_KEY_AAD: &[u8] = b"oxibrowser:vault-key:v1";

const SALT_LEN: usize = 16;
const VAULT_KEY_LEN: usize = 32;
const ENTRY_ID_BYTES: usize = 16;
const VAULT_FORMAT_VERSION: u32 = 1;

const LOWER_CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const UPPER_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGIT_CHARS: &[u8] = b"0123456789";
const SYMBOL_CHARS: &[u8] = b"!@#$%^&*()-_=+[]{}|;:,.<>?/~";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VaultCategory {
    #[default]
    Login,
    SecureNote,
    Card,
    Identity,
}

impl VaultCategory {
    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "securenote" | "secure_note" | "note" | "not" => Self::SecureNote,
            "card" | "kart" => Self::Card,
            "identity" | "kimlik" => Self::Identity,
            _ => Self::Login,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::SecureNote => "securenote",
            Self::Card => "card",
            Self::Identity => "identity",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Login => "Giriş",
            Self::SecureNote => "Güvenli Not",
            Self::Card => "Kart",
            Self::Identity => "Kimlik",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VaultLockState {
    Uninitialized,
    Locked,
    Unlocked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultDiskEntry {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub category: VaultCategory,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub username: String,
    pub password_enc: String,
    #[serde(default)]
    pub notes_enc: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub favorite: bool,
    pub created_at: u64,
    pub updated_at: u64,
}

/// Bellekte çözülmüş kasa kaydı. Güvenlik gereği ASLA `Serialize` türetilmez.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultDecryptedEntry {
    pub id: String,
    pub title: String,
    pub category: VaultCategory,
    pub origin: String,
    pub username: String,
    pub password: String,
    pub notes: String,
    pub tags: Vec<String>,
    pub favorite: bool,
    pub created_at: u64,
    pub updated_at: u64,
}

impl Drop for VaultDecryptedEntry {
    fn drop(&mut self) {
        self.password.zeroize();
        self.notes.zeroize();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultDiskData {
    pub version: u32,
    pub salt_b64: String,
    pub kdf_iterations: u32,
    pub wrapped_vault_key: String,
    pub auto_lock_minutes: u32,
    #[serde(default)]
    pub entries: Vec<VaultDiskEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordGenOptions {
    pub length: usize,
    pub uppercase: bool,
    pub lowercase: bool,
    pub digits: bool,
    pub symbols: bool,
}

impl Default for PasswordGenOptions {
    fn default() -> Self {
        Self {
            length: 20,
            uppercase: true,
            lowercase: true,
            digits: true,
            symbols: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PasswordStrength {
    pub entropy_bits: f64,
    pub label: &'static str,
    pub score: u8,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct VaultActionPayload {
    pub action: String,
    pub master_password: Option<String>,
    pub confirm: Option<String>,
    pub current_password: Option<String>,
    pub id: Option<String>,
    pub title: Option<String>,
    pub category: Option<String>,
    pub origin: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub notes: Option<String>,
    pub tags: Option<String>,
    pub favorite: Option<bool>,
    pub query: Option<String>,
    pub length: Option<usize>,
    pub uppercase: Option<bool>,
    pub lowercase: Option<bool>,
    pub digits: Option<bool>,
    pub symbols: Option<bool>,
}

pub struct VaultLocker {
    path: PathBuf,
    disk: Option<VaultDiskData>,
    active_cipher: Option<VaultCipher>,
    last_activity: Option<Instant>,
    failed_attempts: u32,
    locked_until: Option<Instant>,
    kdf_iterations_override: Option<u32>,
}

impl VaultLocker {
    /// Profil dosyasının yanında `vault.json` kasasını yükler.
    pub fn load_for_profile(profile_path: &Path) -> Self {
        let path = profile_path.with_file_name(VAULT_FILENAME);
        Self::load_internal(path, None)
    }

    /// Testler için özel yol ve KDF iterasyon sayısıyla kasa yükler.
    pub fn load_from_path_with_kdf(path: PathBuf, kdf_iterations: u32) -> Self {
        Self::load_internal(path, Some(kdf_iterations.max(1)))
    }

    fn load_internal(path: PathBuf, kdf_iterations_override: Option<u32>) -> Self {
        let disk = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str::<VaultDiskData>(&text).ok(),
            Err(_) => None,
        };
        Self {
            path,
            disk,
            active_cipher: None,
            last_activity: None,
            failed_attempts: 0,
            locked_until: None,
            kdf_iterations_override,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn state(&self) -> VaultLockState {
        if self.disk.is_none() {
            VaultLockState::Uninitialized
        } else if self.active_cipher.is_some() {
            VaultLockState::Unlocked
        } else {
            VaultLockState::Locked
        }
    }

    pub fn is_initialized(&self) -> bool {
        self.disk.is_some()
    }

    pub fn is_unlocked(&self) -> bool {
        self.active_cipher.is_some()
    }

    pub fn entry_count(&self) -> usize {
        self.disk.as_ref().map(|d| d.entries.len()).unwrap_or(0)
    }

    pub fn auto_lock_minutes(&self) -> u32 {
        self.disk
            .as_ref()
            .map(|d| d.auto_lock_minutes)
            .unwrap_or(DEFAULT_AUTO_LOCK_MINS)
    }

    pub fn failed_attempts(&self) -> u32 {
        self.failed_attempts
    }

    /// Yeni OxiVault kasasını başlatır ve hemen açık (`Unlocked`) duruma geçer.
    pub fn initialize(&mut self, master_password: &str, confirm: &str) -> Result<(), String> {
        if self.is_initialized() {
            return Err("Kasa zaten oluşturulmuş".to_string());
        }
        validate_new_master_password(master_password, confirm)?;

        let rng = SystemRandom::new();
        let mut salt = [0u8; SALT_LEN];
        rng.fill(&mut salt)
            .map_err(|_| "Rastgele tuz üretilemedi".to_string())?;

        let iterations = self.kdf_iterations_override.unwrap_or(DEFAULT_KDF_ITERATIONS);
        let muk = Zeroizing::new(derive_key_pbkdf2_sha256(
            master_password.as_bytes(),
            &salt,
            iterations,
        )?);
        let vault_key = Zeroizing::new(VaultCipher::generate_random_key()?);
        let vk_b64 = Zeroizing::new(BASE64.encode(&*vault_key));

        let wrapper = VaultCipher::from_raw_key(*muk);
        let wrapped_vault_key = wrapper.encrypt(&vk_b64, VAULT_KEY_AAD)?;

        let disk = VaultDiskData {
            version: VAULT_FORMAT_VERSION,
            salt_b64: BASE64.encode(salt),
            kdf_iterations: iterations,
            wrapped_vault_key,
            auto_lock_minutes: DEFAULT_AUTO_LOCK_MINS,
            entries: Vec::new(),
        };

        self.save_disk(&disk)?;
        self.disk = Some(disk);
        self.active_cipher = Some(VaultCipher::from_raw_key(*vault_key));
        self.last_activity = Some(Instant::now());
        self.failed_attempts = 0;
        self.locked_until = None;
        Ok(())
    }

    /// Ana parola ile kilitli kasayı açar (5+ hatalı denemede artan soğuma süresi uygular).
    pub fn unlock(&mut self, master_password: &str) -> Result<(), String> {
        let Some(disk) = self.disk.as_ref() else {
            return Err("Kasa henüz oluşturulmamış".to_string());
        };
        if let Some(until) = self.locked_until {
            let now = Instant::now();
            if now < until {
                let remaining = until.duration_since(now).as_secs().max(1);
                return Err(format!(
                    "Çok fazla hatalı deneme — lütfen {remaining} sn bekleyin"
                ));
            }
            self.locked_until = None;
        }
        let vault_key = match unwrap_vault_key(disk, master_password) {
            Ok(vk) => vk,
            Err(_) => {
                self.failed_attempts = self.failed_attempts.saturating_add(1);
                if self.failed_attempts >= 5 {
                    let backoff_secs = match self.failed_attempts {
                        5 => 5,
                        6 => 15,
                        _ => 30,
                    };
                    self.locked_until = Some(Instant::now() + Duration::from_secs(backoff_secs));
                }
                return Err("Ana parola hatalı".to_string());
            }
        };

        self.active_cipher = Some(VaultCipher::from_raw_key(*vault_key));
        self.last_activity = Some(Instant::now());
        self.failed_attempts = 0;
        self.locked_until = None;
        Ok(())
    }

    /// Testlerde soğuma süresini kontrol etmek için kalan saniyeyi döndürür.
    pub fn lockout_remaining_secs(&self) -> u64 {
        self.locked_until
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    /// Kasayı kilitler ve aktif anahtarı bellekte sıfırlar.
    pub fn lock(&mut self) {
        self.active_cipher = None;
        self.last_activity = None;
    }

    /// Kullanıcı etkinliğini kaydeder (auto-lock sayacını sıfırlar).
    pub fn touch_activity(&mut self) {
        if self.is_unlocked() {
            self.last_activity = Some(Instant::now());
        }
    }

    /// Inaktivite süresi aşıldıysa kasayı kilitler ve `true` döner.
    pub fn check_auto_lock(&mut self) -> bool {
        if self.time_until_auto_lock().is_some_and(|wait| wait.is_zero()) {
            self.lock();
            return true;
        }
        false
    }

    /// Kasa açıksa otomatik kilide kalan süreyi döndürür (kilitliyse veya kapalıysa `None`).
    pub fn time_until_auto_lock(&self) -> Option<Duration> {
        if !self.is_unlocked() {
            return None;
        }
        let last = self.last_activity?;
        let limit = Duration::from_secs(u64::from(self.auto_lock_minutes()).saturating_mul(60));
        Some(limit.saturating_sub(last.elapsed()))
    }

    /// Testlerde zaman aşımını simüle etmek için son etkinlik anını günceller.
    #[cfg(test)]
    pub fn set_last_activity_for_test(&mut self, instant: Instant) {
        self.last_activity = Some(instant);
    }

    /// Mevcut ana parolayı doğrulayıp yeni tuz + yeni MUK ile aynı Vault Key'i yeniden sarar.
    pub fn change_master_password(
        &mut self,
        current_pw: &str,
        new_pw: &str,
        confirm: &str,
    ) -> Result<(), String> {
        validate_new_master_password(new_pw, confirm)?;
        let vault_key = {
            let Some(disk) = self.disk.as_ref() else {
                return Err("Kasa henüz oluşturulmamış".to_string());
            };
            match unwrap_vault_key(disk, current_pw) {
                Ok(vk) => vk,
                Err(_) => {
                    self.failed_attempts = self.failed_attempts.saturating_add(1);
                    return Err("Mevcut ana parola hatalı".to_string());
                }
            }
        };

        let rng = SystemRandom::new();
        let mut new_salt = [0u8; SALT_LEN];
        rng.fill(&mut new_salt)
            .map_err(|_| "Rastgele tuz üretilemedi".to_string())?;

        let iterations = self.kdf_iterations_override.unwrap_or(DEFAULT_KDF_ITERATIONS);
        let new_muk = Zeroizing::new(derive_key_pbkdf2_sha256(
            new_pw.as_bytes(),
            &new_salt,
            iterations,
        )?);
        let vk_b64 = Zeroizing::new(BASE64.encode(&*vault_key));
        let wrapped = VaultCipher::from_raw_key(*new_muk).encrypt(&vk_b64, VAULT_KEY_AAD)?;

        let Some(disk) = self.disk.as_mut() else {
            return Err("Kasa henüz oluşturulmamış".to_string());
        };
        disk.salt_b64 = BASE64.encode(new_salt);
        disk.kdf_iterations = iterations;
        disk.wrapped_vault_key = wrapped;
        let snapshot = disk.clone();
        self.save_disk(&snapshot)?;
        self.active_cipher = Some(VaultCipher::from_raw_key(*vault_key));
        self.last_activity = Some(Instant::now());
        self.failed_attempts = 0;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_entry(
        &mut self,
        title: &str,
        category: VaultCategory,
        origin: &str,
        username: &str,
        password: &str,
        notes: &str,
        tags: Vec<String>,
        favorite: bool,
    ) -> Result<String, String> {
        let Some(cipher) = self.active_cipher.as_ref() else {
            return Err("Kasa kilitli — önce kilidi açın".to_string());
        };
        let title_trimmed = title.trim();
        if title_trimmed.is_empty() {
            return Err("Başlık boş olamaz".to_string());
        }

        let id = generate_entry_id()?;
        let normalized_origin = normalize_entry_origin(origin);
        let password_aad = entry_field_aad(&id, "password");
        let notes_aad = entry_field_aad(&id, "notes");
        let password_enc = cipher.encrypt(password, &password_aad)?;
        let notes_enc = cipher.encrypt(notes, &notes_aad)?;
        let now = now_secs();

        let cleaned_tags: Vec<String> = tags
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();

        let entry = VaultDiskEntry {
            id: id.clone(),
            title: title_trimmed.to_string(),
            category,
            origin: normalized_origin,
            username: username.trim().to_string(),
            password_enc,
            notes_enc,
            tags: cleaned_tags,
            favorite,
            created_at: now,
            updated_at: now,
        };

        let Some(disk) = self.disk.as_mut() else {
            return Err("Kasa henüz oluşturulmamış".to_string());
        };
        disk.entries.push(entry);
        let snapshot = disk.clone();
        self.save_disk(&snapshot)?;
        self.last_activity = Some(Instant::now());
        Ok(id)
    }

    pub fn delete_entry(&mut self, id: &str) -> Result<bool, String> {
        if !self.is_unlocked() {
            return Err("Kasa kilitli — önce kilidi açın".to_string());
        }
        let Some(disk) = self.disk.as_mut() else {
            return Err("Kasa henüz oluşturulmamış".to_string());
        };
        let before = disk.entries.len();
        disk.entries.retain(|e| e.id != id);
        let removed = disk.entries.len() < before;
        if removed {
            let snapshot = disk.clone();
            self.save_disk(&snapshot)?;
        }
        self.last_activity = Some(Instant::now());
        Ok(removed)
    }

    pub fn toggle_favorite(&mut self, id: &str) -> Result<bool, String> {
        if !self.is_unlocked() {
            return Err("Kasa kilitli — önce kilidi açın".to_string());
        }
        let Some(disk) = self.disk.as_mut() else {
            return Err("Kasa henüz oluşturulmamış".to_string());
        };
        let Some(entry) = disk.entries.iter_mut().find(|e| e.id == id) else {
            return Ok(false);
        };
        entry.favorite = !entry.favorite;
        entry.updated_at = now_secs();
        let snapshot = disk.clone();
        self.save_disk(&snapshot)?;
        self.last_activity = Some(Instant::now());
        Ok(true)
    }

    /// Kasa açıksa tüm kayıtları çözer, sorguya göre filtreler; önce favoriler sonra `updated_at` azalan sıralar.
    pub fn list_entries(&self, search_query: &str) -> Result<Vec<VaultDecryptedEntry>, String> {
        self.list_entries_with_unreadable_count(search_query).map(|(entries, _)| entries)
    }

    /// Arama sonuçları ile birlikte, aramadan bağımsız olarak okunamayan kayıt sayısını döndürür.
    pub fn list_entries_with_unreadable_count(
        &self,
        search_query: &str,
    ) -> Result<(Vec<VaultDecryptedEntry>, usize), String> {
        let Some(cipher) = self.active_cipher.as_ref() else {
            return Err("Kasa kilitli — önce kilidi açın".to_string());
        };
        let Some(disk) = self.disk.as_ref() else {
            return Err("Kasa henüz oluşturulmamış".to_string());
        };

        let q = search_query.trim().to_ascii_lowercase();
        let mut results = Vec::new();
        let mut unreadable = 0;
        for entry in &disk.entries {
            match decrypt_entry(cipher, entry) {
                Ok(decrypted) if q.is_empty() || matches_query(entry, &q) => {
                    results.push(decrypted);
                }
                Ok(_) => {}
                Err(_) => unreadable += 1,
            }
        }

        results.sort_by(|a, b| {
            b.favorite
                .cmp(&a.favorite)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()))
        });
        Ok((results, unreadable))
    }

    /// Yalnızca kasa açıkken, verilen HTTPS origin ile tam eşleşen `Login` kayıtlarını döndürür.
    pub fn credentials_for_origin(&self, origin: &str) -> Vec<VaultDecryptedEntry> {
        let Some(cipher) = self.active_cipher.as_ref() else {
            return Vec::new();
        };
        let Some(disk) = self.disk.as_ref() else {
            return Vec::new();
        };
        let Some(norm_origin) = normalize_https_origin(origin) else {
            return Vec::new();
        };

        disk.entries
            .iter()
            .filter(|e| e.category == VaultCategory::Login && e.origin == norm_origin)
            .filter_map(|e| decrypt_entry(cipher, e).ok())
            .collect()
    }

    /// Kasa kilitli olsa bile gizli olmayan origin metadata'sına bakarak `Login` kaydı var mı döner.
    pub fn has_entries_for_origin(&self, origin: &str) -> bool {
        let Some(disk) = self.disk.as_ref() else {
            return false;
        };
        let Some(norm_origin) = normalize_https_origin(origin) else {
            return false;
        };
        disk.entries
            .iter()
            .any(|e| e.category == VaultCategory::Login && e.origin == norm_origin)
    }

    /// `SystemRandom` + rejection sampling (modulo bias yok) ile güvenli parola üretir.
    pub fn generate_password(opts: &PasswordGenOptions) -> Result<String, String> {
        let length = opts.length.clamp(8, 64);
        let mut charsets: Vec<&[u8]> = Vec::new();
        let mut pool: Vec<u8> = Vec::new();

        if opts.lowercase {
            charsets.push(LOWER_CHARS);
            pool.extend_from_slice(LOWER_CHARS);
        }
        if opts.uppercase {
            charsets.push(UPPER_CHARS);
            pool.extend_from_slice(UPPER_CHARS);
        }
        if opts.digits {
            charsets.push(DIGIT_CHARS);
            pool.extend_from_slice(DIGIT_CHARS);
        }
        if opts.symbols {
            charsets.push(SYMBOL_CHARS);
            pool.extend_from_slice(SYMBOL_CHARS);
        }
        if charsets.is_empty() {
            return Err("En az bir karakter seti seçilmelidir".to_string());
        }

        let rng = SystemRandom::new();
        let mut chars: Vec<u8> = Vec::with_capacity(length);
        // Seçili her karakter setinden en az 1 karakter garanti et.
        for set in &charsets {
            if chars.len() < length {
                let idx = random_index(&rng, set.len())?;
                chars.push(set[idx]);
            }
        }
        while chars.len() < length {
            let idx = random_index(&rng, pool.len())?;
            chars.push(pool[idx]);
        }

        // Fisher-Yates karıştırma (rejection sampling ile tarafsız).
        for i in (1..chars.len()).rev() {
            let j = random_index(&rng, i + 1)?;
            chars.swap(i, j);
        }

        String::from_utf8(chars).map_err(|e| format!("Parola UTF-8 oluşturulamadı: {e}"))
    }

    /// Entropi tahmini ve 0..=4 güç skoru hesaplar.
    pub fn evaluate_password_strength(pw: &str) -> PasswordStrength {
        if pw.is_empty() {
            return PasswordStrength {
                entropy_bits: 0.0,
                label: "Çok Zayıf",
                score: 0,
            };
        }

        let mut has_lower = false;
        let mut has_upper = false;
        let mut has_digit = false;
        let mut has_symbol = false;
        let mut has_unicode = false;
        let mut char_count = 0usize;

        for ch in pw.chars() {
            char_count += 1;
            if ch.is_ascii_lowercase() {
                has_lower = true;
            } else if ch.is_ascii_uppercase() {
                has_upper = true;
            } else if ch.is_ascii_digit() {
                has_digit = true;
            } else if ch.is_ascii() {
                has_symbol = true;
            } else {
                has_unicode = true;
            }
        }

        let mut pool_size: f64 = 0.0;
        if has_lower {
            pool_size += 26.0;
        }
        if has_upper {
            pool_size += 26.0;
        }
        if has_digit {
            pool_size += 10.0;
        }
        if has_symbol {
            pool_size += 32.0;
        }
        if has_unicode {
            pool_size += 64.0;
        }

        let entropy_bits = if pool_size > 1.0 {
            (char_count as f64) * pool_size.log2()
        } else {
            0.0
        };

        let (score, label) = if entropy_bits < 28.0 {
            (0, "Çok Zayıf")
        } else if entropy_bits < 45.0 {
            (1, "Zayıf")
        } else if entropy_bits < 65.0 {
            (2, "Orta")
        } else if entropy_bits < 90.0 {
            (3, "Güçlü")
        } else {
            (4, "Çok Güçlü")
        };

        PasswordStrength {
            entropy_bits,
            label,
            score,
        }
    }

    fn save_disk(&self, disk: &VaultDiskData) -> Result<(), String> {
        let json = serde_json::to_string_pretty(disk)
            .map_err(|e| format!("Kasa JSON oluşturulamadı: {e}"))?;
        crate::crypto::write_file_atomic(&self.path, json.as_bytes(), true)
    }
}

fn validate_new_master_password(master_password: &str, confirm: &str) -> Result<(), String> {
    if master_password.chars().count() < MIN_MASTER_PASSWORD_LEN {
        return Err(format!(
            "Ana parola en az {MIN_MASTER_PASSWORD_LEN} karakter olmalıdır"
        ));
    }
    if master_password != confirm {
        return Err("Ana parolalar eşleşmiyor".to_string());
    }
    Ok(())
}

fn unwrap_vault_key(disk: &VaultDiskData, master_password: &str) -> Result<Zeroizing<[u8; VAULT_KEY_LEN]>, String> {
    let salt = BASE64
        .decode(&disk.salt_b64)
        .map_err(|_| "Kasa tuzu çözülemedi".to_string())?;
    let muk = Zeroizing::new(derive_key_pbkdf2_sha256(
        master_password.as_bytes(),
        &salt,
        disk.kdf_iterations,
    )?);
    let wrapper = VaultCipher::from_raw_key(*muk);
    let vk_b64 = Zeroizing::new(wrapper.decrypt(&disk.wrapped_vault_key, VAULT_KEY_AAD)?);
    let vk_vec = Zeroizing::new(
        BASE64
            .decode(vk_b64.as_bytes())
            .map_err(|_| "Vault anahtarı Base64 çözülemedi".to_string())?,
    );
    if vk_vec.len() != VAULT_KEY_LEN {
        return Err("Vault anahtarı uzunluğu geçersiz".to_string());
    }
    let mut vk = Zeroizing::new([0u8; VAULT_KEY_LEN]);
    vk.copy_from_slice(&vk_vec);
    Ok(vk)
}

fn entry_field_aad(id: &str, field: &str) -> Vec<u8> {
    format!("oxibrowser:vault-entry:v1:{id}:{field}").into_bytes()
}

fn decrypt_entry(cipher: &VaultCipher, entry: &VaultDiskEntry) -> Result<VaultDecryptedEntry, String> {
    let mut password = Zeroizing::new(
        cipher.decrypt(&entry.password_enc, &entry_field_aad(&entry.id, "password"))?,
    );
    let notes = if entry.notes_enc.is_empty() {
        String::new()
    } else {
        cipher.decrypt(&entry.notes_enc, &entry_field_aad(&entry.id, "notes"))?
    };
    Ok(VaultDecryptedEntry {
        id: entry.id.clone(),
        title: entry.title.clone(),
        category: entry.category,
        origin: entry.origin.clone(),
        username: entry.username.clone(),
        password: std::mem::take(&mut *password),
        notes,
        tags: entry.tags.clone(),
        favorite: entry.favorite,
        created_at: entry.created_at,
        updated_at: entry.updated_at,
    })
}

fn matches_query(entry: &VaultDiskEntry, query_lower: &str) -> bool {
    entry.title.to_ascii_lowercase().contains(query_lower)
        || entry.origin.to_ascii_lowercase().contains(query_lower)
        || entry.username.to_ascii_lowercase().contains(query_lower)
        || entry
            .tags
            .iter()
            .any(|t| t.to_ascii_lowercase().contains(query_lower))
}

fn normalize_entry_origin(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    Browser::origin_for_url(trimmed).unwrap_or_else(|| trimmed.to_string())
}

fn normalize_https_origin(raw: &str) -> Option<String> {
    let origin = Browser::origin_for_url(raw.trim())?;
    if origin.starts_with("https://") {
        Some(origin)
    } else {
        None
    }
}

fn generate_entry_id() -> Result<String, String> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; ENTRY_ID_BYTES];
    rng.fill(&mut bytes)
        .map_err(|_| "Kayıt kimliği üretilemedi".to_string())?;
    let mut hex = String::with_capacity(ENTRY_ID_BYTES * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

/// Modulo bias olmadan `[0, upper)` aralığında kriptografik rastgele indeks üretir.
fn random_index(rng: &SystemRandom, upper: usize) -> Result<usize, String> {
    if upper <= 1 {
        return Ok(0);
    }
    let upper_u64 = upper as u64;
    let zone = u64::MAX - (u64::MAX % upper_u64);
    let mut buf = [0u8; 8];
    loop {
        rng.fill(&mut buf)
            .map_err(|_| "Rastgele sayı üretilemedi".to_string())?;
        let val = u64::from_le_bytes(buf);
        if val < zone {
            return Ok((val % upper_u64) as usize);
        }
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_KDF_ITERS: u32 = 1_000;

    struct TempVaultGuard {
        dir: PathBuf,
    }

    impl TempVaultGuard {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "oxibrowser-vault-test-{label}-{}-{nanos}",
                std::process::id()
            ));
            let _ = std::fs::create_dir_all(&dir);
            Self { dir }
        }

        fn vault_path(&self) -> PathBuf {
            self.dir.join(VAULT_FILENAME)
        }
    }

    impl Drop for TempVaultGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn init_unlock_lock_roundtrip() {
        let guard = TempVaultGuard::new("roundtrip");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        assert_eq!(locker.state(), VaultLockState::Uninitialized);
        assert!(!locker.is_initialized());
        assert!(!locker.is_unlocked());

        assert!(locker.initialize("kisa", "kisa").is_err());
        assert!(locker.initialize("guclu-parola-123", "farkli-parola-456").is_err());

        locker.initialize("AnaParola!2026", "AnaParola!2026").unwrap();
        assert_eq!(locker.state(), VaultLockState::Unlocked);
        assert!(locker.is_initialized());
        assert!(locker.is_unlocked());

        let id = locker
            .add_entry(
                "GitHub",
                VaultCategory::Login,
                "https://github.com/login",
                "kutay",
                "SuperGizliSifre!99",
                "2FA kurtarma notu",
                vec!["dev".into(), "kod".into()],
                true,
            )
            .unwrap();
        assert_eq!(id.len(), 32);
        assert_eq!(locker.entry_count(), 1);

        locker.lock();
        assert_eq!(locker.state(), VaultLockState::Locked);
        assert!(!locker.is_unlocked());

        // Diskten yeniden yükleyip aç
        let mut reloaded = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        assert_eq!(reloaded.state(), VaultLockState::Locked);
        assert_eq!(reloaded.entry_count(), 1);

        reloaded.unlock("AnaParola!2026").unwrap();
        assert_eq!(reloaded.state(), VaultLockState::Unlocked);
        let entries = reloaded.list_entries("").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].password, "SuperGizliSifre!99");
        assert_eq!(entries[0].notes, "2FA kurtarma notu");
        assert_eq!(entries[0].origin, "https://github.com");
    }

    #[test]
    fn wrong_master_password_is_rejected_and_counts_attempts() {
        let guard = TempVaultGuard::new("wrong-pw");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        locker.initialize("DogruParola!2026", "DogruParola!2026").unwrap();
        locker.lock();

        assert_eq!(locker.failed_attempts(), 0);
        assert_eq!(locker.unlock("Yanlis1").unwrap_err(), "Ana parola hatalı");
        assert_eq!(locker.failed_attempts(), 1);
        assert_eq!(locker.unlock("Yanlis2").unwrap_err(), "Ana parola hatalı");
        assert_eq!(locker.failed_attempts(), 2);
        assert_eq!(locker.state(), VaultLockState::Locked);

        locker.unlock("DogruParola!2026").unwrap();
        assert_eq!(locker.failed_attempts(), 0);
        assert_eq!(locker.state(), VaultLockState::Unlocked);
    }

    #[test]
    fn vault_json_never_leaks_plaintext_password_or_notes() {
        let guard = TempVaultGuard::new("no-leak");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        locker.initialize("MasterKey#2026", "MasterKey#2026").unwrap();
        locker
            .add_entry(
                "Banka",
                VaultCategory::Login,
                "https://banka.example/giris",
                "musteri01",
                "CokGizliBankaSifresi-777",
                "Kart PIN 9482 asla diske duz yazilmamali",
                vec!["finans".into()],
                false,
            )
            .unwrap();

        let disk_text = std::fs::read_to_string(guard.vault_path()).unwrap();
        assert!(!disk_text.contains("CokGizliBankaSifresi-777"));
        assert!(!disk_text.contains("Kart PIN 9482"));
        assert!(!disk_text.contains("MasterKey#2026"));
        assert!(disk_text.contains("enc:v1:"));
    }

    #[test]
    fn locked_vault_blocks_reads_writes_and_credentials_but_allows_has_entries() {
        let guard = TempVaultGuard::new("locked-guard");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        locker.initialize("LockGuard!2026", "LockGuard!2026").unwrap();
        let id = locker
            .add_entry(
                "Example",
                VaultCategory::Login,
                "https://example.com/signin",
                "alice",
                "AlicePass!42",
                "",
                vec![],
                false,
            )
            .unwrap();
        locker.lock();

        assert!(locker.list_entries("").is_err());
        assert!(locker
            .add_entry("X", VaultCategory::Login, "https://x.com", "u", "p", "", vec![], false)
            .is_err());
        assert!(locker.delete_entry(&id).is_err());
        assert!(locker.toggle_favorite(&id).is_err());
        assert!(locker.credentials_for_origin("https://example.com").is_empty());

        // Kilitli iken de HTTPS origin için kayıt var mı bilgisi döner
        assert!(locker.has_entries_for_origin("https://example.com/login"));
        assert!(!locker.has_entries_for_origin("http://example.com/login"));
        assert!(!locker.has_entries_for_origin("https://other.example"));
    }

    #[test]
    fn change_master_password_preserves_existing_entries() {
        let guard = TempVaultGuard::new("change-pw");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        locker.initialize("EskiParola!123", "EskiParola!123").unwrap();
        locker
            .add_entry(
                "Notum",
                VaultCategory::SecureNote,
                "",
                "",
                "secret-token-xyz",
                "Gizli icerik",
                vec![],
                false,
            )
            .unwrap();

        assert!(locker
            .change_master_password("YanlisEski", "YeniParola!456", "YeniParola!456")
            .is_err());
        locker
            .change_master_password("EskiParola!123", "YeniParola!456", "YeniParola!456")
            .unwrap();
        locker.lock();

        let mut reloaded = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        assert!(reloaded.unlock("EskiParola!123").is_err());
        reloaded.unlock("YeniParola!456").unwrap();
        let entries = reloaded.list_entries("").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].password, "secret-token-xyz");
        assert_eq!(entries[0].notes, "Gizli icerik");
    }

    #[test]
    fn auto_lock_triggers_after_inactivity_timeout() {
        let guard = TempVaultGuard::new("auto-lock");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        locker.initialize("AutoLock!2026", "AutoLock!2026").unwrap();

        assert!(!locker.check_auto_lock());
        assert!(locker.is_unlocked());

        let old_time = Instant::now() - Duration::from_secs(u64::from(DEFAULT_AUTO_LOCK_MINS) * 60 + 5);
        locker.set_last_activity_for_test(old_time);
        assert!(locker.check_auto_lock());
        assert_eq!(locker.state(), VaultLockState::Locked);
        assert!(!locker.check_auto_lock());
    }

    #[test]
    fn search_and_favorite_sorting_work() {
        let guard = TempVaultGuard::new("search-sort");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        locker.initialize("SearchSort!2026", "SearchSort!2026").unwrap();

        let id_normal = locker
            .add_entry(
                "Beta Mail",
                VaultCategory::Login,
                "https://mail.example",
                "user1",
                "pw1",
                "",
                vec!["eposta".into()],
                false,
            )
            .unwrap();
        locker
            .add_entry(
                "Alpha Cloud",
                VaultCategory::Login,
                "https://cloud.example",
                "admin",
                "pw2",
                "",
                vec!["is".into()],
                true,
            )
            .unwrap();
        locker
            .add_entry(
                "Gamma Note",
                VaultCategory::SecureNote,
                "",
                "",
                "",
                "not",
                vec!["kisisel".into()],
                false,
            )
            .unwrap();

        let all = locker.list_entries("").unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].title, "Alpha Cloud");
        assert!(all[0].favorite);

        let by_tag = locker.list_entries("eposta").unwrap();
        assert_eq!(by_tag.len(), 1);
        assert_eq!(by_tag[0].id, id_normal);

        let by_user = locker.list_entries("ADMIN").unwrap();
        assert_eq!(by_user.len(), 1);
        assert_eq!(by_user[0].title, "Alpha Cloud");

        locker.toggle_favorite(&id_normal).unwrap();
        let after_fav = locker.list_entries("").unwrap();
        assert!(after_fav[0].favorite && after_fav[1].favorite);
        assert!(!after_fav[2].favorite);
    }

    #[test]
    fn delete_entry_removes_only_target() {
        let guard = TempVaultGuard::new("delete-entry");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        locker.initialize("DeleteTest!2026", "DeleteTest!2026").unwrap();
        let id1 = locker
            .add_entry("One", VaultCategory::Login, "https://one.example", "a", "p1", "", vec![], false)
            .unwrap();
        let id2 = locker
            .add_entry("Two", VaultCategory::Login, "https://two.example", "b", "p2", "", vec![], false)
            .unwrap();

        assert!(locker.delete_entry(&id1).unwrap());
        assert!(!locker.delete_entry(&id1).unwrap());
        let left = locker.list_entries("").unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, id2);
    }

    #[test]
    fn password_generator_respects_length_sets_and_randomness() {
        let opts = PasswordGenOptions {
            length: 24,
            uppercase: true,
            lowercase: true,
            digits: true,
            symbols: true,
        };
        let p1 = VaultLocker::generate_password(&opts).unwrap();
        let p2 = VaultLocker::generate_password(&opts).unwrap();
        assert_eq!(p1.len(), 24);
        assert_eq!(p2.len(), 24);
        assert_ne!(p1, p2);
        assert!(p1.bytes().any(|b| LOWER_CHARS.contains(&b)));
        assert!(p1.bytes().any(|b| UPPER_CHARS.contains(&b)));
        assert!(p1.bytes().any(|b| DIGIT_CHARS.contains(&b)));
        assert!(p1.bytes().any(|b| SYMBOL_CHARS.contains(&b)));

        // Clamp testi
        let short = VaultLocker::generate_password(&PasswordGenOptions {
            length: 2,
            ..opts.clone()
        })
        .unwrap();
        assert_eq!(short.len(), 8);

        let long = VaultLocker::generate_password(&PasswordGenOptions {
            length: 200,
            ..opts
        })
        .unwrap();
        assert_eq!(long.len(), 64);

        // Hiç karakter seti seçili değilse hata
        assert!(VaultLocker::generate_password(&PasswordGenOptions {
            length: 12,
            uppercase: false,
            lowercase: false,
            digits: false,
            symbols: false,
        })
        .is_err());
    }

    #[test]
    fn password_strength_scores_scale_properly() {
        let empty = VaultLocker::evaluate_password_strength("");
        assert_eq!(empty.score, 0);
        assert_eq!(empty.label, "Çok Zayıf");

        let weak = VaultLocker::evaluate_password_strength("12345678");
        assert!(weak.score <= 1);

        let strong = VaultLocker::evaluate_password_strength("Ox!Br0wser_Vault#2026");
        assert!(strong.score >= 3);
        assert!(strong.entropy_bits > 90.0);
        assert_eq!(strong.label, "Çok Güçlü");
    }

    #[test]
    fn credentials_for_origin_filters_non_login_and_http() {
        let guard = TempVaultGuard::new("origin-filter");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        locker.initialize("OriginTest!2026", "OriginTest!2026").unwrap();

        locker
            .add_entry(
                "Login HTTPS",
                VaultCategory::Login,
                "https://app.example/login",
                "u1",
                "p1",
                "",
                vec![],
                false,
            )
            .unwrap();
        locker
            .add_entry(
                "Card Same Origin",
                VaultCategory::Card,
                "https://app.example",
                "card-holder",
                "4111",
                "",
                vec![],
                false,
            )
            .unwrap();
        locker
            .add_entry(
                "Login HTTP",
                VaultCategory::Login,
                "http://insecure.example/login",
                "u2",
                "p2",
                "",
                vec![],
                false,
            )
            .unwrap();

        let creds = locker.credentials_for_origin("https://app.example/dashboard");
        assert_eq!(creds.len(), 1);
        assert_eq!(creds[0].username, "u1");
        assert!(locker.credentials_for_origin("http://insecure.example/login").is_empty());
    }

    #[test]
    fn brute_force_backoff_blocks_unlock_after_five_failures() {
        let guard = TempVaultGuard::new("backoff");
        let mut locker = VaultLocker::load_from_path_with_kdf(guard.vault_path(), TEST_KDF_ITERS);
        locker.initialize("DogruParola!2026", "DogruParola!2026").unwrap();
        locker.lock();

        for i in 1..=4 {
            assert_eq!(locker.unlock("yanlis").unwrap_err(), "Ana parola hatalı");
            assert_eq!(locker.failed_attempts(), i);
            assert_eq!(locker.lockout_remaining_secs(), 0);
        }

        // 5. hatalı denemeden sonra soğuma süresi devreye girer.
        assert_eq!(locker.unlock("yanlis").unwrap_err(), "Ana parola hatalı");
        assert_eq!(locker.failed_attempts(), 5);
        assert!(locker.locked_until.is_some());

        // Doğru parola bile soğuma süresi dolmadan reddedilir.
        let err = locker.unlock("DogruParola!2026").unwrap_err();
        assert!(err.contains("Çok fazla hatalı deneme"));
        assert!(!locker.is_unlocked());
    }
}
