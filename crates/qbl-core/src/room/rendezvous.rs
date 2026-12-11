//! Rendezvous of a room: a pkarr record signed by a key derived from the room secret,
//! listing online members (research R4). Only holders of the room ID can derive the key,
//! find the record and decrypt it.
//!
//! Record: TXT `_qbl`, base64url(seal(room_key, postcard((Vec<EndpointId>, updated_at)))) in
//! character strings of ≤ 200 bytes. At most [`MAX_PEERS`] ids: a pkarr packet is limited
//! to 1000 bytes (deviation from formats.md, which said 20).
//!
//! Published through the n0 pkarr relay (HTTPS) and, if enabled, the Mainline DHT.

use std::time::Duration;

use data_encoding::BASE64URL_NOPAD;
use iroh::EndpointId;
use pkarr::dns::rdata::{RData, TXT};
use pkarr::{Keypair, ResolvePolicy, SignedPacket};

use super::crypto;
use super::id::RoomSecret;
use crate::now_secs;

pub const MAX_PEERS: usize = 16;
const NAME: &str = "_qbl";
const TTL: u32 = 30 * 60;
const CHUNK: usize = 200;
const N0_PKARR_RELAY: &str = "https://dns.iroh.link/pkarr";
const TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) struct Rendezvous {
    client: pkarr::Client,
}

impl Rendezvous {
    pub(crate) fn new(use_dht: bool) -> Option<Self> {
        let mut b = pkarr::Client::builder();
        b.no_default_network();
        if b.relays(&[N0_PKARR_RELAY]).is_err() {
            return None;
        }
        if use_dht {
            b.dht(|c| c);
        }
        b.relay_request_timeout(TIMEOUT);
        match b.build() {
            Ok(client) => Some(Self { client }),
            Err(e) => {
                tracing::warn!("rendezvous disabled: {e}");
                None
            }
        }
    }

    pub(crate) async fn publish(&self, room: &RoomSecret, peers: &[EndpointId]) {
        let Some(packet) = build_packet(room, peers) else {
            return;
        };
        if let Err(e) = self.client.publish(&packet).await {
            tracing::debug!("rendezvous publish: {e}");
        }
    }

    pub(crate) async fn resolve(&self, room: &RoomSecret) -> Vec<EndpointId> {
        let key = keypair(room).public_key();
        match tokio::time::timeout(TIMEOUT, self.client.resolve(&key, ResolvePolicy::CacheFirst)).await {
            Ok(Ok(packet)) => parse_packet(room, &packet),
            Ok(Err(e)) => {
                tracing::debug!("rendezvous resolve: {e}");
                Vec::new()
            }
            Err(_) => Vec::new(),
        }
    }
}

fn keypair(room: &RoomSecret) -> Keypair {
    Keypair::from_secret_key(&room.rendezvous_seed())
}

pub(crate) fn encode_payload(room: &RoomSecret, peers: &[EndpointId]) -> String {
    let ids: Vec<[u8; 32]> = peers.iter().take(MAX_PEERS).map(|p| *p.as_bytes()).collect();
    let plain = postcard::to_stdvec(&(ids, now_secs())).unwrap_or_default();
    BASE64URL_NOPAD.encode(&crypto::seal(&room.room_key(), &plain))
}

pub(crate) fn decode_payload(room: &RoomSecret, text: &str) -> Vec<EndpointId> {
    let Ok(sealed) = BASE64URL_NOPAD.decode(text.as_bytes()) else {
        return Vec::new();
    };
    let Some(plain) = crypto::open(&room.room_key(), &sealed) else {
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

fn build_packet(room: &RoomSecret, peers: &[EndpointId]) -> Option<SignedPacket> {
    let payload = encode_payload(room, peers);
    let mut txt = TXT::new();
    for chunk in payload.as_bytes().chunks(CHUNK) {
        txt.add_string(std::str::from_utf8(chunk).ok()?).ok()?;
    }
    let name = NAME.try_into().ok()?;
    SignedPacket::builder()
        .txt(name, txt, TTL)
        .sign(&keypair(room))
        .map_err(|e| tracing::debug!("rendezvous packet: {e}"))
        .ok()
}

fn parse_packet(room: &RoomSecret, packet: &SignedPacket) -> Vec<EndpointId> {
    for rr in packet.resource_records(NAME) {
        if let RData::TXT(txt) = &rr.rdata {
            let mut text = String::new();
            for (key, _value) in txt.iter_raw() {
                text.push_str(std::str::from_utf8(key).unwrap_or_default());
            }
            let peers = decode_payload(room, &text);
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
    use iroh::SecretKey;

    #[test]
    fn packet_roundtrip_fits_and_needs_the_room() {
        let room = RoomSecret([4; 16]);
        let peers: Vec<EndpointId> = (1..=20u8)
            .map(|n| SecretKey::from_bytes(&[n; 32]).public())
            .collect();
        let packet = build_packet(&room, &peers).expect("fits into a pkarr packet");
        let got = parse_packet(&room, &packet);
        assert_eq!(got, peers[..MAX_PEERS].to_vec());
        assert!(parse_packet(&RoomSecret([5; 16]), &packet).is_empty());
    }
}
