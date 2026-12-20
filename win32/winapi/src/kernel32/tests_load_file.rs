//! LoadLibraryA of a DLL file the program wrote itself (issue 1570): module.c
//! test_LoadLibraryEx_search (541-558) and loader.c test_filenames (1480-1530) write a
//! data-only DLL (no code, no entry point, no imports) and load it by a relative or full path.
//! RCT2's kernel32 rows (LoadLibraryA) wait on these checks. A topic module of its own, so new
//! tests don't append to the shared test files.
// provenance: wine-data dlls/kernel32/tests/module.c dll_image, test_LoadLibraryEx_search (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

/// module.c's dll_image (i386): a DOS header, PE headers with one data section (.rodata at RVA
/// 0x1000, nothing in the file), SizeOfImage 0x2000, the file padded to that size.
pub(super) fn dll_image() -> Vec<u8> {
    let mut f = vec![0u8; 0x2000];
    let mut put = |at: usize, bytes: &[u8]| {
        for (i, b) in bytes.iter().enumerate() {
            if let Some(slot) = f.get_mut(at + i) {
                *slot = *b;
            }
        }
    };
    put(0, b"MZ");
    put(0x3c, &0x40u32.to_le_bytes()); // e_lfanew
    let nt = 0x40;
    put(nt, b"PE\0\0");
    let fh = nt + 4;
    put(fh, &0x14cu16.to_le_bytes()); // IMAGE_FILE_MACHINE_I386
    put(fh + 2, &1u16.to_le_bytes()); // NumberOfSections
    put(fh + 16, &0xe0u16.to_le_bytes()); // SizeOfOptionalHeader
    put(fh + 18, &0x2002u16.to_le_bytes()); // EXECUTABLE_IMAGE | DLL
    let oh = fh + 20;
    put(oh, &0x10bu16.to_le_bytes()); // IMAGE_NT_OPTIONAL_HDR32_MAGIC
    put(oh + 2, &[1]); // MajorLinkerVersion
    put(oh + 20, &0x1000u32.to_le_bytes()); // BaseOfCode
    put(oh + 28, &0x1000_0000u32.to_le_bytes()); // ImageBase
    put(oh + 32, &0x1000u32.to_le_bytes()); // SectionAlignment
    put(oh + 36, &0x1000u32.to_le_bytes()); // FileAlignment
    put(oh + 40, &4u16.to_le_bytes()); // MajorOperatingSystemVersion
    put(oh + 44, &1u16.to_le_bytes()); // MajorImageVersion
    put(oh + 48, &4u16.to_le_bytes()); // MajorSubsystemVersion
    put(oh + 56, &0x2000u32.to_le_bytes()); // SizeOfImage
    put(oh + 60, &(0x40u32 + 0xf8).to_le_bytes()); // SizeOfHeaders
    put(oh + 68, &3u16.to_le_bytes()); // IMAGE_SUBSYSTEM_WINDOWS_CUI
    put(oh + 70, &0x140u16.to_le_bytes()); // DYNAMIC_BASE | NX_COMPAT
    let sh = oh + 0xe0;
    put(sh, b".rodata\0");
    put(sh + 8, &0x1000u32.to_le_bytes()); // VirtualSize
    put(sh + 12, &0x1000u32.to_le_bytes()); // VirtualAddress
    put(sh + 36, &0x4000_0040u32.to_le_bytes()); // CNT_INITIALIZED_DATA | MEM_READ
    f
}

/// Writes little-endian `v` at `at` in the image, which must hold all four bytes.
pub(super) fn set32(image: &mut [u8], at: usize, v: u32) {
    let mut n = 0;
    for (d, s) in image.iter_mut().skip(at).zip(v.to_le_bytes()) {
        *d = s;
        n += 1;
    }
    assert_eq!(n, 4, "field at {at:#x} is inside the image");
}

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr.wrapping_add(i as u32), *b);
    }
}

