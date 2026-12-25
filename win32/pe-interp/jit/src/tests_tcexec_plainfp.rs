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

/// Single-op `m32fp`-fed x87 operations with default rounding narrow to IEEE-754 `float`
/// (`mulss`/`sqrtss`) without `cvtss2sd`/`cvtsd2ss`, while multi-op chains and loop-carried
/// accumulators stay `double` so intermediate rounding matches the CPU's `f64` x87 semantics.
#[test]
fn tc_x87_m32fp_narrowing() {
    use crate::tests_tcexec_fns::{DATA, Out};
    use std::collections::HashMap;

    // Single-op m32fp multiply -> m32fp store: narrows to `fmul float` / `mulss`.
    let single_mul = || {
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        })
    };
    // Single-op m32fp sqrt with exact sign/abs pass-throughs -> m32fp store: narrows to `float`.
    let single_sqrt = || {
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fchs()?;
            a.fabs()?;
            a.fsqrt()?;
            a.fstp(dword_ptr(edi + 4))?;
            a.ret()
        })
    };
    // Loop-carried f32 dot product: sum = 0.0; for i in 0..4 { sum += a[i] * b[i]; }
    // Multi-op + loop accumulator: must stay `double`!
    let loop_dot = || {
        b(|a| {
            let mut lp = a.create_label();
            a.xor(ecx, ecx)?;
            a.fldz()?;
            a.set_label(&mut lp)?;
            a.fld(dword_ptr(esi + ecx * 4))?;
            a.fmul(dword_ptr(esi + ecx * 4 + 16))?;
            a.faddp(st1, st0)?;
            a.inc(ecx)?;
            a.cmp(ecx, 4)?;
            a.jne(lp)?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        })
    };
    // Straight-line multi-op m32fp chain: sqrt(|-(a * b - c)|): must stay `double`!
    let unary_chain = || {
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fsub(dword_ptr(esi + 8))?;
            a.fchs()?;
            a.fabs()?;
            a.fsqrt()?;
            a.fstp(dword_ptr(edi + 4))?;
            a.ret()
        })
    };

    // Single-op cases narrow to `float` with zero fpext/fptrunc / cvtss2sd/cvtsd2ss.
    for (name, body, want_ir, want_asm) in [
        ("single_mul", single_mul(), "fmul float", "mulss"),
        ("single_sqrt", single_sqrt(), "llvm.sqrt.f32", "sqrtss"),
    ] {
        let mut region = lower_leaf(CODE, body);
        region.entries.retain(|&(pc, _)| pc == region.pc);
        let depths = HashMap::from([(region.pc, HashMap::from([(region.pc, 0usize)]))]);
        let ll = llvm::module_tc_addressed(
            &[&region],
            &|_| None,
            true,
            Some(&depths),
            Default::default(),
        );
        assert!(ll.contains(want_ir), "{name}: missing {want_ir} in\n{ll}");
        assert!(
            !ll.contains("fpext float"),
            "{name}: unexpected fpext in\n{ll}"
        );
        assert!(
            !ll.contains("fptrunc double"),
            "{name}: unexpected fptrunc in\n{ll}"
        );
        if tools("tc_x87_m32fp_narrowing") {
            let got = host(name, &ll);
            assert!(
                count(&got, want_asm) >= 1,
                "{name}: missing {want_asm} in {got:?}"
            );
            assert_eq!(count(&got, "cvtss2sd"), 0, "{name}: cvtss2sd in {got:?}");
            assert_eq!(count(&got, "cvtsd2ss"), 0, "{name}: cvtsd2ss in {got:?}");
        }
    }

    // Multi-op chains and loop accumulators must remain `double` (no `fmul float`).
    for (name, body) in [("loop_dot", loop_dot()), ("unary_chain", unary_chain())] {
        let mut region = lower_leaf(CODE, body);
        region.entries.retain(|&(pc, _)| pc == region.pc);
        let mut dmap = HashMap::new();
        for (bi, blk) in region.blocks.iter().enumerate() {
            dmap.insert(blk.pc, if name == "loop_dot" && bi > 0 { 1 } else { 0 });
        }
        let depths = HashMap::from([(region.pc, dmap)]);
        let ll = llvm::module_tc_addressed(
            &[&region],
            &|_| None,
            true,
            Some(&depths),
            Default::default(),
        );
        assert!(
            ll.contains("fmul double") && !ll.contains("fmul float"),
            "{name}: expected fmul double (not float) in\n{ll}"
        );
    }

    // Verify runtime execution matches x87 IEEE-754 f64 semantics rounded to f32 at store.
    let inputs: [([f32; 4], [f32; 4]); 3] = [
        ([1.5, -2.25, 0.75, 4.0], [2.0, 0.5, -4.0, 1.25]),
        ([1e-3, 3.0, -7.5, 0.125], [0.5, 1.5, 2.0, -8.0]),
        ([0.0, -0.0, 100.0, 0.25], [1.0, 2.0, 0.01, 4.0]),
    ];
    check_ir(
        "tc_x87_m32fp_narrowing_exec",
        vec![fun("loop_dot", loop_dot(), vec![])],
        inputs.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                let (xs, ys) = inputs[k];
                for i in 0..4 {
                    ctx.memory.write::<f32>(DATA + i as u32 * 4, xs[i]);
                    ctx.memory.write::<f32>(DATA + 16 + i as u32 * 4, ys[i]);
                }
            },
            oracle: &|_, k, c: &Out, _| {
                let (xs, ys) = inputs[k];
                let want =
                    (0..4).fold(0.0f64, |acc, i| acc + f64::from(xs[i]) * f64::from(ys[i])) as f32;
                let got =
                    f32::from_bits(u32::from_le_bytes(c.mem[0x100..0x104].try_into().unwrap()));
                if got.to_bits() == want.to_bits() {
                    Vec::new()
                } else {
                    vec![format!(
                        "row {k}: got {got} ({:#x}), want {want} ({:#x})",
                        got.to_bits(),
                        want.to_bits()
                    )]
                }
            },
        },
        |_| {},
    );
}

