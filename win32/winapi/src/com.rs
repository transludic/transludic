//! COM objects implemented in winapi (DirectDraw, DirectSound) or by a crate built on it: their
//! vtables.
//!
//! An interface pointer points at a pointer to a table of method addresses, each of the
//! program's pointer size. A 32-bit program's table is at the address in the interface's
//! `static VTABLE: u32`, which a single translated exe sets itself. A 64-bit program's tables
//! are kept here instead: what such an exe puts in `VTABLE` is a table of 4-byte entries.

use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
};

use runtime::Context;

use crate::guest::ptr_size;

/// Held while a table is built. It keeps the 64-bit programs' tables, each by the address of its
/// interface's `VTABLE` static.
static VTABLE_INIT: Mutex<BTreeMap<usize, u32>> = Mutex::new(BTreeMap::new());

/// Read a COM `static mut VTABLE: u32` atomically without forming a reference across threads.
/// For 32-bit programs only: what a 64-bit one's table is, `built` tells.
#[inline]
pub(crate) fn load_vtable(vtable: *const u32) -> u32 {
    // SAFETY: `vtable` points to a 4-byte-aligned static `u32` written at startup or under
    // `VTABLE_INIT` via `AtomicU32::from_ptr`.
    unsafe { AtomicU32::from_ptr(vtable.cast_mut()).load(Ordering::Acquire) }
}

/// The table of the interface whose static is at `vtable`, for the running program, or 0 while
/// none has been built: what `can_make` takes, and what tells an object of ours by its table
/// pointer (whose low half is the whole address). `_dll` and `_methods` say which interface the
/// caller means.
pub(crate) fn built(ctx: &Context, vtable: *const u32, _dll: &str, _methods: &[&str]) -> u32 {
    if !ctx.cpu.long_mode() {
        return load_vtable(vtable);
    }
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::COM_VTABLE, "com::VTABLE_INIT");
    VTABLE_INIT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(vtable as usize))
        .copied()
        .unwrap_or(0)
}

/// Write `value` at `at` as a pointer of the running program's size.
fn put_pointer(ctx: &mut Context, at: u32, value: u32) {
    if ctx.cpu.long_mode() {
        ctx.memory.write::<u64>(at, value.into());
    } else {
        ctx.memory.write::<u32>(at, value);
    }
}

/// A new table of `methods`' addresses. A method without an address is 0 with `optional`, and
/// a panic otherwise.
fn build_table(ctx: &mut Context, dll: &str, methods: &[&str], optional: bool) -> u32 {
    let entry = ptr_size(ctx);
    let size = entry.wrapping_mul(methods.len() as u32);
    let addr = crate::hooks::process_heap_alloc(&mut ctx.memory, size);
    let mut at = addr;
    for name in methods {
        let method = match crate::hooks::lookup_export(dll, name) {
            Some(method) => method,
            None if optional => 0,
            None => {
                panic!("{dll}: no address for {name}; add \"dynamic {dll}\" to the layout")
            }
        };
        put_pointer(ctx, at, method);
        at = at.wrapping_add(entry);
    }
    addr
}

/// A new object that is only its table pointer.
fn make_object(ctx: &mut Context, table: u32) -> u32 {
    let size = ptr_size(ctx);
    let addr = crate::hooks::process_heap_alloc(&mut ctx.memory, size);
    put_pointer(ctx, addr, table);
    addr
}

/// The address in slot `slot` of the table of the program's own object `obj`; None if the
/// object or its table can't be read, or either pointer is above 4 GB (none of the program's
/// memory is).
pub(crate) fn program_method(ctx: &Context, obj: u32, slot: u32) -> Option<u32> {
    let size = ptr_size(ctx);
    let read = |at: u32| {
        let bytes = crate::guest::bytes(&ctx.memory, at, size as usize)?;
        let mut whole = [0u8; 8];
        for (d, s) in whole.iter_mut().zip(bytes) {
            *d = *s;
        }
        u32::try_from(u64::from_le_bytes(whole)).ok()
    };
    if obj == 0 {
        return None;
    }
    read(read(obj)?.checked_add(slot.checked_mul(size)?)?)
}

