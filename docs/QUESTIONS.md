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

14. **§7.7 / §5.6.1 (keyboard picker, asked 2026-12-09)** The vendor app's keyboard-link
    setting has a dropdown for which keyboard follows the mouse. linflow wants the same picker.
    Blocked until these are in the spec:
    - What decides which keyboards appear in that list? Only those currently connected to that
      computer, or every keyboard it has ever seen, or keyboards known through other computers?
    - Is the list filtered to "Flow-capable" keyboards? If so, by which test: a HID++ feature
      (0x1814 only, 0x0021, something else), the model, or the transport (receiver vs
      Bluetooth)?
    - What happens when the chosen keyboard is paired with another computer in the group but
      not with this one (or this one has never seen it)? Is it listed, greyed out, or hidden?
      And when a peer pushes a `keyboard_id` the receiving computer has never seen?
    - Does each computer fill in its own `keyboard_channel` for a newly chosen keyboard, and
      when (on receipt, on first contact with the keyboard, on next session)? Who clears the
      others' stale values when the keyboard changes?
    - Are `keyboard_id`/`keyboard_serial` derived the same way as the mouse's identity (§7.3:
      0x0003 model id + unit id)? Which model-id word for a multi-transport keyboard (see Q1)?
    - Where does the vendor app get the display name of a keyboard that is not connected to it
      (cached from an earlier connection, a model table, or received from a peer)?
    - Is anything about the picked keyboard sent besides the Settings fields (e.g. a separate
      packet, or a GlobalData entry)?

15. **§7.7.1 (keyboard picker, asked 2026-12-09, follow-up to Q14)** The picker needs three
    facts per local device that the spec does not yet say how to obtain:
    - **Device kind** ("it is a keyboard"). Where does the vendor software get it: HID++ 0x0005
      device type, the receiver's pairing records (Bolt/Unifying registers), the model id, or
      something else? Behind a Bolt receiver the Linux kernel names every device "Logitech USB
      Receiver", so it is no help.
    - **Display name** ("MX Keys"). Same question: 0x0005 name, receiver pairing records, a
      model table shipped with the software, or cached from an earlier connection?
    - **`bus_type` values** in the 0x1815 fn 1 host record (§7.6.2): which value means USB
      cable, receiver and Bluetooth, so the "no slot on USB now / two or more wireless pairings"
      test can be applied. Does `status` distinguish paired from connected?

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

## Live findings, 2026-12-08 (for the analysis side)

