//! The locales as msvcrt lays them out for code that reads them directly (Wine-built msvcp71
//! reads threadlocinfo's fields): _get_current_locale, _free_locale, the ___lc_* accessors,
//! localeconv and __pctype_func, plus msvcr80's invalid-parameter handler.
//!
//! The C locale's threadlocinfo is built once in guest memory with Wine's values
//! (tools/wineprobe/msvcrt_batch6, recorded under Wine 12). setlocale's named locales (issue
//! 0609: "English", "German_Germany.1252", per-category mixes) are matched by locale_wine.rs
//! and laid out here from kernel32's carried locale data (named_locinfo), one threadlocinfo per
//! distinct locale, kept for the process. Every thread shares the current one (setlocale is
//! process-wide; _configthreadlocale's per-thread locales aren't modelled).

// provenance: wine-data dlls/msvcrt/locale.c cloc_lconv cloc_time_data create_locinfo (C locale layout and values), msvcr*.spec export lists (LGPL-2.1-or-later)
// provenance: wine-informed dlls/msvcrt/locale.c localeconv __lconv_init grab_locinfo _get_current_locale _free_locale (LGPL-2.1-or-later)

use runtime::Context;

use std::collections::HashMap;
use std::sync::Mutex;

use super::locale_wine::{self as lw, Spec};
use super::{block, galloc, gstr, state, write_ptr};

/// struct threadlocaleinfostruct (msvcrt before msvcr140) field offsets. The fields up to
/// lc_category are ints and LC_IDs at the same offsets in 32- and 64-bit programs; from
/// lc_category on they follow the pointer size `ps` (4 or 8): lc_category[6] { locale, wlocale,
/// refcount, wrefcount }, lc_clike, mb_cur_max, then ten pointers (issue 0914: the 32-bit
/// offsets overran the block in x64 programs).
// Wine: include/msvcrt/corecrt.h (struct threadlocaleinfostruct, _MSVCR_VER < 140; lc_handle is
// __msvcrt_ulong, 4 bytes in Win64 too). Offsets are ABI facts.
mod li {
    pub const REFCOUNT: u32 = 0;
    pub const CODEPAGE: u32 = 4;
    pub const COLLATE_CP: u32 = 8;
    pub const HANDLE: u32 = 12; // [6] LCID
    pub const ID: u32 = 36; // [6] LC_ID { wLanguage, wCountry, wCodePage }
    const CATEGORY: u32 = 72;

    /// lc_category[cat]; its refcount pointer is at + 2 * ps, wrefcount at + 3 * ps.
    pub fn category(ps: u32, cat: u32) -> u32 {
        CATEGORY.wrapping_add(cat.wrapping_mul(4).wrapping_mul(ps))
    }
    pub fn clike(ps: u32) -> u32 {
        category(ps, 6)
    }
    pub fn mb_cur_max(ps: u32) -> u32 {
        clike(ps).wrapping_add(4)
    }
    /// The i-th pointer after mb_cur_max.
    fn ptr(ps: u32, i: u32) -> u32 {
        clike(ps).wrapping_add(8).wrapping_add(i.wrapping_mul(ps))
    }
    pub fn lconv_intl_refcount(ps: u32) -> u32 {
        ptr(ps, 0)
    }
    pub fn lconv_num_refcount(ps: u32) -> u32 {
        ptr(ps, 1)
    }
    pub fn lconv_mon_refcount(ps: u32) -> u32 {
        ptr(ps, 2)
    }
    pub fn lconv(ps: u32) -> u32 {
        ptr(ps, 3)
    }
    pub fn ctype1_refcount(ps: u32) -> u32 {
        ptr(ps, 4)
    }
    pub fn ctype1(ps: u32) -> u32 {
        ptr(ps, 5)
    }
    pub fn pctype(ps: u32) -> u32 {
        ptr(ps, 6)
    }
    pub fn pclmap(ps: u32) -> u32 {
        ptr(ps, 7)
    }
    pub fn pcumap(ps: u32) -> u32 {
        ptr(ps, 8)
    }
    pub fn time(ps: u32) -> u32 {
        ptr(ps, 9)
    }
    pub fn size(ps: u32) -> u32 {
        ptr(ps, 10)
    }
}

/// threadmbcinfostruct: refcount, mbcodepage, ismbcodepage, mblcid, mbulinfo[6],
/// mbctype[257], mbcasemap[256].
mod mb {
    pub const REFCOUNT: u32 = 0;
    pub const CODEPAGE: u32 = 4;
    pub const LCID: u32 = 12;
    pub const CTYPE: u32 = 28;
    pub const CASEMAP: u32 = 285;
    pub const SIZE: u32 = 544;
}

/// __lc_time_data (msvcrt.dll, msvcr71..msvcr90): str[43], lcid, unk, refcount, wstr[43], with
/// pointers of `ps` bytes (wstr aligned to them).
// Wine: dlls/msvcrt/msvcrt.h (struct __lc_time_data). Offsets are ABI facts.
pub(super) mod td {
    pub fn str(ps: u32, i: u32) -> u32 {
        i.wrapping_mul(ps)
    }
    pub fn lcid(ps: u32) -> u32 {
        43u32.wrapping_mul(ps)
    }
    pub fn unk(ps: u32) -> u32 {
        lcid(ps).wrapping_add(4)
    }
    pub fn refcount(ps: u32) -> u32 {
        lcid(ps).wrapping_add(8)
    }
    pub fn wstr(ps: u32, i: u32) -> u32 {
        let at = lcid(ps).wrapping_add(12);
        let mask = ps.wrapping_sub(1);
        let at = at.wrapping_add(mask) & !mask;
        at.wrapping_add(i.wrapping_mul(ps))
    }
    pub fn size(ps: u32) -> u32 {
        wstr(ps, 43)
    }
}

