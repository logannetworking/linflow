// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! GUI-editable settings (docs/GUI.md §4): read, validate and apply to a [`Config`], and
//! classify each key as live or restart-only. Pure: no I/O. Local policy, not protocol.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::PathBuf;

use linflow_ipc::settings::{self as k, SettingValue};
use linflow_proto::arrangement::SLOT_COUNT;

use crate::config::{Config, ShorterSlotName};

/// Every editable key and whether a change applies without restarting the daemon.
/// `policy.allow_sharing` is deliberately absent: sharing stays off (maintainer decision
/// 2026-12-08; linflow does not implement clipboard transfer, spec §5.4, §9.4).
/// `flow.edge_pressure`/`flow.rearm_px` live in the desktop backend, which copies its settings
/// at start; device and network keys are used when binding.
pub const KEYS: &[(&str, bool)] = &[
    (k::KEYBOARD_FOLLOW, true),
    (k::FLOW_OUT, true),
    (k::WRITE_SLOT_NAME, true),
    (k::SHORTER_SLOT_NAME, true),
    (k::WRITE_SLOT_OS, true),
    (k::ASSERT_KEYBOARD_CHANNEL, true),
    (k::DEBOUNCE_MS, true),
    (k::COOLDOWN_MS, true),
    (k::EDGE_PRESSURE, false),
    (k::REARM_PX, false),
    (k::OWN_SLOT, false),
    (k::HIDRAW, false),
    (k::DEVICE_INDEX, false),
    (k::INTERFACE, false),
    (k::UNICAST_TARGETS, false),
    (k::SESSION_LISTEN, false),
    (k::SESSION_DIAL, false),
];

const MAX_TARGETS: usize = 16;

/// Current values of every editable key.
pub fn get(cfg: &Config) -> BTreeMap<String, SettingValue> {
    KEYS.iter()
        .filter_map(|(key, _)| read(cfg, key).map(|v| ((*key).to_owned(), v)))
        .collect()
}

fn read(cfg: &Config, key: &str) -> Option<SettingValue> {
    use SettingValue::{Bool, I64, Str, StrList, U64};
    let p = &cfg.policy;
    let auto_u8 = |v: Option<u8>| I64(v.map_or(-1, i64::from));
    Some(match key {
        k::KEYBOARD_FOLLOW => Bool(p.keyboard_follow),
        k::FLOW_OUT => Bool(p.flow_out),
        k::WRITE_SLOT_NAME => Bool(p.write_slot_name),
        k::SHORTER_SLOT_NAME => Str(match p.shorter_slot_name {
            ShorterSlotName::Skip => "skip".into(),
            ShorterSlotName::Write => "write".into(),
        }),
        k::WRITE_SLOT_OS => Bool(p.write_slot_os),
        k::ASSERT_KEYBOARD_CHANNEL => Bool(p.assert_keyboard_channel),
        k::DEBOUNCE_MS => U64(cfg.flow.debounce_ms),
        k::COOLDOWN_MS => U64(cfg.flow.cooldown_ms),
        k::EDGE_PRESSURE => I64(i64::from(cfg.flow.edge_pressure)),
        k::REARM_PX => I64(i64::from(cfg.flow.rearm_px)),
        k::OWN_SLOT => auto_u8(cfg.own_slot),
        k::HIDRAW => Str(cfg
            .device
            .hidraw
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default()),
        k::DEVICE_INDEX => auto_u8(cfg.device.device_index),
        k::INTERFACE => Str(cfg.network.interface.clone().unwrap_or_default()),
        k::UNICAST_TARGETS => StrList(
            cfg.network
                .unicast_targets
                .iter()
                .map(ToString::to_string)
                .collect(),
        ),
        k::SESSION_LISTEN => Bool(cfg.session.listen),
        k::SESSION_DIAL => Bool(cfg.session.dial),
        _ => return None,
    })
}

/// Apply `changes` to a copy of `cfg`. All or nothing: the first invalid entry is an error.
pub fn apply(cfg: &Config, changes: &BTreeMap<String, SettingValue>) -> Result<Config, String> {
    let mut next = cfg.clone();
    for (key, value) in changes {
        if !KEYS.iter().any(|(k, _)| k == key) {
            return Err(format!("{key}: not a setting"));
        }
        set(&mut next, key, value).map_err(|e| format!("{key}: {e}"))?;
    }
    Ok(next)
}

