// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! TCP session handshake: spec ch. 3. Message types and the initiator state machine.
//! The responder role is optional and deferred (§8.5).

use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::Zeroizing;

use crate::device_key::KeyId;
use crate::encoding::{Reader, Writer};
use crate::entropy::Entropy;
use crate::error::{DecodeError, HandshakeError};
use crate::kdf;
use crate::message::Message;
use crate::secret::Secret32;
use crate::session::{Role, Session};

/// The only cipher suite ever observed. spec §3.3 [CONFIRMED]
pub const CIPHER_SUITE: &str = "ECDHE_ECDSA_AES-256-GCM_SHA2-512";

// ---------------------------------------------------------------- nested structures

/// `"X25519Params"` v1. spec §3.4
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X25519Params {
    pub id: [u8; 32],
    pub name: String,
    pub description: String,
}

impl Message for X25519Params {
    const TYPE_NAME: &'static str = "X25519Params";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.bytes(&self.id)
            .string(&self.name)
            .string(&self.description);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            id: r.array()?,
            name: r.string()?.to_owned(),
            description: r.string()?.to_owned(),
        })
    }
}

/// `"X25519AsymmetricKey"` v1 (public form). spec §3.4
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X25519AsymmetricKey {
    pub id: [u8; 32],
    pub name: String,
    pub description: String,
    pub is_private: u8,
    pub public_key: [u8; 32],
}

impl Message for X25519AsymmetricKey {
    const TYPE_NAME: &'static str = "X25519AsymmetricKey";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.bytes(&self.id)
            .string(&self.name)
            .string(&self.description)
            .u8(self.is_private)
            .bytes(&self.public_key);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            id: r.array()?,
            name: r.string()?.to_owned(),
            description: r.string()?.to_owned(),
            is_private: r.u8()?,
            public_key: r.array()?,
        })
    }
}

/// A public key plus the exact bytes it was carried as. The §2.5 salt uses the complete
/// serialized structure exactly as on the wire, so the raw bytes are kept, not re-encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBlob {
    pub key: X25519AsymmetricKey,
    pub raw: Vec<u8>,
}

impl KeyBlob {
    pub fn new(key: X25519AsymmetricKey) -> Self {
        let raw = key.to_bytes();
        Self { key, raw }
    }

    fn read(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let start = r.clone();
        let key = X25519AsymmetricKey::read_nested(r)?;
        let consumed = r.position() - start.position();
        let mut s = start;
        let raw = s.bytes(consumed)?.to_vec();
        Ok(Self { key, raw })
    }
}

/// `"DHEKeyExchange::DHEParams"` v1. spec §3.4 [CONFIRMED]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DheParams {
    pub id: [u8; 32],
    pub signature: Vec<u8>,
    pub signature_key_id: [u8; 32],
    pub signature_digest_name: String,
    pub params: X25519Params,
    pub salt: Vec<u8>,
    pub key_length: u64,
    pub digest_name: String,
    pub count: u64,
    pub key_id: [u8; 32],
    pub key_name: String,
    pub key_description: String,
    pub public_key: KeyBlob,
}

impl Message for DheParams {
    const TYPE_NAME: &'static str = "DHEKeyExchange::DHEParams";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.bytes(&self.id)
            .byte_vector(&self.signature)
            .bytes(&self.signature_key_id)
            .string(&self.signature_digest_name);
        self.params.write(w);
        w.byte_vector(&self.salt)
            .size_t(self.key_length)
            .string(&self.digest_name)
            .size_t(self.count)
            .bytes(&self.key_id)
            .string(&self.key_name)
            .string(&self.key_description)
            .bytes(&self.public_key.raw);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            id: r.array()?,
            signature: r.byte_vector()?.to_vec(),
            signature_key_id: r.array()?,
            signature_digest_name: r.string()?.to_owned(),
            params: X25519Params::read_nested(r)?,
            salt: r.byte_vector()?.to_vec(),
            key_length: r.size_t()?,
            digest_name: r.string()?.to_owned(),
            count: r.size_t()?,
            key_id: r.array()?,
            key_name: r.string()?.to_owned(),
            key_description: r.string()?.to_owned(),
            public_key: KeyBlob::read(r)?,
        })
    }
}

