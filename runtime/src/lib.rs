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
pub mod tcir_real;
#[cfg(all(test, target_arch = "x86_64"))]
mod tests_fpu_native;
#[cfg(test)]
mod tests_perf_fix1_t4;
#[cfg(test)]
mod tests_seg_bases;
pub mod vga_planar;
mod x87_fns;
pub use callprof::{CallKind, call_profile};
pub use coverage::{
    COV_BUDGET, CoverageModule, cov_tick, coverage_modules, coverage_register, note_failure,
    set_cov_quantum, take_failure, tcir_cov_tick,
};
pub use hooks::{
    EntryHook, Lifted, entry_hook, lifted, register_lifted, run_lifted, run_translated,
    set_entry_hook, set_lift_enabled,
};
/// The interpreter fallback: configuration and reports, set by the platform layer.
pub mod interp_api {
    /// The forms tc IR may leave to a one-instruction interpreter step (interp/steppable.rs).
    pub use crate::interp::can_step;
    /// The block hook (JIT spike).
    pub use crate::interp::{
        BlockExit, BlockHookFn, Engine64, Flow, Predecoded, accepts, back_edges, dropped,
        dropped_entries, edges_to_spin, entry_hooked, resume, resumed, set_block_hook, step_instr,
        translated_at,
    };
    pub use crate::interp::{
        EntryHookFn, RealHost, ReportFn, add_code_range, interp_enabled, keep_code_range,
        keep_image, refused, remove_code_range, run_real, run_real_miss, set_enabled, set_engine64,
        set_entry_hook, set_force, set_force_suspended, set_heap_code, set_log, set_report,
        set_thread_exit_hook, thread_exiting,
    };
    #[cfg(test)]
    pub use crate::interp::{FLAGS_WORD, StepWords, step_words};
    #[cfg(feature = "x64")]
    pub use crate::interp::{install_interp64, run64};
}
pub use codemap::{CodeMap, CodeTable, IrBodies};
pub use cold::{active as cold_active, hits as cold_hits, set_cold};
pub use interp::{interp_enabled, set_heap_code as set_interp_heap_code, translation_gap};
#[cfg(not(target_family = "wasm"))]
pub use machine::host_sp;
pub use machine::{HostStackBoundsGuard, host_stack_floor_refusals, push_host_stack_bounds};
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

/// Whether software x86-TSO memory ordering (`runtime/tso-atomic`) is compiled in.
/// When true, `Memory` enforces acquire/release ordering for interpreter, Rust-mode, and bulk
/// memory accesses, and `ir_mode_check!` refuses any TC_IR module not compiled with `TC_TSO=on`.
pub const TSO_ATOMIC: bool = cfg!(feature = "tso-atomic");

pub use exe::{
    EXEData, ModuleData, no_sse, place_split_image, split_image, split_image_pending,
    split_image_sections,
};
#[cfg(feature = "x64")]
pub use exe::{register_data_import, take_data_imports};
pub use fault::{
    DivideErrorHook, GeneralProtectionHook, IllegalInstructionHook, Trap64Hook,
    default_divide_error, set_divide_error_hook, set_general_protection_hook,
    set_illegal_instruction_hook, set_trap64_hook,
};
pub use flags::{FlagSet, Flags, LFlags};
#[cfg(feature = "x64")]
pub use fpu::ldmxcsr_at;
pub use fpu::{
    FPU, FakedFn, MXCSR_MASK, f64_to_f80, f80_to_f64, fpu_image_depth, fpu_stack_overflow,
    fpu_stack_underflow, ldmxcsr, set_faked,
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
    ZERO_BASE_MIN, bulk_tso_needed, fold, folds_contiguous, guest_size, init_guest_size,
    note_guest_top, tso_bulk_acquire, tso_bulk_release,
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
    pub target_esp: u32,
    pub check_sp: u32,
    pub stack_hi: u32,
    pub depth: u32,
    pub caught: bool,
}

