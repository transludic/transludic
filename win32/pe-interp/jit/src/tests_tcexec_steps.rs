//! Compiled functions with instructions left to an interpreter step (front.rs
//! `tcfn::form_steps`, runtime interp/step.rs; deusex-web issue 2958), run as tc's generated
//! crates run them: each function's `t_X` behind tc's wrapper, the wrappers registered at every
//! block head, direct calls linked (llvm.rs `module_tc_linked`).
//!
//! The expected values are this host's processor's: the same bytes at the same addresses run
//! in 32-bit mode (the runtime's tests_step_native32.rs, included). Each case is compiled once
//! with only the steps it can't do without, once more for each of its instructions the runtime
//! may step (that one stepped), and once with all of them stepped. So a value the compiled code
//! holds in a register, or a flag it hasn't worked out, is lost by some variant if the exit to
//! the step doesn't write it back or the way on doesn't read it again.
#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};

use iced_x86::code_asm::*;
use iced_x86::{FlowControl, Instruction};
use runtime::interp_api::can_step;
use runtime::{CPU, Context, FuncFn, Memory};

use crate::tests_exec::Asm;
use crate::tests_tcexec::{DivMode, with_div_mode};
use crate::tests_tcexec_fns::{EXTERNS, Loaded, SPAN, assemble, b, blocks_of, load_modules, stubs};
use crate::{front, ir, llvm};

use crate::tests_native32::native;

/// Addresses inside native32's range, clear of its own (0x9_0000 up).
const CODE: u32 = 0x2_0000;
const DATA: u32 = 0x5_0000;
const DATA_LEN: u32 = 0x100;
const DONE: u32 = 0x6_0000;
const STACK: u32 = 0x7_ff00;
/// CF PF ZF SF OF: the flags the IR models.
const ARITH: u32 = 0x8c5;

type TFn = unsafe extern "C-unwind" fn(*mut u8, *mut u8, u32) -> u64;

/// A function and what it calls: `body` and `callee` are given the callee's address.
struct Case {
    name: &'static str,
    body: fn(u64) -> Asm,
    callee: Option<fn(u64) -> Asm>,
    /// Each instruction runs once and none with DF set: the steps are counted, and each must
    /// have gone on in compiled code.
    counted: bool,
    /// The instructions of `body`, by number, that no run gets to: what stands before them jumps
    /// over them, or faults.
    skipped: &'static [usize],
    /// A jb of `body` and the instruction it jumps over, by number. The processor says which runs
    /// take it: its CF there.
    below: Option<(usize, usize)>,
    /// Compiled with tc's plan of the x87 stack too: the values in the function's own slots.
    planned: bool,
}

fn case(name: &'static str, body: fn(u64) -> Asm) -> Case {
    Case {
        name,
        body,
        callee: None,
        counted: true,
        skipped: &[],
        below: None,
        planned: false,
    }
}

/// One compiled form of a case: the addresses of its functions, and what is stepped.
struct Variant {
    name: String,
    at: u32,
    steps: BTreeSet<u32>,
    /// The steps a run gets to, and where the code goes on after each. (`below`: unless its jb,
    /// the first of the two addresses, is taken.)
    run: BTreeSet<u32>,
    next: HashMap<u32, u32>,
    below: Option<(u32, u32)>,
    counted: bool,
}

thread_local! {
    /// Block head -> its function and compiled code: the wrappers' table on this thread.
    static FNS: RefCell<HashMap<u32, (u32, TFn)>> = RefCell::default();
    /// The entries `wrapper` ran.
    static ENTERED: RefCell<Vec<u32>> = RefCell::default();
    /// `runtime::max_depth`, for this thread's wrappers.
    static LIMIT: Cell<u32> = const { Cell::new(u32::MAX) };
}

/// tc's wrapper (codegen/tcir.rs gen_ir_wrapper) for every function here.
fn wrapper(ctx: &mut Context, entry: u32) -> u32 {
    if ctx.depth >= LIMIT.get() {
        return entry;
    }
    let (func, t) = FNS.with_borrow(|f| f[&entry]);
    ENTERED.with_borrow_mut(|e| e.push(entry));
    ctx.depth += 1;
    let r = runtime::tcir::enter(ctx, entry, func, t);
    ctx.depth -= 1;
    r
}

/// `tcc_X`: a call from compiled code that isn't linked to the callee's `t_X`.
unsafe extern "C-unwind" fn call(st: *mut u8, entry: u32) -> u32 {
    unsafe { runtime::tcir::shim(st, entry, wrapper) }
}

fn carries_on(i: &Instruction) -> bool {
    matches!(i.flow_control(), FlowControl::Next | FlowControl::Call)
}

