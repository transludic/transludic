// SPDX-License-Identifier: LGPL-2.1-or-later
//! Enhanced metafile playback, ported from Wine (contained here so it can be replaced as a
//! unit): EnumEnhMetaFile's walk of the records with the DC set to playback defaults and put
//! back after, PlayEnhMetaFile (the walk playing each record), and PlayEnhMetaFileRecord for the
//! records our metafile DCs record (the DC-state setters, SaveDC/RestoreDC, objects and
//! palettes); other records are ignored, as Wine ignores the ones it doesn't know (faked!).
//! dlls/gdi32/enhmetafile.c EnumEnhMetaFile, PlayEnhMetaFile, PlayEnhMetaFileRecord,
//! get_object_handle. Copyright the Wine project authors; LGPL-2.1-or-later.
// provenance-file: wine-port dlls/gdi32/enhmetafile.c EnumEnhMetaFile, EMF_PlayEnhMetaFileCallback, PlayEnhMetaFile, PlayEnhMetaFileRecord, get_object_handle (LGPL-2.1-or-later)

use runtime::Context;

use super::metafile::{self as mf, EMR_EOF, EMR_HEADER};
use crate::gdi32::{self, HDC, HGDIOBJ};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// [MS-EMF] 2.1.1 RecordType values played here (beyond metafile.rs's).
const EMR_SETPOLYFILLMODE: u32 = 19;
const EMR_SETROP2: u32 = 20;
const EMR_SETSTRETCHBLTMODE: u32 = 21;
const EMR_SELECTOBJECT: u32 = 37;

/// ENHMETAHEADER offsets: rclFrame, nBytes, nHandles, szlDevice, szlMillimeters.
const FRAME_AT: usize = 24;
const NBYTES_AT: usize = 48;
const NHANDLES_AT: usize = 56;
const DEVICE_AT: usize = 72;
const MILLIMETERS_AT: usize = 80;

const RGN_COPY: i32 = 5;

fn le32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(<[u8; 4]>::try_from(s).ok()?))
}

fn rd(ctx: &Context, addr: u32) -> Option<u32> {
    let b = crate::guest::bytes(&ctx.memory, addr, 4)?;
    Some(u32::from_le_bytes(<[u8; 4]>::try_from(b).ok()?))
}

fn wr(ctx: &mut Context, addr: u32, v: u32) {
    crate::guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes());
}

/// The address of handle table slot `i`.
fn slot(ht: u32, i: u32) -> Option<u32> {
    ht.checked_add(i.checked_mul(4)?)
}

/// Who each record goes to: the guest's ENHMFENUMPROC with its data, or PlayEnhMetaFileRecord
/// (PlayEnhMetaFile: Wine's EMF_PlayEnhMetaFileCallback).
enum Walker {
    Guest { proc_: u32, data: u32 },
    Play,
}

/// What EnumEnhMetaFile changes on a DC for playback and puts back after.
struct Saved {
    text_color: u32,
    bk_color: u32,
    align: u32,
    rop2: i32,
    arc_direction: i32,
    poly_fill: i32,
    stretch: i32,
    pen: (gdi32::HPEN, gdi32::Pen),
    brush: HGDIOBJ,
    font: HGDIOBJ,
    clip: HGDIOBJ,
    mapping: gdi32::Mapping,
    /// The DC's palette, None for the default one.
    palette: Option<HGDIOBJ>,
}

/// The rectangle at `addr` as (left, top, right, bottom).
fn rect_at(ctx: &Context, addr: u32) -> Option<[i32; 4]> {
    let mut r = [0i32; 4];
    for (i, v) in (0u32..).zip(r.iter_mut()) {
        *v = rd(ctx, addr.checked_add(i.checked_mul(4)?)?)? as i32;
    }
    Some(r)
}

