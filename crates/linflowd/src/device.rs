// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Device manager: owns all HID++ handles on one blocking thread (spec ch. 7).
//! The identifier never leaves this module: only the derived `DeviceKey` does.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use linflow_hidpp::call::FEATURE_HOSTS_INFO;
use linflow_hidpp::enumerate::{Candidate, find_change_host_devices, find_flow_devices};
use linflow_hidpp::{
    Device, HidppError, Hidraw, HostInfo, HostOs, NameWrite, ShorterName, SlotLabel,
};
use linflow_proto::device_key::{DeviceIdentifier, DeviceIdentity, DeviceKey, KeyId};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, trace, warn};

use crate::config::DeviceConfig;
use crate::keyboards::{self, KIND_KEYBOARD, SeenKeyboard};

/// A Flow-capable device found on this host, with its derived key.
#[derive(Debug, Clone)]
pub struct Found {
    pub node: PathBuf,
    pub device_index: u8,
    pub name: String,
    pub identity: DeviceIdentity,
    pub key: Arc<DeviceKey>,
    pub fingerprint: String,
    pub host_info: HostInfo,
    /// Alternative identities from other model-id words (§7.3 [OPEN]); tried if the primary
    /// key_id never matches discovery traffic.
    pub alt_keys: Vec<Arc<DeviceKey>>,
}

type Reply<T> = oneshot::Sender<anyhow::Result<T>>;

enum Cmd {
    Scan(Reply<Vec<Found>>),
    Select {
        identity: DeviceIdentity,
        reply: Reply<()>,
    },
    HostInfo(Reply<HostInfo>),
    Switch {
        channel: u8,
        keyboard: Option<(DeviceIdentity, u8)>,
        reply: Reply<()>,
    },
    SetName(String, ShorterName, Reply<NameWrite>),
    KeyboardSlot(DeviceIdentity, bool, Reply<Option<u8>>),
    SetOs(HostOs, Reply<bool>),
    SlotLabels(Reply<Vec<SlotLabel>>),
    Keyboards(Reply<Vec<SeenKeyboard>>),
}

/// Cheap, cloneable handle to the device thread.
#[derive(Debug, Clone)]
pub struct DeviceManager {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl DeviceManager {
    pub fn spawn(cfg: DeviceConfig) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        std::thread::Builder::new()
            .name("linflow-hidpp".into())
            .spawn(move || Worker::new(cfg).run(rx))
            .map(|_| ())
            .unwrap_or_else(|e| warn!("cannot spawn device thread: {e}"));
        Self { tx }
    }

    async fn ask<T>(&self, f: impl FnOnce(Reply<T>) -> Cmd) -> anyhow::Result<T> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .send(f(tx))
            .map_err(|_| anyhow!("device thread gone"))?;
        rx.await
            .map_err(|_| anyhow!("device thread dropped reply"))?
    }

    /// Enumerate Flow-capable devices currently on this host and derive their keys.
    pub async fn scan(&self) -> anyhow::Result<Vec<Found>> {
        self.ask(Cmd::Scan).await
    }

    /// Choose the shared pointing device; resolves its 0x1814 index for the hot path.
    pub async fn select(&self, identity: DeviceIdentity) -> anyhow::Result<()> {
        self.ask(|reply| Cmd::Select { identity, reply }).await
    }

    /// 0x1814 fn 0 on the selected device. Success ⇒ the device is on this host.
    pub async fn host_info(&self) -> anyhow::Result<HostInfo> {
        self.ask(Cmd::HostInfo).await
    }

    /// Flow out: switch the mouse, then the linked keyboard (§6.5.2 step 4, §7.7).
    pub async fn switch(
        &self,
        channel: u8,
        keyboard: Option<(DeviceIdentity, u8)>,
    ) -> anyhow::Result<()> {
        self.ask(|reply| Cmd::Switch {
            channel,
            keyboard,
            reply,
        })
        .await
    }

    /// The linked keyboard's current slot, if it is on this host now (0x1814 fn 0).
    /// `force` probes even if the keyboard was not found recently.
    pub async fn keyboard_slot(
        &self,
        kb: DeviceIdentity,
        force: bool,
    ) -> anyhow::Result<Option<u8>> {
        self.ask(|reply| Cmd::KeyboardSlot(kb, force, reply)).await
    }

    /// Write our OS record to our own slot on the shared device (idempotent).
    pub async fn set_slot_os(&self, os: HostOs) -> anyhow::Result<bool> {
        self.ask(|reply| Cmd::SetOs(os, reply)).await
    }

    /// Name and OS of every slot on the shared device (0x1815 reads only, §7.6). Works only
    /// while the device is on this host.
    pub async fn slot_labels(&self) -> anyhow::Result<Vec<SlotLabel>> {
        self.ask(Cmd::SlotLabels).await
    }

    /// Every keyboard on this computer now, with the §7.7.1 listing test applied. Slow (probes
    /// each receiver index): run from maintenance or on request only.
    pub async fn keyboards(&self) -> anyhow::Result<Vec<SeenKeyboard>> {
        self.ask(Cmd::Keyboards).await
    }

    pub async fn set_slot_name(
        &self,
        name: String,
        shorter: ShorterName,
    ) -> anyhow::Result<NameWrite> {
        self.ask(|reply| Cmd::SetName(name, shorter, reply)).await
    }
}

