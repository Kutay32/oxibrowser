//! Kriptografi ve gizli veri koruma modülü.
//!
//! - SHA-256 ve PBKDF2-HMAC-SHA256 (`ring`)
//! - Parola kasası için kimlik doğrulamalı şifreleme: `AES-256-GCM` + 96-bit rastgele nonce + AAD
//! - Anahtar koruma: Windows'ta DPAPI (`CryptProtectData` / `CryptUnprotectData`),
//!   Unix'te `0600` izinli yerel anahtar dosyası

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::digest::{digest, SHA256};
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zeroize::Zeroizing;

static ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

pub const ENC_PREFIX: &str = "enc:v1:";
pub const DPAPI_KEY_PREFIX: &str = "dpapi:v1:";
pub const RAW_KEY_PREFIX: &str = "key:v1:";
pub const VAULT_KEY_FILENAME: &str = "vault.key";

/// SHA-256 özetini 32 bayt olarak hesaplar.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let result = digest(&SHA256, data);
    let mut out = [0u8; 32];
    out.copy_from_slice(result.as_ref());
    out
}

/// SHA-256 özetini küçük harfli 64 karakterlik hex dizgesi olarak döndürür.
pub fn sha256_hex(data: &[u8]) -> String {
    let bytes = sha256_bytes(data);
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// PBKDF2-HMAC-SHA256 ile 256-bit (32 bayt) anahtar türetir.
pub fn derive_key_pbkdf2_sha256(
    passphrase: &[u8],
    salt: &[u8],
    iterations: u32,
) -> Result<[u8; 32], String> {
    let iters =
        NonZeroU32::new(iterations).ok_or_else(|| "Iterasyon sayısı 0 olamaz".to_string())?;
    let mut key = [0u8; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, iters, salt, passphrase, &mut key);
    Ok(key)
}

/// Yerel parola kasası şifreleyici (`AES-256-GCM`).
#[derive(Clone)]
pub struct VaultCipher {
    key: Zeroizing<[u8; 32]>,
    key_backend: String,
}

impl std::fmt::Debug for VaultCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultCipher")
            .field("key", &"<redacted>")
            .field("key_backend", &self.key_backend)
            .finish()
    }
}

impl VaultCipher {
    /// Ham 32 baytlık anahtardan şifreleyici oluşturur (testler veya türetilmiş anahtarlar için).
    pub fn from_raw_key(key: [u8; 32]) -> Self {
        Self {
            key: Zeroizing::new(key),
            key_backend: "in-memory-key".to_string(),
        }
    }

    /// Kriptografik olarak güvenli rastgele 256-bit anahtar üretir.
    pub fn generate_random_key() -> Result<[u8; 32], String> {
        let rng = SystemRandom::new();
        let mut key = [0u8; 32];
        rng.fill(&mut key)
            .map_err(|_| "Rastgele anahtar üretilemedi".to_string())?;
        Ok(key)
    }

    pub(crate) fn load_existing_for_profile(profile_path: &Path) -> Result<Self, String> {
        let key_path = key_path_for_profile(profile_path);
        if !key_path.is_file() {
            return Err("Kasa anahtarı dosyası bulunamadı.".into());
        }
        let content = std::fs::read_to_string(key_path)
            .map_err(|e| format!("Kasa anahtarı okunamadı: {e}"))?;
        let (raw_key, backend) = unprotect_stored_key(content.trim())?;
        Ok(Self {
            key: Zeroizing::new(raw_key),
            key_backend: backend,
        })
    }

    /// Profil dosyasının yanında `vault.key` dosyasını yükler veya oluşturur.
    pub fn load_or_create_for_profile(profile_path: &Path) -> Result<Self, String> {
        let key_path = key_path_for_profile(profile_path);
        match std::fs::symlink_metadata(&key_path) {
            Ok(_) => return Self::load_existing_for_profile(profile_path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Kasa anahtarı denetlenemedi: {e}")),
        }

        if let Some(parent) = key_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Kasa dizini oluşturulamadı: {e}"))?;
            }
        }

