// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The font metric formulas after Wine's freetype.c and font.c. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/freetype.c:
//   Copyright 2001 Huw D M Davies for CodeWeavers.
//   Copyright 2006 Dmitry Timoshkov for CodeWeavers.
// Wine 12.0-rc1 dlls/win32u/font.c:
//   Copyright 1993 Alexandre Julliard
//   Copyright 2002,2003 Shachar Shemesh
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! Fonts: the faces we provide, matching a LOGFONT to one, its text metrics and glyphs.
//!
//! Design: deusex-web plans/GDI_FONTS.md. Wine's win32u/font.c chooses faces and
//! win32u/freetype.c measures and renders them through FreeType; we read the TrueType tables with
//! ttf-parser and rasterise outlines with ab_glyph_rasterizer, porting freetype.c's formulas
//! (cited at each).
//!
//! The font files are files of the program's tree, `C:\windows\Fonts` (where Wine keeps its own):
//! read through the host file system the first time a font using them is realised, so on the web
//! the page fetches a face only when a game first matches it. FACES lists them, so matching and
//! enumeration read no file.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// FF_* (the high nibble of lfPitchAndFamily / tmPitchAndFamily).
pub const FF_DONTCARE: u8 = 0x00;
pub const FF_ROMAN: u8 = 0x10;
pub const FF_SWISS: u8 = 0x20;
pub const FF_MODERN: u8 = 0x30;
pub const FF_SCRIPT: u8 = 0x40;
pub const FF_DECORATIVE: u8 = 0x50;
pub const FIXED_PITCH: u8 = 1;
pub const VARIABLE_PITCH: u8 = 2;
pub const ANSI_CHARSET: u8 = 0;
pub const DEFAULT_CHARSET: u8 = 1;
pub const SYMBOL_CHARSET: u8 = 2;
pub const OEM_CHARSET: u8 = 255;
pub const OUT_TT_ONLY_PRECIS: u8 = 7;
pub const FW_NORMAL: u16 = 400;
pub const FW_SEMIBOLD: u16 = 600;
pub const FW_BOLD: u16 = 700;

/// A face we provide: its file in `C:\windows\Fonts`, and what matching needs to know of it.
#[derive(Debug)]
pub struct Face {
    pub family: &'static str,
    pub file: &'static str,
    pub weight: u16,
    pub italic: bool,
    /// FreeType's FT_STYLE_FLAG_BOLD (OS/2 fsSelection's bold bit, else head's macStyle; a
    /// bitmap face's weight over FW_NORMAL): what Wine's NTM_BOLD, matching and synthesised
    /// bold go by, not usWeightClass. Wine: dlls/win32u/freetype.c get_ntm_flags.
    pub bold: bool,
    /// Fixed pitch (every advance the same).
    pub fixed: bool,
    /// FF_* of its family.
    pub family_kind: u8,
    /// A symbol font (SYMBOL_CHARSET only).
    pub symbol: bool,
    /// Bundled by Wine (preloaded on the web), else fetched when first matched.
    pub wine: bool,
}

const fn face(
    family: &'static str,
    file: &'static str,
    weight: u16,
    italic: bool,
    fixed: bool,
    family_kind: u8,
    symbol: bool,
    wine: bool,
) -> Face {
    Face {
        family,
        file,
        weight,
        italic,
        // Every face in FACES: its style flag agrees with this (faces_table_matches_files).
        bold: weight >= FW_BOLD,
        fixed,
        family_kind,
        symbol,
        wine,
    }
}

/// The faces: Wine's own fonts (LGPL 2.1, Wine's fonts/), and Liberation (SIL OFL 1.1), Wine's
/// stand-ins for Arial, Times New Roman and Courier New (win32u/font.c default_serif_list,
/// default_fixed_list, default_sans_list). Checked against the files by fonts_table_matches_files.
pub static FACES: &[Face] = &[
    face(
        "Tahoma",
        "tahoma.ttf",
        400,
        false,
        false,
        FF_SWISS,
        false,
        true,
    ),
    face(
        "Tahoma",
        "tahomabd.ttf",
        700,
        false,
        false,
        FF_SWISS,
        false,
        true,
    ),
    face(
        "MS Sans Serif",
        "ms_sans_serif.ttf",
        400,
        false,
        false,
        FF_SWISS,
        false,
        true,
    ),
    face(
        "System",
        "system.ttf",
        700,
        false,
        false,
        FF_SWISS,
        false,
        true,
    ),
    face(
        "Courier",
        "courier.ttf",
        400,
        false,
        true,
        FF_MODERN,
        false,
        true,
    ),
    face(
        "Fixedsys",
        "fixedsys.ttf",
        400,
        false,
        true,
        FF_MODERN,
        false,
        true,
    ),
    face(
        "Small Fonts",
        "small_fonts.ttf",
        400,
        false,
        false,
        FF_SWISS,
        false,
        true,
    ),
    face(
        "Marlett",
        "marlett.ttf",
        500,
        false,
        false,
        FF_DONTCARE,
        true,
        true,
    ),
    face(
        "Symbol",
        "symbol.ttf",
        400,
        false,
        false,
        FF_DECORATIVE,
        true,
        true,
    ),
    face(
        "Wingdings",
        "wingding.ttf",
        400,
        false,
        false,
        FF_DECORATIVE,
        true,
        true,
    ),
    face(
        "Webdings",
        "webdings.ttf",
        500,
        false,
        false,
        FF_DECORATIVE,
        true,
        true,
    ),
    face(
        "Liberation Sans",
        "LiberationSans-Regular.ttf",
        400,
        false,
        false,
        FF_SWISS,
        false,
        false,
    ),
    face(
        "Liberation Sans",
        "LiberationSans-Bold.ttf",
        700,
        false,
        false,
        FF_SWISS,
        false,
        false,
    ),
    face(
        "Liberation Sans",
        "LiberationSans-Italic.ttf",
        400,
        true,
        false,
        FF_SWISS,
        false,
        false,
    ),
    face(
        "Liberation Sans",
        "LiberationSans-BoldItalic.ttf",
        700,
        true,
        false,
        FF_SWISS,
        false,
        false,
    ),
    face(
        "Liberation Serif",
        "LiberationSerif-Regular.ttf",
        400,
        false,
        false,
        FF_ROMAN,
        false,
        false,
    ),
    face(
        "Liberation Serif",
        "LiberationSerif-Bold.ttf",
        700,
        false,
        false,
        FF_ROMAN,
        false,
        false,
    ),
    face(
        "Liberation Serif",
        "LiberationSerif-Italic.ttf",
        400,
        true,
        false,
        FF_ROMAN,
        false,
        false,
    ),
    face(
        "Liberation Serif",
        "LiberationSerif-BoldItalic.ttf",
        700,
        true,
        false,
        FF_ROMAN,
        false,
        false,
    ),
    face(
        "Liberation Mono",
        "LiberationMono-Regular.ttf",
        400,
        false,
        true,
        FF_MODERN,
        false,
        false,
    ),
    face(
        "Liberation Mono",
        "LiberationMono-Bold.ttf",
        700,
        false,
        true,
        FF_MODERN,
        false,
        false,
    ),
    face(
        "Liberation Mono",
        "LiberationMono-Italic.ttf",
        400,
        true,
        true,
        FF_MODERN,
        false,
        false,
    ),
    face(
        "Liberation Mono",
        "LiberationMono-BoldItalic.ttf",
        700,
        true,
        true,
        FF_MODERN,
        false,
        false,
    ),
];

/// The fallback face (FACES' first).
static TAHOMA: Face = face(
    "Tahoma",
    "tahoma.ttf",
    400,
    false,
    false,
    FF_SWISS,
    false,
    true,
);

// provenance: wine-data loader/wine.inf.in FontSubstitutes; dlls/win32u/font.c default font replacement lists (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Face names that stand for another (Wine's FontSubstitutes, loader/wine.inf.in, for code page
/// 1252, and its font replacements: the faces Windows has that we don't are Liberation's, as in
/// win32u/font.c's default lists). Compared without case.
static SUBSTITUTES: &[(&str, &str)] = &[
    ("Arial", "Liberation Sans"),
    ("Helvetica", "Liberation Sans"),
    ("Times New Roman", "Liberation Serif"),
    ("Times", "Liberation Serif"),
    ("Courier New", "Liberation Mono"),
    ("Helv", "MS Sans Serif"),
    ("MS Shell Dlg", "Tahoma"),
    ("MS Shell Dlg 2", "Tahoma"),
];

/// A face name's substitute (FontSubstitutes), if it has one.
pub fn substitute(name: &str) -> Option<&'static str> {
    SUBSTITUTES
        .iter()
        .find(|(from, _)| eq_nocase(from, name))
        .map(|&(_, to)| to)
}

/// The faces Wine registers under Windows' names (win32u/font.c load_font_list_from_cache's
/// replacements, FontReplacements): GetTextFace reports the name asked for.
static REPLACED: &[&str] = &["Arial", "Times New Roman", "Courier New"];

/// The face name GetTextFace reports for a realised LOGFONT: Windows' name for a replaced face,
/// else the family matched. Wine: font.c get_gdi_font_name.
pub fn reported_name(lf: &LogFont, face: &Face) -> String {
    let asked = lf.face_name.trim();
    // Only while its stand-in is the face: Arial asked for with SYMBOL_CHARSET is Symbol, and
    // reports Symbol (issue 1696).
    if let Some(r) = REPLACED.iter().find(|r| eq_nocase(r, asked))
        && substitute(asked).is_some_and(|to| eq_nocase(to, face.family))
    {
        return r.to_string();
    }
    // A FontSubstitutes name (MS Shell Dlg, Helv...) is reported as the LOGFONT has it
    // (Wine: font.c select_font's font->use_logfont_name = substituted; get_gdi_font_name).
    // (Only when the substitute's family was the one found: Wine clears `substituted` when it
    // falls back to find_any_face.)
    if substitute(asked).is_some_and(|to| eq_nocase(to, face.family)) {
        return lf.face_name.clone();
    }
    face.family.to_string()
}

/// A family with no face of ours: the substitute named here, logged (faked!) once per name.
/// Windows' other core fonts by kind; anything else goes by pitch and family (find_face).
static NEAREST: &[(&str, &str)] = &[
    ("Verdana", "Liberation Sans"),
    ("Trebuchet MS", "Liberation Sans"),
    ("Arial Black", "Liberation Sans"),
    ("Impact", "Liberation Sans"),
    ("Georgia", "Liberation Serif"),
    ("Book Antiqua", "Liberation Serif"),
    ("Lucida Console", "Liberation Mono"),
    ("Terminal", "Fixedsys"),
];

/// The LOGFONT fields matching and realising use (the face name as text).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogFont {
    pub height: i32,
    pub width: i32,
    pub escapement: i32,
    pub orientation: i32,
    pub weight: i32,
    pub italic: u8,
    pub underline: u8,
    pub strike_out: u8,
    pub charset: u8,
    pub out_precision: u8,
    pub clip_precision: u8,
    pub quality: u8,
    pub pitch_and_family: u8,
    pub face_name: String,
}

fn eq_nocase(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The face a LOGFONT gets, and whether bold or italic must be simulated.
/// Wine: dlls/win32u/font.c find_matching_face (substitutes, then the family by name, then by
/// charset and pitch and family; bold and italic synthesised when the family lacks them).
pub fn find_face(lf: &LogFont) -> (&'static Face, bool, bool) {
    // Wine: font.c find_best_matching_face and create_gdi_font: bold is a weight over 550.
    let want_bold = lf.weight > 550;
    let want_italic = lf.italic != 0;
    let mut name = lf.face_name.trim();
    if let Some(&(_, to)) = SUBSTITUTES.iter().find(|(from, _)| eq_nocase(from, name)) {
        name = to;
    }
    // OUT_TT_ONLY_PRECIS: no bitmap faces (Wine: font.c font_SelectFont's can_use_bitmap and
    // can_select_face); the bitmap-only families then match as if unknown.
    // A SYMBOL_CHARSET request takes only a symbol face (FS_SYMBOL): a named family without one
    // (Arial) matches as if unknown, which falls to Symbol below (Wine: font.c can_select_face,
    // fs.fsCsb[0] & face->fs.fsCsb[0]; gdi32 font.c test_font_charset, issue 1696). Other
    // charsets still keep the named family: we don't check their code page bits here.
    let can_use_bitmap = lf.out_precision != OUT_TT_ONLY_PRECIS;
    let faces = all_faces();
    let family = |name: &str| {
        let name = name.to_string();
        faces.clone().into_iter().filter(move |f| {
            eq_nocase(f.family, &name)
                && (can_use_bitmap || !is_bitmap(f))
                && (lf.charset != SYMBOL_CHARSET || f.symbol)
        })
    };
    let named = family(name).next().is_some();
    if !named && !name.is_empty() {
        if let Some(&(_, to)) = NEAREST.iter().find(|(from, _)| eq_nocase(from, name)) {
            crate::faked::faked!(
                "gdi32",
                "a font face we don't have: its nearest free family instead (Verdana, Georgia...)"
            );
            name = to;
        }
    }
    let name = if family(name).next().is_some() {
        name
    } else if lf.charset == SYMBOL_CHARSET {
        "Symbol"
    } else if lf.pitch_and_family & 3 == FIXED_PITCH || lf.pitch_and_family & 0xf0 == FF_MODERN {
        "Liberation Mono"
    } else if lf.pitch_and_family & 0xf0 == FF_ROMAN {
        "Liberation Serif"
    } else {
        // Wine: font.c, a name it doesn't know (or none) with default pitch and family is the
        // default sans face, Arial's stand-in.
        "Liberation Sans"
    };
    // The face closest in boldness and slant by their style flags, ties going to the first in
    // the family's style order (regular, bold, italic, bold italic); what it lacks is
    // simulated. Wine: font.c find_best_matching_face (score (italic ^ it) + (bold ^ bd)),
    // style_order, create_gdi_font (fake_bold: no NTM_BOLD and a weight under 550).
    let best = family(name)
        .min_by_key(|f| {
            let score =
                ((f.bold != want_bold) as u32).saturating_add((f.italic != want_italic) as u32);
            let order = (f.bold as u32) | ((f.italic as u32) << 1);
            (score, order)
        })
        .unwrap_or(&TAHOMA);
    let fake_bold = want_bold && !best.bold && best.weight < 550;
    let fake_italic = want_italic && !best.italic;
    (best, fake_bold, fake_italic)
}

// --- faces a program adds (AddFontResource) -------------------------------------------------

/// A face AddFontResource(Ex) or AddFontMemResourceEx added: the Face (leaked: a program adds
/// a handful, and a font realised from one may outlive its removal), its metrics read from
/// the file, the path it was added by (RemoveFontResource's key), whether it was added
/// FR_PRIVATE (a removal must say the same), and how many times it was added. Every one is
/// enumerated: Wine doesn't act on FR_NOT_ENUM.
/// Wine: dlls/win32u/freetype.c freetype_add_font, AddFaceToList; font.c
/// insert_face_in_family_list (the same file again: refcount + 1), remove_font (the flags'
/// low word must match: ADDFONT_ADD_TO_CACHE is set without FR_PRIVATE).
struct AddedFace {
    face: &'static Face,
    metrics: Metrics,
    path: String,
    private: bool,
    refcount: u32,
    /// A bitmap face's sizes (a .fon's FNT fonts), in height order; empty for an outline face.
    strikes: &'static [Strike],
    /// Raw OpenType VDMX table bytes if the font carries one (used for vertical metrics).
    vdmx: Option<Arc<Vec<u8>>>,
}

static ADDED: Mutex<Vec<AddedFace>> = Mutex::new(Vec::new());

/// A number for an added face's file key, never reused (issue 1012: the list's length was
/// used, which repeats after RemoveFontResource, so a re-added file's key named the removed
/// one's cached data).
fn next_added_key() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn added() -> std::sync::MutexGuard<'static, Vec<AddedFace>> {
    ADDED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Every face fonts are matched against: ours, then those the program added.
pub fn all_faces() -> Vec<&'static Face> {
    FACES.iter().chain(added().iter().map(|a| a.face)).collect()
}

/// A name record's text (Windows platform, Unicode BMP), English (US) preferred. Wine:
/// freetype.c get_face_name (the system language, then English).
fn face_name(f: &ttf_parser::Face, id: u16) -> Option<String> {
    let names: Vec<_> = f
        .names()
        .into_iter()
        .filter(|n| n.name_id == id && n.is_unicode())
        .collect();
    names
        .iter()
        .find(|n| n.language_id == 0x409)
        .or_else(|| names.first())
        .and_then(|n| n.to_string())
}

