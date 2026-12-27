//! P10 and P13: code_copy run boundaries with IR_FLAGS_KEEP, ties >= PROBE, inner block starts,
//! and ending each range at its last block's end.

use super::*;
use crate::codemap::{CodeTable, IrBodies};
use crate::{CPU, CodeMap, Context, FuncFn, Memory};

unsafe extern "C-unwind" fn dummy_enter(_: *mut u8, _: *mut u8, pc: u32, _: *const u8) -> u64 {
    pc as u64
}

fn stub_a(_: &mut Context, pc: u32) -> u32 {
    pc
}
fn stub_b(_: &mut Context, pc: u32) -> u32 {
    pc + 1
}
fn stub_c(_: &mut Context, pc: u32) -> u32 {
    pc + 2
}

/// P10: an IR_FLAGS_KEEP row belonging to another function must NOT extend the preceding run.
/// A 12-byte function followed by another function's middle entry must still be recognized as an
/// exact Copy when copied to the heap.
#[test]
fn p10_ir_keep_of_other_function_does_not_extend_run() {
    // 0x2000: ir[0] (tr_2000, IR_FLAGS_CLEAR) — 12-byte function
    // 0x2010: ir[2] (tm_5000, IR_FLAGS_KEEP)  — another function's middle entry
    // 0x2040: ir[1] (tr_2040, IR_FLAGS_CLEAR) — next function
    static OFFSETS: [i32; 3] = [0x100, 0x200, 0x300];
    static IR: IrBodies = IrBodies {
        enter: dummy_enter,
        table: OFFSETS.as_ptr(),
        len: 3,
        clear_flags_end: 2,
        clear_df_end: 2,
    };
    static STARTS: [u32; 2] = [0, 3];
    static WORDS: [u32; 3] = [
        (0 << 8) | 0x00, // 0x2000 -> ir[0] (CLEAR)
        (2 << 8) | 0x10, // 0x2010 -> ir[2] (KEEP, different function)
        (1 << 8) | 0x40, // 0x2040 -> ir[1] (CLEAR)
    ];
    static TABLES: [CodeTable<FuncFn>; 1] = [CodeTable {
        first: 0x20,
        starts: &STARTS,
        rows: &WORDS,
        fns: &[],
        ir: Some(&IR),
    }];
    let map = CodeMap(&TABLES);
    let runs = runs_of(map);
    assert_eq!(
        &runs[..],
        &[(0x2000, 0x2010), (0x2010, 0x2040), (0x2040, 0x3000)],
        "IR_FLAGS_KEEP row of another function extended the preceding run"
    );

    // 12-byte function at 0x2000: mov eax, 7; add eax, 3; nop; nop; nop; ret
    let fn_a: [u8; 12] = [
        0xb8, 7, 0, 0, 0, // mov eax, 7
        0x83, 0xc0, 3, // add eax, 3
        0x90, 0x90, 0x90, // 3 nops
        0xc3, // ret
    ];
    // Another function's tail at 0x2010: sub eax, 1; ret
    let other_tail: [u8; 4] = [0x83, 0xe8, 1, 0xc3];

    let mut mem = Memory::leak_new(0x10_0000);
    mem[0x2000..0x2100].fill(0xcc);
    mem[0x2000..][..fn_a.len()].copy_from_slice(&fn_a);
    mem[0x2010..][..other_tail.len()].copy_from_slice(&other_tail);

    let dst = 0x8_0000u32;
    mem[dst..][..fn_a.len()].copy_from_slice(&fn_a);
    mem[dst + 12..][..16].fill(0xee);

    let ctx = Context::new(CPU::default(), 0, 0, mem, CodeMap::EMPTY, map);
    assert_eq!(
        ctx.search(dst),
        Found::Copy {
            src: 0x2000,
            len: 12,
        }
    );
}

