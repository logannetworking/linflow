// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! The control interface between `linflowd` and its clients (GUI, `busctl`): D-Bus names, the
//! status value types, and a client proxy. Local policy, not protocol: nothing here is on the
//! Flow wire.
//!
//! Nothing secret crosses this interface (CLAUDE.md, spec §9.7): no device identifier, master
//! key, devid/serial or session key. The device is identified by its `key_id` (spec §2.3, not
//! secret).
//!
//! D-Bus has no optional values, so "unknown" is a sentinel: `-1` for slots, `""` for strings.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use zbus::{OwnedVariant, Type, Variant};

/// Well-known bus name owned by the daemon on the session bus.
pub const BUS_NAME: &str = "io.github.logannetworking.Linflow";
/// Object path of the daemon object.
pub const OBJECT_PATH: &str = "/io/github/logannetworking/Linflow";
/// Interface name. The trailing number is the API version: a breaking change adds `Linflow2`
/// alongside instead of changing this one.
pub const INTERFACE: &str = "io.github.logannetworking.Linflow1";

/// `KeyboardChannel` / slot value meaning "not set" (spec §5.6.1: `keyboard_channel` UNSET).
pub const UNSET: u32 = u32::MAX;

/// Daemon lifecycle as shown to users.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifecycle {
    /// First run, nothing cached: waiting for the shared device and for a peer's discovery
    /// frame confirming which device is shared.
    Starting,
    /// No peers: silent, waiting to be added (spec §8.2).
    Unconfigured,
    /// At least one peer (spec §8.3).
    Configured,
}

impl Lifecycle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Unconfigured => "unconfigured",
            Self::Configured => "configured",
        }
    }

    /// Unknown strings (a newer daemon) are `None`; clients should show them verbatim.
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Starting, Self::Unconfigured, Self::Configured]
            .into_iter()
            .find(|l| l.as_str() == s)
    }
}

/// State of our session with one peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPhase {
    /// No session.
    None,
    /// Dialing / handshake in progress.
    Connecting,
    /// Handshake done, device-connect not yet answered.
    Established,
    /// Device-connect answered: the peer shows us as connected (spec §5.5).
    Connected,
}

impl SessionPhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Connecting => "connecting",
            Self::Established => "established",
            Self::Connected => "connected",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::None,
            Self::Connecting,
            Self::Established,
            Self::Connected,
        ]
        .into_iter()
        .find(|p| p.as_str() == s)
    }
}

/// The shared device, as far as this host knows it.
#[derive(
    Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type, Variant, OwnedVariant,
)]
pub struct DeviceStatus {
    /// The device has been found on this host's receiver since the daemon started.
    pub bound: bool,
    /// Hex key id (spec §2.3). Not secret. Empty while starting.
    pub key_id: String,
    /// Easy-Switch slot count, 0 if not read yet.
    pub nb_hosts: u8,
}

/// One known peer computer.
#[derive(
    Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type, Variant, OwnedVariant,
)]
pub struct PeerStatus {
    pub host_id: String,
    /// The peer's Easy-Switch slot (spec §5.6.1).
    pub slot: u32,
    pub last_ip: String,
    /// Added but not yet listed in an arrangement (spec §8.4).
    pub provisional: bool,
    /// [`SessionPhase::as_str`].
    pub session: String,
    /// Flow may cross to it now (live session or recent discovery, spec §6.4).
    pub present: bool,
    /// Why the last session ended, if it failed. Empty otherwise.
    pub last_error: String,
}

/// One slot of the arrangement (spec §5.6.1).
#[derive(
    Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type, Variant, OwnedVariant,
)]
pub struct SlotStatus {
    /// Empty for an empty or removed slot (spec §5.6.1a).
    pub host_id: String,
    pub channel: u32,
    /// [`UNSET`] if none.
    pub keyboard_channel: u32,
    /// False when disabled (`enabled` byte, spec §5.6.1): no flow to or from it.
    pub enabled: bool,
}

/// The last arrangement received or pushed (spec §5.6). Read-only (§5.6.4).
#[derive(
    Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type, Variant, OwnedVariant,
)]
pub struct ArrangementStatus {
    /// False until one has been received; every other field is then empty/zero.
    pub known: bool,
    /// `horizontal`, `vertical`, or what the peer sent.
    pub layout: String,
    pub counter: u32,
    /// In arrangement order.
    pub slots: Vec<SlotStatus>,
    pub copy_paste: bool,
    pub drag_drop: bool,
    pub keyboard_link: bool,
    pub ctrl_required: bool,
}

