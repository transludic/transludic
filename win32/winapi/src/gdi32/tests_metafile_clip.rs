//! Clip calls on a WMF DC are recorded, not applied. Ported from Wine's dlls/gdi32/tests/
//! metafile.c test_mf_clipping (9211: SelectClipRgn answers NULLREGION; MF_CLIP_BITS, Windows'
//! bytes: META_CREATEREGION, META_SELECTOBJECT, then META_DELETEOBJECT) and Wine's metadc.c
//! records for IntersectClipRect, ExcludeClipRect and OffsetClipRgn (metadc_param4/2: the
//! parameters last first, TRUE answered).
// provenance: wine-data dlls/gdi32/tests/metafile.c (MF_CLIP_BITS) (LGPL-2.1-or-later; tests copied from Wine: attribution only)

use runtime::Context;

use crate::gdi32::{self, HDC};

const OUT: u32 = 0x3e_0000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn close_bits(ctx: &mut Context, hdc: HDC) -> Vec<u8> {
    let hmf = gdi32::CloseMetaFile(ctx, hdc);
    assert!(!hmf.is_null());
    let n = gdi32::GetMetaFileBitsEx(ctx, hmf, 0, 0);
    assert_eq!(gdi32::GetMetaFileBitsEx(ctx, hmf, n, OUT), n);
    crate::guest::bytes(&ctx.memory, OUT, n as usize)
        .unwrap()
        .to_vec()
}

#[test]
fn wmf_select_clip_rgn() {
    crate::test_util::in_own_process(concat!(module_path!(), "::wmf_select_clip_rgn"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let hdc = gdi32::CreateMetaFileA(ctx, 0);
        let hrgn = gdi32::CreateRectRgn(ctx, 0x11, 0x22, 0x33, 0x44);
        assert_eq!(gdi32::SelectClipRgn(ctx, hdc, hrgn), gdi32::NULLREGION);
        let bits = close_bits(ctx, hdc);
        // MF_CLIP_BITS' header fields that don't count the MoveTo/LineTo records (not
        // recorded here): mtNoObjects 1, mtMaxRecord 0x14.
        assert_eq!(&bits[10..16], &[0x01, 0x00, 0x14, 0x00, 0x00, 0x00]);
        #[rustfmt::skip]
        let records: [u8; 56] = [
            0x14, 0x00, 0x00, 0x00, 0xff, 0x06,
            0x00, 0x00, 0x06, 0x00, 0xf6, 0x02, 0x00, 0x00,
            0x24, 0x00, 0x01, 0x00, 0x02, 0x00, 0x11, 0x00,
            0x22, 0x00, 0x33, 0x00, 0x44, 0x00, 0x02, 0x00,
            0x22, 0x00, 0x44, 0x00, 0x11, 0x00, 0x33, 0x00,
            0x02, 0x00,
            0x04, 0x00, 0x00, 0x00, 0x2d, 0x01, 0x00, 0x00,
            0x04, 0x00, 0x00, 0x00, 0xf0, 0x01, 0x00, 0x00,
        ];
        assert_eq!(&bits[18..18 + records.len()], &records[..]);
    });
}

#[test]
fn wmf_clip_rects_recorded() {
    crate::test_util::in_own_process(concat!(module_path!(), "::wmf_clip_rects_recorded"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let hdc = gdi32::CreateMetaFileA(ctx, 0);
        assert_eq!(gdi32::IntersectClipRect(ctx, hdc, 1, 2, 3, 4), 1);
        assert_eq!(gdi32::ExcludeClipRect(ctx, hdc, 5, 6, 7, 8), 1);
        assert_eq!(gdi32::OffsetClipRgn(ctx, hdc, 9, 10), 1);
        // A mode other than RGN_COPY is ERROR; no region NULLREGION (metadc.c:978-979).
        let hrgn = gdi32::CreateRectRgn(ctx, 0, 0, 1, 1);
        assert_eq!(gdi32::ExtSelectClipRgn(ctx, hdc, hrgn, 1), gdi32::RGN_ERROR);
        assert_eq!(
            gdi32::ExtSelectClipRgn(ctx, hdc, gdi32::HGDIOBJ::null(), 5),
            gdi32::NULLREGION
        );
        let bits = close_bits(ctx, hdc);
        let words: Vec<u16> = bits[18..]
            .chunks_exact(2)
            .map(|w| u16::from_le_bytes([w[0], w[1]]))
            .collect();
        #[rustfmt::skip]
        let want: [u16; 20] = [
            7, 0, 0x0416, 4, 3, 2, 1,
            7, 0, 0x0415, 8, 7, 6, 5,
            5, 0, 0x0220, 10, 9,
            3,
        ];
        assert_eq!(&words[..20], &want[..]);
    });
}
