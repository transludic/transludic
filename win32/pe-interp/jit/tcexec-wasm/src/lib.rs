//! tc IR mode's executed tests on wasm: the runner (deusex-web issue 2957).
//!
//! On the build host a test compiles its functions' LLVM modules into a shared object and its
//! loader (theseus-jit tests_tcexec_fns.rs `load_modules`) fills in what the object leaves
//! open: the interpreter as every callee (`tcx_cb`) and the runtime's entries
//! (`tcx_p_<name>`). Here the same modules, compiled for wasm32 with the generated crate's
//! flags, are a second wasm module that imports this one's memory and table; the driver
//! (../tcexec_wasm.mjs, under node) plays the loader with the exports below, runs each
//! recorded case from its recorded start and compares the end with the interpreter's that the
//! test recorded on the build host.
#![cfg(target_arch = "wasm32")]

mod bound;
// `save` is the recorder's half (theseus-jit tests_tcwasm.rs).
#[allow(dead_code)]
mod state;

use iced_x86::{Decoder, DecoderOptions, Mnemonic};
use runtime::interp_api::{Flow, step_instr};
use runtime::{CPU, Context, Memory, exit_kind};

/// The guest memory of a test Context (tests_tcexec_fns.rs: `Memory::leak_new(1 << 20)`).
const GUEST: u32 = 1 << 20;

/// Where the driver links a case's modules: their data, bss and stack.
const SIDE: usize = 4 << 20;
#[repr(align(65536))]
struct Side(#[allow(dead_code)] [u8; SIDE]);
static mut SIDE_AT: Side = Side([0; SIDE]);

struct Runner {
    ctx: Context,
    /// Bytes in and out of the exports below.
    buf: Vec<u8>,
    /// The instructions `interp_until` stepped since `tcx_steps` last reset them.
    steps: u64,
    /// The last panic's message.
    panic: String,
    /// The divide-error handler (`tcx_div`): its mode, and where an unwind goes on.
    div: (u32, u32),
    /// Which of `PLATFORM_OPS` the interpreter stepped since `tcx_ops` last reset them: a bit
    /// each, in that order.
    ops: u32,
    /// A run with loop barriers (`tcx_watch`): its loop heads, and the guest's windows
    /// (state.rs `windows`) at each safepoint since.
    watch: Option<(Vec<u32>, Vec<Vec<u8>>)>,
    /// Where a body left to the runtime in this run, and how (`jump_out`, `leave`).
    left: Option<(u32, u32)>,
}

/// The instructions whose results the runtime takes from the platform (the math library, the
/// engine's NaN), so that a run through one can end differently on wasm than on x86-64 in Rust
/// mode as in IR mode. The driver (tcexec_wasm.mjs PLATFORM) names the differences it knows by
/// these, each with its issue.
const PLATFORM_OPS: [Mnemonic; 11] = [
    Mnemonic::Fsin,
    Mnemonic::Fcos,
    Mnemonic::Fsincos,
    Mnemonic::Fptan,
    Mnemonic::Fpatan,
    Mnemonic::Fscale,
    Mnemonic::Fyl2x,
    Mnemonic::Fyl2xp1,
    Mnemonic::F2xm1,
    Mnemonic::Fprem,
    Mnemonic::Fprem1,
];

static mut RUNNER: *mut Runner = std::ptr::null_mut();

fn runner() -> &'static mut Runner {
    // Safety: one thread, and `tcx_init` ran first (the driver's first call).
    unsafe { &mut *RUNNER }
}

/// Once, before anything else. The build is panic = "abort": a panic's message is kept for
/// `tcx_panic` and the driver sees a trap.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_init() {
    let ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(GUEST as usize),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let r = Box::new(Runner {
        ctx,
        buf: Vec::new(),
        steps: 0,
        panic: String::new(),
        div: (0, 0),
        ops: 0,
        watch: None,
        left: None,
    });
    runtime::set_divide_error_hook(div_hook);
    unsafe { RUNNER = Box::into_raw(r) };
    std::panic::set_hook(Box::new(|info| {
        runner().panic = info.payload_as_str().unwrap_or_default().to_string();
    }));
}

