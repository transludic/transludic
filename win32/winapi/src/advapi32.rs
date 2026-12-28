// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// IsTextUnicode is a port of Wine's RtlIsTextUnicode; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/ntdll/rtlstr.c:
//   Copyright (C) 1996-1998 Marcus Meissner
//   Copyright (C) 2000      Alexandre Julliard
//   Copyright (C) 2003      Thomas Mertes
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

pub type HKEY = u32;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_BAD_PATHNAME: u32 = 161;
const ERROR_MORE_DATA: u32 = 234;
const ERROR_KEY_DELETED: u32 = 1018;
const ERROR_CHILD_MUST_BE_VOLATILE: u32 = 1021;
const ERROR_DATATYPE_MISMATCH: u32 = 1629;
const ERROR_UNSUPPORTED_TYPE: u32 = 1630;
const KEY_WOW64_MASK: u32 = 0x0300;
const REG_OPTION_VOLATILE: u32 = 1;
/// Synthetic non-zero FILETIME returned by RegQueryInfoKey / RegEnumKeyEx.
const SYNTHETIC_LAST_WRITE: u64 = 0x01d0_0000_0000_0000;

/// A registry to read from, empty unless a program brings one: THESEUS_REGISTRY names a text
/// file of values, one per line, tab-separated: `<key path>\t<value name>\t<type>\t<data>`,
/// where the key path starts with HKLM, HKCU, HKCR, HKU or HKCC, the type is sz, expand_sz or
/// dword (decimal, or hex after 0x), and `#` starts a comment line; the file is UTF-8. Keys and
/// value names are found case-insensitively (Unicode case folding). Text values are kept as
/// UTF-16, as Windows keeps them; the A functions convert through the ANSI code page
/// (Windows-1252).
mod registry {
    use std::{collections::HashMap, sync::Mutex};

    use super::{
        ERROR_ACCESS_DENIED, ERROR_CHILD_MUST_BE_VOLATILE, ERROR_FILE_NOT_FOUND,
        ERROR_INVALID_HANDLE, ERROR_KEY_DELETED, HKEY,
    };

    #[derive(Clone, Default)]
    pub(super) struct ValueEntry {
        pub(super) name: String,
        pub(super) ty: u32,
        pub(super) data: Vec<u8>,
    }

    #[derive(Clone, Default)]
    struct KeyEntry {
        /// Original-case leaf name (e.g. "Software").
        name: String,
        class: String,
        volatile: bool,
        values: HashMap<String, ValueEntry>,
    }

    #[derive(Clone)]
    struct OpenKey {
        path: String,
        deleted: bool,
    }

    /// The processor's key.
    const CPU_KEY: &str = "HKLM\\HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0";

    /// Text as the registry keeps it: UTF-16 with its NUL.
    fn wide_z(t: &str) -> Vec<u8> {
        t.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    #[derive(Default)]
    struct Registry {
        /// Whether the processor key's strings are in (`seed_processor`).
        processor_seeded: bool,
        /// Folded key path -> KeyEntry.
        keys: HashMap<String, KeyEntry>,
        /// Open handles: the key path each stands for (and whether deleted while open).
        open: HashMap<HKEY, OpenKey>,
        next: HKEY,
    }

    static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

    fn load() -> Registry {
        let mut r = Registry {
            // Multiple of 4 so bit 1 (Wine's IS_HKCR) is never set on open handles.
            next: 0x5e00_0004,
            ..Default::default()
        };
        if let Some(path) = host::env_var("THESEUS_REGISTRY") {
            // A guest path (a drive letter or backslashes, e.g. on the web, where the file comes
            // with the game's files) goes through the guest's file tree; any other is a host path.
            let guest = path.as_bytes().get(1) == Some(&b':') || path.contains('\\');
            let data = if guest {
                host::fs::read(crate::kernel32::resolve_path(&path))
            } else {
                host::fs::read(&path)
            };
            // An unreadable file is a configuration error, reported loudly but not a crash: the
            // first registry read can be the CRT's first GetVersion (osversion.rs), before the
            // program's own code (issue 0611). Skip only the file load so standard Windows base
            // keys remain seeded.
            match data {
                Ok(d) => {
                    let text = String::from_utf8_lossy(&d).into_owned();
                    r.parse(&text);
                    log::info!("registry: {} keys from {path}", r.keys.len());
                }
                Err(e) => {
                    log::error!(
                        "THESEUS_REGISTRY {path}: {e}: skipping file (base keys still seeded)"
                    );
                    crate::faked::faked!(
                        kind: "refused",
                        "advapi32",
                        "THESEUS_REGISTRY can't be read: continuing with only default base keys"
                    );
                }
            }
        }
        // Standard empty Windows base keys present on every installation.
        for base in [
            "HKLM\\Software",
            "HKCU\\Software",
            "HKCR\\CLSID",
            "HKU\\.DEFAULT",
            "HKCC\\Software",
        ] {
            r.ensure_path(base, "", false);
        }
        // Windows builds the hardware tree at every boot; no one writes it and it isn't part of
        // a user's registry. Only the processor's key is here. A value the file has under it
        // wins. Its strings come from the program's cpuid: `seed_processor`.
        r.ensure_path(CPU_KEY, "", false);
        r.default_value(
            CPU_KEY,
            "~MHz",
            4, // REG_DWORD
            crate::cpu_info::TSC_MHZ.to_le_bytes().to_vec(),
        );
        r
    }

    /// A dword's data: decimal, or hexadecimal after 0x.
    fn parse_dword(data: &str) -> Option<u32> {
        let data = data.trim();
        match data.strip_prefix("0x").or_else(|| data.strip_prefix("0X")) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => data.parse().ok(),
        }
    }

    /// Collapse repeated/leading/trailing backslashes in a registry subkey path.
    fn normalize_subkey(sub: &str) -> String {
        sub.split('\\')
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("\\")
    }

    impl Registry {
        /// Ensure `raw_path` and every ancestor above it exist in `self.keys`.
        fn ensure_path(&mut self, raw_path: &str, class: &str, volatile: bool) {
            let mut cur = String::new();
            let parts: Vec<&str> = raw_path.split('\\').filter(|p| !p.is_empty()).collect();
            let last_idx = parts.len().saturating_sub(1);
            for (i, part) in parts.iter().enumerate() {
                if !cur.is_empty() {
                    cur.push('\\');
                }
                cur.push_str(&super::fold(part));
                let entry = self.keys.entry(cur.clone()).or_insert_with(|| KeyEntry {
                    name: (*part).to_string(),
                    class: if i == last_idx {
                        class.to_string()
                    } else {
                        String::new()
                    },
                    volatile,
                    values: HashMap::new(),
                });
                if i == last_idx && entry.class.is_empty() && !class.is_empty() {
                    entry.class = class.to_string();
                }
            }
        }

        /// Add the values of a registry file's text (format above); bad lines are logged and
        /// skipped.
        fn parse(&mut self, text: &str) {
            for line in text.lines() {
                if line.trim().is_empty() || line.starts_with('#') {
                    continue;
                }
                let f: Vec<&str> = line.split('\t').collect();
                let [key, name, ty, data] = f[..] else {
                    log::warn!("THESEUS_REGISTRY: bad line {line:?}");
                    continue;
                };
                // Text as Windows stores it: UTF-16 with its NUL (the file's UTF-8 decoded).
                let (ty, bytes) = match ty {
                    "sz" => (1, wide_z(data)),
                    "expand_sz" => (2, wide_z(data)),
                    "dword" => match parse_dword(data) {
                        Some(v) => (4, v.to_le_bytes().to_vec()),
                        None => {
                            log::warn!("THESEUS_REGISTRY: bad dword in {line:?}");
                            continue;
                        }
                    },
                    _ => {
                        log::warn!("THESEUS_REGISTRY: bad type in {line:?}");
                        continue;
                    }
                };
                self.ensure_path(key, "", false);
                let norm_key = super::fold(&normalize_subkey(key));
                self.keys.entry(norm_key).or_default().values.insert(
                    super::fold(name),
                    ValueEntry {
                        name: name.to_string(),
                        ty,
                        data: bytes,
                    },
                );
            }
        }

        /// Give the key `key`, if it is there, the value `name` unless it has one already.
        fn default_value(&mut self, key: &str, name: &str, ty: u32, data: Vec<u8>) {
            if let Some(k) = self.keys.get_mut(&super::fold(key)) {
                k.values
                    .entry(super::fold(name))
                    .or_insert_with(|| ValueEntry {
                        name: name.to_string(),
                        ty,
                        data,
                    });
            }
        }

        fn alloc_handle(&mut self, path: String) -> HKEY {
            if self.next == 0 {
                self.next = 0x5e00_0004;
            }
            let h = self.next;
            self.next = self.next.wrapping_add(4);
            self.open.insert(
                h,
                OpenKey {
                    path,
                    deleted: false,
                },
            );
            h
        }

        /// The key path a handle stands for: Ok(path), Err(ERROR_KEY_DELETED), or
        /// Err(ERROR_INVALID_HANDLE).
        fn resolve(&self, h: HKEY) -> Result<String, u32> {
            if let Some(s) = root(h) {
                return Ok(s.to_string());
            }
            match self.open.get(&h) {
                Some(ok) if ok.deleted => Err(ERROR_KEY_DELETED),
                Some(ok) => Ok(ok.path.clone()),
                None => Err(ERROR_INVALID_HANDLE),
            }
        }

        fn path(&self, h: HKEY) -> Option<String> {
            self.resolve(h).ok()
        }

        fn value(&self, key: HKEY, name: &str) -> Result<Option<(u32, Vec<u8>)>, u32> {
            let path = self.resolve(key)?;
            let v = self
                .keys
                .get(&path)
                .and_then(|k| k.values.get(&super::fold(name)))
                .map(|e| (e.ty, e.data.clone()));
            if path == super::fold(CPU_KEY)
                && super::fold(name) == super::fold("ProcessorNameString")
            {
                crate::faked::faked!(
                    "advapi32",
                    "CentralProcessor\\0 ProcessorNameString: cpuid has no brand string; the family, model and stepping are given"
                );
            }
            log::debug!("registry: {path}\\{name}: {}", v.is_some());
            Ok(v)
        }

        fn direct_subkeys(&self, base: &str) -> Vec<(String, String)> {
            let prefix = format!("{base}\\");
            let mut out: Vec<(String, String)> = self
                .keys
                .iter()
                .filter_map(|(k, entry)| {
                    let rest = k.strip_prefix(&prefix)?;
                    if rest.is_empty() || rest.contains('\\') {
                        return None;
                    }
                    let name = if entry.name.is_empty() {
                        rest.to_string()
                    } else {
                        entry.name.clone()
                    };
                    Some((name, entry.class.clone()))
                })
                .collect();
            out.sort_by(|a, b| a.0.cmp(&b.0));
            out
        }
    }