/// Wine: EnumEnhMetaFile's transform for the playback (the NT path): the DC's window-to-
/// viewport mapping in a world transform after the DC's own, then the frame fitted into `rect`.
fn init_transform(m: &gdi32::Mapping, header: &[u8], rect: Option<[i32; 4]>) -> gdi32::Xform {
    let f = |v: i32| f64::from(v);
    let xscale = f(m.vport_ext.0) / f(m.wnd_ext.0);
    let yscale = f(m.vport_ext.1) / f(m.wnd_ext.1);
    let vp = gdi32::Xform {
        m11: xscale as f32,
        m12: 0.0,
        m21: 0.0,
        m22: yscale as f32,
        dx: (f(m.vport_org.0) - xscale * f(m.wnd_org.0)) as f32,
        dy: (f(m.vport_org.1) - yscale * f(m.wnd_org.1)) as f32,
    };
    let mut init = m.world.then(&vp);
    let at = |o: usize| le32(header, o).map(|v| v as i32).unwrap_or(0);
    let frame = [
        at(FRAME_AT),
        at(FRAME_AT + 4),
        at(FRAME_AT + 8),
        at(FRAME_AT + 12),
    ];
    let (fw, fh) = (
        frame[2].saturating_sub(frame[0]),
        frame[3].saturating_sub(frame[1]),
    );
    if let Some(r) = rect.filter(|_| fw != 0 && fh != 0) {
        let (rw, rh) = (f(r[2].saturating_sub(r[0])), f(r[3].saturating_sub(r[1])));
        let x_pix = f(at(MILLIMETERS_AT)) / f(at(DEVICE_AT));
        let y_pix = f(at(MILLIMETERS_AT + 4)) / f(at(DEVICE_AT + 4));
        let xform = gdi32::Xform {
            m11: (rw * 100.0 / f(fw) * x_pix) as f32,
            m12: 0.0,
            m21: 0.0,
            m22: (rh * 100.0 / f(fh) * y_pix) as f32,
            dx: (f(r[0]) - rw / f(fw) * f(frame[0])) as f32,
            dy: (f(r[1]) - rh / f(fh) * f(frame[1])) as f32,
        };
        init = xform.then(&init);
    }
    init
}

/// Wine: EnumEnhMetaFile's "save DC" and reset: the objects, the clip region and the mapping
/// kept; black text on white, TA_LEFT|TA_TOP, R2_COPYPEN, AD_COUNTERCLOCKWISE, ALTERNATE,
/// BLACKONWHITE (BkMode isn't reset); MM_TEXT, origins 0, GM_ADVANCED with the playback
/// transform. None for an unknown DC.
fn save_and_reset(
    ctx: &mut Context,
    hdc: HDC,
    header: &[u8],
    rect: Option<[i32; 4]>,
) -> Option<Saved> {
    let (mapping, pen, brush, font) = {
        let gdi = gdi32::lock();
        let dc = gdi.dcs.get(hdc)?;
        (dc.mapping, dc.pen.clone(), dc.brush, dc.font)
    };
    let clip = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
    let clip = if gdi32::GetClipRgn(ctx, hdc, clip) == 1 {
        clip
    } else {
        gdi32::DeleteObject(ctx, clip);
        HGDIOBJ::null()
    };
    let saved = Saved {
        text_color: gdi32::SetTextColor(ctx, hdc, 0),
        bk_color: gdi32::SetBkColor(ctx, hdc, 0x00ff_ffff),
        align: gdi32::SetTextAlign(ctx, hdc, 0),
        rop2: gdi32::SetROP2(ctx, hdc, Ok(gdi32::R2::COPYPEN)),
        arc_direction: gdi32::SetArcDirection(ctx, hdc, gdi32::AD_COUNTERCLOCKWISE),
        poly_fill: gdi32::SetPolyFillMode(ctx, hdc, gdi32::ALTERNATE),
        stretch: gdi32::SetStretchBltMode(ctx, hdc, gdi32::BLACKONWHITE),
        pen,
        brush,
        font,
        clip,
        mapping,
        palette: gdi32::dc_selected_palette(hdc),
    };
    let world = init_transform(&mapping, header, rect);
    if let Some(dc) = gdi32::lock().dcs.get_mut(hdc) {
        // (Wine's playback leaves the DC's layout alone; its SetMapMode(hdc, MM_TEXT) leaves
        // an RTL DC MM_ANISOTROPIC: win32u mapping.c set_map_mode.)
        let mut m = gdi32::Mapping {
            graphics_mode: gdi32::GM_ADVANCED,
            world,
            layout: dc.mapping.layout,
            vis_width: dc.mapping.vis_width,
            ..gdi32::Mapping::default()
        };
        if m.layout & gdi32::LAYOUT_RTL != 0 {
            m.mode = gdi32::MM_ANISOTROPIC;
        }
        dc.mapping = m;
    }
    Some(saved)
}