// ---------------------------------------------------------------- hello packets

/// `ClientHelloPacket` v1. spec §3.3
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHello {
    pub host_id: String,
    pub cipher_suite: String,
    pub dhe: DheParams,
}

impl Message for ClientHello {
    const TYPE_NAME: &'static str = "ClientHelloPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.string(&self.host_id).string(&self.cipher_suite);
        self.dhe.write(w);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            host_id: r.string()?.to_owned(),
            cipher_suite: r.string()?.to_owned(),
            dhe: DheParams::read_nested(r)?,
        })
    }
}

/// `ServerHelloPacket` v1. Note the order: **responder_seq0 first**. spec §3.3 [CONFIRMED]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHello {
    pub host_id: String,
    pub session_guid: [u8; 16],
    pub responder_seq0: u64,
    pub initiator_seq0: u64,
    pub cipher_suite: String,
    pub dhe: DheParams,
}

impl Message for ServerHello {
    const TYPE_NAME: &'static str = "ServerHelloPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.string(&self.host_id)
            .bytes(&self.session_guid)
            .u64(self.responder_seq0)
            .u64(self.initiator_seq0)
            .string(&self.cipher_suite);
        self.dhe.write(w);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            host_id: r.string()?.to_owned(),
            session_guid: r.array()?,
            responder_seq0: r.u64()?,
            initiator_seq0: r.u64()?,
            cipher_suite: r.string()?.to_owned(),
            dhe: DheParams::read_nested(r)?,
        })
    }
}

/// `PromoteConnectionPacket` v1: last outer frame under the device key. spec §3.3
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromoteConnection {
    pub host_id: String,
}

impl Message for PromoteConnection {
    const TYPE_NAME: &'static str = "PromoteConnectionPacket";
    const VERSION: u16 = 1;

    fn encode_body(&self, w: &mut Writer) {
        w.string(&self.host_id);
    }

    fn decode_body(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            host_id: r.string()?.to_owned(),
        })
    }
}

// ---------------------------------------------------------------- initiator

/// Per-connection fresh values (§3.4 initiator requirements). Contains the ephemeral private key.
pub struct InitiatorParams {
    pub dhe_id: [u8; 32],
    pub x25519_params_id: [u8; 32],
    pub key_id: [u8; 32],
    pub key_blob_id: [u8; 32],
    pub private_key: Secret32,
}

impl std::fmt::Debug for InitiatorParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InitiatorParams").finish_non_exhaustive()
    }
}

impl InitiatorParams {
    /// Fresh random ids and a fresh ephemeral key pair. Call once per connection.
    pub fn random(rng: &mut impl Entropy) -> Self {
        Self {
            dhe_id: rng.array(),
            x25519_params_id: rng.array(),
            key_id: rng.array(),
            key_blob_id: rng.array(),
            private_key: Secret32::random(rng),
        }
    }
}

/// Initiator after sending ClientHello, waiting for ServerHello.
#[derive(Debug)]
pub struct Initiator {
    host_id: String,
    private_key: Secret32,
    hello: ClientHello,
}

