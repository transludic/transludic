//! The harness of the long-mode pipeline's tests (ticket 2853): a case is a piece of x86-64
//! code ending in `ret`. It is run twice from the same registers, flags, XMM registers and
//! memory: on the host processor itself, and lowered by front_long, compiled by llvm_long
//! with the shipped passes and entered as tc's generated wrapper enters it. The two results
//! must be equal: every general register, the flags (but those the Intel SDM leaves
//! undefined after the case's instructions), the XMM registers, the data and the stack.
//! The expected values are the processor's, never this pipeline's or Rust mode's.
//!
//! The host run needs the case at an address that is also a guest address (below 4 GiB):
//! one region mapped at the first free of several candidate addresses (`lay`), the same
//! for both runs; the test fails, saying so, only if none is free. Host runs are serialized
//! by a lock and no result depends on timing.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use crate::front_long::{self, Env, Refusal, Target};
use crate::ir;
use crate::ir_long::{self, Callee, Flag};
use crate::llvm_long;
use crate::tests_tcgeneric::{Sig, runtime_sigs};
use iced_x86::code_asm::*;
use iced_x86::{BlockEncoderOptions, Decoder, DecoderOptions, FlowControl, Instruction, OpKind};
use runtime::tcir::{self, TFn};
use runtime::{CPU, Context, FuncFn, Memory, tcir_long};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{CString, c_char, c_int, c_void};
use std::mem::offset_of;
use std::sync::{Mutex, OnceLock};

unsafe extern "C" {
    // As chain.rs declares them.
    fn mmap(at: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn munmap(at: *mut u8, len: usize) -> i32;
    fn pthread_sigmask(how: c_int, set: *const [u64; 16], old: *mut [u64; 16]) -> c_int;
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

/// The region's size, and where things are in it.
const REGION: usize = 1 << 20;
const CODE_LEN: u64 = 0x8_0000;
const DATA_OFF: u64 = 0x8_0000;
pub(crate) const DATA_LEN: usize = 0x1000;
const TOP_OFF: u64 = 0xF_0000;
/// The stack bytes compared: this many below the top, and `STACK_ABOVE` from it.
const STACK_BELOW: u64 = 0x1000;
const STACK_ABOVE: u64 = 0x200;
const TRAMP_OFF: u64 = 0xF_8000;

/// Where the region may go: low addresses nothing in a test process is normally at.
const CANDIDATES: [u64; 8] = [
    0x1000_0000,
    0x1800_0000,
    0x2000_0000,
    0x2800_0000,
    0x3000_0000,
    0x3800_0000,
    0x4000_0000,
    0x6000_0000,
];

/// The addresses a case's code may use.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Lay {
    pub base: u64,
    /// `DATA_LEN` bytes, filled from the input.
    pub data: u64,
    /// The stack pointer at entry: the return address (`done`) is there.
    pub top: u64,
    /// Where a case's `ret` returns to.
    pub done: u64,
}

/// The mapped region with the trampoline in it.
struct Native {
    lay: Lay,
    /// `extern "C" fn(*mut Io)`: runs the code at `Io::entry` from `Io::input` until it
    /// returns to `done`, leaving the state in `Io::output`.
    enter: u64,
    /// One host run at a time: the region and the trampoline's slots are shared.
    lock: Mutex<()>,
}

/// The state a case starts from and ends with.
#[repr(C)]
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct State {
    /// rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8..r15.
    pub gpr: [u64; 16],
    pub flags: u64,
    pub xmm: [u128; 16],
    pub mm: [u64; 8],
}

#[repr(C)]
struct Io {
    input: State,
    output: State,
    host_rsp: u64,
    entry: u64,
}

/// The six flags the pipeline keeps, at their EFLAGS bits.
pub(crate) const SIX: u64 = 0x1 | 0x4 | 0x40 | 0x80 | 0x400 | 0x800;

const GPRS: [AsmRegister64; 16] = [
    rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8, r9, r10, r11, r12, r13, r14, r15,
];
const MMS: [AsmRegisterMm; 8] = [mm0, mm1, mm2, mm3, mm4, mm5, mm6, mm7];
const XMMS: [AsmRegisterXmm; 16] = [
    xmm0, xmm1, xmm2, xmm3, xmm4, xmm5, xmm6, xmm7, xmm8, xmm9, xmm10, xmm11, xmm12, xmm13, xmm14,
    xmm15,
];

/// The trampoline: its bytes for `at`, and the offsets of `enter` and `done`.
fn trampoline(at: u64) -> (Vec<u8>, u64, u64) {
    let input = offset_of!(Io, input) as i32;
    let output = offset_of!(Io, output) as i32;
    let (gpr, flags, xmm, mm) = (
        offset_of!(State, gpr) as i32,
        offset_of!(State, flags) as i32,
        offset_of!(State, xmm) as i32,
        offset_of!(State, mm) as i32,
    );
    let (host_rsp, entry) = (
        offset_of!(Io, host_rsp) as i32,
        offset_of!(Io, entry) as i32,
    );
    let mut a = CodeAssembler::new(64).unwrap();
    let (mut io_slot, mut entry_slot, mut tmp_slot) =
        (a.create_label(), a.create_label(), a.create_label());
    let (mut enter, mut done) = (a.create_label(), a.create_label());
    let saved = [rbx, rbp, r12, r13, r14, r15];
    let mut build = |a: &mut CodeAssembler| -> Result<(), IcedError> {
        // enter(rdi: *mut Io)
        a.set_label(&mut enter)?;
        for r in saved {
            a.push(r)?;
        }
        a.mov(qword_ptr(io_slot), rdi)?;
        a.mov(qword_ptr(rdi + host_rsp), rsp)?;
        a.mov(rax, qword_ptr(rdi + entry))?;
        a.mov(qword_ptr(entry_slot), rax)?;
        for (n, x) in XMMS.into_iter().enumerate() {
            a.movups(x, xmmword_ptr(rdi + (input + xmm + 16 * n as i32)))?;
        }
        // The MMX registers' values stay when fninit empties the x87 stack they alias (and
        // sets its control word to 0x37f, a new Context's).
        for (n, m) in MMS.into_iter().enumerate() {
            a.movq(m, qword_ptr(rdi + (input + mm + 8 * n as i32)))?;
        }
        a.fninit()?;
        a.push(qword_ptr(rdi + (input + flags)))?;
        a.popfq()?;
        // mov changes no flag. rsp and rdi last.
        for (n, r) in GPRS.into_iter().enumerate() {
            if r != rsp && r != rdi {
                a.mov(r, qword_ptr(rdi + (input + gpr + 8 * n as i32)))?;
            }
        }
        a.mov(rsp, qword_ptr(rdi + (input + gpr + 8 * 4)))?;
        a.mov(rdi, qword_ptr(rdi + (input + gpr + 8 * 7)))?;
        a.jmp(qword_ptr(entry_slot))?;
        // done: where the case's ret comes back to.
        a.set_label(&mut done)?;
        a.mov(qword_ptr(tmp_slot), rax)?;
        a.mov(rax, qword_ptr(io_slot))?;
        for (n, r) in GPRS.into_iter().enumerate() {
            if r != rax {
                a.mov(qword_ptr(rax + (output + gpr + 8 * n as i32)), r)?;
            }
        }
        a.mov(rcx, qword_ptr(tmp_slot))?;
        a.mov(qword_ptr(rax + (output + gpr)), rcx)?;
        a.mov(rsp, qword_ptr(rax + host_rsp))?;
        a.pushfq()?;
        a.pop(rcx)?;
        a.mov(qword_ptr(rax + (output + flags)), rcx)?;
        for (n, x) in XMMS.into_iter().enumerate() {
            a.movups(xmmword_ptr(rax + (output + xmm + 16 * n as i32)), x)?;
        }
        for (n, m) in MMS.into_iter().enumerate() {
            a.movq(qword_ptr(rax + (output + mm + 8 * n as i32)), m)?;
        }
        a.fninit()?;
        a.cld()?;
        for r in saved.into_iter().rev() {
            a.pop(r)?;
        }
        a.ret()?;
        for slot in [&mut io_slot, &mut entry_slot, &mut tmp_slot] {
            a.set_label(slot)?;
            a.dq(&[0])?;
        }
        Ok(())
    };
    build(&mut a).unwrap();
    let r = a
        .assemble_options(at, BlockEncoderOptions::RETURN_NEW_INSTRUCTION_OFFSETS)
        .unwrap();
    let (enter, done) = (r.label_ip(&enter).unwrap(), r.label_ip(&done).unwrap());
    (r.inner.code_buffer, enter, done)
}

fn native() -> &'static Native {
    static N: OnceLock<Native> = OnceLock::new();
    N.get_or_init(|| {
        // PROT_READ | PROT_WRITE | PROT_EXEC; MAP_PRIVATE | MAP_ANONYMOUS |
        // MAP_FIXED_NOREPLACE (which fails where something is mapped instead of replacing it).
        let (prot, flags) = (7, 0x2 | 0x20 | 0x10_0000);
        let base = CANDIDATES.into_iter().find(|&c| {
            let p = unsafe { mmap(c as *mut u8, REGION, prot, flags, -1, 0) };
            if p as u64 == c {
                return true;
            }
            // A kernel without the flag takes the address as a hint: not what was asked.
            if p as isize != -1 {
                unsafe { munmap(p, REGION) };
            }
            false
        });
        let Some(base) = base else {
            panic!(
                "tests_long_hw: none of the candidate addresses {CANDIDATES:x?} could be \
                 mapped in this process (each is in use): add candidates below 2 GiB"
            )
        };
        let (code, enter, done) = trampoline(base + TRAMP_OFF);
        assert!(code.len() < 0x1000);
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), (base + TRAMP_OFF) as *mut u8, code.len())
        };
        Native {
            lay: Lay {
                base,
                data: base + DATA_OFF,
                top: base + TOP_OFF,
                done,
            },
            enter,
            lock: Mutex::new(()),
        }
    })
}

