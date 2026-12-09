// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Start the GUI (tray only) at login through an XDG autostart entry (local policy,
//! docs/GUI.md §1): `$XDG_CONFIG_HOME/autostart/<app id>.desktop`.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use linflow_ipc::BUS_NAME;

/// Where the entry lives.
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("autostart").join(format!("{BUS_NAME}.desktop")))
}

pub fn enabled() -> bool {
    path().is_some_and(|p| p.is_file())
}

/// Create (pointing at this binary) or remove the entry.
pub fn set(on: bool) -> anyhow::Result<()> {
    let p = path().context("no home directory")?;
    if !on {
        return match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("removing {}", p.display()))
            }
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe().context("finding our own binary")?;
    let body = entry(&exe)?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    // Atomic: a half-written entry is never picked up at login (review L9).
    let tmp = p.with_extension("desktop.tmp");
    std::fs::write(&tmp, body).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, &p).with_context(|| format!("writing {}", p.display()))
}

/// Whether this binary is an installed copy (not a build tree), so turning autostart on by
/// default on first launch points at something that stays.
pub fn installed() -> bool {
    std::env::current_exe().is_ok_and(|p| p.starts_with("/usr/"))
}

/// The entry's text. Paths with characters that need desktop-entry escaping are refused
/// rather than escaped.
fn entry(exe: &Path) -> anyhow::Result<String> {
    let Some(s) = exe.to_str() else {
        bail!("the program path is not UTF-8");
    };
    if s.chars()
        .any(|c| matches!(c, '"' | '`' | '$' | '\\' | '%' | '\n' | '\r'))
    {
        bail!("the program path has characters an autostart entry can't hold: {s}");
    }
    // Always quoted: inside quotes, the Desktop Entry spec's other reserved characters
    // (space, ', ;, &, |, <, >, (, ), *, ?, #, ~, tab) need no escaping (review L9).
    let exec = format!("\"{s}\"");
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=linflow\n\
         Comment=Flow-compatible mouse handoff (tray icon)\n\
         Exec={exec} --tray\n\
         Icon=io.github.logannetworking.Linflow\n\
         X-GNOME-Autostart-enabled=true\n\
         NoDisplay=true\n"
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn entry_runs_tray_only() {
        let e = entry(Path::new("/usr/bin/linflow-gui")).unwrap();
        assert!(e.contains("\nExec=\"/usr/bin/linflow-gui\" --tray\n"));
        assert!(e.starts_with("[Desktop Entry]\n"));
    }

    #[test]
    fn entry_quotes_spaces() {
        let e = entry(Path::new("/opt/my apps/linflow-gui")).unwrap();
        assert!(e.contains("\nExec=\"/opt/my apps/linflow-gui\" --tray\n"));
    }

    #[test]
    fn review_l9_reserved_characters_are_quoted() {
        let e = entry(Path::new("/opt/a;b&c/linflow-gui")).unwrap();
        assert!(e.contains("\nExec=\"/opt/a;b&c/linflow-gui\" --tray\n"));
    }

    #[test]
    fn entry_refuses_special_characters() {
        for bad in ["/a$b/x", "/a\"b", "/a%f", "/a\\b", "/a`b"] {
            assert!(entry(Path::new(bad)).is_err(), "{bad}");
        }
    }
}