/// A compiled function's `st` (the Context's cpu) and `mem` (the guest's address 0).
#[unsafe(no_mangle)]
pub extern "C" fn tcx_st() -> *mut u8 {
    &raw mut runner().ctx.cpu as *mut u8
}
#[unsafe(no_mangle)]
pub extern "C" fn tcx_mem() -> *mut u8 {
    runner().ctx.memory.base_ptr()
}
#[unsafe(no_mangle)]
pub extern "C" fn tcx_mem_len() -> u32 {
    GUEST
}

/// The region for a case's modules: its address (`tcx_side_len` bytes).
#[unsafe(no_mangle)]
pub extern "C" fn tcx_side() -> *mut u8 {
    &raw mut SIDE_AT as *mut u8
}
#[unsafe(no_mangle)]
pub extern "C" fn tcx_side_len() -> u32 {
    SIDE as u32
}

/// The buffer the other exports read and write, made `len` bytes long: its address.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_buf(len: u32) -> *mut u8 {
    let b = &mut runner().buf;
    b.resize(len as usize, 0);
    b.as_mut_ptr()
}

fn give(bytes: &[u8]) -> u32 {
    let b = &mut runner().buf;
    b.clear();
    b.extend_from_slice(bytes);
    b.len() as u32
}

/// The Context's state from the buffer's bytes (state.rs `save`'s, written on the build host).
#[unsafe(no_mangle)]
pub extern "C" fn tcx_restore() {
    let r = runner();
    state::restore(&mut r.ctx, &r.buf);
    r.left = None;
}

/// The run's end into the buffer (state.rs `out`): its length; the address is `tcx_buf`'s of
/// that length.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_out(ret: u32) -> u32 {
    let bytes = state::out(&runner().ctx, ret);
    give(&bytes)
}

