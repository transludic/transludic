//! A builtin called at the depth bound and with an interrupt requested (deusex-web issue 3048),
//! natively; win32/pe-interp/jit/tcexec_wasm.sh runs the same cases on wasm. An integration test,
//! so its own process: it sets the interrupt bound and handler.
#![cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]

#[path = "../../win32/pe-interp/jit/tcexec-wasm/src/bound.rs"]
mod bound;

#[test]
fn a_builtin_is_called_in_its_place() {
    assert_eq!(bound::cases(runtime::Memory::leak_new(0x1_0000)), 12);
}
