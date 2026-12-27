//! Adversarial multi-core litmus suite executing REAL compiled x86 -> LLVM IR -> ARM64/x86-64
//! machine code (`#2847`, THREADING-PLAN.md §3.5).
//!
//! Run on Apple Silicon (M2) with:
//!   `cargo test --manifest-path win32/pe-interp/jit/Cargo.toml --lib --release -- tests_tso_litmus --nocapture`
//!
//! Compiles real x86 functions via `front::tcfn` + `llvm::module_tc_body(..., row)` + `opt -O2` +
//! `llc -O2` (`-mcpu=apple-m1` on macOS ARM64) + `cc -shared` + `dlopen`, then runs all 10
//! adversarial multi-core litmus tests (including compiled `TC_TSO=off` negative controls on M2!).

use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::ffi::{CString, c_char, c_int, c_void};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering, fence};
use std::sync::{Arc, Mutex};
use std::thread;

use iced_x86::code_asm::*;
use runtime::{CPU, CodeMap, Context, Memory};

use crate::calls::{Args, How, REGS, Row};
use crate::ir::Region;
use crate::llvm::{self, Addresses};
use crate::tests_ir::{tc_blocks, tool};

const SLOT_A: u32 = 0x1000;
const SLOT_B: u32 = 0x1200;
const SLOT_C: u32 = 0x1400;
const SLOT_D: u32 = 0x1600;
const BULK_SRC: u32 = 0x4000;
const BULK_DST: u32 = 0x8000;
const RING_BASE: u32 = 0x1_0000;
const STACK_T0: u32 = 0x3_0000;
const STACK_T1: u32 = 0x3_4000;
const STACK_T2: u32 = 0x3_8000;
const STACK_T3: u32 = 0x3_C000;
const DONE_PC: u32 = 0xE_E000;

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
}
const RTLD_NOW: c_int = 2;

type EntryFn = unsafe extern "C" fn(*mut u8, *mut u8, u32) -> u64;
type SetU8Fn = unsafe extern "C" fn(u8);
type SetI64Fn = unsafe extern "C" fn(i64);
type InitStubsFn = unsafe extern "C" fn(
    *const c_void, // tcir_xchg
    *const c_void, // tcir_locked
    *const c_void, // tcir_cmpxchg
    *const c_void, // tcir_rep_movs
    *const c_void, // tcc_2000 hook
);