/// The instructions of a function that the front end doesn't lower.
fn only_stepped(is: &[Instruction]) -> Vec<u32> {
    let mut prev = None;
    let mut v = Vec::new();
    for i in is {
        if !front::tcfn::lowers(i, prev) {
            v.push(i.ip32());
        }
        prev = Some(i);
    }
    v
}

/// Every variant of `cases`, compiled and registered; the code's bytes by address.
struct Built {
    variants: Vec<Variant>,
    code: Vec<(u32, Vec<u8>)>,
    loaded: Loaded,
    /// Each function's module, by its address.
    texts: Vec<(u32, String)>,
    funcs: runtime::CodeMap<FuncFn>,
}

fn build(name: &str, cases: &[Case]) -> Option<Built> {
    let mut at = CODE;
    let (mut variants, mut code) = (Vec::new(), Vec::new());
    let mut regions: Vec<ir::Region> = Vec::new();
    let mut depths = HashMap::new();
    for case in cases {
        // Variant k: only what must be stepped, then one more each, then all.
        let mut k = 0;
        loop {
            let callee_at = at + SPAN;
            let mut fns = vec![(at, (case.body)(callee_at as u64))];
            if let Some(c) = case.callee {
                fns.push((callee_at, c(callee_at as u64)));
            }
            let mut text = Vec::new();
            for (pc, asm) in &fns {
                let bytes = assemble(asm, *pc, case.name);
                text.push((*pc, bytes));
            }
            let all: Vec<Vec<Instruction>> = text
                .iter()
                .map(|(pc, c)| {
                    blocks_of(c, *pc, &[])
                        .into_iter()
                        .flat_map(|b| b.1)
                        .collect()
                })
                .collect();
            let must: BTreeSet<u32> = all.iter().flat_map(|is| only_stepped(is)).collect();
            let may: Vec<u32> = all
                .iter()
                .flatten()
                .filter(|i| can_step(i) && !must.contains(&i.ip32()))
                .map(|i| i.ip32())
                .collect();
            for i in all.iter().flatten().filter(|i| must.contains(&i.ip32())) {
                assert!(can_step(i), "{}: {i} has no step", case.name);
            }
            let mut steps = must.clone();
            let what = if k == 0 {
                "as it must".to_string()
            } else if let Some(pc) = may.get(k - 1) {
                steps.insert(*pc);
                let i = all.iter().flatten().find(|i| i.ip32() == *pc);
                format!("{} stepped", i.map(|i| i.to_string()).unwrap_or_default())
            } else {
                steps.extend(&may);
                "all stepped".to_string()
            };
            let next: HashMap<u32, u32> = all
                .iter()
                .flatten()
                .filter(|i| steps.contains(&i.ip32()) && carries_on(i))
                .map(|i| (i.ip32(), i.next_ip32()))
                .collect();
            let ends: Vec<u32> = next.values().copied().collect();
            let mut run = steps.clone();
            for &n in case.skipped {
                run.remove(&all[0][n].ip32());
            }
            for (pc, bytes) in &text {
                // As tc's discovery leaves them: a block ends at each step.
                let blocks = blocks_of(bytes, *pc, &ends);
                let refs: Vec<_> = blocks.iter().map(|(b, v)| (*b, &v[..])).collect();
                let stepped: HashSet<u32> = steps.iter().copied().collect();
                let f = front::tcfn::form_steps(*pc, &refs, stepped)
                    .unwrap_or_else(|e| panic!("{}, {what}: {e:x?}", case.name));
                let (r, st) = front::tcfn::lower(&f);
                assert_eq!(st.fallbacks, 0, "{}, {what}", case.name);
                if case.planned {
                    let heads = r.blocks.iter().map(|b| b.pc);
                    let plan = tc::x87_test_plan(*pc, &blocks, &Default::default(), heads);
                    let plan = plan.unwrap_or_else(|| panic!("{}, {what}: no x87 plan", case.name));
                    depths.insert(*pc, plan);
                }
                regions.push(r);
            }
            variants.push(Variant {
                name: format!("{}, {what}", case.name),
                at,
                steps,
                run,
                next,
                below: (case.below).map(|(jb, over)| (all[0][jb].ip32(), all[0][over].ip32())),
                counted: case.counted,
            });
            code.extend(text);
            at += fns.len() as u32 * SPAN;
            assert!(at <= DATA, "too many variants");
            k += 1;
            if k > may.len() + 1 {
                break;
            }
        }
    }
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    plan.depths = Some(&depths);
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let mut modules: Vec<String> = regions
        .iter()
        .map(|r| llvm::module_tc_linked(r, &by_pc, &resolve, &plan).0)
        .collect();
    let mut support = stubs(&BTreeSet::new());
    for r in &regions {
        support += &format!(
            "define i32 @tcc_{:x}(ptr %st, i32 %e) {{\n  %r = call i32 inttoptr (i64 {} to ptr)(ptr %st, i32 %e)\n  ret i32 %r\n}}\n",
            r.pc, call as *const () as usize
        );
    }
    modules.push(support);
    let texts: Vec<&str> = modules.iter().map(String::as_str).collect();
    let entries: Vec<u32> = regions.iter().map(|r| r.pc).collect();
    let loaded = load_modules(&texts, name, &entries)?;
    let mut funcs: Vec<(u32, FuncFn)> = Vec::new();
    FNS.with_borrow_mut(|m| {
        m.clear();
        for (r, t) in regions.iter().zip(&loaded.fns) {
            for &(pc, _) in &r.entries {
                m.insert(pc, (r.pc, *t));
                funcs.push((pc, wrapper));
            }
        }
    });
    modules.pop();
    Some(Built {
        variants,
        code,
        loaded,
        texts: entries.into_iter().zip(modules).collect(),
        funcs: runtime::CodeMap::made(&funcs),
    })
}

