//! tc IR mode's host side (deusex-web traces/jit-NOTES.md, "tc IR v1"): a translated function
//! tc lowered into the JIT's region IR and compiled by its LLVM back end is an
//! `extern "C-unwind" fn t_X(st, mem, entry) -> u64`, where `st` is the thread's `CPU` itself (the
//! GPRs, then the flags word at offset 52, as the IR's state struct lays them out) and `mem`
//! the guest memory's base. Its `FuncFn` (f_X, generated Rust) calls `enter`; calls between
//! functions go through the C entries (`shim`, `tcir_dispatch`) on the same `st`: the state is
//! never copied.

use crate::{Context, FuncFn, machine::CPU};

/// The exit kinds (exit_kind.rs) that reach the runtime from tc code. Never the others:
/// EXIT_FLOW (tc functions have no fallbacks: llvm.rs tc_check), EXIT_CALL (the compiled code
/// makes its calls itself), EXIT_TRAP (llvm.rs turns it into the `tcir_trap` call), EXIT_CHUNK
/// (llvm.rs's own) and EXIT_POLL, EXIT_SMC, EXIT_NOTE, EXIT_MODE (the JIT's regions only).
/// EXIT_UNWIND: a call in compiled code returned elsewhere, or a divide error's handler went
/// elsewhere: EXIT_RET, and the Context unwinding.
/// EXIT_KEPT: EXIT_RET for the runtime (what it adds is for a compiled caller).
use crate::exit_kind::{
    EXIT_ENTRY, EXIT_GAP, EXIT_GUARD, EXIT_JUMP, EXIT_KEPT, EXIT_NEXT, EXIT_RET, EXIT_TERMINATE,
    EXIT_TRAP, EXIT_UNWIND,
};

// The IR's state struct: eax..ebp at 0 (Regs), the flags word at 52 (ir::S_FLAGS).
const _: () = assert!(std::mem::offset_of!(CPU, regs) == 0);
const _: () = assert!(std::mem::offset_of!(CPU, flags) == 52);
// fs_base at 44 (ir::S_FS): `fs:` operands in IR-compiled code read it from the CPU.
const _: () =
    assert!(std::mem::offset_of!(CPU, regs) + std::mem::offset_of!(crate::Regs, fs_base) == 44);
const _: () = assert!(std::mem::size_of::<crate::Flags>() == 4);
// The segment registers (jit ir::TC_SREGS): u16s cs, ds, es, fs, gs, ss from offset 32.
const _: () = {
    use crate::Regs;
    use std::mem::offset_of;
    let r = offset_of!(CPU, regs);
    assert!(r + offset_of!(Regs, cs) == 32 && r + offset_of!(Regs, ds) == 34);
    assert!(r + offset_of!(Regs, es) == 36 && r + offset_of!(Regs, fs) == 38);
    assert!(r + offset_of!(Regs, gs) == 40 && r + offset_of!(Regs, ss) == 42);
};

// The x87 state the compiled code copies between the CPU and its own locals (theseus-jit
// llvm.rs TC_FPU_*): st[0..8] as f64 bits at 56, st_top's low 32 bits at 120, on every target;
// the condition codes and control word (both u16) follow the pointer-sized st_top.
// The control word is at 130 on 64-bit targets and 126 on wasm32 (issue 2427).
const _: () = {
    use crate::fpu::FPU;
    use std::mem::offset_of;
    assert!(offset_of!(CPU, fpu) + offset_of!(FPU, st) == 56);
    assert!(offset_of!(CPU, fpu) + offset_of!(FPU, st_top) == 120);
    assert!(cfg!(target_endian = "little"));
    assert!(offset_of!(FPU, st_top) + std::mem::size_of::<usize>() == offset_of!(FPU, cc));
    assert!(offset_of!(FPU, cc) + 2 == offset_of!(FPU, control));
};

/// Control word offset for compatibility with previously translated modules.
/// New modules derive this from the target pointer size.
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static tcir_fpu_cw_off: u64 =
    (std::mem::offset_of!(CPU, fpu) + std::mem::offset_of!(crate::fpu::FPU, control)) as u64;

/// The offset of `Context::cpu64.xmm` from `Context::cpu`: the compiled code's xmm0-7, which it
/// copies into its own locals at entry and after calls and back before calls and exits
/// (theseus-jit llvm.rs). Only programs with 32-bit SSE translated (tc --sse, the x64 feature)
/// have functions that read it.
#[cfg(feature = "x64")]
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static tcir_xmm_off: u64 = (std::mem::offset_of!(Context, cpu64)
    + std::mem::offset_of!(crate::machine::Cpu64, xmm)
    - std::mem::offset_of!(Context, cpu)) as u64;

/// The offset of `CPU::mmx` from `Context::cpu` and the distance between its registers (an
/// M64 is a u64 natively, a v128 on wasm with the value in its low 8 bytes, runtime
/// ops/mmx.rs): the compiled code's mm0-7, copied as xmm0-7 are (theseus-jit llvm.rs).
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static tcir_mmx_off: u64 = std::mem::offset_of!(CPU, mmx) as u64;
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static tcir_mmx_stride: u64 = std::mem::size_of::<crate::M64>() as u64;
const _: () = {
    use crate::MMX;
    use std::mem::{offset_of, size_of};
    assert!(offset_of!(MMX, mm1) == size_of::<crate::M64>());
    assert!(offset_of!(MMX, mm7) == 7 * size_of::<crate::M64>());
};

/// Signed byte offset of `Context::func_cache` from `Context::cpu` (which compiled code
/// receives as `%st`): lets the shared x86-64 `@tr_via` stub probe `func_cache` directly in
/// register ABI without spilling guest registers to `%st`.
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
pub static tcir_func_cache_off: i64 = (std::mem::offset_of!(Context, func_cache) as i64)
    - (std::mem::offset_of!(Context, cpu) as i64);

/// A compiled function: (st, mem, entry) -> (exit kind << 32) | pc.
///
/// `C-unwind`, as are the C entries (`tcc_X`, `tcir_dispatch`): a panic below compiled code
/// unwinds through its frames (no `nounwind`, so llc gives them unwind tables) to the thread's
/// handler instead of aborting the process (issue 2429).
pub type TFn = unsafe extern "C-unwind" fn(*mut u8, *mut u8, u32) -> u64;

#[inline(always)]
fn cpu_ptr(ctx: &mut Context) -> *mut u8 {
    // Derived from the whole Context, so that the C entries may reach all of it back.
    unsafe { (ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) }
}

/// The Context whose `cpu` is at `st`.
///
/// # Safety
/// `st` came from `cpu_ptr`, and the Context is not otherwise in use meanwhile.
#[inline(always)]
pub(crate) unsafe fn ctx_of<'a>(st: *mut u8) -> &'a mut Context {
    unsafe { &mut *(st.sub(std::mem::offset_of!(Context, cpu)) as *mut Context) }
}

/// How many further translated calls can enter without a trampoline exit.
/// A pending interrupt sets the bound to zero. An inlined return-only call checks the same
/// two words itself: the depth at `exit_kind::DEPTH_OFF` from `st`, and the bound, which the
/// IR loads directly from interrupt.rs's tcir_max_depth.
///
/// # Safety
/// As for `ctx_of`, the CPU belongs to the currently executing Context.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tcir_recursion_room(st: *mut u8) -> u32 {
    crate::interrupt::max_depth().saturating_sub(unsafe { ctx_of(st) }.depth)
}

/// Call the real entry after materializing `skipped` tail-recursive frames.
/// Its depth check and any unwind must see the original logical call stack.
///
/// # Safety
/// As for `ctx_of`. The caller checked `skipped` against `tcir_recursion_room`
/// and `callee` is the translated target's C entry.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_call_skipped(
    st: *mut u8,
    entry: u32,
    skipped: u32,
    callee: unsafe extern "C-unwind" fn(*mut u8, u32) -> u32,
) -> u32 {
    let ctx = unsafe { ctx_of(st) };
    if skipped == 0 {
        return unsafe { callee(st, entry) };
    }
    struct Restore(*mut u8, u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            // SAFETY: the callee has returned or unwound past its Context borrow.
            unsafe { ctx_of(self.0) }.depth = self.1;
        }
    }
    let _restore = Restore(st, ctx.depth);
    ctx.depth += skipped;
    unsafe { callee(st, entry) }
}

