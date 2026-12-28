//! Functions that call each other with the guest's registers in host registers (llvm_body.rs),
//! each compiled as a module of its own as tc writes them, linked, entered as the runtime does and
//! compared with the interpreter: what comes back from a call, every way out of a function, and
//! the entries in its middle.

use crate::calls::{X86_64, X86_64_CHECKED};
use crate::ir::Region;
use crate::llvm;
use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, Loaded, SPAN, WVALS, b, check_linked_call, install_leaf,
    load_modules_with_args, stubs,
};
use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};
use std::collections::{BTreeSet, HashMap};

/// Where function `k` of a case is.
pub(crate) const fn at(k: u32) -> u32 {
    CODE + k * SPAN
}

pub(crate) struct Linked {
    pub(crate) ctx: Context,
    pub(crate) m: Loaded,
    pub(crate) text: Vec<String>,
}

/// Function k of `funs` at `at(k)`, all lowered and linked; `rust` more are callees that weren't
/// lowered, which the interpreter runs. None without LLVM's tools.
fn link(name: &str, funs: Vec<Asm>, rust: Vec<Asm>) -> Option<Linked> {
    link_with(
        name,
        funs,
        rust,
        &HashMap::new(),
        llvm::BodyFacts::default(),
        None,
    )
}

fn link_with(
    name: &str,
    funs: Vec<Asm>,
    rust: Vec<Asm>,
    depths: &HashMap<u32, HashMap<u32, usize>>,
    facts: llvm::BodyFacts,
    returns_flags: Option<&[u32]>,
) -> Option<Linked> {
    link_predicted(name, funs, rust, depths, facts, returns_flags, &[])
}

/// `link_with`, a profile predicting `predict` at every call through a pointer.
pub(crate) fn link_predicted(
    name: &str,
    funs: Vec<Asm>,
    rust: Vec<Asm>,
    depths: &HashMap<u32, HashMap<u32, usize>>,
    facts: llvm::BodyFacts,
    returns_flags: Option<&[u32]>,
    predict: &[u32],
) -> Option<Linked> {
    link_predicted_row(
        name,
        funs,
        rust,
        depths,
        facts,
        returns_flags,
        predict,
        &X86_64,
    )
}

/// `link_predicted` on a chosen target row (`X86_64` or `X86_64_CHECKED`).
pub(crate) fn link_predicted_row(
    name: &str,
    funs: Vec<Asm>,
    rust: Vec<Asm>,
    depths: &HashMap<u32, HashMap<u32, usize>>,
    facts: llvm::BodyFacts,
    returns_flags: Option<&[u32]>,
    predict: &[u32],
    row: &'static crate::calls::Row,
) -> Option<Linked> {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let n = funs.len() as u32;
    let regions: Vec<Region> = (0..)
        .zip(funs)
        .map(|(k, f)| install_leaf(&mut ctx, at(k), f))
        .collect();
    let mut callees = BTreeSet::new();
    for (k, f) in (n..).zip(rust) {
        install_leaf(&mut ctx, at(k), f);
        callees.insert(at(k));
    }
    link_regions(
        name,
        ctx,
        &regions,
        &callees,
        |pc| pc,
        |plan| {
            plan.registers = Some(row);
            plan.depths = Some(depths);
            plan.bodies = facts;
            if let Some(marks) = returns_flags {
                plan.return_flags(marks.iter().copied().collect());
                plan.read_flags(BTreeSet::new());
            }
            if !predict.is_empty() {
                // bind_profile keeps the calls whose target isn't a constant.
                let hints: HashMap<u32, Vec<u32>> = (regions.iter().flat_map(|r| &r.blocks))
                    .filter_map(|b| match b.ops.last() {
                        Some(crate::ir::Op::Call(c)) => Some((c.exit.at, predict.to_vec())),
                        _ => None,
                    })
                    .collect();
                plan.bind_profile(&regions, &hints, |_| true);
            }
        },
    )
}

/// `regions`, whose code is in `ctx`, each a module in the form with registers in host
/// registers, linked with stubs for `callees`. `owner` names the region a pc belongs to, and
/// `set` completes the plan.
pub(crate) fn link_regions<'a>(
    name: &str,
    ctx: Context,
    regions: &'a [Region],
    callees: &BTreeSet<u32>,
    owner: impl Fn(u32) -> u32,
    set: impl FnOnce(&mut llvm::Indirect<'a>),
) -> Option<Linked> {
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(regions, &[], |_| true);
    let host_row = crate::calls::Row::of(std::env::consts::ARCH).unwrap_or(&X86_64);
    plan.registers = Some(host_row);
    set(&mut plan);
    let resolve = |pc| Some(format!("tcc_{:x}", owner(pc)));
    let text: Vec<String> = regions
        .iter()
        .map(|r| {
            let (_, native) = llvm::module_tc_linked(r, &by_pc, &resolve, &plan);
            native.expect("the form is on")
        })
        .collect();
    let stubs = stubs(callees);
    let mut modules: Vec<&str> = text.iter().map(String::as_str).collect();
    modules.push(&stubs);
    let m = load_modules_with_args(
        &modules,
        name,
        &[CODE],
        plan.addresses.is_folded(),
        &[],
        &[],
    )?;
    Some(Linked { ctx, m, text })
}

#[cfg(target_arch = "x86_64")]
fn host_supports_v3() -> bool {
    std::arch::is_x86_feature_detected!("avx2")
        && std::arch::is_x86_feature_detected!("bmi1")
        && std::arch::is_x86_feature_detected!("bmi2")
        && std::arch::is_x86_feature_detected!("fma")
        && std::arch::is_x86_feature_detected!("f16c")
        && std::arch::is_x86_feature_detected!("lzcnt")
        && std::arch::is_x86_feature_detected!("movbe")
        && std::arch::is_x86_feature_detected!("popcnt")
}

#[cfg(target_arch = "x86_64")]
fn link_regions_v3<'a>(
    name: &str,
    ctx: Context,
    regions: &'a [Region],
    callees: &BTreeSet<u32>,
    owner: impl Fn(u32) -> u32,
    set: impl FnOnce(&mut llvm::Indirect<'a>),
) -> Option<Linked> {
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(regions, &[], |_| true);
    plan.registers = Some(&X86_64);
    set(&mut plan);
    let resolve = |pc| Some(format!("tcc_{:x}", owner(pc)));
    let text: Vec<String> = regions
        .iter()
        .map(|r| {
            let (_, native) = llvm::module_tc_linked(r, &by_pc, &resolve, &plan);
            native.expect("the form is on")
        })
        .collect();
    let stubs = stubs(callees);
    let mut modules: Vec<&str> = text.iter().map(String::as_str).collect();
    modules.push(&stubs);
    let m = load_modules_with_args(
        &modules,
        name,
        &[CODE],
        plan.addresses.is_folded(),
        &["-mcpu=x86-64-v3"],
        &["-mcpu=x86-64-v3", "-fp-contract=off"],
    )?;
    Some(Linked { ctx, m, text })
}

impl Linked {
    /// Run function 0 from many registers until it returns or arrives at `end`.
    pub(crate) fn run(&mut self, end: u32, prep: impl Fn(&mut Context)) {
        for (i, v) in WVALS.into_iter().enumerate() {
            check_linked_call(&mut self.ctx, &self.m, CODE, end, |ctx| {
                let r = &mut ctx.cpu.regs;
                (r.eax, r.ecx, r.edx) = (v, WVALS[(i + 5) % 16], WVALS[(i + 11) % 16]);
                (r.ebx, r.ebp) = (v.rotate_left(9), !v);
                prep(ctx);
            });
        }
    }
}

pub(crate) fn none(_: &mut Context) {}

/// Every register goes in and comes back changed, through two calls; arguments on the stack that
/// the callee pops; flags a caller reads after the return.
#[test]
fn registers_cross_calls() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        a.push(ebx)?;
        a.push(ebp)?;
        a.push(ecx)?;
        a.push(eax)?;
        a.call(at(1) as u64)?;
        a.adc(eax, edx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.call(at(1) as u64)?;
        a.sbb(ecx, ebx)?;
        a.pop(ebp)?;
        a.pop(ebx)?;
        a.ret()
    });
    let middle = b(|a| {
        a.mov(edx, dword_ptr(esp + 4))?;
        a.xor(ebp, edx)?;
        a.call(at(2) as u64)?;
        a.lea(ebx, dword_ptr(ebx + eax * 4 + 7))?;
        a.add(edx, dword_ptr(esp + 8))?;
        a.ret_1(8)
    });
    let leaf = b(|a| {
        a.push(edi)?;
        a.mov(edi, dword_ptr(esi))?;
        a.imul_2(eax, edi)?;
        a.pop(edi)?;
        a.inc(ecx)?;
        a.ret()
    });
    let Some(mut l) = link("body_registers", vec![caller, middle, leaf], vec![]) else {
        return;
    };
    let cc = if cfg!(target_arch = "aarch64") {
        "call preserve_nonecc"
    } else {
        "call x86_regcallcc"
    };
    assert!(l.text[0].contains(cc), "{}", l.text[0]);
    l.run(DONE, none);
}

/// Recursion, and the refused call at each depth: the trampoline makes it with the return
/// address on the stack.
#[test]
fn recursion_and_the_depth_bound() {
    let _serial = crate::tests_exec::serial();
    // The caller overwrites all arithmetic flags. No recursive call
    // needs to return them, but the oracle still checks the final word.
    let outer = b(|a| {
        a.call(at(1) as u64)?;
        a.test(eax, eax)?;
        a.ret()
    });
    let fib = b(|a| {
        let mut small = a.create_label();
        a.and(ecx, 7)?;
        a.cmp(ecx, 2)?;
        a.jb(small)?;
        a.push(ecx)?;
        a.dec(ecx)?;
        a.call(at(1) as u64)?;
        a.mov(ecx, dword_ptr(esp))?;
        a.mov(dword_ptr(esp), eax)?;
        a.sub(ecx, 2)?;
        a.call(at(1) as u64)?;
        a.pop(edx)?;
        a.add(eax, edx)?;
        a.ret()?;
        a.set_label(&mut small)?;
        a.mov(eax, ecx)?;
        a.ret()
    });
    let Some(mut l) = link_with(
        "body_recursion",
        vec![outer, fib],
        vec![],
        &HashMap::new(),
        Default::default(),
        Some(&[CODE]),
    ) else {
        return;
    };
    l.run(DONE, none);
    assert_eq!(l.ctx.depth, 2);
}

/// `link` on the explicit finite-depth checked x86-64 row (`X86_64_CHECKED`), for tests that
/// explicitly lower `limit` (`THESEUS_MAX_DEPTH` / `ucdiff` checked path).
fn link_checked(name: &str, funs: Vec<Asm>, rust: Vec<Asm>) -> Option<Linked> {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let n = funs.len() as u32;
    let regions: Vec<Region> = (0..)
        .zip(funs)
        .map(|(k, f)| install_leaf(&mut ctx, at(k), f))
        .collect();
    let mut callees = BTreeSet::new();
    for (k, f) in (n..).zip(rust) {
        install_leaf(&mut ctx, at(k), f);
        callees.insert(at(k));
    }
    link_regions(
        name,
        ctx,
        &regions,
        &callees,
        |pc| pc,
        |plan| {
            plan.registers = Some(&X86_64_CHECKED);
        },
    )
}

