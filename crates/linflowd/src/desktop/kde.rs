// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! KDE Plasma (Wayland) backend: KWin script + evdev + uinput. Local integration only; nothing
//! here is protocol.

use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, EventSummary, EventType, InputEvent, KeyCode, RelativeAxisCode};
use linflow_proto::packets::Edge;
use tokio::sync::{Notify, mpsc};
use tracing::{debug, info, warn};
use zbus::message::Header;

use super::Desktop;
use super::DesktopEvent;
use super::geometry::{Rect, Screens};
use crate::config::FlowConfig;

const BUS_NAME: &str = "org.linflow.Daemon";
const OBJ_PATH: &str = "/org/linflow/Daemon";
const SCRIPT_NAME: &str = "linflow";

const KWIN_SCRIPT: &str = r#"// linflow: report cursor position and screen layout to linflowd.
function lfCall(method, arg) {
    callDBus("org.linflow.Daemon", "/org/linflow/Daemon", "org.linflow.Daemon", method, arg);
}
function lfCursor() {
    var p = workspace.cursorPos;
    lfCall("Cursor", p.x + "," + p.y);
}
function lfScreens() {
    var out = [];
    var s = workspace.screens;
    for (var i = 0; i < s.length; i++) {
        var g = s[i].geometry;
        out.push([g.x, g.y, g.width, g.height].join(","));
    }
    lfCall("Screens", out.join(";"));
}
workspace.cursorPosChanged.connect(lfCursor);
workspace.screensChanged.connect(lfScreens);
lfScreens();
lfCursor();
"#;

#[derive(Debug, Default)]
struct Shared {
    cursor: Option<(i32, i32)>,
    /// Incremented on every cursor report, so placement can wait for fresh feedback.
    cursor_seq: u64,
    screens: Screens,
    /// USB product id of the receiver the shared device is on, once found.
    receiver_product: Option<u16>,
}

struct Svc {
    shared: Arc<Mutex<Shared>>,
    cursor_moved: Arc<Notify>,
    /// KWin's unique bus name, as last looked up.
    kwin: Mutex<Option<String>>,
}

impl Svc {
    /// Whether a call came from KWin (our script runs inside it). Any other process on the
    /// session bus could otherwise fake cursor positions and trigger a flow-out (local policy).
    /// The owner is looked up again if it changed (KWin restart).
    async fn sent_by_kwin(&self, hdr: &Header<'_>, conn: &zbus::Connection) -> bool {
        let Some(sender) = hdr.sender().map(|s| s.as_str().to_owned()) else {
            return false;
        };
        if self.kwin.lock().ok().and_then(|k| k.clone()).as_deref() == Some(sender.as_str()) {
            return true;
        }
        let owner = async {
            let proxy = zbus::fdo::DBusProxy::new(conn).await.ok()?;
            let name = zbus::names::BusName::try_from("org.kde.KWin").ok()?;
            proxy.get_name_owner(name).await.ok()
        }
        .await;
        let Some(owner) = owner.map(|o| o.as_str().to_owned()) else {
            return false;
        };
        let ok = owner == sender;
        if let Ok(mut k) = self.kwin.lock() {
            *k = Some(owner);
        }
        if !ok {
            debug!(%sender, "desktop callback from a process other than KWin; ignored");
        }
        ok
    }
}

#[zbus::interface(name = "org.linflow.Daemon")]
impl Svc {
    async fn cursor(
        &self,
        pos: String,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) {
        if !self.sent_by_kwin(&hdr, conn).await {
            return;
        }
        let mut it = pos.split(',').filter_map(|v| v.trim().parse::<f64>().ok());
        if let (Some(x), Some(y)) = (it.next(), it.next()) {
            if let Ok(mut s) = self.shared.lock() {
                s.cursor = Some((x as i32, y as i32));
                s.cursor_seq = s.cursor_seq.wrapping_add(1);
            }
            self.cursor_moved.notify_waiters();
        }
    }