/// A guarded inline body can execute a nested call. Materialize its
/// skipped frame for the duration of that call. On a redirected return
/// the inlined wrapper would have processed EXIT_UNWIND in `enter`, even
/// if the redirect happens to be its caller's continuation.
///
/// # Safety
/// As for `tcir_call_skipped` with one skipped frame.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_call_nested(
    st: *mut u8,
    entry: u32,
    next: u32,
    callee: unsafe extern "C-unwind" fn(*mut u8, u32) -> u32,
) -> u32 {
    let pc = unsafe { tcir_call_skipped(st, entry, 1, callee) };
    if pc != next {
        unsafe { ctx_of(st) }.unwinding = true;
    }
    pc
}

/// A tc function whose primary entry has only return exits and cannot
/// observe Context depth (the translator's `tc_return_leaf` proof). Keep
/// the trampoline check for every entry. On the primary path the wrapper's
/// balanced depth changes cancel and the low half is always the RET address.
#[inline(always)]
pub fn call_leaf(ctx: &mut Context, entry: u32, func: u32, t: TFn) -> u32 {
    if ctx.depth >= crate::interrupt::max_depth() {
        return entry;
    }
    if entry != func {
        return call_leaf_side(ctx, entry, func, t);
    }
    ctx.cpu.flags = crate::Flags::empty();
    let mem = ctx.memory.base_ptr();
    let result = unsafe { t(cpu_ptr(ctx), mem, entry) };
    if (result >> 32) as u32 == EXIT_RET {
        return result as u32;
    }
    let (kind, pc) = crate::exit_kind::unpack(result);
    assert!(kind == EXIT_KEPT, "non-RET exit from tc leaf");
    pc
}

/// A side entry can have live flags, and leave in any way (`enter`).
#[cold]
#[inline(never)]
fn call_leaf_side(ctx: &mut Context, entry: u32, func: u32, t: TFn) -> u32 {
    ctx.depth += 1;
    let pc = enter(ctx, entry, func, t);
    ctx.depth -= 1;
    pc
}

/// Run compiled function `t` (the one at `func`) from `entry`, with a translated function's
/// contract: returns the address its `ret` returned to. The function reads no flags of its
/// caller's (`enter_with_flags` is for one that does): at its own entry they are empty, so that
/// no old direction flag is left in the state. At the others it goes on in the middle of the
/// function (a jump from another part of a split one, or from an interpreter step), and the
/// flags are the Context's, the direction flag too: `rep movs` can come after a `std` there.
#[inline(always)]
pub fn enter(ctx: &mut Context, entry: u32, func: u32, t: TFn) -> u32 {
    if entry == func {
        ctx.cpu.flags = crate::Flags::empty();
    }
    run(ctx, entry, func, t)
}

/// `enter` for a function whose own entry keeps the caller's arithmetic flags too, as the CPU
/// does: one that reads them or hands them on (tc callflags.rs). The direction flag is clear
/// there, as Windows' calling convention requires.
#[inline(always)]
pub fn enter_with_flags(ctx: &mut Context, entry: u32, func: u32, t: TFn) -> u32 {
    if entry == func {
        ctx.cpu.flags.remove(crate::Flags::DF);
    }
    run(ctx, entry, func, t)
}

/// `enter` for a flat DOS function (tc's `WindowsModule::flat_dos`): keeps all of the caller's
/// flags, including `DF`, at both the function's own entry and middle entries (matching hardware
/// x86, where DOS assembly routines pass `DF = 1` across calls and returns).
#[inline(always)]
pub fn enter_dos(ctx: &mut Context, entry: u32, func: u32, t: TFn) -> u32 {
    run(ctx, entry, func, t)
}

#[inline(always)]
fn run(ctx: &mut Context, entry: u32, func: u32, t: TFn) -> u32 {
    #[cfg(not(target_family = "wasm"))]
    struct JumpDepthGuard(*mut u32, *mut u32, u32, u32);
    #[cfg(not(target_family = "wasm"))]
    impl Drop for JumpDepthGuard {
        #[inline(always)]
        fn drop(&mut self) {
            unsafe {
                *self.0 = self.2;
                *self.1 = self.3;
            }
        }
    }
    #[cfg(not(target_family = "wasm"))]
    let _guard = {
        let saved_jump_depth = ctx.jump_depth;
        let saved_jump_esp = ctx.jump_depth_esp;
        JumpDepthGuard(
            &raw mut ctx.jump_depth,
            &raw mut ctx.jump_depth_esp,
            saved_jump_depth,
            saved_jump_esp,
        )
    };
    let mem = ctx.memory.base_ptr();
    let st = cpu_ptr(ctx);
    let r = unsafe { t(st, mem, entry) };
    // Keep the normal RET in each entry stub. The other exits share
    // the dispatcher and its diagnostic paths across the whole image.
    if (r >> 32) as u32 == EXIT_RET {
        return r as u32;
    }
    finish(ctx, func, r)
}

/// Shared Rust entry for register-form IR bodies (`IrBodies`): checks call depth, clears flags
/// per the entry's rule (`IR_FLAGS_*`), invokes the shared LLVM adapter `tcir_enter(st, mem,
/// entry, body)`, and handles non-RET exits. Replaces per-function `f_X` wrappers on x86-64.
///
/// # Safety
/// `body` and `enter` must be a matching pair from a `CodeMap` built by `tc`.
#[inline(never)]
pub(crate) unsafe fn enter_body(
    ctx: &mut Context,
    entry: u32,
    body: *const u8,
    flags: u8,
    enter: crate::codemap::EnterFn,
) -> u32 {
    if ctx.depth >= crate::interrupt::max_depth() {
        return entry;
    }
    match flags {
        crate::codemap::IR_FLAGS_CLEAR => ctx.cpu.flags = crate::Flags::empty(),
        crate::codemap::IR_FLAGS_CLEAR_DF => ctx.cpu.flags.remove(crate::Flags::DF),
        _ => {}
    }
    let expect_zero = flags != crate::codemap::IR_FLAGS_KEEP;
    let entry_ret = if expect_zero {
        ctx.memory.read::<u32>(ctx.cpu.regs.esp)
    } else {
        0
    };
    #[cfg(not(target_family = "wasm"))]
    struct EnterGuard(*mut u32, *mut u32, *mut u32, u32, u32, u32);
    #[cfg(not(target_family = "wasm"))]
    impl Drop for EnterGuard {
        #[inline(always)]
        fn drop(&mut self) {
            unsafe {
                *self.0 = self.3;
                *self.1 = self.4;
                *self.2 = self.5;
            }
        }
    }
    let saved_depth = ctx.depth;
    let saved_jump_depth = ctx.jump_depth;
    let saved_jump_esp = ctx.jump_depth_esp;
    ctx.depth = saved_depth + 1;
    #[cfg(not(target_family = "wasm"))]
    let _guard = EnterGuard(
        &raw mut ctx.depth,
        &raw mut ctx.jump_depth,
        &raw mut ctx.jump_depth_esp,
        saved_depth,
        saved_jump_depth,
        saved_jump_esp,
    );
    let mem = ctx.memory.base_ptr();
    let st = cpu_ptr(ctx);
    let r = unsafe { enter(st, mem, entry, body) };
    let r = if expect_zero && r == 0 {
        u64::from(entry_ret)
    } else {
        r
    };
    let ret = if (r >> 32) as u32 == EXIT_RET {
        r as u32
    } else {
        finish(ctx, entry, r)
    };
    #[cfg(target_family = "wasm")]
    {
        ctx.depth = saved_depth;
        ctx.jump_depth = saved_jump_depth;
        ctx.jump_depth_esp = saved_jump_esp;
    }
    ret
}