#[cfg(not(target_family = "wasm"))]
impl Drop for CallbackJump {
    fn drop(&mut self) {
        if !self.caught {
            let msg = format!(
                "runtime: uncaught CallbackJump to {:#x} (target_esp={:#x}, check_sp={:#x}, \
                 stack_hi={:#x}, callback_unwind_depth={}); a caller raised \
                 callback_unwind_depth without a matching catch_callback_jump",
                self.target, self.target_esp, self.check_sp, self.stack_hi, self.depth,
            );
            log::error!("{msg}");
            eprintln!("{msg}");
        }
    }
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
        // A builtin that calls back may have data of its own below esp (call_builtin64; 0 when no
        // builtin has run).
        let esp = self.cpu.regs.esp as u64;
        let free = if esp != 0 && esp < rsp && rsp - esp < 0x1_0000 {
            esp
        } else {
            rsp
        };
        // At the call, rsp is 16-byte aligned with the arguments' slots at [rsp].
        let mut sp = (free - 8 * slots) & !15;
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
        struct StackTop64Guard(*mut u64, u64);
        impl Drop for StackTop64Guard {
            fn drop(&mut self) {
                unsafe { *self.0 = self.1 };
            }
        }
        let prev_top64 = self.stack_top64;
        if self.stack_top64 == 0 {
            self.stack_top64 = target;
        }
        let _top64_guard = StackTop64Guard(&raw mut self.stack_top64, prev_top64);
        struct CallbackRspGuard(*mut Option<(u64, u64)>, Option<(u64, u64)>);
        impl Drop for CallbackRspGuard {
            fn drop(&mut self) {
                unsafe { *self.0 = self.1 };
            }
        }
        let bounds = Some((target, self.stack_hi64(target)));
        let prev_rsp = std::mem::replace(&mut self.callback_rsp, bounds);
        let _rsp_guard = CallbackRspGuard(&raw mut self.callback_rsp, prev_rsp);
        struct AttentionRspReset(*mut Option<(u64, u64)>, bool);
        impl Drop for AttentionRspReset {
            fn drop(&mut self) {
                if self.1 {
                    unsafe { *self.0 = None };
                }
            }
        }
        let set_attention_rsp = self.in_attention && self.attention_rsp.is_none();
        if set_attention_rsp {
            let stack_hi = self.stack_hi64(target);
            self.attention_rsp = Some((target, stack_hi));
        }
        let _attn_rsp_reset = AttentionRspReset(&raw mut self.attention_rsp, set_attention_rsp);
        let _floor_guard = crate::machine::HostStackFloorGuard::arm(self);
        let mut f = f;
        let guest = interrupt::guest_run();
        code_epoch::bump(code_epoch::Site::Enter);
        while self.cpu64.regs.rsp != target {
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
        }
        drop(_attn_rsp_reset);
        drop(guest);
        if !self.terminating && !(self.in_attention && self.redirect != 0) {
            self.cpu64.regs.rsp = rsp;
        }
    }

    /// Upper bound (`StackBase` / `stack_top`) of the 32-bit stack containing `target_esp`.
    fn stack_hi32(&self, target_esp: u32) -> u32 {
        let teb = self.cpu.regs.fs_base;
        if teb >= 0x1000 {
            let off = crate::memory::fold(teb) as usize;
            if off
                .checked_add(12)
                .is_some_and(|e| e <= self.memory.bytes.len())
            {
                let base = self.memory.read::<u32>(teb + 0x04);
                let limit = self.memory.read::<u32>(teb + 0x08);
                if limit < base && target_esp >= limit && target_esp <= base {
                    return base;
                }
            }
        }
        if self.stack_top >= target_esp {
            self.stack_top
        } else {
            target_esp
        }
    }

    /// Upper bound (`StackBase` / `stack_top64`) of the 64-bit stack containing `target_rsp`, or
    /// `target_rsp` itself on a stack the program made without telling the TEB.
    #[cfg(feature = "x64")]
    fn stack_hi64(&self, target_rsp: u64) -> u64 {
        let teb = self.cpu64.regs.gs_base;
        if let Ok(teb32) = u32::try_from(teb)
            && teb32 >= 0x1000
        {
            let off = crate::memory::fold(teb32) as usize;
            if off
                .checked_add(0x18)
                .is_some_and(|e| e <= self.memory.bytes.len())
            {
                let base = self.memory.read::<u64>(teb32 + 0x08);
                let limit = self.memory.read::<u64>(teb32 + 0x10);
                if limit < base {
                    // Outside them the program runs on a stack of its own, whose end isn't known:
                    // no address is on it for certain.
                    let ours = target_rsp >= limit && target_rsp <= base;
                    return if ours { base } else { target_rsp };
                }
            }
        }
        if self.stack_top64 >= target_rsp {
            self.stack_top64
        } else {
            target_rsp
        }
    }

    /// Whether 64-bit code has left the callback it was called for without returning from it (a
    /// longjmp): its stack pointer is above that callback's frame, on the same stack. Only asked
    /// where the program calls or returns from a function of ours, so a jump made without one
    /// (`__builtin_longjmp`) is seen at the next call from a frame above the callback's.
    /// False where nothing would catch the jump, and the program goes on inside `call_x64`: on
    /// wasm, and in translated 64-bit code, which has no `builtin_caught64` yet.
    #[cfg(feature = "x64")]
    #[inline]
    pub fn left_callback64(&self) -> bool {
        let rsp = self.cpu64.regs.rsp;
        self.callback_unwind_depth > 0
            && self
                .callback_rsp
                .is_some_and(|(target, stack_hi)| rsp > target && rsp <= stack_hi)
    }

    /// True when a control transfer (`pc` with current `esp`/`rsp`) inside an in-place attention
    /// callback has jumped to a frame at or above the callback's trampoline within the bounds of
    /// the stack the callback started on (`target_sp..=stack_hi`), such as a `longjmp` out of a
    /// timer callback. Switches to another stack (above `stack_hi` or below `target_sp`) return
    /// false so the callback is not cut short.
    #[inline]
    pub fn escaped_attention(&self, pc: u32) -> bool {
        if pc == RETURN_FROM_X86_ADDR32 {
            return false;
        }
        #[cfg(feature = "x64")]
        if self.cpu.long_mode {
            let Some((target_rsp, stack_hi)) = self.attention_rsp else {
                return false;
            };
            let rsp = self.cpu64.regs.rsp;
            return rsp >= target_rsp && rsp <= stack_hi;
        }
        let Some((target_esp, stack_hi)) = self.attention_esp else {
            return false;
        };
        let esp = self.cpu.regs.esp;
        esp >= target_esp && esp <= stack_hi
    }

    /// Run a guest continuation loop on a separate stack whose upper bound is `stack_top`
    /// (for example, a DPMI host's hardware interrupt or exception stack). Restores the
    /// outer `self.stack_top` on exit so switching stacks inside the handler is bounded by
    /// `stack_top` rather than an unrelated outer stack.
    pub fn cpu_loop_on_stack(&mut self, f: Cont, target_esp: u32, stack_top: u32) {
        self.cpu_loop_inner(f, target_esp, Some(stack_top));
    }

    pub fn cpu_loop(&mut self, f: Cont, target_esp: u32) {
        self.cpu_loop_inner(f, target_esp, None);
    }

    fn cpu_loop_inner(&mut self, mut f: Cont, target_esp: u32, stack_top: Option<u32>) {
        struct StackTopGuard(*mut u32, u32);
        impl Drop for StackTopGuard {
            fn drop(&mut self) {
                unsafe { *self.0 = self.1 };
            }
        }
        let prev_top = self.stack_top;
        if let Some(top) = stack_top {
            self.stack_top = top;
        } else if self.stack_top == 0 {
            self.stack_top = target_esp;
        }
        let _top_guard = StackTopGuard(&raw mut self.stack_top, prev_top);
        self.jump_frame = 0;
        let _guest = interrupt::guest_run();
        code_epoch::bump(code_epoch::Site::Enter);
        struct AttentionEspReset(*mut Option<(u32, u32)>, bool);
        impl Drop for AttentionEspReset {
            fn drop(&mut self) {
                if self.1 {
                    unsafe { *self.0 = None };
                }
            }
        }
        let set_attention_esp = self.in_attention && self.attention_esp.is_none();
        if set_attention_esp {
            let stack_hi = self.stack_hi32(target_esp);
            self.attention_esp = Some((target_esp, stack_hi));
        }
        let _attn_esp_reset = AttentionEspReset(&raw mut self.attention_esp, set_attention_esp);
        let _floor_guard = crate::machine::HostStackFloorGuard::arm(self);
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
                let stack_hi = self.stack_hi32(target_esp);
                let above = check_sp.wrapping_sub(target_esp);
                let span = stack_hi.wrapping_sub(target_esp);
                let leaves_callback = if self.in_attention {
                    (above > 0 && above <= span) || (self.jump_frame != 0 && above <= span)
                } else {
                    above <= span
                };
                if leaves_callback {
                    #[cfg(not(target_family = "wasm"))]
                    if self.callback_unwind_depth > 0 {
                        let depth = self.callback_unwind_depth;
                        self.unwinding = false;
                        self.jumped = false;
                        self.jump_frame = 0;
                        std::panic::resume_unwind(Box::new(CallbackJump {
                            target: f.1,
                            target_esp,
                            check_sp,
                            stack_hi,
                            depth,
                            caught: false,
                        }));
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
        let _floor_guard = crate::machine::HostStackFloorGuard::arm(self);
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
                let span = self.stack_hi32(target_esp).wrapping_sub(target_esp);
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
        // H387: arm the native host stack floor at trampoline / callback entry (restored on exit).
        let _floor_guard = crate::machine::HostStackFloorGuard::arm(self);
        let ret = self.dispatch(pc);
        self.depth = depth;
        drop(_floor_guard);
        if self.terminating {
            interrupt::on_terminated(self);
            return Cont(Context::return_from_x86, ret);
        }
        if self.escaped_attention(ret) {
            self.redirect = ret;
            self.unwinding = true;
            return Cont(Context::return_from_x86, ret);
        }
        // In a timer's callback too: a jump out of that one was escaped_attention's.
        #[cfg(all(feature = "x64", not(target_family = "wasm")))]
        if self.left_callback64() {
            self.leave_callback64(ret);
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

    /// 64-bit code left its callback by a longjmp and goes on at `to`: the functions of ours
    /// between that callback and the one the program called there return too, as cpu_loop_inner
    /// does it for 32-bit code.
    #[cfg(all(feature = "x64", not(target_family = "wasm")))]
    #[cold]
    #[inline(never)]
    fn leave_callback64(&mut self, to: u32) -> ! {
        let (target, stack_hi) = self.callback_rsp.unwrap_or_default();
        std::panic::resume_unwind(Box::new(CallbackJump {
            target: to,
            target_esp: target as u32,
            check_sp: self.cpu64.regs.rsp as u32,
            stack_hi: stack_hi as u32,
            depth: self.callback_unwind_depth,
            caught: false,
        }))
    }

    /// The ContFn for real-mode IR functions (`Module::DOS` under `TC_IR`): serve any pending
    /// timer/host interrupt request (restoring `MAX_DEPTH` so real-mode IR wrappers and IRQ
    /// handlers never deadlock on `MAX_DEPTH == 0`), run the translated real-mode function
    /// containing `cont_pc` until it exits to another function, BIOS stub, or
    /// `RETURN_FROM_X86_ADDR16`, preserving all guest flags including `DF`.
    pub fn enter_real(&mut self) -> Cont {
        let pc = self.cont_pc;
        interrupt::serve(self);
        let depth = self.depth;
        self.depth = depth.min(interrupt::max_depth().saturating_sub(1));
        let next = self.dispatch_real(pc);
        self.depth = depth;
        if interrupt::take_after_return() {
            interrupt::request();
        }
        self.indirect_real(next)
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
            let in_frame = port_ns() % 16_666_667;
            if in_frame < 1_400_000 { 0x09 } else { 0x00 } // retrace, display disabled
        }
        _ => 0xffff_ffff,
    }
}

/// Time source for `rdtsc` and `port_ns`, installed by the platform layer (nanoseconds).
static TSC: std::sync::OnceLock<fn() -> u64> = std::sync::OnceLock::new();

/// The next rdtsc reads the clock (winapi: Sleep, waits, GetMessage, clock queries).
#[inline]
pub fn tsc_resync() {
    CLOCKS.with(|c| c.calls.set(0));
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

/// This thread's clocks: the values rdtsc and port_ns returned last, and the number of calls of
/// either since the source was last read.
struct Clocks {
    calls: std::cell::Cell<u32>,
    /// In ticks of tsc_mhz().
    tsc: std::cell::Cell<u64>,
    /// In nanoseconds.
    port: std::cell::Cell<u64>,
}

thread_local! {
    static CLOCKS: Clocks = const {
        Clocks {
            calls: std::cell::Cell::new(0),
            tsc: std::cell::Cell::new(0),
            port: std::cell::Cell::new(0),
        }
    };
}

impl Clocks {
    /// The next value of `clock`, one of the two. The source is read on every 32nd call of
    /// either, for both, and on the first after a wait or a clock query (winapi calls
    /// tsc_resync); calls in between advance the value by 1. So a counter stays monotonic, a wait
    /// between two reads (calibrating cycles per second against Sleep or QueryPerformanceCounter)
    /// is measured exactly, a wait on a port's clock passes on the other too, and straight-line
    /// code sees time pass slowly. Programs read the TSC constantly (UE1 brackets every stat-timed
    /// scope with it), and in a browser each clock read is a call out to performance.now(): ~6% of
    /// a Deus Ex frame.
    #[inline]
    fn next(&self, clock: impl Fn(&Clocks) -> &std::cell::Cell<u64>) -> u64 {
        let n = self.calls.get();
        if n % 32 == 0 {
            self.read_source();
        }
        self.calls.set(n.wrapping_add(1));
        let t = clock(self).get().wrapping_add(1);
        clock(self).set(t);
        t
    }

    #[cold]
    #[inline(never)]
    fn read_source(&self) {
        if !TSC_FROZEN.load(std::sync::atomic::Ordering::Relaxed) {
            self.advance_to(source_ns(), tsc_mhz());
        }
    }

    /// Each clock's next value is the time `ns`, if that is past what it returned last.
    fn advance_to(&self, ns: u64, mhz: u32) {
        let up_to = |clock: &std::cell::Cell<u64>, t: u64| {
            clock.set(clock.get().max(t.saturating_sub(1)));
        };
        up_to(&self.tsc, ticks(ns, mhz));
        up_to(&self.port, ns);
    }
}

/// The platform's time in nanoseconds; 0 before it is installed.
#[inline]
fn source_ns() -> u64 {
    TSC.get().map_or(0, |f| f())
}

/// The rate rdtsc counts at, in MHz. winapi sets it from the program (cpu_info.rs); DOS
/// programs and tests have 1000.
static TSC_MHZ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1000);

/// Set the processor's speed: once, before the program's code runs.
pub fn set_tsc_mhz(mhz: u32) {
    TSC_MHZ.store(mhz, std::sync::atomic::Ordering::Relaxed);
}

/// The processor's speed: what rdtsc counts at, and what winapi reports.
#[inline]
pub fn tsc_mhz() -> u32 {
    TSC_MHZ.load(std::sync::atomic::Ordering::Relaxed)
}

/// `ns` nanoseconds in ticks of a `mhz` MHz counter, rounded down. (In two parts: `ns * mhz`
/// passes 64 bits after 71 days at 3000 MHz, this after 194 years.)
#[inline]
fn ticks(ns: u64, mhz: u32) -> u64 {
    let mhz = u64::from(mhz);
    (ns / 1000)
        .saturating_mul(mhz)
        .saturating_add(ns % 1000 * mhz / 1000)
}

/// `ns` nanoseconds in cycles of the processor the program sees (tsc_mhz).
pub fn cycles(ns: u64) -> u64 {
    ticks(ns, tsc_mhz())
}

/// `ticks` of a `mhz` MHz counter in nanoseconds, rounded down.
fn nanoseconds(ticks: u64, mhz: u32) -> u64 {
    let mhz = u64::from(mhz.max(1));
    (ticks / mhz)
        .saturating_mul(1000)
        .saturating_add(ticks % mhz * 1000 / mhz)
}

/// The time stamp counter.
#[inline]
pub fn rdtsc() -> u64 {
    CLOCKS.with(|c| c.next(|c| &c.tsc))
}

/// The time in nanoseconds for the emulated ports, whatever rate rdtsc counts at. It goes on
/// between two reads of the source as rdtsc does: a program that polls a port on a clock that
/// stands still (THESEUS_VCLOCK, set_tsc_frozen) sees it change.
#[inline]
fn port_ns() -> u64 {
    CLOCKS.with(|c| c.next(|c| &c.port))
}

/// This thread's rdtsc state (calls since the last clock read, the ticks returned last): saved
/// with a replay corpus entry and restored before it runs (winapi replay.rs), so frozen-clock
/// reads give the values they gave when it was captured.
pub fn tsc_state() -> (u32, u64) {
    CLOCKS.with(|c| (c.calls.get(), c.tsc.get()))
}

/// (The ports' clock starts at the same moment, so it too repeats from run to run.)
pub fn set_tsc_state(v: (u32, u64)) {
    CLOCKS.with(|c| {
        c.calls.set(v.0);
        c.tsc.set(v.1);
        c.port.set(nanoseconds(v.1, tsc_mhz()));
    });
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
mod tests_clock;
#[cfg(test)]
mod tests_read_low;
#[cfg(test)]
mod tests_refused;

#[cfg(test)]
mod tests_escaped_attention {
    use super::*;
    use crate::exit_kind::{EXIT_JUMP, pack};
    use crate::interrupt::{ATTN_TIMER, serve_attention_with};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// H59: 32-bit `escaped_attention` uses the TEB `[StackLimit, StackBase]` / `stack_top` bounds
    /// of the stack the callback started on rather than a hardcoded 4 MB window:
    /// - a `longjmp` > 4 MB above `target_esp` on the same 8 MB stack IS detected,
    /// - a stack switch inside the callback to another stack above `StackBase` (even within 4 MB)
    ///   or below `StackLimit` is NOT falsely cut short,
    /// - a callback started on a fiber stack outside TEB uses `stack_top`, not TEB `StackBase`.
    #[test]
    fn escaped_attention_uses_stack_bounds_32() {
        let mut ctx = test_context();
        const TEB: u32 = 0x2000;
        const LIMIT: u32 = 0x10_0000;
        const BASE: u32 = 0x90_0000; // 8 MB stack (> 4 MB)
        const TARGET_ESP: u32 = 0x20_0000;
        ctx.cpu.regs.fs_base = TEB;
        ctx.memory.write::<u32>(TEB + 0x04, BASE);
        ctx.memory.write::<u32>(TEB + 0x08, LIMIT);

        // Callback on TEB stack: upper bound is TEB StackBase (0x90_0000).
        let hi = ctx.stack_hi32(TARGET_ESP);
        assert_eq!(hi, BASE);
        ctx.attention_esp = Some((TARGET_ESP, hi));

        // Normal inner frame below target_esp: not escaped.
        ctx.cpu.regs.esp = TARGET_ESP - 0x100;
        assert!(!ctx.escaped_attention(0x401000));

        // Stack switch to another stack BELOW StackLimit: not escaped.
        ctx.cpu.regs.esp = LIMIT - 0x4000;
        assert!(!ctx.escaped_attention(0x401000));

        // Stack switch to another stack ABOVE StackBase (even though < 4 MB above target_esp):
        // previously falsely cut short by the 4 MB window!
        ctx.cpu.regs.esp = BASE + 0x1000;
        assert!(!ctx.escaped_attention(0x401000));

        // Jump to exact target_esp or 6 MB above target_esp (> 4 MB, still <= StackBase): escaped.
        ctx.cpu.regs.esp = TARGET_ESP;
        assert!(ctx.escaped_attention(0x401000));
        ctx.cpu.regs.esp = TARGET_ESP + (6 << 20);
        assert!(ctx.escaped_attention(0x401000));
        // Normal trampoline return marker never counts as escaped.
        assert!(!ctx.escaped_attention(RETURN_FROM_X86_ADDR32));

        // Callback started on a fiber stack outside TEB: uses `stack_top`, not TEB StackBase.
        ctx.stack_top = 0x08_0000;
        let fiber_target = 0x07_0000;
        let fiber_hi = ctx.stack_hi32(fiber_target);
        assert_eq!(fiber_hi, 0x08_0000);
        ctx.attention_esp = Some((fiber_target, fiber_hi));
        ctx.cpu.regs.esp = 0x07_8000;
        assert!(ctx.escaped_attention(0x401000));
        // Switching to another stack at 0x09_0000 (> fiber stack_top) is not escaped.
        ctx.cpu.regs.esp = 0x09_0000;
        assert!(!ctx.escaped_attention(0x401000));
    }

    /// H59: end-to-end 32-bit callback inside `serve_attention_with` that switches to an alternate
    /// stack above `StackBase` (within 4 MB of `target_esp`) and below `StackLimit`, runs work
    /// there, and switches back before returning cleanly — must NOT be cut short.
    #[test]
    fn attention_callback_stack_switch_above_and_below_completes_32() {
        static SWITCH_STEPS: AtomicU32 = AtomicU32::new(0);
        SWITCH_STEPS.store(0, Ordering::Relaxed);

        const TEB: u32 = 0x1000;
        const LIMIT: u32 = 0x4000;
        const BASE: u32 = 0x6000;
        const OTHER_ABOVE: u32 = 0x8000; // > BASE, within 4 MB of target_esp
        const OTHER_BELOW: u32 = 0x2800; // < LIMIT
        const CB_START: u32 = 0x40_1000;
        const CB_ON_ABOVE: u32 = 0x40_1010;
        const CB_ON_BELOW: u32 = 0x40_1020;

        static SAVED_ESP: AtomicU32 = AtomicU32::new(0);
        fn cb_start(ctx: &mut Context) -> Cont {
            SAVED_ESP.store(ctx.cpu.regs.esp, Ordering::Relaxed);
            ctx.cpu.regs.esp = OTHER_ABOVE;
            Cont(cb_on_above, CB_ON_ABOVE)
        }
        fn cb_on_above(ctx: &mut Context) -> Cont {
            SWITCH_STEPS.fetch_add(1, Ordering::Relaxed);
            ctx.cpu.regs.esp = OTHER_BELOW;
            Cont(cb_on_below, CB_ON_BELOW)
        }
        fn cb_on_below(ctx: &mut Context) -> Cont {
            SWITCH_STEPS.fetch_add(1, Ordering::Relaxed);
            ctx.cpu.regs.esp = SAVED_ESP.load(Ordering::Relaxed);
            let ret = ctx.pop32();
            ctx.indirect32(ret)
        }
        fn on_timer(ctx: &mut Context) {
            ctx.call32_x86(Cont(cb_start, CB_START), Vec::new());
        }

        let mut ctx = test_context();
        ctx.cpu.regs.fs_base = TEB;
        ctx.memory.write::<u32>(TEB + 0x04, BASE);
        ctx.memory.write::<u32>(TEB + 0x08, LIMIT);
        ctx.cpu.regs.esp = 0x5000;
        ctx.blocks = CodeMap::made(&[(RETURN_FROM_X86_ADDR32, Context::return_from_x86 as ContFn)]);
        ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);

        let w = serve_attention_with(&mut ctx, 0x40_0500, Some(on_timer), None, None, None);
        assert_eq!(w, 0, "stack-switching callback must return normally");
        assert_eq!(SWITCH_STEPS.load(Ordering::Relaxed), 2);
        assert_eq!(ctx.attention_esp, None);
    }

    /// What a builtin keeps below its esp survives a callback into 64-bit code, whose frame goes
    /// below it; esp and rsp are the caller's again afterwards.
    #[cfg(feature = "x64")]
    #[test]
    fn scratch_below_esp_survives_64bit_callback() {
        const SCRATCH: u64 = 0x1122_3344_5566_7788;
        fn callback(ctx: &mut Context) -> Cont {
            let rsp = ctx.cpu64.regs.rsp;
            assert_eq!(
                rsp & 15,
                8,
                "aligned before the call pushed its return address"
            );
            // The arguments' home and everything below belong to the callback.
            for at in (0x4000..rsp).step_by(8).chain((1..5).map(|i| rsp + 8 * i)) {
                ctx.memory.write::<u64>(at as u32, u64::MAX);
            }
            let ret = ctx.memory.read::<u64>(rsp as u32) as u32;
            ctx.cpu64.regs.rsp = rsp + 8;
            Cont(Context::return_from_x86, ret)
        }
        fn builtin(ctx: &mut Context) -> Cont {
            let esp = ctx.cpu.regs.esp;
            assert_eq!(u64::from(esp), ctx.cpu64.regs.rsp);
            ctx.cpu.regs.esp = esp - 0x20;
            ctx.memory.write::<u64>(esp - 0x20, SCRATCH);
            ctx.memory.write::<u64>(esp - 8, SCRATCH);
            ctx.call_x64(Cont(callback, 0x40_1000), &[1, 2]);
            assert_eq!(ctx.memory.read::<u64>(esp - 0x20), SCRATCH);
            assert_eq!(ctx.memory.read::<u64>(esp - 8), SCRATCH);
            ctx.cpu64.regs.rsp += 8;
            Cont(Context::return_from_x86, RETURN_FROM_X86_ADDR32)
        }
        let mut ctx = test_context();
        ctx.cpu.long_mode = true;
        ctx.cpu64.regs.rsp = 0x5000;
        ctx.cpu.regs.esp = 0x5800; // a builtin's further up
        ctx.call_builtin64(0x40_0500, builtin);
        assert_eq!(ctx.cpu64.regs.rsp, 0x5000);
        assert_eq!(ctx.cpu.regs.esp, 0x5800);
    }

    /// The bounds of the 64-bit stack a callback runs on: a longjmp up the thread's stack leaves
    /// the callback, a switch from a stack the program made itself to the thread's doesn't.
    #[cfg(feature = "x64")]
    #[test]
    fn left_callback64_is_a_jump_on_the_same_stack() {
        const TEB64: u32 = 0x1000;
        static LEFT: AtomicU32 = AtomicU32::new(0);
        fn cb(ctx: &mut Context) -> Cont {
            let rsp = ctx.cpu64.regs.rsp;
            assert!(!ctx.left_callback64(), "at the callback's entry");
            ctx.cpu64.regs.rsp = 0x5f00; // the thread's stack, above both callbacks
            LEFT.store(u32::from(ctx.left_callback64()), Ordering::Relaxed);
            ctx.callback_unwind_depth = 0;
            assert!(!ctx.left_callback64(), "nothing would catch it");
            ctx.callback_unwind_depth = 1;
            let ret = ctx.memory.read::<u64>(rsp as u32) as u32;
            ctx.cpu64.regs.rsp = rsp + 8;
            assert!(!ctx.left_callback64(), "at the return");
            Cont(Context::return_from_x86, ret)
        }
        let mut ctx = test_context();
        ctx.cpu.long_mode = true;
        ctx.callback_unwind_depth = 1;
        ctx.cpu64.regs.gs_base = u64::from(TEB64);
        ctx.memory.write::<u64>(TEB64 + 0x08, 0x6000); // StackBase
        ctx.memory.write::<u64>(TEB64 + 0x10, 0x4000); // StackLimit
        ctx.stack_top64 = 0x5fe0; // the thread's entry
        for (rsp, left) in [(0x3000, 0), (0x5000, 1)] {
            ctx.cpu64.regs.rsp = rsp;
            ctx.call_x64(Cont(cb, 0x40_1000), &[]);
            assert_eq!(LEFT.load(Ordering::Relaxed), left, "from {rsp:#x}");
            assert_eq!(ctx.callback_rsp, None);
        }
    }

    /// H59: 64-bit callbacks (`call_x64`) inside `serve_attention_with` detect `longjmp` escapes
    /// within the TEB64 stack bounds (even > 4 MB above `target_rsp`) and do NOT cut short a
    /// callback that switches to another stack above `StackBase` or below `StackLimit`.
    #[cfg(feature = "x64")]
    #[test]
    fn escaped_attention_covers_64bit_callbacks() {
        const TEB64: u32 = 0x1000;
        const LIMIT: u64 = 0x4000;
        const BASE: u64 = 0x6000;
        const OTHER_ABOVE: u64 = 0x8000;
        const OTHER_BELOW: u64 = 0x2800;
        const TARGET_PC: u32 = 0x40_2000;

        static STEPS64: AtomicU32 = AtomicU32::new(0);
        static SAVED_RSP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

        // Part 1: stack switch above StackBase and below StackLimit inside a 64-bit callback.
        fn cb64_switch(ctx: &mut Context) -> Cont {
            SAVED_RSP.store(ctx.cpu64.regs.rsp, Ordering::Relaxed);
            ctx.cpu64.regs.rsp = OTHER_ABOVE;
            Cont(cb64_on_above, 0x40_1010)
        }
        fn cb64_on_above(ctx: &mut Context) -> Cont {
            STEPS64.fetch_add(1, Ordering::Relaxed);
            ctx.cpu64.regs.rsp = OTHER_BELOW;
            Cont(cb64_on_below, 0x40_1020)
        }
        fn cb64_on_below(ctx: &mut Context) -> Cont {
            STEPS64.fetch_add(1, Ordering::Relaxed);
            let rsp = SAVED_RSP.load(Ordering::Relaxed);
            let ret = ctx.memory.read::<u64>(rsp as u32) as u32;
            ctx.cpu64.regs.rsp = rsp + 8;
            Cont(Context::return_from_x86, ret)
        }
        fn on_timer_switch64(ctx: &mut Context) {
            ctx.call_x64(Cont(cb64_switch, 0x40_1000), &[]);
        }

        // Part 2: longjmp to an outer frame on the TEB64 stack.
        fn cb64_longjmp(ctx: &mut Context) -> Cont {
            ctx.cpu64.regs.rsp = 0x5800; // above target_rsp (~0x5000), <= BASE (0x6000)
            ctx.cpu64.regs.rax = 0xdead_beef;
            Cont(cb64_never_reached, TARGET_PC)
        }
        fn cb64_never_reached(_ctx: &mut Context) -> Cont {
            panic!("longjmp target must not execute nested inside attention callback");
        }
        fn on_timer_longjmp64(ctx: &mut Context) {
            ctx.call_x64(Cont(cb64_longjmp, 0x40_1000), &[]);
        }

        let mut ctx = test_context();
        ctx.cpu.long_mode = true;
        ctx.cpu64.regs.gs_base = TEB64 as u64;
        ctx.memory.write::<u64>(TEB64 + 0x08, BASE);
        ctx.memory.write::<u64>(TEB64 + 0x10, LIMIT);
        ctx.cpu64.regs.rsp = 0x5000;

        STEPS64.store(0, Ordering::Relaxed);
        ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
        let w = serve_attention_with(
            &mut ctx,
            0x40_0500,
            Some(on_timer_switch64),
            None,
            None,
            None,
        );
        assert_eq!(w, 0, "64-bit stack-switching callback must return normally");
        assert_eq!(STEPS64.load(Ordering::Relaxed), 2);
        assert_eq!(ctx.attention_rsp, None);

        ctx.cpu64.regs.rsp = 0x5000;
        ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
        let w = serve_attention_with(
            &mut ctx,
            0x40_0500,
            Some(on_timer_longjmp64),
            None,
            None,
            None,
        );
        assert_eq!(w, pack(EXIT_JUMP, TARGET_PC));
        assert_eq!(ctx.cpu64.regs.rsp, 0x5800);
        assert_eq!(ctx.cpu64.regs.rax, 0xdead_beef);
        assert_eq!(ctx.attention_rsp, None);
    }
}
