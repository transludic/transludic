//! LoadLibraryEx(DONT_RESOLVE_DLL_REFERENCES) of a DLL file with code: kernel32 tests loader.c
//! test_import_resolution case 1 (2437-2456) loads a DLL with imports and an entry point that
//! way; Windows maps it without resolving its imports or running its code, and LoadLibrary of it
//! afterwards returns the same module. GetProcAddress and LoadLibraryExW wait on its check 2446.
// provenance: wine-data dlls/kernel32/tests/loader.c test_import_resolution (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::in_own_process;

use super::tests_load_file::{dll_image, set32, setup};

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(addr.wrapping_add(2 * i as u32), u);
    }
}

/// module.c's data-only image with an entry point and an import directory: code to run.
fn image_with_code() -> Vec<u8> {
    let mut image = dll_image();
    let oh = 0x40 + 24;
    set32(&mut image, oh + 16, 0x1000); // AddressOfEntryPoint
    set32(&mut image, oh + 92, 16); // NumberOfRvaAndSizes
    set32(&mut image, oh + 96 + 8, 0x1000); // IMAGE_DIRECTORY_ENTRY_IMPORT RVA
    set32(&mut image, oh + 96 + 12, 0x28); // and size
    image
}

/// loader.c 2437-2456 (DONT_RESOLVE_DLL_REFERENCES = 1): the load succeeds although plain
/// LoadLibrary refused the file before; LoadLibraryW then finds the same module; the last of the
/// two FreeLibrary calls unloads it.
#[test]
fn dont_resolve_maps_a_dll_file_with_code() {
    in_own_process(
        concat!(module_path!(), "::dont_resolve_maps_a_dll_file_with_code"),
        || {
            let (mut ctx, dir) = setup("winapi-k32dontresolve", image_with_code());
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            set_last_error(0xdead_beef);
            assert_eq!(LoadLibraryW(&mut ctx, Ptr::new(0x1100)), 0);
            assert_eq!(last_error(), 126);

            let m = LoadLibraryExW(&mut ctx, Ptr::new(0x1100), 0, 1);
            assert_ne!(m, 0, "failed to load err {}", last_error());
            assert_eq!(ctx.memory.read::<u16>(m), 0x5a4d); // "MZ" at the module's base
            assert_eq!(LoadLibraryW(&mut ctx, Ptr::new(0x1100)), m, "loaded twice");
            assert!(FreeLibrary(&mut ctx, m));
            assert_eq!(GetModuleHandleW(&mut ctx, Ptr::new(0x1100)), m);
            assert!(FreeLibrary(&mut ctx, m));
            assert_eq!(GetModuleHandleW(&mut ctx, Ptr::new(0x1100)), 0);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