#[test]
fn translated_exit_kinds() {
    use crate::Flags;
    use crate::exit_kind::{self, pack};
    use crate::machine::{FuncCacheSlot, Target, func_slot};

    // `call_leaf` reads the process-wide bound on nested calls (interrupt::max_depth), which
    // an interpreter test holds at 0 from its interrupt request until it is served: a leaf
    // called then is refused and its wrapper returns the entry. Take turns with those tests.
    let _serial = crate::interp::tests::serial();
    const PC: u32 = 0xfedc_ba98;
    unsafe extern "C-unwind" fn body(st: *mut u8, _: *mut u8, _: u32) -> u64 {
        let ctx = unsafe { ctx_of(st) };
        pack(ctx.cpu.regs.eax, PC)
    }
    fn tail(ctx: &mut Context, entry: u32) -> u32 {
        assert_eq!(ctx.depth, 7);
        entry + 4
    }
    // An ordinary return is the bare address: what a caller compares with one constant.
    assert_eq!(pack(EXIT_RET, PC), PC as u64);
    assert_eq!(exit_kind::unpack(PC as u64), (EXIT_RET, PC));
    let mut ctx = crate::test_context();
    ctx.depth = 7;
    ctx.func_cache[func_slot(PC)] = FuncCacheSlot::from_pair(PC, Some(Target::Func(tail, PC)));
    // Every kind there is: what `enter` does with the ones tc code may return, and that it
    // refuses each of the others by number. (EXIT_GAP and EXIT_GUARD run the interpreter:
    // theseus-jit tests_tcexec.rs tc_ir_gap_returns.)
    let mut seen = 0;
    for (entry, flags) in [(0x1000, Flags::empty()), (0x1010, Flags::DF | Flags::CF)] {
        for (kind, name) in exit_kind::ALL {
            let next = match kind {
                EXIT_RET | EXIT_UNWIND | EXIT_KEPT | EXIT_TERMINATE => Some(PC),
                EXIT_NEXT | EXIT_JUMP => Some(PC + 4),
                EXIT_GAP | EXIT_GUARD => continue,
                _ => None,
            };
            ctx.cpu.flags = Flags::DF | Flags::CF;
            ctx.unwinding = false;
            ctx.cpu.regs.eax = kind;
            seen += 1;
            let Some(next) = next else {
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    enter(&mut ctx, entry, 0x1000, body)
                }));
                let msg = match r {
                    Ok(pc) => panic!("{name}: accepted, went on at {pc:#x}"),
                    Err(p) => *p.downcast::<String>().unwrap(),
                };
                let kind = format!("exit kind {kind}");
                let names = msg.contains("0x1000") && msg.contains("0xfedcba98");
                assert!(msg.contains(&kind) && names, "{name}: {msg}");
                continue;
            };
            assert_eq!(enter(&mut ctx, entry, 0x1000, body), next, "{name}");
            assert_eq!(ctx.cpu.flags, flags, "{name}");
            assert_eq!(
                ctx.unwinding,
                kind == EXIT_UNWIND || kind == EXIT_TERMINATE,
                "{name}"
            );
            ctx.terminating = false;
            assert_eq!(ctx.depth, 7, "{name}");
        }
    }
    assert_eq!(seen, 2 * (exit_kind::ALL.len() - 2));
    // A leaf's wrapper takes either return and nothing else.
    ctx.depth = 0;
    for (kind, name) in exit_kind::ALL {
        ctx.cpu.regs.eax = kind;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            call_leaf(&mut ctx, 0x1000, 0x1000, body)
        }));
        match kind {
            EXIT_RET | EXIT_KEPT => assert_eq!(r.ok(), Some(PC), "{name}"),
            _ => assert!(r.is_err(), "{name}: a leaf's wrapper accepted it"),
        }
    }
    // Shared `enter_body` honors depth refusal, flag modes, and all exit kinds.
    unsafe extern "C-unwind" fn shared_body(
        st: *mut u8,
        _: *mut u8,
        entry: u32,
        body: *const u8,
    ) -> u64 {
        let ctx = unsafe { ctx_of(st) };
        ctx.cpu.regs.ebx = body as usize as u32 ^ entry;
        pack(ctx.cpu.regs.eax, PC)
    }
    let sentinel = 0x1234usize as *const u8;
    for (mode, want_flags) in [
        (crate::codemap::IR_FLAGS_CLEAR, Flags::empty()),
        (crate::codemap::IR_FLAGS_CLEAR_DF, Flags::CF),
        (crate::codemap::IR_FLAGS_KEEP, Flags::DF | Flags::CF),
    ] {
        ctx.depth = 7;
        ctx.unwinding = false;
        ctx.cpu.flags = Flags::DF | Flags::CF;
        ctx.cpu.regs.eax = EXIT_RET;
        assert_eq!(
            unsafe { enter_body(&mut ctx, 0x1000, sentinel, mode, shared_body) },
            PC
        );
        assert_eq!(ctx.cpu.flags, want_flags);
        assert_eq!(ctx.cpu.regs.ebx, 0x1234 ^ 0x1000);
        assert_eq!(ctx.depth, 7);
    }
    // Refused at depth bound: returns entry without touching flags or invoking body.
    ctx.depth = crate::interrupt::max_depth();
    ctx.cpu.flags = Flags::DF | Flags::CF;
    ctx.cpu.regs.ebx = 0;
    assert_eq!(
        unsafe {
            enter_body(
                &mut ctx,
                0x2000,
                sentinel,
                crate::codemap::IR_FLAGS_CLEAR,
                shared_body,
            )
        },
        0x2000
    );
    assert_eq!(ctx.cpu.flags, Flags::DF | Flags::CF);
    assert_eq!(ctx.cpu.regs.ebx, 0);
}

/// Complete an unexpected result from a directly called IR primary entry.
/// A RET to another address passes its actual PC straight back to the caller.
/// Keep the callee depth active until any dispatch or fault has returned.
///
/// # Safety
/// `st` must be the CPU pointer supplied to the completed function.
#[cold]
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_finish(st: *mut u8, func: u32, r: u64) -> u32 {
    finish(unsafe { ctx_of(st) }, func, r)
}

#[cold]
#[inline(never)]
fn finish(ctx: &mut Context, func: u32, r: u64) -> u32 {
    let (kind, pc) = crate::exit_kind::unpack(r);
    match kind {
        EXIT_RET | EXIT_KEPT => pc,
        // A call returned elsewhere: up to the trampoline, as Rust mode's calls do. The compiled
        // code's state is in the Context already, so it is the first frame to write its state
        // back: frames above (an --abi-trust Rust caller) must not write theirs (issue 2433).
        EXIT_UNWIND => {
            ctx.unwinding = true;
            pc
        }
        // Thread termination (ATTN_TERMINATE): unwind all the way out to the trampoline.
        EXIT_TERMINATE => {
            ctx.unwinding = true;
            ctx.terminating = true;
            pc
        }
        // A jump out of the function (a tail call, an indirect jmp), or on past a call whose
        // return address is no block of it: on there, as Rust mode's `goto` does. (Calls are
        // made by the compiled code itself: never EXIT_CALL.)
        // If inside an attention callback and the jump landed at or above the callback's
        // trampoline (e.g. a compiled helper called longjmp), unwind to the trampoline instead
        // of dispatching the outer program nested inside the callback.
        EXIT_JUMP | EXIT_NEXT => {
            if ctx.escaped_attention(pc) {
                ctx.unwinding = true;
                return pc;
            }
            // H300: stop cleanly on callback markers instead of panicking in return_from_x86.
            if ctx.is_return_from_x86(pc) {
                return pc;
            }
            // H297 + H300 + H348 + H350: cap nested portable EXIT_JUMP chains without consuming
            // guest stack, restarting when ESP drops strictly lower in the same stack region,
            // while still running builtins in place (machine.rs:795).
            let Some(_guard) = ctx.enter_nested_jump(MAX_NESTED_DISPATCH_DEPTH) else {
                if let Some(b) = ctx.lookup_builtin(pc) {
                    return ctx.run_builtin(b, pc);
                }
                ctx.unwinding = true;
                return pc;
            };
            ctx.dispatch(pc)
        }
        // Entered at a pc that is no entry of the function: whoever handed it over is wrong (the
        // code map lists only entries, tc checks each constant pc). Dispatching the pc again
        // could only come back here.
        EXIT_ENTRY => {
            crate::note_failure("function-entry", pc);
            panic!("tcir: function {func:#x} has no entry at {pc:#x} (exit kind {kind})")
        }
        // A trap (or a divide error) at the start of one of the function's blocks: the
        // interpreter runs it (the exception's delivery) and on, as Rust mode's translation gap
        // there would, until the function returns: where to go on, as for EXIT_RET.
        EXIT_GAP => gap(ctx, pc, "tc IR: a trap or divide error at a block's start"),
        // Code the program rewrote: the bytes there aren't the compiled ones (jit
        // ir::EXIT_GUARD), as at Rust mode's smc sites.
        EXIT_GUARD => crate::smc_miss::run(ctx, pc),
        _ => panic!("tcir: function {func:#x}: exit kind {kind} at {pc:#x}"),
    }
}

