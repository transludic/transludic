//! LoadLibrary of a DLL file with imports and TLS but no code: kernel32 tests loader.c
//! test_import_resolution case 0 (2417-2430) writes one (imports CreateEventA from kernel32 by
//! name, a TLS directory whose AddressOfIndex the loader fills, base relocations, no entry
//! point) and loads it. Windows binds the import to GetProcAddress's answer, gives the DLL a TLS
//! slot (index < 32, written as a DWORD) holding a copy of its TLS data in the thread's
//! ThreadLocalStoragePointer array, and marks its LdrData entry TlsIndex -1 (check_tls_index).
//! SetFilePointer, which writes the file, waits on check 2419.
// provenance: wine-data dlls/kernel32/tests/loader.c test_import_resolution (layout and test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::in_own_process;

use super::tests_load_file::{dll_image, set32, setup};

/// struct imports of loader.c (i386 layout) at RVA 0x1000, the section's start.
const DATA: u32 = 0x1000;
const DESCR: u32 = 0; // IMAGE_IMPORT_DESCRIPTOR descr[2]
const ORIGINAL_THUNKS: u32 = 40;
const THUNKS: u32 = 48;
const MODULE: u32 = 56; // char module[16]
const FUNCTION: u32 = 72; // { WORD hint; char name[32]; }
const TLS: u32 = 108; // IMAGE_TLS_DIRECTORY32
const TLS_DATA: u32 = 140; // char tls_data[16]
const TLS_INDEX: u32 = 156; // SHORT tls_index, tls_index_hi
const REL: u32 = 244; // IMAGE_BASE_RELOCATION + USHORT type_off[32]
const SIZE: u32 = 316;
const IMAGE_BASE: u32 = 0x1000_0000;

/// loader.c's image for test 0: imports, TLS and relocations; .text holds initialized data,
/// read/write, no execute; DYNAMIC_BASE; no entry point.
fn import_image() -> Vec<u8> {
    let mut f = dll_image();
    let oh = 0x40 + 24;
    let sh = oh + 0xe0;
    let raw = 0x1000usize; // the section's data in the file
    set32(&mut f, sh + 16, SIZE); // SizeOfRawData
    set32(&mut f, sh + 20, raw as u32); // PointerToRawData
    set32(&mut f, sh + 8, SIZE); // VirtualSize
    set32(&mut f, sh + 36, 0xc000_0040); // INITIALIZED_DATA | MEM_READ | MEM_WRITE
    set32(&mut f, oh + 92, 16); // NumberOfRvaAndSizes
    let dir = |f: &mut Vec<u8>, i: usize, rva: u32, size: u32| {
        set32(f, oh + 96 + 8 * i, rva);
        set32(f, oh + 100 + 8 * i, size);
    };
    dir(&mut f, 1, DATA + DESCR, 40);
    dir(&mut f, 9, DATA + TLS, 24);
    let at = |off: u32| raw + off as usize;
    set32(&mut f, at(DESCR), DATA + ORIGINAL_THUNKS); // OriginalFirstThunk
    set32(&mut f, at(DESCR + 12), DATA + MODULE); // Name
    set32(&mut f, at(DESCR + 16), DATA + THUNKS); // FirstThunk
    put(&mut f, at(MODULE), b"kernel32.dll");
    put(&mut f, at(FUNCTION) + 2, b"CreateEventA");
    set32(&mut f, at(ORIGINAL_THUNKS), DATA + FUNCTION);
    set32(&mut f, at(THUNKS), 0xdead_beef);
    set32(&mut f, at(TLS), IMAGE_BASE + DATA + TLS_DATA); // StartAddressOfRawData
    set32(&mut f, at(TLS + 4), IMAGE_BASE + DATA + TLS_DATA + 16); // EndAddressOfRawData
    set32(&mut f, at(TLS + 8), IMAGE_BASE + DATA + TLS_INDEX); // AddressOfIndex
    put(&mut f, at(TLS_DATA), b"hello world");
    set32(&mut f, at(TLS_INDEX), 9999 | 9999 << 16);
    // Relocations of the three TLS addresses (HIGHLOW), padded to an even count.
    set32(&mut f, at(REL), DATA); // VirtualAddress
    set32(&mut f, at(REL + 4), 8 + 4 * 2); // SizeOfBlock
    for (i, field) in [TLS, TLS + 4, TLS + 8].into_iter().enumerate() {
        let e = (3u16 << 12 | field as u16).to_le_bytes();
        put(&mut f, at(REL + 8) + 2 * i, &e);
    }
    dir(&mut f, 5, DATA + REL, 16);
    f
}