/// Wine: EnumEnhMetaFile's "restore DC": the attributes, objects, clip region and mapping back.
fn restore(ctx: &mut Context, hdc: HDC, s: Saved) {
    // The DC's palette back too (Wine leaves the played one selected, then deletes it with the
    // handle table; ours would keep a selected palette alive, one leaked per play).
    if gdi32::dc_selected_palette(hdc) != s.palette {
        let pal = s.palette.unwrap_or_else(gdi32::default_palette);
        gdi32::SelectPalette(ctx, hdc, pal, true);
    }
    gdi32::SetStretchBltMode(ctx, hdc, s.stretch);
    gdi32::SetPolyFillMode(ctx, hdc, s.poly_fill);
    gdi32::SetArcDirection(ctx, hdc, s.arc_direction);
    gdi32::SetROP2(ctx, hdc, gdi32::R2::try_from(s.rop2 as u32));
    gdi32::SetTextAlign(ctx, hdc, s.align);
    gdi32::SetBkColor(ctx, hdc, s.bk_color);
    gdi32::SetTextColor(ctx, hdc, s.text_color);
    // The objects as they were (directly: a DC's default pen, brush and font are null here,
    // which SelectObject can't select back).
    let font_changed = {
        let mut gdi = gdi32::lock();
        match gdi.dcs.get_mut(hdc) {
            Some(dc) => {
                dc.pen = s.pen;
                dc.brush = s.brush;
                let changed = dc.font != s.font;
                if changed && s.font.is_null() {
                    dc.font = HGDIOBJ::null();
                    dc.realized = None;
                }
                changed && !s.font.is_null()
            }
            None => false,
        }
    };
    if font_changed {
        gdi32::SelectObject(ctx, hdc, s.font);
    }
    gdi32::ExtSelectClipRgn(ctx, hdc, s.clip, RGN_COPY);
    if !s.clip.is_null() {
        gdi32::DeleteObject(ctx, s.clip);
    }
    if let Some(dc) = gdi32::lock().dcs.get_mut(hdc) {
        dc.mapping = s.mapping;
    }
}

