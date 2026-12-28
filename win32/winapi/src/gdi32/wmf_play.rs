// SPDX-License-Identifier: LGPL-2.1-or-later
//! Windows metafile (WMF) playback, ported from Wine (contained here so it can be replaced as a
//! unit). PlayMetaFile and EnumMetaFile walk a metafile's records with a handle table in guest
//! memory, and PlayMetaFileRecord plays one record. It plays the records whose GDI call exists
//! here: the DC-state setters, the mapping, SaveDC/RestoreDC, clipping, objects, palettes and
//! regions, MoveTo/LineTo, Rectangle, PatBlt, SetPixel, text, and the DIB blits
//! (META_DIBBITBLT, META_DIBSTRETCHBLT, META_STRETCHDIB, META_SETDIBTODEV). A record whose call
//! doesn't exist here (Arc, Ellipse, Polygon, the region fills, ...) is logged (faked!) and
//! answers TRUE, as Wine's unimplemented ones do. META_BITBLT and META_STRETCHBLT (the old
//! device-dependent-bitmap blits, which Wine plays through CreateBitmap and a memory DC) are
//! skipped the same way: logged (faked!) each time they are met, TRUE. SetWinMetaFileBits turns a WMF into an EMF by
//! playing it on an EMF DC.
//! dlls/gdi32/metafile.c PlayMetaFile, EnumMetaFile, PlayMetaFileRecord, MF_AddHandle,
//! bitmap_info_size, MF_Play_MetaCreateRegion, MF_Play_MetaExtTextOut; dlls/gdi32/enhmetafile.c
//! SetWinMetaFileBits; dlls/gdi32/emfdc.c GdiComment. Copyright the Wine project authors;
//! LGPL-2.1-or-later.
// provenance-file: wine-port dlls/gdi32/metafile.c PlayMetaFile, EnumMetaFile, PlayMetaFileRecord, MF_AddHandle, bitmap_info_size, MF_Play_MetaCreateRegion, MF_Play_MetaExtTextOut; dlls/gdi32/enhmetafile.c SetWinMetaFileBits; dlls/gdi32/emfdc.c GdiComment (LGPL-2.1-or-later)

use runtime::Context;

use super::metafile::{self as mf, MetaKind, Recorder};
use crate::gdi32::{self, COLORREF, HDC, HGDIOBJ, Object};

const ERROR_INVALID_HANDLE: u32 = 6;
const RGN_OR: i32 = 2;
const RGN_COPY: i32 = 5;
const MM_TEXT: i32 = 1;
const MM_ISOTROPIC: i32 = 7;
const MM_ANISOTROPIC: i32 = 8;
const ETO_OPAQUE: u16 = 2;
const ETO_CLIPPED: u16 = 4;
const BI_BITFIELDS: u32 = 3;
const BS_PATTERN: u16 = 3;
const BS_DIBPATTERN: u16 = 5;
/// EMR_GDICOMMENT, and SetWinMetaFileBits' comment: GDICOMMENT_IDENTIFIER ("GDIC"),
/// GDICOMMENT_WINDOWS_METAFILE.
const EMR_GDICOMMENT: u32 = 70;
const GDICOMMENT_IDENTIFIER: u32 = 0x4349_4447;
const GDICOMMENT_WINDOWS_METAFILE: u32 = 0x8000_0001;
/// META_ESCAPE's MFCOMMENT and the escapes PlayMetaFileRecord refuses (FALSE).
const MFCOMMENT: u16 = 15;
const REFUSED_ESCAPES: [u16; 4] = [9, 12, 13, 14]; // SETABORTPROC, GETPHYSPAGESIZE, GETPRINTINGOFFSET, GETSCALINGFACTOR

