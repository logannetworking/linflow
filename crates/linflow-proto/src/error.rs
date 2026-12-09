// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Error types. None of them carry key material or plaintext.

use thiserror::Error;

/// Malformed wire data. The receiver drops the enclosing message (or, on a TCP session,
/// closes: spec §3.6).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecodeError {
    #[error("truncated")]
    Truncated,
    #[error("length runs past the end of the enclosing data")]
    LengthOverrun,
    #[error("{0} trailing bytes")]
    TrailingBytes(usize),
    #[error("invalid UTF-8 in string")]
    InvalidUtf8,
    #[error("bad magic (not FARS)")]
    BadMagic,
    #[error("type name too long")]
    TypeNameTooLong,
    #[error("unexpected message type {found:?} v{version}")]
    UnexpectedType { found: String, version: u16 },
    #[error("invalid: {0}")]
    Invalid(&'static str),
}

/// Frame-level failure (spec §2.3). On UDP: drop the datagram. On TCP: close the connection.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FrameError {
    #[error("frame truncated")]
    Truncated,
    #[error("frame length {0} exceeds the 65536-byte limit")]
    TooLarge(u32),
    #[error("frame header inconsistent: {0}")]
    BadHeader(&'static str),
    #[error("datagram length does not match frame_length")]
    LengthMismatch,
    #[error("unknown key_id")]
    UnknownKey,
    #[error("authentication failed")]
    AuthFailed,
    #[error("bad plaintext: {0}")]
    BadPlaintext(&'static str),
    #[error("session header missing on a session-key frame")]
    MissingSessionHeader,
    #[error("session header present on a device-key frame")]
    UnexpectedSessionHeader,
    #[error("wrong session guid")]
    WrongGuid,
    #[error("wrong sequence number")]
    WrongSequence,
}

/// Handshake failure (spec §3.3, §3.6): close without sending Promote.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HandshakeError {
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error("ServerHello check failed: {0}")]
    Check(&'static str),
    #[error("ClientHello or Promote rejected: {0}")]
    Rejected(&'static str),
    #[error("X25519 result is all zero")]
    ZeroSharedSecret,
}
