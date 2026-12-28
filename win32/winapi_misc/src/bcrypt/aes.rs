// provenance: clean FIPS 197, NIST SP 800-38A and SP 800-38D
//! AES with 128, 192 and 256-bit keys, the ECB, CBC and CFB modes over a buffer in place, and GCM
//! fed in pieces. The tables are computed at build time from FIPS 197's definitions.

/// Multiplication by x in GF(2^8) modulo x^8 + x^4 + x^3 + x + 1 (FIPS 197 section 4.2.1).
const fn xtime(a: u8) -> u8 {
    let reduce = if a & 0x80 != 0 { 0x1b } else { 0 };
    a.wrapping_shl(1) ^ reduce
}

const fn times(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        a = xtime(a);
        b = b.wrapping_shr(1);
    }
    product
}

/// The multiplicative inverse, x^254; 0 stays 0.
const fn inverse(mut x: u8) -> u8 {
    let mut result = 1;
    let mut exponent = 254u8;
    while exponent != 0 {
        if exponent & 1 != 0 {
            result = times(result, x);
        }
        x = times(x, x);
        exponent = exponent.wrapping_shr(1);
    }
    result
}

/// SubBytes on one byte (section 5.1.1).
const fn substitute(x: u8) -> u8 {
    let b = inverse(x);
    b ^ b.rotate_left(1) ^ b.rotate_left(2) ^ b.rotate_left(3) ^ b.rotate_left(4) ^ 0x63
}

/// InvSubBytes on one byte: the affine map undone, then the inverse (section 5.3.2).
const fn unsubstitute(y: u8) -> u8 {
    inverse(y.rotate_left(1) ^ y.rotate_left(3) ^ y.rotate_left(6) ^ 0x05)
}

const fn byte_table(inverted: bool) -> [u8; 256] {
    let mut table = [0; 256];
    let mut rest: &mut [u8] = &mut table;
    let mut x = 0u8;
    while let [first, tail @ ..] = rest {
        *first = if inverted {
            unsubstitute(x)
        } else {
            substitute(x)
        };
        x = x.wrapping_add(1);
        rest = tail;
    }
    table
}

/// For each byte: its substitute times the first column of the (Inv)MixColumns matrix, as the
/// big-endian word of a column. The other rows' bytes use the same word rotated.
const fn column_table(inverted: bool) -> [u32; 256] {
    let mut table = [0; 256];
    let mut rest: &mut [u32] = &mut table;
    let mut x = 0u8;
    while let [first, tail @ ..] = rest {
        *first = if inverted {
            let s = unsubstitute(x);
            u32::from_be_bytes([times(s, 14), times(s, 9), times(s, 13), times(s, 11)])
        } else {
            let s = substitute(x);
            u32::from_be_bytes([times(s, 2), s, s, times(s, 3)])
        };
        x = x.wrapping_add(1);
        rest = tail;
    }
    table
}

static SBOX: [u8; 256] = byte_table(false);
static INV_SBOX: [u8; 256] = byte_table(true);
static ENC: [u32; 256] = column_table(false);
static DEC: [u32; 256] = column_table(true);

fn byte_of(table: &[u8; 256], i: u8) -> u8 {
    table.get(usize::from(i)).copied().unwrap_or_default()
}

fn word_of(table: &[u32; 256], i: u8) -> u32 {
    table.get(usize::from(i)).copied().unwrap_or_default()
}

/// One output column of a full round: row r's byte comes from the r-th argument.
fn mix(table: &[u32; 256], a: u32, b: u32, c: u32, d: u32) -> u32 {
    let [a0, ..] = a.to_be_bytes();
    let [_, b1, ..] = b.to_be_bytes();
    let [_, _, c2, _] = c.to_be_bytes();
    let [.., d3] = d.to_be_bytes();
    word_of(table, a0)
        ^ word_of(table, b1).rotate_right(8)
        ^ word_of(table, c2).rotate_right(16)
        ^ word_of(table, d3).rotate_right(24)
}

