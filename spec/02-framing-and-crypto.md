# 2. Device key, encrypted frames, session key

Every datagram and TCP message is an **encrypted frame** (§2.3). Frames are encrypted under one
of two kinds of key:

- the **device master key** (§2.1): derived from the shared input device; it keys discovery and
  the first messages of each TCP session;
- a **session key** (§2.5): agreed per TCP session with X25519.

Both use AES-256-GCM (§2.4). Each key has a 32-byte **key id** that goes in the frame header, so
receivers can tell which key to use.

## 2.1 Device master key

Inputs, read from the input device over HID++ (see ch. 7):

| Name | Size | Source |
|---|---|---|
| `transport` | u16 | firmware-info feature 0x0003 |
| `wpid` | u16 | firmware-info feature 0x0003 |
| `unit_id` | u32 | firmware-info feature 0x0003 |
| `identifier` | 32 bytes | crypto-identifier feature 0x0021 |

Derivation [CONFIRMED: decrypts live discovery and handshake frames]:

```
devid      = (transport << 16) | wpid                     (u32)
serial     = unit_id
key_name   = "Master device key for: " + dec(devid) + ":" + dec(serial) + "."
               (decimal, unsigned; the trailing "." is REQUIRED)
key_id     = SHA-256(UTF-8(key_name))
preimage   = u32 devid ‖ u32 serial
             ‖ Buffer(ASCII lowercase hex of identifier)      (64 bytes of data)
             ‖ Buffer(empty)
master_key = SHA-256(preimage)
```

`Buffer` is §1.4. The device master key is a local secret. Implementations must never transmit,
log, or persist it in plaintext beyond local need.

**Vector** (synthetic): transport `0x0002`, wpid `0x1234`, unit_id `0xDEADBEEF`, identifier
`000102…1f` (bytes 0x00..0x1f):

```
devid      = 135732 (0x00021234)
key_name   = "Master device key for: 135732:3735928559."
key_id     = 4056912cd3911486235c1816468fb59f47ba87c36b0e2096d7a9b85bde9cad36
preimage   = 00021234 deadbeef
             01 81 01 81 21 44656661756c74416c6c6f6361746f72
             30303031303230333034303530363037303830393061306230633064306530663130313131323133313431353136313731383139316131623163316431653166
             01 01 01 01 21 44656661756c74416c6c6f6361746f72
master_key = 03378377bafc61c02baf51c12e6fb54c32e877ae3afc5a843cb2a94913a4a2c9
```

## 2.2 Transport framing

- UDP: one frame per datagram. [CONFIRMED]
- TCP: one frame per segment has been observed. [CONFIRMED] Receivers must still reassemble
  frames from the stream using `frame_length` (§2.3). [INFERRED: TCP framing is a stream]

## 2.3 Frame layout

```
Frame header
  bytes[32]  key_id
  u32        frame_length        = bytes that follow this field
Ciphertext header
  u16        iv_length           = 12
  u32        ciphertext_length
  u16        tag_length          = 16
Body
  bytes[12]  iv
  bytes[ciphertext_length]  ciphertext
  bytes[16]  tag
```

`frame_length = 8 + 12 + ciphertext_length + 16`. [CONFIRMED]

Receivers look up the key by `key_id`. A frame whose `key_id` is unknown, or whose tag fails to
verify, is dropped. [INFERRED]

**Receiver bounds** [INFERRED: tolerant-receiver recommendation; no limit has been observed on
the wire]:
- The largest frame seen was about 1 KiB. Receivers should reject any frame with
  `frame_length > 65536` (on TCP, close the connection, since the stream can no longer be
  resynchronised; on UDP, drop the datagram). A UDP datagram must hold exactly
  `36 + frame_length` bytes.
- Reject (UDP: drop; TCP: close) a frame whose `iv_length ≠ 12`, `tag_length ≠ 16`, or
  `frame_length ≠ 8 + 12 + ciphertext_length + 16`.
- Senders never emit other IV or tag lengths.

### Plaintext (decrypted ciphertext)

```
u8         random_length         1..100
u8         flags                 bit0 = session header present, bit1 = payload deflated
bytes      random[random_length] random padding (discard)
if flags & 1:
  bytes[16]  session_guid
  u64        sequence
bytes      payload               one Serializable (§1.5), to end of plaintext
```

| Status | Detail |
|---|---|
| [CONFIRMED] | Layout, and the session header on session-key frames (the GUID matches the one from the handshake). |
| [INFERRED] | Senders pick `random_length` uniformly in 1..100 with fresh random bytes. |
| [CONFIRMED: live interop] | Each direction has its own sequence counter. It starts at the value given in the ServerHello (§3.3) and goes up by exactly 1 per session frame. |
| [CONFIRMED: live interop] | Receivers require exactly the next expected value. Any other value (gap, repeat, wrong start) is treated as a replay and the peer closes the connection. With several sending threads, senders must assign and send sequence numbers atomically. |
| [OPEN] | Deflate (bit1): never observed. Assume zlib/deflate but don't emit it. Receivers should reject it until it's seen in traffic. |

