//! The multibyte code page: _getmbcp and _setmbcp (deusex-web issue 1325), and the lead bytes
//! _ismbblead reports for it.
//!
//! Expected behaviour: Microsoft's msvcrt.dll 6.00 and msvcr71.dll 7.10 run natively
//! (tools/wineprobe/msvcrt_dir_exports in deusex-web; copies in probes/). Both agree: a
//! single-byte code page is stored as 0 ("_setmbcp(1252)=0 ... _getmbcp=0"), a double-byte one
//! as itself with its lead bytes, UTF-8 as itself without any, and an unknown number (or -1) is
//! -1 with errno untouched. _MB_CP_OEM, _MB_CP_ANSI and _MB_CP_LOCALE name single-byte pages
//! here (437, 1252 and the C locale), so they give 0 too.

use runtime::Context;

use super::state;

/// _MB_CP_SBCS, _MB_CP_OEM, _MB_CP_ANSI, _MB_CP_LOCALE (mbctype.h).
const MB_CP_SBCS: i32 = 0;
const MB_CP_OEM: i32 = -2;
const MB_CP_ANSI: i32 = -3;
const MB_CP_LOCALE: i32 = -4;
const CP_UTF8: u32 = 65001;

/// The lead byte ranges of the double-byte code pages (their CPINFO LeadByte fields).
fn lead_ranges(cp: u32) -> Option<&'static [(u8, u8)]> {
    match cp {
        932 => Some(&[(0x81, 0x9f), (0xe0, 0xfc)]),
        936 | 949 | 950 => Some(&[(0x81, 0xfe)]),
        _ => None,
    }
}

/// Windows' single-byte code pages (OEM, ANSI, ISO 8859, Mac and the ASCII one).
fn single_byte(cp: u32) -> bool {
    matches!(
        cp,
        37 | 437
            | 500
            | 737
            | 775
            | 850
            | 852
            | 855
            | 857
            | 858
            | 860..=866
            | 869
            | 874
            | 875
            | 1026
            | 1250..=1258
            | 10000..=10007
            | 10029
            | 10079
            | 10081
            | 20127
            | 20866
            | 21866
            | 28591..=28599
            | 28603
            | 28605
    )
}

/// Whether byte `c` leads a two-byte character in the current multibyte code page.
pub(super) fn is_lead_byte(c: u8) -> bool {
    let cp = state().mbcp;
    lead_ranges(cp).is_some_and(|r| r.iter().any(|&(lo, hi)| (lo..=hi).contains(&c)))
}

/// _getmbcp: the multibyte code page _setmbcp set; 0 (single-byte) at start.
// Wine: dlls/msvcrt/mbcs.c _getmbcp (the current locale's mbcodepage). Microsoft's 6.00 and
// 7.10 report 0 at start and for any single-byte page, where Wine reports the page itself
// (1252): Microsoft wins.
#[win32_derive::dllexport(cdecl)]
pub fn _getmbcp(_ctx: &mut Context) -> i32 {
    state().mbcp as i32
}

/// _setmbcp: make `cp` the multibyte code page: 0 on success, -1 for a page that doesn't exist.
// Wine: dlls/msvcrt/mbcs.c _setmbcp (_setmbcp_l: the _MB_CP_ names, GetCPInfo, the lead byte
// ranges into mbctype). Microsoft's 6.00 and 7.10 differ in what they keep (0 for a
// single-byte page) and leave errno alone on failure (Wine sets EINVAL): Microsoft wins.
#[win32_derive::dllexport(cdecl)]
pub fn _setmbcp(ctx: &mut Context, cp: i32) -> i32 {
    // (what _getmbcp reports, the page _mbctype describes: 0 for the ANSI one)
    let (stored, table) = match cp {
        MB_CP_SBCS | MB_CP_ANSI | MB_CP_LOCALE => (0, 0),
        MB_CP_OEM => (0, 437),
        _ => {
            let Ok(cp) = u32::try_from(cp) else {
                return -1;
            };
            if single_byte(cp) {
                (0, cp)
            } else if cp == CP_UTF8 || lead_ranges(cp).is_some() {
                (cp, cp)
            } else {
                return -1;
            }
        }
    };
    if stored != 0 && stored != CP_UTF8 {
        crate::faked::faked!(
            "msvcrt",
            "_setmbcp: a double-byte code page sets _getmbcp and _ismbblead only; the _mbs* functions and _splitpath stay single-byte"
        );
    }
    let var = {
        let mut st = state();
        st.mbcp = stored;
        st.mbctype_cp = table;
        st.blocks.get("_mbctype").copied()
    };
    if let Some(var) = var {
        write_mbctype(ctx, var, table);
    }
    0
}

// mbctype.h's _mbctype flags.
const MS: u8 = 0x01;
const MP: u8 = 0x02;
const M1: u8 = 0x04;
const M2: u8 = 0x08;
const SBUP: u8 = 0x10;
const SBLOW: u8 = 0x20;

