// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

pub type HKEY = u32;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_MORE_DATA: u32 = 234;

/// A registry to read from, empty unless a program brings one: THESEUS_REGISTRY names a text
/// file of values, one per line, tab-separated: `<key path>\t<value name>\t<type>\t<data>`,
/// where the key path starts with HKLM, HKCU, HKCR or HKU, the type is sz, expand_sz or dword
/// (decimal, or hex after 0x), and `#` starts a comment line; the file is UTF-8. Keys and value
/// names are found case-insensitively (Unicode case folding). Text values are kept as UTF-16, as
/// Windows keeps them; the A functions convert through the ANSI code page (Windows-1252). Without
/// the file every key is missing, which some games depend on (Red Alert's Westwood Chat lookup).
mod registry {
    use std::{collections::HashMap, sync::Mutex};

    use super::HKEY;

    #[derive(Default)]
    struct Registry {
        /// Folded key path -> folded value name (see fold) -> (REG_* type, data; text as UTF-16LE).
        keys: HashMap<String, HashMap<String, (u32, Vec<u8>)>>,
        /// Open handles: the key path each stands for.
        open: HashMap<HKEY, String>,
        next: HKEY,
    }

    static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

    fn load() -> Registry {
        let mut r = Registry {
            next: 0x5e00_0001,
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
            // program's own code (issue 0611). The run goes on with every key missing.
            let data = match data {
                Ok(d) => d,
                Err(e) => {
                    log::error!("THESEUS_REGISTRY {path}: {e}: every key reads as missing");
                    crate::faked::faked!(
                        kind: "refused",
                        "advapi32",
                        "THESEUS_REGISTRY can't be read: an empty registry"
                    );
                    return r;
                }
            };
            let text = String::from_utf8_lossy(&data).into_owned();
            r.parse(&text);
            log::info!("registry: {} keys from {path}", r.keys.len());
        }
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

    impl Registry {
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
                let wide = |t: &str| -> Vec<u8> {
                    t.encode_utf16()
                        .chain(std::iter::once(0))
                        .flat_map(u16::to_le_bytes)
                        .collect()
                };
                let (ty, bytes) = match ty {
                    "sz" => (1, wide(data)),
                    "expand_sz" => (2, wide(data)),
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
                self.keys
                    .entry(super::fold(key))
                    .or_default()
                    .insert(super::fold(name), (ty, bytes));
            }
        }

        /// The key path a handle stands for: a root key's, or an opened one's.
        fn path(&self, h: HKEY) -> Option<String> {
            match root(h) {
                Some(s) => Some(s.to_string()),
                None => self.open.get(&h).cloned(),
            }
        }

        fn value(&self, key: HKEY, name: &str) -> Option<(u32, Vec<u8>)> {
            let path = self.path(key)?;
            let v = self.keys.get(&path)?.get(&super::fold(name)).cloned();
            log::debug!("registry: {path}\\{name}: {}", v.is_some());
            v
        }
    }