/// Writes `bytes` at `at` in the image file.
/// How many times the faked! line containing `what` was hit.
fn faked_count(what: &str) -> u64 {
    crate::faked::snapshot()
        .iter()
        .filter(|(_, _, w, _)| w.contains(what))
        .map(|(_, _, _, n)| n)
        .sum()
}

fn put(f: &mut [u8], at: usize, bytes: &[u8]) {
    for (d, s) in f.iter_mut().skip(at).zip(bytes) {
        *d = *s;
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(addr.wrapping_add(2 * i as u32), u);
    }
}

/// A thread (TEB at `teb`, no TLS array yet: the program had no static TLS), LdrData at `ldr`.
fn thread_and_loader(ctx: &mut runtime::Context, teb: u32, ldr: u32) {
    let mut state = lock();
    state.process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    assert!(super::ldr::init(&mut ctx.memory, ldr));
    state.ldr_data = ldr;
    state.tebs.push(teb);
    ctx.cpu.regs.fs_base = teb;
}

/// The TlsIndex of the LdrData entry for `base`.
fn ldr_tls_index(ctx: &runtime::Context, ldr: u32, base: u32) -> Option<u16> {
    let head = ldr + 0x0c;
    let mut link = ctx.memory.read::<u32>(head);
    for _ in 0..16 {
        if link == head {
            return None;
        }
        if ctx.memory.read::<u32>(link + 0x18) == base {
            return Some(ctx.memory.read::<u16>(link + 0x3a));
        }
        link = ctx.memory.read::<u32>(link);
    }
    None
}

