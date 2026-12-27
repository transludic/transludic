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

/// Reads the guest u32 at `addr`.
fn r32(ctx: &runtime::Context, addr: u32) -> u32 {
    ctx.memory.read::<u32>(addr)
}

/// The DllBase, TlsIndex and BaseDllName of each entry on PEB_LDR_DATA's InLoadOrderModuleList.
fn load_order(ctx: &runtime::Context, ldr: u32) -> Vec<(u32, u16, String)> {
    let head = ldr + 0x0c;
    let mut out = Vec::new();
    let mut link = r32(ctx, head);
    while link != head && out.len() < 16 {
        let name = ctx
            .memory
            .read_wstr(r32(ctx, link + 0x30))
            .to_string_lossy();
        out.push((
            r32(ctx, link + 0x18),
            ctx.memory.read::<u16>(link + 0x3a),
            name,
        ));
        link = r32(ctx, link);
    }
    out
}

/// loader.c check_tls_index (2214-2238), after a DONT_RESOLVE_DLL_REFERENCES load: the module is
/// on PEB->LdrData's InLoadOrderModuleList (DllBase the handle, TlsIndex 0, a BaseDllName to
/// compare); the last FreeLibrary takes it off; the memory-order list mirrors the load-order one.
#[test]
fn dont_resolve_module_is_on_the_loader_lists() {
    in_own_process(
        concat!(
            module_path!(),
            "::dont_resolve_module_is_on_the_loader_lists"
        ),
        || {
            let (mut ctx, dir) = setup("winapi-k32ldrlist", image_with_code());
            let ldr = 0x3000;
            {
                let mut state = lock();
                state.process_heap = crate::heap::Heap::new(0x8000, 0x4000);
                assert!(super::ldr::init(&mut ctx.memory, ldr));
                state.ldr_data = ldr;
            }
            assert!(load_order(&ctx, ldr).is_empty());
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            let m = LoadLibraryExW(&mut ctx, Ptr::new(0x1100), 0, 1);
            assert_ne!(m, 0, "failed to load err {}", last_error());
            let list = load_order(&ctx, ldr);
            assert_eq!(list.len(), 1, "{list:?}");
            let (base, tls, name) = &list[0];
            assert_eq!((*base, *tls), (m, 0));
            assert!(name.eq_ignore_ascii_case("winetestdll.dll"), "{name}");
            // InMemoryOrderModuleList holds the same entry (links at +8).
            let mem_link = r32(&ctx, ldr + 0x14);
            assert_eq!(r32(&ctx, mem_link + 0x10), m);
            assert!(FreeLibrary(&mut ctx, m));
            assert!(load_order(&ctx, ldr).is_empty());
            assert_eq!(r32(&ctx, ldr + 0x14), ldr + 0x14);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

static GAME_EXE: runtime::ModuleData = runtime::ModuleData {
    name: "game.exe",
    path: "C:\\Game\\game.exe",
    base: 0x40_0000,
    size: 0x1000,
    entry: 0,
    is_dll: false,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

static GAME_DLL: runtime::ModuleData = runtime::ModuleData {
    name: "code.dll",
    path: "C:\\Game\\code.dll",
    base: 0x10_0000,
    size: 0x1000,
    entry: 0,
    is_dll: true,
    exports: &[],
    ordinals: &[],
    imports: &[],
    resources: 0..0,
    funcs: runtime::CodeMap::EMPTY,
    init: |_, _, _| {},
};

/// Review 1 of k32wl, bug 1: a translated DLL loads whole under DONT_RESOLVE_DLL_REFERENCES (its
/// imports are bound at translation), said through the faked registry, never silently.
#[test]
fn dont_resolve_of_a_translated_dll_is_faked() {
    in_own_process(
        concat!(
            module_path!(),
            "::dont_resolve_of_a_translated_dll_is_faked"
        ),
        || {
            let mut ctx = crate::test_util::context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            crate::program::set_modules_for_tests(&[&GAME_EXE, &GAME_DLL]);
            put_w(&mut ctx, 0x1100, "code.dll");
            assert_eq!(LoadLibraryExW(&mut ctx, Ptr::new(0x1100), 0, 1), 0x10_0000);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "kernel32"
                        && what.contains("DONT_RESOLVE_DLL_REFERENCES of a translated DLL")),
                "no faked line"
            );
        },
    );
}

/// Review 1 of k32wl, bug 2: DONT_RESOLVE_DLL_REFERENCES with LOAD_LIBRARY_AS_DATAFILE (0x2),
/// _EXCLUSIVE (0x40) or AS_IMAGE_RESOURCE (0x20) takes the data-file path: a DLL file with code
/// isn't mapped as a module.
#[test]
fn dont_resolve_with_a_datafile_flag_is_not_a_module() {
    in_own_process(
        concat!(
            module_path!(),
            "::dont_resolve_with_a_datafile_flag_is_not_a_module"
        ),
        || {
            let (mut ctx, dir) = setup("winapi-k32dontresolvedata", image_with_code());
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            for flag in [0x2, 0x40, 0x20] {
                let _ = LoadLibraryExW(&mut ctx, Ptr::new(0x1100), 0, 1 | flag);
                assert_eq!(GetModuleHandleW(&mut ctx, Ptr::new(0x1100)), 0, "{flag:#x}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Review 1 of k32wl, bug 3: under DONT_RESOLVE_DLL_REFERENCES only the refusal for code is
/// passed over; a file that isn't an image stays ERROR_BAD_EXE_FORMAT and retries remember it once.
#[test]
fn dont_resolve_retries_of_a_bad_file_add_no_refusals() {
    in_own_process(
        concat!(
            module_path!(),
            "::dont_resolve_retries_of_a_bad_file_add_no_refusals"
        ),
        || {
            let (mut ctx, dir) = setup("winapi-k32dontresolvebad", b"not a PE".to_vec());
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            for _ in 0..3 {
                set_last_error(0xdead_beef);
                assert_eq!(LoadLibraryExW(&mut ctx, Ptr::new(0x1100), 0, 1), 0);
                assert_eq!(last_error(), 193); // ERROR_BAD_EXE_FORMAT
            }
            assert_eq!(super::image_file::refusals_of("\\1\\winetestdll.dll"), 1);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Review 1 of k32wl, bug 4: an entry's HashLinks point to itself; an insert into a list whose
/// last link isn't guest memory fails whole: the head is unchanged and nothing is listed.
#[test]
fn ldr_entry_hash_links_and_failed_insert() {
    in_own_process(
        concat!(module_path!(), "::ldr_entry_hash_links_and_failed_insert"),
        || {
            let (mut ctx, dir) = setup("winapi-k32ldrhash", image_with_code());
            let ldr = 0x3000;
            let heap = crate::heap::Heap::new(0x8000, 0x4000);
            assert!(super::ldr::init(&mut ctx.memory, ldr));
            let m = super::ldr::Module {
                base: 0x5000_0000,
                size: 0x1000,
                entry_point: 0,
                path: "C:\\x\\a.dll",
                dll: true,
            };
            let e = super::ldr::add(&mut ctx.memory, &heap, ldr, &m).unwrap();
            assert_eq!(r32(&ctx, e + 0x3c), e + 0x3c);
            assert_eq!(r32(&ctx, e + 0x40), e + 0x3c);
            // The load-order list's last link (its head's Blink) out of guest memory.
            let head = ldr + 0x0c;
            ctx.memory.write::<u32>(head + 4, 0xffff_fff0);
            assert!(super::ldr::add(&mut ctx.memory, &heap, ldr, &m).is_none());
            assert_eq!(r32(&ctx, head), e);
            assert_eq!(r32(&ctx, head + 4), 0xffff_fff0);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
