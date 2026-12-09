// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Device identity and device master key derivation. spec §2.1 [CONFIRMED]

use std::fmt;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::encoding::{ENDIANNESS_LITTLE, Writer};
use crate::secret::Secret32;

/// 32-byte key id carried in every frame header (spec §2.3). Not secret.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyId(pub [u8; 32]);

impl fmt::Debug for KeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyId(")?;
        for b in &self.0 {
            write!(f, "{b:02x}")?;
        }
        write!(f, ")")
    }
}

/// The shared input device's identity: `devid` and `serial` (spec §2.1, §7.3). Not secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceIdentity {
    pub devid: u32,
    pub serial: u32,
}

impl DeviceIdentity {
    /// From HID++ 0x0003 fn 0 values (spec §7.3): `devid = transport << 16 | wpid`,
    /// `serial = unit_id`.
    pub fn from_firmware(transport: u16, wpid: u16, unit_id: u32) -> Self {
        Self {
            devid: (u32::from(transport) << 16) | u32::from(wpid),
            serial: unit_id,
        }
    }

    /// `"Master device key for: <devid>:<serial>."` (the trailing "." is required).
    pub fn key_name(&self) -> String {
        format!("Master device key for: {}:{}.", self.devid, self.serial)
    }

    /// `key_id = SHA-256(key_name)`.
    pub fn key_id(&self) -> KeyId {
        KeyId(Sha256::digest(self.key_name().as_bytes()).into())
    }
}

/// The device's 32-byte crypto identifier (HID++ 0x0021 fn 0/1, spec §7.4). A local secret.
#[derive(Debug, PartialEq, Eq)]
pub struct DeviceIdentifier(Secret32);

impl DeviceIdentifier {
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(Secret32::new(bytes))
    }

    /// From a borrowed (e.g. `Zeroizing`) buffer, without an extra plain copy.
    pub fn from_ref(bytes: &[u8; 32]) -> Self {
        Self(Secret32::copy_from(bytes))
    }

    pub fn expose(&self) -> &[u8; 32] {
        self.0.expose()
    }

    /// Non-secret fingerprint for diagnostics: first 8 bytes of SHA-256 over a domain-separated
    /// input, as hex. Cannot be used to derive the key.
    pub fn fingerprint(&self) -> String {
        let mut h = Sha256::new();
        h.update(b"linflow identifier fingerprint v1\0");
        h.update(self.expose());
        let d = h.finalize();
        d.iter().take(8).map(|b| format!("{b:02x}")).collect()
    }
}

/// The device master key plus its key id (spec §2.1). A local secret.
#[derive(Debug)]
pub struct DeviceKey {
    pub identity: DeviceIdentity,
    pub key_id: KeyId,
    key: Secret32,
}

impl DeviceKey {
    /// Derive the master key:
    /// `SHA-256(u32 devid ‖ u32 serial ‖ Buffer(lowercase hex identifier) ‖ Buffer(empty))`,
    /// Buffers with endianness 1 (spec §2.1, §1.4).
    pub fn derive(identity: DeviceIdentity, identifier: &DeviceIdentifier) -> Self {
        let preimage = Self::preimage(identity, identifier);
        // Hash straight into the secret, with no plain copy of the key (review L1).
        let key = Secret32::from_fn(|out| {
            let mut h = Sha256::new();
            h.update(preimage.as_slice());
            h.finalize_into(out.into());
        });
        Self {
            identity,
            key_id: identity.key_id(),
            key,
        }
    }

    fn preimage(identity: DeviceIdentity, identifier: &DeviceIdentifier) -> Zeroizing<Vec<u8>> {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut hex = Zeroizing::new([0u8; 64]);
        for (i, b) in identifier.expose().iter().enumerate() {
            hex[2 * i] = HEX[usize::from(b >> 4)];
            hex[2 * i + 1] = HEX[usize::from(b & 0x0f)];
        }
        let mut w = Writer::new();
        w.u32(identity.devid)
            .u32(identity.serial)
            .buffer(ENDIANNESS_LITTLE, hex.as_slice())
            .buffer(ENDIANNESS_LITTLE, &[]);
        Zeroizing::new(w.into_bytes())
    }

    /// Construct from an already-derived key (tests, or a key held by a secret store).
    pub fn from_parts(identity: DeviceIdentity, key: Secret32) -> Self {
        Self {
            identity,
            key_id: identity.key_id(),
            key,
        }
    }

    pub(crate) fn secret(&self) -> &Secret32 {
        &self.key
    }

    /// Raw key bytes, ONLY for the daemon's local 0600 key cache (CLAUDE.md "Hard safety
    /// rules"). Never log, print or send the result.
    pub fn bytes_for_local_cache(&self) -> &[u8; 32] {
        self.key.expose()
    }

    #[doc(hidden)]
    /// Test hook: the preimage, so the §2.1 vector can be checked. Secret material.
    pub fn debug_preimage_for_tests(
        identity: DeviceIdentity,
        identifier: &DeviceIdentifier,
    ) -> Zeroizing<Vec<u8>> {
        Self::preimage(identity, identifier)
    }

    #[doc(hidden)]
    /// Test hook: compare against a known key without exposing it through `Debug`.
    pub fn key_equals(&self, expected: &[u8; 32]) -> bool {
        self.key.eq_bytes(expected)
    }
}
