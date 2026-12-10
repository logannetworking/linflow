// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Daemon status → what the window and tray show. Pure, so it is unit-tested without a
//! display or a bus. `None` means the daemon is not on the bus.

use linflow_ipc::{DeviceSlot, Lifecycle, SessionPhase, SlotStatus, Status, UNSET};

/// Overall state, used for the tray icon and the header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Glance {
    DaemonDown,
    Starting,
    Unconfigured,
    /// Configured, mouse on this computer.
    Here,
    /// Configured, mouse on this peer.
    Elsewhere(String),
    /// Configured, holder unknown.
    Idle,
}

/// One computer box in the arrangement area, in arrangement order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComputerBox {
    /// The host id (also the order key for rearranging).
    pub name: String,
    /// "macOS 15.2", or "" if unknown.
    pub system: String,
    /// "Slot 2".
    pub slot: String,
    pub status: String,
    pub is_us: bool,
    pub has_mouse: bool,
    pub online: bool,
    /// False when disabled for the group (no crossing to or from it).
    pub enabled: bool,
}

/// One row of the slot table.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SlotRow {
    /// 1-based, as printed on the device.
    pub slot: String,
    pub computer: String,
    pub system: String,
    pub address: String,
    pub status: String,
    pub side: String,
    pub keyboard: String,
    pub is_us: bool,
    pub empty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemRow {
    pub section: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub glance: Glance,
    pub has_problems: bool,
    /// Headline: where the mouse is, or what is wrong.
    pub summary: String,
    /// Second line: how to cross, or what to do next.
    pub hint: String,
    pub vertical: bool,
    /// Boxes may be dragged: two or more, in a layout with known geometry (§5.6.2).
    pub can_rearrange: bool,
    /// Crossing needs Ctrl held (shown on the links between boxes).
    pub ctrl_required: bool,
    /// The group's keyboard link (§5.6.1), shown and set by the settings switch.
    pub keyboard_link: bool,
    /// Linked-keyboard picker (spec §7.7.1).
    pub kb_picker: KbPicker,
    /// The other computer of a two-computer group: "Remove from Flow" is offered (spec §8.8;
    /// larger groups are [OPEN]).
    pub remove_other: Option<String>,
    /// That computer is offline: removal only forgets it here.
    pub remove_other_offline: bool,
    pub boxes: Vec<ComputerBox>,
    pub rows: Vec<SlotRow>,
    /// "Keyboard follows the mouse · Clipboard sharing off · …"
    pub flags: String,
    pub problems: Vec<ProblemRow>,
    /// Diagnostics for the advanced settings (for bug reports): (label, value).
    pub details: Vec<(String, String)>,
    /// One line under the cards: what to check about an offline computer, or "".
    pub card_hint: String,
}

const NONE: &str = "—";

/// 0-based wire slot → the 1-based number printed on the device.
fn slot_number(slot: u32) -> String {
    (u64::from(slot) + 1).to_string()
}

fn connection_label(session: &str, present: bool, provisional: bool) -> String {
    let base = match SessionPhase::parse(session) {
        Some(SessionPhase::Connected) => "Connected",
        Some(SessionPhase::Established | SessionPhase::Connecting) => "Connecting",
        Some(SessionPhase::None) if present => "Seen on the network",
        Some(SessionPhase::None) => "Offline",
        None => session,
    };
    if provisional {
        format!("{base}, pending")
    } else {
        base.to_owned()
    }
}

fn device_slot(s: &Status, slot: u32) -> Option<&DeviceSlot> {
    s.device_slots.iter().find(|d| u32::from(d.slot) == slot)
}

fn system_of(s: &Status, slot: u32) -> String {
    device_slot(s, slot)
        .map(DeviceSlot::os_label)
        .unwrap_or_default()
}

/// Computers named in the arrangement, in array order (§5.6.1a, §5.6.2).
fn named(s: &Status) -> Vec<&SlotStatus> {
    s.arrangement
        .slots
        .iter()
        .filter(|x| !x.host_id.is_empty())
        .collect()
}

