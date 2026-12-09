// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! spec ch. 2: device key, frames, AEAD, session KDF.

use linflow_proto::device_key::{DeviceIdentifier, DeviceIdentity, DeviceKey, KeyId};
use linflow_proto::error::FrameError;
use linflow_proto::frame::{self, FrameKey, SessionHeader, StreamDecoder};
use linflow_proto::kdf;
use linflow_proto::secret::Secret32;
use linflow_proto::session;
use linflow_testvectors as tv;

pub fn vector_identity() -> DeviceIdentity {
    DeviceIdentity::from_firmware(
        tv::uint(&["device_key", "transport"]) as u16,
        tv::uint(&["device_key", "wpid"]) as u16,
        tv::uint(&["device_key", "unit_id"]) as u32,
    )
}

pub fn vector_device_key() -> DeviceKey {
    let id = DeviceIdentifier::new(tv::array(&["device_key", "identifier"]));
    DeviceKey::derive(vector_identity(), &id)
}

#[test]
fn sec_2_1_device_key_vector() {
    let identity = vector_identity();
    assert_eq!(identity.devid, tv::uint(&["device_key", "devid"]) as u32);
    assert_eq!(identity.key_name(), tv::str(&["device_key", "key_name"]));
    let id = DeviceIdentifier::new(tv::array(&["device_key", "identifier"]));
    let pre = DeviceKey::debug_preimage_for_tests(identity, &id);
    assert_eq!(
        pre.as_slice(),
        tv::bytes(&["device_key", "secret_preimage"])
    );
    let key = DeviceKey::derive(identity, &id);
    assert_eq!(key.key_id, KeyId(tv::array(&["device_key", "key_id"])));
    assert!(key.key_equals(&tv::array(&["device_key", "master_key"])));
}

#[test]
fn sec_2_1_secrets_never_in_debug() {
    let id = DeviceIdentifier::new(tv::array(&["device_key", "identifier"]));
    let key = DeviceKey::derive(vector_identity(), &id);
    let master_hex = tv::str(&["device_key", "master_key"]);
    let ident_hex = tv::str(&["device_key", "identifier"]);
    for s in [format!("{key:?}"), format!("{id:?}"), id.fingerprint()] {
        assert!(!s.contains(master_hex), "{s}");
        assert!(!s.contains(ident_hex), "{s}");
        assert!(!s.contains(&master_hex[..16]), "{s}");
        assert!(!s.contains(&ident_hex[..16]), "{s}");
    }
}

#[test]
fn sec_2_4_frame_no_session_header() {
    let key = vector_device_key();
    let payload = tv::bytes(&["frames", "payload"]);
    let iv: [u8; 12] = tv::array(&["frames", "iv"]);
    let expected = tv::bytes(&["frames", "frame_no_session(random=aa)"]);
    let sealed = session::seal_device_frame_with(&key, &iv, &[0xaa], &payload);
    assert_eq!(sealed, expected);
    assert_eq!(
        session::open_device_frame(&key, &expected).unwrap(),
        payload
    );
}

#[test]
fn sec_2_4_frame_with_session_header() {
    let key = vector_device_key();
    let payload = tv::bytes(&["frames", "payload"]);
    let iv: [u8; 12] = tv::array(&["frames", "iv"]);
    let expected = tv::bytes(&[
        "frames",
        "frame_session(random=aabb, guid=101112..1f, seq=7)",
    ]);
    let guid: [u8; 16] = std::array::from_fn(|i| 0x10 + i as u8);
    let k = master_secret();
    let fk = FrameKey {
        key_id: key.key_id,
        key: &k,
    };
    let header = SessionHeader { guid, sequence: 7 };
    let sealed = frame::seal_with(&fk, &iv, &[0xaa, 0xbb], Some(header), &payload);
    assert_eq!(sealed, expected);
    let (kid, opened) = frame::open(&expected, |_| Some(&k)).unwrap();
    assert_eq!(kid, key.key_id);
    assert_eq!(opened.session, Some(header));
    assert_eq!(opened.payload, payload);
    // A session header on a device-key frame is rejected.
    assert_eq!(
        session::open_device_frame(&key, &expected),
        Err(FrameError::UnexpectedSessionHeader)
    );
}

fn master_secret() -> Secret32 {
    Secret32::new(tv::array(&["device_key", "master_key"]))
}

#[test]
fn sec_2_3_receiver_bounds() {
    let k = master_secret();
    let good = tv::bytes(&["frames", "frame_no_session(random=aa)"]);
    let open = |b: &[u8]| frame::open(b, |_| Some(&k)).map(|_| ());
    assert!(open(&good).is_ok());

    // unknown key id
    assert_eq!(
        frame::open(&good, |_| None).map(|_| ()),
        Err(FrameError::UnknownKey)
    );
    // datagram longer/shorter than 36 + frame_length
    let mut long = good.clone();
    long.push(0);
    assert_eq!(open(&long), Err(FrameError::LengthMismatch));
    assert_eq!(
        open(&good[..good.len() - 1]),
        Err(FrameError::LengthMismatch)
    );
    // frame_length > 65536
    let mut big = good.clone();
    big[32..36].copy_from_slice(&65537u32.to_be_bytes());
    assert_eq!(open(&big), Err(FrameError::TooLarge(65537)));
    // iv_length != 12
    let mut bad = good.clone();
    bad[37] = 13;
    assert!(matches!(open(&bad), Err(FrameError::BadHeader(_))));
    // tag_length != 16
    let mut bad = good.clone();
    bad[43] = 15;
    assert!(matches!(open(&bad), Err(FrameError::BadHeader(_))));
    // ciphertext_length inconsistent with frame_length
    let mut bad = good.clone();
    bad[41] += 1;
    assert!(matches!(open(&bad), Err(FrameError::BadHeader(_))));
    // tampered ciphertext
    let mut bad = good.clone();
    bad[60] ^= 1;
    assert_eq!(open(&bad), Err(FrameError::AuthFailed));
}

