//! Fixes from the tc/dos retro review (issues 880-882 and later).

use super::flaglive::{CallFlags, kill_dead, live_in_calls};
use super::func::{Func, Partition, flag_modes};
use super::tests::blocks32;
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn partition(funcs: &[(u32, &[u32])]) -> Partition {
    Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        trimmed_jump_targets: Default::default(),
        funcs: funcs
            .iter()
            .map(|&(entry, b)| Func {
                entry,
                blocks: b.iter().copied().collect::<BTreeSet<_>>(),
            })
            .collect(),
        owner: funcs
            .iter()
            .flat_map(|&(entry, b)| b.iter().map(move |&x| (x, entry)))
            .collect::<BTreeMap<_, _>>(),
        emitted_blocks: funcs.iter().map(|f| f.1.len()).sum(),
        split: HashMap::new(),
    }
}

#[test]
fn flat_dos_ret_hands_flags_back() {
    // Issue 880. A Watcom-style helper at 0x2000 sets CF and jumps to a shared epilogue
    // (`clc; jmp done` / `done: pop ebx; ret`); its caller at 0x1000 reads CF after the call
    // (`call 0x2000; jc 0x1010`). The ret hands the flags to the caller, so CF stays live on
    // the jump into `done`.
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0xfb, 0x0f, 0x00, 0x00]),
        (0x1005, &[0x72, 0x09]),
        (0x1007, &[0x31, 0xc0, 0xc3]),
        (0x1010, &[0xc3]),
        (0x2000, &[0xf8, 0xeb, 0x0d]),
        (0x2010, &[0x5b, 0xc3]),
        // A helper nobody reads flags from: its ret keeps nothing live.
        (0x3000, &[0xf8, 0xeb, 0x0d]),
        (0x3010, &[0x5b, 0xc3]),
    ]);
    let part = partition(&[
        (0x1000, &[0x1000, 0x1005, 0x1007, 0x1010]),
        (0x2000, &[0x2000, 0x2010]),
        (0x3000, &[0x3000, 0x3010]),
    ]);
    let mode = flag_modes(&part, &blocks, &Default::default());
    let live = |f: usize| {
        let cfg = super::dataflow::Cfg::new(&part.funcs[f], &blocks, &part.jump_targets);
        live_in_calls(&cfg, &mode).0
    };
    let helper = live(1);
    assert!(
        !kill_dead(&helper, 0x2010).contains("flags.cf"),
        "{}",
        kill_dead(&helper, 0x2010)
    );
    assert!(kill_dead(&live(2), 0x3010).contains("flags.cf = false;"));
    // Compiled code's ABI: a ret reads nothing.
    let cfg = super::dataflow::Cfg::new(&part.funcs[1], &blocks, &part.jump_targets);
    let abi = live_in_calls(&cfg, &CallFlags::Abi).0;
    assert!(kill_dead(&abi, 0x2010).contains("flags.cf = false;"));
}

