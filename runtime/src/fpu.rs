//! FPU registers.

use bitflags::bitflags;

use crate::MMX;

bitflags! {
    pub struct Status: u16 {
        const C3 = 1 << 14;
        const C2 = 1 << 10;
        const C1 = 1 << 9;
        const C0 = 1 << 8;
    }
}

#[derive(Clone, Copy)]
pub struct FPU {
    /// FPU ST0 through ST7 registers.
    pub st: [f64; 8],
    /// Index of top of FPU stack; 8 when stack empty.
    pub st_top: usize,
    /// The status word's condition codes (C0-C3), as the last fcom/ftst/fxam set them.
    pub cc: u16,
    /// Control word, as managed by fldcw/fnstcw. We only round-trip the value;
    /// precision/rounding control bits are not honored.
    pub control: u16,
}

impl Default for FPU {
    #[inline]
    fn default() -> Self {
        Self {
            st: [0.; 8],
            st_top: 8,
            cc: Status::C3.bits(),
            control: 0x037f,
        }
    }
}

impl FPU {
    #[inline]
    fn exception(_msg: &str) {
        // TODO: modify state bits etc.
        // At least ignoring these may allow programs to make some progress.
        // See note in https://github.com/joncampbell123/dosbox-x/issues/94 ,
        // "I've seen DOSBox SVN bail out on perfectly good demoscene programs because
        // of [not allowing underflow]."
        // Don't log because anatyda underflows thousands of times, eek.
        // log::warn!("{}", msg);
    }

    /// Get st(0), the current top of the FPU stack.
    #[inline]
    pub fn st0(&mut self) -> &mut f64 {
        &mut self.st[self.st_top]
    }

    #[inline]
    pub fn push(&mut self, val: f64) {
        if self.st_top == 0 {
            Self::exception("fpu stack overflow");
            return;
        }
        self.st_top -= 1;
        self.st[self.st_top] = val;
    }

    #[inline]
    pub fn pop(&mut self) {
        if self.st_top == 8 {
            Self::exception("fpu stack underflow");
            return;
        }
        self.st_top += 1;
    }

    /// Index in self.st for a given ST0, ST1 etc reg.
    #[inline]
    fn st_offset(&self, ofs: usize) -> usize {
        let new = self.st_top + ofs;
        if new >= 8 {
            Self::exception("fpu stack underflow");
            return 7;
        }
        new
    }

    #[inline]
    pub fn swap(&mut self, o1: usize, o2: usize) {
        let o1 = self.st_offset(o1);
        let o2 = self.st_offset(o2);
        self.st.swap(o1, o2);
    }

    #[inline]
    pub fn get(&self, ofs: usize) -> f64 {
        self.st[self.st_offset(ofs)]
    }

    #[inline]
    pub fn set(&mut self, ofs: usize, val: f64) {
        self.st[self.st_offset(ofs)] = val;
    }

    #[inline]
    pub fn status(&self) -> u16 {
        // Our status register impl doesn't include st_top so include it here.
        self.cc | (self.st_top as u16 & 0b111) << 11
    }

    /// The condition codes after fxam of `v`: its class, and its sign in C1. (Empty
    /// registers aren't tracked, so they report their stale value's class.)
    pub fn examine(v: f64) -> u16 {
        use std::num::FpCategory::*;
        let class = match v.classify() {
            Nan => Status::C0,
            Infinite => Status::C2 | Status::C0,
            Zero => Status::C3,
            Subnormal => Status::C3 | Status::C2,
            Normal => Status::C2,
        };
        let sign = if v.is_sign_negative() {
            Status::C1
        } else {
            Status::empty()
        };
        (class | sign).bits()
    }

    /// fprem (`nearest` false: quotient truncated) or fprem1 (rounded to nearest even): the
    /// remainder of a / b, and the condition codes. The reduction is always complete here
    /// (C2 clear, so a `fprem; fnstsw; sahf; jp` loop ends), and C0, C3, C1 hold the low three
    /// bits of the quotient, which trig routines use to find the octant.
    pub fn remainder(a: f64, b: f64, nearest: bool) -> (f64, u16) {
        let mut r = a % b;
        if !r.is_finite() {
            return (r, 0);
        }
        let mut q = ((a - r) / b).round().abs() as u64;
        let half = r.abs() * 2.0;
        if nearest && (half > b.abs() || (half == b.abs() && q & 1 == 1)) {
            r -= b.abs().copysign(r);
            q += 1;
        }
        // Intel: C0 = Q2, C3 = Q1, C1 = Q0.
        let mut cc = Status::empty();
        cc.set(Status::C0, q & 4 != 0);
        cc.set(Status::C3, q & 2 != 0);
        cc.set(Status::C1, q & 1 != 0);
        (r, cc.bits())
    }

    /// The condition codes after a compare with result `cmp` (None: unordered).
    #[inline]
    pub fn compared(cmp: Option<std::cmp::Ordering>) -> u16 {
        let status = match cmp {
            Some(std::cmp::Ordering::Less) => Status::C0,
            Some(std::cmp::Ordering::Equal) => Status::C3,
            Some(std::cmp::Ordering::Greater) => Status::empty(),
            // Unordered sets all three. After fnstsw/sahf, C2 lands in PF,
            // which is what the jp following a float compare tests for.
            None => Status::C0 | Status::C2 | Status::C3,
        };
        status.bits()
    }

