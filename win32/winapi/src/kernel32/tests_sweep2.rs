//! The high review of k32sweep-fixes 9fc01041 (traces/review-verdicts/k32sweep-fixes in
//! deusex-web, issue 1225): the registry keeps text as UTF-16, the W functions follow Wine's
//! checks, A names go through the ANSI code page, and EnumResourceLanguagesA's error codes. Each
//! test fails on 9fc01041. Expected values from Wine (its tests or its implementation).

use super::*;
use crate::advapi32::*;
use crate::test_util::{CALLBACK_5, context_with, in_own_process};

const HKCU: u32 = 0x8000_0001;

fn put(ctx: &mut runtime::Context, addr: u32, bytes: &[u8]) {
    for (i, &b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

/// `s` as UTF-16 with its NUL at `addr`; its size in bytes with the NUL.
fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    let mut n = 0;
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
        n += 2;
    }
    n
}

fn read_bytes(ctx: &runtime::Context, addr: u32, n: u32) -> Vec<u8> {
    (0..n).map(|i| ctx.memory.read::<u8>(addr + i)).collect()
}

fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// HKCU\<sub> created through RegCreateKeyExW: its handle.
fn create_w(ctx: &mut runtime::Context, sub: &str) -> u32 {
    put_w(ctx, 0x2000, sub);
    assert_eq!(
        RegCreateKeyExW(ctx, HKCU, 0x2000, 0, 0, 0, 0, 0, 0x2100, 0),
        0
    );
    ctx.memory.read::<u32>(0x2100)
}

/// RegQueryValueExW of `name` into a `room`-byte buffer at 0x6000: (error, *type, *count).
fn query_w(ctx: &mut runtime::Context, key: u32, name: &str, room: u32) -> (u32, u32, u32) {
    put_w(ctx, 0x5000, name);
    ctx.memory.write::<u32>(0x5400, room);
    let r = RegQueryValueExW(ctx, key, 0x5000, 0, 0x5404, 0x6000, 0x5400);
    (r, ctx.memory.read(0x5404), ctx.memory.read(0x5400))
}

/// RegQueryValueExA of `name` (ANSI bytes) into a `room`-byte buffer at 0x6000.
fn query_a(ctx: &mut runtime::Context, key: u32, name: &[u8], room: u32) -> (u32, u32, u32) {
    put(ctx, 0x5000, name);
    put(ctx, 0x5000 + name.len() as u32, b"\0");
    ctx.memory.write::<u32>(0x5400, room);
    let r = RegQueryValueExA(ctx, key, 0x5000, 0, 0x5404, 0x6000, 0x5400);
    (r, ctx.memory.read(0x5404), ctx.memory.read(0x5400))
}

// provenance: clean (expected behaviour: Wine and Windows keep REG_SZ as UTF-16
// (NtSetValueKey of the W data); RegQueryValueExA converts with RtlUnicodeToMultiByteN, where a
// character Windows-1252 lacks is the default '?')
/// A W string outside Windows-1252 (Cyrillic) reads back through W unchanged, and through A as
/// '?' for each character.
#[test]
fn registry_w_text_outside_cp1252_round_trips() {
    in_own_process(
        concat!(
            module_path!(),
            "::registry_w_text_outside_cp1252_round_trips"
        ),
        || {
            let mut ctx = context_with(0x4_0000);
            let key = create_w(&mut ctx, "Software\\Sweep2\\Text");
            put_w(&mut ctx, 0x2200, "Greeting");
            let n = put_w(
                &mut ctx,
                0x1_2300,
                "\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}",
            );
            assert_eq!(RegSetValueExW(&mut ctx, key, 0x2200, 0, 1, 0x1_2300, n), 0);
            assert_eq!(query_w(&mut ctx, key, "Greeting", 64), (0, 1, n));
            assert_eq!(
                read_bytes(&ctx, 0x6000, n),
                wide("\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}\0")
            );
            assert_eq!(query_a(&mut ctx, key, b"Greeting", 64), (0, 1, 7));
            assert_eq!(read_bytes(&ctx, 0x6000, 7), b"??????\0");
        },
    );
}

