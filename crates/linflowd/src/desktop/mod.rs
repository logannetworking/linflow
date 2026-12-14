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
    /// The USB product id of the receiver the shared device is on, once found. Receivers that
    /// do not split per-device input nodes (Bolt) report the mouse under this id.
    fn set_receiver_product(&self, _product: u16) {}
    /// Best-effort teardown on shutdown.
    fn stop(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// USB product id of the HID device behind a hidraw node, from sysfs (`HID_ID=bus:vendor:product`).
pub fn hidraw_product(node: &std::path::Path) -> Option<u16> {
    let name = node.file_name()?.to_str()?;
    let uevent = std::fs::read_to_string(format!("/sys/class/hidraw/{name}/device/uevent")).ok()?;
    parse_hid_id_product(&uevent)
}

fn parse_hid_id_product(uevent: &str) -> Option<u16> {
    let id = uevent.lines().find_map(|l| l.strip_prefix("HID_ID="))?;
    let product = id.split(':').nth(2)?;
    u16::try_from(u32::from_str_radix(product, 16).ok()?).ok()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hid_id_product_parses() {
        let ev = "DRIVER=logitech-djreceiver\nHID_ID=0003:0000046D:0000C548\nHID_NAME=Logitech USB Receiver\n";
        assert_eq!(parse_hid_id_product(ev), Some(0xC548));
        assert_eq!(parse_hid_id_product("HID_ID=0003:0000046D"), None);
        assert_eq!(parse_hid_id_product("HID_ID=0003:0000046D:1FFFFF"), None);
        assert_eq!(parse_hid_id_product("DRIVER=x"), None);
    }
}
