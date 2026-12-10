<!-- SPDX-FileCopyrightText: The linflow contributors -->
<!-- SPDX-License-Identifier: MPL-2.0 -->
# Changelog

All notable changes to linflow. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.0.0]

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
  each peer's connection), the group switches in a bottom bar, connection details on demand,
  and a System/Light/Dark switch in the header.
- Settings window and tray icon, start at login.
- Arch Linux package, systemd user service, udev rule, ufw and firewalld profiles.

[Unreleased]: https://github.com/logannetworking/linflow/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/logannetworking/linflow/releases/tag/v1.0.0
