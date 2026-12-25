mod callprof;
pub use interrupt::{loop_barrier, spin_wait};
mod code_copy;
pub mod codemap;
mod cold;
mod coverage;
mod exe;
/// The exit kinds of compiled code and the number of tc's IR calling convention.
pub mod exit_kind;
mod fault;
mod flags;
mod fpu;
mod fpu_pc;
mod hooks;
#[cfg(feature = "interp")]
mod interp;
#[cfg(not(feature = "interp"))]
#[path = "interp_off.rs"]
mod interp;
mod ir_mode;
/// Executed guest instructions by how they ran (TC_IR_COUNT builds, THESEUS_IRCOUNT).
pub mod ircount;
mod machine;
mod mapping;
mod memory;
mod mmx;
mod ops;
mod rcp_tables;
mod registers;
mod segofs;
mod smc_miss;
mod sse;
/// tc IR mode's glue. Built unless `null_page_check` is on (whose null-page reports raw IR
/// accesses would skip, issue 2435); `ir_mode_check!` verifies `guest-fold` / `tso-atomic` match.
#[cfg(not(feature = "null_page_check"))]
pub mod tcir;
pub mod tcir_dos;
/// The same for 64-bit code (ticket 2853; 64-bit does not fold).
#[cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]
pub mod tcir_long;
#[cfg(all(test, target_arch = "x86_64"))]
mod tests_fpu_native;
#[cfg(test)]
mod tests_seg_bases;
pub mod vga_planar;
// Used by the interpreter and tcir; unused only in a build with neither.
#[cfg_attr(
    all(not(feature = "interp"), feature = "null_page_check"),
    allow(dead_code)
)]
mod x87_fns;
pub use callprof::{CallKind, call_profile};
pub use coverage::{
    CoverageModule, cov_tick, coverage_modules, coverage_register, note_failure, set_cov_quantum,
    take_failure,
};
pub use hooks::{
    EntryHook, Lifted, entry_hook, lifted, register_lifted, run_lifted, run_translated,
    set_entry_hook, set_lift_enabled,
};
/// The interpreter fallback (feature `interp`; without it these do nothing): configuration and
/// reports, set by the platform layer.
pub mod interp_api {
    /// The block hook (JIT spike): only with the interpreter.
    #[cfg(feature = "interp")]
    pub use crate::interp::{
        BlockExit, BlockHookFn, Flow, Predecoded, accepts, back_edges, dropped, dropped_entries,
        edges_to_spin, entry_hooked, resume, resumed, set_block_hook, step_instr, translated_at,
    };
    pub use crate::interp::{
        EntryHookFn, RealHost, ReportFn, add_code_range, interp_enabled, keep_image,
        remove_code_range, run_real, set_enabled, set_entry_hook, set_force, set_force_suspended,
        set_heap_code, set_log, set_report, set_thread_exit_hook, thread_exiting,
    };
    /// The forms tc IR may leave to a one-instruction interpreter step, and the state words
    /// each reads and writes (interp/steppable.rs).
    #[cfg(feature = "interp")]
    pub use crate::interp::{FLAGS_WORD, StepWords, can_step, step_words};
}
pub use codemap::{CodeMap, CodeTable, IrBodies};
pub use cold::{active as cold_active, hits as cold_hits, set_cold};
pub use interp::{interp_enabled, set_heap_code as set_interp_heap_code, translation_gap};
pub mod code_epoch;
pub mod dos;
pub mod interrupt;
/// The compiled (JIT) region the thread is running, by its guest address; 0 outside one. While
/// a region runs, the context's registers are still those it was entered with, so a crash
/// report names the region (deusex-web issue 2208: a guest-range fault in compiled code). The
/// JIT's host calls out of a region (its fallbacks and builtins, which sync the registers first)
/// set it to 0 for their duration (`enter`).
pub mod jit_region {
    use std::cell::Cell;
    thread_local! {
        static PC: Cell<u32> = const { Cell::new(0) };
    }
    #[inline(always)]
    pub fn set(pc: u32) {
        PC.with(|c| c.set(pc));
    }
    /// Allocates nothing and takes no lock (a signal handler reads it).
    pub fn get() -> u32 {
        PC.with(|c| c.get())
    }
    /// `set(pc)` until dropped, then the region before it again (also when unwinding).
    #[must_use]
    pub struct Enter(u32);
    impl Drop for Enter {
        #[inline(always)]
        fn drop(&mut self) {
            set(self.0);
        }
    }
    #[inline(always)]
    pub fn enter(pc: u32) -> Enter {
        Enter(PC.with(|c| c.replace(pc)))
    }
}
pub use interrupt::max_depth;

