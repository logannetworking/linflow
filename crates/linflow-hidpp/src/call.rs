// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Typed HID++ calls and the allow-list.
//!
//! SAFETY RULE (spec §7.0): feature 0x0021 function 2 (RegenerateIdentifier) must never be sent.
//! It irreversibly breaks every Flow pairing of the device. This module is the only way to build
//! a request: [`Call`] is a closed enum with no variant that can express it, and
//! [`check_allowed`] rejects anything outside the list below *before* any bytes are produced.
//! There is deliberately no "send raw report" API in this crate.

use thiserror::Error;

pub const FEATURE_ROOT: u16 = 0x0000;
pub const FEATURE_FIRMWARE_INFO: u16 = 0x0003;
/// Device name and type (public HID++ 2.0 docs; spec §7.7.1 client guidance).
pub const FEATURE_DEVICE_NAME: u16 = 0x0005;
pub const FEATURE_CRYPTO_IDENTIFIER: u16 = 0x0021;
pub const FEATURE_CHANGE_HOST: u16 = 0x1814;
pub const FEATURE_HOSTS_INFO: u16 = 0x1815;

/// The only `(feature, functions)` pairs this crate may ever send (spec §7.8).
const ALLOW_LIST: &[(u16, &[u8])] = &[
    (FEATURE_ROOT, &[0, 1]),              // GetFeature, GetProtocolVersion (ping)
    (FEATURE_FIRMWARE_INFO, &[0]),        // GetEntityCount / device info
    (FEATURE_DEVICE_NAME, &[0, 1, 2]),    // name length, name chars, device type (read-only)
    (FEATURE_CRYPTO_IDENTIFIER, &[0, 1]), // read halves. NEVER 2 (§7.0).
    (FEATURE_CHANGE_HOST, &[0, 1]),       // GetHostInfo, SetCurrentHost
    (FEATURE_HOSTS_INFO, &[0, 1, 3, 4, 7, 8]),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("HID++ call feature {feature:#06x} fn {function} is not on the allow-list")]
pub struct Forbidden {
    pub feature: u16,
    pub function: u8,
}

/// Allow-list check. Runs on the feature *id*, before index lookup and before the transport.
pub fn check_allowed(feature: u16, function: u8) -> Result<(), Forbidden> {
    if feature == FEATURE_CRYPTO_IDENTIFIER && function >= 2 {
        // Belt and braces: an explicit refusal independent of the table below.
        return Err(Forbidden { feature, function });
    }
    let ok = ALLOW_LIST
        .iter()
        .any(|(f, fns)| *f == feature && fns.contains(&function));
    if ok {
        Ok(())
    } else {
        Err(Forbidden { feature, function })
    }
}

/// Every request this crate can make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    /// 0x0000 fn 0: feature id → index.
    RootGetFeature { feature: u16 },
    /// 0x0000 fn 1: protocol version (used as a ping).
    RootPing,
    /// 0x0003 fn 0.
    FirmwareInfo,
    /// 0x0005 fn 0: name length.
    DeviceNameCount,
    /// 0x0005 fn 1: name bytes from `offset`.
    DeviceNameChunk { offset: u8 },
    /// 0x0005 fn 2: device type (0 = keyboard, 3 = mouse; spec §7.7.1 [CONFIRMED: live]).
    DeviceType,
    /// 0x0021 fn 0 (first half) or fn 1 (second half).
    CryptoIdentifierRead { second_half: bool },
    /// 0x1814 fn 0.
    ChangeHostGetInfo,
    /// 0x1814 fn 1: fire-and-forget.
    ChangeHostSetCurrent { host_index: u8 },
    /// 0x1815 fn 0.
    HostsGetFeatureInfos,
    /// 0x1815 fn 1.
    HostsGetHostInfo { host_index: u8 },
    /// 0x1815 fn 3.
    HostsGetFriendlyName { host_index: u8, offset: u8 },
    /// 0x1815 fn 4. `chunk` ≤ 14 bytes.
    HostsSetFriendlyName {
        host_index: u8,
        offset: u8,
        chunk: Vec<u8>,
    },
    /// 0x1815 fn 7.
    HostsGetOsVersion { host_index: u8 },
    /// 0x1815 fn 8.
    HostsSetOsVersion { record: [u8; 7] },
}

impl Call {
    /// `(feature id, function, params)`.
    pub fn parts(&self) -> (u16, u8, Vec<u8>) {
        match self {
            Self::RootGetFeature { feature } => (FEATURE_ROOT, 0, feature.to_be_bytes().to_vec()),
            Self::RootPing => (FEATURE_ROOT, 1, vec![]),
            Self::FirmwareInfo => (FEATURE_FIRMWARE_INFO, 0, vec![]),
            Self::DeviceNameCount => (FEATURE_DEVICE_NAME, 0, vec![]),
            Self::DeviceNameChunk { offset } => (FEATURE_DEVICE_NAME, 1, vec![*offset]),
            Self::DeviceType => (FEATURE_DEVICE_NAME, 2, vec![]),
            Self::CryptoIdentifierRead { second_half } => {
                (FEATURE_CRYPTO_IDENTIFIER, u8::from(*second_half), vec![])
            }
            Self::ChangeHostGetInfo => (FEATURE_CHANGE_HOST, 0, vec![]),
            Self::ChangeHostSetCurrent { host_index } => {
                (FEATURE_CHANGE_HOST, 1, vec![*host_index])
            }
            Self::HostsGetFeatureInfos => (FEATURE_HOSTS_INFO, 0, vec![]),
            Self::HostsGetHostInfo { host_index } => (FEATURE_HOSTS_INFO, 1, vec![*host_index]),
            Self::HostsGetFriendlyName { host_index, offset } => {
                (FEATURE_HOSTS_INFO, 3, vec![*host_index, *offset])
            }
            Self::HostsSetFriendlyName {
                host_index,
                offset,
                chunk,
            } => {
                // Always a long report, zero-padded (spec §7.6.2 vector).
                let mut p = vec![*host_index, *offset];
                p.extend(chunk.iter().take(14));
                p.resize(16, 0);
                (FEATURE_HOSTS_INFO, 4, p)
            }
            Self::HostsGetOsVersion { host_index } => (FEATURE_HOSTS_INFO, 7, vec![*host_index]),
            Self::HostsSetOsVersion { record } => {
                let mut p = record.to_vec();
                p.resize(16, 0);
                (FEATURE_HOSTS_INFO, 8, p)
            }
        }
    }

    /// Whether the device is expected to answer (0x1814 fn 1 usually does not, §7.5.2).
    pub fn expects_reply(&self) -> bool {
        !matches!(self, Self::ChangeHostSetCurrent { .. })
    }
}

/// Build the request bytes for `call` at `feature_index`. The allow-list is enforced here.
pub fn build_request(
    call: &Call,
    device_index: u8,
    feature_index: u8,
) -> Result<Vec<u8>, Forbidden> {
    let (feature, function, params) = call.parts();
    check_allowed(feature, function)?;
    crate::report::encode_request(device_index, feature_index, function, &params)
        .ok_or(Forbidden { feature, function })
}
