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
        FF_DECORATIVE,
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
    match REPLACED.iter().find(|r| eq_nocase(r, asked)) {
        Some(r) => r.to_string(),
        None => face.family.to_string(),
    }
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
    let want_bold = lf.weight >= FW_SEMIBOLD as i32;
    let want_italic = lf.italic != 0;
    let mut name = lf.face_name.trim();
    if let Some(&(_, to)) = SUBSTITUTES.iter().find(|(from, _)| eq_nocase(from, name)) {
        name = to;
    }
    fn family(name: &str) -> impl Iterator<Item = &'static Face> + '_ {
        FACES.iter().filter(move |f| eq_nocase(f.family, name))
    }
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
    // The face closest in boldness and slant; what it lacks is simulated.
    let best = family(name)
        .min_by_key(|f| {
            let bold = f.weight >= FW_SEMIBOLD;
            ((bold != want_bold) as u32) << 1 | (f.italic != want_italic) as u32
        })
        .unwrap_or(&TAHOMA);
    let fake_bold = want_bold && best.weight < FW_SEMIBOLD;
    let fake_italic = want_italic && !best.italic;
    (best, fake_bold, fake_italic)
}

// --- font files ------------------------------------------------------------------------------

/// The fonts directory as a DOS path (resolved like any of the program's paths).
const FONTS_DIR: &str = "C:\\windows\\Fonts";

static FILES: Mutex<Option<HashMap<&'static str, Option<Arc<Vec<u8>>>>>> = Mutex::new(None);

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
    match std::env::var_os(FONTS_ENV) {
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
}