    /// Round to an integer per the control word's rounding-control field.
    #[inline]
    pub fn round(&self, val: f64) -> f64 {
        match (self.control >> 10) & 3 {
            0 => val.round_ties_even(),
            1 => val.floor(),
            2 => val.ceil(),
            _ => val.trunc(),
        }
    }

    /// Whether the control word rounds to nearest, as it does unless a program changes it.
    #[inline(always)]
    fn rounds_to_nearest(&self) -> bool {
        self.control & 0xc00 == 0
    }

    /// fist/fistp to a 32-bit integer: the rounded value, or the "integer indefinite"
    /// 0x80000000 when it's out of range or NaN (where a Rust `as` would saturate).
    #[inline]
    pub fn to_i32(&self, val: f64) -> i32 {
        if self.rounds_to_nearest() {
            return nearest_i32(val);
        }
        let r = self.round(val);
        if r >= -2147483648.0 && r < 2147483648.0 {
            r as i32
        } else {
            i32::MIN
        }
    }

    #[inline]
    pub fn to_i16(&self, val: f64) -> i16 {
        if self.rounds_to_nearest() {
            let i = nearest_i32(val);
            return if i as i16 as i32 == i {
                i as i16
            } else {
                i16::MIN
            };
        }
        let r = self.round(val);
        if r >= -32768.0 && r < 32768.0 {
            r as i16
        } else {
            i16::MIN
        }
    }

    #[inline]
    pub fn to_i64(&self, val: f64) -> i64 {
        if self.rounds_to_nearest() {
            return nearest_i64(val);
        }
        let r = self.round(val);
        if r >= -9.223372036854776e18 && r < 9.223372036854776e18 {
            r as i64
        } else {
            i64::MIN
        }
    }
}

// fist's default case, rounding to nearest (ties to even), without the jump on the rounding
// mode. On x86-64 that is exactly cvtsd2si: SSE rounds to nearest (Rust never changes MXCSR),
// and an out-of-range or NaN input gives the same "integer indefinite" (the type's minimum).
// Elsewhere (wasm: f64.nearest), round and check the range.

#[inline(always)]
fn nearest_i32(val: f64) -> i32 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_cvtsd_si32, _mm_set_sd};
        // SAFETY: SSE2 is part of x86-64.
        unsafe { _mm_cvtsd_si32(_mm_set_sd(val)) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let r = val.round_ties_even();
        if r >= -2147483648.0 && r < 2147483648.0 {
            r as i32
        } else {
            i32::MIN
        }
    }
}

#[inline(always)]
fn nearest_i64(val: f64) -> i64 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_cvtsd_si64, _mm_set_sd};
        // SAFETY: SSE2 is part of x86-64.
        unsafe { _mm_cvtsd_si64(_mm_set_sd(val)) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let r = val.round_ties_even();
        if r >= -9.223372036854776e18 && r < 9.223372036854776e18 {
            r as i64
        } else {
            i64::MIN
        }
    }
}

/// Function-mode code with a statically mapped x87 stack reached an access the static analysis
/// said was impossible (tc only maps a function when its stack depth is consistent).
#[cold]
#[inline(never)]
pub fn fpu_stack_underflow() -> f64 {
    log::error!("x87 stack underflow in statically mapped code");
    f64::NAN
}

/// Function-mode code with a statically mapped x87 stack restored a state image (frstor,
/// fldenv, fxrstor) whose stack depth isn't the one tc's plan has there.
#[cold]
#[inline(never)]
pub fn fpu_image_depth() {
    log::error!("x87 state image restored another stack depth in statically mapped code");
}

