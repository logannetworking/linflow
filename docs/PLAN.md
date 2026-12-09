# linflow — architecture proposal

Status: M1 done. M2–M4 code written, waiting for live tests (`docs/TESTING.md`).

Decided (2026-12-08):
- Three-crate workspace as in §1 (plus a test-only `linflow-testvectors`).
- Target desktop: KDE Plasma 6 on Wayland. Backend: a KWin script reports the cursor and
  screens over D-Bus, evdev on the shared mouse detects edge pressure, and uinput places the
  cursor (closed loop). It needs no portal consent dialog. Requires the `input` group.
- Test hardware: Bolt receiver.
- Secrets: the derived master key is cached in a 0600 file (`~/.local/state/linflow/device.key`),
  so the daemon starts without the mouse present. The identifier itself is never stored.

## 1. Workspace layout

| Crate | Contents | Depends on |
|---|---|---|
| `linflow-proto` | §1 encoding (SizeT, String, ByteVector, Buffer, FARS envelope); §2 frame codec + AES-GCM + device-key derivation + session KDF; §3 handshake state machines (initiator now, responder later); §4/§5/§6 packet types; §5.6 arrangement model + geometry (§5.6.1a, §6.4); §8 lifecycle state machine (peer table logic, add trigger, presence/removal). | RustCrypto only |
| `linflow-hidpp` | Report codec (pure), feature-index cache, typed calls (0x0000, 0x0003, 0x0021 fn0/1, 0x1814, 0x1815), the allow-list, hidraw transport + receiver enumeration. | `linflow-proto` (for `devid`/`serial` types only) |
| `linflowd` | tokio runtime; UDP discovery task; one task per peer session; lifecycle driver; device manager; desktop backend (edge/warp); config + state persistence; control socket. | both |
| `linflowctl` (M5) | status/arrangement CLI over a Unix socket. A GUI/tray can come later against the same socket. | proto types |

**Sans-IO core.** `linflow-proto` exposes things like:

```rust
let (hs, client_hello_frame) = Initiator::start(&device_key, host_id, &mut rng);
let established = hs.on_server_hello(frame_bytes)?;      // -> Session + PromoteConnection frame
session.seal(Packet::Heartbeat{..}, &mut rng) -> Vec<u8> // owns the outbound sequence counter
session.open(frame_bytes) -> Result<Packet, Close>       // enforces GUID/key_id/seq, §3.6
```

The sequence-number atomicity rule (§2.3) falls out naturally: one writer task owns `Session`
and every outbound packet goes through it via a channel.

Options considered:
- **(A, recommended) 3 crates as above.** Core is fuzzable and fully vector-tested with no
  hardware or network.
- (B) Split proto further (`-wire`, `-crypto`, `-session`). More ceremony, no testability gain yet.
- (C) Single crate with modules. Fastest start, but makes it easy to leak I/O into the core.

## 2. Runtime and crates

| Need | Recommendation | Alternative |
|---|---|---|
| Async | `tokio` (net, time, signal, `AsyncFd` for hidraw) | `smol`; or plain threads (sessions are few — viable, but timers/cancellation get messy) |
| AEAD | `aes-gcm` (RustCrypto, audited by NCC) | `ring` (fine, but one more C/asm dep; less idiomatic key types) |
| X25519 | `x25519-dalek` (with `zeroize`, `static_secrets` only in tests) | — |
| Hash | `sha2` | — |
| RNG | `rand_core` + `getrandom` (`OsRng`) | — |
| Secrets | `zeroize` + own `Secret<T>` newtypes; `subtle` for compares | `secrecy` crate |
| Errors / logs | `thiserror`, `anyhow` (bins), `tracing` + `tracing-subscriber` (journald) | — |
| Config | `serde` + `toml` | — |
| hidraw | direct `/dev/hidraw*` + `nix` ioctls, enumeration via `/sys/class/hidraw` (or `udev` crate) | `hidapi` crate (C lib, works, but blocking I/O and less control over timeouts) |
| systemd | `sd-notify` | — |

