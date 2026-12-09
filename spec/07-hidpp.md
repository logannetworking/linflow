# 7. HID++ 2.0 device interface

Evidence: live HID++ access by the test client to a receiver-attached mouse and keyboard,
public HID++ 2.0 documentation, and the public Solaar library (GPLv2-or-later, a
license-compatible public reference, README).

A Flow peer talks to the shared input device (mouse, keyboard) with HID++ 2.0 for three jobs:

1. reading the inputs to the device master key (§2.1): features 0x0003 and 0x0021;
2. moving the device to another host ("flow out"): feature 0x1814;
3. labelling its own Easy-Switch slot (name, OS): feature 0x1815.

This chapter covers only those uses. Everything else HID++ can do (buttons, DPI, battery and so
on) is outside Flow and is not needed for interop. [CONFIRMED: device settings changed on one
peer produced no LAN traffic; they live on the device and are read and written locally]

---

## 7.0 FORBIDDEN: CryptoIdentifier function 2 (RegenerateIdentifier)

> **An implementation MUST NEVER send feature 0x0021, function 2** (function byte high nibble
> `0x2`, i.e. `0x2?` in the request). This is *RegenerateIdentifier*. It replaces the device's
> 32-byte identifier (§7.4). The device master key (§2.1) is derived from that identifier, so
> every peer that paired with the device stops being able to decrypt this host's discovery and
> handshake frames, and this host stops being able to decrypt theirs. All Flow pairings for the
> device break and there is no undo. [INFERRED: from the key derivation in §2.1, which is
> CONFIRMED; it has deliberately never been tested]

Requirements:

- An implementation MUST guard the 0x0021 call path with an allow-list of **functions 0 and 1
  only**, and MUST reject any other function number before anything reaches the transport. A
  generic "send any feature/function" path MUST NOT be able to reach 0x0021 function 2.
- Test harnesses, fuzzers and feature-enumeration tools MUST skip 0x0021 entirely, or limit
  themselves to functions 0 and 1.
- Functions 0 and 1 are read-only and safe. [CONFIRMED: read repeatedly on a live device; the
  derived key went on decrypting live peer traffic afterward]

---

## 7.1 Transport

### Device nodes

On Linux the device is reached through `hidraw` character devices. [CONFIRMED: live, Bolt
receiver] Two attachment modes exist:

| Mode | hidraw node | Device index byte (§7.1.1) |
|---|---|---|
| Behind a receiver (Bolt / Unifying) | the receiver's node; up to 6 paired devices share it | the receiver pairing slot, `0x01`–`0x06` |
| Direct (Bluetooth LE or USB cable) | the device's own node | `0xFF` |

The receiver mode is [CONFIRMED: live]. Direct Bluetooth is [INFERRED: public HID++ docs; not
exercised by this project].

A receiver node carries the reports of every device paired to it. A device that has switched to
another host (§7.5) is still listed in the receiver's pairing table, but it does not answer.
Requests to it time out or return an error. [CONFIRMED: live] **All reads in this chapter
work only while the device is on this host's channel.**

### 7.1.1 Report format

Public HID++ 2.0 framing [CONFIRMED: live, all requests in this chapter]:

| Report ID | Name | Total length | Parameter bytes |
|---|---|---|---|
| `0x10` | short | 7 | 3 |
| `0x11` | long | 20 | 16 |
| `0x12` | very long | 64 | 60 (not needed here) |

```
u8  report_id
u8  device_index        receiver slot 0x01..0x06, or 0xFF for a direct device
u8  feature_index       per-device table index (§7.2), NOT the feature id
u8  function_sw         (function << 4) | software_id
u8  params[…]           zero-padded to the report length
```

- `software_id` (low nibble, 1–15) is chosen by the host, and the device echoes it in the reply.
  Use a non-zero value so replies can be told apart from unsolicited notifications.
  [INFERRED: public docs]
