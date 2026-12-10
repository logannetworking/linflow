// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Development aid (feature `screenshots`): `linflow-gui --screenshots DIR` renders the main
//! window offscreen with Slint's software renderer, in a fixed set of states, to PNG files.
//! Fixture data only (synthetic host names); daemon settings are read from a running daemon if
//! there is one.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, bail};
use linflow_ipc::{
    ArrangementStatus, DeviceSlot, KeyboardStatus, PeerStatus, Problem, SlotStatus, Status, UNSET,
};
use slint::Rgb8Pixel;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize};

use crate::view::View;
use crate::{MainWindow, apply, daemon_settings, settings_view};

const SCALE: f32 = 1.5;
const WIDTH: u32 = 940;
const HEIGHT: u32 = 680;
const US: &str = "workstation";
const PEER: &str = "MacBook-Pro";

/// The output directory, if `--screenshots DIR` was given.
pub fn requested() -> Option<PathBuf> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--screenshots" {
            return args.next().map(PathBuf::from);
        }
    }
    None
}

struct Headless(Rc<MinimalSoftwareWindow>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn configured(holder: &str) -> Status {
    let mut s = Status::starting(US);
    s.lifecycle = "configured".to_owned();
    s.own_slot = 0;
    s.problems.clear();
    s.holder = holder.to_owned();
    s.device.bound = true;
    s.device.nb_hosts = 3;
    s.device.key_id = "c80092ae…".to_owned();
    s.peers.push(PeerStatus {
        host_id: PEER.to_owned(),
        slot: 1,
        last_ip: "192.0.2.10".to_owned(),
        session: "connected".to_owned(),
        present: true,
        ..Default::default()
    });
    let slot = |host: &str, channel: u32, kb: u32| SlotStatus {
        host_id: host.to_owned(),
        channel,
        keyboard_channel: kb,
        enabled: true,
    };
    s.arrangement = ArrangementStatus {
        known: true,
        layout: "horizontal".to_owned(),
        counter: 42,
        slots: vec![slot(US, 0, 0), slot(PEER, 1, 1), slot("", 2, UNSET)],
        copy_paste: false,
        drag_drop: false,
        keyboard_link: true,
        ctrl_required: false,
    };
    let dev = |slot: u8, name: &str, os_type: u8, major: u8, minor: u16| DeviceSlot {
        slot,
        paired: true,
        name: name.to_owned(),
        os_type,
        os_major: major,
        os_minor: minor,
        os_patch: 0,
    };
    s.device_slots = vec![
        dev(0, US, 3, 6, 12),
        dev(1, PEER, 6, 15, 2),
        DeviceSlot {
            slot: 2,
            ..Default::default()
        },
    ];
    s.keyboards = vec![KeyboardStatus {
        reference: "kb-1".to_owned(),
        name: "MX Keys S".to_owned(),
        eligible: true,
        linked: true,
    }];
    s
}

struct Shooter {
    win: Rc<MinimalSoftwareWindow>,
    ui: MainWindow,
    dir: PathBuf,
}

impl Shooter {
    fn render(&self, name: &str) -> anyhow::Result<()> {
        let (w, h) = (
            (WIDTH as f32 * SCALE) as u32,
            (HEIGHT as f32 * SCALE) as u32,
        );
        slint::platform::update_timers_and_animations();
        self.win.request_redraw();
        let mut buf = vec![Rgb8Pixel::default(); (w * h) as usize];
        self.win.draw_if_needed(|r| {
            r.render(&mut buf, w as usize);
        });
        let path = self.dir.join(format!("{name}.png"));
        let file = std::fs::File::create(&path).with_context(|| path.display().to_string())?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let bytes: Vec<u8> = buf.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        enc.write_header()?.write_image_data(&bytes)?;
        println!("{}", path.display());
        Ok(())
    }

    fn state(&self, status: Option<&Status>) {
        apply(&self.ui, &View::from_status(status));
    }

    fn reset(&self, theme: i32) {
        self.ui.invoke_apply_theme(theme);
        self.ui.set_page(0);
        self.ui.set_confirm_remove(false);
        self.ui.set_adding_left(0);
        self.ui.set_add_failed(false);
        self.ui.set_details_open(false);
        self.ui.set_show_advanced(false);
        self.ui.set_action_error("".into());
        self.ui.set_restart_pending("".into());
    }

    fn click_label(&self, label: &str) -> anyhow::Result<()> {
        let Some(el) =
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&self.ui, label)
                .next()
        else {
            bail!("no element labelled {label:?}");
        };
        let p = el.absolute_position();
        let s = el.size();
        let position = LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0);
        let w = self.ui.window();
        w.dispatch_event(WindowEvent::PointerMoved { position });
        w.dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        w.dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
        Ok(())
    }

    fn park_pointer(&self) {
        self.ui.window().dispatch_event(WindowEvent::PointerExited);
    }
}