Deflate is not needed (§2.3: reject bit1), so no zlib dependency.

## 3. Vectors → tests

- `linflow-proto/tests/support` loads `spec/vectors/vectors.json` once (`include_str!` +
  `serde_json`, dev-dependency only) and gives typed accessors (`hex("ch4_discovery.beacon")`).
- Every vector is used in both directions: encode == bytes, decode(bytes) == value,
  decode→encode round-trip byte-identical.
- Frame vectors use a deterministic RNG stub that replays the vector's IV and padding.
- Handshake vectors: initiator built with fixed ids (d1/c1/e1/a0) and private key 11×32 must emit
  the ClientHello vector byte-exact; feeding the ServerHello vector must yield session key
  `99c476f5…`, then the initiator/responder first-frame vectors must seal/open byte-exact, and the
  swapped-seq0 negative case must be rejected.
- `linflow-hidpp`: ch7 vectors for request bytes and response parsing; allow-list test
  exhaustively over (0x0021, fn 0..=15).
- Plus: `cargo fuzz` targets for envelope, frame and packet decoders (no-panic), and proptest
  round-trips for SizeT/String/Buffer.
- A per-chapter test file in `linflow-proto/tests/` (`ch01_encoding.rs` …) keeps the mapping to
  the spec visible. A CI check fails if any `vectors.json` key is unused by tests.

## 4. Linux integration

### 4.1 hidraw
- Udev rule granting the active-seat user access (`TAG+="uaccess"`) to Logitech receiver /
  device hidraw nodes. Solaar's packaged rule already does this on many distros; we'd ship our
  own `70-linflow.rules` as an install-time option, not edit system config ourselves.
- Device manager task: enumerate once, resolve feature indices, keep a hot handle so a flow-out
  is a single write (§7.1.2, §7.5.2). Short (≈300 ms) request timeouts; never probe unpaired
  receiver slots. Watch receiver connection notifications for device arrival (§7.8).

### 4.2 Edge detection + cursor placement (**DECIDE**: which desktop(s) first)

This is the biggest non-protocol risk. Backends behind one `DesktopBackend` trait
(`watch_edges() -> Stream<EdgeHit>`, `cursor_pos()`, `warp(abs)`, `desktop_rects()`,
`ctrl_held()`):

| Backend | Edge detection | Warp | Notes |
|---|---|---|---|
| Wayland: **InputCapture portal + libei** | pointer barriers on the outer desktop edges; activation gives the cursor position | after flow-in, absolute motion via **RemoteDesktop portal / libei**; closed-loop relative fallback (§6.7) | Purpose-built for this. GNOME ≥45, KDE Plasma ≥6.x; not wlroots/Hyprland yet. One-time user consent dialog. |
| X11 | XFixes pointer barriers (+XInput2 for barrier events) | `XWarpPointer` | Easy, reliable. |
| Compositor-specific (Hyprland IPC, KWin script, GNOME extension) | cursor polling or compositor hooks | compositor dispatch | Fallback for compositors without InputCapture. |
| evdev + uinput (compositor-agnostic) | track cursor by integrating relative events | uinput relative closed-loop | Fragile (accel, multiple pointers), needs `input` group; last resort. |

Recommendation: start with whichever matches your daily desktop, keep the trait from day one.

### 4.3 systemd user service
- `linflowd.service` in the user manager, `Type=notify`, `WantedBy=graphical-session.target`
  (portals and `WAYLAND_DISPLAY` need the graphical session), `Restart=on-failure`,
  hardening (`NoNewPrivileges`, `ProtectSystem=strict`, `PrivateTmp`, restricted address
  families to UNIX/INET/INET6/NETLINK).
