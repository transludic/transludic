//! Point 3C merge audit tests: `ldmxcsr`, `stmxcsr`, 16-bit `lea`, 16-bit `shld`, and 16-bit
//! `shrd` in the new function forms added by `ccc4195c7`:
//! - register-form bodies (`@tcir_enter`) with strict GPR liveness (`BodyFacts::fill_regs`) and
//!   `normal_ret`;
//! - alloca-promoted stack frames (`facts_frame.rs` / `llvm_frame.rs`, both x86-64 execution and
//!   Wasm32 IR);
//! - indirect calls through `@tr_via` (cold `@tcir_call` fallback and warm `FuncCacheSlot::ir`
//!   direct hit).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use iced_x86::code_asm::*;
use runtime::codemap::IR_FLAGS_CLEAR;
use runtime::{CPU, CodeMap, Context, FuncCacheSlot, Memory};

use crate::calls::{WASM32, X86_64};
use crate::facts::frame::{Around, Frame};
use crate::facts::{self, Options};
use crate::ir::Region;
use crate::llvm::{self, Addresses, BodyFacts};
use crate::tests_facts::{Body, STRICT};
use crate::tests_tcexec_body::{at, link_regions, none};
use crate::tests_tcexec_fns::{
    DATA, DONE, WVALS, b, check_linked_call, install_leaf, load_modules, stubs,
};

fn strict_body_facts(regions: &[Region]) -> BodyFacts {
    let refs: Vec<&Region> = regions.iter().collect();
    let opt = Options {
        mode: facts::Mode::Strict,
        div_side: false,
        table_side: true,
        callee_keeps: false,
        pointer: facts::POINTER_UNKNOWN,
        pointer_flags: false,
        fault_flags: false,
        pointer_tails: true,
        pointer_regs: facts::POINTER_REGS_UNKNOWN,
        pointer_pass: facts::POINTER_PASS_UNKNOWN,
        pops: true,
    };
    let analyzed = facts::analyze_closed(
        &refs,
        opt,
        &|_| None,
        &|_| false,
        [0; 3],
        facts::POINTER_REGS_OUTSIDE,
    )
    .0;
    let direct: BTreeSet<u32> = [at(0)].into_iter().collect();
    let callers = facts::Callers {
        open: &|_| false,
        direct: &direct,
        indirect: 0,
        whole: &|_| None,
    };
    let mut bodies = BodyFacts::default();
    bodies.normal_ret = Some(llvm::prove_normal_returns(regions.iter()));
    bodies.fill_regs(&analyzed, &callers, facts::SAVED | 0b101);
    bodies
}

fn analyze_frames(regions: &[Region]) -> BTreeMap<u32, Frame> {
    let opt = Options {
        pops: true,
        ..STRICT
    };
    let refs: Vec<&Region> = regions.iter().collect();
    let analyzed = facts::analyze(&refs, opt, &|_| None);
    analyzed.frames(
        opt,
        &Around {
            open: &|_| false,
            unseen: &|_| false,
            skip: &|_| false,
        },
    )
}

