//! Unit tests for ARM64 / Wasm32 software TSO IR lowering (`llvm_tso.rs`, `#2847`):
//! - Layer 1: `@tcir_parallel` 3-function split (`@tr_X` -> `@tr_X_st` / `@tr_X_tso`) for
//!   call-free and self-recursive functions, plus `%tso_flag` reload after calls that may reach
//!   `CreateThread`.
//! - Layer 2: thread-private exemptions (promoted allocas / hidden frame slots, `.rdata`
//!   immutable loads, strict self-only TEB fields `fs:[0x0/0x18/0x24/0x34]`, and negative check
//!   that `fs:[0xe10]` `TlsSlots` IS ordered).
//! - Layer 3: `i8` direct atomics, statically aligned `i16`/`i32`/`i64` direct atomics with
//!   `align N`, statically unaligned plain + fence, unknown-alignment fast/cold diamond (NEVER
//!   `load/store atomic ... align 1` for `size > 1`), and 128-bit SIMD plain + fence.
//! - Real `opt -O2` + `llc -mcpu=apple-m1` ARM64 assembly check verifying `ldapurb`/`stlurb`/
//!   `ldapur`/`stlur` (or `ldar`/`stlr`) and ZERO `___atomic_load`/`___atomic_store` calls.

use std::collections::{BTreeMap, HashMap};
use std::process::Command;

use iced_x86::code_asm::*;

use crate::calls::{ARM64, WASM32};
use crate::facts::frame::{Around, Frame};
use crate::facts::{self, Options};
use crate::ir::Region;
use crate::llvm::{self, Addresses};
use crate::tests_facts::STRICT;
use crate::tests_ir::{tc_blocks, tool};

const PC: u32 = 0x1000;
const PC2: u32 = 0x2000;

fn assemble(pc: u32, build: impl FnOnce(&mut CodeAssembler) -> Result<(), IcedError>) -> Vec<u8> {
    let mut a = CodeAssembler::new(32).unwrap();
    build(&mut a).unwrap();
    a.assemble(u64::from(pc)).unwrap()
}

fn lower_blocks(pc: u32, parts: &[(u32, &[u8])]) -> Region {
    let blocks = tc_blocks(parts);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = crate::front::tcfn::form(pc, &refs)
        .expect("formed")
        .with_cpuid(true)
        .with_atomics(true);
    let (r, st) = crate::front::tcfn::lower(&f);
    crate::ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    assert_eq!(st.fallbacks, 0, "unexpected fallbacks at {pc:#x}");
    r
}

fn lower_region(pc: u32, code: &[u8]) -> Region {
    lower_blocks(pc, &[(pc, code)])
}

fn emit_arm64_tso(
    regions: &[Region],
    configure: impl FnOnce(&mut llvm::Indirect<'_>),
) -> Vec<String> {
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(regions, &[], |_| true);
    plan.addresses = Addresses::Flat;
    plan.tso = true;
    configure(&mut plan);
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    regions
        .iter()
        .map(|r| llvm::module_tc_body(r, &by_pc, &resolve, &plan, &ARM64))
        .collect()
}

fn func_slice<'a>(ll: &'a str, sym: &str) -> &'a str {
    let needle = format!("@{sym}(");
    let start = ll
        .match_indices("define ")
        .find_map(|(pos, _)| {
            let line = ll[pos..].lines().next()?;
            line.contains(&needle).then_some(pos)
        })
        .unwrap_or_else(|| panic!("missing definition of {needle} in:\n{ll}"));
    let rest = &ll[start..];
    let end = rest.find("\n}").unwrap_or(rest.len());
    &rest[..end]
}

fn assert_no_unaligned_wide_atomic(ll: &str) {
    for line in ll.lines() {
        let t = line.trim();
        let is_wide_atomic = (t.contains("load atomic ") || t.contains("store atomic "))
            && (t.contains("i16") || t.contains("i32") || t.contains("i64"));
        assert!(
            !(is_wide_atomic && t.contains("align 1")),
            "FORBIDDEN unaligned wide atomic (causes ___atomic_load/store libcall): {t}"
        );
    }
}