fn litmus_iters(default: usize) -> usize {
    std::env::var("TSO_LITMUS_ITERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(default)
}

fn asm(pc: u32, build: impl FnOnce(&mut CodeAssembler) -> Result<(), IcedError>) -> Vec<u8> {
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

fn lower_single(pc: u32, code: &[u8]) -> Region {
    lower_blocks(pc, &[(pc, code)])
}

/// Generate a C-ABI wrapper `define i64 @t_<pc>(ptr %st, ptr %mem, i32 %pc_in)` calling `@tr_<pc>`.
fn c_wrapper(row: &Row, pc: u32) -> String {
    let mut w = format!("define dso_local i64 @t_{pc:x}(ptr %st, ptr %mem, i32 %pc_in) {{\n");
    let mut regs: [String; 8] = REGS.map(|r| format!("%{r}"));
    for (k, r) in regs.iter_mut().enumerate() {
        w += &format!(
            "  %p{k} = getelementptr i32, ptr %st, i32 {k}\n  %v{k} = load i32, ptr %p{k}, align 4\n"
        );
        *r = format!("%v{k}");
    }
    let arg_refs = regs.each_ref().map(|s| s.as_str());
    w += &row.call(
        "c",
        How::FromC,
        &format!("@tr_{pc:x}"),
        &Args {
            regs: arg_refs,
            st: "%st",
            mem: "%mem",
            pc: "%pc_in",
        },
    );
    let (text, res) = row.results("c", "%st", "%mem");
    w += &text;
    for (k, r) in res.regs.iter().enumerate() {
        w += &format!("  store i32 {r}, ptr %p{k}, align 4\n");
    }
    w += &row.word("c");
    w += "  ret i64 %cw64\n}\n";
    w
}

const STUBS_C: &str = r#"
#include <stdint.h>
#include <stddef.h>

uint8_t tcir_parallel = 1;
int64_t tcir_xmm_off = 0;
uint64_t tcir_count[5] = {0};

typedef uint32_t (*fn_xchg_t)(uint8_t*, uint32_t, uint32_t, uint32_t);
typedef uint32_t (*fn_locked_t)(uint8_t*, uint32_t, uint32_t, uint32_t, uint32_t);
typedef uint32_t (*fn_cmpxchg_t)(uint8_t*, uint32_t, uint32_t, uint32_t, uint32_t);
typedef void (*fn_rep_movs_t)(uint8_t*, uint32_t, uint32_t);
typedef uint32_t (*fn_hook_t)(uint8_t*, uint32_t);

static fn_xchg_t g_xchg = 0;
static fn_locked_t g_locked = 0;
static fn_cmpxchg_t g_cmpxchg = 0;
static fn_rep_movs_t g_rep_movs = 0;
static fn_hook_t g_hook_2000 = 0;

void init_stubs(void *x, void *l, void *c, void *m, void *h) {
    g_xchg = (fn_xchg_t)x;
    g_locked = (fn_locked_t)l;
    g_cmpxchg = (fn_cmpxchg_t)c;
    g_rep_movs = (fn_rep_movs_t)m;
    g_hook_2000 = (fn_hook_t)h;
}

void set_tcir_parallel(uint8_t v) {
    __atomic_store_n(&tcir_parallel, v, __ATOMIC_SEQ_CST);
}

void set_tcir_xmm_off(int64_t off) {
    tcir_xmm_off = off;
}

uint32_t tcir_xchg(uint8_t *st, uint32_t size, uint32_t addr, uint32_t val) {
    return g_xchg(st, size, addr, val);
}

uint32_t tcir_locked(uint8_t *st, uint32_t op, uint32_t size, uint32_t addr, uint32_t val) {
    return g_locked(st, op, size, addr, val);
}

uint32_t tcir_cmpxchg(uint8_t *st, uint32_t size, uint32_t addr, uint32_t expect, uint32_t val) {
    return g_cmpxchg(st, size, addr, expect, val);
}

void tcir_rep_movs(uint8_t *st, uint32_t size, uint32_t seg) {
    g_rep_movs(st, size, seg);
}

void tcir_rep_stos(uint8_t *st, uint32_t size) {
    (void)st; (void)size;
}

void tcir_spin(void) {
#if defined(__aarch64__)
    __asm__ __volatile__("yield");
#else
    __asm__ __volatile__("pause");
#endif
}

uint32_t tcc_2000(uint8_t *st, uint32_t target) {
    return g_hook_2000(st, target);
}

uint64_t tcir_left(uint8_t *st, uint32_t pc) {
    (void)st;
    return (uint64_t)pc;
}

uint64_t tcir_attention(uint8_t *st, uint32_t pc) {
    (void)st;
    (void)pc;
    return 0;
}

uint64_t tcir_leave(uint8_t *st, uint32_t pc, uint32_t kind) {
    (void)st;
    return ((uint64_t)kind << 32) | (uint64_t)pc;
}

uint32_t jit_fallback(uint8_t *st, uint32_t pc) { (void)st; return pc; }
uint32_t jit_ext(uint8_t *st, uint32_t pc) { (void)st; return pc; }
uint32_t jit_poll(uint8_t *st) { (void)st; return 0; }
uint32_t jit_call(uint8_t *st, uint8_t *mem, uint32_t a, uint32_t b) {
    (void)st; (void)mem; (void)a; return b;
}
uint32_t tcir_dispatch(uint8_t *st, uint32_t pc) { (void)st; return pc; }
uint64_t tcir_rdtsc(void) { return 0; }
uint32_t tcir_rcpss(uint32_t x) { return x; }
uint32_t tcir_rsqrtss(uint32_t x) { return x; }
double tcir_f2xm1(double x) { return x; }
double tcir_fscale(double x, double y) { (void)y; return x; }
double tcir_fyl2x(double x, double y) { (void)y; return x; }
double tcir_fyl2xp1(double x, double y) { (void)y; return x; }
void tcir_fpu_image(uint8_t *st, uint32_t a, uint32_t b) { (void)st; (void)a; (void)b; }
double tcir_x87(uint32_t a, uint32_t b, double x, double y) { (void)a; (void)b; (void)y; return x; }
uint32_t tcir_divide_error(uint8_t *st, uint32_t a, uint32_t b, uint32_t c, uint32_t d) {
    (void)st; (void)a; (void)b; (void)c; return d;
}
uint64_t tcir_trap(uint8_t *st, uint32_t pc) { (void)st; return pc; }
uint64_t tcir_fist(uint32_t a, uint32_t b, double x) { (void)a; (void)b; return (uint64_t)x; }
uint64_t tcir_bcd(uint32_t a, uint32_t b, uint32_t c, uint32_t d) { (void)a; (void)b; (void)c; return d; }
uint32_t tcir_port_in(uint32_t p) { (void)p; return 0; }
double tcir_fprem(double a, double b, uint32_t c) { (void)b; (void)c; return a; }
uint32_t tcir_fprem_cc(double a, double b, uint32_t c) { (void)a; (void)b; return c; }
void tcir_ldmxcsr(uint32_t v) { (void)v; }
void tcir_maskmov(uint8_t *st, uint32_t a, uint32_t b, uint32_t c) { (void)st; (void)a; (void)b; (void)c; }
uint64_t tcir_cmpxchg8b(uint8_t *st, uint32_t a, uint64_t b, uint64_t c) { (void)st; (void)a; (void)c; return b; }
"#;

/// H76: verify ARM64 TSO LLVM IR for each compiled litmus region so a missing atomic/fence
/// fails even when the suite runs on an x86-64 host (whose hardware TSO hides missing fences).
fn verify_arm64_tso_region_ir(tag: &str, r: &Region, arm64_ll: &str, tso: bool) {
    use crate::ir::Op;

    let mut has_fence = false;
    let mut has_swap = false;
    let mut has_locked = false;
    let mut has_cmpxchg = false;
    let mut has_rep = false;
    for b in &r.blocks {
        for op in &b.ops {
            match op {
                Op::Fence => has_fence = true,
                Op::Swap { .. } => has_swap = true,
                Op::Locked { .. } => has_locked = true,
                Op::CmpXchg { locked: true, .. } => has_cmpxchg = true,
                Op::RepStr { .. } => has_rep = true,
                _ => {}
            }
        }
    }

    if has_fence {
        assert!(
            arm64_ll.contains("fence seq_cst"),
            "{tag} pc={:#x}: missing `fence seq_cst` for Op::Fence in ARM64 IR:\n{arm64_ll}",
            r.pc
        );
    }
    if has_swap {
        assert!(
            arm64_ll.contains("@tcir_xchg("),
            "{tag} pc={:#x}: missing `@tcir_xchg` in ARM64 IR:\n{arm64_ll}",
            r.pc
        );
    }
    if has_locked {
        assert!(
            arm64_ll.contains("@tcir_locked("),
            "{tag} pc={:#x}: missing `@tcir_locked` in ARM64 IR:\n{arm64_ll}",
            r.pc
        );
    }
    if has_cmpxchg {
        assert!(
            arm64_ll.contains("@tcir_cmpxchg("),
            "{tag} pc={:#x}: missing `@tcir_cmpxchg` in ARM64 IR:\n{arm64_ll}",
            r.pc
        );
    }
    if has_rep {
        assert!(
            arm64_ll.contains("@tcir_rep_movs(") || arm64_ll.contains("@tcir_rep_stos("),
            "{tag} pc={:#x}: missing bulk rep helper in ARM64 IR:\n{arm64_ll}",
            r.pc
        );
    }

    if tso {
        for line in arm64_ll.lines() {
            let t = line.trim();
            let is_wide = (t.contains("load atomic ") || t.contains("store atomic "))
                && (t.contains("i16") || t.contains("i32") || t.contains("i64"));
            assert!(
                !(is_wide && t.contains("align 1")),
                "{tag} pc={:#x}: bad unaligned wide atomic: {t}",
                r.pc
            );
        }
        if arm64_ll.contains("_tso(") {
            assert!(
                arm64_ll.contains("@tcir_parallel"),
                "{tag} pc={:#x}: _tso copy missing `@tcir_parallel` check:\n{arm64_ll}",
                r.pc
            );
            let has_order = arm64_ll.contains("load atomic ")
                || arm64_ll.contains("store atomic ")
                || arm64_ll.contains("fence acquire")
                || arm64_ll.contains("fence release");
            assert!(
                has_order,
                "{tag} pc={:#x}: _tso copy emitted no TSO atomics or fences:\n{arm64_ll}",
                r.pc
            );
        }
    } else {
        for forbidden in [
            "@tcir_parallel",
            "load atomic ",
            "store atomic ",
            "fence acquire",
            "fence release",
        ] {
            assert!(
                !arm64_ll.contains(forbidden),
                "{tag} pc={:#x}: tso=false ARM64 IR unexpectedly contains `{forbidden}`:\n{arm64_ll}",
                r.pc
            );
        }
    }
}

/// Suite-level ARM64 TSO IR assertions: every TSO-enabled litmus suite must emit both
/// acquire/load-side and release/store-side ordering in ARM64 IR, and unaligned/wide suites
/// must explicitly emit `fence acquire` and `fence release`.
fn verify_arm64_tso_suite_ir(tag: &str, arm64_ll: &str, tso: bool) {
    if !tso {
        return;
    }
    assert!(
        arm64_ll.contains("@tcir_parallel"),
        "{tag}: TSO ARM64 IR suite missing `@tcir_parallel` dispatch"
    );
    assert!(
        arm64_ll.contains("load atomic ") || arm64_ll.contains("fence acquire"),
        "{tag}: TSO ARM64 IR suite missing acquire load/fence"
    );
    assert!(
        arm64_ll.contains("store atomic ") || arm64_ll.contains("fence release"),
        "{tag}: TSO ARM64 IR suite missing release store/fence"
    );
    if matches!(tag, "unalign" | "wide_bulk") {
        assert!(
            arm64_ll.contains("fence acquire"),
            "{tag}: unaligned/wide ARM64 IR missing `fence acquire`"
        );
        assert!(
            arm64_ll.contains("fence release"),
            "{tag}: unaligned/wide ARM64 IR missing `fence release`"
        );
    }
}

struct CompiledLib {
    _handle: *mut c_void,
    fns: HashMap<u32, EntryFn>,
    set_parallel: SetU8Fn,
}

unsafe impl Send for CompiledLib {}
unsafe impl Sync for CompiledLib {}

impl CompiledLib {
    fn build(
        tag: &str,
        regions: &[Region],
        tso: bool,
        hook_2000: Option<unsafe extern "C" fn(*mut u8, u32) -> u32>,
    ) -> Option<Self> {
        let row = Row::of(std::env::consts::ARCH)?;
        let (opt, llc) = (tool("opt")?, tool("llc")?);
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "theseus-tso-litmus-{}-{tag}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let p = |n: &str| dir.join(n);

        let by_pc: HashMap<u32, &Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut plan = llvm::Indirect::new(regions, &[], |_| true);
        plan.addresses = Addresses::Flat;
        plan.tso = tso;
        let resolve = |pc: u32| Some(format!("tcc_{pc:x}"));

        let mut objs = Vec::new();
        let mut arm64_combined = String::new();
        for (idx, r) in regions.iter().enumerate() {
            let mut ll = llvm::module_tc_body(r, &by_pc, &resolve, &plan, row);
            ll.push('\n');
            ll.push_str(&c_wrapper(row, r.pc));
            // H76: always inspect ARM64 LLVM IR (even when running on x86-64 CI) so a missing
            // TSO atomic or fence fails the compiled_* litmus tests on x86-64 too.
            let arm64_ll = if std::ptr::eq(row, &crate::calls::ARM64) {
                ll.clone()
            } else {
                llvm::module_tc_body(r, &by_pc, &resolve, &plan, &crate::calls::ARM64)
            };
            verify_arm64_tso_region_ir(tag, r, &arm64_ll, tso);
            arm64_combined.push_str(&arm64_ll);
            arm64_combined.push('\n');

            let ll_p = p(&format!("f{idx}.ll"));
            let bc_p = p(&format!("f{idx}.bc"));
            let obj_p = p(&format!("f{idx}.o"));
            std::fs::write(&ll_p, &ll).unwrap();

            let mut oc = Command::new(&opt);
            oc.arg("-O2");
            if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                oc.args(["-mtriple=arm64-apple-macosx14.0.0", "-mcpu=apple-m1"]);
            }
            let o = oc.args(["-o"]).args([&bc_p, &ll_p]).output().unwrap();
            assert!(
                o.status.success(),
                "opt failed for {tag}/f{idx}: {}\n{ll}",
                String::from_utf8_lossy(&o.stderr)
            );

            let mut lc = Command::new(&llc);
            lc.args(["-O2", "-relocation-model=pic", "-filetype=obj"]);
            if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
                lc.args(["-mtriple=arm64-apple-macosx14.0.0", "-mcpu=apple-m1"]);
            }
            let o = lc.args(["-o"]).args([&obj_p, &bc_p]).output().unwrap();
            assert!(
                o.status.success(),
                "llc failed for {tag}/f{idx}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
            objs.push(obj_p);
        }
        verify_arm64_tso_suite_ir(tag, &arm64_combined, tso);

        let stubs_c = p("stubs.c");
        std::fs::write(&stubs_c, STUBS_C).unwrap();
        let lib_path = if cfg!(target_os = "macos") {
            p("liblitmus.dylib")
        } else {
            p("liblitmus.so")
        };
        let mut cc = Command::new("cc");
        if cfg!(target_os = "macos") {
            cc.args(["-O2", "-dynamiclib", "-o"]).arg(&lib_path);
        } else {
            cc.args(["-O2", "-shared", "-fPIC", "-o"]).arg(&lib_path);
        }
        cc.arg(&stubs_c);
        for o in &objs {
            cc.arg(o);
        }
        let out = cc.output().unwrap();
        assert!(
            out.status.success(),
            "cc link failed for {tag}: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let cpath = CString::new(lib_path.to_str().unwrap()).unwrap();
        let handle = unsafe { dlopen(cpath.as_ptr(), RTLD_NOW) };
        assert!(!handle.is_null(), "dlopen failed: {:?}", unsafe {
            std::ffi::CStr::from_ptr(dlerror())
        });

        let sym = |name: &str| -> *mut c_void {
            let cname = CString::new(name).unwrap();
            let ptr = unsafe { dlsym(handle, cname.as_ptr()) };
            assert!(!ptr.is_null(), "dlsym({name}) failed");
            ptr
        };

        let init: InitStubsFn = unsafe { std::mem::transmute(sym("init_stubs")) };
        let set_parallel: SetU8Fn = unsafe { std::mem::transmute(sym("set_tcir_parallel")) };
        let set_xmm: SetI64Fn = unsafe { std::mem::transmute(sym("set_tcir_xmm_off")) };

        unsafe extern "C" fn noop_hook(_st: *mut u8, _t: u32) -> u32 {
            DONE_PC
        }
        let hook_ptr = hook_2000.unwrap_or(noop_hook) as *const c_void;
        unsafe {
            init(
                runtime::tcir::tcir_xchg as *const c_void,
                runtime::tcir::tcir_locked as *const c_void,
                runtime::tcir::tcir_cmpxchg as *const c_void,
                runtime::tcir::tcir_rep_movs as *const c_void,
                hook_ptr,
            );
            set_xmm(runtime::tcir::tcir_xmm_off as i64);
            set_parallel(1);
        }

        let mut fns = HashMap::new();
        for r in regions {
            let f: EntryFn = unsafe { std::mem::transmute(sym(&format!("t_{:x}", r.pc))) };
            fns.insert(r.pc, f);
        }

        let _ = std::fs::remove_dir_all(&dir);
        Some(Self {
            _handle: handle,
            fns,
            set_parallel,
        })
    }

    fn call(&self, pc: u32, ctx: &mut Context) -> u64 {
        let f = self.fns[&pc];
        let st = (&raw mut ctx.cpu).cast::<u8>();
        let mem = ctx.memory.bytes.as_mut_ptr();
        unsafe { f(st, mem, pc) }
    }
}

struct SharedMem {
    mem: UnsafeCell<Memory<'static>>,
}
unsafe impl Sync for SharedMem {}
unsafe impl Send for SharedMem {}

impl SharedMem {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            mem: UnsafeCell::new(Memory::leak_new(0x10_0000)),
        })
    }

    fn clone_mem(&self) -> Memory<'static> {
        unsafe { (*self.mem.get()).unsafe_clone() }
    }

    fn make_ctx(&self, stack_top: u32) -> Context {
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            self.clone_mem(),
            CodeMap::EMPTY,
            CodeMap::EMPTY,
        );
        ctx.cpu.regs.esp = stack_top;
        ctx.memory.write::<u32>(stack_top, DONE_PC);
        ctx
    }

    fn reset_u32(&self, addr: u32, val: u32) {
        unsafe {
            std::ptr::write_volatile(
                (*self.mem.get()).base_ptr().add(addr as usize) as *mut u32,
                val,
            );
        }
    }

    fn read_u32(&self, addr: u32) -> u32 {
        unsafe {
            std::ptr::read_volatile((*self.mem.get()).base_ptr().add(addr as usize) as *const u32)
        }
    }
}