/// P10: an IR_FLAGS_KEEP middle entry belonging to the SAME function (reached from its primary
/// entry) is still recognized as part of that function when copied whole.
#[test]
fn p10_ir_keep_of_same_function_still_matches_whole_copy() {
    // 0x2100: ir[0] (tr_2100, IR_FLAGS_CLEAR): cmp eax, 0; je +11 (0x2110); mov eax, 1; ret
    // 0x2110: ir[2] (tm_2100, IR_FLAGS_KEEP):  mov eax, 2; ret
    // 0x2120: ir[1] (tr_2120, IR_FLAGS_CLEAR): next function
    static OFFSETS: [i32; 3] = [0x140, 0x240, 0x340];
    static IR: IrBodies = IrBodies {
        enter: dummy_enter,
        table: OFFSETS.as_ptr(),
        len: 3,
        clear_flags_end: 2,
        clear_df_end: 2,
    };
    static STARTS: [u32; 2] = [0, 3];
    static WORDS: [u32; 3] = [
        (0 << 8) | 0x00, // 0x2100 -> tr_2100
        (2 << 8) | 0x10, // 0x2110 -> tm_2100 (KEEP)
        (1 << 8) | 0x20, // 0x2120 -> tr_2120
    ];
    static TABLES: [CodeTable<FuncFn>; 1] = [CodeTable {
        first: 0x21,
        starts: &STARTS,
        rows: &WORDS,
        fns: &[],
        ir: Some(&IR),
    }];
    let map = CodeMap(&TABLES);

    let head: [u8; 11] = [
        0x83, 0xf8, 0x00, // cmp eax, 0 (3 bytes, next = 3)
        0x74, 0x0b, // je +11 -> 0x10 (2 bytes, next = 5)
        0xb8, 1, 0, 0, 0,    // mov eax, 1 (5 bytes)
        0xc3, // ret (1 byte)
    ];
    let mid: [u8; 6] = [0xb8, 2, 0, 0, 0, 0xc3];

    let mut mem = Memory::leak_new(0x10_0000);
    mem[0x2100..0x2130].fill(0xcc);
    mem[0x2100..][..head.len()].copy_from_slice(&head);
    mem[0x2110..][..mid.len()].copy_from_slice(&mid);

    let dst = 0x8_1000u32;
    let whole: Vec<u8> = mem[0x2100..0x2116].to_vec();
    mem[dst..][..whole.len()].copy_from_slice(&whole);

    let ctx = Context::new(CPU::default(), 0, 0, mem, CodeMap::EMPTY, map);
    assert_eq!(
        ctx.search(dst),
        Found::Copy {
            src: 0x2100,
            len: 22,
        }
    );
}

/// P13: when two functions share the longest matching beginning (>= 16 bytes) and the copy is
/// patched after it, `search` must return `Found::Like` (not `Found::Nothing`) so `copied_code`
/// registers it for the interpreter instead of panicking.
#[test]
fn p13_tie_above_probe_returns_like_and_interprets() {
    const F1: u32 = 0x3000;
    const F2: u32 = 0x3040;
    static FUNCS: &[(u32, FuncFn)] = &[(F1, stub_a), (F2, stub_b)];

    // 20 shared bytes (inc eax/ecx/edx/ebx, leaving esp alone), then `mov edx, imm32; ret`.
    let make_fn = |val: u8| -> Vec<u8> {
        let mut v: Vec<u8> = (0..20).map(|i| 0x40 + (i % 4)).collect();
        v.extend_from_slice(&[0xba, val, 0, 0, 0, 0xc3]);
        v
    };

    let mut mem = Memory::leak_new(0x10_0000);
    mem[F1..F2 + 0x40].fill(0xcc);
    mem[F1..][..26].copy_from_slice(&make_fn(1));
    mem[F2..][..26].copy_from_slice(&make_fn(2));

    // Copy with patched immediate (val = 3): ties F1 and F2 on the first 21 bytes (>= PROBE).
    let dst = 0x8_2000u32;
    mem[dst..][..26].copy_from_slice(&make_fn(3));

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        mem,
        CodeMap::EMPTY,
        CodeMap::made(FUNCS),
    );
    let found = ctx.search(dst);
    assert!(
        matches!(found, Found::Like { len: 26, .. }),
        "expected Found::Like on tie >= PROBE, got {found:?}"
    );
    // copied_code must mark dst interpretable so dispatch runs it in the interpreter instead of
    // panicking with "jmp to unknown addr".
    assert_eq!(ctx.copied_code(dst), None);
    assert!(crate::interp::accepts(&ctx, dst));
    let ret = 0x5_0000u32;
    ctx.cpu.regs.esp = 0x7_0000;
    ctx.push32(ret);
    assert_eq!(ctx.dispatch(dst), ret);
    assert_eq!(ctx.cpu.regs.edx, 3);
}

