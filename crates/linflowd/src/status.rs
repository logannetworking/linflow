// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Daemon state → the published [`Status`] (local policy: control interface, docs/GUI.md).
//! Pure: everything comes in through [`Inputs`]. Nothing secret goes out: the device appears
//! only as its key id (spec §2.3, §9.7).

use std::collections::{BTreeMap, BTreeSet};

use linflow_ipc::{
    ArrangementStatus, DeviceStatus, Lifecycle, PeerStatus, Problem, SessionPhase, SlotStatus,
    Status, problem,
};
use linflow_proto::device_key::KeyId;

use crate::core::Core;
use crate::flow::Holder;

pub struct Inputs<'a> {
    pub core: &'a Core,
    pub holder: &'a Holder,
    pub key_id: &'a KeyId,
    /// Slot count once the device has been bound on this host.
    pub nb_hosts: Option<u8>,
    /// Why each peer's last session failed (absent if it closed cleanly or is up).
    pub peer_errors: &'a BTreeMap<String, String>,
    /// Known peers whose discovery frames recently carried another device's key id.
    pub other_device: &'a BTreeSet<String>,
}

pub fn key_id_hex(k: &KeyId) -> String {
    k.0.iter().map(|b| format!("{b:02x}")).collect()
}

fn problem(code: &str, section: &str, host: &str, message: String) -> Problem {
    Problem {
        code: code.to_owned(),
        section: section.to_owned(),
        host: host.to_owned(),
        message,
    }
}

pub fn build(i: &Inputs) -> Status {
    let core = i.core;
    let configured = core.configured();

    let peers: Vec<PeerStatus> = core
        .state
        .peers
        .iter()
        .map(|(host, p)| {
            let phase = core.session_phase(host);
            PeerStatus {
                host_id: host.clone(),
                slot: p.slot,
                last_ip: p.last_ip.clone().unwrap_or_default(),
                provisional: p.provisional,
                session: phase.as_str().to_owned(),
                present: core.peer_present(host),
                last_error: i.peer_errors.get(host).cloned().unwrap_or_default(),
            }
        })
        .collect();

    let arrangement = match core.state.arrangement() {
        None => ArrangementStatus::default(),
        Some(a) => ArrangementStatus {
            known: true,
            layout: a.layout.clone(),
            counter: a.counter,
            slots: a
                .slots
                .iter()
                .map(|s| SlotStatus {
                    // Empty and removed slots name no host (§5.6.1a).
                    host_id: if s.names_host() {
                        s.host_id.clone()
                    } else {
                        String::new()
                    },
                    channel: s.channel,
                    keyboard_channel: s.keyboard_channel,
                })
                .collect(),
            copy_paste: a.copy_paste != 0,
            drag_drop: a.drag_drop != 0,
            keyboard_link: a.keyboard_link(),
            ctrl_required: a.ctrl_required(),
        },
    };

    // §9.8 conditions, most fundamental first.
    let mut problems = vec![];
    if core.own_slot.is_none() {
        problems.push(problem(
            problem::OWN_SLOT_UNKNOWN,
            "§7.5.1",
            "",
            "This computer's slot on the device is unknown: switch the mouse to this computer \
             once."
                .to_owned(),
        ));
    }
    if !configured {
        if let Some(by) = &core.removed_by {
            problems.push(problem(
                problem::REMOVED,
                "§8.8",
                by,
                format!("{by} removed this computer from Flow."),
            ));
        }
    }
    for p in &peers {
        if !p.last_error.is_empty() && p.session == SessionPhase::None.as_str() {
            problems.push(problem(
                problem::SESSION_FAILED,
                "§3.6",
                &p.host_id,
                format!("Connection to {} failed: {}", p.host_id, p.last_error),
            ));
        }
    }
    for host in i.other_device {
        problems.push(problem(
            problem::OTHER_DEVICE,
            "§7.3",
            host,
            format!("{host} is using a different Flow device."),
        ));
    }

    let holder = match i.holder {
        Holder::Unknown => String::new(),
        Holder::Us => core.host_id.clone(),
        Holder::Peer(h) => h.clone(),
    };

    Status {
        lifecycle: if configured {
            Lifecycle::Configured
        } else {
            Lifecycle::Unconfigured
        }
        .as_str()
        .to_owned(),
        host_id: core.host_id.clone(),
        own_slot: core.own_slot.map_or(-1, i32::from),
        device: DeviceStatus {
            bound: i.nb_hosts.is_some(),
            key_id: key_id_hex(i.key_id),
            nb_hosts: i.nb_hosts.unwrap_or(0),
        },
        holder,
        peers,
        arrangement,
        problems,
        device_slots: core.state.slot_labels.clone(),
        keyboards: keyboards(core),
    }
}

