// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! UDP discovery sockets (spec §4.1): listen on 59870 and 59871 with broadcast enabled; send
//! from an ephemeral port to the fixed ports.

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket as StdUdp};
use std::sync::{Arc, RwLock};

use anyhow::Context;
use linflow_proto::device_key::KeyId;
use linflow_proto::frame::FrameHeader;
use linflow_proto::packets::{PORT_DISCOVERY_BROADCAST, PORT_DISCOVERY_UNICAST};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::{debug, warn};

/// Local policy (review 2026-12-08 H2): at most this many datagrams wait for the main loop;
/// more are dropped. Discovery repeats every few seconds, so a drop costs little.
pub const QUEUE: usize = 256;

/// What the receive tasks let through, checked before anything is copied (review 2026-12-08
/// H2; local policy). A datagram must be exactly one frame (§2.3, §4.2) and either carry an
/// accepted key id or come from a known peer's address, so that a peer on another device can
/// still be reported (§7.3). With no key accepted yet, everything is dropped.
#[derive(Debug, Default)]
pub struct Filter {
    sets: RwLock<FilterSets>,
}

#[derive(Debug, Default)]
struct FilterSets {
    /// Diagnostics (`linflowd listen`): admit every well-formed frame.
    any_key: bool,
    keys: HashSet<KeyId>,
    peer_ips: HashSet<Ipv4Addr>,
}

impl Filter {
    /// A filter for the `listen` diagnostic, which shows frames under unknown key ids too.
    pub fn any_key() -> Self {
        Self {
            sets: RwLock::new(FilterSets {
                any_key: true,
                ..Default::default()
            }),
        }
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, FilterSets> {
        self.sets.write().unwrap_or_else(|p| p.into_inner())
    }

    pub fn set_keys(&self, keys: impl IntoIterator<Item = KeyId>) {
        self.write().keys = keys.into_iter().collect();
    }

    pub fn set_peer_ips(&self, ips: impl IntoIterator<Item = Ipv4Addr>) {
        self.write().peer_ips = ips.into_iter().collect();
    }

    pub fn admits(&self, bytes: &[u8], from: Ipv4Addr) -> bool {
        let Ok(Some(h)) = FrameHeader::peek(bytes) else {
            return false;
        };
        if h.total_len() != bytes.len() {
            return false;
        }
        let s = self.sets.read().unwrap_or_else(|p| p.into_inner());
        s.any_key || s.keys.contains(&h.key_id) || s.peer_ips.contains(&from)
    }
}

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
    /// Bind both listening ports; forward datagrams that `filter` admits to `tx`.
    pub fn start(
        interface: Option<String>,
        filter: Arc<Filter>,
        tx: mpsc::Sender<Datagram>,
    ) -> anyhow::Result<Self> {
        for port in [PORT_DISCOVERY_BROADCAST, PORT_DISCOVERY_UNICAST] {
            let sock = bind(port)?;
            let tx = tx.clone();
            let filter = filter.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 70_000];
                let mut dropped: u64 = 0;
                loop {
                    match sock.recv_from(&mut buf).await {
                        Ok((n, std::net::SocketAddr::V4(from))) => {
                            let Some(bytes) = buf.get(..n) else { continue };
                            if !filter.admits(bytes, *from.ip()) {
                                continue;
                            }
                            let d = Datagram {
                                from,
                                local_port: port,
                                bytes: bytes.to_vec(),
                            };
                            match tx.try_send(d) {
                                Ok(()) => {}
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    dropped += 1;
                                    if dropped.is_power_of_two() {
                                        debug!(port, dropped, "discovery queue full; dropping");
                                    }
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => return,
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use linflow_proto::device_key::{DeviceIdentifier, DeviceIdentity, DeviceKey};
    use linflow_proto::entropy::OsEntropy;
    use linflow_proto::session::seal_device_frame;

    // Synthetic devices (spec §5.9 identity; not real).
    fn key(serial: u32) -> DeviceKey {
        DeviceKey::derive(
            DeviceIdentity {
                devid: 0x0002_1234,
                serial,
            },
            &DeviceIdentifier::new([7; 32]),
        )
    }

    const PEER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 10);
    const STRANGER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 99);

    #[test]
    fn review_h2_filter_admits_only_exact_frames_under_accepted_keys() {
        let ours = key(0xDEAD_BEEF);
        let other = key(0x0BAD_F00D);
        let f = seal_device_frame(&ours, b"payload", &mut OsEntropy);
        let g = seal_device_frame(&other, b"payload", &mut OsEntropy);
        let filter = Filter::default();

        // No key known yet (waiting for the device): nothing gets through.
        assert!(!filter.admits(&f, STRANGER));

        filter.set_keys([ours.key_id]);
        assert!(filter.admits(&f, STRANGER));
        assert!(!filter.admits(&g, STRANGER));
        // Exactly one frame per datagram (§4.2): truncated or trailing bytes are dropped.
        assert!(!filter.admits(&f[..f.len() - 1], STRANGER));
        assert!(!filter.admits(&[f.clone(), vec![0]].concat(), STRANGER));
        assert!(!filter.admits(&[0u8; 10], STRANGER));

        // A known peer under another key still reaches the §7.3 report.
        filter.set_peer_ips([PEER]);
        assert!(filter.admits(&g, PEER));
        assert!(!filter.admits(&g, STRANGER));
        assert!(Filter::any_key().admits(&g, STRANGER));
    }
}
