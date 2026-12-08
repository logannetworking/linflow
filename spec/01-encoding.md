# 1. Primitive encodings

All fixed-width integers are **big-endian** unless stated otherwise. [CONFIRMED: live discovery
and handshake frames decode byte-exact with the encodings below]

## 1.1 SizeT (variable-length unsigned integer)

A prefix-varint. An encoding of `n` bytes carries `7·n` value bits. The **position of the lowest
set bit** of the first byte gives `n` (bit 0 set → 1 byte, bit 1 → 2 bytes, …).

```
encode(v):  n = smallest n ≥ 1 with v < 2^(7n)
            w = (v << n) | (1 << (n-1))
            emit w as n bytes, LITTLE-endian
decode:     n = index of lowest set bit of byte[0], plus 1
            w = n bytes little-endian;  v = w >> n
```

This covers `n` = 1..8 (values below 2^56). In the public thekogans source a first byte of
`0x00` introduces a 9-byte form: `0x00` followed by the value as a u64 in the serializer's byte
order (big-endian here). It has never been seen on the wire and no length in this protocol needs
it. Senders never emit it. [INFERRED: public source]

Receiver bounds [INFERRED: tolerant-receiver recommendation]: reject any SizeT, String or
byte-vector length that runs past the end of the enclosing body. Never allocate from a length before checking it against the bytes
actually available.

| Status | Detail |
|---|---|
| [CONFIRMED] | Single- and two-byte forms, little-endian (e.g. a 260-byte body length `12 04` in real handshake traffic). |
| [INFERRED] | Forms of three or more bytes (same rule; not yet seen). |

Vectors:

| value | bytes |
|---|---|
| 0 | `01` |
| 1 | `03` |
| 5 | `0b` |
| 127 | `ff` |
| 128 | `02 02` |
| 16383 | `fe ff` |
| 16384 | `04 00 02` |

## 1.2 String

`SizeT byte_length ‖ UTF-8 bytes` (no terminator). [CONFIRMED]

Receivers should reject a String that is not valid UTF-8 where it is used as a host id.
[INFERRED: recommendation] The maximum `host_id` length is [OPEN]; observed host ids were short
computer names (under 16 bytes). Senders should keep host ids to at most 63 bytes, and receivers
should accept host ids of at least 255 bytes and may drop longer ones. [INFERRED: recommendation]

## 1.3 Byte vector

`SizeT length ‖ raw bytes`. [CONFIRMED] (used in the session KDF salt, §2.5)

## 1.4 Buffer

A self-describing byte buffer:

```
u8      endianness      (thekogans: 0 = unknown, 1 = little, 2 = big. Observed: 1 in the
                         key derivation, §2.1; 2 in session packets, ch. 5 §5.1)
SizeT   length
SizeT   read_offset     (0 in all observed uses)
SizeT   write_offset    (= length in key derivation; real peers' session buffers can have
                         length > write_offset with trailing bytes. Receivers use only
                         data[read_offset..write_offset], ch. 5)
String  allocator_name  ("DefaultAllocator")
bytes   data[length]
```

[CONFIRMED] indirectly: the device-key derivation (§2.1) uses this encoding and decrypts live
traffic.

Receiver rule [INFERRED: tolerant-receiver recommendation; a nonzero `read_offset` was never
seen, and how real peers treat one is OPEN]:
- Senders write `read_offset = 0` and `write_offset = length`.
- Receivers reject (drop the enclosing packet) a Buffer whose `read_offset` is nonzero, whose
  `write_offset > length`, or whose `length` runs past the end of the enclosing body.
- Receivers accept `write_offset < length` and ignore the slack bytes (ch. 5 §5.3.2).
- Receivers accept any `allocator_name` and any endianness value; the data bytes are opaque.

## 1.5 Serializable envelope

Every protocol message (and several nested structures) is wrapped as:

```
bytes[4] magic       = "FARS" (46 41 52 53)
String   type_name   e.g. "PingPacket"
u16      version
SizeT    body_length
bytes    body[body_length]
```

[CONFIRMED] Receivers dispatch on `(type_name, version)`. Unknown types should be skipped using
`body_length`, not treated as fatal. [INFERRED]

Receiver rule [INFERRED: tolerant-receiver recommendation]: drop a message whose magic is not
`FARS`, whose `body_length` runs past the end of the enclosing data, or whose `type_name` is
longer than 64 bytes (the longest name in this spec is 25 bytes). A known type whose body does
not parse exactly to `body_length` is dropped, not partially applied.

Vector — a `PingPacket` v2 (body layout in ch. 4) with devid `0x00021234`, serial `0xDEADBEEF`,
channel 1, host_id `"testhost"`, flag 0, port 59869:

```
46415253 15 50696e675061636b6574 0002 31
00021234 deadbeef 00000001 11 74657374686f7374 00 e9dd
```
