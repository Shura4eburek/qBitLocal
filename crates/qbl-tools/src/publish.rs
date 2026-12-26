//! `qbl-publish`: key, channel, release and document publishing of an update channel
//! (specs/002-update-channel/contracts/cli.md, specs/003-channel-docs-blobs/contracts/cli.md).

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use qbl_core::channel::{
    Channel, ChannelOptions, ChannelRole, PublishOutcome, PublishRequest, PublisherSecret,
};
use qbl_core::room::id::RoomSecret;
use qbl_tools::common::{Failure, default_data_dir, finish, hex, init_logging, parse_duration, relay_choice};

#[derive(Parser)]
#[command(name = "qbl-publish", version, about = "Publisher of a qBitLocal update channel")]
struct Cli {
    #[command(flatten)]
    common: Common,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args)]
struct Common {
    /// Node data of the publisher (identity, shares, channel state).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Own relay URL instead of the public n0 relays; `disabled` — direct connections only.
    #[arg(long, global = true)]
    relay: Option<String>,
    #[arg(long, global = true, default_value = "info")]
    log_level: String,
    /// Machine-readable result on stdout.
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Cmd {
    /// Creates the publisher key.
    Keygen {
        #[arg(long, default_value = "publisher.key")]
        out: PathBuf,
        /// Replace an existing key (the old one is renamed to `.bak-<time>`).
        #[arg(long)]
        force: bool,
    },
    /// Prints the public key of a key file.
    Pubkey {
        #[arg(long, default_value = "publisher.key")]
        key: PathBuf,
    },
    /// Channel commands.
    Channel {
        #[command(subcommand)]
        cmd: ChannelCmd,
    },
    /// Publishes an archive as a new version.
    Publish {
        archive: PathBuf,
        #[arg(long)]
        channel: String,
        #[arg(long)]
        version: String,
        #[arg(long, conflicts_with = "notes_file")]
        notes: Option<String>,
        #[arg(long)]
        notes_file: Option<PathBuf>,
        #[arg(long, default_value = "")]
        build_id: String,
        #[arg(long, default_value = "publisher.key")]
        key: PathBuf,
        /// Give up waiting for the first full copy after this long (90, 15m, 2h).
        #[arg(long, value_parser = parse_duration)]
        wait_timeout: Option<Duration>,
        /// Keep serving after the first full copy until Ctrl-C.
        #[arg(long)]
        linger: bool,
    },
    /// Publishes a file as the signed document `kind` (≤ 4 MiB).
    Doc {
        kind: String,
        file: PathBuf,
        #[arg(long)]
        channel: String,
        #[arg(long, default_value = "publisher.key")]
        key: PathBuf,
        /// Explicit seq (default: one above the highest known).
        #[arg(long)]
        seq: Option<u64>,
        /// Give up waiting for another node to hold the document after this long.
        #[arg(long, value_parser = parse_duration)]
        wait_timeout: Option<Duration>,
        /// Keep serving after the first copy until Ctrl-C.
        #[arg(long)]
        linger: bool,
    },
    /// Documents of the channel: kind, current seq, how many online members hold it.
    DocStatus {
        #[arg(long)]
        channel: String,
        #[arg(long, default_value = "publisher.key")]
        key: PathBuf,
    },
    /// Prints `blake3 size path` of files (to write a catalog).
    Hash {
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Online members, the latest version and who holds each version completely.
    Status {
        #[arg(long)]
        channel: String,
        #[arg(long, default_value = "publisher.key")]
        key: PathBuf,
    },
}

#[derive(Subcommand)]
enum ChannelCmd {
    /// Creates a channel ID for this key.
    New {
        #[arg(long, default_value = "publisher.key")]
        key: PathBuf,
    },
}

fn main() -> ExitCode {
    qbl_tools::common::quiet_android_probes();
    let cli = Cli::parse();
    finish(run(cli))
}

fn run(cli: Cli) -> Result<(), Failure> {
    match cli.cmd {
        Cmd::Keygen { out, force } => keygen(&out, force, cli.common.json),
        Cmd::Pubkey { key } => {
            let k = load_key(&key)?;
            println!("{}", k.public().display());
            Ok(())
        }
        Cmd::Channel {
            cmd: ChannelCmd::New { key },
        } => {
            let k = load_key(&key)?;
            let id = RoomSecret::random().display();
            if cli.common.json {
                println!(
                    "{}",
                    serde_json::json!({ "channel": id, "publisher": k.public().display() })
                );
            } else {
                println!("channel: {id}");
                println!("publisher: {}", k.public().display());
            }
            Ok(())
        }
        Cmd::Publish {
            archive,
            channel,
            version,
            notes,
            notes_file,
            build_id,
            key,
            wait_timeout,
            linger,
        } => {
            init_logging(&cli.common.log_level, None)?;
            let notes = match (notes, notes_file) {
                (Some(n), _) => n,
                (None, Some(f)) => std::fs::read_to_string(&f)
                    .map_err(|e| Failure::usage(format!("notes file {}: {e}", f.display())))?,
                (None, None) => String::new(),
            };
            let req = PublishRequest {
                archive,
                version,
                notes,
                build_id,
            };
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(publish(&cli.common, &channel, &key, req, wait_timeout, linger))
        }
        Cmd::Doc { kind, file, channel, key, seq, wait_timeout, linger } => {
            init_logging(&cli.common.log_level, None)?;
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(doc(&cli.common, &channel, &key, &kind, &file, seq, wait_timeout, linger))
        }
        Cmd::DocStatus { channel, key } => {
            init_logging(&cli.common.log_level, None)?;
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(doc_status(&cli.common, &channel, &key))
        }
        Cmd::Hash { files } => {
            for f in files {
                let file = std::fs::File::open(&f).map_err(|e| Failure::usage(format!("{}: {e}", f.display())))?;
                let mut h = blake3::Hasher::new();
                let size = h.update_reader(file)?.count();
                let hash = h.finalize();
                if cli.common.json {
                    println!("{}", serde_json::json!({ "blake3": hash.to_hex().to_string(), "size": size, "path": f }));
                } else {
                    println!("{}  {size}  {}", hash.to_hex(), f.display());
                }
            }
            Ok(())
        }
        Cmd::Status { channel, key } => {
            init_logging(&cli.common.log_level, None)?;
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(status(&cli.common, &channel, &key))
        }
    }
}

fn load_key(path: &PathBuf) -> Result<PublisherSecret, Failure> {
    PublisherSecret::load(path).map_err(|e| Failure::usage(format!("key {}: {e}", path.display())))
}

fn keygen(out: &PathBuf, force: bool, json: bool) -> Result<(), Failure> {
    if out.exists() {
        if !force {
            return Err(Failure::usage(format!(
                "{} already exists; use --force to replace it (the old key is kept as .bak)",
                out.display()
            )));
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        let mut bak = out.clone().into_os_string();
        bak.push(format!(".bak-{ts}"));
        std::fs::rename(out, &bak)?;
        eprintln!("old key moved to {}", PathBuf::from(bak).display());
    }
    let key = PublisherSecret::generate();
    key.save_new(out).map_err(|e| Failure::usage(format!("{}: {e}", out.display())))?;
    if json {
        println!("{}", serde_json::json!({ "key": out, "publisher": key.public().display() }));
    } else {
        println!("{}", key.public().display());
    }
    Ok(())
}

async fn open(common: &Common, channel: &str, key: &PublisherSecret) -> Result<Channel, Failure> {
    let mut opts = ChannelOptions::new(
        common
            .data_dir
            .clone()
            .unwrap_or_else(|| default_data_dir("qbl-publish")),
    );
    opts.relay = relay_choice(common.relay.as_deref())?;
    opts.role = ChannelRole::Publisher;
    Ok(Channel::open(channel, &key.public().display(), opts).await?)
}

async fn publish(
    common: &Common,
    channel: &str,
    key_path: &PathBuf,
    req: PublishRequest,
    wait_timeout: Option<Duration>,
    linger: bool,
) -> Result<(), Failure> {
    let key = load_key(key_path)?;
    let ch = open(common, channel, &key).await?;
    let result = async {
        let outcome = ch.publish(&key, req).await?;
        let m = outcome.manifest().clone();
        let what = match outcome {
            PublishOutcome::Published(_) => "published",
            PublishOutcome::Resumed(_) => "already published, serving again",
        };
        eprintln!(
            "{what}: {} ({} bytes, blake3 {}), waiting for the first full copy…",
            m.version,
            m.size,
            hex(&m.blake3)
        );
        let progress = async {
            let mut last = Vec::new();
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                let now = ch.replication(&m);
                if now != last {
                    for (peer, have) in &now {
                        eprintln!("upload: {peer} {have}/{}", m.size);
                    }
                    last = now;
                }
            }
        };
        let replicated = tokio::select! {
            r = ch.wait_replicated(&m, wait_timeout) => r,
            () = progress => unreachable!("the progress loop never ends"),
            _ = tokio::signal::ctrl_c() => {
                return Err(Failure {
                    code: qbl_tools::common::Exit::Network,
                    message: "interrupted: no other node has a full copy yet".into(),
                });
            }
        };
        let peer = replicated.map_err(|_| Failure {
            code: qbl_tools::common::Exit::Network,
            message: "timeout: no other node has a full copy yet".into(),
        })?;
        if common.json {
            println!(
                "{}",
                serde_json::json!({ "version": m.version.to_string(), "blake3": hex(&m.blake3), "replicated": peer.to_string() })
            );
        } else {
            println!("replicated: {peer}");
        }
        if linger {
            eprintln!("serving until Ctrl-C…");
            let _ = tokio::signal::ctrl_c().await;
        }
        Ok(())
    }
    .await;
    ch.close().await;
    result
}

#[allow(clippy::too_many_arguments)]
async fn doc(
    common: &Common,
    channel: &str,
    key_path: &PathBuf,
    kind: &str,
    file: &PathBuf,
    seq: Option<u64>,
    wait_timeout: Option<Duration>,
    linger: bool,
) -> Result<(), Failure> {
    const MAX: u64 = qbl_core::channel::doc::MAX_DOC_BYTES;
    if !qbl_core::channel::doc::valid_kind(kind) {
        return Err(qbl_core::channel::ChannelError::InvalidKind.into());
    }
    let key = load_key(key_path)?;
    let size = std::fs::metadata(file)
        .map_err(|e| Failure::usage(format!("{}: {e}", file.display())))?
        .len();
    if size > MAX {
        return Err(Failure {
            code: qbl_tools::common::Exit::Check,
            message: format!(
                "{} is {size} bytes, a document is at most {MAX}: put the file in `qbl-seed --blobs <dir>` and refer to its hash (qbl-publish hash) from the document",
                file.display()
            ),
        });
    }
    let content = {
        use std::io::Read;
        let mut buf = Vec::new();
        std::fs::File::open(file)?
            .take(MAX + 1)
            .read_to_end(&mut buf)?;
        buf
    };
    if content.len() as u64 > MAX {
        let size = content.len() as u64;
        return Err(Failure {
            code: qbl_tools::common::Exit::Check,
            message: format!(
                "{} is {size} bytes, a document is at most {MAX}: put the file in `qbl-seed --blobs <dir>` and refer to its hash (qbl-publish hash) from the document",
                file.display()
            ),
        });
    }
    let ch = open(common, channel, &key).await?;
    let result = async {
        let answered = ch.refresh(Duration::from_secs(30)).await.is_ok();
        if !answered && seq.is_none() && ch.document_seq(kind).is_none() && !ch.published_doc_seq(kind).await {
            return Err(Failure::usage(
                "nobody of the channel answered and this PC has not published this kind: give --seq",
            ));
        }
        let out = ch.publish_doc(&key, kind, content, seq).await?;
        if out.published {
            eprintln!("doc: {} seq={} blake3={}", out.kind, out.seq, out.blake3.to_hex());
        } else {
            eprintln!("doc: {} seq={} already published, serving again", out.kind, out.seq);
        }
        eprintln!("waiting for another node to hold it…");
        let replicated = tokio::select! {
            r = ch.wait_doc_replicated(kind, out.seq, wait_timeout) => r,
            _ = tokio::signal::ctrl_c() => {
                return Err(Failure {
                    code: qbl_tools::common::Exit::Network,
                    message: "interrupted: no other node holds the document yet".into(),
                });
            }
        };
        let peer = replicated.map_err(|_| Failure {
            code: qbl_tools::common::Exit::Network,
            message: "timeout: no other node holds the document yet".into(),
        })?;
        if common.json {
            println!(
                "{}",
                serde_json::json!({ "kind": out.kind, "seq": out.seq, "blake3": out.blake3.to_hex().to_string(), "replicated": peer.to_string() })
            );
        } else {
            println!("doc: {} seq={} blake3={}", out.kind, out.seq, out.blake3.to_hex());
            println!("replicated: {peer}");
        }
        if linger {
            eprintln!("serving until Ctrl-C…");
            let _ = tokio::signal::ctrl_c().await;
        }
        Ok(())
    }
    .await;
    ch.close().await;
    result
}

async fn doc_status(common: &Common, channel: &str, key_path: &PathBuf) -> Result<(), Failure> {
    let key = load_key(key_path)?;
    let ch = open(common, channel, &key).await?;
    let refreshed = ch.refresh(Duration::from_secs(20)).await;
    // Announcements arrive with the presence of the members.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let rows: Vec<(String, u64, usize)> = ch
        .document_kinds()
        .into_iter()
        .filter_map(|k| {
            let seq = ch.document_seq(&k)?;
            let n = ch.doc_holders(&k, seq).len();
            Some((k, seq, n))
        })
        .collect();
    if common.json {
        let list: Vec<_> = rows
            .iter()
            .map(|(k, s, n)| serde_json::json!({ "kind": k, "seq": s, "holders": n }))
            .collect();
        println!("{}", serde_json::json!({ "online": ch.sources(), "docs": list }));
    } else {
        println!("online: {}", ch.sources());
        if refreshed.is_err() {
            println!("(nobody answered)");
        }
        for (k, s, n) in &rows {
            println!("{k}  seq={s}  holders: {n}");
        }
        if rows.is_empty() {
            println!("no documents");
        }
    }
    ch.close().await;
    Ok(())
}

async fn status(common: &Common, channel: &str, key_path: &PathBuf) -> Result<(), Failure> {
    let key = load_key(key_path)?;
    let ch = open(common, channel, &key).await?;
    let refreshed = ch.refresh(Duration::from_secs(20)).await;
    // Let the swarms of the versions report who holds what.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let versions = ch.versions();
    if common.json {
        let list: Vec<_> = versions
            .iter()
            .map(|m| {
                serde_json::json!({
                    "version": m.version.to_string(),
                    "size": m.size,
                    "blake3": hex(&m.blake3),
                    "replicas": ch.replicas(m).iter().map(|p| p.to_string()).collect::<Vec<_>>(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "online": ch.sources(),
                "latest": ch.latest().map(|m| m.version.to_string()),
                "versions": list,
            })
        );
    } else {
        println!("online: {}", ch.sources());
        if refreshed.is_err() {
            println!("(nobody answered)");
        }
        println!(
            "latest: {}",
            ch.latest().map_or("-".into(), |m| m.version.to_string())
        );
        for m in &versions {
            println!("{}  {} bytes  full copies: {}", m.version, m.size, ch.replicas(m).len());
        }
    }
    ch.close().await;
    Ok(())
}
