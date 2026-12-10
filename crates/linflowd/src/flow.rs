// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Flow control decisions (spec ch. 6): pure and synchronous.

use std::time::{Duration, Instant};

use linflow_proto::arrangement::Arrangement;
use linflow_proto::packets::{Edge, InitiateFlow};
use tracing::{debug, info};

use crate::config::{FlowConfig, PolicyConfig};

#[derive(Debug, Clone, PartialEq)]
pub enum FlowAction {
    /// Answer an InitiateFlow: `SetCurrentHost{host: own}` in DeviceData with OUR channel (§6.5.1).
    ReplySetCurrentHost { host: String },
    /// Tell the peer where we exit (§6.5.2 step 3).
    SendInitiateFlow {
        host: String,
        edge: Edge,
        position: f32,
    },
    /// HID++ 0x1814 switch of the mouse, then the linked keyboard (§6.5.2 step 4, §6.9).
    Switch {
        channel: u8,
        keyboard_channel: Option<u8>,
    },
    /// Place the cursor on our `edge` at `position` (§6.7).
    Place { edge: Edge, position: f32 },
}

/// Who holds the shared device (§6.5.0), tracked from local events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    Unknown,
    Us,
    Peer(String),
}

#[derive(Debug)]
pub struct Flow {
    cfg: FlowConfig,
    policy: PolicyConfig,
    pub holder: Holder,
    last_attempt: Option<Instant>,
    last_flow_out: Option<Instant>,
    last_place: Option<Instant>,
}

/// Inputs for an edge decision.
pub struct EdgeCtx<'a> {
    pub arrangement: Option<&'a Arrangement>,
    pub own_host: &'a str,
    /// `None` if the modifier state cannot be read (fail closed when Ctrl is required).
    pub ctrl_held: Option<bool>,
    pub present: &'a dyn Fn(&str) -> bool,
    pub nb_hosts: Option<u8>,
}

fn within(t: Option<Instant>, now: Instant, ms: u64) -> bool {
    t.is_some_and(|t| now.duration_since(t) < Duration::from_millis(ms))
}

impl Flow {
    pub fn new(cfg: FlowConfig, policy: PolicyConfig) -> Self {
        Self {
            cfg,
            policy,
            holder: Holder::Unknown,
            last_attempt: None,
            last_flow_out: None,
            last_place: None,
        }
    }

    /// Input from the shared device arrived on our receiver, or a HID++ read succeeded.
    pub fn on_local_device_activity(&mut self) {
        if self.holder != Holder::Us {
            debug!("we hold the device");
        }
        self.holder = Holder::Us;
    }

    /// New settings, applied live.
    pub fn set_config(&mut self, cfg: FlowConfig, policy: PolicyConfig) {
        self.cfg = cfg;
        self.policy = policy;
    }

    /// The receiver reported our link to the device down (§7.8): it went to another host.
    pub fn on_device_left(&mut self) {
        if self.holder == Holder::Us {
            debug!("the device left (receiver link down)");
            self.holder = Holder::Unknown;
        }
    }

    pub fn holding(&self) -> bool {
        self.holder == Holder::Us
    }

    /// Inbound InitiateFlow from `host` (§6.3, §6.5.1, §6.7).
    pub fn on_initiate_flow(
        &mut self,
        host: &str,
        pkt: &InitiateFlow,
        own_slot: Option<u8>,
        now: Instant,
    ) -> Vec<FlowAction> {
        if own_slot.is_none() {
            // The reply's wrapper channel is load-bearing; never guess it (§6.5.1, §7.5.1).
            return vec![];
        }
        self.holder = Holder::Peer(host.to_owned());
        let mut out = vec![FlowAction::ReplySetCurrentHost {
            host: host.to_owned(),
        }];
        if within(self.last_flow_out, now, self.cfg.cooldown_ms) {
            debug!("InitiateFlow right after our flow-out: answered, not placing (§6.8)");
            return out;
        }
        if within(self.last_place, now, self.cfg.placement_suppress_ms) {
            return out; // repeat of the same crossing (§6.7 step 3)
        }
        if let (Some(edge), Some(position)) = (Edge::from_code(pkt.edge), pkt.placement()) {
            self.last_place = Some(now);
            out.push(FlowAction::Place {
                edge: edge.complement(),
                position,
            });
        }
        out
    }