fn compile_arm64_m1(ll: &str) -> Option<String> {
    let (opt, llc) = (tool("opt")?, tool("llc")?);
    let dir = std::env::temp_dir().join(format!(
        "theseus-tso-m1-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let p = |n: &str| dir.join(n);
    std::fs::write(p("m.ll"), ll).unwrap();
    let triple = "-mtriple=arm64-apple-macosx14.0.0";
    let o = Command::new(opt)
        .args(["-O2", triple, "-mcpu=apple-m1", "-o"])
        .args([p("m.bc"), p("m.ll")])
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "opt failed: {}\nIR:\n{ll}",
        String::from_utf8_lossy(&o.stderr)
    );
    let o = Command::new(llc)
        .args(["-O2", triple, "-mcpu=apple-m1", "-o"])
        .args([p("m.s"), p("m.bc")])
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "llc failed: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let asm = std::fs::read_to_string(p("m.s")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    Some(asm)
}

#[test]
fn layer2_exemptions_stay_plain() {
    // 1) Pure Layer 2 function: hidden frame slot + .rdata load + self-only TEB fields
    //    (fs:[0x0], fs:[0x18], fs:[0x24], fs:[0x34]). Must stay plain with NO @tcir_parallel
    //    check and NO _st/_tso split!
    let code = assemble(PC, |a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 8)?;
        // Non-escaping local stack slot.
        a.mov(dword_ptr(ebp - 4), eax)?;
        // Provably immutable .rdata load at 0x40_0000.
        a.mov(ecx, dword_ptr(0x40_0000))?;
        a.add(ecx, dword_ptr(ebp - 4))?;
        // Strict self-only TEB fields: 0x0, 0x18, 0x24, 0x34.
        a.add(ecx, dword_ptr(0x00).fs())?;
        a.add(ecx, dword_ptr(0x18).fs())?;
        a.add(ecx, dword_ptr(0x24).fs())?;
        a.add(ecx, dword_ptr(0x34).fs())?;
        a.mov(eax, ecx)?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()?;
        Ok(())
    });
    let r = lower_region(PC, &code);
    let regions = [r];
    let opt = Options {
        pops: true,
        ..STRICT
    };
    let facts = facts::analyze(&regions.iter().collect::<Vec<_>>(), opt, &|_| None);
    let frames: BTreeMap<u32, Frame> = facts.frames(
        opt,
        &Around {
            open: &|_| false,
            unseen: &|_| false,
            skip: &|_| false,
        },
    );
    let ro = vec![0x40_0000u32..0x40_1000u32];
    let ll = &emit_arm64_tso(&regions, |p| {
        p.frames = Some(frames);
        p.ro_ranges = ro;
    })[0];
    assert!(
        !ll.contains("@tr_1000_tso"),
        "pure Layer 2 function should not split:\n{ll}"
    );
    assert!(
        !ll.contains("load atomic ") && !ll.contains("store atomic "),
        "pure Layer 2 function should have zero atomics:\n{ll}"
    );
    assert!(
        !ll.contains("fence acquire") && !ll.contains("fence release"),
        "pure Layer 2 function should have zero TSO fences:\n{ll}"
    );

    // 2) Negative check: fs:[0xe10] (TlsSlots) MUST NOT be exempted!
    let tls_code = assemble(PC, |a| {
        a.mov(eax, dword_ptr(0x0e10).fs())?;
        a.mov(dword_ptr(0x0e10).fs(), ecx)?;
        a.ret()?;
        Ok(())
    });
    let tls_r = lower_region(PC, &tls_code);
    let tls_ll = &emit_arm64_tso(&[tls_r], |_| {})[0];
    assert_no_unaligned_wide_atomic(tls_ll);
    let tso_fn = func_slice(tls_ll, "tr_1000_tso");
    assert!(
        tso_fn.contains("load atomic i32") && tso_fn.contains("store atomic i32"),
        "fs:[0xe10] TlsSlots must stay ordered in _tso:\n{tso_fn}"
    );
}