/// The 32-bit instructions in `bytes`, decoded at 0x1000, as a Windows module's.
pub(super) fn instrs32(bytes: &[u8]) -> (crate::State, Vec<crate::Instr>) {
    let state = crate::State {
        module: crate::Module::Windows(crate::WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let instrs = iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE)
        .into_iter()
        .map(|iced| crate::Instr {
            ip: state.module.local_addr(iced.ip32()),
            iced,
            hint: None,
        })
        .collect();
    (state, instrs)
}

#[test]
fn cmp_cond_skips_a_gap_cmp() {
    // Issue 881. `cmp [bx+si], eax; jl` in 32-bit code: the cmp is a translation gap (16-bit
    // addressing), so the jl must take its condition from the flags, not regenerate the cmp.
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
    let (state, i) = instrs32(&[0x67, 0x39, 0x00, 0x7c, 0x10]);
    let mut cg = super::CodeGen::new(&state, false, false, false);
    assert!(cg.gen_instr_caught(&i[0]).is_err());
    assert_eq!(cg.cmp_cond(&i[..1], &i[1]), None);
    // A cmp that translated: the signed compare of its operands.
    let (state, i) = instrs32(&[0x39, 0xc8, 0x7c, 0x10]);
    let mut cg = super::CodeGen::new(&state, false, false, false);
    cg.gen_instr_caught(&i[0]).unwrap();
    let c = cg.cmp_cond(&i[..1], &i[1]).unwrap();
    assert!(c.contains(" < "), "{c}");
}

/// The text tc generates for the 32-bit instruction in `bytes` (as tests.rs gen32), in a flat
/// DOS module when `flat_dos`.
pub(super) fn gen32_in(bytes: &[u8], flat_dos: bool) -> String {
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
    let (mut state, i) = instrs32(bytes);
    assert_eq!(i.len(), 1, "{bytes:02x?}");
    state.module = crate::Module::Windows(crate::WindowsModule {
        bits: 32,
        flat_dos,
        ..Default::default()
    });
    let mut cg = super::CodeGen::new(&state, false, false, false);
    cg.gen_instr(&i[0]).unwrap();
    cg.buf.split_once('\n').unwrap().1.trim().to_string()
}

#[test]
fn segment_push_pop_operand_size() {
    // Issue 882. push ds / pop ds (1E, 1F) in 32-bit code move 4 bytes; pushw ds / popw ds
    // (66 1E, 66 1F) move 2 (Intel SDM PUSH/POP: the operand size decides).
    assert!(gen32_in(&[0x1e], false).starts_with("ctx.push32("));
    assert!(gen32_in(&[0x1f], false).contains("ctx.pop32()"));
    let pushw = gen32_in(&[0x66, 0x1e], false);
    assert!(pushw.starts_with("ctx.push16_flat("), "{pushw}");
    let popw = gen32_in(&[0x66, 0x1f], false);
    assert!(popw.contains("ctx.pop16_flat()"), "{popw}");
}

#[test]
fn word_push_pop_flat() {
    // Issue 903. push ax / pop ax / pushfw / popfw in 32-bit code address esp flat, not the
    // real-mode ss:sp.
    for (bytes, call) in [
        (&[0x66, 0x50][..], "ctx.push16_flat("),
        (&[0x66, 0x58][..], "ctx.pop16_flat()"),
        (&[0x66, 0x9c][..], "ctx.push16_flat("),
        (&[0x66, 0x9d][..], "ctx.pop16_flat()"),
    ] {
        let s = gen32_in(bytes, false);
        assert!(s.contains(call), "{bytes:02x?}: {s}");
    }
}

#[test]
fn flat_dos_word_pushf_tracks_if() {
    // Issue 893. pushfw/popfw in a flat DOS program save and restore the virtual IF, as
    // pushfd/popfd do.
    let push = gen32_in(&[0x66, 0x9c], true);
    assert!(push.contains("runtime::dos::if_bit()"), "{push}");
    let pop = gen32_in(&[0x66, 0x9d], true);
    assert!(pop.contains("runtime::dos::set_if_at("), "{pop}");
}

#[test]
fn flat_dos_ret_after_tail_jump() {
    // Issue 880, through a tail jump: the caller reads CF after `call 0x2000`; 0x2000 is
    // `stc; jmp 0x4000`, another function, whose `pop ebx; ret` hands the flags back. So
    // 0x4000's ret reads them, and CF is live at its entry.
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0xfb, 0x0f, 0x00, 0x00]),
        (0x1005, &[0x72, 0x09]),
        (0x1007, &[0x31, 0xc0, 0xc3]),
        (0x1010, &[0xc3]),
        (0x2000, &[0xf9, 0xe9, 0xfa, 0x1f, 0x00, 0x00]),
        (0x4000, &[0x5b, 0xc3]),
    ]);
    let part = partition(&[
        (0x1000, &[0x1000, 0x1005, 0x1007, 0x1010]),
        (0x2000, &[0x2000]),
        (0x4000, &[0x4000]),
    ]);
    let mode = flag_modes(&part, &blocks, &Default::default());
    let cfg = super::dataflow::Cfg::new(&part.funcs[2], &blocks, &part.jump_targets);
    let live = live_in_calls(&cfg, &mode).0;
    assert!(!kill_dead(&live, 0x4000).contains("flags.cf"), "{live:x?}");
}

