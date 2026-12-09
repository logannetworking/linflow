# 5. Session packets

Evidence: a decrypted log of the non-heartbeat session packets one real peer sent to the test
client (about 280 packets over about 65 sessions), live interop by the test client (connected
status, arrangement push persisted, crossings in both directions), and the public thekogans util
source (Buffer serializer, Endianness enum).

Session packets travel after PromoteConnection (§3.2) in session-key frames with a session
header (§2.3). Each frame carries one Serializable (§1.5). This chapter specifies the transport-
level packets and the arrangement model. The flow-control packets (InitiateFlow,
SetCurrentHost, SetOwner) are defined in ch. 6; §5.8 says only how they are carried.

## 5.1 Packet inventory and carriage

Packets seen inside session frames [CONFIRMED: decrypted capture]:

| Outer Serializable (session frame) | Carries | Inner encoding |
|---|---|---|
| `HeartbeatPacket` v1 | itself | n/a |
| `DeviceDataPacket` v1 | `ClientDeviceConnectPacket`, `ServerDeviceConnectPacket`, `SettingsPacket`, `InitiateFlowPacket`, `SetCurrentHostPacket` (all v1) | device-key encrypted frame (§5.3.2) |
| `GlobalDataPacket` v1 | `SetOwnerPacket`, `ClipboardUpdatePacket` (both v1) | plain Serializable (§5.4) |

- Every outer packet above is version 1, and no trailing bytes follow the Serializable inside a
  session frame. [CONFIRMED: decrypted capture]
- Inner packets that belong in `DeviceDataPacket` MUST NOT be sent bare. A
  `ClientDeviceConnectPacket` sent as a bare session-frame payload, or as a bare device-key
  frame, made the peer close the connection at once. Wrapped as in §5.3, the peer accepted it.
  [CONFIRMED: live interop]
- Receivers should skip unknown outer or inner types using `body_length` (§1.5). [INFERRED]

### Buffer endianness in session packets

Both wrappers carry their payload in a Buffer (§1.4). In session packets the real peer writes
`endianness = 2`. In the public thekogans source, 0 = unknown, 1 = little and 2 = big. [CONFIRMED:
decrypted capture, every logged packet] The key-derivation preimage (§2.1) uses 1 instead
(ch. 1 §1.4). The data bytes are opaque either way. Senders should write 2 in session packets,
and receivers should accept any value (ch. 1 §1.4). [INFERRED]

## 5.2 HeartbeatPacket

```
HeartbeatPacket v1 body, client form (sent by the test client and accepted by the real peer):
  String   host_id        sender's host id
  u64      t0             test client: sender wall-clock time, ms since Unix epoch
  u64      t1             test client: 0
```

| Status | Detail |
|---|---|
| [CONFIRMED: live interop] | The real peer accepts the 3-field body above, with each heartbeat its own session frame in the normal sequence (§2.3). Sessions that send it stay up for long periods. |
| [INFERRED] | The real peer's own heartbeat body may be just two 64-bit integers (16 bytes, "native form") with no `host_id`. One decrypted live heartbeat was recorded as 16 bytes, but its raw bytes were not kept, so this is unverified. |
| [OPEN] | Which form is canonical, whether the 16-byte form is accepted from us (untested), and the meaning of `t0`/`t1`. |

**Receiver rule** [INFERRED: tolerant-receiver recommendation]: accept a HeartbeatPacket v1 whose
body is either exactly 16 bytes (two u64) or a String followed by exactly 16 bytes. Do not
validate the values or the host id, and use neither for anything but liveness. Drop any other
body length without closing the session. **Sender rule:** send the client form, which is the
only one tested. [CONFIRMED: live interop]

**Cadence and liveness:**
- A peer closes a promoted session that has had no *inbound* traffic for a short idle period.
  [CONFIRMED: live interop, below] The exact limit is [OPEN].
