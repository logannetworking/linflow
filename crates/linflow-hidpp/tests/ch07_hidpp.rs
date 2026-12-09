// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! spec ch. 7: HID++ requests, response parsing, and the 0x0021 fn 2 prohibition.

use linflow_hidpp::call::{
    Call, FEATURE_CHANGE_HOST, FEATURE_CRYPTO_IDENTIFIER, FEATURE_FIRMWARE_INFO,
    FEATURE_HOSTS_INFO, FEATURE_ROOT, build_request, check_allowed,
};
use linflow_hidpp::device::{Device, FirmwareInfo, HidppError, NameWrite, ShorterName};
use linflow_hidpp::transport::MockTransport;
use linflow_testvectors as tv;

/// spec §7.0. This test must never be removed or weakened.
#[test]
fn sec_7_0_crypto_identifier_fn2_and_above_forbidden() {
    for function in 2..=15u8 {
        assert!(
            check_allowed(FEATURE_CRYPTO_IDENTIFIER, function).is_err(),
            "0x0021 fn {function} must be rejected"
        );
    }
    assert!(check_allowed(FEATURE_CRYPTO_IDENTIFIER, 0).is_ok());
    assert!(check_allowed(FEATURE_CRYPTO_IDENTIFIER, 1).is_ok());
}

/// No `Call` variant can produce a 0x0021 request other than fn 0/1, and every request the
/// crate can build passes the allow-list.
#[test]
fn sec_7_0_every_call_variant_is_allowed_and_never_fn2() {
    let calls = [
        Call::RootGetFeature { feature: 0x0021 },
        Call::RootPing,
        Call::FirmwareInfo,
        Call::DeviceNameCount,
        Call::DeviceNameChunk { offset: 0 },
        Call::DeviceType,
        Call::CryptoIdentifierRead { second_half: false },
        Call::CryptoIdentifierRead { second_half: true },
        Call::ChangeHostGetInfo,
        Call::ChangeHostSetCurrent { host_index: 1 },
        Call::HostsGetFeatureInfos,
        Call::HostsGetHostInfo { host_index: 0 },
        Call::HostsGetFriendlyName {
            host_index: 0,
            offset: 0,
        },
        Call::HostsSetFriendlyName {
            host_index: 0,
            offset: 0,
            chunk: b"x".to_vec(),
        },
        Call::HostsGetOsVersion { host_index: 0 },
        Call::HostsSetOsVersion { record: [0; 7] },
    ];
    for c in calls {
        let (feature, function, _) = c.parts();
        assert!(check_allowed(feature, function).is_ok(), "{c:?}");
        if feature == FEATURE_CRYPTO_IDENTIFIER {
            assert!(function < 2);
        }
        let req = build_request(&c, 1, 6).unwrap();
        // Function nibble in byte 3.
        assert_eq!(req[3] >> 4, function);
    }
}

/// Exhaustive: nothing outside the documented table is allowed.
#[test]
fn sec_7_8_allow_list_exact() {
    let allowed: &[(u16, &[u8])] = &[
        (FEATURE_ROOT, &[0, 1]),
        (FEATURE_FIRMWARE_INFO, &[0]),
        (0x0005, &[0, 1, 2]),
        (FEATURE_CRYPTO_IDENTIFIER, &[0, 1]),
        (FEATURE_CHANGE_HOST, &[0, 1]),
        (FEATURE_HOSTS_INFO, &[0, 1, 3, 4, 7, 8]),
    ];
    for feature in [
        0x0000u16, 0x0001, 0x0003, 0x0005, 0x0021, 0x1814, 0x1815, 0x2201, 0xFFFF,
    ] {
        for function in 0..=15u8 {
            let expect = allowed
                .iter()
                .any(|(f, fns)| *f == feature && fns.contains(&function));
            assert_eq!(
                check_allowed(feature, function).is_ok(),
                expect,
                "{feature:#06x} fn {function}"
            );
        }
    }
}

fn hex(path: &[&str]) -> Vec<u8> {
    tv::bytes(path)
}

