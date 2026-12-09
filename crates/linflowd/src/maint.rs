// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Device slot maintenance, run as its own task so slow HID++ probes never block the main loop
//! (review 2026-12-08 L3; local policy). The task only talks to the device and posts results;
//! the main loop applies them to the lifecycle core.

use linflow_hidpp::{HostOs, NameWrite, ShorterName};
use linflow_proto::device_key::DeviceIdentity;
use tokio::sync::mpsc;
use tracing::{debug, info, trace, warn};

use crate::device::DeviceManager;

/// What one maintenance run should do.
#[derive(Debug, Default)]
pub struct Job {
    /// Read our current slot (0x1814 fn 0, §7.5.1).
    pub host_info: bool,
    /// Write our host name to our slot (§7.6.2), and how to treat a shorter name.
    pub name: Option<(String, ShorterName)>,
    /// Write our OS record to our slot once (§7.6.3).
    pub os: Option<HostOs>,
    /// Read our slot on the linked keyboard; `true` probes even after a recent miss (it is
    /// active on this host right now).
    pub keyboard: Option<(DeviceIdentity, bool)>,
    /// Read every slot's name and OS (§7.6).
    pub labels: bool,
    /// List the keyboards on this computer (§7.7.1 picker).
    pub keyboards: bool,
}

/// Results, posted back in order; `Done` always comes last.
#[derive(Debug)]
pub enum Maint {
    OwnSlot(u8),
    KeyboardSlot(DeviceIdentity, u8),
    Labels(Vec<linflow_ipc::DeviceSlot>),
    Keyboards(Vec<crate::keyboards::SeenKeyboard>),
    OsWritten,
    Done,
}

pub async fn run(dm: DeviceManager, job: Job, tx: mpsc::UnboundedSender<Maint>) {
    if job.host_info {
        if let Ok(info) = dm.host_info().await {
            let _ = tx.send(Maint::OwnSlot(info.current_host));
        }
    }
    // Every time, not once: reconnecting through a receiver resets the slot's name (live
    // finding, docs/QUESTIONS.md §7.6.2). Idempotent: reads first, writes only if it differs.
    if let Some((name, shorter)) = job.name {
        match dm.set_slot_name(name, shorter).await {
            Ok(outcome) => log_name_write(&outcome),
            Err(e) => debug!("slot naming skipped: {e:#}"),
        }
    }
    if let Some(os) = job.os {
        match dm.set_slot_os(os).await {
            Ok(written) => {
                if written {
                    info!(
                        major = os.major,
                        minor = os.minor,
                        patch = os.patch,
                        "wrote this host's OS (Linux) to its device slot (0x1815 fn 8)"
                    );
                }
                let _ = tx.send(Maint::OsWritten);
            }
            Err(e) => debug!("slot OS write skipped: {e:#}"),
        }
    }
    if let Some((kb, force)) = job.keyboard {
        match dm.keyboard_slot(kb, force).await {
            Ok(Some(slot)) => {
                let _ = tx.send(Maint::KeyboardSlot(kb, slot));
            }
            Ok(None) => trace!("linked keyboard not on this host; keyboard slot unknown"),
            Err(e) => debug!("keyboard slot read failed: {e:#}"),
        }
    }
    if job.keyboards {
        match dm.keyboards().await {
            Ok(k) => {
                let _ = tx.send(Maint::Keyboards(k));
            }
            Err(e) => debug!("keyboard scan failed: {e:#}"),
        }
    }
    if job.labels {
        match dm.slot_labels().await {
            // A device that is not answering on this channel can report no slots; keep the
            // cached labels rather than blank the table (local policy).
            Ok(labels) if labels.is_empty() => debug!("device reported no slots; labels kept"),
            Ok(labels) => {
                let new: Vec<linflow_ipc::DeviceSlot> = labels
                    .into_iter()
                    .map(|l| {
                        let os = l.os.unwrap_or(HostOs {
                            os_type: 0,
                            major: 0,
                            minor: 0,
                            patch: 0,
                        });
                        linflow_ipc::DeviceSlot {
                            slot: l.host_index,
                            paired: l.paired,
                            name: l.name,
                            os_type: os.os_type,
                            os_major: os.major,
                            os_minor: os.minor,
                            os_patch: os.patch,
                        }
                    })
                    .collect();
                let names: Vec<&str> = new.iter().map(|s| s.name.as_str()).collect();
                debug!(?names, "device slot names read (0x1815 fn 3)");
                let _ = tx.send(Maint::Labels(new));
            }
            Err(e) => debug!("slot labels not read: {e:#}"),
        }
    }
    let _ = tx.send(Maint::Done);
}

/// Report a slot-name write (§7.6.2). Shorter-name outcomes answer an [OPEN] question, so they
/// are logged at `warn` with what the device read back (names are not secret).
fn log_name_write(outcome: &NameWrite) {
    match outcome {
        NameWrite::Written => info!("wrote this host's name to its device slot (0x1815)"),
        NameWrite::WrittenPadded {
            plain_read_back,
            padded_read_back,
        } => warn!(
            %plain_read_back,
            %padded_read_back,
            "slot name: shorter name stored NUL-terminated within the old length (§7.6.2 [OPEN])"
        ),
        NameWrite::NotApplied {
            plain_read_back,
            padded_read_back,
        } => warn!(
            %plain_read_back,
            %padded_read_back,
            "slot name: shorter name did not read back, plain or NUL-padded (§7.6.2 [OPEN])"
        ),
        NameWrite::SkippedShorter => info!(
            "slot name not written: shorter than the stored one (§7.6.2 [OPEN]; \
             policy.shorter_slot_name = \"skip\")"
        ),
        NameWrite::Unchanged | NameWrite::NotWritable => {}
    }
}