/// Restart-only keys whose value in `saved` differs from the `running` config.
pub fn restart_needed(running: &Config, saved: &Config) -> Vec<String> {
    KEYS.iter()
        .filter(|(key, live)| !live && read(running, key) != read(saved, key))
        .map(|(key, _)| (*key).to_owned())
        .collect()
}

fn set(cfg: &mut Config, key: &str, v: &SettingValue) -> Result<(), String> {
    let p = &mut cfg.policy;
    match key {
        k::KEYBOARD_FOLLOW => p.keyboard_follow = bool_of(v)?,
        k::FLOW_OUT => p.flow_out = bool_of(v)?,
        k::WRITE_SLOT_NAME => p.write_slot_name = bool_of(v)?,
        k::WRITE_SLOT_OS => p.write_slot_os = bool_of(v)?,
        k::ASSERT_KEYBOARD_CHANNEL => p.assert_keyboard_channel = bool_of(v)?,
        k::SHORTER_SLOT_NAME => {
            p.shorter_slot_name = match str_of(v)? {
                "skip" => ShorterSlotName::Skip,
                "write" => ShorterSlotName::Write,
                _ => return Err("expected \"skip\" or \"write\"".into()),
            }
        }
        k::SESSION_LISTEN => cfg.session.listen = bool_of(v)?,
        k::SESSION_DIAL => cfg.session.dial = bool_of(v)?,
        k::DEBOUNCE_MS => cfg.flow.debounce_ms = ms_of(v)?,
        k::COOLDOWN_MS => cfg.flow.cooldown_ms = ms_of(v)?,
        k::EDGE_PRESSURE => cfg.flow.edge_pressure = ranged(v, 1, 1000)?,
        k::REARM_PX => cfg.flow.rearm_px = ranged(v, 0, 2000)?,
        k::OWN_SLOT => {
            cfg.own_slot = auto_or(v, |n| {
                u8::try_from(n)
                    .ok()
                    .filter(|n| usize::from(*n) < SLOT_COUNT)
            })
            .ok_or(format!("expected -1 (automatic) or 0..={}", SLOT_COUNT - 1))?;
        }
        k::DEVICE_INDEX => {
            cfg.device.device_index = auto_or(v, |n| {
                u8::try_from(n)
                    .ok()
                    .filter(|n| (1..=6).contains(n) || *n == 255)
            })
            .ok_or("expected -1 (automatic), 1..=6, or 255 (direct)")?;
        }
        k::HIDRAW => {
            let s = str_of(v)?;
            cfg.device.hidraw = if s.is_empty() {
                None
            } else if s.starts_with("/dev/hidraw")
                && s.len() > "/dev/hidraw".len()
                && s["/dev/hidraw".len()..].bytes().all(|b| b.is_ascii_digit())
            {
                Some(PathBuf::from(s))
            } else {
                return Err("expected \"\" (automatic) or /dev/hidrawN".into());
            };
        }
        k::INTERFACE => {
            let s = str_of(v)?;
            let ok = s.len() <= 15
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@'));
            if !ok {
                return Err("expected \"\" (all) or an interface name".into());
            }
            cfg.network.interface = (!s.is_empty()).then(|| s.to_owned());
        }
        k::UNICAST_TARGETS => {
            let SettingValue::StrList(list) = v else {
                return Err("expected a list of IPv4 addresses".into());
            };
            if list.len() > MAX_TARGETS {
                return Err(format!("at most {MAX_TARGETS} addresses"));
            }
            cfg.network.unicast_targets = list
                .iter()
                .map(|s| {
                    s.trim()
                        .parse::<Ipv4Addr>()
                        .map_err(|_| format!("{s:?} is not an IPv4 address"))
                })
                .collect::<Result<_, _>>()?;
        }
        _ => return Err("not a setting".into()),
    }
    Ok(())
}

fn bool_of(v: &SettingValue) -> Result<bool, String> {
    match v {
        SettingValue::Bool(b) => Ok(*b),
        _ => Err("expected true or false".into()),
    }
}

fn str_of(v: &SettingValue) -> Result<&str, String> {
    match v {
        SettingValue::Str(s) => Ok(s.as_str()),
        _ => Err("expected a string".into()),
    }
}

fn int_of(v: &SettingValue) -> Result<i64, String> {
    match v {
        SettingValue::I64(n) => Ok(*n),
        SettingValue::U64(n) => i64::try_from(*n).map_err(|_| "out of range".into()),
        _ => Err("expected a number".into()),
    }
}