/// What the shared device stores for one Easy-Switch slot (spec §7.6). Read by the daemon
/// while the device is on this host and cached, so it may be stale. Cosmetic.
#[derive(
    Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type, Variant, OwnedVariant,
)]
pub struct DeviceSlot {
    /// 0-based Easy-Switch slot.
    pub slot: u8,
    pub paired: bool,
    /// Friendly name stored on the device, possibly empty.
    pub name: String,
    /// 0 unknown/unread, 1 Windows, 2 Windows Embedded, 3 Linux, 4 ChromeOS, 5 Android,
    /// 6 macOS (spec §7.6.3).
    pub os_type: u8,
    pub os_major: u8,
    pub os_minor: u16,
    pub os_patch: u16,
}

impl DeviceSlot {
    /// "macOS 15.2", "Linux 7.3", or "" when unknown. Patch is left out: the device keeps
    /// what each host wrote, which is often stale at that level.
    pub fn os_label(&self) -> String {
        let name = match self.os_type {
            1 => "Windows",
            2 => "Windows Embedded",
            3 => "Linux",
            4 => "ChromeOS",
            5 => "Android",
            6 => "macOS",
            _ => return String::new(),
        };
        if self.os_major == 0 {
            name.to_owned()
        } else {
            format!("{name} {}.{}", self.os_major, self.os_minor)
        }
    }
}

/// A keyboard for the linked-keyboard picker (spec §7.7.1): one seen on this computer, or the
/// one the arrangement links. Identified by an opaque `reference`, never devid/serial.
#[derive(
    Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type, Variant, OwnedVariant,
)]
pub struct KeyboardStatus {
    pub reference: String,
    /// Display name; for a linked keyboard never seen here, empty.
    pub name: String,
    /// May be offered in the picker (§7.7.1 listing test).
    pub eligible: bool,
    /// The arrangement links this keyboard.
    pub linked: bool,
}

/// An active condition worth showing the user (spec §9.8). Stays listed while it holds.
#[derive(
    Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type, Variant, OwnedVariant,
)]
pub struct Problem {
    /// Stable machine code, e.g. `own_slot_unknown`. See [`problem`].
    pub code: String,
    /// Spec section, e.g. `§7.5.1`.
    pub section: String,
    /// The peer concerned, or empty.
    pub host: String,
    /// Human-readable English text.
    pub message: String,
}

/// Stable problem codes.
pub mod problem {
    /// The shared device has not been on this computer yet, so its key is unknown (§7.1).
    pub const DEVICE_NOT_HERE: &str = "device_not_here";
    /// This computer's Easy-Switch slot is unknown (§7.5.1).
    pub const OWN_SLOT_UNKNOWN: &str = "own_slot_unknown";
    /// The last session with a peer failed (§3.6, §2.3).
    pub const SESSION_FAILED: &str = "session_failed";
    /// A known peer's frames carry another device's key id (§7.3).
    pub const OTHER_DEVICE: &str = "other_device";
    /// Another peer removed this computer from the arrangement (§8.8).
    pub const REMOVED: &str = "removed";
}

/// Everything the daemon publishes. Each field is one D-Bus property of the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// [`Lifecycle::as_str`].
    pub lifecycle: String,
    pub host_id: String,
    /// Our 0-based Easy-Switch slot, -1 if unknown.
    pub own_slot: i32,
    pub device: DeviceStatus,
    /// Host id of the computer holding the mouse (ours included), `""` if unknown (spec §6.5.0).
    pub holder: String,
    pub peers: Vec<PeerStatus>,
    pub arrangement: ArrangementStatus,
    pub problems: Vec<Problem>,
    /// Labels of every Easy-Switch slot, from the device (may be empty if never read).
    pub device_slots: Vec<DeviceSlot>,
    /// Keyboards for the linked-keyboard picker.
    pub keyboards: Vec<KeyboardStatus>,
}

impl Status {
    /// Before the device is found (first run without a cached key).
    pub fn starting(host_id: &str) -> Self {
        Self {
            lifecycle: Lifecycle::Starting.as_str().to_owned(),
            host_id: host_id.to_owned(),
            own_slot: -1,
            device: DeviceStatus::default(),
            holder: String::new(),
            peers: vec![],
            arrangement: ArrangementStatus::default(),
            device_slots: vec![],
            keyboards: vec![],
            problems: vec![Problem {
                code: problem::DEVICE_NOT_HERE.to_owned(),
                section: "§7.1".to_owned(),
                host: String::new(),
                message: "Waiting for the mouse and your other computer: switch the mouse here once, and keep Flow running on the other computer."
                    .to_owned(),
            }],
        }
    }
}

