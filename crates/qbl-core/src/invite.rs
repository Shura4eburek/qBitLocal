//! Invite format: `qbl1` + base32-lowercase(postcard(version byte + InviteV1)).
//! See specs/001-p2p-file-share/contracts/formats.md (Invite).

use data_encoding::BASE32_NOPAD;
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};

const TEXT_PREFIX: &str = "qbl";
const DEEP_LINK_PREFIX: &str = "qbl://invite/";
const FORMAT_VERSION: u8 = 1;
/// Maximum number of providers stored in an invite.
pub const MAX_PROVIDERS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteV1 {
    pub root_hash: [u8; 32],
    pub name: String,
    pub total_size: u64,
    pub file_count: u32,
    pub providers: Vec<iroh::EndpointAddr>,
    pub created_at: u64,
}

impl InviteV1 {
    /// Creates an invite; `providers` is truncated to [`MAX_PROVIDERS`].
    pub fn new(
        root_hash: [u8; 32],
        name: String,
        total_size: u64,
        file_count: u32,
        mut providers: Vec<iroh::EndpointAddr>,
        created_at: u64,
    ) -> Self {
        providers.truncate(MAX_PROVIDERS);
        Self {
            root_hash,
            name,
            total_size,
            file_count,
            providers,
            created_at,
        }
    }

    /// Text form: `qbl1` + base32-lowercase(postcard(version byte + invite)).
    pub fn encode(&self) -> String {
        // Serializing this plain struct into a Vec cannot fail in practice;
        // an empty payload would be rejected by `decode` anyway.
        let payload = postcard::to_stdvec(self).unwrap_or_default();
        let mut bytes = Vec::with_capacity(payload.len() + 1);
        bytes.push(FORMAT_VERSION);
        bytes.extend_from_slice(&payload);
        format!(
            "{TEXT_PREFIX}{FORMAT_VERSION}{}",
            BASE32_NOPAD.encode(&bytes).to_ascii_lowercase()
        )
    }

    /// Parses the text form. Accepts surrounding whitespace, a `qbl://invite/`
    /// prefix and any letter case.
    pub fn decode(text: &str) -> Result<Self> {
        let mut s = text.trim();
        if let Some(rest) = strip_prefix_ci(s, DEEP_LINK_PREFIX) {
            s = rest;
        }
        if strip_prefix_ci(s, "qblf1").is_some() {
            return Err(CoreError::FriendCodeInInviteField);
        }
        let rest = strip_prefix_ci(s, TEXT_PREFIX)
            .ok_or_else(|| invalid("unknown prefix, expected \"qbl1\""))?;
        match rest.chars().next() {
            Some('1') => {}
            Some(c) if c.is_ascii_digit() => {
                return Err(invalid(format!("unsupported version {c}")));
            }
            _ => return Err(invalid("unknown prefix, expected \"qbl1\"")),
        }
        let body = rest[1..].to_ascii_uppercase();
        let bytes = BASE32_NOPAD
            .decode(body.as_bytes())
            .map_err(|e| invalid(format!("bad base32: {e}")))?;
        let (&version, payload) = bytes
            .split_first()
            .ok_or_else(|| invalid("empty payload"))?;
        if version != FORMAT_VERSION {
            return Err(invalid(format!("unsupported format version {version}")));
        }
        let (invite, tail): (Self, &[u8]) = postcard::take_from_bytes(payload)
            .map_err(|e| invalid(format!("bad payload: {e}")))?;
        if !tail.is_empty() {
            return Err(invalid("trailing bytes after payload"));
        }
        invite.validate()?;
        Ok(invite)
    }

    /// File contents for `<name>.qbl`: the text form followed by a newline.
    pub fn to_file_contents(&self) -> String {
        format!("{}\n", self.encode())
    }

    /// Parses `.qbl` file contents: the first non-empty line, BOM and CRLF tolerant.
    pub fn from_file_contents(contents: &str) -> Result<Self> {
        let line = contents
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .ok_or_else(|| invalid("empty file"))?;
        Self::decode(line)
    }

    /// Deep link form: `qbl://invite/<text>`.
    pub fn deep_link(&self) -> String {
        format!("{DEEP_LINK_PREFIX}{}", self.encode())
    }

    fn validate(&self) -> Result<()> {
        if self.providers.len() > MAX_PROVIDERS {
            return Err(invalid(format!(
                "too many providers: {} (max {MAX_PROVIDERS})",
                self.providers.len()
            )));
        }
        if self.name.trim().is_empty() {
            return Err(invalid("empty name"));
        }
        if self.total_size == 0 && self.file_count == 0 {
            return Err(invalid("empty content (total_size and file_count are 0)"));
        }
        Ok(())
    }
}

fn invalid(reason: impl Into<String>) -> CoreError {
    CoreError::InvalidInvite(reason.into())
}

