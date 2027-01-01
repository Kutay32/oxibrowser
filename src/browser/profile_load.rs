//! Distinguish a new profile from a failed read before enabling background writes.
use super::ProfileData;
use crate::crypto::VaultCipher;
use std::{fs, io::ErrorKind, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WriteBlock {
    Read,
    Invalid,
    Vault,
    Migration,
    Directory,
}

impl WriteBlock {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Read => "Profil okunamadı. Dosyanın erişim izinlerini ve başka bir uygulamada açık olup olmadığını kontrol edin.",
            Self::Invalid => "Profil dosyası geçerli bir OxiBrowser profili değil. Dosya değiştirilmedi.",
            Self::Vault => "Kasa anahtarı yüklenemedi. Profil ile ona ait vault.key dosyasını birlikte kontrol edin.",
            Self::Migration => "Yer imleri için geçiş yedeği oluşturulamadı. Profil değiştirilmedi.",
            Self::Directory => "Profil dosyasının yerinde bir klasör var.",
        }
    }
}

pub(super) struct Loaded {
    pub data: ProfileData,
    pub raw: Option<String>,
    pub vault: VaultCipher,
    pub block: Option<WriteBlock>,
}

fn read(path: &Path) -> Result<(ProfileData, Option<String>, Option<WriteBlock>), WriteBlock> {
    match fs::symlink_metadata(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok((ProfileData::default(), None, None));
        }
        // A directory can only be retried explicitly after the obstruction is removed.
        Ok(meta) if meta.is_dir() => {
            return Ok((ProfileData::default(), None, Some(WriteBlock::Directory)));
        }
        Ok(meta) if meta.is_file() => {}
        _ => return Err(WriteBlock::Read),
    }
    let raw = fs::read_to_string(path).map_err(|err| match err.kind() {
        ErrorKind::InvalidData => WriteBlock::Invalid,
        _ => WriteBlock::Read,
    })?;
    // Serde can also deserialize a struct from a sequence. Profiles are JSON objects.
    if !raw.trim_start().starts_with('{') {
        return Err(WriteBlock::Invalid);
    }
    let data = serde_json::from_str(&raw).map_err(|_| WriteBlock::Invalid)?;
    Ok((data, Some(raw), None))
}

impl Loaded {
    pub(super) fn open(path: &Path) -> Self {
        let (data, raw, mut block) =
            read(path).unwrap_or_else(|why| (ProfileData::default(), None, Some(why)));
        let vault = if matches!(block, None | Some(WriteBlock::Directory)) {
            let encrypted = data
                .passwords
                .iter()
                .any(|p| VaultCipher::is_encrypted(&p.password));
            let result = if encrypted {
                VaultCipher::load_existing_for_profile(path)
            } else {
                VaultCipher::load_or_create_for_profile(path)
            };
            result.map_err(|_| block = Some(WriteBlock::Vault)).ok()
        } else {
            None
        };
        // An ephemeral key must never back a persistent profile.
        let vault = vault.unwrap_or_else(|| {
            VaultCipher::from_raw_key(
                VaultCipher::generate_random_key()
                    .expect("Geçici profil için rastgele anahtar üretilemedi"),
            )
        });
        Self {
            data,
            raw,
            vault,
            block,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_metadata_lookup_does_not_initialize_a_new_profile() {
        let path = Path::new("invalid\0profile.json");
        let loaded = Loaded::open(path);
        assert_eq!(loaded.block, Some(WriteBlock::Read));
        assert!(loaded.raw.is_none());
    }
}