/// Where `host` sits relative to us (§5.6.2). "—" for us, unknown layouts and absent hosts.
fn side_of(s: &Status, host: &str) -> String {
    let order = named(s);
    let pos = |h: &str| order.iter().position(|x| x.host_id == h);
    let (Some(j), Some(k)) = (pos(host), pos(&s.host_id)) else {
        return NONE.to_owned();
    };
    if j == k {
        return NONE.to_owned();
    }
    let side = match (s.arrangement.layout.as_str(), j > k) {
        ("horizontal", true) => "Right",
        ("horizontal", false) => "Left",
        ("vertical", true) => "Below",
        ("vertical", false) => "Above",
        _ => NONE, // corner layouts: geometry [OPEN]
    };
    side.to_owned()
}

/// The linked-keyboard picker's entries (spec §7.7.1): keyboards that may be linked, plus the
/// linked one if it is not among them, shown by name if it was ever seen here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KbPicker {
    pub names: Vec<String>,
    /// Reference per entry; empty for an entry that can't be chosen.
    pub refs: Vec<String>,
    /// The linked keyboard's entry, -1 if none.
    pub index: i32,
    /// Anything to choose from.
    pub enabled: bool,
}

impl KbPicker {
    pub fn from_status(s: &Status) -> Self {
        let mut names = vec![];
        let mut refs = vec![];
        let mut index = -1;
        if let Some(k) = s.keyboards.iter().find(|k| k.linked && !k.eligible) {
            names.push(if k.name.is_empty() {
                "Keyboard not seen on this computer".to_owned()
            } else {
                format!("{} (can't follow from here)", k.name)
            });
            refs.push(String::new());
            index = 0;
        }
        for k in s.keyboards.iter().filter(|k| k.eligible) {
            if k.linked {
                index = i32::try_from(names.len()).unwrap_or(-1);
            }
            names.push(k.name.clone());
            refs.push(k.reference.clone());
        }
        let enabled = refs.iter().any(|r| !r.is_empty());
        if names.is_empty() {
            names.push("No compatible keyboard".to_owned());
            refs.push(String::new());
            index = 0;
        }
        Self {
            names,
            refs,
            index,
            enabled,
        }
    }
}

fn flags_line(s: &Status) -> String {
    let a = &s.arrangement;
    if !a.known {
        return String::new();
    }
    let onoff = |b: bool| if b { "on" } else { "off" };
    let mut parts = vec![
        if a.keyboard_link {
            "Keyboard follows the mouse".to_owned()
        } else {
            "Keyboard stays put".to_owned()
        },
        format!("Clipboard sharing {}", onoff(a.copy_paste)),
        format!("Drag and drop {}", onoff(a.drag_drop)),
    ];
    if a.ctrl_required {
        parts.push("Ctrl required to cross".to_owned());
    }
    parts.join(" · ")
}