pub use exe::{
    EXEData, ModuleData, no_sse, place_split_image, split_image, split_image_pending,
    split_image_sections,
};
#[cfg(feature = "x64")]
pub use exe::{register_data_import, take_data_imports};
pub use fault::{
    DivideErrorHook, IllegalInstructionHook, Trap64Hook, default_divide_error,
    set_divide_error_hook, set_illegal_instruction_hook, set_trap64_hook,
};
pub use flags::{FlagSet, Flags, LFlags};
pub use fpu::{
    FPU, FakedFn, f64_to_f80, f80_to_f64, fpu_image_depth, fpu_stack_overflow, fpu_stack_underflow,
    ldmxcsr, set_faked,
};
pub use fpu_pc::{
    NoticeFn, X87PcScope, add_slow, div_slow, f32_slow, mul_slow, note_control, round_cw,
    set_x87_notice, set_x87_pc, sqrt_slow, x87_add, x87_add_p, x87_cw_plain, x87_div, x87_div_p,
    x87_mul, x87_mul_p, x87_noted, x87_notice_reset, x87_pc_force, x87_pc_on, x87_pc_scope,
    x87_sqrt, x87_sqrt_p, x87_sub, x87_sub_p, x87_to_f32, x87_to_f32_p,
};
pub use machine::{
    BlockCache, CPU, Context, FUNC_CACHE, FuncCacheSlot, set_code_hook, set_follow_thunks,
};
pub use mapping::{Mapping, Mappings, round_to_page};
pub use memory::{
    AtomicWord, FOLD_MASK, GUEST_DYNAMIC, GUEST_SIZE, GUEST_TOP, Memory, NATIVE_GUARD,
    bulk_tso_needed, fold, folds_contiguous, guest_size, init_guest_size, note_guest_top,
    tso_bulk_acquire, tso_bulk_release,
};
pub use mmx::MMX;
pub use ops::*;
pub use registers::{Regs, Regs64};
pub use segofs::{SegOfs, segofs};
pub use sse::*;

pub type ContFn = fn(&mut Context) -> Cont;

/// A function translated as a whole (tc --functions): runs the guest from `pc`, which must be
/// one of its blocks, until the guest executes `ret`, and returns the address that `ret`
/// popped, i.e. where execution continues. A caller that expected a different address
/// (exceptions, longjmp, stack switching) propagates it upward unchanged.
pub type FuncFn = fn(&mut Context, u32) -> u32;

/// A continuation for the trampoline loop. The second field is the guest address it stands
/// for when the ContFn is the shared function-mode entry (`Context::enter_func`), 0 otherwise.
#[derive(Clone, Copy)]
pub struct Cont(pub ContFn, pub u32);

/// When making a call from host to to x86 code, we need a valid return address
/// that is associated with a real function so that the final 'ret' from the
/// called function succeeds, but we never invoke it.
pub const RETURN_FROM_X86_ADDR32: u32 = 0xffff_fffe;
/// The row of `RETURN_FROM_X86_ADDR32` in a program's block tables.
pub const RETURN_FROM_X86_ROW: CodeTable<ContFn> = code_table!(
    ContFn,
    [(RETURN_FROM_X86_ADDR32, Context::return_from_x86 as ContFn)]
);
pub const RETURN_FROM_X86_ADDR16: SegOfs = SegOfs::new(0xffff, 0xfffe);