- With client-form heartbeats every 1 s, a macOS peer kept sessions up for hours. It reset the
  connection once in about 4 h (about 4 min into a session, while it held the mouse); the
  client reconnected in under 4 s. The cause is [OPEN]. [CONFIRMED: live interop, macOS peer]
- With no heartbeats of our own, the real peer kept closing and re-opening our session (dozens of
  cycles). This happened even though the peer itself was sending GlobalData. [CONFIRMED: live interop]
- **A peer MUST send a heartbeat every 1 s, starting right after PromoteConnection, from a timer
  that does not depend on receiving anything.** With this cadence sessions are stable. [CONFIRMED:
  live interop] The largest safe interval is [OPEN]. An unrelated peer-to-peer capture showed
  traffic every 5–10 s, but it was not decrypted, so its frame types are unknown.
- The real peer does not send heartbeats steadily when it has other traffic. One was seen as the
  first session frame after Promote. [CONFIRMED: live interop] Do not use missing peer heartbeats as
  a liveness signal. Rely on TCP close. [INFERRED]
- Heartbeats from different sender threads share the one outbound sequence counter (§2.3).

## 5.3 DeviceDataPacket

```
DeviceDataPacket v1 body:
  u32     devid           shared input device (§2.1)
  u32     serial          shared input device (§2.1)
  u32     channel         SENDER's own Easy-Switch channel (slot) on that device
  SizeT   chunk_index     1-based
  SizeT   chunk_count
  Buffer  payload         (§1.4, endianness 2) — one inner frame, §5.3.2
```

[CONFIRMED: decrypted capture] Layout. All 209 inbound instances parse with zero residue.
`devid`/`serial` always equal the shared device's identity.

### 5.3.1 Field semantics

| Field | Status | Detail |
|---|---|---|
| `devid`, `serial` | [CONFIRMED: live interop] | Must be the shared device's identity. They select which local device the packet is for. A mismatch is rejected [INFERRED: static; a mismatch was never sent]. |
| `channel` | [CONFIRMED: decrypted capture] | The real peer, on channel 1, sent 1 in all 209 packets. |
| `channel` | [CONFIRMED: live interop] | **Load-bearing.** When the device's current holder receives a `SetCurrentHostPacket` (ch. 6) inside a DeviceDataPacket, it switches the device to the channel in this wrapper field, not to any value in the inner packet. A client that sent the peer's channel here made the peer switch the device back to itself (the cursor "hitched and reverted"). Sending the client's own channel fixed it. **Senders MUST put their own Easy-Switch channel here in every DeviceDataPacket.** |
| `channel` | [INFERRED] | It must be a channel the physical device is actually paired on. Otherwise the holder's switch fails and it keeps re-sending InitiateFlow. |
| `chunk_index`, `chunk_count` | [CONFIRMED: decrypted capture] | Always `1, 1`, in both directions. A single-chunk packet is accepted. [CONFIRMED: live interop] |
| `chunk_*` multi-chunk | [OPEN] | Never observed. The field names imply chunking for large payloads. Reassembly rules (ordering, concatenating `payload` data, timeouts) are unknown. |
| `chunk_*` rule | [INFERRED: tolerant-receiver recommendation] | Senders MUST send `1, 1` and never split. Receivers drop (ignore, without closing the session) any DeviceDataPacket with `chunk_count ≠ 1`, `chunk_index ≠ 1`, or `chunk_index > chunk_count`. Do not buffer partial chunks. A live test that shows a real peer sending `chunk_count > 1` (for example a very large arrangement or clipboard item) is needed before defining reassembly. |

### 5.3.2 Payload: inner device-key frame

The Buffer's data is a complete **encrypted frame (§2.3) under the device master key (§2.1)**:
its `key_id` is the device key id, and its plaintext has **no session header** (`flags = 0`).
Its plaintext payload is one inner Serializable. [CONFIRMED: decrypted capture, 209/209; and live
interop, our device-key inners are accepted]

