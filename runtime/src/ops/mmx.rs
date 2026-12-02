trait Unpack<T> {
    fn unpack(self) -> T;
}

impl Unpack<[u32; 2]> for u64 {
    #[inline]
    fn unpack(self) -> [u32; 2] {
        [(self >> 0) as u32, (self >> 32) as u32]
    }
}

impl Unpack<[i32; 2]> for u64 {
    #[inline]
    fn unpack(self) -> [i32; 2] {
        [(self >> 0) as i32, (self >> 32) as i32]
    }
}

impl Unpack<[u16; 4]> for u64 {
    #[inline]
    fn unpack(self) -> [u16; 4] {
        [
            (self >> 0) as u16,
            (self >> 16) as u16,
            (self >> 32) as u16,
            (self >> 48) as u16,
        ]
    }
}

impl Unpack<[i16; 4]> for u64 {
    #[inline]
    fn unpack(self) -> [i16; 4] {
        let x: [u16; 4] = self.unpack();
        [x[0] as i16, x[1] as i16, x[2] as i16, x[3] as i16]
    }
}

impl Unpack<[i8; 8]> for u64 {
    #[inline]
    fn unpack(self) -> [i8; 8] {
        let x: [u8; 8] = self.unpack();
        x.map(|b| b as i8)
    }
}

impl Unpack<[u8; 8]> for u64 {
    #[inline]
    fn unpack(self) -> [u8; 8] {
        self.to_le_bytes()
    }
}

impl Unpack<[u16; 2]> for u32 {
    #[inline]
    fn unpack(self) -> [u16; 2] {
        [(self >> 0) as u16, (self >> 16) as u16]
    }
}

impl Unpack<[u8; 4]> for u32 {
    #[inline]
    fn unpack(self) -> [u8; 4] {
        self.to_le_bytes()
    }
}

trait Pack {
    type Target;
    fn pack(self) -> Self::Target;
}

impl Pack for [u32; 2] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        (self[0] as u64) | ((self[1] as u64) << 32)
    }
}

impl Pack for [i16; 4] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        self.map(|b| b as u16).pack()
    }
}

impl Pack for [u16; 4] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        (self[0] as u64)
            | ((self[1] as u64) << 16)
            | ((self[2] as u64) << 32)
            | ((self[3] as u64) << 48)
    }
}

impl Pack for [u8; 8] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        u64::from_le_bytes(self)
    }
}

impl Pack for [i8; 8] {
    type Target = u64;
    #[inline]
    fn pack(self) -> u64 {
        self.map(|b| b as u8).pack()
    }
}

impl Pack for [u16; 2] {
    type Target = u32;
    #[inline]
    fn pack(self) -> u32 {
        (self[0] as u32) | ((self[1] as u32) << 16)
    }
}

impl Pack for [u8; 4] {
    type Target = u32;
    #[inline]
    fn pack(self) -> u32 {
        u32::from_le_bytes(self)
    }
}

#[inline]
pub fn paddsb(x: u64, y: u64) -> u64 {
    let x: [i8; 8] = x.unpack();
    let y: [i8; 8] = y.unpack();
    [
        x[0].saturating_add(y[0]),
        x[1].saturating_add(y[1]),
        x[2].saturating_add(y[2]),
        x[3].saturating_add(y[3]),
        x[4].saturating_add(y[4]),
        x[5].saturating_add(y[5]),
        x[6].saturating_add(y[6]),
        x[7].saturating_add(y[7]),
    ]
    .pack()
}

// ---- Lane helpers for the rest of the MMX integer instruction set.

