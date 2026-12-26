//! Announcements of a channel member (specs/003-channel-docs-blobs research R3): mirror
//! flag, current documents and the set of served hashes. Sent as `RoomMsg::Announce` next
//! to the unchanged `Presence`; a 002 node cannot decode it and skips it.
//!
//! One gossip message is at most 4096 bytes (shared with 002 nodes), so up to 256 hashes
//! travel as 8-byte prefixes, more as a Bloom filter of at most 3 KiB.

use iroh_blobs::Hash;
use serde::{Deserialize, Serialize};

/// Up to this many hashes are sent as prefixes.
pub const MAX_PREFIXES: usize = 256;
/// Largest Bloom filter.
pub const MAX_BLOOM_BYTES: usize = 3072;
/// Most documents in one announcement.
pub const MAX_DOC_REFS: usize = 16;
const BITS_PER_ITEM: usize = 10;
const MAX_K: usize = 8;

/// A current document of the sender (content downloaded and checked).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocRef {
    pub kind: String,
    pub seq: u64,
    /// `blake3(payload)` of the header.
    pub body: [u8; 32],
    /// Hash of the content.
    pub content: [u8; 32],
}

/// Hashes the sender serves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HaveSet {
    /// First 8 bytes of each BLAKE3.
    Prefixes(Vec<[u8; 8]>),
    /// `k` indices `u32_le(hash[4j..4j+4]) mod m`, `m = 8 · bits.len()`.
    Bloom { k: u8, bits: Vec<u8> },
}

impl Default for HaveSet {
    fn default() -> Self {
        Self::Prefixes(Vec::new())
    }
}

fn prefix(hash: &Hash) -> [u8; 8] {
    let mut p = [0; 8];
    p.copy_from_slice(&hash.as_bytes()[..8]);
    p
}

fn bloom_index(hash: &Hash, j: usize, m: usize) -> usize {
    let b = hash.as_bytes();
    let v = u32::from_le_bytes([b[4 * j], b[4 * j + 1], b[4 * j + 2], b[4 * j + 3]]);
    v as usize % m
}

fn bloom(hashes: &[Hash], bytes: usize) -> HaveSet {
    let bytes = bytes.max(1);
    let m = bytes * 8;
    let n = hashes.len().max(1);
    let k = ((m as f64 / n as f64) * std::f64::consts::LN_2).round().clamp(1.0, MAX_K as f64) as usize;
    let mut bits = vec![0u8; bytes];
    for h in hashes {
        for j in 0..k {
            let i = bloom_index(h, j, m);
            bits[i / 8] |= 1 << (i % 8);
        }
    }
    HaveSet::Bloom { k: k as u8, bits }
}

impl HaveSet {
    /// Prefixes for ≤ 256 hashes, otherwise a Bloom filter of `min(10·n, 24 576)` bits.
    pub fn build(hashes: &[Hash]) -> Self {
        if hashes.len() <= MAX_PREFIXES {
            let mut list: Vec<[u8; 8]> = hashes.iter().map(prefix).collect();
            list.sort_unstable();
            list.dedup();
            return Self::Prefixes(list);
        }
        let bytes = (hashes.len() * BITS_PER_ITEM).div_ceil(8).min(MAX_BLOOM_BYTES);
        bloom(hashes, bytes)
    }

    /// May contain false positives, never false negatives.
    pub fn contains(&self, hash: &Hash) -> bool {
        match self {
            // A received list may be unsorted: at most 256 entries, a scan is cheap.
            Self::Prefixes(list) => list.contains(&prefix(hash)),
            Self::Bloom { k, bits } => {
                if *k == 0 || (*k as usize) > MAX_K || bits.is_empty() || bits.len() > MAX_BLOOM_BYTES {
                    return false;
                }
                let m = bits.len() * 8;
                (0..*k as usize).all(|j| {
                    let i = bloom_index(hash, j, m);
                    bits[i / 8] & (1 << (i % 8)) != 0
                })
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Prefixes(list) => list.is_empty(),
            Self::Bloom { k, bits } => {
                *k == 0
                    || (*k as usize) > MAX_K
                    || bits.is_empty()
                    || bits.len() > MAX_BLOOM_BYTES
                    || bits.iter().all(|b| *b == 0)
            }
        }
    }

    /// Limits on the wire: prevents oversized filters or zero-hash-function Bloom filters.
    pub fn validate(&self) -> bool {
        match self {
            Self::Prefixes(list) => list.len() <= MAX_PREFIXES,
            Self::Bloom { k, bits } => {
                (1..=MAX_K as u8).contains(k) && !bits.is_empty() && bits.len() <= MAX_BLOOM_BYTES
            }
        }
    }
}

/// What a member says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnounceV1 {
    pub endpoint_id: [u8; 32],
    pub mirror: bool,
    pub docs: Vec<DocRef>,
    pub have: HaveSet,
}

impl AnnounceV1 {
    /// Checks limits and field formats of a received announcement.
    pub fn validate(&self) -> bool {
        self.docs.len() <= MAX_DOC_REFS
            && self.docs.iter().all(|d| super::doc::valid_kind(&d.kind))
            && self.have.validate()
    }
}

/// Local part of the announcement, kept by the channel; the room adds `endpoint_id`.
#[derive(Debug, Clone, Default)]
pub struct LocalAnnounce {
    pub mirror: bool,
    pub docs: Vec<DocRef>,
    /// Every served hash: the set is rebuilt to fit the message.
    pub hashes: Vec<Hash>,
}

