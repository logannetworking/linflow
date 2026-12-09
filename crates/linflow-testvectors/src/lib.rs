// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Test-only accessor for `spec/vectors/vectors.json`.
//! Tests read vectors through here; vectors are never copied into code.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::OnceLock;

use serde_json::Value;

const RAW: &str = include_str!("../../../spec/vectors/vectors.json");

fn root() -> &'static Value {
    static ROOT: OnceLock<Value> = OnceLock::new();
    ROOT.get_or_init(|| serde_json::from_str(RAW).expect("vectors.json must parse"))
}

/// JSON value at `path` (section, key, nested keys…).
pub fn value(path: &[&str]) -> &'static Value {
    let mut v = root();
    for p in path {
        v = v
            .get(*p)
            .unwrap_or_else(|| panic!("vectors.json: missing {path:?}"));
    }
    v
}

/// String value at `path`.
pub fn str(path: &[&str]) -> &'static str {
    value(path)
        .as_str()
        .unwrap_or_else(|| panic!("vectors.json: {path:?} is not a string"))
}

/// Hex bytes at `path`. Whitespace is ignored.
pub fn bytes(path: &[&str]) -> Vec<u8> {
    decode_hex(str(path))
}

/// Fixed-size hex bytes at `path`.
pub fn array<const N: usize>(path: &[&str]) -> [u8; N] {
    bytes(path).try_into().unwrap_or_else(|v: Vec<u8>| {
        panic!("vectors.json: {path:?} has {} bytes, want {N}", v.len())
    })
}

/// Integer at `path`: a JSON number, or a string whose first token is `0x…` hex or decimal.
pub fn uint(path: &[&str]) -> u64 {
    let v = value(path);
    if let Some(n) = v.as_u64() {
        return n;
    }
    let s = v
        .as_str()
        .unwrap_or_else(|| panic!("vectors.json: {path:?} is not an integer"));
    let token = s.split_whitespace().next().unwrap_or("");
    match token.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16),
        None => token.parse(),
    }
    .unwrap_or_else(|e| panic!("vectors.json: {path:?} = {s:?}: {e}"))
}

/// Decode a hex string, ignoring whitespace.
pub fn decode_hex(s: &str) -> Vec<u8> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    hex::decode(&clean).unwrap_or_else(|e| panic!("bad hex {s:?}: {e}"))
}

/// Every `(section, key)` pair in the file, for coverage checks.
pub fn all_keys() -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(obj) = root().as_object() {
        for (section, v) in obj {
            if let Some(inner) = v.as_object() {
                for k in inner.keys() {
                    out.push((section.clone(), k.clone()));
                }
            }
        }
    }
    out
}