/// Client proxy for the daemon object.
#[zbus::proxy(
    interface = "io.github.logannetworking.Linflow1",
    default_service = "io.github.logannetworking.Linflow",
    default_path = "/io/github/logannetworking/Linflow"
)]
pub trait Linflow {
    #[zbus(property)]
    fn lifecycle(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn host_id(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn own_slot(&self) -> zbus::Result<i32>;
    #[zbus(property)]
    fn device(&self) -> zbus::Result<DeviceStatus>;
    #[zbus(property)]
    fn holder(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn peers(&self) -> zbus::Result<Vec<PeerStatus>>;
    #[zbus(property)]
    fn arrangement(&self) -> zbus::Result<ArrangementStatus>;
    #[zbus(property)]
    fn problems(&self) -> zbus::Result<Vec<Problem>>;
    #[zbus(property)]
    fn device_slots(&self) -> zbus::Result<Vec<DeviceSlot>>;
    #[zbus(property)]
    fn keyboards(&self) -> zbus::Result<Vec<KeyboardStatus>>;

    /// Link another keyboard for the whole Flow group (spec §7.7.1), by its `reference` from
    /// the `Keyboards` property. Pushed to connected peers.
    fn set_linked_keyboard(&self, reference: &str) -> zbus::Result<()>;

    /// Look for keyboards on this computer now (slow; the result arrives as a `Keyboards`
    /// change).
    fn refresh_keyboards(&self) -> zbus::Result<()>;

    /// Rearrange: `layout` is "horizontal" or "vertical"; `order` lists the arrangement's
    /// computers by host id, left→right (or top→bottom), each exactly once. Pushed to connected
    /// peers as an arrangement edit any peer may make (spec §5.6.4). Fails with `InvalidArgs` and a readable
    /// message if it cannot be applied.
    fn set_arrangement(&self, layout: &str, order: &[&str]) -> zbus::Result<()>;

    /// Turn "crossing requires Ctrl" on or off for the whole Flow group: pushed to connected
    /// peers as an arrangement edit (spec §5.6.1 `ctrl_key`, §5.6.4).
    fn set_ctrl_required(&self, on: bool) -> zbus::Result<()>;

    /// Turn "keyboard follows the mouse" on or off for the whole Flow group: pushed to
    /// connected peers as an edit of the arrangement (spec §5.6.1 `keyboard_link`).
    fn set_keyboard_link(&self, on: bool) -> zbus::Result<()>;

    /// Disable or enable a computer (this one or another) for the whole Flow group: no
    /// crossing to or from a disabled one. Pushed to connected peers as an edit of its
    /// record's `enabled` byte (spec §5.6.1).
    fn set_computer_enabled(&self, host_id: &str, on: bool) -> zbus::Result<()>;

    /// Remove a computer (this one or the other) from a two-computer Flow group: pushes the
    /// spec §8.8 removal form to the other computer if it is connected, and forgets it either
    /// way. Fails with `InvalidArgs` and a readable message for larger groups.
    fn remove_computer(&self, host_id: &str) -> zbus::Result<()>;

    /// Shut down cleanly and start again (same command line), e.g. to apply settings that
    /// need a restart. Replies before it goes.
    fn restart(&self) -> zbus::Result<()>;

    /// Experimental: act like a computer whose "add a computer" screen is open, for the
    /// returned number of seconds (spec §8.4 only saw this started on the native side).
    fn start_add(&self) -> zbus::Result<u32>;

    /// End add mode early; does nothing if it is not running.
    fn stop_add(&self) -> zbus::Result<()>;

    /// Every GUI-editable setting by dotted key ([`settings`]).
    fn get_settings(&self) -> zbus::Result<std::collections::HashMap<String, OwnedVariant>>;

    /// Validate all, write the config file, apply live keys. Returns the changed keys that need
    /// a daemon restart. Invalid input is an `InvalidArgs` error and nothing is written.
    fn set_settings(
        &self,
        changes: std::collections::HashMap<&str, Variant<'_>>,
    ) -> zbus::Result<Vec<String>>;
}

/// GUI-editable settings: keys, value types and their D-Bus form.
pub mod settings {
    use super::{OwnedVariant, Variant};

    pub const KEYBOARD_FOLLOW: &str = "policy.keyboard_follow";
    pub const FLOW_OUT: &str = "policy.flow_out";
    /// Not editable: sharing stays off (shown in the GUI as a locked switch).
    pub const ALLOW_SHARING: &str = "policy.allow_sharing";
    pub const WRITE_SLOT_NAME: &str = "policy.write_slot_name";
    pub const SHORTER_SLOT_NAME: &str = "policy.shorter_slot_name";
    pub const WRITE_SLOT_OS: &str = "policy.write_slot_os";
    pub const ASSERT_KEYBOARD_CHANNEL: &str = "policy.assert_keyboard_channel";
    pub const DEBOUNCE_MS: &str = "flow.debounce_ms";
    pub const COOLDOWN_MS: &str = "flow.cooldown_ms";
    pub const EDGE_PRESSURE: &str = "flow.edge_pressure";
    pub const REARM_PX: &str = "flow.rearm_px";
    pub const OWN_SLOT: &str = "own_slot";
    pub const HIDRAW: &str = "device.hidraw";
    pub const DEVICE_INDEX: &str = "device.device_index";
    pub const INTERFACE: &str = "network.interface";
    pub const UNICAST_TARGETS: &str = "network.unicast_targets";
    pub const SESSION_LISTEN: &str = "session.listen";
    pub const SESSION_DIAL: &str = "session.dial";

    /// A setting's value. "Automatic" is `-1` for numbers and `""` for strings.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum SettingValue {
        Bool(bool),
        U64(u64),
        I64(i64),
        Str(String),
        StrList(Vec<String>),
    }

    impl SettingValue {
        /// From a D-Bus variant. Narrower integer types are accepted (busctl sends `u`/`i`).
        pub fn from_value(v: &Variant<'_>) -> Option<Self> {
            Some(match v {
                Variant::Variant(inner) => return Self::from_value(inner),
                Variant::Bool(b) => Self::Bool(*b),
                Variant::U64(n) => Self::U64(*n),
                Variant::U32(n) => Self::U64(u64::from(*n)),
                Variant::I64(n) => Self::I64(*n),
                Variant::I32(n) => Self::I64(i64::from(*n)),
                Variant::Str(s) => Self::Str(s.to_string()),
                Variant::Array(a) => Self::StrList(
                    a.iter()
                        .map(|x| match x {
                            Variant::Str(s) => Some(s.to_string()),
                            _ => None,
                        })
                        .collect::<Option<Vec<_>>>()?,
                ),
                _ => return None,
            })
        }

        pub fn to_value(&self) -> Variant<'static> {
            match self {
                Self::Bool(b) => Variant::from(*b),
                Self::U64(n) => Variant::from(*n),
                Self::I64(n) => Variant::from(*n),
                Self::Str(s) => Variant::from(s.clone()),
                Self::StrList(l) => Variant::from(l.clone()),
            }
        }

        pub fn to_owned_value(&self) -> OwnedVariant {
            // Only basic types and string arrays: never holds a file descriptor.
            OwnedVariant::try_from(self.to_value()).unwrap_or_else(|_| OwnedVariant::from(false))
        }
    }
}

#[cfg(test)]
mod settings_tests {
    #![allow(clippy::unwrap_used)]
    use super::settings::SettingValue;

