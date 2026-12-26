//! Rendezvous records (research R4): "who is online" for a room or a share, found by
//! anyone who knows the secret behind it and by nobody else.
//!
//! A [`Spot`] is a pair of keys derived from the secret: an ed25519 seed that signs the
//! record and a symmetric key that seals its payload. Record: TXT `_qbl`,
//! base64url(seal(key, postcard((Vec<EndpointId>, updated_at)))) in character strings of
//! ≤ 200 bytes. At most [`MAX_PEERS`] ids: a pkarr packet is limited to 1000 bytes.
//!
//! Published through the n0 pkarr relay (HTTPS) and, if enabled, the Mainline DHT. Tests
//! use [`MemoryRendezvous`], shared between in-process nodes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use data_encoding::BASE64URL_NOPAD;
use iroh::EndpointId;
use pkarr::dns::rdata::{RData, TXT};
use pkarr::{Keypair, ResolvePolicy, SignedPacket};

use crate::{now_secs, sealed};

pub const MAX_PEERS: usize = 16;
const NAME: &str = "_qbl";
const TTL: u32 = 30 * 60;
const CHUNK: usize = 200;
const N0_PKARR_RELAY: &str = "https://dns.iroh.link/pkarr";
const TIMEOUT: Duration = Duration::from_secs(10);
const SHARE_SEED_CTX: &str = "qbl share rendezvous v1";
const SHARE_KEY_CTX: &str = "qbl share rendezvous key v1";

/// Keys of one rendezvous record.
#[derive(Clone, Copy)]
pub(crate) struct Spot {
    /// Seed of the ed25519 key that signs the record.
    pub seed: [u8; 32],
    /// Key that seals the payload.
    pub key: [u8; 32],
}

impl Spot {
    /// Record of the seeds of a share; derived from the root hash (known to invite holders).
    pub(crate) fn share(root: &[u8; 32]) -> Self {
        Self {
            seed: blake3::derive_key(SHARE_SEED_CTX, root),
            key: blake3::derive_key(SHARE_KEY_CTX, root),
        }
    }

    fn keypair(&self) -> Keypair {
        Keypair::from_secret_key(&self.seed)
    }
}

/// HTTPS client with the compiled-in Mozilla roots: a plain binary in Termux has no JVM
/// for `rustls-platform-verifier`, the default of reqwest on Android.
#[cfg(target_os = "android")]
fn android_http_client() -> std::result::Result<reqwest::Client, String> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| e.to_string())
}

/// In-memory rendezvous for tests: clone it into every node of a test.
#[derive(Debug, Clone, Default)]
pub struct MemoryRendezvous(Arc<Mutex<HashMap<[u8; 32], String>>>);

pub(crate) enum Rendezvous {
    Pkarr(pkarr::Client),
    Memory(MemoryRendezvous),
}

impl Rendezvous {
    pub(crate) fn pkarr(use_dht: bool) -> Option<Self> {
        let mut b = pkarr::Client::builder();
        b.no_default_network();
        if b.relays(&[N0_PKARR_RELAY]).is_err() {
            return None;
        }
        if use_dht {
            b.dht(|c| c);
        }
        b.relay_request_timeout(TIMEOUT);
        #[cfg(target_os = "android")]
        match android_http_client() {
            Ok(client) => {
                b.reqwest_client(client);
            }
            Err(e) => {
                tracing::warn!("rendezvous disabled: {e}");
                return None;
            }
        }
        match b.build() {
            Ok(client) => Some(Self::Pkarr(client)),
            Err(e) => {
                tracing::warn!("rendezvous disabled: {e}");
                None
            }
        }
    }

    pub(crate) async fn publish(&self, spot: &Spot, peers: &[EndpointId]) {
        match self {
            Self::Pkarr(client) => {
                let Some(packet) = build_packet(spot, peers) else {
                    return;
                };
                if let Err(e) = client.publish(&packet).await {
                    tracing::debug!("rendezvous publish: {e}");
                }
            }
            Self::Memory(m) => {
                let mut map = m.0.lock().unwrap_or_else(PoisonError::into_inner);
                map.insert(spot.seed, encode_payload(spot, peers));
            }
        }
    }

