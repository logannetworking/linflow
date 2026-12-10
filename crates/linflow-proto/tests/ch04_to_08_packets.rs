// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! spec ch. 4–8: discovery, session packets, flow control, arrangement, lifecycle vectors.

use linflow_proto::arrangement::{Arrangement, Layout, Located, REMOVED_HOST_ID};
use linflow_proto::device_key::{DeviceIdentifier, DeviceIdentity, DeviceKey};
use linflow_proto::message::Message;
use linflow_proto::packets::*;
use linflow_proto::session::{
    self, DeviceInner, GlobalInner, SessionPacket, decode_payload, wrap_device_data_with,
    wrap_global_data,
};
use linflow_testvectors as tv;

const DEV: DeviceIdentity = DeviceIdentity {
    devid: 0x0002_1234,
    serial: 0xDEAD_BEEF,
};

fn device_key() -> DeviceKey {
    let id = DeviceIdentifier::new(tv::array(&["device_key", "identifier"]));
    DeviceKey::derive(DEV, &id)
}

fn round_trip<M: Message + PartialEq + std::fmt::Debug>(m: &M, bytes: &[u8]) {
    assert_eq!(m.to_bytes(), bytes, "encode {}", M::TYPE_NAME);
    assert_eq!(&M::from_bytes(bytes).unwrap(), m, "decode {}", M::TYPE_NAME);
}

// ---------------------------------------------------------------- ch. 4

#[test]
fn sec_4_7_discovery_vectors() {
    let initiate = InitiateDiscovery {
        device: DEV,
        channel: 0,
        flag: 1,
    };
    round_trip(&initiate, &tv::bytes(&["ch4_discovery", "initiate"]));
    round_trip(
        &Beacon(Announce {
            device: DEV,
            channel: 1,
            host_id: "hostB".into(),
            flag: 1,
            port: PORT_DISCOVERY_BROADCAST,
        }),
        &tv::bytes(&["ch4_discovery", "beacon"]),
    );
    round_trip(
        &Ping(Announce {
            device: DEV,
            channel: 0,
            host_id: "hostA".into(),
            flag: 1,
            port: PORT_SESSION,
        }),
        &tv::bytes(&["ch4_discovery", "ping"]),
    );

    let key = device_key();
    let frame = tv::bytes(&["ch4_discovery", "initiate_frame"]);
    assert_eq!(
        frame.len() as u64,
        tv::uint(&["ch4_discovery", "initiate_frame_len"])
    );
    let iv: [u8; 12] = std::array::from_fn(|i| i as u8);
    assert_eq!(
        session::seal_device_frame_with(&key, &iv, &[0xaa], &initiate.to_bytes()),
        frame
    );
    let payload = session::open_device_frame(&key, &frame).unwrap();
    assert_eq!(
        DiscoveryPacket::decode(&payload).unwrap(),
        DiscoveryPacket::Initiate(initiate)
    );
}

#[test]
fn sec_4_5_unknown_discovery_type_ignored() {
    let mut w = linflow_proto::encoding::Writer::new();
    linflow_proto::message::write_envelope(&mut w, "FuturePacket", 9, &[1, 2]);
    assert!(matches!(
        DiscoveryPacket::decode(w.as_bytes()).unwrap(),
        DiscoveryPacket::Unknown { .. }
    ));
}

// ---------------------------------------------------------------- ch. 5

#[test]
fn sec_5_9_heartbeat_forms() {
    round_trip(
        &Heartbeat::Client {
            host_id: "hostB".into(),
            t0: 0x0000_019A_2B3C_4D5E,
            t1: 0,
        },
        &tv::bytes(&["ch5_session_packets", "heartbeat_client_form"]),
    );
    round_trip(
        &Heartbeat::Native {
            t0: 0x0000_019A_2B3C_4D5E,
            t1: 0,
        },
        &tv::bytes(&["ch5_session_packets", "heartbeat_native_form"]),
    );
    // Other body lengths are dropped.
    let mut w = linflow_proto::encoding::Writer::new();
    linflow_proto::message::write_envelope(&mut w, "HeartbeatPacket", 1, &[0x03, b'x', 0, 0]);
    assert!(Heartbeat::from_bytes(w.as_bytes()).is_err());
}

fn cdc() -> ClientDeviceConnect {
    ClientDeviceConnect(DeviceConnect {
        device: DEV,
        channel: 0,
        host_id: "hostB".into(),
    })
}

