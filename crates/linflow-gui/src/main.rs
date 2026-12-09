// SPDX-License-Identifier: GPL-3.0-or-later
//! linflow GUI: tray icon + status window over the daemon's D-Bus interface (docs/GUI.md).
//!
//! Threads: Slint's event loop owns the main thread; a tokio runtime runs the D-Bus client and
//! the tray. Updates cross over with `upgrade_in_event_loop`.
//!
//! `--tray`: start with only the tray icon (for autostart). Without a tray host, the window is
//! shown anyway and closing it quits.

mod client;
mod prefs;
mod tray;
mod view;

use std::rc::Rc;

use ksni::TrayMethods;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use tokio::sync::mpsc;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

use crate::prefs::{Prefs, Theme, ZOOM_STEPS, zoom_index};
use crate::view::{Glance, View};

/// Code generated from ui/main.slint. It is not ours to lint: Slint's codegen uses `unwrap`
/// on values its own compiler has already checked.
#[allow(
    clippy::all,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing
)]
mod ui {
    slint::include_modules!();
}
pub use ui::{ComputerBox, Detail, MainWindow, ProblemRow, SlotRow};

/// Show and raise the window.
pub fn show(w: &MainWindow) {
    if let Err(e) = w.show() {
        warn!("cannot show the window: {e}");
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(items)))
}

/// Push a view into the window's properties.
fn apply(w: &MainWindow, v: &View) {
    w.set_daemon_up(v.glance != Glance::DaemonDown);
    w.set_has_problems(v.has_problems);
    w.set_summary(v.summary.as_str().into());
    w.set_hint(v.hint.as_str().into());
    w.set_vertical(v.vertical);
    w.set_can_rearrange(v.can_rearrange);
    w.set_ctrl_required(v.ctrl_required);
    w.set_flags(v.flags.as_str().into());
    w.set_boxes(model(
        v.boxes
            .iter()
            .map(|b| ComputerBox {
                name: b.name.as_str().into(),
                system: b.system.as_str().into(),
                slot: b.slot.as_str().into(),
                status: b.status.as_str().into(),
                is_us: b.is_us,
                has_mouse: b.has_mouse,
                online: b.online,
            })
            .collect(),
    ));
    w.set_rows(model(
        v.rows
            .iter()
            .map(|r| SlotRow {
                slot: r.slot.as_str().into(),
                computer: r.computer.as_str().into(),
                system: r.system.as_str().into(),
                address: r.address.as_str().into(),
                status: r.status.as_str().into(),
                side: r.side.as_str().into(),
                keyboard: r.keyboard.as_str().into(),
                is_us: r.is_us,
                empty: r.empty,
            })
            .collect(),
    ));
    w.set_problems(model(
        v.problems
            .iter()
            .map(|p| ProblemRow {
                section: p.section.as_str().into(),
                message: p.message.as_str().into(),
            })
            .collect(),
    ));
    w.set_details(model(
        v.details
            .iter()
            .map(|(l, val)| Detail {
                label: l.as_str().into(),
                value: val.as_str().into(),
            })
            .collect(),
    ));
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_target(false)
        .init();
    let tray_only = std::env::args().skip(1).any(|a| a == "--tray");

    let window = MainWindow::new()?;
    apply(&window, &View::from_status(None));
    let prefs = Rc::new(std::cell::RefCell::new(Prefs::load()));
    let apply_zoom = |w: &MainWindow, percent: u16| {
        let i = zoom_index(percent);
        let step = ZOOM_STEPS.get(i).copied().unwrap_or(100);
        w.invoke_apply_zoom(i32::try_from(i).unwrap_or(2), f32::from(step) / 100.0);
    };
    window.set_zoom_labels(model(
        ZOOM_STEPS
            .iter()
            .map(|s| slint::SharedString::from(format!("{s}%")))
            .collect(),
    ));
    {
        let p = prefs.borrow();
        window.invoke_apply_theme(p.theme.index());
        apply_zoom(&window, p.zoom);
    }
    let save = |p: &Prefs| {
        if let Err(e) = p.save() {
            warn!("saving GUI preferences: {e:#}");
        }
    };
    window.on_theme_chosen({
        let weak = window.as_weak();
        let prefs = prefs.clone();
        move |i| {
            if let Some(w) = weak.upgrade() {
                w.invoke_apply_theme(i);
            }
            let mut p = prefs.borrow_mut();
            p.theme = Theme::from_index(i);
            save(&p);
        }
    });
    window.on_zoom_chosen({
        let weak = window.as_weak();
        let prefs = prefs.clone();
        move |i| {
            let percent = usize::try_from(i)
                .ok()
                .and_then(|i| ZOOM_STEPS.get(i).copied())
                .unwrap_or(100);
            if let Some(w) = weak.upgrade() {
                apply_zoom(&w, percent);
            }
            let mut p = prefs.borrow_mut();
            p.zoom = percent;
            save(&p);
        }
    });
    let weak = window.as_weak();

    let rt = tokio::runtime::Runtime::new()?;
    let tray = rt.block_on(
        tray::Tray {
            view: View::from_status(None),
            window: weak.clone(),
        }
        .spawn(),
    );
    let tray = match tray {
        Ok(h) => Some(h),
        Err(e) => {
            warn!("no system tray available, showing the window only: {e}");
            None
        }
    };
    let have_tray = tray.is_some();

    // One ordered stream of views feeds both the window and the tray.
    let (tx, mut rx) = mpsc::unbounded_channel::<View>();
    rt.spawn(async move {
        while let Some(v) = rx.recv().await {
            let for_window = v.clone();
            let _ = weak.upgrade_in_event_loop(move |w| apply(&w, &for_window));
            if let Some(h) = &tray {
                h.update(|t| t.view = v).await;
            }
        }
    });
    rt.spawn(async move {
        let res = client::watch(|s| {
            let _ = tx.send(View::from_status(s.as_ref()));
        })
        .await;
        if let Err(e) = res {
            warn!("daemon status unavailable: {e:#}");
        }
    });

    window.on_box_dropped({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |index, dx, dy| {
            let Some(w) = weak.upgrade() else { return };
            let names: Vec<String> = w.get_boxes().iter().map(|b| b.name.to_string()).collect();
            let Ok(index) = usize::try_from(index) else {
                return;
            };
            let Some((vertical, order)) = view::rearranged(&names, w.get_vertical(), index, dx, dy)
            else {
                return;
            };
            w.set_action_error("".into());
            let weak = weak.clone();
            rt.spawn(async move {
                let msg = client::set_arrangement(vertical, order)
                    .await
                    .err()
                    .unwrap_or_default();
                let _ = weak.upgrade_in_event_loop(move |w| w.set_action_error(msg.into()));
            });
        }
    });

    if !have_tray {
        window.window().on_close_requested(|| {
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::HideWindow
        });
    }
    if !tray_only || !have_tray {
        show(&window);
    }
    info!(tray = have_tray, "linflow GUI running");
    slint::run_event_loop_until_quit()?;
    rt.shutdown_background();
    Ok(())
}