So the inner packet is encrypted twice: once under the device key (inner frame), and again under
the session key (outer frame).

**Buffer slack.** In the real peer's DeviceDataPackets, the Buffer's `length` is always larger
than `write_offset`. `write_offset` equals the inner frame's real size (`36 + frame_length`), and
the bytes between `write_offset` and `length` are leftover memory. [CONFIRMED: decrypted capture,
209/209] The thekogans Buffer serializer writes all `length` bytes (public source).
- Receivers MUST take the inner frame from `data[read_offset : write_offset]` (or trust the
  frame's own `frame_length`), and MUST NOT treat the whole `length` as the frame. [CONFIRMED:
  decrypted capture]
- Senders should write `length = write_offset = frame size`, `read_offset = 0`, which the peer
  accepts. [CONFIRMED: live interop] They must not leak memory into slack.

A variant where the inner frame is an *unencrypted* frame (`flags = 0`, payload in the clear) is
[OPEN]: it was never sent or seen. Use the device-key form.

## 5.4 GlobalDataPacket

```
GlobalDataPacket v1 body:
  String  host_id         sender's host id
  SizeT   chunk_index     1-based
  SizeT   chunk_count
  Buffer  payload         (§1.4, endianness 2) — one plain Serializable
```

| Status | Detail |
|---|---|
| [CONFIRMED: decrypted capture] | Layout (67/67 parse with zero residue). `chunk_index, chunk_count` always `1, 1`. `length == write_offset` (no slack). |
| [CONFIRMED: decrypted capture] | Unlike DeviceData, the **payload is a plain Serializable, not an encrypted frame**. The session frame is its only encryption. |
| [OPEN] | Multi-chunk reassembly. [INFERRED: recommendation] Same rule as §5.3.1: send `1, 1`; drop any other chunk values without closing the session. |
| [INFERRED] | GlobalData is not gated on the device-connect exchange (§5.5): the peer sent it to sessions that had not completed one. |

Observed inner packets [CONFIRMED: decrypted capture]:

```
SetOwnerPacket v1 body (semantics in ch. 6):
  String  host_a     u8 flag_a     String  host_b     u8 flag_b
  (observed: both strings = the sender's host id, both flags = 1)

ClipboardUpdatePacket v1 body:
  String  host_id         host whose clipboard changed
  String  content_id      32 lowercase hex characters (a fresh value per change)
  SizeT   mime_count      observed 1                 [INFERRED: a list]
  String  mime_type[mime_count]   observed "text/plain"
```

- The peer sends a `ClipboardUpdatePacket` whenever its clipboard changes, but only while the
  arrangement's `copy_paste` flag (§5.6) is on. [CONFIRMED: decrypted capture while toggling the
  setting]
- The packet holds no clipboard content. How content is requested and transferred is [OPEN]
  (never observed, and the test client never asked for it).

**Clipboard and drag-drop posture.** The test client turns clipboard and file sync off: it
ignores inbound `ClipboardUpdatePacket`s and pushes an arrangement with `copy_paste = 0` and
`drag_drop = 0` (§5.6.4). The peer accepted and kept that change. [CONFIRMED: live interop] This is
a security choice, not a protocol requirement. Implementations should default to the same and make
enabling it an explicit opt-in.

## 5.5 ClientDeviceConnectPacket / ServerDeviceConnectPacket

A device-level handshake inside the session. Both packets are carried in a DeviceDataPacket
(§5.3). The `channel` in that wrapper is the sender's own channel.

```
ClientDeviceConnectPacket v1 body:          ServerDeviceConnectPacket v1 body:
  u32     devid                               u32     devid
  u32     serial                              u32     serial
  u32     channel                             u32     channel
  String  host_id                             String  host_id
```