/// The call at the bound isn't made: the function is left at the callee's start.
#[test]
fn a_refused_call_leaves() {
    let _serial = crate::tests_exec::serial();
    let caller = |to: u32| {
        b(move |a| {
            a.push(ebx)?;
            a.add(ebx, edx)?;
            a.call(to as u64)?;
            a.pop(ebx)?;
            a.ret()
        })
    };
    let funs = vec![
        caller(at(1)),
        caller(at(2)),
        b(|a| {
            a.xor(eax, ebx)?;
            a.mov(dword_ptr(esi + 8), eax)?;
            a.call(at(3) as u64)?;
            a.ret()
        }),
        b(|a| {
            a.push(ecx)?;
            a.pop(edx)?;
            a.ret()
        }),
    ];
    let Some(mut l) = link_checked("body_refused", funs, vec![]) else {
        return;
    };
    // `enter` counts one call; the depth is 2 when it starts.
    for (limit, end) in [(2, at(1)), (3, at(2))] {
        unsafe { *l.m.limit = limit };
        l.run(end, none);
    }
    unsafe { *l.m.limit = 9 };
    l.run(DONE, none);
}

/// A callee that returns elsewhere, from two calls down.
#[test]
fn a_wild_return_leaves() {
    let _serial = crate::tests_exec::serial();
    let funs = vec![
        b(|a| {
            a.push(ebp)?;
            a.call(at(1) as u64)?;
            a.pop(ebp)?;
            a.ret()
        }),
        b(|a| {
            a.xor(edi, eax)?;
            a.call(at(2) as u64)?;
            a.inc(edi)?;
            a.ret()
        }),
        b(|a| {
            a.add(ebx, edx)?;
            a.mov(dword_ptr(esp), DATA)?;
            a.ret()
        }),
    ];
    let Some(mut l) = link("body_wild", funs, vec![]) else {
        return;
    };
    l.run(DATA, none);
}

/// `longjmp` past a frame, back to an outer call's return address, also when the calls in
/// between are activations of the same function at the same call site.
#[test]
fn a_jump_back_to_an_outer_call() {
    let _serial = crate::tests_exec::serial();
    let funs = || {
        vec![
            b(|a| {
                a.push(ebp)?;
                a.mov(ebp, esp)?;
                a.and(ecx, 3)?;
                a.lea(edx, dword_ptr(esp - 4))?;
                a.call(at(1) as u64)?;
                a.xor(eax, 0x55)?;
                a.mov(esp, ebp)?;
                a.pop(ebp)?;
                a.ret()
            }),
            // Calls itself ECX times, then goes back to the return of the outermost call.
            b(|a| {
                let mut out = a.create_label();
                a.add(eax, ecx)?;
                a.jecxz(out)?;
                a.dec(ecx)?;
                a.call(at(1) as u64)?;
                a.add(eax, 0x1000)?;
                a.ret()?;
                a.set_label(&mut out)?;
                a.mov(ecx, dword_ptr(edx))?;
                a.lea(esp, dword_ptr(edx + 4))?;
                a.jmp(ecx)
            }),
            // Not reached; keeps the module count at three.
            b(|a| a.ret()),
        ]
    };
    let bytes = crate::tests_tcexec_fns::assemble(&funs()[0], CODE, "body_longjmp");
    let next_pc = iced_x86::Decoder::with_ip(32, &bytes, CODE as u64, 0)
        .into_iter()
        .find(|i| i.flow_control() == iced_x86::FlowControl::Call)
        .expect("call instruction")
        .next_ip32();
    let mut facts = llvm::BodyFacts::default();
    facts.owners.insert(CODE, [(next_pc, (true, -4))].into());
    let Some(mut l) = link_with(
        "body_longjmp_owner",
        funs(),
        vec![],
        &HashMap::new(),
        facts,
        None,
    ) else {
        return;
    };
    l.run(DONE, none);
}

/// Review 4.1: `llvm_body.rs::come_back` must not hijack an `EXIT_JUMP` to `next` in an inner
/// recursive activation when `ESP` belongs to an outer activation (longjmp out of recursion).
/// Without owner facts it goes through the trampoline (2 entries); with owner facts the outer
/// activation resumes locally (1 entry). In both cases `ctx.depth` returns to 2.
#[test]
fn review_4_1_come_back_recursive_longjmp_checks_activation() {
    let _serial = crate::tests_exec::serial();
    // DATA+0x20: saved outer ESP; DATA+0x24: saved return address (`next` in F).
    // F(ecx = depth):
    //   if ecx == 2 { save esp + next; call F(1); ... }
    //   if ecx == 1 { call F(0); ... }
    //   if ecx == 0 { restore saved esp; mov eax, 0x42; jmp [DATA+0x24] }
    let make_f = || {
        b(|a| {
            let mut not2 = a.create_label();
            let mut leaf = a.create_label();
            let mut after_call = a.create_label();
            a.cmp(ecx, 0)?;
            a.je(leaf)?;
            a.cmp(ecx, 2)?;
            a.jne(not2)?;
            a.mov(dword_ptr(DATA + 0x20), esp)?;
            a.set_label(&mut not2)?;
            a.dec(ecx)?;
            a.call(at(0) as u64)?;
            a.set_label(&mut after_call)?;
            a.add(eax, 1)?;
            a.ret()?;
            a.set_label(&mut leaf)?;
            a.mov(esp, dword_ptr(DATA + 0x20))?;
            a.mov(eax, 0x42)?;
            a.jmp(dword_ptr(DATA + 0x24))
        })
    };
    let bytes = crate::tests_tcexec_fns::assemble(&make_f(), at(0), "review_4_1");
    let next_pc = iced_x86::Decoder::with_ip(32, &bytes, at(0) as u64, 0)
        .into_iter()
        .find(|i| i.flow_control() == iced_x86::FlowControl::Call)
        .expect("call instruction")
        .next_ip32();
    let prep = |ctx: &mut Context| {
        ctx.cpu.regs.ecx = 2;
        ctx.memory.write::<u32>(DATA + 0x24, next_pc);
    };
    let Some(mut l) = link("review_4_1_recursive_longjmp", vec![make_f()], vec![]) else {
        return;
    };
    // Direct jump from F(0) to its own return address `next_pc` resumes in F(1) and unwinds
    // F(2) cleanly on `DONE` in 1 entry, with depth back at 2.
    assert_eq!(crate::tests_tcexec_longjmp::run(&mut l, prep), 1);
    assert_eq!(l.ctx.depth, 2);

    // Through a helper `longjmp` (at(1)), whose entry return address is inside F(0) rather than
    // `next_pc`: F(1) must NOT hijack the `EXIT_JUMP` to `next_pc`. Without owner facts it
    // returns to the trampoline (2 entries); with owner facts F(2) resumes locally (1 entry).
    let make_via = || {
        let f = b(|a| {
            let mut not2 = a.create_label();
            let mut leaf = a.create_label();
            a.cmp(ecx, 0)?;
            a.je(leaf)?;
            a.cmp(ecx, 2)?;
            a.jne(not2)?;
            a.mov(dword_ptr(DATA + 0x20), esp)?;
            a.set_label(&mut not2)?;
            a.dec(ecx)?;
            a.call(at(0) as u64)?;
            a.add(eax, 1)?;
            a.ret()?;
            a.set_label(&mut leaf)?;
            a.call(at(1) as u64)?;
            a.ret()
        });
        let lj = b(|a| {
            a.mov(esp, dword_ptr(DATA + 0x20))?;
            a.mov(eax, 0x42)?;
            a.jmp(dword_ptr(DATA + 0x24))
        });
        vec![f, lj]
    };
    let bytes = crate::tests_tcexec_fns::assemble(&make_via()[0], at(0), "review_4_1_via");
    let next_pc = iced_x86::Decoder::with_ip(32, &bytes, at(0) as u64, 0)
        .into_iter()
        .find(|i| i.flow_control() == iced_x86::FlowControl::Call)
        .expect("call instruction")
        .next_ip32();
    let prep = |ctx: &mut Context| {
        ctx.cpu.regs.ecx = 2;
        ctx.memory.write::<u32>(DATA + 0x24, next_pc);
    };
    let mut l = link("review_4_1_via_up", make_via(), vec![]).unwrap();
    assert_eq!(crate::tests_tcexec_longjmp::run(&mut l, prep), 2);
    assert_eq!(l.ctx.depth, 2);

    let mut facts = llvm::BodyFacts::default();
    facts.owners.insert(CODE, [(next_pc, (false, 0))].into());
    let mut l = link_with(
        "review_4_1_via_owner",
        make_via(),
        vec![],
        &HashMap::new(),
        facts,
        None,
    )
    .unwrap();
    assert_eq!(crate::tests_tcexec_longjmp::run(&mut l, prep), 1);
    assert_eq!(l.ctx.depth, 2);
}

/// A return with `pop; jmp`, a call through a pointer and into Rust, and a tail jump.
#[test]
fn other_ways_in_and_out() {
    let _serial = crate::tests_exec::serial();
    let funs = vec![
        b(|a| {
            a.push(eax)?;
            a.call(at(1) as u64)?;
            a.add(eax, ecx)?;
            a.mov(edx, at(3))?;
            a.call(edx)?;
            a.xor(ebx, eax)?;
            a.call(at(3) as u64)?;
            a.pop(ecx)?;
            a.jmp(at(2) as u64)
        }),
        b(|a| {
            a.pop(ecx)?;
            a.add(eax, 5)?;
            a.jmp(ecx)
        }),
        b(|a| {
            a.sub(edi, eax)?;
            a.ret()
        }),
    ];
    let rust = vec![b(|a| {
        a.add(eax, 0x1111)?;
        a.add(ebp, eax)?;
        a.ret()
    })];
    let Some(mut l) = link("body_ways", funs, rust) else {
        return;
    };
    l.run(DONE, none);
}

/// Two functions that jump to each other 100,000 times: one host frame, or the stack would end.
#[test]
fn tail_jumps_take_no_stack() {
    let _serial = crate::tests_exec::serial();
    let step = |to: u32| {
        b(move |a| {
            let mut out = a.create_label();
            a.dec(ecx)?;
            a.jz(out)?;
            a.add(eax, ecx)?;
            a.jmp(to as u64)?;
            a.set_label(&mut out)?;
            a.ret()
        })
    };
    let Some(mut l) = link("body_tail", vec![step(at(1)), step(at(0))], vec![]) else {
        return;
    };
    check_linked_call(&mut l.ctx, &l.m, CODE, DONE, |ctx| {
        ctx.cpu.regs.ecx = 100_000
    });
}