#[test]
fn layer3_widths_and_alignment_lowering() {
    // (a) i8 direct atomics — zero alignment branch.
    let c_i8 = assemble(PC, |a| {
        a.mov(al, byte_ptr(ecx))?;
        a.mov(byte_ptr(edx), al)?;
        a.ret()?;
        Ok(())
    });
    let ll_i8 = &emit_arm64_tso(&[lower_region(PC, &c_i8)], |_| {})[0];
    let f_i8 = func_slice(ll_i8, "tr_1000_tso");
    assert!(f_i8.contains("load atomic i8, ptr"), "{f_i8}");
    assert!(f_i8.contains("acquire, align 1"), "{f_i8}");
    assert!(f_i8.contains("store atomic i8"), "{f_i8}");
    assert!(f_i8.contains("release, align 1"), "{f_i8}");
    assert!(!f_i8.contains("tsla") && !f_i8.contains("tssa"), "{f_i8}");

    // (b) Statically aligned i16, i32, i64 (constant + shifted index): direct align 2/4/8, zero branch.
    let c_aligned = assemble(PC, |a| {
        a.mov(ax, word_ptr(0x4002))?;
        a.mov(word_ptr(0x4004), ax)?;
        a.mov(eax, dword_ptr(ecx * 4 + 0x4000))?;
        a.mov(dword_ptr(edx * 4 + 0x4008), eax)?;
        a.movq(xmm0, qword_ptr(ecx * 8 + 0x4010))?;
        a.movq(qword_ptr(edx * 8 + 0x4020), xmm0)?;
        a.ret()?;
        Ok(())
    });
    let ll_aligned = &emit_arm64_tso(&[lower_region(PC, &c_aligned)], |_| {})[0];
    assert_no_unaligned_wide_atomic(ll_aligned);
    let f_al = func_slice(ll_aligned, "tr_1000_tso");
    assert!(
        f_al.contains("load atomic i16, ptr") && f_al.contains("acquire, align 2"),
        "{f_al}"
    );
    assert!(
        f_al.contains("store atomic i16") && f_al.contains("release, align 2"),
        "{f_al}"
    );
    assert!(
        f_al.contains("load atomic i32, ptr") && f_al.contains("acquire, align 4"),
        "{f_al}"
    );
    assert!(
        f_al.contains("store atomic i32") && f_al.contains("release, align 4"),
        "{f_al}"
    );
    assert!(
        f_al.contains("load atomic i64, ptr") && f_al.contains("acquire, align 8"),
        "{f_al}"
    );
    assert!(
        f_al.contains("store atomic i64") && f_al.contains("release, align 8"),
        "{f_al}"
    );
    assert!(
        !f_al.contains("tsla") && !f_al.contains("tssa"),
        "statically aligned accesses must emit zero alignment diamond:\n{f_al}"
    );

    // (c) Statically unaligned constant i16/i32/i64: plain align 1 + fence, zero branch, zero atomic.
    let c_unaligned = assemble(PC, |a| {
        a.mov(ax, word_ptr(0x4001))?;
        a.mov(word_ptr(0x4003), ax)?;
        a.mov(eax, dword_ptr(0x4002))?;
        a.mov(dword_ptr(0x4005), eax)?;
        a.movq(xmm0, qword_ptr(0x4004))?;
        a.movq(qword_ptr(0x400c), xmm0)?;
        a.ret()?;
        Ok(())
    });
    let ll_un = &emit_arm64_tso(&[lower_region(PC, &c_unaligned)], |_| {})[0];
    assert_no_unaligned_wide_atomic(ll_un);
    let f_un = func_slice(ll_un, "tr_1000_tso");
    assert!(
        !f_un.contains("load atomic ") && !f_un.contains("store atomic "),
        "{f_un}"
    );
    assert!(
        f_un.contains("fence acquire") && f_un.contains("fence release"),
        "{f_un}"
    );
    assert!(!f_un.contains("tsla") && !f_un.contains("tssa"), "{f_un}");

    // (d) Unknown-alignment i16/i32/i64: fast/cold diamond with !prof !5, NEVER align 1 atomic.
    let c_unk = assemble(PC, |a| {
        a.mov(ax, word_ptr(ecx))?;
        a.mov(word_ptr(edx), ax)?;
        a.mov(eax, dword_ptr(ecx + 4))?;
        a.mov(dword_ptr(edx + 4), eax)?;
        a.movq(xmm0, qword_ptr(ecx + 8))?;
        a.movq(qword_ptr(edx + 8), xmm0)?;
        a.ret()?;
        Ok(())
    });
    let ll_unk = &emit_arm64_tso(&[lower_region(PC, &c_unk)], |_| {})[0];
    assert_no_unaligned_wide_atomic(ll_unk);
    let f_unk = func_slice(ll_unk, "tr_1000_tso");
    assert!(f_unk.contains("tsla") && f_unk.contains("tssa"), "{f_unk}");
    assert!(f_unk.contains("!prof !5"), "{f_unk}");
    assert!(
        f_unk.contains("acquire, align 2") && f_unk.contains("release, align 2"),
        "{f_unk}"
    );
    assert!(
        f_unk.contains("acquire, align 4") && f_unk.contains("release, align 4"),
        "{f_unk}"
    );
    assert!(
        f_unk.contains("acquire, align 8") && f_unk.contains("release, align 8"),
        "{f_unk}"
    );
    assert!(
        f_unk.contains("fence acquire") && f_unk.contains("fence release"),
        "{f_unk}"
    );

    // (e) 128-bit SIMD: plain <4 x i32> + fence acquire / fence release.
    let c_simd = assemble(PC, |a| {
        a.movdqu(xmm0, xmmword_ptr(ecx))?;
        a.movdqu(xmmword_ptr(edx), xmm0)?;
        a.ret()?;
        Ok(())
    });
    let ll_simd = &emit_arm64_tso(&[lower_region(PC, &c_simd)], |_| {})[0];
    assert_no_unaligned_wide_atomic(ll_simd);
    let f_simd = func_slice(ll_simd, "tr_1000_tso");
    assert!(
        f_simd.contains("load <4 x i32>") && f_simd.contains("fence acquire"),
        "{f_simd}"
    );
    assert!(
        f_simd.contains("fence release") && f_simd.contains("store <4 x i32>"),
        "{f_simd}"
    );
}