struct Handle {
    candidate: Candidate,
    identity: DeviceIdentity,
    dev: Device<Hidraw>,
}

struct Worker {
    cfg: DeviceConfig,
    handles: Vec<Handle>,
    selected: Option<DeviceIdentity>,
    /// The last keyboard search that found nothing (review L3: the probe is slow).
    kb_miss: Option<(DeviceIdentity, std::time::Instant)>,
}

/// Local policy (review L3): after a miss, don't probe for the linked keyboard again this soon
/// unless it is active on this host.
const KB_MISS_HOLD: Duration = Duration::from_secs(60);

impl Worker {
    fn new(cfg: DeviceConfig) -> Self {
        Self {
            cfg,
            handles: Vec::new(),
            selected: None,
            kb_miss: None,
        }
    }

    fn run(mut self, mut rx: mpsc::UnboundedReceiver<Cmd>) {
        while let Some(cmd) = rx.blocking_recv() {
            match cmd {
                Cmd::Scan(r) => {
                    let _ = r.send(self.scan());
                }
                Cmd::Select { identity, reply } => {
                    self.selected = Some(identity);
                    let res = self
                        .mouse()
                        .and_then(|h| h.dev.prepare_switch().map_err(Into::into));
                    let _ = reply.send(res);
                }
                Cmd::HostInfo(r) => {
                    let _ = r.send(self.host_info());
                }
                Cmd::Switch {
                    channel,
                    keyboard,
                    reply,
                } => {
                    let _ = reply.send(self.switch(channel, keyboard));
                }
                Cmd::KeyboardSlot(kb, force, r) => {
                    let _ = r.send(Ok(self.keyboard_slot(kb, force)));
                }
                Cmd::SetOs(os, r) => {
                    let res = self.slot_call("slot OS", |d| d.set_host_os(os));
                    let _ = r.send(res);
                }
                Cmd::SlotLabels(r) => {
                    let res = self.slot_call("slot labels", |d| {
                        d.host_slots().and_then(|s| {
                            // No slots means a reply from somewhere else: treat as a failure.
                            if s.is_empty() {
                                Err(HidppError::ShortReply)
                            } else {
                                Ok(s)
                            }
                        })
                    });
                    let _ = r.send(res);
                }
                Cmd::Keyboards(r) => {
                    let _ = r.send(Ok(self.keyboards()));
                }
                Cmd::SetName(name, shorter, r) => {
                    let res = self.slot_call("slot name", |d| d.set_host_name(&name, shorter));
                    let _ = r.send(res);
                }
            }
        }
    }

    fn scan(&mut self) -> anyhow::Result<Vec<Found>> {
        let mut found = Vec::new();
        let mut handles = Vec::new();
        for c in find_flow_devices() {
            if self.cfg.hidraw.as_ref().is_some_and(|p| *p != c.node.path) {
                continue;
            }
            if self.cfg.device_index.is_some_and(|i| i != c.device_index) {
                continue;
            }
            match read_one(&c) {
                Ok((f, h)) => {
                    info!(
                        node = %f.node.display(),
                        index = f.device_index,
                        devid = format_args!("{:#010x}", f.identity.devid),
                        serial = format_args!("{:#010x}", f.identity.serial),
                        key_id = ?f.key.key_id,
                        slot = f.host_info.current_host,
                        "found Flow-capable device"
                    );
                    found.push(f);
                    handles.push(h);
                }
                Err(e) => {
                    debug!(node = %c.node.path.display(), index = c.device_index, "skip: {e:#}")
                }
            }
        }
        // Keep handles for devices found now; retain old ones whose device is off-host.
        for old in self.handles.drain(..) {
            if !handles.iter().any(|h: &Handle| h.identity == old.identity) {
                handles.push(old);
            }
        }
        self.handles = handles;
        Ok(found)
    }

