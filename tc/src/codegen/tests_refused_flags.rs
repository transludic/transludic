//! A function that reads the flags it is entered with gets its caller's, whichever way the direct
//! call to it is emitted: with the registers in host registers, or through the CPU state, as in the
//! modules ARM64 compiles. Those have a way of their own for most shapes of caller and callee; each
//! case here is one that the shared cases don't have.

use super::tests_tcexec_refused_cases::{Body, case};
use super::*;
use iced_x86::code_asm::{dword_ptr, eax, ecx, edi, edx, esi};

fn shapes() -> Vec<Case> {
    let cases: &[(&'static str, &[Body])] = &[
        // One block, called once: called, not copied into the caller.
        (
            "flags_into_a_lone_call",
            &[
                |a, e| {
                    let mut borrow = a.create_label();
                    a.cmp(ecx, 3)?;
                    a.call(e.at[1] as u64)?;
                    a.test(eax, eax)?;
                    a.jnz(borrow)?;
                    a.mov(eax, 7)?;
                    a.set_label(&mut borrow)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, _| {
                    a.sbb(eax, eax)?;
                    a.and(eax, 0x11)?;
                    a.ret()
                },
            ],
        ),
        // Each level reads the flags of the one above.
        (
            "flags_down_a_recursion",
            &[
                |a, e| {
                    a.xor(edx, edx)?;
                    a.mov(eax, 3)?;
                    a.cmp(ecx, 3)?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), edx)?;
                    a.ret()
                },
                |a, e| {
                    let mut done = a.create_label();
                    a.adc(edx, 0x10)?;
                    a.sub(eax, 1)?;
                    a.jz(done)?;
                    a.cmp(eax, 2)?;
                    a.call(e.at[1] as u64)?;
                    a.set_label(&mut done)?;
                    a.ret()
                },
            ],
        ),
        // A helper that calls on one path only, in a loop: copied into its caller, its own call
        // through the runtime.
        (
            "flags_through_a_helper",
            &[
                |a, e| {
                    let mut again = a.create_label();
                    a.xor(edx, edx)?;
                    a.mov(ecx, 4)?;
                    a.set_label(&mut again)?;
                    a.cmp(ecx, 3)?;
                    a.call(e.at[1] as u64)?;
                    a.sub(ecx, 1)?;
                    a.jnz(again)?;
                    a.mov(dword_ptr(edi), edx)?;
                    a.ret()
                },
                |a, e| {
                    let mut below = a.create_label();
                    a.jb(below)?;
                    a.cmp(ecx, 4)?;
                    a.call(e.at[2] as u64)?;
                    a.set_label(&mut below)?;
                    a.ret()
                },
                |a, _| {
                    a.adc(edx, 0x100)?;
                    a.ret()
                },
            ],
        ),
        // Wrappers, copied into their caller with the function at their end.
        (
            "flags_down_a_chain",
            &[
                |a, e| {
                    a.cmp(ecx, 3)?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, e| {
                    a.push(edx)?;
                    a.call(e.at[2] as u64)?;
                    a.pop(edx)?;
                    a.ret()
                },
                |a, _| {
                    a.sbb(eax, eax)?;
                    a.ret()
                },
            ],
        ),
        // The comparison is made in the round before.
        (
            "flags_of_the_last_round",
            &[
                |a, e| {
                    let mut again = a.create_label();
                    let mut end = a.create_label();
                    a.xor(edx, edx)?;
                    a.mov(ecx, 5)?;
                    a.set_label(&mut again)?;
                    a.call(e.at[1] as u64)?;
                    a.sub(ecx, 1)?;
                    a.jz(end)?;
                    a.cmp(ecx, 3)?;
                    a.jmp(again)?;
                    a.set_label(&mut end)?;
                    a.mov(dword_ptr(edi), edx)?;
                    a.ret()
                },
                |a, _| {
                    a.adc(edx, 0x10)?;
                    a.ret()
                },
            ],
        ),
    ];
    let of = |&(name, fns): &(_, &[Body])| case(name, &[], fns);
    cases.iter().map(of).collect()
}

#[test]
fn a_direct_callee_gets_the_flags_it_reads() {
    for target in [HOST, "riscv64gc-unknown-linux-gnu"] {
        in_child("flags::child", &[("TC_REFUSED_TARGET", target)]);
    }
}

/// Executed contract tests for pointer/table-returned flags (issue 3130):
/// - matching table calls (`shl + call [edx + table]` and `call [edx*4 + table]`, including `ret 8`),
/// - runtime-overwritten table targeting an unmarked callee that calls a marked helper on the way
///   (must trap with the call instruction address),
/// - trampoline-resumed path (both depth-refused portable unwind and direct resume at `next`).
#[test]
fn pointer_table_flags_runtime_contract() {
    for target in [HOST, "riscv64gc-unknown-linux-gnu"] {
        in_child("flags::pointer_child", &[("TC_REFUSED_TARGET", target)]);
    }
}

#[test]
#[ignore = "pointer_table_flags_runtime_contract runs it, with tc's environment"]
fn pointer_child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let v = vec![
        // Case 0: pre-shifted `shl edx, 2; call [edx + table]`, `ret`.
        // fn 0: caller + tail-jump stubs to fn 2 (`clc; ret`) and fn 3 (`stc; ret`).
        // fn 1: unmarked callee U that calls marked helper fn 3 (`stc; ret`) on the way.
        case(
            "ptr_table_call_ret0",
            &[],
            &[
                |a, e| {
                    let (mut g, mut b, mut l) =
                        (a.create_label(), a.create_label(), a.create_label());
                    a.mov(edx, dword_ptr(esi))?;
                    a.and(edx, 1)?;
                    a.shl(edx, 2)?;
                    a.call(dword_ptr(edx + e.table as i32))?;
                    a.mov(eax, 1)?;
                    a.jb(l)?;
                    a.mov(eax, 2)?;
                    a.set_label(&mut l)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()?;
                    a.set_label(&mut g)?;
                    a.jmp(e.at[2] as u64)?;
                    a.set_label(&mut b)?;
                    a.jmp(e.at[3] as u64)?;
                    e.labels.borrow_mut().extend([g, b]);
                    Ok(())
                },
                |a, e| {
                    a.call(e.at[3] as u64)?;
                    a.ret()
                },
                |a, _| {
                    a.clc()?;
                    a.ret()
                },
                |a, _| {
                    a.stc()?;
                    a.ret()
                },
            ],
        ),
        // Case 1: scaled `call [edx*4 + table]` with `ret 8` stack-popping callees.
        case(
            "ptr_table_call_retn",
            &[],
            &[
                |a, e| {
                    let (mut g, mut b, mut l) =
                        (a.create_label(), a.create_label(), a.create_label());
                    a.mov(edx, dword_ptr(esi))?;
                    a.and(edx, 1)?;
                    a.push(0x1111i32)?;
                    a.push(0x2222i32)?;
                    a.call(dword_ptr(edx * 4 + e.table as i32))?;
                    a.mov(eax, 1)?;
                    a.jb(l)?;
                    a.mov(eax, 2)?;
                    a.set_label(&mut l)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()?;
                    a.set_label(&mut g)?;
                    a.jmp(e.at[2] as u64)?;
                    a.set_label(&mut b)?;
                    a.jmp(e.at[3] as u64)?;
                    e.labels.borrow_mut().extend([g, b]);
                    Ok(())
                },
                |a, e| {
                    a.push(0x3333i32)?;
                    a.push(0x4444i32)?;
                    a.call(e.at[3] as u64)?;
                    a.ret_1(8)
                },
                |a, _| {
                    a.clc()?;
                    a.ret_1(8)
                },
                |a, _| {
                    a.stc()?;
                    a.ret_1(8)
                },
            ],
        ),
    ];
    let p = program(v);
    translate(&p, &out).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let l = load(&out);
    // 1. Matching table calls (both `ret` and `ret 8`, at depth 0 and depth max_depth - 1) must
    //    match the host CPU bit-for-bit.
    let bad = run_all(&p, l);
    let target = std::env::var("TC_REFUSED_TARGET");
    assert!(bad.is_empty(), "{target:?}:\n{}", bad.join("\n"));

    let funcs = l.ir_funcs.unwrap_or_else(|| {
        let rows: Vec<(u32, FuncFn)> = (l.owner.iter())
            .filter_map(|(&a, c)| match c {
                Some(_) => Some((a, call as FuncFn)),
                None if l.dropped.contains(&a) => Some((a, runtime::interp_api::dropped as FuncFn)),
                None => None,
            })
            .collect();
        runtime::CodeMap::made(&rows)
    });
    let memory = runtime::Memory::leak_new(SIZE);
    let mut ctx = Context::new(CPU::default(), 0, 0, memory, runtime::CodeMap::EMPTY, funcs);
    let xmm = Box::leak(Box::new(Xmm([0; 256])));
    if l.xmm_off != 0 {
        let off = (&raw mut xmm.0 as u64).wrapping_sub(&raw const ctx.cpu as u64);
        unsafe { *(l.xmm_off as *mut u64) = off };
    }

    let find_indirect_call = |entry: u32| -> (u32, u32) {
        let off = (entry - IMAGE) as usize;
        let mut d = iced_x86::Decoder::with_ip(32, &p.image[off..], entry as u64, 0);
        while d.can_decode() {
            let ins = d.decode();
            if ins.flow_control() == iced_x86::FlowControl::IndirectCall {
                return (ins.ip32(), ins.next_ip32());
            }
        }
        panic!("no indirect call in {entry:#x}");
    };

    // 2. Runtime-overwritten table -> unmarked callee U that calls a marked helper on the way
    //    must trap with `("ret-flags", call_at)` at both depth 0 and depth max_depth - 1.
    for case_idx in 0..2 {
        let caller = p.at[case_idx][0];
        let unmarked_u = p.at[case_idx][1];
        let table = TABLES + 0x10 * case_idx as u32;
        let (call_at, resume_pc) = find_indirect_call(caller);

        for depth in [0, runtime::max_depth() - 1] {
            let mut mem = vec![0; SIZE];
            mem[IMAGE as usize..][..p.image.len()].copy_from_slice(&p.image);
            let s = start(&mut mem, 0, 0);
            ctx.memory.bytes.copy_from_slice(&mem);
            // Force index 0 and overwrite table[0] with unmarked callee U.
            ctx.memory.write::<u32>(s.gpr[6], 0);
            ctx.memory.write::<u32>(table, unmarked_u);
            ctx.cpu = CPU::default();
            let r = &mut ctx.cpu.regs;
            [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = s.gpr;
            ctx.cpu.fpu.control = s.cw;
            ctx.ret_flags_esp = 0xdead_beef;
            ctx.depth = depth;
            let _ = runtime::take_failure();
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut pc = caller;
                while pc != DONE {
                    ctx.unwinding = false;
                    pc = ctx.dispatch(pc);
                }
            }));
            assert!(
                res.is_err(),
                "{target:?} case {case_idx} depth {depth}: expected trap on overwritten table"
            );
            assert_eq!(
                runtime::take_failure(),
                Some(("ret-flags", call_at)),
                "{target:?} case {case_idx} depth {depth}: wrong failure report"
            );
        }

        // 3. Direct trampoline-resumed entry check at `resume_pc`:
        //    - matching `ret_flags_esp == esp` with CF=1 succeeds (`[edi] == 1`);
        //    - stale/zero `ret_flags_esp` traps with `("ret-flags", call_at)`.
        {
            let mut mem = vec![0; SIZE];
            mem[IMAGE as usize..][..p.image.len()].copy_from_slice(&p.image);
            let s = start(&mut mem, 0, 0);
            ctx.memory.bytes.copy_from_slice(&mem);
            ctx.cpu = CPU::default();
            let r = &mut ctx.cpu.regs;
            [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = s.gpr;
            ctx.cpu.fpu.control = s.cw;
            ctx.cpu.flags = runtime::Flags::CF;
            ctx.ret_flags_esp = ctx.cpu.regs.esp;
            ctx.depth = 0;
            let mut pc = resume_pc;
            while pc != DONE {
                ctx.unwinding = false;
                pc = ctx.dispatch(pc);
            }
            assert_eq!(
                ctx.memory.read::<u32>(s.gpr[7]),
                1,
                "{target:?} case {case_idx}: trampoline resume should observe CF=1"
            );
        }
        for bad_mark in [0u32, s_esp(&p.image).wrapping_sub(4)] {
            let mut mem = vec![0; SIZE];
            mem[IMAGE as usize..][..p.image.len()].copy_from_slice(&p.image);
            let s = start(&mut mem, 0, 0);
            ctx.memory.bytes.copy_from_slice(&mem);
            ctx.cpu = CPU::default();
            let r = &mut ctx.cpu.regs;
            [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = s.gpr;
            ctx.cpu.fpu.control = s.cw;
            ctx.cpu.flags = runtime::Flags::CF;
            ctx.ret_flags_esp = bad_mark;
            ctx.depth = 0;
            let _ = runtime::take_failure();
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut pc = resume_pc;
                while pc != DONE {
                    ctx.unwinding = false;
                    pc = ctx.dispatch(pc);
                }
            }));
            assert!(
                res.is_err(),
                "{target:?} case {case_idx} bad_mark={bad_mark:#x}: expected trampoline resume trap"
            );
            assert_eq!(
                runtime::take_failure(),
                Some(("ret-flags", call_at)),
                "{target:?} case {case_idx} bad_mark={bad_mark:#x}: wrong failure report"
            );
        }
    }
}

