// SPDX-License-Identifier: GPL-3.0-or-later
//! One outbound session (initiator, spec ch. 3, §5.7). A single task owns the `Session`, so
//! sequence numbers are assigned and sent atomically (§2.3).

use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, anyhow, bail};
use linflow_proto::device_key::DeviceKey;
use linflow_proto::entropy::OsEntropy;
use linflow_proto::frame::StreamDecoder;
use linflow_proto::handshake::{Initiator, InitiatorParams, ServerHello};
use linflow_proto::message::Message;
use linflow_proto::packets::{ClientDeviceConnect, DeviceConnect, Heartbeat, PORT_SESSION};
use linflow_proto::session::{
    self as ps, SessionPacket, decode_payload, seal_device_frame, wrap_device_data,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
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
    cmds: mpsc::UnboundedReceiver<SessCmd>,
    events: mpsc::UnboundedSender<(String, SessEvent)>,
) {
    let host = p.host.clone();
    let reason = match run_inner(p, cmds, &events).await {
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
    mut cmds: mpsc::UnboundedReceiver<SessCmd>,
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
    let mut session = est.session;
    info!(peer = %p.host, responder = %est.peer_host_id, "session established");
    let _ = events.send((
        p.host.clone(),
        SessEvent::Up {
            peer_host_id: est.peer_host_id,
        },
    ));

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