impl Initiator {
    /// Build the ClientHello for `host_id`. Send it in a device-key frame without a session header.
    pub fn start(host_id: &str, params: InitiatorParams) -> (Self, ClientHello) {
        let secret = StaticSecret::from(*params.private_key.expose());
        let public = PublicKey::from(&secret);
        let hello = ClientHello {
            host_id: host_id.to_owned(),
            cipher_suite: CIPHER_SUITE.to_owned(),
            dhe: DheParams {
                id: params.dhe_id,
                signature: Vec::new(),
                signature_key_id: [0xff; 32],
                signature_digest_name: String::new(),
                params: X25519Params {
                    id: params.x25519_params_id,
                    name: String::new(),
                    description: String::new(),
                },
                salt: Vec::new(),
                key_length: kdf::KEY_LENGTH,
                digest_name: kdf::DIGEST_NAME.to_owned(),
                count: kdf::COUNT,
                key_id: params.key_id,
                key_name: String::new(),
                key_description: String::new(),
                public_key: KeyBlob::new(X25519AsymmetricKey {
                    id: params.key_blob_id,
                    name: String::new(),
                    description: String::new(),
                    is_private: 0,
                    public_key: public.to_bytes(),
                }),
            },
        };
        let me = Self {
            host_id: host_id.to_owned(),
            private_key: params.private_key,
            hello: hello.clone(),
        };
        (me, hello)
    }

    /// Check the ServerHello (§3.3 initiator checks), derive the session key (§2.5) and produce
    /// the Promote to send under the device key. On error: close without Promote (§3.6).
    pub fn on_server_hello(
        self,
        sh: &ServerHello,
    ) -> Result<(Established, PromoteConnection), HandshakeError> {
        let ours = &self.hello.dhe;
        let theirs = &sh.dhe;
        if sh.host_id.is_empty() {
            return Err(HandshakeError::Check("empty responder host_id"));
        }
        if sh.cipher_suite != self.hello.cipher_suite {
            return Err(HandshakeError::Check("cipher_suite not echoed"));
        }
        if theirs.id != ours.id {
            return Err(HandshakeError::Check("DHEParams.id not echoed"));
        }
        if theirs.params.id != ours.params.id {
            return Err(HandshakeError::Check("X25519Params.id not echoed"));
        }
        if theirs.salt != ours.salt
            || theirs.key_length != ours.key_length
            || theirs.digest_name != ours.digest_name
            || theirs.count != ours.count
        {
            return Err(HandshakeError::Check("KDF parameters not echoed"));
        }
        if theirs.key_id != ours.key_id {
            return Err(HandshakeError::Check("key_id not echoed"));
        }

        let secret = StaticSecret::from(*self.private_key.expose());
        let peer = PublicKey::from(theirs.public_key.key.public_key);
        let shared = secret.diffie_hellman(&peer);
        if !shared.was_contributory() {
            return Err(HandshakeError::ZeroSharedSecret);
        }
        let shared_bytes = Zeroizing::new(shared.to_bytes());

        // salt = ByteVector(dhe_salt) ‖ initiator_blob ‖ responder_blob
        let mut salt = Writer::new();
        salt.byte_vector(&ours.salt)
            .bytes(&ours.public_key.raw)
            .bytes(&theirs.public_key.raw);
        let key = kdf::derive_session_key(&shared_bytes, salt.as_bytes(), ours.count);

        let session = Session::new(
            Role::Initiator,
            KeyId(ours.key_id),
            key,
            sh.session_guid,
            sh.initiator_seq0,
            sh.responder_seq0,
        );
        let promote = PromoteConnection {
            host_id: self.host_id.clone(),
        };
        Ok((
            Established {
                session,
                peer_host_id: sh.host_id.clone(),
            },
            promote,
        ))
    }
}

/// Result of a successful handshake.
#[derive(Debug)]
pub struct Established {
    pub session: Session,
    pub peer_host_id: String,
}

// ---------------------------------------------------------------- responder

/// Per-connection fresh values for the responder (§3.3: the responder picks the GUID and both
/// sequence starts at random; §3.4: its own key blob id and ephemeral key). Contains the
/// ephemeral private key.
pub struct ResponderParams {
    pub session_guid: [u8; 16],
    pub responder_seq0: u64,
    pub initiator_seq0: u64,
    pub key_blob_id: [u8; 32],
    pub private_key: Secret32,
}

impl std::fmt::Debug for ResponderParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResponderParams").finish_non_exhaustive()
    }
}