impl Built {
    fn context(&self) -> Context {
        let memory = Memory::leak_new(1 << 20);
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            memory,
            runtime::CodeMap::EMPTY,
            self.funcs,
        );
        for (at, bytes) in &self.code {
            ctx.memory.bytes[*at as usize..][..bytes.len()].copy_from_slice(bytes);
        }
        ctx
    }

    /// The steps run so far (`tcir_trap`'s calls).
    fn traps(&self) -> u32 {
        let n = EXTERNS.iter().position(|x| x.0 == "tcir_trap");
        unsafe { *self.loaded.calls[n.expect("tcir_trap")] }
    }
}

/// Run from `pc` as the runtime's trampoline does, until `DONE` or `to`: where it got to, and
/// how often the trampoline dispatched.
fn run(ctx: &mut Context, mut pc: u32, to: u32) -> (u32, u32) {
    for n in 1..10_000 {
        ctx.unwinding = false;
        pc = ctx.dispatch(pc);
        assert_eq!(ctx.depth, 0);
        if pc == DONE || pc == to {
            return (pc, n);
        }
    }
    panic!("never came back, at {pc:#x}");
}

/// Registers in native32's order: eax ecx edx ebx esp ebp esi edi.
fn regs(ctx: &mut Context) -> [&mut u32; 8] {
    let r = &mut ctx.cpu.regs;
    [
        &mut r.eax, &mut r.ecx, &mut r.edx, &mut r.ebx, &mut r.esp, &mut r.ebp, &mut r.esi,
        &mut r.edi,
    ]
}

/// The registers, flags and data a run starts with.
fn inputs() -> Vec<([u32; 8], Vec<u8>)> {
    let vals = [
        0u32,
        1,
        0x7fff_ffff,
        0x8000_0000,
        0xffff_ffff,
        0x1234_5678,
        0xe0,
        77,
    ];
    (0..6)
        .map(|k| {
            let v = |n: usize| vals[(k * 3 + n * 5 + k * n) % 8];
            let regs = [v(0), v(1), v(2), v(3) | 1, STACK, v(4), DATA, v(5)];
            let mut data = vec![0u8; DATA_LEN as usize];
            for n in 0..4 {
                data[4 * n..][..4].copy_from_slice(&v(n + 6).to_le_bytes());
            }
            // Doubles and singles whose sums and products are exact.
            for (n, x) in [2.5f64, -3.0, 1024.0, 0.75].iter().enumerate() {
                let x = x * (k + 1) as f64;
                data[0x20 + 8 * n..][..8].copy_from_slice(&x.to_le_bytes());
                let y = (x + n as f64) as f32;
                data[0x40 + 4 * n..][..4].copy_from_slice(&y.to_le_bytes());
            }
            // An x87 control word that rounds down (Intel SDM vol. 1, 8.1.5: RC 01).
            data[0x60..0x62].copy_from_slice(&0x077fu16.to_le_bytes());
            (regs, data)
        })
        .collect()
}

/// Run every variant of `cases` from each of `inputs`, on the processor and compiled.
fn check(name: &str, cases: &[Case]) {
    check_cw(name, cases, 0x037f);
}

