//! tc IR mode executed (issue 2424): tc functions (front::tcfn) through `llvm::module_tc`,
//! compiled by rustup's opt and llc into a shared object, run through `runtime::tcir::enter` on
//! a real Context, and compared with the interpreter stepping the same code: registers, the x87
//! stack, top and control word, xmm0-7, the data and the stack, and the address returned. The
//! callees run in the interpreter (Context::dispatch) behind the C entries, so a call's return
//! address push, its unwind-or-continue compare, enter's exit kinds and vec_copy's copies at
//! entry, before and after calls and at exits all show in the state. Unlike tests_ir's `llc`,
//! a missing opt, llc or cc fails the test.

use std::collections::HashSet;
use std::ffi::{CString, c_char, c_int, c_void};

use iced_x86::code_asm::*;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic};
use runtime::Context;
use runtime::interp_api::{Flow, step_instr};
use runtime::tcir::{self, TFn};

use crate::tests_exec::{DATA, STACK, serial, test_ctx};
use crate::{front, ir, llvm};

/// The return address the runs start with (no code: the interpreter stops there).
pub(crate) const DONE: u32 = 0xE_E000;

// The functions (lowered to IR) and their callees (interpreted).
/// x87, SSE and the control word across a direct and an indirect call.
const F_VEC: u32 = 0x1000;
/// A direct call whose callee returns elsewhere (RESUME): the unwind.
const F_UNWIND: u32 = 0x1100;
/// A tail jump out of the function (EXIT_JUMP).
const F_TAIL: u32 = 0x1200;
/// A call whose return address is no block of the function (EXIT_NEXT).
const F_NEXT: u32 = 0x1300;
/// Reads the x87 state and xmm0 the caller left, changes them, sets a new control word.
const C_DIRECT: u32 = 0x1400;
/// Reached through `call ecx` (tcir_dispatch).
const C_INDIRECT: u32 = 0x1480;
/// Returns to RESUME instead of its caller.
const C_UNWIND: u32 = 0x1500;
/// F_TAIL's target.
const C_TAIL: u32 = 0x1540;
/// C_UNWIND's return address (never run).
const RESUME: u32 = 0x1580;

pub(crate) type Code = Box<dyn Fn(&mut CodeAssembler) -> Result<(), IcedError>>;

fn code() -> Vec<(u32, Code)> {
    let d = |o: i32| dword_ptr(esi + o);
    let w = |o: i32| word_ptr(esi + o);
    vec![
        (
            F_VEC,
            Box::new(move |a: &mut CodeAssembler| {
                a.fld(d(0))?;
                a.fld(d(4))?;
                a.fxch(st0, st1)?;
                a.fldcw(w(8))?;
                a.addss(xmm0, d(12))?;
                a.mov(eax, 7)?;
                a.call(C_DIRECT as u64)?;
                a.fstp(d(0x20))?;
                a.fnstcw(w(0x24))?;
                a.movss(d(0x28), xmm0)?;
                a.mov(ecx, C_INDIRECT)?;
                a.call(ecx)?;
                a.fld(d(0x30))?;
                a.addss(xmm1, d(0))?;
                a.add(eax, ebx)?;
                a.ret()
            }) as Code,
        ),
        (
            F_UNWIND,
            Box::new(move |a: &mut CodeAssembler| {
                a.fld(d(0))?;
                a.fild(d(0x10))?;
                a.addss(xmm2, d(12))?;
                a.mov(eax, 1)?;
                a.call(C_UNWIND as u64)?;
                a.fstp(d(0x60))?;
                a.ret()
            }),
        ),
        (
            F_TAIL,
            Box::new(move |a: &mut CodeAssembler| {
                a.fld(d(4))?;
                a.addss(xmm3, d(0))?;
                a.add(eax, 9)?;
                a.jmp(C_TAIL as u64)
            }),
        ),
        (
            F_NEXT,
            Box::new(move |a: &mut CodeAssembler| {
                a.fld(d(0))?;
                a.mov(eax, 4)?;
                a.call(C_INDIRECT as u64)?;
                // Not given to tcfn: what EXIT_NEXT resumes at.
                a.fstp(d(0x78))?;
                a.add(eax, ebx)?;
                a.ret()
            }),
        ),
        (
            C_DIRECT,
            Box::new(move |a: &mut CodeAssembler| {
                a.fst(d(0x40))?;
                a.fnstcw(w(0x44))?;
                a.movss(d(0x48), xmm0)?;
                a.fxch(st0, st1)?;
                a.fld(d(12))?;
                a.fldcw(w(0x4c))?;
                a.mulss(xmm0, d(4))?;
                a.add(eax, 3)?;
                a.ret()
            }),
        ),
        (
            C_INDIRECT,
            Box::new(move |a: &mut CodeAssembler| {
                a.fst(d(0x50))?;
                a.movss(d(0x54), xmm1)?;
                a.add(eax, 100)?;
                a.ret()
            }),
        ),
        (
            C_UNWIND,
            Box::new(move |a: &mut CodeAssembler| {
                a.fstp(d(0x64))?;
                a.movss(d(0x68), xmm2)?;
                a.addss(xmm2, d(4))?;
                a.add(eax, 2)?;
                a.mov(dword_ptr(esp), RESUME)?;
                a.ret()
            }),
        ),
        (
            C_TAIL,
            Box::new(move |a: &mut CodeAssembler| {
                a.fstp(d(0x70))?;
                a.movss(d(0x74), xmm3)?;
                a.add(eax, 5)?;
                a.ret()
            }),
        ),
    ]
}

