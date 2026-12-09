// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Local cache of the shared device's master key (local policy, decided 2026-12-08), so the
//! daemon can start while the mouse is on another computer.
//!
//! `$XDG_STATE_HOME/linflow/device.key`, mode 0600 in a 0700 directory, kept apart from
//! `state.json` so backups can exclude it. Layout: magic "LFK1" ‖ devid u32 LE ‖ serial u32 LE ‖
//! 32-byte derived master key. The raw identifier is never stored. The file is refused if it is
//! readable by group/other. Contents are never logged.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use linflow_proto::device_key::{DeviceIdentity, DeviceKey};
use linflow_proto::secret::Secret32;
use zeroize::Zeroizing;

const MAGIC: &[u8; 4] = b"LFK1";
const LEN: usize = 4 + 4 + 4 + 32;

pub fn path() -> PathBuf {
    crate::config::state_dir().join("device.key")
}

/// Load the cached key for `identity`. `Ok(None)` if absent or for another device.
pub fn load(path: &Path, identity: DeviceIdentity) -> anyhow::Result<Option<DeviceKey>> {
    let mut f = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("opening {}", path.display())),
    };
    let mode = f.metadata()?.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        bail!(
            "{} is accessible to other users (mode {mode:o}); refusing to use it. \
             Fix with: chmod 600 {}",
            path.display(),
            path.display()
        );
    }
    let mut buf = Zeroizing::new([0u8; LEN + 1]);
    let n = f.read(&mut buf[..])?;
    if n != LEN || &buf[..4] != MAGIC {
        bail!(
            "{} is malformed; delete it to re-read the device",
            path.display()
        );
    }
    let word = |i: usize| -> anyhow::Result<u32> {
        let b: [u8; 4] = buf.get(i..i + 4).context("short")?.try_into()?;
        Ok(u32::from_le_bytes(b))
    };
    let stored = DeviceIdentity {
        devid: word(4)?,
        serial: word(8)?,
    };
    if stored != identity {
        return Ok(None);
    }
    let key: &[u8; 32] = buf.get(12..LEN).context("short")?.try_into()?;
    Ok(Some(DeviceKey::from_parts(
        identity,
        Secret32::copy_from(key),
    )))
}

/// Atomically write the key (tmp 0600 + fsync + rename) if it differs from what is stored.
pub fn store(path: &Path, key: &DeviceKey) -> anyhow::Result<()> {
    if let Ok(Some(old)) = load(path, key.identity) {
        if old.key_equals(key.bytes_for_local_cache()) {
            return Ok(());
        }
    }
    let dir = path.parent().context("key path has no parent")?;
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let mut buf = Zeroizing::new([0u8; LEN]);
    buf[..4].copy_from_slice(MAGIC);
    buf[4..8].copy_from_slice(&key.identity.devid.to_le_bytes());
    buf[8..12].copy_from_slice(&key.identity.serial.to_le_bytes());
    buf[12..].copy_from_slice(key.bytes_for_local_cache());
    let tmp = path.with_extension("key.tmp");
    {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
        f.write_all(&buf[..])?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use linflow_proto::device_key::DeviceIdentifier;

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("linflow-keycache-{name}-{}", std::process::id()))
            .join("device.key")
    }

    #[test]
    fn round_trip_0600_and_identity_scoped() {
        let p = tmp("rt");
        let id = DeviceIdentity {
            devid: 0x0201_B034,
            serial: 0x1122_3344,
        };
        let key = DeviceKey::derive(id, &DeviceIdentifier::new([7; 32]));
        store(&p, &key).unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let back = load(&p, id).unwrap().unwrap();
        assert!(back.key_equals(key.bytes_for_local_cache()));
        assert_eq!(back.key_id, key.key_id);
        let other = DeviceIdentity { serial: 1, ..id };
        assert!(load(&p, other).unwrap().is_none());
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn refuses_group_readable_file() {
        let p = tmp("perm");
        let id = DeviceIdentity {
            devid: 1,
            serial: 2,
        };
        store(&p, &DeviceKey::derive(id, &DeviceIdentifier::new([9; 32]))).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(load(&p, id).is_err());
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
}
