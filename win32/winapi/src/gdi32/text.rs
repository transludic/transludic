// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The function enum_entry follows Wine's get_face_enum_data; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/font.c:
//   Copyright 1993 Alexandre Julliard
//   Copyright 2002,2003 Shachar Shemesh
// Wine 12.0-rc1 dlls/gdi32/text.c:
//   Copyright 1993 Alexandre Julliard
//   Copyright 1997 Alex Korobka
//   Copyright 2002,2003 Shachar Shemesh
//   Copyright 2007 Maarten Lankhorst
//   Copyright 2010 CodeWeavers, Aric Stewart
//   -- Copyright (C) 1999-2005, ASMUS, Inc.
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! Text: font objects (CreateFont*, the stock fonts), a DC's font and text state, metrics
//! (GetTextMetrics, GetTextExtent*, GetCharWidth*, GetTextFace) and drawing (TextOut,
//! ExtTextOut). The faces, matching and rasterising are font.rs's.
//!
//! Wine: dlls/gdi32/text.c (the A/W entry points), dlls/win32u/font.c (NtGdiHfontCreate,
//! NtGdiExtTextOutW, NtGdiGetTextExtentExW...), dlls/win32u/dibdrv/graphics.c (drawing into
//! DIBs). Design: deusex-web plans/GDI_FONTS.md.

use std::sync::{Arc, Mutex, PoisonError};

use runtime::{Context, Memory};

use crate::{
    Uptr,
    gdi32::{
        self, Bitmap, HDC, HGDIOBJ, Object, State,
        font::{self, LogFont, Realized, TextMetric},
    },
    guest, kernel32,
};

pub const TRANSPARENT: i32 = 1;
pub const OPAQUE: i32 = 2;
const CLR_INVALID: u32 = 0xffff_ffff;
const GDI_ERROR: u32 = 0xffff_ffff;
const ERROR_INVALID_PARAMETER: u32 = 87;

const TA_UPDATECP: u32 = 1;
const TA_RIGHT: u32 = 2;
const TA_CENTER: u32 = 6;
const TA_BOTTOM: u32 = 8;
const TA_BASELINE: u32 = 24;

const ETO_OPAQUE: u32 = 2;
const ETO_CLIPPED: u32 = 4;
const ETO_GLYPH_INDEX: u32 = 0x10;
const ETO_PDY: u32 = 0x2000;

/// LOGFONTW: five LONGs, eight BYTEs, then lfFaceName[32] (WCHARs; CHARs in LOGFONTA).
pub const LOGFONTW_SIZE: usize = 92;
pub const LOGFONTA_SIZE: usize = 60;
const FACE_OFFSET: usize = 28;
pub type LogFontW = [u8; LOGFONTW_SIZE];

fn le_i32(b: &[u8], at: usize) -> i32 {
    b.get(at..at.saturating_add(4))
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, i32::from_le_bytes)
}

fn byte(b: &[u8], at: usize) -> u8 {
    b.get(at).copied().unwrap_or(0)
}

/// A LOGFONTW's face name (up to its NUL).
fn face_name_w(raw: &LogFontW) -> Vec<u16> {
    raw.get(FACE_OFFSET..)
        .unwrap_or_default()
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([byte(c, 0), byte(c, 1)]))
        .take_while(|&c| c != 0)
        .collect()
}

pub fn logfont_parse(raw: &LogFontW) -> LogFont {
    LogFont {
        height: le_i32(raw, 0),
        width: le_i32(raw, 4),
        escapement: le_i32(raw, 8),
        orientation: le_i32(raw, 12),
        weight: le_i32(raw, 16),
        italic: byte(raw, 20),
        underline: byte(raw, 21),
        strike_out: byte(raw, 22),
        charset: byte(raw, 23),
        out_precision: byte(raw, 24),
        clip_precision: byte(raw, 25),
        quality: byte(raw, 26),
        pitch_and_family: byte(raw, 27),
        face_name: String::from_utf16_lossy(&face_name_w(raw)),
    }
}

/// A LOGFONTW from its fields; the face name cut to 31 characters and NUL-terminated
/// (Wine: gdi32/text.c CreateFontW's lstrcpynW).
fn logfont_w(fields: [i32; 5], bytes: [u8; 8], name: &[u16]) -> LogFontW {
    let mut raw = [0u8; LOGFONTW_SIZE];
    for (i, v) in fields.iter().enumerate() {
        put(&mut raw, i.saturating_mul(4), &v.to_le_bytes());
    }
    put(&mut raw, 20, &bytes);
    for (i, c) in name.iter().take_while(|&&c| c != 0).take(31).enumerate() {
        put(
            &mut raw,
            FACE_OFFSET.saturating_add(i.saturating_mul(2)),
            &c.to_le_bytes(),
        );
    }
    raw
}

fn put(dst: &mut [u8], at: usize, src: &[u8]) {
    for (d, s) in dst.iter_mut().skip(at).zip(src) {
        *d = *s;
    }
}

/// Wine: gdi32/text.c logfont_AtoW (the face name through the ANSI code page).
fn logfont_a_to_w(a: &[u8]) -> LogFontW {
    let mut raw = [0u8; LOGFONTW_SIZE];
    put(&mut raw, 0, a.get(..FACE_OFFSET).unwrap_or_default());
    let name: Vec<u16> = a
        .get(FACE_OFFSET..)
        .unwrap_or_default()
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| crate::kernel32::cp1252_to_unicode(b))
        .collect();
    let w = logfont_w([0; 5], [0; 8], &name);
    put(
        &mut raw,
        FACE_OFFSET,
        w.get(FACE_OFFSET..).unwrap_or_default(),
    );
    raw
}

/// Wine: gdi32/text.c logfont_WtoA.
fn logfont_w_to_a(w: &LogFontW) -> [u8; LOGFONTA_SIZE] {
    let mut a = [0u8; LOGFONTA_SIZE];
    put(&mut a, 0, w.get(..FACE_OFFSET).unwrap_or_default());
    for (i, c) in face_name_w(w).into_iter().take(31).enumerate() {
        let b = crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?');
        put(&mut a, FACE_OFFSET.saturating_add(i), &[b]);
    }
    a
}

// --- stock fonts -----------------------------------------------------------------------------

/// The stock fonts' handles, made on first use (GetStockObject, a DC's default font).
static STOCK: Mutex<[u32; 20]> = Mutex::new([0; 20]);
pub const SYSTEM_FONT: u32 = 13;

// provenance: wine-data dlls/win32u/gdiobj.c OEMFixedFont, AnsiFixedFont, AnsiVarFont (lines 99-111), default_fonts ANSI_CHARSET row (lines 140-162) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/win32u/gdiobj.c OEMFixedFont, AnsiFixedFont, AnsiVarFont and default_fonts'
/// ANSI_CHARSET row (System, Device Default, System Fixed, DefaultGuiFont), at 96 dpi.
fn stock_logfont(i: u32) -> LogFontW {
    use font::{
        ANSI_CHARSET, FF_MODERN, FF_SWISS, FIXED_PITCH, FW_BOLD, FW_NORMAL, OEM_CHARSET,
        VARIABLE_PITCH,
    };
    let (height, width, weight, charset, pitch, name): (i32, i32, u16, u8, u8, &str) = match i {
        10 => (12, 0, FW_NORMAL, OEM_CHARSET, FIXED_PITCH | FF_MODERN, ""),
        11 => (
            12,
            0,
            FW_NORMAL,
            ANSI_CHARSET,
            FIXED_PITCH | FF_MODERN,
            "Courier",
        ),
        12 => (
            12,
            0,
            FW_NORMAL,
            ANSI_CHARSET,
            VARIABLE_PITCH | FF_SWISS,
            "MS Sans Serif",
        ),
        14 => (
            16,
            0,
            FW_BOLD,
            ANSI_CHARSET,
            VARIABLE_PITCH | FF_SWISS,
            "System",
        ),
        16 => (
            16,
            0,
            FW_NORMAL,
            ANSI_CHARSET,
            FIXED_PITCH | FF_MODERN,
            "Courier",
        ),
        17 => (
            -11,
            0,
            FW_NORMAL,
            ANSI_CHARSET,
            VARIABLE_PITCH | FF_SWISS,
            "MS Shell Dlg",
        ),
        // SYSTEM_FONT
        _ => (
            16,
            7,
            FW_BOLD,
            ANSI_CHARSET,
            VARIABLE_PITCH | FF_SWISS,
            "System",
        ),
    };
    let name: Vec<u16> = name.encode_utf16().collect();
    logfont_w(
        [height, width, 0, 0, weight as i32],
        [0, 0, 0, charset, 0, 0, 0, pitch],
        &name,
    )
}

/// A stock font's handle (OEM_FIXED_FONT..DEFAULT_GUI_FONT), the same one each time.
pub(crate) fn stock_font(state: &mut State, i: u32) -> HGDIOBJ {
    let mut stock = STOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(slot) = stock.get_mut(i as usize) else {
        return HGDIOBJ::null();
    };
    if *slot == 0 {
        *slot = state
            .objects
            .add(Object::Font(Box::new(stock_logfont(i))))
            .to_raw();
        // A system object however it is reached (GetStockObject, or a DC's default font that
        // SelectObject or GetCurrentObject hands back): DeleteObject keeps it (Wine:
        // dlls/win32u/gdiobj.c make_gdi_object_system; issue 0999).
        super::make_stock(HGDIOBJ::from_raw(*slot));
    }
    HGDIOBJ::from_raw(*slot)
}

// --- a DC's font -----------------------------------------------------------------------------

/// A DC's font realised, and the face name GetTextFace reports. (Without the face's file its
/// metrics still hold, every character is the average width, and nothing is drawn: font.rs
/// font_file, faked!.)
#[derive(Clone)]
pub(crate) enum DcFont {
    Real(Arc<Realized>, String),
}

impl DcFont {
    fn tm(&self) -> &TextMetric {
        match self {
            DcFont::Real(r, _) => &r.tm,
        }
    }

    fn name(&self) -> &str {
        match self {
            DcFont::Real(_, n) => n,
        }
    }

    fn advances(&self, text: &[u32]) -> Vec<i32> {
        match self {
            DcFont::Real(r, _) => r.advances(text),
        }
    }
}

/// The DC's font realised (cached in the DC until another is selected). None: no such DC.
fn realize(state: &mut State, hdc: HDC) -> Option<DcFont> {
    let dc = state.dcs.get(hdc)?;
    if let Some(f) = &dc.realized {
        return Some(f.clone());
    }
    let mut h = dc.font;
    if h.is_null() {
        h = stock_font(state, SYSTEM_FONT);
    }
    let raw = match state.objects.get(h) {
        Some(Object::Font(raw)) => **raw,
        _ => stock_logfont(SYSTEM_FONT),
    };
    let lf = logfont_parse(&raw);
    let r = Realized::new(&lf);
    let name = font::reported_name(&lf, r.face);
    let f = DcFont::Real(Arc::new(r), name);
    state.dcs.get_mut(hdc)?.realized = Some(f.clone());
    Some(f)
}

/// SelectObject of a font: the previous one (the stock SYSTEM_FONT for a DC's default).
/// Wine: dlls/win32u/font.c font_SelectObject.
pub(crate) fn select_font(state: &mut State, hdc: HDC, h: HGDIOBJ) -> HGDIOBJ {
    let system = stock_font(state, SYSTEM_FONT);
    let Some(dc) = state.dcs.get_mut(hdc) else {
        return HGDIOBJ::null();
    };
    let prev = std::mem::replace(&mut dc.font, h);
    dc.realized = None;
    if prev.is_null() { system } else { prev }
}

/// GetObject of a font: its LOGFONTW (or LOGFONTA), `count` bytes of it; the size without a
/// buffer. Wine: dlls/win32u/font.c FONT_GetObjectW, dlls/gdi32/objects.c GetObjectA.
pub(crate) fn font_object(raw: &LogFontW, count: u32, out: u32, ansi: bool) -> (u32, Vec<u8>) {
    let full: Vec<u8> = if ansi {
        logfont_w_to_a(raw).to_vec()
    } else {
        raw.to_vec()
    };
    if out == 0 {
        return (full.len() as u32, Vec::new());
    }
    let n = (count as usize).min(full.len());
    (n as u32, full.get(..n).unwrap_or_default().to_vec())
}

// --- strings ---------------------------------------------------------------------------------

/// An "A" string's characters converted through the DC font's code page, and that code page.
// Wine: dlls/gdi32/text.c text_mbtowc (GdiGetCodePage, then MultiByteToWideChar)
fn text_a(mem: &Memory, hdc: HDC, addr: u32, count: usize) -> (Vec<u32>, u32) {
    let cp = dc_code_page(hdc);
    let bytes = guest::bytes(mem, addr, count).unwrap_or_default();
    let text = crate::kernel32::mb_to_unicode(cp, 0, bytes)
        .into_iter()
        .map(u32::from)
        .collect();
    (text, cp)
}

fn read_a(mem: &Memory, addr: u32, count: usize) -> Vec<u32> {
    guest::bytes(mem, addr, count)
        .unwrap_or_default()
        .iter()
        .map(|&b| crate::kernel32::cp1252_to_unicode(b) as u32)
        .collect()
}

fn read_w(mem: &Memory, addr: u32, count: usize) -> Vec<u32> {
    guest::bytes(mem, addr, count.saturating_mul(2))
        .unwrap_or_default()
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([byte(c, 0), byte(c, 1)]) as u32)
        .collect()
}

/// The characters of the string at `addr` up to its NUL (not included), at most `max`, read one
/// at a time: a string near the end of a mapping reads as far as it goes (issue 1011: a fixed
/// `max`-character read failed whole there, and the string read as empty).
fn read_upto(mem: &Memory, addr: u32, max: u32, wide: bool) -> Vec<u32> {
    let unit = if wide { 2u32 } else { 1 };
    let mut out = Vec::new();
    for i in 0..max {
        let at = addr.wrapping_add(i.wrapping_mul(unit));
        let Some(b) = guest::bytes(mem, at, unit as usize) else {
            break;
        };
        let c = if wide {
            u32::from(u16::from_le_bytes([byte(b, 0), byte(b, 1)]))
        } else {
            u32::from(crate::kernel32::cp1252_to_unicode(byte(b, 0)))
        };
        if c == 0 {
            break;
        }
        out.push(c);
    }
    out
}

/// A guest string of `len` bytes Windows would fault reading (unmapped): logged, and the caller
/// fails instead of measuring or drawing nothing as if it were empty.
fn unreadable_string(mem: &Memory, func: &str, addr: u32, len: usize) -> bool {
    if len == 0 || guest::bytes(mem, addr, len).is_some() {
        return false;
    }
    log::warn!("gdi32: {func}: string at {addr:#x} ({len} bytes) unreadable");
    crate::faked::faked!(
        "gdi32",
        "a text function given an unreadable string (Windows faults): fails"
    );
    true
}

/// CreateFont's face name: up to its NUL, at most LF_FACESIZE - 1 characters (Wine: gdi32
/// CreateFontW's lstrcpynW, CreateFontA's through the ANSI code page), read a character at a time
/// so a name ending near unmapped memory is whole. None (logged): unreadable before its NUL,
/// where Windows faults.
fn read_face_name(mem: &Memory, addr: u32, wide: bool) -> Option<Vec<u16>> {
    let size = if wide { 2 } else { 1 };
    let mut name = Vec::new();
    for i in 0..31u32 {
        let at = addr.wrapping_add(i.wrapping_mul(size));
        let Some(b) = guest::bytes(mem, at, size as usize) else {
            log::warn!("gdi32: CreateFont: face name at {addr:#x} unreadable");
            crate::faked::faked!(
                "gdi32",
                "CreateFont with an unreadable face name (Windows faults): NULL"
            );
            return None;
        };
        let c = if wide {
            u16::from_le_bytes([byte(b, 0), byte(b, 1)])
        } else {
            crate::kernel32::cp1252_to_unicode(byte(b, 0))
        };
        if c == 0 {
            break;
        }
        name.push(c);
    }
    Some(name)
}

fn read_ints(mem: &Memory, addr: u32, count: usize) -> Vec<i32> {
    guest::bytes(mem, addr, count.saturating_mul(4))
        .unwrap_or_default()
        .chunks_exact(4)
        .map(|c| le_i32(c, 0))
        .collect()
}

fn write_ints(mem: &mut Memory, addr: u32, v: &[i32]) -> bool {
    let bytes: Vec<u8> = v.iter().flat_map(|i| i.to_le_bytes()).collect();
    guest::write_bytes(mem, addr, &bytes)
}

// --- font objects ----------------------------------------------------------------------------

fn create_font(raw: LogFontW) -> HGDIOBJ {
    gdi32::lock().objects.add(Object::Font(Box::new(raw)))
}

// Wine: dlls/gdi32/text.c CreateFontIndirectW, dlls/win32u/font.c NtGdiHfontCreate (NULL: 0)
#[win32_derive::dllexport(nolock)]
pub fn CreateFontIndirectW(ctx: &mut Context, lplf: u32) -> HGDIOBJ {
    let Some(b) = guest::bytes(&ctx.memory, lplf, LOGFONTW_SIZE).filter(|_| lplf != 0) else {
        return HGDIOBJ::null();
    };
    let mut raw = [0u8; LOGFONTW_SIZE];
    put(&mut raw, 0, b);
    create_font(raw)
}

// Wine: dlls/gdi32/text.c CreateFontIndirectA (logfont_AtoW)
#[win32_derive::dllexport(nolock)]
pub fn CreateFontIndirectA(ctx: &mut Context, lplf: u32) -> HGDIOBJ {
    let Some(b) = guest::bytes(&ctx.memory, lplf, LOGFONTA_SIZE).filter(|_| lplf != 0) else {
        return HGDIOBJ::null();
    };
    create_font(logfont_a_to_w(b))
}

// Wine: dlls/gdi32/text.c CreateFontIndirectExW (ENUMLOGFONTEXDVW: its LOGFONTW first; the
// full name, style and script are ignored there too)
#[win32_derive::dllexport(nolock)]
pub fn CreateFontIndirectExW(ctx: &mut Context, lpelfe: u32) -> HGDIOBJ {
    CreateFontIndirectW(ctx, lpelfe)
}

// Wine: dlls/gdi32/text.c CreateFontIndirectExA
#[win32_derive::dllexport(nolock)]
pub fn CreateFontIndirectExA(ctx: &mut Context, lpelfe: u32) -> HGDIOBJ {
    CreateFontIndirectA(ctx, lpelfe)
}

#[allow(clippy::too_many_arguments)]
fn create_font_fields(
    height: i32,
    width: i32,
    esc: i32,
    orient: i32,
    weight: i32,
    bytes: [u32; 8],
    name: &[u16],
) -> HGDIOBJ {
    let b = bytes.map(|v| v as u8);
    create_font(logfont_w([height, width, esc, orient, weight], b, name))
}

// Wine: dlls/gdi32/text.c CreateFontW
#[win32_derive::dllexport(nolock)]
pub fn CreateFontW(
    ctx: &mut Context,
    cHeight: i32,
    cWidth: i32,
    cEscapement: i32,
    cOrientation: i32,
    cWeight: i32,
    bItalic: u32,
    bUnderline: u32,
    bStrikeOut: u32,
    iCharSet: u32,
    iOutPrecision: u32,
    iClipPrecision: u32,
    iQuality: u32,
    iPitchAndFamily: u32,
    pszFaceName: u32,
) -> HGDIOBJ {
    let name = if pszFaceName == 0 {
        Vec::new()
    } else {
        let Some(name) = read_face_name(&ctx.memory, pszFaceName, true) else {
            return HGDIOBJ::null();
        };
        name
    };
    create_font_fields(
        cHeight,
        cWidth,
        cEscapement,
        cOrientation,
        cWeight,
        [
            bItalic,
            bUnderline,
            bStrikeOut,
            iCharSet,
            iOutPrecision,
            iClipPrecision,
            iQuality,
            iPitchAndFamily,
        ],
        &name,
    )
}

// Wine: dlls/gdi32/text.c CreateFontA (the name through the ANSI code page)
#[win32_derive::dllexport(nolock)]
pub fn CreateFontA(
    ctx: &mut Context,
    cHeight: i32,
    cWidth: i32,
    cEscapement: i32,
    cOrientation: i32,
    cWeight: i32,
    bItalic: u32,
    bUnderline: u32,
    bStrikeOut: u32,
    iCharSet: u32,
    iOutPrecision: u32,
    iClipPrecision: u32,
    iQuality: u32,
    iPitchAndFamily: u32,
    pszFaceName: u32,
) -> HGDIOBJ {
    let name: Vec<u16> = if pszFaceName == 0 {
        Vec::new()
    } else {
        let Some(name) = read_face_name(&ctx.memory, pszFaceName, false) else {
            return HGDIOBJ::null();
        };
        name
    };
    create_font_fields(
        cHeight,
        cWidth,
        cEscapement,
        cOrientation,
        cWeight,
        [
            bItalic,
            bUnderline,
            bStrikeOut,
            iCharSet,
            iOutPrecision,
            iClipPrecision,
            iQuality,
            iPitchAndFamily,
        ],
        &name,
    )
}

// --- DC text state ---------------------------------------------------------------------------

/// Set one of the DC's text values, returning the previous; `invalid` without such a DC.
fn set_dc_value(hdc: HDC, invalid: u32, f: impl FnOnce(&mut gdi32::DC) -> u32) -> u32 {
    match gdi32::lock().dcs.get_mut(hdc) {
        Some(dc) => f(dc),
        None => invalid,
    }
}

// Wine: dlls/gdi32/dc.c SetTextColor (CLR_INVALID for an invalid DC)
#[win32_derive::dllexport(nolock)]
pub fn SetTextColor(_ctx: &mut Context, hdc: HDC, color: u32) -> u32 {
    use super::metafile as mf;
    let w = mf::color_words(color);
    if let Some(r) = mf::record_setter(
        hdc,
        (mf::META_SETTEXTCOLOR, &w),
        (mf::EMR_SETTEXTCOLOR, &[color]),
    ) {
        return r;
    }
    set_dc_value(hdc, CLR_INVALID, |dc| {
        std::mem::replace(&mut dc.text_color, color)
    })
}

// Wine: dlls/gdi32/dc.c GetTextColor (0 for an invalid DC)
#[win32_derive::dllexport(nolock)]
pub fn GetTextColor(_ctx: &mut Context, hdc: HDC) -> u32 {
    set_dc_value(hdc, 0, |dc| dc.text_color)
}

// Wine: dlls/gdi32/dc.c SetBkColor
#[win32_derive::dllexport(nolock)]
pub fn SetBkColor(_ctx: &mut Context, hdc: HDC, color: u32) -> u32 {
    use super::metafile as mf;
    let w = mf::color_words(color);
    if let Some(r) = mf::record_setter(
        hdc,
        (mf::META_SETBKCOLOR, &w),
        (mf::EMR_SETBKCOLOR, &[color]),
    ) {
        return r;
    }
    set_dc_value(hdc, CLR_INVALID, |dc| {
        std::mem::replace(&mut dc.bk_color, color)
    })
}

// Wine: dlls/gdi32/dc.c GetBkColor
#[win32_derive::dllexport(nolock)]
pub fn GetBkColor(_ctx: &mut Context, hdc: HDC) -> u32 {
    set_dc_value(hdc, CLR_INVALID, |dc| dc.bk_color)
}

// Wine: dlls/gdi32/dc.c SetBkMode (a mode not TRANSPARENT or OPAQUE: ERROR_INVALID_PARAMETER, 0)
#[win32_derive::dllexport(nolock)]
pub fn SetBkMode(_ctx: &mut Context, hdc: HDC, mode: i32) -> i32 {
    if !(TRANSPARENT..=OPAQUE).contains(&mode) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    use super::metafile as mf;
    let m = mode as u32;
    if let Some(r) = mf::record_setter(
        hdc,
        (mf::META_SETBKMODE, &[m as u16]),
        (mf::EMR_SETBKMODE, &[m]),
    ) {
        return r as i32;
    }
    let mut state = gdi32::lock();
    let Some(dc) = state.dcs.get_mut(hdc) else {
        drop(state);
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    };
    std::mem::replace(&mut dc.bk_mode, mode)
}

// Wine: dlls/gdi32/dc.c GetBkMode
#[win32_derive::dllexport(nolock)]
pub fn GetBkMode(_ctx: &mut Context, hdc: HDC) -> i32 {
    set_dc_value(hdc, 0, |dc| dc.bk_mode as u32) as i32
}

// Wine: dlls/gdi32/dc.c SetTextAlign (GDI_ERROR for an invalid DC)
#[win32_derive::dllexport(nolock)]
pub fn SetTextAlign(_ctx: &mut Context, hdc: HDC, align: u32) -> u32 {
    use super::metafile as mf;
    // Wine: dlls/gdi32/metadc.c METADC_SetTextAlign: metadc_param2(HIWORD, LOWORD), a 5-word
    // record whose rdParm[0] is the low word.
    let w = [align as u16, (align >> 16) as u16];
    if let Some(r) = mf::record_setter(
        hdc,
        (mf::META_SETTEXTALIGN, &w),
        (mf::EMR_SETTEXTALIGN, &[align]),
    ) {
        return r;
    }
    set_dc_value(hdc, GDI_ERROR, |dc| {
        std::mem::replace(&mut dc.text_align, align)
    })
}

// Wine: dlls/gdi32/dc.c GetTextAlign
#[win32_derive::dllexport(nolock)]
pub fn GetTextAlign(_ctx: &mut Context, hdc: HDC) -> u32 {
    set_dc_value(hdc, GDI_ERROR, |dc| dc.text_align)
}

// --- metrics ---------------------------------------------------------------------------------

/// TEXTMETRICW (60 bytes).
fn textmetric_w(tm: &TextMetric) -> Vec<u8> {
    let mut v: Vec<u8> = [
        tm.height,
        tm.ascent,
        tm.descent,
        tm.internal_leading,
        tm.external_leading,
        tm.ave_char_width,
        tm.max_char_width,
        tm.weight,
        tm.overhang,
        tm.digitized_aspect_x,
        tm.digitized_aspect_y,
    ]
    .iter()
    .flat_map(|v| v.to_le_bytes())
    .collect();
    for c in [tm.first_char, tm.last_char, tm.default_char, tm.break_char] {
        v.extend(c.to_le_bytes());
    }
    v.extend([
        tm.italic,
        tm.underlined,
        tm.struck_out,
        tm.pitch_and_family,
        tm.charset,
    ]);
    v.resize(60, 0);
    v
}

// provenance: wine-port dlls/gdi32/text.c text_metric_WtoA (lines 733-769) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// TEXTMETRICA (56 bytes). Wine: dlls/gdi32/text.c text_metric_WtoA.
fn textmetric_a(tm: &TextMetric) -> Vec<u8> {
    let w = textmetric_w(tm);
    let mut v = w.get(..44).unwrap_or_default().to_vec();
    let (first, last) = if tm.charset == font::SYMBOL_CHARSET {
        let last = if tm.ansi_last_char != 0 {
            tm.ansi_last_char
        } else {
            0xff
        };
        (0x1e, last)
    } else if tm.pitch_and_family & 0x04 != 0 {
        // TMPF_TRUETYPE
        (
            tm.default_char.wrapping_sub(1) as u8,
            tm.last_char.min(0xff) as u8,
        )
    } else {
        (tm.first_char.min(0xff) as u8, tm.last_char.min(0xff) as u8)
    };
    v.extend([first, last, tm.default_char as u8, tm.break_char as u8]);
    v.extend([
        tm.italic,
        tm.underlined,
        tm.struck_out,
        tm.pitch_and_family,
        tm.charset,
    ]);
    v.resize(56, 0);
    v
}

fn get_text_metrics(ctx: &mut Context, hdc: HDC, out: u32, ansi: bool) -> bool {
    let Some(f) = realize(&mut gdi32::lock(), hdc) else {
        return false;
    };
    if out == 0 {
        return false;
    }
    let DcFont::Real(r, _) = &f;
    let tm = with_realized_charset(r);
    let bytes = if ansi {
        textmetric_a(&tm)
    } else {
        textmetric_w(&tm)
    };
    guest::write_bytes(&mut ctx.memory, out, &bytes)
}

// Wine: dlls/win32u/font.c NtGdiGetTextMetricsW
#[win32_derive::dllexport(nolock)]
pub fn GetTextMetricsW(ctx: &mut Context, hdc: HDC, lptm: u32) -> bool {
    get_text_metrics(ctx, hdc, lptm, false)
}

// Wine: dlls/gdi32/text.c GetTextMetricsA
#[win32_derive::dllexport(nolock)]
pub fn GetTextMetricsA(ctx: &mut Context, hdc: HDC, lptm: u32) -> bool {
    get_text_metrics(ctx, hdc, lptm, true)
}