/// The same without MixColumns, for the last round and the key schedule.
fn pick(table: &[u8; 256], a: u32, b: u32, c: u32, d: u32) -> u32 {
    let [a0, ..] = a.to_be_bytes();
    let [_, b1, ..] = b.to_be_bytes();
    let [_, _, c2, _] = c.to_be_bytes();
    let [.., d3] = d.to_be_bytes();
    u32::from_be_bytes([
        byte_of(table, a0),
        byte_of(table, b1),
        byte_of(table, c2),
        byte_of(table, d3),
    ])
}

fn columns(block: [u8; 16]) -> [u32; 4] {
    let v = u128::from_be_bytes(block);
    [
        (v >> 96) as u32,
        (v >> 64) as u32,
        (v >> 32) as u32,
        v as u32,
    ]
}

fn bytes([a, b, c, d]: [u32; 4]) -> [u8; 16] {
    (u128::from(a) << 96 | u128::from(b) << 64 | u128::from(c) << 32 | u128::from(d)).to_be_bytes()
}

fn add_key([a, b, c, d]: [u32; 4], [k0, k1, k2, k3]: [u32; 4]) -> [u32; 4] {
    [a ^ k0, b ^ k1, c ^ k2, d ^ k3]
}

pub(super) fn xor(a: [u8; 16], b: [u8; 16]) -> [u8; 16] {
    (u128::from_ne_bytes(a) ^ u128::from_ne_bytes(b)).to_ne_bytes()
}

/// How the blocks are chained. CFB's number is the segment's width in bits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    Ecb,
    Cbc,
    Cfb8,
    Cfb128,
}

/// An expanded key. Cleared when dropped.
#[derive(Clone)]
pub(super) struct Aes {
    /// The round keys of the cipher, Nr + 1 of them.
    enc: Vec<[u32; 4]>,
    /// Those of the equivalent inverse cipher (section 5.3.5), in the order it uses them.
    dec: Vec<[u32; 4]>,
}

impl Aes {
    /// None unless the key has 16, 24 or 32 bytes.
    pub(super) fn new(key: &[u8]) -> Option<Aes> {
        let (nk, rounds) = match key.len() {
            16 => (4usize, 10usize),
            24 => (6, 12),
            32 => (8, 14),
            _ => return None,
        };
        // KeyExpansion (section 5.2).
        let mut w = [0u32; 60];
        for (word, four) in w.iter_mut().zip(key.chunks_exact(4)) {
            *word = u32::from_be_bytes(four.try_into().unwrap_or_default());
        }
        let mut rcon = 1u8;
        let total = rounds.wrapping_add(1).wrapping_mul(4);
        for i in nk..total {
            let get = |j: usize| w.get(j).copied().unwrap_or_default();
            let mut t = get(i.wrapping_sub(1));
            match i.checked_rem(nk) {
                Some(0) => {
                    let r = t.rotate_left(8);
                    t = pick(&SBOX, r, r, r, r) ^ u32::from_be_bytes([rcon, 0, 0, 0]);
                    rcon = xtime(rcon);
                }
                Some(4) if nk == 8 => t = pick(&SBOX, t, t, t, t),
                _ => {}
            }
            let next = get(i.wrapping_sub(nk)) ^ t;
            if let Some(slot) = w.get_mut(i) {
                *slot = next;
            }
        }
        let enc: Vec<[u32; 4]> = w
            .chunks_exact(4)
            .take(rounds.wrapping_add(1))
            .map(|k| <[u32; 4]>::try_from(k).unwrap_or_default())
            .collect();
        let dec = enc
            .iter()
            .rev()
            .enumerate()
            .map(|(round, &key)| {
                if round == 0 || round == rounds {
                    return key;
                }
                // InvMixColumns: DEC undoes the substitution it has built in.
                key.map(|k| {
                    let s = pick(&SBOX, k, k, k, k);
                    mix(&DEC, s, s, s, s)
                })
            })
            .collect();
        w.fill(0);
        std::hint::black_box(&w);
        Some(Aes { enc, dec })
    }