fn s_esp(image: &[u8]) -> u32 {
    let mut mem = vec![0; SIZE];
    mem[IMAGE as usize..][..image.len()].copy_from_slice(image);
    start(&mut mem, 0, 0).gpr[4]
}

#[test]
#[ignore = "a_direct_callee_gets_the_flags_it_reads runs it, with tc's environment"]
fn child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let mut v = cases();
    v.retain(|c| c.name.starts_with("flags_") && c.undefined_flags.is_none());
    v.extend(shapes());
    let p = program(v);
    translate(&p, &out).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let bad = run_all(&p, load(&out));
    let target = std::env::var("TC_REFUSED_TARGET");
    assert!(bad.is_empty(), "{target:?}:\n{}", bad.join("\n"));
}

/// H320 + H321: `push 1; call g; add esp, 4; cmp eax, 5; push T; ret` (with `g` itself calling
/// `h`, so `direct_ret_pop` returns `None` and only `tc`'s `bodies.ret_pop` +
/// `func::direct_ret_pops` prove `g`'s cleanup):
/// - `tc` must flag `MID`'s `ret` in both portable (`@tcir_ret_dispatch`) and register
///   (`@tcir_ret_jump`) IR via `bodies.ret_pop`,
/// - `front.rs` must keep `cmp eax, 5` flags live across `push T; ret`,
/// - executing through `tc`'s full pipeline must match the host CPU on both targets.
#[test]
fn call_push_ret_flags_and_bodies_ret_pop() {
    for target in [HOST, "riscv64gc-unknown-linux-gnu"] {
        in_child("flags::h320_h321_child", &[("TC_REFUSED_TARGET", target)]);
    }
}

