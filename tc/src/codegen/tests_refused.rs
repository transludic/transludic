//! The functions tc's analyses refuse or guess about, and their callers (deusex-web issue 3010;
//! the cases: win32/pe-interp/jit/src/tests_tcexec_refused_cases.rs), as one program: gathered,
//! analyzed and translated by the whole of tc in IR mode, compiled with rustup's opt and llc,
//! and run by the runtime's own dispatch. Each case must end as the host's CPU ends it.
//!
//! Which analysis refuses which function, and why, is `doc/tcir-refusals/cases.tsv`: a change
//! there means an analysis got better or worse. TC_REFUSED_BLESS=1 rewrites it. TC_REFUSED_PE=
//! <file> writes the program as an exe, for a tc that reports more (refusals.py --bless-facts).
//!
//! What stays in Rust mode (`lowering` refuses it) runs in the interpreter: the Rust text isn't
//! compiled here.

#[path = "tests_refused_chunk.rs"]
mod chunk;
#[path = "tests_refused_elsewhere.rs"]
mod elsewhere;
#[path = "tests_refused_flags.rs"]
mod flags;
#[path = "tests_refused_inner.rs"]
mod inner;
#[path = "tests_refused_ranges.rs"]
mod ranges;
#[path = "tests_refused_steps.rs"]
mod steps;
#[path = "tests_refused_table.rs"]
mod table;
#[path = "tests_refused_tablecall.rs"]
mod tablecall;
#[path = "tests_refused_tailjump.rs"]
mod tailjump;
#[path = "../../../win32/pe-interp/jit/src/tests_child.rs"]
mod tests_child;
#[allow(dead_code)] // what only theseus-jit's harness reads
#[path = "../../../win32/pe-interp/jit/src/tests_tcexec_refused_cases.rs"]
mod tests_tcexec_refused_cases;
#[path = "../../../win32/pe-interp/jit/src/tests_tcexec_refused_cpu.rs"]
mod tests_tcexec_refused_cpu;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use iced_x86::BlockEncoderOptions;
use iced_x86::code_asm::CodeAssembler;
use runtime::{CPU, Context, FuncFn};

use super::tcir_build::{Config, module_sources};
use crate::gather::{EntryPoint, Gather, IP};
use crate::{Import, Module, State, WindowsModule};
use tests_tcexec_refused_cases::{
    Case, DATA, DATA_LEN, DONE, Env, RESULT, RUNS, STACK_END, STACK_LO, cases, start,
};
use tests_tcexec_refused_cpu::{FAULT, Regs, SIZE, differences, run};

const IMAGE: u32 = 0x1_0000;
/// Jump tables, 16 bytes each, from here to `CODE`.
const TABLES: u32 = IMAGE + 0x1000;
const CODE: u32 = IMAGE + 0x3000;

/// The cases' code and tables, and each function's address, by case.
struct Program {
    cases: Vec<Case>,
    at: Vec<Vec<u32>>,
    /// From IMAGE.
    image: Vec<u8>,
    /// The writable sections.
    writable: Vec<std::ops::Range<u32>>,
    /// tc --scan-memory: code addresses in the data are found.
    scan_memory: bool,
    /// Where the code section starts: at `CODE`, or at `IMAGE` for a program with one section.
    code: u32,
    /// The end of the first section.
    end: Option<u32>,
    /// The relocated words: (its address, the code address it holds).
    relocated: Vec<(u32, u32)>,
}

fn assemble(c: &Case, n: usize, env: &Env) -> (Vec<u8>, Vec<u32>) {
    let mut a = CodeAssembler::new(32).unwrap();
    env.labels.borrow_mut().clear();
    c.fns[n](&mut a, env).unwrap();
    let options = BlockEncoderOptions::RETURN_NEW_INSTRUCTION_OFFSETS;
    let r = a.assemble_options(env.at[n] as u64, options).unwrap();
    let labels = env.labels.borrow();
    let at = labels.iter().map(|l| r.label_ip(l).unwrap() as u32);
    (r.inner.code_buffer.clone(), at.collect())
}

fn program(cases: Vec<Case>) -> Program {
    let mut image = vec![0u8; (CODE - IMAGE) as usize];
    let mut at = Vec::new();
    for (k, c) in cases.iter().enumerate() {
        let mut env = Env {
            // Any address in range: the code's length doesn't depend on it.
            at: vec![CODE + 0x8000; c.fns.len()],
            table: TABLES + 0x10 * k as u32,
            labels: Default::default(),
            import: TABLES + 0x10 * k as u32 + 12,
        };
        assert!(env.table < CODE);
        let mut next = IMAGE + image.len() as u32;
        for n in 0..c.fns.len() {
            let bytes = assemble(c, n, &env).0.len() as u32;
            env.at[n] = next;
            next = (next + bytes + 16) & !15;
        }
        for n in 0..c.fns.len() {
            let (code, labels) = assemble(c, n, &env);
            image.resize((env.at[n] - IMAGE) as usize, 0xcc);
            image.extend(code);
            for (i, l) in labels.iter().enumerate() {
                let o = (env.table - IMAGE) as usize + 4 * i;
                image[o..o + 4].copy_from_slice(&l.to_le_bytes());
            }
        }
        if c.import.is_some() {
            let o = (env.import - IMAGE) as usize;
            image[o..o + 4].copy_from_slice(&env.at.last().unwrap().to_le_bytes());
        }
        image.resize((next - IMAGE) as usize, 0xcc);
        at.push(env.at);
    }
    assert!(IMAGE + (image.len() as u32) < DATA);
    Program {
        cases,
        at,
        image,
        writable: vec![],
        scan_memory: false,
        relocated: Vec::new(),
        code: CODE,
        end: None,
    }
}

