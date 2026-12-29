//! The C runtime's environment (issue 0773): _environ and _wenviron, the arrays of "NAME=value"
//! strings getenv and _wgetenv search and _putenv/_wputenv change; __initenv and __winitenv,
//! the arrays as they were first made; their __p__ accessors, _get_environ/_get_wenviron, and the
//! _s functions.
//!
//! The arrays and their strings live in guest memory and are the only copy: a program may walk
//! or change them (C's `environ`). As in Wine's msvcrt:
//! - _environ starts as __initenv, the process environment's array, and the first change
//!   copies it, so __initenv keeps the start;
//! - a change replaces a variable's string in place, appends a new one at the end, and a
//!   removal moves the later entries down; the other entries' strings stay where they are;
//! - _wenviron is NULL until a wide function (_wputenv, _wgetenv, __wgetmainargs) needs it; it
//!   is then made from the environment at that moment, and narrow changes reach it too.
//!
//! Here kernel32's environment block lists the variables the program set, but not the
//! THESEUS_ENV_<name> configuration ones the host passes (kernel32 finds those only by name):
//! so getenv also asks kernel32 by name for a variable _environ lacks (unlike Wine's, which
//! means a SetEnvironmentVariable after start is seen too).
//!
//! Microsoft's msvcrt.dll 6.00 and msvcr71 7.10 (tools/wineprobe/msvcrt_environ.native.txt,
//! .msvcr71.native.txt) agree with Wine but for:
//! - getenv(NULL) and _wgetenv(NULL) leave errno alone (followed here for both);
//! - _putenv(NULL) faults (Wine's -1 is kept, with a faked entry);
//! - __initenv and __winitenv are set by the program's startup code, not by the DLL (Wine's
//!   DLL sets them; kept: a program's startup overwrites them).

use runtime::Context;

use super::{
    EINVAL, ERANGE, block, galloc, ms::ms_crt, ptr_size, read_ptr, set_errno, state, write_ptr,
};
use crate::kernel32;

/// The variables, each a pointer to an array: (_environ, __initenv, _wenviron, __winitenv).
pub(super) fn environ_var(ctx: &mut Context) -> u32 {
    let ps = ptr_size(ctx);
    let var = block(ctx, "_environ", ps, |_, _| {});
    narrow_init(ctx, false);
    var
}

pub(super) fn initenv_var(ctx: &mut Context) -> u32 {
    let ps = ptr_size(ctx);
    let var = block(ctx, "__initenv", ps, |_, _| {});
    narrow_init(ctx, false);
    var
}

pub(super) fn wenviron_var(ctx: &mut Context) -> u32 {
    let ps = ptr_size(ctx);
    block(ctx, "_wenviron", ps, |_, _| {})
}

pub(super) fn winitenv_var(ctx: &mut Context) -> u32 {
    let ps = ptr_size(ctx);
    block(ctx, "__winitenv", ps, |_, _| {})
}

/// A guest string: narrow bytes or UTF-16 units.
#[derive(Clone, Copy, PartialEq)]
enum Width {
    Narrow,
    Wide,
}

impl Width {
    fn unit(self) -> u32 {
        match self {
            Width::Narrow => 1,
            Width::Wide => 2,
        }
    }
}

fn read_units(ctx: &Context, at: u32, w: Width) -> Vec<u16> {
    match w {
        Width::Narrow => ctx
            .memory
            .read_cstr(at)
            .iter()
            .map(|&b| u16::from(b))
            .collect(),
        Width::Wide => ctx.memory.read_wstr(at).into_vec(),
    }
}