/// Wine: dlls/gdi32/enhmetafile.c EnumEnhMetaFile. The metafile and a handle table (slot 0 the
/// metafile, the rest NULL) are put in guest memory for the walk; each record goes to the walker
/// until it answers 0, which is the result. A DC other than a WMF one is set to the playback
/// defaults for the walk and put back after; the objects left in the table are deleted.
fn enum_enh_metafile(ctx: &mut Context, hdc: HDC, hmf: HGDIOBJ, walker: Walker, rect: u32) -> i32 {
    if rect == 0 && !hdc.is_null() {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(bits) = mf::bits_of(hmf, true) else {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    let bits = &bits.bits;
    let len = u32::try_from(bits.len()).unwrap_or(u32::MAX);
    let n_bytes = le32(bits, NBYTES_AT).unwrap_or(0).min(len);
    let n_handles = le32(bits, NHANDLES_AT).map_or(0, |v| v & 0xffff);
    let table_at = len.checked_add(3).map(|l| l & !3);
    let total = table_at.and_then(|t| t.checked_add(n_handles.max(1).checked_mul(4)?));
    let (Some(table_off), Some(total)) = (table_at, total) else {
        crate::kernel32::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    };
    let Some(base) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, total)
    else {
        crate::kernel32::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return 0;
    };
    crate::guest::fill(&mut ctx.memory, base, total as usize, 0);
    crate::guest::write_bytes(&mut ctx.memory, base, bits);
    let ht = base.wrapping_add(table_off);
    wr(ctx, ht, hmf.to_raw());

    let rect = (rect != 0).then(|| rect_at(ctx, rect)).flatten();
    let saved = if !hdc.is_null() && !matches!(mf::meta_kind(hdc), Some(mf::MetaKind::Wmf)) {
        save_and_reset(ctx, hdc, bits, rect)
    } else {
        None
    };

    let mut ret = 1;
    let mut offset = 0u32;
    while ret != 0 && offset < n_bytes {
        let at = base.wrapping_add(offset);
        let size = rd(ctx, at.wrapping_add(4)).unwrap_or(0);
        let end = offset.checked_add(size);
        // Wine's truncation checks; a record of under 8 bytes would never advance (Wine
        // would call the callback forever), so it ends the walk too.
        if offset.checked_add(8).is_none_or(|e| e > n_bytes)
            || end.is_none_or(|e| e > n_bytes)
            || size < 8
        {
            break;
        }
        ret = match walker {
            Walker::Guest { proc_, data } => match ctx.try_indirect32(proc_) {
                Some(f) => ctx.call_guest(f, &[hdc.to_raw(), ht, at, n_handles, data]) as i32,
                None => {
                    // Windows faults calling it.
                    crate::faked::faked!(
                        kind: "refused",
                        "gdi32",
                        "EnumEnhMetaFile with a callback that isn't code: FALSE (Windows faults)"
                    );
                    0
                }
            },
            Walker::Play => i32::from(play_record(ctx, hdc, ht, at, n_handles)),
        };
        offset = end.unwrap_or(n_bytes);
    }

    if let Some(s) = saved {
        restore(ctx, hdc, s);
    }
    // Slot 0 (the metafile) isn't deleted.
    for i in 1..n_handles {
        let h = slot(ht, i).and_then(|a| rd(ctx, a)).unwrap_or(0);
        if h != 0 {
            gdi32::DeleteObject(ctx, HGDIOBJ::from_raw(h));
        }
    }
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, base);
    ret
}

/// Wine: dlls/gdi32/enhmetafile.c EnumEnhMetaFile: FALSE with ERROR_INVALID_PARAMETER for a DC
/// without a rectangle (a NULL DC needs none), ERROR_INVALID_HANDLE for what isn't an EMF;
/// else the callback's last answer.
#[win32_derive::dllexport(nolock)]
pub fn EnumEnhMetaFile(
    ctx: &mut Context,
    hdc: HDC,
    hmf: HGDIOBJ,
    callback: u32,
    data: u32,
    rect: u32,
) -> i32 {
    let walker = Walker::Guest {
        proc_: callback,
        data,
    };
    enum_enh_metafile(ctx, hdc, hmf, walker, rect)
}

/// Wine: dlls/gdi32/enhmetafile.c PlayEnhMetaFile: EnumEnhMetaFile playing each record.
#[win32_derive::dllexport(nolock)]
pub fn PlayEnhMetaFile(ctx: &mut Context, hdc: HDC, hmf: HGDIOBJ, rect: u32) -> bool {
    enum_enh_metafile(ctx, hdc, hmf, Walker::Play, rect) != 0
}

/// Wine: get_object_handle: a stock object (high bit set), the table's slot, or NULL past it.
fn object_handle(ctx: &mut Context, ht: u32, handles: u32, i: u32) -> HGDIOBJ {
    if i & 0x8000_0000 != 0 {
        return gdi32::GetStockObject(ctx, gdi32::GetStockObjectArg::try_from(i & 0x7fff_ffff));
    }
    if i >= handles {
        return HGDIOBJ::null();
    }
    HGDIOBJ::from_raw(slot(ht, i).and_then(|a| rd(ctx, a)).unwrap_or(0))
}