#[test]
#[ignore = "call_push_ret_flags_and_bodies_ret_pop runs it, with tc's environment"]
fn h320_h321_child() {
    use iced_x86::code_asm::esp;
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let v = vec![case(
        "call_push_ret_flags",
        &[],
        &[
            // fn 0 (caller): varies eax across 0..=7, calls MID, stores result; does NOT read
            // flags after `call MID`, so `MID` has `returns_flags == false`.
            |a, e| {
                a.mov(eax, ecx)?;
                a.and(eax, 7)?;
                a.call(e.at[1] as u64)?;
                a.mov(dword_ptr(edi), eax)?;
                a.ret()
            },
            // fn 1 (MID): push 1; call G; add esp, 4; cmp eax, 5; push T; ret
            |a, e| {
                a.push(1)?;
                a.call(e.at[2] as u64)?;
                a.add(esp, 4)?;
                a.cmp(eax, 5)?;
                a.push(e.at[3] as i32)?;
                a.ret()
            },
            // fn 2 (G): calls H so call-free `direct_ret_pop` returns None; only module-wide
            // `bodies.ret_pop` and `func::direct_ret_pops` prove `ret_pop == 0`.
            |a, e| {
                a.call(e.at[4] as u64)?;
                a.ret()
            },
            // fn 3 (T): reads ZF from MID's `cmp eax, 5`!
            |a, _| {
                let mut eq = a.create_label();
                a.je(eq)?;
                a.mov(eax, 0x1111)?;
                a.ret()?;
                a.set_label(&mut eq)?;
                a.mov(eax, 0x9999)?;
                a.ret()
            },
            // fn 4 (H): inc eax; ret
            |a, _| {
                a.inc(eax)?;
                a.ret()
            },
        ],
    )];
    let p = program(v);
    translate(&p, &out).unwrap();

    // H321: verify tc's `bodies.ret_pop` propagated to MID's generated IR in both forms.
    let mid = p.at[0][1];
    let ll_port = std::fs::read_to_string(out.join(format!("ir/t_{mid:x}.ll"))).unwrap();
    let ll_reg = std::fs::read_to_string(out.join(format!("ir/t_{mid:x}.ll-x86_64"))).unwrap();
    assert!(
        ll_port.contains("@tcir_ret_dispatch("),
        "H321: portable MID must emit @tcir_ret_dispatch via bodies.ret_pop:\n{ll_port}"
    );
    assert!(
        ll_reg.contains("@tcir_ret_jump("),
        "H321: register MID must emit @tcir_ret_jump via bodies.ret_pop:\n{ll_reg}"
    );

    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let bad = run_all(&p, load(&out));
    let target = std::env::var("TC_REFUSED_TARGET");
    assert!(bad.is_empty(), "{target:?}:\n{}", bad.join("\n"));
}