#[test]
fn sec_7_vectors_requests() {
    let p = |k: &str| hex(&["ch7_hidpp", k]);
    assert_eq!(
        build_request(&Call::RootGetFeature { feature: 0x0021 }, 1, 0).unwrap(),
        p("root_getFeature_0x0021")
    );
    let c = |k: &str| hex(&["ch7_hidpp", "crypto_id", k]);
    assert_eq!(
        build_request(&Call::CryptoIdentifierRead { second_half: false }, 1, 6).unwrap(),
        c("fn0_req")
    );
    assert_eq!(
        build_request(&Call::CryptoIdentifierRead { second_half: true }, 1, 6).unwrap(),
        c("fn1_req")
    );
    assert_eq!(
        build_request(&Call::ChangeHostGetInfo, 1, 0x0a).unwrap(),
        p("1814_getHostInfo")
    );
    assert_eq!(
        build_request(&Call::ChangeHostSetCurrent { host_index: 1 }, 1, 0x0a).unwrap(),
        p("1814_setCurrentHost_1")
    );
    assert_eq!(
        build_request(&Call::HostsGetFeatureInfos, 1, 0x0b).unwrap(),
        p("1815_getFeatureInfos")
    );
    assert_eq!(
        build_request(&Call::HostsGetHostInfo { host_index: 0 }, 1, 0x0b).unwrap(),
        p("1815_getHostInfo_slot0")
    );
    assert_eq!(
        build_request(
            &Call::HostsGetFriendlyName {
                host_index: 0,
                offset: 0
            },
            1,
            0x0b
        )
        .unwrap(),
        p("1815_getHostName_slot0_off0")
    );
    assert_eq!(
        build_request(&Call::HostsGetOsVersion { host_index: 0 }, 1, 0x0b).unwrap(),
        p("1815_getHostOSVersion_slot0")
    );
    let name = b"hostA-linux-workstation";
    let chunks = tv::value(&["ch7_hidpp", "1815_setHostName_chunks"])
        .as_array()
        .unwrap();
    for (i, chunk) in name.chunks(14).enumerate() {
        let req = build_request(
            &Call::HostsSetFriendlyName {
                host_index: 0,
                offset: (i * 14) as u8,
                chunk: chunk.to_vec(),
            },
            1,
            0x0b,
        )
        .unwrap();
        assert_eq!(req, tv::decode_hex(chunks[i].as_str().unwrap()));
    }
    assert_eq!(
        build_request(
            &Call::HostsSetOsVersion {
                record: [0, 3, 6, 0, 12, 0, 3]
            },
            1,
            0x0b
        )
        .unwrap(),
        p("1815_setHostOSVersion_linux_6_12_3")
    );
}

#[test]
fn sec_7_3_firmware_vector() {
    let payload = hex(&["ch7_hidpp", "firmware", "fw_fn0_payload"]);
    let fw = FirmwareInfo::parse(&payload).unwrap();
    assert_eq!(
        u64::from(fw.unit_id),
        tv::uint(&["ch7_hidpp", "firmware", "unit_id"])
    );
    assert_eq!(
        u64::from(fw.transport),
        tv::uint(&["ch7_hidpp", "firmware", "transport"])
    );
    assert_eq!(
        u64::from(fw.wpid()),
        tv::uint(&["ch7_hidpp", "firmware", "model0"])
    );
    let devid = (u32::from(fw.transport) << 16) | u32::from(fw.wpid());
    assert_eq!(
        u64::from(devid),
        tv::uint(&["ch7_hidpp", "firmware", "devid"])
    );
    assert_eq!(
        u64::from(fw.unit_id),
        tv::uint(&["ch7_hidpp", "firmware", "serial"])
    );
}

/// Simulated device: feature table 0x0003→3, 0x0021→6, 0x1814→0x0a, answers the vectors.
fn sim(req: &[u8]) -> Vec<Vec<u8>> {
    let mut reply = vec![0u8; 20];
    reply[0] = 0x11;
    reply[1] = req[1];
    reply[2] = req[2];
    reply[3] = req[3];
    let set = |r: &mut Vec<u8>, data: &[u8]| r[4..4 + data.len()].copy_from_slice(data);
    let fv = |k: &[&str]| tv::bytes(k);
    match (req[2], req[3] >> 4) {
        (0, 0) => {
            let idx = match u16::from_be_bytes([req[4], req[5]]) {
                0x0003 => 3,
                0x0021 => 6,
                0x1814 => 0x0a,
                _ => 0,
            };
            set(&mut reply, &[idx, 0, 0]);
        }
        (0, 1) => set(&mut reply, &[4, 2, 0]),
        (3, 0) => set(
            &mut reply,
            &fv(&["ch7_hidpp", "firmware", "fw_fn0_payload"]),
        ),
        (6, 0) => set(&mut reply, &fv(&["ch7_hidpp", "crypto_id", "fn0_payload"])),
        (6, 1) => set(&mut reply, &fv(&["ch7_hidpp", "crypto_id", "fn1_payload"])),
        (0x0a, 0) => set(&mut reply, &[3, 0, 0]),
        (0x0a, 1) => return vec![], // switch: no reply
        _ => {
            return vec![vec![
                0x11, req[1], 0xff, req[2], req[3], 0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ]];
        }
    }
    // A notification first, to check it is skipped.
    vec![vec![0x10, req[1], 0x41, 0x00, 0, 0, 0], reply]
}