/// A face's TrueType metrics, as FreeType reads them (head, hhea, OS/2), for faces outside
/// METRICS. None without the tables.
fn read_metrics(f: &ttf_parser::Face) -> Option<Metrics> {
    let raw = f.raw_face();
    let table = |t: &[u8; 4]| raw.table(ttf_parser::Tag::from_bytes(t));
    let be = |t: &[u8], o: usize| -> Option<u16> {
        let b = t.get(o..o.checked_add(2)?)?;
        Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
    };
    let s = |t: &[u8], o: usize| be(t, o).map(|v| v as i16 as i64);
    let (head, hhea, os2) = (table(b"head")?, table(b"hhea")?, table(b"OS/2")?);
    Some(Metrics {
        upem: be(head, 18)? as i64,
        win_ascent: be(os2, 74)? as i64,
        win_descent: s(os2, 76)?.saturating_abs(),
        hhea_ascent: s(hhea, 4)?,
        hhea_descent: s(hhea, 6)?,
        line_gap: s(hhea, 8)?,
        avg_width: s(os2, 2)?,
        x_min: s(head, 36)?,
        x_max: s(head, 40)?,
        first_char: be(os2, 64)? as u32,
        last_char: be(os2, 66)? as u32,
    })
}

/// A face's FF_* from OS/2's PANOSE, and whether it's fixed pitch. Wine: freetype.c
/// freetype_set_outline_text_metrics (tmPitchAndFamily: "Yes TPMF_FIXED_PITCH is correct").
fn pitch_and_family(f: &ttf_parser::Face) -> (bool, u8) {
    let os2 = f.raw_face().table(ttf_parser::Tag::from_bytes(b"OS/2"));
    let panose = |i: usize| {
        os2.and_then(|t| t.get(32usize.saturating_add(i)).copied())
            .unwrap_or(0)
    };
    let version = os2
        .and_then(|t| Some(u16::from_be_bytes([*t.first()?, *t.get(1)?])))
        .unwrap_or(0xffff);
    const PAN_PROP_MONOSPACED: u8 = 9;
    let variable = !f.is_monospaced() && (version == 0xffff || panose(3) != PAN_PROP_MONOSPACED);
    let kind = match panose(0) {
        3 => FF_SCRIPT,     // PAN_FAMILY_SCRIPT
        4 => FF_DECORATIVE, // PAN_FAMILY_DECORATIVE
        _ if !variable || panose(3) == PAN_PROP_MONOSPACED => FF_MODERN,
        _ => match panose(1) {
            2..=10 => FF_ROMAN,  // the cove, square, thin, bone, exaggerated, triangle serifs
            11..=15 => FF_SWISS, // the sans serifs, flared and rounded
            _ => FF_DONTCARE,
        },
    };
    (!variable, kind)
}

/// Add the faces of the font file `data`, read from `path`; the number added (0: not a font
/// we can read). A collection's first face only. Wine: freetype.c freetype_add_font,
/// AddFontToList (every face of a collection; a .fon's bitmap faces).
pub fn add_font_file(path: &str, data: Vec<u8>, private: bool) -> u32 {
    {
        // The same file again: its faces' reference counts go up, and the count is the faces
        // it added the first time (Wine: each FNT of a .fon is a face; issue 1010: a .fon's
        // name-weight-slant groups were counted instead, 1 where the first add said 3).
        let mut list = added();
        let mut n = 0u32;
        for a in list
            .iter_mut()
            .filter(|a| a.path.eq_ignore_ascii_case(path))
        {
            a.refcount = a.refcount.saturating_add(1);
            let faces = u32::try_from(a.strikes.len()).unwrap_or(u32::MAX).max(1);
            n = n.saturating_add(faces);
        }
        if n != 0 {
            return n;
        }
    }
    let Ok(f) = ttf_parser::Face::parse(&data, 0) else {
        return add_fon_file(path, &data, private);
    };
    if ttf_parser::fonts_in_collection(&data).is_some_and(|n| n > 1) {
        crate::faked::faked!(
            "gdi32",
            "AddFontResource of a font collection: its first face only"
        );
    }
    // Wine keeps a family's name in WCHAR[LF_FACESIZE] (font.c create_family: lstrcpynW).
    let family = face_name(&f, 1).map(|n| n.chars().take(31).collect::<String>());
    let (Some(family), Some(metrics)) = (family, read_metrics(&f)) else {
        log::warn!("gdi32: AddFontResource {path}: no family name or metrics");
        return 0;
    };
    let (fixed, family_kind) = pitch_and_family(&f);
    let symbol = f.tables().cmap.is_some_and(|c| {
        c.subtables
            .into_iter()
            .any(|s| s.platform_id == ttf_parser::PlatformId::Windows && s.encoding_id == 0)
    });
    let vdmx = f
        .raw_face()
        .table(ttf_parser::Tag::from_bytes(b"VDMX"))
        .map(|b| Arc::new(b.to_vec()));
    let mut list = added();
    let file: &'static str =
        Box::leak(format!("<added {}>{path}", next_added_key()).into_boxed_str());
    let face: &'static Face = Box::leak(Box::new(Face {
        family: Box::leak(family.into_boxed_str()),
        file,
        weight: f.weight().to_number(),
        italic: f.is_italic(),
        bold: style_bold(&f),
        fixed,
        family_kind,
        symbol,
        wine: false,
    }));
    FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(file, Some(Arc::new(data)));
    list.push(AddedFace {
        face,
        metrics,
        path: path.to_string(),
        private,
        refcount: 1,
        strikes: &[],
        vdmx,
    });
    1
}

/// Add a .fon's (or .fnt's) raster fonts: a face for each name, weight and slant, with its
/// sizes as strikes. Wine (FreeType's winfnt) makes each FNT a face of its own, and matches
/// a size among a family's bitmap faces as select_strike does among strikes. The number of
/// FNT fonts added. Wine: freetype.c freetype_add_font, get_ntm_flags (a weight over
/// FW_NORMAL is NTM_BOLD), freetype_set_bitmap_text_metrics.
fn add_fon_file(path: &str, data: &[u8], private: bool) -> u32 {
    let fonts = super::fon::parse(data);
    if fonts.is_empty() {
        crate::faked::faked!(
            "gdi32",
            "AddFontResource of a file that is neither a TrueType/OpenType font nor a raster .fon/.fnt: not added"
        );
        return 0;
    }
    let mut keys: Vec<(String, u16, u8)> = Vec::new();
    for f in &fonts {
        let k = (f.face.clone(), f.strike.weight, f.strike.italic);
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    let mut added_count = 0u32;
    for (name, weight, italic) in keys {
        let mut group: Vec<&super::fon::Fnt> = fonts
            .iter()
            .filter(|f| f.face == name && f.strike.weight == weight && f.strike.italic == italic)
            .collect();
        group.sort_by_key(|f| f.strike.height);
        group.dedup_by_key(|f| f.strike.height);
        if group.iter().any(|f| f.strike.charset != ANSI_CHARSET) {
            crate::faked::faked!(
                "gdi32",
                "a .fon in a charset other than ANSI: its bytes mapped through code page 1252"
            );
        }
        let ttf = super::fon::build_ttf(&group);
        if ttf_parser::Face::parse(&ttf, 0).is_err() {
            log::warn!("gdi32: AddFontResource {path}: {name}'s rebuilt strikes don't parse");
            continue;
        }
        let strikes: &'static [Strike] = Box::leak(
            group
                .iter()
                .map(|f| f.strike)
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let first = group.first().map(|f| f.strike);
        let pitch = first.map_or(0, |s| s.pitch_and_family);
        let mut list = added();
        let file: &'static str =
            Box::leak(format!("<added {}>{path}", next_added_key()).into_boxed_str());
        let face: &'static Face = Box::leak(Box::new(Face {
            family: Box::leak(name.into_boxed_str()),
            file,
            weight,
            italic: italic != 0,
            bold: weight > FW_NORMAL,
            fixed: pitch & 1 == 0,
            family_kind: pitch & 0xf0,
            symbol: first.is_some_and(|s| s.charset == SYMBOL_CHARSET),
            wine: false,
        }));
        FILES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_or_insert_with(HashMap::new)
            .insert(file, Some(Arc::new(ttf)));
        let height = first.map_or(1, |s| s.height as i64);
        list.push(AddedFace {
            face,
            metrics: Metrics {
                upem: height.max(1),
                ..Default::default()
            },
            path: path.to_string(),
            private,
            refcount: 1,
            strikes,
            vdmx: None,
        });
        added_count = added_count.saturating_add(group.len() as u32);
    }
    added_count
}

/// NtGdiMakeFontDir's FONTDIR (251 bytes) for a TrueType file, CreateScalableFontResource's
/// FONTDIR resource: the font realised at lfHeight 100, its TEXTMETRIC in the FNT header's
/// fields, dfType 0x4003 (0x80 more when hidden), then the family, face and style names.
/// None for a file that isn't a TrueType font (a .fon). Wine: dlls/win32u/font.c
/// NtGdiMakeFontDir.
pub fn font_dir(data: &[u8], hidden: bool) -> Option<Vec<u8>> {
    let f = ttf_parser::Face::parse(data, 0).ok()?;
    let m = read_metrics(&f)?;
    let (fixed, family_kind) = pitch_and_family(&f);
    // A face of its own (leaked, as added faces are; CreateScalableFontResource is rare) whose
    // file is these bytes.
    let file: &'static str = Box::leak(format!("<fontdir {:p}>", data.as_ptr()).into_boxed_str());
    let face: &'static Face = Box::leak(Box::new(Face {
        family: "",
        file,
        weight: f.weight().to_number(),
        italic: f.is_italic(),
        bold: style_bold(&f),
        fixed,
        family_kind,
        symbol: false,
        wine: false,
    }));
    FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(file, Some(Arc::new(data.to_vec())));
    let lf = LogFont {
        height: 100,
        ..Default::default()
    };
    let tm = Realized::with_face(&lf, face, false, false, m).tm;
    if let Some(files) = FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_mut()
    {
        files.remove(file);
    }
    let mut d = vec![0u8; 251];
    let put = |d: &mut Vec<u8>, at: usize, v: &[u8]| {
        for (o, b) in d.iter_mut().skip(at).zip(v) {
            *o = *b;
        }
    };
    let w16 = |v: i32| (v as u16).to_le_bytes();
    put(&mut d, 0, &1u16.to_le_bytes()); // num_of_resources
    put(&mut d, 4, &0x200u16.to_le_bytes()); // dfVersion
    put(&mut d, 6, &149u32.to_le_bytes()); // dfSize: offsetof(szFaceName[LF_FACESIZE - 1])
    put(&mut d, 10, b"Wine fontdir");
    put(
        &mut d,
        70,
        &(0x4003u16 | if hidden { 0x80 } else { 0 }).to_le_bytes(),
    );
    put(&mut d, 72, &w16(m.upem as i32)); // dfPoints: otmEMSquare
    put(&mut d, 74, &72u16.to_le_bytes());
    put(&mut d, 76, &72u16.to_le_bytes());
    put(&mut d, 78, &w16(tm.ascent));
    put(&mut d, 80, &w16(tm.internal_leading));
    put(&mut d, 82, &w16(tm.external_leading));
    put(&mut d, 84, &[tm.italic, tm.underlined, tm.struck_out]);
    put(&mut d, 87, &w16(tm.weight));
    put(&mut d, 89, &[tm.charset]);
    put(&mut d, 92, &w16(tm.height));
    put(&mut d, 94, &[tm.pitch_and_family]);
    put(&mut d, 95, &w16(tm.ave_char_width));
    put(&mut d, 97, &w16(tm.max_char_width));
    put(
        &mut d,
        99,
        &[
            tm.first_char as u8,
            tm.last_char as u8,
            tm.default_char as u8,
            tm.break_char as u8,
        ],
    );
    put(&mut d, 109, &118u32.to_le_bytes()); // dfFace
    let mut names = Vec::new();
    for id in [1, 4, 2] {
        let n = face_name(&f, id).unwrap_or_default();
        names.extend(
            n.chars()
                .map(|c| ansi_byte(c as u32).unwrap_or(b'?' as u32) as u8)
                .take(31),
        );
        names.push(0);
    }
    put(&mut d, 118, &names);
    Some(d)
}

/// Release the faces added from `path` (compared without case) with the same FR_PRIVATE: each
/// is gone when its count reaches 0. Whether there were any. Wine: font.c remove_font,
/// release_face. Fonts already realised from them keep their file.
pub fn remove_font_file(path: &str, private: bool) -> bool {
    let mut list = added();
    let mut matched = false;
    for a in list
        .iter_mut()
        .filter(|a| a.path.eq_ignore_ascii_case(path) && a.private == private)
    {
        a.refcount = a.refcount.saturating_sub(1);
        matched = true;
    }
    // A face gone for good takes its file's bytes with it (realised fonts hold their own Arc;
    // the review of issue 1012: every add/remove/re-add kept another copy).
    let gone: Vec<&'static str> = list
        .iter()
        .filter(|a| a.refcount == 0)
        .map(|a| a.face.file)
        .collect();
    list.retain(|a| a.refcount != 0);
    drop(list);
    if let Some(files) = FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_mut()
    {
        for f in gone {
            files.remove(f);
        }
    }
    matched
}

// --- font files ------------------------------------------------------------------------------

/// The fonts directory as a DOS path (resolved like any of the program's paths).
const FONTS_DIR: &str = "C:\\windows\\Fonts";

static FILES: Mutex<Option<HashMap<&'static str, Option<Arc<Vec<u8>>>>>> = Mutex::new(None);

/// Whether `file`'s bytes are held (tests: a removed face's are dropped).
#[cfg(test)]
pub(crate) fn file_cached(file: &str) -> bool {
    FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|f| f.contains_key(file))
}

#[cfg(test)]
pub(crate) static TEST_FONTS_DIR: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

/// THESEUS_FONTS: the one directory holding the fonts every program shares (natively; on the
/// web the page's file index maps C:\\windows\\Fonts to the site's one copy). A program's own
/// C:\\windows\\Fonts\\<file> wins when it has one.
pub const FONTS_ENV: &str = "THESEUS_FONTS";

/// Where a face's file is read from: the program's tree if it's there, else THESEUS_FONTS's.
fn shared_font_path(in_tree: std::path::PathBuf, file: &str) -> std::path::PathBuf {
    if host::fs::exists(&in_tree) {
        return in_tree;
    }
    match envvar::var_os(FONTS_ENV) {
        Some(dir) => std::path::Path::new(&dir).join(file),
        None => in_tree,
    }
}

/// A face's file, read once (None if it isn't there: logged once).
pub fn font_file(face: &Face) -> Option<Arc<Vec<u8>>> {
    let mut files = FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let files = files.get_or_insert_with(HashMap::new);
    if let Some(f) = files.get(face.file) {
        return f.clone();
    }
    let in_tree = crate::kernel32::resolve_real(&format!("{FONTS_DIR}\\{}", face.file));
    #[cfg(test)]
    let in_tree = TEST_FONTS_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .map(|dir| dir.join(face.file))
        .find(|p| p.exists())
        .unwrap_or(in_tree);
    let path = shared_font_path(in_tree, face.file);
    let data = match host::fs::read(&path) {
        Ok(d) if ttf_parser::Face::parse(&d, 0).is_ok() => Some(Arc::new(d)),
        Ok(_) => {
            log::error!(
                "gdi32: font file {} isn't a font we can read",
                path.display()
            );
            None
        }
        Err(e) => {
            log::error!("gdi32: font file {}: {e}", path.display());
            crate::faked::faked!(
                "gdi32",
                "a font whose file isn't in C:\\windows\\Fonts: its metrics, average widths, no glyphs drawn"
            );
            None
        }
    };
    files.insert(face.file, data.clone());
    data
}

// --- metrics ---------------------------------------------------------------------------------

/// FreeType's FT_MulDiv: a * b / c rounded to nearest.
fn mul_div(a: i64, b: i64, c: i64) -> i64 {
    if c == 0 {
        return 0;
    }
    let n = a.saturating_mul(b);
    let half = c.saturating_abs() >> 1;
    if (n < 0) != (c < 0) {
        n.saturating_sub(half).checked_div(c).unwrap_or(0)
    } else {
        n.saturating_add(half).checked_div(c).unwrap_or(0)
    }
}

/// FreeType's FT_MulFix: a * b / 65536 rounded to nearest.
fn mul_fix(a: i64, b: i64) -> i64 {
    mul_div(a, b, 0x10000)
}

/// TEXTMETRICW's fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TextMetric {
    pub height: i32,
    pub ascent: i32,
    pub descent: i32,
    pub internal_leading: i32,
    pub external_leading: i32,
    pub ave_char_width: i32,
    pub max_char_width: i32,
    pub weight: i32,
    pub overhang: i32,
    pub digitized_aspect_x: i32,
    pub digitized_aspect_y: i32,
    pub first_char: u16,
    pub last_char: u16,
    pub default_char: u16,
    pub break_char: u16,
    pub italic: u8,
    pub underlined: u8,
    pub struck_out: u8,
    pub pitch_and_family: u8,
    pub charset: u8,
    /// ANSI tmLastChar (TEXTMETRICA): for symbol fonts, min(usLastChar - usFirstChar + 0x20, 0xff).
    pub ansi_last_char: u8,
}