/// [MS-WMF] 2.1.1.1 RecordType.
mod rt {
    pub const EOF: u16 = 0x0000;
    pub const REALIZEPALETTE: u16 = 0x0035;
    pub const SETPALENTRIES: u16 = 0x0037;
    pub const SETBKMODE: u16 = 0x0102;
    pub const SETMAPMODE: u16 = 0x0103;
    pub const SETROP2: u16 = 0x0104;
    pub const SETRELABS: u16 = 0x0105;
    pub const SETPOLYFILLMODE: u16 = 0x0106;
    pub const SETSTRETCHBLTMODE: u16 = 0x0107;
    pub const SETTEXTCHAREXTRA: u16 = 0x0108;
    pub const SAVEDC: u16 = 0x001e;
    pub const RESTOREDC: u16 = 0x0127;
    pub const INVERTREGION: u16 = 0x012a;
    pub const PAINTREGION: u16 = 0x012b;
    pub const SELECTCLIPREGION: u16 = 0x012c;
    pub const SELECTOBJECT: u16 = 0x012d;
    pub const SETTEXTALIGN: u16 = 0x012e;
    pub const RESIZEPALETTE: u16 = 0x0139;
    pub const DIBCREATEPATTERNBRUSH: u16 = 0x0142;
    pub const RESETDC: u16 = 0x014c;
    pub const STARTDOC: u16 = 0x014d;
    pub const STARTPAGE: u16 = 0x004f;
    pub const ENDPAGE: u16 = 0x0050;
    pub const ABORTDOC: u16 = 0x0052;
    pub const ENDDOC: u16 = 0x005e;
    pub const DELETEOBJECT: u16 = 0x01f0;
    pub const CREATEPALETTE: u16 = 0x00f7;
    pub const CREATEBRUSH: u16 = 0x00f8;
    pub const CREATEPATTERNBRUSH: u16 = 0x01f9;
    pub const CREATEPENINDIRECT: u16 = 0x02fa;
    pub const CREATEFONTINDIRECT: u16 = 0x02fb;
    pub const CREATEBRUSHINDIRECT: u16 = 0x02fc;
    pub const CREATEBITMAPINDIRECT: u16 = 0x02fd;
    pub const CREATEBITMAP: u16 = 0x06fe;
    pub const CREATEREGION: u16 = 0x06ff;
    pub const SETBKCOLOR: u16 = 0x0201;
    pub const SETTEXTCOLOR: u16 = 0x0209;
    pub const SETTEXTJUSTIFICATION: u16 = 0x020a;
    pub const SETWINDOWORG: u16 = 0x020b;
    pub const SETWINDOWEXT: u16 = 0x020c;
    pub const SETVIEWPORTORG: u16 = 0x020d;
    pub const SETVIEWPORTEXT: u16 = 0x020e;
    pub const OFFSETWINDOWORG: u16 = 0x020f;
    pub const OFFSETVIEWPORTORG: u16 = 0x0211;
    pub const LINETO: u16 = 0x0213;
    pub const MOVETO: u16 = 0x0214;
    pub const OFFSETCLIPRGN: u16 = 0x0220;
    pub const FILLREGION: u16 = 0x0228;
    pub const SETMAPPERFLAGS: u16 = 0x0231;
    pub const SELECTPALETTE: u16 = 0x0234;
    pub const POLYGON: u16 = 0x0324;
    pub const POLYLINE: u16 = 0x0325;
    pub const SCALEWINDOWEXT: u16 = 0x0410;
    pub const SCALEVIEWPORTEXT: u16 = 0x0412;
    pub const EXCLUDECLIPRECT: u16 = 0x0415;
    pub const INTERSECTCLIPRECT: u16 = 0x0416;
    pub const ELLIPSE: u16 = 0x0418;
    pub const FLOODFILL: u16 = 0x0419;
    pub const RECTANGLE: u16 = 0x041b;
    pub const SETPIXEL: u16 = 0x041f;
    pub const FRAMEREGION: u16 = 0x0429;
    pub const ANIMATEPALETTE: u16 = 0x0436;
    pub const TEXTOUT: u16 = 0x0521;
    pub const POLYPOLYGON: u16 = 0x0538;
    pub const EXTFLOODFILL: u16 = 0x0548;
    pub const ROUNDRECT: u16 = 0x061c;
    pub const PATBLT: u16 = 0x061d;
    pub const ESCAPE: u16 = 0x0626;
    pub const DRAWTEXT: u16 = 0x062f;
    pub const ARC: u16 = 0x0817;
    pub const PIE: u16 = 0x081a;
    pub const CHORD: u16 = 0x0830;
    pub const BITBLT: u16 = 0x0922;
    pub const DIBBITBLT: u16 = 0x0940;
    pub const EXTTEXTOUT: u16 = 0x0a32;
    pub const STRETCHBLT: u16 = 0x0b23;
    pub const DIBSTRETCHBLT: u16 = 0x0b41;
    pub const SETDIBTODEV: u16 = 0x0d33;
    pub const STRETCHDIB: u16 = 0x0f43;
}

fn rd16(ctx: &Context, addr: u32) -> u16 {
    crate::guest::bytes(&ctx.memory, addr, 2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map_or(0, u16::from_le_bytes)
}

fn rd32(ctx: &Context, addr: u32) -> u32 {
    crate::guest::bytes(&ctx.memory, addr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes)
}

fn wr32(ctx: &mut Context, addr: u32, v: u32) {
    crate::guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes());
}

/// rdParm[i] of the record at `mr` (after rdSize and rdFunction).
fn parm(mr: u32, i: u32) -> u32 {
    mr.wrapping_add(6).wrapping_add(i.wrapping_mul(2))
}

fn word(ctx: &Context, mr: u32, i: u32) -> u16 {
    rd16(ctx, parm(mr, i))
}

/// rdParm[i] as Wine's (SHORT) cast reads it.
fn short(ctx: &Context, mr: u32, i: u32) -> i32 {
    i32::from(word(ctx, mr, i) as i16)
}

/// MAKELONG(rdParm[i], rdParm[i + 1]).
fn long(ctx: &Context, mr: u32, i: u32) -> u32 {
    u32::from(word(ctx, mr, i)) | (u32::from(word(ctx, mr, i.wrapping_add(1))) << 16)
}

/// Guest bytes holding `data` (process heap), for the calls that take a pointer.
fn scratch(ctx: &mut Context, data: &[u8]) -> Option<u32> {
    let len = u32::try_from(data.len()).ok()?.max(4);
    let at = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, len)?;
    crate::guest::write_bytes(&mut ctx.memory, at, data);
    Some(at)
}

fn free(ctx: &mut Context, at: u32) {
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, at);
}

/// Handle table slot `i`'s address, None past the table.
fn slot(ht: u32, handles: u32, i: u16) -> Option<u32> {
    (u32::from(i) < handles).then(|| ht.wrapping_add(u32::from(i).wrapping_mul(4)))
}

fn object(ctx: &Context, ht: u32, handles: u32, i: u16) -> HGDIOBJ {
    HGDIOBJ::from_raw(slot(ht, handles, i).map_or(0, |a| rd32(ctx, a)))
}

/// Wine: MF_AddHandle: the first empty slot takes `h` (a full table drops it).
fn add_handle(ctx: &mut Context, ht: u32, handles: u32, h: HGDIOBJ) {
    if let Some(a) = (0..handles)
        .map(|i| ht.wrapping_add(i.wrapping_mul(4)))
        .find(|&a| rd32(ctx, a) == 0)
    {
        wr32(ctx, a, h.to_raw());
    }
}

