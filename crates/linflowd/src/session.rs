// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! One session, dialed (initiator) or accepted (responder), spec ch. 3, §5.7. A single task owns the `Session`, so
//! sequence numbers are assigned and sent atomically (§2.3).

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, anyhow, bail};
use linflow_proto::device_key::DeviceKey;
use linflow_proto::entropy::OsEntropy;
use linflow_proto::frame::StreamDecoder;
use linflow_proto::handshake::{
    ClientHello, Initiator, InitiatorParams, PromoteConnection, Responder, ResponderParams,
    ServerHello,
};
use linflow_proto::message::Message;
use linflow_proto::packets::{ClientDeviceConnect, DeviceConnect, Heartbeat, PORT_SESSION};
use linflow_proto::session::{
    self as ps, SessionPacket, decode_payload, seal_device_frame, wrap_device_data,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::{Instant, interval_at, timeout};
use tracing::{debug, info, warn};

use crate::config::SessionConfig;

#[derive(Debug)]
pub enum SessEvent {
    Up { peer_host_id: String },
    Packet(SessionPacket),
    Down(String),
}

#[derive(Debug)]
pub enum SessCmd {
    /// An outer Serializable (DeviceData/GlobalData/…) to seal and send.
    Send(Vec<u8>),
    Close,
}

pub struct SessionParams {
    pub host: String,
    pub addr: Ipv4Addr,
    pub key: Arc<DeviceKey>,
    pub own_host_id: String,
    pub own_channel: u32,
    pub cfg: SessionConfig,
}

/// `Down` reason for a session that ended without error.
pub const CLOSED: &str = "closed";

/// Run a session to completion. Always ends with exactly one `Down` event.
pub async fn run(
    p: SessionParams,
    accepted: Option<Incoming>,
    cmds: mpsc::UnboundedReceiver<SessCmd>,
    events: mpsc::UnboundedSender<(String, SessEvent)>,
) {
    // Sends `Down` when dropped, so a panic in the session still frees the peer (review L4).
    let mut guard = DownGuard {
        host: p.host.clone(),
        events: events.clone(),
        reason: None,
    };
    let res = match accepted {
        None => run_inner(p, cmds, &events).await,
        Some(inc) => run_accepted(p, inc, cmds, &events).await,
    };
    guard.reason = Some(match res {
        Ok(()) => CLOSED.to_owned(),
        Err(e) => format!("{e:#}"),
    });
}

struct DownGuard {
    host: String,
    events: mpsc::UnboundedSender<(String, SessEvent)>,
    reason: Option<String>,
}

impl Drop for DownGuard {
    fn drop(&mut self) {
        let reason = self
            .reason
            .take()
            .unwrap_or_else(|| "session task panicked".to_owned());
        let _ = self
            .events
            .send((std::mem::take(&mut self.host), SessEvent::Down(reason)));
    }
}

async fn read_frame(sock: &mut TcpStream, dec: &mut StreamDecoder) -> anyhow::Result<Vec<u8>> {
    loop {
        if let Some(f) = dec.next_frame()? {
            return Ok(f);
        }
        let mut buf = [0u8; 4096];
        let n = sock.read(&mut buf).await?;
        if n == 0 {
            bail!("peer closed the connection");
        }
        dec.push(&buf[..n]);
    }
}

fn heartbeat(host_id: &str) -> Vec<u8> {
    let t0 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Heartbeat::Client {
        host_id: host_id.to_owned(),
        t0,
        t1: 0,
    }
    .to_bytes()
}

async fn run_inner(
    p: SessionParams,
    cmds: mpsc::UnboundedReceiver<SessCmd>,
    events: &mpsc::UnboundedSender<(String, SessEvent)>,
) -> anyhow::Result<()> {
    let mut rng = OsEntropy;
    let addr = SocketAddrV4::new(p.addr, PORT_SESSION);
    let mut sock = timeout(
        Duration::from_millis(p.cfg.connect_timeout_ms),
        TcpStream::connect(addr),
    )
    .await
    .context("connect timeout")?
    .context("connect")?;
    tune(&sock)?;
    debug!(peer = %p.host, %addr, "connected; sending ClientHello");

    // 1–3: Hello / ServerHello / Promote under the device key (§3.2).
    let (init, hello) = Initiator::start(&p.own_host_id, InitiatorParams::random(&mut rng));
    sock.write_all(&seal_device_frame(&p.key, &hello.to_bytes(), &mut rng))
        .await?;
    let mut dec = StreamDecoder::new();
    let frame = timeout(
        Duration::from_millis(p.cfg.hello_timeout_ms),
        read_frame(&mut sock, &mut dec),
    )
    .await
    .context("no ServerHello within timeout")??;
    let payload = ps::open_device_frame(&p.key, &frame).context("ServerHello frame")?;
    let sh = ServerHello::from_bytes(&payload).context("ServerHello parse")?;
    let (est, promote) = init
        .on_server_hello(&sh)
        .map_err(|e| anyhow!("ServerHello rejected: {e}"))?;
    sock.write_all(&seal_device_frame(&p.key, &promote.to_bytes(), &mut rng))
        .await?;
    info!(peer = %p.host, responder = %est.peer_host_id, "session established (we dialed)");
    steady(
        p,
        sock,
        dec,
        est.session,
        est.peer_host_id,
        None,
        cmds,
        events,
    )
    .await
}

/// Local policy (not in the spec): drop a connection whose peer stops acknowledging our data for
/// this long. TCP keepalive would never fire, as our 1 s heartbeats keep the link busy (§5.2).
const TCP_USER_TIMEOUT: Duration = Duration::from_secs(30);

fn tune(sock: &TcpStream) -> anyhow::Result<()> {
    sock.set_nodelay(true)?;
    socket2::SockRef::from(sock).set_tcp_user_timeout(Some(TCP_USER_TIMEOUT))?;
    Ok(())
}

/// An accepted connection that completed the whole responder handshake (§3.2) and whose first
/// session-key frame decrypted. Only then do we know the initiator holds the ephemeral private
/// key behind its ClientHello: a replayed ClientHello + Promote cannot get this far
/// (review 2026-12-08 H1).
pub struct Incoming {
    pub from: SocketAddrV4,
    pub sock: TcpStream,
    pub dec: StreamDecoder,
    pub session: ps::Session,
    pub peer_host_id: String,
    /// Plaintext of the first session frame (normally a heartbeat, §5.7 step 1).
    pub first: Vec<u8>,
}

/// Listen on TCP `port` (spec §3.1, §8.5: the higher slot is dialed by the lower one).
/// Each accepted connection must complete the handshake and send one valid session frame, each
/// step within the hello timeout; only then is it handed to `incoming`. Everything else is
/// logged and closed without touching any peer state.
pub async fn listen(
    port: u16,
    key: Arc<DeviceKey>,
    own_host_id: String,
    hello_timeout_ms: u64,
    incoming: mpsc::UnboundedSender<Incoming>,
) -> anyhow::Result<()> {
    let l = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))
        .await
        .with_context(|| format!("binding TCP {port}"))?;
    info!(port, "listening for incoming sessions (§8.5)");
    let slots = Arc::new(Semaphore::new(MAX_HANDSHAKES));
    let per_ip: PerIp = Arc::default();
    tokio::spawn(async move {
        loop {
            let (sock, from) = match l.accept().await {
                Ok(x) => x,
                Err(e) => {
                    warn!("accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    continue;
                }
            };
            let SocketAddr::V4(from) = from else {
                continue;
            };
            // Caps (review 2026-12-08 M3): excess connections are closed at once.
            let Some(slot) = Slot::take(&slots, &per_ip, *from.ip()) else {
                debug!(%from, "incoming connection refused: too many handshakes in flight");
                continue;
            };
            debug!(%from, "incoming TCP connection");
            let key = key.clone();
            let own = own_host_id.clone();
            let incoming = incoming.clone();
            tokio::spawn(async move {
                let _slot = slot;
                let step = Duration::from_millis(hello_timeout_ms);
                match accept(sock, from, &key, &own, step).await {
                    Ok(inc) => {
                        let _ = incoming.send(inc);
                    }
                    // Nothing under our device key: anyone on the LAN can cause this.
                    Err(Dropped::Stranger(e)) => {
                        debug!(%from, "incoming connection dropped: {e:#}")
                    }
                    Err(Dropped::Peer(e)) => info!(%from, "incoming connection dropped: {e:#}"),
                }
            });
        }
    });
    Ok(())
}