    #[test]
    fn setting_values_round_trip_through_variants() {
        for v in [
            SettingValue::Bool(true),
            SettingValue::U64(2500),
            SettingValue::I64(-1),
            SettingValue::Str("eth0".into()),
            SettingValue::StrList(vec!["192.0.2.7".into()]),
            SettingValue::StrList(vec![]),
        ] {
            let owned = v.to_owned_value();
            assert_eq!(SettingValue::from_value(&owned), Some(v));
        }
        assert_eq!(
            SettingValue::from_value(&zbus::Variant::from(7u32)),
            Some(SettingValue::U64(7))
        );
        assert_eq!(SettingValue::from_value(&zbus::Variant::from(1.5f64)), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_agree() {
        assert_eq!(OBJECT_PATH, format!("/{}", BUS_NAME.replace('.', "/")));
        assert!(INTERFACE.starts_with(BUS_NAME));
    }

    #[test]
    fn enums_round_trip() {
        for l in [
            Lifecycle::Starting,
            Lifecycle::Unconfigured,
            Lifecycle::Configured,
        ] {
            assert_eq!(Lifecycle::parse(l.as_str()), Some(l));
        }
        for p in [
            SessionPhase::None,
            SessionPhase::Connecting,
            SessionPhase::Established,
            SessionPhase::Connected,
        ] {
            assert_eq!(SessionPhase::parse(p.as_str()), Some(p));
        }
        assert_eq!(Lifecycle::parse("future"), None);
    }

    #[test]
    fn signatures() {
        assert_eq!(DeviceStatus::SIGNATURE.to_string(), "(bsy)");
        assert_eq!(PeerStatus::SIGNATURE.to_string(), "(susbsbs)");
        assert_eq!(ArrangementStatus::SIGNATURE.to_string(), "(bsua(suub)bbbb)");
        assert_eq!(Problem::SIGNATURE.to_string(), "(ssss)");
        assert_eq!(DeviceSlot::SIGNATURE.to_string(), "(ybsyyqq)");
    }

    #[test]
    fn os_labels() {
        let mut s = DeviceSlot {
            os_type: 6,
            os_major: 15,
            os_minor: 2,
            ..Default::default()
        };
        assert_eq!(s.os_label(), "macOS 15.2");
        s.os_major = 0;
        assert_eq!(s.os_label(), "macOS");
        s.os_type = 0;
        assert_eq!(s.os_label(), "");
        s.os_type = 99;
        assert_eq!(s.os_label(), "");
    }
}
