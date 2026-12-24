//! tc IR's femms (0f 0e; deusex-web issue 2968). AMD's 3DNow! Technology Manual, FEMMS: "like
//! the EMMS instruction, the FEMMS instruction can be used to clear the MMX state following the
//! execution of a block of MMX instructions"; it marks the x87 tag word empty, as emms does
//! (Intel SDM vol. 2A EMMS), and unlike emms leaves the contents of the MMX/x87 registers
//! undefined. It changes nothing else: no integer register, no flag, no memory. A 3DNow! code
//! path starts and ends with it, and one femms in a function kept the whole function out of the
//! IR. The model keeps MMX state apart from the x87's, so emms has nothing to do in any of the
//! three engines (tc's Rust mode, the interpreter, the IR), and neither has femms.

use std::cell::RefCell;
use std::collections::HashMap;

use iced_x86::Code;
use iced_x86::code_asm::*;

use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{DATA, DATA_LEN, DONE, Hooks, Out, b, check_hooked, fun, out};
use crate::{front, ir, llvm};

/// The loads and stores of a lowered function, and its exits' kinds.
fn shape(r: &ir::Region) -> (usize, usize, Vec<u32>) {
    let ops = || r.blocks.iter().flat_map(|b| &b.ops);
    let loads = ops().filter(|op| matches!(op, ir::Op::Load { .. })).count();
    let stores = ops()
        .filter(|op| matches!(op, ir::Op::Store { .. }))
        .count();
    let exits = ops()
        .filter_map(|op| match op {
            ir::Op::Br(ir::Target::Out(x)) | ir::Op::BrIf(_, ir::Target::Out(x)) => Some(x.kind),
            _ => None,
        })
        .collect();
    (loads, stores, exits)
}

/// 0f 0e is femms, two bytes, no operands (AMD's opcode; 0f 77 is emms). The front end takes
/// `femms; ret` whole, and femms adds nothing to the function: its loads, stores and exits are
/// those of `emms; ret`, which is two bytes too, and of the bare `ret` (c3).
#[test]
fn tc_femms_forms() {
    let lower = |bytes: &[u8]| {
        let blocks = tc_blocks(&[(0x1000, bytes)]);
        let f = front::tcfn::form(0x1000, &[(0x1000, &blocks[0].1[..])]).expect("formed");
        let (r, st) = front::tcfn::lower(&f);
        assert_eq!(st.fallbacks, 0, "{bytes:x?}");
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        (blocks[0].1[0], shape(&r))
    };
    let (femms, with_femms) = lower(&[0x0f, 0x0e, 0xc3]);
    assert_eq!(
        (femms.code(), femms.len(), femms.op_count()),
        (Code::Femms, 2, 0)
    );
    let (emms, with_emms) = lower(&[0x0f, 0x77, 0xc3]);
    assert_eq!((emms.code(), emms.len()), (Code::Emms, 2));
    let (_, bare) = lower(&[0xc3]);
    assert_eq!(with_femms, with_emms);
    assert_eq!(with_femms, bare);
}

/// Executed, compiled and in the interpreter. Only what AMD's definition leaves defined is
/// asserted, so nothing about the MMX registers after femms:
/// - the integer registers are as at the start (the function changes none; its ret pops the
///   return address), and it returns to its caller;
/// - the flags are those of the `cmp ecx, edx` before femms (Intel SDM vol. 2A CMP/SUB: CF the
///   borrow, ZF, SF, OF and PF by the difference; AF is not modelled);
/// - the data window: the three dwords the function stores and nothing else. esi before
///   femms; twice ecx, computed in mm1 and stored before femms (PADDD adds dwords and wraps,
///   SDM vol. 2B); and 1 from `fld1; fistp` after femms: the tag word is empty, so the push
///   finds a free register, where after MMX instructions alone (every tag valid, SDM vol. 1
///   9.2.2) it would overflow the stack and fistp would store the integer indefinite,
///   0x80000000. (The function doesn't use the stack; what lies below esp after a return is
///   not compared here.)
#[test]
fn tc_femms_runs() {
    const AT: u32 = 0x100;
    let cases = vec![fun(
        "movd, paddd, cmp, femms, fld1, fistp",
        b(|a| {
            a.fninit()?;
            a.mov(dword_ptr(DATA + AT), esi)?;
            a.movd(mm1, ecx)?;
            a.paddd(mm1, mm1)?;
            a.movd(dword_ptr(DATA + AT + 8), mm1)?;
            a.cmp(ecx, edx)?;
            a.db(&[0x0f, 0x0e])?;
            a.fld1()?;
            a.fistp(dword_ptr(DATA + AT + 4))?;
            a.ret()
        }),
        Vec::new(),
    )];
    // Each run's start: the registers (eax, ecx, edx, ebx, esi, edi, esp, ebp) and the data
    // window (`Out::mem` starts with it).
    let pre: RefCell<HashMap<usize, ([u32; 8], Vec<u8>)>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut runtime::Context| {
        let g = &mut ctx.cpu.regs;
        g.ecx = (k as u32).wrapping_mul(0x9e37_79b9);
        // Equal to ecx in every fourth run, for ZF.
        g.edx = if k % 4 == 0 {
            g.ecx
        } else {
            (k as u32).wrapping_mul(0x85eb_ca6b) ^ 0x7fff_fff0
        };
        let start = out(ctx, 0);
        let data = start.mem[..DATA_LEN as usize].to_vec();
        pre.borrow_mut().insert(k, (start.regs, data));
    };
    let oracle = |_: &str, k: usize, c: &Out, i: &Out| {
        let (start, mem0) = pre.borrow()[&k].clone();
        let (c0, d0, esi0, esp0) = (start[1], start[2], start[4], start[6]);
        let mut regs = start;
        regs[6] = esp0.wrapping_add(4);
        let diff = c0.wrapping_sub(d0);
        // CF (bit 0), PF (2), ZF (6), SF (7), OF (11) of ecx - edx.
        let (borrow, even, zero) = (c0 < d0, (diff as u8).count_ones() % 2 == 0, diff == 0);
        let over = ((c0 ^ d0) & (c0 ^ diff)) >> 31;
        let flags = u32::from(borrow)
            | (u32::from(even) << 2)
            | (u32::from(zero) << 6)
            | ((diff >> 31) << 7)
            | (over << 11);
        let mut mem = mem0;
        let at = AT as usize;
        mem[at..at + 4].copy_from_slice(&esi0.to_le_bytes());
        mem[at + 4..at + 8].copy_from_slice(&1u32.to_le_bytes());
        mem[at + 8..at + 12].copy_from_slice(&c0.wrapping_add(c0).to_le_bytes());
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            if o.regs != regs {
                bad.push(format!("{who}: regs {:x?}, not {regs:x?}", o.regs));
            }
            if o.ret != DONE {
                bad.push(format!("{who}: returned to {:#x}", o.ret));
            }
            let got = o.flags & 0x8c5;
            if got != flags {
                bad.push(format!("{who}: flags {got:#x}, not {flags:#x}"));
            }
            let data = &o.mem[..DATA_LEN as usize];
            if data != &mem[..] {
                let n = data.iter().zip(&mem).position(|(x, y)| x != y);
                bad.push(format!("{who}: the data window differs at byte {n:x?}"));
            }
        }
        bad
    };
    check_hooked(
        "tc_femms_runs",
        cases,
        16,
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
    );
}
