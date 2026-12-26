//! Vector registers as arguments and results of a call through a pointer. A 32-bit Windows
//! compiler hands them over so whatever the call goes through: the first three `__m128`
//! arguments in xmm0-2 and the result in xmm0, `__m64` in mm0-2 and mm0, a `__vectorcall`
//! float in xmm0. The module is linked with the facts tc has (facts_words.rs), and only what the
//! program stores in memory is compared: what a register nobody reads holds may differ.
//!
//! Each case runs with the callee predicted at the call (its body is called) and without (the
//! runtime takes the call, and here the interpreter runs the callee).

use crate::facts::{self, Callers};
use crate::ir::{Op, Region};
use crate::llvm;
use crate::tests_exec::Asm;
use crate::tests_tcexec_body::{Linked, at, link_regions};
use crate::tests_tcexec_fns::{CODE, DATA, DONE, b, init, install_leaf, interp_until};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::{BTreeSet, HashMap};

/// Where the caller finds the callee's address, and what the case stores (`edi`).
const POINTER: u32 = DATA + 0xc0;
const OUT: u32 = DATA + 0x100;

/// `funs` at `at(k)`, with the facts of the whole module. Function 0 is called by code
/// outside; a pointer can hold the address of those in `open`.
fn linked(name: &str, funs: Vec<Asm>, open: &[u32], predicted: bool) -> Option<Linked> {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions: Vec<Region> = (0..)
        .zip(funs)
        .map(|(k, f)| install_leaf(&mut ctx, at(k), f))
        .collect();
    let refs: Vec<&Region> = regions.iter().collect();
    let facts = facts::analyze(&refs, crate::tests_facts::STRICT, &|_| None);
    let callers = Callers {
        open: &|pc| open.contains(&pc),
        direct: &[CODE].into(),
        indirect: 0,
        whole: &|_| None,
    };
    let lanes = facts::lanes::analyze(&refs, &facts, &callers);
    let hints: HashMap<u32, Vec<u32>> = (regions.iter().flat_map(|r| &r.blocks))
        .filter_map(|b| match b.ops.last() {
            Some(Op::Call(c)) => Some((c.exit.at, vec![at(1)])),
            _ => None,
        })
        .collect();
    link_regions(
        name,
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.words = Some(lanes.into_iter().map(|(pc, f)| (pc, f.words)).collect());
            if predicted {
                plan.bind_profile(&regions, &hints, |_| true);
            }
        },
    )
}

/// What `caller` stores, compiled and interpreted, must be the same.
fn check(name: &str, caller: fn() -> Asm, callee: fn() -> Asm) {
    let _serial = crate::tests_exec::serial();
    let mut bad = Vec::new();
    for predicted in [true, false] {
        let Some(mut l) = linked(name, vec![caller(), callee()], &[at(1)], predicted) else {
            return;
        };
        let body = format!("@tr_{:x}(", at(1));
        assert_eq!(l.text[0].contains(&body), predicted, "{}", l.text[0]);
        let reset = |ctx: &mut Context| {
            init(ctx, 2);
            (ctx.depth, ctx.unwinding) = (2, false);
            ctx.memory.write::<u32>(POINTER, at(1));
            for k in 0..16 {
                ctx.memory.write::<f32>(DATA + 4 * k, 1.5 + k as f32);
                ctx.memory.write::<u32>(OUT + 4 * k, 0);
            }
            // Nothing the case computes.
            ctx.cpu64
                .xmm
                .fill(0x7777_7777_6666_6666_5555_5555_4444_4444);
            let m = &mut ctx.cpu.mmx;
            (m.mm0, m.mm1) = (0x3333_3333_2222_2222, 0x1111_1111_0000_0001);
        };
        let stored = |ctx: &Context| -> Vec<u32> {
            (0..16)
                .map(|k| ctx.memory.read::<u32>(OUT + 4 * k))
                .collect()
        };
        reset(&mut l.ctx);
        let end = interp_until(&mut l.ctx, CODE, 1000, Some(DONE)).unwrap();
        let want = (end, stored(&l.ctx));
        reset(&mut l.ctx);
        let end = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
        let got = (end, stored(&l.ctx));
        if got != want {
            bad.push(format!(
                "predicted {predicted}: {got:x?}, interpreter {want:x?}"
            ));
        }
    }
    assert!(bad.is_empty(), "{name}:\n{}", bad.join("\n"));
}

/// `float __vectorcall f()`, or the C runtime's `__libm_sse2_*`: the caller uses the float.
#[test]
fn a_float_returned() {
    check(
        "vecptr_float",
        || {
            b(|a| {
                a.call(dword_ptr(POINTER))?;
                a.addss(xmm0, dword_ptr(esi))?;
                a.movss(dword_ptr(edi), xmm0)?;
                a.ret()
            })
        },
        || {
            b(|a| {
                a.movss(xmm0, dword_ptr(esi + 8))?;
                a.ret()
            })
        },
    );
}

/// `__m128 f()`: the caller stores the vector.
#[test]
fn a_vector_returned() {
    check(
        "vecptr_vector",
        || {
            b(|a| {
                a.call(dword_ptr(POINTER))?;
                a.movups(xmmword_ptr(edi), xmm0)?;
                a.ret()
            })
        },
        || {
            b(|a| {
                a.movups(xmm0, xmmword_ptr(esi))?;
                a.addps(xmm0, xmm0)?;
                a.ret()
            })
        },
    );
}