**Plaintext receiver rules** [INFERRED: tolerant-receiver recommendation]:
- `random_length` 0 or above 100: never sent. Accept any value 0..255 as long as the plaintext
  is long enough to hold it (and the session header, if flagged); drop the frame otherwise.
  Senders use 1..100.
- `flags` bits 2..7: never seen set. Drop a frame that has any of them set, and drop a frame
  with bit1 (deflate) set (above).
- Session header on a device-key frame, or missing on a session-key frame: drop the frame
  (§3.2 says which frames carry it). On TCP, treat this like a decode failure (§3.6).
- `sequence` is a u64 that increments modulo 2^64: after `0xFFFFFFFFFFFFFFFF` the next value
  is 0. Start values are random (§3.3), so a wrap is possible but would need 2^64 frames from
  the worst start value; receivers compute "next expected" modulo 2^64. [INFERRED]

## 2.4 AEAD

AES-256-GCM, 12-byte random IV per frame, 16-byte tag, **no associated data** (the headers are
not authenticated by the tag). [CONFIRMED]

IVs must be freshly random (or otherwise unique) for every frame under a given key.

**Vectors** (master key and key_id from §2.1; iv `000102…0b`; payload = Serializable
`"TestPacket"` v1 with body `01 02 03` = `4641525315546573745061636b6574000107010203`):

No session header, random = `aa`:
```
4056912cd3911486235c1816468fb59f47ba87c36b0e2096d7a9b85bde9cad36 0000003c
000c 00000018 0010
000102030405060708090a0b
8979e5c94e5d2cecacf61ff8f87ba730629d167870614feb
ede73078b845564543578bb547e38541
```

Session header (guid `101112…1f`, sequence 7), random = `aa bb`:
```
4056912cd3911486235c1816468fb59f47ba87c36b0e2096d7a9b85bde9cad36 00000055
000c 00000031 0010
000102030405060708090a0b
8a78e5341f1e6deaec867a9bb003de401bf4086677604de8f5e43f39240d2924e408f5282fa6c21d943e1df1fc6634d9
67
a1d61a6de0da099ea7819d217cb9783f
```
In every frame vector in this spec the lines are: frame header, ciphertext header, IV,
ciphertext (one or more lines), and the 16-byte tag alone on the last line.

## 2.5 Session key derivation

After the X25519 exchange in the handshake (ch. 3), both peers derive the session key as
follows [CONFIRMED: decrypts live session frames from a real peer]:

```
secret = X25519(own_private, peer_public)          raw 32 bytes, NOT hashed
salt   = ByteVector(dhe_salt)                      §1.3; dhe_salt is empty on the wire → 01
         ‖ initiator_key_blob
         ‖ responder_key_blob
key    = KDF(secret, salt, key_length, H, count)
```

`initiator` means the TCP dialer. Both sides use the same order.

The `*_key_blob` values are the **complete serialized public-key structures** exactly as carried
in each side's Hello message (Serializable `"X25519AsymmetricKey"` v1, ch. 3), not the raw
32-byte public keys. [CONFIRMED]

The KDF is an iterated hash. It is not HKDF or PBKDF2:

```
out = ""; prev = ""
while len(out) < key_length:
    prev = H(prev ‖ secret ‖ salt)
    repeat (count - 1) times: prev = H(prev)
    out += prev
key = out[0:key_length]
```

Parameters come from the handshake. Observed values: `H = SHA-512`, `key_length = 32`,
`count = 1`. With these, the formula reduces to `key = SHA-512(secret ‖ salt)[0:32]`. [CONFIRMED]

The session key's `key_id` is exchanged in the handshake rather than derived (ch. 3).

| Status | Detail |
|---|---|
| [CONFIRMED: live interop] | One key serves both directions (ch. 3). |

**Vector** (synthetic). Key blob layout is in §3.4 (body = `id[32] ‖ name ‖ description ‖ is_private ‖ pub[32]`), with
initiator keyid `a0…a0` and responder keyid `b0…b0`:

```
initiator_priv = 1111…11 (32 bytes)
responder_priv = 2222…22 (32 bytes)
initiator_pub  = 7b4e909bbe7ffe44c465a220037d608ee35897d31ef972f07f74892cb0f73f13
responder_pub  = 0faa684ed28867b97f4a6a2dee5df8ce974e76b7018e3f22a1c4cf2678570f20
shared_secret  = 9e004098efc091d4ec2663b4e9f5cfd4d7064571690b4bea97ab146ab9f35056
initiator_blob = 46415253 27 5832353531394173796d6d65747269634b6579 0001 87
                 a0×32 010100 7b4e909b…0f73f13
responder_blob = 46415253 27 5832353531394173796d6d65747269634b6579 0001 87
                 b0×32 010100 0faa684e…8570f20
salt           = 01 ‖ initiator_blob ‖ responder_blob
session_key    = 99c476f51ce823355c4deeb46e85f644f7a0286f2a7b4f1fb3c60b5929ce1831
```
