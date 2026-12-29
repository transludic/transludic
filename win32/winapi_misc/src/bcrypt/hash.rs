// provenance: clean RFC 1319, RFC 1320, FIPS 180-4, RFC 2104; recorded runs of the probe bcrypt15.c
//! The hashes of bcrypt.dll and HMAC over them. MD5, SHA-1 and SHA-256 are CryptoAPI's
//! (`advapi32`); MD2, MD4, SHA-384 and SHA-512 are here.

use crate::advapi32::{HashAlg, HashState};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Alg {
    Md2,
    Md4,
    Md5,
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Alg {
    pub(super) const ALL: [Alg; 7] = [
        Alg::Md2,
        Alg::Md4,
        Alg::Md5,
        Alg::Sha1,
        Alg::Sha256,
        Alg::Sha384,
        Alg::Sha512,
    ];

    /// The `BCRYPT_*_ALGORITHM` identifier.
    pub(super) fn name(self) -> &'static str {
        match self {
            Alg::Md2 => "MD2",
            Alg::Md4 => "MD4",
            Alg::Md5 => "MD5",
            Alg::Sha1 => "SHA1",
            Alg::Sha256 => "SHA256",
            Alg::Sha384 => "SHA384",
            Alg::Sha512 => "SHA512",
        }
    }

    pub(super) fn digest_len(self) -> u32 {
        match self {
            Alg::Md2 | Alg::Md4 | Alg::Md5 => 16,
            Alg::Sha1 => 20,
            Alg::Sha256 => 32,
            Alg::Sha384 => 48,
            Alg::Sha512 => 64,
        }
    }

    pub(super) fn block_len(self) -> u32 {
        match self {
            Alg::Md2 => 16,
            Alg::Md4 | Alg::Md5 | Alg::Sha1 | Alg::Sha256 => 64,
            Alg::Sha384 | Alg::Sha512 => 128,
        }
    }
}

/// The running state of one hash. Cleared when dropped: under HMAC it depends on the key.
#[derive(Clone)]
enum State {
    Shared(HashState),
    Md2 {
        x: [u8; 16],
        checksum: [u8; 16],
        block: [u8; 16],
        used: usize,
    },
    Md4 {
        h: [u32; 4],
        block: [u8; 64],
        used: usize,
        total: u64,
    },
    Sha2 {
        h: [u64; 8],
        block: [u8; 128],
        used: usize,
        total: u128,
        out: usize,
    },
}

/// Hands `data` to `compress` in blocks of N, keeping the unfinished block in `block`.
fn feed<const N: usize>(
    block: &mut [u8; N],
    used: &mut usize,
    mut data: &[u8],
    mut compress: impl FnMut(&[u8; N]),
) {
    while !data.is_empty() {
        if *used == 0 {
            // Whole blocks straight from the caller's bytes.
            while let Some((whole, rest)) = data.split_first_chunk::<N>() {
                compress(whole);
                data = rest;
            }
        }
        let taken = data.len().min(N.saturating_sub(*used));
        for (to, from) in block.iter_mut().skip(*used).zip(data) {
            *to = *from;
        }
        data = data.get(taken..).unwrap_or_default();
        *used = used.wrapping_add(taken);
        if *used == N {
            compress(block);
            *used = 0;
        }
    }
}

impl State {
    fn new(alg: Alg) -> State {
        let sha2 = |h, out| State::Sha2 {
            h,
            block: [0; 128],
            used: 0,
            total: 0,
            out,
        };
        match alg {
            Alg::Md2 => State::Md2 {
                x: [0; 16],
                checksum: [0; 16],
                block: [0; 16],
                used: 0,
            },
            Alg::Md4 => State::Md4 {
                h: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
                block: [0; 64],
                used: 0,
                total: 0,
            },
            Alg::Md5 => State::Shared(HashState::new(HashAlg::Md5)),
            Alg::Sha1 => State::Shared(HashState::new(HashAlg::Sha1)),
            Alg::Sha256 => State::Shared(HashState::new(HashAlg::Sha256)),
            Alg::Sha384 => sha2(SHA384_START, 48),
            Alg::Sha512 => sha2(SHA512_START, 64),
        }
    }

