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
    tests_long_lock as lock, tests_long_x87 as x87,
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
pub(crate) const REGION: u64 = 1 << 20;
/// `Regs64::gs_base`, from the data (as tests_long_hw.rs has it).
pub(crate) const GS: u64 = 0x800;

pub(crate) struct Guest {
    ctx: Context,
    lay: Lay,
}

impl Guest {
    /// `funcs`: what is translated.
    pub(crate) fn new(lay: &Lay, funcs: &[(u32, FuncFn)]) -> Guest {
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
        ctx.cpu.fpu.init();
        ctx.cpu.mxcsr = 0x1f80;
        for (to, v) in mms(ctx).into_iter().zip(state.mm) {
            *to = runtime::m64(v);
        }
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
            mm: mms(ctx).map(|m| runtime::m64_to_u64(*m)),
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

fn mms(ctx: &mut Context) -> [&mut runtime::M64; 8] {
    let m = &mut ctx.cpu.mmx;
    [
        &mut m.mm0, &mut m.mm1, &mut m.mm2, &mut m.mm3, &mut m.mm4, &mut m.mm5, &mut m.mm6,
        &mut m.mm7,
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
    // Not after x87 code: the processor's mm registers are the low 64 bits of its st registers,
    // and ours aren't, so an st register written shows in the host's alone.
    for (n, (h, o)) in host.0.mm.iter().zip(&ours.0.mm).enumerate() {
        if h != o && !b.x87 {
            out.push(format!("mm{n}: host {h:#x}, ours {o:#x}"));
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

/// Run each pair's first case on the host and its second in the interpreter, from every input.
/// The number compared.
pub(crate) fn compare(pairs: Vec<(Case, Case)>) -> usize {
    let l = lay();
    let (host, ours): (Vec<Case>, Vec<Case>) = pairs.into_iter().unzip();
    let inputs = flagged(&l);
    let mut guest = Guest::new(&l, &[]);
    let (mut wrong, mut count) = (Vec::new(), 0);
    // (Two hundred at a time: the layout has room for 512 KB of code.)
    for (host, ours) in host.chunks(200).zip(ours.chunks(200)) {
        let (host, ours) = (assemble(host, &l), assemble(ours, &l));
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

/// `cases`, `n` of them, run the same on both sides.
pub(crate) fn same(cases: impl Fn() -> Vec<Case>, n: usize) {
    let count = compare(cases().into_iter().zip(cases()).collect());
    assert_eq!(count, n, "cases run");
}

// ---- The long-mode pipeline's cases.

#[test]
fn flow_cases() {
    same(flow::all, 266);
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
            // Not any bits, and with its sticky flags.
            | Ldmxcsr
            | Stmxcsr
            // Undefined with a count over the operand's width.
            | Shld
            | Shrd
    )
}

/// Every form of the instructions of one kind of the processor cpuid64 shows, as
/// tests_long_gen.rs makes them, whether front_long lowers them or not.
fn every_form(which: Kind) -> Vec<Case> {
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
            || kind(code) != Some(which)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Integer,
    /// SSE and MMX.
    Vector,
    X87,
}

/// The kind of `code`, if it is an instruction of ring 3 from before SSE3.
fn kind(code: Code) -> Option<Kind> {
    use CpuidFeature::*;
    let mut i = Instruction::default();
    i.set_code(code);
    let info = code.op_code();
    let operand = |names: &[&str]| {
        (0..info.op_count()).any(|n| {
            let k = format!("{:?}", info.op_kind(n));
            names.iter().any(|s| k.contains(s))
        })
    };
    let name = format!("{:?}", code.mnemonic());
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
    let known = !operand(&["cr_", "dr_"])
        && !system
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
                    | MMX
                    | FXSR
                    | FPU
                    | FPU287
                    | FPU387
            )
        });
    known.then(|| {
        if name.starts_with('F') {
            Kind::X87
        } else if operand(&["mm_"])
            || name.starts_with("Cvt")
            || ["Ldmxcsr", "Stmxcsr", "Emms"].contains(&name.as_str())
        {
            Kind::Vector
        } else {
            Kind::Integer
        }
    })
}

#[test]
fn every_integer_form() {
    same(|| every_form(Kind::Integer), 5062);
}

#[test]
fn every_vector_form() {
    same(|| every_form(Kind::Vector), 2903);
}

/// (Without the ones that use fisttp, which is SSE3's: tests_interp64_vec.rs has them again.)
fn x87_shared() -> Vec<Case> {
    let mut all = x87::all();
    all.retain(|c| !c.name.starts_with("round "));
    all
}

#[test]
fn x87_cases() {
    same(x87_shared, 92);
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

/// A pushf leaves the flags a program can't see the same of (those the host's scheduler and
/// debugger use) on the stack; keep the six, AF, DF and IF in rax.
fn flags_to_rax(a: &mut A) -> R {
    a.pushfq()?;
    a.pop(rax)?;
    a.and(eax, 0xed5)?;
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
            a.and(ebx, 0x20_0ed5)?;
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
        a.and(eax, 0xed5)?;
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

/// The forms whose cases elsewhere have a register or a memory operand, with the other.
fn other_operands() -> Vec<Case> {
    let mut out = vec![
        case("div and idiv by memory", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            // Divisors from 1 up, so that every quotient fits.
            for n in 0..6 {
                a.and(byte_ptr(rsi + 8 * n + [0, 0, 1, 3, 1, 7][n as usize]), 0x7f)?;
                a.or(byte_ptr(rsi + 8 * n), 1)?;
            }
            a.movzx(eax, al)?;
            a.div(byte_ptr(rsi))?;
            a.mov(ebx, eax)?;
            a.mov(eax, r8d)?;
            a.cbw()?;
            a.idiv(byte_ptr(rsi + 8))?;
            a.xor(ebx, eax)?;
            a.xor(edx, edx)?;
            a.div(word_ptr(rsi + 16))?;
            a.lea(rcx, qword_ptr(rax + rdx * 8))?;
            a.xor(edx, edx)?;
            a.mov(eax, r9d)?;
            a.div(dword_ptr(rsi + 24))?;
            a.lea(r8, qword_ptr(rax + rdx * 8))?;
            a.cwd()?;
            a.idiv(word_ptr(rsi + 32))?;
            a.lea(r9, qword_ptr(rax + rdx * 8))?;
            a.mov(rax, r10)?;
            a.cqo()?;
            a.idiv(qword_ptr(rsi + 40))?;
            a.cmp(rsi, rsi)?;
            a.ret()
        }),
        on_stack("push and pop, the long forms", |a, _| {
            a.db(&[0xff, 0xf1])?; // push rcx
            a.db(&[0x41, 0xff, 0xf0])?; // push r8
            a.db(&[0x66, 0xff, 0xf2])?; // push dx
            a.db(&[0x66, 0x41, 0x8f, 0xc1])?; // pop r9w
            a.db(&[0x8f, 0xc3])?; // pop rbx
            a.db(&[0x41, 0x8f, 0xc2])?; // pop r10
            a.mov(rax, rsp)
        }),
    ];
    for n in [1u32, 9] {
        out.push(case(
            format!("shld, shrd by {n}, other operands"),
            move |a, l| {
                a.mov(rsi, l.data + 0x100)?;
                a.mov(ecx, n)?;
                for k in 0..12 {
                    let at = rsi + 8 * k;
                    match k {
                        0 => a.shld(word_ptr(at), dx, n)?,
                        1 => a.shld(dword_ptr(at), edx, n)?,
                        2 => a.shld(qword_ptr(at), rdx, n)?,
                        3 => a.shld(word_ptr(at), dx, cl)?,
                        4 => a.shld(dword_ptr(at), edx, cl)?,
                        5 => a.shld(r8, rdx, cl)?,
                        6 => a.shrd(word_ptr(at), dx, n)?,
                        7 => a.shrd(r9d, edx, n)?,
                        8 => a.shrd(qword_ptr(at), rdx, n)?,
                        9 => a.shrd(r10w, dx, cl)?,
                        10 => a.shrd(dword_ptr(at), edx, cl)?,
                        _ => a.shrd(qword_ptr(at), rdx, cl)?,
                    }
                    a.pushfq()?;
                    a.pop(rax)?;
                    a.and(eax, if n == 1 { 0x8c5 } else { 0xc5 })?;
                    a.mov(qword_ptr(rsi + 0x100 + 8 * k), rax)?;
                    a.mov(qword_ptr(rsp - 8), rax)?;
                }
                a.cmp(rsi, rsi)?;
                a.ret()
            },
        ));
    }
    out
}

/// Shifts and rotates by cl where the count is 0 or 1 once it is cut to 5 or 6 bits, which
/// define OF or leave every flag. (tests_long_gen.rs compares no OF after a count in cl.)
fn shifts_by_cl() -> Vec<Case> {
    type Four = fn(&mut A, i32) -> R;
    macro_rules! four {
        ($op:ident) => {
            |a, size| match size {
                1 => a.$op(byte_ptr(rsi), cl),
                2 => a.$op(r9w, cl),
                4 => a.$op(r10d, cl),
                _ => a.$op(r11, cl),
            }
        };
    }
    let ops: [(&str, Four); 7] = [
        ("shl", four!(shl)),
        ("shr", four!(shr)),
        ("sar", four!(sar)),
        ("rol", four!(rol)),
        ("ror", four!(ror)),
        ("rcl", four!(rcl)),
        ("rcr", four!(rcr)),
    ];
    let mut out = Vec::new();
    for (name, op) in ops {
        for count in [0u32, 1, 0x20, 0x21, 0x40, 0x41] {
            out.push(case(format!("{name} by cl = {count:#x}"), move |a, l| {
                a.lea(rsi, qword_ptr(l.data + 0x100))?;
                a.pushfq()?;
                a.pop(r12)?;
                a.mov(ecx, count)?;
                for size in [1, 2, 4, 8] {
                    // OF after a count of 1, and AF where nothing was shifted.
                    let of = match count & if size == 8 { 0x3f } else { 0x1f } {
                        0 => 0x8d5,
                        1 => 0x8c5,
                        _ => 0xc5,
                    };
                    a.push(r12)?;
                    a.popfq()?;
                    op(a, size)?;
                    a.pushfq()?;
                    a.pop(rax)?;
                    a.and(eax, of)?;
                    a.mov(qword_ptr(rsi + 8 * size), rax)?;
                    a.mov(qword_ptr(rsp - 8), rax)?;
                }
                a.cmp(rsi, rsi)?;
                a.ret()
            }));
        }
    }
    out
}

/// Every register as a base and (but rsp) as an index, at each scale, with distances of each
/// size and sign: 64-bit addresses, and 32-bit ones from registers with something above.
fn addresses() -> Vec<Case> {
    let r64 = [
        rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8, r9, r10, r11, r12, r13, r14, r15,
    ];
    let r32 = [
        eax, ecx, edx, ebx, esp, ebp, esi, edi, r8d, r9d, r10d, r11d, r12d, r13d, r14d, r15d,
    ];
    let mut out = Vec::new();
    for base in 0..16usize {
        for cut in [false, true] {
            let name = format!("addresses from {:?}, cut {cut}", r64[base]);
            out.push(case(name, move |a, l| {
                const HERE: i32 = 0x800;
                let above = if cut { 0xdead_0000_0000 } else { 0 };
                let saved = qword_ptr(l.data + 0xff0);
                a.mov(saved, rsp)?;
                // Without an index, and with each.
                for (n, index) in (0..17usize).filter(|&x| x != base && x != 4).enumerate() {
                    let scale = [1, 2, 4, 8][(n + base) % 4];
                    let away = [0, -8, 0x7f, -0x200, 0x180, -0x80][(n + base / 4) % 6];
                    a.mov(r64[base], l.data + HERE as u64 + above)?;
                    let at = |of: AsmMemoryOperand| match cut {
                        true => dword_ptr(of),
                        false => dword_ptr(of),
                    };
                    let place = match (index, cut) {
                        (16, false) => at(r64[base] + away),
                        (16, true) => at(r32[base] + away),
                        (x, false) => {
                            a.mov(r64[x], 5 + n as u64)?;
                            at(r64[base] + r64[x] * scale + away)
                        }
                        (x, true) => {
                            a.mov(r64[x], 5 + n as u64 + (0xbeefu64 << 32))?;
                            at(r32[base] + r32[x] * scale + away)
                        }
                    };
                    a.add(place, 0x0101 + n as i32)?;
                }
                a.mov(rsp, saved)?;
                a.ret()
            }));
        }
    }
    out
}

/// The hints of 0f 18 to 0f 1f, which processors without the extension take as no-ops, and with
/// it as no more: no register or flag changes, and the address may be a bad one.
fn hints() -> Vec<Case> {
    let mut out = Vec::new();
    for op in 0x18..=0x1fu8 {
        for prefix in [&[][..], &[0x48], &[0x66]] {
            let name = format!("hints {prefix:02x?} 0f {op:02x}");
            out.push(case(name, move |a, _| {
                a.mov(eax, 8)?;
                for reg in 0..8u8 {
                    for modrm in [reg << 3, 0xc0 | reg << 3] {
                        a.db(prefix)?;
                        a.db(&[0x0f, op, modrm])?;
                    }
                    // From the next instruction.
                    a.db(&[0x0f, op, 5 | reg << 3, 0, 0, 0, 0])?;
                }
                a.ret()
            }));
        }
    }
    out.push(case("hints 0f 0d", |a, _| {
        a.mov(eax, 8)?;
        for reg in 0..8u8 {
            a.db(&[0x0f, 0x0d, reg << 3])?;
        }
        a.ret()
    }));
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
        other_operands(),
        shifts_by_cl(),
        addresses(),
        hints(),
        narrow_strings(),
        others(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[test]
fn our_cases() {
    same(ours, 553);
}

/// What a comparison with the processor can't have: exceptions (`traps_go_to_the_hook`), what
/// stops the run (`what_is_missing_stops_the_run_by_name`), Windows' selectors
/// (`the_processor_it_shows`), and returns to 16-bit addresses (`bad_addresses_stop_the_run`).
/// (0f 0d with memory is a prefetch.)
const NO_CASE: [&str; 36] = [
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
    "Reservednop_rm16_r16_0F0D, memory",
    "Reservednop_rm32_r32_0F0D, memory",
    "Reservednop_rm64_r64_0F0D, memory",
    "Pushw_FS",
    "Pushq_FS",
    "Popw_FS",
    "Popq_FS",
    "Pushw_GS",
    "Pushq_GS",
    "Popw_GS",
    "Popq_GS",
];

/// Every form of an instruction is in a case above, but for `NO_CASE`: with a register
/// and with a memory operand if it takes either.
#[test]
fn each_form_has_a_case() {
    let l = lay();
    let mut run = BTreeSet::new();
    let all = [
        flow::all(),
        locked(),
        every_form(Kind::Integer),
        every_form(Kind::Vector),
        x87_shared(),
        ours(),
        crate::tests_interp64_vec::all(),
    ];
    for cases in all {
        for cases in cases.chunks(200) {
            for i in assemble(cases, &l).iter().flat_map(|b| &b.instrs) {
                let memory = (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory);
                run.insert((i.code() as u32, memory));
            }
        }
    }
    let mut missing = Vec::new();
    for code in Code::values() {
        let info = code.op_code();
        if !(info.is_instruction()
            && info.mode64()
            && info.intel_decoder64()
            && info.encoding() == EncodingKind::Legacy
            // (An fwait and another instruction, by one name.)
            && !info.fwait()
            && kind(code).is_some())
        {
            continue;
        }
        let either =
            (0..info.op_count()).any(|n| format!("{:?}", info.op_kind(n)).ends_with("_or_mem"));
        let has = |memory| run.contains(&(code as u32, memory));
        match (has(false), has(true)) {
            (false, false) => missing.push(format!("{code:?}")),
            (false, true) if either => missing.push(format!("{code:?}, register")),
            (true, false) if either => missing.push(format!("{code:?}, memory")),
            _ => {}
        }
    }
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
pub(crate) fn run_one(guest: &mut Guest, case: Case) -> (Built, Option<String>) {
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
pub(crate) fn all_stop(cases: Vec<(Case, &str)>) {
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
        bytes(&[0xf2, 0x0f, 0x7c, 0xc1], "Haddps"),
        bytes(&[0xdb, 0x0e], "Fisttp"),
        bytes(&[0x0f, 0x0e], "Femms"),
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
    // (assemble can't decode a vex prefix: the bytes go in over a nop.) Prefixes that aren't
    // allowed before one make it an invalid opcode (Intel SDM vol. 2A 2.3.2 to 2.3.5).
    let l = lay();
    let mut guest = Guest::new(&l, &[]);
    let (state, mem) = inputs(&l).swap_remove(0);
    let mut wrong = Vec::new();
    for (code, want) in [
        (&[0xc5, 0xf0, 0x58, 0xc2][..], "AVX"),
        (&[0xc4, 0xe2, 0x79, 0x18, 0x06], "AVX"),
        (&[0x62, 0xf1, 0x7c, 0x48, 0x10, 0x06], "AVX"),
        (&[0x65, 0xc5, 0xf8, 0x10, 0x04, 0x25, 0x30, 0, 0, 0], "AVX"),
        (&[0x67, 0xc5, 0xf8, 0x10, 0], "AVX"),
        (&[0x26, 0x2e, 0x36, 0x3e, 0x64, 0xc5, 0xf8, 0x10, 0], "AVX"),
        (&[0x66, 0xc5, 0xf8, 0x10, 0], "0xc000001d"),
        (&[0xf0, 0xc5, 0xf8, 0x10, 0], "0xc000001d"),
        (&[0xf2, 0xc5, 0xf8, 0x10, 0], "0xc000001d"),
        (&[0x65, 0xf3, 0xc5, 0xf8, 0x10, 0], "0xc000001d"),
        (&[0x48, 0xc5, 0xf8, 0x10, 0], "0xc000001d"),
    ] {
        guest.put(&state, &mem);
        let at = l.base as usize;
        guest.ctx.memory.bytes[at..at + code.len()].copy_from_slice(code);
        let run = std::panic::AssertUnwindSafe(|| run64(&mut guest.ctx, at as u32));
        let end = message(std::panic::catch_unwind(run).unwrap_err());
        if !end.contains(want) || !end.contains(&format!("{at:#x}")) {
            wrong.push(format!("{code:02x?}: wanted {want}, got {end}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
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
        let (r, flags) = (&guest.ctx.cpu64.regs, guest.ctx.cpu.flags.bits() as u64);
        (end, [r.rcx, r.rsi, r.rdi, r.rsp, flags & SIX])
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
    // A compare that faults part-way leaves the flags from before it (Intel SDM vol. 2B REP; and
    // measured on this processor, which has the same registers then).
    for scan in [false, true] {
        let (stop, regs) = run(
            "repe cmpsb and scasb",
            Box::new(move |a| {
                a.mov(rsi, l.data)?;
                a.mov(rdi, end - 4)?;
                a.mov(eax, 0x5a5a_5a5a)?;
                a.mov(dword_ptr(rsi), eax)?;
                a.mov(dword_ptr(rdi), eax)?;
                a.mov(ecx, 8)?;
                a.cmp(ecx, 9)?;
                match scan {
                    true => a.repe().scasb(),
                    false => a.repe().cmpsb(),
                }
            }),
        );
        assert!(stop.is_some_and(|s| s.contains(&read(end))));
        let rsi_is = l.data + if scan { 0 } else { 4 };
        assert_eq!(regs[..3], [4, rsi_is, end]);
        // 8 - 9: a borrow, a sign and even parity.
        assert_eq!(regs[4], 0x85, "scan {scan}");
    }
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
        (&[0xcd, 0x03], Int, 0x8000_0003),
        (&[0xcd, 0x04], Int, 0xc000_0095),
        (&[0xcd, 0x2d], Int, 0x8000_0003),
        (&[0xcd, 0x2c], Int, 0xc000_0420), // STATUS_ASSERTION_FAILURE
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
        // The address a vectored handler is given, as Wine 12 shows it.
        let given = ip
            + match b.bytes[..2] {
                [0xcd, 0x03] => 1,
                [0xcd, 0x04] => 2,
                [0xcd, 0x2d] => 3,
                _ => 0,
            };
        SEEN.set(None);
        edge::TRAP_HANDLER.set(Some(hook));
        let (end, after) = guest.run(&b, &state, &mem);
        edge::TRAP_HANDLER.set(None);
        let seen = SEEN.get().unwrap_or_else(|| panic!("{}: no trap", b.name));
        assert_eq!((seen.0, seen.1), (code, given), "{}", b.name);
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

thread_local! {
    /// How often a callback came back to `calls_back`.
    static CAME_BACK: Cell<u32> = const { Cell::new(0) };
}

/// Our function: 1 for 0, else what the program's own at rdx makes of the number, and 100.
fn calls_back(ctx: &mut Context) -> Cont {
    assert_eq!(ctx.pop64(), runtime::RETURN_FROM_X86_ADDR32 as u64);
    let (n, f) = (ctx.cpu64.regs.rcx, ctx.cpu64.regs.rdx as u32);
    ctx.cpu64.regs.rax = 1;
    if n != 0 {
        let f = ctx.indirect32(f);
        let saved = ctx.cpu64.regs.rsp;
        ctx.call_x64(f, &[n]);
        CAME_BACK.set(CAME_BACK.get() + 1);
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

/// A longjmp out of callbacks, `deep` of them: the functions of ours between it and the setjmp
/// don't go on, and the program does, up to its return (runtime `left_callback64`).
#[test]
fn a_longjmp_out_of_a_callback() {
    let l = lay();
    let mut guest = Guest::new(&l, &[(l.base as u32 + 16, run64 as FuncFn)]);
    guest.ctx.blocks = CodeMap::made(&[
        (BUILTIN_AT, calls_back as ContFn),
        (
            runtime::RETURN_FROM_X86_ADDR32,
            Context::return_from_x86 as ContFn,
        ),
    ]);
    for deep in 1..4u32 {
        let program = move |a: &mut A, l: &Lay| {
            let mut f = a.create_label();
            let (mut out, mut main, mut landed) =
                (a.create_label(), a.create_label(), a.create_label());
            a.jmp(main)?;
            a.db(&[0xcc; 14])?;
            // f(n): f(n - 1) through our function, or the longjmp.
            a.set_label(&mut f)?;
            a.dec(ecx)?;
            a.je(out)?;
            a.sub(rsp, 0x28)?;
            a.lea(rdx, qword_ptr(f))?;
            a.call(qword_ptr(l.data))?;
            a.int3()?;
            a.set_label(&mut out)?;
            a.mov(rsp, qword_ptr(l.data + 8))?;
            a.jmp(landed)?;
            a.set_label(&mut main)?;
            a.mov(rax, BUILTIN_AT as u64)?;
            a.mov(qword_ptr(l.data), rax)?;
            // The thread's stack, in the TEB.
            a.mov(rax, l.top + 0x200)?;
            a.mov(qword_ptr(l.data + GS + 8), rax)?;
            a.mov(rax, l.top - 0x4000)?;
            a.mov(qword_ptr(l.data + GS + 16), rax)?;
            a.sub(rsp, 0x28)?;
            a.mov(qword_ptr(l.data + 8), rsp)?;
            a.lea(rdx, qword_ptr(f))?;
            a.mov(ecx, deep)?;
            a.call(qword_ptr(l.data))?;
            a.int3()?;
            a.set_label(&mut landed)?;
            a.xor(ecx, ecx)?;
            a.call(qword_ptr(l.data))?;
            a.lea(rbx, qword_ptr(rax + 0x40))?;
            a.add(rsp, 0x28)?;
            a.ret()
        };
        CAME_BACK.set(0);
        let (_, end) = run_one(&mut guest, case("longjmp", program));
        assert_eq!((end, CAME_BACK.get()), (None, 0), "{deep} deep");
        let r = &guest.ctx.cpu64.regs;
        assert_eq!((r.rax, r.rbx, r.rsp), (1, 0x41, l.top + 8), "{deep} deep");
    }
    // A return address that a function of ours would cut to 32 bits.
    let program = |a: &mut A, l: &Lay| {
        a.mov(rax, l.base + (1 << 32))?;
        a.push(rax)?;
        a.xor(ecx, ecx)?;
        a.mov(eax, BUILTIN_AT)?;
        a.jmp(rax)
    };
    let (_, end) = run_one(&mut guest, case("a return above 4 GB", program));
    let want = format!("no code at {:#x}", l.base + (1 << 32));
    assert!(end.as_ref().is_some_and(|m| m.contains(&want)), "{end:?}");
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

/// Whether this is the process in which the test `name` runs alone: what it sets is
/// the whole process's. Otherwise it has passed in one.
pub(crate) fn alone(name: &str) -> bool {
    const CHILD: &str = "INTERP64_ALONE";
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", name, "--test-threads=1"])
        .env(CHILD, "1")
        .output()
        .expect("child test");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    false
}

/// A translated function as one is entered whose row says IR_FLAGS_CLEAR (tcir.rs enter_body):
/// not at the depth bound, and with no flag set.
fn enter_translated(ctx: &mut Context, entry: u32, body: fn(&mut Context)) -> u32 {
    if ctx.depth >= runtime::interrupt::max_depth() {
        return entry;
    }
    TRANSLATED.set(TRANSLATED.get() + 1);
    ctx.cpu.flags = Flags::empty();
    body(ctx);
    ctx.pop64() as u32
}

/// While an interrupt is wanted (`max_depth()` is 0) the interpreter leaves for the trampoline,
/// which serves it: but not where translated code would lose a flag the program has set, nor
/// with the direction flag set (interp.rs `resumable`). There it goes on to the next jump.
/// And the depth bound and the host stack's floor themselves.
#[test]
fn an_interrupt_is_served_where_nothing_is_lost() {
    if !alone("tests_interp64::an_interrupt_is_served_where_nothing_is_lost") {
        return;
    }
    use runtime::interrupt;
    thread_local! {
        static SERVED: Cell<u32> = const { Cell::new(0) };
    }
    interrupt::set_handler(|_| SERVED.set(SERVED.get() + 1));
    assert!(runtime::interp_api::install_interp64(
        |ctx, pc| ctx.dispatch(pc)
    ));

    // Another thread's request, made here so that it always comes at the same place.
    fn asks(ctx: &mut Context, _entry: u32) -> u32 {
        interrupt::request();
        ctx.pop64() as u32
    }
    fn carry(ctx: &mut Context, entry: u32) -> u32 {
        enter_translated(ctx, entry, |ctx| {
            ctx.cpu64.regs.rax = ctx.cpu.flags.contains(Flags::CF) as u64
        })
    }
    fn load(ctx: &mut Context, entry: u32) -> u32 {
        enter_translated(ctx, entry, |ctx| {
            let r = &mut ctx.cpu64.regs;
            r.rsi = match ctx.cpu.flags.contains(Flags::DF) {
                true => r.rsi - 1,
                false => r.rsi + 1,
            };
        })
    }
    fn triple(ctx: &mut Context, entry: u32) -> u32 {
        enter_translated(ctx, entry, |ctx| {
            ctx.cpu64.regs.rax = ctx.cpu64.regs.rcx * 3
        })
    }
    let l = lay();
    // (Before the programs: only a jump backward or a return looks for requests.)
    let at = move |n: u64| l.base + n * 0x100;
    let room = || case("room", |a, _| a.db(&[0xcc; 0x400]));
    let funcs = [
        (at(0) as u32, asks as FuncFn),
        (at(1) as u32, carry as FuncFn),
        (at(2) as u32, load as FuncFn),
        (at(3) as u32, triple as FuncFn),
    ];
    let mut guest = Guest::new(&l, &funcs);
    guest.ctx.blocks = CodeMap::made(&[(
        runtime::RETURN_FROM_X86_ADDR32,
        Context::return_from_x86 as ContFn,
    )]);
    // The same functions as code: what the interpreter goes by, and may run instead.
    for (n, code) in [
        (0, &[0xc3][..]),
        (1, &[0x0f, 0x92, 0xc0, 0x0f, 0xb6, 0xc0, 0xc3]), // setb al; movzx eax, al; ret
        (2, &[0xac, 0xfc, 0xc3]),                         // lodsb; cld; ret
        (3, &[0x8d, 0x04, 0x49, 0xc3]),                   // lea eax, [rcx + rcx * 2]; ret
    ] {
        guest.ctx.memory.bytes[at(n) as usize..][..code.len()].copy_from_slice(code);
    }
    let (state, mem) = inputs(&l).swap_remove(0);
    type Program = Box<dyn Fn(&mut A) -> R>;
    let ask = move |a: &mut A| -> R {
        a.mov(rbx, at(0))?;
        a.call(rbx)
    };
    // Its name, the bound, rax or else rsi's way from the data, translated functions entered,
    // and interrupts served.
    let programs: Vec<(&str, u32, u64, u32, u32, Program)> = vec![
        (
            "a jump to code that reads the carry",
            u32::MAX,
            1,
            0,
            0,
            Box::new(move |a| {
                ask(a)?;
                a.mov(rdx, at(1))?;
                a.stc()?;
                a.jmp(rdx)
            }),
        ),
        (
            "a return to code that reads the carry",
            u32::MAX,
            1,
            0,
            0,
            Box::new(move |a| {
                ask(a)?;
                a.mov(rdx, at(1))?;
                a.push(rdx)?;
                a.stc()?;
                a.ret()
            }),
        ),
        (
            "a jump with the direction flag set",
            u32::MAX,
            0xff,
            0,
            0,
            Box::new(move |a| {
                ask(a)?;
                a.mov(rdx, at(2))?;
                a.std()?;
                a.jmp(rdx)
            }),
        ),
        (
            "served once such code has returned",
            u32::MAX,
            1,
            0,
            1,
            Box::new(move |a| {
                let mut f = a.create_label();
                a.call(f)?;
                a.add(eax, 0)?;
                a.ret()?;
                a.set_label(&mut f)?;
                ask(a)?;
                a.mov(rdx, at(1))?;
                a.stc()?;
                a.jmp(rdx)
            }),
        ),
        (
            "a jump to code that reads no flag",
            u32::MAX,
            15,
            1,
            1,
            Box::new(move |a| {
                ask(a)?;
                a.mov(ecx, 5)?;
                a.mov(rdx, at(3))?;
                a.jmp(rdx)
            }),
        ),
        (
            "a jump to code that isn't translated",
            u32::MAX,
            1,
            0,
            1,
            Box::new(move |a| {
                let (mut to, mut main) = (a.create_label(), a.create_label());
                a.jmp(main)?;
                a.set_label(&mut to)?;
                a.setb(al)?;
                a.movzx(eax, al)?;
                a.ret()?;
                a.set_label(&mut main)?;
                ask(a)?;
                a.stc()?;
                a.jmp(to)
            }),
        ),
        (
            "a call at the depth bound",
            1,
            16,
            1,
            0,
            Box::new(move |a| {
                a.mov(ecx, 5)?;
                a.mov(rdx, at(3))?;
                a.call(rdx)?;
                a.add(eax, 1)?;
                a.ret()
            }),
        ),
    ];
    let mut wrong = Vec::new();
    for (name, bound, want, entered, served, program) in programs {
        let program = case(name, move |a: &mut A, l: &Lay| {
            a.mov(rsi, l.data + 0x100)?;
            a.xor(eax, eax)?;
            program(a)
        });
        let b = assemble(&[room(), program], &l).swap_remove(1);
        guest.put(&state, &mem);
        guest.put_code(&b);
        interrupt::set_max_depth(bound);
        (TRANSLATED.set(0), SERVED.set(0));
        let f = guest.ctx.indirect32(b.start);
        guest.ctx.call_x64(f, &[]);
        let r = &guest.ctx.cpu64.regs;
        let got = match name.contains("direction") {
            true => r.rsi.wrapping_sub(l.data) & 0xff | r.rsp.wrapping_sub(l.top),
            false => r.rax | r.rsp.wrapping_sub(l.top),
        };
        let got = (got, TRANSLATED.get(), SERVED.get());
        if got != (want, entered, served) {
            wrong.push(format!(
                "{name}: {got:?}, not {:?}",
                (want, entered, served)
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    // At the bound nothing runs.
    let b = assemble(&[room(), case("rax", |a, _| a.mov(eax, 1))], &l).swap_remove(1);
    guest.put(&state, &mem);
    guest.put_code(&b);
    interrupt::set_max_depth(0);
    assert_eq!(run64(&mut guest.ctx, b.start), b.start);
    assert_eq!(gprs(&mut guest.ctx).map(|r| *r), state.gpr);
    interrupt::set_max_depth(u32::MAX);

    // Below the host stack's floor a call of translated code is left to the trampoline.
    let calls = case("call", move |a, _| {
        a.mov(ecx, 5)?;
        a.mov(rdx, at(3))?;
        a.call(rdx)?;
        a.add(eax, 1)?;
        a.ret()
    });
    let b = assemble(&[room(), calls], &l).swap_remove(1);
    guest.put(&state, &mem);
    guest.put_code(&b);
    guest.ctx.host_stack_floor = u64::MAX;
    TRANSLATED.set(0);
    assert_eq!(run64(&mut guest.ctx, b.start), at(3) as u32);
    assert!(guest.ctx.unwinding);
    assert_eq!((guest.ctx.depth, TRANSLATED.get()), (0, 0));
    (guest.ctx.host_stack_floor, guest.ctx.unwinding) = (0, false);
    let back = guest.ctx.dispatch(at(3) as u32);
    assert_eq!(run64(&mut guest.ctx, back) as u64, l.done);
    assert_eq!((guest.ctx.cpu64.regs.rax, TRANSLATED.get()), (16, 1));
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
