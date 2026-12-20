//! Which D3DX_SDK_VERSION the program's d3dx9 import is, for the one place this module behaves
//! differently by version: the ID3DXEffect interface (Wine: include/d3dx9effect.h:200-206 and
//! 291/295, dlls/d3dx9_36/effect.c:4601/4605). d3dx9_26's IID_ID3DXEffect is its own and its
//! vtable has no SetRawValue; every other row of Wine's version conditionals gives 26 what it
//! gives 27 (sdk_version_tests.rs), so tc binds d3dx9_26's imports to this module
//! (winapi::DLL_ALIASES) and adds no builtins: the 26 vtable is 27's without its last slot.
//!
//! tc's builtin names are after the alias (d3dx9_27), so the version is read where Windows' loader
//! reads it: the import directories of the program's mapped images.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::sync::atomic::{AtomicU32, Ordering};

/// 0 until first asked.
static VERSION: AtomicU32 = AtomicU32::new(0);

/// The SDK version this program's d3dx9 import has: 26 when its modules import d3dx9_26 and no
/// other d3dx9_NN this module serves (one the program translates isn't served here), else 27 (d3dx9_27, and 29/30/31/34/35/41, which behave as 27
/// for everything the version selects here).
pub fn version(mem: &runtime::Memory) -> u32 {
    let v = VERSION.load(Ordering::Relaxed);
    if v != 0 {
        return v;
    }
    let mut bases = crate::program::bases();
    let exe = crate::kernel32::lock().image_base;
    if !bases.contains(&exe) {
        bases.push(exe);
    }
    let names: Vec<String> = bases.iter().flat_map(|&b| image_imports(mem, b)).collect();
    let v = version_of(&names);
    VERSION.store(v, Ordering::Relaxed);
    v
}

/// Tests: forget the version, or set it.
#[cfg(test)]
pub fn set_version(v: u32) {
    VERSION.store(v, Ordering::Relaxed);
}

/// The version for these imported DLL names (lowercase, with extension).
pub fn version_of(names: &[String]) -> u32 {
    let served: Vec<&str> = names
        .iter()
        .filter_map(|n| n.strip_suffix(".dll"))
        .filter(|s| crate::winapi_dll(s) == "d3dx9_27")
        // A d3dx9 the program ships and translated (deusex-web plans/BUNDLED_MS_DLLS.md) serves its
        // own importers: tc binds them to that module, not here.
        .filter(|s| crate::program::find_by_name(&format!("{s}.dll")).is_none())
        .collect();
    let has26 = served.contains(&"d3dx9_26");
    if has26 && served.iter().all(|s| *s == "d3dx9_26") {
        return 26;
    }
    if has26 {
        // Windows would load both DLLs, each with its own interface; here one module serves both
        // and can't tell the callers apart.
        crate::faked::faked!(
            kind: "differs",
            "d3dx9",
            "the program imports d3dx9_26 and another d3dx9: one module serves both, with d3dx9_27's effect interface for every caller (Windows loads each DLL with its own)"
        );
    }
    27
}

/// The DLL names (lowercased) the PE image mapped at `base` imports: its import directory, as
/// the loader reads it. Empty when `base` holds no PE image.
pub fn image_imports(mem: &runtime::Memory, base: u32) -> Vec<String> {
    let mut out = Vec::new();
    if base == 0 || mem.read::<u16>(base) != 0x5a4d {
        return out;
    }
    let pe = base.wrapping_add(mem.read::<u32>(base.wrapping_add(0x3c)));
    if mem.read::<u32>(pe) != 0x4550 {
        return out;
    }
    let opt = pe.wrapping_add(24);
    // The data directories: after 96 bytes in PE32, 112 in PE32+; the import directory is
    // the second.
    let dirs = match mem.read::<u16>(opt) {
        0x10b => opt.wrapping_add(96),
        0x20b => opt.wrapping_add(112),
        _ => return out,
    };
    let rva = mem.read::<u32>(dirs.wrapping_add(8));
    if rva == 0 {
        return out;
    }
    let mut desc = base.wrapping_add(rva);
    // IMAGE_IMPORT_DESCRIPTOR: 20 bytes, Name at 12; a zeroed one ends the table.
    for _ in 0..1024 {
        let name = mem.read::<u32>(desc.wrapping_add(12));
        if name == 0 {
            break;
        }
        let at = base.wrapping_add(name);
        if let Some(b) = crate::guest::bytes(mem, at, 260) {
            let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
            out.push(String::from_utf8_lossy(b.get(..n).unwrap_or_default()).to_ascii_lowercase());
        }
        desc = desc.wrapping_add(20);
    }
    out
}
