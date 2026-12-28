//! The 64-bit interpreter (runtime interp64.rs) against the host processor: the cases of the
//! long-mode pipeline's tests and this file's own, each run by tests_long_hw.rs `host_runs` and
//! by `run64` from the same registers, flags and memory, which must end the same. What the
//! processor can't answer here (traps, limits, gs, other processors' cpuid) is by hand, with
//! where the expected value comes from.
//!
//! It is in this crate for the harness; the interpreter needs nothing of it.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use crate::tests_long_hw::{
    Built, Case, Lay, Mem, SIX, State, assemble, case, host_runs, inputs, lay,
};
use crate::{
    tests_long_edge as edge, tests_long_flow as flow, tests_long_gen as generated,
    tests_long_lock as lock,
};
use iced_x86::code_asm::*;
use iced_x86::{Code, CpuidFeature, EncodingKind, Instruction, Mnemonic, OpKind};
use runtime::interp_api::{add_code_range, run64};
use runtime::{CPU, CodeMap, Cont, ContFn, Context, Flags, FuncFn, Memory};
use std::cell::Cell;
use std::collections::BTreeSet;

type A = CodeAssembler;
type R = Result<(), IcedError>;

/// Below the stack's top, how much of it `Mem` holds.
const STACK_BELOW: u64 = 0x1000;
/// Guest memory's size after the layout's base (tests_long_hw.rs REGION).
const REGION: u64 = 1 << 20;
/// `Regs64::gs_base`, from the data (as tests_long_hw.rs has it).
const GS: u64 = 0x800;

struct Guest {
    ctx: Context,
    lay: Lay,
}

impl Guest {
    /// `funcs`: what is translated.
    fn new(lay: &Lay, funcs: &[(u32, FuncFn)]) -> Guest {
        let cpu = CPU {
            long_mode: true,
            ..CPU::default()
        };
        let memory = Memory::leak_new((lay.base + REGION) as usize);
        let funcs = CodeMap::made(funcs);
        let mut ctx = Context::new(cpu, 0, 0, memory, CodeMap::EMPTY, funcs);
        ctx.cpu64.regs.gs_base = lay.data + GS;
        add_code_range(lay.base as u32, lay.data as u32, true);
        Guest { ctx, lay: *lay }
    }

    fn put_code(&mut self, b: &Built) {
        let at = b.start as usize;
        self.ctx.memory.bytes[at..at + b.bytes.len()].copy_from_slice(&b.bytes);
    }

    fn put(&mut self, state: &State, mem: &Mem) {
        let l = self.lay;
        let ctx = &mut self.ctx;
        for (at, from) in [(l.data, &mem.data), (l.top - STACK_BELOW, &mem.stack)] {
            ctx.memory.bytes[at as usize..at as usize + from.len()].copy_from_slice(from);
        }
        for (to, v) in gprs(ctx).into_iter().zip(state.gpr) {
            *to = v;
        }
        ctx.cpu64.xmm = state.xmm;
        ctx.cpu.flags = Flags::from_bits_retain(state.flags as u32);
        ctx.cpu.fpu.control = 0x37f;
        (ctx.unwinding, ctx.depth, ctx.redirect) = (false, 0, 0);
    }

    fn get(&mut self) -> (State, Mem) {
        let l = self.lay;
        let ctx = &mut self.ctx;
        let mem = |at: u64, n: usize| ctx.memory.bytes[at as usize..at as usize + n].to_vec();
        let mem = Mem {
            data: mem(l.data, crate::tests_long_hw::DATA_LEN),
            stack: mem(l.top - STACK_BELOW, STACK_BELOW as usize + 0x200),
        };
        let state = State {
            gpr: gprs(ctx).map(|r| *r),
            flags: ctx.cpu.flags.bits() as u64 & SIX,
            xmm: ctx.cpu64.xmm,
            mm: [0; 8],
        };
        (state, mem)
    }

    /// From the case's start to its return.
    fn run(&mut self, b: &Built, state: &State, mem: &Mem) -> (State, Mem) {
        self.put(state, mem);
        self.put_code(b);
        let end = run64(&mut self.ctx, b.start);
        assert_eq!(end as u64, self.lay.done, "{}: left at {end:#x}", b.name);
        assert_eq!(self.ctx.depth, 0, "{}", b.name);
        self.get()
    }
}

fn gprs(ctx: &mut Context) -> [&mut u64; 16] {
    let r = &mut ctx.cpu64.regs;
    [
        &mut r.rax, &mut r.rcx, &mut r.rdx, &mut r.rbx, &mut r.rsp, &mut r.rbp, &mut r.rsi,
        &mut r.rdi, &mut r.r8, &mut r.r9, &mut r.r10, &mut r.r11, &mut r.r12, &mut r.r13,
        &mut r.r14, &mut r.r15,
    ]
}

/// tests_long_hw.rs's inputs, whose flags are all clear, with other flags set in each.
fn flagged(lay: &Lay) -> Vec<(State, Mem)> {
    const SETS: [u64; 8] = [0, 0x8d5, 0x1, 0x40, 0x890, 0x4, 0x801, 0xd4];
    let mut inputs = inputs(lay);
    for (k, (state, mem)) in inputs.iter_mut().enumerate() {
        state.flags = SETS[k % SETS.len()];
        let top = STACK_BELOW as usize;
        assert_eq!(mem.stack[top..top + 8], lay.done.to_le_bytes());
    }
    inputs
}

fn diff(host: &(State, Mem), ours: &(State, Mem), b: &Built) -> Vec<String> {
    let mut out = Vec::new();
    let names = [
        "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12",
        "r13", "r14", "r15",
    ];
    for (n, name) in names.into_iter().enumerate() {
        let (h, o) = (host.0.gpr[n], ours.0.gpr[n]);
        if h != o {
            out.push(format!("{name}: host {h:#x}, ours {o:#x}"));
        }
    }
    let (h, o) = (host.0.flags & !b.undef, ours.0.flags & !b.undef);
    if h != o {
        out.push(format!("flags: host {h:#x}, ours {o:#x}"));
    }
    for (n, (h, o)) in host.0.xmm.iter().zip(&ours.0.xmm).enumerate() {
        if h != o {
            out.push(format!("xmm{n}: host {h:#x}, ours {o:#x}"));
        }
    }
    let mems = [
        ("data", &host.1.data, &ours.1.data),
        ("stack", &host.1.stack, &ours.1.stack),
    ];
    for (what, h, o) in mems {
        if let Some(k) = (0..h.len()).find(|&k| h[k] != o[k]) {
            let to = (k + 16).min(h.len());
            out.push(format!(
                "{what}+{k:#x}: host {:02x?}, ours {:02x?}",
                &h[k..to],
                &o[k..to]
            ));
        }
    }
    out
}

/// Whether an instruction is of the steps still to do: vector registers, x87 and MMX.
fn later(i: &Instruction) -> bool {
    let m = format!("{:?}", i.mnemonic());
    let vector = |n| {
        let r = i.op_register(n);
        i.op_kind(n) == OpKind::Register && (r.is_xmm() || r.is_mm())
    };
    m.starts_with('F')
        || (0..i.op_count()).any(vector)
        || ["Ldmxcsr", "Stmxcsr", "Emms"].contains(&m.as_str())
        || m.starts_with("Cvt")
}

/// Run each pair's first case on the host and its second in the interpreter, from every input.
/// The number compared; the cases of later steps are left out.
fn compare(pairs: Vec<(Case, Case)>) -> usize {
    let l = lay();
    let (host, ours): (Vec<Case>, Vec<Case>) = pairs.into_iter().unzip();
    let inputs = flagged(&l);
    let mut guest = Guest::new(&l, &[]);
    let (mut wrong, mut count) = (Vec::new(), 0);
    // (Two hundred at a time: the layout has room for 512 KB of code.)
    for (host, ours) in host.chunks(200).zip(ours.chunks(200)) {
        let (host, ours) = (assemble(host, &l), assemble(ours, &l));
        let keep: Vec<bool> = ours.iter().map(|b| !b.instrs.iter().any(later)).collect();
        let mut keep_it = keep.iter();
        let mut host = host;
        host.retain(|_| *keep_it.next().unwrap());
        let ours: Vec<Built> = ours
            .into_iter()
            .zip(&keep)
            .filter_map(|(b, k)| k.then_some(b))
            .collect();
        count += ours.len();
        let results = host_runs(&host, &inputs);
        for (b, results) in ours.iter().zip(&results) {
            for (k, ((state, mem), host)) in inputs.iter().zip(results).enumerate() {
                let run = || guest.run(b, state, mem);
                let lines = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
                    Ok(got) => diff(host, &got, b),
                    Err(e) => vec![message(e)],
                };
                if !lines.is_empty() {
                    wrong.push(format!("{} (input {k}): {}", b.name, lines.join("; ")));
                    break;
                }
            }
        }
    }
    let shown: Vec<&str> = wrong.iter().take(60).map(|s| s.as_str()).collect();
    assert!(
        wrong.is_empty(),
        "{} of {count} cases differ from the processor:\n{}",
        wrong.len(),
        shown.join("\n")
    );
    count
}