/// The layout (mapping the region on first use).
pub(crate) fn lay() -> Lay {
    native().lay
}

/// A case: code built for the layout, ending in `ret`.
pub(crate) struct Case {
    pub name: String,
    pub build: Box<dyn Fn(&mut CodeAssembler, &Lay) -> Result<(), IcedError>>,
}

pub(crate) fn case(
    name: impl Into<String>,
    build: impl Fn(&mut CodeAssembler, &Lay) -> Result<(), IcedError> + 'static,
) -> Case {
    Case {
        name: name.into(),
        build: Box::new(build),
    }
}

/// An assembled case.
pub(crate) struct Built {
    pub name: String,
    pub start: u32,
    /// The entry of the function this is (a chunk of): `start`, but for the later chunks of
    /// a split function. tc's wrapper passes it to the runtime, which clears the flags
    /// there only.
    pub whole: u32,
    pub bytes: Vec<u8>,
    pub instrs: Vec<Instruction>,
    /// Its blocks as tc cuts them: at branch targets and after every branch, call and ret.
    pub blocks: Vec<(u32, Vec<Instruction>)>,
    pub undef: u64,
    /// It has x87 instructions, which on the processor write the registers the MMX ones
    /// alias: those are not compared.
    pub x87: bool,
}

fn eflags(bits: u32) -> u64 {
    use iced_x86::RflagsBits as R;
    let mut m = 0;
    for (r, f) in [
        (R::CF, Flag::CF),
        (R::PF, Flag::PF),
        (R::ZF, Flag::ZF),
        (R::SF, Flag::SF),
        (R::DF, Flag::DF),
        (R::OF, Flag::OF),
    ] {
        if bits & r != 0 {
            m |= 1 << f.bit();
        }
    }
    m
}