    /// Spec §7.7.1: local keyboards (0x0005 type 0) with their slots' bus types. The shared
    /// mouse is skipped.
    fn keyboards(&mut self) -> Vec<SeenKeyboard> {
        let mouse = self
            .selected
            .and_then(|id| self.handles.iter().find(|h| h.identity == id))
            .map(|h| h.candidate.clone());
        let mut out = Vec::new();
        for c in find_change_host_devices() {
            if mouse.as_ref() == Some(&c) {
                continue;
            }
            let Ok(t) = Hidraw::open(&c.node.path) else {
                continue;
            };
            let mut dev = Device::new(t, c.device_index);
            dev.set_timeout(Duration::from_millis(500));
            let Ok(fw) = dev.firmware_info() else {
                continue;
            };
            if dev.device_kind().ok() != Some(KIND_KEYBOARD) {
                continue;
            }
            let id = DeviceIdentity::from_firmware(fw.transport, fw.wpid(), fw.unit_id);
            let name = dev.device_name().unwrap_or_default();
            let current = dev.host_info().ok().map(|i| i.current_host);
            let buses = dev.host_buses().unwrap_or_default();
            let eligible = current.is_some_and(|cur| keyboards::eligible(id.devid, &buses, cur));
            debug!(
                %name,
                devid = format_args!("{:#x}", id.devid),
                eligible,
                ?buses,
                "keyboard seen (§7.7.1)"
            );
            out.push(SeenKeyboard {
                devid: id.devid,
                serial: id.serial,
                name,
                eligible,
                our_slot: current,
            });
        }
        out
    }

    fn mouse(&mut self) -> anyhow::Result<&mut Handle> {
        let id = self.selected.context("no device selected")?;
        self.handles
            .iter_mut()
            .find(|h| h.identity == id)
            .context("selected device has no handle")
    }

    /// A 0x1815 call on the mouse. On failure, log where it went (device and feature index,
    /// not secret), forget cached feature indices (§7.2) and retry once.
    fn slot_call<T>(
        &mut self,
        what: &str,
        mut f: impl FnMut(&mut Device<Hidraw>) -> Result<T, HidppError>,
    ) -> anyhow::Result<T> {
        let h = self.mouse()?;
        match f(&mut h.dev) {
            Ok(v) => Ok(v),
            Err(e) => {
                debug!(
                    what,
                    device_index = h.dev.device_index(),
                    node = %h.candidate.node.path.display(),
                    feature_1815 = ?h.dev.cached_feature_index(FEATURE_HOSTS_INFO),
                    "0x1815 call failed ({e}); clearing feature cache and retrying"
                );
                h.dev.clear_feature_cache();
                // Keep the switch hot path a single write.
                let _ = h.dev.prepare_switch();
                let res = f(&mut h.dev);
                debug!(
                    what,
                    feature_1815 = ?h.dev.cached_feature_index(FEATURE_HOSTS_INFO),
                    ok = res.is_ok(),
                    "0x1815 retry"
                );
                res.map_err(Into::into)
            }
        }
    }

    fn host_info(&mut self) -> anyhow::Result<HostInfo> {
        let h = self.mouse()?;
        match h.dev.host_info() {
            Ok(i) => Ok(i),
            Err(e) => {
                // Stale handle? Reopen once (§7.5.2).
                reopen(h);
                Err(e.into())
            }
        }
    }

    fn switch(
        &mut self,
        channel: u8,
        keyboard: Option<(DeviceIdentity, u8)>,
    ) -> anyhow::Result<()> {
        let mouse = self.mouse()?;
        if let Err(e) = mouse.dev.set_current_host(channel) {
            reopen(mouse);
            bail!("mouse switch failed: {e}");
        }
        if let Some((kb_id, kb_channel)) = keyboard {
            if !self.handles.iter().any(|h| h.identity == kb_id) {
                self.find_keyboard(kb_id);
            }
            match self.handles.iter_mut().find(|h| h.identity == kb_id) {
                Some(kb) => {
                    if kb.dev.prepare_switch().is_ok() {
                        if let Err(e) = kb.dev.set_current_host(kb_channel) {
                            warn!("keyboard switch failed: {e}");
                        }
                    } else {
                        warn!("linked keyboard not reachable on this host");
                    }
                }
                None => debug!("linked keyboard not found among local devices"),
            }
        }
        Ok(())
    }

