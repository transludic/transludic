//! The container's checksum: the MD5 block transform of RFC 1321 (public domain) with another last
//! block. Microsoft's hlsl-specs INF-0004, appendix 1, gives that block: the bit count is its first
//! word, the message's rest and the 0x80 padding follow from byte 4, and the last word is
//! `1 | (byte count << 1)`.
//!
//! What it leaves open was settled with real containers (363 of shipped programs, and the ones in tests/data):
//! the hashed bytes are all those after the checksum field, from byte 20 to the end; and when the rest
//! and its 0x80 don't fit into bytes 4 to 59, they fill a block of their own first, as in RFC 1321, and
//! the last block has only the two counts.

/// Shift amounts, RFC 1321 section 3.4: four for each round, used in turn.
const SHIFTS: [[u32; 4]; 4] = [
    [7, 12, 17, 22],
    [5, 9, 14, 20],
    [4, 11, 16, 23],
    [6, 10, 15, 21],
];

/// `floor(2^32 * abs(sin(i + 1)))`, RFC 1321 section 3.4, one row of 16 for each round.
const SINES: [[u32; 16]; 4] = [
    [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821,
    ],
    [
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681,
        0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8,
        0x676f02d9, 0x8d2a4c8a,
    ],
    [
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60,
        0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5,
        0x1fa27cf8, 0xc4ac5665,
    ],
    [
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d,
        0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235,
        0x2ad7d2bb, 0xeb86d391,
    ],
];

fn transform(state: [u32; 4], block: &[u8; 64]) -> [u32; 4] {
    let mut words = [0u32; 16];
    for (word, bytes) in words.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_le_bytes(*bytes);
    }
    let [mut a, mut b, mut c, mut d] = state;
    for (round, (sines, shifts)) in (0u32..).zip(SINES.iter().zip(&SHIFTS)) {
        for (i, (sine, shift)) in (0u32..).zip(sines.iter().zip(shifts.iter().cycle())) {
            let (mixed, word) = match round {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), i.wrapping_mul(5).wrapping_add(1)),
                2 => (b ^ c ^ d, i.wrapping_mul(3).wrapping_add(5)),
                _ => (c ^ (b | !d), i.wrapping_mul(7)),
            };
            let word = words.get((word & 15) as usize).copied().unwrap_or_default();
            let sum = a.wrapping_add(mixed).wrapping_add(*sine).wrapping_add(word);
            (a, d, c, b) = (d, c, b, b.wrapping_add(sum.rotate_left(*shift)));
        }
    }
    let [sa, sb, sc, sd] = state;
    [
        sa.wrapping_add(a),
        sb.wrapping_add(b),
        sc.wrapping_add(c),
        sd.wrapping_add(d),
    ]
}

/// The whole blocks of `data` hashed, and the bytes left over.
fn start(data: &[u8]) -> ([u32; 4], &[u8]) {
    let (blocks, rest) = data.as_chunks::<64>();
    // The initial state, RFC 1321 section 3.3.
    let state = blocks
        .iter()
        .fold([0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476], transform);
    (state, rest)
}

fn finish(state: [u32; 4]) -> [u8; 16] {
    let mut out = [0; 16];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_le_bytes();
    }
    out
}

/// A block that holds `parts`, one after another, and zeros after them.
fn block(parts: [&[u8]; 3]) -> [u8; 64] {
    let mut out = [0; 64];
    for (to, from) in out.iter_mut().zip(parts.into_iter().flatten()) {
        *to = *from;
    }
    out
}

/// The checksum of a container whose bytes from 20 on are `data`.
pub fn checksum(data: &[u8]) -> [u8; 16] {
    let (mut state, rest) = start(data);
    // The counts are 32-bit words; the container's own size field is one too.
    let count = data.len() as u32;
    let bits = (count << 3).to_le_bytes();
    let mut last = if rest.len() < 56 {
        block([&bits, rest, &[0x80]])
    } else {
        state = transform(state, &block([rest, &[0x80], &[]]));
        block([&bits, &[], &[]])
    };
    if let Some(end) = last.last_chunk_mut::<4>() {
        *end = (1 | (count << 1)).to_le_bytes();
    }
    finish(transform(state, &last))
}

/// RFC 1321's own MD5, for the test that checks `transform` against the RFC's test suite.
#[cfg(test)]
pub(crate) fn md5(data: &[u8]) -> [u8; 16] {
    let (mut state, rest) = start(data);
    let mut last = block([rest, &[0x80], &[]]);
    if rest.len() >= 56 {
        state = transform(state, &last);
        last = [0; 64];
    }
    if let Some(end) = last.last_chunk_mut::<8>() {
        *end = ((data.len() as u64) << 3).to_le_bytes();
    }
    finish(transform(state, &last))
}

#[cfg(test)]
mod tests;
