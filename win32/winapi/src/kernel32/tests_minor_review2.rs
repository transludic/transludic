//! The high review of k32minor-fixes bbad2084 (traces/review-verdicts/k32minor-fixes in
//! deusex-web), bugs 1-8. Each test fails on bbad2084; expected values from Wine 12.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, *b);
    }
}

/// A fresh C: root of the test's own (the host's current directory before kernel32 starts).
fn own_dir(tag: &str) -> std::path::PathBuf {
    super::test_tmpdir::fresh_dir(&format!("winapi-k32minor-r2-{tag}"))
}

// provenance: clean (expected values: Wine 12 server/thread.c check_wait gives a wait-all
// STATUS_WAIT_0 and end_wait adds STATUS_ABANDONED_WAIT_0 when any object was abandoned)
/// Bug 1: WaitForMultipleObjects(bWaitAll) with an abandoned mutex second is exactly
/// WAIT_ABANDONED_0 (0x80), not 0x80 + its index.
#[test]
fn wait_all_with_an_abandoned_mutex_is_0x80() {
    in_own_process(
        concat!(module_path!(), "::wait_all_with_an_abandoned_mutex_is_0x80"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let e = CreateEventA(&mut ctx, Ptr::new(0), true, true, Ptr::new(0));
            let m = CreateMutexA(&mut ctx, Ptr::new(0), true, Ptr::new(0));
            let owner = ctx.thread_id;
            thread_ended(crate::HANDLE::null(), owner, 0);
            ctx.thread_id = owner.wrapping_add(100);
            ctx.memory.write::<u32>(0x3000, e.to_raw());
            ctx.memory.write::<u32>(0x3004, m.to_raw());
            assert_eq!(
                WaitForMultipleObjects(&mut ctx, 2, Ptr::new(0x3000), true, 0),
                0x80
            );
        },
    );
}

// provenance: clean (expected values: Wine 12 server/thread.c queue_apc returns 0 for a
// TERMINATED thread; the queue_apc handler sets STATUS_UNSUCCESSFUL, ERROR_GEN_FAILURE)
/// Bug 2 (issue 1081): QueueUserAPC to a thread that has ended is 0 with ERROR_GEN_FAILURE (31).
#[test]
fn apc_to_an_ended_thread_is_refused() {
    in_own_process(
        concat!(module_path!(), "::apc_to_an_ended_thread_is_refused"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let h = lock().objects.add(Object::thread(77, false));
            thread_ended(h, 77, 0);
            set_last_error(0xdeadbeef);
            assert_eq!(
                QueueUserAPC(&mut ctx, crate::test_util::CALLBACK_1, h, crate::Uptr(5)),
                0
            );
            assert_eq!(last_error(), 31);
        },
    );
}

/// WritePrivateProfileStringA(app, key, string, file); NULL for a 0 address.
fn wpps(ctx: &mut runtime::Context, app: &[u8], key: Option<&[u8]>, val: Option<&[u8]>) -> bool {
    put_a(ctx, 0x2000, app);
    if let Some(k) = key {
        put_a(ctx, 0x2100, k);
    }
    if let Some(v) = val {
        put_a(ctx, 0x2200, v);
    }
    WritePrivateProfileStringA(
        ctx,
        0x2000,
        if key.is_some() { 0x2100 } else { 0 },
        if val.is_some() { 0x2200 } else { 0 },
        0x2300,
    )
}

