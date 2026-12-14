//! GetCommandLineW is the PEB's ProcessParameters->CommandLine, cached at start. Expected values:
//! Wine's dlls/kernel32/tests/process.c 1166-1175 (test_CommandLine: "Expected address from
//! TEB", then "Expected cached address from TEB" with the PEB's Buffer cleared). Windows x86
//! offsets: TEB.Peb 0x30, PEB.ProcessParameters 0x10, RTL_USER_PROCESS_PARAMETERS.CommandLine
//! 0x40 (Length, MaximumLength, Buffer). A topic module of its own, so new tests don't append to
//! the shared test files.

use super::*;
use crate::kernel32;
use crate::test_util::{context_with, in_own_process};

#[test]
fn command_line_w_is_the_pebs() {
    in_own_process(
        concat!(module_path!(), "::command_line_w_is_the_pebs"),
        body,
    );
}

fn body() {
    let mut ctx = context_with(0x800_0000);
    kernel32::init_state(0, 0..0);
    // The first mapping of a test's address space is at 0: take it, so the process data
    // (and GetCommandLineW's string) has a nonzero address.
    kernel32::mappings().alloc("test: page 0".into(), 0x1000);
    kernel32::lock().init_process(&mut ctx);
    let cmdline = GetCommandLineW(&mut ctx);
    assert_ne!(cmdline, 0);
    let peb = ctx.memory.read::<u32>(ctx.cpu.regs.fs_base + 0x30);
    let params = ctx.memory.read::<u32>(peb + 0x10);
    assert_ne!(params, 0);
    let len = ctx.memory.read::<u16>(params + 0x40);
    let max = ctx.memory.read::<u16>(params + 0x42);
    let buffer = ctx.memory.read::<u32>(params + 0x44);
    // process.c 1167: the same address.
    assert_eq!(buffer, cmdline, "Expected address from TEB");
    // UNICODE_STRING: Length in bytes without the NUL; MaximumLength holds it.
    let chars = ctx.memory.read_wstr(cmdline).len() as u16;
    assert_eq!(len, chars * 2);
    assert!(max >= len + 2);
    // process.c 1171-1174: with the PEB's Buffer cleared, the cached address.
    ctx.memory.write::<u32>(params + 0x44, 0);
    assert_eq!(
        GetCommandLineW(&mut ctx),
        cmdline,
        "Expected cached address from TEB"
    );
}

/// A command line longer than Windows allows (32767 characters with its NUL: CreateProcess's
/// lpCommandLine limit, Microsoft docs) is cut to 32766 characters, never a panic; the PEB's
/// Length is then 65532 bytes and GetCommandLineA is the same length.
#[test]
fn a_command_line_past_32767_chars_is_cut() {
    in_own_process(
        concat!(module_path!(), "::a_command_line_past_32767_chars_is_cut"),
        long_body,
    );
}

fn long_body() {
    unsafe { envvar::set_var("THESEUS_CMDLINE", "a".repeat(40000)) };
    let mut ctx = context_with(0x800_0000);
    kernel32::init_state(0, 0..0);
    kernel32::mappings().alloc("test: page 0".into(), 0x1000);
    kernel32::lock().init_process(&mut ctx);
    let w = GetCommandLineW(&mut ctx);
    assert_eq!(ctx.memory.read_wstr(w).len(), 32766);
    let a = GetCommandLineA(&mut ctx);
    assert_eq!(ctx.memory.read_str(a).len(), 32766);
    let peb = ctx.memory.read::<u32>(ctx.cpu.regs.fs_base + 0x30);
    let params = ctx.memory.read::<u32>(peb + 0x10);
    assert_eq!(ctx.memory.read::<u16>(params + 0x40), 65532);
    assert_eq!(ctx.memory.read::<u16>(params + 0x42), 65534);
}