/// `cases` run the same on both sides; `n` of them belong to this step.
fn same(cases: impl Fn() -> Vec<Case>, n: usize) {
    let count = compare(cases().into_iter().zip(cases()).collect());
    assert_eq!(count, n, "cases run");
}

// ---- The long-mode pipeline's cases.

#[test]
fn flow_cases() {
    same(flow::all, 260);
}

fn locked() -> Vec<Case> {
    [
        lock::locked_alu(),
        lock::locked_unary(),
        lock::xadd_cases(),
        lock::locked_bits(),
        lock::prefetches(),
        lock::locked_width_flags(),
        lock::locked_addressing(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[test]
fn locked_cases() {
    same(locked, 104);
}

/// Instructions `every_form` leaves to other cases: they move rsp or control, take a count or
/// address from registers it doesn't set up, or can't run in a test process.
fn by_hand(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Call | Jmp
            | Ja
            | Jae
            | Jb
            | Jbe
            | Je
            | Jg
            | Jge
            | Jl
            | Jle
            | Jne
            | Jno
            | Jnp
            | Jns
            | Jo
            | Jp
            | Js
            | Jrcxz
            | Jecxz
            | Loop
            | Loope
            | Loopne
            | Ret
            | Retf
            | Push
            | Pop
            | Enter
            | Leave
            | Pushf
            | Pushfq
            | Popf
            | Popfq
            | Iret
            | Iretd
            | Iretq
            | Sti
            | Cli
            | Div
            | Idiv
            | Cpuid
            | Rdtsc
            // Another instruction where cpuid reports it, as the host's does.
            | Tzcnt
            | Lzcnt
            // Undefined with a count over the operand's width.
            | Shld
            | Shrd
    )
}

/// Every form of the integer instructions of the processor cpuid64 shows, as tests_long_gen.rs
/// makes them, whether front_long lowers them or not.
fn every_form() -> Vec<Case> {
    let l = lay();
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for code in Code::values() {
        let info = code.op_code();
        let m = code.mnemonic();
        if !info.is_instruction()
            || !info.mode64()
            || info.encoding() != EncodingKind::Legacy
            || by_hand(m)
            || !integer(code)
        {
            continue;
        }
        let imm8 =
            (0..info.op_count()).any(|n| info.op_kind(n) == iced_x86::OpCodeOperandKind::imm8);
        let mut tries: Vec<(usize, Option<i64>)> = (0..9).map(|v| (v, None)).collect();
        if imm8 {
            let counts = [0, 1, 2, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 0x81, 0xff];
            tries.extend(counts.map(|x| (0, Some(x))));
            tries.extend([1, 33, 0xff].map(|x| (1, Some(x))));
        }
        for (v, imm) in tries {
            let Ok(Some(inst)) = generated::instance(code, v, imm, &l) else {
                continue;
            };
            if seen.insert(inst.name.clone()) {
                out.push(generated::case_of(&inst));
            }
        }
    }
    out
}

/// Whether `code` is an instruction of ring 3, from before SSE3, that `later` doesn't name.
fn integer(code: Code) -> bool {
    use CpuidFeature::*;
    let mut i = Instruction::default();
    i.set_code(code);
    let info = code.op_code();
    let vector = (0..info.op_count()).any(|n| {
        let k = format!("{:?}", info.op_kind(n));
        k.contains("mm_") || k.contains("sreg") || k.contains("cr_") || k.contains("dr_")
    });
    // (sldt, str, sgdt...: the kernel's emulation of them says nothing of the processor.)
    let system = matches!(
        code.mnemonic(),
        Mnemonic::Sldt
            | Mnemonic::Str
            | Mnemonic::Sgdt
            | Mnemonic::Sidt
            | Mnemonic::Smsw
            | Mnemonic::Lar
            | Mnemonic::Lsl
            | Mnemonic::Verr
            | Mnemonic::Verw
            | Mnemonic::Int
            | Mnemonic::Int1
            | Mnemonic::Int3
            | Mnemonic::Ud0
            | Mnemonic::Ud1
            | Mnemonic::Ud2
            | Mnemonic::Lfs
            | Mnemonic::Lgs
            | Mnemonic::Lss
            | Mnemonic::In
            | Mnemonic::Out
    );
    !vector
        && !system
        && !later(&i)
        && !info.must_be_cpl0()
        && i.cpuid_features().iter().all(|f| {
            matches!(
                f,
                INTEL8086
                    | INTEL186
                    | INTEL386
                    | INTEL486
                    | X64
                    | CMOV
                    | CX8
                    | SSE
                    | SSE2
                    | PAUSE
                    | MULTIBYTENOP
            )
        })
}

#[test]
fn every_integer_form() {
    same(every_form, 5062);
}

// ---- Cases of our own: what front_long doesn't lower, and prefixes.

/// `code` between two halves of a case that keeps rsp in r15.
fn on_stack(name: &str, code: impl Fn(&mut A, &Lay) -> R + 'static) -> Case {
    case(name, move |a, l| {
        a.mov(r15, rsp)?;
        code(a, l)?;
        a.mov(rsp, r15)?;
        a.ret()
    })
}

/// A pushf leaves the flags a program can't see the same of (IF, and those the host's
/// scheduler and debugger use) on the stack; keep the six, AF and DF, in rax.
fn flags_to_rax(a: &mut A) -> R {
    a.pushfq()?;
    a.pop(rax)?;
    a.and(eax, 0xcd5)?;
    a.mov(qword_ptr(rsp - 8), rax)
}

fn stack_forms() -> Vec<Case> {
    let mut out = Vec::new();
    for (level, size) in [
        (0u32, 0u32),
        (0, 0x20),
        (1, 0),
        (1, 0x18),
        (2, 8),
        (3, 0x100),
        (5, 1),
    ] {
        for wide in [true, false] {
            let name = format!("enter{} {size}, {level}", if wide { "" } else { "w" });
            out.push(on_stack(&name, move |a, l| {
                // The frame pointers it copies are below rbp.
                a.mov(rbp, l.data + 0x400)?;
                match wide {
                    true => a.enter(size, level)?,
                    false => a.db(&[0x66, 0xc8, size as u8, (size >> 8) as u8, level as u8])?,
                }
                a.mov(rax, rsp)
            }));
        }
    }
    // It leaves level 33's low five bits.
    out.push(on_stack("enter 8, 33", |a, l| {
        a.mov(rbp, l.data + 0x400)?;
        a.enter(8, 33)?;
        a.mov(rax, rsp)
    }));
    out.push(on_stack("leave", |a, l| {
        a.mov(rbp, l.top - 0x40)?;
        a.leave()?;
        a.mov(rax, rsp)
    }));
    out.push(on_stack("leavew", |a, l| {
        a.mov(rbp, l.top - 0x40)?;
        a.db(&[0x66, 0xc9])?; // leavew
        a.mov(rax, rsp)
    }));
    out.push(on_stack("push and pop, 16 bits", |a, l| {
        a.push(cx)?;
        a.push(word_ptr(rsp))?;
        a.db(&[0x66, 0x6a, 0x80])?; // push word -0x80
        a.db(&[0x66, 0x68, 0x34, 0x92])?; // push word 0x9234
        a.mov(rsi, l.data)?;
        a.pop(word_ptr(rsi))?;
        a.pop(dx)?;
        a.mov(rax, rsp)
    }));
    out.push(on_stack("push and pop with rsp", |a, _| {
        a.push(rsp)?;
        a.push(qword_ptr(rsp + 8))?;
        a.push(qword_ptr(rsp))?;
        a.push(-2)?;
        a.push(0x7654_3210)?;
        // The address is formed with rsp after the pop.
        a.pop(qword_ptr(rsp + 8))?;
        a.pop(qword_ptr(rsp))?;
        a.mov(rax, rsp)?;
        a.pop(rsp)
    }));
    out.push(on_stack("pop sp", |a, _| {
        a.db(&[0x66, 0x5c])?;
        a.mov(rax, rsp)
    }));
    for set in [0u32, 0x8d5, 0x400, 0x8d5 | 0x400, 0x20_0000] {
        out.push(case(format!("popfq and popf of {set:#x}"), move |a, _| {
            a.push(set as i32)?;
            a.popfq()?;
            a.pushfq()?;
            a.pop(rbx)?;
            a.and(ebx, 0x20_0cd5)?;
            a.mov(qword_ptr(rsp - 8), rbx)?;
            a.push(set as i32 ^ 0x81)?;
            // (popf leaves the upper three quarters of the eight bytes.)
            a.popf()?;
            a.lea(rsp, qword_ptr(rsp + 6))?;
            flags_to_rax(a)?;
            a.cld()?;
            // The ID flag goes back to what it was.
            a.push(0)?;
            a.popfq()?;
            a.ret()
        }));
    }
    out.push(case("pushf", |a, _| {
        a.pushf()?;
        a.pop(ax)?;
        a.and(eax, 0xcd5)?;
        a.mov(word_ptr(rsp - 2), ax)?;
        a.ret()
    }));
    out
}

fn flag_forms() -> Vec<Case> {
    let mut out = vec![
        case("lahf, sahf", |a, _| {
            a.lahf()?;
            a.mov(ebx, eax)?;
            a.mov(ah, cl)?;
            a.sahf()?;
            flags_to_rax(a)?;
            a.ret()
        }),
        case("cmc, stc, clc", |a, _| {
            for f in [A::cmc, A::stc, A::cmc, A::clc, A::cmc] {
                f(a)?;
                a.setb(al)?;
                a.shl(rax, 1)?;
            }
            a.ret()
        }),
    ];
    // The adjust flag, which the harness doesn't compare.
    type Two = fn(&mut A) -> R;
    let ops: [(&str, Two); 12] = [
        ("add", |a| a.add(rcx, rdx)),
        ("adc", |a| a.adc(ecx, edx)),
        ("sub", |a| a.sub(cx, dx)),
        ("sbb", |a| a.sbb(cl, dl)),
        ("cmp", |a| a.cmp(rcx, rdx)),
        ("neg", |a| a.neg(rcx)),
        ("inc", |a| a.inc(rcx)),
        ("dec", |a| a.dec(ecx)),
        ("xadd", |a| a.xadd(rcx, rdx)),
        ("cmpxchg", |a| a.cmpxchg(rcx, rdx)),
        ("cmpxchg, 8 bits", |a| a.cmpxchg(cl, dl)),
        ("cmpsq", |a| a.cmpsq()),
    ];
    for (name, op) in ops {
        out.push(case(format!("af after {name}"), move |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(rdi, l.data + 0x200)?;
            op(a)?;
            flags_to_rax(a)?;
            a.ret()
        }));
    }
    out
}

fn counted_jumps() -> Vec<Case> {
    let mut out = Vec::new();
    type Jump = fn(&mut A, CodeLabel) -> R;
    let jumps: [(&str, u8, Jump); 4] = [
        ("loop", 0xe2, |a, l| a.loop_(l)),
        ("loope", 0xe1, |a, l| a.loope(l)),
        ("loopne", 0xe0, |a, l| a.loopne(l)),
        ("jrcxz", 0xe3, |a, l| a.jrcxz(l)),
    ];
    for (name, op, jump) in jumps {
        for rcx_is in [
            0u64,
            1,
            2,
            0x1_0000_0000,
            0x1_0000_0001,
            0xffff_ffff_0000_0002,
        ] {
            for zf in [false, true] {
                let set = move |a: &mut A| {
                    a.mov(rcx, rcx_is)?;
                    a.mov(edx, zf as u32)?;
                    a.cmp(edx, 1)
                };
                out.push(case(format!("{name}, {rcx_is:#x}, {zf}"), move |a, _| {
                    let mut to = a.create_label();
                    set(a)?;
                    jump(a, to)?;
                    a.mov(eax, 77)?;
                    a.set_label(&mut to)?;
                    a.nop()?;
                    a.ret()
                }));
                // With a 67 prefix it is ecx; over `mov eax, 77`.
                out.push(case(
                    format!("{name} with ecx, {rcx_is:#x}, {zf}"),
                    move |a, _| {
                        set(a)?;
                        a.db(&[0x67, op, 5])?;
                        a.mov(eax, 77)?;
                        a.ret()
                    },
                ));
            }
        }
    }
    out.push(case("a loop that goes round", |a, _| {
        let mut again = a.create_label();
        a.mov(ecx, 5)?;
        a.set_label(&mut again)?;
        a.add(rax, rcx)?;
        a.loop_(again)?;
        a.ret()
    }));
    out
}

fn exchanges() -> Vec<Case> {
    let mut out = Vec::new();
    for equal in [false, true] {
        for lock in [false, true] {
            out.push(case(
                format!("cmpxchg8b, equal {equal}, lock {lock}"),
                move |a, l| {
                    a.mov(rsi, l.data + 0x100)?;
                    if equal {
                        a.mov(dword_ptr(rsi + 8), eax)?;
                        a.mov(dword_ptr(rsi + 12), edx)?;
                    }
                    if lock {
                        a.db(&[0xf0])?;
                    }
                    a.db(&[0x0f, 0xc7, 0x4e, 0x08])?; // cmpxchg8b [rsi+8]
                    a.ret()
                },
            ));
        }
    }
    out.push(case("xadd where the source is in the address", |a, l| {
        a.mov(rsi, l.data + 0x100)?;
        a.xadd(qword_ptr(rsi), rsi)?;
        a.mov(rsi, l.data + 0x140)?;
        a.lock().xadd(qword_ptr(rsi), rsi)?;
        a.mov(rsi, l.data + 0x180)?;
        a.xchg(qword_ptr(rsi), rsi)?;
        a.mov(rsi, l.data + 0x1c0)?;
        a.xchg(dword_ptr(rsi), esi)?;
        a.ret()
    }));
    // A split lock over two cache lines.
    out.push(case("lock at an odd address", |a, l| {
        a.mov(rsi, l.data + 0x13d)?;
        a.lock().add(qword_ptr(rsi), rcx)?;
        a.lock().xadd(dword_ptr(rsi + 1), edx)?;
        a.xchg(word_ptr(rsi + 2), bx)?;
        a.ret()
    }));
    out
}

/// Shifts of two registers by counts whose result is defined (Intel SDM vol. 2B SHLD, SHRD).
fn double_shifts() -> Vec<Case> {
    let mut out = Vec::new();
    for n in [0u32, 1, 2, 7, 15, 16, 31, 32, 33, 48, 63, 64, 65, 0xff] {
        out.push(case(format!("shld, shrd by {n}"), move |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            let flags = |a: &mut A, at: i32| -> R {
                // CF, PF, ZF, SF; OF is defined for a count of 1.
                a.pushfq()?;
                a.pop(rax)?;
                a.and(eax, if n == 1 { 0x8c5 } else { 0xc5 })?;
                a.mov(qword_ptr(rsi + 0x40 + at), rax)?;
                a.mov(qword_ptr(rsp - 8), rax)
            };
            a.shld(r8, r9, n)?;
            flags(a, 0)?;
            a.shrd(r10, r11, n)?;
            flags(a, 8)?;
            a.shld(r12d, r13d, n)?;
            flags(a, 16)?;
            a.shrd(dword_ptr(rsi), r9d, n)?;
            flags(a, 24)?;
            a.mov(ecx, n)?;
            a.shld(qword_ptr(rsi + 8), r14, cl)?;
            flags(a, 32)?;
            a.shrd(r14d, r15d, cl)?;
            flags(a, 40)?;
            a.shld(ebx, r15d, cl)?;
            flags(a, 56)?;
            a.shrd(rdi, r14, cl)?;
            flags(a, 64)?;
            if n & 31 <= 16 {
                a.shld(bx, dx, n)?;
                a.shrd(word_ptr(rsi + 0x10), dx, cl)?;
                flags(a, 48)?;
                a.shld(dx, di, cl)?;
                a.shrd(di, bx, n)?;
                flags(a, 72)?;
            }
            a.cmp(rsi, rsi)?;
            a.ret()
        }));
    }
    out
}

