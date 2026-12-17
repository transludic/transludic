//! PlayMetaFile, EnumMetaFile, PlayMetaFileRecord and SetWinMetaFileBits. Ported from Wine's
//! dlls/gdi32/tests/metafile.c test_PlayMetaFile (a WMF played on a WMF DC records its records
//! again; EnumMetaFile's walk) and test_SetWinMetaFileBits (the conversion gives an EMF); the
//! other expectations are Wine's dlls/gdi32/metafile.c PlayMetaFile, EnumMetaFile and
//! PlayMetaFileRecord (each record's call, the handle table and its cleanup, the answers) and
//! dlls/gdi32/enhmetafile.c SetWinMetaFileBits (the GDICOMMENT_WINDOWS_METAFILE comment first),
//! with the records laid out as [MS-WMF] 2.3 gives them.

use std::cell::RefCell;
use std::rc::Rc;

use runtime::Context;

use crate::gdi32::{self, HDC, HGDIOBJ};
use crate::test_util::{CALLBACK_5, ON_CALLBACK, in_own_process};

const WMF_AT: u32 = 0x3e_0000;
const OUT_AT: u32 = 0x3d_0000;
const OBJ_PEN: u32 = 1;
const MM_ANISOTROPIC: i32 = 8;
const TA_BASELINE: u32 = 24;
const TRANSPARENT: u16 = 1;

const META_SETBKMODE: u16 = 0x0102;
const META_SETMAPMODE: u16 = 0x0103;
const META_SETTEXTALIGN: u16 = 0x012e;
const META_SELECTOBJECT: u16 = 0x012d;
const META_SELECTCLIPREGION: u16 = 0x012c;
const META_SETBKCOLOR: u16 = 0x0201;
const META_SETWINDOWEXT: u16 = 0x020c;
const META_CREATEPENINDIRECT: u16 = 0x02fa;
const META_CREATEREGION: u16 = 0x06ff;
const META_POLYGON: u16 = 0x0324;
const META_ESCAPE: u16 = 0x0626;
const META_DRAWTEXT: u16 = 0x062f;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A record: rdSize (words), rdFunction, rdParm.
fn record(function: u16, params: &[u16]) -> Vec<u8> {
    let mut r = (params.len() as u32 + 3).to_le_bytes().to_vec();
    r.extend(function.to_le_bytes());
    r.extend(params.iter().flat_map(|p| p.to_le_bytes()));
    r
}

/// A memory WMF (METAHEADER, the records, META_EOF) with `objects` handle slots.
fn wmf_bytes(objects: u16, records: &[Vec<u8>]) -> Vec<u8> {
    let mut body: Vec<u8> = records.concat();
    body.extend(record(0, &[]));
    let words = (18 + body.len()) as u32 / 2;
    let mut v = Vec::new();
    for w in [1u16, 9, 0x300] {
        v.extend(w.to_le_bytes());
    }
    v.extend(words.to_le_bytes());
    v.extend(objects.to_le_bytes());
    v.extend(8u32.to_le_bytes());
    v.extend(0u16.to_le_bytes());
    v.extend(body);
    v
}

/// The bytes in guest memory and a metafile made of them (SetMetaFileBitsEx).
fn wmf(ctx: &mut Context, bytes: &[u8]) -> HGDIOBJ {
    crate::guest::write_bytes(&mut ctx.memory, WMF_AT, bytes);
    let h = gdi32::SetMetaFileBitsEx(ctx, bytes.len() as u32, WMF_AT);
    assert!(!h.is_null());
    h
}

/// SETBKCOLOR, SETTEXTALIGN, SETMAPMODE, SETWINDOWEXT (100x50), CREATEPENINDIRECT (red,
/// width 3), SELECTOBJECT of it.
fn state_records() -> Vec<Vec<u8>> {
    vec![
        record(META_SETBKCOLOR, &[0x2233, 0x0011]),
        record(META_SETTEXTALIGN, &[TA_BASELINE as u16]),
        record(META_SETMAPMODE, &[MM_ANISOTROPIC as u16]),
        record(META_SETWINDOWEXT, &[50, 100]),
        record(META_CREATEPENINDIRECT, &[0, 3, 0, 0x00ff, 0]),
        record(META_SELECTOBJECT, &[0]),
    ]
}

