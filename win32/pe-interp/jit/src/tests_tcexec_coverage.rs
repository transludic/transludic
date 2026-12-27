//! Execution tests for IR-mode coverage (`TC_COVERAGE=1` and `TC_COVERAGE=counts`, ticket 2854).
//!
//! Compiles lowered IR with `opt` + `llc` + `cc -shared` + `dlopen` (both portable
//! `module_tc_portable` and native register-form `module_tc_body`), executes it on a guest
//! `Context`, and verifies:
//! - Guest register/flag/memory output matches the interpreter oracle (`interp_until`).
//! - `TC_COVERAGE=1` (`tick == 0`) sets bytes to `1` for every reached block (including straight-line
//!   blocks LLVM O2 folds/merges into one block) and leaves unreached blocks at `0`.
//! - `TC_COVERAGE=counts` (`tick > 0`) records exact hit counts, saturates at `255` (never wraps),
//!   and charges exact guest instruction totals to `tcir_cov_tick`.
//! - `repne scasb` (`End::Rep` split) counts once per block entry, not once per scanned byte.
//! - Wiring `tcir_cov_tick` directly to `runtime::tcir_cov_tick` drives deterministic quantum
//!   preemption on the exact guest instruction budget.
//! - Leaving coverage disabled produces byte-for-byte identical IR.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

use iced_x86::Instruction;
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::calls::Row;
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, STACK, assemble, b, blocks_of, diff, init, interp_until, load_modules, out,
    stubs,
};
use crate::{front, ir, llvm};

const COV_SYM: &str = "tcir_cov_test_module";

/// Tiny companion LLVM module defining the coverage byte array and a redirectable
/// `@tcir_cov_tick(i64)` hook (`@tcx_p_cov_tick`).
fn cov_stub(len: usize) -> String {
    format!(
        "@{COV_SYM} = global [{len} x i8] zeroinitializer, align 1\n\
         @tcx_p_cov_tick = global ptr null, align 8\n\
         define void @tcir_cov_tick(i64 %n) {{\n\
           %f = load ptr, ptr @tcx_p_cov_tick, align 8\n\
           %nz = icmp ne ptr %f, null\n\
           br i1 %nz, label %call, label %done\n\
         call:\n\
           call void %f(i64 %n)\n\
           br label %done\n\
         done:\n\
           ret void\n\
         }}\n"
    )
}

fn build_region(
    code: &[u8],
    extra_entries: &[u32],
    cov: Option<&HashMap<u32, (u32, u32)>>,
) -> (ir::Region, Vec<(u32, usize)>) {
    let blks = blocks_of(code, CODE, extra_entries);
    let block_info: Vec<(u32, usize)> = blks.iter().map(|(pc, ins)| (*pc, ins.len())).collect();
    let refs: Vec<(u32, &[Instruction])> = blks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let mut formed = front::tcfn::form(CODE, &refs).expect("tcfn::form");
    if let Some(map) = cov {
        formed = formed.with_coverage(map.clone());
    }
    // The flags are compared after the return, AF with them.
    let formed = formed.with_af_reads(HashSet::new(), true);
    let (r, _) = front::lower(&formed);
    (r, block_info)
}

fn new_ctx(code: &[u8]) -> Context {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    init(&mut ctx, 0);
    for (o, &byte) in code.iter().enumerate() {
        ctx.memory.write::<u8>(CODE + o as u32, byte);
    }
    ctx
}