fn sim_device() -> Device<MockTransport> {
    Device::new(
        MockTransport {
            responder: Some(sim),
            ..Default::default()
        },
        1,
    )
}

#[test]
fn sec_7_4_identifier_read_via_mock() {
    let mut d = sim_device();
    let id = d.crypto_identifier().unwrap();
    assert_eq!(
        id.to_vec(),
        tv::bytes(&["ch7_hidpp", "crypto_id", "identifier"])
    );
    let fw = d.firmware_info().unwrap();
    assert_eq!(fw.unit_id, 0xDEAD_BEEF);
    let hi = d.host_info().unwrap();
    assert_eq!((hi.nb_hosts, hi.current_host), (3, 0));
    // Every request written went through the allow-list: no 0x0021 fn >= 2 on the wire.
    for w in d.mock_written() {
        if w[2] == 6 {
            assert!(w[3] >> 4 < 2);
        }
    }
}

#[test]
fn sec_7_5_2_switch_is_single_write() {
    let mut d = sim_device();
    d.prepare_switch().unwrap();
    let before = d.mock_written().len();
    d.set_current_host(1).unwrap();
    let w = &d.mock_written();
    assert_eq!(w.len(), before + 1);
    assert_eq!(
        w.last().unwrap(),
        &hex(&["ch7_hidpp", "1814_setCurrentHost_1"])
    );
}

/// A device whose table (stale or wrong) gives 0x1814 the same index as 0x0021.
fn sim_colliding(req: &[u8]) -> Vec<Vec<u8>> {
    if req[2] == 0 && req[3] >> 4 == 0 && u16::from_be_bytes([req[4], req[5]]) == 0x1814 {
        let mut reply = vec![0u8; 20];
        reply[..4].copy_from_slice(&[0x11, req[1], req[2], req[3]]);
        reply[4] = 6; // 0x0021's index in `sim`
        return vec![reply];
    }
    sim(req)
}

/// Review 2026-12-08 L2: an allowed call never goes out on the index cached for 0x0021.
#[test]
fn sec_7_0_no_call_lands_on_the_0x0021_index() {
    let mut d = Device::new(
        MockTransport {
            responder: Some(sim_colliding),
            ..Default::default()
        },
        1,
    );
    d.crypto_identifier().unwrap();
    d.prepare_switch().unwrap();
    let before = d.mock_written().len();
    assert!(matches!(
        d.set_current_host(1),
        Err(HidppError::Forbidden(_))
    ));
    assert_eq!(d.mock_written().len(), before, "nothing written");
    for w in d.mock_written() {
        if w[2] == 6 {
            assert!(w[3] >> 4 < 2, "only 0x0021 fn 0/1 on its index");
        }
    }
}

/// Live 2026-12-09: a 0x1815 retry cleared the feature cache and the next crossing failed.
/// A switch after the cache was cleared looks the index up, then writes.
#[test]
fn sec_7_5_2_switch_after_cache_cleared_still_switches() {
    let mut d = sim_device();
    d.prepare_switch().unwrap();
    d.clear_feature_cache();
    let before = d.mock_written().len();
    d.set_current_host(1).unwrap();
    let w = d.mock_written();
    assert_eq!(w.len(), before + 2, "one lookup, one switch");
    assert_eq!(
        w.last().unwrap(),
        &hex(&["ch7_hidpp", "1814_setCurrentHost_1"])
    );
}

#[test]
fn timeout_when_device_silent() {
    let mut d = Device::new(MockTransport::default(), 1);
    assert!(matches!(d.ping(), Err(HidppError::Timeout)));
}

