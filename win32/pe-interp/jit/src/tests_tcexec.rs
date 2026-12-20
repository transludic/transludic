//! tc IR mode's compiled functions, run (deusex-web issue 2444; 2424: the t_X boundary had no
//! executed test). Each case is a whole function: `tcfn::form` and `lower`, `llvm::module_tc`,
//! rustup's opt and llc (-relocation-model=pic) and the host's cc into a shared object, loaded
//! with dlopen; its `t_<entry>` runs on a test Context as `runtime::tcir::enter` runs it. The
//! interpreter (`step_instr`) runs the same code from the same state: the oracle. Compared: the
//! GPRs, the flags, the x87 stack (top, st[0..8] bits, control word, condition codes), xmm0-7
//! and the bytes of the data and stack windows.
//!
//! Calls go to C entries (`tcc_<target>`, `tcir_dispatch`) that a second object defines: they run
//! the callee in the interpreter on the same Context, so the x87/xmm copies around a call
//! (llvm.rs `vec_copy`: out before it, in after it) are executed too.
//!
//! Skipped with a note when the toolchain has no llvm-tools or the host no cc.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::{CString, c_char, c_int, c_void};
use std::rc::Rc;

use iced_x86::IcedError;
use iced_x86::code_asm::*;
use iced_x86::{BlockEncoderOptions, Decoder, DecoderOptions, FlowControl, Instruction, OpKind};
use runtime::interp_api::{Flow, step_instr};
use runtime::{CPU, Context, Flags, Memory};

use crate::tests_exec::{Asm, case};
use crate::tests_ir::tool;
use crate::{front, ir, llvm};

const CODE: u32 = 0x1000;
const SPAN: u32 = 0x200;
const DATA: u32 = 0xC_0000;
const STACK: u32 = 0xF_0000;
const DONE: u32 = 0xE_E000;
/// The windows compared byte for byte: DATA.., and the stack below STACK (and its top word).
const DATA_LEN: u32 = 0x200;
const STACK_LO: u32 = STACK - 0x200;

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}
const RTLD_NOW: c_int = 2;

type TFn = unsafe extern "C" fn(*mut u8, *mut u8, u32) -> u64;

/// Run the interpreter from `pc` until a `ret` at depth 0 (returns its target) or `limit` steps.
fn interp(ctx: &mut Context, mut pc: u32, limit: usize) -> Result<u32, String> {
    let mut depth = 0u32;
    for _ in 0..limit {
        let bytes = ctx.memory.read::<[u8; 15]>(pc);
        let ins = Decoder::with_ip(32, &bytes, pc as u64, DecoderOptions::NONE).decode();
        if ins.is_invalid() {
            return Err(format!("interpreter: invalid code at {pc:#x}"));
        }
        let next = ins.next_ip32();
        match step_instr(ctx, &ins) {
            Flow::Next => pc = next,
            Flow::Jump(t) => pc = t,
            Flow::Call(t) => {
                ctx.push32(next);
                depth += 1;
                pc = t;
            }
            Flow::Ret(t) => {
                if depth == 0 {
                    return Ok(t);
                }
                depth -= 1;
                pc = t;
            }
        }
    }
    Err(format!("interpreter: no return in {limit} steps"))
}

/// The C entry every `tcc_X` and `tcir_dispatch` forwards to: the callee in the interpreter.
unsafe extern "C" fn callee(st: *mut u8, target: u32) -> u32 {
    let ctx = unsafe { &mut *(st.sub(std::mem::offset_of!(Context, cpu)) as *mut Context) };
    interp(ctx, target, 100_000).unwrap_or_else(|e| panic!("callee {target:#x}: {e}"))
}

/// The function's blocks as tc's partition gives them: starts at the entry, each branch target
/// inside it and after each jcc/jmp/ret; a block runs on past calls.
/// `extra`: more leaders (a jump table's targets).
fn blocks_of(code: &[u8], at: u32, extra: &[u32]) -> Vec<(u32, Vec<Instruction>)> {
    let mut all = Vec::new();
    let mut d = Decoder::with_ip(32, code, at as u64, DecoderOptions::NONE);
    while d.can_decode() {
        let i = d.decode();
        // int3 pads the end.
        if i.mnemonic() == iced_x86::Mnemonic::Int3 {
            break;
        }
        all.push(i);
    }
    let mut leaders = BTreeSet::from([at]);
    for i in &all {
        match i.flow_control() {
            FlowControl::ConditionalBranch | FlowControl::UnconditionalBranch => {
                if i.op0_kind() == OpKind::NearBranch32 {
                    leaders.insert(i.near_branch32());
                }
                leaders.insert(i.next_ip32());
            }
            FlowControl::Return | FlowControl::IndirectBranch => {
                leaders.insert(i.next_ip32());
            }
            _ => {}
        }
    }
    leaders.extend(extra.iter().copied());
    let mut out: Vec<(u32, Vec<Instruction>)> = Vec::new();
    for i in all {
        if leaders.contains(&i.ip32()) || out.is_empty() {
            out.push((i.ip32(), Vec::new()));
        }
        out.last_mut().unwrap().1.push(i);
    }
    out
}

