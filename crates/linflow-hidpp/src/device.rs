// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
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
    #[error("reply is for another request (echoed slot/offset differ)")]
    WrongEcho,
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

    /// The cached index of `feature`, if looked up already (diagnostics; not secret).
    pub fn cached_feature_index(&self, feature: u16) -> Option<u8> {
        self.features.get(&feature).copied()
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
        let r = self.raw_call(c, idx);
        if matches!(r, Err(HidppError::Device(_))) {
            // The cached index may be stale: look it up again next time (review L2).
            self.features.remove(&feature);
        }
        r
    }

    fn raw_call(&mut self, c: &Call, feature_index: u8) -> Result<Vec<u8>, HidppError> {
        let (feature, function, _) = c.parts();
        // §7.0 hardening (review 2026-12-08 L2): the allow-list checks feature *ids*, but the
        // wire carries the cached *index*. Never let another feature's call land on the index
        // cached for 0x0021, whatever the cache says.
        if feature != call::FEATURE_CRYPTO_IDENTIFIER
            && feature_index != 0
            && self.features.get(&call::FEATURE_CRYPTO_IDENTIFIER) == Some(&feature_index)
        {
            return Err(call::Forbidden { feature, function }.into());
        }
        let req = call::build_request(c, self.device_index, feature_index)?;
        // Replies carry no request id: drop anything still queued so a late reply to an
        // earlier (timed-out) call is never taken for this one (local policy, §7.1).
        self.transport.drain(CrateOnly::new())?;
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

    /// 0x1814 fn 1, fire-and-forget (spec §7.5.2). With the feature index cached (see
    /// [`Device::prepare_switch`]) the hot path is a single write; if the cache was cleared
    /// meanwhile, the index is looked up first.
    pub fn set_current_host(&mut self, host_index: u8) -> Result<(), HidppError> {
        let idx = self.feature_index(call::FEATURE_CHANGE_HOST)?;
        self.raw_call(&Call::ChangeHostSetCurrent { host_index }, idx)
            .map(|_| ())
    }

    /// Resolve the 0x1814 index ahead of the hot path.
    pub fn prepare_switch(&mut self) -> Result<(), HidppError> {
        self.feature_index(call::FEATURE_CHANGE_HOST).map(|_| ())
    }

    /// Read our slot's friendly name (spec §7.6.2).
    pub fn host_name(&mut self, host_index: u8) -> Result<(String, u8), HidppError> {
        let (mut name, max) = self.host_name_raw(host_index)?;
        // Tolerant read: a NUL-padded name (see `set_host_name`) ends at its first NUL.
        if let Some(end) = name.iter().position(|b| *b == 0) {
            name.truncate(end);
        }
        Ok((String::from_utf8_lossy(&name).into_owned(), max))
    }

    /// The slot's name bytes exactly as stored (`name_len` of them), and `name_max_len`.
    fn host_name_raw(&mut self, host_index: u8) -> Result<(Vec<u8>, u8), HidppError> {
        let info = self.call(&Call::HostsGetHostInfo { host_index })?;
        if info.first() != Some(&host_index) {
            return Err(HidppError::WrongEcho); // §7.6.2: payload starts with host_index
        }
        let len = usize::from(*info.get(4).ok_or(HidppError::ShortReply)?);
        let max = *info.get(5).ok_or(HidppError::ShortReply)?;
        let mut name = Vec::with_capacity(len);
        while name.len() < len {
            let offset = u8::try_from(name.len()).map_err(|_| HidppError::ShortReply)?;
            let p = self.call(&Call::HostsGetFriendlyName { host_index, offset })?;
            // §7.6.2: the reply echoes host_index and byte_offset.
            if p.first() != Some(&host_index) || p.get(1) != Some(&offset) {
                return Err(HidppError::WrongEcho);
            }
            let chunk = p.get(2..16).ok_or(HidppError::ShortReply)?;
            let take = (len - name.len()).min(14);
            name.extend_from_slice(&chunk[..take]);
        }
        Ok((name, max))
    }

    /// `(paired, bus_type)` of every Easy-Switch slot (0x1815 fn 0, 1; spec §7.6.2).
    pub fn host_buses(&mut self) -> Result<Vec<(bool, u8)>, HidppError> {
        let feat = self.call(&Call::HostsGetFeatureInfos)?;
        let nb = *feat.get(2).ok_or(HidppError::ShortReply)?;
        let mut out = Vec::with_capacity(usize::from(nb));
        for host_index in 0..nb {
            let info = self.call(&Call::HostsGetHostInfo { host_index })?;
            if info.first() != Some(&host_index) {
                return Err(HidppError::WrongEcho);
            }
            let paired = info.get(1).is_some_and(|s| *s != 0);
            out.push((paired, info.get(2).copied().unwrap_or(0)));
        }
        Ok(out)
    }

    /// 0x0005 fn 2: device type (public HID++ 2.0 docs; spec §7.7.1: 0 = keyboard).
    pub fn device_kind(&mut self) -> Result<u8, HidppError> {
        let p = self.call(&Call::DeviceType)?;
        p.first().copied().ok_or(HidppError::ShortReply)
    }

    /// 0x0005 fn 0 + fn 1: the device's marketing name (public HID++ 2.0 docs). Capped at
    /// 64 bytes; non-UTF-8 bytes are replaced.
    pub fn device_name(&mut self) -> Result<String, HidppError> {
        const MAX: usize = 64;
        let p = self.call(&Call::DeviceNameCount)?;
        let len = usize::from(*p.first().ok_or(HidppError::ShortReply)?).min(MAX);
        let mut name = Vec::with_capacity(len);
        while name.len() < len {
            let offset = u8::try_from(name.len()).map_err(|_| HidppError::ShortReply)?;
            let chunk = self.call(&Call::DeviceNameChunk { offset })?;
            if chunk.is_empty() {
                return Err(HidppError::ShortReply);
            }
            let take = (len - name.len()).min(chunk.len());
            name.extend_from_slice(&chunk[..take]);
        }
        if let Some(end) = name.iter().position(|b| *b == 0) {
            name.truncate(end);
        }
        Ok(String::from_utf8_lossy(&name).trim().to_owned())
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
            if info.first() != Some(&host_index) {
                return Err(HidppError::WrongEcho);
            }
            let paired = info.get(1).is_some_and(|s| *s != 0);
            let bus_type = info.get(2).copied().unwrap_or(0);
            let name = self.host_name(host_index).map(|(n, _)| n)?;
            let os = self
                .call(&Call::HostsGetOsVersion { host_index })
                .ok()
                .and_then(|p| HostOs::from_record(&p, host_index));
            out.push(SlotLabel {
                host_index,
                paired,
                bus_type,
                name,
                os,
            });
        }
        Ok(out)
    }

    /// Write this host's name to its own slot (0x1815 fn 4, spec §7.6.2 [CONFIRMED]), only if
    /// the device allows it (fn 0 caps bit 1) and the name differs. Idempotent.
    ///
    /// A name shorter than the stored one is §7.6.2 [OPEN]: with [`ShorterName::Skip`] (the
    /// spec's recommendation) it is not written. With [`ShorterName::Write`] the new bytes are
    /// written and the raw stored name read back. (A long report always carries 14 chunk
    /// bytes, so a short final chunk already ends in NULs on the wire.) If the raw read-back is
    /// not exactly the new name, the rest of the old length is overwritten with NULs and read
    /// again. The outcome carries the raw read-backs for the maintainer's log.
    pub fn set_host_name(
        &mut self,
        name: &str,
        shorter: ShorterName,
    ) -> Result<NameWrite, HidppError> {
        let feat = self.call(&Call::HostsGetFeatureInfos)?;
        let caps = *feat.first().ok_or(HidppError::ShortReply)?;
        let current = *feat.get(3).ok_or(HidppError::ShortReply)?;
        if caps & 0x02 == 0 {
            return Ok(NameWrite::NotWritable);
        }
        let (old, max) = self.host_name(current)?;
        let mut new = name.as_bytes().to_vec();
        new.truncate(usize::from(max));
        if new == old.as_bytes() {
            return Ok(NameWrite::Unchanged);
        }
        let is_shorter = new.len() < old.len();
        if is_shorter && shorter == ShorterName::Skip {
            return Ok(NameWrite::SkippedShorter);
        }
        self.write_name_chunks(current, &new)?;
        if !is_shorter {
            return Ok(NameWrite::Written);
        }
        let (plain, _) = self.host_name_raw(current)?;
        if plain == new {
            return Ok(NameWrite::Written);
        }
        let mut padded = new.clone();
        padded.resize(old.len(), 0);
        self.write_name_chunks(current, &padded)?;
        let (after, _) = self.host_name_raw(current)?;
        let ends_at_nul = after.get(new.len()).is_none_or(|b| *b == 0);
        let escape = |b: &[u8]| b.escape_ascii().to_string();
        if after.starts_with(&new) && ends_at_nul {
            Ok(NameWrite::WrittenPadded {
                plain_read_back: escape(&plain),
                padded_read_back: escape(&after),
            })
        } else {
            Ok(NameWrite::NotApplied {
                plain_read_back: escape(&plain),
                padded_read_back: escape(&after),
            })
        }
    }

    fn write_name_chunks(&mut self, host_index: u8, bytes: &[u8]) -> Result<(), HidppError> {
        for (i, chunk) in bytes.chunks(14).enumerate() {
            let offset = u8::try_from(i * 14).map_err(|_| HidppError::ShortReply)?;
            let reply = self.call(&Call::HostsSetFriendlyName {
                host_index,
                offset,
                chunk: chunk.to_vec(),
            })?;
            if reply.is_empty() {
                return Err(HidppError::ShortReply);
            }
        }
        Ok(())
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

/// What to do with a host name shorter than the stored one (spec §7.6.2 [OPEN]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShorterName {
    /// Leave the stored name (the spec's recommendation until tested).
    #[default]
    Skip,
    /// Write it, verify by reading back, fall back to NUL padding.
    Write,
}

/// Outcome of [`Device::set_host_name`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameWrite {
    /// The device does not allow renaming (fn 0 caps bit 1 clear).
    NotWritable,
    /// Already set.
    Unchanged,
    /// Shorter than the stored name and [`ShorterName::Skip`].
    SkippedShorter,
    /// Written and (for a shorter name) read back exactly, length included.
    Written,
    /// A shorter write did not read back exactly (`plain_read_back`, raw, escaped); after
    /// NUL-padding to the old length the name reads correctly up to its first NUL.
    WrittenPadded {
        plain_read_back: String,
        padded_read_back: String,
    },
    /// Neither form read back as the new name.
    NotApplied {
        plain_read_back: String,
        padded_read_back: String,
    },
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
    /// fn 1 `bus_type` (spec §7.6.2: 2 = USB cable, other non-zero = wireless).
    pub bus_type: u8,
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
