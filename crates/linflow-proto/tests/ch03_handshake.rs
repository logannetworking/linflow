// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! spec ch. 3: handshake messages, initiator state machine, first session frames.

use linflow_proto::error::{FrameError, HandshakeError};
use linflow_proto::handshake::{
    ClientHello, DheParams, Initiator, InitiatorParams, KeyBlob, PromoteConnection, ServerHello,
    X25519AsymmetricKey, X25519Params,
};
use linflow_proto::message::Message;
use linflow_proto::secret::Secret32;
use linflow_proto::session::{Role, Session};
use linflow_testvectors as tv;

fn params() -> InitiatorParams {
    InitiatorParams {
        dhe_id: [0xd1; 32],
        x25519_params_id: [0xc1; 32],
        key_id: [0xe1; 32],
        key_blob_id: [0xa0; 32],
        private_key: Secret32::new([0x11; 32]),
    }
}

fn server_hello() -> ServerHello {
    ServerHello::from_bytes(&tv::bytes(&["server_hello", "server_hello"])).unwrap()
}

#[test]
fn sec_3_5_client_hello_vector() {
    let (_, hello) = Initiator::start("testhost", params());
    let bytes = hello.to_bytes();
    assert_eq!(bytes, tv::bytes(&["client_hello", "client_hello"]));
    assert_eq!(
        hello.dhe.to_bytes(),
        tv::bytes(&["client_hello", "dhe_params"])
    );
    assert_eq!(
        hello.dhe.params.to_bytes(),
        tv::bytes(&["client_hello", "x25519_params"])
    );
    assert_eq!(
        hello.dhe.public_key.raw,
        tv::bytes(&["client_hello", "public_key_blob"])
    );
    assert_eq!(ClientHello::from_bytes(&bytes).unwrap(), hello);
}

#[test]
fn sec_3_5_promote_vector() {
    let p = PromoteConnection {
        host_id: "testhost".into(),
    };
    assert_eq!(
        p.to_bytes(),
        tv::bytes(&["client_hello", "promote_connection"])
    );
}

#[test]
fn sec_3_5_server_hello_vector() {
    let sh = server_hello();
    assert_eq!(sh.host_id, "hostA");
    assert_eq!(
        sh.session_guid.to_vec(),
        tv::bytes(&["server_hello", "session_guid"])
    );
    // responder_seq0 comes FIRST on the wire.
    assert_eq!(
        sh.responder_seq0,
        tv::uint(&["server_hello", "responder_seq0"])
    );
    assert_eq!(
        sh.initiator_seq0,
        tv::uint(&["server_hello", "initiator_seq0"])
    );
    assert_eq!(
        sh.dhe.public_key.raw,
        tv::bytes(&["server_hello", "responder_key_blob"])
    );
    assert_eq!(sh.to_bytes(), tv::bytes(&["server_hello", "server_hello"]));
}

fn established() -> Session {
    let (init, _) = Initiator::start("testhost", params());
    let (est, promote) = init.on_server_hello(&server_hello()).unwrap();
    assert_eq!(promote.host_id, "testhost");
    assert_eq!(est.peer_host_id, "hostA");
    est.session
}

#[test]
fn sec_3_5_session_frames_initiator() {
    let mut s = established();
    assert_eq!(
        s.key_id().0.to_vec(),
        tv::bytes(&["session_frames", "session_key_id"])
    );
    let payload = tv::bytes(&["session_frames", "initiator_payload(Heartbeat testhost)"]);
    let iv1: [u8; 12] = std::array::from_fn(|i| 0x40 + i as u8);
    let iv2: [u8; 12] = std::array::from_fn(|i| 0x60 + i as u8);
    assert_eq!(
        s.seal_with(&iv1, &[0xaa], &payload),
        tv::bytes(&[
            "session_frames",
            "initiator_first_frame(iv=404142..4b, random=aa, seq=initiator_seq0)"
        ])
    );
    assert_eq!(
        s.seal_with(&iv2, &[0xaa], &payload),
        tv::bytes(&[
            "session_frames",
            "initiator_second_frame(iv=606162..6b, random=aa, seq=initiator_seq0+1)"
        ])
    );
}