/// The C locale's names (Wine: dlls/msvcrt/locale.c cloc_time_data).
const TIME_NAMES: [&str; 43] = [
    "Sun",
    "Mon",
    "Tue",
    "Wed",
    "Thu",
    "Fri",
    "Sat",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Jan",
    "Feb",
    "Mar",
    "Apr",
    "May",
    "Jun",
    "Jul",
    "Aug",
    "Sep",
    "Oct",
    "Nov",
    "Dec",
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
    "AM",
    "PM",
    "MM/dd/yy",
    "dddd, MMMM dd, yyyy",
    "HH:mm:ss",
];

/// Code page 1252's lower-case letters with or without an upper case (mbctype's _SBLOW).
pub(super) fn is_lower_1252(c: u8) -> bool {
    c.is_ascii_lowercase()
        || matches!(c, 0x83 | 0x9a | 0x9c | 0x9e | 0xaa | 0xb5 | 0xba | 0xdf..=0xf6 | 0xf8..=0xff)
}

/// The upper case of a 1252 lower-case letter, itself when it has none.
fn upper_1252(c: u8) -> u8 {
    (0..=255u8)
        .find(|&u| u != c && super::string::lower_ansi(u) == c)
        .unwrap_or(c)
}

/// A NUL-terminated wide copy of `s`, allocated once per text.
fn wstr(ctx: &mut Context, s: &str) -> u32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    let n = u32::try_from(units.len()).unwrap_or(0);
    let a = galloc(ctx, n.wrapping_add(1).wrapping_mul(2));
    for (i, u) in units.iter().enumerate() {
        ctx.memory
            .write::<u16>(a.wrapping_add((i as u32).wrapping_mul(2)), *u);
    }
    a
}

/// The shared C-locale threadlocinfo (with its lconv, maps and time data), built once.
// Wine: dlls/msvcrt/locale.c create_locinfo for "C": lc_codepage 0, lc_collate_cp 0, handles 0,
// categories 1-5 named "C" with a refcount (LC_ALL's name NULL), lc_clike 1, mb_cur_max 1,
// cloc_lconv, ctype1 NULL with pctype the C table, cloc_clmap/cloc_cumap, cloc_time_data.
/// The current locale's __lc_time_data (threadlocinfo's lc_time_curr).
pub(super) fn time_data(ctx: &mut Context) -> u32 {
    let l = current(ctx);
    let ps = super::ptr_size(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::time(ps)))
}

fn locinfo(ctx: &mut Context) -> u32 {
    let ps = super::ptr_size(ctx);
    block(ctx, "c_locinfo", li::size(ps), |ctx, a| {
        if super::version::msvcr_ver() >= 100 {
            crate::faked::faked!(
                kind: "differs",
                "msvcrt",
                "threadlocinfo: msvcr100+'s layout (lc_name, wide lconv, time data) isn't modelled; msvcrt/msvcr90's is used"
            );
        }
        ctx.memory.write::<i32>(a.wrapping_add(li::REFCOUNT), 1);
        let c = super::static_str(ctx, "C");
        for cat in 1..6u32 {
            let at = a.wrapping_add(li::category(ps, cat));
            let refcount = galloc(ctx, 4);
            ctx.memory.write::<i32>(refcount, 1);
            write_ptr(ctx, at, c);
            write_ptr(ctx, at.wrapping_add(ps.wrapping_mul(2)), refcount);
        }
        ctx.memory.write::<i32>(a.wrapping_add(li::clike(ps)), 1);
        ctx.memory
            .write::<i32>(a.wrapping_add(li::mb_cur_max(ps)), 1);
        // struct lconv: ten strings, then eight CHAR_MAX chars (pointer-sized strides).
        let chars = lconv_chars(ctx);
        let lconv = galloc(ctx, chars.wrapping_add(8));
        let dot = super::static_str(ctx, ".");
        let empty = super::static_str(ctx, "");
        write_ptr(ctx, lconv, dot);
        for i in 1..10u32 {
            write_ptr(ctx, lconv.wrapping_add(i.wrapping_mul(ps)), empty);
        }
        for i in 0..8u32 {
            ctx.memory
                .write::<u8>(lconv.wrapping_add(chars).wrapping_add(i), 127);
        }
        write_ptr(ctx, a.wrapping_add(li::lconv(ps)), lconv);
        let pctype = super::string::pctype_table(ctx);
        write_ptr(ctx, a.wrapping_add(li::pctype(ps)), pctype);
        let (lmap, umap) = (galloc(ctx, 256), galloc(ctx, 256));
        for c in 0..=255u8 {
            let l = if c.is_ascii_uppercase() {
                c.wrapping_add(32)
            } else {
                c
            };
            let u = if c.is_ascii_lowercase() {
                c.wrapping_sub(32)
            } else {
                c
            };
            ctx.memory.write::<u8>(lmap.wrapping_add(u32::from(c)), l);
            ctx.memory.write::<u8>(umap.wrapping_add(u32::from(c)), u);
        }
        write_ptr(ctx, a.wrapping_add(li::pclmap(ps)), lmap);
        write_ptr(ctx, a.wrapping_add(li::pcumap(ps)), umap);
        let time = galloc(ctx, td::size(ps));
        for (i, name) in TIME_NAMES.iter().enumerate() {
            let s = super::static_str(ctx, name);
            let w = wstr(ctx, name);
            let i = i as u32;
            write_ptr(ctx, time.wrapping_add(td::str(ps, i)), s);
            write_ptr(ctx, time.wrapping_add(td::wstr(ps, i)), w);
        }
        // Wine: cloc_time_data's lcid MAKELCID(LANG_ENGLISH) (0x9, recorded: msvcrt_batch6).
        // Microsoft's msvcr71 (7.10.3052.4, run natively: crtcov's tools/wineprobe/msvcrt_ms.c)
        // stores 0x409: Microsoft's value for that runtime.
        let lcid = if super::version::msvcr_ver() == 71 {
            0x409
        } else {
            0x9
        };
        ctx.memory
            .write::<u32>(time.wrapping_add(td::lcid(ps)), lcid);
        ctx.memory.write::<i32>(time.wrapping_add(td::unk(ps)), 1);
        ctx.memory
            .write::<i32>(time.wrapping_add(td::refcount(ps)), 1);
        write_ptr(ctx, a.wrapping_add(li::time(ps)), time);
    })
}

