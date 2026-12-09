// SPDX-License-Identifier: GPL-3.0-or-later
//! The Settings page's daemon settings: mapping from GetSettings, labels for "needs a restart",
//! and turning text fields into values. Pure.

use std::collections::BTreeMap;

use linflow_ipc::settings::{self as k, SettingValue};

/// Daemon settings as shown (mirrors `DaemonSettings` in ui/main.slint).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SettingsView {
    pub loaded: bool,
    pub keyboard_follow: bool,
    pub flow_out: bool,
    pub write_slot_name: bool,
    pub write_slot_os: bool,
    pub debounce_ms: i32,
    pub cooldown_ms: i32,
    pub edge_pressure: i32,
    pub rearm_px: i32,
    pub own_slot: i32,
    pub device_index: i32,
    pub hidraw: String,
    pub interface: String,
    pub unicast_targets: String,
    pub listen: bool,
    pub dial: bool,
}

impl SettingsView {
    pub fn from_map(m: &BTreeMap<String, SettingValue>) -> Self {
        let b = |key: &str| matches!(m.get(key), Some(SettingValue::Bool(true)));
        let n = |key: &str| match m.get(key) {
            Some(SettingValue::I64(v)) => i32::try_from(*v).unwrap_or(-1),
            Some(SettingValue::U64(v)) => i32::try_from(*v).unwrap_or(i32::MAX),
            _ => -1,
        };
        let s = |key: &str| match m.get(key) {
            Some(SettingValue::Str(v)) => v.clone(),
            Some(SettingValue::StrList(v)) => v.join(", "),
            _ => String::new(),
        };
        Self {
            loaded: true,
            keyboard_follow: b(k::KEYBOARD_FOLLOW),
            flow_out: b(k::FLOW_OUT),
            write_slot_name: b(k::WRITE_SLOT_NAME),
            write_slot_os: b(k::WRITE_SLOT_OS),
            debounce_ms: n(k::DEBOUNCE_MS),
            cooldown_ms: n(k::COOLDOWN_MS),
            edge_pressure: n(k::EDGE_PRESSURE),
            rearm_px: n(k::REARM_PX),
            own_slot: n(k::OWN_SLOT),
            device_index: n(k::DEVICE_INDEX),
            hidraw: s(k::HIDRAW),
            interface: s(k::INTERFACE),
            unicast_targets: s(k::UNICAST_TARGETS),
            listen: b(k::SESSION_LISTEN),
            dial: b(k::SESSION_DIAL),
        }
    }
}

/// Every key the GUI may send.
pub const GUI_KEYS: &[&str] = &[
    k::KEYBOARD_FOLLOW,
    k::FLOW_OUT,
    k::WRITE_SLOT_NAME,
    k::WRITE_SLOT_OS,
    k::DEBOUNCE_MS,
    k::COOLDOWN_MS,
    k::EDGE_PRESSURE,
    k::REARM_PX,
    k::OWN_SLOT,
    k::HIDRAW,
    k::DEVICE_INDEX,
    k::INTERFACE,
    k::UNICAST_TARGETS,
    k::SESSION_LISTEN,
    k::SESSION_DIAL,
];

/// A text field's value: the address list splits on commas and spaces; others are trimmed.
pub fn text_value(key: &str, text: &str) -> SettingValue {
    if key == k::UNICAST_TARGETS {
        SettingValue::StrList(
            text.split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        )
    } else {
        SettingValue::Str(text.trim().to_owned())
    }
}

/// Human name of a setting, for the "takes effect after restart" note.
pub fn label(key: &str) -> &str {
    match key {
        k::EDGE_PRESSURE => "edge push",
        k::REARM_PX => "re-arm distance",
        k::OWN_SLOT => "Easy-Switch slot",
        k::HIDRAW => "device node",
        k::DEVICE_INDEX => "receiver slot",
        k::INTERFACE => "network interface",
        k::UNICAST_TARGETS => "discovery addresses",
        k::SESSION_LISTEN => "accept incoming connections",
        k::SESSION_DIAL => "connect to other computers",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn maps_daemon_values() {
        let m = BTreeMap::from([
            (k::KEYBOARD_FOLLOW.to_owned(), SettingValue::Bool(true)),
            (k::COOLDOWN_MS.to_owned(), SettingValue::U64(2500)),
            (k::OWN_SLOT.to_owned(), SettingValue::I64(-1)),
            (
                k::UNICAST_TARGETS.to_owned(),
                SettingValue::StrList(vec!["192.0.2.7".into(), "192.0.2.8".into()]),
            ),
        ]);
        let v = SettingsView::from_map(&m);
        assert!(v.loaded && v.keyboard_follow && !v.flow_out);
        assert_eq!((v.cooldown_ms, v.own_slot), (2500, -1));
        assert_eq!(v.unicast_targets, "192.0.2.7, 192.0.2.8");
    }

    #[test]
    fn text_fields() {
        assert_eq!(
            text_value(k::UNICAST_TARGETS, " 192.0.2.7,192.0.2.8  192.0.2.9 "),
            SettingValue::StrList(vec![
                "192.0.2.7".into(),
                "192.0.2.8".into(),
                "192.0.2.9".into()
            ])
        );
        assert_eq!(
            text_value(k::UNICAST_TARGETS, ""),
            SettingValue::StrList(vec![])
        );
        assert_eq!(
            text_value(k::INTERFACE, " eth0 "),
            SettingValue::Str("eth0".into())
        );
    }

    /// Every key the window sends is one the GUI knows (catches typos in ui/main.slint).
    #[test]
    fn slint_keys_are_known() {
        let ui = include_str!("../ui/main.slint");
        let mut found = 0;
        for call in ["set-bool(\"", "set-int(\"", "set-text(\""] {
            for part in ui.split(call).skip(1) {
                let key = part.split('"').next().unwrap();
                assert!(GUI_KEYS.contains(&key), "unknown key {key:?} in main.slint");
                found += 1;
            }
        }
        assert!(found >= GUI_KEYS.len(), "only {found} setting calls found");
    }
}
