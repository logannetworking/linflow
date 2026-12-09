# 4. UDP discovery

Evidence: offline decryption of every UDP datagram in a set of captures (native steady state,
native first-time setup, native "add a computer" scans, test-client sessions) and live
interop tests by the test client.

Discovery tells peers that share an input device that they are present on the LAN. It carries
no session data and does not itself open a TCP connection. A discovery datagram from a peer in
the client's peer table gives the moment and address for a dial; the table decides whether to
dial (ch. 3 §3.1, ch. 8 §8.5). When a client should start or stop sending is ch. 8.

## 4.1 Ports and transport

| Port (UDP) | Use | Status |
|---|---|---|
| 59870 | Broadcast discovery. Broadcast `InitiateDiscovery` and `Beacon`, plus unicast `Ping`. | [CONFIRMED: decrypted capture] |
| 59871 | Unicast discovery. `InitiateDiscovery`, `Beacon` and `Ping` sent to individual addresses. | [CONFIRMED: decrypted capture] |

- Native peers **send** from an ephemeral source port and **address** the fixed ports above.
  Replies go to a fixed port (§4.4), never to the source port. [CONFIRMED: decrypted capture]
- A client must listen on **both** 59870 and 59871, with broadcast reception enabled.
  [CONFIRMED: live interop. The client binds both ports and receives on both.]
- Implementations use exactly 59869 (TCP), 59870 and 59871 (UDP). No other ports were ever
  seen on the wire. [CONFIRMED: capture] Whether a deployment can move these ports is [OPEN].
- Broadcasts go to the subnet's directed broadcast address (e.g. `x.y.z.255`). [CONFIRMED:
  capture] Behaviour with several network interfaces is [OPEN] (§4.4).

## 4.2 Encryption

- One encrypted frame (§2.3) per datagram, under the **device master key** (§2.1), with the
  device `key_id` in the frame header. [CONFIRMED: decrypted capture]
- Discovery frames carry **no session header**: plaintext `flags` = 0. [CONFIRMED: decrypted
  capture, every discovery datagram] Deflate was never seen.
- A small fraction of native datagrams carried the expected device `key_id` but did not
  authenticate under the device key. [CONFIRMED: capture] [OPEN: cause. It may be a stale key
  for the same devid/serial, since `key_id` depends only on those two values (§2.1).]
  Receivers must drop any datagram that fails authentication, silently and without side
  effects. [INFERRED]

## 4.3 Packet bodies

Each payload is one Serializable (§1.5). All integers are big-endian. [CONFIRMED: decrypted
capture. Every observed body is consumed exactly, with no trailing bytes.]

```
InitiateDiscoveryPacket v1 body (13 bytes):
  u32     devid
  u32     serial
  u32     channel
  u8      flag

BeaconPacket v2 body:
  u32     devid
  u32     serial
  u32     channel
  String  host_id
  u8      flag
  u16     port          UDP discovery port (see table)

PingPacket v2 body:          (same layout as BeaconPacket)
  u32     devid
  u32     serial
  u32     channel
  String  host_id
  u8      flag
  u16     port          TCP session port (59869)
```

| Field | Meaning | Status |
|---|---|---|
| `devid`, `serial` | The shared device identity: the same values used to derive the device key (§2.1). The same values appear in all three packet types. | [CONFIRMED: decrypted capture] |
| `channel` | The sender's Easy-Switch slot on the shared device (0-based). | [CONFIRMED: capture. Hosts on slots 0 and 1 send 0 and 1.] The value a native adding peer stores for a newly added peer is taken from that peer's `channel`. [CONFIRMED: live interop] |
| `host_id` | The sender's host identity: the string it shows in the peer list and uses as `host_id` in the TCP handshake (ch. 3). | [CONFIRMED: live interop. A Ping's `host_id` became the stored peer name.] Equality with the handshake `host_id` is [INFERRED]. |
| `flag` (Ping) | "Force". When it is 1, the receiver records the sender as a discovered peer even if that peer is not new (§4.5). | [CONFIRMED: live interop. A Ping with flag 0 from an unknown host did not surface it in the native add-a-computer list. The same Ping with flag 1 surfaced it at once.] |
| `flag` (Beacon) | When it is 0, the receiver answers (Pings) only if `host_id` matches the host it already stores for that `channel`. When it is nonzero, that check is skipped. | [INFERRED: static] |
| `flag` (Initiate) | Not known. | [OPEN] |
| `port` (Beacon) | The UDP port the Beacon is **addressed to**: 59870 in Beacons sent to :59870, 59871 in Beacons sent to :59871. Receivers send their Ping to this port (§4.4). It is never the TCP port. | [CONFIRMED: decrypted capture for native senders. CONFIRMED: live interop for a client: 3 Beacons to :59870 with `port = 59870` and 3 to :59871 with `port = 59871` were each answered by a native Ping to that same port, and none to :59869.] |
| `port` (Ping) | Always 59869. This is the sender's TCP session port. | [CONFIRMED: capture for the value] [INFERRED for the meaning] |

