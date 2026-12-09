// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Linux desktop integration for flow (spec §6.7, §6.8), behind the `Desktop` trait. Backends:
//! - `kde`: KWin script reports cursor/screens over D-Bus, evdev on the shared mouse detects
//!   edge pressure and that we hold the device, uinput moves the cursor (closed loop, §6.7).

pub mod geometry;
pub mod kde;

use std::future::Future;
use std::pin::Pin;

use linflow_proto::packets::Edge;
use tokio::sync::mpsc;

use crate::config::FlowConfig;

#[derive(Debug, Clone, PartialEq)]
pub enum DesktopEvent {
    /// The shared mouse pushed against an outer edge.
    EdgeHit { edge: Edge, position: f32 },
    /// Input from the shared mouse arrived on this host (§6.5.0: we hold it).
    LocalActivity,
    /// A key was typed on a Logitech keyboard on this host: it is awake and answers HID++ now.
    KeyboardActivity,
}

/// What the daemon needs from a desktop backend (local policy; spec §6.7, §6.8 behaviour lives
/// in each backend). A backend reports edge hits and activity through the `DesktopEvent`
/// channel given to its constructor; `start` below picks one by `[flow] backend` name.
pub trait Desktop: Send + Sync + std::fmt::Debug {
    /// Warp the cursor to `position` (0..1) along `edge` of the outer screen bounds (§6.7).
    fn place(&self, edge: Edge, position: f32);
    /// Ctrl state from any local keyboard; `None` if unreadable (callers fail closed, §6.8).
    fn ctrl_held(&self) -> Option<bool>;
    /// Best-effort teardown on shutdown.
    fn stop(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// Start the backend named in config. `Ok(None)` for "none".
pub async fn start(
    cfg: FlowConfig,
    wpid: u16,
    events: mpsc::UnboundedSender<DesktopEvent>,
) -> anyhow::Result<Option<Box<dyn Desktop>>> {
    match cfg.backend.as_str() {
        "kde" => Ok(Some(Box::new(kde::Kde::start(cfg, wpid, events).await?))),
        "none" => Ok(None),
        other => anyhow::bail!("unknown desktop backend {other:?} (expected \"kde\" or \"none\")"),
    }
}
