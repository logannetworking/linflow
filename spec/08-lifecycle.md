# 8. Peer lifecycle and local state

Evidence: live add, reconnect and removal tests of the test client against a native peer,
the decrypted session log of ch. 5, and captures of native peers' first-time setup and
reconnects.

This chapter says when a Flow-compatible client talks, to whom, and what it must remember
between runs. Packet layouts live elsewhere: discovery in ch. 4, session packets (Heartbeat,
DeviceData, ClientDeviceConnect, SettingsPacket) in ch. 5, InitiateFlow/SetCurrentHost in
ch. 6, HID++ in ch. 7.

## 8.1 Terms

| Term | Meaning |
|---|---|
| **host id** | The String a peer uses for itself in discovery, Hello/Promote (§3.3) and the arrangement (ch. 5). It is how other peers identify a computer. |
| **slot** | The Easy-Switch channel (0..2) of the shared device that a host's receiver occupies (ch. 7). |
| **arrangement** | The SettingsPacket body (ch. 5): layout, behaviour flags and exactly three peer records `{channel, keyboard_channel, host_id, enabled}`. |
| **adding peer** | The peer on which the user opened "add a computer" (§8.4). It is where the user acted, not a role: once added, all peers are equals and keep the arrangement in sync (README, ch. 5 §5.6.4). In every add test the adding peer was a native peer. |
| **configured** | This client has at least one persisted peer (§8.2). |

Scope of what has been demonstrated: a Linux client **joining** an arrangement that a native
peer created, with two hosts in total. [CONFIRMED: live interop] Three-host arrangements and a
Linux client acting as the adding peer were not tested (§8.10).

## 8.2 Local state

The on-disk format is implementation-defined; no peer ever reads it. [CONFIRMED: nothing in
the protocol transfers it]

| Item | Persist? | Used for | Status |
|---|---|---|---|
| Own host id | MUST, stable across runs | discovery, Hello, Promote, ClientDeviceConnect, finding self in the arrangement | [CONFIRMED: live] (see §8.9 for why stability matters) |
| Own slot | MUST persist every successful device read; resolve as in ch. 7 §7.5.1 (override → device → persisted → none, in which case stay silent) | discovery `channel`, DeviceData device-channel field, slot assertion in Settings (ch. 5, ch. 6) | [CONFIRMED: live for the device read] [INFERRED: the rest of the order] |
| Device identity (`devid`, `serial`, key id) | MAY cache; derive from the device (§2.1, ch. 7) | everything keyed by the device key | [CONFIRMED] |
| Device master key | SHOULD NOT persist in plaintext (§2.1) | — | normative policy |
| Peer table, keyed by peer host id: `devid`, `serial`, peer slot, last-seen IP | MUST | configured/unconfigured state (§8.3), whom to dial (§8.5) | [CONFIRMED: live; the test client persists exactly this] |
| Last arrangement received (the SettingsPacket body) | SHOULD persist; MUST be replaced by every received SettingsPacket | edge→peer mapping after a restart, before the first SettingsPacket of the new session (ch. 6 §6.4) | [CONFIRMED: live; the test client persists it and the native peer re-sent the full arrangement at the start of observed sessions (§8.6)] |
| "Seen self in arrangement" per peer (a peer not yet seen is **provisional**, §8.4) | SHOULD | ending the provisional state (§8.4); detecting removal that happened while disconnected (§8.8) | [INFERRED] |

Store the **peer's** slot in the peer table: the `channel` it advertises in discovery, or the
`channel` of its entry (found by host id, ch. 5 §5.6.1a) in the arrangement. [INFERRED; nothing
in the protocol reads this field back]

Before the first arrangement of a run arrives, use the persisted arrangement, else a configured
edge→slot fallback. Once an arrangement arrives, derive everything from that (ch. 6 §6.4).
[CONFIRMED: live]

## 8.3 States

```
              add trigger (§8.4)
 UNCONFIGURED ───────────────────────────────────────▶ CONFIGURED
      ▲                                                   │
      └──────── last peer removed (§8.8) ─────────────────┘
```

| Behaviour | UNCONFIGURED | CONFIGURED |
|---|---|---|
| Listen on the discovery ports (ch. 4) | yes | yes |
| Unsolicited discovery datagrams | **none** | periodic `InitiateDiscoveryPacket` broadcast |
| Answer `InitiateDiscoveryPacket` with a unicast `BeaconPacket` | yes | yes |
| Answer `BeaconPacket` with a unicast `PingPacket` | yes | yes |
| Dial a peer's TCP 59869 | no | yes, configured peers only (§8.5) |