/// The shared threadmbcinfo of code page 1252, built once.
// Wine: dlls/msvcrt/mbcs.c create_mbcinfo for 1252: mbcodepage 1252, not a multibyte code page,
// mblcid 1033, mbctype's _SBUP (0x10)/_SBLOW (0x20) for the code page's letters and mbcasemap
// swapping their case.
fn mbcinfo(ctx: &mut Context) -> u32 {
    block(ctx, "c_mbcinfo", mb::SIZE, |ctx, a| {
        ctx.memory.write::<i32>(a.wrapping_add(mb::REFCOUNT), 1);
        ctx.memory.write::<i32>(a.wrapping_add(mb::CODEPAGE), 1252);
        ctx.memory.write::<i32>(a.wrapping_add(mb::LCID), 1033);
        for c in 0..=255u8 {
            let lower = super::string::lower_ansi(c);
            let (flag, map) = if lower != c {
                (0x10, lower)
            } else if is_lower_1252(c) {
                (0x20, upper_1252(c))
            } else {
                (0, 0)
            };
            let i = u32::from(c);
            ctx.memory.write::<u8>(
                a.wrapping_add(mb::CTYPE).wrapping_add(i).wrapping_add(1),
                flag,
            );
            ctx.memory
                .write::<u8>(a.wrapping_add(mb::CASEMAP).wrapping_add(i), map);
        }
    })
}

fn add(ctx: &mut Context, at: u32, d: i32) {
    let v = ctx.memory.read::<i32>(at);
    ctx.memory.write::<i32>(at, v.wrapping_add(d));
}

/// Take or drop a reference on the C locale's locinfo (its categories and time data too) and
/// mbcinfo. Wine's are Interlocked; guest code runs one thread at a time here (crate::gil), so
/// plain updates are atomic for it.
// Wine: dlls/msvcrt/locale.c grab_locinfo/free_locinfo, mbcs.c free_mbcinfo (the C locale is
// never freed: the process holds a reference) (tools/wineprobe/msvcrt_batch8).
fn reference(ctx: &mut Context, d: i32) -> (u32, u32) {
    let (l, m) = (current(ctx), mbcinfo(ctx));
    reference_of(ctx, l, m, d);
    (l, m)
}

/// Take or drop a reference on the locinfo `l` and mbcinfo `m` (either may be NULL: skipped, as
/// Wine's free_locinfo and free_mbcinfo do).
fn reference_of(ctx: &mut Context, l: u32, m: u32, d: i32) {
    if m != 0 {
        add(ctx, m.wrapping_add(mb::REFCOUNT), d);
    }
    if l == 0 {
        return;
    }
    let ps = super::ptr_size(ctx);
    add(ctx, l.wrapping_add(li::REFCOUNT), d);
    // A named locale's lconv and ctype1 refcounts (NULL in C).
    for field in [
        li::lconv_intl_refcount(ps),
        li::lconv_num_refcount(ps),
        li::lconv_mon_refcount(ps),
        li::ctype1_refcount(ps),
    ] {
        let p = ctx.memory.read::<u32>(l.wrapping_add(field));
        if p != 0 {
            add(ctx, p, d);
        }
    }
    // The categories' references (lc_category[1..=5].refcount, and wrefcount where there is one:
    // none for C). The lconv and ctype1 refcounts are NULL for C, as Wine has them.
    for cat in 1..6u32 {
        let at = l.wrapping_add(li::category(ps, cat));
        for field in [ps.wrapping_mul(2), ps.wrapping_mul(3)] {
            let p = ctx.memory.read::<u32>(at.wrapping_add(field));
            if p != 0 {
                add(ctx, p, d);
            }
        }
    }
    let time = ctx.memory.read::<u32>(l.wrapping_add(li::time(ps)));
    add(ctx, time.wrapping_add(td::refcount(ps)), d);
}

/// _get_current_locale: a malloc'ed _locale_t { locinfo, mbcinfo } (two pointers) referencing
/// the thread's locale.
// Wine: dlls/msvcrt/locale.c _get_current_locale (get_current_locale_noalloc)
#[win32_derive::dllexport(cdecl)]
pub fn _get_current_locale(ctx: &mut Context) -> u32 {
    let ps = super::ptr_size(ctx);
    let loc = super::malloc(ctx, ps.wrapping_mul(2));
    if loc == 0 {
        return 0;
    }
    let (l, m) = reference(ctx, 1);
    write_ptr(ctx, loc, l);
    write_ptr(ctx, loc.wrapping_add(ps), m);
    loc
}

