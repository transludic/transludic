//! tc IR's SSE arithmetic is LLVM's own operation and nothing else (deusex-web issue 15: NaN
//! bits aren't kept): single and double add, subtract, multiply, divide and square root, scalar
//! and packed, and the conversions between the two widths. Each function here runs against the
//! interpreter from the harness's inputs (numbers, zeros of both signs, infinities, NaNs of
//! both kinds), where a NaN for a NaN is equal and everything else is compared bit for bit
//! (tests_tcexec_fns `Out::same`); its IR has one operation an instruction with no test of the
//! result and no x86-64 variant, and that is one machine instruction on x86-64 and in wasm.
//! Then what stays x86's because a NaN operand decides something other than a NaN's bits: min
//! and max, the compares and the conversions to integers are not `plain_fp`, so their runs are
//! compared bit for bit as before.

use iced_x86::code_asm::*;

use crate::llvm;
use crate::tests_exec::Asm;
use crate::tests_tcexec_asm::{host, tools, wasm};
use crate::tests_tcexec_fns::{CODE, Hooks, b, check_ir, fun, lower_leaf, plain_fp};

/// A function, the widths of its results that are LLVM's (`plain_fp`), its operations in
/// LLVM's text with how many of each, and its instructions on x86-64 and in wasm with how many
/// of each.
struct Form {
    name: &'static str,
    widths: u8,
    body: fn() -> Asm,
    ir: &'static [(&'static str, usize)],
    host: &'static [(&'static str, usize)],
    wasm: &'static [(&'static str, usize)],
}

