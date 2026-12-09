// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! An established session: session-key frames with GUID and strict sequence numbers
//! (spec §2.3, §3.2), plus decoding of session payloads (ch. 5, ch. 6).
//!
//! One `Session` value owns both counters. The daemon keeps it in a single task so sequence
//! numbers are assigned and sent atomically (§2.3).

use crate::arrangement::Arrangement;
use crate::device_key::{DeviceKey, KeyId};
use crate::entropy::Entropy;
use crate::error::{DecodeError, FrameError};
use crate::frame::{self, FrameKey, IV_LEN, SessionHeader};
use crate::message::{Envelope, Message};
use crate::packets::{
    ClientDeviceConnect, ClipboardUpdate, DeviceData, GlobalData, Heartbeat, InitiateFlow,
    ServerDeviceConnect, SetCurrentHost, SetOwner,
};
use crate::secret::Secret32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// TCP dialer.
    Initiator,
    /// TCP listener.
    Responder,
}

#[derive(Debug)]
pub struct Session {
    pub role: Role,
    key_id: KeyId,
    key: Secret32,
    guid: [u8; 16],
    next_send: u64,
    next_recv: u64,
}

impl Session {
    pub fn new(
        role: Role,
        key_id: KeyId,
        key: Secret32,
        guid: [u8; 16],
        first_send: u64,
        first_recv: u64,
    ) -> Self {
        Self {
            role,
            key_id,
            key,
            guid,
            next_send: first_send,
            next_recv: first_recv,
        }
    }

    pub fn key_id(&self) -> KeyId {
        self.key_id
    }

    pub fn guid(&self) -> [u8; 16] {
        self.guid
    }

    fn frame_key(&self) -> FrameKey<'_> {
        FrameKey {
            key_id: self.key_id,
            key: &self.key,
        }
    }

    /// Seal one payload (a full Serializable) with the next outbound sequence number.
    pub fn seal(&mut self, payload: &[u8], rng: &mut impl Entropy) -> Vec<u8> {
        let header = self.take_header();
        frame::seal(&self.frame_key(), Some(header), payload, rng)
    }

    /// Deterministic variant for vector tests.
    pub fn seal_with(&mut self, iv: &[u8; IV_LEN], padding: &[u8], payload: &[u8]) -> Vec<u8> {
        let header = self.take_header();
        frame::seal_with(&self.frame_key(), iv, padding, Some(header), payload)
    }

    fn take_header(&mut self) -> SessionHeader {
        let h = SessionHeader {
            guid: self.guid,
            sequence: self.next_send,
        };
        self.next_send = self.next_send.wrapping_add(1); // modulo 2^64, §2.3
        h
    }

    /// Open one inbound frame. Any error means: close the connection (§3.6).
    pub fn open(&mut self, frame_bytes: &[u8]) -> Result<Vec<u8>, FrameError> {
        let key_id = self.key_id;
        let (_, opened) = frame::open(frame_bytes, |id| (*id == key_id).then_some(&self.key))?;
        let h = opened.session.ok_or(FrameError::MissingSessionHeader)?;
        if h.guid != self.guid {
            return Err(FrameError::WrongGuid);
        }
        if h.sequence != self.next_recv {
            // Gap, repeat or wrong start: treated as replay (§2.3 [CONFIRMED]).
            return Err(FrameError::WrongSequence);
        }
        self.next_recv = self.next_recv.wrapping_add(1);
        Ok(opened.payload)
    }
}

/// Inner packets carried in a DeviceDataPacket (ch. 5 §5.1).
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceInner {
    ClientDeviceConnect(ClientDeviceConnect),
    ServerDeviceConnect(ServerDeviceConnect),
    Settings(Arrangement),
    InitiateFlow(InitiateFlow),
    SetCurrentHost(SetCurrentHost),
    Unknown { type_name: String, version: u16 },
}

/// Inner packets carried in a GlobalDataPacket (ch. 5 §5.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalInner {
    SetOwner(SetOwner),
    ClipboardUpdate(ClipboardUpdate),
    Unknown { type_name: String, version: u16 },
}

/// A decoded session-frame payload.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionPacket {
    Heartbeat(Heartbeat),
    /// `channel` is the sender's own channel from the DeviceData wrapper (load-bearing, §6.5.1).
    Device {
        channel: u32,
        device: crate::device_key::DeviceIdentity,
        inner: DeviceInner,
    },
    Global {
        host_id: String,
        inner: GlobalInner,
    },
    /// Multi-chunk DeviceData/GlobalData: dropped without closing (§5.3.1, §5.4).
    DroppedChunked,
    /// Unknown outer type: skipped (§5.1).
    Unknown {
        type_name: String,
        version: u16,
    },
}

/// Errors decoding a session payload that are not fatal to the session per spec are folded into
/// `Ok(Unknown/Dropped…)`; an `Err` here is a malformed known packet (drop it; the daemon decides
/// whether to close).
#[derive(Debug, thiserror::Error)]
pub enum PayloadError {
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error("inner frame: {0}")]
    InnerFrame(#[from] FrameError),
}

