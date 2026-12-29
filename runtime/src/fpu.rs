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

/// `repr(C)`: tc IR mode's compiled functions read and write st, st_top, cc and control at
/// fixed offsets from the CPU (tcir.rs). `occupied` and `ring` sit after `control` so those
/// offsets never move.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct FPU {
    /// FPU ST0 through ST7 registers.
    pub st: [f64; 8],
    /// Index of top of FPU stack; 8 when stack empty (linear mode), or physical TOP (0..8)
    /// when `ring` is true.
    pub st_top: usize,
    /// The status word's condition codes (C0-C3), as the last fcom/ftst/fxam set them.
    pub cc: u16,
    /// Control word, as managed by fldcw/fnstcw. Rounding control is honoured by fist and
    /// frndint (`round`), precision and rounding control by arithmetic and fst m32 (fpu_pc.rs,
    /// issue 2463). Loads go through `set_control`, which reports what stays approximate.
    pub control: u16,
    /// Occupied-slot bitmask (bit j = 1 iff physical register Rj is non-empty), active when
    /// `ring` is true.
    pub occupied: u8,
    /// False in linear mode (occupied slots are `st_top..8`, `st_top` in `0..=8`, directly
    /// compatible with tc/JIT compiled code and tests that mutate `st_top`). True when
    /// non-linear tag/TOP state is active (`ffree`, `ffreep`, `fincstp`, `fdecstp`, `emms`,
    /// or non-contiguous/shifted `fldenv`/`frstor`/`fxrstor`).
    pub ring: bool,
    /// True after an MMX instruction until `emms`/`femms`/`fninit`/image restore or an x87
    /// stack transition: `TOP` reads as 0, all 8 x87 tags read as Valid (`tag_word() == 0`,
    /// `abridged_tags() == 0xff`), and pushing an x87 value triggers x87 stack overflow
    /// (`TOP = 7`, `ST(0) = QNaN indefinite`, `C1 = 1`). Kept separate from `st_top` so
    /// MMX-only `tcir` functions stay zero-overhead without loading/spilling x87 state.
    pub mmx_mode: bool,
    /// Bitmask of physical slots `R0..R7` written by an MMX instruction since the last
    /// `emms`/`femms`/`fninit`/x87 write to that slot. `fnsave`/`fxsave` emits `0xffff` in
    /// bits 64..79 (sign+exponent) for these slots (Intel SDM Vol. 1 §9.6).
    pub mmx_dirty: u8,
}

impl Default for FPU {
    #[inline]
    fn default() -> Self {
        Self {
            st: [0.; 8],
            st_top: 8,
            cc: 0,
            control: 0x037f,
            occupied: 0,
            ring: false,
            mmx_mode: false,
            mmx_dirty: 0,
        }
    }
}

impl FPU {
    /// QNaN floating-point indefinite (Intel SDM Vol. 1 Table 4-3): written on x87 stack
    /// overflow and returned on stack underflow in ring mode.
    pub const QNAN_INDEF: f64 = f64::from_bits(0xfff8_0000_0000_0000);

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

    #[inline]
    fn enter_ring(&mut self) {
        if !self.ring {
            self.occupied = if self.st_top >= 8 {
                0
            } else {
                0xffu8 << self.st_top
            };
            self.st_top &= 7;
            self.ring = true;
        }
    }

    /// Collapse back to linear mode (`ring = false`, `st_top` in `0..=8`) whenever `(top,
    /// occupied)` is lossless in linear encoding: empty at TOP=0 (`st_top = 8`) or a
    /// contiguous valid suffix `top..8` (`occupied == 0xff << top`).
    #[inline]
    fn try_collapse_linear(&mut self) {
        if !self.ring {
            return;
        }
        let top = self.st_top & 7;
        if self.occupied == 0 && top == 0 {
            self.st_top = 8;
            self.ring = false;
        } else if self.occupied != 0 && self.occupied == (0xffu8 << top) {
            self.st_top = top;
            self.ring = false;
        }
    }

    /// Materialize deferred MMX mode (`TOP = 0`, all 8 tags valid) into ring state before an
    /// x87 stack mutation runs without an intervening `emms`.
    #[inline]
    fn materialize_mmx(&mut self) {
        if self.mmx_mode {
            self.mmx_mode = false;
            self.st_top = 0;
            self.occupied = 0xff;
            self.ring = true;
        }
    }

    /// Bring the x87 state into plain linear form (`st[st_top..8]`, `st_top == 8` when empty,
    /// `ring == false`, `occupied == 0`, `mmx_mode == false`, `mmx_dirty == 0`) before handing
    /// control or x87 state to compiled code (F3, F4, F5). Costs a single check when already
    /// plain.
    #[inline(always)]
    pub fn to_plain(&mut self) {
        if !self.ring && !self.mmx_mode && self.mmx_dirty == 0 {
            return;
        }
        self.to_plain_slow();
    }

    #[cold]
    #[inline(never)]
    fn to_plain_slow(&mut self) {
        if self.mmx_mode {
            // MMX instructions alias the x87 register file and reset TOP to 0; hand-over
            // leaves a plain empty x87 stack so a compiled `emms` (no-op) matches FPU::emms.
            self.st_top = 8;
            self.occupied = 0;
            self.ring = false;
            self.mmx_mode = false;
            self.mmx_dirty = 0;
            return;
        }
        if self.ring {
            let top = self.st_top & 7;
            let mut live = [0.0f64; 8];
            let mut count = 0usize;
            for k in 0..8 {
                let j = (top + k) & 7;
                if self.occupied & (1u8 << j) != 0 {
                    live[count] = self.st[j];
                    count += 1;
                }
            }
            self.st = [0.0; 8];
            self.st_top = 8 - count;
            for (dst, &val) in self.st[self.st_top..].iter_mut().zip(&live[..count]) {
                *dst = val;
            }
            self.occupied = 0;
            self.ring = false;
        }
        self.mmx_dirty = 0;
    }