pub(crate) fn assemble(at: u32, f: &Code) -> Vec<u8> {
    let mut a = CodeAssembler::new(32).unwrap();
    f(&mut a).unwrap();
    a.assemble(at as u64).unwrap()
}

pub(crate) fn decode(at: u32, bytes: &[u8]) -> Vec<Instruction> {
    let mut d = Decoder::with_ip(32, bytes, at as u64, DecoderOptions::NONE);
    let mut v = Vec::new();
    while d.can_decode() {
        v.push(d.decode());
    }
    v
}

fn tool(name: &str) -> std::path::PathBuf {
    let out = std::process::Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .expect("rustc");
    let root = String::from_utf8(out.stdout).unwrap();
    let p = std::path::Path::new(root.trim())
        .join("lib/rustlib/x86_64-unknown-linux-gnu/bin")
        .join(name);
    assert!(
        p.exists(),
        "{}: rustup's llvm-tools are needed (rustup component add llvm-tools)",
        p.display()
    );
    p
}

fn run(cmd: &mut std::process::Command, what: &str) {
    let o = cmd
        .output()
        .unwrap_or_else(|e| panic!("{what}: {e} (opt, llc and cc are needed)"));
    assert!(
        o.status.success(),
        "{what}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

/// What compiled code's direct calls (`tcc_X`) run: the callee in the interpreter, as tc's
/// generated `tcc_X` runs its f_X.
pub(crate) extern "C-unwind" fn tcc(st: *mut u8, entry: u32) -> u32 {
    unsafe { tcir::shim(st, entry, |ctx, e| ctx.dispatch(e)) }
}

/// A direct callee that panics (issue 2429).
extern "C-unwind" fn tcc_panic(st: *mut u8, entry: u32) -> u32 {
    unsafe { tcir::shim(st, entry, |_, e| panic!("tcexec: callee {e:#x} panicked")) }
}

/// The C entries and offsets the module needs, which the test binary doesn't export: defined
/// here, forwarding to the runtime's (and `tcc`).
fn stubs(decls: &[String], tcc: usize) -> String {
    let fwd = |name: &str, to: usize| {
        format!(
            "define i32 @{name}(ptr %st, i32 %t) {{\n  %f = inttoptr i64 {to} to ptr\n  %r = call i32 %f(ptr %st, i32 %t)\n  ret i32 %r\n}}\n"
        )
    };
    let mut s = format!(
        "@tcir_xmm_off = global i64 {}\n@tcir_fpu_cw_off = global i64 {}\n@tcir_mmx_off = global i64 {}\n@tcir_mmx_stride = global i64 {}\n@tcir_func_cache_off = global i64 {}\n",
        tcir::tcir_xmm_off,
        tcir::tcir_fpu_cw_off,
        tcir::tcir_mmx_off,
        tcir::tcir_mmx_stride,
        tcir::tcir_func_cache_off
    );
    s += &fwd("tcir_dispatch", tcir::tcir_dispatch as *const () as usize);
    s += &format!(
        "define i64 @tcir_fist(i32 %w, i32 %c, double %a) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i64 %f(i32 %w, i32 %c, double %a)\n  ret i64 %r\n}}\n",
        tcir::tcir_fist as *const () as usize
    );
    s += &format!(
        "define double @tcir_x87(i32 %o, i32 %c, double %a, double %b) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call double %f(i32 %o, i32 %c, double %a, double %b)\n  ret double %r\n}}\n",
        tcir::tcir_x87 as *const () as usize
    );
    s += &format!(
        "define i32 @tcir_divide_error(ptr %st, i32 %a, i32 %n, i32 %y, i32 %o) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i32 %f(ptr %st, i32 %a, i32 %n, i32 %y, i32 %o)\n  ret i32 %r\n}}\n",
        tcir::tcir_divide_error as *const () as usize
    );
    s += &format!(
        "define i64 @tcir_trap(ptr %st, i32 %a) {{\n  %f = inttoptr i64 {} to ptr\n  %r = call i64 %f(ptr %st, i32 %a)\n  ret i64 %r\n}}\n",
        tcir::tcir_trap as *const () as usize
    );
    s += &format!(
        "define void @tcir_ret_flags_trap(ptr %st, i32 %a, i32 %e) {{\n  %f = inttoptr i64 {} to ptr\n  call void %f(ptr %st, i32 %a, i32 %e)\n  ret void\n}}\n",
        tcir::tcir_ret_flags_trap as *const () as usize
    );
    for d in decls.iter().filter(|d| d.starts_with("tcc_")) {
        s += &fwd(d, tcc);
    }
    s
}

/// The module's .ll compiled with the stubs into a shared object, loaded.
pub(crate) fn load(ll: &str, name: &str, tcc: usize) -> *mut c_void {
    crate::tests_tcexec_callargs::check(name, &[ll]);
    crate::tests_tcgeneric::check_loaded(name, &[ll]);
    // A directory per load: dlopen of a path already open hands back that library.
    static LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "theseus-jit-tcexec-{}-{n}-{name}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let decls: Vec<String> = ll
        .lines()
        .filter_map(|l| l.strip_prefix("declare i32 @"))
        .filter_map(|l| l.split('(').next())
        .map(str::to_string)
        .collect();
    let mut objs = Vec::new();
    for (stem, text) in [("r", ll.to_string()), ("stubs", stubs(&decls, tcc))] {
        let src = dir.join(format!("{stem}.ll"));
        std::fs::write(&src, &text).unwrap();
        let bc = dir.join(format!("{stem}.bc"));
        let o = dir.join(format!("{stem}.o"));
        let opt = tool("opt");
        crate::tests_tcexec_opt::optimize(opt.as_ref(), &text, &src, &bc, &[]);
        run(
            std::process::Command::new(tool("llc"))
                .args(crate::tests_tcexec_opt::llc_args(&text))
                .args(["-filetype=obj", "-relocation-model=pic", "-o"])
                .arg(&o)
                .arg(&bc),
            &format!("llc {stem}.ll"),
        );
        objs.push(o);
    }
    let so = dir.join("tc.so");
    run(
        std::process::Command::new("cc")
            .arg("-shared")
            .arg("-o")
            .arg(&so)
            .args(&objs),
        "cc -shared",
    );
    let path = CString::new(so.to_str().unwrap()).unwrap();
    // RTLD_NOW | RTLD_LOCAL.
    let h = unsafe { dlopen(path.as_ptr(), 2) };
    assert!(!h.is_null(), "dlopen: {:?}", unsafe {
        std::ffi::CStr::from_ptr(dlerror())
    });
    h
}

pub(crate) fn sym(h: *mut c_void, pc: u32) -> TFn {
    let name = CString::new(format!("t_{pc:x}")).unwrap();
    let p = unsafe { dlsym(h, name.as_ptr()) };
    assert!(!p.is_null(), "no t_{pc:x}");
    unsafe { std::mem::transmute::<*mut c_void, TFn>(p) }
}

/// The state compared after a run.
#[derive(PartialEq, Debug)]
pub(crate) struct Snap {
    pc: u32,
    regs: [u32; 8],
    top: usize,
    st: [u64; 8],
    cw: u16,
    xmm: [u128; 8],
    data: Vec<u32>,
    stack: Vec<u32>,
}

pub(crate) fn snap(ctx: &Context, pc: u32) -> Snap {
    let r = &ctx.cpu.regs;
    let f = &ctx.cpu.fpu;
    Snap {
        pc,
        regs: [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi],
        top: f.st_top,
        st: f.st.map(f64::to_bits),
        cw: f.control,
        xmm: std::array::from_fn(|k| ctx.cpu64.xmm[k]),
        data: (0..0x20)
            .map(|k| ctx.memory.read::<u32>(DATA + 4 * k))
            .collect(),
        stack: (0..0x10)
            .map(|k| ctx.memory.read::<u32>(STACK - 0x3c + 4 * k))
            .collect(),
    }
}

/// The starting state: non-default x87 (two values on the stack, a control word of its own),
/// xmm0-7 and the data.
pub(crate) fn reset(ctx: &mut Context) {
    let r = &mut ctx.cpu.regs;
    (r.eax, r.ecx, r.edx, r.ebx, r.ebp, r.esi, r.edi) =
        (0x10, 0x20, 0x30, 0x4000, 0x5000, DATA, DATA + 0x100);
    r.esp = STACK;
    ctx.cpu.flags = runtime::Flags::empty();
    let f = &mut ctx.cpu.fpu;
    f.st = [0.0; 8];
    f.st_top = 6;
    f.st[6] = 10.0;
    f.st[7] = -20.5;
    f.control = 0x037f;
    for (k, x) in ctx.cpu64.xmm.iter_mut().take(8).enumerate() {
        let l = |i: u32| (1.0f32 + k as f32 + i as f32 / 4.0).to_bits() as u128;
        *x = l(0) | l(1) << 32 | l(2) << 64 | l(3) << 96;
    }
    for k in 0..0x40 {
        ctx.memory.write::<u32>(DATA + 4 * k, 0);
    }
    for k in 0..0x10 {
        ctx.memory.write::<u32>(STACK - 0x3c + 4 * k, 0);
    }
    ctx.memory.write::<u32>(STACK, DONE);
    let mut fl = |a: u32, v: f32| ctx.memory.write::<u32>(a, v.to_bits());
    fl(DATA, 1.5);
    fl(DATA + 4, 2.25);
    fl(DATA + 12, 0.5);
    fl(DATA + 0x30, 3.0);
    ctx.memory.write::<u32>(DATA + 0x10, 7);
    ctx.memory.write::<u16>(DATA + 8, 0x027f);
    ctx.memory.write::<u16>(DATA + 0x4c, 0x0e7f);
    ctx.depth = 0;
    ctx.unwinding = false;
}

/// The interpreter from `pc` until it reaches DONE or RESUME.
pub(crate) fn interp(ctx: &mut Context, mut pc: u32) -> u32 {
    for _ in 0..100_000 {
        if pc == DONE || pc == RESUME {
            return pc;
        }
        let bytes = ctx.memory.read::<[u8; 15]>(pc);
        let ins = Decoder::with_ip(32, &bytes, pc as u64, DecoderOptions::NONE).decode();
        let next = ins.next_ip32();
        match step_instr(ctx, &ins) {
            Flow::Next => pc = next,
            Flow::Jump(t) | Flow::Fault(t) | Flow::Ret(t) => pc = t,
            Flow::Call(t) => {
                ctx.push32(next);
                pc = t;
            }
            Flow::Call16(t) => {
                ctx.push16_flat(next as u16);
                pc = t;
            }
        }
    }
    panic!("interpreter: no end at {pc:#x}");
}

/// An --abi-trust Rust caller's frame after its call returned `to` instead of `next`
/// (tc func.rs: `if !ctx.unwinding { regs.spill(..); ctx.unwinding = true; }`): its locals
/// (`stale`) go back only if nobody below wrote theirs.
fn abi_trust_caller(ctx: &mut Context, to: u32, next: u32, stale: runtime::Regs) {
    if to != next && !ctx.unwinding {
        ctx.cpu.regs = stale;
        ctx.unwinding = true;
    }
}

/// The functions lowered into one module (their code put in `ctx`).
fn module(ctx: &mut Context) -> String {
    let mut regions = Vec::new();
    for (at, f) in code() {
        let bytes = assemble(at, &f);
        for (o, b) in bytes.iter().enumerate() {
            ctx.memory.write::<u8>(at + o as u32, *b);
        }
        if at >= C_DIRECT {
            continue;
        }
        let mut ins = decode(at, &bytes);
        if at == F_NEXT {
            // Up to its call: the call's return address is no block of the function.
            let k = ins.iter().position(|i| i.is_call_near()).unwrap();
            ins.truncate(k + 1);
        }
        let blocks: Vec<(u32, &[Instruction])> = vec![(at, &ins[..])];
        let tf = front::tcfn::form(at, &blocks).unwrap_or_else(|e| panic!("{at:#x}: {e:?}"));
        let (r, st) = front::tcfn::lower(&tf);
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        assert_eq!(st.fallbacks, 0, "{at:#x}");
        regions.push(r);
    }
    assert_eq!(llvm::vec_mask(&regions[0]), llvm::TC_X87 | 0b11);
    let resolve = |t: u32| {
        [C_DIRECT, C_UNWIND]
            .contains(&t)
            .then(|| format!("tcc_{t:x}"))
    };
    let refs: Vec<&ir::Region> = regions.iter().collect();
    let ll = llvm::module_tc(&refs, &resolve);
    assert!(ll.contains("call i32 @tcc_1400(ptr %st"), "{ll}");
    assert!(ll.contains("call i32 @tcir_dispatch(ptr %st"), "{ll}");
    // t_X may unwind (a panic below it, issue 2429).
    assert!(
        !ll.contains("@t_1000(ptr %st, ptr %mem, i32 %pc_in) nounwind"),
        "{ll}"
    );
    ll
}

/// Every function lowered, compiled, entered through `enter`, against the interpreter.
#[test]
fn tc_ir_executed() {
    let _serial = serial();
    let mut ctx = test_ctx(6);
    let ll = module(&mut ctx);
    let h = load(&ll, "all", tcc as *const () as usize);

    let cases = [
        (F_VEC, DONE),
        (F_UNWIND, RESUME),
        (F_TAIL, DONE),
        (F_NEXT, DONE),
    ];
    for (f, end) in cases {
        reset(&mut ctx);
        let want_pc = interp(&mut ctx, f);
        let want = snap(&ctx, want_pc);
        assert_eq!(want_pc, end, "{f:#x}: interpreter");

        reset(&mut ctx);
        let got_pc = tcir::enter(&mut ctx, f, f, sym(h, f));
        let got = snap(&ctx, got_pc);
        assert_eq!(got, want, "{f:#x}: tc IR vs interpreter");
        // Only an unwind leaves the Context unwinding (issue 2433).
        assert_eq!(ctx.unwinding, end == RESUME, "{f:#x}: unwinding");

        // An --abi-trust Rust frame above: after the unwind it must leave the state alone.
        let stale = runtime::Regs {
            esp: 0xdead_0000,
            ebx: 0xdead_0001,
            ..Default::default()
        };
        abi_trust_caller(&mut ctx, got_pc, DONE, stale);
        assert_eq!(
            snap(&ctx, got_pc),
            want,
            "{f:#x}: an abi-trust caller above"
        );
    }
}

/// A panic in a callee of compiled code unwinds through its frames and `enter` to the caller
/// (catch_unwind here, the thread's handler in a game) instead of aborting (issue 2429).
#[test]
fn tc_ir_panic_unwinds() {
    let _serial = serial();
    let mut ctx = test_ctx(6);
    let ll = module(&mut ctx);
    let h = load(&ll, "panic", tcc_panic as *const () as usize);
    reset(&mut ctx);
    let t = sym(h, F_VEC);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tcir::enter(&mut ctx, F_VEC, F_VEC, t)
    }));
    let e = r.expect_err("the callee's panic reaches the caller");
    let msg = e.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(msg.contains("callee 0x1400 panicked"), "{msg}");
}