// provenance: wine-data dlls/kernel32/tests/profile.c test_WritePrivateProfileString (expected
// file contents, ported)
/// Bug 3: the file test_WritePrivateProfileString builds up, byte for byte: no blank line
/// before a new section, and the deletions it checks.
#[test]
fn write_private_profile_string_file_data() {
    in_own_process(
        concat!(module_path!(), "::write_private_profile_string_file_data"),
        || {
            let mut ctx = context();
            let dir = own_dir("wpps");
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2300, b".\\wine.tmp\0");
            let file = dir.join("wine.tmp");
            let data = || String::from_utf8(std::fs::read(&file).unwrap()).unwrap();
            wpps(&mut ctx, b"App1\0", Some(b"key1\0"), Some(b"string1\0"));
            wpps(&mut ctx, b"App1\0", Some(b"key2\0"), Some(b"string2\0"));
            wpps(&mut ctx, b"App1\0", Some(b"key3\0"), Some(b"string3\0"));
            wpps(&mut ctx, b"App2\0", Some(b"key4\0"), Some(b"string4\0"));
            assert!(wpps(
                &mut ctx,
                b"App3\0",
                Some(b"key5\0"),
                Some(b"string5\0")
            ));
            assert_eq!(
                data(),
                "[App1]\r\nkey1=string1\r\nkey2=string2\r\nkey3=string3\r\n[App2]\r\nkey4=string4\r\n[App3]\r\nkey5=string5\r\n"
            );
            assert!(wpps(&mut ctx, b"App1\0", Some(b"key2\0"), None));
            assert!(wpps(&mut ctx, b"App1\0", Some(b"key2\0"), None));
            assert_eq!(
                data(),
                "[App1]\r\nkey1=string1\r\nkey3=string3\r\n[App2]\r\nkey4=string4\r\n[App3]\r\nkey5=string5\r\n"
            );
            assert!(wpps(&mut ctx, b"App1\0", None, Some(b"string1\0")));
            assert_eq!(
                data(),
                "[App2]\r\nkey4=string4\r\n[App3]\r\nkey5=string5\r\n"
            );
            assert!(wpps(&mut ctx, b"App2\0", None, None));
            assert_eq!(data(), "[App3]\r\nkey5=string5\r\n");
            assert!(wpps(&mut ctx, b"App3\0", Some(b"key5\0"), None));
            assert_eq!(data(), "[App3]\r\n");
            std::fs::remove_file(&file).unwrap();
            // An empty string: the key with no value.
            assert!(wpps(&mut ctx, b"App\0", Some(b"key\0"), Some(b"\0")));
            assert_eq!(data(), "[App]\r\nkey=\r\n");
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/profile.c test_WritePrivateProfileString (NULL
// lpAppName: FALSE, ERROR_FILE_NOT_FOUND, nothing written; "" lpFileName: ERROR_ACCESS_DENIED)
/// Bug 4: a NULL section with a key is FALSE with ERROR_FILE_NOT_FOUND; an empty file name is
/// ERROR_ACCESS_DENIED.
#[test]
fn null_section_is_file_not_found() {
    in_own_process(
        concat!(module_path!(), "::null_section_is_file_not_found"),
        || {
            let mut ctx = context();
            let dir = own_dir("nullapp");
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2100, b"key\0");
            put_a(&mut ctx, 0x2200, b"string\0");
            put_a(&mut ctx, 0x2300, b".\\none.tmp\0");
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(
                &mut ctx, 0, 0x2100, 0x2200, 0x2300
            ));
            assert_eq!(last_error(), 2);
            assert!(!dir.join("none.tmp").exists());
            put_a(&mut ctx, 0x2000, b"App\0");
            put_a(&mut ctx, 0x2300, b"\0");
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(
                &mut ctx, 0x2000, 0x2100, 0x2200, 0x2300
            ));
            assert_eq!(last_error(), 5);
        },
    );
}

