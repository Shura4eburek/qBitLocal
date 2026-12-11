//! Room crypto: messages sealed with `room_key` (XChaCha20-Poly1305), proof of the key for
//! `qbl/room-sync` without revealing it.

use crate::sealed;

pub(crate) fn seal(room_key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    sealed::seal(room_key, plain)
}

pub(crate) fn open(room_key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>> {
    sealed::open(room_key, data)
}

/// `blake3_keyed(room_key, nonce || client_endpoint_id)`.
pub(crate) fn sync_proof(room_key: &[u8; 32], nonce: &[u8; 32], client: &[u8; 32]) -> [u8; 32] {
    let mut h = blake3::Hasher::new_keyed(room_key);
    h.update(nonce);
    h.update(client);
    *h.finalize().as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_open_and_proof() {
        let key = [5u8; 32];
        let sealed = seal(&key, b"msg");
        assert_eq!(open(&key, &sealed).as_deref(), Some(&b"msg"[..]));
        assert_eq!(open(&[6u8; 32], &sealed), None);
        let p = sync_proof(&key, &[1; 32], &[2; 32]);
        assert_eq!(p, sync_proof(&key, &[1; 32], &[2; 32]));
        assert_ne!(p, sync_proof(&key, &[1; 32], &[3; 32]));
        assert_ne!(p, sync_proof(&[6u8; 32], &[1; 32], &[2; 32]));
    }
}