/// Wine: bitmap_info_size: the BITMAPINFO's header and colour table, in bytes.
fn bitmap_info_size(ctx: &Context, info: u32, usage: u32) -> u32 {
    let size = rd32(ctx, info);
    let entry = |rgb: u32| if usage == 0 { rgb } else { 2 };
    if size == 12 {
        let bpp = u32::from(rd16(ctx, info.wrapping_add(10)));
        let colors = if bpp <= 8 {
            1u32.checked_shl(bpp).unwrap_or(0)
        } else {
            0
        };
        return 12u32.wrapping_add(colors.wrapping_mul(entry(3)));
    }
    let bpp = u32::from(rd16(ctx, info.wrapping_add(14)));
    let used = rd32(ctx, info.wrapping_add(32));
    let colors = match used {
        0 if bpp <= 8 => 1u32.checked_shl(bpp).unwrap_or(0),
        0 => 0,
        n => n.min(256),
    };
    let masks = if rd32(ctx, info.wrapping_add(16)) == BI_BITFIELDS {
        12
    } else {
        0
    };
    size.max(40u32.wrapping_add(masks))
        .wrapping_add(colors.wrapping_mul(entry(4)))
}

/// What a walk changes on a DC and puts back: the pen and brush, the font (EnumMetaFile), the
/// palette and clip region (PlayMetaFile; the clip None inside: there was none). The objects go
/// back directly, so on an EMF DC (SetWinMetaFileBits) nothing is recorded for the restore,
/// where Wine records the SelectObject/SelectPalette/clip calls; neither is the palette saved
/// there (finding it means a SelectPalette, which an EMF DC would record).
struct Saved {
    pen: (gdi32::HPEN, gdi32::Pen),
    brush: HGDIOBJ,
    font: Option<HGDIOBJ>,
    palette: Option<HGDIOBJ>,
    clip: Option<Option<HGDIOBJ>>,
}

fn save(ctx: &mut Context, hdc: HDC, font: bool, clip: bool) -> Option<Saved> {
    let (pen, brush, f) = {
        let gdi = gdi32::lock();
        let dc = gdi.dcs.get(hdc)?;
        (dc.pen.clone(), dc.brush, dc.font)
    };
    // The selected palette (GetCurrentObject OBJ_PAL isn't answered here): selecting the
    // default one gives it, then it goes back.
    let palette = (clip && mf::meta_kind(hdc).is_none()).then(|| {
        let def = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::DEFAULT_PALETTE));
        let pal = gdi32::SelectPalette(ctx, hdc, def, false);
        gdi32::SelectPalette(ctx, hdc, pal, false);
        pal
    });
    let clip = clip.then(|| {
        let rgn = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
        if gdi32::GetClipRgn(ctx, hdc, rgn) == 1 {
            Some(rgn)
        } else {
            gdi32::DeleteObject(ctx, rgn);
            None
        }
    });
    Some(Saved {
        pen,
        brush,
        font: font.then_some(f),
        palette,
        clip,
    })
}

/// The objects back directly (a DC's default pen, brush and font are null here, which
/// SelectObject can't select back), then the clip region.
fn restore(ctx: &mut Context, hdc: HDC, s: Saved) {
    let reselect = {
        let mut gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get_mut(hdc) else {
            return;
        };
        dc.pen = s.pen;
        dc.brush = s.brush;
        match s.font {
            Some(f) if f != dc.font && f.is_null() => {
                dc.font = f;
                dc.realized = None;
                None
            }
            Some(f) if f != dc.font => Some(f),
            _ => None,
        }
    };
    if let Some(f) = reselect {
        gdi32::SelectObject(ctx, hdc, f);
    }
    if let Some(pal) = s.palette.filter(|p| !p.is_null()) {
        gdi32::SelectPalette(ctx, hdc, pal, false);
    }
    if let Some(clip) = s.clip {
        let rgn = clip.unwrap_or(HGDIOBJ::null());
        gdi32::ExtSelectClipRgn(ctx, hdc, rgn, RGN_COPY);
        if !rgn.is_null() {
            gdi32::DeleteObject(ctx, rgn);
        }
    }
}

/// A metafile's bits copied into guest memory for a walk (Wine's get_metafile_bits copy), with
/// a zeroed handle table of mtNoObjects slots after them.
struct Loaded {
    base: u32,
    /// Bytes: the header's (mtHeaderSize words) and the metafile's (mtSize words).
    header: u32,
    len: u32,
    ht: u32,
    handles: u32,
}

fn load(ctx: &mut Context, hmf: HGDIOBJ) -> Option<Loaded> {
    let m = match gdi32::lock().objects.get(hmf) {
        Some(Object::Metafile(m)) if !m.enhanced => m.clone(),
        _ => {
            crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
            return None;
        }
    };
    let bits = &m.bits;
    let u16_at = |at: usize| {
        bits.get(at..at.saturating_add(2))
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map_or(0, u16::from_le_bytes)
    };
    let mt_size = u32::from(u16_at(6)) | (u32::from(u16_at(8)) << 16);
    let len = mt_size
        .saturating_mul(2)
        .min(u32::try_from(bits.len()).unwrap_or(u32::MAX));
    let handles = u32::from(u16_at(10));
    let table = len.checked_add(3)? & !3;
    let total = table.checked_add(handles.max(1).checked_mul(4)?)?;
    let src = bits.get(..len as usize)?;
    let base = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, total)?;
    crate::guest::fill(&mut ctx.memory, base, total as usize, 0);
    crate::guest::write_bytes(&mut ctx.memory, base, src);
    Some(Loaded {
        base,
        header: u32::from(u16_at(2)).wrapping_mul(2),
        len,
        ht: base.wrapping_add(table),
        handles,
    })
}

/// The objects left in the table deleted, the copy freed.
fn unload(ctx: &mut Context, l: &Loaded) {
    for i in 0..l.handles {
        let h = rd32(ctx, l.ht.wrapping_add(i.wrapping_mul(4)));
        if h != 0 {
            gdi32::DeleteObject(ctx, HGDIOBJ::from_raw(h));
        }
    }
    free(ctx, l.base);
}

fn is_wmf_dc(hdc: HDC) -> bool {
    mf::meta_kind(hdc) == Some(MetaKind::Wmf)
}