#[cold]
#[inline(never)]
pub fn fpu_stack_overflow() {
    log::error!("x87 stack overflow in statically mapped code");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Flags;

    fn condition_codes(fpu: &FPU) -> u16 {
        fpu.status() & Status::all().bits()
    }

    #[test]
    fn compare_condition_codes() {
        let mut fpu = FPU::default();
        fpu.cc = FPU::compared(1.0f64.partial_cmp(&2.0));
        assert_eq!(condition_codes(&fpu), Status::C0.bits());
        fpu.cc = FPU::compared(2.0f64.partial_cmp(&2.0));
        assert_eq!(condition_codes(&fpu), Status::C3.bits());
        fpu.cc = FPU::compared(2.0f64.partial_cmp(&1.0));
        assert_eq!(condition_codes(&fpu), 0);
        fpu.cc = FPU::compared(f64::NAN.partial_cmp(&1.0));
        assert_eq!(
            condition_codes(&fpu),
            (Status::C0 | Status::C2 | Status::C3).bits()
        );
    }

    #[test]
    fn remainder_codes() {
        // 7 / 2: quotient 3 (C3 and C1), remainder 1; fprem1 rounds to 4 (C0): -1.
        assert_eq!(
            FPU::remainder(7.0, 2.0, false),
            (1.0, (Status::C3 | Status::C1).bits())
        );
        assert_eq!(FPU::remainder(7.0, 2.0, true), (-1.0, Status::C0.bits()));
        // Quotient 2 (Q1): C3.
        assert_eq!(FPU::remainder(-5.5, 2.0, false), (-1.5, Status::C3.bits()));
        // Never leaves C2 set, which reads as "call me again".
        assert_eq!(FPU::remainder(1e300, 3.0, false).1 & Status::C2.bits(), 0);
    }

    #[test]
    fn examine_classes() {
        let c = |v: f64| FPU::examine(v);
        assert_eq!(c(1.5), Status::C2.bits());
        assert_eq!(c(-1.5), (Status::C2 | Status::C1).bits());
        assert_eq!(c(0.0), Status::C3.bits());
        assert_eq!(c(f64::INFINITY), (Status::C2 | Status::C0).bits());
        assert_eq!(c(f64::NAN), Status::C0.bits());
        assert_eq!(c(f64::MIN_POSITIVE / 2.0), (Status::C3 | Status::C2).bits());
    }

    #[test]
    fn fist_rounds_to_nearest() {
        // The fast path against the general one (rounding mode 0 through FPU::round).
        let fpu = FPU::default();
        let general = |v: f64| {
            let r = v.round_ties_even();
            let i32_ = if r >= -2147483648.0 && r < 2147483648.0 {
                r as i32
            } else {
                i32::MIN
            };
            let i16_ = if r >= -32768.0 && r < 32768.0 {
                r as i16
            } else {
                i16::MIN
            };
            let i64_ = if r >= -9.223372036854776e18 && r < 9.223372036854776e18 {
                r as i64
            } else {
                i64::MIN
            };
            (i32_, i16_, i64_)
        };
        for v in [
            0.0,
            -0.0,
            0.5,
            1.5,
            2.5,
            -0.5,
            -1.5,
            -2.5,
            0.49999999999999994,
            1e-300,
            123.456,
            -123.456,
            32766.5,
            32767.4,
            32767.5,
            -32768.5,
            -32768.6,
            -32769.0,
            2147483647.4,
            2147483647.5,
            2147483648.0,
            -2147483648.5,
            -2147483648.6,
            -2147483649.0,
            4294967296.5,
            9.223372036854775e18,
            9.223372036854776e18,
            -9.223372036854776e18,
            1e300,
            -1e300,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
        ] {
            let got = (fpu.to_i32(v), fpu.to_i16(v), fpu.to_i64(v));
            assert_eq!(got, general(v), "{v}");
        }
        // Random bit patterns, and random values at the scale of each integer type.
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        for i in 0..1_000_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let v = match i % 4 {
                0 => f64::from_bits(x),
                1 => (x as i64 as f64) / 4.0,
                2 => (x as i32 as f64) / 4.0,
                _ => (x as i16 as f64 * 4.0 + (x >> 48) as f64) / 4.0,
            };
            let got = (fpu.to_i32(v), fpu.to_i16(v), fpu.to_i64(v));
            assert_eq!(got, general(v), "{v} ({:#x})", v.to_bits());
        }
    }

    #[test]
    fn unordered_reaches_parity_flag() {
        // fnstsw ax; sahf copies the high byte of the status word into flags.
        let mut fpu = FPU::default();
        fpu.cc = FPU::compared(1.0f64.partial_cmp(&1.0));
        let ah = (fpu.status() >> 8) as u32;
        assert!(!Flags::from_bits_retain(ah).contains(Flags::PF));
        fpu.cc = FPU::compared(f64::NAN.partial_cmp(&1.0));
        let ah = (fpu.status() >> 8) as u32;
        assert!(Flags::from_bits_retain(ah).contains(Flags::PF));
    }
}

// ---------------------------------------------------------------------------------------
// The x87 environment and state images (fnstenv/fldenv, fnsave/frstor, fxsave/fxrstor).
//
// The model's stack is linear (st[st_top..8], st_top 8 when empty), which is the hardware's
// ring with physical register j = st[j] and TOP = st_top & 7 (8 wraps to 0, the empty stack
// after fninit). A register is valid when it is on the stack; its tag (fnsave's full tag word)
// is then its value's class: an f64 is always a valid or zero extended value, or special for
// NaN and infinity. Empty registers in a state image hold the MMX register aliasing them in
// the mantissa (physical register j's is mmj), so MMX state survives a save and restore, with
// a zero sign and exponent (after an MMX write the hardware has all ones there; nothing reads
// them back). The model keeps MMX apart from the x87 values otherwise. FIP/FCS/FOP/FDP/FDS aren't tracked and are stored as 0; exceptions aren't
// modelled, so the status word's exception bits are 0.

/// MMX register j as a u64.
fn mm_get(mmx: &MMX, j: usize) -> u64 {
    crate::m64_to_u64(match j {
        0 => mmx.mm0,
        1 => mmx.mm1,
        2 => mmx.mm2,
        3 => mmx.mm3,
        4 => mmx.mm4,
        5 => mmx.mm5,
        6 => mmx.mm6,
        _ => mmx.mm7,
    })
}

fn mm_set(mmx: &mut MMX, j: usize, v: u64) {
    let r = match j {
        0 => &mut mmx.mm0,
        1 => &mut mmx.mm1,
        2 => &mut mmx.mm2,
        3 => &mut mmx.mm3,
        4 => &mut mmx.mm4,
        5 => &mut mmx.mm5,
        6 => &mut mmx.mm6,
        _ => &mut mmx.mm7,
    };
    *r = crate::m64(v);
}