#[test]
fn sec_2_3_plaintext_rules() {
    let k = master_secret();
    let fk = FrameKey {
        key_id: KeyId([0; 32]),
        key: &k,
    };
    let iv = [0u8; 12];
    let payload = tv::bytes(&["frames", "payload"]);
    // random_length 0 and 255 accepted when the plaintext holds them.
    for pad in [vec![], vec![0x55; 255]] {
        let f = frame::seal_with(&fk, &iv, &pad, None, &payload);
        assert_eq!(frame::open(&f, |_| Some(&k)).unwrap().1.payload, payload);
    }
    // Hand-built plaintexts with bad flags or overrunning padding.
    for (pt, why) in [
        (vec![0x01, 0x02, 0xaa], "deflate"),
        (vec![0x01, 0x04, 0xaa], "reserved bit"),
        (vec![0x05, 0x00, 0xaa], "padding overrun"),
        (vec![0x00, 0x01, 0xaa], "session header truncated"),
    ] {
        let f = raw_frame(&k, &pt);
        assert!(
            matches!(
                frame::open(&f, |_| Some(&k)),
                Err(FrameError::BadPlaintext(_))
            ),
            "{why}"
        );
    }
}

/// Build a frame around an arbitrary plaintext, bypassing the sender rules.
fn raw_frame(k: &Secret32, pt: &[u8]) -> Vec<u8> {
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    let cipher = aes_gcm::Aes256Gcm::new(k.expose().into());
    let iv = [0u8; 12];
    let mut buf = pt.to_vec();
    let tag = cipher
        .encrypt_in_place_detached((&iv).into(), b"", &mut buf)
        .unwrap();
    let mut out = vec![0u8; 32];
    out.extend_from_slice(&((8 + 12 + buf.len() + 16) as u32).to_be_bytes());
    out.extend_from_slice(&12u16.to_be_bytes());
    out.extend_from_slice(&(buf.len() as u32).to_be_bytes());
    out.extend_from_slice(&16u16.to_be_bytes());
    out.extend_from_slice(&iv);
    out.extend_from_slice(&buf);
    out.extend_from_slice(&tag);
    out
}

#[test]
fn sec_2_2_stream_reassembly() {
    let a = tv::bytes(&["frames", "frame_no_session(random=aa)"]);
    let b = tv::bytes(&[
        "frames",
        "frame_session(random=aabb, guid=101112..1f, seq=7)",
    ]);
    let mut stream = a.clone();
    stream.extend_from_slice(&b);
    let mut d = StreamDecoder::new();
    let mut got = Vec::new();
    for chunk in stream.chunks(7) {
        d.push(chunk);
        while let Some(f) = d.next_frame().unwrap() {
            got.push(f);
        }
    }
    assert_eq!(got, vec![a, b]);
    let mut d = StreamDecoder::new();
    let mut huge = vec![0u8; 32];
    huge.extend_from_slice(&0x0010_0000u32.to_be_bytes());
    d.push(&huge);
    assert!(d.next_frame().is_err());
}

#[test]
fn sec_2_5_session_kdf_vector() {
    use x25519_shim::*;
    let s = |k: &str| tv::array::<32>(&["session_kdf", k]);
    assert_eq!(public(s("initiator_priv")), s("initiator_pub"));
    assert_eq!(public(s("responder_priv")), s("responder_pub"));
    assert_eq!(
        dh(s("initiator_priv"), s("responder_pub")),
        s("shared_secret")
    );
    let mut salt = vec![0x01];
    salt.extend(tv::bytes(&["session_kdf", "initiator_key_blob"]));
    salt.extend(tv::bytes(&["session_kdf", "responder_key_blob"]));
    assert_eq!(salt, tv::bytes(&["session_kdf", "kdf_salt"]));
    let key = kdf::derive_session_key(&s("shared_secret"), &salt, 1);
    assert_eq!(
        key,
        Secret32::new(s("session_key(SHA2-512,len=32,count=1)"))
    );
}

mod x25519_shim {
    pub fn public(private: [u8; 32]) -> [u8; 32] {
        x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(private)).to_bytes()
    }
    pub fn dh(private: [u8; 32], public: [u8; 32]) -> [u8; 32] {
        x25519_dalek::StaticSecret::from(private)
            .diffie_hellman(&x25519_dalek::PublicKey::from(public))
            .to_bytes()
    }
}