- A request whose parameters fit in 3 bytes may go in a short report. Otherwise use a long
  report. Replies normally come back as long reports (16 payload bytes). [INFERRED: public docs]
- Error reply: `feature_index = 0xFF`, then the echoed `function_sw`, then an error code.
  [INFERRED: public docs]
- Multi-byte integers inside HID++ payloads are **big-endian**. [CONFIRMED: 0x0003 values
  match the live key derivation; 0x1815 version fields per §7.6.3 are INFERRED]

Below, "fn N" means function number N, sent as high nibble `N` of `function_sw`. Some sources
write the whole byte (fn 1 = `0x10`, fn 8 = `0x80`). Response offsets count from the first
payload byte (the byte after `function_sw`).

### 7.1.2 Practical constraints [CONFIRMED: live]

- **Bound every request timeout.** A stale or duplicate handle, or a device that is
  off-channel, never answers. With a multi-second default timeout, one dead handle stalled
  host-switching for about 7 s. Use a short timeout (sub-second) when enumerating devices.
- **Do not probe empty receiver slots.** Enumerate only the slots the receiver reports as paired.
  Each probe of an empty slot costs a full timeout.
- **Resolve once, switch fast.** Find the device and its feature indices once (at startup or
  on demand, off the latency-critical path). A flow-out is then a single write (§7.5.2).
- The same physical device can show up as more than one handle (for example a stale one plus a
  live one). Pick the handle that actually answers 0x1814 fn 0.
- **Replies carry no request id.** A reply that arrives after its request timed out stays
  queued, and is read as the answer to the next request with the same feature index and
  function. Drain queued input reports before each request, and where the reply echoes
  parameters (for example the slot and offset of 0x1815 fn 1/3), check them.
- **Sleeping devices.** A device that has gone to sleep answers HID++ 1.0 error 0x04, or
  nothing, until the user moves or types on it. Waking replies took up to about 1.5 s. A
  keyboard sleeps within seconds of its last key press, so a 0x1814 fn 1 sent to a sleeping
  keyboard can be lost. [CONFIRMED: live, Bolt]

---

## 7.2 Feature lookup (root feature 0x0000)

Feature ids (0x0003, 0x0021, …) differ from the feature *indices* used on the wire. The index
differs from device to device and MUST be looked up, never hard-coded. [INFERRED: public docs;
all live access went through this lookup]

```
Root (feature index 0x00), fn 0 GetFeature:
  request  params: u16 feature_id
  response payload: u8 feature_index   (0 = not supported)
                    u8 feature_type
                    u8 feature_version
```

[INFERRED: public docs; used through a public HID++ library throughout live testing]

Cache the indices per device handle. Look them up again after the device reconnects to this
receiver. [INFERRED]

---

## 7.3 Feature 0x0003 FirmwareInfo: `devid`, `serial`

Only **fn 0 GetEntityCount / device info** is needed. Response payload:

| Offset | Size | Field | Used as |
|---|---|---|---|
| 0 | 1 | entity count | – |
| 1 | 4 | `unit_id` (u32 BE) | **`serial`** (§2.1) |
| 5 | 2 | `transport` (u16 BE; low byte = transport bitmask) | high half of **`devid`** |
| 7 | 2 | first model-id word (u16 BE), called `wpid` in §2.1 | low half of **`devid`** |
| 9 | 4 | remaining model-id words | – |
| 13 | … | extended model id, capabilities | – |

```
serial = unit_id
devid  = (transport << 16) | u16(payload[7..8])
```

[CONFIRMED: the key id and master key built from these values (§2.1) matched live discovery
frames and decrypted them, for a device whose `transport` was 0x0002]

Notes:
- `serial` is the 0x0003 `unit_id`. It is **not** the printed serial number from other
  features. [CONFIRMED]