#[test]
fn layer1_split_self_recursion_and_call_reload() {
    // 1) Self-recursive function: splits into @tr_1000 dispatcher -> @tr_1000_st / @tr_1000_tso,
    //    and recursive calls stay inside _st / _tso with ZERO @tcir_parallel checks inside.
    let done_pc = PC + 0x20;
    let b0 = assemble(PC, |a| {
        a.test(eax, eax)?;
        a.je(u64::from(done_pc))?;
        Ok(())
    });
    let b1_pc = PC + b0.len() as u32;
    let b1 = assemble(b1_pc, |a| {
        a.mov(dword_ptr(0x4000), eax)?;
        a.dec(eax)?;
        a.call(u64::from(PC))?;
        Ok(())
    });
    let b2_pc = b1_pc + b1.len() as u32;
    let b2 = assemble(b2_pc, |a| {
        a.jmp(u64::from(done_pc))?;
        Ok(())
    });
    let b3 = assemble(done_pc, |a| {
        a.ret()?;
        Ok(())
    });
    let r_rec = lower_blocks(PC, &[(PC, &b0), (b1_pc, &b1), (b2_pc, &b2), (done_pc, &b3)]);
    let ll_rec = &emit_arm64_tso(&[r_rec], |_| {})[0];
    assert_no_unaligned_wide_atomic(ll_rec);
    let disp = func_slice(ll_rec, "tr_1000");
    let st = func_slice(ll_rec, "tr_1000_st");
    let tso = func_slice(ll_rec, "tr_1000_tso");
    assert!(disp.contains("@tcir_parallel"), "{disp}");
    assert!(
        disp.contains("@tr_1000_st") && disp.contains("@tr_1000_tso"),
        "{disp}"
    );
    assert!(
        !st.contains("@tcir_parallel"),
        "ST clone must not check @tcir_parallel:\n{st}"
    );
    assert!(
        !st.contains("store atomic ") && !st.contains("fence release"),
        "{st}"
    );
    assert!(
        st.contains("@tr_1000_st("),
        "ST self-call stays in _st:\n{st}"
    );
    assert!(
        !tso.contains("@tcir_parallel"),
        "TSO clone must not re-check @tcir_parallel:\n{tso}"
    );
    assert!(tso.contains("store atomic i32"), "{tso}");
    assert!(
        tso.contains("@tr_1000_tso("),
        "TSO self-call stays in _tso:\n{tso}"
    );

    // 2) Function calling an external/non-leaf function (which could reach CreateThread): splits
    //    into @tr_1000_st (SerialOsr: plain loads/stores + post-call @tcir_parallel OSR into
    //    @tm_1000) and @tr_1000_tso (Always: unconditional ordered ops with zero @tcir_parallel).
    let cb0 = assemble(PC, |a| {
        a.mov(eax, dword_ptr(0x4000))?;
        a.call(u64::from(PC2))?;
        Ok(())
    });
    let cb1_pc = PC + cb0.len() as u32;
    let cb1 = assemble(cb1_pc, |a| {
        a.mov(dword_ptr(0x4004), eax)?;
        a.ret()?;
        Ok(())
    });
    // PC2 is outside `regions` (external / import-like target, not a return-only leaf).
    let regions = [lower_blocks(PC, &[(PC, &cb0), (cb1_pc, &cb1)])];
    let lls = emit_arm64_tso(&regions, |_| {});
    let caller_disp = func_slice(&lls[0], "tr_1000");
    let caller_st = func_slice(&lls[0], "tr_1000_st");
    let caller_tso = func_slice(&lls[0], "tr_1000_tso");
    let caller_mid = func_slice(&lls[0], "tm_1000");
    assert!(
        caller_disp.contains("@tr_1000_st(") && caller_disp.contains("@tr_1000_tso("),
        "calling fn dispatches to _st / _tso:\n{caller_disp}"
    );
    assert!(
        !caller_st.contains("load atomic i32") && !caller_st.contains("store atomic i32"),
        "_st body must keep plain loads/stores:\n{caller_st}"
    );
    assert!(
        caller_st.contains("load atomic i8, ptr @tcir_parallel") && caller_st.contains("@tm_1000("),
        "_st body must check @tcir_parallel after non-leaf call and OSR to @tm_1000:\n{caller_st}"
    );
    assert!(
        !caller_tso.contains("@tcir_parallel") && caller_tso.contains("store atomic i32"),
        "_tso body must emit unconditional ordered store without @tcir_parallel:\n{caller_tso}"
    );
    assert!(
        caller_mid.contains("store atomic i32"),
        "@tm_1000 OSR target must emit TSO-ordered store:\n{caller_mid}"
    );
}