/// `Context::translation_gap_cont`'s interpreter run: it goes on from `pc` as `jmp` would and
/// returns where the function returned to (Rust mode's gap_exit returns the same), which is
/// `enter`'s result. (Dispatching there would run the caller's code nested, and its caller
/// would see a return elsewhere.)
#[cold]
#[inline(never)]
pub(crate) fn gap(ctx: &mut Context, pc: u32, what: &'static str) -> u32 {
    let depth = ctx.depth;
    ctx.depth = depth.min(crate::interrupt::max_depth().saturating_sub(1));
    let ret = crate::translation_gap(ctx, pc, what);
    ctx.depth = depth;
    ret
}

/// A C entry for a translated function (`tcc_X` calls it with its f_X): what a call from
/// compiled code to it runs.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[inline(always)]
pub unsafe fn shim(st: *mut u8, entry: u32, f: FuncFn) -> u32 {
    f(unsafe { ctx_of(st) }, entry)
}

/// A spin check (jit ir::Op::Spin): `spin_wait`, as Rust mode's loop heads call it.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_spin() {
    crate::spin_wait();
}

/// A loop barrier's safepoint (jit ir::Op::Barrier), called only while the request word
/// (`tcir_safepoint_requests`, interrupt.rs SAFEPOINT_REQUESTS) isn't 0: what Rust mode's
/// `runtime::loop_barrier()` calls then. It returns.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_safepoint() {
    crate::interrupt::safepoint();
}

/// rdtsc (jit ir::Op::Rdtsc): `runtime::rdtsc`, as Rust mode's `rdtsc()`.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_rdtsc() -> u64 {
    crate::rdtsc()
}

/// rcpss and rsqrtss of a single's bits (jit ir::Op::RtF32): sse.rs's, Intel's tables.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_rcpss(x: u32) -> u32 {
    crate::sse::rcpss(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn tcir_rsqrtss(x: u32) -> u32 {
    crate::sse::rsqrtss(x)
}

/// f2xm1, fscale, fyl2x, fyl2xp1 (jit ir::X87::Rt): x87_fns.rs's, the interpreter's copy.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_f2xm1(st0: f64) -> f64 {
    crate::x87_fns::f2xm1(st0)
}

#[unsafe(no_mangle)]
pub extern "C" fn tcir_fscale(st0: f64, st1: f64) -> f64 {
    crate::x87_fns::fscale(st0, st1)
}

#[unsafe(no_mangle)]
pub extern "C" fn tcir_fyl2x(st0: f64, st1: f64) -> f64 {
    crate::x87_fns::fyl2x(st0, st1)
}

#[unsafe(no_mangle)]
pub extern "C" fn tcir_fyl2xp1(st0: f64, st1: f64) -> f64 {
    crate::x87_fns::fyl2xp1(st0, st1)
}

// irsimd: fprem, fprem1 (jit ir::X87::Prem): FPU::remainder, the interpreter's and Rust mode's,
// as two pure functions (scalars out: no pointer into the compiled code's state locals).
/// The new st(0) of fprem (`nearest` 0) or fprem1 (1) of st(0) = `a` by st(1) = `b`.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_fprem(a: f64, b: f64, nearest: u32) -> f64 {
    crate::FPU::remainder(a, b, nearest != 0).0
}

/// tcir_fprem's condition codes (C0-C3 in their status word bits).
#[unsafe(no_mangle)]
pub extern "C" fn tcir_fprem_cc(a: f64, b: f64, nearest: u32) -> u32 {
    crate::FPU::remainder(a, b, nearest != 0).1 as u32
}

/// IR arithmetic always uses FP64. Only RC is taken from the guest.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_x87(op: u32, cw: u32, a: f64, b: f64) -> f64 {
    let cw = (cw as u16 & 0xc00) | 0x200;
    match op {
        0 => crate::x87_add(cw, a, b),
        1 => crate::x87_sub(cw, a, b),
        2 => crate::x87_mul(cw, a, b),
        3 => crate::x87_div(cw, a, b),
        4 => crate::x87_sqrt(cw, a),
        5 => crate::x87_to_f32(cw, a) as f64,
        _ => crate::FPU {
            control: cw,
            ..Default::default()
        }
        .round(a),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn tcir_fist(width: u32, cw: u32, a: f64) -> i64 {
    let f = crate::FPU {
        control: cw as u16,
        ..Default::default()
    };
    match width {
        16 => f.to_i16(a) as i64,
        32 => f.to_i32(a) as i64,
        _ => f.to_i64(a),
    }
}

/// ldmxcsr of `v` (jit ir::Op::Ldmxcsr; irsimd): MXCSR isn't modelled, a mode it asks for is
/// reported (fpu.rs ldmxcsr, which Rust mode's codegen/sse.rs calls).
#[unsafe(no_mangle)]
pub extern "C" fn tcir_ldmxcsr(v: u32) {
    crate::ldmxcsr(v);
}

/// fnstenv, fldenv, fnsave, frstor (jit ir::Op::FpuImage) at guest address `addr`: the Context
/// methods Rust mode's codegen/fpu.rs calls, on the x87 state the compiled code has just written
/// back. `op`: bits 0-1 the operation in that order, bit 2 the 32-bit operand size's image; 8 fxsave, 9 fxrstor (irsimd).
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_fpu_image(st: *mut u8, op: u32, addr: u32) {
    let ctx = unsafe { ctx_of(st) };
    let wide = op & 4 != 0;
    // irsimd: fxsave, fxrstor (ir::FpuImage::FxSave, FxRstor).
    match op {
        8 => return ctx.fxsave(addr),
        9 => return ctx.fxrstor(addr),
        // fxtract, fbld, fbstp (ir::FpuImage::Xtract, Bld, Bstp): the interpreter's.
        16 => return ctx.cpu.fpu.fxtract(),
        17 => return ctx.fbld(addr),
        18 => return ctx.fbstp(addr),
        _ => {}
    }
    match op & 3 {
        0 => ctx.fnstenv(addr, wide),
        1 => ctx.fldenv(addr, wide),
        2 => ctx.fnsave(addr, wide),
        _ => ctx.frstor(addr, wide),
    }
}

#[cfg(not(target_family = "wasm"))]
#[cold]
#[inline(never)]
fn finish_callback_jump(
    ctx: &mut Context,
    saved_depth: u32,
    saved_jump_depth: u32,
    saved_jump_esp: u32,
    payload: Box<dyn std::any::Any + Send>,
) -> u64 {
    match payload.downcast::<crate::CallbackJump>() {
        Ok(mut jump) => {
            jump.caught = true;
            let target = jump.target;
            ctx.depth = saved_depth;
            ctx.jump_depth = saved_jump_depth;
            ctx.jump_depth_esp = saved_jump_esp;
            ctx.unwinding = false;
            ctx.jumped = false;
            ctx.jump_frame = 0;
            ctx.redirect = 0;
            crate::exit_kind::pack(EXIT_JUMP, target)
        }
        Err(other) => std::panic::resume_unwind(other),
    }
}

/// Execute a runtime call (`tcir_call`, `tcir_builtin`, `tcir_jump`, `tcir_leave`,
/// `tcir_attention`, `tcir_divide_error`) while armed to catch a `CallbackJump` unwind from a
/// nested guest callback. On wasm32 (where panic=abort), runs `f` directly without
/// `catch_unwind`. `callback_unwind_depth` is raised strictly for the duration of this
/// `catch_unwind` frame so helpers without a catcher (e.g. `tcir_dos`, `tcir_dispatch`,
/// `tcir_finish`) never see a nonzero depth.
#[inline(always)]
fn catch_callback_jump(ctx: &mut Context, f: impl FnOnce(&mut Context) -> u64) -> u64 {
    #[cfg(target_family = "wasm")]
    {
        f(ctx)
    }
    #[cfg(not(target_family = "wasm"))]
    {
        struct DepthGuard(*mut u32);
        impl Drop for DepthGuard {
            #[inline(always)]
            fn drop(&mut self) {
                unsafe { *self.0 -= 1 };
            }
        }
        let saved_depth = ctx.depth;
        let saved_jump_depth = ctx.jump_depth;
        let saved_jump_esp = ctx.jump_depth_esp;
        ctx.callback_unwind_depth += 1;
        let _guard = DepthGuard(&raw mut ctx.callback_unwind_depth);
        let ctx_ptr = ctx as *mut Context;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(unsafe { &mut *ctx_ptr })))
        {
            Ok(word) => word,
            Err(payload) => finish_callback_jump(
                unsafe { &mut *ctx_ptr },
                saved_depth,
                saved_jump_depth,
                saved_jump_esp,
                payload,
            ),
        }
    }
}

