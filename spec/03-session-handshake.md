# 3. TCP session handshake

Evidence: a decrypted handshake between two real peers (every Hello byte accounted for, no
residue), live joins by the test client, and the public thekogans crypto source (field names).

## 3.1 Roles and transport

- The **responder** listens on TCP **59869**. [CONFIRMED]
- The **initiator** dials it. For a client, whether to dial is decided by its persisted peer
  table, and the moment and address come from a discovery datagram from that peer (ch. 8 §8.5).
  [CONFIRMED: live interop] Discovery alone never causes a dial: a peer that is not in the table
  is not dialed. How native peers choose which of two configured peers dials is [OPEN]
  (§8.5).
- The responder accepts any initiator that can produce frames under the shared device master
  key (§2.1). An unknown `host_id` was **not** rejected, and no account or cloud step was
  involved. [CONFIRMED: live join test]

## 3.2 Message sequence

| # | Dir | Message | Key | Session header |
|---|---|---|---|---|
| 1 | I→R | `ClientHelloPacket` v1 | device master key | no |
| 2 | R→I | `ServerHelloPacket` v1 | device master key | no |
| 3 | I→R | `PromoteConnectionPacket` v1 | device master key | no |
| 4+ | both | session packets (ch. 5) | session key (§2.5) | yes |

[CONFIRMED] PromoteConnection is the last *outer* frame under the device key. Packets inside DeviceData keep a device-keyed inner frame (ch. 5 §5.3.2).

All session-keyed frames, in **both directions**, carry the `key_id` equal to `DHEParams.keyId`
(§3.4) that the initiator proposed. Both directions use the same §2.5 key. [CONFIRMED: live
interop, frames decrypt and are accepted in both directions]

Captures between two real peers show four larger session-keyed frames shortly after Promote.
They carry the same session `key_id` as the rest of the session, and their sizes match
DeviceData packets (ch. 5), so they are not a second key agreement. [INFERRED: device-connect exchange, not a key agreement] [OPEN:
contents]

## 3.3 Hello bodies

```
ClientHelloPacket v1 body:
  String       host_id
  String       cipher_suite        = "ECDHE_ECDSA_AES-256-GCM_SHA2-512"
  Serializable DHEParams           (§3.4)

ServerHelloPacket v1 body:
  String       host_id
  bytes[16]    session_guid        appears in every later session header (§2.3)
  u64          responder_seq0      first sequence number on responder→initiator frames
  u64          initiator_seq0      first sequence number on initiator→responder frames
  String       cipher_suite        (echoed)
  Serializable DHEParams           (§3.4)

PromoteConnectionPacket v1 body:
  String       host_id             (the initiator's)
```

| Field | Status |
|---|---|
| `session_guid` | [CONFIRMED] Matches the GUID in the session headers. |
| `*_seq0` | [CONFIRMED: live interop] The responder picks both values at random. An initiator that numbers its frames from `initiator_seq0` (the **second** u64) keeps a stable session; any other numbering makes the responder close the connection (§2.3). The initiator expects the responder's first session frame to carry `responder_seq0` (the **first** u64). [CONFIRMED: decrypted capture for the field order; the §3.5 vector fixes it] |

### Initiator checks on the ServerHello

The test client checked only that the ServerHello decrypts under the device key and parses, and
that worked. [CONFIRMED: live interop] A stricter initiator should also check the following and,
on any failure, close the TCP connection without sending Promote. [INFERRED: recommendation,
from the echo behaviour in §3.4, which is CONFIRMED]
- The type is `ServerHelloPacket` v1, the body parses with no trailing bytes, and `host_id` is a
  non-empty String.
- `cipher_suite` equals the one sent.
- In `DHEParams`: `id`, `X25519Params.id`, `salt`, `key_length`, `digest_name`, `count` and
  `key_id` equal the values sent (§3.4 echo table).
- `public_key` is 32 bytes and the X25519 result is not all zero (RFC 7748 §6.1).
- `session_guid` is 16 bytes; no value is reserved.

## 3.4 DHEParams

A Serializable (§1.5) with type `"DHEKeyExchange::DHEParams"`, version 1. Its body, in order
[CONFIRMED]:

