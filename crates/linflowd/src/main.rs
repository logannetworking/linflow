// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! linflow daemon and diagnostic commands.

mod config;
mod core;
mod dbus;
mod desktop;
mod device;
mod flow;
mod keyboards;
mod keycache;
mod maint;
mod net;
mod run;
mod session;
mod settings;
mod state;
mod status;

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use linflow_proto::frame::FrameHeader;
use linflow_proto::packets::DiscoveryPacket;
use linflow_proto::session::{DeviceInner, SessionPacket, open_device_frame};
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "linflowd", version, about = "Flow-compatible Linux client")]
struct Cli {
    /// Config file (default: $XDG_CONFIG_HOME/linflow/config.toml).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Find the shared device and print its (non-secret) identity, key id and own slot.
    Probe {
        /// Also list every HID++ node/slot tried.
        #[arg(long, short)]
        verbose: bool,
        /// Also read every Easy-Switch slot's name and OS (0x1815 reads only, §7.6).
        #[arg(long)]
        slots: bool,
    },
    /// Passively decrypt discovery traffic on UDP 59870/59871. Sends nothing.
    Listen {
        #[arg(long, default_value_t = 15)]
        secs: u64,
    },
    /// Open one session to a peer and log what it sends. Does not change saved state.
    Dial {
        ip: Ipv4Addr,
        /// Seconds to keep the session open.
        #[arg(long, default_value_t = 120)]
        secs: u64,
    },
    /// Show saved state: host id, slot, peers, last arrangement.
    Status,
    /// Run the daemon.
    Run,
    /// Start only the desktop backend and log edge hits / activity (no network, no switching).
    DesktopTest {
        #[arg(long, default_value_t = 30)]
        secs: u64,
        /// Move the cursor to this edge (left/right/top/bottom) at 0.5 after 2 s.
        #[arg(long)]
        place: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_target(false)
        .init();
    // No core dumps: they would hold the device and session keys (review 2026-12-08 L1).
    if let Err(e) =
        rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)
    {
        tracing::warn!("could not disable core dumps: {e}");
    }
    let cli = Cli::parse();
    let cfg = config::Config::load(cli.config.as_deref())?;
    match cli.cmd {
        Cmd::Probe { verbose, slots } => probe(&cfg, verbose, slots).await,
        Cmd::Listen { secs } => listen(&cfg, secs).await,
        Cmd::Dial { ip, secs } => dial(&cfg, ip, secs).await,
        Cmd::Status => status(),
        Cmd::Run => {
            let path = config::Config::resolve_path(cli.config.as_deref());
            match run::run(cfg, path).await? {
                run::Exit::Stop => Ok(()),
                run::Exit::Restart => {
                    tracing::info!("restarting");
                    Err(run::reexec())
                }
            }
        }
        Cmd::DesktopTest { secs, place } => desktop_test(&cfg, secs, place).await,
    }
}

async fn desktop_test(
    cfg: &config::Config,
    secs: u64,
    place: Option<String>,
) -> anyhow::Result<()> {
    use linflow_proto::packets::Edge;
    let wpid = state::State::load(&state::State::path())?
        .device
        .map_or(0, |d| (d.devid & 0xFFFF) as u16);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let Some(k) = desktop::start(cfg.flow.clone(), wpid, tx).await? else {
        anyhow::bail!("[flow] backend = \"none\": nothing to test");
    };
    println!(
        "{} backend up for {secs}s; push the mouse into a screen edge…",
        cfg.flow.backend
    );
    if let Some(p) = place {
        let edge = match p.as_str() {
            "left" => Edge::Left,
            "right" => Edge::Right,
            "top" => Edge::Top,
            _ => Edge::Bottom,
        };
        tokio::time::sleep(Duration::from_secs(2)).await;
        k.place(edge, 0.5);
    }
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        tokio::select! {
            Some(ev) = rx.recv() => println!("{ev:?}  ctrl={:?}", k.ctrl_held()),
            _ = tokio::time::sleep_until(end) => break,
        }
    }
    k.stop().await;
    Ok(())
}

