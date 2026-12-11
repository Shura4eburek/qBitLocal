//! Symmetric sealing of gossip messages: XChaCha20-Poly1305, random 24-byte nonce in front.
//! The random nonce also makes repeated identical messages distinct for iroh-gossip,
//! which drops duplicates by content.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};

const NONCE_LEN: usize = 24;

pub(crate) fn seal(key: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    let nonce_bytes: [u8; NONCE_LEN] = rand::random();
    let nonce = XNonce::from(nonce_bytes);
    // Encryption into a Vec cannot fail for messages of sane size.
    let ct = cipher.encrypt(&nonce, plaintext).unwrap_or_default();
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    out
}

/// `None` for a wrong key, a forged or a truncated message.
pub(crate) fn open(key: &[u8; 32], sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < NONCE_LEN {
        return None;
    }
    let (nonce, ct) = sealed.split_at(NONCE_LEN);
    let nonce: [u8; NONCE_LEN] = nonce.try_into().ok()?;
    let cipher = XChaCha20Poly1305::new(&Key::from(*key));
    cipher.decrypt(&XNonce::from(nonce), ct).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tamper() {
        let key = [7u8; 32];
        let a = seal(&key, b"hello");
        let b = seal(&key, b"hello");
        assert_ne!(a, b, "random nonce");
        assert_eq!(open(&key, &a).as_deref(), Some(&b"hello"[..]));
        assert_eq!(open(&[8u8; 32], &a), None);
        let mut bad = a.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(open(&key, &bad), None);
        assert_eq!(open(&key, &a[..10]), None);
    }
}