| Status | Detail |
|---|---|
| [CONFIRMED: live interop] | After the session initiator sends `ClientDeviceConnectPacket`, the responder answers with `ServerDeviceConnectPacket`. The peer's UI then shows the initiator as **connected**. Without this exchange the peer showed it as disconnected and never performed handoff. |
| [CONFIRMED: decrypted capture] | Server body: the shared device's devid/serial, then the responder's own channel, then the responder's host id (59 instances, all identical). |
| [INFERRED: static] | The responder checks only `devid`/`serial` against its local device and rejects a mismatch. |
| [CONFIRMED: live interop] | The client's `channel` value did not change any observed behavior (values 0 and 1 both accepted). Senders should put their own Easy-Switch channel, mirroring the server [INFERRED]. |
| `host_id` | Sender's host id. [CONFIRMED: live interop] |

Timing: the test client sends ClientDeviceConnect about 1 s after Promote (after its second
heartbeat), and it works. [CONFIRMED: live interop] Sending it right after Promote is [INFERRED] to
be fine. Real peers appear to do so (§5.7).

## 5.6 SettingsPacket (the arrangement)

The shared Flow arrangement: which hosts take part, where they sit, and the behavior flags.
Carried in a DeviceDataPacket (§5.3).

### 5.6.1 Body

```
SettingsPacket v1 body:
  u32     devid             shared mouse (§2.1)
  u32     serial            shared mouse
  u32     channel           copied unchanged when pushing an edit; meaning [OPEN]
  u32     counter           revision number
  String  layout            "horizontal" | "vertical" | (corner layouts, below)
  u8      on                master Flow enable
  u8      ctrl_key          crossing requires Ctrl held
  u8      copy_paste        clipboard sync
  u8      drag_drop         file drag-and-drop
  u8      hot_corners
  u8      keyboard_link     keyboard follows the mouse
  u32     keyboard_id       linked keyboard identity
  u32     keyboard_serial
  Slot    slot[3]           exactly 3, no count field

Slot:
  u32     channel           that host's Easy-Switch channel on the mouse
  u32     keyboard_channel  that host's channel on the linked keyboard; 0xFFFFFFFF = none
  String  host_id           "" = empty slot
  u8      enabled
```

Each `u8` flag is a boolean, 0 or 1.