/// Record a code address the static analysis missed, so it can be fed back
/// into tc via --entry-points-file. Set THESEUS_MISSING_ADDRS to a file path.
pub fn log_missing_addr(addr: u32) {
    #[cfg(not(target_family = "wasm"))]
    if let Ok(path) = envvar::var("THESEUS_MISSING_ADDRS") {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(f, "{addr:x}");
        }
    }
}

/// Called by generated code for a statically-known jump target that the
/// analysis didn't produce a block for.
pub fn unknown_block(addr: u32) -> Cont {
    log_missing_addr(addr);
    note_failure("unknown-addr", addr);
    panic!(
        "jmp to unknown block {addr:#010x}; \
         re-run tc with --entry-points-file (see THESEUS_MISSING_ADDRS)"
    );
}

/// Unwind payload carrying a guest `JUMP` target across intervening Rust callback frames
/// (e.g. `longjmp` or C++/SEH throw out of `qsort`, `WndProc`, or a timer callback) so that
/// locks and RAII guards drop cleanly and the outer compiled caller's runtime stub receives
/// `EXIT_JUMP | target` with its host frame still live.
#[cfg(not(target_family = "wasm"))]
pub(crate) struct CallbackJump {
    pub target: u32,
}

impl Context {
    /// Call an x86 stdcall function, only returning once the function returns.
    pub fn call32_x86(&mut self, f: Cont, args: Vec<u32>) {
        let esp = self.cpu.regs.esp;
        for arg in args.into_iter().rev() {
            self.push32(arg);
        }
        // Note that return_from_x86 is never called.  When the x86 code returns
        // to it, the stack will have been popped so that esp matches our initial
        // esp and we abort the loop before invoking the continuation.
        self.push32(RETURN_FROM_X86_ADDR32);

        self.cpu_loop(f, esp);
    }

    /// Call guest code from the host (entry points, DllMain, window procedures, callbacks) in
    /// the convention of the running code: stdcall for 32-bit code, Win64 for 64-bit code.
    /// Returns the result (eax, or rax's low half).
    pub fn call_guest(&mut self, f: Cont, args: &[u32]) -> u32 {
        #[cfg(not(feature = "x64"))]
        {
            self.call32_x86(f, args.to_vec());
            self.cpu.regs.eax
        }
        #[cfg(feature = "x64")]
        if self.cpu.long_mode {
            let args: Vec<u64> = args.iter().map(|&a| a as u64).collect();
            self.call_x64(f, &args);
            self.cpu64.regs.rax as u32
        } else {
            self.call32_x86(f, args.to_vec());
            self.cpu.regs.eax
        }
    }

    /// Call a function of 64-bit code with the Win64 convention (first four arguments in
    /// rcx, rdx, r8, r9, the rest on the stack above 32 bytes of shadow space), only
    /// returning once the function returns.
    #[cfg(feature = "x64")]
    pub fn call_x64(&mut self, f: Cont, args: &[u64]) {
        let rsp = self.cpu64.regs.rsp;
        let slots = args.len().max(4) as u64;
        // At the call, rsp is 16-byte aligned with the arguments' slots at [rsp].
        let mut sp = (rsp - 8 * slots) & !15;
        for (i, &a) in args.iter().enumerate() {
            match i {
                0 => self.cpu64.regs.rcx = a,
                1 => self.cpu64.regs.rdx = a,
                2 => self.cpu64.regs.r8 = a,
                3 => self.cpu64.regs.r9 = a,
                _ => self.memory.write::<u64>((sp + 8 * i as u64) as u32, a),
            }
        }
        sp -= 8;
        self.memory
            .write::<u64>(sp as u32, RETURN_FROM_X86_ADDR32 as u64);
        self.cpu64.regs.rsp = sp;
        // The callee's `ret` pops the marker: rsp is then sp + 8.
        let target = sp + 8;
        let mut f = f;
        let guest = interrupt::guest_run();
        code_epoch::bump(code_epoch::Site::Enter);
        while self.cpu64.regs.rsp != target {
            self.cont_pc = f.1;
            f = f.0(self);
        }
        drop(guest);
        self.cpu64.regs.rsp = rsp;
    }

