<!-- SPDX-FileCopyrightText: The linflow contributors -->
<!-- SPDX-License-Identifier: MPL-2.0 -->
# Changelog

All notable changes to linflow. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.0.1] - 2026-12-14

### Fixed

- KDE: the mouse did not cross to another computer when another tool (for example OpenLogi)
  took over the receiver's mouse input and re-sent it through a virtual mouse.

### Changed

- Updated `owned_ttf_parser` to 0.25.3 (0.25.1 was yanked) and `ab_glyph` to 0.2.33 to match.

## [1.0.0] - 2026-12-09

First release.

### Added

- Join an existing Flow group, or add this computer from linflow.
- Remove from Flow, from linflow, in a group of two computers.
- Disable or enable a computer, from linflow or Options+: the mouse does not cross to or from a disabled one.
- Cross screen edges in both directions; the linked keyboard follows the mouse.
- Shared group settings, synced with Options+: arrangement (order and layout), hold Ctrl to
  cross, keyboard link and the linked keyboard.
- Keyboard picker listing keyboards seen on this computer by name, filtered to keyboards that
  can be linked.
- KDE Plasma 6 (Wayland) desktop backend.
- A window with one card per computer (which one is this computer, where the mouse is, and
  each peer’s connection), linked by a line that shows whether they are connected and
  whether crossing needs Ctrl; the group switches in a bottom bar, connection details on
  demand, and a Light/System/Dark switch in the header.
- The window renders on the CPU by default (about 30 MB); GPU rendering is an advanced setting.
- Settings window and tray icon, start at login.
- Arch Linux package, systemd user service, udev rule, ufw and firewalld profiles.

[Unreleased]: https://github.com/logannetworking/linflow/compare/v1.0.1...HEAD
[1.0.1]: https://github.com/logannetworking/linflow/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/logannetworking/linflow/releases/tag/v1.0.0