/// The interpreter from `pc` until a `ret` at depth 0 (returns its target), as
/// tests_tcexec_fns.rs `interp_until`; `stops` != 0: stopping before `stop` (returns it).
fn interp_until(
    ctx: &mut Context,
    mut pc: u32,
    limit: usize,
    stop: Option<u32>,
) -> Result<u32, String> {
    let mut depth = 0u32;
    for _ in 0..limit {
        note(ctx, Some(pc));
        if Some(pc) == stop {
            return Ok(pc);
        }
        runner().steps += 1;
        let bytes = ctx.memory.read::<[u8; 15]>(pc);
        let ins = Decoder::with_ip(32, &bytes, pc as u64, DecoderOptions::NONE).decode();
        if ins.is_invalid() {
            return Err(format!("interpreter: invalid code at {pc:#x}"));
        }
        if let Some(k) = PLATFORM_OPS.iter().position(|m| *m == ins.mnemonic()) {
            runner().ops |= 1 << k;
        }
        let next = ins.next_ip32();
        match step_instr(ctx, &ins) {
            Flow::Next => pc = next,
            Flow::Jump(t) | Flow::Fault(t) => pc = t,
            Flow::Call(t) => {
                ctx.push32(next);
                depth += 1;
                pc = t;
            }
            Flow::Call16(t) => {
                ctx.push16_flat(next as u16);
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

/// What a module's `tcc_X` and `tcir_dispatch` forward to (the stubs' `tcx_cb`): the callee in
/// the interpreter, as tests_tcexec_fns.rs `callee`.
unsafe extern "C" fn callee(st: *mut u8, target: u32) -> u32 {
    let ctx = unsafe { &mut *(st.sub(std::mem::offset_of!(Context, cpu)) as *mut Context) };
    let r = interp_until(ctx, target, 100_000, None)
        .unwrap_or_else(|e| panic!("callee {target:#x}: {e}"));
    ctx.cpu.fpu.to_plain();
    r
}
#[unsafe(no_mangle)]
pub extern "C" fn tcx_callee() -> usize {
    callee as *const () as usize
}

// The entries for functions that call with the registers in host registers (theseus-jit
// llvm_body.rs), as tests_tcexec_fns.rs has them for its checks: what is called runs in the
// interpreter, and a body that leaves returns to `t_X`'s caller, `tcx_exit` telling how it left.

unsafe extern "C" fn call_out(st: *mut u8, target: u32) -> u64 {
    unsafe { runtime::tcir::tcir_left(st, callee(st, target)) }
}

extern "C" fn jump_out(_: *mut u8, pc: u32) -> u64 {
    runner().left = Some((exit_kind::EXIT_JUMP, pc));
    exit_kind::pack(exit_kind::EXIT_RET, pc)
}

/// The runtime's own only for a trap.
unsafe extern "C" fn leave(st: *mut u8, pc: u32, kind: u32) -> u64 {
    if kind == exit_kind::EXIT_TRAP {
        return unsafe { runtime::tcir::tcir_leave(st, pc, kind) };
    }
    runner().left = Some((kind, pc));
    exit_kind::pack(exit_kind::EXIT_RET, pc)
}

/// A safepoint of a run with loop barriers, as tests_tcexec_fns.rs `watch_note`: a loop
/// barrier of the compiled code calling `safepoint` (no `pc`), or the interpreter about to run
/// the instruction at `pc`, if that heads a loop. The guest's windows are kept for
/// `tcx_safepoint_windows`; then the word at POKED gets 1 more, as another thread might write
/// it between any two rounds.
fn note(ctx: &mut Context, pc: Option<u32>) {
    let Some((heads, seen)) = &mut runner().watch else {
        return;
    };
    if pc.is_none_or(|pc| heads.contains(&pc)) {
        seen.push(state::windows(ctx));
        let n = ctx.memory.read::<u32>(state::POKED);
        ctx.memory.write::<u32>(state::POKED, n.wrapping_add(1));
    }
}

/// What the stubs' `tcir_safepoint` calls (their `tcx_safepoint`), as tests_tcexec_fns.rs
/// `at_safepoint`.
extern "C" fn safepoint() {
    assert!(
        runner().watch.is_some(),
        "a loop barrier's safepoint outside a run with loop barriers"
    );
    note(&mut runner().ctx, None);
}
#[unsafe(no_mangle)]
pub extern "C" fn tcx_at_safepoint() -> usize {
    safepoint as *const () as usize
}

/// The next run's loop heads, the buffer's first `heads` words (0: a run without loop
/// barriers, which reaches no safepoint), and no safepoint seen yet.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_watch(heads: u32) {
    let r = runner();
    let words = r.buf.chunks_exact(4).take(heads as usize);
    let list: Vec<u32> = words
        .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
        .collect();
    assert_eq!(list.len(), heads as usize, "tcx_watch: a short buffer");
    r.watch = (heads != 0).then(|| (list, Vec::new()));
}

/// The safepoints since `tcx_watch`.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_safepoints() -> u32 {
    runner()
        .watch
        .as_ref()
        .map_or(0, |(_, seen)| seen.len() as u32)
}

/// The guest's windows at safepoint `n` as the tests compare them there, the interpreter's
/// esp being `top` (state.rs `at_safepoint`).
#[unsafe(no_mangle)]
pub extern "C" fn tcx_safepoint_windows(n: u32, top: u32) -> u64 {
    let seen = runner().watch.as_ref().map(|(_, seen)| seen);
    let windows = seen.and_then(|s| s.get(n as usize));
    state::at_safepoint(windows.unwrap_or_else(|| panic!("no safepoint {n}")), top)
}

/// The interpreter from `pc` (the tests' `interp_until`): after an exit that leaves the
/// function mid-way, or a whole run from a case's start, for this build's own interpreter's
/// end. `stops` != 0: it stops before `stop`.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_interp(pc: u32, limit: u32, stops: u32, stop: u32) -> u32 {
    interp_until(
        &mut runner().ctx,
        pc,
        limit as usize,
        (stops != 0).then_some(stop),
    )
    .unwrap_or_else(|e| panic!("the interpreter from {pc:#x}: {e}"))
}

/// The divide-error handler from here on, as the test's thread had it (theseus-jit
/// tests_tcexec.rs DivMode, by the recorder's numbers): 0 none (the runtime's default), 1
/// resume, 2 push, 3 unwind to `to`.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_div(mode: u32, to: u32) {
    assert!(mode <= 3, "divide mode {mode}");
    runner().div = (mode, to);
}

