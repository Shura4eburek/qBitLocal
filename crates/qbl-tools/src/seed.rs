//! `qbl-seed`: headless seed node of an update channel (specs/002-update-channel,
//! contracts/cli.md, research R7). It also keeps and serves the current documents of the
//! channel and, with `--blobs <dir>`, mirrors every file of the directories
//! (specs/003-channel-docs-blobs).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use qbl_core::channel::{Channel, ChannelEvent, ChannelOptions};
use qbl_core::{CoreEvent, EndpointId, Node, NodeConfig, RelayChoice};
use qbl_tools::common::{Exit, Failure, default_data_dir, expand_home, finish, hex, init_logging, relay_choice};
use serde::{Deserialize, Serialize};

/// Status file of a running seed, rewritten every [`STATUS_EVERY`].
const STATUS_FILE: &str = "seed-status.json";
const STATUS_EVERY: Duration = Duration::from_secs(30);
/// `status` calls a file older than this stale.
const STALE_AFTER: u64 = 90;
const SUMMARY_EVERY: Duration = Duration::from_secs(600);

#[derive(Parser)]
#[command(name = "qbl-seed", version, about = "Headless seed node of a qBitLocal update channel")]
struct Cli {
    #[command(flatten)]
    common: Common,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args)]
struct Common {
    /// seed.toml (default, if present: ~/.config/qbl-seed/seed.toml; on Windows
    /// %LOCALAPPDATA%\qbl-seed\seed.toml).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Node data and the cache of versions (overrides `data_dir` of seed.toml).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Own relay URL; `disabled` — direct connections only (overrides `relay`).
    #[arg(long, global = true)]
    relay: Option<String>,
    #[arg(long, global = true, default_value = "info")]
    log_level: String,
    /// Machine-readable output of `status`.
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Runs the seed until SIGTERM/SIGINT.
    Run {
        #[arg(long)]
        channel: Option<String>,
        #[arg(long)]
        publisher: Option<String>,
        /// Versions kept in the cache.
        #[arg(long)]
        keep: Option<u8>,
        #[arg(long)]
        log_file: Option<PathBuf>,
        /// Mirror: serve every file of this directory by hash (repeatable).
        #[arg(long)]
        blobs: Vec<PathBuf>,
    },
    /// Prints the state of the local running seed (from its status file).
    Status,
    /// Diagnostics: start a node, print its network status, optionally download an invite.
    #[command(hide = true)]
    Spike {
        #[arg(long)]
        data_dir: PathBuf,
        /// Invite text (`qbl1…`) to download into `<data-dir>/dl`.
        #[arg(long)]
        invite: Option<String>,
        /// Own relay URL instead of the n0 relays.
        #[arg(long)]
        relay: Option<String>,
        /// Share this file and print its invite.
        #[arg(long)]
        share: Option<PathBuf>,
    },
}

/// `seed.toml` of contracts/cli.md.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SeedFile {
    channel: Option<String>,
    publisher: Option<String>,
    keep: Option<u8>,
    data_dir: Option<String>,
    relay: Option<String>,
    log_file: Option<String>,
    #[serde(default)]
    bootstrap: Vec<String>,
    /// Mirror directories (`--blobs`).
    #[serde(default)]
    blobs: Vec<String>,
}