// Wine: dlls/win32u/font.c font_GetTextFace (the name and its NUL, cut to `count`; with no
// buffer, the length with the NUL)
#[win32_derive::dllexport(nolock)]
pub fn GetTextFaceW(ctx: &mut Context, hdc: HDC, c: i32, lpName: u32) -> i32 {
    let Some(f) = realize(&mut gdi32::lock(), hdc) else {
        return 0;
    };
    let mut name: Vec<u16> = f.name().encode_utf16().collect();
    name.push(0);
    let len = name.len() as i32;
    if lpName == 0 {
        return len;
    }
    let n = (c.max(0) as usize).min(name.len());
    if n == 0 {
        return 0;
    }
    let mut out: Vec<u8> = name
        .get(..n)
        .unwrap_or_default()
        .iter()
        .flat_map(|c| c.to_le_bytes())
        .collect();
    // lstrcpynW: the last character copied is the NUL.
    let end = out.len();
    if let Some(last) = out.get_mut(end.saturating_sub(2)..) {
        last.fill(0);
    }
    guest::write_bytes(&mut ctx.memory, lpName, &out);
    n as i32
}

// provenance: wine-port dlls/gdi32/text.c GetTextFaceA (lines 1314-1337) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
// Wine: dlls/gdi32/text.c GetTextFaceA (the count without the NUL when a buffer is given)
#[win32_derive::dllexport(nolock)]
pub fn GetTextFaceA(ctx: &mut Context, hdc: HDC, c: i32, lpName: u32) -> i32 {
    let Some(f) = realize(&mut gdi32::lock(), hdc) else {
        return 0;
    };
    let mut name: Vec<u8> = f
        .name()
        .encode_utf16()
        .map(|c| crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
        .collect();
    name.push(0);
    if lpName == 0 {
        return name.len() as i32;
    }
    if c <= 0 {
        return 0;
    }
    let n = (c as usize).min(name.len());
    let mut out = name.get(..n).unwrap_or_default().to_vec();
    if let Some(last) = out.last_mut() {
        *last = 0;
    }
    guest::write_bytes(&mut ctx.memory, lpName, &out);
    // WideCharToMultiByte's count (with the NUL; `c` when it didn't fit), less the NUL.
    let res = if n < name.len() { c } else { name.len() as i32 };
    res.saturating_sub(1)
}

/// Wine: dlls/win32u/font.c NtGdiGetTextExtentExW: each character's end position, how many fit
/// in `max_ext` (when asked), and the string's size.
fn text_extent(
    ctx: &mut Context,
    hdc: HDC,
    text: &[u32],
    indices: bool,
    max_ext: i32,
    nfit: u32,
    dxs: u32,
    size: u32,
) -> bool {
    let Some(f) = realize(&mut gdi32::lock(), hdc) else {
        return false;
    };
    let mut pos = Vec::with_capacity(text.len());
    let mut x = 0i32;
    let advances = match indices {
        // Wine: font.c font_GetTextExtentExPointI, each glyph's GGO_METRICS A + B + C.
        true => with_face(hdc, |r, f| match f {
            Some(f) => text
                .iter()
                .map(|&i| r.glyph_for_index(f, i).map_or(0, |g| r.glyph_advance(f, g)))
                .collect(),
            None => vec![r.tm.ave_char_width; text.len()],
        })
        .unwrap_or_default(),
        false => f.advances(text),
    };
    let mut advances = advances;
    let (extra, break_extra, break_rem) = gdi32::lock().dcs.get(hdc).map_or((0, 0, 0), |dc| {
        (dc.char_extra, dc.break_extra, dc.break_rem)
    });
    let break_char = f.tm().break_char as u32;
    let break_glyph = match indices {
        true => with_face(hdc, |r, face| {
            face.map(|face| r.glyph_indices(face, &[break_char], false))
        })
        .flatten()
        .and_then(|g| g.first().copied())
        .map(u32::from),
        false => Some(break_char),
    };
    justify(
        &mut advances,
        |i| text.get(i).copied() == break_glyph,
        break_extra,
        break_rem,
    );
    // Wine: font.c NtGdiGetTextExtentExW: char_extra after every character.
    for a in advances.iter_mut() {
        *a = a.saturating_add(extra);
    }
    for a in advances {
        x = x.saturating_add(a);
        pos.push(x);
    }
    if nfit != 0 {
        // max_ext is compared unsigned: -1 fits everything.
        let fit = pos
            .iter()
            .take_while(|&&p| p as u32 <= max_ext as u32)
            .count();
        ctx.memory.write::<i32>(nfit, fit as i32);
        if dxs != 0 {
            write_ints(&mut ctx.memory, dxs, pos.get(..fit).unwrap_or_default());
        }
    } else if dxs != 0 {
        write_ints(&mut ctx.memory, dxs, &pos);
    }
    if size != 0 {
        // Wine: font.c get_char_positions: an empty string is 0 x 0, not the font's height.
        let cy = if text.is_empty() { 0 } else { f.tm().height };
        write_ints(&mut ctx.memory, size, &[x, cy]);
    }
    true
}

// Wine: dlls/gdi32/text.c GetTextExtentExPointW
#[win32_derive::dllexport(nolock)]
pub fn GetTextExtentExPointW(
    ctx: &mut Context,
    hdc: HDC,
    lpszString: u32,
    cchString: i32,
    nMaxExtent: i32,
    lpnFit: u32,
    lpnDx: u32,
    lpSize: u32,
) -> bool {
    if cchString < 0 {
        return false;
    }
    if lpnFit != 0 {
        ctx.memory.write::<i32>(lpnFit, 0);
    }
    if unreadable_string(
        &ctx.memory,
        "GetTextExtentExPointW",
        lpszString,
        (cchString as usize).saturating_mul(2),
    ) {
        return false;
    }
    let text = read_w(&ctx.memory, lpszString, cchString as usize);
    text_extent(ctx, hdc, &text, false, nMaxExtent, lpnFit, lpnDx, lpSize)
}

/// Each character's advance with the DC's justification added: break_extra for every break
/// character (tmBreakChar; with glyph indices, its glyph), and one more pixel for each of the
/// first break_rem of them. Wine: dlls/win32u/font.c get_char_positions,
/// get_char_positions_indices.
fn justify(advances: &mut [i32], is_break: impl Fn(usize) -> bool, extra: i32, rem: i32) {
    if extra == 0 && rem == 0 {
        return;
    }
    let mut rem = rem;
    for (i, a) in advances.iter_mut().enumerate() {
        if is_break(i) {
            *a = a.saturating_add(extra);
            if rem > 0 {
                *a = a.saturating_add(1);
                rem = rem.saturating_sub(1);
            }
        }
    }
}

// Wine: dlls/gdi32/dc.c SetTextCharacterExtra (the previous value; 0x80000000 for a bad DC,
// Windows sets ERROR_INVALID_PARAMETER: gdi32 tests dc.c:94)
#[win32_derive::dllexport(nolock)]
pub fn SetTextCharacterExtra(_ctx: &mut Context, hdc: HDC, extra: i32) -> i32 {
    let mut state = gdi32::lock();
    let Some(dc) = state.dcs.get_mut(hdc) else {
        drop(state);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0x8000_0000u32 as i32;
    };
    std::mem::replace(&mut dc.char_extra, extra)
}

// Wine: dlls/gdi32/dc.c GetTextCharacterExtra (0x80000000 for a bad DC)
#[win32_derive::dllexport(nolock)]
pub fn GetTextCharacterExtra(_ctx: &mut Context, hdc: HDC) -> i32 {
    set_dc_value(hdc, 0x8000_0000, |dc| dc.char_extra as u32) as i32
}

// Wine: dlls/win32u/font.c NtGdiSetTextJustification: the extra pixels (MM_TEXT: as given,
// made positive) over `breaks` break characters, the remainder one pixel each over the first
// ones; no extra, no breaks. FALSE for a bad DC.
#[win32_derive::dllexport(nolock)]
pub fn SetTextJustification(_ctx: &mut Context, hdc: HDC, extra: i32, count: i32) -> bool {
    set_dc_value(hdc, 0, |dc| {
        let extra = extra.saturating_abs();
        let breaks = if extra == 0 { 0 } else { count };
        match extra.checked_div(breaks) {
            Some(each) if breaks != 0 => {
                dc.break_extra = each;
                dc.break_rem = extra.saturating_sub(breaks.saturating_mul(each));
            }
            _ => {
                dc.break_extra = 0;
                dc.break_rem = 0;
            }
        }
        1
    }) != 0
}

// Wine: dlls/gdi32/text.c GetTextExtentExPointI, dlls/win32u/font.c NtGdiGetTextExtentExW
// (flags 1: glyph indices)
#[win32_derive::dllexport(nolock)]
pub fn GetTextExtentExPointI(
    ctx: &mut Context,
    hdc: HDC,
    lpwszString: u32,
    cwchString: i32,
    nMaxExtent: i32,
    lpnFit: u32,
    lpnDx: u32,
    lpSize: u32,
) -> bool {
    if cwchString < 0 {
        return false;
    }
    let idx = read_w(&ctx.memory, lpwszString, cwchString as usize);
    text_extent(ctx, hdc, &idx, true, nMaxExtent, lpnFit, lpnDx, lpSize)
}

// Wine: dlls/gdi32/text.c GetTextExtentPointI
#[win32_derive::dllexport(nolock)]
pub fn GetTextExtentPointI(ctx: &mut Context, hdc: HDC, pgiIn: u32, cgi: i32, psize: u32) -> bool {
    GetTextExtentExPointI(ctx, hdc, pgiIn, cgi, 0, 0, 0, psize)
}

// Wine: dlls/gdi32/text.c GetTextExtentExPointA (count < 0 or max_ext < -1: FALSE)
#[win32_derive::dllexport(nolock)]
pub fn GetTextExtentExPointA(
    ctx: &mut Context,
    hdc: HDC,
    lpszString: u32,
    cchString: i32,
    nMaxExtent: i32,
    lpnFit: u32,
    lpnDx: u32,
    lpSize: u32,
) -> bool {
    if cchString < 0 || nMaxExtent < -1 {
        return false;
    }
    if lpnFit != 0 {
        ctx.memory.write::<i32>(lpnFit, 0);
    }
    if unreadable_string(
        &ctx.memory,
        "GetTextExtentExPointA",
        lpszString,
        cchString as usize,
    ) {
        return false;
    }
    let (text, _) = text_a(&ctx.memory, hdc, lpszString, cchString as usize);
    if text.len() != cchString as usize && (lpnFit != 0 || lpnDx != 0) {
        // Wine copies each double-byte character's extent to both its bytes, and counts the fit
        // in bytes (WideCharToMultiByte).
        crate::faked::faked!(
            kind: "differs",
            "gdi32",
            "GetTextExtentExPointA: a double-byte string's lpnFit and lpnDx are per character, not per byte"
        );
    }
    text_extent(ctx, hdc, &text, false, nMaxExtent, lpnFit, lpnDx, lpSize)
}

// Wine: dlls/gdi32/text.c GetTextExtentPoint32W
#[win32_derive::dllexport(nolock)]
pub fn GetTextExtentPoint32W(
    ctx: &mut Context,
    hdc: HDC,
    lpString: u32,
    c: i32,
    psizl: u32,
) -> bool {
    GetTextExtentExPointW(ctx, hdc, lpString, c, 0, 0, 0, psizl)
}

// Wine: dlls/gdi32/text.c GetTextExtentPoint32A
#[win32_derive::dllexport(nolock)]
pub fn GetTextExtentPoint32A(
    ctx: &mut Context,
    hdc: HDC,
    lpString: u32,
    c: i32,
    psizl: u32,
) -> bool {
    GetTextExtentExPointA(ctx, hdc, lpString, c, 0, 0, 0, psizl)
}

// Wine: dlls/gdi32/text.c GetTextExtentPointW (GetTextExtentPoint32W)
#[win32_derive::dllexport(nolock)]
pub fn GetTextExtentPointW(ctx: &mut Context, hdc: HDC, lpString: u32, c: i32, psizl: u32) -> bool {
    GetTextExtentPoint32W(ctx, hdc, lpString, c, psizl)
}

// Wine: dlls/gdi32/text.c GetTextExtentPointA
#[win32_derive::dllexport(nolock)]
pub fn GetTextExtentPointA(ctx: &mut Context, hdc: HDC, lpString: u32, c: i32, psizl: u32) -> bool {
    GetTextExtentPoint32A(ctx, hdc, lpString, c, psizl)
}

/// Wine: dlls/gdi32/text.c GdiGetCharDimensions: fills optional TEXTMETRICW and height,
/// measures the 52-letter Latin alphabet, and returns `(sz.cx / 26 + 1) / 2` (0 on bad DC).
// provenance: wine-port dlls/gdi32/text.c GdiGetCharDimensions (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn GdiGetCharDimensions(ctx: &mut Context, hdc: HDC, lptm: u32, height: u32) -> i32 {
    if lptm != 0 && !GetTextMetricsW(ctx, hdc, lptm) {
        return 0;
    }
    let Some(f) = realize(&mut gdi32::lock(), hdc) else {
        return 0;
    };
    let tm = f.tm();
    let cy = tm.height;
    if height != 0 && !guest::write_bytes(&mut ctx.memory, height, &cy.to_le_bytes()) {
        guest::bad_pointer("GdiGetCharDimensions", height);
        return 0;
    }
    const ALPHABET: [u32; 52] = [
        b'a' as u32,
        b'b' as u32,
        b'c' as u32,
        b'd' as u32,
        b'e' as u32,
        b'f' as u32,
        b'g' as u32,
        b'h' as u32,
        b'i' as u32,
        b'j' as u32,
        b'k' as u32,
        b'l' as u32,
        b'm' as u32,
        b'n' as u32,
        b'o' as u32,
        b'p' as u32,
        b'q' as u32,
        b'r' as u32,
        b's' as u32,
        b't' as u32,
        b'u' as u32,
        b'v' as u32,
        b'w' as u32,
        b'x' as u32,
        b'y' as u32,
        b'z' as u32,
        b'A' as u32,
        b'B' as u32,
        b'C' as u32,
        b'D' as u32,
        b'E' as u32,
        b'F' as u32,
        b'G' as u32,
        b'H' as u32,
        b'I' as u32,
        b'J' as u32,
        b'K' as u32,
        b'L' as u32,
        b'M' as u32,
        b'N' as u32,
        b'O' as u32,
        b'P' as u32,
        b'Q' as u32,
        b'R' as u32,
        b'S' as u32,
        b'T' as u32,
        b'U' as u32,
        b'V' as u32,
        b'W' as u32,
        b'X' as u32,
        b'Y' as u32,
        b'Z' as u32,
    ];
    let extra = gdi32::lock().dcs.get(hdc).map_or(0, |dc| dc.char_extra);
    let mut cx = 0i32;
    for a in f.advances(&ALPHABET) {
        cx = cx.saturating_add(a.saturating_add(extra));
    }
    cx.checked_div(26)
        .unwrap_or(0)
        .saturating_add(1)
        .checked_div(2)
        .unwrap_or(0)
}

/// Wine: dlls/win32u/font.c NtGdiGetCharWidthW (last < first: FALSE).
fn char_widths(ctx: &mut Context, hdc: HDC, chars: &[u32], out: u32) -> bool {
    let Some(f) = realize(&mut gdi32::lock(), hdc) else {
        return false;
    };
    out != 0 && write_ints(&mut ctx.memory, out, &f.advances(chars))
}

// Wine: dlls/gdi32/text.c GetCharWidth32W
#[win32_derive::dllexport(nolock)]
pub fn GetCharWidth32W(
    ctx: &mut Context,
    hdc: HDC,
    iFirst: u32,
    iLast: u32,
    lpBuffer: u32,
) -> bool {
    if iLast < iFirst {
        return false;
    }
    let chars: Vec<u32> = (iFirst..=iLast.min(iFirst.saturating_add(0xffff))).collect();
    char_widths(ctx, hdc, &chars, lpBuffer)
}

// Wine: dlls/gdi32/text.c GetCharWidthW (as GetCharWidth32W)
#[win32_derive::dllexport(nolock)]
pub fn GetCharWidthW(ctx: &mut Context, hdc: HDC, iFirst: u32, iLast: u32, lpBuffer: u32) -> bool {
    GetCharWidth32W(ctx, hdc, iFirst, iLast, lpBuffer)
}

// Wine: dlls/gdi32/text.c GetCharWidth32A (the bytes first..last through the DC font's code
// page, get_chars_by_range)
#[win32_derive::dllexport(nolock)]
pub fn GetCharWidth32A(
    ctx: &mut Context,
    hdc: HDC,
    iFirst: u32,
    iLast: u32,
    lpBuffer: u32,
) -> bool {
    let Some(chars) = chars_by_range(hdc, iFirst, iLast) else {
        return false;
    };
    char_widths(ctx, hdc, &chars, lpBuffer)
}

// Wine: dlls/gdi32/text.c GetCharWidthA (as GetCharWidth32A)
#[win32_derive::dllexport(nolock)]
pub fn GetCharWidthA(ctx: &mut Context, hdc: HDC, iFirst: u32, iLast: u32, lpBuffer: u32) -> bool {
    GetCharWidth32A(ctx, hdc, iFirst, iLast, lpBuffer)
}

// --- glyphs: indices, outlines, ABC widths ---------------------------------------------------

const GGO_METRICS: u32 = 0;
const GGO_BITMAP: u32 = 1;
const GGO_NATIVE: u32 = 2;
const GGO_BEZIER: u32 = 3;
const GGO_GRAY2_BITMAP: u32 = 4;
const GGO_GRAY4_BITMAP: u32 = 5;
const GGO_GRAY8_BITMAP: u32 = 6;
const GGO_GLYPH_INDEX: u32 = 0x80;
const GGO_UNHINTED: u32 = 0x100;
const GGI_MARK_NONEXISTING_GLYPHS: u32 = 1;
/// MAT2's identity: four FIXEDs (WORD fract, short value), 1.0 0 0 1.0.
const MAT2_IDENTITY: [u8; 16] = [0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0];

/// The DC's realised font and its parsed file, for `f` (the face None when the font's file
/// can't be read: logged by Realized::data). None: no such DC.
fn with_face<T>(hdc: HDC, f: impl FnOnce(&Realized, Option<&ttf_parser::Face>) -> T) -> Option<T> {
    let font = realize(&mut gdi32::lock(), hdc)?;
    let DcFont::Real(r, _) = &font;
    let data = r.data();
    let face = data
        .as_deref()
        .and_then(|d| ttf_parser::Face::parse(d, 0).ok());
    Some(f(r, face.as_ref()))
}

/// Wine: dlls/win32u/font.c NtGdiGetGlyphIndicesW, font_GetGlyphIndices (GDI_ERROR for a bad
/// DC; else the count, an index written for each character).
fn glyph_indices(ctx: &mut Context, hdc: HDC, text: &[u32], out: u32, flags: u32) -> u32 {
    let mark = flags & GGI_MARK_NONEXISTING_GLYPHS != 0;
    let Some(gi) = with_face(hdc, |r, f| match f {
        Some(f) => r.glyph_indices(f, text, mark),
        None => vec![if mark { 0xffff } else { 0 }; text.len()],
    }) else {
        return GDI_ERROR;
    };
    let bytes: Vec<u8> = gi.iter().flat_map(|g| g.to_le_bytes()).collect();
    if !bytes.is_empty() && !guest::write_bytes(&mut ctx.memory, out, &bytes) {
        return GDI_ERROR;
    }
    text.len() as u32
}

// Wine: dlls/win32u/font.c NtGdiGetGlyphIndicesW
#[win32_derive::dllexport(nolock)]
pub fn GetGlyphIndicesW(ctx: &mut Context, hdc: HDC, lpstr: u32, c: i32, pgi: u32, fl: u32) -> u32 {
    let len = (c.max(0) as usize).saturating_mul(2);
    if unreadable_string(&ctx.memory, "GetGlyphIndicesW", lpstr, len) {
        return GDI_ERROR;
    }
    let text = read_w(&ctx.memory, lpstr, c.max(0) as usize);
    glyph_indices(ctx, hdc, &text, pgi, fl)
}

// Wine: dlls/gdi32/text.c GetGlyphIndicesA (the string through the ANSI code page)
#[win32_derive::dllexport(nolock)]
pub fn GetGlyphIndicesA(ctx: &mut Context, hdc: HDC, lpstr: u32, c: i32, pgi: u32, fl: u32) -> u32 {
    if unreadable_string(&ctx.memory, "GetGlyphIndicesA", lpstr, c.max(0) as usize) {
        return GDI_ERROR;
    }
    // Wine: dlls/gdi32/text.c GetGlyphIndicesA converts with text_mbtowc, through the DC font's
    // code page (GdiGetCodePage), not the ANSI one (issue 1651).
    let bytes = guest::bytes(&ctx.memory, lpstr, c.max(0) as usize).unwrap_or_default();
    let text: Vec<u32> = crate::kernel32::mb_to_unicode(dc_code_page(hdc), 0, bytes)
        .into_iter()
        .map(u32::from)
        .collect();
    glyph_indices(ctx, hdc, &text, pgi, fl)
}

/// The charset a font realizes with: the LOGFONT's when the face's code page bits (fsCsb[0])
/// cover it, else the face's own (ANSI_CHARSET, or SYMBOL_CHARSET for a symbol face). Wine picks
/// the requested charset when the face supports it (gdi32 font.c test_font_charset: Arial with
/// RUSSIAN_CHARSET reports RUSSIAN_CHARSET and code page 1251; issue 1651).
// Wine: dlls/win32u/font.c select_font / freetype.c get_nearest_charset
fn realized_charset(r: &font::Realized, f: Option<&ttf_parser::Face>) -> u32 {
    const SYMBOL_CHARSET: u32 = 2;
    let own = u32::from(r.tm.charset);
    let want = u32::from(r.lf.charset);
    if own == SYMBOL_CHARSET || want == SYMBOL_CHARSET {
        return own;
    }
    match CHARSET_INFO.iter().find(|&&(cs, _, _)| cs == want) {
        Some(&(_, _, bit)) if r.font_signature(f)[4] & bit != 0 => want,
        _ => own,
    }
}

/// The charset `r` realized with (realized_charset), cached on the font (issue 1671: the A text
/// functions ask on every call). The face is parsed only when the LOGFONT asks for another
/// charset than the face's own that has code page bits to check: ANSI and DEFAULT fonts, and
/// symbol ones, never parse it.
// Wine: dlls/win32u/font.c select_font (font->charset, set once when the font is selected)
fn charset_of(r: &Realized) -> u32 {
    const SYMBOL_CHARSET: u8 = 2;
    *r.charset.get_or_init(|| {
        let (own, want) = (r.tm.charset, r.lf.charset);
        if own == want
            || own == SYMBOL_CHARSET
            || want == SYMBOL_CHARSET
            || !CHARSET_INFO.iter().any(|&(cs, _, _)| cs == u32::from(want))
        {
            return realized_charset(r, None);
        }
        let data = r.data();
        let face = data
            .as_deref()
            .and_then(|d| ttf_parser::Face::parse(d, 0).ok());
        realized_charset(r, face.as_ref())
    })
}

/// The font's TEXTMETRIC with tmCharSet the charset it realized with (charset_of; Wine sets
/// font->charset in select_font and reports it as tmCharSet).
// Wine: dlls/win32u/font.c select_font, freetype.c get_nearest_charset
fn with_realized_charset(r: &Realized) -> TextMetric {
    let mut tm = r.tm.clone();
    tm.charset = charset_of(r) as u8;
    tm
}

/// The DC font's code page (Wine's dc_attr->font_code_page): its charset's ANSI code page
/// (CHARSET_INFO), CP_OEMCP for OEM_CHARSET, else CP_ACP (DEFAULT_CHARSET and the made-up
/// ones); CP_ACP for a DC without a font.
// Wine: dlls/win32u/font.c update_font_code_page; dlls/gdi32/text.c GdiGetCodePage
fn dc_code_page(hdc: HDC) -> u32 {
    const CP_ACP: u32 = 0;
    const CP_OEMCP: u32 = 1;
    const OEM_CHARSET: u32 = 255;
    let Some(DcFont::Real(r, _)) = realize(&mut gdi32::lock(), hdc) else {
        return CP_ACP;
    };
    let charset = charset_of(&r);
    if let Some(&(_, cp, _)) = CHARSET_INFO.iter().find(|&&(cs, _, _)| cs == charset) {
        return cp;
    }
    if charset == OEM_CHARSET {
        CP_OEMCP
    } else {
        CP_ACP
    }
}

/// GLYPHMETRICS: gmBlackBoxX, gmBlackBoxY (UINT), gmptGlyphOrigin (POINT), gmCellIncX,
/// gmCellIncY (short).
fn glyph_metrics_bytes(g: &font::GlyphInfo) -> Vec<u8> {
    let mut b = Vec::with_capacity(20);
    b.extend_from_slice(&g.black_box.0.to_le_bytes());
    b.extend_from_slice(&g.black_box.1.to_le_bytes());
    b.extend_from_slice(&g.origin.0.to_le_bytes());
    b.extend_from_slice(&g.origin.1.to_le_bytes());
    b.extend_from_slice(&(g.cell_inc as i16).to_le_bytes());
    b.extend_from_slice(&0i16.to_le_bytes());
    b
}

// Wine: dlls/win32u/font.c NtGdiGetGlyphOutline, get_glyph_outline; freetype.c
// freetype_get_glyph_outline, get_mono_glyph_bitmap, get_antialias_glyph_bitmap
#[win32_derive::dllexport(nolock)]
pub fn GetGlyphOutlineW(
    ctx: &mut Context,
    hdc: HDC,
    uChar: u32,
    fuFormat: u32,
    lpgm: u32,
    cjBuffer: u32,
    pvBuffer: u32,
    lpmat2: u32,
) -> u32 {
    if lpmat2 == 0 {
        return GDI_ERROR;
    }
    if guest::bytes(&ctx.memory, lpmat2, 16).is_some_and(|m| m != MAT2_IDENTITY) {
        // Wine transforms the outline by the matrix (get_transform_matrices); ours is drawn
        // untransformed.
        crate::faked::faked!("gdi32", "GetGlyphOutline: a non-identity MAT2 is ignored");
    }
    let by_index = fuFormat & GGO_GLYPH_INDEX != 0;
    let format = fuFormat & !(GGO_GLYPH_INDEX | GGO_UNHINTED);
    let ch = uChar & 0xffff;
    enum Out {
        Error,
        BitmapFont,
        Metrics(font::GlyphInfo),
        /// A bitmap's size and, when it was drawn, its bytes; a glyph without one (needed 0)
        /// is an error when there's a buffer.
        Bitmap(font::GlyphInfo, usize, Option<Vec<u8>>),
        /// Outline records; none (an empty glyph) is 0 bytes.
        Outline(font::GlyphInfo, Vec<u8>),
    }
    let out = with_face(hdc, |r, f| {
        // Wine: dlls/gdi32/tests/font.c test_bitmap_font_metrics: GetGlyphOutline fails on
        // raster/bitmap fonts with GDI_ERROR / ERROR_CAN_NOT_COMPLETE.
        if r.bitmap.is_some() {
            return Out::BitmapFont;
        }
        let Some(f) = f else { return Out::Error };
        let g = if by_index {
            match r.glyph_for_index(f, ch) {
                Some(g) => g,
                None => return Out::Error,
            }
        } else {
            r.glyph(f, ch)
        };
        let info = r.glyph_info(f, g);
        let fmt = match format {
            GGO_METRICS => return Out::Metrics(info),
            GGO_BITMAP => font::GlyphFormat::Mono,
            GGO_GRAY2_BITMAP => font::GlyphFormat::Gray(4),
            GGO_GRAY4_BITMAP => font::GlyphFormat::Gray(16),
            GGO_GRAY8_BITMAP => font::GlyphFormat::Gray(64),
            GGO_NATIVE | GGO_BEZIER => {
                return match r.glyph_outline(f, g, format == GGO_BEZIER) {
                    Some(o) => Out::Outline(info, o),
                    None => Out::Error,
                };
            }
            _ => return Out::Error,
        };
        // Wine: get_mono_glyph_bitmap / get_antialias_glyph_bitmap: the size first; no
        // buffer returns it, an empty glyph or a short buffer fails, all before rendering.
        let needed = font::glyph_bitmap_size(&info, fmt);
        if pvBuffer == 0 || cjBuffer == 0 || needed == 0 || needed > cjBuffer as usize {
            return Out::Bitmap(info, needed, None);
        }
        Out::Bitmap(info, needed, Some(r.glyph_bitmap(f, g, fmt)))
    });
    let (info, ret) = match out {
        None | Some(Out::Error) => return GDI_ERROR,
        Some(Out::BitmapFont) => {
            crate::kernel32::set_last_error(1003); // ERROR_CAN_NOT_COMPLETE
            return GDI_ERROR;
        }
        Some(Out::Metrics(info)) => (info, 1),
        Some(Out::Bitmap(info, needed, bits)) => {
            let needed = u32::try_from(needed).unwrap_or(u32::MAX);
            let ret = match bits {
                _ if pvBuffer == 0 || cjBuffer == 0 => needed,
                Some(bits) => {
                    guest::write_bytes(&mut ctx.memory, pvBuffer, &bits);
                    needed
                }
                None => GDI_ERROR, // an empty glyph, or too small a buffer
            };
            (info, ret)
        }
        Some(Out::Outline(info, recs)) => {
            let needed = recs.len() as u32;
            let ret = if pvBuffer == 0 || cjBuffer == 0 {
                needed
            } else if needed > cjBuffer {
                GDI_ERROR
            } else {
                guest::write_bytes(&mut ctx.memory, pvBuffer, &recs);
                needed
            };
            (info, ret)
        }
    };
    // Wine: get_glyph_outline returns before copying the metrics on an error.
    if ret != GDI_ERROR && lpgm != 0 {
        guest::write_bytes(&mut ctx.memory, lpgm, &glyph_metrics_bytes(&info));
    }
    ret
}

