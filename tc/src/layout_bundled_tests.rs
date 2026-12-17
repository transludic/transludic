//! A DLL the program ships and translates keeps its own name (plans/BUNDLED_MS_DLLS.md in
//! deusex-web): DLL_ALIASES and `crt` lines only pick a winapi module for DLLs the program
//! doesn't have.

use super::winapi_dll_in;

fn v(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

/// Civilization IV's d3dx9_26.dll, shipped (its DirectX cab) and in the layout: the exe's
/// d3dx9_26 imports bind to that module, not to winapi's d3dx9_27 (the alias). Without the
/// module they still go to d3dx9_27.
#[test]
fn shipped_d3dx9_keeps_its_name() {
    for aliased in [
        "d3dx9_26", "d3dx9_29", "d3dx9_30", "d3dx9_31", "d3dx9_34", "d3dx9_35", "d3dx9_41",
    ] {
        assert_eq!(winapi_dll_in(aliased, &v(&[aliased]), &[]), aliased);
        assert_eq!(winapi_dll_in(aliased, &v(&["zlib1"]), &[]), "d3dx9_27");
        assert_eq!(winapi_dll_in(aliased, &[], &[]), "d3dx9_27");
    }
    assert_eq!(winapi_dll_in("sdl264", &v(&["sdl264"]), &[]), "sdl264");
    assert_eq!(winapi_dll_in("sdl264", &[], &[]), "sdl2");
}

/// The program's modules decide before a `crt` line (Layout::load refuses a layout with both
/// for one DLL); unrelated stems are unaffected.
#[test]
fn modules_before_crt_and_aliases() {
    let crts = v(&["msvcr71"]);
    assert_eq!(winapi_dll_in("msvcr71", &[], &crts), "msvcrt");
    assert_eq!(winapi_dll_in("msvcr71", &v(&["msvcr71"]), &crts), "msvcr71");
    assert_eq!(
        winapi_dll_in("kernel32", &v(&["d3dx9_26"]), &crts),
        "kernel32"
    );
    assert_eq!(
        winapi_dll_in("d3dx9_27", &v(&["d3dx9_26"]), &[]),
        "d3dx9_27"
    );
}