    async fn screens(
        &self,
        spec: String,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
    ) {
        if !self.sent_by_kwin(&hdr, conn).await {
            return;
        }
        let rects: Vec<Rect> = spec
            .split(';')
            .filter_map(|r| {
                let v: Vec<i32> = r
                    .split(',')
                    .filter_map(|n| n.trim().parse::<f64>().ok().map(|f| f as i32))
                    .collect();
                match v[..] {
                    [x, y, w, h] if w > 0 && h > 0 => Some(Rect { x, y, w, h }),
                    _ => None,
                }
            })
            .collect();
        info!(screens = ?rects, "desktop layout");
        if let Ok(mut s) = self.shared.lock() {
            s.screens = Screens(rects);
        }
    }
}

/// Handle to the running backend.
#[derive(Clone)]
pub struct Kde {
    place_tx: mpsc::UnboundedSender<(Edge, f32)>,
    keyboards: Arc<Mutex<Vec<evdev::Device>>>,
    conn: zbus::Connection,
    shared: Arc<Mutex<Shared>>,
}

impl std::fmt::Debug for Kde {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kde").finish_non_exhaustive()
    }
}

impl Kde {
    /// Start: D-Bus service, KWin script, evdev reader for the mouse (`wpid`), uinput pointer.
    pub async fn start(
        cfg: FlowConfig,
        wpid: u16,
        events: mpsc::UnboundedSender<DesktopEvent>,
    ) -> anyhow::Result<Self> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let moved = Arc::new(Notify::new());
        let conn = zbus::connection::Builder::session()
            .name(BUS_NAME)
            .serve_at(
                OBJ_PATH,
                Svc {
                    shared: shared.clone(),
                    cursor_moved: moved.clone(),
                    kwin: Mutex::new(None),
                },
            )
            .build()
            .await
            .context("D-Bus session connection")?;
        load_kwin_script(&conn).await?;

        let keyboards = Arc::new(Mutex::new(open_keyboards()));
        let (place_tx, place_rx) = mpsc::unbounded_channel();
        tokio::spawn(placement_task(cfg.clone(), shared.clone(), moved, place_rx));
        tokio::spawn(keyboard_task(events.clone()));
        tokio::spawn(mouse_task(cfg, wpid, shared.clone(), events));
        Ok(Self {
            place_tx,
            keyboards,
            conn,
            shared,
        })
    }
}

impl Desktop for Kde {
    fn place(&self, edge: Edge, position: f32) {
        let _ = self.place_tx.send((edge, position));
    }

    /// Ctrl state from any keyboard; `None` if none can be read (fail closed, §6.8).
    fn ctrl_held(&self) -> Option<bool> {
        let kbs = self.keyboards.lock().ok()?;
        let mut readable = false;
        for k in kbs.iter() {
            if let Ok(state) = k.get_key_state() {
                readable = true;
                if state.contains(KeyCode::KEY_LEFTCTRL) || state.contains(KeyCode::KEY_RIGHTCTRL) {
                    return Some(true);
                }
            }
        }
        readable.then_some(false)
    }

    fn set_receiver_product(&self, product: u16) {
        if let Ok(mut s) = self.shared.lock() {
            s.receiver_product = Some(product);
        }
    }

    /// Best-effort unload of the KWin script on shutdown.
    fn stop(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let _ = self
                .conn
                .call_method(
                    Some("org.kde.KWin"),
                    "/Scripting",
                    Some("org.kde.kwin.Scripting"),
                    "unloadScript",
                    &(SCRIPT_NAME,),
                )
                .await;
        })
    }
}

