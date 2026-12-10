// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Lifecycle core (spec ch. 4 receiver rules, ch. 8): pure and synchronous. Inputs are
//! decoded packets and session events with an injected clock; outputs are [`Action`]s that the
//! I/O layer executes. No sockets, no HID++ here.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

use linflow_ipc::SessionPhase;
use linflow_proto::arrangement::{Arrangement, Layout, Located, REMOVED_HOST_ID};
use linflow_proto::device_key::DeviceIdentity;
use linflow_proto::message::Message;
use linflow_proto::packets::{
    Announce, Beacon, DiscoveryPacket, InitiateDiscovery, PORT_DISCOVERY_BROADCAST,
    PORT_DISCOVERY_UNICAST, Ping,
};
use tracing::{info, warn};

use crate::config::{AddTrigger, Config};
use crate::state::{KeyboardSlot, PeerRecord, State};

/// Something the I/O layer must do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Seal `payload` under the device key and send it to `to`.
    Udp { to: SocketAddrV4, payload: Vec<u8> },
    /// Seal and send to every directed broadcast address at `port`.
    Broadcast { port: u16, payload: Vec<u8> },
    /// Open a session to this peer.
    Dial { host: String, addr: Ipv4Addr },
    /// Close the session with this peer.
    Close { host: String },
    /// Send this arrangement to the peer (DeviceData-wrapped).
    PushSettings {
        host: String,
        arrangement: Arrangement,
    },
    /// The arrangement changed: flow control must re-derive edges.
    ArrangementChanged,
    /// Write `state` to disk.
    Persist,
}

#[derive(Debug, Clone, Default)]
struct Sess {
    started: Option<Instant>,
    /// The address dialed, or the one the peer dialed us from.
    addr: Option<Ipv4Addr>,
    /// Accepted from a host not in our table because add mode was on.
    via_add: bool,
    established: bool,
    device_connected: bool,
    settings_seen: u32,
    present: bool,
    pushed: bool,
    /// Pushed once more because our keyboard slot was missing (keyboard link turned on later).
    pushed_kb: bool,
}

#[derive(Debug, Clone)]
struct Backoff {
    delay: Duration,
    not_before: Instant,
}

/// Lifecycle state machine.
#[derive(Debug)]
pub struct Core {
    pub cfg: Config,
    pub state: State,
    pub host_id: String,
    pub own_slot: Option<u8>,
    pub device: DeviceIdentity,
    sessions: HashMap<String, Sess>,
    /// Redial backoff per (peer, address), so a failed dial to an address seen only in
    /// discovery does not delay the verified one (local policy).
    backoff: HashMap<(String, Ipv4Addr), Backoff>,
    /// Latest discovery source address per peer. Only a hint: discovery can be replayed with
    /// a spoofed source, so it is never persisted; `PeerRecord::last_ip` holds the address
    /// of the last established session.
    hint_ip: HashMap<String, Ipv4Addr>,
    /// Peers on a lower slot that we are waiting for to dial us, since when (§8.5).
    awaiting_dial: HashMap<String, Instant>,
    last_initiate: Option<Instant>,
    /// The peer whose SettingsPacket last removed us (§8.8). For status only; never cleared,
    /// shown while UNCONFIGURED.
    pub removed_by: Option<String>,
    /// Experimental add mode started from this computer (local policy; the spec only saw adds
    /// started on the native side, §8.4): until then, broadcast flag-1 InitiateDiscovery even
    /// while UNCONFIGURED, and accept sessions from hosts not in our table.
    pub add_until: Option<Instant>,
    /// When a flag-1 InitiateDiscovery (an add round, §8.4 round 1) last arrived, per sender
    /// channel. Gates re-adding a host that removed us.
    add_round: HashMap<u32, Instant>,
    /// Hosts that removed us whose stray Pings were already logged once.
    told_removed: HashSet<String>,
}

/// Local policy: how recent an add round must be for a removed host's Ping to re-add it.
const ADD_ROUND_WINDOW: Duration = Duration::from_secs(60);

/// Validate a host id for our own use (§5.6.1a, §1.2).
pub fn valid_own_host_id(h: &str) -> bool {
    !h.is_empty() && h != REMOVED_HOST_ID && h.len() <= 63
}

impl Core {
    pub fn new(cfg: Config, state: State, host_id: String, device: DeviceIdentity) -> Self {
        Self {
            own_slot: cfg.own_slot.or(state.own_slot),
            cfg,
            state,
            host_id,
            device,
            sessions: HashMap::new(),
            backoff: HashMap::new(),
            hint_ip: HashMap::new(),
            awaiting_dial: HashMap::new(),
            last_initiate: None,
            removed_by: None,
            add_until: None,
            add_round: HashMap::new(),
            told_removed: HashSet::new(),
        }
    }

    /// Our session with `host`, for status (local policy: control interface).
    pub fn session_phase(&self, host: &str) -> SessionPhase {
        match self.sessions.get(host) {
            None => SessionPhase::None,
            Some(s) if s.device_connected => SessionPhase::Connected,
            Some(s) if s.established => SessionPhase::Established,
            Some(_) => SessionPhase::Connecting,
        }
    }

    pub fn configured(&self) -> bool {
        self.state.configured()
    }

    /// Own slot from a successful device read (§7.5.1 step 2). Returns actions if it changed.
    pub fn set_own_slot_from_device(&mut self, slot: u8) -> Vec<Action> {
        if self.cfg.own_slot.is_some() {
            return vec![];
        }
        let changed = self.own_slot != Some(slot);
        self.own_slot = Some(slot);
        if self.state.own_slot != Some(slot) {
            if let Some(old) = self.state.own_slot {
                warn!(old, new = slot, "own slot changed; re-announcing (§6.10)");
            }
            self.state.own_slot = Some(slot);
            let mut a = vec![Action::Persist];
            if changed {
                // Re-assert in each live session's next push.
                for s in self.sessions.values_mut() {
                    s.pushed = false;
                }
                a.push(Action::ArrangementChanged);
            }
            return a;
        }
        vec![]
    }

    fn own_channel(&self) -> Option<u32> {
        self.own_slot.map(u32::from)
    }

    /// Our keyboard slot to report in our entry of `a`: only if policy allows, `a` links a
    /// keyboard, and it is the keyboard we read the slot from.
    fn own_keyboard(&self, a: &Arrangement) -> Option<u32> {
        if !self.cfg.policy.assert_keyboard_channel || !a.keyboard_link() {
            return None;
        }
        let k = self.state.own_keyboard?;
        (k.devid == a.keyboard_id && k.serial == a.keyboard_serial).then_some(u32::from(k.slot))
    }

