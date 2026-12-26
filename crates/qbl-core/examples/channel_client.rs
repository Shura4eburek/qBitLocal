//! Example update channel client (specs/002-update-channel, contracts/embed-api.md).
//!
//! ```text
//! cargo run -p qbl-core --example channel_client -- \
//!   --channel <ID> --publisher <qblpk1…> --data-dir <path> --dest <file> \
//!   [--relay default|disabled|<url>] [--verify-only]
//! ```

use std::fs::File;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use qbl_core::RelayChoice;
use qbl_core::channel::{Channel, ChannelEvent, ChannelOptions, DownloadProgress, Manifest};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

const REFRESH_TIMEOUT: Duration = Duration::from_secs(60);

const USAGE: &str = "\
usage: channel_client --channel <ID> --publisher <qblpk1…> --data-dir <path> --dest <file> \
[--relay default|disabled|<url>] [--verify-only]";

struct Args {
    channel: String,
    publisher: String,
    data_dir: PathBuf,
    dest: PathBuf,
    relay: RelayChoice,
    verify_only: bool,
}

enum ParseOutcome {
    Run(Args),
    Help,
}

fn take_value(
    flag: &str,
    inline: Option<String>,
    it: &mut impl Iterator<Item = String>,
) -> Result<String, String> {
    let val = match inline {
        Some(v) => v,
        None => it
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?,
    };
    if val.is_empty() {
        return Err(format!("empty value for {flag}"));
    }
    Ok(val)
}

fn parse_relay(raw: &str) -> Result<RelayChoice, String> {
    match raw {
        "default" => Ok(RelayChoice::Default),
        "disabled" => Ok(RelayChoice::Disabled),
        url => RelayChoice::custom(url).map_err(|e| e.to_string()),
    }
}

fn parse_args<I>(iter: I) -> Result<ParseOutcome, String>
where
    I: IntoIterator<Item = String>,
{
    let mut it = iter.into_iter();
    let mut channel: Option<String> = None;
    let mut publisher: Option<String> = None;
    let mut data_dir: Option<PathBuf> = None;
    let mut dest: Option<PathBuf> = None;
    let mut relay = RelayChoice::Default;
    let mut verify_only = false;

    while let Some(arg) = it.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(ParseOutcome::Help);
        }
        if arg == "--verify-only" {
            verify_only = true;
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v.to_owned())),
            None => (arg.as_str(), None),
        };
        match flag {
            "--channel" => channel = Some(take_value(flag, inline, &mut it)?),
            "--publisher" => publisher = Some(take_value(flag, inline, &mut it)?),
            "--data-dir" => data_dir = Some(PathBuf::from(take_value(flag, inline, &mut it)?)),
            "--dest" => dest = Some(PathBuf::from(take_value(flag, inline, &mut it)?)),
            "--relay" => {
                let raw = take_value(flag, inline, &mut it)?;
                relay = parse_relay(&raw)?;
            }
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }

    let channel = channel.ok_or_else(|| "missing required argument --channel".to_owned())?;
    let publisher = publisher.ok_or_else(|| "missing required argument --publisher".to_owned())?;
    let data_dir = data_dir.ok_or_else(|| "missing required argument --data-dir".to_owned())?;
    let dest = dest.ok_or_else(|| "missing required argument --dest".to_owned())?;

    Ok(ParseOutcome::Run(Args {
        channel,
        publisher,
        data_dir,
        dest,
        relay,
        verify_only,
    }))
}

fn print_event(event: &ChannelEvent) {
    match event {
        ChannelEvent::NewVersion(m) => {
            println!(
                "event: NewVersion {} (file={}, size={}, blake3={})",
                m.version,
                m.file_name,
                m.size,
                qbl_core::id_to_hex(&m.blake3),
            );
        }
        ChannelEvent::Sources { count } => {
            println!("event: Sources count={count}");
        }
        ChannelEvent::ReleaseState { version, state } => {
            println!("event: ReleaseState version={version} state={state:?}");
        }
    }
}

fn print_latest(latest: Option<&Manifest>) {
    match latest {
        Some(m) => {
            println!(
                "latest: {} (build_id={:?}, file={}, size={}, blake3={}, published_at={})",
                m.version,
                m.build_id,
                m.file_name,
                m.size,
                qbl_core::id_to_hex(&m.blake3),
                m.published_at,
            );
            if !m.notes.is_empty() {
                println!("notes: {}", m.notes);
            }
        }
        None => println!("latest: none"),
    }
}

