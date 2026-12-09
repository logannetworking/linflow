// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! The linked-keyboard picker (spec §7.7.1): which local keyboards may be linked, and the
//! history of keyboards seen on this computer, so a keyboard that is on another computer right
//! now still shows by name. Pure: no I/O.

use linflow_proto::device_key::DeviceIdentity;
use serde::{Deserialize, Serialize};

/// 0x0005 device type of a keyboard (spec §7.7.1 [CONFIRMED: live]).
pub const KIND_KEYBOARD: u8 = 0;

/// `bus_type` of a slot connected over a USB cable (spec §7.6.2).
const BUS_USB: u8 = 2;

/// Models the vendor marks as not supporting keyboard link (spec §7.7.1 [INFERRED]).
const NO_KEYBOARD_LINK: [u32; 4] = [0x1b33d, 0xb33c, 0xb330, 0x6b353];

/// Spec §7.7.1: compare against `devid` and against the bare model-id word (low 16 bits).
pub fn excluded(devid: u32) -> bool {
    NO_KEYBOARD_LINK
        .iter()
        .any(|&x| x == devid || (x & 0xFFFF) == (devid & 0xFFFF))
}

/// Spec §7.7.1 listing test, for a device already known to be a keyboard: not excluded, the
/// current slot is not on a USB cable, and two or more slots are paired wirelessly.
/// `buses` is `(paired, bus_type)` per slot (§7.6.2).
pub fn eligible(devid: u32, buses: &[(bool, u8)], current: u8) -> bool {
    let current_usb = buses
        .get(usize::from(current))
        .is_some_and(|(_, b)| *b == BUS_USB);
    let wireless = buses
        .iter()
        .filter(|(paired, b)| *paired && *b != BUS_USB && *b != 0)
        .count();
    !excluded(devid) && !current_usb && wireless >= 2
}

/// A keyboard seen on this computer (local policy: remembered so the picker can name it while
/// it is away, as spec §7.7.1 client guidance suggests).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenKeyboard {
    pub devid: u32,
    pub serial: u32,
    /// From 0x0005; may be empty.
    pub name: String,
    /// Passed the §7.7.1 listing test when last seen.
    pub eligible: bool,
    /// Our Easy-Switch slot on it (its current slot when it answered here).
    pub our_slot: Option<u8>,
}

impl SeenKeyboard {
    pub fn identity(&self) -> DeviceIdentity {
        DeviceIdentity {
            devid: self.devid,
            serial: self.serial,
        }
    }
}

/// Opaque reference for the control interface, which never carries devid/serial
/// (linflow-ipc): the first 8 bytes of the identity's `key_id` (spec §2.3, not secret), in hex.
pub fn reference(id: DeviceIdentity) -> String {
    hex::encode(&id.key_id().0[..8])
}

/// Fold freshly seen keyboards into the history. Entries are never dropped (a keyboard on
/// another computer is not seen but still known). Returns whether anything changed.
pub fn merge(history: &mut Vec<SeenKeyboard>, found: Vec<SeenKeyboard>) -> bool {
    let mut changed = false;
    for f in found {
        match history
            .iter_mut()
            .find(|h| h.devid == f.devid && h.serial == f.serial)
        {
            Some(h) => {
                let mut next = f;
                if next.name.is_empty() {
                    next.name.clone_from(&h.name);
                }
                if *h != next {
                    *h = next;
                    changed = true;
                }
            }
            None => {
                history.push(f);
                changed = true;
            }
        }
    }
    changed
}

/// Name to show: the stored name, else the model id (spec §7.7.1 id format).
pub fn display_name(k: &SeenKeyboard) -> String {
    if k.name.is_empty() {
        format!("Logitech keyboard {:x}", k.devid)
    } else {
        k.name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sec_7_7_1_exclusion_matches_devid_and_model_word() {
        assert!(excluded(0x1b33d));
        assert!(excluded(0x2b33d)); // same model word over another transport
        assert!(excluded(0x6b353));
        assert!(!excluded(0x2b378));
    }

    #[test]
    fn sec_7_7_1_listing_test() {
        let two_wireless = [(true, 5), (true, 4), (false, 0)];
        assert!(eligible(0x2b378, &two_wireless, 0));
        // Current slot on a USB cable.
        assert!(!eligible(0x2b378, &[(true, 2), (true, 5), (true, 4)], 0));
        // Only one wireless pairing.
        assert!(!eligible(0x2b378, &[(true, 5), (true, 2), (false, 0)], 0));
        // Excluded model.
        assert!(!eligible(0x1b33d, &two_wireless, 0));
    }

    #[test]
    fn merge_keeps_absent_and_known_names() {
        let kb = |serial: u32, name: &str, slot: Option<u8>| SeenKeyboard {
            devid: 0x2b378,
            serial,
            name: name.into(),
            eligible: true,
            our_slot: slot,
        };
        let mut h = vec![kb(1, "MX Keys S", Some(0)), kb(2, "Other", Some(1))];
        assert!(!merge(&mut h, vec![kb(1, "MX Keys S", Some(0))]));
        // A read without a name keeps the stored one.
        assert!(merge(&mut h, vec![kb(1, "", Some(2))]));
        assert_eq!(h[0].name, "MX Keys S");
        assert_eq!(h[0].our_slot, Some(2));
        assert_eq!(h.len(), 2);
        assert!(merge(&mut h, vec![kb(3, "New", None)]));
        assert_eq!(h.len(), 3);
    }

    #[test]
    fn reference_is_stable_and_not_the_ids() {
        let id = DeviceIdentity {
            devid: 0x2b378,
            serial: 0x1234_5678,
        };
        let r = reference(id);
        assert_eq!(r.len(), 16);
        assert_eq!(r, reference(id));
        assert!(!r.contains("2b378") && !r.contains("12345678"));
    }
}