/// Bytes 0x80..=0xff of single-byte code pages kernel32 doesn't carry, as Microsoft's
/// msvcrt.dll 6.00 classes them after _setmbcp (probes/msvcrt_mbctype.native.txt): U _SBUP,
/// L _SBLOW, . neither.
fn high_half(cp: u32) -> Option<&'static [u8; 128]> {
    match cp {
        1250 => Some(
            b"..........U.UUUU..........L.LLLL...U.U....U....U...L.L...LL.U.LL\
              UUUUUUUUUUUUUUUUUUUUUUU.UUUUUUULLLLLLLLLLLLLLLLLLLLLLLL.LLLLLLL.",
        ),
        437 => Some(
            b"ULLLLLLLLLLLLLUUULULLLLLLUU....LLLLLLULL........................\
              ................................LLULULLLUUUL.LL.............L...",
        ),
        850 => Some(
            b"ULLLLLLLLLLLLLUUULULLLLLLUUL.U.LLLLLLULL.............UUU........\
              ......LU........LUUUULUUU.....U.ULUULULLUUUULU..................",
        ),
        _ => None,
    }
}

/// Byte `c`'s _mbctype entry for code page `cp` (0: the ANSI page, 1252).
// Expected values: Microsoft's msvcrt.dll 6.00 (tools/wineprobe/msvcrt_mbctype.c), which Wine's
// msvcrt string test's RLE tables for 932, 936, 949 and 950 (recorded on Windows) agree with.
// A single-byte page has the case flags of its letters; a double-byte one the ASCII letters'
// case flags, _M1 on its lead bytes, _M2 on its trail bytes, and 932's half-width katakana
// (_MS) and punctuation (_MP); UTF-8 has every byte but 0 and 0xff as a trail byte.
fn mbctype_entry(cp: u32, c: u8) -> u8 {
    let ascii_case = if c.is_ascii_uppercase() {
        SBUP
    } else if c.is_ascii_lowercase() {
        SBLOW
    } else {
        0
    };
    let within = |r: &[(u8, u8)]| r.iter().any(|&(lo, hi)| (lo..=hi).contains(&c));
    let trail: &[(u8, u8)] = match cp {
        932 => &[(0x40, 0x7e), (0x80, 0xfc)],
        936 => &[(0x40, 0xfe)],
        949 => &[(0x41, 0xfe)],
        950 => &[(0x40, 0x7e), (0xa1, 0xfe)],
        CP_UTF8 => &[(0x01, 0xfe)],
        _ => {
            if c < 0x80 {
                return ascii_case;
            }
            if let Some(t) = high_half(cp) {
                return match t.get(usize::from(c & 0x7f)) {
                    Some(b'U') => SBUP,
                    Some(b'L') => SBLOW,
                    _ => 0,
                };
            }
            return if super::string::lower_ansi(c) != c {
                SBUP
            } else if super::locale::is_lower_1252(c) {
                SBLOW
            } else {
                0
            };
        }
    };
    let mut flags = ascii_case;
    if within(trail) {
        flags |= M2;
    }
    if lead_ranges(cp).is_some_and(within) {
        flags |= M1;
    }
    if cp == 932 {
        match c {
            0xa1..=0xa5 => flags |= MP,
            0xa6..=0xdf => flags |= MS,
            _ => {}
        }
    }
    flags
}

/// Write the 257-entry table for code page `cp` at `at` (entry 0 is EOF's).
fn write_mbctype(ctx: &mut Context, at: u32, cp: u32) {
    if cp != 0
        && cp != 1252
        && cp != CP_UTF8
        && lead_ranges(cp).is_none()
        && high_half(cp).is_none()
    {
        crate::faked::faked!(
            "msvcrt",
            "_setmbcp: _mbctype's bytes 0x80-0xff of a single-byte code page other than 1252, 1250, 437 and 850 carry 1252's case flags"
        );
    }
    ctx.memory.write::<u8>(at, 0);
    for c in 0..=255u8 {
        let e = mbctype_entry(cp, c);
        ctx.memory
            .write::<u8>(at.wrapping_add(1).wrapping_add(u32::from(c)), e);
    }
}

/// The _mbctype variable: msvcrt's multibyte character classes for _setmbcp's code page,
/// indexed -1 (EOF)..255. Allocated the first time it's asked for; _setmbcp rewrites it.
// Wine: dlls/msvcrt/mbcs.c MSVCRT_mbctype (the data export; Wine's tables are built by
// _setmbcp_l). Microsoft's 6.00 starts with the ANSI page's (_setmbcp(_MB_CP_ANSI)).
pub(super) fn mbctype_var(ctx: &mut Context) -> u32 {
    let cp = state().mbctype_cp;
    super::block(ctx, "_mbctype", 257, |ctx, a| write_mbctype(ctx, a, cp))
}
