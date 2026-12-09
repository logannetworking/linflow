// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! HID++ 2.0 access for linflow (spec ch. 7).
//!
//! Feature 0x0021 function 2 can never be sent: see [`call`] and the `allow_list` test.
#![forbid(unsafe_code)]

pub mod call;
pub mod device;
pub mod enumerate;
pub mod report;
pub mod transport;
pub mod watch;

pub use call::{Call, Forbidden, check_allowed};
pub use device::{
    Device, FirmwareInfo, HidppError, HostInfo, HostOs, NameWrite, ShorterName, SlotLabel,
};
pub use transport::{Hidraw, MockTransport, Transport};
pub use watch::{Connection, ConnectionWatcher};
