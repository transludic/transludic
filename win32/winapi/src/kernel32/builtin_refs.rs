//! Reference counts of the builtin DLLs a program loads with LoadLibrary. A builtin stays in
//! memory for good, but once FreeLibrary has matched every LoadLibrary of one the program didn't
//! import, it counts as unloaded: GetModuleHandle doesn't find it (NULL, ERROR_MOD_NOT_FOUND)
//! until it is loaded again, as Windows' loader unloads it (LdrUnloadDll at load count 0).
//! A builtin no LoadLibrary counted, or one the executable imports (its load count includes the
//! static reference), never becomes unloaded.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
struct Refs {
    /// LoadLibrary count per builtin (Exports' normalized name), for those loaded at least once.
    count: BTreeMap<String, u32>,
    /// Builtins whose count FreeLibrary brought to 0.
    unloaded: BTreeSet<String>,
}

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

/// FreeLibrary of builtin `name`: one reference less, unloaded at the last one unless the
/// executable imports it (`imported`).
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
    if left == 0 && !imported() {
        r.unloaded.insert(name.to_string());
    }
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
        // IMAGE_OPTIONAL_HEADER32's DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT].VirtualAddress.
        let imports = u32_at(nt.checked_add(0x18 + 0x68)?)?;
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
