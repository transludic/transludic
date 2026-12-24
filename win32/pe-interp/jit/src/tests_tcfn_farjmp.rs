//! tc IR's far jump through memory, `jmp m16:32` (ff /5; deusex-web issue 2968). The processor
//! loads eip from the pointer's offset dword and cs from the word after it (Intel SDM vol. 2A
//! JMP, "Jump far, absolute indirect, address given in m16:32"). tc's Rust mode jumps to the
//! offset and doesn't read the selector (tc codegen func.rs indirect_target): Windows code is
//! one flat code segment, and the instruction only turns up where a scan took other bytes for
//! code (Quake III's q3b.exe below). A function the IR takes must do what Rust mode's does, so
//! the IR jumps the same way, and so does the interpreter (runtime interp_isa.rs control_flow).

use std::cell::RefCell;
use std::collections::HashMap;

use iced_x86::code_asm::*;
use iced_x86::{Code, Register};

use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{CODE, DATA, DONE, Fun, Hooks, Out, SPAN, b, check_hooked, fun};
use crate::{front, ir, llvm};

/// q3b.exe's 0x416ec5, read from the last byte of the call at 0x416ec1 (e8 3a 24 ff ff) and the
/// push after it (68 10 e3 45 00): ff 68 10 is ff /5 with ModRM 68 (mod 01, reg 5, rm 000) and
/// a disp8, `jmp far [eax+10h]`. It ends its block as an indirect jump, the function's one exit.
/// The far call (ff /3, ModRM 58: reg 3) is still refused.
#[test]
fn tc_far_jmp_forms() {
    let blocks = tc_blocks(&[(0x416ec5, &[0xff, 0x68, 0x10])]);
    let i = blocks[0].1[0];
    assert_eq!(
        (
            i.code(),
            i.memory_size().size(),
            i.memory_base(),
            i.memory_displacement32()
        ),
        (Code::Jmp_m1632, 6, Register::EAX, 0x10)
    );
    let f = front::tcfn::form(0x416ec5, &[(0x416ec5, &blocks[0].1[..])]).expect("formed");
    let (r, st) = front::tcfn::lower(&f);
    assert_eq!(st.fallbacks, 0);
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let exits: Vec<u32> = r
        .blocks
        .iter()
        .flat_map(|b| &b.ops)
        .filter_map(|op| match op {
            ir::Op::Br(ir::Target::Out(x)) | ir::Op::BrIf(_, ir::Target::Out(x)) => Some(x.kind),
            _ => None,
        })
        .collect();
    assert_eq!(exits, [ir::EXIT_TRAP, ir::EXIT_JUMP]);
    // Reads the selector word (for the cs check) and the offset dword at [eax+10h].
    let loads: Vec<(u8, bool)> = r
        .blocks
        .iter()
        .flat_map(|b| &b.ops)
        .filter_map(|op| match op {
            ir::Op::Load { size, signed, .. } => Some((*size, *signed)),
            _ => None,
        })
        .collect();
    assert_eq!(loads, [(2, false), (4, false)]);
    let v = tc_blocks(&[(0x1000, &[0xff, 0x58, 0x10])]);
    assert_eq!(v[0].1[0].code(), Code::Call_m1632);
    let e = front::tcfn::form(0x1000, &[(0x1000, &v[0].1[..])])
        .err()
        .expect("refused");
    assert_eq!((e.at, e.why), (0x1000, "control flow"));
}

/// The harness's code selector (tests_tcexec_fns `init`).
const CS: u16 = 0x1b;

