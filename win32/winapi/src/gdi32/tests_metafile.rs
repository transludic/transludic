//! Metafile recording and metafile bits, as Wine's dlls/gdi32/tests/metafile.c checks them
//! (test_mf_palette, test_emf_palette, test_SetMetaFileBits, test_SetEnhMetaFileBits; their
//! expected bytes are Wine's) and brush.c test_pattern_brush (CreateDIBPatternBrushPt). Where
//! Wine's tests hold no bytes for a record (META_SETTEXTALIGN, EMR_DELETEOBJECT), the expected
//! record is the one Wine's recorder writes (metadc.c METADC_SetTextAlign, emfdc.c
//! emfdc_delete_object), cited at each test.
// provenance: wine-data dlls/gdi32/tests/metafile.c (palette_bits, MF_GRAPHICS_BITS), dlls/gdi32/tests/brush.c test_pattern_brush (LGPL-2.1-or-later; tests copied from Wine: attribution only)

use runtime::Context;

use super::*;
use crate::gdi32::{self, HGDIOBJ};

const BUF: u32 = 0x3f_0000;

/// `bytes` written into `buf` from `at` on (what doesn't fit is left out).
fn put_at(buf: &mut [u8], at: usize, bytes: &[u8]) {
    for (d, s) in buf.iter_mut().skip(at).zip(bytes) {
        *d = *s;
    }
}
const OUT: u32 = 0x3e_0000;
const ERROR_INVALID_DATA: u32 = 13;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// metafile.c's logpalettedata: 8 entries (0x10 + 0x10 i, 0x20 + 0x10 i, 0x30 + 0x10 i),
/// PC_NOCOLLAPSE, as a LOGPALETTE at BUF.
fn create_test_palette(ctx: &mut Context) -> HGDIOBJ {
    let mut lp = vec![0x00, 0x03, 8, 0];
    for i in 0..8u8 {
        lp.extend_from_slice(&[0x10 + i * 0x10, 0x20 + i * 0x10, 0x30 + i * 0x10, 0x04]);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &lp));
    gdi32::CreatePalette(ctx, BUF)
}

fn default_palette(ctx: &mut Context) -> HGDIOBJ {
    gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::DEFAULT_PALETTE))
}

fn wmf_bits(ctx: &mut Context, hmf: HGDIOBJ) -> Vec<u8> {
    let n = GetMetaFileBitsEx(ctx, hmf, 0, 0);
    assert_eq!(GetMetaFileBitsEx(ctx, hmf, n, OUT), n);
    crate::guest::bytes(&ctx.memory, OUT, n as usize)
        .unwrap()
        .to_vec()
}

fn emf_bits(ctx: &mut Context, hemf: HGDIOBJ) -> Vec<u8> {
    let n = GetEnhMetaFileBits(ctx, hemf, 0, 0);
    assert_eq!(GetEnhMetaFileBits(ctx, hemf, n, OUT), n);
    crate::guest::bytes(&ctx.memory, OUT, n as usize)
        .unwrap()
        .to_vec()
}