    /// True when a control transfer (`pc` with current `esp`) inside an in-place attention
    /// callback has jumped to a frame at or above the callback's trampoline (`attention_esp`),
    /// such as a `longjmp` out of a timer callback.
    #[inline]
    pub fn escaped_attention(&self, pc: u32) -> bool {
        let Some(target_esp) = self.attention_esp else {
            return false;
        };
        pc != RETURN_FROM_X86_ADDR32 && self.cpu.regs.esp.wrapping_sub(target_esp) < (4 << 20)
    }

    pub fn cpu_loop(&mut self, mut f: Cont, target_esp: u32) {
        struct StackTopGuard(*mut u32, u32);
        impl Drop for StackTopGuard {
            fn drop(&mut self) {
                unsafe { *self.0 = self.1 };
            }
        }
        let prev_top = self.stack_top;
        if self.stack_top == 0 {
            self.stack_top = target_esp;
        }
        let _top_guard = StackTopGuard(&raw mut self.stack_top, prev_top);
        self.jump_frame = 0;
        let _guest = interrupt::guest_run();
        code_epoch::bump(code_epoch::Site::Enter);
        struct AttentionEspReset(*mut Option<u32>, bool);
        impl Drop for AttentionEspReset {
            fn drop(&mut self) {
                if self.1 {
                    unsafe { *self.0 = None };
                }
            }
        }
        let set_attention_esp = self.in_attention && self.attention_esp.is_none();
        if set_attention_esp {
            self.attention_esp = Some(target_esp);
        }
        let _attn_esp_reset = AttentionEspReset(&raw mut self.attention_esp, set_attention_esp);
        let mut i = 0;
        while self.cpu.regs.esp != target_esp {
            self.recent[i] = f.0;
            i = (i + 1) % self.recent.len();
            self.cont_pc = f.1;
            f = f.0(self);
            if self.terminating {
                break;
            }
            if self.in_attention && self.redirect != 0 {
                break;
            }
            if self.escaped_attention(f.1)
                && !std::ptr::fn_addr_eq(f.0, Context::return_from_x86 as ContFn)
            {
                self.redirect = f.1;
                self.unwinding = true;
                break;
            }
            if self.unwinding && f.1 != RETURN_FROM_X86_ADDR32 {
                let check_sp = if self.jump_frame != 0 {
                    self.jump_frame
                } else {
                    self.cpu.regs.esp
                };
                let above = check_sp.wrapping_sub(target_esp);
                let span = if self.stack_top >= target_esp {
                    self.stack_top.wrapping_sub(target_esp)
                } else {
                    4 << 20
                };
                let leaves_callback = if self.in_attention {
                    (above > 0 && above <= span) || (self.jump_frame != 0 && above <= span)
                } else {
                    above <= span
                };
                if leaves_callback {
                    #[cfg(not(target_family = "wasm"))]
                    if self.callback_unwind_depth > 0 {
                        self.unwinding = false;
                        self.jumped = false;
                        self.jump_frame = 0;
                        std::panic::resume_unwind(Box::new(CallbackJump { target: f.1 }));
                    }
                    if self.in_attention {
                        self.redirect = f.1;
                        break;
                    }
                }
            }
        }
        drop(_attn_esp_reset);
        if !self.in_attention {
            self.jump_frame = 0;
        }
    }