async fn probe(cfg: &config::Config, verbose: bool, slots: bool) -> anyhow::Result<()> {
    if verbose {
        for (node, idx, res) in linflow_hidpp::enumerate::scan_report() {
            let r = match res {
                Ok(true) => "Flow-capable".to_owned(),
                Ok(false) => "HID++ device, no 0x0021/0x1814".to_owned(),
                Err(e) => e.to_string(),
            };
            println!("{} [{}] idx {idx}: {r}", node.path.display(), node.name);
        }
    }
    let dm = device::DeviceManager::spawn(cfg.device.clone());
    let found = scan_awake(&dm, 20).await?;
    if found.is_empty() {
        println!("No Flow-capable device answered on this host.");
        println!("Switch the mouse to this computer (Easy-Switch) and retry.");
        return Ok(());
    }
    for f in &found {
        println!(
            "device      {} (index {})",
            f.node.display(),
            f.device_index
        );
        println!("  name      {}", f.name);
        println!(
            "  devid     {:#010x} ({})",
            f.identity.devid, f.identity.devid
        );
        println!(
            "  serial    {:#010x} ({})",
            f.identity.serial, f.identity.serial
        );
        println!("  key_id    {}", hex::encode(f.key.key_id.0));
        println!("  ident fp  {} (fingerprint only)", f.fingerprint);
        println!(
            "  slots     {} (this host is slot {})",
            f.host_info.nb_hosts, f.host_info.current_host
        );
        for k in &f.alt_keys {
            println!(
                "  alt key_id {} (devid {:#010x})",
                hex::encode(k.key_id.0),
                k.identity.devid
            );
        }
        if slots {
            dm.select(f.identity).await?;
            for s in dm.slot_labels().await? {
                let os = s.os.map_or_else(
                    || "-".to_owned(),
                    |o| format!("type {} {}.{}.{}", o.os_type, o.major, o.minor, o.patch),
                );
                println!(
                    "  slot {}    {:<24} paired={} os={os}",
                    u16::from(s.host_index) + 1,
                    format!("{:?}", s.name),
                    s.paired
                );
            }
        }
    }
    Ok(())
}

async fn listen(cfg: &config::Config, secs: u64) -> anyhow::Result<()> {
    let dm = device::DeviceManager::spawn(cfg.device.clone());
    let found = scan_awake(&dm, 20).await?;
    anyhow::ensure!(
        !found.is_empty(),
        "no Flow device on this host: switch the mouse here and retry"
    );
    let (tx, mut rx) = mpsc::channel(net::QUEUE);
    let filter = std::sync::Arc::new(net::Filter::any_key());
    let _disc = net::Discovery::start(cfg.network.interface.clone(), filter, tx)?;
    println!("listening {secs}s on UDP 59870/59871 (sending nothing)…");
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    let (mut ok, mut other) = (0u32, 0u32);
    loop {
        let dg = tokio::select! {
            d = rx.recv() => d.context("socket closed")?,
            _ = tokio::time::sleep_until(end) => break,
        };
        let Ok(Some(h)) = FrameHeader::peek(&dg.bytes) else {
            other += 1;
            continue;
        };
        let Some((i, key)) = device::key_for(&found, &h.key_id) else {
            other += 1;
            println!(
                "{} → :{}  unknown key_id {}",
                dg.from,
                dg.local_port,
                hex::encode(&h.key_id.0[..8])
            );
            continue;
        };
        match open_device_frame(&key, &dg.bytes)
            .map_err(anyhow::Error::from)
            .and_then(|p| DiscoveryPacket::decode(&p).map_err(anyhow::Error::from))
        {
            Ok(p) => {
                ok += 1;
                let alt = if key.identity != found[i].identity {
                    " (alt devid)"
                } else {
                    ""
                };
                println!("{} → :{}  {p:?}{alt}", dg.from, dg.local_port);
            }
            Err(e) => {
                other += 1;
                println!(
                    "{} → :{}  matching key_id but failed: {e}",
                    dg.from, dg.local_port
                );
            }
        }
    }
    println!("decrypted {ok} datagram(s), {other} other");
    if ok > 0 {
        println!("OK: the device key matches your peer's (M2 key check passed).");
    }
    Ok(())
}