    /// Slot read from the linked keyboard `kb` while it is on this host. If it changed, persist
    /// it. Whenever the arrangement doesn't carry it (changed, or a peer reset it), push a
    /// corrected arrangement now to every peer we are listed with.
    pub fn set_own_keyboard_slot(&mut self, kb: DeviceIdentity, slot: u8) -> Vec<Action> {
        let rec = KeyboardSlot {
            devid: kb.devid,
            serial: kb.serial,
            slot,
        };
        let mut out = vec![];
        if self.state.own_keyboard != Some(rec) {
            info!(slot, "own keyboard slot learned");
            self.state.own_keyboard = Some(rec);
            out.push(Action::Persist);
        }
        let (Some(own), Some(a)) = (self.own_channel(), self.state.arrangement()) else {
            return out;
        };
        let Some(c) = a.correction(
            &self.host_id,
            own,
            self.own_keyboard(&a),
            !self.cfg.policy.allow_sharing,
        ) else {
            return out;
        };
        let hosts: Vec<String> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.present)
            .map(|(h, _)| h.clone())
            .collect();
        if hosts.is_empty() {
            return out;
        }
        info!(
            counter = c.counter,
            "pushing arrangement with our keyboard slot"
        );
        self.state.set_arrangement(&c);
        for host in hosts {
            out.push(Action::PushSettings {
                host,
                arrangement: c.clone(),
            });
        }
        out
    }

    fn announce(&self, flag: u8, port: u16) -> Option<Announce> {
        Some(Announce {
            device: self.device,
            channel: self.own_channel()?,
            host_id: self.host_id.clone(),
            flag,
            port,
        })
    }

    // ------------------------------------------------------------ discovery (ch. 4)

    /// A decrypted discovery datagram from `from`, received on local port `local_port`.
    pub fn on_discovery(
        &mut self,
        from: SocketAddrV4,
        local_port: u16,
        pkt: &DiscoveryPacket,
        now: Instant,
        unix: u64,
    ) -> Vec<Action> {
        let Some(own) = self.own_channel() else {
            return vec![]; // own slot unknown: send nothing at all (§7.5.1 case 4)
        };
        let Some(device) = pkt.device() else {
            return vec![]; // unknown type: ignored
        };
        if device != self.device {
            return vec![]; // §4.5 step 3
        }
        if pkt.channel() == Some(own) {
            return vec![]; // own looped-back broadcast or same-slot sender (§4.4 rule 4)
        }
        let ip = *from.ip();
        match pkt {
            DiscoveryPacket::Initiate(i) => {
                if i.flag == 1 {
                    self.add_round.insert(i.channel, now);
                }
                // Answer with a unicast Beacon to the port it arrived on (§4.4 step 2, §8.3).
                let Some(a) = self.announce(i.flag, local_port) else {
                    return vec![];
                };
                vec![Action::Udp {
                    to: SocketAddrV4::new(ip, local_port),
                    payload: Beacon(a).to_bytes(),
                }]
            }
            DiscoveryPacket::Beacon(Beacon(b)) => {
                if b.channel > 2 {
                    return vec![];
                }
                // Ping to Beacon.port (§4.4 step 3). A port that is not a discovery port is
                // tolerated by falling back to the unicast port [INFERRED].
                let port = if b.port == PORT_DISCOVERY_BROADCAST || b.port == PORT_DISCOVERY_UNICAST
                {
                    b.port
                } else {
                    PORT_DISCOVERY_UNICAST
                };
                let mut out = vec![];
                if let Some(a) = self.announce(b.flag, self.cfg.session.advertised_port) {
                    out.push(Action::Udp {
                        to: SocketAddrV4::new(ip, port),
                        payload: Ping(a).to_bytes(),
                    });
                }
                // Add mode started here (local policy, experiment): a flag-1 Beacon answering
                // our flag-1 InitiateDiscovery adds its sender, as a flag-1 Ping does (§8.4).
                // Seen live: a peer placed us in its arrangement after our Pings but
                // never sent a Ping or dialed, so without this no session ever starts.
                if b.flag == 1 && self.adding(now) && !self.state.peers.contains_key(&b.host_id) {
                    out.extend(self.maybe_add(b, ip, now, unix));
                    return out;
                }
                out.extend(self.peer_seen(&b.host_id, b.channel, ip, now));
                out
            }
            DiscoveryPacket::Ping(Ping(p)) => {
                if p.channel > 2 {
                    return vec![];
                }
                if self.state.peers.contains_key(&p.host_id) {
                    return self.peer_seen(&p.host_id, p.channel, ip, now);
                }
                self.maybe_add(p, ip, now, unix)
            }
            DiscoveryPacket::Unknown { .. } => vec![],
        }
    }

    /// Add trigger (§8.4 step 5).
    fn maybe_add(&mut self, p: &Announce, ip: Ipv4Addr, now: Instant, unix: u64) -> Vec<Action> {
        let trigger = match self.cfg.discovery.add_trigger {
            AddTrigger::Flag1 => p.flag == 1,
            AddTrigger::AnyPing => true,
        };
        if !trigger || p.host_id == self.host_id || !valid_peer_host_id(&p.host_id) {
            return vec![];
        }
        // Local policy: a host that removed us is re-added only after a
        // new add round from its slot, or while add mode runs here. A lone flag-1 Ping is not
        // enough: it may be stray (§8.11 [OPEN]) or provoked by a replayed InitiateDiscovery.
        if self.state.removed_by.contains(&p.host_id) {
            let round = self
                .add_round
                .get(&p.channel)
                .is_some_and(|t| now.duration_since(*t) <= ADD_ROUND_WINDOW);
            if !round && !self.adding(now) {
                if self.told_removed.insert(p.host_id.clone()) {
                    info!(peer = %p.host_id, "flag-1 Ping from a host that removed us, outside an add round: not re-adding");
                }
                return vec![];
            }
            self.state.removed_by.remove(&p.host_id);
            self.told_removed.remove(&p.host_id);
        }
        info!(peer = %p.host_id, slot = p.channel, %ip, "add trigger: provisional peer");
        if self.add_until.take().is_some() {
            info!("add mode ended: found a computer");
        }
        self.state.peers.insert(
            p.host_id.clone(),
            PeerRecord {
                devid: p.device.devid,
                serial: p.device.serial,
                slot: p.channel,
                last_ip: None, // set when a session comes up
                provisional: true,
                provisional_since: unix,
                provisional_sessions: 0,
                seen_self: false,
            },
        );
        let mut out = vec![Action::Persist];
        if self.cfg.discovery.ping_adder_on_add
            && let Some(a) = self.announce(1, self.cfg.session.advertised_port)
        {
            out.push(Action::Udp {
                to: SocketAddrV4::new(ip, PORT_DISCOVERY_UNICAST),
                payload: Ping(a).to_bytes(),
            });
        }
        // Start broadcasting now (CONFIGURED), so round 2 runs promptly.
        self.last_initiate = None;
        out.extend(self.peer_seen(&p.host_id, p.channel, ip, now));
        out
    }

    /// A discovery datagram from a peer in our table: record it, maybe dial (§8.5).
    fn peer_seen(&mut self, host: &str, slot: u32, ip: Ipv4Addr, now: Instant) -> Vec<Action> {
        let Some(peer) = self.state.peers.get_mut(host) else {
            return vec![];
        };
        let mut out = vec![];
        self.hint_ip.insert(host.to_owned(), ip);
        if peer.slot != slot {
            peer.slot = slot;
            out.push(Action::Persist);
        }
        let verified: Option<Ipv4Addr> = peer.last_ip.as_deref().and_then(|s| s.parse().ok());
        if self.sessions.contains_key(host) {
            return out; // one session (or dial) per peer
        }
        // The verified address first, then the one this datagram came from.
        let Some(addr) = verified.into_iter().chain(std::iter::once(ip)).find(|a| {
            self.backoff
                .get(&(host.to_owned(), *a))
                .is_none_or(|b| now >= b.not_before)
        }) else {
            return out;
        };
        if !self.cfg.session.dial {
            return out; // waiting for the peer to dial us (experiment, config session.dial)
        }
        // §8.5 [INFERRED]: the lower channel dials. The trigger stays any discovery datagram
        // from the peer (§8.5 [CONFIRMED: live]), not only Pings: accept liberally.
        let we_dial = self.own_channel().is_some_and(|own| own < slot);
        // A higher slot never dials (local policy); it waits to be dialed.
        if !we_dial {
            self.awaiting_dial.entry(host.to_owned()).or_insert_with(|| {
                info!(peer = %host, peer_slot = slot, "peer is on a lower slot: waiting for it to dial us (§8.5)");
                now
            });
            return out;
        }
        self.awaiting_dial.remove(host);
        self.sessions.insert(
            host.to_owned(),
            Sess {
                started: Some(now),
                addr: Some(addr),
                ..Default::default()
            },
        );
        out.push(Action::Dial {
            host: host.to_owned(),
            addr,
        });
        out
    }

    /// Periodic work: InitiateDiscovery while configured (§8.3), provisional expiry (§8.4).
    pub fn on_tick(&mut self, now: Instant, unix: u64) -> Vec<Action> {
        // Provisional peers are never dropped (local policy, overriding the
        // §8.4 step 7 [INFERRED] recommendation); only a removal (§8.8) forgets a peer.
        let _ = unix;
        let mut out = vec![];
        let adding = self.adding(now);
        if (!self.configured() && !adding) || self.own_slot.is_none() {
            return out;
        }
        let period = Duration::from_millis(self.cfg.discovery.period_ms);
        if self
            .last_initiate
            .is_some_and(|t| now.duration_since(t) < period)
        {
            return out;
        }
        self.last_initiate = Some(now);
        let Some(channel) = self.own_channel() else {
            return out;
        };
        let payload = InitiateDiscovery {
            device: self.device,
            channel,
            // flag 1 is what a peer with its add flow open sends (§8.4 round 1)
            flag: if adding {
                1
            } else {
                self.cfg.discovery.initiate_flag
            },
        }
        .to_bytes();
        out.push(Action::Broadcast {
            port: PORT_DISCOVERY_BROADCAST,
            payload: payload.clone(),
        });
        // Verified address, or the discovery hint for a peer never connected.
        let mut targets: Vec<Ipv4Addr> = self
            .state
            .peers
            .iter()
            .filter_map(|(h, p)| {
                p.last_ip
                    .as_deref()
                    .and_then(|s| s.parse().ok())
                    .or_else(|| self.hint_ip.get(h).copied())
            })
            .collect();
        targets.extend(self.cfg.network.unicast_targets.iter().copied());
        targets.sort();
        targets.dedup();
        for ip in targets {
            out.push(Action::Udp {
                to: SocketAddrV4::new(ip, PORT_DISCOVERY_UNICAST),
                payload: payload.clone(),
            });
        }
        out
    }

    fn forget_peer(&mut self, host: &str) -> Vec<Action> {
        self.state.peers.remove(host);
        self.backoff.retain(|(h, _), _| h != host);
        self.hint_ip.remove(host);
        self.awaiting_dial.remove(host);
        let mut out = vec![Action::Persist];
        if self.sessions.contains_key(host) {
            out.push(Action::Close {
                host: host.to_owned(),
            });
        }
        if !self.configured() {
            info!("no peers left: UNCONFIGURED, going silent");
        }
        out
    }

    // ------------------------------------------------------------ sessions (ch. 3, 5, 8)

    /// Start (or extend) add mode for `secs`; the next tick broadcasts at once.
    pub fn start_add(&mut self, now: Instant, secs: u64) {
        self.add_until = Some(now + Duration::from_secs(secs));
        self.last_initiate = None;
    }

    /// End add mode early (local policy): flag-1 broadcasts stop at the next tick and unknown
    /// hosts are refused again. Returns whether it was running.
    pub fn stop_add(&mut self, now: Instant) -> bool {
        let was = self.adding(now);
        self.add_until = None;
        self.last_initiate = None;
        was
    }

    pub fn adding(&self, now: Instant) -> bool {
        self.add_until.is_some_and(|t| now < t)
    }

    /// A peer dialed us and sent a valid ClientHello. Accept only peers in our table
    /// (§8.5 [INFERRED: recommendation]) and keep one session per peer (§8.5 [INFERRED]).
    pub fn on_incoming(
        &mut self,
        host: &str,
        from: Ipv4Addr,
        now: Instant,
    ) -> Result<(), &'static str> {
        if !valid_peer_host_id(host) {
            return Err("invalid host id");
        }
        let known = self.state.peers.contains_key(host);
        if !known && !self.adding(now) {
            return Err("host is not in our peer table");
        }
        if self.sessions.contains_key(host) {
            return Err("a session (or dial) with this peer is already in progress");
        }
        if self.awaiting_dial.remove(host).is_some() {
            info!(peer = %host, "lower-slot peer dialed us, as §8.5 predicts");
        }
        self.sessions.insert(
            host.to_owned(),
            Sess {
                started: Some(now),
                addr: Some(from),
                via_add: !known,
                ..Default::default()
            },
        );
        Ok(())
    }

    /// A session completed its handshake: its address becomes the peer's verified address.
    pub fn on_session_up(&mut self, host: &str, peer_host_id: &str) -> Vec<Action> {
        if peer_host_id != host {
            // Local policy: another key holder answered at this address.
            // Everything on the session would be taken for `host`, removal included, so close.
            warn!(%host, %peer_host_id, "session peer is not the host we expected; closing");
            return vec![Action::Close {
                host: host.to_owned(),
            }];
        }
        let Some(s) = self.sessions.get_mut(host) else {
            return vec![];
        };
        s.established = true;
        let Some(addr) = s.addr.map(|a| a.to_string()) else {
            return vec![];
        };
        match self.state.peers.get_mut(host) {
            Some(p) if p.last_ip.as_deref() != Some(addr.as_str()) => {
                p.last_ip = Some(addr);
                vec![Action::Persist]
            }
            _ => vec![],
        }
    }

    pub fn on_device_connected(&mut self, host: &str) {
        if let Some(s) = self.sessions.get_mut(host) {
            s.device_connected = true;
        }
    }

    /// Session ended (or dial failed). Rate-limits redials (§8.7).
    pub fn on_session_down(&mut self, host: &str, now: Instant) {
        let sess = self.sessions.remove(host);
        let lasted = sess
            .as_ref()
            .and_then(|s| s.started)
            .map(|t| now.duration_since(t))
            .unwrap_or_default();
        let min = Duration::from_millis(self.cfg.session.backoff_min_ms);
        let max = Duration::from_millis(self.cfg.session.backoff_max_ms);
        let reset = Duration::from_millis(self.cfg.session.backoff_reset_ms);
        if let Some(addr) = sess.as_ref().and_then(|s| s.addr) {
            let k = (host.to_owned(), addr);
            let delay = if lasted >= reset {
                min
            } else {
                self.backoff
                    .get(&k)
                    .map(|b| (b.delay * 2).min(max))
                    .unwrap_or(min)
            };
            self.backoff.insert(
                k,
                Backoff {
                    delay,
                    not_before: now + delay,
                },
            );
        }
        if let Some(p) = self.state.peers.get_mut(host)
            && p.provisional
            && sess.is_some_and(|s| s.established)
        {
            p.provisional_sessions += 1;
        }
    }

    /// Whether flow may cross to `host` (§6.4: live session, device-connect done).
    /// Whether flow may cross to `host` (§6.4): only a live, device-connected session counts.
    /// Discovery is authenticated but replayable, so it never proves presence (local policy).
    pub fn peer_present(&self, host: &str) -> bool {
        self.sessions
            .get(host)
            .is_some_and(|s| s.established && s.device_connected)
    }

    /// Push a new layout and host order (left→right or top→bottom, §5.6.2) to every connected
    /// peer. Any peer may change them (§5.6.4); the I/O layer still logs what peers send back
    /// (local policy).
    pub fn rearrange(&mut self, layout: Layout, order: &[String]) -> Result<Vec<Action>, String> {
        let a = self
            .state
            .arrangement()
            .ok_or("no arrangement received yet")?;
        let refs: Vec<&str> = order.iter().map(String::as_str).collect();
        let next = a.rearranged(layout, &refs).ok_or(
            "the layout must be horizontal or vertical, the order must list every computer in \
             the arrangement exactly once, and something must change",
        )?;
        warn!(
            counter = next.counter,
            layout = %next.layout,
            ?order,
            "pushing a rearranged arrangement to peers (§5.6.4)"
        );
        self.push_edit(next)
    }

    /// Turn "crossing requires Ctrl" on or off for the group (§5.6.1 `ctrl_key`), pushed as a
    /// arrangement edit like [`Self::rearrange`].
    pub fn set_ctrl_required(&mut self, on: bool) -> Result<Vec<Action>, String> {
        let a = self
            .state
            .arrangement()
            .ok_or("no arrangement received yet")?;
        let next = a.with_ctrl_required(on).ok_or("already set that way")?;
        warn!(
            counter = next.counter,
            on, "pushing ctrl_key to peers (§5.6.4)"
        );
        self.push_edit(next)
    }

    /// Turn "keyboard follows the mouse" on or off for the group (§5.6.1 `keyboard_link`),
    /// pushed like [`Self::set_ctrl_required`]. Turning it on also fills in our keyboard slot
    /// when we know it, so the other computers can send the keyboard back.
    pub fn set_keyboard_link(&mut self, on: bool) -> Result<Vec<Action>, String> {
        let a = self
            .state
            .arrangement()
            .ok_or("no arrangement received yet")?;
        let mut next = a.with_keyboard_link(on).ok_or("already set that way")?;
        if let (Some(own), Some(kb)) = (self.own_channel(), self.own_keyboard(&next))
            && let Some(mut c) = next.correction(&self.host_id, own, Some(kb), false)
        {
            c.counter = next.counter;
            next = c;
        }
        info!(
            counter = next.counter,
            on, "pushing keyboard link (§5.6.4 [OPEN])"
        );
        self.push_edit(next)
    }

    /// Link another keyboard for the group (spec §7.7.1), chosen by its control-interface
    /// reference from the keyboards seen here. Fills in our own `keyboard_channel` when we
    /// know our slot on it; the other hosts' entries start UNSET (§7.7.1 [OPEN]).
    pub fn set_linked_keyboard(&mut self, reference: &str) -> Result<Vec<Action>, String> {
        let kb = self
            .state
            .keyboards
            .iter()
            .find(|k| crate::keyboards::reference(k.identity()) == reference)
            .cloned()
            .ok_or("unknown keyboard")?;
        if !kb.eligible {
            return Err("that keyboard can't follow the mouse (§7.7.1)".to_owned());
        }
        let a = self
            .state
            .arrangement()
            .ok_or("no arrangement received yet")?;
        let mut next = a
            .with_keyboard(kb.devid, kb.serial)
            .ok_or("already linked")?;
        if let Some(slot) = kb.our_slot {
            self.state.own_keyboard = Some(KeyboardSlot {
                devid: kb.devid,
                serial: kb.serial,
                slot,
            });
        }
        if let (Some(own), Some(k)) = (self.own_channel(), self.own_keyboard(&next))
            && let Some(mut c) = next.correction(&self.host_id, own, Some(k), false)
        {
            c.counter = next.counter;
            next = c;
        }
        info!(counter = next.counter, keyboard = %crate::keyboards::display_name(&kb), "pushing linked keyboard (§7.7.1)");
        self.push_edit(next)
    }

    /// Remove `host` from the group; `host` may be this computer ("leave") or the other one.
    /// Only for a group of two (§8.8: the form for larger groups is [OPEN]), where both mean
    /// the same thing: push the removal form to the other computer, as a native removing
    /// peer does (§8.8 [CONFIRMED]), then close the session and forget it (run.rs first gives
    /// the peer `policy.removal_close_delay_ms` to close it itself). The other computer
    /// is re-added only through a new add round, like a host that removed us (local policy).
    /// If it is offline nothing can reach it: forget it locally, and it keeps listing this
    /// computer until the user removes it there (§8.7).
    pub fn remove_computer(&mut self, host: &str) -> Result<Vec<Action>, String> {
        let a = self
            .state
            .arrangement()
            .ok_or("no arrangement received yet")?;
        let named = a.named_hosts();
        if !named.contains(&host) {
            return Err(format!("{host} is not in the arrangement"));
        }
        let mut next = a.removal_form().ok_or(
            "removing a computer from a group of three or more isn't supported yet; \
             remove it in Options+ on another computer",
        )?;
        if self.cfg.policy.removal_form == crate::config::RemovalForm::Reset {
            next = next.with_removal_header_reset();
        }
        let other = named
            .iter()
            .find(|h| **h != self.host_id)
            .map(|h| (*h).to_owned())
            .ok_or("this computer is not in the arrangement")?;
        let online = self.sessions.get(&other).is_some_and(|s| s.present);
        self.state.set_arrangement(&next);
        self.state.removed_by.insert(other.clone());
        let mut out = vec![Action::ArrangementChanged];
        if online {
            info!(peer = %other, removed = %host, counter = next.counter, "removing a computer: pushing the removal form (§8.8)");
            out.push(Action::PushSettings {
                host: other.clone(),
                arrangement: next,
            });
        } else {
            warn!(peer = %other, removed = %host, "removing a computer while it is offline: forgotten here only; remove this computer in Options+ there too (§8.7)");
        }
        out.extend(self.forget_peer(&other));
        Ok(out)
    }

    /// Disable or enable `host` (this computer or a peer) for the whole group: pushed as an
    /// arrangement edit that changes only that record's `enabled` byte (see
    /// [`Arrangement::with_enabled`]).
    pub fn set_enabled(&mut self, host: &str, on: bool) -> Result<Vec<Action>, String> {
        let a = self
            .state
            .arrangement()
            .ok_or("no arrangement received yet")?;
        if a.locate(host).index().is_none() {
            return Err(format!("{host} is not in the arrangement"));
        }
        let next = a.with_enabled(host, on).ok_or("already set that way")?;
        info!(%host, on, counter = next.counter, "pushing enabled (§5.6.1)");
        self.push_edit(next)
    }

    /// Store `next` and push it to every connected peer.
    fn push_edit(&mut self, next: Arrangement) -> Result<Vec<Action>, String> {
        let mut hosts: Vec<String> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.present)
            .map(|(h, _)| h.clone())
            .collect();
        hosts.sort();
        if hosts.is_empty() {
            return Err(
                "the other computer isn’t connected. Try again once it’s on and online".to_owned(),
            );
        }
        self.state.set_arrangement(&next);
        let mut out = vec![Action::ArrangementChanged, Action::Persist];
        out.extend(hosts.into_iter().map(|host| Action::PushSettings {
            host,
            arrangement: next.clone(),
        }));
        Ok(out)
    }

    /// A SettingsPacket from `host` (§5.6.3, §5.6.4, §8.4 step 7, §8.8).
    pub fn on_settings(&mut self, host: &str, a: &Arrangement) -> Vec<Action> {
        if a.device != self.device {
            warn!(peer = %host, "SettingsPacket for a different device; ignored");
            return vec![];
        }
        let removal_offline = self.cfg.discovery.removal_while_offline;
        let own_kb = self.own_keyboard(a);
        let known = self.state.peers.contains_key(host);
        let Some(sess) = self.sessions.get_mut(host) else {
            return vec![];
        };
        if !known && !sess.via_add {
            // A host no longer in our table (e.g. removed meanwhile) does not get
            // to set our arrangement.
            info!(peer = %host, "arrangement from a host not in our table; ignored");
            return vec![];
        }
        let first = sess.settings_seen == 0;
        sess.settings_seen += 1;
        let mut out = vec![Action::ArrangementChanged, Action::Persist];
        self.state.set_arrangement(a);

        let dups = a.duplicate_channels();
        if !dups.is_empty() {
            warn!(
                ?dups,
                "arrangement has duplicate slots; peers will flap sessions (§6.10, §8.9)"
            );
        }
        let me = a.locate(&self.host_id);
        if let Located::Conflict(_) = me {
            warn!("our host id appears twice in the arrangement; not pushing (§5.6.1a)");
        }
        if me.index().is_some() {
            sess.present = true;
            // Once per session (§5.6.4), plus once more if our keyboard slot is missing, e.g.
            // keyboard link was switched on mid-session (local policy).
            let kb_missing = own_kb.is_some_and(|kb| {
                me.index()
                    .and_then(|i| a.slots.get(i))
                    .is_some_and(|s| s.keyboard_channel != kb)
            });
            let need_push = !sess.pushed || (kb_missing && !sess.pushed_kb);
            if kb_missing && sess.pushed {
                sess.pushed_kb = true;
            }
            sess.pushed = true;
            if let Some(p) = self.state.peers.get_mut(host) {
                if p.provisional {
                    info!(peer = %host, "listed in arrangement: peer is no longer provisional");
                }
                p.provisional = false;
                p.seen_self = true;
                if let Some(i) = a.locate(host).index() {
                    p.slot = a.slots[i].channel;
                }
            }
            if need_push
                && let Some(own) = self.own_channel()
                && let Some(c) = a.correction(
                    &self.host_id,
                    own,
                    self.own_keyboard(a),
                    !self.cfg.policy.allow_sharing,
                )
            {
                info!(
                    counter = c.counter,
                    "pushing corrected arrangement (§5.6.4)"
                );
                self.state.set_arrangement(&c);
                out.push(Action::PushSettings {
                    host: host.to_owned(),
                    arrangement: c,
                });
            }
            return out;
        }
        // Absent.
        let was_present = sess.present;
        let seen_before = self
            .state
            .peers
            .get(host)
            .is_some_and(|p| p.seen_self && !p.provisional);
        if was_present || (first && removal_offline && seen_before) {
            info!(peer = %host, "removed from the arrangement (§8.8)");
            self.removed_by = Some(host.to_owned());
            self.state.removed_by.insert(host.to_owned());
            out.extend(self.forget_peer(host));
        }
        out
    }
}

