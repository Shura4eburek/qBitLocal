//! Room events: a signed append-only log (research R5).
//!
//! `id = blake3(payload || signature)`; order = (lamport, wall_time, id). The signature
//! binds the event to its author (EndpointId) and to the room (topic id in the payload).
//! Rules that need the room state (only the creator changes `Meta`, only the author of a
//! file removes it) are checked in `room/mod.rs`.

use iroh::{EndpointId, SecretKey, Signature};
use serde::{Deserialize, Serialize};

pub const MAX_TEXT_CHARS: usize = 4000;
pub const MAX_NAME_CHARS: usize = 64;
pub const MIN_MEMBERS: u8 = 2;
pub const MAX_MEMBERS: u8 = 50;
pub const DEFAULT_MEMBERS: u8 = 20;
/// Maximum payload of a channel manifest.
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body {
    Chat {
        text: String,
    },
    FileShared {
        root_hash: [u8; 32],
        name: String,
        size: u64,
        file_count: u32,
        /// Invite of the share (author's address), to start the download.
        invite: String,
    },
    FileRemoved {
        root_hash: [u8; 32],
    },
    Meta {
        name: String,
        member_limit: u8,
    },
    Join {
        nickname: String,
    },
    Leave,
    /// Update channel only: a manifest signed by the publisher (specs/002-update-channel).
    /// Appended last so that the postcard indices of the room variants do not change.
    Release {
        manifest: crate::channel::manifest::SignedManifest,
    },
    /// Update channel only: a document header signed by the publisher
    /// (specs/003-channel-docs-blobs). Last, so that the indices above do not change; a
    /// 002 node cannot decode it and drops the event.
    Document {
        kind: String,
        doc: crate::channel::doc::SignedDoc,
    },
}

impl Body {
    /// Size and range limits of the contract.
    pub fn validate(&self) -> bool {
        match self {
            Body::Chat { text } => {
                let n = text.chars().count();
                n > 0 && n <= MAX_TEXT_CHARS
            }
            Body::Meta { name, member_limit } => {
                let n = name.trim().chars().count();
                (1..=MAX_NAME_CHARS).contains(&n) && (MIN_MEMBERS..=MAX_MEMBERS).contains(member_limit)
            }
            Body::FileShared { name, invite, .. } => {
                !name.is_empty() && name.chars().count() <= 255 && invite.len() <= 4096
            }
            Body::Join { nickname } => nickname.chars().count() <= 64,
            Body::FileRemoved { .. } | Body::Leave => true,
            Body::Release { manifest } => {
                manifest.payload.len() <= MAX_MANIFEST_BYTES && manifest.signature.len() == 64
            }
            Body::Document { kind, doc } => {
                kind.chars().count() <= crate::channel::doc::MAX_KIND_CHARS
                    && doc.payload.len() <= crate::channel::doc::MAX_DOC_PAYLOAD
                    && doc.signature.len() == 64
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unsigned {
    /// Topic id of the room: an event of one room is invalid in another.
    pub room: [u8; 32],
    pub author: [u8; 32],
    pub lamport: u64,
    /// Unix seconds.
    pub wall_time: u64,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedEvent {
    pub payload: Vec<u8>,
    pub signature: Vec<u8>,
}

/// A checked event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomEvent {
    pub id: [u8; 32],
    pub ev: Unsigned,
    pub signed: SignedEvent,
}

impl SignedEvent {
    pub fn create(key: &SecretKey, ev: &Unsigned) -> Self {
        let payload = postcard::to_stdvec(ev).unwrap_or_default();
        let signature = key.sign(&payload).to_bytes().to_vec();
        Self { payload, signature }
    }

    pub fn id(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(&self.payload);
        h.update(&self.signature);
        *h.finalize().as_bytes()
    }

    /// Decodes and checks signature, room and limits.
    pub fn verify(&self, room: &[u8; 32]) -> Option<RoomEvent> {
        let ev: Unsigned = postcard::from_bytes(&self.payload).ok()?;
        if &ev.room != room || !ev.body.validate() {
            return None;
        }
        let author = EndpointId::from_bytes(&ev.author).ok()?;
        let sig: [u8; 64] = self.signature.as_slice().try_into().ok()?;
        author
            .verify(&self.payload, &Signature::from_bytes(&sig))
            .ok()?;
        Some(RoomEvent {
            id: self.id(),
            ev,
            signed: self.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> SecretKey {
        SecretKey::from_bytes(&[n; 32])
    }

    fn chat(author: &SecretKey, room: [u8; 32], text: &str) -> Unsigned {
        Unsigned {
            room,
            author: *author.public().as_bytes(),
            lamport: 1,
            wall_time: 100,
            body: Body::Chat { text: text.into() },
        }
    }

    #[test]
    fn signed_event_verifies_only_in_its_room_and_unchanged() {
        let k = key(1);
        let room = [9u8; 32];
        let signed = SignedEvent::create(&k, &chat(&k, room, "hi"));
        let ev = signed.verify(&room).expect("valid");
        assert_eq!(ev.id, signed.id());
        assert!(signed.verify(&[8u8; 32]).is_none(), "other room");

        let mut tampered = signed.clone();
        *tampered.payload.last_mut().unwrap() ^= 1;
        assert!(tampered.verify(&room).is_none());

        // Author field claims key 2 but key 1 signed.
        let mut forged = chat(&k, room, "hi");
        forged.author = *key(2).public().as_bytes();
        assert!(SignedEvent::create(&k, &forged).verify(&room).is_none());
    }

    #[test]
    fn limits() {
        let k = key(1);
        let room = [9u8; 32];
        let long = "я".repeat(MAX_TEXT_CHARS + 1);
        assert!(SignedEvent::create(&k, &chat(&k, room, &long)).verify(&room).is_none());
        assert!(SignedEvent::create(&k, &chat(&k, room, "")).verify(&room).is_none());
        let ok = "я".repeat(MAX_TEXT_CHARS);
        assert!(SignedEvent::create(&k, &chat(&k, room, &ok)).verify(&room).is_some());
        for (name, limit, valid) in [("Room", 20, true), ("", 20, false), ("Room", 1, false), ("Room", 51, false)] {
            let body = Body::Meta { name: name.into(), member_limit: limit };
            assert_eq!(body.validate(), valid, "{name} {limit}");
        }
    }

    #[test]
    fn ids_differ_per_event() {
        let k = key(1);
        let room = [9u8; 32];
        let a = SignedEvent::create(&k, &chat(&k, room, "a"));
        let b = SignedEvent::create(&k, &chat(&k, room, "b"));
        assert_ne!(a.id(), b.id());
    }
}
