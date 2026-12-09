// SPDX-License-Identifier: GPL-3.0-or-later
//! One session, dialed (initiator) or accepted (responder), spec ch. 3, §5.7. A single task owns the `Session`, so
//! sequence numbers are assigned and sent atomically (§2.3).

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::Arc;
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
use tokio::sync::mpsc;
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
    accepted: Option<Hello>,
    cmds: mpsc::UnboundedReceiver<SessCmd>,
    events: mpsc::UnboundedSender<(String, SessEvent)>,
) {
    let host = p.host.clone();
    let res = match accepted {
        None => run_inner(p, cmds, &events).await,
        Some(h) => run_accepted(p, h, cmds, &events).await,
    };
    let reason = match res {
        Ok(()) => CLOSED.to_owned(),
        Err(e) => format!("{e:#}"),
    };
    let _ = events.send((host, SessEvent::Down(reason)));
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
    sock.set_nodelay(true)?;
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
    steady(p, sock, dec, est.session, est.peer_host_id, cmds, events).await
}

/// A connection accepted on TCP 59869 whose ClientHello decrypted and parsed (§3.2 step 1).
pub struct Hello {
    pub from: SocketAddrV4,
    pub sock: TcpStream,
    pub dec: StreamDecoder,
    pub hello: ClientHello,
}

/// Listen on TCP 59869 (spec §3.1, §8.5: optional for a client; [OPEN] against native peers).
/// Each accepted connection must send a ClientHello under the device key within the hello
/// timeout; it is then handed to `hellos`. Everything else is logged and closed.
pub async fn listen(
    key: Arc<DeviceKey>,
    hello_timeout_ms: u64,
    hellos: mpsc::UnboundedSender<Hello>,
) -> anyhow::Result<()> {
    let l = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT_SESSION))
        .await
        .with_context(|| format!("binding TCP {PORT_SESSION}"))?;
    info!(
        port = PORT_SESSION,
        "listening for incoming sessions (§8.5 [OPEN])"
    );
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
            info!(%from, "incoming TCP connection");
            let key = key.clone();
            let hellos = hellos.clone();
            tokio::spawn(async move {
                match timeout(
                    Duration::from_millis(hello_timeout_ms),
                    read_client_hello(sock, from, &key),
                )
                .await
                {
                    Ok(Ok(h)) => {
                        let _ = hellos.send(h);
                    }
                    Ok(Err(e)) => info!(%from, "incoming connection dropped: {e:#}"),
                    Err(_) => {
                        info!(%from, "incoming connection dropped: no ClientHello within timeout (§3.6)")
                    }
                }
            });
        }
    });
    Ok(())
}

async fn read_client_hello(
    mut sock: TcpStream,
    from: SocketAddrV4,
    key: &DeviceKey,
) -> anyhow::Result<Hello> {
    sock.set_nodelay(true)?;
    let mut dec = StreamDecoder::new();
    let frame = read_frame(&mut sock, &mut dec).await?;
    let payload =
        ps::open_device_frame(key, &frame).context("first frame (not our device key?)")?;
    let hello = ClientHello::from_bytes(&payload).map_err(|e| {
        let what = linflow_proto::message::Envelope::parse(&payload)
            .map(|env| format!("{} v{}", env.type_name, env.version))
            .unwrap_or_else(|_| "unparseable".into());
        anyhow!(
            "expected ClientHello, got {what} ({} bytes): {e}",
            payload.len()
        )
    })?;
    Ok(Hello {
        from,
        sock,
        dec,
        hello,
    })
}

/// Responder side of §3.2: ServerHello, then wait for Promote, then the steady loop.
async fn run_accepted(
    p: SessionParams,
    h: Hello,
    cmds: mpsc::UnboundedReceiver<SessCmd>,
    events: &mpsc::UnboundedSender<(String, SessEvent)>,
) -> anyhow::Result<()> {
    let mut rng = OsEntropy;
    let Hello {
        mut sock,
        mut dec,
        hello,
        from,
    } = h;
    let (resp, sh) =
        Responder::on_client_hello(&p.own_host_id, &hello, ResponderParams::random(&mut rng))
            .map_err(|e| anyhow!("ClientHello rejected: {e}"))?;
    sock.write_all(&seal_device_frame(&p.key, &sh.to_bytes(), &mut rng))
        .await?;
    let frame = timeout(
        Duration::from_millis(p.cfg.hello_timeout_ms),
        read_frame(&mut sock, &mut dec),
    )
    .await
    .context("no Promote within timeout")??;
    let payload = ps::open_device_frame(&p.key, &frame).context("Promote frame")?;
    let promote = PromoteConnection::from_bytes(&payload).context("Promote parse")?;
    let est = resp
        .on_promote(&promote)
        .map_err(|e| anyhow!("Promote rejected: {e}"))?;
    info!(peer = %p.host, %from, "session established (peer dialed us)");
    steady(p, sock, dec, est.session, est.peer_host_id, cmds, events).await
}

/// Steps 4+ of §3.2, the same for both roles.
async fn steady(
    p: SessionParams,
    sock: TcpStream,
    mut dec: StreamDecoder,
    mut session: ps::Session,
    peer_host_id: String,
    mut cmds: mpsc::UnboundedReceiver<SessCmd>,
    events: &mpsc::UnboundedSender<(String, SessEvent)>,
) -> anyhow::Result<()> {
    let mut rng = OsEntropy;
    let _ = events.send((p.host.clone(), SessEvent::Up { peer_host_id }));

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
                if !device_connect_sent && Instant::now() >= connect_at {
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