/// loader.c 2418-2428: the load succeeds; the thunk is GetProcAddress(kernel32, CreateEventA);
/// tls_index < 32 with its high half 0; ThreadLocalStoragePointer[tls_index] is "hello world";
/// check_tls_index: TlsIndex -1. Here the image can't sit at its ImageBase (past the 4 MiB of
/// memory), so its relocations are applied too (the TLS addresses).
#[test]
fn dll_file_with_imports_and_tls_loads() {
    in_own_process(
        concat!(module_path!(), "::dll_file_with_imports_and_tls_loads"),
        || {
            let (mut ctx, dir) = setup("winapi-k32loadimports", import_image());
            let (teb, ldr) = (0x3000, 0x3800);
            thread_and_loader(&mut ctx, teb, ldr);
            register_export("kernel32.dll", "CreateEventA", 0x7777_1000);
            // (Names at 0x10000 or above: GetProcAddress takes a lower value for an ordinal.)
            put_a(&mut ctx, 0x3f_f000, b"kernel32.dll\0");
            put_a(&mut ctx, 0x3f_f020, b"CreateEventA\0");
            let k32 = GetModuleHandleA(&mut ctx, Ptr::new(0x3f_f000));
            let expect = GetProcAddress(&mut ctx, k32, Ptr::new(0x3f_f020));
            assert_ne!(expect, 0);

            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            set_last_error(0xdead_beef);
            let m = LoadLibraryW(&mut ctx, Ptr::new(0x1100));
            assert_ne!(m, 0, "failed to load err {}", last_error());
            let ptr = m + DATA;
            assert_eq!(ctx.memory.read::<u32>(ptr + THUNKS), expect, "thunk");
            let index = ctx.memory.read::<u16>(ptr + TLS_INDEX);
            assert!(index < 32, "wrong tls index {index}");
            assert_eq!(
                ctx.memory.read::<u16>(ptr + TLS_INDEX + 2),
                0,
                "tls_index_hi"
            );
            let array = ctx.memory.read::<u32>(teb + 0x2c);
            assert_ne!(array, 0, "ThreadLocalStoragePointer");
            let block = ctx.memory.read::<u32>(array + 4 * u32::from(index));
            assert_eq!(ctx.memory.read_str(block), "hello world");
            assert_eq!(ldr_tls_index(&ctx, ldr, m), Some(0xffff), "TlsIndex");
            assert!(FreeLibrary(&mut ctx, m));
            assert_eq!(ldr_tls_index(&ctx, ldr, m), None);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// The slot an unloaded DLL left is reused by the next (Wine alloc_tls_slot looks for a free
/// tls_dirs entry first), and a thread's TLS array keeps the other slots' blocks.
#[test]
fn tls_slot_is_reused_after_free_library() {
    in_own_process(
        concat!(module_path!(), "::tls_slot_is_reused_after_free_library"),
        || {
            let (mut ctx, dir) = setup("winapi-k32loadtlsreuse", import_image());
            let (teb, ldr) = (0x3000, 0x3800);
            thread_and_loader(&mut ctx, teb, ldr);
            register_export("kernel32.dll", "CreateEventA", 0x7777_1000);
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            let m = LoadLibraryW(&mut ctx, Ptr::new(0x1100));
            assert_ne!(m, 0, "failed to load err {}", last_error());
            let first = ctx.memory.read::<u16>(m + DATA + TLS_INDEX);
            assert!(FreeLibrary(&mut ctx, m));
            let m = LoadLibraryW(&mut ctx, Ptr::new(0x1100));
            assert_ne!(m, 0, "failed to load err {}", last_error());
            assert_eq!(ctx.memory.read::<u16>(m + DATA + TLS_INDEX), first);
            assert!(FreeLibrary(&mut ctx, m));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// An import whose export isn't there fails the load with ERROR_PROC_NOT_FOUND, and one from a
/// DLL that isn't loaded with ERROR_MOD_NOT_FOUND (Windows: STATUS_PROCEDURE_NOT_FOUND,
/// STATUS_DLL_NOT_FOUND; Wine: dlls/ntdll/loader.c import_dll); nothing stays loaded.
#[test]
fn unresolved_import_fails_the_load() {
    in_own_process(
        concat!(module_path!(), "::unresolved_import_fails_the_load"),
        || {
            let (mut ctx, dir) = setup("winapi-k32loadnoproc", import_image());
            thread_and_loader(&mut ctx, 0x3000, 0x3800);
            register_export("kernel32.dll", "CloseHandle", 0x7777_1000);
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            set_last_error(0xdead_beef);
            assert_eq!(LoadLibraryW(&mut ctx, Ptr::new(0x1100)), 0);
            assert_eq!(last_error(), 127);
            assert_eq!(GetModuleHandleW(&mut ctx, Ptr::new(0x1100)), 0);

            let mut image = import_image();
            put(&mut image, 0x1000 + MODULE as usize, b"nothere1.dll");
            let file = dir.join("1").join("winetestdll.dll");
            host::fs::remove_file(&file).expect("delete");
            std::fs::write(&file, image).expect("rewrite");
            set_last_error(0xdead_beef);
            assert_eq!(LoadLibraryW(&mut ctx, Ptr::new(0x1100)), 0);
            assert_eq!(last_error(), 126);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr.wrapping_add(i as u32), *b);
    }
}

/// An image with imports and an executable section is still refused (its code would run
/// untranslated), as is one with an entry point: ERROR_MOD_NOT_FOUND, faked "LoadLibrary of a
/// DLL file with code (an entry point or imports) found at run time".
#[test]
fn dll_file_with_imports_and_code_is_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::dll_file_with_imports_and_code_is_refused"
        ),
        || {
            let mut image = import_image();
            set32(&mut image, 0x40 + 24 + 0xe0 + 36, 0xe000_0020); // CNT_CODE | MEM_EXECUTE | RW
            let (mut ctx, dir) = setup("winapi-k32loadimportcode", image);
            thread_and_loader(&mut ctx, 0x3000, 0x3800);
            register_export("kernel32.dll", "CreateEventA", 0x7777_1000);
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            assert_eq!(LoadLibraryW(&mut ctx, Ptr::new(0x1100)), 0);
            assert_eq!(last_error(), 126);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// loader.c 2462-2470 (test 2: no IMAGE_FILE_DLL): the image loads, but its imports stay
/// unresolved (thunk 0xdeadbeef) and it gets no TLS slot (tls_index 9999; check_tls_index:
/// TlsIndex 0).
#[test]
fn exe_image_loads_without_resolving() {
    in_own_process(
        concat!(module_path!(), "::exe_image_loads_without_resolving"),
        || {
            let mut image = import_image();
            // SizeOfOptionalHeader 0xe0; Characteristics EXECUTABLE_IMAGE | 32BIT_MACHINE (no DLL)
            set32(&mut image, 0x40 + 4 + 16, 0xe0 | 0x0102 << 16);
            let (mut ctx, dir) = setup("winapi-k32loadexeimage", image);
            let (teb, ldr) = (0x3000, 0x3800);
            thread_and_loader(&mut ctx, teb, ldr);
            register_export("kernel32.dll", "CreateEventA", 0x7777_1000);
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            let m = LoadLibraryW(&mut ctx, Ptr::new(0x1100));
            assert_ne!(m, 0, "failed to load err {}", last_error());
            assert_eq!(ctx.memory.read::<u32>(m + DATA + THUNKS), 0xdead_beef);
            assert_eq!(ctx.memory.read::<u16>(m + DATA + TLS_INDEX), 9999);
            assert_eq!(ldr_tls_index(&ctx, ldr, m), Some(0));
            assert!(FreeLibrary(&mut ctx, m));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Each of `images` loaded (CreateEventA registered) in turn as 1\winetestdll.dll, the file
/// rewritten between loads: (the module or 0, last error) of each.
fn load_crafted(name: &str, images: Vec<Vec<u8>>) -> Vec<(u32, u32)> {
    let mut images = images.into_iter();
    let (mut ctx, dir) = setup(name, images.next().expect("an image"));
    thread_and_loader(&mut ctx, 0x3000, 0x3800);
    register_export("kernel32.dll", "CreateEventA", 0x7777_1000);
    put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
    let mut results = Vec::new();
    loop {
        set_last_error(0xdead_beef);
        let m = LoadLibraryW(&mut ctx, Ptr::new(0x1100));
        results.push((m, last_error()));
        let Some(image) = images.next() else { break };
        let file = dir.join("1").join("winetestdll.dll");
        host::fs::remove_file(&file).expect("delete");
        std::fs::write(&file, image).expect("rewrite");
    }
    let _ = std::fs::remove_dir_all(&dir);
    results
}

/// Review of k32sfp-fixes d01925d5: an import table pointing outside the image (an IAT slot,
/// FirstThunk, or a hint/name entry) is never written or read there: ERROR_BAD_EXE_FORMAT.
#[test]
fn import_addresses_outside_the_image_are_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::import_addresses_outside_the_image_are_refused"
        ),
        || {
            let raw = 0x1000usize;
            let mut iat = import_image();
            set32(&mut iat, raw + (DESCR + 16) as usize, 0x8000); // FirstThunk past the image
            let mut name = import_image();
            set32(&mut name, raw + ORIGINAL_THUNKS as usize, 0x8000); // hint/name past it
            assert_eq!(
                load_crafted("winapi-k32loadimportout", vec![iat, name]),
                [(0, 193), (0, 193)]
            );
            // Windows would use the addresses: each refusal is logged faked.
            assert_eq!(faked_count("import tables point outside the image"), 2);
        },
    );
}

/// Review of k32sfp-fixes d01925d5: TLS addresses outside the image (AddressOfIndex, or a
/// callback list, here left unrelocated while the image moved) are refused
/// (ERROR_BAD_EXE_FORMAT), never written to or called through.
#[test]
fn tls_addresses_outside_the_image_are_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::tls_addresses_outside_the_image_are_refused"
        ),
        || {
            let raw = 0x1000usize;
            let mut index = import_image();
            set32(&mut index, raw + (TLS + 8) as usize, 0x3f_0000); // AddressOfIndex
            let mut callbacks = import_image();
            // AddressOfCallBacks at the ImageBase the image doesn't get (no relocation for it).
            let va = IMAGE_BASE + DATA + TLS_DATA;
            set32(&mut callbacks, raw + (TLS + 12) as usize, va);
            let mut data = import_image();
            // StartAddressOfRawData..End past the image (relocated, still outside).
            set32(&mut data, raw + TLS as usize, 0x3f_0000);
            set32(&mut data, raw + (TLS + 4) as usize, 0x3f_0010);
            assert_eq!(
                load_crafted("winapi-k32loadtlsout", vec![index, callbacks, data]),
                [(0, 193), (0, 193), (0, 193)]
            );
            assert_eq!(faked_count("TLS directory points outside the image"), 3);
        },
    );
}

/// The descriptor walk ends at a descriptor with no FirstThunk, even with a Name (Wine:
/// dlls/ntdll/loader.c fixup_imports): nothing is bound through it (here it would write its
/// thunk over the image's headers, RVA 0).
#[test]
fn import_walk_ends_without_first_thunk() {
    in_own_process(
        concat!(module_path!(), "::import_walk_ends_without_first_thunk"),
        || {
            let raw = 0x1000usize;
            let mut image = import_image();
            // A first descriptor with Name and OriginalFirstThunk but FirstThunk 0.
            set32(&mut image, raw + (DESCR + 16) as usize, 0);
            let (mut ctx, dir) = setup("winapi-k32loadnofirst", image);
            thread_and_loader(&mut ctx, 0x3000, 0x3800);
            register_export("kernel32.dll", "CreateEventA", 0x7777_1000);
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            let m = LoadLibraryW(&mut ctx, Ptr::new(0x1100));
            assert_ne!(m, 0, "failed to load err {}", last_error());
            assert_eq!(ctx.memory.read::<u16>(m), 0x5a4d, "headers overwritten");
            assert_eq!(ctx.memory.read::<u32>(m + DATA + THUNKS), 0xdead_beef);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A load refused while resolving (here a missing export, 127) doesn't refuse a later
/// LoadLibraryEx DONT_RESOLVE_DLL_REFERENCES of the same file, which resolves nothing; the
/// relocated image's headers carry the ImageBase it was mapped at (Wine: virtual.c
/// map_image_into_view).
#[test]
fn resolve_refusal_does_not_refuse_dont_resolve() {
    in_own_process(
        concat!(
            module_path!(),
            "::resolve_refusal_does_not_refuse_dont_resolve"
        ),
        || {
            let (mut ctx, dir) = setup("winapi-k32loadrefresolve", import_image());
            thread_and_loader(&mut ctx, 0x3000, 0x3800);
            register_export("kernel32.dll", "CloseHandle", 0x7777_1000);
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            assert_eq!(LoadLibraryW(&mut ctx, Ptr::new(0x1100)), 0);
            assert_eq!(last_error(), 127);
            let m = LoadLibraryExW(&mut ctx, Ptr::new(0x1100), 0, 1);
            assert_ne!(m, 0, "DONT_RESOLVE refused: err {}", last_error());
            assert_ne!(m, IMAGE_BASE);
            let nt = ctx.memory.read::<u32>(m + 0x3c);
            assert_eq!(ctx.memory.read::<u32>(m + nt + 52), m, "mapped ImageBase");
            assert!(FreeLibrary(&mut ctx, m));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A TLS directory with no data, no zero fill and an empty callback list still takes a slot
/// (Wine alloc_tls_slot: a callback list counts); its all-zero template mustn't read as a free
/// slot, or the next TLS DLL gets the same index (review round 2 of k32sfp-fixes a527410c).
#[test]
fn empty_tls_template_keeps_its_slot() {
    in_own_process(
        concat!(module_path!(), "::empty_tls_template_keeps_its_slot"),
        || {
            let raw = 0x1000usize;
            let mut empty = import_image();
            set32(&mut empty, raw + TLS as usize, 0); // StartAddressOfRawData
            set32(&mut empty, raw + (TLS + 4) as usize, 0); // EndAddressOfRawData
            // AddressOfCallBacks: a list holding only its terminator (relocated, in place of
            // the padding entry).
            set32(
                &mut empty,
                raw + (TLS + 12) as usize,
                IMAGE_BASE + DATA + TLS_DATA + 12,
            );
            let e = (3u16 << 12 | (TLS + 12) as u16).to_le_bytes();
            put(&mut empty, raw + (REL + 8) as usize + 6, &e);
            // Start and End stay 0: their relocations become padding (ABSOLUTE).
            put(&mut empty, raw + (REL + 8) as usize, &[0, 0, 0, 0]);
            let (mut ctx, dir) = setup("winapi-k32loademptytls", empty);
            std::fs::write(dir.join("1").join("second.dll"), import_image()).unwrap();
            thread_and_loader(&mut ctx, 0x3000, 0x3800);
            register_export("kernel32.dll", "CreateEventA", 0x7777_1000);
            put_w(&mut ctx, 0x1100, "1\\winetestdll.dll");
            put_w(&mut ctx, 0x1200, "1\\second.dll");
            let a = LoadLibraryW(&mut ctx, Ptr::new(0x1100));
            assert_ne!(a, 0, "failed to load err {}", last_error());
            let b = LoadLibraryW(&mut ctx, Ptr::new(0x1200));
            assert_ne!(b, 0, "failed to load err {}", last_error());
            let (ia, ib) = (
                ctx.memory.read::<u32>(a + DATA + TLS_INDEX),
                ctx.memory.read::<u32>(b + DATA + TLS_INDEX),
            );
            assert!(ia < 32 && ib < 32, "{ia} {ib}");
            assert_ne!(ia, ib, "two loaded DLLs share a TLS slot");
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