fn rd16(ctx: &Context, at: u32) -> u16 {
    u16::from_le_bytes(
        crate::guest::bytes(&ctx.memory, at, 2)
            .unwrap()
            .try_into()
            .unwrap(),
    )
}

fn rd32(ctx: &Context, at: u32) -> u32 {
    u32::from_le_bytes(
        crate::guest::bytes(&ctx.memory, at, 4)
            .unwrap()
            .try_into()
            .unwrap(),
    )
}

#[test]
fn play_metafile_plays_records_and_puts_the_pen_back() {
    in_own_process(
        concat!(
            module_path!(),
            "::play_metafile_plays_records_and_puts_the_pen_back"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hmf = wmf(ctx, &wmf_bytes(1, &state_records()));
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let pen = gdi32::GetCurrentObject(ctx, dc, OBJ_PEN);
            assert!(gdi32::PlayMetaFile(ctx, dc, hmf));
            assert_eq!(gdi32::GetBkColor(ctx, dc), 0x0011_2233);
            assert_eq!(gdi32::GetTextAlign(ctx, dc), TA_BASELINE);
            assert_eq!(gdi32::GetMapMode(ctx, dc), MM_ANISOTROPIC);
            assert!(gdi32::GetWindowExtEx(ctx, dc, OUT_AT));
            assert_eq!((rd32(ctx, OUT_AT), rd32(ctx, OUT_AT + 4)), (100, 50));
            // PlayMetaFile selects the DC's pen back.
            assert_eq!(gdi32::GetCurrentObject(ctx, dc, OBJ_PEN), pen);

            // Not a WMF: FALSE, ERROR_INVALID_HANDLE.
            crate::kernel32::set_last_error(0xdead_beef);
            assert!(!gdi32::PlayMetaFile(ctx, dc, HGDIOBJ::from_raw(0x1234)));
            assert_eq!(crate::kernel32::last_error(), 6);
        },
    );
}

#[derive(Default)]
struct Seen {
    functions: Vec<u16>,
    handles: Vec<u32>,
    /// The handle table's slot 0 after each record (played when the walk has a DC).
    slot0: Vec<u32>,
}

/// An MFENUMPROC noting each record, playing it on the DC (if any) with PlayMetaFileRecord,
/// answering 0 once `stop_after` records were seen.
fn on_record(seen: &Rc<RefCell<Seen>>, stop_after: usize) {
    let s = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
            let [hdc, ht, mr, n, _data] = args;
            let mut s = s.borrow_mut();
            s.functions.push(rd16(ctx, mr + 4));
            s.handles.push(n);
            if hdc != 0 {
                assert!(gdi32::PlayMetaFileRecord(
                    ctx,
                    HDC::from_raw(hdc),
                    ht,
                    mr,
                    n
                ));
            }
            s.slot0.push(rd32(ctx, ht));
            ctx.cpu.regs.eax = u32::from(s.functions.len() < stop_after);
        }))
    });
}

#[test]
fn enum_metafile_walks_until_the_callback_answers_0() {
    in_own_process(
        concat!(
            module_path!(),
            "::enum_metafile_walks_until_the_callback_answers_0"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hmf = wmf(ctx, &wmf_bytes(1, &state_records()));
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());

            // Every record but META_EOF, with mtNoObjects; the pen made in slot 0 is deleted after.
            let seen = Rc::new(RefCell::new(Seen::default()));
            on_record(&seen, usize::MAX);
            assert!(gdi32::EnumMetaFile(ctx, dc, hmf, CALLBACK_5, 0));
            let s = seen.borrow();
            assert_eq!(
                s.functions,
                [
                    META_SETBKCOLOR,
                    META_SETTEXTALIGN,
                    META_SETMAPMODE,
                    META_SETWINDOWEXT,
                    META_CREATEPENINDIRECT,
                    META_SELECTOBJECT
                ]
            );
            assert!(s.handles.iter().all(|&n| n == 1));
            let pen = *s.slot0.last().unwrap();
            assert_ne!(pen, 0);
            assert_eq!(gdi32::GetObjectType(ctx, HGDIOBJ::from_raw(pen)), 0);
            drop(s);

            // A NULL DC is walked; an answer of 0 ends the walk, FALSE.
            let seen = Rc::new(RefCell::new(Seen::default()));
            on_record(&seen, 2);
            assert!(!gdi32::EnumMetaFile(ctx, HDC::null(), hmf, CALLBACK_5, 0));
            assert_eq!(
                seen.borrow().functions,
                [META_SETBKCOLOR, META_SETTEXTALIGN]
            );

            crate::kernel32::set_last_error(0xdead_beef);
            assert!(!gdi32::EnumMetaFile(
                ctx,
                dc,
                HGDIOBJ::from_raw(0x1234),
                CALLBACK_5,
                0
            ));
            assert_eq!(crate::kernel32::last_error(), 6);
        },
    );
}