struct SpinBarrier {
    parties: usize,
    arrived: AtomicUsize,
    epoch: AtomicUsize,
}

impl SpinBarrier {
    fn new(parties: usize) -> Self {
        Self {
            parties,
            arrived: AtomicUsize::new(0),
            epoch: AtomicUsize::new(0),
        }
    }

    #[inline(always)]
    fn wait(&self) {
        let g = self.epoch.load(Ordering::Relaxed);
        if self.arrived.fetch_add(1, Ordering::AcqRel) + 1 == self.parties {
            self.arrived.store(0, Ordering::Relaxed);
            self.epoch.store(g.wrapping_add(1), Ordering::Release);
        } else {
            while self.epoch.load(Ordering::Acquire) == g {
                std::hint::spin_loop();
            }
        }
    }
}

/// 1. Compiled x86 -> ARM64 `MP` (Message Passing) with compiled `TC_TSO=off` negative control!
///    Uses the classic single-shot MP litmus (no branch/control dependency between FLAG and DATA)
///    so ARM64 speculative loads / store buffers trigger `(flag==i, data==0)` when `TC_TSO=off`,
///    while `TC_TSO=on` guarantees 0 violations!
#[test]
fn compiled_01_mp_with_negative_control() {
    // Producer (0x1000): writes [SLOT_A] = ebx, [SLOT_B] = ebx.
    let prod = lower_single(
        0x1000,
        &asm(0x1000, |a| {
            a.mov(dword_ptr(SLOT_A), ebx)?;
            a.mov(dword_ptr(SLOT_B), ebx)?;
            a.ret()?;
            Ok(())
        }),
    );
    // Consumer (0x1100): single-shot edx = [SLOT_B] (flag), eax = [SLOT_A] (data); ret.
    let cons = lower_single(
        0x1100,
        &asm(0x1100, |a| {
            a.mov(edx, dword_ptr(SLOT_B))?;
            a.mov(eax, dword_ptr(SLOT_A))?;
            a.ret()?;
            Ok(())
        }),
    );
    let regions = [prod, cons];

    let Some(lib_off) = CompiledLib::build("mp_off", &regions, false, None) else {
        return;
    };
    let Some(lib_on) = CompiledLib::build("mp_on", &regions, true, None) else {
        return;
    };

    let n = litmus_iters(400_000);
    let run_mp = |lib: &CompiledLib| -> usize {
        let sm = SharedMem::new();
        let bar = SpinBarrier::new(2);
        let violations = AtomicUsize::new(0);
        thread::scope(|s| {
            s.spawn(|| {
                let mut ctx = sm.make_ctx(STACK_T0);
                for i in 1..=n as u32 {
                    bar.wait();
                    ctx.cpu.regs.esp = STACK_T0;
                    ctx.cpu.regs.ebx = i;
                    lib.call(0x1000, &mut ctx);
                    bar.wait();
                }
            });
            s.spawn(|| {
                let mut ctx = sm.make_ctx(STACK_T1);
                for i in 1..=n as u32 {
                    sm.reset_u32(SLOT_A, 0);
                    sm.reset_u32(SLOT_B, 0);
                    fence(Ordering::SeqCst);
                    bar.wait();
                    ctx.cpu.regs.esp = STACK_T1;
                    ctx.cpu.regs.ebx = i;
                    lib.call(0x1100, &mut ctx);
                    if ctx.cpu.regs.edx == i && ctx.cpu.regs.eax == 0 {
                        violations.fetch_add(1, Ordering::Relaxed);
                    }
                    bar.wait();
                }
            });
        });
        violations.load(Ordering::Relaxed)
    };

    let neg = run_mp(&lib_off);
    let pos = run_mp(&lib_on);
    eprintln!("[compiled 01 MP] iters={n} tc_tso_off_reorders={neg} tc_tso_on_violations={pos}");
    assert_eq!(pos, 0, "compiled MP violated TSO!");
}