fn ms_of(v: &SettingValue) -> Result<u64, String> {
    let n = int_of(v)?;
    u64::try_from(n)
        .ok()
        .filter(|n| *n <= 60_000)
        .ok_or("expected 0..=60000 ms".into())
}

fn ranged(v: &SettingValue, lo: i32, hi: i32) -> Result<i32, String> {
    let n = int_of(v)?;
    i32::try_from(n)
        .ok()
        .filter(|n| (lo..=hi).contains(n))
        .ok_or(format!("expected {lo}..={hi}"))
}

/// `-1` → `None` (automatic); otherwise `check`.
fn auto_or(v: &SettingValue, check: impl Fn(i64) -> Option<u8>) -> Option<Option<u8>> {
    match int_of(v).ok()? {
        -1 => Some(None),
        n => check(n).map(Some),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn one(key: &str, v: SettingValue) -> BTreeMap<String, SettingValue> {
        BTreeMap::from([(key.to_owned(), v)])
    }

    #[test]
    fn every_key_reads_and_writes_back_unchanged() {
        let cfg = Config::default();
        let all = get(&cfg);
        assert_eq!(all.len(), KEYS.len());
        let same = apply(&cfg, &all).unwrap();
        assert!(restart_needed(&cfg, &same).is_empty());
        assert_eq!(get(&same), all);
    }

    #[test]
    fn live_and_restart_keys() {
        let cfg = Config::default();
        let c = apply(&cfg, &one(k::KEYBOARD_FOLLOW, SettingValue::Bool(false))).unwrap();
        assert!(!c.policy.keyboard_follow);
        assert!(restart_needed(&cfg, &c).is_empty());
        let c = apply(&cfg, &one(k::INTERFACE, SettingValue::Str("eth0".into()))).unwrap();
        assert_eq!(c.network.interface.as_deref(), Some("eth0"));
        assert_eq!(restart_needed(&cfg, &c), [k::INTERFACE]);
        // A later live change on top of the saved config keeps the pending restart key.
        let c = apply(&c, &one(k::FLOW_OUT, SettingValue::Bool(false))).unwrap();
        assert_eq!(restart_needed(&cfg, &c), [k::INTERFACE]);
        let c = apply(&c, &one(k::OWN_SLOT, SettingValue::I64(1))).unwrap();
        assert_eq!(c.own_slot, Some(1));
        assert_eq!(restart_needed(&cfg, &c).len(), 2);
        // Setting it back clears it.
        let c = apply(&c, &one(k::OWN_SLOT, SettingValue::I64(-1))).unwrap();
        assert_eq!(restart_needed(&cfg, &c), [k::INTERFACE]);
    }

    #[test]
    fn invalid_input_is_rejected_whole() {
        let cfg = Config::default();
        let bad = [
            (k::KEYBOARD_FOLLOW, SettingValue::Str("yes".into())),
            (k::SHORTER_SLOT_NAME, SettingValue::Str("pad".into())),
            (k::COOLDOWN_MS, SettingValue::I64(-5)),
            (k::COOLDOWN_MS, SettingValue::U64(600_000)),
            (k::EDGE_PRESSURE, SettingValue::I64(0)),
            (k::OWN_SLOT, SettingValue::I64(3)),
            (k::DEVICE_INDEX, SettingValue::I64(7)),
            (k::HIDRAW, SettingValue::Str("/etc/passwd".into())),
            (k::HIDRAW, SettingValue::Str("/dev/hidraw".into())),
            (k::INTERFACE, SettingValue::Str("eth0; rm".into())),
            (
                k::UNICAST_TARGETS,
                SettingValue::StrList(vec!["nope".into()]),
            ),
            ("discovery.period_ms", SettingValue::U64(1000)),
            ("host_id", SettingValue::Str("x".into())),
            (k::ALLOW_SHARING, SettingValue::Bool(true)),
        ];
        for (key, v) in bad {
            let mut changes = one(k::FLOW_OUT, SettingValue::Bool(false));
            changes.insert(key.to_owned(), v);
            let err = apply(&cfg, &changes).unwrap_err();
            assert!(err.starts_with(key), "{err}");
        }
        let c = apply(
            &cfg,
            &one(
                k::UNICAST_TARGETS,
                SettingValue::StrList(vec!["192.0.2.7".into(), " 198.51.100.1 ".into()]),
            ),
        )
        .unwrap();
        assert_eq!(c.network.unicast_targets.len(), 2);
    }
}