        let raw_key = Zeroizing::new(Self::generate_random_key()?);
        let (encoded, backend) = protect_key(&raw_key)?;
        write_secret_file(&key_path, encoded.as_bytes())?;
        Ok(Self {
            key: raw_key,
            key_backend: backend,
        })
    }

    /// Anahtar koruma arka ucunun insan tarafından okunabilir adı.
    pub fn key_backend(&self) -> &str {
        &self.key_backend
    }

    /// Kayıtlı değerin şifreli biçimde (`enc:v1:...`) olup olmadığını kontrol eder.
    pub fn is_encrypted(value: &str) -> bool {
        value.starts_with(ENC_PREFIX)
    }

    /// `origin` ve `username` için AES-256-GCM Additional Authenticated Data (AAD) üretir.
    pub fn credential_aad(origin: &str, username: &str) -> Vec<u8> {
        format!("oxibrowser:cred:v1:{origin}:{username}").into_bytes()
    }

    /// Düz metni `AES-256-GCM` ve rastgele 96-bit nonce ile şifreler.
    pub fn encrypt(&self, plaintext: &str, aad: &[u8]) -> Result<String, String> {
        let unbound = UnboundKey::new(&AES_256_GCM, &*self.key)
            .map_err(|_| "AES-256-GCM anahtarı oluşturulamadı".to_string())?;
        let less_safe = LessSafeKey::new(unbound);

        let rng = SystemRandom::new();
        let mut nonce_bytes = [0u8; NONCE_LEN];
        rng.fill(&mut nonce_bytes)
            .map_err(|_| "Nonce üretilemedi".to_string())?;
        let nonce = Nonce::assume_unique_for_key(nonce_bytes);

        let mut in_out = plaintext.as_bytes().to_vec();
        less_safe
            .seal_in_place_append_tag(nonce, Aad::from(aad), &mut in_out)
            .map_err(|_| "Şifreleme başarısız oldu".to_string())?;

        let mut combined = Vec::with_capacity(NONCE_LEN + in_out.len());
        combined.extend_from_slice(&nonce_bytes);
        combined.extend_from_slice(&in_out);
        Ok(format!("{ENC_PREFIX}{}", BASE64.encode(combined)))
    }

    /// `enc:v1:...` biçimindeki veriyi `AES-256-GCM` ile çözer ve AAD bütünlüğünü doğrular.
    pub fn decrypt(&self, stored: &str, aad: &[u8]) -> Result<String, String> {
        let b64 = stored
            .strip_prefix(ENC_PREFIX)
            .ok_or_else(|| "Geçersiz şifreli veri öneki".to_string())?;
        let mut combined = BASE64
            .decode(b64)
            .map_err(|e| format!("Şifreli veri Base64 çözülemedi: {e}"))?;
        if combined.len() <= NONCE_LEN {
            return Err("Şifreli veri çok kısa".to_string());
        }

        let mut nonce_bytes = [0u8; NONCE_LEN];
        nonce_bytes.copy_from_slice(&combined[..NONCE_LEN]);
        let nonce = Nonce::assume_unique_for_key(nonce_bytes);

        let unbound = UnboundKey::new(&AES_256_GCM, &*self.key)
            .map_err(|_| "AES-256-GCM anahtarı oluşturulamadı".to_string())?;
        let less_safe = LessSafeKey::new(unbound);

        let plaintext = less_safe
            .open_in_place(nonce, Aad::from(aad), &mut combined[NONCE_LEN..])
            .map_err(|_| "Şifre çözme veya bütünlük doğrulaması başarısız".to_string())?;

        String::from_utf8(plaintext.to_vec())
            .map_err(|e| format!("Çözülen veri UTF-8 değil: {e}"))
    }

    /// Şifreli ise çözer (`was_legacy = false`); eski düz metin ise olduğu gibi döndürür (`was_legacy = true`).
    pub fn decrypt_or_legacy(&self, stored: &str, aad: &[u8]) -> Result<(String, bool), String> {
        if Self::is_encrypted(stored) {
            self.decrypt(stored, aad).map(|plain| (plain, false))
        } else {
            Ok((stored.to_string(), true))
        }
    }
}

pub fn key_path_for_profile(profile_path: &Path) -> PathBuf {
    profile_path.with_file_name(VAULT_KEY_FILENAME)
}