/// metafile.c test_mf_palette: a WMF with the test palette selected and realized, then the
/// default palette (created again, slot 1) selected and realized.
#[test]
fn mf_palette() {
    crate::test_util::in_own_process(concat!(module_path!(), "::mf_palette"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        #[rustfmt::skip]
        const PALETTE_BITS: [u8; 184] = [
            0x01, 0x00, 0x09, 0x00, 0x00, 0x03, 0x5c, 0x00,
            0x00, 0x00, 0x02, 0x00, 0x2d, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x15, 0x00, 0x00, 0x00, 0xf7, 0x00,
            0x00, 0x03, 0x08, 0x00, 0x10, 0x20, 0x30, 0x04,
            0x20, 0x30, 0x40, 0x04, 0x30, 0x40, 0x50, 0x04,
            0x40, 0x50, 0x60, 0x04, 0x50, 0x60, 0x70, 0x04,
            0x60, 0x70, 0x80, 0x04, 0x70, 0x80, 0x90, 0x04,
            0x80, 0x90, 0xa0, 0x04, 0x04, 0x00, 0x00, 0x00,
            0x34, 0x02, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00,
            0x35, 0x00, 0x2d, 0x00, 0x00, 0x00, 0xf7, 0x00,
            0x00, 0x03, 0x14, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x80, 0x00, 0x00, 0x00, 0x00, 0x80, 0x00, 0x00,
            0x80, 0x80, 0x00, 0x00, 0x00, 0x00, 0x80, 0x00,
            0x80, 0x00, 0x80, 0x00, 0x00, 0x80, 0x80, 0x00,
            0xc0, 0xc0, 0xc0, 0x00, 0xc0, 0xdc, 0xc0, 0x00,
            0xa6, 0xca, 0xf0, 0x00, 0xff, 0xfb, 0xf0, 0x00,
            0xa0, 0xa0, 0xa4, 0x00, 0x80, 0x80, 0x80, 0x00,
            0xff, 0x00, 0x00, 0x00, 0x00, 0xff, 0x00, 0x00,
            0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0xff, 0x00,
            0xff, 0x00, 0xff, 0x00, 0x00, 0xff, 0xff, 0x00,
            0xff, 0xff, 0xff, 0x00, 0x04, 0x00, 0x00, 0x00,
            0x34, 0x02, 0x01, 0x00, 0x03, 0x00, 0x00, 0x00,
            0x35, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let hdc = CreateMetaFileA(ctx, 0);
        assert!(!hdc.is_null());
        let hpal = create_test_palette(ctx);
        assert_eq!(gdi32::SelectPalette(ctx, hdc, hpal, false).to_raw(), 1);
        assert_eq!(gdi32::RealizePalette(ctx, hdc), 1);
        let def = default_palette(ctx);
        assert_eq!(gdi32::SelectPalette(ctx, hdc, def, false).to_raw(), 1);
        assert_eq!(gdi32::RealizePalette(ctx, hdc), 1);
        let hmf = CloseMetaFile(ctx, hdc);
        assert!(!hmf.is_null());
        assert_eq!(wmf_bits(ctx, hmf), PALETTE_BITS);
        assert!(DeleteMetaFile(ctx, hmf));
    });
}

/// metafile.c test_emf_palette: the test palette selected (old: DEFAULT_PALETTE) and realized
/// (0), the default palette selected again and realized (0, nothing recorded). The EOF record
/// keeps the 8 entries. Compared as compare_emf_bits does, less the header's frame and device
/// sizes (ours aren't Wine's reference display): rclBounds, nBytes, nRecords, nHandles,
/// nPalEntries and every record after the header.
#[test]
fn emf_palette() {
    crate::test_util::in_own_process(concat!(module_path!(), "::emf_palette"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        #[rustfmt::skip]
        const PALETTE_BITS: [u8; 240] = [
            0x01, 0x00, 0x00, 0x00, 0x6c, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0xe6, 0xff, 0xff, 0xff, 0xe6, 0xff, 0xff, 0xff,
            0x20, 0x45, 0x4d, 0x46, 0x00, 0x00, 0x01, 0x00,
            0xf0, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00,
            0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00,
            0x80, 0x07, 0x00, 0x00, 0xcd, 0x03, 0x00, 0x00,
            0xfc, 0x01, 0x00, 0x00, 0x01, 0x01, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x60, 0xc0, 0x07, 0x00,
            0x9f, 0xed, 0x03, 0x00, 0x31, 0x00, 0x00, 0x00,
            0x30, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x00, 0x03, 0x08, 0x00, 0x10, 0x20, 0x30, 0x00,
            0x20, 0x30, 0x40, 0x00, 0x30, 0x40, 0x50, 0x00,
            0x40, 0x50, 0x60, 0x00, 0x50, 0x60, 0x70, 0x00,
            0x60, 0x70, 0x80, 0x00, 0x70, 0x80, 0x90, 0x00,
            0x80, 0x90, 0xa0, 0x00, 0x30, 0x00, 0x00, 0x00,
            0x0c, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
            0x34, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00,
            0x30, 0x00, 0x00, 0x00, 0x0c, 0x00, 0x00, 0x00,
            0x0f, 0x00, 0x00, 0x80, 0x0e, 0x00, 0x00, 0x00,
            0x34, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00,
            0x10, 0x00, 0x00, 0x00, 0x10, 0x20, 0x30, 0x00,
            0x20, 0x30, 0x40, 0x00, 0x30, 0x40, 0x50, 0x00,
            0x40, 0x50, 0x60, 0x00, 0x50, 0x60, 0x70, 0x00,
            0x60, 0x70, 0x80, 0x00, 0x70, 0x80, 0x90, 0x00,
            0x80, 0x90, 0xa0, 0x00, 0x34, 0x00, 0x00, 0x00,
        ];
        let hdc = CreateEnhMetaFileA(ctx, gdi32::HDC::null(), 0, 0, 0);
        assert!(!hdc.is_null());
        let hpal = create_test_palette(ctx);
        let def = default_palette(ctx);
        assert_eq!(gdi32::SelectPalette(ctx, hdc, hpal, false), def);
        assert_eq!(gdi32::RealizePalette(ctx, hdc), 0);
        assert_eq!(gdi32::SelectPalette(ctx, hdc, def, false), hpal);
        assert_eq!(gdi32::RealizePalette(ctx, hdc), 0);
        let emf = CloseEnhMetaFile(ctx, hdc);
        assert!(!emf.is_null());
        let bits = emf_bits(ctx, emf);
        assert_eq!(bits.len(), PALETTE_BITS.len());
        assert_eq!(bits[..24], PALETTE_BITS[..24]); // iType, nSize, rclBounds
        assert_eq!(bits[40..60], PALETTE_BITS[40..60]); // dSignature .. nHandles
        assert_eq!(bits[68..72], PALETTE_BITS[68..72]); // nPalEntries
        assert_eq!(bits[108..], PALETTE_BITS[108..]);
        assert!(DeleteEnhMetaFile(ctx, emf));
    });
}

#[rustfmt::skip]
const MF_GRAPHICS_BITS: [u8; 68] = [
    0x01, 0x00, 0x09, 0x00, 0x00, 0x03, 0x22, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x14, 0x02,
    0x01, 0x00, 0x01, 0x00, 0x05, 0x00, 0x00, 0x00,
    0x13, 0x02, 0x02, 0x00, 0x02, 0x00, 0x05, 0x00,
    0x00, 0x00, 0x14, 0x02, 0x01, 0x00, 0x01, 0x00,
    0x07, 0x00, 0x00, 0x00, 0x18, 0x04, 0x02, 0x00,
    0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00,
    0x00, 0x00, 0x00, 0x00,
];

/// metafile.c test_SetMetaFileBits.
#[test]
fn set_metafile_bits() {
    crate::test_util::in_own_process(concat!(module_path!(), "::set_metafile_bits"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let size = MF_GRAPHICS_BITS.len() as u32;
        let put = |ctx: &mut Context, bits: &[u8]| {
            assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, bits));
        };
        put(ctx, &MF_GRAPHICS_BITS);
        let hmf = SetMetaFileBitsEx(ctx, size, BUF);
        assert!(!hmf.is_null());
        assert_eq!(gdi32::GetObjectType(ctx, hmf), 9); // OBJ_METAFILE
        assert_eq!(wmf_bits(ctx, hmf), MF_GRAPHICS_BITS);
        assert!(DeleteMetaFile(ctx, hmf));

        // Zero size: ERROR_INVALID_DATA.
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(SetMetaFileBitsEx(ctx, 0, BUF).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_DATA);

        // Odd size: the last error untouched.
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(SetMetaFileBitsEx(ctx, size - 1, BUF).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), 0xdead_beef);

        // mtType, mtVersion and mtHeaderSize zeroed.
        let mut bad = MF_GRAPHICS_BITS;
        put_at(&mut bad, 0, &[0; 6]);
        put(ctx, &bad);
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(SetMetaFileBitsEx(ctx, size, BUF).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_DATA);

        // mtSize doubled, then zeroed: accepted, and the bits are the original ones.
        for mt_size in [0x44u32, 0] {
            let mut bits = MF_GRAPHICS_BITS;
            put_at(&mut bits, 6, &mt_size.to_le_bytes());
            put(ctx, &bits);
            let hmf = SetMetaFileBitsEx(ctx, size, BUF);
            assert!(!hmf.is_null());
            assert_eq!(wmf_bits(ctx, hmf), MF_GRAPHICS_BITS);
            assert!(DeleteMetaFile(ctx, hmf));
        }
    });
}