```
bytes[32]    id
ByteVector   signature                    empty (01); not verified by the responder [CONFIRMED]
bytes[32]    signature_key_id             all 0xFF (= "no key"; unsigned exchange, no PKI)
String       signature_digest_name        empty (01)
Serializable "X25519Params" v1, body:
    bytes[32]  id
    String     name                       empty
    String     description                empty
ByteVector   salt                         empty (01)   (feeds §2.5)
SizeT        key_length                   32
String       digest_name                  "SHA2-512"
SizeT        count                        1
bytes[32]    key_id                       session key id (§2.3, §2.5)
String       key_name                     empty
String       key_description              empty
Serializable "X25519AsymmetricKey" v1, body:
    bytes[32]  id
    String     name                       empty
    String     description                empty
    u8         is_private                 0
    bytes[32]  public_key                 raw X25519 public key
```

The full `X25519AsymmetricKey` Serializable, header included, is the `*_key_blob` used in the
§2.5 salt.

### Which values are echoed

Comparing a real ClientHello with the ServerHello that answered it [CONFIRMED]:

| Field | Responder behavior |
|---|---|
| `DHEParams.id` | echoes the initiator's |
| `X25519Params.id` | echoes the initiator's |
| `salt`, `key_length`, `digest_name`, `count` | echoes the initiator's |
| `key_id` | echoes the initiator's |
| `X25519AsymmetricKey.id` | its own value |
| `public_key` | its own ephemeral key |

**Initiator requirements:**
- Generate a fresh ephemeral X25519 key pair for every connection. [INFERRED]
- Generate fresh random values for `DHEParams.id`, `X25519Params.id`, `key_id` and
  `X25519AsymmetricKey.id` on every connection. [CONFIRMED in part: reusing a `key_id` from a
  capture made the peer send no fresh session frames. Treating the other ids as random is
  INFERRED.]

**Responder requirements:** validate `cipher_suite`, `digest_name`, `key_length` and `count`
against the values above, and reject anything else. [INFERRED: this is the only suite ever
observed]

## 3.5 Vectors (synthetic)

ClientHello with host `"testhost"`, `DHEParams.id = d1×32`, `X25519Params.id = c1×32`,
`key_id = e1×32`, key id `a0×32`, and public key from private key `11×32` (§2.5 vector):

```
46415253 23 436c69656e7448656c6c6f5061636b6574 0001 4205
  11 74657374686f7374
  41 4543444845 5f4543445341 5f4145532d3235362d47434d 5f534841322d353132
  46415253 33 4448454b657945786368616e67653a3a444845506172616d73 0001 1204
    d1×32  01  ff×32  01
    46415253 19 583235353139506172616d73 0001 45  c1×32 01 01
    01  41  11 534841322d353132  03
    e1×32  01 01
    46415253 27 5832353531394173796d6d65747269634b6579 0001 87
      a0×32 01 01 00 7b4e909bbe7ffe44c465a220037d608ee35897d31ef972f07f74892cb0f73f13
```

(The body length `4205` is a 2-byte SizeT, 336; `1204` is 260.)

PromoteConnection for `"testhost"`:
```
46415253 2f 50726f6d6f7465436f6e6e656374696f6e5061636b6574 0001 13 11 74657374686f7374
```

ServerHello answering the ClientHello above: responder host `"hostA"`, `session_guid =
303132…3f`, `responder_seq0 = 0x1122334455667788`, `initiator_seq0 = 0x8877665544332211`,
DHEParams echoed (d1/c1/e1, salt, 32, SHA2-512, 1) with the responder's own key id `b0×32` and
the public key from private key `22×32` (§2.5 vector). Note the order: **responder_seq0 first**.

```
46415253 23 53657276657248656c6c6f5061636b6574 0001 b605
  0b 686f737441
  303132333435363738393a3b3c3d3e3f
  1122334455667788
  8877665544332211
  41 4543444845 5f4543445341 5f4145532d3235362d47434d 5f534841322d353132
  46415253 33 4448454b657945786368616e67653a3a444845506172616d73 0001 1204
    d1×32  01  ff×32  01
    46415253 19 583235353139506172616d73 0001 45  c1×32 01 01
    01  41  11 534841322d353132  03
    e1×32  01 01
    46415253 27 5832353531394173796d6d65747269634b6579 0001 87
      b0×32 01 01 00 0faa684ed28867b97f4a6a2dee5df8ce974e76b7018e3f22a1c4cf2678570f20
```
(`b605` is a 2-byte SizeT, 365.) With the ClientHello above, the §2.5 salt is
`01 ‖ initiator key blob (a0…) ‖ responder key blob (b0…)` and the session key is the §2.5
vector `99c476f5…29ce1831`.