// provenance: clean (expected behaviour: Wine 12 dlls/kernel32/profile.c PROFILE_Load detects a
// UTF-8 BOM and PROFILE_Save writes the file back in the encoding it loaded)
/// Bug 5: a key set in a UTF-8 file with a BOM lands in its first section (not a duplicate one
/// appended), the BOM kept, and an ANSI value written as UTF-8 reads back.
#[test]
fn utf8_bom_profiles_are_edited_in_place() {
    in_own_process(
        concat!(module_path!(), "::utf8_bom_profiles_are_edited_in_place"),
        || {
            let mut ctx = context();
            let dir = own_dir("bom");
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let file = dir.join("bom.ini");
            std::fs::write(&file, b"\xef\xbb\xbf[S]\r\na=1\r\n").unwrap();
            put_a(&mut ctx, 0x2300, b".\\bom.ini\0");
            assert!(wpps(&mut ctx, b"S\0", Some(b"b\0"), Some(b"caf\xe9\0")));
            assert_eq!(
                std::fs::read(&file).unwrap(),
                "\u{feff}[S]\r\na=1\r\nb=café\r\n".as_bytes()
            );
            put_a(&mut ctx, 0x2000, b"S\0");
            put_a(&mut ctx, 0x2100, b"b\0");
            put_a(&mut ctx, 0x2400, b"\0");
            assert_eq!(
                GetPrivateProfileStringA(&mut ctx, 0x2000, 0x2100, 0x2400, 0x3000, 32, 0x2300),
                4
            );
            assert_eq!(ctx.memory.read_cstr(0x3000), b"caf\xe9");
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/memory.c LocalReAlloc 1203-1210:
// LMEM_DISCARDABLE is ERROR_INVALID_PARAMETER; without LMEM_MOVEABLE HEAP_REALLOC_IN_PLACE_ONLY,
// a failure ERROR_NOT_ENOUGH_MEMORY)
/// Bug 6 (issue 1133) and issue 1250: LocalReAlloc of a fixed block without LMEM_MOVEABLE never
/// moves it (a growth this heap can't make in place: NULL, ERROR_NOT_ENOUGH_MEMORY, the block
/// intact); with LMEM_MOVEABLE it may; LMEM_DISCARDABLE is ERROR_INVALID_PARAMETER.
#[test]
fn local_realloc_without_moveable_stays_in_place() {
    in_own_process(
        concat!(
            module_path!(),
            "::local_realloc_without_moveable_stays_in_place"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let p = LocalAlloc(&mut ctx, 0, 16);
            assert_ne!(p, 0);
            // Something after it, so it can't grow where it is.
            let q = LocalAlloc(&mut ctx, 0, 16);
            assert_ne!(q, 0);
            ctx.memory.write::<u32>(p, 0x1234_5678);
            set_last_error(0xdeadbeef);
            assert_eq!(LocalReAlloc(&mut ctx, p, 0x1000, 0), 0);
            assert_eq!(last_error(), 8);
            assert_eq!(ctx.memory.read::<u32>(p), 0x1234_5678);
            // A shrink stays where it is.
            assert_eq!(LocalReAlloc(&mut ctx, p, 8, 0), p);
            set_last_error(0xdeadbeef);
            assert_eq!(LocalReAlloc(&mut ctx, p, 8, 0x0F00), 0);
            assert_eq!(last_error(), 87);
            let moved = LocalReAlloc(&mut ctx, p, 0x1000, 2);
            assert_ne!(moved, 0);
            assert_eq!(ctx.memory.read::<u32>(moved), 0x1234_5678);
        },
    );
}

// provenance: clean (expected behaviour: Wine 12 dlls/ntdll/loader.c alloc_thread_tls allocates
// the TLS pointer array HEAP_ZERO_MEMORY)
/// Bug 7: a static TLS slot whose block is skipped reads NULL, never the heap's old bytes.
#[test]
fn skipped_static_tls_slots_are_null() {
    in_own_process(
        concat!(module_path!(), "::skipped_static_tls_slots_are_null"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let mut k = lock();
            // A freed block full of 0xAA, which the array reuses.
            let dirty = k.process_heap.try_alloc(&mut ctx.memory, 8).unwrap();
            ctx.memory.write::<u32>(dirty, 0xaaaa_aaaa);
            ctx.memory.write::<u32>(dirty + 4, 0xaaaa_aaaa);
            k.process_heap.free(&mut ctx.memory, dirty);
            for _ in 0..2 {
                k.static_tls.push(TlsTemplate {
                    start: 0x5000,
                    end: 0x4000, // malformed: skipped
                    zero_fill: 0,
                    callbacks: 0,
                    base: 0,
                    wide: false,
                });
            }
            k.alloc_static_tls(&mut ctx);
            drop(k);
            let array = teb_mut(&mut ctx).ThreadLocalStoragePointer;
            assert_ne!(array, 0);
            assert_eq!(ctx.memory.read::<u32>(array), 0);
            assert_eq!(ctx.memory.read::<u32>(array + 4), 0);
        },
    );
}

// provenance: wine-data dlls/kernel32/tests/profile.c test_WritePrivateProfileString
// ("Relative paths are relative to X:\\%WINDIR%": "win1.tmp" is <windir>\win1.tmp)
/// Bug 8: a bare file name is in the Windows directory for the writer and the readers alike, not
/// the current directory; a name with a separator stays relative to the current directory.
#[test]
fn bare_profile_names_are_in_the_windows_directory() {
    in_own_process(
        concat!(
            module_path!(),
            "::bare_profile_names_are_in_the_windows_directory"
        ),
        || {
            let mut ctx = context();
            let dir = own_dir("windir");
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            put_a(&mut ctx, 0x400, b"sub\0");
            assert!(SetCurrentDirectoryA(&mut ctx, Ptr::new(0x400)));
            put_a(&mut ctx, 0x2300, b"win1.tmp\0");
            assert!(wpps(&mut ctx, b"App\0", Some(b"key\0"), Some(b"string\0")));
            assert_eq!(
                std::fs::read(dir.join("WINDOWS").join("win1.tmp")).unwrap(),
                b"[App]\r\nkey=string\r\n"
            );
            assert!(!dir.join("sub").join("win1.tmp").exists());
            put_a(&mut ctx, 0x2000, b"App\0");
            put_a(&mut ctx, 0x2100, b"key\0");
            put_a(&mut ctx, 0x2400, b"\0");
            assert_eq!(
                GetPrivateProfileStringA(&mut ctx, 0x2000, 0x2100, 0x2400, 0x3000, 32, 0x2300),
                6
            );
            // A missing bare-named file: ERROR_FILE_NOT_FOUND (the Windows directory exists).
            put_a(&mut ctx, 0x2300, b"absent.ini\0");
            set_last_error(0xdeadbeef);
            assert_eq!(
                GetPrivateProfileIntA(&mut ctx, 0x2000, 0x2100, 7, 0x2300),
                7
            );
            assert_eq!(last_error(), 2);
            // ".\name" is the current directory's.
            std::fs::write(dir.join("sub").join("here.ini"), b"[App]\r\nkey=cwd\r\n").unwrap();
            put_a(&mut ctx, 0x2300, b".\\here.ini\0");
            assert_eq!(
                GetPrivateProfileStringA(&mut ctx, 0x2000, 0x2100, 0x2400, 0x3000, 32, 0x2300),
                3
            );
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/memory.c LocalReAlloc 1225: an
// unlocked moveable block reallocates freely, a locked one only in place without
// LMEM_MOVEABLE)
/// Review 2 of k32minor, bug 1: GlobalAlloc(GHND) then GlobalReAlloc to grow it without
/// GMEM_MOVEABLE succeeds (the block moves); while it is locked it stays in place (NULL, error
/// 8); LocalAlloc(LHND) the same.
#[test]
fn moveable_blocks_move_unless_locked() {
    in_own_process(
        concat!(module_path!(), "::moveable_blocks_move_unless_locked"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let ghnd = super::GMEM::MOVEABLE | super::GMEM::ZEROINIT;
            let h = GlobalAlloc(&mut ctx, ghnd, 16);
            let _after = GlobalAlloc(&mut ctx, super::GMEM::empty(), 16);
            // GlobalLock gives the block, not the handle (Wine heap.c 1452-1454).
            let p = GlobalLock(&mut ctx, h);
            assert_ne!(p, 0);
            assert_ne!(p, h);
            set_last_error(0xdeadbeef);
            assert_eq!(GlobalReAlloc(&mut ctx, h, 0x1000, super::GMEM::ZEROINIT), 0);
            assert_eq!(last_error(), 8);
            assert!(!GlobalUnlock(&mut ctx, h)); // unlocked now
            // The block moves; the handle stays (Wine LocalReAlloc: the same entry).
            let moved = GlobalReAlloc(&mut ctx, h, 0x1000, super::GMEM::ZEROINIT);
            assert_eq!(moved, h);
            // A shrink keeps the handle; the lock count ends GlobalUnlock's loop.
            assert_eq!(
                GlobalReAlloc(&mut ctx, moved, 8, super::GMEM::empty()),
                moved
            );
            assert_ne!(GlobalLock(&mut ctx, moved), 0);
            assert!(!GlobalUnlock(&mut ctx, moved));
            let l = LocalAlloc(&mut ctx, 0x42, 16); // LHND
            let _after = LocalAlloc(&mut ctx, 0, 16);
            assert_ne!(LocalReAlloc(&mut ctx, l, 0x1000, 0x40), 0);
        },
    );
}

// provenance: clean (expected behaviour: Wine 12 dlls/kernel32/profile.c PROFILE_Open: a NULL
// file name is win.ini)
/// Review 2 of k32minor, bug 2: GetPrivateProfileIntA with a NULL file name reads win.ini (the
/// default here: there is none), never the null page.
#[test]
fn profile_int_null_file_is_win_ini() {
    in_own_process(
        concat!(module_path!(), "::profile_int_null_file_is_win_ini"),
        || {
            let mut ctx = context();
            own_dir("intnull");
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2000, b"S\0");
            put_a(&mut ctx, 0x2100, b"K\0");
            set_last_error(0xdeadbeef);
            assert_eq!(GetPrivateProfileIntA(&mut ctx, 0x2000, 0x2100, 7, 0), 7);
            assert_eq!(last_error(), 0);
        },
    );
}

// provenance: wine-informed dlls/kernel32/profile.c WritePrivateProfileStringW 1693-1697
// (PROFILE_Open's errors come before the NULL section's ERROR_FILE_NOT_FOUND)
/// Review 2 of k32minor, nit: PROFILE_Open's errors come before the NULL section's.
#[test]
fn profile_open_errors_before_null_section() {
    in_own_process(
        concat!(module_path!(), "::profile_open_errors_before_null_section"),
        || {
            let mut ctx = context();
            own_dir("openfirst");
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2100, b"key\0");
            put_a(&mut ctx, 0x2200, b"string\0");
            put_a(&mut ctx, 0x2300, b"\0");
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(
                &mut ctx, 0, 0x2100, 0x2200, 0x2300
            ));
            assert_eq!(last_error(), 5);
            put_a(&mut ctx, 0x2300, b".\\nodir\\x.ini\0");
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(
                &mut ctx, 0, 0x2100, 0x2200, 0x2300
            ));
            assert_eq!(last_error(), 3);
        },
    );
}

// Wine: kernel32 tests heap.c 1534-1543 (GlobalUnlock) and 2299-2308 (LocalUnlock): expected
// values ported
/// Review 4 of k32minor, bug 2: unlocking a moveable block to a count of 0 is FALSE with
/// NO_ERROR; unlocking it again is FALSE with ERROR_NOT_LOCKED. Bug 1: a growth that moves an
/// unlocked moveable block leaves no ERROR_NOT_ENOUGH_MEMORY behind (no in-place try first).
#[test]
fn moveable_unlock_errors_and_growth() {
    in_own_process(
        concat!(module_path!(), "::moveable_unlock_errors_and_growth"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let h = GlobalAlloc(&mut ctx, super::GMEM::MOVEABLE, 16);
            assert_ne!(h, 0);
            let p = GlobalLock(&mut ctx, h);
            assert_ne!(p, 0);
            assert_eq!(GlobalLock(&mut ctx, h), p);
            assert!(GlobalUnlock(&mut ctx, h));
            set_last_error(0xdeadbeef);
            assert!(!GlobalUnlock(&mut ctx, h));
            assert_eq!(last_error(), 0);
            set_last_error(0xdeadbeef);
            assert!(!GlobalUnlock(&mut ctx, h));
            assert_eq!(last_error(), 158);
            let l = LocalAlloc(&mut ctx, 0x2, 16); // LMEM_MOVEABLE
            assert_ne!(l, 0);
            assert_ne!(LocalLock(&mut ctx, l), 0);
            set_last_error(0xdeadbeef);
            assert!(!LocalUnlock(&mut ctx, l));
            assert_eq!(last_error(), 0);
            set_last_error(0xdeadbeef);
            assert!(!LocalUnlock(&mut ctx, l));
            assert_eq!(last_error(), 158);
            // A growth past the next block: moved, and the last error untouched.
            let g = GlobalAlloc(&mut ctx, super::GMEM::MOVEABLE, 16);
            let _after = GlobalAlloc(&mut ctx, super::GMEM::empty(), 16);
            set_last_error(0xdeadbeef);
            let moved = GlobalReAlloc(&mut ctx, g, 0x1000, super::GMEM::empty());
            assert_eq!(moved, g);
            assert_eq!(last_error(), 0xdeadbeef);
        },
    );
}
