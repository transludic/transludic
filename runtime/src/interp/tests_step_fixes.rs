//! Tests for P15, P16, and P22 fixes in `runtime/src/interp/step.rs`.

use super::step::{dos_trap, step_win};
use super::tests::serial;
use super::tests_ud::stopped;
use crate::tcir::TrapGo;
use crate::{CPU, Context, FuncFn, Memory};

const CODE16: u32 = 0x2000;
const BACK16: u32 = 0x2200;
const CODE: u32 = 0x1_0000;
const DATA: u32 = 0x3_0000;
const STACK: u32 = 0x8_0000;
const DONE: u32 = 0xdead_0000;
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

struct ClearCodeRanges;
impl Drop for ClearCodeRanges {
    fn drop(&mut self) {
        super::origin::clear_code_ranges();
    }
}

/// P16: When an `int3` or interpreter-stepped instruction in a Windows module is overwritten
/// at run time with an ordinary instruction (e.g. `nop`, `and eax, 1`, `bswap ecx`),
/// `step_one` detects the changed bytes and falls back to the interpreter (`TrapGo::Gap`)
/// instead of failing with `isa::unimplemented`. Unchanged traps and unlisted forms still stop.
#[test]
fn p16_step_one_falls_back_to_interp_when_code_bytes_changed() {
    let _serial = serial();
    let _clear = ClearCodeRanges;

    // Layout:
    //   CODE + 0x00: int3 (cc), followed by 3 padding nops
    //   CODE + 0x08: lock bts dword ptr [esi], 0 (f0 0f ba 2e 00)
    //   CODE + 0x10: bswap ecx (0f c9) — unlisted in steppable.rs
    let mut img = [0x90u8; 0x20];
    img[0x00] = 0xcc;
    img[0x08..0x0d].copy_from_slice(&[0xf0, 0x0f, 0xba, 0x2e, 0x00]);
    img[0x10..0x12].copy_from_slice(&[0x0f, 0xc9]);

    let mut ctx = context(&img);
    super::keep_code_range(&ctx.memory, CODE, CODE + img.len() as u32);

    // Near miss: unchanged `int3` and unchanged unlisted `bswap ecx` still panic.
    let (msg, failure) = stopped(|| {
        step_win(&mut ctx, CODE);
    });
    assert!(msg.contains("Int3"), "{msg}");
    assert_eq!(failure, Some(("interp-unimplemented", CODE)));

    let (msg, failure) = stopped(|| {
        step_win(&mut ctx, CODE + 0x10);
    });
    assert!(msg.contains("tc IR may not step this form"), "{msg}");
    assert_eq!(failure, Some(("interp-unimplemented", CODE + 0x10)));

    // Patch `int3` -> `nop` (90): returns TrapGo::Gap (interpreter fallback).
    ctx.memory.write::<u8>(CODE, 0x90);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("gap", 0));

    // Patch `int3` -> `and eax, 1; ret` (83 e0 01 c3): returns TrapGo::Gap, and running
    // through `tcir::enter` with `tcir_trap` executes the patched code in the interpreter.
    ctx.memory[CODE..][..4].copy_from_slice(&[0x83, 0xe0, 0x01, 0xc3]);
    assert_eq!(went(step_win(&mut ctx, CODE)), ("gap", 0));

    unsafe extern "C-unwind" fn trap_stub(st: *mut u8, _mem: *mut u8, _pc: u32) -> u64 {
        unsafe { crate::tcir::tcir_trap(st, CODE) }
    }
    ctx.cpu.regs.eax = 0x1235;
    ctx.push32(DONE);
    let ret = crate::tcir::enter(&mut ctx, CODE, CODE, trap_stub);
    assert_eq!(ret, DONE);
    assert_eq!(ctx.cpu.regs.eax, 1);
    assert_eq!(ctx.cpu.regs.esp, STACK);

    // Patch stepped `lock bts` -> unlisted `bswap ecx`: also returns TrapGo::Gap.
    ctx.memory[CODE + 0x08..][..2].copy_from_slice(&[0x0f, 0xc9]);
    assert_eq!(went(step_win(&mut ctx, CODE + 0x08)), ("gap", 0));

    // Restoring `lock bts` resumes normal single-stepping.
    ctx.memory[CODE + 0x08..][..5].copy_from_slice(&[0xf0, 0x0f, 0xba, 0x2e, 0x00]);
    ctx.cpu.regs.esi = DATA;
    ctx.memory.write::<u32>(DATA, 0);
    assert_eq!(went(step_win(&mut ctx, CODE + 0x08)), ("jump", CODE + 0x0d));
    assert_eq!(ctx.memory.read::<u32>(DATA), 1);
}
