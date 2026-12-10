# linflow

A Linux client for **Logitech Flow**: move one mouse (and its linked keyboard) between a Linux
computer and Windows or macOS computers on the same network, by pushing the pointer past a
screen edge.

linflow is an independent, open-source project. It is **not affiliated with, endorsed by or
supported by Logitech**. "Logitech" and "Flow" are trademarks of their owners and are used here
only to say what linflow works with.

## Features

- Join an existing Flow group, or add this computer from linflow itself; remove it again
  from linflow or from Options+
- Disable or enable a computer (from linflow or Options+); the mouse does not cross to or from a disabled one
- Cross screen edges in both directions, with a linked keyboard following the mouse
- Choose the linked keyboard, rearrange computers and set "hold Ctrl to cross"; changes are
  shared with the other computers
- A settings window and tray icon

## Limitations

- KDE Plasma 6 on Wayland only; other desktops need a backend (see `docs/ARCHITECTURE.md`)
- Mice on a Unifying or Bolt receiver only, not Bluetooth
- Groups of three or more computers are untested; removing a computer from linflow works only
  in a group of two (remove it in Options+ otherwise)
- Clipboard and drag-and-drop sharing are not implemented

## How it works

Flow does not send your mouse movements over the network. The mouse is paired with every
computer on its own Easy-Switch channel. When the pointer reaches the edge facing another
computer, linflow tells that computer over the LAN where the pointer left, then switches the
mouse (and the linked keyboard) to that computer's channel. Coming back works the same way in
reverse. Nothing leaves your local network and no account is involved.

## Requirements

- A Flow-capable Logitech mouse on a Unifying or Bolt receiver, paired with this computer on one
  Easy-Switch channel and with your other computers on others
- Logi Options+ with Flow on the other computers (Windows or macOS)
- Linux with KDE Plasma 6 (Wayland) and systemd user sessions
- All computers on the same network, able to reach each other on UDP 59870–59871 and TCP 59869

## Install

### Arch Linux and derivatives (CachyOS, EndeavourOS, Manjaro)