fn run_and_check_oracle(
    code: &[u8],
    f: unsafe extern "C-unwind" fn(*mut u8, *mut u8, u32) -> u64,
    setup: impl Fn(&mut Context),
) {
    let mut ctx_ir = new_ctx(code);
    let mut ctx_ref = new_ctx(code);
    setup(&mut ctx_ir);
    setup(&mut ctx_ref);

    let ret_ref = interp_until(&mut ctx_ref, CODE, 100_000, None).expect("interp oracle");
    let packed = unsafe {
        f(
            (&mut ctx_ir.cpu as *mut CPU).cast::<u8>(),
            ctx_ir.memory.bytes.as_mut_ptr(),
            CODE,
        )
    };
    let ret_ir = packed as u32;
    let kind = (packed >> 32) as u32;
    assert_eq!(kind, 0, "unexpected exit kind {kind} (pc={ret_ir:#x})");
    assert_eq!(ret_ir, ret_ref, "return address mismatch");
    let diffs = diff(&out(&ctx_ir, ret_ir), &out(&ctx_ref, ret_ref), !0);
    assert!(
        diffs.is_empty(),
        "IR vs interpreter diffs:\n{}",
        diffs.join("\n")
    );
}

fn cov_bytes(loaded: &crate::tests_tcexec_fns::Loaded, len: usize) -> Vec<u8> {
    let ptr = loaded.dlsym_ptr(COV_SYM);
    assert!(!ptr.is_null(), "missing {COV_SYM}");
    unsafe { std::slice::from_raw_parts(ptr, len).to_vec() }
}

fn reset_cov_bytes(loaded: &crate::tests_tcexec_fns::Loaded, len: usize) {
    let ptr = loaded.dlsym_ptr(COV_SYM) as *mut u8;
    assert!(!ptr.is_null(), "missing {COV_SYM}");
    unsafe { std::ptr::write_bytes(ptr, 0, len) };
}

fn set_cov_tick_hook(loaded: &crate::tests_tcexec_fns::Loaded, hook: extern "C" fn(i64)) {
    let slot = loaded.dlsym_ptr("tcx_p_cov_tick") as *mut usize;
    assert!(!slot.is_null(), "missing tcx_p_cov_tick");
    unsafe { *slot = hook as *const () as usize };
}

fn emit_variants(r: &ir::Region, plan: &llvm::Indirect) -> Vec<(&'static str, String)> {
    let by_pc = HashMap::from([(r.pc, r)]);
    let resolve = |_: u32| None;
    let mut variants = vec![(
        "portable",
        llvm::module_tc_portable(r, &by_pc, &resolve, plan),
    )];
    if let Some(row) = Row::of(std::env::consts::ARCH) {
        variants.push(("body", llvm::module_tc_body(r, &by_pc, &resolve, plan, row)));
    }
    variants
}

#[test]
fn tc_coverage_flags_and_folded_blocks() {
    // Multi-block function with:
    //  block 0 (entry):  test eax, eax; jz skip
    //  block 1 (mid1):   add eax, 10; nop         (falls through to block 2; LLVM merges 1+2)
    //  block 2 (mid2):   add eax, 20; jmp done
    //  block 3 (skip):   mov eax, 99              (untaken when eax != 0)
    //  block 4 (done):   ret
    let asm = b(|a| {
        let mut mid2 = a.create_label();
        let mut skip = a.create_label();
        let mut done = a.create_label();
        a.test(eax, eax)?;
        a.jz(skip)?;
        // block 1
        a.add(eax, 10)?;
        a.nop()?;
        // block 2 (force separate block boundary via extra_entries)
        a.set_label(&mut mid2)?;
        a.add(eax, 20)?;
        a.jmp(done)?;
        // block 3
        a.set_label(&mut skip)?;
        a.mov(eax, 99)?;
        // block 4
        a.set_label(&mut done)?;
        a.ret()?;
        Ok(())
    });
    let code = assemble(&asm, CODE, "cov_flags");
    // Find mid2 right after `nop` (0x90).
    let nop_pos = code.iter().position(|&x| x == 0x90).expect("nop in code");
    let mid2_pc = CODE + (nop_pos as u32) + 1;

    let blks = blocks_of(&code, CODE, &[mid2_pc]);
    assert_eq!(blks.len(), 5, "expected 5 blocks, got {blks:?}");
    let cov_map: HashMap<u32, (u32, u32)> = blks
        .iter()
        .enumerate()
        .map(|(i, (pc, _))| (*pc, (i as u32, 0)))
        .collect();
    let (r, _) = build_region(&code, &[mid2_pc], Some(&cov_map));

    let mut plan = llvm::Indirect::default();
    plan.cov_sym = Some(COV_SYM.to_string());

    let st = stubs(&BTreeSet::new());
    let cov_ll = cov_stub(blks.len());
    for (variant, ll) in emit_variants(&r, &plan) {
        let Some(loaded) = load_modules(
            &[&ll, &st, &cov_ll],
            &format!("cov_flags_{variant}"),
            &[CODE],
        ) else {
            return;
        };

        // Run with eax = 5: hits blocks 0, 1, 2, 4; block 3 (skip) stays 0.
        reset_cov_bytes(&loaded, blks.len());
        run_and_check_oracle(&code, loaded.fns[0], |ctx| {
            ctx.cpu.regs.eax = 5;
        });
        assert_eq!(
            cov_bytes(&loaded, blks.len()),
            vec![1, 1, 1, 0, 1],
            "{variant}: expected blocks 0,1,2,4 marked (including folded mid1+mid2) and skip=0"
        );

        // Run again with eax = 0: hits blocks 0, 3, 4; cumulative bytes all become 1 (never 2).
        run_and_check_oracle(&code, loaded.fns[0], |ctx| {
            ctx.cpu.regs.eax = 0;
        });
        assert_eq!(
            cov_bytes(&loaded, blks.len()),
            vec![1, 1, 1, 1, 1],
            "{variant}: Flags mode must store 1 (not increment)"
        );
    }
}

