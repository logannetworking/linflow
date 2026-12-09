// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Serializable envelope (spec §1.5) and the `Message` trait every packet implements.

use crate::encoding::{Reader, Writer};
use crate::error::DecodeError;

/// Envelope magic. spec §1.5 [CONFIRMED]
pub const MAGIC: &[u8; 4] = b"FARS";
/// Receivers drop a message whose type name is longer than this. spec §1.5 [INFERRED]
pub const MAX_TYPE_NAME: usize = 64;

/// One decoded envelope, body not yet interpreted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Envelope<'a> {
    pub type_name: &'a str,
    pub version: u16,
    pub body: &'a [u8],
}

impl<'a> Envelope<'a> {
    /// Read one envelope from `r`, leaving `r` after it.
    pub fn read(r: &mut Reader<'a>) -> Result<Self, DecodeError> {
        if r.bytes(4)? != MAGIC {
            return Err(DecodeError::BadMagic);
        }
        let type_name = r.string()?;
        if type_name.len() > MAX_TYPE_NAME {
            return Err(DecodeError::TypeNameTooLong);
        }
        let version = r.u16()?;
        let body = r.byte_vector()?;
        Ok(Self {
            type_name,
            version,
            body,
        })
    }

    /// Parse `bytes` as exactly one envelope with no trailing bytes.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::new(bytes);
        let env = Self::read(&mut r)?;
        r.finish()?;
        Ok(env)
    }

    pub fn is<M: Message>(&self) -> bool {
        self.type_name == M::TYPE_NAME && self.version == M::VERSION
    }

    /// Decode the body as `M`. The body must parse exactly (§1.5: never partially applied).
    pub fn decode<M: Message>(&self) -> Result<M, DecodeError> {
        if !self.is::<M>() {
            return Err(DecodeError::UnexpectedType {
                found: self.type_name.to_owned(),
                version: self.version,
            });
        }
        let mut r = Reader::new(self.body);
        let m = M::decode_body(&mut r)?;
        r.finish()?;
        Ok(m)
    }
}

/// Write an envelope around an already-encoded body.
pub fn write_envelope(w: &mut Writer, type_name: &str, version: u16, body: &[u8]) {
    w.bytes(MAGIC)
        .string(type_name)
        .u16(version)
        .byte_vector(body);
}

/// A protocol message dispatched on `(TYPE_NAME, VERSION)`.
pub trait Message: Sized {
    const TYPE_NAME: &'static str;
    const VERSION: u16;

    fn encode_body(&self, w: &mut Writer);
    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError>;

    /// Full Serializable: envelope + body.
    fn to_bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        self.write(&mut w);
        w.into_bytes()
    }

    /// Append the full Serializable to `w`.
    fn write(&self, w: &mut Writer) {
        let mut body = Writer::new();
        self.encode_body(&mut body);
        write_envelope(w, Self::TYPE_NAME, Self::VERSION, body.as_bytes());
    }

    /// Parse exactly one Serializable of this type.
    fn from_bytes(bytes: &[u8]) -> Result<Self, DecodeError> {
        Envelope::parse(bytes)?.decode()
    }

    /// Read a nested Serializable of this type from `r`.
    fn read_nested(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Envelope::read(r)?.decode()
    }
}
