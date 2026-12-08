# Questions for the analysis side

Gaps found while planning against `spec/`. Each names the spec section and what is blocked.
Answers must come back as spec updates (with evidence labels), not as code or internals.

## Blocking or shaping a milestone

1. **§7.3 (M2)** For a device whose 0x0003 `transport` has several bits set (e.g. Bluetooth +
   receiver), which model-id word goes into `devid`? (Workaround planned: try each word, keep the
   one whose `key_id` matches a received discovery frame.)
2. **§8.4 / §4.3 (M3)** With the owner's add flow closed, can a flag-1 Ping ever reach a client
   that copies flags, in particular right after it was removed? This decides whether
   "flag-1 Ping from unknown host" is a safe add trigger.
3. **§5.6.4 (M5)** Which SettingsPacket fields may a non-owner change and have them stick
   (order, layout, behaviour flags, other peers' slots)? What does the owner do with a pushed
   `counter` that is ≤ its own?
4. **§6.3 (M4)** Which reference rectangle do native peers use to normalize `position` on a
   multi-monitor desktop with unequal monitor sizes: whole virtual desktop or the monitor
   owning the edge?

## Non-blocking (defaults chosen, would like confirmation)

5. **§5.2** Native heartbeat body form, its fields, and the peer's idle-close limit.
6. **§4.6** Peer-liveness timeout native peers use.
7. **§3.6** Native ServerHello / Promote timeouts.
8. **§6.9** Which keyboard index a native holder uses for flow-in to a host whose
   `keyboard_channel` differs from its mouse channel.
9. **§8.8** Removal form when one host leaves a three-host arrangement; any signal for removal
   that happened while the client was offline.
10. **§5.6.1 / §8.8** Effect of the slot `enabled` byte.
11. **§5.6.2** Geometry of the corner layouts.
12. **§6.4** What a native holder does when the peer behind an edge is not connected.
13. **§8.5** Native rule for which configured peer dials on reconnect (relevant only if we ever
    act as responder).

## Answered

- **§5.6.1 / §6.9 `keyboard_channel` (2026-12-08).** The owner fills it in for every host and
  distributes it in the SettingsPacket. UNSET on a named host means the owner hasn't bound that
  host's keyboard; the fix is configuring it on the owner, not a client protocol path. A live capture
  with a VM owner showed Linux's entry set (0). Seen live with a macOS owner: Linux's entry stayed
  UNSET, and the keyboard did not follow Mac→Linux. Linux→Mac worked (we switch it ourselves). Still
  [OPEN]: which machine sends the keyboard's 0x1814 switch on a handoff.
  Decision (2026-12-08): since the macOS owner UI has no per-host keyboard slot, linflowd reads its
  own slot from the keyboard (0x1814 fn 0) and fills its own entry's `keyboard_channel` in its
  push (`policy.assert_keyboard_channel`, default on). Deviates from the §6.9 [INFERRED] advice.
