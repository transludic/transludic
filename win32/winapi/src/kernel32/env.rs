// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{Ptr, kernel32::lock, stub};

#[win32_derive::dllexport]
pub fn GetEnvironmentStrings(_ctx: &mut Context) -> u32 {
    /*
        // Yes, this function without "A" suffix exists:
        // https://devblogs.microsoft.com/oldnewthing/20130117-00/?p=5533
        let mut measure = EncoderAnsi::new(&mut []);
        let state = get_state(sys);
        encode_env(&mut measure, &state.env);
        let len = measure.status().unwrap_err();

        let addr = sys.memory().process_heap.alloc(sys.mem(), len as u32);

        let mut encoder = EncoderAnsi::from_mem(sys.mem(), addr, len as u32);
        encode_env(&mut encoder, &state.env);
        encoder.status().unwrap();
    */
    // An empty environment block: a list of nul-terminated strings,
    // terminated by an extra nul.
    let kernel32 = lock();
    let addr = kernel32.process_heap.alloc(&mut _ctx.memory, 2);
    _ctx.memory[addr..][..2].fill(0);
    addr
}

/// An empty block, as GetEnvironmentStrings's (the UCRT needs one: it has no ANSI fallback).
#[win32_derive::dllexport]
pub fn GetEnvironmentStringsW(ctx: &mut Context) -> u32 {
    let addr = lock().process_heap.alloc(&mut ctx.memory, 4);
    ctx.memory[addr..][..4].fill(0);
    addr
}

/// The guest's environment variables: what the program set, else what's passed as
/// THESEUS_ENV_<name> (see host::env_var). The host's own variables (PATH, TEMP...) mean
/// nothing to Windows code. Names are case-insensitive.
static SET_VARS: std::sync::Mutex<Option<std::collections::HashMap<String, Option<String>>>> =
    std::sync::Mutex::new(None);

pub fn env_get(name: &str) -> Option<String> {
    let key = name.to_ascii_uppercase();
    if let Some(v) = SET_VARS.lock().unwrap().as_ref().and_then(|m| m.get(&key)) {
        return v.clone();
    }
    host::env_var(&format!("THESEUS_ENV_{name}"))
}

pub fn env_set(name: &str, value: Option<String>) {
    SET_VARS
        .lock()
        .unwrap()
        .get_or_insert_with(Default::default)
        .insert(name.to_ascii_uppercase(), value);
}

#[win32_derive::dllexport]
pub fn GetEnvironmentVariableA(
    ctx: &mut Context,
    lpName: Ptr<u8>,
    lpBuffer: Ptr<u8>,
    nSize: u32,
) -> u32 {
    let name = ctx.memory.read_str(lpName.addr).to_string();
    let Some(value) = env_get(&name) else {
        crate::kernel32::set_last_error(203); // ERROR_ENVVAR_NOT_FOUND
        return 0;
    };
    let b = value.as_bytes();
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

#[win32_derive::dllexport(stub)]
pub fn FreeEnvironmentStringsA(_ctx: &mut Context, _penv: Ptr<u8>) -> bool {
    //sys.memory().process_heap.free(sys.mem(), penv);
    stub!(true) // success
}

#[win32_derive::dllexport(stub)]
pub fn FreeEnvironmentStringsW(_ctx: &mut Context, _penv: Ptr<u16>) -> bool {
    //sys.memory().process_heap.free(sys.mem(), penv);
    stub!(true) // success
}