/// A divide error in compiled code (jit ir::Op::DivError), the state written back: Rust mode's
/// delivery (tc func.rs func_divide_error), Context::divide_error for the div/idiv at `at`.
/// The address to go on at: `next`, the handler having resumed after the instruction or, with
/// no handler, the quotient and remainder truncated (as the interpreter's, interp_isa.rs
/// divide); any other, the handler's (the compiled code leaves unwinding there). `y`: the
/// divisor, zero-extended; `op`: the operand size in bytes, bit 8 set for idiv.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_divide_error(
    st: *mut u8,
    at: u32,
    next: u32,
    y: u32,
    op: u32,
) -> u32 {
    let ctx = unsafe { ctx_of(st) };
    let r = &ctx.cpu.regs;
    let x = (r.get_ax(), r.get_dx_ax(), r.get_edx_eax());
    let mut handled: Option<u32> = None;
    let w = catch_callback_jump(ctx, |ctx| {
        handled = ctx.divide_error(at, next, y == 0);
        0
    });
    if w != 0 {
        ctx.unwinding = true;
        ctx.jumped = true;
        return crate::exit_kind::unpack(w).1;
    }
    match handled {
        Some(to) => to,
        None => {
            let size = op & 0xff;
            let (q, m) = crate::fault::divide_truncated(size, op & 0x100 != 0, x, y);
            crate::fault::set_quotient(&mut ctx.cpu.regs, size, q, m);
            next
        }
    }
}

/// Where the code goes on after `tcir_trap`'s instruction (interp/step.rs `step_at`).
pub(crate) enum TrapGo {
    /// Not run: the compiled code leaves with EXIT_GAP there, for a translation gap to run it.
    Gap,
    /// On at this address (EXIT_JUMP).
    Jump(u32),
    /// The function returned to this address (EXIT_RET), or the interpreter went on from the
    /// instruction and this is where its run returned to, as a translation gap's does.
    Ret(u32),
    /// On at this address, which isn't the instruction's own way on: a call it made came back
    /// elsewhere, or a fault it raised goes to the program's handler (EXIT_UNWIND, as compiled
    /// code leaves for the same: `finish`).
    Unwind(u32),
}

/// A trap in compiled code (jit ir::EXIT_TRAP), the state written back: the interpreter's step
/// at `at` (interp/step.rs `step_at`). The program's own traps (int3, int1, hlt, int n, a retf
/// to another code segment) get what Rust mode's translation gap at them comes to: the
/// `interp-unimplemented` report and panic for those the interpreter has no arm for. ud2 and
/// bytes that are no instruction go to the program's handler (#UD), and an instruction tc IR
/// doesn't lower is run (deusex-web issue 2958). The exit the compiled code then takes (kind
/// << 32 | pc, `enter`'s): on where the instruction went, or EXIT_GAP at `at` for one left to
/// the translation gap (int n in a DOS program).
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_trap(st: *mut u8, at: u32) -> u64 {
    let (kind, pc) = match crate::interp::step_at(unsafe { ctx_of(st) }, at) {
        TrapGo::Gap => (EXIT_GAP, at),
        TrapGo::Unwind(t) => (EXIT_UNWIND, t),
        TrapGo::Jump(t) => (EXIT_JUMP, t),
        TrapGo::Ret(t) => (EXIT_RET, t),
    };
    crate::exit_kind::pack(kind, pc)
}

/// Trap reached when a pointer/table call whose caller reads returned flags returns from a
/// callee that did not stamp `Context::ret_flags_esp` with the caller's post-call `esp` (e.g.
/// a table overwritten at runtime with an unmarked callee, or an unmarked callee that called a
/// marked helper at a deeper stack frame).
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[cold]
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_ret_flags_trap(st: *mut u8, call_at: u32, esp: u32) {
    let ctx = unsafe { ctx_of(st) };
    let got = ctx.ret_flags_esp;
    crate::note_failure("ret-flags", call_at);
    panic!(
        "tc IR: pointer call at {call_at:#x} read returned flags from an unmarked callee \
         (ret_flags_esp={got:#x}, expected esp={esp:#x})"
    );
}

/// xchg with memory under TC_ATOMICS: an atomic swap of guest memory's `size` (1, 2 or 4)
/// bytes at `addr` with `val`'s low bytes, the old value back zero-extended: Rust mode's
/// `ctx.memory.atomic_swap` (codegen gen_locked).
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_xchg(st: *mut u8, size: u32, addr: u32, val: u32) -> u32 {
    let m = &unsafe { ctx_of(st) }.memory;
    match size {
        1 => m.atomic_swap::<u8>(addr, val as u8) as u32,
        2 => m.atomic_swap::<u16>(addr, val as u16) as u32,
        _ => m.atomic_swap::<u32>(addr, val),
    }
}

/// Four bytes of maskmovq or maskmovdqu (jit ir::Op::MaskMov; irsimd): those of `v` whose byte in
/// `mask` has its top bit set, stored at `addr` (Context::maskmov).
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_maskmov(st: *mut u8, addr: u32, v: u32, mask: u32) {
    unsafe { ctx_of(st) }.maskmov(addr, v as u128, mask as u128, 4);
}

/// `rep movs` of `size`-byte elements, its source through segment register `seg` (as get_sreg
/// numbers them), the state written back (jit ir::Op::RepStr): the call Rust mode makes (tc
/// string.rs).
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_rep_movs(st: *mut u8, size: u32, seg: u32) {
    let ctx = unsafe { ctx_of(st) };
    let seg = ctx.get_sreg(seg as u8);
    ctx.rep_movs32(size, seg);
}

/// `rep stos` of `size`-byte elements, as `tcir_rep_movs`.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_rep_stos(st: *mut u8, size: u32) {
    unsafe { ctx_of(st) }.rep_stos32(size);
}

/// Is this the exact function and primary entry that dispatch would call?
/// Misses must still go through dispatch for thunk resolution, code hooks,
/// forced interpretation, dynamic modules and the ordinary cache fill.
///
/// # Safety
/// As for `ctx_of`.
#[inline(always)]
pub unsafe fn cached_leaf(st: *mut u8, pc: u32, f: FuncFn) -> u32 {
    use crate::machine::{Target, func_slot};
    let ctx = unsafe { ctx_of(st) };
    let slot = ctx.func_cache[func_slot(pc)];
    matches!(slot.target(), Some(Target::Func(g, entry))
        if slot.pc == pc && entry == pc && std::ptr::fn_addr_eq(f, g)) as u32
}

/// A call from compiled code to an address it has no C entry for (an indirect call, a builtin,
/// cold code): `dispatch`, the return address already pushed.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_dispatch(st: *mut u8, target: u32) -> u32 {
    unsafe { ctx_of(st) }.dispatch(target)
}

// For bodies that call each other with the registers in host registers (theseus-jit
// llvm_body.rs): where to go on, as the kind and pc a body leaves with. EXIT_RET: a function
// returned there. EXIT_JUMP: the program jumped there out of every activation on the way.

fn left(ctx: &mut Context, pc: u32) -> u64 {
    if ctx.terminating {
        ctx.unwinding = false;
        return crate::exit_kind::pack(EXIT_TERMINATE, pc);
    }
    let jump = std::mem::take(&mut ctx.unwinding);
    crate::exit_kind::pack(if jump { EXIT_JUMP } else { EXIT_RET }, pc)
}

