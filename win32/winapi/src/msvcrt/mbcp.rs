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
pub fn _setmbcp(_ctx: &mut Context, cp: i32) -> i32 {
    let stored = match cp {
        MB_CP_SBCS | MB_CP_OEM | MB_CP_ANSI | MB_CP_LOCALE => 0,
        _ => {
            let Ok(cp) = u32::try_from(cp) else {
                return -1;
            };
            if single_byte(cp) {
                0
            } else if cp == CP_UTF8 || lead_ranges(cp).is_some() {
                cp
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
    state().mbcp = stored;
    0
}