/// Wine: dlls/gdi32/metafile.c PlayMetaFile: each record up to META_EOF played (a record of
/// under 3 words ends it); on a DC other than a WMF one the pen, brush and clip region are put
/// back after. FALSE (ERROR_INVALID_HANDLE) for what isn't a WMF.
#[win32_derive::dllexport(nolock)]
pub fn PlayMetaFile(ctx: &mut Context, hdc: HDC, hmf: HGDIOBJ) -> bool {
    let Some(l) = load(ctx, hmf) else {
        return false;
    };
    let saved = if is_wmf_dc(hdc) {
        None
    } else {
        save(ctx, hdc, false, true)
    };
    let mut offset = l.header;
    while offset < l.len {
        let mr = l.base.wrapping_add(offset);
        let size = rd32(ctx, mr);
        if size < 3 {
            break;
        }
        offset = offset.saturating_add(size.saturating_mul(2));
        if rd16(ctx, mr.wrapping_add(4)) == rt::EOF {
            break;
        }
        play_record(ctx, hdc, l.ht, mr, l.handles);
    }
    if let Some(s) = saved {
        restore(ctx, hdc, s);
    }
    unload(ctx, &l);
    true
}

/// Wine: dlls/gdi32/metafile.c EnumMetaFile: each record before META_EOF goes to the guest's
/// MFENUMPROC (hdc, handle table, record, mtNoObjects, data) until it answers 0 (FALSE); the
/// pen, brush and font are put back after. A record of under 3 words ends the walk after its
/// callback (Wine would call it forever). FALSE (ERROR_INVALID_HANDLE) for what isn't a WMF.
#[win32_derive::dllexport(nolock)]
pub fn EnumMetaFile(ctx: &mut Context, hdc: HDC, hmf: HGDIOBJ, proc_: u32, data: u32) -> bool {
    let Some(l) = load(ctx, hmf) else {
        return false;
    };
    let saved = if is_wmf_dc(hdc) {
        None
    } else {
        save(ctx, hdc, true, false)
    };
    let mut result = true;
    let mut offset = l.header;
    while offset < l.len {
        let mr = l.base.wrapping_add(offset);
        if rd16(ctx, mr.wrapping_add(4)) == rt::EOF {
            break;
        }
        let Some(f) = ctx.try_indirect32(proc_) else {
            // Windows faults calling it (as EnumEnhMetaFile's walker, emf_play.rs).
            crate::faked::faked!(
                kind: "refused",
                "gdi32",
                "EnumMetaFile with a callback that isn't code: FALSE (Windows faults)"
            );
            result = false;
            break;
        };
        if ctx.call_guest(f, &[hdc.to_raw(), l.ht, mr, l.handles, data]) == 0 {
            result = false;
            break;
        }
        let size = rd32(ctx, mr);
        if size < 3 {
            crate::faked::faked!(
                "gdi32",
                "EnumMetaFile: a record of under 3 words ends the walk (Wine repeats it forever)"
            );
            break;
        }
        offset = offset.saturating_add(size.saturating_mul(2));
    }
    if let Some(s) = saved {
        restore(ctx, hdc, s);
    }
    unload(ctx, &l);
    result
}

/// Wine: dlls/gdi32/metafile.c PlayMetaFileRecord (the handle table and record in the caller's
/// memory).
#[win32_derive::dllexport(nolock)]
pub fn PlayMetaFileRecord(ctx: &mut Context, hdc: HDC, ht: u32, mr: u32, handles: u32) -> bool {
    play_record(ctx, hdc, ht, mr, handles)
}

/// A record PlayMetaFileRecord knows but doesn't play here: logged, TRUE.
macro_rules! unplayed {
    ($what:literal) => {{
        crate::faked::faked!(
            "gdi32",
            concat!("PlayMetaFileRecord: ", $what, " isn't played (TRUE)")
        );
    }};
}