/// Where `GAP_FN` leaves (EXIT_GAP): ordinary code, which the interpreter runs to its `ret`.
const GAP_AT: u32 = 0x1600;

/// A compiled function that leaves at once with EXIT_GAP at GAP_AT, as a trap first in a block
/// does.
unsafe extern "C-unwind" fn gap_fn(_st: *mut u8, _mem: *mut u8, _entry: u32) -> u64 {
    (ir::EXIT_GAP as u64) << 32 | GAP_AT as u64
}

/// The same with EXIT_GUARD, as a guard that found rewritten code bytes does.
unsafe extern "C-unwind" fn guard_fn(_st: *mut u8, _mem: *mut u8, _entry: u32) -> u64 {
    (ir::EXIT_GUARD as u64) << 32 | GAP_AT as u64
}

/// EXIT_GAP through `enter`: the interpreter runs on from the gap until the function returns,
/// and `enter` returns where it returned to (DONE), as EXIT_RET does, the Context not
/// unwinding; the state is the interpreter's from the gap. So does EXIT_GUARD, which alone
/// adds to the guards' count (runtime ircount::guards).
#[test]
fn tc_ir_gap_returns() {
    let _serial = serial();
    let mut ctx = test_ctx(6);
    let gap: Code = Box::new(|a: &mut CodeAssembler| {
        a.add(eax, 5)?;
        a.mov(dword_ptr(esi + 0x20), eax)?;
        a.fld(dword_ptr(esi))?;
        a.ret()
    });
    let bytes = assemble(GAP_AT, &gap);
    for (o, b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(GAP_AT + o as u32, *b);
    }
    reset(&mut ctx);
    let want_pc = interp(&mut ctx, GAP_AT);
    assert_eq!(want_pc, DONE);
    let want = snap(&ctx, want_pc);

    for (name, f, n) in [
        ("EXIT_GAP", gap_fn as tcir::TFn, 0),
        ("EXIT_GUARD", guard_fn as tcir::TFn, 1),
    ] {
        reset(&mut ctx);
        let before = runtime::ircount::guards();
        let got_pc = tcir::enter(&mut ctx, F_VEC, F_VEC, f);
        assert_eq!(snap(&ctx, got_pc), want, "{name} vs the interpreter");
        assert!(!ctx.unwinding, "{name}: unwinding");
        assert_eq!(runtime::ircount::guards() - before, n, "{name}: guards");
    }
}

