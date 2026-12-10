<!-- SPDX-FileCopyrightText: The linflow contributors -->
<!-- SPDX-License-Identifier: MPL-2.0 -->
# Release checklist (live tests)

Unit tests and spec vectors run in CI. This list covers what only real hardware and real peers
can show. Run it before tagging a release, against at least one Windows or macOS peer running
Options+, with the release package installed. Record the results in the release notes.

Watch the log while testing: `journalctl --user -u linflowd -f` (add `RUST_LOG=debug` through
`systemctl --user edit linflowd` for detail).

## Setup

- [ ] **Clean install.** On a user that has never run linflow (no `~/.config/linflow`,
  `~/.local/state/linflow`): install the package, open linflow from the app menu. The service
  starts; the window shows it waiting for the mouse.
- [ ] **Device access.** With the receiver replugged after install, `linflowd probe` prints one
  `Flow-capable` device, its `key_id`, and `slots N (this host is slot M)` with M this
  computer's channel. `getfacl /dev/input/event*` grants the user only the Logitech mouse and
  keyboard nodes.
- [ ] **Key check.** With the mouse switched here once, `linflowd listen --secs 20` ends with
  `OK: the device key matches your peer's.`
- [ ] **Add.** "Add a computer" in Options+ (or in linflow): this computer appears in Options+;
  the log shows `listed in arrangement`. Clipboard and file sharing show as off.
- [ ] **Cached key.** Switch the mouse to the peer, restart the service: it reconnects without
  the mouse (`using cached device key`).

## Flow

- [ ] Cross Linux → peer at the top, middle and bottom of the shared edge: the pointer lands at
  the matching height, no bounce back.
- [ ] Cross peer → Linux likewise: the cursor arrives 2 px inside the matching edge.
- [ ] Swap the order (in linflow, then in Options+): the edges swap on both sides.
- [ ] Vertical layout: crossing through top and bottom edges works both ways.
- [ ] **Hold Ctrl to cross**, toggled in linflow and in Options+: both sides follow; crossing
  out of Linux needs Ctrl only while it is on.

## Keyboard

- [ ] **Keyboard follows the mouse**, toggled in linflow and in Options+: both sides follow.
- [ ] With it on, the keyboard follows crossings in both directions.
- [ ] The keyboard picker lists the linked keyboard by name, also while it is on the peer.
- [ ] Choosing a different eligible keyboard (needs a second keyboard paired with two or more
  computers): the peer's Options+ shows it, and it follows.
- [ ] After the peer resets the arrangement (re-add, or toggling keyboard link there),
  switching the keyboard to Linux once is enough for it to follow again (log: `pushing
  arrangement with our keyboard slot`).

## Lifecycle

- [ ] Restart the service, reboot, and restart the peer: the session comes back without any
  action.
- [ ] Remove Linux in Options+: the log shows `removed from the arrangement`, then
  `UNCONFIGURED`, and linflow stops sending.
- [ ] Re-adding after a removal works only with "add a computer" open on the peer.
- [ ] **⋮ → Disable** on the peer's box: Options+ shows that computer as disabled and neither side
  crosses to it. The box shows **Enable**; clicking it restores crossing on both sides. Same
  with Linux's own box, and Options+ disable/enable is reflected in linflow.
- [ ] **⋮ → Remove from Flow…** in linflow (group of two, peer connected): after confirming,
  the peer's Options+ no longer lists Linux and drops its Flow group; linflow shows no
  arrangement and stops sending. "Add a computer" works again afterwards.
- [ ] The same with the peer offline: the dialog says it is forgotten here only; linflow goes
  quiet and does not redial it when it comes back.

## GUI and packaging

- [ ] The tray icon follows the mouse (here / elsewhere) and shows "not running" when the
  service is stopped; Start from the tray brings it back.
- [ ] "Start at login" on and off survives logging out and in.
- [ ] Upgrade from the previous release: settings, peers and the cached key are kept; the
  service restarts on the new version.
