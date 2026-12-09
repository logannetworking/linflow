// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Encrypted frames: spec §2.2–§2.4.
//!
//! ```text
//! key_id[32] ‖ u32 frame_length ‖ u16 iv_len=12 ‖ u32 ct_len ‖ u16 tag_len=16 ‖ iv ‖ ct ‖ tag
//! plaintext = u8 random_length ‖ u8 flags ‖ random ‖ [guid[16] ‖ u64 seq] ‖ payload
//! ```

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce, Tag};
use zeroize::Zeroizing;

use crate::device_key::KeyId;
use crate::entropy::Entropy;
use crate::error::FrameError;
use crate::secret::Secret32;

/// Bytes before `frame_length` content: key_id (32) + frame_length (4).
pub const OUTER_HEADER_LEN: usize = 36;
pub const IV_LEN: usize = 12;
pub const TAG_LEN: usize = 16;
/// Receivers reject larger frames. spec §2.3 [INFERRED]
pub const MAX_FRAME_LENGTH: u32 = 65536;
/// Senders pick random padding in 1..=100. spec §2.3 [INFERRED]
pub const MAX_RANDOM_SEND: u8 = 100;

const FLAG_SESSION_HEADER: u8 = 0x01;
const FLAG_DEFLATE: u8 = 0x02;

/// Session header inside the plaintext. spec §2.3 [CONFIRMED]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionHeader {
    pub guid: [u8; 16],
    pub sequence: u64,
}

/// A key a frame can be sealed/opened with.
#[derive(Debug)]
pub struct FrameKey<'a> {
    pub key_id: KeyId,
    pub key: &'a Secret32,
}

/// Decrypted frame contents.
#[derive(Debug, PartialEq, Eq)]
pub struct Opened {
    pub session: Option<SessionHeader>,
    pub payload: Vec<u8>,
}

/// Seal with fresh randomness: random IV, random padding length 1..=100, random padding bytes.
pub fn seal(
    key: &FrameKey<'_>,
    session: Option<SessionHeader>,
    payload: &[u8],
    rng: &mut impl Entropy,
) -> Vec<u8> {
    let iv: [u8; IV_LEN] = rng.array();
    let pad_len = rng.range_1_to(MAX_RANDOM_SEND);
    let mut padding = vec![0u8; usize::from(pad_len)];
    rng.fill(&mut padding);
    seal_with(key, &iv, &padding, session, payload)
}

/// Deterministic seal for tests and vector reproduction. `padding` must be 0..=255 bytes.
/// IVs must never repeat under one key (spec §2.4); only use fixed IVs in tests.
pub fn seal_with(
    key: &FrameKey<'_>,
    iv: &[u8; IV_LEN],
    padding: &[u8],
    session: Option<SessionHeader>,
    payload: &[u8],
) -> Vec<u8> {
    let pad_len = u8::try_from(padding.len()).unwrap_or(u8::MAX);
    let padding = &padding[..usize::from(pad_len)];
    let flags = if session.is_some() {
        FLAG_SESSION_HEADER
    } else {
        0
    };
    let mut pt = Zeroizing::new(Vec::with_capacity(2 + padding.len() + 24 + payload.len()));
    pt.push(pad_len);
    pt.push(flags);
    pt.extend_from_slice(padding);
    if let Some(h) = session {
        pt.extend_from_slice(&h.guid);
        pt.extend_from_slice(&h.sequence.to_be_bytes());
    }
    pt.extend_from_slice(payload);

    let cipher = Aes256Gcm::new(key.key.expose().into());
    let mut buf: Vec<u8> = pt.to_vec();
    // AES-GCM, no associated data. spec §2.4 [CONFIRMED]
    let tag = match cipher.encrypt_in_place_detached(Nonce::from_slice(iv), b"", &mut buf) {
        Ok(t) => t,
        // Only fails for plaintexts beyond GCM's ~64 GiB limit, impossible here.
        Err(_) => unreachable!("AES-GCM plaintext length limit"),
    };

    let ct_len = buf.len();
    let frame_length = (8 + IV_LEN + ct_len + TAG_LEN) as u32;
    let mut out = Vec::with_capacity(OUTER_HEADER_LEN + frame_length as usize);
    out.extend_from_slice(&key.key_id.0);
    out.extend_from_slice(&frame_length.to_be_bytes());
    out.extend_from_slice(&(IV_LEN as u16).to_be_bytes());
    out.extend_from_slice(&(ct_len as u32).to_be_bytes());
    out.extend_from_slice(&(TAG_LEN as u16).to_be_bytes());
    out.extend_from_slice(iv);
    out.extend_from_slice(&buf);
    out.extend_from_slice(&tag);
    out
}

/// Parsed outer header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub key_id: KeyId,
    pub frame_length: u32,
}

impl FrameHeader {
    /// Total bytes of this frame, header included.
    pub fn total_len(&self) -> usize {
        OUTER_HEADER_LEN + self.frame_length as usize
    }