#[test]
fn word_pop_in_function_mode() {
    // Issues 882/903 in function mode (what Duke builds): the flat word push/pop are Context
    // methods, so the function's local registers are spilled before and reloaded after.
    for bytes in [&[0x66, 0x58][..], &[0x66, 0x50], &[0x66, 0x1f]] {
        let text = gen32_in(bytes, true);
        let local = super::func::localize(&format!("{text}\n"), false, false, false);
        assert!(
            local.contains("regs.spill(&mut ctx.cpu.regs)")
                && local.contains("regs.reload(&ctx.cpu.regs)")
                && local.contains("16_flat("),
            "{bytes:02x?}: {local}"
        );
    }
}

/// A string op in function mode stores the flags in the Context, and a call doesn't: what clears
/// the direction flag clears it there too, or a function entered in the middle would copy down.
#[test]
fn direction_flag_is_cleared_in_the_context_too() {
    for (bytes, store) in [
        (&[0xfc][..], "ctx.cpu.flags.remove(Flags::DF);"),
        (&[0x9d], "ctx.cpu.flags = flags.to_flags();"),
        (&[0xfd], ""),
    ] {
        let text = gen32_in(bytes, false);
        let local = super::func::localize(&format!("{text}\n"), false, false, false);
        assert!(
            local.contains(" flags") || local.starts_with("flags"),
            "{local}"
        );
        assert!(local.trim_end().ends_with(store), "{bytes:02x?}: {local}");
        assert_eq!(
            local.contains("ctx.cpu.flags"),
            !store.is_empty(),
            "{local}"
        );
    }
}

/// The text tc generates for the 32-bit instruction in `bytes` decoded at `ip`, by `cg`.
fn gen_at(cg: &mut super::CodeGen, state: &crate::State, bytes: &[u8], ip: u32) -> String {
    let iced =
        iced_x86::Decoder::with_ip(32, bytes, ip as u64, iced_x86::DecoderOptions::NONE).decode();
    let instr = crate::Instr {
        ip: state.module.local_addr(ip),
        iced,
        hint: None,
    };
    let start = cg.buf.len();
    cg.gen_instr(&instr).unwrap();
    cg.buf.split_off(start)
}

#[test]
fn mov_ss_pairs_only_with_the_next_instruction() {
    // Issue 891. Flat DOS `mov ss, dx; mov esp, eax` switches to a stack in ss's segment
    // (esp gets ss's base); a `mov esp, eax` generated next but elsewhere (another block) is
    // a plain move.
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed); // as gen32: tests share it
    let (mut state, _) = instrs32(&[0x90]);
    state.module = crate::Module::Windows(crate::WindowsModule {
        bits: 32,
        flat_dos: true,
        ..Default::default()
    });
    let mut cg = super::CodeGen::new(&state, false, false, false);
    gen_at(&mut cg, &state, &[0x8e, 0xd2], 0x1000);
    let far = gen_at(&mut cg, &state, &[0x89, 0xc4], 0x2000);
    assert!(!far.contains("seg_base(2)"), "{far}");
    gen_at(&mut cg, &state, &[0x8e, 0xd2], 0x1000);
    let next = gen_at(&mut cg, &state, &[0x89, 0xc4], 0x1002);
    assert!(next.contains("seg_base(2)"), "{next}");
}

#[test]
fn lea_ignores_the_segment() {
    // Issue 892. Flat DOS `lea edi, es:[ebx+4]`: the effective address, no ES base (Intel SDM
    // LEA); a load through es: still adds it.
    let lea = gen32_in(&[0x26, 0x8d, 0x7b, 0x04], true);
    assert!(!lea.contains("seg_base"), "{lea}");
    assert_eq!(lea, gen32_in(&[0x8d, 0x7b, 0x04], true));
    let load = gen32_in(&[0x26, 0x8b, 0x03], true);
    assert!(load.contains("ctx.seg_base(0)"), "{load}");
}

