//! Signed release manifest of an update channel
//! (specs/002-update-channel/contracts/formats.md).
//!
//! `payload = 0x01 || postcard(ManifestV1)`, the publisher signs
//! `"qbl channel manifest v1\0" || payload`, `id = blake3(payload || signature)`.

use std::fmt;
use std::io::Write;
use std::path::Path;

use data_encoding::{BASE32_NOPAD, HEXLOWER};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{CoreError, Result};

const FORMAT_V1: u8 = 0x01;
const SIGN_CONTEXT: &[u8] = b"qbl channel manifest v1\0";
const PUB_PREFIX: &str = "qblpk1";

pub const MAX_VERSION_CHARS: usize = 64;
pub const MAX_BUILD_ID_CHARS: usize = 128;
pub const MAX_FILE_NAME_CHARS: usize = 255;
pub const MAX_NOTES_CHARS: usize = 8000;

/// One release of the channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestV1 {
    /// `channel_topic`: a manifest of one channel is invalid in another.
    pub channel: [u8; 32],
    pub version: String,
    /// Informational.
    pub build_id: String,
    pub file_name: String,
    /// Size of the only file of the collection.
    pub size: u64,
    /// Hash of the only file of the collection.
    pub blake3: [u8; 32],
    /// Root of the iroh-blobs share.
    pub collection_root: [u8; 32],
    pub notes: String,
    /// Unix seconds, informational (not the order of releases).
    pub published_at: u64,
}

impl ManifestV1 {
    /// Size and range limits of the data model.
    pub fn validate(&self) -> bool {
        let name = &self.file_name;
        self.version.chars().count() <= MAX_VERSION_CHARS
            && self.semver().is_some()
            && self.build_id.chars().count() <= MAX_BUILD_ID_CHARS
            && (1..=MAX_FILE_NAME_CHARS).contains(&name.chars().count())
            && !name.contains(['/', '\\', ':'])
            && !name.contains("..")
            && self.size > 0
            && self.notes.chars().count() <= MAX_NOTES_CHARS
    }

    /// The parsed `version`, `None` if it is not a valid semver.
    pub fn semver(&self) -> Option<semver::Version> {
        semver::Version::parse(&self.version).ok()
    }
}

/// Why a manifest was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    Decode,
    Format,
    Signature,
    Channel,
    Limits,
}

impl Reject {
    /// Value of `reason=` in the `release.rejected` log.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Decode => "decode",
            Self::Format => "format",
            Self::Signature => "signature",
            Self::Channel => "channel",
            Self::Limits => "limits",
        }
    }
}

/// The manifest as it travels: the signed bytes and the ed25519 signature (64 bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedManifest {
    pub payload: Vec<u8>,
    pub signature: Vec<u8>,
}

fn signed_message(payload: &[u8]) -> Vec<u8> {
    [SIGN_CONTEXT, payload].concat()
}

impl SignedManifest {
    /// Signs `m` as is: the limits are checked by [`SignedManifest::verify`].
    pub fn sign(secret: &PublisherSecret, m: &ManifestV1) -> Self {
        // Serialization of strings and integers into a Vec cannot fail.
        let mut payload = vec![FORMAT_V1];
        payload.extend(postcard::to_stdvec(m).unwrap_or_default());
        let signature = secret.0.sign(&signed_message(&payload)).to_bytes().to_vec();
        Self { payload, signature }
    }

    pub fn id(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(&self.payload);
        h.update(&self.signature);
        *h.finalize().as_bytes()
    }

    /// Checks in the order of the contract: decode, format, signature, channel, limits.
    ///
    /// An unknown version byte is [`Reject::Format`] if the body starts with a decodable
    /// v1 layout, otherwise [`Reject::Decode`], as are trailing bytes in v1.
    pub fn verify(
        &self,
        channel_topic: &[u8; 32],
        publisher: &PublisherPub,
    ) -> Result<ManifestV1, Reject> {
        let (&format, body) = self.payload.split_first().ok_or(Reject::Decode)?;
        let (m, rest) =
            postcard::take_from_bytes::<ManifestV1>(body).map_err(|_| Reject::Decode)?;
        if format != FORMAT_V1 {
            return Err(Reject::Format);
        }
        if !rest.is_empty() {
            return Err(Reject::Decode);
        }
        if !publisher.verify(&signed_message(&self.payload), &self.signature) {
            return Err(Reject::Signature);
        }
        if &m.channel != channel_topic {
            return Err(Reject::Channel);
        }
        if !m.validate() {
            return Err(Reject::Limits);
        }
        Ok(m)
    }
}