fn forms() -> Vec<Form> {
    vec![
        Form {
            name: "scalar single",
            widths: 4,
            body: || {
                b(|a| {
                    a.movss(xmm0, dword_ptr(esi))?;
                    a.mulss(xmm0, dword_ptr(esi + 4))?;
                    a.sqrtss(xmm1, xmm0)?;
                    a.addss(xmm1, xmm0)?;
                    a.subss(xmm1, dword_ptr(esi + 8))?;
                    a.divss(xmm1, dword_ptr(esi + 12))?;
                    a.movss(dword_ptr(edi + 1), xmm1)?;
                    a.ret()
                })
            },
            ir: &[
                ("fmul float", 1),
                ("call float @llvm.sqrt.f32(", 1),
                ("fadd float", 1),
                ("fsub float", 1),
                ("fdiv float", 1),
            ],
            host: &[
                ("mulss", 1),
                ("sqrtss", 1),
                ("addss", 1),
                ("subss", 1),
                ("divss", 1),
            ],
            wasm: &[
                ("f32.mul", 1),
                ("f32.sqrt", 1),
                ("f32.add", 1),
                ("f32.sub", 1),
                ("f32.div", 1),
            ],
        },
        Form {
            name: "packed single",
            widths: 4,
            body: || {
                b(|a| {
                    a.movups(xmm0, xmmword_ptr(esi + 1))?;
                    a.mulps(xmm0, xmmword_ptr(esi + 16))?;
                    a.sqrtps(xmm1, xmm0)?;
                    a.addps(xmm1, xmm0)?;
                    a.subps(xmm1, xmmword_ptr(esi + 32))?;
                    a.divps(xmm1, xmmword_ptr(esi + 48))?;
                    a.movups(xmmword_ptr(edi + 3), xmm1)?;
                    a.ret()
                })
            },
            ir: &[
                ("fmul <4 x float>", 1),
                ("call <4 x float> @llvm.sqrt.v4f32(", 1),
                ("fadd <4 x float>", 1),
                ("fsub <4 x float>", 1),
                ("fdiv <4 x float>", 1),
            ],
            host: &[
                ("mulps", 1),
                ("sqrtps", 1),
                ("addps", 1),
                ("subps", 1),
                ("divps", 1),
            ],
            wasm: &[
                ("f32x4.mul", 1),
                ("f32x4.sqrt", 1),
                ("f32x4.add", 1),
                ("f32x4.sub", 1),
                ("f32x4.div", 1),
            ],
        },
        Form {
            name: "scalar double",
            widths: 8,
            body: || {
                b(|a| {
                    a.movsd_2(xmm0, qword_ptr(esi + 0x80))?;
                    a.mulsd(xmm0, qword_ptr(esi + 0x88))?;
                    a.sqrtsd(xmm1, xmm0)?;
                    a.addsd(xmm1, xmm0)?;
                    a.subsd(xmm1, qword_ptr(esi + 0x90))?;
                    a.divsd(xmm1, qword_ptr(esi + 0x98))?;
                    a.movsd_2(qword_ptr(edi + 1), xmm1)?;
                    a.ret()
                })
            },
            ir: &[
                ("fmul double", 1),
                ("call double @llvm.sqrt.f64(", 1),
                ("fadd double", 1),
                ("fsub double", 1),
                ("fdiv double", 1),
            ],
            host: &[
                ("mulsd", 1),
                ("sqrtsd", 1),
                ("addsd", 1),
                ("subsd", 1),
                ("divsd", 1),
            ],
            wasm: &[
                ("f64.mul", 1),
                ("f64.sqrt", 1),
                ("f64.add", 1),
                ("f64.sub", 1),
                ("f64.div", 1),
            ],
        },
        // Both doubles: the operation on each lane (ir::Sd::Arith, ArithHi).
        Form {
            name: "packed double",
            widths: 8,
            body: || {
                b(|a| {
                    a.movupd(xmm0, xmmword_ptr(esi + 0x80))?;
                    a.mulpd(xmm0, xmmword_ptr(esi + 0x90))?;
                    a.sqrtpd(xmm1, xmm0)?;
                    a.addpd(xmm1, xmm0)?;
                    a.subpd(xmm1, xmmword_ptr(esi + 0xa0))?;
                    a.divpd(xmm1, xmmword_ptr(esi + 0xb0))?;
                    a.movupd(xmmword_ptr(edi + 3), xmm1)?;
                    a.ret()
                })
            },
            ir: &[
                ("fmul double", 2),
                ("call double @llvm.sqrt.f64(", 2),
                ("fadd double", 2),
                ("fsub double", 2),
                ("fdiv double", 2),
            ],
            host: &[],
            wasm: &[],
        },
        Form {
            name: "between the widths",
            widths: 12,
            body: || {
                b(|a| {
                    a.cvtss2sd(xmm1, dword_ptr(esi + 4))?;
                    a.cvtsd2ss(xmm2, qword_ptr(esi + 0x88))?;
                    a.movss(dword_ptr(edi), xmm2)?;
                    a.movsd_2(qword_ptr(edi + 8), xmm1)?;
                    a.ret()
                })
            },
            ir: &[("fpext float", 1), ("fptrunc double", 1)],
            host: &[("cvtss2sd", 1), ("cvtsd2ss", 1)],
            wasm: &[("f64.promote_f32", 1), ("f32.demote_f64", 1)],
        },
        Form {
            name: "packed between the widths",
            widths: 12,
            body: || {
                b(|a| {
                    a.cvtps2pd(xmm1, xmm0)?;
                    a.cvtpd2ps(xmm2, xmmword_ptr(esi + 0x80))?;
                    a.movups(xmmword_ptr(edi), xmm2)?;
                    a.movups(xmmword_ptr(edi + 16), xmm1)?;
                    a.ret()
                })
            },
            ir: &[("fpext float", 2), ("fptrunc double", 2)],
            host: &[],
            wasm: &[],
        },
    ]
}

/// What a test of a NaN result, a choice of its bits or an x86-64-only form would leave in the
/// text.
const REPAIRS: [&str; 6] = [
    "@tcir_result",
    " asm \"",
    " select ",
    " fcmp ",
    "icmp ugt",
    "@llvm.x86.",
];

fn count(list: &[String], what: &str) -> usize {
    list.iter().filter(|m| *m == what).count()
}

/// How many of a listing's instructions test a value: on x86-64 (`host`) a compare of floats, a
/// conditional move, set or jump; in wasm an equality, a select or a conditional branch.
fn tests_of(list: &[String], host: bool) -> usize {
    let x86 = |m: &str| {
        ["ucomis", "comis", "cmov", "set"]
            .iter()
            .any(|p| m.starts_with(p))
            || (m.starts_with('j') && m != "jmp")
    };
    let wasm =
        |m: &str| m.ends_with(".ne") || m.ends_with(".eq") || m.ends_with("select") || m == "br_if";
    (list.iter())
        .filter(|m| if host { x86(m) } else { wasm(m) })
        .count()
}

