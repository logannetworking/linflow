// SPDX-License-Identifier: GPL-3.0-or-later
//! User configuration: `$XDG_CONFIG_HOME/linflow/config.toml`. Never written by the daemon.
//! Defaults are the spec's tested values; [OPEN] items are knobs (CLAUDE.md).

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Override the host id (otherwise the short hostname, frozen on first run, §8.9).
    pub host_id: Option<String>,
    /// Explicit own Easy-Switch slot, 0-based (§7.5.1 step 1).
    pub own_slot: Option<u8>,
    pub device: DeviceConfig,
    pub network: NetworkConfig,
    pub discovery: DiscoveryConfig,
    pub session: SessionConfig,
    pub policy: PolicyConfig,
    pub flow: FlowConfig,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeviceConfig {
    /// Restrict to one hidraw node, e.g. "/dev/hidraw4".
    pub hidraw: Option<PathBuf>,
    /// Receiver slot (1..6) or 255 for a direct device.
    pub device_index: Option<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkConfig {
    /// Only use this interface for broadcasts (multi-NIC behaviour is [OPEN], §4.1).
    pub interface: Option<String>,
    /// Extra unicast discovery targets (§4.4 target set is [OPEN]).
    pub unicast_targets: Vec<Ipv4Addr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AddTrigger {
    /// Flag-1 Ping from an unknown host (§8.4 step 5).
    Flag1,
    /// Any Ping from an unknown host (what the test client did; weaker).
    AnyPing,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiscoveryConfig {
    /// InitiateDiscovery period in ms; 2000–5000 fine (§8.3).
    pub period_ms: u64,
    /// Flag in our own InitiateDiscovery. [OPEN] meaning; 1 is the tested value (§4.3).
    pub initiate_flag: u8,
    pub add_trigger: AddTrigger,
    /// Send a flag-1 Ping straight to the owner when the add trigger fires (§8.4 step 2).
    pub ping_owner_on_add: bool,
    /// Treat "absent from the first arrangement after a session where we were present" as
    /// removal. [OPEN]/untested (§8.8), off by default.
    pub removal_while_offline: bool,
    /// Peer presence window for crossing (§6.4 recommendation).
    pub presence_ms: u64,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            period_ms: 2000,
            initiate_flag: 1,
            add_trigger: AddTrigger::Flag1,
            ping_owner_on_add: true,
            removal_while_offline: false,
            presence_ms: 10_000,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionConfig {
    pub heartbeat_ms: u64,
    pub connect_timeout_ms: u64,
    pub hello_timeout_ms: u64,
    /// Delay before ClientDeviceConnect (tested: ~1 s, §5.5).
    pub device_connect_delay_ms: u64,
    pub backoff_min_ms: u64,
    pub backoff_max_ms: u64,
    /// A session lasting this long resets the backoff (§8.7).
    pub backoff_reset_ms: u64,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            heartbeat_ms: 1000,
            connect_timeout_ms: 10_000,
            hello_timeout_ms: 10_000,
            device_connect_delay_ms: 1000,
            backoff_min_ms: 2000,
            backoff_max_ms: 60_000,
            backoff_reset_ms: 60_000,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PolicyConfig {
    /// Allow clipboard / drag-and-drop sharing. Off by default (§5.4, §9.4).
    pub allow_sharing: bool,
    /// Switch a linked keyboard along with the mouse (§6.9).
    pub keyboard_follow: bool,
    /// React to edge hits at all (local "disable crossing out of this computer", §9.3).
    pub flow_out: bool,
    /// Write this host's name to its device slot (0x1815, cosmetic, §7.6).
    pub write_slot_name: bool,
    /// A name shorter than the one stored in the slot (§7.6.2 [OPEN]): "write" (write, read
    /// back, fall back to NUL padding; logged) or "skip" (the spec's recommendation). Default
    /// "write": verified live 2026-12-08 on a Bolt mouse (docs/QUESTIONS.md), maintainer
    /// decision; the read-back guards it.
    pub shorter_slot_name: ShorterSlotName,
    /// Report our own keyboard slot in our arrangement entry when we push it (local policy,
    /// see docs/QUESTIONS.md "keyboard_channel"). A macOS owner never filled it in itself.
    pub assert_keyboard_channel: bool,
    /// Write this host's OS type and kernel version to its device slot (0x1815 fn 8, §7.6.3;
    /// visible effect [OPEN]).
    pub write_slot_os: bool,
}

/// See [`PolicyConfig::shorter_slot_name`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShorterSlotName {
    Skip,
    Write,
}

impl From<ShorterSlotName> for linflow_hidpp::ShorterName {
    fn from(v: ShorterSlotName) -> Self {
        match v {
            ShorterSlotName::Skip => Self::Skip,
            ShorterSlotName::Write => Self::Write,
        }
    }
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            allow_sharing: false,
            keyboard_follow: true,
            flow_out: true,
            write_slot_name: true,
            shorter_slot_name: ShorterSlotName::Write,
            assert_keyboard_channel: true,
            write_slot_os: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FlowConfig {
    /// Desktop backend: "kde" (KWin script + evdev + uinput) or "none".
    pub backend: String,
    pub debounce_ms: u64,
    pub cooldown_ms: u64,
    pub rearm_px: i32,
    pub placement_suppress_ms: u64,
    pub inset_px: i32,
    /// Relative motion (counts) pushed into an edge before it fires.
    pub edge_pressure: i32,
}

impl Default for FlowConfig {
    fn default() -> Self {
        Self {
            backend: "kde".into(),
            debounce_ms: 1000,
            cooldown_ms: 2500,
            rearm_px: 40,
            placement_suppress_ms: 1500,
            inset_px: 2,
            edge_pressure: 8,
        }
    }
}

pub fn config_dir() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", ".config").join("linflow")
}

pub fn state_dir() -> PathBuf {
    xdg_dir("XDG_STATE_HOME", ".local/state").join("linflow")
}

fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(fallback)
        })
}

impl Config {
    pub fn load(path: Option<&Path>) -> anyhow::Result<Self> {
        let path = path
            .map(Path::to_owned)
            .unwrap_or_else(|| config_dir().join("config.toml"));
        match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).with_context(|| format!("parsing {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }
}