/// The publisher's private key (`publisher.key`: 64 hex characters of the ed25519 seed).
pub struct PublisherSecret(SigningKey);

impl PublisherSecret {
    pub fn generate() -> Self {
        Self(SigningKey::from_bytes(&rand::random::<[u8; 32]>()))
    }

    /// Parses 64 hex characters; surrounding whitespace is ignored.
    pub fn from_hex(text: &str) -> Result<Self> {
        // The error must not repeat the input: it is the private key.
        let bad = || CoreError::InvalidKey("publisher key must be 64 hex characters".into());
        let bytes = HEXLOWER
            .decode(text.trim().to_ascii_lowercase().as_bytes())
            .map_err(|_| bad())?;
        let seed: [u8; 32] = bytes.as_slice().try_into().map_err(|_| bad())?;
        Ok(Self(SigningKey::from_bytes(&seed)))
    }

    pub fn to_hex(&self) -> String {
        HEXLOWER.encode(self.0.as_bytes())
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_hex(&std::fs::read_to_string(path)?)
    }

    /// Writes the key file; fails if it already exists.
    pub fn save_new(&self, path: impl AsRef<Path>) -> Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(path)?;
        file.write_all(format!("{}\n", self.to_hex()).as_bytes())?;
        file.sync_all()?;
        Ok(())
    }

    pub fn public(&self) -> PublisherPub {
        PublisherPub(self.0.verifying_key().to_bytes())
    }

    /// Signs `msg` as is (the caller adds the domain tag).
    pub(crate) fn sign_raw(&self, msg: &[u8]) -> [u8; 64] {
        self.0.sign(msg).to_bytes()
    }
}

/// Shows only the public key.
impl fmt::Debug for PublisherSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PublisherSecret")
            .field("public", &self.public().display())
            .finish_non_exhaustive()
    }
}

/// The publisher's public key, text form `qblpk1` + base32-lowercase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PublisherPub([u8; 32]);

impl PublisherPub {
    /// Fails if the bytes are not an ed25519 point.
    pub fn from_bytes(bytes: &[u8; 32]) -> Result<Self> {
        VerifyingKey::from_bytes(bytes)
            .map_err(|_| CoreError::InvalidKey("not an ed25519 public key".into()))?;
        Ok(Self(*bytes))
    }

    pub fn display(&self) -> String {
        format!(
            "{PUB_PREFIX}{}",
            BASE32_NOPAD.encode(&self.0).to_ascii_lowercase()
        )
    }