/// Local policy (review 2026-12-08 M3): handshakes in flight, in total and per source address.
const MAX_HANDSHAKES: usize = 16;
const MAX_HANDSHAKES_PER_IP: u8 = 2;
/// Local policy (M3): the ClientHello is the first frame and small, so it gets a short deadline.
const CLIENT_HELLO_DEADLINE: Duration = Duration::from_secs(3);

type PerIp = Arc<Mutex<HashMap<Ipv4Addr, u8>>>;

/// One in-flight handshake: a global permit plus a per-address count, released on drop.
struct Slot {
    _permit: OwnedSemaphorePermit,
    ip: Ipv4Addr,
    per_ip: PerIp,
}

impl Slot {
    fn take(slots: &Arc<Semaphore>, per_ip: &PerIp, ip: Ipv4Addr) -> Option<Self> {
        let permit = slots.clone().try_acquire_owned().ok()?;
        let mut m = per_ip.lock().unwrap_or_else(|p| p.into_inner());
        let n = m.entry(ip).or_insert(0);
        if *n >= MAX_HANDSHAKES_PER_IP {
            return None;
        }
        *n += 1;
        Some(Self {
            _permit: permit,
            ip,
            per_ip: per_ip.clone(),
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut m = self.per_ip.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(n) = m.get_mut(&self.ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                m.remove(&self.ip);
            }
        }
    }
}

/// Why `accept` closed a connection.
enum Dropped {
    /// Before anything decrypted under our device key.
    Stranger(anyhow::Error),
    /// After a frame under our device key: a peer of this mouse (or a replay of one).
    Peer(anyhow::Error),
}

impl std::fmt::Display for Dropped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stranger(e) | Self::Peer(e) => write!(f, "{e:#}"),
        }
    }
}

