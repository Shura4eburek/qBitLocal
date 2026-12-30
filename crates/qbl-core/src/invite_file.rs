//! `.qbl` file: the invite text, optionally followed by a line with the packed file list
//! (specs/005-qbl-file-list/contracts/formats.md).
//!
//! The list is made of the two service blobs of the collection plus the file sizes. The
//! blobs are proven by the root hash of the invite. Sizes are not covered by that hash:
//! only their sum is checked here, the real ones are known after the download.

use std::io::{Read, Write};

use bytes::Bytes;
use data_encoding::BASE64;
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use iroh_blobs::{Hash, format::collection::CollectionMeta, hashseq::HashSeq};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, Result};
use crate::invite::InviteV1;

const LIST_PREFIX: &str = "qbl-list1:";
/// Largest `.qbl` file that is read.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_UNPACKED: u64 = 256 * 1024 * 1024;
const MAX_FILES: usize = 2_000_000;
/// Deepest path that is shown as a tree (the tree is built recursively).
pub(crate) const MAX_DEPTH: usize = 256;
/// `CollectionMeta` starts with a fixed 13-byte header, then the number of names.
const META_HEADER: usize = 13;

/// Verified file list of a share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileListV1 {
    /// Hash sequence of the collection: the meta blob, then the files.
    hash_seq: Vec<u8>,
    /// Meta blob of the collection (file names).
    meta: Vec<u8>,
    sizes: Vec<u64>,
}

/// Contents of a `.qbl` file or a pasted link.
#[derive(Debug)]
pub(crate) struct InviteFile {
    pub invite: InviteV1,
    pub list: Option<FileListV1>,
    /// The file has a list, but it is damaged or belongs to another share.
    pub list_rejected: bool,
}

fn bad(msg: impl Into<String>) -> CoreError {
    CoreError::InvalidInvite(format!("file list: {}", msg.into()))
}

impl InviteFile {
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(CoreError::InvalidInvite("the file is too large".into()));
        }
        let mut lines = text
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty());
        let first = lines
            .next()
            .ok_or_else(|| CoreError::InvalidInvite("empty invite".into()))?;
        let invite = InviteV1::decode(first)?;
        let (mut list, mut list_rejected) = (None, false);
        if let Some(body) = lines.find_map(|l| l.strip_prefix(LIST_PREFIX)) {
            let unpacked = BASE64
                .decode(body.trim().as_bytes())
                .map_err(|e| bad(format!("bad base64: {e}")))
                .and_then(|packed| FileListV1::unpack(&packed, &invite));
            match unpacked {
                Ok(l) => list = Some(l),
                Err(e) => {
                    tracing::warn!("{e}");
                    list_rejected = true;
                }
            }
        }
        Ok(Self { invite, list, list_rejected })
    }

    /// File contents: the invite line and the list line.
    pub fn write(invite: &InviteV1, list: &FileListV1) -> Result<String> {
        let mut out = invite.to_file_contents();
        out.push_str(LIST_PREFIX);
        out.push_str(&BASE64.encode(&list.pack()?));
        out.push('\n');
        if out.len() as u64 > MAX_FILE_BYTES {
            return Err(CoreError::Internal("the file list is too large for a .qbl file".into()));
        }
        Ok(out)
    }
}

impl FileListV1 {
    /// Checks the parts against the invite.
    pub fn new(hash_seq: Vec<u8>, meta: Vec<u8>, sizes: Vec<u64>, invite: &InviteV1) -> Result<Self> {
        let list = Self { hash_seq, meta, sizes };
        list.verify(invite)?;
        Ok(list)
    }

    fn verify(&self, invite: &InviteV1) -> Result<()> {
        if Hash::new(&self.hash_seq).as_bytes() != &invite.root_hash {
            return Err(bad("belongs to another share"));
        }
        let seq = HashSeq::new(Bytes::copy_from_slice(&self.hash_seq))
            .ok_or_else(|| bad("bad hash sequence"))?;
        if seq.get(0) != Some(Hash::new(&self.meta)) {
            return Err(bad("names do not match the share"));
        }
        let files = seq.len() - 1;
        if files > MAX_FILES || files != invite.file_count as usize {
            return Err(bad("wrong number of files"));
        }
        if self.sizes.len() != files {
            return Err(bad("incomplete"));
        }
        if names_of(&self.meta, files)?.iter().any(|n| too_deep(n)) {
            return Err(bad("too many nested folders"));
        }
        let total = self.sizes.iter().try_fold(0u64, |sum, s| sum.checked_add(*s));
        if total != Some(invite.total_size) {
            return Err(bad("sizes do not match the share"));
        }
        Ok(())
    }