/// Dosyayı kardeş geçici dosyaya yazıp atomik olarak hedef konuma taşır.
/// `secret == true` ve Unix platformlarında izinler `0o600` olarak ayarlanır.
pub fn write_file_atomic(path: &Path, bytes: &[u8], secret: bool) -> Result<(), String> {
    if path.is_dir() {
        return Err(format!("Hedef yol bir dizin, dosya yazılamadı: {}", path.display()));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Hedef dizin oluşturulamadı: {e}"))?;
        }
    }
    let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp-{}-{seq}", std::process::id()));

    let write_res = (|| -> Result<(), String> {
        use std::io::Write;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if secret {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&tmp_path)
            .map_err(|e| format!("Geçici dosya oluşturulamadı: {e}"))?;
        #[cfg(unix)]
        if secret {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("Gizli dosya izinleri (0600) ayarlanamadı: {e}"))?;
        }
        #[cfg(not(unix))]
        let _ = secret;
        #[cfg(test)]
        let start = std::time::Instant::now();
        file.write_all(bytes)
            .map_err(|e| format!("Geçici dosyaya yazılamadı: {e}"))?;
        #[cfg(test)]
        crate::flush_bench::record(start, |s, t| s.write += t);
        #[cfg(test)]
        let start = std::time::Instant::now();
        file.sync_all()
            .map_err(|e| format!("Geçici dosya diske eşzamanlanamadı: {e}"))?;
        #[cfg(test)]
        crate::flush_bench::record(start, |s, t| s.sync += t);
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }

    #[cfg(test)]
    let start = std::time::Instant::now();
    let result = match std::fs::rename(&tmp_path, path) {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            #[cfg(windows)]
            {
                // Windows'ta hedef dosya zaten varsa bazı FS'lerde rename hata verebilir.
                // Hedefi yedekleyip taşı; başarısız olursa yedeği geri koy.
                let backup_path =
                    path.with_file_name(format!(".{file_name}.bak-{}-{seq}", std::process::id()));
                let had_existing = path.is_file();
                if had_existing {
                    let _ = std::fs::remove_file(&backup_path);
                    if std::fs::rename(path, &backup_path).is_err() {
                        let _ = std::fs::remove_file(&tmp_path);
                        return Err(format!("Atomik dosya değişimi başarısız: {rename_err}"));
                    }
                }
                match std::fs::rename(&tmp_path, path) {
                    Ok(()) => {
                        if had_existing {
                            let _ = std::fs::remove_file(&backup_path);
                        }
                        Ok(())
                    }
                    Err(e) => {
                        if had_existing {
                            let _ = std::fs::rename(&backup_path, path);
                        }
                        let _ = std::fs::remove_file(&tmp_path);
                        Err(format!("Atomik dosya değişimi başarısız: {e}"))
                    }
                }
            }
            #[cfg(not(windows))]
            {
                let _ = std::fs::remove_file(&tmp_path);
                Err(format!("Atomik dosya değişimi başarısız: {rename_err}"))
            }
        }
    };
    #[cfg(test)]
    crate::flush_bench::record(start, |s, t| {
        s.rename += t;
        s.writes += usize::from(result.is_ok());
    });
    result
}

fn write_secret_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_file_atomic(path, bytes, true)
}

#[cfg(windows)]
fn protect_key(raw: &[u8; 32]) -> Result<(String, String), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    use zeroize::Zeroize;

    let mut input = raw.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    let call_res = unsafe {
        CryptProtectData(
            &in_blob,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    input.zeroize();
    call_res.map_err(|e| format!("Windows DPAPI şifreleme hatası: {e}"))?;

    let protected = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let copy = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
        copy
    };

    Ok((
        format!("{DPAPI_KEY_PREFIX}{}", BASE64.encode(protected)),
        "Windows DPAPI (CryptProtectData)".to_string(),
    ))
}