/// _free_locale: drop the references of the locale `loc` holds (not the current one's: issue
/// 0915) and free the _locale_t (NULL is ignored).
// Wine: dlls/msvcrt/locale.c _free_locale (free_locale_noalloc: free_locinfo(locale->locinfo),
// free_mbcinfo(locale->mbcinfo))
#[win32_derive::dllexport(cdecl)]
pub fn _free_locale(ctx: &mut Context, loc: u32) {
    if loc == 0 {
        return;
    }
    let ps = super::ptr_size(ctx);
    let l = super::read_ptr(ctx, loc);
    let m = super::read_ptr(ctx, loc.wrapping_add(ps));
    reference_of(ctx, l, m, -1);
    super::free(ctx, loc);
}

// Wine: msvcr80.spec and later: __get_current_locale is _get_current_locale.
#[win32_derive::dllexport(cdecl)]
pub fn __get_current_locale(ctx: &mut Context) -> u32 {
    _get_current_locale(ctx)
}

// Wine: msvcr80.spec and later: __free_locale is _free_locale.
#[win32_derive::dllexport(cdecl)]
pub fn __free_locale(ctx: &mut Context, loc: u32) {
    _free_locale(ctx, loc)
}

/// Where struct lconv's chars (int_frac_digits ..) start: after its ten string pointers.
fn lconv_chars(ctx: &Context) -> u32 {
    super::ptr_size(ctx).wrapping_mul(10)
}

/// localeconv: the locale's own struct lconv (ten strings, then eight chars CHAR_MAX until
/// __lconv_init).
// Wine: dlls/msvcrt/locale.c localeconv (get_locinfo()->lconv) (tools/wineprobe/msvcrt_batch8).
#[win32_derive::dllexport(cdecl)]
pub fn localeconv(ctx: &mut Context) -> u32 {
    let l = current(ctx);
    let ps = super::ptr_size(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::lconv(ps)))
}

/// __lconv_init: make the C locale's lconv chars UCHAR_MAX (for code built with /J); returns 0.
/// (The C lconv, whatever locale is current: Wine's cloc_lconv.)
// Wine: dlls/msvcrt/locale.c __lconv_init (cloc_lconv's eight chars = (char)UCHAR_MAX)
// (tools/wineprobe/msvcrt_batch8).
#[win32_derive::dllexport(cdecl)]
pub fn __lconv_init(ctx: &mut Context) -> i32 {
    let l = locinfo(ctx);
    let ps = super::ptr_size(ctx);
    let lconv = ctx.memory.read::<u32>(l.wrapping_add(li::lconv(ps)));
    let chars = lconv_chars(ctx);
    for i in 0..8u32 {
        ctx.memory
            .write::<u8>(lconv.wrapping_add(chars).wrapping_add(i), 0xff);
    }
    0
}

// Wine: dlls/msvcrt/locale.c ___lc_codepage_func (the locale's lc_codepage: 0 for C)
#[win32_derive::dllexport(cdecl)]
pub fn ___lc_codepage_func(ctx: &mut Context) -> u32 {
    let l = current(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::CODEPAGE))
}

// Wine: dlls/msvcrt/locale.c ___lc_collate_cp_func
#[win32_derive::dllexport(cdecl)]
pub fn ___lc_collate_cp_func(ctx: &mut Context) -> u32 {
    let l = current(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::COLLATE_CP))
}

// Wine: dlls/msvcrt/locale.c ___lc_handle_func (the locale's lc_handle array)
#[win32_derive::dllexport(cdecl)]
pub fn ___lc_handle_func(ctx: &mut Context) -> u32 {
    current(ctx).wrapping_add(li::HANDLE)
}

// Wine: dlls/msvcrt/ctype.c __pctype_func (the locale's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn __pctype_func(ctx: &mut Context) -> u32 {
    let l = current(ctx);
    let ps = super::ptr_size(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::pctype(ps)))
}

// ---- named locales (issue 0609)

/// setlocale's process-wide state: the current locale (None: C, as at startup) and its
/// threadlocinfo (0: the C block), and every named locale's threadlocinfo built so far, by its
/// categories (they live as long as the process: a program that switches locales back and
/// forth, as msvcp's std::locale does on each construction, reuses them).
#[derive(Default)]
struct Current {
    spec: Option<Spec>,
    locinfo: u32,
    built: HashMap<Spec, u32>,
    /// Guest copies of setlocale(LC_ALL)'s "LC_COLLATE=...;..." strings.
    lc_all: HashMap<String, u32>,
}

static CURRENT: Mutex<Option<Current>> = Mutex::new(None);

fn with_current<R>(f: impl FnOnce(&mut Current) -> R) -> R {
    let mut g = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Current::default))
}

/// The current locale's threadlocinfo.
fn current(ctx: &mut Context) -> u32 {
    match with_current(|c| c.locinfo) {
        0 => locinfo(ctx),
        l => l,
    }
}

/// The current locale's categories.
fn current_spec() -> Spec {
    with_current(|c| c.spec.clone()).unwrap_or_else(lw::c_spec)
}

/// Whether LC_CTYPE is a named (code page 1252) locale: the ctype functions then use its
/// classes and case maps (locale_cp1252) instead of the C locale's. (An atomic: isalpha and
/// friends ask on every call.)
static CTYPE_NAMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn ctype_named() -> bool {
    CTYPE_NAMED.load(std::sync::atomic::Ordering::Relaxed)
}