/// Entry hook check for a `TC_HOOK` function (`entry_hook`). Returns `0` when the hook
/// returned `None` (run the translated body); otherwise returns `word | (1u64 << 63)` where
/// `word` is the packed `(kind << 32) | pc` exit from `left(ctx, pc)` (or `EXIT_JUMP | target`
/// when a `CallbackJump` panicked out of the hook). Bit 63 distinguishes `Some(0)` from `None`.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_entry_hook(st: *mut u8, addr: u32) -> u64 {
    let ctx = unsafe { ctx_of(st) };
    let word = catch_callback_jump(ctx, |ctx| match crate::entry_hook(ctx, addr) {
        None => 0,
        Some(pc) => left(ctx, pc) | (1u64 << 63),
    });
    if word == 0 { 0 } else { word | (1u64 << 63) }
}

/// After a C entry gave `pc` and that isn't the return address, or a divide error's handler went
/// on there.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_left(st: *mut u8, pc: u32) -> u64 {
    left(unsafe { ctx_of(st) }, pc)
}

/// Serve pending per-thread attention bits (`Context::attention` at `exit_kind::ATTN_OFF`) in
/// place at compiled loop headers and call-graph cycle cuts without unwinding compiled frames.
/// Returns `0` when served in place (caller reloads state and continues at `pc`), or a packed
/// `(kind << 32) | target_pc` word (`EXIT_JUMP`, `EXIT_UNWIND`, or `EXIT_TERMINATE`) when
/// control leaves.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[cold]
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_attention(st: *mut u8, pc: u32) -> u64 {
    let ctx = unsafe { ctx_of(st) };
    catch_callback_jump(ctx, |ctx| crate::interrupt::serve_attention(ctx, pc))
}

/// The call of `target`, its return address pushed: where a pointer goes, or a Windows
/// function. Where the program went on after it, as a body says it.
///
/// # Safety
/// As for `tcir_left`.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_call(st: *mut u8, target: u32) -> u64 {
    let ctx = unsafe { ctx_of(st) };
    catch_callback_jump(ctx, |ctx| {
        if ctx.attention.load(std::sync::atomic::Ordering::Relaxed) != 0 {
            let word = crate::interrupt::serve_attention(ctx, target);
            if word != 0 {
                return word;
            }
        }
        let pc = ctx.dispatch(target);
        left(ctx, pc)
    })
}

#[cold]
#[inline(never)]
fn tcir_builtin_attention(ctx: &mut Context, pc: u32) -> u64 {
    let word = crate::interrupt::serve_attention(ctx, pc);
    if word != 0 {
        return word;
    }
    left(ctx, pc)
}

/// Direct Win32 import invocation from a verified IAT call site, bypassing `Context::dispatch`
/// hash lookup and `func_cache` probing while preserving depth/interrupt serving,
/// `BUILTIN_HOOK`, `code_epoch`, `eip_context`, redirects, and `unwinding`.
///
/// # Safety
/// As for `tcir_left`, and `func` must be a valid `ContFn` pointer from the program's IAT table.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_builtin(st: *mut u8, func: *const u8) -> u64 {
    let ctx = unsafe { ctx_of(st) };
    let func = unsafe { std::mem::transmute::<*const u8, crate::ContFn>(func) };
    catch_callback_jump(ctx, |ctx| {
        let pc = ctx.run_builtin(func, 0);
        if !ctx.unwinding
            && !ctx.terminating
            && pc != 0
            && ctx.attention.load(std::sync::atomic::Ordering::Relaxed) != 0
        {
            return tcir_builtin_attention(ctx, pc);
        }
        left(ctx, pc)
    })
}

/// Maximum nested indirect-jump (`tcir_jump`, H285), portable `EXIT_JUMP` (`finish`, H300),
/// or intra-frame `push; ret` (`tcir_ret_dispatch`, H266) dispatches before falling back to the
/// trampoline (matching `begin_bounded_call`'s `MAX_NESTED_JUMP_DEPTH = 64` in `theseus-jit`).
/// Prevents unbounded host-stack growth on threaded code whose handlers chain indirect jumps or
/// `push next; ret`.
const MAX_NESTED_DISPATCH_DEPTH: u32 = 64;

/// The jump to `target`, which has no body the compiled code knows.
///
/// Rejects the host-callback stop marker (`RETURN_FROM_X86_ADDR32` / `Context::return_from_x86`,
/// H294) as a clean `EXIT_RET | target` so callbacks ending in `pop ecx; add esp, n; jmp ecx`
/// return to the host instead of panicking. Nested dispatches that do not consume guest stack
/// are bounded at `MAX_NESTED_DISPATCH_DEPTH` via `enter_nested_jump` (H285, H348, H350); once
/// capped, builtins still run in place at any depth (H297) and other targets return
/// `EXIT_JUMP | target` out of the body (where `finish` handles the capped exit or dispatches
/// again once a lower frame is reached).
///
/// # Safety
/// As for `tcir_left`.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_jump(st: *mut u8, target: u32) -> u64 {
    let ctx = unsafe { ctx_of(st) };
    catch_callback_jump(ctx, |ctx| {
        if ctx.escaped_attention(target) {
            return crate::exit_kind::pack(EXIT_JUMP, target);
        }
        if ctx.is_return_from_x86(target) {
            return crate::exit_kind::pack(EXIT_RET, target);
        }
        let Some(_guard) = ctx.enter_nested_jump(MAX_NESTED_DISPATCH_DEPTH) else {
            // H297: a builtin must never be handed to the trampoline (machine.rs:795); run it
            // in place at any depth.
            if let Some(b) = ctx.lookup_builtin(target) {
                let pc = ctx.run_builtin(b, target);
                return left(ctx, pc);
            }
            return crate::exit_kind::pack(EXIT_JUMP, target);
        };
        if ctx.attention.load(std::sync::atomic::Ordering::Relaxed) != 0 {
            let word = crate::interrupt::serve_attention(ctx, target);
            if word != 0 {
                return word;
            }
        }
        let pc = ctx.dispatch(target);
        left(ctx, pc)
    })
}

/// Dispatch an intra-frame `ret` target (`esp <= entry_esp`, `target != entry_ret`) while the
/// current frame's `[entry_esp]` is still live on the guest stack.
///
/// Only dispatches when `target` is a dispatchable guest target (a translated entry, builtin,
/// copied code, or executable interpreter address), does not escape an active attention callback,
/// and `enter_nested_jump(MAX_NESTED_DISPATCH_DEPTH)` permits another nested dispatch (builtins
/// still run in place at any depth, H297). Otherwise returns `EXIT_RET | target` so host
/// callback sentinels, test stop addresses, and deep threaded chains leave the current frame
/// cleanly instead of panicking or overflowing the host stack.
///
/// # Safety
/// As for `tcir_left`.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_ret_dispatch(st: *mut u8, target: u32) -> u64 {
    let ctx = unsafe { ctx_of(st) };
    catch_callback_jump(ctx, |ctx| {
        if ctx.escaped_attention(target) {
            return crate::exit_kind::pack(EXIT_JUMP, target);
        }
        if !ctx.can_dispatch(target) {
            return crate::exit_kind::pack(EXIT_RET, target);
        }
        let Some(_guard) = ctx.enter_nested_jump(MAX_NESTED_DISPATCH_DEPTH) else {
            // H297: run builtins in place at any depth instead of handing them to the trampoline.
            if let Some(b) = ctx.lookup_builtin(target) {
                let pc = ctx.run_builtin(b, target);
                return left(ctx, pc);
            }
            return crate::exit_kind::pack(EXIT_RET, target);
        };
        if ctx.attention.load(std::sync::atomic::Ordering::Relaxed) != 0 {
            let word = crate::interrupt::serve_attention(ctx, target);
            if word != 0 {
                return word;
            }
        }
        let pc = ctx.dispatch(target);
        left(ctx, pc)
    })
}

/// Out of a body at `pc` with a `kind` that is the runtime's to deal with: EXIT_TRAP, EXIT_GAP,
/// EXIT_GUARD, EXIT_ENTRY (which doesn't return).
///
/// # Safety
/// As for `tcir_left`.
#[cold]
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_leave(st: *mut u8, pc: u32, kind: u32) -> u64 {
    let ctx = unsafe { ctx_of(st) };
    catch_callback_jump(ctx, |ctx| {
        let word = match kind {
            EXIT_TRAP => unsafe { tcir_trap(st, pc) },
            _ => crate::exit_kind::pack(kind, pc),
        };
        if crate::exit_kind::unpack(word).0 == EXIT_JUMP {
            return word;
        }
        let pc = finish(ctx, pc, word);
        left(ctx, pc)
    })
}