    /// The pointer pressed against our outer `edge` at `position` (0..1 along it) (§6.5.2, §6.8).
    pub fn on_edge_hit(
        &mut self,
        edge: Edge,
        position: f32,
        ctx: &EdgeCtx<'_>,
        now: Instant,
    ) -> Vec<FlowAction> {
        if !self.policy.flow_out {
            return vec![];
        }
        if !self.holding() {
            return vec![]; // §6.5.0: only while we hold the shared device
        }
        if within(self.last_flow_out, now, self.cfg.cooldown_ms)
            || within(self.last_attempt, now, self.cfg.debounce_ms)
        {
            return vec![];
        }
        let Some(a) = ctx.arrangement else {
            return vec![];
        };
        // Local policy (maintainer decision, live finding 2026-12-09; `enabled` is §5.6.1
        // [OPEN]): no flow to or from a disabled computer, this one included.
        if a.is_disabled(ctx.own_host) {
            debug!("this computer is disabled in the arrangement; not crossing");
            return vec![];
        }
        let Some(peer) = a.peer_behind(ctx.own_host, edge) else {
            return vec![];
        };
        if !peer.enabled() {
            debug!(peer = %peer.host_id, "peer behind edge is disabled; not crossing");
            return vec![];
        }
        if a.ctrl_required() && ctx.ctrl_held != Some(true) {
            return vec![];
        }
        self.last_attempt = Some(now);
        if !(ctx.present)(&peer.host_id) {
            debug!(peer = %peer.host_id, "peer behind edge not connected; not crossing (§6.4)");
            return vec![];
        }
        let Ok(channel) = u8::try_from(peer.channel) else {
            return vec![];
        };
        if ctx.nb_hosts.is_some_and(|n| channel >= n) {
            return vec![];
        }
        let keyboard_channel = (a.keyboard_link() && self.policy.keyboard_follow).then(|| {
            peer.keyboard_channel()
                .and_then(|k| u8::try_from(k).ok())
                .unwrap_or(channel)
        });
        info!(peer = %peer.host_id, ?edge, position, channel, "flow out");
        self.last_flow_out = Some(now);
        self.holder = Holder::Peer(peer.host_id.clone());
        vec![
            FlowAction::SendInitiateFlow {
                host: peer.host_id.clone(),
                edge,
                position: position.clamp(0.0, 1.0),
            },
            FlowAction::Switch {
                channel,
                keyboard_channel,
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use linflow_proto::message::Message;

    fn arrangement() -> Arrangement {
        Arrangement::from_bytes(&linflow_testvectors::bytes(&[
            "ch5_session_packets",
            "settings_packet",
        ]))
        .unwrap()
    }

    fn flow() -> Flow {
        Flow::new(FlowConfig::default(), PolicyConfig::default())
    }

    fn ctx<'a>(a: &'a Arrangement, present: &'a dyn Fn(&str) -> bool) -> EdgeCtx<'a> {
        EdgeCtx {
            arrangement: Some(a),
            own_host: "hostB",
            ctrl_held: Some(false),
            present,
            nb_hosts: Some(3),
        }
    }

    #[test]
    fn flow_in_reply_and_single_placement() {
        let mut f = flow();
        let now = Instant::now();
        let pkt = InitiateFlow::new(Edge::Left, 0.3);
        let a = f.on_initiate_flow("hostA", &pkt, Some(0), now);
        assert_eq!(
            a,
            vec![
                FlowAction::ReplySetCurrentHost {
                    host: "hostA".into()
                },
                FlowAction::Place {
                    edge: Edge::Right,
                    position: 0.3
                }
            ]
        );
        // Repeat within 1.5 s: answered, not placed.
        let a = f.on_initiate_flow("hostA", &pkt, Some(0), now + Duration::from_millis(800));
        assert_eq!(a.len(), 1);
        // Unknown own slot: no answer at all.
        assert!(f.on_initiate_flow("hostA", &pkt, None, now).is_empty());
        // Non-finite position: answered, no placement.
        let mut g = flow();
        let bad = InitiateFlow {
            edge: 0,
            position: f32::NAN,
        };
        assert_eq!(g.on_initiate_flow("hostA", &bad, Some(0), now).len(), 1);
    }

    /// No flow out to a disabled peer, nor from this computer while it is disabled.
    #[test]
    fn disabled_computers_are_not_crossed_to_or_from() {
        let present = |_: &str| true;
        let now = Instant::now();
        for host in ["hostA", "hostB"] {
            let mut a = arrangement();
            let i = a.locate(host).index().unwrap();
            a.slots[i].enabled = 0;
            let mut f = flow();
            f.on_local_device_activity();
            assert!(
                f.on_edge_hit(Edge::Right, 0.5, &ctx(&a, &present), now)
                    .is_empty(),
                "{host} disabled"
            );
            a.slots[i].enabled = 1;
            assert!(
                !f.on_edge_hit(Edge::Right, 0.5, &ctx(&a, &present), now)
                    .is_empty()
            );
        }
    }

    #[test]
    fn flow_out_right_edge_switches_mouse_and_keyboard() {
        let a = arrangement();
        let mut f = flow();
        let present = |_: &str| true;
        let now = Instant::now();
        // Not holding: nothing.
        assert!(
            f.on_edge_hit(Edge::Right, 0.5, &ctx(&a, &present), now)
                .is_empty()
        );
        f.on_local_device_activity();
        // No peer on the left.
        assert!(
            f.on_edge_hit(Edge::Left, 0.5, &ctx(&a, &present), now)
                .is_empty()
        );
        let out = f.on_edge_hit(Edge::Right, 0.5, &ctx(&a, &present), now);
        assert_eq!(
            out,
            vec![
                FlowAction::SendInitiateFlow {
                    host: "hostA".into(),
                    edge: Edge::Right,
                    position: 0.5
                },
                FlowAction::Switch {
                    channel: 1,
                    keyboard_channel: Some(1)
                }
            ]
        );
        assert_eq!(f.holder, Holder::Peer("hostA".into()));
        // Cooldown.
        f.on_local_device_activity();
        assert!(
            f.on_edge_hit(
                Edge::Right,
                0.5,
                &ctx(&a, &present),
                now + Duration::from_secs(2)
            )
            .is_empty()
        );
        assert!(
            !f.on_edge_hit(
                Edge::Right,
                0.5,
                &ctx(&a, &present),
                now + Duration::from_secs(3)
            )
            .is_empty()
        );
    }

    #[test]
    fn gates() {
        let mut a = arrangement();
        let present = |_: &str| true;
        let absent = |_: &str| false;
        let now = Instant::now();
        let mut f = flow();
        f.on_local_device_activity();
        assert!(
            f.on_edge_hit(Edge::Right, 0.5, &ctx(&a, &absent), now)
                .is_empty()
        );
        // Ctrl required, not held / unreadable → no crossing.
        a.ctrl_key = 1;
        let mut f = flow();
        f.on_local_device_activity();
        assert!(
            f.on_edge_hit(Edge::Right, 0.5, &ctx(&a, &present), now)
                .is_empty()
        );
        let mut c = ctx(&a, &present);
        c.ctrl_held = None;
        let mut f = flow();
        f.on_local_device_activity();
        assert!(f.on_edge_hit(Edge::Right, 0.5, &c, now).is_empty());
        c.ctrl_held = Some(true);
        assert!(
            !f.on_edge_hit(Edge::Right, 0.5, &c, now + Duration::from_secs(2))
                .is_empty()
        );
        // Keyboard link off → mouse only.
        a.ctrl_key = 0;
        a.keyboard_link = 0;
        let mut f = flow();
        f.on_local_device_activity();
        let out = f.on_edge_hit(Edge::Right, 0.5, &ctx(&a, &present), now);
        assert!(out.contains(&FlowAction::Switch {
            channel: 1,
            keyboard_channel: None
        }));
    }
}