/// `ldmxcsr` and `stmxcsr` inside:
/// 1. register bodies with strict GPR liveness & `normal_ret`,
/// 2. an alloca-promoted frame storing/reloading MXCSR through a promoted 4-byte `[ebp-8]` slot,
/// 3. an indirect call via `@tr_via` (both cold miss and warm cached IR hit).
#[test]
fn ldmxcsr_and_stmxcsr_in_register_bodies_alloca_frames_and_tr_via() {
    let _serial = crate::tests_exec::serial();

    // 1. Register bodies with strict GPR liveness & normal_ret.
    {
        let caller = b(|a| {
            a.mov(dword_ptr(DATA), 0x7f80)?; // RTZ
            a.mov(esi, DATA)?;
            a.mov(edi, DATA + 0x10)?;
            a.call(at(1) as u64)?;
            a.mov(eax, dword_ptr(DATA + 0x10))?;
            a.xor(eax, dword_ptr(DATA + 0x14))?;
            a.ret()
        });
        let callee = b(|a| {
            a.stmxcsr(dword_ptr(edi))?;
            a.ldmxcsr(dword_ptr(esi))?;
            a.stmxcsr(dword_ptr(edi + 4))?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), caller),
            install_leaf(&mut ctx, at(1), callee),
        ];
        let bodies = strict_body_facts(&regions);
        let Some(mut l) = link_regions(
            "merge_mxcsr_regbody",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.bodies = bodies;
                plan.return_flags([at(0)].into());
                plan.read_flags(BTreeSet::new());
            },
        ) else {
            return;
        };
        check_linked_call(&mut l.ctx, &l.m, at(0), DONE, |ctx| {
            ctx.cpu.mxcsr = 0x1f80;
        });
        assert_eq!(l.ctx.cpu.mxcsr, 0x7f80);
        assert_eq!(l.ctx.memory.read::<u32>(DATA + 0x10), 0x1f80);
        assert_eq!(l.ctx.memory.read::<u32>(DATA + 0x14), 0x7f80);
    }

    // 2. Alloca-promoted frame saving/modifying/restoring MXCSR in promoted local `[ebp-8]`.
    {
        let frame_fn: Body = |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.push(ebx)?;
            a.sub(esp, 8)?;
            a.stmxcsr(dword_ptr(ebp - 8))?; // write 1
            a.mov(ebx, dword_ptr(ebp - 8))?; // read 1
            a.or(ebx, 0x6000)?; // set RTZ bits
            a.mov(dword_ptr(ebp - 8), ebx)?; // write 2
            a.ldmxcsr(dword_ptr(ebp - 8))?; // read 2
            a.call(at(1) as u64)?;
            a.stmxcsr(dword_ptr(edi))?;
            a.mov(eax, dword_ptr(ebp - 8))?; // read 3 -> ensures promotion on x86-64
            a.add(esp, 8)?;
            a.pop(ebx)?;
            a.pop(ebp)?;
            a.ret()
        };
        let leaf: Body = |a| {
            a.stmxcsr(dword_ptr(edi + 4))?;
            a.ret()
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), Box::new(frame_fn)),
            install_leaf(&mut ctx, at(1), Box::new(leaf)),
        ];
        let frames = analyze_frames(&regions);
        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut wasm_plan = llvm::Indirect::new(&regions, &[], |_| true);
        wasm_plan.frames = Some(frames.clone());
        wasm_plan.addresses = Addresses::Flat;
        wasm_plan.wasm = true;
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let wasm_ll = llvm::module_tc_body(&regions[0], &by_pc, &resolve, &wasm_plan, &WASM32);
        assert!(wasm_ll.contains("%fslot_0 = alloca i32"), "{wasm_ll}");

        let Some(mut l) = link_regions(
            "merge_mxcsr_alloca",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.frames = Some(frames);
                plan.addresses = Addresses::Flat;
            },
        ) else {
            return;
        };
        assert!(l.text[0].contains("%fslot_0 = alloca i32"), "{}", l.text[0]);
        check_linked_call(&mut l.ctx, &l.m, at(0), DONE, |ctx| {
            ctx.cpu.mxcsr = 0x1f80;
            ctx.cpu.regs.edi = DATA + 0x20;
        });
        assert_eq!(l.ctx.cpu.mxcsr, 0x7f80);
        assert_eq!(l.ctx.memory.read::<u32>(DATA + 0x20), 0x7f80);
        assert_eq!(l.ctx.memory.read::<u32>(DATA + 0x24), 0x7f80);
    }

    // 3. Indirect call via `@tr_via` (cold miss and warm cached IR hit).
    {
        let caller = b(|a| {
            a.mov(ebx, dword_ptr(DATA))?;
            a.call(ebx)?;
            a.stmxcsr(dword_ptr(edi + 4))?;
            a.ret()
        });
        let callee = b(|a| {
            a.ldmxcsr(dword_ptr(esi))?;
            a.stmxcsr(dword_ptr(edi))?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), caller),
            install_leaf(&mut ctx, at(1), callee),
        ];
        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
        plan.registers = Some(&X86_64);
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let texts: Vec<String> = regions
            .iter()
            .map(|r| {
                llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                    .1
                    .expect("x86_64 body")
            })
            .collect();
        assert!(texts[0].contains("@tr_via("), "{}", texts[0]);
        let export = format!(
            "{}@tcx_tr1 = dso_local constant ptr @tr_{:x}\n",
            X86_64.declare(&format!("tr_{:x}", at(1))),
            at(1)
        );
        let st = stubs(&BTreeSet::new());
        let mods: Vec<&str> = texts
            .iter()
            .map(String::as_str)
            .chain([export.as_str(), st.as_str()])
            .collect();
        let Some(m) = load_modules(&mods, "merge_mxcsr_tr_via", &[at(0)]) else {
            return;
        };
        let body1 = unsafe { *(m.dlsym_ptr("tcx_tr1") as *const *const u8) };
        let slot = (at(1).wrapping_mul(0x9E37_79B1) >> (32 - runtime::FUNC_CACHE.trailing_zeros()))
            as usize;

        for warm in [false, true] {
            ctx.clear_func_cache();
            if warm {
                ctx.func_cache[slot] = FuncCacheSlot::ir(at(1), body1, at(1), IR_FLAGS_CLEAR);
            }
            m.reset_extern_calls("tcir_call");
            check_linked_call(&mut ctx, &m, at(0), DONE, |ctx| {
                ctx.cpu.mxcsr = 0x1f80;
                ctx.cpu.regs.esi = DATA + 8;
                ctx.cpu.regs.edi = DATA + 0x10;
                ctx.memory.write::<u32>(DATA, at(1));
                ctx.memory.write::<u32>(DATA + 8, 0x5f80);
            });
            assert_eq!(m.extern_calls("tcir_call"), if warm { 0 } else { 1 });
            assert_eq!(ctx.cpu.mxcsr, 0x5f80);
            assert_eq!(ctx.memory.read::<u32>(DATA + 0x10), 0x5f80);
            assert_eq!(ctx.memory.read::<u32>(DATA + 0x14), 0x5f80);
        }
    }
}