- Ports 59869–59871 are unprivileged; firewall needs UDP 59870/59871 inbound (and TCP 59869 only
  if we ever act as responder). The package never changes firewall rules; its setup note says
  `sudo ufw allow linflow` (open to any source; local policy, decided 2026-12-08).

## 5. Config and state (§8.2)

XDG paths, files mode 0600, atomic writes (tmp + fsync + rename).

`~/.config/linflow/config.toml` — user-edited, never written by the daemon:
- `host_id` override, `own_slot` override (§7.5.1 step 1), device selection (`devid`/`serial`
  or hidraw path), interface/broadcast selection (multi-NIC is OPEN, §4.1)
- policy: `clipboard = false`, `drag_drop = false`, `keyboard_follow`, local "disable flow-out"
- OPEN-item knobs with spec-tested defaults: `initiate_discovery_flag = 1`, discovery period
  2 s, heartbeat 1 s, add-trigger mode (`flag1` strict vs `any-ping` legacy), redial backoff
  2→60 s, edge tuning (debounce 1 s, cool-down 2.5 s, re-arm 40 px), static edge→slot fallback.

`~/.local/state/linflow/state.toml` (or JSON) — daemon-owned:
- own host id (generated once from short hostname, then frozen, §8.9), own slot (last device read)
- device identity: `devid`, `serial`, `key_id` (not secret)
- peer table keyed by host id: `devid`, `serial`, peer slot, last-seen IP, `provisional`,
  `seen_self`, provisional-since, sessions-while-provisional
- last arrangement: raw SettingsPacket body (hex) + counter

**Secrets** (**DECIDE**): the master key needs the device on this host to derive. If it's on
another host at startup we can't decrypt discovery at all. Options:
1. **(recommended)** Cache the 32-byte identifier in the **Secret Service** (libsecret via the
   `secret-service`/`keyring` crate; GNOME Keyring / KWallet), derive the key in memory. Fall
   back to option 3 if no Secret Service is running.
2. `systemd-creds encrypt --user` (TPM/host-key sealed file). No GUI keyring dependency; needs
   recent systemd.
3. Never persist: require the device on this host at daemon start (user presses Easy-Switch
   once per boot). Zero secret storage, worse UX.

## 6. Milestones

Each ends in something testable. "You run" = live test on your Windows peer.

**M1 — encoding, frames, crypto (no hardware, no network).**
Envelope, SizeT/String/ByteVector/Buffer, frame seal/open with all §2.3 receiver bounds, device
key derivation, session KDF, all packet bodies of ch. 3–6 + Settings model + geometry, handshake
state machine against vectors. Done when: `cargo test` passes every vector in `vectors.json`,
fuzz targets run clean for N minutes, allow-list test exists (in a stub `linflow-hidpp`).

**M2 — HID++ read path + handshake + session; joins a real peer.**
hidraw enumeration, 0x0000/0x0003/0x0021 fn0-1/0x1814 fn0; key derivation from the real device;
`linflowd dial <ip>` debug command: handshake, 1 s heartbeats, ClientDeviceConnect, parse
ServerDeviceConnect/Settings/SetOwner/ClipboardUpdate.
- You run: `linflowd probe` (prints devid, serial, key_id, own slot, identifier *fingerprint*) —
  then `linflowd listen` for 10 s on the discovery ports: expect it to decrypt your Windows
  peer's InitiateDiscovery (proves key_id/master key are right; covers the multi-transport
  devid question, §7.3).
- You run: `linflowd dial <windows-ip>`: expect session up > 5 min with no reconnect,
  ServerDeviceConnect logged with the peer's host id/channel, SettingsPacket logged (decoded).