impl View {
    pub fn from_status(status: Option<&Status>) -> Self {
        let Some(s) = status else {
            return Self {
                glance: Glance::DaemonDown,
                has_problems: false,
                summary: "linflow is not running".to_owned(),
                hint: "Start it with: systemctl --user start linflowd".to_owned(),
                vertical: false,
                can_rearrange: false,
                ctrl_required: false,
                keyboard_link: false,
                kb_picker: KbPicker::default(),
                remove_other: None,
                remove_other_offline: false,
                boxes: vec![],
                rows: vec![],
                flags: String::new(),
                problems: vec![],
                details: vec![],
                card_hint: String::new(),
            };
        };

        let glance = match Lifecycle::parse(&s.lifecycle) {
            Some(Lifecycle::Starting) => Glance::Starting,
            Some(Lifecycle::Unconfigured) => Glance::Unconfigured,
            Some(Lifecycle::Configured) | None => {
                if s.holder.is_empty() {
                    Glance::Idle
                } else if s.holder == s.host_id {
                    Glance::Here
                } else {
                    Glance::Elsewhere(s.holder.clone())
                }
            }
        };
        let peer = |h: &str| s.peers.iter().find(|p| p.host_id == h);

        let summary = match &glance {
            Glance::DaemonDown => "linflow is not running".to_owned(),
            Glance::Starting => "Waiting for the mouse".to_owned(),
            Glance::Unconfigured => "Not part of a Flow setup yet".to_owned(),
            Glance::Here => "The mouse is on this computer".to_owned(),
            Glance::Elsewhere(h) => format!("The mouse is on {h}"),
            Glance::Idle => "Connected".to_owned(),
        };
        let push = if s.arrangement.ctrl_required {
            "Hold Ctrl and push"
        } else {
            "Push"
        };
        let hint = match &glance {
            Glance::Starting => {
                "Switch the mouse here once, and keep Flow running on the other computer."
                    .to_owned()
            }
            Glance::Unconfigured => "Add this computer from Flow on another computer.".to_owned(),
            Glance::Here | Glance::Idle => {
                let crossings: Vec<String> = named(s)
                    .iter()
                    .filter(|x| x.host_id != s.host_id)
                    .filter_map(|x| {
                        let side = side_of(s, &x.host_id);
                        (side != NONE).then(|| {
                            format!(
                                "past the {} edge to reach {}",
                                side.to_lowercase(),
                                x.host_id
                            )
                        })
                    })
                    .collect();
                if crossings.is_empty() {
                    String::new()
                } else {
                    format!("{push} {}.", crossings.join(", or "))
                }
            }
            Glance::Elsewhere(_) => {
                "Move the pointer across to this computer to bring it back.".to_owned()
            }
            Glance::DaemonDown => String::new(),
        };

        let boxes: Vec<ComputerBox> = named(s)
            .into_iter()
            .map(|x| {
                let is_us = x.host_id == s.host_id;
                let has_mouse = !s.holder.is_empty() && s.holder == x.host_id;
                let p = peer(&x.host_id);
                let online = is_us || p.is_some_and(|p| p.present);
                // The card's status line is for peers' connection only: the card itself shows
                // "This computer" and where the mouse is.
                let status = if is_us {
                    String::new()
                } else if !x.enabled {
                    "Disabled".to_owned()
                } else {
                    p.map(|p| connection_label(&p.session, p.present, p.provisional))
                        .unwrap_or_else(|| "Not connected".to_owned())
                };
                ComputerBox {
                    name: x.host_id.clone(),
                    system: system_of(s, x.channel),
                    slot: format!("Slot {}", slot_number(x.channel)),
                    status,
                    is_us,
                    has_mouse,
                    online,
                    enabled: x.enabled,
                }
            })
            .collect();

        let nb = match s.device.nb_hosts {
            0 => s.device_slots.len().max(3),
            n => usize::from(n),
        };
        let rows = (0..nb as u32)
            .map(|slot| {
                let host = named(s).into_iter().find(|x| x.channel == slot);
                let dev = device_slot(s, slot);
                match host {
                    Some(x) => {
                        let is_us = x.host_id == s.host_id;
                        let p = peer(&x.host_id);
                        let has_mouse = !s.holder.is_empty() && s.holder == x.host_id;
                        SlotRow {
                            slot: slot_number(slot),
                            computer: x.host_id.clone(),
                            system: dev.map(DeviceSlot::os_label).unwrap_or_default(),
                            address: if is_us {
                                "this computer".to_owned()
                            } else {
                                p.map(|p| p.last_ip.clone()).unwrap_or_default()
                            },
                            status: if has_mouse {
                                "Mouse here".to_owned()
                            } else if is_us {
                                "This computer".to_owned()
                            } else {
                                p.map(|p| connection_label(&p.session, p.present, p.provisional))
                                    .unwrap_or_else(|| "Not connected".to_owned())
                            },
                            side: side_of(s, &x.host_id),
                            keyboard: if x.keyboard_channel == UNSET {
                                NONE.to_owned()
                            } else {
                                slot_number(x.keyboard_channel)
                            },
                            is_us,
                            empty: false,
                        }
                    }
                    None => {
                        // Not in the Flow arrangement; the device may still know a paired host.
                        let known = dev.filter(|d| d.paired && !d.name.is_empty());
                        SlotRow {
                            slot: slot_number(slot),
                            computer: known
                                .map(|d| d.name.clone())
                                .unwrap_or_else(|| "Empty".to_owned()),
                            system: known.map(DeviceSlot::os_label).unwrap_or_default(),
                            address: NONE.to_owned(),
                            status: if known.is_some() {
                                "Not in Flow".to_owned()
                            } else {
                                NONE.to_owned()
                            },
                            side: NONE.to_owned(),
                            keyboard: NONE.to_owned(),
                            is_us: false,
                            empty: known.is_none(),
                        }
                    }
                }
            })
            .collect();

        let key = if s.device.key_id.is_empty() {
            "not read yet".to_owned()
        } else {
            s.device.key_id.clone()
        };
        // Only what the Overview does not already show.
        let details = vec![
            ("Daemon state".to_owned(), s.lifecycle.clone()),
            ("Device key id".to_owned(), key),
            (
                "Arrangement".to_owned(),
                if s.arrangement.known {
                    format!(
                        "{} · counter {}",
                        s.arrangement.layout, s.arrangement.counter
                    )
                } else {
                    "not received yet".to_owned()
                },
            ),
        ];

        let card_hint = boxes
            .iter()
            .find(|b| !b.is_us && !b.online)
            .map(|b| format!("{}: check it’s on and on the same network.", b.name))
            .unwrap_or_default();

        Self {
            card_hint,
            // Local policy: a computer that is asleep or off is normal, not an alert; its card
            // says Offline and the problem stays listed under Connection details.
            has_problems: s
                .problems
                .iter()
                .any(|p| p.code != linflow_ipc::problem::SESSION_FAILED),
            glance,
            summary,
            hint,
            vertical: s.arrangement.layout == "vertical",
            can_rearrange: boxes.len() >= 2
                && matches!(s.arrangement.layout.as_str(), "horizontal" | "vertical"),
            ctrl_required: s.arrangement.ctrl_required,
            keyboard_link: s.arrangement.keyboard_link,
            kb_picker: KbPicker::from_status(s),
            remove_other: (boxes.len() == 2)
                .then(|| boxes.iter().find(|b| !b.is_us))
                .flatten()
                .map(|b| b.name.clone()),
            remove_other_offline: boxes.iter().any(|b| !b.is_us && !b.online),
            boxes,
            rows,
            flags: flags_line(s),
            problems: s
                .problems
                .iter()
                .map(|p| ProblemRow {
                    section: p.section.clone(),
                    message: p.message.clone(),
                })
                .collect(),
            details,
        }
    }