fn translate(p: &Program, out: &Path) -> anyhow::Result<()> {
    translate_with(p, out, None, true)
}

/// `steps`: the instructions left to an interpreter step (State::ir_steps); `sse`: tc --sse.
fn translate_with(
    p: &Program,
    out: &Path,
    steps: Option<super::Steps>,
    sse: bool,
) -> anyhow::Result<()> {
    gathered(p, steps, sse).generate(false, true, false, out.to_str().unwrap())
}

/// `p` after discovery.
fn gathered(p: &Program, steps: Option<super::Steps>, sse: bool) -> State {
    // As `tc --no-rustfmt --sse`, the options of the programs refusals.py reads.
    crate::RUSTFMT.store(false, std::sync::atomic::Ordering::Relaxed);
    crate::SSE32.store(sse, std::sync::atomic::Ordering::Relaxed);
    let end = IMAGE + p.image.len() as u32;
    let imports = p.cases.iter().enumerate().filter_map(|(k, c)| {
        Some(Import {
            dll: "msvcrt".into(),
            func: c.import?.into(),
            iat_addr: TABLES + 0x10 * k as u32 + 12,
            addr: *p.at[k].last().unwrap(),
            data: false,
            module: false,
        })
    });
    let mut s = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            image_base: IMAGE,
            entry_point: p.at[0][0],
            code_memory: p.code..end,
            imports: imports.collect(),
            image_size: p.image.len() as u32,
            writable: p.writable.clone(),
            reloc_code: p.relocated.clone(),
            ..Default::default()
        }),
        ir_steps: steps,
        ..Default::default()
    };
    let sections = [IMAGE].into_iter().chain(p.end);
    let ends = p.end.into_iter().chain([(end + 0xfff) & !0xfff]);
    for (a, b) in sections.zip(ends) {
        s.mem.reserve("image".into(), a, b - a);
    }
    s.mem.write_bytes(IMAGE, &p.image);
    s.gather(Gather {
        entry_points: (p.at.iter().flatten())
            .map(|&a| EntryPoint::Single(IP::Flat(a)))
            .collect(),
        scan_memory: p.scan_memory,
        ..Default::default()
    });
    s
}

/// Refusals by case, function, analysis: (case, function, analysis, reason).
type Refusals = BTreeSet<(String, usize, String, String)>;

fn refusals(p: &Program, out: &Path) -> Refusals {
    // Each function's addresses start at its own; a chunk split off is inside it.
    let mut of = BTreeMap::new();
    for (c, at) in p.cases.iter().zip(&p.at) {
        for (n, &a) in at.iter().enumerate() {
            of.insert(a, (c.name, n));
        }
    }
    let text = std::fs::read_to_string(out.join("refused.tsv")).unwrap();
    let mut v = Refusals::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split('\t').collect();
        if f[0] == "why" {
            let pc = u32::from_str_radix(f[1], 16).unwrap();
            let (_, &(case, n)) = of.range(..=pc).next_back().unwrap();
            v.insert((case.into(), n, f[2].into(), f[3].into()));
        }
    }
    v
}

const EXPECTED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../doc/tcir-refusals/cases.tsv"
);

fn expected() -> (String, Refusals) {
    let text = std::fs::read_to_string(EXPECTED).unwrap_or_default();
    let mut v = Refusals::new();
    for l in text.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = l.split('\t').collect();
        v.insert((f[0].into(), f[1].parse().unwrap(), f[2].into(), f[3].into()));
    }
    (text, v)
}

/// The analyses refused.tsv has. cases.tsv's lines of others stay as they are.
const HERE: [&str; 6] = [
    "lowering",
    "x87 depth",
    "x87 return",
    "control word",
    "direct call",
    "leaf",
];

/// What differs from cases.tsv; nothing after TC_REFUSED_BLESS=1 rewrote it.
fn check_refusals(p: &Program, got: &Refusals) -> Vec<String> {
    let there = |r: &(String, usize, String, String)| {
        (p.cases.iter()).any(|c| c.name == r.0 && r.1 < c.fns.len())
    };
    let (text, all) = expected();
    let (want, other): (Refusals, Refusals) =
        all.into_iter().partition(|r| HERE.contains(&r.2.as_str()));
    if std::env::var_os("TC_REFUSED_BLESS").is_some() {
        let mut s: String = text
            .lines()
            .filter(|l| l.starts_with('#'))
            .map(|l| format!("{l}\n"))
            .collect();
        let other = other.into_iter().filter(there).collect();
        for (case, n, analysis, why) in got.union(&other) {
            s += &format!("{case}\t{n}\t{analysis}\t{why}\n");
        }
        std::fs::write(EXPECTED, s).unwrap();
        return Vec::new();
    }
    let mut bad = Vec::new();
    // A line of a case or function that is gone would count as a test of its reason.
    let stale: Vec<_> = other.iter().filter(|r| !there(r)).collect();
    if !stale.is_empty() {
        bad.push(format!("cases.tsv has lines of no case: {stale:?}"));
    }
    let list = |a: &Refusals, b: &Refusals| -> String {
        a.difference(b)
            .map(|(c, n, a, w)| format!("  {c}/{n}: {a}: {w}\n"))
            .collect()
    };
    if *got != want {
        bad.push(format!(
            "the analyses refuse other functions than doc/tcir-refusals/cases.tsv says \
             (TC_REFUSED_BLESS=1 rewrites it).\nno longer refused:\n{}refused now:\n{}",
            list(&want, got),
            list(got, &want)
        ));
    }
    bad
}

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}