// Wine: dlls/gdi32/text.c GetGlyphOutlineA (a character, not an index, through the DC font's
// code page, GdiGetCodePage)
#[win32_derive::dllexport(nolock)]
pub fn GetGlyphOutlineA(
    ctx: &mut Context,
    hdc: HDC,
    uChar: u32,
    fuFormat: u32,
    lpgm: u32,
    cjBuffer: u32,
    pvBuffer: u32,
    lpmat2: u32,
) -> u32 {
    if lpmat2 == 0 {
        return GDI_ERROR;
    }
    let ch = if fuFormat & GGO_GLYPH_INDEX != 0 {
        uChar
    } else {
        // A lead byte in bits 8-15 makes a two-byte character; else the low byte alone.
        let cp = dc_code_page(hdc);
        let bytes = if crate::kernel32::is_lead_byte(cp, (uChar >> 8) as u8) {
            vec![(uChar >> 8) as u8, uChar as u8]
        } else {
            vec![uChar as u8]
        };
        let w = crate::kernel32::mb_to_unicode(cp, 0, &bytes);
        u32::from(w.first().copied().unwrap_or(0))
    };
    GetGlyphOutlineW(ctx, hdc, ch, fuFormat, lpgm, cjBuffer, pvBuffer, lpmat2)
}

/// Which glyphs to measure: characters, or glyph indices.
enum Glyphs<'a> {
    Chars(&'a [u32]),
    Indices(&'a [u32]),
}

/// The glyphs' ABC widths; None for an index past the font's glyphs (Wine leaves that
/// entry unwritten), or no such DC (the outer None).
fn abc_widths(hdc: HDC, glyphs: Glyphs) -> Option<Vec<Option<(i32, u32, i32)>>> {
    with_face(hdc, |r, f| {
        let n = match glyphs {
            Glyphs::Chars(c) | Glyphs::Indices(c) => c.len(),
        };
        let Some(f) = f else {
            return vec![Some((0, r.tm.ave_char_width.max(0) as u32, 0)); n];
        };
        match glyphs {
            Glyphs::Chars(c) => c
                .iter()
                .map(|&c| Some(r.glyph_info(f, r.glyph(f, c)).abc))
                .collect(),
            Glyphs::Indices(i) => i
                .iter()
                .map(|&i| r.glyph_for_index(f, i).map(|g| r.glyph_info(f, g).abc))
                .collect(),
        }
    })
}

/// Write ABC (or ABCFLOAT) entries, 12 bytes each, skipping the unknown ones.
fn write_abcs(ctx: &mut Context, out: u32, abcs: &[Option<(i32, u32, i32)>], float: bool) -> bool {
    for (i, abc) in abcs.iter().enumerate() {
        let Some((a, b, c)) = *abc else { continue };
        let bytes: Vec<u8> = if float {
            [a as f32, b as f32, c as f32]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect()
        } else {
            [a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes()].concat()
        };
        let at = out.saturating_add((i as u32).saturating_mul(12));
        if !guest::write_bytes(&mut ctx.memory, at, &bytes) {
            return false;
        }
    }
    true
}

/// first..=last, as the W functions' ranges (Wine: count = last - first + 1; a reversed
/// range, which would wrap, fails). The count is capped as GetCharWidth32W's.
fn char_range(first: u32, last: u32) -> Option<Vec<u32>> {
    (last >= first).then(|| (first..=last.min(first.saturating_add(0xffff))).collect())
}

/// The A functions' ranges: first..=last as bytes (a double-byte code page's characters above
/// 0xff as a lead and a trail byte, all in one lead byte's row; a single-byte one's up to 0xff),
/// converted through the DC font's code page.
// Wine: dlls/gdi32/text.c get_chars_by_range (a lone lead byte is 0x1f there: its FIXME)
fn chars_by_range(hdc: HDC, first: u32, last: u32) -> Option<Vec<u32>> {
    if last < first {
        return None;
    }
    let cp = dc_code_page(hdc);
    let dbcs = matches!(cp, 932 | 936 | 949 | 950 | 1361);
    if dbcs && (last > 0xffff || (first ^ last) > 0xff) || !dbcs && last > 0xff {
        return None;
    }
    let mut bytes = Vec::new();
    for c in first..=last {
        if dbcs && c > 0xff {
            bytes.push((c >> 8) as u8);
        }
        if dbcs && c <= 0xff && crate::kernel32::is_lead_byte(cp, c as u8) {
            bytes.push(0x1f);
        } else {
            bytes.push(c as u8);
        }
    }
    Some(
        crate::kernel32::mb_to_unicode(cp, 0, &bytes)
            .into_iter()
            .map(u32::from)
            .collect(),
    )
}

/// Wine: dlls/win32u/font.c NtGdiGetCharABCWidthsW (FALSE for a bad DC or a NULL buffer).
fn get_abc(ctx: &mut Context, hdc: HDC, glyphs: Option<Glyphs>, out: u32, float: bool) -> bool {
    let Some(glyphs) = glyphs else { return false };
    if out == 0 {
        return false;
    }
    let Some(abcs) = abc_widths(hdc, glyphs) else {
        return false;
    };
    write_abcs(ctx, out, &abcs, float)
}

// Wine: dlls/gdi32/text.c GetCharABCWidthsW
#[win32_derive::dllexport(nolock)]
pub fn GetCharABCWidthsW(ctx: &mut Context, hdc: HDC, wFirst: u32, wLast: u32, lpABC: u32) -> bool {
    let chars = char_range(wFirst, wLast);
    get_abc(ctx, hdc, chars.as_deref().map(Glyphs::Chars), lpABC, false)
}

// Wine: dlls/gdi32/text.c GetCharABCWidthsA
#[win32_derive::dllexport(nolock)]
pub fn GetCharABCWidthsA(ctx: &mut Context, hdc: HDC, wFirst: u32, wLast: u32, lpABC: u32) -> bool {
    let chars = chars_by_range(hdc, wFirst, wLast);
    get_abc(ctx, hdc, chars.as_deref().map(Glyphs::Chars), lpABC, false)
}

// Wine: dlls/gdi32/text.c GetCharABCWidthsFloatW (MM_TEXT: the integer widths as floats)
#[win32_derive::dllexport(nolock)]
pub fn GetCharABCWidthsFloatW(
    ctx: &mut Context,
    hdc: HDC,
    iFirst: u32,
    iLast: u32,
    lpABC: u32,
) -> bool {
    let chars = char_range(iFirst, iLast);
    get_abc(ctx, hdc, chars.as_deref().map(Glyphs::Chars), lpABC, true)
}

// Wine: dlls/gdi32/text.c GetCharABCWidthsFloatA
#[win32_derive::dllexport(nolock)]
pub fn GetCharABCWidthsFloatA(
    ctx: &mut Context,
    hdc: HDC,
    iFirst: u32,
    iLast: u32,
    lpABC: u32,
) -> bool {
    let chars = chars_by_range(hdc, iFirst, iLast);
    get_abc(ctx, hdc, chars.as_deref().map(Glyphs::Chars), lpABC, true)
}

/// GetCharABCWidthsI and GetCharWidthI's glyphs: `pgi`'s `count` WORDs, or first..first+count.
fn index_range(mem: &Memory, first: u32, count: u32, pgi: u32) -> Vec<u32> {
    let count = count.min(0x10000) as usize;
    if pgi != 0 {
        guest::bytes(mem, pgi, count.saturating_mul(2))
            .unwrap_or_default()
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([byte(c, 0), byte(c, 1)]) as u32)
            .collect()
    } else {
        (0..count as u32).map(|i| first.saturating_add(i)).collect()
    }
}

// Wine: dlls/gdi32/text.c GetCharABCWidthsI, dlls/win32u/font.c font_GetCharABCWidthsI
#[win32_derive::dllexport(nolock)]
pub fn GetCharABCWidthsI(
    ctx: &mut Context,
    hdc: HDC,
    giFirst: u32,
    cgi: u32,
    pgi: u32,
    pabc: u32,
) -> bool {
    let idx = index_range(&ctx.memory, giFirst, cgi, pgi);
    get_abc(ctx, hdc, Some(Glyphs::Indices(&idx)), pabc, false)
}

// Wine: dlls/gdi32/text.c GetCharWidthI, dlls/win32u/font.c NtGdiGetCharWidthW
// (NTGDI_GETCHARWIDTH_INDICES: each A + B + C)
#[win32_derive::dllexport(nolock)]
pub fn GetCharWidthI(
    ctx: &mut Context,
    hdc: HDC,
    giFirst: u32,
    cgi: u32,
    pgi: u32,
    piWidths: u32,
) -> bool {
    let idx = index_range(&ctx.memory, giFirst, cgi, pgi);
    if piWidths == 0 {
        return false;
    }
    let Some(abcs) = abc_widths(hdc, Glyphs::Indices(&idx)) else {
        return false;
    };
    let widths: Vec<i32> = abcs
        .iter()
        .map(|abc| abc.map_or(0, |(a, b, c)| a.saturating_add(b as i32).saturating_add(c)))
        .collect();
    write_ints(&mut ctx.memory, piWidths, &widths)
}

/// Wine: dlls/win32u/font.c NtGdiGetCharWidthW without NTGDI_GETCHARWIDTH_INT: the widths
/// times |xformVport2World.eM11| / 16 (MM_TEXT: the width / 16, as Windows; gdi32's font.c
/// get_char_width_proc checks i / 16.0 == f).
fn char_widths_float(ctx: &mut Context, hdc: HDC, chars: Option<Vec<u32>>, out: u32) -> bool {
    let Some(chars) = chars else { return false };
    let Some(f) = realize(&mut gdi32::lock(), hdc) else {
        return false;
    };
    let bytes: Vec<u8> = f
        .advances(&chars)
        .iter()
        .flat_map(|&w| (w as f32 / 16.0).to_le_bytes())
        .collect();
    out != 0 && guest::write_bytes(&mut ctx.memory, out, &bytes)
}

// Wine: dlls/gdi32/text.c GetCharWidthFloatW
#[win32_derive::dllexport(nolock)]
pub fn GetCharWidthFloatW(
    ctx: &mut Context,
    hdc: HDC,
    iFirst: u32,
    iLast: u32,
    pxBuffer: u32,
) -> bool {
    char_widths_float(ctx, hdc, char_range(iFirst, iLast), pxBuffer)
}

// Wine: dlls/gdi32/text.c GetCharWidthFloatA
#[win32_derive::dllexport(nolock)]
pub fn GetCharWidthFloatA(
    ctx: &mut Context,
    hdc: HDC,
    iFirst: u32,
    iLast: u32,
    pxBuffer: u32,
) -> bool {
    char_widths_float(ctx, hdc, chars_by_range(hdc, iFirst, iLast), pxBuffer)
}

/// Wine: dlls/win32u/font.c NtGdiGetFontData, freetype.c freetype_get_font_data: the table's
/// size without a buffer (or with a size of 0); else up to that many bytes from `dwOffset`
/// into it (a read past the file's end, or a missing table, GDI_ERROR). A bitmap face isn't
/// an sfnt in Wine (a .fon): GDI_ERROR.
#[win32_derive::dllexport(nolock)]
pub fn GetFontData(
    ctx: &mut Context,
    hdc: HDC,
    dwTable: u32,
    dwOffset: u32,
    pvBuffer: u32,
    cjBuffer: u32,
) -> u32 {
    let Some(font) = realize(&mut gdi32::lock(), hdc) else {
        return GDI_ERROR;
    };
    let DcFont::Real(r, _) = &font;
    if r.bitmap.is_some() {
        return GDI_ERROR;
    }
    let Some(data) = r.data() else {
        return GDI_ERROR;
    };
    let Some((start, len)) = font::sfnt_table(&data, dwTable) else {
        return GDI_ERROR;
    };
    if pvBuffer == 0 || cjBuffer == 0 {
        return len as u32;
    }
    let n = (cjBuffer as usize).min(len);
    let Some(bytes) = start
        .checked_add(dwOffset as usize)
        .and_then(|at| data.get(at..at.checked_add(n)?))
    else {
        return GDI_ERROR;
    };
    if !guest::write_bytes(&mut ctx.memory, pvBuffer, bytes) {
        return GDI_ERROR;
    }
    n as u32
}

/// The DC's font's kerning pairs. None: no such DC.
fn kerning_pairs(hdc: HDC) -> Option<Vec<(u16, u16, i32)>> {
    let font = realize(&mut gdi32::lock(), hdc)?;
    let DcFont::Real(r, _) = &font;
    let Some(data) = r.data() else {
        return Some(Vec::new());
    };
    let pairs = ttf_parser::Face::parse(&data, 0)
        .map(|f| r.kerning_pairs(&f, &data))
        .unwrap_or_default();
    Some(pairs)
}

/// KERNINGPAIRs (WORD wFirst, WORD wSecond, int iKernAmount), at most `count` of them; the
/// number written, or with no buffer the number there are.
fn write_kerning_pairs(ctx: &mut Context, pairs: &[(u16, u16, i32)], count: u32, out: u32) -> u32 {
    if count == 0 || out == 0 {
        return pairs.len() as u32;
    }
    let n = pairs.len().min(count as usize);
    let bytes: Vec<u8> = pairs
        .iter()
        .take(n)
        .flat_map(|&(a, b, k)| {
            [a.to_le_bytes(), b.to_le_bytes()]
                .concat()
                .into_iter()
                .chain(k.to_le_bytes())
        })
        .collect();
    if !bytes.is_empty() && !guest::write_bytes(&mut ctx.memory, out, &bytes) {
        return 0;
    }
    n as u32
}

// Wine: dlls/win32u/font.c NtGdiGetKerningPairs, font_GetKerningPairs (a buffer with a count
// of 0: ERROR_INVALID_PARAMETER and 0; a bad DC 0)
#[win32_derive::dllexport(nolock)]
pub fn GetKerningPairsW(ctx: &mut Context, hdc: HDC, nPairs: u32, lpKernPair: u32) -> u32 {
    if nPairs == 0 && lpKernPair != 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(pairs) = kerning_pairs(hdc) else {
        return 0;
    };
    write_kerning_pairs(ctx, &pairs, nPairs, lpKernPair)
}

// Wine: dlls/gdi32/text.c GetKerningPairsA: the pairs whose characters both have a byte in the
// DC font's code page (kerning_pairs_a), as bytes.
#[win32_derive::dllexport(nolock)]
pub fn GetKerningPairsA(ctx: &mut Context, hdc: HDC, nPairs: u32, lpKernPair: u32) -> u32 {
    if nPairs == 0 && lpKernPair != 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(pairs) = kerning_pairs(hdc) else {
        return 0;
    };
    let ansi = kerning_pairs_a(dc_code_page(hdc), &pairs);
    if lpKernPair == 0 {
        return ansi.len() as u32;
    }
    write_kerning_pairs(ctx, &ansi, nPairs, lpKernPair)
}

/// GetKerningPairsA's pairs: those whose characters both convert to one byte in code page `cp`
/// that isn't its default character ('?'; CP_SYMBOL has none, and fails a character without a
/// byte), as bytes.
// Wine: dlls/gdi32/text.c GetKerningPairsA (WideCharToMultiByte into a 1-byte buffer,
// GetCPInfo's DefaultChar[0])
pub(super) fn kerning_pairs_a(cp: u32, pairs: &[(u16, u16, i32)]) -> Vec<(u16, u16, i32)> {
    const CP_SYMBOL: u32 = 42;
    let default = if cp == CP_SYMBOL { 0 } else { b'?' };
    let byte = |c: u16| match crate::kernel32::unicode_char_to_mb(cp, c)?.as_slice() {
        &[b] if b != default => Some(u16::from(b)),
        _ => None,
    };
    pairs
        .iter()
        .filter_map(|&(a, b, k)| Some((byte(a)?, byte(b)?, k)))
        .collect()
}

const GCP_REORDER: u32 = 0x0002;
const GCP_USEKERNING: u32 = 0x0008;

/// GCP_RESULTS: lStructSize, then lpOutString, lpOrder, lpDx, lpCaretPos, lpClass, lpGlyphs,
/// nGlyphs, nMaxFit (the same layout for A and W).
struct GcpResults {
    out_string: u32,
    order: u32,
    dx: u32,
    caret_pos: u32,
    class: u32,
    glyphs: u32,
    n_glyphs: u32,
}

impl GcpResults {
    fn read(mem: &Memory, at: u32) -> Option<Self> {
        let v = read_ints(mem, at, 8);
        let f = |i: usize| v.get(i).map(|&x| x as u32);
        Some(Self {
            out_string: f(1)?,
            order: f(2)?,
            dx: f(3)?,
            caret_pos: f(4)?,
            class: f(5)?,
            glyphs: f(6)?,
            n_glyphs: f(7)?,
        })
    }
}

/// Right-to-left characters (Hebrew, Arabic and their presentation forms), which
/// GCP_REORDER's BiDi pass would move.
fn is_rtl(c: u32) -> bool {
    matches!(c, 0x0590..=0x08ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff)
}

/// GetCharacterPlacementW for `text` (characters), writing what `results` asks for; `ansi`:
/// lpOutString takes bytes. Wine: dlls/gdi32/text.c GetCharacterPlacementW, kern_string;
/// GetCharacterPlacementA.
fn character_placement(
    ctx: &mut Context,
    hdc: HDC,
    text: &[u32],
    results: u32,
    flags: u32,
    ansi: Option<u32>,
) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let Some(f) = realize(&mut gdi32::lock(), hdc) else {
        return 0;
    };
    let advances = f.advances(text);
    // Wine sizes the string (and each caret step) with GetTextExtentPoint32W, so the DC's
    // character extra and justification count; lpDx is GetCharWidth32W's, without them.
    let (extra, break_extra, break_rem) = gdi32::lock().dcs.get(hdc).map_or((0, 0, 0), |dc| {
        (dc.char_extra, dc.break_extra, dc.break_rem)
    });
    let break_char = f.tm().break_char as u32;
    let mut spaced = advances.clone();
    justify(
        &mut spaced,
        |i| text.get(i).copied() == Some(break_char),
        break_extra,
        break_rem,
    );
    let width = spaced
        .iter()
        .fold(0i32, |w, &a| w.saturating_add(a).saturating_add(extra));
    // One character's extent on its own: a break character gets the extra and, while there's
    // a remainder, one pixel more (get_char_positions over a one-character string).
    let one = |i: usize| -> i32 {
        let mut a = [advances.get(i).copied().unwrap_or(0)];
        justify(
            &mut a,
            |_| text.get(i).copied() == Some(break_char),
            break_extra,
            break_rem,
        );
        a.first().copied().unwrap_or(0).saturating_add(extra)
    };
    let height = f.tm().height;
    let make_long = |cx: i32| (cx as u32 & 0xffff) | ((height as u32 & 0xffff) << 16);
    if results == 0 {
        return make_long(width);
    }
    let Some(r) = GcpResults::read(&ctx.memory, results) else {
        return 0;
    };
    if flags & !(GCP_REORDER | GCP_USEKERNING) != 0 {
        crate::faked::faked!(
            "gdi32",
            "GetCharacterPlacement: flags other than GCP_REORDER and GCP_USEKERNING ignored (as Wine's FIXME)"
        );
    }
    if r.class != 0 {
        crate::faked::faked!(
            "gdi32",
            "GetCharacterPlacement: lpClass not filled (as Wine's FIXME)"
        );
    }
    let n = text.len().min(r.n_glyphs as usize);
    let set = text.get(..n).unwrap_or_default();
    ctx.memory
        .write::<u32>(results.saturating_add(28), n as u32);

    // Without GCP_REORDER the string and order are copied; with it Wine runs BIDI_Reorder
    // (WINE_GCPW_FORCE_LTR), which leaves left-to-right text as it is.
    if flags & GCP_REORDER != 0 && set.iter().any(|&c| is_rtl(c)) {
        crate::faked::faked!(
            "gdi32",
            "GetCharacterPlacement: GCP_REORDER of right-to-left text left in logical order"
        );
    }
    if r.out_string != 0 {
        // Wine: GetCharacterPlacementA converts lpOutString back with the font's code page.
        let bytes: Vec<u8> = if let Some(cp) = ansi {
            let units: Vec<u16> = set.iter().map(|&c| c as u16).collect();
            crate::kernel32::unicode_to_mb(cp, &units)
        } else {
            set.iter().flat_map(|&c| (c as u16).to_le_bytes()).collect()
        };
        guest::write_bytes(&mut ctx.memory, r.out_string, &bytes);
    }
    if r.order != 0 {
        let order: Vec<i32> = (0..n as i32).collect();
        write_ints(&mut ctx.memory, r.order, &order);
    }

    // Kerning between each character and the next (none after the last).
    let mut kern = vec![0i32; n];
    if flags & GCP_USEKERNING != 0 {
        let pairs = kerning_pairs(hdc).unwrap_or_default();
        for (i, k) in kern.iter_mut().enumerate() {
            let (Some(&a), Some(&b)) = (set.get(i), set.get(i.saturating_add(1))) else {
                continue;
            };
            *k = pairs
                .iter()
                .find(|p| p.0 as u32 == a && p.1 as u32 == b)
                .map_or(0, |p| p.2);
        }
    }
    let kern_total = kern.iter().fold(0i32, |t, &k| t.saturating_add(k));
    if r.dx != 0 {
        let dx: Vec<i32> = advances
            .iter()
            .zip(&kern)
            .map(|(&a, &k)| a.saturating_add(k))
            .collect();
        write_ints(&mut ctx.memory, r.dx, &dx);
    }
    if r.caret_pos != 0 && flags & GCP_REORDER == 0 {
        let mut pos = 0i32;
        let mut carets = vec![0i32];
        for i in 0..n.saturating_sub(1) {
            pos = pos
                .saturating_add(kern.get(i).copied().unwrap_or(0))
                .saturating_add(one(i));
            carets.push(pos);
        }
        write_ints(&mut ctx.memory, r.caret_pos, &carets);
    }
    if r.glyphs != 0 {
        glyph_indices(ctx, hdc, set, r.glyphs, 0);
    }
    make_long(width.saturating_add(kern_total))
}

// Wine: dlls/gdi32/text.c GetCharacterPlacementW
#[win32_derive::dllexport(nolock)]
pub fn GetCharacterPlacementW(
    ctx: &mut Context,
    hdc: HDC,
    lpString: u32,
    nCount: i32,
    nMaxExtent: i32,
    lpResults: u32,
    dwFlags: u32,
) -> u32 {
    let _ = nMaxExtent; // Wine ignores it too (nMaxFit isn't set)
    let len = (nCount.max(0) as usize).saturating_mul(2);
    if unreadable_string(&ctx.memory, "GetCharacterPlacementW", lpString, len) {
        return 0;
    }
    let text = read_w(&ctx.memory, lpString, nCount.max(0) as usize);
    character_placement(ctx, hdc, &text, lpResults, dwFlags, None)
}

// Wine: dlls/gdi32/text.c GetCharacterPlacementA (the string through the ANSI code page,
// lpOutString back to it)
#[win32_derive::dllexport(nolock)]
pub fn GetCharacterPlacementA(
    ctx: &mut Context,
    hdc: HDC,
    lpString: u32,
    nCount: i32,
    nMaxExtent: i32,
    lpResults: u32,
    dwFlags: u32,
) -> u32 {
    let _ = nMaxExtent;
    let len = nCount.max(0) as usize;
    if unreadable_string(&ctx.memory, "GetCharacterPlacementA", lpString, len) {
        return 0;
    }
    let (text, cp) = text_a(&ctx.memory, hdc, lpString, nCount.max(0) as usize);
    character_placement(ctx, hdc, &text, lpResults, dwFlags, Some(cp))
}

// --- font resources --------------------------------------------------------------------------

/// A NUL-terminated string's characters (A through code page 1252), at most MAX_PATH-ish.
fn read_str(mem: &Memory, addr: u32, wide: bool) -> Option<String> {
    if addr == 0 {
        return None;
    }
    Some(
        read_upto(mem, addr, 1024, wide)
            .into_iter()
            .map(|c| char::from_u32(c).unwrap_or('\u{fffd}'))
            .collect(),
    )
}

/// The files a font resource name may be: the name as a path, then for a bare file name
/// C:\windows\Fonts\<name> (and the shared fonts directory) and C:\windows\system32\<name>.
/// Wine: dlls/gdi32/text.c add_font_resource, dlls/win32u/font.c add_system_font_resource.
fn font_resource_paths(name: &str) -> Vec<std::path::PathBuf> {
    let mut paths = vec![crate::kernel32::resolve_path(name)];
    if !name.contains('\\') {
        paths.push(crate::kernel32::resolve_path(&format!(
            "C:\\windows\\Fonts\\{name}"
        )));
        if let Some(dir) = envvar::var_os(font::FONTS_ENV) {
            paths.push(std::path::Path::new(&dir).join(name));
        }
        paths.push(crate::kernel32::resolve_path(&format!(
            "C:\\windows\\system32\\{name}"
        )));
    }
    paths
}

const FR_PRIVATE: u32 = 0x10;
const FR_NOT_ENUM: u32 = 0x20;

/// The file a font resource name reads (and its path, the faces' key): the first of
/// font_resource_paths there is.
fn font_resource_file(name: &str) -> Option<(String, Vec<u8>)> {
    font_resource_paths(name).into_iter().find_map(|p| {
        host::fs::read(&p)
            .ok()
            .map(|d| (p.to_string_lossy().into_owned(), d))
    })
}

/// Wine: dlls/win32u/font.c add_font_resource: the number of faces added from the first file
/// of that name that is a font, 0 when none is.
fn add_font_file_named(name: &str, flags: u32) -> i32 {
    for path in font_resource_paths(name) {
        let Ok(data) = host::fs::read(&path) else {
            continue;
        };
        let n = font::add_font_file(&path.to_string_lossy(), data, flags & FR_PRIVATE != 0);
        if n != 0 {
            return n as i32;
        }
    }
    0
}

/// Wine: dlls/gdi32/text.c AddFontResourceExW: the name as a font file; else as a .fot
/// (get_scalable_filename), its TrueType file added, FR_PRIVATE | FR_NOT_ENUM when the .fot
/// is hidden. FR_PRIVATE must match at removal; FR_NOT_ENUM changes nothing (Wine enumerates
/// such faces too).
fn add_font_resource(name: Option<String>, flags: u32) -> i32 {
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return 0;
    };
    // A .fot names its TrueType file: that is added. Checked first, so the .fot itself isn't
    // tried as a font, which logged a false "not added" refusal (issue 1013).
    let Some((target, hidden)) =
        font_resource_file(&name).and_then(|(_, d)| super::fon::fot_target(&d))
    else {
        return add_font_file_named(&name, flags);
    };
    let flags = if hidden {
        flags | FR_PRIVATE | FR_NOT_ENUM
    } else {
        flags
    };
    add_font_file_named(&target, flags)
}

/// Wine: dlls/gdi32/text.c RemoveFontResourceExW (the same names as AddFontResourceExW, a .fot
/// to its TrueType file; FR_PRIVATE as the faces were added).
fn remove_font_resource(name: Option<String>, flags: u32) -> bool {
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return false;
    };
    let private = flags & FR_PRIVATE != 0;
    if font_resource_paths(&name)
        .iter()
        .any(|p| font::remove_font_file(&p.to_string_lossy(), private))
    {
        return true;
    }
    let Some((target, hidden)) =
        font_resource_file(&name).and_then(|(_, d)| super::fon::fot_target(&d))
    else {
        return false;
    };
    let private = private || hidden;
    font_resource_paths(&target)
        .iter()
        .any(|p| font::remove_font_file(&p.to_string_lossy(), private))
}

static MEM_FONTS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

