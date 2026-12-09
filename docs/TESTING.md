# Live test plan (Windows peer)

Build once: `cargo build --release` → binary at `target/release/linflowd`. Run the steps in order;
each one only makes sense if the previous one passed. Add `RUST_LOG=debug` for detail.

Before starting, **press the mouse's Easy-Switch button for this Linux computer**. The device
key can only be read while the mouse is on this host. `linflowd run` then caches it in
`~/.local/state/linflow/device.key` (0600), so later starts work with the mouse elsewhere
(log: `using cached device key`). Delete that file to force a fresh read.

## 1. Probe (M2, read-only HID++)
```
linflowd probe -v
```
Expect: one `Flow-capable` line, then `devid`, `serial`, `key_id`, `ident fp` (a fingerprint,
never the identifier) and `slots 3 (this host is slot N)`. N must be this computer's slot.

## 2. Listen (M2, proves the key)
Leave Options+ running on Windows.
```
linflowd listen --secs 20
```
Expect: decrypted `Initiate(...)` lines from the Windows IP about every 3 s, and the final line
`OK: the device key matches your peer's`. If you see `unknown key_id` instead, paste the output:
it means the devid derivation (§7.3) differs for your mouse. If nothing arrives at all, Windows
may have no Flow peers yet (an unconfigured peer only answers): open "add a computer" in
Options+ while `listen` runs, which makes Windows broadcast.

## 3. Dial (M2, handshake + session)
```
linflowd dial <windows-ip> --secs 120
```
Expect `UP: responder host id "<windows name>"`, then a `ServerDeviceConnect` line, then
`Settings from slot …` with the arrangement table. The session should stay up for the whole
120 s with no `DOWN` before the end. This does not add Linux to the arrangement yet.

## 4. Add + lifecycle (M3)
```
linflowd status          # expect UNCONFIGURED on a fresh install
linflowd run
```
On Windows: Options+ → Flow → add a computer. Expect in the log: `add trigger: provisional
peer`, `dialing`, `session established`, `device connected`. Linux appears in Options+; accept
it. Then expect `arrangement received` and `listed in arrangement: peer is no longer
provisional`, and possibly `pushing corrected arrangement`. In Options+ Linux shows as
connected, and the clipboard / file-sharing toggles go off.

Then: Ctrl-C and start `linflowd run` again → it reconnects without any action on Windows.

Flag test (spec §8.4, open question): with the add dialog **closed** on Windows, and Linux
already removed, run `RUST_LOG=debug linflowd run` for a minute. Note whether `add trigger`
ever appears. It should not.

## 5. Flow (M4)
With `linflowd run` connected (check the `edge mapping` log line):
- Push the mouse through the Linux edge that faces Windows at the top, middle and bottom.
  Expect the pointer on Windows at the matching height, and no bounce back.
- On Windows, move through the edge that faces Linux. Expect `flow in` in the log and the cursor
  arriving on Linux at the matching height, 2 px inside the edge.
- Swap the order in Options+ and repeat: the edges must swap (a new `edge mapping` line appears).
- Turn on "require Ctrl" in Options+: crossing out of Linux must need Ctrl.
- Keyboard link on: after crossing out, typing must go to Windows.

## 6. Removal (M3)
Remove Linux in Options+. Expect `removed from the arrangement`, then `no peers left:
UNCONFIGURED`, after which linflowd sends nothing.

## Desktop backend alone
`linflowd desktop-test --secs 30` prints `EdgeHit` when you push the mouse into an outer edge.
`--place left` moves the cursor to the middle of the left edge after 2 s.

## Service
See `dist/linflowd.service` (user unit). `cargo install --path crates/linflowd` first.

## Not yet tested (as of 2026-12-08)
- **Clean install, end to end**, on a machine that has never run linflow: `cargo install`, the
  systemd user unit, the ufw profile and rule (`dist/ufw-linflow`), `input` group membership,
  hidraw access, then a first run with no state and no cached key. Expected: the daemon starts at
  login and waits for the mouse; after one visit of the mouse and "add a computer" on the peer, it
  works with no other manual steps.
- **Narrowed udev rule** (review M5, mice and keyboards only): after reinstalling, `ls -l /dev/input/event*` ACLs (`getfacl`) should cover only the Logitech mouse and keyboard nodes; edge crossing and the Ctrl gate must still work.
- Two identical mice on one host (edge detection may watch the wrong one).

## Tested live (2026-12-08, macOS peer, Bolt receiver, KDE Plasma 6 Wayland)
Key check, add, session and reconnect (restart and peer reset), cached-key start, crossings both
ways, keyboard follow both ways (keyboard slot reported by us), require Ctrl, removal, re-add
(only with "add a computer" open), keyboard link re-enabled after re-add. Arch package install
(`makepkg`, `pacman -U`) and the sandboxed systemd user service (existing state, existing
`input` group and ufw rule; a fresh user without those is still untested).

## Tested live (2026-12-09, after the 2026-12-08 review fixes, r73)
Hardened unit (L8) starts and reaches KWin; KWin callbacks pass the sender check (L5); crossings
both ways, also after the 0x1814 index cache was cleared (fixed in bb4223f); keyboard follow
both ways once our keyboard slot was re-learned (type on Linux after the Mac resets the
arrangement's keyboard slots); "Keyboard follows the mouse" switch synced both ways with
Options+; keyboard picker lists the linked keyboard by name (choosing a *different* keyboard is
untested: needs a second keyboard paired with two or more computers). Narrowed udev rule
(M5): after replugging the Bolt receiver only its keyboard and mouse event nodes keep the user
ACL; its consumer/system-control nodes lost it. Other Logitech USB devices keep old ACLs until
they are replugged or the machine reboots.