/// The picker's keyboards: every one seen here, plus the linked one if it was never seen here
/// (spec §7.7.1: a client keeps an unknown `keyboard_id` unchanged).
fn keyboards(core: &Core) -> Vec<linflow_ipc::KeyboardStatus> {
    use crate::keyboards::{display_name, reference};
    let linked = core
        .state
        .arrangement()
        .filter(|a| a.keyboard_id != 0 && a.keyboard_id != u32::MAX)
        .map(|a| (a.keyboard_id, a.keyboard_serial));
    let mut out: Vec<linflow_ipc::KeyboardStatus> = core
        .state
        .keyboards
        .iter()
        .map(|k| linflow_ipc::KeyboardStatus {
            reference: reference(k.identity()),
            name: display_name(k),
            eligible: k.eligible,
            linked: linked == Some((k.devid, k.serial)),
        })
        .collect();
    if let Some((devid, serial)) = linked {
        if !out.iter().any(|k| k.linked) {
            out.push(linflow_ipc::KeyboardStatus {
                reference: reference(linflow_proto::device_key::DeviceIdentity { devid, serial }),
                name: String::new(),
                eligible: false,
                linked: true,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use crate::config::Config;
    use crate::state::{PeerRecord, State};
    use linflow_proto::device_key::DeviceIdentity;

    // Synthetic values only (CLAUDE.md: no personal data in fixtures).
    const DEV: DeviceIdentity = DeviceIdentity {
        devid: 0x0002_1234,
        serial: 0xDEAD_BEEF,
    };

    fn core(own_slot: Option<u8>, peers: &[&str]) -> Core {
        let mut state = State::default();
        for (n, h) in peers.iter().enumerate() {
            state.peers.insert(
                (*h).to_owned(),
                PeerRecord {
                    devid: DEV.devid,
                    serial: DEV.serial,
                    slot: n as u32 + 1,
                    last_ip: Some("192.0.2.10".to_owned()),
                    provisional: false,
                    provisional_since: 0,
                    provisional_sessions: 0,
                    seen_self: true,
                },
            );
        }
        let cfg = Config {
            own_slot,
            ..Config::default()
        };
        Core::new(cfg, state, "linux-a".to_owned(), DEV)
    }

    fn build_with(c: &Core, holder: &Holder, errors: &BTreeMap<String, String>) -> Status {
        build(&Inputs {
            core: c,
            holder,
            key_id: &DEV.key_id(),
            nb_hosts: Some(3),
            peer_errors: errors,
            other_device: &BTreeSet::new(),
        })
    }

    #[test]
    fn unconfigured_without_slot() {
        let c = core(None, &[]);
        let s = build_with(&c, &Holder::Unknown, &BTreeMap::new());
        assert_eq!(s.lifecycle, "unconfigured");
        assert_eq!(s.own_slot, -1);
        assert_eq!(s.holder, "");
        assert!(!s.arrangement.known);
        assert_eq!(s.problems.len(), 1);
        assert_eq!(s.problems[0].code, problem::OWN_SLOT_UNKNOWN);
    }

    #[test]
    fn configured_peer_and_holder() {
        let c = core(Some(0), &["peer-b"]);
        let s = build_with(&c, &Holder::Us, &BTreeMap::new());
        assert_eq!(s.lifecycle, "configured");
        assert_eq!(s.own_slot, 0);
        assert_eq!(s.holder, "linux-a");
        assert_eq!(s.device.nb_hosts, 3);
        assert!(s.device.bound);
        assert_eq!(s.device.key_id.len(), 64);
        assert_eq!(s.peers.len(), 1);
        assert_eq!(s.peers[0].host_id, "peer-b");
        assert_eq!(s.peers[0].session, "none");
        assert!(s.problems.is_empty());

        let s = build_with(&c, &Holder::Peer("peer-b".to_owned()), &BTreeMap::new());
        assert_eq!(s.holder, "peer-b");
    }

    #[test]
    fn failed_session_is_a_problem() {
        let c = core(Some(0), &["peer-b"]);
        let mut errors = BTreeMap::new();
        errors.insert("peer-b".to_owned(), "handshake closed".to_owned());
        let s = build_with(&c, &Holder::Unknown, &errors);
        assert_eq!(s.peers[0].last_error, "handshake closed");
        assert_eq!(s.problems.len(), 1);
        assert_eq!(s.problems[0].code, problem::SESSION_FAILED);
        assert_eq!(s.problems[0].host, "peer-b");
    }

    #[test]
    fn removal_shown_only_while_unconfigured() {
        let mut c = core(Some(0), &[]);
        c.removed_by = Some("peer-b".to_owned());
        let s = build_with(&c, &Holder::Unknown, &BTreeMap::new());
        assert_eq!(s.problems.len(), 1);
        assert_eq!(s.problems[0].code, problem::REMOVED);

        let mut c = core(Some(0), &["peer-c"]);
        c.removed_by = Some("peer-b".to_owned());
        let s = build_with(&c, &Holder::Unknown, &BTreeMap::new());
        assert!(s.problems.is_empty());
    }

    #[test]
    fn no_secret_identity_fields() {
        // devid/serial must not appear in any published string (§9.7).
        let c = core(Some(0), &["peer-b"]);
        let s = build_with(&c, &Holder::Us, &BTreeMap::new());
        let dump = format!("{s:?}");
        for needle in ["deadbeef", "DEADBEEF", "21234", "3735928559"] {
            assert!(!dump.contains(needle), "{needle} leaked into status");
        }
    }
}
