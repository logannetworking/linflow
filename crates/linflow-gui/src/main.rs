// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! linflow GUI: tray icon + status window over the daemon's D-Bus interface.
//!
//! Threads: Slint's event loop owns the main thread; a tokio runtime runs the D-Bus client and
//! the tray. Updates cross over with `upgrade_in_event_loop`.
//!
//! `--tray`: start with only the tray icon (for autostart). Without a tray host, the window is
//! shown anyway and closing it quits.

mod autostart;
mod client;
mod prefs;
#[cfg(feature = "screenshots")]
mod screenshots;
mod service;
mod settings_view;
mod tray;
mod view;

use std::rc::Rc;

use ksni::TrayMethods;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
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
pub use ui::{ComputerBox, DaemonSettings, Detail, MainWindow, ProblemRow, SlotRow};

/// Show and raise the window.
pub fn show(w: &MainWindow) {
    if let Err(e) = w.show() {
        warn!("cannot show the window: {e}");
    }
}

/// Tick the add-mode countdown down once a second until it reaches 0.
fn countdown(weak: slint::Weak<MainWindow>) {
    slint::Timer::single_shot(std::time::Duration::from_secs(1), move || {
        if let Some(w) = weak.upgrade() {
            if w.get_adding_left() == 0 {
                return; // found one (or cancelled) meanwhile
            }
            let left = w.get_adding_left() - 1;
            w.set_adding_left(left.max(0));
            if left > 0 {
                countdown(weak);
            } else {
                w.set_add_failed(true); // ran out without finding a computer
            }
        }
    });
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(items)))
}

fn daemon_settings(v: &settings_view::SettingsView) -> DaemonSettings {
    DaemonSettings {
        loaded: v.loaded,
        keyboard_follow: v.keyboard_follow,
        flow_out: v.flow_out,
        write_slot_name: v.write_slot_name,
        write_slot_os: v.write_slot_os,
        debounce_ms: v.debounce_ms,
        cooldown_ms: v.cooldown_ms,
        edge_pressure: v.edge_pressure,
        rearm_px: v.rearm_px,
        own_slot: v.own_slot,
        device_index: v.device_index,
        hidraw: v.hidraw.as_str().into(),
        interface: v.interface.as_str().into(),
        unicast_targets: v.unicast_targets.as_str().into(),
    }
}

/// Read the daemon's settings into the Settings page (or mark them unavailable).
fn refresh_settings(rt: &tokio::runtime::Handle, weak: slint::Weak<MainWindow>) {
    rt.spawn(async move {
        let res = client::get_settings().await;
        let _ = weak.upgrade_in_event_loop(move |w| match res {
            Ok(m) => w.set_cfg(daemon_settings(&settings_view::SettingsView::from_map(&m))),
            Err(_) => w.set_cfg(DaemonSettings::default()),
        });
    });
}

/// Send one setting; show the result, then re-read so the page shows what the daemon kept.
fn change_setting(
    rt: &tokio::runtime::Handle,
    weak: slint::Weak<MainWindow>,
    key: String,
    value: linflow_ipc::settings::SettingValue,
) {
    if !settings_view::GUI_KEYS.contains(&key.as_str()) {
        warn!(%key, "ignoring a setting the GUI does not know");
        return;
    }
    let handle = rt.clone();
    rt.spawn(async move {
        let res = client::set_settings(&key, value).await;
        let w2 = weak.clone();
        let _ = weak.upgrade_in_event_loop(move |w| match res {
            Ok(restart) => {
                w.set_settings_error("".into());
                let labels: Vec<&str> = restart.iter().map(|k| settings_view::label(k)).collect();
                w.set_restart_pending(labels.join(", ").into());
            }
            Err(e) => w.set_settings_error(format!("Not saved: {e}").into()),
        });
        refresh_settings(&handle, w2);
    });
}

/// Computers other than this one that are online in the view.
fn online_peers(v: &View) -> i32 {
    i32::try_from(v.boxes.iter().filter(|b| !b.is_us && b.online).count()).unwrap_or(0)
}

