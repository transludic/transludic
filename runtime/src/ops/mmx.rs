//! MMX and SSE2 integer ops. Each works on an MMX register (`M64`) or an XMM register (u128),
//! the two `Vector`s: the same lane operation over 8 or 16 bytes. Most run in one or two
//! SSE2 instructions natively and simd128 instructions in wasm, with the lane-by-lane version
//! (`<op>::scalar`) as fallback and test reference.
//!
//! In wasm with simd128 an `M64` is a `v128` whose low 64 bits hold the register (the upper half
//! is don't-care). Registers then stay in vector locals between instructions and across loop
//! iterations; as u64 they went through i64x2.splat / extract_lane around every op, which V8
//! turns into GPR<->XMM moves (SoftDrv's span loops carry MMX accumulators from one iteration to
//! the next). Elsewhere an `M64` is a `u64`.

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
use std::arch::wasm32::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[cfg(target_arch = "x86_64")]
pub type V128 = __m128i;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub type V128 = v128;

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

/// An MMX (`M64`, or u64) or XMM (u128) register's bits.
pub trait Vector: Copy {
    /// 8 or 16.
    const BYTES: usize;
    fn to_bytes(self) -> [u8; 16];
    fn from_bytes(b: [u8; 16]) -> Self;
    /// As a SIMD vector. An MMX value is the low half; the high half is zero natively and
    /// anything in wasm, so only lane-wise results of the low half are meaningful.
    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    ))]
    fn v(self) -> V128;
    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    ))]
    fn u(x: V128) -> Self;
}