    fn with<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
        let mut guard = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.get_or_insert_with(load))
    }

    /// Once a run: the processor key's strings, which `read` takes from the program's cpuid.
    pub fn seed_processor(read: impl FnOnce() -> crate::cpu_info::Processor) {
        with(|r| {
            if std::mem::replace(&mut r.processor_seeded, true) {
                return;
            }
            let p = read();
            for (name, text) in [
                ("VendorIdentifier", &p.vendor),
                ("Identifier", &p.identifier),
                ("ProcessorNameString", &p.name),
            ] {
                r.default_value(CPU_KEY, name, 1, wide_z(text)); // REG_SZ
            }
        })
    }

    pub(super) fn root(h: HKEY) -> Option<&'static str> {
        Some(match h {
            0x8000_0000 => "HKCR",
            0x8000_0001 => "HKCU",
            0x8000_0002 => "HKLM",
            0x8000_0003 => "HKU",
            0x8000_0005 => "HKCC",
            _ => return None,
        })
    }

    /// Resolve a handle's validity: Ok(()) if live, Err(ERROR_KEY_DELETED) if deleted while open,
    /// Err(ERROR_INVALID_HANDLE) otherwise.
    pub fn check_handle(key: HKEY) -> Result<(), u32> {
        with(|r| r.resolve(key).map(|_| ()))
    }

    /// Open `sub` under `parent`: a handle if the key, or a key below it, exists.
    pub fn open(parent: HKEY, sub: &str) -> Option<HKEY> {
        with(|r| {
            let base = r.path(parent)?;
            let norm = normalize_subkey(sub);
            let path = if norm.is_empty() {
                base
            } else {
                format!("{base}\\{}", super::fold(&norm))
            };
            let prefix = format!("{path}\\");
            let found = root(parent).is_some() && norm.is_empty()
                || r.keys.keys().any(|k| *k == path || k.starts_with(&prefix));
            log::debug!("registry: open {path}: {found}");
            if !found {
                return None;
            }
            Some(r.alloc_handle(path))
        })
    }

    /// Create `sub` under `parent` (or open it): Ok((handle, existed)) or Err(win32 error).
    pub fn create_with_opts(
        parent: HKEY,
        sub: &str,
        class: &str,
        volatile: bool,
    ) -> Result<(HKEY, bool), u32> {
        with(|r| {
            let base = r.resolve(parent)?;
            let norm = normalize_subkey(sub);
            let path = if norm.is_empty() {
                base.clone()
            } else {
                format!("{base}\\{}", super::fold(&norm))
            };
            let prefix = format!("{path}\\");
            let existed = r.keys.keys().any(|k| *k == path || k.starts_with(&prefix));
            if !existed {
                // Creating a non-volatile subkey under a volatile ancestor is forbidden on Windows
                // (check the deepest existing key on the path, not only the opened handle).
                let mut deepest_volatile = r.keys.get(&base).is_some_and(|k| k.volatile);
                let mut cur = base.clone();
                for part in norm.split('\\').filter(|p| !p.is_empty()) {
                    cur.push('\\');
                    cur.push_str(&super::fold(part));
                    if let Some(entry) = r.keys.get(&cur) {
                        deepest_volatile = entry.volatile;
                    } else {
                        break;
                    }
                }
                if deepest_volatile && !volatile {
                    return Err(ERROR_CHILD_MUST_BE_VOLATILE);
                }
                let raw = if norm.is_empty() {
                    base
                } else {
                    format!("{base}\\{norm}")
                };
                r.ensure_path(&raw, class, volatile);
            }
            let h = r.alloc_handle(path);
            Ok((h, existed))
        })
    }

    pub fn create(parent: HKEY, sub: &str) -> Option<(HKEY, bool)> {
        create_with_opts(parent, sub, "", false).ok()
    }

    /// Delete `sub` under `parent` with its values (in memory, see create).
    pub fn delete(parent: HKEY, sub: &str) -> u32 {
        with(|r| {
            let base = match r.resolve(parent) {
                Ok(p) => p,
                Err(e) => return e,
            };
            let norm = normalize_subkey(sub);
            let path = if norm.is_empty() {
                if root(parent).is_some() {
                    return ERROR_ACCESS_DENIED;
                }
                base
            } else {
                format!("{base}\\{}", super::fold(&norm))
            };
            let prefix = format!("{path}\\");
            if r.keys.keys().any(|k| k.starts_with(&prefix)) {
                return ERROR_ACCESS_DENIED;
            }
            if r.keys.remove(&path).is_none() {
                return ERROR_FILE_NOT_FOUND;
            }
            for open in r.open.values_mut() {
                if open.path == path {
                    open.deleted = true;
                }
            }
            0
        })
    }

    /// Delete a value of an opened key: Err(win32 error) for bad/deleted handle, Ok(false) for
    /// a value it doesn't have.
    pub fn delete_value(key: HKEY, name: &str) -> Result<bool, u32> {
        with(|r| {
            let path = r.resolve(key)?;
            Ok(r.keys
                .get_mut(&path)
                .is_some_and(|k| k.values.remove(&super::fold(name)).is_some()))
        })
    }

    /// Set a value of an opened key (in memory, see create).
    pub fn set_value(key: HKEY, name: &str, ty: u32, data: Vec<u8>) -> u32 {
        with(|r| {
            let path = match r.resolve(key) {
                Ok(p) => p,
                Err(e) => return e,
            };
            crate::faked::faked!(
                kind: "differs",
                "advapi32",
                "RegSetValueEx: the value is kept in memory for the run, not saved (Wine's registry keeps it)"
            );
            log::debug!(
                "registry: set {path}\\{name} (type {ty}, {} bytes)",
                data.len()
            );
            r.keys.entry(path).or_default().values.insert(
                super::fold(name),
                ValueEntry {
                    name: name.to_string(),
                    ty,
                    data,
                },
            );
            0
        })
    }

    /// A value of an opened key, or of a root key (HKEY_LOCAL_MACHINE...) itself.
    pub fn value_checked(key: HKEY, name: &str) -> Result<Option<(u32, Vec<u8>)>, u32> {
        with(|r| r.value(key, name))
    }

    pub fn value(key: HKEY, name: &str) -> Option<(u32, Vec<u8>)> {
        value_checked(key, name).ok().flatten()
    }

    /// Direct child subkeys of `key`: Ok(vec of (name, class)) or Err(win32 error).
    pub fn subkeys(key: HKEY) -> Result<Vec<(String, String)>, u32> {
        with(|r| {
            let path = r.resolve(key)?;
            Ok(r.direct_subkeys(&path))
        })
    }

    /// Key metadata for RegQueryInfoKey: Ok((class, subkeys, values)) or Err(win32 error).
    pub fn info(key: HKEY) -> Result<(String, Vec<(String, String)>, Vec<ValueEntry>), u32> {
        with(|r| {
            let path = r.resolve(key)?;
            let subs = r.direct_subkeys(&path);
            let (class, mut vals) = match r.keys.get(&path) {
                Some(entry) => (
                    entry.class.clone(),
                    entry.values.values().cloned().collect::<Vec<_>>(),
                ),
                None => (String::new(), Vec::new()),
            };
            vals.sort_by(|a, b| a.name.cmp(&b.name));
            Ok((class, subs, vals))
        })
    }

    /// Values of `key` in deterministic order for RegEnumValue.
    pub fn values(key: HKEY) -> Result<Vec<ValueEntry>, u32> {
        with(|r| {
            let path = r.resolve(key)?;
            let mut vals: Vec<ValueEntry> = r
                .keys
                .get(&path)
                .map(|k| k.values.values().cloned().collect())
                .unwrap_or_default();
            vals.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(vals)
        })
    }

    /// Close a key handle: ERROR_INVALID_HANDLE for NULL/unknown, 0 for predefined roots
    /// (>= 0x8000_0000, Wine: dlls/kernelbase/registry.c RegCloseKey) or open handles.
    pub fn close(key: HKEY) -> u32 {
        if key == 0 {
            return ERROR_INVALID_HANDLE;
        }
        if key >= 0x8000_0000 {
            return 0;
        }
        with(|r| {
            if r.open.remove(&key).is_some() {
                0
            } else {
                ERROR_INVALID_HANDLE
            }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// dwords are decimal or 0x hex; garbage is skipped, not 0; a root key's own values
        /// are found, and an opened key's.
        #[test]
        fn file_values() {
            let mut r = Registry::default();
            r.parse(concat!(
                "HKLM\tRootValue\tsz\tat the root\n",
                "HKLM\\Software\\Game\tDec\tdword\t42\n",
                "HKLM\\Software\\Game\tHex\tdword\t0x1F\n",
                "HKLM\\Software\\Game\tJunk\tdword\tlots\n",
                "HKLM\\Software\\Game\tNeg\tdword\t-1\n",
            ));
            let game = &r.keys["HKLM\\SOFTWARE\\GAME"].values;
            assert_eq!(game["DEC"].ty, 4);
            assert_eq!(game["DEC"].data, 42u32.to_le_bytes().to_vec());
            assert_eq!(game["HEX"].ty, 4);
            assert_eq!(game["HEX"].data, 0x1fu32.to_le_bytes().to_vec());
            assert!(!game.contains_key("JUNK"));
            assert!(!game.contains_key("NEG"));
            // HKEY_LOCAL_MACHINE itself.
            let text: Vec<u8> = "at the root\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            assert_eq!(r.value(0x8000_0002, "rootvalue"), Ok(Some((1, text))));
            assert_eq!(r.value(0x8000_0001, "rootvalue"), Ok(None)); // HKCU
            r.open.insert(
                8,
                OpenKey {
                    path: "HKLM\\SOFTWARE\\GAME".into(),
                    deleted: false,
                },
            );
            assert_eq!(
                r.value(8, "HEX"),
                Ok(Some((4, 0x1fu32.to_le_bytes().to_vec())))
            );
        }
    }
}

/// A REG_SZ/REG_EXPAND_SZ value from the registry file (THESEUS_REGISTRY), for winapi's own
/// configuration read the way Wine reads its own (e.g. HKCU\Software\Wine\Version): `None`
/// when the key or value is missing or isn't a string.
pub(crate) fn registry_string(root: HKEY, key: &str, name: &str) -> Option<String> {
    let h = registry::open(root, key)?;
    let v = registry::value(h, name);
    registry::close(h);
    let (ty, data) = v?;
    if ty != 1 && ty != 2 {
        return None;
    }
    // UTF-16 up to its NUL.
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|c| {
            u16::from_le_bytes([
                c.first().copied().unwrap_or(0),
                c.get(1).copied().unwrap_or(0),
            ])
        })
        .take_while(|&u| u != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// For other DLLs (faultrep): RegCreateKey of `sub` under `root`, RegSetValueEx of `name`
/// (type `ty`, `data`), RegCloseKey; the error RegCreateKey gave, or 0.
pub fn create_and_set(root: HKEY, sub: &str, name: &str, ty: u32, data: Vec<u8>) -> u32 {
    let Some((h, _)) = registry::create(root, sub) else {
        return 6; // ERROR_INVALID_HANDLE, as RegCreateKeyExA
    };
    registry::set_value(h, name, ty, data);
    registry::close(h);
    0
}

/// A value of the key `sub` under `root`, if both exist (for other DLLs' tests).
#[cfg(any(test, feature = "test-util"))]
pub fn value_of(root: HKEY, sub: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    let h = registry::open(root, sub)?;
    let v = registry::value(h, name);
    registry::close(h);
    v
}

/// The processor key's strings are what the program's cpuid says, so they are filled in at a
/// registry call, which has the program's context: every call that hands out a key or reads by
/// path does this before it.
fn seed_processor(ctx: &mut Context) {
    registry::seed_processor(|| crate::cpu_info::processor(ctx));
}

// Wine: dlls/kernelbase/registry.c RegCloseKey (NULL or unknown handle -> ERROR_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn RegCloseKey(_ctx: &mut Context, hKey: HKEY) -> u32 /* WIN32_ERROR */ {
    registry::close(hKey)
}

/// GetUserNameA: the user's name ("user") and its size with the NUL in *pcbBuffer; a buffer
/// too small (or none) gets the size needed and ERROR_INSUFFICIENT_BUFFER.
// Wine: dlls/advapi32/advapi.c GetUserNameA (length = the name's with its NUL; `name &&
// length <= *size`: copy, *size = length, TRUE; else *size = length, ERROR_INSUFFICIENT_BUFFER,
// FALSE)
#[win32_derive::dllexport]
pub fn GetUserNameA(
    ctx: &mut Context,
    lpBuffer: crate::Ptr<u8>,
    pcbBuffer: crate::Ptr<u32>,
) -> bool {
    const NAME: &[u8] = b"user\0";
    let length = NAME.len() as u32;
    let size = pcbBuffer.read(&ctx.memory).unwrap_or(0);
    let fits = lpBuffer.addr != 0 && length <= size;
    if fits && !crate::guest::write_bytes(&mut ctx.memory, lpBuffer.addr, NAME) {
        // A buffer outside guest memory: Wine's copy would fault (guest::bad_pointer).
        crate::guest::bad_pointer("GetUserNameA", lpBuffer.addr);
        return false;
    }
    pcbBuffer.write(&mut ctx.memory, length);
    if !fits {
        crate::kernel32::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
    }
    fits
}

// Wine: dlls/kernelbase/registry.c RegCreateKeyExW
#[win32_derive::dllexport]
pub fn RegCreateKeyExW(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32, /* WSTR */
    _Reserved: u32,
    lpClass: u32,               /* WSTR */
    dwOptions: u32,             /* REG_OPEN_CREATE_OPTIONS */
    samDesired: u32,            /* REG_SAM_FLAGS */
    _lpSecurityAttributes: u32, /* SECURITY_ATTRIBUTES */
    phkResult: HKEY,
    lpdwDisposition: u32, /* REG_CREATE_KEY_DISPOSITION */
) -> u32 /* WIN32_ERROR */ {
    create_key(
        ctx,
        "RegCreateKeyExW",
        hKey,
        (lpSubKey, wide_arg),
        (lpClass, wide_arg),
        dwOptions,
        samDesired,
        _Reserved,
        phkResult,
        lpdwDisposition,
    )
}

const ERROR_NO_MORE_ITEMS: u32 = 259;

/// A key or value name as Windows compares them: each UTF-16 unit upcased on its own through
/// RtlUpcaseUnicodeChar's table (l_intl.nls, kernel32 nls upcase_unit): no final-sigma context,
/// U+0131 and U+03C2 stay themselves, surrogate halves are unchanged.
// Wine: server/unicode.c memicmp_strW compares registry names case-insensitively (through
// its lowercase table: the same equality classes as RtlUpcaseUnicodeChar's)
fn fold(s: &str) -> String {
    let units: Vec<u16> = s.encode_utf16().map(crate::kernel32::upcase_unit).collect();
    String::from_utf16_lossy(&units)
}

/// An A function's key or value name through the ANSI code page (Windows-1252), as Wine's
/// RtlAnsiStringToUnicodeString converts it (so "\x80" and a W "\u{20ac}" are one name); empty
/// for NULL or where guest memory ends.
// Wine: dlls/kernelbase/registry.c RegOpenKeyExA/RegQueryValueExA (RtlAnsiStringToUnicodeString)
fn ansi_arg(ctx: &Context, addr: u32) -> String {
    let mut units = Vec::new();
    let mut at = addr;
    while addr != 0
        && let Some(&b) = crate::guest::bytes(&ctx.memory, at, 1).and_then(|s| s.first())
    {
        if b == 0 {
            break;
        }
        units.push(crate::kernel32::cp1252_to_unicode(b));
        at = at.wrapping_add(1);
    }
    String::from_utf16_lossy(&units)
}

/// A W function's key or value name; empty for NULL or where guest memory ends (read unit by
/// unit, bounds-checked like `ansi_arg`: a bad pointer never panics the host).
fn wide_arg(ctx: &Context, addr: u32) -> String {
    let mut units = Vec::new();
    let mut at = addr;
    while addr != 0
        && let Some(u) = crate::guest::bytes(&ctx.memory, at, 2)
            .and_then(|s| Some(u16::from_le_bytes([*s.first()?, *s.get(1)?])))
    {
        if u == 0 {
            break;
        }
        units.push(u);
        at = at.wrapping_add(2);
    }
    String::from_utf16_lossy(&units)
}

/// ANSI (Windows-1252) text as the UTF-16LE bytes the registry keeps (RtlMultiByteToUnicodeN).
fn ansi_to_wide(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .flat_map(|&b| crate::kernel32::cp1252_to_unicode(b).to_le_bytes())
        .collect()
}

/// Stored UTF-16LE text as ANSI bytes (RtlUnicodeToMultiByteN: a character Windows-1252 lacks is
/// its best fit ("\u{141}" as "L"), else '?'; an odd last byte is no character).
fn wide_to_ansi(bytes: &[u8]) -> Vec<u8> {
    bytes
        .chunks_exact(2)
        .map(|c| {
            u16::from_le_bytes([
                c.first().copied().unwrap_or(0),
                c.get(1).copied().unwrap_or(0),
            ])
        })
        .map(crate::kernel32::unicode_to_cp1252_best_fit)
        .collect()
}

/// Read a guest `u32` via checked `user_bytes`, reporting `ERROR_NOACCESS` on bad pointers.
fn read_u32_user(ctx: &Context, call: &str, addr: u32) -> Result<u32, u32> {
    let Some(b) = crate::guest::user_bytes(&ctx.memory, addr, 4) else {
        crate::guest::bad_pointer(call, addr);
        return Err(crate::guest::ERROR_NOACCESS);
    };
    Ok(u32::from_le_bytes([
        b.first().copied().unwrap_or(0),
        b.get(1).copied().unwrap_or(0),
        b.get(2).copied().unwrap_or(0),
        b.get(3).copied().unwrap_or(0),
    ]))
}

/// Write a guest `u32` via checked `write_user`, reporting `ERROR_NOACCESS` on bad pointers.
fn write_u32_user(ctx: &mut Context, call: &str, addr: u32, value: u32) -> Result<(), u32> {
    if crate::guest::write_user(&mut ctx.memory, addr, &value.to_le_bytes()) {
        return Ok(());
    }
    crate::guest::bad_pointer(call, addr);
    Err(crate::guest::ERROR_NOACCESS)
}

/// Write a guest `u64` via checked `write_user`, reporting `ERROR_NOACCESS` on bad pointers.
fn write_u64_user(ctx: &mut Context, call: &str, addr: u32, value: u64) -> Result<(), u32> {
    if crate::guest::write_user(&mut ctx.memory, addr, &value.to_le_bytes()) {
        return Ok(());
    }
    crate::guest::bad_pointer(call, addr);
    Err(crate::guest::ERROR_NOACCESS)
}

/// Write guest bytes via checked `write_user`, reporting `ERROR_NOACCESS` on bad pointers.
fn write_bytes_user(ctx: &mut Context, call: &str, addr: u32, bytes: &[u8]) -> Result<(), u32> {
    if crate::guest::write_user(&mut ctx.memory, addr, bytes) {
        return Ok(());
    }
    crate::guest::bad_pointer(call, addr);
    Err(crate::guest::ERROR_NOACCESS)
}

/// Write `value` through `ptr` unless it is null (an optional out parameter).
fn put(ctx: &mut Context, call: &str, ptr: crate::Ptr<u32>, value: u32) -> Result<(), u32> {
    if ptr.addr != 0 {
        write_u32_user(ctx, call, ptr.addr, value)?;
    }
    Ok(())
}

/// Encode a Rust string to ANSI (Windows-1252) bytes without trailing NUL.
fn str_to_ansi(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .map(crate::kernel32::unicode_to_cp1252_best_fit)
        .collect()
}

/// Encode a Rust string to UTF-16 code units without trailing NUL.
fn str_to_wide_units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Write a NUL-terminated ANSI or UTF-16 string into `buf` (already capacity-checked).
fn write_nul_name_user(
    ctx: &mut Context,
    call: &str,
    buf: u32,
    s: &str,
    wide: bool,
) -> Result<u32, u32> {
    if wide {
        let units = str_to_wide_units(s);
        let len = units.len() as u32;
        if buf != 0 {
            let bytes: Vec<u8> = units
                .iter()
                .chain(std::iter::once(&0u16))
                .flat_map(|u| u.to_le_bytes())
                .collect();
            write_bytes_user(ctx, call, buf, &bytes)?;
        }
        Ok(len)
    } else {
        let mut bytes = str_to_ansi(s);
        let len = bytes.len() as u32;
        if buf != 0 {
            bytes.push(0);
            write_bytes_user(ctx, call, buf, &bytes)?;
        }
        Ok(len)
    }
}

#[allow(clippy::too_many_arguments)]
fn query_info_key(
    ctx: &mut Context,
    hKey: HKEY,
    lpClass: u32,
    lpcchClass: u32,
    lpReserved: u32,
    lpcSubKeys: crate::Ptr<u32>,
    lpcbMaxSubKeyLen: crate::Ptr<u32>,
    lpcbMaxClassLen: crate::Ptr<u32>,
    lpcValues: crate::Ptr<u32>,
    lpcbMaxValueNameLen: crate::Ptr<u32>,
    lpcbMaxValueLen: crate::Ptr<u32>,
    lpcbSecurityDescriptor: crate::Ptr<u32>,
    lpftLastWriteTime: u32,
    wide: bool,
) -> u32 {
    let call = if wide {
        "RegQueryInfoKeyW"
    } else {
        "RegQueryInfoKeyA"
    };
    if lpReserved != 0 || (lpClass != 0 && lpcchClass == 0) {
        return ERROR_INVALID_PARAMETER;
    }
    let (class, subs, vals) = match registry::info(hKey) {
        Ok(info) => info,
        Err(e) => return e,
    };
    let name_len = |s: &str| -> u32 {
        if wide {
            s.encode_utf16().count() as u32
        } else {
            str_to_ansi(s).len() as u32
        }
    };
    let max_subkey_len = subs.iter().map(|(n, _)| name_len(n)).max().unwrap_or(0);
    let max_class_len = subs.iter().map(|(_, c)| name_len(c)).max().unwrap_or(0);
    let max_val_name_len = vals.iter().map(|v| name_len(&v.name)).max().unwrap_or(0);
    // Wine: dlls/kernelbase/registry.c RegQueryInfoKeyA/W always return the stored UTF-16 byte
    // length (info->MaxValueDataLen) for lpcbMaxValueLen.
    let max_val_len = vals.iter().map(|v| v.data.len() as u32).max().unwrap_or(0);

    for (ptr, val) in [
        (lpcSubKeys, subs.len() as u32),
        (lpcbMaxSubKeyLen, max_subkey_len),
        (lpcbMaxClassLen, max_class_len),
        (lpcValues, vals.len() as u32),
        (lpcbMaxValueNameLen, max_val_name_len),
        (lpcbMaxValueLen, max_val_len),
    ] {
        if let Err(e) = put(ctx, call, ptr, val) {
            return e;
        }
    }
    if lpcbSecurityDescriptor.addr != 0 {
        crate::faked::faked!(
            "advapi32",
            "RegQueryInfoKey: lpcbSecurityDescriptor reports a synthetic size of 64"
        );
        if let Err(e) = put(ctx, call, lpcbSecurityDescriptor, 64) {
            return e;
        }
    }
    if lpftLastWriteTime != 0 {
        crate::faked::faked!(
            "advapi32",
            "RegQueryInfoKey: lpftLastWriteTime returns a fixed synthetic FILETIME"
        );
        if let Err(e) = write_u64_user(ctx, call, lpftLastWriteTime, SYNTHETIC_LAST_WRITE) {
            return e;
        }
    }
    // Wine: dlls/kernelbase/registry.c RegQueryInfoKeyW/A only write into lpClass when both
    // lpClass != NULL and *lpcchClass != 0; when *lpcchClass == 0 they return ERROR_SUCCESS
    // and write only the class length.
    if lpcchClass != 0 {
        let cap = match read_u32_user(ctx, call, lpcchClass) {
            Ok(v) => v as usize,
            Err(e) => return e,
        };
        if lpClass != 0 && cap > 0 {
            if wide {
                let units = str_to_wide_units(&class);
                let len = units.len() as u32;
                if units.len().saturating_add(1) > cap {
                    if let Err(e) = write_u32_user(ctx, call, lpcchClass, len) {
                        return e;
                    }
                    return ERROR_INSUFFICIENT_BUFFER;
                }
                if let Err(e) = write_nul_name_user(ctx, call, lpClass, &class, true) {
                    return e;
                }
                if let Err(e) = write_u32_user(ctx, call, lpcchClass, len) {
                    return e;
                }
            } else {
                let bytes = str_to_ansi(&class);
                if bytes.len() >= cap {
                    let take = cap.saturating_sub(1);
                    let mut trunc = bytes.get(..take).unwrap_or(&[]).to_vec();
                    trunc.push(0);
                    if let Err(e) = write_bytes_user(ctx, call, lpClass, &trunc) {
                        return e;
                    }
                    if let Err(e) = write_u32_user(ctx, call, lpcchClass, take as u32) {
                        return e;
                    }
                    return ERROR_MORE_DATA;
                }
                let len = bytes.len() as u32;
                if let Err(e) = write_nul_name_user(ctx, call, lpClass, &class, false) {
                    return e;
                }
                if let Err(e) = write_u32_user(ctx, call, lpcchClass, len) {
                    return e;
                }
            }
        } else {
            let len = name_len(&class);
            if let Err(e) = write_u32_user(ctx, call, lpcchClass, len) {
                return e;
            }
        }
    }
    0
}

/// RegQueryInfoKeyA: queries real subkey/value counts, max lengths, and class from the in-memory registry.
// Wine: dlls/kernelbase/registry.c RegQueryInfoKeyA
#[win32_derive::dllexport]
pub fn RegQueryInfoKeyA(
    ctx: &mut Context,
    hKey: HKEY,
    lpClass: crate::Ptr<u8>,
    lpcchClass: crate::Ptr<u32>,
    lpReserved: u32,
    lpcSubKeys: crate::Ptr<u32>,
    lpcbMaxSubKeyLen: crate::Ptr<u32>,
    lpcbMaxClassLen: crate::Ptr<u32>,
    lpcValues: crate::Ptr<u32>,
    lpcbMaxValueNameLen: crate::Ptr<u32>,
    lpcbMaxValueLen: crate::Ptr<u32>,
    lpcbSecurityDescriptor: crate::Ptr<u32>,
    lpftLastWriteTime: u32, /* FILETIME */
) -> u32 /* WIN32_ERROR */ {
    query_info_key(
        ctx,
        hKey,
        lpClass.addr,
        lpcchClass.addr,
        lpReserved,
        lpcSubKeys,
        lpcbMaxSubKeyLen,
        lpcbMaxClassLen,
        lpcValues,
        lpcbMaxValueNameLen,
        lpcbMaxValueLen,
        lpcbSecurityDescriptor,
        lpftLastWriteTime,
        false,
    )
}

/// RegQueryInfoKeyW: wide variant of RegQueryInfoKeyA.
// Wine: dlls/kernelbase/registry.c RegQueryInfoKeyW
#[win32_derive::dllexport]
pub fn RegQueryInfoKeyW(
    ctx: &mut Context,
    hKey: HKEY,
    lpClass: crate::Ptr<u16>,
    lpcchClass: crate::Ptr<u32>,
    lpReserved: u32,
    lpcSubKeys: crate::Ptr<u32>,
    lpcbMaxSubKeyLen: crate::Ptr<u32>,
    lpcbMaxClassLen: crate::Ptr<u32>,
    lpcValues: crate::Ptr<u32>,
    lpcbMaxValueNameLen: crate::Ptr<u32>,
    lpcbMaxValueLen: crate::Ptr<u32>,
    lpcbSecurityDescriptor: crate::Ptr<u32>,
    lpftLastWriteTime: u32, /* FILETIME */
) -> u32 /* WIN32_ERROR */ {
    query_info_key(
        ctx,
        hKey,
        lpClass.addr,
        lpcchClass.addr,
        lpReserved,
        lpcSubKeys,
        lpcbMaxSubKeyLen,
        lpcbMaxClassLen,
        lpcValues,
        lpcbMaxValueNameLen,
        lpcbMaxValueLen,
        lpcbSecurityDescriptor,
        lpftLastWriteTime,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn enum_key_ex(
    ctx: &mut Context,
    hKey: HKEY,
    dwIndex: u32,
    lpName: u32,
    lpcchName: u32,
    lpReserved: u32,
    lpClass: u32,
    lpcchClass: u32,
    lpftLastWriteTime: u32,
    wide: bool,
) -> u32 {
    let call = if wide {
        "RegEnumKeyExW"
    } else {
        "RegEnumKeyExA"
    };
    // Wine: dlls/kernelbase/registry.c RegEnumKeyExW/A ignore lpClass when lpcchClass is NULL.
    if lpReserved != 0 || lpName == 0 || lpcchName == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let subs = match registry::subkeys(hKey) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let Some((name, class)) = subs.get(dwIndex as usize) else {
        return ERROR_NO_MORE_ITEMS;
    };
    let cap_name = match read_u32_user(ctx, call, lpcchName) {
        Ok(v) => v as usize,
        Err(e) => return e,
    };
    let cap_class = if lpcchClass != 0 {
        match read_u32_user(ctx, call, lpcchClass) {
            Ok(v) => v as usize,
            Err(e) => return e,
        }
    } else {
        0
    };
    let name_len = if wide {
        name.encode_utf16().count()
    } else {
        str_to_ansi(name).len()
    };
    let class_len = if wide {
        class.encode_utf16().count()
    } else {
        str_to_ansi(class).len()
    };
    // Check both buffer sizes before writing name or class.
    if cap_name <= name_len || (lpClass != 0 && lpcchClass != 0 && cap_class <= class_len) {
        if lpftLastWriteTime != 0 {
            crate::faked::faked!(
                "advapi32",
                "RegEnumKeyEx: lpftLastWriteTime returns a fixed synthetic FILETIME"
            );
            if let Err(e) = write_u64_user(ctx, call, lpftLastWriteTime, SYNTHETIC_LAST_WRITE) {
                return e;
            }
        }
        return ERROR_MORE_DATA;
    }
    if let Err(e) = write_nul_name_user(ctx, call, lpName, name, wide) {
        return e;
    }
    if let Err(e) = write_u32_user(ctx, call, lpcchName, name_len as u32) {
        return e;
    }
    if lpcchClass != 0 {
        if lpClass != 0
            && let Err(e) = write_nul_name_user(ctx, call, lpClass, class, wide)
        {
            return e;
        }
        if let Err(e) = write_u32_user(ctx, call, lpcchClass, class_len as u32) {
            return e;
        }
    }
    if lpftLastWriteTime != 0 {
        crate::faked::faked!(
            "advapi32",
            "RegEnumKeyEx: lpftLastWriteTime returns a fixed synthetic FILETIME"
        );
        if let Err(e) = write_u64_user(ctx, call, lpftLastWriteTime, SYNTHETIC_LAST_WRITE) {
            return e;
        }
    }
    0
}

/// RegEnumKeyExA: enumerates direct child subkeys of `hKey`.
// Wine: dlls/kernelbase/registry.c RegEnumKeyExA
#[win32_derive::dllexport]
pub fn RegEnumKeyExA(
    ctx: &mut Context,
    hKey: HKEY,
    dwIndex: u32,
    lpName: u32,
    lpcchName: u32,
    lpReserved: u32,
    lpClass: u32,
    lpcchClass: u32,
    lpftLastWriteTime: u32,
) -> u32 /* WIN32_ERROR */ {
    enum_key_ex(
        ctx,
        hKey,
        dwIndex,
        lpName,
        lpcchName,
        lpReserved,
        lpClass,
        lpcchClass,
        lpftLastWriteTime,
        false,
    )
}

/// RegEnumKeyExW: wide variant of RegEnumKeyExA.
// Wine: dlls/kernelbase/registry.c RegEnumKeyExW
#[win32_derive::dllexport]
pub fn RegEnumKeyExW(
    ctx: &mut Context,
    hKey: HKEY,
    dwIndex: u32,
    lpName: u32,
    lpcchName: u32,
    lpReserved: u32,
    lpClass: u32,
    lpcchClass: u32,
    lpftLastWriteTime: u32,
) -> u32 /* WIN32_ERROR */ {
    enum_key_ex(
        ctx,
        hKey,
        dwIndex,
        lpName,
        lpcchName,
        lpReserved,
        lpClass,
        lpcchClass,
        lpftLastWriteTime,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn enum_value(
    ctx: &mut Context,
    hKey: HKEY,
    dwIndex: u32,
    lpValueName: u32,
    lpcchValueName: u32,
    lpReserved: u32,
    lpType: u32,
    lpData: u32,
    lpcbData: u32,
    wide: bool,
) -> u32 {
    let call = if wide {
        "RegEnumValueW"
    } else {
        "RegEnumValueA"
    };
    if lpReserved != 0 || lpValueName == 0 || lpcchValueName == 0 || (lpData != 0 && lpcbData == 0)
    {
        return ERROR_INVALID_PARAMETER;
    }
    let vals = match registry::values(hKey) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let Some(entry) = vals.get(dwIndex as usize) else {
        return ERROR_NO_MORE_ITEMS;
    };
    let data: Vec<u8> = if !wide && is_text(entry.ty) {
        wide_to_ansi(&entry.data)
    } else {
        entry.data.clone()
    };
    let cap_name = match read_u32_user(ctx, call, lpcchValueName) {
        Ok(v) => v as usize,
        Err(e) => return e,
    };
    let cap_data = if lpcbData != 0 {
        match read_u32_user(ctx, call, lpcbData) {
            Ok(v) => v as usize,
            Err(e) => return e,
        }
    } else {
        0
    };
    if lpType != 0
        && let Err(e) = write_u32_user(ctx, call, lpType, entry.ty)
    {
        return e;
    }
    if lpcbData != 0
        && let Err(e) = write_u32_user(ctx, call, lpcbData, data.len() as u32)
    {
        return e;
    }
    let name_units = if wide {
        entry.name.encode_utf16().count()
    } else {
        str_to_ansi(&entry.name).len()
    };
    if !wide {
        // Wine: dlls/kernelbase/registry.c RegEnumValueA checks data capacity before writing the
        // name, and leaves *lpcchValueName unchanged on ERROR_MORE_DATA (tests/registry.c:543).
        if lpData != 0 && cap_data < data.len() {
            return ERROR_MORE_DATA;
        }
        if cap_name <= name_units {
            return ERROR_MORE_DATA;
        }
        if let Err(e) = write_nul_name_user(ctx, call, lpValueName, &entry.name, false) {
            return e;
        }
        if let Err(e) = write_u32_user(ctx, call, lpcchValueName, name_units as u32) {
            return e;
        }
    } else {
        // Wine: dlls/kernelbase/registry.c RegEnumValueW checks name capacity first (leaving
        // *lpcchValueName unchanged on overflow), writes the name, then checks data capacity.
        if cap_name <= name_units {
            return ERROR_MORE_DATA;
        }
        if let Err(e) = write_nul_name_user(ctx, call, lpValueName, &entry.name, true) {
            return e;
        }
        if let Err(e) = write_u32_user(ctx, call, lpcchValueName, name_units as u32) {
            return e;
        }
        if lpData != 0 && cap_data < data.len() {
            return ERROR_MORE_DATA;
        }
    }
    if lpData != 0 && !data.is_empty() {
        if let Err(e) = write_bytes_user(ctx, call, lpData, &data) {
            return e;
        }
        // Wine: dlls/kernelbase/registry.c RegEnumValueA/W append an uncounted NUL to text values
        // stored without one when the caller's buffer has room for it.
        if is_text(entry.ty) {
            let unit = if wide { 2 } else { 1 };
            let last = data.len().checked_sub(unit).and_then(|at| data.get(at..));
            let unterminated = last.is_some_and(|l| l.iter().any(|&b| b != 0));
            if unterminated && data.len().saturating_add(unit) <= cap_data {
                let end = lpData.wrapping_add(data.len() as u32);
                if let Err(e) =
                    write_bytes_user(ctx, call, end, if wide { &[0u8, 0] } else { &[0u8] })
                {
                    return e;
                }
            }
        }
    }
    0
}

/// RegEnumValueA: enumerates values of `hKey`.
// Wine: dlls/kernelbase/registry.c RegEnumValueA
#[win32_derive::dllexport]
pub fn RegEnumValueA(
    ctx: &mut Context,
    hKey: HKEY,
    dwIndex: u32,
    lpValueName: u32,
    lpcchValueName: u32,
    lpReserved: u32,
    lpType: u32,
    lpData: u32,
    lpcbData: u32,
) -> u32 {
    enum_value(
        ctx,
        hKey,
        dwIndex,
        lpValueName,
        lpcchValueName,
        lpReserved,
        lpType,
        lpData,
        lpcbData,
        false,
    )
}

/// RegEnumValueW: wide variant of RegEnumValueA.
// Wine: dlls/kernelbase/registry.c RegEnumValueW
#[win32_derive::dllexport]
pub fn RegEnumValueW(
    ctx: &mut Context,
    hKey: HKEY,
    dwIndex: u32,
    lpValueName: u32,
    lpcchValueName: u32,
    lpReserved: u32,
    lpType: u32,
    lpData: u32,
    lpcbData: u32,
) -> u32 {
    enum_value(
        ctx,
        hKey,
        dwIndex,
        lpValueName,
        lpcchValueName,
        lpReserved,
        lpType,
        lpData,
        lpcbData,
        true,
    )
}

fn query_legacy_value(
    ctx: &mut Context,
    hKey: HKEY,
    sub: &str,
    lpData: u32,
    lpcbData: u32,
    wide: bool,
) -> u32 {
    let call = if wide {
        "RegQueryValueW"
    } else {
        "RegQueryValueA"
    };
    if hKey == 0 {
        return ERROR_INVALID_HANDLE;
    }
    if lpData != 0 && lpcbData == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if let Err(e) = registry::check_handle(hKey) {
        return e;
    }
    let (target, owned) = if sub.is_empty() {
        (hKey, false)
    } else {
        match registry::open(hKey, sub) {
            Some(h) => (h, true),
            None => return ERROR_FILE_NOT_FOUND,
        }
    };
    let ret = match registry::value_checked(target, "") {
        Ok(Some((ty, raw))) => {
            let data = if !wide && is_text(ty) {
                wide_to_ansi(&raw)
            } else {
                raw
            };
            if lpcbData != 0 {
                match read_u32_user(ctx, call, lpcbData) {
                    Err(e) => e,
                    Ok(room) => match write_u32_user(ctx, call, lpcbData, data.len() as u32) {
                        Err(e) => e,
                        Ok(()) => {
                            if lpData != 0 {
                                if (room as usize) < data.len() {
                                    ERROR_MORE_DATA
                                } else {
                                    match write_bytes_user(ctx, call, lpData, &data) {
                                        Ok(()) => 0,
                                        Err(e) => e,
                                    }
                                }
                            } else {
                                0
                            }
                        }
                    },
                }
            } else {
                0
            }
        }
        Ok(None) => {
            // Default value on an existing key with no default value is an empty string (1 or 2 bytes).
            let empty: &[u8] = if wide { &[0, 0] } else { &[0] };
            if lpcbData != 0 {
                match read_u32_user(ctx, call, lpcbData) {
                    Err(e) => e,
                    Ok(room) => match write_u32_user(ctx, call, lpcbData, empty.len() as u32) {
                        Err(e) => e,
                        Ok(()) => {
                            if lpData != 0 {
                                if (room as usize) < empty.len() {
                                    ERROR_MORE_DATA
                                } else {
                                    match write_bytes_user(ctx, call, lpData, empty) {
                                        Ok(()) => 0,
                                        Err(e) => e,
                                    }
                                }
                            } else {
                                0
                            }
                        }
                    },
                }
            } else {
                0
            }
        }
        Err(e) => e,
    };
    if owned {
        registry::close(target);
    }
    ret
}

/// RegQueryValueA: legacy API reading the default value of `hKey` or `lpSubKey`.
// Wine: dlls/advapi32/registry.c RegQueryValueA
#[win32_derive::dllexport]
pub fn RegQueryValueA(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32,
    lpData: u32,
    lpcbData: u32,
) -> u32 /* WIN32_ERROR */ {
    let sub = ansi_arg(ctx, lpSubKey);
    query_legacy_value(ctx, hKey, &sub, lpData, lpcbData, false)
}

/// RegQueryValueW: wide legacy API reading the default value of `hKey` or `lpSubKey`.
// Wine: dlls/advapi32/registry.c RegQueryValueW
#[win32_derive::dllexport]
pub fn RegQueryValueW(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32,
    lpData: u32,
    lpcbData: u32,
) -> u32 /* WIN32_ERROR */ {
    let sub = wide_arg(ctx, lpSubKey);
    query_legacy_value(ctx, hKey, &sub, lpData, lpcbData, true)
}

/// RegSetValueA: legacy API setting the default REG_SZ value of `hKey` or `lpSubKey`.
// Wine: dlls/advapi32/registry.c RegSetValueA (dwType must be REG_SZ, lpData != NULL)
#[win32_derive::dllexport]
pub fn RegSetValueA(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32,
    dwType: u32,
    lpData: u32,
    cbData: u32,
) -> u32 {
    let _ = cbData;
    if dwType != 1 || lpData == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let sub = ansi_arg(ctx, lpSubKey);
    let (target, owned) = if sub.is_empty() {
        if let Err(e) = registry::check_handle(hKey) {
            return e;
        }
        (hKey, false)
    } else {
        match registry::create_with_opts(hKey, &sub, "", false) {
            Ok((h, _)) => (h, true),
            Err(e) => return e,
        }
    };
    let mut ansi = Vec::new();
    let mut at = lpData;
    loop {
        let Some(&b) = crate::guest::user_bytes(&ctx.memory, at, 1).and_then(|s| s.first()) else {
            if owned {
                registry::close(target);
            }
            crate::guest::bad_pointer("RegSetValueA", at);
            return crate::guest::ERROR_NOACCESS;
        };
        ansi.push(b);
        if b == 0 {
            break;
        }
        at = at.wrapping_add(1);
    }
    let rc = registry::set_value(target, "", 1, ansi_to_wide(&ansi));
    if owned {
        registry::close(target);
    }
    rc
}

/// RegSetValueW: wide legacy API setting the default REG_SZ value of `hKey` or `lpSubKey`.
// Wine: dlls/advapi32/registry.c RegSetValueW (dwType must be REG_SZ, lpData != NULL)
#[win32_derive::dllexport]
pub fn RegSetValueW(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32,
    dwType: u32,
    lpData: u32,
    cbData: u32,
) -> u32 {
    let _ = cbData;
    if dwType != 1 || lpData == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let sub = wide_arg(ctx, lpSubKey);
    let (target, owned) = if sub.is_empty() {
        if let Err(e) = registry::check_handle(hKey) {
            return e;
        }
        (hKey, false)
    } else {
        match registry::create_with_opts(hKey, &sub, "", false) {
            Ok((h, _)) => (h, true),
            Err(e) => return e,
        }
    };
    let mut bytes = Vec::new();
    let mut at = lpData;
    loop {
        let Some(unit) = crate::guest::user_bytes(&ctx.memory, at, 2) else {
            if owned {
                registry::close(target);
            }
            crate::guest::bad_pointer("RegSetValueW", at);
            return crate::guest::ERROR_NOACCESS;
        };
        let lo = unit.first().copied().unwrap_or(0);
        let hi = unit.get(1).copied().unwrap_or(0);
        bytes.push(lo);
        bytes.push(hi);
        if lo == 0 && hi == 0 {
            break;
        }
        at = at.wrapping_add(2);
    }
    let rc = registry::set_value(target, "", 1, bytes);
    if owned {
        registry::close(target);
    }
    rc
}

/// RegOpenKeyExA. Keys exist where the registry file (THESEUS_REGISTRY) has values below them;
/// reporting success without a key had Red Alert go on to read values through unimplemented
/// calls (RegQueryValueA, RegEnumKeyExA).
// provenance: wine-informed dlls/kernelbase/registry.c RegOpenKeyExA
// Wine: dlls/kernelbase/registry.c RegOpenKeyExA
#[win32_derive::dllexport]
pub fn RegOpenKeyExA(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32, /* STR */
    _ulOptions: u32,
    samDesired: u32, /* REG_SAM_FLAGS */
    phkResult: HKEY,
) -> u32 /* WIN32_ERROR */ {
    let sub = ansi_arg(ctx, lpSubKey);
    open_key(
        ctx,
        "RegOpenKeyExA",
        hKey,
        &sub,
        samDesired,
        phkResult,
        true,
    )
}

/// Store a key handle through a result pointer (pointer-sized: guest::write_handle); false
/// (logged) if it isn't guest memory the program may write (Wine's store would fault:
/// guest::bad_pointer).
fn store_key(ctx: &mut Context, call: &str, at: u32, h: HKEY) -> bool {
    if crate::guest::write_handle(ctx, at, h) {
        return true;
    }
    crate::guest::bad_pointer(call, at);
    false
}

/// RegOpenKeyEx(A/W) once the subkey's name is read; `ansi`: the A function, where Win95
/// ignores the access mask.
// provenance: wine-informed dlls/kernelbase/registry.c RegOpenKeyExA/RegOpenKeyExW
fn open_key(
    ctx: &mut Context,
    call: &str,
    hKey: HKEY,
    sub: &str,
    samDesired: u32,
    phkResult: u32,
    ansi: bool,
) -> u32 {
    // Wine: RegOpenKeyExA(NULL, ...) fails with ERROR_INVALID_HANDLE without modifying *phkResult.
    if hKey == 0 {
        if phkResult == 0 && !ansi {
            return ERROR_INVALID_PARAMETER;
        }
        return ERROR_INVALID_HANDLE;
    }
    // Wine: dlls/kernelbase/registry.c RegOpenKeyExA/W: empty/NULL subkey on a special root
    // returns that root itself; a single leading backslash is stripped ONLY on HKEY_CLASSES_ROOT
    // (so HKCR + "\\" opens a new handle to HKCR, and HKCR + "\\CLSID" opens CLSID, while other
    // roots and double leading backslashes fail with ERROR_BAD_PATHNAME).
    if phkResult != 0 && sub.is_empty() && registry::root(hKey).is_some() {
        return if store_key(ctx, call, phkResult, hKey) {
            0
        } else {
            crate::guest::ERROR_NOACCESS
        };
    }
    // Wine: RegOpenKeyExW refuses a NULL result pointer (ERROR_INVALID_PARAMETER); the A
    // function's NtOpenKeyEx stores through it (a fault: ERROR_NOACCESS, bad_pointer below).
    if phkResult == 0 && !ansi {
        return ERROR_INVALID_PARAMETER;
    }
    // Wine: Win95 ignores the access mask (!is_version_nt(): MAXIMUM_ALLOWED), in the A function.
    const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
    let nt = crate::kernel32::osversion::rtl_version().platform == 2; // VER_PLATFORM_WIN32_NT
    let access = if nt || !ansi {
        samDesired
    } else {
        MAXIMUM_ALLOWED
    };
    if !store_key(ctx, call, phkResult, 0) {
        return crate::guest::ERROR_NOACCESS;
    }
    if let Err(e) = registry::check_handle(hKey) {
        return e;
    }
    let sub = if hKey == 0x8000_0000 {
        sub.strip_prefix('\\').unwrap_or(sub)
    } else {
        sub
    };
    if sub.starts_with('\\') {
        return ERROR_BAD_PATHNAME;
    }
    if samDesired & KEY_WOW64_MASK != 0 {
        crate::faked::faked!(
            "advapi32",
            "RegOpenKeyEx: WOW64 registry view flags (KEY_WOW64_32KEY/64KEY) are ignored"
        );
    }
    seed_processor(ctx);
    let Some(h) = registry::open(hKey, sub) else {
        return ERROR_FILE_NOT_FOUND;
    };
    if access & !KEY_WOW64_MASK == 0 {
        registry::close(h);
        return ERROR_ACCESS_DENIED;
    }
    if !store_key(ctx, call, phkResult, h) {
        registry::close(h);
        return crate::guest::ERROR_NOACCESS;
    }
    0
}

// Wine: dlls/kernelbase/registry.c RegQueryValueExA
#[win32_derive::dllexport]
pub fn RegQueryValueExA(
    ctx: &mut Context,
    hKey: HKEY,
    lpValueName: u32, /* STR */
    _lpReserved: u32,
    lpType: u32, /* REG_VALUE_TYPE */
    lpData: u32,
    lpcbData: u32,
) -> u32 /* WIN32_ERROR */ {
    let name = ansi_arg(ctx, lpValueName);
    query_value(
        ctx,
        hKey,
        &name,
        _lpReserved,
        lpType,
        lpData,
        lpcbData,
        false,
    )
}

/// Whether a value of type `ty` holds text (REG_SZ, REG_EXPAND_SZ, REG_MULTI_SZ): kept as
/// UTF-16 and converted through the ANSI code page for the A functions, as Wine and Windows do.
fn is_text(ty: u32) -> bool {
    matches!(ty, 1 | 2 | 7)
}

/// RegQueryValueEx(A/W) once the value's name is read; `wide`: text values as UTF-16.
#[allow(clippy::too_many_arguments)]
fn query_value(
    ctx: &mut Context,
    hKey: HKEY,
    name: &str,
    _lpReserved: u32,
    lpType: u32,
    lpData: u32,
    lpcbData: u32,
    wide: bool,
) -> u32 {
    let call = if wide {
        "RegQueryValueExW"
    } else {
        "RegQueryValueExA"
    };
    if (lpData != 0 && lpcbData == 0) || _lpReserved != 0 {
        return ERROR_INVALID_PARAMETER;
    }
    // provenance: wine-informed dlls/kernelbase/registry.c get_special_root_hkey (RegQueryValueExA)
    // Wine: get_special_root_hkey(NULL) fails before anything is stored: ERROR_INVALID_HANDLE
    // with *type and *count untouched (a NULL key, as RegOpenKeyExA's failure leaves).
    if hKey == 0 {
        return ERROR_INVALID_HANDLE;
    }
    // Read caller's buffer length BEFORE writing *lpType (handles aliased lpType == lpcbData).
    let room = if lpcbData != 0 {
        match read_u32_user(ctx, call, lpcbData) {
            Ok(v) => v as usize,
            Err(e) => return e,
        }
    } else {
        0
    };
    if lpType != 0
        && let Err(e) = write_u32_user(ctx, call, lpType, 0)
    {
        return e;
    }
    if lpData == 0
        && lpcbData != 0
        && let Err(e) = write_u32_user(ctx, call, lpcbData, 0)
    {
        return e;
    }
    // provenance: wine-informed dlls/kernelbase/registry.c RegQueryValueExA (NtQueryValueKey on an unopened key)
    // Wine: any other key that isn't open fails in NtQueryValueKey, after the stores above.
    let val = match registry::value_checked(hKey, name) {
        Ok(Some(v)) => v,
        Ok(None) => return ERROR_FILE_NOT_FOUND,
        Err(e) => return e,
    };
    let (ty, data) = val;
    // The A functions get text in the ANSI code page (Wine: RtlUnicodeToMultiByteN).
    let text = is_text(ty);
    let data: Vec<u8> = if !wide && text {
        wide_to_ansi(&data)
    } else {
        data
    };
    if lpType != 0
        && let Err(e) = write_u32_user(ctx, call, lpType, ty)
    {
        return e;
    }
    if lpcbData == 0 {
        return 0;
    }
    if let Err(e) = write_u32_user(ctx, call, lpcbData, data.len() as u32) {
        return e;
    }
    if lpData == 0 {
        return 0;
    }
    if room < data.len() {
        return ERROR_MORE_DATA;
    }
    // Wine: dlls/kernelbase/registry.c RegQueryValueExA -> NtQueryValueKey, whose user-buffer check returns
    // STATUS_ACCESS_VIOLATION: ERROR_NOACCESS (guest::bad_pointer).
    if let Err(e) = write_bytes_user(ctx, call, lpData, &data) {
        return e;
    }
    // Text not ending in a NUL gets one where the buffer has room for it, uncounted (Wine:
    // RegQueryValueExW "NT appends a \0" when total <= *count - sizeof(WCHAR) and the last
    // WCHAR isn't 0; RegQueryValueExA when len < *count and the last byte isn't 0).
    if text {
        let unit = if wide { 2 } else { 1 };
        let last = data.len().checked_sub(unit).and_then(|at| data.get(at..));
        let unterminated = last.is_some_and(|l| l.iter().any(|&b| b != 0));
        if unterminated && data.len().saturating_add(unit) <= room {
            let end = lpData.wrapping_add(data.len() as u32);
            if let Err(e) = write_bytes_user(ctx, call, end, if wide { &[0u8, 0] } else { &[0u8] })
            {
                return e;
            }
        }
    }
    0
}

// Wine: dlls/kernelbase/registry.c RegQueryValueExW
#[win32_derive::dllexport]
pub fn RegQueryValueExW(
    ctx: &mut Context,
    hKey: HKEY,
    lpValueName: u32, /* WSTR */
    lpReserved: u32,
    lpType: u32, /* REG_VALUE_TYPE */
    lpData: u32,
    lpcbData: u32,
) -> u32 /* WIN32_ERROR */ {
    let name = wide_arg(ctx, lpValueName);
    query_value(ctx, hKey, &name, lpReserved, lpType, lpData, lpcbData, true)
}

// Wine: dlls/kernelbase/registry.c RegSetValueExW
#[win32_derive::dllexport]
pub fn RegSetValueExW(
    ctx: &mut Context,
    hKey: HKEY,
    lpValueName: u32, /* WSTR */
    _Reserved: u32,
    dwType: u32, /* REG_VALUE_TYPE */
    lpData: u32,
    cbData: u32,
) -> u32 /* WIN32_ERROR */ {
    let name = wide_arg(ctx, lpValueName);
    // Wine: a data pointer in the first 64 KB, or none with a count, is ERROR_NOACCESS.
    if (lpData != 0 && lpData >> 16 == 0) || (lpData == 0 && cbData != 0) {
        return crate::guest::ERROR_NOACCESS;
    }
    let mut count = cbData;
    // Wine: "if user forgot to count terminating null, add it (yes NT does this)": the last
    // counted WCHAR isn't 0 and the one after it is.
    if count != 0 && is_text(dwType) {
        let at = |i: u32| -> Option<u16> {
            let b = crate::guest::bytes(&ctx.memory, lpData.wrapping_add(i.wrapping_mul(2)), 2)?;
            Some(u16::from_le_bytes([
                b.first().copied()?,
                b.get(1).copied()?,
            ]))
        };
        let n = count >> 1;
        if n != 0 && at(n.wrapping_sub(1)).is_some_and(|u| u != 0) && at(n) == Some(0) {
            count = count.saturating_add(2);
        }
    }
    // Stored as given: text stays UTF-16 (an odd count keeps its last byte, as Windows).
    let Some(data) = crate::guest::bytes(&ctx.memory, lpData, count as usize).map(|d| d.to_vec())
    else {
        crate::guest::bad_pointer("RegSetValueExW", lpData);
        return crate::guest::ERROR_NOACCESS;
    };
    registry::set_value(hKey, &name, dwType, data)
}

/// GetUserNameW: the user's name ("user") and its size in WCHARs (with NUL) in *pcbBuffer;
/// NULL pcbBuffer -> ERROR_INVALID_PARAMETER; NULL lpBuffer or too small -> ERROR_INSUFFICIENT_BUFFER.
// Wine: dlls/advapi32/advapi.c GetUserNameW
#[win32_derive::dllexport]
pub fn GetUserNameW(
    ctx: &mut Context,
    lpBuffer: crate::Ptr<u16>,
    pcbBuffer: crate::Ptr<u32>,
) -> bool {
    if pcbBuffer.addr == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    const NAME: [u16; 5] = [b'u' as u16, b's' as u16, b'e' as u16, b'r' as u16, 0];
    let length = NAME.len() as u32;
    let size = pcbBuffer.read(&ctx.memory).unwrap_or(0);
    pcbBuffer.write(&mut ctx.memory, length);
    if lpBuffer.addr == 0 || size < length {
        crate::kernel32::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return false;
    }
    let bytes: Vec<u8> = NAME.iter().flat_map(|u| u.to_le_bytes()).collect();
    if !crate::guest::write_bytes(&mut ctx.memory, lpBuffer.addr, &bytes) {
        crate::guest::bad_pointer("GetUserNameW", lpBuffer.addr);
        return false;
    }
    true
}

// CryptoAPI: pure-Rust in-memory CSP (advapi32/crypt.rs).
mod crypt;
pub use crypt::*;

#[cfg(test)]
#[path = "advapi32_crypt_tests.rs"]
mod crypt_tests;

// Security descriptor strings (SDDL) live in sddl.rs; SID/SD helpers live in sid.rs.
mod sddl;
pub use sddl::*;
mod sid;
pub use sid::*;

/// RegOpenKeyExW: RegOpenKeyExA's lookup (see open_key) with the name in UTF-16.
// Wine: dlls/kernelbase/registry.c RegOpenKeyExW
#[win32_derive::dllexport]
pub fn RegOpenKeyExW(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32, /* WSTR */
    _ulOptions: u32,
    samDesired: u32, /* REG_SAM_FLAGS */
    phkResult: u32,
) -> u32 /* WIN32_ERROR */ {
    let sub = wide_arg(ctx, lpSubKey);
    open_key(
        ctx,
        "RegOpenKeyExW",
        hKey,
        &sub,
        samDesired,
        phkResult,
        false,
    )
}

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

/// RegCreateKeyExA: the key, created in memory if it doesn't exist (see registry::create).
// Wine: dlls/kernelbase/registry.c RegCreateKeyExA
#[win32_derive::dllexport]
pub fn RegCreateKeyExA(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32,
    _Reserved: u32,
    lpClass: u32,
    dwOptions: u32,
    samDesired: u32,
    _lpSecurityAttributes: u32,
    phkResult: u32,
    lpdwDisposition: u32,
) -> u32 /* WIN32_ERROR */ {
    create_key(
        ctx,
        "RegCreateKeyExA",
        hKey,
        (lpSubKey, ansi_arg),
        (lpClass, ansi_arg),
        dwOptions,
        samDesired,
        _Reserved,
        phkResult,
        lpdwDisposition,
    )
}

/// RegCreateKeyEx(A/W); `sub` is the subkey name's address and its reader, used only after
/// the checks. Wine checks the result pointer (NULL: ERROR_BADKEY) and Reserved (not 0:
/// ERROR_INVALID_PARAMETER) before the key, and NtCreateKey clears *key before the handle's
/// check (an invalid one leaves it NULL).
// Wine: dlls/kernelbase/registry.c RegCreateKeyExW/RegCreateKeyExA
#[allow(clippy::too_many_arguments)]
fn create_key(
    ctx: &mut Context,
    call: &str,
    hKey: HKEY,
    sub: (u32, fn(&Context, u32) -> String),
    class: (u32, fn(&Context, u32) -> String),
    dwOptions: u32,
    samDesired: u32,
    reserved: u32,
    phkResult: u32,
    lpdwDisposition: u32,
) -> u32 {
    if phkResult == 0 {
        return 1010; // ERROR_BADKEY
    }
    if reserved != 0 {
        return ERROR_INVALID_PARAMETER;
    }
    // A NULL key fails in get_special_root_hkey before NtCreateKey (nothing stored).
    if hKey == 0 {
        return ERROR_INVALID_HANDLE;
    }
    // NtCreateKey clears *key first (a pointer it can't write faults).
    if !store_key(ctx, call, phkResult, 0) {
        return crate::guest::ERROR_NOACCESS;
    }
    if let Err(e) = registry::check_handle(hKey) {
        return e;
    }
    if samDesired & KEY_WOW64_MASK != 0 {
        crate::faked::faked!(
            "advapi32",
            "RegCreateKeyEx: WOW64 registry view flags (KEY_WOW64_32KEY/64KEY) are ignored"
        );
    }
    let sub = (sub.1)(ctx, sub.0);
    if sub.starts_with('\\') {
        return ERROR_BAD_PATHNAME;
    }
    let class = (class.1)(ctx, class.0);
    let volatile = dwOptions & REG_OPTION_VOLATILE != 0;
    seed_processor(ctx);
    let (h, existed) = match registry::create_with_opts(hKey, &sub, &class, volatile) {
        Ok(res) => res,
        Err(e) => return e,
    };
    if !store_key(ctx, call, phkResult, h) {
        registry::close(h);
        return crate::guest::ERROR_NOACCESS;
    }
    if lpdwDisposition != 0
        && let Err(e) = write_u32_user(ctx, call, lpdwDisposition, if existed { 2 } else { 1 })
    {
        return e;
    }
    0
}

/// Delete a key (in memory for the run, as created keys are; see registry::create).
// Wine: dlls/advapi32/registry.c RegDeleteKeyA (NULL subkey -> ERROR_INVALID_PARAMETER;
// empty subkey deletes hKey itself).
#[win32_derive::dllexport]
pub fn RegDeleteKeyA(ctx: &mut Context, hKey: HKEY, lpSubKey: u32) -> u32 /* WIN32_ERROR */ {
    if lpSubKey == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let sub = ansi_arg(ctx, lpSubKey);
    registry::delete(hKey, &sub)
}

/// RegDeleteKeyW: wide variant of RegDeleteKeyA.
// Wine: dlls/advapi32/registry.c RegDeleteKeyW
#[win32_derive::dllexport]
pub fn RegDeleteKeyW(ctx: &mut Context, hKey: HKEY, lpSubKey: u32) -> u32 /* WIN32_ERROR */ {
    if lpSubKey == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let sub = wide_arg(ctx, lpSubKey);
    registry::delete(hKey, &sub)
}

/// RegDeleteKeyExA: deletes a key (ignoring WOW64 view flags).
// Wine: dlls/kernelbase/registry.c RegDeleteKeyExA
#[win32_derive::dllexport]
pub fn RegDeleteKeyExA(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32,
    samDesired: u32,
    Reserved: u32,
) -> u32 {
    if Reserved != 0 || lpSubKey == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if samDesired & KEY_WOW64_MASK != 0 {
        crate::faked::faked!(
            "advapi32",
            "RegDeleteKeyExA: WOW64 registry view flags (KEY_WOW64_32KEY/64KEY) are ignored"
        );
    }
    let sub = ansi_arg(ctx, lpSubKey);
    registry::delete(hKey, &sub)
}

/// RegDeleteKeyExW: wide variant of RegDeleteKeyExA.
// Wine: dlls/kernelbase/registry.c RegDeleteKeyExW
#[win32_derive::dllexport]
pub fn RegDeleteKeyExW(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32,
    samDesired: u32,
    Reserved: u32,
) -> u32 {
    if Reserved != 0 || lpSubKey == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if samDesired & KEY_WOW64_MASK != 0 {
        crate::faked::faked!(
            "advapi32",
            "RegDeleteKeyExW: WOW64 registry view flags (KEY_WOW64_32KEY/64KEY) are ignored"
        );
    }
    let sub = wide_arg(ctx, lpSubKey);
    registry::delete(hKey, &sub)
}

/// RegDeleteValueA: a value of an open key goes (in memory, as the key's values are kept);
/// a value it doesn't have is ERROR_FILE_NOT_FOUND, a key that isn't open ERROR_INVALID_HANDLE.
// Wine: dlls/kernelbase/registry.c RegDeleteValueA
#[win32_derive::dllexport]
pub fn RegDeleteValueA(ctx: &mut Context, hKey: HKEY, lpValueName: u32) -> u32 {
    let name = ansi_arg(ctx, lpValueName);
    match registry::delete_value(hKey, &name) {
        Err(e) => e,
        Ok(true) => 0,
        Ok(false) => ERROR_FILE_NOT_FOUND,
    }
}

/// RegDeleteValueW: wide variant of RegDeleteValueA.
// Wine: dlls/kernelbase/registry.c RegDeleteValueW
#[win32_derive::dllexport]
pub fn RegDeleteValueW(ctx: &mut Context, hKey: HKEY, lpValueName: u32) -> u32 {
    let name = wide_arg(ctx, lpValueName);
    match registry::delete_value(hKey, &name) {
        Err(e) => e,
        Ok(true) => 0,
        Ok(false) => ERROR_FILE_NOT_FOUND,
    }
}

// Wine: dlls/advapi32/registry.c RegFlushKey
#[win32_derive::dllexport]
pub fn RegFlushKey(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

#[allow(clippy::too_many_arguments)]
fn get_value(
    ctx: &mut Context,
    hKey: HKEY,
    sub: &str,
    val: &str,
    dwFlags: u32,
    pdwType: u32,
    pvData: u32,
    pcbData: u32,
    wide: bool,
) -> u32 {
    const RRF_RT_REG_EXPAND_SZ: u32 = 0x0000_0004;
    const RRF_RT_REG_BINARY: u32 = 0x0000_0008;
    const RRF_RT_DWORD: u32 = 0x0000_0018;
    const RRF_RT_QWORD: u32 = 0x0000_0048;
    const RRF_RT_ANY: u32 = 0x0000_ffff;
    const RRF_WOW64_MASK: u32 = 0x0003_0000;
    const RRF_NOEXPAND: u32 = 0x1000_0000;
    const RRF_ZEROONFAILURE: u32 = 0x2000_0000;

    let call = if wide { "RegGetValueW" } else { "RegGetValueA" };

    // Wine: dlls/kernelbase/registry.c RegGetValueA/W validate parameters and open the subkey
    // BEFORE any RRF_ZEROONFAILURE zeroing.
    if hKey == 0 {
        return ERROR_INVALID_HANDLE;
    }
    if pvData != 0 && pcbData == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let mask = dwFlags & 0xffff;
    if mask != RRF_RT_ANY && (mask & RRF_RT_REG_EXPAND_SZ) != 0 && (dwFlags & RRF_NOEXPAND) == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if (dwFlags & RRF_WOW64_MASK) == RRF_WOW64_MASK {
        return ERROR_INVALID_PARAMETER;
    }
    if dwFlags & RRF_WOW64_MASK != 0 {
        crate::faked::faked!(
            "advapi32",
            "RegGetValue: WOW64 registry view flags (RRF_SUBKEY_WOW6432KEY/64KEY) are ignored"
        );
    }

    // Read caller's buffer size BEFORE writing *pdwType (safe when pdwType == pcbData).
    let room = if pcbData != 0 {
        match read_u32_user(ctx, call, pcbData) {
            Ok(v) => v as usize,
            Err(e) => return e,
        }
    } else {
        0
    };
    let zero_on_fail = |ctx: &mut Context| {
        if dwFlags & RRF_ZEROONFAILURE != 0 && pvData != 0 && room > 0 {
            if let Some(dst) = crate::guest::user_bytes_mut(&mut ctx.memory, pvData, room) {
                dst.fill(0);
            }
        }
    };

    if let Err(e) = registry::check_handle(hKey) {
        return e;
    }
    let (target, owned) = if sub.is_empty() {
        (hKey, false)
    } else {
        seed_processor(ctx);
        match registry::open(hKey, sub) {
            Some(h) => (h, true),
            None => return ERROR_FILE_NOT_FOUND,
        }
    };
    let res = registry::value_checked(target, val);
    if owned {
        registry::close(target);
    }
    let (ty, raw) = match res {
        Ok(Some(v)) => v,
        Ok(None) => {
            zero_on_fail(ctx);
            return ERROR_FILE_NOT_FOUND;
        }
        Err(e) => {
            zero_on_fail(ctx);
            return e;
        }
    };

    // When REG_EXPAND_SZ is retrieved without RRF_NOEXPAND, Windows expands it to REG_SZ.
    let out_ty = if ty == 2 && (dwFlags & RRF_NOEXPAND) == 0 {
        crate::faked::faked!(
            "advapi32",
            "RegGetValue: REG_EXPAND_SZ environment variables are not expanded"
        );
        1
    } else {
        ty
    };

    let mut data = if !wide && is_text(ty) {
        wide_to_ansi(&raw)
    } else {
        raw
    };

    // RegGetValue guarantees NUL-termination for REG_SZ, REG_EXPAND_SZ, and REG_MULTI_SZ.
    if matches!(ty, 1 | 2) {
        if wide {
            if data.len() % 2 != 0 {
                data.push(0);
            }
            if !data.ends_with(&[0, 0]) {
                data.extend_from_slice(&[0, 0]);
            }
        } else if data.last() != Some(&0) {
            data.push(0);
        }
    } else if ty == 7 {
        if wide {
            if data.len() % 2 != 0 {
                data.push(0);
            }
            if data.is_empty() {
                data.extend_from_slice(&[0, 0]);
            } else if data.len() == 2 {
                if data != [0, 0] {
                    data.extend_from_slice(&[0, 0, 0, 0]);
                }
            } else if !data.ends_with(&[0, 0]) {
                data.extend_from_slice(&[0, 0, 0, 0]);
            } else if !data.ends_with(&[0, 0, 0, 0]) {
                data.extend_from_slice(&[0, 0]);
            }
        } else if data.is_empty() {
            data.push(0);
        } else if data.len() == 1 {
            if data != [0] {
                data.extend_from_slice(&[0, 0]);
            }
        } else if !data.ends_with(&[0]) {
            data.extend_from_slice(&[0, 0]);
        } else if !data.ends_with(&[0, 0]) {
            data.push(0);
        }
    }

    // Wine: dlls/kernelbase/registry.c RegGetValue writes *pdwType and *pcbData before checking
    // type restrictions (tests/registry.c:838 checks both on ERROR_UNSUPPORTED_TYPE).
    if pdwType != 0
        && let Err(e) = write_u32_user(ctx, call, pdwType, out_ty)
    {
        return e;
    }
    if pcbData != 0 {
        let needed = u32::try_from(data.len()).unwrap_or(u32::MAX);
        if let Err(e) = write_u32_user(ctx, call, pcbData, needed) {
            return e;
        }
    }

    // Wine: dlls/kernelbase/registry.c apply_restrictions maps only the 7 known RRF_RT_* types;
    // any unknown type (e.g. REG_LINK = 6) yields dwMask = 0 and fails ERROR_UNSUPPORTED_TYPE
    // even when dwFlags includes RRF_RT_ANY.
    let type_bit: u32 = match out_ty {
        0 => 0x0001,            // RRF_RT_REG_NONE
        1 => 0x0002,            // RRF_RT_REG_SZ
        2 => 0x0004,            // RRF_RT_REG_EXPAND_SZ
        3 => RRF_RT_REG_BINARY, // 0x0008
        4 => 0x0010,            // RRF_RT_REG_DWORD
        7 => 0x0020,            // RRF_RT_REG_MULTI_SZ
        11 => 0x0040,           // RRF_RT_REG_QWORD
        _ => 0,
    };
    let type_err = if mask & type_bit == 0 {
        Some(ERROR_UNSUPPORTED_TYPE)
    } else if out_ty == 3
        && ((mask == RRF_RT_DWORD && data.len() != 4) || (mask == RRF_RT_QWORD && data.len() != 8))
    {
        Some(ERROR_DATATYPE_MISMATCH)
    } else {
        None
    };
    if let Some(err) = type_err {
        zero_on_fail(ctx);
        return err;
    }

    if pvData != 0 {
        if room < data.len() {
            zero_on_fail(ctx);
            return ERROR_MORE_DATA;
        }
        if let Err(e) = write_bytes_user(ctx, call, pvData, &data) {
            return e;
        }
    }
    0
}

/// RegGetValueA: retrieves type and data for a registry value, optionally under `lpSubKey`.
// Wine: dlls/kernelbase/registry.c RegGetValueA
#[win32_derive::dllexport]
pub fn RegGetValueA(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32,
    lpValue: u32,
    dwFlags: u32,
    pdwType: u32,
    pvData: u32,
    pcbData: u32,
) -> u32 {
    let sub = ansi_arg(ctx, lpSubKey);
    let val = ansi_arg(ctx, lpValue);
    get_value(
        ctx, hKey, &sub, &val, dwFlags, pdwType, pvData, pcbData, false,
    )
}

/// RegGetValueW: wide variant of RegGetValueA.
// Wine: dlls/kernelbase/registry.c RegGetValueW
#[win32_derive::dllexport]
pub fn RegGetValueW(
    ctx: &mut Context,
    hKey: HKEY,
    lpSubKey: u32,
    lpValue: u32,
    dwFlags: u32,
    pdwType: u32,
    pvData: u32,
    pcbData: u32,
) -> u32 {
    let sub = wide_arg(ctx, lpSubKey);
    let val = wide_arg(ctx, lpValue);
    get_value(
        ctx, hKey, &sub, &val, dwFlags, pdwType, pvData, pcbData, true,
    )
}

/// RegSetValueExA: kept in memory for the run (see registry::create).
#[win32_derive::dllexport]
pub fn RegSetValueExA(
    ctx: &mut Context,
    hKey: HKEY,
    lpValueName: u32,
    _Reserved: u32,
    dwType: u32,
    lpData: u32,
    cbData: u32,
) -> u32 /* WIN32_ERROR */ {
    let name = ansi_arg(ctx, lpValueName);
    let mut count = cbData;
    // Wine (NT): "if user forgot to count terminating null, add it": the last counted byte isn't
    // 0 and the next is.
    if count != 0 && is_text(dwType) {
        let at = |i: u32| {
            crate::guest::bytes(&ctx.memory, lpData.wrapping_add(i), 1)
                .and_then(|b| b.first().copied())
        };
        if at(count.wrapping_sub(1)).is_some_and(|b| b != 0) && at(count) == Some(0) {
            count = count.saturating_add(1);
        }
    }
    // Wine: dlls/kernelbase/registry.c RegSetValueExA -> NtSetValueKey: data the process can't read is
    // STATUS_ACCESS_VIOLATION, ERROR_NOACCESS (guest::bad_pointer).
    let Some(data) = crate::guest::bytes(&ctx.memory, lpData, count as usize).map(|d| d.to_vec())
    else {
        crate::guest::bad_pointer("RegSetValueExA", lpData);
        return crate::guest::ERROR_NOACCESS;
    };
    // Text is kept as UTF-16, converted from the ANSI code page (Wine: RtlMultiByteToUnicodeN).
    let data = if is_text(dwType) {
        ansi_to_wide(&data)
    } else {
        data
    };
    registry::set_value(hKey, &name, dwType, data)
}

/// RegOpenKeyA: RegOpenKeyExA with MAXIMUM_ALLOWED (issue 0742: access 0 refused every
/// subkey); no key pointer is ERROR_INVALID_PARAMETER, and no name is the key itself (any
/// handle, unchecked).
// provenance: wine-informed dlls/advapi32/registry.c RegOpenKeyA
// Wine: dlls/advapi32/registry.c RegOpenKeyA
#[win32_derive::dllexport]
pub fn RegOpenKeyA(ctx: &mut Context, hKey: HKEY, lpSubKey: u32, phkResult: HKEY) -> u32 {
    if phkResult == 0 {
        return 87; // ERROR_INVALID_PARAMETER
    }
    let empty = if lpSubKey == 0 {
        true
    } else {
        let Some(&b) = crate::guest::user_bytes(&ctx.memory, lpSubKey, 1).and_then(|s| s.first())
        else {
            crate::guest::bad_pointer("RegOpenKeyA", lpSubKey);
            return crate::guest::ERROR_NOACCESS;
        };
        b == 0
    };
    if empty {
        if !store_key(ctx, "RegOpenKeyA", phkResult, hKey) {
            return crate::guest::ERROR_NOACCESS;
        }
        return 0;
    }
    RegOpenKeyExA(ctx, hKey, lpSubKey, 0, 0x0200_0000, phkResult) // MAXIMUM_ALLOWED
}

/// RegOpenKeyW: wide variant of RegOpenKeyA.
// provenance: wine-informed dlls/advapi32/registry.c RegOpenKeyW
// Wine: dlls/advapi32/registry.c RegOpenKeyW
#[win32_derive::dllexport]
pub fn RegOpenKeyW(ctx: &mut Context, hKey: HKEY, lpSubKey: u32, phkResult: HKEY) -> u32 {
    if phkResult == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let empty_sub = if lpSubKey == 0 {
        true
    } else {
        match crate::guest::user_bytes(&ctx.memory, lpSubKey, 2) {
            Some(b) => b == [0, 0],
            None => {
                crate::guest::bad_pointer("RegOpenKeyW", lpSubKey);
                return crate::guest::ERROR_NOACCESS;
            }
        }
    };
    if empty_sub {
        if !store_key(ctx, "RegOpenKeyW", phkResult, hKey) {
            return crate::guest::ERROR_NOACCESS;
        }
        return 0;
    }
    RegOpenKeyExW(ctx, hKey, lpSubKey, 0, 0x0200_0000, phkResult) // MAXIMUM_ALLOWED
}

/// Shared implementation for RegConnectRegistryA/W: local machine (NULL, empty, or matching the
/// local computer name with optional leading `\\`) opens the key via RegOpenKeyExW; remote
/// machines return ERROR_BAD_NETPATH.
// Wine: dlls/advapi32/registry.c RegConnectRegistryW
fn reg_connect_registry(
    ctx: &mut Context,
    machine: Option<String>,
    hKey: HKEY,
    phkResult: u32,
) -> u32 {
    const ERROR_BAD_NETPATH: u32 = 53;
    if phkResult == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let is_local = match machine.as_deref() {
        None | Some("") => true,
        Some(name) => {
            let trimmed = name.strip_prefix("\\\\").unwrap_or(name);
            trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("localhost")
                || trimmed.eq_ignore_ascii_case(".")
                || trimmed.eq_ignore_ascii_case("THESEUS")
        }
    };
    if is_local {
        return RegOpenKeyExW(ctx, hKey, 0, 0, 0x0200_0000, phkResult);
    }
    crate::faked::faked!(
        "advapi32",
        "RegConnectRegistry: remote machine registry connections are not supported (ERROR_BAD_NETPATH)"
    );
    ERROR_BAD_NETPATH
}

/// RegConnectRegistryA: opens a predefined registry key on the local machine or refuses remote
/// machines with ERROR_BAD_NETPATH.
// provenance: wine-informed dlls/advapi32/registry.c RegConnectRegistryA
// Wine: dlls/advapi32/registry.c RegConnectRegistryA
#[win32_derive::dllexport]
pub fn RegConnectRegistryA(
    ctx: &mut Context,
    lpMachineName: u32,
    hKey: HKEY,
    phkResult: u32,
) -> u32 {
    let machine = if lpMachineName == 0 {
        None
    } else {
        Some(ansi_arg(ctx, lpMachineName))
    };
    reg_connect_registry(ctx, machine, hKey, phkResult)
}

/// RegConnectRegistryW: wide variant of RegConnectRegistryA.
// provenance: wine-informed dlls/advapi32/registry.c RegConnectRegistryW
// Wine: dlls/advapi32/registry.c RegConnectRegistryW
#[win32_derive::dllexport]
pub fn RegConnectRegistryW(
    ctx: &mut Context,
    lpMachineName: u32,
    hKey: HKEY,
    phkResult: u32,
) -> u32 {
    let machine = if lpMachineName == 0 {
        None
    } else {
        Some(wide_arg(ctx, lpMachineName))
    };
    reg_connect_registry(ctx, machine, hKey, phkResult)
}

fn reg_load_key_common(hKey: HKEY, subkey: &str, file: &str) -> u32 {
    const HKEY_LOCAL_MACHINE: u32 = 0x8000_0002;
    const HKEY_USERS: u32 = 0x8000_0003;
    const ERROR_PRIVILEGE_NOT_HELD: u32 = 1314;
    if hKey != HKEY_LOCAL_MACHINE && hKey != HKEY_USERS {
        return ERROR_INVALID_HANDLE;
    }
    if subkey.is_empty() || file.is_empty() {
        return ERROR_INVALID_PARAMETER;
    }
    crate::faked::faked!(
        "advapi32",
        "RegLoadKey: loading registry hive files is not supported (ERROR_PRIVILEGE_NOT_HELD)"
    );
    ERROR_PRIVILEGE_NOT_HELD
}

/// RegLoadKeyA: validates parameters and returns ERROR_PRIVILEGE_NOT_HELD (no hive file mounting).
// provenance: wine-informed dlls/kernelbase/registry.c RegLoadKeyA
// Wine: dlls/kernelbase/registry.c RegLoadKeyA
#[win32_derive::dllexport]
pub fn RegLoadKeyA(ctx: &mut Context, hKey: HKEY, lpSubKey: u32, lpFile: u32) -> u32 {
    if lpSubKey == 0 || lpFile == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let subkey = ansi_arg(ctx, lpSubKey);
    let file = ansi_arg(ctx, lpFile);
    reg_load_key_common(hKey, &subkey, &file)
}

/// RegLoadKeyW: wide variant of RegLoadKeyA.
// provenance: wine-informed dlls/kernelbase/registry.c RegLoadKeyW
// Wine: dlls/kernelbase/registry.c RegLoadKeyW
#[win32_derive::dllexport]
pub fn RegLoadKeyW(ctx: &mut Context, hKey: HKEY, lpSubKey: u32, lpFile: u32) -> u32 {
    if lpSubKey == 0 || lpFile == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let subkey = wide_arg(ctx, lpSubKey);
    let file = wide_arg(ctx, lpFile);
    reg_load_key_common(hKey, &subkey, &file)
}

fn reg_save_key_common(hKey: HKEY, file: &str) -> u32 {
    const ERROR_PRIVILEGE_NOT_HELD: u32 = 1314;
    if file.is_empty() {
        return ERROR_INVALID_PARAMETER;
    }
    if let Err(e) = registry::subkeys(hKey) {
        return e;
    }
    crate::faked::faked!(
        "advapi32",
        "RegSaveKey: saving registry hive files is not supported (ERROR_PRIVILEGE_NOT_HELD)"
    );
    ERROR_PRIVILEGE_NOT_HELD
}

/// RegSaveKeyA: validates key handle and output path, then returns ERROR_PRIVILEGE_NOT_HELD.
// provenance: wine-informed dlls/advapi32/registry.c RegSaveKeyA; dlls/kernelbase/registry.c RegSaveKeyExA
// Wine: dlls/advapi32/registry.c RegSaveKeyA
#[win32_derive::dllexport]
pub fn RegSaveKeyA(ctx: &mut Context, hKey: HKEY, lpFile: u32, _lpSecurityAttributes: u32) -> u32 {
    if lpFile == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let file = ansi_arg(ctx, lpFile);
    reg_save_key_common(hKey, &file)
}

/// RegSaveKeyW: wide variant of RegSaveKeyA.
// provenance: wine-informed dlls/advapi32/registry.c RegSaveKeyW; dlls/kernelbase/registry.c RegSaveKeyExW
// Wine: dlls/advapi32/registry.c RegSaveKeyW
#[win32_derive::dllexport]
pub fn RegSaveKeyW(ctx: &mut Context, hKey: HKEY, lpFile: u32, _lpSecurityAttributes: u32) -> u32 {
    if lpFile == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let file = wide_arg(ctx, lpFile);
    reg_save_key_common(hKey, &file)
}

/// IsTextUnicode: heuristic test for UTF-16LE text matching RtlIsTextUnicode.
// provenance: wine-port dlls/ntdll/rtlstr.c RtlIsTextUnicode (LGPL-2.1-or-later)
// Wine: dlls/advapi32/advapi.c IsTextUnicode -> dlls/ntdll/rtlstr.c RtlIsTextUnicode
#[win32_derive::dllexport]
pub fn IsTextUnicode(ctx: &mut Context, lpv: u32, iSize: i32, lpiResult: u32) -> bool {
    const IS_TEXT_UNICODE_ASCII16: u32 = 0x0001;
    const IS_TEXT_UNICODE_STATISTICS: u32 = 0x0002;
    const IS_TEXT_UNICODE_CONTROLS: u32 = 0x0004;
    const IS_TEXT_UNICODE_SIGNATURE: u32 = 0x0008;
    const IS_TEXT_UNICODE_UNICODE_MASK: u32 = 0x000F;

    const IS_TEXT_UNICODE_REVERSE_ASCII16: u32 = 0x0010;
    const IS_TEXT_UNICODE_REVERSE_CONTROLS: u32 = 0x0040;
    const IS_TEXT_UNICODE_REVERSE_SIGNATURE: u32 = 0x0080;
    const IS_TEXT_UNICODE_REVERSE_MASK: u32 = 0x00F0;

    const IS_TEXT_UNICODE_ILLEGAL_CHARS: u32 = 0x0100;
    const IS_TEXT_UNICODE_ODD_LENGTH: u32 = 0x0200;
    const IS_TEXT_UNICODE_NOT_UNICODE_MASK: u32 = 0x0F00;

    const IS_TEXT_UNICODE_NULL_BYTES: u32 = 0x1000;
    const IS_TEXT_UNICODE_NOT_ASCII_MASK: u32 = 0xF000;

    let write_result = |ctx: &mut Context, val: u32| {
        if lpiResult != 0 {
            let _ = crate::guest::write_user(&mut ctx.memory, lpiResult, &val.to_le_bytes());
        }
    };

    if lpv == 0 || iSize < 2 {
        write_result(ctx, 0);
        return false;
    }

    let in_flags = if lpiResult != 0 {
        crate::guest::user_bytes(&ctx.memory, lpiResult, 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(u32::MAX, u32::from_le_bytes)
    } else {
        u32::MAX
    };

    let mut byte_len = iSize as usize;
    let Some(raw) = crate::guest::user_bytes(&ctx.memory, lpv, byte_len.min(514)) else {
        crate::guest::bad_pointer("IsTextUnicode", lpv);
        write_result(ctx, 0);
        return false;
    };

    let mut out_flags: u32 = 0;
    if (byte_len & 1) != 0 {
        out_flags |= IS_TEXT_UNICODE_ODD_LENGTH;
    }
    if byte_len <= raw.len() && raw.get(byte_len.saturating_sub(1)) == Some(&0) {
        byte_len = byte_len.saturating_sub(1);
    }

    let char_count = (byte_len >> 1).min(256).min(raw.len() >> 1);
    if char_count == 0 {
        write_result(ctx, out_flags & in_flags);
        return false;
    }

    let mut units = Vec::with_capacity(char_count);
    for chunk in raw.chunks_exact(2).take(char_count) {
        let lo = chunk.first().copied().unwrap_or(0);
        let hi = chunk.get(1).copied().unwrap_or(0);
        units.push(u16::from_le_bytes([lo, hi]));
    }

    if let Some(&first) = units.first() {
        if first == 0xFEFF {
            out_flags |= IS_TEXT_UNICODE_SIGNATURE;
        }
        if first == 0xFFFE {
            out_flags |= IS_TEXT_UNICODE_REVERSE_SIGNATURE;
        }
    }

    if in_flags & IS_TEXT_UNICODE_ASCII16 != 0 && units.iter().all(|&c| c > 0 && c < 0x80) {
        out_flags |= IS_TEXT_UNICODE_ASCII16;
    }
    if in_flags & IS_TEXT_UNICODE_REVERSE_ASCII16 != 0
        && units
            .iter()
            .all(|&c| (c & 0x00FF) == 0 && (c >> 8) > 0 && (c >> 8) < 0x80)
    {
        out_flags |= IS_TEXT_UNICODE_REVERSE_ASCII16;
    }

    if in_flags & IS_TEXT_UNICODE_STATISTICS != 0 {
        let ascii_like = units.iter().filter(|&&c| c <= 255).count();
        if ascii_like > (units.len() >> 1) {
            out_flags |= IS_TEXT_UNICODE_STATISTICS;
        }
    }

    if in_flags & IS_TEXT_UNICODE_NULL_BYTES != 0
        && units.iter().any(|&c| (c & 0xff) == 0 || (c >> 8) == 0)
    {
        out_flags |= IS_TEXT_UNICODE_NULL_BYTES;
    }

    if in_flags & IS_TEXT_UNICODE_CONTROLS != 0
        && units
            .iter()
            .any(|&c| matches!(c, 0x000D | 0x000A | 0x0009 | 0x0020 | 0x3000))
    {
        out_flags |= IS_TEXT_UNICODE_CONTROLS;
    }

    if in_flags & IS_TEXT_UNICODE_REVERSE_CONTROLS != 0
        && units
            .iter()
            .any(|&c| matches!(c, 0x0D00 | 0x0A00 | 0x0900 | 0x2000))
    {
        out_flags |= IS_TEXT_UNICODE_REVERSE_CONTROLS;
    }

    if in_flags & IS_TEXT_UNICODE_ILLEGAL_CHARS != 0
        && units
            .iter()
            .any(|&c| matches!(c, 0xFFFF | 0xFFFE | 0x0000 | 0x0A0D))
    {
        out_flags |= IS_TEXT_UNICODE_ILLEGAL_CHARS;
    }

    if lpiResult != 0 {
        out_flags &= in_flags;
        write_result(ctx, out_flags);
    }

    if out_flags & (IS_TEXT_UNICODE_REVERSE_MASK | IS_TEXT_UNICODE_NOT_UNICODE_MASK) != 0 {
        return false;
    }
    if out_flags & IS_TEXT_UNICODE_NOT_ASCII_MASK != 0 {
        return true;
    }
    (out_flags & IS_TEXT_UNICODE_UNICODE_MASK) != 0
}

// Security: tokens, SIDs, ACLs and security descriptors, as far as a program checking whether its
// user is an administrator goes (Halo's OpenThreadToken/OpenProcessToken, DuplicateToken,
// AllocateAndInitializeSid(Administrators), a DACL granting that SID access, AccessCheck). The
// user is an administrator: AccessCheck grants what is asked. SIDs and ACLs are built in guest
// memory with their real layouts, since programs size and copy them.

/// The process token (OpenProcessToken): always a primary token (`TokenPrimary`).
pub(crate) const TOKEN_HANDLE: u32 = 0x7ec0_0001;

pub(crate) use token::close_token;

// provenance: wine-informed dlls/kernelbase/security.c OpenThreadToken
// Wine: dlls/kernelbase/security.c OpenThreadToken (NtOpenThreadToken: STATUS_NO_TOKEN without impersonation); server/token.c open_token (an anonymous impersonation token: STATUS_CANT_OPEN_ANONYMOUS); dlls/advapi32/tests/security.c test_AccessCheck, test_impersonation_level
#[win32_derive::dllexport]
pub fn OpenThreadToken(
    ctx: &mut Context,
    ThreadHandle: u32,
    _DesiredAccess: u32,
    _OpenAsSelf: bool,
    TokenHandle: u32,
) -> bool {
    const CURRENT_THREAD: u32 = 0xffff_fffe; // GetCurrentThread()
    if ThreadHandle != CURRENT_THREAD {
        crate::faked::faked!(
            "advapi32",
            "OpenThreadToken: a thread handle other than GetCurrentThread() is taken to be the calling thread (Wine opens that thread's token)"
        );
    }
    // A thread has a token of its own only while it impersonates (ImpersonateSelf, token.rs).
    let level = match token::thread_token_level(ctx) {
        None => {
            crate::kernel32::set_last_error(1008); // ERROR_NO_TOKEN
            return false;
        }
        Some(token::SECURITY_ANONYMOUS) => {
            crate::kernel32::set_last_error(1347); // ERROR_CANT_OPEN_ANONYMOUS
            return false;
        }
        Some(level) => level,
    };
    let size = crate::guest::ptr_size(ctx) as usize;
    if TokenHandle == 0 || crate::guest::user_bytes(&ctx.memory, TokenHandle, size).is_none() {
        crate::guest::bad_pointer("OpenThreadToken", TokenHandle);
        crate::kernel32::set_last_error(998); // ERROR_NOACCESS
        return false;
    }
    let handle = token::alloc_token(Some(level));
    if !crate::guest::write_handle(ctx, TokenHandle, handle) {
        token::close_token(handle);
        crate::guest::bad_pointer("OpenThreadToken", TokenHandle);
        crate::kernel32::set_last_error(998); // ERROR_NOACCESS
        return false;
    }
    true
}

// Wine: dlls/kernelbase/security.c OpenProcessToken
#[win32_derive::dllexport]
pub fn OpenProcessToken(
    ctx: &mut Context,
    _ProcessHandle: u32,
    _DesiredAccess: u32,
    TokenHandle: u32,
) -> bool {
    if !crate::guest::write_handle(ctx, TokenHandle, TOKEN_HANDLE) {
        crate::guest::bad_pointer("OpenProcessToken", TokenHandle);
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/security.c DuplicateToken; server/token.c token_duplicate
#[win32_derive::dllexport]
pub fn DuplicateToken(
    ctx: &mut Context,
    ExistingTokenHandle: u32,
    ImpersonationLevel: u32,
    DuplicateTokenHandle: u32,
) -> bool {
    const ERROR_BAD_IMPERSONATION_LEVEL: u32 = 1346;
    let src_level = match token::resolve_token(ctx, ExistingTokenHandle) {
        Ok(level) => level,
        Err(e) => {
            crate::kernel32::set_last_error(e);
            return false;
        }
    };
    if DuplicateTokenHandle == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    // Wine: server/token.c token_duplicate rejects levels > SecurityDelegation (3) and any
    // attempt to elevate an impersonation token above its source level.
    if ImpersonationLevel > 3 || src_level.is_some_and(|src| ImpersonationLevel > src) {
        crate::kernel32::set_last_error(ERROR_BAD_IMPERSONATION_LEVEL);
        return false;
    }
    let size = crate::guest::ptr_size(ctx) as usize;
    if crate::guest::user_bytes(&ctx.memory, DuplicateTokenHandle, size).is_none() {
        crate::guest::bad_pointer("DuplicateToken", DuplicateTokenHandle);
        crate::kernel32::set_last_error(998); // ERROR_NOACCESS
        return false;
    }
    let handle = token::alloc_token(Some(ImpersonationLevel));
    if !crate::guest::write_handle(ctx, DuplicateTokenHandle, handle) {
        token::close_token(handle);
        crate::guest::bad_pointer("DuplicateToken", DuplicateTokenHandle);
        crate::kernel32::set_last_error(998); // ERROR_NOACCESS
        return false;
    }
    true
}

/// A SID's size: 8 bytes of header and authority, 4 per subauthority.
fn sid_len(count: u32) -> u32 {
    8 + 4 * count
}

// Wine: dlls/kernelbase/security.c AllocateAndInitializeSid
#[win32_derive::dllexport]
pub fn AllocateAndInitializeSid(
    ctx: &mut Context,
    pIdentifierAuthority: u32,
    nSubAuthorityCount: u32,
    nSubAuthority0: u32,
    nSubAuthority1: u32,
    nSubAuthority2: u32,
    nSubAuthority3: u32,
    nSubAuthority4: u32,
    nSubAuthority5: u32,
    nSubAuthority6: u32,
    nSubAuthority7: u32,
    pSid: u32,
) -> bool {
    let authority: [u8; 6] = if pIdentifierAuthority != 0 {
        let Some(b) = crate::guest::user_bytes(&ctx.memory, pIdentifierAuthority, 6)
            .and_then(|s| <[u8; 6]>::try_from(s).ok())
        else {
            crate::guest::bad_pointer("AllocateAndInitializeSid", pIdentifierAuthority);
            crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
            return false;
        };
        b
    } else {
        [0; 6]
    };
    if pSid == 0 || crate::guest::user_bytes(&ctx.memory, pSid, 4).is_none() {
        if pSid != 0 {
            crate::guest::bad_pointer("AllocateAndInitializeSid", pSid);
        }
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    let count = (nSubAuthorityCount & 0xff).min(8);
    let sid = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, sid_len(count));
    if sid == 0 {
        crate::kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return false;
    }
    let mut buf = Vec::with_capacity(sid_len(count) as usize);
    buf.push(1); // Revision
    buf.push(count as u8);
    buf.extend_from_slice(&authority);
    let subs = [
        nSubAuthority0,
        nSubAuthority1,
        nSubAuthority2,
        nSubAuthority3,
        nSubAuthority4,
        nSubAuthority5,
        nSubAuthority6,
        nSubAuthority7,
    ];
    for &sub in subs.iter().take(count as usize) {
        buf.extend_from_slice(&sub.to_le_bytes());
    }
    if !crate::guest::write_user(&mut ctx.memory, sid, &buf)
        || !crate::guest::write_user(&mut ctx.memory, pSid, &sid.to_le_bytes())
    {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, sid);
        crate::guest::bad_pointer("AllocateAndInitializeSid", pSid);
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    true
}

#[win32_derive::dllexport]
pub fn FreeSid(ctx: &mut Context, pSid: u32) -> u32 {
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, pSid);
    0
}

// Wine: dlls/kernelbase/security.c GetLengthSid
#[win32_derive::dllexport]
pub fn GetLengthSid(ctx: &mut Context, pSid: u32) -> u32 {
    let Some(cnt) = crate::guest::user_bytes(&ctx.memory, pSid.wrapping_add(1), 1)
        .and_then(|b| b.first().copied())
    else {
        if pSid != 0 {
            crate::guest::bad_pointer("GetLengthSid", pSid);
        }
        return 0;
    };
    sid_len(u32::from(cnt))
}

/// InitializeAcl: an empty ACL header (revision, size, no ACEs).
// Wine: dlls/kernelbase/security.c InitializeAcl
#[win32_derive::dllexport]
pub fn InitializeAcl(ctx: &mut Context, pAcl: u32, nAclLength: u32, dwAclRevision: u32) -> bool {
    let mut hdr = [0u8; 8];
    hdr[0] = dwAclRevision as u8;
    let len_bytes = (nAclLength as u16).to_le_bytes();
    hdr[2] = len_bytes[0];
    hdr[3] = len_bytes[1];
    if !crate::guest::write_user(&mut ctx.memory, pAcl, &hdr) {
        if pAcl != 0 {
            crate::guest::bad_pointer("InitializeAcl", pAcl);
        }
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    true
}

/// AddAccessAllowedAce: counted, not stored (AccessCheck grants everything anyway).
// Wine: dlls/kernelbase/security.c AddAccessAllowedAce
#[win32_derive::dllexport]
pub fn AddAccessAllowedAce(
    ctx: &mut Context,
    pAcl: u32,
    _dwAceRevision: u32,
    _AccessMask: u32,
    _pSid: u32,
) -> bool {
    let cnt_addr = pAcl.wrapping_add(4);
    let Some(n) = crate::guest::user_bytes(&ctx.memory, cnt_addr, 2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
    else {
        if pAcl != 0 {
            crate::guest::bad_pointer("AddAccessAllowedAce", pAcl);
        }
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    };
    if !crate::guest::write_user(&mut ctx.memory, cnt_addr, &n.wrapping_add(1).to_le_bytes()) {
        crate::guest::bad_pointer("AddAccessAllowedAce", cnt_addr);
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    true
}

/// InitializeSecurityDescriptor: an absolute descriptor (SECURITY_DESCRIPTOR, 20 bytes), empty.
// Wine: dlls/kernelbase/security.c InitializeSecurityDescriptor
#[win32_derive::dllexport]
pub fn InitializeSecurityDescriptor(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    dwRevision: u32,
) -> bool {
    let mut sd = [0u8; 20];
    sd[0] = dwRevision as u8;
    if !crate::guest::write_user(&mut ctx.memory, pSecurityDescriptor, &sd) {
        if pSecurityDescriptor != 0 {
            crate::guest::bad_pointer("InitializeSecurityDescriptor", pSecurityDescriptor);
        }
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/security.c SetSecurityDescriptorDacl
#[win32_derive::dllexport]
pub fn SetSecurityDescriptorDacl(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    bDaclPresent: bool,
    pDacl: u32,
    _bDaclDefaulted: bool,
) -> bool {
    const SE_DACL_PRESENT: u16 = 4;
    let ctrl_addr = pSecurityDescriptor.wrapping_add(2);
    let Some(control) = crate::guest::user_bytes(&ctx.memory, ctrl_addr, 2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
    else {
        if pSecurityDescriptor != 0 {
            crate::guest::bad_pointer("SetSecurityDescriptorDacl", pSecurityDescriptor);
        }
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    };
    let control = if bDaclPresent {
        control | SE_DACL_PRESENT
    } else {
        control & !SE_DACL_PRESENT
    };
    if !crate::guest::write_user(&mut ctx.memory, ctrl_addr, &control.to_le_bytes())
        || !crate::guest::write_user(
            &mut ctx.memory,
            pSecurityDescriptor.wrapping_add(16),
            &pDacl.to_le_bytes(),
        )
    {
        crate::guest::bad_pointer("SetSecurityDescriptorDacl", pSecurityDescriptor);
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/security.c SetSecurityDescriptorOwner
#[win32_derive::dllexport]
pub fn SetSecurityDescriptorOwner(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    pOwner: u32,
    _bOwnerDefaulted: bool,
) -> bool {
    let addr = pSecurityDescriptor.wrapping_add(4);
    if !crate::guest::write_user(&mut ctx.memory, addr, &pOwner.to_le_bytes()) {
        if pSecurityDescriptor != 0 {
            crate::guest::bad_pointer("SetSecurityDescriptorOwner", pSecurityDescriptor);
        }
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/security.c SetSecurityDescriptorGroup
#[win32_derive::dllexport]
pub fn SetSecurityDescriptorGroup(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    pGroup: u32,
    _bGroupDefaulted: bool,
) -> bool {
    let addr = pSecurityDescriptor.wrapping_add(8);
    if !crate::guest::write_user(&mut ctx.memory, addr, &pGroup.to_le_bytes()) {
        if pSecurityDescriptor != 0 {
            crate::guest::bad_pointer("SetSecurityDescriptorGroup", pSecurityDescriptor);
        }
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/security.c IsValidSecurityDescriptor
#[win32_derive::dllexport]
pub fn IsValidSecurityDescriptor(ctx: &mut Context, pSecurityDescriptor: u32) -> bool {
    let Some(rev) = crate::guest::user_bytes(&ctx.memory, pSecurityDescriptor, 1)
        .and_then(|b| b.first().copied())
    else {
        if pSecurityDescriptor != 0 {
            crate::guest::bad_pointer("IsValidSecurityDescriptor", pSecurityDescriptor);
        }
        return false;
    };
    rev == 1 // SECURITY_DESCRIPTOR_REVISION
}

/// AccessCheck: validates the security descriptor (revision, owner, group) and token
/// (impersonation token above SecurityAnonymous) per Wine `server/token.c`, rejects unmapped
/// generic bits with `ERROR_GENERIC_NOT_MAPPED` (1360), then grants access under our single
/// administrator model. When a DACL is present, `DesiredAccess == 0` sets `ERROR_ACCESS_DENIED`
/// (5) and `ACCESS_SYSTEM_SECURITY` sets `ERROR_PRIVILEGE_NOT_HELD` (1314). `MAXIMUM_ALLOWED`
/// grants `GenericMapping->GenericAll`.
// provenance: wine-informed dlls/ntdll/sec.c NtAccessCheck
// Wine: dlls/kernelbase/security.c AccessCheck; server/token.c access_check, token_access_check; dlls/advapi32/tests/security.c test_AccessCheck
#[win32_derive::dllexport]
pub fn AccessCheck(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    ClientToken: u32,
    DesiredAccess: u32,
    GenericMapping: u32,
    _PrivilegeSet: u32,
    _PrivilegeSetLength: u32,
    GrantedAccess: u32,
    AccessStatus: u32,
) -> bool {
    const ERROR_NO_IMPERSONATION_TOKEN: u32 = 1309;
    const ERROR_PRIVILEGE_NOT_HELD: u32 = 1314;
    const ERROR_INVALID_SECURITY_DESCR: u32 = 1338;
    const ERROR_BAD_IMPERSONATION_LEVEL: u32 = 1346;
    const ERROR_GENERIC_NOT_MAPPED: u32 = 1360;
    const ACCESS_SYSTEM_SECURITY: u32 = 0x0100_0000;
    const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
    const SE_DACL_PRESENT: u16 = 0x0004;

    // Wine: server/token.c DECL_HANDLER(access_check) validates the SD first (NULL or invalid
    // revision -> STATUS_ACCESS_VIOLATION -> ERROR_NOACCESS = 998), leaving outputs untouched.
    if pSecurityDescriptor == 0 {
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    let Some(raw) = crate::guest::user_bytes(&ctx.memory, pSecurityDescriptor, 20) else {
        crate::guest::bad_pointer("AccessCheck", pSecurityDescriptor);
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    };
    let rev = raw.first().copied().unwrap_or(0);
    if rev != 1 {
        crate::kernel32::set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    let control = u16::from_le_bytes([
        raw.get(2).copied().unwrap_or(0),
        raw.get(3).copied().unwrap_or(0),
    ]);
    let owner = u32::from_le_bytes([
        raw.get(4).copied().unwrap_or(0),
        raw.get(5).copied().unwrap_or(0),
        raw.get(6).copied().unwrap_or(0),
        raw.get(7).copied().unwrap_or(0),
    ]);
    let group = u32::from_le_bytes([
        raw.get(8).copied().unwrap_or(0),
        raw.get(9).copied().unwrap_or(0),
        raw.get(10).copied().unwrap_or(0),
        raw.get(11).copied().unwrap_or(0),
    ]);
    let dacl = u32::from_le_bytes([
        raw.get(16).copied().unwrap_or(0),
        raw.get(17).copied().unwrap_or(0),
        raw.get(18).copied().unwrap_or(0),
        raw.get(19).copied().unwrap_or(0),
    ]);

    // Wine: server/token.c DECL_HANDLER(access_check) requires an impersonation token above
    // SecurityAnonymous; a primary token fails with ERROR_NO_IMPERSONATION_TOKEN (1309).
    match token::resolve_token(ctx, ClientToken) {
        Err(e) => {
            crate::kernel32::set_last_error(e);
            return false;
        }
        Ok(None) => {
            crate::kernel32::set_last_error(ERROR_NO_IMPERSONATION_TOKEN);
            return false;
        }
        Ok(Some(0)) => {
            crate::kernel32::set_last_error(ERROR_BAD_IMPERSONATION_LEVEL);
            return false;
        }
        Ok(Some(_)) => {}
    }

    if DesiredAccess & 0xf000_0000 != 0 {
        crate::kernel32::set_last_error(ERROR_GENERIC_NOT_MAPPED);
        return false;
    }
    // Wine: server/token.c token_access_check requires both owner and primary group on the SD.
    if owner == 0 || group == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_SECURITY_DESCR);
        return false;
    }

    crate::faked::faked!(
        "advapi32",
        "AccessCheck: grants every access asked for without evaluating DACL ACEs (the user is an administrator)"
    );
    let has_dacl = (control & SE_DACL_PRESENT != 0) && dacl != 0;

    let generic_all = || -> u32 {
        if GenericMapping != 0 {
            crate::guest::user_bytes(&ctx.memory, GenericMapping.wrapping_add(12), 4)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map(u32::from_le_bytes)
                .unwrap_or(0x001f_01ff)
        } else {
            0x001f_01ff
        }
    };

    let (granted, status, deny_err) = if has_dacl && DesiredAccess & ACCESS_SYSTEM_SECURITY != 0 {
        (0u32, 0u32, Some(ERROR_PRIVILEGE_NOT_HELD))
    } else if has_dacl && DesiredAccess == 0 {
        (0u32, 0u32, Some(ERROR_ACCESS_DENIED))
    } else if DesiredAccess & MAXIMUM_ALLOWED != 0 {
        (generic_all(), 1u32, None)
    } else {
        (DesiredAccess, 1u32, None)
    };

    if GrantedAccess != 0
        && let Err(e) = write_u32_user(ctx, "AccessCheck", GrantedAccess, granted)
    {
        crate::kernel32::set_last_error(e);
        return false;
    }
    if AccessStatus != 0
        && let Err(e) = write_u32_user(ctx, "AccessCheck", AccessStatus, status)
    {
        crate::kernel32::set_last_error(e);
        return false;
    }
    if let Some(err) = deny_err {
        crate::kernel32::set_last_error(err);
    }
    true
}

// Wine: dlls/advapi32/registry.c RegCreateKeyA (NULL phkResult -> ERROR_INVALID_PARAMETER)
#[win32_derive::dllexport]
pub fn RegCreateKeyA(ctx: &mut Context, hKey: HKEY, lpSubKey: u32, phkResult: u32) -> u32 {
    if phkResult == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    RegCreateKeyExA(ctx, hKey, lpSubKey, 0, 0, 0, 0, 0, phkResult, 0)
}

// Wine: dlls/advapi32/registry.c RegCreateKeyW (NULL phkResult -> ERROR_INVALID_PARAMETER)
#[win32_derive::dllexport]
pub fn RegCreateKeyW(ctx: &mut Context, hKey: HKEY, lpSubKey: u32, phkResult: u32) -> u32 {
    if phkResult == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    RegCreateKeyExW(ctx, hKey, lpSubKey, 0, 0, 0, 0, 0, phkResult, 0)
}

/// RegEnumKeyA: enumerates direct child subkeys of `hKey` using `cchName` as the buffer size.
// provenance: wine-informed dlls/advapi32/registry.c RegEnumKeyA
// Wine: dlls/advapi32/registry.c RegEnumKeyA
#[win32_derive::dllexport]
pub fn RegEnumKeyA(ctx: &mut Context, hKey: HKEY, dwIndex: u32, lpName: u32, cchName: u32) -> u32 {
    if lpName == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let subs = match registry::subkeys(hKey) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let Some((name, _)) = subs.get(dwIndex as usize) else {
        return ERROR_NO_MORE_ITEMS;
    };
    let mut bytes = str_to_ansi(name);
    if (cchName as usize) <= bytes.len() {
        return ERROR_MORE_DATA;
    }
    bytes.push(0);
    if let Err(e) = write_bytes_user(ctx, "RegEnumKeyA", lpName, &bytes) {
        return e;
    }
    0
}

/// RegEnumKeyW: wide variant of RegEnumKeyA.
// Wine: dlls/advapi32/registry.c RegEnumKeyW
#[win32_derive::dllexport]
pub fn RegEnumKeyW(ctx: &mut Context, hKey: HKEY, dwIndex: u32, lpName: u32, cchName: u32) -> u32 {
    if lpName == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let subs = match registry::subkeys(hKey) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let Some((name, _)) = subs.get(dwIndex as usize) else {
        return ERROR_NO_MORE_ITEMS;
    };
    let units = str_to_wide_units(name);
    if (cchName as usize) <= units.len() {
        return ERROR_MORE_DATA;
    }
    let bytes: Vec<u8> = units
        .iter()
        .chain(std::iter::once(&0u16))
        .flat_map(|u| u.to_le_bytes())
        .collect();
    if let Err(e) = write_bytes_user(ctx, "RegEnumKeyW", lpName, &bytes) {
        return e;
    }
    0
}

#[cfg(test)]
#[path = "advapi32/tests_extra.rs"]
mod extra_tests;
#[cfg(test)]
#[path = "advapi32/tests_processor.rs"]
mod processor_tests;
#[cfg(all(test, feature = "x64"))]
#[path = "advapi32/tests_processor_x64.rs"]
mod processor_tests_x64;
#[cfg(test)]
#[path = "advapi32/tests_registry.rs"]
mod registry_tests;
#[cfg(test)]
#[path = "advapi32/tests_review_fixes.rs"]
mod review_fixes_tests;

// The service control manager: advapi32/service.rs. Impersonation, MapGenericMask and
// GetNamedSecurityInfoA: advapi32/token.rs.
mod service;
pub use service::*;
mod token;
pub use token::*;

/// Fill `buf` with random bytes from the host's cryptographic source (host::random_bytes:
/// the OS's natively, crypto.getRandomValues on the web); false if there is none.
// Wine: dlls/cryptbase/cryptbase_main.c SystemFunction036 (fill_random_buffer: the system's
// random source; NTE_FAIL if it can't be read)
pub fn gen_random(buf: &mut [u8]) -> bool {
    host::random_bytes(buf)
}

/// SystemFunction036 (RtlGenRandom): `RandomBufferLength` random bytes at `RandomBuffer`.
// Wine: dlls/cryptbase/cryptbase_main.c SystemFunction036 (advapi32 forwards to it; TRUE, or
// FALSE with NTE_FAIL when the random source fails)
#[win32_derive::dllexport]
pub fn SystemFunction036(ctx: &mut Context, RandomBuffer: u32, RandomBufferLength: u32) -> bool {
    let len = usize::try_from(RandomBufferLength).unwrap_or(usize::MAX);
    let filled =
        crate::guest::bytes_mut(&mut ctx.memory, RandomBuffer, len).is_some_and(gen_random);
    if !filled {
        crate::kernel32::set_last_error(0x8009_0020); // NTE_FAIL
        return false;
    }
    true
}

#[cfg(test)]
mod random_tests {
    use super::*;

    /// Issue 0611: an unreadable THESEUS_REGISTRY isn't a crash at the first registry read (the
    /// CRT's first GetVersion): the program goes on with every key missing.
    #[test]
    fn unreadable_registry_file() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::unreadable_registry_file"),
            || {
                // Safety: this test runs alone in its own process; nothing else reads the
                // environment concurrently.
                unsafe { std::env::set_var("THESEUS_REGISTRY", "/nonexistent-dir/registry.txt") };
                let mut ctx = crate::test_util::context();
                let v = crate::kernel32::GetVersion(&mut ctx);
                assert_eq!(v & 0xff, 6, "the default version, NT 6.0");
                assert_eq!(
                    registry_string(0x8000_0001, "Software\\Wine", "Version"),
                    None
                );
                // Standard Windows base keys remain seeded even when THESEUS_REGISTRY is unreadable.
                let h = registry::open(0x8000_0002, "Software");
                assert!(h.is_some());
                if let Some(h) = h {
                    registry::close(h);
                }
                assert_eq!(registry::open(0x8000_0002, "Software\\Nonexistent"), None);
            },
        );
    }

    /// Wine's GetUserNameA: the size with the NUL either way; too small or no buffer is
    /// ERROR_INSUFFICIENT_BUFFER.
    #[test]
    fn get_user_name_a() {
        let mut ctx = crate::test_util::context();
        let size = || crate::Ptr::<u32>::new(0x3000);
        ctx.memory.write::<u32>(0x3000, 64);
        assert!(GetUserNameA(&mut ctx, crate::Ptr::new(0x2000), size()));
        assert_eq!(ctx.memory.read_str(0x2000), "user");
        assert_eq!(ctx.memory.read::<u32>(0x3000), 5);
        for (b, n) in [(0x2000, 4), (0, 64)] {
            ctx.memory.write::<u32>(0x3000, n);
            crate::kernel32::set_last_error(0);
            assert!(!GetUserNameA(&mut ctx, crate::Ptr::new(b), size()));
            assert_eq!(crate::kernel32::last_error(), 122);
            assert_eq!(ctx.memory.read::<u32>(0x3000), 5);
        }
    }

    /// The buffer is filled (two draws differ), and a buffer outside guest memory fails.
    #[test]
    fn system_function_036() {
        let mut ctx = crate::test_util::context();
        assert!(SystemFunction036(&mut ctx, 0x2000, 32));
        assert!(SystemFunction036(&mut ctx, 0x2020, 32));
        let a = ctx.memory.read::<[u8; 32]>(0x2000);
        let b = ctx.memory.read::<[u8; 32]>(0x2020);
        assert_ne!(a, b);
        assert_ne!(a, [0; 32]);
        assert!(SystemFunction036(&mut ctx, 0x2000, 0));
        assert!(!SystemFunction036(&mut ctx, 0xffff_fff0, 64));
    }
}
