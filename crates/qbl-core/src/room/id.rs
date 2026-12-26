//! Room ID: a 16-byte secret shown as `qbl-` + base32 with a dash every 6 characters.
//! Everything else is derived from it (contracts/formats.md):
//! `room_key` (encryption), `topic_id` (gossip) and the pkarr rendezvous key.

use data_encoding::BASE32_NOPAD;
use iroh_gossip::TopicId;

use crate::{CoreError, Result};

const PREFIX: &str = "qbl-";
const GROUP: usize = 6;
const CTX_KEY: &str = "qbl room key v1";
const CTX_TOPIC: &str = "qbl room topic v1";
const CTX_RENDEZVOUS: &str = "qbl room rendezvous v1";
const CTX_CHANNEL: &str = "qbl channel v1 secret";

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RoomSecret(pub [u8; 16]);

impl std::fmt::Debug for RoomSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The secret is the access token of the room: never print it in logs.
        write!(f, "RoomSecret({})", &self.hex()[..8])
    }
}

impl RoomSecret {
    pub fn random() -> Self {
        Self(rand::random())
    }

    /// `qbl-xxxxxx-xxxxxx-...` (lower case).
    pub fn display(&self) -> String {
        let b32 = BASE32_NOPAD.encode(&self.0).to_ascii_lowercase();
        let groups: Vec<&str> = b32
            .as_bytes()
            .chunks(GROUP)
            .map(|c| std::str::from_utf8(c).unwrap_or_default())
            .collect();
        format!("{PREFIX}{}", groups.join("-"))
    }

    /// Accepts any case, dashes and whitespace; the `qbl-` prefix is optional.
    pub fn parse(text: &str) -> Result<Self> {
        let bad = || CoreError::RoomNotFound;
        let mut cleaned: String = text
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect::<String>()
            .to_ascii_uppercase();
        // "QBL" are valid base32 letters: strip the prefix only when the body has the
        // length of a 16-byte secret without it.
        let prefix = PREFIX.trim_end_matches('-').to_ascii_uppercase();
        if cleaned.len() == 26 + prefix.len() && cleaned.starts_with(&prefix) {
            cleaned.drain(..prefix.len());
        }
        let bytes = BASE32_NOPAD.decode(cleaned.as_bytes()).map_err(|_| bad())?;
        let arr: [u8; 16] = bytes.try_into().map_err(|_| bad())?;
        Ok(Self(arr))
    }

    /// Opaque id for the UI and the database (hex of the secret).
    pub fn hex(&self) -> String {
        data_encoding::HEXLOWER.encode(&self.0)
    }

    pub fn from_hex(text: &str) -> Result<Self> {
        let bytes = data_encoding::HEXLOWER
            .decode(text.trim().as_bytes())
            .map_err(|_| CoreError::NotFound(format!("room {text:?}")))?;
        let arr: [u8; 16] = bytes
            .try_into()
            .map_err(|_| CoreError::NotFound(format!("room {text:?}")))?;
        Ok(Self(arr))
    }

    pub fn room_key(&self) -> [u8; 32] {
        blake3::derive_key(CTX_KEY, &self.0)
    }

    pub fn topic_id(&self) -> TopicId {
        TopicId::from_bytes(blake3::derive_key(CTX_TOPIC, &self.0))
    }

    /// Seed of the ed25519 key of the rendezvous record.
    pub fn rendezvous_seed(&self) -> [u8; 32] {
        blake3::derive_key(CTX_RENDEZVOUS, &self.0)
    }

    /// Secret of the room that carries an update channel with this ID. Topic, keys and
    /// rendezvous of a channel are derived from it, so they never meet the room with the
    /// same ID (specs/002-update-channel/data-model.md).
    pub fn channel_room(&self) -> Self {
        let full = blake3::derive_key(CTX_CHANNEL, &self.0);
        let mut out = [0u8; 16];
        out.copy_from_slice(&full[..16]);
        Self(out)
    }

    /// Rendezvous record of the room: signed with [`Self::rendezvous_seed`], sealed with
    /// [`Self::room_key`].
    pub(crate) fn spot(&self) -> crate::rendezvous::Spot {
        crate::rendezvous::Spot {
            seed: self.rendezvous_seed(),
            key: self.room_key(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_format_and_lenient_parse() {
        let s = RoomSecret([0xAB; 16]);
        let text = s.display();
        assert!(text.starts_with("qbl-"));
        let body = &text[4..];
        for (i, group) in body.split('-').enumerate() {
            assert!(group.len() <= GROUP, "group {i}: {group}");
        }
        assert_eq!(text, text.to_ascii_lowercase());
        assert_eq!(RoomSecret::parse(&text).unwrap(), s);
        let messy = format!("  {} ", text.to_ascii_uppercase().replace('-', " - "));
        assert_eq!(RoomSecret::parse(&messy).unwrap(), s);
        let no_prefix = body.replace('-', "");
        assert_eq!(RoomSecret::parse(&no_prefix).unwrap(), s);
    }

    #[test]
    fn bad_ids_are_room_not_found() {
        for bad in ["", "qbl-", "qbl-abc", "hello world", "qbl-0000000000000000000000000000"] {
            assert!(matches!(RoomSecret::parse(bad), Err(CoreError::RoomNotFound)), "{bad}");
        }
    }

    #[test]
    fn channel_room_differs_from_the_room() {
        let s = RoomSecret([7; 16]);
        let c = s.channel_room();
        assert_eq!(c, s.channel_room());
        assert_ne!(c, s);
        assert_ne!(c.topic_id(), s.topic_id());
        assert_ne!(c.room_key(), s.room_key());
        assert_ne!(c.rendezvous_seed(), s.rendezvous_seed());
    }

    #[test]
    fn derivations_are_deterministic_and_distinct() {
        let a = RoomSecret([1; 16]);
        let b = RoomSecret([2; 16]);
        assert_eq!(a.room_key(), RoomSecret([1; 16]).room_key());
        assert_ne!(a.room_key(), b.room_key());
        assert_ne!(a.room_key(), a.rendezvous_seed());
        assert_ne!(a.topic_id().as_bytes(), &a.room_key());
        assert_eq!(RoomSecret::from_hex(&a.hex()).unwrap(), a);
    }
}