/// `__m128 f()`: the caller reads its element 1 alone (`_mm_shuffle_ps(v, v, 0x55)`).
#[test]
fn an_upper_element_of_a_vector_returned() {
    check(
        "vecptr_upper",
        || {
            b(|a| {
                a.call(dword_ptr(POINTER))?;
                a.shufps(xmm0, xmm0, 0x55)?;
                a.movss(dword_ptr(edi), xmm0)?;
                a.ret()
            })
        },
        || {
            b(|a| {
                a.movups(xmm0, xmmword_ptr(esi))?;
                a.addps(xmm0, xmm0)?;
                a.ret()
            })
        },
    );
}

/// `void f(__m128)`: the callee stores its argument, the caller gets nothing back.
#[test]
fn a_vector_argument() {
    check(
        "vecptr_argument",
        || {
            b(|a| {
                a.movups(xmm0, xmmword_ptr(esi))?;
                a.call(dword_ptr(POINTER))?;
                a.ret()
            })
        },
        || {
            b(|a| {
                a.movups(xmmword_ptr(edi), xmm0)?;
                a.ret()
            })
        },
    );
}

/// `__m64 f()`.
#[test]
fn an_mmx_result() {
    check(
        "vecptr_mmx_result",
        || {
            b(|a| {
                a.call(dword_ptr(POINTER))?;
                a.movq(qword_ptr(edi), mm0)?;
                a.emms()?;
                a.ret()
            })
        },
        || {
            b(|a| {
                a.movq(mm0, qword_ptr(esi))?;
                a.paddd(mm0, mm0)?;
                a.ret()
            })
        },
    );
}

/// `void f(__m64)`.
#[test]
fn an_mmx_argument() {
    check(
        "vecptr_mmx_argument",
        || {
            b(|a| {
                a.movq(mm0, qword_ptr(esi))?;
                a.call(dword_ptr(POINTER))?;
                a.emms()?;
                a.ret()
            })
        },
        || {
            b(|a| {
                a.movq(qword_ptr(edi), mm0)?;
                a.ret()
            })
        },
    );
}

/// Hand-written code only, for no compiler does it: values kept in registers that the callee
/// is known to leave alone.
#[test]
fn values_kept_across_the_call() {
    check(
        "vecptr_kept",
        || {
            b(|a| {
                a.movups(xmm6, xmmword_ptr(esi))?;
                a.movq(mm1, qword_ptr(esi + 16))?;
                a.call(dword_ptr(POINTER))?;
                a.movups(xmmword_ptr(edi), xmm6)?;
                a.movq(qword_ptr(edi + 16), mm1)?;
                a.emms()?;
                a.ret()
            })
        },
        || {
            b(|a| {
                a.movups(xmm0, xmmword_ptr(esi + 32))?;
                a.movups(xmmword_ptr(edi + 32), xmm0)?;
                a.ret()
            })
        },
    );
}

/// A program without vector code pays nothing for calls through pointers.
#[test]
fn no_vector_code_no_copies() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        a.mov(ecx, dword_ptr(esi))?;
        a.call(dword_ptr(POINTER))?;
        a.add(eax, dword_ptr(esi + 4))?;
        a.mov(dword_ptr(edi), eax)?;
        a.ret()
    });
    let callee = b(|a| {
        a.lea(eax, dword_ptr(ecx + ecx * 2))?;
        a.ret()
    });
    let Some(l) = linked("vecptr_none", vec![caller, callee], &[at(1)], true) else {
        return;
    };
    for text in &l.text {
        for copy in [
            "_vec",
            "%vx",
            "%vs",
            "%xmmb",
            "%mmb",
            "@tcir_xmm_off",
            "@tcir_mmx_off",
        ] {
            assert!(!text.contains(copy), "{copy}:\n{text}");
        }
    }
}

/// Function 1 calls 2, and neither has its address anywhere: each uses xmm0 for itself, and
/// they copy it nowhere, though 0 calls 3 through a pointer in the same module.
#[test]
fn a_known_callee_keeps_the_short_form() {
    let _serial = crate::tests_exec::serial();
    let pointer = b(|a| {
        a.call(dword_ptr(POINTER))?;
        a.movups(xmmword_ptr(edi + 48), xmm0)?;
        a.ret()
    });
    let caller = b(|a| {
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.movups(xmmword_ptr(edi), xmm0)?;
        a.call(at(2) as u64)?;
        a.movups(xmm0, xmmword_ptr(esi + 16))?;
        a.movups(xmmword_ptr(edi + 16), xmm0)?;
        a.ret()
    });
    let known = b(|a| {
        a.movups(xmm0, xmmword_ptr(esi + 32))?;
        a.movups(xmmword_ptr(edi + 32), xmm0)?;
        a.ret()
    });
    let open = b(|a| {
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.ret()
    });
    let funs = vec![pointer, caller, known, open];
    let Some(l) = linked("vecptr_known", funs, &[at(3)], false) else {
        return;
    };
    for text in &l.text[1..3] {
        assert!(!text.contains("_vec") && !text.contains("%vin"), "{text}");
    }
}
