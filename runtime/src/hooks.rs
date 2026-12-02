//! Entry hooks of translated functions (tc TC_HOOK=<address>,...) and lifted replacements.
//!
//! A hooked function first calls `entry_hook`, which can take the call over: it then returns
//! the address to continue at, as the translated function would have. By default the hook runs
//! the function's lifted replacement if one is registered (`register_lifted`): Rust written
//! from the guest code that reads like ordinary compiled code, verified against the
//! translation by differential testing. The platform layer can install its own hook instead
//! (winapi hookbench.rs: benchmark, differential test), which lives outside the runtime, so
//! changing it doesn't rebuild the translated crates.
//!
//! A lifted function has the translated function's contract when entered at its entry: ctx
//! holds every register (callers store their dirty ones before a call), arguments are on the
//! guest stack above the return address at esp; it returns the address that `ret` would pop,
//! with esp past it and the callee's own stack arguments, ebx/esi/edi/ebp as they were, and
//! nothing else changed in ctx that the translated function (per tc's regflow summary) keeps.

use crate::Context;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};

/// A lifted replacement of the guest function at some address.
pub type Lifted = fn(&mut Context) -> u32;
/// A platform hook: `Some(address to continue at)` if it ran the function itself.
pub type EntryHook = fn(&mut Context, u32) -> Option<u32>;

static HOOK: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());
static LIFTED: OnceLock<&'static [(u32, Lifted)]> = OnceLock::new();
static LIFT_OFF: AtomicBool = AtomicBool::new(false);

pub fn set_entry_hook(f: EntryHook) {
    HOOK.store(f as *mut (), Ordering::Relaxed);
}

/// Register the program's lifted functions (once, before it runs).
pub fn register_lifted(table: &'static [(u32, Lifted)]) {
    let _ = LIFTED.set(table);
}

/// Turn the lifted replacements off (or back on): the translations run instead.
pub fn set_lift_enabled(on: bool) {
    LIFT_OFF.store(!on, Ordering::Relaxed);
}

/// The hooked function whose next entry runs its translation (see `run_translated`).
static BYPASS: AtomicU32 = AtomicU32::new(0);

#[inline(always)]
pub fn entry_hook(ctx: &mut Context, addr: u32) -> Option<u32> {
    if BYPASS.load(Ordering::Relaxed) == addr {
        BYPASS.store(0, Ordering::Relaxed);
        return None;
    }
    let p = HOOK.load(Ordering::Relaxed);
    if !p.is_null() {
        let f: EntryHook = unsafe { std::mem::transmute(p) };
        return f(ctx, addr);
    }
    run_lifted(ctx, addr)
}

/// Run the lifted replacement of the function at `addr`, if there is one and lifting is on.
#[inline]
pub fn run_lifted(ctx: &mut Context, addr: u32) -> Option<u32> {
    if LIFT_OFF.load(Ordering::Relaxed) {
        return None;
    }
    let f = LIFTED.get()?.iter().find(|e| e.0 == addr)?.1;
    Some(f(ctx))
}

/// From a lifted function entered as a translated one would be: run the translation of the
/// hooked function at `addr` instead (no hook) to its return, and return the address it
/// returns to. For cases a lifted function leaves to the translation, and identity tests.
pub fn run_translated(ctx: &mut Context, addr: u32) -> u32 {
    let esp = ctx.cpu.regs.esp;
    let ret = ctx.memory.read::<u32>(esp);
    BYPASS.store(addr, Ordering::Relaxed);
    let mut pc = ctx.dispatch(addr);
    // The next chunk of a function split into chunks, or a call deferred by the depth bound.
    while pc != ret && ctx.cpu.regs.esp <= esp {
        ctx.unwinding = false;
        pc = ctx.dispatch(pc);
    }
    pc
}

/// Calling guest code from lifted code.
impl Context {
    /// Push a 32-bit value on the guest stack (ctx.cpu.regs.esp).
    #[inline(always)]
    pub fn lift_push(&mut self, v: u32) {
        self.cpu.regs.esp = self.cpu.regs.esp.wrapping_sub(4);
        self.memory.write::<u32>(self.cpu.regs.esp, v);
    }

    /// `call target` from lifted code, with the arguments already pushed (and ecx set for a
    /// thiscall). `ret` is the return address the guest instruction would push: the callee
    /// may look at it, and anything the callee hands back (a split function's next chunk, a
    /// call deferred by the depth bound) runs here until it returns there. Returns eax.
    /// Err(address): control left this frame (an exception unwound past it, longjmp); the
    /// lifted function must return that address itself, unchanged.
    #[inline]
    pub fn lift_call(&mut self, target: u32, ret: u32) -> Result<u32, u32> {
        let frame = self.cpu.regs.esp;
        self.lift_push(ret);
        self.depth += 1;
        let mut pc = self.dispatch(target);
        while pc != ret {
            if self.cpu.regs.esp > frame {
                self.depth -= 1;
                return Err(pc);
            }
            self.unwinding = false;
            pc = self.dispatch(pc);
        }
        self.depth -= 1;
        Ok(self.cpu.regs.eax)
    }

    /// A virtual call: the target is the `slot`-th (byte offset) entry of the vtable at
    /// `this`'s first dword; `this` goes in ecx (MSVC thiscall).
    #[inline]
    pub fn lift_vcall(&mut self, this: u32, slot: u32, ret: u32) -> Result<u32, u32> {
        let vtable = self.memory.read::<u32>(this);
        let target = self.memory.read::<u32>(vtable.wrapping_add(slot));
        self.cpu.regs.ecx = this;
        self.lift_call(target, ret)
    }

    /// The float a callee returned in st(0), popped.
    #[inline]
    pub fn lift_pop_st0(&mut self) -> f64 {
        let v = *self.cpu.fpu.st0();
        self.cpu.fpu.pop();
        v
    }
}