/// Wine: dlls/gdi32/metafile.c PlayMetaFileRecord. FALSE for a record type it doesn't know.
fn play_record(ctx: &mut Context, hdc: HDC, ht: u32, mr: u32, handles: u32) -> bool {
    if mr == 0 {
        return false;
    }
    let w = |ctx: &Context, i: u32| word(ctx, mr, i);
    let s = |ctx: &Context, i: u32| short(ctx, mr, i);
    let c = |ctx: &Context, i: u32| long(ctx, mr, i);
    match rd16(ctx, mr.wrapping_add(4)) {
        rt::EOF => {}
        rt::DELETEOBJECT => {
            if let Some(a) = slot(ht, handles, w(ctx, 0)) {
                let h = HGDIOBJ::from_raw(rd32(ctx, a));
                gdi32::DeleteObject(ctx, h);
                wr32(ctx, a, 0);
            }
        }
        rt::SETBKCOLOR => {
            gdi32::SetBkColor(ctx, hdc, c(ctx, 0));
        }
        rt::SETBKMODE => {
            gdi32::SetBkMode(ctx, hdc, i32::from(w(ctx, 0)));
        }
        rt::SETMAPMODE => {
            gdi32::SetMapMode(ctx, hdc, i32::from(w(ctx, 0)));
        }
        rt::SETROP2 => {
            gdi32::SetROP2(ctx, hdc, gdi32::R2::try_from(u32::from(w(ctx, 0))));
        }
        rt::SETPOLYFILLMODE => {
            gdi32::SetPolyFillMode(ctx, hdc, i32::from(w(ctx, 0)));
        }
        rt::SETSTRETCHBLTMODE => {
            gdi32::SetStretchBltMode(ctx, hdc, i32::from(w(ctx, 0)));
        }
        rt::SETTEXTCOLOR => {
            gdi32::SetTextColor(ctx, hdc, c(ctx, 0));
        }
        rt::SETTEXTALIGN => {
            gdi32::SetTextAlign(ctx, hdc, u32::from(w(ctx, 0)));
        }
        rt::SETTEXTCHAREXTRA => {
            gdi32::SetTextCharacterExtra(ctx, hdc, s(ctx, 0));
        }
        rt::SETTEXTJUSTIFICATION => {
            gdi32::SetTextJustification(ctx, hdc, s(ctx, 1), s(ctx, 0));
        }
        rt::SETWINDOWORG => {
            gdi32::SetWindowOrgEx(ctx, hdc, s(ctx, 1), s(ctx, 0), 0);
        }
        rt::SETWINDOWEXT => {
            gdi32::SetWindowExtEx(ctx, hdc, s(ctx, 1), s(ctx, 0), 0);
        }
        rt::SETVIEWPORTORG => {
            gdi32::SetViewportOrgEx(ctx, hdc, s(ctx, 1), s(ctx, 0), 0);
        }
        rt::SETVIEWPORTEXT => {
            gdi32::SetViewportExtEx(ctx, hdc, s(ctx, 1), s(ctx, 0), 0);
        }
        rt::OFFSETWINDOWORG => {
            gdi32::OffsetWindowOrgEx(ctx, hdc, s(ctx, 1), s(ctx, 0), 0);
        }
        rt::OFFSETVIEWPORTORG => {
            gdi32::OffsetViewportOrgEx(ctx, hdc, s(ctx, 1), s(ctx, 0), 0);
        }
        rt::SCALEWINDOWEXT => {
            let [a, b, d, e] = [s(ctx, 3), s(ctx, 2), s(ctx, 1), s(ctx, 0)];
            gdi32::ScaleWindowExtEx(ctx, hdc, a, b, d, e, 0);
        }
        rt::SCALEVIEWPORTEXT => {
            let [a, b, d, e] = [s(ctx, 3), s(ctx, 2), s(ctx, 1), s(ctx, 0)];
            gdi32::ScaleViewportExtEx(ctx, hdc, a, b, d, e, 0);
        }
        rt::LINETO => {
            gdi32::LineTo(ctx, hdc, s(ctx, 1), s(ctx, 0));
        }
        rt::MOVETO => {
            gdi32::MoveToEx(ctx, hdc, s(ctx, 1), s(ctx, 0), crate::Ptr::new(0));
        }
        rt::EXCLUDECLIPRECT => {
            let [a, b, d, e] = [s(ctx, 3), s(ctx, 2), s(ctx, 1), s(ctx, 0)];
            gdi32::ExcludeClipRect(ctx, hdc, a, b, d, e);
        }
        rt::INTERSECTCLIPRECT => {
            let [a, b, d, e] = [s(ctx, 3), s(ctx, 2), s(ctx, 1), s(ctx, 0)];
            gdi32::IntersectClipRect(ctx, hdc, a, b, d, e);
        }
        rt::OFFSETCLIPRGN => {
            gdi32::OffsetClipRgn(ctx, hdc, s(ctx, 1), s(ctx, 0));
        }
        rt::RECTANGLE => {
            let [a, b, d, e] = [s(ctx, 3), s(ctx, 2), s(ctx, 1), s(ctx, 0)];
            gdi32::Rectangle(ctx, hdc, a, b, d, e);
        }
        rt::PATBLT => {
            let [a, b, d, e] = [s(ctx, 5), s(ctx, 4), s(ctx, 3), s(ctx, 2)];
            gdi32::PatBlt(ctx, hdc, a, b, d, e, c(ctx, 0));
        }
        rt::SETPIXEL => {
            let color = COLORREF(c(ctx, 0));
            gdi32::SetPixel(ctx, hdc, s(ctx, 3), s(ctx, 2), color);
        }
        rt::SAVEDC => {
            gdi32::SaveDC(ctx, hdc);
        }
        rt::RESTOREDC => {
            gdi32::RestoreDC(ctx, hdc, s(ctx, 0));
        }
        rt::TEXTOUT => {
            let n = u32::from(w(ctx, 0));
            let words = n.wrapping_add(1).wrapping_shr(1);
            let (x, y) = (s(ctx, words.wrapping_add(2)), s(ctx, words.wrapping_add(1)));
            gdi32::TextOutA(ctx, hdc, x, y, parm(mr, 1), n as i32);
        }
        rt::EXTTEXTOUT => ext_text_out(ctx, hdc, mr),
        rt::SELECTOBJECT => {
            let h = object(ctx, ht, handles, w(ctx, 0));
            gdi32::SelectObject(ctx, hdc, h);
        }
        rt::CREATEPENINDIRECT => {
            // LOGPEN: lopnStyle, lopnWidth.x (lopnWidth.y unused), lopnColor.
            let h = gdi32::CreatePen(ctx, u32::from(w(ctx, 0)), s(ctx, 1), COLORREF(c(ctx, 3)));
            add_handle(ctx, ht, handles, h);
        }
        rt::CREATEBRUSHINDIRECT => {
            // LOGBRUSH: lbStyle, lbColor, lbHatch (a ULONG_PTR: the last 4 bytes are its high
            // half in a 64-bit program, unread in a 32-bit one).
            let lb: Vec<u8> = [u32::from(w(ctx, 0)), c(ctx, 1), u32::from(w(ctx, 3)), 0]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            if let Some(at) = scratch(ctx, &lb) {
                let h = gdi32::CreateBrushIndirect(ctx, at);
                free(ctx, at);
                add_handle(ctx, ht, handles, h);
            }
        }
        rt::CREATEFONTINDIRECT => {
            // LOGFONTA: five LONGs from SHORTs, then the eight BYTEs in rdParm[5..9] as they
            // lie (LOBYTE first), then lfFaceName (LF_FACESIZE).
            let mut lf: Vec<u8> = (0..5).flat_map(|i| s(ctx, i).to_le_bytes()).collect();
            lf.extend((5..9).flat_map(|i| w(ctx, i).to_le_bytes()));
            let face = crate::guest::bytes(&ctx.memory, parm(mr, 9), 32).unwrap_or(&[0; 32]);
            lf.extend_from_slice(face);
            if let Some(at) = scratch(ctx, &lf) {
                let h = gdi32::CreateFontIndirectA(ctx, at);
                free(ctx, at);
                add_handle(ctx, ht, handles, h);
            }
        }
        rt::CREATEPALETTE => {
            let h = gdi32::CreatePalette(ctx, parm(mr, 0));
            add_handle(ctx, ht, handles, h);
        }
        rt::SELECTPALETTE => {
            let h = object(ctx, ht, handles, w(ctx, 1));
            gdi32::SelectPalette(ctx, hdc, h, w(ctx, 0) != 0);
        }
        rt::REALIZEPALETTE => {
            gdi32::RealizePalette(ctx, hdc);
        }
        rt::CREATEPATTERNBRUSH => match w(ctx, 0) {
            BS_PATTERN => {
                // A BITMAPINFOHEADER at rdParm[2]; the bits after it and two more words.
                let info = parm(mr, 2);
                let (cx, cy) = (
                    rd32(ctx, info.wrapping_add(4)),
                    rd32(ctx, info.wrapping_add(8)),
                );
                let planes = u32::from(rd16(ctx, info.wrapping_add(12)));
                let bpp = u32::from(rd16(ctx, info.wrapping_add(14)));
                let bits = parm(mr, 24);
                let bm = gdi32::CreateBitmap(ctx, cx as i32, cy as i32, planes, bpp, bits);
                let h = gdi32::CreatePatternBrush(ctx, bm);
                add_handle(ctx, ht, handles, h);
            }
            BS_DIBPATTERN => {
                let h = gdi32::CreateDIBPatternBrushPt(ctx, parm(mr, 2), u32::from(w(ctx, 1)));
                add_handle(ctx, ht, handles, h);
            }
            _ => {}
        },
        rt::DIBCREATEPATTERNBRUSH => {
            let h = gdi32::CreateDIBPatternBrushPt(ctx, parm(mr, 2), u32::from(w(ctx, 1)));
            add_handle(ctx, ht, handles, h);
        }
        rt::CREATEREGION => {
            let h = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
            create_region(ctx, mr, h);
            add_handle(ctx, ht, handles, h);
        }
        rt::SELECTCLIPREGION => {
            let i = w(ctx, 0);
            let h = if i != 0 {
                object(ctx, ht, handles, i)
            } else {
                HGDIOBJ::null()
            };
            gdi32::SelectClipRgn(ctx, hdc, h);
        }
        rt::STRETCHDIB => {
            let usage = u32::from(w(ctx, 2));
            let info = parm(mr, 11);
            let bits = info.wrapping_add(bitmap_info_size(ctx, info, usage));
            let d: Vec<i32> = (3..11).rev().map(|i| s(ctx, i)).collect();
            if let &[xd, yd, wd, hd, xs, ys, ws, hs] = d.as_slice() {
                gdi32::StretchDIBits(
                    ctx,
                    hdc,
                    xd,
                    yd,
                    wd,
                    hd,
                    xs,
                    ys,
                    ws,
                    hs,
                    bits,
                    info,
                    usage,
                    c(ctx, 0),
                );
            }
        }
        rt::DIBSTRETCHBLT => {
            let info = parm(mr, 10);
            let bits = info.wrapping_add(bitmap_info_size(ctx, info, 0));
            let d: Vec<i32> = (2..10).rev().map(|i| s(ctx, i)).collect();
            if let &[xd, yd, wd, hd, xs, ys, ws, hs] = d.as_slice() {
                gdi32::StretchDIBits(
                    ctx,
                    hdc,
                    xd,
                    yd,
                    wd,
                    hd,
                    xs,
                    ys,
                    ws,
                    hs,
                    bits,
                    info,
                    0,
                    c(ctx, 0),
                );
            }
        }
        rt::DIBBITBLT => {
            // With a source DIB (rdSize > 12) or without (a PatBlt).
            if rd32(ctx, mr) > 12 {
                let info = parm(mr, 8);
                let bits = info.wrapping_add(bitmap_info_size(ctx, info, u32::from(w(ctx, 0))));
                let d: Vec<i32> = (2..8).rev().map(|i| s(ctx, i)).collect();
                if let &[xd, yd, wd, hd, xs, ys] = d.as_slice() {
                    gdi32::StretchDIBits(
                        ctx,
                        hdc,
                        xd,
                        yd,
                        wd,
                        hd,
                        xs,
                        ys,
                        wd,
                        hd,
                        bits,
                        info,
                        0,
                        c(ctx, 0),
                    );
                }
            } else {
                let [a, b, d, e] = [s(ctx, 8), s(ctx, 7), s(ctx, 6), s(ctx, 5)];
                gdi32::PatBlt(ctx, hdc, a, b, d, e, c(ctx, 0));
            }
        }
        rt::SETDIBTODEV => {
            let usage = u32::from(w(ctx, 0));
            let info = parm(mr, 9);
            let bits = info.wrapping_add(bitmap_info_size(ctx, info, usage));
            let d: Vec<u32> = (3..9).rev().map(|i| s(ctx, i) as u32).collect();
            if let &[xd, yd, wd, hd, xs, ys] = d.as_slice() {
                let (start, lines) = (u32::from(w(ctx, 2)), u32::from(w(ctx, 1)));
                gdi32::SetDIBitsToDevice(
                    ctx,
                    hdc,
                    xd,
                    yd,
                    wd,
                    hd,
                    xs,
                    ys,
                    start,
                    lines,
                    crate::Ptr::new(bits),
                    crate::Ptr::new(info),
                    usage,
                );
            }
        }
        rt::ESCAPE if REFUSED_ESCAPES.contains(&w(ctx, 0)) => return false,
        rt::ESCAPE => unplayed!("META_ESCAPE"),
        rt::ARC => unplayed!("META_ARC"),
        rt::ELLIPSE => unplayed!("META_ELLIPSE"),
        rt::FLOODFILL => unplayed!("META_FLOODFILL"),
        rt::EXTFLOODFILL => unplayed!("META_EXTFLOODFILL"),
        rt::PIE => unplayed!("META_PIE"),
        rt::CHORD => unplayed!("META_CHORD"),
        rt::ROUNDRECT => unplayed!("META_ROUNDRECT"),
        rt::POLYGON => unplayed!("META_POLYGON"),
        rt::POLYLINE => unplayed!("META_POLYLINE"),
        rt::POLYPOLYGON => unplayed!("META_POLYPOLYGON"),
        rt::BITBLT => unplayed!("META_BITBLT"),
        rt::STRETCHBLT => unplayed!("META_STRETCHBLT"),
        rt::FILLREGION => unplayed!("META_FILLREGION"),
        rt::FRAMEREGION => unplayed!("META_FRAMEREGION"),
        rt::INVERTREGION => unplayed!("META_INVERTREGION"),
        rt::PAINTREGION => unplayed!("META_PAINTREGION"),
        rt::SETRELABS => unplayed!("META_SETRELABS"),
        rt::SETMAPPERFLAGS => unplayed!("META_SETMAPPERFLAGS"),
        // Wine's META_UNIMP: not implemented there either.
        rt::DRAWTEXT
        | rt::ANIMATEPALETTE
        | rt::SETPALENTRIES
        | rt::RESIZEPALETTE
        | rt::RESETDC
        | rt::STARTDOC
        | rt::STARTPAGE
        | rt::ENDPAGE
        | rt::ABORTDOC
        | rt::ENDDOC
        | rt::CREATEBRUSH
        | rt::CREATEBITMAPINDIRECT
        | rt::CREATEBITMAP => {
            unplayed!(
                "a record Wine doesn't implement (DRAWTEXT, palette animation, printing, CREATEBRUSH/BITMAP)"
            )
        }
        _ => return false,
    }
    true
}

