// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Secret holders. Contents are zeroized on drop and never shown by `Debug`.
//! No `Display`, no `Serialize`, no `Clone` unless needed. See CLAUDE.md "Hard safety rules".

use std::fmt;

use zeroize::{Zeroize, ZeroizeOnDrop};

/// 32 secret bytes (device identifier, device master key, session key, X25519 private key).
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Secret32([u8; 32]);

impl Secret32 {
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Fill the secret in place (no un-zeroized temporary), e.g. from a hash or an RNG.
    pub fn from_fn(fill: impl FnOnce(&mut [u8; 32])) -> Self {
        let mut s = Self([0u8; 32]);
        fill(&mut s.0);
        s
    }

    /// Fresh random bytes, filled in place.
    pub fn random(rng: &mut impl crate::entropy::Entropy) -> Self {
        Self::from_fn(|b| rng.fill(b))
    }

    /// Constant-time comparison with borrowed bytes.
    pub fn eq_bytes(&self, other: &[u8; 32]) -> bool {
        use subtle::ConstantTimeEq;
        self.0.ct_eq(other).into()
    }

    /// Copy from a borrowed buffer without an intermediate un-zeroized array.
    pub fn copy_from(bytes: &[u8; 32]) -> Self {
        let mut s = Self([0u8; 32]);
        s.0.copy_from_slice(bytes);
        s
    }

    /// Borrow the secret bytes. Callers must not copy them into non-zeroizing storage,
    /// log them, or send them anywhere.
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for Secret32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret32(<redacted>)")
    }
}

impl PartialEq for Secret32 {
    fn eq(&self, other: &Self) -> bool {
        use subtle::ConstantTimeEq;
        self.0.ct_eq(&other.0).into()
    }
}
impl Eq for Secret32 {}