async fn load_kwin_script(conn: &zbus::Connection) -> anyhow::Result<()> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .context("XDG_RUNTIME_DIR not set (not in a desktop session?)")?
        .join("linflow");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("kwin-linflow.js");
    std::fs::write(&path, KWIN_SCRIPT)?;
    let path_s = path.to_string_lossy().into_owned();

    let _ = conn
        .call_method(
            Some("org.kde.KWin"),
            "/Scripting",
            Some("org.kde.kwin.Scripting"),
            "unloadScript",
            &(SCRIPT_NAME,),
        )
        .await;
    let reply = conn
        .call_method(
            Some("org.kde.KWin"),
            "/Scripting",
            Some("org.kde.kwin.Scripting"),
            "loadScript",
            &(path_s.as_str(), SCRIPT_NAME),
        )
        .await
        .context("KWin loadScript (is this KDE Plasma?)")?;
    let id: i32 = reply.body().deserialize()?;
    if id < 0 {
        bail!("KWin refused the script (id {id})");
    }
    // Not `/Scripting/Script{id}.run`: KWin reuses ids after unloads, while the old D-Bus
    // object keeps the path, so `run` can hit a dead instance and the new script never starts
    // (seen live on Plasma 6). `start` runs every loaded-but-not-running script.
    conn.call_method(
        Some("org.kde.KWin"),
        "/Scripting",
        Some("org.kde.kwin.Scripting"),
        "start",
        &(),
    )
    .await
    .context("KWin script start")?;
    info!("KWin script loaded");
    Ok(())
}

fn open_keyboards() -> Vec<evdev::Device> {
    evdev::enumerate()
        .map(|(_, d)| d)
        .filter(|d| {
            d.supported_keys()
                .is_some_and(|k| k.contains(KeyCode::KEY_LEFTCTRL))
        })
        .collect()
}

/// Whether an evdev node may carry the shared mouse (local policy): Logitech vendor, relative
/// motion, and product = `wpid` (a per-device node, or Bluetooth) or = the receiver's product
/// (receivers that do not split per-device nodes, e.g. Bolt). A virtual node that re-emits the
/// receiver, from another tool that grabs it, matches too, which is the point. Until the
/// receiver is known, any Logitech pointer qualifies, so arrival can still trigger binding.
fn is_mouse_node(id: &evdev::InputId, rel_x: bool, wpid: u16, receiver: Option<u16>) -> bool {
    id.vendor() == 0x046d
        && rel_x
        && (id.product() == wpid || receiver.is_none_or(|r| id.product() == r))
}

struct EdgeState {
    pressure: [i32; 4],
    armed: [bool; 4],
}

fn idx(e: Edge) -> usize {
    e as usize
}