/// A NUL-terminated guest copy of `units`.
fn alloc_units(ctx: &mut Context, units: &[u16], w: Width) -> u32 {
    let len = u32::try_from(units.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    let at = galloc(ctx, len.saturating_mul(w.unit()));
    for (i, &u) in units.iter().enumerate() {
        let a = at.wrapping_add((i as u32).wrapping_mul(w.unit()));
        match w {
            Width::Narrow => ctx.memory.write::<u8>(a, u.to_le_bytes()[0]),
            Width::Wide => ctx.memory.write::<u16>(a, u),
        }
    }
    at
}

fn free(ctx: &mut Context, at: u32) {
    kernel32::lock().process_heap.free(&mut ctx.memory, at);
}

/// The entries of a guest array (up to its NULL).
fn entries(ctx: &Context, arr: u32) -> Vec<u32> {
    let mut out = Vec::new();
    if arr == 0 {
        return out;
    }
    let ps: u32 = if ctx.cpu.long_mode() { 8 } else { 4 };
    loop {
        let e = read_ptr(ctx, arr.wrapping_add(ps.wrapping_mul(out.len() as u32)));
        if e == 0 {
            return out;
        }
        out.push(e);
    }
}

/// A new guest array of `list`, NULL-terminated.
fn alloc_array(ctx: &mut Context, list: &[u32]) -> u32 {
    let ps = ptr_size(ctx);
    let n = u32::try_from(list.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    let arr = galloc(ctx, n.saturating_mul(ps));
    for (i, &e) in list.iter().enumerate() {
        write_ptr(ctx, arr.wrapping_add(ps.wrapping_mul(i as u32)), e);
    }
    arr
}

fn fold(u: u16) -> u16 {
    if (u16::from(b'A')..=u16::from(b'Z')).contains(&u) {
        u | 0x20
    } else {
        u
    }
}

/// The index of `name`'s entry ("NAME=..." with the name in any case), or None.
fn find(ctx: &Context, list: &[u32], name: &[u16], w: Width) -> Option<usize> {
    list.iter().position(|&e| {
        let s = read_units(ctx, e, w);
        s.len() > name.len()
            && s.get(name.len()) == Some(&u16::from(b'='))
            && s.iter().zip(name).all(|(&a, &b)| fold(a) == fold(b))
    })
}

/// _environ and __initenv the first time, from the process environment's block; with
/// `modify`, _environ's own copy if it is still __initenv.
// provenance: wine-informed dlls/msvcrt/environ.c env_init
// Wine: dlls/msvcrt/environ.c env_init (GetEnvironmentStringsA, skipping "=..." entries; the
// copy for a change: _environ's strings duplicated).
fn narrow_init(ctx: &mut Context, modify: bool) {
    let ps = ptr_size(ctx);
    let env_var = block(ctx, "_environ", ps, |_, _| {});
    let init_var = block(ctx, "__initenv", ps, |_, _| {});
    if read_ptr(ctx, init_var) == 0 {
        let blockp = kernel32::GetEnvironmentStrings(ctx);
        let mut list = Vec::new();
        let mut p = blockp;
        while p != 0 {
            let s = ctx.memory.read_cstr(p).to_vec();
            if s.is_empty() {
                break;
            }
            if s.first() != Some(&b'=') {
                list.push(super::gstr(ctx, &s));
            }
            p = p.wrapping_add(s.len() as u32).wrapping_add(1);
        }
        if blockp != 0 {
            free(ctx, blockp);
        }
        let arr = alloc_array(ctx, &list);
        write_ptr(ctx, init_var, arr);
        write_ptr(ctx, env_var, arr);
    }
    if modify && read_ptr(ctx, env_var) == read_ptr(ctx, init_var) {
        let old = entries(ctx, read_ptr(ctx, env_var));
        let copies: Vec<u32> = old
            .iter()
            .map(|&e| {
                let s = read_units(ctx, e, Width::Narrow);
                alloc_units(ctx, &s, Width::Narrow)
            })
            .collect();
        let arr = alloc_array(ctx, &copies);
        write_ptr(ctx, env_var, arr);
    }
}

/// _wenviron and __winitenv the first time, from the process environment's wide block; with
/// `modify`, _wenviron's own copy if it is still __winitenv.
// provenance: wine-informed dlls/msvcrt/environ.c env_init
// Wine: dlls/msvcrt/environ.c env_init(TRUE, ...) (GetEnvironmentStringsW, skipping "=..."
// entries: the environment as it is now, _putenv's changes included).
fn wide_init(ctx: &mut Context, modify: bool) {
    let env_var = wenviron_var(ctx);
    let init_var = winitenv_var(ctx);
    if read_ptr(ctx, init_var) == 0 {
        let blockp = kernel32::GetEnvironmentStringsW(ctx);
        let mut list = Vec::new();
        let mut p = blockp;
        while p != 0 {
            let s = ctx.memory.read_wstr(p).into_vec();
            if s.is_empty() {
                break;
            }
            if s.first() != Some(&u16::from(b'=')) {
                list.push(alloc_units(ctx, &s, Width::Wide));
            }
            p = p.wrapping_add((s.len() as u32).wrapping_add(1).wrapping_mul(2));
        }
        if blockp != 0 {
            free(ctx, blockp);
        }
        let arr = alloc_array(ctx, &list);
        write_ptr(ctx, init_var, arr);
        write_ptr(ctx, env_var, arr);
    }
    if modify && read_ptr(ctx, env_var) == read_ptr(ctx, init_var) {
        let old = entries(ctx, read_ptr(ctx, env_var));
        let copies: Vec<u32> = old
            .iter()
            .map(|&e| {
                let s = read_units(ctx, e, Width::Wide);
                alloc_units(ctx, &s, Width::Wide)
            })
            .collect();
        let arr = alloc_array(ctx, &copies);
        write_ptr(ctx, env_var, arr);
    }
}

/// Put "NAME=value" (`entry`, of width `w`) in the array `var` points to: replace NAME's entry,
/// append it, or (an empty value) remove it.
fn update(ctx: &mut Context, var: u32, entry: &[u16], eq: usize, w: Width) {
    let arr = read_ptr(ctx, var);
    let mut list = entries(ctx, arr);
    let name = entry.get(..eq).unwrap_or(entry);
    let idx = find(ctx, &list, name, w);
    let remove = eq.saturating_add(1) >= entry.len();
    match (idx, remove) {
        (Some(i), true) => {
            let old = list.remove(i);
            free(ctx, old);
        }
        (Some(i), false) => {
            let s = alloc_units(ctx, entry, w);
            if let Some(slot) = list.get_mut(i) {
                let old = std::mem::replace(slot, s);
                free(ctx, old);
            }
        }
        (None, true) => return,
        (None, false) => {
            let s = alloc_units(ctx, entry, w);
            list.push(s);
        }
    }
    let new = alloc_array(ctx, &list);
    write_ptr(ctx, var, new);
    free(ctx, arr);
}

/// Set (or remove) a variable everywhere: kernel32's environment, _environ, and _wenviron once
/// it exists. `narrow` and `wide` are the same "NAME=value", `eq` the index of its '='.
// provenance: wine-informed dlls/msvcrt/environ.c env_set
// Wine: dlls/msvcrt/environ.c env_set (SetEnvironmentVariableW first; then env_init(FALSE, TRUE)
// and the narrow array; then, if _wenviron exists, env_init(TRUE, TRUE) and the wide one).
fn env_set(ctx: &mut Context, narrow: &[u16], wide: &[u16], eq: usize) -> i32 {
    let name = String::from_utf16_lossy(wide.get(..eq).unwrap_or(wide));
    if name.is_empty() {
        // SetEnvironmentVariableW refuses an empty name (ERROR_INVALID_PARAMETER).
        return -1;
    }
    let value = wide
        .get(eq.saturating_add(1)..)
        .filter(|v| !v.is_empty())
        .map(String::from_utf16_lossy);
    kernel32::env_set(&name, value);
    narrow_init(ctx, true);
    let neq = narrow
        .iter()
        .position(|&c| c == u16::from(b'='))
        .unwrap_or(narrow.len());
    let var = environ_var(ctx);
    update(ctx, var, narrow, neq, Width::Narrow);
    let wvar = wenviron_var(ctx);
    if read_ptr(ctx, wvar) != 0 {
        wide_init(ctx, true);
        update(ctx, wvar, wide, eq, Width::Wide);
    }
    0
}

/// Narrow text widened through the ANSI code page (MultiByteToWideChar(CP_ACP)).
fn widen(s: &[u8]) -> Vec<u16> {
    s.iter().map(|&b| kernel32::cp1252_to_unicode(b)).collect()
}

/// Wide text narrowed through the ANSI code page, '?' for what it lacks
/// (WideCharToMultiByte(CP_ACP)).
fn narrow_of(s: &[u16]) -> Vec<u16> {
    s.iter()
        .map(|&u| u16::from(kernel32::unicode_to_cp1252(u).unwrap_or(b'?')))
        .collect()
}

/// getenv's search: NAME's value in _environ, else kernel32's variable of that name, or 0.
fn lookup(ctx: &mut Context, name: &[u8]) -> u32 {
    let var = environ_var(ctx);
    let list = entries(ctx, read_ptr(ctx, var));
    let wname: Vec<u16> = name.iter().map(|&b| u16::from(b)).collect();
    match find(ctx, &list, &wname, Width::Narrow).and_then(|i| list.get(i).copied()) {
        Some(e) => e.wrapping_add(name.len() as u32).wrapping_add(1),
        None => kernel32_getenv(ctx, name),
    }
}

/// getenv without the NULL check, for the runtime's own lookups (TZ).
pub(super) fn getenv_quiet(ctx: &mut Context, name: u32) -> u32 {
    if name == 0 {
        return 0;
    }
    let name = ctx.memory.read_cstr(name).to_vec();
    lookup(ctx, &name)
}

/// getenv of a name given from Rust (path.rs's TMP): the value's address, or 0.
pub(super) fn getenv_bytes(ctx: &mut Context, name: &[u8]) -> u32 {
    lookup(ctx, name)
}

/// getenv: a pointer to NAME's value inside its _environ entry, or NULL.
// provenance: wine-informed dlls/msvcrt/environ.c getenv
// Wine: dlls/msvcrt/environ.c getenv (NULL: EINVAL through MSVCRT_CHECK_PMT; the value inside
// _environ's entry). Microsoft's msvcrt.dll and msvcr71 leave errno alone for NULL.
#[win32_derive::dllexport(cdecl)]
pub fn getenv(ctx: &mut Context, name: u32) -> u32 {
    if name == 0 {
        if !ms_crt() {
            set_errno(ctx, EINVAL);
        }
        return 0;
    }
    getenv_quiet(ctx, name)
}

/// A variable of kernel32's environment that _environ lacks (THESEUS_ENV_<name>, or one the
/// program set with SetEnvironmentVariable): the C runtime starts from the process
/// environment, which kernel32 can't list, so getenv looks there by name. Its guest copy is
/// kept while the value stays the same.
fn kernel32_getenv(ctx: &mut Context, name: &[u8]) -> u32 {
    let Some(value) = crate::kernel32::env_get(&String::from_utf8_lossy(name)) else {
        return 0;
    };
    let key = name.to_ascii_uppercase();
    // Wine: dlls/msvcrt/data.c builds _environ from the wide process environment with
    // WideCharToMultiByte(CP_ACP): characters the code page (1252) lacks become '?'.
    let value: Vec<u8> = value
        .encode_utf16()
        .map(|u| kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect();
    if let Some((v, addr)) = state().kernel32_env.get(&key) {
        if *v == value {
            return *addr;
        }
    }
    let addr = super::gstr(ctx, &value);
    state().kernel32_env.insert(key, (value, addr));
    addr
}

/// _wgetenv: a pointer to NAME's value inside its _wenviron entry (made now if need be), or
/// NULL.
// provenance: wine-informed dlls/msvcrt/environ.c _wgetenv wgetenv_helper
// Wine: dlls/msvcrt/environ.c _wgetenv (NULL: EINVAL; env_init(TRUE, FALSE), then the value in
// _wenviron). Microsoft's msvcrt.dll and msvcr71 leave errno alone for NULL.
#[win32_derive::dllexport(cdecl)]
pub fn _wgetenv(ctx: &mut Context, name: u32) -> u32 {
    if name == 0 {
        if !ms_crt() {
            set_errno(ctx, EINVAL);
        }
        return 0;
    }
    let wname = ctx.memory.read_wstr(name).into_vec();
    wlookup(ctx, &wname)
}

fn wlookup(ctx: &mut Context, wname: &[u16]) -> u32 {
    wide_init(ctx, false);
    let var = wenviron_var(ctx);
    let list = entries(ctx, read_ptr(ctx, var));
    if let Some(e) = find(ctx, &list, wname, Width::Wide).and_then(|i| list.get(i).copied()) {
        return e.wrapping_add((wname.len() as u32).wrapping_add(1).wrapping_mul(2));
    }
    // kernel32's variable of that name (see kernel32_getenv), as UTF-16.
    let nname: Vec<u8> = narrow_of(wname)
        .iter()
        .map(|&u| u.to_le_bytes()[0])
        .collect();
    let Some(value) = kernel32::env_get(&String::from_utf8_lossy(&nname)) else {
        return 0;
    };
    let text: Vec<u16> = value.encode_utf16().collect();
    let key = nname.to_ascii_uppercase();
    if let Some((v, addr)) = state().wide_env.get(&key) {
        if *v == text {
            return *addr;
        }
    }
    let addr = alloc_units(ctx, &text, Width::Wide);
    state().wide_env.insert(key, (text, addr));
    addr
}

/// _putenv: "NAME=value" sets a variable, "NAME=" removes it, in the C runtime's environment
/// and the process's (kernel32's). -1 without a '=' or a name.
// provenance: wine-informed dlls/msvcrt/environ.c _putenv putenv_helper
// Wine: dlls/msvcrt/environ.c _putenv (NULL or no '=': -1; the wide copy by
// MultiByteToWideChar(CP_ACP); env_set). Microsoft's msvcrt.dll and msvcr71 fault on NULL.
#[win32_derive::dllexport(cdecl)]
pub fn _putenv(ctx: &mut Context, string: u32) -> i32 {
    if string == 0 {
        if ms_crt() {
            crate::faked::faked!(
                kind: "differs",
                "msvcrt",
                "_putenv(NULL): -1 as Wine's (Microsoft's msvcrt.dll and msvcr71 fault)"
            );
        }
        return -1;
    }
    let s = ctx.memory.read_cstr(string).to_vec();
    let Some(eq) = s.iter().position(|&c| c == b'=') else {
        return -1;
    };
    let narrow: Vec<u16> = s.iter().map(|&b| u16::from(b)).collect();
    env_set(ctx, &narrow, &widen(&s), eq)
}

/// _wputenv: _putenv of wide text; it makes _wenviron first.
// provenance: wine-informed dlls/msvcrt/environ.c _wputenv wputenv_helper
// Wine: dlls/msvcrt/environ.c _wputenv (NULL or no '=': -1; env_init(TRUE, TRUE) first; the
// narrow copy by WideCharToMultiByte(CP_ACP); env_set).
#[win32_derive::dllexport(cdecl)]
pub fn _wputenv(ctx: &mut Context, string: u32) -> i32 {
    if string == 0 {
        return -1;
    }
    let s = ctx.memory.read_wstr(string).into_vec();
    let Some(eq) = s.iter().position(|&c| c == u16::from(b'=')) else {
        return -1;
    };
    wide_init(ctx, true);
    env_set(ctx, &narrow_of(&s), &s, eq)
}

/// _putenv_s / _wputenv_s: NAME and value apart (an empty value removes NAME). EINVAL for a NULL
/// argument or a name the environment refuses; 0 otherwise.
// provenance: wine-informed dlls/msvcrt/environ.c _putenv_s _wputenv_s
// Wine: dlls/msvcrt/environ.c _putenv_s (MSVCRT_CHECK_PMT on both: EINVAL; "name=value" through
// putenv_helper; a failure is msvcrt_set_errno(GetLastError()): EINVAL for an empty name). A '='
// in the name or the value is kept (tools/wineprobe/msvcrt_environ).
#[win32_derive::dllexport(cdecl)]
pub fn _putenv_s(ctx: &mut Context, name: u32, value: u32) -> i32 {
    if name == 0 || value == 0 {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    let mut s = ctx.memory.read_cstr(name).to_vec();
    let eq = s.len();
    s.push(b'=');
    s.extend_from_slice(ctx.memory.read_cstr(value));
    let narrow: Vec<u16> = s.iter().map(|&b| u16::from(b)).collect();
    if env_set(ctx, &narrow, &widen(&s), eq) != 0 {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    0
}

// Wine: dlls/msvcrt/environ.c _wputenv_s
#[win32_derive::dllexport(cdecl)]
pub fn _wputenv_s(ctx: &mut Context, name: u32, value: u32) -> i32 {
    if name == 0 || value == 0 {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    let mut s = ctx.memory.read_wstr(name).into_vec();
    let eq = s.len();
    s.push(u16::from(b'='));
    s.extend(ctx.memory.read_wstr(value).into_vec());
    wide_init(ctx, true);
    if env_set(ctx, &narrow_of(&s), &s, eq) != 0 {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    0
}

/// getenv_s / _wgetenv_s: NAME's value copied into `buf` (`len` units), its length with the
/// terminator in *ret_len (0 when NAME isn't set).
// provenance: wine-informed dlls/msvcrt/environ.c getenv_s _wgetenv_s
// Wine: dlls/msvcrt/environ.c getenv_s (NULL ret_len, or a buffer and length that don't agree:
// EINVAL with *ret_len 0; buf[0] = 0; a NULL name is "not set"; too small: ERANGE without
// errno and the buffer left empty).
#[win32_derive::dllexport(cdecl)]
pub fn getenv_s(ctx: &mut Context, ret_len: u32, buf: u32, #[size_t] len: u32, name: u32) -> i32 {
    getenv_s_any(ctx, ret_len, buf, len, name, Width::Narrow)
}

// Wine: dlls/msvcrt/environ.c _wgetenv_s
#[win32_derive::dllexport(cdecl)]
pub fn _wgetenv_s(ctx: &mut Context, ret_len: u32, buf: u32, #[size_t] len: u32, name: u32) -> i32 {
    getenv_s_any(ctx, ret_len, buf, len, name, Width::Wide)
}

fn getenv_s_any(ctx: &mut Context, ret_len: u32, buf: u32, len: u32, name: u32, w: Width) -> i32 {
    if ret_len == 0 {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    write_ptr(ctx, ret_len, 0);
    if (buf == 0) != (len == 0) {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    if buf != 0 {
        clear_first(ctx, buf, w);
    }
    if name == 0 {
        return 0;
    }
    let value = match w {
        Width::Narrow => {
            let n = ctx.memory.read_cstr(name).to_vec();
            lookup(ctx, &n)
        }
        Width::Wide => {
            let n = ctx.memory.read_wstr(name).into_vec();
            wlookup(ctx, &n)
        }
    };
    if value == 0 {
        return 0;
    }
    let units = read_units(ctx, value, w);
    let need = u32::try_from(units.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    write_ptr(ctx, ret_len, need);
    if len == 0 {
        return 0;
    }
    if len < need {
        return ERANGE;
    }
    for (i, &u) in units.iter().chain(std::iter::once(&0)).enumerate() {
        let a = buf.wrapping_add((i as u32).wrapping_mul(w.unit()));
        match w {
            Width::Narrow => ctx.memory.write::<u8>(a, u.to_le_bytes()[0]),
            Width::Wide => ctx.memory.write::<u16>(a, u),
        }
    }
    0
}

/// buf[0] = 0.
fn clear_first(ctx: &mut Context, buf: u32, w: Width) {
    match w {
        Width::Narrow => ctx.memory.write::<u8>(buf, 0),
        Width::Wide => ctx.memory.write::<u16>(buf, 0),
    }
}

/// __p__environ, __p__wenviron, __p___initenv, __p___winitenv: the variables' addresses.
// provenance: wine-informed dlls/msvcrt/data.c __p__environ __p__wenviron __p___initenv __p___winitenv
// Wine: dlls/msvcrt/data.c __p__environ (&_environ), __p__wenviron, __p___initenv,
// __p___winitenv (32-bit only).
#[win32_derive::dllexport(cdecl)]
pub fn __p__environ(ctx: &mut Context) -> u32 {
    environ_var(ctx)
}

// Wine: dlls/msvcrt/data.c __p__wenviron
#[win32_derive::dllexport(cdecl)]
pub fn __p__wenviron(ctx: &mut Context) -> u32 {
    wenviron_var(ctx)
}

// Wine: dlls/msvcrt/data.c __p___initenv
#[win32_derive::dllexport(cdecl)]
pub fn __p___initenv(ctx: &mut Context) -> u32 {
    initenv_var(ctx)
}

// Wine: dlls/msvcrt/data.c __p___winitenv
#[win32_derive::dllexport(cdecl)]
pub fn __p___winitenv(ctx: &mut Context) -> u32 {
    winitenv_var(ctx)
}

/// _get_environ / _get_wenviron: *ptr = _environ / _wenviron (msvcrt.dll only).
// provenance: wine-informed dlls/msvcrt/environ.c _get_environ _get_wenviron
// Wine: dlls/msvcrt/environ.c _get_environ, _get_wenviron (no check of ptr).
#[win32_derive::dllexport(cdecl)]
pub fn _get_environ(ctx: &mut Context, ptr: u32) {
    let var = environ_var(ctx);
    let v = read_ptr(ctx, var);
    write_ptr(ctx, ptr, v);
}

// Wine: dlls/msvcrt/environ.c _get_wenviron
#[win32_derive::dllexport(cdecl)]
pub fn _get_wenviron(ctx: &mut Context, ptr: u32) {
    let var = wenviron_var(ctx);
    let v = read_ptr(ctx, var);
    write_ptr(ctx, ptr, v);
}

/// The current _environ array (for __getmainargs).
pub(super) fn environ_now(ctx: &mut Context) -> u32 {
    let var = environ_var(ctx);
    read_ptr(ctx, var)
}

/// The current _wenviron array, made if need be (for __wgetmainargs).
pub(super) fn wenviron_now(ctx: &mut Context) -> u32 {
    wide_init(ctx, false);
    let var = wenviron_var(ctx);
    read_ptr(ctx, var)
}