/// `check`, the compiled code starting with the x87 control word `control`. (The processor
/// always starts with 0x37f, so the code of a case with another must not show the word, and its
/// values must be exact at either precision.)
fn check_cw(name: &str, cases: &[Case], control: u16) -> Option<Built> {
    let _serial = crate::tests_exec::serial();
    let built = build(name, cases)?;
    let mut ctx = built.context();
    let n = native();
    for (at, bytes) in &built.code {
        n.put(*at, bytes);
    }
    n.pad(DONE);
    let mut wrong = Vec::new();
    for v in &built.variants {
        for (k, (start, data)) in inputs().into_iter().enumerate() {
            let start_here = || {
                n.put(DATA, &data);
                n.put(STACK, &DONE.to_le_bytes());
            };
            // The steps this run gets to.
            let mut ran = v.run.clone();
            if let Some((jb, over)) = v.below {
                start_here();
                n.pad(jb);
                let at = n.run(v.at, start, 0);
                assert_eq!(at.pc, jb, "{}, input {k}: on the processor", v.name);
                if at.flags & 1 != 0 {
                    ran.remove(&over);
                }
                let (_, bytes) = built.code.iter().find(|c| c.0 == v.at).unwrap();
                n.put(v.at, bytes);
            }
            start_here();
            let want = n.run(v.at, start, 0);
            assert_eq!(want.pc, DONE, "{}, input {k}: on the processor", v.name);
            let want_data = n.get(DATA, DATA_LEN as usize);

            ctx.cpu = CPU::default();
            ctx.cpu64 = Default::default();
            for (r, x) in regs(&mut ctx).into_iter().zip(start) {
                *r = x;
            }
            ctx.cpu.fpu.control = control;
            ctx.memory.bytes[DATA as usize..][..data.len()].copy_from_slice(&data);
            ctx.memory.write::<u32>(STACK, DONE);
            let before = built.traps();
            ENTERED.take();
            let (pc, _) = run(&mut ctx, v.at, DONE);
            assert_eq!(pc, DONE, "{}, input {k}", v.name);

            let mut bad = Vec::new();
            let got = regs(&mut ctx).map(|r| *r);
            if got != want.regs {
                bad.push(format!(
                    "registers {got:x?}, the processor's {:x?}",
                    want.regs
                ));
            }
            let flags = ctx.cpu.flags.bits();
            if (flags ^ want.flags) & ARITH != 0 {
                bad.push(format!(
                    "flags {flags:#x}, the processor's {:#x}",
                    want.flags
                ));
            }
            let got = &ctx.memory.bytes[DATA as usize..][..DATA_LEN as usize];
            if let Some(o) = (0..got.len()).find(|&o| got[o] != want_data[o]) {
                bad.push(format!(
                    "data byte {o:#x} is {:#x}, the processor's {:#x}",
                    got[o], want_data[o]
                ));
            }
            let traps = built.traps() - before;
            if v.counted {
                if traps as usize != ran.len() {
                    bad.push(format!("{traps} steps, not {}", ran.len()));
                }
                let entered = ENTERED.take();
                if let Some(at) = ran
                    .iter()
                    .filter_map(|p| v.next.get(p))
                    .find(|n| !entered.contains(n))
                {
                    bad.push(format!("no compiled code ran at {at:#x}, after a step"));
                }
            } else if traps == 0 && !ran.is_empty() {
                bad.push("nothing was stepped".into());
            }
            if !bad.is_empty() {
                wrong.push(format!("{}, input {k}: {}", v.name, bad.join("; ")));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} variants' runs differ:\n{}",
        wrong.len(),
        built.variants.len(),
        wrong[..wrong.len().min(20)].join("\n")
    );
    Some(built)
}

/// Registers, flags and memory live across a step; the first instruction of a function, one
/// before a branch, one at a join, the last before the return.
#[test]
fn tc_steps_registers_and_flags() {
    let integers = |_: u64| {
        b(|a| {
            let mut join = a.create_label();
            a.neg(ecx)?;
            a.adc(eax, ecx)?;
            a.mov(edx, dword_ptr(esi))?;
            a.xchg(edx, ebx)?;
            a.rcl(edx, 1)?;
            a.sbb(ebx, 0x12)?;
            a.shr(bl, 3)?;
            a.cmp(eax, ebx)?;
            a.jb(join)?;
            a.xor(edx, 0x55)?;
            a.set_label(&mut join)?;
            // CF: from the cmp when the branch was taken, clear from the xor otherwise.
            a.adc(edx, 0x10)?;
            a.bts(dword_ptr(esi + 4), 7)?;
            a.sbb(edi, edi)?;
            a.mov(dword_ptr(esi + 8), edi)?;
            a.add(edx, eax)?;
            a.not(ebx)?;
            a.ret()
        })
    };
    let divide = |_: u64| {
        b(|a| {
            a.mov(eax, dword_ptr(esi))?;
            a.xor(edx, edx)?;
            a.div(ebx)?;
            a.mov(dword_ptr(esi + 8), eax)?;
            a.mov(dword_ptr(esi + 12), edx)?;
            a.xor(eax, eax)?;
            a.ret()
        })
    };
    // Two 16-bit pushes (66 68 iw): the step moves esp, which the pop after it reads.
    let stack = |_: u64| {
        b(|a| {
            a.push(edi)?;
            a.db(&[0x66, 0x68, 0x34, 0x12])?;
            a.db(&[0x66, 0x68, 0x78, 0x56])?;
            a.pop(eax)?;
            a.pop(ecx)?;
            a.add(eax, ecx)?;
            a.ret()
        })
    };
    // verr has no lowering: a null selector is not readable, ZF clear (Intel SDM vol. 2, VERR).
    let verr = |_: u64| {
        b(|a| {
            a.xor(eax, eax)?;
            a.verr(ax)?;
            a.setz(cl)?;
            a.mov(dword_ptr(esi + 8), ecx)?;
            a.add(ecx, edx)?;
            a.ret()
        })
    };
    let integers = Case {
        below: Some((8, 9)),
        ..case("integers", integers)
    };
    check(
        "tc_steps_registers_and_flags",
        &[
            integers,
            case("divide", divide),
            case("stack", stack),
            case("verr", verr),
        ],
    );
}

/// The x87 stack, its control word and the XMM registers live across a step. Exact values:
/// the compiled code works in doubles, the processor in its 80-bit registers.
#[test]
fn tc_steps_x87_and_sse() {
    let floats = |_: u64| {
        b(|a| {
            a.fnstcw(word_ptr(esi + 0x62))?;
            a.fld(qword_ptr(esi + 0x20))?;
            a.movups(xmm0, xmmword_ptr(esi + 0x40))?;
            a.neg(ecx)?;
            a.fld(qword_ptr(esi + 0x28))?;
            a.adc(eax, ecx)?;
            a.fmul_2(st0, st1)?;
            a.addps(xmm0, xmm0)?;
            a.rcl(edx, 1)?;
            a.fstp(qword_ptr(esi + 0x70))?;
            a.fldcw(word_ptr(esi + 0x60))?;
            a.sbb(ebx, 3)?;
            // Rounded down, by the control word loaded before the step.
            a.fistp(dword_ptr(esi + 0x78))?;
            a.fldcw(word_ptr(esi + 0x62))?;
            a.movups(xmmword_ptr(esi + 0x80), xmm0)?;
            a.add(eax, edx)?;
            a.ret()
        })
    };
    check(
        "tc_steps_x87_and_sse",
        &[
            case("floats", floats),
            Case {
                planned: true,
                ..case("floats, planned", floats)
            },
        ],
    );
}

/// A step on a side path of an x87 loop, with values on the stack: a function tc has planned the
/// stack of (tc func.rs `ir_depths`) keeps them in slots of its own, puts them on the CPU's stack
/// at the way out to the step (llvm.rs `exchange`) and takes them off it where it is entered again.
#[test]
fn tc_steps_in_an_x87_loop() {
    let sum = |_: u64| {
        b(|a| {
            let mut again = a.create_label();
            let mut skip = a.create_label();
            a.mov(ecx, 5)?;
            a.fld(qword_ptr(esi + 0x20))?;
            a.fld(qword_ptr(esi + 0x28))?;
            a.set_label(&mut again)?;
            a.fadd(qword_ptr(esi + 0x30))?;
            a.test(cl, 1)?;
            a.jz(skip)?;
            a.neg(eax)?;
            a.set_label(&mut skip)?;
            a.fsub(qword_ptr(esi + 0x38))?;
            a.fxch(st0, st1)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.fstp(qword_ptr(esi + 0x70))?;
            a.xchg(eax, edx)?;
            a.fstp(qword_ptr(esi + 0x78))?;
            a.add(eax, edx)?;
            a.ret()
        })
    };
    let Some(built) = check_cw(
        "tc_steps_in_an_x87_loop",
        &[false, true].map(|planned| Case {
            planned,
            counted: false,
            ..case(if planned { "sum, planned" } else { "sum" }, sum)
        }),
        0x027f,
    ) else {
        return;
    };
    let own_slots = built.texts.iter().any(|(_, ll)| {
        [
            "%f1 = alloca double",
            "_stacknew = sub i32",
            "call i64 @tcir_trap(",
        ]
        .iter()
        .all(|x| ll.contains(x))
    });
    assert!(own_slots, "no step in a function with x87 slots of its own");
}

/// DF set at a step, by it and cleared by it: the string instruction after it runs downwards.
#[test]
fn tc_steps_direction_flag() {
    let down = |_: u64| {
        b(|a| {
            a.add(esi, 8)?;
            a.std()?;
            a.neg(ecx)?;
            a.lodsd()?;
            a.adc(eax, ecx)?;
            a.cld()?;
            a.rcl(eax, 1)?;
            a.lodsd()?;
            a.add(edx, eax)?;
            a.ret()
        })
    };
    check(
        "tc_steps_direction_flag",
        &[Case {
            counted: false,
            ..case("down", down)
        }],
    );
}

/// A direct call whose callee's step writes registers the caller reads, and one whose step
/// leaves CF for the caller's adc: whoever sums up what a callee changes must count its steps.
#[test]
fn tc_steps_in_a_callee() {
    let registers = |k: u64| {
        b(move |a| {
            a.mov(ecx, 5)?;
            a.mov(ebx, dword_ptr(esi))?;
            a.call(k)?;
            a.add(eax, ecx)?;
            a.xor(eax, ebx)?;
            a.mov(dword_ptr(esi + 8), eax)?;
            a.ret()
        })
    };
    let negate = |_: u64| {
        b(|a| {
            a.neg(ecx)?;
            a.xchg(ebx, edx)?;
            a.ret()
        })
    };
    let carry = |k: u64| {
        b(move |a| {
            a.call(k)?;
            a.adc(edx, 0x20)?;
            a.mov(dword_ptr(esi + 8), edx)?;
            a.ret()
        })
    };
    let borrow = |_: u64| {
        b(|a| {
            a.neg(eax)?;
            a.ret()
        })
    };
    check(
        "tc_steps_in_a_callee",
        &[
            Case {
                callee: Some(negate),
                ..case("registers", registers)
            },
            Case {
                callee: Some(borrow),
                ..case("carry", carry)
            },
        ],
    );
}

/// A step in a loop: each time round goes back in through the wrapper, so the calls nest until
/// the depth bound sends the program to the trampoline, through the compiled caller too.
#[test]
fn tc_steps_in_a_loop() {
    let caller = |k: u64| {
        b(move |a| {
            a.mov(ecx, 100)?;
            a.call(k)?;
            a.add(eax, edx)?;
            a.mov(dword_ptr(esi + 8), ebx)?;
            a.ret()
        })
    };
    let looped = |_: u64| {
        b(|a| {
            let mut again = a.create_label();
            a.set_label(&mut again)?;
            a.neg(eax)?;
            a.rcl(edx, 1)?;
            a.add(eax, ecx)?;
            a.dec(ecx)?;
            a.jnz(again)?;
            a.ret()
        })
    };
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            LIMIT.set(u32::MAX);
        }
    }
    let _reset = Reset;
    for limit in [u32::MAX, 8] {
        LIMIT.set(limit);
        check(
            "tc_steps_in_a_loop",
            &[Case {
                callee: Some(looped),
                counted: false,
                ..case("loop", caller)
            }],
        );
    }
}