/// Watch every node that may carry the shared mouse, and pick up nodes that appear later: other
/// tools can grab the real node and re-emit it on a virtual one at any time.
async fn mouse_task(
    cfg: FlowConfig,
    wpid: u16,
    shared: Arc<Mutex<Shared>>,
    events: mpsc::UnboundedSender<DesktopEvent>,
) {
    let watched: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
    loop {
        let receiver = shared.lock().ok().and_then(|s| s.receiver_product);
        for (path, d) in evdev::enumerate() {
            let rel_x = d
                .supported_relative_axes()
                .is_some_and(|r| r.contains(RelativeAxisCode::REL_X));
            if !is_mouse_node(&d.input_id(), rel_x, wpid, receiver) {
                continue;
            }
            if !watched.lock().is_ok_and(|mut w| w.insert(path.clone())) {
                continue;
            }
            info!(path = %path.display(), name = d.name().unwrap_or("?"), "watching mouse input node");
            let (cfg, shared, events, watched) =
                (cfg.clone(), shared.clone(), events.clone(), watched.clone());
            tokio::spawn(async move {
                mouse_reader(cfg, wpid, d, shared, events).await;
                debug!(path = %path.display(), "stopped watching mouse input node");
                if let Ok(mut w) = watched.lock() {
                    w.remove(&path);
                }
            });
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// Edge pressure on one node. Each node keeps its own pressure; if two nodes carry the same
/// motion, the flow debounce absorbs the second hit.
async fn mouse_reader(
    cfg: FlowConfig,
    wpid: u16,
    dev: evdev::Device,
    shared: Arc<Mutex<Shared>>,
    events: mpsc::UnboundedSender<DesktopEvent>,
) {
    let id = dev.input_id();
    let mut stream = match dev.into_event_stream() {
        Ok(s) => s,
        Err(e) => {
            warn!("evdev stream: {e}");
            return;
        }
    };
    let mut st = EdgeState {
        pressure: [0; 4],
        armed: [true; 4],
    };
    let mut last_activity = Instant::now() - Duration::from_secs(10);
    loop {
        let ev = match stream.next_event().await {
            Ok(ev) => ev,
            Err(e) => {
                debug!("evdev read: {e}");
                return;
            }
        };
        let (dx, dy) = match ev.destructure() {
            EventSummary::RelativeAxis(_, RelativeAxisCode::REL_X, v) => (v, 0),
            EventSummary::RelativeAxis(_, RelativeAxisCode::REL_Y, v) => (0, v),
            _ => continue,
        };
        let (cursor, screens, receiver) = match shared.lock() {
            Ok(s) => (s.cursor, s.screens.clone(), s.receiver_product),
            Err(_) => continue,
        };
        // Watched before the receiver was known, and it is not on it: another mouse.
        if !is_mouse_node(&id, true, wpid, receiver) {
            return;
        }
        if last_activity.elapsed() > Duration::from_millis(500) {
            last_activity = Instant::now();
            let _ = events.send(DesktopEvent::LocalActivity);
        }
        let (Some((x, y)), Some(bbox)) = (cursor, screens.bbox()) else {
            continue;
        };
        // Re-arm edges the pointer has moved away from (§6.8 no bounce-back).
        for e in Edge::ALL {
            let dist = match e {
                Edge::Left => x - bbox.x,
                Edge::Right => bbox.x + bbox.w - 1 - x,
                Edge::Top => y - bbox.y,
                Edge::Bottom => bbox.y + bbox.h - 1 - y,
            };
            if dist >= cfg.rearm_px {
                st.armed[idx(e)] = true;
            }
        }
        let pushes = [
            (Edge::Left, -dx),
            (Edge::Right, dx),
            (Edge::Top, -dy),
            (Edge::Bottom, dy),
        ];
        for (e, push) in pushes {
            if push == 0 {
                continue;
            }
            let i = idx(e);
            if push > 0 && st.armed[i] && screens.on_outer_edge(x, y, e) {
                st.pressure[i] += push;
                if st.pressure[i] >= cfg.edge_pressure {
                    st.pressure[i] = 0;
                    st.armed[i] = false;
                    if let Some(position) = screens.normalize(x, y, e) {
                        let _ = events.send(DesktopEvent::EdgeHit { edge: e, position });
                    }
                }
            } else {
                st.pressure[i] = 0;
            }
        }
    }
}

fn virtual_pointer() -> anyhow::Result<VirtualDevice> {
    let mut keys = AttributeSet::<KeyCode>::new();
    keys.insert(KeyCode::BTN_LEFT);
    let mut rel = AttributeSet::<RelativeAxisCode>::new();
    rel.insert(RelativeAxisCode::REL_X);
    rel.insert(RelativeAxisCode::REL_Y);
    Ok(VirtualDevice::builder()?
        .name("linflow pointer")
        .with_keys(&keys)?
        .with_relative_axes(&rel)?
        .build()?)
}

/// Closed-loop relative placement (§6.7): read cursor, inject remaining offset, repeat.
async fn placement_task(
    cfg: FlowConfig,
    shared: Arc<Mutex<Shared>>,
    moved: Arc<Notify>,
    mut rx: mpsc::UnboundedReceiver<(Edge, f32)>,
) {
    let mut dev = match virtual_pointer() {
        Ok(d) => Some(d),
        Err(e) => {
            warn!("uinput unavailable, cursor placement disabled: {e:#}");
            None
        }
    };
    while let Some((edge, position)) = rx.recv().await {
        let Some(dev) = dev.as_mut() else { continue };
        let target = shared
            .lock()
            .ok()
            .and_then(|s| s.screens.entry_point(edge, position, cfg.inset_px));
        let Some((tx, ty)) = target else {
            warn!("no screen layout yet; cannot place cursor");
            continue;
        };
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            let Some(((cx, cy), seq)) = shared
                .lock()
                .ok()
                .and_then(|s| Some((s.cursor?, s.cursor_seq)))
            else {
                warn!("no cursor position from KWin yet; cannot place");
                break;
            };
            debug!(cx, cy, tx, ty, "placing");
            let (dx, dy) = (tx - cx, ty - cy);
            if dx.abs() <= 2 && dy.abs() <= 2 {
                break;
            }
            // Damped step absorbs pointer acceleration.
            let step = |d: i32| if d.abs() > 4 { d / 2 } else { d };
            let evs = [
                InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_X.0, step(dx)),
                InputEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_Y.0, step(dy)),
            ];
            if let Err(e) = dev.emit(&evs) {
                warn!("uinput emit: {e}");
                break;
            }
            // Wait for KWin to report the move before stepping again, so steps never pile up
            // on stale feedback.
            let wait_until = Instant::now() + Duration::from_millis(150);
            loop {
                let notified = moved.notified();
                if shared.lock().map(|s| s.cursor_seq != seq).unwrap_or(true)
                    || Instant::now() >= wait_until
                {
                    break;
                }
                let _ = tokio::time::timeout(Duration::from_millis(20), notified).await;
            }
        }
        debug!(?edge, position, "placement done");
    }
}