/// XMM and x87 values a caller holds across calls that use the same registers.
#[test]
fn vectors_and_x87_cross_calls() {
    let _serial = crate::tests_exec::serial();
    let funs = vec![
        b(|a| {
            a.movups(xmm1, xmmword_ptr(esi))?;
            a.fld(dword_ptr(esi + 4))?;
            a.addps(xmm0, xmm1)?;
            a.call(at(1) as u64)?;
            a.fstp(dword_ptr(esi + 32))?;
            a.mulps(xmm1, xmm0)?;
            a.movups(xmmword_ptr(esi + 16), xmm1)?;
            a.ret()
        }),
        b(|a| {
            a.fadd_2(st0, st0)?;
            a.addps(xmm0, xmm0)?;
            a.xorps(xmm3, xmm0)?;
            a.call(at(2) as u64)?;
            a.addps(xmm0, xmm3)?;
            a.ret()
        }),
        b(|a| {
            a.inc(eax)?;
            a.ret()
        }),
    ];
    let Some(mut l) = link("body_vectors", funs, vec![]) else {
        return;
    };
    let finite = |ctx: &mut Context| {
        for k in 0..12 {
            let v = (1.5 + k as f32).to_bits();
            ctx.memory.write::<u32>(ctx.cpu.regs.esi + 4 * k, v);
        }
        for x in ctx.cpu64.xmm.iter_mut() {
            *x = 0x3f80_0000_4000_0000_3f00_0000_4040_0000;
        }
    };
    l.run(DONE, finite);
}

/// Registers changed and read in parts, with the calls between bodies.
#[test]
fn vector_parts_cross_calls() {
    let _serial = crate::tests_exec::serial();
    for i in 0..48 {
        let funs = crate::tests_tcexec_simd::vec_flow_case(i, at(1)).into();
        let Some(mut l) = link("body_vector_parts", funs, vec![]) else {
            return;
        };
        l.run(DONE, |ctx| {
            for (k, x) in ctx.cpu64.xmm.iter_mut().enumerate() {
                *x = 0x0123_4567_89ab_cdef_0f1e_2d3c_4b5a_6978 << (k % 8) ^ k as u128;
            }
        });
    }
}

/// A chain of calls between functions that change and read registers in parts around each
/// call: refused at each depth (left at the callee with the registers in the state), then
/// made.
#[test]
fn vector_parts_at_the_depth_bound() {
    use crate::tests_tcexec_simd::{vec_next, vec_ops};
    let _serial = crate::tests_exec::serial();
    for i in 0..8u64 {
        let link_one = |k: u32| {
            b(move |a| {
                let mut s = 0x2545_f491_4f6c_dd1d ^ (i << 32 | k as u64);
                let n = vec_next(&mut s) % 4;
                vec_ops(a, &mut s, n + 1)?;
                if k < 3 {
                    a.call(at(k + 1) as u64)?;
                    let n = vec_next(&mut s) % 4;
                    vec_ops(a, &mut s, n)?;
                }
                a.ret()
            })
        };
        let funs = (0..4).map(link_one).collect();
        let Some(mut l) = link_checked("body_vector_bound", funs, vec![]) else {
            return;
        };
        let prep = |ctx: &mut Context| {
            for (k, x) in ctx.cpu64.xmm.iter_mut().enumerate() {
                *x = 0x7654_3210_fedc_ba98_8796_a5b4_c3d2_e1f0 >> (k % 8) ^ (k as u128) << 64;
            }
        };
        for (limit, end) in [(2, at(1)), (3, at(2)), (4, at(3))] {
            unsafe { *l.m.limit = limit };
            l.run(end, prep);
        }
        unsafe { *l.m.limit = 9 };
        l.run(DONE, prep);
    }
}

/// `link`, with the facts of which vector words go over each call. `direct`: called by code
/// outside, which reads every word it gets back.
fn link_words(name: &str, funs: Vec<Asm>, direct: &[u32], checked: bool) -> Option<Linked> {
    use crate::facts::{self, Callers};
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions: Vec<Region> = (0..)
        .zip(funs)
        .map(|(k, f)| install_leaf(&mut ctx, at(k), f))
        .collect();
    let refs: Vec<&Region> = regions.iter().collect();
    let facts = facts::analyze(&refs, crate::tests_facts::STRICT, &|_| None);
    let callers = Callers {
        open: &|_| false,
        direct: &direct.iter().copied().collect(),
        indirect: 0,
        whole: &|_| None,
    };
    let lanes = facts::lanes::analyze(&refs, &facts, &callers);
    let words = lanes.into_iter().map(|(pc, f)| (pc, f.words)).collect();
    let set = |plan: &mut llvm::Indirect<'_>| {
        if checked {
            plan.registers = Some(&X86_64_CHECKED);
        }
        plan.words = Some(words);
    };
    link_regions(name, ctx, &regions, &BTreeSet::new(), |pc| pc, set)
}

/// The same with the facts: only the words somebody reads go over a call. The interpreter
/// finishes what a refused call leaves, so every word that is read later was there.
#[test]
fn vector_words_cross_calls() {
    use crate::tests_tcexec_fns::check_linked_rest;
    use crate::tests_tcexec_simd::{vec_flow_case, vec_next, vec_ops};
    let _serial = crate::tests_exec::serial();
    let prep = |ctx: &mut Context| {
        for (k, x) in ctx.cpu64.xmm.iter_mut().enumerate() {
            *x = 0x7654_3210_fedc_ba98_8796_a5b4_c3d2_e1f0 >> (k % 8) ^ (k as u128) << 64;
        }
    };
    let flows = (0..48).map(|i| Vec::from(vec_flow_case(i, at(1))));
    // A chain, each second with a tail jump in it.
    let chains = (0..24u64).map(|i| {
        let one = |k: u32| {
            b(move |a| {
                let mut s = 0x6c62_272e_07bb_0142 ^ (i << 32 | k as u64);
                let n = vec_next(&mut s) % 4;
                vec_ops(a, &mut s, n + 1)?;
                match k {
                    3 => {}
                    2 if i % 2 == 0 => return a.jmp(at(3) as u64),
                    _ => {
                        a.call(at(k + 1) as u64)?;
                        let n = vec_next(&mut s) % 4;
                        vec_ops(a, &mut s, n)?;
                    }
                }
                a.ret()
            })
        };
        (0..4).map(one).collect::<Vec<Asm>>()
    });
    for funs in flows.chain(chains) {
        let Some(mut l) = link_words("body_vector_words", funs, &[CODE], true) else {
            return;
        };
        for limit in [2, 3, 4, 9] {
            unsafe { *l.m.limit = limit };
            for (i, v) in WVALS.into_iter().enumerate() {
                let left = check_linked_rest(&mut l.ctx, &l.m, CODE, |ctx| {
                    let r = &mut ctx.cpu.regs;
                    (r.eax, r.edx, r.ebx) = (v, WVALS[(i + 11) % 16], v.rotate_left(9));
                    prep(ctx);
                });
                assert!(limit < 9 || left == DONE);
            }
        }
    }
}

/// Functions that use the same registers, each for itself, copy none of them anywhere.
#[test]
fn vector_words_nobody_reads() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        let mut again = a.create_label();
        a.xorps(xmm1, xmm1)?;
        a.mov(ecx, 3)?;
        a.set_label(&mut again)?;
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.addps(xmm0, xmm0)?;
        a.movups(xmmword_ptr(edi), xmm0)?;
        a.call(at(1) as u64)?;
        a.movups(xmm0, xmmword_ptr(esi + 16))?;
        a.movups(xmmword_ptr(edi + 32), xmm0)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let callee = b(|a| {
        a.movups(xmm0, xmmword_ptr(esi))?;
        a.movups(xmmword_ptr(edi + 16), xmm0)?;
        a.ret()
    });
    let Some(l) = link_words("body_vector_nobody", vec![caller, callee], &[], false) else {
        return;
    };
    for text in &l.text {
        assert!(!text.contains("_vec") && !text.contains("%vin"), "{text}");
    }
}

/// Entered at the return address of a call the trampoline made, with registers the function
/// changed before it in the state, and read and changed in parts after it.
#[test]
fn vector_parts_in_the_middle() {
    use crate::tests_tcexec_simd::{vec_next, vec_ops};
    let _serial = crate::tests_exec::serial();
    for i in 0..8u64 {
        let funs = vec![
            b(move |a| {
                let mut s = 0x9e6c_63d0_676a_9a99 ^ i << 32;
                a.movups(xmm1, xmmword_ptr(esi))?;
                a.call(at(1) as u64)?;
                vec_ops(a, &mut s, 3)?;
                a.movups(xmmword_ptr(edi + 0x60), xmm1)?;
                a.movups(xmmword_ptr(edi + 0x70), xmm2)?;
                a.ret()
            }),
            b(move |a| {
                let mut s = 0x6a09_e667_f3bc_c908 ^ i << 32;
                let n = 1 + vec_next(&mut s) % 3;
                vec_ops(a, &mut s, n)?;
                a.ret()
            }),
        ];
        let Some(mut l) = link("body_vector_middle", funs, vec![]) else {
            return;
        };
        // movups and call are 3 + 5 bytes.
        let next = CODE + 8;
        for v in WVALS {
            check_linked_call(&mut l.ctx, &l.m, next, DONE, |ctx| {
                ctx.cpu.regs.eax = v;
                for (k, x) in ctx.cpu64.xmm.iter_mut().enumerate() {
                    *x = (v as u128).rotate_left(16 * k as u32) ^ 0x3c3c_5a5a_0f0f_9696 << k;
                }
            });
        }
    }
}

/// Entered at a block in its middle: the return address of a call the trampoline made.
#[test]
fn entries_in_the_middle() {
    let _serial = crate::tests_exec::serial();
    let funs = vec![
        b(|a| {
            a.push(ebx)?;
            a.add(ebx, edx)?;
            a.call(at(1) as u64)?;
            a.sub(eax, ebx)?;
            a.pop(ebx)?;
            a.ret()
        }),
        b(|a| {
            a.xor(eax, ebx)?;
            a.ret()
        }),
    ];
    let Some(mut l) = link("body_middle", funs, vec![]) else {
        return;
    };
    // push, add and call are 1 + 2 + 5 bytes.
    let next = CODE + 8;
    for (i, v) in WVALS.into_iter().enumerate() {
        check_linked_call(&mut l.ctx, &l.m, next, DONE, |ctx| {
            ctx.cpu.regs.eax = v;
            ctx.cpu.regs.ebx = WVALS[(i + 3) % 16];
            // What the call left: the pushed EBX above the return address.
            let stack = ctx.cpu.regs.esp;
            ctx.memory.write::<u32>(stack.wrapping_sub(4), v ^ 0x77);
            ctx.cpu.regs.esp = stack.wrapping_sub(4);
        });
    }
}

/// Neither a pointer nor a partial write may discard the incoming argument registers.
#[test]
fn pointer_register_arguments() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        a.mov(ebx, at(1))?;
        a.call(ebx)?;
        a.mov(al, 1)?;
        a.add(eax, edx)?;
        a.ret()
    });
    let callee = b(|a| {
        a.add(edx, eax)?;
        a.xor(ah, dl)?;
        a.ret()
    });
    if let Some(mut l) = link("body_pointer", vec![caller], vec![callee]) {
        l.run(DONE, none);
    }
}