/// A divide error at a step goes to the program's handler with nothing changed (Intel SDM vol.
/// 3A, 6.15: #DE is a fault), and the code after the division doesn't run.
#[test]
fn tc_steps_divide_error() {
    const HANDLER: u32 = 0x6_1000;
    let divide = |_: u64| {
        b(|a| {
            a.mov(eax, 7)?;
            a.mov(edx, 0)?;
            a.div(ecx)?;
            a.mov(dword_ptr(esi), eax)?;
            a.ret()
        })
    };
    let _serial = crate::tests_exec::serial();
    // The store and the ret, behind the fault.
    let case = Case {
        skipped: &[3, 4],
        ..case("divide by zero", divide)
    };
    let Some(built) = build("tc_steps_divide_error", &[case]) else {
        return;
    };
    let mut ctx = built.context();
    let mut stepped = 0;
    for v in &built.variants {
        for (r, x) in regs(&mut ctx)
            .into_iter()
            .zip([1, 0, 3, 4, STACK, 6, DATA, 8])
        {
            *r = x;
        }
        ctx.memory.write::<u32>(DATA, 0x55);
        ctx.memory.write::<u32>(STACK, DONE);
        let before = built.traps();
        let calls = with_div_mode(DivMode::Unwind(HANDLER), || {
            assert_eq!(run(&mut ctx, v.at, HANDLER), (HANDLER, 1), "{}", v.name);
        });
        assert_eq!(calls, 1, "{}", v.name);
        let got = regs(&mut ctx).map(|r| *r);
        assert_eq!(got, [7, 0, 0, 4, STACK, 6, DATA, 8], "{}", v.name);
        assert_eq!(ctx.memory.read::<u32>(DATA), 0x55, "{}", v.name);
        assert_eq!(built.traps() - before, v.run.len() as u32, "{}", v.name);
        stepped += v.run.len();
    }
    assert_ne!(stepped, 0);
}

