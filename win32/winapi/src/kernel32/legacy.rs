//! kernel32 functions statically linked MFC and Win32 console code reach while starting up
//! (Prey's engine, whose id Tech 4 tools link MFC statically): local and global memory sizes
//! and reallocation, global atoms, private profile strings (no .ini files: the defaults), the
//! console the engine opens for its log, process quotas, and a few string helpers.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use super::lock;
use crate::Ptr;

// ---- Local and global memory (fixed: handle = pointer, as GlobalAlloc/LocalAlloc hand out)

const LMEM_ZEROINIT: u32 = 0x40;
const LMEM_MODIFY: u32 = 0x80;
const LMEM_DISCARDABLE: u32 = 0x0F00;

/// LocalReAlloc: LMEM_MODIFY only changes flags (of fixed memory: nothing); otherwise as
/// GlobalReAlloc, with LMEM_MOVEABLE, LMEM_ZEROINIT and LMEM_DISCARDABLE passed on (a fixed or
/// locked block without LMEM_MOVEABLE stays in place) and hMem 0 ERROR_INVALID_HANDLE (Wine:
/// dlls/kernelbase/memory.c LocalReAlloc, issue 1133).
// Wine: dlls/kernelbase/memory.c LocalReAlloc
#[win32_derive::dllexport]
pub fn LocalReAlloc(ctx: &mut Context, hMem: u32, uBytes: u32, uFlags: u32) -> u32 {
    const LMEM_MOVEABLE: u32 = 0x2;
    // NULL isn't a block, LMEM_MODIFY or not.
    if hMem == 0 {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    }
    if uFlags & LMEM_MODIFY != 0 {
        return hMem;
    }
    let mut flags = super::GMEM::empty();
    if uFlags & LMEM_ZEROINIT != 0 {
        flags |= super::GMEM::ZEROINIT;
    }
    if uFlags & LMEM_MOVEABLE != 0 {
        flags |= super::GMEM::MOVEABLE;
    }
    // Wine: dlls/kernelbase/memory.c LocalReAlloc: LMEM_DISCARDABLE (0x0F00) without
    // LMEM_MODIFY is ERROR_INVALID_PARAMETER (issue 1250: it was dropped).
    if uFlags & LMEM_DISCARDABLE != 0 {
        flags |= super::GMEM::DISCARDABLE;
    }
    super::GlobalReAlloc(ctx, hMem, uBytes, flags)
}

// Wine: dlls/kernel32/heap.c GlobalSize -> LocalSize
#[win32_derive::dllexport]
pub fn GlobalSize(ctx: &mut Context, hMem: u32) -> u32 {
    if hMem == 0 {
        return 0;
    }
    let k = lock();
    // Not a block of the heap, or one freed (GlobalFree, issue 1409): 0 with
    // ERROR_INVALID_HANDLE (Wine: dlls/kernel32/heap.c LocalSize, HeapValidate first), before
    // its header is read (GlobalSize(2) read addr-4).
    if !k.process_heap.is_live(&ctx.memory, hMem) {
        drop(k);
        super::set_last_error(6);
        return 0;
    }
    k.process_heap.size(&mut ctx.memory, hMem)
}

/// GlobalFlags: fixed, unlocked, not discarded: 0 (every block here is fixed; Wine returns 0
/// for a fixed block's pointer).
// Wine: dlls/kernel32/heap.c GlobalFlags
#[win32_derive::dllexport]
pub fn GlobalFlags(_ctx: &mut Context, _hMem: u32) -> u32 {
    0
}

// ---- Global atoms: strings by 16-bit numbers from 0xC000, case-insensitive.

struct Atoms {
    names: Vec<(String, u32)>,
}

static ATOMS: std::sync::Mutex<Atoms> = std::sync::Mutex::new(Atoms { names: Vec::new() });

fn atoms() -> std::sync::MutexGuard<'static, Atoms> {
    ATOMS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// String atoms are 0xC000 up to 0xFFFF: index `i` of the table, if it has a number.
fn atom_of(i: usize) -> Option<u16> {
    u16::try_from(i).ok()?.checked_add(0xc000)
}

/// The table index of string atom `atom`, if it is one.
fn index_of(atom: u16) -> Option<usize> {
    atom.checked_sub(0xc000).map(usize::from)
}