#[test]
fn tc_sse_arithmetic_is_llvms() {
    let cases: Vec<_> = (forms().iter())
        .map(|f| fun(f.name, (f.body)(), vec![]))
        .collect();
    check_ir(
        "tc_sse_arithmetic_is_llvms",
        cases,
        32,
        &Hooks::none(),
        false,
        |ll| assert!(!ll.contains("@tcir_result") && !ll.contains(" asm \"")),
    );
    if !tools("tc_sse_arithmetic_is_llvms") {
        return;
    }
    // What a function's entry and return test, whatever its body: a leaf that copies an integer.
    let copy = lower_leaf(
        CODE,
        b(|a| {
            a.mov(eax, dword_ptr(esi))?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
    );
    assert_eq!(plain_fp(&copy), 0);
    let (ll, _) = llvm::module_tc_linked(
        &copy,
        &[(CODE, &copy)].into(),
        &|_| None,
        false,
        &Default::default(),
    );
    let frame = (
        tests_of(&host("copy", &ll), true),
        tests_of(&wasm("copy", &ll), false),
    );
    for f in forms() {
        let n = f.name;
        let region = lower_leaf(CODE, (f.body)());
        assert_eq!(plain_fp(&region), f.widths, "{n}");
        let (ll, variant) = llvm::module_tc_linked(
            &region,
            &[(CODE, &region)].into(),
            &|_| None,
            false,
            &Default::default(),
        );
        assert!(variant.is_none(), "{n}: an x86-64 variant");
        for (text, want) in f.ir {
            assert_eq!(ll.matches(text).count(), *want, "{n}: {text} in\n{ll}");
        }
        for text in REPAIRS {
            assert!(!ll.contains(text), "{n}: {text} in\n{ll}");
        }
        // No test of a result: no more compares, conditional moves and branches than the
        // function that only copies has.
        let got = host(n, &ll);
        for (m, want) in f.host {
            assert_eq!(count(&got, m), *want, "{n}: {m} in {got:?}");
        }
        assert_eq!(tests_of(&got, true), frame.0, "{n}: {got:?}");
        let got = wasm(n, &ll);
        for (m, want) in f.wasm {
            assert_eq!(count(&got, m), *want, "{n}: {m} in {got:?}");
        }
        assert_eq!(tests_of(&got, false), frame.1, "{n}: {got:?}");
    }
}

/// The forms a NaN operand decides: the second operand of min and max (a NaN in either, and
/// zeros of both signs), a compare's mask or flags, the integer a conversion gives.
fn decided() -> Vec<(&'static str, Asm)> {
    vec![
        (
            "min max single",
            b(|a| {
                a.movups(xmm0, xmmword_ptr(esi))?;
                a.movups(xmm1, xmmword_ptr(esi + 16))?;
                a.movaps(xmm2, xmm0)?;
                a.minps(xmm2, xmm1)?;
                a.maxps(xmm0, xmm1)?;
                a.minss(xmm3, xmm1)?;
                a.maxss(xmm4, dword_ptr(esi + 36))?;
                a.movups(xmmword_ptr(edi), xmm2)?;
                a.movups(xmmword_ptr(edi + 16), xmm0)?;
                a.ret()
            }),
        ),
        (
            "min max double",
            b(|a| {
                a.movupd(xmm0, xmmword_ptr(esi + 0x80))?;
                a.movupd(xmm1, xmmword_ptr(esi + 0x90))?;
                a.movapd(xmm2, xmm0)?;
                a.minpd(xmm2, xmm1)?;
                a.maxpd(xmm0, xmm1)?;
                a.minsd(xmm3, xmm1)?;
                a.maxsd(xmm4, qword_ptr(esi + 0xa8))?;
                a.movupd(xmmword_ptr(edi), xmm2)?;
                a.movupd(xmmword_ptr(edi + 16), xmm0)?;
                a.ret()
            }),
        ),
        (
            "compares",
            b(|a| {
                a.movups(xmm0, xmmword_ptr(esi))?;
                a.cmpps(xmm0, xmmword_ptr(esi + 16), 3)?;
                a.movss(xmm1, dword_ptr(esi + 4))?;
                a.cmpss(xmm1, dword_ptr(esi + 8), 4)?;
                a.xor(eax, eax)?;
                a.ucomiss(xmm2, dword_ptr(esi + 12))?;
                a.setp(al)?;
                a.setb(ah)?;
                a.xor(edx, edx)?;
                a.comisd(xmm3, qword_ptr(esi + 0x88))?;
                a.setp(dl)?;
                a.sete(dh)?;
                a.movups(xmmword_ptr(edi), xmm0)?;
                a.ret()
            }),
        ),
        (
            "to integers",
            b(|a| {
                a.cvttss2si(eax, dword_ptr(esi + 4))?;
                a.cvtss2si(ecx, dword_ptr(esi + 8))?;
                a.cvttsd2si(edx, qword_ptr(esi + 0x88))?;
                a.cvtsd2si(ebx, qword_ptr(esi + 0x90))?;
                a.cvttps2dq(xmm1, xmmword_ptr(esi + 16))?;
                a.cvtps2dq(xmm2, xmmword_ptr(esi + 32))?;
                a.ret()
            }),
        ),
    ]
}

#[test]
fn tc_nan_operands_still_decide() {
    for (name, body) in decided() {
        assert_eq!(plain_fp(&lower_leaf(CODE, body)), 0, "{name}");
    }
    let cases: Vec<_> = (decided().into_iter())
        .map(|(n, body)| fun(n, body, vec![]))
        .collect();
    check_ir(
        "tc_nan_operands_still_decide",
        cases,
        32,
        &Hooks::none(),
        false,
        |_| {},
    );
}

/// `Out::same`'s rule on its own: only a NaN against a NaN is excused, of a width the function's
/// own arithmetic gives, at any offset.
#[test]
fn any_nan_for_a_nan_only() {
    use crate::tests_tcexec_fns::first_apart;
    let s = |v: u32| v.to_le_bytes().to_vec();
    let d = |v: u64| v.to_le_bytes().to_vec();
    let (qnan, snan, neg) = (0x7fc0_0000u32, 0x7f80_0001u32, 0xffc0_1234u32);
    // Singles: two NaNs (quiet, signalling, another sign and payload) are the same.
    assert_eq!(first_apart(&s(qnan), &s(neg), 4), None);
    assert_eq!(first_apart(&s(snan), &s(qnan), 4), None);
    // Not without the function's say, and not for a function whose results are doubles.
    assert_eq!(first_apart(&s(qnan), &s(neg), 0), Some(0));
    assert_eq!(first_apart(&s(qnan), &s(neg), 8), Some(0));
    // A NaN against a number, an infinity or a zero; two numbers.
    assert_eq!(first_apart(&s(qnan), &s(0x7f80_0000), 4), Some(2));
    assert_eq!(first_apart(&s(1.0f32.to_bits()), &s(neg), 4), Some(0));
    assert_eq!(first_apart(&s(qnan), &s(0), 4), Some(2));
    let (x, y) = (1.0f32.to_bits(), 1.0f32.to_bits() + 1);
    assert_eq!(first_apart(&s(x), &s(y), 4), Some(0));
    // Doubles: two NaNs; a NaN against an infinity (whose upper half alone is a single's NaN)
    // or a number; and not for a function whose results are singles, whose halves both are
    // NaNs here only in the upper one.
    let (dq, dn) = (0x7ff8_0000_0000_0000u64, 0xfff0_0000_0000_0001u64);
    assert_eq!(first_apart(&d(dq), &d(dn), 8), None);
    assert_eq!(first_apart(&d(dq), &d(f64::INFINITY.to_bits()), 8), Some(6));
    assert_eq!(first_apart(&d(dq), &d(2.5f64.to_bits()), 8), Some(6));
    assert_eq!(first_apart(&d(dq), &d(dn), 4), Some(0));
    assert_eq!(first_apart(&d(dq), &d(dn), 12), None);
    // At an odd offset, with equal bytes around; the byte after it still counts.
    let around = |v: u32, last: u8| [vec![7, 7, 7], s(v), vec![last]].concat();
    assert_eq!(first_apart(&around(qnan, 9), &around(neg, 9), 4), None);
    assert_eq!(first_apart(&around(qnan, 9), &around(neg, 8), 4), Some(7));
    assert_eq!(first_apart(&around(qnan, 9), &around(x, 9), 4), Some(5));
}
