//! A builtin DLL loaded with LoadLibrary is unloaded by as many FreeLibrary calls: GetModuleHandle
//! no longer finds it, and loading it again works (Wine kernel32 tests module.c
//! testLoadLibraryA_Wrong's neighbour, 293-327: shell32 loaded from \system\ and \system32\ and
//! freed three times).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};
use runtime::Context;

fn put(ctx: &mut Context, at: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(at + i as u32, b);
    }
    at
}

#[test]
fn freed_builtin_is_no_longer_loaded() {
    in_own_process(
        concat!(module_path!(), "::freed_builtin_is_no_longer_loaded"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            register_export("shell32.dll", "ShellExecuteA", 0x100);
            let p1 = put(&mut ctx, 0x2000, "C:\\WINDOWS\\system\\shell32.dll");
            let p2 = put(&mut ctx, 0x2100, "C:\\WINDOWS\\system32\\shell32.dll");
            let name = put(&mut ctx, 0x2200, "shell32.dll");
            let h1 = LoadLibraryA(&mut ctx, Ptr::new(p1));
            assert_ne!(h1, 0);
            let h2 = LoadLibraryA(&mut ctx, Ptr::new(p2));
            let h3 = LoadLibraryA(&mut ctx, Ptr::new(p1));
            assert_eq!((h2, h3), (h1, h1));
            assert!(FreeLibrary(&mut ctx, h3));
            assert!(FreeLibrary(&mut ctx, h2));
            assert_eq!(
                GetModuleHandleA(&mut ctx, Ptr::new(name)),
                h1,
                "still loaded once"
            );
            assert!(FreeLibrary(&mut ctx, h1));
            assert_eq!(
                GetModuleHandleA(&mut ctx, Ptr::new(name)),
                0,
                "fully unloaded"
            );
            assert_eq!(crate::kernel32::last_error(), 126);
            // Loaded again, it is there again.
            let h = LoadLibraryA(&mut ctx, Ptr::new(p1));
            assert_eq!(h, h1);
            assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(name)), h1);
            assert!(FreeLibrary(&mut ctx, h));
        },
    );
}

/// A builtin no LoadLibrary counted (one the program imports, or found without loading it)
/// stays loaded whatever FreeLibrary does.
#[test]
fn uncounted_builtin_stays_loaded() {
    in_own_process(
        concat!(module_path!(), "::uncounted_builtin_stays_loaded"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            register_export("user32.dll", "MessageBoxA", 0x100);
            let name = put(&mut ctx, 0x2200, "user32.dll");
            let h = GetModuleHandleA(&mut ctx, Ptr::new(name));
            assert_ne!(h, 0);
            assert!(FreeLibrary(&mut ctx, h));
            assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(name)), h);
        },
    );
}
