//! Dot products that truncate, kept in fixed x87 registers (codex df35815b7), where the result is
//! a zero whose sign the rounding decides, or an invalid operation's NaN. The expected values are
//! Intel's (SDM vol. 1, 4.8.3.1 and 4.8.3.7, vol. 2A FADD and FSUBR): in every rounding mode but
//! down a sum of opposite numbers is +0, equal zeros keep their sign, and infinity minus infinity
//! is the default NaN.

use std::collections::BTreeSet;

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::llvm;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, b, check_linked_call, install_leaf, load, stubs};

/// An i16 and an i32 with the float each is multiplied by, and the float the sum is subtracted
/// from; then the sum and the difference.
struct Case {
    products: [(i32, f32); 2],
    from: f32,
    sum: u64,
    difference: u64,
}

const ZERO: u64 = 0;
const MINUS_ZERO: u64 = 1 << 63;
const INFINITY: u64 = 0x7ff << 52;
const DEFAULT_NAN: u64 = 0xfff8 << 48;

const CASES: [Case; 5] = [
    // 1.5 - 1.5, and -0 - +0.
    Case {
        products: [(3, 0.5), (-1, 1.5)],
        from: -0.0,
        sum: ZERO,
        difference: MINUS_ZERO,
    },
    // -0 + -0, and -0 - -0, which are opposite zeros.
    Case {
        products: [(0, -1.0), (0, -2.0)],
        from: -0.0,
        sum: MINUS_ZERO,
        difference: ZERO,
    },
    // +0 + -0, and 0 - 0.
    Case {
        products: [(0, 1.0), (0, -1.0)],
        from: 0.0,
        sum: ZERO,
        difference: ZERO,
    },
    // Infinity - infinity in the sum: its NaN goes through the subtraction.
    Case {
        products: [(1, f32::INFINITY), (1, f32::NEG_INFINITY)],
        from: 1.0,
        sum: DEFAULT_NAN,
        difference: DEFAULT_NAN,
    },
    // And in the subtraction.
    Case {
        products: [(2, f32::INFINITY), (5, 1.0)],
        from: f32::INFINITY,
        sum: INFINITY,
        difference: DEFAULT_NAN,
    },
];

#[test]
fn truncated_dot_products_that_end_in_zeros_and_nans() {
    const OUT: u32 = DATA + 0x100;
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let r = install_leaf(
        &mut ctx,
        CODE,
        b(|a| {
            for (off, out) in [(0, 0), (24, 16)] {
                a.fild(word_ptr(esi + off))?;
                a.fmul(dword_ptr(esi + off + 4))?;
                a.fild(dword_ptr(esi + off + 8))?;
                a.fmul(dword_ptr(esi + off + 12))?;
                a.faddp(st1, st0)?;
                a.fst(qword_ptr(edi + out))?;
                a.fsubr(dword_ptr(esi + off + 16))?;
                a.fcom(dword_ptr(esi + off + 20))?;
                a.fnstsw(ax)?;
                a.fstp(qword_ptr(edi + out + 8))?;
                let mut next = a.create_label();
                a.jmp(next)?;
                a.set_label(&mut next)?;
            }
            a.ret()
        }),
    );
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    for native in [false, true] {
        if native && !cfg!(target_arch = "x86_64") {
            continue;
        }
        let ll = llvm::module_tc_target(&[&r], &resolve, false, native);
        assert_eq!(ll.matches("truncating:\n").count(), 1, "{ll}");
        // Counts the runs that take the truncating copy.
        let ll = ll.replace("truncating:\n", "truncating:\n  call void @tcir_spin()\n");
        let Some(m) = load(&ll, &stubs(&BTreeSet::new()), "chop_zeros", &[CODE]) else {
            return;
        };
        for (i, first) in CASES.iter().enumerate() {
            let second = &CASES[(i + 1) % CASES.len()];
            unsafe { *m.spins = 0 };
            check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
                (ctx.cpu.regs.esi, ctx.cpu.regs.edi) = (DATA, OUT);
                (ctx.cpu.fpu.st_top, ctx.cpu.fpu.control) = (8, 0x0e7f);
                for (at, case) in [(DATA, first), (DATA + 24, second)] {
                    let [(word, x), (dword, y)] = case.products;
                    ctx.memory.write::<i16>(at, word as i16);
                    ctx.memory.write::<f32>(at + 4, x);
                    ctx.memory.write::<i32>(at + 8, dword);
                    ctx.memory.write::<f32>(at + 12, y);
                    ctx.memory.write::<f32>(at + 16, case.from);
                    ctx.memory.write::<f32>(at + 20, 0.0);
                }
            });
            assert_eq!(unsafe { *m.spins }, 1, "case {i} didn't truncate");
            let got = [0, 8, 16, 24].map(|o| ctx.memory.read::<u64>(OUT + o));
            let want = [first.sum, first.difference, second.sum, second.difference];
            assert_eq!(
                got, want,
                "case {i}, native {native}: {got:x?}, not {want:x?}"
            );
        }
    }
}
