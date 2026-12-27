//! Friend code format: `qblf1` + base32-lowercase-nopad(postcard(`FriendCodeV1`)).
//! See `specs/004-friends-direct-messages/contracts/formats.md`.

use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

const PREFIX: &str = "qblf1";
const FORMAT_VERSION: u8 = 1;

/// Maximum number of direct IP addresses kept in a friend code's creator address.
pub const MAX_DIRECT_ADDRS: usize = 4;

/// Version 1 friend code payload carrying the creator's address and a one-time token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendCodeV1 {
    pub version: u8,
    pub creator: iroh::EndpointAddr,
    pub token: [u8; 16],
    pub expires_at: u64,
}

impl FriendCodeV1 {
    /// Creates a v1 friend code, keeping at most [`MAX_DIRECT_ADDRS`] direct IP addresses
    /// on `creator` (non-IP addresses such as relay URLs are preserved).
    pub fn new(creator: iroh::EndpointAddr, token: [u8; 16], expires_at: u64) -> Self {
        Self {
            version: FORMAT_VERSION,
            creator: trim_direct_addrs(creator),
            token,
            expires_at,
        }
    }

    /// Encodes the friend code as `qblf1` + base32-lowercase-nopad(postcard(self)).
    pub fn encode(&self) -> String {
        let bytes = postcard::to_stdvec(self).unwrap_or_default();
        format!("{PREFIX}{}", BASE32_NOPAD.encode(&bytes).to_ascii_lowercase())
    }

    /// Decodes a friend code, ignoring all whitespace and letter case.
    pub fn decode(text: &str) -> Result<Self> {
        let cleaned: String = text
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase();
        let body = cleaned
            .strip_prefix(PREFIX)
            .ok_or(CoreError::FriendCodeInvalid)?;
        if body.is_empty() {
            return Err(CoreError::FriendCodeInvalid);
        }
        let upper = body.to_ascii_uppercase();
        let bytes = BASE32_NOPAD
            .decode(upper.as_bytes())
            .map_err(|_| CoreError::FriendCodeInvalid)?;
        let (code, tail): (Self, &[u8]) =
            postcard::take_from_bytes(&bytes).map_err(|_| CoreError::FriendCodeInvalid)?;
        if !tail.is_empty() || code.version != FORMAT_VERSION {
            return Err(CoreError::FriendCodeInvalid);
        }
        Ok(code)
    }
}

/// Kind of user-entered code detected by [`classify`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Friend,
    Room,
    Invite,
    Unknown,
}

/// Classifies text entered into a friend or room input field so the caller can route it
/// or report a clear hint when the wrong kind of code is pasted.
pub fn classify(text: &str) -> Kind {
    let lower = text.trim().to_ascii_lowercase();
    if lower.starts_with(PREFIX) {
        Kind::Friend
    } else if lower.starts_with("qbl1") || lower.starts_with("qbl://") {
        Kind::Invite
    } else if crate::room::id::RoomSecret::parse(text).is_ok() {
        Kind::Room
    } else {
        Kind::Unknown
    }
}

fn trim_direct_addrs(mut addr: iroh::EndpointAddr) -> iroh::EndpointAddr {
    let mut direct = 0usize;
    addr.addrs.retain(|a| {
        if a.is_ip() {
            if direct < MAX_DIRECT_ADDRS {
                direct += 1;
                true
            } else {
                false
            }
        } else {
            true
        }
    });
    addr
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use super::*;
    use crate::invite::InviteV1;
    use crate::room::id::RoomSecret;

    fn sample_addr() -> iroh::EndpointAddr {
        let id = iroh::SecretKey::from_bytes(&[1; 32]).public();
        iroh::EndpointAddr::new(id)
    }

    fn sample_code() -> FriendCodeV1 {
        FriendCodeV1::new(sample_addr(), [42u8; 16], 1_700_000_000)
    }

    fn assert_invalid<T: std::fmt::Debug>(res: Result<T>) {
        assert!(
            matches!(res, Err(CoreError::FriendCodeInvalid)),
            "expected FriendCodeInvalid, got {res:?}"
        );
    }

    #[test]
    fn roundtrip_and_lenient_decode() {
        let code = sample_code();
        let encoded = code.encode();
        assert!(encoded.starts_with("qblf1"));
        assert_eq!(encoded, encoded.to_ascii_lowercase());
        assert_eq!(FriendCodeV1::decode(&encoded).unwrap(), code);

        // Uppercase with whitespace inserted inside and around the code.
        let upper = encoded.to_ascii_uppercase();
        let mid = upper.len() / 2;
        let messy = format!("  \t{} \n  {}\r\n ", &upper[..mid], &upper[mid..]);
        assert_eq!(FriendCodeV1::decode(&messy).unwrap(), code);
    }

    #[test]
    fn new_truncates_direct_addrs_to_four_and_keeps_relay() {
        let relay: iroh::RelayUrl = "https://relay.example.com".parse().unwrap();
        let mut addr = sample_addr().with_relay_url(relay.clone());
        for port in 4000..4006u16 {
            let ip: SocketAddr = ([127, 0, 0, 1], port).into();
            addr = addr.with_ip_addr(ip);
        }

        let code = FriendCodeV1::new(addr, [9u8; 16], 1_800_000_000);
        assert_eq!(code.creator.ip_addrs().count(), MAX_DIRECT_ADDRS);
        assert_eq!(code.creator.relay_urls().collect::<Vec<_>>(), vec![&relay]);
        assert_eq!(FriendCodeV1::decode(&code.encode()).unwrap(), code);
    }

    #[test]
    fn invalid_inputs_return_friend_code_invalid() {
        let valid = sample_code().encode();
        let truncated = &valid[..valid.len() - 4];

        for bad in [
            "",
            "   ",
            "hello world",
            "qblf1",
            "qblf1!!!!",
            "qblf1abcdefg",
            truncated,
            &format!("qbl1{}", &valid[5..]),
            &format!("qblf2{}", &valid[5..]),
        ] {
            assert_invalid(FriendCodeV1::decode(bad));
        }

        let mut wrong_version = sample_code();
        wrong_version.version = 2;
        assert_invalid(FriendCodeV1::decode(&wrong_version.encode()));
    }

    #[test]
    fn classify_distinguishes_friend_room_invite_and_unknown() {
        let friend_code = sample_code().encode();
        assert_eq!(classify(&friend_code), Kind::Friend);
        assert_eq!(classify(&format!("  {}  ", friend_code.to_uppercase())), Kind::Friend);

        let room_id = RoomSecret::random().display();
        assert_eq!(classify(&room_id), Kind::Room);

        let invite = InviteV1::new(
            [7u8; 32],
            "file.bin".to_string(),
            1024,
            1,
            vec![sample_addr()],
            1_700_000_000,
        )
        .encode();
        assert_eq!(classify(&invite), Kind::Invite);
        assert_eq!(classify("qbl://invite/xyz"), Kind::Invite);
        assert_eq!(classify("  QBL://INVITE/xyz  "), Kind::Invite);

        assert_eq!(classify("hello"), Kind::Unknown);
        assert_eq!(classify(""), Kind::Unknown);
    }
}