#[test]
fn tc_coverage_counts_saturation_and_ticks() {
    // 3-block loop:
    //  block 0 (entry): xor eax, eax                    (1 instr)
    //  block 1 (loop):  inc eax; cmp eax, ecx; jne loop (3 instrs)
    //  block 2 (exit):  ret                             (1 instr)
    let asm = b(|a| {
        let mut lp = a.create_label();
        a.xor(eax, eax)?;
        a.set_label(&mut lp)?;
        a.inc(eax)?;
        a.cmp(eax, ecx)?;
        a.jne(lp)?;
        a.ret()?;
        Ok(())
    });
    let code = assemble(&asm, CODE, "cov_counts");
    let blks = blocks_of(&code, CODE, &[]);
    assert_eq!(blks.len(), 3, "expected 3 blocks, got {blks:?}");
    let counts_per_block: Vec<u32> = blks.iter().map(|(_, ins)| ins.len() as u32).collect();
    assert_eq!(counts_per_block, vec![1, 3, 1]);

    let cov_map: HashMap<u32, (u32, u32)> = blks
        .iter()
        .enumerate()
        .map(|(i, (pc, ins))| (*pc, (i as u32, ins.len() as u32)))
        .collect();
    let (r, _) = build_region(&code, &[], Some(&cov_map));
    let mut plan = llvm::Indirect::default();
    plan.cov_sym = Some(COV_SYM.to_string());

    static TICKS: AtomicI64 = AtomicI64::new(0);
    extern "C" fn record_tick(n: i64) {
        TICKS.fetch_add(n, Ordering::Relaxed);
    }

    let st = stubs(&BTreeSet::new());
    let cov_ll = cov_stub(blks.len());
    for (variant, ll) in emit_variants(&r, &plan) {
        let Some(loaded) = load_modules(
            &[&ll, &st, &cov_ll],
            &format!("cov_counts_{variant}"),
            &[CODE],
        ) else {
            return;
        };
        set_cov_tick_hook(&loaded, record_tick);

        // 1) 10 iterations: exact counts [1, 10, 1], exact ticks 1 + 10*3 + 1 = 32.
        reset_cov_bytes(&loaded, blks.len());
        TICKS.store(0, Ordering::Relaxed);
        run_and_check_oracle(&code, loaded.fns[0], |ctx| {
            ctx.cpu.regs.ecx = 10;
        });
        assert_eq!(cov_bytes(&loaded, blks.len()), vec![1, 10, 1], "{variant}");
        assert_eq!(TICKS.load(Ordering::Relaxed), 32, "{variant}");

        // 2) 300 iterations: loop count saturates at 255 (NOT wraps to 44!),
        //    ticks = 1 + 300*3 + 1 = 902.
        reset_cov_bytes(&loaded, blks.len());
        TICKS.store(0, Ordering::Relaxed);
        run_and_check_oracle(&code, loaded.fns[0], |ctx| {
            ctx.cpu.regs.ecx = 300;
        });
        assert_eq!(cov_bytes(&loaded, blks.len()), vec![1, 255, 1], "{variant}");
        assert_eq!(TICKS.load(Ordering::Relaxed), 902, "{variant}");
    }
}