/// The cases assembled one after another from the region's base.
pub(crate) fn assemble(cases: &[Case], lay: &Lay) -> Vec<Built> {
    let mut at = lay.base;
    let mut out = Vec::new();
    for c in cases {
        let mut a = CodeAssembler::new(64).unwrap();
        (c.build)(&mut a, lay).unwrap_or_else(|e| panic!("{}: {e}", c.name));
        let bytes = a.assemble(at).unwrap_or_else(|e| panic!("{}: {e}", c.name));
        let mut d = Decoder::with_ip(64, &bytes, at, DecoderOptions::NONE);
        let mut instrs = Vec::new();
        while d.can_decode() {
            let i = d.decode();
            assert!(!i.is_invalid(), "{}: undecodable at {:#x}", c.name, i.ip());
            instrs.push(i);
        }
        let end = at + bytes.len() as u64;
        let mut leaders = BTreeSet::from([at]);
        let mut undef = 0;
        for i in &instrs {
            undef = (undef & !eflags(i.rflags_modified())) | eflags(i.rflags_undefined());
            if i.flow_control() == FlowControl::Next {
                continue;
            }
            leaders.insert(i.next_ip());
            if matches!(i.op0_kind(), OpKind::NearBranch64) {
                let t = i.near_branch_target();
                assert!((at..end).contains(&t), "{}: branch out of the case", c.name);
                leaders.insert(t);
            }
        }
        let mut blocks: Vec<(u32, Vec<Instruction>)> = Vec::new();
        for i in &instrs {
            if leaders.contains(&i.ip()) {
                blocks.push((i.ip32(), Vec::new()));
            }
            blocks.last_mut().unwrap().1.push(*i);
        }
        let x87 = instrs
            .iter()
            .any(|i| i.fpu_stack_increment_info().increment() != 0);
        out.push(Built {
            name: c.name.clone(),
            start: at as u32,
            whole: at as u32,
            bytes,
            instrs,
            blocks,
            undef,
            x87,
        });
        at = (end + 15) & !15;
        assert!(at <= lay.base + CODE_LEN, "too much code in one batch");
    }
    out
}

/// A case as one function, lowered: a direct call inside it is a call of the function's C
/// entry (`tcc_`) at that block, any other goes through the runtime's dispatch.
pub(crate) fn lower(b: &Built) -> Result<ir_long::Func, Refusal> {
    let own: HashSet<u32> = b.blocks.iter().map(|(pc, _)| *pc).collect();
    let direct = |t: u32| {
        if own.contains(&t) {
            Target::Func {
                owner: b.start,
                pc: t,
            }
        } else {
            Target::Dispatch
        }
    };
    lower_env(
        b,
        &Env {
            direct: &direct,
            hinted: &|_| None,
            siblings: &HashSet::new(),
            spins: &HashMap::new(),
            barriers: &HashSet::new(),
            coverage: None,
        },
    )
}