pub fn run(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Headless(win.clone())))
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let ui = MainWindow::new()?;
    ui.window().dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: SCALE,
    });
    win.set_size(PhysicalSize::new(
        (WIDTH as f32 * SCALE) as u32,
        (HEIGHT as f32 * SCALE) as u32,
    ));
    ui.invoke_apply_zoom(2, 1.0);
    ui.set_zoom_labels(crate::model(
        crate::prefs::ZOOM_STEPS
            .iter()
            .map(|s| slint::SharedString::from(format!("{s}%")))
            .collect(),
    ));
    ui.set_autostart(true);
    // Real daemon settings if a daemon is running, defaults otherwise.
    let settings = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(crate::client::get_settings())
        .map(|m| daemon_settings(&settings_view::SettingsView::from_map(&m)))
        .unwrap_or_default();
    ui.set_cfg(settings);
    ui.show()?;
    let s = Shooter {
        win,
        ui,
        dir: dir.to_owned(),
    };

    for (theme, suffix) in [(1, "light"), (2, "dark")] {
        s.reset(theme);
        s.state(Some(&configured(US)));
        s.render(&format!("01-overview-mouse-here-{suffix}"))?;

        let mut st = configured(PEER);
        st.arrangement.ctrl_required = true;
        s.state(Some(&st));
        s.render(&format!("02-overview-mouse-on-peer-ctrl-{suffix}"))?;

        s.state(Some(&configured(US)));
        s.click_label(&format!("More actions for {PEER}"))?;
        s.render(&format!("03-box-menu-{suffix}"))?;
        s.park_pointer();
        s.reset(theme);
        s.state(Some(&configured(US)));

        s.ui.set_remove_target(PEER.into());
        s.ui.set_remove_target_is_us(false);
        s.ui.set_confirm_remove(true);
        s.render(&format!("04-remove-dialog-{suffix}"))?;
        s.ui.set_confirm_remove(false);

        let mut st = configured(US);
        if let Some(x) = st.arrangement.slots.get_mut(1) {
            x.enabled = false;
        }
        s.state(Some(&st));
        s.render(&format!("05-peer-disabled-{suffix}"))?;

        let mut st = configured(US);
        if let Some(p) = st.peers.first_mut() {
            p.session = "none".to_owned();
            p.present = false;
        }
        st.problems.push(Problem {
            code: linflow_ipc::problem::SESSION_FAILED.to_owned(),
            section: "§3.6".to_owned(),
            host: PEER.to_owned(),
            message: format!("Connection to {PEER} failed: connection refused"),
        });
        s.state(Some(&st));
        s.render(&format!("06-peer-offline-{suffix}"))?;
        s.ui.set_details_open(true);
        s.render(&format!("06b-peer-offline-details-{suffix}"))?;
        s.ui.set_details_open(false);

        s.state(Some(&Status::starting(US)));
        s.render(&format!("07-starting-{suffix}"))?;

        s.state(None);
        s.render(&format!("08-daemon-down-{suffix}"))?;

        s.state(Some(&configured(US)));
        s.ui.set_adding_left(87);
        s.render(&format!("09-adding-{suffix}"))?;
        s.ui.set_adding_left(0);
        s.ui.set_add_failed(true);
        s.render(&format!("09b-add-nothing-found-{suffix}"))?;
        s.ui.set_add_failed(false);

        s.ui.set_page(1);
        s.render(&format!("10-settings-{suffix}"))?;
        s.ui.set_show_advanced(true);
        s.ui.set_restart_pending("Discovery period".into());
        s.render(&format!("11-settings-advanced-{suffix}"))?;
    }
    Ok(())
}