#[test]
fn tc_coverage_rep_scasb_counts_once_per_block_entry() {
    // block 0: cld; mov edi, DATA; mov ecx, 16; xor eax, eax; repne scasb; mov eax, ecx; ret
    let asm = b(|a| {
        a.cld()?;
        a.mov(edi, DATA)?;
        a.mov(ecx, 16u32)?;
        a.xor(eax, eax)?;
        a.repne().scasb()?;
        a.mov(eax, ecx)?;
        a.ret()?;
        Ok(())
    });
    let code = assemble(&asm, CODE, "cov_rep_scasb");
    let blks = blocks_of(&code, CODE, &[]);
    let cov_map: HashMap<u32, (u32, u32)> = blks
        .iter()
        .enumerate()
        .map(|(i, (pc, ins))| (*pc, (i as u32, ins.len() as u32)))
        .collect();
    let (r, block_info) = build_region(&code, &[], Some(&cov_map));
    let expected_ticks: i64 = block_info.iter().map(|(_, n)| *n as i64).sum();

    let mut plan = llvm::Indirect::default();
    plan.cov_sym = Some(COV_SYM.to_string());
    let by_pc = HashMap::from([(r.pc, &r)]);
    let resolve = |_: u32| None;
    let ll = llvm::module_tc_portable(&r, &by_pc, &resolve, &plan);
    let st = stubs(&BTreeSet::new());
    let cov_ll = cov_stub(blks.len());
    let Some(loaded) = load_modules(&[&ll, &st, &cov_ll], "cov_rep_scasb", &[CODE]) else {
        return;
    };

    static REP_TICKS: AtomicI64 = AtomicI64::new(0);
    extern "C" fn record_rep_tick(n: i64) {
        REP_TICKS.fetch_add(n, Ordering::Relaxed);
    }
    set_cov_tick_hook(&loaded, record_rep_tick);
    reset_cov_bytes(&loaded, blks.len());
    REP_TICKS.store(0, Ordering::Relaxed);

    run_and_check_oracle(&code, loaded.fns[0], |ctx| {
        // 9 non-zero bytes followed by NUL -> 10 iterations of scasb.
        for (o, &byte) in b"abcdefghi\0".iter().enumerate() {
            ctx.memory.write::<u8>(DATA + o as u32, byte);
        }
    });

    assert_eq!(
        cov_bytes(&loaded, blks.len()),
        vec![1; blks.len()],
        "repne scasb must increment its block counter once per block entry, not per element"
    );
    assert_eq!(REP_TICKS.load(Ordering::Relaxed), expected_ticks);
}

