//! COM objects implemented in winapi (DirectDraw, DirectSound) or by a crate built on it: their
//! vtables.

use std::sync::{
    Mutex,
    atomic::{AtomicU32, Ordering},
};

use runtime::Context;

static VTABLE_INIT: Mutex<()> = Mutex::new(());

/// Read a COM `static mut VTABLE: u32` atomically without forming a reference across threads.
#[inline]
pub(crate) fn load_vtable(vtable: *const u32) -> u32 {
    // SAFETY: `vtable` points to a 4-byte-aligned static `u32` written at startup or under
    // `VTABLE_INIT` via `AtomicU32::from_ptr`.
    unsafe { AtomicU32::from_ptr(vtable.cast_mut()).load(Ordering::Acquire) }
}

/// Initialize a COM `static mut VTABLE: u32` once (under `VTABLE_INIT`, rank 38) and return it.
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
    let vt = load_vtable(vtable);
    if vt != 0 {
        return vt;
    }
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::COM_VTABLE, "com::VTABLE_INIT");
    let _guard = VTABLE_INIT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let vt = load_vtable(vtable);
    if vt != 0 {
        return vt;
    }
    let addr = crate::hooks::process_heap_alloc(&mut ctx.memory, 4 * methods.len() as u32);
    for (i, name) in methods.iter().enumerate() {
        let method = crate::hooks::lookup_export(dll, name).unwrap_or_else(|| {
            panic!("{dll}: no address for {name}; add \"dynamic {dll}\" to the layout")
        });
        ctx.memory.write::<u32>(addr + 4 * i as u32, method);
    }
    // SAFETY: serialized by `VTABLE_INIT`; paired with `Acquire` loads in `load_vtable`.
    unsafe { AtomicU32::from_ptr(vtable).store(addr, Ordering::Release) };
    addr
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
    let vt = load_vtable(vtable);
    if vt != 0 {
        return vt;
    }
    let _audit =
        crate::gil::lock_audit::push(crate::gil::lock_audit::COM_VTABLE, "com::VTABLE_INIT");
    let _guard = VTABLE_INIT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let vt = load_vtable(vtable);
    if vt != 0 {
        return vt;
    }
    let addr = crate::hooks::process_heap_alloc(&mut ctx.memory, 4 * methods.len() as u32);
    for (i, name) in methods.iter().enumerate() {
        let method = crate::hooks::lookup_export(dll, name).unwrap_or(0);
        ctx.memory.write::<u32>(addr + 4 * i as u32, method);
    }
    // SAFETY: serialized by `VTABLE_INIT`; paired with `Acquire` loads in `load_vtable`.
    unsafe { AtomicU32::from_ptr(vtable).store(addr, Ordering::Release) };
    addr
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
    let addr = crate::hooks::process_heap_alloc(&mut ctx.memory, 4);
    ctx.memory.write(addr, vt);
    addr
}

/// Thread-safe `try_new_object` for `#[dllexport(nolock)]` COM subsystems.
pub(crate) fn try_new_object_ptr(
    ctx: &mut Context,
    dll: &str,
    vtable: *mut u32,
    methods: &[&str],
) -> Result<u32, u32> {
    if !can_make(dll, load_vtable(vtable), methods) {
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

/// Whether objects of `dll` with these methods can be made: their vtable is built already (a
/// translated exe's, set by generated code, or one made before), or each method has an address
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
    if !can_make(dll, *vtable, methods) {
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

/// A new COM object of `dll`: a pointer to the interface's vtable.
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
    if *vtable == 0 {
        let addr = crate::hooks::process_heap_alloc(&mut ctx.memory, 4 * methods.len() as u32);
        for (i, name) in methods.iter().enumerate() {
            let method = crate::hooks::lookup_export(dll, name).unwrap_or_else(|| {
                panic!("{dll}: no address for {name}; add \"dynamic {dll}\" to the layout")
            });
            ctx.memory.write::<u32>(addr + 4 * i as u32, method);
        }
        *vtable = addr;
    }
    let addr = crate::hooks::process_heap_alloc(&mut ctx.memory, 4);
    ctx.memory.write(addr, *vtable);
    addr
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