/// Settings after merging seed.toml with the flags.
struct Settings {
    channel: String,
    publisher: String,
    keep: u8,
    data_dir: PathBuf,
    relay: RelayChoice,
    log_file: PathBuf,
    bootstrap: Vec<EndpointId>,
    blobs: Vec<PathBuf>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Status {
    channel: String,
    endpoint_id: String,
    pid: u32,
    started_at: u64,
    updated_at: u64,
    online: bool,
    home_relay: Option<String>,
    latest: Option<String>,
    versions: Vec<VersionStatus>,
    peers: Vec<PeerStatus>,
}

#[derive(Debug, Serialize, Deserialize)]
struct VersionStatus {
    version: String,
    size: u64,
    blake3: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct PeerStatus {
    id: String,
    conn: String,
}

fn main() -> ExitCode {
    qbl_tools::common::quiet_android_probes();
    let cli = Cli::parse();
    finish(dispatch(cli))
}

fn dispatch(cli: Cli) -> Result<(), Failure> {
    match cli.cmd {
        Cmd::Run {
            channel,
            publisher,
            keep,
            log_file,
            blobs,
        } => {
            let file = load_file(cli.common.config.as_deref())?;
            let s = settings(&cli.common, file, channel, publisher, keep, log_file, blobs)?;
            std::fs::create_dir_all(&s.data_dir)?;
            if let Some(dir) = s.log_file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            init_logging(&cli.common.log_level, Some(&s.log_file))?;
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(run(s))
        }
        Cmd::Status => {
            let file = load_file(cli.common.config.as_deref())?;
            status(&data_dir(&cli.common, &file), cli.common.json)
        }
        Cmd::Spike {
            data_dir,
            invite,
            relay,
            share,
        } => {
            init_logging(&cli.common.log_level, None)?;
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(spike(data_dir, invite, relay, share))
                .map_err(|e| Failure {
                    code: Exit::Network,
                    message: format!("{e:#}"),
                })
        }
    }
}

fn default_config() -> PathBuf {
    if cfg!(windows) {
        return default_data_dir("qbl-seed").join("seed.toml");
    }
    expand_home("~/.config/qbl-seed/seed.toml")
}

/// An explicit `--config` must exist; the default one is optional.
fn load_file(path: Option<&Path>) -> Result<SeedFile, Failure> {
    let (path, required) = match path {
        Some(p) => (p.to_path_buf(), true),
        None => (default_config(), false),
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).map_err(|e| Failure::usage(format!("{}: {e}", path.display()))),
        Err(e) if !required && e.kind() == std::io::ErrorKind::NotFound => Ok(SeedFile::default()),
        Err(e) => Err(Failure::usage(format!("{}: {e}", path.display()))),
    }
}

fn data_dir(common: &Common, file: &SeedFile) -> PathBuf {
    common
        .data_dir
        .clone()
        .or_else(|| file.data_dir.as_deref().map(expand_home))
        .unwrap_or_else(|| default_data_dir("qbl-seed"))
}

fn settings(
    common: &Common,
    file: SeedFile,
    channel: Option<String>,
    publisher: Option<String>,
    keep: Option<u8>,
    log_file: Option<PathBuf>,
    blobs: Vec<PathBuf>,
) -> Result<Settings, Failure> {
    let data_dir = data_dir(common, &file);
    let channel = channel
        .or(file.channel)
        .ok_or_else(|| Failure::usage("no channel: pass --channel or set `channel` in seed.toml"))?;
    let publisher = publisher
        .or(file.publisher)
        .ok_or_else(|| Failure::usage("no publisher: pass --publisher or set `publisher` in seed.toml"))?;
    let keep = keep.or(file.keep).unwrap_or(3);
    if keep == 0 {
        return Err(Failure::usage("keep must be at least 1"));
    }
    let relay = relay_choice(common.relay.as_deref().or(file.relay.as_deref()))?;
    let log_file = log_file
        .or_else(|| file.log_file.as_deref().map(expand_home))
        .unwrap_or_else(|| data_dir.join("seed.log"));
    let bootstrap = file
        .bootstrap
        .iter()
        .map(|b| {
            b.trim()
                .parse::<EndpointId>()
                .map_err(|e| Failure::usage(format!("bootstrap {b}: {e}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let blobs: Vec<PathBuf> = if blobs.is_empty() {
        file.blobs.iter().map(|b| expand_home(b)).collect()
    } else {
        blobs
    };
    for dir in &blobs {
        if !dir.is_dir() {
            return Err(Failure::usage(format!("--blobs {}: not a directory", dir.display())));
        }
    }
    Ok(Settings {
        channel,
        publisher,
        keep,
        data_dir,
        relay,
        log_file,
        bootstrap,
        blobs,
    })
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

async fn run(s: Settings) -> Result<(), Failure> {
    let mut opts = ChannelOptions::seed(&s.data_dir);
    opts.relay = s.relay;
    opts.keep = s.keep;
    opts.bootstrap = s.bootstrap;
    opts.mirror = !s.blobs.is_empty();
    let ch = Channel::open(&s.channel, &s.publisher, opts).await?;
    for dir in &s.blobs {
        match ch.provide_all(dir).await {
            Ok(r) => tracing::info!(dir = %dir.display(), files = r.files, bytes = r.bytes, "blobs.mirror"),
            Err(e) => {
                ch.close().await;
                return Err(Failure::usage(format!("--blobs {}: {e}", dir.display())));
            }
        }
    }
    let started_at = now_secs();
    tracing::info!(
        channel = %s.channel,
        endpoint = %ch.node().endpoint_id(),
        keep = s.keep,
        versions = ch.versions().len(),
        "seed.started"
    );
    let status_path = s.data_dir.join(STATUS_FILE);
    let mut events = ch.subscribe();
    let mut status_tick = tokio::time::interval(STATUS_EVERY);
    let mut summary_tick = tokio::time::interval(SUMMARY_EVERY);
    summary_tick.tick().await;
    let mut peers = None;
    let stop = shutdown_signal();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            () = &mut stop => break,
            ev = events.recv() => match ev {
                Ok(ChannelEvent::Sources { count }) => {
                    if peers != Some(count) {
                        peers = Some(count);
                        tracing::info!(count, "peers");
                    }
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
            _ = status_tick.tick() => {
                if let Err(e) = write_status(&ch, &s.channel, started_at, &status_path).await {
                    tracing::warn!("status file {}: {e}", status_path.display());
                }
            }
            _ = summary_tick.tick() => {
                let versions: Vec<String> = ch.versions().iter().map(|m| m.version.to_string()).collect();
                let docs: Vec<String> = ch
                    .document_kinds()
                    .into_iter()
                    .filter_map(|k| ch.document_seq(&k).map(|s| format!("{k}:{s}")))
                    .collect();
                tracing::info!(
                    versions = %versions.join(","),
                    docs = %docs.join(","),
                    peers = ch.sources(),
                    online = ch.node().net_status().online,
                    "summary"
                );
            }
        }
    }
    tracing::info!("seed.stopping");
    ch.close().await;
    let _ = std::fs::remove_file(&status_path);
    Ok(())
}

/// SIGTERM, SIGINT or Ctrl-C.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = tokio::signal::ctrl_c() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn write_status(ch: &Channel, channel: &str, started_at: u64, path: &Path) -> std::io::Result<()> {
    let node = ch.node();
    let net = node.net_status();
    let mut peers = Vec::new();
    for id in ch.online() {
        let conn = format!("{:?}", node.conn_type(id).await).to_lowercase();
        peers.push(PeerStatus { id: id.to_string(), conn });
    }
    let status = Status {
        channel: channel.to_string(),
        endpoint_id: node.endpoint_id().to_string(),
        pid: std::process::id(),
        started_at,
        updated_at: now_secs(),
        online: net.online,
        home_relay: net.home_relay,
        latest: ch.latest().map(|m| m.version.to_string()),
        versions: ch
            .versions()
            .iter()
            .map(|m| VersionStatus {
                version: m.version.to_string(),
                size: m.size,
                blake3: hex(&m.blake3),
            })
            .collect(),
        peers,
    };
    let json = serde_json::to_vec_pretty(&status).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

/// Exit 0 for a fresh status, 2 when the seed is not running or the file is stale.
fn status(data_dir: &Path, json: bool) -> Result<(), Failure> {
    let path = data_dir.join(STATUS_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| Failure {
        code: Exit::Network,
        message: format!("no running seed ({}: {e})", path.display()),
    })?;
    let st: Status = serde_json::from_str(&text).map_err(|e| Failure {
        code: Exit::Network,
        message: format!("{}: {e}", path.display()),
    })?;
    let age = now_secs().saturating_sub(st.updated_at);
    let stale = age > STALE_AFTER;
    if json {
        let mut v = serde_json::to_value(&st).map_err(|e| Failure::usage(e.to_string()))?;
        v["stale"] = stale.into();
        v["age_secs"] = age.into();
        println!("{v}");
    } else {
        println!("channel:   {}", st.channel);
        println!("endpoint:  {}", st.endpoint_id);
        println!("pid:       {}", st.pid);
        println!(
            "network:   {}{}",
            if st.online { "online" } else { "offline" },
            st.home_relay.as_deref().map(|r| format!(" (relay {r})")).unwrap_or_default()
        );
        println!("latest:    {}", st.latest.as_deref().unwrap_or("-"));
        for v in &st.versions {
            println!("version:   {} {} bytes blake3 {}", v.version, v.size, v.blake3);
        }
        println!("peers:     {}", st.peers.len());
        for p in &st.peers {
            println!("  {} {}", p.id, p.conn);
        }
        println!("updated:   {age} s ago{}", if stale { " (stale)" } else { "" });
    }
    if stale {
        return Err(Failure {
            code: Exit::Network,
            message: format!("status is stale ({age} s old): the seed is not running"),
        });
    }
    Ok(())
}

async fn spike(
    data_dir: PathBuf,
    invite: Option<String>,
    relay: Option<String>,
    share: Option<PathBuf>,
) -> Result<()> {
    std::fs::create_dir_all(&data_dir)?;
    let mut cfg = NodeConfig::new(&data_dir, &data_dir);
    if let Some(url) = relay {
        cfg.relay = Some(RelayChoice::custom(&url)?);
    }
    let node = Node::start(cfg).await.context("node start")?;
    println!("endpoint_id {}", node.endpoint_id());
    let mut events = node.subscribe();
    if let Some(path) = share {
        let rec = node.create_share(&path).await.context("create share")?;
        println!("invite {}", node.share_invite_text(&qbl_core::id_to_hex(&rec.id)).await?);
    }
    let mut senders = Vec::new();
    if let Some(text) = invite {
        if let Ok(inv) = qbl_core::invite::InviteV1::decode(&text) {
            senders = inv.providers.iter().map(|p| p.id).collect();
        }
        let rec = node
            .start_download(&text, Some(data_dir.join("dl")), None)
            .await
            .context("start download")?;
        println!("download {} bytes", rec.total_bytes);
    }
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = tick.tick() => {
                let s = node.net_status();
                println!(
                    "net online={} home_relay={:?} direct_addrs={}",
                    s.online, s.home_relay, s.direct_addrs_count
                );
                for id in &senders {
                    println!("conn {} {:?}", id.fmt_short(), node.conn_type(*id).await);
                }
            }
            ev = events.recv() => match ev {
                Ok(CoreEvent::TransferProgress(items)) => {
                    for i in items {
                        println!("progress {:?}", i);
                    }
                }
                Ok(CoreEvent::TransferState { id, state, error }) => {
                    println!("state {id} {state} {error:?}");
                }
                Ok(CoreEvent::PeersUpdate { peers, .. }) => {
                    for p in peers {
                        println!("peer {:?}", p);
                    }
                }
                _ => {}
            }
        }
    }
    node.shutdown().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn common() -> Common {
        Common {
            config: None,
            data_dir: None,
            relay: None,
            log_level: "info".into(),
            json: false,
        }
    }

    #[test]
    fn flags_override_the_file() {
        let file: SeedFile = toml::from_str(
            r#"
channel = "file-channel"
publisher = "file-pk"
keep = 5
data_dir = "/srv/seed"
relay = ""
bootstrap = []
"#,
        )
        .unwrap();
        let s = settings(&common(), file, Some("flag-channel".into()), None, Some(2), None, vec![]).unwrap();
        assert_eq!(s.channel, "flag-channel");
        assert_eq!(s.publisher, "file-pk");
        assert_eq!(s.keep, 2);
        assert_eq!(s.data_dir, PathBuf::from("/srv/seed"));
        assert_eq!(s.log_file, PathBuf::from("/srv/seed").join("seed.log"));
        assert!(matches!(s.relay, RelayChoice::Default));
    }

    #[test]
    fn unknown_keys_and_missing_channel_are_usage_errors() {
        assert!(toml::from_str::<SeedFile>("chanel = \"x\"").is_err());
        let e = settings(&common(), SeedFile::default(), None, Some("pk".into()), None, None, vec![]).err().unwrap();
        assert_eq!(e.code, Exit::Usage);
    }

    #[test]
    fn blobs_from_config_flag_override_and_missing_dir() {
        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();
        let toml = format!(
            "channel = \"c\"\npublisher = \"pk\"\nblobs = ['{}']\n",
            dir1.path().display()
        );
        let file: SeedFile = toml::from_str(&toml).unwrap();
        let s = settings(&common(), file, None, None, None, None, vec![]).unwrap();
        assert_eq!(s.blobs, vec![dir1.path().to_path_buf()]);

        let file: SeedFile = toml::from_str(&toml).unwrap();
        let s = settings(&common(), file, None, None, None, None, vec![dir2.path().to_path_buf()]).unwrap();
        assert_eq!(s.blobs, vec![dir2.path().to_path_buf()]);

        let missing = dir1.path().join("does-not-exist");
        let e = settings(&common(), SeedFile::default(), Some("c".into()), Some("pk".into()), None, None, vec![missing])
            .err()
            .unwrap();
        assert_eq!(e.code, Exit::Usage);
    }

    #[test]
    fn stale_status_exits_with_2() {
        let dir = tempfile::tempdir().unwrap();
        let st = Status {
            channel: "c".into(),
            endpoint_id: "e".into(),
            pid: 1,
            started_at: 0,
            updated_at: now_secs() - STALE_AFTER - 10,
            online: true,
            home_relay: None,
            latest: None,
            versions: Vec::new(),
            peers: Vec::new(),
        };
        std::fs::write(dir.path().join(STATUS_FILE), serde_json::to_vec(&st).unwrap()).unwrap();
        assert_eq!(status(dir.path(), true).err().unwrap().code, Exit::Network);
        let missing = tempfile::tempdir().unwrap();
        assert_eq!(status(missing.path(), false).err().unwrap().code, Exit::Network);
    }
}