    /// `EMMS` / `FEMMS`: mark all 8 x87 slots empty (`tag_word() == 0xffff`,
    /// `abridged_tags() == 0`). When MMX mode was active, MMX instructions already set TOP to 0
    /// (Intel SDM Vol. 1 §9.6), so `emms` always leaves a plain empty stack (`st_top = 8`,
    /// `ring = false`; F6). Otherwise preserve `TOP` (collapsing to linear `st_top = 8` when
    /// `TOP == 0`).
    #[inline]
    pub fn emms(&mut self) {
        let was_mmx = self.mmx_mode;
        self.mmx_mode = false;
        self.mmx_dirty = 0;
        let top = if was_mmx { 0 } else { self.st_top & 7 };
        if top == 0 {
            self.st_top = 8;
            self.occupied = 0;
            self.ring = false;
        } else {
            self.st_top = top;
            self.occupied = 0;
            self.ring = true;
        }
    }

    /// Transition x87 state on an MMX instruction (Intel SDM Vol. 1 §9.6): `TOP` reads as 0,
    /// all 8 x87 tags become Valid (`00`), and any written physical MMX register `j` is marked
    /// dirty so `fnsave`/`fxsave` writes `0xffff` in bits 64..79.
    #[inline]
    pub fn enter_mmx(&mut self, written: Option<usize>) {
        self.mmx_mode = true;
        if let Some(j) = written {
            self.mmx_dirty |= 1u8 << (j & 7);
        }
    }

    /// Enter MMX mode with a bitmask of MMX-written slots (used by `tcir_fpu_image` before
    /// `fnsave`/`fnstenv`/`fxsave` when compiled code executed MMX instructions).
    #[inline]
    pub fn enter_mmx_mask(&mut self, written_mask: u8) {
        self.mmx_mode = true;
        self.mmx_dirty |= written_mask;
    }

    /// Get st(0), the current top of the FPU stack.
    #[inline]
    pub fn st0(&mut self) -> &mut f64 {
        self.materialize_mmx();
        let idx = if self.ring {
            self.st_top & 7
        } else {
            self.st_top
        };
        &mut self.st[idx]
    }

    #[inline]
    pub fn push(&mut self, val: f64) {
        self.materialize_mmx();
        if self.ring {
            let new_top = (self.st_top + 7) & 7;
            self.st_top = new_top;
            self.mmx_dirty &= !(1u8 << new_top);
            if (self.occupied >> new_top) & 1 != 0 {
                Self::exception("fpu stack overflow");
                self.st[new_top] = Self::QNAN_INDEF;
                self.cc |= Status::C1.bits();
            } else {
                self.st[new_top] = val;
                self.occupied |= 1u8 << new_top;
            }
            self.try_collapse_linear();
            return;
        }
        if self.st_top == 0 {
            Self::exception("fpu stack overflow");
            return;
        }
        self.st_top -= 1;
        self.st[self.st_top] = val;
        self.mmx_dirty &= !(1u8 << (self.st_top & 7));
    }

    #[inline]
    pub fn pop(&mut self) {
        self.materialize_mmx();
        if self.ring {
            let cur = self.st_top & 7;
            if (self.occupied >> cur) & 1 == 0 {
                Self::exception("fpu stack underflow");
                self.cc &= !Status::C1.bits();
            }
            self.occupied &= !(1u8 << cur);
            self.mmx_dirty &= !(1u8 << cur);
            self.st_top = (cur + 1) & 7;
            self.try_collapse_linear();
            return;
        }
        if self.st_top == 8 {
            Self::exception("fpu stack underflow");
            return;
        }
        self.mmx_dirty &= !(1u8 << (self.st_top & 7));
        self.st_top += 1;
    }

    /// `FFREE ST(ofs)`: mark physical register `(TOP + ofs) & 7` empty without changing TOP.
    #[inline]
    pub fn free(&mut self, ofs: usize) {
        self.materialize_mmx();
        self.enter_ring();
        let j = (self.st_top + ofs) & 7;
        self.occupied &= !(1u8 << j);
        self.mmx_dirty &= !(1u8 << j);
        self.try_collapse_linear();
    }

    /// `FFREEP ST(ofs)`: mark physical register `(TOP + ofs) & 7` empty and increment TOP mod 8.
    #[inline]
    pub fn freep(&mut self, ofs: usize) {
        self.materialize_mmx();
        self.enter_ring();
        let j = (self.st_top + ofs) & 7;
        self.occupied &= !(1u8 << j);
        self.mmx_dirty &= !(1u8 << j);
        self.st_top = (self.st_top + 1) & 7;
        self.try_collapse_linear();
    }

    /// `FINCSTP`: increment TOP mod 8 without changing tags, and clear C1 (Intel SDM Vol. 2A).
    #[inline]
    pub fn incstp(&mut self) {
        self.materialize_mmx();
        self.enter_ring();
        self.st_top = (self.st_top + 1) & 7;
        self.cc &= !Status::C1.bits();
        self.try_collapse_linear();
    }

    /// `FDECSTP`: decrement TOP mod 8 without changing tags, and clear C1 (Intel SDM Vol. 2A).
    #[inline]
    pub fn decstp(&mut self) {
        self.materialize_mmx();
        self.enter_ring();
        self.st_top = (self.st_top + 7) & 7;
        self.cc &= !Status::C1.bits();
        self.try_collapse_linear();
    }