/// A case: the function (at its slot) and the callees it calls (each at a slot of its own,
/// run only by the interpreter).
pub(crate) struct Fun {
    pub name: String,
    pub body: Asm,
    pub callees: Vec<Asm>,
    /// A jump table at this address (outside the compared windows): the body pushes its
    /// targets' labels here, in table order, after placing them; the harness writes their addresses there and
    /// hands them to `Formed::with_jumps` for the `jmp [..+addr]` that reads it.
    pub table: Option<(u32, Labels)>,
    /// Some runs leave mid-way (EXIT_NEXT, EXIT_JUMP: a divide error, a jump the function
    /// doesn't know) and the interpreter carries on there, as `runtime::tcir::enter`'s dispatch
    /// does; at least one run must. Otherwise every run returns (EXIT_RET).
    pub leaves: bool,
}

pub(crate) type Labels = Rc<RefCell<Vec<CodeLabel>>>;

/// Where jump tables go: past the data window, never reset by `init` nor compared.
const TABLE: u32 = DATA + 0x400;

pub(crate) fn fun(name: &str, body: Asm, callees: Vec<Asm>) -> Fun {
    Fun {
        name: name.into(),
        body,
        callees,
        table: None,
        leaves: false,
    }
}

fn assemble(f: &Asm, at: u32, what: &str) -> Vec<u8> {
    assemble_labels(f, at, what, None).0
}

/// The code, and the addresses of the labels `f` pushed onto `labels`.
fn assemble_labels(f: &Asm, at: u32, what: &str, labels: Option<&Labels>) -> (Vec<u8>, Vec<u32>) {
    if let Some(l) = labels {
        l.borrow_mut().clear();
    }
    let mut a = CodeAssembler::new(32).unwrap();
    f(&mut a).unwrap_or_else(|e| panic!("{what}: {e}"));
    let r = a
        .assemble_options(
            at as u64,
            BlockEncoderOptions::RETURN_NEW_INSTRUCTION_OFFSETS,
        )
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let ips = labels.map_or(Vec::new(), |l| {
        l.borrow()
            .iter()
            .map(|x| r.label_ip(x).unwrap_or_else(|e| panic!("{what}: {e}")) as u32)
            .collect()
    });
    let mut b = r.inner.code_buffer;
    assert!(b.len() < SPAN as usize, "{what}: {} bytes", b.len());
    b.resize(SPAN as usize, 0xcc);
    (b, ips)
}

/// The compiled module, loaded: each function's t_X.
struct Loaded {
    fns: Vec<TFn>,
}

