//! FPU::remainder (fprem, fprem1) and FPU::examine (fxam) against this x86-64 host's x87, the
//! hardware oracle, over special operands and random ones (every exponent pair, double
//! subnormals, exact multiples, NaNs): the result bits and C0-C3 must be the CPU's. x87_fns.rs's
//! f2xm1 and fscale against it too (deusex-web issue 3112).

use std::arch::asm;

use crate::fpu::FPU;

/// fninit, fld b, fld a, fprem or fprem1: st(0)'s bits and the status word's C0-C3.
fn native_prem(a: f64, b: f64, one: bool) -> (u64, u16) {
    let (mut r, mut sw) = (0f64, 0u16);
    // SAFETY: the x87 stack is empty before (fninit) and after (two pops); fninit's control
    // word is the default 0x37f the host runs with.
    unsafe {
        if one {
            asm!("fninit", "fld qword ptr [{b}]", "fld qword ptr [{a}]", "fprem1",
                "fnstsw word ptr [{s}]", "fstp qword ptr [{r}]", "fstp st(0)",
                a = in(reg) &a, b = in(reg) &b, r = in(reg) &mut r, s = in(reg) &mut sw);
        } else {
            asm!("fninit", "fld qword ptr [{b}]", "fld qword ptr [{a}]", "fprem",
                "fnstsw word ptr [{s}]", "fstp qword ptr [{r}]", "fstp st(0)",
                a = in(reg) &a, b = in(reg) &b, r = in(reg) &mut r, s = in(reg) &mut sw);
        }
    }
    (r.to_bits(), sw & 0x4700)
}

/// fninit, fld v, fxam: C0-C3.
fn native_xam(v: f64) -> u16 {
    let mut sw = 0u16;
    // SAFETY: as native_prem; one push, one pop.
    unsafe {
        asm!("fninit", "fld qword ptr [{v}]", "fxam", "fnstsw word ptr [{s}]", "fstp st(0)",
            v = in(reg) &v, s = in(reg) &mut sw);
    }
    sw & 0x4700
}

/// fninit, fld v, ffree st(0) (empty, v stale in it), fxam: C0-C3.
fn native_xam_empty(v: f64) -> u16 {
    let mut sw = 0u16;
    // SAFETY: as native_prem; ffree empties the pushed register, fincstp restores top.
    unsafe {
        asm!("fninit", "fld qword ptr [{v}]", "ffree st(0)", "fxam", "fnstsw word ptr [{s}]",
            "fincstp", "fninit", v = in(reg) &v, s = in(reg) &mut sw);
    }
    sw & 0x4700
}

const SPECIAL: [u64; 26] = [
    0x0000_0000_0000_0000,
    0x8000_0000_0000_0000,
    0x3ff0_0000_0000_0000,
    0xbff0_0000_0000_0000,
    0x4008_0000_0000_0000,
    0x3fe0_0000_0000_0000,
    0x401c_0000_0000_0000,
    0x4018_0000_0000_0000,
    0x7ff0_0000_0000_0000,
    0xfff0_0000_0000_0000,
    0x7ff8_0000_0000_0001,
    0xfffc_0000_0000_0000,
    0x7ff0_0000_0000_0005,
    0xfff8_0000_0000_0005,
    0x7ff4_0000_0000_0001,
    0xfff0_0000_0000_0001,
    0xfff8_0000_0000_0001,
    0x7ff8_0000_0000_0000,
    0x0000_0000_0000_0001,
    0x800f_ffff_ffff_ffff,
    0x7fef_ffff_ffff_ffff,
    0x0010_0000_0000_0000,
    0x43e0_0000_0000_0000,
    0x43f0_0000_0000_0000,
    0x7e37_e43c_8800_759c,
    0x0000_0000_0000_0003,
];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// A double with a random sign and significand, its biased exponent within `span` of
    /// 1023, sometimes a subnormal; significands often short (exact quotients happen).
    fn double(&mut self, span: u64) -> f64 {
        if self.next() % 10 == 0 {
            let s = 12 + self.next() % 50;
            return f64::from_bits(self.next() >> s);
        }
        let e = (1023 + self.next() % span)
            .saturating_sub(span / 2)
            .clamp(1, 2046);
        let sh = self.next() % 53;
        let m = self.next() >> 12 >> sh;
        let sign = self.next() & 1;
        f64::from_bits(sign << 63 | e << 52 | m)
    }
}