// Wine: dlls/win32u/font.c NtGdiAddFontMemResourceEx: the bytes copied and their faces added;
// a NULL pointer, a size of 0 or a NULL count is ERROR_INVALID_PARAMETER; no font, NULL. The
// handle is only something unique (Wine's is the copy's address scrambled).
#[win32_derive::dllexport(nolock)]
pub fn AddFontMemResourceEx(
    ctx: &mut Context,
    pFileView: u32,
    cjSize: u32,
    pvResrved: u32,
    pNumFonts: u32,
) -> u32 {
    let _ = pvResrved;
    if pFileView == 0 || cjSize == 0 || pNumFonts == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(data) = guest::bytes(&ctx.memory, pFileView, cjSize as usize).map(<[u8]>::to_vec)
    else {
        return 0;
    };
    let id = MEM_FONTS
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .saturating_add(1);
    let n = font::add_font_file(&format!("<memory {id}>"), data, true);
    if n == 0 {
        return 0;
    }
    ctx.memory.write::<u32>(pNumFonts, n);
    0x8765_0000 | (id & 0xffff)
}

// Wine: dlls/win32u/font.c NtGdiRemoveFontMemResourceEx is a stub returning TRUE; its faces
// stay, as Wine's do.
#[win32_derive::dllexport(nolock)]
pub fn RemoveFontMemResourceEx(_ctx: &mut Context, h: u32) -> bool {
    let _ = h;
    crate::faked::faked!(
        "gdi32",
        "RemoveFontMemResourceEx: the faces stay (Wine's is a stub too)"
    );
    true
}

const ERROR_FILE_EXISTS: u32 = 80;

/// Wine: dlls/gdi32/text.c CreateScalableFontResourceW: the TrueType file (font_path\font_file,
/// or font_file) made a FONTDIR (NtGdiMakeFontDir, hidden in dfType), written with its name
/// as a new .fot (create_fot: CREATE_NEW, so an existing file is ERROR_FILE_EXISTS). No
/// font_file, too long a path, or a file that isn't a TrueType font: ERROR_INVALID_PARAMETER.
fn create_scalable_font_resource(
    hidden: u32,
    resource: Option<String>,
    font_file: Option<String>,
    font_path: Option<String>,
) -> bool {
    let fail = || {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        false
    };
    let Some(font_file) = font_file else {
        return fail();
    };
    let path = match font_path.filter(|p| !p.is_empty()) {
        Some(dir) => {
            if dir
                .chars()
                .count()
                .saturating_add(font_file.chars().count())
                .saturating_add(2)
                > 260
            {
                return fail();
            }
            format!("{dir}\\{font_file}")
        }
        None => font_file.clone(),
    };
    let Some(dir) = host::fs::read(crate::kernel32::resolve_path(&path))
        .ok()
        .and_then(|d| font::font_dir(&d, hidden != 0))
    else {
        return fail();
    };
    let name: Vec<u8> = font_file
        .chars()
        .map(|c| font::ansi_byte(c as u32).unwrap_or(b'?' as u32) as u8)
        .collect();
    let fot = super::fon::build_fot(&name, &dir);
    let Some(resource) = resource else {
        return fail();
    };
    let target = crate::kernel32::resolve_path(&resource);
    let written = host::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &fot));
    match written {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            crate::kernel32::set_last_error(ERROR_FILE_EXISTS);
            false
        }
        Err(e) => {
            log::warn!(
                "gdi32: CreateScalableFontResource {}: {e}",
                target.display()
            );
            crate::kernel32::set_last_error(5); // ERROR_ACCESS_DENIED
            false
        }
    }
}

// Wine: dlls/gdi32/text.c CreateScalableFontResourceW
#[win32_derive::dllexport(nolock)]
pub fn CreateScalableFontResourceW(
    ctx: &mut Context,
    fdwHidden: u32,
    lpszFont: u32,
    lpszFile: u32,
    lpszPath: u32,
) -> bool {
    let m = &ctx.memory;
    let (res, file, path) = (
        read_str(m, lpszFont, true),
        read_str(m, lpszFile, true),
        read_str(m, lpszPath, true),
    );
    create_scalable_font_resource(fdwHidden, res, file, path)
}

// Wine: dlls/gdi32/text.c CreateScalableFontResourceA (the strings through the ANSI code page)
#[win32_derive::dllexport(nolock)]
pub fn CreateScalableFontResourceA(
    ctx: &mut Context,
    fdwHidden: u32,
    lpszFont: u32,
    lpszFile: u32,
    lpszPath: u32,
) -> bool {
    let m = &ctx.memory;
    let (res, file, path) = (
        read_str(m, lpszFont, false),
        read_str(m, lpszFile, false),
        read_str(m, lpszPath, false),
    );
    create_scalable_font_resource(fdwHidden, res, file, path)
}

// Wine: dlls/gdi32/text.c AddFontResourceExW
#[win32_derive::dllexport(nolock)]
pub fn AddFontResourceExW(ctx: &mut Context, name: u32, fl: u32, res: u32) -> i32 {
    let _ = res;
    add_font_resource(read_str(&ctx.memory, name, true), fl)
}

// Wine: dlls/gdi32/text.c AddFontResourceExA
#[win32_derive::dllexport(nolock)]
pub fn AddFontResourceExA(ctx: &mut Context, name: u32, fl: u32, res: u32) -> i32 {
    let _ = res;
    add_font_resource(read_str(&ctx.memory, name, false), fl)
}

// Wine: dlls/gdi32/text.c AddFontResourceW
#[win32_derive::dllexport(nolock)]
pub fn AddFontResourceW(ctx: &mut Context, name: u32) -> i32 {
    add_font_resource(read_str(&ctx.memory, name, true), 0)
}

// Wine: dlls/gdi32/text.c AddFontResourceA
#[win32_derive::dllexport(nolock)]
pub fn AddFontResourceA(ctx: &mut Context, name: u32) -> i32 {
    add_font_resource(read_str(&ctx.memory, name, false), 0)
}

// Wine: dlls/gdi32/text.c RemoveFontResourceExW
#[win32_derive::dllexport(nolock)]
pub fn RemoveFontResourceExW(ctx: &mut Context, name: u32, fl: u32, pdv: u32) -> bool {
    let _ = pdv;
    remove_font_resource(read_str(&ctx.memory, name, true), fl)
}

// Wine: dlls/gdi32/text.c RemoveFontResourceExA
#[win32_derive::dllexport(nolock)]
pub fn RemoveFontResourceExA(ctx: &mut Context, name: u32, fl: u32, pdv: u32) -> bool {
    let _ = pdv;
    remove_font_resource(read_str(&ctx.memory, name, false), fl)
}

// Wine: dlls/gdi32/text.c RemoveFontResourceW
#[win32_derive::dllexport(nolock)]
pub fn RemoveFontResourceW(ctx: &mut Context, name: u32) -> bool {
    remove_font_resource(read_str(&ctx.memory, name, true), 0)
}

// Wine: dlls/gdi32/text.c RemoveFontResourceA
#[win32_derive::dllexport(nolock)]
pub fn RemoveFontResourceA(ctx: &mut Context, name: u32) -> bool {
    remove_font_resource(read_str(&ctx.memory, name, false), 0)
}

// --- charsets ----------------------------------------------------------------------------------

/// Wine: dlls/gdi32/text.c charset_info: charset, ANSI code page, fsCsb[0].
const CHARSET_INFO: [(u32, u32, u32); 17] = [
    (0, 1252, 0x1),          // ANSI_CHARSET, FS_LATIN1
    (238, 1250, 0x2),        // EASTEUROPE_CHARSET, FS_LATIN2
    (204, 1251, 0x4),        // RUSSIAN_CHARSET, FS_CYRILLIC
    (161, 1253, 0x8),        // GREEK_CHARSET, FS_GREEK
    (162, 1254, 0x10),       // TURKISH_CHARSET, FS_TURKISH
    (177, 1255, 0x20),       // HEBREW_CHARSET, FS_HEBREW
    (178, 1256, 0x40),       // ARABIC_CHARSET, FS_ARABIC
    (186, 1257, 0x80),       // BALTIC_CHARSET, FS_BALTIC
    (163, 1258, 0x100),      // VIETNAMESE_CHARSET, FS_VIETNAMESE
    (222, 874, 0x10000),     // THAI_CHARSET, FS_THAI
    (128, 932, 0x20000),     // SHIFTJIS_CHARSET, FS_JISJAPAN
    (134, 936, 0x40000),     // GB2312_CHARSET, FS_CHINESESIMP
    (129, 949, 0x80000),     // HANGEUL_CHARSET, FS_WANSUNG
    (136, 950, 0x100000),    // CHINESEBIG5_CHARSET, FS_CHINESETRAD
    (130, 1361, 0x200000),   // JOHAB_CHARSET, FS_JOHAB
    (254, 65001, 0x4000000), // CP_UTF8
    (2, 42, 0x8000_0000),    // SYMBOL_CHARSET, CP_SYMBOL, FS_SYMBOL
];

// Wine: dlls/gdi32/text.c TranslateCharsetInfo (TCI_SRCCHARSET 1 and TCI_SRCCODEPAGE 2 take
// the value itself in lpSrc; TCI_SRCFONTSIG 3 a pointer to fsCsb)
#[win32_derive::dllexport(nolock)]
pub fn TranslateCharsetInfo(ctx: &mut Context, lpSrc: u32, lpCs: u32, dwFlags: u32) -> bool {
    let found = match dwFlags {
        3 => {
            let Some(csb) = read_ints(&ctx.memory, lpSrc, 1).first().map(|&v| v as u32) else {
                return false;
            };
            CHARSET_INFO.iter().find(|c| c.2 & csb != 0)
        }
        2 => CHARSET_INFO.iter().find(|c| c.1 == lpSrc),
        1 => CHARSET_INFO.iter().find(|c| c.0 == lpSrc),
        _ => None,
    };
    let Some(&(charset, acp, csb)) = found else {
        return false;
    };
    // CHARSETINFO: ciCharset, ciACP, FONTSIGNATURE (fsUsb[4], fsCsb[2]).
    let v = [charset, acp, 0, 0, 0, 0, csb, 0];
    let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    guest::write_bytes(&mut ctx.memory, lpCs, &bytes)
}

// Wine: dlls/win32u/font.c NtGdiGetTextCharsetInfo, font_GetTextCharsetInfo (a bad DC:
// DEFAULT_CHARSET; the font's FONTSIGNATURE when asked)
#[win32_derive::dllexport(nolock)]
pub fn GetTextCharsetInfo(ctx: &mut Context, hdc: HDC, lpSig: u32, dwFlags: u32) -> u32 {
    let _ = dwFlags;
    let Some(info) = with_face(hdc, |r, f| (charset_of(r), r.font_signature(f))) else {
        return 1; // DEFAULT_CHARSET
    };
    if lpSig != 0 {
        let bytes: Vec<u8> = info.1.iter().flat_map(|x| x.to_le_bytes()).collect();
        guest::write_bytes(&mut ctx.memory, lpSig, &bytes);
    }
    info.0
}

// Wine: dlls/gdi32/text.c GetTextCharset (GetTextCharsetInfo without a signature)
#[win32_derive::dllexport(nolock)]
pub fn GetTextCharset(ctx: &mut Context, hdc: HDC) -> u32 {
    GetTextCharsetInfo(ctx, hdc, 0, 0)
}

/// GetFontLanguageInfo: the GCP_* features GetCharacterPlacement would use for the DC's font,
/// read off its FONTSIGNATURE's code-page bits (fsCsb[0]): GCP_DBCS for a CJK code page,
/// GCP_GLYPHSHAPE for Arabic, GCP_REORDER for Hebrew or Arabic when the DC reads right to left
/// (TA_RTLREADING), and GCP_USEKERNING when the font has kerning pairs. A bad DC is GCP_ERROR.
// Wine: dlls/gdi32/text.c GetFontLanguageInfo (its DIACRITIC, GLYPHS, KASHIDA and LIGATE masks
// are 0: never set). Microsoft's d3dx9_27 imports it.
#[win32_derive::dllexport(nolock)]
pub fn GetFontLanguageInfo(ctx: &mut Context, hdc: HDC) -> u32 {
    const GCP_DBCS: u32 = 0x0001;
    const GCP_GLYPHSHAPE: u32 = 0x0010;
    const TA_RTLREADING: u32 = 0x0100;
    const FS_HEBREW: u32 = 0x20;
    const FS_ARABIC: u32 = 0x40;
    // FS_JISJAPAN, FS_CHINESESIMP, FS_WANSUNG, FS_CHINESETRAD, FS_JOHAB
    const DBCS_MASK: u32 = 0x0002_0000 | 0x0004_0000 | 0x0008_0000 | 0x0010_0000 | 0x0020_0000;
    const GCP_ERROR: u32 = 0x8000;
    // FONTSIGNATURE: fsUsb[4], then fsCsb[2].
    let Some(sig) = with_face(hdc, |r, f| r.font_signature(f)) else {
        // Microsoft documents GCP_ERROR when the call fails; Wine reads an uninitialized
        // FONTSIGNATURE for a bad DC.
        return GCP_ERROR;
    };
    let csb0 = sig.get(4).copied().unwrap_or(0);
    let mut result = 0;
    if csb0 & DBCS_MASK != 0 {
        result |= GCP_DBCS;
    }
    if csb0 & FS_ARABIC != 0 {
        result |= GCP_GLYPHSHAPE;
    }
    if GetKerningPairsW(ctx, hdc, 0, 0) != 0 {
        result |= GCP_USEKERNING;
    }
    if GetTextAlign(ctx, hdc) & TA_RTLREADING != 0 && csb0 & (FS_HEBREW | FS_ARABIC) != 0 {
        result |= GCP_REORDER;
    }
    result
}

// Wine: dlls/win32u/font.c NtGdiGetFontUnicodeRanges, font_GetFontUnicodeRanges: the
// GLYPHSET's size (cbThis, flAccel, cGlyphsSupported, cRanges, then WCRANGEs); 0 for a bad DC
#[win32_derive::dllexport(nolock)]
pub fn GetFontUnicodeRanges(ctx: &mut Context, hdc: HDC, lpgs: u32) -> u32 {
    let Some(ranges) = with_face(hdc, |r, f| {
        f.map(|f| r.unicode_ranges(f)).unwrap_or_default()
    }) else {
        return 0;
    };
    let size = (ranges.len() as u32).saturating_mul(4).saturating_add(16);
    if lpgs != 0 {
        let supported = ranges
            .iter()
            .fold(0u32, |n, r| n.saturating_add(r.1 as u32));
        let mut bytes: Vec<u8> = [size, 0, supported, ranges.len() as u32]
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        for (low, n) in &ranges {
            bytes.extend_from_slice(&low.to_le_bytes());
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        guest::write_bytes(&mut ctx.memory, lpgs, &bytes);
    }
    size
}

// --- drawing ---------------------------------------------------------------------------------

/// The palette entry nearest a color. Wine: dlls/win32u/dibdrv/primitives.c
/// rgb_to_pixel_colortable.
fn nearest_index(palette: &[gdi32::COLORREF], [r, g, b]: [u8; 3]) -> u32 {
    let dist = |c: &gdi32::COLORREF| {
        let [pr, pg, pb] = c.to_rgb();
        let d = |a: u8, b: u8| (a.abs_diff(b) as u32).pow(2);
        d(r, pr).saturating_add(d(g, pg)).saturating_add(d(b, pb))
    };
    palette
        .iter()
        .enumerate()
        .min_by_key(|(_, c)| dist(c))
        .map_or(0, |(i, _)| i as u32)
}

// provenance: wine-port dlls/win32u/dibdrv/primitives.c put_field (lines 2081-2090), the twin of bitmap_format.rs field (LGPL-2.1-or-later)
/// One 8-bit channel into a 16-bit mask's field. Wine: dibdrv/primitives.c put_field.
fn put_field(v: u8, mask: u32) -> u32 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let len = mask.wrapping_shr(shift).trailing_ones().min(8);
    ((v as u32).wrapping_shr(8u32.saturating_sub(len))).wrapping_shl(shift) & mask
}

/// Pixel writes into a bitmap of any format, `y` counted from the top.
struct Canvas<'a, 'm> {
    bmp: &'a Bitmap,
    mem: &'a mut Memory<'m>,
    clip: (i32, i32, i32, i32),
    /// The DC's clip region (draw_clip.rs), on top of `clip`.
    region: super::draw_clip::DrawClip,
}

impl<'a, 'm> Canvas<'a, 'm> {
    fn new(bmp: &'a Bitmap, mem: &'a mut Memory<'m>) -> Self {
        // A screen DC's bitmap (GetDC(NULL), CreateDC("DISPLAY")) and a new memory DC's 1x1
        // default have no pixels: an empty clip, so nothing writes through guest address 0.
        let clip = if bmp.pixels == 0 {
            crate::faked::faked!(
                "gdi32",
                "text or fill drawn into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
            );
            (0, 0, 0, 0)
        } else {
            (0, 0, bmp.width as i32, bmp.height as i32)
        };
        let region = super::draw_clip::DrawClip::none();
        Canvas {
            bmp,
            mem,
            clip,
            region,
        }
    }

    /// The canvas of `hdc`'s bitmap, clipped to its clip region too. Wine: dibdrv_ExtTextOut
    /// fills and draws glyphs through get_clipped_rects of the DC's region.
    fn of_dc(hdc: HDC, bmp: &'a Bitmap, mem: &'a mut Memory<'m>) -> Self {
        Canvas {
            region: super::draw_clip::DrawClip::of(hdc),
            ..Canvas::new(bmp, mem)
        }
    }

    fn row(&self, y: i32) -> u32 {
        if self.bmp.is_bottom_up {
            self.bmp.height.saturating_sub(1).saturating_sub(y as u32)
        } else {
            y as u32
        }
    }

    /// The color at (x, y), as RGB.
    fn get(&self, x: i32, y: i32) -> [u8; 3] {
        let Some(px) = guest::bytes(self.mem, self.bmp.pixels, self.bmp.pixels_len()) else {
            return [0; 3];
        };
        let mut rgba = [0u8; 4];
        self.bmp.read_pixels(
            px,
            self.row(y),
            x as u32,
            (x as u32).saturating_add(1),
            &mut rgba,
        );
        [rgba[0], rgba[1], rgba[2]]
    }

    /// Blend `rgb` over (x, y) by coverage `cov` (255: replace).
    fn put(&mut self, x: i32, y: i32, rgb: [u8; 3], cov: u8) {
        let (l, t, r, b) = self.clip;
        if x < l || y < t || x >= r || y >= b || cov == 0 || !self.region.contains(x, y) {
            return;
        }
        let rgb = if cov == 255 {
            rgb
        } else {
            let old = self.get(x, y);
            let mix = |n: u8, o: u8| {
                // At most 255 * 255 + 255 * 255 + 127: no overflow, and / 255 fits a u8.
                let (n, o, c) = (n as u32, o as u32, cov as u32);
                let sum = n
                    .saturating_mul(c)
                    .saturating_add(o.saturating_mul(255u32.saturating_sub(c)));
                (sum.saturating_add(127).checked_div(255).unwrap_or(0)).min(255) as u8
            };
            [
                mix(rgb[0], old[0]),
                mix(rgb[1], old[1]),
                mix(rgb[2], old[2]),
            ]
        };
        let [red, green, blue] = rgb;
        let row_at = (self.row(y) as usize).saturating_mul(self.bmp.stride() as usize);
        let base = self.bmp.pixels as usize;
        let x = x as usize;
        let (at, bytes): (usize, Vec<u8>) = match self.bmp.bit_count {
            32 => (
                x.saturating_mul(4),
                if self.bmp.bgrx {
                    vec![blue, green, red, 0]
                } else {
                    vec![red, green, blue, 0xff]
                },
            ),
            24 => (x.saturating_mul(3), vec![blue, green, red]),
            16 => {
                let [mr, mg, mb] = self.bmp.masks;
                let v = put_field(red, mr) | put_field(green, mg) | put_field(blue, mb);
                (x.saturating_mul(2), (v as u16).to_le_bytes().to_vec())
            }
            8 => (x, vec![nearest_index(&self.bmp.palette, rgb) as u8]),
            4 | 1 => {
                let bits = self.bmp.bit_count as usize;
                let at = x.saturating_mul(bits) >> 3;
                let addr = base.saturating_add(row_at).saturating_add(at) as u32;
                let Some(old) = guest::bytes(self.mem, addr, 1).and_then(|b| b.first().copied())
                else {
                    return;
                };
                let i = nearest_index(&self.bmp.palette, rgb) as u8;
                let new = if bits == 4 {
                    if x & 1 == 0 {
                        (old & 0x0f) | (i << 4)
                    } else {
                        (old & 0xf0) | (i & 0x0f)
                    }
                } else {
                    let bit = 7u32.saturating_sub((x & 7) as u32);
                    (old & !(1u8 << bit)) | ((i & 1) << bit)
                };
                (at, vec![new])
            }
            _ => return,
        };
        let addr = base.saturating_add(row_at).saturating_add(at) as u32;
        guest::write_bytes(self.mem, addr, &bytes);
    }

    fn fill(&mut self, rect: (i32, i32, i32, i32), rgb: [u8; 3]) {
        // Only the part inside the clip: a guest's huge rect is a few loop steps, not billions.
        let (l, t, r, b) = intersect(rect, self.clip);
        for y in t..b {
            for x in l..r {
                self.put(x, y, rgb, 255);
            }
        }
    }
}

/// A RECT: left, top, right, bottom.
pub(crate) type Rect = (i32, i32, i32, i32);

pub(crate) fn read_rect(mem: &Memory, addr: u32) -> Option<Rect> {
    if addr == 0 {
        return None;
    }
    let r = read_ints(mem, addr, 4);
    let get = |i: usize| r.get(i).copied().unwrap_or(0);
    Some((get(0), get(1), get(2), get(3)))
}

/// The DC's font's TEXTMETRIC (None: no such DC), for user32's text functions.
pub(crate) fn dc_text_metrics(hdc: HDC) -> Option<TextMetric> {
    realize(&mut gdi32::lock(), hdc).map(|f| f.tm().clone())
}

/// The characters' advances in the DC's font (None: no such DC).
pub(crate) fn dc_advances(hdc: HDC, text: &[u32]) -> Option<Vec<i32>> {
    realize(&mut gdi32::lock(), hdc).map(|f| f.advances(text))
}

/// The DC's background mode (0: no such DC).
pub(crate) fn dc_bk_mode(hdc: HDC) -> i32 {
    gdi32::lock().dcs.get(hdc).map_or(0, |dc| dc.bk_mode)
}

/// An "A" string through the DC font's code page (user32 DrawTextExA; Wine: GdiGetCodePage).
pub(crate) fn read_text_a(mem: &Memory, hdc: HDC, addr: u32, count: usize) -> Vec<u32> {
    text_a(mem, hdc, addr, count).0
}

/// An "A" string through CP_ACP (user32 TabbedTextOutA, GetTabbedTextExtentA: Wine's
/// MultiByteToWideChar(CP_ACP)).
pub(crate) fn read_text_acp(mem: &Memory, addr: u32, count: usize) -> Vec<u32> {
    read_a(mem, addr, count)
}

pub(crate) fn read_text_w(mem: &Memory, addr: u32, count: usize) -> Vec<u32> {
    read_w(mem, addr, count)
}

/// A line in the text color from x0 to x1 (inclusive) at y: DrawText's prefix underscore
/// (Wine: user32/text.c TEXT_DrawUnderscore, a 1-pixel solid pen in the text color).
pub(crate) fn draw_text_hline(ctx: &mut Context, hdc: HDC, x0: i32, x1: i32, y: i32) {
    let mut state = gdi32::lock();
    let Some(dc) = state.dcs.get(hdc) else {
        return;
    };
    let (rgb, bmp, hwnd) = (colorref_rgb(dc.text_color), dc.bitmap().clone(), dc.hwnd);
    let pin = state.pin_pixels(&[bmp.pixels]);
    drop(state);
    Canvas::of_dc(hdc, &bmp, &mut ctx.memory)
        .fill((x0, y, x1.saturating_add(1), y.saturating_add(1)), rgb);
    pin.release(ctx);
    if hwnd != 0 {
        WINDOW_DRAWN.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn colorref_rgb(c: u32) -> [u8; 3] {
    let [r, g, b, _] = c.to_le_bytes();
    [r, g, b]
}

fn intersect(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3))
}