#[inline(always)]
fn b8(x: u64) -> [u8; 8] {
    x.to_le_bytes()
}
#[inline(always)]
fn from_b8(b: [u8; 8]) -> u64 {
    u64::from_le_bytes(b)
}
#[inline(always)]
fn w4(x: u64) -> [u16; 4] {
    [
        x as u16,
        (x >> 16) as u16,
        (x >> 32) as u16,
        (x >> 48) as u16,
    ]
}
#[inline(always)]
fn from_w4(w: [u16; 4]) -> u64 {
    w[0] as u64 | (w[1] as u64) << 16 | (w[2] as u64) << 32 | (w[3] as u64) << 48
}
#[inline(always)]
fn d2(x: u64) -> [u32; 2] {
    [x as u32, (x >> 32) as u32]
}
#[inline(always)]
fn from_d2(d: [u32; 2]) -> u64 {
    d[0] as u64 | (d[1] as u64) << 32
}
#[inline(always)]
fn zip8(x: [u8; 8], y: [u8; 8], f: impl Fn(u8, u8) -> u8) -> u64 {
    from_b8(std::array::from_fn(|i| f(x[i], y[i])))
}
#[inline(always)]
fn zip16(x: u64, y: u64, f: impl Fn(u16, u16) -> u16) -> u64 {
    let (a, b) = (w4(x), w4(y));
    from_w4(std::array::from_fn(|i| f(a[i], b[i])))
}
#[inline(always)]
fn zip32(x: u64, y: u64, f: impl Fn(u32, u32) -> u32) -> u64 {
    let (a, b) = (d2(x), d2(y));
    from_d2([f(a[0], b[0]), f(a[1], b[1])])
}

#[inline]
pub fn paddb(x: u64, y: u64) -> u64 {
    zip8(b8(x), b8(y), |a, b| a.wrapping_add(b))
}
#[inline]
pub fn psubb(x: u64, y: u64) -> u64 {
    zip8(b8(x), b8(y), |a, b| a.wrapping_sub(b))
}
#[inline]
pub fn psubsb(x: u64, y: u64) -> u64 {
    zip8(b8(x), b8(y), |a, b| (a as i8).saturating_sub(b as i8) as u8)
}
#[inline]
pub fn psubusw(x: u64, y: u64) -> u64 {
    zip16(x, y, |a, b| a.saturating_sub(b))
}

#[inline]
pub fn psllq(x: u64, n: u64) -> u64 {
    if n > 63 { 0 } else { x << n }
}
#[inline]
pub fn psrlq(x: u64, n: u64) -> u64 {
    if n > 63 { 0 } else { x >> n }
}
#[inline]
pub fn packsswb(x: u64, y: u64) -> u64 {
    let s = |v: u16| (v as i16).clamp(-128, 127) as i8 as u8;
    let (a, b) = (w4(x), w4(y));
    from_b8([
        s(a[0]),
        s(a[1]),
        s(a[2]),
        s(a[3]),
        s(b[0]),
        s(b[1]),
        s(b[2]),
        s(b[3]),
    ])
}
/// Interleave the low words of x and y (the memory form reads only 32 bits).
#[inline]
pub fn punpcklwd(x: u32, y: u32) -> u64 {
    from_w4([x as u16, y as u16, (x >> 16) as u16, (y >> 16) as u16])
}
#[inline]
pub fn punpckldq(x: u32, y: u32) -> u64 {
    x as u64 | (y as u64) << 32
}
#[inline]
pub fn punpckhbw(x: u64, y: u64) -> u64 {
    let (a, b) = (b8(x), b8(y));
    from_b8([a[4], b[4], a[5], b[5], a[6], b[6], a[7], b[7]])
}
#[inline]
pub fn punpckhwd(x: u64, y: u64) -> u64 {
    let (a, b) = (w4(x), w4(y));
    from_w4([a[2], b[2], a[3], b[3]])
}
#[inline]
pub fn punpckhdq(x: u64, y: u64) -> u64 {
    (x >> 32) | (y >> 32) << 32
}

#[inline]
pub fn pcmpeqb(x: u64, y: u64) -> u64 {
    zip8(b8(x), b8(y), |a, b| if a == b { 0xff } else { 0 })
}
#[inline]
pub fn pcmpeqw(x: u64, y: u64) -> u64 {
    zip16(x, y, |a, b| if a == b { 0xffff } else { 0 })
}
#[inline]
pub fn pcmpeqd(x: u64, y: u64) -> u64 {
    zip32(x, y, |a, b| if a == b { !0 } else { 0 })
}
#[inline]
pub fn pcmpgtb(x: u64, y: u64) -> u64 {
    zip8(
        b8(x),
        b8(y),
        |a, b| if (a as i8) > (b as i8) { 0xff } else { 0 },
    )
}
#[inline]
pub fn pcmpgtw(x: u64, y: u64) -> u64 {
    zip16(
        x,
        y,
        |a, b| if (a as i16) > (b as i16) { 0xffff } else { 0 },
    )
}
#[inline]
pub fn pcmpgtd(x: u64, y: u64) -> u64 {
    zip32(x, y, |a, b| if (a as i32) > (b as i32) { !0 } else { 0 })
}

