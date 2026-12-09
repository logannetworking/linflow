# Flow-compatible LAN protocol — interoperability specification

Specification of the LAN protocol spoken by Logitech Options+ "Flow", written so an independent
implementation can interoperate with it. This document is the **only** channel between the
analysis side (which has studied the original software) and the implementation side (which has
not).

**License.** This specification is licensed CC-BY-4.0; `vectors/` is CC0-1.0 (texts in
`../LICENSES/`). Implementations may use any license.

## Clean-room rules

**The spec MAY contain** (functional facts needed for interoperability):
- Wire formats: message layouts as field order, widths, byte order, encodings, value ranges.
- On-wire identifiers that must match byte-for-byte (type-name strings, magic numbers, ports).
- Cryptographic algorithms, parameters, key/nonce derivations, and their inputs.
- Protocol behavior: message sequences, state machines, timeouts, error handling as observed.
- File / config formats that must be read or written for interop.
- Device protocol (HID++) features and calls used.
- Synthetic test vectors (fake keys/ids only).

**The spec MUST NOT contain:**
- Decompiled or disassembled code, pseudo-code transliterated from it, or function addresses.
- Internal object layouts (in-memory offsets, vtables, class hierarchies, function structure)
  or internal names that never appear on the wire.
- Statements about the original software's internals (its static defaults, logging, code
  paths). Behaviour is stated as what a peer does on the wire or on the device.
- Real device keys, identifiers, serials, captured secrets, or account data.
- Provenance pointers to analysis-side files. Those are kept outside `spec/`.
- Logitech trademarks/branding beyond what is needed to name the interop target.

**Public references.** Structures from the public thekogans libraries (GPL-3.0) and the public
Solaar HID++ library (GPLv2-or-later) may be described and cited freely: the spec takes
functional facts from them (values, field names, behaviour), never code, so their licenses do
not bind an implementation. Where the spec names them, it is for reference only.

**The implementation side** builds only from this directory, public standards (RFCs, NIST),
public thekogans and Solaar source, public HID++ documentation, and black-box testing against
real peers. It never sees the analysis side's notes, captures or test code.

## Evidence labels

Every normative statement carries one of:

| Label | Meaning |
|---|---|
| **[CONFIRMED]** | Verified against live traffic or a live interop test (decrypt/accept succeeded). Qualifiers: `decrypted capture` (seen in decrypted traffic between real peers or toward the test client), `live interop` (a test client did it against a real peer and the peer's observable reaction is stated). |
| **[INFERRED]** | Consistent with evidence but not independently verified, or a recommended tolerant behaviour. Implement tolerantly. |
| **[OPEN]** | Unknown. Implementations must not depend on a guess; flag for testing. |

`[INFERRED: static]` marks a rule taken from analysis of the original software and not yet seen
on the wire. It is stated only as expected peer behaviour.

## Terms used as evidence

- **real peer / native peer**: a computer running the original vendor software.
- **one implementation**: native peers on different operating systems interoperate with each
  other in one group, so they follow the same protocol rules. This spec does not distinguish
  them, and a client MUST treat every peer the same. Where live behaviour varied between
  peers, the spec says "some peers" and the client handles every observed variant.
- **peers are equals**: there is no owner. The peer with the lower Easy-Switch channel dials
  the peer with the higher channel (ch. 8 §8.5). Every peer keeps the shared arrangement
  (SettingsPacket, ch. 5 §5.6) in sync: an edit is the latest body with the change applied and
  `counter` + 1, pushed to every connected peer, and a receiver applies the newest arrangement
  it gets, whoever sent it.
- **adding peer / removing peer**: the peer on which the user opened "add a computer" (ch. 4,
  ch. 8 §8.4) or removed a computer (§8.8). These name where the user acted, not a role.
- **the test client**: an independent Linux client used for black-box testing. "The test client
  did X and the peer accepted it" reports behaviour observed while that client interoperated
  with real peers. It is black-box evidence of what peers accept, **not** a requirement to copy
  the test client; where it matters, the normative rule is stated separately.

## Chapters

| # | File | Topic | Status |
|---|---|---|---|
| 1 | `01-encoding.md` | Primitive encodings, Serializable envelope | Draft |
| 2 | `02-framing-and-crypto.md` | Device key, encrypted frame, session key derivation | Draft |
| 3 | `03-session-handshake.md` | TCP :59869 Hello / Promote / DHEParams | Draft |
| 4 | `04-discovery.md` | UDP discovery: InitiateDiscovery, Beacon, Ping | Draft |
| 5 | `05-session-packets.md` | Heartbeat, Settings (arrangement), DeviceData, GlobalData | Draft |
| 6 | `06-flow-control.md` | InitiateFlow, SetCurrentHost, edge semantics | Draft |
| 7 | `07-hidpp.md` | HID++ features used (0x0003, 0x0021, 0x1814, 0x1815) + forbidden calls | Draft |
| 8 | `08-lifecycle.md` | Pairing, configured vs unconfigured, unpair | Draft |
| 9 | `09-user-facing.md` | User-facing capabilities a UI can build on (non-normative) | Draft |
| A | `vectors/vectors.json` | Machine-readable synthetic test vectors (hex strings), one object per chapter section; the same values appear inline in ch. 1–8 | Draft |