#[test]
fn tc_coverage_runtime_cov_tick_preemption() {
    // Verify wiring @tcir_cov_tick straight to runtime::tcir_cov_tick fires
    // quantum_end deterministically at the exact guest instruction budget.
    let asm = b(|a| {
        let mut lp = a.create_label();
        a.xor(eax, eax)?;
        a.set_label(&mut lp)?;
        a.inc(eax)?;
        a.cmp(eax, ecx)?;
        a.jne(lp)?;
        a.ret()?;
        Ok(())
    });
    let code = assemble(&asm, CODE, "cov_quantum");
    let blks = blocks_of(&code, CODE, &[]);
    let cov_map: HashMap<u32, (u32, u32)> = blks
        .iter()
        .enumerate()
        .map(|(i, (pc, ins))| (*pc, (i as u32, ins.len() as u32)))
        .collect();
    let (r, _) = build_region(&code, &[], Some(&cov_map));
    let mut plan = llvm::Indirect::default();
    plan.cov_sym = Some(COV_SYM.to_string());
    let by_pc = HashMap::from([(r.pc, &r)]);
    let resolve = |_: u32| None;
    let ll = llvm::module_tc_portable(&r, &by_pc, &resolve, &plan);
    let st = stubs(&BTreeSet::new());
    let cov_ll = cov_stub(blks.len());
    let Some(loaded) = load_modules(&[&ll, &st, &cov_ll], "cov_quantum", &[CODE]) else {
        return;
    };

    static QUANTUMS: AtomicU32 = AtomicU32::new(0);
    fn on_quantum() {
        QUANTUMS.fetch_add(1, Ordering::Relaxed);
    }
    runtime::interrupt::set_preempt_now(on_quantum);
    QUANTUMS.store(0, Ordering::Relaxed);

    set_cov_tick_hook(&loaded, runtime::tcir_cov_tick);
    // 10 iterations: entry (1) + 10 * loop (3) + exit (1) = 32 instructions.
    // With quantum = 10:
    //   budget starts 10: -1 = 9; -3 = 6; -3 = 3; -3 = 0; -3 = -3 -> preempt #1 (reloads 10)
    //   then 6 more loop iters: -3=7, -3=4, -3=1, -3=-2 -> preempt #2 (reloads 10)
    //   then 2 more loop iters + exit: -3=7, -3=4, -1=3.
    // Total: 2 quantums, final COV_BUDGET == 3.
    runtime::set_cov_quantum(10);
    run_and_check_oracle(&code, loaded.fns[0], |ctx| {
        ctx.cpu.regs.ecx = 10;
    });
    let budget_after = unsafe { *(&raw const runtime::COV_BUDGET) };
    let fired = QUANTUMS.load(Ordering::Relaxed);
    runtime::set_cov_quantum(0);

    assert_eq!(
        fired, 2,
        "expected 2 deterministic quantums for 32 ticks / quantum 10"
    );
    assert_eq!(budget_after, 3, "expected remaining COV_BUDGET == 3");
}

#[test]
fn tc_coverage_off_byte_identical_ir() {
    let asm = b(|a| {
        let mut lp = a.create_label();
        a.xor(eax, eax)?;
        a.set_label(&mut lp)?;
        a.inc(eax)?;
        a.cmp(eax, ecx)?;
        a.jne(lp)?;
        a.ret()?;
        Ok(())
    });
    let code = assemble(&asm, CODE, "cov_off_identical");
    let (r_none, _) = build_region(&code, &[], None);
    let (r_empty, _) = build_region(&code, &[], Some(&HashMap::new()));
    let plan = llvm::Indirect::default();

    let by_none = HashMap::from([(r_none.pc, &r_none)]);
    let by_empty = HashMap::from([(r_empty.pc, &r_empty)]);
    let resolve = |_: u32| None;

    let ll_none = llvm::module_tc_portable(&r_none, &by_none, &resolve, &plan);
    let ll_empty = llvm::module_tc_portable(&r_empty, &by_empty, &resolve, &plan);
    assert_eq!(ll_none, ll_empty);
    assert!(!ll_none.contains("tcir_cov"));

    if let Some(row) = Row::of(std::env::consts::ARCH) {
        let body_none = llvm::module_tc_body(&r_none, &by_none, &resolve, &plan, row);
        let body_empty = llvm::module_tc_body(&r_empty, &by_empty, &resolve, &plan, row);
        assert_eq!(body_none, body_empty);
        assert!(!body_none.contains("tcir_cov"));
    }
    let _ = (STACK, DONE);
}
