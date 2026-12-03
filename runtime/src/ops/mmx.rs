//! MMX integer instructions on `M64` registers.
//!
//! In wasm with simd128 an `M64` is a `v128` whose low 64 bits hold the register (the upper half is
//! don't-care). Registers then stay in vector locals between instructions and across loop
//! iterations; as u64 they went through i64x2.splat / extract_lane around every op, which V8 turns
//! into GPR<->XMM moves (SoftDrv's span loops carry MMX accumulators from one iteration to the next).
//! Elsewhere an `M64` is a `u64`, and x86-64 runs most ops on SSE2 inside each helper.
//!
//! Every op also has a lane-by-lane version on u64, `<op>::scalar`: the fallback, and the reference
//! the tests check the vector versions against.

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use std::arch::wasm32::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub type M64 = v128;
#[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
pub type M64 = u64;

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub const M64_ZERO: M64 = u64x2(0, 0);
#[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
pub const M64_ZERO: M64 = 0;

// ---- Moves between MMX registers and 32/64-bit values (movd, movq, memory operands).

/// A 64-bit value (movq from memory) as a register.
#[inline(always)]
pub fn m64(x: u64) -> M64 {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    return u64x2(x, 0);
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    return x;
}
/// A 32-bit value as a register, zero-extended (movd; the 32-bit memory form of punpckl*).
#[inline(always)]
pub fn m64_from_u32(x: u32) -> M64 {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    return u32x4(x, 0, 0, 0);
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    return x as u64;
}
#[inline(always)]
pub fn m64_to_u64(x: M64) -> u64 {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    return u64x2_extract_lane::<0>(x);
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    return x;
}
#[inline(always)]
pub fn m64_to_u32(x: M64) -> u32 {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    return u32x4_extract_lane::<0>(x);
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    return x as u32;
}