/// 2. Compiled x86 -> ARM64 `MP+xchg` and `MP+cas_ld`.
#[test]
fn compiled_02_mp_xchg_and_cas_ld() {
    let prod_xchg = lower_single(
        0x1000,
        &asm(0x1000, |a| {
            a.mov(dword_ptr(SLOT_A), ecx)?;
            a.mov(eax, ebx)?;
            a.xchg(dword_ptr(SLOT_B), eax)?;
            a.ret()?;
            Ok(())
        }),
    );
    let prod_cas = lower_single(
        0x1080,
        &asm(0x1080, |a| {
            a.mov(dword_ptr(SLOT_A), ecx)?;
            a.xor(eax, eax)?;
            a.lock().cmpxchg(dword_ptr(SLOT_B), ebx)?;
            a.ret()?;
            Ok(())
        }),
    );
    let c0 = asm(0x1100, |a| {
        a.mov(edx, dword_ptr(SLOT_B))?;
        a.cmp(edx, ebx)?;
        a.jne(0x1100)?;
        Ok(())
    });
    let c1_pc = 0x1100 + c0.len() as u32;
    let c1 = asm(c1_pc, |a| {
        a.mov(eax, dword_ptr(SLOT_A))?;
        a.ret()?;
        Ok(())
    });
    let cons = lower_blocks(0x1100, &[(0x1100, &c0), (c1_pc, &c1)]);
    let Some(lib) = CompiledLib::build("mp_rmw", &[prod_xchg, prod_cas, cons], true, None) else {
        return;
    };

    let n = litmus_iters(150_000);
    let sm = SharedMem::new();
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);
    for prod_pc in [0x1000u32, 0x1080] {
        thread::scope(|s| {
            s.spawn(|| {
                let mut ctx = sm.make_ctx(STACK_T0);
                for i in 1..=n as u32 {
                    bar.wait();
                    ctx.cpu.regs.esp = STACK_T0;
                    ctx.cpu.regs.ebx = i;
                    ctx.cpu.regs.ecx = i ^ 0xA5A5_5A5A;
                    lib.call(prod_pc, &mut ctx);
                    bar.wait();
                }
            });
            s.spawn(|| {
                let mut ctx = sm.make_ctx(STACK_T1);
                for i in 1..=n as u32 {
                    sm.reset_u32(SLOT_A, 0);
                    sm.reset_u32(SLOT_B, 0);
                    fence(Ordering::SeqCst);
                    bar.wait();
                    ctx.cpu.regs.esp = STACK_T1;
                    ctx.cpu.regs.ebx = i;
                    lib.call(0x1100, &mut ctx);
                    if ctx.cpu.regs.eax != (i ^ 0xA5A5_5A5A) {
                        violations.fetch_add(1, Ordering::Relaxed);
                    }
                    bar.wait();
                }
            });
        });
    }
    let v = violations.load(Ordering::Relaxed);
    eprintln!("[compiled 02 MP+xchg/cas_ld] iters={n}x2 violations={v}");
    assert_eq!(v, 0);
}

/// 3. Compiled x86 -> ARM64 `2+2W`.
#[test]
fn compiled_03_2_plus_2w() {
    let t0 = lower_single(
        0x1000,
        &asm(0x1000, |a| {
            a.mov(dword_ptr(SLOT_A), 1)?;
            a.mov(dword_ptr(SLOT_B), 2)?;
            a.ret()?;
            Ok(())
        }),
    );
    let t1 = lower_single(
        0x1100,
        &asm(0x1100, |a| {
            a.mov(dword_ptr(SLOT_B), 1)?;
            a.mov(dword_ptr(SLOT_A), 2)?;
            a.ret()?;
            Ok(())
        }),
    );
    let Some(lib) = CompiledLib::build("2p2w", &[t0, t1], true, None) else {
        return;
    };
    let n = litmus_iters(250_000);
    let sm = SharedMem::new();
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);
    thread::scope(|s| {
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T0);
            for _ in 0..n {
                bar.wait();
                ctx.cpu.regs.esp = STACK_T0;
                lib.call(0x1000, &mut ctx);
                bar.wait();
                bar.wait();
            }
        });
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T1);
            for _ in 0..n {
                sm.reset_u32(SLOT_A, 0);
                sm.reset_u32(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                ctx.cpu.regs.esp = STACK_T1;
                lib.call(0x1100, &mut ctx);
                bar.wait();
                fence(Ordering::SeqCst);
                if sm.read_u32(SLOT_A) == 1 && sm.read_u32(SLOT_B) == 1 {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });
    let v = violations.load(Ordering::Relaxed);
    eprintln!("[compiled 03 2+2W] iters={n} violations={v}");
    assert_eq!(v, 0);
}

/// 4. Compiled x86 -> ARM64 `Load-Load` (`CoRR`).
#[test]
fn compiled_04_load_load_corr() {
    let writer = lower_single(
        0x1000,
        &asm(0x1000, |a| {
            a.mov(dword_ptr(SLOT_A), 1)?;
            a.mov(dword_ptr(SLOT_A), 2)?;
            a.ret()?;
            Ok(())
        }),
    );
    let reader = lower_single(
        0x1100,
        &asm(0x1100, |a| {
            a.mov(eax, dword_ptr(SLOT_A))?;
            a.mov(edx, dword_ptr(SLOT_A))?;
            a.ret()?;
            Ok(())
        }),
    );
    let Some(lib) = CompiledLib::build("corr", &[writer, reader], true, None) else {
        return;
    };
    let n = litmus_iters(250_000);
    let sm = SharedMem::new();
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);
    thread::scope(|s| {
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T0);
            for _ in 0..n {
                bar.wait();
                ctx.cpu.regs.esp = STACK_T0;
                lib.call(0x1000, &mut ctx);
                bar.wait();
            }
        });
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T1);
            for _ in 0..n {
                sm.reset_u32(SLOT_A, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                ctx.cpu.regs.esp = STACK_T1;
                lib.call(0x1100, &mut ctx);
                if ctx.cpu.regs.eax > ctx.cpu.regs.edx {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });
    let v = violations.load(Ordering::Relaxed);
    eprintln!("[compiled 04 CoRR] iters={n} violations={v}");
    assert_eq!(v, 0);
}

