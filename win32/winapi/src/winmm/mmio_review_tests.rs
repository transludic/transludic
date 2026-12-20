// SPDX-License-Identifier: Apache-2.0
//! Review round 1 of issue 1381 (winmmio-fixes): the NUL-terminated copies stay inside their
//! blocks, and names outside ASCII survive MMIO_PARSE and the open's search.

use super::*;
use crate::test_util::in_own_process;

const INFO: u32 = 0x5000;
const NAME: u32 = 0x5300;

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

fn cd_temp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-mmiorev-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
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

/// put_cstr writes `len` bytes and one NUL, never past its block: with 11 bytes in a 12-byte
/// block the next block's header starts right after, and a 4-byte NUL ran 3 bytes into it.
#[test]
fn cstr_stays_in_its_block() {
    in_own_process(concat!(module_path!(), "::cstr_stays_in_its_block"), || {
        let mut ctx = process_context();
        let ctx = &mut ctx;
        let p = alloc(ctx, 12);
        let q = alloc(ctx, 12);
        crate::guest::write_bytes(&mut ctx.memory, q, &[0xaa; 12]);
        let q_size = with_state(|s| s.heap.as_ref().unwrap().size(&mut ctx.memory, q));
        free(ctx, p);
        let c = put_cstr(ctx, b"abcdefghijk", 0);
        assert_eq!(ctx.memory.read_str(c), "abcdefghijk");
        assert_eq!(
            with_state(|s| s.heap.as_ref().unwrap().size(&mut ctx.memory, q)),
            q_size,
            "the neighbour's header"
        );
        assert_eq!(
            crate::guest::bytes(&ctx.memory, q, 12).unwrap(),
            &[0xaa; 12],
            "the neighbour's data"
        );
        free(ctx, c);
        free(ctx, q);
    });
}

/// mmioOpenW's MMIO_PARSE hands back the full path in the W buffer with its non-ASCII
/// characters ("d\u{e9}.wav"), not U+FFFD: kernel32's ANSI result is a byte per character.
#[test]
fn parse_w_keeps_latin1() {
    in_own_process(concat!(module_path!(), "::parse_w_keeps_latin1"), || {
        let mut ctx = process_context();
        let ctx = &mut ctx;
        crate::guest::write_bytes(&mut ctx.memory, INFO, &[0; 72]);
        put_w(ctx, "d\u{e9}.wav");
        assert_eq!(mmioOpenW(ctx, NAME, INFO, MMIO_PARSE), 1);
        let got = get_w(ctx);
        assert!(got.ends_with("\\d\u{e9}.wav"), "{got}");
    });
}

/// An existing file whose name is outside Latin-1 opens through mmioOpenW (found along the search
/// path as OpenFile does, without a lossy ANSI round trip).
#[test]
fn open_existing_non_latin1_name() {
    in_own_process(
        concat!(module_path!(), "::open_existing_non_latin1_name"),
        || {
            let dir = cd_temp("omega");
            std::fs::write(dir.join("\u{3a9}.wav"), b"RIFF").unwrap();
            let mut ctx = process_context();
            let ctx = &mut ctx;
            put_w(ctx, "\u{3a9}.wav");
            let h = mmioOpenW(ctx, NAME, 0, MMIO_READ);
            assert_ne!(h, 0, "opened");
            assert_eq!(mmioClose(ctx, h, 0), 0);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