Observed flag values: native peers send `flag = 0` on all three packets in steady state, and
`flag = 1` while a user has the native "set up / add a computer" flow open. [CONFIRMED: capture
correlation] A Ping's flag equals the flag of the Beacon it answers, and a Beacon's flag equals
the flag of the InitiateDiscovery it answers. [INFERRED: consistent with every capture; not
checked one pair at a time] A client that sent 1 in every InitiateDiscovery and Beacon, and
copied the Beacon's flag into its Pings, was added, reconnected and removed normally.
[CONFIRMED: live interop]

Sender rule: copy the flag of the packet being answered (Beacon ← InitiateDiscovery,
Ping ← Beacon). [INFERRED: mirrors native peers] For a client's own InitiateDiscovery, 1 is the
tested value and 0 is what native configured peers send in steady state; either is acceptable.
Whether flag-1 packets from an already-added client make it reappear in a native "add a
computer" list is [OPEN]; a test would open that list on a native peer while the client sends
flag-1 Beacons and Pings and check whether the client is offered again. Ch. 8 §8.4 relies on the
copy rule to tell an add from a reconnect.

## 4.4 Exchange pattern

```
  A (searching)                                   B
  InitiateDiscovery  --bcast :59870 / ucast :59871-->
                     <--Beacon (bcast :59870, ucast :59871)--
  Ping (ucast to B, port = Beacon.port) -------------->
  (B does the same with A's Beacons, so pings flow both ways)
```

1. **InitiateDiscovery is the only proactive packet.** [INFERRED: static. Consistent with all
   captures in which both sides are visible.] A native sender transmits one copy to the
   broadcast address on :59870 and one unicast copy on :59871 to each address in a target set.
   [CONFIRMED: capture] [OPEN: how the unicast target set is built. Captures show unicasts to
   other peers on the same LAN and to addresses on other subnets.]
2. **Beacon is only a response** to a received InitiateDiscovery. [INFERRED: static. In
   steady-state captures each host sends one Beacon set per InitiateDiscovery it receives.] A
   native responder sends the set as a broadcast to :59870 plus unicasts to :59871, as in step 1.
   [CONFIRMED: capture] Answering with a single unicast Beacon to the initiator's IP, on the port
   the InitiateDiscovery arrived on, also works: the native peer Pinged back. [CONFIRMED: live
   interop]
3. **Ping is the response** to a received Beacon. It is unicast to the Beacon's source IP, at
   UDP port `Beacon.port`, one Ping per Beacon accepted. [CONFIRMED: capture correlation, both
   native-to-native and native-to-client] No response to a Ping has been seen. [INFERRED]
4. A host ignores **any** discovery packet (InitiateDiscovery, Beacon or Ping) whose `channel`
   equals its own channel. Every discovery packet carries the sender's slot, and no two hosts
   share a slot on one device, so this drops the host's own looped-back broadcasts (which it
   receives, because it listens on the broadcast ports) without needing to know its own IP
   addresses. [CONFIRMED: live interop. A client filtering this way, with no IP filter, ignored
   its own broadcasts and still found, dialed and joined its peer. Native peers apply the same
   check to Beacons: INFERRED]

