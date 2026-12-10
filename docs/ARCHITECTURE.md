<!-- SPDX-FileCopyrightText: The linflow contributors -->
<!-- SPDX-License-Identifier: MPL-2.0 -->
# linflow architecture

How the code is organised and why. The protocol itself is described in `spec/`; this document
covers the implementation. Section references (§x.y) point into the spec.

## 1. Overview

```
            LAN (UDP 59870/59871 discovery, TCP 59869 sessions)
                 │
┌────────────────┴─────────────────────────────── linflowd (systemd user service) ─┐
│  net.rs ── discovery ──┐                                                          │
│  session.rs (1 task per peer) ──┐                                                 │
│                                 ▼                                                 │
│                       run.rs  main loop ── Core (core.rs, lifecycle, pure)        │
│                                 │       └─ Flow (flow.rs, handoff, pure)          │
│  device.rs (HID++ thread) ◄─────┤                                                 │
│  maint.rs (slow HID++ jobs) ◄───┤                                                 │
│  desktop/ (edge hits, cursor) ◄─┤                                                 │
│  dbus.rs (control interface) ◄──┘ status.rs                                       │
└───────────────────────────────────────────────────────────────────────────────────┘
                 │ session D-Bus: io.github.logannetworking.Linflow
           linflow-gui (tray + window)
```

Two rules shape everything:

- **Pure cores, thin I/O.** Protocol encoding and crypto (`linflow-proto`), lifecycle
  (`core.rs`) and handoff decisions (`flow.rs`) take events in and return actions out, with time
  and randomness injected. They are tested against `spec/vectors/vectors.json` without hardware
  or a network. `run.rs` is the only place that executes actions.
- **Secrets stay put.** The device identifier and master key live in `Secret*` newtypes
  (zeroized, redacted `Debug`, no `Display`/`Serialize`). Diagnostics show the `key_id` or a
  truncated fingerprint, never the secret.

## 2. Crates

| Crate | Contents |
|---|---|
| `linflow-proto` | Sans-IO protocol core: encoding (ch. 1), frames, AES-GCM, device-key derivation and session KDF (ch. 2), handshake state machines (ch. 3), packet types (ch. 4–6), arrangement model and geometry (§5.6). `#![forbid(unsafe_code)]`; wire constants are defined here and nowhere else. |
| `linflow-hidpp` | HID++ 2.0: report codec, feature-index cache, typed calls, hidraw transport, receiver enumeration and a passive connection watcher. Holds the 0x0021 allow-list (§3). |
| `linflow-ipc` | The D-Bus control interface: names, value types, client proxy. Shared by daemon and GUI. Contains nothing secret. |
| `linflowd` | The service: discovery, sessions, lifecycle, flow control, device manager, desktop backends, config and state. Also diagnostic subcommands (`probe`, `listen`, `dial`, `status`, `desktop-test`). |
| `linflow-gui` | Slint window and StatusNotifierItem tray. Optional: flow keeps working without it. |
| `linflow-testvectors` | Test-only loader for `spec/vectors/vectors.json`. |

## 3. HID++ and the 0x0021 rule

Feature 0x0021 function 2 (RegenerateIdentifier) irreversibly breaks every Flow pairing of a
device (§7.0). It can never be sent:

- `Call` is a closed enum with no variant for it; `check_allowed` rejects anything outside the
  allow-list *before* bytes are built.
- `Transport` writes need a token only `linflow-hidpp` can construct, so outside code can open
  a hidraw node but never write raw reports.
- A test asserts every 0x0021 function 2..=15 is rejected. It must never be removed.

`linflowd/src/device.rs` owns every HID++ handle on one blocking thread. Calls that may be slow
(probing sleeping devices, reading slot names and keyboards) run as jobs in `maint.rs`, so the
flow-out path (0x1814 fn 1) is never queued behind them. `linflow-hidpp/src/watch.rs` reads
the receiver's connection notifications (§7.8) to learn when a device arrives, without writing.

## 4. The daemon loop

`run.rs` owns one `Daemon` and a `tokio::select!` over:

| Input | Handled by |
|---|---|
| Discovery datagrams (`net.rs`) | `Core::on_discovery` → reply, dial, add trigger (§4, §8.4) |
| Session events (`session.rs`) | `Core::on_session_*`, `Core::on_settings` (§3, §5, §8) |
| Desktop events (edge hit, local activity, keyboard activity) | `Flow` → flow out (§6) |
| Receiver link up/down | device arrival: re-learn our slot on the keyboard (§7.8) |
| Maintenance results | slot labels, keyboards seen, own slot |
| D-Bus commands | settings, arrangement edits, restart |
| 250 ms tick | timers: redial backoff, provisional expiry, scheduled probes |

Each session is one task that owns its `Session`, so sequence numbers are assigned and sent in
order (§2.3). The main loop never waits on D-Bus or the disk: status goes out through a watch
channel, state is saved by a writer task at most once per interval.

### A crossing out

1. The desktop backend reports `EdgeHit { edge, position }`.
2. `Flow` maps the edge to the peer in the arrangement (§6.4), applies debounce, cool-down and
   the Ctrl gate (§6.8), and returns actions.
3. `run.rs` sends `InitiateFlow` to the peer, then switches the mouse (and the linked keyboard)
   with 0x1814 fn 1 (§6.5, §7.5.2).

### A crossing in

The peer sends `InitiateFlow` with the position; `Flow` records it, and when input from the
mouse arrives here (§6.5.0) the backend places the cursor 2 px inside the matching edge (§6.7).

## 5. Desktop backends