/// tests_tcexec.rs `div_hook`, mode for mode: what each does to the context is the tests'
/// own choice of a handler's visible effects, so the two must stay alike (a difference shows
/// as failed runs of the divide tests).
fn div_hook(ctx: &mut Context, ip: u32, next: u32, zero: bool) -> Option<u32> {
    let (mode, to) = runner().div;
    match mode {
        1 => {
            let r = &mut ctx.cpu.regs;
            r.eax = 0x600d_0000 | (ip & 0xffff);
            r.edx = next;
            r.ebx = r.ebx.wrapping_add(0x10);
            let data = r.esi.wrapping_add(0x34);
            ctx.cpu.flags.toggle(runtime::Flags::CF);
            let f = &mut ctx.cpu.fpu;
            if let Some(x) = f.st.get_mut(f.st_top) {
                *x = 2.5;
            }
            ctx.cpu64.xmm[0] = 0x4040_0000;
            ctx.memory.write::<u32>(data, 9);
            Some(next)
        }
        2 => {
            let f = &mut ctx.cpu.fpu;
            f.push(2.5);
            f.control = 0x0f7f;
            Some(next)
        }
        3 => Some(to),
        _ => runtime::default_divide_error(ctx, ip, next, zero),
    }
}

/// The instructions the interpreter stepped since the last call with `reset` != 0.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_steps(reset: u32) -> u64 {
    let r = runner();
    let n = r.steps;
    if reset != 0 {
        r.steps = 0;
    }
    n
}

/// Which of `PLATFORM_OPS` the interpreter stepped since the last call with `reset` != 0.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_ops(reset: u32) -> u32 {
    let r = runner();
    let n = r.ops;
    if reset != 0 {
        r.ops = 0;
    }
    n
}

/// The runtime entry named by the buffer's bytes, for the stubs' `tcx_p_<name>` (as
/// tests_tcexec_fns.rs `extern_fns`): its table index, 0 for a name the runtime doesn't have.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_extern() -> usize {
    use runtime::tcir as t;
    macro_rules! entries {
        ($name:ident: $($f:ident)*) => {
            match $name {
                $(stringify!($f) => t::$f as *const () as usize,)*
                "tcir_bcd" => runtime::tcir_bcd as *const () as usize,
                "tcir_dos" => runtime::tcir_dos::tcir_dos as *const () as usize,
                "tcir_vga_read_1" => runtime::tcir_dos::tcir_vga_read_1 as *const () as usize,
                "tcir_vga_read_2" => runtime::tcir_dos::tcir_vga_read_2 as *const () as usize,
                "tcir_vga_read_4" => runtime::tcir_dos::tcir_vga_read_4 as *const () as usize,
                "tcir_vga_write_1" => runtime::tcir_dos::tcir_vga_write_1 as *const () as usize,
                "tcir_vga_write_2" => runtime::tcir_dos::tcir_vga_write_2 as *const () as usize,
                "tcir_vga_write_4" => runtime::tcir_dos::tcir_vga_write_4 as *const () as usize,
                "tcir_call" => call_out as *const () as usize,
                "tcir_jump" => jump_out as *const () as usize,
                "tcir_leave" => leave as *const () as usize,
                _ => 0,
            }
        };
    }
    let name = std::str::from_utf8(&runner().buf).unwrap_or_default();
    entries!(name: tcir_recursion_room tcir_call_skipped tcir_call_nested tcir_finish tcir_rdtsc
        tcir_rcpss tcir_rsqrtss tcir_f2xm1 tcir_fscale tcir_fyl2x tcir_fyl2xp1 tcir_fpu_image
        tcir_xchg tcir_x87 tcir_fist tcir_locked tcir_port_in tcir_rep_movs tcir_rep_stos
        tcir_cmpxchg tcir_cmpxchg8b tcir_divide_error tcir_trap tcir_ret_flags_trap tcir_fprem tcir_fprem_cc tcir_ldmxcsr tcir_stmxcsr tcir_maskmov
        tcir_attention tcir_left tcir_ret_dispatch tcir_builtin tcir_entry_hook)
}

/// The runtime's layout values the stubs define for a module (tests_tcexec_fns.rs `stubs`
/// bakes the build host's): 0 `tcir_xmm_off`, 1 `tcir_fpu_cw_off`, 2 `tcir_mmx_off`,
/// 3 `tcir_mmx_stride`, 4 `tcir_func_cache_off`. (The call depth has no entry: it is at a fixed
/// place below the state pointer on every target, runtime exit_kind.rs DEPTH_OFF.)
#[unsafe(no_mangle)]
pub extern "C" fn tcx_layout(which: u32) -> i64 {
    use runtime::tcir as t;
    match which {
        0 => t::tcir_xmm_off as i64,
        1 => t::tcir_fpu_cw_off as i64,
        2 => t::tcir_mmx_off as i64,
        3 => t::tcir_mmx_stride as i64,
        4 => t::tcir_func_cache_off as i64,
        _ => panic!("tcx_layout {which}"),
    }
}

