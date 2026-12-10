// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! The control interface on the session bus (local policy). Serves the latest
//! [`Status`] from a watch channel and emits `PropertiesChanged` for each field that changed.
//! The daemon loop never waits on D-Bus: it only writes the watch channel.

use anyhow::Context;
use linflow_ipc::{
    ArrangementStatus, BUS_NAME, DeviceSlot, DeviceStatus, KeyboardStatus, OBJECT_PATH, PeerStatus,
    Problem, Status,
};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use linflow_ipc::settings::SettingValue;
use zbus::OwnedVariant;

use linflow_proto::arrangement::{LAYOUT_HORIZONTAL, LAYOUT_VERTICAL, Layout};
use tokio::sync::{mpsc, oneshot, watch};
use tracing::{debug, warn};
use zbus::fdo;
use zbus::object_server::InterfaceRef;

/// A request from a client that the daemon loop must carry out.
#[derive(Debug)]
pub enum Command {
    GetSettings {
        reply: oneshot::Sender<BTreeMap<String, SettingValue>>,
    },
    SetCtrlRequired {
        on: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    SetKeyboardLink {
        on: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    SetEnabled {
        host_id: String,
        on: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    RemoveComputer {
        host_id: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    SetLinkedKeyboard {
        reference: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    RefreshKeyboards {
        reply: oneshot::Sender<()>,
    },
    Restart {
        reply: oneshot::Sender<()>,
    },
    StartAdd {
        reply: oneshot::Sender<u32>,
    },
    StopAdd {
        reply: oneshot::Sender<()>,
    },
    SetSettings {
        changes: BTreeMap<String, SettingValue>,
        reply: oneshot::Sender<Result<Vec<String>, String>>,
    },
    SetArrangement {
        layout: Layout,
        order: Vec<String>,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

pub struct Iface {
    rx: watch::Receiver<Status>,
    cmd: mpsc::UnboundedSender<Command>,
}

impl Iface {
    fn send(&self, c: Command) -> fdo::Result<()> {
        self.cmd
            .send(c)
            .map_err(|_| fdo::Error::Failed("the daemon is shutting down".to_owned()))
    }

    async fn wait<T>(answer: oneshot::Receiver<T>) -> fdo::Result<T> {
        match tokio::time::timeout(Duration::from_secs(5), answer).await {
            Ok(Ok(v)) => Ok(v),
            _ => Err(fdo::Error::Failed(
                "the daemon did not answer (still starting?)".to_owned(),
            )),
        }
    }
}

// The interface name must be a literal here; `interface_name_matches` ties it to the constant.
#[zbus::interface(name = "io.github.logannetworking.Linflow1")]
impl Iface {
    #[zbus(property)]
    fn lifecycle(&self) -> String {
        self.rx.borrow().lifecycle.clone()
    }

    #[zbus(property)]
    fn host_id(&self) -> String {
        self.rx.borrow().host_id.clone()
    }

    #[zbus(property)]
    fn own_slot(&self) -> i32 {
        self.rx.borrow().own_slot
    }

    #[zbus(property)]
    fn device(&self) -> DeviceStatus {
        self.rx.borrow().device.clone()
    }

    #[zbus(property)]
    fn holder(&self) -> String {
        self.rx.borrow().holder.clone()
    }

    #[zbus(property)]
    fn peers(&self) -> Vec<PeerStatus> {
        self.rx.borrow().peers.clone()
    }

    #[zbus(property)]
    fn arrangement(&self) -> ArrangementStatus {
        self.rx.borrow().arrangement.clone()
    }

    #[zbus(property)]
    fn problems(&self) -> Vec<Problem> {
        self.rx.borrow().problems.clone()
    }

    #[zbus(property)]
    fn device_slots(&self) -> Vec<DeviceSlot> {
        self.rx.borrow().device_slots.clone()
    }

    async fn set_ctrl_required(&self, on: bool) -> fdo::Result<()> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::SetCtrlRequired { on, reply })?;
        Self::wait(answer).await?.map_err(fdo::Error::InvalidArgs)
    }

    #[zbus(property)]
    fn keyboards(&self) -> Vec<KeyboardStatus> {
        self.rx.borrow().keyboards.clone()
    }

    async fn set_linked_keyboard(&self, reference: String) -> fdo::Result<()> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::SetLinkedKeyboard { reference, reply })?;
        Self::wait(answer).await?.map_err(fdo::Error::InvalidArgs)
    }

    async fn refresh_keyboards(&self) -> fdo::Result<()> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::RefreshKeyboards { reply })?;
        Self::wait(answer).await
    }

    async fn set_keyboard_link(&self, on: bool) -> fdo::Result<()> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::SetKeyboardLink { on, reply })?;
        Self::wait(answer).await?.map_err(fdo::Error::InvalidArgs)
    }

    async fn set_computer_enabled(&self, host_id: String, on: bool) -> fdo::Result<()> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::SetEnabled { host_id, on, reply })?;
        Self::wait(answer).await?.map_err(fdo::Error::InvalidArgs)
    }

    async fn remove_computer(&self, host_id: String) -> fdo::Result<()> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::RemoveComputer { host_id, reply })?;
        Self::wait(answer).await?.map_err(fdo::Error::InvalidArgs)
    }

    async fn start_add(&self) -> fdo::Result<u32> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::StartAdd { reply })?;
        Self::wait(answer).await
    }

    async fn stop_add(&self) -> fdo::Result<()> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::StopAdd { reply })?;
        Self::wait(answer).await
    }

    async fn restart(&self) -> fdo::Result<()> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::Restart { reply })?;
        Self::wait(answer).await
    }

    async fn get_settings(&self) -> fdo::Result<HashMap<String, OwnedVariant>> {
        let (reply, answer) = oneshot::channel();
        self.send(Command::GetSettings { reply })?;
        let all = Self::wait(answer).await?;
        Ok(all
            .into_iter()
            .map(|(k, v)| (k, v.to_owned_value()))
            .collect())
    }

    async fn set_settings(
        &self,
        changes: HashMap<String, OwnedVariant>,
    ) -> fdo::Result<Vec<String>> {
        let changes = changes
            .into_iter()
            .map(|(k, v)| match SettingValue::from_value(&v) {
                Some(s) => Ok((k, s)),
                None => Err(fdo::Error::InvalidArgs(format!(
                    "{k}: unsupported value type"
                ))),
            })
            .collect::<fdo::Result<BTreeMap<_, _>>>()?;
        let (reply, answer) = oneshot::channel();
        self.send(Command::SetSettings { changes, reply })?;
        Self::wait(answer).await?.map_err(fdo::Error::InvalidArgs)
    }

    async fn set_arrangement(&self, layout: String, order: Vec<String>) -> fdo::Result<()> {
        let layout = match layout.as_str() {
            LAYOUT_HORIZONTAL => Layout::Horizontal,
            LAYOUT_VERTICAL => Layout::Vertical,
            other => {
                return Err(fdo::Error::InvalidArgs(format!(
                    "layout must be \"{LAYOUT_HORIZONTAL}\" or \"{LAYOUT_VERTICAL}\", not {other:?}"
                )));
            }
        };
        let (reply, answer) = oneshot::channel();
        self.cmd
            .send(Command::SetArrangement {
                layout,
                order,
                reply,
            })
            .map_err(|_| fdo::Error::Failed("the daemon is shutting down".to_owned()))?;
        match tokio::time::timeout(Duration::from_secs(5), answer).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(e))) => Err(fdo::Error::InvalidArgs(e)),
            _ => Err(fdo::Error::Failed(
                "the daemon did not answer (still starting?)".to_owned(),
            )),
        }
    }
}

