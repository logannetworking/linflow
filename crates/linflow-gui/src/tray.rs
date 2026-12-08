// SPDX-License-Identifier: GPL-3.0-or-later
//! StatusNotifierItem tray icon (KDE Plasma's system tray). Click opens the window; the menu
//! shows the one-line summary, Open and Quit.

use ksni::menu::StandardItem;
use ksni::{MenuItem, ToolTip};
use linflow_ipc::BUS_NAME;

use crate::MainWindow;
use crate::view::View;

pub struct Tray {
    pub view: View,
    pub window: slint::Weak<MainWindow>,
}

impl Tray {
    fn open_window(&self) {
        let _ = self.window.upgrade_in_event_loop(|w| crate::show(&w));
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
        self.view.tray_icon().to_owned()
    }

    // Plasma shows the attention icon instead of the normal one while NeedsAttention.
    fn attention_icon_name(&self) -> String {
        self.view.tray_icon().to_owned()
    }

    fn overlay_icon_name(&self) -> String {
        self.view.tray_overlay().to_owned()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "linflow".to_owned(),
            description: self.view.summary.clone(),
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
