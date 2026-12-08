// SPDX-License-Identifier: GPL-3.0-or-later
//! One HID++ 2.0 device (behind a receiver slot or direct) and the calls Flow needs (spec ch. 7).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use thiserror::Error;

use crate::call::{self, Call, FEATURE_ROOT, Forbidden};
use crate::report::{Inbound, SOFTWARE_ID, parse_inbound};
use crate::transport::{CrateOnly, MockTransport, Transport};

/// Default request timeout: short, so dead handles never stall switching (§7.1.2).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(400);

#[derive(Debug, Error)]
pub enum HidppError {
    #[error(transparent)]
    Forbidden(#[from] Forbidden),
    #[error("I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("timeout (device off-channel or not answering)")]
    Timeout,
    #[error("device error {0:#04x}")]
    Device(u8),
    #[error("receiver: no device in slot (HID++ 1.0 error {0:#04x})")]
    NoDevice(u8),
    #[error("feature {0:#06x} not supported by device")]
    Unsupported(u16),
    #[error("short reply")]
    ShortReply,
}

/// 0x0003 fn 0 values needed for the device key (spec §7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareInfo {
    pub unit_id: u32,
    pub transport: u16,
    /// Model-id words, in order of the transport bits (bytes 7..13).
    pub model_ids: [u16; 3],
}

impl FirmwareInfo {
    pub fn parse(p: &[u8]) -> Result<Self, HidppError> {
        let b = |i: usize| p.get(i).copied().ok_or(HidppError::ShortReply);
        Ok(Self {
            unit_id: u32::from_be_bytes([b(1)?, b(2)?, b(3)?, b(4)?]),
            transport: u16::from_be_bytes([b(5)?, b(6)?]),
            model_ids: [
                u16::from_be_bytes([b(7)?, b(8)?]),
                u16::from_be_bytes([b(9)?, b(10)?]),
                u16::from_be_bytes([b(11)?, b(12)?]),
            ],
        })
    }

    /// `wpid` per spec §7.3: the first model-id word. (Multi-transport devices are [OPEN];
    /// callers may try the other words and verify against a discovery key_id.)
    pub fn wpid(&self) -> u16 {
        self.model_ids[0]
    }
}

/// 0x1814 fn 0 (spec §7.5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostInfo {
    pub nb_hosts: u8,
    pub current_host: u8,
    pub flags: u8,
}

pub struct Device<T: Transport> {
    transport: T,
    device_index: u8,
    features: HashMap<u16, u8>,
    timeout: Duration,
}

impl<T: Transport> std::fmt::Debug for Device<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device")
            .field("device_index", &self.device_index)
            .field("features", &self.features)
            .finish_non_exhaustive()
    }
}

impl Device<MockTransport> {
    /// Reports written so far (tests only; real transports expose nothing).
    pub fn mock_written(&self) -> &[Vec<u8>] {
        &self.transport.written
    }
}

