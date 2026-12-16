//! EnumEnhMetaFile, PlayEnhMetaFile and PlayEnhMetaFileRecord, and the DC state they touch.
//! Ported from Wine's dlls/gdi32/tests/metafile.c test_ExtTextOut (eto_emf_enum_proc's
//! EMR_HEADER checks: the playback defaults; the state after the walk: put back; a DC without a
//! rectangle refused, a NULL DC without one walked) and test_SaveDC (a WMF DC's SaveDC answers
//! 1 each time); the callback's answer ending the walk and the error codes are Wine's
//! dlls/gdi32/enhmetafile.c EnumEnhMetaFile; SetArcDirection's are dlls/gdi32/dc.c's.

use std::cell::RefCell;
use std::rc::Rc;

use runtime::Context;

use crate::gdi32::{self, HDC, HGDIOBJ};
use crate::test_util::{CALLBACK_5, ON_CALLBACK, in_own_process};

const TA_UPDATECP: u32 = 1;
const TA_CENTER: u32 = 6;
const TA_BASELINE: u32 = 24;
const TA_RTLREADING: u32 = 256;
const HALFTONE: i32 = 4;
const TRANSPARENT: i32 = 1;
const OPAQUE: i32 = 2;
const RECT_AT: u32 = 0x3e_0000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    let rect: Vec<u8> = [0i32, 0, 100, 100]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, RECT_AT, &rect);
    ctx
}

/// An EMF recording one SetBkMode(TRANSPARENT): EMR_HEADER, EMR_SETBKMODE, EMR_EOF.
fn emf(ctx: &mut Context) -> HGDIOBJ {
    let mdc = gdi32::CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
    assert!(!mdc.is_null());
    gdi32::SetBkMode(ctx, mdc, TRANSPARENT);
    let h = gdi32::CloseEnhMetaFile(ctx, mdc);
    assert!(!h.is_null());
    h
}

/// The DC state eto_emf_enum_proc checks at EMR_HEADER.
fn state(ctx: &mut Context, hdc: HDC) -> (u32, u32, u32, i32, i32, i32, i32, i32) {
    (
        gdi32::GetTextAlign(ctx, hdc),
        gdi32::GetBkColor(ctx, hdc),
        gdi32::GetTextColor(ctx, hdc),
        gdi32::GetROP2(ctx, hdc),
        gdi32::GetArcDirection(ctx, hdc),
        gdi32::GetPolyFillMode(ctx, hdc),
        gdi32::GetStretchBltMode(ctx, hdc),
        gdi32::GetBkMode(ctx, hdc),
    )
}

#[derive(Default)]
struct Seen {
    types: Vec<u32>,
    hdcs: Vec<u32>,
    at_header: Option<(u32, u32, u32, i32, i32, i32, i32, i32)>,
}

/// eto_emf_enum_proc: plays each record (when there is a DC), notes the state at EMR_HEADER,
/// answers `ret`.
fn on_record(seen: &Rc<RefCell<Seen>>, ret: u32) {
    let s = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
            let [hdc, ht, emr, n, _data] = args;
            let kind = ctx.memory.read::<u32>(emr);
            let mut s = s.borrow_mut();
            s.types.push(kind);
            s.hdcs.push(hdc);
            if hdc != 0 {
                let hdc = HDC::from_raw(hdc);
                assert!(gdi32::PlayEnhMetaFileRecord(ctx, hdc, ht, emr, n));
                if kind == 1 {
                    s.at_header = Some(state(ctx, hdc));
                }
            }
            ctx.cpu.regs.eax = ret;
        }))
    });
}