- Native peers that are not configured stay silent and only answer. `InitiateDiscoveryPacket`
  is the only packet sent unprompted; `BeaconPacket` is only ever a reply. [INFERRED: static
  analysis of the native discovery code] A client following the table above was added and
  reconnected normally. [CONFIRMED: live interop]
- Discovery frames are accepted only under the shared device key, with matching `devid`/
  `serial` (ch. 4). [CONFIRMED]
- Broadcast interval: native peers send `InitiateDiscoveryPacket` about every 3 s in steady
  state (ch. 4 §4.6). [CONFIRMED: capture] The test client sent it every 2 s on each discovery
  port, which worked. [CONFIRMED: live interop] Any period from 2 to 5 s is fine. [INFERRED]
  Native backoff, if any, is [OPEN].
- Before the own slot is known (ch. 7 §7.5.1 case 4) the client sends nothing at all, in
  either state. [INFERRED: recommendation]

## 8.4 Being added (started on the adding peer)

The add is started on the adding peer, from the vendor UI ("add a computer"). The client cannot
start it.

The add takes two discovery rounds. The first gets the adding peer's attention while the client is
still UNCONFIGURED (it only answers). The second runs once the client is CONFIGURED and
broadcasting, and gives the adding peer the Ping it needs.

1. **Round 1.** The adding peer broadcasts `InitiateDiscoveryPacket` (flag 1 while its add flow is
   open, ch. 4 §4.3). The UNCONFIGURED client answers with a unicast `BeaconPacket` carrying its
   host id, its slot, `port` = the UDP port the Beacon is addressed to (59870 or 59871, ch. 4
   §4.3), and the flag copied from the InitiateDiscovery. The adding peer answers that Beacon with a
   unicast `PingPacket` to the advertised port. That Ping is the client's **add trigger**
   (step 5). [CONFIRMED: live capture, 2026-12-08: every client Beacon got a Ping from the adding peer on the
   advertised port. CONFIRMED: live for host id, slot and port. INFERRED for copying the flag;
   the test client sent 1]
2. **Round 2.** Now CONFIGURED, the client broadcasts `InitiateDiscoveryPacket` (§8.3). The adding
   peer answers with a `BeaconPacket`, and the client answers that with a `PingPacket` (ch. 4). The
   adding peer records a new computer only after it receives a **Ping** from it; a Beacon alone does
   not show the computer in the adding peer's UI. [CONFIRMED: live; the client only appeared once it
   sent Pings, and a client following these two rounds was added]
   A client may shorten this by also sending a flag-1 `PingPacket` straight to the adding peer as soon
   as the add trigger fires. A flag-1 Ping made the client appear in the adding peer's add UI
   immediately. [CONFIRMED: live interop]
3. The new computer then appears in the adding peer's UI and, once the user accepts it, is placed in
   the shared arrangement and can be rearranged, disabled or removed like a native peer.
   [CONFIRMED: live]
4. The adding peer records the slot this client advertised in discovery as the client's `channel`.
   Advertise the real own slot from the first datagram. [CONFIRMED: live; a wrong advertised
   slot produced a wrongly bound entry]
5. Client side, **add trigger**: a `PingPacket` with `flag = 1` from a host id not in the peer
   table (and not our own). Persist that peer as **provisional** (§8.2), become CONFIGURED and
   dial it (§8.5).
6. In the first session the client asserts its own slot in the arrangement if the received copy
   differs (ch. 5). The native peer stores the asserted value. [CONFIRMED: live; native-side
   state inspected afterwards]
7. The peer stops being provisional the first time a SettingsPacket from it contains our host
   id (ch. 5 §5.6.1a). A provisional peer that has not listed us within 5 minutes, or across
   three sessions, is dropped again (and the client becomes UNCONFIGURED if no peers remain).
   [INFERRED: recommendation]

Why the trigger looks like this. The test client used a weaker trigger, *any* Ping from an
unknown host id, and was added correctly every time. [CONFIRMED: live interop] But a Ping only
shows that the sender heard our Beacon; it does not show that a user is adding us. The flag
makes the difference, assuming flags are copied (ch. 4 §4.3, INFERRED):

