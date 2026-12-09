// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Discovery (ch. 4), session transport (ch. 5) and flow-control (ch. 6) packets.
//! `SettingsPacket` lives in [`crate::arrangement`]; handshake packets in [`crate::handshake`].

use crate::device_key::DeviceIdentity;
use crate::encoding::{ENDIANNESS_BIG, Reader, Writer};
use crate::error::DecodeError;
use crate::message::Message;

// ---------------------------------------------------------------- ch. 4 discovery

/// UDP broadcast discovery port. spec §4.1 [CONFIRMED]
pub const PORT_DISCOVERY_BROADCAST: u16 = 59870;
/// UDP unicast discovery port. spec §4.1 [CONFIRMED]
pub const PORT_DISCOVERY_UNICAST: u16 = 59871;
/// TCP session port. spec §3.1 [CONFIRMED]
pub const PORT_SESSION: u16 = 59869;

/// `InitiateDiscoveryPacket` v1. spec §4.3 [CONFIRMED]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitiateDiscovery {
    pub device: DeviceIdentity,
    pub channel: u32,
    /// Meaning [OPEN] (§4.3); 1 is the tested client value.
    pub flag: u8,
}

impl Message for InitiateDiscovery {
    const TYPE_NAME: &'static str = "InitiateDiscoveryPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.u32(self.device.devid)
            .u32(self.device.serial)
            .u32(self.channel)
            .u8(self.flag);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            device: read_device(r)?,
            channel: r.u32()?,
            flag: r.u8()?,
        })
    }
}

/// Body shared by `BeaconPacket` v2 and `PingPacket` v2. spec §4.3 [CONFIRMED]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announce {
    pub device: DeviceIdentity,
    pub channel: u32,
    pub host_id: String,
    pub flag: u8,
    /// Beacon: UDP port the Beacon is addressed to. Ping: TCP session port 59869.
    pub port: u16,
}

impl Announce {
    fn encode(&self, w: &mut Writer) {
        w.u32(self.device.devid)
            .u32(self.device.serial)
            .u32(self.channel)
            .string(&self.host_id)
            .u8(self.flag)
            .u16(self.port);
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            device: read_device(r)?,
            channel: r.u32()?,
            host_id: r.string()?.to_owned(),
            flag: r.u8()?,
            port: r.u16()?,
        })
    }
}

/// `BeaconPacket` v2: answer to InitiateDiscovery. spec §4.3, §4.4
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beacon(pub Announce);

impl Message for Beacon {
    const TYPE_NAME: &'static str = "BeaconPacket";
    const VERSION: u16 = 2;

    fn encode_body(&self, w: &mut Writer) {
        self.0.encode(w);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Announce::decode(r).map(Self)
    }
}

/// `PingPacket` v2: answer to Beacon. spec §4.3, §4.4
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ping(pub Announce);

impl Message for Ping {
    const TYPE_NAME: &'static str = "PingPacket";
    const VERSION: u16 = 2;

    fn encode_body(&self, w: &mut Writer) {
        self.0.encode(w);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Announce::decode(r).map(Self)
    }
}

/// Any discovery datagram payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryPacket {
    Initiate(InitiateDiscovery),
    Beacon(Beacon),
    Ping(Ping),
    /// Unknown `(type_name, version)`: ignored (§4.5 step 2).
    Unknown {
        type_name: String,
        version: u16,
    },
}

impl DiscoveryPacket {
    pub fn decode(payload: &[u8]) -> Result<Self, DecodeError> {
        let env = crate::message::Envelope::parse(payload)?;
        Ok(if env.is::<InitiateDiscovery>() {
            Self::Initiate(env.decode()?)
        } else if env.is::<Beacon>() {
            Self::Beacon(env.decode()?)
        } else if env.is::<Ping>() {
            Self::Ping(env.decode()?)
        } else {
            Self::Unknown {
                type_name: env.type_name.to_owned(),
                version: env.version,
            }
        })
    }

    pub fn device(&self) -> Option<DeviceIdentity> {
        match self {
            Self::Initiate(p) => Some(p.device),
            Self::Beacon(b) => Some(b.0.device),
            Self::Ping(p) => Some(p.0.device),
            Self::Unknown { .. } => None,
        }
    }

    pub fn channel(&self) -> Option<u32> {
        match self {
            Self::Initiate(p) => Some(p.channel),
            Self::Beacon(b) => Some(b.0.channel),
            Self::Ping(p) => Some(p.0.channel),
            Self::Unknown { .. } => None,
        }
    }
}

