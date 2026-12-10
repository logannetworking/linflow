// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! User configuration: `$XDG_CONFIG_HOME/linflow/config.toml`. Owned by the daemon: written
//! (non-default values only, so new spec-tested defaults reach users) when settings change
//! through the control interface. Defaults are the spec's tested values;
//! [OPEN] items are knobs (CLAUDE.md).

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeviceConfig {
    /// Restrict to one hidraw node, e.g. "/dev/hidraw4".
    pub hidraw: Option<PathBuf>,
    /// Receiver slot (1..6) or 255 for a direct device.
    pub device_index: Option<u8>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkConfig {
    /// Only use this interface for broadcasts (multi-NIC behaviour is [OPEN], §4.1).
    pub interface: Option<String>,
    /// Extra unicast discovery targets (§4.4 target set is [OPEN]).
    pub unicast_targets: Vec<Ipv4Addr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AddTrigger {
    /// Flag-1 Ping from an unknown host (§8.4 step 5).
    Flag1,
    /// Any Ping from an unknown host (what the test client did; weaker).
    AnyPing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiscoveryConfig {
    /// InitiateDiscovery period in ms; 2000–5000 fine (§8.3).
    pub period_ms: u64,
    /// Flag in our own InitiateDiscovery. [OPEN] meaning; 1 is the tested value (§4.3).
    pub initiate_flag: u8,
    pub add_trigger: AddTrigger,
    /// Send a flag-1 Ping straight to the adding peer when the add trigger fires (§8.4 step 2).
    /// The old name `ping_owner_on_add` is still accepted.
    #[serde(alias = "ping_owner_on_add")]
    pub ping_adder_on_add: bool,
    /// Treat "absent from the first arrangement after a session where we were present" as
    /// removal. [OPEN]/untested (§8.8), off by default.
    pub removal_while_offline: bool,
    /// No longer used (only a live session counts as presence). Still
    /// accepted so that existing config files load.
    pub presence_ms: u64,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        Self {
            period_ms: 2000,
            initiate_flag: 1,
            add_trigger: AddTrigger::Flag1,
            ping_adder_on_add: true,
            removal_while_offline: false,
            presence_ms: 10_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// Accept sessions on TCP 59869 from peers in our table. Needed whenever a peer is on a
    /// lower slot than ours: it dials us (§8.5 [INFERRED] lower channel dials).
    pub listen: bool,
    /// Dial at all. Off only for experiments (we then wait for every peer to dial us).
    pub dial: bool,
    /// TCP port put in our Pings and listened on. The spec saw only 59869 and infers it is the
    /// sender's session port (§4.3 [INFERRED]); other values are for testing that.
    pub advertised_port: u16,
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
            listen: true,
            dial: true,
            advertised_port: linflow_proto::packets::PORT_SESSION,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// "write": verified live on a Bolt mouse;
    /// the read-back guards it.
    pub shorter_slot_name: ShorterSlotName,
    /// Report our own keyboard slot in our arrangement entry when we push it (local policy).
    /// Some peers never fill it in themselves (spec §6.9).
    pub assert_keyboard_channel: bool,
    /// Write this host's OS type and kernel version to its device slot (0x1815 fn 8, §7.6.3;
    /// visible effect [OPEN]).
    pub write_slot_os: bool,
    /// Removal form we push (§8.8): "plain" (the spec vector) or "reset" (also resets the
    /// keyboard and sharing header fields, as some native removing peers do). Which one a
    /// native receiver acts on is [OPEN].
    pub removal_form: RemovalForm,
    /// After pushing a removal, leave the closing to the peer for at most this long, logging
    /// any packet it sends and acting on none (§8.8). Local policy from a live finding: a
    /// macOS peer closed by itself about 0.3 s after the push and dropped us, but kept us
    /// (shown disconnected) when we closed at once. 0 = close at once.
    pub removal_close_delay_ms: u64,
}

/// See [`PolicyConfig::removal_form`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemovalForm {
    Plain,
    Reset,
}

/// See [`PolicyConfig::shorter_slot_name`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
            removal_form: RemovalForm::Plain,
            removal_close_delay_ms: 5000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// The config file: `path` if given, else the XDG default.
    pub fn resolve_path(path: Option<&Path>) -> PathBuf {
        path.map(Path::to_owned)
            .unwrap_or_else(|| config_dir().join("config.toml"))
    }

    pub fn load(path: Option<&Path>) -> anyhow::Result<Self> {
        let path = Self::resolve_path(path);
        match std::fs::read_to_string(&path) {
            Ok(s) => {
                let cfg: Self =
                    toml::from_str(&s).with_context(|| format!("parsing {}", path.display()))?;
                cfg.validate()
                    .with_context(|| format!("invalid value in {}", path.display()))?;
                Ok(cfg)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }
}

impl Config {
    /// Reject values the daemon cannot run with (`heartbeat_ms = 0`
    /// panicked the session task). Local policy bounds, generous on purpose.
    pub fn validate(&self) -> anyhow::Result<()> {
        let s = &self.session;
        let checks: [(&str, u64, u64, u64); 6] = [
            ("session.heartbeat_ms", s.heartbeat_ms, 50, 60_000),
            (
                "session.connect_timeout_ms",
                s.connect_timeout_ms,
                100,
                120_000,
            ),
            ("session.hello_timeout_ms", s.hello_timeout_ms, 100, 120_000),
            ("session.backoff_min_ms", s.backoff_min_ms, 0, 3_600_000),
            ("session.backoff_max_ms", s.backoff_max_ms, 0, 3_600_000),
            (
                "discovery.period_ms",
                self.discovery.period_ms,
                100,
                600_000,
            ),
        ];
        for (key, v, lo, hi) in checks {
            anyhow::ensure!((lo..=hi).contains(&v), "{key} = {v}: must be {lo}..={hi}");
        }
        anyhow::ensure!(
            s.backoff_min_ms <= s.backoff_max_ms,
            "session.backoff_min_ms must not exceed session.backoff_max_ms"
        );
        Ok(())
    }

    /// TOML with only the values that differ from the defaults.
    pub fn to_toml_non_default(&self) -> anyhow::Result<String> {
        let full = toml::Table::try_from(self).context("encoding config")?;
        let defaults = toml::Table::try_from(Self::default()).context("encoding defaults")?;
        let body = toml::to_string(&diff(&full, &defaults)).context("encoding config")?;
        Ok(format!(
            "# linflow daemon configuration: written by linflowd, change it from the linflow \
             app.\n# Only values that differ from the defaults are kept.\n{body}"
        ))
    }

    /// Write [`Self::to_toml_non_default`] to `path` atomically (temp file + rename).
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let text = self.to_toml_non_default()?;
        let dir = path.parent().context("config path has no directory")?;
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let tmp = dir.join(".config.toml.tmp");
        std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }
}

/// Entries of `a` that differ from `b`, recursing into tables; empty tables are dropped.
fn diff(a: &toml::Table, b: &toml::Table) -> toml::Table {
    let mut out = toml::Table::new();
    for (key, v) in a {
        match (v, b.get(key)) {
            (toml::Value::Table(t), Some(toml::Value::Table(d))) => {
                let sub = diff(t, d);
                if !sub.is_empty() {
                    out.insert(key.clone(), toml::Value::Table(sub));
                }
            }
            (v, Some(d)) if v == d => {}
            _ => {
                out.insert(key.clone(), v.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Values the daemon cannot run with are rejected on load.
    #[test]
    fn review_l4_config_validation() {
        assert!(Config::default().validate().is_ok());
        let mut c = Config::default();
        c.session.heartbeat_ms = 0;
        assert!(c.validate().is_err());
        let mut c = Config::default();
        c.session.backoff_min_ms = c.session.backoff_max_ms + 1;
        assert!(c.validate().is_err());
    }

    #[test]
    fn defaults_write_no_values() {
        let s = Config::default().to_toml_non_default().unwrap();
        assert!(
            s.lines().all(|l| l.starts_with('#') || l.trim().is_empty()),
            "{s}"
        );
    }

    #[test]
    fn only_changed_values_are_written_and_read_back() {
        let mut c = Config::default();
        c.policy.keyboard_follow = false;
        c.flow.cooldown_ms = 3000;
        c.network.unicast_targets = vec![Ipv4Addr::new(192, 0, 2, 7)];
        let s = c.to_toml_non_default().unwrap();
        assert!(s.contains("keyboard_follow = false"), "{s}");
        assert!(!s.contains("flow_out"), "{s}");
        assert!(!s.contains("debounce_ms"), "{s}");
        let back: Config = toml::from_str(&s).unwrap();
        assert!(!back.policy.keyboard_follow);
        assert_eq!(back.flow.cooldown_ms, 3000);
        assert_eq!(back.network.unicast_targets, c.network.unicast_targets);
        assert_eq!(
            back.discovery.period_ms,
            DiscoveryConfig::default().period_ms
        );
    }

    /// The renamed `ping_adder_on_add` still loads under its old name.
    #[test]
    fn old_ping_owner_on_add_key_still_loads() {
        let c: Config = toml::from_str("[discovery]\nping_owner_on_add = false\n").unwrap();
        assert!(!c.discovery.ping_adder_on_add);
        let c: Config = toml::from_str("[discovery]\nping_adder_on_add = false\n").unwrap();
        assert!(!c.discovery.ping_adder_on_add);
    }
}