/// Report typing on Logitech keyboards (throttled), so the daemon can talk to the keyboard over
/// HID++ while it is awake. Only the fact that a key was pressed is reported, never which key.
async fn keyboard_task(events: mpsc::UnboundedSender<DesktopEvent>) {
    let nodes: Vec<evdev::Device> = evdev::enumerate()
        .map(|(_, d)| d)
        .filter(|d| {
            d.input_id().vendor() == 0x046d
                && d.supported_keys()
                    .is_some_and(|k| k.contains(KeyCode::KEY_A))
        })
        .collect();
    if nodes.is_empty() {
        debug!("no Logitech keyboard input node; keyboard activity not tracked");
        return;
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<()>();
    for d in nodes {
        let tx = tx.clone();
        tokio::spawn(async move {
            let Ok(mut stream) = d.into_event_stream() else {
                return;
            };
            while let Ok(ev) = stream.next_event().await {
                if ev.event_type() == EventType::KEY && tx.send(()).is_err() {
                    return;
                }
            }
        });
    }
    drop(tx);
    let mut last = Instant::now() - Duration::from_secs(10);
    while rx.recv().await.is_some() {
        if last.elapsed() >= Duration::from_secs(2) {
            last = Instant::now();
            if events.send(DesktopEvent::KeyboardActivity).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod mouse_node_tests {
    use super::*;
    use evdev::{BusType, InputId};

    fn id(vendor: u16, product: u16) -> InputId {
        InputId::new(BusType::BUS_USB, vendor, product, 0)
    }

    #[test]
    fn mouse_nodes_follow_wpid_and_receiver() {
        let (wpid, bolt, other) = (0xb034, 0xc548, 0x0af7);
        // Per-device node or Bluetooth: always.
        assert!(is_mouse_node(&id(0x046d, wpid), true, wpid, Some(bolt)));
        // Bolt receiver node, and a virtual node re-emitting it (another tool's grab).
        assert!(is_mouse_node(&id(0x046d, bolt), true, wpid, Some(bolt)));
        // Another Logitech mouse on its own receiver: only before the receiver is known.
        assert!(!is_mouse_node(&id(0x046d, other), true, wpid, Some(bolt)));
        assert!(is_mouse_node(&id(0x046d, other), true, wpid, None));
        // Not Logitech, or no relative motion (our own uinput pointer has vendor 0).
        assert!(!is_mouse_node(&id(0, 0), true, wpid, None));
        assert!(!is_mouse_node(&id(0x046d, bolt), false, wpid, Some(bolt)));
    }
}