/// module.c 541-558: LoadLibraryA("1\\winetestdll.dll") from the directory that holds 1\ loads
/// it (Windows and Wine); the module's headers are mapped at its handle, the same name finds
/// the same module, and GetModuleFileNameA names the file's full path.
#[test]
fn load_library_a_of_a_data_only_dll_file() {
    in_own_process(
        concat!(module_path!(), "::load_library_a_of_a_data_only_dll_file"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let dir = super::test_tmpdir::fresh_dir("winapi-k32loadfile");
            std::fs::create_dir(dir.join("1")).unwrap();
            std::fs::write(dir.join("1").join("winetestdll.dll"), dll_image()).unwrap();
            put_a(&mut ctx, 0x1000, b"1\\winetestdll.dll\0");

            set_last_error(0xdead_beef);
            let m = LoadLibraryA(&mut ctx, Ptr::new(0x1000));
            assert_ne!(m, 0, "LoadLibrary failed err {}", last_error());
            assert_eq!(ctx.memory.read::<u16>(m), 0x5a4d); // "MZ" at the module's base
            assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(0x1000)), m);
            assert_eq!(LoadLibraryA(&mut ctx, Ptr::new(0x1000)), m);

            let n = GetModuleFileNameA(&mut ctx, m, Ptr::new(0x2000), 260);
            let name = ctx.memory.read_str(0x2000).to_ascii_lowercase();
            assert_eq!(n as usize, name.len());
            assert!(name.ends_with("\\1\\winetestdll.dll"), "{name}");

            assert!(FreeLibrary(&mut ctx, m));
            assert!(FreeLibrary(&mut ctx, m));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(addr.wrapping_add(2 * i as u32), u);
    }
}

/// Memory, mappings and a fresh current directory holding 1\winetestdll.dll (`image`).
pub(super) fn setup(name: &str, image: Vec<u8>) -> (runtime::Context, std::path::PathBuf) {
    let mut ctx = context();
    ctx.memory = runtime::Memory::leak_new(0x40_0000);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(0x40_0000);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
    }
    let dir = super::test_tmpdir::fresh_dir(name);
    std::fs::create_dir(dir.join("1")).unwrap();
    std::fs::write(dir.join("1").join("winetestdll.dll"), image).unwrap();
    (ctx, dir)
}