**M3 — discovery + add flow + lifecycle.**
UNCONFIGURED/CONFIGURED state machine, Beacon/Ping answering, periodic InitiateDiscovery,
add trigger, provisional peers, dial-on-discovery with backoff, slot assertion push (§5.6.4),
removal detection, persistence, systemd unit.
- You run: fresh state, open "add a computer" on Windows → expect linflow to appear, accept it,
  expect "connected" in Options+ and the arrangement pushed with clipboard/drag-drop off. Then
  restart linflowd / reboot → reconnects. Then remove it on Windows → linflow logs removal,
  goes UNCONFIGURED, stays silent. Plus the §8.4 (a)/(b) flag tests.

**M4 — flow-in and flow-out.**
InitiateFlow/SetCurrentHost handling, holder tracking (§6.5.0), 0x1814 fn1 hot path, keyboard
follow, desktop backend (edge barriers, warp), gating/debounce.
- You run: cross Windows→Linux at top/middle/bottom of the shared edge (expect proportional
  landing, no bounce-back); Linux→Windows likewise; swap order in Options+ and repeat; Ctrl-gate
  on/off; keyboard link on/off.

**M5 — arrangement + UI capabilities (§9).**
Control socket + `linflowctl status|peers|arrangement|leave`, 0x1815 slot name (and OS, opt-in),
error surfacing (§9.8), vertical layout, conflict reporting (§6.10). Optional tray later.

## 7. Spec gaps / ambiguities by milestone

Detailed questions for the analysis side are in `docs/QUESTIONS.md`.

| M | Gap | Blocking? | Plan until answered |
|---|---|---|---|
| M1 | None blocking. Deflate, multi-chunk, 9-byte SizeT are OPEN but all are "reject". | no | reject + log |
| M2 | §7.3 which model-id word forms `devid` on multi-transport devices | **only if your mouse has >1 transport bit** | try each word, pick the one whose key_id matches a received discovery frame |
| M2 | §5.2 native 16-byte heartbeat; idle-timeout limit | no | accept both forms, send client form every 1 s |
| M2 | §3.6 native ServerHello timeout | no | 10 s |
| M3 | §8.4 does a flag-1 Ping ever arrive with the owner's add flow closed (false re-add after removal)? | partially — defines the add trigger | configurable trigger, default strict `flag1`, plus provisional expiry; your test (a)/(b) settles it |
| M3 | §4.4 unicast target set; §4.1 multi-NIC behaviour | no | broadcast on configured iface + unicast to last-seen IPs |
| M3 | §4.6 peer-liveness timeout | no | 10 s (matches §6.4 recommendation) |
| M3 | §8.4 whether owner needs a vendor account | no (your side) | — |
| M3 | §8.8 removal while offline | no | treat "absent from first Settings after a session where seen_self" as removal — **behind a flag, off by default** since it's untested and contradicts the add-in-progress rule |
| M4 | §6.3 reference rectangle on unequal multi-monitor desktops | depends on your monitor layout | desktop bounding box + clamp to nearest visible edge pixel |
| M4 | §6.5.0 reliable "device input arrived on our receiver" signal | not blocking | receiver connection notification, else first successful HID++ request |
| M4 | §6.9 keyboard index for flow-in/out (`keyboard_channel` vs mouse channel) | only if they differ on your setup | use `keyboard_channel` when set |
| M4 | §6.4/6.3 vertical layout + Top/Bottom edges never crossed live | no | implement, mark experimental |
| M4 | §6.4 native behaviour for absent peers | no | only cross to peers with a live session or discovery within 10 s |
| M5 | §5.6.2 corner layouts' geometry | no | no peer on any edge |
| M5 | §5.6.4 which fields a non-owner may change; counter conflicts | **blocks arrangement editing** from Linux | M5 is view-only until tested |
| M5 | §5.6/§8.8 slot `enabled` byte | no | preserve, ignore |
| M5 | §7.6.2 name shortening; §7.6.3 OS record effect | no | write only if new name ≥ old length; OS write off by default |
| M5 | §9.6 "leave from this side" effect on owner | no | document that owner still lists us |
| — | Linux as responder/owner; 3-host arrangements | out of scope v1 | — |