/// A LOGFONT realised: its face, size and metrics (what a DC with the font selected measures
/// and draws with).
pub struct Realized {
    pub face: &'static Face,
    data: std::sync::OnceLock<Option<Arc<Vec<u8>>>>,
    /// The charset this font realized with (text.rs realized_charset), worked out on first use:
    /// the A text functions ask for it on every call (issue 1671).
    pub(crate) charset: std::sync::OnceLock<u32>,
    pub lf: LogFont,
    pub ppem: i64,
    pub units_per_em: i64,
    /// em_scale: ppem / units_per_em, 16.16.
    em_scale: i64,
    /// Horizontal scale from lfWidth (1.0: none).
    pub x_scale: f32,
    pub fake_bold: bool,
    pub fake_italic: bool,
    /// A bitmap-only face's strike and its integer vertical scale (select_strike); None for an
    /// outline face.
    pub bitmap: Option<(&'static Strike, i32)>,
    pub tm: TextMetric,
}

// provenance-begin: wine-data/fact Wine fonts/ (tahoma.ttf etc., LGPL) and Liberation (OFL) font files (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The font-unit values TEXTMETRIC is made from, per face file (head, hhea and OS/2), so
/// metrics, matching and enumeration read no font file: units per em, usWinAscent,
/// |usWinDescent|, hhea ascender, descender and line gap, xAvgCharWidth, the bounding box's
/// xMin and xMax, usFirstCharIndex and usLastCharIndex. Checked against the files by
/// fonts_table_matches_files (Liberation 2.1.5).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Metrics {
    pub upem: i64,
    pub win_ascent: i64,
    pub win_descent: i64,
    pub hhea_ascent: i64,
    pub hhea_descent: i64,
    pub line_gap: i64,
    pub avg_width: i64,
    pub x_min: i64,
    pub x_max: i64,
    pub first_char: u32,
    pub last_char: u32,
}

#[allow(clippy::too_many_arguments)]
const fn m(
    file: &'static str,
    upem: i64,
    win_ascent: i64,
    win_descent: i64,
    hhea_ascent: i64,
    hhea_descent: i64,
    line_gap: i64,
    avg_width: i64,
    x_min: i64,
    x_max: i64,
    first_char: u32,
    last_char: u32,
) -> (&'static str, Metrics) {
    (
        file,
        Metrics {
            upem,
            win_ascent,
            win_descent,
            hhea_ascent,
            hhea_descent,
            line_gap,
            avg_width,
            x_min,
            x_max,
            first_char,
            last_char,
        },
    )
}

static METRICS: &[(&str, Metrics)] = &[
    m(
        "tahoma.ttf",
        2048,
        2049,
        423,
        2049,
        -423,
        0,
        910,
        -210,
        2754,
        0x20,
        0xfefc,
    ),
    m(
        "tahomabd.ttf",
        2048,
        2049,
        423,
        2049,
        -423,
        0,
        1036,
        -171,
        3377,
        0x20,
        0xfefc,
    ),
    m(
        "ms_sans_serif.ttf",
        2048,
        1733,
        315,
        1733,
        -315,
        0,
        611,
        68,
        612,
        0xffff,
        0x0,
    ),
    m(
        "system.ttf",
        2048,
        1664,
        384,
        1664,
        -384,
        11520,
        832,
        68,
        612,
        0xffff,
        0x0,
    ),
    m(
        "courier.ttf",
        2048,
        1733,
        315,
        1733,
        -315,
        158,
        1260,
        68,
        612,
        0xffff,
        0x0,
    ),
    m(
        "fixedsys.ttf",
        2048,
        1638,
        410,
        1638,
        -410,
        0,
        1092,
        68,
        612,
        0xffff,
        0x0,
    ),
    m(
        "small_fonts.ttf",
        2048,
        1676,
        372,
        1676,
        -372,
        16756,
        749,
        68,
        612,
        0xffff,
        0x0,
    ),
    m(
        "marlett.ttf",
        2048,
        2048,
        2,
        2048,
        -2,
        0,
        2019,
        0,
        2048,
        0xf020,
        0xf079,
    ),
    m(
        "symbol.ttf",
        2048,
        2059,
        450,
        2059,
        -450,
        0,
        974,
        -100,
        2280,
        0xf020,
        0xf0ff,
    ),
    m(
        "wingding.ttf",
        2048,
        1837,
        357,
        1837,
        -357,
        0,
        1681,
        0,
        2021,
        0xf020,
        0xf0fe,
    ),
    m(
        "webdings.ttf",
        2048,
        1732,
        0,
        1732,
        0,
        0,
        1920,
        0,
        1664,
        0xf020,
        0xf036,
    ),
    m(
        "LiberationSans-Regular.ttf",
        2048,
        1854,
        434,
        1854,
        -434,
        67,
        1187,
        -1114,
        2666,
        0x20,
        0xfffc,
    ),
    m(
        "LiberationSans-Bold.ttf",
        2048,
        1854,
        434,
        1854,
        -434,
        67,
        1248,
        -987,
        2671,
        0x20,
        0xfffc,
    ),
    m(
        "LiberationSans-Italic.ttf",
        2048,
        1854,
        434,
        1854,
        -434,
        67,
        1185,
        -1360,
        2787,
        0x20,
        0xfffc,
    ),
    m(
        "LiberationSans-BoldItalic.ttf",
        2048,
        1854,
        434,
        1854,
        -434,
        67,
        1249,
        -977,
        2780,
        0x20,
        0xfffc,
    ),
    m(
        "LiberationSerif-Regular.ttf",
        2048,
        1825,
        443,
        1825,
        -443,
        87,
        1124,
        -1114,
        2618,
        0x20,
        0xfffc,
    ),
    m(
        "LiberationSerif-Bold.ttf",
        2048,
        1825,
        443,
        1825,
        -443,
        87,
        1180,
        -1114,
        2753,
        0x20,
        0xfffc,
    ),
    m(
        "LiberationSerif-Italic.ttf",
        2048,
        1825,
        443,
        1825,
        -443,
        87,
        1098,
        -1114,
        2635,
        0x20,
        0xfffc,
    ),
    m(
        "LiberationSerif-BoldItalic.ttf",
        2048,
        1825,
        443,
        1825,
        -443,
        87,
        1141,
        -1114,
        2678,
        0x20,
        0xfffc,
    ),
    m(
        "LiberationMono-Regular.ttf",
        2048,
        1705,
        615,
        1705,
        -615,
        0,
        1229,
        -987,
        1521,
        0x20,
        0xfe23,
    ),
    m(
        "LiberationMono-Bold.ttf",
        2048,
        1705,
        615,
        1705,
        -615,
        0,
        1229,
        -987,
        1427,
        0x20,
        0xfe23,
    ),
    m(
        "LiberationMono-Italic.ttf",
        2048,
        1705,
        615,
        1705,
        -615,
        0,
        1229,
        -987,
        1687,
        0x20,
        0xfe23,
    ),
    m(
        "LiberationMono-BoldItalic.ttf",
        2048,
        1705,
        615,
        1705,
        -615,
        0,
        1229,
        -987,
        1620,
        0x20,
        0xfe23,
    ),
];

/// A face's metrics (METRICS; every face has a row, see faces_have_metrics).
pub fn metrics(face: &Face) -> Metrics {
    METRICS
        .iter()
        .find(|(f, _)| *f == face.file)
        .map(|(_, m)| *m)
        .or_else(|| {
            added()
                .iter()
                .find(|a| a.face.file == face.file)
                .map(|a| a.metrics)
        })
        .unwrap_or(Metrics {
            upem: 2048,
            ..Default::default()
        })
}
// provenance-end

// provenance-begin: wine-data fonts/Makefile.in sfnt2fon invocations; Wine's .fon strike headers (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// A bitmap-only face's size, as the FNT header Wine builds for it.
///
/// Wine registers MS Sans Serif, System, Courier, Small Fonts and Fixedsys from .fon files.
/// tools/sfnt2fon/sfnt2fon.c (fill_fontinfo) makes them from the same .ttf files we ship, one
/// FNT per `#pragma makedep font` size in fonts/<face>.sfd. win32u/freetype.c skips the .ttf
/// files themselves ("Wine bitmap-only TrueType font", which has an EBSC table). Each strike is a
/// non-scalable face of its own: win32u/font.c find_best_matching_face picks one by height, and
/// freetype.c freetype_set_bitmap_text_metrics takes its TEXTMETRIC from the header.
///
/// These rows are the code page 1252, 96 dpi files (sserife.fon, vgasys.fon, coure.fon,
/// smalle.fon, vgafix.fon), read from sfnt2fon's output. They agree with Wine's gdi32 font.c
/// test_bitmap_font_metrics table. bitmap_strikes_match_files checks them against the .ttf files.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Strike {
    /// dfPixHeight: the strike's pixels per em, and tmHeight.
    pub height: i32,
    pub ascent: i32,
    pub internal_leading: i32,
    pub external_leading: i32,
    /// dfAvgWidth (sfnt2fon's command line) and dfMaxWidth (the widest advance, 0x20..=0xff).
    pub avg_width: i32,
    pub max_width: i32,
    pub weight: u16,
    /// tmDefaultChar (sfnt2fon -d).
    pub default_char: u8,
    /// dfPitchAndFamily: TMPF_FIXED_PITCH (variable pitch) and FF_*, without TMPF_VECTOR or
    /// TMPF_TRUETYPE.
    pub pitch_and_family: u8,
    /// tmFirstChar, tmLastChar and tmBreakChar (the FNT's first, last, and first + break).
    pub first_char: u8,
    pub last_char: u8,
    pub break_char: u8,
    /// dfItalic, dfCharSet, and the horizontal and vertical resolutions (tmDigitizedAspectX/Y).
    pub italic: u8,
    pub charset: u8,
    pub dpi: (i32, i32),
}

const fn strike(
    height: i32,
    ascent: i32,
    internal_leading: i32,
    avg_width: i32,
    max_width: i32,
    weight: u16,
    default_char: u8,
    pitch_and_family: u8,
) -> Strike {
    Strike {
        height,
        ascent,
        internal_leading,
        external_leading: 0,
        avg_width,
        max_width,
        weight,
        default_char,
        pitch_and_family,
        first_char: 0x20,
        last_char: 0xff,
        break_char: 0x20,
        italic: 0,
        charset: ANSI_CHARSET,
        dpi: (96, 96),
    }
}

/// The bitmap-only faces' strikes, in height order, as Wine's fonts/Makefile builds them:
/// `sfnt2fon -d <default> <ppem>,1252,<avg width>...`. The first character is 0x20, the last
/// 0xff, the break character 0x20, the charset ANSI.
static STRIKES: &[(&str, &[Strike])] = &[
    // sserife.fon: -d 129 13,1252,5 16,1252,7 20,1252,8
    (
        "ms_sans_serif.ttf",
        &[
            strike(13, 11, 2, 5, 11, 400, 129, 0x21),
            strike(16, 13, 3, 7, 14, 400, 129, 0x21),
            strike(20, 16, 4, 8, 16, 400, 129, 0x21),
        ],
    ),
    // vgasys.fon: -d 128 16,1252,7
    ("system.ttf", &[strike(16, 13, 3, 7, 15, 700, 128, 0x21)]),
    // coure.fon: -d 128 13,1252,8 (sfnt2fon gives Courier no internal leading)
    ("courier.ttf", &[strike(13, 11, 0, 8, 8, 400, 128, 0x30)]),
    // smalle.fon: -d 128 11,1252,5
    ("small_fonts.ttf", &[strike(11, 9, 2, 5, 9, 400, 128, 0x21)]),
    // vgafix.fon: -d 128 15,1252,8 (sfnt2fon gives Fixedsys an internal leading of 3)
    ("fixedsys.ttf", &[strike(15, 12, 3, 8, 8, 400, 128, 0x30)]),
];
// provenance-end

/// A face's strikes: empty for a scalable (outline) face.
pub fn strikes(face: &Face) -> &'static [Strike] {
    STRIKES
        .iter()
        .find(|(f, _)| *f == face.file)
        .map(|(_, s)| *s)
        .or_else(|| {
            added()
                .iter()
                .find(|a| a.face.file == face.file)
                .map(|a| a.strikes)
        })
        .unwrap_or(&[])
}

/// Whether a face is bitmap-only (Wine: !face->scalable).
pub fn is_bitmap(face: &Face) -> bool {
    !strikes(face).is_empty()
}

