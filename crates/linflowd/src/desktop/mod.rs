// SPDX-License-Identifier: GPL-3.0-or-later
//! Linux desktop integration for flow (spec §6.7, §6.8). Backends:
//! - `kde`: KWin script reports cursor/screens over D-Bus, evdev on the shared mouse detects
//!   edge pressure and that we hold the device, uinput moves the cursor (closed loop, §6.7).

pub mod geometry;
pub mod kde;

use linflow_proto::packets::Edge;

#[derive(Debug, Clone, PartialEq)]
pub enum DesktopEvent {
    /// The shared mouse pushed against an outer edge.
    EdgeHit { edge: Edge, position: f32 },
    /// Input from the shared mouse arrived on this host (§6.5.0: we hold it).
    LocalActivity,
    /// A key was typed on a Logitech keyboard on this host: it is awake and answers HID++ now.
    KeyboardActivity,
}