/// P13: a copy starting at an inner block (label) of a function must be recognized rather than
/// returning Found::Nothing.
#[test]
fn p13_copy_starting_at_inner_block_is_recognized() {
    const FN: u32 = 0x4000;
    const INNER: u32 = 0x4010;
    static FUNCS: &[(u32, FuncFn)] = &[(FN, stub_a), (INNER, stub_a)];

    // Block 0 (0x4000..0x4010): 16 bytes of inc eax
    // Block 1 (0x4010..0x4028): 18 bytes of dec/push/pop, then mov edx, 42; ret (24 bytes total)
    let mut inner: Vec<u8> = (0..18).map(|i| 0x48 + (i % 8)).collect();
    inner.extend_from_slice(&[0xba, 42, 0, 0, 0, 0xc3]);

    let mut mem = Memory::leak_new(0x10_0000);
    mem[FN..FN + 0x40].fill(0xcc);
    mem[FN..][..16].fill(0x40);
    mem[INNER..][..inner.len()].copy_from_slice(&inner);

    // Exact copy of the inner block.
    let dst_exact = 0x8_3000u32;
    mem[dst_exact..][..inner.len()].copy_from_slice(&inner);

    // Patched copy of the inner block (patched after 16 bytes).
    let dst_patched = 0x8_3100u32;
    let mut patched = inner.clone();
    patched[19] = 99;
    mem[dst_patched..][..patched.len()].copy_from_slice(&patched);

    let ctx = Context::new(
        CPU::default(),
        0,
        0,
        mem,
        CodeMap::EMPTY,
        CodeMap::made(FUNCS),
    );
    assert_eq!(
        ctx.search(dst_exact),
        Found::Copy {
            src: INNER,
            len: inner.len() as u32,
        }
    );
    assert_eq!(
        ctx.search(dst_patched),
        Found::Like {
            src: INNER,
            len: inner.len() as u32,
        }
    );
    assert_eq!(ctx.copied_code(dst_patched), None);
    assert!(crate::interp::accepts(&ctx, dst_patched));
}

/// P13: a function's range must end at its last block's end, not include trailing data or
/// untranslated code before the next run or page end.
#[test]
fn p13_range_ends_at_last_blocks_end() {
    const FN: u32 = 0x5000;
    static FUNCS: &[(u32, FuncFn)] = &[(FN, stub_c)];

    // 6-byte function: mov eax, 7; ret
    let code: [u8; 6] = [0xb8, 7, 0, 0, 0, 0xc3];

    let mut mem = Memory::leak_new(0x10_0000);
    mem[FN..][..code.len()].copy_from_slice(&code);
    // Immediately followed by non-padding data / untranslated function bytes on the same page.
    mem[FN + 6..][..64].fill(0x55);

    let dst = 0x8_4000u32;
    mem[dst..][..code.len()].copy_from_slice(&code);
    mem[dst + 6..][..16].fill(0xee);

    let ctx = Context::new(
        CPU::default(),
        0,
        0,
        mem,
        CodeMap::EMPTY,
        CodeMap::made(FUNCS),
    );
    assert_eq!(
        ctx.search(dst),
        Found::Copy {
            src: FN,
            len: code.len() as u32,
        }
    );
}