/// An integral atom. Wine: dlls/kernel32/atom.c check_integral_atom: a pointer with a zero
/// high word (MAKEINTATOM) is one, 0 with ERROR_INVALID_PARAMETER from 0xC000 on. Then
/// dlls/ntdll/unix/sync.c is_integral_atom (NtAddAtom/NtFindAtom): a name that is '#' and
/// nothing but one or more decimal digits is one, the number taken mod 0x10000 (RTL_ATOM
/// arithmetic: "#70000" is 4464); 0 or 0xC000 and up is ERROR_INVALID_PARAMETER ("#0",
/// "#49152"). Anything else ("#", "#+5", "#12a") is a string atom's name: None.
fn int_atom(ctx: &Context, p: u32) -> Option<u16> {
    if p >> 16 == 0 {
        if p >= 0xc000 {
            super::set_last_error(87); // ERROR_INVALID_PARAMETER
            return Some(0);
        }
        return Some(p as u16);
    }
    let s = ctx.memory.read_str(p);
    let digits = s.strip_prefix('#')?;
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let atom = digits.bytes().fold(0u16, |a, c| {
        a.wrapping_mul(10)
            .wrapping_add(u16::from(c.wrapping_sub(b'0')))
    });
    if atom == 0 || atom >= 0xc000 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return Some(0);
    }
    Some(atom)
}

/// The longest atom name (MAX_ATOM_LEN).
const MAX_ATOM_LEN: usize = 255;

/// Atom names match case-insensitively; an atom keeps the case it was first added with.
// Wine: dlls/kernel32/atom.c GlobalAddAtomA (an empty name or one longer than MAX_ATOM_LEN is
// ERROR_INVALID_PARAMETER; a full table, 0x4000 string atoms, fails as NtAddAtom's
// STATUS_NO_MEMORY).
#[win32_derive::dllexport]
pub fn GlobalAddAtomA(ctx: &mut Context, lpString: u32) -> u16 {
    if let Some(a) = int_atom(ctx, lpString) {
        return a;
    }
    let s = ctx.memory.read_str(lpString);
    add_global_atom(&s).unwrap_or(0)
}

/// GlobalAddAtom of a string atom's name (a reference more on an atom already there), for
/// callers holding the name as a string (user32's window properties). None (the error set) for
/// an empty or too long name or a full table.
pub(crate) fn add_global_atom(s: &str) -> Option<u16> {
    if s.is_empty() || s.len() > MAX_ATOM_LEN {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return None;
    }
    let mut t = atoms();
    if let Some(i) = t
        .names
        .iter()
        .position(|n| n.1 > 0 && n.0.eq_ignore_ascii_case(s))
    {
        if let Some(n) = t.names.get_mut(i) {
            n.1 = n.1.saturating_add(1);
        }
        return atom_of(i);
    }
    let i = match t.names.iter().position(|n| n.1 == 0) {
        Some(i) => i,
        None => t.names.len(),
    };
    let Some(atom) = atom_of(i) else {
        drop(t);
        super::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return None;
    };
    match t.names.get_mut(i) {
        Some(n) => *n = (s.to_string(), 1),
        None => t.names.push((s.to_string(), 1)),
    }
    Some(atom)
}

/// GlobalFindAtom of a string atom's name, without setting an error: None if it isn't there.
pub(crate) fn find_global_atom(s: &str) -> Option<u16> {
    atoms()
        .names
        .iter()
        .position(|n| n.1 > 0 && n.0.eq_ignore_ascii_case(s))
        .and_then(atom_of)
}

