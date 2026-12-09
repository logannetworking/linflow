# linflow

A Linux client for **Logitech Flow**: move one mouse (and its paired keyboard) between a Linux
computer and Windows or macOS computers on the same network, by pushing the pointer past a
screen edge.

linflow is an independent, open-source (MPL-2.0) project. It is **not affiliated with,
endorsed by or supported by Logitech**. "Logitech" and "Flow" are trademarks of their owners and
are used here only to say what linflow works with.

## Features

- Join an existing Flow group, or add this computer from linflow itself
- Cross screen edges in both directions, with a linked keyboard following the mouse
- Choose the linked keyboard, rearrange computers and set "hold Ctrl to cross"; changes are
  shared with the other computers
- A settings window and tray icon

## Limitations

- KDE Plasma 6 on Wayland only; other desktops need a backend (see `crates/linflowd/src/desktop`)
- Mice on a Unifying or Bolt receiver only, not Bluetooth
- Groups of three or more computers and removing a computer from linflow are untested
- Clipboard and drag-and-drop sharing are not implemented

## Requirements

- A Flow-capable Logitech mouse on a Unifying or Bolt receiver, already paired with this computer
  on one Easy-Switch channel and with your other computers on others
- Logi Options+ with Flow on the other computers (Windows or macOS)
- Linux with KDE Plasma 6 (Wayland), systemd user sessions

## Install (Arch / CachyOS)

```
git clone https://github.com/logannetworking/linflow
cd linflow/packaging/arch
makepkg -si
```

Then:

1. Open **linflow** from your app menu. It starts the background service.
2. If ufw or firewalld is on, allow linflow: `sudo ufw allow linflow`, or
   `sudo firewall-cmd --permanent --add-service=linflow && sudo firewall-cmd --reload`.
3. Switch the mouse to this computer once, then either click **Add a computer** in linflow, or
   add this computer from Logi Options+ → Flow on another computer.

Other distributions: `cargo build --release` builds `linflowd` (the service) and `linflow-gui`;
see `packaging/arch/PKGBUILD` for the files to install (udev rule, systemd user unit, desktop
file).

## How it was built

linflow is a clean-room implementation. The protocol is described only by `spec/`, written from
observed network and device behaviour; the implementation follows that text and its evidence
labels, and never uses Logitech software or other reimplementations. Open protocol questions are
in `docs/QUESTIONS.md`.

Two safety rules are enforced in code:

- The HID++ command that would irreversibly reset the mouse's Flow pairing
  (feature 0x0021, function 2) can never be sent; a test guards this.
- The mouse's pairing secret never leaves the computer and is never logged. The derived key is
  cached in `~/.local/state/linflow/device.key` (mode 0600) so the service can start while the
  mouse is on another computer.

### Device access

The udev rule (`dist/70-linflow.rules`) gives the user logged in at the seat access to what the
service needs, without a group. That access applies to every program you run, not only
linflow:

- **Logitech keyboards' input events** are readable (linflow reads the Ctrl key). Any program
  of yours could read what you type on them, including passwords.
- **`/dev/uinput`** is writable (linflow places the cursor through a virtual pointer). Any
  program of yours could inject keyboard and mouse input.
- **Logitech HID++ devices** are readable and writable, as with Solaar. Other programs are not
  bound by linflow's 0x0021 block.

Moving Ctrl state and cursor placement to the compositor would remove the first two; that is
not done yet. If this is not acceptable on your machine, don't install the udev rule.

## Layout

```
crates/linflow-proto    protocol core (no I/O)
crates/linflow-hidpp    HID++ 2.0 codec and hidraw transport
crates/linflowd         the service: discovery, sessions, edge crossing, desktop integration
crates/linflow-ipc      D-Bus interface between the service and the GUI
crates/linflow-gui      settings window and tray icon (Slint)
crates/linflow-testvectors  test helper for spec/vectors/vectors.json
spec/                   protocol description
docs/                   design notes, test plan, open questions
dist/                   systemd unit, udev rule, firewall profiles, desktop file, icon
packaging/arch/         PKGBUILD
```

## License

- Code: MPL-2.0. See `LICENSE`. Modified files must stay open; files can be reused in other
  projects, open or not, as long as their notices are kept. The GUI binary also links Slint
  under its GPL-3.0 option, so the `linflow-gui` binary as distributed is GPL-3.0.
- Protocol specification (`spec/*.md`): CC-BY-4.0. See `LICENSES/CC-BY-4.0.txt`. You may
  implement the protocol from it under any licence; credit "linflow protocol specification".
- Test vectors (`spec/vectors/`): CC0-1.0, public domain. See `LICENSES/CC0-1.0.txt`. Copy them
  into any test suite.
