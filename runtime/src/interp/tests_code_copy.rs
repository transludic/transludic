//! Code the program copied and calls at the copy (code_copy.rs): the original's translation runs
//! while the copy equals it, else the bytes at the copy are interpreted.
//!
//! A routine is copied into a buffer and called there, then overwritten by a `rep movs` that
//! can't be done in bulk (issue 2939): the next call runs the new bytes, not the first routine's
//! translation. Expected values: the bytes MOVS leaves (Intel SDM vol. 2B,
//! MOVS/MOVSB/MOVSW/MOVSD/MOVSQ: with DF set ESI and EDI go down by the element's size after
//! each element) and what they decode to.

use std::sync::atomic::{AtomicU32, Ordering};

use super::tests::{context, run_code, serial};
use crate::flags::Flags;
use crate::{Context, FuncFn};

const DATA: u32 = 0x30000;
/// `mov edx, 9; ret`, the program's function at 0x20100 (tests.rs's TAIL2).
const NINE: (u32, u32) = (0x20100, 6);
/// `mov edx, 5; ret`, padded with nops.
const FIVE: [u8; 8] = [0xba, 5, 0, 0, 0, 0xc3, 0x90, 0x90];

/// NINE copied to `buf` with a forward `rep movsb` and called there, then `overwrite`: edx after
/// one more call into `buf`, from 0x77.
fn call_after(buf: u32, overwrite: impl FnOnce(&mut Context)) -> u32 {
    // mov eax, buf; call eax; ret
    let mut code = vec![0xb8];
    code.extend_from_slice(&buf.to_le_bytes());
    code.extend_from_slice(&[0xff, 0xd0, 0xc3]);
    let mut ctx = context(&code);
    ctx.memory[DATA..][..FIVE.len()].copy_from_slice(&FIVE);
    let r = &mut ctx.cpu.regs;
    (r.esi, r.edi, r.ecx) = (NINE.0, buf, NINE.1);
    ctx.rep_movs32(1, 0);
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.edx, 9, "{buf:#x}: the copy itself");
    overwrite(&mut ctx);
    ctx.cpu.flags.remove(Flags::DF);
    ctx.cpu.regs.edx = 0x77;
    run_code(&mut ctx);
    ctx.cpu.regs.edx
}

#[test]
fn backward_copy_over_copied_code() {
    let _serial = serial();
    for (buf, size, bytes) in [(0x41000u32, 1, 6), (0x41100, 2, 6), (0x41200, 4, 8)] {
        let edx = call_after(buf, |ctx| {
            ctx.cpu.flags.insert(Flags::DF);
            let r = &mut ctx.cpu.regs;
            r.esi = DATA + bytes - size;
            r.edi = buf + bytes - size;
            r.ecx = bytes / size;
            ctx.rep_movs32(size, 0);
            assert_eq!(ctx.memory[buf..][..6], FIVE[..6], "element size {size}");
        });
        assert_eq!(edx, 5, "element size {size}");
    }
}

/// The LZ idiom: each byte copied is the one just written, so the whole buffer takes the byte
/// before it (0xc3, `ret`): edx is left alone.
#[test]
fn smearing_copy_over_copied_code() {
    let _serial = serial();
    let buf = 0x41300;
    let edx = call_after(buf, |ctx| {
        ctx.memory.write::<u8>(buf - 1, 0xc3);
        let r = &mut ctx.cpu.regs;
        (r.esi, r.edi, r.ecx) = (buf - 1, buf, 6);
        ctx.rep_movs32(1, 0);
        assert_eq!(ctx.memory[buf..][..6], [0xc3; 6]);
    });
    assert_eq!(edx, 0x77);
}

#[cfg(feature = "x64")]
#[test]
fn backward_copy_over_copied_code_in_64_bit_code() {
    let _serial = serial();
    for (buf, size, bytes) in [(0x41400u32, 1, 6), (0x41500, 8, 8)] {
        let edx = call_after(buf, |ctx| {
            ctx.cpu.flags.insert(Flags::DF);
            let r = &mut ctx.cpu64.regs;
            r.rsi = u64::from(DATA + bytes - size);
            r.rdi = u64::from(buf + bytes - size);
            r.rcx = u64::from(bytes / size);
            ctx.rep_movs64(size);
            assert_eq!(ctx.memory[buf..][..6], FIVE[..6], "element size {size}");
        });
        assert_eq!(edx, 5, "element size {size}");
    }
}

