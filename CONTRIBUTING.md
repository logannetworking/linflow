<!-- SPDX-FileCopyrightText: The linflow contributors -->
<!-- SPDX-License-Identifier: MPL-2.0 -->
# Contributing to linflow

Thanks for helping. linflow is a clean-room implementation, so a few rules are stricter than
usual. Please read them before sending a change.

## Clean-room rules

The **only** description of the protocol is `spec/` (README.md, chapters 01–09,
`vectors/vectors.json`).

- Do not use, decompile or read Logitech software, or any other project's reimplementation of
  this protocol, and do not base changes on memory of them.
- Allowed references: public standards (RFCs, NIST: AES-GCM, X25519/RFC 7748, SHA-2), public
  HID++ 2.0 documentation, and the public projects the spec names (thekogans, Solaar).
- If the spec doesn't answer something, open an issue describing the gap instead of guessing.
  Black-box observations of real peers (what you saw on the wire or on the device) are welcome
  in issues; they are how the spec improves.
- `spec/` changes come from the analysis side. Pull requests should not edit it.

Evidence labels in the spec drive the implementation:

- **[CONFIRMED]**: a hard requirement. Implement exactly and cover with a test.
- **[INFERRED]**: implement tolerantly (accept liberally, send conservatively).
- **[OPEN]**: never depend on a guess. Make it a config knob with the spec's tested value as
  default, or reject/ignore the input and log it once at `warn` with the spec section.

Cite the spec next to protocol code: `// spec §5.3.1 [CONFIRMED]`. Code with no citation is
local policy and should say so.

## Safety rules

- **Never send HID++ feature 0x0021 function 2** (RegenerateIdentifier, spec §7.0). It
  irreversibly breaks every Flow pairing of the device. The allow-list in `linflow-hidpp` and its
  test enforce this; neither may be weakened or removed. Fuzzers and debug tools skip 0x0021 or
  use functions 0 and 1 only.
- **The device identifier and master key are secrets.** Never log, print, `Debug`-format,
  serialize, persist or send them. Keep them in the `Secret*` newtypes. Diagnostics may show the
  `key_id` or a truncated fingerprint. The same applies to X25519 private keys and session keys.
  The only persisted secret is the derived master key in `keycache.rs`.
- Nothing secret on the D-Bus interface: no identifier, key, devid or serial.
- Clipboard and drag-and-drop stay off unless the user explicitly opts in.
- Test vectors and fixtures use the spec's synthetic values, never real hostnames, serials or
  personal data.

## Code conventions

- Rust edition 2024, stable toolchain. Before every commit:
  `cargo fmt --all && cargo clippy --all-targets -- -D warnings && cargo test --workspace`
  (CI runs the same).
- `linflow-proto` stays sans-IO: no sockets, clock, RNG or async; time and randomness are
  injected. `#![forbid(unsafe_code)]` there; `unsafe` elsewhere only for ioctls, in one module,
  with a `// SAFETY:` comment.
- No `unwrap`/`expect`/indexing panics on wire data. Parsers are bounds-checked, never allocate
  from a length before checking it against the bytes available, and reject trailing bytes where
  the spec says a body parses exactly.
- Errors: `thiserror` in libraries, `anyhow` in binaries. Logging: `tracing`.
- Wire constants (ports, type names, cipher-suite string) are defined once in `linflow-proto`.
- Tests load `spec/vectors/vectors.json` through `linflow-testvectors` (never copy vectors into
  code) and are named after the spec section they cover (`sec_2_4_frame_no_session_header`).
- Every file starts with:
  ```
  // SPDX-FileCopyrightText: The linflow contributors
  // SPDX-License-Identifier: MPL-2.0
  ```

## Where things are

`docs/ARCHITECTURE.md` explains the code layout, the daemon loop and how to add a desktop
backend. `docs/TESTING.md` is the live checklist run before a release.

## Licence

By contributing you agree that your contribution is licensed under MPL-2.0 (code) or, for
changes to `spec/`, CC-BY-4.0 (text) and CC0-1.0 (`spec/vectors/`).