#[cfg(windows)]
fn unprotect_stored_key(stored: &str) -> Result<([u8; 32], String), String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    use zeroize::Zeroize;

    if let Some(b64) = stored.strip_prefix(DPAPI_KEY_PREFIX) {
        let mut protected = BASE64
            .decode(b64)
            .map_err(|e| format!("DPAPI anahtarı Base64 çözülemedi: {e}"))?;
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: protected.len() as u32,
            pbData: protected.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();

        unsafe {
            CryptUnprotectData(
                &in_blob,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        }
        .map_err(|e| format!("Windows DPAPI çözme hatası: {e}"))?;

        let raw_vec = unsafe {
            let slice =
                std::slice::from_raw_parts_mut(out_blob.pbData, out_blob.cbData as usize);
            let copy = slice.to_vec();
            slice.zeroize();
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData as _)));
            copy
        };

        if raw_vec.len() != 32 {
            return Err(format!("Beklenmeyen anahtar uzunluğu: {}", raw_vec.len()));
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&raw_vec);
        return Ok((key, "Windows DPAPI (CryptProtectData)".to_string()));
    }

    if let Some(b64) = stored.strip_prefix(RAW_KEY_PREFIX) {
        let raw_vec = BASE64
            .decode(b64)
            .map_err(|e| format!("Anahtar Base64 çözülemedi: {e}"))?;
        if raw_vec.len() != 32 {
            return Err(format!("Beklenmeyen anahtar uzunluğu: {}", raw_vec.len()));
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&raw_vec);
        return Ok((key, "key-file (legacy)".to_string()));
    }

    Err("Desteklenmeyen kasa anahtarı biçimi".to_string())
}

#[cfg(not(windows))]
fn protect_key(raw: &[u8; 32]) -> Result<(String, String), String> {
    Ok((
        format!("{RAW_KEY_PREFIX}{}", BASE64.encode(raw)),
        "Yerel anahtar dosyası (0600)".to_string(),
    ))
}

#[cfg(not(windows))]
fn unprotect_stored_key(stored: &str) -> Result<([u8; 32], String), String> {
    let b64 = stored
        .strip_prefix(RAW_KEY_PREFIX)
        .ok_or_else(|| "Desteklenmeyen kasa anahtarı biçimi".to_string())?;
    let raw_vec = BASE64
        .decode(b64)
        .map_err(|e| format!("Anahtar Base64 çözülemedi: {e}"))?;
    if raw_vec.len() != 32 {
        return Err(format!("Beklenmeyen anahtar uzunluğu: {}", raw_vec.len()));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&raw_vec);
    Ok((key, "Yerel anahtar dosyası (0600)".to_string()))
}

/// Çalışma zamanında gösterilen güvenlik ve TLS yetenek özeti.
#[derive(Debug, Clone)]
pub struct SecurityCapabilities {
    pub rust_tls_stack: &'static str,
    pub webview_tls_stack: &'static str,
    pub hash_algorithms: &'static str,
    pub vault_cipher: &'static str,
    pub license: &'static str,
    pub sha256_self_test_input: &'static str,
    pub sha256_self_test_digest: String,
    pub sha256_self_test_ok: bool,
}

const SELF_TEST_VECTOR_INPUT: &str = "abc";
const SELF_TEST_VECTOR_EXPECTED: &str =
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