/// Simulated keyboard: 0x0005 at index 4 ("MX Keys S", type 0), 0x1815 at 0x0b with three
/// slots: receiver (5), Bluetooth (4), empty.
fn sim_keyboard(req: &[u8]) -> Vec<Vec<u8>> {
    let mut reply = vec![0u8; 20];
    reply[..4].copy_from_slice(&req[..4]);
    reply[0] = 0x11;
    let name = b"MX Keys S";
    match (req[2], req[3] >> 4) {
        (0, 0) => {
            reply[4] = match u16::from_be_bytes([req[4], req[5]]) {
                0x0005 => 4,
                0x1815 => 0x0b,
                _ => 0,
            }
        }
        (4, 0) => reply[4] = 9,
        (4, 1) => {
            let off = usize::from(req[4]);
            let rest = &name[off.min(name.len())..];
            reply[4..4 + rest.len().min(16)].copy_from_slice(&rest[..rest.len().min(16)]);
        }
        (4, 2) => reply[4] = 0,
        (0x0b, 0) => reply[4..8].copy_from_slice(&[0x13, 0x08, 3, 0]),
        (0x0b, 1) => {
            let h = req[4];
            let (st, bus) = match h {
                0 => (1, 5),
                1 => (1, 4),
                _ => (0, 0),
            };
            reply[4..10].copy_from_slice(&[h, st, bus, st, 0, 0x18]);
        }
        _ => return vec![],
    }
    vec![reply]
}

/// Spec §7.7.1 client guidance: kind and name from 0x0005, bus types from 0x1815 fn 1.
#[test]
fn sec_7_7_1_keyboard_kind_name_and_buses() {
    let mut d = Device::new(
        MockTransport {
            responder: Some(sim_keyboard),
            ..Default::default()
        },
        2,
    );
    assert_eq!(d.device_kind().unwrap(), 0);
    assert_eq!(d.device_name().unwrap(), "MX Keys S");
    assert_eq!(
        d.host_buses().unwrap(),
        vec![(true, 5), (true, 4), (false, 0)]
    );
}

#[test]
fn unsupported_feature_reported() {
    let mut d = sim_device();
    assert!(!d.has_feature(0x1815).unwrap());
}

/// Simulated device with 0x1815 at index 0x0b (as in the §7.6.3 vector), current host 0, and
/// an empty OS record for slot 0.
fn sim_hosts(req: &[u8]) -> Vec<Vec<u8>> {
    let mut reply = vec![0u8; 20];
    reply[..4].copy_from_slice(&req[..4]);
    reply[0] = 0x11;
    match (req[2], req[3] >> 4) {
        (0, 0) if u16::from_be_bytes([req[4], req[5]]) == 0x1815 => reply[4] = 0x0b,
        (0x0b, 0) => reply[4..8].copy_from_slice(&[0x03, 3, 0, 0]), // caps, nb, -, current=0
        (0x0b, 7) => reply[4] = req[4],                             // host_index, rest 0
        (0x0b, 8) => {}
        _ => return vec![],
    }
    vec![reply]
}

#[test]
fn sec_7_6_3_os_record_written_once_matching_vector() {
    let mut d = Device::new(
        MockTransport {
            responder: Some(sim_hosts),
            ..Default::default()
        },
        1,
    );
    let os = linflow_hidpp::HostOs::linux_from_release("6.12.3-arch1-1");
    assert!(d.set_host_os(os).unwrap());
    assert_eq!(
        d.mock_written().last().unwrap(),
        &hex(&["ch7_hidpp", "1815_setHostOSVersion_linux_6_12_3"])
    );
    // Release parsing edge cases.
    let o = linflow_hidpp::HostOs::linux_from_release("7.3.7-2-cachyos");
    assert_eq!((o.major, o.minor, o.patch), (7, 3, 7));
    let o = linflow_hidpp::HostOs::linux_from_release("6.1");
    assert_eq!((o.major, o.minor, o.patch), (6, 1, 0));
}