async fn dial(cfg: &config::Config, ip: Ipv4Addr, secs: u64) -> anyhow::Result<()> {
    let mut st = state::State::load(&state::State::path())?;
    let host_id = run::resolve_host_id(cfg, &mut st)?;
    let dm = device::DeviceManager::spawn(cfg.device.clone());
    let found = scan_awake(&dm, 20).await?;
    let f = found
        .first()
        .context("no Flow device on this host: switch the mouse here and retry")?;
    let own = cfg.own_slot.unwrap_or(f.host_info.current_host);
    println!("dialing {ip} as {host_id:?} (slot {own}) for {secs}s");
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    tokio::spawn(session::run(
        session::SessionParams {
            host: ip.to_string(),
            addr: ip,
            key: f.key.clone(),
            own_host_id: host_id,
            own_channel: u32::from(own),
            cfg: cfg.session.clone(),
        },
        None,
        cmd_rx,
        ev_tx,
    ));
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let ev = tokio::select! {
            e = ev_rx.recv() => match e { Some((_, e)) => e, None => break },
            _ = tokio::time::sleep_until(end) => { let _ = cmd_tx.send(session::SessCmd::Close); continue; }
        };
        match ev {
            session::SessEvent::Up { peer_host_id } => {
                println!("UP: responder host id {peer_host_id:?}")
            }
            session::SessEvent::Down(r) => {
                println!("DOWN: {r}");
                break;
            }
            session::SessEvent::Packet(SessionPacket::Heartbeat(_)) => {}
            session::SessEvent::Packet(SessionPacket::Device {
                channel,
                inner: DeviceInner::Settings(a),
                ..
            }) => {
                println!(
                    "Settings from slot {channel}: counter {} layout {:?} ctrl {} copy_paste {} kb_link {}",
                    a.counter, a.layout, a.ctrl_key, a.copy_paste, a.keyboard_link
                );
                for (i, s) in a.slots.iter().enumerate() {
                    println!(
                        "  [{i}] host {:?} slot {} kb {:#x} enabled {}",
                        s.host_id, s.channel, s.keyboard_channel, s.enabled
                    );
                }
            }
            session::SessEvent::Packet(p) => println!("{p:?}"),
        }
    }
    Ok(())
}

fn status() -> anyhow::Result<()> {
    let path = state::State::path();
    let st = state::State::load(&path)?;
    println!("state file  {}", path.display());
    println!(
        "host id     {}",
        st.host_id.as_deref().unwrap_or("(not set)")
    );
    println!(
        "own slot    {}",
        st.own_slot.map_or("(unknown)".into(), |s| s.to_string())
    );
    println!(
        "lifecycle   {}",
        if st.configured() {
            "CONFIGURED"
        } else {
            "UNCONFIGURED (start \"add a computer\" on the other machine)"
        }
    );
    for (h, p) in &st.peers {
        println!(
            "peer        {h:?} slot {} ip {} {}",
            p.slot,
            p.last_ip.as_deref().unwrap_or("?"),
            if p.provisional {
                "provisional"
            } else {
                "added"
            }
        );
    }
    if let Some(a) = st.arrangement() {
        println!(
            "arrangement counter {} layout {:?} owner slot {} ctrl {} copy_paste {} drag_drop {}",
            a.counter, a.layout, a.channel, a.ctrl_key, a.copy_paste, a.drag_drop
        );
        println!(
            "  keyboard link {} keyboard {:#010x}/{:#010x}",
            a.keyboard_link, a.keyboard_id, a.keyboard_serial
        );
        for (i, s) in a.slots.iter().enumerate() {
            let kb = s
                .keyboard_channel()
                .map_or_else(|| "UNSET".to_owned(), |c| c.to_string());
            println!(
                "  [{i}] {:?} slot {} keyboard slot {kb} enabled {}",
                s.host_id, s.channel, s.enabled
            );
        }
    }
    Ok(())
}

/// Scan until a Flow device answers (a sleeping Bolt mouse drops its link), at most `secs`.
async fn scan_awake(dm: &device::DeviceManager, secs: u64) -> anyhow::Result<Vec<device::Found>> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    let mut told = false;
    loop {
        let found = dm.scan().await?;
        if !found.is_empty() || std::time::Instant::now() >= deadline {
            return Ok(found);
        }
        if !told {
            told = true;
            println!(
                "no Flow device answered yet: move the mouse to wake it (waiting up to {secs}s)"
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}
