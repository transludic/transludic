//! Point 3B merge audit tests: AF liveness combined with exit-flag dropping (`with_call_reads`)
//! and entry-flag clearing (`IR_FLAGS_CLEAR` / `IR_FLAGS_CLEAR_DF`).
//!
//! 1. All 6 AF readers (`aaa`, `aas`, `daa`, `das`, `lahf`, `pushf`/`pushfd`), plus `rep movsd`
//!    between an AF writer and reader, produce exact Intel SDM AF even when the function drops
//!    flags on `ret` (`with_call_reads(empty, false)`).
//! 2. Ordinary `add`/`sub`/`cmp`/`comisd`, tail jumps out of a function, and arithmetic before a
//!    call followed by a post-call AF reader emit zero AF computations.
//! 3. `runtime::tcir::enter_body` with `IR_FLAGS_CLEAR_DF` preserves incoming AF into compiled
//!    `aaa` / `aas` register bodies while clearing DF.

use std::collections::{BTreeSet, HashMap, HashSet};

use iced_x86::code_asm::*;
use runtime::codemap::{EnterFn, IR_FLAGS_CLEAR_DF};
use runtime::{CPU, CodeMap, Context, Flags, Memory};

use crate::calls::X86_64;
use crate::ir::Region;
use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_body::{at, link_regions};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, STACK, assemble, b, blocks_of, install_leaf, load_modules, stubs,
};
use crate::{front, ir, llvm};