- A native peer in steady state sends InitiateDiscovery with flag 0, so our Beacon carries 0.
  A flag-0 Beacon from a host that peer does not store for that channel gets no Ping at all
  (ch. 4 §4.3, INFERRED: static). So a removed or never-added client hears nothing that looks
  like an add.
- A native peer with its add flow open sends flag 1, our Beacon carries 1, and its Ping carries 1.

[OPEN] This rule needs a live test showing: (a) with the native peer's add flow closed, a client that
copies flags receives no flag-1 Ping from it (in particular after being removed); (b) with the
add flow open, it does receive one. Until (a) is shown, the provisional state of step 7 limits
the damage of a false trigger. A client that always sends flag 1 (as the test client did)
loses this discrimination; whether its flag-1 packets also make it reappear in a native add
list is [OPEN] (ch. 4 §4.3).

[INFERRED: weak live evidence] With a client that copies flags, the flag-1 Ping
arrived only while "add a computer" was open, twice: at the first add, and 8 s after a removal.
It did not arrive at any other time, including the unconfigured period after a removal.

### Account and cloud

- The client needs **no vendor account** and no Internet access for any step above, or for
  sessions, flow, or removal. Its only credential is the shared device key. [CONFIRMED: live
  interop; no account on the Linux side; no cloud traffic gates discovery or the handshake]
- On the wire, a native peer accepts device-keyed peers with no account check (above). Any
  account check sits in the adding peer's vendor UI, before the add flow is opened. [INFERRED: static]
- Every native peer tested was signed in to a vendor account. [OPEN: whether a native peer
  with no account can open the add flow at all. An early observation suggests the native service did
  not listen until signed in.] So: the **Linux peer** needs no account; the native **adding peer's**
  account requirement is unknown.

## 8.5 Who dials whom

- The client is the **initiator** (§3.1) toward every configured peer. It dials when a
  discovery datagram carrying a configured peer's host id arrives (a Beacon or a Ping;
  InitiateDiscovery carries no host id) and no session or dial to that address is in progress. The discovery datagram gives
  the address and the moment; the peer table decides whether to dial. [CONFIRMED: live interop]
- The native peer never dialed the client: not while it was being discovered, not after it was
  added and advertising, and not when it advertised a lower slot than the native peer. [CONFIRMED: live,
  negative result over a sustained observation] So a client that only listens on 59869 is
  never connected.
- In a native first-time setup, the **discovered** computer dialed the computer where setup was
  started. In a native reconnect capture, the slot-0 host dialed the slot-1 host. [CONFIRMED:
  native captures]
- **Native dial rule: the lower channel dials.** A native host decides only when it *receives*
  a Ping that passes the §4.5 check (`flag` = 1 or a known `host_id`). If its own channel is
  strictly lower than `Ping.channel`, it dials the Ping's source IP on `Ping.port`
  unless a session or dial to that host id already exists. Otherwise it does not dial
  and expects the Ping's sender to dial it. Who started discovery does not matter.
  [INFERRED: static. Consistent with both native captures above and with the negative result
  above.] Equal channels do not occur (§4.5 own-echo rule).
- Consequences for a client:
  - On slot 0 it is always the dialer; native peers never dial it.
  - On a higher slot, a lower-slot native peer will dial it, so it needs the responder role
    (§3.1, TCP 59869 listener).
  - A peer runs this check only when it receives a Ping from the client, and a Ping is sent in
    reply to a Beacon. So a client that needs to be dialed must run discovery itself
    (InitiateDiscovery → peer's Beacon → client's Ping). [INFERRED: static]
  - To match native behaviour, a client should apply the same rule to Pings it receives:
    dial only if `own channel < Ping.channel`. [INFERRED: recommendation]
- All native peers follow this rule (README: one implementation). [INFERRED: static analysis of
  one platform; peers on other platforms behaved as this spec describes in hours of live
  sessions, though the dial rule itself was not isolated]
- Keep at most one session per peer. [INFERRED: one live session per peer was always observed]
- The responder role (§3.1) for a Linux client was never exercised against a native peer.
  [OPEN] A client may defer it: listening on TCP 59869 is optional, and a client that only
  dials interoperates fully. [CONFIRMED: live interop] If it does listen, it should accept only
  initiators whose `host_id` is in its peer table. [INFERRED: recommendation]

## 8.6 Session start and steady state

After the handshake (ch. 3), in order:

