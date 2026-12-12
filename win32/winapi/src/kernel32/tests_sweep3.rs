//! Round 2 of the review of k32sweep-fixes (7f4899d9, traces/review-verdicts/k32sweep-fixes in
//! deusex-web): RegSetValueEx's faked! is soft, Windows-1252's undefined bytes round-trip,
//! names fold per UTF-16 unit as RtlUpcaseUnicodeChar, W names are read bounds-safe after the
//! checks, a failed RegCreateKeyEx leaves *phkResult NULL, and RegQueryValueExA best-fits.

use crate::advapi32::*;
// Guest buffers above 64 KB: advapi32 refuses data pointers in the first 64 KB (ERROR_NOACCESS,
// as Wine).
use crate::test_util::{context_with, in_own_process};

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

/// HKCU\<sub> created through RegCreateKeyExW: its handle.
fn create_w(ctx: &mut runtime::Context, sub: &str) -> u32 {
    put_w(ctx, 0x1_2000, sub);
    assert_eq!(
        RegCreateKeyExW(ctx, HKCU, 0x1_2000, 0, 0, 0, 0, 0, 0x1_2100, 0),
        0
    );
    ctx.memory.read::<u32>(0x1_2100)
}

/// RegQueryValueExW of `name`: its error code.
fn query_w(ctx: &mut runtime::Context, key: u32, name: &str) -> u32 {
    put_w(ctx, 0x1_5000, name);
    ctx.memory.write::<u32>(0x1_5400, 64);
    RegQueryValueExW(ctx, key, 0x1_5000, 0, 0x1_5404, 0x1_6000, 0x1_5400)
}

/// RegQueryValueExA of `name` (ANSI) into 0x1_6000: (error, *count).
fn query_a(ctx: &mut runtime::Context, key: u32, name: &[u8]) -> (u32, u32) {
    put(ctx, 0x1_5000, name);
    put(ctx, 0x1_5000 + name.len() as u32, b"\0");
    ctx.memory.write::<u32>(0x1_5400, 64);
    let r = RegQueryValueExA(ctx, key, 0x1_5000, 0, 0x1_5404, 0x1_6000, 0x1_5400);
    (r, ctx.memory.read(0x1_5400))
}

// provenance: clean (expected behaviour: RegSetValueEx's value reads back within the run as on
// Windows; only its persistence is missing, a soft difference)
/// Finding 1: RegSetValueExW's faked! is the soft "differs" kind (a strict run goes on).
#[test]
fn set_value_faked_is_soft() {
    in_own_process(concat!(module_path!(), "::set_value_faked_is_soft"), || {
        let mut ctx = context_with(0x4_0000);
        let key = create_w(&mut ctx, "Software\\Sweep3\\Soft");
        put_w(&mut ctx, 0x1_2200, "V");
        let n = put_w(&mut ctx, 0x1_2300, "x");
        assert_eq!(
            RegSetValueExW(&mut ctx, key, 0x1_2200, 0, 1, 0x1_2300, n),
            0
        );
        let kinds: Vec<&str> = crate::faked::snapshot()
            .iter()
            .filter(|(_, _, what, n)| what.starts_with("RegSetValueEx") && *n > 0)
            .map(|(kind, ..)| *kind)
            .collect();
        assert_eq!(kinds, ["differs"]);
    });
}

// provenance: clean (expected values: Windows' c_1252 table maps the five undefined bytes 0x81,
// 0x8D, 0x8F, 0x90, 0x9D to U+0081... and back; Wine's nls/c_1252.nls the same)
/// Finding 2: a REG_SZ set through A with Windows-1252's undefined bytes reads back through A
/// as the same bytes, not '?'.
#[test]
fn undefined_cp1252_bytes_round_trip() {
    in_own_process(
        concat!(module_path!(), "::undefined_cp1252_bytes_round_trip"),
        || {
            let mut ctx = context_with(0x4_0000);
            let key = create_w(&mut ctx, "Software\\Sweep3\\Bytes");
            put(&mut ctx, 0x1_2200, b"V\0");
            put(&mut ctx, 0x1_2300, b"\x81\x8d\x8f\x90\x9d\0");
            assert_eq!(
                RegSetValueExA(&mut ctx, key, 0x1_2200, 0, 1, 0x1_2300, 6),
                0
            );
            assert_eq!(query_a(&mut ctx, key, b"V"), (0, 6));
            assert_eq!(read_bytes(&ctx, 0x1_6000, 6), b"\x81\x8d\x8f\x90\x9d\0");
        },
    );
}

