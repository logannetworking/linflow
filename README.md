<div align="center">

<img src="dist/icons/io.github.logannetworking.Linflow.svg" width="96" alt="">

# linflow

**Logitech Flow for Linux.** Move one mouse, and the keyboard linked to it, between a Linux
computer and your Windows or macOS computers by pushing the pointer past a screen edge.

[![CI](https://github.com/logannetworking/linflow/actions/workflows/ci.yml/badge.svg)](https://github.com/logannetworking/linflow/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/logannetworking/linflow)](https://github.com/logannetworking/linflow/releases/latest)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue)](LICENSE)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/overview-dark.png">
  <img src="docs/img/overview-light.png" width="720" alt="The linflow window: this computer and a MacBook side by side, joined by a green line with a CTRL badge; the mouse is on the MacBook.">
</picture>

</div>

linflow joins the same Flow group as Logi Options+ on your other computers. It is an
independent, open-source project, **not affiliated with, endorsed by or supported by
Logitech**. "Logitech" and "Flow" are trademarks of their owners and are used here only to say
what linflow works with.

## Features

- **Cross screen edges** in both directions. The linked keyboard follows the mouse.
- **Join or start a Flow group** from linflow, or add this computer from Options+.
- **Arrange computers, hold Ctrl to cross, choose the linked keyboard.** These are group
  settings: changing them in linflow or Options+ updates every computer.
- **Disable, enable or remove** a computer from linflow or Options+.
- **A small native app**: a window with one card per computer, a tray icon, start at login.
  It renders on the CPU and uses about 30 MB.
- **Local only.** Nothing leaves your network, and there is no account.

## Quick start

On Arch Linux and derivatives (CachyOS, EndeavourOS, Manjaro), download the `.pkg.tar.zst`
from the [latest release](https://github.com/logannetworking/linflow/releases/latest), check it
against `SHA256SUMS`, and install it:

```sh
sudo pacman -U linflow-*.pkg.tar.zst
```

Then:

1. Open **linflow** from your app menu. It starts the background service and, from then on,
   starts with your session.
2. If a firewall is on, allow linflow:
   `sudo ufw allow linflow`, or
   `sudo firewall-cmd --permanent --add-service=linflow && sudo firewall-cmd --reload`.
3. Press the mouse's Easy-Switch button for this computer once, so linflow can read the mouse.
4. Click **Add computer** in linflow, or add a computer in Options+ → Flow on another computer.
   This computer appears there under its hostname.
5. Drag the cards to match where your screens are.

For the keyboard to follow the mouse, turn on **Keyboard follows mouse** and choose the
keyboard in Settings. Press the keyboard's Easy-Switch button for this computer once, so linflow
learns which channel it uses here.

Other distributions: see [Building from source](#building-from-source).

## Requirements

- A Flow-capable Logitech mouse on a **Unifying or Bolt receiver** (not Bluetooth), paired with
  this computer on one Easy-Switch channel and your other computers on others
- **Logi Options+** with Flow on the other computers (Windows or macOS)
- **KDE Plasma 6 on Wayland** with systemd user sessions
- All computers on the same network, reaching each other on UDP 59870–59871 and TCP 59869

## Limitations

- Only KDE Plasma 6 on Wayland. Other desktops need a backend; see `docs/ARCHITECTURE.md`.
- Groups of three or more computers are untested. Removing a computer from linflow works only
  in a group of two; otherwise remove it in Options+.
- Clipboard and drag-and-drop sharing are not implemented.

## How it works

Flow does not send your mouse movements over the network. The mouse is paired with every
computer, each on its own Easy-Switch channel. When the pointer reaches the edge facing another
computer, linflow tells that computer over the LAN where the pointer left, then switches the
mouse, and the linked keyboard, to that computer's channel. Coming back works the same way in
reverse.

## Using it

Push the pointer through the screen edge that faces another computer, and the mouse switches
there. With **Hold Ctrl to cross** on, hold Ctrl while you push.

In the window:

- The highlighted card, marked with a pointer, has the mouse.
- A green line means two computers are connected; a dashed line means one is offline.
- The **⋮** menu on a card disables, enables or removes that computer.
- **Connection details** shows each computer's slot, system, address and status.

The tray icon shows the same state at a glance; click it to open the window. Changes apply at
once.

## Configuration

The window covers normal use. **Settings → Show advanced settings** has the rest, and
`~/.config/linflow/config.toml` holds them. `/usr/share/doc/linflow/config.example.toml`
lists every key with its default. linflow rewrites this file when you save: it keeps only the
values that differ from the defaults, and drops comments.

<details>
<summary>Files linflow keeps</summary>

| Path | Contents |
|---|---|
| `~/.config/linflow/config.toml` | settings |
| `~/.config/linflow/gui.json` | window theme, zoom and renderer |
| `~/.local/state/linflow/state.json` | this computer's id, peers, last arrangement, keyboards seen |
| `~/.local/state/linflow/device.key` | key derived from the mouse (mode 0600); lets linflow start while the mouse is elsewhere |
| `~/.config/autostart/io.github.logannetworking.Linflow.desktop` | start-at-login entry |

</details>

## Troubleshooting

| Symptom | Check |
|---|---|
| "linflow isn't running" | `systemctl --user status linflowd`; logs: `journalctl --user -u linflowd -f` |
| The mouse isn't found | Switch the mouse to this computer. Replug the receiver if it was plugged in before installing (the udev rule applies on plug-in). `linflowd probe` lists what it finds. |
| Other computers never appear | Firewall (see Quick start); all computers on the same subnet. VPNs and guest Wi-Fi often block broadcasts: set `network.unicast_targets` to the other computers' addresses. |
| Crossing goes to the wrong computer or edge | Make the arrangement match your screens. It is shared, so fix it on any computer. |
| The keyboard doesn't follow | Turn on **Keyboard follows mouse**, choose the right keyboard, and press its Easy-Switch button for this computer once. |
| Crossing needs Ctrl unexpectedly | **Hold Ctrl to cross** is a group setting; someone turned it on. |

`linflowd status` prints this computer's saved state, without secrets. For a bug report, run
the service with `RUST_LOG=debug` (`systemctl --user edit linflowd`, add
`Environment=RUST_LOG=debug`) and attach the journal. Logs never contain the mouse's key or
identifier, but they do contain computer names and IP addresses.

## Removing and uninstalling

To leave a group of two, choose **Remove from Flow…** from the **⋮** menu on either card. If the
other computer is connected, this ends the group on both computers. If it is offline, linflow
only forgets it here, so remove this computer in Options+ on that computer too. In larger groups,
remove it in Options+ on another computer.

Then uninstall:

```sh
sudo pacman -R linflow          # or linflow-git
rm -r ~/.config/linflow ~/.local/state/linflow
rm ~/.config/autostart/io.github.logannetworking.Linflow.desktop
```

## Security and privacy

- linflow talks only to computers on your local network, using the same encrypted protocol as
  Options+. The key comes from the mouse itself; there is no account and no cloud service.
- The mouse's pairing secret never leaves the computer and is never logged. Only the key
  derived from it is cached, in `device.key` (mode 0600). Keep that file out of backups.
- linflow can never send the HID++ command that would irreversibly reset the mouse's Flow
  pairing (feature 0x0021, function 2); a test guards this.

<details>
<summary>Device access granted by the udev rule</summary>

The udev rule (`70-linflow.rules`) gives the user logged in at the seat access to what the
service needs, without a group. That access applies to every program you run, not only
linflow:

- **Logitech keyboards' input events** are readable (linflow reads the Ctrl key). Any program
  of yours could read what you type on them, including passwords.
- **`/dev/uinput`** is writable (linflow places the cursor through a virtual pointer). Any
  program of yours could inject keyboard and mouse input.
- **Logitech HID++ devices** are readable and writable, as with Solaar. Other programs are not
  bound by linflow's 0x0021 block.

If this is not acceptable on your machine, don't install the udev rule.

</details>

## Building from source

On Arch, `packaging/arch/linflow` builds the latest release and `packaging/arch/linflow-git`
the current development version:

```sh
git clone https://github.com/logannetworking/linflow
cd linflow/packaging/arch/linflow
makepkg -si
```

<details>
<summary>Other distributions</summary>

Build with a stable Rust toolchain and the development packages for fontconfig, freetype,
libxkbcommon and wayland:

```sh
cargo build --release --locked -p linflowd -p linflow-gui
```

Then install, as root:

| File | Destination |
|---|---|
| `target/release/linflowd`, `target/release/linflow-gui` | `/usr/bin/` |
| `dist/linflowd.service` (set `ExecStart=/usr/bin/linflowd run`) | `/usr/lib/systemd/user/` |
| `dist/70-linflow.rules` | `/usr/lib/udev/rules.d/` |
| `dist/io.github.logannetworking.Linflow.desktop` | `/usr/share/applications/` |
| `dist/icons/io.github.logannetworking.Linflow.svg` | `/usr/share/icons/hicolor/scalable/apps/` |
| `dist/ufw-linflow` (ufw) | `/etc/ufw/applications.d/linflow` |
| `dist/firewalld-linflow.xml` (firewalld) | `/usr/lib/firewalld/services/linflow.xml` |

Reload udev so the rule applies to a receiver that is already plugged in, or replug it:

```sh
sudo udevadm control --reload
sudo udevadm trigger --action=change --subsystem-match=hidraw --subsystem-match=input --subsystem-match=misc
```

To uninstall, remove these files.

</details>

## How it was built

linflow is a clean-room implementation. The protocol is described only by `spec/`, written from
observed network and device behaviour; the implementation follows that text and never uses
Logitech software or other reimplementations. `docs/ARCHITECTURE.md` describes the code and
`CONTRIBUTING.md` the rules for changing it.

## License

The code is [MPL-2.0](LICENSE). The `linflow-gui` binary links Slint under its GPL-3.0 option,
so that binary, as distributed, is GPL-3.0.

<details>
<summary>Details</summary>

- **Code (MPL-2.0):** modified files must stay open; files can be reused in other projects,
  open or not, as long as their notices are kept.
- **Third-party crates:** the package installs their licences in
  `/usr/share/licenses/linflow/THIRD-PARTY-LICENSES.txt` (generated by cargo-about from
  `packaging/licenses/`).
- **Protocol specification** (`spec/*.md`): CC-BY-4.0, see `LICENSES/CC-BY-4.0.txt`. You may
  implement the protocol from it under any licence; credit "linflow protocol specification".
- **Test vectors** (`spec/vectors/`): CC0-1.0, public domain, see `LICENSES/CC0-1.0.txt`. Copy
  them into any test suite.

</details>
