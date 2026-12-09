// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! HID++ 2.0 report framing (spec §7.1.1, public HID++ docs).

pub const REPORT_SHORT: u8 = 0x10;
pub const REPORT_LONG: u8 = 0x11;
pub const REPORT_VERY_LONG: u8 = 0x12;
pub const SHORT_LEN: usize = 7;
pub const LONG_LEN: usize = 20;
pub const VERY_LONG_LEN: usize = 64;
/// HID++ 2.0 error replies carry this in the feature-index position.
pub const ERROR_FEATURE_INDEX: u8 = 0xFF;
/// HID++ 1.0 error replies (receivers, e.g. for an empty pairing slot) use sub-id 0x8F.
pub const HIDPP10_ERROR: u8 = 0x8F;
/// Device index for a directly attached device. spec §7.1
pub const DIRECT_DEVICE_INDEX: u8 = 0xFF;

/// Software id used in our requests (non-zero, so replies differ from notifications).
pub const SOFTWARE_ID: u8 = 0x0A;

/// Encode a request. Up to 3 parameter bytes → short report; up to 16 → long report.
pub(crate) fn encode_request(
    device_index: u8,
    feature_index: u8,
    function: u8,
    params: &[u8],
) -> Option<Vec<u8>> {
    if function > 0x0F {
        return None;
    }
    let (id, len) = if params.len() <= 3 {
        (REPORT_SHORT, SHORT_LEN)
    } else if params.len() <= 16 {
        (REPORT_LONG, LONG_LEN)
    } else {
        return None;
    };
    let mut out = vec![0u8; len];
    out[0] = id;
    out[1] = device_index;
    out[2] = feature_index;
    out[3] = (function << 4) | SOFTWARE_ID;
    out[4..4 + params.len()].copy_from_slice(params);
    Some(out)
}

/// A parsed inbound report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inbound<'a> {
    /// A reply (or notification) for `feature_index` with `function_sw`.
    Reply {
        device_index: u8,
        feature_index: u8,
        function_sw: u8,
        payload: &'a [u8],
    },
    /// HID++ 2.0 error: `10/11 idx FF feat fn_sw code`.
    Error20 {
        device_index: u8,
        feature_index: u8,
        function_sw: u8,
        code: u8,
    },
    /// HID++ 1.0 error: `10 idx 8F sub_id addr code`.
    Error10 { device_index: u8, code: u8 },
}

pub fn parse_inbound(buf: &[u8]) -> Option<Inbound<'_>> {
    let (&id, rest) = buf.split_first()?;
    let expected = match id {
        REPORT_SHORT => SHORT_LEN,
        REPORT_LONG => LONG_LEN,
        REPORT_VERY_LONG => VERY_LONG_LEN,
        _ => return None,
    };
    if buf.len() < expected {
        return None;
    }
    let device_index = *rest.first()?;
    let feature_index = *rest.get(1)?;
    let function_sw = *rest.get(2)?;
    if id == REPORT_SHORT && feature_index == HIDPP10_ERROR {
        return Some(Inbound::Error10 {
            device_index,
            code: *rest.get(4)?,
        });
    }
    if feature_index == ERROR_FEATURE_INDEX {
        return Some(Inbound::Error20 {
            device_index,
            feature_index: function_sw,
            function_sw: *rest.get(3)?,
            code: *rest.get(4)?,
        });
    }
    Some(Inbound::Reply {
        device_index,
        feature_index,
        function_sw,
        payload: buf.get(4..expected)?,
    })
}