/// Connect to the session bus, own [`BUS_NAME`] and serve `rx`. The returned connection must
/// be kept alive for as long as the service should exist.
pub async fn serve(
    rx: watch::Receiver<Status>,
    cmd: mpsc::UnboundedSender<Command>,
) -> anyhow::Result<zbus::Connection> {
    serve_as(rx, cmd, BUS_NAME).await
}

async fn serve_as(
    rx: watch::Receiver<Status>,
    cmd: mpsc::UnboundedSender<Command>,
    name: &str,
) -> anyhow::Result<zbus::Connection> {
    let conn = zbus::connection::Builder::session()
        .name(name.to_owned())
        .serve_at(
            OBJECT_PATH,
            Iface {
                rx: rx.clone(),
                cmd,
            },
        )
        .build()
        .await
        .with_context(|| format!("owning {name} on the session bus"))?;
    let iface = conn
        .object_server()
        .interface::<_, Iface>(OBJECT_PATH)
        .await?;
    tokio::spawn(notify_changes(iface, rx));
    Ok(conn)
}

/// Emit `PropertiesChanged` for every field that differs from the last published status.
async fn notify_changes(iface: InterfaceRef<Iface>, mut rx: watch::Receiver<Status>) {
    let mut prev = rx.borrow_and_update().clone();
    while rx.changed().await.is_ok() {
        let cur = rx.borrow_and_update().clone();
        if let Err(e) = emit_diff(&iface, &prev, &cur).await {
            warn!("D-Bus property notification failed: {e}");
        }
        prev = cur;
    }
    debug!("status channel closed; D-Bus notifications stopped");
}