// ---- Ops with SIMD implementations. Each runs in one vector instruction or a few: SSE2 on
// x86-64 (always present) and simd128 in wasm, with the lane-by-lane version as fallback
// and test reference (`<op>::scalar`). Only the low 64 bits of the vector are used.

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use std::arch::wasm32::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn v(x: u64) -> __m128i {
    unsafe { _mm_cvtsi64_si128(x as i64) }
}
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn u(x: __m128i) -> u64 {
    unsafe { _mm_cvtsi128_si64(x) as u64 }
}
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
fn v(x: u64) -> v128 {
    u64x2_splat(x)
}
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
fn u(x: v128) -> u64 {
    u64x2_extract_lane::<0>(x)
}

/// `simd!(name(x, y: T; a, b) sse: expr, wasm: expr, scalar: expr)` defines `pub fn name(x: T,
/// y: T) -> u64` and `name::scalar`; the SIMD expressions see `a`, `b` (x and y as vectors).
macro_rules! simd {
    ($name:ident($x:ident, $y:ident: $t:ty; $a:ident, $b:ident) sse: $sse:expr, wasm: $wasm:expr, scalar: $scalar:expr) => {
        #[inline]
        #[allow(unused_variables, unreachable_code)]
        pub fn $name($x: $t, $y: $t) -> u64 {
            #[cfg(target_arch = "x86_64")]
            return unsafe {
                let ($a, $b) = (v($x as u64), v($y as u64));
                u($sse)
            };
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            return {
                let ($a, $b) = (v($x as u64), v($y as u64));
                u($wasm)
            };
            $name::scalar($x, $y)
        }
        pub mod $name {
            #[allow(unused_imports)]
            use super::*;
            #[inline]
            pub fn scalar(x: $t, y: $t) -> u64 {
                ($scalar)(x, y)
            }
        }
    };
}

simd!(paddw(x, y: u64; a, b) sse: _mm_add_epi16(a, b), wasm: i16x8_add(a, b),
    scalar: |x, y| zip16(x, y, |a, b| a.wrapping_add(b)));
simd!(paddd(x, y: u64; a, b) sse: _mm_add_epi32(a, b), wasm: i32x4_add(a, b),
    scalar: |x, y| zip32(x, y, |a, b| a.wrapping_add(b)));
simd!(psubw(x, y: u64; a, b) sse: _mm_sub_epi16(a, b), wasm: i16x8_sub(a, b),
    scalar: |x, y| zip16(x, y, |a, b| a.wrapping_sub(b)));
simd!(psubd(x, y: u64; a, b) sse: _mm_sub_epi32(a, b), wasm: i32x4_sub(a, b),
    scalar: |x, y| zip32(x, y, |a, b| a.wrapping_sub(b)));
simd!(paddsw(x, y: u64; a, b) sse: _mm_adds_epi16(a, b), wasm: i16x8_add_sat(a, b),
    scalar: |x, y| zip16(x, y, |a, b| (a as i16).saturating_add(b as i16) as u16));
simd!(psubsw(x, y: u64; a, b) sse: _mm_subs_epi16(a, b), wasm: i16x8_sub_sat(a, b),
    scalar: |x, y| zip16(x, y, |a, b| (a as i16).saturating_sub(b as i16) as u16));
simd!(paddusw(x, y: u64; a, b) sse: _mm_adds_epu16(a, b), wasm: u16x8_add_sat(a, b),
    scalar: |x, y| zip16(x, y, |a, b| a.saturating_add(b)));
simd!(paddusb(x, y: u64; a, b) sse: _mm_adds_epu8(a, b), wasm: u8x16_add_sat(a, b),
    scalar: |x: u64, y: u64| zip8(b8(x), b8(y), |a, b| a.saturating_add(b)));
simd!(psubusb(x, y: u64; a, b) sse: _mm_subs_epu8(a, b), wasm: u8x16_sub_sat(a, b),
    scalar: |x: u64, y: u64| zip8(b8(x), b8(y), |a, b| a.saturating_sub(b)));