impl<T: Transport> Device<T> {
    pub fn new(transport: T, device_index: u8) -> Self {
        Self {
            transport,
            device_index,
            features: HashMap::new(),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    pub fn device_index(&self) -> u8 {
        self.device_index
    }

    pub fn set_timeout(&mut self, t: Duration) {
        self.timeout = t;
    }

    /// Forget cached feature indices (after the device reconnects, §7.2).
    pub fn clear_feature_cache(&mut self) {
        self.features.clear();
    }

    /// Feature id → index, cached (spec §7.2).
    pub fn feature_index(&mut self, feature: u16) -> Result<u8, HidppError> {
        if feature == FEATURE_ROOT {
            return Ok(0);
        }
        if let Some(i) = self.features.get(&feature) {
            return Ok(*i);
        }
        let p = self.raw_call(&Call::RootGetFeature { feature }, 0)?;
        let idx = *p.first().ok_or(HidppError::ShortReply)?;
        if idx == 0 {
            return Err(HidppError::Unsupported(feature));
        }
        self.features.insert(feature, idx);
        Ok(idx)
    }

    /// Whether the device lists a feature.
    pub fn has_feature(&mut self, feature: u16) -> Result<bool, HidppError> {
        match self.feature_index(feature) {
            Ok(_) => Ok(true),
            Err(HidppError::Unsupported(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Execute a typed call; returns the reply payload (empty for fire-and-forget calls).
    pub fn call(&mut self, c: &Call) -> Result<Vec<u8>, HidppError> {
        let (feature, function, _) = c.parts();
        // Allow-list first, before even an index lookup touches the device.
        call::check_allowed(feature, function)?;
        let idx = self.feature_index(feature)?;
        self.raw_call(c, idx)
    }

    fn raw_call(&mut self, c: &Call, feature_index: u8) -> Result<Vec<u8>, HidppError> {
        let (_, function, _) = c.parts();
        let req = call::build_request(c, self.device_index, feature_index)?;
        self.transport.write_report(CrateOnly::new(), &req)?;
        if !c.expects_reply() {
            return Ok(Vec::new());
        }
        let function_sw = (function << 4) | SOFTWARE_ID;
        let deadline = Instant::now() + self.timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(buf) = self.transport.read_report(CrateOnly::new(), left)? else {
                return Err(HidppError::Timeout);
            };
            let buf = zeroize::Zeroizing::new(buf);
            match parse_inbound(&buf) {
                Some(Inbound::Reply {
                    device_index,
                    feature_index: fi,
                    function_sw: fs,
                    payload,
                }) if device_index == self.device_index
                    && fi == feature_index
                    && fs == function_sw =>
                {
                    return Ok(payload.to_vec());
                }
                Some(Inbound::Error20 {
                    device_index,
                    feature_index: fi,
                    function_sw: fs,
                    code,
                }) if device_index == self.device_index
                    && fi == feature_index
                    && fs == function_sw =>
                {
                    return Err(HidppError::Device(code));
                }
                Some(Inbound::Error10 { device_index, code })
                    if device_index == self.device_index =>
                {
                    return Err(HidppError::NoDevice(code));
                }
                _ => {} // notification or someone else's reply: skip
            }
            if Instant::now() >= deadline {
                return Err(HidppError::Timeout);
            }
        }
    }

    // ------------------------------------------------------------ typed helpers

    pub fn ping(&mut self) -> Result<(), HidppError> {
        self.raw_call(&Call::RootPing, 0).map(|_| ())
    }

    /// 0x0003 fn 0 (spec §7.3).
    pub fn firmware_info(&mut self) -> Result<FirmwareInfo, HidppError> {
        FirmwareInfo::parse(&self.call(&Call::FirmwareInfo)?)
    }

    /// 0x0021 fn 0 + fn 1 (spec §7.4). Returns the 32-byte secret identifier.
    pub fn crypto_identifier(&mut self) -> Result<zeroize::Zeroizing<[u8; 32]>, HidppError> {
        let mut out = zeroize::Zeroizing::new([0u8; 32]);
        let a =
            zeroize::Zeroizing::new(self.call(&Call::CryptoIdentifierRead { second_half: false })?);
        let b =
            zeroize::Zeroizing::new(self.call(&Call::CryptoIdentifierRead { second_half: true })?);
        out[..16].copy_from_slice(a.get(..16).ok_or(HidppError::ShortReply)?);
        out[16..].copy_from_slice(b.get(..16).ok_or(HidppError::ShortReply)?);
        Ok(out)
    }

    /// 0x1814 fn 0 (spec §7.5.1). Success means the device is on this host right now.
    pub fn host_info(&mut self) -> Result<HostInfo, HidppError> {
        let p = self.call(&Call::ChangeHostGetInfo)?;
        Ok(HostInfo {
            nb_hosts: *p.first().ok_or(HidppError::ShortReply)?,
            current_host: *p.get(1).ok_or(HidppError::ShortReply)?,
            flags: p.get(2).copied().unwrap_or(0),
        })
    }

    /// 0x1814 fn 1, fire-and-forget (spec §7.5.2). Requires a cached feature index so the hot
    /// path is a single write; call [`Device::prepare_switch`] ahead of time.
    pub fn set_current_host(&mut self, host_index: u8) -> Result<(), HidppError> {
        let idx = *self
            .features
            .get(&call::FEATURE_CHANGE_HOST)
            .ok_or(HidppError::Unsupported(call::FEATURE_CHANGE_HOST))?;
        self.raw_call(&Call::ChangeHostSetCurrent { host_index }, idx)
            .map(|_| ())
    }

    /// Resolve the 0x1814 index ahead of the hot path.
    pub fn prepare_switch(&mut self) -> Result<(), HidppError> {
        self.feature_index(call::FEATURE_CHANGE_HOST).map(|_| ())
    }

    /// Read our slot's friendly name (spec §7.6.2).
    pub fn host_name(&mut self, host_index: u8) -> Result<(String, u8), HidppError> {
        let info = self.call(&Call::HostsGetHostInfo { host_index })?;
        let len = usize::from(*info.get(4).ok_or(HidppError::ShortReply)?);
        let max = *info.get(5).ok_or(HidppError::ShortReply)?;
        let mut name = Vec::with_capacity(len);
        while name.len() < len {
            let offset = u8::try_from(name.len()).map_err(|_| HidppError::ShortReply)?;
            let p = self.call(&Call::HostsGetFriendlyName { host_index, offset })?;
            let chunk = p.get(2..16).ok_or(HidppError::ShortReply)?;
            let take = (len - name.len()).min(14);
            name.extend_from_slice(&chunk[..take]);
        }
        Ok((String::from_utf8_lossy(&name).into_owned(), max))
    }

    /// Name and OS record of every Easy-Switch slot (0x1815 fn 0, 1, 3, 7; spec §7.6.2,
    /// §7.6.3). Read-only. A slot whose OS record cannot be read keeps `os: None`
    /// (the fn 7 layout is [INFERRED]).
    pub fn host_slots(&mut self) -> Result<Vec<SlotLabel>, HidppError> {
        let feat = self.call(&Call::HostsGetFeatureInfos)?;
        let nb = *feat.get(2).ok_or(HidppError::ShortReply)?;
        let mut out = Vec::with_capacity(usize::from(nb));
        for host_index in 0..nb {
            let info = self.call(&Call::HostsGetHostInfo { host_index })?;
            let paired = info.get(1).is_some_and(|s| *s != 0);
            let name = self.host_name(host_index).map(|(n, _)| n)?;
            let os = self
                .call(&Call::HostsGetOsVersion { host_index })
                .ok()
                .and_then(|p| HostOs::from_record(&p, host_index));
            out.push(SlotLabel {
                host_index,
                paired,
                name,
                os,
            });
        }
        Ok(out)
    }

    /// Write our own slot's name, idempotently and only if not shorter than the stored one
    /// (shortening semantics are [OPEN], §7.6.2).
    pub fn set_host_name(&mut self, name: &str) -> Result<bool, HidppError> {
        let feat = self.call(&Call::HostsGetFeatureInfos)?;
        let caps = *feat.first().ok_or(HidppError::ShortReply)?;
        let current = *feat.get(3).ok_or(HidppError::ShortReply)?;
        if caps & 0x02 == 0 {
            return Ok(false);
        }
        let (old, max) = self.host_name(current)?;
        let mut new = name.as_bytes().to_vec();
        new.truncate(usize::from(max));
        if new == old.as_bytes() || new.len() < old.len() {
            return Ok(false);
        }
        for (i, chunk) in new.chunks(14).enumerate() {
            let offset = u8::try_from(i * 14).map_err(|_| HidppError::ShortReply)?;
            let reply = self.call(&Call::HostsSetFriendlyName {
                host_index: current,
                offset,
                chunk: chunk.to_vec(),
            })?;
            if reply.is_empty() {
                return Err(HidppError::ShortReply);
            }
        }
        Ok(true)
    }

    /// Write this host's OS record to its own slot (0x1815 fn 7 then fn 8, spec §7.6.3
    /// [INFERRED; visible effect OPEN]). Idempotent: reads first and writes only if it differs.
    /// Returns whether it wrote.
    pub fn set_host_os(&mut self, os: HostOs) -> Result<bool, HidppError> {
        let feat = self.call(&Call::HostsGetFeatureInfos)?;
        let current = *feat.get(3).ok_or(HidppError::ShortReply)?;
        let record = os.record(current);
        let old = self.call(&Call::HostsGetOsVersion {
            host_index: current,
        })?;
        if old.get(..7) == Some(&record[..]) {
            return Ok(false);
        }
        self.call(&Call::HostsSetOsVersion { record })?;
        Ok(true)
    }
}

/// OS descriptor for a slot (spec §7.6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostOs {
    /// 1 Windows, 2 Windows Embedded, 3 Linux, 4 ChromeOS, 5 Android, 6 macOS, 0 unknown.
    pub os_type: u8,
    pub major: u8,
    pub minor: u16,
    pub patch: u16,
}

/// What the device stores for one Easy-Switch slot (spec §7.6). Cosmetic, not secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotLabel {
    pub host_index: u8,
    /// fn 1 status byte non-zero (spec §7.6.2).
    pub paired: bool,
    pub name: String,
    pub os: Option<HostOs>,
}

impl HostOs {
    pub const LINUX: u8 = 3;

    /// Parse a fn 7 reply for `host_index` (spec §7.6.3 [INFERRED]). `None` if it is short or
    /// names another slot.
    pub fn from_record(p: &[u8], host_index: u8) -> Option<Self> {
        let r: &[u8; 7] = p.get(..7)?.try_into().ok()?;
        if r[0] != host_index {
            return None;
        }
        Some(Self {
            os_type: r[1],
            major: r[2],
            minor: u16::from_be_bytes([r[3], r[4]]),
            patch: u16::from_be_bytes([r[5], r[6]]),
        })
    }

    /// The 7-byte record for slot `host_index`; minor and patch are big-endian.
    pub fn record(&self, host_index: u8) -> [u8; 7] {
        let [mi0, mi1] = self.minor.to_be_bytes();
        let [pa0, pa1] = self.patch.to_be_bytes();
        [host_index, self.os_type, self.major, mi0, mi1, pa0, pa1]
    }

    /// Linux with the version from a kernel release string such as "6.12.3-arch1-1".
    /// Missing or non-numeric parts become 0.
    pub fn linux_from_release(release: &str) -> Self {
        let mut it = release
            .trim()
            .split(|c: char| !c.is_ascii_digit())
            .map(|p| p.parse::<u32>().unwrap_or(0));
        let mut next = || it.next().unwrap_or(0);
        let major = u8::try_from(next()).unwrap_or(u8::MAX);
        let minor = u16::try_from(next()).unwrap_or(u16::MAX);
        let patch = u16::try_from(next()).unwrap_or(u16::MAX);
        Self {
            os_type: Self::LINUX,
            major,
            minor,
            patch,
        }
    }
}
