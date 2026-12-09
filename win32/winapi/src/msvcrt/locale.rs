//! The C locale as msvcrt lays it out for code that reads it directly (Wine-built msvcp71 reads
//! threadlocinfo's fields): _get_current_locale, _free_locale, the ___lc_* accessors and
//! __pctype_func, plus msvcr80's invalid-parameter handler.
//!
//! Only the C locale exists here (setlocale's other locales aren't modelled), so every thread
//! shares one threadlocinfo and one threadmbcinfo, built once in guest memory with Wine's
//! values (tools/wineprobe/msvcrt_batch6, recorded under Wine 12).

// provenance: wine-data dlls/msvcrt/locale.c cloc_lconv cloc_time_data create_locinfo (C locale layout and values), msvcr*.spec export lists (LGPL-2.1-or-later)
// provenance: wine-informed dlls/msvcrt/locale.c localeconv __lconv_init grab_locinfo _get_current_locale _free_locale (LGPL-2.1-or-later)

use runtime::Context;

use super::{block, galloc, state, write_ptr};

/// struct threadlocaleinfostruct (msvcrt before msvcr140, 32-bit) field offsets.
mod li {
    pub const REFCOUNT: u32 = 0;
    pub const CODEPAGE: u32 = 4;
    pub const COLLATE_CP: u32 = 8;
    pub const HANDLE: u32 = 12; // [6] LCID
    pub const CATEGORY: u32 = 72; // [6] { locale, wlocale, refcount, wrefcount }
    pub const CLIKE: u32 = 168;
    pub const MB_CUR_MAX: u32 = 172;
    pub const LCONV: u32 = 188;
    pub const PCTYPE: u32 = 200;
    pub const PCLMAP: u32 = 204;
    pub const PCUMAP: u32 = 208;
    pub const TIME: u32 = 212;
    pub const SIZE: u32 = 216;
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

/// __lc_time_data (msvcrt.dll): str[43], lcid, unk, refcount, wstr[43].
pub(super) const TIME_SIZE: u32 = 43 * 4 + 12 + 43 * 4;
const TIME_REFCOUNT: u32 = 43 * 4 + 8;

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
fn is_lower_1252(c: u8) -> bool {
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
/// The C locale's __lc_time_data (threadlocinfo's lc_time_curr).
pub(super) fn c_time_data(ctx: &mut Context) -> u32 {
    let l = locinfo(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::TIME))
}

fn locinfo(ctx: &mut Context) -> u32 {
    block(ctx, "c_locinfo", li::SIZE, |ctx, a| {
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
            let at = a
                .wrapping_add(li::CATEGORY)
                .wrapping_add(cat.wrapping_mul(16));
            let refcount = galloc(ctx, 4);
            ctx.memory.write::<i32>(refcount, 1);
            write_ptr(ctx, at, c);
            write_ptr(ctx, at.wrapping_add(8), refcount);
        }
        ctx.memory.write::<i32>(a.wrapping_add(li::CLIKE), 1);
        ctx.memory.write::<i32>(a.wrapping_add(li::MB_CUR_MAX), 1);
        // struct lconv: ten strings, then eight CHAR_MAX chars (pointer-sized strides).
        let ps = super::ptr_size(ctx);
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
        write_ptr(ctx, a.wrapping_add(li::LCONV), lconv);
        let pctype = super::string::pctype_table(ctx);
        write_ptr(ctx, a.wrapping_add(li::PCTYPE), pctype);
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
        write_ptr(ctx, a.wrapping_add(li::PCLMAP), lmap);
        write_ptr(ctx, a.wrapping_add(li::PCUMAP), umap);
        let time = galloc(ctx, TIME_SIZE);
        for (i, name) in TIME_NAMES.iter().enumerate() {
            let s = super::static_str(ctx, name);
            let w = wstr(ctx, name);
            let i = i as u32;
            write_ptr(ctx, time.wrapping_add(i.wrapping_mul(4)), s);
            write_ptr(
                ctx,
                time.wrapping_add(43 * 4 + 12)
                    .wrapping_add(i.wrapping_mul(4)),
                w,
            );
        }
        ctx.memory.write::<u32>(time.wrapping_add(43 * 4), 0x9); // MAKELCID(LANG_ENGLISH)
        ctx.memory.write::<i32>(time.wrapping_add(43 * 4 + 4), 1);
        ctx.memory.write::<i32>(time.wrapping_add(TIME_REFCOUNT), 1);
        write_ptr(ctx, a.wrapping_add(li::TIME), time);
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
    let (l, m) = (locinfo(ctx), mbcinfo(ctx));
    add(ctx, l.wrapping_add(li::REFCOUNT), d);
    // The categories' references (lc_category[1..=5].refcount, and wrefcount where there is one:
    // none for C). The lconv and ctype1 refcounts are NULL for C, as Wine has them.
    for cat in 1..6u32 {
        let at = l
            .wrapping_add(li::CATEGORY)
            .wrapping_add(cat.wrapping_mul(16));
        for field in [8u32, 12] {
            let p = ctx.memory.read::<u32>(at.wrapping_add(field));
            if p != 0 {
                add(ctx, p, d);
            }
        }
    }
    let time = ctx.memory.read::<u32>(l.wrapping_add(li::TIME));
    add(ctx, time.wrapping_add(TIME_REFCOUNT), d);
    add(ctx, m.wrapping_add(mb::REFCOUNT), d);
    (l, m)
}

/// _get_current_locale: a malloc'ed _locale_t { locinfo, mbcinfo } referencing the thread's
/// locale.
// Wine: dlls/msvcrt/locale.c _get_current_locale (get_current_locale_noalloc)
#[win32_derive::dllexport(cdecl)]
pub fn _get_current_locale(ctx: &mut Context) -> u32 {
    let loc = super::malloc(ctx, 8);
    if loc == 0 {
        return 0;
    }
    let (l, m) = reference(ctx, 1);
    write_ptr(ctx, loc, l);
    write_ptr(ctx, loc.wrapping_add(4), m);
    loc
}

/// _free_locale: drop the references and free the _locale_t (NULL is ignored).
// Wine: dlls/msvcrt/locale.c _free_locale
#[win32_derive::dllexport(cdecl)]
pub fn _free_locale(ctx: &mut Context, loc: u32) {
    if loc == 0 {
        return;
    }
    reference(ctx, -1);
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
    let l = locinfo(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::LCONV))
}

/// __lconv_init: make the C locale's lconv chars UCHAR_MAX (for code built with /J); returns 0.
// Wine: dlls/msvcrt/locale.c __lconv_init (cloc_lconv's eight chars = (char)UCHAR_MAX)
// (tools/wineprobe/msvcrt_batch8).
#[win32_derive::dllexport(cdecl)]
pub fn __lconv_init(ctx: &mut Context) -> i32 {
    let lconv = localeconv(ctx);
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
    let l = locinfo(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::CODEPAGE))
}