**Beacon `port` rule.** Senders MUST put the UDP port the Beacon is addressed to (59870 or
59871) in `Beacon.port`, as native peers do. [CONFIRMED: live interop. A client doing so got
one native Ping per Beacon at that port (§4.3).] A Beacon carrying 59869 instead made the native
peer send Pings to UDP :59869, where nothing listens, plus some to :59870. [CONFIRMED: capture]
[OPEN: why :59870 was also used; it may have been that Beacon's source port.]

## 4.5 Receiver rules

On each datagram, a receiver:

1. Looks up the frame `key_id`. If it is not the key of a locally paired device, it drops the
   datagram silently. [INFERRED: static] (A client paired with one device knows exactly one
   `key_id`.)
2. Decrypts the datagram (§4.2) and dispatches on `(type_name, version)` (§1.5). It ignores
   unknown types. [INFERRED]
3. Requires `devid` and `serial` to equal the device's values, for all three types. Otherwise
   it rejects the packet as malformed. [INFERRED: static] (An early client that sent the wrong
   serial was ignored by native peers, which fits this rule. No receiver-side log confirms the
   cause.)
4. For Beacon and Ping, also requires `channel ≤ 2`. [INFERRED: static] Values 0, 1 and 2 were
   all accepted. [CONFIRMED: live interop]
5. Should ignore its own datagrams, which come back through the broadcast. [INFERRED. The same
   `channel` check in §4.4 rule 4 covers this.]

Effects:

| Received | Effect | Status |
|---|---|---|
| InitiateDiscovery | Send a Beacon set (§4.4 step 2). | [INFERRED: static; matches capture] |
| Beacon | If `Beacon.channel` ≠ own channel and the `flag`/`host_id` check (§4.3) passes, send a Ping. The Beacon only shows that the peer is alive. It does not add the peer to the peer list. | [INFERRED: static] |
| Ping | Processed only if `flag` = 1 or `host_id` equals the host already stored for `Ping.channel`; otherwise ignored. If processed and `host_id` differs from the stored host, record the sender as a discovered peer (on a native host this puts it in the add-a-computer list). Then apply the dial rule (ch. 8 §8.5). A Ping whose channel equals the receiver's own is not processed. | [CONFIRMED: live interop for flag = 1 surfacing an unknown host] [INFERRED: static for the rest] |

No account, cloud or login check exists anywhere on this path. [CONFIRMED: live interop. An
unregistered client was surfaced and added on a native host with the device key as the only
credential.]

## 4.6 Timing

No acknowledgements and no retransmission: discovery is periodic and stateless. [CONFIRMED:
capture]

| Behavior | Observed | Status |
|---|---|---|
| InitiateDiscovery period, native, steady state | about 3 s. Some hosts show occasional pauses of 13–18 s. | [CONFIRMED: capture] |
| InitiateDiscovery period, native, while setup is open | about 5 s | [CONFIRMED: capture] |
| Beacon response delay | under 50 ms | [CONFIRMED: capture] |
| Ping response delay | under 50 ms | [CONFIRMED: capture] |
| Client InitiateDiscovery period that worked with native peers | 2 s | [CONFIRMED: live interop] |
| Peer-liveness timeout (how long without packets before a peer counts as gone) | — | [OPEN] |

Native peers also send InitiateDiscovery soon after a peer disconnects. [INFERRED: static; the
periodic sending above hides it in captures] When to begin and end sending is ch. 8.

## 4.7 Vectors (synthetic)

Device devid `0x00021234`, serial `0xDEADBEEF`. Keys and `key_id` are from §2.1.

InitiateDiscovery, channel 0, flag 1:
```
46415253 2f 496e697469617465446973636f766572795061636b6574 0001 1b
00021234 deadbeef 00000000 01
```

Beacon from `"hostB"`, channel 1, flag 1, addressed to :59870:
```
46415253 19 426561636f6e5061636b6574 0002 2b
00021234 deadbeef 00000001 0b 686f737442 01 e9de
```

Ping from `"hostA"`, channel 0, flag 1, TCP port 59869:
```
46415253 15 50696e675061636b6574 0002 2b
00021234 deadbeef 00000000 0b 686f737441 01 e9dd
```

The InitiateDiscovery above as a datagram: device key §2.1, iv `000102…0b`, random = `aa`, no
session header (119 bytes):
```
4056912cd3911486235c1816468fb59f47ba87c36b0e2096d7a9b85bde9cad36 00000053
000c 0000002f 0010
000102030405060708090a0b
8979e5c94e5d2cd6b1fd05f8c17bb03e4380651a1816289a8cb45e5d09290f77f047905949c27dd341b469f1fd6134
86e6266d458ee51f9e1ea827d8493022
```
(The last line is the tag.)

## 4.8 Open items

- Meaning of `flag` in InitiateDiscovery. Whether Beacon and Ping flags are strictly copied from
  the packet they answer.
- How a native host picks its :59871 unicast targets, and its multi-interface behavior.
- Why a native peer also Pinged :59870 when `Beacon.port` was 59869.
- Cause of the device-`key_id` datagrams that fail authentication.
- Peer-liveness timeout. Maximum `host_id` length (ch. 1 §1.2 gives a tolerant bound).
- Whether a deployment can move the ports.
- Whether flag-1 packets make an already-added client reappear in a native peer's add list (§4.3).