/// 16-bit `lea` (`lea ax, [...]`) in register bodies with strict GPR liveness (preserving upper
/// 16 bits via `pass_bits` when full `eax` is read), in frame functions (`lea ax, [ebp-8]`), and
/// through `@tr_via` indirect calls.
#[test]
fn lea16_in_register_bodies_frames_and_tr_via() {
    let _serial = crate::tests_exec::serial();

    // 1. Register bodies with strict GPR liveness & normal_ret.
    {
        let caller = b(|a| {
            // Call at(1) with known upper 16 bits in EAX; caller reads full EAX -> EAX must stay live!
            a.mov(eax, 0xabcd_0000_u32)?;
            a.call(at(1) as u64)?;
            a.mov(dword_ptr(edi), eax)?;
            // Call at(2) where caller only reads AX -> upper 16 bits dead, AX exact.
            a.mov(eax, 0xdead_beef_u32)?;
            a.call(at(2) as u64)?;
            a.movzx(eax, ax)?;
            a.mov(dword_ptr(edi + 4), eax)?;
            a.xor(eax, eax)?;
            a.ret()
        });
        let lea_keep_hi = b(|a| {
            a.lea(ax, dword_ptr(ebx + ecx * 2 + 0xfff5))?;
            a.ret()
        });
        let lea_low_only = b(|a| {
            a.lea(ax, dword_ptr(edx + ebx * 4 + 7))?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), caller),
            install_leaf(&mut ctx, at(1), lea_keep_hi),
            install_leaf(&mut ctx, at(2), lea_low_only),
        ];
        let bodies = strict_body_facts(&regions);
        let call_at1 = regions[0]
            .blocks
            .iter()
            .find_map(|blk| match blk.ops.last() {
                Some(crate::ir::Op::Call(c))
                    if matches!(blk.ops[c.exit.pc as usize], crate::ir::Op::Const(t) if t == at(1)) =>
                {
                    Some(c.exit.at)
                }
                _ => None,
            })
            .unwrap();
        assert_ne!(
            bodies
                .call_regs
                .get(&(at(0), call_at1))
                .copied()
                .unwrap_or(facts::ALL)
                & 1,
            0,
            "16-bit lea must keep EAX live when caller reads full EAX"
        );
        let call_at2 = regions[0]
            .blocks
            .iter()
            .find_map(|blk| match blk.ops.last() {
                Some(crate::ir::Op::Call(c))
                    if matches!(blk.ops[c.exit.pc as usize], crate::ir::Op::Const(t) if t == at(2)) =>
                {
                    Some(c.exit.at)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(
            bodies
                .call_regs
                .get(&(at(0), call_at2))
                .copied()
                .unwrap_or(facts::ALL)
                & 1,
            0,
            "16-bit lea callee whose caller reads only AX allows EAX dead entering call"
        );
        let Some(mut l) = link_regions(
            "merge_lea16_regbody",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.bodies = bodies;
                plan.return_flags([at(0)].into());
                plan.read_flags(BTreeSet::new());
            },
        ) else {
            return;
        };
        l.run(DONE, none);
    }

    // 2. Frame function with `lea ax, [ebp-8]` plus a promoted local `[ebp-12]`.
    {
        let frame_fn: Body = |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.push(ebx)?;
            a.sub(esp, 12)?;
            a.mov(dword_ptr(ebp - 12), ecx)?;
            a.add(dword_ptr(ebp - 12), edx)?;
            a.mov(eax, 0x55aa_0000)?;
            a.lea(ax, dword_ptr(ebp - 8))?; // low 16 bits of frame address, upper 16 bits kept!
            a.add(eax, dword_ptr(ebp - 12))?;
            a.add(dword_ptr(ebp - 12), 1)?;
            a.xor(eax, dword_ptr(ebp - 12))?;
            a.add(esp, 12)?;
            a.pop(ebx)?;
            a.pop(ebp)?;
            a.ret()
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![install_leaf(&mut ctx, at(0), Box::new(frame_fn))];
        let frames = analyze_frames(&regions);
        let Some(mut l) = link_regions(
            "merge_lea16_frame",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.frames = Some(frames);
                plan.addresses = Addresses::Flat;
            },
        ) else {
            return;
        };
        l.run(DONE, none);
    }

    // 2b. Non-stack-base `lea ax, [esi + edi * 2 + 0x10]` inside an alloca-promoted frame
    //     (explicitly asserting `%fslot_0 = alloca i32` is promoted on both x86-64 and Wasm32).
    {
        let frame_fn: Body = |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.push(ebx)?;
            a.sub(esp, 8)?;
            a.mov(dword_ptr(ebp - 8), ecx)?;
            a.add(dword_ptr(ebp - 8), edx)?;
            a.call(at(1) as u64)?;
            a.mov(eax, 0x55aa_0000)?;
            a.lea(ax, dword_ptr(esi + edi * 2 + 0x10))?;
            a.add(eax, dword_ptr(ebp - 8))?;
            a.add(dword_ptr(ebp - 8), 3)?;
            a.xor(eax, dword_ptr(ebp - 8))?;
            a.add(esp, 8)?;
            a.pop(ebx)?;
            a.pop(ebp)?;
            a.ret()
        };
        let leaf: Body = |a| {
            a.add(edx, 5)?;
            a.ret()
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), Box::new(frame_fn)),
            install_leaf(&mut ctx, at(1), Box::new(leaf)),
        ];
        let frames = analyze_frames(&regions);
        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut wasm_plan = llvm::Indirect::new(&regions, &[], |_| true);
        wasm_plan.frames = Some(frames.clone());
        wasm_plan.addresses = Addresses::Flat;
        wasm_plan.wasm = true;
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let wasm_ll = llvm::module_tc_body(&regions[0], &by_pc, &resolve, &wasm_plan, &WASM32);
        assert!(wasm_ll.contains("alloca i32"), "{wasm_ll}");

        let Some(mut l) = link_regions(
            "merge_lea16_alloca",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.frames = Some(frames);
                plan.addresses = Addresses::Flat;
            },
        ) else {
            return;
        };
        assert!(l.text[0].contains("alloca i32"), "{}", l.text[0]);
        l.run(DONE, none);
    }

    // 3. Indirect call via `@tr_via` (cold and warm hit).
    {
        let caller = b(|a| {
            a.mov(eax, 0x1357_0000)?;
            a.mov(esi, dword_ptr(DATA))?;
            a.call(esi)?;
            a.ret()
        });
        let callee = b(|a| {
            a.lea(ax, dword_ptr(ebx + ecx * 2 + 0xfff9))?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), caller),
            install_leaf(&mut ctx, at(1), callee),
        ];
        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
        plan.registers = Some(&X86_64);
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let texts: Vec<String> = regions
            .iter()
            .map(|r| {
                llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                    .1
                    .expect("x86_64 body")
            })
            .collect();
        let export = format!(
            "{}@tcx_tr1 = dso_local constant ptr @tr_{:x}\n",
            X86_64.declare(&format!("tr_{:x}", at(1))),
            at(1)
        );
        let st = stubs(&BTreeSet::new());
        let mods: Vec<&str> = texts
            .iter()
            .map(String::as_str)
            .chain([export.as_str(), st.as_str()])
            .collect();
        let Some(m) = load_modules(&mods, "merge_lea16_tr_via", &[at(0)]) else {
            return;
        };
        let body1 = unsafe { *(m.dlsym_ptr("tcx_tr1") as *const *const u8) };
        let slot = (at(1).wrapping_mul(0x9E37_79B1) >> (32 - runtime::FUNC_CACHE.trailing_zeros()))
            as usize;
        for warm in [false, true] {
            ctx.clear_func_cache();
            if warm {
                ctx.func_cache[slot] = FuncCacheSlot::ir(at(1), body1, at(1), IR_FLAGS_CLEAR);
            }
            m.reset_extern_calls("tcir_call");
            for v in WVALS.into_iter().take(4) {
                check_linked_call(&mut ctx, &m, at(0), DONE, |ctx| {
                    ctx.cpu.regs.ebx = v;
                    ctx.cpu.regs.ecx = v.rotate_left(7);
                    ctx.memory.write::<u32>(DATA, at(1));
                });
            }
            assert_eq!(m.extern_calls("tcir_call"), if warm { 0 } else { 4 });
        }
    }
}