simd!(pmullw(x, y: u64; a, b) sse: _mm_mullo_epi16(a, b), wasm: i16x8_mul(a, b),
    scalar: |x, y| zip16(x, y, |a, b| a.wrapping_mul(b)));
// Signed 16x16 multiply, keeping the high 16 bits of each 32-bit product.
simd!(pmulhw(x, y: u64; a, b) sse: _mm_mulhi_epi16(a, b),
    wasm: { let p = i32x4_shr(i32x4_extmul_low_i16x8(a, b), 16); i16x8_narrow_i32x4(p, p) },
    scalar: |x, y| zip16(x, y, |a, b| (((a as i16 as i32) * (b as i16 as i32)) >> 16) as u16));
// Multiply signed words and add adjacent pairs into dwords.
simd!(pmaddwd(x, y: u64; a, b) sse: _mm_madd_epi16(a, b), wasm: i32x4_dot_i16x8(a, b),
scalar: |x, y| {
    let (a, b) = (w4(x), w4(y));
    let p = |i: usize| (a[i] as i16 as i32).wrapping_mul(b[i] as i16 as i32);
    from_d2([p(0).wrapping_add(p(1)) as u32, p(2).wrapping_add(p(3)) as u32])
});
// Packs take x's lanes then y's: put both in one vector first.
simd!(packuswb(x, y: u64; a, b) sse: { let c = _mm_unpacklo_epi64(a, b); _mm_packus_epi16(c, c) },
wasm: { let c = i64x2(x as i64, y as i64); u8x16_narrow_i16x8(c, c) },
scalar: |x, y| {
    let s = |v: u16| (v as i16).clamp(0, 0xff) as u8;
    let (a, b) = (w4(x), w4(y));
    from_b8([s(a[0]), s(a[1]), s(a[2]), s(a[3]), s(b[0]), s(b[1]), s(b[2]), s(b[3])])
});
simd!(packssdw(x, y: u64; a, b) sse: { let c = _mm_unpacklo_epi64(a, b); _mm_packs_epi32(c, c) },
wasm: { let c = i64x2(x as i64, y as i64); i16x8_narrow_i32x4(c, c) },
scalar: |x, y| {
    let s = |v: u32| (v as i32).clamp(-32768, 32767) as i16 as u16;
    let (a, b) = (d2(x), d2(y));
    from_w4([s(a[0]), s(a[1]), s(b[0]), s(b[1])])
});
// The memory forms read only 32 bits.
simd!(punpcklbw(x, y: u32; a, b) sse: _mm_unpacklo_epi8(a, b),
wasm: i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(a, b),
scalar: |x: u32, y: u32| {
    let (a, b) = (x.to_le_bytes(), y.to_le_bytes());
    from_b8([a[0], b[0], a[1], b[1], a[2], b[2], a[3], b[3]])
});

// Shifts by a count (x86 semantics: an over-wide count clears the lanes, or fills them with
// the sign bit for arithmetic shifts; SSE matches, wasm takes the count modulo the width).
simd!(psllw(x, y: u64; a, b) sse: _mm_sll_epi16(a, b),
    wasm: if y > 15 { u64x2_splat(0) } else { i16x8_shl(a, y as u32) },
    scalar: |x, n: u64| if n > 15 { 0 } else { zip16(x, 0, |a, _| a << n) });
simd!(psrlw(x, y: u64; a, b) sse: _mm_srl_epi16(a, b),
    wasm: if y > 15 { u64x2_splat(0) } else { u16x8_shr(a, y as u32) },
    scalar: |x, n: u64| if n > 15 { 0 } else { zip16(x, 0, |a, _| a >> n) });
simd!(psraw(x, y: u64; a, b) sse: _mm_sra_epi16(a, b), wasm: i16x8_shr(a, y.min(15) as u32),
    scalar: |x, n: u64| zip16(x, 0, |a, _| ((a as i16) >> n.min(15)) as u16));
simd!(pslld(x, y: u64; a, b) sse: _mm_sll_epi32(a, b),
    wasm: if y > 31 { u64x2_splat(0) } else { i32x4_shl(a, y as u32) },
    scalar: |x, n: u64| if n > 31 { 0 } else { zip32(x, 0, |a, _| a << n) });
simd!(psrld(x, y: u64; a, b) sse: _mm_srl_epi32(a, b),
    wasm: if y > 31 { u64x2_splat(0) } else { u32x4_shr(a, y as u32) },
    scalar: |x, n: u64| if n > 31 { 0 } else { zip32(x, 0, |a, _| a >> n) });