// Wine: dlls/kernel32/tests/loader.c test_filenames (1500-1530: FreeLibrary of each reference,
// then LoadLibrary again loads it afresh); module.c test_LoadLibraryEx_search
/// The last FreeLibrary unloads the module (GetModuleHandle no longer finds it) and a later
/// LoadLibrary loads it again; the W forms and a name without its ".dll" find the same module.
#[test]
fn free_library_unloads_at_the_last_reference() {
    in_own_process(
        concat!(
            module_path!(),
            "::free_library_unloads_at_the_last_reference"
        ),
        || {
            let (mut ctx, dir) = setup("winapi-k32loadfree", dll_image());
            put_a(&mut ctx, 0x1000, b"1\\winetestdll.dll\0");
            put_w(&mut ctx, 0x1100, "1\\WINETESTDLL");
            let m = LoadLibraryA(&mut ctx, Ptr::new(0x1000));
            assert_ne!(m, 0, "err {}", last_error());
            assert_eq!(LoadLibraryW(&mut ctx, Ptr::new(0x1100)), m);
            assert_eq!(GetModuleHandleW(&mut ctx, Ptr::new(0x1100)), m);
            assert!(FreeLibrary(&mut ctx, m));
            assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(0x1000)), m);
            assert!(FreeLibrary(&mut ctx, m));
            assert_eq!(GetModuleHandleA(&mut ctx, Ptr::new(0x1000)), 0);
            assert_eq!(GetModuleFileNameA(&mut ctx, m, Ptr::new(0x2000), 260), 0);
            let again = LoadLibraryA(&mut ctx, Ptr::new(0x1000));
            assert_ne!(again, 0, "err {}", last_error());
            assert_eq!(ctx.memory.read::<u16>(again), 0x5a4d);
            assert!(FreeLibrary(&mut ctx, again));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A DLL file with an entry point (code to run) is refused with ERROR_MOD_NOT_FOUND: faked
/// "LoadLibrary of a DLL file with code (an entry point or imports) found at run time" (only
/// translated DLLs run code). The answer stays the same when asked again.
#[test]
fn dll_file_with_code_is_refused() {
    in_own_process(
        concat!(module_path!(), "::dll_file_with_code_is_refused"),
        || {
            let mut image = dll_image();
            // AddressOfEntryPoint (optional header + 16) = 0x1000
            set32(&mut image, 0x40 + 24 + 16, 0x1000);
            let (mut ctx, dir) = setup("winapi-k32loadcode", image);
            put_a(&mut ctx, 0x1000, b"1\\winetestdll.dll\0");
            for _ in 0..2 {
                set_last_error(0xdead_beef);
                assert_eq!(LoadLibraryA(&mut ctx, Ptr::new(0x1000)), 0);
                assert_eq!(last_error(), 126);
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A file that isn't a PE image is ERROR_BAD_EXE_FORMAT (Wine: dlls/ntdll/loader.c
/// load_dll -> STATUS_INVALID_IMAGE_FORMAT).
#[test]
fn dll_file_not_an_image_is_bad_format() {
    in_own_process(
        concat!(module_path!(), "::dll_file_not_an_image_is_bad_format"),
        || {
            let (mut ctx, dir) = setup("winapi-k32loadbad", b"not a dll".to_vec());
            put_a(&mut ctx, 0x1000, b"1\\winetestdll.dll\0");
            assert_eq!(LoadLibraryA(&mut ctx, Ptr::new(0x1000)), 0);
            assert_eq!(last_error(), 193);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A DLL file whose ImageBase is taken (here 0x10000000 lies past the 4 MiB of memory) loads
/// elsewhere, its base relocations applied (Windows and Wine relocate it; tests_load_imports
/// checks relocated values). Its relocation directory here is empty.
// Wine: dlls/ntdll/unix/virtual.c virtual_map_image (a taken base: map elsewhere, relocate)
#[test]
fn dll_file_whose_base_is_taken_loads_elsewhere() {
    in_own_process(
        concat!(
            module_path!(),
            "::dll_file_whose_base_is_taken_loads_elsewhere"
        ),
        || {
            let mut image = dll_image();
            let oh = 0x40 + 24;
            set32(&mut image, oh + 92, 16); // NumberOfRvaAndSizes
            set32(&mut image, oh + 96 + 40, 0x1000); // .reloc RVA
            let (mut ctx, dir) = setup("winapi-k32loadreloc", image);
            put_a(&mut ctx, 0x1000, b"1\\winetestdll.dll\0");
            let m = LoadLibraryA(&mut ctx, Ptr::new(0x1000));
            assert_ne!(m, 0, "failed to load err {}", last_error());
            assert_ne!(m, 0x1000_0000);
            assert_eq!(ctx.memory.read::<u16>(m), 0x5a4d); // "MZ" at the module's base
            assert!(FreeLibrary(&mut ctx, m));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A refused DLL file deleted and written again under the same name is read afresh, not refused
/// from the cache (Wine: dlls/kernel32/tests/loader.c 1092-1096 delete and rewrite one dll_name;
/// review of k32-fixes7 071dd0f0).
#[test]
fn refused_dll_file_rewritten_loads() {
    in_own_process(
        concat!(module_path!(), "::refused_dll_file_rewritten_loads"),
        || {
            let mut image = dll_image();
            set32(&mut image, 0x40 + 24 + 16, 0x1000); // an entry point: refused
            let (mut ctx, dir) = setup("winapi-k32loadrewrite", image);
            put_a(&mut ctx, 0x1000, b"1\\winetestdll.dll\0");
            assert_eq!(LoadLibraryA(&mut ctx, Ptr::new(0x1000)), 0);
            assert_eq!(last_error(), 126);
            let file = dir.join("1").join("winetestdll.dll");
            // (As DeleteFile does: through the host's file layer.)
            host::fs::remove_file(&file).expect("delete");
            std::fs::write(&file, dll_image()).expect("rewrite");
            set_last_error(0xdead_beef);
            let m = LoadLibraryA(&mut ctx, Ptr::new(0x1000));
            assert_ne!(m, 0, "rewritten file still refused: err {}", last_error());
            assert!(FreeLibrary(&mut ctx, m));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// GetProcAddress on a data-only DLL file's module: its exports aren't resolved, so the name is
/// missing (ERROR_PROC_NOT_FOUND), not the module (review of k32-fixes7 071dd0f0).
#[test]
fn get_proc_address_on_a_dll_file_is_proc_not_found() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_proc_address_on_a_dll_file_is_proc_not_found"
        ),
        || {
            let (mut ctx, dir) = setup("winapi-k32loadproc", dll_image());
            put_a(&mut ctx, 0x1000, b"1\\winetestdll.dll\0");
            let m = LoadLibraryA(&mut ctx, Ptr::new(0x1000));
            assert_ne!(m, 0, "LoadLibrary failed err {}", last_error());
            put_a(&mut ctx, 0x1100, b"SomeExport\0");
            set_last_error(0xdead_beef);
            assert_eq!(
                crate::kernel32::GetProcAddress(&mut ctx, m, Ptr::new(0x1100)),
                0
            );
            assert_eq!(last_error(), 127);
            assert!(FreeLibrary(&mut ctx, m));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
