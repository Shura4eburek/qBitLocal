//! Secret of a direct chat, derived from the X25519 Diffie–Hellman of two node keys
//! (specs/004-friends-direct-messages/research.md, R1).

use crate::room::id::RoomSecret;
use crate::{CoreError, Result};

const CTX_DM: &str = "qbl dm v1 secret";

/// Room secret of the direct chat between `me` and `friend`. Both sides get the same value:
/// BLAKE3 over `dh ‖ min(pub) ‖ max(pub)`, truncated to 16 bytes.
///
/// Fails with [`CoreError::FriendInvalid`] if the friend's key gives an all-zero shared
/// value (low-order point).
// used by friend::mod (T018)
#[allow(dead_code)]
pub(crate) fn dm_secret(me: &iroh::SecretKey, friend: &iroh::EndpointId) -> Result<RoomSecret> {
    let scalar = ed25519_dalek::SigningKey::from_bytes(&me.to_bytes()).to_scalar_bytes();
    let dh = friend
        .as_verifying_key()
        .to_montgomery()
        .mul_clamped(scalar)
        .to_bytes();
    if dh == [0u8; 32] {
        return Err(CoreError::FriendInvalid);
    }

    let mine = *me.public().as_bytes();
    let theirs = *friend.as_bytes();
    let mut input = [0u8; 96];
    input[..32].copy_from_slice(&dh);
    input[32..64].copy_from_slice(&mine.min(theirs));
    input[64..].copy_from_slice(&mine.max(theirs));

    let full = blake3::derive_key(CTX_DM, &input);
    let mut out = [0u8; 16];
    out.copy_from_slice(&full[..16]);
    Ok(RoomSecret(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> iroh::SecretKey {
        iroh::SecretKey::from_bytes(&[n; 32])
    }

    #[test]
    fn both_sides_derive_the_same_secret() {
        let (a, b) = (key(1), key(2));
        assert_eq!(
            dm_secret(&a, &b.public()).unwrap(),
            dm_secret(&b, &a.public()).unwrap()
        );
    }

    #[test]
    fn different_pairs_have_different_secrets() {
        let (a, b, c) = (key(1), key(2), key(3));
        let ab = dm_secret(&a, &b.public()).unwrap();
        assert_ne!(ab, dm_secret(&a, &c.public()).unwrap());
        assert_ne!(ab, dm_secret(&b, &c.public()).unwrap());
    }

    #[test]
    fn secret_is_deterministic_and_apart_from_channels() {
        let (a, b) = (key(1), key(2));
        let secret = dm_secret(&a, &b.public()).unwrap();
        assert_eq!(secret, dm_secret(&a, &b.public()).unwrap());
        assert_ne!(secret.topic_id(), secret.channel_room().topic_id());
    }

    #[test]
    fn low_order_keys_are_rejected() {
        let mut identity = [0u8; 32];
        identity[0] = 1;
        for point in [[0u8; 32], identity] {
            // iroh accepts any curve point, so the all-zero DH check has to catch these.
            let friend = iroh::PublicKey::from_bytes(&point).unwrap();
            assert!(matches!(
                dm_secret(&key(1), &friend),
                Err(CoreError::FriendInvalid)
            ));
        }
    }
}