// provenance: wine-port dlls/win32u/font.c find_best_matching_face (bitmap size choice) and select_font 'Windows uses integer scaling factors for bitmap fonts' block (lines 4466-4501) (LGPL-2.1-or-later)
/// The strike a LOGFONT height gets, and its integer scale.
/// - The strike: Wine: dlls/win32u/font.c find_best_matching_face. A positive height is compared
///   with the strike's height, a negative one with its height less its internal leading. It
///   takes the largest strike at or below the request, else the smallest above it. Each
///   strike is a face of its own there, in height order.
/// - The scale: Wine: font.c select_font's "Windows uses integer scaling factors for bitmap
///   fonts" block.
pub fn select_strike(strikes: &'static [Strike], lf_height: i32) -> Option<(&'static Strike, i32)> {
    let diff_of = |s: &Strike| -> i32 {
        if lf_height > 0 {
            lf_height.saturating_sub(s.height)
        } else {
            lf_height
                .saturating_neg()
                .saturating_sub(s.height.saturating_sub(s.internal_leading))
        }
    };
    let mut best: Option<(&'static Strike, i32)> = None;
    for s in strikes {
        let diff = diff_of(s);
        let better = match best {
            None => true,
            Some((_, best_diff)) => {
                (best_diff > 0 && diff >= 0 && diff < best_diff)
                    || (best_diff < 0 && diff > best_diff)
            }
        };
        if better {
            best = Some((s, diff));
            if diff == 0 {
                break;
            }
        }
    }
    let (s, diff) = best?;
    let fh = s.height.max(1);
    let mut height = lf_height.saturating_abs();
    if height != 0 {
        height = diff;
    }
    height = height.saturating_add(fh);
    let mut scale = height
        .saturating_add(fh)
        .saturating_sub(1)
        .checked_div(fh)
        .unwrap_or(1);
    let scaled_height = scale.saturating_mul(fh);
    // Only jump to the next height if the difference <= 25% original height; the jump between
    // unscaled and doubled is delayed by 1. (fh / 4: fh is positive.)
    let quarter = fh >> 2;
    let over = scaled_height.saturating_sub(height);
    if (scale > 2 && over > quarter) || (scale == 2 && over > quarter.saturating_sub(1)) {
        scale = scale.saturating_sub(1);
    }
    Some((s, scale.max(1)))
}

// provenance: wine-port dlls/win32u/freetype.c [calc_ppem_for_height] (LGPL-2.1-or-later)
/// Wine: dlls/win32u/freetype.c calc_ppem_for_height.
fn calc_ppem_for_height(m: &Metrics, height: i32) -> i64 {
    const MAX_PPEM: i64 = (1 << 16) - 1;
    let height = if height == 0 { 16 } else { height as i64 };
    if height > 0 {
        let units = if m.win_ascent.saturating_add(m.win_descent) == 0 {
            m.hhea_ascent.saturating_sub(m.hhea_descent)
        } else {
            m.win_ascent.saturating_add(m.win_descent)
        };
        let upem = m.upem.max(1);
        let mut ppem = mul_div(upem, height, units);
        // If rounding ends up getting a font exceeding height, choose a smaller ppem.
        if ppem > 1 && mul_div(units, ppem, upem) > height {
            ppem = ppem.saturating_sub(1);
        }
        if ppem > MAX_PPEM { 1 } else { ppem }
    } else if height >= -MAX_PPEM {
        height.saturating_neg()
    } else {
        1
    }
}

/// Raw VDMX table bytes for an added face, if present.
fn vdmx_table(face: &Face) -> Option<Arc<Vec<u8>>> {
    added()
        .iter()
        .find(|a| a.face.file == face.file)
        .and_then(|a| a.vdmx.clone())
}

/// Look up vertical device metrics (ppem, yMax, yMin) for `lf_height` in an OpenType VDMX table
/// at 1:1 device aspect ratio. Returns `None` when the table is malformed, has no matching
/// non-zero-charset ratio group, or has no entry for `lf_height`.
// provenance: wine-port dlls/win32u/freetype.c load_VDMX (LGPL-2.1-or-later)
// Wine: dlls/win32u/freetype.c load_VDMX
pub(crate) fn load_vdmx(vdmx: &[u8], lf_height: i32) -> Option<(i64, i32, i32)> {
    let be16 = |at: usize| -> Option<u16> {
        let b = vdmx.get(at..at.checked_add(2)?)?;
        Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
    };
    let num_ratios = usize::from(be16(4)?);
    let mut group_off: Option<usize> = None;
    for i in 0..num_ratios {
        let off = 6usize.checked_add(i.checked_mul(4)?)?;
        let b_charset = *vdmx.get(off)?;
        let x_ratio = *vdmx.get(off.checked_add(1)?)?;
        let y_start = *vdmx.get(off.checked_add(2)?)?;
        let y_end = *vdmx.get(off.checked_add(3)?)?;
        if b_charset == 0 {
            continue;
        }
        let any_aspect = x_ratio == 0 && y_start == 0 && y_end == 0;
        let aspect_1_1 = x_ratio == 1 && y_start <= 1 && y_end >= 1;
        if any_aspect || aspect_1_1 {
            let off_pos = 6usize
                .checked_add(num_ratios.checked_mul(4)?)?
                .checked_add(i.checked_mul(2)?)?;
            group_off = Some(usize::from(be16(off_pos)?));
            break;
        }
    }
    let group_off = group_off?;
    let recs = usize::from(be16(group_off)?);
    let startsz = i64::from(*vdmx.get(group_off.checked_add(2)?)?);
    let endsz = i64::from(*vdmx.get(group_off.checked_add(3)?)?);
    let vtable = group_off.checked_add(4)?;
    let entry = |j: usize| -> Option<(i64, i32, i32)> {
        let p = vtable.checked_add(j.checked_mul(6)?)?;
        let y_pel = i64::from(be16(p)?);
        let y_max = i32::from(be16(p.checked_add(2)?)? as i16);
        let y_min = i32::from(be16(p.checked_add(4)?)? as i16);
        Some((y_pel, y_max, y_min))
    };
    if lf_height > 0 {
        for j in 0..recs {
            let (y_pel, y_max, y_min) = entry(j)?;
            let span = y_max.saturating_sub(y_min);
            if span == lf_height {
                return (y_max != 0 && y_pel > 0).then_some((y_pel, y_max, y_min));
            }
            if span > lf_height {
                let prev = j.checked_sub(1)?;
                let (p_pel, p_max, p_min) = entry(prev)?;
                return (p_max != 0 && p_pel > 0).then_some((p_pel, p_max, p_min));
            }
        }
        None
    } else {
        let ppem = i64::from(lf_height).saturating_neg();
        if ppem < startsz || ppem > endsz {
            return None;
        }
        for j in 0..recs {
            let (y_pel, y_max, y_min) = entry(j)?;
            if y_pel > ppem {
                return None;
            }
            if y_pel == ppem {
                return (y_max != 0 && y_pel > 0).then_some((y_pel, y_max, y_min));
            }
        }
        None
    }
}

impl Realized {
    /// Realise `lf`: its face (find_face), size and metrics, from METRICS; the face's file is
    /// read when a glyph is first measured or drawn (data).
    pub fn new(lf: &LogFont) -> Self {
        let (face, fake_bold, fake_italic) = find_face(lf);
        if fake_bold || fake_italic {
            crate::faked::faked!(
                "gdi32",
                "synthesised bold or italic (a face the family lacks): drawn emboldened or slanted"
            );
        }
        Self::with_face(lf, face, fake_bold, fake_italic, metrics(face))
    }

    /// `face` realised for `lf`, with its metrics `m`.
    pub(crate) fn with_face(
        lf: &LogFont,
        face: &'static Face,
        fake_bold: bool,
        fake_italic: bool,
        m: Metrics,
    ) -> Self {
        let bitmap = select_strike(strikes(face), lf.height);
        let (ppem, vdmx_y) = match bitmap {
            Some((s, _)) => (s.height as i64, None),
            None => match vdmx_table(face).and_then(|t| load_vdmx(&t, lf.height)) {
                Some((p, y_max, y_min)) => (p, Some((y_max, y_min))),
                None => (calc_ppem_for_height(&m, lf.height), None),
            },
        };
        let units_per_em = m.upem.max(1);
        let em_scale = mul_div(ppem, 1 << 16, units_per_em);
        let mut r = Realized {
            face,
            data: std::sync::OnceLock::new(),
            charset: std::sync::OnceLock::new(),
            lf: lf.clone(),
            ppem,
            units_per_em,
            em_scale,
            x_scale: 1.0,
            fake_bold,
            fake_italic,
            bitmap,
            tm: TextMetric::default(),
        };
        let tm = match bitmap {
            Some((s, _)) => r.bitmap_text_metrics(s),
            None => r.text_metrics(&m, vdmx_y),
        };
        let (tm, x_scale) = r.scale_font_metrics(tm);
        r.tm = tm;
        r.x_scale = x_scale as f32;
        r
    }

    // provenance: wine-port dlls/win32u/freetype.c [scale_font_metrics] (LGPL-2.1-or-later)
    /// Wine: dlls/win32u/font.c scale_font_metrics, with select_font's aveWidth (lfWidth when
    /// lfHeight isn't 0; SelectFont takes its absolute value). The heights scale by the bitmap
    /// scale, the widths by lfWidth over the average width (else the bitmap scale); a
    /// synthesised bold is a pixel wider, and a bitmap one overhangs a pixel. Returns the
    /// metrics and the horizontal scale glyphs are drawn and measured at.
    fn scale_font_metrics(&self, mut tm: TextMetric) -> (TextMetric, f64) {
        let scale_y = self.bitmap.map_or(1, |(_, s)| s);
        let mut ave_width = if self.lf.height != 0 {
            self.lf.width.saturating_abs()
        } else {
            0
        };
        // "Make sure that the font has sane width/height ratio"
        if ave_width != 0
            && tm.height > 0
            && ave_width
                .saturating_add(tm.height)
                .saturating_sub(1)
                .checked_div(tm.height)
                .unwrap_or(0)
                > 100
        {
            ave_width = 0;
        }
        let scale_x = if ave_width != 0 && tm.ave_char_width > 0 {
            ave_width as f64 / tm.ave_char_width as f64
        } else {
            scale_y as f64
        };
        // GDI_ROUND
        let sx = |v: i32| ((v as f64) * scale_x + 0.5).floor() as i32;
        let sy = |v: i32| v.saturating_mul(scale_y);
        tm.height = sy(tm.height);
        tm.ascent = sy(tm.ascent);
        tm.descent = sy(tm.descent);
        tm.internal_leading = sy(tm.internal_leading);
        tm.external_leading = sy(tm.external_leading);
        tm.overhang = sx(tm.overhang);
        if self.fake_bold {
            if self.bitmap.is_some() {
                tm.overhang = tm.overhang.saturating_add(1);
            }
            tm.ave_char_width = tm.ave_char_width.saturating_add(1);
            tm.max_char_width = tm.max_char_width.saturating_add(1);
        }
        tm.ave_char_width = sx(tm.ave_char_width);
        tm.max_char_width = sx(tm.max_char_width);
        (tm, scale_x)
    }

    // provenance: wine-port dlls/win32u/freetype.c freetype_set_bitmap_text_metrics (lines 3210-3270) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Wine: dlls/win32u/freetype.c freetype_set_bitmap_text_metrics, from the strike's FNT
    /// header (see Strike).
    fn bitmap_text_metrics(&self, s: &Strike) -> TextMetric {
        TextMetric {
            height: s.height,
            ascent: s.ascent,
            descent: s.height.saturating_sub(s.ascent),
            internal_leading: s.internal_leading,
            external_leading: s.external_leading,
            ave_char_width: s.avg_width,
            max_char_width: s.max_width,
            weight: if self.fake_bold {
                FW_BOLD as i32
            } else {
                s.weight as i32
            },
            overhang: 0,
            digitized_aspect_x: s.dpi.0,
            digitized_aspect_y: s.dpi.1,
            first_char: s.first_char as u16,
            last_char: s.last_char as u16,
            default_char: s.default_char as u16,
            break_char: s.break_char as u16,
            italic: s.italic,
            underlined: if self.lf.underline != 0 { 255 } else { 0 },
            struck_out: if self.lf.strike_out != 0 { 255 } else { 0 },
            pitch_and_family: s.pitch_and_family,
            charset: s.charset,
            ansi_last_char: s.last_char,
        }
    }

    /// The face's file (None, logged, when it can't be read: no glyphs then).
    pub fn data(&self) -> Option<Arc<Vec<u8>>> {
        self.data.get_or_init(|| font_file(self.face)).clone()
    }

    /// Font units to pixels at this size (FreeType's FT_MulFix by em_scale: Wine's SCALE_X/Y).
    pub fn scale_units(&self, v: i64) -> i64 {
        self.scale(v)
    }

    fn scale(&self, v: i64) -> i64 {
        mul_fix(v, self.em_scale)
    }

    // provenance: wine-port dlls/win32u/freetype.c [freetype_set_outline_text_metrics] (LGPL-2.1-or-later)
    /// Wine: dlls/win32u/freetype.c freetype_set_outline_text_metrics (the TEXTMETRIC part).
    fn text_metrics(&self, m: &Metrics, vdmx_y: Option<(i32, i32)>) -> TextMetric {
        let (hhea_ascent, hhea_descent, line_gap) = (m.hhea_ascent, m.hhea_descent, m.line_gap);
        let (ascent, descent) = if m.win_ascent.saturating_add(m.win_descent) == 0 {
            (hhea_ascent, hhea_descent.saturating_neg())
        } else {
            (m.win_ascent, m.win_descent)
        };
        let mut tm = TextMetric::default();
        if let Some((y_max, y_min)) = vdmx_y {
            tm.ascent = y_max;
            tm.descent = y_min.saturating_neg();
            tm.height = tm.ascent.saturating_add(tm.descent);
            tm.internal_leading = tm.height.saturating_sub(self.ppem as i32);
        } else {
            tm.ascent = self.scale(ascent) as i32;
            tm.descent = self.scale(descent) as i32;
            tm.internal_leading = self.scale(
                ascent
                    .saturating_add(descent)
                    .saturating_sub(self.units_per_em),
            ) as i32;
            tm.height = tm.ascent.saturating_add(tm.descent);
        }
        // MSDN: el = MAX(0, LineGap - ((WinAscent + WinDescent) - (Ascender - Descender)))
        tm.external_leading = self
            .scale(
                line_gap.saturating_sub(
                    ascent
                        .saturating_add(descent)
                        .saturating_sub(hhea_ascent.saturating_sub(hhea_descent)),
                ),
            )
            .max(0) as i32;
        tm.ave_char_width = (self.scale(m.avg_width) as i32).max(1);
        tm.max_char_width = self.scale(m.x_max.saturating_sub(m.x_min)) as i32;
        tm.weight = if self.fake_bold {
            FW_BOLD as i32
        } else {
            self.face.weight as i32
        };
        tm.digitized_aspect_x = 96;
        tm.digitized_aspect_y = 96;
        let (first, last) = (m.first_char, m.last_char);
        if self.face.symbol || (0xf000..0xf100).contains(&first) {
            tm.first_char = 0;
            tm.last_char = 0xf0ff;
            tm.break_char = 0x20;
            tm.default_char = 0x1f;
            tm.ansi_last_char = last.saturating_sub(first).saturating_add(0x20).min(0xff) as u8;
        } else {
            tm.first_char = first.min(0xffff) as u16;
            tm.last_char = last.min(0xffff) as u16;
            tm.ansi_last_char = last.min(0xff) as u8;
            tm.break_char = if first <= 1 {
                first.saturating_add(2) as u16
            } else if first > 0xff {
                0x20
            } else {
                first as u16
            };
            tm.default_char = tm.break_char.saturating_sub(1);
        }
        tm.italic = if self.fake_italic || self.face.italic {
            255
        } else {
            0
        };
        tm.underlined = if self.lf.underline != 0 { 255 } else { 0 };
        tm.struck_out = if self.lf.strike_out != 0 { 255 } else { 0 };
        // TMPF_FIXED_PITCH set means *variable* pitch ("Yes TPMF_FIXED_PITCH is correct;
        // braindead api"), TMPF_VECTOR | TMPF_TRUETYPE for an outline font.
        let fixed = self.face.fixed;
        tm.pitch_and_family =
            if fixed { 0 } else { 1 } | 0x02 /* TMPF_VECTOR */ | 0x04 /* TMPF_TRUETYPE */;
        tm.pitch_and_family |= if fixed {
            FF_MODERN
        } else {
            self.face.family_kind
        };
        tm.charset = if self.face.symbol {
            SYMBOL_CHARSET
        } else {
            ANSI_CHARSET
        };
        tm
    }

    /// A bitmap face's glyph for an ANSI byte. Wine's bitmap faces are .fon files (FreeType's
    /// winfnt driver), whose glyphs are the bytes first_char..=last_char and whose glyph 0 is
    /// the default character: a byte outside the range (or none) draws the default character.
    /// Ours are the strike .ttf's glyphs for those bytes' characters.
    fn bitmap_byte_glyph(&self, f: &ttf_parser::Face, b: Option<u32>) -> ttf_parser::GlyphId {
        let tm = &self.tm;
        let b = b
            .filter(|&b| b >= tm.first_char as u32 && b <= tm.last_char as u32)
            .unwrap_or(tm.default_char as u32);
        let u = crate::kernel32::cp1252_to_unicode(b.min(0xff) as u8) as u32;
        char::from_u32(u)
            .and_then(|ch| f.glyph_index(ch))
            .unwrap_or(ttf_parser::GlyphId(0))
    }

    /// The glyph for a character (0: .notdef, as a missing character draws). A bitmap face's
    /// through the ANSI code page. Wine: dlls/win32u/font.c get_glyph_index (a face without
    /// a Unicode charmap: wc_to_index into the font's code page, then the byte's glyph).
    pub fn glyph(&self, f: &ttf_parser::Face, c: u32) -> ttf_parser::GlyphId {
        if self.bitmap.is_some() {
            return self.bitmap_byte_glyph(f, ansi_byte(c));
        }
        let ch = char::from_u32(c).unwrap_or('\u{fffd}');
        f.glyph_index(ch)
            .or_else(|| {
                // A symbol font's characters are at U+F000 + the byte (Wine: freetype.c
                // get_glyph_index for a symbol charmap).
                if self.face.symbol && c < 0x100 {
                    char::from_u32(0xf000 | c).and_then(|ch| f.glyph_index(ch))
                } else {
                    None
                }
            })
            .or_else(|| symbol_cmap_glyph(f, c))
            .unwrap_or(ttf_parser::GlyphId(0))
    }

    /// The glyph for a GGO_GLYPH_INDEX / GetCharABCWidthsI index. A bitmap face's index is the
    /// ANSI byte ("Small Fonts uses ANSI character code as glyph index. Treasure Adventure Game
    /// depends on this"); an outline face's an index into its glyphs, None (FreeType's
    /// FT_Load_Glyph failing: GDI_ERROR) past the last. Wine: dlls/win32u/font.c
    /// get_glyph_outline, freetype.c freetype_get_glyph_outline.
    pub fn glyph_for_index(&self, f: &ttf_parser::Face, index: u32) -> Option<ttf_parser::GlyphId> {
        if self.bitmap.is_some() {
            return Some(self.bitmap_byte_glyph(f, Some(index)));
        }
        u16::try_from(index)
            .ok()
            .filter(|&i| i < f.number_of_glyphs())
            .map(ttf_parser::GlyphId)
    }

    /// GetGlyphIndices' indices for `text`. A bitmap face's are the characters' ANSI bytes; an
    /// outline face's its cmap's glyphs. A character without one is 0xffff with
    /// GGI_MARK_NONEXISTING_GLYPHS, else the default glyph: a bitmap face's default character,
    /// an outline face's OS/2 usDefaultChar's glyph (0 when it names none). Wine:
    /// dlls/win32u/font.c font_GetGlyphIndices, freetype.c freetype_get_default_glyph.
    pub fn glyph_indices(&self, f: &ttf_parser::Face, text: &[u32], mark: bool) -> Vec<u16> {
        let default = if mark {
            0xffff
        } else if self.bitmap.is_some() {
            self.tm.default_char
        } else {
            os2_default_char(f)
                .filter(|&c| c != 0)
                .map_or(0, |c| self.glyph(f, c).0)
        };
        text.iter()
            .map(|&c| {
                let g = if self.bitmap.is_some() {
                    ansi_byte(c).unwrap_or(0)
                } else {
                    self.glyph(f, c).0 as u32
                };
                if g == 0 { default } else { g as u16 }
            })
            .collect()
    }

    /// A character's advance in pixels (rounded as GDI's integer widths are).
    pub fn advance(&self, f: &ttf_parser::Face, c: u32) -> i32 {
        self.glyph_advance(f, self.glyph(f, c))
    }

    /// The width and height of a string (GetTextExtentPoint32): the advances summed, the
    /// font's height.
    pub fn extent(&self, text: &[u32]) -> (i32, i32) {
        let Some(data) = self.data() else {
            return (0, self.tm.height);
        };
        let Ok(f) = ttf_parser::Face::parse(&data, 0) else {
            return (0, self.tm.height);
        };
        let w = text
            .iter()
            .fold(0i32, |w, &c| w.saturating_add(self.advance(&f, c)));
        (w, self.tm.height)
    }

    /// Rasterise a string: its coverage (0..=255) in a width x tm.height box, the origin at the
    /// top left of the cell (the baseline tm.ascent below it). Non-antialiased qualities give 0
    /// or 255 only, as GDI's default for TrueType text.
    pub fn rasterize(&self, text: &[u32]) -> (u32, u32, Vec<u8>) {
        let (_, w, h, out) = self.rasterize_dx(text, None, None);
        (w, h, out)
    }

    /// The characters' advances in pixels.
    pub fn advances(&self, text: &[u32]) -> Vec<i32> {
        // Without the file, every character is the average width (and nothing is drawn).
        let Some(data) = self.data() else {
            return vec![self.tm.ave_char_width; text.len()];
        };
        let Ok(f) = ttf_parser::Face::parse(&data, 0) else {
            return vec![self.tm.ave_char_width; text.len()];
        };
        text.iter().map(|&c| self.advance(&f, c)).collect()
    }

    /// rasterize, each character placed at the sum of the advances before it: `dx`'s
    /// (ExtTextOut's lpDx) where given, else the font's.
    /// Only the columns `window` (from, to; the string's x, origin 0) are drawn, the box clipped to
    /// them and to the string: (the box's left, its width, height, coverage). ExtTextOut passes
    /// its clip, so a guest's lpDx can't size the box past the canvas (Wine's dibdrv_ExtTextOut
    /// draws glyph by glyph, clipped).
    pub fn rasterize_dx(
        &self,
        text: &[u32],
        dx: Option<&[i32]>,
        window: Option<(i32, i32)>,
    ) -> (i32, u32, u32, Vec<u8>) {
        let own = self.advances(text);
        let advances: Vec<i32> = match dx {
            Some(dx) => (0..text.len())
                .map(|i| {
                    dx.get(i)
                        .copied()
                        .unwrap_or(own.get(i).copied().unwrap_or(0))
                })
                .collect(),
            None => own,
        };
        let total = advances
            .iter()
            .fold(0i32, |w, &a| w.saturating_add(a))
            .max(0);
        let (x0, x1) = window.unwrap_or((0, total));
        let (x0, x1) = (x0.max(0).min(total), x1.max(0).min(total));
        let w = x1.saturating_sub(x0).max(0) as u32;
        let h = self.tm.height.max(0) as u32;
        let n = (w as usize).saturating_mul(h as usize);
        let mut out = Vec::new();
        if out.try_reserve_exact(n).is_err() {
            crate::faked::faked!("gdi32", "a text box too large to allocate: not drawn");
            return (x0, 0, 0, out);
        }
        out.resize(n, 0u8);
        let Some(data) = self.data() else {
            return (x0, w, h, out);
        };
        let Ok(f) = ttf_parser::Face::parse(&data, 0) else {
            return (x0, w, h, out);
        };
        let scale = self.ppem as f32 / self.units_per_em as f32;
        let antialias = matches!(self.lf.quality, 4 | 5 | 6); // ANTIALIASED, CLEARTYPE, CLEARTYPE_NATURAL
        let slant = if self.fake_italic { 0.2 } else { 0.0 };
        // Pen positions are relative to the box's left.
        let mut pen_x = x0.saturating_neg();
        // An outline face's embedded bitmaps (EBDT, Tahoma's) where a strike is the font's size,
        // for 1-bit text with no transform, as FreeType loads them (Wine: freetype.c
        // get_glyph_outline, FT_LOAD_NO_BITMAP only for other formats or matrices).
        let strikes_ok = !antialias && self.x_scale == 1.0 && !self.fake_bold && !self.fake_italic;
        let ppem = self.ppem.clamp(1, u16::MAX as i64) as u16;
        for (&c, &adv) in text.iter().zip(&advances) {
            // A glyph well outside the box isn't drawn: a margin of twice the widest of the em
            // and the widest character covers any overhang (italic, bold, a scaled strike).
            let margin = (self.ppem.clamp(0, i32::MAX as i64) as i32)
                .max(self.tm.max_char_width)
                .saturating_mul(2);
            if pen_x.saturating_add(adv.max(0)).saturating_add(margin) < 0
                || pen_x.saturating_sub(margin) > w as i32
            {
                pen_x = pen_x.saturating_add(adv);
                continue;
            }
            let g = self.glyph(&f, c);
            // A bitmap face always draws from its strike, whatever the quality: FreeType ignores
            // FT_LOAD_NO_BITMAP for a bitmap-only face (Wine: freetype.c
            // freetype_get_glyph_outline). Synthesised bold ORs each row with itself a pixel to
            // the right (get_mono_glyph_bitmap's fake_bold); there's no synthesised italic for
            // bitmaps.
            // Wine copies a bitmap glyph at the strike's size even when the font is scaled
            // (FreeType can't transform bitmaps), though its metrics are scaled; we replicate its
            // pixels by the scale, as Windows draws a scaled raster font.
            if let Some((s, scale_y)) = self.bitmap {
                if let Some(img) = f
                    .glyph_raster_image(g, s.height.clamp(1, u16::MAX as i32) as u16)
                    .filter(|i| i.pixels_per_em as i32 == s.height)
                {
                    let top = (s.ascent)
                        .saturating_sub(img.y as i32)
                        .saturating_sub(img.height as i32)
                        .saturating_mul(scale_y);
                    let left = ((img.x as f64) * self.x_scale as f64).floor() as i32;
                    blit_strike_scaled(
                        &img,
                        &mut out,
                        (w, h),
                        (pen_x.saturating_add(left), top),
                        (self.x_scale as f64, scale_y),
                        self.fake_bold,
                    );
                }
                pen_x = pen_x.saturating_add(adv);
                continue;
            }
            let image = f.glyph_raster_image(g, ppem);
            let exact = image.filter(|i| strikes_ok && i.pixels_per_em == ppem);
            let bbox = f.glyph_bounding_box(g);
            if let Some(img) = exact {
                let top = (self.tm.ascent as i32)
                    .saturating_sub(img.y as i32)
                    .saturating_sub(img.height as i32);
                blit_strike(
                    &img,
                    &mut out,
                    w,
                    h,
                    pen_x.saturating_add(img.x as i32),
                    top,
                );
                pen_x = pen_x.saturating_add(adv);
                continue;
            }
            if let Some(bbox) = bbox {
                let gx0 =
                    ((bbox.x_min as f32 * scale * self.x_scale).floor() as i32).saturating_sub(1);
                let gx1 =
                    ((bbox.x_max as f32 * scale * self.x_scale).ceil() as i32).saturating_add(2);
                let gw = (gx1.saturating_sub(gx0).max(1) as usize)
                    .saturating_add(self.fake_bold as usize);
                let mut r = ab_glyph_rasterizer::Rasterizer::new(gw, h as usize);
                let mut b = Outline {
                    r: &mut r,
                    scale,
                    x_scale: self.x_scale,
                    slant,
                    dx: gx0.saturating_neg() as f32,
                    baseline: self.tm.ascent as f32,
                    last: ab_glyph_rasterizer::point(0.0, 0.0),
                    start: ab_glyph_rasterizer::point(0.0, 0.0),
                };
                f.outline_glyph(g, &mut b);
                let mut put = |x: i32, y: u32, v: f32| {
                    let px = pen_x.saturating_add(gx0).saturating_add(x);
                    if px < 0 || px as u32 >= w || y >= h {
                        return;
                    }
                    let i = (y as usize)
                        .saturating_mul(w as usize)
                        .saturating_add(px as usize);
                    let v = if antialias {
                        (v.clamp(0.0, 1.0) * 255.0).round() as u8
                    } else if v >= 0.5 {
                        255
                    } else {
                        0
                    };
                    if let Some(o) = out.get_mut(i) {
                        *o = (*o).max(v);
                    }
                };
                r.for_each_pixel_2d(|x, y, v| {
                    put(x as i32, y, v);
                    if self.fake_bold {
                        put((x as i32).saturating_add(1), y, v);
                    }
                });
            }
            pen_x = pen_x.saturating_add(adv);
        }
        (x0, w, h, out)
    }
}

/// A glyph's GLYPHMETRICS and ABC, and its box in 26.6 pixels (x right, y up from the baseline).
/// Wine: dlls/win32u/freetype.c freetype_get_glyph_outline (the metrics clipped to the text
/// metrics), get_transformed_bbox and compute_metrics, for the identity matrix.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlyphInfo {
    pub black_box: (u32, u32),
    pub origin: (i32, i32),
    pub cell_inc: i32,
    /// abcA, abcB, abcC.
    pub abc: (i32, u32, i32),
    /// xMin, yMin, xMax, yMax (26.6, on whole pixels).
    pub bbox: (i64, i64, i64, i64),
}