| Status | Detail |
|---|---|
| [CONFIRMED: decrypted capture] | Field order and widths. 61 real bodies parse with zero residue and re-encode byte-identical. `devid`/`serial` equal the DeviceData wrapper's. The header `channel` equals the sender's channel. |
| [CONFIRMED: decrypted capture + UI toggle] | Meaning of `on`, `ctrl_key`, `copy_paste` and `keyboard_link`: toggling each setting in the peer's UI flipped exactly that byte. |
| [INFERRED] | `drag_drop` and `hot_corners`: labels come from field order in the peer's on-disk config, not from individual toggles. |
| [INFERRED] | `keyboard_id`/`keyboard_serial` identify the linked keyboard (they match the peer's stored keyboard identity). |
| [CONFIRMED: live interop] | Slot `channel` is that host's Easy-Switch slot on the shared mouse. It matches the channel the host advertises in discovery (ch. 4), and crossings switch to it. |
| [OPEN] | Slot `enabled`: always 1 in observations, including the empty slot. Its effect is unknown. [INFERRED: recommendation] Preserve it unchanged when pushing (§5.6.4) and do not let it change crossing or presence; this may be deferred until its meaning is tested. |
| [CONFIRMED: decrypted capture] | An empty slot has `host_id = ""`, `keyboard_channel = 0xFFFFFFFF`, `enabled = 1`, and a **real** `channel`: the remaining unused channel (2 when the hosts are on 0 and 1). |
| [CONFIRMED: decrypted capture] | Bodies were seen in which two slots carried the literal host id `"--remove-from-flow"` (with `keyboard_channel = 0xFFFFFFFF`) while keeping their real `channel` (ch. 8 §8.8). Meaning beyond removal [OPEN]. |
| [CONFIRMED: decrypted capture] | A slot `channel` of `0xFFFFFFFF` was never seen: every slot, named, empty or removed, carried 0, 1 or 2. Only `keyboard_channel` uses `0xFFFFFFFF`. |

### 5.6.1a Locating hosts in the arrangement

One rule, used everywhere in this spec (geometry §5.6.2 and ch. 6 §6.4, the push §5.6.4,
presence and removal ch. 8 §8.8):

- A slot **names a host** when its `host_id` is non-empty and is not `"--remove-from-flow"`.
  Empty and removed slots name no host, whatever their `channel`.
- **Our own entry** is the slot whose `host_id` equals our own host id (exact byte comparison).
  A peer's entry is the slot whose `host_id` equals that peer's host id (the one from its Hello,
  ch. 3). The `channel` field is never used to find an entry.
- If two slots carry the same host id, use the first (lowest index) and treat the arrangement
  as conflicting (report it; do not push a correction for that host). [INFERRED: never seen]
- A host's **arrangement index** is the array position (0..2) of its entry.
- Our own host id can never equal `""` or `"--remove-from-flow"`; a client MUST refuse to use
  either as its host id.

| Status | Detail |
|---|---|
| [CONFIRMED: live interop] | Locating ourselves by host id gave correct presence, removal and push behaviour in every test, including when our entry carried the wrong `channel` before the push corrected it. |
| [INFERRED] | Native peers' edge geometry is consistent with locating entries by `channel`. The two rules agree whenever every named entry has a distinct channel and our entry carries our own channel; §5.6.4 makes that true, and ch. 6 §6.10 forbids duplicate channels. Until our push has been applied, a native peer may compute geometry from a wrong channel. |

### 5.6.2 Geometry

The slot's array position is its place in the arrangement. Hosts are located by host id
(§5.6.1a): `k` = our arrangement index, `j` = the peer's.

| `layout` | Array order | Peer at index j, self at index k |
|---|---|---|
| `"horizontal"` | 0 = leftmost … 2 = rightmost | j > k → cross own **right** edge; j < k → **left** |
| `"vertical"` | 0 = top … 2 = bottom | j > k → cross own **bottom** edge; j < k → **top** |

- Horizontal: [CONFIRMED: live interop]. A client that derives its exit/entry edge this way, and
  re-derives it on every SettingsPacket, crosses correctly in both directions, including after the
  peer swapped slot order.
- Vertical: seen on the wire [CONFIRMED: decrypted capture]; the edge rule is [INFERRED: static,
  not crossed live].
- Corner layout strings (`"left-top"`, `"left-bottom"`, `"right-top"`, `"right-bottom"`, apparently
  for diagonal two-host placement) are [INFERRED: static]. Their geometry is [OPEN]. A receiver
  that does not understand a layout should not cross (no peer on any edge), but MUST keep the
  session, presence tracking and the §5.6.4 push working. [INFERRED: recommendation; corner and
  vertical crossing may be deferred by an implementation]

### 5.6.3 Sending and receiving

- The peer sends its current arrangement right after the device-connect exchange, and again on
  every change in its UI (layout, order, flags, add/remove host). [CONFIRMED: decrypted capture]
- `counter` increases on changes. The same value is re-sent on reconnect, or when nothing changed.
  [CONFIRMED: decrypted capture: monotonic sequence with repeats]
- A receiver MUST store the latest arrangement and re-derive everything that depends on it
  (geometry, its own presence) each time one arrives. [CONFIRMED: live interop]
- **Removal.** No unpair packet exists. A host that was in an earlier SettingsPacket on this
  session and is missing from a later one has been removed. The peer then closes the session.
  The removed host should forget that peer and stop dialing it (ch. 8). [CONFIRMED: live interop]
  A host that has *never yet* appeared is not removed; it is still being added. [INFERRED]
- Device settings (buttons, DPI, scrolling) never travel in any session packet. Changing them
  produced no traffic. [CONFIRMED: decrypted capture] They are stored on the device itself (ch. 7).

### 5.6.4 Pushing a corrected arrangement

Any peer may send a SettingsPacket to the others; peers are equals and a receiver applies the
newest arrangement it gets, whoever sent it. The test client pushes once per session to correct
its own entry, and only if needed:

1. Take the most recently received body unchanged, except for the edits below. The header
   `devid`/`serial`/`channel` stay as received.
2. In our own entry (located by host id, §5.6.1a), set `channel` to our own Easy-Switch
   channel (ch. 7 §7.5.1). If we have no entry, do not push.
3. Set `copy_paste = 0` and `drag_drop = 0` (posture, §5.4).
4. `counter = (counter + 1) mod 2^32`.
5. Send it wrapped as in §5.3 (wrapper `channel` = our own channel).

[CONFIRMED: live interop] The peer accepted this, applied the flags, and saved our slot's channel
to its stored arrangement.

[CONFIRMED: live interop, macOS peer] Beyond the edits above, the macOS peer also applied
pushes from the Linux peer (counter + 1 each) that changed only:
- the `layout` (horizontal and vertical); its Flow screen and crossing edges followed;
- the order of the named entries (whole slot records moved);
- the group flags `ctrl_key` and `keyboard_link` (pushing a different linked keyboard identity
  is untested);
- this client's own `keyboard_channel`.

Two pushes 2 s apart (counters 24 and 25) were both taken. The receiving peer sent no acknowledgement and
no SettingsPacket in reply, only flow traffic. After a reconnect it re-sent the pushed body with
the same counter.

Test coverage: against a Windows peer, only the edits in steps 2–3 above (own `channel`,
sharing flags) were pushed and kept. Layout, order and group-flag edits were tested against a
macOS peer only. [INFERRED: Windows applies them the same way, since peers are equals]

[OPEN] What the peer does with a pushed counter that is not greater than its current value, or
with conflicting pushes from two peers. Corner layouts (§5.6.2) were never sent. Senders should
change only what they must.

## 5.7 After PromoteConnection

What the test client does, verified to work [CONFIRMED: live interop]:

| Step | Dir | Packet |
|---|---|---|
| 1 | I→R | `HeartbeatPacket` (first frame, seq = `initiator_seq0`; then every 1 s) |
| 2 | I→R | DeviceData(`ClientDeviceConnectPacket`) after about 1 s |
| 3 | R→I | DeviceData(`ServerDeviceConnectPacket`) |
| 4 | R→I | DeviceData(`SettingsPacket`), often twice in quick succession |
| 5 | R→I | GlobalData(`SetOwnerPacket`), GlobalData(`ClipboardUpdatePacket`), as state dictates |
| 6 | I→R | DeviceData(`SettingsPacket`), corrected per §5.6.4, if needed |

In the logged sessions, ServerDeviceConnect is the first non-heartbeat frame from the responder,
and SettingsPacket follows it. [CONFIRMED: decrypted capture; a few log segments start mid-session]

The four larger session-keyed frames that appear about 60 ms after Promote between two real peers
(§3.2) fit an immediate exchange of: ClientDeviceConnect, ServerDeviceConnect, and a SettingsPacket
in each direction. [INFERRED: sizes and order only; that capture cannot be decrypted]

## 5.8 Carriage of flow-control packets

`InitiateFlowPacket` and `SetCurrentHostPacket` (layouts in ch. 6) travel exactly like
ClientDeviceConnect: each is the plaintext payload of a device-key inner frame, inside a
DeviceDataPacket whose `channel` is the sender's own channel (§5.3.1), inside a session frame.
[CONFIRMED: decrypted capture (inbound) and live interop (outbound)] `SetOwnerPacket` travels in
a GlobalDataPacket (§5.4). [CONFIRMED: decrypted capture]

## 5.9 Vectors (synthetic)

Synthetic values: device devid `0x00021234`, serial `0xDEADBEEF`; we are `"hostB"` on channel 0,
and the peer is `"hostA"` on channel 1. Device key and key id are from §2.1.

HeartbeatPacket, client form (`t0 = 0x0000019A2B3C4D5E`, `t1 = 0`):
```
46415253 1f 4865617274626561745061636b6574 0001 2d
  0b 686f737442  0000019a2b3c4d5e  0000000000000000
```
Same values in the possible native 16-byte form (§5.2, unverified):
```
46415253 1f 4865617274626561745061636b6574 0001 21  0000019a2b3c4d5e 0000000000000000
```

ClientDeviceConnectPacket (channel 0):
```
46415253 33 436c69656e74446576696365436f6e6e6563745061636b6574 0001 25
  00021234 deadbeef 00000000 0b 686f737442
```

The same packet as an inner device-key frame: iv `000102…0b`, random = `aa`, no session header
(plaintext = `01 00 aa` ‖ the Serializable above):
```
4056912cd3911486235c1816468fb59f47ba87c36b0e2096d7a9b85bde9cad36 0000005a
000c 00000036 0010
000102030405060708090a0b
8979e5c94e5d2ccabbff05e9c66e803e7180751c340f238690874b6e032f1012855c917e5bf4b14a21f6d71efd6135db
6f92602358e4
565804ca1b23c0c3fdcd00dd3cee01f1
```

…wrapped in a DeviceDataPacket (wrapper channel 0, chunk 1/1, Buffer endianness 2, length =
read 0 / write = 126). The body length `8602` is a 2-byte SizeT, 161; `fd` is 126:
```
46415253 21 446576696365446174615061636b6574 0001 8602
  00021234 deadbeef 00000000  03 03
  02 fd 01 fd 21 44656661756c74416c6c6f6361746f72
  <the 126-byte inner frame above>
```

SettingsPacket: header channel 1, counter 7, horizontal, flags on=1 keyboard_link=1 (others 0),
keyboard `0x00025678`/`0xCAFEF00D`. Slots: hostB@0 (no keyboard), hostA@1 (keyboard channel 1),
and an empty slot at channel 2. That places hostB to the left of hostA, so hostB crosses its right
edge to reach hostA:
```
46415253 1d 53657474696e67735061636b6574 0001 a3
  00021234 deadbeef 00000001 00000007 15 686f72697a6f6e74616c
  01 00 00 00 00 01
  00025678 cafef00d
  00000000 ffffffff 0b 686f737442 01
  00000001 00000001 0b 686f737441 01
  00000002 ffffffff 01            01
```
(Body is 81 bytes. The empty slot's `host_id` is the single byte `01`, an empty String.)

GlobalDataPacket from hostA carrying `SetOwnerPacket("hostA", 1, "hostA", 1)` (plain inner, no
inner frame):
```
46415253 21 476c6f62616c446174615061636b6574 0001 83
  0b 686f737441  03 03
  02 49 01 49 21 44656661756c74416c6c6f6361746f72
  46415253 1d 5365744f776e65725061636b6574 0001 1d 0b 686f737441 01 0b 686f737441 01
```

## 5.10 Open items

- Canonical HeartbeatPacket body (two-i64 native form vs. `host_id`-prefixed), the meaning of
  its fields, and the largest safe heartbeat interval.
- Multi-chunk DeviceData/GlobalData reassembly.
- Clipboard content transfer (beyond `ClipboardUpdatePacket`).
- Settings: the meaning of `enabled`, `hot_corners`/`drag_drop` labels (inferred), the
  `"--remove-from-flow"` placeholder, corner-layout geometry, the meaning of the header
  `channel`, and how counters and simultaneous pushes from two peers conflict.