/// ASCII case-insensitive prefix strip that never panics on char boundaries.
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr() -> iroh::EndpointAddr {
        iroh::EndpointAddr {
            id: iroh::SecretKey::generate().public(),
            addrs: Default::default(),
        }
    }

    fn sample(providers: usize) -> InviteV1 {
        InviteV1::new(
            [7u8; 32],
            "photos.zip".to_string(),
            12_345,
            3,
            (0..providers).map(|_| addr()).collect(),
            1_700_000_000,
        )
    }

    fn assert_invalid<T: std::fmt::Debug>(r: Result<T>) {
        match r {
            Err(CoreError::InvalidInvite(_)) => {}
            other => panic!("expected InvalidInvite, got {other:?}"),
        }
    }

    /// Builds `qbl1` + base32(raw bytes) to craft malformed payloads.
    fn raw_text(bytes: &[u8]) -> String {
        format!("qbl1{}", BASE32_NOPAD.encode(bytes).to_ascii_lowercase())
    }

    #[test]
    fn roundtrip_with_0_1_and_4_providers() {
        for n in [0, 1, MAX_PROVIDERS] {
            let inv = sample(n);
            let text = inv.encode();
            assert!(text.starts_with("qbl1"));
            assert_eq!(InviteV1::decode(&text).unwrap(), inv, "providers={n}");
        }
    }

    #[test]
    fn new_truncates_providers_to_four() {
        let inv = sample(6);
        assert_eq!(inv.providers.len(), MAX_PROVIDERS);
        assert_eq!(InviteV1::decode(&inv.encode()).unwrap(), inv);
    }

    #[test]
    fn decode_ignores_case_and_whitespace() {
        let inv = sample(2);
        let text = inv.encode();
        assert_eq!(InviteV1::decode(&text.to_uppercase()).unwrap(), inv);
        assert_eq!(InviteV1::decode(&format!("  \t{text}\n ")).unwrap(), inv);
    }

    #[test]
    fn decode_points_friend_codes_to_the_friends_field() {
        for text in ["qblf1abcdef", " QBLF1abc ", "qbl://invite/qblf1abc"] {
            assert!(matches!(InviteV1::decode(text), Err(CoreError::FriendCodeInInviteField)), "{text}");
        }
    }

    #[test]
    fn decode_accepts_deep_link_prefix() {
        let inv = sample(1);
        let link = inv.deep_link();
        assert!(link.starts_with("qbl://invite/qbl1"));
        assert_eq!(InviteV1::decode(&link).unwrap(), inv);
        assert_eq!(InviteV1::decode(&link.to_uppercase()).unwrap(), inv);
        assert_eq!(InviteV1::decode(&format!(" {link} ")).unwrap(), inv);
    }

    #[test]
    fn garbage_is_invalid_invite() {
        assert_invalid(InviteV1::decode(""));
        assert_invalid(InviteV1::decode("hello world"));
        assert_invalid(InviteV1::decode("qbl1"));
        assert_invalid(InviteV1::decode("qbl1!!!!"));
        assert_invalid(InviteV1::decode("qbl1ABCDEFG"));
        assert_invalid(InviteV1::decode("qbl://invite/"));
        assert_invalid(InviteV1::decode("qbl://invite/zzz"));
        assert_invalid(InviteV1::decode(&raw_text(&[])));
        assert_invalid(InviteV1::decode(&raw_text(&[1, 0xff, 0xff, 0xff])));
    }

    #[test]
    fn foreign_prefix_is_invalid_invite() {
        let inv = sample(1);
        let text = inv.encode();
        assert_invalid(InviteV1::decode(&format!("qbl2{}", &text[4..])));
        assert_invalid(InviteV1::decode(&format!("http://{text}")));
        assert_invalid(InviteV1::decode(&format!("qbx1{}", &text[4..])));
        assert_invalid(InviteV1::decode(&format!("qbl://room/{}", &text[4..])));
        assert_invalid(InviteV1::decode(&format!("qbl-abcdef{}", &text[4..])));
    }

    #[test]
    fn unknown_version_byte_is_invalid_invite() {
        let mut bytes = vec![2u8];
        bytes.extend_from_slice(&postcard::to_stdvec(&sample(0)).unwrap());
        assert_invalid(InviteV1::decode(&raw_text(&bytes)));
    }

    #[test]
    fn more_than_four_providers_is_invalid_on_decode() {
        let mut inv = sample(0);
        inv.providers = (0..5).map(|_| addr()).collect();
        assert_invalid(InviteV1::decode(&inv.encode()));
    }

    #[test]
    fn empty_name_and_empty_content_are_invalid() {
        let mut inv = sample(1);
        inv.name = "   ".to_string();
        assert_invalid(InviteV1::decode(&inv.encode()));

        let mut inv = sample(1);
        inv.total_size = 0;
        inv.file_count = 0;
        assert_invalid(InviteV1::decode(&inv.encode()));
    }

    #[test]
    fn file_contents_roundtrip() {
        let inv = sample(2);
        let contents = inv.to_file_contents();
        assert!(contents.ends_with('\n'));
        assert_eq!(InviteV1::from_file_contents(&contents).unwrap(), inv);
    }

    #[test]
    fn file_with_bom_and_crlf_parses() {
        let inv = sample(1);
        let text = inv.encode();
        let with_bom = format!("\u{feff}{text}\r\n");
        assert_eq!(InviteV1::from_file_contents(&with_bom).unwrap(), inv);
        let leading_blank = format!("\r\n\r\n{text}\r\n");
        assert_eq!(InviteV1::from_file_contents(&leading_blank).unwrap(), inv);
        let deep = format!("\u{feff}{}\r\n", inv.deep_link());
        assert_eq!(InviteV1::from_file_contents(&deep).unwrap(), inv);
    }

    #[test]
    fn empty_file_is_invalid_invite() {
        assert_invalid(InviteV1::from_file_contents(""));
        assert_invalid(InviteV1::from_file_contents("\u{feff}\r\n  \r\n"));
    }
}
