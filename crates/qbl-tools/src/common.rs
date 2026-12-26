//! Shared parts of `qbl-publish` and `qbl-seed` (contracts/cli.md): flags, logging,
//! exit codes.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use qbl_core::RelayChoice;
use qbl_core::channel::ChannelError;

/// Exit codes of contracts/cli.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Ok = 0,
    Usage = 1,
    Network = 2,
    Check = 3,
    Disk = 4,
}

/// An error with its exit code.
#[derive(Debug)]
pub struct Failure {
    pub code: Exit,
    pub message: String,
}

impl Failure {
    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            code: Exit::Usage,
            message: message.into(),
        }
    }
}

impl From<ChannelError> for Failure {
    fn from(e: ChannelError) -> Self {
        let code = match &e {
            ChannelError::InvalidChannelId
            | ChannelError::InvalidPublisherKey
            | ChannelError::InvalidManifest(_)
            | ChannelError::InvalidKind => Exit::Usage,
            ChannelError::NoSources | ChannelError::Network(_) | ChannelError::Cancelled => Exit::Network,
            ChannelError::BadSignature(_)
            | ChannelError::HashMismatch
            | ChannelError::VersionNotGreater { .. }
            | ChannelError::VersionConflict(_)
            | ChannelError::DocTooLarge { .. }
            | ChannelError::SeqNotGreater { .. } => Exit::Check,
            ChannelError::DiskFull { .. } => Exit::Disk,
            ChannelError::Io(_) => Exit::Disk,
        };
        Self {
            code,
            message: e.to_string(),
        }
    }
}

impl From<qbl_core::CoreError> for Failure {
    fn from(e: qbl_core::CoreError) -> Self {
        ChannelError::from(e).into()
    }
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        Self {
            code: Exit::Disk,
            message: e.to_string(),
        }
    }
}

/// Prints the failure and returns its exit code.
pub fn finish(result: Result<(), Failure>) -> std::process::ExitCode {
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(f) => {
            eprintln!("error: {}", f.message);
            std::process::ExitCode::from(f.code as u8)
        }
    }
}

/// Default data directory of a tool: `%LOCALAPPDATA%\<name>` on Windows,
/// `$HOME/.local/share/<name>` elsewhere (Termux included).
pub fn default_data_dir(name: &str) -> PathBuf {
    if cfg!(windows)
        && let Some(base) = std::env::var_os("LOCALAPPDATA")
    {
        return PathBuf::from(base).join(name);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    home.join(".local").join("share").join(name)
}

/// Expands a leading `~/` with `$HOME` (seed.toml paths).
pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

/// `--relay URL`: empty = public n0 relays.
pub fn relay_choice(url: Option<&str>) -> Result<RelayChoice, Failure> {
    match url.map(str::trim).filter(|u| !u.is_empty()) {
        None => Ok(RelayChoice::Default),
        Some("disabled") => Ok(RelayChoice::Disabled),
        Some(u) => RelayChoice::custom(u).map_err(|e| Failure::usage(e.to_string())),
    }
}

/// `90`, `90s`, `15m`, `2h`.
pub fn parse_duration(text: &str) -> Result<Duration, String> {
    let t = text.trim();
    let (num, mult) = match t.char_indices().last() {
        Some((i, 's')) => (&t[..i], 1),
        Some((i, 'm')) => (&t[..i], 60),
        Some((i, 'h')) => (&t[..i], 3600),
        _ => (t, 1),
    };
    num.trim()
        .parse::<u64>()
        .map(|n| Duration::from_secs(n * mult))
        .map_err(|_| format!("bad duration {text:?} (examples: 90, 90s, 15m, 2h)"))
}

/// Log file rotated by size: `<file>` and `<file>.1`, each at most `max` bytes.
#[derive(Clone)]
pub struct RotatingFile {
    inner: Arc<Mutex<(PathBuf, Option<File>, u64)>>,
    max: u64,
}

impl RotatingFile {
    pub fn open(path: &Path, max: u64) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let size = file.metadata()?.len();
        Ok(Self {
            inner: Arc::new(Mutex::new((path.to_path_buf(), Some(file), size))),
            max,
        })
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if g.2 + buf.len() as u64 > self.max {
            g.1 = None;
            let mut old = g.0.clone().into_os_string();
            old.push(".1");
            let _ = std::fs::rename(&g.0, &old);
            g.1 = Some(OpenOptions::new().create(true).append(true).open(&g.0)?);
            g.2 = 0;
        }
        let n = match g.1.as_mut() {
            Some(f) => f.write(buf)?,
            None => buf.len(),
        };
        g.2 += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        g.1.as_mut().map_or(Ok(()), |f| f.flush())
    }
}

/// Logging to stderr and, optionally, a rotated file (2 × 5 MB; with a file and a
/// non-terminal stderr — only the file).
/// Line format: `<rfc3339> <LEVEL> <message> key=value…`.
pub fn init_logging(level: &str, file: Option<&Path>) -> Result<(), Failure> {
    use tracing_subscriber::fmt::writer::MakeWriterExt;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        format!("{level},iroh=warn,iroh_blobs=warn,iroh_gossip=warn,noq=warn,noq_proto=warn,pkarr=warn").into()
    });
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_ansi(false);
    match file {
        Some(path) => {
            let rot = RotatingFile::open(path, 5 * 1024 * 1024)
                .map_err(|e| Failure::usage(format!("log file {}: {e}", path.display())))?;
            // Under a supervisor (stderr redirected into an unrotated file) the log goes
            // only to the rotated file; panics still reach stderr.
            if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
                builder.with_writer(std::io::stderr.and(move || rot.clone())).init();
            } else {
                builder.with_writer(move || rot.clone()).init();
            }
        }
        None => builder.with_writer(std::io::stderr).init(),
    }
    Ok(())
}

/// On Android, `netdev` and `n0-dns-resolver` probe the JVM context inside
/// `catch_unwind` and fall back without it; the default hook would still print each probe.
pub fn quiet_android_probes() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        if msg.contains("android context was not initialized") {
            return;
        }
        default(info);
    }));
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("90").unwrap(), Duration::from_secs(90));
        assert_eq!(parse_duration("15m").unwrap(), Duration::from_secs(900));
        assert_eq!(parse_duration("2h").unwrap(), Duration::from_secs(7200));
        assert!(parse_duration("soon").is_err());
    }

    #[test]
    fn rotation_keeps_two_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("seed.log");
        let mut f = RotatingFile::open(&path, 10).unwrap();
        f.write_all(b"12345678").unwrap();
        f.write_all(b"abcdefgh").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"abcdefgh");
        assert_eq!(std::fs::read(dir.path().join("seed.log.1")).unwrap(), b"12345678");
    }
}
