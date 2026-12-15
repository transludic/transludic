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

fn put_u32(ctx: &mut Context, at: u32, v: u32) {
    for (i, b) in v.to_le_bytes().into_iter().enumerate() {
        ctx.memory.write::<u8>(at + i as u32, b);
    }
}

/// A PE image at `base` whose import directory names `dll`: PE32 (Magic 0x10b, the import
/// directory's RVA at optional header + 0x68) or PE32+ (0x20b, at + 0x78), as the Microsoft PE
/// format specification lays out the optional header's data directories (PE32: offset 96,
/// PE32+: 112, after the 0x18-byte file header).
fn image_importing(ctx: &mut Context, base: u32, dll: &str, pe32_plus: bool) {
    put_u32(ctx, base + 0x3c, 0x40); // e_lfanew
    put_u32(ctx, base + 0x40, 0x4550); // "PE\0\0"
    let opt = base + 0x40 + 0x18;
    let (magic, dir) = if pe32_plus {
        (0x20b, 0x78)
    } else {
        (0x10b, 0x68)
    };
    put_u32(ctx, opt, magic);
    // The other layout's slot points nowhere useful: only the right one finds the import.
    put_u32(ctx, opt + if pe32_plus { 0x68 } else { 0x78 }, 0);
    put_u32(ctx, opt + dir, 0x200);
    // One IMAGE_IMPORT_DESCRIPTOR (Name at +12) and the all-zero one ending the table.
    put_u32(ctx, base + 0x200 + 12, 0x300);
    put_u32(ctx, base + 0x214 + 12, 0);
    put(ctx, base + 0x300, dll);
}

/// A builtin the executable imports (its load count holds the static reference) stays loaded
/// after FreeLibrary matches every LoadLibrary, PE32 and PE32+ images alike (Windows: an
/// imported DLL is unloaded only with the module importing it).
#[test]
fn imported_builtin_stays_loaded() {
    in_own_process(
        concat!(module_path!(), "::imported_builtin_stays_loaded"),
        || imported_case(false),
    );
}

#[test]
fn imported_builtin_stays_loaded_pe32plus() {
    in_own_process(
        concat!(module_path!(), "::imported_builtin_stays_loaded_pe32plus"),
        || imported_case(true),
    );
}

fn imported_case(pe32_plus: bool) {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    register_export("shell32.dll", "ShellExecuteA", 0x100);
    image_importing(&mut ctx, 0x4000, "SHELL32.dll", pe32_plus);
    crate::kernel32::lock().image_base = 0x4000;
    let name = put(&mut ctx, 0x2200, "shell32.dll");
    let h = LoadLibraryA(&mut ctx, Ptr::new(name));
    assert_ne!(h, 0);
    assert!(FreeLibrary(&mut ctx, h));
    assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(name)), h, "imported");
}

/// ntdll, kernel32 and kernelbase are never unloaded (Windows loads them into every process for
/// its whole life), whatever FreeLibrary does.
#[test]
fn system_builtins_stay_loaded() {
    in_own_process(
        concat!(module_path!(), "::system_builtins_stay_loaded"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            for (dll, func) in [
                ("ntdll.dll", "RtlZeroMemory"),
                ("kernel32.dll", "Sleep"),
                ("kernelbase.dll", "Sleep"),
            ] {
                register_export(dll, func, 0x100);
                let name = put(&mut ctx, 0x2200, dll);
                let h = LoadLibraryA(&mut ctx, Ptr::new(name));
                assert_ne!(h, 0, "{dll}");
                assert!(FreeLibrary(&mut ctx, h));
                assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(name)), h, "{dll}");
            }
        },
    );
}

fn put_w(ctx: &mut Context, at: u32, s: &str) -> u32 {
    for (i, c) in s.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, c);
    }
    at
}

