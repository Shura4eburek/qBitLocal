//! Signed documents of an update channel (specs/003-channel-docs-blobs/contracts/formats.md).
//!
//! The event carries only a small signed header: `payload = 0x01 || postcard(DocV1)`, the
//! publisher signs `"qbl channel doc v1\0" || payload`. The content (≤ 4 MiB) is a blob
//! with the hash of the header, fetched from the members that announce the document.
//! Per kind the best header wins: higher `seq`, then higher `blake3(payload)`.

use serde::{Deserialize, Serialize};

use super::manifest::{PublisherPub, PublisherSecret};

const FORMAT_V1: u8 = 0x01;
const SIGN_CONTEXT: &[u8] = b"qbl channel doc v1\0";

/// Largest document content.
pub const MAX_DOC_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_KIND_CHARS: usize = 32;
/// Largest `payload` of a header (kind of 32 characters with room to spare).
pub const MAX_DOC_PAYLOAD: usize = 256;

/// Header of one document version. No timestamps: the same content under the same
/// `seq` is the same payload, so a duplicate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocV1 {
    /// `channel_topic`: a document of one channel is invalid in another.
    pub channel: [u8; 32],
    pub kind: String,
    pub seq: u64,
    pub size: u64,
    pub blake3: [u8; 32],
}

/// Why a document header was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocReject {
    Decode,
    Format,
    Signature,
    Channel,
    Kind,
    Limits,
}

impl DocReject {
    /// Value of `reason=` in the `doc.rejected` log.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Decode => "decode",
            Self::Format => "format",
            Self::Signature => "signature",
            Self::Channel => "channel",
            Self::Kind => "kind",
            Self::Limits => "limits",
        }
    }
}

/// `1..=32` characters of `[a-z0-9._-]`.
pub fn valid_kind(kind: &str) -> bool {
    (1..=MAX_KIND_CHARS).contains(&kind.len())
        && kind
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
}

/// Order of headers of one kind: `(seq, body)` compared lexicographically.
pub fn better(a: (u64, [u8; 32]), b: (u64, [u8; 32])) -> bool {
    a > b
}

/// The header as it travels.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SignedDoc {
    pub payload: Vec<u8>,
    pub signature: Vec<u8>,
}

fn signed_message(payload: &[u8]) -> Vec<u8> {
    [SIGN_CONTEXT, payload].concat()
}

impl SignedDoc {
    pub fn sign(secret: &PublisherSecret, d: &DocV1) -> Self {
        let mut payload = vec![FORMAT_V1];
        payload.extend(postcard::to_stdvec(d).unwrap_or_default());
        let signature = secret.sign_raw(&signed_message(&payload)).to_vec();
        Self { payload, signature }
    }

    /// `blake3(payload)`: the tie-break of equal `seq`.
    pub fn body(&self) -> [u8; 32] {
        *blake3::hash(&self.payload).as_bytes()
    }

    /// `blake3(payload || signature)`: relays of the same header are duplicates.
    pub fn id(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(&self.payload);
        h.update(&self.signature);
        *h.finalize().as_bytes()
    }

    /// The header without any check (stored headers were checked on ingest).
    pub fn decode(&self) -> Option<DocV1> {
        let (&format, body) = self.payload.split_first()?;
        if format != FORMAT_V1 {
            return None;
        }
        postcard::from_bytes(body).ok()
    }

    /// `(seq, body)` of a decodable header.
    pub fn rank(&self) -> Option<(u64, [u8; 32])> {
        self.decode().map(|d| (d.seq, self.body()))
    }