/// Decode a session payload. `device_key` opens DeviceData inner frames (§5.3.2).
pub fn decode_payload(
    payload: &[u8],
    device_key: &DeviceKey,
) -> Result<SessionPacket, PayloadError> {
    let env = Envelope::parse(payload)?;
    if env.is::<Heartbeat>() {
        return Ok(SessionPacket::Heartbeat(env.decode()?));
    }
    if env.is::<DeviceData>() {
        let dd: DeviceData = env.decode()?;
        if !dd.is_single_chunk() {
            return Ok(SessionPacket::DroppedChunked);
        }
        let key = FrameKey {
            key_id: device_key.key_id,
            key: device_key.secret(),
        };
        let inner_payload = frame::open_device_frame(&dd.payload, &key)?;
        let inner_env = Envelope::parse(&inner_payload)?;
        let inner = if inner_env.is::<ClientDeviceConnect>() {
            DeviceInner::ClientDeviceConnect(inner_env.decode()?)
        } else if inner_env.is::<ServerDeviceConnect>() {
            DeviceInner::ServerDeviceConnect(inner_env.decode()?)
        } else if inner_env.is::<Arrangement>() {
            DeviceInner::Settings(inner_env.decode()?)
        } else if inner_env.is::<InitiateFlow>() {
            DeviceInner::InitiateFlow(inner_env.decode()?)
        } else if inner_env.is::<SetCurrentHost>() {
            DeviceInner::SetCurrentHost(inner_env.decode()?)
        } else {
            DeviceInner::Unknown {
                type_name: inner_env.type_name.to_owned(),
                version: inner_env.version,
            }
        };
        return Ok(SessionPacket::Device {
            channel: dd.channel,
            device: dd.device,
            inner,
        });
    }
    if env.is::<GlobalData>() {
        let gd: GlobalData = env.decode()?;
        if !gd.is_single_chunk() {
            return Ok(SessionPacket::DroppedChunked);
        }
        let inner_env = Envelope::parse(&gd.payload)?;
        let inner = if inner_env.is::<SetOwner>() {
            GlobalInner::SetOwner(inner_env.decode()?)
        } else if inner_env.is::<ClipboardUpdate>() {
            GlobalInner::ClipboardUpdate(inner_env.decode()?)
        } else {
            GlobalInner::Unknown {
                type_name: inner_env.type_name.to_owned(),
                version: inner_env.version,
            }
        };
        return Ok(SessionPacket::Global {
            host_id: gd.host_id,
            inner,
        });
    }
    Ok(SessionPacket::Unknown {
        type_name: env.type_name.to_owned(),
        version: env.version,
    })
}

/// Wrap an inner packet for DeviceData: device-key inner frame (no session header) inside a
/// single-chunk DeviceDataPacket whose channel is OUR own channel (§5.3, §6.2). Returns the
/// outer Serializable, ready for [`Session::seal`].
pub fn wrap_device_data<M: Message>(
    inner: &M,
    device_key: &DeviceKey,
    own_channel: u32,
    rng: &mut impl Entropy,
) -> Vec<u8> {
    let key = FrameKey {
        key_id: device_key.key_id,
        key: device_key.secret(),
    };
    let inner_frame = frame::seal(&key, None, &inner.to_bytes(), rng);
    DeviceData::new(device_key.identity, own_channel, inner_frame).to_bytes()
}

/// Deterministic [`wrap_device_data`] for vector tests.
pub fn wrap_device_data_with<M: Message>(
    inner: &M,
    device_key: &DeviceKey,
    own_channel: u32,
    iv: &[u8; IV_LEN],
    padding: &[u8],
) -> Vec<u8> {
    let key = FrameKey {
        key_id: device_key.key_id,
        key: device_key.secret(),
    };
    let inner_frame = frame::seal_with(&key, iv, padding, None, &inner.to_bytes());
    DeviceData::new(device_key.identity, own_channel, inner_frame).to_bytes()
}

/// Wrap a plain inner packet in a GlobalDataPacket (§5.4).
pub fn wrap_global_data<M: Message>(inner: &M, own_host_id: &str) -> Vec<u8> {
    GlobalData::new(own_host_id.to_owned(), inner.to_bytes()).to_bytes()
}

/// Seal a device-key frame without a session header (discovery, Hello, Promote).
pub fn seal_device_frame(
    device_key: &DeviceKey,
    payload: &[u8],
    rng: &mut impl Entropy,
) -> Vec<u8> {
    frame::seal(
        &FrameKey {
            key_id: device_key.key_id,
            key: device_key.secret(),
        },
        None,
        payload,
        rng,
    )
}

/// Deterministic [`seal_device_frame`] for vector tests.
pub fn seal_device_frame_with(
    device_key: &DeviceKey,
    iv: &[u8; IV_LEN],
    padding: &[u8],
    payload: &[u8],
) -> Vec<u8> {
    frame::seal_with(
        &FrameKey {
            key_id: device_key.key_id,
            key: device_key.secret(),
        },
        iv,
        padding,
        None,
        payload,
    )
}

/// Open a device-key frame (no session header allowed).
pub fn open_device_frame(
    device_key: &DeviceKey,
    frame_bytes: &[u8],
) -> Result<Vec<u8>, FrameError> {
    frame::open_device_frame(
        frame_bytes,
        &FrameKey {
            key_id: device_key.key_id,
            key: device_key.secret(),
        },
    )
}