    /// The linked keyboard's current slot, if it answers on this host now.
    fn keyboard_slot(&mut self, kb_id: DeviceIdentity, force: bool) -> Option<u8> {
        if !self.handles.iter().any(|h| h.identity == kb_id) {
            let recent_miss = self
                .kb_miss
                .is_some_and(|(id, t)| id == kb_id && t.elapsed() < KB_MISS_HOLD);
            if recent_miss && !force {
                return None;
            }
            self.find_keyboard(kb_id);
            if !self.handles.iter().any(|h| h.identity == kb_id) {
                self.kb_miss = Some((kb_id, std::time::Instant::now()));
                return None;
            }
            self.kb_miss = None;
        }
        let kb = self.handles.iter_mut().find(|h| h.identity == kb_id)?;
        kb.dev.host_info().ok().map(|i| i.current_host)
    }

    /// Find the linked keyboard among Easy-Switch devices on this host (it need not be
    /// Flow-capable, §7.7) by the identity the arrangement names, and keep a handle to it.
    fn find_keyboard(&mut self, kb_id: DeviceIdentity) {
        for c in find_change_host_devices() {
            if self.handles.iter().any(|h| h.candidate == c) {
                continue;
            }
            let Ok(t) = Hidraw::open(&c.node.path) else {
                continue;
            };
            let mut dev = Device::new(t, c.device_index);
            dev.set_timeout(Duration::from_millis(500));
            let Ok(fw) = dev.firmware_info() else {
                continue;
            };
            let identity = DeviceIdentity::from_firmware(fw.transport, fw.wpid(), fw.unit_id);
            if identity != kb_id {
                continue;
            }
            if dev.prepare_switch().is_ok() {
                info!(index = c.device_index, "linked keyboard found");
                self.handles.push(Handle {
                    candidate: c,
                    identity,
                    dev,
                });
                return;
            }
        }
        trace!(
            devid = format_args!("{:#010x}", kb_id.devid),
            "linked keyboard not on this host"
        );
    }
}

fn reopen(h: &mut Handle) {
    if let Ok(t) = Hidraw::open(&h.candidate.node.path) {
        h.dev = Device::new(t, h.candidate.device_index);
        let _ = h.dev.prepare_switch();
    }
}

fn read_one(c: &Candidate) -> anyhow::Result<(Found, Handle)> {
    let t = Hidraw::open(&c.node.path)?;
    let mut dev = Device::new(t, c.device_index);
    dev.set_timeout(Duration::from_millis(500));
    let fw = dev.firmware_info()?;
    let ident = DeviceIdentifier::from_ref(&*dev.crypto_identifier()?);
    let host_info = dev.host_info()?;
    dev.prepare_switch()?;
    let identity = DeviceIdentity::from_firmware(fw.transport, fw.wpid(), fw.unit_id);
    let key = Arc::new(DeviceKey::derive(identity, &ident));
    let alt_keys = fw.model_ids[1..]
        .iter()
        .filter(|w| **w != 0 && **w != fw.wpid())
        .map(|w| {
            Arc::new(DeviceKey::derive(
                DeviceIdentity::from_firmware(fw.transport, *w, fw.unit_id),
                &ident,
            ))
        })
        .collect();
    let found = Found {
        node: c.node.path.clone(),
        device_index: c.device_index,
        name: c.node.name.clone(),
        identity,
        key,
        fingerprint: ident.fingerprint(),
        host_info,
        alt_keys,
    };
    Ok((
        found,
        Handle {
            candidate: c.clone(),
            identity,
            dev,
        },
    ))
}

/// Pick the key whose id matches; used to confirm the device choice from discovery (§7.3).
pub fn key_for(found: &[Found], key_id: &KeyId) -> Option<(usize, Arc<DeviceKey>)> {
    found.iter().enumerate().find_map(|(i, f)| {
        std::iter::once(&f.key)
            .chain(f.alt_keys.iter())
            .find(|k| k.key_id == *key_id)
            .map(|k| (i, k.clone()))
    })
}

#[allow(dead_code)]
fn _assert_send() {
    fn s<T: Send>() {}
    s::<HidppError>();
}
