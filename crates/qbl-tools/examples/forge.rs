//! Publishes forgeries into an update channel (specs/002-update-channel, quickstart §7).
//! Members must reject every manifest and keep serving the latest release after `Stopped`.
//!
//! `cargo run -p qbl-tools --example forge -- --channel <ID> --key publisher.key`

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use qbl_core::channel::manifest::ManifestV1;
use qbl_core::channel::{Channel, ChannelOptions, PublisherSecret, SignedManifest};
use qbl_tools::common;

const TIMEOUT: Duration = Duration::from_secs(60);
/// Time for gossip to connect before a broadcast, and to deliver it before we leave.
const SETTLE: Duration = Duration::from_secs(5);

#[derive(Parser)]
#[command(name = "forge", about = "Publish forged messages into an update channel (test tool)")]
struct Cli {
    /// Channel ID.
    #[arg(long)]
    channel: String,
    /// The publisher's key file.
    #[arg(long)]
    key: PathBuf,
    /// Must not be shared with a running node.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Own relay URL instead of the n0 relays.
    #[arg(long)]
    relay: Option<String>,
}

fn main() -> Result<()> {
    common::quiet_android_probes();
    let cli = Cli::parse();
    common::init_logging("info", None).map_err(|f| anyhow!(f.message))?;
    tokio::runtime::Runtime::new()?.block_on(run(cli))
}

async fn run(cli: Cli) -> Result<()> {
    let key = PublisherSecret::load(&cli.key).with_context(|| format!("key {}", cli.key.display()))?;
    let data_dir = cli.data_dir.unwrap_or_else(|| common::default_data_dir("qbl-forge"));
    let mut opts = ChannelOptions::new(&data_dir);
    opts.relay = common::relay_choice(cli.relay.as_deref()).map_err(|f| anyhow!(f.message))?;
    let channel = Channel::open(&cli.channel, &key.public().display(), opts).await?;
    let result = forge(&channel, &key, &data_dir).await;
    channel.close().await;
    result
}

async fn forge(channel: &Channel, key: &PublisherSecret, data_dir: &std::path::Path) -> Result<()> {
    channel.refresh(TIMEOUT).await?;
    let latest = channel.latest().context("no release in the channel yet")?;
    let oldest = channel.versions().pop().context("no release in the channel yet")?;
    let old_signed = channel.signed(&oldest.id).context("oldest manifest is unknown")?;

    // `Stopped` can only be sent for a release this node has joined: download and seed it.
    let dest = data_dir.join("forge-download").join(&latest.file_name);
    channel.download(&latest, &dest, |_| {}).await?;
    let root = common::hex(&latest.collection_root);
    let started = Instant::now();
    loop {
        let seeding = channel
            .node()
            .list_downloads()
            .await?
            .iter()
            .any(|r| r.id == latest.collection_root && r.seeding);
        if seeding && channel.sources() > 0 {
            break;
        }
        if started.elapsed() > TIMEOUT {
            bail!("not connected to the channel: nothing would be delivered");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    tokio::time::sleep(SETTLE).await;

    let mut version = latest.version.clone();
    version.patch += 100;
    let fake = ManifestV1 {
        channel: channel.topic(),
        version: version.to_string(),
        build_id: latest.build_id.clone(),
        file_name: latest.file_name.clone(),
        size: latest.size,
        blake3: latest.blake3,
        collection_root: latest.collection_root,
        notes: "forged".into(),
        published_at: latest.published_at,
    };

    let unsigned = SignedManifest {
        signature: vec![0; 64],
        ..SignedManifest::sign(key, &fake)
    };
    channel.debug_broadcast(unsigned, 1).await;
    println!("sent: unsigned manifest {version}");

    channel
        .debug_broadcast(SignedManifest::sign(&PublisherSecret::generate(), &fake), 1)
        .await;
    println!("sent: manifest {version} signed with a random key");

    let mut topic = channel.topic();
    topic[0] ^= 1;
    let foreign = ManifestV1 { channel: topic, ..fake };
    channel.debug_broadcast(SignedManifest::sign(key, &foreign), 1).await;
    println!("sent: manifest {version} of another channel, signed with the publisher key");

    if oldest.id == latest.id {
        eprintln!("note: only one version in the channel, the old manifest is the latest one");
    }
    channel.debug_broadcast(old_signed, u64::MAX / 2).await;
    println!("sent: old manifest {} again with a huge Lamport time", oldest.version);

    channel.node().debug_broadcast_stopped(&root).await?;
    println!("sent: Stopped for the share of {}", latest.version);

    tokio::time::sleep(SETTLE).await;
    Ok(())
}