/// A compiled function's result `x` as this runtime reads it (exit_kind.rs `unpack`), or how a
/// body it called left (`Runner::left`): the kind in the high half, the pc in the low one. The
/// driver decodes every result here and holds no form of its own. `bodies`: the function calls
/// with the registers in host registers, whose `t_X` hands a jump out of it on as EXIT_UNWIND.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_exit(x: u64, bodies: u32) -> u64 {
    let (kind, pc) = match (runner().left, exit_kind::unpack(x)) {
        (Some(left), _) => left,
        (None, (exit_kind::EXIT_UNWIND, pc)) if bodies != 0 => (exit_kind::EXIT_JUMP, pc),
        (None, left) => left,
    };
    u64::from(kind) << 32 | u64::from(pc)
}

/// The number of an exit kind the driver tells apart, by the driver's own index: 0 EXIT_RET,
/// 1 EXIT_NEXT, 2 EXIT_JUMP, 3 EXIT_GAP, 4 EXIT_GUARD.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_exit_kind(which: u32) -> u32 {
    use exit_kind as k;
    match which {
        0 => k::EXIT_RET,
        1 => k::EXIT_NEXT,
        2 => k::EXIT_JUMP,
        3 => k::EXIT_GAP,
        4 => k::EXIT_GUARD,
        _ => panic!("tcx_exit_kind {which}"),
    }
}

/// The runtime's x87 precision force (fpu_pc.rs `x87_pc_force`), which a module reads from
/// `tcir_x87_pc_force` and the interpreter from the runtime; `set` 0 or 0x200 sets it first.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_pc_force(set: i32) -> u32 {
    match set {
        0 => runtime::set_x87_pc(true),
        0x200 => runtime::set_x87_pc(false),
        _ => {}
    }
    runtime::x87_pc_force() as u32
}

/// rdtsc's state (`runtime::set_tsc_state`), as a test's `init` sets it and the recorder read
/// it back before the run.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_tsc(calls: u32, last: u64) {
    runtime::set_tsc_state((calls, last));
}

/// The runtime's own calls of builtins at the depth bound (bound.rs), in the runner's memory (a
/// wasm instance has one guest memory): how many cases passed; the first that doesn't traps.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_bound() -> u32 {
    bound::cases(runner().ctx.memory.unsafe_clone())
}

/// The last panic's message into the buffer: its length.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_panic() -> u32 {
    let text = std::mem::take(&mut runner().panic);
    give(text.as_bytes())
}

/// The failure the runtime reported before a panic (`runtime::take_failure`), as
/// `<kind>\t<address>` into the buffer: its length, 0 for none.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_failure() -> u32 {
    match runtime::take_failure() {
        Some((kind, at)) => give(format!("{kind}\t{at}").as_bytes()),
        None => 0,
    }
}

/// The C library's functions a module calls by name (llvm.rs HEADER's `tan` and `atan2`, and
/// what llc turns `llvm.sin.f64` and the like into), which a generated crate's link resolves
/// with the same functions of Rust's libm.
macro_rules! libm {
    ($($export:ident = $f:ident($($a:ident),*);)*) => { $(
        #[unsafe(no_mangle)]
        pub extern "C" fn $export($($a: f64),*) -> f64 {
            unsafe extern "C" {
                fn $f($($a: f64),*) -> f64;
            }
            unsafe { $f($($a),*) }
        }
    )* };
}
libm! {
    tcx_m_sin = sin(x);
    tcx_m_cos = cos(x);
    tcx_m_tan = tan(x);
    tcx_m_atan2 = atan2(y, x);
    tcx_m_fma = fma(x, y, z);
    tcx_m_fmod = fmod(x, y);
    tcx_m_pow = pow(x, y);
}

/// `llvm.powi.f64.i32` as llc leaves it for wasm32.
#[unsafe(no_mangle)]
pub extern "C" fn tcx_m_powidf2(x: f64, n: i32) -> f64 {
    unsafe extern "C" {
        fn __powidf2(x: f64, n: i32) -> f64;
    }
    unsafe { __powidf2(x, n) }
}
