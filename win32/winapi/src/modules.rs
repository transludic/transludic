//! The program's translated modules (an exe and its DLLs, runtime::ModuleData) and their load
//! state: program.rs fills and loads them, kernel32 (GetModuleHandle, the module's resources and
//! images) and the other DLLs look them up here, below every DLL. program re-exports the lookups at
//! their old paths. deusex-web traces/crate-split-map.md step C1.
// provenance-default: wine-informed (moved from program.rs, crate split C1: its Wine cites; plans/PROVENANCE.md in deusex-web)

use std::sync::Mutex;

use runtime::ModuleData;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum InitState {
    NotLoaded,
    /// Its DllMain (or an import's) is running, on this thread.
    Initializing(u32),
    Ready,
}

pub struct Module {
    pub data: &'static ModuleData,
    pub state: InitState,
}

pub static MODULES: Mutex<Vec<Module>> = Mutex::new(Vec::new());

/// A module's file name as Windows matches it: lowercased, without the path, ".dll" when it has
/// no extension (a trailing dot means none). The extension counts: the Deus Ex demo has both
/// DeusEx.exe and DeusEx.dll, and LoadLibrary("DeusEx") is the DLL.
pub fn normalize(name: &str) -> String {
    let name = base_name(name);
    if let Some(stem) = name.strip_suffix('.') {
        stem.to_string()
    } else if name.contains('.') {
        name
    } else {
        format!("{name}.dll")
    }
}

/// Lowercased, without the path.
pub fn base_name(name: &str) -> String {
    name.rsplit(['\\', '/'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase()
}

/// The name without a .dll or .exe extension: what tc's module stems (ModuleData::imports) and
/// split code modules (web/wasm_split.py) go by.
pub fn stem(name: &str) -> String {
    let name = base_name(name);
    match name.rsplit_once('.') {
        Some((stem, "dll" | "exe")) => stem.to_string(),
        _ => name,
    }
}

/// Tests: make `mods` the program's modules, none loaded yet.
#[cfg(any(test, feature = "test-util"))]
pub fn set_modules_for_tests(mods: &[&'static ModuleData]) {
    *MODULES.lock().unwrap() = mods
        .iter()
        .map(|&data| Module {
            data,
            state: InitState::NotLoaded,
        })
        .collect();
}

/// The translated module with this file name, if the program has one; else a DLL with this stem
/// (a name with a dot of its own, as tc's stems may have).
pub fn find_by_name(name: &str) -> Option<&'static ModuleData> {
    let want = normalize(name);
    let mods = MODULES.lock().unwrap();
    mods.iter()
        .map(|m| m.data)
        .find(|d| normalize(d.name) == want)
        .or_else(|| {
            let want = stem(name);
            mods.iter()
                .map(|m| m.data)
                .find(|d| d.is_dll && stem(d.name) == want)
        })
}

/// Every translated module's image base (the exe and its DLLs; empty for a single-exe program).
pub fn bases() -> Vec<u32> {
    MODULES
        .lock()
        .map(|mods| mods.iter().map(|m| m.data.base).collect())
        .unwrap_or_default()
}

/// The translated module whose image starts at `base` (an HMODULE).
pub fn find_by_base(base: u32) -> Option<&'static ModuleData> {
    let mods = MODULES.lock().unwrap();
    mods.iter().map(|m| m.data).find(|d| d.base == base)
}

/// The translated module whose image holds `addr`.
pub fn module_of(addr: u32) -> Option<&'static ModuleData> {
    let mods = MODULES.lock().unwrap();
    mods.iter()
        .map(|m| m.data)
        .find(|d| addr.wrapping_sub(d.base) < d.size)
}

/// Whether this module's DllMain has run (GetModuleHandle only finds loaded modules).
pub fn is_loaded(data: &'static ModuleData) -> bool {
    let mods = MODULES.lock().unwrap();
    mods.iter()
        .any(|m| std::ptr::eq(m.data, data) && m.state != InitState::NotLoaded)
}