/// Wine: dlls/gdi32/enhmetafile.c PlayEnhMetaFileRecord, for the records metafile.rs records
/// and the other DC-state setters; any other record is ignored (TRUE), as Wine ignores those it
/// doesn't know. FALSE for a NULL (or unreadable) record.
fn play_record(ctx: &mut Context, hdc: HDC, ht: u32, mr: u32, handles: u32) -> bool {
    let Some(kind) = (mr != 0).then(|| rd(ctx, mr)).flatten() else {
        return false;
    };
    let p = |ctx: &Context, i: u32| {
        rd(ctx, mr.wrapping_add(8).wrapping_add(i.wrapping_mul(4))).unwrap_or(0)
    };
    let p0 = p(ctx, 0);
    match kind {
        EMR_HEADER | EMR_EOF => {}
        mf::EMR_SETBKMODE => {
            gdi32::SetBkMode(ctx, hdc, p0 as i32);
        }
        mf::EMR_SETBKCOLOR => {
            gdi32::SetBkColor(ctx, hdc, p0);
        }
        mf::EMR_SETPIXELV => {
            // ptlPixel (x, y), crColor: SetPixelV.
            let (y, color) = (p(ctx, 1), p(ctx, 2));
            gdi32::SetPixelV(ctx, hdc, p0 as i32, y as i32, gdi32::COLORREF(color));
        }
        EMR_SETPOLYFILLMODE => {
            gdi32::SetPolyFillMode(ctx, hdc, p0 as i32);
        }
        EMR_SETROP2 => {
            gdi32::SetROP2(ctx, hdc, gdi32::R2::try_from(p0));
        }
        EMR_SETSTRETCHBLTMODE => {
            gdi32::SetStretchBltMode(ctx, hdc, p0 as i32);
        }
        mf::EMR_SETTEXTALIGN => {
            gdi32::SetTextAlign(ctx, hdc, p0);
        }
        mf::EMR_SETTEXTCOLOR => {
            gdi32::SetTextColor(ctx, hdc, p0);
        }
        mf::EMR_SETARCDIRECTION => {
            gdi32::SetArcDirection(ctx, hdc, p0 as i32);
        }
        mf::EMR_SAVEDC => {
            gdi32::SaveDC(ctx, hdc);
        }
        mf::EMR_RESTOREDC => {
            gdi32::RestoreDC(ctx, hdc, p0 as i32);
        }
        EMR_SELECTOBJECT => {
            let h = object_handle(ctx, ht, handles, p0);
            gdi32::SelectObject(ctx, hdc, h);
        }
        mf::EMR_DELETEOBJECT => {
            if p0 < handles {
                if let Some(a) = slot(ht, p0) {
                    let h = rd(ctx, a).unwrap_or(0);
                    gdi32::DeleteObject(ctx, HGDIOBJ::from_raw(h));
                    wr(ctx, a, 0);
                }
            }
        }
        mf::EMR_CREATEPALETTE => {
            if p0 < handles {
                if let Some(a) = slot(ht, p0) {
                    let h = gdi32::CreatePalette(ctx, mr.wrapping_add(12));
                    wr(ctx, a, h.to_raw());
                }
            }
        }
        mf::EMR_SELECTPALETTE => {
            let h = object_handle(ctx, ht, handles, p0);
            gdi32::SelectPalette(ctx, hdc, h, true);
        }
        mf::EMR_REALIZEPALETTE => {
            gdi32::RealizePalette(ctx, hdc);
        }
        _ => crate::faked::faked!(
            "gdi32",
            "PlayEnhMetaFileRecord: only the DC-state setters, SaveDC/RestoreDC, SelectObject/DeleteObject and palette records are played; others are ignored (TRUE)"
        ),
    }
    true
}

/// Wine: dlls/gdi32/enhmetafile.c PlayEnhMetaFileRecord (the handle table, the record and its
/// size in the caller's memory).
#[win32_derive::dllexport(nolock)]
pub fn PlayEnhMetaFileRecord(
    ctx: &mut Context,
    hdc: HDC,
    handletable: u32,
    record: u32,
    handles: u32,
) -> bool {
    play_record(ctx, hdc, handletable, record, handles)
}

#[cfg(test)]
#[path = "tests_emf_play.rs"]
mod tests_emf_play;
