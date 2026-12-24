//! tc IR: a function whose code ends at a jump table (deusex-web issue 2968). tc's discovery
//! ends a block where a table starts, and takes padding before the table for no code either
//! (tc gather/tables.rs), so the function has no block there: it leaves with EXIT_NEXT, from
//! the call or from the block that falls into the table, and the runtime's dispatch interprets
//! on. A program only gets there when the call before the table returns, which it does here.

use std::cell::RefCell;
use std::collections::HashMap;

use iced_x86::code_asm::*;

use crate::tests_tcexec_fns::{CODE, DATA, Fun, Hooks, Out, SPAN, b, check_hooked, fun};

/// The function calls its callee, which returns with CF as `carry`, runs one more instruction
/// and is at the "table": two code addresses, 0x1040 twice. The instruction is a nop, padding,
/// and tc has no block from the call's return address on; or inc edx (which keeps CF), a block
/// that falls into the table's address. As code the table's eight bytes are (Intel SDM vol. 2,
/// the opcode map):
///   40         inc eax
///   10 00      adc [eax], al
///   00 40 10   add [eax+10h], al
///   00 00      add [eax], al
/// and a ret follows. With eax = DATA+0x100 before, al is 1 after the inc (which keeps CF), so
/// the byte at DATA+0x101 ends as itself + 2 + CF, the one at DATA+0x111 as itself + 1, and
/// the flags are the last add's.
#[test]
fn tc_table_cut_runs_on_in_the_interpreter() {
    const AT: u32 = DATA + 0x100;
    let case = |k: u32, name: &str, padding: bool, carry: bool| {
        // The harness places each function at one slot and its callee at the next.
        let callee = CODE + (2 * k + 1) * SPAN;
        Fun {
            leaves: true,
            // mov eax, imm32 (5 bytes), call rel32 (5), the instruction (1): it is at byte
            // 10, the table at byte 11.
            cut: vec![if padding { 10 } else { 11 }],
            ..fun(
                name,
                b(move |a| {
                    a.mov(eax, AT)?;
                    a.call(callee as u64)?;
                    if padding {
                        a.nop()?;
                    } else {
                        a.inc(edx)?;
                    }
                    a.db(&[0x40, 0x10, 0, 0, 0x40, 0x10, 0, 0])?;
                    a.ret()
                }),
                vec![b(move |a| {
                    if carry {
                        a.stc()?;
                    } else {
                        a.clc()?;
                    }
                    a.ret()
                })],
            )
        }
    };
    let cases = vec![
        case(0, "padding, returns with CF set", true, true),
        case(1, "padding, returns with CF clear", true, false),
        case(2, "code, returns with CF set", false, true),
        case(3, "code, returns with CF clear", false, false),
    ];
    // Each run's start: esp and the two bytes.
    let pre: RefCell<HashMap<usize, (u32, u8, u8)>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut runtime::Context| {
        // The first byte takes the last add through its carry, its overflow and zero.
        let x = [0x7d, 0x7e, 0xfd, 0xfe, 0x00, 0x41, 0xff, 0x80][k % 8];
        let y = k as u8 + 3;
        ctx.memory.write::<u8>(AT + 1, x);
        ctx.memory.write::<u8>(AT + 0x11, y);
        pre.borrow_mut().insert(k, (ctx.cpu.regs.esp, x, y));
    };
    let oracle = |name: &str, k: usize, c: &Out, i: &Out| {
        let (esp0, x, y) = pre.borrow()[&k];
        let carry = name.ends_with("set") as u8;
        // adc [eax], al then add [eax], al, al = 1.
        let before = x.wrapping_add(1).wrapping_add(carry);
        let last = before.wrapping_add(1);
        // CF, PF, ZF, SF, OF of an 8-bit add of 1 (SDM vol. 1, 3.4.3.1).
        let flags = (before == 0xff) as u32
            | ((last.count_ones() % 2 == 0) as u32) << 2
            | ((last == 0) as u32) << 6
            | ((last >> 7) as u32) << 7
            | ((before == 0x7f) as u32) << 11;
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            if o.regs[0] != AT + 1 {
                bad.push(format!("{who}: eax {:#x}", o.regs[0]));
            }
            if (o.mem[0x101], o.mem[0x111]) != (last, y.wrapping_add(1)) {
                bad.push(format!(
                    "{who}: bytes {:#x} {:#x}, started {x:#x} {y:#x}",
                    o.mem[0x101], o.mem[0x111]
                ));
            }
            if o.flags & 0x8c5 != flags {
                bad.push(format!(
                    "{who}: flags {:#x}, want {flags:#x}",
                    o.flags & 0x8c5
                ));
            }
            if o.regs[6] != esp0.wrapping_add(4) {
                bad.push(format!("{who}: esp {:#x}, started {esp0:#x}", o.regs[6]));
            }
        }
        bad
    };
    check_hooked(
        "tc_table_cut_runs_on_in_the_interpreter",
        cases,
        16,
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
    );
}