/// Wine: MF_Play_MetaExtTextOut: the string after the optional rectangle, and an INT16 dx array
/// (widened) when rdSize says there is one.
fn ext_text_out(ctx: &mut Context, hdc: HDC, mr: u32) {
    let n = u32::from(word(ctx, mr, 2));
    let options = word(ctx, mr, 3);
    let is_rect = options & (ETO_OPAQUE | ETO_CLIPPED) != 0;
    // Bytes: METARECORD (8), the string padded to words, x, y, options, the rectangle.
    let text_bytes = n.wrapping_add(1).wrapping_shr(1).wrapping_mul(2);
    let len = 14u32
        .wrapping_add(text_bytes)
        .wrapping_add(if is_rect { 8 } else { 0 });
    let mut text = parm(mr, 4);
    let mut rect = 0;
    if is_rect {
        let r: Vec<u8> = (4..8)
            .flat_map(|i| short(ctx, mr, i).to_le_bytes())
            .collect();
        rect = scratch(ctx, &r).unwrap_or(0);
        text = text.wrapping_add(8);
    }
    let size = rd32(ctx, mr);
    let mut dx = 0;
    if size != len.wrapping_shr(1) && size == len.wrapping_add(n.wrapping_mul(2)).wrapping_shr(1) {
        let at = text.wrapping_add(text_bytes);
        let d: Vec<u8> = (0..n)
            .flat_map(|i| {
                i32::from(rd16(ctx, at.wrapping_add(i.wrapping_mul(2))) as i16).to_le_bytes()
            })
            .collect();
        dx = scratch(ctx, &d).unwrap_or(0);
    }
    let (x, y) = (short(ctx, mr, 1), short(ctx, mr, 0));
    gdi32::ExtTextOutA(ctx, hdc, x, y, u32::from(options), rect, text, n, dx);
    for at in [rect, dx] {
        if at != 0 {
            free(ctx, at);
        }
    }
}

