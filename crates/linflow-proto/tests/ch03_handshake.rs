// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! spec ch. 3: handshake messages, initiator state machine, first session frames.

use linflow_proto::error::{FrameError, HandshakeError};
use linflow_proto::handshake::{
    ClientHello, DheParams, Initiator, InitiatorParams, KeyBlob, PromoteConnection, Responder,
    ResponderParams, ServerHello, X25519AsymmetricKey, X25519Params,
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

// ---------------------------------------------------------------- responder

fn responder_params() -> ResponderParams {
    ResponderParams {
        session_guid: std::array::from_fn(|i| 0x30 + i as u8),
        responder_seq0: tv::uint(&["server_hello", "responder_seq0"]),
        initiator_seq0: tv::uint(&["server_hello", "initiator_seq0"]),
        key_blob_id: [0xb0; 32],
        private_key: Secret32::new([0x22; 32]),
    }
}

fn client_hello() -> ClientHello {
    ClientHello::from_bytes(&tv::bytes(&["client_hello", "client_hello"])).unwrap()
}

#[test]
fn sec_3_5_responder_answers_with_server_hello_vector() {
    let (r, sh) = Responder::on_client_hello("hostA", &client_hello(), responder_params()).unwrap();
    assert_eq!(sh.to_bytes(), tv::bytes(&["server_hello", "server_hello"]));
    assert_eq!(r.initiator_host_id(), "testhost");
}

#[test]
fn sec_3_5_responder_session_frames() {
    let (r, _) = Responder::on_client_hello("hostA", &client_hello(), responder_params()).unwrap();
    let promote =
        PromoteConnection::from_bytes(&tv::bytes(&["client_hello", "promote_connection"])).unwrap();
    let est = r.on_promote(&promote).unwrap();
    assert_eq!(est.peer_host_id, "testhost");
    let mut s = est.session;
    assert_eq!(s.role, Role::Responder);
    // Opens the initiator's frames in order (§3.5).
    let payload = tv::bytes(&["session_frames", "initiator_payload(Heartbeat testhost)"]);
    for name in [
        "initiator_first_frame(iv=404142..4b, random=aa, seq=initiator_seq0)",
        "initiator_second_frame(iv=606162..6b, random=aa, seq=initiator_seq0+1)",
    ] {
        assert_eq!(
            s.open(&tv::bytes(&["session_frames", name])).unwrap(),
            payload
        );
    }
    // Seals its own first frame exactly as the vector.
    let iv: [u8; 12] = std::array::from_fn(|i| 0x50 + i as u8);
    let out = tv::bytes(&[
        "session_frames",
        "responder_payload(GlobalData SetOwner hostA)",
    ]);
    assert_eq!(
        s.seal_with(&iv, &[0xbb, 0xcc], &out),
        tv::bytes(&[
            "session_frames",
            "responder_first_frame(iv=505152..5b, random=bbcc, seq=responder_seq0)"
        ])
    );
}

#[test]
fn sec_3_4_responder_requirements() {
    type Mutate = fn(&mut ClientHello);
    let cases: [(&str, Mutate); 5] = [
        ("empty host", |c| c.host_id.clear()),
        ("suite", |c| c.cipher_suite.push('x')),
        ("digest", |c| c.dhe.digest_name = "SHA2-256".into()),
        ("key length", |c| c.dhe.key_length = 16),
        ("count", |c| c.dhe.count = 2),
    ];
    for (name, mutate) in cases {
        let mut ch = client_hello();
        mutate(&mut ch);
        assert!(
            matches!(
                Responder::on_client_hello("hostA", &ch, responder_params()),
                Err(HandshakeError::Rejected(_))
            ),
            "{name}"
        );
    }
    let mut ch = client_hello();
    ch.dhe.public_key = KeyBlob::new(X25519AsymmetricKey {
        public_key: [0; 32],
        ..ch.dhe.public_key.key.clone()
    });
    assert!(matches!(
        Responder::on_client_hello("hostA", &ch, responder_params()),
        Err(HandshakeError::ZeroSharedSecret)
    ));
}

#[test]
fn sec_3_3_responder_promote_host_must_match() {
    let (r, _) = Responder::on_client_hello("hostA", &client_hello(), responder_params()).unwrap();
    let other = PromoteConnection {
        host_id: "someone-else".into(),
    };
    assert!(matches!(
        r.on_promote(&other),
        Err(HandshakeError::Rejected(_))
    ));
}

#[test]
fn sec_3_3_responder_fresh_values_per_connection() {
    use linflow_proto::entropy::OsEntropy;
    let a = ResponderParams::random(&mut OsEntropy);
    let b = ResponderParams::random(&mut OsEntropy);
    assert_ne!(a.session_guid, b.session_guid);
    assert_ne!(a.private_key, b.private_key);
}
