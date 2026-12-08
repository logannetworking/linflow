// SPDX-License-Identifier: GPL-3.0-or-later
//! Follows the daemon on the session bus: reads every property once when it appears and again
//! on each `PropertiesChanged`, and reports `None` while the daemon is not on the bus.

use anyhow::Context;
use futures_util::StreamExt;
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
        .destination(BUS_NAME)?
        .path(OBJECT_PATH)?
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