/// Wine: MF_Play_MetaCreateRegion: [MS-WMF] 2.2.1.5 Region's scans from rdParm[11] (each: a
/// count of x words, top, bottom, the left/right pairs, the count again), ORed into `hrgn`. A
/// malformed scan stops it (the region so far is kept).
fn create_region(ctx: &mut Context, mr: u32, hrgn: HGDIOBJ) {
    let rd_size = rd32(ctx, mr);
    let band = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
    let mut start = 11u32;
    for _ in 0..word(ctx, mr, 5) {
        let count = u32::from(word(ctx, mr, start));
        let end = start.saturating_add(count).saturating_add(3);
        // Odd delimiter, past the record (rdParm is 3 words in), or mismatched delimiters.
        if count & 1 != 0
            || end.saturating_add(3) > rd_size
            || word(ctx, mr, end) != word(ctx, mr, start)
        {
            break;
        }
        let at = |k: u32| start.wrapping_add(k);
        let (y0, y1) = (short(ctx, mr, at(1)), short(ctx, mr, at(2)));
        for pair in 0..count.wrapping_shr(1) {
            let x0 = short(ctx, mr, at(pair.wrapping_mul(2).wrapping_add(3)));
            let x1 = short(ctx, mr, at(pair.wrapping_mul(2).wrapping_add(4)));
            gdi32::SetRectRgn(ctx, band, x0, y0, x1, y1);
            gdi32::CombineRgn(ctx, hrgn, hrgn, band, RGN_OR);
        }
        start = end.wrapping_add(1);
    }
    gdi32::DeleteObject(ctx, band);
}

