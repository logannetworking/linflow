// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Session key derivation. spec §2.5 [CONFIRMED]
//!
//! Iterated hash, not HKDF/PBKDF2:
//! `prev = H(prev ‖ secret ‖ salt)`, then `count-1` more `prev = H(prev)`, appended until long enough.

use sha2::{Digest, Sha512};
use zeroize::Zeroizing;

use crate::secret::Secret32;

/// Only parameters ever observed and accepted (§3.4 responder requirements).
pub const KEY_LENGTH: u64 = 32;
pub const DIGEST_NAME: &str = "SHA2-512";
pub const COUNT: u64 = 1;

/// `KDF(secret, salt, 32, SHA-512, count)`. With count = 1 this is `SHA-512(secret ‖ salt)[..32]`.
pub fn derive_session_key(secret: &[u8; 32], salt: &[u8], count: u64) -> Secret32 {
    // Fixed-size, zeroize-on-drop buffers: no intermediate Vec is dropped holding key material.
    let mut out = Zeroizing::new([0u8; 64]);
    let mut filled = 0usize;
    let mut prev = Zeroizing::new([0u8; 64]);
    let mut have_prev = false;
    while filled < KEY_LENGTH as usize {
        let mut h = Sha512::new();
        if have_prev {
            h.update(prev.as_slice());
        }
        h.update(secret);
        h.update(salt);
        prev.copy_from_slice(&h.finalize());
        for _ in 1..count.max(1) {
            let next = Sha512::digest(prev.as_slice());
            prev.copy_from_slice(&next);
        }
        have_prev = true;
        let take = (out.len() - filled).min(prev.len());
        out[filled..filled + take].copy_from_slice(&prev[..take]);
        filled += take;
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&out[..32]);
    Secret32::copy_from(&key)
}
