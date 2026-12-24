//! The SSE forms whose result a NaN operand or the operands' order decides stay x86's, in the
//! shape that is the instruction itself on x86-64 and the shortest sequence with its values
//! elsewhere: what llc writes for each, for x86-64, wasm32 and ARM64. Their values are
//! tests_tcexec_native's, against this processor.

use iced_x86::code_asm::*;

use crate::llvm;
use crate::tests_exec::Asm;
use crate::tests_tcexec_asm::{arm, host, tools, wasm};
use crate::tests_tcexec_fns::{CODE, b, lower_leaf};

/// A function, and for each target how many of an instruction (or of several, `|` between
/// them, where the compiler may turn a compare around) it becomes, and the prefixes of
/// instructions it has none of.
struct Shape {
    name: &'static str,
    body: fn() -> Asm,
    /// Whether x86-64 gets a module of its own.
    variant: bool,
    host: (&'static [(&'static str, usize)], &'static [&'static str]),
    wasm: (&'static [(&'static str, usize)], &'static [&'static str]),
    arm: (&'static [(&'static str, usize)], &'static [&'static str]),
}

/// What a test of the operands is on x86-64 when it isn't the instruction: a compare and a
/// conditional move.
const X86_TEST: &[&str] = &["ucomis", "comis", "cmov"];