fn read_device(r: &mut Reader<'_>) -> Result<DeviceIdentity, DecodeError> {
    Ok(DeviceIdentity {
        devid: r.u32()?,
        serial: r.u32()?,
    })
}

// ---------------------------------------------------------------- ch. 5 session packets

/// `HeartbeatPacket` v1. spec §5.2
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heartbeat {
    /// Client form: the only form tested as sent. [CONFIRMED: live interop]
    Client { host_id: String, t0: u64, t1: u64 },
    /// Possible native 16-byte form. Accepted, never sent. [INFERRED]
    Native { t0: u64, t1: u64 },
}

impl Message for Heartbeat {
    const TYPE_NAME: &'static str = "HeartbeatPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        match self {
            Self::Client { host_id, t0, t1 } => {
                w.string(host_id).u64(*t0).u64(*t1);
            }
            Self::Native { t0, t1 } => {
                w.u64(*t0).u64(*t1);
            }
        }
    }

    /// Receiver rule §5.2: exactly 16 bytes, or a String followed by exactly 16 bytes.
    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        if r.remaining() == 16 {
            return Ok(Self::Native {
                t0: r.u64()?,
                t1: r.u64()?,
            });
        }
        let host_id = r.string()?.to_owned();
        if r.remaining() != 16 {
            return Err(DecodeError::Invalid("heartbeat body length"));
        }
        Ok(Self::Client {
            host_id,
            t0: r.u64()?,
            t1: r.u64()?,
        })
    }
}

/// `DeviceDataPacket` v1. `payload` is one device-key inner frame. spec §5.3 [CONFIRMED]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceData {
    pub device: DeviceIdentity,
    /// The SENDER's own Easy-Switch channel. Load-bearing (§5.3.1, §6.5.1).
    pub channel: u32,
    pub chunk_index: u64,
    pub chunk_count: u64,
    pub payload: Vec<u8>,
}

impl DeviceData {
    /// Single-chunk packet; senders never split (§5.3.1).
    pub fn new(device: DeviceIdentity, own_channel: u32, inner_frame: Vec<u8>) -> Self {
        Self {
            device,
            channel: own_channel,
            chunk_index: 1,
            chunk_count: 1,
            payload: inner_frame,
        }
    }

    /// Receivers drop multi-chunk packets without closing (§5.3.1 [INFERRED]; reassembly [OPEN]).
    pub fn is_single_chunk(&self) -> bool {
        self.chunk_index == 1 && self.chunk_count == 1
    }
}

impl Message for DeviceData {
    const TYPE_NAME: &'static str = "DeviceDataPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.u32(self.device.devid)
            .u32(self.device.serial)
            .u32(self.channel)
            .size_t(self.chunk_index)
            .size_t(self.chunk_count)
            .buffer(ENDIANNESS_BIG, &self.payload);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            device: read_device(r)?,
            channel: r.u32()?,
            chunk_index: r.size_t()?,
            chunk_count: r.size_t()?,
            // data[read_offset..write_offset]; slack ignored (§5.3.2 [CONFIRMED])
            payload: r.buffer()?.data.to_vec(),
        })
    }
}

/// `GlobalDataPacket` v1. `payload` is a plain Serializable. spec §5.4 [CONFIRMED]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalData {
    pub host_id: String,
    pub chunk_index: u64,
    pub chunk_count: u64,
    pub payload: Vec<u8>,
}

impl GlobalData {
    pub fn new(host_id: String, inner: Vec<u8>) -> Self {
        Self {
            host_id,
            chunk_index: 1,
            chunk_count: 1,
            payload: inner,
        }
    }

    pub fn is_single_chunk(&self) -> bool {
        self.chunk_index == 1 && self.chunk_count == 1
    }
}

impl Message for GlobalData {
    const TYPE_NAME: &'static str = "GlobalDataPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.string(&self.host_id)
            .size_t(self.chunk_index)
            .size_t(self.chunk_count)
            .buffer(ENDIANNESS_BIG, &self.payload);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            host_id: r.string()?.to_owned(),
            chunk_index: r.size_t()?,
            chunk_count: r.size_t()?,
            payload: r.buffer()?.data.to_vec(),
        })
    }
}

/// Body shared by Client/ServerDeviceConnectPacket v1. spec §5.5 [CONFIRMED]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceConnect {
    pub device: DeviceIdentity,
    pub channel: u32,
    pub host_id: String,
}