/// H364, H366, H367:
/// - H364: `call fetch; cmp al, 5; jmp edx` (indirect jump after a direct call with known pop)
///   must NOT count as a flag-dropping tail call; `T`'s `je` sees `cmp al, 5`.
/// - H366 (thunk): `push 1; call thunk; add esp, 4; cmp eax, 5; push T; ret` where `thunk` is
///   `jmp real_g`.
/// - H366 (indirect/import callee): `push 1; call eax; add esp, 4; cmp eax, 5; push T; ret` where
///   callee pop is unknown (`End::CallInd`), so `front.rs` keeps flags live at `ret` and
///   portable/register codegen spills `S_FLAGS` on the cold mismatch path for `T`.
/// - H367 (flags returned by `T`): `call MID; jc is_lt` where `MID` clears CF and exits via
///   `push T; ret`, and `T` sets CF via `cmp ecx, 4; ret` (`flag_modes` follows `push T; ret` so
///   `T` stores flags on return).
#[test]
fn h364_h366_h367_flags_and_push_ret() {
    for target in [HOST, "riscv64gc-unknown-linux-gnu"] {
        in_child(
            "flags::h364_h366_h367_child",
            &[("TC_REFUSED_TARGET", target)],
        );
    }
}

#[test]
#[ignore = "h364_h366_h367_flags_and_push_ret runs it, with tc's environment"]
fn h364_h366_h367_child() {
    use iced_x86::code_asm::{al, esp};
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let v = vec![
        // 1. H364: `call fetch; cmp al, 5; jmp edx` -> handler reads ZF.
        case(
            "h364_jmp_after_call",
            &[],
            &[
                |a, e| {
                    a.mov(eax, ecx)?;
                    a.and(eax, 7)?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                // fn 1 (MID): call fetch; cmp al, 5; jmp edx
                |a, e| {
                    a.call(e.at[2] as u64)?;
                    a.cmp(al, 5)?;
                    a.jmp(edx)
                },
                // fn 2 (fetch, known pop = 0): returns handler T in edx and eax+1 in eax
                |a, e| {
                    a.inc(eax)?;
                    a.mov(edx, e.at[3])?;
                    a.ret()
                },
                // fn 3 (T): reads ZF from MID's `cmp al, 5`
                |a, _| {
                    let mut eq = a.create_label();
                    a.je(eq)?;
                    a.mov(eax, 0x1111)?;
                    a.ret()?;
                    a.set_label(&mut eq)?;
                    a.mov(eax, 0x9999)?;
                    a.ret()
                },
            ],
        ),
        // 2. H366 (thunk callee): `push 1; call thunk; add esp, 4; cmp eax, 5; push T; ret`.
        case(
            "h366_thunk_callee",
            &[],
            &[
                |a, e| {
                    a.mov(eax, ecx)?;
                    a.and(eax, 7)?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                // fn 1 (MID)
                |a, e| {
                    a.push(1)?;
                    a.call(e.at[2] as u64)?;
                    a.add(esp, 4)?;
                    a.cmp(eax, 5)?;
                    a.push(e.at[4] as i32)?;
                    a.ret()
                },
                // fn 2 (thunk): jmp real_g
                |a, e| a.jmp(e.at[3] as u64),
                // fn 3 (real_g): inc eax; ret
                |a, _| {
                    a.inc(eax)?;
                    a.ret()
                },
                // fn 4 (T): reads ZF from MID's `cmp eax, 5`
                |a, _| {
                    let mut eq = a.create_label();
                    a.je(eq)?;
                    a.mov(eax, 0x2222)?;
                    a.ret()?;
                    a.set_label(&mut eq)?;
                    a.mov(eax, 0x8888)?;
                    a.ret()
                },
            ],
        ),
        // 3. H366 (unknown-pop indirect/import callee): `push 1; call edx; add esp, 4; cmp eax, 5; push T; ret`.
        case(
            "h366_indirect_callee",
            &[],
            &[
                |a, e| {
                    a.mov(eax, ecx)?;
                    a.and(eax, 7)?;
                    a.mov(edx, e.at[2])?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                // fn 1 (MID): indirect call (`End::CallInd`) leaves ESP unknown before `push T; ret`
                |a, e| {
                    a.push(1)?;
                    a.call(edx)?;
                    a.add(esp, 4)?;
                    a.cmp(eax, 5)?;
                    a.push(e.at[3] as i32)?;
                    a.ret()
                },
                // fn 2 (callee reached via pointer): inc eax; ret
                |a, _| {
                    a.inc(eax)?;
                    a.ret()
                },
                // fn 3 (T): reads ZF from MID's `cmp eax, 5`
                |a, _| {
                    let mut eq = a.create_label();
                    a.je(eq)?;
                    a.mov(eax, 0x3333)?;
                    a.ret()?;
                    a.set_label(&mut eq)?;
                    a.mov(eax, 0x7777)?;
                    a.ret()
                },
            ],
        ),
        // 4. H367 (flags returned by T): `call MID; jc is_lt` where MID does `xor eax, eax; push T; ret`
        //    and T computes `cmp edx, 4; ret` (also verifies ecx set by T survives).
        case(
            "h367_flags_returned_by_t",
            &[],
            &[
                |a, e| {
                    let mut lt = a.create_label();
                    a.mov(edx, ecx)?;
                    a.and(edx, 7)?;
                    a.call(e.at[1] as u64)?;
                    a.jc(lt)?;
                    a.mov(eax, 0x4444)?;
                    a.add(eax, ecx)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()?;
                    a.set_label(&mut lt)?;
                    a.mov(eax, 0x6666)?;
                    a.add(eax, ecx)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                // fn 1 (MID): clobbers ecx and clears CF, then transfers to T via `push T; ret`
                |a, e| {
                    a.mov(ecx, 0x9999)?;
                    a.xor(eax, eax)?;
                    a.push(e.at[2] as i32)?;
                    a.ret()
                },
                // fn 2 (T): sets CF (edx < 4) and sets ecx, then returns directly to caller
                |a, _| {
                    a.mov(ecx, 0x100)?;
                    a.cmp(edx, 4)?;
                    a.ret()
                },
            ],
        ),
        // 5. H401 (push reg; ret with unrelated constant store must preserve ECX in T):
        //    C: call MID; add eax, ecx. MID: store 0 to stack; push eax; ret. T: mov ecx, 0x100; ret.
        case(
            "h401_push_reg_ret_preserves_ecx",
            &[],
            &[
                |a, e| {
                    a.mov(eax, e.at[2])?;
                    a.call(e.at[1] as u64)?;
                    a.add(eax, ecx)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                // fn 1 (MID): clobbers ecx and stores an unrelated constant 0 before `push eax; ret`.
                |a, _| {
                    a.mov(ecx, 0x7777)?;
                    a.sub(esp, 4)?;
                    a.mov(dword_ptr(esp), 0)?;
                    a.add(esp, 4)?;
                    a.push(eax)?;
                    a.ret()
                },
                // fn 2 (T): reached ONLY via `push eax; ret`; writes ecx and eax.
                |a, _| {
                    a.mov(ecx, 0x1234)?;
                    a.mov(eax, 0x5000)?;
                    a.ret()
                },
            ],
        ),
        // 6. H403: `pop edx; cmp eax, 5; push T; ret` overwrites `[entry_esp]` (`ESP == 0`), so
        //    both flags into T and ECX returned by T must be preserved.
        case(
            "h403_pop_push_slot0_ret",
            &[],
            &[
                |a, e| {
                    a.mov(eax, ecx)?;
                    a.and(eax, 7)?;
                    a.call(e.at[1] as u64)?;
                    a.add(eax, ecx)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                // fn 1 (WRAP): pushes dummy return address above C's return address.
                |a, e| {
                    a.call(e.at[2] as u64)?;
                    a.ret()
                },
                // fn 2 (MID): pops WRAP's return address, compares, pushes T at `[entry_esp]`, ret.
                |a, e| {
                    a.pop(edx)?;
                    a.cmp(eax, 5)?;
                    a.push(e.at[3] as i32)?;
                    a.ret()
                },
                // fn 3 (T): reads ZF from MID's `cmp eax, 5` and returns ECX directly to C.
                |a, _| {
                    let mut eq = a.create_label();
                    a.mov(ecx, 0x200)?;
                    a.je(eq)?;
                    a.mov(eax, 0x1100)?;
                    a.ret()?;
                    a.set_label(&mut eq)?;
                    a.mov(eax, 0x9900)?;
                    a.ret()
                },
            ],
        ),
        // 7. H403: `cmp eax, 5; mov dword [esp], T; ret` overwrites `[entry_esp]` in place.
        case(
            "h403_mov_esp_slot0_ret",
            &[],
            &[
                |a, e| {
                    a.mov(eax, ecx)?;
                    a.and(eax, 7)?;
                    a.call(e.at[1] as u64)?;
                    a.add(eax, ecx)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, e| {
                    a.call(e.at[2] as u64)?;
                    a.ret()
                },
                |a, e| {
                    a.cmp(eax, 5)?;
                    a.mov(dword_ptr(esp), e.at[3])?;
                    a.ret()
                },
                |a, _| {
                    let mut eq = a.create_label();
                    a.mov(ecx, 0x300)?;
                    a.je(eq)?;
                    a.mov(eax, 0x1200)?;
                    a.ret()?;
                    a.set_label(&mut eq)?;
                    a.mov(eax, 0x8800)?;
                    a.ret()
                },
            ],
        ),
        // 7. H406: `mov eax, T; test eax, eax; push eax; ret` keeps T known through `test` so
        //    `flag_modes` propagates `returns_flags` to T.
        case(
            "h406_mov_test_push_ret_flags",
            &[],
            &[
                |a, e| {
                    let mut lt = a.create_label();
                    a.mov(edx, ecx)?;
                    a.and(edx, 7)?;
                    a.call(e.at[1] as u64)?;
                    a.jc(lt)?;
                    a.mov(eax, 0xaaaa)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()?;
                    a.set_label(&mut lt)?;
                    a.mov(eax, 0xbbbb)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                // fn 1 (MID): `mov eax, T; test eax, eax; push eax; ret`
                |a, e| {
                    a.mov(eax, e.at[2])?;
                    a.test(eax, eax)?;
                    a.push(eax)?;
                    a.ret()
                },
                // fn 2 (T): returns CF = (edx < 4)
                |a, _| {
                    a.cmp(edx, 4)?;
                    a.ret()
                },
            ],
        ),
        // 8. H404: split function (> MAX_FUNC_BLOCKS = 500) whose tail chunk does
        //    `cmp eax, 5; push T; ret`; both ZF into T and ECX returned by T must survive.
        case(
            "h404_split_chunk_push_ret",
            &[],
            &[
                |a, e| {
                    a.mov(eax, ecx)?;
                    a.and(eax, 7)?;
                    a.call(e.at[1] as u64)?;
                    a.add(eax, ecx)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                // fn 1 (MID): 505 tiny blocks forcing `partition_selected` to split into chunks,
                // ending in `cmp eax, 5; push T; ret` inside the tail chunk.
                |a, e| {
                    let mut early = a.create_label();
                    a.mov(ecx, 0x5555)?;
                    for _ in 0..505 {
                        a.cmp(eax, 999)?;
                        a.je(early)?;
                    }
                    a.cmp(eax, 5)?;
                    a.push(e.at[2] as i32)?;
                    a.ret()?;
                    a.set_label(&mut early)?;
                    a.mov(eax, 0)?;
                    a.ret()
                },
                // fn 2 (T): reads ZF from tail chunk's `cmp eax, 5` and returns ECX to caller.
                |a, _| {
                    let mut eq = a.create_label();
                    a.mov(ecx, 0x4040)?;
                    a.je(eq)?;
                    a.mov(eax, 0x1000)?;
                    a.ret()?;
                    a.set_label(&mut eq)?;
                    a.mov(eax, 0x9000)?;
                    a.ret()
                },
            ],
        ),
        // 9. H431: split function where chunk 0 jumps directly to a block in chunk 1 that is NOT
        //     chunk 1's block 0 (unreached from chunk 1's entry) and runs `cmp eax, 5; push T; ret`.
        case(
            "h431_split_sibling_entered_block_push_ret",
            &[],
            &[
                |a, e| {
                    a.mov(eax, ecx)?;
                    a.and(eax, 7)?;
                    a.call(e.at[1] as u64)?;
                    a.add(eax, ecx)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, e| {
                    let mut early = a.create_label();
                    let mut sib_entry = a.create_label();
                    a.mov(ecx, 0x5555)?;
                    a.cmp(eax, 8)?;
                    a.jb(sib_entry)?;
                    for _ in 0..505 {
                        a.cmp(eax, 999)?;
                        a.je(early)?;
                    }
                    a.set_label(&mut early)?;
                    a.mov(eax, 1)?;
                    a.ret()?;
                    a.set_label(&mut sib_entry)?;
                    a.cmp(eax, 5)?;
                    a.push(e.at[2] as i32)?;
                    a.ret()
                },
                |a, _| {
                    let mut eq = a.create_label();
                    a.mov(ecx, 0x4310)?;
                    a.je(eq)?;
                    a.mov(eax, 0x1400)?;
                    a.ret()?;
                    a.set_label(&mut eq)?;
                    a.mov(eax, 0x8400)?;
                    a.ret()
                },
            ],
        ),
        // 11. H432: `cmp eax, 5; push T; ret 4` (`d == -4`, `d + 4 + ret_imm == +4 > 0` yet `d < 0`
        //     so slot is the function's own) must keep ZF live into T.
        case(
            "h432_push_ret_imm4",
            &[],
            &[
                |a, e| {
                    a.mov(eax, ecx)?;
                    a.and(eax, 7)?;
                    a.call(e.at[1] as u64)?;
                    a.add(eax, ecx)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, e| {
                    a.call(e.at[2] as u64)?;
                    a.ret()
                },
                |a, e| {
                    a.cmp(eax, 5)?;
                    a.push(e.at[3] as i32)?;
                    a.ret_1(4)
                },
                |a, _| {
                    let mut eq = a.create_label();
                    a.mov(ecx, 0x4320)?;
                    a.je(eq)?;
                    a.mov(eax, 0x1500)?;
                    a.ret()?;
                    a.set_label(&mut eq)?;
                    a.mov(eax, 0x8500)?;
                    a.ret()
                },
            ],
        ),
    ];
    let p = program(v);
    translate(&p, &out).unwrap();

    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let bad = run_all(&p, load(&out));
    let target = std::env::var("TC_REFUSED_TARGET");
    assert!(bad.is_empty(), "{target:?}:\n{}", bad.join("\n"));
}

/// H430 / H468: standalone module (without `h401_push_reg_ret`, which would otherwise force
/// `ret_unknown` across open functions) verifying that `mov [esp], T` in block 0 followed by
/// `ret` in a different block `L` preserves both ZF into `T` and `ECX` returned by `T`.
#[test]
fn h430_cross_block_ret_slot_preserves_ecx() {
    for target in [HOST, "riscv64gc-unknown-linux-gnu"] {
        in_child("flags::h430_child", &[("TC_REFUSED_TARGET", target)]);
    }
}

#[test]
#[ignore = "h430_cross_block_ret_slot_preserves_ecx runs it, with tc's environment"]
fn h430_child() {
    use iced_x86::code_asm::esp;
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let v = vec![case(
        "h430_mov_esp_ret_other_block",
        &[],
        &[
            |a, e| {
                a.mov(eax, ecx)?;
                a.and(eax, 7)?;
                a.call(e.at[1] as u64)?;
                a.add(eax, ecx)?;
                a.mov(dword_ptr(edi), eax)?;
                a.ret()
            },
            |a, e| {
                a.call(e.at[2] as u64)?;
                a.ret()
            },
            |a, e| {
                let mut out = a.create_label();
                a.mov(dword_ptr(esp), e.at[3])?;
                a.cmp(eax, 5)?;
                a.jne(out)?;
                a.inc(edx)?;
                a.set_label(&mut out)?;
                a.ret()
            },
            |a, _| {
                let mut eq = a.create_label();
                a.mov(ecx, 0x4300)?;
                a.je(eq)?;
                a.mov(eax, 0x1300)?;
                a.ret()?;
                a.set_label(&mut eq)?;
                a.mov(eax, 0x8300)?;
                a.ret()
            },
        ],
    )];
    let p = program(v);
    translate(&p, &out).unwrap();
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return;
    }
    let bad = run_all(&p, load(&out));
    let target = std::env::var("TC_REFUSED_TARGET");
    assert!(bad.is_empty(), "h430 ({target:?}):\n{}", bad.join("\n"));
}
