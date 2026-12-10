// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! `SettingsPacket` (the arrangement) and everything derived from it:
//! locating hosts (§5.6.1a), geometry (§5.6.2, §6.4), presence (§8.8), the push (§5.6.4).

use crate::device_key::DeviceIdentity;
use crate::encoding::{Reader, Writer};
use crate::error::DecodeError;
use crate::message::Message;
use crate::packets::Edge;

/// Placeholder host id in removed slots. spec §5.6.1, §8.8 [CONFIRMED]
pub const REMOVED_HOST_ID: &str = "--remove-from-flow";
/// `keyboard_channel` meaning "none". spec §5.6.1 [CONFIRMED]
pub const UNSET_CHANNEL: u32 = 0xFFFF_FFFF;
pub const SLOT_COUNT: usize = 3;

/// One host record. spec §5.6.1
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub channel: u32,
    pub keyboard_channel: u32,
    pub host_id: String,
    /// Meaning [OPEN]: preserved, never interpreted (§5.6.1, §8.8).
    pub enabled: u8,
}

impl Slot {
    /// A slot names a host when its host id is non-empty and not the removal marker (§5.6.1a).
    pub fn names_host(&self) -> bool {
        !self.host_id.is_empty() && self.host_id != REMOVED_HOST_ID
    }

    /// The `enabled` byte (§5.6.1). Its meaning is [OPEN] in the spec. Live 2026-12-09 (local
    /// finding): "disable" in a native peer's UI sets it to 0, and that peer then won't cross
    /// into the disabled computer.
    pub fn enabled(&self) -> bool {
        self.enabled != 0
    }

    pub fn keyboard_channel(&self) -> Option<u32> {
        (self.keyboard_channel != UNSET_CHANNEL).then_some(self.keyboard_channel)
    }
}

/// Layout strings with known geometry (§5.6.2 [CONFIRMED]).
pub const LAYOUT_HORIZONTAL: &str = "horizontal";
pub const LAYOUT_VERTICAL: &str = "vertical";

/// Layout string. Unknown/corner layouts give no edges (§5.6.2 [OPEN]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Horizontal,
    Vertical,
    Other,
}

impl Layout {
    /// The wire string, for layouts we may send.
    pub fn wire_name(self) -> Option<&'static str> {
        match self {
            Self::Horizontal => Some(LAYOUT_HORIZONTAL),
            Self::Vertical => Some(LAYOUT_VERTICAL),
            Self::Other => None,
        }
    }
}

/// `SettingsPacket` v1 body. Flags kept as raw bytes so pushes re-encode byte-identically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrangement {
    pub device: DeviceIdentity,
    /// Header `channel`: copied unchanged when pushing an edit; meaning [OPEN] (§5.6.1).
    pub channel: u32,
    pub counter: u32,
    pub layout: String,
    pub on: u8,
    pub ctrl_key: u8,
    pub copy_paste: u8,
    pub drag_drop: u8,
    pub hot_corners: u8,
    pub keyboard_link: u8,
    pub keyboard_id: u32,
    pub keyboard_serial: u32,
    pub slots: [Slot; SLOT_COUNT],
}

impl Message for Arrangement {
    const TYPE_NAME: &'static str = "SettingsPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.u32(self.device.devid)
            .u32(self.device.serial)
            .u32(self.channel)
            .u32(self.counter)
            .string(&self.layout)
            .u8(self.on)
            .u8(self.ctrl_key)
            .u8(self.copy_paste)
            .u8(self.drag_drop)
            .u8(self.hot_corners)
            .u8(self.keyboard_link)
            .u32(self.keyboard_id)
            .u32(self.keyboard_serial);
        for s in &self.slots {
            w.u32(s.channel)
                .u32(s.keyboard_channel)
                .string(&s.host_id)
                .u8(s.enabled);
        }
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let device = DeviceIdentity {
            devid: r.u32()?,
            serial: r.u32()?,
        };
        let channel = r.u32()?;
        let counter = r.u32()?;
        let layout = r.string()?.to_owned();
        let on = r.u8()?;
        let ctrl_key = r.u8()?;
        let copy_paste = r.u8()?;
        let drag_drop = r.u8()?;
        let hot_corners = r.u8()?;
        let keyboard_link = r.u8()?;
        let keyboard_id = r.u32()?;
        let keyboard_serial = r.u32()?;
        let mut slot = || -> Result<Slot, DecodeError> {
            Ok(Slot {
                channel: r.u32()?,
                keyboard_channel: r.u32()?,
                host_id: r.string()?.to_owned(),
                enabled: r.u8()?,
            })
        };
        let slots = [slot()?, slot()?, slot()?];
        Ok(Self {
            device,
            channel,
            counter,
            layout,
            on,
            ctrl_key,
            copy_paste,
            drag_drop,
            hot_corners,
            keyboard_link,
            keyboard_id,
            keyboard_serial,
            slots,
        })
    }
}

