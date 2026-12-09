<!-- SPDX-FileCopyrightText: The linflow contributors -->
<!-- SPDX-License-Identifier: MPL-2.0 -->
# linflow GUI — design

Status: draft for review. Supersedes the "control socket + `linflowctl`" item of M5 in
`PLAN.md`: the control surface is D-Bus instead, and `busctl` covers the CLI need.

## 1. Decisions

| Topic | Decision | Why |
|---|---|---|
| Daemon ↔ GUI | D-Bus, **session bus**, via `zbus` (already a dependency) | push updates (signals), single-instance via bus-name ownership, free CLI/debugging (`busctl`, `qdbus`, `d-spy`), least code to own |
| Form | tray icon (StatusNotifierItem) + window on demand | status at a glance; settings when needed |
| Toolkit | Slint (`.slint` markup + Rust), Qt-like style on Plasma | readable UI markup, pure Rust build. Slint is used under its GPL-3.0-only option; our MPL-2.0 sources are GPL-compatible (MPL §3.3), so the distributed `linflow-gui` binary is GPL-3.0 while its sources stay MPL-2.0 |
| v1 scope | status + peers, arrangement view (read-only), settings editor, daemon control | |
| Settings apply | live where safe, else "restart required" | §4 |
| `config.toml` | **daemon-owned**; regenerated on save, never hand-edited | single writer; no merge/comment problems |
| Autostart | XDG autostart file toggled from tray and window; on by default after first launch | user control without KDE settings |

## 2. Components

```
crates/linflow-ipc    D-Bus names, value types, zbus proxy trait. Shared by daemon and GUI.
crates/linflowd       + src/dbus.rs: serves the interface; talks to run.rs over channels.
                      + config writer (atomic write: temp file + rename, mode 0600).
crates/linflow-gui    Slint app.
  ui/*.slint          window: Status, Peers, Arrangement, Settings pages
  src/client.rs       zbus proxy on a tokio thread → slint::invoke_from_event_loop
  src/tray.rs         StatusNotifierItem (ksni crate): app icon + state emblem; menu: Open,
                      Start/Restart service, Start at login, Quit
  src/service.rs      start a stopped daemon via systemd (StartUnit); restart a running one via
                      its Restart()
  src/autostart.rs    create/remove ~/.config/autostart/io.github.logannetworking.Linflow.desktop
                      (Exec=<binary> --tray); on by default once, on the first installed launch
dist/icons/           app icon (window, menu, tray); the window's xdg app id is the bus name so
                      Wayland finds it through the .desktop file
```

The GUI is optional. If it crashes, flow keeps working, and it must handle the daemon being
absent or restarting by showing "daemon not running" and reconnecting when the bus name reappears.

Starting goes to systemd directly, because a stopped daemon can't start itself. Restarting goes
to the daemon's `Restart()`, which asks systemd to restart its own unit when it runs under it
(`Type=dbus` stops a service whose bus name disappears, so re-exec is only the fallback).

## 3. D-Bus interface (sketch)

Bus name and object path: `io.github.logannetworking.Linflow` at `/io/github/logannetworking/Linflow`.
Interface `io.github.logannetworking.Linflow1`. Versioned: a breaking change adds `Linflow2` alongside. The same id is the app id for the `.desktop` files.

**Properties** (read-only, emit `PropertiesChanged`):