#[test]
fn fninit_clears_condition_codes() {
    // Issue 908. fninit (DB E3) clears the status word's condition codes (Intel SDM FNINIT).
    let s = gen32_in(&[0xdb, 0xe3], false);
    assert!(s.contains("ctx.cpu.fpu.cc = 0;"), "{s}");
}

#[test]
fn flat_dos_ret_after_indirect_call() {
    // Issue 880 through a pointer: the caller reads CF after `call [eax]`; the function at
    // 0x2000 (`clc; jmp done / done: pop ebx; ret`) has its address taken, so its ret hands
    // the flags back. A function whose address isn't taken (0x3000) stays as it was.
    let blocks = blocks32(&[
        (0x1000, &[0xff, 0x10]),
        (0x1002, &[0x72, 0x0c]),
        (0x1004, &[0x31, 0xc0, 0xc3]),
        (0x1010, &[0xc3]),
        (0x2000, &[0xf8, 0xeb, 0x0d]),
        (0x2010, &[0x5b, 0xc3]),
        (0x3000, &[0xf8, 0xeb, 0x0d]),
        (0x3010, &[0x5b, 0xc3]),
    ]);
    let part = partition(&[
        (0x1000, &[0x1000, 0x1002, 0x1004, 0x1010]),
        (0x2000, &[0x2000, 0x2010]),
        (0x3000, &[0x3000, 0x3010]),
    ]);
    let mode = flag_modes(&part, &blocks, &[0x2000].into_iter().collect());
    let live = |f: usize| {
        let cfg = super::dataflow::Cfg::new(&part.funcs[f], &blocks, &part.jump_targets);
        live_in_calls(&cfg, &mode).0
    };
    assert!(!kill_dead(&live(1), 0x2010).contains("flags.cf"));
    assert!(kill_dead(&live(2), 0x3010).contains("flags.cf = false;"));
}

#[test]
fn flat_dos_ret_after_unknown_jump_and_taken_block() {
    // Issue 880 (review): a returning function that leaves by a jump with no known target
    // (`stc; jmp eax`) hands back the flags of any function whose address is taken; and an
    // address taken inside a function (0x3010, a block of 0x3000) counts as its function.
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0xfb, 0x0f, 0x00, 0x00]),
        (0x1005, &[0x72, 0x09]),
        (0x1007, &[0x31, 0xc0, 0xc3]),
        (0x1010, &[0xc3]),
        (0x2000, &[0xf9, 0xff, 0xe0]),
        (0x3000, &[0xf8, 0xeb, 0x0d]),
        (0x3010, &[0x5b, 0xc3]),
    ]);
    let part = partition(&[
        (0x1000, &[0x1000, 0x1005, 0x1007, 0x1010]),
        (0x2000, &[0x2000]),
        (0x3000, &[0x3000, 0x3010]),
    ]);
    let mode = flag_modes(&part, &blocks, &[0x3010].into_iter().collect());
    let cfg = super::dataflow::Cfg::new(&part.funcs[2], &blocks, &part.jump_targets);
    let live = live_in_calls(&cfg, &mode).0;
    assert!(!kill_dead(&live, 0x3010).contains("flags.cf"), "{live:x?}");
}