#[test]
fn arm64_m1_asm_uses_rcpc2_and_zero_libcalls() {
    let code = assemble(PC, |a| {
        // i8 direct atomic
        a.mov(al, byte_ptr(ecx))?;
        a.mov(byte_ptr(edx), al)?;
        // statically aligned i32 & i64
        a.mov(eax, dword_ptr(0x4000))?;
        a.mov(dword_ptr(0x4004), eax)?;
        a.movq(xmm0, qword_ptr(0x4008))?;
        a.movq(qword_ptr(0x4010), xmm0)?;
        // unknown-alignment i32 (diamond)
        a.mov(ebx, dword_ptr(esi))?;
        a.mov(dword_ptr(edi), ebx)?;
        // 128-bit SIMD
        a.movdqu(xmm1, xmmword_ptr(esi + 16))?;
        a.movdqu(xmmword_ptr(edi + 16), xmm1)?;
        a.ret()?;
        Ok(())
    });
    let ll = &emit_arm64_tso(&[lower_region(PC, &code)], |_| {})[0];
    assert_no_unaligned_wide_atomic(ll);
    let Some(asm) = compile_arm64_m1(ll) else {
        return;
    };
    assert!(
        !asm.contains("___atomic_load")
            && !asm.contains("___atomic_store")
            && !asm.contains("__atomic_load")
            && !asm.contains("__atomic_store"),
        "ARM64 M1 asm must NEVER emit libatomic calls:\n{asm}"
    );
    let has_acq = asm.contains("ldapr") || asm.contains("ldapur");
    let has_rel = asm.contains("stlr") || asm.contains("stlur");
    let has_dmb = asm.contains("dmb\tish") || asm.contains("dmb ish");
    assert!(
        has_acq && has_rel && has_dmb,
        "expected ARM64 RCPC/RCPC2 acquire/release/dmb instructions:\n{asm}"
    );
    assert!(
        !asm.contains("wzr, ["),
        "dead ret [esp] load must be DCE'd, not emitted as ldapr wzr:\n{asm}"
    );
}