impl LocalAnnounce {
    /// The announcement whose `postcard` encoding (wrapped by `wrap`) is at most
    /// `max_bytes`. Documents are never dropped; the Bloom filter shrinks instead.
    pub fn build(&self, me: [u8; 32], max_bytes: usize, wrap: impl Fn(&AnnounceV1) -> usize) -> AnnounceV1 {
        let mut docs = self.docs.clone();
        docs.truncate(MAX_DOC_REFS);
        let mut a = AnnounceV1 {
            endpoint_id: me,
            mirror: self.mirror,
            docs,
            have: HaveSet::build(&self.hashes),
        };
        while wrap(&a) > max_bytes {
            let bytes = match &a.have {
                HaveSet::Prefixes(list) if list.is_empty() => break,
                HaveSet::Prefixes(_) => MAX_BLOOM_BYTES.min((self.hashes.len() * BITS_PER_ITEM).div_ceil(8)),
                HaveSet::Bloom { bits, .. } if bits.len() <= 1 => break,
                HaveSet::Bloom { bits, .. } => bits.len() / 2,
            };
            a.have = bloom(&self.hashes, bytes);
        }
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hashes(n: usize, salt: u8) -> Vec<Hash> {
        (0..n).map(|i| Hash::new([&(i as u64).to_le_bytes()[..], &[salt]].concat())).collect()
    }

    #[test]
    fn prefixes_up_to_256_then_bloom() {
        let h = hashes(256, 0);
        let set = HaveSet::build(&h);
        assert!(matches!(set, HaveSet::Prefixes(ref l) if l.len() == 256));
        assert!(h.iter().all(|x| set.contains(x)));
        assert!(!set.contains(&hashes(1, 9)[0]));
        let h = hashes(257, 0);
        let set = HaveSet::build(&h);
        assert!(matches!(set, HaveSet::Bloom { .. }));
        assert!(h.iter().all(|x| set.contains(x)));
    }

    #[test]
    fn bloom_false_positive_rate() {
        let set = HaveSet::build(&hashes(1000, 0));
        let probes = hashes(10_000, 7);
        let fp = probes.iter().filter(|x| set.contains(x)).count();
        assert!(fp <= 200, "false positives {fp} of 10000");
        if let HaveSet::Bloom { bits, .. } = &set {
            assert!(bits.len() <= MAX_BLOOM_BYTES);
        }
    }

    fn doc_refs() -> Vec<DocRef> {
        (0..MAX_DOC_REFS)
            .map(|i| DocRef { kind: format!("{i:0>32}"), seq: u64::MAX, body: [1; 32], content: [2; 32] })
            .collect()
    }

    /// 256 prefixes and 16 documents with 32-character kinds fit one gossip message.
    #[test]
    fn worst_case_fits_gossip() {
        let limit = 4096 - 40 - 40; // gossip framing, then the room seal (nonce + tag)
        for n in [256, 5000] {
            let local = LocalAnnounce { mirror: true, docs: doc_refs(), hashes: hashes(n, 0) };
            let size = |a: &AnnounceV1| postcard::to_stdvec(a).unwrap().len() + 1;
            let a = local.build([3; 32], limit, size);
            assert!(size(&a) <= limit, "{n}: {} bytes", size(&a));
            assert_eq!(a.docs.len(), MAX_DOC_REFS);
            assert!(local.hashes.iter().all(|x| a.have.contains(x)), "{n}: no false negatives");
        }
    }

    #[test]
    fn rejects_malformed_announce_and_zero_k_bloom() {
        let h = hashes(1, 3)[0];
        let zero_k = HaveSet::Bloom { k: 0, bits: vec![0] };
        assert!(!zero_k.contains(&h));
        assert!(zero_k.is_empty());
        assert!(!zero_k.validate());

        let too_many_k = HaveSet::Bloom { k: (MAX_K + 1) as u8, bits: vec![0xff] };
        assert!(!too_many_k.validate());
        assert!(!too_many_k.contains(&h));
        assert!(too_many_k.is_empty());

        let oversized_bloom = HaveSet::Bloom { k: 1, bits: vec![0; MAX_BLOOM_BYTES + 1] };
        assert!(!oversized_bloom.validate());
        assert!(!oversized_bloom.contains(&h));
        assert!(oversized_bloom.is_empty());

        let too_many_prefixes = HaveSet::Prefixes(vec![[0; 8]; MAX_PREFIXES + 1]);
        assert!(!too_many_prefixes.validate());

        let base = AnnounceV1 {
            endpoint_id: [1; 32],
            mirror: false,
            docs: Vec::new(),
            have: HaveSet::Prefixes(Vec::new()),
        };
        assert!(base.validate());

        let mut too_many_docs = base.clone();
        too_many_docs.docs = (0..MAX_DOC_REFS + 1)
            .map(|i| DocRef { kind: format!("d{i}"), seq: 1, body: [0; 32], content: [0; 32] })
            .collect();
        assert!(!too_many_docs.validate());

        let mut bad_kind = base.clone();
        bad_kind.docs = vec![DocRef { kind: "Bad Kind".into(), seq: 1, body: [0; 32], content: [0; 32] }];
        assert!(!bad_kind.validate());

        let mut bad_have = base;
        bad_have.have = zero_k;
        assert!(!bad_have.validate());
    }
}