/// The bodies compile without a step (their first variant has none), to the processor's values.
fn check_forms(name: &str, cases: &[Case]) {
    for c in cases {
        let at = CODE;
        for (_, is) in blocks_of(&assemble(&(c.body)(0), at, c.name), at, &[]) {
            assert!(only_stepped(&is).is_empty(), "{}", c.name);
        }
    }
    check(name, cases);
}

/// rcl by 1, an immediate and cl, rcr by cl, at each size, on registers and memory; OF is read
/// where it is defined (a count of 1: Intel SDM vol. 2B RCL), and a count of 0 leaves the flags.
#[test]
fn tc_forms_rotate_through_carry() {
    let by_one = |_: u64| {
        b(|a| {
            a.add(ecx, ecx)?;
            a.rcl(eax, 1)?;
            a.seto(byte_ptr(esi + 0x70))?;
            a.rcl(dx, 1)?;
            a.seto(byte_ptr(esi + 0x71))?;
            a.rcl(bl, 1)?;
            a.seto(byte_ptr(esi + 0x72))?;
            a.rcl(dword_ptr(esi), 1)?;
            a.adc(edi, edx)?;
            a.ret()
        })
    };
    let by_immediate = |_: u64| {
        b(|a| {
            a.add(ecx, ecx)?;
            a.rcl(eax, 5)?;
            a.rcl(dx, 13)?;
            a.rcl(bl, 7)?;
            // The width + 1: nothing changes. Then more than it: 2, 14 and 15 places.
            a.rcl(bl, 9)?;
            a.rcl(cl, 11)?;
            a.rcl(cx, 31)?;
            a.rcl(eax, 31)?;
            a.adc(edi, edx)?;
            a.ret()
        })
    };
    let by_cl = |_: u64| {
        b(|a| {
            a.and(ecx, 31)?;
            a.add(ebx, ebx)?;
            a.rcl(eax, cl)?;
            a.rcl(dx, cl)?;
            a.rcl(byte_ptr(esi + 4), cl)?;
            a.rcr(ebx, cl)?;
            a.rcr(word_ptr(esi), cl)?;
            a.rcr(dl, cl)?;
            a.adc(edi, edx)?;
            a.ret()
        })
    };
    let by_zero = |_: u64| {
        b(|a| {
            a.mov(cl, 0x20)?;
            a.cmp(eax, edx)?;
            a.rcl(eax, cl)?;
            a.rcr(edx, cl)?;
            a.ret()
        })
    };
    check_forms(
        "tc_forms_rotate_through_carry",
        &[
            case("rcl by 1", by_one),
            case("rcl by an immediate", by_immediate),
            case("rcl and rcr by cl", by_cl),
            case("by 0", by_zero),
        ],
    );
}

