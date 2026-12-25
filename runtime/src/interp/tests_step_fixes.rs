//! Tests for P15, P16, and P22 fixes in `runtime/src/interp/step.rs`.

use super::step::dos_trap;
use super::tests::serial;
use crate::tcir::TrapGo;
use crate::{CPU, Context, FuncFn, Memory};

const CODE16: u32 = 0x2000;
const BACK16: u32 = 0x2200;
const CODE: u32 = 0x1_0000;
const DATA: u32 = 0x3_0000;
const STACK: u32 = 0x8_0000;
const BACK: u32 = 0x2_0000;
const AWAY: u32 = 0x2_0100;
const ELSEWHERE: u32 = 0xbeef_0000;

fn back(ctx: &mut Context, _: u32) -> u32 {
    ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_add(42);
    ctx.pop32()
}

fn back16(ctx: &mut Context, _: u32) -> u32 {
    ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_add(7);
    ctx.pop16_flat() as u32
}

fn away(_: &mut Context, _: u32) -> u32 {
    ELSEWHERE
}

static FUNCS: &[(u32, FuncFn)] = &[(BACK, back), (BACK16, back16), (AWAY, away)];

fn context(code: &[u8]) -> Context {
    let mut memory = Memory::leak_new(1 << 20);
    memory[CODE..][..code.len()].copy_from_slice(code);
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        memory,
        crate::CodeMap::EMPTY,
        crate::CodeMap::made(FUNCS),
    );
    ctx.cpu.regs.esp = STACK;
    super::add_code_range(CODE16, DATA, true);
    ctx
}

fn went(go: TrapGo) -> (&'static str, u32) {
    match go {
        TrapGo::Gap => ("gap", 0),
        TrapGo::Jump(t) => ("jump", t),
        TrapGo::Ret(t) => ("ret", t),
        TrapGo::Unwind(t) => ("unwind", t),
    }
}

/// P15: In flat DOS, a trap overwritten by a `call` must push its return address and dispatch
/// the callee rather than jumping without pushing.
#[test]
fn p15_dos_trap_call_pushes_return_address_and_dispatches() {
    let _serial = serial();

    // Direct 32-bit `call BACK` (e8 rel32): pushes CODE + 5, runs `back`, resumes at CODE + 5.
    let mut code = vec![0xe8];
    code.extend(BACK.wrapping_sub(CODE + 5).to_le_bytes());
    let mut ctx = context(&code);
    ctx.cpu.regs.eax = 10;
    assert_eq!(went(dos_trap(&mut ctx, CODE)), ("jump", CODE + 5));
    assert_eq!(ctx.cpu.regs.eax, 52);
    assert_eq!(ctx.cpu.regs.esp, STACK);
    assert_eq!(ctx.memory.read::<u32>(STACK - 4), CODE + 5);

    // Indirect `call ebx` (ff d3) to `BACK`.
    let mut ctx = context(&[0xff, 0xd3]);
    ctx.cpu.regs.ebx = BACK;
    ctx.cpu.regs.eax = 3;
    assert_eq!(went(dos_trap(&mut ctx, CODE)), ("jump", CODE + 2));
    assert_eq!(ctx.cpu.regs.eax, 45);
    assert_eq!(ctx.cpu.regs.esp, STACK);
    assert_eq!(ctx.memory.read::<u32>(STACK - 4), CODE + 2);

    // Callee that unwinds elsewhere: return address pushed, leaves with TrapGo::Unwind.
    let mut code = vec![0xe8];
    code.extend(AWAY.wrapping_sub(CODE + 5).to_le_bytes());
    let mut ctx = context(&code);
    assert_eq!(went(dos_trap(&mut ctx, CODE)), ("unwind", ELSEWHERE));
    assert_eq!(ctx.cpu.regs.esp, STACK - 4);
    assert_eq!(ctx.memory.read::<u32>(STACK - 4), CODE + 5);

    // 16-bit `call rel16` (66 e8 rel16) to `BACK16` (within 64 KiB): pushes 16-bit IP.
    let rel16 = (BACK16 as u16).wrapping_sub((CODE16 + 4) as u16);
    let mut code16 = vec![0x66, 0xe8];
    code16.extend(rel16.to_le_bytes());
    let mut ctx = context(&[]);
    ctx.memory[CODE16..][..code16.len()].copy_from_slice(&code16);
    ctx.cpu.regs.eax = 5;
    assert_eq!(went(dos_trap(&mut ctx, CODE16)), ("jump", CODE16 + 4));
    assert_eq!(ctx.cpu.regs.eax, 12);
    assert_eq!(ctx.cpu.regs.esp, STACK);
    assert_eq!(ctx.memory.read::<u16>(STACK - 2), (CODE16 + 4) as u16);

    // Near misses: `jmp rel8` does not push; `int 21h` still returns TrapGo::Gap.
    let mut ctx = context(&[0xeb, 0x10]);
    assert_eq!(went(dos_trap(&mut ctx, CODE)), ("jump", CODE + 0x12));
    assert_eq!(ctx.cpu.regs.esp, STACK);

    let mut ctx = context(&[0xcd, 0x21]);
    assert_eq!(went(dos_trap(&mut ctx, CODE)), ("gap", 0));
}