/// LC_NUMERIC's decimal point (its lconv's decimal_point[0]): '.' in C and English, ',' in German.
static DECIMAL_POINT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(b'.');

/// The decimal point printf's floats and strtod/atof/scanf use.
// provenance: wine-informed dlls/msvcrt/printf.h dlls/msvcrt/string.c
// Wine: printf.h pf_output_fp / string.c strtod_helper read locinfo->lconv->decimal_point[0]
// (tools/wineprobe/locale_numeric: under German, printf("%f", 1.5) is "1,500000" and
// strtod("1,5") is 1.5 with 3 bytes used).
pub(super) fn decimal_point() -> u8 {
    DECIMAL_POINT.load(std::sync::atomic::Ordering::Relaxed)
}

/// A named locale's character classes of `c` (-1..=255), as _isctype_l reads pctype.
pub(super) fn named_class(c: i32) -> u16 {
    match u8::try_from(c) {
        Ok(b) => super::locale_cp1252::PCTYPE
            .get(usize::from(b))
            .copied()
            .unwrap_or(0),
        Err(_) => 0,
    }
}

/// A named locale's tolower/toupper of a byte.
pub(super) fn named_case(b: u8, upper: bool) -> u8 {
    let i = usize::from(b);
    let class = super::locale_cp1252::PCTYPE.get(i).copied().unwrap_or(0);
    let (want, map) = if upper {
        (2, &super::locale_cp1252::UPPER)
    } else {
        (1, &super::locale_cp1252::LOWER)
    };
    if class & want != 0 {
        return map.get(i).copied().unwrap_or(b);
    }
    b
}

const LCID_TIME_TYPES: [u32; 43] = [
    0x37, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, // LOCALE_SABBREVDAYNAME7, 1-6
    0x30, 0x2a, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f, // LOCALE_SDAYNAME7, 1-6
    0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x4b, 0x4c, 0x4d, 0x4e,
    0x4f, // SABBREVMONTHNAME1-12
    0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x41, 0x42, 0x43, // SMONTHNAME1-12
    0x28, 0x29, // LOCALE_S1159, LOCALE_S2359
    0x1f, 0x20, 0x1003, // LOCALE_SSHORTDATE, LOCALE_SLONGDATE, LOCALE_STIMEFORMAT
];

/// The A text of a carried locale's LCTYPE, in guest memory.
fn info_str(ctx: &mut Context, loc: &'static crate::kernel32::Locale, lctype: u32) -> u32 {
    let a = crate::kernel32::info_a(loc, lctype).unwrap_or(b"");
    gstr(ctx, a)
}

fn refcount(ctx: &mut Context) -> u32 {
    let r = galloc(ctx, 4);
    ctx.memory.write::<i32>(r, 1);
    r
}

/// A named locale's __lc_time_data: the names and patterns of kernel32's LCTYPEs, A and wide.
// provenance: wine-informed dlls/msvcrt/locale.c create_time_data
// Wine: dlls/msvcrt/locale.c create_time_data: str[] from GetLocaleInfoA and wstr[] from
// GetLocaleInfoEx of the 43 LCTYPEs (Sunday first), the LCID, unk 1, refcount 1
// (tools/wineprobe/locale_named: German's _Getdays is ":So.:Sonntag:Mo.:Montag..." and its time
// lcid 407).
fn named_time_data(ctx: &mut Context, loc: &'static crate::kernel32::Locale) -> u32 {
    let ps = super::ptr_size(ctx);
    let time = galloc(ctx, td::size(ps));
    for (i, &t) in LCID_TIME_TYPES.iter().enumerate() {
        let s = info_str(ctx, loc, t);
        let w = wstr(ctx, crate::kernel32::info_w(loc, t).unwrap_or(""));
        let i = i as u32;
        write_ptr(ctx, time.wrapping_add(td::str(ps, i)), s);
        write_ptr(ctx, time.wrapping_add(td::wstr(ps, i)), w);
    }
    ctx.memory
        .write::<u32>(time.wrapping_add(td::lcid(ps)), loc.lcid);
    ctx.memory.write::<i32>(time.wrapping_add(td::unk(ps)), 1);
    ctx.memory
        .write::<i32>(time.wrapping_add(td::refcount(ps)), 1);
    time
}