| Name | Type | Meaning |
|---|---|---|
| `Lifecycle` | `s` | `starting` (waiting for the device) / `unconfigured` / `configured` (§8) |
| `HostId` | `s` | our host id |
| `OwnSlot` | `i` | 0-based Easy-Switch slot, -1 unknown (§7.5.1) |
| `Device` | `(bsy)` | bound on this host, hex `key_id`, slot count. **Never** devid/serial/identifier/key |
| `Holder` | `s` | host id holding the mouse, ours included ("" unknown) (§6.5.0) |
| `Peers` | `a(susbsbs)` | host_id, slot, last_ip, provisional, session (`none`/`connecting`/`established`/`connected`), present, last_error |
| `Arrangement` | `(bsua(suu)bbbb)` | known, layout, counter, slots [(host_id, channel, keyboard_channel)], copy_paste, drag_drop, keyboard_link, ctrl_required |
| `Problems` | `a(ssss)` | active §9.8 conditions: code, spec section, host, message |
| `DeviceSlots` | `a(ybsyyqq)` | per Easy-Switch slot: slot, paired, name, OS type/major/minor/patch, read from the device (0x1815 fn 1/3/7, §7.6) while it is here and cached in `state.json` |
| `Keyboards` | `a(ssbb)` | linked-keyboard picker (§7.7.1): opaque reference (first 8 bytes of the identity's `key_id`, hex; never devid/serial), name, eligible, linked. Every keyboard seen on this computer (kept in `state.json`), plus the linked one if never seen here |

The exact types and problem codes are defined in `crates/linflow-ipc`.

**Methods:**

| Method | Effect |
|---|---|
| `GetSettings() → a{sv}` | GUI-editable keys, dotted (`policy.keyboard_follow`) |
| `SetSettings(a{sv}) → as` | validate all → write config → apply live keys; returns every key saved but not yet running (needs a restart). Invalid input = D-Bus error, nothing written |
| `SetArrangement(s layout, as order)` | "horizontal"/"vertical", host ids left→right or top→bottom; pushed as a non-owner edit, §5.6.4 [OPEN], verified live against macOS; peers' packets logged for 10 s afterwards |
| `SetCtrlRequired(b)` | group flag `ctrl_key` (§5.6.1), pushed as a non-owner edit like `SetArrangement`; verified live against macOS (both directions) |
| `SetKeyboardLink(b)` | group flag `keyboard_link` (§5.6.1), pushed like `SetCtrlRequired`; turning it on also fills in our keyboard slot when known |
| `SetLinkedKeyboard(s reference)` | link that keyboard for the group (§7.7.1): pushes its identity, clears every `keyboard_channel`, fills in ours when known. Only eligible keyboards |
| `RefreshKeyboards()` | scan local keyboards now (0x0005 name/type, 0x1815 bus types); the result arrives as a `Keyboards` change. The GUI calls it when Settings opens |
| `Restart()` | clean shutdown, then re-exec of the same binary and arguments (same PID, so systemd keeps tracking it). Replies first |
| `Leave()` | *deferred* (see §6): remove this computer from Flow by pushing the §8.8 removal form |

**Signals:** only the standard `PropertiesChanged`. The GUI derives tray notifications from
changes in `Problems` and `Peers` (e.g. a new `removed` problem). This keeps one source of truth.
A dedicated event signal can be added later without breaking `Linflow1`.

The KDE backend's existing internal name `org.linflow.Daemon` (KWin script → daemon cursor
feed) is separate and not part of this API.

Rules: no secrets ever cross the bus (CLAUDE.md, §9.7). The value types live in `linflow-ipc`
with no `Debug` of anything secret, because nothing secret is in them at all.

### Daemon work this needs (none of it exists today)