/// metafile.c test_SetEnhMetaFileBits.
#[test]
fn set_enh_metafile_bits() {
    crate::test_util::in_own_process(concat!(module_path!(), "::set_enh_metafile_bits"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            BUF,
            &[0xaa; 256]
        ));
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(SetEnhMetaFileBits(ctx, 256, BUF).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_DATA);

        // A bare ENHMETAHEADER: iType, nSize, dSignature, nBytes 108, nHandles 1.
        let mut emh = [0u8; 108];
        put_at(&mut emh, 0, &1u32.to_le_bytes());
        put_at(&mut emh, 4, &108u32.to_le_bytes());
        put_at(&mut emh, 40, &0x464d_4520u32.to_le_bytes());
        put_at(&mut emh, 48, &108u32.to_le_bytes());
        put_at(&mut emh, 56, &1u16.to_le_bytes());
        assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &emh));
        let hemf = SetEnhMetaFileBits(ctx, 108, BUF);
        assert!(!hemf.is_null());
        assert!(DeleteEnhMetaFile(ctx, hemf));

        // nBytes unaligned: NULL, the last error untouched.
        put_at(&mut emh, 48, &109u32.to_le_bytes());
        assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &emh));
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(SetEnhMetaFileBits(ctx, 109, BUF).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), 0xdead_beef);

        // No signature: likewise.
        put_at(&mut emh, 40, &[0; 4]);
        put_at(&mut emh, 48, &108u32.to_le_bytes());
        assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &emh));
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(SetEnhMetaFileBits(ctx, 108, BUF).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), 0xdead_beef);
    });
}