    fn update(&mut self, data: &[u8]) {
        match self {
            State::Shared(state) => state.update(data),
            State::Md2 {
                x,
                checksum,
                block,
                used,
            } => feed(block, used, data, |b| md2_block(x, checksum, b)),
            State::Md4 {
                h,
                block,
                used,
                total,
            } => {
                *total = total.wrapping_add(data.len() as u64);
                feed(block, used, data, |b| md4_block(h, b));
            }
            State::Sha2 {
                h,
                block,
                used,
                total,
                ..
            } => {
                *total = total.wrapping_add(data.len() as u128);
                feed(block, used, data, |b| sha512_block(h, b));
            }
        }
    }

    fn used(&self) -> usize {
        match self {
            State::Shared(_) => 0,
            State::Md2 { used, .. } | State::Md4 { used, .. } | State::Sha2 { used, .. } => *used,
        }
    }

    /// Zero bytes until the unfinished block holds `end` of them, going into the next block if
    /// it holds more already.
    fn zero_until(&mut self, end: usize) {
        while self.used() != end {
            self.update(&[0]);
        }
    }

    /// The digest of what was fed; `self` stays as it was.
    fn digest(&self) -> Vec<u8> {
        let mut last = self.clone();
        match &mut last {
            State::Shared(state) => state.finalize(),
            State::Md2 { used, .. } => {
                let pad = 16usize.saturating_sub(*used);
                let bytes = [pad as u8; 16];
                last.update(bytes.get(..pad).unwrap_or_default());
                let State::Md2 { checksum, .. } = &last else {
                    return Vec::new();
                };
                let checksum = *checksum;
                last.update(&checksum);
                match &last {
                    State::Md2 { x, .. } => x.to_vec(),
                    _ => Vec::new(),
                }
            }
            State::Md4 { total, .. } => {
                let bits = total.wrapping_mul(8);
                last.update(&[0x80]);
                last.zero_until(56);
                last.update(&bits.to_le_bytes());
                match &last {
                    State::Md4 { h, .. } => h.iter().flat_map(|w| w.to_le_bytes()).collect(),
                    _ => Vec::new(),
                }
            }
            State::Sha2 { total, out, .. } => {
                let (bits, out) = (total.wrapping_mul(8), *out);
                last.update(&[0x80]);
                last.zero_until(112);
                last.update(&bits.to_be_bytes());
                match &last {
                    State::Sha2 { h, .. } => {
                        h.iter().flat_map(|w| w.to_be_bytes()).take(out).collect()
                    }
                    _ => Vec::new(),
                }
            }
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        match self {
            State::Shared(HashState::Md5 { h, block, .. }) => {
                h.fill(0);
                block.fill(0);
            }
            State::Shared(HashState::Sha1 { h, block, .. }) => {
                h.fill(0);
                block.fill(0);
            }
            State::Shared(HashState::Sha256 { h, block, .. }) => {
                h.fill(0);
                block.fill(0);
            }
            State::Md2 {
                x, checksum, block, ..
            } => {
                x.fill(0);
                checksum.fill(0);
                block.fill(0);
            }
            State::Md4 { h, block, .. } => {
                h.fill(0);
                block.fill(0);
            }
            State::Sha2 { h, block, .. } => {
                h.fill(0);
                block.fill(0);
            }
        }
        std::hint::black_box(self);
    }
}

/// A hash, or an HMAC with its key, that can start over.
#[derive(Clone)]
pub(super) struct Hasher {
    pub(super) alg: Alg,
    current: State,
    /// What `current` starts as: fresh, or fed the inner key block of HMAC.
    start: State,
    /// HMAC: the state fed the outer key block.
    outer: Option<State>,
}

impl Hasher {
    /// `key`: Some for HMAC, however long (also empty).
    pub(super) fn new(alg: Alg, key: Option<&[u8]>) -> Hasher {
        let mut start = State::new(alg);
        let outer = key.map(|key| {
            let block = alg.block_len() as usize;
            let mut pad = [0u8; 128];
            let mut hashed = Vec::new();
            let key = if key.len() > block {
                let mut state = State::new(alg);
                state.update(key);
                hashed = state.digest();
                hashed.as_slice()
            } else {
                key
            };
            for (to, from) in pad.iter_mut().zip(key) {
                *to = *from;
            }
            for byte in &mut pad {
                *byte ^= 0x36;
            }
            start.update(pad.get(..block).unwrap_or_default());
            for byte in &mut pad {
                *byte ^= 0x36 ^ 0x5c;
            }
            let mut outer = State::new(alg);
            outer.update(pad.get(..block).unwrap_or_default());
            pad.fill(0);
            hashed.fill(0);
            std::hint::black_box((&pad, &hashed));
            outer
        });
        Hasher {
            alg,
            current: start.clone(),
            start,
            outer,
        }
    }