| Step | Ref | Status |
|---|---|---|
| Send Heartbeats from the first session frame on, then keep sending them | ch. 5 | [CONFIRMED: live; without them the native peer closes the session] |
| Send `ClientDeviceConnectPacket` (DeviceData-wrapped); the peer answers `ServerDeviceConnectPacket`; the peer's UI then shows the peer as connected | ch. 5 | [CONFIRMED: live] |
| The native peer sends its current arrangement (SettingsPacket) | ch. 5 | [CONFIRMED: decrypted capture, at the start of most observed sessions] |
| Client asserts its slot (and local policy flags) once per session, only if they differ | ch. 5 | [CONFIRMED: live] |
| The peer on which a change is made (rearrange, layout, flags) sends the arrangement with an incremented counter to every connected peer | ch. 5 | [CONFIRMED: decrypted capture] |
| Flow-in / flow-out | ch. 6 | [CONFIRMED: live] |

The first SettingsPacket of a session sometimes listed this client with `keyboard_channel`
UNSET. A second one followed at once with the same counter and the field filled in. Both list
the client, so both count as "present" (§8.8). [CONFIRMED: decrypted capture] [OPEN: cause]

## 8.7 Reconnect

- When a session ends (peer close, I/O error, decode failure), release the peer and dial again
  on the next discovery datagram from it (§8.5). Do not change state (§8.3). [CONFIRMED: live;
  repeated reconnects against the same native peer]
- Each new connection runs the full handshake with fresh ephemeral values (§3.4), new
  Heartbeats and a new ClientDeviceConnect. [CONFIRMED: live]
- The native service broadcasts discovery again after a peer disconnects. [INFERRED: static
  analysis] The client's own periodic InitiateDiscovery (§8.3) is enough on its own to bring
  the native peer's replies. [CONFIRMED: live]
- Rate-limit redials. If the arrangement has two entries with the same slot, the native peer accepts
  the session, answers ClientDeviceConnect and then closes, every few seconds, forever. The
  test client had no backoff and redialed each time. [CONFIRMED: live connect/close loop]
  [INFERRED: a backoff (e.g. doubling from 2 s to 60 s, reset after a session lasts a minute)
  is harmless for interop]
- A Linux restart is a reconnect: load the peer table, start CONFIGURED, broadcast and dial.
  [CONFIRMED: live; the persisted peer table survived restarts]

## 8.8 Removal (unpair)

There is **no unpair packet**. When the user removes this client on another peer (the **removing peer**):

1. the removing peer sends a SettingsPacket in which no peer record has this client's host id; then
2. the removing peer closes the TCP session.

[CONFIRMED: live and decrypted capture]