### Session-key frames

The first frame in each direction after Promote, under the session key above, with
`key_id = e1×32` (= `DHEParams.key_id`) and `session_guid = 303132…3f`.

Initiator → responder, first frame, `sequence = initiator_seq0 = 0x8877665544332211`, iv
`404142…4b`, random = `aa`. Payload: HeartbeatPacket (ch. 5 §5.2, client form) from
`"testhost"`, `t0 = 0x0000019A2B3C4D5E`, `t1 = 0`:
```
464152531f4865617274626561745061636b65740001331174657374686f73740000019a2b3c4d5e0000000000000000
```
Plaintext = `01 01 aa ‖ 303132…3f ‖ 8877665544332211 ‖ payload`. Frame (147 bytes):
```
e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1 0000006f
000c 0000004b 0010
404142434445464748494a4b
8e7e8d16646c8662793dc7fc8ffdd4f793e63d0e97502c5cd47ca8c3242279eb90d3942c8b0d8ab02ef8c9c84ccdf7a5
77ec067c274e58cff547693043a12d21b117fb45d1dfaa18e43beb
ba8730032878cde5cb0169a1f26878c7
```

The initiator's second frame, same payload, `sequence = initiator_seq0 + 1`, iv `606162…6b`,
random = `aa`:
```
e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1 0000006f
000c 0000004b 0010
606162636465666768696a6b
15900a2f0d493e40d39b49b57508a7cb1638bd63efe32249e11c6834e8ea71178fb94cf6cec292da67d489d587ba6430
74612b7a23f1df6b19a5e457e050c9f70e66795d075fc8c05b372a
c7f557a9e608b5c4fe51f3ac2c9d3d16
```

Responder → initiator, first frame, `sequence = responder_seq0 = 0x1122334455667788`, iv
`505152…5b`, random = `bb cc`. Payload: the GlobalDataPacket(SetOwnerPacket) of ch. 5 §5.9:
```
4641525321476c6f62616c446174615061636b65740001830b686f7374410303024901492144656661756c74416c6c6f6361746f72464152531d5365744f776e65725061636b657400011d0b686f737441010b686f73744101
```
Plaintext = `02 01 bb cc ‖ 303132…3f ‖ 1122334455667788 ‖ payload`. Frame (189 bytes):
```
e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1e1 00000099
000c 00000075 0010
505152535455565758595a5b
b0dd66e22c58b47d74bc74cbd3e71367c535fab05fb9493faa6e3fb529738b37f608aba251d53acc2b5c9df1a635ae87
c0f4b04f23fc17ea88ae0d85f728887d4f621bf58e4119f5935284dad37876de63e7c42df5a364fa47b08be9e60f7d1c
adf4a6b0dcb449e2dfe6db0b89401de28fc5cbdf94
67f301e224c309037580ef6ceae7edf3
```
A decoder that swaps the two `*_seq0` values rejects both frames as out of sequence.

## 3.6 Timeouts, errors and close

No error or reject message exists in the handshake or the session. A peer that dislikes
something closes the TCP connection. [CONFIRMED: live interop. Wrong sequence numbers, bare
inner packets (ch. 5) and arrangement conflicts all ended in a plain close, never an error packet.]

| Situation | Rule | Status |
|---|---|---|
| TCP connect | Bound it (the test client used 10 s). | [INFERRED] |
| ClientHello sent, no ServerHello | Close after 10 s and retry on the next discovery datagram (ch. 8 §8.7). The native timeout is unknown. | [INFERRED] [OPEN: native value] |
| ServerHello fails the §3.3 initiator checks, or does not decrypt | Close. Do not send Promote. | [INFERRED] |
| Any frame after Promote fails to decrypt, has the wrong `key_id`, the wrong GUID or the wrong sequence number | Close the connection. Real peers do this on a wrong sequence number. | [CONFIRMED: live interop for the sequence case] [INFERRED for the rest] |
| Responder side: no ClientHello within 10 s of accept, or no Promote within 10 s of ServerHello | Close. | [INFERRED] |
| Peer closes | Release the session and redial later (ch. 8 §8.7). | [CONFIRMED: live interop] |

A closed session needs no clean-up message; the next connection runs the full handshake with
fresh values (§3.4).