simd!(psrad(x, y: u64; a, b) sse: _mm_sra_epi32(a, b), wasm: i32x4_shr(a, y.min(31) as u32),
    scalar: |x, n: u64| zip32(x, 0, |a, _| ((a as i32) >> n.min(31)) as u32));

#[cfg(test)]
mod simd_tests {
    use super::*;

    /// Every SIMD op against its scalar reference, on edge values and pseudo-random lanes.
    #[test]
    fn simd_matches_scalar() {
        let ops: [(&str, fn(u64, u64) -> u64, fn(u64, u64) -> u64); 20] = [
            ("paddw", paddw, paddw::scalar),
            ("paddd", paddd, paddd::scalar),
            ("psubw", psubw, psubw::scalar),
            ("psubd", psubd, psubd::scalar),
            ("paddsw", paddsw, paddsw::scalar),
            ("psubsw", psubsw, psubsw::scalar),
            ("paddusw", paddusw, paddusw::scalar),
            ("paddusb", paddusb, paddusb::scalar),
            ("psubusb", psubusb, psubusb::scalar),
            ("pmullw", pmullw, pmullw::scalar),
            ("pmulhw", pmulhw, pmulhw::scalar),
            ("pmaddwd", pmaddwd, pmaddwd::scalar),
            ("packuswb", packuswb, packuswb::scalar),
            ("packssdw", packssdw, packssdw::scalar),
            ("psllw", psllw, psllw::scalar),
            ("psrlw", psrlw, psrlw::scalar),
            ("psraw", psraw, psraw::scalar),
            ("pslld", pslld, pslld::scalar),
            ("psrld", psrld, psrld::scalar),
            ("psrad", psrad, psrad::scalar),
        ];
        let edge = [
            0,
            1,
            0x7fff_8000_ffff_0001,
            0x8000_7fff_0080_ff7f,
            u64::MAX,
            0x0123_4567_89ab_cdef,
        ];
        let mut r = 0x9e37_79b9_7f4a_7c15u64;
        let mut vals: Vec<u64> = edge.to_vec();
        for _ in 0..2000 {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            vals.push(r);
        }
        let counts = [0u64, 1, 4, 15, 16, 31, 32, 63, 64, 1000];
        for (name, f, g) in ops {
            let shift = name.starts_with("ps")
                && (name.contains("ll") || name.contains("rl") || name.contains("ra"));
            for (i, &x) in vals.iter().enumerate() {
                let ys: Vec<u64> = if shift {
                    counts.to_vec()
                } else {
                    vec![vals[(i * 7 + 3) % vals.len()], x]
                };
                for y in ys {
                    assert_eq!(f(x, y), g(x, y), "{name}({x:#x}, {y:#x})");
                }
            }
        }
        for &x in &vals {
            let (a, b) = (x as u32, (x >> 32) as u32);
            assert_eq!(punpcklbw(a, b), punpcklbw::scalar(a, b));
        }
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;
    #[test]
    fn mmx_lanes() {
        assert_eq!(
            paddw(0xffff_0001_7fff_0002, 0x0001_0001_0001_0003),
            0x0000_0002_8000_0005
        );
        assert_eq!(
            psubsw(0x8000_0000_0000_7fff, 0x0001_0000_0000_ffff),
            0x8000_0000_0000_7fff
        );
        assert_eq!(
            pmaddwd(0x0002_0003_0004_0005, 0x0010_0010_0001_0001),
            0x50_0000_0009
        );
        assert_eq!(packssdw(0x0001_0000_ffff_8000, 0), 0x7fff_8000);
        assert_eq!(punpcklwd(0x2222_1111, 0x4444_3333), 0x4444_2222_3333_1111);
        assert_eq!(
            punpckhdq(0x1111_2222_3333_4444, 0x5555_6666_7777_8888),
            0x5555_6666_1111_2222
        );
        assert_eq!(psrad(0x8000_0000_0000_0010, 4), 0xf800_0000_0000_0001);
        assert_eq!(
            pcmpgtw(0x0001_ffff_0000_0005, 0x0000_0000_0000_0005),
            0xffff_0000_0000_0000
        );
    }
}