/// The full tag word's code for an empty register.
const TAG_EMPTY: u16 = 3;

/// An image's 16-bit field at byte `at`.
fn get16(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

impl FPU {
    /// TOP, as the status word reports it.
    #[inline]
    fn top(&self) -> usize {
        self.st_top & 7
    }

    /// Physical register j holds a value.
    #[inline]
    fn valid(&self, j: usize) -> bool {
        j >= self.st_top
    }

    /// The full tag word (fnstenv/fnsave): two bits per physical register, 00 valid, 01 zero,
    /// 10 special (NaN, infinity), 11 empty.
    pub fn tag_word(&self) -> u16 {
        (0..8).fold(0, |tw, j| {
            let tag = if !self.valid(j) {
                TAG_EMPTY
            } else if self.st[j] == 0.0 {
                1
            } else if self.st[j].is_finite() {
                0
            } else {
                2
            };
            tw | tag << (2 * j)
        })
    }

    /// The abridged tag byte (fxsave): bit j set when physical register j is valid.
    pub fn abridged_tags(&self) -> u8 {
        (0..8).fold(0, |t, j| t | (self.valid(j) as u8) << j)
    }

    /// ST(k) as a state image stores it: the value, or for an empty register the MMX register
    /// aliasing it.
    fn image_reg(&self, mmx: &MMX, k: usize) -> [u8; 10] {
        let j = (self.top() + k) & 7;
        if self.valid(j) {
            f64_to_f80(self.st[j])
        } else {
            let mut b = [0; 10];
            b[..8].copy_from_slice(&mm_get(mmx, j).to_le_bytes());
            b
        }
    }

    /// Take TOP and the valid registers from an image: the stack is the run of valid registers
    /// from TOP up (in a consistent image, TOP..8). `regs`: the image's registers in stack order
    /// (frstor, fxrstor), which also give the MMX registers; None keeps the registers' contents
    /// (fldenv).
    fn load_stack(
        &mut self,
        top: usize,
        valid: impl Fn(usize) -> bool,
        regs: Option<(&[[u8; 10]; 8], &mut MMX)>,
    ) {
        let depth = (0..8).take_while(|&k| valid((top + k) & 7)).count();
        let old = self.st;
        self.st_top = 8 - depth;
        for k in 0..depth {
            self.st[self.st_top + k] = match &regs {
                Some((r, _)) => f80_to_f64(r[k]),
                None => old[(top + k) & 7],
            };
        }
        if let Some((r, mmx)) = regs {
            for j in 0..8 {
                let k = (j + 8 - top) & 7;
                mm_set(mmx, j, u64::from_le_bytes(r[k][..8].try_into().unwrap()));
            }
        }
    }

    /// The environment image fnstenv stores, in the 32-bit protected-mode format: 28 bytes,
    /// each field in a dword whose upper half is 0xffff, as Intel CPUs store it.
    pub fn env_image(&self) -> [u8; 28] {
        let mut b = [0u8; 28];
        for (n, v) in [self.control, self.status(), self.tag_word()]
            .into_iter()
            .enumerate()
        {
            b[4 * n..4 * n + 2].copy_from_slice(&v.to_le_bytes());
            b[4 * n + 2..4 * n + 4].copy_from_slice(&[0xff, 0xff]);
        }
        // FIP, FCS and FOP, FDP: 0. FDS: 0, upper half 0xffff.
        b[26..28].copy_from_slice(&[0xff, 0xff]);
        b
    }

    /// The 16-bit format: the control, status and tag words, then FIP, FCS, FDP, FDS (0).
    pub fn env_image16(&self) -> [u8; 14] {
        let mut b = [0u8; 14];
        b[0..2].copy_from_slice(&self.control.to_le_bytes());
        b[2..4].copy_from_slice(&self.status().to_le_bytes());
        b[4..6].copy_from_slice(&self.tag_word().to_le_bytes());
        b
    }

    /// fldenv: the control word, the condition codes, TOP and the tags from an environment
    /// image (28 bytes, or 14 when `!wide`). Returns TOP and the tag word, for frstor.
    fn load_env(&mut self, b: &[u8], wide: bool) -> (usize, u16) {
        let step = if wide { 4 } else { 2 };
        let (control, status, tags) = (get16(b, 0), get16(b, step), get16(b, 2 * step));
        self.control = control;
        self.cc = status & Status::all().bits();
        let top = (status >> 11 & 7) as usize;
        (top, tags)
    }

    /// fninit's state, which fnsave leaves.
    fn init(&mut self) {
        self.control = 0x037f;
        self.cc = 0;
        self.st_top = 8;
    }
}

impl crate::Context {
    fn write_bytes(&mut self, addr: u32, b: &[u8]) {
        for (i, &v) in b.iter().enumerate() {
            self.memory.write::<u8>(addr.wrapping_add(i as u32), v);
        }
    }

    fn read_bytes<const N: usize>(&self, addr: u32) -> [u8; N] {
        std::array::from_fn(|i| self.memory.read::<u8>(addr.wrapping_add(i as u32)))
    }

    /// fnstenv/fstenv: store the environment (28 bytes, or 14 with a 16-bit operand size),
    /// then mask all exceptions, as the hardware does.
    pub fn fnstenv(&mut self, addr: u32, wide: bool) {
        if wide {
            let b = self.cpu.fpu.env_image();
            self.write_bytes(addr, &b);
        } else {
            let b = self.cpu.fpu.env_image16();
            self.write_bytes(addr, &b);
        }
        self.cpu.fpu.control |= 0x3f;
    }

    /// fldenv: load the environment. The registers keep their contents; TOP and the tags
    /// decide which are on the stack.
    pub fn fldenv(&mut self, addr: u32, wide: bool) {
        let b: [u8; 28] = self.read_bytes(addr);
        let fpu = &mut self.cpu.fpu;
        let (top, tags) = fpu.load_env(&b, wide);
        fpu.load_stack(top, |j| tags >> (2 * j) & 3 != TAG_EMPTY, None);
    }

    /// fnsave/fsave: store the environment and ST(0)..ST(7) (108 bytes, or 94 with a 16-bit
    /// operand size), then reinitialize the FPU as fninit does.
    pub fn fnsave(&mut self, addr: u32, wide: bool) {
        let env = if wide { 28 } else { 14 };
        self.fnstenv(addr, wide);
        for k in 0..8 {
            let r = self.cpu.fpu.image_reg(&self.cpu.mmx, k);
            self.write_bytes(addr.wrapping_add((env + 10 * k) as u32), &r);
        }
        self.cpu.fpu.init();
    }

    /// fxsave: the 512-byte image of the x87, MMX and SSE state. Bytes 0..288 (0..416 in 64-bit
    /// code, with XMM8-15); the processor leaves the rest alone, and so do we. MXCSR isn't
    /// modelled: it reads 0x1f80 (round to nearest, all exceptions masked), as stmxcsr does,
    /// and MXCSR_MASK is 0xffbf, a CPU without denormals-are-zero (which isn't modelled either),
    /// so a program testing for DAZ doesn't rely on it.
    pub fn fxsave(&mut self, addr: u32) {
        let fpu = &self.cpu.fpu;
        let mut b = [0u8; 416];
        b[0..2].copy_from_slice(&fpu.control.to_le_bytes());
        b[2..4].copy_from_slice(&fpu.status().to_le_bytes());
        b[4] = fpu.abridged_tags();
        // FOP, FIP, FCS, FDP, FDS: 0.
        b[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        b[28..32].copy_from_slice(&0xffbfu32.to_le_bytes());
        for k in 0..8 {
            b[32 + 16 * k..][..10].copy_from_slice(&fpu.image_reg(&self.cpu.mmx, k));
        }
        let n = self.fx_xmm_count();
        #[cfg(feature = "x64")]
        for i in 0..n {
            b[160 + 16 * i..][..16].copy_from_slice(&self.cpu64.xmm[i].to_le_bytes());
        }
        self.write_bytes(addr, &b[..160 + 16 * n]);
    }

    /// fxrstor: load what fxsave stored (MXCSR aside: see fxsave).
    pub fn fxrstor(&mut self, addr: u32) {
        let b: [u8; 416] = self.read_bytes(addr);
        let regs: [[u8; 10]; 8] =
            std::array::from_fn(|k| b[32 + 16 * k..][..10].try_into().unwrap());
        let cpu = &mut self.cpu;
        let (control, status, tags) = (get16(&b, 0), get16(&b, 2), b[4]);
        cpu.fpu.control = control;
        cpu.fpu.cc = status & Status::all().bits();
        let top = (status >> 11 & 7) as usize;
        cpu.fpu
            .load_stack(top, |j| tags >> j & 1 != 0, Some((&regs, &mut cpu.mmx)));
        let n = self.fx_xmm_count();
        #[cfg(feature = "x64")]
        for i in 0..n {
            self.cpu64.xmm[i] = u128::from_le_bytes(b[160 + 16 * i..][..16].try_into().unwrap());
        }
        let _ = n;
    }

    /// The XMM registers in an fxsave image: 8, or 16 in 64-bit code. (Without the runtime's
    /// x64 feature there are no XMM registers; their area reads 0.)
    fn fx_xmm_count(&self) -> usize {
        if self.cpu.long_mode() { 16 } else { 8 }
    }

    /// frstor: load the environment and the registers that fnsave stored.
    pub fn frstor(&mut self, addr: u32, wide: bool) {
        let env = if wide { 28 } else { 14 };
        let b: [u8; 28] = self.read_bytes(addr);
        let regs: [[u8; 10]; 8] =
            std::array::from_fn(|k| self.read_bytes(addr.wrapping_add((env + 10 * k) as u32)));
        let cpu = &mut self.cpu;
        let (top, tags) = cpu.fpu.load_env(&b, wide);
        cpu.fpu.load_stack(
            top,
            |j| tags >> (2 * j) & 3 != TAG_EMPTY,
            Some((&regs, &mut cpu.mmx)),
        );
    }
}

/// An 80-bit extended-precision value (as `fld tbyte` reads it) as f64, the precision this
/// FPU model keeps.
pub fn f80_to_f64(b: [u8; 10]) -> f64 {
    let mant = u64::from_le_bytes(b[..8].try_into().unwrap());
    let se = u16::from_le_bytes([b[8], b[9]]);
    let sign = if se & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = (se & 0x7fff) as i32;
    if exp == 0x7fff {
        return if mant << 1 == 0 {
            sign * f64::INFINITY
        } else {
            f64::NAN
        };
    }
    if mant == 0 {
        return sign * 0.0;
    }
    // value = mant * 2^(exp - 16383 - 63); scale in two steps to stay in range.
    let e = exp - 16383 - 63;
    let half = e / 2;
    sign * (mant as f64) * 2f64.powi(half) * 2f64.powi(e - half)
}

/// An f64 as the 80-bit extended format `fstp tbyte` writes (exact: every f64 fits).
pub fn f64_to_f80(v: f64) -> [u8; 10] {
    let bits = v.to_bits();
    let sign = ((bits >> 63) as u16) << 15;
    let exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (e80, mant) = match exp {
        0 if frac == 0 => (0u16, 0u64),
        0 => {
            // Denormal: normalize. value = frac * 2^-1074 = (frac << lz) * 2^(-1074 - lz).
            let lz = frac.leading_zeros() as i32;
            ((16383 + 63 - 1074 - lz) as u16, frac << lz)
        }
        0x7ff => (0x7fff, (1u64 << 63) | (frac << 11)),
        _ => ((exp - 1023 + 16383) as u16, (1u64 << 63) | (frac << 11)),
    };
    let mut out = [0u8; 10];
    out[..8].copy_from_slice(&mant.to_le_bytes());
    out[8..].copy_from_slice(&(sign | e80).to_le_bytes());
    out
}

#[cfg(test)]
mod f80_tests {
    use super::*;

    #[test]
    fn round_trip() {
        for v in [
            0.0,
            -0.0,
            1.0,
            -2.5,
            1e300,
            -1e-300,
            5e-324,
            3.141592653589793,
            f64::INFINITY,
        ] {
            assert_eq!(f80_to_f64(f64_to_f80(v)).to_bits(), v.to_bits(), "{v}");
        }
        assert!(f80_to_f64(f64_to_f80(f64::NAN)).is_nan());
        // 1.0 in extended: exponent 0x3fff, explicit integer bit.
        assert_eq!(f64_to_f80(1.0), [0, 0, 0, 0, 0, 0, 0, 0x80, 0xff, 0x3f]);
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;
    use crate::test_context as context;

    /// fninit; fld 1.5; fld -2.25; fldz.
    fn three_values(ctx: &mut crate::Context) {
        ctx.cpu.fpu.init();
        for v in [1.5, -2.25, 0.0] {
            ctx.cpu.fpu.push(v);
        }
    }

    fn bytes(ctx: &crate::Context, addr: u32, n: u32) -> Vec<u8> {
        (0..n).map(|i| ctx.memory.read::<u8>(addr + i)).collect()
    }

    /// The environment an Intel Core i9-13900H stores for three_values (FIP, which it sets to
    /// the last instruction's address, is 0 here).
    const ENV: [u8; 28] = [
        0x7f, 0x03, 0xff, 0xff, 0x00, 0x28, 0xff, 0xff, 0xff, 0x07, 0xff, 0xff, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff,
    ];

    #[test]
    fn fnstenv_fldenv() {
        let mut ctx = context();
        three_values(&mut ctx);
        ctx.fnstenv(0x100, true);
        assert_eq!(bytes(&ctx, 0x100, 28), ENV);
        // fnstenv masks all exceptions afterwards.
        ctx.cpu.fpu.control = 0x0360;
        ctx.fnstenv(0x200, true);
        assert_eq!(ctx.cpu.fpu.control, 0x037f);
        // fldenv after the values were popped: TOP and the tags put them back on the stack,
        // and the control word and condition codes come back.
        for _ in 0..3 {
            ctx.cpu.fpu.pop();
        }
        ctx.cpu.fpu.cc = Status::C0.bits();
        ctx.fldenv(0x100, true);
        assert_eq!(ctx.cpu.fpu.st_top, 5);
        assert_eq!([0, 1, 2].map(|k| ctx.cpu.fpu.get(k)), [0.0, -2.25, 1.5]);
        assert_eq!((ctx.cpu.fpu.control, ctx.cpu.fpu.cc), (0x037f, 0));
        // The 16-bit format: the same words, packed.
        ctx.fnstenv(0x300, false);
        assert_eq!(
            bytes(&ctx, 0x300, 14),
            [0x7f, 0x03, 0x00, 0x28, 0xff, 0x07, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        ctx.cpu.fpu.init();
        ctx.fldenv(0x300, false);
        assert_eq!((ctx.cpu.fpu.st_top, ctx.cpu.fpu.get(1)), (5, -2.25));
        // An empty stack: TOP 0, every tag empty.
        ctx.cpu.fpu.init();
        ctx.fnstenv(0x400, true);
        assert_eq!(
            bytes(&ctx, 0x400, 12),
            [
                0x7f, 3, 0xff, 0xff, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff
            ]
        );
    }

    #[test]
    fn fnsave_frstor() {
        let mut ctx = context();
        three_values(&mut ctx);
        ctx.fnsave(0x100, true);
        // As the i9-13900H stores it: the environment, then ST(0)..ST(7), 10 bytes each.
        let mut image = ENV.to_vec();
        image.extend([0u8; 10]);
        image.extend([0, 0, 0, 0, 0, 0, 0, 0x90, 0x00, 0xc0]); // -2.25
        image.extend([0, 0, 0, 0, 0, 0, 0, 0xc0, 0xff, 0x3f]); // 1.5
        image.extend([0u8; 50]);
        assert_eq!(bytes(&ctx, 0x100, 108), image);
        // Then the FPU is as after fninit: the environment the hardware stores after fnsave.
        ctx.fnstenv(0x200, true);
        assert_eq!(
            bytes(&ctx, 0x200, 28),
            [
                0x7f, 0x03, 0xff, 0xff, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff
            ]
        );
        // frstor brings it all back.
        ctx.cpu.fpu.push(7.0);
        ctx.frstor(0x100, true);
        assert_eq!(ctx.cpu.fpu.st_top, 5);
        assert_eq!([0, 1, 2].map(|k| ctx.cpu.fpu.get(k)), [0.0, -2.25, 1.5]);
        ctx.fnstenv(0x300, true);
        assert_eq!(bytes(&ctx, 0x300, 28), ENV);
        // The 16-bit format: a 14-byte environment, then the registers.
        three_values(&mut ctx);
        ctx.fnsave(0x400, false);
        assert_eq!(
            bytes(&ctx, 0x400 + 24, 10),
            [0, 0, 0, 0, 0, 0, 0, 0x90, 0, 0xc0]
        );
        ctx.frstor(0x400, false);
        assert_eq!((ctx.cpu.fpu.st_top, ctx.cpu.fpu.get(2)), (5, 1.5));
    }

    #[test]
    fn fnsave_keeps_mmx() {
        // With the stack empty (after emms), the registers hold MMX values: a save and a
        // restore keep them.
        let mut ctx = context();
        ctx.cpu.fpu.init();
        ctx.cpu.mmx.mm0 = crate::m64(0x0123_4567_89ab_cdef);
        ctx.cpu.mmx.mm7 = crate::m64(0x8000_0000_0000_0001);
        ctx.fnsave(0x100, true);
        assert_eq!(ctx.memory.read::<u64>(0x100 + 28), 0x0123_4567_89ab_cdef);
        assert_eq!(
            ctx.memory.read::<u64>(0x100 + 28 + 70),
            0x8000_0000_0000_0001
        );
        ctx.cpu.mmx = MMX::default();
        ctx.frstor(0x100, true);
        assert_eq!(mm_get(&ctx.cpu.mmx, 0), 0x0123_4567_89ab_cdef);
        assert_eq!(mm_get(&ctx.cpu.mmx, 7), 0x8000_0000_0000_0001);
        assert_eq!(ctx.cpu.fpu.st_top, 8);
        // A restored x87 value is its register's mantissa to MMX, as on the hardware:
        // 1.5 in physical register 7.
        ctx.cpu.fpu.push(1.5);
        ctx.fnsave(0x200, true);
        ctx.frstor(0x200, true);
        assert_eq!(mm_get(&ctx.cpu.mmx, 7), 0xc000_0000_0000_0000);
        assert_eq!(mm_get(&ctx.cpu.mmx, 0), 0x0123_4567_89ab_cdef);
    }

    #[test]
    fn tag_word_classes() {
        let mut fpu = FPU::default();
        fpu.init();
        for v in [f64::NAN, f64::INFINITY, 5e-324, 0.0, 1.0] {
            fpu.push(v);
        }
        // R7 NaN, R6 inf: special; R5 (an f64 denormal is a normal extended value): valid;
        // R4 zero; R3 valid; R2..R0 empty.
        assert_eq!(fpu.tag_word(), 0b10_10_00_01_00_11_11_11);
        assert_eq!(fpu.abridged_tags(), 0xf8);
    }

    #[test]
    fn fxsave_fxrstor() {
        let mut ctx = context();
        three_values(&mut ctx);
        for a in 0x100..0x300 {
            ctx.memory.write::<u8>(a, 0xaa);
        }
        ctx.fxsave(0x100);
        // As the i9-13900H stores it (FIP aside, and MXCSR_MASK: see fxsave): the control and
        // status words, the abridged tags, MXCSR, then ST(0)..ST(7) in 16-byte slots.
        let mut head = vec![0x7f, 0x03, 0x00, 0x28, 0xe0];
        head.extend([0u8; 19]);
        head.extend([0x80, 0x1f, 0, 0, 0xbf, 0xff, 0, 0]);
        assert_eq!(bytes(&ctx, 0x100, 32), head);
        assert_eq!(bytes(&ctx, 0x100 + 32, 16), [0u8; 16]);
        assert_eq!(
            bytes(&ctx, 0x100 + 48, 16),
            [0, 0, 0, 0, 0, 0, 0, 0x90, 0x00, 0xc0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(
            bytes(&ctx, 0x100 + 64, 16),
            [0, 0, 0, 0, 0, 0, 0, 0xc0, 0xff, 0x3f, 0, 0, 0, 0, 0, 0]
        );
        // XMM0-7 follow; past byte 288 nothing is written.
        assert_eq!(ctx.memory.read::<u8>(0x100 + 287), 0);
        assert_eq!(ctx.memory.read::<u8>(0x100 + 288), 0xaa);
        // fxsave leaves the state alone; fxrstor restores it.
        assert_eq!(ctx.cpu.fpu.st_top, 5);
        ctx.cpu.fpu.init();
        ctx.cpu.fpu.control = 0x0f7f;
        ctx.fxrstor(0x100);
        assert_eq!((ctx.cpu.fpu.control, ctx.cpu.fpu.st_top), (0x037f, 5));
        assert_eq!([0, 1, 2].map(|k| ctx.cpu.fpu.get(k)), [0.0, -2.25, 1.5]);
    }

    #[cfg(feature = "x64")]
    #[test]
    fn fxsave_xmm() {
        let mut ctx = context();
        ctx.cpu.fpu.init();
        ctx.cpu64.xmm[0] = 0x0011_2233_4455_6677_8899_aabb_ccdd_eeff;
        ctx.cpu64.xmm[7] = 7;
        ctx.cpu.mmx.mm2 = crate::m64(0x1234);
        ctx.fxsave(0x100);
        assert_eq!(
            ctx.memory.read::<u128>(0x100 + 160),
            0x0011_2233_4455_6677_8899_aabb_ccdd_eeff
        );
        assert_eq!(ctx.memory.read::<u128>(0x100 + 160 + 7 * 16), 7);
        assert_eq!(ctx.memory.read::<u64>(0x100 + 32 + 2 * 16), 0x1234);
        ctx.cpu64.xmm = [0; 16];
        ctx.cpu.mmx = MMX::default();
        ctx.fxrstor(0x100);
        assert_eq!(ctx.cpu64.xmm[0], 0x0011_2233_4455_6677_8899_aabb_ccdd_eeff);
        assert_eq!(ctx.cpu64.xmm[7], 7);
        assert_eq!(mm_get(&ctx.cpu.mmx, 2), 0x1234);
    }
}

/// The NaN an x87 arithmetic instruction returns, measured on an x86-64 CPU (tests below): one
/// NaN operand comes back quieted; of two, the one with the larger significand, and the
/// positive one when the significands are equal (operand order doesn't matter); an invalid
/// operation (inf * 0, inf - inf, 0 / 0) gives the real indefinite, which is negative. Rust and
/// LLVM leave NaN payloads unspecified (the operands of `a * b` may be swapped, and wasm gives
/// the positive canonical NaN).
pub trait X87Nan: Copy {
    /// `self` (the result of an operation on a and b) with the x87's NaN when it's a NaN.
    fn x87(self, a: Self, b: Self) -> Self;
}
impl X87Nan for f64 {
    #[inline(always)]
    fn x87(self, a: f64, b: f64) -> f64 {
        if !self.is_nan() { self } else { x87_nan(a, b) }
    }
}
#[cold]
fn x87_nan(a: f64, b: f64) -> f64 {
    const QUIET: u64 = 1 << 51;
    const MANT: u64 = (1 << 52) - 1;
    let (qa, qb) = (a.to_bits() | QUIET, b.to_bits() | QUIET);
    f64::from_bits(match (a.is_nan(), b.is_nan()) {
        (true, true) => {
            let (ma, mb) = (qa & MANT, qb & MANT);
            if ma != mb {
                if ma > mb { qa } else { qb }
            } else {
                qa.min(qb) // the positive one when the signs differ
            }
        }
        (true, false) => qa,
        (false, true) => qb,
        (false, false) => 0xfff8_0000_0000_0000,
    })
}

#[cfg(test)]
mod nan_tests {
    use super::X87Nan;

    fn op(a: u64, b: u64, f: fn(f64, f64) -> f64) -> u64 {
        let (a, b) = (f64::from_bits(a), f64::from_bits(b));
        f(a, b).x87(a, b).to_bits()
    }

    /// Results measured with fmul/fadd st(0), st(1) on an x86-64 CPU (an x87, through C inline
    /// assembly), for st(0) = a, st(1) = b.
    #[test]
    fn x87_nan_results() {
        let (p, n) = (0x7ff8_0000_0000_0000, 0xfff8_0000_0000_0000);
        let (pb, nb) = (0x7ff8_0000_0000_0001, 0xfff8_0000_0000_0002);
        let s = 0x7ff0_0000_0000_0001;
        let one = 1.0f64.to_bits();
        let cases: [(u64, u64, u64); 10] = [
            (p, n, p),
            (n, p, p),
            (pb, n, pb),
            (n, pb, pb),
            (nb, pb, nb),
            (pb, nb, nb),
            (s, p, 0x7ff8_0000_0000_0001),
            (p, s, 0x7ff8_0000_0000_0001),
            (one, p, p),
            (p, one, p),
        ];
        for (a, b, want) in cases {
            assert_eq!(op(a, b, |a, b| a * b), want, "fmul {a:#x} {b:#x}");
            assert_eq!(op(a, b, |a, b| a + b), want, "fadd {a:#x} {b:#x}");
        }
        let inf = f64::INFINITY.to_bits();
        assert_eq!(op(inf, 0, |a, b| a * b), 0xfff8_0000_0000_0000);
    }
}