/// Strings with a 67 prefix, which cuts rsi, rdi and rcx, from registers whose upper halves
/// aren't clear.
fn narrow_strings() -> Vec<Case> {
    let mut out = Vec::new();
    let ops: [(&str, u8); 5] = [
        ("movs", 0xa4),
        ("cmps", 0xa6),
        ("stos", 0xaa),
        ("lods", 0xac),
        ("scas", 0xae),
    ];
    for (name, op) in ops {
        for (size, prefix, wide) in [
            (1, None, 0),
            (2, Some(0x66), 1),
            (4, None, 1),
            (8, Some(0x48), 1),
        ] {
            for rep in [None, Some(0xf3), Some(0xf2)] {
                // (f2 is no repeat prefix of the others: undefined.)
                if rep == Some(0xf2) && !matches!(op, 0xa6 | 0xae) {
                    continue;
                }
                for count in [0u64, 1, 5] {
                    // (Of this processor's two kinds of core only one cuts rcx then.)
                    if op == 0xac && rep.is_some() && count == 0 {
                        continue;
                    }
                    for down in [false, true] {
                        let name = format!("67 {name} x{size}, rep {rep:x?} {count}, down {down}");
                        out.push(case(name, move |a, l| {
                            let high = 0x70_0000_0000u64;
                            a.mov(rsi, l.data + 0x100 + high)?;
                            a.mov(rdi, l.data + 0x200 + high)?;
                            a.mov(rcx, count + high)?;
                            if down {
                                a.std()?;
                            }
                            a.cmp(r14, r15)?;
                            let mut b = vec![0x67];
                            b.extend(rep);
                            b.extend(prefix);
                            b.push(op | wide);
                            a.db(&b)?;
                            a.ret()
                        }));
                    }
                }
            }
        }
    }
    out
}