// ---- Lane helpers for the scalar versions.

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
fn zip8(x: u64, y: u64, f: impl Fn(u8, u8) -> u8) -> u64 {
    let (a, b) = (b8(x), b8(y));
    from_b8(std::array::from_fn(|i| f(a[i], b[i])))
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

/// `op!(name(x, y: T) sse: expr, wasm: expr, scalar: expr)` defines `pub fn name(x: M64, y: T) ->
/// M64` (T is M64, or u64 for a shift count) and `name::scalar(x: u64, y: u64) -> u64`. The wasm
/// expression sees x and y as they are; the optional SSE one (x86-64) sees them as __m128i.
macro_rules! op {
    ($name:ident($x:ident, $y:ident: $t:ty) $(sse: $sse:expr,)? wasm: $wasm:expr, scalar: $scalar:expr) => {
        #[inline]
        #[allow(unused_variables, unreachable_code)]
        pub fn $name($x: M64, $y: $t) -> M64 {
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            return $wasm;
            $(
                #[cfg(target_arch = "x86_64")]
                return unsafe {
                    let ($x, $y) = (v($x), v($y));
                    u($sse)
                };
            )?
            #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
            return $name::scalar($x, $y);
        }
        pub mod $name {
            #[allow(unused_imports)]
            use super::*;
            #[inline]
            pub fn scalar(x: u64, y: u64) -> u64 {
                ($scalar)(x, y)
            }
        }
    };
}

op!(pxor(x, y: M64) wasm: v128_xor(x, y), scalar: |x: u64, y: u64| x ^ y);
op!(pand(x, y: M64) wasm: v128_and(x, y), scalar: |x: u64, y: u64| x & y);
op!(por(x, y: M64) wasm: v128_or(x, y), scalar: |x: u64, y: u64| x | y);
// x86's pandn inverts the destination; wasm's andnot(a, b) is a & !b.
op!(pandn(x, y: M64) wasm: v128_andnot(y, x), scalar: |x: u64, y: u64| !x & y);

op!(paddb(x, y: M64) wasm: i8x16_add(x, y),
    scalar: |x, y| zip8(x, y, |a, b| a.wrapping_add(b)));
op!(paddw(x, y: M64) sse: _mm_add_epi16(x, y), wasm: i16x8_add(x, y),
    scalar: |x, y| zip16(x, y, |a, b| a.wrapping_add(b)));
op!(paddd(x, y: M64) sse: _mm_add_epi32(x, y), wasm: i32x4_add(x, y),
    scalar: |x, y| zip32(x, y, |a, b| a.wrapping_add(b)));
op!(psubb(x, y: M64) wasm: i8x16_sub(x, y),
    scalar: |x, y| zip8(x, y, |a, b| a.wrapping_sub(b)));
op!(psubw(x, y: M64) sse: _mm_sub_epi16(x, y), wasm: i16x8_sub(x, y),
    scalar: |x, y| zip16(x, y, |a, b| a.wrapping_sub(b)));
op!(psubd(x, y: M64) sse: _mm_sub_epi32(x, y), wasm: i32x4_sub(x, y),
    scalar: |x, y| zip32(x, y, |a, b| a.wrapping_sub(b)));

op!(paddsb(x, y: M64) wasm: i8x16_add_sat(x, y),
    scalar: |x, y| zip8(x, y, |a, b| (a as i8).saturating_add(b as i8) as u8));
op!(paddsw(x, y: M64) sse: _mm_adds_epi16(x, y), wasm: i16x8_add_sat(x, y),
    scalar: |x, y| zip16(x, y, |a, b| (a as i16).saturating_add(b as i16) as u16));
op!(paddusb(x, y: M64) sse: _mm_adds_epu8(x, y), wasm: u8x16_add_sat(x, y),
    scalar: |x, y| zip8(x, y, |a, b| a.saturating_add(b)));
op!(paddusw(x, y: M64) sse: _mm_adds_epu16(x, y), wasm: u16x8_add_sat(x, y),
    scalar: |x, y| zip16(x, y, |a, b| a.saturating_add(b)));
op!(psubsb(x, y: M64) wasm: i8x16_sub_sat(x, y),
    scalar: |x, y| zip8(x, y, |a, b| (a as i8).saturating_sub(b as i8) as u8));
op!(psubsw(x, y: M64) sse: _mm_subs_epi16(x, y), wasm: i16x8_sub_sat(x, y),
    scalar: |x, y| zip16(x, y, |a, b| (a as i16).saturating_sub(b as i16) as u16));
op!(psubusb(x, y: M64) sse: _mm_subs_epu8(x, y), wasm: u8x16_sub_sat(x, y),
    scalar: |x, y| zip8(x, y, |a, b| a.saturating_sub(b)));
op!(psubusw(x, y: M64) wasm: u16x8_sub_sat(x, y),
    scalar: |x, y| zip16(x, y, |a, b| a.saturating_sub(b)));

op!(pmullw(x, y: M64) sse: _mm_mullo_epi16(x, y), wasm: i16x8_mul(x, y),
    scalar: |x, y| zip16(x, y, |a, b| a.wrapping_mul(b)));
// Signed 16x16 multiply, keeping the high 16 bits of each 32-bit product.
op!(pmulhw(x, y: M64) sse: _mm_mulhi_epi16(x, y),
    wasm: { let p = i32x4_shr(i32x4_extmul_low_i16x8(x, y), 16); i16x8_narrow_i32x4(p, p) },
    scalar: |x, y| zip16(x, y, |a, b| (((a as i16 as i32) * (b as i16 as i32)) >> 16) as u16));
// Multiply signed words and add adjacent pairs into dwords.
op!(pmaddwd(x, y: M64) sse: _mm_madd_epi16(x, y), wasm: i32x4_dot_i16x8(x, y),
scalar: |x, y| {
    let (a, b) = (w4(x), w4(y));
    let p = |i: usize| (a[i] as i16 as i32).wrapping_mul(b[i] as i16 as i32);
    from_d2([p(0).wrapping_add(p(1)) as u32, p(2).wrapping_add(p(3)) as u32])
});

// Packs take x's lanes then y's: put both in one vector first.
op!(packsswb(x, y: M64) wasm: { let c = i64x2_shuffle::<0, 2>(x, y); i8x16_narrow_i16x8(c, c) },
scalar: |x, y| {
    let s = |v: u16| (v as i16).clamp(-128, 127) as i8 as u8;
    let (a, b) = (w4(x), w4(y));
    from_b8([s(a[0]), s(a[1]), s(a[2]), s(a[3]), s(b[0]), s(b[1]), s(b[2]), s(b[3])])
});
op!(packuswb(x, y: M64) sse: { let c = _mm_unpacklo_epi64(x, y); _mm_packus_epi16(c, c) },
wasm: { let c = i64x2_shuffle::<0, 2>(x, y); u8x16_narrow_i16x8(c, c) },
scalar: |x, y| {
    let s = |v: u16| (v as i16).clamp(0, 0xff) as u8;
    let (a, b) = (w4(x), w4(y));
    from_b8([s(a[0]), s(a[1]), s(a[2]), s(a[3]), s(b[0]), s(b[1]), s(b[2]), s(b[3])])
});
op!(packssdw(x, y: M64) sse: { let c = _mm_unpacklo_epi64(x, y); _mm_packs_epi32(c, c) },
wasm: { let c = i64x2_shuffle::<0, 2>(x, y); i16x8_narrow_i32x4(c, c) },
scalar: |x, y| {
    let s = |v: u32| (v as i32).clamp(-32768, 32767) as i16 as u16;
    let (a, b) = (d2(x), d2(y));
    from_w4([s(a[0]), s(a[1]), s(b[0]), s(b[1])])
});

// Unpacks interleave the low (punpckl*: the memory forms read only 32 bits) or high halves.
op!(punpcklbw(x, y: M64) sse: _mm_unpacklo_epi8(x, y),
wasm: i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(x, y),
scalar: |x, y| {
    let (a, b) = (b8(x), b8(y));
    from_b8([a[0], b[0], a[1], b[1], a[2], b[2], a[3], b[3]])
});
op!(punpcklwd(x, y: M64) wasm: i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(x, y),
scalar: |x, y| {
    let (a, b) = (w4(x), w4(y));
    from_w4([a[0], b[0], a[1], b[1]])
});
op!(punpckldq(x, y: M64) wasm: i32x4_shuffle::<0, 4, 1, 5>(x, y),
    scalar: |x: u64, y: u64| x as u32 as u64 | y << 32);
op!(punpckhbw(x, y: M64)
wasm: i8x16_shuffle::<4, 20, 5, 21, 6, 22, 7, 23, 4, 20, 5, 21, 6, 22, 7, 23>(x, y),
scalar: |x, y| {
    let (a, b) = (b8(x), b8(y));
    from_b8([a[4], b[4], a[5], b[5], a[6], b[6], a[7], b[7]])
});
op!(punpckhwd(x, y: M64) wasm: i16x8_shuffle::<2, 10, 3, 11, 2, 10, 3, 11>(x, y),
scalar: |x, y| {
    let (a, b) = (w4(x), w4(y));
    from_w4([a[2], b[2], a[3], b[3]])
});
op!(punpckhdq(x, y: M64) wasm: i32x4_shuffle::<1, 5, 1, 5>(x, y),
    scalar: |x: u64, y: u64| (x >> 32) | (y >> 32) << 32);

op!(pcmpeqb(x, y: M64) wasm: i8x16_eq(x, y),
    scalar: |x, y| zip8(x, y, |a, b| if a == b { 0xff } else { 0 }));
op!(pcmpeqw(x, y: M64) wasm: i16x8_eq(x, y),
    scalar: |x, y| zip16(x, y, |a, b| if a == b { 0xffff } else { 0 }));
op!(pcmpeqd(x, y: M64) wasm: i32x4_eq(x, y),
    scalar: |x, y| zip32(x, y, |a, b| if a == b { !0 } else { 0 }));
op!(pcmpgtb(x, y: M64) wasm: i8x16_gt(x, y),
    scalar: |x, y| zip8(x, y, |a, b| if (a as i8) > (b as i8) { 0xff } else { 0 }));
op!(pcmpgtw(x, y: M64) wasm: i16x8_gt(x, y),
    scalar: |x, y| zip16(x, y, |a, b| if (a as i16) > (b as i16) { 0xffff } else { 0 }));
op!(pcmpgtd(x, y: M64) wasm: i32x4_gt(x, y),
    scalar: |x, y| zip32(x, y, |a, b| if (a as i32) > (b as i32) { !0 } else { 0 }));

// Shifts by a count (x86 semantics: an over-wide count clears the lanes, or fills them with
// the sign bit for arithmetic shifts; SSE matches, wasm takes the count modulo the width).
op!(psllw(x, n: u64) sse: _mm_sll_epi16(x, n),
    wasm: if n > 15 { M64_ZERO } else { i16x8_shl(x, n as u32) },
    scalar: |x, n: u64| if n > 15 { 0 } else { zip16(x, 0, |a, _| a << n) });
op!(psrlw(x, n: u64) sse: _mm_srl_epi16(x, n),
    wasm: if n > 15 { M64_ZERO } else { u16x8_shr(x, n as u32) },
    scalar: |x, n: u64| if n > 15 { 0 } else { zip16(x, 0, |a, _| a >> n) });
op!(psraw(x, n: u64) sse: _mm_sra_epi16(x, n), wasm: i16x8_shr(x, n.min(15) as u32),
    scalar: |x, n: u64| zip16(x, 0, |a, _| ((a as i16) >> n.min(15)) as u16));
op!(pslld(x, n: u64) sse: _mm_sll_epi32(x, n),
    wasm: if n > 31 { M64_ZERO } else { i32x4_shl(x, n as u32) },
    scalar: |x, n: u64| if n > 31 { 0 } else { zip32(x, 0, |a, _| a << n) });
op!(psrld(x, n: u64) sse: _mm_srl_epi32(x, n),
    wasm: if n > 31 { M64_ZERO } else { u32x4_shr(x, n as u32) },
    scalar: |x, n: u64| if n > 31 { 0 } else { zip32(x, 0, |a, _| a >> n) });
op!(psrad(x, n: u64) sse: _mm_sra_epi32(x, n), wasm: i32x4_shr(x, n.min(31) as u32),
    scalar: |x, n: u64| zip32(x, 0, |a, _| ((a as i32) >> n.min(31)) as u32));
op!(psllq(x, n: u64) wasm: if n > 63 { M64_ZERO } else { i64x2_shl(x, n as u32) },
    scalar: |x: u64, n: u64| if n > 63 { 0 } else { x << n });
op!(psrlq(x, n: u64) wasm: if n > 63 { M64_ZERO } else { u64x2_shr(x, n as u32) },
    scalar: |x: u64, n: u64| if n > 63 { 0 } else { x >> n });

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A register holding x, with junk in the upper half where registers have one (wasm): the ops
    /// must not depend on it.
    #[allow(unused_variables)]
    fn reg(x: u64, junk: u64) -> M64 {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        return u64x2(x, junk);
        #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
        return x;
    }

    /// Every op against its scalar reference, on edge values and pseudo-random lanes; returns the
    /// first mismatch. Public so a wasm build can run it too (the vector versions there differ from
    /// the native ones).
    pub fn check_all() -> Option<String> {
        let ops: [(&str, fn(M64, M64) -> M64, fn(u64, u64) -> u64); 33] = [
            ("pxor", pxor, pxor::scalar),
            ("pand", pand, pand::scalar),
            ("por", por, por::scalar),
            ("pandn", pandn, pandn::scalar),
            ("paddb", paddb, paddb::scalar),
            ("paddw", paddw, paddw::scalar),
            ("paddd", paddd, paddd::scalar),
            ("psubb", psubb, psubb::scalar),
            ("psubw", psubw, psubw::scalar),
            ("psubd", psubd, psubd::scalar),
            ("paddsb", paddsb, paddsb::scalar),
            ("paddsw", paddsw, paddsw::scalar),
            ("paddusb", paddusb, paddusb::scalar),
            ("paddusw", paddusw, paddusw::scalar),
            ("psubsb", psubsb, psubsb::scalar),
            ("psubsw", psubsw, psubsw::scalar),
            ("psubusb", psubusb, psubusb::scalar),
            ("psubusw", psubusw, psubusw::scalar),
            ("pmullw", pmullw, pmullw::scalar),
            ("pmulhw", pmulhw, pmulhw::scalar),
            ("pmaddwd", pmaddwd, pmaddwd::scalar),
            ("packsswb", packsswb, packsswb::scalar),
            ("packuswb", packuswb, packuswb::scalar),
            ("packssdw", packssdw, packssdw::scalar),
            ("punpcklbw", punpcklbw, punpcklbw::scalar),
            ("punpcklwd", punpcklwd, punpcklwd::scalar),
            ("punpckldq", punpckldq, punpckldq::scalar),
            ("punpckhbw", punpckhbw, punpckhbw::scalar),
            ("punpckhwd", punpckhwd, punpckhwd::scalar),
            ("punpckhdq", punpckhdq, punpckhdq::scalar),
            ("pcmpeqb", pcmpeqb, pcmpeqb::scalar),
            ("pcmpeqw", pcmpeqw, pcmpeqw::scalar),
            ("pcmpeqd", pcmpeqd, pcmpeqd::scalar),
        ];
        let more: [(&str, fn(M64, M64) -> M64, fn(u64, u64) -> u64); 3] = [
            ("pcmpgtb", pcmpgtb, pcmpgtb::scalar),
            ("pcmpgtw", pcmpgtw, pcmpgtw::scalar),
            ("pcmpgtd", pcmpgtd, pcmpgtd::scalar),
        ];
        let shifts: [(&str, fn(M64, u64) -> M64, fn(u64, u64) -> u64); 8] = [
            ("psllw", psllw, psllw::scalar),
            ("psrlw", psrlw, psrlw::scalar),
            ("psraw", psraw, psraw::scalar),
            ("pslld", pslld, pslld::scalar),
            ("psrld", psrld, psrld::scalar),
            ("psrad", psrad, psrad::scalar),
            ("psllq", psllq, psllq::scalar),
            ("psrlq", psrlq, psrlq::scalar),
        ];
        let edge = [
            0,
            1,
            0x7fff_8000_ffff_0001,
            0x8000_7fff_0080_ff7f,
            u64::MAX,
            0x0123_4567_89ab_cdef,
            0x8000_8000_8000_8000,
            0x7f80_017f_ff00_8081,
        ];
        let mut r = 0x9e37_79b9_7f4a_7c15u64;
        let mut vals: Vec<u64> = edge.to_vec();
        for _ in 0..2000 {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            vals.push(r);
        }
        let n = vals.len();
        for (name, f, g) in ops.iter().chain(more.iter()) {
            for (i, &x) in vals.iter().enumerate() {
                for y in [vals[(i * 7 + 3) % n], x] {
                    let got = m64_to_u64(f(reg(x, vals[(i + 1) % n]), reg(y, vals[(i + 2) % n])));
                    if got != g(x, y) {
                        return Some(format!(
                            "{name}({x:#x}, {y:#x}) = {got:#x}, not {:#x}",
                            g(x, y)
                        ));
                    }
                }
            }
        }
        let mut counts: Vec<u64> = (0..=65).collect();
        counts.extend([255, 1000, 1 << 32, u64::MAX]);
        for (name, f, g) in shifts {
            for (i, &x) in vals.iter().enumerate() {
                for &c in &counts {
                    let got = m64_to_u64(f(reg(x, vals[(i + 1) % n]), c));
                    if got != g(x, c) {
                        return Some(format!(
                            "{name}({x:#x}, {c}) = {got:#x}, not {:#x}",
                            g(x, c)
                        ));
                    }
                }
            }
        }
        for (i, &x) in vals.iter().enumerate() {
            let junk = reg(x, vals[(i + 1) % n]);
            let ok = m64_to_u64(m64(x)) == x
                && m64_to_u64(m64_from_u32(x as u32)) == x as u32 as u64
                && m64_to_u32(junk) == x as u32
                && m64_to_u64(junk) == x;
            if !ok {
                return Some(format!("conversions of {x:#x}"));
            }
        }
        None
    }

    #[test]
    fn simd_matches_scalar() {
        if let Some(e) = check_all() {
            panic!("{e}");
        }
    }

    #[test]
    fn mmx_lanes() {
        let t = |f: fn(M64, M64) -> M64, x: u64, y: u64| m64_to_u64(f(m64(x), m64(y)));
        assert_eq!(
            t(paddw, 0xffff_0001_7fff_0002, 0x0001_0001_0001_0003),
            0x0000_0002_8000_0005
        );
        assert_eq!(
            t(psubsw, 0x8000_0000_0000_7fff, 0x0001_0000_0000_ffff),
            0x8000_0000_0000_7fff
        );
        assert_eq!(
            t(pmaddwd, 0x0002_0003_0004_0005, 0x0010_0010_0001_0001),
            0x50_0000_0009
        );
        assert_eq!(t(packssdw, 0x0001_0000_ffff_8000, 0), 0x7fff_8000);
        assert_eq!(
            t(punpcklwd, 0x2222_1111, 0x4444_3333),
            0x4444_2222_3333_1111
        );
        assert_eq!(
            t(punpckhdq, 0x1111_2222_3333_4444, 0x5555_6666_7777_8888),
            0x5555_6666_1111_2222
        );
        assert_eq!(
            m64_to_u64(psrad(m64(0x8000_0000_0000_0010), 4)),
            0xf800_0000_0000_0001
        );
        assert_eq!(
            t(pcmpgtw, 0x0001_ffff_0000_0005, 0x0000_0000_0000_0005),
            0xffff_0000_0000_0000
        );
        assert_eq!(t(pandn, 0xff00, 0x0ff0), 0x00f0);
    }
}