/// GetGlyphOutline's bitmap formats.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GlyphFormat {
    /// GGO_BITMAP: 1 bit a pixel, rows padded to 4 bytes.
    Mono,
    /// GGO_GRAY2/4/8_BITMAP: a byte a pixel, 0..=levels, rows padded to 4 bytes.
    Gray(u8),
}

/// A glyph bitmap's width, height and row pitch in `format`. Wine: freetype.c
/// get_mono_glyph_bitmap (pitch ((width + 31) >> 5) << 2), get_antialias_glyph_bitmap (pitch
/// (width + 3) & ~3), each from the glyph's box.
fn glyph_bitmap_dims(info: &GlyphInfo, format: GlyphFormat) -> (usize, usize, usize) {
    let (x_min, y_min, x_max, y_max) = info.bbox;
    let width = (x_max.saturating_sub(x_min) >> 6).max(0) as usize;
    let height = (y_max.saturating_sub(y_min) >> 6).max(0) as usize;
    let pitch = match format {
        GlyphFormat::Mono => (width.saturating_add(31) >> 5) << 2,
        GlyphFormat::Gray(_) => width.saturating_add(3) & !3,
    };
    (width, height, pitch)
}

/// The bytes GetGlyphOutline's bitmap of the glyph `info` describes needs (pitch x height),
/// known without drawing it: Wine returns it (or fails a short buffer) before rasterising.
pub fn glyph_bitmap_size(info: &GlyphInfo, format: GlyphFormat) -> usize {
    let (_, height, pitch) = glyph_bitmap_dims(info, format);
    pitch.saturating_mul(height)
}