// irops: lock-prefixed read-modify-write (ticket 2421).

/// `tcir_locked`'s operations: what Rust mode's gen_locked computes in its CAS loop.
pub const LOCKED_ADD: u32 = 0;
pub const LOCKED_SUB: u32 = 1;
pub const LOCKED_AND: u32 = 2;
pub const LOCKED_OR: u32 = 3;
pub const LOCKED_XOR: u32 = 4;

/// The guest word at `addr` read, `f` applied and written back atomically: a CAS loop, as
/// Rust mode's gen_locked runs it. The old value back.
fn locked_rmw<T: crate::memory::AtomicWord>(m: &crate::Memory, addr: u32, f: impl Fn(T) -> T) -> T {
    let mut old = m.atomic_load::<T>(addr);
    loop {
        match m.atomic_cas::<T>(addr, old, f(old)) {
            Ok(_) => return old,
            Err(cur) => old = cur,
        }
    }
}

/// A lock-prefixed add, sub, and, or or xor (`op`, LOCKED_*; inc and dec are add and sub of 1)
/// of `val`'s low `size` bytes into guest memory at `addr`, atomically (TC_ATOMICS: Rust mode's
/// gen_locked, a CAS loop on `ctx.memory`). The old value back, zero-extended: compiled code
/// computes the result and the flags from it, as Rust mode does after its loop.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_locked(
    st: *mut u8,
    op: u32,
    size: u32,
    addr: u32,
    val: u32,
) -> u32 {
    let m = &unsafe { ctx_of(st) }.memory;
    let f = move |a: u32| match op {
        LOCKED_ADD => a.wrapping_add(val),
        LOCKED_SUB => a.wrapping_sub(val),
        LOCKED_AND => a & val,
        LOCKED_OR => a | val,
        _ => a ^ val,
    };
    match size {
        1 => locked_rmw::<u8>(m, addr, |a| f(a as u32) as u8) as u32,
        2 => locked_rmw::<u16>(m, addr, |a| f(a as u32) as u16) as u32,
        _ => locked_rmw::<u32>(m, addr, f),
    }
}

/// lock cmpxchg with memory (jit ir::Op::CmpXchg): guest memory's `size` (1, 2 or 4) bytes at
/// `addr` become `new`'s low bytes if they were `expect`'s, atomically; the old value back,
/// zero-extended. Rust mode's `ctx.memory.atomic_cmpxchg` (codegen gen_locked).
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_cmpxchg(
    st: *mut u8,
    size: u32,
    addr: u32,
    expect: u32,
    new: u32,
) -> u32 {
    let m = &unsafe { ctx_of(st) }.memory;
    match size {
        1 => m.atomic_cmpxchg::<u8>(addr, expect as u8, new as u8) as u32,
        2 => m.atomic_cmpxchg::<u16>(addr, expect as u16, new as u16) as u32,
        _ => m.atomic_cmpxchg::<u32>(addr, expect, new),
    }
}

/// lock cmpxchg8b (jit ir::Op::CmpXchg8), as `tcir_cmpxchg` with 8 bytes.
///
/// # Safety
/// `st` is the `st` a compiled function was entered with.
#[unsafe(no_mangle)]
pub unsafe extern "C-unwind" fn tcir_cmpxchg8b(
    st: *mut u8,
    addr: u32,
    expect: u64,
    new: u64,
) -> u64 {
    unsafe { ctx_of(st) }
        .memory
        .atomic_cmpxchg::<u64>(addr, expect, new)
}

/// `in` from port `port` in Windows code (jit ir::Op::PortIn): Rust mode's runtime::port_in,
/// the low 16 bits of `port`. The compiled code keeps the operand's size of it.
#[unsafe(no_mangle)]
pub extern "C" fn tcir_port_in(port: u32) -> u32 {
    crate::port_in(port as u16)
}

#[test]
fn directed_rounding_matches_control_word_arithmetic() {
    let values = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        2f64.powi(-60),
        0.7,
        -123.456,
        f64::from_bits(1),
        f64::MIN_POSITIVE,
        f64::MAX,
        f64::INFINITY,
    ];
    for cw in [0x067f, 0x0a7f, 0x0e7f] {
        for a in values {
            for b in values {
                let expected = [
                    crate::x87_add(cw, a, b),
                    crate::x87_sub(cw, a, b),
                    crate::x87_mul(cw, a, b),
                    crate::x87_div(cw, a, b),
                    crate::x87_sqrt(cw, a),
                ];
                for (op, value) in expected.into_iter().enumerate() {
                    let result = tcir_x87(op as u32, cw as u32, a, b);
                    assert_eq!(result.to_bits(), value.to_bits(), "op {op}, {a} and {b}");
                }
            }
        }
    }
}