fn lower_tc_with_call_reads(bytes: &[u8], ret_reads: bool) -> ir::Region {
    let blocks = tc_blocks(&[(0x1000, bytes)]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(0x1000, &refs)
        .expect("form")
        .with_call_reads(HashSet::new(), ret_reads);
    let (r, st) = front::tcfn::lower(&f);
    assert_eq!(st.fallbacks, 0);
    ir::verify(&r).unwrap();
    r
}

fn count_const(r: &ir::Region, val: u32) -> usize {
    r.blocks
        .iter()
        .flat_map(|b| &b.ops)
        .filter(|op| matches!(op, ir::Op::Const(c) if *c == val))
        .count()
}

/// Ordinary ops, tail jumps, and pre-call arithmetic before a post-call AF reader must NOT emit
/// AF computation under either `ret_reads = false` or `ret_reads = true`.
#[test]
fn no_af_on_ordinary_ops_tail_jumps_or_pre_call_arithmetic() {
    let cases: &[(&str, fn(&mut CodeAssembler) -> Result<(), IcedError>)] = &[
        ("add", |a| {
            a.add(eax, ecx)?;
            a.ret()
        }),
        ("sub", |a| {
            a.sub(eax, ecx)?;
            a.ret()
        }),
        ("cmp", |a| {
            a.cmp(eax, ecx)?;
            a.ret()
        }),
        ("comisd", |a| {
            a.comisd(xmm0, xmm1)?;
            a.ret()
        }),
        ("tail_jump", |a| {
            a.add(eax, ecx)?;
            a.jmp(0x2000u64)
        }),
        // Pre-call arithmetic must NOT compute AF just because a post-call `pushfd` or `lahf`
        // follows `call` in the same function (Point 3B fix in `front.rs::af_liveness`).
        ("pre_call_then_pushfd", |a| {
            a.add(eax, ecx)?;
            a.call(0x2000u64)?;
            a.pushfd()?;
            a.pop(edx)?;
            a.ret()
        }),
        ("pre_call_then_lahf", |a| {
            a.sub(eax, ecx)?;
            a.call(0x2000u64)?;
            a.lahf()?;
            a.ret()
        }),
    ];
    for &(name, build) in cases {
        for ret_reads in [false, true] {
            let mut a = CodeAssembler::new(32).unwrap();
            build(&mut a).unwrap();
            let bytes = a.assemble(0x1000).unwrap();
            let r = lower_tc_with_call_reads(&bytes, ret_reads);
            assert_eq!(
                count_const(&r, !(0x8d5u32)),
                0,
                "{name} (ret_reads={ret_reads}): unexpected 6-flag mask !(0x8d5)"
            );
            assert_eq!(
                count_const(&r, 0x10),
                0,
                "{name} (ret_reads={ret_reads}): unexpected AF extraction 0x10"
            );
        }
    }

    // Contrast: arithmetic AFTER the call before `lahf` MUST compute AF (once, not twice).
    let mut a = CodeAssembler::new(32).unwrap();
    a.add(eax, ecx).unwrap();
    a.call(0x2000u64).unwrap();
    a.add(al, bl).unwrap();
    a.lahf().unwrap();
    a.ret().unwrap();
    let bytes = a.assemble(0x1000).unwrap();
    let r = lower_tc_with_call_reads(&bytes, false);
    assert_eq!(
        count_const(&r, !(0x8d5u32)),
        1,
        "only post-call `add al, bl` should compute AF"
    );
}

/// `add al, bl; push T; ret` with T in the same function: `daa` at T reads the add's AF, though no
/// caller of the function reads any. Without a reader at T nothing computes it.
#[test]
fn af_lives_across_a_return_within_the_function() {
    for (at_t, want) in [(&[0x27u8, 0xc3][..], 1), (&[0x90, 0xc3], 0)] {
        // 1000: add al, bl; push 0x1010; ret
        let blocks = tc_blocks(&[
            (0x1000, &[0x00, 0xd8, 0x68, 0x10, 0x10, 0, 0, 0xc3][..]),
            (0x1010, at_t),
        ]);
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let f = front::tcfn::form(0x1000, &refs)
            .expect("form")
            .with_call_reads(HashSet::new(), false)
            .with_af_reads(HashSet::new(), false);
        let (r, st) = front::tcfn::lower(&f);
        assert_eq!(st.fallbacks, 0);
        ir::verify(&r).unwrap();
        assert_eq!(count_const(&r, !(0x8d5u32)), want, "{at_t:02x?}");
    }
}

/// All 6 AF readers (`aaa`, `aas`, `daa`, `das`, `lahf`, `pushf`/`pushfd`), plus `rep movsd`
/// preserving AF across a bulk copy, compute exact Intel SDM AF even when `ret` drops flags
/// (`with_call_reads(empty, false)` and `return_flags(empty)`).
#[test]
fn all_af_readers_work_when_exit_flags_dropped() {
    let _serial = crate::tests_exec::serial();
    let cases: Vec<(&str, fn(&mut CodeAssembler) -> Result<(), IcedError>)> = vec![
        ("add_aaa", |a| {
            a.add(al, cl)?;
            a.aaa()?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
        ("sub_aas", |a| {
            a.sub(al, cl)?;
            a.aas()?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
        ("add_daa", |a| {
            a.add(al, cl)?;
            a.daa()?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
        ("sub_das", |a| {
            a.sub(al, cl)?;
            a.das()?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
        ("add_lahf", |a| {
            a.add(al, cl)?;
            a.lahf()?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
        ("sub_pushfd", |a| {
            a.sub(al, cl)?;
            a.pushfd()?;
            a.pop(edx)?;
            a.and(edx, 0x10)?;
            a.mov(dword_ptr(edi), edx)?;
            a.ret()
        }),
        ("add_pushf", |a| {
            a.add(al, cl)?;
            a.pushf()?;
            a.pop(dx)?;
            a.movzx(edx, dx)?;
            a.and(edx, 0x10)?;
            a.mov(dword_ptr(edi), edx)?;
            a.ret()
        }),
        ("add_rep_movsd_lahf", |a| {
            a.add(al, cl)?;
            a.rep().movsd()?;
            a.lahf()?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
        ("add_rep_movsd_aaa", |a| {
            a.add(al, cl)?;
            a.rep().movsd()?;
            a.aaa()?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
    ];

    let pairs: [(u8, u8); 4] = [(0x09, 0x08), (0x09, 0x01), (0x10, 0x01), (0x25, 0x37)];
    for (name, build) in cases {
        let ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let code = assemble(&b(build), CODE, name);
        ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
        let blocks = blocks_of(&code, CODE, &[]);
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = front::tcfn::form(CODE, &refs)
            .unwrap()
            .with_call_reads(HashSet::new(), false);
        let (r, st) = front::tcfn::lower(&formed);
        assert_eq!(st.fallbacks, 0, "{name}");
        ir::verify(&r).unwrap();

        let regions = [r];
        let Some(mut l) = link_regions(
            &format!("merge_af_{name}"),
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.return_flags(BTreeSet::new());
                plan.read_flags(BTreeSet::new());
            },
        ) else {
            return;
        };
        // Verify exit flags are actually dropped in the register body (`tr_1000` must not store
        // to `%st + 52` before returning).
        let tr_start = l.text[0].find("define ").unwrap();
        assert!(
            !l.text[0][tr_start..].contains("getelementptr i8, ptr %st, i64 52"),
            "{name}: unexpected S_FLAGS store when exit flags are dropped:\n{}",
            l.text[0]
        );

        for (x, y) in pairs {
            // Compare compiled vs interpreter on architectural registers & memory (flags at ret
            // are intentionally dropped, so verify the stored result at `[DATA+0x40]` directly
            // against both the interpreter and Intel SDM!).
            let reset = |ctx: &mut Context| {
                crate::tests_tcexec_fns::init(ctx, 2);
                ctx.depth = 2;
                ctx.unwinding = false;
                ctx.cpu.regs.eax = x as u32;
                ctx.cpu.regs.ecx = if name.contains("rep_movsd") {
                    // Use cl = y with small rep count: ecx = y & 0x3f works for all pairs.
                    y as u32
                } else {
                    y as u32
                };
                ctx.cpu.regs.esi = DATA;
                ctx.cpu.regs.edi = DATA + 0x40;
                ctx.cpu.flags.remove(Flags::DF);
            };
            reset(&mut l.ctx);
            let _ = crate::tests_tcexec_fns::interp_until(&mut l.ctx, CODE, 100_000, Some(DONE))
                .unwrap();
            let want_eax = l.ctx.cpu.regs.eax;
            let want_edx = l.ctx.cpu.regs.edx;
            let want_mem = l.ctx.memory.read::<u32>(l.ctx.cpu.regs.edi);

            reset(&mut l.ctx);
            let pc = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
            assert_eq!(pc, DONE, "{name}");
            assert_eq!(l.ctx.cpu.regs.eax, want_eax, "{name} ({x:#x}, {y:#x}) eax");
            assert_eq!(l.ctx.cpu.regs.edx, want_edx, "{name} ({x:#x}, {y:#x}) edx");
            assert_eq!(
                l.ctx.memory.read::<u32>(l.ctx.cpu.regs.edi),
                want_mem,
                "{name} ({x:#x}, {y:#x}) [edi]"
            );

            // Independent Intel SDM checks for `lahf` / `pushfd` / `pushf`.
            if name == "add_lahf" || name == "add_rep_movsd_lahf" {
                let want_af = ((x ^ y ^ x.wrapping_add(y)) & 0x10) != 0;
                assert_eq!(((l.ctx.cpu.regs.eax >> 8) & 0x10) != 0, want_af, "{name}");
            } else if name == "sub_pushfd" {
                let want_af = ((x ^ y ^ x.wrapping_sub(y)) & 0x10) as u32;
                assert_eq!(l.ctx.cpu.regs.edx, want_af, "{name}");
            } else if name == "add_pushf" {
                let want_af = ((x ^ y ^ x.wrapping_add(y)) & 0x10) as u32;
                assert_eq!(l.ctx.cpu.regs.edx, want_af, "{name}");
            }
        }
    }
}

/// `enter_body` with `IR_FLAGS_CLEAR_DF` preserves incoming `Flags::AF` into a compiled `aaa` or
/// `aas` register body while clearing `Flags::DF` (Intel SDM Vol. 2A AAA / AAS).
#[test]
fn enter_body_clear_df_preserves_af_into_aaa_and_aas() {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    let r_aaa = install_leaf(
        &mut ctx,
        at(0),
        b(|a| {
            a.aaa()?;
            a.ret()
        }),
    );
    let r_aas = install_leaf(
        &mut ctx,
        at(1),
        b(|a| {
            a.aas()?;
            a.ret()
        }),
    );
    let regions = [r_aaa, r_aas];
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(&X86_64);
    plan.read_flags([at(0), at(1)].into());
    plan.return_flags([at(0), at(1)].into());
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let texts: Vec<String> = regions
        .iter()
        .map(|r| {
            llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                .1
                .expect("x86_64 body")
        })
        .collect();
    let exports = format!(
        "{}{}{}\
         @tcx_enter = dso_local constant ptr @tcir_enter\n\
         @tcx_aaa = dso_local constant ptr @tr_{:x}\n\
         @tcx_aas = dso_local constant ptr @tr_{:x}\n",
        llvm::tcir_enter_only(&X86_64),
        X86_64.declare(&format!("tr_{:x}", at(0))),
        X86_64.declare(&format!("tr_{:x}", at(1))),
        at(0),
        at(1),
    );
    let st = stubs(&BTreeSet::new());
    let mods: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        .chain([exports.as_str(), st.as_str()])
        .collect();
    let Some(m) = load_modules(&mods, "merge_af_entry_aaa_aas", &[at(0), at(1)]) else {
        return;
    };
    let enter_ptr = unsafe { *(m.dlsym_ptr("tcx_enter") as *const *const u8) };
    let enter_fn: EnterFn = unsafe { std::mem::transmute(enter_ptr) };
    let body_aaa = unsafe { *(m.dlsym_ptr("tcx_aaa") as *const *const u8) };
    let body_aas = unsafe { *(m.dlsym_ptr("tcx_aas") as *const *const u8) };

    // Intel SDM AAA: AL=0x05, AH=0x00, AF=1 -> AL=(0x05+6)&0xf=0x0b, AH=1, CF=1, AF=1; DF cleared.
    ctx.cpu = CPU::default();
    ctx.cpu.regs.eax = 0x0005;
    ctx.cpu.flags = Flags::AF | Flags::DF;
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    let r = unsafe {
        runtime::tcir::enter_body(&mut ctx, at(0), body_aaa, IR_FLAGS_CLEAR_DF, enter_fn)
    };
    assert_eq!(r, DONE);
    assert_eq!(ctx.cpu.regs.eax, 0x010b);
    assert!(ctx.cpu.flags.contains(Flags::CF | Flags::AF));
    assert!(!ctx.cpu.flags.contains(Flags::DF));

    // Intel SDM AAA: AL=0x05, AH=0x00, AF=0 -> unchanged (AL=0x05, AH=0, CF=0, AF=0).
    ctx.cpu = CPU::default();
    ctx.cpu.regs.eax = 0x0005;
    ctx.cpu.flags = Flags::DF;
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    let r = unsafe {
        runtime::tcir::enter_body(&mut ctx, at(0), body_aaa, IR_FLAGS_CLEAR_DF, enter_fn)
    };
    assert_eq!(r, DONE);
    assert_eq!(ctx.cpu.regs.eax, 0x0005);
    assert!(!ctx.cpu.flags.contains(Flags::CF));
    assert!(!ctx.cpu.flags.contains(Flags::DF));

    // Intel SDM AAS: AL=0x05, AH=0x02, AF=1 -> AX = 0x0205 - 6 = 0x01ff, AH = 0x01 - 1 = 0x00,
    // AL = 0xff & 0x0f = 0x0f -> EAX = 0x000f, CF=1, AF=1; DF cleared.
    ctx.cpu = CPU::default();
    ctx.cpu.regs.eax = 0x0205;
    ctx.cpu.flags = Flags::AF | Flags::DF;
    ctx.cpu.regs.esp = STACK;
    ctx.memory.write::<u32>(STACK, DONE);
    let r = unsafe {
        runtime::tcir::enter_body(&mut ctx, at(1), body_aas, IR_FLAGS_CLEAR_DF, enter_fn)
    };
    assert_eq!(r, DONE);
    assert_eq!(ctx.cpu.regs.eax, 0x000f);
    assert!(ctx.cpu.flags.contains(Flags::CF | Flags::AF));
    assert!(!ctx.cpu.flags.contains(Flags::DF));
}

/// Cross-block `add al, cl; jmp L1` -> `L1: clc; daa; ret` and `sub al, cl; jmp L1` ->
/// `L1: stc; das; ret` must preserve AF across the block edge even when `clc`/`stc` kills CF
/// before `daa`/`das` and the function drops exit flags (`ret_reads = false`).
#[test]
fn cross_block_clc_daa_and_stc_das_preserve_af() {
    let _serial = crate::tests_exec::serial();
    let cases: Vec<(&str, fn(&mut CodeAssembler) -> Result<(), IcedError>)> = vec![
        ("clc_daa", |a| {
            let mut l1 = a.create_label();
            a.add(al, cl)?;
            a.jmp(l1)?;
            a.nop()?;
            a.set_label(&mut l1)?;
            a.clc()?;
            a.daa()?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
        ("stc_das", |a| {
            let mut l1 = a.create_label();
            a.sub(al, cl)?;
            a.jmp(l1)?;
            a.nop()?;
            a.set_label(&mut l1)?;
            a.stc()?;
            a.das()?;
            a.mov(dword_ptr(edi), eax)?;
            a.ret()
        }),
    ];

    let pairs: [(u8, u8); 4] = [(0x09, 0x08), (0x09, 0x01), (0x10, 0x01), (0x25, 0x37)];
    for (name, build) in cases {
        let ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let code = assemble(&b(build), CODE, name);
        ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
        let blocks = blocks_of(&code, CODE, &[]);
        assert!(blocks.len() >= 2, "{name}: expected multi-block CFG");
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = front::tcfn::form(CODE, &refs)
            .unwrap()
            .with_call_reads(HashSet::new(), false);
        let (r, st) = front::tcfn::lower(&formed);
        assert_eq!(st.fallbacks, 0, "{name}");
        ir::verify(&r).unwrap();

        let regions = [r];
        let Some(mut l) = link_regions(
            &format!("merge_af_xblk_{name}"),
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.return_flags(BTreeSet::new());
                plan.read_flags(BTreeSet::new());
            },
        ) else {
            return;
        };
        for (x, y) in pairs {
            let reset = |ctx: &mut Context| {
                crate::tests_tcexec_fns::init(ctx, 2);
                ctx.depth = 2;
                ctx.unwinding = false;
                ctx.cpu.regs.eax = x as u32;
                ctx.cpu.regs.ecx = y as u32;
                ctx.cpu.regs.edi = DATA + 0x40;
                ctx.cpu.flags.remove(Flags::DF);
            };
            reset(&mut l.ctx);
            crate::tests_tcexec_fns::interp_until(&mut l.ctx, CODE, 100_000, Some(DONE)).unwrap();
            let want_eax = l.ctx.cpu.regs.eax;
            let want_mem = l.ctx.memory.read::<u32>(DATA + 0x40);

            reset(&mut l.ctx);
            let pc = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
            assert_eq!(pc, DONE, "{name}");
            assert_eq!(l.ctx.cpu.regs.eax, want_eax, "{name} ({x:#x}, {y:#x}) eax");
            assert_eq!(
                l.ctx.memory.read::<u32>(DATA + 0x40),
                want_mem,
                "{name} ({x:#x}, {y:#x}) [edi]"
            );
        }
    }
}

/// Cross-function and split-chunk AF propagation using `Formed::with_af_reads`:
/// 1. Caller (`add al, cl; call aaa_callee`) -> compiled `aaa_callee`.
/// 2. Tail-jump caller (`add al, cl; jmp aaa_callee`) -> compiled `aaa_callee`.
/// 3. Caller (`call add_callee; clc; daa`) <- compiled `add_callee` returning AF.
/// 4. Split chunk 1 (`add al, cl; jmp chunk2`) -> split chunk 2 (`clc; daa`).
#[test]
fn cross_function_and_split_chunk_af_propagation() {
    let _serial = crate::tests_exec::serial();
    let pairs: [(u8, u8); 4] = [(0x09, 0x08), (0x09, 0x01), (0x10, 0x01), (0x25, 0x37)];

    let lower_at = |ctx: &mut Context,
                    pc: u32,
                    name: &str,
                    build: fn(&mut CodeAssembler) -> Result<(), IcedError>,
                    call_reads: HashSet<u32>,
                    ret_reads: bool,
                    af_reads: HashSet<u32>,
                    af_ret: bool|
     -> Region {
        let code = assemble(&b(build), pc, name);
        ctx.memory.bytes[pc as usize..][..code.len()].copy_from_slice(&code);
        let blocks = blocks_of(&code, pc, &[]);
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = front::tcfn::form(pc, &refs)
            .unwrap()
            .with_call_reads(call_reads, ret_reads)
            .with_af_reads(af_reads, af_ret);
        let (r, st) = front::tcfn::lower(&formed);
        assert_eq!(st.fallbacks, 0, "{name}");
        ir::verify(&r).unwrap();
        r
    };

    // Case 1 & 2: caller -> `aaa` callee via `call` and tail `jmp`.
    for (tag, is_tail) in [("call_aaa", false), ("tail_jmp_aaa", true)] {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let r0 = if is_tail {
            lower_at(
                &mut ctx,
                at(0),
                tag,
                |a| {
                    a.add(al, cl)?;
                    a.jmp(at(1) as u64)
                },
                HashSet::from([at(1)]),
                false,
                HashSet::from([at(1)]),
                false,
            )
        } else {
            lower_at(
                &mut ctx,
                at(0),
                tag,
                |a| {
                    a.add(al, cl)?;
                    a.call(at(1) as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                HashSet::from([at(1)]),
                false,
                HashSet::from([at(1)]),
                false,
            )
        };
        let r1 = lower_at(
            &mut ctx,
            at(1),
            "aaa_callee",
            |a| {
                a.aaa()?;
                a.mov(dword_ptr(edi), eax)?;
                a.ret()
            },
            HashSet::new(),
            false,
            HashSet::new(),
            false,
        );
        let regions = [r0, r1];
        let Some(mut l) = link_regions(
            &format!("merge_af_{tag}"),
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.return_flags(BTreeSet::new());
                plan.read_flags(BTreeSet::from([at(1)]));
            },
        ) else {
            return;
        };
        for (x, y) in pairs {
            let reset = |ctx: &mut Context| {
                crate::tests_tcexec_fns::init(ctx, 2);
                ctx.depth = 2;
                ctx.unwinding = false;
                ctx.cpu.regs.eax = x as u32;
                ctx.cpu.regs.ecx = y as u32;
                ctx.cpu.regs.edi = DATA + 0x40;
                ctx.cpu.flags.remove(Flags::DF);
            };
            reset(&mut l.ctx);
            crate::tests_tcexec_fns::interp_until(&mut l.ctx, at(0), 100_000, Some(DONE)).unwrap();
            let want_eax = l.ctx.cpu.regs.eax;
            reset(&mut l.ctx);
            let pc = runtime::tcir::enter(&mut l.ctx, at(0), at(0), l.m.fns[0]);
            assert_eq!(pc, DONE, "{tag}");
            assert_eq!(l.ctx.cpu.regs.eax, want_eax, "{tag} ({x:#x}, {y:#x})");
        }
    }

    // Case 3: compiled callee (`add al, cl; ret`) returning AF to `call; clc; daa` caller.
    {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let r0 = lower_at(
            &mut ctx,
            at(0),
            "caller_clc_daa",
            |a| {
                a.call(at(1) as u64)?;
                a.clc()?;
                a.daa()?;
                a.mov(dword_ptr(edi), eax)?;
                a.ret()
            },
            HashSet::new(),
            false,
            HashSet::new(),
            false,
        );
        // Verify `call` in `r0` kept AF alive (`flags_dead == false` and `flags_carry_only == false`).
        let call = r0
            .blocks
            .iter()
            .find_map(|blk| match blk.ops.last() {
                Some(ir::Op::Call(c)) => Some(c),
                _ => None,
            })
            .expect("call op");
        assert!(
            !call.flags_dead,
            "call before `clc; daa` must NOT set flags_dead"
        );
        assert!(
            !call.flags_carry_only,
            "call before `clc; daa` must NOT set flags_carry_only"
        );

        let r1 = lower_at(
            &mut ctx,
            at(1),
            "callee_add_ret_af",
            |a| {
                a.add(al, cl)?;
                a.ret()
            },
            HashSet::new(),
            true,
            HashSet::new(),
            true,
        );
        let regions = [r0, r1];
        let Some(mut l) = link_regions(
            "merge_af_callee_ret",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.return_flags(BTreeSet::from([at(1)]));
                plan.read_flags(BTreeSet::new());
            },
        ) else {
            return;
        };
        for (x, y) in pairs {
            let reset = |ctx: &mut Context| {
                crate::tests_tcexec_fns::init(ctx, 2);
                ctx.depth = 2;
                ctx.unwinding = false;
                ctx.cpu.regs.eax = x as u32;
                ctx.cpu.regs.ecx = y as u32;
                ctx.cpu.regs.edi = DATA + 0x40;
                ctx.cpu.flags.remove(Flags::DF);
            };
            reset(&mut l.ctx);
            crate::tests_tcexec_fns::interp_until(&mut l.ctx, at(0), 100_000, Some(DONE)).unwrap();
            let want_eax = l.ctx.cpu.regs.eax;
            reset(&mut l.ctx);
            let pc = runtime::tcir::enter(&mut l.ctx, at(0), at(0), l.m.fns[0]);
            assert_eq!(pc, DONE);
            assert_eq!(l.ctx.cpu.regs.eax, want_eax, "callee_ret ({x:#x}, {y:#x})");
        }
    }

    // Case 4: split-chunk AF hand-off (chunk 1: `add al, cl; jmp chunk2`, chunk 2: `clc; daa`).
    {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let r0 = lower_at(
            &mut ctx,
            at(0),
            "split_chunk1",
            |a| {
                a.add(al, cl)?;
                a.jmp(at(1) as u64)
            },
            HashSet::from([at(1)]),
            true,
            HashSet::from([at(1)]),
            false,
        );
        let r1 = lower_at(
            &mut ctx,
            at(1),
            "split_chunk2",
            |a| {
                a.clc()?;
                a.daa()?;
                a.mov(dword_ptr(edi), eax)?;
                a.ret()
            },
            HashSet::new(),
            false,
            HashSet::new(),
            false,
        );
        let regions = [r0, r1];
        let Some(mut l) = link_regions(
            "merge_af_split_chunk",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.return_flags(BTreeSet::from([at(0)]));
                plan.read_flags(BTreeSet::from([at(1)]));
            },
        ) else {
            return;
        };
        for (x, y) in pairs {
            let reset = |ctx: &mut Context| {
                crate::tests_tcexec_fns::init(ctx, 2);
                ctx.depth = 2;
                ctx.unwinding = false;
                ctx.cpu.regs.eax = x as u32;
                ctx.cpu.regs.ecx = y as u32;
                ctx.cpu.regs.edi = DATA + 0x40;
                ctx.cpu.flags.remove(Flags::DF);
            };
            reset(&mut l.ctx);
            crate::tests_tcexec_fns::interp_until(&mut l.ctx, at(0), 100_000, Some(DONE)).unwrap();
            let want_eax = l.ctx.cpu.regs.eax;
            reset(&mut l.ctx);
            let pc = runtime::tcir::enter(&mut l.ctx, at(0), at(0), l.m.fns[0]);
            assert_eq!(pc, DONE);
            assert_eq!(l.ctx.cpu.regs.eax, want_eax, "split_chunk ({x:#x}, {y:#x})");
        }
    }
}