impl ResponderParams {
    /// Fresh random values and a fresh ephemeral key pair. Call once per connection.
    pub fn random(rng: &mut impl Entropy) -> Self {
        Self {
            session_guid: rng.array(),
            responder_seq0: u64::from_be_bytes(rng.array()),
            initiator_seq0: u64::from_be_bytes(rng.array()),
            key_blob_id: rng.array(),
            private_key: Secret32::random(rng),
        }
    }
}

/// Responder after sending ServerHello, waiting for PromoteConnection.
#[derive(Debug)]
pub struct Responder {
    initiator_host_id: String,
    session: Session,
}

impl Responder {
    /// Check a ClientHello (§3.4 responder requirements), derive the session key (§2.5) and build
    /// the ServerHello to send under the device key. On error: close without answering (§3.6).
    pub fn on_client_hello(
        own_host_id: &str,
        ch: &ClientHello,
        params: ResponderParams,
    ) -> Result<(Self, ServerHello), HandshakeError> {
        let theirs = &ch.dhe;
        if ch.host_id.is_empty() {
            return Err(HandshakeError::Rejected("empty initiator host_id"));
        }
        // spec §3.4 responder requirements [INFERRED: the only suite ever observed]
        if ch.cipher_suite != CIPHER_SUITE {
            return Err(HandshakeError::Rejected("cipher_suite"));
        }
        if theirs.digest_name != kdf::DIGEST_NAME
            || theirs.key_length != kdf::KEY_LENGTH
            || theirs.count != kdf::COUNT
        {
            return Err(HandshakeError::Rejected("KDF parameters"));
        }

        let secret = StaticSecret::from(*params.private_key.expose());
        let public = PublicKey::from(&secret);
        let shared = secret.diffie_hellman(&PublicKey::from(theirs.public_key.key.public_key));
        if !shared.was_contributory() {
            return Err(HandshakeError::ZeroSharedSecret);
        }
        let shared_bytes = Zeroizing::new(shared.to_bytes());

        // Echo everything but the key blob (§3.4 echo table [CONFIRMED]).
        let ours = KeyBlob::new(X25519AsymmetricKey {
            id: params.key_blob_id,
            name: String::new(),
            description: String::new(),
            is_private: 0,
            public_key: public.to_bytes(),
        });
        let mut salt = Writer::new();
        salt.byte_vector(&theirs.salt)
            .bytes(&theirs.public_key.raw)
            .bytes(&ours.raw);
        let key = kdf::derive_session_key(&shared_bytes, salt.as_bytes(), theirs.count);

        let sh = ServerHello {
            host_id: own_host_id.to_owned(),
            session_guid: params.session_guid,
            responder_seq0: params.responder_seq0,
            initiator_seq0: params.initiator_seq0,
            cipher_suite: ch.cipher_suite.clone(),
            dhe: DheParams {
                public_key: ours,
                ..theirs.clone()
            },
        };
        let session = Session::new(
            Role::Responder,
            KeyId(theirs.key_id),
            key,
            params.session_guid,
            params.responder_seq0,
            params.initiator_seq0,
        );
        Ok((
            Self {
                initiator_host_id: ch.host_id.clone(),
                session,
            },
            sh,
        ))
    }

    /// The initiator's host id from its ClientHello.
    pub fn initiator_host_id(&self) -> &str {
        &self.initiator_host_id
    }

    /// Accept the PromoteConnection; its host id must match the ClientHello's. Local policy:
    /// the spec gives the field (§3.3) but no rule for a mismatch.
    pub fn on_promote(self, p: &PromoteConnection) -> Result<Established, HandshakeError> {
        if p.host_id != self.initiator_host_id {
            return Err(HandshakeError::Rejected(
                "Promote host_id differs from ClientHello",
            ));
        }
        Ok(Established {
            session: self.session,
            peer_host_id: self.initiator_host_id,
        })
    }
}
