//! kernel32 retro-review minors (k32cov lane, issues 1079, 1092, 1129, 1133, 1135, 1136), each
//! against Wine 12. A topic module of its own, so new tests don't append to the shared test
//! files.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

// provenance: clean (expected values: Wine 12 server/object.c create_object_with_name, a
// zero-length name makes an unnamed object)
/// CreateEventA with "" twice: two events, neither ERROR_ALREADY_EXISTS (issue 1079).
#[test]
fn empty_event_names_are_unnamed() {
    in_own_process(
        concat!(module_path!(), "::empty_event_names_are_unnamed"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"\0");
            set_last_error(0xdeadbeef);
            let a = CreateEventA(&mut ctx, Ptr::new(0), false, false, Ptr::new(0x2000));
            assert_ne!(last_error(), 183);
            set_last_error(0xdeadbeef);
            let b = CreateEventA(&mut ctx, Ptr::new(0), false, false, Ptr::new(0x2000));
            assert_ne!(last_error(), 183);
            assert_ne!(a.to_raw(), b.to_raw());
            assert!(!a.is_null() && !b.is_null());
        },
    );
}

// provenance: clean (expected values: Wine 12 include/wine/condrv.h, cursor_visible is a short
// that dlls/kernelbase/console.c SetConsoleCursorInfo copies bVisible into)
/// SetConsoleCursorInfo {25, 0x10000}: the cursor is hidden (only bVisible's low 16 bits count)
/// (issue 1135).
#[test]
fn cursor_visibility_is_a_short() {
    in_own_process(
        concat!(module_path!(), "::cursor_visibility_is_a_short"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            assert!(AllocConsole(&mut ctx));
            let out = GetStdHandle(&mut ctx, 0xffff_fff5);
            ctx.memory.write::<u32>(0x2000, 25);
            ctx.memory.write::<u32>(0x2004, 0x1_0000);
            assert!(SetConsoleCursorInfo(&mut ctx, out, 0x2000));
            assert!(GetConsoleCursorInfo(&mut ctx, out, 0x2100));
            assert_eq!(ctx.memory.read::<u32>(0x2104), 0);
            ctx.memory.write::<u32>(0x2004, 1);
            assert!(SetConsoleCursorInfo(&mut ctx, out, 0x2000));
            assert!(GetConsoleCursorInfo(&mut ctx, out, 0x2100));
            assert_ne!(ctx.memory.read::<u32>(0x2104), 0);
        },
    );
}

// provenance: clean (behaviour: faked.rs, a "differs" site never stops strict mode)
/// FillConsoleOutputCharacterA past the buffer's last row under THESEUS_STRICT=1: no panic (its
/// difference is a soft "differs" mark) (issue 1136).
#[test]
fn fill_past_the_last_row_is_soft_under_strict() {
    in_own_process(
        concat!(
            module_path!(),
            "::fill_past_the_last_row_is_soft_under_strict"
        ),
        || {
            // SAFETY: this child process runs only this test, on one thread, before any read.
            unsafe {
                std::env::set_var("THESEUS_STRICT", "1");
                // (AllocConsole's own fake is allowed: this test is about the fill's.)
                std::env::set_var("THESEUS_STRICT_ALLOW", "AllocConsole: an in-memory console");
            }
            assert!(crate::faked::strict());
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            assert!(AllocConsole(&mut ctx));
            let out = GetStdHandle(&mut ctx, 0xffff_fff5);
            let coord = 5 | (9999 << 16);
            let _ = FillConsoleOutputCharacterA(&mut ctx, out, b' ' as u32, 3, coord, 0x2000);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, _, what, _)| *kind == "differs"
                        && what.starts_with("FillConsoleOutputCharacterA past"))
            );
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/profile.c
// GetPrivateProfileStringA/W, the list cut to the buffer: nSize bytes at most)
/// GetPrivateProfileStringA with a NULL section and nSize 1 writes one byte, not two
/// (issue 1092).
#[test]
fn profile_list_fits_a_one_byte_buffer() {
    in_own_process(
        concat!(module_path!(), "::profile_list_fits_a_one_byte_buffer"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"game.ini\0");
            ctx.memory.write::<u8>(0x3000, 0x55);
            ctx.memory.write::<u8>(0x3001, 0x55);
            let n = GetPrivateProfileStringA(&mut ctx, 0, 0, 0, 0x3000, 1, 0x2000);
            assert_eq!(n, 0);
            assert_eq!(ctx.memory.read::<u8>(0x3000), 0);
            assert_eq!(ctx.memory.read::<u8>(0x3001), 0x55);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/process.c
// SetEnvironmentVariableA/GetEnvironmentVariableA convert through the ANSI code page, CP_ACP)
/// SetEnvironmentVariableA("P", "caf\xE9") then GetEnvironmentVariableA: "caf\xE9", length 4,
/// not UTF-8 (issue 1129).
#[test]
fn environment_values_are_ansi() {
    in_own_process(
        concat!(module_path!(), "::environment_values_are_ansi"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"K32MINOR_P\0");
            put_a(&mut ctx, 0x2100, b"caf\xe9\0");
            assert!(SetEnvironmentVariableA(
                &mut ctx,
                Ptr::new(0x2000),
                Ptr::new(0x2100)
            ));
            let n = GetEnvironmentVariableA(&mut ctx, Ptr::new(0x2000), Ptr::new(0x3000), 32);
            assert_eq!(n, 4);
            let got: Vec<u8> = (0..5).map(|i| ctx.memory.read::<u8>(0x3000 + i)).collect();
            assert_eq!(got, b"caf\xe9\0");
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/memory.c LocalReAlloc, a NULL
// handle is ERROR_INVALID_HANDLE)
/// LocalReAlloc(NULL) fails with ERROR_INVALID_HANDLE (issue 1133).
#[test]
fn local_realloc_of_null_is_invalid_handle() {
    in_own_process(
        concat!(module_path!(), "::local_realloc_of_null_is_invalid_handle"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            set_last_error(0xdeadbeef);
            assert_eq!(LocalReAlloc(&mut ctx, 0, 16, 0x42), 0);
            assert_eq!(last_error(), 6);
        },
    );
}
