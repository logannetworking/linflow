// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Passive watch for receiver device-connection notifications (spec §7.8 "Device arrival"
//! [INFERRED: public HID++ docs]). Read-only: never writes to the device. Only connection
//! notifications leave this module; every other report is discarded and wiped.

use std::io;
use std::path::Path;
use std::time::Duration;

use zeroize::Zeroize;

use crate::report::{REPORT_SHORT, SHORT_LEN};
use crate::transport::{CrateOnly, Hidraw, Transport};

/// HID++ 1.0 sub id of the receiver's device-connection notification (public HID++ docs).
pub const DEVICE_CONNECTION: u8 = 0x41;

/// A paired device's link came up or went down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connection {
    pub device_index: u8,
    pub linked: bool,
}

/// Parse a device-connection notification: `10 idx 41 proto flags …`. In `flags`, bit 6 set
/// means the link is *not* established (public HID++ 1.0 docs, as used by Solaar).
pub fn parse_connection(buf: &[u8]) -> Option<Connection> {
    if buf.len() < SHORT_LEN || buf.first() != Some(&REPORT_SHORT) {
        return None;
    }
    if buf.get(2) != Some(&DEVICE_CONNECTION) {
        return None;
    }
    let flags = *buf.get(4)?;
    Some(Connection {
        device_index: *buf.get(1)?,
        linked: flags & 0x40 == 0,
    })
}

/// Reads one hidraw node and yields only connection notifications.
pub struct ConnectionWatcher {
    transport: Hidraw,
}

impl ConnectionWatcher {
    pub fn open(node: &Path) -> io::Result<Self> {
        Ok(Self {
            transport: Hidraw::open(node)?,
        })
    }

    /// The next connection notification, or `None` after `timeout` without one.
    pub fn next(&mut self, timeout: Duration) -> io::Result<Option<Connection>> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let Some(mut buf) = self.transport.read_report(CrateOnly::new(), left)? else {
                return Ok(None);
            };
            let c = parse_connection(&buf);
            buf.zeroize(); // other reports may be anything, including identifier bytes
            if c.is_some() {
                return Ok(c);
            }
        }
    }
}