    pub fn pack(&self) -> Result<Vec<u8>> {
        let raw = postcard::to_stdvec(self).map_err(|e| CoreError::Internal(e.to_string()))?;
        if raw.len() as u64 > MAX_UNPACKED {
            return Err(CoreError::Internal("the file list is too large for a .qbl file".into()));
        }
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw)?;
        Ok(enc.finish()?)
    }

    pub fn unpack(packed: &[u8], invite: &InviteV1) -> Result<Self> {
        let mut raw = Vec::new();
        DeflateDecoder::new(packed)
            .take(MAX_UNPACKED + 1)
            .read_to_end(&mut raw)
            .map_err(|e| bad(e.to_string()))?;
        if raw.len() as u64 > MAX_UNPACKED {
            return Err(bad("too large"));
        }
        // Field by field: a small file must not make us allocate for a huge claimed count.
        let (hash_seq, rest): (Vec<u8>, &[u8]) = take(&raw)?;
        let (meta, rest): (Vec<u8>, &[u8]) = take(rest)?;
        let (count, _): (u64, &[u8]) = take(rest)?;
        if count > MAX_FILES as u64 || count != u64::from(invite.file_count) {
            return Err(bad("wrong number of files"));
        }
        let (sizes, tail): (Vec<u64>, &[u8]) = take(rest)?;
        if !tail.is_empty() {
            return Err(bad("trailing bytes"));
        }
        Self::new(hash_seq, meta, sizes, invite)
    }

    /// Name, hash and claimed size of every file, in the order of the share.
    pub fn files(&self) -> Result<Vec<(String, Hash, u64)>> {
        let seq = HashSeq::new(Bytes::copy_from_slice(&self.hash_seq))
            .ok_or_else(|| bad("bad hash sequence"))?;
        Ok(names_of(&self.meta, seq.len() - 1)?
            .into_iter()
            .zip(seq.iter().skip(1))
            .zip(&self.sizes)
            .map(|((name, hash), size)| (name, hash, *size))
            .collect())
    }

    /// Blobs for the download store (hash sequence, meta) and the sizes.
    pub fn into_parts(self) -> (Vec<u8>, Vec<u8>, Vec<u64>) {
        (self.hash_seq, self.meta, self.sizes)
    }
}

fn take<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<(T, &'a [u8])> {
    postcard::take_from_bytes(bytes).map_err(|e| bad(e.to_string()))
}

pub(crate) fn too_deep(name: &str) -> bool {
    name.split('/').count() > MAX_DEPTH
}