    pub(super) fn update(&mut self, data: &[u8]) {
        self.current.update(data);
    }

    /// The digest (`alg.digest_len()` bytes) of what was fed since the start.
    pub(super) fn digest(&self) -> Vec<u8> {
        let mut digest = self.current.digest();
        match &self.outer {
            Some(outer) => {
                let mut outer = outer.clone();
                outer.update(&digest);
                // HMAC's inner digest.
                digest.fill(0);
                std::hint::black_box(&digest);
                outer.digest()
            }
            None => digest,
        }
    }

    /// Back to the start, with the same key (`BCRYPT_HASH_REUSABLE_FLAG`).
    pub(super) fn reset(&mut self) {
        self.current = self.start.clone();
    }
}

fn md2_s(i: u8) -> u8 {
    MD2_S.get(usize::from(i)).copied().unwrap_or_default()
}

/// RFC 1319 sections 3.2 and 3.4 for one block.
fn md2_block(x: &mut [u8; 16], checksum: &mut [u8; 16], block: &[u8; 16]) {
    let [.., mut last] = *checksum;
    for (c, &m) in checksum.iter_mut().zip(block) {
        *c ^= md2_s(m ^ last);
        last = *c;
    }
    let mut work = [0u8; 48];
    let mixed = x.iter().zip(block).map(|(&x, &m)| x ^ m);
    let filled = x.iter().copied().chain(block.iter().copied()).chain(mixed);
    for (to, from) in work.iter_mut().zip(filled) {
        *to = from;
    }
    let mut t = 0u8;
    for round in 0..18u8 {
        for v in &mut work {
            *v ^= md2_s(t);
            t = *v;
        }
        t = t.wrapping_add(round);
    }
    for (to, from) in x.iter_mut().zip(work) {
        *to = from;
    }
}

/// RFC 1320 section 3.4 for one block.
fn md4_block(h: &mut [u32; 4], block: &[u8; 64]) {
    let mut m = [0u32; 16];
    for (word, bytes) in m.iter_mut().zip(block.chunks_exact(4)) {
        *word = u32::from_le_bytes(bytes.try_into().unwrap_or_default());
    }
    let [mut a, mut b, mut c, mut d] = *h;
    type Mix = fn(u32, u32, u32) -> u32;
    let rounds: [([usize; 16], [u32; 4], u32, Mix); 3] = [
        (
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
            [3, 7, 11, 19],
            0,
            |x, y, z| (x & y) | (!x & z),
        ),
        (
            [0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15],
            [3, 5, 9, 13],
            0x5a82_7999,
            |x, y, z| (x & y) | (x & z) | (y & z),
        ),
        (
            [0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15],
            [3, 9, 11, 15],
            0x6ed9_eba1,
            |x, y, z| x ^ y ^ z,
        ),
    ];
    for (order, shifts, constant, mix) in rounds {
        for (&word, &shift) in order.iter().zip(shifts.iter().cycle()) {
            let sum = a
                .wrapping_add(mix(b, c, d))
                .wrapping_add(m.get(word).copied().unwrap_or_default())
                .wrapping_add(constant);
            // The integer's rotation, which takes any count. Written this way because the panic
            // audit's source scan reads `.rotate_left(x)` as the slice method, which doesn't.
            a = u32::rotate_left(sum, shift);
            (a, b, c, d) = (d, a, b, c);
        }
    }
    for (h, v) in h.iter_mut().zip([a, b, c, d]) {
        *h = h.wrapping_add(v);
    }
}

/// FIPS 180-4 section 6.4 for one block.
fn sha512_block(h: &mut [u64; 8], block: &[u8; 128]) {
    let mut w = [0u64; 16];
    for (word, bytes) in w.iter_mut().zip(block.chunks_exact(8)) {
        *word = u64::from_be_bytes(bytes.try_into().unwrap_or_default());
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut last] = *h;
    for &k in &SHA512_K {
        // `w` holds the schedule from this round's word on.
        let [w0, w1, _, _, _, _, _, _, _, w9, _, _, _, _, w14, _] = w;
        let s0 = w1.rotate_right(1) ^ w1.rotate_right(8) ^ (w1 >> 7);
        let s1 = w14.rotate_right(19) ^ w14.rotate_right(61) ^ (w14 >> 6);
        w.rotate_left(1);
        if let Some(end) = w.last_mut() {
            *end = s1.wrapping_add(w9).wrapping_add(s0).wrapping_add(w0);
        }
        let big1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
        let t1 = last
            .wrapping_add(big1)
            .wrapping_add((e & f) ^ (!e & g))
            .wrapping_add(k)
            .wrapping_add(w0);
        let big0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
        let t2 = big0.wrapping_add((a & b) ^ (a & c) ^ (b & c));
        (a, b, c, d, e, f, g, last) = (t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g);
    }
    for (h, v) in h.iter_mut().zip([a, b, c, d, e, f, g, last]) {
        *h = h.wrapping_add(v);
    }
}

// Tables: RFC 1319's substitution of 0..256 drawn from pi; FIPS 180-4 sections 4.2.3, 5.3.4 and
// 5.3.5 (the fractional parts of roots of the first primes, computed exactly).
const MD2_S: [u8; 256] = [
    41, 46, 67, 201, 162, 216, 124, 1, 61, 54, 84, 161, 236, 240, 6, 19, 98, 167, 5, 243, 192, 199,
    115, 140, 152, 147, 43, 217, 188, 76, 130, 202, 30, 155, 87, 60, 253, 212, 224, 22, 103, 66,
    111, 24, 138, 23, 229, 18, 190, 78, 196, 214, 218, 158, 222, 73, 160, 251, 245, 142, 187, 47,
    238, 122, 169, 104, 121, 145, 21, 178, 7, 63, 148, 194, 16, 137, 11, 34, 95, 33, 128, 127, 93,
    154, 90, 144, 50, 39, 53, 62, 204, 231, 191, 247, 151, 3, 255, 25, 48, 179, 72, 165, 181, 209,
    215, 94, 146, 42, 172, 86, 170, 198, 79, 184, 56, 210, 150, 164, 125, 182, 118, 252, 107, 226,
    156, 116, 4, 241, 69, 157, 112, 89, 100, 113, 135, 32, 134, 91, 207, 101, 230, 45, 168, 2, 27,
    96, 37, 173, 174, 176, 185, 246, 28, 70, 97, 105, 52, 64, 126, 15, 85, 71, 163, 35, 221, 81,
    175, 58, 195, 92, 249, 206, 186, 197, 234, 38, 44, 83, 13, 110, 133, 40, 132, 9, 211, 223, 205,
    244, 65, 129, 77, 82, 106, 220, 55, 200, 108, 193, 171, 250, 36, 225, 123, 8, 12, 189, 177, 74,
    120, 136, 149, 139, 227, 99, 232, 109, 233, 203, 213, 254, 59, 0, 29, 57, 242, 239, 183, 14,
    102, 88, 208, 228, 166, 119, 114, 248, 235, 117, 75, 10, 49, 68, 80, 180, 143, 237, 31, 26,
    219, 153, 141, 51, 159, 17, 131, 20,
];
const SHA384_START: [u64; 8] = [
    0xcbbb_9d5d_c105_9ed8,
    0x629a_292a_367c_d507,
    0x9159_015a_3070_dd17,
    0x152f_ecd8_f70e_5939,
    0x6733_2667_ffc0_0b31,
    0x8eb4_4a87_6858_1511,
    0xdb0c_2e0d_64f9_8fa7,
    0x47b5_481d_befa_4fa4,
];
const SHA512_START: [u64; 8] = [
    0x6a09_e667_f3bc_c908,
    0xbb67_ae85_84ca_a73b,
    0x3c6e_f372_fe94_f82b,
    0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1,
    0x9b05_688c_2b3e_6c1f,
    0x1f83_d9ab_fb41_bd6b,
    0x5be0_cd19_137e_2179,
];
const SHA512_K: [u64; 80] = [
    0x428a_2f98_d728_ae22,
    0x7137_4491_23ef_65cd,
    0xb5c0_fbcf_ec4d_3b2f,
    0xe9b5_dba5_8189_dbbc,
    0x3956_c25b_f348_b538,
    0x59f1_11f1_b605_d019,
    0x923f_82a4_af19_4f9b,
    0xab1c_5ed5_da6d_8118,
    0xd807_aa98_a303_0242,
    0x1283_5b01_4570_6fbe,
    0x2431_85be_4ee4_b28c,
    0x550c_7dc3_d5ff_b4e2,
    0x72be_5d74_f27b_896f,
    0x80de_b1fe_3b16_96b1,
    0x9bdc_06a7_25c7_1235,
    0xc19b_f174_cf69_2694,
    0xe49b_69c1_9ef1_4ad2,
    0xefbe_4786_384f_25e3,
    0x0fc1_9dc6_8b8c_d5b5,
    0x240c_a1cc_77ac_9c65,
    0x2de9_2c6f_592b_0275,
    0x4a74_84aa_6ea6_e483,
    0x5cb0_a9dc_bd41_fbd4,
    0x76f9_88da_8311_53b5,
    0x983e_5152_ee66_dfab,
    0xa831_c66d_2db4_3210,
    0xb003_27c8_98fb_213f,
    0xbf59_7fc7_beef_0ee4,
    0xc6e0_0bf3_3da8_8fc2,
    0xd5a7_9147_930a_a725,
    0x06ca_6351_e003_826f,
    0x1429_2967_0a0e_6e70,
    0x27b7_0a85_46d2_2ffc,
    0x2e1b_2138_5c26_c926,
    0x4d2c_6dfc_5ac4_2aed,
    0x5338_0d13_9d95_b3df,
    0x650a_7354_8baf_63de,
    0x766a_0abb_3c77_b2a8,
    0x81c2_c92e_47ed_aee6,
    0x9272_2c85_1482_353b,
    0xa2bf_e8a1_4cf1_0364,
    0xa81a_664b_bc42_3001,
    0xc24b_8b70_d0f8_9791,
    0xc76c_51a3_0654_be30,
    0xd192_e819_d6ef_5218,
    0xd699_0624_5565_a910,
    0xf40e_3585_5771_202a,
    0x106a_a070_32bb_d1b8,
    0x19a4_c116_b8d2_d0c8,
    0x1e37_6c08_5141_ab53,
    0x2748_774c_df8e_eb99,
    0x34b0_bcb5_e19b_48a8,
    0x391c_0cb3_c5c9_5a63,
    0x4ed8_aa4a_e341_8acb,
    0x5b9c_ca4f_7763_e373,
    0x682e_6ff3_d6b2_b8a3,
    0x748f_82ee_5def_b2fc,
    0x78a5_636f_4317_2f60,
    0x84c8_7814_a1f0_ab72,
    0x8cc7_0208_1a64_39ec,
    0x90be_fffa_2363_1e28,
    0xa450_6ceb_de82_bde9,
    0xbef9_a3f7_b2c6_7915,
    0xc671_78f2_e372_532b,
    0xca27_3ece_ea26_619c,
    0xd186_b8c7_21c0_c207,
    0xeada_7dd6_cde0_eb1e,
    0xf57d_4f7f_ee6e_d178,
    0x06f0_67aa_7217_6fba,
    0x0a63_7dc5_a2c8_98a6,
    0x113f_9804_bef9_0dae,
    0x1b71_0b35_131c_471b,
    0x28db_77f5_2304_7d84,
    0x32ca_ab7b_40c7_2493,
    0x3c9e_be0a_15c9_bebc,
    0x431d_67c4_9c10_0d4c,
    0x4cc5_d4be_cb3e_42b6,
    0x597f_299c_fc65_7e2a,
    0x5fcb_6fab_3ad6_faec,
    0x6c44_198c_4a47_5817,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn of(alg: Alg, key: Option<&[u8]>, data: &[u8], piece: usize) -> String {
        let mut hasher = Hasher::new(alg, key);
        let mut rest = data;
        while !rest.is_empty() {
            let (head, tail) = rest
                .split_at_checked(piece.min(rest.len()))
                .unwrap_or_default();
            hasher.update(head);
            rest = tail;
        }
        hex(&hasher.digest())
    }

    /// FIPS 180-4's example messages, RFC 1319/1320/1321's "" and "abc", and test cases 2 and 6
    /// of RFC 4231 (the second with a key longer than a block) with each hash. Fed whole and in
    /// pieces that straddle the block ends.
    #[test]
    fn published_vectors() {
        let two: &[u8] = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmn\
                           hijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
        let long_key = [0xaau8; 131];
        let cases: [(Alg, [&str; 5]); 7] = [
            (
                Alg::Md2,
                [
                    "8350e5a3e24c153df2275c9f80692773",
                    "da853b0d3f88d99b30283a69e6ded6bb",
                    "2c194d0376411dc0b8485d3abe2a4b6b",
                    "292f9d34f9e311846de86c495d7adfa2",
                    "5c47872738133867b7340f703d4796f4",
                ],
            ),
            (
                Alg::Md4,
                [
                    "31d6cfe0d16ae931b73c59d7e0c089c0",
                    "a448017aaf21d8525fc10ae87aa6729d",
                    "2102d1d94bd58ebf5aa25c305bb783ad",
                    "be192c588a8e914d8a59b474a828128f",
                    "9b425b17dca842189afa6d9a95b00a18",
                ],
            ),
            (
                Alg::Md5,
                [
                    "d41d8cd98f00b204e9800998ecf8427e",
                    "900150983cd24fb0d6963f7d28e17f72",
                    "03dd8807a93175fb062dfb55dc7d359c",
                    "750c783e6ab0b503eaa86e310a5db738",
                    "bfecaf4efff90a3a668f3922fec3762d",
                ],
            ),
            (
                Alg::Sha1,
                [
                    "da39a3ee5e6b4b0d3255bfef95601890afd80709",
                    "a9993e364706816aba3e25717850c26c9cd0d89d",
                    "a49b2446a02c645bf419f995b67091253a04a259",
                    "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79",
                    "90d0dace1c1bdc957339307803160335bde6df2b",
                ],
            ),
            (
                Alg::Sha256,
                [
                    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
                    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                    "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
                    "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
                    "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
                ],
            ),
            (
                Alg::Sha384,
                [
                    concat!(
                        "38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da",
                        "274edebfe76f65fbd51ad2f14898b95b",
                    ),
                    concat!(
                        "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed",
                        "8086072ba1e7cc2358baeca134c825a7",
                    ),
                    concat!(
                        "09330c33f71147e83d192fc782cd1b4753111b173b3b05d22fa08086e3b0f712",
                        "fcc7c71a557e2db966c3e9fa91746039",
                    ),
                    concat!(
                        "af45d2e376484031617f78d2b58a6b1b9c7ef464f5a01b47e42ec3736322445e",
                        "8e2240ca5e69e2c78b3239ecfab21649",
                    ),
                    concat!(
                        "4ece084485813e9088d2c63a041bc5b44f9ef1012a2b588f3cd11f05033ac4c6",
                        "0c2ef6ab4030fe8296248df163f44952",
                    ),
                ],
            ),
            (
                Alg::Sha512,
                [
                    concat!(
                        "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce",
                        "47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e",
                    ),
                    concat!(
                        "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a",
                        "2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
                    ),
                    concat!(
                        "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018",
                        "501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909",
                    ),
                    concat!(
                        "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea250554",
                        "9758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737",
                    ),
                    concat!(
                        "80b24263c7c1a3ebb71493c1dd7be8b49b46d1f41b4aeec1121b013783f8f352",
                        "6b56d037e05f2598bd0fd2215d6a1e5295e64f73f63f0aec8b915a985d786598",
                    ),
                ],
            ),
        ];
        for (alg, [empty, abc, long, jefe, larger]) in cases {
            for piece in [1, 7, 64, 1000] {
                assert_eq!(of(alg, None, b"", piece), empty, "{alg:?}");
                assert_eq!(of(alg, None, b"abc", piece), abc, "{alg:?}");
                assert_eq!(of(alg, None, two, piece), long, "{alg:?} by {piece}");
                let got = of(alg, Some(b"Jefe"), b"what do ya want for nothing?", piece);
                assert_eq!(got, jefe, "{alg:?} by {piece}");
                let message = b"Test Using Larger Than Block-Size Key - Hash Key First";
                let got = of(alg, Some(&long_key), message, piece);
                assert_eq!(got, larger, "{alg:?} by {piece}");
            }
        }
    }

    #[test]
    fn digest_leaves_the_state_and_reset_keeps_the_key() {
        for alg in Alg::ALL {
            let mut hasher = Hasher::new(alg, Some(b"key"));
            hasher.update(b"ab");
            let first = hasher.digest();
            assert_eq!(first.len(), alg.digest_len() as usize, "{alg:?}");
            assert_eq!(hasher.digest(), first, "{alg:?}");
            let mut twin = hasher.clone();
            twin.update(b"c");
            assert_eq!(hasher.digest(), first, "{alg:?}");
            assert_ne!(twin.digest(), first, "{alg:?}");
            twin.reset();
            twin.update(b"ab");
            assert_eq!(twin.digest(), first, "{alg:?}");
        }
    }
}