/// A LOGFONT realised: its face, size and metrics (what a DC with the font selected measures
/// and draws with).
pub struct Realized {
    pub face: &'static Face,
    data: std::sync::OnceLock<Option<Arc<Vec<u8>>>>,
    pub lf: LogFont,
    pub ppem: i64,
    pub units_per_em: i64,
    /// em_scale: ppem / units_per_em, 16.16.
    em_scale: i64,
    /// Horizontal scale from lfWidth (1.0: none).
    pub x_scale: f32,
    pub fake_bold: bool,
    pub fake_italic: bool,
    pub tm: TextMetric,
}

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
        .unwrap_or(Metrics {
            upem: 2048,
            ..Default::default()
        })
}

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
        let m = metrics(face);
        let ppem = calc_ppem_for_height(&m, lf.height);
        let units_per_em = m.upem.max(1);
        let em_scale = mul_div(ppem, 1 << 16, units_per_em);
        let mut r = Realized {
            face,
            data: std::sync::OnceLock::new(),
            lf: lf.clone(),
            ppem,
            units_per_em,
            em_scale,
            x_scale: 1.0,
            fake_bold,
            fake_italic,
            tm: TextMetric::default(),
        };
        r.tm = r.text_metrics(&m);
        // lfWidth: the average character width asked for, the glyphs stretched to it
        // (Wine: freetype.c, font->scale_x from lfWidth over the face's average width).
        if lf.width > 0 && r.tm.ave_char_width > 0 {
            r.x_scale = lf.width as f32 / r.tm.ave_char_width as f32;
            r.tm.ave_char_width = lf.width;
            r.tm.max_char_width = (r.tm.max_char_width as f32 * r.x_scale).round() as i32;
        }
        r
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

    /// Wine: dlls/win32u/freetype.c freetype_set_outline_text_metrics (the TEXTMETRIC part).
    fn text_metrics(&self, m: &Metrics) -> TextMetric {
        let (hhea_ascent, hhea_descent, line_gap) = (m.hhea_ascent, m.hhea_descent, m.line_gap);
        let (ascent, descent) = if m.win_ascent.saturating_add(m.win_descent) == 0 {
            (hhea_ascent, hhea_descent.saturating_neg())
        } else {
            (m.win_ascent, m.win_descent)
        };
        let mut tm = TextMetric::default();
        tm.ascent = self.scale(ascent) as i32;
        tm.descent = self.scale(descent) as i32;
        tm.internal_leading = self.scale(
            ascent
                .saturating_add(descent)
                .saturating_sub(self.units_per_em),
        ) as i32;
        tm.height = tm.ascent.saturating_add(tm.descent);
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
        } else {
            tm.first_char = first.min(0xffff) as u16;
            tm.last_char = last.min(0xffff) as u16;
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

    /// The glyph for a character (0: .notdef, as a missing character draws).
    pub fn glyph(&self, f: &ttf_parser::Face, c: u32) -> ttf_parser::GlyphId {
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
            .unwrap_or(ttf_parser::GlyphId(0))
    }

    /// A character's advance in pixels (rounded as GDI's integer widths are).
    pub fn advance(&self, f: &ttf_parser::Face, c: u32) -> i32 {
        let g = self.glyph(f, c);
        let adv = f.glyph_hor_advance(g).unwrap_or(0) as i64;
        let px = (adv as f64 * self.ppem as f64 / self.units_per_em as f64) * self.x_scale as f64;
        let px = px.round() as i32;
        // A synthesised bold glyph is a pixel wider (Wine: freetype.c, fake bold's
        // emboldening adds to the advance).
        if self.fake_bold {
            px.saturating_add(1)
        } else {
            px
        }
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
        self.rasterize_dx(text, None)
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
    pub fn rasterize_dx(&self, text: &[u32], dx: Option<&[i32]>) -> (u32, u32, Vec<u8>) {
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
        let w = advances.iter().fold(0i32, |w, &a| w.saturating_add(a));
        let h = self.tm.height;
        let (w, h) = (w.max(0) as u32, h.max(0) as u32);
        let mut out = vec![0u8; (w as usize).saturating_mul(h as usize)];
        let Some(data) = self.data() else {
            return (w, h, out);
        };
        let Ok(f) = ttf_parser::Face::parse(&data, 0) else {
            return (w, h, out);
        };
        let scale = self.ppem as f32 / self.units_per_em as f32;
        let antialias = matches!(self.lf.quality, 4 | 5 | 6); // ANTIALIASED, CLEARTYPE, CLEARTYPE_NATURAL
        let slant = if self.fake_italic { 0.2 } else { 0.0 };
        let mut pen_x = 0i32;
        // Embedded bitmaps (EBDT) where a strike is the font's size, for 1-bit text with no
        // transform, as FreeType loads them (Wine: freetype.c get_glyph_outline, FT_LOAD_NO_BITMAP
        // only for other formats or matrices). MS Sans Serif, System, Courier, Fixedsys and Small
        // Fonts are only bitmaps (their outlines are empty).
        let strikes_ok = !antialias && self.x_scale == 1.0 && !self.fake_bold && !self.fake_italic;
        let ppem = self.ppem.clamp(1, u16::MAX as i64) as u16;
        for (&c, &adv) in text.iter().zip(&advances) {
            let g = self.glyph(&f, c);
            let image = f.glyph_raster_image(g, ppem);
            let exact = image.filter(|i| strikes_ok && i.pixels_per_em == ppem);
            let bbox = f.glyph_bounding_box(g);
            // No exact strike and no outline: the nearest strike, where FreeType would draw
            // nothing (faked!: a bitmap font at a size it lacks).
            let nearest = image.filter(|_| exact.is_none() && bbox.is_none());
            if nearest.is_some() {
                crate::faked::faked!(
                    "gdi32",
                    "a bitmap-only font at a size without a strike: its nearest strike drawn"
                );
            }
            if let Some(img) = exact.or(nearest) {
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
        (w, h, out)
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

    /// Natively the fonts come from THESEUS_FONTS when the program's tree has none.
    #[test]
    fn fonts_from_the_shared_directory() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::fonts_from_the_shared_directory"),
            || {
                let face = FACES.iter().find(|f| f.file == "tahoma.ttf").unwrap();
                let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../wine/wine-12.0-rc1/fonts");
                unsafe { std::env::set_var(FONTS_ENV, &dir) };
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