/// What the tests' divide-error handler does on this thread (`with_div_mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DivMode {
    /// No handler: the runtime's default (an overflow truncates, a zero divisor panics).
    Default,
    /// The handler changes eax, edx, ebx, CF, st0, xmm0 and the dword at esi + 0x34, then
    /// resumes after the instruction.
    Resume,
    /// Resume with a different x87 stack and control word.
    Push,
    /// The handler goes on at this address instead (an `__except` block, say).
    Unwind(u32),
    /// The handler makes `with_rebind`'s functions the program's, then goes on after the
    /// instruction, the registers as they were.
    Rebind,
    /// A test-supplied divide-error hook for this thread.
    Custom(runtime::DivideErrorHook),
}

/// The functions of a program (Context::funcs).
type Funcs = runtime::CodeMap<runtime::FuncFn>;

thread_local! {
    static DIV_MODE: std::cell::Cell<DivMode> = const { std::cell::Cell::new(DivMode::Default) };
    static DIV_CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static REBIND: std::cell::Cell<Funcs> = const { std::cell::Cell::new(runtime::CodeMap::EMPTY) };
}

/// The tests' divide-error hook. The process has one (runtime::set_divide_error_hook, first
/// caller wins), so every test that needs a handler installs this one (`install_div_hook`): on a
/// thread inside `with_div_mode` it handles as the mode says; elsewhere it is tests_x87p's
/// `handler`, which is the runtime's default unless that test has set a control word to resume
/// with. Tests that never ask for either see no difference, whichever runs first. (Two hooks,
/// one per test module, made the release jit run fail whichever lost the race: tests_x87p's
/// resume test then hit the default's #DE panic.)
fn div_hook(ctx: &mut Context, ip: u32, next: u32, zero: bool) -> Option<u32> {
    DIV_CALLS.set(DIV_CALLS.get() + 1);
    match DIV_MODE.get() {
        #[cfg(target_arch = "x86_64")]
        DivMode::Default => crate::tests_x87p::handler(ctx, ip, next, zero),
        #[cfg(not(target_arch = "x86_64"))]
        DivMode::Default => None,
        DivMode::Resume => {
            let r = &mut ctx.cpu.regs;
            r.eax = 0x600d_0000 | (ip & 0xffff);
            r.edx = next;
            r.ebx = r.ebx.wrapping_add(0x10);
            let data = r.esi.wrapping_add(0x34);
            ctx.cpu.flags.toggle(runtime::Flags::CF);
            // st(0), when the stack holds one (st_top 8: empty, the model's encoding).
            let f = &mut ctx.cpu.fpu;
            if let Some(x) = f.st.get_mut(f.st_top) {
                *x = 2.5;
            }
            ctx.cpu64.xmm[0] = 0x4040_0000;
            ctx.memory.write::<u32>(data, 9);
            Some(next)
        }
        DivMode::Push => {
            let f = &mut ctx.cpu.fpu;
            f.push(2.5);
            f.control = 0x0f7f;
            Some(next)
        }
        DivMode::Unwind(to) => Some(to),
        DivMode::Rebind => {
            ctx.clear_func_cache();
            ctx.funcs = REBIND.get();
            Some(next)
        }
        DivMode::Custom(f) => f(ctx, ip, next, zero),
    }
}

