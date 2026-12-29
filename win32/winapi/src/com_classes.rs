//! COM class factory registry for `ole32::CoCreateInstance` and `ole32::CoGetClassObject`.
//!
//! Split-out DLL crates that provide COM classes (`dplayx`, `shelllink`, `dsound`, `dsdmo`, ...)
//! register their handlers here at startup (from `winapi_facade::install_leaf_hooks`) and in
//! their unit tests, so `ole32` does not depend upward on leaf DLL crates (deusex-web
//! traces/crate-split-map.md step C5).

use std::sync::Mutex;

use runtime::Context;

/// Handler for `CoCreateInstance`: given `(ctx, rclsid, clsid, pUnkOuter, riid, ppv)`, returns
/// `Some(hresult)` if it owns `clsid` (having written `*ppv` on success or `0` on failure),
/// or `None` if `clsid` belongs to another server.
pub type CreateInstanceFn = fn(&mut Context, u32, u128, u32, u32, u32) -> Option<u32>;

/// Handler for `CoGetClassObject`: given `(ctx, rclsid, clsid, riid, ppv)`, returns
/// `Some(hresult)` if it owns `clsid`, or `None` otherwise.
pub type GetClassObjectFn = fn(&mut Context, u32, u128, u32, u32) -> Option<u32>;

static CREATE_HANDLERS: Mutex<Vec<CreateInstanceFn>> = Mutex::new(Vec::new());
static CLASS_OBJECT_HANDLERS: Mutex<Vec<GetClassObjectFn>> = Mutex::new(Vec::new());

/// Register a `CoCreateInstance` handler. Idempotent: registering the same function pointer
/// twice is a no-op.
pub fn register_create_instance(handler: CreateInstanceFn) {
    let mut list = CREATE_HANDLERS.lock().unwrap_or_else(|e| e.into_inner());
    if !list.iter().any(|&f| f as usize == handler as usize) {
        list.push(handler);
    }
}

/// Register a `CoGetClassObject` handler. Idempotent.
pub fn register_class_object(handler: GetClassObjectFn) {
    let mut list = CLASS_OBJECT_HANDLERS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !list.iter().any(|&f| f as usize == handler as usize) {
        list.push(handler);
    }
}

/// Dispatch `CoCreateInstance` across registered COM class handlers.
/// Clones the handler list before invoking so a re-entrant `CoCreateInstance` cannot deadlock.
pub(crate) fn try_create_instance(
    ctx: &mut Context,
    rclsid: u32,
    clsid: u128,
    pUnkOuter: u32,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    #[cfg(any(test, feature = "test-util"))]
    crate::program::hooks::install_all();
    let handlers: Vec<CreateInstanceFn> = CREATE_HANDLERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    for handler in handlers {
        if let Some(hr) = handler(ctx, rclsid, clsid, pUnkOuter, riid, ppv) {
            return Some(hr);
        }
    }
    None
}

/// Dispatch `CoGetClassObject` across registered COM class handlers.
pub(crate) fn try_get_class_object(
    ctx: &mut Context,
    rclsid: u32,
    clsid: u128,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    #[cfg(any(test, feature = "test-util"))]
    crate::program::hooks::install_all();
    let handlers: Vec<GetClassObjectFn> = CLASS_OBJECT_HANDLERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    for handler in handlers {
        if let Some(hr) = handler(ctx, rclsid, clsid, riid, ppv) {
            return Some(hr);
        }
    }
    None
}

/// Read a COM `static mut VTABLE: u32` atomically for split-out leaf crates.
#[inline]
pub fn load_vtable(vtable: *const u32) -> u32 {
    crate::com::load_vtable(vtable)
}

/// The table of an interface for the running program, 0 while none has been built (`com::built`),
/// for split-out leaf crates.
pub fn built(ctx: &Context, vtable: *const u32, dll: &str, methods: &[&str]) -> u32 {
    crate::com::built(ctx, vtable, dll, methods)
}

/// The address in slot `slot` of the table of the program's own object `obj`
/// (`com::program_method`), for split-out leaf crates.
pub fn program_method(ctx: &Context, obj: u32, slot: u32) -> Option<u32> {
    crate::com::program_method(ctx, obj, slot)
}

/// Initialize a COM `static mut VTABLE: u32` once, writing `0` for missing exports.
///
/// # Safety
/// `vtable` must point to a valid, 4-byte-aligned static `u32` (only written at startup or under
/// `com::VTABLE_INIT`).
pub unsafe fn ensure_vtable_ptr_optional(
    ctx: &mut Context,
    dll: &str,
    vtable: *mut u32,
    methods: &[&str],
) -> u32 {
    // SAFETY: caller upholds `com::ensure_vtable_ptr_optional`'s precondition.
    unsafe { crate::com::ensure_vtable_ptr_optional(ctx, dll, vtable, methods) }
}

/// Thread-safe `new_object` for split-out `#[dllexport(nolock)]` COM crates.
pub fn new_object_ptr(ctx: &mut Context, dll: &str, vtable: *mut u32, methods: &[&str]) -> u32 {
    crate::com::new_object_ptr(ctx, dll, vtable, methods)
}

/// Thread-safe `try_new_object` for split-out `#[dllexport(nolock)]` COM crates.
pub fn try_new_object_ptr(
    ctx: &mut Context,
    dll: &str,
    vtable: *mut u32,
    methods: &[&str],
) -> Result<u32, u32> {
    crate::com::try_new_object_ptr(ctx, dll, vtable, methods)
}