/// Build the running program's table of `methods` once (under `VTABLE_INIT`, rank 38) and
/// return it.
///
/// # Safety
/// `vtable` must point to a valid, 4-byte-aligned static `u32` (only written at startup or via
/// `AtomicU32::from_ptr` under `VTABLE_INIT`).
unsafe fn ensure_table(
    ctx: &mut Context,
    dll: &str,
    vtable: *mut u32,
    methods: &[&str],
    optional: bool,
) -> u32 {
    let vt = built(ctx, vtable, dll, methods);
    if vt != 0 {
        return vt;
    }
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::COM_VTABLE, "com::VTABLE_INIT");
    let mut tables = VTABLE_INIT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if ctx.cpu.long_mode() {
        let key = vtable as usize;
        if let Some(&vt) = tables.get(&key) {
            return vt;
        }
        let addr = build_table(ctx, dll, methods, optional);
        tables.insert(key, addr);
        return addr;
    }
    let vt = load_vtable(vtable);
    if vt != 0 {
        return vt;
    }
    let addr = build_table(ctx, dll, methods, optional);
    // SAFETY: serialized by `VTABLE_INIT`; paired with `Acquire` loads in `load_vtable`.
    unsafe { AtomicU32::from_ptr(vtable).store(addr, Ordering::Release) };
    addr
}

/// Initialize a COM `static mut VTABLE: u32`'s table once and return it (`ensure_table`).
///
/// # Safety
/// `vtable` must point to a valid, 4-byte-aligned static `u32` (only written at startup or via
/// `AtomicU32::from_ptr` under `VTABLE_INIT`).
pub(crate) unsafe fn ensure_vtable_ptr(
    ctx: &mut Context,
    dll: &str,
    vtable: *mut u32,
    methods: &[&str],
) -> u32 {
    // SAFETY: the caller's.
    unsafe { ensure_table(ctx, dll, vtable, methods, false) }
}

/// Like `ensure_vtable_ptr`, writing `0` for any missing export (matching `dsdmo::vtable`).
///
/// # Safety
/// `vtable` must point to a valid, 4-byte-aligned static `u32` (only written at startup or via
/// `AtomicU32::from_ptr` under `VTABLE_INIT`).
pub(crate) unsafe fn ensure_vtable_ptr_optional(
    ctx: &mut Context,
    dll: &str,
    vtable: *mut u32,
    methods: &[&str],
) -> u32 {
    // SAFETY: the caller's.
    unsafe { ensure_table(ctx, dll, vtable, methods, true) }
}

/// Thread-safe `new_object` for `#[dllexport(nolock)]` COM subsystems: never forms `&mut VTABLE`.
pub(crate) fn new_object_ptr(
    ctx: &mut Context,
    dll: &str,
    vtable: *mut u32,
    methods: &[&str],
) -> u32 {
    // SAFETY: callers pass `&raw mut VTABLE` for a static `u32` COM vtable slot.
    let vt = unsafe { ensure_vtable_ptr(ctx, dll, vtable, methods) };
    make_object(ctx, vt)
}

/// `try_new_object` for a crate outside winapi that has the slot's address and no `&mut`. As
/// there, `vtable` is a static's address in a 64-bit program.
///
/// # Safety
/// `vtable` must point to a valid, 4-byte-aligned `u32`: a static, or in a 32-bit program one
/// that lives through the call.
pub unsafe fn try_new_object_at(
    ctx: &mut Context,
    dll: &str,
    vtable: *mut u32,
    methods: &[&str],
) -> Result<u32, u32> {
    try_new_object_ptr(ctx, dll, vtable, methods)
}

/// Thread-safe `try_new_object` for `#[dllexport(nolock)]` COM subsystems.
pub(crate) fn try_new_object_ptr(
    ctx: &mut Context,
    dll: &str,
    vtable: *mut u32,
    methods: &[&str],
) -> Result<u32, u32> {
    if !can_make(dll, built(ctx, vtable, dll, methods), methods) {
        let iface = methods
            .first()
            .and_then(|m| m.split("::").next())
            .unwrap_or("?");
        crate::faked::hit_dyn(
            "class",
            "com",
            &format!(
                "{dll} {iface}: class's DLL not in this game's layout (add \"dynamic {dll}\")"
            ),
        );
        return Err(REGDB_E_CLASSNOTREG);
    }
    Ok(new_object_ptr(ctx, dll, vtable, methods))
}

/// A COM interface's method names in vtable order (`VTABLE_ENTRIES`), and the same qualified
/// with the interface (`EXPORTS`, "IDirectSound::QueryInterface"): the names the methods'
/// addresses are registered under in a program translated whole (see `new_object`).
///
/// Public (`winapi::com::com_methods!`), as `new_object` is: a crate outside winapi that
/// provides a DLL's COM-like interfaces (a game layer) declares them the same way.
#[macro_export]
#[doc(hidden)]
macro_rules! __com_methods {
    ($iface:literal, [$($m:literal),* $(,)?]) => {
        pub const VTABLE_ENTRIES: &[&str] = &[$($m),*];
        pub const EXPORTS: &[&str] = &[$(concat!($iface, "::", $m)),*];
    };
}
#[doc(inline)]
pub use __com_methods as com_methods;

