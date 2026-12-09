# 9. User-facing capabilities (non-normative)

This chapter is **not** part of the wire contract. It lists what the protocol lets a client show
or control, so a UI can be designed against it. Layout, toolkit and wording are entirely up to
the implementation. Requirements in the other chapters still apply; nothing here relaxes them.
Labels refer to the facts each item relies on.

## 9.1 Status

| Item | Source | Notes |
|---|---|---|
| Lifecycle state: UNCONFIGURED / CONFIGURED | §8.3 | "Not set up yet: start *add a computer* on another machine" is the only useful hint while UNCONFIGURED; the client cannot start an add itself (§8.4). |
| Each peer: host id, slot, provisional / added | §8.2, §8.4 | A provisional peer has pinged us but not yet listed us in an arrangement. |
| Each peer: connected / disconnected | ch. 3, §8.6 | A peer is connected while its session is up. |
| Who holds the device now | §6.5.0 | Tracked from local events; may be "unknown" until the first handoff or device read. |
| Own slot and where it came from (override / device / saved) | §7.5.1 | If no source exists yet, tell the user to switch the device to this computer once (§7.5.1). |
| Device in use, and whether it matches the peers | §2.1, §7.3 | A key_id mismatch with a peer's discovery means the peer uses a different device. |

## 9.2 Arrangement

- **View:** the latest arrangement from a SettingsPacket (§5.6): which peers sit on which side,
  and the per-host flags. Our own entry is found by host id (§5.6.1a). [CONFIRMED]
- **Edit:** a client may push a modified SettingsPacket with a higher `counter` (§5.6.4); the
  peer accepted and kept a pushed change. [CONFIRMED: live interop] Any peer may change the
  layout, the order, the group flags and its own entry; a receiver applies the newest
  arrangement whoever sent it (§5.6.4). Conflict behaviour is [OPEN] (§5.6.4). A UI that offers
  editing should show the next arrangement it receives as authoritative.
- The arrangement is persisted locally (§8.2), so edge mapping works straight after a restart.

## 9.3 Crossing behaviour

| Setting | Where it lives | Notes |
|---|---|---|
| Require Ctrl to cross | `ctrl_key` in the arrangement (§5.6) | Shared setting; the local edge handler should honour it (§6). |
| Keyboard follows the mouse | `keyboard_link` (§5.6), ch. 6 §6.9 | |
| Edge debounce / post-switch suppression | local only (§6) | Purely a local tuning knob. |
| Disable crossing out of this computer | local only | Stop reacting to edge hits; sessions stay up. |

## 9.4 Data sharing (security-relevant)

- Clipboard sync and drag-and-drop are the `copy_paste` / `drag_drop` flags in the arrangement
  (§5.6). Turning them on sends clipboard metadata (and possibly content, §5.4 [OPEN]) to other
  computers on the LAN.
- Recommendation: default both **off**, push the arrangement with them off (§5.6.4), and only
  enable them after an explicit user action that explains what is shared and with whom.
  [CONFIRMED: live interop that the peer accepts and keeps them off]

## 9.5 Device identity

- The host name and OS type stored on the device for this computer's slot (§7.6) are what other
  computers display for it. A UI may let the user set the name; writes are only possible while
  the device is on this computer (§7.1).

## 9.6 Leaving and removal

- **Removed by another peer** (§8.8): show it, drop back to UNCONFIGURED if no peers remain.
- **Leave from this side:** dropping a peer from the local peer table and closing its session
  stops this client from reconnecting. Whether the other peer then removes the entry from its
  arrangement is [OPEN]; a UI should say the computer may still be listed on the other side
  until removed there.

## 9.7 Things a UI must not offer

- Any action that sends HID++ 0x0021 function 2 (§7.0), including "reset", "re-pair" or
  "regenerate" buttons. It breaks every pairing of the device.
- Displaying, copying or exporting the device master key or the device identifier (§2.1). They
  are local secrets.
- Any account sign-in: none is needed on this side (§8.4).

## 9.8 Errors worth surfacing

| Condition | Source |
|---|---|
| Own slot unknown (device never seen on this computer) | §7.5.1 |
| Device not reachable on this computer (it is on another slot) | §7.1 |
| Handshake closed by the peer, or session dropped for a sequence error | §3.6, §2.3 |
| Peer uses a different device (key_id mismatch) | §7.3 |
| Removed from the arrangement by another peer | §8.8 |