    pub(crate) async fn resolve(&self, spot: &Spot) -> Vec<EndpointId> {
        match self {
            Self::Pkarr(client) => {
                let key = spot.keypair().public_key();
                match tokio::time::timeout(TIMEOUT, client.resolve(&key, ResolvePolicy::CacheFirst)).await {
                    Ok(Ok(packet)) => parse_packet(spot, &packet),
                    Ok(Err(e)) => {
                        tracing::debug!("rendezvous resolve: {e}");
                        Vec::new()
                    }
                    Err(_) => Vec::new(),
                }
            }
            Self::Memory(m) => {
                let map = m.0.lock().unwrap_or_else(PoisonError::into_inner);
                map.get(&spot.seed)
                    .map(|text| decode_payload(spot, text))
                    .unwrap_or_default()
            }
        }
    }

    /// Puts `me` first into the record, keeping up to [`MAX_PEERS`] − 1 others that
    /// were there (a record has a single writer key shared by all participants).
    pub(crate) async fn announce(&self, spot: &Spot, me: EndpointId, extra: &[EndpointId]) {
        let mut peers = vec![me];
        for p in extra.iter().copied().chain(self.resolve(spot).await) {
            if !peers.contains(&p) {
                peers.push(p);
            }
        }
        peers.truncate(MAX_PEERS);
        self.publish(spot, &peers).await;
    }
}

pub(crate) fn encode_payload(spot: &Spot, peers: &[EndpointId]) -> String {
    let ids: Vec<[u8; 32]> = peers.iter().take(MAX_PEERS).map(|p| *p.as_bytes()).collect();
    let plain = postcard::to_stdvec(&(ids, now_secs())).unwrap_or_default();
    BASE64URL_NOPAD.encode(&sealed::seal(&spot.key, &plain))
}

pub(crate) fn decode_payload(spot: &Spot, text: &str) -> Vec<EndpointId> {
    let Ok(data) = BASE64URL_NOPAD.decode(text.as_bytes()) else {
        return Vec::new();
    };
    let Some(plain) = sealed::open(&spot.key, &data) else {
        return Vec::new();
    };
    let Ok((ids, _updated)) = postcard::from_bytes::<(Vec<[u8; 32]>, u64)>(&plain) else {
        return Vec::new();
    };
    ids.iter()
        .take(MAX_PEERS)
        .filter_map(|b| EndpointId::from_bytes(b).ok())
        .collect()
}

fn build_packet(spot: &Spot, peers: &[EndpointId]) -> Option<SignedPacket> {
    let payload = encode_payload(spot, peers);
    let mut txt = TXT::new();
    for chunk in payload.as_bytes().chunks(CHUNK) {
        txt.add_string(std::str::from_utf8(chunk).ok()?).ok()?;
    }
    let name = NAME.try_into().ok()?;
    SignedPacket::builder()
        .txt(name, txt, TTL)
        .sign(&spot.keypair())
        .map_err(|e| tracing::debug!("rendezvous packet: {e}"))
        .ok()
}

fn parse_packet(spot: &Spot, packet: &SignedPacket) -> Vec<EndpointId> {
    for rr in packet.resource_records(NAME) {
        if let RData::TXT(txt) = &rr.rdata {
            let mut text = String::new();
            for (key, _value) in txt.iter_raw() {
                text.push_str(std::str::from_utf8(key).unwrap_or_default());
            }
            let peers = decode_payload(spot, &text);
            if !peers.is_empty() {
                return peers;
            }
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::id::RoomSecret;
    use iroh::SecretKey;

    #[test]
    fn packet_roundtrip_fits_and_needs_the_secret() {
        let spot = RoomSecret([4; 16]).spot();
        let peers: Vec<EndpointId> = (1..=20u8)
            .map(|n| SecretKey::from_bytes(&[n; 32]).public())
            .collect();
        let packet = build_packet(&spot, &peers).expect("fits into a pkarr packet");
        let got = parse_packet(&spot, &packet);
        assert_eq!(got, peers[..MAX_PEERS].to_vec());
        assert!(parse_packet(&RoomSecret([5; 16]).spot(), &packet).is_empty());
        assert!(parse_packet(&Spot::share(&[1; 32]), &packet).is_empty());
    }

    #[tokio::test]
    async fn memory_announce_merges_peers() {
        let r = Rendezvous::Memory(MemoryRendezvous::default());
        let spot = Spot::share(&[7; 32]);
        let a = SecretKey::from_bytes(&[1; 32]).public();
        let b = SecretKey::from_bytes(&[2; 32]).public();
        r.announce(&spot, a, &[]).await;
        r.announce(&spot, b, &[]).await;
        assert_eq!(r.resolve(&spot).await, vec![b, a]);
    }
}