impl DeviceConnect {
    fn encode(&self, w: &mut Writer) {
        w.u32(self.device.devid)
            .u32(self.device.serial)
            .u32(self.channel)
            .string(&self.host_id);
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            device: read_device(r)?,
            channel: r.u32()?,
            host_id: r.string()?.to_owned(),
        })
    }
}

/// `ClientDeviceConnectPacket` v1 (initiator → responder, DeviceData-wrapped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientDeviceConnect(pub DeviceConnect);

impl Message for ClientDeviceConnect {
    const TYPE_NAME: &'static str = "ClientDeviceConnectPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        self.0.encode(w);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        DeviceConnect::decode(r).map(Self)
    }
}

/// `ServerDeviceConnectPacket` v1 (responder → initiator, DeviceData-wrapped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerDeviceConnect(pub DeviceConnect);

impl Message for ServerDeviceConnect {
    const TYPE_NAME: &'static str = "ServerDeviceConnectPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        self.0.encode(w);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        DeviceConnect::decode(r).map(Self)
    }
}

/// `ClipboardUpdatePacket` v1 (GlobalData). Parsed, ignored by policy (§5.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardUpdate {
    pub host_id: String,
    pub content_id: String,
    pub mime_types: Vec<String>,
}

impl Message for ClipboardUpdate {
    const TYPE_NAME: &'static str = "ClipboardUpdatePacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.string(&self.host_id)
            .string(&self.content_id)
            .length(self.mime_types.len());
        for m in &self.mime_types {
            w.string(m);
        }
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let host_id = r.string()?.to_owned();
        let content_id = r.string()?.to_owned();
        // Each String needs ≥1 byte, so `length()` bounds the count by remaining bytes.
        let n = r.length()?;
        let mut mime_types = Vec::with_capacity(n);
        for _ in 0..n {
            mime_types.push(r.string()?.to_owned());
        }
        Ok(Self {
            host_id,
            content_id,
            mime_types,
        })
    }
}

// ---------------------------------------------------------------- ch. 6 flow control

/// Edge codes. spec §6.1
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Edge {
    Left = 0,
    Right = 1,
    Top = 2,
    Bottom = 3,
}

impl Edge {
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Left),
            1 => Some(Self::Right),
            2 => Some(Self::Top),
            3 => Some(Self::Bottom),
            _ => None,
        }
    }

    pub fn code(self) -> u32 {
        self as u32
    }

    pub fn complement(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }

    pub const ALL: [Edge; 4] = [Self::Left, Self::Right, Self::Top, Self::Bottom];
}

/// `InitiateFlowPacket` v1. spec §6.3 [CONFIRMED]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InitiateFlow {
    /// Sender's exit edge code; kept raw so unknown codes still get a reply (§6.3).
    pub edge: u32,
    /// Normalized position along the edge, big-endian f32.
    pub position: f32,
}

impl InitiateFlow {
    pub fn new(edge: Edge, position: f32) -> Self {
        Self {
            edge: edge.code(),
            position,
        }
    }

    /// Receiver placement value: clamped to [0,1]; `None` if not finite (§6.3 [INFERRED]).
    pub fn placement(&self) -> Option<f32> {
        self.position
            .is_finite()
            .then(|| self.position.clamp(0.0, 1.0))
    }
}

impl Message for InitiateFlow {
    const TYPE_NAME: &'static str = "InitiateFlowPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.u32(self.edge).f32(self.position);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            edge: r.u32()?,
            position: r.f32()?,
        })
    }
}

/// `SetCurrentHostPacket` v1. spec §6.5.3 [CONFIRMED]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetCurrentHost {
    /// Senders put their own channel. Holders ignore it and use the DeviceData wrapper channel.
    pub host: u32,
}

impl Message for SetCurrentHost {
    const TYPE_NAME: &'static str = "SetCurrentHostPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.u32(self.host);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self { host: r.u32()? })
    }
}

/// `SetOwnerPacket` v1 (GlobalData). Meaning [OPEN]: parsed and ignored (§6.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetOwner {
    pub host_a: String,
    pub flag_a: u8,
    pub host_b: String,
    pub flag_b: u8,
}

impl Message for SetOwner {
    const TYPE_NAME: &'static str = "SetOwnerPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.string(&self.host_a)
            .u8(self.flag_a)
            .string(&self.host_b)
            .u8(self.flag_b);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            host_a: r.string()?.to_owned(),
            flag_a: r.u8()?,
            host_b: r.string()?.to_owned(),
            flag_b: r.u8()?,
        })
    }
}
