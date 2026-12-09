// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! spec ch. 1: SizeT, String, Buffer, Serializable envelope.

use linflow_proto::device_key::DeviceIdentity;
use linflow_proto::encoding::{ENDIANNESS_BIG, Reader, Writer, encode_size_t};
use linflow_proto::error::DecodeError;
use linflow_proto::message::{Envelope, Message};
use linflow_proto::packets::{Announce, Ping};
use linflow_testvectors as tv;

#[test]
fn sec_1_1_size_t_vectors() {
    for (value, _) in tv::value(&["size_t"]).as_object().unwrap() {
        let v: u64 = value.parse().unwrap();
        let bytes = tv::bytes(&["size_t", value]);
        assert_eq!(encode_size_t(v), bytes, "encode {v}");
        let mut r = Reader::new(&bytes);
        assert_eq!(r.size_t().unwrap(), v, "decode {v}");
        assert!(r.is_empty());
    }
}

#[test]
fn sec_1_1_size_t_round_trip_all_widths() {
    for n in 1..=8u32 {
        for v in [
            (1u64 << (7 * (n - 1))).saturating_sub(0),
            (1u64 << (7 * n)) - 1,
        ] {
            let enc = encode_size_t(v);
            let mut r = Reader::new(&enc);
            assert_eq!(r.size_t().unwrap(), v);
            assert!(r.is_empty());
        }
    }
}

#[test]
fn sec_1_1_nine_byte_form_accepted() {
    let bytes = [0x00, 0, 0, 0, 0, 0, 0, 0x01, 0x00];
    assert_eq!(Reader::new(&bytes).size_t().unwrap(), 256);
}

#[test]
fn sec_1_1_length_past_end_rejected() {
    // String claiming 5 bytes with only 2 available.
    let bytes = [0x0b, b'a', b'b'];
    assert_eq!(
        Reader::new(&bytes).string(),
        Err(DecodeError::LengthOverrun)
    );
}

#[test]
fn sec_1_2_invalid_utf8_rejected() {
    let bytes = [0x05, 0xff, 0xfe];
    assert_eq!(Reader::new(&bytes).string(), Err(DecodeError::InvalidUtf8));
}

#[test]
fn sec_1_4_buffer_vector() {
    let bytes = tv::bytes(&["ch5_session_packets", "buffer(01 02 03)"]);
    let mut w = Writer::new();
    w.buffer(ENDIANNESS_BIG, &[1, 2, 3]);
    assert_eq!(w.as_bytes(), bytes.as_slice());
    let mut r = Reader::new(&bytes);
    let b = r.buffer().unwrap();
    assert_eq!(b.data, &[1, 2, 3]);
    assert_eq!(b.endianness, ENDIANNESS_BIG);
    assert!(r.is_empty());
}

#[test]
fn sec_1_4_buffer_slack_ignored_and_bad_offsets_rejected() {
    let mk = |len: u64, read: u64, write: u64, data: &[u8]| {
        let mut w = Writer::new();
        w.u8(2)
            .size_t(len)
            .size_t(read)
            .size_t(write)
            .string("X")
            .bytes(data);
        w.into_bytes()
    };
    // write_offset < length: slack ignored.
    let b = mk(4, 0, 2, &[9, 8, 7, 6]);
    assert_eq!(Reader::new(&b).buffer().unwrap().data, &[9, 8]);
    // nonzero read_offset rejected.
    let b = mk(2, 1, 2, &[9, 8]);
    assert!(Reader::new(&b).buffer().is_err());
    // write_offset > length rejected.
    let b = mk(2, 0, 3, &[9, 8]);
    assert!(Reader::new(&b).buffer().is_err());
    // length past end rejected.
    let b = mk(5, 0, 5, &[9, 8]);
    assert!(Reader::new(&b).buffer().is_err());
}

#[test]
fn sec_1_5_serializable_ping_vector() {
    let (key, _) = tv::value(&["serializable"])
        .as_object()
        .unwrap()
        .iter()
        .next()
        .unwrap();
    let bytes = tv::bytes(&["serializable", key]);
    let ping = Ping(Announce {
        device: DeviceIdentity {
            devid: 0x0002_1234,
            serial: 0xDEAD_BEEF,
        },
        channel: 1,
        host_id: "testhost".into(),
        flag: 0,
        port: 59869,
    });
    assert_eq!(ping.to_bytes(), bytes);
    assert_eq!(Ping::from_bytes(&bytes).unwrap(), ping);
}

#[test]
fn sec_1_5_envelope_rules() {
    let good = tv::bytes(&["ch4_discovery", "ping"]);
    // bad magic
    let mut bad = good.clone();
    bad[0] = b'X';
    assert_eq!(Envelope::parse(&bad), Err(DecodeError::BadMagic));
    // trailing bytes
    let mut long = good.clone();
    long.push(0);
    assert!(Envelope::parse(&long).is_err());
    // truncated body
    assert!(Envelope::parse(&good[..good.len() - 1]).is_err());
    // type name > 64 bytes
    let mut w = Writer::new();
    w.bytes(b"FARS")
        .string(&"x".repeat(65))
        .u16(1)
        .byte_vector(&[]);
    assert_eq!(
        Envelope::parse(w.as_bytes()),
        Err(DecodeError::TypeNameTooLong)
    );
    // known type, body that does not parse exactly → dropped
    let env = Envelope::parse(&good).unwrap();
    let mut w = Writer::new();
    let mut body = env.body.to_vec();
    body.push(0);
    w.bytes(b"FARS")
        .string(env.type_name)
        .u16(env.version)
        .byte_vector(&body);
    assert!(Ping::from_bytes(w.as_bytes()).is_err());
}