/// Set by drawing into a window DC; user32 shows the window's pixels when it is (and at
/// ReleaseDC/EndPaint, as before).
pub static WINDOW_DRAWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// provenance: wine-port dlls/win32u/font.c NtGdiExtTextOutW (lines 5873-5881, 5990-6062) + dlls/win32u/dibdrv/graphics.c dibdrv_ExtTextOut (897-941) (LGPL-2.1-or-later)
/// Wine: dlls/win32u/font.c NtGdiExtTextOutW (alignment, TA_UPDATECP, the opaque box), then
/// dlls/win32u/dibdrv/graphics.c dibdrv_ExtTextOut (the glyphs in the text color).
pub(crate) fn ext_text_out(
    ctx: &mut Context,
    hdc: HDC,
    mut x: i32,
    mut y: i32,
    mut flags: u32,
    rect: Option<Rect>,
    text: &[u32],
    dx: Option<Vec<i32>>,
) -> bool {
    let mut state = gdi32::lock();
    let Some(f) = realize(&mut state, hdc) else {
        return false;
    };
    let Some(dc) = state.dcs.get_mut(hdc) else {
        return false;
    };
    let align = dc.text_align;
    if align & TA_UPDATECP != 0 {
        (x, y) = (dc.pos.x, dc.pos.y);
    }
    let tm = f.tm().clone();
    // Wine: font.c NtGdiExtTextOutW: lpDx's spacing plus char_extra; without it the extents'
    // (justification and char_extra included).
    let mut advances: Vec<i32> = match dx {
        Some(dx) if flags & ETO_PDY != 0 => {
            crate::faked::faked!("gdi32", "ExtTextOut ETO_PDY: the vertical offsets ignored");
            dx.chunks(2)
                .map(|p| p.first().copied().unwrap_or(0))
                .collect()
        }
        Some(dx) => dx,
        None => {
            let mut a = f.advances(text);
            let break_char = tm.break_char as u32;
            justify(
                &mut a,
                |i| text.get(i).copied() == Some(break_char),
                dc.break_extra,
                dc.break_rem,
            );
            a
        }
    };
    for a in advances.iter_mut() {
        *a = a.saturating_add(dc.char_extra);
    }
    let width = advances.iter().fold(0i32, |w, &a| w.saturating_add(a));
    match align & TA_CENTER {
        TA_CENTER => x = x.saturating_sub(width.checked_div(2).unwrap_or(0)),
        TA_RIGHT => {
            x = x.saturating_sub(width);
            if align & TA_UPDATECP != 0 {
                dc.pos = crate::POINT { x, y };
            }
        }
        0 => {
            // TA_LEFT.
            if align & TA_UPDATECP != 0 {
                dc.pos = crate::POINT {
                    x: x.saturating_add(width),
                    y,
                };
            }
        }
        // (Wine: font.c NtGdiExtTextOutW's switch has no case for the other value, 4: the
        // point stays and the position doesn't move; issue 1014.)
        _ => {}
    }
    match align & TA_BASELINE {
        TA_BASELINE => {}
        TA_BOTTOM => y = y.saturating_sub(tm.descent),
        0 => y = y.saturating_add(tm.ascent), // TA_TOP
        _ => {}                               // (16: no case in Wine's switch either.)
    }
    let (text_rgb, bk_rgb, bk_mode, hwnd) = (
        colorref_rgb(dc.text_color),
        colorref_rgb(dc.bk_color),
        dc.bk_mode,
        dc.hwnd,
    );
    let bmp = dc.bitmap().clone();
    let pin = state.pin_pixels(&[bmp.pixels]);
    drop(state);

    let mut canvas = Canvas::of_dc(hdc, &bmp, &mut ctx.memory);
    // Wine: win32u/font.c NtGdiExtTextOutW orders the rect (order_rect) before using it.
    let rect = rect.map(|(l, t, r, b)| (l.min(r), t.min(b), l.max(r), t.max(b)));
    let rc = if let Some(rc) = rect.filter(|_| flags & (ETO_OPAQUE | ETO_CLIPPED) != 0) {
        if flags & ETO_OPAQUE != 0 {
            canvas.fill(rc, bk_rgb);
        }
        Some(rc)
    } else {
        flags &= !ETO_CLIPPED;
        None
    };
    let text_box = (
        x,
        y.saturating_sub(tm.ascent),
        x.saturating_add(width),
        y.saturating_add(tm.descent),
    );
    if bk_mode != TRANSPARENT && !(flags & ETO_CLIPPED != 0 && flags & ETO_OPAQUE != 0) {
        let inside = rc.is_some_and(|rc| {
            text_box.0 >= rc.0 && text_box.2 < rc.2 && text_box.1 >= rc.1 && text_box.3 < rc.3
        });
        if flags & ETO_OPAQUE == 0 || !inside {
            let b = match rc {
                Some(rc) if flags & ETO_CLIPPED != 0 => intersect(text_box, rc),
                _ => text_box,
            };
            canvas.fill(b, bk_rgb);
        }
    }
    if let (Some(rc), true) = (rc, flags & ETO_CLIPPED != 0) {
        canvas.clip = intersect(canvas.clip, rc);
    }
    match &f {
        DcFont::Real(r, _) => {
            if r.lf.escapement != 0 {
                crate::faked::faked!("gdi32", "text escapement (rotated text): drawn level");
            }
            if r.lf.underline != 0 || r.lf.strike_out != 0 {
                crate::faked::faked!("gdi32", "underlined or struck-out text: no lines drawn");
            }
            let window = (
                canvas.clip.0.saturating_sub(x),
                canvas.clip.2.saturating_sub(x),
            );
            let (x0, w, h, cov) = r.rasterize_dx(text, Some(&advances), Some(window));
            let x = x.saturating_add(x0);
            let top = y.saturating_sub(tm.ascent);
            let w = w.max(1) as usize;
            for (at, &v) in cov.iter().enumerate().take(w.saturating_mul(h as usize)) {
                let (j, i) = (
                    at.checked_div(w).unwrap_or(0),
                    at.checked_rem(w).unwrap_or(0),
                );
                canvas.put(
                    x.saturating_add(i as i32),
                    top.saturating_add(j as i32),
                    text_rgb,
                    v,
                );
            }
        }
    }
    pin.release(ctx);
    if hwnd != 0 {
        WINDOW_DRAWN.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    true
}

// Wine: dlls/gdi32/text.c ExtTextOutW (count > INT_MAX: FALSE)
#[win32_derive::dllexport(nolock)]
pub fn ExtTextOutW(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    options: u32,
    lprect: u32,
    lpString: u32,
    c: u32,
    lpDx: u32,
) -> bool {
    if c > i32::MAX as u32 || (options & ETO_PDY != 0 && lpDx == 0) {
        return false;
    }
    if options & ETO_GLYPH_INDEX != 0 {
        crate::faked::faked!(
            "gdi32",
            "ExtTextOut ETO_GLYPH_INDEX: the indices drawn as characters"
        );
    }
    if unreadable_string(
        &ctx.memory,
        "ExtTextOutW",
        lpString,
        (c as usize).saturating_mul(2),
    ) {
        return false;
    }
    let text = read_w(&ctx.memory, lpString, c as usize);
    let n = if options & ETO_PDY != 0 { 2 } else { 1 };
    let dx = (lpDx != 0).then(|| read_ints(&ctx.memory, lpDx, (c as usize).saturating_mul(n)));
    let rect = read_rect(&ctx.memory, lprect);
    ext_text_out(ctx, hdc, x, y, options, rect, &text, dx)
}

// Wine: dlls/gdi32/text.c ExtTextOutA (the bytes through the ANSI code page; single-byte, so
// lpDx maps one to one)
#[win32_derive::dllexport(nolock)]
pub fn ExtTextOutA(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    options: u32,
    lprect: u32,
    lpString: u32,
    c: u32,
    lpDx: u32,
) -> bool {
    if c > i32::MAX as u32 || (options & ETO_PDY != 0 && lpDx == 0) {
        return false;
    }
    if options & ETO_GLYPH_INDEX != 0 {
        return ExtTextOutW(ctx, hdc, x, y, options, lprect, lpString, c, lpDx);
    }
    if unreadable_string(&ctx.memory, "ExtTextOutA", lpString, c as usize) {
        return false;
    }
    let (text, cp) = text_a(&ctx.memory, hdc, lpString, c as usize);
    let n = if options & ETO_PDY != 0 { 2 } else { 1 };
    let dx = (lpDx != 0).then(|| {
        let dx = read_ints(&ctx.memory, lpDx, (c as usize).saturating_mul(n));
        if text.len() == c as usize {
            return dx;
        }
        let bytes = guest::bytes(&ctx.memory, lpString, c as usize).unwrap_or_default();
        fold_dbcs_dx(cp, &bytes, &dx, n)
    });
    let rect = read_rect(&ctx.memory, lprect);
    ext_text_out(ctx, hdc, x, y, options, rect, &text, dx)
}

/// ExtTextOutA's lpDx for the converted string: a double-byte character's offset is the sum of
/// its two bytes' (each pair with ETO_PDY, `n` = 2); a single byte's is its own.
// Wine: dlls/gdi32/text.c ExtTextOutA (the lpDxW loop)
pub(super) fn fold_dbcs_dx(cp: u32, bytes: &[u8], dx: &[i32], n: usize) -> Vec<i32> {
    let mut out = Vec::with_capacity(dx.len());
    let mut i = 0;
    while i < bytes.len() {
        let step = if bytes
            .get(i)
            .is_some_and(|&b| crate::kernel32::is_lead_byte(cp, b))
        {
            2
        } else {
            1
        };
        for k in 0..n {
            let sum = (0..step)
                .filter_map(|j| dx.get(i.saturating_add(j).saturating_mul(n).saturating_add(k)))
                .fold(0i32, |a, &v| a.wrapping_add(v));
            out.push(sum);
        }
        i = i.saturating_add(step);
    }
    out
}

// Wine: dlls/gdi32/text.c TextOutW
#[win32_derive::dllexport(nolock)]
pub fn TextOutW(ctx: &mut Context, hdc: HDC, x: i32, y: i32, lpString: u32, c: i32) -> bool {
    ExtTextOutW(ctx, hdc, x, y, 0, 0, lpString, c as u32, 0)
}

// Wine: dlls/gdi32/text.c TextOutA
#[win32_derive::dllexport(nolock)]
pub fn TextOutA(ctx: &mut Context, hdc: HDC, x: i32, y: i32, lpString: u32, c: i32) -> bool {
    ExtTextOutA(ctx, hdc, x, y, 0, 0, lpString, c as u32, 0)
}

// --- outline text metrics, current objects ---------------------------------------------------

/// OUTLINETEXTMETRICW's size before its strings, and OUTLINETEXTMETRICA's (TEXTMETRICA is 4
/// bytes smaller).
const OTM_W_SIZE: usize = 216;
const OTM_A_SIZE: usize = 212;

/// A face's English name (name table `id`: 1 family, 2 style, 3 unique, 4 full).
fn face_name(f: &ttf_parser::Face, id: u16) -> String {
    f.names()
        .into_iter()
        .filter(|n| n.name_id == id && n.is_unicode())
        .find_map(|n| n.to_string())
        .unwrap_or_default()
}

// provenance: wine-port dlls/win32u/freetype.c freetype_set_outline_text_metrics (OTM part, lines 3500-3541) (LGPL-2.1-or-later)
/// OUTLINETEXTMETRIC's fields after its TEXTMETRIC (from otmFiller to otmsUnderscorePosition,
/// 152 bytes), and its four names (family, style, face, full). None: no outline metrics (the
/// face's file can't be read). Wine: dlls/win32u/freetype.c freetype_set_outline_text_metrics.
fn outline_fields(r: &Realized) -> Option<(Vec<u8>, [String; 4])> {
    let data = r.data()?;
    let f = ttf_parser::Face::parse(&data, 0).ok()?;
    let table = |t: &[u8; 4]| {
        f.raw_face()
            .table(ttf_parser::Tag::from_bytes(t))
            .unwrap_or(&[])
    };
    let (os2, hhea, head, post) = (
        table(b"OS/2"),
        table(b"hhea"),
        table(b"head"),
        table(b"post"),
    );
    let be = |t: &[u8], o: usize| {
        t.get(o..o.saturating_add(2))
            .map_or(0, |b| i16::from_be_bytes([byte(b, 0), byte(b, 1)]))
    };
    let ube = |t: &[u8], o: usize| be(t, o) as u16;
    let sy = |v: i16| r.scale_units(v as i64) as i32;
    let os2_version = ube(os2, 0);
    let mut v = Vec::with_capacity(152);
    v.push(0); // otmFiller
    v.extend(os2.get(32..42).map_or([0u8; 10].to_vec(), |p| p.to_vec())); // otmPanoseNumber
    v.push(0); // (alignment)
    let mut fs_selection = ube(os2, 62) as u32;
    if r.fake_italic {
        fs_selection |= 1;
    }
    if r.fake_bold {
        fs_selection |= 1 << 5;
    }
    let ints: [i32; 31] = [
        fs_selection as i32,
        (ube(os2, 8) & 0x30e) as i32, // otmfsType: the embedding bits only
        be(hhea, 18) as i32,          // otmsCharSlopeRise
        be(hhea, 20) as i32,          // otmsCharSlopeRun
        0,                            // otmItalicAngle ("POST table")
        r.units_per_em as i32,        // otmEMSquare
        sy(be(os2, 68)),              // otmAscent: sTypoAscender
        sy(be(os2, 70)),              // otmDescent
        sy(be(os2, 72)),              // otmLineGap
        if os2_version >= 2 { sy(be(os2, 88)) } else { 0 }, // otmsCapEmHeight
        if os2_version >= 2 { sy(be(os2, 86)) } else { 0 }, // otmsXHeight
        sy(be(head, 36)),             // otmrcFontBox: left, top, right, bottom
        sy(be(head, 42)),
        sy(be(head, 40)),
        sy(be(head, 38)),
        r.tm.ascent,                   // otmMacAscent
        r.tm.descent.saturating_neg(), // otmMacDescent
        sy(be(hhea, 8)),               // otmMacLineGap
        0,                             // otmusMinimumPPEM
        sy(be(os2, 10)),               // otmptSubscriptSize
        sy(be(os2, 12)),
        sy(be(os2, 14)), // otmptSubscriptOffset
        sy(be(os2, 16)),
        sy(be(os2, 18)), // otmptSuperscriptSize
        sy(be(os2, 20)),
        sy(be(os2, 22)), // otmptSuperscriptOffset
        sy(be(os2, 24)),
        sy(be(os2, 26)),                                    // otmsStrikeoutSize
        sy(be(os2, 28)),                                    // otmsStrikeoutPosition
        if post.is_empty() { 0 } else { sy(be(post, 10)) }, // otmsUnderscoreSize
        if post.is_empty() { 0 } else { sy(be(post, 8)) },  // otmsUnderscorePosition
    ];
    for i in ints.iter() {
        v.extend(i.to_le_bytes());
    }
    let names = [
        face_name(&f, 1),
        face_name(&f, 2),
        face_name(&f, 4),
        face_name(&f, 3),
    ];
    Some((v, names))
}

// provenance: wine-port dlls/gdi32/text.c GetOutlineTextMetricsA (lines 1564-1720); dlls/win32u/font.c font_GetOutlineTextMetrics ('if (!physdev->font->scalable) return 0') (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
fn outline_metrics(ctx: &mut Context, hdc: HDC, size: u32, out: u32, ansi: bool) -> u32 {
    let Some(f) = realize(&mut gdi32::lock(), hdc) else {
        return 0;
    };
    let DcFont::Real(r, _) = &f;
    // A bitmap font has no outline metrics (Wine: win32u/font.c font_GetOutlineTextMetrics,
    // "if (!physdev->font->scalable) return 0").
    if r.bitmap.is_some() {
        return 0;
    }
    let Some((rest, names)) = outline_fields(r) else {
        return 0;
    };
    let realized = with_realized_charset(r);
    let (tm, base) = if ansi {
        (textmetric_a(&realized), OTM_A_SIZE)
    } else {
        (textmetric_w(&realized), OTM_W_SIZE)
    };
    let encoded: Vec<Vec<u8>> = names
        .iter()
        .map(|n| {
            if ansi {
                n.encode_utf16()
                    .map(|c| crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
                    .chain([0])
                    .collect()
            } else {
                n.encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_le_bytes)
                    .collect()
            }
        })
        .collect();
    let needed = encoded.iter().fold(base, |n, e| n.saturating_add(e.len()));
    if out == 0 {
        return needed as u32;
    }
    // A buffer smaller than the whole gets its first `size` bytes, and `size` is returned:
    // - W (Wine: win32u/font.c NtGdiGetOutlineTextMetricsInternalW, the memcpy of cbData bytes):
    //   otmSize still says the whole size;
    // - A (Wine: gdi32/text.c GetOutlineTextMetricsA): otmSize says the bytes written, and a
    //   name offset that points past them is NULL ("doesn't fit").
    let written = needed.min(size as usize);
    let otm_size = if ansi { written } else { needed };
    let mut v = Vec::with_capacity(needed);
    v.extend((otm_size as u32).to_le_bytes());
    v.extend(&tm);
    v.extend(&rest);
    // otmpFamilyName, otmpFaceName, otmpStyleName, otmpFullName: offsets from the struct, the
    // strings in Wine's order (family, style, face, full).
    let mut at = base;
    let mut offsets = [0u32; 4];
    for (i, e) in encoded.iter().enumerate() {
        if let Some(o) = offsets.get_mut(i) {
            *o = at as u32;
        }
        at = at.saturating_add(e.len());
    }
    let [family, style, face, full] = offsets;
    let pointers = base.saturating_sub(16);
    v.resize(pointers, 0);
    for (i, o) in [family, face, style, full].into_iter().enumerate() {
        let field_end = pointers
            .saturating_add(i.saturating_mul(4))
            .saturating_add(4);
        let o = if ansi && written < needed && field_end <= otm_size && o as usize >= otm_size {
            0
        } else {
            o
        };
        v.extend(o.to_le_bytes());
    }
    for e in &encoded {
        v.extend(e);
    }
    v.truncate(written);
    guest::write_bytes(&mut ctx.memory, out, &v);
    written as u32
}

// Wine: dlls/win32u/font.c font_GetOutlineTextMetrics (the size needed; nothing written into a
// smaller buffer)
#[win32_derive::dllexport(nolock)]
pub fn GetOutlineTextMetricsW(ctx: &mut Context, hdc: HDC, cjCopy: u32, potm: u32) -> u32 {
    outline_metrics(ctx, hdc, cjCopy, potm, false)
}

// Wine: dlls/gdi32/text.c GetOutlineTextMetricsA (a smaller buffer gets its first bytes)
#[win32_derive::dllexport(nolock)]
pub fn GetOutlineTextMetricsA(ctx: &mut Context, hdc: HDC, cjCopy: u32, potm: u32) -> u32 {
    outline_metrics(ctx, hdc, cjCopy, potm, true)
}

const OBJ_PEN: u32 = 1;
const OBJ_BRUSH: u32 = 2;
const OBJ_DC: u32 = 3;
const OBJ_PAL: u32 = 5;
const OBJ_FONT: u32 = 6;
const OBJ_BITMAP: u32 = 7;
const OBJ_MEMDC: u32 = 10;
const OBJ_EXTPEN: u32 = 11;

// Wine: dlls/gdi32/objects.c GetCurrentObject (an unknown DC or type: NULL)
#[win32_derive::dllexport(nolock)]
pub fn GetCurrentObject(ctx: &mut Context, hdc: HDC, type_: u32) -> HGDIOBJ {
    // A WMF DC isn't a DC to win32u: NtGdiGetDCObject finds none behind its handle, so every
    // type is NULL (Wine: dlls/gdi32/objects.c GetCurrentObject; metafile.c 4531-4532).
    if matches!(
        super::metafile::meta_kind(hdc),
        Some(super::metafile::MetaKind::Wmf)
    ) {
        return HGDIOBJ::null();
    }
    // A new DC's brush (before the lock: GetStockObject takes it).
    let default_obj = match type_ {
        OBJ_BRUSH => gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::WHITE_BRUSH)),
        // A new DC's pen: the stock BLACK_PEN.
        OBJ_PEN | OBJ_EXTPEN => gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::BLACK_PEN)),
        _ => HGDIOBJ::null(),
    };
    // The selected palette, the stock DEFAULT_PALETTE for a DC that selected none (Wine:
    // dlls/win32u/dc.c set_initial_dc_state; dlls/gdi32/objects.c GetCurrentObject OBJ_PAL).
    // (Before the lock: default_palette takes it.)
    if type_ == OBJ_PAL {
        if gdi32::lock().dcs.get(hdc).is_none() {
            return HGDIOBJ::null();
        }
        return gdi32::dc_selected_palette(hdc).unwrap_or_else(gdi32::default_palette);
    }
    let state = &mut *gdi32::lock();
    let Some(dc) = state.dcs.get(hdc) else {
        return HGDIOBJ::null();
    };
    match type_ {
        OBJ_FONT => {
            let font = dc.font;
            if font.is_null() {
                stock_font(state, SYSTEM_FONT)
            } else {
                font
            }
        }
        OBJ_BITMAP => dc.bitmap.0,
        // Wine: dlls/win32u/gdiobj.c NtGdiGetDCObject: OBJ_EXTPEN is the pen too.
        OBJ_PEN | OBJ_EXTPEN if dc.pen.0.is_null() => default_obj,
        OBJ_PEN | OBJ_EXTPEN => dc.pen.0,
        OBJ_BRUSH if dc.brush.is_null() => default_obj,
        OBJ_BRUSH => dc.brush,
        // (OBJ_PAL: above.) Wine: NtGdiGetDCObject's unknown types are NULL.
        _ => HGDIOBJ::null(),
    }
}

// Wine: dlls/gdi32/objects.c GetObjectType (an unknown handle: 0, ERROR_INVALID_HANDLE)
#[win32_derive::dllexport(nolock)]
pub fn GetObjectType(_ctx: &mut Context, h: HGDIOBJ) -> u32 {
    let state = gdi32::lock();
    if let Some(dc) = state.dcs.get(h) {
        // A metafile DC: OBJ_METADC (4) or OBJ_ENHMETADC (12) (Wine: dlls/gdi32/objects.c GetObjectType).
        match dc.meta.as_deref() {
            Some(super::metafile::Recorder::Wmf { .. }) => return 4,
            Some(super::metafile::Recorder::Emf { .. }) => return 12,
            None => {}
        }
        // (A display DC, CreateDC("DISPLAY") or GetDC(NULL), is OBJ_DC too: dcobj.rs.
        // A CS_CLASSDC whose window was destroyed has dc.hwnd == 0 but is still a DCE: OBJ_DC.)
        if dc.hwnd != 0 || dc.display {
            return OBJ_DC;
        }
        drop(state);
        return if crate::user32::dce::is_dce(h) {
            OBJ_DC
        } else {
            OBJ_MEMDC
        };
    }
    match state.objects.get(h) {
        // Wine: dlls/win32u/pen.c NtGdiExtCreatePen makes NTGDI_OBJ_EXTPEN objects (pen.rs).
        Some(Object::Pen(_)) if gdi32::is_ext_pen(h) => OBJ_EXTPEN,
        Some(Object::Pen(_)) => OBJ_PEN,
        Some(Object::Brush(_)) => OBJ_BRUSH,
        Some(Object::Palette(_)) => OBJ_PAL,
        Some(Object::Font(_)) => OBJ_FONT,
        Some(Object::Bitmap(_)) => OBJ_BITMAP,
        Some(Object::Region(_)) => 8, // OBJ_REGION
        Some(Object::Metafile(m)) => {
            if m.enhanced {
                13 // OBJ_ENHMETAFILE
            } else {
                9 // OBJ_METAFILE
            }
        }
        None => {
            crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
            0
        }
    }
}

// --- enumeration -----------------------------------------------------------------------------

const RASTER_FONTTYPE: u32 = 1;
const TRUETYPE_FONTTYPE: u32 = 4;
const NTM_ITALIC: u32 = 0x1;
const NTM_BOLD: u32 = 0x20;
const NTM_REGULAR: u32 = 0x40;
const OUT_STROKE_PRECIS: u8 = 3;
const CLIP_STROKE_PRECIS: u8 = 2;
const DRAFT_QUALITY: u8 = 1;

/// One enumerated face: ENUMLOGFONTEXW's fields and NEWTEXTMETRICEXW's.
struct EnumEntry {
    lf: LogFontW,
    full_name: String,
    style: String,
    script: &'static str,
    tm: TextMetric,
    ntm_flags: u32,
    size_em: u32,
    cell_height: u32,
    avg_width: u32,
    /// FONTSIGNATURE fsCsb[0].
    csb0: u32,
    /// The callback's FontType: TRUETYPE_FONTTYPE, or RASTER_FONTTYPE for a bitmap face.
    font_type: u32,
}

/// The families as Wine lists them: ours, and the replacement names over Liberation's
/// (win32u/font.c's family tree, by name without case). Each with its faces.
fn families() -> Vec<(String, Vec<&'static font::Face>)> {
    let faces = font::all_faces();
    let mut names: Vec<(String, &'static str)> = faces
        .iter()
        .map(|f| (f.family.to_string(), f.family))
        .collect();
    for (from, to) in [
        ("Arial", "Liberation Sans"),
        ("Times New Roman", "Liberation Serif"),
        ("Courier New", "Liberation Mono"),
    ] {
        names.push((from.to_string(), to));
    }
    names.sort_by_key(|(n, _)| n.to_ascii_lowercase());
    names.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0));
    names
        .into_iter()
        .map(|(name, real)| {
            let faces = faces
                .iter()
                .copied()
                .filter(|f| f.family.eq_ignore_ascii_case(real))
                .collect();
            (name, faces)
        })
        .collect()
}

// provenance: wine-informed dlls/win32u/mapping.c muldiv (borderline: the rounding and overflow rules restated)
/// Wine: dlls/win32u/mapping.c muldiv: a * b / c rounded half away from zero; -1 for a zero
/// divisor or a result past an int.
fn muldiv(a: i32, b: i32, c: i32) -> i32 {
    if c == 0 {
        return -1;
    }
    let (a, c) = if c < 0 {
        ((a as i64).saturating_neg(), (c as i64).saturating_neg())
    } else {
        (a as i64, c as i64)
    };
    let p = a.saturating_mul(b as i64);
    let half = c >> 1;
    let r = if (a < 0) == (b < 0) {
        p.saturating_add(half)
    } else {
        p.saturating_sub(half)
    }
    .checked_div(c)
    .unwrap_or(-1);
    if r > 2147483647 || r < -2147483647 {
        -1
    } else {
        r as i32
    }
}

// provenance: wine-port dlls/win32u/font.c [get_face_enum_data] (LGPL-2.1-or-later)
/// Wine: dlls/win32u/font.c get_face_enum_data (the metrics at the em square, the
/// NEWTEXTMETRIC ones scaled to a 32-pixel em) and enum_face_charsets.
fn enum_entry(
    family: &str,
    face: &'static font::Face,
    strike: Option<&font::Strike>,
    charset: u8,
    subst: Option<&str>,
) -> EnumEntry {
    if let Some(s) = strike {
        return bitmap_enum_entry(family, face, s, charset, subst);
    }
    let m = font::metrics(face);
    let upem = m.upem.max(1) as i32;
    let mut lf = LogFont {
        height: upem.saturating_neg(),
        weight: face.weight as i32,
        italic: face.italic as u8,
        face_name: face.family.to_string(),
        ..Default::default()
    };
    lf.charset = charset;
    // The enumerated face itself, not the one find_face would pick for its family (issue 1009:
    // a family's bold or italic face was enumerated with the regular face's metrics).
    let r = Realized::with_face(&lf, face, false, false, font::metrics(face));
    let big = &r.tm;
    let cell_height = big.height;
    let mut tm = big.clone();
    // Wine: SCALE_NTM and the height through muldiv, which rounds.
    let ntm_height = muldiv(32, cell_height, upem);
    let scale = |v: i32| -> i32 { muldiv(ntm_height, v, big.height) };
    tm.height = ntm_height;
    tm.ascent = scale(big.ascent);
    tm.descent = ntm_height.saturating_sub(tm.ascent);
    tm.internal_leading = scale(big.internal_leading);
    tm.external_leading = scale(big.external_leading);
    tm.ave_char_width = scale(big.ave_char_width);
    tm.max_char_width = scale(big.max_char_width);
    tm.charset = charset;
    // Wine: freetype.c get_ntm_flags: NTM_BOLD from the style flag, not the weight.
    let bold = face.bold;
    let mut flags = 0;
    if face.italic {
        flags |= NTM_ITALIC;
    }
    if bold {
        flags |= NTM_BOLD;
    }
    if flags == 0 {
        flags = NTM_REGULAR;
    }
    let style = match (bold, face.italic) {
        (false, false) => "Regular",
        (true, false) => "Bold",
        (false, true) => "Italic",
        (true, true) => "Bold Italic",
    };
    let full_name = if style == "Regular" {
        face.family.to_string()
    } else {
        format!("{} {style}", face.family)
    };
    let name = subst.unwrap_or(family);
    let name: Vec<u16> = name.encode_utf16().collect();
    let lf = logfont_w(
        [tm.height, tm.ave_char_width, 0, 0, tm.weight],
        [
            tm.italic,
            tm.underlined,
            tm.struck_out,
            charset,
            OUT_STROKE_PRECIS,
            CLIP_STROKE_PRECIS,
            DRAFT_QUALITY,
            (tm.pitch_and_family & 0xf1).wrapping_add(1),
        ],
        &name,
    );
    EnumEntry {
        lf,
        full_name,
        style: style.to_string(),
        script: if charset == font::SYMBOL_CHARSET {
            "Symbol"
        } else {
            "Western"
        },
        tm,
        ntm_flags: flags,
        size_em: upem as u32,
        cell_height: cell_height as u32,
        avg_width: m.avg_width as u32,
        csb0: if face.symbol { 0x8000_0000 } else { 1 },
        font_type: TRUETYPE_FONTTYPE,
    }
}

// provenance: wine-port dlls/win32u/font.c get_face_enum_data set_bitmap_text_metrics branch (lines 3330-3336) and get_font_type (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// A bitmap face's strike enumerated: Wine: dlls/win32u/font.c get_face_enum_data's
/// set_bitmap_text_metrics branch (the strike's own metrics; ntmSizeEM its height less its
/// internal leading) and get_font_type (no TMPF_VECTOR: RASTER_FONTTYPE).
fn bitmap_enum_entry(
    family: &str,
    face: &'static font::Face,
    s: &font::Strike,
    charset: u8,
    subst: Option<&str>,
) -> EnumEntry {
    let lf = LogFont {
        height: s.height,
        weight: face.weight as i32,
        italic: face.italic as u8,
        face_name: face.family.to_string(),
        ..Default::default()
    };
    // This face's strike, not the family's regular face's (issue 1009).
    let mut tm = Realized::with_face(&lf, face, false, false, font::metrics(face))
        .tm
        .clone();
    tm.charset = charset;
    let bold = tm.weight > font::FW_NORMAL as i32;
    let name: Vec<u16> = subst.unwrap_or(family).encode_utf16().collect();
    let lf = logfont_w(
        [tm.height, tm.ave_char_width, 0, 0, tm.weight],
        [
            tm.italic,
            tm.underlined,
            tm.struck_out,
            charset,
            OUT_STROKE_PRECIS,
            CLIP_STROKE_PRECIS,
            DRAFT_QUALITY,
            (tm.pitch_and_family & 0xf1).wrapping_add(1),
        ],
        &name,
    );
    EnumEntry {
        lf,
        full_name: face.family.to_string(),
        style: if bold { "Bold" } else { "Regular" }.to_string(),
        script: "Western",
        ntm_flags: if bold { NTM_BOLD } else { NTM_REGULAR },
        size_em: tm.height.saturating_sub(tm.internal_leading) as u32,
        cell_height: tm.height as u32,
        avg_width: tm.ave_char_width as u32,
        tm,
        csb0: 1,
        font_type: RASTER_FONTTYPE,
    }
}

#[cfg(test)]
#[path = "tests_enum_faces.rs"]
mod tests_enum_faces;

fn wide_field(s: &str, chars: usize) -> Vec<u8> {
    let mut v: Vec<u8> = s
        .encode_utf16()
        .take(chars.saturating_sub(1))
        .flat_map(|c| c.to_le_bytes())
        .collect();
    v.resize(chars.saturating_mul(2), 0);
    v
}

fn ansi_field(s: &str, chars: usize) -> Vec<u8> {
    let mut v: Vec<u8> = s
        .encode_utf16()
        .take(chars.saturating_sub(1))
        .map(|c| crate::kernel32::unicode_to_cp1252(c).unwrap_or(b'?'))
        .collect();
    v.resize(chars, 0);
    v
}