/// A call in a loop, including the callee's own call and a live loop counter.
#[test]
fn loop_caller() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        let mut again = a.create_label();
        a.mov(ebx, 5)?;
        a.set_label(&mut again)?;
        a.call(at(1) as u64)?;
        a.sub(ebx, 1)?;
        a.jnz(again)?;
        a.ret()
    });
    let middle = b(|a| {
        a.call(at(2) as u64)?;
        a.add(eax, edx)?;
        a.ret()
    });
    let leaf = b(|a| {
        a.add(edx, ecx)?;
        a.ret()
    });
    if let Some(mut l) = link_with(
        "body_loop",
        vec![caller, middle, leaf],
        vec![],
        &HashMap::new(),
        Default::default(),
        Some(&[CODE]),
    ) {
        assert!(!l.text[2].contains("ptr %st, i64 52\n"), "unused flags");
        l.run(DONE, none);
    }
}

/// Model a second return to setjmp from a different call. The continuation
/// still has its argument on the stack. Check both ways of identifying the activation.
#[test]
fn resume_owner() {
    let _serial = crate::tests_exec::serial();
    let next = CODE + 8;
    for by_bp in [true, false] {
        let caller = b(|a| {
            let mut done = a.create_label();
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.call(at(1) as u64)?;
            a.test(eax, eax)?;
            a.jnz(done)?;
            a.call(at(2) as u64)?;
            a.set_label(&mut done)?;
            a.pop(ebp)?;
            a.ret()
        });
        let save = b(|a| {
            a.xor(eax, eax)?;
            a.ret()
        });
        let restore = b(move |a| {
            a.mov(eax, 1)?;
            a.add(esp, 4)?;
            a.jmp(next as u64)
        });
        let mut facts = llvm::BodyFacts::default();
        let offset = -4;
        facts.owners.insert(CODE, [(next, (by_bp, offset))].into());
        if let Some(mut l) = link_with(
            "body_owner",
            vec![caller, save, restore],
            vec![],
            &HashMap::new(),
            facts,
            None,
        ) {
            l.run(DONE, none);
        }
    }
}

/// The CPU slots still have the result if the caller has no static x87 plan.
#[test]
fn x87_double_result() {
    let _serial = crate::tests_exec::serial();
    for mapped in [false, true] {
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.fstp(qword_ptr(esi + 16))?;
            a.ret()
        });
        let leaf = b(|a| {
            a.fld(qword_ptr(esi))?;
            a.fadd_2(st0, st0)?;
            a.ret()
        });
        let mut facts = llvm::BodyFacts::default();
        facts.fp.insert(at(1));
        let mut depths = HashMap::from([(at(1), [(at(1), 0)].into())]);
        if mapped {
            depths.insert(CODE, [(CODE, 0), (CODE + 5, 1)].into());
        }
        if let Some(mut l) = link_with(
            "body_double",
            vec![caller, leaf],
            vec![],
            &depths,
            facts,
            None,
        ) {
            let fp_idx = if cfg!(target_arch = "aarch64") {
                "fp, 8"
            } else {
                "fp, 11"
            };
            assert!(l.text[1].contains(fp_idx));
            l.run(DONE, |ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.memory.write::<f64>(ctx.cpu.regs.esi, -3.25);
            });
        }
    }
}

/// The plan of a leaf that reads its caller's ST(0) is given up while the caller's module is
/// written: the other calls' declarations stay.
#[test]
fn x87_leaf_without_its_plan() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        a.fld(qword_ptr(esi))?;
        a.call(at(1) as u64)?;
        a.call(at(2) as u64)?;
        a.call(at(2) as u64)?;
        a.fstp(qword_ptr(esi + 16))?;
        a.ret()
    });
    let other = b(|a| {
        a.inc(eax)?;
        a.call(at(3) as u64)?;
        a.ret()
    });
    let leaf = b(|a| {
        a.fld(st0)?;
        a.fmulp(st1, st0)?;
        a.ret()
    });
    let last = b(|a| {
        a.dec(edx)?;
        a.ret()
    });
    let depths = HashMap::from([(at(2), [(at(2), 0)].into())]);
    let funs = vec![caller, other, leaf, last];
    if let Some(mut l) = link_with(
        "body_leaf_plan",
        funs,
        vec![],
        &depths,
        llvm::BodyFacts::default(),
        None,
    ) {
        assert!(
            l.text[0].contains(&format!("@tr_{:x}(", at(2))),
            "{}",
            l.text[0]
        );
        assert!(!l.text[0].contains("@tl_"), "{}", l.text[0]);
        l.run(DONE, |ctx| ctx.memory.write::<f64>(ctx.cpu.regs.esi, -1.5));
    }
}

#[test]
fn wasm_chunk_tail_call() {
    use crate::{
        calls::WASM32,
        front,
        tests_tcexec_fns::{assemble, blocks_of, lower_leaf},
    };
    let code = b(|a| a.jmp(at(1) as u64));
    let bytes = assemble(&code, CODE, "chunk");
    let blocks = blocks_of(&bytes, CODE, &[]);
    let refs: Vec<_> = blocks.iter().map(|(pc, b)| (*pc, b.as_slice())).collect();
    let form = front::tcfn::form(CODE, &refs)
        .unwrap()
        .with_siblings([at(1)].into());
    let first = front::tcfn::lower(&form).0;
    let mut other = lower_leaf(
        at(1),
        b(|a| {
            a.add(eax, edx)?;
            a.ret()
        }),
    );
    other.split = true;
    let by_pc = [(CODE, &first), (at(1), &other)].into();
    let resolve = |pc: u32| Some(format!("tcc_{pc:x}"));
    let ll = llvm::module_tc_body(&first, &by_pc, &resolve, &Default::default(), &WASM32);
    let other = llvm::module_tc_body(&other, &by_pc, &resolve, &Default::default(), &WASM32);
    let caller = lower_leaf(
        at(2),
        b(|a| {
            a.call(CODE as u64)?;
            a.inc(eax)?;
            a.ret()
        }),
    );
    let call = llvm::module_tc_body(&caller, &by_pc, &resolve, &Default::default(), &WASM32);
    assert!(call.contains("call { i32") && call.contains("@tr_1000("));
    crate::tests_tcgeneric::check_loaded("body_chunk", &[&ll, &other, &call]);
    assert!(!ll.contains("@tm_"));
    assert!(ll.contains("musttail call") && ll.contains(&format!("@tr_{:x}", at(1))));
    if let Some(code) = crate::tests_calls::asm(&WASM32, &ll) {
        assert!(
            code.iter()
                .any(|line| line.starts_with(&format!("return_call tr_{:x}", at(1)))),
            "{code:?}"
        );
    }
}