`desktop/mod.rs` defines the `Desktop` trait and `desktop::start`, which picks a backend from
`[flow] backend` in the config:

```rust
pub trait Desktop: Send + Sync + Debug {
    fn place(&self, edge: Edge, position: f32);   // warp to a point on an outer edge
    fn ctrl_held(&self) -> Option<bool>;          // None = unreadable; callers fail closed
    fn stop(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}
```

A backend also gets a channel for `DesktopEvent`s (`EdgeHit`, `LocalActivity`,
`KeyboardActivity`).

The **KDE backend** (`kde.rs`) loads a KWin script that reports the cursor position and screen
geometry over D-Bus (callbacks are accepted only from KWin's bus name), reads the shared mouse
with evdev to detect edge pressure and local activity, reads Logitech keyboards for Ctrl, and
places the cursor with a uinput virtual pointer in a closed loop (§6.7). It needs no portal
consent dialog.

**Adding a backend** (GNOME, wlroots, X11): implement `Desktop`, emit `DesktopEvent`s, add a
name to `desktop::start`. The evdev and uinput parts of `kde.rs` are desktop-independent and
should move to a shared module when the second backend is written; what differs per desktop is
how to learn the cursor position and screen layout.

## 6. Configuration and state

| File | Written by | Contents |
|---|---|---|
| `$XDG_CONFIG_HOME/linflow/config.toml` | daemon (written on `SetSettings`) | settings; only non-default values are stored, so new defaults reach users |
| `$XDG_STATE_HOME/linflow/state.json` | daemon | host id, own slot, device identity (devid/serial, not secret), peers, last arrangement, keyboards seen. Has a `schema` version; older files are migrated, newer ones refused |
| `$XDG_STATE_HOME/linflow/device.key` | `keycache.rs` only | derived master key (never the identifier), mode 0600 in a 0700 directory; refused if group/other can read it |
| `$XDG_CONFIG_HOME/linflow/gui.json` | GUI | theme, zoom |

Settings are classified in `settings.rs`: `policy.*` and `flow.*` tuning apply live; `device.*`,
`network.*`, `own_slot` and `flow.backend` need a restart. `host_id` is not editable (changing
it makes a new computer for the peers); `discovery.*` and `session.*` timings are
config-file-only.

Spec items marked [OPEN] are config knobs with the spec's tested value as default, or are
rejected and logged once.

## 7. Control interface (D-Bus)

Name `io.github.logannetworking.Linflow`, path `/io/github/logannetworking/Linflow`, interface
`io.github.logannetworking.Linflow1` (a breaking change adds `Linflow2` alongside). Types are in
`linflow-ipc`; `busctl --user introspect` shows the live interface.

**Properties** (read-only, with `PropertiesChanged`): `Lifecycle`, `HostId`, `OwnSlot`, `Device`
(bound, key id, slot count), `Holder`, `Peers`, `Arrangement`, `Problems` (§9.8 conditions),
`DeviceSlots` (names and OS per Easy-Switch slot), `Keyboards` (picker entries).

**Methods:** `GetSettings`, `SetSettings` (validate all, write, apply live keys, return keys
that need a restart), `SetArrangement`, `SetCtrlRequired`, `SetKeyboardLink`,
`SetLinkedKeyboard`, `RefreshKeyboards`, `SetComputerEnabled`, `RemoveComputer` (two-computer groups: pushes the
§8.8 removal form, then forgets the peer), `Restart`.

Nothing secret crosses the bus: no identifier, key, devid or serial. Keyboards are referred to by
an opaque reference (a prefix of their `key_id`).

Group settings (layout, order, Ctrl, keyboard link, linked keyboard) are edits to the shared
arrangement: counter + 1, pushed to every connected peer (§5.6.4). Peers are equals: every
peer's edit is treated the same.

## 8. GUI

`linflow-gui` runs Slint's event loop on the main thread and a tokio runtime for the D-Bus
client and tray. `client.rs` follows the daemon's properties and reports "not running" while its
bus name is absent; `view.rs` turns status into what the window and tray show (pure, unit
tested). Starting a stopped service goes to systemd (`StartUnit`); restarting goes through the
daemon's `Restart()`. `--tray` starts with only the tray icon; autostart writes an XDG autostart
entry.

The GUI never offers: re-pairing or regenerating the device identifier, showing or exporting
the key, or account sign-in (§9.7).

## 9. Local policies

Choices the spec leaves open or that go beyond it:

- **Key cache.** The derived key is cached so the service starts while the mouse is elsewhere.
- **Our keyboard slot.** Some peers leave our entry's `keyboard_channel` unset (§6.9). linflowd
  reads its slot from the linked keyboard while it is here (on typing or when it arrives) and
  fills it in (`policy.assert_keyboard_channel`).
- **Slot names.** The device resets our slot's name on reconnect; linflowd rewrites it after
  each flow-in (`policy.write_slot_name`), and labels the slot's OS as Linux
  (`policy.write_slot_os`).
- **Peers that removed us** are re-added only through a new add round.
- **Clipboard and drag-and-drop** are not implemented; `policy.allow_sharing` stays off and is
  not editable in the GUI.

## 10. Tests

- `spec/vectors/vectors.json` is the source of truth, loaded through `linflow-testvectors`; tests
  are named after spec sections (`sec_2_4_frame_no_session_header`).
- Per-chapter tests in `linflow-proto/tests/` and `linflow-hidpp/tests/`, plus unit tests in the
  pure daemon modules (`core`, `flow`, `keyboards`, `settings`, `status`, `state`) and GUI view.
- Live behaviour against real peers is covered by the release checklist in `docs/TESTING.md`.