/// A named locale's struct lconv: LC_NUMERIC's three fields and LC_MONETARY's seven strings and
/// eight chars from kernel32's data, the C lconv's for a category that is C.
// provenance: wine-informed dlls/msvcrt/locale.c create_locinfo
// Wine: dlls/msvcrt/locale.c create_locinfo: decimal_point/thousands_sep/grouping from
// LOCALE_SDECIMAL/STHOUSAND/SGROUPING; int_curr_symbol, currency_symbol, mon_decimal_point,
// mon_thousands_sep, mon_grouping, positive_sign, negative_sign from LOCALE_SINTLSYMBOL,
// SCURRENCY, SMONDECIMALSEP, SMONTHOUSANDSEP, SMONGROUPING, SPOSITIVESIGN, SNEGATIVESIGN;
// int_frac_digits, frac_digits, p_cs_precedes, p_sep_by_space, n_cs_precedes, n_sep_by_space,
// p_sign_posn, n_sign_posn from LOCALE_IINTLCURRDIGITS, ICURRDIGITS, IPOSSYMPRECEDES,
// IPOSSEPBYSPACE, INEGSYMPRECEDES, INEGSEPBYSPACE, IPOSSIGNPOSN, INEGSIGNPOSN; a C category keeps
// cloc_lconv's fields (tools/wineprobe/locale_named: "C+numeric German" has dp ",", ts ".",
// grouping 3 and the C monetary fields, chars 127).
fn named_lconv(ctx: &mut Context, l: u32, spec: &Spec, c_lconv: u32) {
    let ps = super::ptr_size(ctx);
    let chars = lconv_chars(ctx);
    let lconv = galloc(ctx, chars.wrapping_add(8));
    // Start from the C lconv's strings and chars.
    for i in 0..10u32 {
        let p = ctx
            .memory
            .read::<u32>(c_lconv.wrapping_add(i.wrapping_mul(ps)));
        write_ptr(ctx, lconv.wrapping_add(i.wrapping_mul(ps)), p);
    }
    for i in 0..8u32 {
        let v = ctx
            .memory
            .read::<u8>(c_lconv.wrapping_add(chars).wrapping_add(i));
        ctx.memory
            .write::<u8>(lconv.wrapping_add(chars).wrapping_add(i), v);
    }
    let intl = refcount(ctx);
    write_ptr(ctx, l.wrapping_add(li::lconv_intl_refcount(ps)), intl);
    let field = |i: u32| lconv.wrapping_add(i.wrapping_mul(ps));
    if let Some(loc) = spec[lw::LC_NUMERIC].locale() {
        let dp = info_str(ctx, loc, 0x0e);
        let ts = info_str(ctx, loc, 0x0f);
        let g = lw::grouping(crate::kernel32::info_w(loc, 0x10).unwrap_or("0"));
        let g = gstr(ctx, &g);
        write_ptr(ctx, field(0), dp);
        write_ptr(ctx, field(1), ts);
        write_ptr(ctx, field(2), g);
        let r = refcount(ctx);
        write_ptr(ctx, l.wrapping_add(li::lconv_num_refcount(ps)), r);
    }
    if let Some(loc) = spec[lw::LC_MONETARY].locale() {
        for (i, t) in [
            (3u32, 0x15u32),
            (4, 0x14),
            (5, 0x16),
            (6, 0x17),
            (8, 0x50),
            (9, 0x51),
        ] {
            let s = info_str(ctx, loc, t);
            write_ptr(ctx, field(i), s);
        }
        let g = lw::grouping(crate::kernel32::info_w(loc, 0x18).unwrap_or("0"));
        let g = gstr(ctx, &g);
        write_ptr(ctx, field(7), g);
        for (i, t) in [0x1au32, 0x19, 0x54, 0x55, 0x56, 0x57, 0x52, 0x53]
            .iter()
            .enumerate()
        {
            let v = crate::kernel32::info_number(loc, *t).unwrap_or(0);
            ctx.memory
                .write::<u8>(lconv.wrapping_add(chars).wrapping_add(i as u32), v as u8);
        }
        let r = refcount(ctx);
        write_ptr(ctx, l.wrapping_add(li::lconv_mon_refcount(ps)), r);
    }
    write_ptr(ctx, l.wrapping_add(li::lconv(ps)), lconv);
}

/// A named locale's threadlocinfo, laid out as create_locinfo leaves it.
// provenance: wine-informed dlls/msvcrt/locale.c create_locinfo update_threadlocinfo_category
// Wine: dlls/msvcrt/locale.c create_locinfo: each category's name (with a refcount), lc_handle
// (the LCID) and lc_id (wLanguage = wCountry = LOCALE_ILANGUAGE, wCodePage); lc_codepage and
// lc_collate_cp from LC_CTYPE's and LC_COLLATE's code pages; a named LC_CTYPE gets mb_cur_max
// from GetCPInfo (1 for 1252), ctype1 (with its refcount) from GetStringTypeW and the case maps
// from LCMapStringW (here: the tables Wine 12 builds for 1252, locale_cp1252.rs); a C category
// keeps the C locale's parts (tools/wineprobe/locale_named: handles 0,407,407,407,407,407,
// codepage 1252, collate_cp 1252, clike 1).
fn named_locinfo(ctx: &mut Context, spec: &Spec) -> u32 {
    let c = locinfo(ctx);
    let ps = super::ptr_size(ctx);
    let a = galloc(ctx, li::size(ps));
    ctx.memory.write::<i32>(a.wrapping_add(li::REFCOUNT), 1);
    for (cat, cs) in spec.iter().enumerate().skip(1) {
        let i = cat as u32;
        let at = a.wrapping_add(li::category(ps, i));
        let name = if cs.lcid == 0 {
            super::static_str(ctx, "C")
        } else {
            gstr(ctx, cs.name.as_bytes())
        };
        write_ptr(ctx, at, name);
        let r = refcount(ctx);
        write_ptr(ctx, at.wrapping_add(ps.wrapping_mul(2)), r);
        if cs.lcid != 0 {
            ctx.memory.write::<u32>(
                a.wrapping_add(li::HANDLE).wrapping_add(i.wrapping_mul(4)),
                cs.lcid,
            );
            let id = a.wrapping_add(li::ID).wrapping_add(i.wrapping_mul(6));
            ctx.memory.write::<u16>(id, cs.lcid as u16);
            ctx.memory.write::<u16>(id.wrapping_add(2), cs.lcid as u16);
            ctx.memory.write::<u16>(id.wrapping_add(4), cs.cp as u16);
        }
    }
    ctx.memory
        .write::<u32>(a.wrapping_add(li::CODEPAGE), spec[lw::LC_CTYPE].cp);
    ctx.memory
        .write::<u32>(a.wrapping_add(li::COLLATE_CP), spec[lw::LC_COLLATE].cp);
    ctx.memory.write::<i32>(a.wrapping_add(li::clike(ps)), 1);
    ctx.memory
        .write::<i32>(a.wrapping_add(li::mb_cur_max(ps)), 1);
    if spec[lw::LC_CTYPE].lcid != 0 {
        let r = refcount(ctx);
        write_ptr(ctx, a.wrapping_add(li::ctype1_refcount(ps)), r);
        let ctype1 = galloc(ctx, 2 * 257);
        for (i, v) in super::locale_cp1252::PCTYPE.iter().enumerate() {
            ctx.memory.write::<u16>(
                ctype1
                    .wrapping_add(2)
                    .wrapping_add((i as u32).wrapping_mul(2)),
                *v,
            );
        }
        write_ptr(ctx, a.wrapping_add(li::ctype1(ps)), ctype1);
        write_ptr(ctx, a.wrapping_add(li::pctype(ps)), ctype1.wrapping_add(2));
        let lmap = gstr(ctx, &super::locale_cp1252::LOWER);
        let umap = gstr(ctx, &super::locale_cp1252::UPPER);
        write_ptr(ctx, a.wrapping_add(li::pclmap(ps)), lmap);
        write_ptr(ctx, a.wrapping_add(li::pcumap(ps)), umap);
    } else {
        for f in [li::pctype(ps), li::pclmap(ps), li::pcumap(ps)] {
            let p = ctx.memory.read::<u32>(c.wrapping_add(f));
            write_ptr(ctx, a.wrapping_add(f), p);
        }
    }
    let c_lconv = ctx.memory.read::<u32>(c.wrapping_add(li::lconv(ps)));
    if spec[lw::LC_MONETARY].lcid != 0 || spec[lw::LC_NUMERIC].lcid != 0 {
        named_lconv(ctx, a, spec, c_lconv);
    } else {
        write_ptr(ctx, a.wrapping_add(li::lconv(ps)), c_lconv);
    }
    let time = match spec[lw::LC_TIME].locale() {
        Some(loc) => named_time_data(ctx, loc),
        None => {
            let t = ctx.memory.read::<u32>(c.wrapping_add(li::time(ps)));
            add(ctx, t.wrapping_add(td::refcount(ps)), 1);
            t
        }
    };
    write_ptr(ctx, a.wrapping_add(li::time(ps)), time);
    a
}

