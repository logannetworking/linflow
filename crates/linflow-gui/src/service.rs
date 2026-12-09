// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Starting and restarting the daemon (local policy, docs/GUI.md §2). A running daemon restarts
//! itself (`Restart()`, which goes through systemd when it runs under it). A stopped daemon
//! can't, so starting goes to the systemd user manager directly.

use crate::client;

/// The systemd user unit the package installs (dist/linflowd.service).
pub const UNIT: &str = "linflowd.service";

/// Start the daemon's systemd user unit.
pub async fn start() -> Result<(), String> {
    let c = zbus::Connection::session()
        .await
        .map_err(|e| format!("no session bus: {e}"))?;
    c.call_method(
        Some("org.freedesktop.systemd1"),
        "/org/freedesktop/systemd1",
        Some("org.freedesktop.systemd1.Manager"),
        "StartUnit",
        &(UNIT, "replace"),
    )
    .await
    .map(|_| ())
    .map_err(|e| start_error(&e))
}

/// Restart a running daemon.
pub async fn restart() -> Result<(), String> {
    client::restart().await
}

fn start_error(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(name, msg, _) => match name.as_str() {
            "org.freedesktop.systemd1.NoSuchUnit" => {
                format!("{UNIT} is not installed for this user")
            }
            _ => msg.clone().unwrap_or_else(|| name.to_string()),
        },
        other => other.to_string(),
    }
}