async fn emit_diff(iface: &InterfaceRef<Iface>, prev: &Status, cur: &Status) -> zbus::Result<()> {
    let em = iface.signal_emitter();
    let i = iface.get().await;
    if prev.lifecycle != cur.lifecycle {
        i.lifecycle_changed(em).await?;
    }
    if prev.host_id != cur.host_id {
        i.host_id_changed(em).await?;
    }
    if prev.own_slot != cur.own_slot {
        i.own_slot_changed(em).await?;
    }
    if prev.device != cur.device {
        i.device_changed(em).await?;
    }
    if prev.holder != cur.holder {
        i.holder_changed(em).await?;
    }
    if prev.peers != cur.peers {
        i.peers_changed(em).await?;
    }
    if prev.arrangement != cur.arrangement {
        i.arrangement_changed(em).await?;
    }
    if prev.problems != cur.problems {
        i.problems_changed(em).await?;
    }
    if prev.device_slots != cur.device_slots {
        i.device_slots_changed(em).await?;
    }
    if prev.keyboards != cur.keyboards {
        i.keyboards_changed(em).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use futures_util::StreamExt;
    use linflow_ipc::{INTERFACE, LinflowProxy};
    use zbus::names::InterfaceName;

    #[test]
    fn interface_name_matches() {
        assert_eq!(
            <Iface as zbus::object_server::Interface>::name(),
            InterfaceName::from_static_str_unchecked(INTERFACE)
        );
    }

    /// End-to-end over the real session bus under a test-only name: properties read back
    /// through the client proxy, and a change arrives as `PropertiesChanged`. Skipped when no
    /// session bus is available (CI, containers).
    #[tokio::test]
    async fn round_trip_over_session_bus() {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            eprintln!("no session bus; skipping");
            return;
        }
        let name = format!("{BUS_NAME}.Test{}", std::process::id());
        let mut st = Status::starting("linux-a");
        let (tx, rx) = watch::channel(st.clone());
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let _server = serve_as(rx, cmd_tx, &name).await.expect("serve");
        // Stand-in daemon loop: accept one order, refuse anything else.
        tokio::spawn(async move {
            while let Some(Command::SetArrangement {
                layout,
                order,
                reply,
            }) = cmd_rx.recv().await
            {
                let ok = layout == Layout::Vertical && order == ["peer-b", "linux-a"];
                let _ = reply.send(if ok {
                    Ok(())
                } else {
                    Err("bad order".to_owned())
                });
            }
        });

        let client = zbus::Connection::session().await.unwrap();
        let proxy = LinflowProxy::builder(&client)
            .destination(name.as_str())
            .build()
            .await
            .unwrap();
        assert_eq!(proxy.lifecycle().await.unwrap(), "starting");
        assert_eq!(proxy.own_slot().await.unwrap(), -1);
        assert_eq!(proxy.problems().await.unwrap(), st.problems);

        let mut changes = proxy.receive_holder_changed().await;
        st.holder = "peer-b".to_owned();
        st.peers.push(PeerStatus {
            host_id: "peer-b".to_owned(),
            slot: 1,
            session: "connected".to_owned(),
            ..Default::default()
        });
        tx.send(st.clone()).unwrap();
        // The stream yields the cached value first, then each change.
        let wait = async {
            while let Some(ch) = changes.next().await {
                if ch.get().await.unwrap() == "peer-b" {
                    return true;
                }
            }
            false
        };
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), wait)
            .await
            .expect("PropertiesChanged within 5 s");
        assert!(got, "stream ended before the change arrived");
        // The other properties' signals may still be in flight (holder is emitted first), so
        // read them from the bus, not from the proxy's cache.
        let proxy = LinflowProxy::builder(&client)
            .destination(name.as_str())
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
            .unwrap();
        assert_eq!(proxy.peers().await.unwrap(), st.peers);
        assert_eq!(proxy.arrangement().await.unwrap(), st.arrangement);
        assert_eq!(proxy.device().await.unwrap(), st.device);
        assert_eq!(proxy.device_slots().await.unwrap(), st.device_slots);

        proxy
            .set_arrangement("vertical", &["peer-b", "linux-a"])
            .await
            .unwrap();
        let err = proxy
            .set_arrangement("vertical", &["linux-a"])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("bad order"), "{err}");
        let err = proxy
            .set_arrangement("left-top", &["peer-b", "linux-a"])
            .await
            .unwrap_err();
        assert!(err.to_string().contains("layout must be"), "{err}");
    }
}