/// The runtime's functions the cases' modules call. One that isn't here fails the test by name.
fn runtime_fns() -> Vec<(&'static str, usize)> {
    use runtime::tcir as t;
    vec![
        ("tcir_dispatch", t::tcir_dispatch as *const () as usize),
        (
            "tcir_recursion_room",
            t::tcir_recursion_room as *const () as usize,
        ),
        (
            "tcir_call_skipped",
            t::tcir_call_skipped as *const () as usize,
        ),
        (
            "tcir_call_nested",
            t::tcir_call_nested as *const () as usize,
        ),
        ("tcir_finish", t::tcir_finish as *const () as usize),
        ("tcir_x87", t::tcir_x87 as *const () as usize),
        ("tcir_xchg", t::tcir_xchg as *const () as usize),
        ("tcir_locked", t::tcir_locked as *const () as usize),
        ("tcir_rep_stos", t::tcir_rep_stos as *const () as usize),
        ("tcir_rep_movs", t::tcir_rep_movs as *const () as usize),
        (
            "tcir_divide_error",
            t::tcir_divide_error as *const () as usize,
        ),
        ("tcir_trap", t::tcir_trap as *const () as usize),
        (
            "tcir_ret_flags_trap",
            t::tcir_ret_flags_trap as *const () as usize,
        ),
        ("tcir_spin", t::tcir_spin as *const () as usize),
        ("tcir_safepoint", t::tcir_safepoint as *const () as usize),
        ("tcir_rdtsc", t::tcir_rdtsc as *const () as usize),
        ("tcir_rcpss", t::tcir_rcpss as *const () as usize),
        ("tcir_rsqrtss", t::tcir_rsqrtss as *const () as usize),
        ("tcir_f2xm1", t::tcir_f2xm1 as *const () as usize),
        ("tcir_fscale", t::tcir_fscale as *const () as usize),
        ("tcir_fyl2x", t::tcir_fyl2x as *const () as usize),
        ("tcir_fyl2xp1", t::tcir_fyl2xp1 as *const () as usize),
        ("tcir_fpu_image", t::tcir_fpu_image as *const () as usize),
        ("tcir_fist", t::tcir_fist as *const () as usize),
        ("tcir_port_in", t::tcir_port_in as *const () as usize),
        ("tcir_cmpxchg", t::tcir_cmpxchg as *const () as usize),
        ("tcir_cmpxchg8b", t::tcir_cmpxchg8b as *const () as usize),
        ("tcir_fprem", t::tcir_fprem as *const () as usize),
        ("tcir_fprem_cc", t::tcir_fprem_cc as *const () as usize),
        ("tcir_ldmxcsr", t::tcir_ldmxcsr as *const () as usize),
        ("tcir_stmxcsr", t::tcir_stmxcsr as *const () as usize),
        ("tcir_maskmov", t::tcir_maskmov as *const () as usize),
        ("tcir_attention", t::tcir_attention as *const () as usize),
        ("tcir_left", t::tcir_left as *const () as usize),
        ("tcir_builtin", t::tcir_builtin as *const () as usize),
        ("tcir_call", t::tcir_call as *const () as usize),
        ("tcir_jump", t::tcir_jump as *const () as usize),
        (
            "tcir_ret_dispatch",
            t::tcir_ret_dispatch as *const () as usize,
        ),
        ("tcir_leave", t::tcir_leave as *const () as usize),
        ("tcir_bcd", runtime::tcir_bcd as *const () as usize),
    ]
}

/// A function as generated.rs has it: its symbol, the function whose own address clears the
/// flags, and how its wrapper enters it.
#[derive(Clone, Copy)]
struct Code {
    at: usize,
    of: u32,
    how: How,
}
#[derive(Clone, Copy, PartialEq)]
enum How {
    Enter,
    /// The caller's flags stay.
    Flags,
    Leaf,
}

struct Loaded {
    /// Block address -> its function's code; none if `lowering` refused it.
    owner: BTreeMap<u32, Option<Code>>,
    /// The blocks tc gave no entry: the interpreter's in the code map.
    dropped: BTreeSet<u32>,
    /// On x86-64 register-form builds, the real `CodeMap` backed by `IrBodies` and `@tcir_enter`.
    ir_funcs: Option<runtime::CodeMap<FuncFn>>,
    /// `tcir_xmm_off`, 0 if no module reads it.
    xmm_off: usize,
}
static LOADED: OnceLock<Loaded> = OnceLock::new();