fn run_cmd(c: &mut std::process::Command, what: &str) -> Result<(), String> {
    let o = c.output().map_err(|e| format!("{what}: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!("{what}: {}", String::from_utf8_lossy(&o.stderr)))
    }
}

/// opt + llc each module, cc -shared, dlopen; None when the tools are missing.
fn load(ll: &str, stubs: &str, name: &str, entries: &[u32]) -> Option<Loaded> {
    let (Some(opt), Some(llc)) = (tool("opt"), tool("llc")) else {
        eprintln!("{name}: no llvm-tools in the toolchain; skipped");
        return None;
    };
    if std::process::Command::new("cc")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("{name}: no cc; skipped");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("theseus-tcexec-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut objs = Vec::new();
    for (k, text) in [ll, stubs].iter().enumerate() {
        let src = dir.join(format!("m{k}.ll"));
        std::fs::write(&src, text).unwrap();
        let bc = dir.join(format!("m{k}.bc"));
        let obj = dir.join(format!("m{k}.o"));
        let r = run_cmd(
            std::process::Command::new(&opt)
                .args(["-O2", "-o"])
                .arg(&bc)
                .arg(&src),
            "opt",
        )
        .and_then(|_| {
            run_cmd(
                std::process::Command::new(&llc)
                    .args(["-O2", "-filetype=obj", "-relocation-model=pic", "-o"])
                    .arg(&obj)
                    .arg(&bc),
                "llc",
            )
        });
        if let Err(e) = r {
            panic!("{name}: {e}\n{text}");
        }
        objs.push(obj);
    }
    let so = dir.join("t.so");
    run_cmd(
        std::process::Command::new("cc")
            .args(["-shared", "-o"])
            .arg(&so)
            .args(&objs)
            .arg("-lm"),
        "cc",
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    let path = CString::new(so.to_str().unwrap()).unwrap();
    let h = unsafe { dlopen(path.as_ptr(), RTLD_NOW) };
    if h.is_null() {
        let e = unsafe { std::ffi::CStr::from_ptr(dlerror()) };
        panic!("{name}: dlopen: {e:?}");
    }
    let cb = CString::new("tcx_cb").unwrap();
    let slot = unsafe { dlsym(h, cb.as_ptr()) } as *mut usize;
    assert!(!slot.is_null(), "{name}: no tcx_cb");
    unsafe { *slot = callee as *const () as usize };
    let fns = entries
        .iter()
        .map(|e| {
            let s = CString::new(format!("t_{e:x}")).unwrap();
            let p = unsafe { dlsym(h, s.as_ptr()) };
            assert!(!p.is_null(), "{name}: no t_{e:x}");
            unsafe { std::mem::transmute::<*mut c_void, TFn>(p) }
        })
        .collect();
    // The object stays loaded (the test process ends soon); the files go.
    let _ = std::fs::remove_dir_all(&dir);
    Some(Loaded { fns })
}

/// The second module: tcc_X for the callees, tcir_dispatch, and tcir_xmm_off, all through
/// `tcx_cb` (which the test points at `callee`).
fn stubs(callees: &BTreeSet<u32>) -> String {
    let mut s = String::from("@tcx_cb = global ptr null\n");
    s += &format!(
        "@tcir_xmm_off = global i64 {}\n",
        runtime::tcir::tcir_xmm_off
    );
    let names = callees
        .iter()
        .map(|t| format!("tcc_{t:x}"))
        .chain(["tcir_dispatch".to_string()]);
    for n in names {
        s += &format!(
            "define i32 @{n}(ptr %st, i32 %e) {{\n  %p = load ptr, ptr @tcx_cb\n  %r = call i32 %p(ptr %st, i32 %e)\n  ret i32 %r\n}}\n"
        );
    }
    s
}

/// Doubles of interest for the x87 stack: signs, zeros, infinities, quiet NaNs, denormals,
/// values that round (as integers and to singles), the int16/int32 edges.
const DVALS: [f64; 16] = [
    1.0,
    -1.5,
    0.0,
    -0.0,
    f64::INFINITY,
    f64::NEG_INFINITY,
    2.5,
    -3.5,
    1e-310,
    123456.789,
    -2147483648.5,
    32767.5,
    0.1,
    1e300,
    -7.0,
    3.0,
];

/// Words of interest for the data window: singles, the halves of doubles, integers.
const WVALS: [u32; 16] = [
    0x3f80_0000,
    0xbfc0_0000,
    0x0000_0000,
    0x8000_0000,
    0x7f80_0000,
    0x4049_0fdb,
    0x7fc0_0000,
    0x0000_0001,
    0x4000_0000,
    0x3ff8_0000,
    0xffff_ffff,
    0x0000_7fff,
    0x1234_5678,
    0x4120_0000,
    0xc2c8_0000,
    0x3eaa_aaab,
];

/// The state a run starts from (`k`: the variant): GPRs (esi, edi at DATA), the x87 stack at
/// depth k % 4 (top 8 - depth) with DVALS, the control word's rounding mode by k / 4 % 4, the
/// condition codes, xmm0-7, and the data window.
fn init(ctx: &mut Context, k: usize) {
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ecx, r.edx, r.ebx) = (
        WVALS[k % 16],
        (k as u32 % 5) + 1,
        WVALS[(k + 3) % 16],
        k as u32,
    );
    (r.esi, r.edi, r.ebp) = (DATA, DATA + 0x100, 0x0bad_f00d);
    r.esp = STACK;
    // The flags at a tc function's own entry (runtime tcir::enter).
    ctx.cpu.flags = Flags::empty();
    let f = &mut ctx.cpu.fpu;
    *f = runtime::FPU::default();
    let depth = k % 4;
    for d in 0..depth {
        f.push(DVALS[(k + 5 * d) % 16]);
    }
    f.control = 0x037f | (((k / 4 % 4) as u16) << 10);
    f.cc = [0x0000, 0x4100, 0x0100, 0x4500][k % 4];
    for (n, x) in ctx.cpu64.xmm.iter_mut().take(8).enumerate() {
        let lane = |l: usize| WVALS[(k + 3 * n + l) % 16] as u128;
        *x = lane(0) | lane(1) << 32 | lane(2) << 64 | lane(3) << 96;
    }
    for w in 0..DATA_LEN / 4 {
        let v = WVALS[(k + w as usize * 7) % 16];
        ctx.memory.write::<u32>(DATA + w * 4, v);
    }
    // Doubles at DATA+0x80.. (8 of them).
    for d in 0..8u32 {
        let v = DVALS[(k + 3 * d as usize) % 16].to_bits();
        ctx.memory.write::<u64>(DATA + 0x80 + 8 * d, v);
    }
    for a in (STACK_LO..STACK).step_by(4) {
        ctx.memory.write::<u32>(a, 0x5a5a_5a5a);
    }
    ctx.memory.write::<u32>(STACK, DONE);
}

#[derive(PartialEq, Debug)]
struct Out {
    ret: u32,
    regs: [u32; 8],
    flags: u32,
    fpu: (usize, [u64; 8], u16, u16),
    xmm: [u128; 8],
    mem: Vec<u8>,
}

fn out(ctx: &Context, ret: u32) -> Out {
    let g = &ctx.cpu.regs;
    let f = &ctx.cpu.fpu;
    let mut mem = Vec::new();
    for a in (DATA..DATA + DATA_LEN).chain(STACK_LO..STACK + 4) {
        mem.push(ctx.memory.read::<u8>(a));
    }
    let mut xmm = [0u128; 8];
    xmm.copy_from_slice(&ctx.cpu64.xmm[..8]);
    Out {
        ret,
        regs: [g.eax, g.ecx, g.edx, g.ebx, g.esi, g.edi, g.esp, g.ebp],
        flags: ctx.cpu.flags.bits(),
        fpu: (f.st_top, f.st.map(f64::to_bits), f.control, f.cc),
        xmm,
        mem,
    }
}

/// What differs between the compiled run (`c`) and the interpreter's (`i`).
fn diff(c: &Out, i: &Out, flags_mask: u32) -> Vec<String> {
    let mut bad = Vec::new();
    if c.ret != i.ret {
        bad.push(format!("returned to {:#x}, interp {:#x}", c.ret, i.ret));
    }
    if c.regs != i.regs {
        bad.push(format!("regs {:x?} interp {:x?}", c.regs, i.regs));
    }
    if c.flags & flags_mask != i.flags & flags_mask {
        bad.push(format!("flags {:#x} interp {:#x}", c.flags, i.flags));
    }
    if c.fpu != i.fpu {
        bad.push(format!("x87 {:x?} interp {:x?}", c.fpu, i.fpu));
    }
    if c.xmm != i.xmm {
        bad.push(format!("xmm {:x?} interp {:x?}", c.xmm, i.xmm));
    }
    if let Some(o) = (0..c.mem.len()).find(|&o| c.mem[o] != i.mem[o]) {
        let a = if (o as u32) < DATA_LEN {
            DATA + o as u32
        } else {
            STACK_LO + (o as u32 - DATA_LEN)
        };
        bad.push(format!(
            "byte {a:#x}: {:#x} interp {:#x}",
            c.mem[o], i.mem[o]
        ));
    }
    bad
}

/// The flags the IR models (CF PF ZF SF OF; front.rs has no AF): what a function leaves for its
/// caller is compared (fcomi, sahf).
const ARITH: u32 = 0x8c5;

/// Lower and compile every case into one module, then run each from `runs` starting states,
/// compiled against the interpreter. Panics on a case that doesn't lower whole or differs.
pub(crate) fn check(name: &str, cases: Vec<Fun>, runs: usize) {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let mut slot = 0u32;
    let mut entries = Vec::new();
    let mut regions = Vec::new();
    let mut callees = BTreeSet::new();
    // Each case's block starts: its dispatch entries in the runtime (tc's FUNCS), where an
    // exit to the interpreter (EXIT_NEXT) would come straight back into the function.
    let mut starts = Vec::new();
    for f in &cases {
        let at = CODE + slot * SPAN;
        slot += 1;
        let mut cal_at = Vec::new();
        for c in &f.callees {
            let a = CODE + slot * SPAN;
            slot += 1;
            let b = assemble(c, a, &f.name);
            for (o, x) in b.iter().enumerate() {
                ctx.memory.write::<u8>(a + o as u32, *x);
            }
            cal_at.push(a);
        }
        assert!(CODE + slot * SPAN <= DATA, "too many cases");
        let (b, targets) = assemble_labels(&f.body, at, &f.name, f.table.as_ref().map(|t| &t.1));
        for (o, x) in b.iter().enumerate() {
            ctx.memory.write::<u8>(at + o as u32, *x);
        }
        let blocks = blocks_of(&b, at, &targets);
        starts.push(blocks.iter().map(|(p, _)| *p).collect::<BTreeSet<u32>>());
        let mut jumps = std::collections::HashMap::new();
        if let Some((t, _)) = &f.table {
            for (o, x) in targets.iter().enumerate() {
                ctx.memory.write::<u32>(t + 4 * o as u32, *x);
            }
            for i in blocks.iter().flat_map(|(_, v)| v) {
                if i.mnemonic() == iced_x86::Mnemonic::Jmp
                    && i.op0_kind() == OpKind::Memory
                    && i.memory_displacement32() == *t
                {
                    jumps.insert(i.ip32(), targets.clone());
                }
            }
            assert!(!jumps.is_empty(), "{}: no jmp reads the table", f.name);
        }
        let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let formed = front::tcfn::form(at, &refs)
            .unwrap_or_else(|e| panic!("{}: not formed: {e:?}", f.name))
            .with_jumps(jumps);
        let (r, st) = front::tcfn::lower(&formed);
        assert_eq!(st.fallbacks, 0, "{}: falls back", f.name);
        ir::verify(&r).unwrap_or_else(|e| panic!("{}: {e}", f.name));
        llvm::tc_check(&r).unwrap_or_else(|e| panic!("{}: tc_check: {e}", f.name));
        callees.extend(cal_at);
        entries.push(at);
        regions.push(r);
    }
    let known = callees.clone();
    let resolve = move |t: u32| known.contains(&t).then(|| format!("tcc_{t:x}"));
    let refs: Vec<&ir::Region> = regions.iter().collect();
    let ll = llvm::module_tc(&refs, &resolve);
    let Some(m) = load(&ll, &stubs(&callees), name, &entries) else {
        return;
    };
    let mem = ctx.memory.base_ptr();
    let stp =
        unsafe { (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    for ((f, starts), (&e, t)) in cases.iter().zip(&starts).zip(entries.iter().zip(&m.fns)) {
        let mut left = 0;
        for k in 0..runs {
            init(&mut ctx, k);
            let x = unsafe { t(stp, mem, e) };
            let (kind, pc) = ((x >> 32) as u32, x as u32);
            let pc = match kind {
                ir::EXIT_RET => pc,
                ir::EXIT_NEXT | ir::EXIT_JUMP if f.leaves => {
                    assert!(
                        kind != ir::EXIT_NEXT || !starts.contains(&pc),
                        "{}, run {k}: leaves at {pc:#x}, a block start (dispatch would re-enter)",
                        f.name
                    );
                    left += 1;
                    interp(&mut ctx, pc, 100_000)
                        .unwrap_or_else(|er| panic!("{}, run {k}: after the exit: {er}", f.name))
                }
                _ => panic!("{}, run {k}: exit kind {kind} at {pc:#x}", f.name),
            };
            let c = out(&ctx, pc);
            init(&mut ctx, k);
            let ret = interp(&mut ctx, e, 100_000).unwrap_or_else(|er| panic!("{}: {er}", f.name));
            let i = out(&ctx, ret);
            let bad = diff(&c, &i, ARITH);
            assert!(bad.is_empty(), "{}, run {k}: {}", f.name, bad.join("; "));
        }
        assert!(!f.leaves || left > 0, "{}: no run left mid-way", f.name);
    }
}

fn b(f: impl Fn(&mut CodeAssembler) -> Result<(), IcedError> + 'static) -> Asm {
    case("", f).1
}

/// The memory and register forms of the x87 arithmetic, loads and stores (m32, m64, st(i),
/// popping), from every depth 0-3 and rounding mode.
#[test]
fn tc_x87_arith() {
    let mut v = Vec::new();
    v.push(fun(
        "fld fmul fadd fstp m32",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fmul(dword_ptr(esi + 4))?;
            a.fadd(dword_ptr(esi + 8))?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "m64 sub subr div divr",
        b(|a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.fsub(qword_ptr(esi + 0x88))?;
            a.fsubr(qword_ptr(esi + 0x90))?;
            a.fdiv(qword_ptr(esi + 0x98))?;
            a.fdivr(qword_ptr(esi + 0xa0))?;
            a.fst(qword_ptr(edi))?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "st(i) forms and pops",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fld(dword_ptr(esi + 4))?;
            a.fld(qword_ptr(esi + 0x80))?;
            a.fmul_2(st0, st2)?;
            a.fadd_2(st1, st0)?;
            a.fsubp(st2, st0)?;
            a.fdivrp(st1, st0)?;
            a.fxch(st0, st1)?;
            a.fsubr_2(st0, st1)?;
            a.fdiv_2(st1, st0)?;
            a.fstp(dword_ptr(edi))?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "unary and constants",
        b(|a| {
            a.fld1()?;
            a.fldz()?;
            a.fld(dword_ptr(esi + 12))?;
            a.fabs()?;
            a.fsqrt()?;
            a.fchs()?;
            a.faddp(st1, st0)?;
            a.fmulp(st1, st0)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "integers in and out",
        b(|a| {
            a.fild(dword_ptr(esi + 0x2c))?;
            a.fild(word_ptr(esi + 0x2c))?;
            a.fild(qword_ptr(esi + 0x80))?;
            a.fmulp(st1, st0)?;
            a.faddp(st1, st0)?;
            a.fist(word_ptr(edi))?;
            a.fist(dword_ptr(edi + 4))?;
            a.fld(qword_ptr(esi + 0x88))?;
            a.fistp(dword_ptr(edi + 8))?;
            a.fistp(qword_ptr(edi + 16))?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "leaves a result in st0",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fmul_2(st0, st0)?;
            a.ret()
        }),
        vec![],
    ));
    check("tc_x87_arith", v, 32);
}

/// The compare idioms: fcom/fcomp/fcompp/fucom*/ftst-free MSVC patterns through fnstsw ax and
/// test ah / sahf, branches on the result, and fnstsw m16.
#[test]
fn tc_x87_compare() {
    let mut v = Vec::new();
    for (k, test) in [0x41u32, 0x01, 0x05, 0x44, 0x40].into_iter().enumerate() {
        v.push(fun(
            &format!("fcomp m32; fnstsw ax; test ah, {test:#x}; jcc ({k})"),
            b(move |a| {
                let mut yes = a.create_label();
                let mut end = a.create_label();
                a.fld(dword_ptr(esi + 4 * k as i32))?;
                a.fcomp(dword_ptr(esi + 0x10))?;
                a.fnstsw(ax)?;
                a.test(ah, test)?;
                a.jne(yes)?;
                a.mov(eax, 1)?;
                a.jmp(end)?;
                a.set_label(&mut yes)?;
                a.mov(eax, 2)?;
                a.set_label(&mut end)?;
                a.ret()
            }),
            vec![],
        ));
    }
    v.push(fun(
        "fucompp; fnstsw ax; sahf; ja",
        b(|a| {
            let mut yes = a.create_label();
            a.fld(qword_ptr(esi + 0x80))?;
            a.fld(qword_ptr(esi + 0x88))?;
            a.fucompp()?;
            a.fnstsw(ax)?;
            a.sahf()?;
            a.mov(ecx, 0)?;
            a.ja(yes)?;
            a.mov(ecx, 7)?;
            a.set_label(&mut yes)?;
            a.ret()
        }),
        vec![],
    ));
    v.push(fun(
        "fcom st(1); fcomp m64; fucom; fucomp; fnstsw m16",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fld(dword_ptr(esi + 8))?;
            a.fcom_2(st0, st1)?;
            a.fnstsw(word_ptr(edi))?;
            a.fcomp(qword_ptr(esi + 0x80))?;
            a.fnstsw(word_ptr(edi + 2))?;
            a.fld(dword_ptr(esi + 0x18))?;
            a.fucom(st0, st1)?;
            a.fnstsw(word_ptr(edi + 4))?;
            a.fucomp(st0, st1)?;
            a.fnstsw(ax)?;
            a.fcompp()?;
            a.fnstsw(word_ptr(edi + 6))?;
            a.ret()
        }),
        vec![],
    ));
    check("tc_x87_compare", v, 32);
}

/// The call boundary (llvm.rs vec_copy): x87 values live across a call, a callee that returns
/// a float in st0 (pushes), one that takes st0 (pops), one that changes the control word, and
/// xmm across a call.
/// div and idiv, 8, 16 and 32 bits, register and memory divisors (never 0: the interpreter's
/// default handler panics there): defined divisions in place, and divide errors (quotients
/// too wide, idiv's INT_MIN / -1) leaving at the instruction for the interpreter to deliver.
#[test]
fn tc_divide() {
    let v = divide_cases()
        .into_iter()
        .map(|(name, leaves, body)| Fun {
            leaves,
            ..fun(&name, body, Vec::new())
        })
        .collect();
    check("tc_divide", v, 32);
}

/// (name, whether some runs leave, body).
fn divide_cases() -> Vec<(String, bool, Asm)> {
    let ok = |name: &str, body: Asm| (name.to_string(), false, body);
    let leaves = |name: &str, body: Asm| (name.to_string(), true, body);
    vec![
        ok(
            "xor edx; div ecx; div m32",
            b(|a| {
                a.xor(edx, edx)?;
                a.div(ecx)?;
                a.mov(ebx, dword_ptr(esi + 4))?;
                a.or(ebx, 0x10)?;
                a.mov(dword_ptr(edi), ebx)?;
                a.xor(edx, edx)?;
                a.div(dword_ptr(edi))?;
                a.ret()
            }),
        ),
        ok(
            "cdq; idiv ecx, -ecx, m32",
            b(|a| {
                a.cdq()?;
                a.idiv(ecx)?;
                a.neg(ecx)?;
                a.cdq()?;
                a.idiv(ecx)?;
                a.mov(ebx, dword_ptr(esi + 8))?;
                a.or(ebx, 3)?;
                a.mov(dword_ptr(edi + 4), ebx)?;
                a.cdq()?;
                a.idiv(dword_ptr(edi + 4))?;
                a.ret()
            }),
        ),
        leaves(
            "div ecx with edx as is",
            b(|a| {
                a.mov(ebx, ecx)?;
                a.div(ebx)?;
                a.add(eax, 1)?;
                a.ret()
            }),
        ),
        leaves(
            "idiv by -1 and edx as is",
            b(|a| {
                a.mov(ebx, edx)?;
                a.cdq()?;
                a.or(ecx, -1)?;
                a.idiv(ecx)?;
                a.mov(edx, ebx)?;
                a.mov(ecx, 7)?;
                a.idiv(ecx)?;
                a.ret()
            }),
        ),
        leaves(
            "div/idiv cx, cl (16, 8 bits)",
            b(|a| {
                a.mov(ebx, eax)?;
                a.div(cx)?;
                a.mov(dword_ptr(edi), eax)?;
                a.mov(dword_ptr(edi + 4), edx)?;
                a.mov(eax, ebx)?;
                a.idiv(cx)?;
                a.mov(dword_ptr(edi + 8), eax)?;
                a.mov(eax, ebx)?;
                a.div(cl)?;
                a.mov(dword_ptr(edi + 12), eax)?;
                a.mov(eax, ebx)?;
                a.idiv(cl)?;
                a.mov(dword_ptr(edi + 16), eax)?;
                a.mov(dl, byte_ptr(esi + 3))?;
                a.or(dl, 1)?;
                a.mov(byte_ptr(edi + 20), dl)?;
                a.movsx(eax, bl)?;
                a.idiv(byte_ptr(edi + 20))?;
                a.ret()
            }),
        ),
    ]
}

/// One-operand imul, 8, 16 and 32 bits, register and memory: the products and CF = OF.
fn imul1_cases() -> Vec<(String, Asm)> {
    vec![
        case("imul ecx; adc", |a| {
            a.imul(ecx)?;
            a.adc(ebx, 0)?;
            a.ret()
        }),
        case("imul m32; seto", |a| {
            a.imul(dword_ptr(esi + 4))?;
            a.seto(bl)?;
            a.ret()
        }),
        case("imul cx; setc", |a| {
            a.imul(cx)?;
            a.setb(bl)?;
            a.ret()
        }),
        case("imul m16", |a| {
            a.imul(word_ptr(esi + 8))?;
            a.ret()
        }),
        case("imul cl; adc", |a| {
            a.imul(cl)?;
            a.adc(ebx, 0)?;
            a.ret()
        }),
        case("imul m8", |a| {
            a.imul(byte_ptr(esi + 1))?;
            a.ret()
        }),
    ]
}

#[test]
fn tc_imul1() {
    let v = imul1_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_imul1", v, 32);
}

#[test]
fn jit_imul1() {
    crate::tests_exec::check(imul1_cases(), true);
}

/// A trap (ud2, int n) mid-block stops the block before it: the function lowers and runs when
/// the trap's path isn't taken. One at the start of a block is refused (its address is a
/// dispatch entry of the function: leaving there would come straight back).
#[test]
fn tc_trap() {
    let v = vec![fun(
        "jne past ud2, int 0x2e",
        b(|a| {
            let mut past = a.create_label();
            let mut past2 = a.create_label();
            a.cmp(esp, 0)?;
            a.jne(past)?;
            a.mov(eax, 1)?;
            a.ud2()?;
            a.set_label(&mut past)?;
            a.add(eax, ecx)?;
            a.cmp(esp, 0)?;
            a.jne(past2)?;
            a.inc(eax)?;
            a.int(0x2e)?;
            a.mov(ecx, 2)?;
            a.set_label(&mut past2)?;
            a.ret()
        }),
        Vec::new(),
    )];
    check("tc_trap", v, 8);
    let code = assemble(
        &b(|a| {
            let mut l = a.create_label();
            a.cmp(esp, 0)?;
            a.jne(l)?;
            a.set_label(&mut l)?;
            a.ud2()?;
            a.ret()
        }),
        CODE,
        "trap first",
    );
    let blocks = blocks_of(&code, CODE, &[]);
    let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let e = front::tcfn::form(CODE, &refs)
        .err()
        .expect("formed a trap at a block's start");
    assert_eq!(e.why, "trap at a block's start");
}

/// A div first in a block is refused, as a trap is (its divide error would leave there).
#[test]
fn tc_div_first() {
    let code = assemble(
        &b(|a| {
            let mut l = a.create_label();
            a.cmp(esp, 0)?;
            a.jne(l)?;
            a.set_label(&mut l)?;
            a.div(ecx)?;
            a.ret()
        }),
        CODE,
        "div first",
    );
    let blocks = blocks_of(&code, CODE, &[]);
    let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let e = front::tcfn::form(CODE, &refs)
        .err()
        .expect("formed a div at a block's start");
    assert_eq!(e.why, "div at a block's start");
}

/// The rep string forms (tc's End::Rep blocks): counts 0-5 from ecx, both directions, repe
/// and repne stopping on ZF or the count, the flags kept through a rep that runs no iteration,
/// a rep first in the function, code before and after.
#[test]
fn tc_rep_string() {
    let v = vec![
        fun(
            "rep stosb first; rep movsd",
            b(|a| {
                a.rep().stosb()?;
                a.mov(esi, DATA as i32)?;
                a.mov(edi, (DATA + 0x100) as i32)?;
                a.mov(ecx, ebx)?;
                a.and(ecx, 7)?;
                a.rep().movsd()?;
                a.add(eax, ecx)?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "rep stosd, stosw; zero count",
            b(|a| {
                a.rep().stosd()?;
                a.mov(ecx, 3)?;
                a.rep().stosw()?;
                a.mov(ecx, 0)?;
                a.rep().movsd()?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "std; rep movsb; cld",
            b(|a| {
                a.add(esi, 0x20)?;
                a.add(edi, 0x20)?;
                a.std()?;
                a.rep().movsb()?;
                a.cld()?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "repe cmpsb (memcmp)",
            b(|a| {
                a.push(ecx)?;
                a.mov(ecx, 8)?;
                a.rep().movsb()?;
                a.and(ebx, 7)?;
                a.mov(edi, (DATA + 0x100) as i32)?;
                a.mov(byte_ptr(edi + ebx), 0x77)?;
                a.mov(esi, DATA as i32)?;
                a.pop(ecx)?;
                a.add(ecx, 4)?;
                a.repe().cmpsb()?;
                a.setb(bl)?;
                a.setz(bh)?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "repne scasb (strlen)",
            b(|a| {
                a.and(ebx, 0x1f)?;
                a.mov(byte_ptr(esi + ebx + 3), 0)?;
                a.mov(edi, esi)?;
                a.or(ecx, -1)?;
                a.xor(eax, eax)?;
                a.repne().scasb()?;
                a.not(ecx)?;
                a.dec(ecx)?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "rep last in a block; overlapping movsb (a smear)",
            b(|a| {
                let mut top = a.create_label();
                let mut after = a.create_label();
                a.and(ebx, 3)?;
                a.inc(ebx)?;
                a.mov(esi, DATA as i32)?;
                // Never taken: makes the code after the rep a block of its own.
                a.cmp(esp, 0)?;
                a.je(after)?;
                a.set_label(&mut top)?;
                a.lea(edi, dword_ptr(esi + 1))?;
                a.mov(ecx, 9)?;
                a.rep().movsb()?;
                a.set_label(&mut after)?;
                a.dec(ebx)?;
                a.jne(top)?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "std in a block before the string ops",
            b(|a| {
                let mut l = a.create_label();
                a.add(esi, 0x20)?;
                a.add(edi, 0x20)?;
                a.std()?;
                a.cmp(esp, 0)?;
                a.jne(l)?;
                a.nop()?;
                a.set_label(&mut l)?;
                a.lodsd()?;
                a.stosb()?;
                a.mov(ecx, 3)?;
                a.rep().movsw()?;
                a.cld()?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "flags through a rep of no iteration",
            b(|a| {
                a.cmp(eax, edx)?;
                a.mov(ecx, 0)?;
                a.repe().cmpsd()?;
                a.setb(bl)?;
                a.setz(bh)?;
                a.cmp(edx, eax)?;
                a.mov(ecx, 0)?;
                a.repne().scasd()?;
                a.ret()
            }),
            Vec::new(),
        ),
    ];
    check("tc_rep_string", v, 32);
}

/// One iteration of each string instruction, both directions (tc and the JIT).
fn string1_cases() -> Vec<(String, Asm)> {
    let mut v = Vec::new();
    for down in [false, true] {
        v.push(case(format!("lods stos movs, df {down}"), move |a| {
            if down {
                a.std()?;
            }
            a.lodsd()?;
            a.stosw()?;
            a.movsb()?;
            a.lodsw()?;
            a.stosb()?;
            a.movsd()?;
            a.lodsb()?;
            a.stosd()?;
            a.movsw()?;
            a.cld()?;
            a.ret()
        }));
        v.push(case(format!("cmps scas; flags, df {down}"), move |a| {
            if down {
                a.std()?;
            }
            a.cmpsb()?;
            a.setb(bl)?;
            a.scasd()?;
            a.seto(bh)?;
            a.cmpsw()?;
            a.adc(ecx, 0)?;
            a.cmpsd()?;
            a.sets(dl)?;
            a.scasb()?;
            a.cld()?;
            a.ret()
        }));
    }
    v
}

#[test]
fn tc_string1() {
    let v = string1_cases()
        .into_iter()
        .map(|(n, body)| fun(&n, body, Vec::new()))
        .collect();
    check("tc_string1", v, 32);
}

#[test]
fn jit_string1() {
    crate::tests_exec::check(string1_cases(), true);
}

/// A jump table: every index (ebx & 7) through `cmp; ja; jmp [eax*4+table]`, cases that return,
/// fall into the next, run x87 code, jump back to the dispatch (back edges into the table's
/// block) or to the default; one target twice in the table.
#[test]
fn tc_jump_table() {
    let labels: Labels = Rc::new(RefCell::new(Vec::new()));
    let l = labels.clone();
    let body: Asm = Box::new(move |a| {
        let mut top = a.create_label();
        let mut dflt = a.create_label();
        let mut c: Vec<CodeLabel> = (0..6).map(|_| a.create_label()).collect();
        a.mov(eax, ebx)?;
        a.and(eax, 7)?;
        a.set_label(&mut top)?;
        a.cmp(eax, 6)?;
        a.ja(dflt)?;
        a.jmp(dword_ptr(eax * 4 + TABLE as i32))?;
        a.set_label(&mut c[0])?;
        a.add(edx, 1)?;
        a.ret()?;
        a.set_label(&mut c[1])?;
        a.fld(qword_ptr(esi + 0x80))?;
        a.fadd(qword_ptr(esi + 0x88))?;
        a.fstp(qword_ptr(edi + 8))?;
        a.set_label(&mut c[2])?;
        a.xor(edx, ecx)?;
        a.mov(dword_ptr(edi), edx)?;
        a.ret()?;
        a.set_label(&mut c[3])?;
        a.dec(ecx)?;
        a.mov(eax, ecx)?;
        a.and(eax, 1)?;
        a.jmp(top)?;
        a.set_label(&mut c[4])?;
        a.lea(edx, edx + eax * 2)?;
        a.jmp(dflt)?;
        a.set_label(&mut c[5])?;
        a.mov(eax, 4)?;
        a.jmp(top)?;
        a.set_label(&mut dflt)?;
        a.sub(edx, 7)?;
        a.ret()?;
        // The table, once the labels are placed (a CodeLabel copy taken earlier stays unset).
        let mut v = l.borrow_mut();
        v.extend(c.iter().copied());
        v.push(c[2]);
        Ok(())
    });
    let cases = vec![Fun {
        name: "switch".into(),
        body,
        callees: Vec::new(),
        table: Some((TABLE, labels)),
        leaves: false,
    }];
    check("tc_jump_table", cases, 32);
}

#[test]
fn tc_x87_calls() {
    let mut v = Vec::new();
    v.push(fun(
        "st live across a call; the callee's st0 result",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.call(CODE as u64 + SPAN as u64)?;
            a.faddp(st1, st0)?;
            a.fstp(dword_ptr(edi))?;
            a.ret()
        }),
        vec![b(|a| {
            a.fld(dword_ptr(esi + 4))?;
            a.fmul(dword_ptr(esi + 8))?;
            a.ret()
        })],
    ));
    v.push(fun(
        "the callee pops st0 and sets the control word",
        b(|a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.fld(qword_ptr(esi + 0x88))?;
            a.call(CODE as u64 + 3 * SPAN as u64)?;
            a.fistp(dword_ptr(edi))?;
            a.ret()
        }),
        vec![b(|a| {
            a.fstp(qword_ptr(edi + 8))?;
            a.mov(word_ptr(edi + 0x40), 0x0f7f)?;
            a.fldcw(word_ptr(edi + 0x40))?;
            a.fucom(st0, st0)?;
            a.ret()
        })],
    ));
    v.push(fun(
        "compare codes across a call",
        b(|a| {
            a.fld(dword_ptr(esi))?;
            a.fcomp(dword_ptr(esi + 4))?;
            a.call(CODE as u64 + 5 * SPAN as u64)?;
            a.fnstsw(ax)?;
            a.ret()
        }),
        vec![b(|a| {
            a.fnstsw(ax)?;
            a.mov(word_ptr(edi), ax)?;
            a.fld(dword_ptr(esi + 8))?;
            a.fcomp(dword_ptr(esi + 12))?;
            a.ret()
        })],
    ));
    check("tc_x87_calls", v, 32);
}

/// sahf on the JIT's own engine (wasm) against the interpreter, from every flags/ah pairing
/// the inits give (eax's second byte), the flags it leaves read by jcc/setcc/adc.
#[test]
fn jit_sahf() {
    let cases = vec![
        case("sahf; setcc", |a| {
            a.sahf()?;
            a.setb(cl)?;
            a.sete(ch)?;
            a.setp(dl)?;
            a.sets(dh)?;
            a.seto(bl)?;
            a.ret()
        }),
        case("add; sahf; adc", |a| {
            a.add(ebx, eax)?;
            a.sahf()?;
            a.adc(ecx, 5)?;
            a.ret()
        }),
        case("fnstsw ax; sahf; jbe", |a| {
            let mut l = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fcomp(dword_ptr(esi + 4))?;
            a.fnstsw(ax)?;
            a.sahf()?;
            a.mov(ecx, 3)?;
            a.jbe(l)?;
            a.mov(ecx, 4)?;
            a.set_label(&mut l)?;
            a.ret()
        }),
    ];
    crate::tests_exec::check(cases, true);
}