    /// Freedesktop icon name for the tray (Breeze ships all of these).
    /// Stock tray icon, for when our own icon is not installed (build-tree runs).
    pub fn tray_icon(&self) -> &'static str {
        "input-mouse"
    }

    /// Small emblem over the tray icon; empty for none.
    pub fn tray_overlay(&self) -> &'static str {
        match (&self.glance, self.has_problems) {
            (Glance::DaemonDown, _) => "emblem-unavailable",
            (_, true) => "emblem-warning",
            (Glance::Starting | Glance::Unconfigured, false) => "emblem-pause",
            (Glance::Elsewhere(_), false) => "emblem-symbolic-link",
            (Glance::Here | Glance::Idle, false) => "",
        }
    }
}

/// Card geometry at 100 % zoom; must match `ui/main.slint` (`Computer` size, `ArrangementArea`
/// gap).
pub const BOX_W: f32 = 200.0;
pub const BOX_H: f32 = 112.0;
pub const BOX_GAP: f32 = 40.0;

/// Where boxes end up after the box at `index` is dropped `(dx, dy)` (100 %-zoom px) from its
/// place: the axis along which the boxes are spread more (relative to box size) becomes the
/// layout, and their order along it the host order. `None` if nothing changes.
pub fn rearranged(
    names: &[String],
    vertical: bool,
    index: usize,
    dx: f32,
    dy: f32,
) -> Option<(bool, Vec<String>)> {
    if index >= names.len() || names.len() < 2 {
        return None;
    }
    let centers: Vec<(f32, f32)> = (0..names.len())
        .map(|j| {
            let step = j as f32;
            let (x, y) = if vertical {
                (0.0, step * (BOX_H + BOX_GAP))
            } else {
                (step * (BOX_W + BOX_GAP), 0.0)
            };
            if j == index { (x + dx, y + dy) } else { (x, y) }
        })
        .collect();
    let spread = |f: fn(&(f32, f32)) -> f32| {
        let (lo, hi) = centers
            .iter()
            .map(f)
            .fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
        hi - lo
    };
    let to_vertical = spread(|c| c.1) / BOX_H > spread(|c| c.0) / BOX_W;
    let mut order: Vec<usize> = (0..names.len()).collect();
    let key = |j: &usize| {
        let c = centers.get(*j).copied().unwrap_or_default();
        if to_vertical { c.1 } else { c.0 }
    };
    order.sort_by(|a, b| key(a).total_cmp(&key(b)));
    let out: Vec<String> = order
        .iter()
        .filter_map(|j| names.get(*j).cloned())
        .collect();
    (to_vertical != vertical || out != names).then_some((to_vertical, out))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use linflow_ipc::{ArrangementStatus, PeerStatus, Problem};

    /// Synthetic two-host setup: peer-b (slot 1) left of linux-a (slot 0), slot 2 empty.
    fn configured(holder: &str) -> Status {
        let mut s = Status::starting("linux-a");
        s.lifecycle = "configured".to_owned();
        s.own_slot = 0;
        s.problems.clear();
        s.holder = holder.to_owned();
        s.device.nb_hosts = 3;
        s.peers.push(PeerStatus {
            host_id: "peer-b".to_owned(),
            slot: 1,
            last_ip: "192.0.2.10".to_owned(),
            session: "connected".to_owned(),
            present: true,
            ..Default::default()
        });
        s.arrangement = ArrangementStatus {
            known: true,
            layout: "horizontal".to_owned(),
            counter: 7,
            slots: vec![
                SlotStatus {
                    host_id: "peer-b".to_owned(),
                    channel: 1,
                    keyboard_channel: 1,
                    enabled: true,
                },
                SlotStatus {
                    host_id: "linux-a".to_owned(),
                    channel: 0,
                    keyboard_channel: 0,
                    enabled: true,
                },
                SlotStatus {
                    host_id: String::new(),
                    channel: 2,
                    keyboard_channel: UNSET,
                    enabled: true,
                },
            ],
            copy_paste: false,
            drag_drop: false,
            keyboard_link: true,
            ctrl_required: true,
        };
        s.device_slots = vec![
            DeviceSlot {
                slot: 0,
                paired: true,
                name: "linux-a".to_owned(),
                os_type: 3,
                os_major: 7,
                os_minor: 3,
                os_patch: 7,
            },
            DeviceSlot {
                slot: 1,
                paired: true,
                name: "peer-b".to_owned(),
                os_type: 6,
                os_major: 15,
                os_minor: 2,
                os_patch: 0,
            },
        ];
        s
    }

    /// Spec §7.7.1: eligible keyboards are listed; a linked keyboard that is not eligible
    /// here is shown but can't be chosen; nothing eligible shows a placeholder.
    #[test]
    fn sec_7_7_1_keyboard_picker_entries() {
        use linflow_ipc::KeyboardStatus;
        let kb = |r: &str, n: &str, eligible: bool, linked: bool| KeyboardStatus {
            reference: r.into(),
            name: n.into(),
            eligible,
            linked,
        };
        let mut s = configured("linux-a");
        s.keyboards = vec![
            kb("a", "MX Keys S", true, true),
            kb("b", "K380", true, false),
        ];
        let p = KbPicker::from_status(&s);
        assert_eq!(p.names, ["MX Keys S", "K380"]);
        assert_eq!(p.index, 0);
        assert!(p.enabled);

        s.keyboards = vec![kb("z", "", false, true), kb("b", "K380", true, false)];
        let p = KbPicker::from_status(&s);
        assert_eq!(p.names, ["Keyboard not seen on this computer", "K380"]);
        assert_eq!(p.refs, ["", "b"]);
        assert_eq!(p.index, 0);

        s.keyboards = vec![kb("c", "K480", false, false)];
        let p = KbPicker::from_status(&s);
        assert_eq!(p.names, ["No compatible keyboard"]);
        assert!(!p.enabled);
    }

    #[test]
    fn dropping_boxes() {
        let n: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        let pitch = BOX_W + BOX_GAP;
        // Small nudge: nothing changes.
        assert_eq!(rearranged(&n, false, 0, 30.0, 20.0), None);
        // Past the last box: moves to the end.
        assert_eq!(
            rearranged(&n, false, 0, 2.2 * pitch, 0.0).unwrap(),
            (false, ["b", "c", "a"].map(String::from).to_vec())
        );
        assert_eq!(
            rearranged(&n, false, 2, -2.2 * pitch, 0.0).unwrap(),
            (false, ["c", "a", "b"].map(String::from).to_vec())
        );
        // Two boxes: drop "b" right below "a" → vertical, a on top.
        let two: Vec<String> = ["a", "b"].map(String::from).to_vec();
        assert_eq!(
            rearranged(&two, false, 1, -pitch, BOX_H + BOX_GAP).unwrap(),
            (true, two.clone())
        );
        // ...or above it → vertical, b on top.
        assert_eq!(
            rearranged(&two, false, 1, -pitch, -(BOX_H + BOX_GAP)).unwrap(),
            (true, ["b", "a"].map(String::from).to_vec())
        );
        // Vertical back to side by side, b to the left.
        let step = BOX_H + BOX_GAP;
        assert_eq!(
            rearranged(&two, true, 1, -pitch, -step).unwrap(),
            (false, ["b", "a"].map(String::from).to_vec())
        );
        assert_eq!(rearranged(&n, false, 3, 0.0, 0.0), None);
    }

    #[test]
    fn daemon_down() {
        let v = View::from_status(None);
        assert_eq!(v.glance, Glance::DaemonDown);
        assert_eq!(v.tray_overlay(), "emblem-unavailable");
        assert!(v.rows.is_empty());
    }

    #[test]
    fn boxes_follow_arrangement_order() {
        let v = View::from_status(Some(&configured("linux-a")));
        assert_eq!(v.glance, Glance::Here);
        let names: Vec<&str> = v.boxes.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["peer-b", "linux-a"]);
        assert!(v.boxes[1].is_us && v.boxes[1].has_mouse);
        assert_eq!(v.boxes[0].system, "macOS 15.2");
        assert_eq!(v.boxes[0].slot, "Slot 2");
        assert!(!v.vertical);
        assert!(v.can_rearrange);
        assert_eq!(v.remove_other.as_deref(), Some("peer-b"));
    }

    #[test]
    fn disabled_computer_says_so() {
        let mut s = configured("linux-a");
        s.arrangement.slots[0].enabled = false; // peer-b
        let v = View::from_status(Some(&s));
        assert_eq!(v.boxes[0].status, "Disabled");
    }

    #[test]
    fn card_status_is_the_peers_connection() {
        let v = View::from_status(Some(&configured("peer-b")));
        assert_eq!(v.boxes[0].status, "Connected"); // mouse there: shown by the card, not the text
        assert_eq!(v.boxes[1].status, ""); // this computer: no status line
        assert_eq!(v.card_hint, "");
    }

    #[test]
    fn hint_names_the_edge() {
        let v = View::from_status(Some(&configured("linux-a")));
        assert_eq!(
            v.hint,
            "Hold Ctrl and push past the left edge to reach peer-b."
        );
        let v = View::from_status(Some(&configured("peer-b")));
        assert_eq!(v.summary, "The mouse is on peer-b");
        assert_eq!(v.tray_overlay(), "emblem-symbolic-link");
    }

    #[test]
    fn table_has_every_slot() {
        let v = View::from_status(Some(&configured("linux-a")));
        assert_eq!(v.rows.len(), 3);
        let us = &v.rows[0];
        assert_eq!((us.slot.as_str(), us.computer.as_str()), ("1", "linux-a"));
        assert_eq!(us.system, "Linux 7.3");
        assert_eq!(us.status, "Mouse here");
        assert!(us.is_us);
        let peer = &v.rows[1];
        assert_eq!(peer.computer, "peer-b");
        assert_eq!(peer.address, "192.0.2.10");
        assert_eq!(peer.side, "Left");
        assert_eq!(peer.keyboard, "2");
        assert_eq!(peer.status, "Connected");
        assert!(v.rows[2].empty);
        assert_eq!(v.rows[2].computer, "Empty");
    }

    #[test]
    fn paired_slot_outside_flow_is_named() {
        let mut s = configured("linux-a");
        s.device_slots.push(DeviceSlot {
            slot: 2,
            paired: true,
            name: "old-laptop".to_owned(),
            os_type: 1,
            ..Default::default()
        });
        let v = View::from_status(Some(&s));
        assert_eq!(v.rows[2].computer, "old-laptop");
        assert_eq!(v.rows[2].status, "Not in Flow");
        assert_eq!(v.rows[2].system, "Windows");
    }

    #[test]
    fn vertical_and_corner_layouts() {
        let mut s = configured("linux-a");
        s.arrangement.layout = "vertical".to_owned();
        let v = View::from_status(Some(&s));
        assert!(v.vertical);
        assert_eq!(v.rows[1].side, "Above");
        assert!(v.can_rearrange);
        s.arrangement.layout = "left-top".to_owned();
        let v = View::from_status(Some(&s));
        assert!(!v.can_rearrange);
        assert_eq!(v.rows[1].side, "—");
        assert_eq!(v.hint, "");
    }

    #[test]
    fn flags_and_problems() {
        let mut s = configured("");
        s.peers[0].session = "none".to_owned();
        s.peers[0].present = false;
        s.problems.push(Problem {
            code: "session_failed".to_owned(),
            section: "§3.6".to_owned(),
            host: "peer-b".to_owned(),
            message: "Connection to peer-b failed".to_owned(),
        });
        let v = View::from_status(Some(&s));
        assert_eq!(
            v.flags,
            "Keyboard follows the mouse · Clipboard sharing off · Drag and drop off · Ctrl \
             required to cross"
        );
        assert_eq!(v.rows[1].status, "Offline");
        assert!(!v.boxes[0].online);
        assert_eq!(v.boxes[0].status, "Offline");
        assert_eq!(
            v.card_hint,
            "peer-b: check it’s on and on the same network."
        );
        assert_eq!(v.remove_other.as_deref(), Some("peer-b")); // offline: forgotten here only
        // Asleep or off is not an alert, but the problem stays listed.
        assert!(!v.has_problems);
        assert_eq!(v.problems.len(), 1);
        assert_eq!(v.tray_overlay(), "");
    }

    #[test]
    fn starting_state() {
        let v = View::from_status(Some(&Status::starting("linux-a")));
        assert_eq!(v.glance, Glance::Starting);
        assert!(v.has_problems);
        assert_eq!(v.rows.len(), 3);
        assert!(v.boxes.is_empty());
    }
}