#[test]
fn play_metafile_on_a_wmf_dc_records_again() {
    in_own_process(
        concat!(module_path!(), "::play_metafile_on_a_wmf_dc_records_again"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hmf = wmf(
                ctx,
                &wmf_bytes(0, &[record(META_SETBKMODE, &[TRANSPARENT])]),
            );
            let metadc = gdi32::CreateMetaFileW(ctx, 0);
            assert!(!metadc.is_null());
            assert!(gdi32::PlayMetaFile(ctx, metadc, hmf));
            assert!(gdi32::DeleteMetaFile(ctx, hmf));
            let hmf = gdi32::CloseMetaFile(ctx, metadc);
            assert!(!hmf.is_null());

            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let seen = Rc::new(RefCell::new(Seen::default()));
            on_record(&seen, usize::MAX);
            assert!(gdi32::EnumMetaFile(ctx, dc, hmf, CALLBACK_5, 0));
            assert_eq!(seen.borrow().functions, [META_SETBKMODE]);
        },
    );
}

#[test]
fn play_meta_file_record_answers() {
    in_own_process(
        concat!(module_path!(), "::play_meta_file_record_answers"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let play = |ctx: &mut Context, r: Vec<u8>| {
                crate::guest::write_bytes(&mut ctx.memory, WMF_AT, &r);
                gdi32::PlayMetaFileRecord(ctx, dc, OUT_AT, WMF_AT, 0)
            };
            // Known but unimplemented (Wine's META_UNIMP), or not drawn here: TRUE.
            assert!(play(ctx, record(META_DRAWTEXT, &[0; 8])));
            assert!(play(ctx, record(META_POLYGON, &[1, 0, 0])));
            // Unknown: FALSE. META_ESCAPE GETSCALINGFACTOR: FALSE.
            assert!(!play(ctx, record(0x0999, &[])));
            assert!(!play(ctx, record(META_ESCAPE, &[14, 0])));
        },
    );
}

#[test]
fn create_region_and_select_clip_region() {
    in_own_process(
        concat!(module_path!(), "::create_region_and_select_clip_region"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            // A 32x32 surface: the clip box lies within the DC's bitmap.
            let bm = gdi32::CreateBitmap(ctx, 32, 32, 1, 32, 0);
            gdi32::SelectObject(ctx, dc, bm);
            let ht = OUT_AT;
            crate::guest::fill(&mut ctx.memory, ht, 8, 0);
            let play = |ctx: &mut Context, r: Vec<u8>| {
                crate::guest::write_bytes(&mut ctx.memory, WMF_AT, &r);
                assert!(gdi32::PlayMetaFileRecord(ctx, dc, ht, WMF_AT, 2));
            };
            // A pen takes slot 0, so the region is slot 1 (SELECTCLIPREGION 0 selects NULL).
            play(ctx, record(META_CREATEPENINDIRECT, &[0, 1, 0, 0, 0]));
            // [MS-WMF] 2.2.1.5 Region: nextInChain, ObjectType, ObjectCount, RegionSize,
            // ScanCount 1, maxScan, BoundingRectangle; the scan: count 2, top 10, bottom 20,
            // left 5, right 15, count 2.
            play(
                ctx,
                record(
                    META_CREATEREGION,
                    &[0, 6, 0, 0, 34, 1, 2, 5, 10, 15, 20, 2, 10, 20, 5, 15, 2],
                ),
            );
            assert_ne!(rd32(ctx, ht + 4), 0);
            play(ctx, record(META_SELECTCLIPREGION, &[1]));
            assert_eq!(
                gdi32::GetClipBox(ctx, dc, crate::Ptr::new(WMF_AT + 0x100)),
                2
            );
            let r: Vec<u32> = (0..4).map(|i| rd32(ctx, WMF_AT + 0x100 + i * 4)).collect();
            assert_eq!(r, [5, 10, 15, 20]);
        },
    );
}