    /// Run an exception handler (VEH, SEH frame handler, or C++ catch funclet) nested on top of
    /// live compiled frames. Returns `Ok(())` when the handler returns normally to
    /// `RETURN_FROM_X86_ADDR32` at `target_esp`, or `Err(target)` when it transfers control
    /// non-locally (`__except`, C++ catch continuation, `longjmp`, or thread termination).
    pub fn call_seh_handler(&mut self, mut f: Cont, args: &[u32]) -> Result<(), u32> {
        let target_esp = self.cpu.regs.esp;
        self.jump_frame = 0;
        for &arg in args.iter().rev() {
            self.push32(arg);
        }
        self.push32(RETURN_FROM_X86_ADDR32);
        let _guest = interrupt::guest_run();
        code_epoch::bump(code_epoch::Site::Enter);
        let mut i = 0;
        while self.cpu.regs.esp != target_esp {
            self.recent[i] = f.0;
            i = (i + 1) % self.recent.len();
            self.cont_pc = f.1;
            f = f.0(self);
            if self.terminating {
                return Err(f.1);
            }
            if self.redirect != 0 {
                let target = std::mem::take(&mut self.redirect);
                self.unwinding = false;
                self.jumped = false;
                return Err(target);
            }
            if f.1 != RETURN_FROM_X86_ADDR32 {
                let check_sp = if self.jump_frame != 0 {
                    self.jump_frame
                } else {
                    self.cpu.regs.esp
                };
                let above = check_sp.wrapping_sub(target_esp);
                let span = if self.stack_top >= target_esp {
                    self.stack_top.wrapping_sub(target_esp)
                } else {
                    4 << 20
                };
                if (self.unwinding && (self.jumped || above <= span))
                    || (above > 0 && above <= span)
                {
                    self.unwinding = false;
                    self.jumped = false;
                    return Err(f.1);
                }
            }
        }
        self.jump_frame = 0;
        Ok(())
    }

    /// The ContFn for every function-mode Cont: run the translated function containing
    /// `cont_pc` until it returns, then continue at the address it returned to.
    pub fn enter_func(&mut self) -> Cont {
        let pc = self.cont_pc;
        self.unwinding = false;
        self.jumped = false;
        self.jump_frame = 0;
        if self.attention.load(std::sync::atomic::Ordering::Relaxed) != 0 {
            let w = interrupt::serve_attention(self, pc);
            if w != 0 {
                let (kind, target) = crate::exit_kind::unpack(w);
                if kind == crate::exit_kind::EXIT_TERMINATE {
                    self.terminating = true;
                    interrupt::on_terminated(self);
                    return Cont(Context::return_from_x86, target);
                }
                return self.indirect32(target);
            }
        }
        interrupt::serve(self);
        // A callback's trampoline (call32_x86 from a builtin) runs at its caller's depth, which
        // can be the bound, where translated functions refuse entry (Context::depth): the
        // function the trampoline enters must run, so it enters below the bound and only its
        // calls unwind back here.
        let depth = self.depth;
        self.depth = depth.min(interrupt::max_depth().saturating_sub(1));
        let ret = self.dispatch(pc);
        self.depth = depth;
        if self.terminating {
            interrupt::on_terminated(self);
            return Cont(Context::return_from_x86, ret);
        }
        if self.escaped_attention(ret) {
            self.redirect = ret;
            self.unwinding = true;
            return Cont(Context::return_from_x86, ret);
        }
        // A nested CRT call can temporarily change RC for another callee.
        // Observe it only after the outer guest dispatch has returned.
        if depth == 0 && !self.unwinding {
            fpu_pc::note_x87_rc(self.cpu.fpu.control);
        }
        if interrupt::take_after_return() {
            interrupt::request();
        }
        self.indirect32(ret)
    }

    /// A translation gap in dispatcher-form code (tc's gen_block): run the instruction at `pc`
    /// that tc couldn't translate, and what follows it, in the interpreter (`translation_gap`),
    /// then continue where that code returned to. Like `enter_func`, it runs below the depth
    /// bound, so the interpreter never refuses it and hands `pc` back to dispatch (which would
    /// enter the same gap again).
    #[cold]
    #[inline(never)]
    pub fn translation_gap_cont(&mut self, pc: u32, what: &'static str) -> Cont {
        let depth = self.depth;
        self.depth = depth.min(interrupt::max_depth().saturating_sub(1));
        let ret = translation_gap(self, pc, what);
        self.depth = depth;
        self.indirect32(ret)
    }

