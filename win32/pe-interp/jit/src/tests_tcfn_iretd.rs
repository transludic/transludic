//! tc IR's iretd (deusex-web issue 2968): a return that pops eip and drops the next two dwords,
//! the code selector and the eflags image (Intel SDM vol. 2A IRET/IRETD, 32-bit operand size:
//! EIP, CS and EFLAGS are popped, 12 bytes). tc's Rust mode and the interpreter don't load the
//! two (tc codegen func.rs; runtime interp_isa.rs control_flow): in a Windows program the
//! instruction only turns up where a scan took data for code (the two programs below), and a
//! function the IR takes must do what Rust mode's does.

use std::cell::RefCell;
use std::collections::HashMap;

use iced_x86::Code;
use iced_x86::code_asm::*;

use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{Hooks, Out, b, check_hooked, fun};
use crate::{front, ir, llvm};

/// The kinds of the region's exits.
fn exits(r: &ir::Region) -> Vec<u32> {
    let ops = r.blocks.iter().flat_map(|b| &b.ops);
    ops.filter_map(|op| match op {
        ir::Op::Br(ir::Target::Out(x)) | ir::Op::BrIf(_, ir::Target::Out(x)) => Some(x.kind),
        _ => None,
    })
    .collect()
}

/// The programs' own bytes: gawk.exe's 0x4012f4 is a jump table's slot (the address 0x4011cf,
/// whose low byte reads as iretd), and bullet.exe's 0x41e09a reads bytes out of step up to
/// the cf at 0x41e0ae. Both functions are formed and lowered, the iretd a return (EXIT_RET)
/// with no other way out.
#[test]
fn tc_iretd_forms() {
    #[rustfmt::skip]
    let bullet: &[u8] = &[
        0xa4,                               // 41e09a movsb
        0x24, 0x00,                         // 41e09b and al, 0
        0x00, 0x00,                         // 41e09d add [eax], al
        0x00, 0x8b, 0x4e, 0x3c, 0x8b, 0x46, // 41e09f add [ebx+0x468b3c4e], cl
        0x38, 0x8d, 0x54, 0x8b, 0x54, 0x8b, // 41e0a5 cmp [ebp-0x74ab74ac], cl
        0x4e,                               // 41e0ab dec esi
        0x34, 0x3b,                         // 41e0ac xor al, 0x3b
        0xcf,                               // 41e0ae iretd
    ];
    for (pc, bytes) in [(0x4012f4u32, &[0xcf][..]), (0x41e09a, bullet)] {
        let blocks = tc_blocks(&[(pc, bytes)]);
        let last = blocks[0].1.last().unwrap();
        assert_eq!(
            (last.ip32(), last.code()),
            (pc + bytes.len() as u32 - 1, Code::Iretd)
        );
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let f = front::tcfn::form(pc, &refs).unwrap_or_else(|e| panic!("{pc:#x}: {e:?}"));
        let (r, st) = front::tcfn::lower(&f);
        assert_eq!(st.fallbacks, 0, "{pc:#x}");
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        assert_eq!(exits(&r), [ir::EXIT_TRAP, ir::EXIT_RET], "{pc:#x}");
    }
    // iret with 16-bit operands (66 cf) pops words: not this return, and still refused.
    let w = tc_blocks(&[(0x1000, &[0x66, 0xcf])]);
    assert_eq!(w[0].1[0].code(), Code::Iretw);
    let e = front::tcfn::form(0x1000, &[(0x1000, &w[0].1[..])])
        .err()
        .expect("refused");
    assert_eq!(e.why, "control flow");
    // 16-bit near ret (66 c3 / 66 c2 iw) pops 2 bytes: refused so interpreter runs it (E5.2).
    for (bytes, code) in [
        (&[0x66, 0xc3][..], Code::Retnw),
        (&[0x66, 0xc2, 0x04, 0x00][..], Code::Retnw_imm16),
    ] {
        let rw = tc_blocks(&[(0x1000, bytes)]);
        assert_eq!(rw[0].1[0].code(), code);
        let e = front::tcfn::form(0x1000, &[(0x1000, &rw[0].1[..])])
            .err()
            .expect("retnw refused");
        assert_eq!(e.why, "control flow");
    }
}

/// Run against the interpreter. The body rebuilds the frame an interrupt leaves: the caller's
/// return address under a code selector and an eflags image.
/// - With the selector cs itself and the image the flags as they are (pushfd), every result is
///   the manual's: back at the caller, the 12 bytes popped, cs and the flags unchanged.
/// - With another selector (0x33; the harness's cs is 0x1b) and an image of zero after stc, the
///   return address and the 12 bytes are the manual's still; cs and CF are as they were, which
///   is Rust mode's translation and not the processor's.
#[test]
fn tc_iretd_returns() {
    const CF: u32 = 1;
    let cases = vec![
        fun(
            "iretd to cs, the flags as they are",
            b(|a| {
                a.pop(eax)?;
                a.cmp(ecx, edx)?;
                a.pushfd()?;
                a.push(cs)?;
                a.push(eax)?;
                a.db(&[0xcf])
            }),
            Vec::new(),
        ),
        fun(
            "iretd to cs, restores flags image 0 after stc",
            b(|a| {
                a.pop(eax)?;
                a.push(0)?;
                a.push(cs)?;
                a.push(eax)?;
                a.stc()?;
                a.db(&[0xcf])
            }),
            Vec::new(),
        ),
        fun(
            "iretd to cs, restores flags image 0x43 (CF|ZF)",
            b(|a| {
                a.pop(eax)?;
                a.push(0x43)?;
                a.push(cs)?;
                a.push(eax)?;
                a.clc()?;
                a.db(&[0xcf])
            }),
            Vec::new(),
        ),
    ];
    // Each run's start: esp, ecx, edx and the selectors.
    type Pre = (u32, u32, u32, [u16; 6]);
    let pre: RefCell<HashMap<usize, Pre>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut runtime::Context| {
        let g = &mut ctx.cpu.regs;
        g.ecx = (k as u32).wrapping_mul(0x9e37_79b9) >> 28;
        g.edx = 7;
        let sregs = [g.cs, g.ds, g.es, g.fs, g.gs, g.ss];
        pre.borrow_mut().insert(k, (g.esp, g.ecx, g.edx, sregs));
    };
    let oracle = |name: &str, k: usize, c: &Out, i: &Out| {
        let (esp0, c0, d0, sregs) = pre.borrow()[&k];
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            // The caller's return address is popped, and the three dwords the body pushed.
            if o.regs[6] != esp0.wrapping_add(4) {
                bad.push(format!("{who}: esp {:#x}, started {esp0:#x}", o.regs[6]));
            }
            if o.sregs != sregs {
                bad.push(format!("{who}: selectors {:x?}", o.sregs));
            }
            // iretd restores EFLAGS from the stack image (Intel SDM vol. 2A IRET/IRETD).
            let cf = if name.contains("image 0 ") {
                false
            } else if name.contains("0x43") {
                true
            } else {
                c0 < d0
            };
            if (o.flags & CF != 0) != cf {
                bad.push(format!("{who}: CF {}, want {cf}", o.flags & CF));
            }
            if name.contains("0x43") && (o.flags & 0x40) == 0 {
                bad.push(format!("{who}: ZF not restored ({:#x})", o.flags));
            }
        }
        bad
    };
    check_hooked(
        "tc_iretd_returns",
        cases,
        16,
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
    );
}