/// 8 and 16-bit shifts by an immediate of at least the width (c0 e0 08: shl al, 8): the result,
/// SF, ZF and PF, and sar's CF, which is the sign. (shl's and shr's CF is undefined there, and OF:
/// Intel SDM vol. 2B SAL/SAR/SHL/SHR.)
#[test]
fn tc_forms_shift_past_the_width() {
    let shifts = |_: u64| {
        b(|a| {
            a.db(&[0xc0, 0xe0, 0x08])?;
            a.setz(byte_ptr(esi + 0x70))?;
            a.sets(byte_ptr(esi + 0x71))?;
            a.setp(byte_ptr(esi + 0x72))?;
            a.shr(dx, 16)?;
            a.setz(byte_ptr(esi + 0x73))?;
            a.sar(bl, 9)?;
            a.setc(byte_ptr(esi + 0x74))?;
            a.sets(byte_ptr(esi + 0x75))?;
            a.sar(word_ptr(esi), 31)?;
            a.setc(byte_ptr(esi + 0x76))?;
            a.setp(byte_ptr(esi + 0x77))?;
            a.shl(cx, 31)?;
            a.test(ebx, ebx)?;
            a.ret()
        })
    };
    check_forms("tc_forms_shift_past_the_width", &[case("shifts", shifts)]);
}