/// GetModuleHandleExW adds a reference FreeLibrary undoes, unless
/// GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT (2); GET_MODULE_HANDLE_EX_FLAG_PIN (1) keeps the
/// module for good; PIN with UNCHANGED_REFCOUNT, or an unknown flag, is ERROR_INVALID_PARAMETER
/// with *phModule NULL (Wine dlls/kernelbase/loader.c GetModuleHandleExW; kernel32 tests
/// module.c test_GetModuleHandleEx checks the invalid flags).
#[test]
fn get_module_handle_ex_counts_references() {
    in_own_process(
        concat!(module_path!(), "::get_module_handle_ex_counts_references"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            register_export("shell32.dll", "ShellExecuteA", 0x100);
            let name = put(&mut ctx, 0x2200, "shell32.dll");
            let wname = put_w(&mut ctx, 0x2300, "shell32.dll");
            let out = 0x2400;

            // One LoadLibrary plus one GetModuleHandleEx reference: two FreeLibrary calls.
            let h = LoadLibraryA(&mut ctx, Ptr::new(name));
            assert_ne!(h, 0);
            assert!(crate::kernel32::GetModuleHandleExW(
                &mut ctx,
                0,
                Ptr::new(wname),
                out
            ));
            assert_eq!(ctx.memory.read::<u32>(out), h);
            assert!(FreeLibrary(&mut ctx, h));
            assert_eq!(
                GetModuleHandleA(&mut ctx, Ptr::new(name)),
                h,
                "one ref left"
            );
            assert!(FreeLibrary(&mut ctx, h));
            assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(name)), 0, "unloaded");

            // UNCHANGED_REFCOUNT adds none: one FreeLibrary unloads.
            let h = LoadLibraryA(&mut ctx, Ptr::new(name));
            assert!(crate::kernel32::GetModuleHandleExW(
                &mut ctx,
                2,
                Ptr::new(wname),
                out
            ));
            assert!(FreeLibrary(&mut ctx, h));
            assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(name)), 0, "unchanged");

            // PIN: never unloaded.
            let h = LoadLibraryA(&mut ctx, Ptr::new(name));
            assert!(crate::kernel32::GetModuleHandleExW(
                &mut ctx,
                1,
                Ptr::new(wname),
                out
            ));
            assert!(FreeLibrary(&mut ctx, h));
            assert!(FreeLibrary(&mut ctx, h));
            assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(name)), h, "pinned");

            // Invalid flags.
            for flags in [1 | 2, 8] {
                ctx.memory.write::<u32>(out, 0xdead_beef);
                crate::kernel32::set_last_error(0);
                assert!(!crate::kernel32::GetModuleHandleExW(
                    &mut ctx,
                    flags,
                    Ptr::new(wname),
                    out
                ));
                assert_eq!(crate::kernel32::last_error(), 87, "{flags:#x}");
                assert_eq!(ctx.memory.read::<u32>(out), 0, "{flags:#x}");
            }
        },
    );
}

/// GetModuleHandleExW on a builtin no LoadLibrary counted (one Windows has loaded statically)
/// adds a reference to that static one: the FreeLibrary matching it leaves the module loaded
/// (Windows: the load count goes 1 -> 2 -> 1, LdrAddRefDll / LdrUnloadDll).
#[test]
fn get_module_handle_ex_of_uncounted_builtin() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_module_handle_ex_of_uncounted_builtin"
        ),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            register_export("user32.dll", "MessageBoxA", 0x100);
            let name = put(&mut ctx, 0x2200, "user32.dll");
            let wname = put_w(&mut ctx, 0x2300, "user32.dll");
            let out = 0x2400;
            let h = GetModuleHandleA(&mut ctx, Ptr::new(name));
            assert_ne!(h, 0);
            assert!(crate::kernel32::GetModuleHandleExW(
                &mut ctx,
                0,
                Ptr::new(wname),
                out
            ));
            assert_eq!(ctx.memory.read::<u32>(out), h);
            assert!(FreeLibrary(&mut ctx, h));
            assert_eq!(
                GetModuleHandleA(&mut ctx, Ptr::new(name)),
                h,
                "still loaded"
            );
        },
    );
}