/// Every function's `f_X`: what its wrapper in generated.rs does.
fn call(ctx: &mut Context, entry: u32) -> u32 {
    use runtime::tcir::{TFn, call_leaf, enter, enter_with_flags};
    let loaded = LOADED.get().unwrap();
    if loaded.ir_funcs.is_some() {
        return ctx.dispatch(entry);
    }
    let code = loaded.owner[&entry];
    // Not in FUNCS either: dispatch gives it to the interpreter.
    let Some(c) = code else {
        return ctx.dispatch(entry);
    };
    let t = unsafe { std::mem::transmute::<usize, TFn>(c.at) };
    if c.how == How::Leaf {
        return call_leaf(ctx, entry, c.of, t);
    }
    if ctx.depth >= runtime::max_depth() {
        return entry;
    }
    ctx.depth += 1;
    let r = match c.how {
        How::Flags => enter_with_flags(ctx, entry, c.of, t),
        _ => enter(ctx, entry, c.of, t),
    };
    ctx.depth -= 1;
    r
}

unsafe extern "C-unwind" fn tcc(st: *mut u8, entry: u32) -> u32 {
    unsafe { runtime::tcir::shim(st, entry, call) }
}

unsafe extern "C-unwind" fn tcic(st: *mut u8, entry: u32) -> u32 {
    unsafe { runtime::tcir::cached_leaf(st, entry, call) }
}

/// The hexadecimal number at the start of `s`.
fn hex(s: &str) -> u32 {
    let end = s.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(s.len());
    u32::from_str_radix(&s[..end], 16).unwrap_or_else(|_| panic!("no number: {s:.40}"))
}

/// All of the generated Rust.
fn generated(out: &Path) -> String {
    let src = out.join("src");
    let mut files = vec![src.join("generated.rs")];
    if let Ok(d) = std::fs::read_dir(src.join("generated")) {
        files.extend(d.map(|e| e.unwrap().path()));
    }
    files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .collect()
}

pub(super) fn tool(name: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("TCIR_LLVM_BIN")
        .map(PathBuf::from)
        .or_else(|| {
            let o = Command::new("rustc").args(["--print", "sysroot"]).output();
            let root = String::from_utf8(o.ok()?.stdout).ok()?;
            Some(Path::new(root.trim()).join("lib/rustlib/x86_64-unknown-linux-gnu/bin"))
        })?;
    Some(dir.join(name)).filter(|p| p.exists())
}

fn command(c: &mut Command) {
    let o = c.output().unwrap();
    let text = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{c:?}: {text}");
}

const HOST: &str = "x86_64-unknown-linux-gnu";

/// The modules a build of TC_REFUSED_TARGET compiles, else of this host. Those of ARM64 are LLVM
/// IR for any CPU: compiled for this host they show what ARM64's calls do.
fn sources(out: &Path) -> Vec<PathBuf> {
    let target = std::env::var("TC_REFUSED_TARGET");
    module_sources(&out.join("ir"), target.as_deref().unwrap_or(HOST))
}

/// The modules' objects, with the arguments the generated build.rs has.
fn compile(sources: &[PathBuf], opt: &Path, llc: &Path) -> Vec<PathBuf> {
    let cfg = Config::for_target(HOST, "", String::new());
    assert!(!sources.is_empty());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let one = |ll: &PathBuf| {
        let text = std::fs::read(ll).unwrap();
        let cfg = cfg.for_module(&text).unwrap_or(cfg.clone());
        let (bc, obj) = (ll.with_extension("bc"), ll.with_extension("o"));
        command(
            Command::new(opt)
                .args(&cfg.opt_args)
                .arg(ll)
                .arg("-o")
                .arg(&bc),
        );
        command(
            Command::new(llc)
                .args(&cfg.llc_args)
                .arg(&bc)
                .arg("-o")
                .arg(&obj),
        );
        obj
    };
    std::thread::scope(|s| {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    let mut objs = Vec::new();
                    loop {
                        let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(ll) = sources.get(n) else {
                            return objs;
                        };
                        objs.push(one(ll));
                    }
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect()
    })
}

