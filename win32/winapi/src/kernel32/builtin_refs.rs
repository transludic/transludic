//! Reference counts of the builtin DLLs a program loads with LoadLibrary. A builtin stays in
//! memory for good, but once FreeLibrary has matched every LoadLibrary of one the program didn't
//! import, it counts as unloaded: GetModuleHandle doesn't find it (NULL, ERROR_MOD_NOT_FOUND)
//! until it is loaded again, as Windows' loader unloads it (LdrUnloadDll at load count 0).
//! A builtin no LoadLibrary counted, one a program module imports (the exe or a translated DLL:
//! its load count includes the static reference), one GetModuleHandleEx pinned, and ntdll,
//! kernel32 and kernelbase (Windows never unloads them) never become unloaded.
// Wine: dlls/ntdll/loader.c LdrUnloadDll / LdrAddRefDll (LDR_ADDREF_DLL_PIN: load count -1),
// import_dll (a DLL's imports hold references)

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
struct Refs {
    /// LoadLibrary count per builtin (Exports' normalized name), for those loaded at least once.
    count: BTreeMap<String, u32>,
    /// Builtins whose count FreeLibrary brought to 0.
    unloaded: BTreeSet<String>,
    /// Builtins GetModuleHandleEx(GET_MODULE_HANDLE_EX_FLAG_PIN) pinned: never unloaded.
    pinned: BTreeSet<String>,
}

/// Builtins Windows keeps for the life of the process whatever FreeLibrary does: every process
/// has ntdll, and kernel32 and kernelbase are loaded for it before the exe runs.
const ALWAYS_LOADED: [&str; 3] = ["ntdll", "kernel32", "kernelbase"];

static REFS: Mutex<Option<Refs>> = Mutex::new(None);

fn refs() -> MutexGuard<'static, Option<Refs>> {
    REFS.lock().unwrap_or_else(|e| e.into_inner())
}

/// LoadLibrary returned builtin `name`: one reference more, and loaded again if it was unloaded.
pub(super) fn loaded(name: &str) {
    let mut g = refs();
    let r = g.get_or_insert_with(Refs::default);
    let n = r.count.entry(name.to_string()).or_insert(0);
    *n = n.saturating_add(1);
    r.unloaded.remove(name);
}

/// GetModuleHandleEx with GET_MODULE_HANDLE_EX_FLAG_PIN: builtin `name` stays loaded for good.
pub(super) fn pin(name: &str) {
    let mut g = refs();
    let r = g.get_or_insert_with(Refs::default);
    r.pinned.insert(name.to_string());
    r.unloaded.remove(name);
}

/// GetModuleHandleEx without GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT: one reference more
/// on a builtin LoadLibrary counted (LdrAddRefDll), which the matching FreeLibrary takes back.
/// A builtin no LoadLibrary counted stays uncounted: it is loaded for good here (the program's
/// static or implicit reference), so neither the reference nor its FreeLibrary may unload it.
pub(super) fn add_ref(name: &str) {
    let mut g = refs();
    let Some(r) = g.as_mut() else { return };
    if r.unloaded.contains(name) {
        return;
    }
    if let Some(n) = r.count.get_mut(name) {
        *n = n.saturating_add(1);
    }
}

/// FreeLibrary of builtin `name`: one reference less, unloaded at the last one unless it is
/// always loaded, pinned, or a program module imports it (`imported`).
pub(super) fn freed(name: &str, imported: impl FnOnce() -> bool) {
    let mut g = refs();
    let Some(r) = g.as_mut() else { return };
    let Some(n) = r.count.get_mut(name) else {
        return;
    };
    let Some(left) = n.checked_sub(1) else {
        return;
    };
    *n = left;
    if left == 0 && !ALWAYS_LOADED.contains(&name) && !r.pinned.contains(name) && !imported() {
        r.unloaded.insert(name.to_string());
        // Windows unmaps the DLL: its handle and functions are gone. Here only GetModuleHandle
        // stops finding it; its code stays resident and GetProcAddress of the old handle still
        // resolves. Imports between builtins aren't known either, so one another builtin
        // imports is unloaded here too.
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "FreeLibrary unloaded a builtin only partly: GetModuleHandle doesn't find it, but its code stays resident and GetProcAddress of the old handle still resolves"
        );
    }
}

/// Whether a program module imports builtin `name`: the exe's image at `exe_base`, or a
/// translated module's (program::bases()).
pub(super) fn program_imports(mem: &runtime::Memory, exe_base: u32, name: &str) -> bool {
    std::iter::once(exe_base)
        .chain(crate::program::bases())
        .any(|base| image_imports(mem, base, name))
}

/// Builtin `name` was unloaded by FreeLibrary (and not loaded since).
pub(super) fn is_unloaded(name: &str) -> bool {
    refs().as_ref().is_some_and(|r| r.unloaded.contains(name))
}

/// The PE image at `base` in guest memory imports `dll` (Exports' normalized name: lowercase,
/// no ".dll"). False when there is no readable image there.
pub(super) fn image_imports(mem: &runtime::Memory, base: u32, dll: &str) -> bool {
    let u32_at = |addr: u32| -> Option<u32> {
        let b = crate::guest::bytes(mem, addr, 4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?))
    };
    let find = || -> Option<bool> {
        let nt = base.checked_add(u32_at(base.checked_add(0x3c)?)?)?;
        if u32_at(nt)? != 0x4550 {
            return None; // "PE\0\0"
        }
        // DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT].VirtualAddress: the optional header (at
        // 0x18) has it at 0x68 in a PE32 image (Magic 0x10b) and 0x78 in a PE32+ one (0x20b).
        let b = crate::guest::bytes(mem, nt.checked_add(0x18)?, 2)?;
        let dir = match u16::from_le_bytes(b.try_into().ok()?) {
            0x10b => 0x68,
            0x20b => 0x78,
            _ => return None,
        };
        let imports = u32_at(nt.checked_add(0x18)?.checked_add(dir)?)?;
        if imports == 0 {
            return Some(false);
        }
        let mut desc = base.checked_add(imports)?;
        // IMAGE_IMPORT_DESCRIPTORs (20 bytes each, Name at 12) up to an all-zero one.
        for _ in 0..1024 {
            let name = u32_at(desc.checked_add(12)?)?;
            if name == 0 {
                return Some(false);
            }
            let at = base.checked_add(name)?;
            let mut s = Vec::new();
            for i in 0..260u32 {
                match crate::guest::bytes(mem, at.checked_add(i)?, 1)?.first() {
                    Some(0) | None => break,
                    Some(&c) => s.push(c.to_ascii_lowercase()),
                }
            }
            let s = String::from_utf8_lossy(&s);
            if s.strip_suffix(".dll").unwrap_or(&s) == dll {
                return Some(true);
            }
            desc = desc.checked_add(20)?;
        }
        Some(false)
    };
    find().unwrap_or(false)
}