Peer: Logi Options+ on **macOS** (the spec's captures are from Windows peers). Linux: KDE Plasma 6
Wayland, Bolt receiver with a Flow mouse (wpid b034) and a linked keyboard (wpid b378). About 4 h of
sessions. Raw logs are local only; nothing below contains secrets.

- **Whole protocol matched a macOS owner.** Discovery (InitiateDiscovery and Beacon with flag 1,
  Beacon port 59870), handshake, ClientDeviceConnect/ServerDeviceConnect, SettingsPacket,
  InitiateFlow/SetCurrentHost, removal: all as specified, no changes needed.
- **Q2 (§8.4, add trigger).** The flag-1 Ping add trigger fired twice, both times with
  "add a computer" open on the Mac: the first add, and 8 s after a removal. It never fired at other
  times, including the 8 s unconfigured window after the removal. Weak evidence that it is safe.
- **Q3 (§5.6.4, non-owner push).** Pushes with counter + 1 that changed only our own entry
  (`channel`, `keyboard_channel`) and forced `copy_paste`/`drag_drop` off were kept. After a
  reconnect the owner re-sent our pushed body unchanged (same counter). No conflicts seen.
- **`keyboard_channel` (§5.6.1, §6.9).** The macOS owner set its own entry's `keyboard_channel` but
  left Linux's UNSET through 10+ arrangement updates, including after keyboard follow was set up in
  its UI (which lists the keyboard, not per-host slots). Keyboard follow Mac → Linux worked only
  after we pushed our own keyboard slot (read from the keyboard, 0x1814 fn 0). Linux → Mac worked
  throughout (we switch the keyboard ourselves). Mouse and keyboard slots were equal (0), so Q8 was
  not exercised.
- **Removal form (§8.8), macOS owner, two hosts.** Both named entries became `"--remove-from-flow"`
  with `keyboard_channel` UNSET, as specified. Also seen in the same packet: `keyboard_link` = 0,
  keyboard id and serial = 0xFFFFFFFF/0xFFFFFFFF, and `copy_paste` = `drag_drop` = 1. After re-adding,
  the owner did not restore keyboard link until it was re-enabled in its UI.
- **Q5 (§5.2, idle close).** Heartbeats every 1 s (client form). One reset by the owner
  ("connection reset by peer") about 4 min into a session, while the mouse was on the Mac; we
  reconnected within 4 s. It happened once in about 4 h. The cause is unknown (sleep, app restart or
  an idle rule).
- **§7 (Bolt, device asleep).** A sleeping device behind a Bolt receiver answers HID++ 1.0 error
  0x04 or not at all, until the user moves it. Waking replies took up to about 1.5 s. Keyboards
  sleep within seconds of the last key press, so a keyboard switch sent while it sleeps appears to
  be lost (a possible cause of slow keyboard follow without Ctrl).
- **0x1815 fn 8 (§7.6.3).** Implemented (kernel version, `os_type` 3), not yet verified live: what
  the macOS peer shows for Linux's OS is still to be checked.
- **Q3 (§5.6.4, non-owner layout/order change), 2026-12-08.** From the GUI we pushed bodies that
  changed only `layout` (horizontal ↔ vertical) and the order of the named entries (whole slot
  records moved, counter + 1). The macOS owner applied them: its Flow screen showed the new layout,
  and crossing followed the new edges (Linux above Mac: Bottom edge). Over the 10 s after each push it
  sent no SettingsPacket or acknowledgement, only flow traffic (SetCurrentHost, InitiateFlow). Two
  pushes 2 s apart (counter 24 then 25) were both taken. Never sent: corner layouts (still [OPEN]).
- **§7.6.2 shorter names, answered live 2026-12-08 (Bolt mouse).** A plain shorter write works:
  our slot went from "Logitech Bolt receiver" (22 bytes) to a 13-byte hostname, read back exactly
  with `name_len` 13, and stayed through flow out/in. No padding or terminator was needed. (Every
  fn 4 long report already NUL-fills the rest of its 14-byte chunk.) The macOS peer's Flow screen
  shows our host id either way, so the slot name is only cosmetic. Still open: the Mac's Options+
  Easy-Switch list kept showing "Logitech Bolt receiver" for that slot afterwards. Options+ may
  label receiver-connected slots itself, or cache the name; we cannot see which. Update, same day:
  the device resets it itself. Clean test: name written and read back, linflowd stopped, the Mac's
  dongle unplugged. The user cycled Easy-Switch 1→2→3→1. A passive hidraw watcher
  (`.dev_scripts/hidpp_watch.py`) saw only receiver connection notifications (0x41) and two
  unsolicited device notifications (feature indices 0x04, 0x08). There was no 0x1815 reply, so no
  host wrote anything. Afterwards the slot read "Logitech Bolt receiver" again. Finding: on every
  reconnect, the device (or receiver) names a receiver-connected slot after the receiver. Local
  policy (maintainer decision): re-apply our name after each flow in. The macOS peer's Easy-Switch
  list then shows it while the mouse is there. Default is now
  `policy.shorter_slot_name = "write"` (maintainer decision).
- **HID++ replies have no request id (§7.1), live 2026-12-08.** After a timeout, the late reply stayed
  queued on the hidraw fd and was taken as the answer to the next call with the same feature and
  function. Seen as: fn 0 reporting 0 hosts, fn 8 error 0x07, one slot's name read under another.
  Fixed by local policy: drain queued reports before each request, and check that 0x1815 fn 1/3
  replies echo the slot and offset requested (§7.6.2).
- **§7.8 device arrival, live 2026-12-08 (Bolt).** The receiver's device-connection notification
  (`10 idx 41 …`, bit 6 of byte 4 set = link down) arrived on every Easy-Switch button press. We
  saw link down on leaving and link up about 0.7 s after returning. The daemon now watches for it
  passively on the receiver node. On link up it re-checks the slot labels, which restores our
  name after the device resets it. On link down it stops assuming we hold the device.
