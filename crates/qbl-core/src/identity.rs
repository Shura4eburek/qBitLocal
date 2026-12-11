//! Node identity: `identity.key` (32-byte ed25519 secret) and `profile.json` (nickname).

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use iroh::SecretKey;
use serde::{Deserialize, Serialize};

use crate::settings::write_atomic;
use crate::{CoreError, Result};

const KEY_FILE: &str = "identity.key";
const PROFILE_FILE: &str = "profile.json";
const MAX_NICKNAME_CHARS: usize = 32;
const FALLBACK_NICKNAME: &str = "user";

#[derive(Debug, Clone)]
pub struct Identity {
    pub secret_key: SecretKey,
    pub nickname: String,
    data_dir: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Profile {
    nickname: String,
}

impl Identity {
    /// Loads the identity from `data_dir`, generating the key on first run.
    /// A damaged key file is an error and is never overwritten.
    pub fn load_or_create(data_dir: &Path) -> Result<Self> {
        fs::create_dir_all(data_dir)?;
        let secret_key = load_or_create_key(&data_dir.join(KEY_FILE))?;
        let nickname = match fs::read(data_dir.join(PROFILE_FILE)) {
            Ok(bytes) => {
                let profile: Profile = serde_json::from_slice(&bytes)
                    .map_err(|e| CoreError::Internal(format!("invalid {PROFILE_FILE}: {e}")))?;
                validate_nickname(&profile.nickname)?
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                default_nickname(std::env::var("USERNAME").ok(), std::env::var("USER").ok())
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            secret_key,
            nickname,
            data_dir: data_dir.to_path_buf(),
        })
    }

    /// Trims, validates (1–32 characters) and persists the nickname.
    pub fn set_nickname(&mut self, nickname: &str) -> Result<()> {
        let nickname = validate_nickname(nickname)?;
        let bytes = serde_json::to_vec_pretty(&Profile {
            nickname: nickname.clone(),
        })
        .map_err(|e| CoreError::Internal(format!("serialize profile: {e}")))?;
        write_atomic(&self.data_dir.join(PROFILE_FILE), &bytes)?;
        self.nickname = nickname;
        Ok(())
    }
}

fn load_or_create_key(path: &Path) -> Result<SecretKey> {
    match fs::read(path) {
        Ok(bytes) => {
            let bytes: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
                CoreError::Internal(format!(
                    "{KEY_FILE} is damaged: expected 32 bytes, got {}",
                    bytes.len()
                ))
            })?;
            Ok(SecretKey::from_bytes(&bytes))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let key = SecretKey::generate();
            write_atomic(path, &key.to_bytes())?;
            Ok(key)
        }
        Err(e) => Err(e.into()),
    }
}

fn validate_nickname(nickname: &str) -> Result<String> {
    let nickname = nickname.trim();
    let len = nickname.chars().count();
    if len == 0 || len > MAX_NICKNAME_CHARS || nickname.chars().any(char::is_control) {
        return Err(CoreError::Internal(format!(
            "invalid nickname: expected 1..={MAX_NICKNAME_CHARS} printable characters"
        )));
    }
    Ok(nickname.to_owned())
}

/// OS user name (`USERNAME`, then `USER`), cut to the allowed length.
fn default_nickname(username: Option<String>, user: Option<String>) -> String {
    [username, user]
        .into_iter()
        .flatten()
        .find_map(|name| {
            let name: String = name.trim().chars().take(MAX_NICKNAME_CHARS).collect();
            validate_nickname(&name).ok()
        })
        .unwrap_or_else(|| FALLBACK_NICKNAME.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_persisted() {
        let dir = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(dir.path()).unwrap();
        let b = Identity::load_or_create(dir.path()).unwrap();
        assert_eq!(a.secret_key.public(), b.secret_key.public());
        assert_eq!(fs::read(dir.path().join(KEY_FILE)).unwrap().len(), 32);
        assert!(!a.nickname.is_empty());
    }

    #[test]
    fn damaged_key_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(KEY_FILE), b"short").unwrap();
        assert!(Identity::load_or_create(dir.path()).is_err());
        assert_eq!(fs::read(dir.path().join(KEY_FILE)).unwrap(), b"short");
    }

    #[test]
    fn nickname_validation_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let mut id = Identity::load_or_create(dir.path()).unwrap();
        id.set_nickname("  Мамору  ").unwrap();
        assert_eq!(id.nickname, "Мамору");
        id.set_nickname(&"я".repeat(32)).unwrap();
        for bad in ["", "   ", "a\nb", &"я".repeat(33)] {
            assert!(id.set_nickname(bad).is_err(), "{bad:?}");
        }
        let loaded = Identity::load_or_create(dir.path()).unwrap();
        assert_eq!(loaded.nickname, "я".repeat(32));
    }

    #[test]
    fn default_nickname_fallbacks() {
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(default_nickname(s("win"), s("nix")), "win");
        assert_eq!(default_nickname(None, s("nix")), "nix");
        assert_eq!(default_nickname(s("  "), None), "user");
        assert_eq!(default_nickname(s(&"a".repeat(40)), None), "a".repeat(32));
    }
}