fn others() -> Vec<Case> {
    vec![
        case("xlatb", |a, l| {
            a.mov(rbx, l.data + 0x100)?;
            a.xlatb()?;
            a.mov(cl, al)?;
            a.mov(rbx, l.data + 0x70_0000_0200)?;
            a.db(&[0x67, 0xd7])?;
            a.ret()
        }),
        case("fences, pause, endbr64, rdssp", |a, _| {
            a.lfence()?;
            a.mfence()?;
            a.sfence()?;
            a.pause()?;
            a.db(&[0xf3, 0x0f, 0x1e, 0xfa])?;
            a.db(&[0xf3, 0x48, 0x0f, 0x1e, 0xc8])?;
            a.ret()
        }),
        case("moffs", |a, l| {
            for (load, store) in [
                (&[0xa0][..], &[0xa2][..]),
                (&[0x66, 0xa1], &[0x66, 0xa3]),
                (&[0xa1], &[0xa3]),
                (&[0x48, 0xa1], &[0x48, 0xa3]),
            ] {
                a.db(load)?;
                a.db(&(l.data + 0x101).to_le_bytes())?;
                a.ror(rax, 9)?;
                a.db(store)?;
                a.db(&(l.data + 0x202).to_le_bytes())?;
                // With a 67 prefix the address is 4 bytes.
                a.db(&[0x67])?;
                a.db(load)?;
                a.db(&(l.data as u32 + 0x303).to_le_bytes())?;
                a.add(rcx, rax)?;
            }
            a.ret()
        }),
        case("each jcc, 32-bit distances", |a, _| {
            for cc in 0..16u8 {
                a.db(&[0x0f, 0x80 + cc, 7, 0, 0, 0])?; // over the lea
                a.db(&[0x48, 0x8d, 0x92])?; // lea rdx, [rdx + 1 << cc]
                a.db(&(1u32 << cc).to_le_bytes())?;
            }
            a.db(&[0xe9, 1, 0, 0, 0, 0xcc])?; // jmp over the int3
            a.ret()
        }),
        case("smsw", |a, _| {
            a.db(&[0x48, 0x0f, 0x01, 0xe0])?;
            a.mov(rbx, rax)?;
            a.db(&[0x66, 0x0f, 0x01, 0xe1])?;
            a.ret()
        }),
        case("retf", |a, l| {
            let mut to = a.create_label();
            a.push(0x33)?;
            a.lea(rax, qword_ptr(to))?;
            a.push(rax)?;
            a.db(&[0x48, 0xcb])?;
            a.int3()?;
            a.set_label(&mut to)?;
            a.mov(rbx, rsp)?;
            a.mov(eax, l.data as u32)?;
            a.ret()
        }),
        case("retf 8, 32 bits", |a, _| {
            let mut to = a.create_label();
            a.push(rcx)?;
            a.sub(rsp, 8)?;
            a.lea(rax, qword_ptr(to))?;
            a.mov(dword_ptr(rsp), eax)?;
            a.mov(dword_ptr(rsp + 4), 0x33)?;
            a.db(&[0xca, 8, 0])?;
            a.int3()?;
            a.set_label(&mut to)?;
            a.mov(rbx, rsp)?;
            a.ret()
        }),
        case("retf, 32 bits", |a, _| {
            let mut to = a.create_label();
            a.sub(rsp, 8)?;
            a.lea(rax, qword_ptr(to))?;
            a.mov(dword_ptr(rsp), eax)?;
            a.mov(dword_ptr(rsp + 4), 0x33)?;
            a.db(&[0xcb])?;
            a.int3()?;
            a.set_label(&mut to)?;
            a.ret()
        }),
        case("retf 8, 64 bits", |a, _| {
            let mut to = a.create_label();
            a.push(rcx)?;
            a.push(0x33)?;
            a.lea(rax, qword_ptr(to))?;
            a.push(rax)?;
            a.db(&[0x48, 0xca, 8, 0])?;
            a.int3()?;
            a.set_label(&mut to)?;
            a.mov(rbx, rsp)?;
            a.ret()
        }),
        case("66 before near branches is ignored", |a, _| {
            a.db(&[0x66, 0xe8, 6, 0, 0, 0])?; // call to the mov ebx
            a.db(&[0xb8, 7, 0, 0, 0, 0xc3])?; // mov eax, 7; ret
            a.db(&[0xbb, 9, 0, 0, 0])?; // mov ebx, 9
            a.db(&[0x31, 0xd2])?; // xor edx, edx
            a.db(&[0x66, 0x0f, 0x84, 1, 0, 0, 0, 0xcc])?; // je over the int3
            a.db(&[0x66, 0xeb, 1, 0xcc])?; // jmp over the int3
            a.db(&[0x66, 0xc3]) // ret
        }),
        case("code changed ahead of itself", |a, _| {
            let mut to = a.create_label();
            a.lea(rsi, qword_ptr(to))?;
            a.mov(byte_ptr(rsi + 1), 9)?;
            a.set_label(&mut to)?;
            a.mov(eax, 5)?;
            a.ret()
        }),
        case("a loop that changes itself", |a, _| {
            let mut again = a.create_label();
            a.lea(rsi, qword_ptr(again))?;
            a.mov(byte_ptr(rsi + 1), 0)?;
            a.xor(ebx, ebx)?;
            a.mov(ecx, 6)?;
            a.set_label(&mut again)?;
            a.mov(eax, 5)?;
            a.add(ebx, eax)?;
            a.inc(byte_ptr(rsi + 1))?;
            a.dec(ecx)?;
            a.jne(again)?;
            a.ret()
        }),
        case("a function changed between calls", |a, _| {
            let mut f = a.create_label();
            a.lea(rsi, qword_ptr(f))?;
            for n in 1..5u32 {
                a.mov(byte_ptr(rsi + 1), n)?;
                a.call(f)?;
                a.lea(rbx, qword_ptr(rax + rbx * 8))?;
            }
            a.ret()?;
            a.set_label(&mut f)?;
            a.mov(eax, 5)?;
            a.ret()
        }),
    ]
}