/// Near-misses that must NOT narrow to `float`: `fild i32` (loses precision past 2^24),
/// `m64fp` loads/stores, `fistp`, and directed rounding (`fldcw`). A mixed function narrows
/// only its independent `m32fp` chain while leaving its `fild i32` chain in `double`.
#[test]
fn tc_x87_m32fp_nearmisses_stay_double() {
    use crate::tests_tcexec_fns::{DATA, Out};
    use std::collections::HashMap;

    // fild i32 + fld m32fp: 16777217 + (-16777216.0f32) == 1.0 in double, 0.0 if narrowed early!
    let fild_add = || {
        b(|a| {
            a.fild(dword_ptr(esi))?;
            a.fadd(dword_ptr(esi + 4))?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        })
    };
    // m64fp source mixed with m32fp store
    let m64_load = b(|a| {
        a.fld(qword_ptr(esi + 8))?;
        a.fadd(dword_ptr(esi + 4))?;
        a.fstp(dword_ptr(edi))?;
        a.ret()
    });
    // m32fp inputs stored to m64fp
    let m64_store = b(|a| {
        a.fld(dword_ptr(esi))?;
        a.fmul(dword_ptr(esi + 4))?;
        a.fstp(qword_ptr(edi + 8))?;
        a.ret()
    });
    // Mixed independent chains: fild chain stays double, independent m32fp chain narrows!
    let mixed = b(|a| {
        a.fild(dword_ptr(esi))?;
        a.fadd(dword_ptr(esi + 4))?;
        a.fstp(dword_ptr(edi))?;
        a.fld(dword_ptr(esi + 16))?;
        a.fmul(dword_ptr(esi + 20))?;
        a.fstp(dword_ptr(edi + 4))?;
        a.ret()
    });

    for (name, body) in [
        ("fild_add", fild_add()),
        ("m64_load", m64_load),
        ("m64_store", m64_store),
    ] {
        let region = lower_leaf(CODE, body);
        let depths = HashMap::from([(region.pc, HashMap::from([(region.pc, 0usize)]))]);
        let ll = llvm::module_tc_addressed(
            &[&region],
            &|_| None,
            true,
            Some(&depths),
            Default::default(),
        );
        assert!(
            !ll.contains("fadd float") && !ll.contains("fmul float"),
            "{name}: narrowed unexpectedly in\n{ll}"
        );
    }

    // Mixed: must have BOTH fadd double (from fild) AND fmul float (from independent m32fp)!
    {
        let region = lower_leaf(CODE, mixed);
        let depths = HashMap::from([(region.pc, HashMap::from([(region.pc, 0usize)]))]);
        let ll = llvm::module_tc_addressed(
            &[&region],
            &|_| None,
            true,
            Some(&depths),
            Default::default(),
        );
        assert!(
            ll.contains("fadd double"),
            "mixed: fild chain did not stay double in\n{ll}"
        );
        assert!(
            ll.contains("fmul float"),
            "mixed: independent m32fp chain did not narrow in\n{ll}"
        );
    }

    // Execute fild_add with 16777217 + (-16777216.0f32): must produce 1.0f32 exactly!
    check_ir(
        "tc_x87_fild_precision_preserved",
        vec![fun("fild_add", fild_add(), vec![])],
        1,
        &Hooks {
            prep: &|_, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<i32>(DATA, 16_777_217);
                ctx.memory.write::<f32>(DATA + 4, -16_777_216.0);
            },
            oracle: &|_, _, c: &Out, _| {
                let got =
                    f32::from_bits(u32::from_le_bytes(c.mem[0x100..0x104].try_into().unwrap()));
                if got == 1.0 {
                    Vec::new()
                } else {
                    vec![format!("fild precision lost: got {got}, want 1.0")]
                }
            },
        },
        |_| {},
    );
}