// provenance: clean (expected values: Wine dlls/advapi32/tests/registry.c test_set_value:
// RegSetValueExW with an off-by-one size reads back the whole string with its NUL (W size
// sizeof(string1W), A size sizeof(string1A)), RegSetValueExA likewise; data = 1 is
// ERROR_NOACCESS for REG_SZ and REG_DWORD; NULL data with a count is ERROR_NOACCESS, without one
// ERROR_SUCCESS)
/// RegSetValueExW/A's Wine checks: a missing terminator is counted, a low or NULL data pointer
/// with a count is ERROR_NOACCESS.
#[test]
fn registry_set_value_wine_checks() {
    in_own_process(
        concat!(module_path!(), "::registry_set_value_wine_checks"),
        || {
            let mut ctx = context_with(0x4_0000);
            let key = create_w(&mut ctx, "Software\\Sweep2\\Set");
            put_w(&mut ctx, 0x2200, "CleanSingleString");
            let n = put_w(&mut ctx, 0x1_2300, "ThisNeverBreaks");
            assert_eq!(n, 32);
            assert_eq!(
                RegSetValueExW(&mut ctx, key, 0x2200, 0, 1, 0x1_2300, n - 2),
                0
            );
            assert_eq!(query_w(&mut ctx, key, "CleanSingleString", 64), (0, 1, 32));
            assert_eq!(query_a(&mut ctx, key, b"CleanSingleString", 64), (0, 1, 16));
            assert_eq!(read_bytes(&ctx, 0x6000, 16), b"ThisNeverBreaks\0");
            // The A function, one byte short.
            put(&mut ctx, 0x2400, b"ThisNeverBreaks\0");
            put(&mut ctx, 0x2480, b"CleanSingleString\0");
            assert_eq!(RegSetValueExA(&mut ctx, key, 0x2480, 0, 1, 0x2400, 15), 0);
            assert_eq!(query_w(&mut ctx, key, "CleanSingleString", 64), (0, 1, 32));
            assert_eq!(query_a(&mut ctx, key, b"CleanSingleString", 64), (0, 1, 16));
            // Bad data pointers.
            assert_eq!(RegSetValueExW(&mut ctx, key, 0x2200, 0, 1, 1, 1), 998);
            assert_eq!(RegSetValueExW(&mut ctx, key, 0x2200, 0, 4, 1, 1), 998);
            assert_eq!(RegSetValueExW(&mut ctx, key, 0, 0, 1, 0, 4), 998);
            assert_eq!(RegSetValueExW(&mut ctx, key, 0, 0, 4, 0, 4), 998);
            assert_eq!(RegSetValueExW(&mut ctx, key, 0, 0, 1, 0, 0), 0);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/registry.c RegQueryValueExW/A:
// text not ending in a NUL gets one where the buffer has room, not counted; Windows keeps an odd
// count as given)
/// A string stored without its NUL reads back with one appended when there is room (and none
/// when there isn't), through W and A; an odd REG_SZ count keeps its last byte.
#[test]
fn registry_query_appends_a_nul_and_keeps_odd_counts() {
    in_own_process(
        concat!(
            module_path!(),
            "::registry_query_appends_a_nul_and_keeps_odd_counts"
        ),
        || {
            let mut ctx = context_with(0x4_0000);
            let key = create_w(&mut ctx, "Software\\Sweep2\\Nul");
            put_w(&mut ctx, 0x2200, "Bare");
            // "abc" with a count of two characters: "ab", no NUL (the next WCHAR isn't 0).
            put_w(&mut ctx, 0x1_2300, "abc");
            assert_eq!(RegSetValueExW(&mut ctx, key, 0x2200, 0, 1, 0x1_2300, 4), 0);
            put(&mut ctx, 0x6000, &[0xff; 8]);
            assert_eq!(query_w(&mut ctx, key, "Bare", 64), (0, 1, 4));
            assert_eq!(
                read_bytes(&ctx, 0x6000, 8),
                [b'a', 0, b'b', 0, 0, 0, 0xff, 0xff]
            );
            put(&mut ctx, 0x6000, &[0xff; 8]);
            assert_eq!(query_w(&mut ctx, key, "Bare", 4), (0, 1, 4));
            assert_eq!(read_bytes(&ctx, 0x6000, 6), [b'a', 0, b'b', 0, 0xff, 0xff]);
            put(&mut ctx, 0x6000, &[0xff; 4]);
            assert_eq!(query_a(&mut ctx, key, b"Bare", 64), (0, 1, 2));
            assert_eq!(read_bytes(&ctx, 0x6000, 4), [b'a', b'b', 0, 0xff]);
            // An odd count: five bytes stored, five read back.
            put_w(&mut ctx, 0x2200, "Odd");
            assert_eq!(RegSetValueExW(&mut ctx, key, 0x2200, 0, 1, 0x1_2300, 5), 0);
            assert_eq!(query_w(&mut ctx, key, "Odd", 64).2, 5);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/registry.c RegOpenKeyExW (a
// NULL result pointer is ERROR_INVALID_PARAMETER) and RegCreateKeyExW (NULL result:
// ERROR_BADKEY; Reserved: ERROR_INVALID_PARAMETER, both before the key is made))
/// RegOpenKeyExW finds a key RegCreateKeyExA made, by a name that differs in case outside ASCII
/// and spelled in cp1252 on the A side ("\x80" is the euro sign); RegCreateKeyExW checks its
/// result pointer and Reserved first.
#[test]
fn registry_open_w_and_create_checks() {
    in_own_process(
        concat!(module_path!(), "::registry_open_w_and_create_checks"),
        || {
            let mut ctx = context_with(0x4_0000);
            put(&mut ctx, 0x2000, b"Software\\Sweep2\\\xc9t\xe9\x80\0");
            assert_eq!(
                RegCreateKeyExA(&mut ctx, HKCU, 0x2000, 0, 0, 0, 0, 0, 0x2100, 0),
                0
            );
            let a_key = ctx.memory.read::<u32>(0x2100);
            put(&mut ctx, 0x2200, b"\xc9t\xe9\0");
            put(&mut ctx, 0x2300, b"x\0");
            assert_eq!(RegSetValueExA(&mut ctx, a_key, 0x2200, 0, 1, 0x2300, 2), 0);
            put_w(&mut ctx, 0x2400, "software\\SWEEP2\\\u{e9}T\u{c9}\u{20ac}");
            assert_eq!(
                RegOpenKeyExW(&mut ctx, HKCU, 0x2400, 0, 0x2_0019, 0x2500),
                0
            );
            let w_key = ctx.memory.read::<u32>(0x2500);
            assert_ne!(w_key, 0);
            assert_eq!(query_w(&mut ctx, w_key, "\u{e9}T\u{c9}", 64), (0, 1, 4));
            assert_eq!(RegOpenKeyExW(&mut ctx, HKCU, 0x2400, 0, 0x2_0019, 0), 87);
            put_w(&mut ctx, 0x2600, "Software\\Sweep2\\Missing");
            assert_eq!(
                RegOpenKeyExW(&mut ctx, HKCU, 0x2600, 0, 0x2_0019, 0x2500),
                2
            );
            assert_eq!(ctx.memory.read::<u32>(0x2500), 0);
            // RegCreateKeyExW: no result pointer, then Reserved; neither makes the key.
            put_w(&mut ctx, 0x2600, "Software\\Sweep2\\NotMade");
            assert_eq!(
                RegCreateKeyExW(&mut ctx, HKCU, 0x2600, 0, 0, 0, 0, 0, 0, 0),
                1010
            );
            assert_eq!(
                RegCreateKeyExW(&mut ctx, HKCU, 0x2600, 1, 0, 0, 0, 0, 0x2700, 0),
                87
            );
            assert_eq!(
                RegOpenKeyExW(&mut ctx, HKCU, 0x2600, 0, 0x2_0019, 0x2500),
                2
            );
        },
    );
}

// provenance: clean (expected behaviour: Windows' registry holds Unicode text; THESEUS_REGISTRY
// is UTF-8 (its documented format), so "Café" reads back as U+00E9 through W and 0xE9 through A)
/// A THESEUS_REGISTRY string value with a non-ASCII character reads back right through both.
#[test]
fn registry_file_text_is_utf8() {
    in_own_process(
        concat!(module_path!(), "::registry_file_text_is_utf8"),
        || {
            let dir =
                std::env::temp_dir().join(format!("winapi-sweep2-reg-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join("registry.txt");
            std::fs::write(&file, "HKCU\\Software\\Utf\tName\tsz\tCaf\u{e9}\n").unwrap();
            // SAFETY: this child process runs only this test, on one thread, before the first read
            // of THESEUS_REGISTRY.
            unsafe { std::env::set_var("THESEUS_REGISTRY", &file) };
            let mut ctx = context_with(0x4_0000);
            put_w(&mut ctx, 0x2000, "Software\\Utf");
            assert_eq!(
                RegOpenKeyExW(&mut ctx, HKCU, 0x2000, 0, 0x2_0019, 0x2100),
                0
            );
            let key = ctx.memory.read::<u32>(0x2100);
            assert_eq!(query_w(&mut ctx, key, "Name", 64), (0, 1, 10));
            assert_eq!(read_bytes(&ctx, 0x6000, 10), wide("Caf\u{e9}\0"));
            assert_eq!(query_a(&mut ctx, key, b"Name", 64), (0, 1, 5));
            assert_eq!(read_bytes(&ctx, 0x6000, 5), b"Caf\xe9\0");
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/kernelbase/loader.c EnumResourceLanguagesExW:
// LdrFindResourceDirectory_U of a module without resources is STATUS_RESOURCE_DATA_NOT_FOUND
// (1812) before the names are read; get_res_nameW's "#<number>" above 0xFFFF is
// STATUS_INVALID_PARAMETER (87), and RtlUnicodeStringToInteger reads "#abc" as 0)
/// EnumResourceLanguagesA of a module without resources is 1812.
#[test]
fn enum_resource_languages_a_without_resources() {
    in_own_process(
        concat!(
            module_path!(),
            "::enum_resource_languages_a_without_resources"
        ),
        || {
            let mut ctx = context_with(0x4_0000);
            init_state(0x1_0000, 0..0);
            set_last_error(0);
            assert_eq!(EnumResourceLanguagesA(&mut ctx, 0, 16, 1, CALLBACK_5, 0), 0);
            assert_eq!(last_error(), 1812);
        },
    );
}

// provenance: clean (expected values: as above)
/// EnumResourceLanguagesA: "#70000" is 87; "#abc" is id 0, a name the directory doesn't have
/// (1814).
#[test]
fn enum_resource_languages_a_bad_numbers() {
    in_own_process(
        concat!(module_path!(), "::enum_resource_languages_a_bad_numbers"),
        || {
            let mut ctx = context_with(0x4_0000);
            // A directory: type 16, name 1, one language.
            const RSRC: u32 = 0x3_0000;
            let w32 = |ctx: &mut runtime::Context, off: u32, v: u32| {
                ctx.memory.write::<u32>(RSRC + off, v)
            };
            ctx.memory.write::<u16>(RSRC + 14, 1);
            w32(&mut ctx, 0x10, 16);
            w32(&mut ctx, 0x14, 0x8000_0018);
            ctx.memory.write::<u16>(RSRC + 0x18 + 14, 1);
            w32(&mut ctx, 0x28, 1);
            w32(&mut ctx, 0x2c, 0x8000_0030);
            ctx.memory.write::<u16>(RSRC + 0x30 + 14, 1);
            w32(&mut ctx, 0x40, 0x409);
            w32(&mut ctx, 0x44, 0x50);
            w32(&mut ctx, 0x50, 0x70);
            w32(&mut ctx, 0x54, 4);
            init_state(0x1_0000, RSRC..RSRC + 0x80);
            put(&mut ctx, 0x3_8000, b"#70000\0");
            set_last_error(0);
            assert_eq!(
                EnumResourceLanguagesA(&mut ctx, 0, 0x3_8000, 1, CALLBACK_5, 0),
                0
            );
            assert_eq!(last_error(), 87);
            put(&mut ctx, 0x3_8000, b"#abc\0");
            set_last_error(0);
            assert_eq!(
                EnumResourceLanguagesA(&mut ctx, 0, 16, 0x3_8000, CALLBACK_5, 0),
                0
            );
            assert_eq!(last_error(), 1814);
        },
    );
}