#[test]
fn flat_dos_flags_in_and_df_only_where_used() {
    // H72: flat-DOS functions that do not read/write DF must not reload all flags at entry or
    // after calls with dead arithmetic flags, while functions that read/write DF or read live
    // arithmetic flags across calls still carry them.
    //
    // 0x1000: call 0x2000; xor eax, eax; ret         (plain: dead flags after call, no DF)
    // 0x2000: mov eax, 1; ret                         (plain leaf: no flags read, no DF)
    // 0x3000: call 0x4000; jc 0x3009; xor eax, eax; ret / 0x3009: ret (reads CF after call)
    // 0x4000: stc; ret                                (returns CF to 0x3000, no DF)
    // 0x5000: std; ret                                (writes DF, no arith flags returned)
    // 0x6000: call 0x5000; movsb; ret                 (reads DF after call, dead arith flags)
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0xfb, 0x0f, 0x00, 0x00]),
        (0x1005, &[0x31, 0xc0, 0xc3]),
        (0x2000, &[0xb8, 0x01, 0x00, 0x00, 0x00, 0xc3]),
        (0x3000, &[0xe8, 0xfb, 0x0f, 0x00, 0x00]),
        (0x3005, &[0x72, 0x02]),
        (0x3007, &[0x31, 0xc0, 0xc3]),
        (0x3009, &[0xc3]),
        (0x4000, &[0xf9, 0xc3]),
        (0x5000, &[0xfd, 0xc3]),
        (0x6000, &[0xe8, 0xfb, 0xef, 0xff, 0xff]),
        (0x6005, &[0xa4, 0xc3]),
    ]);
    let part = partition(&[
        (0x1000, &[0x1000, 0x1005]),
        (0x2000, &[0x2000]),
        (0x3000, &[0x3000, 0x3005, 0x3007, 0x3009]),
        (0x4000, &[0x4000]),
        (0x5000, &[0x5000]),
        (0x6000, &[0x6000, 0x6005]),
    ]);
    super::SSE32.store(true, std::sync::atomic::Ordering::Relaxed);
    let (mut state, _) = instrs32(&[0x90]);
    state.module = crate::Module::Windows(crate::WindowsModule {
        bits: 32,
        flat_dos: true,
        ..Default::default()
    });
    super::func::find_flag_readers(&part, &blocks, &Default::default());
    let ret_depths = Default::default();
    let emit = |idx: usize| {
        let mut cg = super::CodeGen::new(&state, false, false, false);
        cg.gen_function(&part.funcs[idx], &part, &blocks, &ret_depths);
        cg.buf
    };
    let plain_caller = emit(0);
    let plain_leaf = emit(1);
    let arith_caller = emit(2);
    let arith_callee = emit(3);
    let df_writer = emit(4);
    let df_reader = emit(5);
    // Restore global CALL_FLAGS so other tests are unaffected.
    *super::flaglive::CALL_FLAGS
        .write()
        .unwrap_or_else(|e| e.into_inner()) = super::flaglive::CallFlags::Abi;

    assert!(
        plain_caller.contains(
            "if entry == 0x1000 { LFlags::default() } else { LFlags::from_flags(ctx.cpu.flags) }"
        ) && !plain_caller.contains("flags = LFlags::from_flags")
            && !plain_caller.contains("flags.df")
            && !plain_caller.contains("to_flags")
            && !plain_caller.contains("spill_arith"),
        "plain caller should not spill/reload flags or DF:\n{plain_caller}"
    );
    assert!(
        plain_leaf.contains(
            "if entry == 0x2000 { LFlags::default() } else { LFlags::from_flags(ctx.cpu.flags) }"
        ) && !plain_leaf.contains("to_flags")
            && !plain_leaf.contains("spill_arith"),
        "plain leaf should neither load at entry nor spill flags:\n{plain_leaf}"
    );
    assert!(
        arith_caller.contains("flags = LFlags::from_flags(ctx.cpu.flags);"),
        "caller reading CF after call must reload flags:\n{arith_caller}"
    );
    assert!(
        arith_callee.contains("flags.spill_arith(&mut ctx.cpu.flags);"),
        "callee returning CF without touching DF must spill arith while preserving DF:\n{arith_callee}"
    );
    assert!(
        df_writer.contains("ctx.cpu.flags.set(Flags::DF, flags.df);"),
        "DF writer with dead arith return must spill DF without forcing arith flags:\n{df_writer}"
    );
    let call_line = df_reader
        .lines()
        .find(|l| l.contains("f_5000(ctx, 0x5000)"))
        .expect("call to f_5000");
    assert!(
        call_line.contains("flags.df = ctx.cpu.flags.contains(Flags::DF);")
            && !call_line.contains("flags = LFlags::from_flags(ctx.cpu.flags);"),
        "DF reader after dead-arith call must reload only DF:\n{call_line}"
    );
}