fn check_prem(a: f64, b: f64, bad: &mut Vec<String>) {
    for one in [false, true] {
        let (r, cc) = FPU::remainder(a, b, one);
        let want = native_prem(a, b, one);
        if (r.to_bits(), cc) != want && bad.len() < 20 {
            bad.push(format!(
                "fprem{} {:#018x} {:#018x}: {:#018x} {cc:#06x}, native {:#018x} {:#06x}",
                if one { "1" } else { "" },
                a.to_bits(),
                b.to_bits(),
                r.to_bits(),
                want.0,
                want.1
            ));
        }
    }
}

#[test]
fn remainder_matches_native() {
    let mut bad = Vec::new();
    for &a in &SPECIAL {
        for &b in &SPECIAL {
            check_prem(f64::from_bits(a), f64::from_bits(b), &mut bad);
        }
    }
    let mut g = Rng(0x9e37_79b9_7f4a_7c15);
    for k in 0..60_000 {
        // Exponent differences around 64 half the time, any the other half.
        let span = if k % 2 == 0 { 140 } else { 2000 };
        let b = g.double(span);
        let a = if g.next() % 7 == 0 {
            (g.next() % 1000) as f64 * b * if g.next() & 1 == 0 { 0.5 } else { 1.0 }
        } else {
            g.double(span)
        };
        check_prem(a, b, &mut bad);
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn examine_matches_native() {
    let mut g = Rng(0x2545_f491_4f6c_dd1d);
    let vals = SPECIAL
        .iter()
        .map(|&b| f64::from_bits(b))
        .chain((0..2000).map(|_| g.double(2100)));
    for v in vals {
        assert_eq!(FPU::examine(v), native_xam(v), "fxam {:#018x}", v.to_bits());
        assert_eq!(
            FPU::examine_empty(v),
            native_xam_empty(v),
            "fxam empty, stale {:#018x}",
            v.to_bits()
        );
    }
}

/// fninit, fld x, f2xm1, fstp.
fn native_f2xm1(x: f64) -> f64 {
    let mut r = 0f64;
    // SAFETY: as native_prem; one push, one pop.
    unsafe {
        asm!("fninit", "fld qword ptr [{x}]", "f2xm1", "fstp qword ptr [{r}]",
            x = in(reg) &x, r = in(reg) &mut r);
    }
    r
}

/// fninit, fld y, fld x, fscale, fstp.
fn native_fscale(x: f64, y: f64) -> f64 {
    let mut r = 0f64;
    // SAFETY: as native_prem.
    unsafe {
        asm!("fninit", "fld qword ptr [{y}]", "fld qword ptr [{x}]", "fscale",
            "fstp qword ptr [{r}]", "fstp st(0)",
            x = in(reg) &x, y = in(reg) &y, r = in(reg) &mut r);
    }
    r
}

/// Issue 3112: exp2(x) - 1 was 1,002 ulp off at 0.001, 0 below 1e-17 and +0 for -0.
#[test]
fn f2xm1_matches_native() {
    for x in [
        0.5f64, 0.1, 0.01, 1e-3, 1e-5, 1e-10, 1e-17, 1e-300, 1.0, 0.0,
    ] {
        for x in [x, -x] {
            let (got, want) = (crate::x87_fns::f2xm1(x), native_f2xm1(x));
            assert!(
                got.is_sign_negative() == want.is_sign_negative()
                    && got.to_bits().abs_diff(want.to_bits()) <= 1,
                "f2xm1 {x:e}: {got:e}, native {want:e}"
            );
        }
    }
}

/// Issue 3112: st(0) * 2^st(1) through a power that overflows or underflows on its own, though
/// the product doesn't.
#[test]
fn fscale_matches_native() {
    const X: [f64; 13] = [
        0.0,
        1.0,
        1.5,
        1e-300,
        1e300,
        1.7e308,
        f64::MIN_POSITIVE,
        5e-324,
        // Subnormal results that a second rounding would change.
        1.000_000_000_000_000_2,
        1.499_999_999_999_999_8,
        1.999_999_999_999_999_8,
        f64::INFINITY,
        f64::NAN,
    ];
    let ys = (-2200i32..=2200).map(f64::from).chain([
        0.9,
        -0.9,
        1023.9,
        -1022.9,
        1e10,
        -1e10,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
    ]);
    let mut bad = Vec::new();
    for y in ys {
        for x in X.into_iter().flat_map(|x| [x, -x]) {
            let (got, want) = (crate::x87_fns::fscale(x, y), native_fscale(x, y));
            if !(got.to_bits() == want.to_bits() || got.is_nan() && want.is_nan()) {
                bad.push(format!("fscale {x:e} by {y}: {got:e}, native {want:e}"));
            }
        }
    }
    bad.truncate(20);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
