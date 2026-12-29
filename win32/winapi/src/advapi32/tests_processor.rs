// SPDX-License-Identifier: Apache-2.0
//! HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0, the key Windows builds at every boot.
//! Sources of the expected values:
//! - the value's name ~MHz, asked for as ~mhz, ~Mhz and ~MHz, and KEY_READ: Prey's calls;
//! - the speed: the rate rdtsc counts at (cpu_info::mhz), 1000 with no program given;
//! - sizes, ERROR_MORE_DATA, a NULL data pointer: Microsoft's RegQueryValueExA page,
//!   learn.microsoft.com/en-us/windows/win32/api/winreg/nf-winreg-regqueryvalueexa;
//! - the vendor, family, model and stepping: what runtime's cpuid reports (leaves 0 and 1);
//! - the spelling of Identifier: tools/wineprobe/advapi32_processor.c, recorded on a 64-bit system
//!   ("Intel64"; "x86" for a 32-bit program is our choice);
//! - ProcessorNameString: our choice, as cpuid has no brand string to give.

use super::*;
use crate::test_util::{context, in_own_process};

const HKLM: u32 = 0x8000_0002;
const KEY_READ: u32 = 0x2_0019;
const CPU0: &str = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0";
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;

const NAME: u32 = 0x2000; // strings passed in
const OUT: u32 = 0x2400; // a key handle
const TYPE: u32 = 0x2404;
const SIZE: u32 = 0x2408;
const DATA: u32 = 0x2500;

/// What 32-bit cpuid reports: family 6 model 3 stepping 3, or with the x64 feature (programs
/// translated with tc --sse) family 15 model 2 stepping 9.
#[cfg(not(feature = "x64"))]
const IDENTIFIER: &str = "x86 Family 6 Model 3 Stepping 3";
#[cfg(feature = "x64")]
const IDENTIFIER: &str = "x86 Family 15 Model 2 Stepping 9";

fn put_a(ctx: &mut Context, s: &str) -> u32 {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    crate::guest::write_bytes(&mut ctx.memory, NAME, &b);
    NAME
}

fn put_w(ctx: &mut Context, s: &str) -> u32 {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, NAME, &b);
    NAME
}

fn open_a(ctx: &mut Context, root: u32, sub: &str) -> u32 {
    let p = put_a(ctx, sub);
    assert_eq!(RegOpenKeyExA(ctx, root, p, 0, KEY_READ, OUT), 0, "{sub}");
    ctx.memory.read::<u32>(OUT)
}

/// RegQueryValueExA (`wide` false) or W with room for `room` bytes: (result, type, size, data).
fn query(
    ctx: &mut Context,
    key: u32,
    name: &str,
    room: u32,
    wide: bool,
) -> (u32, u32, u32, Vec<u8>) {
    ctx.memory.write::<u32>(TYPE, 0xdead);
    ctx.memory.write::<u32>(SIZE, room);
    crate::guest::write_bytes(&mut ctx.memory, DATA, &[0xaa; 128]);
    let r = if wide {
        let p = put_w(ctx, name);
        RegQueryValueExW(ctx, key, p, 0, TYPE, DATA, SIZE)
    } else {
        let p = put_a(ctx, name);
        RegQueryValueExA(ctx, key, p, 0, TYPE, DATA, SIZE)
    };
    let size = ctx.memory.read::<u32>(SIZE);
    let data = crate::guest::bytes(&ctx.memory, DATA, size.min(128) as usize)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    (r, ctx.memory.read::<u32>(TYPE), size, data)
}

fn text_a(s: &str) -> Vec<u8> {
    s.bytes().chain([0]).collect()
}

