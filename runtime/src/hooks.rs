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
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

/// A lifted replacement of the guest function at some address.
pub type Lifted = fn(&mut Context) -> u32;
/// A platform hook: `Some(address to continue at)` if it ran the function itself.
pub type EntryHook = fn(&mut Context, u32) -> Option<u32>;

static HOOK: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());
/// Every registered lifted function (see `register_lifted`): a leaked table, replaced whole
/// by each registration, so that `run_lifted` (every entry of a hooked function) reads it with
/// one load and no lock. Null until the first registration.
static LIFTED: AtomicPtr<Vec<(u32, Lifted)>> = AtomicPtr::new(std::ptr::null_mut());
/// Serializes registrations (readers don't take it).
static LIFTED_REGISTER: Mutex<()> = Mutex::new(());
static LIFT_OFF: AtomicBool = AtomicBool::new(false);

pub fn set_entry_hook(f: EntryHook) {
    HOOK.store(f as *mut (), Ordering::Relaxed);
}

/// Register lifted functions. Additive: every caller's table is kept (a program's own lifted
/// crate, a game layer, the platform layer may each register theirs), and each call adds to
/// what is registered already.
///
/// An address has one replacement, the first registered: registering the same function for it
/// again changes nothing, and a different function for it is refused and reported
/// (`log::error!`), since two replacements of one guest function are a conflict that would
/// otherwise be decided silently by registration order. `lifted` reads the result.
///
/// Usually called before the program runs; a registration while it runs is safe (functions
/// entered afterwards see it).
pub fn register_lifted(table: &[(u32, Lifted)]) {
    let _guard = LIFTED_REGISTER.lock().unwrap_or_else(|e| e.into_inner());
    let old = LIFTED.load(Ordering::Acquire);
    let mut all: Vec<(u32, Lifted)> = if old.is_null() {
        Vec::new()
    } else {
        // Safety: a table once published is never freed or changed.
        unsafe { (*old).clone() }
    };
    let mut added = false;
    for &(addr, f) in table {
        match all.iter().find(|e| e.0 == addr) {
            None => {
                all.push((addr, f));
                added = true;
            }
            Some(e) if e.1 as usize == f as usize => {}
            Some(_) => log::error!(
                "register_lifted: {addr:#x} already has a different lifted function; \
                 keeping the first registered"
            ),
        }
    }
    if added {
        // The previous table is leaked: a reader may be scanning it (a few entries, replaced a
        // few times in a process).
        LIFTED.store(Box::into_raw(Box::new(all)), Ordering::Release);
    }
}

/// The registered lifted functions, in registration order.
pub fn lifted() -> &'static [(u32, Lifted)] {
    let p = LIFTED.load(Ordering::Acquire);
    if p.is_null() {
        &[]
    } else {
        // Safety: a table once published is never freed or changed.
        unsafe { &*p }
    }
}

/// Turn the lifted replacements off (or back on): the translations run instead.
pub fn set_lift_enabled(on: bool) {
    LIFT_OFF.store(!on, Ordering::Relaxed);
}

thread_local! {
    /// The hooked function whose next entry runs its translation (see `run_translated`): the
    /// calling thread's own, so another guest thread entering the same function isn't the one
    /// that skips its hook (issue 909).
    static BYPASS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[inline(always)]
pub fn entry_hook(ctx: &mut Context, addr: u32) -> Option<u32> {
    if addr != 0 && BYPASS.with(|b| b.get()) == addr {
        BYPASS.with(|b| b.set(0));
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
    let f = lifted().iter().find(|e| e.0 == addr)?.1;
    Some(f(ctx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(_: &mut Context) -> u32 {
        1
    }
    fn two(_: &mut Context) -> u32 {
        2
    }
    fn three(_: &mut Context) -> u32 {
        3
    }

    fn at(addr: u32) -> Option<usize> {
        lifted().iter().find(|e| e.0 == addr).map(|e| e.1 as usize)
    }

    /// One test: the table is process-wide.
    #[test]
    fn register_lifted_is_additive() {
        static A: [(u32, Lifted); 2] = [(0x1000, one), (0x2000, two)];
        static B: [(u32, Lifted); 1] = [(0x3000, three)];
        assert_eq!(at(0x1000), None);
        register_lifted(&A);
        assert_eq!(lifted().len(), 2);
        // A second registrant adds to the first's (it used to be dropped).
        register_lifted(&B);
        assert_eq!(at(0x1000), Some(one as usize));
        assert_eq!(at(0x2000), Some(two as usize));
        assert_eq!(at(0x3000), Some(three as usize));
        // The same table again: nothing changes.
        register_lifted(&A);
        assert_eq!(lifted().len(), 3);
        // A different function for a registered address is refused; the rest of that table
        // is still added.
        register_lifted(&[(0x1000, three), (0x4000, one)]);
        assert_eq!(at(0x1000), Some(one as usize));
        assert_eq!(at(0x4000), Some(one as usize));
        assert_eq!(lifted().len(), 4);
        bypass_is_per_thread();
    }

    /// Issue 909 (part of the one test above, which owns the process-wide table): a bypass
    /// set on one thread isn't consumed by another thread entering the same function; that
    /// thread runs the lifted function.
    fn bypass_is_per_thread() {
        BYPASS.with(|b| b.set(0x2000));
        let other = std::thread::spawn(|| {
            let mut ctx = crate::test_context();
            entry_hook(&mut ctx, 0x2000)
        })
        .join()
        .unwrap();
        assert_eq!(other, Some(2), "the other thread runs the lifted function");
        let mut ctx = crate::test_context();
        assert_eq!(
            entry_hook(&mut ctx, 0x2000),
            None,
            "this thread's bypass is still set"
        );
        assert_eq!(entry_hook(&mut ctx, 0x2000), Some(2), "and used once");
    }
}

/// From a lifted function entered as a translated one would be: run the translation of the
/// hooked function at `addr` instead (no hook) to its return, and return the address it
/// returns to. For cases a lifted function leaves to the translation, and identity tests.
pub fn run_translated(ctx: &mut Context, addr: u32) -> u32 {
    let esp = ctx.cpu.regs.esp;
    let ret = ctx.memory.read::<u32>(esp);
    BYPASS.with(|b| b.set(addr));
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