/// ENUMLOGFONTEXW (348 bytes) or ENUMLOGFONTEXA (188), and NEWTEXTMETRICEXW (100) or
/// NEWTEXTMETRICEXA (96). Wine: gdi32/text.c logfontex_WtoA, text_metric_ex_WtoA.
fn enum_structs(e: &EnumEntry, ansi: bool) -> (Vec<u8>, Vec<u8>) {
    let mut elf;
    let mut ntm;
    if ansi {
        elf = logfont_w_to_a(&e.lf).to_vec();
        elf.extend(ansi_field(&e.full_name, 64));
        elf.extend(ansi_field(&e.style, 32));
        elf.extend(ansi_field(e.script, 32));
        ntm = textmetric_a(&e.tm);
    } else {
        elf = e.lf.to_vec();
        elf.extend(wide_field(&e.full_name, 64));
        elf.extend(wide_field(&e.style, 32));
        elf.extend(wide_field(e.script, 32));
        ntm = textmetric_w(&e.tm);
    }
    for v in [e.ntm_flags, e.size_em, e.cell_height, e.avg_width] {
        ntm.extend(v.to_le_bytes());
    }
    // FONTSIGNATURE: fsUsb[4] (Basic Latin for a text face), fsCsb[2].
    let usb0: u32 = if e.csb0 == 1 { 1 } else { 0 };
    for v in [usb0, 0, 0, 0, e.csb0, 0] {
        ntm.extend(v.to_le_bytes());
    }
    (elf, ntm)
}

// provenance: wine-port dlls/win32u/font.c font_EnumFonts (lines 3444-3490) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: dlls/win32u/font.c font_EnumFonts and dlls/gdi32/text.c EnumFontFamiliesExW: each
/// family once (its first face) without a name, else every face of the named family (or of
/// its substitute), in each charset asked for that the face has; the callback's last answer.
fn enum_fonts(ctx: &mut Context, lf: Option<LogFont>, proc_: u32, lparam: Uptr, ansi: bool) -> i32 {
    let charset = lf.as_ref().map_or(font::DEFAULT_CHARSET, |l| l.charset);
    let name = lf
        .as_ref()
        .map(|l| l.face_name.trim().to_string())
        .filter(|n| !n.is_empty());
    let families = families();
    let mut entries = Vec::new();
    let mut add =
        |family: &str, face: &'static font::Face, subst: Option<&str>, all_strikes: bool| {
            // Our faces have one charset each (ANSI, or SYMBOL for symbol fonts): Windows' and
            // Wine's list every charset the face covers (faked!).
            let own = if face.symbol {
                font::SYMBOL_CHARSET
            } else {
                font::ANSI_CHARSET
            };
            if charset == font::DEFAULT_CHARSET || charset == own {
                match font::strikes(face) {
                    [] => entries.push(enum_entry(family, face, None, own, subst)),
                    // Each strike is a face of its own (Strike); a family's first face is its
                    // smallest.
                    strikes => {
                        for s in strikes
                            .iter()
                            .take(if all_strikes { strikes.len() } else { 1 })
                        {
                            entries.push(enum_entry(family, face, Some(s), own, subst));
                        }
                    }
                }
            }
        };
    match &name {
        Some(name) => {
            let (family_name, subst) =
                match families.iter().find(|(f, _)| f.eq_ignore_ascii_case(name)) {
                    Some(_) => (name.clone(), None),
                    None => match font::substitute(name) {
                        Some(to) => (to.to_string(), Some(name.as_str())),
                        None => (name.clone(), None),
                    },
                };
            for (family, faces) in &families {
                if family.eq_ignore_ascii_case(&family_name) {
                    for face in faces {
                        add(family, face, subst, true);
                    }
                }
            }
        }
        None => {
            for (family, faces) in &families {
                if let Some(face) = faces.first() {
                    add(family, face, None, false);
                }
            }
        }
    }
    if !entries.is_empty() {
        crate::faked::faked!(
            "gdi32",
            "EnumFontFamilies: each face in its one charset only"
        );
    }
    let callback = ctx.indirect32(proc_);
    let mut ret = 1;
    if ctx.cpu.long_mode() {
        // 64-bit code's stack isn't at esp: the structures are in a block of their own.
        let Some(at) = kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 0x500)
        else {
            return 0;
        };
        let ntm_at = at.wrapping_add(0x400);
        for e in &entries {
            let (elf, ntm) = enum_structs(e, ansi);
            guest::write_bytes(&mut ctx.memory, at, &elf);
            guest::write_bytes(&mut ctx.memory, ntm_at, &ntm);
            let args = [at.into(), ntm_at.into(), e.font_type.into(), lparam.0];
            ret = kernel32::call_with_values(ctx, callback, &args) as i32;
            if ret == 0 {
                break;
            }
        }
        kernel32::lock().process_heap.free(&mut ctx.memory, at);
        return ret;
    }
    for e in &entries {
        let (elf, ntm) = enum_structs(e, ansi);
        // The structures live below the stack pointer for the call (Wine passes its own
        // buffers), out of the callback's way.
        let saved_esp = ctx.cpu.regs.esp;
        let elf_at = saved_esp.wrapping_sub(0x400) & !3;
        let ntm_at = elf_at.wrapping_sub(0x100) & !3;
        guest::write_bytes(&mut ctx.memory, elf_at, &elf);
        guest::write_bytes(&mut ctx.memory, ntm_at, &ntm);
        ctx.cpu.regs.esp = ntm_at.wrapping_sub(16);
        ret = ctx.call_guest(callback, &[elf_at, ntm_at, e.font_type, lparam.low()]) as i32;
        ctx.cpu.regs.esp = saved_esp;
        if ret == 0 {
            break;
        }
    }
    ret
}

fn read_logfont(ctx: &Context, addr: u32, ansi: bool) -> Option<LogFont> {
    if addr == 0 {
        return None;
    }
    let raw = if ansi {
        logfont_a_to_w(guest::bytes(&ctx.memory, addr, LOGFONTA_SIZE).unwrap_or_default())
    } else {
        let mut raw = [0u8; LOGFONTW_SIZE];
        put(
            &mut raw,
            0,
            guest::bytes(&ctx.memory, addr, LOGFONTW_SIZE).unwrap_or_default(),
        );
        raw
    };
    Some(logfont_parse(&raw))
}

// Wine: dlls/gdi32/text.c EnumFontFamiliesExW
#[win32_derive::dllexport(nolock)]
pub fn EnumFontFamiliesExW(
    ctx: &mut Context,
    _hdc: HDC,
    lpLogfont: u32,
    lpProc: u32,
    lParam: Uptr,
    _dwFlags: u32,
) -> i32 {
    let lf = read_logfont(ctx, lpLogfont, false);
    enum_fonts(ctx, lf, lpProc, lParam, false)
}

// Wine: dlls/gdi32/text.c EnumFontFamiliesExA (enum_proc_WtoA)
#[win32_derive::dllexport(nolock)]
pub fn EnumFontFamiliesExA(
    ctx: &mut Context,
    _hdc: HDC,
    lpLogfont: u32,
    lpProc: u32,
    lParam: Uptr,
    _dwFlags: u32,
) -> i32 {
    let lf = read_logfont(ctx, lpLogfont, true);
    enum_fonts(ctx, lf, lpProc, lParam, true)
}

/// EnumFontFamilies' LOGFONT: the family (an empty one enumerates nothing: 1), any charset.
/// Wine: dlls/gdi32/text.c EnumFontFamiliesW.
fn family_logfont(name: Option<String>) -> Result<Option<LogFont>, i32> {
    match name {
        None => Ok(None),
        Some(n) if n.is_empty() => Err(1),
        Some(n) => Ok(Some(LogFont {
            charset: font::DEFAULT_CHARSET,
            face_name: n.chars().take(31).collect(),
            ..Default::default()
        })),
    }
}

fn read_cstr_w(ctx: &Context, addr: u32) -> Option<String> {
    (addr != 0).then(|| {
        let chars: Vec<u16> = read_upto(&ctx.memory, addr, 64, true)
            .into_iter()
            .map(|c| c as u16)
            .collect();
        String::from_utf16_lossy(&chars)
    })
}

fn read_cstr_a(ctx: &Context, addr: u32) -> Option<String> {
    (addr != 0).then(|| {
        read_upto(&ctx.memory, addr, 64, false)
            .into_iter()
            .filter_map(char::from_u32)
            .collect()
    })
}

// Wine: dlls/gdi32/text.c EnumFontFamiliesW
#[win32_derive::dllexport(nolock)]
pub fn EnumFontFamiliesW(
    ctx: &mut Context,
    _hdc: HDC,
    lpszFamily: u32,
    lpProc: u32,
    lParam: Uptr,
) -> i32 {
    match family_logfont(read_cstr_w(ctx, lpszFamily)) {
        Ok(lf) => enum_fonts(ctx, lf, lpProc, lParam, false),
        Err(r) => r,
    }
}

// Wine: dlls/gdi32/text.c EnumFontFamiliesA
#[win32_derive::dllexport(nolock)]
pub fn EnumFontFamiliesA(
    ctx: &mut Context,
    _hdc: HDC,
    lpszFamily: u32,
    lpProc: u32,
    lParam: Uptr,
) -> i32 {
    match family_logfont(read_cstr_a(ctx, lpszFamily)) {
        Ok(lf) => enum_fonts(ctx, lf, lpProc, lParam, true),
        Err(r) => r,
    }
}

// Wine: dlls/gdi32/text.c EnumFontsW (EnumFontFamiliesW)
#[win32_derive::dllexport(nolock)]
pub fn EnumFontsW(ctx: &mut Context, hdc: HDC, lpLogfont: u32, lpProc: u32, lParam: Uptr) -> i32 {
    EnumFontFamiliesW(ctx, hdc, lpLogfont, lpProc, lParam)
}