/// Installs the tests' divide-error hook (`div_hook`), once per process.
pub(crate) fn install_div_hook() {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| runtime::set_divide_error_hook(div_hook));
}

/// `f` with this thread's divide errors handled as `mode` says (the hook installed first): the
/// handler's calls meanwhile.
pub(crate) fn with_div_mode(mode: DivMode, f: impl FnOnce()) -> u32 {
    install_div_hook();
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            DIV_MODE.set(DivMode::Default);
        }
    }
    let _reset = Reset;
    DIV_CALLS.set(0);
    DIV_MODE.set(mode);
    f();
    DIV_CALLS.get()
}

/// This thread's mode, for the wasm recorder (tests_tcwasm.rs), whose runner has the same
/// handler.
pub(crate) fn div_mode() -> DivMode {
    DIV_MODE.get()
}

/// `f` with `funcs` as the ones `DivMode::Rebind` puts in place on this thread.
pub(crate) fn with_rebind<T>(funcs: Funcs, f: impl FnOnce() -> T) -> T {
    REBIND.set(funcs);
    f()
}

/// Where the divide-error function is.
const DIV_AT: u32 = 0x1900;

/// A divide error (a quotient too wide for eax) in IR-compiled code, delivered in place as
/// Rust mode does (tc func.rs func_divide_error) through `tcir_divide_error`, with an x87
/// value, xmm0, CF and a stored dword live across it, under handler `mode`, against the interpreter under the same
/// handler: the address `enter` returned, which must be the interpreter's, and whether the
/// Context was left unwinding. Each run calls the handler once.
fn div_run(mode: DivMode, name: &str) -> (u32, bool) {
    let _serial = serial();
    let mut ctx = test_ctx(6);
    let d = |o: i32| dword_ptr(esi + o);
    let code: Code = Box::new(move |a: &mut CodeAssembler| {
        a.fld(d(0))?;
        a.addss(xmm0, d(12))?;
        a.mov(d(0x34), 5)?;
        a.mov(ecx, 2)?;
        a.mov(edx, 0x10)?;
        a.add(ebx, 1)?;
        a.div(ecx)?;
        a.adc(eax, 0)?;
        a.mov(d(0x20), eax)?;
        a.mov(d(0x24), edx)?;
        a.mov(d(0x28), ebx)?;
        a.fstp(d(0x2c))?;
        a.movss(d(0x30), xmm0)?;
        a.mov(ecx, d(0x34))?;
        a.mov(d(0x38), ecx)?;
        a.ret()
    });
    let bytes = assemble(DIV_AT, &code);
    for (o, b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(DIV_AT + o as u32, *b);
    }
    let ins = decode(DIV_AT, &bytes);
    let blocks = split_blocks(DIV_AT, &ins);
    let refs: Vec<(u32, &[Instruction])> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let tf = front::tcfn::form(DIV_AT, &refs).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    let (r, st) = front::tcfn::lower(&tf);
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    assert_eq!(st.fallbacks, 0, "{name}");
    assert_eq!(r.helper_ops().divide, 1, "{name}: the Op::DivError");
    let ll = llvm::module_tc(&[&r], &|_| None);
    assert!(
        ll.lines()
            .any(|line| line.contains(" = phi i32 ") && line.contains("_deb")),
        "{name}: merge resumed registers at the continue block"
    );
    let h = load(&ll, name, tcc as *const () as usize);
    let t = sym(h, DIV_AT);

    let mut want = None;
    let calls = with_div_mode(mode, || {
        reset(&mut ctx);
        let pc = interp(&mut ctx, DIV_AT);
        want = Some(snap(&ctx, pc));
    });
    assert_eq!(calls, 1, "{name}: the interpreter's handler calls");
    let want = want.unwrap();

    let mut got = None;
    let calls = with_div_mode(mode, || {
        reset(&mut ctx);
        let pc = tcir::enter(&mut ctx, DIV_AT, DIV_AT, t);
        got = Some(snap(&ctx, pc));
    });
    assert_eq!(calls, 1, "{name}: the compiled code's handler calls");
    let got = got.unwrap();
    assert_eq!(got, want, "{name}: compiled vs the interpreter");
    assert_eq!(ctx.depth, 0, "{name}: depth");
    (got.pc, ctx.unwinding)
}