/// Simulated 3-slot device for reading every slot's label (§7.6.1–§7.6.3): slot 0 holds the
/// §7.6.3 vector's OS record and a synthetic name, slot 1 a name and an unreadable OS record,
/// slot 2 is unpaired and empty.
fn sim_slots(req: &[u8]) -> Vec<Vec<u8>> {
    let mut reply = vec![0u8; 20];
    reply[..4].copy_from_slice(&req[..4]);
    reply[0] = 0x11;
    let slot = req[4];
    let name: &[u8] = match slot {
        0 => b"hostA",
        1 => b"hostB",
        _ => b"",
    };
    match (req[2], req[3] >> 4) {
        (0, 0) if u16::from_be_bytes([req[4], req[5]]) == 0x1815 => reply[4] = 0x0b,
        // §7.6.1 [CONFIRMED] layout: caps, reserved, nb_hosts, current_host.
        (0x0b, 0) => reply[4..8].copy_from_slice(&[0x03, 0x08, 3, 0]),
        (0x0b, 1) => {
            let status = u8::from(slot < 2);
            reply[4..10].copy_from_slice(&[slot, status, 0, 0, name.len() as u8, 32]);
        }
        (0x0b, 3) => {
            reply[4] = slot;
            reply[5] = req[5];
            let off = usize::from(req[5]);
            let chunk = name.get(off..).unwrap_or(&[]);
            let n = chunk.len().min(14);
            reply[6..6 + n].copy_from_slice(&chunk[..n]);
        }
        (0x0b, 7) if slot == 0 => {
            // The fn 7 reply is the inverse of the fn 8 request (§7.6.3 [INFERRED]).
            let v = hex(&["ch7_hidpp", "1815_setHostOSVersion_linux_6_12_3"]);
            reply[4..11].copy_from_slice(&v[4..11]);
        }
        (0x0b, 7) => return vec![], // unreadable: no reply
        _ => return vec![],
    }
    vec![reply]
}

#[test]
fn sec_7_6_read_every_slot_label() {
    let mut d = Device::new(
        MockTransport {
            responder: Some(sim_slots),
            ..Default::default()
        },
        1,
    );
    let slots = d.host_slots().unwrap();
    assert_eq!(slots.len(), 3);
    assert_eq!(slots[0].name, "hostA");
    assert!(slots[0].paired);
    let os = slots[0].os.unwrap();
    assert_eq!(
        (os.os_type, os.major, os.minor, os.patch),
        (linflow_hidpp::HostOs::LINUX, 6, 12, 3)
    );
    assert_eq!(slots[1].name, "hostB");
    assert_eq!(slots[1].os, None);
    assert!(!slots[2].paired);
    assert_eq!(slots[2].name, "");
    // Read-only: nothing but 0x1815 fn 0/1/3/7 and root lookups went out.
    for w in d.mock_written() {
        let f = w[3] >> 4;
        assert!(
            w[2] == 0 || (w[2] == 0x0b && matches!(f, 0 | 1 | 3 | 7)),
            "{w:02x?}"
        );
    }
}

#[test]
fn sec_7_6_3_os_record_rejects_other_slot_or_short() {
    let r = [1u8, 6, 15, 0, 2, 0, 0];
    assert!(linflow_hidpp::HostOs::from_record(&r, 0).is_none());
    assert!(linflow_hidpp::HostOs::from_record(&r[..6], 1).is_none());
    let os = linflow_hidpp::HostOs::from_record(&r, 1).unwrap();
    assert_eq!((os.os_type, os.major, os.minor, os.patch), (6, 15, 2, 0));
}

