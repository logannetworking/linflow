// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! StatusNotifierItem tray icon (KDE Plasma's system tray). Click opens the window; the menu
//! shows the one-line summary, Open, Start/Restart the service, Start at login and Quit.

use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{MenuItem, ToolTip};
use linflow_ipc::BUS_NAME;

use crate::view::{Glance, View};
use crate::{MainWindow, autostart, service};

pub struct Tray {
    pub view: View,
    pub window: slint::Weak<MainWindow>,
    pub rt: tokio::runtime::Handle,
    /// Mirrors the autostart entry; the window's switch keeps it in step.
    pub autostart: bool,
}

/// Our app icon (dist/icons) once the package has installed it into the icon theme.
fn app_icon_installed() -> bool {
    let mut dirs: Vec<std::path::PathBuf> = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_owned())
        .split(':')
        .filter(|d| d.starts_with('/'))
        .map(std::path::PathBuf::from)
        .collect();
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(std::path::PathBuf::from(home).join(".local/share"));
    }
    dirs.iter().any(|d| {
        d.join("icons/hicolor/scalable/apps")
            .join(format!("{BUS_NAME}.svg"))
            .is_file()
    })
}

impl Tray {
    /// The tray's base icon; state is shown by the overlay emblem.
    fn base_icon(&self) -> String {
        if app_icon_installed() {
            BUS_NAME.to_owned()
        } else {
            self.view.tray_icon().to_owned()
        }
    }

    fn open_window(&self) {
        let _ = self.window.upgrade_in_event_loop(|w| crate::show(&w));
    }

    /// Start the service if it is down, restart it otherwise. A failure opens the window
    /// with the error on the Overview.
    fn start_or_restart(&self) {
        let down = self.view.glance == Glance::DaemonDown;
        let weak = self.window.clone();
        self.rt.spawn(async move {
            let res = if down {
                service::start().await
            } else {
                service::restart().await
            };
            if let Err(e) = res {
                let what = if down { "start" } else { "restart" };
                tracing::warn!("could not {what} the service: {e}");
                let msg = format!("Could not {what} linflow: {e}");
                let _ = weak.upgrade_in_event_loop(move |w| {
                    w.set_action_error(msg.into());
                    crate::show(&w);
                });
            }
        });
    }

    fn toggle_autostart(&mut self) {
        let on = !self.autostart;
        match autostart::set(on) {
            Ok(()) => {
                self.autostart = on;
                let _ = self
                    .window
                    .upgrade_in_event_loop(move |w| w.set_autostart(on));
            }
            Err(e) => tracing::warn!("autostart: {e:#}"),
        }
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        BUS_NAME.to_owned()
    }

    fn title(&self) -> String {
        "linflow".to_owned()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }

    fn status(&self) -> ksni::Status {
        if self.view.has_problems {
            ksni::Status::NeedsAttention
        } else {
            ksni::Status::Active
        }
    }

    fn icon_name(&self) -> String {
        self.base_icon()
    }

    // Plasma shows the attention icon instead of the normal one while NeedsAttention.
    fn attention_icon_name(&self) -> String {
        self.base_icon()
    }

    fn overlay_icon_name(&self) -> String {
        self.view.tray_overlay().to_owned()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "linflow".to_owned(),
            // Plasma renders this as rich text; host ids come from the network (review L9).
            description: escape_markup(&self.view.summary),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.open_window();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: self.view.summary.replace('_', "__"),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "_Open linflow".to_owned(),
                icon_name: "window-new".to_owned(),
                activate: Box::new(|t: &mut Self| t.open_window()),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: if self.view.glance == Glance::DaemonDown {
                    "_Start linflow service".to_owned()
                } else {
                    "_Restart linflow service".to_owned()
                },
                icon_name: "view-refresh".to_owned(),
                activate: Box::new(|t: &mut Self| t.start_or_restart()),
                ..Default::default()
            }
            .into(),
            CheckmarkItem {
                label: "Start at _login".to_owned(),
                checked: self.autostart,
                activate: Box::new(|t: &mut Self| t.toggle_autostart()),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "_Quit".to_owned(),
                icon_name: "application-exit".to_owned(),
                activate: Box::new(|_: &mut Self| {
                    let _ = slint::invoke_from_event_loop(|| {
                        let _ = slint::quit_event_loop();
                    });
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Escape text for a rich-text field (StatusNotifierItem tooltip).
fn escape_markup(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod markup_tests {
    use super::escape_markup;

    #[test]
    fn review_l9_tooltip_markup_is_escaped() {
        assert_eq!(
            escape_markup("<a href=x>host</a> & co"),
            "&lt;a href=x&gt;host&lt;/a&gt; &amp; co"
        );
    }
}