/// SetTextAlign on a WMF DC answers TRUE (metafile.c test_mf_attrs) and records Wine's
/// metadc.c METADC_SetTextAlign: metadc_param2(META_SETTEXTALIGN, HIWORD, LOWORD), a 5-word
/// record with the low word first ([MS-WMF] 2.3.5.24: TextAlignmentMode, Reserved).
#[test]
fn mf_set_text_align_record() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::mf_set_text_align_record"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = CreateMetaFileA(ctx, 0);
            // TA_UPDATECP | TA_CENTER | TA_BASELINE | TA_RTLREADING, and a high word.
            assert_eq!(gdi32::SetTextAlign(ctx, hdc, 0x0003_011f), 1);
            let hmf = CloseMetaFile(ctx, hdc);
            let bits = wmf_bits(ctx, hmf);
            assert_eq!(
                bits[18..28],
                [5, 0, 0, 0, 0x2e, 0x01, 0x1f, 0x01, 0x03, 0x00]
            );
            assert_eq!(bits[12..16], [5, 0, 0, 0]); // mtMaxRecord
        },
    );
}

/// DeleteObject of a palette an EMF recorded: Wine's emfdc.c emfdc_delete_object writes
/// EMR_DELETEOBJECT (40, 12 bytes) of its index and frees it, so the next palette takes
/// index 1 again.
#[test]
fn emf_delete_object_record() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::emf_delete_object_record"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = CreateEnhMetaFileA(ctx, gdi32::HDC::null(), 0, 0, 0);
            let hpal = create_test_palette(ctx);
            let def = default_palette(ctx);
            gdi32::SelectPalette(ctx, hdc, hpal, false);
            gdi32::SelectPalette(ctx, hdc, def, false);
            assert!(gdi32::DeleteObject(ctx, hpal));
            let hpal2 = create_test_palette(ctx);
            gdi32::SelectPalette(ctx, hdc, hpal2, false);
            let emf = CloseEnhMetaFile(ctx, hdc);
            let bits = emf_bits(ctx, emf);
            // After the header: CREATEPALETTE (0x30 bytes), SELECTPALETTE 1, SELECTPALETTE
            // stock, DELETEOBJECT 1, CREATEPALETTE ihPal 1 again, SELECTPALETTE 1.
            let at = 108 + 0x30 + 12 + 12;
            let u32_at = |i: usize| u32::from_le_bytes(bits[i..i + 4].try_into().unwrap());
            assert_eq!([u32_at(at), u32_at(at + 4), u32_at(at + 8)], [40, 12, 1]);
            assert_eq!([u32_at(at + 12), u32_at(at + 20)], [49, 1]);
            assert_eq!([u32_at(at + 12 + 0x30), u32_at(at + 12 + 0x38)], [48, 1]);
        },
    );
}

