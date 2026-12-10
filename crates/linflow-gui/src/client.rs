// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Follows the daemon on the session bus: reads every property once when it appears and again
//! on each `PropertiesChanged`, and reports `None` while the daemon is not on the bus.

use std::collections::{BTreeMap, HashMap};

use anyhow::Context;
use futures_util::StreamExt;
use linflow_ipc::settings::SettingValue;
use linflow_ipc::{BUS_NAME, LinflowProxy, OBJECT_PATH, Status};
use tracing::debug;
use zbus::fdo::{DBusProxy, PropertiesProxy};
use zbus::names::BusName;
use zbus::proxy::CacheProperties;

async fn fetch(p: &LinflowProxy<'_>) -> zbus::Result<Status> {
    Ok(Status {
        lifecycle: p.lifecycle().await?,
        host_id: p.host_id().await?,
        own_slot: p.own_slot().await?,
        device: p.device().await?,
        holder: p.holder().await?,
        peers: p.peers().await?,
        arrangement: p.arrangement().await?,
        problems: p.problems().await?,
        // Older daemons lack it: show no labels rather than failing.
        device_slots: p.device_slots().await.unwrap_or_default(),
        keyboards: p.keyboards().await.unwrap_or_default(),
    })
}

async fn proxy() -> Result<LinflowProxy<'static>, String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("no session bus: {e}"))?;
    LinflowProxy::new(&conn)
        .await
        .map_err(|e| format!("daemon not reachable: {e}"))
}

fn user_message(e: zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(_, Some(msg), _) => msg,
        // Standard errors (InvalidArgs, Failed, ...): the text only, not the D-Bus name.
        zbus::Error::FDO(e) => {
            use zbus::DBusError as _;
            e.description().map_or_else(|| e.to_string(), str::to_owned)
        }
        other => other.to_string(),
    }
}

/// Turn "crossing requires Ctrl" on or off for the group.
pub async fn set_ctrl_required(on: bool) -> Result<(), String> {
    proxy()
        .await?
        .set_ctrl_required(on)
        .await
        .map_err(user_message)
}

/// Link another keyboard for the group, by its reference from `Keyboards`.
pub async fn set_linked_keyboard(reference: &str) -> Result<(), String> {
    proxy()
        .await?
        .set_linked_keyboard(reference)
        .await
        .map_err(user_message)
}

/// Ask the daemon to look for keyboards on this computer now.
pub async fn refresh_keyboards() -> Result<(), String> {
    proxy()
        .await?
        .refresh_keyboards()
        .await
        .map_err(user_message)
}

/// Turn "keyboard follows the mouse" on or off for the group.
pub async fn set_keyboard_link(on: bool) -> Result<(), String> {
    proxy()
        .await?
        .set_keyboard_link(on)
        .await
        .map_err(user_message)
}

/// Disable or enable a computer for the group.
pub async fn set_computer_enabled(host_id: &str, on: bool) -> Result<(), String> {
    proxy()
        .await?
        .set_computer_enabled(host_id, on)
        .await
        .map_err(user_message)
}

/// Remove a computer from the group (§8.8; two-computer groups only).
pub async fn remove_computer(host_id: &str) -> Result<(), String> {
    proxy()
        .await?
        .remove_computer(host_id)
        .await
        .map_err(user_message)
}

/// Start the experimental add mode; returns how many seconds it lasts.
pub async fn start_add() -> Result<u32, String> {
    proxy().await?.start_add().await.map_err(user_message)
}

/// End add mode early.
pub async fn stop_add() -> Result<(), String> {
    proxy().await?.stop_add().await.map_err(user_message)
}

/// Ask the daemon to restart itself.
pub async fn restart() -> Result<(), String> {
    proxy().await?.restart().await.map_err(user_message)
}

/// The daemon's editable settings.
pub async fn get_settings() -> Result<BTreeMap<String, SettingValue>, String> {
    let all = proxy().await?.get_settings().await.map_err(user_message)?;
    Ok(all
        .into_iter()
        .filter_map(|(k, v)| SettingValue::from_value(&v).map(|s| (k, s)))
        .collect())
}

/// Change one setting. Returns the keys still waiting for a daemon restart.
pub async fn set_settings(key: &str, value: SettingValue) -> Result<Vec<String>, String> {
    let changes = HashMap::from([(key, value.to_value())]);
    proxy()
        .await?
        .set_settings(changes)
        .await
        .map_err(user_message)
}

/// Ask the daemon to rearrange. `Err` carries a message for the user.
pub async fn set_arrangement(vertical: bool, order: Vec<String>) -> Result<(), String> {
    let conn = zbus::Connection::session()
        .await
        .map_err(|e| format!("no session bus: {e}"))?;
    let proxy = LinflowProxy::new(&conn)
        .await
        .map_err(|e| format!("daemon not reachable: {e}"))?;
    let refs: Vec<&str> = order.iter().map(String::as_str).collect();
    let layout = if vertical { "vertical" } else { "horizontal" };
    proxy
        .set_arrangement(layout, &refs)
        .await
        .map_err(|e| match e {
            zbus::Error::MethodError(_, Some(msg), _) => msg,
            other => other.to_string(),
        })
}

/// Run until the bus connection fails. `on_update` is called with every new reading.
pub async fn watch(on_update: impl Fn(Option<Status>)) -> anyhow::Result<()> {
    let conn = zbus::Connection::session()
        .await
        .context("connecting to the session bus")?;
    // Read live every time: the signal only says something changed.
    let proxy = LinflowProxy::builder(&conn)
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    let props = PropertiesProxy::builder(&conn)
        .destination(BUS_NAME)
        .path(OBJECT_PATH)
        .build()
        .await?;
    let dbus = DBusProxy::new(&conn).await?;

    let mut changed = props.receive_properties_changed().await?;
    let mut owner = dbus
        .receive_name_owner_changed_with_args(&[(0, BUS_NAME)])
        .await?;

    let refresh = || async {
        let name = BusName::try_from(BUS_NAME).ok();
        let up = match name {
            Some(n) => dbus.name_has_owner(n).await.unwrap_or(false),
            None => false,
        };
        if !up {
            return None;
        }
        match fetch(&proxy).await {
            Ok(s) => Some(s),
            Err(e) => {
                debug!("reading daemon status: {e}");
                None
            }
        }
    };

    on_update(refresh().await);
    loop {
        tokio::select! {
            Some(_) = changed.next() => on_update(refresh().await),
            Some(_) = owner.next() => on_update(refresh().await),
            else => anyhow::bail!("session bus signal streams ended"),
        }
    }
}