/// setlocale's work: the current locale's name for `category` (`locale` NULL), or switch to the
/// locale `locale` names for `category` and return its name; None where setlocale gives NULL.
/// Returns the guest address of the name.
// provenance: wine-informed dlls/msvcrt/locale.c setlocale
// Wine: dlls/msvcrt/locale.c setlocale: a category outside LC_ALL..LC_TIME is NULL; a NULL
// locale returns the current name (LC_ALL: construct_lc_all); otherwise create_locinfo over the
// current locale, NULL if it fails; the new locale becomes the process's, with __lc_codepage,
// __lc_collate_cp, __mb_cur_max, _pctype and __lc_handle updated.
pub(super) fn set_locale(ctx: &mut Context, category: i32, locale: Option<&[u8]>) -> u32 {
    let Ok(cat) = usize::try_from(category) else {
        return 0;
    };
    if cat > lw::LC_MAX {
        return 0;
    }
    if let Some(name) = locale {
        let old = current_spec();
        let Some(spec) = lw::create_spec(cat, name, &old) else {
            log::warn!(
                "setlocale({category}, {:?}): no such locale",
                String::from_utf8_lossy(name)
            );
            return 0;
        };
        let l = if spec == lw::c_spec() {
            0
        } else {
            match with_current(|c| c.built.get(&spec).copied()) {
                Some(l) => l,
                None => {
                    let l = named_locinfo(ctx, &spec);
                    with_current(|c| c.built.insert(spec.clone(), l));
                    l
                }
            }
        };
        if l != 0 {
            crate::faked::faked!(
                kind: "differs",
                "msvcrt",
                "setlocale: under a named locale, mbtowc/mbstowcs/wcstombs/wctomb keep the C locale's byte = character, strcoll/_stricoll/_stricmp/_strlwr/_strupr and the mbcinfo stay C (Wine follows the locale)"
            );
            if spec.iter().skip(1).any(|c| c.lcid != 0 && c.cp != 1252) {
                crate::faked::faked!(
                    kind: "differs",
                    "msvcrt",
                    "setlocale: a category in UTF-8 (\".65001\") keeps its strings in code page 1252"
                );
            }
        }
        CTYPE_NAMED.store(
            spec[lw::LC_CTYPE].lcid != 0,
            std::sync::atomic::Ordering::Relaxed,
        );
        let dp = spec[lw::LC_NUMERIC]
            .locale()
            .and_then(|loc| crate::kernel32::info_a(loc, 0x0e).ok())
            .and_then(|a| a.first().copied())
            .unwrap_or(b'.');
        DECIMAL_POINT.store(dp, std::sync::atomic::Ordering::Relaxed);
        with_current(|c| {
            c.spec = (spec != lw::c_spec()).then_some(spec);
            c.locinfo = l;
        });
        update_data_exports(ctx);
    }
    let spec = current_spec();
    let l = current(ctx);
    if cat == lw::LC_ALL {
        let all = lw::construct_lc_all(&spec);
        if !all.starts_with("LC_") {
            return category_name(ctx, l, lw::LC_COLLATE);
        }
        if let Some(a) = with_current(|c| c.lc_all.get(&all).copied()) {
            return a;
        }
        let a = gstr(ctx, all.as_bytes());
        with_current(|c| c.lc_all.insert(all, a));
        return a;
    }
    category_name(ctx, l, cat)
}