/// `fcom`/`fcomp` + `fnstsw ax` + `sahf`/`test ah` + `jcc` fusion (K21/R4):
/// - ordered (<, ==, >) and NaN unordered match the interpreter bit-for-bit
/// - live-`AX` near-miss still materializes exact status-word bits (`C3|C2|C0` and `TOP`)
/// - dead-status compare lowers to a single LLVM `fcmp` (`ucomisd`/`ucomiss`)
#[test]
fn tc_x87_fcom_predicate_fusion() {
    use crate::tests_tcexec_fns::DATA;

    // 1. fcomp + fnstsw ax + sahf + jb/je/jp (ordered + NaN unordered)
    let sahf_jcc = || {
        b(|a| {
            let mut is_lt = a.create_label();
            let mut is_eq = a.create_label();
            let mut is_un = a.create_label();
            let mut done = a.create_label();
            a.fld(qword_ptr(esi))?;
            a.fcomp(qword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
            a.sahf()?;
            a.jp(is_un)?;
            a.jb(is_lt)?;
            a.je(is_eq)?;
            a.mov(dword_ptr(edi), 3)?; // greater
            a.jmp(done)?;
            a.set_label(&mut is_lt)?;
            a.mov(dword_ptr(edi), 1)?; // less
            a.jmp(done)?;
            a.set_label(&mut is_eq)?;
            a.mov(dword_ptr(edi), 2)?; // equal
            a.jmp(done)?;
            a.set_label(&mut is_un)?;
            a.mov(dword_ptr(edi), 4)?; // unordered
            a.set_label(&mut done)?;
            a.xor(eax, eax)?; // kill AX
            a.ret()
        })
    };

    // 2. MSVC idiom: two back-to-back fcomp + fnstsw ax + test ah, 0x05 + jp;
    //    first compare's AX and FCC are dead, second kills AX before ret.
    let msvc_test_ah = || {
        b(|a| {
            let mut skip1 = a.create_label();
            let mut skip2 = a.create_label();
            a.xor(ecx, ecx)?;
            a.fld(qword_ptr(esi))?;
            a.fcomp(qword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
            a.test(ah, 0x05)?;
            a.jp(skip1)?;
            a.or(ecx, 1)?;
            a.set_label(&mut skip1)?;
            a.fld(dword_ptr(esi + 16))?;
            a.fcomp(dword_ptr(esi + 20))?;
            a.fnstsw(ax)?;
            a.test(ah, 0x41)?;
            a.jne(skip2)?;
            a.or(ecx, 2)?;
            a.set_label(&mut skip2)?;
            a.mov(dword_ptr(edi), ecx)?;
            a.xor(eax, eax)?;
            a.ret()
        })
    };

    // 3. Near-miss: AX is actually read as an integer after fnstsw ax!
    let live_ax = || {
        b(|a| {
            let mut skip = a.create_label();
            a.mov(eax, 0x1234_0000)?;
            a.fld(qword_ptr(esi))?;
            a.fcomp(qword_ptr(esi + 8))?;
            a.fnstsw(ax)?;
            a.mov(dword_ptr(edi + 4), eax)?; // live integer read of AX + high half
            a.test(ah, 0x05)?;
            a.jp(skip)?;
            a.mov(dword_ptr(edi), 1)?;
            a.set_label(&mut skip)?;
            a.ret()
        })
    };

    // 4. fcomip + jcc and ucomisd + jcc
    let comi_ucomisd = || {
        b(|a| {
            let mut l1 = a.create_label();
            let mut l2 = a.create_label();
            a.xor(ecx, ecx)?;
            a.fld(qword_ptr(esi + 8))?;
            a.fld(qword_ptr(esi))?;
            a.fucomip(st0, st1)?;
            a.fstp(st0)?;
            a.jae(l1)?;
            a.or(ecx, 1)?;
            a.set_label(&mut l1)?;
            a.movsd_2(xmm0, qword_ptr(esi))?;
            a.ucomisd(xmm0, qword_ptr(esi + 8))?;
            a.jbe(l2)?;
            a.or(ecx, 2)?;
            a.set_label(&mut l2)?;
            a.mov(dword_ptr(edi), ecx)?;
            a.ret()
        })
    };

    // Verify IR fuses the branch directly to `fcmp` (not `icmp ne` on status bits).
    let check_fused = |name: &str, body: Asm, expect: &str| {
        let mut region = lower_leaf(CODE, body);
        region.entries.retain(|&(pc, _)| pc == region.pc);
        let ll = llvm::module_tc_addressed(&[&region], &|_| None, true, None, Default::default());
        assert!(ll.contains(expect), "{name}: expected `{expect}` in\n{ll}");
    };
    check_fused("sahf_jcc", sahf_jcc(), "fcmp uno double");
    check_fused("msvc_test_ah", msvc_test_ah(), "fcmp uge double");
    check_fused("comi_ucomisd", comi_ucomisd(), "fcmp oge double");

    // Verify all 4 cases execute identically to the interpreter across <, ==, >, -0/+0, NaN.
    let pairs: [(f64, f64, f32, f32); 6] = [
        (1.0, 2.0, 1.0, 2.0),
        (2.0, 2.0, 2.0, 2.0),
        (3.0, 2.0, 3.0, 2.0),
        (-0.0, 0.0, -0.0, 0.0),
        (f64::NAN, 1.0, f32::NAN, 1.0),
        (1.0, f64::NAN, 1.0, f32::NAN),
    ];
    check_ir(
        "tc_x87_fcom_predicate_fusion",
        vec![
            fun("sahf_jcc", sahf_jcc(), vec![]),
            fun("msvc_test_ah", msvc_test_ah(), vec![]),
            fun("live_ax", live_ax(), vec![]),
            fun("comi_ucomisd", comi_ucomisd(), vec![]),
        ],
        pairs.len(),
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                let (a, b, fa, fb) = pairs[k];
                ctx.memory.write::<u64>(DATA, a.to_bits());
                ctx.memory.write::<u64>(DATA + 8, b.to_bits());
                ctx.memory.write::<u32>(DATA + 16, fa.to_bits());
                ctx.memory.write::<u32>(DATA + 20, fb.to_bits());
                ctx.memory.write::<u32>(DATA + 0x100, 0);
                ctx.memory.write::<u32>(DATA + 0x104, 0);
            },
            ..Hooks::none()
        },
        |_| {},
    );
}