#[test]
fn sec_5_9_device_data_vectors() {
    round_trip(
        &cdc(),
        &tv::bytes(&["ch5_session_packets", "client_device_connect"]),
    );
    let key = device_key();
    let iv: [u8; 12] = std::array::from_fn(|i| i as u8);
    let inner = session::seal_device_frame_with(&key, &iv, &[0xaa], &cdc().to_bytes());
    assert_eq!(
        inner,
        tv::bytes(&["ch5_session_packets", "cdc_inner_frame"])
    );
    let dd = wrap_device_data_with(&cdc(), &key, 0, &iv, &[0xaa]);
    assert_eq!(
        dd,
        tv::bytes(&["ch5_session_packets", "device_data(cdc, ch0)"])
    );

    match decode_payload(&dd, &key).unwrap() {
        SessionPacket::Device {
            channel,
            device,
            inner: DeviceInner::ClientDeviceConnect(c),
        } => {
            assert_eq!(channel, 0);
            assert_eq!(device, DEV);
            assert_eq!(c, cdc());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn sec_5_3_2_buffer_slack_and_chunks() {
    let key = device_key();
    let iv = [3u8; 12];
    let inner = session::seal_device_frame_with(&key, &iv, &[1], &cdc().to_bytes());
    // Real peers write length > write_offset with leftover bytes.
    let mut w = linflow_proto::encoding::Writer::new();
    w.u32(DEV.devid).u32(DEV.serial).u32(1).size_t(1).size_t(1);
    w.u8(2)
        .length(inner.len() + 5)
        .size_t(0)
        .length(inner.len())
        .string("DefaultAllocator")
        .bytes(&inner)
        .bytes(&[0xee; 5]);
    let mut env = linflow_proto::encoding::Writer::new();
    linflow_proto::message::write_envelope(&mut env, "DeviceDataPacket", 1, w.as_bytes());
    assert!(matches!(
        decode_payload(env.as_bytes(), &key).unwrap(),
        SessionPacket::Device {
            channel: 1,
            inner: DeviceInner::ClientDeviceConnect(_),
            ..
        }
    ));
    // chunk_count != 1 → dropped, not an error.
    let mut dd = DeviceData::new(DEV, 1, inner);
    dd.chunk_count = 2;
    assert_eq!(
        decode_payload(&dd.to_bytes(), &key).unwrap(),
        SessionPacket::DroppedChunked
    );
}

fn settings() -> Arrangement {
    Arrangement::from_bytes(&tv::bytes(&["ch5_session_packets", "settings_packet"])).unwrap()
}

#[test]
fn sec_5_9_settings_vector() {
    let a = settings();
    let body = tv::bytes(&["ch5_session_packets", "settings_body"]);
    assert_eq!(
        body.len() as u64,
        tv::uint(&["ch5_session_packets", "settings_body_len"])
    );
    assert_eq!(a.encode_body_bytes(), body);
    assert_eq!(
        a.to_bytes(),
        tv::bytes(&["ch5_session_packets", "settings_packet"])
    );
    assert_eq!(a.channel, 1);
    assert_eq!(a.counter, 7);
    assert_eq!(a.layout, "horizontal");
    assert!(a.keyboard_link());
    assert_eq!(a.keyboard_id, 0x0002_5678);
    assert_eq!(a.slots[0].host_id, "hostB");
    assert_eq!(a.slots[1].keyboard_channel(), Some(1));
    assert!(!a.slots[2].names_host());
    assert_eq!(a.slots[2].channel, 2);
}

#[test]
fn sec_5_6_geometry() {
    let mut a = settings();
    // hostB at 0, hostA at 1, horizontal: hostB crosses its right edge to reach hostA.
    assert_eq!(a.edge_to("hostB", "hostA"), Some(Edge::Right));
    assert_eq!(a.edge_to("hostA", "hostB"), Some(Edge::Left));
    assert_eq!(
        a.peer_behind("hostB", Edge::Right).unwrap().host_id,
        "hostA"
    );
    assert!(a.peer_behind("hostB", Edge::Left).is_none());
    a.layout = "vertical".into();
    assert_eq!(a.edge_to("hostB", "hostA"), Some(Edge::Bottom));
    assert_eq!(a.peer_behind("hostA", Edge::Top).unwrap().host_id, "hostB");
    a.layout = "left-top".into();
    assert_eq!(a.edge_to("hostB", "hostA"), None);
    for e in Edge::ALL {
        assert!(a.peer_behind("hostB", e).is_none());
    }
    // Not in the arrangement → no edges.
    a.layout = "horizontal".into();
    assert!(a.peer_behind("hostZ", Edge::Right).is_none());
}

#[test]
fn sec_5_6_1a_locate_by_host_id_only() {
    let mut a = settings();
    assert_eq!(a.locate("hostA"), Located::At(1));
    assert_eq!(a.locate(""), Located::Absent);
    assert_eq!(a.locate(REMOVED_HOST_ID), Located::Absent);
    a.slots[2].host_id = "hostA".into();
    assert_eq!(a.locate("hostA"), Located::Conflict(1));
}

#[test]
fn sec_5_6_4_correction() {
    let a = settings();
    // Our channel already correct, sharing already off → nothing to push.
    assert_eq!(a.correction("hostB", 0, None, true), None);
    // Wrong channel recorded for us → corrected, counter + 1, header unchanged.
    let mut wrong = a.clone();
    wrong.slots[0].channel = 2;
    wrong.copy_paste = 1;
    let c = wrong.correction("hostB", 0, None, true).unwrap();
    assert_eq!(c.slots[0].channel, 0);
    assert_eq!(c.copy_paste, 0);
    assert_eq!(c.counter, 8);
    assert_eq!(c.channel, wrong.channel);
    assert_eq!(c.slots[1], wrong.slots[1]);
    // Never claim a channel another named entry holds.
    assert_eq!(a.correction("hostB", 1, None, true), None);
    // No entry → no push.
    assert_eq!(a.correction("hostZ", 0, None, true), None);
    // Counter wraps.
    let mut w = wrong.clone();
    w.counter = u32::MAX;
    assert_eq!(w.correction("hostB", 0, None, true).unwrap().counter, 0);
    // Own keyboard slot (local policy): fills only our entry's keyboard_channel.
    let mut unset = a.clone();
    unset.slots[0].keyboard_channel = u32::MAX;
    let c = unset.correction("hostB", 0, Some(0), true).unwrap();
    assert_eq!(c.slots[0].keyboard_channel, 0);
    assert_eq!(c.slots[1], unset.slots[1]);
    assert_eq!(c.counter, unset.counter + 1);
}

#[test]
fn sec_5_9_global_data_setowner() {
    let so = SetOwner {
        host_a: "hostA".into(),
        flag_a: 1,
        host_b: "hostA".into(),
        flag_b: 1,
    };
    round_trip(
        &so,
        &tv::bytes(&["ch6_flow_control", "SetOwner(hostA,1,hostA,1)"]),
    );
    let gd = wrap_global_data(&so, "hostA");
    assert_eq!(
        gd,
        tv::bytes(&["ch5_session_packets", "global_data(setowner)"])
    );
    assert_eq!(
        decode_payload(&gd, &device_key()).unwrap(),
        SessionPacket::Global {
            host_id: "hostA".into(),
            inner: GlobalInner::SetOwner(so)
        }
    );
}

// ---------------------------------------------------------------- ch. 6

#[test]
fn sec_6_3_initiate_flow_vectors() {
    round_trip(
        &InitiateFlow::new(Edge::Right, 0.25),
        &tv::bytes(&["ch6_flow_control", "InitiateFlow(edge=1 right, frac=0.25)"]),
    );
    round_trip(
        &InitiateFlow::new(Edge::Left, 0.5),
        &tv::bytes(&["ch6_flow_control", "InitiateFlow(edge=0 left, frac=0.5)"]),
    );
    assert_eq!(
        0.25f32.to_be_bytes().to_vec(),
        tv::bytes(&["ch6_flow_control", "f32 0.25"])
    );
    round_trip(
        &SetCurrentHost { host: 0 },
        &tv::bytes(&["ch6_flow_control", "SetCurrentHost(host=0)"]),
    );
}

#[test]
fn sec_6_3_placement_clamped() {
    assert_eq!(
        InitiateFlow {
            edge: 0,
            position: 1.5
        }
        .placement(),
        Some(1.0)
    );
    assert_eq!(
        InitiateFlow {
            edge: 0,
            position: -2.0
        }
        .placement(),
        Some(0.0)
    );
    assert_eq!(
        InitiateFlow {
            edge: 0,
            position: f32::NAN
        }
        .placement(),
        None
    );
    assert_eq!(Edge::Left.complement(), Edge::Right);
    assert_eq!(Edge::Top.complement(), Edge::Bottom);
    assert_eq!(Edge::from_code(7), None);
}

// ---------------------------------------------------------------- ch. 8

#[test]
fn sec_8_8_presence_and_removal_vectors() {
    let present =
        Arrangement::decode_body_bytes(&tv::bytes(&["ch8_lifecycle", "present"])).unwrap();
    let removed =
        Arrangement::decode_body_bytes(&tv::bytes(&["ch8_lifecycle", "removed"])).unwrap();
    assert!(present.contains("hostL"));
    assert!(!removed.contains("hostL"));
    assert!(!removed.contains("hostA"));
    assert_eq!(removed.slots[0].host_id, REMOVED_HOST_ID);
    assert_eq!(removed.slots[0].channel, 0);
    assert_eq!(removed.counter, 8);
    assert_eq!(
        present.encode_body_bytes(),
        tv::bytes(&["ch8_lifecycle", "present"])
    );
    assert_eq!(
        removed.encode_body_bytes(),
        tv::bytes(&["ch8_lifecycle", "removed"])
    );
}

/// §5.6.4: any peer may reorder. Local policy: reordering
/// moves whole slot records, keeps empty slots in place and bumps the counter.
#[test]
fn sec_5_6_2_rearranged() {
    let a = settings(); // horizontal [hostB, hostA, empty]
    let r = a
        .rearranged(Layout::Horizontal, &["hostA", "hostB"])
        .unwrap();
    assert_eq!(r.slots[0].host_id, "hostA");
    assert_eq!(r.slots[0], a.slots[1]);
    assert_eq!(r.slots[1], a.slots[0]);
    assert_eq!(r.slots[2], a.slots[2]);
    assert_eq!(r.counter, a.counter.wrapping_add(1));
    assert_eq!(
        (r.device, r.channel, &r.layout),
        (a.device, a.channel, &a.layout)
    );
    assert_eq!(r.edge_to("hostB", "hostA"), Some(Edge::Left));
    // Same layout and order: nothing to push.
    assert_eq!(a.rearranged(Layout::Horizontal, &["hostB", "hostA"]), None);
    // Same order, stacked: hostB above hostA.
    let v = a.rearranged(Layout::Vertical, &["hostB", "hostA"]).unwrap();
    assert_eq!(v.layout, "vertical");
    assert_eq!(v.slots, a.slots);
    assert_eq!(v.edge_to("hostB", "hostA"), Some(Edge::Bottom));
    // Never send a layout without known geometry (§5.6.2 [OPEN]).
    assert_eq!(a.rearranged(Layout::Other, &["hostA", "hostB"]), None);
    // Not exactly the named hosts.
    let h = Layout::Horizontal;
    assert_eq!(a.rearranged(h, &["hostA"]), None);
    assert_eq!(a.rearranged(h, &["hostA", "hostA"]), None);
    assert_eq!(a.rearranged(h, &["hostA", "hostZ"]), None);
    assert_eq!(a.rearranged(h, &["hostA", "hostB", ""]), None);
}

/// §5.6.1 [CONFIRMED]: `ctrl_key` is a 0/1 flag. Local policy: the push changes only it and
/// the counter (§5.6.4).
#[test]
fn sec_5_6_1_with_ctrl_required() {
    let a = settings();
    let on = a.with_ctrl_required(!a.ctrl_required()).unwrap();
    assert_eq!(on.ctrl_required(), !a.ctrl_required());
    assert!(on.ctrl_key <= 1);
    assert_eq!(on.counter, a.counter.wrapping_add(1));
    let mut back = on.clone();
    back.ctrl_key = a.ctrl_key;
    back.counter = a.counter;
    assert_eq!(back, a);
    assert_eq!(a.with_ctrl_required(a.ctrl_required()), None);
}

/// §8.8 [CONFIRMED]: the two-host removal form, byte-exact against the spec vector.
#[test]
fn sec_8_8_removal_form_matches_vector() {
    let present =
        Arrangement::decode_body_bytes(&tv::bytes(&["ch8_lifecycle", "present"])).unwrap();
    assert_eq!(present.named_hosts(), vec!["hostL", "hostA"]);
    let removed = present.removal_form().unwrap();
    assert_eq!(
        removed.encode_body_bytes(),
        tv::bytes(&["ch8_lifecycle", "removed"])
    );
    // Not defined for anything but exactly two named hosts (§8.8 [OPEN]).
    assert!(removed.removal_form().is_none());
}

/// §8.8 [CONFIRMED: live interop]: the header-reset removal variant changes only the header
/// fields named there.
#[test]
fn sec_8_8_removal_header_reset_variant() {
    let present =
        Arrangement::decode_body_bytes(&tv::bytes(&["ch8_lifecycle", "present"])).unwrap();
    let plain = present.removal_form().unwrap();
    let reset = plain.clone().with_removal_header_reset();
    assert_eq!(reset.keyboard_link, 0);
    assert_eq!(
        (reset.keyboard_id, reset.keyboard_serial),
        (0xFFFF_FFFF, 0xFFFF_FFFF)
    );
    assert_eq!((reset.copy_paste, reset.drag_drop), (1, 1));
    assert_eq!(reset.slots, plain.slots);
    assert_eq!(reset.counter, plain.counter);
    assert!(!reset.contains("hostL") && !reset.contains("hostA"));
}