    pub fn return_from_x86(&mut self) -> Cont {
        // This should never be called; it's a marker that the trampoline loop should stop.
        panic!();
    }
}

/// `in` from Windows code. Windows 95 let applications read the VGA input status register
/// (0x3da, or 0x3ba in mono mode) to wait for the vertical retrace (bit 3): emulated from the
/// clock, 60 Hz with the retrace a twelfth of each frame. Other ports read as an empty bus.
pub fn port_in(port: u16) -> u32 {
    match port {
        0x3da | 0x3ba => {
            let in_frame = rdtsc() % 16_666_667; // ns
            if in_frame < 1_400_000 { 0x09 } else { 0x00 } // retrace, display disabled
        }
        _ => 0xffff_ffff,
    }
}

/// Time source for `rdtsc`, installed by the platform layer (nanoseconds, i.e. a 1 GHz TSC).
static TSC: std::sync::OnceLock<fn() -> u64> = std::sync::OnceLock::new();

/// The next rdtsc reads the clock (winapi: Sleep, waits, GetMessage, clock queries).
#[inline]
pub fn tsc_resync() {
    TSC_LAST.with(|c| c.set((0, c.get().1)));
}

thread_local! {
    static YIELDS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// This thread let other guest threads run (winapi's gil gave up the turn or the lock): they
/// may have written any guest memory meanwhile.
#[inline]
pub fn note_yield() {
    YIELDS.set(YIELDS.get().wrapping_add(1));
}

/// How often this thread has let other guest threads run (`note_yield`): unchanged across a
/// builtin, no other guest thread ran during it.
#[inline]
pub fn yields() -> u64 {
    YIELDS.get()
}

pub fn set_tsc_source(f: fn() -> u64) {
    let _ = TSC.set(f);
}

static TSC_FROZEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Stop rdtsc from reading the clock: from now on each call returns the previous value + 1,
/// so two runs of the same code from the same state see the same values (differential tests).
pub fn set_tsc_frozen(on: bool) {
    TSC_FROZEN.store(on, std::sync::atomic::Ordering::Relaxed);
}

thread_local! {
    /// rdtsc: calls since the clock was last read, and the value returned last.
    static TSC_LAST: std::cell::Cell<(u32, u64)> = const { std::cell::Cell::new((0, 0)) };
}

/// The clock is read on every 32nd call, and on the first after a wait or a clock query
/// (winapi calls tsc_resync); calls in between advance 1 ns. So the counter stays monotonic, a wait between two reads (calibrating
/// cycles per second against Sleep or QueryPerformanceCounter) is measured exactly, and
/// straight-line code sees time pass slowly. Programs read the TSC constantly (UE1 brackets
/// every stat-timed scope with it), and in a browser each clock read is a call out to
/// performance.now(): ~6% of a Deus Ex frame.
#[inline]
pub fn rdtsc() -> u64 {
    TSC_LAST.with(|c| {
        let (n, last) = c.get();
        let frozen = TSC_FROZEN.load(std::sync::atomic::Ordering::Relaxed);
        let t = if n % 32 == 0 && !frozen {
            TSC.get().map_or(0, |f| f()).max(last + 1)
        } else {
            last + 1
        };
        c.set((n.wrapping_add(1), t));
        t
    })
}

/// This thread's rdtsc state (calls since the last clock read, the value returned last): saved
/// with a replay corpus entry and restored before it runs (winapi replay.rs), so frozen-clock
/// reads give the values they gave when it was captured.
pub fn tsc_state() -> (u32, u64) {
    TSC_LAST.with(|c| c.get())
}

pub fn set_tsc_state(v: (u32, u64)) {
    TSC_LAST.with(|c| c.set(v));
}

/// tc TC_LIFT=check: a lifted stack-frame slot must equal guest memory at every read.
/// Out of line, so checked builds stay close in size to normal ones.
#[inline]
pub fn check_slot<T: PartialEq + Copy + Into<u64>>(local: T, mem: T, ip: u32) -> T {
    if local != mem {
        slot_mismatch(ip, local.into(), mem.into());
    }
    local
}

#[cold]
#[inline(never)]
fn slot_mismatch(ip: u32, local: u64, mem: u64) -> ! {
    panic!("lifted frame slot read at {ip:#x}: local {local:#x}, memory {mem:#x}");
}

/// tc TC_CMP=check: a signed jcc after `cmp`, translated to a direct compare (`direct`), must
/// branch as the flags (SF == OF) do. Each newly reached jcc is printed, as coverage.
#[inline(never)]
pub fn check_cmp(direct: bool, flags: bool, ip: u32) -> bool {
    static SEEN: std::sync::Mutex<std::collections::BTreeSet<u32>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    if direct != flags {
        panic!("signed jcc at {ip:#x}: direct compare {direct}, flags {flags}");
    }
    let mut seen = SEEN.lock().unwrap();
    if seen.insert(ip) {
        eprintln!("cmp check: {ip:#x} agrees ({} jcc so far)", seen.len());
    }
    direct
}

/// tc TC_ABI=check: a call returned with a callee-saved register (ebx, esi, edi, ebp)
/// changed, which `--abi-trust` code would get wrong. Reported once per call site.
/// tc TC_REGMASK=check: after the call at `ip`, the registers in `mask` (eax ecx edx ebx esp
/// ebp esi edi) were assumed unchanged by the callee and not reloaded; report any whose
/// value in ctx differs from the caller's copy.
#[inline(always)]
pub fn regmask_check(ip: u32, mask: u8, local: &Regs, ctx: &Regs) {
    let l = [
        local.eax, local.ecx, local.edx, local.ebx, local.esp, local.ebp, local.esi, local.edi,
    ];
    let c = [
        ctx.eax, ctx.ecx, ctx.edx, ctx.ebx, ctx.esp, ctx.ebp, ctx.esi, ctx.edi,
    ];
    let bad = (0..8)
        .filter(|&i| mask & (1 << i) != 0 && l[i] != c[i])
        .fold(0u8, |m, i| m | 1 << i);
    if bad != 0 {
        regmask_violation(ip, bad);
    }
}

#[cold]
#[inline(never)]
fn regmask_violation(ip: u32, bad: u8) {
    static SEEN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap();
    if !seen.contains(&ip) {
        seen.push(ip);
        let names = ["eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi"];
        let changed: Vec<_> = (0..8)
            .filter(|&i| bad & (1 << i) != 0)
            .map(|i| names[i])
            .collect();
        eprintln!("regmask: call at {ip:#x} changed {changed:?}");
    }
}

pub fn abi_check(ip: u32, before: [u32; 4], after: [u32; 4]) {
    if before != after {
        abi_violation(ip, before, after);
    }
}

#[cold]
#[inline(never)]
fn abi_violation(ip: u32, before: [u32; 4], after: [u32; 4]) {
    static SEEN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap();
    if !seen.contains(&ip) {
        seen.push(ip);
        let names = ["ebx", "esi", "edi", "ebp"];
        let changed: Vec<_> = (0..4)
            .filter(|&i| before[i] != after[i])
            .map(|i| names[i])
            .collect();
        eprintln!("abi: call at {ip:#x} changed {changed:?}");
    }
}

#[cfg(test)]
mod litmus_tests;
// Calls `tcir::tcir_safepoint`: built where `tcir` is (the DOS gate's tests turn null_page_check on).
#[cfg(all(test, not(feature = "null_page_check")))]
mod tests_safepoint;
#[cfg(all(test, not(feature = "null_page_check")))]
mod tests_tcir_entry_flags;

/// A context with 64 KB of guest memory, for tests of the Context methods.
#[cfg(test)]
pub(crate) fn test_context() -> Context {
    Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x1_0000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    )
}

#[cfg(test)]
mod tests_refused;