    fn with<T>(f: impl FnOnce(&mut Registry) -> T) -> T {
        let mut guard = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.get_or_insert_with(load))
    }

    fn root(h: HKEY) -> Option<&'static str> {
        Some(match h {
            0x8000_0000 => "HKCR",
            0x8000_0001 => "HKCU",
            0x8000_0002 => "HKLM",
            0x8000_0003 => "HKU",
            _ => return None,
        })
    }

    /// Whether `key` is a root or an open key.
    pub fn valid(key: HKEY) -> bool {
        with(|r| r.path(key).is_some())
    }

    /// Open `sub` under `parent`: a handle if the key, or a key below it, has values.
    pub fn open(parent: HKEY, sub: &str) -> Option<HKEY> {
        with(|r| {
            let base = r.path(parent)?;
            let sub = super::fold(sub.trim_matches('\\'));
            let path = if sub.is_empty() {
                base
            } else {
                format!("{base}\\{sub}")
            };
            let prefix = format!("{path}\\");
            let found = r.keys.keys().any(|k| *k == path || k.starts_with(&prefix));
            log::debug!("registry: open {path}: {found}");
            if !found {
                return None;
            }
            let h = r.next;
            r.next += 1;
            r.open.insert(h, path);
            Some(h)
        })
    }

    /// Create `sub` under `parent` (or open it): its handle, and whether it existed. Created
    /// keys and values set (set_value) live in memory for the run; nothing is written back.
    pub fn create(parent: HKEY, sub: &str) -> Option<(HKEY, bool)> {
        with(|r| {
            let base = r.path(parent)?;
            let sub = super::fold(sub.trim_matches('\\'));
            let path = if sub.is_empty() {
                base
            } else {
                format!("{base}\\{sub}")
            };
            let prefix = format!("{path}\\");
            let existed = r.keys.keys().any(|k| *k == path || k.starts_with(&prefix));
            r.keys.entry(path.clone()).or_default();
            let h = r.next;
            r.next += 1;
            r.open.insert(h, path);
            Some((h, existed))
        })
    }

    /// Delete `sub` under `parent` with its values (in memory, see create); false if it
    /// doesn't exist or has subkeys (RegDeleteKey deletes leaves only).
    pub fn delete(parent: HKEY, sub: &str) -> bool {
        with(|r| {
            let Some(base) = r.path(parent) else {
                return false;
            };
            let sub = super::fold(sub.trim_matches('\\'));
            let path = format!("{base}\\{sub}");
            let prefix = format!("{path}\\");
            if r.keys.keys().any(|k| k.starts_with(&prefix)) {
                return false;
            }
            r.keys.remove(&path).is_some()
        })
    }

    /// Delete a value of an opened key: None for an unknown handle, Some(false) for a value
    /// it doesn't have.
    pub fn delete_value(key: HKEY, name: &str) -> Option<bool> {
        with(|r| {
            let path = r.path(key)?;
            Some(
                r.keys
                    .get_mut(&path)
                    .is_some_and(|v| v.remove(&super::fold(name)).is_some()),
            )
        })
    }

    /// Set a value of an opened key (in memory, see create); false for an unknown handle.
    pub fn set_value(key: HKEY, name: &str, ty: u32, data: Vec<u8>) -> bool {
        with(|r| {
            let Some(path) = r.path(key) else {
                return false;
            };
            // Less than Windows does: nothing outlives the run. Within the run the value reads
            // back as on Windows, so a soft kind (strict runs go on: review of 7f4899d9).
            crate::faked::faked!(
                kind: "differs",
                "advapi32",
                "RegSetValueEx: the value is kept in memory for the run, not saved (Wine's registry keeps it)"
            );
            log::debug!(
                "registry: set {path}\\{name} (type {ty}, {} bytes)",
                data.len()
            );
            r.keys
                .entry(path)
                .or_default()
                .insert(super::fold(name), (ty, data));
            true
        })
    }

    /// A value of an opened key, or of a root key (HKEY_LOCAL_MACHINE...) itself.
    pub fn value(key: HKEY, name: &str) -> Option<(u32, Vec<u8>)> {
        with(|r| r.value(key, name))
    }

    pub fn close(key: HKEY) {
        with(|r| r.open.remove(&key));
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
            let game = &r.keys["HKLM\\SOFTWARE\\GAME"];
            assert_eq!(game["DEC"], (4, 42u32.to_le_bytes().to_vec()));
            assert_eq!(game["HEX"], (4, 0x1fu32.to_le_bytes().to_vec()));
            assert!(!game.contains_key("JUNK"));
            assert!(!game.contains_key("NEG"));
            // HKEY_LOCAL_MACHINE itself.
            let text: Vec<u8> = "at the root\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            assert_eq!(r.value(0x8000_0002, "rootvalue"), Some((1, text)));
            assert_eq!(r.value(0x8000_0001, "rootvalue"), None); // HKCU
            r.open.insert(7, "HKLM\\SOFTWARE\\GAME".into());
            assert_eq!(r.value(7, "HEX"), Some((4, 0x1fu32.to_le_bytes().to_vec())));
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

#[win32_derive::dllexport]
pub fn RegCloseKey(_ctx: &mut Context, hKey: HKEY) -> u32 /* WIN32_ERROR */ {
    registry::close(hKey);
    0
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
    _lpClass: u32,              /* WSTR */
    _dwOptions: u32,            /* REG_OPEN_CREATE_OPTIONS */
    _samDesired: u32,           /* REG_SAM_FLAGS */
    _lpSecurityAttributes: u32, /* SECURITY_ATTRIBUTES */
    phkResult: HKEY,
    lpdwDisposition: u32, /* REG_CREATE_KEY_DISPOSITION */
) -> u32 /* WIN32_ERROR */ {
    create_key(
        ctx,
        "RegCreateKeyExW",
        hKey,
        (lpSubKey, wide_arg),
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

/// Write `value` through `ptr` unless it is null (an optional out parameter).
fn put(ctx: &mut Context, ptr: crate::Ptr<u32>, value: u32) {
    if ptr.addr != 0 {
        ptr.write(&mut ctx.memory, value);
    }
}

/// There is no registry: every key is empty. Red Alert looks for Westwood Chat (Internet Game)
/// and modems by listing a root key's subkeys (Get_Registry_Sub_Key: RegQueryInfoKey, then
/// RegEnumKeyEx for each), and finds none.
#[win32_derive::dllexport]
pub fn RegQueryInfoKeyA(
    ctx: &mut Context,
    _hKey: HKEY,
    lpClass: crate::Ptr<u8>,
    lpcchClass: crate::Ptr<u32>,
    _lpReserved: u32,
    lpcSubKeys: crate::Ptr<u32>,
    lpcbMaxSubKeyLen: crate::Ptr<u32>,
    lpcbMaxClassLen: crate::Ptr<u32>,
    lpcValues: crate::Ptr<u32>,
    lpcbMaxValueNameLen: crate::Ptr<u32>,
    lpcbMaxValueLen: crate::Ptr<u32>,
    lpcbSecurityDescriptor: crate::Ptr<u32>,
    lpftLastWriteTime: u32, /* FILETIME */
) -> u32 /* WIN32_ERROR */ {
    // An empty class name, if there is room for its terminator.
    if lpClass.addr != 0 && lpcchClass.addr != 0 && lpcchClass.read(&ctx.memory).unwrap_or(0) > 0 {
        ctx.memory.write::<u8>(lpClass.addr, 0);
    }
    for ptr in [
        lpcchClass,
        lpcSubKeys,
        lpcbMaxSubKeyLen,
        lpcbMaxClassLen,
        lpcValues,
        lpcbMaxValueNameLen,
        lpcbMaxValueLen,
        lpcbSecurityDescriptor,
    ] {
        put(ctx, ptr, 0);
    }
    if lpftLastWriteTime != 0 {
        ctx.memory.write::<u64>(lpftLastWriteTime, 0);
    }
    0 // ERROR_SUCCESS
}

/// RegEnumKeyExA: no key has subkeys here, THESEUS_REGISTRY's included: ERROR_NO_MORE_ITEMS
/// (faked: Wine enumerates the key's subkeys; issue 1963).
// provenance: wine-informed dlls/kernelbase/registry.c RegEnumKeyExA
// Wine: dlls/kernelbase/registry.c RegEnumKeyExA (STATUS_NO_MORE_ENTRIES past the last subkey: ERROR_NO_MORE_ITEMS)
#[win32_derive::dllexport]
pub fn RegEnumKeyExA(
    ctx: &mut Context,
    hKey: HKEY,
    dwIndex: u32,
    lpName: u32,
    lpcchName: u32,
    _lpReserved: u32,
    _lpClass: u32,
    _lpcchClass: u32,
    _lpftLastWriteTime: u32,
) -> u32 /* WIN32_ERROR */ {
    // *lpcchName, the name buffer's size in characters.
    let name_len = crate::guest::user_bytes(&ctx.memory, lpcchName, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes);
    enum_key(hKey, dwIndex, lpName, name_len)
}

/// RegEnumKeyExA's enumeration, given the name buffer and its size in characters (RegEnumKeyA
/// passes its cchName, RegEnumKeyExA *lpcchName): there is no subkey to write into it.
fn enum_key(hKey: HKEY, dwIndex: u32, lpName: u32, name_len: Option<u32>) -> u32 {
    let _ = (hKey, dwIndex, lpName, name_len);
    crate::faked::faked!(
        "advapi32",
        "RegEnumKeyExA/RegEnumKeyA: every key has no subkeys, THESEUS_REGISTRY's included: ERROR_NO_MORE_ITEMS (Wine enumerates them; issue 1963)"
    );
    ERROR_NO_MORE_ITEMS
}

/// There is no registry: no value exists.
#[win32_derive::dllexport]
pub fn RegQueryValueA(
    _ctx: &mut Context,
    _hKey: HKEY,
    _lpSubKey: u32,
    _lpData: u32,
    _lpcbData: u32,
) -> u32 /* WIN32_ERROR */ {
    ERROR_FILE_NOT_FOUND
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

/// Store a key handle through a result pointer; false (logged) if it isn't guest memory the
/// program may write (Wine's store would fault: guest::bad_pointer).
fn store_key(ctx: &mut Context, call: &str, at: u32, h: HKEY) -> bool {
    if crate::guest::write_user(&mut ctx.memory, at, &h.to_le_bytes()) {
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
    // Wine: a root key with no subkey is itself (given somewhere to store it).
    if phkResult != 0 && sub.is_empty() && (0x8000_0000..=0x8000_0006).contains(&hKey) {
        return if store_key(ctx, call, phkResult, hKey) {
            0
        } else {
            crate::guest::ERROR_NOACCESS
        };
    }
    // Wine: RegOpenKeyExW refuses a NULL result pointer (ERROR_INVALID_PARAMETER); the A
    // function's NtOpenKeyEx stores through it (a fault: ERROR_NOACCESS, bad_pointer below).
    if phkResult == 0 && !ansi {
        return 87; // ERROR_INVALID_PARAMETER
    }
    // Wine: Win95 ignores the access mask (!is_version_nt(): MAXIMUM_ALLOWED), in the A function.
    const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
    let nt = crate::kernel32::osversion::rtl_version().platform == 2; // VER_PLATFORM_WIN32_NT
    let access = if nt || !ansi {
        samDesired
    } else {
        MAXIMUM_ALLOWED
    };
    // Wine 12 (tools/wineprobe/advapi32_regopen.c): the server looks the key up before it checks
    // the access, so a bad handle is ERROR_INVALID_HANDLE and a missing key
    // ERROR_FILE_NOT_FOUND whatever the access; an existing key opened with no access (or only
    // the KEY_WOW64_* view bits) is ERROR_ACCESS_DENIED (issues 0635, 0743). *retkey is NULL on
    // failure.
    if !store_key(ctx, call, phkResult, 0) {
        return crate::guest::ERROR_NOACCESS;
    }
    if !registry::valid(hKey) {
        return 6; // ERROR_INVALID_HANDLE
    }
    let Some(h) = registry::open(hKey, sub) else {
        return ERROR_FILE_NOT_FOUND;
    };
    const KEY_WOW64_MASK: u32 = 0x0300;
    if access & !KEY_WOW64_MASK == 0 {
        registry::close(h);
        return 5; // ERROR_ACCESS_DENIED
    }
    store_key(ctx, call, phkResult, h);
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
        return 87; // ERROR_INVALID_PARAMETER
    }
    // provenance: wine-informed dlls/kernelbase/registry.c get_special_root_hkey (RegQueryValueExA)
    // Wine: get_special_root_hkey(NULL) fails before anything is stored: ERROR_INVALID_HANDLE
    // with *type and *count untouched (a NULL key, as RegOpenKeyExA's failure leaves).
    if hKey == 0 {
        return 6; // ERROR_INVALID_HANDLE
    }
    if lpType != 0 {
        ctx.memory.write::<u32>(lpType, 0); // REG_NONE
    }
    if lpData == 0 && lpcbData != 0 {
        ctx.memory.write::<u32>(lpcbData, 0);
    }
    // provenance: wine-informed dlls/kernelbase/registry.c RegQueryValueExA (NtQueryValueKey on an unopened key)
    // Wine: any other key that isn't open fails in NtQueryValueKey, after the stores above.
    if !registry::valid(hKey) {
        return 6; // ERROR_INVALID_HANDLE
    }
    let Some((ty, data)) = registry::value(hKey, name) else {
        return ERROR_FILE_NOT_FOUND;
    };
    // The A functions get text in the ANSI code page (Wine: RtlUnicodeToMultiByteN).
    let text = is_text(ty);
    let data: Vec<u8> = if !wide && text {
        wide_to_ansi(&data)
    } else {
        data
    };
    if lpType != 0 {
        ctx.memory.write::<u32>(lpType, ty);
    }
    if lpcbData == 0 {
        return 0;
    }
    let room = ctx.memory.read::<u32>(lpcbData) as usize;
    ctx.memory.write::<u32>(lpcbData, data.len() as u32);
    if lpData == 0 {
        return 0;
    }
    if room < data.len() {
        return ERROR_MORE_DATA;
    }
    // Wine: dlls/kernelbase/registry.c RegQueryValueExA -> NtQueryValueKey, whose user-buffer check returns
    // STATUS_ACCESS_VIOLATION: ERROR_NOACCESS (guest::bad_pointer).
    if !crate::guest::write_bytes(&mut ctx.memory, lpData, &data) {
        crate::guest::bad_pointer(call, lpData);
        return crate::guest::ERROR_NOACCESS;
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
            crate::guest::write_bytes(&mut ctx.memory, end, if wide { &[0u8, 0] } else { &[0u8] });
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
    if registry::set_value(hKey, &name, dwType, data) {
        0
    } else {
        6 // ERROR_INVALID_HANDLE
    }
}

#[win32_derive::dllexport]
pub fn GetUserNameW(
    ctx: &mut Context,
    lpBuffer: crate::Ptr<u16>,
    pcbBuffer: crate::Ptr<u32>,
) -> bool {
    let name: Vec<u16> = "user".encode_utf16().collect();
    let size = ctx.memory.read::<u32>(pcbBuffer.addr);
    ctx.memory
        .write::<u32>(pcbBuffer.addr, name.len() as u32 + 1);
    if size < name.len() as u32 + 1 {
        return false;
    }
    for (i, u) in name.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u16>(lpBuffer.addr + 2 * i as u32, *u);
    }
    true
}

// ---- CryptoAPI: no cryptographic provider. Programs then use their own fallbacks (e.g.
// ioquake3's Sys_RandomBytes reports failure and seeds from the time).
//
// CryptAcquireContext is refused (faked: Windows and Wine have the Microsoft providers), so no
// provider, hash or key handle ever exists; every other function gets a handle that isn't one
// and answers as Wine's does then: FALSE with ERROR_INVALID_PARAMETER (crypt.c
// pointer_from_handle). Issue 1101: they returned FALSE (or TRUE) with the last error untouched.

const ERROR_INVALID_PARAMETER: u32 = 87;
/// NTE_PROV_TYPE_NOT_DEF: no provider of the type is registered.
const NTE_PROV_TYPE_NOT_DEF: u32 = 0x8009_0017;
const NTE_BAD_PROV_TYPE: u32 = 0x8009_0014;
/// crypt.h MAXPROVTYPES.
const MAX_PROV_TYPES: u32 = 999;

/// A handle that can't be a provider, hash or key (none is ever made): FALSE,
/// ERROR_INVALID_PARAMETER.
// provenance: wine-informed dlls/advapi32/crypt.c pointer_from_handle
// Wine: dlls/advapi32/crypt.c pointer_from_handle (SetLastError(ERROR_INVALID_PARAMETER))
fn not_a_crypt_handle(what: &str, handle: u32) -> bool {
    log::warn!("{what}({handle:#x}): no such CryptoAPI handle (no provider is ever acquired)");
    crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
    false
}

/// Refused: no cryptographic service provider (NTE_PROV_TYPE_NOT_DEF), through faked!.
// provenance: wine-informed dlls/advapi32/crypt.c CryptAcquireContextW
// Wine: dlls/advapi32/crypt.c CryptAcquireContextW (NTE_PROV_TYPE_NOT_DEF when no provider of the type is registered)
#[win32_derive::dllexport]
pub fn CryptAcquireContextA(
    _ctx: &mut Context,
    phProv: u32,
    _szContainer: u32,
    _szProvider: u32,
    dwProvType: u32,
    _dwFlags: u32,
) -> bool {
    // Wine's argument checks come first: the type, then the handle's pointer.
    if !(1..=MAX_PROV_TYPES).contains(&dwProvType) {
        crate::kernel32::set_last_error(NTE_BAD_PROV_TYPE);
        return false;
    }
    if phProv == 0 {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    crate::faked::faked!(
        "advapi32",
        "CryptAcquireContextA refused (NTE_PROV_TYPE_NOT_DEF): no cryptographic provider"
    );
    crate::kernel32::set_last_error(NTE_PROV_TYPE_NOT_DEF);
    false
}
// Wine: dlls/advapi32/crypt.c CryptReleaseContext (provider_from_handle)
#[win32_derive::dllexport]
pub fn CryptReleaseContext(_ctx: &mut Context, hProv: u32, _dwFlags: u32) -> bool {
    not_a_crypt_handle("CryptReleaseContext", hProv)
}
// Wine: dlls/advapi32/crypt.c CryptGenRandom (provider_from_handle)
#[win32_derive::dllexport]
pub fn CryptGenRandom(_ctx: &mut Context, hProv: u32, _dwLen: u32, _pbBuffer: u32) -> bool {
    not_a_crypt_handle("CryptGenRandom", hProv)
}
// Wine: dlls/advapi32/crypt.c CryptCreateHash (provider_from_handle)
#[win32_derive::dllexport]
pub fn CryptCreateHash(
    _ctx: &mut Context,
    hProv: u32,
    _Algid: u32,
    _hKey: u32,
    _dwFlags: u32,
    _phHash: u32,
) -> bool {
    not_a_crypt_handle("CryptCreateHash", hProv)
}
// Wine: dlls/advapi32/crypt.c CryptHashData (hash_from_handle)
#[win32_derive::dllexport]
pub fn CryptHashData(
    _ctx: &mut Context,
    hHash: u32,
    _pbData: u32,
    _dwDataLen: u32,
    _dwFlags: u32,
) -> bool {
    not_a_crypt_handle("CryptHashData", hHash)
}
// Wine: dlls/advapi32/crypt.c CryptGetHashParam (hash_from_handle)
#[win32_derive::dllexport]
pub fn CryptGetHashParam(
    _ctx: &mut Context,
    hHash: u32,
    _dwParam: u32,
    _pbData: u32,
    _pdwDataLen: u32,
    _dwFlags: u32,
) -> bool {
    not_a_crypt_handle("CryptGetHashParam", hHash)
}
// Wine: dlls/advapi32/crypt.c CryptDestroyHash (hash_from_handle)
#[win32_derive::dllexport]
pub fn CryptDestroyHash(_ctx: &mut Context, hHash: u32) -> bool {
    not_a_crypt_handle("CryptDestroyHash", hHash)
}
// Wine: dlls/advapi32/crypt.c CryptDestroyKey (key_from_handle)
#[win32_derive::dllexport]
pub fn CryptDestroyKey(_ctx: &mut Context, hKey: u32) -> bool {
    not_a_crypt_handle("CryptDestroyKey", hKey)
}
// Wine: dlls/advapi32/crypt.c CryptImportKey (provider_from_handle)
#[win32_derive::dllexport]
pub fn CryptImportKey(
    _ctx: &mut Context,
    hProv: u32,
    _pbData: u32,
    _dwDataLen: u32,
    _hPubKey: u32,
    _dwFlags: u32,
    _phKey: u32,
) -> bool {
    not_a_crypt_handle("CryptImportKey", hProv)
}
// Wine: dlls/advapi32/crypt.c CryptSignHashA -> CryptSignHashW (hash_from_handle)
#[win32_derive::dllexport]
pub fn CryptSignHashA(
    _ctx: &mut Context,
    hHash: u32,
    _dwKeySpec: u32,
    _sDescription: u32,
    _dwFlags: u32,
    _pbSignature: u32,
    _pdwSigLen: u32,
) -> bool {
    not_a_crypt_handle("CryptSignHashA", hHash)
}
// Wine: dlls/advapi32/crypt.c CryptVerifySignatureA -> CryptVerifySignatureW (hash_from_handle)
#[win32_derive::dllexport]
pub fn CryptVerifySignatureA(
    _ctx: &mut Context,
    hHash: u32,
    _pbSignature: u32,
    _dwSigLen: u32,
    _hPubKey: u32,
    _sDescription: u32,
    _dwFlags: u32,
) -> bool {
    not_a_crypt_handle("CryptVerifySignatureA", hHash)
}

#[cfg(test)]
#[path = "advapi32_crypt_tests.rs"]
mod crypt_tests;

// Security descriptor strings (SDDL): sddl.rs.
mod sddl;
pub use sddl::*;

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
    _lpClass: u32,
    _dwOptions: u32,
    _samDesired: u32,
    _lpSecurityAttributes: u32,
    phkResult: u32,
    lpdwDisposition: u32,
) -> u32 /* WIN32_ERROR */ {
    create_key(
        ctx,
        "RegCreateKeyExA",
        hKey,
        (lpSubKey, ansi_arg),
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
fn create_key(
    ctx: &mut Context,
    call: &str,
    hKey: HKEY,
    sub: (u32, fn(&Context, u32) -> String),
    reserved: u32,
    phkResult: u32,
    lpdwDisposition: u32,
) -> u32 {
    if phkResult == 0 {
        return 1010; // ERROR_BADKEY
    }
    if reserved != 0 {
        return 87; // ERROR_INVALID_PARAMETER
    }
    // A NULL key fails in get_special_root_hkey before NtCreateKey (nothing stored).
    if hKey == 0 {
        return 6; // ERROR_INVALID_HANDLE
    }
    // NtCreateKey clears *key first (a pointer it can't write faults).
    if !store_key(ctx, call, phkResult, 0) {
        return crate::guest::ERROR_NOACCESS;
    }
    if !registry::valid(hKey) {
        return 6; // ERROR_INVALID_HANDLE
    }
    let sub = (sub.1)(ctx, sub.0);
    let Some((h, existed)) = registry::create(hKey, &sub) else {
        return 6; // ERROR_INVALID_HANDLE
    };
    store_key(ctx, call, phkResult, h);
    if lpdwDisposition != 0 {
        // REG_OPENED_EXISTING_KEY or REG_CREATED_NEW_KEY
        ctx.memory
            .write::<u32>(lpdwDisposition, if existed { 2 } else { 1 });
    }
    0
}

/// Delete a key (in memory for the run, as created keys are; see registry::create).
// Wine: dlls/advapi32/registry.c RegDeleteKeyA (RegDeleteKeyExA: a key with subkeys or none
// is an error; here ERROR_FILE_NOT_FOUND)
#[win32_derive::dllexport]
pub fn RegDeleteKeyA(ctx: &mut Context, hKey: HKEY, lpSubKey: u32) -> u32 /* WIN32_ERROR */ {
    let sub = ansi_arg(ctx, lpSubKey);
    if registry::delete(hKey, &sub) {
        0
    } else {
        ERROR_FILE_NOT_FOUND
    }
}

/// RegDeleteValueA: a value of an open key goes (in memory, as the key's values are kept);
/// a value it doesn't have is ERROR_FILE_NOT_FOUND, a key that isn't open ERROR_INVALID_HANDLE.
// Wine: dlls/kernelbase/registry.c RegDeleteValueA
#[win32_derive::dllexport]
pub fn RegDeleteValueA(ctx: &mut Context, hKey: HKEY, lpValueName: u32) -> u32 {
    let name = ansi_arg(ctx, lpValueName);
    match registry::delete_value(hKey, &name) {
        None => 6, // ERROR_INVALID_HANDLE
        Some(true) => 0,
        Some(false) => ERROR_FILE_NOT_FOUND,
    }
}

#[win32_derive::dllexport]
pub fn RegFlushKey(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn RegGetValueW(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
) -> u32 {
    crate::unimplemented_call!("advapi32!RegGetValueW", 0x2u32, a0, a1, a2, a3, a4, a5, a6)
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
    if registry::set_value(hKey, &name, dwType, data) {
        0
    } else {
        6 // ERROR_INVALID_HANDLE
    }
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
    if lpSubKey == 0 || ctx.memory.read::<u8>(lpSubKey) == 0 {
        ctx.memory.write::<u32>(phkResult, hKey);
        return 0;
    }
    RegOpenKeyExA(ctx, hKey, lpSubKey, 0, 0x0200_0000, phkResult) // MAXIMUM_ALLOWED
}

// Security: tokens, SIDs, ACLs and security descriptors, as far as a program checking whether its
// user is an administrator goes (Halo's OpenThreadToken/OpenProcessToken, DuplicateToken,
// AllocateAndInitializeSid(Administrators), a DACL granting that SID access, AccessCheck). The
// user is an administrator: AccessCheck grants what is asked. SIDs and ACLs are built in guest
// memory with their real layouts, since programs size and copy them.

/// The process token (OpenProcessToken) and its duplicates: one pseudo handle.
pub(crate) const TOKEN_HANDLE: u32 = 0x7ec0_0001;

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
    match token::thread_token_level(ctx) {
        None => {
            crate::kernel32::set_last_error(1008); // ERROR_NO_TOKEN
            return false;
        }
        Some(token::SECURITY_ANONYMOUS) => {
            crate::kernel32::set_last_error(1347); // ERROR_CANT_OPEN_ANONYMOUS
            return false;
        }
        Some(_) => {}
    }
    if !crate::guest::write_user(&mut ctx.memory, TokenHandle, &TOKEN_HANDLE.to_le_bytes()) {
        crate::guest::bad_pointer("OpenThreadToken", TokenHandle);
        crate::kernel32::set_last_error(998); // ERROR_NOACCESS
        return false;
    }
    true
}

#[win32_derive::dllexport]
pub fn OpenProcessToken(
    ctx: &mut Context,
    _ProcessHandle: u32,
    _DesiredAccess: u32,
    TokenHandle: u32,
) -> bool {
    ctx.memory.write::<u32>(TokenHandle, TOKEN_HANDLE);
    true
}

#[win32_derive::dllexport]
pub fn DuplicateToken(
    ctx: &mut Context,
    _ExistingTokenHandle: u32,
    _ImpersonationLevel: u32,
    DuplicateTokenHandle: u32,
) -> bool {
    ctx.memory.write::<u32>(DuplicateTokenHandle, TOKEN_HANDLE);
    true
}

/// A SID's size: 8 bytes of header and authority, 4 per subauthority.
fn sid_len(count: u32) -> u32 {
    8 + 4 * count
}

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
    let count = (nSubAuthorityCount & 0xff).min(8);
    let sid = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, sid_len(count));
    ctx.memory.write::<u8>(sid, 1); // Revision
    ctx.memory.write::<u8>(sid + 1, count as u8);
    let authority: [u8; 6] = ctx.memory.read(pIdentifierAuthority);
    ctx.memory.write(sid + 2, authority);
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
    for i in 0..count {
        ctx.memory.write::<u32>(sid + 8 + 4 * i, subs[i as usize]);
    }
    ctx.memory.write::<u32>(pSid, sid);
    true
}

#[win32_derive::dllexport]
pub fn FreeSid(ctx: &mut Context, pSid: u32) -> u32 {
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, pSid);
    0
}

#[win32_derive::dllexport]
pub fn GetLengthSid(ctx: &mut Context, pSid: u32) -> u32 {
    sid_len(ctx.memory.read::<u8>(pSid + 1) as u32)
}

/// InitializeAcl: an empty ACL header (revision, size, no ACEs).
#[win32_derive::dllexport]
pub fn InitializeAcl(ctx: &mut Context, pAcl: u32, nAclLength: u32, dwAclRevision: u32) -> bool {
    ctx.memory.write::<u8>(pAcl, dwAclRevision as u8);
    ctx.memory.write::<u8>(pAcl + 1, 0);
    ctx.memory.write::<u16>(pAcl + 2, nAclLength as u16);
    ctx.memory.write::<u16>(pAcl + 4, 0); // AceCount
    ctx.memory.write::<u16>(pAcl + 6, 0);
    true
}

/// AddAccessAllowedAce: counted, not stored (AccessCheck grants everything anyway).
#[win32_derive::dllexport]
pub fn AddAccessAllowedAce(
    ctx: &mut Context,
    pAcl: u32,
    _dwAceRevision: u32,
    _AccessMask: u32,
    _pSid: u32,
) -> bool {
    let n = ctx.memory.read::<u16>(pAcl + 4);
    ctx.memory.write::<u16>(pAcl + 4, n + 1);
    true
}

/// InitializeSecurityDescriptor: an absolute descriptor (SECURITY_DESCRIPTOR, 20 bytes), empty.
#[win32_derive::dllexport]
pub fn InitializeSecurityDescriptor(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    dwRevision: u32,
) -> bool {
    ctx.memory[pSecurityDescriptor..][..20].fill(0);
    ctx.memory
        .write::<u8>(pSecurityDescriptor, dwRevision as u8);
    true
}

#[win32_derive::dllexport]
pub fn SetSecurityDescriptorDacl(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    bDaclPresent: bool,
    pDacl: u32,
    _bDaclDefaulted: bool,
) -> bool {
    const SE_DACL_PRESENT: u16 = 4;
    let control = ctx.memory.read::<u16>(pSecurityDescriptor + 2);
    let control = if bDaclPresent {
        control | SE_DACL_PRESENT
    } else {
        control & !SE_DACL_PRESENT
    };
    ctx.memory.write::<u16>(pSecurityDescriptor + 2, control);
    ctx.memory.write::<u32>(pSecurityDescriptor + 16, pDacl);
    true
}

#[win32_derive::dllexport]
pub fn SetSecurityDescriptorOwner(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    pOwner: u32,
    _bOwnerDefaulted: bool,
) -> bool {
    ctx.memory.write::<u32>(pSecurityDescriptor + 4, pOwner);
    true
}

#[win32_derive::dllexport]
pub fn SetSecurityDescriptorGroup(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    pGroup: u32,
    _bGroupDefaulted: bool,
) -> bool {
    ctx.memory.write::<u32>(pSecurityDescriptor + 8, pGroup);
    true
}

#[win32_derive::dllexport]
pub fn IsValidSecurityDescriptor(ctx: &mut Context, pSecurityDescriptor: u32) -> bool {
    ctx.memory.read::<u8>(pSecurityDescriptor) == 1 // SECURITY_DESCRIPTOR_REVISION
}

/// AccessCheck: everything asked for is granted (the user is an administrator). An access
/// mask with generic rights still in it is ERROR_GENERIC_NOT_MAPPED, as on Windows.
// provenance: wine-informed dlls/ntdll/sec.c NtAccessCheck
// Wine: dlls/kernelbase/security.c AccessCheck; dlls/advapi32/tests/security.c test_AccessCheck (0xffffffff: ERROR_GENERIC_NOT_MAPPED)
#[win32_derive::dllexport]
pub fn AccessCheck(
    ctx: &mut Context,
    _pSecurityDescriptor: u32,
    _ClientToken: u32,
    DesiredAccess: u32,
    _GenericMapping: u32,
    _PrivilegeSet: u32,
    _PrivilegeSetLength: u32,
    GrantedAccess: u32,
    AccessStatus: u32,
) -> bool {
    if DesiredAccess & 0xf000_0000 != 0 {
        crate::kernel32::set_last_error(1798); // ERROR_GENERIC_NOT_MAPPED
        return false;
    }
    crate::faked::faked!(
        "advapi32",
        "AccessCheck: grants every access asked for without reading the DACL (the user is an administrator)"
    );
    ctx.memory.write::<u32>(GrantedAccess, DesiredAccess);
    ctx.memory.write::<u32>(AccessStatus, 1);
    true
}

#[win32_derive::dllexport]
pub fn RegCreateKeyA(ctx: &mut Context, hKey: HKEY, lpSubKey: u32, phkResult: u32) -> u32 {
    RegCreateKeyExA(ctx, hKey, lpSubKey, 0, 0, 0, 0, 0, phkResult, 0)
}

/// RegEnumKeyA: RegEnumKeyExA's enumeration with cchName as the name buffer's size (a key has
/// no subkeys here: ERROR_NO_MORE_ITEMS, faked; issue 1963).
// provenance: wine-informed dlls/advapi32/registry.c RegEnumKeyA
// Wine: dlls/advapi32/registry.c RegEnumKeyA (RegEnumKeyExA(hkey, index, name, &name_len, NULL, ...))
#[win32_derive::dllexport]
pub fn RegEnumKeyA(ctx: &mut Context, hKey: HKEY, dwIndex: u32, lpName: u32, cchName: u32) -> u32 {
    let _ = ctx;
    enum_key(hKey, dwIndex, lpName, Some(cchName))
}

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
                assert_eq!(registry::open(0x8000_0002, "Software"), None);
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
