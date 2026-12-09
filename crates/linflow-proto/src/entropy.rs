// SPDX-FileCopyrightText: The linflow contributors
// SPDX-License-Identifier: MPL-2.0
//! Injected randomness, so the sans-IO core is deterministic under test.

/// Source of cryptographically secure random bytes.
pub trait Entropy {
    fn fill(&mut self, buf: &mut [u8]);

    fn array<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        self.fill(&mut out);
        out
    }

    fn u64(&mut self) -> u64 {
        u64::from_be_bytes(self.array())
    }

    /// Uniform value in `1..=max` (rejection sampling, no modulo bias).
    fn range_1_to(&mut self, max: u8) -> u8 {
        debug_assert!(max > 0);
        let limit = u8::MAX - (u8::MAX % max);
        loop {
            let [b] = self.array::<1>();
            if b < limit {
                return b % max + 1;
            }
        }
    }
}

/// The operating system CSPRNG.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsEntropy;

impl Entropy for OsEntropy {
    fn fill(&mut self, buf: &mut [u8]) {
        // The OS RNG failing is unrecoverable and must never fall back to weak randomness.
        if let Err(e) = getrandom::fill(buf) {
            panic!("OS random number generator failed: {e}");
        }
    }
}
