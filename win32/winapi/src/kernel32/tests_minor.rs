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
            put_a(&mut ctx, 0x2000, b".\\game.ini\0");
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

// provenance: clean (expected values: Wine 12 dlls/kernelbase/locale.c NlsValidateLocale,
// LOCALE_CUSTOM_DEFAULT/UNSPECIFIED/UI_DEFAULT are the user (UI) locale)
/// GetLocaleInfoW of LOCALE_CUSTOM_DEFAULT (0xc00), LOCALE_CUSTOM_UNSPECIFIED (0x1000) and
/// LOCALE_CUSTOM_UI_DEFAULT (0x1400) answers as LOCALE_USER_DEFAULT does (issue 1131).
#[test]
fn custom_default_locales_are_the_user_locale() {
    let mut ctx = context();
    const LOCALE_SDECIMAL: u32 = 0x0e;
    let user = GetLocaleInfoW(&mut ctx, 0x400, LOCALE_SDECIMAL, 0x2000, 8);
    assert!(user > 0);
    let want: Vec<u16> = (0..user as u32)
        .map(|i| ctx.memory.read::<u16>(0x2000 + 2 * i))
        .collect();
    for lcid in [0xc00, 0x1000, 0x1400] {
        set_last_error(0xdeadbeef);
        let n = GetLocaleInfoW(&mut ctx, lcid, LOCALE_SDECIMAL, 0x3000, 8);
        assert_eq!(n, user, "{lcid:#x}: error {}", last_error());
        let got: Vec<u16> = (0..n as u32)
            .map(|i| ctx.memory.read::<u16>(0x3000 + 2 * i))
            .collect();
        assert_eq!(got, want);
    }
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/thread.c QueueUserAPC,
// GetExitCodeThread, ResumeThread, SuspendThread (set_ntstatus of STATUS_INVALID_HANDLE) and
// TlsAlloc (ERROR_NO_MORE_ITEMS once the slots are gone))
/// Failure paths set Wine's last error: a handle that isn't a thread is ERROR_INVALID_HANDLE for
/// QueueUserAPC, GetExitCodeThread, ResumeThread and SuspendThread; TlsAlloc out of slots is
/// TLS_OUT_OF_INDEXES with ERROR_NO_MORE_ITEMS (issue 1081).
#[test]
fn thread_failures_set_wines_errors() {
    in_own_process(
        concat!(module_path!(), "::thread_failures_set_wines_errors"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let bad = crate::HANDLE::from_raw(0x1234);
            set_last_error(0xdeadbeef);
            assert_eq!(QueueUserAPC(&mut ctx, 0x1000, bad, crate::Uptr(0)), 0);
            assert_eq!(last_error(), 6);
            set_last_error(0xdeadbeef);
            assert!(!GetExitCodeThread(&mut ctx, bad, Ptr::new(0x2000)));
            assert_eq!(last_error(), 6);
            set_last_error(0xdeadbeef);
            assert_eq!(ResumeThread(&mut ctx, bad), u32::MAX);
            assert_eq!(last_error(), 6);
            set_last_error(0xdeadbeef);
            assert_eq!(SuspendThread(&mut ctx, bad), u32::MAX);
            assert_eq!(last_error(), 6);
            while TlsAlloc(&mut ctx) != u32::MAX {}
            set_last_error(0xdeadbeef);
            assert_eq!(TlsAlloc(&mut ctx), u32::MAX);
            assert_eq!(last_error(), 259); // ERROR_NO_MORE_ITEMS
        },
    );
}

// provenance: clean (expected values: Wine 12 server/mutex.c, a mutex whose owner ends is
// abandoned: the next wait to own it returns STATUS_ABANDONED_WAIT_0, WAIT_ABANDONED)
/// A mutex whose owning thread ends without releasing it: the next thread's
/// WaitForSingleObject gets WAIT_ABANDONED (0x80) and owns it; a later wait doesn't (issue 1080).
#[test]
fn mutex_of_an_ended_thread_is_abandoned() {
    in_own_process(
        concat!(module_path!(), "::mutex_of_an_ended_thread_is_abandoned"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let m = CreateMutexA(&mut ctx, Ptr::new(0), true, Ptr::new(0));
            assert!(!m.is_null());
            let owner = ctx.thread_id;
            thread_ended(crate::HANDLE::null(), owner, 0);
            ctx.thread_id = owner.wrapping_add(100);
            assert_eq!(WaitForSingleObject(&mut ctx, m, 0), 0x80);
            assert!(ReleaseMutex(&mut ctx, m));
            assert_eq!(WaitForSingleObject(&mut ctx, m, 0), 0);
            assert!(ReleaseMutex(&mut ctx, m));
        },
    );
}

// provenance: clean (behaviour: a malformed TLS directory or a full heap must not stop the
// host; Windows' loader refuses such an image, this logs and leaves the block out)
/// Static TLS with a template whose end is before its start, or with no room in the heap: the
/// thread's setup goes on without panicking (issue 1082).
#[test]
fn malformed_static_tls_doesnt_panic() {
    in_own_process(
        concat!(module_path!(), "::malformed_static_tls_doesnt_panic"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let mut k = lock();
            k.static_tls.push(TlsTemplate {
                start: 0x5000,
                end: 0x4000,
                zero_fill: 0,
                callbacks: 0,
                base: 0,
                wide: false,
            });
            k.alloc_static_tls(&mut ctx);
            k.static_tls.clear();
            k.static_tls.push(TlsTemplate {
                start: 0x4000,
                end: 0x5000,
                zero_fill: 0xffff_0000,
                callbacks: 0,
                base: 0,
                wide: false,
            });
            k.alloc_static_tls(&mut ctx);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/virtual.c lstrcpyA/lstrcatA, a fault
// reading the source under __TRY is NULL with ERROR_INVALID_PARAMETER)
/// lstrcpyA/lstrcatA from a string with no terminator before the end of guest memory: NULL
/// with ERROR_INVALID_PARAMETER, not a host panic; lstrlenA of it doesn't panic (issue 1130).
#[test]
fn unterminated_strings_at_the_end_of_memory() {
    let mut ctx = context();
    let end = ctx.memory.bytes.len() as u32;
    for a in end - 4..end {
        ctx.memory.write::<u8>(a, b'x');
    }
    let src = end - 4;
    set_last_error(0xdeadbeef);
    assert_eq!(lstrcpyA(&mut ctx, Ptr::new(0x2000), Ptr::new(src)), 0);
    assert_eq!(last_error(), 87);
    put_a(&mut ctx, 0x2000, b"ab\0");
    set_last_error(0xdeadbeef);
    assert_eq!(lstrcatA(&mut ctx, Ptr::new(0x2000), Ptr::new(src)), 0);
    assert_eq!(last_error(), 87);
    assert_eq!(ctx.memory.read_cstr(end - 4), b"xxxx");
}

// provenance: clean (expected values: Wine 12 dlls/kernel32/profile.c WritePrivateProfileStringW
// and kernel32 tests profile.c: a written key reads back; a NULL string deletes the key, a NULL
// key the section; all-NULL (flush) is FALSE)
/// WritePrivateProfileStringA writes the .ini: a new file and section, a replaced value (its
/// leading spaces dropped), a deleted key and section; GetPrivateProfileStringA reads each back
/// (issue 1134).
#[test]
fn private_profile_writes_read_back() {
    in_own_process(
        concat!(module_path!(), "::private_profile_writes_read_back"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir =
                std::env::temp_dir().join(format!("winapi-k32minor-ini-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let (file, app, other, key, k2, val, def, out) = (
                0x2000u32, 0x2100, 0x2180, 0x2200, 0x2280, 0x2300, 0x2400, 0x3000,
            );
            put_a(&mut ctx, file, b".\\t.ini\0");
            put_a(&mut ctx, app, b"Game\0");
            put_a(&mut ctx, other, b"Other\0");
            put_a(&mut ctx, key, b"Level\0");
            put_a(&mut ctx, k2, b"Name\0");
            put_a(&mut ctx, def, b"none\0");
            let get = |ctx: &mut runtime::Context, app: u32, key: u32| {
                let n = GetPrivateProfileStringA(ctx, app, key, def, out, 64, file);
                ctx.memory
                    .read_str(out)
                    .to_string()
                    .chars()
                    .take(n as usize)
                    .collect::<String>()
            };
            put_a(&mut ctx, val, b"  3\0");
            assert!(WritePrivateProfileStringA(&mut ctx, app, key, val, file));
            assert_eq!(get(&mut ctx, app, key), "3");
            put_a(&mut ctx, val, b"Bob\0");
            assert!(WritePrivateProfileStringA(&mut ctx, app, k2, val, file));
            assert!(WritePrivateProfileStringA(&mut ctx, other, key, val, file));
            put_a(&mut ctx, val, b"7\0");
            assert!(WritePrivateProfileStringA(&mut ctx, app, key, val, file));
            assert_eq!(get(&mut ctx, app, key), "7");
            assert_eq!(get(&mut ctx, app, k2), "Bob");
            assert_eq!(get(&mut ctx, other, key), "Bob");
            assert!(WritePrivateProfileStringA(&mut ctx, app, key, 0, file));
            assert_eq!(get(&mut ctx, app, key), "none");
            assert_eq!(get(&mut ctx, app, k2), "Bob");
            assert!(WritePrivateProfileStringA(&mut ctx, app, 0, 0, file));
            assert_eq!(get(&mut ctx, app, k2), "none");
            assert_eq!(get(&mut ctx, other, key), "Bob");
            assert!(!WritePrivateProfileStringA(&mut ctx, 0, 0, 0, file));
            let text = std::fs::read_to_string(dir.join("t.ini")).unwrap();
            assert_eq!(text, "[Other]\r\nLevel=Bob\r\n");
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/sync.c OpenFileMappingW
// (NtOpenSection: a name that doesn't exist is STATUS_OBJECT_NAME_NOT_FOUND, ERROR_FILE_NOT_FOUND))
/// OpenFileMappingW finds a mapping this process made under that name; another name is NULL
/// with ERROR_FILE_NOT_FOUND (issue 1083).
#[test]
fn open_file_mapping_finds_named_mappings() {
    in_own_process(
        concat!(module_path!(), "::open_file_mapping_finds_named_mappings"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x80_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let name: Vec<u16> = "Local\\k32minor".encode_utf16().chain([0]).collect();
            for (i, u) in name.iter().enumerate() {
                ctx.memory.write::<u16>(0x2000 + 2 * i as u32, *u);
            }
            let m = CreateFileMappingW(
                &mut ctx,
                crate::HANDLE::invalid(),
                0,
                4, // PAGE_READWRITE
                0,
                0x1000,
                0x2000,
            );
            assert!(!m.is_null());
            let h = OpenFileMappingW(&mut ctx, 2, false, 0x2000);
            assert!(
                h != 0 && h != m.to_raw(),
                "a handle of its own (issue 3590)"
            );
            ctx.memory.write::<u16>(0x2000, b'X' as u16);
            set_last_error(0xdeadbeef);
            assert_eq!(OpenFileMappingW(&mut ctx, 2, false, 0x2000), 0);
            assert_eq!(last_error(), 2);
        },
    );
}
