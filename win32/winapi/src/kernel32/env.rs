// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{Ptr, kernel32::lock};

/// The guest's environment block: `NAME=value` strings, each nul-terminated, then a nul (two
/// for an empty block, as Windows'), in `width`-byte units.
fn environment_block(wide: bool) -> Vec<u8> {
    let vars = SET_VARS.lock().unwrap_or_else(|e| e.into_inner());
    let mut text: Vec<u16> = Vec::new();
    for (name, value) in vars.iter().flat_map(|m| m.values()) {
        if let Some(value) = value {
            text.extend(format!("{name}={value}").encode_utf16());
            text.push(0);
        }
    }
    if text.is_empty() {
        text.push(0);
    }
    text.push(0);
    if wide {
        text.iter().flat_map(|u| u.to_le_bytes()).collect()
    } else {
        text.iter()
            .map(|&u| super::unicode_to_cp1252(u).unwrap_or(b'?'))
            .collect()
    }
}

/// A copy of the block on the process heap (NULL if the heap can't hold it).
fn environment_copy(ctx: &mut Context, wide: bool) -> u32 {
    let block = environment_block(wide);
    let addr = lock()
        .process_heap
        .alloc(&mut ctx.memory, block.len() as u32);
    if addr == 0 || !crate::guest::write_bytes(&mut ctx.memory, addr, &block) {
        return 0;
    }
    addr
}

/// GetEnvironmentStrings(A). Wine: dlls/kernelbase/process.c GetEnvironmentStringsA: a copy of
/// the environment, converted to the ANSI code page, on the process heap (each call a new
/// copy, freed by FreeEnvironmentStringsA). The block lists the variables the program set:
/// the THESEUS_ENV_ configuration ones the host passes (env_get) aren't enumerable here.
#[win32_derive::dllexport]
pub fn GetEnvironmentStrings(ctx: &mut Context) -> u32 {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "GetEnvironmentStrings(A/W): THESEUS_ENV_ variables and the SystemRoot/SystemDrive/windir defaults (GetEnvironmentVariable finds them) aren't listed"
    );
    environment_copy(ctx, false)
}

/// GetEnvironmentStringsA: the ANSI copy under its A name, which kernel32 exports beside
/// GetEnvironmentStrings (a program built without UNICODE imports the A name).
// provenance: wine-informed dlls/kernelbase/process.c GetEnvironmentStringsA
// Wine: dlls/kernel32/kernel32.spec (GetEnvironmentStrings and GetEnvironmentStringsA, both
// -import from kernelbase)
#[win32_derive::dllexport]
pub fn GetEnvironmentStringsA(ctx: &mut Context) -> u32 {
    GetEnvironmentStrings(ctx)
}

/// GetEnvironmentStringsW. Wine: dlls/kernelbase/process.c GetEnvironmentStringsW: a copy of
/// the environment on the process heap (the UCRT needs one: it has no ANSI fallback).
#[win32_derive::dllexport]
pub fn GetEnvironmentStringsW(ctx: &mut Context) -> u32 {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "GetEnvironmentStrings(A/W): THESEUS_ENV_ variables and the SystemRoot/SystemDrive/windir defaults (GetEnvironmentVariable finds them) aren't listed"
    );
    environment_copy(ctx, true)
}

/// The guest's environment variables: what the program set, else what's passed as
/// THESEUS_ENV_<name> (see host::env_var). The host's own variables (PATH, TEMP...) mean
/// nothing to Windows code. Names are case-insensitive: keyed by their uppercase form, each
/// keeps the name as the program spelled it, and a value of None is a variable it deleted.
type Vars = std::collections::BTreeMap<String, (String, Option<String>)>;
static SET_VARS: std::sync::Mutex<Option<Vars>> = std::sync::Mutex::new(None);