impl Realized {
    /// FreeType's glyph metrics (26.6) for glyph `g`: horiBearingX, horiBearingY, width, height,
    /// on whole pixels as a hinted load gives them (FT_LOAD_DEFAULT: Wine loads glyphs hinted).
    /// A bitmap face's are its strike's, scaled. Then synthesised bold's extra pixel of width
    /// (freetype_get_glyph_outline: get_bold_glyph_outline), then the clip to the text metrics.
    fn glyph_box(&self, f: &ttf_parser::Face, g: ttf_parser::GlyphId) -> (i64, i64, i64, i64) {
        let (bx, by, w, h) = if let Some((s, scale_y)) = self.bitmap {
            match f.glyph_raster_image(g, s.height.clamp(1, u16::MAX as i32) as u16) {
                Some(img) if img.pixels_per_em as i32 == s.height => {
                    let sx = self.x_scale as f64;
                    let x0 = ((img.x as f64) * sx).floor() as i64;
                    let x1 = (((img.x as i64).saturating_add(img.width as i64)) as f64 * sx).ceil()
                        as i64;
                    let sy = scale_y as i64;
                    let top = (img.y as i64)
                        .saturating_add(img.height as i64)
                        .saturating_mul(sy);
                    let h = (img.height as i64).saturating_mul(sy);
                    (x0 << 6, top << 6, x1.saturating_sub(x0) << 6, h << 6)
                }
                _ => (0, 0, 0, 0),
            }
        } else {
            match f.glyph_bounding_box(g) {
                Some(b) => {
                    let scale = self.ppem as f64 / self.units_per_em as f64;
                    let sx = scale * self.x_scale as f64;
                    let slant = if self.fake_italic { 0.2 } else { 0.0 };
                    let (y0, y1) = (b.y_min as f64 * scale, b.y_max as f64 * scale);
                    // A slanted glyph's box: its corners moved by y * slant.
                    let xs = [
                        b.x_min as f64 * sx + y0 * slant,
                        b.x_min as f64 * sx + y1 * slant,
                        b.x_max as f64 * sx + y0 * slant,
                        b.x_max as f64 * sx + y1 * slant,
                    ];
                    let x0 = xs.iter().copied().fold(f64::INFINITY, f64::min).floor() as i64;
                    let x1 = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max).ceil() as i64;
                    let (top, bottom) = (y1.ceil() as i64, y0.floor() as i64);
                    (
                        x0 << 6,
                        top << 6,
                        x1.saturating_sub(x0) << 6,
                        top.saturating_sub(bottom) << 6,
                    )
                }
                None => (0, 0, 0, 0),
            }
        };
        let w = if self.fake_bold && w != 0 {
            w.saturating_add(64)
        } else {
            w
        };
        // Clip to the text metrics' ascent and descent.
        let ascent = (self.tm.ascent as i64) << 6;
        let descent = (self.tm.descent as i64) << 6;
        let mut top = by.min(ascent);
        let mut bottom = by.saturating_sub(h).max(descent.saturating_neg());
        if top < bottom {
            std::mem::swap(&mut top, &mut bottom);
        }
        (bx, top, w, top.saturating_sub(bottom))
    }

    /// GetGlyphOutline's GLYPHMETRICS and the ABC widths for glyph `g` (the identity matrix).
    /// Wine: freetype.c get_transformed_bbox and compute_metrics (no matrices).
    pub fn glyph_info(&self, f: &ttf_parser::Face, g: ttf_parser::GlyphId) -> GlyphInfo {
        let (bx, by, w, h) = self.glyph_box(f, g);
        let x_min = bx & -64;
        let x_max = bx.saturating_add(w).saturating_add(63) & -64;
        let y_max = by.saturating_add(63) & -64;
        let y_min = by.saturating_sub(h) & -64;
        let adv = self.glyph_advance(f, g);
        let a = (x_min >> 6) as i32;
        let b = ((w.saturating_add(63) >> 6) as u32).max(1);
        let c = adv.saturating_sub(a).saturating_sub(b as i32);
        GlyphInfo {
            black_box: (
                ((x_max.saturating_sub(x_min) >> 6) as u32).max(1),
                ((y_max.saturating_sub(y_min) >> 6) as u32).max(1),
            ),
            origin: ((x_min >> 6) as i32, (y_max >> 6) as i32),
            cell_inc: adv,
            abc: (a, b, c),
            bbox: (x_min, y_min, x_max, y_max),
        }
    }

    /// A glyph's advance in pixels, GetGlyphOutline's gmCellIncX. Wine: freetype.c
    /// get_advance_metric: a bitmap face's is the strike's own (its FNT width), scaled and
    /// rounded up; an outline's scaled from hmtx; a synthesised bold glyph's a pixel more.
    pub fn glyph_advance(&self, f: &ttf_parser::Face, g: ttf_parser::GlyphId) -> i32 {
        if let Some((s, _)) = self.bitmap {
            if let Some(adv) = strike_advance(f, s.height, g) {
                let px = (adv as f64 * self.x_scale as f64).ceil() as i32;
                return px.saturating_add(self.fake_bold as i32);
            }
        }
        let adv = f.glyph_hor_advance(g).unwrap_or(0) as f64;
        let px = (adv * self.ppem as f64 / self.units_per_em as f64 * self.x_scale as f64).round()
            as i32;
        px.saturating_add(self.fake_bold as i32)
    }

    /// GetGlyphOutline's bitmap of glyph `g` in `format`: the bytes (rows top-down, each padded
    /// to 4 bytes), or none for an empty glyph. Wine: freetype.c get_mono_glyph_bitmap (the
    /// pitch ((width + 31) >> 5) << 2) and get_antialias_glyph_bitmap (pitch (width + 3) & ~3,
    /// each FreeType coverage value v as v * (levels + 1) / 256; a bitmap face's set pixels at
    /// the top level).
    pub fn glyph_bitmap(
        &self,
        f: &ttf_parser::Face,
        g: ttf_parser::GlyphId,
        format: GlyphFormat,
    ) -> Vec<u8> {
        let info = self.glyph_info(f, g);
        let (x_min, _, _, y_max) = info.bbox;
        let (width, height, pitch) = glyph_bitmap_dims(&info, format);
        let mut out = vec![0u8; pitch.saturating_mul(height)];
        if width == 0 || height == 0 {
            return out;
        }
        let cov = self.glyph_coverage(
            f,
            g,
            (x_min >> 6) as i32,
            (y_max >> 6) as i32,
            width,
            height,
        );
        for y in 0..height {
            for x in 0..width {
                let v = cov
                    .get(y.saturating_mul(width).saturating_add(x))
                    .copied()
                    .unwrap_or(0);
                match format {
                    GlyphFormat::Mono => {
                        if v >= 128 {
                            if let Some(b) =
                                out.get_mut(y.saturating_mul(pitch).saturating_add(x >> 3))
                            {
                                *b |= 0x80u8 >> (x & 7);
                            }
                        }
                    }
                    GlyphFormat::Gray(levels) => {
                        let level =
                            (v as u32).saturating_mul((levels as u32).saturating_add(1)) >> 8;
                        if let Some(b) = out.get_mut(y.saturating_mul(pitch).saturating_add(x)) {
                            *b = level.min(levels as u32) as u8;
                        }
                    }
                }
            }
        }
        out
    }

    /// The 'kern' table's pairs (format 0 subtables), as (first, second, amount in pixels), the
    /// glyphs named by the first (lowest) character the Unicode cmap maps to each. None for a
    /// bitmap face (Wine's are .fon files, not sfnts: no kerning data). Wine: freetype.c
    /// freetype_get_kerning_pairs, parse_format0_kern_subtable (its rounding: "appears to
    /// better match what Windows does").
    pub fn kerning_pairs(&self, f: &ttf_parser::Face, data: &[u8]) -> Vec<(u16, u16, i32)> {
        if self.bitmap.is_some() {
            return Vec::new();
        }
        let Some((start, len)) = sfnt_table(data, u32::from_le_bytes(*b"kern")) else {
            return Vec::new();
        };
        let Some(kern) = data.get(start..start.saturating_add(len)) else {
            return Vec::new();
        };
        let be16 = |at: usize| -> Option<u16> {
            let b = kern.get(at..at.checked_add(2)?)?;
            Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
        };
        // glyph -> character: the first character mapping to it, in code point order.
        let mut glyph_to_char = std::collections::HashMap::new();
        if let Some(sub) = f
            .tables()
            .cmap
            .and_then(|c| c.subtables.into_iter().find(|s| s.is_unicode()))
        {
            let mut cps = Vec::new();
            sub.codepoints(|cp| cps.push(cp));
            cps.sort_unstable();
            for cp in cps {
                if let Some(g) = sub.glyph_index(cp) {
                    glyph_to_char.entry(g.0).or_insert(cp as u16);
                }
            }
        }
        let (ppem, upem) = (self.ppem, self.units_per_em.max(1));
        let mut pairs = Vec::new();
        let mut at = 4usize;
        for _ in 0..be16(2).unwrap_or(0) {
            let (Some(length), Some(coverage)) =
                (be16(at.saturating_add(2)), be16(at.saturating_add(4)))
            else {
                break;
            };
            if coverage >> 8 == 0 {
                let base = at.saturating_add(6);
                for i in 0..be16(base).unwrap_or(0) as usize {
                    let p = base.saturating_add(8).saturating_add(i.saturating_mul(6));
                    let (Some(l), Some(r), Some(v)) = (
                        be16(p),
                        be16(p.saturating_add(2)),
                        be16(p.saturating_add(4)),
                    ) else {
                        break;
                    };
                    let mut amount = (v as i16 as i64).saturating_mul(ppem);
                    let round = (upem >> 1).saturating_add(ppem);
                    if amount < 0 {
                        amount = amount.saturating_sub(round);
                    } else if amount > 0 {
                        amount = amount.saturating_add(round);
                    }
                    let amount = amount.checked_div(upem).unwrap_or(0) as i32;
                    let ch = |g: u16| glyph_to_char.get(&g).copied().unwrap_or(0);
                    pairs.push((ch(l), ch(r), amount));
                }
            }
            at = at.saturating_add(length as usize);
        }
        pairs
    }

    /// The face's FONTSIGNATURE (fsUsb[4], fsCsb[2]): OS/2's Unicode and code page ranges
    /// (version 0: Latin 1, or Symbol for a font starting at U+F000); a bitmap face's (Wine's
    /// .fon: no OS/2) its charset's, Latin 1; with no ranges, Latin 1 for a Unicode cmap and
    /// Symbol for a symbol one. Wine: dlls/win32u/freetype.c get_fontsig.
    pub fn font_signature(&self, f: Option<&ttf_parser::Face>) -> [u32; 6] {
        const FS_LATIN1: u32 = 1;
        const FS_SYMBOL: u32 = 0x8000_0000;
        let mut fs = [0u32; 6];
        let os2 = f
            .filter(|_| self.bitmap.is_none())
            .and_then(|f| f.raw_face().table(ttf_parser::Tag::from_bytes(b"OS/2")));
        let be32 = |t: &[u8], at: usize| -> Option<u32> {
            Some(u32::from_be_bytes(
                t.get(at..at.checked_add(4)?)?.try_into().ok()?,
            ))
        };
        let be16 = |t: &[u8], at: usize| -> Option<u16> {
            let b = t.get(at..at.checked_add(2)?)?;
            Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
        };
        if let Some(t) = os2 {
            for (i, at) in [42usize, 46, 50, 54].into_iter().enumerate() {
                if let Some(v) = fs.get_mut(i) {
                    *v = be32(t, at).unwrap_or(0);
                }
            }
            if be16(t, 0).unwrap_or(0) == 0 {
                let first = be16(t, 64).unwrap_or(0);
                fs[4] = if (0xf000..0xf100).contains(&first) {
                    FS_SYMBOL
                } else {
                    FS_LATIN1
                };
            } else {
                fs[4] = be32(t, 78).unwrap_or(0);
                fs[5] = be32(t, 82).unwrap_or(0);
            }
        } else if self.bitmap.is_some() {
            fs[4] = FS_LATIN1; // the .fon's ANSI_CHARSET
        }
        if fs[4] == 0 {
            if let Some(cmap) = f.and_then(|f| f.tables().cmap) {
                for sub in cmap.subtables {
                    if sub.is_unicode() || sub.platform_id == ttf_parser::PlatformId::Macintosh {
                        fs[4] |= FS_LATIN1;
                    } else if sub.platform_id == ttf_parser::PlatformId::Windows
                        && sub.encoding_id == 0
                    {
                        fs[4] |= FS_SYMBOL;
                    }
                }
            }
        }
        fs
    }

    /// GetFontUnicodeRanges' ranges: (first character, count) over the characters the Unicode
    /// cmap maps to a glyph; none for a bitmap face (its .fon has no Unicode charmap in
    /// Wine). Wine: dlls/win32u/freetype.c freetype_get_unicode_ranges.
    pub fn unicode_ranges(&self, f: &ttf_parser::Face) -> Vec<(u16, u16)> {
        if self.bitmap.is_some() {
            return Vec::new();
        }
        let Some(cmap) = f.tables().cmap else {
            return Vec::new();
        };
        // FreeType's choice: the full-repertoire Windows table (3, 10), else the BMP one.
        let subs: Vec<_> = cmap
            .subtables
            .into_iter()
            .filter(|s| s.is_unicode())
            .collect();
        let Some(sub) = subs
            .iter()
            .find(|s| s.platform_id == ttf_parser::PlatformId::Windows && s.encoding_id == 10)
            .or_else(|| {
                subs.iter()
                    .find(|s| s.platform_id == ttf_parser::PlatformId::Windows)
            })
            .or_else(|| subs.first())
        else {
            return Vec::new();
        };
        let mut cps = Vec::new();
        sub.codepoints(|c| {
            if sub.glyph_index(c).is_some_and(|g| g.0 != 0) {
                cps.push(c);
            }
        });
        cps.sort_unstable();
        cps.dedup();
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for c in cps {
            match ranges.last_mut() {
                Some((low, n)) if low.saturating_add(*n) == c => *n = n.saturating_add(1),
                _ => ranges.push((c, 1)),
            }
        }
        ranges
            .into_iter()
            .map(|(l, n)| (l as u16, n as u16))
            .collect()
    }

    /// GGO_NATIVE (or with `bezier`, GGO_BEZIER) records for glyph `g`; None for a bitmap
    /// face, which has no outline (Wine: "loaded a bitmap", GDI_ERROR). Wine: freetype.c
    /// freetype_get_glyph_outline. Its points are FreeType's hinted ones; ours are the outline
    /// scaled to the pixel size, unhinted (GGO_UNHINTED's), so they can differ by a fraction
    /// of a pixel.
    pub fn glyph_outline(
        &self,
        f: &ttf_parser::Face,
        g: ttf_parser::GlyphId,
        bezier: bool,
    ) -> Option<Vec<u8>> {
        if self.bitmap.is_some() {
            return None;
        }
        if self.fake_bold {
            // Wine emboldens the outline (get_bold_glyph_outline: FT_Outline_EmboldenXY).
            crate::faked::faked!(
                "gdi32",
                "GetGlyphOutline: synthesised bold outlines aren't emboldened"
            );
        }
        let mut raw = RawContours::default();
        f.outline_glyph(g, &mut raw);
        let scale = self.ppem as f64 / self.units_per_em as f64;
        let slant = if self.fake_italic { 0.2 } else { 0.0 };
        let contours: Vec<Vec<(i64, i64, bool)>> = raw
            .contours
            .iter()
            .map(|c| {
                c.iter()
                    .map(|&(x, y, on)| {
                        let (sx, sy) = (x as f64 * scale * self.x_scale as f64, y as f64 * scale);
                        (
                            ((sx + sy * slant) * 64.0).round() as i64,
                            (sy * 64.0).round() as i64,
                            on,
                        )
                    })
                    .collect()
            })
            .collect();
        Some(if bezier {
            bezier_outline(&contours)
        } else {
            native_outline(&contours)
        })
    }

    /// Glyph `g`'s coverage (0..=255) in a `width` x `height` box whose top left is at (left,
    /// top) in pixels from the origin (y up). Outlines antialiased; a strike's pixels 255.
    fn glyph_coverage(
        &self,
        f: &ttf_parser::Face,
        g: ttf_parser::GlyphId,
        left: i32,
        top: i32,
        width: usize,
        height: usize,
    ) -> Vec<u8> {
        let mut out = vec![0u8; width.saturating_mul(height)];
        if let Some((s, scale_y)) = self.bitmap {
            if let Some(img) = f
                .glyph_raster_image(g, s.height.clamp(1, u16::MAX as i32) as u16)
                .filter(|i| i.pixels_per_em as i32 == s.height)
            {
                let img_top = (img.y as i32)
                    .saturating_add(img.height as i32)
                    .saturating_mul(scale_y);
                let img_left = ((img.x as f64) * self.x_scale as f64).floor() as i32;
                blit_strike_scaled(
                    &img,
                    &mut out,
                    (width as u32, height as u32),
                    (img_left.saturating_sub(left), top.saturating_sub(img_top)),
                    (self.x_scale as f64, scale_y),
                    self.fake_bold,
                );
            }
            return out;
        }
        let scale = self.ppem as f32 / self.units_per_em as f32;
        let mut r = ab_glyph_rasterizer::Rasterizer::new(width, height);
        let mut b = Outline {
            r: &mut r,
            scale,
            x_scale: self.x_scale,
            slant: if self.fake_italic { 0.2 } else { 0.0 },
            dx: left.saturating_neg() as f32,
            baseline: top as f32,
            last: ab_glyph_rasterizer::point(0.0, 0.0),
            start: ab_glyph_rasterizer::point(0.0, 0.0),
        };
        f.outline_glyph(g, &mut b);
        let bold = self.fake_bold;
        r.for_each_pixel_2d(|x, y, v| {
            let v = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            for dx in 0..=(bold as u32) {
                let i = (y as usize)
                    .saturating_mul(width)
                    .saturating_add(x.saturating_add(dx) as usize);
                if x.saturating_add(dx) as usize >= width {
                    continue;
                }
                if let Some(o) = out.get_mut(i) {
                    *o = (*o).max(v);
                }
            }
        });
        out
    }
}

/// An embedded bitmap glyph into the coverage buffer (w x h) at (left, top): 1-bit (row-aligned
/// or packed) and 8-bit gray strikes; other formats are skipped.
fn blit_strike(
    img: &ttf_parser::RasterGlyphImage,
    out: &mut [u8],
    w: u32,
    h: u32,
    left: i32,
    top: i32,
) {
    use ttf_parser::RasterImageFormat as F;
    let (iw, ih) = (img.width as usize, img.height as usize);
    let bit = |at: usize| -> bool {
        img.data
            .get(at >> 3)
            .is_some_and(|b| b & (0x80u8 >> (at & 7)) != 0)
    };
    let row_bytes = iw.saturating_add(7) >> 3;
    for y in 0..ih {
        for x in 0..iw {
            let v = match img.format {
                F::BitmapMono => bit(y
                    .saturating_mul(row_bytes)
                    .saturating_mul(8)
                    .saturating_add(x)),
                F::BitmapMonoPacked => bit(y.saturating_mul(iw).saturating_add(x)),
                F::BitmapGray8 => img
                    .data
                    .get(y.saturating_mul(iw).saturating_add(x))
                    .is_some_and(|&g| g >= 0x80),
                _ => false,
            };
            if !v {
                continue;
            }
            let (px, py) = (left.saturating_add(x as i32), top.saturating_add(y as i32));
            if px < 0 || py < 0 || px as u32 >= w || py as u32 >= h {
                continue;
            }
            let i = (py as usize)
                .saturating_mul(w as usize)
                .saturating_add(px as usize);
            if let Some(o) = out.get_mut(i) {
                *o = 255;
            }
        }
    }
}

/// An embedded bitmap glyph into the coverage buffer `size` at `at`, each pixel `scale` (x, y)
/// pixels, and with `bold` a pixel more to its right.
fn blit_strike_scaled(
    img: &ttf_parser::RasterGlyphImage,
    out: &mut [u8],
    size: (u32, u32),
    at: (i32, i32),
    scale: (f64, i32),
    bold: bool,
) {
    let (iw, ih) = (img.width as usize, img.height as usize);
    let (sx, sy) = scale;
    let mut one = vec![0u8; iw.saturating_mul(ih)];
    blit_strike(img, &mut one, iw as u32, ih as u32, 0, 0);
    let (w, h) = size;
    for y in 0..ih {
        for x in 0..iw {
            if one.get(y.saturating_mul(iw).saturating_add(x)) != Some(&255) {
                continue;
            }
            let x0 = ((x as f64) * sx).floor() as i32;
            let x1 = ((x.saturating_add(1) as f64) * sx).floor() as i32;
            let x1 = x1.max(x0.saturating_add(1)).saturating_add(bold as i32);
            let y0 = (y as i32).saturating_mul(sy);
            for py in y0..y0.saturating_add(sy) {
                let py = at.1.saturating_add(py);
                if py < 0 || py as u32 >= h {
                    continue;
                }
                for px in x0..x1 {
                    let px = at.0.saturating_add(px);
                    if px < 0 || px as u32 >= w {
                        continue;
                    }
                    let i = (py as usize)
                        .saturating_mul(w as usize)
                        .saturating_add(px as usize);
                    if let Some(o) = out.get_mut(i) {
                        *o = 255;
                    }
                }
            }
        }
    }
}

/// A character's glyph in the face's MS symbol cmap (3,0), which ttf_parser's glyph_index skips
/// (it reads only Unicode tables): Wingdings and Symbol have no other Windows cmap. A
/// character below 0x100 is looked up at U+F000 + it first, then as itself ("old pre-Unicode
/// broken TTFs"); None without such a table or a glyph (issue 1676).
// Wine: dlls/win32u/freetype.c get_glyph_index_symbol, freetype_get_glyph_index
fn symbol_cmap_glyph(f: &ttf_parser::Face, c: u32) -> Option<ttf_parser::GlyphId> {
    let sub = f
        .tables()
        .cmap?
        .subtables
        .into_iter()
        .find(|s| s.platform_id == ttf_parser::PlatformId::Windows && s.encoding_id == 0)?;
    let code = if c < 0x100 { c | 0xf000 } else { c };
    sub.glyph_index(code)
        .filter(|g| g.0 != 0)
        .or_else(|| code.checked_sub(0xf000).and_then(|b| sub.glyph_index(b)))
        .filter(|g| g.0 != 0)
}

/// A character's byte in the ANSI code page (1252), None when it has none. The bytes 1252
/// leaves undefined (0x81, 0x8d, 0x8f, 0x90, 0x9d) map to the same code points, as Wine's
/// c_1252 table does. Wine: dlls/win32u/font.c wc_to_index (no default character).
pub fn ansi_byte(c: u32) -> Option<u32> {
    let u = u16::try_from(c).ok()?;
    crate::kernel32::unicode_to_cp1252(u)
        .or_else(|| {
            (u < 0x100 && crate::kernel32::cp1252_to_unicode(u as u8) == u).then_some(u as u8)
        })
        .map(u32::from)
}