/// brush.c test_pattern_brush: CreateDIBPatternBrushPt's brush is BS_DIBPATTERN, lbColor 0,
/// lbHatch the caller's DIB; DIB_PAL_COLORS and DIB_PAL_INDICES are taken, the two usages past
/// them and RLE DIBs refused.
#[test]
fn dib_pattern_brush() {
    crate::test_util::in_own_process(concat!(module_path!(), "::dib_pattern_brush"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // A BITMAPINFOHEADER: 8x8, 1 plane, 1 bpp, BI_RGB (test_pattern_brush's info).
        let mut info = [0u8; 40 + 8 + 32];
        put_at(&mut info, 0, &40u32.to_le_bytes());
        put_at(&mut info, 4, &8i32.to_le_bytes());
        put_at(&mut info, 8, &8i32.to_le_bytes());
        put_at(&mut info, 12, &1u16.to_le_bytes());
        put_at(&mut info, 14, &1u16.to_le_bytes());
        assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &info));
        let brush = gdi32::CreateDIBPatternBrushPt(ctx, BUF, 0);
        assert!(!brush.is_null());
        assert!(crate::guest::write_bytes(&mut ctx.memory, OUT, &[0x55; 12]));
        assert_eq!(gdi32::GetObjectW(ctx, brush, 12, OUT), 12);
        let w = |ctx: &Context, i: u32| ctx.memory.read::<u32>(OUT + i);
        assert_eq!((w(ctx, 0), w(ctx, 4), w(ctx, 8)), (5, 0, BUF)); // BS_DIBPATTERN
        for (usage, ok) in [(1, true), (2, true), (3, false), (4, false)] {
            assert_eq!(
                !gdi32::CreateDIBPatternBrushPt(ctx, BUF, usage).is_null(),
                ok
            );
        }
        for (bpp, compression) in [(8u16, 1u32), (4, 2)] {
            put_at(&mut info, 14, &bpp.to_le_bytes());
            put_at(&mut info, 16, &compression.to_le_bytes());
            assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &info));
            assert!(gdi32::CreateDIBPatternBrushPt(ctx, BUF, 0).is_null());
        }
    });
}

/// Drawing on and selecting into a metafile DC aren't recorded: logged (faked!).
#[test]
fn unrecorded_drawing_logged() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::unrecorded_drawing_logged"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = CreateMetaFileA(ctx, 0);
            let pen = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::BLACK_PEN));
            gdi32::SelectObject(ctx, hdc, pen);
            gdi32::PatBlt(ctx, hdc, 0, 0, 1, 1, 0x00f0_0021);
            let log = crate::faked::snapshot_json();
            assert!(log.contains("SelectObject on a metafile DC"), "{log}");
            assert!(log.contains("drawing on a metafile DC"), "{log}");
        },
    );
}