// Wine: dlls/kernel32/atom.c GlobalFindAtomA (0, ERROR_FILE_NOT_FOUND, for a name not there).
#[win32_derive::dllexport]
pub fn GlobalFindAtomA(ctx: &mut Context, lpString: u32) -> u16 {
    if let Some(a) = int_atom(ctx, lpString) {
        return a;
    }
    let s = ctx.memory.read_str(lpString);
    // Wine: an empty name converts to no characters: ERROR_INVALID_PARAMETER.
    if s.is_empty() {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let found = atoms()
        .names
        .iter()
        .position(|n| n.1 > 0 && n.0.eq_ignore_ascii_case(&s))
        .and_then(atom_of);
    found.unwrap_or_else(|| {
        super::set_last_error(2); // ERROR_FILE_NOT_FOUND
        0
    })
}

// Wine: dlls/kernel32/atom.c GlobalDeleteAtom (0; the atom back for one that isn't there,
// ERROR_INVALID_HANDLE).
#[win32_derive::dllexport]
pub fn GlobalDeleteAtom(_ctx: &mut Context, nAtom: u16) -> u16 {
    if let Some(i) = index_of(nAtom) {
        match atoms().names.get_mut(i) {
            Some(n) if n.1 > 0 => n.1 = n.1.saturating_sub(1),
            _ => {
                super::set_last_error(6); // ERROR_INVALID_HANDLE
                return nAtom;
            }
        }
    }
    0
}

/// The atom's name into lpBuffer (nSize bytes with its NUL): its length, or 0 for an unknown
/// atom; a size of 0 or less, or a name that doesn't fit (it is copied cut short), is 0 with
/// ERROR_MORE_DATA. A buffer outside guest memory is 0 with ERROR_INVALID_PARAMETER (Wine would
/// fault in its memcpy).
// Wine: dlls/kernel32/atom.c GlobalGetAtomNameA
#[win32_derive::dllexport]
pub fn GlobalGetAtomNameA(ctx: &mut Context, nAtom: u16, lpBuffer: u32, nSize: i32) -> u32 {
    const ERROR_MORE_DATA: u32 = 234;
    let Some(room) = usize::try_from(nSize).ok().and_then(|n| n.checked_sub(1)) else {
        super::set_last_error(ERROR_MORE_DATA);
        return 0;
    };
    let name = match index_of(nAtom) {
        None => format!("#{nAtom}"),
        Some(i) => match atoms().names.get(i) {
            Some(n) if n.1 > 0 => n.0.clone(),
            _ => {
                super::set_last_error(6); // ERROR_INVALID_HANDLE
                return 0;
            }
        },
    };
    let name = name.as_bytes();
    let n = name.len().min(room);
    let mut out = name.get(..n).unwrap_or_default().to_vec();
    out.push(0);
    if !crate::guest::write_bytes(&mut ctx.memory, lpBuffer, &out) {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    if n < name.len() {
        super::set_last_error(ERROR_MORE_DATA);
        return 0;
    }
    n as u32
}

// ---- Private profiles: written to the .ini file (GetPrivateProfileString reads it back).

/// WritePrivateProfileStringA: sets `lpKeyName` in section `lpAppName` of the file to
/// `lpString` (its leading spaces dropped), deletes the key for a NULL string and the whole
/// section for a NULL key; a file or section that doesn't exist yet is made. All three NULL is
/// the documented flush: FALSE, as Wine returns. A NULL file name is win.ini. The file is
/// kept as bytes, one per character (the ANSI code page, as the A reader reads it).
/// (issue 1134: writes were dropped.)
// provenance: wine-informed dlls/kernel32/profile.c WritePrivateProfileStringW, PROFILE_SetString
// Wine: dlls/kernel32/profile.c WritePrivateProfileStringA
#[win32_derive::dllexport]
pub fn WritePrivateProfileStringA(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpString: u32,
    lpFileName: u32,
) -> bool {
    if lpAppName == 0 && lpKeyName == 0 && lpString == 0 {
        return false;
    }
    let text = |p: u32| ctx.memory.read_cstr(p).to_vec();
    let file = if lpFileName == 0 {
        "win.ini".to_string()
    } else {
        ctx.memory.read_str(lpFileName).to_string()
    };
    // Only a file Windows maps to the registry by default is written differently here (strict
    // mode must not stop every game that saves its own .ini: review of bbad2084).
    if super::ini_file_mapped(&file) {
        crate::faked::faked!(
            "kernel32",
            "WritePrivateProfileString*: no IniFileMapping registry redirection (Wine's get_mapped_section_key)"
        );
    }
    // A bare name is in the Windows directory (Wine: PROFILE_Open); "" opens nothing.
    let Some(guest) = super::profile_file(&file) else {
        super::set_last_error(5); // ERROR_ACCESS_DENIED
        return false;
    };
    // A directory only the overlay has isn't a profile, whatever the call would change
    // (deleting a key or section too): ERROR_ACCESS_DENIED (issue 1268).
    if super::file::overlay_only_dir(&guest) {
        super::set_last_error(5); // ERROR_ACCESS_DENIED
        return false;
    }
    let path = super::resolve_path(&guest);
    if guest != file {
        // Windows always has its Windows directory: made here the first time a program writes
        // a bare-named profile into it.
        if let Some(dir) = path.parent()
            && !host::fs::is_dir(dir)
        {
            log::info!(
                "WritePrivateProfileStringA({file}): making {}",
                super::WINDOWS_DIR
            );
            if let Err(e) = host::fs::create_dir(dir) {
                log::warn!("WritePrivateProfileStringA({file}): {}: {e}", dir.display());
            }
        }
    }
    let old = match host::fs::read(&path) {
        Ok(d) => d,
        Err(_) => {
            // The directory as the merged view has it: one only THESEUS_OVERLAY has counts
            // (the write below makes its real directories).
            let dir_ok = path
                .parent()
                .is_none_or(|d| d.as_os_str().is_empty() || host::fs::is_dir(d))
                || super::file::resolve_real(&guest)
                    .parent()
                    .is_some_and(super::file::is_merged_dir);
            if !dir_ok {
                super::set_last_error(3); // ERROR_PATH_NOT_FOUND
                return false;
            }
            Vec::new()
        }
    };
    // Wine: dlls/kernel32/profile.c WritePrivateProfileStringW 1693-1697: once the file opens
    // (PROFILE_Open's errors first), a NULL section (with a key or string) is
    // ERROR_FILE_NOT_FOUND, nothing written.
    if lpAppName == 0 {
        super::set_last_error(2); // ERROR_FILE_NOT_FOUND
        return false;
    }
    let mut app = text(lpAppName);
    let mut key = (lpKeyName != 0).then(|| text(lpKeyName));
    let mut value = (lpString != 0).then(|| text(lpString));
    // A UTF-8 file (its BOM, as Wine's PROFILE_Load detects it) stays one: the BOM kept and the
    // ANSI (Windows-1252) names and value written as UTF-8, as the reader decodes such a file
    // (Wine's PROFILE_Save writes the encoding it loaded).
    const BOM: &[u8] = b"\xef\xbb\xbf";
    let new = match old.strip_prefix(BOM) {
        Some(body) => {
            let utf8 = |b: &mut Vec<u8>| *b = super::ansi_text(b).into_bytes();
            utf8(&mut app);
            if let Some(k) = key.as_mut() {
                utf8(k);
            }
            if let Some(v) = value.as_mut() {
                utf8(v);
            }
            let mut new = BOM.to_vec();
            new.extend(profile_edit(body, &app, key.as_deref(), value.as_deref()));
            new
        }
        None => profile_edit(&old, &app, key.as_deref(), value.as_deref()),
    };
    if new == old {
        return true;
    }
    // Never into the shared THESEUS_OVERLAY: a profile it supplies is written to a real copy
    // (copy-up; the new contents replace it whole).
    let path = match super::resolve_for_write(&guest, false) {
        Ok(p) => p,
        Err(code) => {
            super::set_last_error(code); // a directory only the overlay has (issue 1268)
            return false;
        }
    };
    let written = host::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &new));
    match written {
        Ok(()) => {
            super::change::notify(&path, super::change::FILE_NOTIFY_CHANGE_LAST_WRITE);
            true
        }
        Err(e) => {
            log::warn!("WritePrivateProfileStringA({file}): {e}");
            super::set_last_error(5); // ERROR_ACCESS_DENIED
            false
        }
    }
}