/// A glyph's contours as TrueType stores them: points (x, y, on-curve), implied on-curve
/// midpoints and the closing point left out, as FreeType's FT_Outline has them. ttf_parser
/// hands out segments; a quad whose end is the midpoint of its control and the next quad's
/// was an implied point.
#[derive(Default)]
struct RawContours {
    contours: Vec<Vec<(f32, f32, bool)>>,
    last_ctrl: Option<(f32, f32)>,
}

impl RawContours {
    fn push(&mut self, p: (f32, f32, bool)) {
        if let Some(c) = self.contours.last_mut() {
            c.push(p);
        }
    }
}

impl ttf_parser::OutlineBuilder for RawContours {
    fn move_to(&mut self, x: f32, y: f32) {
        self.contours.push(vec![(x, y, true)]);
        self.last_ctrl = None;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.push((x, y, true));
        self.last_ctrl = None;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        if let (Some((cx, cy)), Some(c)) = (self.last_ctrl, self.contours.last_mut()) {
            let (mx, my) = ((cx + x1) / 2.0, (cy + y1) / 2.0);
            if c.len() > 1
                && c.last().is_some_and(|&(px, py, on)| {
                    on && (px - mx).abs() < 1e-3 && (py - my).abs() < 1e-3
                })
            {
                c.pop();
            }
        }
        self.push((x1, y1, false));
        self.push((x, y, true));
        self.last_ctrl = Some((x1, y1));
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        // A CFF outline's cubic controls; FreeType tags them FT_CURVE_TAG_CUBIC, which Wine's
        // outline code treats as off-curve too.
        self.push((x1, y1, false));
        self.push((x2, y2, false));
        self.push((x, y, true));
        self.last_ctrl = None;
    }
    fn close(&mut self) {
        // ttf_parser closes each contour with a segment back to its first point.
        if let Some(c) = self.contours.last_mut() {
            if c.len() > 1 {
                c.pop();
            }
        }
        self.last_ctrl = None;
    }
}

/// A 26.6 point as POINTFX (two FIXEDs: WORD fract, short value). Wine: freetype.c
/// FTVectorToPOINTFX.
fn pointfx(out: &mut Vec<u8>, (x, y): (i64, i64)) {
    for v in [x, y] {
        let value = (v >> 6) as i16;
        let mut fract = ((v & 0x3f) << 10) as u16;
        fract |= (fract >> 6) | (fract >> 12);
        out.extend_from_slice(&fract.to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
    }
}

const TT_POLYGON_TYPE: u32 = 24;
pub(crate) const TT_PRIM_LINE: u16 = 1;
pub(crate) const TT_PRIM_QSPLINE: u16 = 2;
pub(crate) const TT_PRIM_CSPLINE: u16 = 3;

/// A TTPOLYGONHEADER (cb filled in by the caller) at the end of `out`; its offset.
fn polygon_header(out: &mut Vec<u8>, start: (i64, i64)) -> usize {
    let at = out.len();
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&TT_POLYGON_TYPE.to_le_bytes());
    pointfx(out, start);
    at
}

fn put_u16(out: &mut [u8], at: usize, v: u16) {
    put_bytes(out, at, &v.to_le_bytes());
}

fn put_u32(out: &mut [u8], at: usize, v: u32) {
    put_bytes(out, at, &v.to_le_bytes());
}

fn put_bytes(out: &mut [u8], at: usize, v: &[u8]) {
    for (o, b) in out.iter_mut().skip(at).zip(v) {
        *o = *b;
    }
}

/// GGO_NATIVE: TTPOLYGONHEADERs, each followed by TTPOLYCURVEs of lines and quadratic
/// splines. Wine: freetype.c get_native_glyph_outline.
fn native_outline(contours: &[Vec<(i64, i64, bool)>]) -> Vec<u8> {
    let mut out = Vec::new();
    for pts in contours {
        // Contours of one point are left out.
        let n = pts.len();
        let Some(&(sx, sy, _)) = pts.first().filter(|_| n > 1) else {
            continue;
        };
        let pt = |i: usize| pts.get(i).map_or((0, 0), |&(x, y, _)| (x, y));
        let on = |i: usize| pts.get(i).is_some_and(|p| p.2);
        let header = polygon_header(&mut out, (sx, sy));
        let mut i = 1;
        while i < n {
            let kind = if on(i) { TT_PRIM_LINE } else { TT_PRIM_QSPLINE };
            let curve = out.len();
            out.extend_from_slice(&[0; 4]);
            let mut cpfx: u16 = 0;
            loop {
                pointfx(&mut out, pt(i));
                cpfx = cpfx.saturating_add(1);
                i = i.saturating_add(1);
                if !(i < n && on(i) == on(i.saturating_sub(1))) {
                    break;
                }
            }
            // At the end of a contour Windows adds the start point, but only for splines.
            if i >= n && !on(i.saturating_sub(1)) {
                pointfx(&mut out, pt(0));
                cpfx = cpfx.saturating_add(1);
            } else if i < n && on(i) {
                // A spline's closing on-curve point.
                pointfx(&mut out, pt(i));
                cpfx = cpfx.saturating_add(1);
                i = i.saturating_add(1);
            }
            put_u16(&mut out, curve, kind);
            put_u16(&mut out, curve.saturating_add(2), cpfx);
        }
        let cb = out.len().saturating_sub(header) as u32;
        put_u32(&mut out, header, cb);
    }
    out
}

/// GGO_BEZIER: as GGO_NATIVE with the quadratic splines as cubic ones (each three points).
/// Wine: freetype.c get_bezier_glyph_outline.
fn bezier_outline(contours: &[Vec<(i64, i64, bool)>]) -> Vec<u8> {
    let mut out = Vec::new();
    for pts in contours {
        let n = pts.len();
        let Some(&(sx, sy, _)) = pts.first() else {
            continue;
        };
        let pt = |i: usize| pts.get(i).map_or((0, 0), |&(x, y, _)| (x, y));
        let on = |i: usize| pts.get(i).is_some_and(|p| p.2);
        let mid = |a: (i64, i64), b: (i64, i64)| {
            (
                a.0.saturating_add(b.0).saturating_add(1) >> 1,
                a.1.saturating_add(b.1).saturating_add(1) >> 1,
            )
        };
        let header = polygon_header(&mut out, (sx, sy));
        let mut i = 1;
        while i < n {
            let line = on(i);
            let curve = out.len();
            out.extend_from_slice(&[0; 4]);
            let mut cpfx: u16 = 0;
            loop {
                if line {
                    pointfx(&mut out, pt(i));
                    cpfx = cpfx.saturating_add(1);
                } else {
                    let p = pt(i);
                    let prev = i.saturating_sub(1);
                    let c0 = if on(prev) { pt(prev) } else { mid(pt(prev), p) };
                    let next = i.saturating_add(1);
                    let c3 = if next >= n {
                        pt(0)
                    } else if on(next) {
                        pt(next)
                    } else {
                        mid(pt(next), p)
                    };
                    // r1 = 1/3 p0 + 2/3 p1, r2 = 1/3 p2 + 2/3 p1.
                    let third = |v: i64| v.saturating_add(1).checked_div(3).unwrap_or(0);
                    let two = (third(p.0.saturating_mul(2)), third(p.1.saturating_mul(2)));
                    let c1 = (
                        two.0.saturating_add(third(c0.0)),
                        two.1.saturating_add(third(c0.1)),
                    );
                    let c2 = (
                        two.0.saturating_add(third(c3.0)),
                        two.1.saturating_add(third(c3.1)),
                    );
                    pointfx(&mut out, c1);
                    pointfx(&mut out, c2);
                    pointfx(&mut out, c3);
                    cpfx = cpfx.saturating_add(3);
                }
                i = i.saturating_add(1);
                if !(i < n && on(i) == on(i.saturating_sub(1))) {
                    break;
                }
            }
            // A spline's closing point is already its last.
            if i < n && on(i) {
                i = i.saturating_add(1);
            }
            put_u16(
                &mut out,
                curve,
                if line { TT_PRIM_LINE } else { TT_PRIM_CSPLINE },
            );
            put_u16(&mut out, curve.saturating_add(2), cpfx);
        }
        let cb = out.len().saturating_sub(header) as u32;
        put_u32(&mut out, header, cb);
    }
    out
}

/// An sfnt table's bytes in the file: (start, length) for the tag as GetFontData packs it (the
/// four characters little-endian, 'name' = 0x656d616e); 0 is the whole file. None: no such
/// table. Wine: freetype.c freetype_get_font_data (FT_Load_Sfnt_Table).
pub fn sfnt_table(data: &[u8], tag: u32) -> Option<(usize, usize)> {
    if tag == 0 {
        return Some((0, data.len()));
    }
    let be16 = |at: usize| -> Option<usize> {
        let b = data.get(at..at.checked_add(2)?)?;
        Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]) as usize)
    };
    let be32 = |at: usize| -> Option<usize> {
        let b = data.get(at..at.checked_add(4)?)?;
        Some(u32::from_be_bytes(b.try_into().ok()?) as usize)
    };
    let want = tag.to_le_bytes();
    (0..be16(4)?).find_map(|i| {
        let rec = i.checked_mul(16)?.checked_add(12)?;
        (data.get(rec..rec.checked_add(4)?)? == want)
            .then(|| Some((be32(rec.checked_add(8)?)?, be32(rec.checked_add(12)?)?)))?
    })
}

/// FreeType's FT_STYLE_FLAG_BOLD for an sfnt: OS/2 fsSelection bit 5 when there's an OS/2
/// table, else head's macStyle bit 0. Wine: freetype.c get_ntm_flags reads it.
pub fn style_bold(f: &ttf_parser::Face) -> bool {
    let raw = f.raw_face();
    let be16 = |t: &[u8], at: usize| -> Option<u16> {
        let b = t.get(at..at.checked_add(2)?)?;
        Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
    };
    match raw.table(ttf_parser::Tag::from_bytes(b"OS/2")) {
        Some(os2) => be16(os2, 62).is_some_and(|fs| fs & 0x20 != 0),
        None => raw
            .table(ttf_parser::Tag::from_bytes(b"head"))
            .and_then(|h| be16(h, 44))
            .is_some_and(|m| m & 1 != 0),
    }
}

/// OS/2's usDefaultChar (version 2 and later), None without one.
fn os2_default_char(f: &ttf_parser::Face) -> Option<u32> {
    let os2 = f.raw_face().table(ttf_parser::Tag::from_bytes(b"OS/2"))?;
    let be16 = |at: usize| -> Option<u16> {
        let b = os2.get(at..at.checked_add(2)?)?;
        Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]))
    };
    (be16(0)? >= 2).then_some(())?;
    be16(0x58).map(u32::from)
}

/// A glyph's advance in a strike (EBLC/EBDT; the same tables FreeType's sfnt driver reads for
/// an embedded bitmap's metrics). Index subtable formats 1 to 5; image formats with small
/// (1, 2, 8) or big (6, 7, 9) metrics, or the index's (5). None: the glyph isn't in the strike.
fn strike_advance(f: &ttf_parser::Face, ppem: i32, g: ttf_parser::GlyphId) -> Option<i32> {
    let eblc = f.raw_face().table(ttf_parser::Tag::from_bytes(b"EBLC"))?;
    let ebdt = f.raw_face().table(ttf_parser::Tag::from_bytes(b"EBDT"))?;
    // Offsets are checked: a font with bad offsets has no advance here (hmtx's is used).
    let at = |base: usize, plus: usize| base.checked_add(plus);
    let u8_at = |t: &[u8], o: usize| t.get(o).copied();
    let u16_at = |t: &[u8], o: usize| -> Option<u16> {
        Some(u16::from_be_bytes(t.get(o..at(o, 2)?)?.try_into().ok()?))
    };
    let u32_at = |t: &[u8], o: usize| -> Option<usize> {
        Some(u32::from_be_bytes(t.get(o..at(o, 4)?)?.try_into().ok()?) as usize)
    };
    // smallGlyphMetrics and bigGlyphMetrics both have the horizontal advance at byte 4.
    let advance_at = |t: &[u8], o: usize| u8_at(t, at(o, 4)?).map(i32::from);
    let gid = g.0;
    let sizes = u32_at(eblc, 4)?;
    for i in 0..sizes {
        // bitmapSizeTable (48 bytes): ppemY at 45, start and end glyph at 40 and 42.
        let st = at(8, i.checked_mul(48)?)?;
        if i32::from(u8_at(eblc, at(st, 45)?)?) != ppem {
            continue;
        }
        let (first, last) = (u16_at(eblc, at(st, 40)?)?, u16_at(eblc, at(st, 42)?)?);
        if gid < first || gid > last {
            return None;
        }
        let array = u32_at(eblc, st)?;
        for j in 0..u32_at(eblc, at(st, 8)?)? {
            let e = at(array, j.checked_mul(8)?)?;
            let (lo, hi) = (u16_at(eblc, e)?, u16_at(eblc, at(e, 2)?)?);
            if gid < lo || gid > hi {
                continue;
            }
            let sub = at(array, u32_at(eblc, at(e, 4)?)?)?;
            let (index_format, image_format) = (u16_at(eblc, sub)?, u16_at(eblc, at(sub, 2)?)?);
            let image_base = u32_at(eblc, at(sub, 4)?)?;
            let k = usize::from(gid.checked_sub(lo)?);
            let offset = match index_format {
                1 => u32_at(eblc, at(at(sub, 8)?, k.checked_mul(4)?)?)?,
                3 => usize::from(u16_at(eblc, at(at(sub, 8)?, k.checked_mul(2)?)?)?),
                // Constant metrics: imageSize, then bigGlyphMetrics.
                2 => return advance_at(eblc, at(sub, 12)?),
                5 => {
                    let n = u32_at(eblc, at(sub, 20)?)?;
                    let ids = at(sub, 24)?;
                    let listed = (0..n).any(|x| {
                        x.checked_mul(2)
                            .and_then(|o| at(ids, o))
                            .and_then(|o| u16_at(eblc, o))
                            == Some(gid)
                    });
                    return if listed {
                        advance_at(eblc, at(sub, 12)?)
                    } else {
                        None
                    };
                }
                4 => {
                    let n = u32_at(eblc, at(sub, 8)?)?;
                    let pairs = at(sub, 12)?;
                    let pair = (0..n)
                        .filter_map(|x| at(pairs, x.checked_mul(4)?))
                        .find(|&o| u16_at(eblc, o) == Some(gid))?;
                    usize::from(u16_at(eblc, at(pair, 2)?)?)
                }
                _ => return None,
            };
            return match image_format {
                1 | 2 | 6 | 7 | 8 | 9 => advance_at(ebdt, at(image_base, offset)?),
                _ => None,
            };
        }
        return None;
    }
    None
}

/// ttf-parser's outline into the rasteriser: font units to pixels, y down from the cell's top.
struct Outline<'a> {
    r: &'a mut ab_glyph_rasterizer::Rasterizer,
    scale: f32,
    x_scale: f32,
    slant: f32,
    dx: f32,
    baseline: f32,
    last: ab_glyph_rasterizer::Point,
    start: ab_glyph_rasterizer::Point,
}

impl Outline<'_> {
    fn p(&self, x: f32, y: f32) -> ab_glyph_rasterizer::Point {
        let (x, y) = (x * self.scale * self.x_scale, y * self.scale);
        ab_glyph_rasterizer::point(x + y * self.slant + self.dx, self.baseline - y)
    }
}

impl ttf_parser::OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.last = self.p(x, y);
        self.start = self.last;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.r.draw_line(self.last, p);
        self.last = p;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c, p) = (self.p(x1, y1), self.p(x, y));
        self.r.draw_quad(self.last, c, p);
        self.last = p;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1, c2, p) = (self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        self.r.draw_cubic(self.last, c1, c2, p);
        self.last = p;
    }
    fn close(&mut self) {
        if self.last != self.start {
            self.r.draw_line(self.last, self.start);
        }
        self.last = self.start;
    }
}

