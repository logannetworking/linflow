// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Primitive encodings: spec ch. 1. All fixed-width integers are big-endian (§1, [CONFIRMED]).

use crate::error::DecodeError;

/// Bounds-checked reader over a byte slice. Never allocates from an untrusted length before
/// checking it against the bytes available (§1.1 receiver bounds).
#[derive(Debug, Clone)]
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    /// Fail unless every byte was consumed (spec: bodies parse exactly).
    pub fn finish(&self) -> Result<(), DecodeError> {
        if self.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::TrailingBytes(self.remaining()))
        }
    }

    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::Truncated)?;
        let out = self.buf.get(self.pos..end).ok_or(DecodeError::Truncated)?;
        self.pos = end;
        Ok(out)
    }

    pub fn rest(&mut self) -> &'a [u8] {
        let out = self.buf.get(self.pos..).unwrap_or_default();
        self.pos = self.buf.len();
        out
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let s = self.bytes(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(s);
        Ok(out)
    }

    pub fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.array::<1>()?[0])
    }

    pub fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    /// IEEE-754 binary32, big-endian (spec §6.3 [CONFIRMED]).
    pub fn f32(&mut self) -> Result<f32, DecodeError> {
        Ok(f32::from_be_bytes(self.array()?))
    }

    /// SizeT prefix-varint (spec §1.1).
    pub fn size_t(&mut self) -> Result<u64, DecodeError> {
        let first = *self.buf.get(self.pos).ok_or(DecodeError::Truncated)?;
        if first == 0 {
            // 9-byte form from the public thekogans source: 0x00 then a big-endian u64.
            // Never seen on the wire; accepted tolerantly. spec §1.1 [INFERRED]
            self.pos += 1;
            return self.u64();
        }
        let n = first.trailing_zeros() as usize + 1; // 1..=8
        let raw = self.bytes(n)?;
        let mut le = [0u8; 8];
        le[..n].copy_from_slice(raw);
        let w = u64::from_le_bytes(le);
        Ok(w >> n)
    }

    /// A SizeT used as a length into the current body: checked against the remaining bytes.
    pub fn length(&mut self) -> Result<usize, DecodeError> {
        let v = self.size_t()?;
        let len = usize::try_from(v).map_err(|_| DecodeError::LengthOverrun)?;
        if len > self.remaining() {
            return Err(DecodeError::LengthOverrun);
        }
        Ok(len)
    }

    /// ByteVector: SizeT length ‖ bytes (spec §1.3).
    pub fn byte_vector(&mut self) -> Result<&'a [u8], DecodeError> {
        let len = self.length()?;
        self.bytes(len)
    }

    /// String: SizeT byte length ‖ UTF-8 bytes (spec §1.2). Must be valid UTF-8.
    pub fn string(&mut self) -> Result<&'a str, DecodeError> {
        let raw = self.byte_vector()?;
        std::str::from_utf8(raw).map_err(|_| DecodeError::InvalidUtf8)
    }

    /// Buffer (spec §1.4). Returns `data[read_offset..write_offset]`.
    pub fn buffer(&mut self) -> Result<Buffer<'a>, DecodeError> {
        let endianness = self.u8()?;
        let length = self.length()?;
        let read_offset = self.size_t()?;
        let write_offset = self.size_t()?;
        let _allocator = self.byte_vector()?; // any allocator name accepted, §1.4
        let data = self.bytes(length)?;
        // Receiver rule §1.4 [INFERRED]: nonzero read_offset or write_offset > length → reject.
        if read_offset != 0 {
            return Err(DecodeError::Invalid("Buffer read_offset is nonzero"));
        }
        let write = usize::try_from(write_offset).map_err(|_| DecodeError::LengthOverrun)?;
        let data = data
            .get(..write)
            .ok_or(DecodeError::Invalid("Buffer write_offset > length"))?;
        Ok(Buffer { endianness, data })
    }
}

/// A decoded Buffer: only the meaningful `data[read_offset..write_offset]` slice (§1.4, §5.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buffer<'a> {
    pub endianness: u8,
    pub data: &'a [u8],
}

/// Buffer endianness values (thekogans: 0 unknown, 1 little, 2 big). spec §1.4
pub const ENDIANNESS_LITTLE: u8 = 1;
pub const ENDIANNESS_BIG: u8 = 2;
/// Allocator name written in every Buffer. spec §1.4 [CONFIRMED]
pub const DEFAULT_ALLOCATOR: &str = "DefaultAllocator";

/// Append-only writer.
#[derive(Debug, Default, Clone)]
pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }

    pub fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.buf.extend_from_slice(b);
        self
    }

    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.buf.push(v);
        self
    }

    pub fn u16(&mut self, v: u16) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }

    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }

    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }

    pub fn f32(&mut self, v: f32) -> &mut Self {
        self.bytes(&v.to_be_bytes())
    }

    /// SizeT (spec §1.1). Senders never emit the 9-byte form; values ≥ 2^56 are not
    /// representable and never needed by this protocol.
    pub fn size_t(&mut self, v: u64) -> &mut Self {
        let n = (1..=8u32).find(|&n| v < 1u64 << (7 * n)).unwrap_or(8);
        assert!(v < 1u64 << 56, "SizeT value out of range");
        let w: u128 = ((v as u128) << n) | (1u128 << (n - 1));
        let le = w.to_le_bytes();
        self.bytes(&le[..n as usize])
    }

    pub fn length(&mut self, len: usize) -> &mut Self {
        self.size_t(len as u64)
    }

    pub fn byte_vector(&mut self, b: &[u8]) -> &mut Self {
        self.length(b.len()).bytes(b)
    }

    pub fn string(&mut self, s: &str) -> &mut Self {
        self.byte_vector(s.as_bytes())
    }

    /// Buffer with `read_offset = 0`, `write_offset = length` (spec §1.4 sender rule).
    pub fn buffer(&mut self, endianness: u8, data: &[u8]) -> &mut Self {
        self.u8(endianness)
            .length(data.len())
            .size_t(0)
            .length(data.len())
            .string(DEFAULT_ALLOCATOR)
            .bytes(data)
    }
}

/// Standalone SizeT encoding.
pub fn encode_size_t(v: u64) -> Vec<u8> {
    let mut w = Writer::new();
    w.size_t(v);
    w.into_bytes()
}