/// Executed, compiled and in the interpreter: the function stores a far pointer to its callee's
/// slot in the data window (the offset dword, then the selector word) and jumps through it; the
/// callee adds edx to ecx and returns to the caller.
/// - Selector cs: every value is the manual's. The far jump to a code segment of the same
///   privilege loads eip and cs from the pointer and changes nothing else (Intel SDM vol. 2A
///   JMP), so the callee runs once: ecx and the flags are ADD's (vol. 2A ADD: OF SF ZF PF CF by
///   the result; AF is not modelled), its ret pops the caller's return address, and every
///   other register and selector is as the function left it.
/// - Selector 0x33: the processor would load cs with it, or fault unless it names a valid code
///   segment. Here the jump goes to the same offset, as Rust mode's translation does (the
///   selector is not read): only the target (the callee ran) and esp are asserted.
#[test]
fn tc_far_jmp_runs() {
    const PTR: u32 = DATA + 0x100;
    const NAMES: [&str; 2] = ["jmp far, selector cs", "jmp far, selector 0x33"];
    // The harness places each function at one slot and its callee at the next.
    let callee = |k: u32| CODE + (2 * k + 1) * SPAN;
    let case = |k: u32, sel: u16| Fun {
        leaves: true,
        ..fun(
            NAMES[k as usize],
            b(move |a| {
                a.mov(eax, PTR - 0x10)?;
                a.mov(dword_ptr(eax + 0x10), callee(k))?;
                a.mov(word_ptr(eax + 0x14), sel as u32)?;
                a.db(&[0xff, 0x68, 0x10])
            }),
            vec![b(|a| {
                a.add(ecx, edx)?;
                a.ret()
            })],
        )
    };
    let cases = vec![case(0, CS)];
    // Each run's start: the registers (eax, ecx, edx, ebx, esi, edi, esp, ebp) and selectors.
    type Pre = ([u32; 8], [u16; 6]);
    let pre: RefCell<HashMap<usize, Pre>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut runtime::Context| {
        let g = &mut ctx.cpu.regs;
        g.ecx = (k as u32).wrapping_mul(0x9e37_79b9);
        g.edx = (k as u32).wrapping_mul(0x85eb_ca6b) ^ 0x7fff_fff0;
        let regs = [g.eax, g.ecx, g.edx, g.ebx, g.esi, g.edi, g.esp, g.ebp];
        let sregs = [g.cs, g.ds, g.es, g.fs, g.gs, g.ss];
        pre.borrow_mut().insert(k, (regs, sregs));
    };
    let oracle = |name: &str, k: usize, c: &Out, i: &Out| {
        let (start, sregs) = pre.borrow()[&k];
        let (c0, d0, esp0) = (start[1], start[2], start[6]);
        let sum = c0.wrapping_add(d0);
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            // The callee ran once and returned to the caller: its ret popped the address.
            if o.regs[1] != sum {
                bad.push(format!("{who}: ecx {:#x}, not {sum:#x}", o.regs[1]));
            }
            if o.regs[6] != esp0.wrapping_add(4) {
                bad.push(format!("{who}: esp {:#x}, started {esp0:#x}", o.regs[6]));
            }
            if name != NAMES[0] {
                continue;
            }
            assert_eq!(sregs[0], CS, "the harness's cs");
            let mut regs = start;
            (regs[0], regs[1], regs[6]) = (PTR - 0x10, sum, esp0.wrapping_add(4));
            if o.regs != regs {
                bad.push(format!("{who}: regs {:x?}, not {regs:x?}", o.regs));
            }
            if o.sregs != sregs {
                bad.push(format!("{who}: selectors {:x?}", o.sregs));
            }
            if o.ret != DONE {
                bad.push(format!("{who}: returned to {:#x}", o.ret));
            }
            // CF (bit 0), PF (2), ZF (6), SF (7), OF (11) of ecx + edx.
            let (carry, even, zero) = (sum < c0, (sum as u8).count_ones() % 2 == 0, sum == 0);
            let over = ((c0 ^ sum) & (d0 ^ sum)) >> 31;
            let flags = u32::from(carry)
                | (u32::from(even) << 2)
                | (u32::from(zero) << 6)
                | ((sum >> 31) << 7)
                | (over << 11);
            let got = o.flags & 0x8c5;
            if got != flags {
                bad.push(format!("{who}: flags {got:#x}, not {flags:#x}"));
            }
            // The pointer it stored: the offset dword, then the selector word.
            let at = (PTR - DATA) as usize;
            let mut ptr = callee(0).to_le_bytes().to_vec();
            ptr.extend(CS.to_le_bytes());
            if o.mem[at..at + 6] != ptr[..] {
                bad.push(format!("{who}: pointer {:x?}", &o.mem[at..at + 6]));
            }
        }
        bad
    };
    check_hooked(
        "tc_far_jmp_runs",
        cases,
        16,
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
    );
}