/// No handler: the quotient and remainder truncated, on after the div, as Rust mode
/// (`trunc(x, y)`) and the interpreter have it.
#[test]
fn tc_ir_divide_error_truncates() {
    assert_eq!(div_run(DivMode::Default, "div-none"), (DONE, false));
}

/// A handler that resumes after the div: the registers, flags and x87 stack it left carry on
/// (Rust mode's reload), not the compiled code's.
#[test]
fn tc_ir_divide_error_resumes() {
    assert_eq!(div_run(DivMode::Resume, "div-resume"), (DONE, false));
}

/// A handler that goes elsewhere: `enter` returns its address with the Context unwinding, as
/// Rust mode's `ctx.unwinding = true; return to`, the state the one at the div.
#[test]
fn tc_ir_divide_error_unwinds() {
    assert_eq!(
        div_run(DivMode::Unwind(RESUME), "div-unwind"),
        (RESUME, true)
    );
}

/// The split function's code (chunk A from SPLIT_AT, chunk B from the call's return address on)
/// and its callee.
const SPLIT_AT: u32 = 0x1700;
const SPLIT_CALLEE: u32 = 0x1800;
/// tc_ir_split_fallthrough's function.
const SPLIT2_AT: u32 = 0x1880;

/// Blocks as tc's: a leader at the entry, each branch target in the code and after each
/// control-flow instruction.
pub(crate) fn split_blocks(at: u32, ins: &[Instruction]) -> Vec<(u32, Vec<Instruction>)> {
    use iced_x86::FlowControl;
    let end = ins.last().map_or(at, |i| i.next_ip32());
    let mut leaders = std::collections::BTreeSet::from([at]);
    for i in ins {
        if i.flow_control() != FlowControl::Next {
            leaders.insert(i.next_ip32());
            let t = i.near_branch32();
            if (at..end).contains(&t) && i.flow_control() != FlowControl::Call {
                leaders.insert(t);
            }
        }
    }
    let mut blocks: Vec<(u32, Vec<Instruction>)> = Vec::new();
    for i in ins {
        if leaders.contains(&i.ip32()) {
            blocks.push((i.ip32(), Vec::new()));
        }
        blocks.last_mut().unwrap().1.push(*i);
    }
    blocks
}