#[test]
fn sec_3_5_session_frames_responder() {
    let mut s = established();
    let frame = tv::bytes(&[
        "session_frames",
        "responder_first_frame(iv=505152..5b, random=bbcc, seq=responder_seq0)",
    ]);
    assert_eq!(
        s.open(&frame).unwrap(),
        tv::bytes(&[
            "session_frames",
            "responder_payload(GlobalData SetOwner hostA)"
        ])
    );
    // Replaying the same frame is a sequence error → close.
    assert_eq!(s.open(&frame), Err(FrameError::WrongSequence));
}

#[test]
fn sec_3_5_swapped_seq0_rejected() {
    let mut sh = server_hello();
    std::mem::swap(&mut sh.responder_seq0, &mut sh.initiator_seq0);
    let (init, _) = Initiator::start("testhost", params());
    let (mut est, _) = init.on_server_hello(&sh).unwrap();
    let frame = tv::bytes(&[
        "session_frames",
        "responder_first_frame(iv=505152..5b, random=bbcc, seq=responder_seq0)",
    ]);
    assert_eq!(est.session.open(&frame), Err(FrameError::WrongSequence));
}

#[test]
fn sec_3_3_initiator_checks() {
    type Mutate = fn(&mut ServerHello);
    let cases: [(&str, Mutate); 8] = [
        ("empty host", |s| s.host_id.clear()),
        ("suite", |s| s.cipher_suite.push('x')),
        ("dhe id", |s| s.dhe.id[0] ^= 1),
        ("params id", |s| s.dhe.params.id[0] ^= 1),
        ("salt", |s| s.dhe.salt.push(1)),
        ("digest", |s| s.dhe.digest_name = "SHA2-256".into()),
        ("count", |s| s.dhe.count = 2),
        ("key id", |s| s.dhe.key_id[0] ^= 1),
    ];
    for (name, mutate) in cases {
        let mut sh = server_hello();
        mutate(&mut sh);
        let (init, _) = Initiator::start("testhost", params());
        assert!(
            matches!(init.on_server_hello(&sh), Err(HandshakeError::Check(_))),
            "{name}"
        );
    }
    // Low-order public key → all-zero shared secret.
    let mut sh = server_hello();
    sh.dhe.public_key = KeyBlob::new(X25519AsymmetricKey {
        public_key: [0; 32],
        ..sh.dhe.public_key.key.clone()
    });
    let (init, _) = Initiator::start("testhost", params());
    assert!(matches!(
        init.on_server_hello(&sh),
        Err(HandshakeError::ZeroSharedSecret)
    ));
}

#[test]
fn sec_3_4_fresh_values_per_connection() {
    use linflow_proto::entropy::OsEntropy;
    let a = InitiatorParams::random(&mut OsEntropy);
    let b = InitiatorParams::random(&mut OsEntropy);
    assert_ne!(a.key_id, b.key_id);
    assert_ne!(a.dhe_id, b.dhe_id);
    assert_ne!(a.private_key, b.private_key);
}

#[test]
fn sec_2_5_both_directions_share_one_key() {
    // A responder-side Session built from the same key must accept the initiator's frames.
    let mut i = established();
    let key = Secret32::new(tv::array(&[
        "session_kdf",
        "session_key(SHA2-512,len=32,count=1)",
    ]));
    let sh = server_hello();
    let mut r = Session::new(
        Role::Responder,
        i.key_id(),
        key,
        sh.session_guid,
        sh.responder_seq0,
        sh.initiator_seq0,
    );
    let f = i.seal_with(&[7; 12], &[1], b"hello");
    assert_eq!(r.open(&f).unwrap(), b"hello");
    let g = r.seal_with(&[8; 12], &[1], b"world");
    assert_eq!(i.open(&g).unwrap(), b"world");
}

#[allow(dead_code)]
fn _types(_: DheParams, _: X25519Params) {}