/// Wine: dlls/gdi32/emfdc.c GdiComment on an EMF DC: an EMR_GDICOMMENT (cbData, the data
/// padded to 4 bytes). FALSE for any other DC.
pub(crate) fn gdi_comment(hdc: HDC, data: &[u8]) -> bool {
    let mut gdi = gdi32::lock();
    let Some(Recorder::Emf {
        records, nrecords, ..
    }) = gdi.dcs.get_mut(hdc).and_then(|dc| dc.meta.as_deref_mut())
    else {
        return false;
    };
    let Ok(n) = u32::try_from(data.len()) else {
        return false;
    };
    let padded = n.saturating_add(3) & !3;
    for v in [EMR_GDICOMMENT, padded.saturating_add(12), n] {
        records.extend_from_slice(&v.to_le_bytes());
    }
    records.extend_from_slice(data);
    records.resize(
        records
            .len()
            .saturating_add(padded.wrapping_sub(n) as usize),
        0,
    );
    *nrecords = nrecords.saturating_add(1);
    true
}

/// Wine: dlls/gdi32/enhmetafile.c SetWinMetaFileBits: the WMF (SetMetaFileBitsEx's checks: NULL
/// for bits it refuses) played on a new EMF DC. For MM_ISOTROPIC/MM_ANISOTROPIC, positive
/// extents (HIMETRIC) are the frame and are scaled to device units; else the whole reference
/// surface is used. Other than MM_TEXT, the WMF goes in first as a GDICOMMENT_WINDOWS_METAFILE
/// comment and the mapping mode is set. No reference DC: the display's (a display-compatible
/// memory DC here). An EMF stored in the WMF by GetWinMetaFileBits isn't extracted (logged).
#[win32_derive::dllexport(nolock)]
pub fn SetWinMetaFileBits(
    ctx: &mut Context,
    size: u32,
    buf: u32,
    hdc_ref: HDC,
    mfp: u32,
) -> HGDIOBJ {
    let hmf = gdi32::SetMetaFileBitsEx(ctx, size, buf);
    if hmf.is_null() {
        return HGDIOBJ::null();
    }
    let wmf = crate::guest::user_bytes(&ctx.memory, buf, size as usize)
        .unwrap_or_default()
        .to_vec();
    // The first record: META_ESCAPE MFCOMMENT carrying "WMFC" (0x43464d57) chunks.
    let first_escape = wmf.get(22..24) == Some(&rt::ESCAPE.to_le_bytes()[..])
        && wmf.get(24..26) == Some(&MFCOMMENT.to_le_bytes()[..])
        && wmf.get(28..32) == Some(&0x4346_4d57u32.to_le_bytes()[..]);
    if first_escape {
        crate::faked::faked!(
            "gdi32",
            "SetWinMetaFileBits: the EMF GetWinMetaFileBits stored in the WMF isn't extracted; the WMF is played"
        );
    }
    let own_ref = hdc_ref.is_null();
    let hdc_ref = if own_ref {
        gdi32::CreateCompatibleDC(ctx, HDC::null())
    } else {
        hdc_ref
    };
    let (mm, mut x_ext, mut y_ext) = match mfp {
        0 => (MM_ANISOTROPIC, 0, 0),
        _ => (
            rd32(ctx, mfp) as i32,
            rd32(ctx, mfp.wrapping_add(4)) as i32,
            rd32(ctx, mfp.wrapping_add(8)) as i32,
        ),
    };
    let mut frame = 0;
    if mm == MM_ISOTROPIC || mm == MM_ANISOTROPIC {
        if x_ext < 0 || y_ext < 0 {
            (x_ext, y_ext) = (0, 0);
        }
        if x_ext != 0 && y_ext != 0 {
            let r: Vec<u8> = [0, 0, x_ext, y_ext]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            frame = scratch(ctx, &r).unwrap_or(0);
        }
    }
    let hdc = gdi32::CreateEnhMetaFileW(ctx, hdc_ref, 0, frame, 0);
    if frame != 0 {
        free(ctx, frame);
    }
    let mut ret = HGDIOBJ::null();
    if !hdc.is_null() {
        if mm != MM_TEXT {
            // wmf_in_emf_comment: ident, iComment, nVersion, nChecksum, fFlags, cbWinMetaFile.
            let mut comment: Vec<u8> = [
                GDICOMMENT_IDENTIFIER,
                GDICOMMENT_WINDOWS_METAFILE,
                0x300,
                0,
                0,
                size,
            ]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
            comment.extend_from_slice(&wmf);
            gdi_comment(hdc, &comment);
            gdi32::SetMapMode(ctx, hdc, mm);
        }
        let caps = |ctx: &mut Context, i: u32| {
            gdi32::GetDeviceCaps(ctx, hdc_ref, gdi32::GetDeviceCapsArg::try_from(i))
        };
        let (hsize, vsize, hres, vres) = (caps(ctx, 4), caps(ctx, 6), caps(ctx, 8), caps(ctx, 10));
        let (x, y) = if x_ext == 0 || y_ext == 0 {
            (hres, vres)
        } else {
            (
                crate::kernel32::MulDiv(ctx, x_ext, hres, hsize.saturating_mul(100)),
                crate::kernel32::MulDiv(ctx, y_ext, vres, vsize.saturating_mul(100)),
            )
        };
        // The initial viewport:window ratio 1:1.
        gdi32::SetViewportExtEx(ctx, hdc, x, y, 0);
        gdi32::SetWindowExtEx(ctx, hdc, x, y, 0);
        PlayMetaFile(ctx, hdc, hmf);
        ret = gdi32::CloseEnhMetaFile(ctx, hdc);
    }
    if own_ref {
        gdi32::DeleteDC(ctx, hdc_ref);
    }
    gdi32::DeleteMetaFile(ctx, hmf);
    ret
}

#[cfg(test)]
#[path = "tests_wmf_play.rs"]
mod tests_wmf_play;