/// A function split into two chunks (tc's MAX_FUNC_BLOCKS), each lowered with the other's
/// blocks as siblings: jumps across (with the flags of a cmp live into the other chunk, and an
/// x87 value on the stack), a loop through both, and a call whose return address starts the
/// second chunk, all leave with EXIT_RET for a trampoline to dispatch, as Rust mode's chunks
/// return the address (tc func.rs goto); so does an indirect jump back (the chunk
/// dispatcher's default arm). Each `enter` passes the whole function's entry, as
/// tc's wrapper does, so the flags survive into a chunk. Against the interpreter, with the
/// trampoline's trips counted: a sibling entered nested (EXIT_JUMP's dispatch) would run it in
/// one trip.
#[test]
fn tc_ir_split_chunks() {
    let _serial = serial();
    let mut ctx = test_ctx(6);
    let d = |o: i32| dword_ptr(esi + o);
    // `a2_at`: A2's address, for the indirect jump there (the first pass finds it).
    let code = |a2_at: u32| -> Code {
        Box::new(move |a: &mut CodeAssembler| {
            let (mut a1, mut a2, mut b0, mut b2) = (
                a.create_label(),
                a.create_label(),
                a.create_label(),
                a.create_label(),
            );
            a.fld(d(0))?;
            a.mov(ecx, 3)?;
            a.set_label(&mut a1)?;
            a.add(eax, ecx)?;
            a.cmp(ecx, 2)?;
            a.jmp(b0)?;
            a.set_label(&mut a2)?;
            a.dec(ecx)?;
            a.jnz(a1)?;
            a.call(SPLIT_CALLEE as u64)?;
            // Chunk B: the call's return address first.
            a.fstp(d(0x20))?;
            a.ret()?;
            a.set_label(&mut b0)?;
            a.fadd(d(4))?;
            a.jb(b2)?;
            a.add(ebx, 1)?;
            a.jmp(a2)?;
            a.set_label(&mut b2)?;
            a.add(ebx, 0x100)?;
            a.mov(edx, a2_at)?;
            a.jmp(edx)
        })
    };
    let callee: Code = Box::new(|a: &mut CodeAssembler| {
        a.add(eax, 5)?;
        a.ret()
    });
    let first = decode(SPLIT_AT, &assemble(SPLIT_AT, &code(0)));
    let a2_at = first
        .iter()
        .find(|i| i.mnemonic() == Mnemonic::Dec)
        .unwrap()
        .ip32();
    let bytes = assemble(SPLIT_AT, &code(a2_at));
    for (o, b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(SPLIT_AT + o as u32, *b);
    }
    for (o, b) in assemble(SPLIT_CALLEE, &callee).iter().enumerate() {
        ctx.memory.write::<u8>(SPLIT_CALLEE + o as u32, *b);
    }
    let ins = decode(SPLIT_AT, &bytes);
    let b_at = ins.iter().find(|i| i.is_call_near()).unwrap().next_ip32();
    let (ra, _, trips) = split_run(&mut ctx, SPLIT_AT, &ins, b_at, "split");
    // The call back into chunk B: out at its return address as EXIT_RET.
    let call = ra.blocks.iter().flat_map(|b| &b.ops).find_map(|o| match o {
        ir::Op::Call(c) => Some(c.after),
        _ => None,
    });
    assert_eq!(call, Some(ir::EXIT_RET));
    // A0 -> B0, B0 -> A2, A1 -> B0, B0 -> A2, A1 -> B0, B0 -> B2 -> (jmp edx) A2, A3's call
    // -> B1, ret.
    assert_eq!(trips, 8, "trampoline trips");
}