    /// Checks in the order of the contract: decode, format, signature, channel, kind
    /// (format and equality with the kind of the event), limits.
    pub fn verify(
        &self,
        channel_topic: &[u8; 32],
        publisher: &PublisherPub,
        outer_kind: &str,
    ) -> Result<DocV1, DocReject> {
        if self.payload.len() > MAX_DOC_PAYLOAD {
            return Err(DocReject::Limits);
        }
        let (&format, body) = self.payload.split_first().ok_or(DocReject::Decode)?;
        let (d, rest) = postcard::take_from_bytes::<DocV1>(body).map_err(|_| DocReject::Decode)?;
        if format != FORMAT_V1 {
            return Err(DocReject::Format);
        }
        if !rest.is_empty() {
            return Err(DocReject::Decode);
        }
        if !publisher.verify(&signed_message(&self.payload), &self.signature) {
            return Err(DocReject::Signature);
        }
        if &d.channel != channel_topic {
            return Err(DocReject::Channel);
        }
        if !valid_kind(&d.kind) || d.kind != outer_kind {
            return Err(DocReject::Kind);
        }
        if d.size > MAX_DOC_BYTES {
            return Err(DocReject::Limits);
        }
        Ok(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(channel: [u8; 32], kind: &str, seq: u64, content: &[u8]) -> DocV1 {
        DocV1 {
            channel,
            kind: kind.into(),
            seq,
            size: content.len() as u64,
            blake3: *blake3::hash(content).as_bytes(),
        }
    }

    #[test]
    fn signed_doc_roundtrip() {
        let key = PublisherSecret::generate();
        let d = doc([1; 32], "catalog", 3, b"{}");
        let s = SignedDoc::sign(&key, &d);
        assert_eq!(s.verify(&[1; 32], &key.public(), "catalog"), Ok(d.clone()));
        assert_eq!(s.decode(), Some(d));
        assert_eq!(s.rank(), Some((3, s.body())));
    }

    #[test]
    fn rejects() {
        let key = PublisherSecret::generate();
        let pk = key.public();
        let s = SignedDoc::sign(&key, &doc([1; 32], "catalog", 1, b"x"));
        let other = PublisherSecret::generate();
        assert_eq!(s.verify(&[1; 32], &other.public(), "catalog"), Err(DocReject::Signature));
        assert_eq!(s.verify(&[2; 32], &pk, "catalog"), Err(DocReject::Channel));
        assert_eq!(s.verify(&[1; 32], &pk, "marks"), Err(DocReject::Kind));
        for bad in ["Catalog", "a b", &"a".repeat(33), ""] {
            let s = SignedDoc::sign(&key, &doc([1; 32], bad, 1, b"x"));
            assert_eq!(s.verify(&[1; 32], &pk, bad), Err(DocReject::Kind), "{bad:?}");
        }
        let mut big = doc([1; 32], "catalog", 1, b"");
        big.size = MAX_DOC_BYTES + 1;
        let s = SignedDoc::sign(&key, &big);
        assert_eq!(s.verify(&[1; 32], &pk, "catalog"), Err(DocReject::Limits));
        big.size = MAX_DOC_BYTES;
        assert!(SignedDoc::sign(&key, &big).verify(&[1; 32], &pk, "catalog").is_ok());

        let mut unknown = SignedDoc::sign(&key, &doc([1; 32], "catalog", 1, b"x"));
        unknown.payload[0] = 2;
        assert_eq!(unknown.verify(&[1; 32], &pk, "catalog"), Err(DocReject::Format));
        let junk = SignedDoc { payload: vec![1, 0xff], signature: vec![0; 64] };
        assert_eq!(junk.verify(&[1; 32], &pk, "catalog"), Err(DocReject::Decode));
        let mut no_sig = SignedDoc::sign(&key, &doc([1; 32], "catalog", 1, b"x"));
        no_sig.signature.clear();
        assert_eq!(no_sig.verify(&[1; 32], &pk, "catalog"), Err(DocReject::Signature));
    }

    /// A manifest signature over the same payload is not a document signature, and vice versa.
    #[test]
    fn manifest_signature_is_not_a_doc_signature() {
        use crate::channel::manifest::{ManifestV1, Reject, SignedManifest};
        let key = PublisherSecret::generate();
        let s = SignedDoc::sign(&key, &doc([1; 32], "catalog", 1, b"x"));
        let forged = SignedDoc {
            payload: s.payload.clone(),
            signature: key
                .sign_raw(&[b"qbl channel manifest v1\0".as_slice(), &s.payload].concat())
                .to_vec(),
        };
        assert_eq!(forged.verify(&[1; 32], &key.public(), "catalog"), Err(DocReject::Signature));

        let m = ManifestV1 {
            channel: [1; 32],
            version: "1.0.0".into(),
            build_id: String::new(),
            file_name: "app.zip".into(),
            size: 10,
            blake3: [2; 32],
            collection_root: [3; 32],
            notes: String::new(),
            published_at: 1,
        };
        let mut payload = vec![FORMAT_V1];
        payload.extend(postcard::to_stdvec(&m).unwrap());
        let forged_manifest = SignedManifest {
            signature: key.sign_raw(&[SIGN_CONTEXT, &payload].concat()).to_vec(),
            payload,
        };
        assert_eq!(forged_manifest.verify(&[1; 32], &key.public()), Err(Reject::Signature));
    }

    #[test]
    fn order() {
        let key = PublisherSecret::generate();
        let a = SignedDoc::sign(&key, &doc([1; 32], "c", 2, b"a"));
        let b = SignedDoc::sign(&key, &doc([1; 32], "c", 2, b"b"));
        let (ra, rb) = (a.rank().unwrap(), b.rank().unwrap());
        assert_ne!(better(ra, rb), better(rb, ra), "equal seq: exactly one wins");
        assert_eq!(better(ra, rb), a.body() > b.body());
        let newer = SignedDoc::sign(&key, &doc([1; 32], "c", 3, b"a"));
        assert!(better(newer.rank().unwrap(), ra) && better(newer.rank().unwrap(), rb));
        assert!(!better(ra, ra), "same payload is not better");
        let dup = SignedDoc::sign(&key, &doc([1; 32], "c", 2, b"a"));
        assert_eq!(dup.body(), a.body(), "same content, same seq: same body");
    }
}
