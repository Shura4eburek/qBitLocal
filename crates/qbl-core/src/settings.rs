//! User settings (`settings.json`), see data-model.md.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::{CoreError, Result};

const FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Ru,
    En,
}

/// Unknown fields are ignored, missing ones take their default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub autostart: bool,
    pub start_minimized: bool,
    pub close_to_tray: bool,
    pub download_dir: PathBuf,
    /// 0 = unlimited.
    pub download_limit_kbps: u64,
    /// 0 = unlimited.
    pub upload_limit_kbps: u64,
    pub max_connections_total: u32,
    pub max_peers_per_share: u32,
    pub idle_disconnect_min: u32,
    /// `None` = public n0 relays.
    pub relay_url: Option<String>,
    pub use_dht: bool,
    pub theme: Theme,
    pub language: Language,
    pub notifications: bool,
    pub keep_seeding_after_complete: bool,
    /// First-run onboarding finished.
    pub onboarded: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            autostart: false,
            start_minimized: true,
            close_to_tray: true,
            download_dir: default_download_dir(),
            download_limit_kbps: 0,
            upload_limit_kbps: 0,
            max_connections_total: 100,
            max_peers_per_share: 8,
            idle_disconnect_min: 5,
            relay_url: None,
            use_dht: false,
            theme: Theme::System,
            language: Language::Ru,
            notifications: true,
            keep_seeding_after_complete: true,
            onboarded: false,
        }
    }
}

fn default_download_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("Downloads"))
        .join("qBitLocal")
}

impl Settings {
    /// Reads `settings.json`; a missing file yields the defaults.
    pub fn load(config_dir: &Path) -> Result<Self> {
        let bytes = match fs::read(config_dir.join(FILE_NAME)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let settings: Self = serde_json::from_slice(&bytes)
            .map_err(|e| CoreError::Internal(format!("invalid {FILE_NAME}: {e}")))?;
        settings.validate()?;
        Ok(settings)
    }

    /// Validates and atomically writes `settings.json`.
    pub fn save(&self, config_dir: &Path) -> Result<()> {
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| CoreError::Internal(format!("serialize settings: {e}")))?;
        fs::create_dir_all(config_dir)?;
        write_atomic(&config_dir.join(FILE_NAME), &bytes)
    }

    pub fn validate(&self) -> Result<()> {
        let invalid = |msg: &str| Err(CoreError::Internal(format!("invalid settings: {msg}")));
        if let Some(url) = &self.relay_url {
            let ok = url
                .parse::<iroh::RelayUrl>()
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some());
            if !ok {
                return invalid("relay_url must be an http(s) URL");
            }
        }
        if !(1..=64).contains(&self.max_peers_per_share) {
            return invalid("max_peers_per_share must be 1..=64");
        }
        if !(1..=1000).contains(&self.max_connections_total) {
            return invalid("max_connections_total must be 1..=1000");
        }
        if !(1..=120).contains(&self.idle_disconnect_min) {
            return invalid("idle_disconnect_min must be 1..=120");
        }
        Ok(())
    }
}

/// Writes through a temporary file and renames it over `path`.
/// On Unix the file is readable by the owner only.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}-{n}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);

    let write = || -> std::io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    };
    write().map_err(|e| {
        // Best effort: the original error matters more than a leftover tmp file.
        let _ = fs::remove_file(&tmp);
        e.into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::load(dir.path()).unwrap();
        assert_eq!(s, Settings::default());
        assert!(!s.use_dht);
        assert_eq!(s.max_peers_per_share, 8);
        assert!(s.download_dir.ends_with("qBitLocal"));
        s.validate().unwrap();
    }

    #[test]
    fn roundtrip_and_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Settings {
            relay_url: Some("https://relay.example.com".into()),
            theme: Theme::Dark,
            ..Settings::default()
        };
        s.save(dir.path()).unwrap();
        s.upload_limit_kbps = 1024;
        s.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap(), s);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn unknown_ignored_missing_defaulted() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(FILE_NAME),
            r#"{"autostart":true,"future_field":1}"#,
        )
        .unwrap();
        let s = Settings::load(dir.path()).unwrap();
        assert!(s.autostart);
        assert_eq!(s.max_connections_total, 100);
    }

    #[test]
    fn rejects_bad_values() {
        let bad = |f: fn(&mut Settings)| {
            let mut s = Settings::default();
            f(&mut s);
            assert!(s.validate().is_err(), "{s:?}");
        };
        bad(|s| s.relay_url = Some("ftp://host".into()));
        bad(|s| s.relay_url = Some("not a url".into()));
        bad(|s| s.relay_url = Some(String::new()));
        bad(|s| s.max_peers_per_share = 0);
        bad(|s| s.max_peers_per_share = 65);
        bad(|s| s.max_connections_total = 1001);
        bad(|s| s.idle_disconnect_min = 0);
        bad(|s| s.idle_disconnect_min = 121);
    }

    #[test]
    fn negative_limit_and_garbage_fail_load() {
        let dir = tempfile::tempdir().unwrap();
        for body in [r#"{"upload_limit_kbps":-1}"#, "{"] {
            fs::write(dir.path().join(FILE_NAME), body).unwrap();
            assert!(Settings::load(dir.path()).is_err(), "{body}");
        }
    }
}