    pub(super) fn encrypt(&self, block: [u8; 16]) -> [u8; 16] {
        let [first, middle @ .., last] = self.enc.as_slice() else {
            return [0; 16];
        };
        let mut s = add_key(columns(block), *first);
        for key in middle {
            let [a, b, c, d] = s;
            let round = [
                mix(&ENC, a, b, c, d),
                mix(&ENC, b, c, d, a),
                mix(&ENC, c, d, a, b),
                mix(&ENC, d, a, b, c),
            ];
            s = add_key(round, *key);
        }
        let [a, b, c, d] = s;
        let end = [
            pick(&SBOX, a, b, c, d),
            pick(&SBOX, b, c, d, a),
            pick(&SBOX, c, d, a, b),
            pick(&SBOX, d, a, b, c),
        ];
        bytes(add_key(end, *last))
    }

    pub(super) fn decrypt(&self, block: [u8; 16]) -> [u8; 16] {
        let [first, middle @ .., last] = self.dec.as_slice() else {
            return [0; 16];
        };
        let mut s = add_key(columns(block), *first);
        for key in middle {
            let [a, b, c, d] = s;
            let round = [
                mix(&DEC, a, d, c, b),
                mix(&DEC, b, a, d, c),
                mix(&DEC, c, b, a, d),
                mix(&DEC, d, c, b, a),
            ];
            s = add_key(round, *key);
        }
        let [a, b, c, d] = s;
        let end = [
            pick(&INV_SBOX, a, d, c, b),
            pick(&INV_SBOX, b, a, d, c),
            pick(&INV_SBOX, c, b, a, d),
            pick(&INV_SBOX, d, c, b, a),
        ];
        bytes(add_key(end, *last))
    }

    /// Encrypts or decrypts `data` in place. Its length is a multiple of the mode's unit (16, or
    /// 1 for CFB8). `iv` is the chaining value and is left ready for the data that follows.
    pub(super) fn run(&self, mode: Mode, decrypt: bool, iv: &mut [u8; 16], data: &mut [u8]) {
        if mode == Mode::Cfb8 {
            for byte in data {
                let [key_byte, ..] = self.encrypt(*iv);
                let output = *byte ^ key_byte;
                let cipher = if decrypt { *byte } else { output };
                let register = u128::from_be_bytes(*iv) << 8 | u128::from(cipher);
                *iv = register.to_be_bytes();
                *byte = output;
            }
            return;
        }
        for chunk in data.chunks_exact_mut(16) {
            let Ok(input) = <[u8; 16]>::try_from(&*chunk) else {
                return;
            };
            let output = match (mode, decrypt) {
                (Mode::Ecb, false) => self.encrypt(input),
                (Mode::Ecb, true) => self.decrypt(input),
                (Mode::Cbc, false) => {
                    *iv = self.encrypt(xor(input, *iv));
                    *iv
                }
                (Mode::Cbc, true) => {
                    let plain = xor(self.decrypt(input), *iv);
                    *iv = input;
                    plain
                }
                _ => {
                    let out = xor(input, self.encrypt(*iv));
                    *iv = if decrypt { input } else { out };
                    out
                }
            };
            for (to, from) in chunk.iter_mut().zip(output) {
                *to = from;
            }
        }
    }
}

impl Drop for Aes {
    fn drop(&mut self) {
        self.enc.fill([0; 4]);
        self.dec.fill([0; 4]);
        std::hint::black_box(self);
    }
}

/// x^128 = x^7 + x^2 + x + 1 in GCM's bit order (SP 800-38D section 6.3).
const fn halve(v: u128) -> u128 {
    let reduce = if v & 1 != 0 { 0xe1 << 120 } else { 0 };
    v.wrapping_shr(1) ^ reduce
}

/// What the four bits that a shift by four drops add back.
const fn reductions() -> [u128; 16] {
    let mut table = [0; 16];
    let mut rest: &mut [u128] = &mut table;
    let mut dropped = 0u128;
    while let [first, tail @ ..] = rest {
        *first = halve(halve(halve(halve(dropped))));
        dropped = dropped.wrapping_add(1);
        rest = tail;
    }
    table
}

static REDUCTIONS: [u128; 16] = reductions();