/// The records of the EMF `h` as (type, offset).
fn emf_records(ctx: &mut Context, h: HGDIOBJ) -> Vec<(u32, u32)> {
    let n = gdi32::GetEnhMetaFileBits(ctx, h, 0, 0);
    assert_eq!(gdi32::GetEnhMetaFileBits(ctx, h, n, OUT_AT), n);
    let mut v = Vec::new();
    let mut at = 0;
    while at < n {
        v.push((rd32(ctx, OUT_AT + at), at));
        at += rd32(ctx, OUT_AT + at + 4).max(8);
    }
    v
}

#[test]
fn set_win_metafile_bits_puts_the_wmf_in_a_comment_and_plays_it() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_win_metafile_bits_puts_the_wmf_in_a_comment_and_plays_it"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let bytes = wmf_bytes(0, &[record(META_SETBKMODE, &[TRANSPARENT])]);
            crate::guest::write_bytes(&mut ctx.memory, WMF_AT, &bytes);
            let size = bytes.len() as u32;

            // No METAFILEPICT: MM_ANISOTROPIC. The header, then the comment: EMR_GDICOMMENT,
            // GDICOMMENT_IDENTIFIER, GDICOMMENT_WINDOWS_METAFILE, version 0x300, checksum and
            // flags 0, the WMF's size and bytes; the played SetBkMode; EMR_EOF last.
            let emf = gdi32::SetWinMetaFileBits(ctx, size, WMF_AT, HDC::null(), 0);
            assert!(!emf.is_null(), "SetWinMetaFileBits failed");
            let recs = emf_records(ctx, emf);
            assert_eq!(recs.first().map(|r| r.0), Some(1));
            let (kind, at) = recs[1];
            assert_eq!(kind, 70);
            let c = OUT_AT + at;
            assert_eq!(rd32(ctx, c + 4), 12 + ((24 + size + 3) & !3));
            assert_eq!(rd32(ctx, c + 8), 24 + size);
            let head: Vec<u32> = (0..6).map(|i| rd32(ctx, c + 12 + i * 4)).collect();
            assert_eq!(head, [0x4349_4447, 0x8000_0001, 0x300, 0, 0, size]);
            let copied = crate::guest::bytes(&ctx.memory, c + 36, bytes.len()).unwrap();
            assert_eq!(copied, &bytes[..]);
            assert!(recs.iter().any(|r| r.0 == 18), "SetBkMode not played");
            assert_eq!(recs.last().map(|r| r.0), Some(14));
            assert!(gdi32::DeleteEnhMetaFile(ctx, emf));

            // MM_TEXT: no comment.
            let mfp: Vec<u8> = [1i32, 0, 0, 0]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, WMF_AT + 0x800, &mfp);
            let emf = gdi32::SetWinMetaFileBits(ctx, size, WMF_AT, HDC::null(), WMF_AT + 0x800);
            assert!(!emf.is_null());
            assert!(emf_records(ctx, emf).iter().all(|r| r.0 != 70));

            // Bits SetMetaFileBitsEx refuses (an odd size): NULL.
            assert!(gdi32::SetWinMetaFileBits(ctx, size - 1, WMF_AT, HDC::null(), 0).is_null());
        },
    );
}

