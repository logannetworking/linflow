// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! The daemon: wires discovery sockets, sessions, the device thread and the desktop backend to
//! the pure `Core` (lifecycle) and `Flow` (handoff) state machines.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};
use linflow_hidpp::{Connection, ConnectionWatcher, HostOs};
use linflow_ipc::Status;
use linflow_proto::arrangement::Arrangement;
use linflow_proto::device_key::{DeviceIdentity, DeviceKey};
use linflow_proto::entropy::OsEntropy;
use linflow_proto::frame::FrameHeader;
use linflow_proto::packets::{
    ClientDeviceConnect, DeviceConnect, DiscoveryPacket, InitiateFlow, ServerDeviceConnect,
    SetCurrentHost,
};
use linflow_proto::session::{
    DeviceInner, GlobalInner, SessionPacket, open_device_frame, seal_device_frame, wrap_device_data,
};
use tokio::sync::{Notify, mpsc, watch};
use tracing::{debug, info, warn};

use crate::config::Config;
use crate::core::{Action, Core, valid_own_host_id};
use crate::dbus;
use crate::desktop::Desktop;
use crate::desktop::DesktopEvent;
use crate::device::{DeviceManager, Found, key_for};
use crate::flow::{EdgeCtx, Flow, FlowAction};
use crate::keycache;
use crate::maint::{self, Job, Maint};
use crate::net::{self, Datagram, Discovery, Filter};
use crate::session::{self, SessCmd, SessEvent, SessionParams};
use crate::settings;
use crate::state::State;
use crate::status;

/// How long to log peers' packets after we push an arrangement edit.
const CAPTURE_WINDOW: Duration = Duration::from_secs(10);

/// One-line description of a session packet for the post-push capture. Clipboard contents are
/// never included.
/// Every field of an arrangement that matters for interop logs, `enabled` included
/// (§5.6.1).
fn summarize_settings(a: &Arrangement) -> String {
    let hosts: Vec<String> = a
        .slots
        .iter()
        .map(|s| {
            format!(
                "{}@{} kb={} en={}",
                s.host_id,
                s.channel,
                s.keyboard_channel()
                    .map_or_else(|| "-".to_owned(), |c| c.to_string()),
                s.enabled
            )
        })
        .collect();
    format!(
        "Settings counter={} layout={} slots=[{}] copy_paste={} drag_drop={} \
         keyboard_link={} ctrl={}",
        a.counter,
        a.layout,
        hosts.join(", "),
        a.copy_paste,
        a.drag_drop,
        a.keyboard_link,
        a.ctrl_key
    )
}

fn summarize(p: &SessionPacket) -> String {
    match p {
        SessionPacket::Heartbeat(_) => "Heartbeat".to_owned(),
        SessionPacket::Device { inner, .. } => match inner {
            DeviceInner::Settings(a) => summarize_settings(a),
            DeviceInner::ServerDeviceConnect(_) => "ServerDeviceConnect".to_owned(),
            DeviceInner::ClientDeviceConnect(_) => "ClientDeviceConnect".to_owned(),
            DeviceInner::InitiateFlow(f) => format!("InitiateFlow edge={}", f.edge),
            DeviceInner::SetCurrentHost(s) => format!("SetCurrentHost host={}", s.host),
            DeviceInner::Unknown { type_name, version } => {
                format!("unknown device packet {type_name} v{version}")
            }
        },
        SessionPacket::Global { inner, .. } => match inner {
            GlobalInner::SetOwner(_) => "SetOwner".to_owned(),
            GlobalInner::ClipboardUpdate(_) => "ClipboardUpdate (content not logged)".to_owned(),
            GlobalInner::Unknown { type_name, version } => {
                format!("unknown global packet {type_name} v{version}")
            }
        },
        SessionPacket::DroppedChunked => "multi-chunk packet (dropped)".to_owned(),
        SessionPacket::Unknown { type_name, version } => {
            format!("unknown packet {type_name} v{version}")
        }
    }
}

/// How long a peer stays flagged for using another device after its last such frame.
const OTHER_DEVICE_HOLD: Duration = Duration::from_secs(60);
/// Local policy: such frames are unauthenticated and their source can be
/// spoofed, so a peer is flagged only after this many within `OTHER_DEVICE_HOLD`.
const OTHER_DEVICE_FRAMES: u32 = 3;

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Short hostname: the label before the first '.' (§7.6.2).
pub fn short_hostname() -> Option<String> {
    let h = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
    let h = h.trim().split('.').next()?.to_owned();
    (!h.is_empty()).then_some(h)
}

/// Own host id: config override, else persisted, else short hostname, then frozen (§8.9).
pub fn resolve_host_id(cfg: &Config, state: &mut State) -> anyhow::Result<String> {
    let id = cfg
        .host_id
        .clone()
        .or_else(|| state.host_id.clone())
        .or_else(short_hostname)
        .context("cannot determine a host id; set host_id in config.toml")?;
    if !valid_own_host_id(&id) {
        bail!("invalid host id {id:?} (empty, reserved, or longer than 63 bytes)");
    }
    if let (Some(old), Some(_)) = (&state.host_id, &cfg.host_id)
        && *old != id
    {
        warn!(%old, new = %id, "host id changed by config: peers will see a NEW computer (§8.9)");
    }
    state.host_id = Some(id.clone());
    Ok(id)
}