    pub fn parse(text: &str) -> Result<Self> {
        let bad = || CoreError::InvalidKey("expected a qblpk1 publisher key".into());
        let text = text.trim().to_ascii_lowercase();
        let b32 = text.strip_prefix(PUB_PREFIX).ok_or_else(bad)?;
        let bytes = BASE32_NOPAD
            .decode(b32.to_ascii_uppercase().as_bytes())
            .map_err(|_| bad())?;
        Self::from_bytes(bytes.as_slice().try_into().map_err(|_| bad())?)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Strict ed25519 verification; `false` for a signature of a wrong length.
    pub fn verify(&self, msg: &[u8], sig: &[u8]) -> bool {
        let (Ok(key), Ok(sig)) = (VerifyingKey::from_bytes(&self.0), <[u8; 64]>::try_from(sig))
        else {
            return false;
        };
        key.verify_strict(msg, &Signature::from_bytes(&sig)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_and_keys_roundtrip() {
        let secret = PublisherSecret::generate();
        let public = PublisherPub::parse(&secret.public().display()).expect("public key");
        assert_eq!(public, secret.public());
        let restored = PublisherSecret::from_hex(&secret.to_hex()).expect("secret key");
        let m = ManifestV1 {
            channel: [1; 32],
            version: "1.2.3".into(),
            build_id: "abc".into(),
            file_name: "app.zip".into(),
            size: 10,
            blake3: [2; 32],
            collection_root: [3; 32],
            notes: String::new(),
            published_at: 100,
        };
        let signed = SignedManifest::sign(&restored, &m);
        assert_eq!(signed.verify(&[1; 32], &public), Ok(m));
    }

    fn sample() -> ManifestV1 {
        ManifestV1 {
            channel: [1; 32],
            version: "1.0.0".into(),
            build_id: "b1".into(),
            file_name: "app.zip".into(),
            size: 10,
            blake3: [2; 32],
            collection_root: [3; 32],
            notes: "notes".into(),
            published_at: 100,
        }
    }

    #[test]
    fn bad_signatures_are_rejected() {
        let key = PublisherSecret::generate();
        let other = PublisherSecret::generate();
        let signed = SignedManifest::sign(&key, &sample());
        let unsigned = SignedManifest {
            payload: signed.payload.clone(),
            signature: Vec::new(),
        };
        assert_eq!(unsigned.verify(&[1; 32], &key.public()), Err(Reject::Signature));
        let junk = SignedManifest {
            payload: signed.payload.clone(),
            signature: vec![7; 64],
        };
        assert_eq!(junk.verify(&[1; 32], &key.public()), Err(Reject::Signature));
        assert_eq!(signed.verify(&[1; 32], &other.public()), Err(Reject::Signature));
        let forged = SignedManifest::sign(&other, &sample());
        assert_eq!(forged.verify(&[1; 32], &key.public()), Err(Reject::Signature));
        let mut tampered = signed.clone();
        let last = tampered.payload.len() - 1;
        tampered.payload[last] ^= 1;
        assert!(tampered.verify(&[1; 32], &key.public()).is_err());
    }

    #[test]
    fn other_channel_is_rejected() {
        let key = PublisherSecret::generate();
        let signed = SignedManifest::sign(&key, &sample());
        assert_eq!(signed.verify(&[9; 32], &key.public()), Err(Reject::Channel));
    }

    #[test]
    fn decode_and_format() {
        let key = PublisherSecret::generate();
        let empty = SignedManifest {
            payload: Vec::new(),
            signature: vec![0; 64],
        };
        assert_eq!(empty.verify(&[1; 32], &key.public()), Err(Reject::Decode));
        let garbage = SignedManifest {
            payload: vec![1, 0xff, 0xff],
            signature: vec![0; 64],
        };
        assert_eq!(garbage.verify(&[1; 32], &key.public()), Err(Reject::Decode));
        let mut v2 = SignedManifest::sign(&key, &sample());
        v2.payload[0] = 2;
        assert_eq!(v2.verify(&[1; 32], &key.public()), Err(Reject::Format));
    }

    #[test]
    fn every_limit_is_checked() {
        let key = PublisherSecret::generate();
        type Mutation = Box<dyn Fn(&mut ManifestV1)>;
        let cases: Vec<Mutation> = vec![
            Box::new(|m| m.version = "not semver".into()),
            Box::new(|m| m.version = format!("1.0.0-{}", "a".repeat(64))),
            Box::new(|m| m.build_id = "b".repeat(129)),
            Box::new(|m| m.file_name = String::new()),
            Box::new(|m| m.file_name = "a".repeat(256)),
            Box::new(|m| m.file_name = "dir/app.zip".into()),
            Box::new(|m| m.file_name = "dir\\app.zip".into()),
            Box::new(|m| m.file_name = "c:app.zip".into()),
            Box::new(|m| m.file_name = "..".into()),
            Box::new(|m| m.size = 0),
            Box::new(|m| m.notes = "n".repeat(8001)),
        ];
        for (i, change) in cases.iter().enumerate() {
            let mut m = sample();
            change(&mut m);
            let signed = SignedManifest::sign(&key, &m);
            assert_eq!(signed.verify(&[1; 32], &key.public()), Err(Reject::Limits), "case {i}");
        }
        let mut ok = sample();
        ok.notes = "n".repeat(8000);
        ok.build_id = "b".repeat(128);
        ok.file_name = "a".repeat(255);
        assert!(SignedManifest::sign(&key, &ok).verify(&[1; 32], &key.public()).is_ok());
    }

    #[test]
    fn public_key_text_rejects_garbage() {
        assert!(PublisherPub::parse("qblpk1").is_err());
        assert!(PublisherPub::parse("qblpk1zzzz").is_err());
        assert!(PublisherPub::parse("hello").is_err());
        let key = PublisherSecret::generate();
        let text = key.public().display();
        assert!(text.starts_with("qblpk1"));
        assert_eq!(PublisherPub::parse(&format!("  {}  ", text.to_uppercase().replace("QBLPK1", "qblpk1"))).unwrap(), key.public());
    }

    #[test]
    fn save_new_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("publisher.key");
        let a = PublisherSecret::generate();
        a.save_new(&path).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(PublisherSecret::generate().save_new(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(PublisherSecret::load(&path).unwrap().public(), a.public());
    }

    #[test]
    fn id_depends_on_signature() {
        let key = PublisherSecret::generate();
        let a = SignedManifest::sign(&key, &sample());
        let mut b = a.clone();
        b.signature[0] ^= 1;
        assert_ne!(a.id(), b.id());
    }
}