/// The symbols the modules use and don't define: a `jmp` through a slot for each function of
/// the runtime (by name) and each C entry (tcc_X, tcic_X), and the runtime's data.
fn stubs(sources: &[PathBuf]) -> String {
    let mut names = BTreeSet::new();
    for ll in sources {
        let text = std::fs::read_to_string(ll).unwrap();
        for l in text.lines() {
            let external = l.starts_with("declare ") || l.contains(" = external ");
            let Some((_, name)) = l.split_once('@').filter(|_| external) else {
                continue;
            };
            let name = &name[..name.find(['(', ' ']).unwrap()];
            // Every module declares all of the runtime.
            let used = |(at, _): (usize, &str)| {
                !text[at + 1 + name.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
            };
            if text
                .match_indices(&format!("@{name}"))
                .filter(|&m| used(m))
                .count()
                > 1
            {
                names.insert(name.to_string());
            }
        }
    }
    let known = runtime_fns();
    let mut s = String::from(".text\n");
    let mut data = String::from(".data\n.balign 16\n");
    for slot in ["tcc", "tcic"] {
        data += &format!(".globl slot_{slot}\nslot_{slot}: .quad 0\n");
    }
    for n in names {
        let value = match n.as_str() {
            _ if n.starts_with("llvm.") => continue,
            // `run_all` sets it.
            "tcir_xmm_off" => Some(0),
            "tcir_fpu_cw_off" => Some(runtime::tcir::tcir_fpu_cw_off),
            "tcir_mmx_off" => Some(runtime::tcir::tcir_mmx_off),
            "tcir_mmx_stride" => Some(runtime::tcir::tcir_mmx_stride),
            "tcir_func_cache_off" => Some(runtime::tcir::tcir_func_cache_off as u64),
            "tcir_x87_pc_force" => Some(runtime::x87_pc_force() as u64),
            "tcir_max_depth" => Some(runtime::max_depth() as u64),
            "tcir_parallel" | "tcir_after_return" | "tcir_safepoint_requests" => Some(0),
            _ => None,
        };
        if let Some(v) = value {
            data += &format!(".globl {n}\n{n}: .quad {v}\n");
        } else if n.starts_with("tcc_") {
            s += &format!(".globl {n}\n{n}: jmp *slot_tcc(%rip)\n");
        } else if let Some(x) = n.strip_prefix("tcic_") {
            s += &format!(".globl {n}\n{n}: mov $0x{x}, %esi\njmp *slot_tcic(%rip)\n");
        } else if n.starts_with("tcir_iat_") {
            data += &format!(".globl {n}\n{n}: .zero 4096\n");
        } else if known.iter().any(|(k, _)| *k == n) {
            data += &format!(".globl slot_{n}\nslot_{n}: .quad 0\n");
            s += &format!(".globl {n}\n{n}: jmp *slot_{n}(%rip)\n");
        } else {
            // The C library's, or one this file has to learn.
            assert!(!n.starts_with("tcir_"), "runtime_fns has no {n}");
        }
    }
    let own: String = data
        .lines()
        .filter_map(|l| l.strip_prefix(".globl slot_"))
        .map(|n| format!(".protected slot_{n}\n"))
        .collect();
    format!("{own}{s}{data}.section .note.GNU-stack,\"\",@progbits\n")
}

/// Compiles, links and loads the modules, and reads the functions' wrappers and block lists out
/// of the generated Rust.
fn load(out: &Path) -> &'static Loaded {
    let (Some(opt), Some(llc)) = (tool("opt"), tool("llc")) else {
        panic!(
            "no opt and llc: the toolchain needs llvm-tools, or TCIR_LLVM_BIN a folder with them"
        );
    };
    let sources = sources(out);
    let objs = compile(&sources, &opt, &llc);
    let (asm, so) = (out.join("stubs.s"), out.join("cases.so"));
    std::fs::write(&asm, stubs(&sources)).unwrap();
    command(
        Command::new("cc")
            .args(["-shared", "-nostartfiles", "-Wl,-z,defs", "-o"])
            .arg(&so)
            .arg(&asm)
            .args(&objs)
            .args(["-lm", "-lc"]),
    );
    let file = CString::new(so.to_str().unwrap()).unwrap();
    let h = unsafe { dlopen(file.as_ptr(), 2) };
    assert!(!h.is_null(), "{:?}", unsafe {
        std::ffi::CStr::from_ptr(dlerror())
    });
    let symbol = |n: &str| {
        let c = CString::new(n).unwrap();
        unsafe { dlsym(h, c.as_ptr()) as usize }
    };
    let mut slots = runtime_fns();
    slots.push(("tcc", tcc as *const () as usize));
    slots.push(("tcic", tcic as *const () as usize));
    for (n, f) in slots {
        let slot = symbol(&format!("slot_{n}")) as *mut usize;
        if !slot.is_null() {
            unsafe { *slot = f };
        }
    }

    let text = generated(out);
    let enter_sym = symbol("tcir_enter");
    let (owner, dropped, ir_funcs) = if enter_sym != 0
        && let Some(parsed) = crate::tables::read_ir_code_map(&text, "FUNCS")
    {
        let table_sym = symbol(&parsed.table_sym);
        assert!(table_sym != 0, "no {}", parsed.table_sym);
        let enter: runtime::codemap::EnterFn = unsafe { std::mem::transmute(enter_sym) };
        let ir: &'static runtime::IrBodies = Box::leak(Box::new(runtime::IrBodies {
            enter,
            table: table_sym as *const i32,
            len: parsed.len,
            clear_flags_end: parsed.clear_flags_end,
            clear_df_end: parsed.clear_df_end,
        }));
        let has_dropped = parsed
            .fns
            .iter()
            .any(|f| f.ends_with("interp_api::dropped"));
        let fns: &'static [FuncFn] = if has_dropped {
            Box::leak(Box::new([runtime::interp_api::dropped as FuncFn]))
        } else {
            &[]
        };
        let old_base = parsed.fns.len() as u32;
        let new_base = fns.len() as u32;
        // Map each function/chunk entry to its whole-function address from the non-x86_64 wrappers
        // (for `tests_refused_chunk.rs`), and each block address to its chunk owner.
        let mut whole_of: BTreeMap<u32, u32> = BTreeMap::new();
        for l in text.lines() {
            let Some(at) = l.trim_start().strip_prefix("pub fn f_") else {
                continue;
            };
            let Some(args) = l.split("(ctx, entry, ").nth(1) else {
                continue;
            };
            let Some((of, _)) = args.split_once(", ") else {
                continue;
            };
            whole_of.insert(hex(at), hex(&of[2..]));
        }
        let portable_rows: BTreeMap<u32, u32> = crate::tables::read_code_map(&text, "FUNCS")
            .into_iter()
            .filter_map(|(a, f)| Some((a, hex(f.strip_prefix("f_")?))))
            .collect();
        let mut owner = BTreeMap::new();
        let mut dropped = BTreeSet::new();
        let mut tables = Vec::new();
        for (first, starts, words) in parsed.tables {
            let mut new_starts = Vec::with_capacity(starts.len());
            let mut new_words = Vec::with_capacity(words.len());
            for (g, w) in starts.windows(2).enumerate() {
                new_starts.push(new_words.len() as u32);
                let base_addr = (first + g as u32) << runtime::codemap::GRANULE_BITS;
                for &word in &words[w[0] as usize..w[1] as usize] {
                    let addr = base_addr | (word & 0xff);
                    let num = word >> runtime::codemap::GRANULE_BITS;
                    if num < old_base {
                        if parsed.fns[num as usize].ends_with("interp_api::dropped") {
                            dropped.insert(addr);
                            owner.insert(addr, None);
                            new_words.push(word & 0xff);
                        } else {
                            // Refused (Rust-mode) function: omitted so `ctx.dispatch` interprets it.
                            owner.insert(addr, None);
                        }
                    } else {
                        let ir_idx = num - old_base;
                        let body_addr = unsafe {
                            (ir.table as *const u8).offset(*ir.table.add(ir_idx as usize) as isize)
                                as usize
                        };
                        let chunk = portable_rows.get(&addr).copied().unwrap_or(addr);
                        let of = whole_of.get(&chunk).copied().unwrap_or(chunk);
                        owner.insert(
                            addr,
                            Some(Code {
                                at: body_addr,
                                of,
                                how: How::Enter,
                            }),
                        );
                        new_words.push(
                            ((new_base + ir_idx) << runtime::codemap::GRANULE_BITS) | (word & 0xff),
                        );
                    }
                }
            }
            new_starts.push(new_words.len() as u32);
            tables.push(runtime::CodeTable {
                first,
                starts: new_starts.leak(),
                rows: new_words.leak(),
                fns,
                ir: Some(ir),
            });
        }
        (
            owner,
            dropped,
            Some(runtime::CodeMap(Box::leak(tables.into_boxed_slice()))),
        )
    } else {
        let mut code = BTreeMap::new();
        for l in text.lines() {
            let Some(at) = l.trim_start().strip_prefix("pub fn f_") else {
                continue;
            };
            let how = if l.contains("tcir::call_leaf(") {
                How::Leaf
            } else if l.contains("tcir::enter(") {
                How::Enter
            } else if l.contains("tcir::enter_with_flags(") {
                How::Flags
            } else {
                continue;
            };
            let (entry, args) = (hex(at), l.split("(ctx, entry, ").nth(1).unwrap());
            let (of, name) = args.split_once(", ").unwrap();
            let of = hex(&of[2..]);
            let name = &name[..name.find(')').unwrap()];
            let at = symbol(name);
            assert!(at != 0, "no {name}");
            code.insert(entry, Code { at, of, how });
        }
        assert!(!code.is_empty(), "no wrapper found in the generated code");
        let rows = crate::tables::read_code_map(&text, "FUNCS");
        // A block tc dropped (runtime::interp_api::dropped) has no function.
        let dropped = (rows.iter())
            .filter(|(_, f)| f.ends_with("interp_api::dropped"))
            .map(|(addr, _)| *addr)
            .collect();
        let owner = (rows.iter())
            .map(|(addr, f)| {
                let f = f.strip_prefix("f_");
                (*addr, f.and_then(|f| code.get(&hex(f)).copied()))
            })
            .collect();
        (owner, dropped, None)
    };
    let xmm_off = symbol("tcir_xmm_off");
    LOADED.get_or_init(|| Loaded {
        owner,
        dropped,
        ir_funcs,
        xmm_off,
    })
}

