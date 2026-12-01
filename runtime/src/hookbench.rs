//! Entry hook for benchmarking one translated function (tc TC_HOOK=<address>). The benchmark
//! is winapi's hookbench.rs, installed with `set_entry_hook`, so changing it doesn't rebuild
//! the translated crates.

use crate::Context;
use std::sync::atomic::{AtomicPtr, Ordering};

static HOOK: AtomicPtr<()> = AtomicPtr::new(std::ptr::null_mut());

pub fn set_entry_hook(f: fn(&mut Context, u32)) {
    HOOK.store(f as *mut (), Ordering::Relaxed);
}

#[inline(always)]
pub fn entry_hook(ctx: &mut Context, addr: u32) {
    let p = HOOK.load(Ordering::Relaxed);
    if !p.is_null() {
        let f: fn(&mut Context, u32) = unsafe { std::mem::transmute(p) };
        f(ctx, addr);
    }
}
