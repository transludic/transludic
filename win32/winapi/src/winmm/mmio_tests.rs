// SPDX-License-Identifier: LGPL-2.1-or-later
//! Checks ported from Wine 12's dlls/winmm/tests/mmio.c (test_riff_write,
//! test_mmio_buffer_pointer): the expected values are Wine's.
// provenance-file: wine-data dlls/winmm/tests/mmio.c (LGPL-2.1-or-later)

use super::*;
use crate::test_util::in_own_process;

const BUF: u32 = 0x4000;
const INFO: u32 = 0x5000;
const CK: u32 = 0x5100;
const DATA: u32 = 0x5200;
const NAME: u32 = 0x5300;

fn cd_temp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-mmio-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
}

/// A test context with room for mmio's heap: 4 MB, the first 64 KB mapped (the test's own
/// addresses), so the heap is placed above it, as in a process.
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

fn name(ctx: &mut Context, s: &str) -> u32 {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    crate::guest::write_bytes(&mut ctx.memory, NAME, &b);
    NAME
}

// provenance: wine-data dlls/winmm/tests/mmio.c test_riff_write
/// A RIFF file written through mmioCreateChunk, mmioWrite, the direct buffer (mmioGetInfo,
/// mmioAdvance, mmioSetInfo) and mmioAscend has the bytes Wine's test expects.
#[test]
fn riff_write() {
    in_own_process(concat!(module_path!(), "::riff_write"), || {
        let dir = cd_temp("riff");
        let mut ctx = process_context();
        let n = name(&mut ctx, "test_write.wav");
        let h = mmioOpenA(&mut ctx, n, 0, MMIO_ALLOCBUF | MMIO_CREATE | 2);
        assert_ne!(h, 0);
        crate::guest::write_bytes(&mut ctx.memory, CK, &[0; 40]);
        wr(&mut ctx, CK + 8, u32::from_le_bytes(*b"WAVE"));
        assert_eq!(mmioCreateChunk(&mut ctx, h, CK, MMIO_CREATERIFF), 0);
        assert_eq!(rd(&ctx, CK), FOURCC_RIFF);
        assert_eq!(rd(&ctx, CK + 4), 0);
        assert_eq!(rd(&ctx, CK + 12), 8);
        assert_eq!(rd(&ctx, CK + 16), MMIO_DIRTY);
        let ck1 = CK + 20;
        wr(&mut ctx, ck1, u32::from_le_bytes(*b"data"));
        assert_eq!(mmioCreateChunk(&mut ctx, h, ck1, 0), 0);
        assert_eq!(rd(&ctx, ck1 + 12), 20);
        assert_eq!(rd(&ctx, ck1 + 16), MMIO_DIRTY);

        crate::guest::write_bytes(&mut ctx.memory, DATA, &[0xde; 8]);
        assert_eq!(mmioWrite(&mut ctx, h, DATA, 8), 8);
        assert_eq!(mmioGetInfo(&mut ctx, h, INFO, 0), 0);
        let fill = |ctx: &mut Context, byte: u8, n: u32| {
            let next = rd(ctx, INFO + info::PCH_NEXT);
            crate::guest::write_bytes(&mut ctx.memory, next, &vec![byte; n as usize]);
            wr(ctx, INFO + info::PCH_NEXT, next + n);
        };
        fill(&mut ctx, 0xef, 8);
        assert_eq!(mmioAdvance(&mut ctx, h, INFO, 1), 0);
        assert_eq!(rd(&ctx, INFO + info::BUF_OFFSET), 36);
        let dirty = |ctx: &mut Context| {
            let f = rd(ctx, INFO) | MMIO_DIRTY;
            wr(ctx, INFO, f);
        };
        dirty(&mut ctx);
        fill(&mut ctx, 0xba, 8);
        assert_eq!(mmioAdvance(&mut ctx, h, INFO, 1), 0);
        assert_eq!(rd(&ctx, INFO + info::BUF_OFFSET), 44);
        dirty(&mut ctx);
        fill(&mut ctx, 0xef, 3);
        assert_eq!(mmioSetInfo(&mut ctx, h, INFO, 0), 0);
        assert_eq!(mmioAscend(&mut ctx, h, ck1, 0), 0);
        assert_eq!(mmioAscend(&mut ctx, h, CK, 0), 0);
        assert_eq!(mmioClose(&mut ctx, h, 0), 0);

        let want: Vec<u8> = [
            FOURCC_RIFF,
            0x28,
            u32::from_le_bytes(*b"WAVE"),
            u32::from_le_bytes(*b"data"),
            0x1b,
            0xdededede,
            0xdededede,
            0xefefefef,
            0xefefefef,
            0xbabababa,
            0xbabababa,
            0xefefef,
        ]
        .iter()
        .flat_map(|d| d.to_le_bytes())
        .collect();
        let got = std::fs::read(dir.join("test_write.wav")).unwrap();
        assert_eq!(got, want);
        let _ = std::fs::remove_dir_all(&dir);
    });
}

// provenance: wine-data dlls/winmm/tests/mmio.c test_mmio_buffer_pointer
/// A 5-byte buffer: empty after open, filled by mmioAdvance, kept by a seek within it, emptied
/// by a seek elsewhere and by a read larger than it.
#[test]
fn buffer_pointer() {
    in_own_process(concat!(module_path!(), "::buffer_pointer"), || {
        let dir = cd_temp("bufptr");
        std::fs::write(dir.join("t.dat"), [0x55u8; 256]).unwrap();
        let mut ctx = process_context();
        let n = name(&mut ctx, "t.dat");
        crate::guest::write_bytes(&mut ctx.memory, INFO, &[0; 72]);
        wr(&mut ctx, INFO + info::FCC_IOPROC, FOURCC_DOS);
        wr(&mut ctx, INFO + info::PCH_BUFFER, BUF);
        wr(&mut ctx, INFO + info::CCH_BUFFER, 5);
        let h = mmioOpenA(&mut ctx, n, INFO, MMIO_READ);
        assert_ne!(h, 0);
        let get_info = |ctx: &mut Context| {
            assert_eq!(mmioGetInfo(ctx, h, INFO, 0), 0);
            let f = |o| rd(ctx, INFO + o);
            (
                f(info::PCH_NEXT).wrapping_sub(BUF),
                f(info::PCH_END_READ).wrapping_sub(BUF),
                f(info::BUF_OFFSET),
            )
        };
        assert_eq!(mmioRead(&mut ctx, h, DATA, 0), 0);
        assert_eq!(get_info(&mut ctx).1, 0);
        assert_eq!(mmioAdvance(&mut ctx, h, INFO, MMIO_READ), 0);
        assert_eq!(rd(&ctx, INFO + info::PCH_END_READ) - BUF, 5);
        assert_eq!(mmioSeek(&mut ctx, h, 2, SEEK_SET), 2);
        assert_eq!(get_info(&mut ctx), (2, 5, 0));
        assert_eq!(mmioSeek(&mut ctx, h, 17, SEEK_SET), 17);
        assert_eq!(get_info(&mut ctx), (0, 0, 17));
        assert_eq!(mmioRead(&mut ctx, h, DATA, 16), 16);
        assert_eq!(get_info(&mut ctx), (0, 0, 33));
        assert_eq!(mmioClose(&mut ctx, h, 0), 0);
        let _ = std::fs::remove_dir_all(&dir);
    });
}