    /// Parse the first 36 bytes. Returns `Ok(None)` if more bytes are needed (TCP).
    pub fn peek(bytes: &[u8]) -> Result<Option<Self>, FrameError> {
        let Some(hdr) = bytes.get(..OUTER_HEADER_LEN) else {
            return Ok(None);
        };
        let mut key_id = [0u8; 32];
        key_id.copy_from_slice(&hdr[..32]);
        let frame_length = u32::from_be_bytes([hdr[32], hdr[33], hdr[34], hdr[35]]);
        if frame_length > MAX_FRAME_LENGTH {
            return Err(FrameError::TooLarge(frame_length));
        }
        if (frame_length as usize) < 8 + IV_LEN + TAG_LEN {
            return Err(FrameError::BadHeader("frame_length too small"));
        }
        Ok(Some(Self {
            key_id: KeyId(key_id),
            frame_length,
        }))
    }
}

/// Split TCP stream bytes into frames (spec §2.2: reassemble by `frame_length`).
#[derive(Debug, Default)]
pub struct StreamDecoder {
    buf: Vec<u8>,
}

impl StreamDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Next complete frame, if any. An error means the stream is unrecoverable: close it.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let Some(h) = FrameHeader::peek(&self.buf)? else {
            return Ok(None);
        };
        let total = h.total_len();
        if self.buf.len() < total {
            return Ok(None);
        }
        let rest = self.buf.split_off(total);
        Ok(Some(std::mem::replace(&mut self.buf, rest)))
    }
}

/// Open one complete frame (exactly `36 + frame_length` bytes, as a UDP datagram must be).
/// `lookup` maps a key id to a key; unknown ids are dropped (spec §2.3, §4.5).
pub fn open<'k>(
    frame: &[u8],
    lookup: impl FnOnce(&KeyId) -> Option<&'k Secret32>,
) -> Result<(KeyId, Opened), FrameError> {
    let h = FrameHeader::peek(frame)?.ok_or(FrameError::Truncated)?;
    if frame.len() != h.total_len() {
        return Err(FrameError::LengthMismatch);
    }
    let body = &frame[OUTER_HEADER_LEN..];
    let iv_len = u16::from_be_bytes([body[0], body[1]]);
    let ct_len = u32::from_be_bytes([body[2], body[3], body[4], body[5]]);
    let tag_len = u16::from_be_bytes([body[6], body[7]]);
    if usize::from(iv_len) != IV_LEN || usize::from(tag_len) != TAG_LEN {
        return Err(FrameError::BadHeader("iv/tag length"));
    }
    if h.frame_length as u64 != 8 + IV_LEN as u64 + u64::from(ct_len) + TAG_LEN as u64 {
        return Err(FrameError::BadHeader("frame_length != 8+12+ct+16"));
    }
    let key = lookup(&h.key_id).ok_or(FrameError::UnknownKey)?;
    let iv = &body[8..8 + IV_LEN];
    let ct_end = 8 + IV_LEN + ct_len as usize;
    let mut pt = Zeroizing::new(body[8 + IV_LEN..ct_end].to_vec());
    let tag = &body[ct_end..];

    let cipher = Aes256Gcm::new(key.expose().into());
    cipher
        .decrypt_in_place_detached(Nonce::from_slice(iv), b"", &mut pt, Tag::from_slice(tag))
        .map_err(|_| FrameError::AuthFailed)?;

    let opened = parse_plaintext(&pt)?;
    Ok((h.key_id, opened))
}

/// Plaintext receiver rules, spec §2.3 [INFERRED].
fn parse_plaintext(pt: &[u8]) -> Result<Opened, FrameError> {
    let (&pad_len, rest) = pt.split_first().ok_or(FrameError::BadPlaintext("empty"))?;
    let (&flags, rest) = rest
        .split_first()
        .ok_or(FrameError::BadPlaintext("no flags"))?;
    if flags & !FLAG_SESSION_HEADER & !FLAG_DEFLATE != 0 {
        return Err(FrameError::BadPlaintext("reserved flag bits set"));
    }
    if flags & FLAG_DEFLATE != 0 {
        // Deflate never observed: reject until seen in traffic. spec §2.3 [OPEN]
        return Err(FrameError::BadPlaintext("deflate flag set"));
    }
    let rest = rest
        .get(usize::from(pad_len)..)
        .ok_or(FrameError::BadPlaintext("padding overruns plaintext"))?;
    let (session, payload) = if flags & FLAG_SESSION_HEADER != 0 {
        let hdr = rest
            .get(..24)
            .ok_or(FrameError::BadPlaintext("session header truncated"))?;
        let mut guid = [0u8; 16];
        guid.copy_from_slice(&hdr[..16]);
        let mut seq = [0u8; 8];
        seq.copy_from_slice(&hdr[16..24]);
        (
            Some(SessionHeader {
                guid,
                sequence: u64::from_be_bytes(seq),
            }),
            &rest[24..],
        )
    } else {
        (None, rest)
    };
    Ok(Opened {
        session,
        payload: payload.to_vec(),
    })
}

/// Open a device-key frame: must carry no session header (spec §2.3, §4.2, §5.3.2).
pub fn open_device_frame(frame: &[u8], key: &FrameKey<'_>) -> Result<Vec<u8>, FrameError> {
    let (_, opened) = open(frame, |id| (*id == key.key_id).then_some(key.key))?;
    if opened.session.is_some() {
        return Err(FrameError::UnexpectedSessionHeader);
    }
    Ok(opened.payload)
}