fn text_w(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[test]
fn speed_by_every_spelling() {
    let mut ctx = context();
    let key = open_a(&mut ctx, HKLM, CPU0);
    for name in ["~mhz", "~Mhz", "~MHz"] {
        for wide in [false, true] {
            assert_eq!(
                query(&mut ctx, key, name, 4, wide),
                (
                    0,
                    REG_DWORD,
                    4,
                    crate::cpu_info::mhz().to_le_bytes().to_vec()
                ),
                "{name}, wide {wide}"
            );
        }
    }
    // The key's own name in any case, by the W function.
    let p = put_w(
        &mut ctx,
        "hardware\\Description\\SYSTEM\\centralprocessor\\0",
    );
    assert_eq!(RegOpenKeyExW(&mut ctx, HKLM, p, 0, KEY_READ, OUT), 0);
    let by_w = ctx.memory.read::<u32>(OUT);
    assert_eq!(query(&mut ctx, by_w, "~MHz", 4, true).0, 0);
    assert_eq!(RegCloseKey(&mut ctx, by_w), 0);
    assert_eq!(RegCloseKey(&mut ctx, key), 0);
}

#[test]
fn sizes_and_more_data() {
    let mut ctx = context();
    let key = open_a(&mut ctx, HKLM, CPU0);
    // A NULL data pointer: success, the size and the type.
    let p = put_a(&mut ctx, "~MHz");
    ctx.memory.write::<u32>(SIZE, 0);
    assert_eq!(RegQueryValueExA(&mut ctx, key, p, 0, TYPE, 0, SIZE), 0);
    assert_eq!(ctx.memory.read::<u32>(TYPE), REG_DWORD);
    assert_eq!(ctx.memory.read::<u32>(SIZE), 4);
    // Too small: ERROR_MORE_DATA (234) and the size needed.
    let (r, _, size, _) = query(&mut ctx, key, "~MHz", 2, false);
    assert_eq!((r, size), (234, 4));
    for (name, text) in [
        ("VendorIdentifier", "GenuineIntel".to_string()),
        ("Identifier", IDENTIFIER.to_string()),
        ("ProcessorNameString", format!("{IDENTIFIER}, GenuineIntel")),
    ] {
        for wide in [false, true] {
            let want = if wide { text_w(&text) } else { text_a(&text) };
            let n = want.len() as u32;
            assert_eq!(
                query(&mut ctx, key, name, 128, wide),
                (0, REG_SZ, n, want),
                "{name}, wide {wide}"
            );
            let (r, _, size, _) = query(&mut ctx, key, name, n.wrapping_sub(1), wide);
            assert_eq!((r, size), (234, n), "{name}, wide {wide}");
        }
    }
    assert_eq!(RegCloseKey(&mut ctx, key), 0);
}

#[test]
fn every_parent_opens_and_enumerates() {
    let mut ctx = context();
    for (parent, child) in [
        ("HARDWARE", "DESCRIPTION"),
        ("HARDWARE\\DESCRIPTION", "System"),
        ("HARDWARE\\DESCRIPTION\\System", "CentralProcessor"),
        ("HARDWARE\\DESCRIPTION\\System\\CentralProcessor", "0"),
    ] {
        let key = open_a(&mut ctx, HKLM, parent);
        assert_eq!(RegEnumKeyA(&mut ctx, key, 0, DATA, 64), 0, "{parent}");
        assert_eq!(ctx.memory.read_str(DATA), child, "{parent}");
        // ERROR_NO_MORE_ITEMS: nothing beside it.
        assert_eq!(RegEnumKeyA(&mut ctx, key, 1, DATA, 64), 259, "{parent}");
        assert_eq!(RegCloseKey(&mut ctx, key), 0);
    }
}

/// The first registry call of a run may be RegGetValue or RegCreateKeyEx: both find the
/// strings. A program's own values elsewhere are as before.
#[test]
fn first_call_get_value() {
    in_own_process(concat!(module_path!(), "::first_call_get_value"), || {
        let mut ctx = context();
        let (sub, val) = (0x2000, 0x2100);
        crate::guest::write_bytes(&mut ctx.memory, sub, &text_a(CPU0));
        crate::guest::write_bytes(&mut ctx.memory, val, &text_a("Identifier"));
        ctx.memory.write::<u32>(SIZE, 128);
        // RRF_RT_REG_SZ.
        assert_eq!(
            RegGetValueA(&mut ctx, HKLM, sub, val, 2, TYPE, DATA, SIZE),
            0
        );
        assert_eq!(ctx.memory.read_str(DATA), IDENTIFIER);
    });
}

#[test]
fn first_call_create() {
    in_own_process(concat!(module_path!(), "::first_call_create"), || {
        let mut ctx = context();
        let p = put_a(&mut ctx, CPU0);
        let disposition = 0x240c;
        assert_eq!(
            RegCreateKeyExA(&mut ctx, HKLM, p, 0, 0, 0, KEY_READ, 0, OUT, disposition),
            0
        );
        // REG_OPENED_EXISTING_KEY (include/winreg.h): the key was there.
        assert_eq!(ctx.memory.read::<u32>(disposition), 2);
        let key = ctx.memory.read::<u32>(OUT);
        assert_eq!(
            query(&mut ctx, key, "Identifier", 128, false).3,
            text_a(IDENTIFIER)
        );

        // HKLM\Software, where programs write, has no subkey of ours in it.
        let software = open_a(&mut ctx, HKLM, "Software");
        assert_eq!(RegEnumKeyA(&mut ctx, software, 0, DATA, 64), 259);
    });
}

/// The registry file (a game's catalog entry) comes before what the machine would report.
#[test]
fn a_value_of_the_registry_file_wins() {
    let path = std::env::temp_dir().join("theseus-tests-processor.reg");
    let text =
        format!("HKLM\\{CPU0}\t~MHz\tdword\t2000\nHKLM\\{CPU0}\tidentifier\tsz\tfrom the file\n");
    assert!(std::fs::write(&path, text).is_ok());
    let file = path.to_string_lossy().into_owned();
    crate::test_util::in_own_process_with_env(
        concat!(module_path!(), "::a_value_of_the_registry_file_wins"),
        &[("THESEUS_REGISTRY", &file)],
        || {
            let mut ctx = context();
            let key = open_a(&mut ctx, HKLM, CPU0);
            assert_eq!(
                query(&mut ctx, key, "~MHz", 4, false).3,
                2000u32.to_le_bytes().to_vec()
            );
            assert_eq!(
                query(&mut ctx, key, "Identifier", 128, false).3,
                text_a("from the file")
            );
            // What the file doesn't name is still there.
            assert_eq!(
                query(&mut ctx, key, "VendorIdentifier", 128, false).3,
                text_a("GenuineIntel")
            );
        },
    );
}