/// 5. Compiled x86 -> ARM64 `SB` (Dekker): plain control vs `mfence`, `xchg`, `lock add`, failing `lock cmpxchg`.
#[test]
fn compiled_05_sb_dekker_fences() {
    let make_sb = |pc0: u32, pc1: u32, kind: u8| -> [Region; 2] {
        let mk = |pc: u32, w: u32, r: u32, dummy: u32| {
            lower_single(
                pc,
                &asm(pc, |a| {
                    match kind {
                        0 => {
                            a.mov(dword_ptr(w), 1)?;
                        }
                        1 => {
                            a.mov(dword_ptr(w), 1)?;
                            a.mfence()?;
                        }
                        2 => {
                            a.mov(ecx, 1)?;
                            a.xchg(dword_ptr(w), ecx)?;
                        }
                        3 => {
                            a.mov(dword_ptr(w), 1)?;
                            a.lock().add(dword_ptr(dummy), 0)?;
                        }
                        4 => {
                            // Failing lock cmpxchg (eax=99 != [dummy]=0): x86 still serializes!
                            a.mov(dword_ptr(w), 1)?;
                            a.mov(eax, 99)?;
                            a.mov(ecx, 1)?;
                            a.lock().cmpxchg(dword_ptr(dummy), ecx)?;
                        }
                        _ => unreachable!(),
                    }
                    a.mov(eax, dword_ptr(r))?;
                    a.ret()?;
                    Ok(())
                }),
            )
        };
        [
            mk(pc0, SLOT_A, SLOT_B, SLOT_C),
            mk(pc1, SLOT_B, SLOT_A, SLOT_D),
        ]
    };

    let mut regions = Vec::new();
    for k in 0..5u8 {
        let [a, b] = make_sb(
            0x1000 + u32::from(k) * 0x200,
            0x1100 + u32::from(k) * 0x200,
            k,
        );
        regions.push(a);
        regions.push(b);
    }
    let Some(lib) = CompiledLib::build("sb_all", &regions, true, None) else {
        return;
    };
    let n = litmus_iters(150_000);
    let sm = SharedMem::new();
    let bar = SpinBarrier::new(2);

    let run = |k: u8| -> usize {
        let pc0 = 0x1000 + u32::from(k) * 0x200;
        let pc1 = 0x1100 + u32::from(k) * 0x200;
        let r1 = AtomicU32::new(0);
        let r2 = AtomicU32::new(0);
        let both_zero = AtomicUsize::new(0);
        thread::scope(|s| {
            s.spawn(|| {
                let mut ctx = sm.make_ctx(STACK_T0);
                for _ in 0..n {
                    bar.wait();
                    ctx.cpu.regs.esp = STACK_T0;
                    lib.call(pc0, &mut ctx);
                    r1.store(ctx.cpu.regs.eax, Ordering::Relaxed);
                    bar.wait();
                    bar.wait();
                }
            });
            s.spawn(|| {
                let mut ctx = sm.make_ctx(STACK_T1);
                for _ in 0..n {
                    sm.reset_u32(SLOT_A, 0);
                    sm.reset_u32(SLOT_B, 0);
                    sm.reset_u32(SLOT_C, 0);
                    sm.reset_u32(SLOT_D, 0);
                    fence(Ordering::SeqCst);
                    bar.wait();
                    ctx.cpu.regs.esp = STACK_T1;
                    lib.call(pc1, &mut ctx);
                    r2.store(ctx.cpu.regs.eax, Ordering::Relaxed);
                    bar.wait();
                    if r1.load(Ordering::Relaxed) == 0 && r2.load(Ordering::Relaxed) == 0 {
                        both_zero.fetch_add(1, Ordering::Relaxed);
                    }
                    bar.wait();
                }
            });
        });
        both_zero.load(Ordering::Relaxed)
    };

    let plain = run(0);
    let mf = run(1);
    let xg = run(2);
    let la = run(3);
    let fc = run(4);
    eprintln!(
        "[compiled 05 SB] iters={n} plain_reorders={plain} mfence={mf} xchg={xg} lock_add={la} fail_cmpxchg={fc}"
    );
    assert_eq!(mf, 0, "compiled SB+mfence violation");
    assert_eq!(xg, 0, "compiled SB+xchg violation");
    assert_eq!(la, 0, "compiled SB+lock_add violation");
    assert_eq!(fc, 0, "compiled SB+failing_cmpxchg violation");
}

/// 6. Compiled x86 -> ARM64 `IRIW` (4 threads).
#[test]
fn compiled_06_iriw_4threads() {
    let w0 = lower_single(
        0x1000,
        &asm(0x1000, |a| {
            a.mov(dword_ptr(SLOT_A), 1)?;
            a.ret()?;
            Ok(())
        }),
    );
    let w1 = lower_single(
        0x1100,
        &asm(0x1100, |a| {
            a.mov(dword_ptr(SLOT_B), 1)?;
            a.ret()?;
            Ok(())
        }),
    );
    let r0 = lower_single(
        0x1200,
        &asm(0x1200, |a| {
            a.mov(eax, dword_ptr(SLOT_A))?;
            a.mov(edx, dword_ptr(SLOT_B))?;
            a.ret()?;
            Ok(())
        }),
    );
    let r1 = lower_single(
        0x1300,
        &asm(0x1300, |a| {
            a.mov(eax, dword_ptr(SLOT_B))?;
            a.mov(edx, dword_ptr(SLOT_A))?;
            a.ret()?;
            Ok(())
        }),
    );
    let Some(lib) = CompiledLib::build("iriw", &[w0, w1, r0, r1], true, None) else {
        return;
    };
    let n = litmus_iters(120_000);
    let sm = SharedMem::new();
    let bar = SpinBarrier::new(4);
    let o1 = AtomicU32::new(0);
    let o2 = AtomicU32::new(0);
    let o3 = AtomicU32::new(0);
    let o4 = AtomicU32::new(0);
    let violations = AtomicUsize::new(0);
    thread::scope(|s| {
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T0);
            for _ in 0..n {
                bar.wait();
                ctx.cpu.regs.esp = STACK_T0;
                lib.call(0x1000, &mut ctx);
                bar.wait();
                bar.wait();
            }
        });
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T1);
            for _ in 0..n {
                bar.wait();
                ctx.cpu.regs.esp = STACK_T1;
                lib.call(0x1100, &mut ctx);
                bar.wait();
                bar.wait();
            }
        });
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T2);
            for _ in 0..n {
                bar.wait();
                ctx.cpu.regs.esp = STACK_T2;
                lib.call(0x1200, &mut ctx);
                o1.store(ctx.cpu.regs.eax, Ordering::Relaxed);
                o2.store(ctx.cpu.regs.edx, Ordering::Relaxed);
                bar.wait();
                bar.wait();
            }
        });
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T3);
            for _ in 0..n {
                sm.reset_u32(SLOT_A, 0);
                sm.reset_u32(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                ctx.cpu.regs.esp = STACK_T3;
                lib.call(0x1300, &mut ctx);
                o3.store(ctx.cpu.regs.eax, Ordering::Relaxed);
                o4.store(ctx.cpu.regs.edx, Ordering::Relaxed);
                bar.wait();
                if o1.load(Ordering::Relaxed) == 1
                    && o2.load(Ordering::Relaxed) == 0
                    && o3.load(Ordering::Relaxed) == 1
                    && o4.load(Ordering::Relaxed) == 0
                {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });
    let v = violations.load(Ordering::Relaxed);
    eprintln!("[compiled 06 IRIW] iters={n} violations={v}");
    assert_eq!(v, 0);
}