#[test]
fn wasm_tso_uses_volatile_parallel_load() {
    let code = assemble(PC, |a| {
        a.mov(eax, dword_ptr(0x4000))?;
        a.mov(dword_ptr(0x4004), eax)?;
        a.ret()?;
        Ok(())
    });
    let r = lower_region(PC, &code);
    let regions = [r];
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.addresses = Addresses::Flat;
    plan.wasm = true;
    plan.tso = true;
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let ll = llvm::module_tc_body(&regions[0], &by_pc, &resolve, &plan, &WASM32);
    assert_no_unaligned_wide_atomic(&ll);
    assert!(
        ll.contains("load volatile i8, ptr @tcir_parallel, align 1"),
        "wasm32 must use volatile parallel load:\n{ll}"
    );
    assert!(
        ll.contains("load atomic i32") && ll.contains("store atomic i32"),
        "wasm32 TSO must emit ordered ops:\n{ll}"
    );
}

/// H56/H57: default `Indirect` (`plan.tso == false`) emits zero `@tcir_parallel`, zero `_st`/`_tso`
/// thunks, and zero atomic memory ops on both ARM64 and Wasm32.
#[test]
fn default_plan_omits_tso_on_arm64_and_wasm32() {
    let code = assemble(PC, |a| {
        a.mov(eax, dword_ptr(0x4000))?;
        a.mov(dword_ptr(0x4004), eax)?;
        a.ret()?;
        Ok(())
    });
    let r = lower_region(PC, &code);
    let regions = [r];
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    for (name, row, wasm) in [("aarch64", &ARM64, false), ("wasm32", &WASM32, true)] {
        let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
        plan.addresses = Addresses::Flat;
        plan.wasm = wasm;
        assert!(!plan.tso);
        let ll = llvm::module_tc_body(&regions[0], &by_pc, &resolve, &plan, row);
        assert!(
            !ll.contains("@tcir_parallel"),
            "{name} default IR must not reference @tcir_parallel:\n{ll}"
        );
        assert!(
            !ll.contains("_tso(") && !ll.contains("_st("),
            "{name} default IR must not emit _st/_tso thunks:\n{ll}"
        );
        assert!(
            !ll.contains("load atomic ") && !ll.contains("store atomic "),
            "{name} default IR must not emit atomic guest memory ops:\n{ll}"
        );
    }
}