/// `ini` with `key` of section `app` set to `value` (None: the key deleted; `key` None: the
/// section deleted). Names match case-insensitively; lines end in CRLF.
fn profile_edit(ini: &[u8], app: &[u8], key: Option<&[u8]>, value: Option<&[u8]>) -> Vec<u8> {
    fn trim(b: &[u8]) -> &[u8] {
        b.trim_ascii()
    }
    let section_of = |line: &[u8]| -> Option<Vec<u8>> {
        let l = trim(line);
        let inner = l.strip_prefix(b"[")?.strip_suffix(b"]")?;
        Some(trim(inner).to_vec())
    };
    let mut lines: Vec<Vec<u8>> = ini
        .split(|&b| b == b'\n')
        .map(|l| l.strip_suffix(b"\r").unwrap_or(l).to_vec())
        .collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    // The section's header line and the end of its lines.
    let start = lines
        .iter()
        .position(|l| section_of(l).is_some_and(|s| s.eq_ignore_ascii_case(trim(app))));
    let end = |start: usize, lines: &[Vec<u8>]| {
        lines
            .iter()
            .enumerate()
            .skip(start.saturating_add(1))
            .find(|(_, l)| section_of(l).is_some())
            .map_or(lines.len(), |(i, _)| i)
    };
    match (start, key) {
        (None, None) => {}
        (Some(s), None) => {
            let e = end(s, &lines);
            let mut i = 0usize;
            lines.retain(|_| {
                let keep = !(s..e).contains(&i);
                i = i.wrapping_add(1);
                keep
            });
        }
        (start, Some(key)) => {
            let found = start.and_then(|s| {
                let e = end(s, &lines);
                (s.saturating_add(1)..e).find(|&i| {
                    lines.get(i).is_some_and(|l| {
                        let name = l.split(|&b| b == b'=').next().unwrap_or(&[]);
                        l.contains(&b'=') && trim(name).eq_ignore_ascii_case(trim(key))
                    })
                })
            });
            match (value, found, start) {
                (None, Some(i), _) => {
                    lines.remove(i);
                }
                (None, None, _) => {}
                (Some(v), found, start) => {
                    let mut line = trim(key).to_vec();
                    line.push(b'=');
                    line.extend_from_slice(v.trim_ascii_start());
                    match (found, start) {
                        (Some(i), _) => {
                            if let Some(l) = lines.get_mut(i) {
                                *l = line;
                            }
                        }
                        (None, Some(s)) => {
                            // After the section's last non-blank line.
                            let e = end(s, &lines);
                            let at = (s.saturating_add(1)..e)
                                .rev()
                                .find(|&i| lines.get(i).is_some_and(|l| !trim(l).is_empty()))
                                .map_or(s.saturating_add(1), |i| i.saturating_add(1));
                            lines.insert(at, line);
                        }
                        (None, None) => {
                            // Straight after the last line, no blank line between (Wine's
                            // test_WritePrivateProfileString check_file_data).
                            let mut header = b"[".to_vec();
                            header.extend_from_slice(trim(app));
                            header.push(b']');
                            lines.push(header);
                            lines.push(line);
                        }
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    for l in lines {
        out.extend_from_slice(&l);
        out.extend_from_slice(b"\r\n");
    }
    out
}

// ---- The console window id Tech 4 opens for its log: output goes to the log.

#[win32_derive::dllexport]
pub fn GetConsoleCP(_ctx: &mut Context) -> u32 {
    437
}

// Wine: dlls/kernelbase/console.c WriteConsoleA (here the text goes to the log)
#[win32_derive::dllexport]
pub fn WriteConsoleA(
    ctx: &mut Context,
    _hConsoleOutput: u32,
    lpBuffer: u32,
    nNumberOfCharsToWrite: u32,
    lpNumberOfCharsWritten: u32,
    _lpReserved: u32,
) -> bool {
    let n = nNumberOfCharsToWrite.min(1 << 16) as usize;
    let Some(bytes) = crate::guest::bytes(&ctx.memory, lpBuffer, n) else {
        super::set_last_error(998); // ERROR_NOACCESS
        return false;
    };
    let text = String::from_utf8_lossy(bytes).into_owned();
    log::info!("console: {}", text.trim_end());
    if lpNumberOfCharsWritten != 0 {
        ctx.memory
            .write::<u32>(lpNumberOfCharsWritten, nNumberOfCharsToWrite);
    }
    true
}

// ---- Process quotas: accepted, without effect.

#[win32_derive::dllexport]
pub fn SetProcessWorkingSetSize(
    _ctx: &mut Context,
    _hProcess: u32,
    _dwMinimumWorkingSetSize: u32,
    _dwMaximumWorkingSetSize: u32,
) -> bool {
    // There is no working set to size; succeeding without the work is a difference, reported
    // (issue 1134).
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "SetProcessWorkingSetSize: accepted without effect (no working set here)"
    );
    true
}

// provenance: wine-informed dlls/ntdll/unix/process.c NtSetInformationProcess
#[win32_derive::dllexport]
pub fn SetProcessAffinityMask(
    _ctx: &mut Context,
    _hProcess: u32,
    dwProcessAffinityMask: u32,
) -> bool {
    // Wine: dlls/ntdll/unix/process.c NtSetInformationProcess(ProcessAffinityMask): 0, or a
    // processor outside the system's mask (here one processor, mask 1), is
    // ERROR_INVALID_PARAMETER; mask 1 is the only one to set, and is already set.
    if dwProcessAffinityMask == 0 || dwProcessAffinityMask & !1 != 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    true
}

// ---- Strings and locales.

#[win32_derive::dllexport]
pub fn GetStringTypeExA(
    ctx: &mut Context,
    Locale: u32,
    dwInfoType: u32,
    lpSrcStr: Ptr<u8>,
    cchSrc: i32,
    lpCharType: Ptr<u16>,
) -> bool {
    super::GetStringTypeA(ctx, Locale, dwInfoType, lpSrcStr, cchSrc, lpCharType)
}

/// ConvertDefaultLocale. Wine: dlls/kernelbase/locale.c ConvertDefaultLocale
/// (NlsValidateLocale): LOCALE_NEUTRAL, LOCALE_USER_DEFAULT, LOCALE_SYSTEM_DEFAULT,
/// LOCALE_CUSTOM_DEFAULT and LOCALE_CUSTOM_UNSPECIFIED are the user's (system's) default
/// locale, US English here, and a neutral language is its default sublanguage (locale.c 4342;
/// recorded under Wine 12: 0x07 is de-DE's data). Only the carried locales' languages (German,
/// English) are mapped (locale.rs); other locales are returned as they are.
// provenance: wine-informed dlls/kernelbase/locale.c ConvertDefaultLocale
#[win32_derive::dllexport]
pub fn ConvertDefaultLocale(_ctx: &mut Context, Locale: u32) -> u32 {
    match Locale {
        0 | 0x400 | 0x800 | 0xc00 | 0x1000 => super::locale::LCID_DEFAULT,
        l if l & 0xfc00 == 0 && l != 0x7f => {
            match super::locale::carried()
                .iter()
                .find(|c| c.lcid & 0x3ff == l)
            {
                Some(c) => c.lcid,
                None => {
                    crate::faked::faked!(
                        "kernel32",
                        "ConvertDefaultLocale: a neutral language other than English and German isn't mapped to its default sublanguage"
                    );
                    l
                }
            }
        }
        l => l,
    }
}

/// EnumResourceLanguagesA: calls `lpEnumFunc(module, lpType, lpName, language, lParam)` for
/// each language of the resource, in directory order, until one returns FALSE; the result is
/// the last call's. No such type is ERROR_RESOURCE_TYPE_NOT_FOUND, no such name
/// ERROR_RESOURCE_NAME_NOT_FOUND (FALSE, no call). A NULL module is the exe; "#123" names id 123.
// Wine: dlls/kernelbase/loader.c EnumResourceLanguagesExA/ExW (get_res_nameW, the ret of the
// last callback, SetLastError of LdrFindResourceDirectory_U's status)
#[win32_derive::dllexport]
pub fn EnumResourceLanguagesA(
    ctx: &mut Context,
    hModule: u32,
    lpType: u32,
    lpName: u32,
    lpEnumFunc: u32,
    lParam: u32,
) -> u32 {
    let module = if hModule == 0 {
        super::lock().image_base
    } else {
        hModule
    };
    let type_units = res_name_units(ctx, lpType);
    let name_units = res_name_units(ctx, lpName);
    let langs = {
        let state = super::lock();
        state.resource_languages_in(
            ctx,
            module,
            res_name(lpType, &type_units),
            res_name(lpName, &name_units),
        )
    };
    let langs = match langs {
        Ok(l) => l,
        Err(code) => {
            super::set_last_error(code);
            return 0;
        }
    };
    let mut ret = 0;
    for lang in langs {
        let f = ctx.indirect32(lpEnumFunc);
        ret = ctx.call_guest(f, &[module, lpType, lpName, lang, lParam]);
        if ret == 0 {
            break;
        }
    }
    ret
}

/// A resource type or name argument's text (UTF-16, from the ANSI code page), empty for an id
/// (MAKEINTRESOURCE).
fn res_name_units(ctx: &Context, arg: u32) -> Vec<u16> {
    let mut units = Vec::new();
    if arg >> 16 == 0 {
        return units;
    }
    let mut at = arg;
    while let Some(&b) = crate::guest::bytes(&ctx.memory, at, 1).and_then(|s| s.first()) {
        if b == 0 {
            break;
        }
        units.push(super::nls::cp1252_to_unicode(b));
        at = at.wrapping_add(1);
    }
    units
}

/// A resource type or name argument: an id, "#<number>" as that id, else the name.
// Wine: dlls/kernelbase/loader.c get_res_nameW: "#" then RtlUnicodeStringToInteger base 10
// (leading characters up to ' ' skipped, one sign, digits up to the first non-digit: "#abc" is
// id 0); a failure or a value above 0xFFFF is STATUS_INVALID_PARAMETER, ERROR_INVALID_PARAMETER.
fn res_name(arg: u32, units: &[u16]) -> Result<exe::ResourceName<'_>, u32> {
    if arg >> 16 == 0 {
        return Ok(exe::ResourceName::Id(arg));
    }
    let Some(rest) = units.strip_prefix(&[u16::from(b'#')]) else {
        return Ok(exe::ResourceName::Name(widestring::U16Str::from_slice(
            units,
        )));
    };
    let mut s = rest;
    while let Some((&c, tail)) = s.split_first()
        && c <= u16::from(b' ')
    {
        s = tail;
    }
    let mut minus = false;
    if let Some((&c, tail)) = s.split_first()
        && (c == u16::from(b'+') || c == u16::from(b'-'))
    {
        minus = c == u16::from(b'-');
        s = tail;
    }
    let mut value: u32 = 0;
    for &c in s {
        let Some(d) = char::from_u32(u32::from(c)).and_then(|c| c.to_digit(10)) else {
            break;
        };
        value = value.wrapping_mul(10).wrapping_add(d);
    }
    if minus {
        value = value.wrapping_neg();
    }
    if value >> 16 != 0 {
        return Err(87); // ERROR_INVALID_PARAMETER
    }
    Ok(exe::ResourceName::Id(value))
}

#[cfg(test)]
mod edge_tests {
    use super::*;
    use crate::test_util::{context, in_own_process};

    /// Atoms at their edges, as Wine's: a MAKEINTATOM pointer of 0xC000 or more, an empty name
    /// or a name too long are refused; atom numbers not in the table, a buffer of size 0 or
    /// outside guest memory, a name that doesn't fit, a full table: errors (0), never a panic.
    /// Names match case-insensitively and keep their first case.
    #[test]
    fn atoms_out_of_range() {
        in_own_process(concat!(module_path!(), "::atoms_out_of_range"), || {
            let mut ctx = context();
            // Strings need a non-zero high word (a lower pointer is an integral atom).
            ctx.memory = runtime::Memory::leak_new(0x2_0000);
            ctx.memory.null_page = false;
            let end = ctx.memory.bytes.len() as u32;
            let s = 0x1_0000;
            let put = |ctx: &mut Context, name: &[u8]| {
                assert!(crate::guest::write_bytes(&mut ctx.memory, s, name));
            };
            put(&mut ctx, b"Abc\0");
            let a = GlobalAddAtomA(&mut ctx, s);
            assert_eq!(a, 0xc000);
            put(&mut ctx, b"aBC\0");
            assert_eq!(GlobalFindAtomA(&mut ctx, s), a);
            assert_eq!(GlobalAddAtomA(&mut ctx, 0xc123), 0);
            assert_eq!(GlobalAddAtomA(&mut ctx, 0x1234), 0x1234);
            put(&mut ctx, b"\0");
            assert_eq!(GlobalAddAtomA(&mut ctx, s), 0);
            let long = [b'x'; 300];
            put(&mut ctx, &long);
            ctx.memory.write::<u8>(s + 300, 0);
            assert_eq!(GlobalAddAtomA(&mut ctx, s), 0);
            for atom in [0xffff, 0xc001] {
                assert_eq!(GlobalDeleteAtom(&mut ctx, atom), atom);
            }
            assert_eq!(GlobalDeleteAtom(&mut ctx, 0xbfff), 0);
            // provenance: clean (Wine 12.0-rc1 run, deusex-web tools/wine_oracle/kernel32_oracle.c)
            // A string atom added twice takes two deletes, each answering 0 (Wine 12.0-rc1:
            // deusex-web tools/wine_oracle/kernel32_oracle.c). Found by: mutation.
            put(&mut ctx, b"Twice\0");
            let t = GlobalAddAtomA(&mut ctx, s);
            assert_eq!(GlobalAddAtomA(&mut ctx, s), t);
            assert_eq!(GlobalDeleteAtom(&mut ctx, t), 0);
            assert_eq!(GlobalFindAtomA(&mut ctx, s), t);
            assert_eq!(GlobalDeleteAtom(&mut ctx, t), 0);
            assert_eq!(GlobalFindAtomA(&mut ctx, s), 0);
            assert_eq!(GlobalDeleteAtom(&mut ctx, t), t);
            assert_eq!(GlobalDeleteAtom(&mut ctx, 0x1234), 0);
            for (buf, size) in [(0x3000, 0), (0x3000, -5), (end - 2, 16), (u32::MAX, 16)] {
                assert_eq!(
                    GlobalGetAtomNameA(&mut ctx, a, buf, size),
                    0,
                    "{buf:#x} {size}"
                );
            }
            assert_eq!(GlobalGetAtomNameA(&mut ctx, a, 0x3000, 3), 0, "cut short");
            assert_eq!(ctx.memory.read::<[u8; 3]>(0x3000), *b"Ab\0");
            assert_eq!(GlobalGetAtomNameA(&mut ctx, a, 0x3000, 4), 3);
            assert_eq!(ctx.memory.read::<[u8; 4]>(0x3000), *b"Abc\0");
            assert_eq!(GlobalGetAtomNameA(&mut ctx, 0xffff, 0x3000, 16), 0);
            // Wine's is_integral_atom (dlls/ntdll/unix/sync.c): "#<digits>" is integral, its
            // number taken mod 0x10000; 0 and 0xC000 up are ERROR_INVALID_PARAMETER; "#",
            // "#+5" and "#12a" are string names. An empty name is ERROR_INVALID_PARAMETER for
            // GlobalFindAtomA too (atom.c: no characters converted).
            for (name, want, err) in [
                (&b"#1234\0"[..], 1234u16, None),
                (b"#70000\0", 4464, None),
                (b"#0\0", 0, Some(87)),
                (b"#49152\0", 0, Some(87)),
            ] {
                put(&mut ctx, name);
                super::super::set_last_error(0xdeadbeef);
                assert_eq!(GlobalAddAtomA(&mut ctx, s), want, "{name:?}");
                assert_eq!(GlobalFindAtomA(&mut ctx, s), want, "{name:?}");
                assert_eq!(
                    super::super::last_error(),
                    err.unwrap_or(0xdeadbeef),
                    "{name:?}"
                );
            }
            for name in [&b"#\0"[..], b"#+5\0", b"#12a\0"] {
                put(&mut ctx, name);
                let atom = GlobalAddAtomA(&mut ctx, s);
                assert!(atom >= 0xc000, "{name:?} is a string atom");
                assert_eq!(GlobalDeleteAtom(&mut ctx, atom), 0);
            }
            put(&mut ctx, b"\0");
            super::super::set_last_error(0xdeadbeef);
            assert_eq!(GlobalFindAtomA(&mut ctx, s), 0);
            assert_eq!(super::super::last_error(), 87);

            // A full table: 0x4000 string atoms, then none.
            for i in 1..0x4000 {
                put(&mut ctx, format!("n{i}\0").as_bytes());
                assert_ne!(GlobalAddAtomA(&mut ctx, s), 0, "{i}");
            }
            put(&mut ctx, b"full\0");
            assert_eq!(GlobalAddAtomA(&mut ctx, s), 0);
        });
    }

    /// WriteConsoleA of a buffer past the guest memory fails instead of panicking; lstrcmpW
    /// of a string running to 4 GB stops there.
    #[test]
    fn console_and_strings_out_of_range() {
        let mut ctx = context();
        let end = ctx.memory.bytes.len() as u32;
        assert!(!WriteConsoleA(&mut ctx, 0, end - 4, 100, 0, 0));
        assert!(WriteConsoleA(&mut ctx, 0, 0x2000, 4, 0, 0));
        ctx.memory.write::<u16>(0x2000, 0);
        let _ = crate::kernel32::lstrcmpW(&mut ctx, Ptr::new(0x2000), Ptr::new(0x2000));
    }
}