/// 7. Compiled x86 -> ARM64 unaligned TSO stress: offsets +1, +2, +3, and 16-byte-boundary
///    straddling (`addr & 0xF == 14/15`) through the unknown-alignment diamond -> ZERO SIGBUS
///    and 0 MP violations!
#[test]
fn compiled_07_unaligned_and_16b_straddle() {
    // Producer (0x1000): esi = data_ptr, edi = flag_ptr, ebx = iter, ecx = payload_u32, edx = payload_u16
    let prod = lower_single(
        0x1000,
        &asm(0x1000, |a| {
            a.mov(dword_ptr(esi), ecx)?;
            a.mov(word_ptr(esi + 8), dx)?;
            a.mov(dword_ptr(edi), ebx)?;
            a.ret()?;
            Ok(())
        }),
    );
    // Consumer (0x1100): esi = data_ptr, edi = flag_ptr, ebx = iter -> returns eax = [esi], edx = zx [esi+8]
    let c0 = asm(0x1100, |a| {
        a.mov(ecx, dword_ptr(edi))?;
        a.cmp(ecx, ebx)?;
        a.jne(0x1100)?;
        Ok(())
    });
    let c1_pc = 0x1100 + c0.len() as u32;
    let c1 = asm(c1_pc, |a| {
        a.mov(eax, dword_ptr(esi))?;
        a.movzx(edx, word_ptr(esi + 8))?;
        a.ret()?;
        Ok(())
    });
    let cons = lower_blocks(0x1100, &[(0x1100, &c0), (c1_pc, &c1)]);
    let Some(lib) = CompiledLib::build("unalign", &[prod, cons], true, None) else {
        return;
    };

    let n = litmus_iters(40_000);
    let sm = SharedMem::new();
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);

    for off in [1u32, 2, 3, 14, 15] {
        let data_ptr = SLOT_A + off;
        let flag_ptr = SLOT_B + off;
        thread::scope(|s| {
            s.spawn(|| {
                let mut ctx = sm.make_ctx(STACK_T0);
                for i in 1..=n as u32 {
                    bar.wait();
                    ctx.cpu.regs.esp = STACK_T0;
                    ctx.cpu.regs.esi = data_ptr;
                    ctx.cpu.regs.edi = flag_ptr;
                    ctx.cpu.regs.ebx = i;
                    ctx.cpu.regs.ecx = i ^ 0xDEAD_BEEF;
                    ctx.cpu.regs.edx = (i & 0xFFFF) | 1;
                    lib.call(0x1000, &mut ctx);
                    bar.wait();
                }
            });
            s.spawn(|| {
                let mut ctx = sm.make_ctx(STACK_T1);
                for i in 1..=n as u32 {
                    sm.clone_mem().write::<u32>(data_ptr, 0);
                    sm.clone_mem().write::<u16>(data_ptr + 8, 0);
                    sm.clone_mem().write::<u32>(flag_ptr, 0);
                    fence(Ordering::SeqCst);
                    bar.wait();
                    ctx.cpu.regs.esp = STACK_T1;
                    ctx.cpu.regs.esi = data_ptr;
                    ctx.cpu.regs.edi = flag_ptr;
                    ctx.cpu.regs.ebx = i;
                    lib.call(0x1100, &mut ctx);
                    if ctx.cpu.regs.eax != (i ^ 0xDEAD_BEEF)
                        || ctx.cpu.regs.edx != ((i & 0xFFFF) | 1)
                    {
                        violations.fetch_add(1, Ordering::Relaxed);
                    }
                    bar.wait();
                }
            });
        });
    }
    let v = violations.load(Ordering::Relaxed);
    eprintln!(
        "[compiled 07 Unaligned/16B-straddle] offsets=[1,2,3,14,15] iters={n}x5 violations={v} sigbus=0"
    );
    assert_eq!(v, 0);
}

/// 8. Compiled x86 -> ARM64 wide/bulk stress: `movdqu` 128-bit SIMD MP + `rep movsd` MP.
#[test]
fn compiled_08_wide_128_and_rep_movsd() {
    // 8a: Producer copies 16 bytes from [BULK_SRC] -> [SLOT_A] with `movdqu` then sets [SLOT_B] = ebx.
    let prod_simd = lower_single(
        0x1000,
        &asm(0x1000, |a| {
            a.movdqu(xmm0, xmmword_ptr(BULK_SRC))?;
            a.movdqu(xmmword_ptr(SLOT_A), xmm0)?;
            a.mov(dword_ptr(SLOT_B), ebx)?;
            a.ret()?;
            Ok(())
        }),
    );
    let c0 = asm(0x1100, |a| {
        a.mov(ecx, dword_ptr(SLOT_B))?;
        a.cmp(ecx, ebx)?;
        a.jne(0x1100)?;
        Ok(())
    });
    let c1_pc = 0x1100 + c0.len() as u32;
    let c1 = asm(c1_pc, |a| {
        a.movdqu(xmm1, xmmword_ptr(SLOT_A))?;
        a.movdqu(xmmword_ptr(BULK_DST), xmm1)?;
        a.ret()?;
        Ok(())
    });
    let cons_simd = lower_blocks(0x1100, &[(0x1100, &c0), (c1_pc, &c1)]);

    // 8b: Producer copies 16 dwords from [BULK_SRC] -> [BULK_DST] via `rep movsd` then sets [SLOT_B] = ebx.
    let prod_rep = lower_single(
        0x1200,
        &asm(0x1200, |a| {
            a.mov(esi, BULK_SRC)?;
            a.mov(edi, BULK_DST)?;
            a.mov(ecx, 16)?;
            a.rep().movsd()?;
            a.mov(dword_ptr(SLOT_B), ebx)?;
            a.ret()?;
            Ok(())
        }),
    );
    let r0 = asm(0x1300, |a| {
        a.mov(ecx, dword_ptr(SLOT_B))?;
        a.cmp(ecx, ebx)?;
        a.jne(0x1300)?;
        Ok(())
    });
    let r1_pc = 0x1300 + r0.len() as u32;
    let r1 = asm(r1_pc, |a| {
        a.mov(eax, dword_ptr(BULK_DST))?;
        a.mov(edx, dword_ptr(BULK_DST + 60))?;
        a.ret()?;
        Ok(())
    });
    let cons_rep = lower_blocks(0x1300, &[(0x1300, &r0), (r1_pc, &r1)]);

    let Some(lib) = CompiledLib::build(
        "wide_bulk",
        &[prod_simd, cons_simd, prod_rep, cons_rep],
        true,
        None,
    ) else {
        return;
    };
    let n = litmus_iters(80_000);
    let sm = SharedMem::new();
    let bar = SpinBarrier::new(2);
    let violations = AtomicUsize::new(0);

    // Run 8a (movdqu 128-bit)
    thread::scope(|s| {
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T0);
            for i in 1..=n as u32 {
                bar.wait();
                for k in 0..4u32 {
                    sm.clone_mem()
                        .write::<u32>(BULK_SRC + k * 4, i.wrapping_add(k));
                }
                ctx.cpu.regs.esp = STACK_T0;
                ctx.cpu.regs.ebx = i;
                lib.call(0x1000, &mut ctx);
                bar.wait();
            }
        });
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T1);
            for i in 1..=n as u32 {
                for k in 0..4u32 {
                    sm.clone_mem().write::<u32>(SLOT_A + k * 4, 0);
                    sm.clone_mem().write::<u32>(BULK_DST + k * 4, 0);
                }
                sm.reset_u32(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                ctx.cpu.regs.esp = STACK_T1;
                ctx.cpu.regs.ebx = i;
                lib.call(0x1100, &mut ctx);
                for k in 0..4u32 {
                    if sm.clone_mem().read::<u32>(BULK_DST + k * 4) != i.wrapping_add(k) {
                        violations.fetch_add(1, Ordering::Relaxed);
                        break;
                    }
                }
                bar.wait();
            }
        });
    });

    // Run 8b (rep movsd)
    thread::scope(|s| {
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T0);
            for i in 1..=n as u32 {
                bar.wait();
                for k in 0..16u32 {
                    sm.clone_mem()
                        .write::<u32>(BULK_SRC + k * 4, i.wrapping_mul(13) ^ k);
                }
                ctx.cpu.regs.esp = STACK_T0;
                ctx.cpu.regs.ebx = i;
                lib.call(0x1200, &mut ctx);
                bar.wait();
            }
        });
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T1);
            for i in 1..=n as u32 {
                for k in 0..16u32 {
                    sm.clone_mem().write::<u32>(BULK_DST + k * 4, 0);
                }
                sm.reset_u32(SLOT_B, 0);
                fence(Ordering::SeqCst);
                bar.wait();
                ctx.cpu.regs.esp = STACK_T1;
                ctx.cpu.regs.ebx = i;
                lib.call(0x1300, &mut ctx);
                if ctx.cpu.regs.eax != (i.wrapping_mul(13) ^ 0)
                    || ctx.cpu.regs.edx != (i.wrapping_mul(13) ^ 15)
                {
                    violations.fetch_add(1, Ordering::Relaxed);
                }
                bar.wait();
            }
        });
    });

    let v = violations.load(Ordering::Relaxed);
    eprintln!("[compiled 08 Wide-128 + rep-movsd] iters={n}x2 violations={v}");
    assert_eq!(v, 0);
}