- Per the public HID++ docs, the transport bitmask says which product-id words follow, in order:
  bit 0 Bluetooth, bit 1 BLE, bit 2 eQuad/receiver (`wpid`), bit 3 USB. Bytes 7..12 hold one
  u16 per set bit, in that order. On the device tested, only one bit was set, so "first word" and
  "the word for the set bit" were the same. **[OPEN]**: for a device with several transport bits
  set, it is unverified whether native peers use the first word (as above), the receiver
  `wpid` word, or something else. An implementation SHOULD verify by checking the derived
  `key_id` against a peer's discovery frame (ch. 4). If the check fails, try each model-id word.
- `devid` and `serial` are also carried as plain fields inside the (encrypted) discovery,
  device-connect and Settings packets (ch. 4, 5). They identify the physical device, not the host.
  [CONFIRMED: decrypted capture]
- **Several Flow-capable devices.** Each device has its own `devid`/`serial` and therefore its
  own device key and `key_id` (§2.1). Flow binds one arrangement to one pointing device (the
  Settings `devid`/`serial`, ch. 5). [CONFIRMED: wire layout] A client SHOULD let the user pick
  the pointing device, MAY default to the only device listing both 0x0021 and 0x1814, and SHOULD
  confirm the choice by matching its `key_id` against a received discovery frame (ch. 4).
  Running one Flow instance per device, or accepting several `key_id`s, is [OPEN]: it was never
  tested. [INFERRED: recommendation; may be deferred]

Vector (synthetic; matches the §2.1 vector):

```
fn0 payload : 03 de ad be ef 00 02 12 34 00 00 00 00 00 00 00
unit_id     = 0xDEADBEEF          -> serial = 3735928559
transport   = 0x0002 ; word0 = 0x1234
devid       = 0x00021234          (135732)
```

---

## 7.4 Feature 0x0021 CryptoIdentifier: the 32-byte identifier

| fn | Name | Request params | Response | Allowed |
|---|---|---|---|---|
| 0 | read, first half | none | payload bytes 0..15 = identifier[0..15] | **yes** |
| 1 | read, second half | none | payload bytes 0..15 = identifier[16..31] | **yes** |
| 2 | RegenerateIdentifier | – | – | **NEVER (§7.0)** |

```
identifier = fn0.payload[0..16] ‖ fn1.payload[0..16]        (32 bytes, raw)
```

[CONFIRMED: the master key from this identifier (hex-encoded per §2.1) decrypts live discovery,
handshake and session-setup frames]

- Every host paired to the same physical device reads the **same** 32 bytes. That shared value
  is the whole trust basis of Flow on the LAN (§2.1). [CONFIRMED: two independent hosts
  derived the same key id]
- If the device does not list feature 0x0021, it cannot take part in Flow. [INFERRED]
- The identifier is secret. Treat it like the master key: never log it, send it, or persist it
  in plaintext. Diagnostic tools SHOULD print a hash fingerprint at most. [normative policy]

Vector (synthetic; device index 0x01, feature index 0x06, software id 0xA):

```
fn0 request : 10 01 06 0a 00 00 00
fn1 request : 10 01 06 1a 00 00 00
fn0 payload : 00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f
fn1 payload : 10 11 12 13 14 15 16 17 18 19 1a 1b 1c 1d 1e 1f
identifier  = 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
```

---

## 7.5 Feature 0x1814 ChangeHost: channel switching

Flow moves a shared device between computers by **switching the device's Easy-Switch host
slot**. It does not tunnel pointer motion over the LAN. Once switched, the device sends native
HID input to the target host's own receiver. [CONFIRMED: live; Linux→Windows and
Windows→Linux crossings]