// Wine: dlls/msvcrt/locale.c ___lc_collate_cp_func
#[win32_derive::dllexport(cdecl)]
pub fn ___lc_collate_cp_func(ctx: &mut Context) -> u32 {
    let l = locinfo(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::COLLATE_CP))
}

// Wine: dlls/msvcrt/locale.c ___lc_handle_func (the locale's lc_handle array)
#[win32_derive::dllexport(cdecl)]
pub fn ___lc_handle_func(ctx: &mut Context) -> u32 {
    locinfo(ctx).wrapping_add(li::HANDLE)
}

// Wine: dlls/msvcrt/ctype.c __pctype_func (the locale's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn __pctype_func(ctx: &mut Context) -> u32 {
    let l = locinfo(ctx);
    ctx.memory.read::<u32>(l.wrapping_add(li::PCTYPE))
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
// Wine: the msvcr*.spec files: msvcr70/71 alone have the security error handler; msvcr70/71
// lack _get_current_locale/_free_locale, which msvcr80+ also export as __get_current_locale/
// __free_locale; ___lc_handle_func ends at msvcr100 (tools/wineprobe/msvcrt_batch7-8).
pub fn exported_in(func: &str, ver: u32) -> bool {
    match func {
        "_set_security_error_handler" | "__security_error_handler" => (70..=71).contains(&ver),
        "_get_current_locale" | "_free_locale" => ver == 0 || ver >= 80,
        "___lc_handle_func" => ver <= 100,
        _ => ver >= export_min_version(func),
    }
}