/// 16-bit `shld` and `shrd` in:
/// 1. register bodies with strict GPR liveness & `normal_ret` (imm8 & cl, counts 0/1/5/16/17/31),
/// 2. an alloca-promoted 2-byte `i16` stack slot (`shld word [ebp-10], bx, ...` / `shrd`),
/// 3. an indirect call via `@tr_via` (cold and warm cached IR hit).
#[test]
fn shld16_and_shrd16_in_register_bodies_alloca_frames_and_tr_via() {
    let _serial = crate::tests_exec::serial();

    // 1. Register bodies with strict GPR liveness & normal_ret.
    {
        let caller = b(|a| {
            // Preserve upper 16 bits of EAX across 16-bit shld/shrd callees and verify flags!
            a.mov(eax, 0xcafe_0000_u32)?;
            a.or(ax, dx)?;
            a.call(at(1) as u64)?;
            a.mov(dword_ptr(edi), eax)?;
            a.setc(byte_ptr(edi + 4))?;
            a.mov(eax, 0xbabe_0000_u32)?;
            a.or(ax, dx)?;
            a.call(at(2) as u64)?;
            a.mov(dword_ptr(edi + 8), eax)?;
            a.setc(byte_ptr(edi + 12))?;
            a.ret()
        });
        let do_shld16 = b(|a| {
            a.shld(ax, bx, 1)?;
            a.shld(ax, bx, 5)?;
            a.shld(ax, bx, 17)?;
            a.shld(ax, bx, cl)?;
            a.ret()
        });
        let do_shrd16 = b(|a| {
            a.shrd(ax, bx, 1)?;
            a.shrd(ax, bx, 5)?;
            a.shrd(ax, bx, 17)?;
            a.shrd(ax, bx, cl)?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), caller),
            install_leaf(&mut ctx, at(1), do_shld16),
            install_leaf(&mut ctx, at(2), do_shrd16),
        ];
        let bodies = strict_body_facts(&regions);
        let Some(mut l) = link_regions(
            "merge_shld16_regbody",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.bodies = bodies;
                plan.return_flags([at(0), at(1), at(2)].into());
                plan.read_flags(BTreeSet::new());
            },
        ) else {
            return;
        };
        for cl_val in [0u32, 1, 7, 16, 23, 31] {
            for (i, v) in WVALS.into_iter().take(4).enumerate() {
                check_linked_call(&mut l.ctx, &l.m, at(0), DONE, |ctx| {
                    ctx.cpu.regs.edx = v;
                    ctx.cpu.regs.ebx = WVALS[(i + 5) % 16];
                    ctx.cpu.regs.ecx = cl_val;
                    ctx.cpu.regs.edi = DATA + 0x20;
                });
            }
        }
    }

    // 2. Alloca-promoted 2-byte `i16` local slot `[ebp-10]` modified by `shld`/`shrd` across
    //    a loop and a proved direct call.
    {
        let frame_fn: Body = |a| {
            let mut head = a.create_label();
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.push(ebx)?;
            a.push(esi)?;
            a.sub(esp, 8)?;
            a.mov(word_ptr(ebp - 10), ax)?; // promoted i16 local!
            a.mov(esi, 4)?;
            a.set_label(&mut head)?;
            a.shld(word_ptr(ebp - 10), dx, 5)?;
            a.call(at(1) as u64)?;
            a.shrd(word_ptr(ebp - 10), bx, cl)?;
            a.dec(esi)?;
            a.jnz(head)?;
            a.movzx(eax, word_ptr(ebp - 10))?;
            a.add(esp, 8)?;
            a.pop(esi)?;
            a.pop(ebx)?;
            a.pop(ebp)?;
            a.ret()
        };
        let leaf: Body = |a| {
            a.add(edx, 0x1357)?;
            a.ret()
        };
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), Box::new(frame_fn)),
            install_leaf(&mut ctx, at(1), Box::new(leaf)),
        ];
        let frames = analyze_frames(&regions);
        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut wasm_plan = llvm::Indirect::new(&regions, &[], |_| true);
        wasm_plan.frames = Some(frames.clone());
        wasm_plan.addresses = Addresses::Flat;
        wasm_plan.wasm = true;
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let wasm_ll = llvm::module_tc_body(&regions[0], &by_pc, &resolve, &wasm_plan, &WASM32);
        assert!(wasm_ll.contains("alloca i16"), "{wasm_ll}");

        let Some(mut l) = link_regions(
            "merge_shld16_alloca",
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.frames = Some(frames);
                plan.addresses = Addresses::Flat;
            },
        ) else {
            return;
        };
        assert!(l.text[0].contains("alloca i16"), "{}", l.text[0]);
        for cl_val in [0u32, 1, 9, 16, 21] {
            check_linked_call(&mut l.ctx, &l.m, at(0), DONE, |ctx| {
                ctx.cpu.regs.eax = 0x1234_a55a;
                ctx.cpu.regs.edx = 0x5678_9abc;
                ctx.cpu.regs.ebx = 0xfeed_face;
                ctx.cpu.regs.ecx = cl_val;
            });
        }
    }

    // 3. Indirect call via `@tr_via` (cold and warm hit).
    {
        let caller = b(|a| {
            a.mov(eax, 0x4242_a55a)?;
            a.mov(esi, dword_ptr(DATA))?;
            a.call(esi)?;
            a.ret()
        });
        let callee = b(|a| {
            a.shld(ax, bx, 0)?;
            a.shld(ax, bx, 7)?;
            a.shrd(ax, dx, cl)?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), caller),
            install_leaf(&mut ctx, at(1), callee),
        ];
        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
        plan.registers = Some(&X86_64);
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let texts: Vec<String> = regions
            .iter()
            .map(|r| {
                llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                    .1
                    .expect("x86_64 body")
            })
            .collect();
        let export = format!(
            "{}@tcx_tr1 = dso_local constant ptr @tr_{:x}\n",
            X86_64.declare(&format!("tr_{:x}", at(1))),
            at(1)
        );
        let st = stubs(&BTreeSet::new());
        let mods: Vec<&str> = texts
            .iter()
            .map(String::as_str)
            .chain([export.as_str(), st.as_str()])
            .collect();
        let Some(m) = load_modules(&mods, "merge_shld16_tr_via", &[at(0)]) else {
            return;
        };
        let body1 = unsafe { *(m.dlsym_ptr("tcx_tr1") as *const *const u8) };
        let slot = (at(1).wrapping_mul(0x9E37_79B1) >> (32 - runtime::FUNC_CACHE.trailing_zeros()))
            as usize;
        for warm in [false, true] {
            ctx.clear_func_cache();
            if warm {
                ctx.func_cache[slot] = FuncCacheSlot::ir(at(1), body1, at(1), IR_FLAGS_CLEAR);
            }
            m.reset_extern_calls("tcir_call");
            for cl_val in [0u32, 5, 16, 25] {
                check_linked_call(&mut ctx, &m, at(0), DONE, |ctx| {
                    ctx.cpu.regs.ebx = 0x1357_2468;
                    ctx.cpu.regs.edx = 0x89ab_cdef;
                    ctx.cpu.regs.ecx = cl_val;
                    ctx.memory.write::<u32>(DATA, at(1));
                });
            }
            assert_eq!(m.extern_calls("tcir_call"), if warm { 0 } else { 4 });
        }
    }
}