fn regs(ctx: &Context) -> Regs {
    let (r, f) = (&ctx.cpu.regs, &ctx.cpu.fpu);
    Regs {
        gpr: [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi],
        flags: ctx.cpu.flags.bits(),
        cw: f.control,
        st: (f.st_top..8).map(|n| f.st[n]).collect(),
    }
}

/// A division by zero, as the CPU's harness handles it (FAULT).
fn divide_error(ctx: &mut Context, _: u32, _: u32, _: bool) -> Option<u32> {
    for (n, x) in regs(ctx).gpr.into_iter().enumerate() {
        ctx.memory.write::<u32>(FAULT + 4 + 4 * n as u32, x);
    }
    Some(ctx.memory.read::<u32>(FAULT))
}

/// Where the compiled code keeps the xmm registers between functions: tc's tests build the
/// runtime without SSE, so its CPU has none.
#[repr(align(64))]
struct Xmm([u8; 256]);

/// Runs every case on the CPU and translated; what differs, except what `known_wrong` allows.
///
/// A case's first function is entered from outside, where nothing reads the flags it ends with:
/// tc stores them at a `ret` only for a caller in the program that reads them (callflags.rs). So
/// a case with `flags` compares them after a function marked for that, and no other. Its marked
/// callees are entered from outside as well: what they leave there is what their caller reads.
fn run_all(p: &Program, l: &Loaded) -> Vec<String> {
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
    runtime::set_divide_error_hook(divide_error);
    let xmm = Box::leak(Box::new(Xmm([0; 256])));
    if l.xmm_off != 0 {
        let off = (&raw mut xmm.0 as u64).wrapping_sub(&raw const ctx.cpu as u64);
        unsafe { *(l.xmm_off as *mut u64) = off };
    }
    let returned = super::callflags::RETURNED.with_borrow(BTreeSet::clone);
    let mut bad = Vec::new();
    for (c, at) in p.cases.iter().zip(&p.at) {
        let mut wrong = false;
        let marked = |n: &usize| c.flags && returned.contains(&at[*n]);
        let callees = (1..at.len()).filter(marked);
        let starts: Vec<usize> = [0].into_iter().chain(callees).collect();
        if c.flags && !starts.iter().any(marked) {
            bad.push(format!("{}: no function returns flags", c.name));
        }
        // And at the bound of the call depth, where every call is refused and the trampoline
        // makes it.
        let depths = [0, runtime::max_depth() - 1];
        let runs = (0..RUNS).flat_map(|k| depths.map(|d| (k, d)));
        for (n, (k, depth)) in starts
            .iter()
            .flat_map(|&n| runs.clone().map(move |r| (n, r)))
        {
            let mut mem = vec![0; SIZE];
            mem[IMAGE as usize..][..p.image.len()].copy_from_slice(&p.image);
            let s = start(&mut mem, k, 0);
            ctx.memory.bytes.copy_from_slice(&mem);
            let cpu = run(&mut mem, at[n], DONE, &s).unwrap();
            ctx.cpu = CPU::default();
            let r = &mut ctx.cpu.regs;
            [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = s.gpr;
            ctx.cpu.fpu.control = s.cw;
            // The runtime's trampoline (Context::enter_func), up to the return to DONE.
            let mut pc = at[n];
            ctx.depth = depth;
            while pc != DONE {
                ctx.unwinding = false;
                pc = ctx.dispatch(pc);
            }
            assert_eq!(ctx.depth, depth, "{}, run {k}: call depth", c.name);
            // fs:[0] is address 0.
            let windows = (DATA..DATA + DATA_LEN)
                .chain(0..4)
                .chain(STACK_LO..STACK_END);
            let differ = |ctx: &Context| {
                let bytes = windows.clone().map(|a| (a, ctx.memory.bytes[a as usize]));
                differences(
                    &regs(ctx),
                    bytes,
                    &cpu,
                    &mem,
                    STACK_LO..STACK_END,
                    marked(&n),
                )
            };
            let mut d = differ(&ctx);
            if c.known_wrong.is_some() && depth == 0 && !d.is_empty() {
                wrong = true;
                ctx.cpu.regs.eax = cpu.gpr[0];
                let result = RESULT as usize..RESULT as usize + 4;
                ctx.memory.bytes[result.clone()].copy_from_slice(&mem[result]);
                d = differ(&ctx);
            }
            if !d.is_empty() {
                bad.push(format!(
                    "{}/{n}, run {k} at depth {depth}: {}",
                    c.name,
                    d.join("; ")
                ));
            }
        }
        if let Some(why) = c.known_wrong.filter(|_| !wrong) {
            bad.push(format!("{} agrees now: drop its mark \"{why}\"", c.name));
        }
    }
    bad
}

/// TC_REFUSED_PE: the program as a PE32 exe, every function exported.
fn write_pe(p: &Program, file: &str) {
    let names: Vec<(String, u32)> = (p.cases.iter().zip(&p.at))
        .flat_map(|(c, at)| (at.iter().enumerate()).map(|(n, &a)| (format!("{}/{n}", c.name), a)))
        .collect();
    let mut names = names;
    names.sort();
    // The export directory, in the image's first page after the headers.
    let base = IMAGE + p.image.len().next_multiple_of(0x1000) as u32;
    let rva = |o: usize| base - IMAGE + o as u32;
    let n = names.len();
    let mut e = vec![0u8; 40];
    let put = |e: &mut Vec<u8>, at: usize, v: u32| e[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(&mut e, 16, 1);
    for (at, v) in [
        (20, n as u32),
        (24, n as u32),
        (28, rva(40)),
        (32, rva(40 + 4 * n)),
        (36, rva(40 + 8 * n)),
    ] {
        put(&mut e, at, v);
    }
    e.extend(names.iter().flat_map(|(_, a)| (a - IMAGE).to_le_bytes()));
    let mut strings = Vec::new();
    for (s, _) in &names {
        let at = rva(40 + 10 * n + strings.len());
        e.extend(at.to_le_bytes());
        strings.extend(s.bytes().chain([0]));
    }
    e.extend((0..n as u16).flat_map(u16::to_le_bytes));
    put(&mut e, 12, rva(40 + 10 * n));
    e.extend(strings);

    let sections = [
        (&b".text"[..], TABLES, &p.image[0x1000..], 0x6000_0020u32),
        (&b".rdata"[..], base, &e[..], 0x4000_0040),
    ];
    let mut f = vec![0u8; 0x400];
    f[..2].copy_from_slice(b"MZ");
    put(&mut f, 0x3c, 0x40);
    f[0x40..0x44].copy_from_slice(b"PE\0\0");
    put(&mut f, 0x44, 0x14c | (sections.len() as u32) << 16);
    put(&mut f, 0x54, 0x0103_00e0);
    let end = base - IMAGE + (e.len() as u32).next_multiple_of(0x1000);
    for (at, v) in [
        (0, 0x10b),
        (16, p.at[0][0] - IMAGE),
        (28, IMAGE),
        (32, 0x1000),
        (36, 0x200),
        (40, 4),
        (48, 4),
        (56, end),
        (60, 0x400),
        (68, 3),
        (72, 0x10_0000),
        (76, 0x1000),
        (80, 0x10_0000),
        (84, 0x1000),
        (92, 16),
        (96, rva(0)),
        (100, e.len() as u32),
    ] {
        put(&mut f, 0x58 + at, v);
    }
    let mut table = 0x58 + 0xe0;
    for (name, at, bytes, flags) in sections {
        f[table..table + name.len()].copy_from_slice(name);
        let raw = f.len() as u32;
        let size = (bytes.len() as u32).next_multiple_of(0x200);
        for (o, v) in [
            (8, bytes.len() as u32),
            (12, at - IMAGE),
            (16, size),
            (20, raw),
            (36, flags),
        ] {
            put(&mut f, table + o, v);
        }
        f.extend(bytes);
        f.resize((raw + size) as usize, 0);
        table += 40;
    }
    std::fs::write(file, f).unwrap();
    // The functions' addresses, for refusals.py --bless-facts.
    let list = names.iter().map(|(n, a)| format!("{a:x}\t{n}\n"));
    std::fs::write(format!("{file}.tsv"), list.collect::<String>()).unwrap();
}

/// tc takes its modes from the environment, once per process: the test proper runs in a process
/// of its own (`refused_functions_child`).
#[test]
fn refused_functions_run_as_on_the_cpu() {
    in_child("refused_functions_child", &[]);
}

/// Runs the ignored test `name` of this module in a process of its own, in IR mode with `modes`,
/// and TC_REFUSED_OUT an empty folder. All the cases take seconds; a wrong translation may loop for
/// ever, and is ended after 5 minutes.
fn in_child(name: &str, modes: &[(&str, &str)]) {
    let folder = format!("tc-{}-{}", name.replace("::", "-"), std::process::id());
    let out = std::env::temp_dir().join(folder);
    // An earlier process of this number may have failed and kept its own.
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir(&out).unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .arg(format!("{module}::{name}"))
        .env("TC_REFUSED_OUT", &out);
    // The caller's modes of tc would change what is translated, and how.
    for (k, _) in std::env::vars_os() {
        let name = k.to_string_lossy();
        if name.starts_with("TC_") && !name.starts_with("TC_REFUSED_") {
            c.env_remove(&k);
        }
    }
    c.env("TC_IR", "all").env("TC_DATAFLOW_STATS", "1");
    c.envs(modes.iter().copied());
    let o = tests_child::output(&mut c, name, Duration::from_secs(300));
    let text = String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.success() && text.contains("1 passed"),
        "(kept: {}) {text}",
        out.display()
    );
    let _ = std::fs::remove_dir_all(out);
}

#[test]
#[ignore = "refused_functions_run_as_on_the_cpu runs it, with tc's environment"]
fn refused_functions_child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    let (undefined, defined): (Vec<_>, Vec<_>) =
        (cases().into_iter()).partition(|c| c.undefined_flags.is_some());
    let p = program(defined);
    if let Ok(file) = std::env::var("TC_REFUSED_PE") {
        write_pe(&p, &file);
    }
    translate(&p, &out).unwrap();
    let got = refusals(&p, &out);
    // Everything that is wrong, so that one finding doesn't hide another. Each part is also
    // printed as it ends: a wrong translation may crash the next one.
    let mut bad = Vec::new();
    let mut add = |more: Vec<String>| {
        for b in &more {
            eprintln!("WRONG {b}");
        }
        bad.extend(more);
    };
    // The modules are built for this host, and the CPU's results are its own.
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        let l = load(&out);
        let mut unowned = Vec::new();
        // What runs in the interpreter is what the lowering refused, and no more. A function
        // that stands for an import is the system's to tc (gather `discover`), which has
        // neither code nor a refusal for it.
        for (c, at) in p.cases.iter().zip(&p.at) {
            for (n, a) in at.iter().enumerate() {
                let refused = got.iter().any(|(case, k, analysis, _)| {
                    (*case == c.name && *k == n) && analysis == "lowering"
                });
                let compiled = l.owner.get(a).is_some_and(Option::is_some);
                let system = c.import.is_some() && n + 1 == at.len();
                let right = if system {
                    !refused && !l.owner.contains_key(a)
                } else {
                    refused != compiled
                };
                if !right {
                    unowned.push(format!(
                        "{}/{n}: system {system}, refused {refused}, compiled {compiled}",
                        c.name
                    ));
                }
            }
        }
        add(unowned);
        add(run_all(&p, l));
    }
    for c in undefined {
        let (name, n) = (c.name, c.undefined_flags.unwrap());
        let p = program(vec![c]);
        let dir = out.join(name);
        std::fs::create_dir(&dir).unwrap();
        let e = match translate(&p, &dir) {
            Ok(()) => "tc took it".into(),
            Err(e) => format!("{e:#}"),
        };
        let at = format!("function {:#x}: the flags ", p.at[0][n]);
        if !(e.contains(&at) && e.contains("where nothing defines them")) {
            add(vec![format!("{name}: {e}")]);
        }
    }
    // The table last, and never blessed while something else is wrong.
    let blessing = std::env::var_os("TC_REFUSED_BLESS").is_some();
    if bad.is_empty() || !blessing {
        bad.extend(check_refusals(&p, &got));
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}