fn ours() -> Vec<Case> {
    [
        stack_forms(),
        flag_forms(),
        counted_jumps(),
        exchanges(),
        double_shifts(),
        narrow_strings(),
        others(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[test]
fn our_cases() {
    same(ours, 450);
}

/// What a comparison with the processor can't have: exceptions (`traps_go_to_the_hook`), what
/// stops the run (`what_is_missing_stops_the_run_by_name`), Windows' selectors
/// (`the_processor_it_shows`), and returns to 16-bit addresses (`bad_addresses_stop_the_run`).
const NO_CASE: [&str; 33] = [
    "Insb_m8_DX",
    "Insw_m16_DX",
    "Insd_m32_DX",
    "Outsb_DX_m8",
    "Outsw_DX_m16",
    "Outsd_DX_m32",
    "Mov_rm16_Sreg",
    "Mov_r32m16_Sreg",
    "Mov_r64m16_Sreg",
    "Mov_Sreg_rm16",
    "Mov_Sreg_r32m16",
    "Mov_Sreg_r64m16",
    "Retfw_imm16",
    "Retfw",
    "Iretw",
    "Iretd",
    "Iretq",
    "Cli",
    "Sti",
    "Call_m1616",
    "Call_m1632",
    "Call_m1664",
    "Jmp_m1616",
    "Jmp_m1632",
    "Jmp_m1664",
    "Pushw_FS",
    "Pushq_FS",
    "Popw_FS",
    "Popq_FS",
    "Pushw_GS",
    "Pushq_GS",
    "Popw_GS",
    "Popq_GS",
];

/// Every form of the integer instructions is in a case above, but for `NO_CASE`.
#[test]
fn each_form_has_a_case() {
    let l = lay();
    let mut run = BTreeSet::new();
    for cases in [flow::all(), locked(), every_form(), ours()] {
        for cases in cases.chunks(200) {
            let built = assemble(cases, &l);
            run.extend(
                built
                    .iter()
                    .flat_map(|b| &b.instrs)
                    .map(|i| i.code() as u32),
            );
        }
    }
    let missing: Vec<String> = Code::values()
        .filter(|&code| {
            let info = code.op_code();
            info.is_instruction()
                && info.mode64()
                && info.intel_decoder64()
                && info.encoding() == EncodingKind::Legacy
                && integer(code)
                && !run.contains(&(code as u32))
        })
        .map(|code| format!("{code:?}"))
        .collect();
    assert_eq!(missing, NO_CASE);
}

/// gs adds `gs_base`, which the host's hasn't: there the same access is to the address itself.
#[test]
fn gs_adds_its_base() {
    type Build = fn(&mut A, &Lay, bool) -> R;
    let forms: [(&str, Build); 9] = [
        ("moves", |a, l, seg| {
            let at = |n: u64| {
                if seg {
                    qword_ptr(n).gs()
                } else {
                    qword_ptr(l.data + GS + n)
                }
            };
            a.mov(rax, at(0x30))?;
            a.mov(at(0x38), rcx)?;
            a.add(rdx, at(0x40))?;
            a.push(at(0x48))?;
            a.pop(at(0x50))?;
            a.movzx(
                ebx,
                if seg {
                    byte_ptr(0x59).gs()
                } else {
                    byte_ptr(l.data + GS + 0x59)
                },
            )
        }),
        // lea leaves it out, and so does the 67 prefix's cut.
        ("lea, 32-bit address", |a, l, seg| {
            a.mov(
                rsi,
                if seg {
                    0x70_0000_0010
                } else {
                    l.data + GS + 0x10
                },
            )?;
            match seg {
                true => {
                    a.db(&[0x65, 0x48, 0x8d, 0x46, 0x20])?; // lea rax, gs:[rsi+0x20]
                    a.lea(rax, qword_ptr(rax + (l.data + GS) as i32))?;
                    a.mov(rcx, 0x70_0000_0000u64)?;
                    a.sub(rax, rcx)?;
                    a.mov(rdx, qword_ptr(esi + 0x20).gs())?;
                }
                false => {
                    a.lea(rax, qword_ptr(rsi + 0x20))?;
                    a.mov(rdx, qword_ptr(rsi + 0x20))?;
                }
            }
            a.xor(ecx, ecx)?;
            a.mov(esi, 0)
        }),
        ("locked", |a, l, seg| {
            let at = |n: u64| {
                if seg {
                    qword_ptr(n).gs()
                } else {
                    qword_ptr(l.data + GS + n)
                }
            };
            a.lock().add(at(0x30), rcx)?;
            a.lock().xadd(at(0x38), rdx)?;
            a.xchg(at(0x40), rbx)?;
            a.lock().bts(at(0x48), 5)?;
            a.mov(eax, -9)?;
            a.bt(
                if seg {
                    dword_ptr(0x50).gs()
                } else {
                    dword_ptr(l.data + GS + 0x50)
                },
                eax,
            )?;
            a.setb(al)
        }),
        ("lods", |a, l, seg| string_from(a, l, seg, &[0xac])),
        ("rep movsb", |a, l, seg| {
            string_from(a, l, seg, &[0xf3, 0xa4])
        }),
        ("movsq", |a, l, seg| string_from(a, l, seg, &[0x48, 0xa5])),
        ("repe cmpsb", |a, l, seg| {
            string_from(a, l, seg, &[0xf3, 0xa6])
        }),
        ("rep movsd, 32-bit address", |a, l, seg| {
            string_from(a, l, seg, &[0x67, 0xf3, 0xa5])
        }),
        ("xlatb", |a, l, seg| {
            a.mov(rbx, if seg { 0x20 } else { l.data + GS + 0x20 })?;
            match seg {
                true => a.db(&[0x65, 0xd7])?,
                false => a.xlatb()?,
            }
            a.xor(ebx, ebx)
        }),
    ];
    let pairs = forms.map(|(name, build)| {
        let one = |seg| {
            case(name, move |a, l| {
                build(a, l, seg)?;
                a.ret()
            })
        };
        (one(false), one(true))
    });
    assert_eq!(compare(pairs.into()), 9);
}

/// A string instruction from the gs segment, or from the same bytes without it.
fn string_from(a: &mut A, l: &Lay, seg: bool, code: &[u8]) -> R {
    a.mov(rsi, if seg { 0x20 } else { l.data + GS + 0x20 })?;
    a.mov(rdi, l.data + 0x100)?;
    a.mov(ecx, 9)?;
    if seg {
        a.db(&[0x65])?;
    }
    a.db(code)?;
    if seg {
        a.lea(rsi, qword_ptr(rsi + (l.data + GS) as i32))?;
    }
    Ok(())
}

/// Intel SDM vol. 2A BSF and BSR: with an f3 prefix, which they ignore on a processor whose
/// cpuid doesn't report tzcnt and lzcnt.
#[test]
fn tzcnt_and_lzcnt_are_bsf_and_bsr() {
    let one = |prefix: bool| {
        case("bsf, bsr", move |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            for code in [
                &[0x48, 0x0f, 0xbc, 0xc1][..], // rax, rcx
                &[0x0f, 0xbd, 0xda],           // ebx, edx
                &[0x4c, 0x0f, 0xbd, 0x06],     // r8, [rsi]
                &[0x44, 0x0f, 0xbc, 0xc9],     // r9d, ecx
            ] {
                if prefix {
                    a.db(&[0xf3])?;
                }
                a.db(code)?;
                a.setz(dil)?;
                a.lea(r11, qword_ptr(rdi + r11 * 2))?;
            }
            a.xor(ecx, ecx)?;
            a.ret()
        })
    };
    assert_eq!(compare(vec![(one(false), one(true))]), 1);
}

// ---- By hand.

fn message(e: Box<dyn std::any::Any + Send>) -> String {
    match e.downcast::<String>() {
        Ok(s) => *s,
        Err(e) => e
            .downcast_ref::<&str>()
            .map_or(String::new(), |s| s.to_string()),
    }
}

/// `case` in the interpreter, from the first input: how its run ended, if not by its return.
fn run_one(guest: &mut Guest, case: Case) -> (Built, Option<String>) {
    let l = guest.lay;
    let (state, mem) = inputs(&l).swap_remove(0);
    let b = assemble(&[case], &l).swap_remove(0);
    let run = std::panic::AssertUnwindSafe(|| {
        guest.run(&b, &state, &mem);
    });
    let end = std::panic::catch_unwind(run).err().map(message);
    (b, end)
}

/// Each case ends the run with a message that has the text.
fn all_stop(cases: Vec<(Case, &str)>) {
    let l = lay();
    let mut guest = Guest::new(&l, &[]);
    let mut wrong = Vec::new();
    for (case, want) in cases {
        let (b, end) = run_one(&mut guest, case);
        if !end.as_ref().is_some_and(|m| m.contains(want)) {
            wrong.push(format!("{}: wanted \"{want}\", got {end:?}", b.name));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Code that isn't run says its name, or AVX (which the decoder doesn't know).
#[test]
fn what_is_missing_stops_the_run_by_name() {
    let bytes = |code: &'static [u8], name: &'static str| {
        let build = move |a: &mut A, l: &Lay| {
            a.mov(rsi, l.data)?;
            a.db(code)?;
            a.ret()
        };
        (case(name, build), name)
    };
    all_stop(vec![
        bytes(&[0x66, 0x0f, 0x38, 0x00, 0xc1], "Pshufb"),
        bytes(&[0xf3, 0x48, 0x0f, 0xb8, 0xc1], "Popcnt"),
        bytes(&[0x0f, 0x38, 0xf0, 0x06], "Movbe"),
        bytes(&[0xf2, 0x0f, 0xf0, 0x06], "Lddqu"),
        bytes(&[0x0f, 0x01, 0xf9], "Rdtscp"),
        bytes(&[0x0f, 0x01, 0xd0], "Xgetbv"),
        bytes(&[0x48, 0x0f, 0xc7, 0x0e], "Cmpxchg16b"),
        bytes(&[0xf0, 0x48, 0x0f, 0xc7, 0x0e], "Cmpxchg16b"),
        bytes(&[0x0f, 0x05], "Syscall"),
        bytes(&[0x48, 0xcf], "Iret"),
        bytes(&[0xcf], "Iret"),
        bytes(&[0x66, 0xcf], "Iret"),
        bytes(&[0x0f, 0xb4, 0x06], "Lfs"),
        bytes(&[0xff, 0x1e], "Call"),
        bytes(&[0x66, 0xff, 0x1e], "Call"),
        bytes(&[0x48, 0xff, 0x1e], "Call"),
        bytes(&[0xff, 0x2e], "Jmp"),
        bytes(&[0x66, 0xff, 0x2e], "Jmp"),
        bytes(&[0x48, 0xff, 0x2e], "Jmp"),
        bytes(&[0x64, 0x48, 0x8b, 0x06], "an access through fs"),
        bytes(&[0x31, 0xc0, 0x8e, 0xd8], "its destination"),
        // push 0x100; popfq
        bytes(&[0x68, 0, 1, 0, 0, 0x9d], "the trap flag"),
        bytes(&[0xb9, 7, 0, 0, 0, 0xcd, 0x29], "__fastfail(7)"),
        bytes(&[0xcd, 0x2e], "access violation"),
    ]);
    // (assemble can't decode a vex prefix: the bytes go in over a nop.)
    let l = lay();
    let mut guest = Guest::new(&l, &[]);
    let (state, mem) = inputs(&l).swap_remove(0);
    guest.put(&state, &mem);
    let at = l.base as usize;
    guest.ctx.memory.bytes[at..at + 4].copy_from_slice(&[0xc5, 0xf0, 0x58, 0xc2]);
    let run = std::panic::AssertUnwindSafe(|| run64(&mut guest.ctx, at as u32));
    let end = message(std::panic::catch_unwind(run).unwrap_err());
    assert!(
        end.contains("AVX") && end.contains(&format!("{at:#x}")),
        "{end}"
    );
}

/// Windows maps nothing in the first 64 KB, and guest memory ends where it ends: an address is
/// taken in all of its 64 bits (Intel SDM vol. 1 3.3.7), not cut to the guest's 32.
#[test]
fn bad_addresses_stop_the_run() {
    let l = lay();
    let end = l.base + REGION;
    let mut texts = Vec::new();
    let mut cases = Vec::new();
    let mut add = |name: &str, want: String, build: Box<dyn Fn(&mut A) -> R>| {
        cases.push(case(name, move |a, _| {
            build(a)?;
            a.ret()
        }));
        texts.push(want);
    };
    let read = |at: u64| format!("read of {at:#x}");
    let write = |at: u64| format!("write to {at:#x}");
    let load = |at: u64| -> Box<dyn Fn(&mut A) -> R> {
        Box::new(move |a| {
            a.mov(rbx, at)?;
            a.mov(ecx, dword_ptr(rbx))
        })
    };
    for at in [
        0,
        0xffff,
        end - 3,
        end,
        l.data + (1 << 32),
        u64::MAX - 7,
        1 << 47,
    ] {
        add("a load", read(at), load(at));
    }
    add(
        "a store",
        write(1 << 32),
        Box::new(|a| {
            a.mov(rbx, 1u64 << 32)?;
            a.mov(byte_ptr(rbx), al)
        }),
    );
    add(
        "a read-modify-write",
        read(8),
        Box::new(|a| {
            a.xor(ebx, ebx)?;
            a.add(dword_ptr(rbx + 8), 1)
        }),
    );
    add(
        "a locked one",
        write(8),
        Box::new(|a| {
            a.xor(ebx, ebx)?;
            a.lock().add(dword_ptr(rbx + 8), 1)
        }),
    );
    add(
        "a bit string",
        read(end),
        Box::new(move |a| {
            a.mov(rbx, end - 0x100)?;
            a.mov(ecx, 0x800)?;
            a.bt(dword_ptr(rbx), ecx)
        }),
    );
    add(
        "a push",
        write(0xfff8),
        Box::new(|a| {
            a.mov(esp, 0x1_0000)?;
            a.push(rax)
        }),
    );
    add(
        "a call",
        write(0xfff8),
        Box::new(|a| {
            a.mov(esp, 0x1_0000)?;
            a.db(&[0xe8, 0, 0, 0, 0])
        }),
    );
    add(
        "a pop",
        read(end - 4),
        Box::new(move |a| {
            a.mov(rsp, end - 4)?;
            a.pop(rax)
        }),
    );
    let code = |at: u64| format!("no code at {at:#x}");
    let jump = |at: u64| -> Box<dyn Fn(&mut A) -> R> {
        Box::new(move |a| {
            a.mov(rbx, at)?;
            a.jmp(rbx)
        })
    };
    for at in [0, l.data, l.base + (1 << 32)] {
        add("a jump", code(at), jump(at));
        add(
            "a call",
            code(at),
            Box::new(move |a| {
                a.mov(rbx, at)?;
                a.call(rbx)
            }),
        );
        add(
            "a ret",
            code(at),
            Box::new(move |a| {
                a.mov(rbx, at)?;
                a.push(rbx)?;
                a.ret()
            }),
        );
    }
    for ret in [&[0x66, 0xcb][..], &[0x66, 0xca, 8, 0]] {
        add(
            "a far ret, 16 bits",
            code(0x4321),
            Box::new(move |a| {
                a.db(&[0x66, 0x6a, 0x33, 0x66, 0x68, 0x21, 0x43])?;
                a.db(ret)
            }),
        );
    }
    all_stop(
        cases
            .into_iter()
            .zip(texts.iter().map(|s| s.as_str()))
            .collect(),
    );

    let mut guest = Guest::new(&l, &[]);
    let mut run = |name: &str, build: Box<dyn Fn(&mut A) -> R>| {
        let (_, end) = run_one(
            &mut guest,
            case(name, move |a, _| {
                build(a)?;
                a.ret()
            }),
        );
        let r = &guest.ctx.cpu64.regs;
        (end, [r.rcx, r.rsi, r.rdi, r.rsp])
    };
    // The last bytes, the first ones, and an address that wraps round 2^64 onto them.
    for at in [end - 4, 0x1_0000] {
        assert_eq!(run("in reach", load(at)).0, None, "{at:#x}");
    }
    let wraps = run(
        "wraps",
        Box::new(move |a| {
            a.mov(rbx, end - 4)?;
            a.mov(rcx, 1u64 << 61)?;
            a.mov(ecx, dword_ptr(rbx + rcx * 8))
        }),
    );
    assert_eq!(wraps.0, None);

    // A string stops at the element that faults, with the registers at it.
    let (stop, regs) = run(
        "rep movsb",
        Box::new(move |a| {
            a.mov(rsi, l.data)?;
            a.mov(rdi, end - 4)?;
            a.mov(ecx, 16)?;
            a.rep().movsb()
        }),
    );
    assert!(stop.is_some_and(|s| s.contains(&write(end))));
    assert_eq!(regs[..3], [12, l.data + 4, end]);
    let (stop, regs) = run(
        "rep stosq down",
        Box::new(|a| {
            a.mov(edi, 0x1_0010)?;
            a.mov(ecx, 10)?;
            a.std()?;
            a.rep().stosq()
        }),
    );
    assert!(stop.is_some_and(|s| s.contains(&write(0x1_0008 - 0x10))));
    assert_eq!((regs[0], regs[2]), (7, 0xfff8));
    // 2^62 elements of 4 bytes: 2^64 bytes, which is not none.
    let (stop, regs) = run(
        "rep movsd",
        Box::new(move |a| {
            a.mov(rsi, l.data)?;
            a.mov(rdi, end - 8)?;
            a.mov(rcx, 1u64 << 62)?;
            a.rep().movsd()
        }),
    );
    assert!(stop.is_some_and(|s| s.contains(&write(end))));
    assert_eq!(regs[..3], [(1 << 62) - 2, l.data + 8, end]);
    // strlen's: the count is no length.
    let (stop, _) = run(
        "repne scasb",
        Box::new(move |a| {
            a.mov(rdi, l.data)?;
            a.mov(byte_ptr(rdi + 0x55), 0)?;
            a.xor(eax, eax)?;
            a.mov(rcx, -1i64)?;
            a.repne().scasb()
        }),
    );
    assert_eq!(stop, None);
}

type Regs = [u64; 16];

thread_local! {
    static SEEN: Cell<Option<(u32, u32, Regs)>> = const { Cell::new(None) };
}

/// What a trap's hook sees and that the run goes on where it says. The codes are winnt.h's; the
/// address is the instruction's, and the registers are those before it.
#[test]
fn traps_go_to_the_hook() {
    edge::ensure_trap_hook();
    fn hook(ctx: &mut Context, code: u32, ip: u32) -> Option<u32> {
        SEEN.set(Some((code, ip, gprs(ctx).map(|r| *r))));
        // Resume after the instruction, whose length is the only one here with this address.
        Some(RESUME.get())
    }
    thread_local! {
        static RESUME: Cell<u32> = const { Cell::new(0) };
    }
    let mut all: Vec<(Case, Mnemonic, u32)> = Vec::new();
    for (c, m) in edge::faulting() {
        let code = match c.name.contains("zero") {
            true => 0xc000_0094,
            false => 0xc000_0095,
        };
        all.push((c, m, code));
    }
    let bytes = |code: &'static [u8]| {
        case(format!("{code:02x?}"), move |a, _| {
            a.db(code)?;
            a.ret()
        })
    };
    use Mnemonic::*;
    // A nop until it is run (`assemble` takes only valid instructions).
    const LOCKED: u8 = 0x90;
    for (code, m, status) in [
        (&[0xcc][..], Int3, 0x8000_0003),
        (&[0xf1], Int1, 0x8000_0004),
        (&[0x0f, 0x0b], Ud2, 0xc000_001d),
        (&[0x0f, 0xb9, 0xc1], Ud1, 0xc000_001d),
        // The first byte becomes a lock: on a register, on a load and on a compare.
        (&[LOCKED, 0x01, 0xc8], Add, 0xc000_001d),
        (&[LOCKED, 0x8b, 0x06], Mov, 0xc000_001d),
        (&[LOCKED, 0x39, 0x06], Cmp, 0xc000_001d),
        (&[0xf4], Hlt, 0xc000_0096),
        (&[0xfa], Cli, 0xc000_0096),
        (&[0xfb], Sti, 0xc000_0096),
        (&[0xec], In, 0xc000_0096),
        (&[0xee], Out, 0xc000_0096),
        (&[0x6c], Insb, 0xc000_0096),
        (&[0x66, 0x6d], Insw, 0xc000_0096),
        (&[0xf3, 0x6d], Insd, 0xc000_0096),
        (&[0x6e], Outsb, 0xc000_0096),
        (&[0x66, 0x6f], Outsw, 0xc000_0096),
        (&[0xf3, 0x6f], Outsd, 0xc000_0096),
    ] {
        all.push((bytes(code), m, status));
    }
    let l = lay();
    let mut guest = Guest::new(&l, &[]);
    let (state, mem) = inputs(&l).swap_remove(0);
    for (c, m, code) in all {
        let mut b = assemble(&[c], &l).swap_remove(0);
        let i = b.instrs.iter().find(|i| i.mnemonic() == m).unwrap();
        RESUME.set(i.next_ip32());
        let (mut ip, mut name) = (i.ip32(), format!("{m:?}"));
        if b.bytes[0] == LOCKED {
            b.bytes[0] = 0xf0;
            (ip, name) = (b.start, format!("{INVALID:?}"));
        }
        SEEN.set(None);
        edge::TRAP_HANDLER.set(Some(hook));
        let (end, after) = guest.run(&b, &state, &mem);
        edge::TRAP_HANDLER.set(None);
        let seen = SEEN.get().unwrap_or_else(|| panic!("{}: no trap", b.name));
        assert_eq!((seen.0, seen.1), (code, ip), "{}", b.name);
        // Nothing came after it but the ret, and it changed nothing itself.
        let mut before = end.gpr;
        before[4] -= 8;
        assert_eq!(seen.2, before, "{}", b.name);
        assert_eq!(after.data, mem.data, "{}", b.name);
        // Without a handler the run ends there.
        let run = std::panic::AssertUnwindSafe(|| {
            guest.run(&b, &state, &mem);
        });
        let end = message(std::panic::catch_unwind(run).unwrap_err());
        let want = [format!("{code:#x}"), format!("{ip:#x}"), name];
        assert!(want.iter().all(|w| end.contains(w)), "{}: {end}", b.name);
    }
}

/// Threads that each count with every kind of locked instruction lose no count.
#[test]
fn locked_instructions_are_atomic() {
    const EACH: u32 = 20_000;
    let l = lay();
    let count = case("counts", |a, l| {
        let mut again = a.create_label();
        a.mov(rsi, l.data)?;
        a.mov(edi, EACH)?;
        a.set_label(&mut again)?;
        a.lock().inc(byte_ptr(rsi))?;
        a.lock().add(word_ptr(rsi + 8), 3)?;
        a.lock().sub(dword_ptr(rsi + 16), 1)?;
        a.mov(ecx, 5)?;
        a.lock().xadd(qword_ptr(rsi + 24), rcx)?;
        // cmpxchg and cmpxchg8b in a loop.
        let mut retry = a.create_label();
        a.set_label(&mut retry)?;
        a.mov(rax, qword_ptr(rsi + 32))?;
        a.lea(rcx, qword_ptr(rax + 7))?;
        a.lock().cmpxchg(qword_ptr(rsi + 32), rcx)?;
        a.jne(retry)?;
        let mut retry = a.create_label();
        a.mov(eax, dword_ptr(rsi + 40))?;
        a.mov(edx, dword_ptr(rsi + 44))?;
        a.set_label(&mut retry)?;
        a.mov(ebx, eax)?;
        a.mov(ecx, edx)?;
        a.sub(ebx, 1)?;
        a.sbb(ecx, 0)?;
        a.db(&[0xf0, 0x0f, 0xc7, 0x4e, 40])?;
        a.jne(retry)?;
        // Plain counts under a lock taken with xchg, and with bts and btr.
        let mut wait = a.create_label();
        let mut free = a.create_label();
        a.set_label(&mut wait)?;
        a.mov(eax, 1)?;
        a.xchg(dword_ptr(rsi + 48), eax)?;
        a.test(eax, eax)?;
        a.je(free)?;
        a.pause()?;
        a.jmp(wait)?;
        a.set_label(&mut free)?;
        a.inc(qword_ptr(rsi + 56))?;
        a.mov(dword_ptr(rsi + 48), 0)?;
        let mut wait = a.create_label();
        a.set_label(&mut wait)?;
        a.lock().bts(dword_ptr(rsi + 64), 9)?;
        a.jb(wait)?;
        a.inc(qword_ptr(rsi + 72))?;
        a.lock().btr(dword_ptr(rsi + 64), 9)?;
        a.dec(edi)?;
        a.jne(again)?;
        a.ret()
    });
    let b = assemble(&[count], &l).swap_remove(0);
    let mut first = Guest::new(&l, &[]);
    let (mut state, mut mem) = inputs(&l).swap_remove(0);
    mem.data.fill(0);
    first.put(&state, &mem);
    first.put_code(&b);
    std::thread::scope(|s| {
        for t in 0..4u64 {
            let mut guest = Guest {
                ctx: Context::new(
                    CPU {
                        long_mode: true,
                        ..CPU::default()
                    },
                    0,
                    0,
                    first.ctx.memory.unsafe_clone(),
                    CodeMap::EMPTY,
                    CodeMap::EMPTY,
                ),
                lay: l,
            };
            state.gpr[4] = l.top - 0x100 * t;
            guest.ctx.memory.write::<u64>(state.gpr[4] as u32, l.done);
            for (to, v) in gprs(&mut guest.ctx).into_iter().zip(state.gpr) {
                *to = v;
            }
            let start = b.start;
            s.spawn(move || assert_eq!(run64(&mut guest.ctx, start) as u64, l.done));
        }
    });
    let n = 4 * EACH as u64;
    let at = |off: u64| first.ctx.memory.read::<u64>((l.data + off) as u32);
    assert_eq!(at(0), n & 0xff);
    assert_eq!(at(8), 3 * n & 0xffff);
    assert_eq!(at(16), (n as u32).wrapping_neg() as u64);
    assert_eq!((at(24), at(32)), (5 * n, 7 * n));
    assert_eq!(at(40), n.wrapping_neg());
    assert_eq!((at(48), at(56), at(64), at(72)), (0, n, 0, n));
}

const BUILTIN_AT: u32 = 0x7ff0_1000;

/// Our function: 1 for 0, else what the program's own at rdx makes of the number, and 100.
fn calls_back(ctx: &mut Context) -> Cont {
    assert_eq!(ctx.pop64(), runtime::RETURN_FROM_X86_ADDR32 as u64);
    let (n, f) = (ctx.cpu64.regs.rcx, ctx.cpu64.regs.rdx as u32);
    ctx.cpu64.regs.rax = 1;
    if n != 0 {
        let f = ctx.indirect32(f);
        let saved = ctx.cpu64.regs.rsp;
        ctx.call_x64(f, &[n]);
        ctx.cpu64.regs.rsp = saved;
        ctx.cpu64.regs.rax += 100;
    }
    Cont(Context::return_from_x86, 0)
}

/// f(n) = 2 g(n - 1) + n and g(n) = f(n) + 100, g(0) = 1, with g ours: a callback in a callback.
#[test]
fn a_callback_in_a_callback() {
    let l = lay();
    // indirect32 takes 64-bit code that isn't translated only with an engine for it, which would
    // be the other tests' too. So f, 16 bytes into the case, is a function that is interpreted.
    let mut guest = Guest::new(&l, &[(l.base as u32 + 16, run64 as FuncFn)]);
    guest.ctx.blocks = CodeMap::made(&[
        (BUILTIN_AT, calls_back as ContFn),
        (
            runtime::RETURN_FROM_X86_ADDR32,
            Context::return_from_x86 as ContFn,
        ),
    ]);
    let program = |a: &mut A, l: &Lay| {
        let (mut f, mut thunk) = (a.create_label(), a.create_label());
        let mut main = a.create_label();
        a.jmp(main)?;
        a.db(&[0xcc; 14])?;
        a.set_label(&mut f)?;
        a.push(rbx)?;
        a.sub(rsp, 0x20)?;
        a.mov(rbx, rcx)?;
        a.lea(rdx, qword_ptr(f))?;
        a.dec(ecx)?;
        a.call(qword_ptr(l.data))?;
        a.lea(rax, qword_ptr(rbx + rax * 2))?;
        a.add(rsp, 0x20)?;
        a.pop(rbx)?;
        a.ret()?;
        a.set_label(&mut main)?;
        a.mov(rax, BUILTIN_AT as u64)?;
        a.mov(qword_ptr(l.data), rax)?;
        a.mov(rbx, 0x1234u64)?;
        a.lea(rdx, qword_ptr(f))?;
        a.mov(ecx, 3)?;
        a.sub(rsp, 0x28)?;
        // Through an import thunk, whose jump leads to our function.
        a.call(thunk)?;
        a.add(rsp, 0x28)?;
        a.ret()?;
        a.set_label(&mut thunk)?;
        a.jmp(qword_ptr(l.data))
    };
    let (_, end) = run_one(&mut guest, case("callbacks", program));
    assert_eq!(end, None);
    let mut g = 1;
    for n in 1..=3 {
        g = 2 * g + n + 100;
    }
    let r = &guest.ctx.cpu64.regs;
    assert_eq!((r.rax, r.rbx, r.rsp), (g, 0x1234, l.top + 8));
}

thread_local! {
    static TRANSLATED: Cell<u32> = const { Cell::new(0) };
}

/// A translated function: rax = 3 rcx, and a return.
fn translated(ctx: &mut Context, _entry: u32) -> u32 {
    TRANSLATED.set(TRANSLATED.get() + 1);
    ctx.cpu64.regs.rax = ctx.cpu64.regs.rcx * 3;
    ctx.pop64() as u32
}

/// Translated code is entered by a call, and by a jump only where it reads no flag set before.
#[test]
fn translated_code_is_entered() {
    let l = lay();
    let plain = l.base + 0x7_0000;
    let reads_flags = plain + 0x100;
    let funcs = [
        (plain as u32, translated as FuncFn),
        (reads_flags as u32, translated as FuncFn),
    ];
    for (at, jump, want, entered) in [
        (plain, false, 15 + 5, 1),
        (plain, true, 15 + 5, 1),
        (reads_flags, false, 15 + 5, 1),
        // Interpreted: 1 with the carry the case sets.
        (reads_flags, true, 1 + 5, 0),
    ] {
        let mut guest = Guest::new(&l, &funcs);
        let m = &mut guest.ctx.memory.bytes;
        // mov eax, 2; ret, and setb al; movzx eax, al; ret
        m[plain as usize..][..6].copy_from_slice(&[0xb8, 2, 0, 0, 0, 0xc3]);
        let code = [0x0f, 0x92, 0xc0, 0x0f, 0xb6, 0xc0, 0xc3];
        m[reads_flags as usize..][..7].copy_from_slice(&code);
        TRANSLATED.set(0);
        let program = move |a: &mut A, _: &Lay| {
            let mut f = a.create_label();
            a.mov(rbx, at)?;
            a.mov(ecx, 5)?;
            a.stc()?;
            match jump {
                true => a.call(f)?,
                false => a.call(rbx)?,
            }
            a.add(rax, rcx)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.jmp(rbx)
        };
        let (_, end) = run_one(&mut guest, case("translated", program));
        assert_eq!(end, None);
        let got = (guest.ctx.cpu64.regs.rax, TRANSLATED.get());
        assert_eq!(got, (want, entered), "{at:#x}, jump {jump}");
    }
}

/// A thread that is to end does so in a loop without a call.
#[test]
fn a_loop_is_left_by_a_thread_that_ends() {
    let l = lay();
    let mut guest = Guest::new(&l, &[]);
    let b = assemble(&[case("forever", |a, _| a.db(&[0xeb, 0xfe]))], &l).swap_remove(0);
    let (state, mem) = inputs(&l).swap_remove(0);
    guest.put(&state, &mem);
    guest.put_code(&b);
    let ask = runtime::interrupt::ATTN_TERMINATE;
    guest
        .ctx
        .attention
        .store(ask, std::sync::atomic::Ordering::Release);
    assert_eq!(run64(&mut guest.ctx, b.start), b.start);
    assert!(guest.ctx.terminating && guest.ctx.unwinding);
}

/// What the program is told of the processor: SSE2 and no more (`cpuid64`), a clock that goes
/// forward, and the selectors of a 64-bit Windows thread (winnt.h CONTEXT's SegCs...).
#[test]
fn the_processor_it_shows() {
    let l = lay();
    let mut guest = Guest::new(&l, &[]);
    let (_, end) = run_one(
        &mut guest,
        case("processor", |a, l| {
            a.rdtsc()?;
            a.shl(rdx, 32)?;
            a.or(rax, rdx)?;
            a.mov(r8, rax)?;
            a.rdtsc()?;
            a.shl(rdx, 32)?;
            a.or(rax, rdx)?;
            a.cmp(rax, r8)?;
            a.setae(r8b)?;
            a.movzx(r8, r8b)?;
            a.mov(eax, 1)?;
            a.cpuid()?;
            a.mov(r9, rcx)?;
            a.mov(r10, rdx)?;
            a.mov(eax, cs)?;
            a.mov(ebx, ds)?;
            a.mov(ecx, ss)?;
            a.mov(edx, fs)?;
            a.mov(esi, gs)?;
            a.mov(ds, ebx)?;
            // The other forms, each into the low half of a register or of the stack.
            a.mov(r11, rsp)?;
            a.mov(rdi, -1i64)?;
            a.mov(di, fs)?;
            a.db(&[0x48, 0x8c, 0xe5])?; // mov rbp, fs
            a.mov(word_ptr(rsi + l.data as i32), gs)?;
            a.mov(ds, word_ptr(rsi + l.data as i32))?;
            a.db(&[0x48, 0x8e, 0xdb])?; // mov ds, rbx
            a.mov(ds, bx)?;
            a.push(fs)?;
            a.pop(r12)?;
            a.push(fs)?;
            a.pop(fs)?;
            a.push(gs)?;
            a.pop(gs)?;
            a.db(&[0x66, 0x0f, 0xa0])?; // push fs, 16 bits
            a.db(&[0x66, 0x0f, 0xa8])?; // push gs, 16 bits
            a.mov(r13d, dword_ptr(rsp))?;
            a.db(&[0x66, 0x0f, 0xa9])?; // pop gs, 16 bits
            a.db(&[0x66, 0x0f, 0xa1])?; // pop fs, 16 bits
            a.sub(r11, rsp)?;
            a.ret()
        }),
    );
    assert_eq!(end, None);
    let r = &guest.ctx.cpu64.regs;
    assert_eq!(r.r8, 1);
    // SSE3 to AVX are in ecx; MMX, FXSR, SSE and SSE2 are bits 23 to 26 of edx.
    assert_eq!((r.r9 & 0x1018_0201, r.r10 >> 23 & 15), (0, 15));
    assert_eq!(
        [r.rax, r.rbx, r.rcx, r.rdx, r.rsi],
        [0x33, 0x2b, 0x2b, 0x53, 0x2b]
    );
    assert_eq!(
        [r.rdi, r.rbp, r.r12, r.r13, r.r11],
        [0xffff_ffff_ffff_0053, 0x53, 0x53, 0x53_002b, 0]
    );
}