/// Result of locating a host by id (§5.6.1a).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Located {
    Absent,
    At(usize),
    /// Same host id in more than one slot: first index used, arrangement is conflicting.
    Conflict(usize),
}

impl Located {
    pub fn index(self) -> Option<usize> {
        match self {
            Self::Absent => None,
            Self::At(i) | Self::Conflict(i) => Some(i),
        }
    }
}

impl Arrangement {
    /// Decode a bare body (used for persisted state and the ch. 8 vectors).
    pub fn decode_body_bytes(body: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::new(body);
        let a = Self::decode_body(&mut r)?;
        r.finish()?;
        Ok(a)
    }

    pub fn encode_body_bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        self.encode_body(&mut w);
        w.into_bytes()
    }

    pub fn layout_kind(&self) -> Layout {
        match self.layout.as_str() {
            LAYOUT_HORIZONTAL => Layout::Horizontal,
            LAYOUT_VERTICAL => Layout::Vertical,
            _ => Layout::Other,
        }
    }

    pub fn ctrl_required(&self) -> bool {
        self.ctrl_key != 0
    }

    pub fn keyboard_link(&self) -> bool {
        self.keyboard_link != 0
    }

    /// Locate a host by exact host-id match; never by channel (§5.6.1a).
    pub fn locate(&self, host_id: &str) -> Located {
        if host_id.is_empty() || host_id == REMOVED_HOST_ID {
            return Located::Absent;
        }
        let mut found = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.names_host() && s.host_id == host_id)
            .map(|(i, _)| i);
        match (found.next(), found.next()) {
            (None, _) => Located::Absent,
            (Some(i), None) => Located::At(i),
            (Some(i), Some(_)) => Located::Conflict(i),
        }
    }

    /// `host_id` names a disabled record (see [`Slot::enabled`]).
    pub fn is_disabled(&self, host_id: &str) -> bool {
        self.locate(host_id)
            .index()
            .and_then(|i| self.slots.get(i))
            .is_some_and(|s| !s.enabled())
    }

    /// Presence for removal tracking (§8.8).
    pub fn contains(&self, host_id: &str) -> bool {
        self.locate(host_id).index().is_some()
    }

    /// Edge through which `own` reaches `peer`, or `None` (§6.4).
    pub fn edge_to(&self, own: &str, peer: &str) -> Option<Edge> {
        let k = self.locate(own).index()?;
        let j = self.locate(peer).index()?;
        if j == k {
            return None;
        }
        match (self.layout_kind(), j > k) {
            (Layout::Horizontal, true) => Some(Edge::Right),
            (Layout::Horizontal, false) => Some(Edge::Left),
            (Layout::Vertical, true) => Some(Edge::Bottom),
            (Layout::Vertical, false) => Some(Edge::Top),
            (Layout::Other, _) => None,
        }
    }

    /// The peer slot behind `edge` for `own`: the adjacent named slot in that direction (§6.4).
    /// With three hosts, only the nearest neighbour is reachable through an edge.
    pub fn peer_behind(&self, own: &str, edge: Edge) -> Option<&Slot> {
        let k = self.locate(own).index()?;
        let forward = match (self.layout_kind(), edge) {
            (Layout::Horizontal, Edge::Right) | (Layout::Vertical, Edge::Bottom) => true,
            (Layout::Horizontal, Edge::Left) | (Layout::Vertical, Edge::Top) => false,
            _ => return None,
        };
        let candidates: Vec<usize> = if forward {
            (k + 1..SLOT_COUNT).collect()
        } else {
            (0..k).rev().collect()
        };
        candidates
            .into_iter()
            .filter_map(|i| self.slots.get(i))
            .find(|s| s.names_host() && s.host_id != own)
    }

    /// Named entries other than `own`.
    pub fn peers<'a>(&'a self, own: &'a str) -> impl Iterator<Item = &'a Slot> + 'a {
        self.slots
            .iter()
            .filter(move |s| s.names_host() && s.host_id != own)
    }

    /// Channels claimed by more than one named entry (§6.10: report, never announce one).
    pub fn duplicate_channels(&self) -> Vec<u32> {
        let named: Vec<u32> = self
            .slots
            .iter()
            .filter(|s| s.names_host())
            .map(|s| s.channel)
            .collect();
        let mut dups: Vec<u32> = named
            .iter()
            .enumerate()
            .filter(|(i, c)| named[..*i].contains(c))
            .map(|(_, c)| *c)
            .collect();
        dups.dedup();
        dups
    }

    /// The same arrangement with `ctrl_key` (crossing requires Ctrl, §5.6.1 [CONFIRMED]) set.
    /// Counter + 1, header unchanged. Any peer may change a group flag (§5.6.4). `None` if it
    /// is already so.
    pub fn with_ctrl_required(&self, on: bool) -> Option<Self> {
        let flag = u8::from(on); // §5.6.1: each u8 flag is 0 or 1 [CONFIRMED]
        if self.ctrl_key == flag {
            return None;
        }
        let mut next = self.clone();
        next.ctrl_key = flag;
        next.counter = self.counter.wrapping_add(1);
        Some(next)
    }

    /// The same arrangement linking another keyboard (§5.6.1 `keyboard_id`/`keyboard_serial`,
    /// spec §7.7.1). Every host's `keyboard_channel` is cleared: values for the old keyboard
    /// mean nothing on the new one, and a peer skips the keyboard while its entry is UNSET
    /// (§7.7.1 [INFERRED]). Who fills them in again is §7.7.1 [OPEN]. Counter + 1. `None` if
    /// this keyboard is already linked.
    pub fn with_keyboard(&self, keyboard_id: u32, keyboard_serial: u32) -> Option<Self> {
        if self.keyboard_id == keyboard_id && self.keyboard_serial == keyboard_serial {
            return None;
        }
        let mut next = self.clone();
        next.keyboard_id = keyboard_id;
        next.keyboard_serial = keyboard_serial;
        for s in &mut next.slots {
            s.keyboard_channel = UNSET_CHANNEL;
        }
        next.counter = self.counter.wrapping_add(1);
        Some(next)
    }

    /// The same arrangement with `keyboard_link` (keyboard follows the mouse, §5.6.1) set.
    /// Counter + 1, header unchanged. Local policy: any peer
    /// may change a group flag; who may is §5.6.4 [OPEN]. `None` if it is already so.
    pub fn with_keyboard_link(&self, on: bool) -> Option<Self> {
        let flag = u8::from(on); // §5.6.1: each u8 flag is 0 or 1 [CONFIRMED]
        if self.keyboard_link == flag {
            return None;
        }
        let mut next = self.clone();
        next.keyboard_link = flag;
        next.counter = self.counter.wrapping_add(1);
        Some(next)
    }

    /// `host_id`'s record with `enabled` set to `on`, counter + 1: the only change a native
    /// peer's "disable"/"enable" was seen to make (live 2026-12-09, local finding; `enabled`
    /// is §5.6.1 [OPEN]). `None` if `host_id` is not named or already set that way.
    pub fn with_enabled(&self, host_id: &str, on: bool) -> Option<Self> {
        let i = self.locate(host_id).index()?;
        let flag = u8::from(on);
        if self.slots.get(i)?.enabled == flag {
            return None;
        }
        let mut next = self.clone();
        next.slots.get_mut(i)?.enabled = flag;
        next.counter = self.counter.wrapping_add(1);
        Some(next)
    }

    /// Host ids of the named records, in record order (`--remove-from-flow` and empty excluded).
    pub fn named_hosts(&self) -> Vec<&str> {
        self.slots
            .iter()
            .filter(|s| s.names_host())
            .map(|s| s.host_id.as_str())
            .collect()
    }

    /// The header changes some removing peers add to the removal form (§8.8 [CONFIRMED: live
    /// interop]): `keyboard_link` 0, keyboard id and serial 0xFFFFFFFF, `copy_paste` and
    /// `drag_drop` 1. They describe a dissolved group; no host acts on them.
    pub fn with_removal_header_reset(mut self) -> Self {
        self.keyboard_link = 0;
        self.keyboard_id = UNSET_CHANNEL;
        self.keyboard_serial = UNSET_CHANNEL;
        self.copy_paste = 1;
        self.drag_drop = 1;
        self
    }

    /// The two-host removal form (§8.8 [CONFIRMED: decrypted capture]): every named record's
    /// `host_id` becomes `"--remove-from-flow"` and its `keyboard_channel` UNSET; `channel`,
    /// `enabled`, the empty record and the header stay. Counter + 1. Pushed by the computer on
    /// which the user removes a computer; in a two-host group this dissolves the group for
    /// both. `None` unless exactly two records are named: the form for larger groups is
    /// §8.8 [OPEN].
    pub fn removal_form(&self) -> Option<Self> {
        if self.named_hosts().len() != 2 {
            return None;
        }
        let mut next = self.clone();
        for s in next.slots.iter_mut().filter(|s| s.names_host()) {
            s.host_id = REMOVED_HOST_ID.to_owned();
            s.keyboard_channel = UNSET_CHANNEL;
        }
        next.counter = self.counter.wrapping_add(1);
        Some(next)
    }

    /// The same arrangement with `layout` and its named hosts in `order` (§5.6.2: array
    /// position is place, 0 = left/top). Whole slot records move (channel, keyboard channel,
    /// `enabled` stay with their host); empty and removed slots keep their positions.
    /// Counter + 1, header unchanged.
    ///
    /// Any peer may change the order or layout (§5.6.4). `None` for a layout without known geometry, if
    /// `order` is not exactly the named hosts (each once), or if nothing changes.
    pub fn rearranged(&self, layout: Layout, order: &[&str]) -> Option<Self> {
        let layout = layout.wire_name()?;
        let named: Vec<usize> = (0..SLOT_COUNT)
            .filter(|&i| self.slots.get(i).is_some_and(Slot::names_host))
            .collect();
        if order.len() != named.len() {
            return None;
        }
        let mut next = self.clone();
        layout.clone_into(&mut next.layout);
        for (&pos, host) in named.iter().zip(order) {
            let Located::At(from) = self.locate(host) else {
                return None; // unknown, duplicated in the arrangement, or not a host
            };
            *next.slots.get_mut(pos)? = self.slots.get(from)?.clone();
        }
        // Each host exactly once: a repeat in `order` would leave another host out.
        let once = |i: usize| {
            next.slots
                .get(i)
                .is_some_and(|s| order.iter().filter(|h| **h == s.host_id).count() == 1)
        };
        if !named.iter().all(|&i| once(i)) {
            return None;
        }
        if next == *self {
            return None;
        }
        next.counter = self.counter.wrapping_add(1);
        Some(next)
    }

    /// The corrected arrangement to push back, if one is needed (§5.6.4):
    /// our entry's channel set to `own_channel`, its `keyboard_channel` set to `own_keyboard` when
    /// known (local policy: each host reports its own keyboard slot), and (by default policy)
    /// clipboard and
    /// drag-drop forced off. Counter + 1. Header fields unchanged. Returns `None` if no change is
    /// needed, if we have no entry, or if our host id is in conflict.
    pub fn correction(
        &self,
        own: &str,
        own_channel: u32,
        own_keyboard: Option<u32>,
        force_sharing_off: bool,
    ) -> Option<Self> {
        let Located::At(k) = self.locate(own) else {
            return None;
        };
        // Never announce a channel another named entry already holds (§6.10).
        if self
            .slots
            .iter()
            .enumerate()
            .any(|(i, s)| i != k && s.names_host() && s.channel == own_channel)
        {
            return None;
        }
        let mut next = self.clone();
        next.slots[k].channel = own_channel;
        if let Some(kb) = own_keyboard {
            next.slots[k].keyboard_channel = kb;
        }
        if force_sharing_off {
            next.copy_paste = 0;
            next.drag_drop = 0;
        }
        if next == *self {
            return None;
        }
        next.counter = self.counter.wrapping_add(1);
        Some(next)
    }
}