**Channel numbering.** A Flow "channel" (the `channel` field in discovery and Settings packets,
ch. 4–5, and the target of `SetCurrentHostPacket`, ch. 6) is the device's **0-based 0x1814 host
index**. [CONFIRMED: live; peers switched the device to the slot named by `channel`, and a wrong
`channel` in a peer's arrangement sent the device to the wrong host]

### 7.5.1 fn 0 GetHostInfo

```
request  params: none
response payload:
  u8 nb_hosts        number of Easy-Switch slots
  u8 current_host    0-based slot the device is on now
  u8 flags           [OPEN: meaning; not needed for Flow]
```

[CONFIRMED: live (`nb_hosts = 3`, `current_host = 0` on a 3-slot mouse that was on this host's
slot 0)]

**Learning this host's own channel.** The request only succeeds while the device is on this
host's receiver (§7.1), so a successful read's `current_host` *is* this host's slot.
[CONFIRMED: live interop. The value read matched the slot the native peer then switched to for this
host.] A client resolves its own channel in this order:

1. an explicit user override;
2. 0x1814 fn 0 `current_host`, if the request succeeds now; **persist** the value;
3. the last persisted value;
4. none.

[CONFIRMED: live interop for step 2. Steps 1 and 3 are the test client's resolution order.]
[INFERRED: the order itself] The own channel is
load-bearing (ch. 6 §6.5.1, ch. 8 §8.4), so a client MUST NOT guess it. In case 4 (first run,
device on another host, nothing configured) the client MUST NOT send discovery packets, dial or
answer InitiateFlow until the device arrives on this host (the user presses this host's
Easy-Switch button) and step 2 succeeds; it should tell the user so. [INFERRED: recommendation;
the test client fell back to 0 instead, which is only correct on slot 0] Re-read on every device
arrival (§7.8); if a successful read differs from the persisted value, the new value wins and is
persisted, and the client re-announces it (ch. 6 §6.10). [INFERRED]

### 7.5.2 fn 1 SetCurrentHost

```
request  params: u8 host_index      0-based, must be < nb_hosts
response: none expected
```

- The device leaves this receiver's channel straight away and usually **does not
  acknowledge**. Send it fire-and-forget; do not wait for, or retry on, a missing reply.
  [CONFIRMED: live]
- On the hot path (an edge crossing), send this one write with no GetHostInfo before it. Check
  `host_index` against `nb_hosts` once, ahead of time. [CONFIRMED: live; latency fell from
  ~7.7 s to well under 100 ms]
- If `host_index == current_host`, skip the write. [INFERRED: harmless either way]
- After the switch this host can no longer command the device (§7.1). Getting the device back is
  up to the peer that now holds it (it sends its own SetCurrentHost) or to the user's physical
  Easy-Switch button. [CONFIRMED: live]
- This is an ordinary, reversible action, the same as pressing the Easy-Switch button. It is
  safe to test. [CONFIRMED: live]
- If a write fails on a cached handle, look the device up again (§7.1.2) and do not block the
  caller. [CONFIRMED: live, stale handles happen]

Public HID++ docs also define cookie functions on 0x1814 (fn 2/3). Flow does not use them for
host-to-slot binding. [CONFIRMED: live; slot binding lives in the shared arrangement, ch. 5]

Vector (synthetic; device index 0x01, feature index 0x0A, software id 0xA):

```
GetHostInfo         : 10 01 0a 0a 00 00 00
SetCurrentHost(1)   : 10 01 0a 1a 01 00 00
```

### 7.5.3 Which side issues the switch [CONFIRMED: live]

| Direction | Who sends 0x1814 fn 1 | LAN message involved |
|---|---|---|
| Flow **out** of this host | this host, over its own receiver, when its cursor hits the edge facing the peer | `InitiateFlowPacket` to the peer, for cursor placement (ch. 6) |
| Flow **in** to this host | the peer currently holding the device | this host answers the peer's `InitiateFlowPacket` with `SetCurrentHostPacket`; the peer then switches the device (ch. 6) |

---

## 7.6 Feature 0x1815 HostsInfo: slot name and OS

Each Easy-Switch slot has a **friendly name** and an **OS descriptor**, stored on the device.
The vendor software shows them in its Easy-Switch view. A host can only write the slot it currently
occupies (see each function). The written name was read back from the device. [CONFIRMED: live] If a Linux host never writes
its slot, peers show a stale or "generic" label for it. [INFERRED: the generic label was seen
while the Linux slot held no name of its own]

These labels are **cosmetic**. Flow switching does not depend on them: slot binding comes from
the arrangement (ch. 5), not from 0x1815. [CONFIRMED: live; crossings worked whatever the
labels said]

### 7.6.1 fn 0 GetFeatureInfos

```
response payload:
  u8 capability_flags    bit 0: host names readable; bit 1: host names writable
  u8 (reserved)
  u8 nb_hosts
  u8 current_host        0-based
```

| Status | Detail |
|---|---|
| [CONFIRMED: live] | Byte 2 is `nb_hosts`, not the current host. A 3-slot mouse on slot 0 returned `13 08 03 00`, agreeing with 0x1814 fn 0. |
| [INFERRED] | Byte 3 is `current_host`. It read 0 while the mouse was on slot 0; not yet checked on another slot. |

### 7.6.2 Host names: fn 1, fn 3, fn 4

```
fn 1 GetHostInfo(u8 host_index) -> payload:
  u8 host_index
  u8 status              non-zero = slot paired (see below)
  u8 bus_type            see table below
  u8 (reserved)
  u8 name_len            current name length in bytes
  u8 name_max_len        writable maximum

fn 3 GetHostFriendlyName(u8 host_index, u8 byte_offset) -> payload:
  u8 host_index
  u8 byte_offset
  u8 name_chunk[14]      UTF-8; use min(14, remaining) bytes

fn 4 SetHostFriendlyName(u8 host_index, u8 byte_offset, u8 chunk[≤14])
```

**Slot state, as the vendor software interprets it.** [INFERRED: static, for the vendor's
interpretation] [CONFIRMED: live, for the values seen, listed below]
- **paired** = `status != 0`. `status` does not tell paired apart from connected. Live, paired
  slots read `status = 1` and an empty slot read `status = 0, bus_type = 0`.
- **connected** is not a field. The vendor treats a slot as connected when its index equals
  the device's `current_host` (0x1814 fn 0 / 0x1815 fn 0). Only one slot is ever connected.
- **`bus_type`** is used as-is, with no translation:

| `bus_type` | Meaning |
|---|---|
| 0 | invalid / empty slot |
| 1 | Unifying-style receiver |
| 2 | USB cable |
| 3 | Bluetooth (classic) |
| 4 | Bluetooth Low Energy |
| 5 | BLE Pro: a slot paired through the newer receiver family |

[CONFIRMED: live] A mouse and a keyboard, each paired to two newer-family receivers, reported
`bus_type = 5` on both receiver slots. The mouse's third slot, paired over Bluetooth, reported
4. Values 1 and 3 were not seen. The keyboard-link test in §7.7.1 only needs "2 = USB cable,
any other non-zero = wireless".

Live response bytes beyond the fields above: byte 3 read 1 on every paired slot and 0 on the
empty one [OPEN: meaning]. Byte 5 (`name_max_len`) read 0x18 (24) on every slot.

- Read: call fn 3 with offsets 0, 14, 28, … until `name_len` bytes are collected.
- Write: only when fn 0 capability bit 1 is set. Write `host_index = current_host` (this host's
  own slot) in 14-byte chunks at offsets 0, 14, …, truncated to `name_max_len`. Every chunk
  must get a non-empty reply.
- Be idempotent: read the name first and write only if it differs.

[CONFIRMED: live; a written name read back correctly. The layout agrees with the public Solaar
library.]

[CONFIRMED: live, Bolt mouse] A plain shorter write works: a 22-byte name replaced by a 13-byte
one read back exactly, with `name_len` 13 and no padding or terminator, and survived flow out
and in.

[CONFIRMED: live, Bolt] On every reconnect the device or receiver renames a receiver-connected
slot to "Logitech Bolt receiver", with no host writing (seen with a passive watcher during
Easy-Switch cycling). [INFERRED: recommendation] A client that labels its slot should re-apply
its name after each arrival (§7.8); naming is cosmetic and may be deferred entirely.

The name SHOULD be the host's short hostname (the label before the first `.`). [INFERRED:
matches what peers display]

Vector (synthetic; feature index 0x0B; name `hostA-linux-workstation`, 23 bytes):

```
fn 4 offset 0  : 11 01 0b 4a 00 00 68 6f 73 74 41 2d 6c 69 6e 75 78 2d 77 6f
fn 4 offset 14 : 11 01 0b 4a 00 0e 72 6b 73 74 61 74 69 6f 6e 00 00 00 00 00
```

### 7.6.3 Host OS: fn 7, fn 8

```
fn 7 GetHostOSVersion(u8 host_index) -> payload  (7 bytes)
fn 8 SetHostOSVersion(7-byte record)             (long report)

record:
  u8  host_index
  u8  os_type        1 Windows, 2 Windows Embedded, 3 Linux, 4 ChromeOS, 5 Android, 6 macOS
                     (0 = unknown)
  u8  os_major
  u16 os_minor       big-endian
  u16 os_patch       big-endian
```

[INFERRED: static; the request is the exact inverse of the fn 7 response] [OPEN: live
acceptance of fn 8 and its visible effect. The OS type a Windows peer shows for a Linux host
was still "Windows"/generic after the name was fixed. It is unproven whether that label comes
from this record or from somewhere else, such as a peer-side default]

A Linux client MAY write `os_type = 3` with the running kernel version, for its own slot only,
idempotently (read with fn 7 first). [INFERRED] Because its effect is unproven, fn 8 may be
omitted; nothing in Flow depends on it.

Vector (synthetic; Linux 6.12.3, slot 0):

```
fn 8 : 11 01 0b 8a 00 03 06 00 0c 00 03 00 00 00 00 00 00 00 00 00
```

Other 0x1815 functions (5, 6, 9 and up) are not needed. [OPEN: their purpose]

---

## 7.7 Coupled devices (keyboard follow)

The vendor software can couple a keyboard to a mouse so that the keyboard follows when the mouse changes
host ("keyboard link" in the Settings flags, ch. 5).

- This coupling is **local to the host doing the switching**. That host sends 0x1814 fn 1 to
  the mouse, then to the keyboard. There is no HID++ "follow" feature on the device and no extra
  LAN message. [CONFIRMED: live; a Windows peer moved both devices to the Linux slot with no
  packet from Linux]
- So a client that flows out MUST, when keyboard link is on, send 0x1814 fn 1 to **each**
  coupled device. Send it to the mouse (lead device) first, then the keyboard. [CONFIRMED: live;
  typing worked on the far side after crossing]
- The keyboard's target index is its **own** slot for the peer host. In the arrangement it is the
  peer's `keyboard_channel`, which may differ from the mouse's `channel` (ch. 5). [INFERRED: in
  testing both were equal, so the test client reused the mouse index; use `keyboard_channel` when
  it is set, else the mouse channel]
- The keyboard is a separate HID++ device with its own feature indices and possibly its own
  receiver node. Look it up on its own (§7.2). [CONFIRMED: live, separate handle and feature
  lookup] [INFERRED: receiver sharing varies by setup]
- Keyboard switching must be skippable ("mouse only"). [normative policy]

### 7.7.1 Choosing the linked keyboard (picker)

The vendor UI shows a keyboard picker next to the keyboard-link setting. The choice is stored
in the Settings `keyboard_id`/`keyboard_serial` (ch. 5 §5.6.1).

**Which keyboards are listed.** [INFERRED: static, vendor UI]
- The list is **local**. It is built only from the devices this computer's own vendor software
  knows about. Nothing learned from other computers in the group is merged in. Whether "knows
  about" means "connected now" or "seen before and remembered" was not pinned down. The test
  below does not check the keyboard's own connected state, so remembered devices probably count.
- A device is listed only if **all** of these hold:
  1. It is a keyboard (device kind, not a feature test).
  2. The model is not on the vendor's "keyboard link unsupported" list. That list ships with
     the vendor software as per-model data, not on the device. It is reproduced below.
  3. None of its Easy-Switch slots is **connected over a USB cable** right now.
  4. More than one of its Easy-Switch slots is **paired over a non-USB bus** (receiver or
     Bluetooth).
- So "Flow-capable keyboard" means a multi-host keyboard with two or more wireless pairings. It
  is **not** a test for 0x0021, a test for 0x1814 alone, or a transport type. The per-slot paired,
  connected and bus-type values come from the device's own Easy-Switch host table: 0x1815 fn 1
  per slot, plus `current_host`. See §7.6.2 for how each is derived. In those terms, items 3 and 4
  are: the current slot's `bus_type` is not 2, and at least two slots have `status != 0` and a
  `bus_type` other than 2. [INFERRED: static]
- **Device kind and display name.** The vendor UI takes both from its own device record. The
  device-type and display-name fields there are the ones the vendor's per-model catalogue
  carries for each model id (§7.7.1 exclusion list; same id format). [INFERRED: static] The
  vendor engine can also read HID++ feature 0x0005 (device name and type) and the receiver's
  pairing records. Which source wins for an unknown model was not traced. [OPEN]
- **Client guidance.** Without a catalogue, a client SHOULD:
  - take the device kind from HID++ 0x0005 fn 2 (device type) or from the receiver's pairing
    record (per the public HID++ docs and the Solaar library);
  - take the display name from 0x0005 or the receiver's pairing-record name;
  - cache both while the device is reachable, so the picker can show a device that is currently
    on another host's slot (§7.1.2: its features cannot be read then).

  [CONFIRMED: live] Matching the name reported this way (via the public Solaar library) found
  the mouse and keyboard behind a receiver.

  [CONFIRMED: live] 0x0005 fn 2 returned device type 0 for the keyboard and 3 for the mouse,
  matching the public HID++ docs (0 = keyboard, 3 = mouse).

  [CONFIRMED: live] While both devices were on another host's slot and answered no HID++
  request, the receiver's pairing records still gave the correct kind (mouse/keyboard) and name
  for each. So the pairing record is the source to use for a device that is away.
- If no device qualifies, the list holds one placeholder entry ("no compatible keyboard"). The
  keyboard-link UI is **hidden** unless the list has two or more entries, or one real entry.

**Keyboard-link exclusion list.** [INFERRED: static, from one vendor release; later releases
may add models] The vendor marks exactly these keyboard models as not supporting keyboard link:

| Model | Model id (hex) |
|---|---|
| K480 | `1b33d`, `b33c`, `b330` |
| K600 TV | `6b353` |

The model id appears to be the device's `devid` (§7.3) written in hex, without leading zeros. The
vendor's id for the tested mouse matched its live-derived `devid` digit for digit.
[CONFIRMED: for that one device] [INFERRED: for the ids above] A client SHOULD compare an
exclusion id against `devid`, and also against the bare model-id word (the low 16 bits), because
the transport half may differ between connection paths (§7.3, Q1).

**Selection.** [INFERRED: static, vendor UI]
- Turning keyboard link on with exactly one listed keyboard selects it automatically.
- If the stored `keyboard_id` is empty, the first listed keyboard is shown as selected.
- If the stored `keyboard_id` is **not** in the local list (for example, the keyboard is paired
  only with another computer, or this computer never saw it), it is **not** shown greyed out.
  The picker shows the first listed keyboard, or the placeholder when the list is empty.
- The display name comes from the local device record. A keyboard this computer does not know
  never appears, so the vendor UI never needs a name for it.

**Agent behaviour with a stored keyboard.** [INFERRED: static, vendor engine]
- The engine keeps the linked keyboard as an identity pair, the same shape as the mouse's
  `devid`/`serial` (§7.3). An unset pair is `0xFFFFFFFF`/`0xFFFFFFFF`. This is consistent with
  the removal form seen live (ch. 8 §8.8). [CONFIRMED: decrypted capture, for the unset value]
- On a handoff with keyboard link on, the engine switches the mouse first. Failing to switch
  the mouse is an error. It then switches the keyboard to the peer's `keyboard_channel`.
  - If that peer's `keyboard_channel` is UNSET, it logs "channel not assigned" and skips the
    keyboard.
  - If the keyboard switch fails, it logs the failure and goes on. **A keyboard that is not
    present locally does not break the mouse handoff.** [INFERRED: static; the
    absent-keyboard case was not tested live]
- A client receiving a `keyboard_id` it does not know SHOULD keep it unchanged in pushes and
  SHOULD treat the keyboard as absent for switching. [normative policy]

**Guidance for a client picker.** A client SHOULD list local HID++ keyboards that have 0x1814,
report two or more paired non-USB slots, and are not on the exclusion list. It SHOULD offer
"mouse only" when none qualify. [normative policy]

[OPEN] Whether each computer fills in its own `keyboard_channel` when a new keyboard is chosen,
and who clears stale values. Live behaviour differs by peer OS (ch. 6 §6.9).
[OPEN] Whether the keyboard identity pair uses the same model-id word as the mouse for a
keyboard with several transports (§7.3).
[OPEN] Whether anything about the picked keyboard travels on the LAN besides the Settings
fields. The vendor engine also has account-side "coupled easy switch" requests (follow host,
compatible devices), but their LAN role, if any, was not observed.

---

## 7.8 Summary of calls

| Feature | fn | Purpose | When | Status |
|---|---|---|---|---|
| 0x0000 | 0 | feature id → index | per device, at startup | [INFERRED: public docs] |
| 0x0003 | 0 | `serial`, `devid` | startup, device on this channel | [CONFIRMED] |
| 0x0021 | 0, 1 | identifier → master key | startup, device on this channel | [CONFIRMED] |
| 0x0021 | **2** | **FORBIDDEN** | **never** | §7.0 |
| 0x1814 | 0 | slot count, own slot | startup | [CONFIRMED] |
| 0x1814 | 1 | switch host (flow out) | edge crossing | [CONFIRMED] |
| 0x1815 | 0, 1, 3, 4 | read/write own slot name | startup, best effort | [CONFIRMED] |
| 0x1815 | 7, 8 | read/write own slot OS | startup, best effort | [INFERRED] |

A device that is off-channel at startup is not an error. The key inputs (0x0003, 0x0021) may be
cached from an earlier run, because they do not change unless someone violates §7.0. The 0x1815
labelling SHOULD be retried the next time the device arrives on this host. [INFERRED]

**Device arrival.** When the device switches to this host, a receiver reports it as connected
again (public HID++ docs: a device-connection notification on the receiver). [CONFIRMED: live,
Bolt: the notification (`10 idx 41 …`, bit 6 of byte 4 set = link down) arrived on every
Easy-Switch press, link down on leaving and link up about 0.7 s after returning.] On arrival a client should, off the latency-critical path: look up feature indices again
if the handle changed (§7.2), re-read 0x1814 fn 0 (own channel, §7.5.1, and "we hold the
device", ch. 6 §6.5.0), and retry pending 0x1815 labelling. If arrival notifications are not
available, the first successful request after a failure serves the same purpose. [INFERRED:
recommendation; the test client re-resolved its handle after a failed write, §7.5.2]

## 7.9 Open items

- [OPEN] Which model-id word forms `devid` on multi-transport devices (§7.3).
- [OPEN] Meaning of the 0x1814 GetHostInfo `flags` byte.
- [OPEN] Live effect of 0x1815 fn 8 and where peers get the OS label they show (§7.6.3).
- [OPEN] Name-shortening semantics for 0x1815 fn 4.
- [OPEN] Direct Bluetooth attachment (device index 0xFF) was not tested.
- [OPEN] Several Flow-capable pointing devices on one host (§7.3).