/// Build strict `BodyFacts` (with `fill_regs`) for a set of regions whose entry point is `at(0)`.
pub(crate) fn facts_with_regs(regions: &[Region]) -> llvm::BodyFacts {
    use crate::facts;
    let refs: Vec<&Region> = regions.iter().collect();
    let opt = facts::Options {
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
    let mut bodies = llvm::BodyFacts::default();
    bodies.normal_ret = Some(llvm::prove_normal_returns(regions.iter()));
    bodies.fill_regs(&analyzed, &callers, facts::SAVED | 0b101);
    bodies
}

/// Dead scratch inputs/outputs across direct calls are replaced with `undef` so LLVM deletes
/// dead scratch recomputation (like `tick/50` in `Walker::think` or dead `EDX` in `glob`/`Queens`),
/// while preserving exact results against the interpreter.
#[test]
fn body_dead_regs_eliminated_and_verified() {
    let _serial = crate::tests_exec::serial();
    // at(0): compute dead EDX before calling at(1), call at(1), kill EDX & ECX after call, return EAX.
    let caller = b(|a| {
        a.imul_3(edx, ecx, 17)?;
        a.add(edx, 3)?;
        a.call(at(1) as u64)?;
        a.mov(dword_ptr(edi), eax)?;
        a.xor(edx, edx)?;
        a.mov(ecx, 7)?;
        a.ret()
    });
    // at(1): reads ECX -> EAX, computes dead EDX (magic multiply) & dead ECX before returning.
    let callee = b(|a| {
        a.lea(eax, ecx + 5)?;
        a.imul_3(edx, eax, 0x51eb_851f_u32 as i32)?;
        a.mov(ecx, eax)?;
        a.xor(ecx, 0x1234)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = vec![
        install_leaf(&mut ctx, at(0), caller),
        install_leaf(&mut ctx, at(1), callee),
    ];
    let bodies = facts_with_regs(&regions);
    // at(1)'s EDX (bit 2) and ECX (bit 1) are dead on return; at(0)'s EDX is dead entering at(1).
    assert_eq!(
        bodies.ret_regs.get(&at(1)).copied().unwrap_or(0xff) & 0b110,
        0
    );
    let call_at = regions[0]
        .blocks
        .iter()
        .find_map(|b| match b.ops.last() {
            Some(crate::ir::Op::Call(c)) => Some(c.exit.at),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        bodies
            .call_regs
            .get(&(at(0), call_at))
            .copied()
            .unwrap_or(0xff)
            & (1 << 2),
        0
    );
    let Some(mut l) = link_regions(
        "body_dead_regs",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.bodies = bodies;
            plan.return_flags([at(0)].into_iter().collect());
            plan.read_flags(BTreeSet::new());
        },
    ) else {
        return;
    };
    if let Some(opt_callee) = crate::tests_tcexec_rep::optimized(&l.text[1], "body_dead_callee") {
        assert!(
            !opt_callee.contains("1374389535") && !opt_callee.contains("4660"),
            "dead scratch recomputation survived in callee:\n{opt_callee}"
        );
    }
    if let Some(opt_caller) = crate::tests_tcexec_rep::optimized(&l.text[0], "body_dead_caller") {
        assert!(
            !opt_caller.contains("mul i32") && !opt_caller.contains(", 17"),
            "dead pre-call EDX computation survived in caller:\n{opt_caller}"
        );
    }
    l.run(DONE, |_| {});
}

/// Near-miss soundness tests for register liveness:
/// 1. Partial-register preservation (`al`/`ah`/`ax`): when a callee only writes `al` (`pass_bits`
///    keeps bits 8..31) and the caller reads full `eax`, `eax` MUST stay live entering the callee.
///    When the caller reads only `al`, `eax` may be `undef` entering the callee and `al` is exact.
/// 2. Partial-register reader (`ah`): callee reading `ah` keeps `eax` live.
/// 3. Self-zeroing (`xor edx, edx`) with an `undef` input produces defined 0 even after inlining.
/// 4. Side-exit (`div`) keeps registers in `live_side` live entering the callee.
#[test]
fn body_partial_reg_and_side_exit_near_misses() {
    let _serial = crate::tests_exec::serial();
    // at(0): orchestrates all near-miss calls and writes observable results to [edi+...].
    let caller = b(|a| {
        // Case 1a: upper 24 bits of EAX must survive `mov al, cl; ret` when caller reads full EAX.
        a.mov(eax, 0x1234_5600)?;
        a.call(at(1) as u64)?;
        a.mov(dword_ptr(edi), eax)?;
        // Case 1b: caller reads only AL after `mov al, 0x5a; ret` -> upper bits of EAX are dead.
        a.mov(eax, 0xdead_be00_u32)?;
        a.call(at(2) as u64)?;
        a.movzx(eax, al)?;
        a.mov(dword_ptr(edi + 4), eax)?;
        // Case 2: callee reads AH -> EAX must stay live entering at(3).
        a.mov(eax, 0x0000_ab00)?;
        a.call(at(3) as u64)?;
        a.mov(dword_ptr(edi + 8), eax)?;
        // Case 3: callee does `xor edx, edx; mov eax, edx; ret` -> EDX dead in, EAX must be 0.
        a.mov(edx, 0x7777_7777)?;
        a.call(at(4) as u64)?;
        a.mov(dword_ptr(edi + 12), eax)?;
        // Case 4: callee executes `div esi` (side exit observes EBX/ECX) before writing EDX.
        a.mov(eax, 42)?;
        a.xor(edx, edx)?;
        a.mov(esi, 7)?;
        a.call(at(5) as u64)?;
        a.mov(dword_ptr(edi + 16), eax)?;
        a.test(eax, eax)?;
        a.ret()
    });
    let write_al_only = b(|a| {
        a.mov(al, cl)?;
        a.ret()
    });
    let write_al_const = b(|a| {
        a.mov(al, 0x5a)?;
        a.ret()
    });
    let read_ah = b(|a| {
        a.movzx(eax, ah)?;
        a.ret()
    });
    let self_zero = b(|a| {
        a.xor(edx, edx)?;
        a.mov(eax, edx)?;
        a.ret()
    });
    let with_div_side = b(|a| {
        a.div(esi)?;
        a.mov(edx, 99)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = vec![
        install_leaf(&mut ctx, at(0), caller),
        install_leaf(&mut ctx, at(1), write_al_only),
        install_leaf(&mut ctx, at(2), write_al_const),
        install_leaf(&mut ctx, at(3), read_ah),
        install_leaf(&mut ctx, at(4), self_zero),
        install_leaf(&mut ctx, at(5), with_div_side),
    ];
    let bodies = facts_with_regs(&regions);
    let call_sites: Vec<(u32, u32)> = regions[0]
        .blocks
        .iter()
        .filter_map(|b| match b.ops.last() {
            Some(crate::ir::Op::Call(c)) => match b.ops[c.exit.pc as usize] {
                crate::ir::Op::Const(t) => Some((t, c.exit.at)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let mask_of = |target: u32| {
        let site_at = call_sites.iter().find(|&&(t, _)| t == target).unwrap().1;
        bodies
            .call_regs
            .get(&(at(0), site_at))
            .copied()
            .unwrap_or(crate::facts::ALL)
    };
    // Case 1a: EAX MUST stay live (upper 24 bits pass through write_al_only into full EAX read).
    assert_ne!(
        mask_of(at(1)) & 1,
        0,
        "partial-reg pass_bits must keep EAX live"
    );
    // Case 1b: EAX IS dead entering write_al_const because caller only reads AL.
    assert_eq!(
        mask_of(at(2)) & 1,
        0,
        "AL-only consumer allows EAX dead entering write_al_const"
    );
    // Case 2: EAX MUST stay live because callee reads AH.
    assert_ne!(mask_of(at(3)) & 1, 0, "AH reader must keep EAX live");
    // Case 3: EDX IS dead entering self_zero.
    assert_eq!(
        mask_of(at(4)) & (1 << 2),
        0,
        "xor edx,edx callee has EDX dead in"
    );
    // Case 4: div side exit keeps EBX/ECX/EDI/EBP live entering at(5).
    assert_eq!(
        mask_of(at(5)) & crate::facts::ALL,
        crate::facts::ALL,
        "div side exit must keep all live_side registers live"
    );
    let Some(mut l) = link_regions(
        "body_partial_and_side",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.bodies = bodies;
            plan.return_flags([at(0)].into_iter().collect());
            plan.read_flags(BTreeSet::new());
        },
    ) else {
        return;
    };
    l.run(DONE, |_| {});
}

/// A loop header with BOTH a widened `phi i64` pointer (`%bN_p4z` -> `trunc` to `%bN_p4`) and
/// `LateFlags` shared replay referencing that pointer (`add esi, 4; cmp esi, end; jb loop`):
/// the `trunc` must precede `LateFlags`'s replayed instructions so LLVM IR dominance holds.
#[test]
fn late_flags_after_widened_phi_trunc() {
    let _serial = crate::tests_exec::serial();
    let make = || {
        let caller = b(|a| {
            let mut loop_head = a.create_label();
            a.mov(esi, DATA)?;
            a.mov(edx, 0)?;
            a.set_label(&mut loop_head)?;
            a.mov(eax, dword_ptr(esi))?;
            a.push(eax)?;
            a.call(at(1) as u64)?;
            a.add(esp, 4)?;
            a.add(edx, eax)?;
            a.add(esi, 4)?;
            a.cmp(esi, DATA + 16)?;
            a.jb(loop_head)?;
            a.mov(eax, edx)?;
            a.ret()
        });
        // Leaf that reads CF so the caller passes `%b1_p8` on the hot path
        // (`cold_flags.is_empty()`), triggering `LateFlags::emit_shared` after `trunc`.
        let callee = b(|a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.adc(eax, 1)?;
            a.ret()
        });
        (caller, callee)
    };
    let (caller, callee) = make();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = [
        install_leaf(&mut ctx, at(0), caller),
        install_leaf(&mut ctx, at(1), callee),
    ];
    let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let plan = llvm::Indirect::new(&regions, &[], |_| true);
    let (ll, _) = llvm::module_tc_linked(
        &regions[0],
        &by_pc,
        &|pc| Some(format!("tcc_{pc:x}")),
        &plan,
    );
    let trunc_at = ll
        .find("%b1_p4 = trunc i64 %b1_p4z to i32")
        .unwrap_or_else(|| panic!("expected widened-phi trunc in b1:\n{ll}"));
    let late_at = ll
        .find("%b1_late")
        .unwrap_or_else(|| panic!("expected LateFlags shared replay in b1:\n{ll}"));
    assert!(
        trunc_at < late_at,
        "trunc must precede LateFlags shared replay:\n{ll}"
    );
    let Some(_) = crate::tests_tcexec_rep::optimized(&ll, "late_flags_after_widened_phi_trunc")
    else {
        return;
    };
    let (caller, callee) = make();
    let Some(mut l) = link(
        "late_flags_after_widened_phi_trunc",
        vec![caller, callee],
        vec![],
    ) else {
        return;
    };
    l.run(DONE, |ctx| {
        for i in 0..4u32 {
            ctx.memory.write::<u32>(DATA + i * 4, (i + 1) * 10);
        }
    });
}

/// Every instruction line inside `@tr_via` and `@tr_via_iat` is indented by two spaces so text
/// passes (`web/ir_loops.py`) do not mistake an instruction for a basic-block label.
#[test]
fn shared_via_lines_are_indented() {
    for (name, ir) in [
        ("shared_via", llvm::tcir_via_only(&X86_64, "")),
        (
            "shared_via_iat",
            llvm::tcir_via_iat_only(&X86_64, "tcir_iat_table", ""),
        ),
    ] {
        let mut in_body = false;
        for line in ir.lines() {
            if line.starts_with("define ") {
                in_body = true;
                continue;
            }
            if line == "}" {
                in_body = false;
                continue;
            }
            if !in_body || line.is_empty() {
                continue;
            }
            if !line.ends_with(':') {
                assert!(
                    line.starts_with("  "),
                    "{name}: unindented instruction line: {line:?}\n{ir}"
                );
            }
        }
    }
}

/// Regression test for issue 3457 (H501, UT99 `MSVCRT.dll!__mtold12`): a constant held in a
/// callee-saved register (`ebx = 0x8000`) across a direct call and tested (`test ebx, eax`) at
/// the bottom of a loop must stay live across the call rather than becoming `undef`.
#[test]
fn body_const_param_across_call_ut99_loop() {
    let _serial = crate::tests_exec::serial();
    // at(0): exact UT99 MSVCRT.dll!__mtold12 shape (`push ebx; mov ebx, 0x8000; loop: call at(1);
    // test ebx, eax; jnz done; dec ecx; jnz loop; done: mov eax, ecx; pop ebx; ret`).
    // Because `pop ebx` kills `ebx` before `ret`, `ebx` is NOT live via `PASS` after the call —
    // only `test ebx, eax` keeps it live.
    let caller = b(|a| {
        let mut loop_top = a.create_label();
        let mut done = a.create_label();
        a.push(ebx)?;
        a.mov(ebx, 0x8000u32)?;
        a.mov(ecx, 16u32)?;
        a.set_label(&mut loop_top)?;
        a.call(at(1) as u64)?;
        a.test(ebx, eax)?;
        a.jnz(done)?;
        a.dec(ecx)?;
        a.jnz(loop_top)?;
        a.set_label(&mut done)?;
        a.mov(eax, ecx)?;
        a.pop(ebx)?;
        a.ret()
    });
    // at(1): shifts eax left by 1, preserving ebx and ecx (like `__shl_12`).
    let callee = b(|a| {
        a.shl(eax, 1)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = vec![
        install_leaf(&mut ctx, at(0), caller),
        install_leaf(&mut ctx, at(1), callee),
    ];
    let bodies = facts_with_regs(&regions);
    let call_at = regions[0]
        .blocks
        .iter()
        .find_map(|b| match b.ops.last() {
            Some(crate::ir::Op::Call(c)) => Some(c.exit.at),
            _ => None,
        })
        .unwrap();
    assert_ne!(
        bodies
            .call_regs
            .get(&(at(0), call_at))
            .copied()
            .unwrap_or(0xff)
            & (1 << 3),
        0,
        "EBX must remain live across the call (call_regs={:?})",
        bodies.call_regs
    );
    assert_ne!(
        bodies
            .cont_regs
            .get(&(at(0), call_at))
            .copied()
            .unwrap_or(0xff)
            & (1 << 3),
        0,
        "EBX must remain live at the continuation (cont_regs={:?})",
        bodies.cont_regs
    );
    let mut l = link_regions(
        "body_ut99_loop",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.bodies = bodies;
            plan.return_flags([at(0)].into_iter().collect());
            plan.read_flags(BTreeSet::new());
        },
    )
    .expect("LLVM tools required for body_const_param_across_call_ut99_loop");
    for start in [0x1000u32, 0x0100, 0x4000, 0x0001, 0x0000] {
        l.run(DONE, |ctx| {
            ctx.cpu.regs.eax = start;
        });
    }
}

/// Regression test for issue 3457 (H501): dataflow constants in `add`, `and 0`, `or -1`, and
/// both-sides-zero `and` across a call must execute identically to the interpreter.
#[test]
fn body_dataflow_const_bin_and_zeros_survive_call() {
    let _serial = crate::tests_exec::serial();
    let cases: Vec<(&str, Asm)> = vec![
        (
            "add_two_const_params",
            b(|a| {
                a.push(ebx)?;
                a.push(esi)?;
                a.mov(ebx, 13u32)?;
                a.mov(esi, 29u32)?;
                a.call(at(1) as u64)?;
                a.lea(ebx, ebx + esi)?;
                a.add(eax, ebx)?;
                a.pop(esi)?;
                a.pop(ebx)?;
                a.ret()
            }),
        ),
        (
            "and_zero_param",
            b(|a| {
                a.push(ebx)?;
                a.xor(ebx, ebx)?;
                a.call(at(1) as u64)?;
                a.and(eax, ebx)?;
                a.pop(ebx)?;
                a.ret()
            }),
        ),
        (
            "or_neg1_param",
            b(|a| {
                a.push(ebx)?;
                a.mov(ebx, !0u32)?;
                a.call(at(1) as u64)?;
                a.or(eax, ebx)?;
                a.pop(ebx)?;
                a.ret()
            }),
        ),
        (
            "both_sides_zero_params",
            b(|a| {
                a.push(ebx)?;
                a.push(esi)?;
                a.xor(ebx, ebx)?;
                a.xor(esi, esi)?;
                a.call(at(1) as u64)?;
                a.or(ebx, 0)?;
                a.or(esi, 0)?;
                a.and(ebx, esi)?;
                a.mov(eax, ebx)?;
                a.pop(esi)?;
                a.pop(ebx)?;
                a.ret()
            }),
        ),
    ];
    for (name, caller) in cases {
        // Helper callee preserves all callee-saved registers and mixes EAX.
        let callee = b(|a| {
            a.add(eax, 3)?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), caller),
            install_leaf(&mut ctx, at(1), callee),
        ];
        let bodies = facts_with_regs(&regions);
        let mut l = link_regions(
            &format!("body_h501_{name}"),
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.bodies = bodies;
                plan.return_flags([at(0)].into_iter().collect());
                plan.read_flags(BTreeSet::new());
            },
        )
        .expect("LLVM tools required for body_dataflow_const_bin_and_zeros_survive_call");
        for start in [0u32, 0x1234_5678, 0xffff_fffe] {
            l.run(DONE, |ctx| {
                ctx.cpu.regs.eax = start;
            });
        }
    }
}

/// Red Alert's timer check (50bc6c, issue 3457): the address of the timer's start is a constant in
/// ecx across the call that reads the clock, which leaves ecx alone, and is then the base of a
/// load. Lost there, the start came from address 1 and the time was always up. `one_way`: only the
/// call leads to the load; `two_ways`: the clock may be missing, as in the game.
#[test]
fn body_dataflow_const_is_a_load_s_address_after_a_call() {
    const TIMER: u32 = DATA + 0x40;
    const CLOCK: u32 = DATA + 0x80;
    const CLOCK_AT: u32 = DATA + 0x20;
    let _serial = crate::tests_exec::serial();
    let one_way = b(|a| {
        a.mov(ecx, TIMER)?;
        a.mov(eax, dword_ptr(CLOCK_AT))?;
        a.call(at(1) as u64)?;
        a.sub(eax, dword_ptr(ecx + 1))?;
        a.xor(ecx, ecx)?;
        a.ret()
    });
    let two_ways = b(|a| {
        let mut call = a.create_label();
        let mut read = a.create_label();
        a.mov(edx, dword_ptr(CLOCK_AT))?;
        a.mov(ecx, TIMER)?;
        a.test(edx, edx)?;
        a.jne(call)?;
        a.xor(eax, eax)?;
        a.jmp(read)?;
        a.set_label(&mut call)?;
        a.mov(eax, edx)?;
        a.call(at(1) as u64)?;
        a.set_label(&mut read)?;
        a.sub(eax, dword_ptr(ecx + 1))?;
        a.xor(ecx, ecx)?;
        a.ret()
    });
    for (name, caller) in [("one_way", one_way), ("two_ways", two_ways)] {
        // 5a2d70, instruction by instruction.
        let clock = b(|a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.sub(esp, 4)?;
            a.mov(dword_ptr(ebp - 4), eax)?;
            a.mov(eax, dword_ptr(ebp - 4))?;
            a.mov(eax, dword_ptr(eax + 0xc))?;
            a.mov(esp, ebp)?;
            a.pop(ebp)?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), caller),
            install_leaf(&mut ctx, at(1), clock),
        ];
        let bodies = facts_with_regs(&regions);
        let site = (at(0), {
            let call = regions[0].blocks.iter().find_map(|b| match b.ops.last() {
                Some(crate::ir::Op::Call(c)) => Some(c.exit.at),
                _ => None,
            });
            call.unwrap()
        });
        // Every register is live at a site without a mask.
        let live = |masks: &std::collections::BTreeMap<(u32, u32), u8>| {
            masks.get(&site).copied().unwrap_or(0xff)
        };
        let (to_call, after) = (live(&bodies.call_regs), live(&bodies.cont_regs));
        let mut l = link_regions(
            &format!("body_const_address_{name}"),
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.bodies = bodies;
                plan.return_flags([at(0)].into_iter().collect());
                plan.read_flags(BTreeSet::new());
            },
        )
        .expect("LLVM tools required for body_dataflow_const_is_a_load_s_address_after_a_call");
        // Without a clock `one_way` reads the word at 0xc, and `two_ways` doesn't call.
        for clock in [CLOCK, 0] {
            l.run(DONE, |ctx| {
                for (at, v) in [
                    (CLOCK_AT, clock),
                    (CLOCK + 0xc, 0x0012_3456),
                    (TIMER + 1, 0x0012_3450),
                    (1, 0x7654_3210),
                ] {
                    ctx.memory.bytes[at as usize..][..4].copy_from_slice(&v.to_le_bytes());
                }
            });
        }
        // The wrong value needs LLVM to choose one for the lost register, so ask the facts too.
        let ecx_bit = 1 << 1;
        assert_ne!(to_call & ecx_bit, 0, "{name}: ecx isn't handed to the call");
        assert_ne!(after & ecx_bit, 0, "{name}: ecx isn't kept after the call");
    }
}

/// Install a function at `pc` with a jump-table target list at its first instruction (`jmp [mem]`),
/// and write the jump table's 32-bit target words into guest memory at `table_addr`.
fn install_jump_table(
    ctx: &mut Context,
    pc: u32,
    body: Asm,
    table_addr: u32,
    arms: &[u32],
) -> (Region, u32) {
    let mut a = CodeAssembler::new(32).unwrap();
    body(&mut a).unwrap();
    let code = a.assemble(pc as u64).unwrap();
    assert!(code.len() <= SPAN as usize);
    ctx.memory.bytes[pc as usize..][..code.len()].copy_from_slice(&code);
    for (k, &target) in arms.iter().enumerate() {
        let off = table_addr as usize + k * 4;
        ctx.memory.bytes[off..off + 4].copy_from_slice(&target.to_le_bytes());
    }
    let mut dec = iced_x86::Decoder::with_ip(32, &code, pc as u64, 0);
    let insns: Vec<iced_x86::Instruction> = dec.iter().collect();
    let jmp_at = insns.last().unwrap().ip32();
    let f = crate::front::tcfn::form(pc, &[(pc, &insns)])
        .unwrap()
        .with_jumps(HashMap::from([(jmp_at, arms.to_vec())]));
    let r = crate::front::tcfn::lower(&f).0;
    crate::ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    (r, jmp_at)
}

/// Regression test for issue 3461 (H505): a jump table sharing one `at` across a narrow arm
/// (reading only ECX) and a full arm (reading all 7 non-ESP registers) must widen `call_regs`
/// to ALL in BOTH orders, and execute identically to the interpreter.
#[test]
fn body_h505_jump_table_mixed_arms() {
    let _serial = crate::tests_exec::serial();
    const TABLE: u32 = DATA + 0x200;
    for (label, arms) in [
        ("narrow_then_full", [at(2), at(3)]),
        ("full_then_narrow", [at(3), at(2)]),
    ] {
        // at(0) calls at(1) and only uses returned EAX, so own_out(at(1)) = EAX.
        let caller = b(|a| {
            a.push(ebx)?;
            a.push(esi)?;
            a.push(edi)?;
            a.push(ebp)?;
            a.call(at(1) as u64)?;
            a.pop(ebp)?;
            a.pop(edi)?;
            a.pop(esi)?;
            a.pop(ebx)?;
            a.ret()
        });
        // at(1) computes EDX..EBP locally before the jump table: with H505 unfixed,
        // `jump()` passes `undef` for them on the full arm and LLVM drops these loads.
        let disp = b(|a| {
            a.mov(edx, 0x1111_0001u32)?;
            a.mov(ebx, 0x2222_0002u32)?;
            a.mov(esi, 0x3333_0003u32)?;
            a.mov(edi, 0x4444_0004u32)?;
            a.mov(ebp, 0x5555_0005u32)?;
            a.jmp(dword_ptr(eax * 4 + TABLE as i32))
        });
        let narrow = b(|a| {
            a.mov(eax, ecx)?;
            a.ret()
        });
        let full = b(|a| {
            a.add(eax, ecx)?;
            a.add(eax, edx)?;
            a.add(eax, ebx)?;
            a.add(eax, esi)?;
            a.add(eax, edi)?;
            a.add(eax, ebp)?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let r0 = install_leaf(&mut ctx, at(0), caller);
        let (r1, jmp_at) = install_jump_table(&mut ctx, at(1), disp, TABLE, &arms);
        let r2 = install_leaf(&mut ctx, at(2), narrow);
        let r3 = install_leaf(&mut ctx, at(3), full);
        let regions = vec![r0, r1, r2, r3];
        let bodies = facts_with_regs(&regions);
        let got_mask = bodies.call_regs.get(&(at(1), jmp_at)).copied();
        let mut l = link_regions(
            &format!("body_h505_jt_{label}"),
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.bodies = bodies;
            },
        )
        .expect("LLVM tools required for body_h505_jump_table_mixed_arms");
        for idx in [0u32, 1u32] {
            l.run(DONE, |ctx| {
                ctx.cpu.regs.eax = idx;
            });
        }
        assert_eq!(
            got_mask, None,
            "{label}: mixed narrow+ALL jump table must widen call_regs to ALL"
        );
    }
}

/// Regression test for issue 3461 (H505): a `jcc` with two tail jumps sharing one `at` (taken
/// `EXIT_JUMP` and fallthrough `EXIT_NEXT`) must widen `call_regs` to ALL in BOTH orders.
#[test]
fn body_h505_jcc_two_tail_jumps() {
    let _serial = crate::tests_exec::serial();
    for (label, narrow_taken) in [("narrow_taken", true), ("full_taken", false)] {
        let narrow = b(|a| {
            a.mov(eax, ecx)?;
            a.ret()
        });
        let full = b(|a| {
            a.add(eax, ecx)?;
            a.add(eax, edx)?;
            a.add(eax, ebx)?;
            a.add(eax, esi)?;
            a.add(eax, edi)?;
            a.add(eax, ebp)?;
            a.ret()
        });
        let caller = b(|a| {
            a.push(ebx)?;
            a.push(esi)?;
            a.push(edi)?;
            a.push(ebp)?;
            a.call(at(1) as u64)?;
            a.pop(ebp)?;
            a.pop(edi)?;
            a.pop(esi)?;
            a.pop(ebx)?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let r0 = install_leaf(&mut ctx, at(0), caller);
        let disp_body = b(|a| {
            a.mov(edx, 0x1010_0001u32)?;
            a.mov(ebx, 0x2020_0002u32)?;
            a.mov(esi, 0x3030_0003u32)?;
            a.mov(edi, 0x4040_0004u32)?;
            a.mov(ebp, 0x5050_0005u32)?;
            a.test(eax, eax)?;
            a.jnz(at(3) as u64)
        });
        let mut ca = CodeAssembler::new(32).unwrap();
        disp_body(&mut ca).unwrap();
        let disp_code = ca.assemble(at(1) as u64).unwrap();
        ctx.memory.bytes[at(1) as usize..][..disp_code.len()].copy_from_slice(&disp_code);
        let mut dec = iced_x86::Decoder::with_ip(32, &disp_code, at(1) as u64, 0);
        let insns: Vec<iced_x86::Instruction> = dec.iter().collect();
        let jnz_at = insns.last().unwrap().ip32();
        let fall_pc = at(1) + disp_code.len() as u32;
        let f1 = crate::front::tcfn::form(at(1), &[(at(1), &insns)]).unwrap();
        let r1 = crate::front::tcfn::lower(&f1).0;
        crate::ir::verify(&r1).unwrap();
        llvm::tc_check(&r1).unwrap();
        let (taken_body, fall_body) = if narrow_taken {
            (narrow, full)
        } else {
            (full, narrow)
        };
        let r_fall = install_leaf(&mut ctx, fall_pc, fall_body);
        let r3 = install_leaf(&mut ctx, at(3), taken_body);
        let regions = vec![r0, r1, r3, r_fall];
        let bodies = facts_with_regs(&regions);
        let got_mask = bodies.call_regs.get(&(at(1), jnz_at)).copied();
        let mut l = link_regions(
            &format!("body_h505_jcc_{label}"),
            ctx,
            &regions,
            &BTreeSet::new(),
            |pc| pc,
            |plan| {
                plan.bodies = bodies;
            },
        )
        .expect("LLVM tools required for body_h505_jcc_two_tail_jumps");
        for flag in [0u32, 1u32] {
            l.run(DONE, |ctx| {
                ctx.cpu.regs.eax = flag;
            });
        }
        assert_eq!(
            got_mask, None,
            "{label}: jcc tail jumps sharing at={jnz_at:#x} must widen call_regs to ALL"
        );
    }
}

/// Regression test for issue 3461 (H505): a jump table combining a narrow lowered arm and an
/// unlowered arm (executed by the interpreter) must widen `call_regs` to ALL and match the
/// interpreter on both arms.
#[test]
fn body_h505_jump_table_unlowered_arm() {
    let _serial = crate::tests_exec::serial();
    fn interp_entry(ctx: &mut Context, pc: u32) -> u32 {
        crate::tests_tcexec_fns::interp_until(ctx, pc, 1000, None).unwrap()
    }
    const TABLE: u32 = DATA + 0x240;
    for (label, arms) in [
        ("narrow_then_unlowered", [at(2), at(3)]),
        ("unlowered_then_narrow", [at(3), at(2)]),
    ] {
        let caller = b(|a| {
            a.push(ebx)?;
            a.push(esi)?;
            a.push(edi)?;
            a.push(ebp)?;
            a.call(at(1) as u64)?;
            a.pop(ebp)?;
            a.pop(edi)?;
            a.pop(esi)?;
            a.pop(ebx)?;
            a.ret()
        });
        let disp = b(|a| {
            a.mov(edx, 0x1234_0001u32)?;
            a.mov(ebx, 0x2345_0002u32)?;
            a.mov(esi, 0x3456_0003u32)?;
            a.mov(edi, 0x4567_0004u32)?;
            a.mov(ebp, 0x5678_0005u32)?;
            a.jmp(dword_ptr(eax * 4 + TABLE as i32))
        });
        let narrow = b(|a| {
            a.mov(eax, ecx)?;
            a.ret()
        });
        let unlowered = b(|a| {
            a.add(eax, ecx)?;
            a.add(eax, edx)?;
            a.add(eax, ebx)?;
            a.add(eax, esi)?;
            a.add(eax, edi)?;
            a.add(eax, ebp)?;
            a.ret()
        });
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::EMPTY,
        );
        let r0 = install_leaf(&mut ctx, at(0), caller);
        let (r1, jmp_at) = install_jump_table(&mut ctx, at(1), disp, TABLE, &arms);
        let r2 = install_leaf(&mut ctx, at(2), narrow);
        // Install at(3) in guest memory only (not lowered into `regions`).
        let _ = install_leaf(&mut ctx, at(3), unlowered);
        ctx.funcs = runtime::CodeMap::made(&[(at(3), interp_entry)]);
        let regions = vec![r0, r1, r2];
        let callees: BTreeSet<u32> = [at(3)].into_iter().collect();
        let bodies = facts_with_regs(&regions);
        let got_mask = bodies.call_regs.get(&(at(1), jmp_at)).copied();
        let mut l = link_regions(
            &format!("body_h505_unlow_{label}"),
            ctx,
            &regions,
            &callees,
            |pc| pc,
            |plan| {
                plan.bodies = bodies;
            },
        )
        .expect("LLVM tools required for body_h505_jump_table_unlowered_arm");
        for idx in [0u32, 1u32] {
            l.run(DONE, |ctx| {
                ctx.cpu.regs.eax = idx;
            });
        }
        assert_eq!(
            got_mask, None,
            "{label}: jump table with unlowered arm must widen call_regs to ALL"
        );
    }
}

/// Executed register-body tests compiled with the x86-64-v3 arguments (`-mcpu=x86-64-v3` and
/// `-fp-contract=off`): multi-call register preservation, stack arguments, flags, recursion,
/// and exact IEEE rounding where hardware FMA would differ from separate mul+add.
#[cfg(target_arch = "x86_64")]
#[test]
fn x86_64_v3_register_bodies_and_fp_contract() {
    let _serial = crate::tests_exec::serial();
    if !host_supports_v3() {
        return;
    }
    let caller = b(|a| {
        a.push(ebx)?;
        a.push(ebp)?;
        a.push(ecx)?;
        a.push(eax)?;
        a.call(at(1) as u64)?;
        a.adc(eax, edx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.call(at(1) as u64)?;
        a.sbb(ecx, ebx)?;
        a.call(at(3) as u64)?;
        a.pop(ebp)?;
        a.pop(ebx)?;
        a.ret()
    });
    let middle = b(|a| {
        a.mov(edx, dword_ptr(esp + 4))?;
        a.xor(ebp, edx)?;
        a.call(at(2) as u64)?;
        a.lea(ebx, dword_ptr(ebx + eax * 4 + 7))?;
        a.add(edx, dword_ptr(esp + 8))?;
        a.ret_1(8)
    });
    let leaf = b(|a| {
        a.push(edi)?;
        a.mov(edi, dword_ptr(esi))?;
        a.imul_2(eax, edi)?;
        a.pop(edi)?;
        a.inc(ecx)?;
        a.ret()
    });
    // Exact IEEE rounding check: a = 1 + 2^-27, b = 1 - 2^-27, c = -1.
    // Separate double mulsd+addsd rounds a*b to 1.0 giving 0.0; FMA would yield -2^-54.
    let fp_leaf = b(|a| {
        a.movsd_2(xmm0, qword_ptr(DATA))?;
        a.mulsd(xmm0, qword_ptr(DATA + 8))?;
        a.addsd(xmm0, qword_ptr(DATA + 16))?;
        a.movsd_2(qword_ptr(DATA + 24), xmm0)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions: Vec<Region> = [caller, middle, leaf, fp_leaf]
        .into_iter()
        .enumerate()
        .map(|(k, f)| install_leaf(&mut ctx, at(k as u32), f))
        .collect();
    let Some(mut l) = link_regions_v3(
        "body_v3_regs_fp",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |_| {},
    ) else {
        return;
    };
    let a_val: f64 = 1.0 + f64::from_bits((1023 - 27) << 52);
    let b_val: f64 = 1.0 - f64::from_bits((1023 - 27) << 52);
    let c_val: f64 = -1.0;
    assert_ne!(a_val.mul_add(b_val, c_val), (a_val * b_val) + c_val);
    l.run(DONE, |ctx| {
        ctx.memory.write::<u64>(DATA, a_val.to_bits());
        ctx.memory.write::<u64>(DATA + 8, b_val.to_bits());
        ctx.memory.write::<u64>(DATA + 16, c_val.to_bits());
        ctx.memory.write::<u64>(DATA + 24, 0xdead_beef_dead_beef);
    });
    assert_eq!(l.ctx.memory.read::<u64>(DATA + 24), 0.0f64.to_bits());
}

/// A 256-bit AVX2 value live across a register-body (`x86_regcallcc "no_callee_saved_registers"`)
/// call forces 32-byte stack realignment (`and rsp, -32`) using RBP as the frame pointer and
/// aligned YMM spills/reloads. Verify both normal return and Rust panic/unwind through the
/// realigned frame (H370).
#[cfg(target_arch = "x86_64")]
#[test]
fn x86_64_v3_live_256bit_across_body_call_and_unwind() {
    use crate::calls::{Args, How};

    let _serial = crate::tests_exec::serial();
    if !host_supports_v3() {
        return;
    }
    let Some(opt) = crate::tests_ir::tool("opt") else {
        return;
    };
    let Some(llc) = crate::tests_ir::tool("llc") else {
        return;
    };

    // Callee at `at(1)`: divides EAX by ECX (trapping via `tcir_trap` -> Rust `panic!` when
    // ECX == 0), otherwise scrambles registers and returns normally.
    let callee_asm = b(|a| {
        a.xor(edx, edx)?;
        a.div(ecx)?;
        a.add(eax, 17)?;
        a.xor(ebx, 0x55aa_1234)?;
        a.ret()
    });
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let callee_region = install_leaf(&mut ctx, at(1), callee_asm);
    let by_pc: HashMap<u32, &Region> = [(callee_region.pc, &callee_region)].into_iter().collect();
    let mut plan = llvm::Indirect::new(std::slice::from_ref(&callee_region), &[], |_| true);
    plan.registers = Some(&X86_64);
    let (_, callee_ir) = llvm::module_tc_linked(
        &callee_region,
        &by_pc,
        &|pc| Some(format!("tcc_{pc:x}")),
        &plan,
    );
    let callee_ir = callee_ir.expect("x86-64 register form");

    // Caller body `tr_1000` (exact `X86_64` register-body signature): computes two 256-bit
    // `<8 x i32>` AVX2 values, performs a dynamic-index `insertelement` (which triggers a 32-byte
    // LLVM stack temporary in AVX2 codegen), keeps both 256-bit values live across `call tr_1200`,
    // then performs a dynamic-index `extractelement` and stores the combined vector after return.
    let callee_name = format!("tr_{:x}", at(1));
    let caller_name = format!("tr_{:x}", at(0));
    let a_in = Args {
        regs: [
            "%eax", "%ecx", "%edx", "%ebx", "%esi", "%edi", "%esp", "%ebp",
        ],
        st: "%st",
        mem: "%mem",
        pc: &format!("{}", at(1) as i32),
    };
    let (extract, res) = X86_64.results("c", "%st", "%mem");
    let ret_args = Args {
        regs: [
            "%eax_out",
            &res.regs[1],
            &res.regs[2],
            &res.regs[3],
            &res.regs[4],
            &res.regs[5],
            &res.regs[6],
            &res.regs[7],
        ],
        st: &res.st,
        mem: &res.mem,
        pc: "0",
    };
    let caller_ir = format!(
        "{}\n{}\
         entry:\n\
           %p0 = getelementptr i8, ptr %mem, i64 {d0}\n\
           %p1 = getelementptr i8, ptr %mem, i64 {d1}\n\
           %v0 = load <8 x i32>, ptr %p0, align 1\n\
           %v1 = load <8 x i32>, ptr %p1, align 1\n\
           %sum = add <8 x i32> %v0, %v1\n\
           %xored = xor <8 x i32> %v0, %v1\n\
           %ins_idx = and i32 %edx, 7\n\
           %sum_ins = insertelement <8 x i32> %sum, i32 %eax, i32 %ins_idx\n\
         {call}\
         {extract}\
           %combined = add <8 x i32> %sum_ins, %xored\n\
           %p2 = getelementptr i8, ptr %mem, i64 {d2}\n\
           store <8 x i32> %combined, ptr %p2, align 1\n\
           %ext_idx = and i32 {eax_res}, 7\n\
           %lane = extractelement <8 x i32> %combined, i32 %ext_idx\n\
           %eax_out = add i32 {eax_res}, %lane\n\
         {ret}\
         }}\n",
        X86_64.declare(&callee_name),
        X86_64.define(&caller_name),
        d0 = DATA,
        d1 = DATA + 32,
        d2 = DATA + 64,
        call = X86_64.call("c", How::Call, &format!("@{callee_name}"), &a_in),
        eax_res = res.regs[0],
        ret = X86_64.ret_normal("r", &ret_args, &res.fp),
    );

    // Verify all sides:
    // 1. LLVM saves RBP around calls that clobber it (`"no_callee_saved_registers"`) with
    //    `pushq %rbp` plus an 8-byte pad, but under `"probe-stack"="inline-asm"` that pad is a
    //    pseudo expanded only in prologues — so any frame pointer in a register body (dynamic
    //    32-byte realignment OR `-frame-pointer=all`) misaligns RSP by 8 bytes and corrupts CFA.
    // 2. With `X86_64.define`'s `"no-realign-stack" "frame-pointer"="none"`, LLVM spills 256-bit
    //    YMM values using unaligned moves (no aligned `vmovaps`/`vmovapd`/`vmovdqa` stack moves),
    //    keeps 16-byte RSP alignment + exact `.cfi_def_cfa_offset`, and ignores `-frame-pointer=all`.
    let asm_dir =
        std::env::temp_dir().join(format!("theseus-v3-256bit-check-{}", std::process::id()));
    std::fs::create_dir_all(&asm_dir).unwrap();
    let triple = if cfg!(target_os = "macos") {
        "-mtriple=x86_64-apple-darwin"
    } else if cfg!(target_os = "windows") {
        "-mtriple=x86_64-pc-windows-msvc"
    } else {
        "-mtriple=x86_64-unknown-linux-gnu"
    };
    let compile_asm = |tag: &str, ir: &str, extra_llc: &[&str]| {
        let ll_path = asm_dir.join(format!("{tag}.ll"));
        let bc_path = asm_dir.join(format!("{tag}.bc"));
        std::fs::write(&ll_path, ir).unwrap();
        crate::tests_tcexec_opt::optimize(
            &opt,
            ir,
            &ll_path,
            &bc_path,
            &[triple, "-mcpu=x86-64-v3"],
        );
        let out = std::process::Command::new(&llc)
            .args(crate::tests_tcexec_opt::llc_args(ir))
            .args([
                triple,
                "-mcpu=x86-64-v3",
                "-fp-contract=off",
                "-relocation-model=pic",
            ])
            .args(extra_llc)
            .args(["-o", "-"])
            .arg(&bc_path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "llc {tag} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let asm_realign = compile_asm(
        "realign",
        &caller_ir.replace(" \"no-realign-stack\"", ""),
        &[],
    );
    assert!(
        asm_realign.contains("$-32, %rsp") && asm_realign.contains("%ymm"),
        "expected test IR without no-realign-stack to trigger 32-byte realignment:\n{asm_realign}"
    );
    let asm_fp_unsafe = compile_asm(
        "fp_unsafe",
        &caller_ir.replace(" \"frame-pointer\"=\"none\"", ""),
        &["-frame-pointer=all"],
    );
    assert!(
        asm_fp_unsafe.contains("pushq\t%rbp"),
        "expected -frame-pointer=all without frame-pointer=none to emit frame pointer:\n{asm_fp_unsafe}"
    );
    let asm = compile_asm("safe", &caller_ir, &[]);
    let asm_fp_ignored = compile_asm("fp_ignored", &caller_ir, &["-frame-pointer=all"]);
    let _ = std::fs::remove_dir_all(&asm_dir);
    for (label, text) in [("default", &asm), ("-frame-pointer=all", &asm_fp_ignored)] {
        assert!(
            text.contains("%ymm") && !text.contains("$-32, %rsp") && !text.contains("pushq\t%rbp"),
            "{label}: expected 256-bit YMM spills without frame pointer or 32-byte realignment:\n{text}"
        );
        // Refuse any 32-byte-aligned YMM stack move (`vmovaps`/`vmovapd`/`vmovdqa*` on RSP/RBP):
        // stack is 16-byte aligned, so an aligned YMM move would fault on half of stack layouts.
        let mut saw_unaligned_ymm_stack = false;
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.contains("%ymm") || (!trimmed.contains("%rsp") && !trimmed.contains("%rbp"))
            {
                continue;
            }
            for aligned in ["vmovaps", "vmovapd", "vmovdqa"] {
                assert!(
                    !trimmed.starts_with(aligned),
                    "{label}: forbidden aligned YMM stack move `{trimmed}`:\n{text}"
                );
            }
            if trimmed.starts_with("vmovups")
                || trimmed.starts_with("vmovupd")
                || trimmed.starts_with("vmovdqu")
            {
                saw_unaligned_ymm_stack = true;
            }
        }
        assert!(
            saw_unaligned_ymm_stack,
            "{label}: expected unaligned YMM stack spill/reload in test IR:\n{text}"
        );
    }

    let stubs = stubs(&BTreeSet::new());
    let Some(m) = load_modules_with_args(
        &[&caller_ir, &callee_ir, &stubs],
        "body_v3_256bit_unwind",
        &[at(0)],
        false,
        &[triple, "-mcpu=x86-64-v3"],
        &[triple, "-mcpu=x86-64-v3", "-fp-contract=off"],
    ) else {
        return;
    };

    // Prepare 256-bit inputs in guest memory and a return slot on the guest stack.
    let v0: [u32; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
    let v1: [u32; 8] = [10, 20, 30, 40, 50, 60, 70, 80];
    for i in 0..8usize {
        ctx.memory.write::<u32>(DATA + (i as u32) * 4, v0[i]);
        ctx.memory.write::<u32>(DATA + 32 + (i as u32) * 4, v1[i]);
        ctx.memory.write::<u32>(DATA + 64 + (i as u32) * 4, 0);
    }
    let esp0 = DATA + 0x1000;
    ctx.memory.write::<u32>(esp0, DONE);

    // 1. Normal return path: verify 256-bit spill/reload + dynamic insert/extract across call.
    ctx.cpu.regs.eax = 100;
    ctx.cpu.regs.ecx = 5;
    ctx.cpu.regs.edx = 3;
    ctx.cpu.regs.ebx = 0x1122_3344;
    ctx.cpu.regs.esp = esp0;
    ctx.cpu.regs.ebp = 0x7788_99aa;
    let pc = runtime::tcir::enter(&mut ctx, at(0), at(0), m.fns[0]);
    assert_eq!(pc, DONE, "normal return pc mismatch");
    let mut sum: [u32; 8] = std::array::from_fn(|i| v0[i].wrapping_add(v1[i]));
    sum[3] = 100;
    let expected: [u32; 8] = std::array::from_fn(|i| sum[i].wrapping_add(v0[i] ^ v1[i]));
    for i in 0..8usize {
        assert_eq!(
            ctx.memory.read::<u32>(DATA + 64 + (i as u32) * 4),
            expected[i],
            "lane {i} corrupted across register-body call"
        );
    }
    let callee_eax = 100u32 / 5 + 17;
    assert_eq!(
        ctx.cpu.regs.eax,
        callee_eax.wrapping_add(expected[(callee_eax & 7) as usize])
    );
    assert_eq!(ctx.cpu.regs.ebx, 0x1122_3344 ^ 0x55aa_1234);
    assert_eq!(ctx.cpu.regs.ebp, 0x7788_99aa);

    // 2. Panic/unwind path: ECX == 0 triggers divide-by-zero trap in `tr_1200` (calling Rust
    // `tcir_divide_error` which requires 16-byte RSP alignment for `movaps`), then unwinds a
    // Rust panic cleanly through `tr_1200` -> `tr_1000` (live 256-bit YMM spill + temp) ->
    // `tcir_enter` -> `t_1000` -> `catch_unwind`. Keep opaque runtime sentinels and a Drop
    // guard live across the unwind so LLVM cannot constant-fold the post-unwind checks away.
    let runtime_seed = (ctx.cpu.regs.ebx as u64) | ((ctx.cpu.regs.eax as u64) << 32);
    let expected_a = runtime_seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x0123_4567_89ab_cdef;
    let expected_b = runtime_seed.rotate_left(19) ^ 0xfedc_ba98_7654_3210;
    let sentinel_a = std::hint::black_box(expected_a);
    let sentinel_b = std::hint::black_box(expected_b);
    let mut guard_dropped = false;
    struct UnwindGuard<'a>(&'a mut bool);
    impl Drop for UnwindGuard<'_> {
        fn drop(&mut self) {
            *self.0 = true;
        }
    }
    ctx.cpu.regs.eax = 42;
    ctx.cpu.regs.ecx = 0;
    ctx.cpu.regs.edx = 5;
    ctx.cpu.regs.esp = esp0;
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = UnwindGuard(&mut guard_dropped);
        runtime::tcir::enter(&mut ctx, at(0), at(0), m.fns[0])
    }));
    let payload = unwound.expect_err("expected divide-by-zero trap to unwind through v3 body");
    let _ = runtime::take_failure();
    let msg = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("");
    assert!(
        msg.to_ascii_lowercase().contains("div"),
        "unexpected unwind panic message: {msg:?}"
    );
    assert!(guard_dropped, "unwind did not run inner Drop guard");
    assert_eq!(std::hint::black_box(sentinel_a), expected_a);
    assert_eq!(std::hint::black_box(sentinel_b), expected_b);
}