| Feature | Where | Milestone |
|---|---|---|
| D-Bus server: own the bus name, publish properties, emit `PropertiesChanged` | `linflowd/src/dbus.rs` | G1 ✓ |
| Status snapshot: core/flow/session state → property values (pure, tested) | `status.rs` | G1 ✓ |
| §9.8 problem tracking (set/clear conditions, not just log lines) | `status.rs`, `run.rs` | G1 ✓ |
| Settings get/validate/apply, live vs restart classification | `config.rs` + `run.rs` | G4 |
| Config writer (non-default keys only, atomic, 0600) | `config.rs` | G4 |
| Live reconfigure of policy/flow without dropping sessions | `core.rs` / `flow.rs` | G4 |
| `Leave`: push SettingsPacket in the §8.8 removal form (our and owner's records → `"--remove-from-flow"`, `keyboard_channel` UNSET), then close sessions, clear peers, UNCONFIGURED | `core.rs` / `run.rs` | G5 |
| Post-leave capture: for 10 s after the push, keep sessions open long enough to decode and log (at `info`, structure only) every packet the peer sends back, to find any ACK or follow-up we don't know about | `session.rs` | G5 |

## 4. Settings

The GUI exposes: `policy.*`, `flow.edge_pressure|cooldown_ms|debounce_ms|rearm_px`,
`device.hidraw|device_index`, `network.interface|unicast_targets`, `own_slot`.

- **Live:** `policy.*`, `flow.*` tuning. The daemon pushes new values into core/flow state.
- **Restart required:** `device.*`, `network.*`, `own_slot`, `flow.backend`.
- **Not exposed:** `host_id` (changing it creates a new computer for the peers), and the
  `discovery.*` / `session.*` timings (spec-tested defaults; advanced use only).
- Config file stores **only non-default values**, so new spec-tested defaults reach users. 
  `dist/config.example.toml` becomes a reference only.
- `policy.allow_sharing` is **not editable** (maintainer decision 2026-12-08): the GUI shows a
  disabled switch with an info icon ("off for security"); `SetSettings` rejects the key.
- Page layout: main = keyboard follows (the group's `keyboard_link`, like Ctrl; the local
  `policy.keyboard_follow` veto is config.toml only), hold Ctrl to cross, sharing, appearance. "Show
  advanced settings" reveals crossing details (incl. flow out), network, slot labels, device,
  and a diagnostics card (daemon state, key id, arrangement counter). There is no Details page.
- Keyboard picker (shown while keyboard link is on): keyboards seen on this computer that pass
  the §7.7.1 test (a keyboard, not excluded, current slot not on USB, two or more wireless
  pairings), by name. A linked keyboard that isn't eligible here is shown but can't be chosen;
  none eligible shows "No compatible keyboard". Choosing one is a group edit, like Ctrl.

## 5. UI notes from spec §9

- Leave: a normal feature with a confirm dialog. Whether a non-owner's removal push is
  honoured is §5.6.4/§9.6 [OPEN]. Maintainer decision (2026-12-08): ship it rather than gate
  it, and settle the question with the post-leave capture in G5. Record the result in
  `QUESTIONS.md`.
- Must never offer: reset/re-pair/regenerate (0x0021 fn 2), show/copy/export of the key or
  identifier, account sign-in (§9.7).
- Arrangement edits (order, layout, Ctrl) are pushed as non-owner edits (§5.6.4 [OPEN]);
  macOS accepted them live (QUESTIONS.md).
- Tray icon states: daemon down / unconfigured / configured-idle / mouse here / mouse
  elsewhere / problem.

## 6. Milestones

| # | Work | You run |
|---|---|---|
| G1 | `linflow-ipc` + daemon D-Bus serving properties | `busctl --user introspect io.github.logannetworking.Linflow /io/github/logannetworking/Linflow`; `busctl --user monitor io.github.logannetworking.Linflow` while crossing screens → `Holder` changes |
| G2 ✓ | Window layout "D" (sidebar; arrangement area with computer boxes; slot table with OS from the device), tray, theme (system/light/dark) and zoom (GUI prefs in `$XDG_CONFIG_HOME/linflow/gui.json`). Mockups: design canvas "linflow window design" | launch `linflow-gui`; icon follows mouse handoff; stop the service → "daemon not running" |
| G3 | Arrangement view | matches Options+ layout on the Mac |
| G4 ✓ | Settings: Get/SetSettings, config writer, live apply, Ctrl toggle, Restart now | toggle keyboard follow, cross without restart, behaviour changes |
| G5 ✓ | Start/Restart from window and tray, autostart toggle, packaging (GUI binary, .desktop, icon; unit `Type=dbus` + `ConfigurationDirectory`) | restart from tray; autostart on/off survives relogin |
| later | Leave / remove a computer (maintainer decision 2026-12-08: deferred). Needs: the 2-host §8.8 removal form, a decision for 3-host groups ([OPEN]), and removing a *single other* computer as the vendor app allows | Leave → check the Mac's app drops this computer; send me the post-leave log |

Each milestone: fmt + clippy clean, unit tests for the pure parts (settings validation,
live/restart classification, config round-trip, state → property mapping).

## 7. Needs your OK / input

Nothing open: the dependencies and the G5 config-as-code changes were approved and made.