impl Vector for u64 {
    const BYTES: usize = 8;
    #[inline(always)]
    fn to_bytes(self) -> [u8; 16] {
        (self as u128).to_le_bytes()
    }
    #[inline(always)]
    fn from_bytes(b: [u8; 16]) -> Self {
        u128::from_le_bytes(b) as u64
    }
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn v(self) -> V128 {
        unsafe { _mm_cvtsi64_si128(self as i64) }
    }
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn u(x: V128) -> u64 {
        unsafe { _mm_cvtsi128_si64(x) as u64 }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    #[inline(always)]
    fn v(self) -> V128 {
        u64x2_splat(self)
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    #[inline(always)]
    fn u(x: V128) -> u64 {
        u64x2_extract_lane::<0>(x)
    }
}

/// wasm's `M64`: the register in the low half of a v128, the high half ignored.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
impl Vector for v128 {
    const BYTES: usize = 8;
    #[inline(always)]
    fn to_bytes(self) -> [u8; 16] {
        (u64x2_extract_lane::<0>(self) as u128).to_le_bytes()
    }
    #[inline(always)]
    fn from_bytes(b: [u8; 16]) -> Self {
        m64(u128::from_le_bytes(b) as u64)
    }
    #[inline(always)]
    fn v(self) -> V128 {
        self
    }
    #[inline(always)]
    fn u(x: V128) -> v128 {
        x
    }
}

impl Vector for u128 {
    const BYTES: usize = 16;
    #[inline(always)]
    fn to_bytes(self) -> [u8; 16] {
        self.to_le_bytes()
    }
    #[inline(always)]
    fn from_bytes(b: [u8; 16]) -> Self {
        u128::from_le_bytes(b)
    }
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn v(self) -> V128 {
        unsafe { std::mem::transmute::<u128, V128>(self) }
    }
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn u(x: V128) -> u128 {
        unsafe { std::mem::transmute::<V128, u128>(x) }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    #[inline(always)]
    fn v(self) -> V128 {
        u64x2(self as u64, (self >> 64) as u64)
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    #[inline(always)]
    fn u(x: V128) -> u128 {
        u64x2_extract_lane::<0>(x) as u128 | (u64x2_extract_lane::<1>(x) as u128) << 64
    }
}

// ---- Lane helpers (the scalar versions).

trait Lane: Copy {
    const SIZE: usize;
    fn at(b: &[u8; 16], i: usize) -> Self;
    fn put(self, b: &mut [u8; 16], i: usize);
}
macro_rules! lane {
    ($($t:ty),*) => {$(
        impl Lane for $t {
            const SIZE: usize = std::mem::size_of::<$t>();
            #[inline(always)]
            fn at(b: &[u8; 16], i: usize) -> Self {
                <$t>::from_le_bytes(b[i * Self::SIZE..][..Self::SIZE].try_into().unwrap())
            }
            #[inline(always)]
            fn put(self, b: &mut [u8; 16], i: usize) {
                b[i * Self::SIZE..][..Self::SIZE].copy_from_slice(&self.to_le_bytes())
            }
        }
    )*};
}
lane!(u8, u16, u32, u64);

/// `f` on each pair of `T` lanes.
#[inline(always)]
fn zip<T: Lane, V: Vector>(x: V, y: V, f: impl Fn(T, T) -> T) -> V {
    let (a, b) = (x.to_bytes(), y.to_bytes());
    let mut r = [0; 16];
    for i in 0..V::BYTES / T::SIZE {
        f(T::at(&a, i), T::at(&b, i)).put(&mut r, i);
    }
    V::from_bytes(r)
}

/// `f` on each `T` lane.
#[inline(always)]
fn map<T: Lane, V: Vector>(x: V, f: impl Fn(T) -> T) -> V {
    zip(x, x, |a, _| f(a))
}

/// The `T` lanes of x's and y's low (or high) halves, interleaved: the unpacks.
#[inline(always)]
fn interleave<T: Lane, V: Vector>(x: V, y: V, high: bool) -> V {
    let (a, b) = (x.to_bytes(), y.to_bytes());
    let n = V::BYTES / T::SIZE;
    let base = if high { n / 2 } else { 0 };
    let mut r = [0; 16];
    for i in 0..n / 2 {
        T::at(&a, base + i).put(&mut r, 2 * i);
        T::at(&b, base + i).put(&mut r, 2 * i + 1);
    }
    V::from_bytes(r)
}

/// x's then y's `S` lanes narrowed to `D` lanes by `f`: the saturating packs.
#[inline(always)]
fn pack<S: Lane, D: Lane, V: Vector>(x: V, y: V, f: impl Fn(S) -> D) -> V {
    let (a, b) = (x.to_bytes(), y.to_bytes());
    let n = V::BYTES / S::SIZE;
    let mut r = [0; 16];
    for i in 0..n {
        f(S::at(&a, i)).put(&mut r, i);
        f(S::at(&b, i)).put(&mut r, n + i);
    }
    V::from_bytes(r)
}

/// `simd!(name(x, y; a, b) sse: expr, wasm: expr, scalar: expr)` defines
/// `pub fn name<V: Vector>(x: V, y: V) -> V` and `name::scalar`; the SIMD expressions see `a`,
/// `b` (x and y as vectors). With `shift`, y is a u64 count instead (x86 semantics: an
/// over-wide count clears the lanes, or fills them with the sign for arithmetic shifts; SSE
/// matches, wasm takes the count modulo the width) and `b` is the count as a vector.
macro_rules! simd {
    ($name:ident($x:ident, $y:ident; $a:ident, $b:ident) sse: $sse:expr, wasm: $wasm:expr, scalar: $scalar:expr) => {
        #[inline]
        #[allow(unused_variables, unreachable_code)]
        pub fn $name<V: Vector>($x: V, $y: V) -> V {
            #[cfg(target_arch = "x86_64")]
            return unsafe {
                let ($a, $b) = ($x.v(), $y.v());
                V::u($sse)
            };
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            return {
                let ($a, $b) = ($x.v(), $y.v());
                V::u($wasm)
            };
            $name::scalar($x, $y)
        }
        pub mod $name {
            #[allow(unused_imports)]
            use super::*;
            #[inline]
            pub fn scalar<V: Vector>(x: V, y: V) -> V {
                ($scalar)(x, y)
            }
        }
    };
    ($name:ident($x:ident, shift $y:ident; $a:ident, $b:ident) sse: $sse:expr, wasm: $wasm:expr, scalar: $scalar:expr) => {
        #[inline]
        #[allow(unused_variables, unreachable_code)]
        pub fn $name<V: Vector>($x: V, $y: u64) -> V {
            #[cfg(target_arch = "x86_64")]
            return unsafe {
                let ($a, $b) = ($x.v(), _mm_cvtsi64_si128($y as i64));
                V::u($sse)
            };
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            return {
                let $a = $x.v();
                V::u($wasm)
            };
            $name::scalar($x, $y)
        }
        pub mod $name {
            #[allow(unused_imports)]
            use super::*;
            #[inline]
            pub fn scalar<V: Vector>(x: V, n: u64) -> V {
                ($scalar)(x, n)
            }
        }
    };
}

// ---- Bitwise.

simd!(pxor(x, y; a, b) sse: _mm_xor_si128(a, b), wasm: v128_xor(a, b),
    scalar: |x, y| zip(x, y, |a: u64, b| a ^ b));
simd!(pand(x, y; a, b) sse: _mm_and_si128(a, b), wasm: v128_and(a, b),
    scalar: |x, y| zip(x, y, |a: u64, b| a & b));
simd!(por(x, y; a, b) sse: _mm_or_si128(a, b), wasm: v128_or(a, b),
    scalar: |x, y| zip(x, y, |a: u64, b| a | b));
// x86's pandn inverts the destination; wasm's andnot(a, b) is a & !b.
simd!(pandn(x, y; a, b) sse: _mm_andnot_si128(a, b), wasm: v128_andnot(b, a),
    scalar: |x, y| zip(x, y, |a: u64, b| !a & b));

// ---- Lane-wise arithmetic.

simd!(paddb(x, y; a, b) sse: _mm_add_epi8(a, b), wasm: i8x16_add(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| a.wrapping_add(b)));
simd!(paddw(x, y; a, b) sse: _mm_add_epi16(a, b), wasm: i16x8_add(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| a.wrapping_add(b)));
simd!(paddd(x, y; a, b) sse: _mm_add_epi32(a, b), wasm: i32x4_add(a, b),
    scalar: |x, y| zip(x, y, |a: u32, b| a.wrapping_add(b)));
simd!(paddq(x, y; a, b) sse: _mm_add_epi64(a, b), wasm: i64x2_add(a, b),
    scalar: |x, y| zip(x, y, |a: u64, b| a.wrapping_add(b)));
simd!(psubb(x, y; a, b) sse: _mm_sub_epi8(a, b), wasm: i8x16_sub(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| a.wrapping_sub(b)));
simd!(psubw(x, y; a, b) sse: _mm_sub_epi16(a, b), wasm: i16x8_sub(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| a.wrapping_sub(b)));
simd!(psubd(x, y; a, b) sse: _mm_sub_epi32(a, b), wasm: i32x4_sub(a, b),
    scalar: |x, y| zip(x, y, |a: u32, b| a.wrapping_sub(b)));
simd!(psubq(x, y; a, b) sse: _mm_sub_epi64(a, b), wasm: i64x2_sub(a, b),
    scalar: |x, y| zip(x, y, |a: u64, b| a.wrapping_sub(b)));
simd!(paddsb(x, y; a, b) sse: _mm_adds_epi8(a, b), wasm: i8x16_add_sat(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| (a as i8).saturating_add(b as i8) as u8));
simd!(paddsw(x, y; a, b) sse: _mm_adds_epi16(a, b), wasm: i16x8_add_sat(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| (a as i16).saturating_add(b as i16) as u16));
simd!(psubsb(x, y; a, b) sse: _mm_subs_epi8(a, b), wasm: i8x16_sub_sat(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| (a as i8).saturating_sub(b as i8) as u8));
simd!(psubsw(x, y; a, b) sse: _mm_subs_epi16(a, b), wasm: i16x8_sub_sat(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| (a as i16).saturating_sub(b as i16) as u16));
simd!(paddusb(x, y; a, b) sse: _mm_adds_epu8(a, b), wasm: u8x16_add_sat(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| a.saturating_add(b)));
simd!(paddusw(x, y; a, b) sse: _mm_adds_epu16(a, b), wasm: u16x8_add_sat(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| a.saturating_add(b)));
simd!(psubusb(x, y; a, b) sse: _mm_subs_epu8(a, b), wasm: u8x16_sub_sat(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| a.saturating_sub(b)));
simd!(psubusw(x, y; a, b) sse: _mm_subs_epu16(a, b), wasm: u16x8_sub_sat(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| a.saturating_sub(b)));
simd!(pmullw(x, y; a, b) sse: _mm_mullo_epi16(a, b), wasm: i16x8_mul(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| a.wrapping_mul(b)));
// 16x16 multiplies keeping the high 16 bits of each 32-bit product. An MMX register's four
// words need only the low extmul (main's form).
simd!(pmulhw(x, y; a, b) sse: _mm_mulhi_epi16(a, b),
    wasm: if V::BYTES == 16 {
        i16x8_narrow_i32x4(i32x4_shr(i32x4_extmul_low_i16x8(a, b), 16),
            i32x4_shr(i32x4_extmul_high_i16x8(a, b), 16))
    } else {
        let p = i32x4_shr(i32x4_extmul_low_i16x8(a, b), 16);
        i16x8_narrow_i32x4(p, p)
    },
    scalar: |x, y| zip(x, y, |a: u16, b| (((a as i16 as i32) * (b as i16 as i32)) >> 16) as u16));
simd!(pmulhuw(x, y; a, b) sse: _mm_mulhi_epu16(a, b),
    wasm: i16x8_shuffle::<1, 3, 5, 7, 9, 11, 13, 15>(u32x4_extmul_low_u16x8(a, b),
        u32x4_extmul_high_u16x8(a, b)),
    scalar: |x, y| zip(x, y, |a: u16, b| ((a as u32 * b as u32) >> 16) as u16));
// Multiply signed words and add adjacent pairs into dwords.
simd!(pmaddwd(x, y; a, b) sse: _mm_madd_epi16(a, b), wasm: i32x4_dot_i16x8(a, b),
scalar: |x: V, y: V| {
    let (a, b) = (x.to_bytes(), y.to_bytes());
    let p = |i: usize| (u16::at(&a, i) as i16 as i32).wrapping_mul(u16::at(&b, i) as i16 as i32);
    let mut r = [0; 16];
    for i in 0..V::BYTES / 4 {
        (p(2 * i).wrapping_add(p(2 * i + 1)) as u32).put(&mut r, i);
    }
    V::from_bytes(r)
});
// Unsigned multiply of the even dwords into qwords.
simd!(pmuludq(x, y; a, b) sse: _mm_mul_epu32(a, b),
    wasm: u64x2_extmul_low_u32x4(i32x4_shuffle::<0, 2, 0, 2>(a, a), i32x4_shuffle::<0, 2, 0, 2>(b, b)),
    scalar: |x, y| zip(x, y, |a: u64, b| (a as u32 as u64) * (b as u32 as u64)));
simd!(pminub(x, y; a, b) sse: _mm_min_epu8(a, b), wasm: u8x16_min(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| a.min(b)));
simd!(pmaxub(x, y; a, b) sse: _mm_max_epu8(a, b), wasm: u8x16_max(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| a.max(b)));
simd!(pminsw(x, y; a, b) sse: _mm_min_epi16(a, b), wasm: i16x8_min(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| (a as i16).min(b as i16) as u16));
simd!(pmaxsw(x, y; a, b) sse: _mm_max_epi16(a, b), wasm: i16x8_max(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| (a as i16).max(b as i16) as u16));
simd!(pavgb(x, y; a, b) sse: _mm_avg_epu8(a, b), wasm: u8x16_avgr(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| ((a as u16 + b as u16 + 1) >> 1) as u8));
simd!(pavgw(x, y; a, b) sse: _mm_avg_epu16(a, b), wasm: u16x8_avgr(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| ((a as u32 + b as u32 + 1) >> 1) as u16));

// ---- Compares: all-ones lanes where true.

simd!(pcmpeqb(x, y; a, b) sse: _mm_cmpeq_epi8(a, b), wasm: i8x16_eq(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| if a == b { !0 } else { 0 }));
simd!(pcmpeqw(x, y; a, b) sse: _mm_cmpeq_epi16(a, b), wasm: i16x8_eq(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| if a == b { !0 } else { 0 }));
simd!(pcmpeqd(x, y; a, b) sse: _mm_cmpeq_epi32(a, b), wasm: i32x4_eq(a, b),
    scalar: |x, y| zip(x, y, |a: u32, b| if a == b { !0 } else { 0 }));
simd!(pcmpgtb(x, y; a, b) sse: _mm_cmpgt_epi8(a, b), wasm: i8x16_gt(a, b),
    scalar: |x, y| zip(x, y, |a: u8, b| if (a as i8) > (b as i8) { !0 } else { 0 }));
simd!(pcmpgtw(x, y; a, b) sse: _mm_cmpgt_epi16(a, b), wasm: i16x8_gt(a, b),
    scalar: |x, y| zip(x, y, |a: u16, b| if (a as i16) > (b as i16) { !0 } else { 0 }));
simd!(pcmpgtd(x, y; a, b) sse: _mm_cmpgt_epi32(a, b), wasm: i32x4_gt(a, b),
    scalar: |x, y| zip(x, y, |a: u32, b| if (a as i32) > (b as i32) { !0 } else { 0 }));

// ---- Packs (x's lanes, then y's). An MMX pair is first put in one vector.

simd!(packsswb(x, y; a, b)
    sse: if V::BYTES == 16 { _mm_packs_epi16(a, b) } else { let c = _mm_unpacklo_epi64(a, b); _mm_packs_epi16(c, c) },
    wasm: if V::BYTES == 16 { i8x16_narrow_i16x8(a, b) } else { let c = i64x2_shuffle::<0, 2>(a, b); i8x16_narrow_i16x8(c, c) },
    scalar: |x, y| pack(x, y, |v: u16| (v as i16).clamp(-128, 127) as u8));
simd!(packuswb(x, y; a, b)
    sse: if V::BYTES == 16 { _mm_packus_epi16(a, b) } else { let c = _mm_unpacklo_epi64(a, b); _mm_packus_epi16(c, c) },
    wasm: if V::BYTES == 16 { u8x16_narrow_i16x8(a, b) } else { let c = i64x2_shuffle::<0, 2>(a, b); u8x16_narrow_i16x8(c, c) },
    scalar: |x, y| pack(x, y, |v: u16| (v as i16).clamp(0, 0xff) as u8));
simd!(packssdw(x, y; a, b)
    sse: if V::BYTES == 16 { _mm_packs_epi32(a, b) } else { let c = _mm_unpacklo_epi64(a, b); _mm_packs_epi32(c, c) },
    wasm: if V::BYTES == 16 { i16x8_narrow_i32x4(a, b) } else { let c = i64x2_shuffle::<0, 2>(a, b); i16x8_narrow_i32x4(c, c) },
    scalar: |x, y| pack(x, y, |v: u32| (v as i32).clamp(-32768, 32767) as u16));

// ---- Unpacks: the low halves' lanes interleaved (the MMX memory forms read only 32 bits,
// which codegen zero-extends), or the high halves' (for MMX the upper 32 bits; the wasm
// shuffles are main's, so V8 lowers them the same way).

simd!(punpcklbw(x, y; a, b) sse: _mm_unpacklo_epi8(a, b),
    wasm: i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(a, b),
    scalar: |x, y| interleave::<u8, _>(x, y, false));
simd!(punpcklwd(x, y; a, b) sse: _mm_unpacklo_epi16(a, b),
    wasm: i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(a, b),
    scalar: |x, y| interleave::<u16, _>(x, y, false));
simd!(punpckldq(x, y; a, b) sse: _mm_unpacklo_epi32(a, b),
    wasm: i32x4_shuffle::<0, 4, 1, 5>(a, b),
    scalar: |x, y| interleave::<u32, _>(x, y, false));
#[inline]
pub fn punpcklqdq(x: u128, y: u128) -> u128 {
    x as u64 as u128 | (y as u64 as u128) << 64
}

simd!(punpckhbw(x, y; a, b)
    sse: if V::BYTES == 16 { _mm_unpackhi_epi8(a, b) } else { _mm_unpacklo_epi8(_mm_srli_si128::<4>(a), _mm_srli_si128::<4>(b)) },
    wasm: if V::BYTES == 16 { i8x16_shuffle::<8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31>(a, b) }
        else { i8x16_shuffle::<4, 20, 5, 21, 6, 22, 7, 23, 4, 20, 5, 21, 6, 22, 7, 23>(a, b) },
    scalar: |x, y| interleave::<u8, _>(x, y, true));
simd!(punpckhwd(x, y; a, b)
    sse: if V::BYTES == 16 { _mm_unpackhi_epi16(a, b) } else { _mm_unpacklo_epi16(_mm_srli_si128::<4>(a), _mm_srli_si128::<4>(b)) },
    wasm: if V::BYTES == 16 { i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(a, b) }
        else { i16x8_shuffle::<2, 10, 3, 11, 2, 10, 3, 11>(a, b) },
    scalar: |x, y| interleave::<u16, _>(x, y, true));
simd!(punpckhdq(x, y; a, b)
    sse: if V::BYTES == 16 { _mm_unpackhi_epi32(a, b) } else { _mm_unpacklo_epi32(_mm_srli_si128::<4>(a), _mm_srli_si128::<4>(b)) },
    wasm: if V::BYTES == 16 { i32x4_shuffle::<2, 6, 3, 7>(a, b) } else { i32x4_shuffle::<1, 5, 1, 5>(a, b) },
    scalar: |x, y| interleave::<u32, _>(x, y, true));
#[inline]
pub fn punpckhqdq(x: u128, y: u128) -> u128 {
    x >> 64 | (y >> 64) << 64
}

// ---- Shifts by a count.

simd!(psllw(x, shift n; a, b) sse: _mm_sll_epi16(a, b),
    wasm: if n > 15 { u64x2_splat(0) } else { i16x8_shl(a, n as u32) },
    scalar: |x, n: u64| if n > 15 { map(x, |_: u16| 0) } else { map(x, |a: u16| a << n) });
simd!(psrlw(x, shift n; a, b) sse: _mm_srl_epi16(a, b),
    wasm: if n > 15 { u64x2_splat(0) } else { u16x8_shr(a, n as u32) },
    scalar: |x, n: u64| if n > 15 { map(x, |_: u16| 0) } else { map(x, |a: u16| a >> n) });
simd!(psraw(x, shift n; a, b) sse: _mm_sra_epi16(a, b), wasm: i16x8_shr(a, n.min(15) as u32),
    scalar: |x, n: u64| map(x, |a: u16| ((a as i16) >> n.min(15)) as u16));
simd!(pslld(x, shift n; a, b) sse: _mm_sll_epi32(a, b),
    wasm: if n > 31 { u64x2_splat(0) } else { i32x4_shl(a, n as u32) },
    scalar: |x, n: u64| if n > 31 { map(x, |_: u32| 0) } else { map(x, |a: u32| a << n) });
simd!(psrld(x, shift n; a, b) sse: _mm_srl_epi32(a, b),
    wasm: if n > 31 { u64x2_splat(0) } else { u32x4_shr(a, n as u32) },
    scalar: |x, n: u64| if n > 31 { map(x, |_: u32| 0) } else { map(x, |a: u32| a >> n) });
simd!(psrad(x, shift n; a, b) sse: _mm_sra_epi32(a, b), wasm: i32x4_shr(a, n.min(31) as u32),
    scalar: |x, n: u64| map(x, |a: u32| ((a as i32) >> n.min(31)) as u32));
simd!(psllq(x, shift n; a, b) sse: _mm_sll_epi64(a, b),
    wasm: if n > 63 { u64x2_splat(0) } else { i64x2_shl(a, n as u32) },
    scalar: |x, n: u64| if n > 63 { map(x, |_: u64| 0) } else { map(x, |a: u64| a << n) });
simd!(psrlq(x, shift n; a, b) sse: _mm_srl_epi64(a, b),
    wasm: if n > 63 { u64x2_splat(0) } else { u64x2_shr(a, n as u32) },
    scalar: |x, n: u64| if n > 63 { map(x, |_: u64| 0) } else { map(x, |a: u64| a >> n) });

/// psrldq/pslldq: the whole register shifted by `n` bytes.
#[inline]
pub fn psrldq(x: u128, n: u8) -> u128 {
    if n > 15 { 0 } else { x >> (n as u32 * 8) }
}
#[inline]
pub fn pslldq(x: u128, n: u8) -> u128 {
    if n > 15 { 0 } else { x << (n as u32 * 8) }
}

// ---- Shuffles and lane access.

/// pshufd: dword i of the result is dword `imm >> 2i & 3` of x.
#[inline]
pub fn pshufd(x: u128, imm: u8) -> u128 {
    let d = |i: u32| (x >> ((imm as u32 >> (2 * i) & 3) * 32)) as u32 as u128;
    d(0) | d(1) << 32 | d(2) << 64 | d(3) << 96
}
/// pshuflw/pshufhw: pshufw on the low or high four words, the other half kept.
#[inline]
pub fn pshuflw(x: u128, imm: u8) -> u128 {
    x & !0xffff_ffff_ffff_ffff | shuffle_words(x as u64, imm) as u128
}
#[inline]
pub fn pshufhw(x: u128, imm: u8) -> u128 {
    x as u64 as u128 | (shuffle_words((x >> 64) as u64, imm) as u128) << 64
}
/// pshufw (MMX): word i of the result is word `imm >> 2i & 3` of x.
#[inline]
pub fn pshufw(x: M64, imm: u8) -> M64 {
    m64(shuffle_words(m64_to_u64(x), imm))
}
#[inline]
fn shuffle_words(x: u64, imm: u8) -> u64 {
    let w = |i: u32| (x >> ((imm as u32 >> (2 * i) & 3) * 16)) as u16 as u64;
    w(0) | w(1) << 16 | w(2) << 32 | w(3) << 48
}
/// pinsrw: word `i` (modulo the lane count) of x replaced by the low word of v.
#[inline]
pub fn pinsrw<V: Vector>(x: V, v: u32, i: u8) -> V {
    let mut b = x.to_bytes();
    (v as u16).put(&mut b, i as usize % (V::BYTES / 2));
    V::from_bytes(b)
}
/// pextrw: word `i` (modulo the lane count), zero-extended.
#[inline]
pub fn pextrw<V: Vector>(x: V, i: u8) -> u32 {
    u16::at(&x.to_bytes(), i as usize % (V::BYTES / 2)) as u32
}
/// pmovmskb: the top bit of each byte. One instruction either way (SSE2 pmovmskb, simd128
/// i8x16.bitmask); the byte loop was left out of line in wasm builds.
#[inline(always)]
#[allow(unreachable_code)]
pub fn pmovmskb<V: Vector>(x: V) -> u32 {
    let mask = (1u32 << V::BYTES) - 1;
    #[cfg(target_arch = "x86_64")]
    return unsafe { _mm_movemask_epi8(x.v()) as u32 } & mask;
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    return i8x16_bitmask(x.v()) as u32 & mask;
    pmovmskb::scalar(x)
}
pub mod pmovmskb {
    use super::*;
    pub fn scalar<V: Vector>(x: V) -> u32 {
        let b = x.to_bytes();
        (0..V::BYTES).fold(0, |m, i| m | ((b[i] >> 7) as u32) << i)
    }
}
/// psadbw in simd128: |a - b| per byte from two saturating subtractions, pairwise widening adds
/// to 32-bit sums, then the two halves of each 64-bit lane added.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline(always)]
fn sad_u8x16(a: v128, b: v128) -> v128 {
    let d = v128_or(u8x16_sub_sat(a, b), u8x16_sub_sat(b, a));
    let s = u32x4_extadd_pairwise_u16x8(u16x8_extadd_pairwise_u8x16(d));
    i64x2_add(v128_and(s, u64x2_splat(0xffff_ffff)), u64x2_shr(s, 32))
}
fn sad_scalar<V: Vector>(x: V, y: V) -> V {
    let (a, b) = (x.to_bytes(), y.to_bytes());
    let mut r = [0; 16];
    for g in 0..V::BYTES / 8 {
        let s: u64 = (0..8)
            .map(|i| a[8 * g + i].abs_diff(b[8 * g + i]) as u64)
            .sum();
        s.put(&mut r, g);
    }
    V::from_bytes(r)
}
// psadbw: per 8-byte group, the sum of absolute byte differences in its low word.
simd!(psadbw(x, y; a, b) sse: _mm_sad_epu8(a, b), wasm: sad_u8x16(a, b), scalar: sad_scalar);

#[cfg(test)]
mod simd_tests {
    use super::*;

    fn values() -> Vec<u64> {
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
        vals
    }

    type Ops<T> = [(&'static str, fn(T, T) -> T, fn(T, T) -> T, bool)];

    macro_rules! ops {
        ($t:ty; $($name:ident),*) => {{
            let ops: &Ops<$t> = &[$((stringify!($name), $name, $name::scalar, true)),*];
            ops
        }};
    }
    macro_rules! shifts {
        ($t:ty; $($name:ident),*) => {{
            let ops: &[(&'static str, fn($t, u64) -> $t, fn($t, u64) -> $t)] =
                &[$((stringify!($name), $name, $name::scalar)),*];
            ops
        }};
    }

    /// Every SIMD op against its scalar reference, as MMX (u64) and as XMM (u128), on edge
    /// values and pseudo-random lanes. The lane-wise XMM ops must also equal the MMX op on
    /// each half.
    #[test]
    fn simd_matches_scalar() {
        let vals = values();
        let lanewise64 = ops!(u64; pxor, pand, por, pandn, paddb, paddw, paddd, paddq, psubb, psubw, psubd, psubq,
            paddsb, paddsw, psubsb, psubsw, paddusb, paddusw, psubusb, psubusw, pmullw, pmulhw,
            pmulhuw, pmaddwd, pmuludq, pminub, pmaxub, pminsw, pmaxsw, pavgb, pavgw, pcmpeqb,
            pcmpeqw, pcmpeqd, pcmpgtb, pcmpgtw, pcmpgtd);
        let lanewise128 = ops!(u128; pxor, pand, por, pandn, paddb, paddw, paddd, paddq, psubb, psubw, psubd, psubq,
            paddsb, paddsw, psubsb, psubsw, paddusb, paddusw, psubusb, psubusw, pmullw, pmulhw,
            pmulhuw, pmaddwd, pmuludq, pminub, pmaxub, pminsw, pmaxsw, pavgb, pavgw, pcmpeqb,
            pcmpeqw, pcmpeqd, pcmpgtb, pcmpgtw, pcmpgtd);
        let other64 = ops!(u64; packsswb, packuswb, packssdw, punpcklbw, punpcklwd,
            punpckldq, punpckhbw, punpckhwd, punpckhdq, psadbw);
        let other128 = ops!(u128; packsswb, packuswb, packssdw, punpcklbw, punpcklwd,
            punpckldq, punpckhbw, punpckhwd, punpckhdq, psadbw);
        for (i, &x) in vals.iter().enumerate() {
            let y = vals[(i * 7 + 3) % vals.len()];
            let (z, w) = (
                vals[(i * 13 + 5) % vals.len()],
                vals[(i * 3 + 1) % vals.len()],
            );
            let (x2, y2) = (x as u128 | (z as u128) << 64, y as u128 | (w as u128) << 64);
            assert_eq!(pmovmskb(x), pmovmskb::scalar(x), "pmovmskb({x:#x})");
            assert_eq!(pmovmskb(x2), pmovmskb::scalar(x2), "pmovmskb({x2:#x})");
            for (k, (name, f, g, _)) in lanewise64.iter().chain(other64).enumerate() {
                assert_eq!(f(x, y), g(x, y), "{name}({x:#x}, {y:#x})");
                assert_eq!(f(x, x), g(x, x), "{name}({x:#x}, {x:#x})");
                let (_, f2, g2, _) = lanewise128.iter().chain(other128).nth(k).unwrap();
                assert_eq!(f2(x2, y2), g2(x2, y2), "{name}({x2:#x}, {y2:#x})");
                if k < lanewise64.len() {
                    assert_eq!(
                        f2(x2, y2),
                        f(x, y) as u128 | (f(z, w) as u128) << 64,
                        "{name}"
                    );
                }
            }
        }
        let counts = [0u64, 1, 4, 15, 16, 31, 32, 63, 64, 1000];
        let s64 = shifts!(u64; psllw, psrlw, psraw, pslld, psrld, psrad, psllq, psrlq);
        let s128 = shifts!(u128; psllw, psrlw, psraw, pslld, psrld, psrad, psllq, psrlq);
        for (i, &x) in vals.iter().enumerate() {
            let z = vals[(i * 13 + 5) % vals.len()];
            let x2 = x as u128 | (z as u128) << 64;
            for (k, (name, f, g)) in s64.iter().enumerate() {
                let (_, f2, g2) = s128[k];
                for &n in &counts {
                    assert_eq!(f(x, n), g(x, n), "{name}({x:#x}, {n})");
                    assert_eq!(f2(x2, n), g2(x2, n), "{name}({x2:#x}, {n})");
                    assert_eq!(
                        f2(x2, n),
                        f(x, n) as u128 | (f(z, n) as u128) << 64,
                        "{name}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;
    #[test]
    fn mmx_lanes() {
        assert_eq!(
            paddw(0xffff_0001_7fff_0002u64, 0x0001_0001_0001_0003),
            0x0000_0002_8000_0005
        );
        assert_eq!(
            psubsw(0x8000_0000_0000_7fffu64, 0x0001_0000_0000_ffff),
            0x8000_0000_0000_7fff
        );
        assert_eq!(
            pmaddwd(0x0002_0003_0004_0005u64, 0x0010_0010_0001_0001),
            0x50_0000_0009
        );
        assert_eq!(packssdw(0x0001_0000_ffff_8000u64, 0), 0x7fff_8000);
        assert_eq!(
            punpcklwd(0x2222_1111u64, 0x4444_3333),
            0x4444_2222_3333_1111
        );
        assert_eq!(
            punpckhdq(0x1111_2222_3333_4444u64, 0x5555_6666_7777_8888),
            0x5555_6666_1111_2222
        );
        assert_eq!(psrad(0x8000_0000_0000_0010u64, 4), 0xf800_0000_0000_0001);
        assert_eq!(
            pcmpgtw(0x0001_ffff_0000_0005u64, 0x0000_0000_0000_0005),
            0xffff_0000_0000_0000
        );
    }

    #[test]
    fn xmm_lanes() {
        let x = 0x0f0e_0d0c_0b0a_0908_0706_0504_0302_0100u128;
        let y = 0x1f1e_1d1c_1b1a_1918_1716_1514_1312_1110u128;
        assert_eq!(punpcklbw(x, y), 0x1707_1606_1505_1404_1303_1202_1101_1000);
        assert_eq!(punpckhwd(x, y), 0x1f1e_0f0e_1d1c_0d0c_1b1a_0b0a_1918_0908);
        assert_eq!(punpcklqdq(x, y), 0x1716_1514_1312_1110_0706_0504_0302_0100);
        assert_eq!(punpckhqdq(x, y), 0x1f1e_1d1c_1b1a_1918_0f0e_0d0c_0b0a_0908);
        assert_eq!(pshufd(x, 0x1b), 0x0302_0100_0706_0504_0b0a_0908_0f0e_0d0c);
        assert_eq!(psrldq(x, 4), 0x0f0e_0d0c_0b0a_0908_0706_0504);
        assert_eq!(
            packuswb(0x0100_00ff_0080_7fff_8000_0001_0002_0003u128, 0),
            0xff_ff80_ff00_0102_03
        );
        assert_eq!(pmovmskb(0x80u128 << 120 | 0xff), 0x8001);
        assert_eq!(pextrw(x, 9), 0x0302);
        assert_eq!(pinsrw(0u128, 0xabcd, 7), 0xabcd << 112);
        assert_eq!(
            pmuludq(0x2_0000_0003u128 | 5 << 64, 7 | 11 << 64),
            21 | 55 << 64
        );
    }
}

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

    /// Every MMX op on `M64` registers against its scalar reference, on edge values and
    /// pseudo-random lanes, the registers' upper halves holding junk where they have one (wasm);
    /// returns the first mismatch. Public so a wasm build can run it too (the vector versions
    /// there differ from the native ones).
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
    fn m64_matches_scalar() {
        if let Some(e) = check_all() {
            panic!("{e}");
        }
    }
}