/// `s` in the ANSI code page (Windows-1252), '?' for what it lacks (Wine: WideCharToMultiByte
/// with CP_ACP, its default character).
pub(super) fn to_ansi(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .map(|u| super::nls::unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect()
}

/// The ANSI code page's `bytes` as text (Wine: MultiByteToWideChar with CP_ACP).
pub(super) fn from_ansi(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .iter()
        .map(|&b| super::nls::cp1252_to_unicode(b))
        .collect();
    String::from_utf16_lossy(&units)
}

pub fn env_get(name: &str) -> Option<String> {
    let key = name.to_ascii_uppercase();
    if let Some((_, v)) = SET_VARS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&key))
    {
        return v.clone();
    }
    host::env_var(&format!("THESEUS_ENV_{name}")).or_else(|| system_default(&key))
}

/// The variables every Windows process starts with, by uppercase name: SystemDrive and
/// SystemRoot (Wine: dlls/ntdll/unix/env.c add_dynamic_environment, "C:" and the Windows
/// directory) and windir (Wine: loader/wine.inf.in, Session Manager\Environment
/// "windir"="%SystemRoot%"). The Windows directory is this tree's (GetWindowsDirectory), so
/// %SystemRoot% expands to what it returns (kernel32/tests/environ.c:599). A program's own
/// SetEnvironmentVariable (even a delete) and THESEUS_ENV_ win over these.
fn system_default(key: &str) -> Option<String> {
    match key {
        "SYSTEMDRIVE" => Some("C:".to_string()),
        "SYSTEMROOT" | "WINDIR" => Some(super::wide::WINDOWS_DIR.to_string()),
        _ => None,
    }
}

/// What the program set (Some) or deleted (None), by the name as it spelled it: a child process
/// starts with these over the THESEUS_ENV_ variables (child.rs).
pub(crate) fn set_vars() -> Vec<(String, Option<String>)> {
    SET_VARS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default()
}

pub fn env_set(name: &str, value: Option<String>) {
    SET_VARS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default)
        .insert(name.to_ascii_uppercase(), (name.to_string(), value));
}

#[win32_derive::dllexport]
pub fn GetEnvironmentVariableA(
    ctx: &mut Context,
    lpName: Ptr<u8>,
    lpBuffer: Ptr<u8>,
    nSize: u32,
) -> u32 {
    // (A NULL name is no variable: ERROR_ENVVAR_NOT_FOUND, environ.c 180-190.)
    let name = super::wide::astr(ctx, lpName);
    let Some(value) = env_get(&name) else {
        crate::kernel32::set_last_error(203); // ERROR_ENVVAR_NOT_FOUND
        return 0;
    };
    // The ANSI code page's bytes (issue 1129: not UTF-8), sized by them.
    let ansi = to_ansi(&value);
    let b = ansi.as_slice();
    if b.len() as u32 >= nSize {
        return b.len() as u32 + 1; // the size needed, with the terminator
    }
    // Wine: dlls/kernelbase/process.c GetEnvironmentVariableA stores the string (a bad pointer faults: guest::bad_pointer).
    if !crate::guest::write_cstr(&mut ctx.memory, lpBuffer.addr, b) {
        crate::guest::bad_pointer("GetEnvironmentVariableA", lpBuffer.addr);
        return 0;
    }
    b.len() as u32
}

/// FreeEnvironmentStringsA/W. Wine: dlls/kernelbase/process.c FreeEnvironmentStringsW:
/// HeapFree(GetProcessHeap(), 0, ptr) (kernel32's A export is the same function).
#[win32_derive::dllexport]
pub fn FreeEnvironmentStringsA(ctx: &mut Context, penv: Ptr<u8>) -> bool {
    let heap = super::GetProcessHeap(ctx);
    super::HeapFree(ctx, heap, 0, Ptr::new(penv.addr))
}

// Wine: dlls/kernelbase/process.c FreeEnvironmentStringsW
#[win32_derive::dllexport]
pub fn FreeEnvironmentStringsW(ctx: &mut Context, penv: Ptr<u16>) -> bool {
    let heap = super::GetProcessHeap(ctx);
    super::HeapFree(ctx, heap, 0, Ptr::new(penv.addr))
}