/// Tests read Wine's own fonts from its source tree (deusex-web third_party/wine).
#[cfg(test)]
pub(crate) fn use_wine_fonts() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../wine/wine-12.0-rc1/fonts");
    *TEST_FONTS_DIR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        vec![dir, "/usr/share/fonts/truetype/liberation".into()];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lf(face: &str, height: i32, weight: i32) -> LogFont {
        LogFont {
            height,
            weight,
            face_name: face.into(),
            ..Default::default()
        }
    }

    // provenance: wine-data dlls/gdi32/tests/font.c test_height_selection (LGPL-2.1-or-later)
    /// Wine's gdi32 font.c test_height_selection: Tahoma's tmHeight, tmAscent, tmDescent,
    /// tmInternalLeading (within one where Windows' isn't exact) and tmExternalLeading.
    #[test]
    fn tahoma_heights_as_windows() {
        use_wine_fonts();
        // face, requested height, height, ascent, descent, internal and external leading, exact
        let rows = [
            (-12, 14, 12, 2, 2, 0, true),
            (-24, 29, 24, 5, 5, 0, true),
            (-48, 58, 48, 10, 10, 0, true),
            (-96, 116, 96, 20, 20, 0, true),
            (-192, 232, 192, 40, 40, 0, true),
            (12, 12, 10, 2, 2, 0, true),
            (24, 24, 20, 4, 4, 0, true),
            (48, 48, 40, 8, 8, 0, true),
            (96, 96, 80, 16, 17, 0, false),
            (192, 192, 159, 33, 33, 0, true),
        ];
        let near = |got: i32, want: i32, exact: bool| {
            if exact {
                got == want
            } else {
                (got - want).abs() <= 1
            }
        };
        for (req, h, a, d, il, el, exact) in rows {
            let r = Realized::new(&lf("Tahoma", req, 400));
            let tm = &r.tm;
            assert!(
                near(tm.height, h, exact)
                    && near(tm.ascent, a, exact)
                    && near(tm.descent, d, exact)
                    && near(tm.internal_leading, il, exact)
                    && tm.external_leading == el,
                "Tahoma({req}): {tm:?}"
            );
            assert_eq!(tm.weight, 400);
        }
    }

    /// Matching: substitutes, bold from the bold face, synthesised italic, a name we don't
    /// know by pitch and family.
    #[test]
    fn faces_match_as_wine() {
        let (f, b, i) = find_face(&lf("Arial", 12, 400));
        assert_eq!(
            (f.family, f.weight, b, i),
            ("Liberation Sans", 400, false, false)
        );
        let (f, b, _) = find_face(&lf("tahoma", 12, 700));
        assert_eq!((f.file, b), ("tahomabd.ttf", false));
        let mut l = lf("Tahoma", 12, 400);
        l.italic = 1;
        let (f, _, i) = find_face(&l);
        assert_eq!((f.file, i), ("tahoma.ttf", true));
        let mut l = lf("No Such Font", 12, 400);
        l.pitch_and_family = FF_ROMAN;
        assert_eq!(find_face(&l).0.family, "Liberation Serif");
        l.pitch_and_family = FIXED_PITCH;
        assert_eq!(find_face(&l).0.family, "Liberation Mono");
        assert_eq!(find_face(&lf("", 0, 0)).0.family, "Liberation Sans");
        assert_eq!(find_face(&lf("MS Shell Dlg", 0, 0)).0.family, "Tahoma");
        l.charset = SYMBOL_CHARSET;
        l.face_name = "Nope".into();
        assert_eq!(find_face(&l).0.family, "Symbol");
    }

    /// Every Wine font in FACES is a font, with the family, weight and pitch the table says.
    /// The file's own values for METRICS's fields, read from its tables as FreeType does.
    fn file_metrics(data: &[u8]) -> Metrics {
        let f = ttf_parser::Face::parse(data, 0).unwrap();
        let table = |t: &[u8; 4]| f.raw_face().table(ttf_parser::Tag::from_bytes(t)).unwrap();
        let be = |t: &[u8], o: usize| u16::from_be_bytes([t[o], t[o + 1]]);
        let (head, hhea, os2) = (table(b"head"), table(b"hhea"), table(b"OS/2"));
        Metrics {
            upem: be(head, 18) as i64,
            win_ascent: be(os2, 74) as i64,
            win_descent: (be(os2, 76) as i16 as i64).abs(),
            hhea_ascent: be(hhea, 4) as i16 as i64,
            hhea_descent: be(hhea, 6) as i16 as i64,
            line_gap: be(hhea, 8) as i16 as i64,
            avg_width: be(os2, 2) as i16 as i64,
            x_min: be(head, 36) as i16 as i64,
            x_max: be(head, 40) as i16 as i64,
            first_char: be(os2, 64) as u32,
            last_char: be(os2, 66) as u32,
        }
    }

    #[test]
    fn faces_have_metrics() {
        for face in FACES {
            assert!(
                METRICS.iter().any(|(f, _)| *f == face.file),
                "{}",
                face.file
            );
        }
    }

    /// FACES and METRICS agree with the files: family, weight, slant and every metric. Wine's
    /// fonts always; Liberation's where the system has Liberation 2.1.5 (Debian's
    /// fonts-liberation), the version we ship.
    #[test]
    fn fonts_table_matches_files() {
        use_wine_fonts();
        let mut checked = 0;
        for face in FACES {
            let Some(data) = font_file(face) else {
                assert!(!face.wine, "{}: Wine's font missing", face.file);
                continue;
            };
            let f = ttf_parser::Face::parse(&data, 0).unwrap();
            let family = f
                .names()
                .into_iter()
                .filter(|n| n.name_id == ttf_parser::name_id::FAMILY && n.is_unicode())
                .find_map(|n| n.to_string())
                .unwrap_or_default();
            assert!(
                eq_nocase(&family, face.family),
                "{}: family {family}",
                face.file
            );
            let weight = f.tables().os2.map_or(400, |o| o.weight().to_number());
            assert_eq!(weight, face.weight, "{}: weight", face.file);
            assert_eq!(f.is_italic(), face.italic, "{}: italic", face.file);
            assert_eq!(style_bold(&f), face.bold, "{}: bold style flag", face.file);
            assert_eq!(file_metrics(&data), metrics(face), "{}: metrics", face.file);
            checked += 1;
        }
        assert!(checked >= 11);
    }

    /// Text rasterises to ink inside the cell: an "H" at -16 has its stems and nothing outside.
    #[test]
    fn rasterizes_glyphs_in_their_cell() {
        use_wine_fonts();
        let r = Realized::new(&lf("Tahoma", -16, 400));
        let (w, h, cov) = r.rasterize(&['H' as u32]);
        assert_eq!(h as i32, r.tm.height);
        assert!(w >= 8 && w <= 14, "width {w}");
        let ink = cov.iter().filter(|&&v| v == 255).count();
        assert!(ink > 20, "ink {ink}");
        assert!(cov.iter().all(|&v| v == 0 || v == 255), "1-bit by default");
        // Above the cap height (the top rows) and below the baseline is empty.
        let row = |y: u32| &cov[(y * w) as usize..((y + 1) * w) as usize];
        assert!(row(0).iter().all(|&v| v == 0));
        assert!(row(h - 1).iter().all(|&v| v == 0));
        let (w2, _) = r.extent(&['H' as u32, 'H' as u32]);
        assert_eq!(w2, 2 * w as i32);
    }

    /// The bitmap-only faces draw from their strikes: System at 16 (the DC default) and MS Sans
    /// Serif at its 13-pixel strike, ink on and above the baseline for an "H".
    #[test]
    fn bitmap_faces_draw_their_strikes() {
        use_wine_fonts();
        for (face, height, weight) in [
            ("System", 16, 700),
            ("MS Sans Serif", -13, 400),
            ("Courier", -13, 400),
        ] {
            let r = Realized::new(&lf(face, height, weight));
            let (w, h, cov) = r.rasterize(&['H' as u32]);
            let ink: Vec<u32> = (0..w * h)
                .filter(|&i| cov[i as usize] == 255)
                .map(|i| i / w)
                .collect();
            assert!(ink.len() > 8, "{face}: ink {}", ink.len());
            assert!(
                ink.iter().all(|&y| (y as i32) < r.tm.ascent),
                "{face}: below the baseline"
            );
        }
    }

    // provenance-begin: wine-data dlls/gdi32/tests/font.c test_bitmap_font_metrics, test_stock_fonts, test_fake_bold_font (LGPL-2.1-or-later)
    /// The strike a height gets and its scale (Wine: font.c find_best_matching_face and
    /// select_font): the largest at or below the request, else the smallest above; a negative
    /// height is the strike's height less its internal leading.
    #[test]
    fn bitmap_strike_selection_as_wine() {
        let sans = FACES.iter().find(|f| f.family == "MS Sans Serif").unwrap();
        let courier = FACES.iter().find(|f| f.family == "Courier").unwrap();
        for (face, req, height, scale) in [
            (sans, 0, 13, 1),
            (sans, 12, 13, 1),
            (sans, 13, 13, 1),
            (sans, 15, 13, 1),
            (sans, 16, 16, 1),
            (sans, 18, 16, 1),
            (sans, 20, 20, 1),
            (sans, 26, 20, 1),
            (sans, -11, 13, 1),
            (sans, -13, 16, 1),
            (sans, -16, 20, 1),
            (courier, 12, 13, 1),
            (courier, 26, 13, 2),
            (courier, 39, 13, 3),
        ] {
            let (s, sc) = select_strike(strikes(face), req).unwrap();
            assert_eq!((s.height, sc), (height, scale), "{} at {req}", face.family);
        }
        assert!(select_strike(strikes(&TAHOMA), 12).is_none());
    }

    /// Wine's gdi32 font.c test_bitmap_font_metrics rows (96 dpi, code page 1252) for the sizes
    /// Wine's .fon files have, and test_stock_fonts' heights: ANSI_VAR_FONT (MS Sans Serif 12),
    /// ANSI_FIXED_FONT (Courier 12) and SYSTEM_FONT (System 16) are 13, 13 and 16 high.
    #[test]
    fn bitmap_font_metrics_as_wine() {
        // face, weight, height, ascent, descent, internal and external leading, average and
        // maximum width, first, last, default and break characters
        for (face, weight, height, ascent, descent, il, el, ave, max, first, last, def, brk) in [
            (
                "MS Sans Serif",
                400,
                13,
                11,
                2,
                2,
                0,
                5,
                11,
                0x20,
                0xff,
                0x81,
                0x20,
            ),
            (
                "MS Sans Serif",
                400,
                16,
                13,
                3,
                3,
                0,
                7,
                14,
                0x20,
                0xff,
                0x81,
                0x20,
            ),
            (
                "MS Sans Serif",
                400,
                20,
                16,
                4,
                4,
                0,
                8,
                16,
                0x20,
                0xff,
                0x81,
                0x20,
            ),
            // Windows' System is 14 wide at most; Wine's vgasys.fon 15.
            (
                "System", 700, 16, 13, 3, 3, 0, 7, 15, 0x20, 0xff, 0x80, 0x20,
            ),
            (
                "Fixedsys", 400, 15, 12, 3, 3, 0, 8, 8, 0x20, 0xff, 0x80, 0x20,
            ),
        ] {
            let r = Realized::new(&lf(face, height, 0));
            let tm = &r.tm;
            assert_eq!(
                (tm.weight, tm.height, tm.ascent, tm.descent),
                (weight, height, ascent, descent),
                "{face} {height}"
            );
            assert_eq!(
                (tm.internal_leading, tm.external_leading),
                (il, el),
                "{face} {height}"
            );
            assert_eq!((tm.ave_char_width, tm.max_char_width), (ave, max), "{face}");
            assert_eq!(
                (tm.first_char, tm.last_char, tm.default_char, tm.break_char),
                (first, last, def, brk),
                "{face}"
            );
            assert_eq!(
                tm.pitch_and_family & 0x06,
                0,
                "{face}: not TMPF_VECTOR/TRUETYPE"
            );
            assert_eq!(tm.overhang, 0);
        }
        for (face, height, weight, want) in [
            ("MS Sans Serif", 12, 400, 13),
            ("Courier", 12, 400, 13),
            ("System", 16, 700, 16),
        ] {
            assert_eq!(
                Realized::new(&lf(face, height, weight)).tm.height,
                want,
                "{face}"
            );
        }
    }

    /// Wine's test_fake_bold_font (bitmap half) and scale_font_metrics: Courier bold is a
    /// pixel wider and overhangs one; doubled (height 26) the widths double first.
    #[test]
    fn bitmap_fake_bold_and_scaling_as_wine() {
        use_wine_fonts();
        for (height, diff) in [(0, 1), (26, 2)] {
            let normal = Realized::new(&lf("Courier", height, 400));
            let bold = Realized::new(&lf("Courier", height, 700));
            assert!(bold.fake_bold);
            let (n, b) = (&normal.tm, &bold.tm);
            assert_eq!((n.height, n.ascent), (b.height, b.ascent));
            assert_eq!(b.ave_char_width - n.ave_char_width, diff, "at {height}");
            assert_eq!(b.max_char_width - n.max_char_width, diff, "at {height}");
            assert_eq!((n.overhang, b.overhang), (0, 1));
            let (wn, wb) = (normal.advances(&['v' as u32]), bold.advances(&['v' as u32]));
            assert_eq!(wn[0] + 1, wb[0], "GetCharWidth at {height}");
        }
        let x2 = Realized::new(&lf("Courier", 26, 400));
        assert_eq!((x2.tm.height, x2.tm.ascent, x2.tm.descent), (26, 22, 4));
        assert_eq!(x2.advances(&['A' as u32]), vec![16]);
    }
    // provenance-end

    /// OUT_TT_ONLY_PRECIS takes no bitmap face (Wine: font_SelectFont's can_use_bitmap).
    #[test]
    fn tt_only_precision_skips_bitmap_faces() {
        // Compare the same face list in both selections, even if another test adds
        // and removes sserife.fon in between (issue 790).
        crate::test_util::in_own_process(
            concat!(module_path!(), "::tt_only_precision_skips_bitmap_faces"),
            || {
                let mut l = lf("MS Sans Serif", 12, 400);
                let normal = Realized::new(&l);
                assert_eq!(normal.face.family, "MS Sans Serif");
                assert!(normal.bitmap.is_some());
                l.out_precision = OUT_TT_ONLY_PRECIS;
                let r = Realized::new(&l);
                assert!(r.bitmap.is_none());
                assert_ne!(r.face.family, "MS Sans Serif");
            },
        );
    }

    // provenance: wine-data/fact fonts/*.fon via sfnt2fon (Wine's FNT char tables) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// The strike rows against the .ttf files sfnt2fon builds the .fon files from: a strike of
    /// that size whose EBLC ascender is the row's, the widest advance over 0x20..=0xff (code
    /// page 1252) the row's maximum width, and MS Sans Serif's "A" as Wine's FNT tables have
    /// it (7, 9 and 11).
    #[test]
    fn bitmap_strikes_match_files() {
        use_wine_fonts();
        for (file, rows) in STRIKES {
            let face = FACES.iter().find(|f| f.file == *file).unwrap();
            let data = font_file(face).unwrap();
            let f = ttf_parser::Face::parse(&data, 0).unwrap();
            let eblc = f
                .raw_face()
                .table(ttf_parser::Tag::from_bytes(b"EBLC"))
                .unwrap();
            let n = u32::from_be_bytes(eblc[4..8].try_into().unwrap()) as usize;
            for s in *rows {
                let table = (0..n)
                    .map(|i| &eblc[8 + 48 * i..8 + 48 * (i + 1)])
                    .find(|t| t[45] as i32 == s.height)
                    .unwrap_or_else(|| panic!("{file}: no {} strike", s.height));
                assert_eq!(
                    table[16] as i8 as i32, s.ascent,
                    "{file} {}: ascent",
                    s.height
                );
                let r = Realized::new(&LogFont {
                    height: s.height,
                    face_name: face.family.into(),
                    ..Default::default()
                });
                let cp1252: Vec<u32> = (0x20u8..=0xff)
                    .map(|b| crate::kernel32::cp1252_to_unicode(b) as u32)
                    .collect();
                let widest = r.advances(&cp1252).into_iter().max().unwrap();
                assert_eq!(widest, s.max_width, "{file} {}: max width", s.height);
            }
        }
        let sans = FACES.iter().find(|f| f.family == "MS Sans Serif").unwrap();
        let a: Vec<i32> = strikes(sans)
            .iter()
            .map(|s| Realized::new(&lf("MS Sans Serif", s.height, 0)).advances(&['A' as u32])[0])
            .collect();
        assert_eq!(a, vec![7, 9, 11]);
    }

    /// Natively the fonts come from THESEUS_FONTS when the program's tree has none.
    #[test]
    fn fonts_from_the_shared_directory() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::fonts_from_the_shared_directory"),
            || {
                let face = FACES.iter().find(|f| f.file == "tahoma.ttf").unwrap();
                let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../wine/wine-12.0-rc1/fonts");
                unsafe { envvar::set_var(FONTS_ENV, &dir) };
                assert!(font_file(face).is_some());
                let other = FACES
                    .iter()
                    .find(|f| f.file == "LiberationSans-Regular.ttf")
                    .unwrap();
                // Not in that directory (nor the tree): none, and no panic.
                assert!(font_file(other).is_none());
            },
        );
    }
}