/// Whether objects of `dll` with these methods can be made: their vtable (`built`) is there
/// already (a translated exe's, set by generated code, or one made before), or each method has
/// an address
/// (a program translated whole whose layout opts in with "dynamic <dll>", or pe-interp's
/// registration). Entry points that make objects of a DLL the program may not have opted in to
/// (CoCreateInstance) check this first and refuse the class rather than reach `new_object`'s
/// panic (issue 302).
pub fn can_make(dll: &str, vtable: u32, methods: &[&str]) -> bool {
    vtable != 0
        || methods
            .iter()
            .all(|m| crate::hooks::lookup_export(dll, m).is_some())
}

/// REGDB_E_CLASSNOTREG: what CoCreateInstance returns for a class it can't make.
pub const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;

/// A new COM object of `dll`, or REGDB_E_CLASSNOTREG (counted as a faked class: "class's DLL
/// not in this game's layout") when its methods have no addresses (see `can_make`).
pub fn try_new_object(
    ctx: &mut Context,
    dll: &str,
    vtable: &mut u32,
    methods: &[&str],
) -> Result<u32, u32> {
    if !can_make(dll, built(ctx, vtable, dll, methods), methods) {
        let iface = methods
            .first()
            .and_then(|m| m.split("::").next())
            .unwrap_or("?");
        crate::faked::hit_dyn(
            "class",
            "com",
            &format!(
                "{dll} {iface}: class's DLL not in this game's layout (add \"dynamic {dll}\")"
            ),
        );
        return Err(REGDB_E_CLASSNOTREG);
    }
    Ok(new_object(ctx, dll, vtable, methods))
}

/// A new COM object of `dll`: a pointer to the interface's vtable, both of the program's
/// pointer size. `vtable` is a 32-bit program's table; a 64-bit one's leaves it alone, and keeps
/// its own table by `vtable`'s address, which therefore has to be a static's.
///
/// A single translated exe gets its vtables from the translator (`VTABLE`, set by generated
/// code). In a program translated whole (tc --layout), the layout reserves an address for each
/// method instead, registered as an export of `dll` (see DYNAMIC_EXPORTS; a program that only
/// creates the objects through CoCreateInstance opts in with "dynamic <dll>"), and the vtable
/// is built from those on first use.
///
/// Panics when a method has no address: callers are reached through the DLL's own exports or
/// objects (so the layout has it); a path that isn't (CoCreateInstance) uses `try_new_object`.
pub fn new_object(ctx: &mut Context, dll: &str, vtable: &mut u32, methods: &[&str]) -> u32 {
    if ctx.cpu.long_mode() {
        return new_object_ptr(ctx, dll, vtable, methods);
    }
    if *vtable == 0 {
        *vtable = build_table(ctx, dll, methods, false);
    }
    make_object(ctx, *vtable)
}

/// Count a call to a COM method or export of a stand-in DLL (d3d9, d3dx9_27, dinput8, dsound8),
/// so a run shows which of their methods a game uses: the first calls of each method are logged,
/// and a table of all counts at every power-of-two total from 4096 on (log target `com`).
/// Keyed by the name's address, one word to hash and compare: games make thousands of these calls a
/// frame, and hashing and comparing the name's bytes (memcmp is a byte loop in wasm) was most of
/// this function's 10% of Hitman's main thread on the web. A name at two addresses is merged in
/// the table.
type Counts = std::sync::Mutex<Option<(crate::fxhash::FxHashMap<usize, (&'static str, u64)>, u64)>>;
static COUNTS: Counts = std::sync::Mutex::new(None);

/// Log the table of counts now (d3d9's Present does at power-of-two frames).
pub fn report() {
    if let Some((counts, total)) = COUNTS.lock().unwrap().as_ref() {
        log_counts(counts, *total);
    }
}

pub fn note(name: &'static str) {
    let mut guard = COUNTS.lock().unwrap();
    let (counts, total) = guard.get_or_insert_with(Default::default);
    let (_, n) = counts.entry(name.as_ptr() as usize).or_insert((name, 0));
    *n += 1;
    *total += 1;
    if *n <= 2 {
        log::info!(target: "com", "{name} (call {n})");
    } else {
        log::trace!(target: "com", "{name}");
    }
    if *total >= 4096 && total.is_power_of_two() {
        log_counts(counts, *total);
    }
}

fn log_counts(counts: &crate::fxhash::FxHashMap<usize, (&'static str, u64)>, total: u64) {
    let mut merged: std::collections::BTreeMap<&str, u64> = Default::default();
    for (name, n) in counts.values() {
        *merged.entry(name).or_insert(0) += n;
    }
    let mut v: Vec<_> = merged.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let table: Vec<String> = v.iter().map(|(k, n)| format!("{k} {n}")).collect();
    log::info!(target: "com", "counts after {total} calls: {}", table.join(", "));
}
