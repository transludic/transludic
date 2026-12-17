//! The variables every Windows process starts with: %SystemRoot% expands to the Windows
//! directory, as Wine's dlls/kernel32/tests/environ.c test_ExpandEnvironmentStringsA checks
//! (593-600: strcmp against GetWindowsDirectoryA); SystemDrive is "C:" and windir is the
//! Windows directory (Wine: dlls/ntdll/unix/env.c add_dynamic_environment, loader/wine.inf.in).
//! A program's own delete wins over the default. A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/environ.c (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn get_a(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u8> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u8>(addr + i))
        .collect()
}

#[test]
fn system_root_expands_to_the_windows_directory() {
    in_own_process(
        concat!(
            module_path!(),
            "::system_root_expands_to_the_windows_directory"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (src, out, win) = (0x2000u32, 0x3000u32, 0x4000u32);
            let n = GetWindowsDirectoryA(&mut ctx, Ptr::new(win), 256);
            assert!(n > 0 && n < 256);
            let windows = get_a(&ctx, win, n as usize + 1);
            put_a(&mut ctx, src, b"%SystemRoot%\0");
            set_last_error(0xdead_beef);
            let r = ExpandEnvironmentStringsA(&mut ctx, src, out, 256);
            assert_ne!(last_error(), 203, "ERROR_ENVVAR_NOT_FOUND");
            assert_eq!(r, n + 1);
            assert_eq!(get_a(&ctx, out, n as usize + 1), windows);
            put_a(&mut ctx, src, b"%windir%|%SYSTEMDRIVE%\0");
            let want = [&windows[..n as usize], b"|C:\0"].concat();
            assert_eq!(
                ExpandEnvironmentStringsA(&mut ctx, src, out, 256) as usize,
                want.len()
            );
            assert_eq!(get_a(&ctx, out, want.len()), want);
            // SetEnvironmentVariable(SystemRoot, NULL) deletes it: it stays as written.
            put_a(&mut ctx, 0x5000, b"SystemRoot\0");
            assert!(SetEnvironmentVariableA(
                &mut ctx,
                Ptr::new(0x5000),
                Ptr::new(0)
            ));
            put_a(&mut ctx, src, b"%SystemRoot%\0");
            assert_eq!(ExpandEnvironmentStringsA(&mut ctx, src, out, 256), 13);
            assert_eq!(get_a(&ctx, out, 13), b"%SystemRoot%\0");
        },
    );
}
