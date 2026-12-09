// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Find Logitech HID++ hidraw nodes via sysfs, and devices behind them.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use crate::call::{FEATURE_CHANGE_HOST, FEATURE_CRYPTO_IDENTIFIER};
use crate::device::{Device, HidppError};
use crate::report::DIRECT_DEVICE_INDEX;
use crate::transport::Hidraw;

pub const LOGITECH_VENDOR: u32 = 0x046D;

/// A hidraw node belonging to Logitech whose report descriptor declares HID++ reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidrawNode {
    pub path: PathBuf,
    pub name: String,
    pub product_id: u32,
    pub bus: u32,
}

impl HidrawNode {
    /// Receivers (USB) address devices by pairing slot; Bluetooth devices are direct (§7.1).
    pub fn is_receiver(&self) -> bool {
        self.bus == 0x0003 && self.name.contains("Receiver")
    }
}

/// List HID++-capable Logitech hidraw nodes.
pub fn hidpp_nodes() -> Vec<HidrawNode> {
    let mut out = Vec::new();
    let Ok(dir) = fs::read_dir("/sys/class/hidraw") else {
        return out;
    };
    for entry in dir.flatten() {
        let sys = entry.path();
        let Ok(uevent) = fs::read_to_string(sys.join("device/uevent")) else {
            continue;
        };
        let mut bus = 0;
        let mut vendor = 0;
        let mut product = 0;
        let mut name = String::new();
        for line in uevent.lines() {
            if let Some(v) = line.strip_prefix("HID_ID=") {
                let parts: Vec<u32> = v
                    .split(':')
                    .filter_map(|p| u32::from_str_radix(p, 16).ok())
                    .collect();
                if let [b, ven, prod] = parts[..] {
                    bus = b;
                    vendor = ven;
                    product = prod;
                }
            } else if let Some(v) = line.strip_prefix("HID_NAME=") {
                name = v.to_owned();
            }
        }
        if vendor != LOGITECH_VENDOR {
            continue;
        }
        let Ok(desc) = fs::read(sys.join("device/report_descriptor")) else {
            continue;
        };
        // HID++ nodes declare Report ID 0x10 or 0x11 (short/long) — item `85 10` / `85 11`.
        let hidpp = desc
            .windows(2)
            .any(|w| w == [0x85, 0x10] || w == [0x85, 0x11]);
        if !hidpp {
            continue;
        }
        out.push(HidrawNode {
            path: PathBuf::from("/dev").join(entry.file_name()),
            name,
            product_id: product,
            bus,
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// A Flow-capable device candidate: lists both 0x0021 and 0x1814 (spec §7.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub node: HidrawNode,
    pub device_index: u8,
}

/// Probe every node for Flow-capable devices. Only devices currently on this host answer.
/// Uses a short timeout; receivers answer an empty slot with an immediate HID++ 1.0 error.
pub fn find_flow_devices() -> Vec<Candidate> {
    find_with(|dev| {
        Ok(dev.has_feature(FEATURE_CRYPTO_IDENTIFIER)? && dev.has_feature(FEATURE_CHANGE_HOST)?)
    })
}
/// Probe every node for devices with 0x1814 (Easy-Switch), e.g. a linked keyboard that is not
/// itself Flow-capable (spec §7.7). Only devices currently on this host answer.
pub fn find_change_host_devices() -> Vec<Candidate> {
    find_with(|dev| dev.has_feature(FEATURE_CHANGE_HOST))
}

fn find_with(pred: impl Fn(&mut Device<Hidraw>) -> Result<bool, HidppError>) -> Vec<Candidate> {
    let mut out = Vec::new();
    for node in hidpp_nodes() {
        let indices: Vec<u8> = if node.is_receiver() {
            (1..=6).collect()
        } else {
            vec![DIRECT_DEVICE_INDEX]
        };
        for idx in indices {
            let Ok(t) = Hidraw::open(&node.path) else {
                break;
            };
            let mut dev = Device::new(t, idx);
            dev.set_timeout(PROBE_TIMEOUT);
            let ok = dev.ping().and_then(|()| pred(&mut dev)).unwrap_or(false);
            if ok {
                out.push(Candidate {
                    node: node.clone(),
                    device_index: idx,
                });
            }
        }
    }
    out
}

/// Diagnostic scan: every node/index tried and what happened.
pub fn scan_report() -> Vec<(HidrawNode, u8, Result<bool, HidppError>)> {
    let mut out = Vec::new();
    for node in hidpp_nodes() {
        let indices: Vec<u8> = if node.is_receiver() {
            (1..=6).collect()
        } else {
            vec![DIRECT_DEVICE_INDEX]
        };
        for idx in indices {
            let res = Hidraw::open(&node.path)
                .map_err(HidppError::from)
                .and_then(|t| {
                    let mut dev = Device::new(t, idx);
                    dev.set_timeout(PROBE_TIMEOUT);
                    probe(&mut dev)
                });
            out.push((node.clone(), idx, res));
        }
    }
    out
}

/// Per-request wait while probing. Bolt devices waking from sleep can need ~1 s (local policy).
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

fn probe(dev: &mut Device<Hidraw>) -> Result<bool, HidppError> {
    dev.ping()?;
    Ok(dev.has_feature(FEATURE_CRYPTO_IDENTIFIER)? && dev.has_feature(FEATURE_CHANGE_HOST)?)
}
