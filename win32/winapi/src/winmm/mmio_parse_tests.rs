// SPDX-License-Identifier: Apache-2.0
//! Checks ported from Wine 12's dlls/winmm/tests/mmio.c test_mmioOpen_create (MMIO_PARSE and
//! MMIO_EXIST of a too-long and of a missing name): the expected values are Windows', which the
//! test records (Wine is todo there).
// provenance-file: wine-data dlls/winmm/tests/mmio.c

use super::*;
use crate::test_util::in_own_process;

const INFO: u32 = 0x5000;
const NAME: u32 = 0x5300;
const FULL: u32 = 0x5800;

fn cd_temp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-mmioparse-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
}

fn process_context() -> Context {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::mappings().reserve(runtime::Mapping {
        desc: "test data".into(),
        addr: 0,
        size: 0x1_0000,
        section: false,
    });
    crate::test_util::context_with(0x40_0000)
}

fn put_a(ctx: &mut Context, s: &str) {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    crate::guest::write_bytes(&mut ctx.memory, NAME, &b);
}

fn put_w(ctx: &mut Context, s: &str) {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, NAME, &b);
}

fn get_w(ctx: &Context) -> String {
    let mut v = Vec::new();
    let mut at = NAME;
    loop {
        let c = ctx.memory.read::<u16>(at);
        if c == 0 {
            break;
        }
        v.push(c);
        at += 2;
    }
    String::from_utf16_lossy(&v)
}

/// The full path kernel32 gives `name`.
fn full_path(ctx: &mut Context, name: &str) -> String {
    put_a(ctx, name);
    let n = crate::kernel32::GetFullPathNameA(ctx, crate::Ptr::new(NAME), 260, FULL, 0);
    assert!(n > 0 && n < 260);
    ctx.memory.read_str(FULL).to_string()
}

fn error_ret(ctx: &Context) -> u32 {
    ctx.memory.read::<u32>(INFO + 12)
}

// provenance: wine-data dlls/winmm/tests/mmio.c test_mmioOpen_create
/// mmio.c:537-562: a full name past 127 characters doesn't parse (FALSE, MMIOERR_OUTOFMEMORY);
/// mmioOpenW hands back the full name cut to 127 characters, mmioOpenA leaves its buffer; a
/// short name parses to the current directory's full path, in the W buffer too.
#[test]
fn parse_long_and_short_names() {
    in_own_process(
        concat!(module_path!(), "::parse_long_and_short_names"),
        || {
            let dir = cd_temp("parse");
            let mut ctx = process_context();
            let ctx = &mut ctx;
            let long = format!("very_long_filename_{}", "x".repeat(150));
            let full_long = full_path(ctx, &long);
            crate::guest::write_bytes(&mut ctx.memory, INFO, &[0; 72]);

            put_w(ctx, &long);
            ctx.memory.write::<u32>(INFO + 12, 0xdead);
            assert_eq!(mmioOpenW(ctx, NAME, INFO, MMIO_PARSE), 0);
            assert_eq!(error_ret(ctx), MMIOERR_OUTOFMEMORY);
            assert_eq!(get_w(ctx), full_long[..127]);

            put_a(ctx, &long);
            ctx.memory.write::<u32>(INFO + 12, 0xdead);
            assert_eq!(mmioOpenA(ctx, NAME, INFO, MMIO_PARSE), 0);
            assert_eq!(error_ret(ctx), MMIOERR_OUTOFMEMORY);
            assert_eq!(ctx.memory.read_str(NAME), long);

            let full_short = full_path(ctx, "test_mmio_path");
            put_w(ctx, "test_mmio_path");
            assert_eq!(mmioOpenW(ctx, NAME, INFO, MMIO_PARSE), 1);
            assert_eq!(get_w(ctx), full_short);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

// provenance: wine-data dlls/winmm/tests/mmio.c test_mmioOpen_create
/// mmio.c:566-568: MMIO_EXIST of a file that isn't there is FALSE with MMIOERR_FILENOTFOUND;
/// one that is there is TRUE. A file opened without MMIO_CREATE is found (SearchPathA).
#[test]
fn exist_and_open_existing() {
    in_own_process(concat!(module_path!(), "::exist_and_open_existing"), || {
        let dir = cd_temp("exist");
        let mut ctx = process_context();
        let ctx = &mut ctx;
        crate::guest::write_bytes(&mut ctx.memory, INFO, &[0; 72]);
        put_w(ctx, "test_mmio_path");
        ctx.memory.write::<u32>(INFO + 12, 0xdead);
        assert_eq!(mmioOpenW(ctx, NAME, INFO, MMIO_EXIST), 0);
        assert_eq!(error_ret(ctx), MMIOERR_FILENOTFOUND);

        std::fs::write(dir.join("test_mmio_path"), b"x").unwrap();
        put_w(ctx, "test_mmio_path");
        assert_eq!(mmioOpenW(ctx, NAME, INFO, MMIO_EXIST), 1);

        put_a(ctx, "test_mmio_path");
        crate::guest::write_bytes(&mut ctx.memory, INFO, &[0; 72]);
        let h = mmioOpenA(ctx, NAME, INFO, 1); // MMIO_WRITE
        assert_ne!(h, 0, "error {:#x}", error_ret(ctx));
        assert_eq!(mmioClose(ctx, h, 0), 0);
        let _ = std::fs::remove_dir_all(&dir);
    });
}