/// metafile.c test_mf_SetPixel (3690-3713): on a WMF DC SetPixel answers 1 and SetPixelV TRUE,
/// GetPixel CLR_INVALID; each is a META_SETPIXEL record, parameters colour low, colour high, y, x
/// (metadc.c METADC_SetPixel, metadc_param4). An EMF DC records EMR_SETPIXELV (x, y, colour:
/// emfdc.c EMFDC_SetPixel).
#[test]
fn set_pixel_records() {
    crate::test_util::in_own_process(concat!(module_path!(), "::set_pixel_records"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let hdc = CreateMetaFileW(ctx, 0);
        assert!(!hdc.is_null());
        assert_eq!(gdi32::GetPixel(ctx, hdc, 5, 5), 0xffff_ffff);
        let rgb = gdi32::COLORREF(0x030201);
        assert_eq!(gdi32::SetPixel(ctx, hdc, 5, 5, rgb).0, 1);
        assert_eq!(gdi32::SetPixel(ctx, hdc, 5, 5, rgb).0, 1);
        assert!(gdi32::SetPixelV(ctx, hdc, 5, 5, rgb));
        assert_eq!(gdi32::GetPixel(ctx, hdc, 5, 5), 0xffff_ffff);
        // Inside the DC's 1x1 default bitmap too (issue 1886: it read guest address 0).
        assert_eq!(gdi32::GetPixel(ctx, hdc, 0, 0), 0xffff_ffff);
        // A WMF DC has no pen to answer (metafile.c 4531-4532).
        assert!(gdi32::GetCurrentObject(ctx, hdc, 1).is_null()); // OBJ_PEN
        let hmf = CloseMetaFile(ctx, hdc);
        let bits = wmf_bits(ctx, hmf);
        // META_SETPIXEL: rdSize 7, rdFunction 0x041f, 0x0201, 0x0003, 5, 5.
        let rec = [7u8, 0, 0, 0, 0x1f, 0x04, 0x01, 0x02, 0x03, 0, 5, 0, 5, 0];
        let n = (0..bits.len())
            .filter(|&i| bits.get(i..i.saturating_add(rec.len())) == Some(&rec[..]))
            .count();
        assert_eq!(n, 3, "META_SETPIXEL records");

        // An EMF DC records EMR_SETPIXELV and answers CLR_INVALID, so SetPixelV is FALSE, and
        // GetPixel is CLR_INVALID (metafile.c 3852-3862); the point joins the EMF's bounds
        // (dlls/win32u/emfdrv.c EMFDRV_SetPixel, emfdrv_update_bounds).
        let hdc = CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
        assert!(!hdc.is_null());
        assert_eq!(gdi32::GetPixel(ctx, hdc, 0, 0), 0xffff_ffff);
        assert_eq!(gdi32::SetPixel(ctx, hdc, 4, 6, rgb).0, 0xffff_ffff);
        assert!(!gdi32::SetPixelV(ctx, hdc, 2, 9, rgb));
        assert_eq!(gdi32::GetPixel(ctx, hdc, 0, 0), 0xffff_ffff);
        let hemf = CloseEnhMetaFile(ctx, hdc);
        let bits = emf_bits(ctx, hemf);
        let bound = |k: usize| {
            bits.get(8 + 4 * k..12 + 4 * k)
                .and_then(|b| b.try_into().ok())
                .map(i32::from_le_bytes)
        };
        assert_eq!(
            [bound(0), bound(1), bound(2), bound(3)],
            [Some(2), Some(6), Some(4), Some(9)],
            "rclBounds"
        );
        // EMR_SETPIXELV: iType 15, nSize 20, (4, 6), 0x030201.
        let mut rec = Vec::new();
        for v in [15u32, 20, 4, 6, 0x030201] {
            rec.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(
            (0..bits.len())
                .filter(|&i| bits.get(i..i.saturating_add(rec.len())) == Some(rec.as_slice()))
                .count(),
            1
        );
    });
}

/// GetDeviceCaps on metafile DCs: a WMF DC is DT_METAFILE and 0 otherwise (metafile.c 3563-3565,
/// dc.c 708-710; metadc.c METADC_GetDeviceCaps); an EMF DC answers for the display, whose
/// curve, line and polygon caps are 511, 254 and 255 (metafile.c 9701-9708).
#[test]
fn device_caps_of_metafile_dcs() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::device_caps_of_metafile_dcs"),
        || {
            use gdi32::GetDeviceCapsArg::*;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let wmf = CreateMetaFileA(ctx, 0);
            assert_eq!(gdi32::GetDeviceCaps(ctx, wmf, Ok(TECHNOLOGY)), 5);
            assert_eq!(gdi32::GetDeviceCaps(ctx, wmf, Ok(HORZRES)), 0);
            assert_eq!(gdi32::GetDeviceCaps(ctx, wmf, Ok(CURVECAPS)), 0);
            let emf = CreateEnhMetaFileA(ctx, gdi32::HDC::null(), 0, 0, 0);
            assert_eq!(gdi32::GetDeviceCaps(ctx, emf, Ok(CURVECAPS)), 511);
            assert_eq!(gdi32::GetDeviceCaps(ctx, emf, Ok(LINECAPS)), 254);
            assert_eq!(gdi32::GetDeviceCaps(ctx, emf, Ok(POLYGONALCAPS)), 255);
            assert_eq!(gdi32::GetDeviceCaps(ctx, emf, Ok(TECHNOLOGY)), 1);
        },
    );
}