#[test]
fn play_metafile_selects_the_palette_back() {
    in_own_process(
        concat!(module_path!(), "::play_metafile_selects_the_palette_back"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // META_CREATEPALETTE (LOGPALETTE: version 0x300, one red entry), META_SELECTPALETTE
            // (bForceBackground 0, slot 0), META_REALIZEPALETTE: what a WMF DC records.
            let records = [
                record(0x00f7, &[0x300, 1, 0x00ff, 0]),
                record(0x0234, &[0, 0]),
                record(0x0035, &[]),
            ];
            let hmf = wmf(ctx, &wmf_bytes(1, &records));
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let def = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::DEFAULT_PALETTE));
            assert!(gdi32::PlayMetaFile(ctx, dc, hmf));
            // Wine's PlayMetaFile selects the saved palette back before deleting the table's.
            assert_eq!(gdi32::SelectPalette(ctx, dc, def, false), def);
        },
    );
}

#[test]
fn play_meta_file_record_draws_and_creates() {
    in_own_process(
        concat!(module_path!(), "::play_meta_file_record_draws_and_creates"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let bm = gdi32::CreateBitmap(ctx, 32, 32, 1, 32, 0);
            gdi32::SelectObject(ctx, dc, bm);
            let ht = OUT_AT;
            crate::guest::fill(&mut ctx.memory, ht, 8, 0);
            let play = |ctx: &mut Context, r: Vec<u8>| {
                crate::guest::write_bytes(&mut ctx.memory, WMF_AT, &r);
                assert!(gdi32::PlayMetaFileRecord(ctx, dc, ht, WMF_AT, 2));
            };
            // META_PATBLT (rop, h, w, y, x): WHITENESS over the bitmap.
            play(ctx, record(0x061d, &[0x0062, 0x00ff, 32, 32, 0, 0]));
            assert_eq!(gdi32::GetPixel(ctx, dc, 3, 4), 0x00ff_ffff);
            // META_SETPIXEL (color, y, x).
            play(ctx, record(0x041f, &[0x00ff, 0x0000, 4, 3]));
            assert_eq!(gdi32::GetPixel(ctx, dc, 3, 4), 0x0000_00ff);
            // META_MOVETO (y, x), then META_LINETO: the current position follows.
            play(ctx, record(0x0214, &[7, 5]));
            play(ctx, record(0x0213, &[9, 8]));
            assert!(gdi32::GetCurrentPositionEx(
                ctx,
                dc,
                crate::Ptr::new(WMF_AT + 0x100)
            ));
            assert_eq!(
                (rd32(ctx, WMF_AT + 0x100), rd32(ctx, WMF_AT + 0x104)),
                (8, 9)
            );
            // META_CREATEBRUSHINDIRECT (BS_SOLID, red) and META_CREATEFONTINDIRECT (height
            // -12, "Arial") fill slots 0 and 1: a brush (OBJ_BRUSH) and a font (OBJ_FONT).
            play(ctx, record(0x02fc, &[0, 0x00ff, 0, 0]));
            let mut font = vec![(-12i16) as u16, 0, 0, 0, 400, 0, 0, 0, 0];
            let face = *b"Arial\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
            font.extend(face.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])));
            play(ctx, record(0x02fb, &font));
            let types: Vec<u32> = (0..2)
                .map(|i| gdi32::GetObjectType(ctx, HGDIOBJ::from_raw(rd32(ctx, ht + i * 4))))
                .collect();
            assert_eq!(types, [2, 6]);
        },
    );
}

/// EnumMetaFile with an lpEnumFunc that isn't code (NULL, or an address nothing was loaded at):
/// Windows faults calling it; here it is refused, FALSE, as EnumEnhMetaFile's walker does,
/// instead of panicking the runtime. Review of gdiwmf f0b2ece8: indirect32 panicked.
#[test]
fn enum_metafile_with_a_callback_that_isnt_code() {
    in_own_process(
        concat!(
            module_path!(),
            "::enum_metafile_with_a_callback_that_isnt_code"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hmf = wmf(ctx, &wmf_bytes(1, &state_records()));
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            for proc_ in [0, 0x0123_4560] {
                assert!(!gdi32::EnumMetaFile(ctx, dc, hmf, proc_, 0), "{proc_:#x}");
            }
        },
    );
}