/// lc_category[cat].locale of a threadlocinfo.
fn category_name(ctx: &Context, l: u32, cat: usize) -> u32 {
    let ps = super::ptr_size(ctx);
    ctx.memory
        .read::<u32>(l.wrapping_add(li::category(ps, cat as u32)))
}

/// The data exports that follow the locale: _pctype and __mb_cur_max (when the program
/// imported them).
fn update_data_exports(ctx: &mut Context) {
    let l = current(ctx);
    let ps = super::ptr_size(ctx);
    let (pctype_var, mb_var) = {
        let st = state();
        (
            st.blocks.get("_pctype").copied(),
            st.blocks.get("__mb_cur_max").copied(),
        )
    };
    if let Some(v) = pctype_var {
        let p = ctx.memory.read::<u32>(l.wrapping_add(li::pctype(ps)));
        write_ptr(ctx, v, p);
    }
    if let Some(v) = mb_var {
        let m = ctx.memory.read::<u32>(l.wrapping_add(li::mb_cur_max(ps)));
        ctx.memory.write::<u32>(v, m);
    }
}

/// _set_invalid_parameter_handler (msvcr80 and later): install the handler, returning the
/// previous one. The CRT's own argument checks don't call it here (they set errno and return,
/// as msvcrt.dll's do).
// Wine: dlls/msvcrt/exit.c _set_invalid_parameter_handler (msvcr80.spec and later; pe-interp
// exports it only for an msvcr80+ alias: export_min_version).
#[win32_derive::dllexport(cdecl)]
pub fn _set_invalid_parameter_handler(_ctx: &mut Context, handler: u32) -> u32 {
    if handler != 0 {
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "_set_invalid_parameter_handler: the CRT's parameter checks don't call the handler"
        );
    }
    std::mem::replace(&mut state().invalid_parameter_handler, handler)
}

// Wine: dlls/msvcrt/exit.c _get_invalid_parameter_handler
#[win32_derive::dllexport(cdecl)]
pub fn _get_invalid_parameter_handler(_ctx: &mut Context) -> u32 {
    state().invalid_parameter_handler
}

/// The msvcr version from which an msvcrt builtin is exported (0: every version); loaders
/// leave a later-version export out of an older runtime's exports.
// Wine: the msvcr*.spec files (_set/_get_invalid_parameter_handler from msvcr80.spec).
pub fn export_min_version(func: &str) -> u32 {
    match func {
        "_set_invalid_parameter_handler" | "_get_invalid_parameter_handler" => 80,
        "_set_security_error_handler" | "__security_error_handler" => 70,
        "__get_current_locale" | "__free_locale" => 80,
        "_set_purecall_handler" => 71,
        "_get_purecall_handler" => 80,
        _ => 0,
    }
}

/// Whether the msvcrt builtin `func` is an export of runtime version `ver` (msvcrt.dll is 0).
// provenance: wine-data dlls/msvcr*/msvcr*.spec
// Wine: the msvcr*.spec files: msvcr70/71 alone have the security error handler; msvcr70/71
// lack _get_current_locale/_free_locale, which msvcr80+ also export as __get_current_locale/
// __free_locale; ___lc_handle_func ends at msvcr100 (tools/wineprobe/msvcrt_batch7-8).
pub fn exported_in(func: &str, ver: u32) -> bool {
    match func {
        "_set_security_error_handler" | "__security_error_handler" => (70..=71).contains(&ver),
        "_get_current_locale" | "_free_locale" => ver == 0 || ver >= 80,
        "___lc_handle_func" => ver <= 100,
        // Wine: the msvcr*.spec files (issues 0773, 0774): msvcrt.dll alone has _get_environ,
        // _get_wenviron and _mkgmtime; mktime ends at msvcr71 (msvcr80 has _mktime32/64);
        // msvcrt.dll and msvcr80+ have the _s forms, _mkgmtime32/64, __daylight, __dstbias
        // and _get_tzname, which msvcr70/71 lack (Microsoft's msvcr71 too:
        // tools/wineprobe/msvcrt_environ, msvcrt_time). Microsoft's msvcr71 has none of the
        // *32 names either (Wine's msvcr71.spec lists _gmtime32 and others).
        "_get_environ" | "_get_wenviron" | "_mkgmtime" => ver == 0,
        // Wine: msvcr70/71.spec difftime; msvcr80+ export only _difftime32/64 (msvcrt.spec has all three).
        "mktime" | "difftime" => ver <= 71,
        "_putenv_s" | "_wputenv_s" | "getenv_s" | "_wgetenv_s" | "_ctime32_s" | "_ctime64_s"
        | "_gmtime32_s" | "_gmtime64_s" | "_localtime32_s" | "_localtime64_s" | "_strtime_s"
        | "_strdate_s" | "_wstrtime_s" | "_wstrdate_s" | "_mkgmtime32" | "_mkgmtime64"
        | "__daylight" | "__dstbias" | "_get_tzname" | "_gmtime32" | "_localtime32"
        | "_mktime32" | "_ctime32" | "_difftime32" | "_difftime64" => ver == 0 || ver >= 80,
        // Wine: msvcrt.spec and msvcr80+ have the _l forms; msvcr71.spec mblen and _mbstrlen only.
        "_mblen_l" | "_mbstrlen_l" => ver == 0 || ver >= 80,
        _ => ver >= export_min_version(func),
    }
}