Observed form, in a two-host arrangement: **both** named records (the client's and the
removing peer's) had their `host_id` replaced by the literal String `"--remove-from-flow"` and their
`keyboard_channel` set to UNSET (0xFFFFFFFF). `channel` and `enabled` were unchanged, and the
empty third record stayed empty. [CONFIRMED: decrypted capture, several removals] [OPEN: the
form when one peer leaves a three-host arrangement]

[CONFIRMED: live interop] Some removing peers' removal packets had the same record changes,
and also `keyboard_link` = 0, keyboard id and serial = 0xFFFFFFFF/0xFFFFFFFF, and
`copy_paste` = `drag_drop` = 1. After a re-add, that peer did not turn keyboard link back on
until the user re-enabled it in its UI. (The synthetic "removed" vector below keeps the header fields
unchanged; receivers must not depend on either form.)

Client as the removing peer (two-host form): push the removal form above, then leave the close
to the other peer for a few seconds, and close only if it hasn't. [CONFIRMED: live interop] A
native receiver closed the session itself about 0.3 s after the push, without sending anything
back, and dropped the client from its group. When the client closed at once after the push, the
native peer kept the client listed, shown as disconnected.

Client rule:

- Track "present" per session: some peer record's `host_id` equals this client's host id
  (ch. 5 §5.6.1a), whatever its `channel`. A record whose host id was replaced by
  `"--remove-from-flow"` does not count.
- If a SettingsPacket arrives with this client absent after it was present **in the same
  session**, the client has been removed. Delete the peer from the peer table, close the
  session yourself (do not wait for the removing peer), and do not dial that peer again until a new add
  (§8.4). If no peers remain, become UNCONFIGURED and go silent. [CONFIRMED: live; the
  test client does this]
- If the client is absent from a session's first SettingsPacket, do **not** count it as
  removal. During an add, the adding peer may send an arrangement before the client is placed in it.
  [INFERRED]
- Removal while disconnected: the test client missed it and kept redialing. [INFERRED: a client
  that persisted "seen self" (§8.2) can treat "absent from the first SettingsPacket after an
  earlier session where it was present" as removal] [OPEN: not tested]
- The peer record's `enabled` byte ("disable" in the native UI) is not removal: the record
  and the session stay. [CONFIRMED: live interop] It stops crossing into that computer (ch. 5
  §5.6.1); the client counts the record for presence as usual.

Vectors (synthetic SettingsPacket **bodies**, layout per ch. 5; devid `0x00021234`, serial
`0xDEADBEEF`, header channel 1, keyboard id `0x00024321`/`0xCAFEBABE`, client `"hostL"` on
slot 0, native peer `"hostA"` on slot 1):

```
present (counter 7):
  00021234 deadbeef 00000001 00000007 15 686f72697a6f6e74616c
  01 00 00 00 00 01  00024321 cafebabe
  00000000 00000000 0b 686f73744c 01
  00000001 00000001 0b 686f737441 01
  00000002 ffffffff 01 01

removed (counter 8):
  00021234 deadbeef 00000001 00000008 15 686f72697a6f6e74616c
  01 00 00 00 00 01  00024321 cafebabe
  00000000 ffffffff 25 2d2d72656d6f76652d66726f6d2d666c6f77 01
  00000001 ffffffff 25 2d2d72656d6f76652d66726f6d2d666c6f77 01
  00000002 ffffffff 01 01
```

`"hostL"` is in the first body and in no record of the second, so the client stands down.

## 8.9 Identity stability and duplicates

- Native peers identify computers by host id and slot. Advertising a different slot under the same
  host id created a **second** entry for the same computer instead of updating the first.
  [CONFIRMED: live] Persist both values and never change them silently. Do not derive the host
  id from anything that may change (e.g. DHCP hostname) without the user knowing.
  [INFERRED: a changed host id shows up at native peers as a different computer]
- Two arrangement entries with the same slot make the native peer close the session in a loop
  (§8.7). The fix is on the native peer (remove the stale entry in its UI). No LAN message from the client is known to
  do it. [CONFIRMED: live] [OPEN: a client-side fix]
- The slot the client advertises must be one the shared device is really paired to on this
  host's receiver, or a peer's switch to it fails (ch. 6, ch. 7). [INFERRED]
- Writing this host's slot label at startup (0x1815, ch. 7) is cosmetic. It is not part of
  pairing. [CONFIRMED: live]

## 8.10 Limits and out of scope

- **Device settings** (buttons, DPI, scrolling) are not part of the LAN protocol. Changing them
  on a peer produced no session traffic. They live on the device and in each host's local
  configuration (ch. 7). [CONFIRMED: live, no packets observed] Any vendor-account backup of
  them is unrelated to Flow interop. Out of scope.
- **Clipboard / drag-and-drop** (GlobalData, ch. 5) is a policy choice. The test client forces
  both off in the arrangement it asserts. [CONFIRMED: live; the native peer persisted the change]
- At most three hosts per arrangement (three fixed peer records, ch. 5). [CONFIRMED: wire
  layout]
- Not achieved or not tested: a Linux client acting as the **adding peer** (creating an
  arrangement, adding a native computer); being dialed by a native peer (§8.5); three-host
  arrangements; more than one native peer in one arrangement. [OPEN]
- The OS label a native peer shows for this client is not taken from the arrangement or the device
  slot records. [OPEN: its source (ch. 7)]

## 8.11 Open items

- [OPEN] Native `InitiateDiscoveryPacket` backoff, if any (§8.3; the steady-state interval is
  known, ch. 4 §4.6).
- [OPEN] Whether a flag-1 Ping can arrive when no add is in progress and wrongly re-add a
  removed client; the live test needed is in §8.4.
- [OPEN] Whether the adding peer needs a vendor account to start an add (§8.4).
- [OPEN] Live confirmation of the lower-channel dial rule (a client on a slot above a native
  peer being dialed), the same rule on other platforms, and a Linux responder role (§8.5).
- [OPEN] Removal form in three-host arrangements; detecting removal while offline (§8.8).
- [OPEN] Whether a disabled native peer still crosses out to other computers (§5.6.1).
- [OPEN] Cause of the UNSET-then-filled `keyboard_channel` at session start (§8.6).
- [OPEN] A client-side way to clear duplicate same-slot entries on a native peer (§8.9).