pub fn security_capabilities() -> SecurityCapabilities {
    let webview_tls_stack = if cfg!(target_os = "windows") {
        "Microsoft Edge WebView2 (Chromium / BoringSSL, TLS 1.2 & TLS 1.3)"
    } else if cfg!(target_os = "macos") {
        "WKWebView (Apple Network.framework, TLS 1.2 & TLS 1.3)"
    } else {
        "WebKitGTK (GnuTLS / OpenSSL, TLS 1.2 & TLS 1.3)"
    };
    let digest = sha256_hex(SELF_TEST_VECTOR_INPUT.as_bytes());
    let ok = digest == SELF_TEST_VECTOR_EXPECTED;

    SecurityCapabilities {
        rust_tls_stack: "reqwest 0.12 + rustls 0.23 + ring 0.17 + webpki-roots (min TLS 1.2, TLS 1.3 aktif)",
        webview_tls_stack,
        hash_algorithms: "SHA-256 + PBKDF2-HMAC-SHA256 (ring 0.17)",
        vault_cipher: "AES-256-GCM (96-bit rastgele nonce + origin/username AAD)",
        license: "MIT",
        sha256_self_test_input: SELF_TEST_VECTOR_INPUT,
        sha256_self_test_digest: digest,
        sha256_self_test_ok: ok,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_empty_vector() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn sha256_matches_nist_abc_vector() {
        assert_eq!(sha256_hex(b"abc"), SELF_TEST_VECTOR_EXPECTED);
        assert!(security_capabilities().sha256_self_test_ok);
    }

    #[test]
    fn pbkdf2_hmac_sha256_is_deterministic_and_salt_sensitive() {
        let k1 = derive_key_pbkdf2_sha256(b"parola", b"tuz-1", 1_000).unwrap();
        let k2 = derive_key_pbkdf2_sha256(b"parola", b"tuz-1", 1_000).unwrap();
        let k3 = derive_key_pbkdf2_sha256(b"parola", b"tuz-2", 1_000).unwrap();
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);
        assert!(derive_key_pbkdf2_sha256(b"parola", b"tuz", 0).is_err());
    }

    #[test]
    fn aes_gcm_roundtrip_uses_unique_nonces() {
        let cipher = VaultCipher::from_raw_key(VaultCipher::generate_random_key().unwrap());
        let aad = VaultCipher::credential_aad("https://example.com", "kutay");
        let c1 = cipher.encrypt("CokGizli123!", &aad).unwrap();
        let c2 = cipher.encrypt("CokGizli123!", &aad).unwrap();

        assert!(VaultCipher::is_encrypted(&c1));
        assert_ne!(c1, c2);
        assert!(!c1.contains("CokGizli123!"));
        assert_eq!(cipher.decrypt(&c1, &aad).unwrap(), "CokGizli123!");
        assert_eq!(cipher.decrypt(&c2, &aad).unwrap(), "CokGizli123!");
    }

    #[test]
    fn aes_gcm_rejects_wrong_aad_and_tampered_ciphertext() {
        let cipher = VaultCipher::from_raw_key([0x42; 32]);
        let aad = VaultCipher::credential_aad("https://a.example", "user");
        let wrong_aad = VaultCipher::credential_aad("https://b.example", "user");
        let encrypted = cipher.encrypt("secret", &aad).unwrap();

        assert!(cipher.decrypt(&encrypted, &wrong_aad).is_err());

        let b64 = encrypted.strip_prefix(ENC_PREFIX).unwrap();
        let mut raw = BASE64.decode(b64).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        let tampered = format!("{ENC_PREFIX}{}", BASE64.encode(raw));
        assert!(cipher.decrypt(&tampered, &aad).is_err());
    }

    #[test]
    fn decrypt_or_legacy_distinguishes_plaintext_and_encrypted() {
        let cipher = VaultCipher::from_raw_key([0x11; 32]);
        let aad = VaultCipher::credential_aad("https://example.com", "alice");

        let (plain, legacy) = cipher.decrypt_or_legacy("old-plain", &aad).unwrap();
        assert_eq!(plain, "old-plain");
        assert!(legacy);

        let enc = cipher.encrypt("new-secret", &aad).unwrap();
        let (plain2, legacy2) = cipher.decrypt_or_legacy(&enc, &aad).unwrap();
        assert_eq!(plain2, "new-secret");
        assert!(!legacy2);
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_vault_key_round_trips_on_windows() {
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-dpapi-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let profile_path = dir.join("profile.json");
        let key_path = key_path_for_profile(&profile_path);

        let c1 = VaultCipher::load_or_create_for_profile(&profile_path).unwrap();
        assert!(c1.key_backend().contains("DPAPI"));
        let stored_key_text = std::fs::read_to_string(&key_path).unwrap();
        assert!(stored_key_text.starts_with(DPAPI_KEY_PREFIX));

        let aad = VaultCipher::credential_aad("https://example.com", "user");
        let enc = c1.encrypt("dpapi-secret", &aad).unwrap();

        let c2 = VaultCipher::load_or_create_for_profile(&profile_path).unwrap();
        assert_eq!(c2.decrypt(&enc, &aad).unwrap(), "dpapi-secret");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_file_atomic_creates_and_replaces_without_leftover_tmp() {
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-atomic-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = dir.join("data.json");

        write_file_atomic(&target, b"first-version", true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"first-version");

        write_file_atomic(&target, b"second-version", false).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second-version");

        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["data.json"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_file_atomic_returns_error_when_target_is_directory() {
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-atomic-err-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target_as_dir = dir.join("occupied");
        std::fs::create_dir_all(&target_as_dir).unwrap();

        let err = write_file_atomic(&target_as_dir, b"payload", true);
        assert!(err.is_err(), "hedef dizinken atomik yazım hata dönmeli");

        // Geride artık .tmp dosyası bırakılmamalı
        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["occupied"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn write_file_atomic_secret_enforces_0600_mode_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-atomic-mode-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = dir.join("secret.key");
        write_file_atomic(&target, b"secret", true).unwrap();
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