/// A split function whose first chunk falls through into the second (no branch at the
/// boundary): out with EXIT_RET there too, so the trampoline takes two trips.
#[test]
fn tc_ir_split_fallthrough() {
    let _serial = serial();
    let mut ctx = test_ctx(6);
    let code: Code = Box::new(|a: &mut CodeAssembler| {
        let mut q0 = a.create_label();
        a.mov(ecx, 3)?;
        a.add(eax, 1)?;
        // Chunk Q: a loop, so that its head is a block a fall-through reaches.
        a.set_label(&mut q0)?;
        a.add(eax, 2)?;
        a.dec(ecx)?;
        a.jnz(q0)?;
        a.ret()
    });
    let bytes = assemble(SPLIT2_AT, &code);
    for (o, b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(SPLIT2_AT + o as u32, *b);
    }
    let ins = decode(SPLIT2_AT, &bytes);
    let q_at = ins[2].ip32();
    let (_, _, trips) = split_run(&mut ctx, SPLIT2_AT, &ins, q_at, "split2");
    assert_eq!(trips, 2, "trampoline trips");
}

/// Lowers the function at `at` (its code `ins`, in memory) as two chunks, A below `b_at` and B
/// from it, each with the other's blocks as siblings, and runs it through a trampoline that
/// dispatches each address returned to its chunk, every `enter` with the whole function's
/// entry, as tc's wrapper does (so the flags survive into a chunk). Against the interpreter,
/// with no unwinding and the depth back at 0. The chunks' regions and the trampoline's trips.
fn split_run(
    ctx: &mut Context,
    at: u32,
    ins: &[Instruction],
    b_at: u32,
    name: &str,
) -> (ir::Region, ir::Region, u32) {
    let blocks = split_blocks(at, ins);
    let (ca, cb): (Vec<_>, Vec<_>) = blocks.iter().partition(|(pc, _)| *pc < b_at);
    type Chunk<'a> = [&'a (u32, Vec<Instruction>)];
    let pcs = |c: &Chunk| -> HashSet<u32> { c.iter().map(|(p, _)| *p).collect() };
    let lower = |entry: u32, mine: &Chunk, other: HashSet<u32>| {
        let refs: Vec<(u32, &[Instruction])> = mine.iter().map(|(p, v)| (*p, &v[..])).collect();
        let tf = front::tcfn::form(entry, &refs)
            .unwrap_or_else(|e| panic!("{entry:#x}: {e:?}"))
            .with_siblings(other);
        let (r, st) = front::tcfn::lower(&tf);
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        assert_eq!(st.fallbacks, 0, "{entry:#x}");
        r
    };
    let ra = lower(at, &ca, pcs(&cb));
    let rb = lower(b_at, &cb, pcs(&ca));
    let ll = llvm::module_tc(&[&ra, &rb], &|_| None);
    let h = load(&ll, name, tcc as *const () as usize);

    reset(ctx);
    let want_pc = interp(ctx, at);
    assert_eq!(want_pc, DONE);
    let want = snap(ctx, want_pc);

    reset(ctx);
    let (ta, tb) = (sym(h, at), sym(h, b_at));
    let (mut pc, mut trips) = (at, 0);
    while pc != DONE {
        assert!(trips < 20, "trampoline: no end ({pc:#x})");
        let t = if pc < b_at { ta } else { tb };
        pc = tcir::enter(ctx, pc, at, t);
        trips += 1;
    }
    assert_eq!(
        snap(ctx, pc),
        want,
        "{name}: split chunks vs the interpreter"
    );
    assert!(!ctx.unwinding, "{name}: unwinding");
    assert_eq!(ctx.depth, 0);
    (ra, rb, trips)
}