/// The `files` names in a meta blob of a collection. The count is compared before the
/// names are decoded: an empty name takes 1 byte there and 24 in memory.
pub(crate) fn names_of(meta: &[u8], files: usize) -> Result<Vec<String>> {
    let (count, _): (u64, &[u8]) = take(meta.get(META_HEADER..).unwrap_or_default())?;
    if count != files as u64 {
        return Err(bad("wrong number of names"));
    }
    let meta: CollectionMeta = postcard::from_bytes(meta).map_err(|e| bad(e.to_string()))?;
    if !meta.check_header() {
        return Err(bad("bad header"));
    }
    Ok(meta.names().to_vec())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use iroh_blobs::format::collection::Collection;

    fn sample() -> (InviteV1, FileListV1) {
        let c: Collection = [("a/b.txt", 1u8), ("видео.mp4", 2), ("c", 3)]
            .into_iter()
            .map(|(n, b)| (n.to_string(), Hash::new([b])))
            .collect();
        let blobs: Vec<Bytes> = c.to_blobs().collect();
        // `to_blobs` yields the meta blob first, then the hash sequence.
        let (meta, seq) = (blobs[0].to_vec(), blobs[1].to_vec());
        let invite = InviteV1::new(*Hash::new(&seq).as_bytes(), "x".into(), 60, 3, vec![], 1);
        let list = FileListV1::new(seq, meta, vec![10, 20, 30], &invite).unwrap();
        (invite, list)
    }

    fn with_list(invite: &InviteV1, list: &FileListV1) -> InviteFile {
        let packed = BASE64.encode(&list.pack().unwrap());
        InviteFile::parse(&format!("{}\n{LIST_PREFIX}{packed}\n", invite.encode())).unwrap()
    }

    #[test]
    fn round_trip() {
        let (invite, list) = sample();
        let text = InviteFile::write(&invite, &list).unwrap();
        let back = InviteFile::parse(&text).unwrap();
        assert_eq!(back.invite, invite);
        assert_eq!(back.list.as_ref(), Some(&list));
        assert!(!back.list_rejected);
        let files = back.list.unwrap().files().unwrap();
        assert_eq!(files[1], ("видео.mp4".to_string(), Hash::new([2]), 20));
        // Versions 0.1–0.3 take the first line of the same file.
        assert_eq!(InviteV1::from_file_contents(&text).unwrap(), invite);
    }

    #[test]
    fn plain_invites_and_whitespace() {
        let (invite, list) = sample();
        for text in [invite.encode(), invite.to_file_contents(), invite.deep_link()] {
            let f = InviteFile::parse(&text).unwrap();
            assert_eq!(f.invite, invite);
            assert!(f.list.is_none() && !f.list_rejected);
        }
        let text = InviteFile::write(&invite, &list).unwrap().replace('\n', "\r\n\r\n");
        assert!(InviteFile::parse(&format!("\u{feff}\r\n{text}")).unwrap().list.is_some());
        let unknown = InviteFile::parse(&format!("{}\nqbl-list9:abc\n", invite.encode())).unwrap();
        assert!(unknown.list.is_none() && !unknown.list_rejected);
        assert!(InviteFile::parse("  \n").is_err());
        assert!(InviteFile::parse("garbage").is_err());
    }

    #[test]
    fn damaged_lists_are_rejected_but_the_invite_works() {
        let (invite, list) = sample();
        let damage: [fn(&mut FileListV1); 6] = [
            |l| l.hash_seq[40] ^= 1,
            |l| l.hash_seq.truncate(64),
            |l| {
                let n = l.meta.len();
                l.meta[n - 1] ^= 1;
            },
            |l| l.sizes[0] += 1,
            |l| {
                l.sizes.pop();
            },
            |l| l.sizes = vec![u64::MAX, 60, 1],
        ];
        for (i, f) in damage.into_iter().enumerate() {
            let mut broken = list.clone();
            f(&mut broken);
            let got = with_list(&invite, &broken);
            assert!(got.list.is_none() && got.list_rejected, "case {i}");
            assert_eq!(got.invite, invite);
        }
        let text = InviteFile::write(&invite, &list).unwrap();
        let cut = InviteFile::parse(&text[..text.len() - 9]).unwrap();
        assert!(cut.list_rejected);
        let mut other = invite.clone();
        other.file_count = 4;
        assert!(with_list(&other, &list).list_rejected);
    }

    #[test]
    fn claimed_counts_are_checked_before_decoding() {
        // Valid hashes, but far more names than files.
        let mut meta = Collection::HEADER.to_vec();
        meta.extend(postcard::to_stdvec(&vec![""; 5_000_000]).unwrap());
        let seq = [Hash::new(&meta), Hash::new([1])].map(|h| *h.as_bytes()).concat();
        let invite = InviteV1::new(*Hash::new(&seq).as_bytes(), "x".into(), 1, 1, vec![], 1);
        let err = FileListV1::new(seq, meta, vec![1], &invite).unwrap_err();
        assert!(err.to_string().contains("wrong number of names"), "{err}");

        let (invite, mut list) = sample();
        list.sizes = vec![0; 5_000_000];
        let err = FileListV1::unpack(&list.pack().unwrap(), &invite).unwrap_err();
        assert!(err.to_string().contains("wrong number of files"), "{err}");
    }

    #[test]
    fn too_deep_paths_are_rejected() {
        let c: Collection = [("a/".repeat(5000) + "f", Hash::new([1]))].into_iter().collect();
        let blobs: Vec<Bytes> = c.to_blobs().collect();
        let invite = InviteV1::new(*Hash::new(&blobs[1]).as_bytes(), "x".into(), 1, 1, vec![], 1);
        let err = FileListV1::new(blobs[1].to_vec(), blobs[0].to_vec(), vec![1], &invite).unwrap_err();
        assert!(err.to_string().contains("nested"), "{err}");
    }

    #[test]
    fn unpacking_is_bounded() {
        let (invite, _) = sample();
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..=(MAX_UNPACKED / zeros.len() as u64) {
            enc.write_all(&zeros).unwrap();
        }
        let bomb = enc.finish().unwrap();
        assert!(FileListV1::unpack(&bomb, &invite).unwrap_err().to_string().contains("too large"));
        let huge = "x".repeat(MAX_FILE_BYTES as usize + 1);
        assert!(InviteFile::parse(&huge).is_err());
    }
}
