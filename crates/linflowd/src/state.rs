// SPDX-License-Identifier: GPL-3.0-or-later
//! Persistent local state (spec §8.2): `$XDG_STATE_HOME/linflow/state.json`, mode 0600,
//! atomic writes. Holds NO secrets: the derived device key lives separately in `keycache.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::Context;
use linflow_proto::arrangement::Arrangement;
use linflow_proto::device_key::DeviceIdentity;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Own host id, frozen on first run (§8.9).
    pub host_id: Option<String>,
    /// Last own slot read from the device (§7.5.1 step 3).
    pub own_slot: Option<u8>,
    /// Our slot on the linked keyboard, read from that keyboard while it is on this host. Only
    /// reported while the arrangement links this same keyboard.
    #[serde(default)]
    pub own_keyboard: Option<KeyboardSlot>,
    /// Shared device identity (not secret).
    pub device: Option<StoredDevice>,
    /// Peer table keyed by host id (§8.2).
    pub peers: BTreeMap<String, PeerRecord>,
    /// Last arrangement body received, hex (§8.2).
    pub arrangement: Option<String>,
    /// Each Easy-Switch slot's name and OS as last read from the device (§7.6; cosmetic, for
    /// the control interface; local policy).
    #[serde(default)]
    pub slot_labels: Vec<linflow_ipc::DeviceSlot>,
    /// Hosts that removed us (§8.8). Re-added only after a new add round (review 2026-12-08
    /// M4; local policy).
    #[serde(default)]
    pub removed_by: BTreeSet<String>,
    /// Keyboards seen on this computer, for the linked-keyboard picker (spec §7.7.1; local
    /// policy). Never pruned.
    #[serde(default)]
    pub keyboards: Vec<crate::keyboards::SeenKeyboard>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDevice {
    pub devid: u32,
    pub serial: u32,
}

impl From<StoredDevice> for DeviceIdentity {
    fn from(d: StoredDevice) -> Self {
        Self {
            devid: d.devid,
            serial: d.serial,
        }
    }
}

impl From<DeviceIdentity> for StoredDevice {
    fn from(d: DeviceIdentity) -> Self {
        Self {
            devid: d.devid,
            serial: d.serial,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerRecord {
    pub devid: u32,
    pub serial: u32,
    /// The peer's own slot.
    pub slot: u32,
    pub last_ip: Option<String>,
    /// Added by the trigger but not yet listed us in an arrangement (§8.4 step 7).
    pub provisional: bool,
    /// Unix seconds when it became provisional.
    pub provisional_since: u64,
    /// Sessions completed while provisional.
    pub provisional_sessions: u32,
    /// Ever seen ourselves in this peer's arrangement (§8.2).
    pub seen_self: bool,
}

impl State {
    pub fn path() -> PathBuf {
        crate::config::state_dir().join("state.json")
    }

    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match fs::read_to_string(path) {
            Ok(s) => {
                serde_json::from_str(&s).with_context(|| format!("parsing {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Atomic write: tmp file (0600) + fsync + rename.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let dir = path.parent().context("state path has no parent")?;
        fs::create_dir_all(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        let tmp = path.with_extension("json.tmp");
        {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(serde_json::to_string_pretty(self)?.as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn arrangement(&self) -> Option<Arrangement> {
        let hex = self.arrangement.as_ref()?;
        let body = hex::decode(hex).ok()?;
        Arrangement::decode_body_bytes(&body).ok()
    }

    pub fn set_arrangement(&mut self, a: &Arrangement) {
        self.arrangement = Some(hex::encode(a.encode_body_bytes()));
    }

    pub fn configured(&self) -> bool {
        !self.peers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn save_load_round_trip_with_0600() {
        let dir = std::env::temp_dir().join(format!("linflow-state-test-{}", std::process::id()));
        let path = dir.join("state.json");
        let mut s = State {
            host_id: Some("hostL".into()),
            own_slot: Some(0),
            ..Default::default()
        };
        s.peers.insert(
            "hostA".into(),
            PeerRecord {
                devid: 1,
                serial: 2,
                slot: 1,
                last_ip: Some("192.0.2.1".into()),
                provisional: true,
                provisional_since: 5,
                provisional_sessions: 0,
                seen_self: false,
            },
        );
        s.save(&path).unwrap();
        assert_eq!(State::load(&path).unwrap(), s);
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// Our slot on a specific keyboard (local policy, see docs/QUESTIONS.md "keyboard_channel").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyboardSlot {
    pub devid: u32,
    pub serial: u32,
    pub slot: u8,
}
