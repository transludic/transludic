//! RtlGetCurrentPeb and RtlImageNtHeader (kernel32 tests console.c reads the console handle and
//! flags through RtlGetCurrentPeb()->ProcessParameters, 4585, 776-781; 5489 finds a mapped
//! image's NT headers with RtlImageNtHeader).
// Expected values: Wine's dlls/ntdll/process.c RtlGetCurrentPeb (TEB->Peb) and
// dlls/ntdll/loader.c RtlImageNtHeader; the 32-bit layouts (TEB->Peb at 0x30, PEB
// ->ProcessParameters at 0x10, its ConsoleHandle at 0x10 and ConsoleFlags at 0x14) are winternl.h's.
use super::*;
use crate::kernel32;
use crate::test_util::{context, context_with, in_own_process};

/// console.c 4585 and 776-781: RtlGetCurrentPeb is TEB->Peb, and through it the
/// ProcessParameters' ConsoleHandle is non-NULL while there is a console, NULL after
/// FreeConsole; SetConsoleCtrlHandler(NULL, TRUE) sets ConsoleFlags bit 0.
#[test]
fn current_peb_is_teb_peb() {
    in_own_process(concat!(module_path!(), "::current_peb_is_teb_peb"), || {
        let mut ctx = context_with(0x800_0000);
        kernel32::init_state(0, 0..0);
        kernel32::mappings().alloc("test: page 0".into(), 0x1000);
        kernel32::lock().init_process(&mut ctx);
        let peb = RtlGetCurrentPeb(&mut ctx);
        assert_ne!(peb, 0);
        assert_eq!(peb, ctx.memory.read::<u32>(ctx.cpu.regs.fs_base + 0x30));
        let params = ctx.memory.read::<u32>(peb + 0x10);
        assert_ne!(params, 0);
        assert!(kernel32::AllocConsole(&mut ctx));
        assert_ne!(ctx.memory.read::<u32>(params + 0x10), 0, "ConsoleHandle");
        assert!(kernel32::SetConsoleCtrlHandler(&mut ctx, 0, true));
        assert_eq!(ctx.memory.read::<u32>(params + 0x14) & 1, 1, "ConsoleFlags");
        assert!(kernel32::SetConsoleCtrlHandler(&mut ctx, 0, false));
        assert_eq!(ctx.memory.read::<u32>(params + 0x14) & 1, 0, "ConsoleFlags");
        assert!(kernel32::FreeConsole(&mut ctx));
        assert_eq!(ctx.memory.read::<u32>(params + 0x10), 0, "ConsoleHandle");
    });
}

/// loader.c RtlImageNtHeader: base + e_lfanew when "MZ" and "PE\0\0" are both there, else NULL
/// (a wrong signature, or memory that can't be read).
#[test]
fn image_nt_header() {
    let mut ctx = context();
    let base = 0x4000u32;
    assert!(crate::guest::write_bytes(&mut ctx.memory, base, b"MZ"));
    ctx.memory.write::<u32>(base + 0x3c, 0x80);
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        base + 0x80,
        b"PE\0\0"
    ));
    assert_eq!(RtlImageNtHeader(&mut ctx, base), base + 0x80);
    // No "PE\0\0" at e_lfanew.
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        base + 0x80,
        b"PX\0\0"
    ));
    assert_eq!(RtlImageNtHeader(&mut ctx, base), 0);
    // No "MZ".
    assert!(crate::guest::write_bytes(&mut ctx.memory, base, b"ZM"));
    assert_eq!(RtlImageNtHeader(&mut ctx, base), 0);
    // e_lfanew pointing past the end of memory, and a module address that isn't memory.
    assert!(crate::guest::write_bytes(&mut ctx.memory, base, b"MZ"));
    ctx.memory.write::<u32>(base + 0x3c, 0xffff_0000);
    assert_eq!(RtlImageNtHeader(&mut ctx, base), 0);
    assert_eq!(RtlImageNtHeader(&mut ctx, 0xffff_fff0), 0);
}