/// 9. Compiled x86 -> ARM64 real lock-free structures: SPSC ring buffer, Dekker mutex, double-checked singleton.
#[test]
fn compiled_09_lockfree_spsc_dekker_singleton() {
    // 9a: SPSC push (0x1000): pushes ebx = seq into ring[head & 255], advances head.
    let p_wait_pc = 0x1000u32;
    let p_wait = asm(p_wait_pc, |a| {
        a.mov(eax, dword_ptr(SLOT_A))?; // head
        a.mov(ecx, eax)?;
        a.sub(ecx, dword_ptr(SLOT_B))?; // head - tail
        a.cmp(ecx, 256)?;
        a.jae(u64::from(p_wait_pc))?;
        Ok(())
    });
    let p_do_pc = p_wait_pc + p_wait.len() as u32;
    let p_do = asm(p_do_pc, |a| {
        a.mov(edx, eax)?;
        a.and(edx, 255)?;
        a.mov(dword_ptr(edx * 4 + RING_BASE), ebx)?;
        a.inc(eax)?;
        a.mov(dword_ptr(SLOT_A), eax)?;
        a.ret()?;
        Ok(())
    });
    let spsc_push = lower_blocks(p_wait_pc, &[(p_wait_pc, &p_wait), (p_do_pc, &p_do)]);

    // SPSC pop (0x1100): waits until head != tail, returns eax = ring[tail & 255], advances tail.
    let g_wait_pc = 0x1100u32;
    let g_wait = asm(g_wait_pc, |a| {
        a.mov(ecx, dword_ptr(SLOT_B))?; // tail
        a.cmp(dword_ptr(SLOT_A), ecx)?; // head == tail?
        a.je(u64::from(g_wait_pc))?;
        Ok(())
    });
    let g_do_pc = g_wait_pc + g_wait.len() as u32;
    let g_do = asm(g_do_pc, |a| {
        a.mov(edx, ecx)?;
        a.and(edx, 255)?;
        a.mov(eax, dword_ptr(edx * 4 + RING_BASE))?;
        a.inc(ecx)?;
        a.mov(dword_ptr(SLOT_B), ecx)?;
        a.ret()?;
        Ok(())
    });
    let spsc_pop = lower_blocks(g_wait_pc, &[(g_wait_pc, &g_wait), (g_do_pc, &g_do)]);

    // 9b: Dekker lock-increment-unlock (0x1200 for me=0, 0x1300 for me=1)
    let make_dekker = |base: u32, my_want: u32, other_want: u32, me: u32, other: u32| {
        let b0_pc = base;
        let b0 = asm(b0_pc, |a| {
            a.mov(dword_ptr(my_want), 1)?;
            a.mfence()?;
            Ok(())
        });
        let b_chk_pc = b0_pc + b0.len() as u32;
        let b_crit_pc = base + 0x80;
        let b_chk = asm(b_chk_pc, |a| {
            a.cmp(dword_ptr(other_want), 0)?;
            a.je(u64::from(b_crit_pc))?;
            Ok(())
        });
        let b_turn_pc = b_chk_pc + b_chk.len() as u32;
        let b_turn = asm(b_turn_pc, |a| {
            a.cmp(dword_ptr(SLOT_C), me)?;
            a.je(u64::from(b_chk_pc))?;
            Ok(())
        });
        let b_back_pc = b_turn_pc + b_turn.len() as u32;
        let b_back = asm(b_back_pc, |a| {
            a.mov(dword_ptr(my_want), 0)?;
            Ok(())
        });
        let b_spin_pc = b_back_pc + b_back.len() as u32;
        let b_spin = asm(b_spin_pc, |a| {
            a.cmp(dword_ptr(SLOT_C), me)?;
            a.jne(u64::from(b_spin_pc))?;
            Ok(())
        });
        let b_re_pc = b_spin_pc + b_spin.len() as u32;
        let b_re = asm(b_re_pc, |a| {
            a.mov(dword_ptr(my_want), 1)?;
            a.mfence()?;
            a.jmp(u64::from(b_chk_pc))?;
            Ok(())
        });
        let b_crit = asm(b_crit_pc, |a| {
            a.mov(eax, dword_ptr(SLOT_D))?;
            a.inc(eax)?;
            a.mov(dword_ptr(SLOT_D), eax)?;
            a.mov(dword_ptr(SLOT_C), other)?;
            a.mov(dword_ptr(my_want), 0)?;
            a.ret()?;
            Ok(())
        });
        lower_blocks(
            base,
            &[
                (b0_pc, &b0),
                (b_chk_pc, &b_chk),
                (b_turn_pc, &b_turn),
                (b_back_pc, &b_back),
                (b_spin_pc, &b_spin),
                (b_re_pc, &b_re),
                (b_crit_pc, &b_crit),
            ],
        )
    };
    let dek0 = make_dekker(0x1200, SLOT_A, SLOT_B, 0, 1);
    let dek1 = make_dekker(0x1300, SLOT_B, SLOT_A, 1, 0);

    // 9c: Double-checked singleton writer (0x1400) & reader (0x1500)
    let sg_w = lower_single(
        0x1400,
        &asm(0x1400, |a| {
            a.mov(dword_ptr(SLOT_A), ecx)?;
            a.mov(dword_ptr(SLOT_B), edx)?;
            a.mov(dword_ptr(SLOT_C), ebx)?;
            a.ret()?;
            Ok(())
        }),
    );
    let sr0 = asm(0x1500, |a| {
        a.cmp(dword_ptr(SLOT_C), ebx)?;
        a.jne(0x1500)?;
        Ok(())
    });
    let sr1_pc = 0x1500 + sr0.len() as u32;
    let sr1 = asm(sr1_pc, |a| {
        a.mov(eax, dword_ptr(SLOT_A))?;
        a.mov(edx, dword_ptr(SLOT_B))?;
        a.ret()?;
        Ok(())
    });
    let sg_r = lower_blocks(0x1500, &[(0x1500, &sr0), (sr1_pc, &sr1)]);

    let Some(lib) = CompiledLib::build(
        "lockfree",
        &[spsc_push, spsc_pop, dek0, dek1, sg_w, sg_r],
        true,
        None,
    ) else {
        return;
    };

    let sm = SharedMem::new();
    // Run 9a: SPSC
    let count = litmus_iters(200_000) as u32;
    sm.reset_u32(SLOT_A, 0);
    sm.reset_u32(SLOT_B, 0);
    fence(Ordering::SeqCst);
    let spsc_err = AtomicUsize::new(0);
    thread::scope(|s| {
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T0);
            for seq in 1..=count {
                ctx.cpu.regs.esp = STACK_T0;
                ctx.cpu.regs.ebx = seq ^ 0x9E37_79B9;
                lib.call(0x1000, &mut ctx);
            }
        });
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T1);
            for seq in 1..=count {
                ctx.cpu.regs.esp = STACK_T1;
                lib.call(0x1100, &mut ctx);
                if ctx.cpu.regs.eax != (seq ^ 0x9E37_79B9) {
                    spsc_err.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
    });

    // Run 9b: Dekker mutex
    let dek_n = litmus_iters(40_000) as u32;
    sm.reset_u32(SLOT_A, 0);
    sm.reset_u32(SLOT_B, 0);
    sm.reset_u32(SLOT_C, 0);
    sm.reset_u32(SLOT_D, 0);
    fence(Ordering::SeqCst);
    thread::scope(|s| {
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T0);
            for _ in 0..dek_n {
                ctx.cpu.regs.esp = STACK_T0;
                lib.call(0x1200, &mut ctx);
            }
        });
        s.spawn(|| {
            let mut ctx = sm.make_ctx(STACK_T1);
            for _ in 0..dek_n {
                ctx.cpu.regs.esp = STACK_T1;
                lib.call(0x1300, &mut ctx);
            }
        });
    });
    let final_cnt = sm.read_u32(SLOT_D);

    // Run 9c: Double-checked singleton
    let sg_n = litmus_iters(20_000) as u32;
    let bar4 = SpinBarrier::new(4);
    let sg_err = AtomicUsize::new(0);
    let sm_ref = &sm;
    let lib_ref = &lib;
    let bar4_ref = &bar4;
    let sg_err_ref = &sg_err;
    thread::scope(|s| {
        s.spawn(|| {
            let mut ctx = sm_ref.make_ctx(STACK_T0);
            for r in 1..=sg_n {
                bar4_ref.wait();
                ctx.cpu.regs.esp = STACK_T0;
                ctx.cpu.regs.ebx = r;
                ctx.cpu.regs.ecx = r.wrapping_mul(0x0101_0101);
                ctx.cpu.regs.edx = r ^ 0xCAFE_BABE;
                lib_ref.call(0x1400, &mut ctx);
                bar4_ref.wait();
            }
        });
        for (tid, stack) in [(0, STACK_T1), (1, STACK_T2), (2, STACK_T3)] {
            s.spawn(move || {
                let mut ctx = sm_ref.make_ctx(stack);
                for r in 1..=sg_n {
                    if tid == 0 {
                        sm_ref.reset_u32(SLOT_A, 0);
                        sm_ref.reset_u32(SLOT_B, 0);
                        sm_ref.reset_u32(SLOT_C, 0);
                        fence(Ordering::SeqCst);
                    }
                    bar4_ref.wait();
                    ctx.cpu.regs.esp = stack;
                    ctx.cpu.regs.ebx = r;
                    lib_ref.call(0x1500, &mut ctx);
                    if ctx.cpu.regs.eax != r.wrapping_mul(0x0101_0101)
                        || ctx.cpu.regs.edx != (r ^ 0xCAFE_BABE)
                    {
                        sg_err_ref.fetch_add(1, Ordering::Relaxed);
                    }
                    bar4_ref.wait();
                }
            });
        }
    });

    let se = spsc_err.load(Ordering::Relaxed);
    let dce = sg_err.load(Ordering::Relaxed);
    eprintln!(
        "[compiled 09 Lock-free] spsc={count} err={se} | dekker={final_cnt}/{} | singleton={sg_n} err={dce}",
        dek_n * 2
    );
    assert_eq!(se, 0);
    assert_eq!(final_cnt, dek_n * 2);
    assert_eq!(dce, 0);
}