/// `mov eax, 1; mov ebx, 2; mov ecx, 3; mov esi, 4; mov edx, 9; ret`: a function of the program
/// long enough to be known by its beginning. The immediate of `mov edx` is 21 bytes in.
const MIX: [u8; 26] = [
    0xb8, 1, 0, 0, 0, 0xbb, 2, 0, 0, 0, 0xb9, 3, 0, 0, 0, 0xbe, 4, 0, 0, 0, 0xba, 9, 0, 0, 0, 0xc3,
];
const MIX_AT: u32 = 0x20700;
/// Runs of `mix`.
static MIXED: AtomicU32 = AtomicU32::new(0);

/// The translation of MIX.
fn mix(ctx: &mut Context, _: u32) -> u32 {
    MIXED.fetch_add(1, Ordering::Relaxed);
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ebx, r.ecx, r.esi, r.edx) = (1, 2, 3, 4, 9);
    ctx.pop32()
}

static MIX_FUNCS: &[(u32, FuncFn)] = &[(MIX_AT, mix)];

/// A program with MIX, which calls `dst`.
fn mix_context(dst: u32) -> Context {
    // mov eax, dst; call eax; ret
    let mut code = vec![0xb8];
    code.extend_from_slice(&dst.to_le_bytes());
    code.extend_from_slice(&[0xff, 0xd0, 0xc3]);
    let mut ctx = context(&code);
    ctx.memory[MIX_AT..][..MIX.len()].copy_from_slice(&MIX);
    ctx.funcs = crate::CodeMap::made(MIX_FUNCS);
    ctx
}

/// Code the program copied out of a translated function, by plain stores (no copy is noted when
/// it is made): a call into it runs the original's translation. Copied and then patched (Galaxy's
/// non-MMX mixer, whose first patch is 0x102 bytes in): the bytes at the copy are interpreted,
/// and the call doesn't fail.
#[test]
fn patched_code_copy() {
    let _serial = serial();
    for (dst, patch, edx, runs) in [(0x42000u32, None, 9, 1), (0x42100, Some(5u8), 5, 0)] {
        let mut ctx = mix_context(dst);
        for (i, b) in MIX.iter().enumerate() {
            ctx.memory.write::<u8>(dst + i as u32, *b);
        }
        if let Some(v) = patch {
            ctx.memory.write::<u8>(dst + 21, v);
        }
        MIXED.store(0, Ordering::Relaxed);
        run_code(&mut ctx);
        assert_eq!(ctx.cpu.regs.edx, edx, "{dst:#x}");
        assert_eq!(
            MIXED.load(Ordering::Relaxed),
            runs,
            "{dst:#x}: the translation's runs"
        );
    }
}

/// The limit of that: a copy patched within its first 16 bytes before it is first called is
/// like no function. It is code only where the interpreter takes code anyway (an executable
/// allocation), as before it was copied.
#[test]
fn copy_patched_at_its_start_is_unknown() {
    let _serial = serial();
    let dst = 0x4a200;
    let mut ctx = mix_context(dst);
    ctx.memory[dst..][..MIX.len()].copy_from_slice(&MIX);
    ctx.memory.write::<u8>(dst + 1, 7);
    assert_eq!(ctx.copied_code(dst), None);
    assert!(!super::accepts(&ctx, dst));
    // Its 16th byte on: taken for MIX's changed copy, and interpretable.
    let dst = 0x4b300;
    ctx.memory[dst..][..MIX.len()].copy_from_slice(&MIX);
    ctx.memory.write::<u8>(dst + 16, 7);
    assert_eq!(ctx.copied_code(dst), None);
    assert!(super::accepts(&ctx, dst));
}

// Functions that jump or call out of themselves: a copy goes elsewhere (issue 3146).

/// Translations that must not run: they leave 1 in ebx, which none of the bytes does.
fn wrong(ctx: &mut Context, _: u32) -> u32 {
    ctx.cpu.regs.ebx = 1;
    ctx.pop32()
}
fn wrong_too(ctx: &mut Context, pc: u32) -> u32 {
    wrong(ctx, pc.wrapping_add(1))
}
/// `mov edx, 9; ret`, translated.
fn nine(ctx: &mut Context, _: u32) -> u32 {
    ctx.cpu.regs.edx = 9;
    ctx.pop32()
}