fn check(shapes: &[Shape]) {
    let mut bad = Vec::new();
    for s in shapes {
        let n = s.name;
        let region = lower_leaf(CODE, (s.body)());
        let (ll, variant) = llvm::module_tc_linked(
            &region,
            &[(CODE, &region)].into(),
            &|_| None,
            false,
            &Default::default(),
        );
        if variant.is_some() != s.variant {
            bad.push(format!("{n}: an x86-64 module {}", variant.is_some()));
        }
        let x86 = variant.as_deref().unwrap_or(&ll);
        for (target, got, (counts, none)) in [
            ("x86-64", host(n, x86), s.host),
            ("wasm32", wasm(n, &ll), s.wasm),
            ("arm64", arm(n, &ll), s.arm),
        ] {
            for (m, want) in counts {
                let have = (got.iter())
                    .filter(|g| m.split('|').any(|m| m == *g))
                    .count();
                if have != *want {
                    bad.push(format!("{n}, {target}: {have} {m}, not {want}, in {got:?}"));
                }
            }
            for g in &got {
                if none.iter().any(|p| g.starts_with(p)) {
                    bad.push(format!("{n}, {target}: {g} in {got:?}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// min and max: one instruction on x86-64, whose own rule it is (the source when either
/// operand is a NaN or both are zeros); a compare and a select of floats on the others, which
/// have no min or max with that rule (wasm's packed pmin and pmax are it), and no select of
/// the integers that hold their bits.
#[test]
fn tc_min_max_is_the_instruction() {
    if !tools("tc_min_max_is_the_instruction") {
        return;
    }
    const WASM_INT: &[&str] = &["i32.select", "i64.select"];
    const ARM_INT: &[&str] = &["csel"];
    check(&[
        Shape {
            name: "minss",
            body: || {
                b(|a| {
                    a.movss(xmm0, dword_ptr(esi))?;
                    a.minss(xmm0, dword_ptr(esi + 4))?;
                    a.movss(dword_ptr(edi), xmm0)?;
                    a.ret()
                })
            },
            variant: false,
            host: (&[("minss", 1)], X86_TEST),
            wasm: (&[("f32.lt|f32.gt", 1), ("f32.select", 1)], WASM_INT),
            arm: (&[("fcmp", 1), ("fcsel", 1)], ARM_INT),
        },
        Shape {
            name: "maxss",
            body: || {
                b(|a| {
                    a.movss(xmm1, dword_ptr(esi))?;
                    a.movss(xmm2, dword_ptr(esi + 4))?;
                    a.maxss(xmm1, xmm2)?;
                    a.movss(dword_ptr(edi), xmm1)?;
                    a.ret()
                })
            },
            variant: false,
            host: (&[("maxss", 1)], X86_TEST),
            wasm: (&[("f32.lt|f32.gt", 1), ("f32.select", 1)], WASM_INT),
            arm: (&[("fcmp", 1), ("fcsel", 1)], ARM_INT),
        },
        Shape {
            name: "minsd",
            body: || {
                b(|a| {
                    a.movsd_2(xmm0, qword_ptr(esi))?;
                    a.minsd(xmm0, qword_ptr(esi + 8))?;
                    a.movsd_2(qword_ptr(edi), xmm0)?;
                    a.ret()
                })
            },
            variant: false,
            host: (&[("minsd", 1)], X86_TEST),
            wasm: (&[("f64.lt|f64.gt", 1), ("f64.select", 1)], WASM_INT),
            arm: (&[("fcmp", 1), ("fcsel", 1)], ARM_INT),
        },
        Shape {
            name: "maxsd",
            body: || {
                b(|a| {
                    a.movsd_2(xmm1, qword_ptr(esi))?;
                    a.movsd_2(xmm2, qword_ptr(esi + 8))?;
                    a.maxsd(xmm1, xmm2)?;
                    a.movsd_2(qword_ptr(edi), xmm1)?;
                    a.ret()
                })
            },
            variant: false,
            host: (&[("maxsd", 1)], X86_TEST),
            wasm: (&[("f64.lt|f64.gt", 1), ("f64.select", 1)], WASM_INT),
            arm: (&[("fcmp", 1), ("fcsel", 1)], ARM_INT),
        },
        Shape {
            name: "minps maxps",
            body: || {
                b(|a| {
                    a.movups(xmm0, xmmword_ptr(esi))?;
                    a.movups(xmm1, xmmword_ptr(esi + 16))?;
                    a.movaps(xmm2, xmm0)?;
                    a.minps(xmm2, xmm1)?;
                    a.maxps(xmm0, xmm1)?;
                    a.movups(xmmword_ptr(edi), xmm2)?;
                    a.movups(xmmword_ptr(edi + 16), xmm0)?;
                    a.ret()
                })
            },
            variant: false,
            host: (&[("minps", 1), ("maxps", 1)], X86_TEST),
            wasm: (&[("f32x4.pmin", 1), ("f32x4.pmax", 1)], WASM_INT),
            arm: (&[("fcmgt", 2)], ARM_INT),
        },
    ]);
}

/// The conversions to integers: the instruction on x86-64, in a module of its own, reading its
/// operand from memory where the original does; a saturating conversion, one compare and a
/// select on the others (after the rounding, for the forms that round to nearest), and no
/// detour of a single through a double.
#[test]
fn tc_to_integers_is_the_instruction() {
    if !tools("tc_to_integers_is_the_instruction") {
        return;
    }
    // Saturation by hand, a rounding call, a load before the conversion.
    const X86_LONG: &[&str] = &[
        "ucomis", "comis", "cmov", "max", "min", "call", "movss", "movsd",
    ];
    // The range test by hand: a packed compare and the mask's and, or.
    const X86_MASK: &[&str] = &[
        "pcmp", "cmpeq", "cmplt", "cmple", "cmpn", "cmpunord", "cmpord", "pand", "andp", "por",
        "orp",
    ];
    check(&[
        Shape {
            name: "cvttsd2si",
            body: || {
                b(|a| {
                    a.cvttsd2si(eax, qword_ptr(esi))?;
                    a.ret()
                })
            },
            variant: true,
            host: (&[("cvttsd2si", 1)], X86_LONG),
            wasm: (
                &[("i32.trunc_sat_f64_s", 1), ("f64.lt", 1), ("i32.select", 1)],
                &["f64.trunc", "f64.ge", "f64.nearest"],
            ),
            arm: (
                &[("fcvtzs", 1), ("fcmp", 1), ("csel", 1)],
                &["frint", "fccmp"],
            ),
        },
        Shape {
            name: "cvtsd2si",
            body: || {
                b(|a| {
                    a.cvtsd2si(ecx, qword_ptr(esi + 8))?;
                    a.ret()
                })
            },
            variant: true,
            host: (&[("cvtsd2si", 1)], X86_LONG),
            wasm: (
                &[
                    ("f64.nearest", 1),
                    ("i32.trunc_sat_f64_s", 1),
                    ("f64.lt", 1),
                    ("i32.select", 1),
                ],
                &["f64.ge"],
            ),
            arm: (
                &[("frintn", 1), ("fcvtzs", 1), ("fcmp", 1), ("csel", 1)],
                &["fccmp"],
            ),
        },
        Shape {
            name: "cvttss2si",
            body: || {
                b(|a| {
                    a.cvttss2si(eax, dword_ptr(esi))?;
                    a.ret()
                })
            },
            variant: true,
            host: (&[("cvttss2si", 1)], X86_LONG),
            wasm: (
                &[("i32.trunc_sat_f32_s", 1), ("f32.lt", 1), ("i32.select", 1)],
                &["i32.and", "i32.lt_u", "f64."],
            ),
            arm: (&[("fcvtzs", 1), ("fcmp", 1), ("csel", 1)], &["frint"]),
        },
        Shape {
            name: "cvtss2si",
            body: || {
                b(|a| {
                    a.cvtss2si(ecx, dword_ptr(esi + 4))?;
                    a.ret()
                })
            },
            variant: true,
            host: (&[("cvtss2si", 1)], X86_LONG),
            wasm: (
                &[
                    ("f32.nearest", 1),
                    ("i32.trunc_sat_f32_s", 1),
                    ("f32.lt", 1),
                    ("i32.select", 1),
                ],
                &["i32.and", "i32.lt_u", "f64."],
            ),
            arm: (
                &[("frintn", 1), ("fcvtzs", 1), ("fcmp", 1), ("csel", 1)],
                &[],
            ),
        },
        Shape {
            name: "cvttps2dq",
            body: || {
                b(|a| {
                    a.cvttps2dq(xmm0, xmmword_ptr(esi))?;
                    a.movups(xmmword_ptr(edi), xmm0)?;
                    a.ret()
                })
            },
            variant: true,
            host: (&[("cvttps2dq", 1)], X86_MASK),
            wasm: (
                &[
                    ("i32x4.trunc_sat_f32x4_s", 1),
                    ("f32x4.lt", 1),
                    ("v128.bitselect", 1),
                ],
                &["f64x2", "v128.and"],
            ),
            arm: (&[("fcvtzs", 1), ("fcmgt", 1)], &["frint", "fcvtl"]),
        },
        Shape {
            name: "cvtps2dq",
            body: || {
                b(|a| {
                    a.cvtps2dq(xmm0, xmmword_ptr(esi))?;
                    a.movups(xmmword_ptr(edi), xmm0)?;
                    a.ret()
                })
            },
            variant: true,
            host: (&[("cvtps2dq", 1)], X86_MASK),
            wasm: (
                &[
                    ("f32x4.nearest", 1),
                    ("i32x4.trunc_sat_f32x4_s", 1),
                    ("f32x4.lt", 1),
                    ("v128.bitselect", 1),
                ],
                &["f64x2", "v128.and"],
            ),
            arm: (&[("frintn", 1), ("fcvtzs", 1), ("fcmgt", 1)], &["fcvtl"]),
        },
    ]);
}