#[test]
fn enum_enh_metafile_state() {
    in_own_process(concat!(module_path!(), "::enum_enh_metafile_state"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let hmf = emf(ctx);
        let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let align = TA_UPDATECP | TA_CENTER | TA_BASELINE | TA_RTLREADING;
        gdi32::SetTextAlign(ctx, hdc, align);
        gdi32::SetBkColor(ctx, hdc, 0x0000_00ff);
        gdi32::SetTextColor(ctx, hdc, 0x0000_ff00);
        gdi32::SetROP2(ctx, hdc, Ok(gdi32::R2::NOT));
        assert_eq!(
            gdi32::SetArcDirection(ctx, hdc, gdi32::AD_CLOCKWISE),
            gdi32::AD_COUNTERCLOCKWISE
        );
        gdi32::SetPolyFillMode(ctx, hdc, gdi32::WINDING);
        gdi32::SetStretchBltMode(ctx, hdc, HALFTONE);
        gdi32::SetBkMode(ctx, hdc, OPAQUE);

        let seen = Rc::new(RefCell::new(Seen::default()));
        on_record(&seen, 1);
        let ret = gdi32::EnumEnhMetaFile(ctx, hdc, hmf, CALLBACK_5, 0x1234, RECT_AT);
        assert_ne!(ret, 0, "EnumEnhMetaFile error");
        // EMR_HEADER: the playback defaults; GetBkMode isn't reset.
        assert_eq!(
            seen.borrow().at_header,
            Some((0, 0x00ff_ffff, 0, 13, 1, 1, 1, OPAQUE))
        );
        assert_eq!(seen.borrow().types, [1, 18, 14]);
        // Put back, apart from the BkMode the metafile set.
        let after = state(ctx, hdc);
        assert_eq!(
            (
                after.0, after.1, after.2, after.3, after.4, after.5, after.6
            ),
            (align, 0xff, 0xff00, 6, 2, 2, HALFTONE)
        );
        assert_eq!(after.7, TRANSPARENT);

        // A valid DC needs a rectangle; a NULL one doesn't.
        crate::kernel32::set_last_error(0xdead_beef);
        assert_eq!(gdi32::EnumEnhMetaFile(ctx, hdc, hmf, CALLBACK_5, 0, 0), 0);
        assert_eq!(crate::kernel32::last_error(), 87);
        seen.borrow_mut().hdcs.clear();
        assert_ne!(
            gdi32::EnumEnhMetaFile(ctx, HDC::null(), hmf, CALLBACK_5, 0, 0),
            0
        );
        assert_eq!(seen.borrow().hdcs, [0, 0, 0]);

        // Not an EMF: ERROR_INVALID_HANDLE.
        crate::kernel32::set_last_error(0xdead_beef);
        assert_eq!(
            gdi32::EnumEnhMetaFile(ctx, hdc, HGDIOBJ::from_raw(0x1234), CALLBACK_5, 0, RECT_AT),
            0
        );
        assert_eq!(crate::kernel32::last_error(), 6);

        // The callback's 0 ends the walk and is the answer.
        seen.borrow_mut().types.clear();
        on_record(&seen, 0);
        assert_eq!(
            gdi32::EnumEnhMetaFile(ctx, hdc, hmf, CALLBACK_5, 0, RECT_AT),
            0
        );
        assert_eq!(seen.borrow().types, [1]);
    });
}

#[test]
fn play_enh_metafile_plays_records() {
    in_own_process(
        concat!(module_path!(), "::play_enh_metafile_plays_records"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hmf = emf(ctx);
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            gdi32::SetBkColor(ctx, hdc, 0x0000_00ff);
            assert!(gdi32::PlayEnhMetaFile(ctx, hdc, hmf, RECT_AT));
            assert_eq!(gdi32::GetBkMode(ctx, hdc), TRANSPARENT);
            assert_eq!(gdi32::GetBkColor(ctx, hdc), 0xff);
            assert!(!gdi32::PlayEnhMetaFile(ctx, hdc, hmf, 0));
            assert!(!gdi32::PlayEnhMetaFileRecord(ctx, hdc, 0, 0, 0));
        },
    );
}