/// Calls `dst` in a program with `funcs`, after `write`: what is in edx then.
fn run_copy(dst: u32, funcs: &'static [(u32, FuncFn)], write: impl FnOnce(&mut Context)) -> u32 {
    let mut ctx = mix_context(dst);
    ctx.funcs = crate::CodeMap::made(funcs);
    write(&mut ctx);
    ctx.cpu.regs.ebx = 0;
    run_code(&mut ctx);
    assert_eq!(ctx.cpu.regs.ebx, 0, "{dst:#x}: the wrong code ran");
    ctx.cpu.regs.edx
}

/// `jmp $ + 5 + disp`.
fn jump(disp: u32) -> [u8; 5] {
    let [a, b, c, d] = disp.to_le_bytes();
    [0xe9, a, b, c, d]
}

/// A jump the program wrote that differs from a thunk only in the fourth byte, and a copy of
/// the thunk itself: each goes where its own bytes say.
#[test]
fn a_written_jump_is_no_thunk() {
    let _serial = serial();
    static THUNK: &[(u32, FuncFn)] = &[(MIX_AT, wrong)];
    for (dst, disp) in [(0x43000u32, 0x1_2010), (0x44000, 0x2010)] {
        let to = dst + 5 + disp;
        // Executable memory, as VirtualAlloc gives it.
        super::add_code_range(dst, dst + 5, false);
        super::add_code_range(to, to + 6, false);
        let edx = run_copy(dst, THUNK, |ctx| {
            ctx.memory[MIX_AT..][..MIX.len()].fill(0xcc);
            ctx.memory[MIX_AT..][..5].copy_from_slice(&jump(0x2010));
            ctx.memory[dst..][..5].copy_from_slice(&jump(disp));
            ctx.memory[to..][..6].copy_from_slice(&FIVE[..6]);
        });
        assert_eq!(edx, 5, "{dst:#x}");
    }
}

/// Two functions copied together, the second patched: the first calls the patched one.
#[test]
fn a_copied_caller_calls_the_copied_callee() {
    let _serial = serial();
    // call the next function; ret. Then `mov edx, 9; ret`.
    const PAIR: [u8; 12] = [0xe8, 1, 0, 0, 0, 0xc3, 0xba, 9, 0, 0, 0, 0xc3];
    static FUNCS: &[(u32, FuncFn)] = &[
        (MIX_AT, wrong_too),
        (MIX_AT + 5, wrong_too),
        (MIX_AT + 6, nine),
    ];
    for (dst, v) in [(0x45000u32, 5u8), (0x45100, 9)] {
        let edx = run_copy(dst, FUNCS, |ctx| {
            ctx.memory[MIX_AT..][..MIX.len()].fill(0xcc);
            ctx.memory[MIX_AT..][..12].copy_from_slice(&PAIR);
            ctx.memory[dst..][..12].copy_from_slice(&PAIR);
            ctx.memory[dst + 7] = v;
        });
        assert_eq!(edx, u32::from(v), "{dst:#x}");
    }
}

/// A hook's trampoline: the first instruction of the function it hooked, then a jump back
/// behind it. It is no copy of a function that has only that instruction and runs on into its
/// neighbour.
#[test]
fn a_hook_trampoline_goes_back_to_its_function() {
    let _serial = serial();
    const HOOKED: u32 = MIX_AT + 0x20;
    static FUNCS: &[(u32, FuncFn)] = &[(MIX_AT, wrong), (MIX_AT + 5, wrong_too), (HOOKED, wrong)];
    let dst = 0x46000;
    super::add_code_range(dst, dst + 10, false);
    super::add_code_range(HOOKED, HOOKED + 7, true);
    let edx = run_copy(dst, FUNCS, |ctx| {
        ctx.memory[MIX_AT..][..0x40].fill(0xcc);
        // mov edx, 4 / ret
        ctx.memory[MIX_AT..][..6].copy_from_slice(&[0xba, 4, 0, 0, 0, 0xc3]);
        // mov edx, 4 (hooked: a jump is there now); inc edx; ret
        ctx.memory[HOOKED..][..5].copy_from_slice(&jump(0x1000));
        ctx.memory[HOOKED + 5..][..2].copy_from_slice(&[0x42, 0xc3]);
        ctx.memory[dst..][..5].copy_from_slice(&[0xba, 4, 0, 0, 0]);
        let back = jump((HOOKED + 5).wrapping_sub(dst + 10));
        ctx.memory[dst + 5..][..5].copy_from_slice(&back);
    });
    assert_eq!(edx, 5);
}