fn valid_peer_host_id(h: &str) -> bool {
    !h.is_empty() && h != REMOVED_HOST_ID && h.len() <= 255
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;
    use linflow_proto::message::Message;
    use linflow_proto::packets::PORT_SESSION;

    const DEV: DeviceIdentity = DeviceIdentity {
        devid: 0x0002_1234,
        serial: 0xDEAD_BEEF,
    };
    const PEER_IP: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 10);

    fn core() -> Core {
        let mut c = Core::new(Config::default(), State::default(), "hostL".into(), DEV);
        c.own_slot = Some(0);
        c
    }

    fn ann(host: &str, channel: u32, flag: u8, port: u16) -> Announce {
        Announce {
            device: DEV,
            channel,
            host_id: host.into(),
            flag,
            port,
        }
    }

    fn from(port: u16) -> SocketAddrV4 {
        SocketAddrV4::new(PEER_IP, port)
    }

    fn settings(body_key: &str) -> Arrangement {
        Arrangement::decode_body_bytes(&linflow_testvectors::bytes(&["ch8_lifecycle", body_key]))
            .unwrap()
    }

    #[test]
    fn silent_without_own_slot() {
        let mut c = core();
        c.own_slot = None;
        let p = DiscoveryPacket::Initiate(InitiateDiscovery {
            device: DEV,
            channel: 1,
            flag: 1,
        });
        assert!(
            c.on_discovery(from(50000), 59870, &p, Instant::now(), 0)
                .is_empty()
        );
        assert!(c.on_tick(Instant::now(), 0).is_empty());
    }

    #[test]
    fn unconfigured_answers_initiate_with_beacon_on_arrival_port() {
        let mut c = core();
        for port in [PORT_DISCOVERY_BROADCAST, PORT_DISCOVERY_UNICAST] {
            let p = DiscoveryPacket::Initiate(InitiateDiscovery {
                device: DEV,
                channel: 1,
                flag: 1,
            });
            let a = c.on_discovery(from(51000), port, &p, Instant::now(), 0);
            let expected = Beacon(ann("hostL", 0, 1, port)).to_bytes();
            assert_eq!(
                a,
                vec![Action::Udp {
                    to: SocketAddrV4::new(PEER_IP, port),
                    payload: expected
                }]
            );
        }
        // No unsolicited traffic while unconfigured.
        assert!(c.on_tick(Instant::now(), 0).is_empty());
    }

    #[test]
    fn ignores_own_channel_and_foreign_device() {
        let mut c = core();
        let own = DiscoveryPacket::Initiate(InitiateDiscovery {
            device: DEV,
            channel: 0,
            flag: 1,
        });
        assert!(
            c.on_discovery(from(1), 59870, &own, Instant::now(), 0)
                .is_empty()
        );
        let other = DiscoveryPacket::Initiate(InitiateDiscovery {
            device: DeviceIdentity {
                devid: 1,
                serial: 2,
            },
            channel: 1,
            flag: 1,
        });
        assert!(
            c.on_discovery(from(1), 59870, &other, Instant::now(), 0)
                .is_empty()
        );
        let bad_channel = DiscoveryPacket::Beacon(Beacon(ann("hostA", 3, 0, 59870)));
        assert!(
            c.on_discovery(from(1), 59870, &bad_channel, Instant::now(), 0)
                .is_empty()
        );
    }

    #[test]
    fn beacon_answered_with_ping_copying_flag() {
        let mut c = core();
        let b = DiscoveryPacket::Beacon(Beacon(ann("hostA", 1, 1, PORT_DISCOVERY_UNICAST)));
        let a = c.on_discovery(from(5), 59871, &b, Instant::now(), 0);
        assert_eq!(
            a,
            vec![Action::Udp {
                to: SocketAddrV4::new(PEER_IP, PORT_DISCOVERY_UNICAST),
                payload: Ping(ann("hostL", 0, 1, PORT_SESSION)).to_bytes()
            }]
        );
        // A Beacon alone never adds a peer and never dials.
        assert!(!c.configured());
    }

    #[test]
    fn add_flow_flag1_ping_then_dial_and_broadcast() {
        let mut c = core();
        let now = Instant::now();
        // flag-0 ping from unknown host: no add (strict trigger).
        let p0 = DiscoveryPacket::Ping(Ping(ann("hostA", 1, 0, PORT_SESSION)));
        assert!(c.on_discovery(from(5), 59870, &p0, now, 100).is_empty());
        assert!(!c.configured());
        // flag-1 ping: add, ping back, dial.
        let p1 = DiscoveryPacket::Ping(Ping(ann("hostA", 1, 1, PORT_SESSION)));
        let a = c.on_discovery(from(5), 59870, &p1, now, 100);
        assert!(a.contains(&Action::Persist));
        assert!(a.contains(&Action::Dial {
            host: "hostA".into(),
            addr: PEER_IP
        }));
        assert!(
            a.iter().any(
                |x| matches!(x, Action::Udp { to, .. } if to.port() == PORT_DISCOVERY_UNICAST)
            )
        );
        assert!(c.state.peers["hostA"].provisional);
        assert_eq!(c.state.peers["hostA"].slot, 1);
        // Now configured: periodic InitiateDiscovery (broadcast + unicast to the peer).
        let t = c.on_tick(now, 100);
        assert!(
            t.iter()
                .any(|x| matches!(x, Action::Broadcast { port: 59870, .. }))
        );
        assert!(t.iter().any(
            |x| matches!(x, Action::Udp { to, .. } if *to == SocketAddrV4::new(PEER_IP, 59871))
        ));
        // Not again before the period.
        assert!(c.on_tick(now + Duration::from_millis(100), 100).is_empty());
    }

    #[test]
    fn sec_8_5_incoming_only_from_known_peer_one_session() {
        let mut c = core();
        c.cfg.session.dial = false;
        let now = Instant::now();
        assert!(
            c.on_incoming("hostA", PEER_IP, now).is_err(),
            "unknown host refused"
        );
        // Added by a flag-1 Ping, but dial = false: no Dial action.
        let p1 = DiscoveryPacket::Ping(Ping(ann("hostA", 1, 1, PORT_SESSION)));
        let a = c.on_discovery(from(5), 59870, &p1, now, 100);
        assert!(!a.iter().any(|x| matches!(x, Action::Dial { .. })));
        assert!(c.on_incoming("hostA", PEER_IP, now).is_ok());
        assert!(
            c.on_incoming("hostA", PEER_IP, now).is_err(),
            "one session per peer"
        );
        c.on_session_down("hostA", now);
        assert!(c.on_incoming("hostA", PEER_IP, now).is_ok());
    }

    #[test]
    fn add_mode_broadcasts_flag1_while_unconfigured_and_accepts_unknown() {
        let mut c = core();
        let now = Instant::now();
        assert!(c.on_tick(now, 0).is_empty(), "unconfigured: silent");
        assert!(c.on_incoming("hostA", PEER_IP, now).is_err());
        c.start_add(now, 120);
        let t = c.on_tick(now, 0);
        let want = InitiateDiscovery {
            device: c.device,
            channel: c.own_channel().unwrap(),
            flag: 1,
        }
        .to_bytes();
        assert!(t.contains(&Action::Broadcast {
            port: PORT_DISCOVERY_BROADCAST,
            payload: want
        }));
        assert!(c.on_incoming("hostA", PEER_IP, now).is_ok());
        c.on_session_down("hostA", now);
        // A flag-1 Beacon answering us adds its sender and dials it.
        let b = DiscoveryPacket::Beacon(Beacon(ann("hostB", 1, 1, 59870)));
        let a = c.on_discovery(from(6), 59870, &b, now, 0);
        assert!(c.state.peers.contains_key("hostB"));
        assert!(
            a.iter()
                .any(|x| matches!(x, Action::Dial { host, .. } if host == "hostB"))
        );
        assert!(!c.adding(now), "found a computer: add mode ends");
        // Outside add mode a flag-1 Beacon adds nobody.
        let mut c2 = core();
        let b = DiscoveryPacket::Beacon(Beacon(ann("hostB", 1, 1, 59870)));
        c2.on_discovery(from(6), 59870, &b, now, 0);
        assert!(!c2.configured());
        // Add mode ends; hostB stays (now configured, normal broadcasting).
        assert!(!c.adding(now + Duration::from_secs(121)));
    }

    #[test]
    fn stop_add_goes_silent_and_refuses_unknown_again() {
        let mut c = core();
        let now = Instant::now();
        c.start_add(now, 120);
        assert!(!c.on_tick(now, 0).is_empty());
        assert!(c.stop_add(now));
        assert!(!c.adding(now));
        assert!(!c.stop_add(now), "already stopped");
        let later = now + Duration::from_secs(5);
        assert!(c.on_tick(later, 0).is_empty(), "unconfigured again: silent");
        assert!(c.on_incoming("hostA", PEER_IP, later).is_err());
        let b = DiscoveryPacket::Beacon(Beacon(ann("hostB", 1, 1, 59870)));
        c.on_discovery(from(6), 59870, &b, later, 0);
        assert!(!c.configured());
    }

    #[test]
    fn sec_8_5_lower_channel_dials_higher_never_does() {
        let mut c = core(); // we are slot 0
        let now = Instant::now();
        let p1 = DiscoveryPacket::Ping(Ping(ann("hostA", 1, 1, PORT_SESSION)));
        let a = c.on_discovery(from(5), 59870, &p1, now, 100);
        assert!(
            a.iter().any(|x| matches!(x, Action::Dial { .. })),
            "slot 0 < 1: we dial"
        );

        let mut c = core();
        c.own_slot = Some(2); // now we are above the peer on slot 1
        let a = c.on_discovery(from(5), 59870, &p1, now, 100);
        assert!(
            !a.iter().any(|x| matches!(x, Action::Dial { .. })),
            "2 > 1: we wait"
        );
        let b = DiscoveryPacket::Beacon(Beacon(ann("hostA", 1, 0, 59870)));
        let a = c.on_discovery(from(5), 59870, &b, now + Duration::from_secs(5), 100);
        assert!(!a.iter().any(|x| matches!(x, Action::Dial { .. })));
        let a = c.on_discovery(from(5), 59870, &b, now + Duration::from_secs(600), 100);
        assert!(
            !a.iter().any(|x| matches!(x, Action::Dial { .. })),
            "never, however long"
        );
        assert!(
            c.on_incoming("hostA", PEER_IP, now).is_ok(),
            "it dials us instead"
        );
    }

    #[test]
    fn any_ping_mode_and_own_host_rejected() {
        let mut c = core();
        c.cfg.discovery.add_trigger = AddTrigger::AnyPing;
        let p = DiscoveryPacket::Ping(Ping(ann("hostL", 1, 1, PORT_SESSION)));
        assert!(
            c.on_discovery(from(5), 59870, &p, Instant::now(), 0)
                .is_empty()
        );
        let p = DiscoveryPacket::Ping(Ping(ann("hostA", 1, 0, PORT_SESSION)));
        assert!(
            !c.on_discovery(from(5), 59870, &p, Instant::now(), 0)
                .is_empty()
        );
        assert!(c.configured());
    }

    fn added_and_connected() -> (Core, Instant) {
        let mut c = core();
        let now = Instant::now();
        let p1 = DiscoveryPacket::Ping(Ping(ann("hostA", 1, 1, PORT_SESSION)));
        c.on_discovery(from(5), 59870, &p1, now, 0);
        c.on_session_up("hostA", "hostA");
        c.on_device_connected("hostA");
        (c, now)
    }

    /// §8.8: removing either computer of a two-host group pushes the removal form to the other
    /// one, then closes and forgets it: UNCONFIGURED, and no re-add without an add round.
    #[test]
    fn sec_8_8_remove_computer_pushes_removal_form() {
        for target in ["hostA", "hostL"] {
            let (mut c, _) = added_and_connected();
            assert!(c.remove_computer(target).is_err()); // nothing received yet
            c.on_settings("hostA", &settings("present"));
            assert!(c.remove_computer("hostZ").is_err());
            let acts = c.remove_computer(target).unwrap();
            let push = acts
                .iter()
                .position(|x| matches!(x, Action::PushSettings { host, .. } if host == "hostA"))
                .unwrap();
            let close = acts
                .iter()
                .position(|x| matches!(x, Action::Close { host } if host == "hostA"))
                .unwrap();
            assert!(
                push < close,
                "the removal form goes out before the session closes"
            );
            let Action::PushSettings { arrangement, .. } = &acts[push] else {
                unreachable!()
            };
            assert_eq!(
                arrangement.encode_body_bytes(),
                linflow_testvectors::bytes(&["ch8_lifecycle", "removed"])
            );
            assert!(!c.configured());
            assert!(c.state.removed_by.contains("hostA"));
        }
    }

    #[test]
    fn set_enabled_flips_one_byte_and_pushes() {
        let (mut c, _) = added_and_connected();
        c.on_settings("hostA", &settings("present"));
        let before = c.state.arrangement().unwrap();
        let acts = c.set_enabled("hostA", false).unwrap();
        let Some(Action::PushSettings { arrangement, .. }) = acts
            .iter()
            .find(|x| matches!(x, Action::PushSettings { host, .. } if host == "hostA"))
        else {
            panic!("no push")
        };
        assert!(arrangement.is_disabled("hostA"));
        assert_eq!(arrangement.counter, before.counter + 1);
        let mut back = arrangement.clone();
        back.slots[1].enabled = 1;
        back.counter = before.counter;
        assert_eq!(back, before, "only the enabled byte and the counter change");
        assert!(c.set_enabled("hostA", false).is_err());
        assert!(c.set_enabled("hostZ", false).is_err());
        assert!(c.set_enabled("hostL", false).is_ok());
    }

    /// Offline: nothing to push to; forgotten locally (§8.7).
    #[test]
    fn remove_computer_offline_forgets_locally() {
        let (mut c, now) = added_and_connected();
        c.on_settings("hostA", &settings("present"));
        c.on_session_down("hostA", now);
        let acts = c.remove_computer("hostA").unwrap();
        assert!(
            !acts
                .iter()
                .any(|x| matches!(x, Action::PushSettings { .. }))
        );
        assert!(!c.configured());
        assert!(c.state.removed_by.contains("hostA"));
    }

    #[test]
    fn rearrange_pushes_to_peers() {
        let (mut c, _) = added_and_connected();
        let h = Layout::Horizontal;
        assert!(c.rearrange(h, &["hostL".into(), "hostA".into()]).is_err()); // nothing received yet
        let a = settings("present");
        c.on_settings("hostA", &a);
        let order: Vec<String> = a
            .slots
            .iter()
            .rev()
            .filter(|s| s.names_host())
            .map(|s| s.host_id.clone())
            .collect();
        let acts = c.rearrange(h, &order).unwrap();
        let pushed: Vec<&Arrangement> = acts
            .iter()
            .filter_map(|x| match x {
                Action::PushSettings { host, arrangement } if host == "hostA" => Some(arrangement),
                _ => None,
            })
            .collect();
        assert_eq!(pushed.len(), 1);
        let p = pushed[0];
        let got: Vec<&str> = p
            .slots
            .iter()
            .filter(|s| s.names_host())
            .map(|s| s.host_id.as_str())
            .collect();
        assert_eq!(got, order.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(c.state.arrangement().as_ref(), Some(p));
        // Same order again: refused, nothing to push.
        assert!(c.rearrange(h, &order).is_err());
        assert!(c.rearrange(h, &["hostZ".into()]).is_err());
        assert!(c.rearrange(Layout::Vertical, &order).is_ok());
        assert_eq!(c.state.arrangement().unwrap().layout, "vertical");
        let was = c.state.arrangement().unwrap().ctrl_required();
        let acts = c.set_ctrl_required(!was).unwrap();
        assert!(
            acts.iter()
                .any(|x| matches!(x, Action::PushSettings { .. }))
        );
        assert_eq!(c.state.arrangement().unwrap().ctrl_required(), !was);
        assert!(c.set_ctrl_required(!was).is_err());
        let was = c.state.arrangement().unwrap().keyboard_link();
        let acts = c.set_keyboard_link(!was).unwrap();
        assert!(
            acts.iter()
                .any(|x| matches!(x, Action::PushSettings { .. }))
        );
        assert_eq!(c.state.arrangement().unwrap().keyboard_link(), !was);
        assert!(c.set_keyboard_link(!was).is_err());
    }

    /// Spec §7.7.1: choosing a keyboard seen here pushes its identity, clears every host's
    /// keyboard_channel, then fills in ours; non-eligible and unknown keyboards are refused.
    #[test]
    fn sec_7_7_1_set_linked_keyboard() {
        use crate::keyboards::{SeenKeyboard, reference};
        let (mut c, _) = added_and_connected();
        let new = SeenKeyboard {
            devid: 0x0002_b999,
            serial: 0x1111_2222,
            name: "Test keys".into(),
            eligible: true,
            our_slot: Some(0),
        };
        let bad = SeenKeyboard {
            devid: 0x0001_b33d,
            serial: 7,
            name: "K480".into(),
            eligible: false,
            our_slot: Some(0),
        };
        c.on_settings("hostA", &settings("present"));
        c.state.keyboards = vec![new.clone(), bad.clone()];
        assert!(c.set_linked_keyboard("nope").is_err());
        assert!(c.set_linked_keyboard(&reference(bad.identity())).is_err());
        let acts = c.set_linked_keyboard(&reference(new.identity())).unwrap();
        assert!(
            acts.iter()
                .any(|x| matches!(x, Action::PushSettings { .. }))
        );
        let a = c.state.arrangement().unwrap();
        assert_eq!((a.keyboard_id, a.keyboard_serial), (new.devid, new.serial));
        for s in &a.slots {
            if s.host_id == c.host_id && a.keyboard_link() {
                assert_eq!(s.keyboard_channel, 0);
            } else {
                assert_eq!(s.keyboard_channel, u32::MAX);
            }
        }
        assert!(c.set_linked_keyboard(&reference(new.identity())).is_err());
    }

    /// Invalid host ids are refused, and a session whose peer is not
    /// the host we dialed is closed instead of being attributed to it.
    #[test]
    fn review_l6_host_id_checks() {
        let mut c = core();
        c.start_add(Instant::now(), 120);
        let now = Instant::now();
        assert!(c.on_incoming(REMOVED_HOST_ID, PEER_IP, now).is_err());
        assert!(c.on_incoming("", PEER_IP, now).is_err());

        let (mut c, _) = added_and_connected();
        assert_eq!(
            c.on_session_up("hostA", "hostZ"),
            vec![Action::Close {
                host: "hostA".into()
            }]
        );
    }

    /// A spoofed discovery source is only a hint. It is never persisted,
    /// the verified address is dialed first, and a failing hint does not delay the verified one.
    #[test]
    fn review_m1_spoofed_source_is_a_hint_not_state() {
        let (mut c, now) = added_and_connected();
        assert_eq!(
            c.state.peers["hostA"].last_ip.as_deref(),
            Some("192.0.2.10")
        );
        c.on_session_down("hostA", now + Duration::from_secs(600)); // long session: min backoff
        let spoof_ip = Ipv4Addr::new(192, 0, 2, 66);
        let spoof = SocketAddrV4::new(spoof_ip, 5);
        let b = DiscoveryPacket::Beacon(Beacon(ann("hostA", 1, 0, 59870)));
        let dial = |a: &[Action]| {
            a.iter().find_map(|x| match x {
                Action::Dial { addr, .. } => Some(*addr),
                _ => None,
            })
        };
        let s = |secs: u64| now + Duration::from_secs(600 + secs);

        let a = c.on_discovery(spoof, 59870, &b, s(10), 0);
        assert_eq!(dial(&a), Some(PEER_IP), "verified address first");
        assert!(
            !a.contains(&Action::Persist),
            "a discovery address is not persisted"
        );
        assert_eq!(
            c.state.peers["hostA"].last_ip.as_deref(),
            Some("192.0.2.10")
        );

        // The verified address fails: the hint is tried next (the peer may have moved).
        c.on_session_down("hostA", s(20));
        assert_eq!(
            dial(&c.on_discovery(spoof, 59870, &b, s(21), 0)),
            Some(spoof_ip)
        );
        // The hint fails too; it does not delay the verified address once its backoff is over.
        c.on_session_down("hostA", s(31));
        assert_eq!(
            dial(&c.on_discovery(spoof, 59870, &b, s(32), 0)),
            Some(PEER_IP)
        );

        // A session that actually comes up on the new address makes it the verified one.
        c.on_session_down("hostA", s(42));
        assert_eq!(
            dial(&c.on_discovery(spoof, 59870, &b, s(43), 0)),
            Some(spoof_ip)
        );
        assert_eq!(c.on_session_up("hostA", "hostA"), vec![Action::Persist]);
        assert_eq!(
            c.state.peers["hostA"].last_ip.as_deref(),
            Some("192.0.2.66")
        );
    }

    /// Discovery (replayable) never makes a peer present for crossing;
    /// only a live, device-connected session does (§6.4).
    #[test]
    fn review_m2_presence_needs_a_session() {
        let (mut c, now) = added_and_connected();
        assert!(c.peer_present("hostA"));
        c.on_session_down("hostA", now + Duration::from_secs(600));
        let b = DiscoveryPacket::Beacon(Beacon(ann("hostA", 1, 0, 59870)));
        c.on_discovery(from(5), 59870, &b, now + Duration::from_secs(601), 0);
        assert!(!c.peer_present("hostA"), "a fresh Beacon is not presence");
    }

    /// After a host removes us (§8.8), a lone flag-1 Ping from it does not
    /// re-add it; a new add round (flag-1 InitiateDiscovery from its slot) does.
    #[test]
    fn review_m4_removed_host_needs_a_new_add_round() {
        let (mut c, now) = added_and_connected();
        c.on_settings("hostA", &settings("present"));
        c.on_settings("hostA", &settings("removed"));
        assert!(!c.state.peers.contains_key("hostA"), "removed (§8.8)");
        assert!(c.state.removed_by.contains("hostA"));
        c.on_session_down("hostA", now);

        let ping = DiscoveryPacket::Ping(Ping(ann("hostA", 1, 1, PORT_SESSION)));
        let t = now + Duration::from_secs(5);
        c.on_discovery(from(5), 59870, &ping, t, 0);
        assert!(!c.state.peers.contains_key("hostA"), "stray Ping ignored");

        let init = DiscoveryPacket::Initiate(InitiateDiscovery {
            device: DEV,
            channel: 1,
            flag: 1,
        });
        c.on_discovery(from(5), 59870, &init, t, 0);
        // Too late: the round is older than the window.
        c.on_discovery(from(5), 59870, &ping, t + Duration::from_secs(61), 0);
        assert!(!c.state.peers.contains_key("hostA"));
        // A fresh round re-adds it, and the host is no longer marked as having removed us.
        let t2 = t + Duration::from_secs(70);
        c.on_discovery(from(5), 59870, &init, t2, 0);
        c.on_discovery(from(5), 59870, &ping, t2 + Duration::from_secs(1), 0);
        assert!(c.state.peers.contains_key("hostA"));
        assert!(!c.state.removed_by.contains("hostA"));
    }

    #[test]
    fn one_session_per_peer_and_backoff() {
        let (mut c, now) = added_and_connected();
        let b = DiscoveryPacket::Beacon(Beacon(ann("hostA", 1, 0, 59870)));
        let a = c.on_discovery(from(5), 59870, &b, now, 0);
        assert!(!a.iter().any(|x| matches!(x, Action::Dial { .. })));
        c.on_session_down("hostA", now + Duration::from_secs(1));
        let t1 = now + Duration::from_millis(1500);
        assert!(
            !c.on_discovery(from(5), 59870, &b, t1, 0)
                .iter()
                .any(|x| matches!(x, Action::Dial { .. }))
        );
        let t2 = now + Duration::from_millis(3100);
        assert!(
            c.on_discovery(from(5), 59870, &b, t2, 0)
                .iter()
                .any(|x| matches!(x, Action::Dial { .. }))
        );
        // Short session again → doubled backoff (4 s).
        c.on_session_down("hostA", t2 + Duration::from_secs(1));
        let t3 = t2 + Duration::from_millis(4500);
        assert!(
            !c.on_discovery(from(5), 59870, &b, t3, 0)
                .iter()
                .any(|x| matches!(x, Action::Dial { .. }))
        );
    }

    #[test]
    fn keyboard_slot_learned_pushes_once() {
        let (mut c, _) = added_and_connected();
        let mut present = settings("present");
        present.slots[0].keyboard_channel = u32::MAX;
        c.on_settings("hostA", &present);
        let kb = DeviceIdentity {
            devid: present.keyboard_id,
            serial: present.keyboard_serial,
        };
        let a = c.set_own_keyboard_slot(kb, 0);
        let pushed = a
            .iter()
            .find_map(|x| match x {
                Action::PushSettings { host, arrangement } => {
                    Some((host.clone(), arrangement.clone()))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(pushed.0, "hostA");
        assert_eq!(pushed.1.slots[0].keyboard_channel, 0);
        assert_eq!(pushed.1.slots[1], present.slots[1]);
        assert_eq!(c.state.own_keyboard.map(|k| k.slot), Some(0));
        // Same value again: nothing.
        assert!(c.set_own_keyboard_slot(kb, 0).is_empty());
        // A peer resets our keyboard slot (seen live): the same value is pushed again
        // the next time the keyboard is read here, without a new session.
        let mut reset = c.state.arrangement().unwrap();
        reset.slots[0].keyboard_channel = u32::MAX;
        c.state.set_arrangement(&reset);
        assert!(
            c.set_own_keyboard_slot(kb, 0)
                .iter()
                .any(|x| matches!(x, Action::PushSettings { .. }))
        );
        // A different keyboard in the arrangement: our old slot is not reported.
        let mut other = present.clone();
        other.keyboard_id ^= 1;
        assert_eq!(c.own_keyboard(&other), None);
        assert_eq!(c.own_keyboard(&present), Some(0));
    }

    #[test]
    fn keyboard_link_turned_on_mid_session_pushes_once_more() {
        let (mut c, _) = added_and_connected();
        let mut a = settings("present");
        let kb = DeviceIdentity {
            devid: a.keyboard_id,
            serial: a.keyboard_serial,
        };
        c.set_own_keyboard_slot(kb, 0);
        // Session's regular push happens with keyboard link off: our keyboard slot is not sent.
        a.keyboard_link = 0;
        a.slots[0].keyboard_channel = u32::MAX;
        a.copy_paste = 1;
        assert!(
            c.on_settings("hostA", &a)
                .iter()
                .any(|x| matches!(x, Action::PushSettings { .. }))
        );
        // Keyboard link switched on, our entry still UNSET: one more push, with our slot.
        a.keyboard_link = 1;
        a.copy_paste = 0;
        a.counter += 2;
        let pushed = c
            .on_settings("hostA", &a)
            .into_iter()
            .find_map(|x| match x {
                Action::PushSettings { arrangement, .. } => Some(arrangement),
                _ => None,
            })
            .unwrap();
        assert_eq!(pushed.slots[0].keyboard_channel, 0);
        // Peer still sends UNSET: no further pushes (no fight).
        a.counter += 2;
        assert!(
            !c.on_settings("hostA", &a)
                .iter()
                .any(|x| matches!(x, Action::PushSettings { .. }))
        );
    }

    #[test]
    fn presence_then_push_then_removal() {
        let (mut c, _) = added_and_connected();
        let mut present = settings("present");
        // Peer recorded a wrong channel for us: we push a correction once.
        present.slots[0].channel = 2;
        let a = c.on_settings("hostA", &present);
        let pushed = a.iter().find_map(|x| match x {
            Action::PushSettings { arrangement, .. } => Some(arrangement.clone()),
            _ => None,
        });
        let pushed = pushed.unwrap();
        assert_eq!(pushed.slots[0].channel, 0);
        assert_eq!(pushed.counter, present.counter + 1);
        assert!(!c.state.peers["hostA"].provisional);
        assert!(c.state.peers["hostA"].seen_self);
        // Second arrangement in the same session: no second push.
        let a = c.on_settings("hostA", &present);
        assert!(!a.iter().any(|x| matches!(x, Action::PushSettings { .. })));
        // Removed form: peer forgotten, session closed, unconfigured.
        let a = c.on_settings("hostA", &settings("removed"));
        assert!(a.contains(&Action::Close {
            host: "hostA".into()
        }));
        assert!(!c.configured());
        assert!(c.on_tick(Instant::now(), 0).is_empty());
    }

    #[test]
    fn absent_in_first_settings_is_not_removal() {
        let (mut c, _) = added_and_connected();
        let a = c.on_settings("hostA", &settings("removed"));
        assert!(!a.iter().any(|x| matches!(x, Action::Close { .. })));
        assert!(c.configured());
    }

    #[test]
    fn provisional_peer_is_never_dropped() {
        let (mut c, now) = added_and_connected();
        for unix in [200, 400, 100_000] {
            assert!(
                c.on_tick(now, unix)
                    .iter()
                    .all(|a| !matches!(a, Action::Close { .. }))
            );
        }
        assert!(c.configured());
    }

    #[test]
    fn own_slot_change_persists_and_rearms_push() {
        let mut c = core();
        c.own_slot = None;
        c.state.own_slot = Some(1);
        assert!(c.set_own_slot_from_device(0).contains(&Action::Persist));
        assert_eq!(c.state.own_slot, Some(0));
        assert!(c.set_own_slot_from_device(0).is_empty());
    }
}