#[test]
fn arc_direction_and_metafile_save_dc() {
    in_own_process(
        concat!(module_path!(), "::arc_direction_and_metafile_save_dc"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            assert_eq!(gdi32::GetArcDirection(ctx, hdc), gdi32::AD_COUNTERCLOCKWISE);
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(gdi32::SetArcDirection(ctx, hdc, 3), 0);
            assert_eq!(crate::kernel32::last_error(), 87);
            assert_eq!(gdi32::GetArcDirection(ctx, HDC::from_raw(0xdead)), 0);

            // A WMF DC has no DC attributes: 0. Its SaveDC records and answers 1 each time.
            let wmf = gdi32::CreateMetaFileA(ctx, 0);
            assert_eq!(gdi32::SetArcDirection(ctx, wmf, gdi32::AD_CLOCKWISE), 0);
            assert_eq!(gdi32::GetArcDirection(ctx, wmf), 0);
            assert_eq!(gdi32::SaveDC(ctx, wmf), 1);
            assert_eq!(gdi32::SaveDC(ctx, wmf), 1);
            assert!(gdi32::RestoreDC(ctx, wmf, -1));

            // An EMF DC keeps the direction (and records it).
            let mdc = gdi32::CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
            assert_eq!(
                gdi32::SetArcDirection(ctx, mdc, gdi32::AD_CLOCKWISE),
                gdi32::AD_COUNTERCLOCKWISE
            );
            assert_eq!(gdi32::GetArcDirection(ctx, mdc), gdi32::AD_CLOCKWISE);
            assert_eq!(gdi32::SaveDC(ctx, mdc), 1);
            assert!(gdi32::RestoreDC(ctx, mdc, 1));
            assert!(!gdi32::RestoreDC(ctx, mdc, 1));
        },
    );
}

/// A callback address that isn't code: the walk stops with FALSE (Windows would fault calling
/// it) and the DC's state is put back, instead of a panic.
#[test]
fn enum_enh_metafile_bad_callback() {
    in_own_process(
        concat!(module_path!(), "::enum_enh_metafile_bad_callback"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hmf = emf(ctx);
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            gdi32::SetBkColor(ctx, hdc, 0x0000_00ff);
            let before = state(ctx, hdc);
            assert_eq!(gdi32::EnumEnhMetaFile(ctx, hdc, hmf, 0, 0, RECT_AT), 0);
            assert_eq!(state(ctx, hdc), before);
            assert_eq!(gdi32::EnumEnhMetaFile(ctx, HDC::null(), hmf, 0, 0, 0), 0);
        },
    );
}

/// The palettes in this process.
fn palettes() -> usize {
    gdi32::lock()
        .objects
        .iter()
        .filter(|(_, o)| matches!(o, gdi32::Object::Palette(_)))
        .count()
}

/// An EMF that creates, selects and realizes a palette (metafile.c test_emf_palette's
/// recording): each play deletes the palette it made, and the DC's own palette is selected
/// again after the play.
#[test]
fn play_enh_metafile_palette_not_leaked() {
    in_own_process(
        concat!(module_path!(), "::play_enh_metafile_palette_not_leaked"),
        || {
            const LOGPAL_AT: u32 = 0x3d_0000;
            const OBJ_PAL: u32 = 5;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mut lp = vec![0x00, 0x03, 8, 0];
            for i in 0..8u8 {
                lp.extend_from_slice(&[0x10 + i * 0x10, 0x20 + i * 0x10, 0x30 + i * 0x10, 0x04]);
            }
            assert!(crate::guest::write_bytes(&mut ctx.memory, LOGPAL_AT, &lp));
            let pal = gdi32::CreatePalette(ctx, LOGPAL_AT);
            assert!(!pal.is_null());
            let mdc = gdi32::CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
            assert!(!gdi32::SelectPalette(ctx, mdc, pal, false).is_null());
            gdi32::RealizePalette(ctx, mdc);
            let hmf = gdi32::CloseEnhMetaFile(ctx, mdc);
            assert!(!hmf.is_null());

            let default = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::DEFAULT_PALETTE));
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let n = palettes();
            for _ in 0..2 {
                assert!(gdi32::PlayEnhMetaFile(ctx, hdc, hmf, RECT_AT));
                assert_eq!(palettes(), n);
                assert_eq!(gdi32::GetCurrentObject(ctx, hdc, OBJ_PAL), default);
            }
            // A DC with its own palette gets it back.
            gdi32::SelectPalette(ctx, hdc, pal, false);
            assert!(gdi32::PlayEnhMetaFile(ctx, hdc, hmf, RECT_AT));
            assert_eq!(palettes(), n);
            assert_eq!(gdi32::GetCurrentObject(ctx, hdc, OBJ_PAL), pal);
        },
    );
}