/// Responder side of §3.2, up to and including the first session-key frame.
async fn accept(
    mut sock: TcpStream,
    from: SocketAddrV4,
    key: &DeviceKey,
    own_host_id: &str,
    step: Duration,
) -> Result<Incoming, Dropped> {
    let mut dec = StreamDecoder::new();
    // 1: ClientHello under the device key.
    let payload = async {
        tune(&sock)?;
        let frame = timeout(
            step.min(CLIENT_HELLO_DEADLINE),
            read_frame(&mut sock, &mut dec),
        )
        .await
        .context("no ClientHello within timeout (§3.6)")??;
        ps::open_device_frame(key, &frame).context("first frame (not our device key?)")
    }
    .await
    .map_err(Dropped::Stranger)?;
    accept_rest(sock, dec, from, key, own_host_id, step, &payload)
        .await
        .map_err(Dropped::Peer)
}

/// `accept` after the first frame decrypted under our device key.
async fn accept_rest(
    mut sock: TcpStream,
    mut dec: StreamDecoder,
    from: SocketAddrV4,
    key: &DeviceKey,
    own_host_id: &str,
    step: Duration,
    payload: &[u8],
) -> anyhow::Result<Incoming> {
    let mut rng = OsEntropy;
    let hello = ClientHello::from_bytes(payload).map_err(|e| {
        let what = linflow_proto::message::Envelope::parse(payload)
            .map(|env| format!("{} v{}", env.type_name, env.version))
            .unwrap_or_else(|_| "unparseable".into());
        anyhow!(
            "expected ClientHello, got {what} ({} bytes): {e}",
            payload.len()
        )
    })?;

    // 2: ServerHello.
    let (resp, sh) =
        Responder::on_client_hello(own_host_id, &hello, ResponderParams::random(&mut rng))
            .map_err(|e| anyhow!("ClientHello rejected: {e}"))?;
    sock.write_all(&seal_device_frame(key, &sh.to_bytes(), &mut rng))
        .await?;

    // 3: Promote. It is not bound to the ServerHello (§3.3), so it proves nothing on its own.
    let frame = timeout(step, read_frame(&mut sock, &mut dec))
        .await
        .context("no Promote within timeout")??;
    let payload = ps::open_device_frame(key, &frame).context("Promote frame")?;
    let promote = PromoteConnection::from_bytes(&payload).context("Promote parse")?;
    let est = resp
        .on_promote(&promote)
        .map_err(|e| anyhow!("Promote rejected: {e}"))?;

    // 4: the initiator's first session frame (§5.7 step 1). Decrypting it under the fresh session
    // key is the proof of freshness (local policy, review 2026-12-08 H1).
    let mut session = est.session;
    let frame = timeout(step, read_frame(&mut sock, &mut dec))
        .await
        .context("no session frame after Promote within timeout (replayed handshake?)")??;
    let first = session
        .open(&frame)
        .map_err(|e| anyhow!("first session frame (replayed handshake?): {e}"))?;
    Ok(Incoming {
        from,
        sock,
        dec,
        session,
        peer_host_id: est.peer_host_id,
        first,
    })
}