// provenance: wine-data nls/l_intl.nls (RtlUpcaseUnicodeChar's table: U+212A KELVIN SIGN,
// U+03C2 final sigma and U+0131 dotless i upcase to themselves)
/// Finding 3 (review 3): "\u{212a}ey" isn't the value "key", "\u{3c2}" isn't "\u{3a3}", and
/// "\u{131}" isn't "I" (each upcases to itself in Windows' table); "key" is "KEY".
#[test]
fn names_fold_per_unit_upcase() {
    in_own_process(
        concat!(module_path!(), "::names_fold_per_unit_upcase"),
        || {
            let mut ctx = context_with(0x4_0000);
            let key = create_w(&mut ctx, "Software\\Sweep3\\Fold");
            for name in ["key", "\u{3a3}", "I"] {
                put_w(&mut ctx, 0x1_2200, name);
                let n = put_w(&mut ctx, 0x1_2300, "x");
                assert_eq!(
                    RegSetValueExW(&mut ctx, key, 0x1_2200, 0, 1, 0x1_2300, n),
                    0
                );
            }
            assert_eq!(query_w(&mut ctx, key, "KEY"), 0);
            assert_eq!(query_w(&mut ctx, key, "\u{212a}ey"), 2);
            assert_eq!(query_w(&mut ctx, key, "\u{3c2}"), 2);
            assert_eq!(query_w(&mut ctx, key, "\u{131}"), 2);
            assert_eq!(query_w(&mut ctx, key, "i"), 0);
        },
    );
}

// provenance: clean (expected behaviour: a bad pointer must not stop the host; Wine's NtOpenKey
// reads the name under its exception handler)
/// Finding 4: RegOpenKeyExW with a name running to the end of guest memory doesn't panic.
#[test]
fn open_w_name_at_the_end_of_memory() {
    in_own_process(
        concat!(module_path!(), "::open_w_name_at_the_end_of_memory"),
        || {
            let mut ctx = context_with(0x4_0000);
            let end = ctx.memory.bytes.len() as u32;
            for a in (end - 8..end).step_by(2) {
                ctx.memory.write::<u16>(a, u16::from(b'A'));
            }
            // Only that nothing panics: Wine faults in RtlInitUnicodeString here (a deliberate
            // difference: the host must not stop), so its result isn't Wine's.
            let _ = RegOpenKeyExW(&mut ctx, HKCU, end - 8, 0, 0x2_0019, 0x1_2100);
        },
    );
}

// provenance: clean (expected values: Wine dlls/ntdll/unix/registry.c NtCreateKey sets *key to
// 0 before the server's handle check)
/// Nit (a): RegCreateKeyExW on an invalid key is ERROR_INVALID_HANDLE with *phkResult NULL.
#[test]
fn create_on_a_bad_key_clears_the_result() {
    in_own_process(
        concat!(module_path!(), "::create_on_a_bad_key_clears_the_result"),
        || {
            let mut ctx = context_with(0x4_0000);
            put_w(&mut ctx, 0x1_2000, "Sub");
            ctx.memory.write::<u32>(0x1_2100, 0xdead_beef);
            assert_eq!(
                RegCreateKeyExW(&mut ctx, 0x1234, 0x1_2000, 0, 0, 0, 0, 0, 0x1_2100, 0),
                6
            );
            assert_eq!(ctx.memory.read::<u32>(0x1_2100), 0);
            // A NULL key: ERROR_INVALID_HANDLE before anything is stored.
            ctx.memory.write::<u32>(0x1_2100, 0xdead_beef);
            assert_eq!(
                RegCreateKeyExW(&mut ctx, 0, 0x1_2000, 0, 0, 0, 0, 0, 0x1_2100, 0),
                6
            );
            assert_eq!(ctx.memory.read::<u32>(0x1_2100), 0xdead_beef);
        },
    );
}

// provenance: clean (expected values: Windows-1252's best-fit table (Microsoft's
// bestfit1252.txt; Wine 12 nls/c_1252.nls): U+0141 is 'L', U+017A is 'z'; U+00F3 is 0xF3)
/// Finding 5: RegQueryValueExA of W text "\u{141}\u{f3}d\u{17a}" is "L\xf3dz", not "?\xf3d?".
#[test]
fn query_a_best_fits() {
    in_own_process(concat!(module_path!(), "::query_a_best_fits"), || {
        let mut ctx = context_with(0x4_0000);
        let key = create_w(&mut ctx, "Software\\Sweep3\\BestFit");
        put_w(&mut ctx, 0x1_2200, "City");
        let n = put_w(&mut ctx, 0x1_2300, "\u{141}\u{f3}d\u{17a}");
        assert_eq!(
            RegSetValueExW(&mut ctx, key, 0x1_2200, 0, 1, 0x1_2300, n),
            0
        );
        assert_eq!(query_a(&mut ctx, key, b"City"), (0, 5));
        assert_eq!(read_bytes(&ctx, 0x1_6000, 5), b"L\xf3dz\0");
    });
}
