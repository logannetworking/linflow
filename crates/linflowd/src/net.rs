// SPDX-License-Identifier: GPL-3.0-or-later
//! UDP discovery sockets (spec §4.1): listen on 59870 and 59871 with broadcast enabled; send
//! from an ephemeral port to the fixed ports.

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket as StdUdp};
use std::sync::Arc;

use anyhow::Context;
use linflow_proto::packets::{PORT_DISCOVERY_BROADCAST, PORT_DISCOVERY_UNICAST};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::warn;

#[derive(Debug)]
pub struct Datagram {
    pub from: SocketAddrV4,
    pub local_port: u16,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Discovery {
    send: Arc<UdpSocket>,
    interface: Option<String>,
}

fn bind(port: u16) -> anyhow::Result<UdpSocket> {
    let s = StdUdp::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))
        .with_context(|| format!("bind UDP {port}"))?;
    s.set_broadcast(true)?;
    s.set_nonblocking(true)?;
    Ok(UdpSocket::from_std(s)?)
}

impl Discovery {
    /// Bind both listening ports; forward received datagrams to `tx`.
    pub fn start(
        interface: Option<String>,
        tx: mpsc::UnboundedSender<Datagram>,
    ) -> anyhow::Result<Self> {
        for port in [PORT_DISCOVERY_BROADCAST, PORT_DISCOVERY_UNICAST] {
            let sock = bind(port)?;
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 70_000];
                loop {
                    match sock.recv_from(&mut buf).await {
                        Ok((n, std::net::SocketAddr::V4(from))) => {
                            let d = Datagram {
                                from,
                                local_port: port,
                                bytes: buf[..n].to_vec(),
                            };
                            if tx.send(d).is_err() {
                                return;
                            }
                        }
                        Ok(_) => {}
                        Err(e) => warn!(port, "UDP receive: {e}"),
                    }
                }
            });
        }
        Ok(Self {
            send: Arc::new(bind(0)?),
            interface,
        })
    }

    pub async fn send_to(&self, to: SocketAddrV4, bytes: &[u8]) {
        if let Err(e) = self.send.send_to(bytes, to).await {
            warn!(%to, "UDP send: {e}");
        }
    }

    pub async fn broadcast(&self, port: u16, bytes: &[u8]) {
        for b in broadcast_addrs(self.interface.as_deref()) {
            self.send_to(SocketAddrV4::new(b, port), bytes).await;
        }
    }
}

/// Directed broadcast addresses of up, non-loopback IPv4 interfaces (§4.1).
pub fn broadcast_addrs(only: Option<&str>) -> Vec<Ipv4Addr> {
    let mut out: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter(|i| only.is_none_or(|n| i.name == n))
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) => v4.broadcast.or_else(|| {
                let ip = u32::from(v4.ip);
                let mask = u32::from(v4.netmask);
                Some(Ipv4Addr::from(ip | !mask))
            }),
            _ => None,
        })
        .filter(|b| !b.is_loopback() && *b != Ipv4Addr::BROADCAST)
        .collect();
    out.sort();
    out.dedup();
    out
}