/// pushaw (66 60): the eight words, sp's as it was; popaw (66 61): each word but sp's, under the
/// register's own upper half.
#[test]
fn tc_forms_pushaw_and_popaw() {
    let push = |_: u64| {
        b(|a| {
            a.cmp(eax, ecx)?;
            a.db(&[0x66, 0x60])?;
            for n in 0..4 {
                a.pop(dword_ptr(esi + 0x70 + 4 * n))?;
            }
            a.ret()
        })
    };
    let pop = |_: u64| {
        b(|a| {
            for v in [0x1111_2222, 0x3333_4444, 0x5555_6666, 0x7777_8888] {
                a.push(v)?;
            }
            a.cmp(eax, ecx)?;
            a.db(&[0x66, 0x61])?;
            a.ret()
        })
    };
    check_forms(
        "tc_forms_pushaw_and_popaw",
        &[case("pushaw", push), case("popaw", pop)],
    );
}

/// 3DNow!'s prefetch and prefetchw change nothing, at an address that needn't be mapped.
#[test]
fn tc_forms_prefetch() {
    let hint = |_: u64| {
        b(|a| {
            a.add(eax, ecx)?;
            a.db(&[0x0f, 0x0d, 0x00])?;
            a.db(&[0x0f, 0x0d, 0x0e])?;
            a.ret()
        })
    };
    check_forms("tc_forms_prefetch", &[case("prefetch", hint)]);
}

/// loop, loope, loopne and jcxz on cx (a 0x67 prefix): ecx's upper half stays, a cx of 0 wraps to
/// 0xffff under it (and the branch is taken), and no flag changes.
#[test]
fn tc_forms_loops_on_cx() {
    // mov ecx, 0x50003; add eax, edx; inc ebx; loop; the flags are inc's and add's.
    let count = |_: u64| {
        b(|a| {
            let mut again = a.create_label();
            a.mov(ecx, 0x5_0003)?;
            a.set_label(&mut again)?;
            a.add(eax, edx)?;
            a.inc(ebx)?;
            a.db(&[0x67, 0xe2, 0xfa])?;
            a.ret()
        })
    };
    // cx is 0: taken once, over the not.
    let wrap = |_: u64| {
        b(|a| {
            a.mov(ecx, 0x5_0000)?;
            a.db(&[0x67, 0xe2, 0x02])?;
            a.not(eax)?;
            a.add(edx, ecx)?;
            a.ret()
        })
    };
    // Out by the flag, or by the count (6 at most).
    let by_flag = |_: u64| {
        b(|a| {
            let mut again = a.create_label();
            let mut more = a.create_label();
            a.mov(ecx, 0xffff_0006u32)?;
            a.set_label(&mut again)?;
            a.inc(ebx)?;
            a.test(ebx, 3)?;
            a.db(&[0x67, 0xe0, 0xf6])?;
            a.mov(dword_ptr(esi + 0x70), ecx)?;
            a.mov(cx, 6)?;
            a.set_label(&mut more)?;
            a.shr(edx, 1)?;
            a.test(dl, 1)?;
            a.db(&[0x67, 0xe1, 0xf8])?;
            a.ret()
        })
    };
    let jcxz = |_: u64| {
        b(|a| {
            a.shl(ecx, 16)?;
            a.db(&[0x67, 0xe3, 0x02])?;
            a.not(eax)?;
            a.or(ecx, 1)?;
            a.db(&[0x67, 0xe3, 0x02])?;
            a.not(edx)?;
            a.ret()
        })
    };
    fn looped(name: &'static str, body: fn(u64) -> Asm, skipped: &'static [usize]) -> Case {
        Case {
            counted: false,
            skipped,
            ..case(name, body)
        }
    }
    // Two of them jump over their not each time: cx is 0 there.
    check_forms(
        "tc_forms_loops_on_cx",
        &[
            looped("loop", count, &[]),
            looped("loop at 0", wrap, &[2]),
            looped("loopne and loope", by_flag, &[]),
            looped("jcxz", jcxz, &[2]),
        ],
    );
}

/// H219: a lone `fincstp` in 32-bit Windows is stepped through `steppable::ROWS` / `step_win`
/// while the surrounding x87 instructions are compiled, matching the host x86-32 processor.
#[test]
fn tc_forms_fincstp() {
    let lone = |_: u64| {
        b(|a| {
            // Push 1.0, 2.0, 3.0; stepped `fincstp` pops 3.0; store st(0)=2.0, st(1)=1.0.
            a.fld1()?;
            a.fld1()?;
            a.fadd_2(st0, st1)?;
            a.fld1()?;
            a.fadd_2(st0, st1)?;
            a.fincstp()?;
            a.fstp(qword_ptr(esi + 0x60))?;
            a.fstp(qword_ptr(esi + 0x68))?;
            a.ret()
        })
    };
    check("tc_forms_fincstp", &[case("lone fincstp", lone)]);
}