/// Wait until the shared device is on this host and its key can be derived.
pub async fn acquire_device(dm: &DeviceManager, state: &State) -> anyhow::Result<Vec<Found>> {
    let mut warned = false;
    loop {
        let found = dm.scan().await?;
        if !found.is_empty() {
            return Ok(found);
        }
        if !warned {
            warned = true;
            info!(
                "no Flow device on this host yet; switch the mouse to this computer (Easy-Switch). \
                 Needed once to read the device key; after that it is cached."
            );
            if state.own_slot.is_none() {
                info!("own slot unknown: staying silent until the device is seen (§7.5.1)");
            }
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// The persisted shared device among the candidates (primary or alternate devid, §7.3).
fn persisted(found: &[Found], state: &State) -> Option<(usize, Arc<DeviceKey>)> {
    let id: DeviceIdentity = state.device?.into();
    found.iter().enumerate().find_map(|(i, f)| {
        std::iter::once(&f.key)
            .chain(f.alt_keys.iter())
            .find(|k| k.identity == id)
            .map(|k| (i, k.clone()))
    })
}

struct Daemon {
    core: Core,
    flow: Flow,
    key: Arc<DeviceKey>,
    dm: DeviceManager,
    disc: Discovery,
    /// What the UDP receive tasks admit.
    filter: Arc<Filter>,
    desktop: Option<Box<dyn Desktop>>,
    sessions: HashMap<String, mpsc::UnboundedSender<SessCmd>>,
    sess_tx: mpsc::UnboundedSender<(String, SessEvent)>,
    nb_hosts: Option<u8>,
    last_slot_check: Instant,
    last_kb_check: Instant,
    /// List local keyboards at the next maintenance run (§7.7.1 picker): once after start,
    /// then on request.
    kb_scan_due: bool,
    /// Wakes the background device search (cached-key start) before its next 5 s rescan.
    bind_now: Arc<Notify>,
    /// Run the slot checks (name, keyboard, labels) on the next device activity.
    slot_check_due: bool,
    os_slot_done: bool,
    /// A maintenance task is running (at most one).
    maint_running: bool,
    maint_tx: mpsc::UnboundedSender<Maint>,
    rng: OsEntropy,
    kc_path: PathBuf,
    state_path: PathBuf,
    /// Published status for the control interface.
    status_tx: watch::Sender<Status>,
    /// Why each peer's last session failed; cleared when one comes up or closes cleanly.
    peer_errors: BTreeMap<String, String>,
    /// Known peers last seen sending frames under another device's key id (§7.3).
    other_device: BTreeMap<String, Instant>,
    /// Frames under another key id per peer address, not yet enough to flag.
    other_device_hits: BTreeMap<String, (u32, Instant)>,
    /// After we push an arrangement edit (§5.6.4): log every packet peers send until then.
    capture_until: Option<Instant>,
    /// A peer we just pushed a removal to, while its session stays open
    /// (`policy.removal_close_delay_ms`): its packets are logged and not acted on.
    removing: Option<String>,
    /// Peers whose current session they dialed (§8.5 [OPEN]): every packet is logged.
    incoming: HashSet<String>,
    /// Where accepted connections go; `listening` once session::listen is running.
    hello_tx: mpsc::UnboundedSender<session::Incoming>,
    listening: bool,
    /// Set by the control interface's Restart(): leave the loop and start again.
    restart_requested: bool,
    /// `state` changed since the last save (saves are coalesced).
    dirty: bool,
    last_save: Instant,
    /// The newest snapshot for the background writer.
    saver: tokio::sync::watch::Sender<Option<State>>,
    /// Where settings changes are written, and what was last written there.
    /// Differs from `core.cfg` in restart-only keys until the next start.
    cfg_path: PathBuf,
    saved_cfg: Config,
    /// Receiver link notifications for the bound device (§7.8), and the node being watched.
    link_tx: mpsc::UnboundedSender<Connection>,
    watched_node: Option<PathBuf>,
    /// The shared mouse's index on the watched receiver.
    mouse_index: Option<u8>,
    /// Probe the linked keyboard's slot at this time: another device on the receiver just
    /// came up, maybe the keyboard (local policy).
    kb_probe_at: Option<Instant>,
}

pub async fn run(cfg: Config, cfg_path: PathBuf) -> anyhow::Result<Exit> {
    let state_path = State::path();
    let mut state = State::load(&state_path)?;
    let host_id = resolve_host_id(&cfg, &mut state)?;
    state.save(&state_path)?;
    info!(%host_id, configured = state.configured(), "linflowd starting");

    // Control interface first, so clients can see "starting" while we wait for the device.
    // Optional: the daemon works headless if there is no session bus.
    let (status_tx, status_rx) = watch::channel(Status::starting(&host_id));
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<dbus::Command>();
    let bus = match dbus::serve(status_rx, cmd_tx).await {
        Ok(c) => Some(c),
        Err(e) => {
            warn!("control interface unavailable (no GUI/status over D-Bus): {e:#}");
            None
        }
    };

    let dm = DeviceManager::spawn(cfg.device.clone());
    let (udp_tx, mut udp_rx) = mpsc::channel::<Datagram>(net::QUEUE);
    let filter = Arc::new(Filter::default());
    let disc = Discovery::start(cfg.network.interface.clone(), filter.clone(), udp_tx)?;

    // Fast path (local policy): saved device + cached key → start without the mouse here.
    let kc_path = keycache::path();
    let cached = state.device.and_then(|d| {
        keycache::load(&kc_path, d.into()).unwrap_or_else(|e| {
            warn!("key cache unusable: {e:#}");
            None
        })
    });
    let (dev_tx, mut dev_rx) = mpsc::unbounded_channel::<Found>();
    let bind_now = Arc::new(Notify::new());
    let (key, ready) = match cached {
        Some(k) => {
            info!(key_id = ?k.key_id, "using cached device key; the mouse need not be on this host");
            let dm2 = dm.clone();
            let st = state.clone();
            let wake = bind_now.clone();
            tokio::spawn(async move {
                // Bind the device for switching / slot reads once it shows up.
                loop {
                    if let Ok(found) = dm2.scan().await
                        && let Some((i, _)) = persisted(&found, &st)
                    {
                        if let Some(f) = found.into_iter().nth(i) {
                            let _ = dev_tx.send(f);
                        }
                        return;
                    }
                    // Rescan every 5 s, or at once when the mouse shows activity here.
                    let _ = tokio::time::timeout(Duration::from_secs(5), wake.notified()).await;
                }
            });
            (Arc::new(k), None)
        }
        None => {
            let (found, idx, key) = select_device(&dm, &state, &filter, &mut udp_rx).await?;
            let f = found
                .into_iter()
                .nth(idx)
                .context("selected device vanished")?;
            (key, Some(f))
        }
    };
    state.device = Some(key.identity.into());
    filter.set_keys([key.key_id]);
    let wpid = (key.identity.devid & 0xFFFF) as u16;

    let core = Core::new(cfg.clone(), state, host_id, key.identity);
    core.state.save(&state_path)?;

    let (desk_tx, mut desk_rx) = mpsc::unbounded_channel();
    let desktop = match crate::desktop::start(cfg.flow.clone(), wpid, desk_tx).await {
        Ok(d) => d,
        Err(e) => {
            warn!("desktop backend unavailable, flow-out and cursor placement disabled: {e:#}");
            None
        }
    };

    let (sess_tx, mut sess_rx) = mpsc::unbounded_channel();
    let (hello_tx, mut hello_rx) = mpsc::unbounded_channel::<session::Incoming>();
    let (link_tx, mut link_rx) = mpsc::unbounded_channel::<Connection>();
    let (saver, writer) = spawn_state_writer(state_path.clone());
    let (maint_tx, mut maint_rx) = mpsc::unbounded_channel::<Maint>();
    let mut d = Daemon {
        flow: Flow::new(cfg.flow.clone(), cfg.policy.clone()),
        core,
        key,
        dm,
        disc,
        filter,
        desktop,
        sessions: HashMap::new(),
        sess_tx,
        nb_hosts: None,
        last_slot_check: Instant::now(),
        last_kb_check: Instant::now(),
        kb_scan_due: true,
        bind_now,
        slot_check_due: false,
        os_slot_done: false,
        maint_running: false,
        maint_tx,
        rng: OsEntropy,
        kc_path,
        state_path: state_path.clone(),
        dirty: false,
        last_save: Instant::now(),
        saver,
        status_tx,
        peer_errors: BTreeMap::new(),
        other_device: BTreeMap::new(),
        other_device_hits: BTreeMap::new(),
        capture_until: None,
        removing: None,
        incoming: HashSet::new(),
        hello_tx,
        listening: false,
        restart_requested: false,
        cfg_path,
        saved_cfg: cfg.clone(),
        link_tx,
        watched_node: None,
        mouse_index: None,
        kb_probe_at: None,
    };
    d.refresh_peer_ips();
    d.publish();
    if let Some(f) = ready {
        d.on_device_ready(f).await?;
    }

    if d.core.cfg.session.listen {
        d.start_listening().await;
    }
    if !d.core.cfg.session.dial {
        warn!("session.dial = false: not dialing peers, waiting for them to dial us");
    }

    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        tokio::select! {
            Some(dg) = udp_rx.recv() => d.on_datagram(dg).await,
            Some((host, ev)) = sess_rx.recv() => d.on_session_event(&host, ev).await,
            Some(ev) = desk_rx.recv() => d.on_desktop(ev).await,
            Some(cmd) = cmd_rx.recv() => d.on_command(cmd).await,
            Some(c) = link_rx.recv() => d.on_link(c),
            Some(h) = hello_rx.recv() => d.on_incoming(h),
            Some(m) = maint_rx.recv() => d.on_maint(m).await,
            Some(f) = dev_rx.recv() => {
                if let Err(e) = d.on_device_ready(f).await {
                    warn!("device bind failed: {e:#}");
                }
            }
            _ = tick.tick() => {
                let acts = d.core.on_tick(Instant::now(), unix_now());
                d.exec(acts).await;
                d.maybe_probe_keyboard();
                d.flush_state();
            }
            _ = tokio::signal::ctrl_c() => break,
            _ = sigterm.recv() => break,
        }
        d.publish();
        if d.restart_requested {
            break;
        }
    }
    info!("shutting down");
    for tx in d.sessions.values() {
        let _ = tx.send(SessCmd::Close);
    }
    if let Some(k) = &d.desktop {
        k.stop().await;
    }
    // Let the writer finish before the final, synchronous save, so it cannot overwrite it.
    drop(d.saver);
    let _ = writer.await;
    d.core.state.save(&state_path)?;
    if !d.restart_requested {
        return Ok(Exit::Stop);
    }
    // Under systemd, let it restart the unit: re-exec would drop our bus name, and systemd
    // stops a Type=dbus service whose name goes away. Its stop job waits for us to exit.
    if let (Some(c), Some(_)) = (&bus, std::env::var_os("INVOCATION_ID")) {
        match systemd_restart(c).await {
            Ok(()) => {
                info!("asked systemd to restart our unit");
                return Ok(Exit::Stop);
            }
            Err(e) => warn!("systemd restart failed, re-executing instead: {e:#}"),
        }
    }
    // Let the D-Bus reply and the sessions' close frames go out before we exec.
    tokio::time::sleep(Duration::from_millis(300)).await;
    Ok(Exit::Restart)
}

/// Ask the systemd user manager to restart the unit this process runs in.
async fn systemd_restart(c: &zbus::Connection) -> anyhow::Result<()> {
    const SYSTEMD: &str = "org.freedesktop.systemd1";
    let reply = c
        .call_method(
            Some(SYSTEMD),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "GetUnitByPID",
            &(std::process::id(),),
        )
        .await?;
    let unit: zbus::OwnedObjectPath = reply.body().deserialize()?;
    c.call_method(
        Some(SYSTEMD),
        unit.as_str(),
        Some("org.freedesktop.systemd1.Unit"),
        "Restart",
        &("replace",),
    )
    .await?;
    Ok(())
}

/// Why [`run`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Stop,
    /// Start again with the same command line (control interface Restart()).
    Restart,
}

/// Replace this process with a fresh copy of the daemon (same PID, so systemd keeps tracking
/// it). Only returns on failure.
pub fn reexec() -> anyhow::Error {
    use std::os::unix::process::CommandExt;
    let exe = match std::env::current_exe() {
        // A rebuilt binary shows as "<path> (deleted)": start the new file at that path.
        Ok(p) => {
            let s = p.to_string_lossy();
            PathBuf::from(s.strip_suffix(" (deleted)").unwrap_or(&s).to_owned())
        }
        Err(e) => return anyhow::anyhow!("cannot find our own binary: {e}"),
    };
    let err = std::process::Command::new(&exe)
        .args(std::env::args_os().skip(1))
        .exec();
    anyhow::anyhow!("restarting {}: {err}", exe.display())
}

/// Local policy: save `state.json` at most this often.
const SAVE_EVERY: Duration = Duration::from_secs(5);

/// One background task writes state snapshots in order, off the async loop. Ends when the
/// sender is dropped.
fn spawn_state_writer(
    path: PathBuf,
) -> (
    tokio::sync::watch::Sender<Option<State>>,
    tokio::task::JoinHandle<()>,
) {
    let (tx, mut rx) = tokio::sync::watch::channel::<Option<State>>(None);
    let h = tokio::spawn(async move {
        while rx.changed().await.is_ok() {
            let Some(s) = rx.borrow_and_update().clone() else {
                continue;
            };
            let p = path.clone();
            match tokio::task::spawn_blocking(move || s.save(&p)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => warn!("saving state: {e:#}"),
                Err(e) => warn!("saving state: {e}"),
            }
        }
    });
    (tx, h)
}

/// Device selection (§7.3) when no cached key applies. Never guess: a different Flow device on
/// this host (e.g. a linked keyboard while the mouse is away) must not be taken for the shared
/// one, because its slot would then be persisted and advertised as ours (§8.9).
async fn select_device(
    dm: &DeviceManager,
    state: &State,
    filter: &Filter,
    udp_rx: &mut mpsc::Receiver<Datagram>,
) -> anyhow::Result<(Vec<Found>, usize, Arc<DeviceKey>)> {
    let mut told = false;
    Ok(loop {
        let found = acquire_device(dm, state).await?;
        if state.device.is_some() {
            if let Some((i, k)) = persisted(&found, state) {
                break (found, i, k);
            }
            if !told {
                told = true;
                info!("the saved shared device is not on this host yet; waiting for it");
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        }
        // Local policy: with one Flow-capable device on this host it is the only one we could
        // share, so use it now instead of waiting for a peer to confirm it. Not when its devid
        // is ambiguous (alternate model-id words, §7.3 [OPEN]): a peer's frame picks the key.
        if let [only] = found.as_slice()
            && only.alt_keys.is_empty()
        {
            info!("first run: one Flow-capable device; using it");
            let k = only.key.clone();
            break (found, 0, k);
        }
        if !told {
            told = true;
            info!(
                candidates = found.len(),
                "first run: waiting for a peer's discovery frame to confirm which device is \
                 shared (open \"add a computer\" on the other machine)"
            );
        }
        // Admit frames under any candidate's key while waiting for one.
        filter.set_keys(
            found
                .iter()
                .flat_map(|f| std::iter::once(&f.key).chain(f.alt_keys.iter()))
                .map(|k| k.key_id),
        );
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut hit = None;
        while hit.is_none() {
            match tokio::time::timeout_at(deadline, udp_rx.recv()).await {
                Ok(Some(d)) => {
                    if let Ok(Some(h)) = FrameHeader::peek(&d.bytes) {
                        hit = key_for(&found, &h.key_id);
                    }
                }
                Ok(None) => bail!("discovery socket closed"),
                Err(_) => break, // rescan: the device may have moved
            }
        }
        if let Some((i, k)) = hit {
            break (found, i, k);
        }
    })
}

impl Daemon {
    /// Rebuild the status and publish it if anything changed.
    fn publish(&mut self) {
        let now = Instant::now();
        self.other_device
            .retain(|_, t| now.duration_since(*t) < OTHER_DEVICE_HOLD);
        self.other_device_hits
            .retain(|_, (_, t)| now.duration_since(*t) < OTHER_DEVICE_HOLD);
        let other: BTreeSet<String> = self.other_device.keys().cloned().collect();
        let s = status::build(&status::Inputs {
            core: &self.core,
            holder: &self.flow.holder,
            key_id: &self.key.key_id,
            nb_hosts: self.nb_hosts,
            peer_errors: &self.peer_errors,
            other_device: &other,
        });
        self.status_tx.send_if_modified(|cur| {
            let changed = *cur != s;
            if changed {
                *cur = s;
            }
            changed
        });
    }

    async fn exec(&mut self, actions: Vec<Action>) {
        for a in actions {
            match a {
                Action::Udp { to, payload } => {
                    let f = seal_device_frame(&self.key, &payload, &mut self.rng);
                    self.disc.send_to(to, &f).await;
                }
                Action::Broadcast { port, payload } => {
                    let f = seal_device_frame(&self.key, &payload, &mut self.rng);
                    self.disc.broadcast(port, &f).await;
                }
                Action::Dial { host, addr } => self.dial(host, addr),
                Action::Close { host } => {
                    if let Some(tx) = self.sessions.get(&host) {
                        let _ = tx.send(SessCmd::Close);
                    }
                }
                Action::PushSettings { host, arrangement } => {
                    self.send_device_data(&host, &arrangement);
                }
                Action::ArrangementChanged => self.log_edges(),
                Action::Persist => {
                    self.dirty = true;
                    self.refresh_peer_ips();
                }
            }
        }
    }

    fn dial(&mut self, host: String, addr: std::net::Ipv4Addr) {
        let Some(own) = self.core.own_slot else {
            self.core.on_session_down(&host, Instant::now());
            return;
        };
        info!(peer = %host, %addr, "dialing");
        let (tx, rx) = mpsc::unbounded_channel();
        self.sessions.insert(host.clone(), tx);
        let params = SessionParams {
            host,
            addr,
            key: self.key.clone(),
            own_host_id: self.core.host_id.clone(),
            own_channel: u32::from(own),
            cfg: self.core.cfg.session.clone(),
        };
        tokio::spawn(session::run(params, None, rx, self.sess_tx.clone()));
    }

    async fn start_listening(&mut self) {
        if self.listening {
            return;
        }
        match session::listen(
            self.core.cfg.session.advertised_port,
            self.key.clone(),
            self.core.host_id.clone(),
            self.core.cfg.session.hello_timeout_ms,
            self.hello_tx.clone(),
        )
        .await
        {
            Ok(()) => self.listening = true,
            Err(e) => warn!("not accepting incoming sessions: {e:#}"),
        }
    }

    /// A peer dialed us (session::listen). Accept it if the core agrees.
    fn on_incoming(&mut self, h: session::Incoming) {
        let host = h.peer_host_id.clone();
        let from = h.from;
        if let Err(why) = self.core.on_incoming(&host, *from.ip(), Instant::now()) {
            info!(peer = %host, %from, "incoming session refused: {why}");
            return; // dropping the socket closes it (§3.6)
        }
        let Some(own) = self.core.own_slot else {
            self.core.on_session_down(&host, Instant::now());
            return;
        };
        info!(peer = %host, %from, "peer dialed us; handshake verified (§8.5)");
        self.incoming.insert(host.clone());
        let (tx, rx) = mpsc::unbounded_channel();
        self.sessions.insert(host.clone(), tx);
        let params = SessionParams {
            host,
            addr: *from.ip(),
            key: self.key.clone(),
            own_host_id: self.core.host_id.clone(),
            own_channel: u32::from(own),
            cfg: self.core.cfg.session.clone(),
        };
        tokio::spawn(session::run(params, Some(h), rx, self.sess_tx.clone()));
    }

    fn send_device_data<M: linflow_proto::message::Message>(&mut self, host: &str, inner: &M) {
        let Some(own) = self.core.own_slot else {
            return;
        };
        let Some(tx) = self.sessions.get(host) else {
            debug!(peer = %host, "no session to send on");
            return;
        };
        let outer = wrap_device_data(inner, &self.key, u32::from(own), &mut self.rng);
        let _ = tx.send(SessCmd::Send(outer));
    }

    fn log_edges(&self) {
        let Some(a) = self.core.state.arrangement() else {
            return;
        };
        for e in linflow_proto::packets::Edge::ALL {
            if let Some(p) = a.peer_behind(&self.core.host_id, e) {
                info!(edge = ?e, peer = %p.host_id, slot = p.channel, layout = %a.layout, "edge mapping");
            }
        }
    }

    async fn on_datagram(&mut self, dg: Datagram) {
        let Ok(payload) = open_device_frame(&self.key, &dg.bytes) else {
            // Unknown key or failed authentication: silent drop (§4.2, §4.5). If it came from
            // a known peer's address under another key id, surface it (§7.3, §9.8).
            if let Ok(Some(h)) = FrameHeader::peek(&dg.bytes)
                && h.key_id != self.key.key_id
            {
                let ip = dg.from.ip().to_string();
                let peer = self
                    .core
                    .state
                    .peers
                    .iter()
                    .find(|(_, p)| p.last_ip.as_deref() == Some(ip.as_str()))
                    .map(|(host, _)| host.clone());
                if let Some(host) = peer {
                    let now = Instant::now();
                    let hits = self
                        .other_device_hits
                        .entry(host.clone())
                        .or_insert((0, now));
                    if now.duration_since(hits.1) > OTHER_DEVICE_HOLD {
                        *hits = (0, now);
                    }
                    hits.0 += 1;
                    if hits.0 >= OTHER_DEVICE_FRAMES {
                        if !self.other_device.contains_key(&host) {
                            warn!(peer = %host, "peer sends frames for a different device (§7.3)");
                        }
                        self.other_device.insert(host, now);
                    }
                }
            }
            return;
        };
        let pkt = match DiscoveryPacket::decode(&payload) {
            Ok(pkt) => pkt,
            Err(e) => {
                let what = linflow_proto::message::Envelope::parse(&payload)
                    .map(|env| format!("{} v{}", env.type_name, env.version))
                    .unwrap_or_else(|_| "unparseable".into());
                info!(from = %dg.from, port = dg.local_port, packet = %what, len = payload.len(), "unexpected discovery packet: {e}");
                return;
            }
        };
        if self.core.adding(Instant::now()) {
            info!(from = %dg.from, port = dg.local_port, packet = ?pkt, "add mode: discovery packet");
        }
        let acts = self
            .core
            .on_discovery(dg.from, dg.local_port, &pkt, Instant::now(), unix_now());
        self.exec(acts).await;
    }

    async fn on_session_event(&mut self, host: &str, ev: SessEvent) {
        match ev {
            SessEvent::Up { peer_host_id } => {
                self.peer_errors.remove(host);
                let acts = self.core.on_session_up(host, &peer_host_id);
                self.exec(acts).await;
            }
            SessEvent::Down(reason) => {
                info!(peer = %host, %reason, "session ended");
                if reason == session::CLOSED {
                    self.peer_errors.remove(host);
                } else {
                    self.peer_errors.insert(host.to_owned(), reason);
                }
                self.sessions.remove(host);
                self.incoming.remove(host);
                if self.removing.as_deref() == Some(host) {
                    self.removing = None;
                }
                self.core.on_session_down(host, Instant::now());
            }
            SessEvent::Packet(p) => self.on_packet(host, p).await,
        }
    }

    /// Validate, write the config file, then apply live keys. Restart-only keys
    /// are written but take effect at the next start; returns all such keys still pending.
    fn set_settings(
        &mut self,
        changes: &BTreeMap<String, linflow_ipc::settings::SettingValue>,
    ) -> Result<Vec<String>, String> {
        let next = settings::apply(&self.saved_cfg, changes)?;
        next.save(&self.cfg_path)
            .map_err(|e| format!("could not save settings: {e:#}"))?;
        let restart = settings::restart_needed(&self.core.cfg, &next);
        info!(keys = ?changes.keys().collect::<Vec<_>>(), ?restart, "settings changed");
        // Live: policy and flow timing. Everything else keeps its running value.
        self.core.cfg.policy = next.policy.clone();
        self.core.cfg.flow.debounce_ms = next.flow.debounce_ms;
        self.core.cfg.flow.cooldown_ms = next.flow.cooldown_ms;
        self.flow
            .set_config(self.core.cfg.flow.clone(), self.core.cfg.policy.clone());
        self.saved_cfg = next;
        Ok(restart)
    }

    /// A request from the control interface.
    async fn on_command(&mut self, cmd: dbus::Command) {
        match cmd {
            dbus::Command::GetSettings { reply } => {
                let _ = reply.send(settings::get(&self.saved_cfg));
            }
            dbus::Command::SetSettings { changes, reply } => {
                let _ = reply.send(self.set_settings(&changes));
            }
            dbus::Command::SetCtrlRequired { on, reply } => {
                let answer = match self.core.set_ctrl_required(on) {
                    Ok(acts) => {
                        info!(
                            on,
                            "ctrl requirement changed on request; capturing replies for 10 s"
                        );
                        self.capture_until = Some(Instant::now() + CAPTURE_WINDOW);
                        self.exec(acts).await;
                        Ok(())
                    }
                    Err(e) => Err(e),
                };
                let _ = reply.send(answer);
            }
            dbus::Command::SetLinkedKeyboard { reference, reply } => {
                let answer = match self.core.set_linked_keyboard(&reference) {
                    Ok(acts) => {
                        self.capture_until = Some(Instant::now() + CAPTURE_WINDOW);
                        self.exec(acts).await;
                        self.dirty = true;
                        Ok(())
                    }
                    Err(e) => Err(e),
                };
                let _ = reply.send(answer);
            }
            dbus::Command::RefreshKeyboards { reply } => {
                self.kb_scan_due = true;
                if !self.maint_running {
                    self.start_maintenance(false, false, false);
                }
                let _ = reply.send(());
            }
            dbus::Command::SetKeyboardLink { on, reply } => {
                let answer = match self.core.set_keyboard_link(on) {
                    Ok(acts) => {
                        self.capture_until = Some(Instant::now() + CAPTURE_WINDOW);
                        self.exec(acts).await;
                        Ok(())
                    }
                    Err(e) => Err(e),
                };
                let _ = reply.send(answer);
            }
            dbus::Command::SetEnabled { host_id, on, reply } => {
                let answer = match self.core.set_enabled(&host_id, on) {
                    Ok(acts) => {
                        self.capture_until = Some(Instant::now() + CAPTURE_WINDOW);
                        self.exec(acts).await;
                        self.publish();
                        Ok(())
                    }
                    Err(e) => Err(e),
                };
                let _ = reply.send(answer);
            }
            dbus::Command::RemoveComputer { host_id, reply } => {
                let answer = match self.core.remove_computer(&host_id) {
                    Ok(mut acts) => {
                        let delay = self.core.cfg.policy.removal_close_delay_ms;
                        let pushed_to = acts.iter().find_map(|a| match a {
                            Action::PushSettings { host, .. } => Some(host.clone()),
                            _ => None,
                        });
                        if let (Some(peer), true) = (pushed_to, delay > 0) {
                            // Let the peer close first; it drops us only if it can (§8.8,
                            // `policy.removal_close_delay_ms`).
                            acts.retain(|a| !matches!(a, Action::Close { host } if *host == peer));
                            if let Some(tx) = self.sessions.get(&peer).cloned() {
                                info!(%peer, delay_ms = delay, "removal pushed: waiting for the peer to close (§8.8)");
                                self.removing = Some(peer);
                                tokio::spawn(async move {
                                    tokio::time::sleep(Duration::from_millis(delay)).await;
                                    let _ = tx.send(SessCmd::Close);
                                });
                            }
                        }
                        self.exec(acts).await;
                        self.publish();
                        Ok(())
                    }
                    Err(e) => Err(e),
                };
                let _ = reply.send(answer);
            }
            dbus::Command::StopAdd { reply } => {
                if self.core.stop_add(Instant::now()) {
                    info!("add mode cancelled");
                }
                let _ = reply.send(());
            }
            dbus::Command::StartAdd { reply } => {
                const ADD_SECS: u64 = 120;
                info!(
                    secs = ADD_SECS,
                    "add mode started here (experiment): flag-1 InitiateDiscovery, listening on TCP, logging every discovery packet"
                );
                self.core.start_add(Instant::now(), ADD_SECS);
                self.start_listening().await;
                let _ = reply.send(ADD_SECS as u32);
                let acts = self.core.on_tick(Instant::now(), unix_now());
                self.exec(acts).await;
            }
            dbus::Command::Restart { reply } => {
                info!("restart requested over D-Bus");
                self.restart_requested = true;
                let _ = reply.send(());
            }
            dbus::Command::SetArrangement {
                layout,
                order,
                reply,
            } => {
                let res = self
                    .core
                    .rearrange(layout, &order)
                    .map(|acts| (acts, order));
                let answer = match res {
                    Ok((acts, order)) => {
                        info!(
                            ?layout,
                            ?order,
                            "rearranging on request; capturing replies for 10 s"
                        );
                        self.capture_until = Some(Instant::now() + CAPTURE_WINDOW);
                        self.exec(acts).await;
                        Ok(())
                    }
                    Err(e) => Err(e),
                };
                let _ = reply.send(answer);
            }
        }
    }

    async fn on_packet(&mut self, host: &str, p: SessionPacket) {
        if self.removing.as_deref() == Some(host) {
            if matches!(p, SessionPacket::Heartbeat(_)) {
                debug!(peer = %host, "after removal: heartbeat");
            } else {
                info!(peer = %host, packet = %summarize(&p), "after removal: received (§8.8; not acted on)");
            }
            return;
        }
        let capturing = self.capture_until.is_some_and(|t| Instant::now() < t);
        if capturing && !matches!(p, SessionPacket::Heartbeat(_)) {
            info!(peer = %host, packet = %summarize(&p), "post-push capture (§5.6.4 [OPEN])");
        } else if self.incoming.contains(host) && !matches!(p, SessionPacket::Heartbeat(_)) {
            info!(peer = %host, packet = %summarize(&p), "on a session the peer dialed (§8.5 [OPEN])");
        }
        match p {
            SessionPacket::Heartbeat(_) => {}
            SessionPacket::Device { device, inner, .. } => {
                if device != self.core.device {
                    warn!(peer = %host, "DeviceData for another device; dropped");
                    return;
                }
                match inner {
                    DeviceInner::ServerDeviceConnect(s) => {
                        info!(peer = %host, slot = s.0.channel, "device connected (peer shows us as connected)");
                        self.core.on_device_connected(host);
                    }
                    DeviceInner::Settings(a) => {
                        info!(peer = %host, counter = a.counter, layout = %a.layout, "arrangement received");
                        // Full records, `enabled` included (§5.6.1).
                        info!(peer = %host, records = %summarize_settings(&a), "arrangement records");
                        let acts = self.core.on_settings(host, &a);
                        self.exec(acts).await;
                    }
                    DeviceInner::InitiateFlow(f) => self.on_initiate_flow(host, &f).await,
                    DeviceInner::SetCurrentHost(_) => {
                        debug!(peer = %host, "SetCurrentHost ignored (we switch immediately, §6.5.3)");
                    }
                    DeviceInner::ClientDeviceConnect(c) => self.on_client_device_connect(host, &c),
                    DeviceInner::Unknown { type_name, version } => {
                        info!(peer = %host, %type_name, version, "unexpected: unknown inner packet");
                    }
                }
            }
            SessionPacket::Global { inner, .. } => match inner {
                GlobalInner::SetOwner(_) => debug!(peer = %host, "SetOwner (ignored, §6.6)"),
                GlobalInner::ClipboardUpdate(_) => {
                    debug!(peer = %host, "clipboard update ignored (sharing off, §5.4)")
                }
                GlobalInner::Unknown { type_name, .. } => {
                    info!(peer = %host, %type_name, "unexpected: unknown global packet")
                }
            },
            SessionPacket::DroppedChunked => {
                warn!(peer = %host, "multi-chunk packet dropped ([OPEN] §5.3.1)")
            }
            SessionPacket::Unknown { type_name, version } => {
                info!(peer = %host, %type_name, version, "unexpected: unknown session packet")
            }
        }
    }

    /// §5.5 [CONFIRMED]: as the responder, answer ClientDeviceConnect with ServerDeviceConnect;
    /// the peer then shows us as connected. The responder checks devid/serial [INFERRED].
    fn on_client_device_connect(&mut self, host: &str, c: &ClientDeviceConnect) {
        if !self.incoming.contains(host) {
            info!(peer = %host, slot = c.0.channel, from_host = %c.0.host_id, "unexpected: ClientDeviceConnect on a session we dialed");
            return;
        }
        if c.0.device != self.core.device {
            warn!(peer = %host, "ClientDeviceConnect for another device; not answered (§5.5)");
            return;
        }
        let Some(own) = self.core.own_slot else {
            return;
        };
        let sdc = ServerDeviceConnect(DeviceConnect {
            device: self.core.device,
            channel: u32::from(own),
            host_id: self.core.host_id.clone(),
        });
        self.send_device_data(host, &sdc);
        info!(peer = %host, slot = c.0.channel, "device connected (answered ClientDeviceConnect, §5.5)");
        self.core.on_device_connected(host);
    }

    async fn on_initiate_flow(&mut self, host: &str, f: &InitiateFlow) {
        info!(peer = %host, edge = f.edge, position = f.position, "flow in");
        if let Some(a) = self.core.state.arrangement()
            && (a.is_disabled(host) || a.is_disabled(&self.core.host_id))
        {
            // The peer has already switched the device here; refusing would strand the pointer.
            warn!(peer = %host, "flow in while it or this computer is disabled; accepted (the mouse is already here)");
        }
        if self.nb_hosts.is_none() {
            self.bind_now.notify_one(); // the mouse just arrived: bind it now
        }
        let acts = self
            .flow
            .on_initiate_flow(host, f, self.core.own_slot, Instant::now());
        self.exec_flow(acts).await;
        // The device just reconnected here, which can reset our slot's name (live finding,
        // §7.6.2): re-check as soon as it is active.
        self.slot_check_due = true;
    }

    async fn on_desktop(&mut self, ev: DesktopEvent) {
        match ev {
            DesktopEvent::LocalActivity => {
                if self.nb_hosts.is_none() {
                    self.bind_now.notify_one(); // mouse is here but not bound yet
                }
                // Arrival by any route (Flow, Easy-Switch button, power-on): the reconnect may
                // have reset our slot's name (§7.6.2), so re-check now.
                if !self.flow.holding() {
                    self.slot_check_due = true;
                }
                self.flow.on_local_device_activity();
                if (self.slot_check_due || self.last_slot_check.elapsed() > Duration::from_secs(30))
                    && !self.maint_running
                {
                    self.slot_check_due = false;
                    self.last_slot_check = Instant::now();
                    self.start_maintenance(true, true, false);
                }
            }
            DesktopEvent::KeyboardActivity => {
                // The keyboard is awake right now: a good moment to read its slot (it answers
                // HID++ only while awake). Re-check at most once a minute once known.
                let due = self.core.state.own_keyboard.is_none()
                    || self.last_kb_check.elapsed() > Duration::from_secs(60);
                if due && !self.maint_running {
                    self.last_kb_check = Instant::now();
                    // Active here right now: probe even after a recent miss.
                    self.start_maintenance(false, false, true);
                }
            }
            DesktopEvent::EdgeHit { edge, position } => {
                let arrangement: Option<Arrangement> = self.core.state.arrangement();
                let ctrl = self.desktop.as_ref().and_then(|k| k.ctrl_held());
                let now = Instant::now();
                let core = &self.core;
                let present = |h: &str| core.peer_present(h);
                let ctx = EdgeCtx {
                    arrangement: arrangement.as_ref(),
                    own_host: &core.host_id,
                    ctrl_held: ctrl,
                    present: &present,
                    nb_hosts: self.nb_hosts,
                };
                let acts = self.flow.on_edge_hit(edge, position, &ctx, now);
                self.exec_flow(acts).await;
            }
        }
    }

    async fn exec_flow(&mut self, actions: Vec<FlowAction>) {
        for a in actions {
            match a {
                FlowAction::ReplySetCurrentHost { host } => {
                    if let Some(own) = self.core.own_slot {
                        self.send_device_data(
                            &host,
                            &SetCurrentHost {
                                host: u32::from(own),
                            },
                        );
                    }
                }
                FlowAction::SendInitiateFlow {
                    host,
                    edge,
                    position,
                } => self.send_device_data(&host, &InitiateFlow::new(edge, position)),
                FlowAction::Switch {
                    channel,
                    keyboard_channel,
                } => {
                    let kb = keyboard_channel.and_then(|k| {
                        let a = self.core.state.arrangement()?;
                        Some((
                            DeviceIdentity {
                                devid: a.keyboard_id,
                                serial: a.keyboard_serial,
                            },
                            k,
                        ))
                    });
                    let dm = self.dm.clone();
                    // Fire-and-forget; must not block the loop (§7.5.2).
                    tokio::spawn(async move {
                        if let Err(e) = dm.switch(channel, kb).await {
                            warn!("switch failed: {e:#}");
                        }
                    });
                }
                FlowAction::Place { edge, position } => {
                    if let Some(k) = &self.desktop {
                        k.place(edge, position);
                    }
                }
            }
        }
    }

    /// The shared device is on this host: bind it for switching, refresh slot/nb_hosts, and
    /// (re)cache its key.
    /// Watch the receiver for this device's link going up or down (§7.8), once per node.
    /// Runs on its own thread: reads block, and it never writes to the device.
    fn watch_link(&mut self, node: &Path, device_index: u8) {
        if self.watched_node.as_deref() == Some(node) {
            return;
        }
        let watcher = match ConnectionWatcher::open(node) {
            Ok(w) => w,
            Err(e) => {
                debug!(node = %node.display(), "no link watch: {e}");
                return;
            }
        };
        self.watched_node = Some(node.to_owned());
        self.mouse_index = Some(device_index);
        let tx = self.link_tx.clone();
        let spawned = std::thread::Builder::new()
            .name("linflow-link".into())
            .spawn(move || {
                let mut w = watcher;
                loop {
                    match w.next(Duration::from_secs(3600)) {
                        // Every paired device: the mouse's link drives flow state, the others
                        // may be the linked keyboard arriving (`on_link`).
                        Ok(Some(c)) => {
                            if tx.send(c).is_err() {
                                return; // daemon gone
                            }
                        }
                        Ok(_) => {}
                        Err(e) => {
                            debug!("link watch ended: {e}");
                            return;
                        }
                    }
                }
            });
        if let Err(e) = spawned {
            debug!("no link watch thread: {e}");
            self.watched_node = None;
        }
    }

    /// The receiver reported the device's link up (it switched to us) or down (§7.8).
    fn on_link(&mut self, c: Connection) {
        if self.mouse_index != Some(c.device_index) {
            // Another device on the receiver, perhaps the linked keyboard arriving. Reading its
            // slot needs it here; give it a moment to answer HID++ (live: ~0.7 s after link up).
            if c.linked && self.keyboard_slot_needed() {
                self.kb_probe_at = Some(Instant::now() + Duration::from_secs(1));
            }
            return;
        }
        if c.linked {
            debug!("device arrived (receiver link up)");
            // Arrival by any route: the reconnect may have reset our slot's name
            // (§7.6.2), so re-check on the next activity.
            self.slot_check_due = true;
        } else {
            self.flow.on_device_left();
        }
    }

    /// Keyboard link is on and our slot on the linked keyboard is unknown, or missing from the
    /// arrangement (a peer reset it): the other computers can't send the keyboard here.
    fn keyboard_slot_needed(&self) -> bool {
        let Some(a) = self.core.state.arrangement() else {
            return false;
        };
        if !a.keyboard_link() || !self.core.cfg.policy.assert_keyboard_channel {
            return false;
        }
        let known = self
            .core
            .state
            .own_keyboard
            .is_some_and(|k| k.devid == a.keyboard_id && k.serial == a.keyboard_serial);
        let listed = matches!(
            a.locate(&self.core.host_id),
            linflow_proto::arrangement::Located::At(i)
                if a.slots.get(i).is_some_and(|s| s.keyboard_channel().is_some())
        );
        !(known && listed)
    }

    /// Run a pending keyboard probe (see `on_link`).
    fn maybe_probe_keyboard(&mut self) {
        if self.kb_probe_at.is_some_and(|t| Instant::now() >= t) && !self.maint_running {
            self.kb_probe_at = None;
            if self.keyboard_slot_needed() {
                debug!("receiver device arrived; probing the linked keyboard's slot");
                self.start_maintenance(false, false, true);
            }
        }
    }

    /// Hand a snapshot to the writer if state changed and the last save is old enough.
    fn flush_state(&mut self) {
        if self.dirty && self.last_save.elapsed() >= SAVE_EVERY {
            self.dirty = false;
            self.last_save = Instant::now();
            let _ = self.saver.send(Some(self.core.state.clone()));
        }
    }

    /// Known peers' addresses, so the UDP filter still admits a peer that uses another device
    /// (§7.3 report in `on_datagram`).
    fn refresh_peer_ips(&self) {
        self.filter.set_peer_ips(
            self.core
                .state
                .peers
                .values()
                .filter_map(|p| p.last_ip.as_deref()?.parse().ok()),
        );
    }

    async fn on_device_ready(&mut self, f: Found) -> anyhow::Result<()> {
        self.watch_link(&f.node, f.device_index);
        if let (Some(k), Some(p)) = (&self.desktop, crate::desktop::hidraw_product(&f.node)) {
            k.set_receiver_product(p);
        }
        let fresh = std::iter::once(&f.key)
            .chain(f.alt_keys.iter())
            .find(|k| k.identity == self.key.identity)
            .context("device does not match the selected identity")?;
        if f.identity != self.key.identity {
            warn!(
                devid = format_args!("{:#010x}", self.key.identity.devid),
                "devid from an alternate model-id word matched (§7.3)"
            );
        }
        if !fresh.key_equals(self.key.bytes_for_local_cache()) {
            warn!(
                "device key differs from the cached one; using the device's (restart to apply to open sessions)"
            );
            self.key = fresh.clone();
            self.filter.set_keys([self.key.key_id]);
        }
        if let Err(e) = keycache::store(&self.kc_path, &self.key) {
            warn!("could not cache the device key: {e:#}");
        }
        self.dm.select(f.identity).await?;
        self.nb_hosts = Some(f.host_info.nb_hosts);
        let slot = f.host_info.current_host;
        let acts = self.core.set_own_slot_from_device(slot);
        self.exec(acts).await;
        self.core.state.save(&self.state_path)?;
        info!(slot, nb_hosts = f.host_info.nb_hosts, key_id = ?self.key.key_id, "device ready");
        self.flow.on_local_device_activity(); // the scan just reached it on our receiver
        if self.maint_running {
            self.slot_check_due = true;
        } else {
            self.start_maintenance(false, true, false);
        }
        Ok(())
    }

    /// Refresh the cached slot names/OS (§7.6, read-only; cosmetic, for the control interface).
    /// Runs after our own slot was labelled, so our entry shows what we wrote.
    /// Start one maintenance task. `slot`: read our current slot; `full`: also name
    /// our slot, write our OS once and read the labels; the linked keyboard is always checked
    /// (`kb_force` probes even after a recent miss).
    fn start_maintenance(&mut self, slot: bool, full: bool, kb_force: bool) {
        let policy = &self.core.cfg.policy;
        let keyboard = policy
            .assert_keyboard_channel
            .then(|| self.core.state.arrangement())
            .flatten()
            .filter(|a| a.keyboard_link() && a.keyboard_id != 0)
            .map(|a| {
                let kb = DeviceIdentity {
                    devid: a.keyboard_id,
                    serial: a.keyboard_serial,
                };
                (kb, kb_force)
            });
        let job = Job {
            host_info: slot,
            name: (full && policy.write_slot_name)
                .then(short_hostname)
                .flatten()
                .map(|n| (n, policy.shorter_slot_name.into())),
            os: (full && !self.os_slot_done && policy.write_slot_os).then(|| {
                let release =
                    std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
                HostOs::linux_from_release(&release)
            }),
            keyboard,
            labels: full,
            keyboards: std::mem::take(&mut self.kb_scan_due),
        };
        self.maint_running = true;
        tokio::spawn(maint::run(self.dm.clone(), job, self.maint_tx.clone()));
    }

    /// Apply one maintenance result to the core.
    async fn on_maint(&mut self, m: Maint) {
        match m {
            Maint::OwnSlot(slot) => {
                let acts = self.core.set_own_slot_from_device(slot);
                self.exec(acts).await;
            }
            Maint::KeyboardSlot(kb, slot) => {
                let acts = self.core.set_own_keyboard_slot(kb, slot);
                self.exec(acts).await;
            }
            Maint::Labels(new) => {
                if new != self.core.state.slot_labels {
                    debug!(slots = new.len(), "device slot labels updated");
                    self.core.state.slot_labels = new;
                    self.dirty = true;
                }
            }
            Maint::Keyboards(found) => {
                // The linked keyboard answering here also tells us our slot on it.
                let linked = self
                    .core
                    .state
                    .arrangement()
                    .map(|a| (a.keyboard_id, a.keyboard_serial));
                let mine = found
                    .iter()
                    .find(|k| Some((k.devid, k.serial)) == linked)
                    .and_then(|k| k.our_slot.map(|s| (k.identity(), s)));
                if crate::keyboards::merge(&mut self.core.state.keyboards, found) {
                    self.dirty = true;
                }
                if let Some((kb, slot)) = mine {
                    let acts = self.core.set_own_keyboard_slot(kb, slot);
                    self.exec(acts).await;
                }
            }
            Maint::OsWritten => self.os_slot_done = true,
            Maint::Done => self.maint_running = false,
        }
    }
}