// A stateful fake slot for the shorter-name tests (§7.6.2 [OPEN]). Every fn 4 request carries
// 14 chunk bytes (report padding included) and the fake stores all of them. `KEEP_LEN` models a
// device that never shrinks `name_len`; otherwise `name_len` ends at the written chunk.
thread_local! {
    static STORED: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static KEEP_LEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn sim_name(req: &[u8]) -> Vec<Vec<u8>> {
    let mut reply = vec![0u8; 20];
    reply[..4].copy_from_slice(&req[..4]);
    reply[0] = 0x11;
    let off = usize::from(req[5]);
    match (req[2], req[3] >> 4) {
        (0, 0) if u16::from_be_bytes([req[4], req[5]]) == 0x1815 => reply[4] = 0x0b,
        (0x0b, 0) => reply[4..8].copy_from_slice(&[0x03, 0x08, 3, 0]),
        (0x0b, 1) => {
            let len = STORED.with(|s| s.borrow().len()) as u8;
            reply[4..10].copy_from_slice(&[0, 1, 0, 0, len, 24]);
        }
        (0x0b, 3) => STORED.with(|s| {
            reply[4] = req[4];
            reply[5] = req[5];
            let s = s.borrow();
            let chunk = s.get(off..).unwrap_or(&[]);
            let k = chunk.len().min(14);
            reply[6..6 + k].copy_from_slice(&chunk[..k]);
        }),
        (0x0b, 4) => STORED.with(|s| {
            let mut s = s.borrow_mut();
            let old_len = s.len();
            let mut bytes = s.clone();
            bytes.resize(bytes.len().max(off + 14), 0);
            bytes[off..off + 14].copy_from_slice(&req[6..20]);
            let len = if KEEP_LEN.with(|k| k.get()) {
                old_len.max(off + 14).min(24)
            } else {
                // Ends where the written bytes end (first NUL in this chunk, else the chunk).
                off + req[6..20].iter().position(|b| *b == 0).unwrap_or(14)
            };
            bytes.truncate(len);
            *s = bytes;
        }),
        _ => return vec![],
    }
    vec![reply]
}

fn name_device(stored: &str, keep_len: bool) -> Device<MockTransport> {
    STORED.with(|s| *s.borrow_mut() = stored.as_bytes().to_vec());
    KEEP_LEN.with(|k| k.set(keep_len));
    Device::new(
        MockTransport {
            responder: Some(sim_name),
            ..Default::default()
        },
        1,
    )
}

#[test]
fn sec_7_6_2_shorter_name_skipped_by_default() {
    let mut d = name_device("synthetic-long-name", false);
    assert_eq!(
        d.set_host_name("hostA", ShorterName::Skip).unwrap(),
        NameWrite::SkippedShorter
    );
    assert!(d.mock_written().iter().all(|w| w[3] >> 4 != 4));
    assert_eq!(
        d.set_host_name("synthetic-long-name", ShorterName::Write)
            .unwrap(),
        NameWrite::Unchanged
    );
}

#[test]
fn sec_7_6_2_shorter_name_plain_write_verified() {
    let mut d = name_device("synthetic-long-name", false);
    assert_eq!(
        d.set_host_name("hostA", ShorterName::Write).unwrap(),
        NameWrite::Written
    );
    assert_eq!(d.host_name(0).unwrap().0, "hostA");
}

#[test]
fn sec_7_6_2_shorter_name_nul_padded_when_length_kept() {
    let mut d = name_device("synthetic-long-name", true);
    let out = d.set_host_name("hostA", ShorterName::Write).unwrap();
    let NameWrite::WrittenPadded {
        plain_read_back,
        padded_read_back,
    } = out
    else {
        panic!("{out:?}");
    };
    // The plain write's report padding NULs out bytes 5..14; the old tail ("-name") survives after that; padding fills to 24 here.
    assert_eq!(plain_read_back, format!("hostA{}-name", "\\x00".repeat(9)));
    assert_eq!(padded_read_back, format!("hostA{}", "\\x00".repeat(19)));
    assert_eq!(d.host_name(0).unwrap().0, "hostA");
}

/// A reply whose echoed slot differs from the request is not taken as the answer (§7.6.2:
/// fn 1/fn 3 replies echo host_index; local policy against late replies).
#[test]
fn sec_7_6_2_reply_echo_checked() {
    fn wrong_slot(req: &[u8]) -> Vec<Vec<u8>> {
        let mut r = sim_slots(req);
        if let Some(rep) = r.first_mut() {
            if rep[2] == 0x0b && matches!(rep[3] >> 4, 1 | 3) {
                rep[4] = rep[4].wrapping_add(1);
            }
        }
        r
    }
    let mut d = Device::new(
        MockTransport {
            responder: Some(wrong_slot),
            ..Default::default()
        },
        1,
    );
    assert!(matches!(d.host_name(0), Err(HidppError::WrongEcho)));
    assert!(matches!(d.host_slots(), Err(HidppError::WrongEcho)));
}

/// §7.8 device arrival [INFERRED: public HID++ docs]: `10 idx 41 proto flags`, bit 6 of flags
/// set = link not established. Synthetic reports.
#[test]
fn sec_7_8_connection_notification() {
    use linflow_hidpp::watch::{Connection, parse_connection};
    let up = [0x10, 0x02, 0x41, 0x10, 0x00, 0x34, 0xb0];
    let down = [0x10, 0x02, 0x41, 0x10, 0x40, 0x34, 0xb0];
    assert_eq!(
        parse_connection(&up),
        Some(Connection {
            device_index: 2,
            linked: true
        })
    );
    assert_eq!(parse_connection(&down).map(|c| c.linked), Some(false));
    // Not a connection notification: other sub id, long report, short buffer.
    assert_eq!(
        parse_connection(&[0x10, 0x02, 0x40, 0x10, 0x00, 0, 0]),
        None
    );
    assert_eq!(
        parse_connection(&[0x11, 0x02, 0x41, 0x10, 0x00, 0, 0]),
        None
    );
    assert_eq!(parse_connection(&up[..5]), None);
}