/// Push a view into the window's properties.
fn apply(w: &MainWindow, v: &View) {
    w.set_daemon_up(v.glance != Glance::DaemonDown);
    let online = online_peers(v);
    if online > w.get_online_now() {
        w.set_action_error("".into()); // a computer came back: an earlier failure is stale
    }
    w.set_online_now(online);
    if w.get_adding_left() > 0 && online > w.get_adding_base() {
        w.set_adding_left(0); // found one: the daemon has left add mode too
        w.set_add_failed(false);
    }
    w.set_has_problems(v.has_problems);
    w.set_summary(v.summary.as_str().into());
    w.set_hint(v.hint.as_str().into());
    w.set_card_hint(v.card_hint.as_str().into());
    w.set_vertical(v.vertical);
    w.set_can_rearrange(v.can_rearrange);
    w.set_remove_other(v.remove_other.clone().unwrap_or_default().into());
    w.set_remove_other_offline(v.remove_other_offline);
    w.set_ctrl_required(v.ctrl_required);
    w.set_keyboard_link(v.keyboard_link);
    w.set_kb_names(model(
        v.kb_picker
            .names
            .iter()
            .map(|n| slint::SharedString::from(n.as_str()))
            .collect(),
    ));
    w.set_kb_refs(model(
        v.kb_picker
            .refs
            .iter()
            .map(|n| slint::SharedString::from(n.as_str()))
            .collect(),
    ));
    w.set_kb_index(v.kb_picker.index);
    w.set_kb_pickable(v.kb_picker.enabled);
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
                enabled: b.enabled,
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
    #[cfg(feature = "screenshots")]
    if let Some(dir) = screenshots::requested() {
        return screenshots::run(&dir);
    }
    let tray_only = std::env::args().skip(1).any(|a| a == "--tray");

    // Renderer from prefs (local policy), unless SLINT_BACKEND says otherwise.
    if std::env::var_os("SLINT_BACKEND").is_none() {
        let renderer = if Prefs::load().gpu {
            "femtovg"
        } else {
            "software"
        };
        if let Err(e) = slint::BackendSelector::new()
            .backend_name("winit".to_owned())
            .renderer_name(renderer.to_owned())
            .select()
        {
            warn!("could not select the {renderer} renderer, using Slint's default: {e}");
        }
    }

    let window = MainWindow::new()?;
    // Wayland compositors find the window's icon and name through the app id, which must
    // match the .desktop file's name (dist/io.github.logannetworking.Linflow.desktop).
    if let Err(e) = slint::set_xdg_app_id(linflow_ipc::BUS_NAME) {
        warn!("could not set the window's app id: {e}");
    }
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
    window.set_gpu(prefs.borrow().gpu);
    window.on_gpu_toggled({
        let prefs = prefs.clone();
        move |on| {
            let mut p = prefs.borrow_mut();
            p.gpu = on;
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
    // Autostart is on by default: once, on the first launch of an installed
    // copy, so a build-tree run never registers itself.
    {
        let mut p = prefs.borrow_mut();
        if !p.autostart_defaulted && autostart::installed() {
            match autostart::set(true) {
                Ok(()) => {
                    info!("autostart turned on (first launch)");
                    p.autostart_defaulted = true;
                    save(&p);
                }
                Err(e) => warn!("autostart: {e:#}"),
            }
        }
    }
    // Keep an existing entry current (path, icon) after upgrades; a build-tree run leaves it.
    if autostart::enabled()
        && autostart::installed()
        && let Err(e) = autostart::set(true)
    {
        warn!("autostart: {e:#}");
    }
    window.set_autostart(autostart::enabled());
    let weak = window.as_weak();

    let rt = tokio::runtime::Runtime::new()?;
    let tray = rt.block_on(
        tray::Tray {
            view: View::from_status(None),
            window: weak.clone(),
            rt: rt.handle().clone(),
            autostart: autostart::enabled(),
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
    let tray_for_toggle = tray.clone();

    // One ordered stream of views feeds both the window and the tray.
    let (tx, mut rx) = mpsc::unbounded_channel::<View>();
    let settings_weak = window.as_weak();
    let handle = rt.handle().clone();
    rt.spawn(async move {
        let mut was_up = false;
        while let Some(v) = rx.recv().await {
            // Re-read settings whenever the daemon (re)appears or goes away.
            let up = v.glance != Glance::DaemonDown;
            if up != was_up {
                was_up = up;
                if up {
                    // A fresh daemon has applied everything that was saved.
                    let _ = settings_weak.upgrade_in_event_loop(|w| {
                        w.set_restart_pending("".into());
                        w.set_restarting(false);
                    });
                }
                refresh_settings(&handle, settings_weak.clone());
            }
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
                    .map(|e| format!("Could not rearrange: {e}"))
                    .unwrap_or_default();
                let _ = weak.upgrade_in_event_loop(move |w| w.set_action_error(msg.into()));
            });
        }
    });

    window.on_set_ctrl({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |on| {
            let weak = weak.clone();
            rt.spawn(async move {
                let msg = client::set_ctrl_required(on).await.err();
                let _ = weak.upgrade_in_event_loop(move |w| match msg {
                    Some(e) => {
                        // The switch is two-way bound: put it back.
                        w.set_ctrl_required(!on);
                        w.set_settings_error(format!("Ctrl setting not changed: {e}").into())
                    }
                    None => w.set_settings_error("".into()),
                });
            });
        }
    });
    window.on_set_kb_link({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |on| {
            let weak = weak.clone();
            rt.spawn(async move {
                let msg = client::set_keyboard_link(on).await.err();
                let _ = weak.upgrade_in_event_loop(move |w| match msg {
                    Some(e) => {
                        // The switch is two-way bound: put it back.
                        w.set_keyboard_link(!on);
                        w.set_settings_error(format!("Keyboard setting not changed: {e}").into())
                    }
                    None => w.set_settings_error("".into()),
                });
            });
        }
    });
    window.on_restart_daemon({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move || {
            if let Some(w) = weak.upgrade() {
                w.set_restarting(true);
            }
            let weak = weak.clone();
            rt.spawn(async move {
                if let Err(e) = client::restart().await {
                    let _ = weak.upgrade_in_event_loop(move |w| {
                        w.set_restarting(false);
                        w.set_settings_error(format!("Restart failed: {e}").into());
                    });
                }
            });
        }
    });
    window.on_start_daemon({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move || {
            let weak = weak.clone();
            rt.spawn(async move {
                let msg = service::start()
                    .await
                    .err()
                    .map(|e| format!("Could not start linflow: {e}"))
                    .unwrap_or_default();
                let _ = weak.upgrade_in_event_loop(move |w| {
                    w.set_settings_error(msg.clone().into());
                    w.set_action_error(msg.into());
                });
            });
        }
    });
    window.on_cancel_add({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move || {
            if let Some(w) = weak.upgrade() {
                w.set_adding_left(0); // the countdown sees 0 and stops
                w.set_add_failed(false);
            }
            let weak = weak.clone();
            rt.spawn(async move {
                let res = client::stop_add().await;
                let _ = weak.upgrade_in_event_loop(move |w| match res {
                    Ok(()) => w.set_action_error("".into()),
                    Err(e) => w.set_action_error(format!("Could not cancel adding: {e}").into()),
                });
            });
        }
    });
    window.on_start_add({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move || {
            let weak = weak.clone();
            rt.spawn(async move {
                let res = client::start_add().await;
                let _ = weak.upgrade_in_event_loop(move |w| match res {
                    Ok(secs) => {
                        w.set_action_error("".into());
                        w.set_add_failed(false);
                        w.set_adding_base(w.get_online_now());
                        w.set_adding_left(i32::try_from(secs).unwrap_or(120));
                        countdown(w.as_weak());
                    }
                    Err(e) => w.set_action_error(format!("Could not start adding: {e}").into()),
                });
            });
        }
    });
    window.on_set_enabled({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |host, on| {
            let host = host.to_string();
            let weak = weak.clone();
            rt.spawn(async move {
                let res = client::set_computer_enabled(&host, on).await;
                let _ = weak.upgrade_in_event_loop(move |w| match res {
                    Ok(()) => w.set_action_error("".into()),
                    Err(e) => w.set_action_error(
                        format!("Not {}: {e}", if on { "enabled" } else { "disabled" }).into(),
                    ),
                });
            });
        }
    });
    window.on_remove_from_flow({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |target| {
            let target = target.to_string();
            let weak = weak.clone();
            rt.spawn(async move {
                let res = client::remove_computer(&target).await;
                let _ = weak.upgrade_in_event_loop(move |w| match res {
                    Ok(()) => w.set_action_error("".into()),
                    Err(e) => w.set_action_error(format!("Not removed: {e}").into()),
                });
            });
        }
    });
    // Opening the app starts the service (a no-op if it is running). Failure is shown on the
    // Overview, where the "Start linflow" button stays as the manual fallback.
    window.invoke_start_daemon();
    window.on_autostart_toggled({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |on| {
            let now = match autostart::set(on) {
                Ok(()) => on,
                Err(e) => {
                    warn!("autostart: {e:#}");
                    if let Some(w) = weak.upgrade() {
                        w.set_settings_error(format!("Start at login: {e:#}").into());
                    }
                    autostart::enabled()
                }
            };
            if let Some(w) = weak.upgrade() {
                w.set_autostart(now);
            }
            if let Some(h) = tray_for_toggle.clone() {
                rt.spawn(async move {
                    h.update(|t| t.autostart = now).await;
                });
            }
        }
    });
    window.on_settings_opened({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move || {
            refresh_settings(&rt, weak.clone());
            // Look for keyboards now; the list updates when the scan is done.
            rt.spawn(async {
                if let Err(e) = client::refresh_keyboards().await {
                    debug!("keyboard refresh: {e}");
                }
            });
        }
    });
    window.on_kb_chosen({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |reference| {
            if reference.is_empty() {
                return;
            }
            let weak = weak.clone();
            let reference = reference.to_string();
            rt.spawn(async move {
                let msg = client::set_linked_keyboard(&reference).await.err();
                let _ = weak.upgrade_in_event_loop(move |w| match msg {
                    Some(e) => w.set_settings_error(format!("Keyboard not changed: {e}").into()),
                    None => w.set_settings_error("".into()),
                });
            });
        }
    });
    window.on_set_bool({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |key, v| {
            let value = linflow_ipc::settings::SettingValue::Bool(v);
            change_setting(&rt, weak.clone(), key.to_string(), value);
        }
    });
    window.on_set_int({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |key, v| {
            let value = linflow_ipc::settings::SettingValue::I64(i64::from(v));
            change_setting(&rt, weak.clone(), key.to_string(), value);
        }
    });
    window.on_set_text({
        let weak = window.as_weak();
        let rt = rt.handle().clone();
        move |key, text| {
            let value = settings_view::text_value(&key, &text);
            change_setting(&rt, weak.clone(), key.to_string(), value);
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