#[test]
fn compiled_longjmp_out_of_attention_callback_unwinds_trampoline() {
    use crate::codemap::CodeMap;
    use crate::exit_kind::{EXIT_JUMP, pack};
    use crate::interrupt::{ATTN_TIMER, serve_attention_with};
    use crate::{Cont, RETURN_FROM_X86_ADDR32};
    use std::sync::atomic::{AtomicU32, Ordering};

    const CB_ABOVE: u32 = 0x401000;
    const CB_SAME_ESP: u32 = 0x401100;
    const CB_INNER_TAIL: u32 = 0x401200;
    const INNER_CALLEE: u32 = 0x401300;
    const TARGET_PC: u32 = 0x402000;

    static NESTED_DISPATCHES: AtomicU32 = AtomicU32::new(0);
    static INNER_CALLS: AtomicU32 = AtomicU32::new(0);
    NESTED_DISPATCHES.store(0, Ordering::Relaxed);
    INNER_CALLS.store(0, Ordering::Relaxed);

    fn longjmp_above(ctx: &mut Context) -> Cont {
        let _ = ctx.pop32();
        ctx.cpu.regs.esp = 0x2020; // frame above the interrupted esp (0x2000)
        ctx.cpu.regs.eax = 0x1234;
        ctx.redirect = TARGET_PC;
        Cont(Context::return_from_x86, 0)
    }

    fn longjmp_same_esp(ctx: &mut Context) -> Cont {
        let _ = ctx.pop32();
        ctx.cpu.regs.esp = 0x2000; // exact esp of the interrupted frame
        ctx.cpu.regs.eax = 0x5678;
        ctx.redirect = TARGET_PC;
        Cont(Context::return_from_x86, 0)
    }

    unsafe extern "C-unwind" fn cb_body_above(st: *mut u8, _: *mut u8, _: u32) -> u64 {
        let ctx = unsafe { ctx_of(st) };
        ctx.push32(CB_ABOVE + 5);
        unsafe { tcir_builtin(st, longjmp_above as crate::ContFn as *const u8) }
    }

    unsafe extern "C-unwind" fn cb_body_same_esp(st: *mut u8, _: *mut u8, _: u32) -> u64 {
        let ctx = unsafe { ctx_of(st) };
        ctx.push32(CB_SAME_ESP + 5);
        unsafe { tcir_builtin(st, longjmp_same_esp as crate::ContFn as *const u8) }
    }

    unsafe extern "C-unwind" fn cb_body_inner_tail(_st: *mut u8, _: *mut u8, _: u32) -> u64 {
        // Tail jump within the callback (esp is still below target_esp): must dispatch normally.
        pack(EXIT_JUMP, INNER_CALLEE)
    }

    fn cb_above_fn(ctx: &mut Context, entry: u32) -> u32 {
        enter(ctx, entry, CB_ABOVE, cb_body_above)
    }
    fn cb_same_esp_fn(ctx: &mut Context, entry: u32) -> u32 {
        enter(ctx, entry, CB_SAME_ESP, cb_body_same_esp)
    }
    fn cb_inner_tail_fn(ctx: &mut Context, entry: u32) -> u32 {
        enter(ctx, entry, CB_INNER_TAIL, cb_body_inner_tail)
    }
    fn inner_callee_fn(ctx: &mut Context, _entry: u32) -> u32 {
        INNER_CALLS.fetch_add(1, Ordering::Relaxed);
        ctx.cpu.regs.eax = 0x9999;
        ctx.pop32()
    }
    fn target_fn(ctx: &mut Context, _entry: u32) -> u32 {
        NESTED_DISPATCHES.fetch_add(1, Ordering::Relaxed);
        ctx.pop32()
    }

    fn run_cb(ctx: &mut Context, cb_pc: u32) {
        ctx.call32_x86(Cont(Context::enter_func, cb_pc), Vec::new());
    }
    fn on_timer_above(ctx: &mut Context) {
        run_cb(ctx, CB_ABOVE);
    }
    fn on_timer_same_esp(ctx: &mut Context) {
        run_cb(ctx, CB_SAME_ESP);
    }
    fn on_timer_inner_tail(ctx: &mut Context) {
        run_cb(ctx, CB_INNER_TAIL);
    }

    let mut ctx = crate::test_context();
    ctx.blocks = CodeMap::made(&[(
        RETURN_FROM_X86_ADDR32,
        Context::return_from_x86 as crate::ContFn,
    )]);
    ctx.funcs = CodeMap::made(&[
        (CB_ABOVE, cb_above_fn as crate::FuncFn),
        (CB_SAME_ESP, cb_same_esp_fn as crate::FuncFn),
        (CB_INNER_TAIL, cb_inner_tail_fn as crate::FuncFn),
        (INNER_CALLEE, inner_callee_fn as crate::FuncFn),
        (TARGET_PC, target_fn as crate::FuncFn),
    ]);

    // Case 1: compiled helper calls longjmp to a frame above the interrupted frame.
    ctx.stack_top = 0x3000;
    ctx.cpu.regs.esp = 0x2000;
    ctx.cpu.regs.eax = 0xaaaa;
    ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
    let w = serve_attention_with(&mut ctx, 0x400500, Some(on_timer_above), None, None, None);
    assert_eq!(w, pack(EXIT_JUMP, TARGET_PC));
    assert_eq!(NESTED_DISPATCHES.load(Ordering::Relaxed), 0);
    assert!(!ctx.in_attention);
    assert_eq!(ctx.attention_esp, None);
    assert_eq!(ctx.cpu.regs.esp, 0x2020);
    assert_eq!(ctx.cpu.regs.eax, 0x1234);

    // Case 2: compiled helper calls longjmp to the exact esp of the interrupted frame.
    ctx.cpu.regs.esp = 0x2000;
    ctx.cpu.regs.eax = 0xbbbb;
    ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
    let w = serve_attention_with(
        &mut ctx,
        0x400500,
        Some(on_timer_same_esp),
        None,
        None,
        None,
    );
    assert_eq!(w, pack(EXIT_JUMP, TARGET_PC));
    assert_eq!(NESTED_DISPATCHES.load(Ordering::Relaxed), 0);
    assert!(!ctx.in_attention);
    assert_eq!(ctx.attention_esp, None);
    assert_eq!(ctx.cpu.regs.esp, 0x2000);
    assert_eq!(ctx.cpu.regs.eax, 0x5678);

    // Case 3: EXIT_JUMP tail call staying inside the callback still dispatches normally.
    ctx.cpu.regs.esp = 0x2000;
    ctx.cpu.regs.eax = 0xcccc;
    ctx.attention.fetch_or(ATTN_TIMER, Ordering::Release);
    let w = serve_attention_with(
        &mut ctx,
        0x400500,
        Some(on_timer_inner_tail),
        None,
        None,
        None,
    );
    assert_eq!(w, 0);
    assert_eq!(INNER_CALLS.load(Ordering::Relaxed), 1);
    assert!(!ctx.in_attention);
    assert_eq!(ctx.attention_esp, None);
    assert_eq!(ctx.cpu.regs.esp, 0x2000);
    assert_eq!(ctx.cpu.regs.eax, 0xcccc);
}

#[test]
fn tcir_entry_hook_behavior() {
    use crate::{Context, Memory};
    use std::sync::atomic::{AtomicU32, Ordering};

    const HOOK_NONE: u32 = 0x7100_1000;
    const HOOK_RET: u32 = 0x7100_2000;
    const HOOK_ZERO: u32 = 0x7100_3000;
    const HOOK_UNWIND: u32 = 0x7100_4000;
    const HOOK_BYPASS: u32 = 0x7100_5000;
    const RET_PC: u32 = 0x0040_9999;

    static BYPASS_RUNS: AtomicU32 = AtomicU32::new(0);

    fn ret_lifted(ctx: &mut Context) -> u32 {
        let ret = ctx.pop32();
        ctx.cpu.regs.eax = 0x1234_5678;
        ret
    }
    fn zero_lifted(ctx: &mut Context) -> u32 {
        let _ = ctx.pop32();
        ctx.cpu.regs.eax = 0xdead_beef;
        0
    }
    fn unwind_lifted(ctx: &mut Context) -> u32 {
        ctx.unwinding = true;
        0x0040_7777
    }
    fn bypass_lifted(ctx: &mut Context) -> u32 {
        let r = crate::run_translated(ctx, HOOK_BYPASS);
        ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_add(1);
        r
    }
    fn bypass_translated(ctx: &mut Context, entry: u32) -> u32 {
        assert_eq!(entry, HOOK_BYPASS);
        let st = &raw mut ctx.cpu as *mut u8;
        // Nested call inside run_translated must see None (0) from tcir_entry_hook.
        let h = unsafe { tcir_entry_hook(st, HOOK_BYPASS) };
        assert_eq!(h, 0);
        BYPASS_RUNS.fetch_add(1, Ordering::Relaxed);
        ctx.cpu.regs.eax = 99;
        ctx.pop32()
    }

    crate::register_lifted(&[
        (HOOK_RET, ret_lifted),
        (HOOK_ZERO, zero_lifted),
        (HOOK_UNWIND, unwind_lifted),
        (HOOK_BYPASS, bypass_lifted),
    ]);

    let mut ctx = Context::new(
        crate::CPU::default(),
        0,
        0,
        Memory::leak_new(0x10_0000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::made(&[(HOOK_BYPASS, bypass_translated as crate::FuncFn)]),
    );
    ctx.cpu.regs.esp = 0x2000;
    let st = &raw mut ctx.cpu as *mut u8;

    // 1. Unregistered address -> None (0).
    assert_eq!(unsafe { tcir_entry_hook(st, HOOK_NONE) }, 0);

    // 2. Normal lifted return -> EXIT_RET | ret_pc | (1 << 63), with eax/esp updated.
    ctx.push32(RET_PC);
    let w = unsafe { tcir_entry_hook(st, HOOK_RET) };
    assert_ne!(w & (1u64 << 63), 0);
    assert_eq!(w & !(1u64 << 63), crate::exit_kind::pack(EXIT_RET, RET_PC));
    assert_eq!(ctx.cpu.regs.eax, 0x1234_5678);
    assert_eq!(ctx.cpu.regs.esp, 0x2000);

    // 3. Lifted return of Some(0) is still distinguished from None by bit 63.
    ctx.push32(RET_PC);
    let w = unsafe { tcir_entry_hook(st, HOOK_ZERO) };
    assert_eq!(w, 1u64 << 63);
    assert_eq!(ctx.cpu.regs.eax, 0xdead_beef);

    // 4. Unwinding lifted return -> EXIT_JUMP | target | (1 << 63).
    let w = unsafe { tcir_entry_hook(st, HOOK_UNWIND) };
    assert_eq!(
        w,
        crate::exit_kind::pack(EXIT_JUMP, 0x0040_7777) | (1u64 << 63)
    );
    ctx.unwinding = false;

    // 5. Lifted wrapper calling run_translated bypasses hook on re-entry and runs body.
    BYPASS_RUNS.store(0, Ordering::Relaxed);
    ctx.push32(RET_PC);
    let w = unsafe { tcir_entry_hook(st, HOOK_BYPASS) };
    assert_eq!(w, crate::exit_kind::pack(EXIT_RET, RET_PC) | (1u64 << 63));
    assert_eq!(BYPASS_RUNS.load(Ordering::Relaxed), 1);
    assert_eq!(ctx.cpu.regs.eax, 100);
    assert_eq!(ctx.cpu.regs.esp, 0x2000);
}
