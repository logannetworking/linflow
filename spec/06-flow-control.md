# 6. Pointer and keyboard handoff ("flow")

Evidence: the decrypted session log of ch. 5 (InitiateFlow, SetCurrentHost, SetOwner and Settings
packets from a real peer) and live crossings in both directions between the test client and a
real peer.

## 6.1 Core model

**The pointer is never streamed over the network.** No packet carries pointer motion, deltas
or button events. [CONFIRMED: decrypted capture: no such packet type was seen in any
session.]

The input device is shared. It is paired with several hosts, one per Easy-Switch **channel**
(the device's host slot, index 0..n-1). Exactly one host receives its input at a time: the
host whose receiver is on the device's current channel. In this chapter that host is the
**holder**. A crossing means the holder tells the device to switch to the target host's
channel with HID++ feature 0x1814 `SetCurrentHost(index)` (ch. 7). After that, the device's
native HID input arrives at the target through that host's own receiver and OS input stack.
[CONFIRMED: live interop. Input arrived natively on Linux after a switch, and on the peer after
a Linux-issued switch.]

The LAN session (ch. 3, ch. 5) does three things:

1. It tells the peers **where** on the edge the pointer crossed, so the side that receives the
   pointer can place its cursor there (§6.3).
2. It lets the side that does **not** hold the device ask the holder to switch (§6.5.1).
3. It carries the arrangement that maps screen edges to peers (§6.4; wire format in ch. 5).

A Linux host that holds the device can cross to a peer without any LAN session. It only has
to issue the 0x1814 switch. [CONFIRMED: live interop] The cursor then appears wherever the
peer's OS last left it. Proportional placement needs the session.

Terms used below:

| Term | Meaning |
|---|---|
| channel / slot | Easy-Switch host index on the shared device. This is the value passed to 0x1814. |
| own channel | The channel of the local host's receiver on the shared device. |
| holder | The host the device is currently switched to. |
| edge code | `u32`: 0 = Left, 1 = Right, 2 = Top, 3 = Bottom |
| complement | Left↔Right, Top↔Bottom |

## 6.2 Transport of the control packets

All packets in §6.3 and §6.5 travel as the **inner** packet of a `DeviceDataPacket` on an
established session (wrapping, inner device-key frame and fragment fields: ch. 5). The inner
frame carries no session header. [CONFIRMED: decrypted capture]

The **third `u32` of the DeviceDataPacket header** is the sender's **own channel**, and it is
load-bearing for flow (§6.5.1). A sender MUST put its own channel there on every DeviceData
packet it sends. [CONFIRMED: live interop. The native peer's inbound DeviceData packets always carry
its own channel, and a Linux sender that put the wrong value there broke the crossing.]

A session MUST have completed the device-level connect exchange (ch. 5:
`ClientDeviceConnectPacket` → `ServerDeviceConnectPacket`) before the peer will hand off to it.
[CONFIRMED: live interop. Without it the peer stayed "disconnected" and never handed off.]

`SetOwnerPacket` (§6.6) does not use DeviceData. It travels in a `GlobalDataPacket`.

## 6.3 InitiateFlowPacket

A Serializable (§1.5) with type `"InitiateFlowPacket"`, version 1. The body is 8 bytes, in
wire order:

| # | Field | Type | Meaning |
|---|---|---|---|
| 1 | `edge` | u32 BE | The **sender's own exit edge** (edge code). |
| 2 | `position` | IEEE-754 binary32, **big-endian** | Normalized crossing position along that edge, from 0.0 to 1.0. |

| Item | Status |
|---|---|
| Body size and field order | [CONFIRMED: decrypted capture, 8-byte bodies in 81 packets] |
| `position` is a big-endian float | [CONFIRMED: decrypted capture. Every value decodes into [0, 1] (e.g. `3eabc61c` = 0.3355, `3f800000` = 1.0). Little-endian decoding gives nonsense.] |
| `edge` is the sender's exit edge, not the receiver's entry edge | [CONFIRMED: decrypted capture matched against the arrangement. With the sender at the right of the receiver it sent 0 (Left). After the native peer swapped the order it sent 1 (Right).] |
| Codes 2/3 (Top/Bottom) | [INFERRED] Not seen in traffic (vertical layouts were never crossed). |
| Axis of `position` | Left/Right edge: vertical position (y ÷ height). Top/Bottom edge: horizontal (x ÷ width). [CONFIRMED: live interop for Left/Right. Proportional landing works in both directions. INFERRED for Top/Bottom.] |
| Reference rectangle for normalizing (whole virtual desktop or the monitor that owns the edge) | [OPEN] What native peers use. The test client normalizes over the bounding box of the whole desktop; it was tested only with monitors of equal height, where both choices agree. |
| Rule for implementations | [INFERRED: recommendation] Sender: normalize over the desktop bounding box along the edge's axis (y ÷ desktop height for Left/Right). Receiver: map `position` over its own desktop bounding box, then, if that point is not on a visible monitor along the entry edge, move it to the nearest visible pixel of that edge. Placement is optional (§6.5.1 step 6) and a mismatch only shifts where the cursor appears. |
| 0.0 = top/left end | [INFERRED] Consistent with live landings; not measured separately. |

**Receiver behavior:**
- Clamp `position` to [0, 1]. If it is not finite, ignore it for placement, but still answer
  the packet (§6.5.1). [INFERRED: defensive]
- Enter at the **complement** of `edge`, at `position` along it.
- Reply as in §6.5.1 every time an InitiateFlow arrives.

**Repeats:** a holder can send several InitiateFlow packets for what the user experiences as a
single crossing. Bursts of 2–5 were observed, 1–3 s apart. [CONFIRMED: decrypted capture]
Whether these are retries while the holder waits for completion is [INFERRED]. A sender that
switches to the wrong channel re-sends without end (§6.5.1). Receivers MUST be idempotent:
answer every packet and place the cursor at most once per crossing (§6.7).

Vectors (synthetic, complete plaintext Serializable):

```
InitiateFlow(edge=1 Right, position=0.25):
46415253 25 496e697469617465466c6f775061636b6574 0001 11  00000001 3e800000

InitiateFlow(edge=0 Left, position=0.5):
46415253 25 496e697469617465466c6f775061636b6574 0001 11  00000000 3f000000
```

## 6.4 Which edge leads to which peer

**Which edge was hit** is a local matter. It is the outer boundary of the local desktop that
the pointer pressed against, and the arrangement plays no part in it. [INFERRED: consistent with
live behavior]

**Which peer is behind an edge** comes from the shared arrangement (the `SettingsPacket`,
ch. 5). It has a layout string and a fixed array of 3 host entries. Entries are located by
host id (ch. 5 §5.6.1a): our arrangement **index** `k` is the position of the entry carrying our
host id, and a peer's index `j` is the position of the entry carrying that peer's host id. The
peer's `channel` in its entry is the 0x1814 index used to reach it (§6.5.2). With `k` and `j`:

| Layout | `j > k` | `j < k` |
|---|---|---|
| `"horizontal"` (index 0 = leftmost) | peer is reached through our **Right** edge | **Left** edge |
| `"vertical"` (index 0 = top) | **Bottom** edge | **Top** edge |

| Item | Status |
|---|---|
| Horizontal rule | [CONFIRMED: live interop and decrypted capture. Swapping the order on the native peer flipped the edge code it sent and the edge Linux must use.] |
| Vertical rule | [INFERRED: static] |
| Corner layouts (`"left-top"`, `"right-top"`, `"left-bottom"`, `"right-bottom"`) | [OPEN] The geometry is not specified. Implementations should treat these as "no peer on any edge" until it is verified. |
| Entries that name no host (empty or `"--remove-from-flow"` host id, ch. 5 §5.6.1a) | Unused. They are never a peer, although they keep a real `channel`. [CONFIRMED: decrypted capture for the form; the rule is ch. 5 §5.6.1a] |
| We have no entry | No edge leads anywhere; do not cross. [INFERRED] |
| Peers that are not currently connected | [INFERRED: recommendation] Only cross to a peer that is present: it has a live session, or at least sent a discovery datagram within the last 10 s. Switching the device to an absent host strands it there until the user presses the Easy-Switch button. A crossing without a session still works but cannot send InitiateFlow (§6.1). What native peers do in this case is [OPEN]. |

The arrangement can change at any time. Any peer may reorder or switch between horizontal
and vertical, and each change arrives as a new `SettingsPacket`. Implementations MUST
re-derive the edge→peer map from the latest arrangement and not cache it from configuration.
[CONFIRMED: live interop]

Before any arrangement has arrived in this run, use the last arrangement received in an earlier
run (persisted, ch. 8 §8.2), and failing that a statically configured edge→channel mapping.
Replace either as soon as a SettingsPacket arrives. [INFERRED: implementation choice; the test
client does this and the first SettingsPacket of each session replaced it]

## 6.5 Crossing sequences

### 6.5.0 Knowing whether we hold the device

No packet says who holds the device, and a host cannot query the device while it is switched
away (ch. 7 §7.1). A client tracks the holder role from local events instead.
[INFERRED: recommendation; the rules below match what the test client did in every live crossing]

| Event | Conclusion |
|---|---|
| A HID++ request to the shared device on our receiver succeeds (e.g. 0x1814 fn 0) | We hold it. |
| Input from the shared device arrives on our receiver | We hold it. |
| We sent 0x1814 `SetCurrentHost` to another channel (§6.5.2) | We no longer hold it. |
| An `InitiateFlowPacket` arrives from a peer | That peer holds it (only a holder sends InitiateFlow). We do not. |
| We answered an InitiateFlow and the device's input then arrives on our receiver | We hold it. |
| Startup with the device unreachable | We do not hold it. |

Rules that depend on the role:
- Only start a flow-out (§6.5.2) while we hold the device. An edge hit caused by another local
  pointing device while we do not hold the shared one is not a crossing. Checking the source
  device of the pointer events is the simplest test. [INFERRED]
- An inbound InitiateFlow is always answered (§6.5.1), whatever we believe.
- An inbound SetCurrentHost is acted on only while we hold the device **and** have sent an
  InitiateFlow that is still waiting for a reply (§6.5.3). A client that switches at once on
  flow-out (§6.5.2) is never in that state, so it ignores every SetCurrentHost.

**Asymmetry between the two directions.** A native holder sends InitiateFlow and **waits** for
the receiver's SetCurrentHost before it switches, and it uses the reply's DeviceData wrapper
channel as the target (§6.5.1). A client acting as holder may instead switch **at once**, before
any reply, to the channel it already knows from the arrangement (§6.5.2), and ignore the reply.
Both were tested live against a real peer and interoperate. [CONFIRMED: live interop] The
native peer answers either kind of InitiateFlow with SetCurrentHost, so a receiver never needs
to know which kind of holder sent it.

### 6.5.1 Peer holds the device → Linux ("flow in")

| # | Actor | Action |
|---|---|---|
| 1 | Holder (peer) | The pointer hits the holder's edge that faces Linux. The holder applies its own gates (e.g. Ctrl). |
| 2 | Holder → Linux | `DeviceData{own channel = holder's channel}(InitiateFlowPacket{edge = holder's exit edge, position})` |
| 3 | Linux → Holder | `DeviceData{own channel = **Linux's channel**}(SetCurrentHostPacket{host})` (§6.5.3) |
| 4 | Holder | Sends HID++ 0x1814 `SetCurrentHost(<own-channel field of the DeviceData from step 3>)` to the device. |
| 5 | Device | Switches to Linux's receiver. Native input now reaches Linux. |
| 6 | Linux | Places the cursor at the complement of `edge`, at `position` (§6.7). |

The crucial fact is that the holder switches the device to the **own-channel field of the
DeviceData wrapper** of the reply. It does **not** use the `host` field inside
`SetCurrentHostPacket`, and the switch target is not set by the arrangement, by
`ClientDeviceConnectPacket`, or by the holder's stored configuration.
[CONFIRMED: live interop. With the wrapper field set to the holder's own channel, the device
switched for about 100 ms, then reverted, and the holder kept re-sending InitiateFlow. With the
wrapper field set to Linux's channel, the cursor landed on Linux and stayed. Setting `host` to
0, 1 or 2 changed nothing.] [INFERRED: static, agrees.]

Consequences:
- Linux MUST know its own channel before it answers. Resolve it as in ch. 7 §7.5.1 (device read
  while the device is on this host, else the persisted value, else configuration). The answer
  is sent while the peer holds the device, so it can never be read from the device at that
  moment.
- If the wrapper names a channel the device is not paired to, the switch fails and the holder
  keeps re-sending InitiateFlow. [INFERRED]

Step 6 is optional for correctness. Without it the pointer appears wherever Linux last left it.

### 6.5.2 Linux holds the device → peer ("flow out")

Linux has the device on its own receiver, so Linux issues the switch itself.

| # | Actor | Action |
|---|---|---|
| 1 | Linux | Detects that the pointer pressed an outer desktop edge (§6.8). Resolves the peer behind it (§6.4). Stops here if there is no peer, or a gate fails (§6.8). |
| 2 | Linux | Reads the cursor position and computes `position` along that edge (§6.3). |
| 3 | Linux → Peer | `DeviceData{own channel = Linux's channel}(InitiateFlowPacket{edge = Linux's exit edge, position})` |
| 4 | Linux | HID++ 0x1814 `SetCurrentHost(peer's arrangement channel)` to the device, without waiting for a reply (the device leaves at once). If keyboard follow applies, the same to the keyboard (§6.9). |
| 5 | Peer → Linux | `DeviceData{own channel = peer's channel}(SetCurrentHostPacket{host = peer's own channel})`. Linux ignores it (the switch has already happened). |
| 6 | Peer | Places its cursor at the complement edge, at `position`. |

| Item | Status |
|---|---|
| Steps 3–4 in this order, then a proportional landing on the peer | [CONFIRMED: live interop] |
| The arrangement `channel` of a peer equals the 0x1814 index that reaches it | [CONFIRMED: live interop] |
| Step 5 reply and its `host` value | [CONFIRMED: decrypted capture. The peer's reply carried `host` = the peer's own channel, and so did its wrapper.] |
| Sending InitiateFlow before the switch, rather than after | [INFERRED] The tested order. The other order was not tested. After the switch Linux can no longer reach the device, but the session still works, so either order may be fine. |

### 6.5.3 SetCurrentHostPacket

A Serializable with type `"SetCurrentHostPacket"`, version 1. Body:

| # | Field | Type |
|---|---|---|
| 1 | `host` | u32 BE |

[CONFIRMED: decrypted capture, 4-byte body]

- **When sending** (as the reply to an InitiateFlow): set `host` to the sender's **own channel**.
  This matches what native peers send. [INFERRED: it matches the native reply in §6.5.2 step 5.
  The holder ignores the value anyway, per §6.5.1.]
- **When receiving while holding the device and waiting for a reply to our InitiateFlow**
  (§6.5.0): switch the device to the **own-channel field of the DeviceData wrapper**, not to
  `host`. [CONFIRMED for native holders, §6.5.1. It is INFERRED that another holder should do the
  same; the native peer's reply carries the same value in both fields, so either works with it.]
- **Otherwise** (not holding, or already switched as in §6.5.2): ignore the packet.
  [CONFIRMED: live interop, ignoring it after an immediate switch works]

Vector (synthetic): `SetCurrentHost(host=0)`
```
46415253 29 53657443757272656e74486f73745061636b6574 0001 09 00000000
```

## 6.6 SetOwnerPacket

A Serializable with type `"SetOwnerPacket"`, version 1. It is carried directly (not encrypted
again) as the Buffer payload of a `GlobalDataPacket` (ch. 5). Body in wire order:

| # | Field | Type | Observed |
|---|---|---|---|
| 1 | `host_a` | String | the sender's host id |
| 2 | `flag_a` | u8 | 1 |
| 3 | `host_b` | String | the sender's host id |
| 4 | `flag_b` | u8 | 1 |

[CONFIRMED: decrypted capture, layout and observed values, 28 packets] Observed only from the
holder: once right after a `SettingsPacket` early in a session, and in one stretch roughly
every 6 s.

The meaning of the fields and the rules for when to send it are [OPEN]. Both host fields
always named the sender, so they were never told apart. A Linux implementation that never sends
SetOwner and ignores the ones it receives has full bidirectional crossing. [CONFIRMED: live
interop] An implementation MUST still parse it and MAY ignore it.

Vector (synthetic, host `"hostA"`):
```
46415253 1d 5365744f776e65725061636b6574 0001 1d  0b 686f737441 01 0b 686f737441 01
```

## 6.7 Placing the cursor on arrival (Linux side)

After answering an InitiateFlow (§6.5.1):

1. Entry side = the complement of the received `edge`. Equivalently, it is our edge that faces
   the sender in the arrangement (§6.4); the two agree in every capture. [CONFIRMED: decrypted
   capture for horizontal]
2. Target point: along the entry side at `position`, scaled to the same reference rectangle
   used for sending (§6.3), and moved **inward** a few pixels from the edge. The test client
   uses 2 px. The inset keeps the arrival from looking like an edge hit.
3. Move the pointer at most once per crossing. Ignore repeated InitiateFlow packets (§6.3) that
   arrive within about 1.5 s of the last placement. [CONFIRMED: live interop. Moving the pointer
   on every repeat trapped it at the edge.]
4. A failed placement MUST NOT affect the session or the reply.

Platform requirement: the implementation needs a way to put the system pointer at an absolute
desktop position. If the platform allows only relative pointer injection (some Wayland
compositors), a closed loop works: read the cursor position, inject the remaining relative
offset, and repeat until the cursor is within a couple of pixels. This absorbs pointer
acceleration. [CONFIRMED: live interop. It converges in a few iterations, in under a second.]
How to do this is up to the implementation.

## 6.8 Edge detection and gating (Linux side)

Requirements for the flow-out trigger:

- **Event source:** pointer pressure against an **outer** edge of the whole desktop. Seams
  between monitors do not count. Prefer events from the compositor or window system to
  polling. Every edge that §6.4 can produce must be watched (the test client watched only Left
  and Right). [INFERRED: requirement]
- **Holder check:** only while we hold the device (§6.5.0).
- **Ctrl gate:** if the arrangement's "require Ctrl to cross" flag (ch. 5) is set, cross only
  while a Ctrl key is held. If the modifier state cannot be read, do not cross (fail closed).
  [INFERRED: the flag meaning comes from toggling it in the UI (ch. 5). The test client exposed
  the gate as a local option.]
- **Debounce:** at most one crossing attempt per about 1 s. [INFERRED: implementation tuning]
- **No bounce-back** (each of these was needed live, [CONFIRMED: live interop]):
  - After a successful flow-out, ignore edge hits for about 2.5 s.
  - After an edge fires, disarm it until the pointer has moved about 40 px away from it.
    Otherwise a pointer that comes back in sitting on that edge re-triggers at once.
  - After a flow-out, ignore inbound InitiateFlow for about 2.5 s. This is a defensive guard:
    [INFERRED] the decrypted log shows the peer answering with SetCurrentHost, not
    InitiateFlow.
- **Latency:** the switch is a single device write. Find the device handle ahead of time, not
  when the edge fires. [CONFIRMED: live interop. Looking up devices when the edge fired took
  several seconds.]

The timing values above are tuning, not protocol.

## 6.9 Keyboard follow

A linked keyboard can follow the pointer device from host to host. Each is a separate device
with its own Easy-Switch channels.

| Item | Status |
|---|---|
| The arrangement has a "keyboard link" flag, the identity of the linked keyboard, and a `keyboard_channel` for each host entry (ch. 5). It can be -1 (`0xFFFFFFFF`). | [CONFIRMED: decrypted capture, layout. The flag tracked a UI toggle.] |
| No LAN packet for keyboard follow was seen. During a crossing only InitiateFlow, SetCurrentHost and SetOwner appear. | [CONFIRMED: decrypted capture, with keyboard link both off and on] |
| The switching host also sends 0x1814 `SetCurrentHost` to the keyboard. | [CONFIRMED: live interop. A native holder moved both the mouse and the keyboard to the test client's slot with no keyboard-related packet from the client (ch. 7 §7.7).] |
| Flow out from Linux: send 0x1814 to the keyboard right after the mouse when keyboard link is on. Use the target peer's `keyboard_channel` if it is set; otherwise use the mouse channel. | [CONFIRMED: live interop for the mechanism: typing worked on the peer after a flow-out that switched both devices.] [INFERRED for the channel choice: in that test the keyboard and mouse channels were equal, so using `keyboard_channel` rather than the mouse channel is untested.] |
| Flow in to Linux: which keyboard index the native holder uses for Linux (`keyboard_channel` of Linux's entry or the mouse channel) | [OPEN] They were equal in testing. With some peers, Linux announced nothing and the keyboard followed. [INFERRED: recommendation] Keep Linux's `keyboard_channel` as received when pushing (ch. 5 §5.6.4), unless it is UNSET (next row). |
| Some peers leave Linux's `keyboard_channel` UNSET. | [CONFIRMED: live interop] One peer set its own entry's `keyboard_channel` but left Linux's UNSET through 10 or more arrangement updates, also after keyboard link was configured in its UI (which lists keyboards, not per-host channels). Keyboard follow from that peer to Linux began only after Linux pushed its own entry with `keyboard_channel` set to its channel on the keyboard, read from the keyboard with 0x1814 fn 0 while it was on Linux (ch. 7 §7.5.1). Linux → that peer worked without it. Another peer set Linux's entry to 0 itself. **A client MUST fill in its own `keyboard_channel` when it is UNSET and the client knows it**, so keyboard follow works whichever behaviour the peer has. |

Keyboard follow may be deferred: a client that never switches the keyboard still interoperates
for the pointer. [INFERRED: recommendation]

Never send HID++ 0x0021 function 0x20 to either device (ch. 7).

## 6.10 Binding a peer to a channel ("slot announce")

A Linux host announces its own channel in three places. All three should agree:

| Where | Field | Effect | Status |
|---|---|---|---|
| Discovery Ping/Beacon (ch. 4) | `channel` | The adding peer registers the new peer at that channel when it is first added. | [CONFIRMED: capture of native peers advertising their own slot. Live: the adding peer stored Linux at the announced channel.] |
| Arrangement push (ch. 5) | Linux's own entry `channel` | Sets the arrangement index and edge geometry (§6.4). Persisted by the receiving peer. | [CONFIRMED: live interop. The native peer persisted the corrected channel.] |
| Every DeviceData wrapper (§6.2) | own-channel field | **Chooses the switch target for flow in** (§6.5.1). | [CONFIRMED: live interop] |

A duplicate channel in the arrangement (two entries claiming the same channel) made the native peer's
session flap (connect, then close, repeatedly). [CONFIRMED: live interop] Implementations should
never announce a channel that another entry already holds, and should report such a conflict
to the user.

## 6.11 Open items

- Reference rectangle native peers use for `position` on multi-monitor desktops with unequal
  sizes (§6.3; a tolerant rule is given).
- Geometry of corner layouts, and native behaviour for peers that are not connected (§6.4).
- Meaning and send rules of `SetOwnerPacket` (§6.6).
- Which keyboard index is used for a host (`keyboard_channel` or the mouse channel) (§6.9).
- Whether InitiateFlow may come after the 0x1814 switch on flow out (§6.5.2).
- Top/Bottom edge codes in live traffic (§6.3, §6.4).