/// rclFrame (issue 1861): the frame CreateEnhMetaFile was given is kept; without one, Wine's
/// CloseEnhMetaFile (dlls/gdi32/emfdc.c) works it out from the bounds, (0, 0, -1, -1) when
/// nothing was drawn, in .01 mm: bound * szlMillimeters * 100 / szlDevice (C division).
#[test]
fn emf_frame() {
    in_own_process(concat!(module_path!(), "::emf_frame"), || {
        const BITS: u32 = 0x3d_0000;
        let mut ctx = setup();
        let ctx = &mut ctx;
        let header = |ctx: &mut Context, hmf: HGDIOBJ| -> Vec<i32> {
            assert!(gdi32::GetEnhMetaFileBits(ctx, hmf, 0x1000, BITS) >= 88);
            (0..22)
                .map(|i| ctx.memory.read::<i32>(BITS + 4 * i))
                .collect()
        };
        let hmf = emf(ctx);
        let h = header(ctx, hmf);
        let (dev, mm) = ([h[18], h[19]], [h[20], h[21]]);
        assert_eq!(&h[2..6], &[0, 0, -1, -1]); // rclBounds
        let to = |v: i32, i: usize| v * mm[i] * 100 / dev[i].max(1) * i32::from(dev[i] != 0);
        assert_eq!(&h[6..10], &[0, 0, to(-1, 0), to(-1, 1)]);

        // A frame given (RECT_AT: 0, 0, 100, 100) is kept.
        let mdc = gdi32::CreateEnhMetaFileA(ctx, HDC::null(), 0, RECT_AT, 0);
        let hmf = gdi32::CloseEnhMetaFile(ctx, mdc);
        assert_eq!(&header(ctx, hmf)[6..10], &[0, 0, 100, 100]);
    });
}

/// PlayEnhMetaFileRecord of EMR_SETPIXELV: SetPixelV at the record's point with its colour
/// (Wine: dlls/gdi32/enhmetafile.c PlayEnhMetaFileRecord), into an 8x8 32-bit DIB section, whose
/// pixel for COLORREF 0x030201 (R 1, G 2, B 3) is 0x010203.
#[test]
fn play_set_pixel_v_record() {
    in_own_process(concat!(module_path!(), "::play_set_pixel_v_record"), || {
        const INFO: u32 = 0x3e_1000;
        const BITS_OUT: u32 = 0x3e_2000;
        const REC: u32 = 0x3e_3000;
        let mut ctx = setup();
        let ctx = &mut ctx;
        ctx.memory
            .write::<[u32; 3]>(INFO, [40, 8, 8u32.wrapping_neg()]);
        ctx.memory.write::<[u16; 2]>(INFO + 12, [1, 32]);
        ctx.memory.write::<[u32; 6]>(INFO + 16, [0; 6]);
        let dib = gdi32::CreateDIBSection(
            ctx,
            HDC::null(),
            crate::Ptr::new(INFO),
            0,
            crate::Ptr::new(BITS_OUT),
            0,
            0,
        );
        assert!(!dib.is_null());
        let bits = ctx.memory.read::<u32>(BITS_OUT);
        let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        gdi32::SelectObject(ctx, hdc, dib);
        ctx.memory
            .write::<[u32; 5]>(REC, [15, 20, 2, 3, 0x0003_0201]);
        assert!(gdi32::PlayEnhMetaFileRecord(ctx, hdc, 0, REC, 0));
        assert_eq!(ctx.memory.read::<u32>(bits + (3 * 8 + 2) * 4), 0x0001_0203);
    });
}