fn print_progress(p: DownloadProgress) {
    let pct = if p.total > 0 {
        (p.downloaded as f64 / p.total as f64) * 100.0
    } else {
        0.0
    };
    println!(
        "progress: {} {}/{} bytes ({pct:.1}%) {} B/s sources={}",
        p.version, p.downloaded, p.total, p.bytes_per_sec, p.sources,
    );
}

fn drain_events(events: &mut broadcast::Receiver<ChannelEvent>, events_open: &mut bool) {
    while *events_open {
        match events.try_recv() {
            Ok(ev) => print_event(&ev),
            Err(TryRecvError::Lagged(skipped)) => {
                eprintln!("warning: missed {skipped} channel events");
            }
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Closed) => {
                *events_open = false;
                break;
            }
        }
    }
}

async fn with_events<F, T>(
    fut: F,
    events: &mut broadcast::Receiver<ChannelEvent>,
    events_open: &mut bool,
) -> T
where
    F: Future<Output = T>,
{
    tokio::pin!(fut);
    let out = loop {
        tokio::select! {
            biased;
            recv = events.recv(), if *events_open => match recv {
                Ok(ev) => print_event(&ev),
                Err(RecvError::Lagged(skipped)) => {
                    eprintln!("warning: missed {skipped} channel events");
                }
                Err(RecvError::Closed) => *events_open = false,
            },
            out = &mut fut => break out,
        }
    };
    drain_events(events, events_open);
    out
}

async fn wait_new_version(
    channel: &Channel,
    events: &mut broadcast::Receiver<ChannelEvent>,
    events_open: &mut bool,
) -> Result<Manifest, String> {
    println!("waiting for NewVersion...");
    while *events_open {
        match events.recv().await {
            Ok(ev) => {
                print_event(&ev);
                if let ChannelEvent::NewVersion(m) = ev {
                    return Ok(m);
                }
            }
            Err(RecvError::Lagged(skipped)) => {
                eprintln!("warning: missed {skipped} channel events");
                if let Some(m) = channel.latest() {
                    return Ok(m);
                }
            }
            Err(RecvError::Closed) => {
                *events_open = false;
            }
        }
    }
    Err("channel event stream closed before NewVersion".to_owned())
}

async fn hash_file(path: &Path) -> Result<[u8; 32], String> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> std::io::Result<[u8; 32]> {
        let file = File::open(&path)?;
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(file)?;
        Ok(*hasher.finalize().as_bytes())
    })
    .await
    .map_err(|e| format!("hash task failed: {e}"))?
    .map_err(|e| format!("read downloaded file: {e}"))
}

async fn run_session(
    channel: &Channel,
    events: &mut broadcast::Receiver<ChannelEvent>,
    args: &Args,
) -> Result<(), String> {
    let mut events_open = true;

    with_events(channel.refresh(REFRESH_TIMEOUT), events, &mut events_open)
        .await
        .map_err(|e| format!("refresh failed: {e}"))?;

    let latest = channel.latest();
    print_latest(latest.as_ref());

    let manifest = if args.verify_only {
        latest.ok_or_else(|| "no release in channel to verify".to_owned())?
    } else {
        match latest {
            Some(m) => m,
            None => wait_new_version(channel, events, &mut events_open).await?,
        }
    };

    let saved = with_events(
        channel.download(&manifest, &args.dest, print_progress),
        events,
        &mut events_open,
    )
    .await
    .map_err(|e| format!("download failed: {e}"))?;

    let actual = hash_file(&saved).await?;
    let expected_hex = qbl_core::id_to_hex(&manifest.blake3);
    let actual_hex = qbl_core::id_to_hex(&actual);
    if actual != manifest.blake3 {
        return Err(format!(
            "blake3 mismatch for {}: expected {expected_hex}, got {actual_hex}",
            saved.display()
        ));
    }
    println!("blake3: {actual_hex}");
    Ok(())
}

async fn wait_ctrl_c() {
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn run(args: Args) -> Result<(), String> {
    let mut opts = ChannelOptions::new(&args.data_dir);
    opts.relay = args.relay.clone();
    let channel = Channel::open(&args.channel, &args.publisher, opts)
        .await
        .map_err(|e| format!("open channel: {e}"))?;
    let mut events = channel.subscribe();

    let result = tokio::select! {
        res = run_session(&channel, &mut events, &args) => res,
        () = wait_ctrl_c() => Err("interrupted".to_owned()),
    };

    channel.close().await;
    result
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(ParseOutcome::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Ok(ParseOutcome::Run(args)) => args,
        Err(msg) => {
            eprintln!("error: {msg}\n{USAGE}");
            return ExitCode::from(1);
        }
    };

    let rt = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("error: tokio runtime: {e}");
            return ExitCode::from(1);
        }
    };

    match rt.block_on(run(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::from(1)
        }
    }
}