/// Responder: the handshake is already verified (`accept`); run the steady loop.
async fn run_accepted(
    p: SessionParams,
    inc: Incoming,
    cmds: mpsc::UnboundedReceiver<SessCmd>,
    events: &mpsc::UnboundedSender<(String, SessEvent)>,
) -> anyhow::Result<()> {
    info!(peer = %p.host, from = %inc.from, "session established (peer dialed us)");
    steady(
        p,
        inc.sock,
        inc.dec,
        inc.session,
        inc.peer_host_id,
        Some(inc.first),
        cmds,
        events,
    )
    .await
}

/// Steps 4+ of §3.2, the same for both roles. `first` is a session frame the responder already
/// opened during `accept`.
#[allow(clippy::too_many_arguments)]
async fn steady(
    p: SessionParams,
    sock: TcpStream,
    mut dec: StreamDecoder,
    mut session: ps::Session,
    peer_host_id: String,
    first: Option<Vec<u8>>,
    mut cmds: mpsc::UnboundedReceiver<SessCmd>,
    events: &mpsc::UnboundedSender<(String, SessEvent)>,
) -> anyhow::Result<()> {
    let mut rng = OsEntropy;
    let _ = events.send((p.host.clone(), SessEvent::Up { peer_host_id }));
    // §5.5 [CONFIRMED]: only the initiator sends ClientDeviceConnect; the responder answers it
    // (run.rs). The responder is the role that already opened a first frame in `accept`.
    let initiator = first.is_none();
    if let Some(payload) = first {
        match decode_payload(&payload, &p.key) {
            Ok(pkt) => {
                let _ = events.send((p.host.clone(), SessEvent::Packet(pkt)));
            }
            Err(e) => warn!(peer = %p.host, "dropping malformed session packet: {e}"),
        }
    }

    // 4+: heartbeat immediately and every interval, from an independent timer (§5.2).
    let hb = Duration::from_millis(p.cfg.heartbeat_ms);
    let mut ticker = interval_at(Instant::now(), hb);
    let connect_at = Instant::now() + Duration::from_millis(p.cfg.device_connect_delay_ms);
    let mut device_connect_sent = false;
    let (mut rd, mut wr) = sock.into_split();
    let mut buf = vec![0u8; 8192];

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let f = session.seal(&heartbeat(&p.own_host_id), &mut rng);
                wr.write_all(&f).await?;
                if initiator && !device_connect_sent && Instant::now() >= connect_at {
                    device_connect_sent = true;
                    let cdc = ClientDeviceConnect(DeviceConnect {
                        device: p.key.identity,
                        channel: p.own_channel,
                        host_id: p.own_host_id.clone(),
                    });
                    let outer = wrap_device_data(&cdc, &p.key, p.own_channel, &mut rng);
                    wr.write_all(&session.seal(&outer, &mut rng)).await?;
                    debug!(peer = %p.host, "sent ClientDeviceConnect");
                }
            }
            n = rd.read(&mut buf) => {
                let n = n?;
                if n == 0 {
                    bail!("peer closed the session");
                }
                dec.push(&buf[..n]);
                while let Some(frame) = dec.next_frame()? {
                    // Any decrypt/key/GUID/sequence failure closes (§3.6).
                    let payload = session.open(&frame).map_err(|e| anyhow!("session frame: {e}"))?;
                    match decode_payload(&payload, &p.key) {
                        Ok(pkt) => { let _ = events.send((p.host.clone(), SessEvent::Packet(pkt))); }
                        Err(e) => warn!(peer = %p.host, "dropping malformed session packet: {e}"),
                    }
                }
            }
            cmd = cmds.recv() => match cmd {
                Some(SessCmd::Send(outer)) => {
                    wr.write_all(&session.seal(&outer, &mut rng)).await?;
                }
                Some(SessCmd::Close) | None => {
                    let _ = wr.shutdown().await;
                    return Ok(());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use linflow_proto::device_key::{DeviceIdentifier, DeviceIdentity};

    // Synthetic device (spec §5.9 values; not a real device).
    fn key() -> DeviceKey {
        DeviceKey::derive(
            DeviceIdentity {
                devid: 0x0002_1234,
                serial: 0xDEAD_BEEF,
            },
            &DeviceIdentifier::new([7; 32]),
        )
    }

    /// Drive a genuine initiator against `accept`; returns every byte the initiator sent.
    /// The initiator's side of a finished handshake: its socket, decoder and session.
    type Client = (TcpStream, StreamDecoder, ps::Session);

    async fn genuine(key: &DeviceKey) -> (anyhow::Result<Incoming>, Vec<u8>) {
        let (res, sent, _) = genuine_client(key).await;
        (res, sent)
    }

    async fn genuine_client(key: &DeviceKey) -> (anyhow::Result<Incoming>, Vec<u8>, Client) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let client = async {
            let mut rng = OsEntropy;
            let mut sent = Vec::new();
            let mut s = TcpStream::connect(addr).await.unwrap();
            let (init, hello) = Initiator::start("hostA", InitiatorParams::random(&mut rng));
            let f = seal_device_frame(key, &hello.to_bytes(), &mut rng);
            s.write_all(&f).await.unwrap();
            sent.extend_from_slice(&f);
            let mut dec = StreamDecoder::new();
            let frame = read_frame(&mut s, &mut dec).await.unwrap();
            let sh = ServerHello::from_bytes(&ps::open_device_frame(key, &frame).unwrap()).unwrap();
            let (mut est, promote) = init.on_server_hello(&sh).unwrap();
            let f = seal_device_frame(key, &promote.to_bytes(), &mut rng);
            s.write_all(&f).await.unwrap();
            sent.extend_from_slice(&f);
            let f = est.session.seal(&heartbeat("hostA"), &mut rng);
            s.write_all(&f).await.unwrap();
            sent.extend_from_slice(&f);
            (s, sent, dec, est.session)
        };
        let server = async {
            let (sock, SocketAddr::V4(from)) = l.accept().await.unwrap() else {
                unreachable!()
            };
            accept(sock, from, key, "hostB", Duration::from_secs(2))
                .await
                .map_err(|e| anyhow!("{e}"))
        };
        let (res, (s, sent, dec, session)) = tokio::join!(server, client);
        (res, sent, (s, dec, session))
    }

    #[tokio::test]
    async fn sec_3_2_responder_accepts_genuine_initiator_after_first_frame() {
        let key = key();
        let (res, _) = genuine(&key).await;
        let inc = res.unwrap();
        assert_eq!(inc.peer_host_id, "hostA");
        assert!(matches!(
            decode_payload(&inc.first, &key).unwrap(),
            SessionPacket::Heartbeat(_)
        ));
    }

    /// Review 2026-12-08 M6, spec §5.5: as the responder we never send ClientDeviceConnect
    /// (we answer the initiator's with ServerDeviceConnect in run.rs); we do send heartbeats.
    #[tokio::test]
    async fn sec_5_5_responder_sends_no_client_device_connect() {
        let key = Arc::new(key());
        let (res, _, (mut s, mut dec, mut session)) = genuine_client(&key).await;
        let inc = res.unwrap();
        let cfg = SessionConfig {
            heartbeat_ms: 20,
            device_connect_delay_ms: 0,
            ..SessionConfig::default()
        };
        let p = SessionParams {
            host: "hostA".into(),
            addr: Ipv4Addr::LOCALHOST,
            key: key.clone(),
            own_host_id: "hostB".into(),
            own_channel: 1,
            cfg,
        };
        let (_cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(run(p, Some(inc), cmd_rx, ev_tx));
        let mut heartbeats = 0;
        let end = Instant::now() + Duration::from_millis(300);
        while let Ok(Ok(frame)) = tokio::time::timeout_at(end, read_frame(&mut s, &mut dec)).await {
            match decode_payload(&session.open(&frame).unwrap(), &key).unwrap() {
                SessionPacket::Heartbeat(_) => heartbeats += 1,
                other => panic!("responder sent {other:?}"),
            }
        }
        assert!(heartbeats >= 3, "heartbeats: {heartbeats}");
        task.abort();
    }

    /// Review 2026-12-08 L4: a session task that panics still reports `Down`.
    #[tokio::test]
    async fn review_l4_panicking_session_still_reports_down() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let _guard = DownGuard {
                host: "hostA".into(),
                events: tx,
                reason: None,
            };
            panic!("simulated");
        });
        assert!(task.await.is_err());
        let (host, ev) = rx.recv().await.unwrap();
        assert_eq!(host, "hostA");
        assert!(matches!(ev, SessEvent::Down(r) if r.contains("panicked")));
    }

    /// Review 2026-12-08 H1: replaying a captured ClientHello, Promote and first session frame
    /// must not yield a session (the replayed frame is under the old session key).
    #[tokio::test]
    async fn review_h1_replayed_handshake_is_rejected() {
        let key = key();
        let (_, captured) = genuine(&key).await;
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let attacker = async {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(&captured).await.unwrap();
            s
        };
        let server = async {
            let (sock, SocketAddr::V4(from)) = l.accept().await.unwrap() else {
                unreachable!()
            };
            accept(sock, from, &key, "hostB", Duration::from_millis(500)).await
        };
        let (res, _s) = tokio::join!(server, attacker);
        let err = format!("{:#}", res.err().expect("replay must be rejected"));
        assert!(err.contains("replayed handshake"), "{err}");
    }

    /// Replaying only ClientHello + Promote (no session frame) times out without a session.
    #[tokio::test]
    async fn review_h1_handshake_without_session_frame_is_rejected() {
        let key = key();
        let (_, captured) = genuine(&key).await;
        // Drop the third frame: keep the first two device frames only.
        let mut dec = StreamDecoder::new();
        dec.push(&captured);
        let a = dec.next_frame().unwrap().unwrap();
        let b = dec.next_frame().unwrap().unwrap();
        let two = [a, b].concat();
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let attacker = async {
            let mut s = TcpStream::connect(addr).await.unwrap();
            s.write_all(&two).await.unwrap();
            s
        };
        let server = async {
            let (sock, SocketAddr::V4(from)) = l.accept().await.unwrap() else {
                unreachable!()
            };
            accept(sock, from, &key, "hostB", Duration::from_millis(300)).await
        };
        let (res, _s) = tokio::join!(server, attacker);
        let err = format!("{:#}", res.err().expect("must be rejected"));
        assert!(err.contains("no session frame after Promote"), "{err}");
    }
    /// Review 2026-12-08 M3: in-flight handshakes are capped per source and in total, and a
    /// finished handshake frees its slot.
    #[test]
    fn review_m3_handshake_slots_are_capped() {
        let slots = Arc::new(Semaphore::new(MAX_HANDSHAKES));
        let per_ip: PerIp = Arc::default();
        let a = Ipv4Addr::new(192, 0, 2, 1);
        let held: Vec<Slot> = (0..MAX_HANDSHAKES_PER_IP)
            .map(|_| Slot::take(&slots, &per_ip, a).unwrap())
            .collect();
        assert!(Slot::take(&slots, &per_ip, a).is_none(), "per-address cap");
        drop(held);
        assert!(Slot::take(&slots, &per_ip, a).is_some(), "slots come back");
        let many: Vec<Slot> = (0..MAX_HANDSHAKES)
            .map(|i| Slot::take(&slots, &per_ip, Ipv4Addr::new(10, 0, 0, i as u8)).unwrap())
            .collect();
        assert!(Slot::take(&slots, &per_ip, a).is_none(), "global cap");
        assert_eq!(many.len(), MAX_HANDSHAKES);
    }
}