// Wine: dlls/gdi32/text.c EnumFontsA (EnumFontFamiliesA)
#[win32_derive::dllexport(nolock)]
pub fn EnumFontsA(ctx: &mut Context, hdc: HDC, lpLogfont: u32, lpProc: u32, lParam: Uptr) -> i32 {
    EnumFontFamiliesA(ctx, hdc, lpLogfont, lpProc, lParam)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitmap_format::MASKS_555;
    use crate::gdi32::COLORREF;
    use crate::test_util::context;

    const PIXELS: u32 = 0x9000;
    const STR: u32 = 0x2000;
    const LF: u32 = 0x3000;
    const OUT: u32 = 0x4000;

    fn dib(bit_count: u8, w: u32, h: u32, bottom_up: bool) -> Bitmap {
        Bitmap {
            width: w,
            height: h,
            is_bottom_up: bottom_up,
            bit_count,
            palette: Box::new([]),
            pixels: PIXELS,
            bgrx: true,
            masks: MASKS_555,
            bitfields: false,
            dib: true,
            foreign_bits: false,
            pitch: None,
        }
    }

    fn tahoma(ctx: &mut Context, height: i32) -> HGDIOBJ {
        font::use_wine_fonts();
        let name: Vec<u16> = "Tahoma".encode_utf16().collect();
        let raw = logfont_w([height, 0, 0, 0, 400], [0; 8], &name);
        guest::write_bytes(&mut ctx.memory, LF, &raw);
        CreateFontIndirectW(ctx, LF)
    }

    fn dc_with(ctx: &mut Context, bmp: Bitmap, height: i32) -> HDC {
        let size = bmp.pixels_len();
        guest::bytes_mut(&mut ctx.memory, PIXELS, size)
            .unwrap()
            .fill(0xff);
        let hdc = gdi32::lock().new_memory_dc(bmp);
        let f = tahoma(ctx, height);
        gdi32::SelectObject(ctx, hdc, f);
        hdc
    }

    fn put_w(ctx: &mut Context, s: &str) -> i32 {
        let b: Vec<u8> = s.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        guest::write_bytes(&mut ctx.memory, STR, &b);
        s.encode_utf16().count() as i32
    }

    fn px32(ctx: &Context, w: u32, x: u32, y: u32) -> [u8; 3] {
        let at = PIXELS + (y * w + x) * 4;
        let b = guest::bytes(&ctx.memory, at, 4).unwrap();
        [b[2], b[1], b[0]]
    }

    /// LOGFONTs round-trip through GetObject (W: 92 bytes, A: 60 with the name converted);
    /// the stock fonts are the same handle each time.
    #[test]
    fn font_objects_as_wine() {
        let mut ctx = context();
        let f = tahoma(&mut ctx, -16);
        assert!(!f.is_null());
        assert_eq!(gdi32::GetObjectW(&mut ctx, f, 0, 0), 92);
        assert_eq!(gdi32::GetObjectW(&mut ctx, f, 92, OUT), 92);
        let got = guest::bytes(&ctx.memory, OUT, 92).unwrap().to_vec();
        let want = guest::bytes(&ctx.memory, LF, 92).unwrap().to_vec();
        assert_eq!(got, want);
        assert_eq!(gdi32::GetObjectA(&mut ctx, f, 0, 0), 60);
        assert_eq!(gdi32::GetObjectA(&mut ctx, f, 60, OUT), 60);
        assert_eq!(guest::bytes(&ctx.memory, OUT + 28, 7).unwrap(), b"Tahoma\0");
        assert_eq!(le_i32(guest::bytes(&ctx.memory, OUT, 4).unwrap(), 0), -16);
        assert!(CreateFontIndirectW(&mut ctx, 0).is_null());
        let a = gdi32::GetStockObject(&mut ctx, Ok(gdi32::GetStockObjectArg::SYSTEM_FONT));
        let b = gdi32::GetStockObject(&mut ctx, Ok(gdi32::GetStockObjectArg::SYSTEM_FONT));
        assert_eq!(a, b);
        assert_eq!(gdi32::GetObjectW(&mut ctx, a, 92, OUT), 92);
        let lf = logfont_parse(
            guest::bytes(&ctx.memory, OUT, 92)
                .unwrap()
                .try_into()
                .unwrap(),
        );
        assert_eq!(
            (lf.height, lf.width, lf.weight, lf.face_name.as_str()),
            (16, 7, 700, "System")
        );
    }

    /// The DC's text state: defaults, the previous value returned, Wine's errors.
    #[test]
    fn text_state_as_wine() {
        let mut ctx = context();
        let hdc = gdi32::lock().new_memory_dc(dib(32, 4, 4, false));
        assert_eq!(SetTextColor(&mut ctx, hdc, 0x123456), 0);
        assert_eq!(GetTextColor(&mut ctx, hdc), 0x123456);
        assert_eq!(SetBkColor(&mut ctx, hdc, 0), 0xffffff);
        assert_eq!(SetBkMode(&mut ctx, hdc, TRANSPARENT), OPAQUE);
        assert_eq!(SetBkMode(&mut ctx, hdc, 3), 0);
        assert_eq!(GetBkMode(&mut ctx, hdc), TRANSPARENT);
        assert_eq!(SetTextAlign(&mut ctx, hdc, TA_BASELINE), 0);
        assert_eq!(GetTextAlign(&mut ctx, hdc), TA_BASELINE);
        let bad = HDC::from_raw(0xdead);
        assert_eq!(SetTextColor(&mut ctx, bad, 0), CLR_INVALID);
        assert_eq!(SetTextAlign(&mut ctx, bad, 0), GDI_ERROR);
        assert!(!GetTextMetricsW(&mut ctx, bad, OUT));
    }

    /// Metrics through a DC: TEXTMETRICW/A, the face name, extents and widths agree.
    #[test]
    fn metrics_through_a_dc() {
        let mut ctx = context();
        let hdc = dc_with(&mut ctx, dib(32, 8, 8, false), -16);
        assert!(GetTextMetricsW(&mut ctx, hdc, OUT));
        let tm = read_ints(&ctx.memory, OUT, 11);
        assert_eq!(tm[0], 19); // Tahoma -16: ascent 16, descent 3 (Wine's font.c table scaled)
        assert_eq!(tm[1], 16);
        assert!(GetTextMetricsA(&mut ctx, hdc, OUT));
        assert_eq!(read_ints(&ctx.memory, OUT, 1)[0], 19);
        assert_eq!(GetTextFaceW(&mut ctx, hdc, 0, 0), 7);
        assert_eq!(GetTextFaceA(&mut ctx, hdc, 32, OUT), 6);
        assert_eq!(guest::bytes(&ctx.memory, OUT, 7).unwrap(), b"Tahoma\0");
        let n = put_w(&mut ctx, "HiH");
        assert!(GetTextExtentPoint32W(&mut ctx, hdc, STR, n, OUT));
        let size = read_ints(&ctx.memory, OUT, 2);
        assert!(GetCharWidth32W(
            &mut ctx,
            hdc,
            'H' as u32,
            'I' as u32,
            OUT + 0x10
        ));
        let w = read_ints(&ctx.memory, OUT + 0x10, 2);
        assert!(GetCharWidth32W(
            &mut ctx,
            hdc,
            'i' as u32,
            'i' as u32,
            OUT + 0x20
        ));
        let wi = read_ints(&ctx.memory, OUT + 0x20, 1)[0];
        assert_eq!(size, vec![2 * w[0] + wi, 19]);
        // Fit: only "H" in its own width.
        assert!(GetTextExtentExPointW(
            &mut ctx,
            hdc,
            STR,
            n,
            w[0],
            OUT + 0x30,
            OUT + 0x40,
            OUT
        ));
        assert_eq!(read_ints(&ctx.memory, OUT + 0x30, 1)[0], 1);
        assert!(!GetTextExtentExPointW(&mut ctx, hdc, STR, -1, 0, 0, 0, OUT));
        assert!(!GetCharWidth32W(&mut ctx, hdc, 2, 1, OUT));
        // Wine's test_text_extents: an empty string is 0 x 0.
        write_ints(&mut ctx.memory, OUT, &[-1, -1]);
        assert!(GetTextExtentPoint32W(&mut ctx, hdc, STR, 0, OUT));
        assert_eq!(read_ints(&ctx.memory, OUT, 2), vec![0, 0]);
    }

    // provenance: wine-data dlls/gdi32/tests/font.c test_select_object, test_GetOutlineTextMetrics_subst (7780-), test_GetTextMetrics2 (4935-4983) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Wine's test_select_object (SelectObject on no DC: NULL, ERROR_INVALID_HANDLE),
    /// test_GetOutlineTextMetrics_subst (GetTextFace of a substituted name is the name asked
    /// for) and test_GetTextMetrics2 (an lfWidth over 100 times the height is ignored).
    #[test]
    fn selection_names_and_widths_as_wine() {
        let mut ctx = context();
        let f = tahoma(&mut ctx, -16);
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(gdi32::SelectObject(&mut ctx, HDC::null(), f).is_null());
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 6);

        let hdc = gdi32::lock().new_memory_dc(dib(32, 4, 4, false));
        let name: Vec<u16> = "MS SHELL DLG".encode_utf16().collect();
        guest::write_bytes(&mut ctx.memory, LF, &logfont_w([0; 5], [0; 8], &name));
        let shell = CreateFontIndirectW(&mut ctx, LF);
        gdi32::SelectObject(&mut ctx, hdc, shell);
        assert_eq!(GetTextFaceA(&mut ctx, hdc, 32, OUT), 12);
        assert_eq!(
            guest::bytes(&ctx.memory, OUT, 13).unwrap(),
            b"MS SHELL DLG\0"
        );

        let name: Vec<u16> = "Tahoma".encode_utf16().collect();
        let tm_of = |ctx: &mut Context, height: i32, width: i32| {
            guest::write_bytes(
                &mut ctx.memory,
                LF,
                &logfont_w([height, width, 0, 0, 400], [0; 8], &name),
            );
            let f = CreateFontIndirectW(ctx, LF);
            gdi32::SelectObject(ctx, hdc, f);
            assert!(GetTextMetricsW(ctx, hdc, OUT));
            read_ints(&ctx.memory, OUT, 7)
        };
        let base = tm_of(&mut ctx, -11, 0);
        let wide = tm_of(&mut ctx, -11, base[5] * 3);
        assert_eq!(wide[5], base[5] * 3, "lfWidth scales the average width");
        let silly = tm_of(&mut ctx, -11, base[0] * 101);
        assert_eq!(silly[5], base[5], "an insane lfWidth is ignored");
        let negative = tm_of(&mut ctx, -11, -base[5] * 3);
        assert_eq!(negative[5], base[5] * 3, "lfWidth's absolute value");
        let no_height = tm_of(&mut ctx, 0, base[5] * 3);
        assert_ne!(no_height[5], base[5] * 3, "no lfHeight: lfWidth ignored");
    }

    /// TextOut draws the text color's ink in its cell (top-left aligned), on the background
    /// color when OPAQUE, over what was there when TRANSPARENT; TA_UPDATECP advances.
    #[test]
    fn text_out_draws_in_its_cell() {
        let mut ctx = context();
        let (w, h) = (40, 24);
        let hdc = dc_with(&mut ctx, dib(32, w, h, false), -16);
        SetBkColor(&mut ctx, hdc, 0x0000ff); // red
        let n = put_w(&mut ctx, "H");
        assert!(TextOutW(&mut ctx, hdc, 2, 1, STR, n));
        let mut ink = 0;
        let mut red = 0;
        for y in 0..h {
            for x in 0..w {
                match px32(&ctx, w, x, y) {
                    [0, 0, 0] => {
                        ink += 1;
                        assert!(y >= 1 && y < 20 && x >= 2, "ink at {x},{y}");
                    }
                    [0xff, 0, 0] => {
                        red += 1;
                        assert!(y >= 1 && y < 20 && x >= 2, "background at {x},{y}");
                    }
                    _ => {}
                }
            }
        }
        assert!(ink > 20, "ink {ink}");
        assert!(red > 50, "background {red}");
        // TRANSPARENT: no background drawn.
        guest::bytes_mut(&mut ctx.memory, PIXELS, (w * h * 4) as usize)
            .unwrap()
            .fill(0xff);
        SetBkMode(&mut ctx, hdc, TRANSPARENT);
        SetTextAlign(&mut ctx, hdc, TA_UPDATECP);
        gdi32::MoveToEx(&mut ctx, hdc, 0, 0, crate::Ptr::new(0));
        assert!(TextOutW(&mut ctx, hdc, 30, 30, STR, n));
        let reds = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .filter(|&(x, y)| px32(&ctx, w, x, y) == [0xff, 0, 0])
            .count();
        assert_eq!(reds, 0);
        let dc_pos = gdi32::lock().dcs.get(hdc).unwrap().pos;
        assert!(dc_pos.x > 5 && dc_pos.y == 0, "{dc_pos:?}");
    }

    /// ExtTextOut ETO_OPAQUE fills its rectangle with the background color; ETO_CLIPPED keeps
    /// the ink inside it.
    #[test]
    fn ext_text_out_opaque_and_clipped() {
        let mut ctx = context();
        let (w, h) = (40, 24);
        let hdc = dc_with(&mut ctx, dib(32, w, h, false), -16);
        SetBkColor(&mut ctx, hdc, 0x00ff00);
        write_ints(&mut ctx.memory, OUT, &[0, 0, 5, 24]);
        let n = put_w(&mut ctx, "HH");
        assert!(ExtTextOutW(
            &mut ctx,
            hdc,
            0,
            0,
            ETO_OPAQUE | ETO_CLIPPED,
            OUT,
            STR,
            n as u32,
            0
        ));
        for y in 0..h {
            for x in 0..w {
                let p = px32(&ctx, w, x, y);
                if x >= 5 {
                    assert_eq!(p, [0xff; 3], "outside the clip at {x},{y}");
                } else {
                    assert_ne!(p, [0xff; 3], "inside the opaque rect at {x},{y}");
                }
            }
        }
    }

    /// A guest's lpDx and rect can't size the drawing past the bitmap (issue 495): dx 0x7fffffff
    /// draws the first glyph and returns; a huge ETO_OPAQUE rect, given right to left (ordered
    /// as Wine's order_rect), fills just the bitmap; an unreadable string fails.
    #[test]
    fn ext_text_out_guest_extremes() {
        let mut ctx = context();
        let (w, h) = (40, 24);
        let hdc = dc_with(&mut ctx, dib(32, w, h, false), -16);
        SetBkColor(&mut ctx, hdc, 0x00ff00);
        let n = put_w(&mut ctx, "HH");
        let dx = OUT + 0x40;
        write_ints(&mut ctx.memory, dx, &[0x7fff_ffff, 0x7fff_ffff]);
        // CPU time, not wall time: a walk of the huge extents would be work on this thread, and
        // a loaded machine stretches the wall clock alone (issue 2569).
        let cpu = crate::test_util::thread_cpu_time();
        assert!(ExtTextOutW(&mut ctx, hdc, 0, 0, 0, 0, STR, n as u32, dx));
        write_ints(
            &mut ctx.memory,
            OUT,
            &[i32::MAX, i32::MAX, i32::MIN, i32::MIN],
        );
        assert!(ExtTextOutW(&mut ctx, hdc, 0, 0, ETO_OPAQUE, OUT, STR, 0, 0));
        let cpu = crate::test_util::thread_cpu_time() - cpu;
        assert!(cpu.as_secs() < 5, "{cpu:?} CPU");
        assert!((0..h).all(|y| (0..w).all(|x| px32(&ctx, w, x, y) != [0xff; 3])));
        assert!(!ExtTextOutW(&mut ctx, hdc, 0, 0, 0, 0, 0xffff_0000, 4, 0));
        assert!(!GetTextExtentExPointW(
            &mut ctx,
            hdc,
            0xffff_0000,
            4,
            0,
            0,
            0,
            OUT
        ));
    }

    /// Text functions given an unreadable string fail rather than treating it as empty
    /// (Windows faults): GetGlyphIndices GDI_ERROR, GetCharacterPlacement 0, CreateFont NULL.
    #[test]
    fn unreadable_strings_fail() {
        let mut ctx = context();
        let hdc = dc_with(&mut ctx, dib(32, 4, 4, false), -16);
        const BAD: u32 = 0xffff_0000;
        assert_eq!(GetGlyphIndicesW(&mut ctx, hdc, BAD, 4, OUT, 0), GDI_ERROR);
        assert_eq!(GetGlyphIndicesA(&mut ctx, hdc, BAD, 4, OUT, 0), GDI_ERROR);
        assert_eq!(GetCharacterPlacementW(&mut ctx, hdc, BAD, 4, 0, 0, 0), 0);
        assert_eq!(GetCharacterPlacementA(&mut ctx, hdc, BAD, 4, 0, 0, 0), 0);
        let f = CreateFontW(&mut ctx, 16, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, BAD);
        assert!(f.is_null());
        let f = CreateFontA(&mut ctx, 16, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, BAD);
        assert!(f.is_null());
        // A count of 0 reads nothing: no failure.
        assert_eq!(GetGlyphIndicesW(&mut ctx, hdc, BAD, 0, OUT, 0), 0);
    }

    /// The pixel writer: 16-bit 5-6-5, 8-bit through the palette, 24-bit bottom-up.
    #[test]
    fn draws_into_every_format() {
        let mut ctx = context();
        let mut b = dib(16, 4, 2, false);
        b.masks = [0xf800, 0x07e0, 0x001f];
        Canvas::new(&b, &mut ctx.memory).put(1, 1, [0xff, 0, 0xff], 255);
        let at = PIXELS + 1 * b.stride() + 2;
        assert_eq!(
            guest::bytes(&ctx.memory, at, 2).unwrap(),
            &0xf81fu16.to_le_bytes()
        );

        let mut b = dib(8, 4, 2, false);
        b.palette = Box::new([
            COLORREF::from_rgb(0, 0, 0),
            COLORREF::from_rgb(0xff, 0, 0),
            COLORREF::from_rgb(0, 0, 0xff),
        ]);
        Canvas::new(&b, &mut ctx.memory).put(3, 0, [0xf0, 0x10, 0x10], 255);
        assert_eq!(guest::bytes(&ctx.memory, PIXELS + 3, 1).unwrap(), &[1]);

        let b = dib(24, 4, 2, true);
        Canvas::new(&b, &mut ctx.memory).put(0, 0, [1, 2, 3], 255);
        // The top row is the last in memory.
        let at = PIXELS + b.stride();
        assert_eq!(guest::bytes(&ctx.memory, at, 3).unwrap(), &[3, 2, 1]);
        let mut b = dib(1, 16, 1, false);
        b.palette = Box::new([
            COLORREF::from_rgb(0, 0, 0),
            COLORREF::from_rgb(0xff, 0xff, 0xff),
        ]);
        guest::bytes_mut(&mut ctx.memory, PIXELS, 4)
            .unwrap()
            .fill(0xff);
        Canvas::new(&b, &mut ctx.memory).put(1, 0, [0, 0, 0], 255);
        assert_eq!(
            guest::bytes(&ctx.memory, PIXELS, 1).unwrap(),
            &[0b1011_1111]
        );
    }

    /// EnumFontFamilies: each family once without a name (Arial among them, Wine's
    /// replacement), every face of a named one, a substitute under the asked name, the
    /// callback's 0 stopping it.
    #[test]
    fn enum_font_families_as_wine() {
        use crate::test_util::{CALLBACK_4, ON_CALLBACK};
        let mut ctx = context();
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let s = seen.clone();
        let stop_after = std::rc::Rc::new(std::cell::Cell::new(usize::MAX));
        let stop = stop_after.clone();
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx, _, args| {
                let lf: LogFontW = guest::bytes(&ctx.memory, args[0], 92)
                    .unwrap()
                    .try_into()
                    .unwrap();
                let lf = logfont_parse(&lf);
                let style = String::from_utf16_lossy(
                    &read_w(&ctx.memory, args[0] + 92 + 128, 32)
                        .into_iter()
                        .map(|c| c as u16)
                        .take_while(|&c| c != 0)
                        .collect::<Vec<_>>(),
                );
                let ntm_height = ctx.memory.read::<i32>(args[1]);
                s.borrow_mut()
                    .push((lf.face_name, style, args[2], args[3], ntm_height, lf.weight));
                ctx.cpu.regs.eax = (s.borrow().len() < stop.get()) as u32;
            }))
        });
        let esp = ctx.cpu.regs.esp;
        assert_eq!(
            EnumFontFamiliesW(&mut ctx, HDC::null(), 0, CALLBACK_4, Uptr(7)),
            1
        );
        assert_eq!(ctx.cpu.regs.esp, esp);
        let names: Vec<String> = seen.borrow().iter().map(|e| e.0.clone()).collect();
        for want in [
            "Arial",
            "Courier New",
            "Liberation Sans",
            "Tahoma",
            "Times New Roman",
            "Wingdings",
        ] {
            assert!(names.iter().any(|n| n == want), "{want} in {names:?}");
        }
        assert_eq!(names.iter().filter(|n| *n == "Tahoma").count(), 1);
        // The bitmap-only faces are raster fonts, enumerated once (their smallest strike) without
        // a name, and each strike for their own name (Wine: get_font_type, font_EnumFonts).
        for e in seen.borrow().iter() {
            let raster = [
                "MS Sans Serif",
                "System",
                "Courier",
                "Small Fonts",
                "Fixedsys",
            ]
            .contains(&e.0.as_str());
            let want = if raster {
                RASTER_FONTTYPE
            } else {
                TRUETYPE_FONTTYPE
            };
            assert_eq!((e.2, e.3), (want, 7), "{}", e.0);
            if e.0 == "MS Sans Serif" {
                assert_eq!(e.4, 13, "the 13-pixel strike first");
            }
        }
        assert_eq!(names.iter().filter(|n| *n == "MS Sans Serif").count(), 1);

        seen.borrow_mut().clear();
        let name: Vec<u8> = "arial\0"
            .encode_utf16()
            .flat_map(|c| c.to_le_bytes())
            .collect();
        guest::write_bytes(&mut ctx.memory, STR, &name);
        EnumFontFamiliesW(&mut ctx, HDC::null(), STR, CALLBACK_4, Uptr(0));
        let styles: Vec<String> = seen.borrow().iter().map(|e| e.1.clone()).collect();
        assert_eq!(styles, ["Regular", "Bold", "Italic", "Bold Italic"]);
        assert!(seen.borrow().iter().all(|e| e.0 == "Arial"));
        assert_eq!(seen.borrow()[1].5, 700);

        // A substitute: listed under the name asked for.
        seen.borrow_mut().clear();
        let name: Vec<u8> = "MS Shell Dlg 2\0"
            .encode_utf16()
            .flat_map(|c| c.to_le_bytes())
            .collect();
        guest::write_bytes(&mut ctx.memory, STR, &name);
        EnumFontFamiliesW(&mut ctx, HDC::null(), STR, CALLBACK_4, Uptr(0));
        assert_eq!(seen.borrow().len(), 2);
        assert!(seen.borrow().iter().all(|e| e.0 == "MS Shell Dlg 2"));

        // The callback's 0 stops it, and is returned.
        seen.borrow_mut().clear();
        stop_after.set(2);
        assert_eq!(
            EnumFontFamiliesW(&mut ctx, HDC::null(), 0, CALLBACK_4, Uptr(0)),
            0
        );
        assert_eq!(seen.borrow().len(), 2);
        // An empty name: nothing, 1.
        guest::write_bytes(&mut ctx.memory, STR, &[0, 0]);
        assert_eq!(
            EnumFontFamiliesW(&mut ctx, HDC::null(), STR, CALLBACK_4, Uptr(0)),
            1
        );
        ON_CALLBACK.with(|c| *c.borrow_mut() = None);
    }

    // provenance: wine-data dlls/gdi32/tests/font.c test_GetOutlineTextMetrics (lines 2184-2290), test_GetKerningPairs (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// GetOutlineTextMetrics: the size needed, the struct and its names (W only into a buffer
    /// that fits, A's first bytes into a smaller one); GetCurrentObject and GetObjectType.
    #[test]
    fn outline_metrics_and_objects_as_wine() {
        let mut ctx = context();
        let hdc = dc_with(&mut ctx, dib(32, 4, 4, false), -16);
        let need = GetOutlineTextMetricsW(&mut ctx, hdc, 0, 0);
        assert!(need as usize > OTM_W_SIZE);
        guest::bytes_mut(&mut ctx.memory, OUT, need as usize)
            .unwrap()
            .fill(0xcc);
        // Wine's gdi32 font.c test_GetKerningPairs: GetOutlineTextMetricsW(hdc, sizeof(otm), &otm)
        // returns sizeof(otm), the first bytes written, otmSize the whole size.
        assert_eq!(GetOutlineTextMetricsW(&mut ctx, hdc, 216, OUT), 216);
        assert_eq!(ctx.memory.read::<u32>(OUT), need, "otmSize: the whole size");
        assert_eq!(
            ctx.memory.read::<u8>(OUT + 216),
            0xcc,
            "nothing past the buffer"
        );
        assert_eq!(GetOutlineTextMetricsW(&mut ctx, hdc, need, OUT), need);
        assert_eq!(ctx.memory.read::<u32>(OUT), need);
        assert_eq!(ctx.memory.read::<u32>(OUT + 4), 19, "tmHeight");
        assert_eq!(ctx.memory.read::<u32>(OUT + 96), 2048, "otmEMSquare");
        let family = ctx.memory.read::<u32>(OUT + 200);
        let name: Vec<u16> = read_w(&ctx.memory, OUT + family, 6)
            .into_iter()
            .map(|c| c as u16)
            .collect();
        assert_eq!(String::from_utf16_lossy(&name), "Tahoma");
        let need_a = GetOutlineTextMetricsA(&mut ctx, hdc, 0, 0);
        assert!(need_a as usize > OTM_A_SIZE);
        assert_eq!(GetOutlineTextMetricsA(&mut ctx, hdc, 100, OUT), 100);
        assert_eq!(ctx.memory.read::<u32>(OUT), 100);
        // Wine's test_GetOutlineTextMetrics: sizeof(OUTLINETEXTMETRICA) gets NULL name offsets
        // (the names don't fit); one pointer less leaves otmpFullName as it was.
        guest::bytes_mut(&mut ctx.memory, OUT, need_a as usize)
            .unwrap()
            .fill(0xaa);
        assert_eq!(GetOutlineTextMetricsA(&mut ctx, hdc, 212, OUT), 212);
        for at in [196, 200, 204, 208] {
            assert_eq!(ctx.memory.read::<u32>(OUT + at), 0, "name offset at {at}");
        }
        guest::bytes_mut(&mut ctx.memory, OUT, need_a as usize)
            .unwrap()
            .fill(0xaa);
        assert_eq!(GetOutlineTextMetricsA(&mut ctx, hdc, 208, OUT), 208);
        assert_eq!(ctx.memory.read::<u32>(OUT + 196), 0);
        assert_eq!(
            ctx.memory.read::<u32>(OUT + 208),
            0xaaaa_aaaa,
            "otmpFullName untouched"
        );
        assert_eq!(GetOutlineTextMetricsA(&mut ctx, hdc, need_a, OUT), need_a);
        assert_eq!(ctx.memory.read::<u32>(OUT + 92), 2048, "otmEMSquare (A)");

        let font = GetCurrentObject(&mut ctx, hdc, OBJ_FONT);
        assert_eq!(GetObjectType(&mut ctx, font), OBJ_FONT);
        assert_eq!(GetObjectType(&mut ctx, hdc), OBJ_MEMDC);
        assert_eq!(GetObjectType(&mut ctx, HGDIOBJ::from_raw(0xdead)), 0);
        let plain = gdi32::lock().new_memory_dc(dib(32, 4, 4, false));
        let system = GetCurrentObject(&mut ctx, plain, OBJ_FONT);
        let stock = gdi32::GetStockObject(&mut ctx, Ok(gdi32::GetStockObjectArg::SYSTEM_FONT));
        assert_eq!(system, stock, "a DC's default font is SYSTEM_FONT");
    }

    const MAT: u32 = 0x3800;
    const GM: u32 = 0x3900;
    const BUF: u32 = 0x5000;
    const GDI_ERR: u32 = GDI_ERROR;

    /// A memory DC with `face` at (height, width) selected.
    fn glyph_dc(ctx: &mut Context, face: &str, height: i32, width: i32, italic: bool) -> HDC {
        font::use_wine_fonts();
        guest::write_bytes(&mut ctx.memory, MAT, &MAT2_IDENTITY);
        let hdc = gdi32::lock().new_memory_dc(dib(32, 4, 4, false));
        let name: Vec<u16> = face.encode_utf16().collect();
        let raw = logfont_w(
            [height, width, 0, 0, 0],
            [italic as u8, 0, 0, 0, 0, 0, 0, 0],
            &name,
        );
        guest::write_bytes(&mut ctx.memory, LF, &raw);
        let f = CreateFontIndirectW(ctx, LF);
        gdi32::SelectObject(ctx, hdc, f);
        hdc
    }

    fn gm(ctx: &Context) -> (u32, u32, i32, i32, i16) {
        let v = read_ints(&ctx.memory, GM, 4);
        let inc = guest::bytes(&ctx.memory, GM + 16, 2).unwrap();
        (
            v[0] as u32,
            v[1] as u32,
            v[2],
            v[3],
            i16::from_le_bytes([inc[0], inc[1]]),
        )
    }

    fn abc(ctx: &Context, at: u32) -> (i32, u32, i32) {
        let v = read_ints(&ctx.memory, at, 3);
        (v[0], v[1] as u32, v[2])
    }

    /// Wine's gdi32 font.c test_GetGlyphOutline: a NULL MAT2 fails; an empty glyph (space) is
    /// 1x1 with every format, needs 0 bytes, and is GDI_ERROR (the GLYPHMETRICS untouched) for
    /// a bitmap format given a buffer; too small a buffer fails.
    #[test]
    fn glyph_outline_as_wine() {
        let mut ctx = context();
        let hdc = glyph_dc(&mut ctx, "Tahoma", 72, 0, false);
        assert_ne!(
            GetGlyphOutlineA(&mut ctx, hdc, 'A' as u32, GGO_METRICS, GM, 0, 0, MAT),
            GDI_ERR
        );
        assert_eq!(
            GetGlyphOutlineA(&mut ctx, hdc, 'A' as u32, GGO_METRICS, GM, 0, 0, 0),
            GDI_ERR
        );
        assert_eq!(
            GetGlyphOutlineW(&mut ctx, hdc, 'A' as u32, GGO_METRICS, GM, 0, 0, 0),
            GDI_ERR
        );
        assert_eq!(
            GetGlyphOutlineW(&mut ctx, HDC::null(), ' ' as u32, GGO_NATIVE, GM, 0, 0, MAT),
            GDI_ERR
        );

        assert_eq!(
            GetGlyphOutlineW(&mut ctx, hdc, ' ' as u32, GGO_NATIVE, GM, 0, 0, MAT),
            0
        );
        assert_eq!((gm(&ctx).0, gm(&ctx).1), (1, 1));
        assert_eq!(
            GetGlyphOutlineA(&mut ctx, hdc, 'A' as u32, GGO_NATIVE, GM, 4, BUF, MAT),
            GDI_ERR
        );

        for fmt in [
            GGO_METRICS,
            GGO_BITMAP,
            GGO_GRAY2_BITMAP,
            GGO_GRAY4_BITMAP,
            GGO_GRAY8_BITMAP,
        ] {
            for (size, buf) in [(0, 0), (0, BUF), (4, 0)] {
                guest::write_bytes(&mut ctx.memory, GM, &[0xab; 20]);
                let ret = GetGlyphOutlineW(&mut ctx, hdc, ' ' as u32, fmt, GM, size, buf, MAT);
                if fmt == GGO_METRICS {
                    assert_ne!(ret, GDI_ERR);
                } else {
                    assert_eq!(ret, 0, "format {fmt}");
                }
                assert_eq!((gm(&ctx).0, gm(&ctx).1), (1, 1), "format {fmt}");
            }
            guest::write_bytes(&mut ctx.memory, GM, &[0xab; 20]);
            let ret = GetGlyphOutlineW(&mut ctx, hdc, ' ' as u32, fmt, GM, 4, BUF, MAT);
            if fmt == GGO_METRICS {
                assert_ne!(ret, GDI_ERR);
                assert_eq!((gm(&ctx).0, gm(&ctx).1), (1, 1));
            } else {
                assert_eq!(ret, GDI_ERR, "format {fmt}");
                assert_eq!(guest::bytes(&ctx.memory, GM, 20).unwrap(), &[0xab; 20]);
            }
        }

        // 'A': the bitmaps' sizes follow the black box (rows padded to 4 bytes), the gray
        // levels top out at 4, 16 and 64.
        assert_eq!(
            GetGlyphOutlineW(&mut ctx, hdc, 'A' as u32, GGO_METRICS, GM, 0, 0, MAT),
            1
        );
        let (bx, by, ox, oy, inc) = gm(&ctx);
        assert!(
            bx > 30 && by > 40 && oy > 40 && ox > -4 && inc > 30,
            "{bx} {by} {ox} {oy} {inc}"
        );
        let mono = GetGlyphOutlineW(&mut ctx, hdc, 'A' as u32, GGO_BITMAP, GM, 0, 0, MAT);
        assert_eq!(mono, ((bx + 31) >> 5) * 4 * by);
        for (fmt, top) in [
            (GGO_GRAY2_BITMAP, 4u8),
            (GGO_GRAY4_BITMAP, 16),
            (GGO_GRAY8_BITMAP, 64),
        ] {
            let needed = GetGlyphOutlineW(&mut ctx, hdc, 'A' as u32, fmt, GM, 0, 0, MAT);
            assert_eq!(needed, ((bx + 3) & !3) * by);
            assert_eq!(
                GetGlyphOutlineW(&mut ctx, hdc, 'A' as u32, fmt, GM, needed - 1, BUF, MAT),
                GDI_ERR
            );
            assert_eq!(
                GetGlyphOutlineW(&mut ctx, hdc, 'A' as u32, fmt, GM, needed, BUF, MAT),
                needed
            );
            let bits = guest::bytes(&ctx.memory, BUF, needed as usize).unwrap();
            assert_eq!(bits.iter().max(), Some(&top));
        }

        // A glyph index past the font's glyphs fails; within it, as the character's.
        assert_eq!(
            GetGlyphOutlineW(
                &mut ctx,
                hdc,
                0xfffe,
                GGO_METRICS | GGO_GLYPH_INDEX,
                GM,
                0,
                0,
                MAT
            ),
            GDI_ERR
        );
        let n = put_w(&mut ctx, "A");
        assert_eq!(GetGlyphIndicesW(&mut ctx, hdc, STR, n, OUT, 0), 1);
        let gi = u16::from_le_bytes(
            guest::bytes(&ctx.memory, OUT, 2)
                .unwrap()
                .try_into()
                .unwrap(),
        );
        assert_ne!(gi, 0);
        let by_char = gm(&ctx);
        GetGlyphOutlineW(
            &mut ctx,
            hdc,
            gi as u32,
            GGO_METRICS | GGO_GLYPH_INDEX,
            GM,
            0,
            0,
            MAT,
        );
        assert_eq!(gm(&ctx), by_char);
    }

    /// GGO_NATIVE and GGO_BEZIER records: TTPOLYGONHEADERs (cb, TT_POLYGON_TYPE) each followed
    /// by TTPOLYCURVEs, lines and quadratic splines (native) or cubic ones in threes (bezier).
    /// Wine: freetype.c get_native_glyph_outline, get_bezier_glyph_outline.
    #[test]
    fn glyph_outline_records_as_wine() {
        let mut ctx = context();
        let hdc = glyph_dc(&mut ctx, "Tahoma", 72, 0, false);
        for (fmt, spline) in [
            (GGO_NATIVE, font::TT_PRIM_QSPLINE),
            (GGO_BEZIER, font::TT_PRIM_CSPLINE),
        ] {
            let needed = GetGlyphOutlineW(&mut ctx, hdc, 'O' as u32, fmt, GM, 0, 0, MAT);
            assert!(needed > 16 && needed < 0x3000, "{needed}");
            assert_eq!(
                GetGlyphOutlineW(&mut ctx, hdc, 'O' as u32, fmt, GM, needed, BUF, MAT),
                needed
            );
            let b = guest::bytes(&ctx.memory, BUF, needed as usize)
                .unwrap()
                .to_vec();
            let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
            let u16_at = |i: usize| u16::from_le_bytes(b[i..i + 2].try_into().unwrap());
            let (mut at, mut polygons, mut splines) = (0usize, 0, 0);
            while at < b.len() {
                let cb = u32_at(at) as usize;
                assert_eq!(u32_at(at + 4), 24, "TT_POLYGON_TYPE");
                let end = at + cb;
                let mut c = at + 16;
                while c < end {
                    let (kind, cpfx) = (u16_at(c), u16_at(c + 2) as usize);
                    assert!(kind == font::TT_PRIM_LINE || kind == spline, "{kind}");
                    if kind == font::TT_PRIM_CSPLINE {
                        assert_eq!(cpfx % 3, 0);
                    }
                    splines += (kind == spline) as u32;
                    c += 4 + cpfx * 8;
                }
                assert_eq!(c, end);
                at = end;
                polygons += 1;
            }
            assert_eq!(polygons, 2, "'O' is two contours");
            assert!(splines > 0);
        }
        // The pixel values: 'O' lies within its black box.
        GetGlyphOutlineW(&mut ctx, hdc, 'O' as u32, GGO_METRICS, GM, 0, 0, MAT);
        let (bx, _, ox, oy, _) = gm(&ctx);
        let start_x = i16::from_le_bytes(
            guest::bytes(&ctx.memory, BUF + 10, 2)
                .unwrap()
                .try_into()
                .unwrap(),
        );
        let start_y = i16::from_le_bytes(
            guest::bytes(&ctx.memory, BUF + 14, 2)
                .unwrap()
                .try_into()
                .unwrap(),
        );
        assert!(
            (ox..=ox + bx as i32).contains(&(start_x as i32)),
            "{start_x}"
        );
        assert!(start_y as i32 <= oy, "{start_y}");
    }

    /// Wine's gdi32 font.c test_GetCharABCWidths: System at lfHeight 20; NULL DCs and buffers
    /// fail; the A ranges are bytes; Tahoma's space is B 1; abcA and abcB are GetGlyphOutline's
    /// gmptGlyphOrigin.x and gmBlackBoxX at every width.
    #[test]
    fn abc_widths_as_wine() {
        let mut ctx = context();
        let hdc = glyph_dc(&mut ctx, "System", 20, 0, false);
        let n = put_w(&mut ctx, "i");
        assert_eq!(GetGlyphIndicesW(&mut ctx, hdc, STR, n, OUT, 0), 1);
        assert_eq!(
            guest::bytes(&ctx.memory, OUT, 2).unwrap(),
            &[b'i', 0],
            "a bitmap face's index is the byte"
        );
        assert!(!GetCharABCWidthsI(&mut ctx, HDC::null(), 0, 1, OUT, BUF));
        assert!(!GetCharABCWidthsI(&mut ctx, hdc, 0, 1, OUT, 0));
        assert!(GetCharABCWidthsI(&mut ctx, hdc, 0, 1, OUT, BUF));
        let by_index = abc(&ctx, BUF);
        assert!(!GetCharABCWidthsW(
            &mut ctx,
            HDC::null(),
            'a' as u32,
            'a' as u32,
            BUF
        ));
        assert!(!GetCharABCWidthsW(&mut ctx, hdc, 'a' as u32, 'a' as u32, 0));
        assert!(GetCharABCWidthsW(
            &mut ctx, hdc, 'i' as u32, 'i' as u32, BUF
        ));
        assert_eq!(abc(&ctx, BUF), by_index);
        assert!(!GetCharABCWidthsFloatW(
            &mut ctx,
            HDC::null(),
            'a' as u32,
            'a' as u32,
            BUF
        ));
        assert!(!GetCharABCWidthsFloatW(
            &mut ctx, hdc, 'a' as u32, 'a' as u32, 0
        ));
        assert!(GetCharABCWidthsFloatW(
            &mut ctx, hdc, 'a' as u32, 'a' as u32, BUF
        ));

        // ANSI_CHARSET's row of the ranges table.
        for (first, last, ok) in [
            (0xff, 0xff, true),
            (0x100, 0x100, false),
            (0xff, 0x100, false),
            (0x1ff, 0xff00, false),
            (0xffff, 0xffff, false),
            (0x10000, 0x10000, false),
            (0xffffffff, 0xffffffff, false),
            (0x00, 0xff, true),
        ] {
            assert_eq!(
                GetCharABCWidthsA(&mut ctx, hdc, first, last, BUF),
                ok,
                "{first:x}-{last:x}"
            );
            if ok {
                let full = abc(&ctx, BUF + (last - first) * 12);
                assert!(GetCharABCWidthsA(&mut ctx, hdc, last, last, OUT));
                assert_eq!(abc(&ctx, OUT), full);
            }
        }
        assert!(GetCharABCWidthsA(&mut ctx, hdc, 0x41, 0x41, OUT));
        assert!(GetCharABCWidthsA(&mut ctx, hdc, 0, 0x41, BUF));
        assert_eq!(abc(&ctx, BUF + 0x41 * 12), abc(&ctx, OUT));

        let hdc = glyph_dc(&mut ctx, "Tahoma", 200, 0, false);
        assert!(GetCharABCWidthsFloatW(
            &mut ctx, hdc, ' ' as u32, ' ' as u32, BUF
        ));
        let fb = f32::from_le_bytes(
            guest::bytes(&ctx.memory, BUF + 4, 4)
                .unwrap()
                .try_into()
                .unwrap(),
        );
        assert_eq!(fb, 1.0);
        assert!(GetCharABCWidthsW(
            &mut ctx, hdc, ' ' as u32, ' ' as u32, BUF
        ));
        assert_eq!(abc(&ctx, BUF).1, 1);

        for (face, code, italic) in [("Tahoma", 'a', false), ("Times New Roman", 'f', true)] {
            for width in [1, 7, 20, 41, 80] {
                let hdc = glyph_dc(&mut ctx, face, 20, width, italic);
                assert_ne!(
                    GetGlyphOutlineA(&mut ctx, hdc, code as u32, GGO_METRICS, GM, 0, 0, MAT),
                    0
                );
                assert!(GetCharABCWidthsA(
                    &mut ctx,
                    hdc,
                    code as u32,
                    code as u32,
                    BUF
                ));
                let (a, b, _) = abc(&ctx, BUF);
                let (bx, _, ox, _, _) = gm(&ctx);
                assert_eq!((a, b), (ox, bx), "{face} at width {width}");
            }
        }
    }

    /// GetCharWidthI is each glyph's A + B + C, GetCharWidth32's for the characters' glyphs;
    /// GetCharWidthFloat is the width / 16 (gdi32 font.c get_char_width_proc); GetGlyphIndices
    /// marks a missing glyph 0xffff with GGI_MARK_NONEXISTING_GLYPHS, else the default (0).
    #[test]
    fn char_widths_and_indices_as_wine() {
        let mut ctx = context();
        for face in ["Tahoma", "System", "MS Sans Serif"] {
            let hdc = glyph_dc(&mut ctx, face, 16, 0, false);
            let n = put_w(&mut ctx, "Wim");
            assert_eq!(GetGlyphIndicesW(&mut ctx, hdc, STR, n, OUT, 0), 3);
            assert!(GetCharWidthI(&mut ctx, hdc, 0, 3, OUT, BUF));
            let by_index = read_ints(&ctx.memory, BUF, 3);
            for (i, c) in "Wim".chars().enumerate() {
                assert!(GetCharWidth32W(&mut ctx, hdc, c as u32, c as u32, BUF));
                assert_eq!(read_ints(&ctx.memory, BUF, 1)[0], by_index[i], "{face} {c}");
                assert!(GetCharABCWidthsW(&mut ctx, hdc, c as u32, c as u32, BUF));
                let (a, b, cc) = abc(&ctx, BUF);
                assert_eq!(a + b as i32 + cc, by_index[i], "{face} {c} ABC");
                assert!(GetCharWidthFloatA(&mut ctx, hdc, c as u32, c as u32, BUF));
                let f = f32::from_le_bytes(
                    guest::bytes(&ctx.memory, BUF, 4)
                        .unwrap()
                        .try_into()
                        .unwrap(),
                );
                assert_eq!(f, by_index[i] as f32 / 16.0, "{face} {c} float");
            }
            assert!(!GetCharWidthI(&mut ctx, hdc, 0, 3, OUT, 0));
            assert!(!GetCharWidthFloatW(
                &mut ctx, hdc, 'b' as u32, 'a' as u32, BUF
            ));
        }

        let hdc = glyph_dc(&mut ctx, "Tahoma", 16, 0, false);
        let n = put_w(&mut ctx, "a\u{4e00}");
        assert_eq!(
            GetGlyphIndicesW(&mut ctx, hdc, STR, n, OUT, GGI_MARK_NONEXISTING_GLYPHS),
            2
        );
        let gi = guest::bytes(&ctx.memory, OUT, 4).unwrap().to_vec();
        assert_ne!(&gi[..2], &[0xff, 0xff]);
        assert_eq!(&gi[2..], &[0xff, 0xff]);
        assert_eq!(GetGlyphIndicesW(&mut ctx, hdc, STR, n, OUT, 0), 2);
        assert_eq!(guest::bytes(&ctx.memory, OUT + 2, 2).unwrap(), &[0, 0]);
        assert_eq!(
            GetGlyphIndicesW(&mut ctx, HDC::null(), STR, n, OUT, 0),
            GDI_ERR
        );
        guest::write_bytes(&mut ctx.memory, STR, b"a\x80");
        assert_eq!(GetGlyphIndicesA(&mut ctx, hdc, STR, 2, BUF, 0), 2);

        // A bitmap face: the bytes, missing characters its default character.
        let hdc = glyph_dc(&mut ctx, "MS Sans Serif", 13, 0, false);
        let n = put_w(&mut ctx, "a\u{20ac}\u{4e00}");
        assert_eq!(GetGlyphIndicesW(&mut ctx, hdc, STR, n, OUT, 0), 3);
        assert!(GetTextMetricsW(&mut ctx, hdc, BUF));
        let d = guest::bytes(&ctx.memory, BUF + 48, 2).unwrap();
        let default = u16::from_le_bytes([d[0], d[1]]);
        let gi = guest::bytes(&ctx.memory, OUT, 6).unwrap().to_vec();
        assert_eq!(gi, [b'a', 0, 0x80, 0, default as u8, (default >> 8) as u8]);
    }

    /// GetFontData: the whole file for table 0, a table's size without a buffer, a missing
    /// table GDI_ERROR. Wine: freetype.c freetype_get_font_data; gdi32 font.c reads tables as
    /// here (get_ttf_nametable_entry's MS_NAME_TAG: the size with no buffer, then all of it).
    #[test]
    fn font_data_as_wine() {
        let mut ctx = context();
        let hdc = glyph_dc(&mut ctx, "Tahoma", 16, 0, false);
        let whole = GetFontData(&mut ctx, hdc, 0, 0, 0, 0);
        assert!(whole > 10_000 && whole != GDI_ERR, "{whole}");
        assert_eq!(GetFontData(&mut ctx, hdc, 0, 0, BUF, 4), 4);
        assert_eq!(guest::bytes(&ctx.memory, BUF, 4).unwrap(), &[0, 1, 0, 0]);
        let name = u32::from_le_bytes(*b"name");
        let size = GetFontData(&mut ctx, hdc, name, 0, 0, 0);
        assert!(size > 6 && size < whole, "{size}");
        assert_eq!(GetFontData(&mut ctx, hdc, name, 0, BUF, 2), 2);
        assert_eq!(GetFontData(&mut ctx, hdc, name, 0, BUF, 0), size);
        assert!(size < 0x4000);
        assert_eq!(GetFontData(&mut ctx, hdc, name, 0, BUF, size), size);
        assert_eq!(
            GetFontData(&mut ctx, hdc, u32::from_le_bytes(*b"zzzz"), 0, 0, 0),
            GDI_ERR
        );
        assert_eq!(GetFontData(&mut ctx, hdc, 0, whole, BUF, 4), GDI_ERR);
        assert_eq!(GetFontData(&mut ctx, HDC::null(), 0, 0, 0, 0), GDI_ERR);
        let hdc = glyph_dc(&mut ctx, "MS Sans Serif", 13, 0, false);
        assert_eq!(GetFontData(&mut ctx, hdc, 0, 0, 0, 0), GDI_ERR);
    }

    /// Wine's gdi32 font.c test_GetKerningPairs: a buffer with a count of 0 is
    /// ERROR_INVALID_PARAMETER; Arial's pairs at its heights (Liberation Sans here: its kern
    /// table is Arial's metric-compatible one) and the A pairs as bytes.
    #[test]
    fn kerning_pairs_as_wine() {
        let mut ctx = context();
        let hdc = glyph_dc(&mut ctx, "Arial", -34, 0, false);
        crate::kernel32::set_last_error(0xdead_beef);
        assert_eq!(GetKerningPairsW(&mut ctx, hdc, 0, BUF), 0);
        assert_eq!(
            crate::kernel32::GetLastError(&mut ctx),
            ERROR_INVALID_PARAMETER
        );
        assert_eq!(GetKerningPairsA(&mut ctx, hdc, 0, BUF), 0);
        assert_eq!(GetKerningPairsW(&mut ctx, HDC::null(), 0, 0), 0);
        let pairs = |ctx: &mut Context, hdc: HDC, ansi: bool| -> Vec<(u16, u16, i32)> {
            let get = if ansi {
                GetKerningPairsA
            } else {
                GetKerningPairsW
            };
            let n = get(ctx, hdc, 0, 0).min(0x3000 / 8);
            assert_eq!(get(ctx, hdc, n, BUF), n);
            (0..n)
                .map(|i| {
                    let b = guest::bytes(&ctx.memory, BUF + i * 8, 8).unwrap();
                    (
                        u16::from_le_bytes([b[0], b[1]]),
                        u16::from_le_bytes([b[2], b[3]]),
                        i32::from_le_bytes([b[4], b[5], b[6], b[7]]),
                    )
                })
                .collect()
        };
        const PAIRS: [(u16, u16); 26] = [
            (32, 65),
            (32, 84),
            (32, 89),
            (49, 49),
            (65, 32),
            (65, 84),
            (65, 86),
            (65, 87),
            (65, 89),
            (65, 118),
            (65, 119),
            (65, 121),
            (70, 44),
            (70, 46),
            (70, 65),
            (76, 32),
            (76, 84),
            (76, 86),
            (76, 87),
            (76, 89),
            (915, 912),
            (915, 913),
            (910, 912),
            (910, 913),
            (933, 970),
            (933, 972),
        ];
        for (height, amounts) in [
            (
                12,
                [
                    -1, 0, 0, -1, -1, -1, -1, 0, -1, 0, 0, 0, -1, -1, -1, 0, -1, -1, -1, -1, 1, -1,
                    1, -1, 1, -1,
                ],
            ),
            (
                -34,
                [
                    -2, -1, -1, -3, -2, -3, -3, -1, -3, -1, -1, -1, -4, -4, -2, -1, -3, -3, -3, -3,
                    3, -3, 3, -3, 2, -3,
                ],
            ),
            (
                120,
                [
                    -6, -2, -2, -8, -6, -8, -8, -4, -8, -2, -2, -2, -12, -12, -6, -4, -8, -8, -8,
                    -8, 9, -10, 9, -8, 6, -10,
                ],
            ),
        ] {
            let hdc = glyph_dc(&mut ctx, "Arial", height, 0, false);
            let w = pairs(&mut ctx, hdc, false);
            let a = pairs(&mut ctx, hdc, true);
            assert!(a.len() < w.len());
            for ((first, second), k) in PAIRS.iter().zip(amounts) {
                let find = |v: &[(u16, u16, i32)]| {
                    v.iter()
                        .find(|p| (p.0, p.1) == (*first, *second))
                        .map(|p| p.2)
                };
                assert_eq!(find(&w), Some(k), "{height}: {first} {second}");
                // The A pairs: only those whose characters are in code page 1252.
                assert_eq!(
                    find(&a),
                    (*first < 0x100).then_some(k),
                    "{height} A: {first} {second}"
                );
            }
        }
        let hdc = glyph_dc(&mut ctx, "MS Sans Serif", 13, 0, false);
        assert_eq!(
            GetKerningPairsW(&mut ctx, hdc, 0, 0),
            0,
            "a bitmap face has none"
        );
    }

    /// Wine's gdi32 font.c test_GetCharacterPlacement (a new memory DC's System font): the
    /// glyphs and caret positions, nGlyphs; a count of 0 fails touching nothing; without
    /// results, and with GCP_REORDER, the same size.
    #[test]
    fn character_placement_as_wine() {
        let mut ctx = context();
        font::use_wine_fonts();
        let hdc = gdi32::lock().new_memory_dc(dib(32, 4, 4, false));
        const RES: u32 = 0x3800;
        const POS: u32 = 0x3900;
        let results = |ctx: &mut Context| {
            // lStructSize, lpCaretPos = POS, lpGlyphs = BUF, nGlyphs = 20.
            let fields: [u32; 9] = [36, 0, 0, 0, POS, 0, BUF, 20, 0];
            let r: Vec<u8> = fields.iter().flat_map(|v| v.to_le_bytes()).collect();
            guest::write_bytes(&mut ctx.memory, RES, &r);
            ctx.memory.write::<i32>(POS, -1);
            guest::write_bytes(&mut ctx.memory, BUF, &[b'!', 0]);
        };
        guest::write_bytes(&mut ctx.memory, STR, b"Wine Test");
        let n_glyphs = |ctx: &Context| read_ints(&ctx.memory, RES + 28, 1)[0];
        let first = |ctx: &Context| guest::bytes(&ctx.memory, BUF, 2).unwrap().to_vec();

        results(&mut ctx);
        let size = GetCharacterPlacementA(&mut ctx, hdc, STR, 9, 0, RES, 0);
        assert_ne!(size, 0);
        assert_eq!(n_glyphs(&ctx), 9);
        assert_eq!(first(&ctx), [b'W', 0]);
        assert_eq!(read_ints(&ctx.memory, POS, 1)[0], 0);

        results(&mut ctx);
        assert_eq!(GetCharacterPlacementA(&mut ctx, hdc, STR, 0, 0, RES, 0), 0);
        assert_eq!(n_glyphs(&ctx), 20);
        assert_eq!(first(&ctx), [b'!', 0]);
        assert_eq!(read_ints(&ctx.memory, POS, 1)[0], -1);

        assert_eq!(GetCharacterPlacementA(&mut ctx, hdc, STR, 9, 0, 0, 0), size);
        assert_eq!(
            GetCharacterPlacementA(&mut ctx, hdc, STR, 9, 1024, 0, GCP_REORDER),
            size
        );
        results(&mut ctx);
        assert_eq!(
            GetCharacterPlacementA(&mut ctx, hdc, STR, 9, 1024, RES, GCP_REORDER),
            size
        );
        assert_eq!(n_glyphs(&ctx), 9);
        assert_eq!(first(&ctx), [b'W', 0]);

        // The size is GetTextExtentPoint32's (Wine: gdi32/text.c GetCharacterPlacementW), so
        // the DC's character extra and justification count.
        SetTextCharacterExtra(&mut ctx, hdc, 2);
        SetTextJustification(&mut ctx, hdc, 3, 1);
        assert!(GetTextExtentPoint32A(&mut ctx, hdc, STR, 9, OUT));
        let ext = read_ints(&ctx.memory, OUT, 2);
        let size = GetCharacterPlacementA(&mut ctx, hdc, STR, 9, 0, 0, 0);
        assert_eq!((size & 0xffff, size >> 16), (ext[0] as u32, ext[1] as u32));
    }

    /// A fresh directory made the current one (C:\\ to kernel32), holding copies of the named
    /// fonts from Wine's dlls/gdi32/tests; for a test in its own process.
    fn own_font_root(fonts: &[&str]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("theseus-fontroot-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let tests = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../wine/wine-12.0-rc1/dlls/gdi32/tests/"
        );
        for f in fonts {
            std::fs::copy(format!("{tests}{f}"), root.join(f)).unwrap();
        }
        std::env::set_current_dir(&root).unwrap();
        root
    }

    /// Wine's gdi32 font.c test_AddFontMemResource (bad arguments are ERROR_INVALID_PARAMETER;
    /// wine_test.ttf adds one face, enumerated as Wine does) and test_long_names
    /// (AddFontResourceExA by path; the family's name is its first 31 characters;
    /// RemoveFontResourceExA by the same path, once).
    #[test]
    fn font_resources_as_wine() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::font_resources_as_wine"),
            || {
                // C:\ is a fresh directory holding copies of Wine's test fonts: a path can't climb
                // above C:\ (as on Windows), so the fonts are reached inside it.
                own_font_root(&["wine_longname.ttf"]);
                let mut ctx = context();
                font::use_wine_fonts();
                let tests = concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../wine/wine-12.0-rc1/dlls/gdi32/tests/"
                );
                for (ptr, size, count) in [(0, 0, 0), (0, 10, 0), (0, 0, OUT), (0, 10, OUT)] {
                    crate::kernel32::set_last_error(0xdead_beef);
                    assert_eq!(AddFontMemResourceEx(&mut ctx, ptr, size, 0, count), 0);
                    assert_eq!(
                        crate::kernel32::GetLastError(&mut ctx),
                        ERROR_INVALID_PARAMETER
                    );
                }
                let data = std::fs::read(format!("{tests}wine_test.ttf")).unwrap();
                guest::write_bytes(&mut ctx.memory, BUF, &data);
                ctx.memory.write::<u32>(OUT, 0xdead_beef);
                crate::kernel32::set_last_error(0xdead_beef);
                assert_eq!(
                    AddFontMemResourceEx(&mut ctx, BUF, 10, 0, OUT),
                    0,
                    "10 bytes aren't a font"
                );
                assert_eq!(crate::kernel32::GetLastError(&mut ctx), 0xdead_beef);
                assert_eq!(read_ints(&ctx.memory, OUT, 1)[0] as u32, 0xdead_beef);
                let h = AddFontMemResourceEx(&mut ctx, BUF, data.len() as u32, 0, OUT);
                assert_ne!(h, 0);
                assert_eq!(read_ints(&ctx.memory, OUT, 1)[0], 1);
                assert!(
                    families().iter().any(|(n, _)| n == "wine_test"),
                    "enumerated (todo_wine)"
                );
                let hdc = glyph_dc(&mut ctx, "wine_test", 20, 0, false);
                assert_eq!(GetTextFaceA(&mut ctx, hdc, 32, OUT), 9);
                assert_eq!(guest::bytes(&ctx.memory, OUT, 10).unwrap(), b"wine_test\0");
                assert!(RemoveFontMemResourceEx(&mut ctx, h));

                // A relative path, from the current directory (C:\\).
                let path = b"wine_longname.ttf\0";
                guest::write_bytes(&mut ctx.memory, STR, path);
                assert_eq!(
                    AddFontResourceExA(&mut ctx, STR, 0x10 /* FR_PRIVATE */, 0),
                    1
                );
                let names: Vec<String> = families().into_iter().map(|(n, _)| n).collect();
                assert!(
                    names.iter().any(|n| n == "wine_3_this_is_a_very_long_name"),
                    "{names:?}"
                );
                let hdc = glyph_dc(&mut ctx, "wine_3_this_is_a_very_long_name", 20, 0, false);
                assert_eq!(GetTextFaceA(&mut ctx, hdc, 32, OUT), 31);
                assert!(RemoveFontResourceExA(&mut ctx, STR, 0x10, 0));
                assert!(!RemoveFontResourceExA(&mut ctx, STR, 0x10, 0));
                assert!(!families().iter().any(|(n, _)| n.starts_with("wine_3")));
                guest::write_bytes(&mut ctx.memory, STR, b"no_such_font.ttf\0");
                assert_eq!(AddFontResourceA(&mut ctx, STR), 0);
            },
        );
    }

    /// Wine's gdi32 font.c test_text_metrics' NEWTEXTMETRIC checks: tmHeight is
    /// MulDiv(32, ntmCellHeight, ntmSizeEM) and the rest MulDiv(tmHeight, value, cell height),
    /// rounded (Arial: 2288 / 2048 at 32 is 36, not 35).
    #[test]
    fn enum_ntm_scaling_as_wine() {
        font::use_wine_fonts();
        let mul_div = |a: i64, b: i64, c: i64| ((a * b + c / 2) / c) as i32;
        for family in ["Arial", "Marlett", "Tahoma"] {
            let (_, faces) = families().into_iter().find(|(n, _)| n == family).unwrap();
            let e = enum_entry(family, faces[0], None, 0, None);
            let (cell, em) = (e.cell_height as i64, e.size_em as i64);
            let height = mul_div(32, cell, em);
            assert_eq!(e.tm.height, height, "{family} tmHeight");
            let m = font::metrics(faces[0]);
            assert_eq!(
                e.tm.ave_char_width,
                mul_div(height as i64, e.avg_width as i64, cell),
                "{family} avg"
            );
            assert_eq!(
                e.tm.ascent,
                mul_div(height as i64, m.win_ascent, cell),
                "{family} ascent"
            );
            assert_eq!(
                e.tm.internal_leading,
                mul_div(height as i64, cell - em, cell),
                "{family} leading"
            );
        }
    }

    /// Wine's gdi32 font.c test_TranslateCharsetInfo (every code page and charset: only the
    /// table's, with its values) and test_GetFontUnicodeRanges; GetTextCharsetInfo's charset
    /// and Tahoma's FONTSIGNATURE (its OS/2 ranges, as get_fontsig).
    #[test]
    fn charsets_and_ranges_as_wine() {
        let mut ctx = context();
        let tests: [(u32, u32, u32); 17] = [
            (0, 1252, 1),
            (238, 1250, 2),
            (204, 1251, 4),
            (161, 1253, 8),
            (162, 1254, 0x10),
            (177, 1255, 0x20),
            (178, 1256, 0x40),
            (186, 1257, 0x80),
            (163, 1258, 0x100),
            (222, 874, 0x10000),
            (128, 932, 0x20000),
            (134, 936, 0x40000),
            (129, 949, 0x80000),
            (136, 950, 0x100000),
            (130, 1361, 0x200000),
            (254, 65001, 0x04000000),
            (2, 42, 0x80000000),
        ];
        let csi = |ctx: &Context| {
            read_ints(&ctx.memory, OUT, 8)
                .iter()
                .map(|&v| v as u32)
                .collect::<Vec<_>>()
        };
        for cp in 0..65536u32 {
            let ok = TranslateCharsetInfo(&mut ctx, cp, OUT, 2);
            let want = tests.iter().find(|t| t.1 == cp);
            assert_eq!(ok, want.is_some(), "code page {cp}");
            if let Some(&(cs, acp, csb)) = want {
                assert_eq!(csi(&ctx), [cs, acp, 0, 0, 0, 0, csb, 0]);
            }
        }
        for cs in 0..256u32 {
            let ok = TranslateCharsetInfo(&mut ctx, cs, OUT, 1);
            let want = tests.iter().find(|t| t.0 == cs);
            assert_eq!(ok, want.is_some(), "charset {cs}");
            if let Some(&(c, acp, csb)) = want {
                assert_eq!(csi(&ctx), [c, acp, 0, 0, 0, 0, csb, 0]);
            }
        }
        ctx.memory.write::<u32>(BUF, 0x8);
        assert!(TranslateCharsetInfo(&mut ctx, BUF, OUT, 3));
        assert_eq!(csi(&ctx)[0], 161);
        assert!(!TranslateCharsetInfo(&mut ctx, 0, OUT, 4));

        assert_eq!(GetFontUnicodeRanges(&mut ctx, HDC::null(), 0), 0);
        assert_eq!(GetTextCharset(&mut ctx, HDC::null()), 1, "DEFAULT_CHARSET");
        for face in ["Arial", "Tahoma"] {
            let hdc = glyph_dc(&mut ctx, face, 16, 0, false);
            let size = GetFontUnicodeRanges(&mut ctx, hdc, 0);
            assert!(size > 16 && size < 0x3000, "{face} {size}");
            assert_eq!(GetFontUnicodeRanges(&mut ctx, hdc, BUF), size);
            let gs = read_ints(&ctx.memory, BUF, 4);
            assert_eq!((gs[0] as u32, gs[3] as u32), (size, (size - 16) / 4));
            assert_ne!(gs[3], 0, "{face}: ranges");
            assert_eq!(GetTextCharsetInfo(&mut ctx, hdc, OUT, 0), 0, "ANSI_CHARSET");
            assert_ne!(
                read_ints(&ctx.memory, OUT + 16, 1)[0] & 1,
                0,
                "{face}: FS_LATIN1"
            );
        }
    }

    /// GetTextExtentExPointI over GetGlyphIndices' indices measures as the characters do: Wine
    /// computes both from the same glyph metrics (font.c get_char_positions and
    /// get_char_positions_indices); a negative count fails (NtGdiGetTextExtentExW).
    #[test]
    fn text_extent_by_index_as_wine() {
        let mut ctx = context();
        for face in ["Tahoma", "System"] {
            let hdc = glyph_dc(&mut ctx, face, 16, 0, false);
            let n = put_w(&mut ctx, "Wine test");
            assert!(GetTextExtentPoint32W(&mut ctx, hdc, STR, n, OUT));
            let by_char = read_ints(&ctx.memory, OUT, 2);
            assert_eq!(GetGlyphIndicesW(&mut ctx, hdc, STR, n, BUF, 0), n as u32);
            assert!(GetTextExtentPointI(&mut ctx, hdc, BUF, n, OUT));
            assert_eq!(read_ints(&ctx.memory, OUT, 2), by_char, "{face}");
            assert!(!GetTextExtentExPointI(&mut ctx, hdc, BUF, -1, 0, 0, 0, OUT));
        }
    }

    /// Wine's gdi32 font.c test_font_weight: wine_heavy (usWeightClass 700, no bold style
    /// flag) enumerates as NTM_REGULAR with tmWeight 700, and a FW_BOLD request isn't
    /// emboldened (the same tmMaxCharWidth as FW_REGULAR's): Wine goes by the style flag for
    /// NTM_BOLD and by the weight for synthesised bold.
    #[test]
    fn font_weight_as_wine() {
        crate::test_util::in_own_process(concat!(module_path!(), "::font_weight_as_wine"), || {
            // C:\ is a fresh directory holding copies of Wine's test fonts: a path can't climb
            // above C:\ (as on Windows), so the fonts are reached inside it.
            own_font_root(&["wine_heavy.ttf"]);
            let mut ctx = context();
            font::use_wine_fonts();
            let path = b"wine_heavy.ttf\0";
            guest::write_bytes(&mut ctx.memory, STR, path);
            assert_eq!(AddFontResourceExA(&mut ctx, STR, 0, 0), 1);
            let (_, faces) = families()
                .into_iter()
                .find(|(n, _)| n == "wine_heavy")
                .unwrap();
            let e = enum_entry("wine_heavy", faces[0], None, 0, None);
            assert_eq!(e.ntm_flags & (NTM_REGULAR | NTM_BOLD), NTM_REGULAR);
            assert_eq!(e.tm.weight, 700);
            let max_width = |ctx: &mut Context, weight: i32| {
                let name: Vec<u16> = "wine_heavy".encode_utf16().collect();
                guest::write_bytes(
                    &mut ctx.memory,
                    LF,
                    &logfont_w([90, 0, 0, 0, weight], [0, 0, 0, 1, 0, 0, 0, 0], &name),
                );
                let hdc = gdi32::lock().new_memory_dc(dib(32, 4, 4, false));
                let f = CreateFontIndirectW(ctx, LF);
                gdi32::SelectObject(ctx, hdc, f);
                assert!(GetTextMetricsW(ctx, hdc, OUT));
                read_ints(&ctx.memory, OUT, 7)[6]
            };
            assert_eq!(max_width(&mut ctx, 400), max_width(&mut ctx, 700));
            assert!(RemoveFontResourceExA(&mut ctx, STR, 0, 0));
        });
    }

    /// Wine's gdi32 font.c test_SetTextJustification (MM_TEXT part): breaks share the extra
    /// pixels, the remainder one each; SetTextCharacterExtra adds after every character;
    /// GetTextExtentExPointI's justification goes by the break character's glyph; an empty
    /// string is 0 x 0.
    #[test]
    fn text_justification_as_wine() {
        let mut ctx = context();
        let hdc = glyph_dc(&mut ctx, "Times New Roman", 20, 0, false);
        let size = |ctx: &mut Context, s: &[u8]| {
            guest::write_bytes(&mut ctx.memory, STR, s);
            assert!(GetTextExtentPoint32A(ctx, hdc, STR, s.len() as i32, OUT));
            read_ints(&ctx.memory, OUT, 2)
        };
        guest::write_bytes(&mut ctx.memory, STR, b"A ");
        assert_eq!(GetGlyphIndicesA(&mut ctx, hdc, STR, 2, BUF, 0), 2);
        assert!(SetTextJustification(&mut ctx, hdc, 0, 0));
        let expect = size(&mut ctx, b" ")[0];
        assert_eq!(size(&mut ctx, b"   ")[0], 3 * expect);
        SetTextJustification(&mut ctx, hdc, 4, 1);
        assert_eq!(size(&mut ctx, b" ")[0], expect + 4);
        SetTextJustification(&mut ctx, hdc, 9, 2);
        assert_eq!(size(&mut ctx, b"  ")[0], 2 * expect + 9);
        SetTextJustification(&mut ctx, hdc, 7, 3);
        assert_eq!(size(&mut ctx, b"   ")[0], 3 * expect + 7);
        assert_eq!(SetTextCharacterExtra(&mut ctx, hdc, 2), 0);
        assert_eq!(size(&mut ctx, b"   ")[0], 3 * (expect + 2) + 7);
        SetTextJustification(&mut ctx, hdc, 0, 0);
        assert_eq!(SetTextCharacterExtra(&mut ctx, hdc, 0), 2);
        guest::write_bytes(&mut ctx.memory, OUT, &[0xd2; 8]);
        assert!(GetTextExtentPoint32A(&mut ctx, hdc, STR, 0, OUT));
        assert_eq!(read_ints(&ctx.memory, OUT, 2), [0, 0]);
        assert!(GetTextExtentExPointI(&mut ctx, hdc, BUF, 2, -1, 0, 0, OUT));
        let expect_i = read_ints(&ctx.memory, OUT, 1)[0];
        SetTextJustification(&mut ctx, hdc, 5, 1);
        assert!(GetTextExtentExPointI(&mut ctx, hdc, BUF, 2, -1, 0, 0, OUT));
        assert_eq!(read_ints(&ctx.memory, OUT, 1)[0], expect_i + 5);
        SetTextJustification(&mut ctx, hdc, 0, 0);
        let a = size(&mut ctx, b"A")[0];
        for i in 0..10 {
            SetTextCharacterExtra(&mut ctx, hdc, i);
            assert_eq!(size(&mut ctx, b"A")[0], a + i);
            assert!(GetTextExtentExPointI(&mut ctx, hdc, BUF, 1, -1, 0, 0, OUT));
            let one = read_ints(&ctx.memory, OUT, 1)[0];
            SetTextCharacterExtra(&mut ctx, hdc, 0);
            assert!(GetTextExtentExPointI(&mut ctx, hdc, BUF, 1, -1, 0, 0, OUT));
            assert_eq!(one, read_ints(&ctx.memory, OUT, 1)[0] + i);
        }
        assert_eq!(
            SetTextCharacterExtra(&mut ctx, HDC::null(), 1),
            0x8000_0000u32 as i32
        );
        assert_eq!(
            GetTextCharacterExtra(&mut ctx, HDC::null()),
            0x8000_0000u32 as i32
        );
        assert!(!SetTextJustification(&mut ctx, HDC::null(), 1, 1));
    }

    /// Wine's gdi32 font.c test_CreateScalableFontResource (on wine_vdmx.ttf, a family no other
    /// test adds): an existing .fot is ERROR_FILE_EXISTS, a missing font file or none
    /// ERROR_INVALID_PARAMETER; the .fot adds and removes its TrueType file, FR_PRIVATE as it
    /// was added, once for each add; a hidden .fot's file is added FR_PRIVATE.
    #[test]
    fn scalable_font_resource_as_wine() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::scalable_font_resource_as_wine"),
            || {
                let mut ctx = context();
                font::use_wine_fonts();
                // C:\\ is a fresh directory (a path can't climb above C:\\, as on Windows); the font
                // goes in its "fonts" directory.
                let root = own_font_root(&[]);
                let dir = root.join("fonts");
                std::fs::create_dir_all(&dir).unwrap();
                let tests = concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../../wine/wine-12.0-rc1/dlls/gdi32/tests/"
                );
                std::fs::copy(format!("{tests}wine_vdmx.ttf"), dir.join("wine_vdmx.ttf")).unwrap();
                // DOS paths to `dir`, relative to the current directory (C:\\).
                let dos = |name: &str| format!("fonts\\{name}");
                let (fot, ttf, dpath) = (
                    dos("x.fot"),
                    dos("wine_vdmx.ttf"),
                    dos("").trim_end_matches('\\').to_string(),
                );
                const FOT: u32 = 0x5000;
                const TTF: u32 = 0x5400;
                const DIR: u32 = 0x5800;
                const NAME: u32 = 0x5c00;
                for (at, v) in [(FOT, &fot), (TTF, &ttf), (DIR, &dpath)] {
                    guest::write_bytes(&mut ctx.memory, at, format!("{v}\0").as_bytes());
                }
                let installed = || families().iter().any(|(n, _)| n == "wine_vdmx");
                std::fs::write(dir.join("x.fot"), b"").unwrap();
                for (file, path) in [(TTF, 0), (TTF, NAME)] {
                    guest::write_bytes(&mut ctx.memory, NAME, b"\0");
                    crate::kernel32::set_last_error(0xdead_beef);
                    assert!(!CreateScalableFontResourceA(&mut ctx, 0, FOT, file, path));
                    assert_eq!(crate::kernel32::GetLastError(&mut ctx), ERROR_FILE_EXISTS);
                }
                guest::write_bytes(&mut ctx.memory, NAME, b"wine_vdmx.ttf\0");
                crate::kernel32::set_last_error(0xdead_beef);
                assert!(!CreateScalableFontResourceA(&mut ctx, 0, FOT, NAME, DIR));
                assert_eq!(crate::kernel32::GetLastError(&mut ctx), ERROR_FILE_EXISTS);
                guest::write_bytes(&mut ctx.memory, NAME, b"random file name\0");
                crate::kernel32::set_last_error(0xdead_beef);
                assert!(!CreateScalableFontResourceA(&mut ctx, 0, FOT, NAME, DIR));
                assert_eq!(
                    crate::kernel32::GetLastError(&mut ctx),
                    ERROR_INVALID_PARAMETER
                );
                crate::kernel32::set_last_error(0xdead_beef);
                assert!(!CreateScalableFontResourceA(&mut ctx, 0, FOT, 0, TTF));
                assert_eq!(
                    crate::kernel32::GetLastError(&mut ctx),
                    ERROR_INVALID_PARAMETER
                );
                std::fs::remove_file(dir.join("x.fot")).unwrap();
                assert!(!RemoveFontResourceExA(&mut ctx, FOT, 0, 0));

                // A public .fot.
                assert!(CreateScalableFontResourceA(&mut ctx, 0, FOT, TTF, 0));
                assert!(!installed());
                assert_ne!(AddFontResourceExA(&mut ctx, FOT, 0, 0), 0);
                assert!(installed());
                assert!(
                    !RemoveFontResourceExA(&mut ctx, FOT, FR_PRIVATE, 0),
                    "not matching flags"
                );
                assert!(RemoveFontResourceExA(&mut ctx, FOT, 0, 0));
                assert!(!installed());
                assert!(!RemoveFontResourceExA(&mut ctx, FOT, 0, 0));
                for _ in 0..5 {
                    assert_ne!(AddFontResourceExA(&mut ctx, FOT, 0, 0), 0);
                }
                for _ in 0..5 {
                    assert!(RemoveFontResourceExA(&mut ctx, FOT, 0, 0));
                }
                assert!(!RemoveFontResourceExA(&mut ctx, FOT, 0, 0));
                std::fs::remove_file(dir.join("x.fot")).unwrap();

                // A hidden one: its file is added FR_PRIVATE (and enumerated, as in Wine: todo_wine).
                assert!(CreateScalableFontResourceA(&mut ctx, 1, FOT, TTF, 0));
                assert_ne!(AddFontResourceExA(&mut ctx, FOT, 0, 0), 0);
                assert!(RemoveFontResourceExA(&mut ctx, FOT, FR_PRIVATE, 0));
                assert!(!installed());
                assert!(!RemoveFontResourceExA(&mut ctx, FOT, 0, 0));
                std::fs::remove_dir_all(&dir).unwrap();
            },
        );
    }
}
