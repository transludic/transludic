// SPDX-License-Identifier: Apache-2.0
// provenance: other-Apache-2.0 rustc-hash (Apache-2.0)
// FxHash as rustc-hash writes it (MIT OR Apache-2.0, used under Apache-2.0).
// See NOTICE and doc/LICENSING.md.
// rustc-hash: github.com/rust-lang/rustc-hash, licensed MIT OR Apache-2.0.

//! FxHash (rustc's hasher): a fast, non-cryptographic hash for the graphics layers' hot maps,
//! which are looked up per draw or per call (programs by shader key, uniforms by name, COM call
//! counts). std's default SipHash-1-3 over those keys was 11-15% of Hitman's and Halo's main
//! thread on the web. Keys come from the program, not from an adversary: no DoS concern.

use std::hash::{BuildHasherDefault, Hasher};

#[derive(Default, Clone, Copy)]
pub struct FxHasher {
    hash: u64,
}

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut words = bytes.chunks_exact(8);
        for w in &mut words {
            self.add(u64::from_le_bytes(w.try_into().unwrap()));
        }
        let rest = words.remainder();
        if !rest.is_empty() {
            let mut w = [0u8; 8];
            w[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(w));
        }
    }
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64)
    }
    #[inline]
    fn write_u16(&mut self, i: u16) {
        self.add(i as u64)
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64)
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add(i)
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64)
    }
    /// Rotated as rustc-hash 2 does: hashbrown takes the bucket from the low bits, and a product
    /// keeps the key's trailing zeros there (handles and guest addresses are aligned).
    #[inline]
    fn finish(&self) -> u64 {
        self.hash.rotate_left(26)
    }
}

pub type FxBuildHasher = BuildHasherDefault<FxHasher>;
pub type FxHashMap<K, V> = std::collections::HashMap<K, V, FxBuildHasher>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_works_with_str_and_tuple_keys() {
        let mut m: FxHashMap<&str, u32> = FxHashMap::default();
        for (i, k) in ["a", "SetRenderState", "IDirect3DDevice9::SetTexture", ""]
            .iter()
            .enumerate()
        {
            m.insert(k, i as u32);
        }
        assert_eq!(m["SetRenderState"], 1);
        assert_eq!(m[""], 3);
        let mut t: FxHashMap<(u32, [u8; 3]), u32> = FxHashMap::default();
        for i in 0..1000u32 {
            t.insert((i, [i as u8, 1, 2]), i);
        }
        assert!((0..1000u32).all(|i| t[&(i, [i as u8, 1, 2])] == i));
    }

    #[test]
    fn aligned_keys_spread_over_low_bits() {
        use std::hash::BuildHasher;
        let low: std::collections::HashSet<u64> = (0..256u32)
            .map(|i| FxBuildHasher::default().hash_one(0x1000_0000 + i * 64) & 255)
            .collect();
        assert!(low.len() > 128, "{} distinct buckets of 256", low.len());
    }
}