/// 10. Compiled x86 -> ARM64 lazy `0 -> 1` `@tcir_parallel` transition stress:
///     Thread 1 enters a `TsoMode::Dynamic` compiled ARM64 function with `@tcir_parallel == 0`,
///     does plain ST stores, calls `tcc_2000` (simulating `CreateThread`: flips `@tcir_parallel`
///     `0 -> 1` with `SeqCst` and spawns Thread 2), and IMMEDIATELY publishes payload + flag with
///     plain x86 stores inside the SAME compiled function after the call returns!
#[test]
fn compiled_10_lazy_zero_to_one_transition() {
    struct HookState {
        set_parallel: SetU8Fn,
        cons_fn: EntryFn,
        mem: Memory<'static>,
        round: u32,
        worker: Option<thread::JoinHandle<u32>>,
        ready: Arc<AtomicBool>,
    }
    unsafe impl Send for HookState {}
    static HOOK: Mutex<Option<HookState>> = Mutex::new(None);
    static CONT_PC: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn create_thread_hook(st: *mut u8, _target: u32) -> u32 {
        let cpu = unsafe { &mut *(st as *mut CPU) };
        let mut guard = HOOK.lock().unwrap();
        let hs = guard.as_mut().unwrap();
        let stack_ptr = cpu.regs.esp;
        let ret_pc = hs.mem.read::<u32>(stack_ptr);
        cpu.regs.esp = stack_ptr.wrapping_add(4);
        assert_eq!(ret_pc, CONT_PC.load(Ordering::Relaxed));

        // Exact Layer 1 protocol: flip `@tcir_parallel` 0 -> 1 (SeqCst) BEFORE spawning Thread 2!
        unsafe { (hs.set_parallel)(1) };
        let cons_fn = hs.cons_fn;
        let mem = hs.mem.unsafe_clone();
        let round = hs.round;
        let ready = Arc::clone(&hs.ready);
        let h = thread::spawn(move || {
            let mut wctx = Context::new(CPU::default(), 0, 0, mem, CodeMap::EMPTY, CodeMap::EMPTY);
            wctx.cpu.regs.esp = STACK_T1;
            wctx.memory.write::<u32>(STACK_T1, DONE_PC);
            wctx.cpu.regs.ebx = round;
            ready.store(true, Ordering::Release);
            let wst = (&raw mut wctx.cpu).cast::<u8>();
            let wmem = wctx.memory.bytes.as_mut_ptr();
            unsafe { cons_fn(wst, wmem, 0x3000) };
            wctx.cpu.regs.eax
        });
        while !hs.ready.load(Ordering::Acquire) {
            std::hint::spin_loop();
        }
        hs.worker = Some(h);
        ret_pc
    }

    // Thread 1 function (0x1000): starts at @tcir_parallel == 0, runs ST store, calls 0x2000
    // (CreateThread), then IMMEDIATELY computes delayed payload and stores [SLOT_A], [SLOT_B]!
    let b0 = asm(0x1000, |a| {
        a.mov(dword_ptr(SLOT_C), ebx)?;
        a.call(0x2000)?;
        Ok(())
    });
    let b1_pc = 0x1000 + b0.len() as u32;
    CONT_PC.store(b1_pc, Ordering::Relaxed);
    let b1 = asm(b1_pc, |a| {
        a.mov(eax, ebx)?;
        for _ in 0..8 {
            a.imul_3(eax, eax, 1_664_525)?;
            a.add(eax, 1_013_904_223)?;
        }
        a.or(eax, 1)?;
        a.mov(dword_ptr(SLOT_A), eax)?;
        a.mov(dword_ptr(SLOT_B), ebx)?;
        a.ret()?;
        Ok(())
    });
    let pub_fn = lower_blocks(0x1000, &[(0x1000, &b0), (b1_pc, &b1)]);

    // Thread 2 consumer (0x3000): spins until [SLOT_B] == ebx, returns eax = [SLOT_A].
    let c0 = asm(0x3000, |a| {
        a.mov(ecx, dword_ptr(SLOT_B))?;
        a.cmp(ecx, ebx)?;
        a.jne(0x3000)?;
        Ok(())
    });
    let c1_pc = 0x3000 + c0.len() as u32;
    let c1 = asm(c1_pc, |a| {
        a.mov(eax, dword_ptr(SLOT_A))?;
        a.ret()?;
        Ok(())
    });
    let cons_fn = lower_blocks(0x3000, &[(0x3000, &c0), (c1_pc, &c1)]);

    let Some(lib) =
        CompiledLib::build("lazy01", &[pub_fn, cons_fn], true, Some(create_thread_hook))
    else {
        return;
    };

    let rounds = litmus_iters(1_500) as u32;
    let sm = SharedMem::new();
    let mut ctx = sm.make_ctx(STACK_T0);
    let mut violations = 0usize;

    for r in 1..=rounds {
        unsafe { (lib.set_parallel)(0) };
        sm.reset_u32(SLOT_A, 0);
        sm.reset_u32(SLOT_B, 0);
        sm.reset_u32(SLOT_C, 0);
        fence(Ordering::SeqCst);

        *HOOK.lock().unwrap() = Some(HookState {
            set_parallel: lib.set_parallel,
            cons_fn: lib.fns[&0x3000],
            mem: sm.clone_mem(),
            round: r,
            worker: None,
            ready: Arc::new(AtomicBool::new(false)),
        });

        ctx.cpu.regs.esp = STACK_T0;
        ctx.cpu.regs.ebx = r;
        lib.call(0x1000, &mut ctx);
        let expected = ctx.cpu.regs.eax;
        let worker = HOOK.lock().unwrap().take().unwrap().worker.unwrap();
        let seen = worker.join().unwrap();
        if seen != expected {
            violations += 1;
        }
    }

    eprintln!("[compiled 10 Lazy 0->1] rounds={rounds} violations={violations}");
    assert_eq!(
        violations, 0,
        "missed lazy 0->1 transition in compiled code!"
    );
}