    /// Index in self.st for a given ST0, ST1 etc reg (linear mode).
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
        self.materialize_mmx();
        if self.ring {
            let j1 = (self.st_top + o1) & 7;
            let j2 = (self.st_top + o2) & 7;
            self.st.swap(j1, j2);
            let b1 = (self.occupied >> j1) & 1;
            let b2 = (self.occupied >> j2) & 1;
            if b1 != b2 {
                self.occupied ^= (1u8 << j1) | (1u8 << j2);
            }
            let d1 = (self.mmx_dirty >> j1) & 1;
            let d2 = (self.mmx_dirty >> j2) & 1;
            if d1 != d2 {
                self.mmx_dirty ^= (1u8 << j1) | (1u8 << j2);
            }
            self.try_collapse_linear();
            return;
        }
        let o1 = self.st_offset(o1);
        let o2 = self.st_offset(o2);
        self.st.swap(o1, o2);
    }

    #[inline]
    pub fn get(&self, ofs: usize) -> f64 {
        if self.mmx_mode {
            return self.st[ofs & 7];
        }
        if self.ring {
            let j = (self.st_top + ofs) & 7;
            if (self.occupied >> j) & 1 == 0 {
                Self::exception("fpu stack underflow");
                return Self::QNAN_INDEF;
            }
            return self.st[j];
        }
        self.st[self.st_offset(ofs)]
    }

    #[inline]
    pub fn set(&mut self, ofs: usize, val: f64) {
        self.materialize_mmx();
        if self.ring {
            let j = (self.st_top + ofs) & 7;
            self.st[j] = val;
            self.occupied |= 1u8 << j;
            self.mmx_dirty &= !(1u8 << j);
            self.try_collapse_linear();
            return;
        }
        let j = self.st_offset(ofs);
        self.st[j] = val;
        self.mmx_dirty &= !(1u8 << (j & 7));
    }

    #[inline]
    pub fn status(&self) -> u16 {
        // Our status register impl doesn't include TOP so include it here.
        self.cc | (self.top() as u16) << 11
    }

    /// The condition codes after fxam of a register holding `v`: its class, and its sign in C1
    /// (Intel SDM vol. 2A FXAM). The class is the one the value has in the x87's 80-bit
    /// register, not as a double: every double, an f64 subnormal included, is a normal 80-bit
    /// value once loaded (the 80-bit exponent reaches -16382), so a nonzero finite `v` is
    /// always Normal (C2). Probed on this x86-64 host: fld m64 of 0x0000_0000_0000_0001, fxam:
    /// C2. (The 80-bit denormal, unnormal and pseudo classes can't be held in a double.)
    pub fn examine(v: f64) -> u16 {
        use std::num::FpCategory::*;
        let class = match v.classify() {
            Nan => Status::C0,
            Infinite => Status::C2 | Status::C0,
            Zero => Status::C3,
            Subnormal | Normal => Status::C2,
        };
        let sign = if v.is_sign_negative() {
            Status::C1
        } else {
            Status::empty()
        };
        (class | sign).bits()
    }

    /// fxam's condition codes for an empty st(0): C3|C0, and C1 the sign bit of the register's
    /// stale contents `stale` (probed on this host: fld -1.0, ffree st(0), fxam gives 0x7b00).
    pub fn examine_empty(stale: f64) -> u16 {
        let sign = if stale.is_sign_negative() {
            Status::C1
        } else {
            Status::empty()
        };
        (Status::C3 | Status::C0 | sign).bits()
    }

    /// fxam of st(0): checks physical slot `TOP` against the tag state, reporting Empty
    /// (`C3 | C0 | sign`) whenever the slot is empty or freed.
    pub fn examine_st0(&self) -> u16 {
        let j = self.top();
        if self.valid(j) {
            Self::examine(self.st[j])
        } else {
            Self::examine_empty(self.st[j])
        }
    }

    /// fprem (`nearest` false: quotient truncated) or fprem1 (rounded to nearest even) of st(0)
    /// = `a` by st(1) = `b`: the new st(0) and the condition codes, as the hardware computes
    /// them (Intel SDM vol. 2A FPREM, FPREM1; checked against this host's x87 over random and
    /// special operands by theseus-jit tests_tcexec_simd and the probes in deusex-web issue
    /// 2697).
    /// - D = exponent(a) - exponent(b), the exponents of the 80-bit values (a double's
    ///   subnormal is normal there) is below 64: the reduction is complete and exact
    ///   (IEEE fmod, or remainder for fprem1); C2 clear; C0, C3, C1 the quotient's bits 2, 1, 0
    ///   (trig routines use them to find the octant).
    /// - D >= 64: a partial remainder, C2 set (a `fprem; fnstsw; sahf; jp` loop goes round
    ///   again), C0, C3, C1 clear: a reduced by a truncated multiple of |b| * 2^(D - N), with
    ///   N = 32 + D mod 32 (the SDM leaves N implementation-defined "between 32 and 63"; that
    ///   rule matched every one of 106k random probes on this host), the same for fprem1.
    /// - A NaN operand: quiet; of two NaNs, both quieted, then x87_nan64's choice (probed: an
    ///   SNaN with the larger significand beats a QNaN here, unlike in fadd). a infinite or b
    ///   zero: the default NaN. b infinite or a zero: a unchanged. All with C0-C3 clear.
    pub fn remainder(a: f64, b: f64, nearest: bool) -> (f64, u16) {
        use crate::sse::x87_nan64;
        const QUIET: u64 = 1 << 51;
        if a.is_nan() && b.is_nan() {
            let n = x87_nan64(a.to_bits() | QUIET, b.to_bits() | QUIET);
            return (f64::from_bits(n), 0);
        }
        if a.is_nan() || b.is_nan() || a.is_infinite() || b == 0.0 {
            return (f64::from_bits(x87_nan64(a.to_bits(), b.to_bits())), 0);
        }
        if b.is_infinite() || a == 0.0 {
            return (a, 0);
        }
        let bm = b.abs();
        let d = exponent(a) - exponent(b);
        if d >= 64 {
            let n = 32 + d % 32;
            return (a % scale2(bm, d - n), Status::C2.bits());
        }
        // q mod 8 exactly, though q itself may be past 2^53: r8 = a mod 8|b| and r = a mod |b|
        // are exact, and (r8 - r) / |b| is within rounding of an integer 0..7. (8|b| may be
        // infinite: then |a| < 8|b| and r8 is a.)
        let r8 = a % (bm * 8.0);
        let mut r = r8 % bm;
        let mut q = ((r8 - r).abs() / bm).round() as u32;
        if nearest {
            // |r| < |b|, so 2|r| overflows only when |r| > |b| / 2 anyway.
            let half = r.abs() * 2.0;
            if half > bm || (half == bm && q & 1 == 1) {
                r -= bm.copysign(r);
                q += 1;
            }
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

    /// Whether `x` is out of range for x87 trig (`FSIN`, `FCOS`, `FSINCOS`, `FPTAN`):
    /// finite with `|x| >= 2^63` (Intel SDM Vol. 2A). `±∞` and `NaN` are not out of range
    /// (they clear C2 and produce QNaN indefinite / quiet NaN).
    #[inline]
    pub fn trig_out_of_range(x: f64) -> bool {
        const LIMIT: f64 = 9_223_372_036_854_775_808.0; // 2^63
        x.is_finite() && x.abs() >= LIMIT
    }

    /// FLDCW and the environment restores preserve bits 0..5 and 8..12.
    /// FNSTCW reads bit 6 as one and the other reserved bits as zero.
    /// VC's math dispatch checks all seven low bits when selecting SSE2.
    pub const CONTROL_WRITABLE: u16 = 0x1f3f;
    pub const CONTROL_FIXED: u16 = 0x0040;

    /// A control word loaded by the guest (fldcw, fldenv, frstor, fxrstor, fninit).
    #[inline]
    pub fn set_control(&mut self, cw: u16) {
        self.control = (cw & Self::CONTROL_WRITABLE) | Self::CONTROL_FIXED;
        crate::note_control(self.control);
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

    /// fxtract: st(0) split into its exponent, left in st(1), and its significand, pushed: in
    /// [1, 2) with st(0)'s sign. Zero: the exponent -inf, the significand the zero (the masked
    /// zero-divide); infinity: +inf and the infinity; NaN: the NaN twice (Intel SDM vol. 2A
    /// FXTRACT). A double's subnormal is an 80-bit normal: its exponent is exact.
    pub fn fxtract(&mut self) {
        let (sig, exp) = fxtract_parts(self.get(0));
        self.set(0, exp);
        self.push(sig);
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

/// The unbiased binary exponent of a finite nonzero double as an 80-bit register holds it
/// (floor(log2 |x|): a subnormal's too, -1074 for the smallest).
fn exponent(x: f64) -> i32 {
    let b = x.to_bits();
    let e = ((b >> 52) & 0x7ff) as i32;
    if e == 0 {
        -1074 + 63 - (b & ((1 << 52) - 1)).leading_zeros() as i32
    } else {
        e - 1023
    }
}

/// x * 2^e for e in 1..=2200 (exact: fprem's |b| scaled up to at most |a|'s magnitude).
fn scale2(mut x: f64, mut e: i32) -> f64 {
    // 2^960
    const STEP: f64 = f64::from_bits(0x7bf0_0000_0000_0000);
    while e > 960 {
        x *= STEP;
        e -= 960;
    }
    x * f64::from_bits(((e + 1023) as u64) << 52)
}

/// Reports a faked feature from below winapi (no silent stubs): winapi installs its faked
/// registry's `hit_dyn` (kind, area, what) at startup. Unset (tests, tools): logged only.
pub type FakedFn = fn(&'static str, &'static str, &str);
static FAKED: std::sync::OnceLock<FakedFn> = std::sync::OnceLock::new();

pub fn set_faked(f: FakedFn) {
    let _ = FAKED.set(f);
}

/// Supported MXCSR bits advertised by `fxsave` (offset 28): bits 0..15 except bit 6 (DAZ,
/// denormals-are-zero), matching Intel SDM vol. 2A FXSAVE/LDMXCSR.
pub const MXCSR_MASK: u32 = 0xffbf;

/// The bits 64-bit code can set: DAZ too, which every such processor has. It is kept, though the
/// arithmetic doesn't follow it.
#[cfg(feature = "x64")]
pub const MXCSR_MASK_LONG: u32 = 0xffff;

/// The mxcsr bits the running code can set.
fn mxcsr_mask(cpu: &crate::CPU) -> u32 {
    #[cfg(feature = "x64")]
    if cpu.long_mode() {
        return MXCSR_MASK_LONG;
    }
    let _ = cpu;
    MXCSR_MASK
}

/// MXCSR fields a program set that aren't modelled, each reported once (bit set: reported).
static MXCSR_IGNORED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Report unmodelled MXCSR fields set by `ldmxcsr` or `fxrstor`. `cpu.mxcsr` itself is stored
/// and returned by `stmxcsr`/`fxsave`, and the 32-bit interpreter honors its rounding control
/// on SSE integer conversions; compiled SSE arithmetic/conversions always round to nearest, and
/// FTZ (bit 15), DAZ (bit 6), and unmasked SSE exceptions (bits 7-12) are unmodelled. Each
/// non-default field is reported once through the faked registry (kind "flag", area "sse").
#[inline]
pub fn ldmxcsr(v: u32) {
    ldmxcsr_once(v, None, &MXCSR_IGNORED);
}

/// `ldmxcsr` for 64-bit code: the report names `at`, the instruction that loads `v`. A function
/// of ours that loads one for the program is to give the address it returns to; none does yet
/// (issue 3695).
#[cfg(feature = "x64")]
#[inline]
pub fn ldmxcsr_at(v: u32, at: u32) {
    ldmxcsr_once(v, Some(at), &MXCSR_IGNORED);
}

/// `ldmxcsr`, with the fields already reported in `reported` (a test has its own).
#[inline]
fn ldmxcsr_once(v: u32, at: Option<u32>, reported: &std::sync::atomic::AtomicU32) {
    if v & 0xffc0 != 0x1f80 {
        mxcsr_ignored(v, at, reported);
    }
}

#[cold]
#[inline(never)]
fn mxcsr_ignored(v: u32, at: Option<u32>, reported: &std::sync::atomic::AtomicU32) {
    use std::sync::atomic::Ordering::Relaxed;
    const FIELDS: [(u32, u32, &str); 4] = [
        (
            0x6000,
            0,
            "ldmxcsr rounding control other than nearest ignored",
        ),
        (0x8000, 0, "ldmxcsr FTZ (flush to zero) ignored"),
        (0x0040, 0, "ldmxcsr DAZ (denormals are zero) ignored"),
        (0x1f80, 0x1f80, "ldmxcsr unmasked SSE exception ignored"),
    ];
    for (mask, normal, what) in FIELDS {
        if v & mask == normal || reported.fetch_or(mask, Relaxed) & mask != 0 {
            continue;
        }
        if let Some(at) = at {
            // (They round by it, in the 64-bit interpreter.)
            let by = match mask {
                0x6000 => " by arithmetic, not by conversions to integers",
                _ => "",
            };
            let what = format!("{what}{by} (MXCSR {v:#06x} loaded at {at:#x})");
            match FAKED.get() {
                Some(f) => f("flag", "sse", &what),
                None => log::warn!("{what}"),
            }
            continue;
        }
        log::warn!("{what} (MXCSR {v:#06x})");
        if let Some(f) = FAKED.get() {
            f("flag", "sse", what);
        }
    }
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

    /// Expected values: this x86-64 host's x87 (fld m64 b, fld m64 a, fprem/fprem1, fnstsw,
    /// fstp m64; the status word's C0-C3 only).
    #[test]
    fn remainder_codes() {
        let c = |a: f64, b: f64, one: bool| {
            let (r, cc) = FPU::remainder(a, b, one);
            (r.to_bits(), cc)
        };
        // 7 / 2: quotient 3 (C3 and C1), remainder 1; fprem1 rounds to 4 (C0): -1.
        assert_eq!(c(7.0, 2.0, false), (0x3ff0_0000_0000_0000, 0x4200));
        assert_eq!(c(7.0, 2.0, true), (0xbff0_0000_0000_0000, 0x0100));
        // Quotient 2 (Q1): C3; fprem1 rounds 2.75 to 3.
        assert_eq!(c(-5.5, 2.0, false), (0xbff8_0000_0000_0000, 0x4000));
        assert_eq!(c(-5.5, 2.0, true), (0x3fe0_0000_0000_0000, 0x4200));
        // 15 / 1: quotient 15 (C0, C3, C1), +0.
        assert_eq!(c(15.0, 1.0, false), (0, 0x4300));
        // 2^64 / 3: the quotient's low bits past 2^53 (q = 6148914691236517205: C0, C1).
        assert_eq!(
            c(18446744073709551616.0, 3.0, false),
            (0x3ff0_0000_0000_0000, 0x0300)
        );
        // 2^63 / 3: fprem1 rounds up (q = 3074457345618258603, C3 C1).
        assert_eq!(
            c(9223372036854775808.0, 3.0, true),
            (0xbff0_0000_0000_0000, 0x4200)
        );
        // Exponent difference 995 >= 64: a partial remainder, C2 alone (N = 32 + 995 % 32).
        assert_eq!(c(1e300, 3.0, false), (0x7bdd_6700_0000_0000, 0x0400));
        assert_eq!(c(1e300, 3.0, true), (0x7bdd_6700_0000_0000, 0x0400));
        // 2^100 / 3: partial, 2^64 left.
        assert_eq!(
            c(1267650600228229401496703205376.0, 3.0, false),
            (0x43f0_0000_0000_0000, 0x0400)
        );
        // A double subnormal divisor: normal in 80 bits, exponent -1072, so partial.
        assert_eq!(
            c(1.0, f64::from_bits(3), false),
            (0x3cd0_0000_0000_0000, 0x0400)
        );
        // Both subnormal: complete, quotient 1 (C1); fprem1: 2 (C3), -5e-324.
        assert_eq!(c(f64::from_bits(5), f64::from_bits(3), false), (2, 0x0200));
        assert_eq!(
            c(f64::from_bits(5), f64::from_bits(3), true),
            (0x8000_0000_0000_0001, 0x4000)
        );
        // Signs: the remainder takes the dividend's; -0 stays -0.
        assert_eq!(c(-10.0, 4.0, false), (0xc000_0000_0000_0000, 0x4000));
        assert_eq!(c(7.0, -2.0, false), (0x3ff0_0000_0000_0000, 0x4200));
        assert_eq!(c(-0.0, 1.0, false), (0x8000_0000_0000_0000, 0));
        // Invalid: the default NaN; b infinite: a; a NaN: quiet; condition codes clear.
        assert_eq!(c(f64::INFINITY, 1.0, false), (0xfff8_0000_0000_0000, 0));
        assert_eq!(c(1.0, 0.0, true), (0xfff8_0000_0000_0000, 0));
        assert_eq!(c(0.0, 0.0, false), (0xfff8_0000_0000_0000, 0));
        assert_eq!(c(1.0, f64::INFINITY, false), (0x3ff0_0000_0000_0000, 0));
        assert_eq!(
            c(f64::from_bits(0x7ff0_0000_0000_0005), 1.0, false),
            (0x7ff8_0000_0000_0005, 0)
        );
        // Two NaNs: quieted first, then the larger significand (an SNaN beats a QNaN here).
        assert_eq!(
            c(
                f64::from_bits(0x7ff8_0000_0000_0001),
                f64::from_bits(0x7ff0_0000_0000_0005),
                false
            ),
            (0x7ff8_0000_0000_0005, 0)
        );
    }

    /// Expected values: this host's x87 (fld m64, fxam, fnstsw; C0-C3).
    #[test]
    fn examine_classes() {
        let c = |v: f64| FPU::examine(v);
        assert_eq!(c(1.5), 0x0400);
        assert_eq!(c(-1.5), 0x0600);
        assert_eq!(c(0.0), 0x4000);
        assert_eq!(c(-0.0), 0x4200);
        assert_eq!(c(f64::INFINITY), 0x0500);
        assert_eq!(c(f64::NEG_INFINITY), 0x0700);
        assert_eq!(c(f64::from_bits(0x7ff8_0000_0000_0001)), 0x0100);
        assert_eq!(c(f64::from_bits(0xfff4_0000_0000_0001)), 0x0300);
        // A double's subnormals are normal 80-bit values.
        assert_eq!(c(f64::from_bits(1)), 0x0400);
        assert_eq!(c(f64::from_bits(0x800f_ffff_ffff_ffff)), 0x0600);
        // Empty (fld, ffree st(0), fxam): C3|C0, C1 the stale contents' sign.
        assert_eq!(FPU::examine_empty(-1.0), 0x4300);
        assert_eq!(FPU::examine_empty(0.0), 0x4100);
        let mut fpu = FPU::default();
        fpu.st[0] = -2.0;
        assert_eq!(fpu.examine_st0(), 0x4300);
        fpu.push(-0.0);
        fpu.push(f64::from_bits(1));
        assert_eq!(fpu.examine_st0(), 0x0400);
        fpu.pop();
        assert_eq!(fpu.examine_st0(), 0x4200);
    }

    /// ldmxcsr of a mode we don't model reaches the faked registry, once per field.
    /// The interpreter's tests on other threads load such modes too: the reported fields and the hits
    /// are this test's own.
    #[test]
    fn ldmxcsr_reports_ignored_fields() {
        use std::sync::atomic::AtomicU32;
        thread_local!(static HITS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) });
        fn record(kind: &'static str, area: &'static str, what: &str) {
            HITS.with_borrow_mut(|h| h.push(format!("{kind} {area} {what}")));
        }
        set_faked(record);
        let reported = AtomicU32::new(0);
        let ldmxcsr = |v| ldmxcsr_once(v, None, &reported);
        ldmxcsr(0x1f80);
        ldmxcsr(0x1fbf); // exception flags only
        assert!(HITS.take().is_empty());
        ldmxcsr(0x9fc0); // FTZ and DAZ
        ldmxcsr(0x9fc0);
        ldmxcsr(0x7f80); // round toward zero
        ldmxcsr(0x1d80); // divide-by-zero unmasked
        ldmxcsr(0xff80);
        assert_eq!(
            HITS.take(),
            [
                "flag sse ldmxcsr FTZ (flush to zero) ignored",
                "flag sse ldmxcsr DAZ (denormals are zero) ignored",
                "flag sse ldmxcsr rounding control other than nearest ignored",
                "flag sse ldmxcsr unmasked SSE exception ignored",
            ]
        );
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
        if self.mmx_mode { 0 } else { self.st_top & 7 }
    }

    /// Physical register j holds a value.
    #[inline]
    fn valid(&self, j: usize) -> bool {
        if self.mmx_mode {
            true
        } else if self.ring {
            (self.occupied >> j) & 1 != 0
        } else {
            j >= self.st_top
        }
    }

    /// The full tag word (fnstenv/fnsave): two bits per physical register, 00 valid, 01 zero,
    /// 10 special (NaN, infinity), 11 empty.
    pub fn tag_word(&self) -> u16 {
        if self.mmx_mode {
            return 0;
        }
        (0..8).fold(0, |tw, j| {
            let tag = if !self.valid(j) {
                TAG_EMPTY
            } else if (self.mmx_dirty >> j) & 1 != 0 {
                0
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

    /// ST(k) as a state image stores it: an MMX-written slot emits `[mmj, 0xff, 0xff]` (Intel
    /// SDM Vol. 1 §9.6); a valid x87 slot emits its 80-bit float; an empty slot emits the
    /// aliasing MMX register with zero exponent/sign.
    fn image_reg(&self, mmx: &MMX, k: usize) -> [u8; 10] {
        let j = (self.top() + k) & 7;
        if (self.mmx_dirty >> j) & 1 != 0 {
            let mut b = [0u8; 10];
            b[..8].copy_from_slice(&mm_get(mmx, j).to_le_bytes());
            b[8..10].copy_from_slice(&[0xff, 0xff]);
            b
        } else if self.mmx_mode {
            let was_valid = if self.ring {
                (self.occupied >> j) & 1 != 0
            } else {
                j >= self.st_top
            };
            if was_valid {
                f64_to_f80(self.st[j])
            } else {
                let mut b = [0u8; 10];
                b[..8].copy_from_slice(&mm_get(mmx, j).to_le_bytes());
                b
            }
        } else if self.valid(j) {
            f64_to_f80(self.st[j])
        } else {
            let mut b = [0; 10];
            b[..8].copy_from_slice(&mm_get(mmx, j).to_le_bytes());
            b
        }
    }

    /// Take TOP and the valid registers from an image, preserving exact TOP and sparse tag
    /// masks across all 8 physical slots (collapsing back to linear mode whenever the restored
    /// state is representable as `st_top..8` or empty at TOP=0). `regs`: the image's registers
    /// in stack order (frstor, fxrstor), which also give the MMX registers; None keeps the
    /// registers' contents (fldenv).
    fn load_stack(
        &mut self,
        top: usize,
        valid: impl Fn(usize) -> bool,
        regs: Option<(&[[u8; 10]; 8], &mut MMX)>,
    ) {
        let top = top & 7;
        let mut occupied = 0u8;
        for j in 0..8 {
            if valid(j) {
                occupied |= 1u8 << j;
            }
        }
        if let Some((r, mmx)) = regs {
            for k in 0..8 {
                let j = (top + k) & 7;
                self.st[j] = f80_to_f64(r[k]);
                mm_set(mmx, j, u64::from_le_bytes(r[k][..8].try_into().unwrap()));
            }
        }
        self.st_top = top;
        self.occupied = occupied;
        self.ring = true;
        self.mmx_mode = false;
        self.mmx_dirty = 0;
        self.try_collapse_linear();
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
        self.set_control(control);
        self.cc = status & Status::all().bits();
        let top = (status >> 11 & 7) as usize;
        (top, tags)
    }

    /// fninit's state, which fnsave also leaves.
    pub fn init(&mut self) {
        self.set_control(0x037f);
        self.cc = 0;
        self.st_top = 8;
        self.occupied = 0;
        self.ring = false;
        self.mmx_mode = false;
        self.mmx_dirty = 0;
    }
}

impl crate::Context {
    fn write_bytes(&mut self, addr: u32, b: &[u8]) {
        if !cfg!(feature = "tso-atomic") && !b.is_empty() {
            crate::memory::tso_bulk_release();
        }
        for (i, &v) in b.iter().enumerate() {
            self.memory.write::<u8>(addr.wrapping_add(i as u32), v);
        }
    }

    fn read_bytes<const N: usize>(&self, addr: u32) -> [u8; N] {
        let out = std::array::from_fn(|i| self.memory.read::<u8>(addr.wrapping_add(i as u32)));
        if !cfg!(feature = "tso-atomic") && N != 0 {
            crate::memory::tso_bulk_acquire();
        }
        out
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

    /// fldenv: load the environment (28 bytes, or 14 when `!wide`). The registers keep their
    /// contents; TOP and the tags decide which are on the stack.
    pub fn fldenv(&mut self, addr: u32, wide: bool) {
        let mut b = [0u8; 28];
        if wide {
            b = self.read_bytes(addr);
        } else {
            b[..14].copy_from_slice(&self.read_bytes::<14>(addr));
        }
        let fpu = &mut self.cpu.fpu;
        let (top, tags) = fpu.load_env(&b, wide);
        fpu.load_stack(top, |j| tags >> (2 * j) & 3 != TAG_EMPTY, None);
    }

    /// fnsave/fsave: store the environment and ST(0)..ST(7) (108 bytes, or 94 with a 16-bit
    /// operand size), then reinitialize the FPU as fninit does.
    /// Writes the full image before mutating FPU state so a mid-save fault leaves state intact.
    pub fn fnsave(&mut self, addr: u32, wide: bool) {
        let env = if wide { 28 } else { 14 };
        if wide {
            let b = self.cpu.fpu.env_image();
            self.write_bytes(addr, &b);
        } else {
            let b = self.cpu.fpu.env_image16();
            self.write_bytes(addr, &b);
        }
        for k in 0..8 {
            let r = self.cpu.fpu.image_reg(&self.cpu.mmx, k);
            self.write_bytes(addr.wrapping_add((env + 10 * k) as u32), &r);
        }
        self.cpu.fpu.init();
    }

    /// fxsave: the 512-byte image of the x87, MMX and SSE state. Bytes 0..288 (0..416 in 64-bit
    /// code, with XMM8-15); the processor leaves the rest alone, and so do we. Stores
    /// `self.cpu.mxcsr` at offset 24, and the bits it can have at offset 28.
    pub fn fxsave(&mut self, addr: u32) {
        let fpu = &self.cpu.fpu;
        let mut b = [0u8; 416];
        b[0..2].copy_from_slice(&fpu.control.to_le_bytes());
        b[2..4].copy_from_slice(&fpu.status().to_le_bytes());
        b[4] = fpu.abridged_tags();
        // FOP, FIP, FCS, FDP, FDS: 0.
        b[24..28].copy_from_slice(&self.cpu.mxcsr.to_le_bytes());
        b[28..32].copy_from_slice(&mxcsr_mask(&self.cpu).to_le_bytes());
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

    /// fxrstor: load what fxsave stored, restoring `cpu.mxcsr` (masking reserved upper bits) and
    /// reporting unmodelled fields via `ldmxcsr`.
    pub fn fxrstor(&mut self, addr: u32) {
        let b: [u8; 416] = self.read_bytes(addr);
        let regs: [[u8; 10]; 8] =
            std::array::from_fn(|k| b[32 + 16 * k..][..10].try_into().unwrap());
        let cpu = &mut self.cpu;
        let (control, status, tags) = (get16(&b, 0), get16(&b, 2), b[4]);
        cpu.fpu.set_control(control);
        cpu.fpu.cc = status & Status::all().bits();
        let top = (status >> 11 & 7) as usize;
        cpu.fpu
            .load_stack(top, |j| tags >> j & 1 != 0, Some((&regs, &mut cpu.mmx)));
        let mxcsr = u32::from_le_bytes([b[24], b[25], b[26], b[27]]);
        cpu.mxcsr = mxcsr & mxcsr_mask(cpu);
        ldmxcsr(mxcsr);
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
        let mut b = [0u8; 28];
        if wide {
            b = self.read_bytes(addr);
        } else {
            b[..14].copy_from_slice(&self.read_bytes::<14>(addr));
        }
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

/// fxtract's (significand, exponent) of `x` (FPU::fxtract).
pub fn fxtract_parts(x: f64) -> (f64, f64) {
    if x == 0.0 {
        return (x, f64::NEG_INFINITY);
    }
    if x.is_nan() {
        return (x, x);
    }
    if x.is_infinite() {
        return (x, f64::INFINITY);
    }
    let bits = x.to_bits();
    let frac = (1u64 << 52) - 1;
    let (mut e, mut m) = (((bits >> 52) & 0x7ff) as i32, bits & frac);
    if e == 0 {
        // A subnormal: normalised, the leading one at bit 52.
        let sh = m.leading_zeros() - 11;
        m = (m << sh) & frac;
        e = 1 - sh as i32;
    }
    let sig = f64::from_bits(bits & (1 << 63) | 1023 << 52 | m);
    (sig, (e - 1023) as f64)
}

/// The packed BCD integer indefinite fbstp stores for NaN, infinity or out of range (Intel SDM
/// vol. 1 table 4-5).
const BCD_INDEFINITE: [u8; 10] = [0, 0, 0, 0, 0, 0, 0, 0xc0, 0xff, 0xff];

impl crate::Context {
    /// fbld: the 18-digit packed BCD integer at `addr` (low digit first, byte 9's bit 7 the
    /// sign) pushed, rounded to the model's double (Intel SDM vol. 2A FBLD).
    pub fn fbld(&mut self, addr: u32) {
        let b: [u8; 10] = self.read_bytes(addr);
        let mut n = 0u64;
        for k in (0..9).rev() {
            n = n * 100 + u64::from(b[k] >> 4) * 10 + u64::from(b[k] & 15);
        }
        let v = n as f64;
        self.cpu.fpu.push(if b[9] & 0x80 != 0 { -v } else { v });
    }

    /// fbstp: st(0) rounded by the control word, stored as an 18-digit packed BCD integer (the
    /// indefinite past 18 digits or for NaN and infinity), then popped (Intel SDM vol. 2A FBSTP).
    pub fn fbstp(&mut self, addr: u32) {
        let fpu = &self.cpu.fpu;
        let r = fpu.round(fpu.get(0));
        let b = if r.is_nan() || r.abs() >= 1e18 {
            BCD_INDEFINITE
        } else {
            let mut n = r.abs() as u64;
            let mut b = [0u8; 10];
            for x in &mut b[..9] {
                *x = (n % 10) as u8 | ((n / 10 % 10) as u8) << 4;
                n /= 100;
            }
            b[9] = if r.is_sign_negative() { 0x80 } else { 0 };
            b
        };
        self.write_bytes(addr, &b);
        self.cpu.fpu.pop();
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
            std::f64::consts::PI,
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
        // 16-bit fldenv reads exactly 14 bytes and must not touch byte 14+.
        let tail = ctx.memory.bytes.len() as u32 - 14;
        ctx.fnstenv(tail, false);
        ctx.cpu.fpu.init();
        ctx.fldenv(tail, false);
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

        // E6.1: frstor/fldenv/fxrstor preserve shifted TOP and sparse tag masks.
        let mut sparse = [0u8; 108];
        sparse[0..2].copy_from_slice(&0x037fu16.to_le_bytes()); // CW
        sparse[4..6].copy_from_slice(&(3u16 << 11).to_le_bytes()); // SW: TOP = 3
        sparse[8..10].copy_from_slice(&0xff3fu16.to_le_bytes()); // TW: only R3 valid (00)
        sparse[28..38].copy_from_slice(&f64_to_f80(1.0)); // ST(0) = R3 = 1.0
        for (i, &b) in sparse.iter().enumerate() {
            ctx.memory.write::<u8>(0x500 + i as u32, b);
        }
        ctx.frstor(0x500, true);
        assert!(ctx.cpu.fpu.ring);
        assert_eq!(ctx.cpu.fpu.status() & 0x3800, 3 << 11);
        assert_eq!(ctx.cpu.fpu.tag_word(), 0xff3f);
        assert_eq!(ctx.cpu.fpu.get(0), 1.0);
        assert_eq!(ctx.cpu.fpu.examine_st0(), 0x0400);
        // Empty slot ST(1) = R4 reads QNaN indefinite in ring mode.
        assert_eq!(ctx.cpu.fpu.get(1).to_bits(), FPU::QNAN_INDEF.to_bits());
        // fnstenv preserves TOP=3 and tag_word=0xff3f verbatim.
        ctx.fnstenv(0x600, true);
        assert_eq!(ctx.memory.read::<u16>(0x604), 3 << 11);
        assert_eq!(ctx.memory.read::<u16>(0x608), 0xff3f);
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
        // E7.3: fxsave/fxrstor round-trip guest MXCSR state.
        ctx.cpu.mxcsr = 0x7f80;
        ctx.fxsave(0x300);
        assert_eq!(ctx.memory.read::<u32>(0x300 + 24), 0x7f80);
        ctx.cpu.mxcsr = 0x1f80;
        ctx.fxrstor(0x300);
        assert_eq!(ctx.cpu.mxcsr, 0x7f80);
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