fn entry(table: &[u128; 16], nibble: u128) -> u128 {
    table
        .get((nibble & 15) as usize)
        .copied()
        .unwrap_or_default()
}

/// GHASH (section 6.4) with a table of the hash key times every four-bit polynomial.
struct Ghash {
    table: [u128; 16],
    y: u128,
}

impl Ghash {
    fn new(h: u128) -> Ghash {
        let powers = [h, halve(h), halve(halve(h)), halve(halve(halve(h)))];
        let mut table = [0u128; 16];
        for (nibble, value) in table.iter_mut().enumerate() {
            for (bit, power) in [8, 4, 2, 1].into_iter().zip(powers) {
                if nibble & bit != 0 {
                    *value ^= power;
                }
            }
        }
        Ghash { table, y: 0 }
    }

    fn block(&mut self, block: u128) {
        let x = self.y ^ block;
        let mut z = 0u128;
        for shift in 0..32u32 {
            let nibble = x.wrapping_shr(shift.wrapping_mul(4));
            z = (z >> 4) ^ entry(&REDUCTIONS, z) ^ entry(&self.table, nibble);
        }
        self.y = z;
    }

    /// `data`, its last block filled up with zeros.
    fn padded(&mut self, data: &[u8]) {
        for chunk in data.chunks(16) {
            let mut block = [0u8; 16];
            for (to, from) in block.iter_mut().zip(chunk) {
                *to = *from;
            }
            self.block(u128::from_be_bytes(block));
        }
    }

    fn lengths(&mut self, first: u64, second: u64) {
        let bits = |n: u64| u128::from(n.wrapping_mul(8));
        self.block(bits(first) << 64 | bits(second));
    }
}

impl Drop for Ghash {
    fn drop(&mut self) {
        self.table.fill(0);
        self.y = 0;
        std::hint::black_box(self);
    }
}

/// inc32 (section 6.2).
fn next_counter(counter: u128) -> u128 {
    (counter & !0xffff_ffff) | u128::from((counter as u32).wrapping_add(1))
}

/// One GCM encryption or decryption (sections 7.1 and 7.2). Every piece given to `apply` but the
/// last is a multiple of 16 bytes long.
pub(super) struct Gcm<'a> {
    aes: &'a Aes,
    ghash: Ghash,
    counter: u128,
    mask: u128,
    aad_len: u64,
    len: u64,
}

impl<'a> Gcm<'a> {
    pub(super) fn new(aes: &'a Aes, nonce: &[u8], aad: &[u8]) -> Gcm<'a> {
        let h = u128::from_be_bytes(aes.encrypt([0; 16]));
        let start = if nonce.len() == 12 {
            let mut block = [0u8; 16];
            for (to, from) in block.iter_mut().zip(nonce) {
                *to = *from;
            }
            u128::from_be_bytes(block) | 1
        } else {
            let mut ghash = Ghash::new(h);
            ghash.padded(nonce);
            ghash.lengths(0, nonce.len() as u64);
            ghash.y
        };
        let mut ghash = Ghash::new(h);
        ghash.padded(aad);
        Gcm {
            aes,
            ghash,
            counter: next_counter(start),
            mask: u128::from_be_bytes(aes.encrypt(start.to_be_bytes())),
            aad_len: aad.len() as u64,
            len: 0,
        }
    }

    pub(super) fn apply(&mut self, decrypt: bool, data: &mut [u8]) {
        if decrypt {
            self.ghash.padded(data);
        }
        for chunk in data.chunks_mut(16) {
            let stream = self.aes.encrypt(self.counter.to_be_bytes());
            self.counter = next_counter(self.counter);
            for (byte, key) in chunk.iter_mut().zip(stream) {
                *byte ^= key;
            }
        }
        if !decrypt {
            self.ghash.padded(data);
        }
        self.len = self.len.wrapping_add(data.len() as u64);
    }

    pub(super) fn tag(mut self) -> [u8; 16] {
        self.ghash.lengths(self.aad_len, self.len);
        (self.ghash.y ^ self.mask).to_be_bytes()
    }
}

#[cfg(test)]
#[path = "tests_aes.rs"]
mod tests;