pub(crate) fn lower_env(b: &Built, env: &Env) -> Result<ir_long::Func, Refusal> {
    let code: Vec<(u32, &[Instruction])> = b.blocks.iter().map(|(pc, is)| (*pc, &is[..])).collect();
    front_long::lower(b.start, &code, env)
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

fn run_tool(cmd: &mut std::process::Command, what: &str) {
    let o = cmd
        .output()
        .unwrap_or_else(|e| panic!("{what}: {e} (opt, llc and cc are needed)"));
    assert!(
        o.status.success(),
        "{what}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// The runtime's entries a long module may call, by symbol.
fn runtime_syms() -> HashMap<String, usize> {
    let mut m = HashMap::new();
    macro_rules! entries {
        ($from:ident: $($n:ident)*) => {$(
            m.insert(stringify!($n).to_string(), $from::$n as *const () as usize);
        )*};
    }
    entries! { tcir_long: tcir_long_string tcir_long_cpuid tcir_long_divide_error tcir_long_trap
    tcir_long_builtin_at tcir_long_xchg tcir_long_locked tcir_long_fld80 tcir_long_fst80_low
    tcir_long_fst80_high }
    entries! { tcir: tcir_dispatch tcir_rcpss tcir_rsqrtss tcir_ldmxcsr tcir_stmxcsr tcir_locked
    tcir_xchg tcir_cmpxchg tcir_cmpxchg8b tcir_f2xm1 tcir_fscale tcir_fyl2x tcir_fyl2xp1 tcir_fprem
    tcir_fprem_cc }
    m
}

/// The signatures of the runtime's entries, in LLVM's types: the ones long mode has to itself
/// and those it shares with 32-bit code.
fn sigs() -> BTreeMap<&'static str, (&'static str, Vec<&'static str>)> {
    fn of<F: Sig>(_: F) -> (&'static str, Vec<&'static str>) {
        F::sig()
    }
    let mut m = runtime_sigs();
    // (It doesn't return, which has no type here.)
    m.insert("tcir_long_divide_error", ("void", vec!["ptr", "i32"]));
    m.extend([
        (
            "tcir_long_cpuid",
            of(tcir_long::tcir_long_cpuid as unsafe extern "C-unwind" fn(_) -> _),
        ),
        (
            "tcir_long_string",
            of(tcir_long::tcir_long_string as unsafe extern "C-unwind" fn(_, _, _, _) -> _),
        ),
        (
            "tcir_long_trap",
            of(tcir_long::tcir_long_trap as unsafe extern "C-unwind" fn(_, _, _) -> _),
        ),
        (
            "tcir_long_builtin_at",
            of(tcir_long::tcir_long_builtin_at as unsafe extern "C-unwind" fn(_, _, _) -> _),
        ),
        (
            "tcir_long_xchg",
            of(tcir_long::tcir_long_xchg as unsafe extern "C-unwind" fn(_, _, _) -> _),
        ),
        (
            "tcir_long_locked",
            of(tcir_long::tcir_long_locked as unsafe extern "C-unwind" fn(_, _, _, _) -> _),
        ),
        (
            "tcir_long_fld80",
            of(tcir_long::tcir_long_fld80 as extern "C" fn(_, _) -> _),
        ),
        (
            "tcir_long_fst80_low",
            of(tcir_long::tcir_long_fst80_low as extern "C" fn(_) -> _),
        ),
        (
            "tcir_long_fst80_high",
            of(tcir_long::tcir_long_fst80_high as extern "C" fn(_) -> _),
        ),
    ]);
    m
}

/// What the module declares, defined for the shared object (the test binary exports
/// nothing): each forwards to the runtime's entry, `tcc_*` to this harness's `tcc`, and
/// `extra` names to the addresses given.
fn stubs(ll: &str, extra: &[(&str, usize)]) -> String {
    let (syms, sigs) = (runtime_syms(), sigs());
    let mut s = String::new();
    if ll.contains("@tcir_safepoint_requests") {
        // A thread is asked to stop (tests_long_edge.rs counts the calls).
        s += "@tcir_safepoint_requests = global i32 1\n";
    }
    for (name, v) in [
        ("tcir_long_regs_off", tcir_long::tcir_long_regs_off),
        ("tcir_xmm_off", tcir::tcir_xmm_off),
        ("tcir_mmx_off", tcir::tcir_mmx_off),
        ("tcir_mmx_stride", tcir::tcir_mmx_stride),
        ("tcir_fpu_cw_off", tcir::tcir_fpu_cw_off),
    ] {
        assert!(llvm_long::GLOBALS.contains(&name));
        s += &format!("@{name} = global i64 {v}\n");
    }
    for d in ll.lines().filter_map(|l| l.strip_prefix("declare ")) {
        let (rt, rest) = d.split_once(" @").unwrap();
        let (name, params) = rest.split_once('(').unwrap();
        // LLVM's own, and libm's.
        if name.starts_with("llvm.") || name == "atan2" {
            continue;
        }
        let to = match extra.iter().find(|(n, _)| *n == name) {
            Some((_, p)) => *p,
            None if name.starts_with("tcc_") => tcc as *const () as usize,
            None => *syms
                .get(name)
                .unwrap_or_else(|| panic!("tests_long_hw: nothing defines {name}")),
        };
        let types: Vec<&str> = (params.split_once(')').unwrap().0.split(", "))
            .filter(|t| !t.is_empty())
            .collect();
        if name.starts_with("tcir_") {
            let (r, p) = (sigs.get(name)).unwrap_or_else(|| panic!("no signature of {name}"));
            assert_eq!((rt, &types), (*r, p), "{name}: declared, and the runtime's");
        }
        let (defs, args): (Vec<String>, Vec<String>) = types
            .iter()
            .enumerate()
            .map(|(k, t)| (format!("{t} %a{k}"), format!("{t} %a{k}")))
            .unzip();
        let (call, ret) = if rt == "void" {
            ("call void".to_string(), "ret void".to_string())
        } else {
            (format!("%r = call {rt}"), format!("ret {rt} %r"))
        };
        s += &format!(
            "define {rt} @{name}({}) {{\n  %f = inttoptr i64 {to} to ptr\n  {call} %f({})\n  {ret}\n}}\n",
            defs.join(", "),
            args.join(", ")
        );
    }
    s
}

/// A compiled module, loaded.
pub(crate) struct Lib(*mut c_void);

impl Lib {
    pub(crate) fn sym(&self, pc: u32) -> TFn {
        let name = CString::new(format!("t_{pc:x}")).unwrap();
        let p = unsafe { dlsym(self.0, name.as_ptr()) };
        assert!(!p.is_null(), "no t_{pc:x}");
        unsafe { std::mem::transmute::<*mut c_void, TFn>(p) }
    }
}

/// The module's text compiled as the generated crate's build.rs compiles it (the shipped
/// passes: tests_tcexec_opt), linked with the stubs into a shared object, loaded.
pub(crate) fn compile(ll: &str, name: &str, extra: &[(&str, usize)]) -> Lib {
    static LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "theseus-jit-long-{}-{n}-{name}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut objs = Vec::new();
    for (stem, text) in [("r", ll.to_string()), ("stubs", stubs(ll, extra))] {
        let src = dir.join(format!("{stem}.ll"));
        std::fs::write(&src, &text).unwrap();
        let bc = dir.join(format!("{stem}.bc"));
        let o = dir.join(format!("{stem}.o"));
        let opt = tool("opt");
        crate::tests_tcexec_opt::optimize(opt.as_ref(), &text, &src, &bc, &[]);
        run_tool(
            std::process::Command::new(tool("llc"))
                .args(crate::tests_tcexec_opt::llc_args(&text))
                .args(["-filetype=obj", "-relocation-model=pic", "-o"])
                .arg(&o)
                .arg(&bc),
            &format!("llc {}", bc.display()),
        );
        objs.push(o);
    }
    let so = dir.join("long.so");
    run_tool(
        std::process::Command::new("cc")
            .arg("-shared")
            .arg("-o")
            .arg(&so)
            .args(&objs)
            .arg("-lm"),
        "cc -shared",
    );
    let path = CString::new(so.to_str().unwrap()).unwrap();
    // RTLD_NOW | RTLD_LOCAL.
    let h = unsafe { dlopen(path.as_ptr(), 2) };
    assert!(!h.is_null(), "dlopen: {:?}", unsafe {
        std::ffi::CStr::from_ptr(dlerror())
    });
    // Loaded: the files aren't needed again (a failure above leaves them to look at).
    let _ = std::fs::remove_dir_all(&dir);
    Lib(h)
}

thread_local! {
    /// Block address -> its whole function's entry and its compiled code, for `wrapper`.
    static TABLE: RefCell<HashMap<u32, (u32, TFn)>> = RefCell::new(HashMap::new());
}

/// What tc's generated wrapper `f_X` does for a long function (tc codegen/tcir_long.rs
/// writes the same lines; its tests check that text): the depth bound, then
/// `runtime::tcir::enter`.
fn wrapper(ctx: &mut Context, entry: u32) -> u32 {
    let (func, t) = TABLE.with(|t| {
        *t.borrow()
            .get(&entry)
            .unwrap_or_else(|| panic!("tests_long_hw: no function has a block at {entry:#x}"))
    });
    if ctx.depth >= runtime::max_depth() {
        return entry;
    }
    ctx.depth += 1;
    let r = tcir::enter(ctx, entry, func, t);
    ctx.depth -= 1;
    r
}

/// The C entry of every translated function here (tc's `tcc_X`).
extern "C-unwind" fn tcc(st: *mut u8, entry: u32) -> u32 {
    unsafe { tcir::shim(st, entry, wrapper) }
}

/// The memory a run starts with and ends with: the data, and the stack around its top.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Mem {
    pub data: Vec<u8>,
    pub stack: Vec<u8>,
}

impl Mem {
    /// Bytes from a seed; the return address at the stack's top.
    pub(crate) fn seeded(seed: u64, lay: &Lay) -> Mem {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let data = (0..DATA_LEN).map(|_| (next() >> 32) as u8).collect();
        let mut stack: Vec<u8> = (0..STACK_BELOW + STACK_ABOVE)
            .map(|_| (next() >> 32) as u8)
            .collect();
        let top = STACK_BELOW as usize;
        stack[top..top + 8].copy_from_slice(&lay.done.to_le_bytes());
        Mem { data, stack }
    }

    /// # Safety
    /// `base` is the base the layout's addresses are from: 0 on the host, guest memory's.
    unsafe fn put(&self, base: *mut u8, lay: &Lay) {
        unsafe {
            let d = base.add(lay.data as usize);
            std::ptr::copy_nonoverlapping(self.data.as_ptr(), d, self.data.len());
            let s = base.add((lay.top - STACK_BELOW) as usize);
            std::ptr::copy_nonoverlapping(self.stack.as_ptr(), s, self.stack.len());
        }
    }

    /// # Safety
    /// As for `put`.
    unsafe fn get(base: *const u8, lay: &Lay) -> Mem {
        unsafe {
            let d = base.add(lay.data as usize);
            let s = base.add((lay.top - STACK_BELOW) as usize);
            Mem {
                data: std::slice::from_raw_parts(d, DATA_LEN).to_vec(),
                stack: std::slice::from_raw_parts(s, (STACK_BELOW + STACK_ABOVE) as usize).to_vec(),
            }
        }
    }
}

/// The cases on the host processor: for each case, each input's result.
pub(crate) fn host_runs(built: &[Built], inputs: &[(State, Mem)]) -> Vec<Vec<(State, Mem)>> {
    let n = native();
    let _g = n.lock.lock().unwrap_or_else(|e| e.into_inner());
    let enter: extern "C" fn(*mut Io) = unsafe { std::mem::transmute(n.enter) };
    for b in built {
        unsafe {
            std::ptr::copy_nonoverlapping(
                b.bytes.as_ptr(),
                b.start as usize as *mut u8,
                b.bytes.len(),
            )
        };
    }
    let mut out = Vec::new();
    for b in built {
        let mut runs = Vec::new();
        for (state, mem) in inputs {
            unsafe { mem.put(std::ptr::null_mut(), &n.lay) };
            let mut io = Io {
                input: state.clone(),
                output: state.clone(),
                host_rsp: 0,
                entry: b.start as u64,
            };
            // Interrupt enable and the always-set bit 1, as any user-mode flags have.
            io.input.flags |= 0x202;
            // No signal handler may run while the stack pointer is the case's: its frame
            // would be written over the stack bytes compared.
            let (all, mut old) = ([u64::MAX; 16], [0u64; 16]);
            unsafe {
                assert_eq!(pthread_sigmask(0, &all, &mut old), 0);
                enter(&mut io);
                assert_eq!(pthread_sigmask(2, &old, std::ptr::null_mut()), 0);
            }
            io.output.flags &= SIX;
            runs.push((io.output, unsafe { Mem::get(std::ptr::null(), &n.lay) }));
        }
        out.push(runs);
    }
    out
}

/// The translated side: a Context in long mode whose function table is the cases' blocks.
pub(crate) struct Xl {
    pub ctx: Context,
    lay: Lay,
}

impl Xl {
    /// `funcs`: each case with its compiled function.
    pub(crate) fn new(lay: &Lay, funcs: &[(&Built, TFn)]) -> Xl {
        let mut table: Vec<(u32, FuncFn)> = Vec::new();
        TABLE.with(|t| {
            let mut t = t.borrow_mut();
            t.clear();
            for (b, f) in funcs {
                for (pc, _) in &b.blocks {
                    t.insert(*pc, (b.whole, *f));
                    table.push((*pc, wrapper as FuncFn));
                }
            }
        });
        let cpu = CPU {
            long_mode: true,
            ..CPU::default()
        };
        let mut ctx = Context::new(
            cpu,
            0,
            0,
            Memory::leak_new((lay.base as usize) + REGION),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::made(&table),
        );
        // The code is in guest memory too, as a program's is (dispatch reads it, looking
        // for jump thunks).
        for (b, _) in funcs {
            unsafe {
                let at = ctx.memory.base_ptr().add(b.start as usize);
                std::ptr::copy_nonoverlapping(b.bytes.as_ptr(), at, b.bytes.len());
            }
        }
        ctx.cpu64.regs.gs_base = lay.data + 0x800;
        Xl { ctx, lay: *lay }
    }

    /// Run from `entry` as the runtime's trampoline does, until the code returns to `done`.
    pub(crate) fn run(&mut self, entry: u32, state: &State, mem: &Mem) -> (State, Mem) {
        let ctx = &mut self.ctx;
        unsafe { mem.put(ctx.memory.base_ptr(), &self.lay) };
        let r = &mut ctx.cpu64.regs;
        for (to, v) in [
            &mut r.rax, &mut r.rcx, &mut r.rdx, &mut r.rbx, &mut r.rsp, &mut r.rbp, &mut r.rsi,
            &mut r.rdi, &mut r.r8, &mut r.r9, &mut r.r10, &mut r.r11, &mut r.r12, &mut r.r13,
            &mut r.r14, &mut r.r15,
        ]
        .into_iter()
        .zip(state.gpr)
        {
            *to = v;
        }
        ctx.cpu64.xmm = state.xmm;
        ctx.cpu.flags = runtime::Flags::from_bits_retain(state.flags as u32);
        ctx.cpu.fpu.control = 0x37f;
        for (n, v) in state.mm.iter().enumerate() {
            unsafe { *mm(ctx, n) = *v };
        }
        (ctx.unwinding, ctx.depth, ctx.redirect) = (false, 0, 0);
        let mut pc = entry;
        let mut steps = 0;
        while pc as u64 != self.lay.done {
            pc = ctx.dispatch(pc);
            ctx.unwinding = false;
            steps += 1;
            assert!(steps < 100_000, "the case doesn't return (at {pc:#x})");
        }
        let r = &ctx.cpu64.regs;
        let out = State {
            gpr: [
                r.rax, r.rcx, r.rdx, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi, r.r8, r.r9, r.r10, r.r11,
                r.r12, r.r13, r.r14, r.r15,
            ],
            flags: ctx.cpu.flags.bits() as u64 & SIX,
            xmm: ctx.cpu64.xmm,
            mm: std::array::from_fn(|n| unsafe { *mm(ctx, n) }),
        };
        (out, unsafe { Mem::get(ctx.memory.base_ptr(), &self.lay) })
    }
}

/// MMX register `n`'s value, where compiled code has it.
fn mm(ctx: &mut Context, n: usize) -> *mut u64 {
    let st = &mut ctx.cpu as *mut CPU as *mut u8;
    let off = tcir::tcir_mmx_off as usize + n * tcir::tcir_mmx_stride as usize;
    assert!(n < 8 && off + 8 <= std::mem::size_of::<CPU>());
    unsafe { st.add(off) as *mut u64 }
}

/// The inputs every case is run from: registers, XMM registers and memory of several kinds
/// (small and edge integers, random bits, float values with zeros, infinities, denormals
/// and quiet and signalling NaNs in each operand position). rsp is the stack top and the
/// flags are clear, as at a translated function's entry.
pub(crate) fn inputs(lay: &Lay) -> Vec<(State, Mem)> {
    const EDGE: [u64; 12] = [
        0,
        1,
        u64::MAX,
        0x8000_0000_0000_0000,
        0x7fff_ffff_ffff_ffff,
        0x8000_0000,
        0x7fff_ffff,
        0xffff_ffff,
        0x1_0000_0000,
        0x80,
        0xffff,
        0x8000,
    ];
    let f32s: [u32; 16] = [
        1.5f32.to_bits(),
        (-2.25f32).to_bits(),
        0,
        0x8000_0000,
        0x7f80_0000,
        0xff80_0000,
        0x7fc0_0000,
        0xffc1_2345,
        0x7fa0_0001,
        0xff81_0000,
        1,
        0x807f_ffff,
        3.0e38f32.to_bits(),
        (-1.0e-30f32).to_bits(),
        2147483648.0f32.to_bits(),
        (-0.5f32).to_bits(),
    ];
    let f64s: [u64; 16] = [
        1.5f64.to_bits(),
        (-2.25f64).to_bits(),
        0,
        1 << 63,
        0x7ff0_0000_0000_0000,
        0xfff0_0000_0000_0000,
        0x7ff8_0000_0000_0000,
        0xfff8_1234_5678_9abc,
        0x7ff4_0000_0000_0001,
        0xfff0_0100_0000_0000,
        1,
        0x800f_ffff_ffff_ffff,
        1.0e308f64.to_bits(),
        (-1.0e-300f64).to_bits(),
        9.3e18f64.to_bits(),
        (-0.5f64).to_bits(),
    ];
    let mut out = Vec::new();
    for seed in 0..16u64 {
        let mut x = (seed + 1).wrapping_mul(0xd134_2543_de82_ef95) | 1;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let mut gpr = [0u64; 16];
        for (n, g) in gpr.iter_mut().enumerate() {
            *g = match seed {
                0 => n as u64 * 0x11 + 3,
                1 => u64::MAX,
                2 | 3 => EDGE[(n * (seed as usize * 2 + 1) + seed as usize) % EDGE.len()],
                // Small counts and values, signed.
                4 => (rnd() % 67).wrapping_sub(33),
                _ => rnd(),
            };
        }
        // r14 and r15 feed the flag-setting `cmp` of cases that read flags: equal, below,
        // above, and with signed overflow.
        let pairs = [
            (5, 5),
            (3, 7),
            (7, 3),
            (0x8000_0000_0000_0000, 1),
            (u64::MAX, 1),
            (0x7fff_ffff_ffff_ffff, u64::MAX),
        ];
        if let Some(&(a, b)) = pairs.get(seed as usize) {
            (gpr[14], gpr[15]) = (a, b);
        }
        gpr[4] = lay.top;
        let mut xmm = [0u128; 16];
        for (n, v) in xmm.iter_mut().enumerate() {
            // Lane values walk the float tables with a stride that differs by seed, so that
            // any two registers pair every kind of value over the seeds.
            let k = |l: usize| (n * (seed as usize + 1) + l * 5 + seed as usize) % 16;
            *v = match seed % 4 {
                0 => (0..4).fold(0, |a, l| a | (f32s[k(l)] as u128) << (32 * l)),
                1 => (0..2).fold(0, |a, l| a | (f64s[k(l)] as u128) << (64 * l)),
                2 => (rnd() as u128) << 64 | rnd() as u128,
                // Small integers in every lane width.
                _ => (0..16).fold(0, |a, l| a | ((rnd() % 5) as u128) << (8 * l)),
            };
        }
        // Values where the packed operations have an edge: by register or qword of data `n`
        // and qword of it `l`.
        let edges = |n: usize, l: usize| -> u64 {
            let q = 2 * n + l;
            match seed {
                // Shift counts (the low qword of the operand) at and around the lane widths.
                12 => [
                    1u64,
                    0,
                    15,
                    7,
                    16,
                    8,
                    17,
                    31,
                    32,
                    33,
                    63,
                    64,
                    65,
                    1 << 32,
                    1 << 63,
                    3,
                ][n % 16]
                    .wrapping_add(l as u64 * 0x0123_4567_89ab_cdef),
                // Words where sums and packs saturate, both ways and just not.
                13 => (0..4).fold(0, |a, k| {
                    const W: [u16; 13] = [
                        0x8000, 0x7fff, 0xffff, 0, 1, 0x80, 0x7f, 0xff, 0x100, 0xff80, 0xff7f,
                        0x7f80, 0x8001,
                    ];
                    a | (W[(q * 4 + k) % 13] as u64) << (16 * k)
                }),
                // Zeros of both signs against each other, and singles at the i32 range's ends
                // and halfway between integers.
                14 => (0..2).fold(0, |a, k| {
                    const F: [f32; 11] = [
                        0.0,
                        -0.0,
                        2147483520.0,
                        2147483648.0,
                        -2147483648.0,
                        -2147483904.0,
                        0.5,
                        2.5,
                        -1.5,
                        9.223_372e18,
                        -9.223_372e18,
                    ];
                    a | (F[(q * 2 + k + n) % 11].to_bits() as u64) << (32 * k)
                }),
                // The same for doubles and i32 and i64.
                _ => {
                    const F: [f64; 13] = [
                        0.0,
                        -0.0,
                        2147483647.5,
                        2147483647.0,
                        2147483646.5,
                        -2147483648.5,
                        -2147483649.0,
                        0.5,
                        2.5,
                        -3.5,
                        9223372036854774784.0,
                        9223372036854775808.0,
                        -9223372036854775808.0,
                    ];
                    F[(q + n) % 13].to_bits()
                }
            }
        };
        if seed >= 12 {
            for (n, v) in xmm.iter_mut().enumerate() {
                *v = edges(n, 0) as u128 | (edges(n, 1) as u128) << 64;
            }
            // Zeros of opposite signs, in both orders, for the operand pairs (0, 1) and
            // (8, 13) of tests_long_gen.rs.
            if seed >= 14 {
                let z = if seed == 14 { 0x8000_0000_u64 } else { 1 << 63 };
                (xmm[0], xmm[1]) = (z as u128, (z as u128) << (z.trailing_zeros() + 1));
                (xmm[8], xmm[13]) = (xmm[0], xmm[1]);
            }
        }
        let mm = std::array::from_fn(|n| {
            // Both halves of the XMM values, and two mm registers alike in none.
            (xmm[n] >> (64 * (n % 2))) as u64
        });
        let mut mem = Mem::seeded(seed, lay);
        // Float seeds have float values in the data too.
        for (k, c) in mem.data.chunks_exact_mut(8).enumerate() {
            if seed >= 12 {
                c.copy_from_slice(&edges(k / 2, k % 2).to_le_bytes());
                continue;
            }
            match seed % 4 {
                0 => {
                    let v = f32s[(k * 2 + seed as usize) % 16] as u64
                        | (f32s[(k * 2 + 7) % 16] as u64) << 32;
                    c.copy_from_slice(&v.to_le_bytes());
                }
                1 => c.copy_from_slice(&f64s[(k * 3 + seed as usize) % 16].to_le_bytes()),
                _ => {}
            }
        }
        let state = State {
            gpr,
            flags: 0,
            xmm,
            mm,
        };
        out.push((state, mem));
    }
    out
}

/// What differs between the host's result and the translated one.
fn diff(host: &(State, Mem), xl: &(State, Mem), b: &Built) -> Vec<String> {
    const NAMES: [&str; 16] = [
        "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12",
        "r13", "r14", "r15",
    ];
    let mut d = Vec::new();
    for n in 0..16 {
        if host.0.gpr[n] != xl.0.gpr[n] {
            d.push(format!(
                "{}: host {:#x}, translated {:#x}",
                NAMES[n], host.0.gpr[n], xl.0.gpr[n]
            ));
        }
        if host.0.xmm[n] != xl.0.xmm[n] {
            d.push(format!(
                "xmm{n}: host {:#034x}, translated {:#034x}",
                host.0.xmm[n], xl.0.xmm[n]
            ));
        }
    }
    for n in 0..8 {
        if host.0.mm[n] != xl.0.mm[n] && !b.x87 {
            d.push(format!(
                "mm{n}: host {:#x}, translated {:#x}",
                host.0.mm[n], xl.0.mm[n]
            ));
        }
    }
    let (hf, xf) = (host.0.flags & !b.undef, xl.0.flags & !b.undef);
    if hf != xf {
        d.push(format!("flags: host {hf:#x}, translated {xf:#x}"));
    }
    for (what, h, x) in [
        ("data", &host.1.data, &xl.1.data),
        ("stack", &host.1.stack, &xl.1.stack),
    ] {
        if let Some(k) = (0..h.len()).find(|&k| h[k] != x[k]) {
            let end = (k + 16).min(h.len());
            d.push(format!(
                "{what}+{k:#x}: host {:02x?}, translated {:02x?}",
                &h[k..end],
                &x[k..end]
            ));
        }
    }
    d
}

/// The module of the cases' functions, compiled, and the translated runner for them.
/// `native`: the module's text for x86-64 builds, else the one for every other target.
pub(crate) fn translate(
    built: &[Built],
    name: &str,
    native: bool,
    change: &dyn Fn(&mut ir_long::Func),
) -> (Xl, Lib) {
    let funcs: Vec<ir_long::Func> = built
        .iter()
        .map(|b| {
            let mut f = lower(b).unwrap_or_else(|r| panic!("{}: refused: {r:x?}", b.name));
            change(&mut f);
            f
        })
        .collect();
    let (ll, _) = llvm_long::module(&funcs, native);
    let lib = compile(&ll, name, &[]);
    let with: Vec<(&Built, TFn)> = built.iter().map(|b| (b, lib.sym(b.start))).collect();
    (Xl::new(&lay(), &with), lib)
}

/// Every case from every input on the host and translated: the differences, as lines.
/// `change` alters each lowered function first (the mutation checks; nothing otherwise).
/// `natives`: the texts to run (`translate`).
pub(crate) fn differences(
    cases: &[Case],
    name: &str,
    natives: &[bool],
    change: &dyn Fn(&mut ir_long::Func),
) -> Vec<String> {
    let lay = lay();
    let built = assemble(cases, &lay);
    let inputs = inputs(&lay);
    let host = host_runs(&built, &inputs);
    let mut out = Vec::new();
    for &native in natives {
        differ(&built, &inputs, &host, name, native, change, &mut out);
    }
    out
}

fn differ(
    built: &[Built],
    inputs: &[(State, Mem)],
    host: &[Vec<(State, Mem)>],
    name: &str,
    native: bool,
    change: &dyn Fn(&mut ir_long::Func),
    out: &mut Vec<String>,
) {
    let text = if native { "x86-64 text" } else { "other text" };
    let (mut xl, _lib) = translate(built, name, native, change);
    for (b, host) in built.iter().zip(host) {
        for (k, ((state, mem), host)) in inputs.iter().zip(host).enumerate() {
            // A wrong lowering (the mutation checks) may also end in a panic: a difference.
            let run = std::panic::AssertUnwindSafe(|| xl.run(b.start, state, mem));
            let Ok(got) = std::panic::catch_unwind(run) else {
                out.push(format!(
                    "{} (input {k}, {text}): the translated run panicked",
                    b.name
                ));
                continue;
            };
            let d = diff(host, &got, b);
            if !d.is_empty() {
                out.push(format!("{} (input {k}, {text}): {}", b.name, d.join("; ")));
            }
        }
    }
}

/// The instruction a case is about, or all of a name that isn't an instruction's and its
/// operands' (tests_long_gen.rs starts one with the `Code`, as `Add_rm32_r32`).
fn instruction(case: &str) -> &str {
    let first = case.split(' ').next().unwrap();
    if first.contains('_') { first } else { case }
}

/// Run the cases in both of a module's texts; fail on any difference from the host processor,
/// with a line for each instruction that has one: how many of its cases, and an example.
pub(crate) fn check(cases: Vec<Case>, name: &str) {
    let lines = differences(&cases, name, &[true, false], &|_| {});
    let mut all: BTreeMap<&str, usize> = BTreeMap::new();
    for c in &cases {
        *all.entry(instruction(&c.name)).or_default() += 1;
    }
    let mut wrong: BTreeMap<&str, (HashSet<&str>, &str)> = BTreeMap::new();
    for l in &lines {
        let case = l.split(" (input ").next().unwrap();
        let of = wrong.entry(instruction(case));
        of.or_insert((HashSet::new(), l.as_str())).0.insert(case);
    }
    let report: Vec<String> = wrong
        .iter()
        .map(|(i, (w, example))| {
            let example: String = example.chars().take(300).collect();
            format!("{i}: {} of {} cases, as {example}", w.len(), all[i])
        })
        .collect();
    assert!(
        report.is_empty(),
        "{name}: {} of {} instructions or cases differ from the host processor:\n{}",
        report.len(),
        all.len(),
        report.join("\n")
    );
}

/// The exit kinds a lowered function may leave with, for the tests that look at the IR.
pub(crate) fn leaves(f: &ir_long::Func) -> Vec<u32> {
    let mut kinds = Vec::new();
    for b in &f.blocks {
        let mut to = |t: &ir_long::To| {
            if let ir_long::To::Out(k, _) = t {
                kinds.push(*k);
            }
        };
        match &b.term {
            ir_long::Term::Jump(t) => to(t),
            ir_long::Term::Br(_, t, e) => {
                to(t);
                to(e);
            }
            ir_long::Term::JumpInd(_) => kinds.push(ir::EXIT_JUMP),
            ir_long::Term::Call { callee, then, .. } => {
                to(then);
                let _: &Callee = callee;
                kinds.push(ir::EXIT_UNWIND);
            }
            ir_long::Term::Exit(k, _) => kinds.push(*k),
            ir_long::Term::Trap { .. } => kinds.push(ir::EXIT_UNWIND),
        }
    }
    kinds.sort();
    kinds.dedup();
    kinds
}

#[test]
fn the_harness_itself() {
    // Host and translated agree on a few plain cases, and a wrong lowering is seen: an add
    // made a sub differs from the processor.
    let cases = || {
        vec![
            case("add rax, rcx", |a, _| {
                a.add(rax, rcx)?;
                a.ret()
            }),
            case("store and load", |a, l| {
                a.mov(rsi, l.data)?;
                a.mov(qword_ptr(rsi + 8), rdx)?;
                a.add(rdx, qword_ptr(rsi + 16))?;
                a.push(rdx)?;
                a.pop(r9)?;
                a.ret()
            }),
        ]
    };
    check(cases(), "harness");
    let wrong = differences(&cases(), "harness-mutant", &[true], &|f| {
        for b in &mut f.blocks {
            for op in &mut b.ops {
                if let ir_long::Op::Bin(o @ ir_long::Bin::Add, ..) = op {
                    *o = ir_long::Bin::Sub;
                }
            }
        }
    });
    assert!(!wrong.is_empty(), "an add lowered as a sub went unnoticed");
    // The host's own results are the processor's: 3 + 20 (input 0: rax 3, rcx 0x11 + 3).
    let lay = lay();
    let built = assemble(&cases()[..1], &lay);
    let inputs = inputs(&lay);
    let host = host_runs(&built, &inputs[..1]);
    assert_eq!(host[0][0].0.gpr[0], 3 + 0x14);
    assert_eq!(host[0][0].0.gpr[4], lay.top + 8);
}