Download the `.pkg.tar.zst` from the
[latest release](https://github.com/logannetworking/linflow/releases/latest), check it against
`SHA256SUMS`, then:

```
sudo pacman -U linflow-*.pkg.tar.zst
```

Or build it yourself: `packaging/arch/linflow` builds the latest release, and
`packaging/arch/linflow-git` builds the current development version:

```
git clone https://github.com/logannetworking/linflow
cd linflow/packaging/arch/linflow
makepkg -si
```

### Other distributions

Build with a Rust toolchain (stable) and the development packages for fontconfig, freetype,
libxkbcommon and wayland:

```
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

and reload udev so the rule applies to the receiver already plugged in:

```
sudo udevadm control --reload
sudo udevadm trigger --action=change --subsystem-match=hidraw --subsystem-match=input --subsystem-match=misc
```

(or replug the receiver).

## Set up

1. Open **linflow** from your app menu. It starts the background service and, from then on,
   starts with your session (you can turn that off in the tray menu).
2. If a firewall is on, allow linflow:
   - ufw: `sudo ufw allow linflow`
   - firewalld: `sudo firewall-cmd --permanent --add-service=linflow && sudo firewall-cmd --reload`
3. Press the mouse's Easy-Switch button for this computer once, so linflow can read the mouse.
4. Add this computer to your Flow group: either click **Add a computer** in linflow, or on
   another computer open Logi Options+ → Flow and add a computer. This computer appears there
   as its hostname.
5. Arrange the computers to match where your screens are, in linflow or in Options+.

For the keyboard to follow the mouse, turn on **Keyboard follows the mouse** and choose the
keyboard. Only keyboards paired with two or more computers over a receiver or Bluetooth can be
linked. Press the keyboard's Easy-Switch button for this computer once (or type on it while it
is here) so linflow learns which channel it uses here.

## Using it

Push the pointer through the screen edge that faces another computer; the mouse switches
there. If **Hold Ctrl to cross** is on, hold Ctrl while pushing. The tray icon shows whether
linflow is running, connected, and which computer has the mouse; click it for the settings
window.

Settings changed in the window apply at once. Group settings (layout, Ctrl, linked keyboard)
change every computer in the group, the same as changing them in Options+.

## Configuration

The settings window covers normal use. Advanced settings are in
`~/.config/linflow/config.toml`; `/usr/share/doc/linflow/config.example.toml` lists every key
with its default. The settings window rewrites this file when you save, keeping only values that
differ from the defaults; comments are not kept.

Files linflow keeps:

| Path | Contents |
|---|---|
| `~/.config/linflow/config.toml` | settings |
| `~/.config/linflow/gui.json` | window theme and zoom |
| `~/.local/state/linflow/state.json` | this computer's id, peers, last arrangement, keyboards seen |
| `~/.local/state/linflow/device.key` | key derived from the mouse (mode 0600); lets linflow start while the mouse is elsewhere |
| `~/.config/autostart/io.github.logannetworking.Linflow.desktop` | start-at-login entry |

## Troubleshooting

| Symptom | Check |
|---|---|
| linflow says the service isn't running | `systemctl --user status linflowd`; logs: `journalctl --user -u linflowd -f` |
| "No device" or the mouse isn't found | Switch the mouse to this computer. Replug the receiver if it was plugged in before installing (the udev rule applies on plug-in). `linflowd probe` lists what it finds. |
| Other computers never appear | Firewall (see Set up); all computers on the same subnet; VPNs and guest Wi-Fi often block broadcasts. Set `network.unicast_targets` to the other computers' addresses if broadcasts can't get through. |
| Crossing goes to the wrong computer or edge | Check the arrangement matches your screens; it is shared, so fix it on any computer. |
| The keyboard doesn't follow | Keyboard link on and the right keyboard chosen; press the keyboard's Easy-Switch button for this computer once so linflow learns its channel here. |
| Crossing needs Ctrl unexpectedly | **Hold Ctrl to cross** is a group setting; someone turned it on. |

`linflowd status` prints this computer's saved state (no secrets). For a bug report, run the
service with `RUST_LOG=debug` (`systemctl --user edit linflowd`, add
`Environment=RUST_LOG=debug`) and attach the journal. Logs never contain the mouse's key or
identifier, but they do contain computer names and IP addresses.

## Removing this computer from Flow

In a group of two, open the **⋮** menu on either computer in the linflow window and choose
**Remove from Flow…**. If the other computer is connected, this ends the group on both
computers. If it is offline, linflow only forgets it here; remove this computer in Options+
on that computer too. In larger groups, remove it in Options+ on another computer. Either way,
linflow then goes quiet until you add a computer again.

## Uninstall

```
sudo pacman -R linflow          # or linflow-git; or remove the files listed under "Other distributions"
rm -r ~/.config/linflow ~/.local/state/linflow
rm ~/.config/autostart/io.github.logannetworking.Linflow.desktop
```

Remove this computer from Flow first (see above), so the other computers stop listing it.

## Security and privacy

- linflow talks only to computers on your local network, with the same encrypted protocol as
  Options+. The key comes from the mouse itself; there is no account and no cloud service.
- The HID++ command that would irreversibly reset the mouse's Flow pairing (feature 0x0021,
  function 2) can never be sent; a test guards this.
- The mouse's pairing secret never leaves the computer and is never logged. Only the key derived
  from it is cached, in `device.key` (mode 0600). Keep that file out of backups.

### Device access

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

## How it was built

linflow is a clean-room implementation. The protocol is described only by `spec/`, written from
observed network and device behaviour; the implementation follows that text and never uses
Logitech software or other reimplementations. `docs/ARCHITECTURE.md` describes the code and
`CONTRIBUTING.md` the rules for changing it.

## License

- Code: MPL-2.0. See `LICENSE`. Modified files must stay open; files can be reused in other
  projects, open or not, as long as their notices are kept. The GUI binary also links Slint
  under its GPL-3.0 option, so the `linflow-gui` binary as distributed is GPL-3.0.
- Third-party crates: the package installs their licences in
  `/usr/share/licenses/linflow/THIRD-PARTY-LICENSES.txt` (generated by cargo-about from
  `packaging/licenses/`).
- Protocol specification (`spec/*.md`): CC-BY-4.0. See `LICENSES/CC-BY-4.0.txt`. You may
  implement the protocol from it under any licence; credit "linflow protocol specification".
- Test vectors (`spec/vectors/`): CC0-1.0, public domain. See `LICENSES/CC0-1.0.txt`. Copy them
  into any test suite.
