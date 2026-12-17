//! String functions: lstr*, CompareString*.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::Ptr;

/// The result of CompareString*.
#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum CSTR {
    LESS_THAN = 1,
    EQUAL = 2,
    GREATER_THAN = 3,
}

const NORM_IGNORECASE: u32 = 1;

#[win32_derive::dllexport]
pub fn lstrlenA(ctx: &mut Context, lpString: Ptr<u8>) -> i32 {
    // Wine: dlls/kernelbase/string.c KERNELBASE_lstrlenA: a string that faults (null, or not in
    // the guest's memory) is 0 with ERROR_INVALID_PARAMETER (kernel32's thread tests pass
    // 0xdeadbeef).
    let (p, mem) = (runtime::fold(lpString.addr) as usize, &ctx.memory.bytes);
    match (p != 0)
        .then(|| mem.get(p..))
        .flatten()
        .and_then(|b| b.iter().position(|&c| c == 0))
    {
        Some(n) => n as i32,
        None => {
            crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
            0
        }
    }
}

#[win32_derive::dllexport]
pub fn lstrcpyA(ctx: &mut Context, lpString1: Ptr<u8>, lpString2: Ptr<u8>) -> u32 {
    // Wine: dlls/kernel32/virtual.c lstrcpyA: strcpy under __TRY; a fault is NULL with
    // ERROR_INVALID_PARAMETER.
    // (a NULL source faults in strlen too: the same answer)
    // (a source without a terminator before the end of memory faults too: issue 1130)
    let Some(bytes) = crate::guest::cstr(&ctx.memory, lpString2.addr).map(<[u8]>::to_vec) else {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    if lpString1.addr == 0 || !crate::guest::write_cstr(&mut ctx.memory, lpString1.addr, &bytes) {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    lpString1.addr
}

#[win32_derive::dllexport]
pub fn lstrcatA(ctx: &mut Context, lpString1: Ptr<u8>, lpString2: Ptr<u8>) -> u32 {
    // Wine: dlls/kernel32/virtual.c lstrcatA: strcat under __TRY; a fault is NULL with
    // ERROR_INVALID_PARAMETER.
    // (a NULL or unterminated string faults in strcat: the same answer, issue 1130)
    let (Some(dst_len), Some(bytes)) = (
        crate::guest::cstr(&ctx.memory, lpString1.addr).map(|d| d.len() as u32),
        crate::guest::cstr(&ctx.memory, lpString2.addr).map(<[u8]>::to_vec),
    ) else {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    let end = lpString1.addr.checked_add(dst_len);
    if !end.is_some_and(|end| crate::guest::write_cstr(&mut ctx.memory, end, &bytes)) {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    lpString1.addr
}

/// A string of `count` bytes (or nul-terminated for a negative count); None if it isn't all
/// guest memory.
fn read_counted_a(ctx: &Context, addr: u32, count: i32) -> Option<Vec<u8>> {
    if count < 0 {
        Some(ctx.memory.read_cstr(addr).to_vec())
    } else {
        crate::guest::bytes(&ctx.memory, addr, count as usize).map(|b| b.to_vec())
    }
}

// provenance: wine-informed dlls/kernelbase/locale.c get_sort_locale_name
/// The sort an LCID compares with. Wine: dlls/kernelbase/locale.c get_sort_locale_name, then
/// get_language_sort: the neutral and default LCIDs, US English and the invariant locale all
/// use the default sort (Wine's Sorting\Ids has no entry for them). A locale with a section
/// of its own in the sort table (ms_sort.rs: Czech, Hungarian, French, German phone book...)
/// sorts with it; any other compares with the default sort, through the faked registry.
fn sort_for_lcid(lcid: u32) {
    match lcid {
        // LOCALE_NEUTRAL, _USER_DEFAULT, _SYSTEM_DEFAULT, _CUSTOM_DEFAULT,
        // _CUSTOM_UNSPECIFIED, _CUSTOM_UI_DEFAULT, en-US, LOCALE_INVARIANT
        0 | 0x400 | 0x800 | 0xc00 | 0x1000 | 0x1400 | 0x409 | 0x7f => {}
        l if has_sort_section(l) => {}
        _ => crate::faked::faked!(
            "kernel32",
            "CompareString: a locale with no section of its own in the sort table compares with the default sort"
        ),
    }
}

/// Whether Microsoft's sort table has a section (exceptions or compressions) for `lcid`'s sort
/// locale (its LANGID and SORTID bits); without one, Windows sorts the locale with the default
/// table.
fn has_sort_section(lcid: u32) -> bool {
    let locale = lcid & 0x000f_ffff;
    let t = super::ms_sort_table::table();
    t.exception
        .iter()
        .any(|g| g.lcids.iter().any(|(id, _)| *id == locale))
        || t.compression.iter().any(|g| g.lcids.contains(&locale))
}

/// A UTF-16 string of `count` units (or nul-terminated for a negative count, Wine's
/// lstrlenW); None if it isn't all guest memory.
fn read_counted_w(ctx: &Context, addr: u32, count: i32) -> Option<Vec<u16>> {
    let units = |b: &[u8]| -> Vec<u16> {
        b.chunks_exact(2)
            .map(|c| {
                u16::from_le_bytes([
                    c.first().copied().unwrap_or(0),
                    c.get(1).copied().unwrap_or(0),
                ])
            })
            .collect()
    };
    if count >= 0 {
        let n = (count as usize).checked_mul(2)?;
        return crate::guest::bytes(&ctx.memory, addr, n).map(units);
    }
    let mut out = Vec::new();
    let mut at = addr;
    loop {
        let b = crate::guest::bytes(&ctx.memory, at, 2)?;
        let c = u16::from_le_bytes([b.first().copied()?, b.get(1).copied()?]);
        if c == 0 {
            return Some(out);
        }
        out.push(c);
        at = at.checked_add(2)?;
    }
}

fn cstr_result(ord: std::cmp::Ordering) -> i32 {
    match ord {
        std::cmp::Ordering::Less => CSTR::LESS_THAN as i32,
        std::cmp::Ordering::Equal => CSTR::EQUAL as i32,
        std::cmp::Ordering::Greater => CSTR::GREATER_THAN as i32,
    }
}

/// CompareStringW(locale, NORM_IGNORECASE) on host strings, for user32's sorted controls
/// (Wine: dlls/user32/listbox.c LISTBOX_lstrcmpiW): <0, 0 or >0 (CSTR_* less 2).
pub(crate) fn compare_nocase(locale: u32, a: &[u16], b: &[u16]) -> i32 {
    sort_for_lcid(locale);
    super::ms_sort::set_locale(locale);
    compare_string_ex(1, Some(a), Some(b)).wrapping_sub(2)
}

// provenance: wine-informed dlls/kernelbase/locale.c CompareStringEx
/// CompareStringEx's work, from its flag check on. Wine: dlls/kernelbase/locale.c
/// CompareStringEx: unsupported flags are ERROR_INVALID_FLAGS, then NULL strings
/// ERROR_INVALID_PARAMETER; the strings compare in the thread's sort locale (ms_sort.rs
/// compare).
fn compare_string_ex(flags: u32, a: Option<&[u16]>, b: Option<&[u16]>) -> i32 {
    if super::ms_sort::invalid_flags(flags) {
        super::set_last_error(1004); // ERROR_INVALID_FLAGS
        return 0;
    }
    let (Some(a), Some(b)) = (a, b) else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    cstr_result(super::ms_sort::compare(flags, a, b))
}

// provenance: wine-informed dlls/kernelbase/locale.c CompareStringA
/// Wine: dlls/kernelbase/locale.c CompareStringA: NULL strings are ERROR_INVALID_PARAMETER,
/// SORT_DIGITSASNUMBERS ERROR_INVALID_FLAGS; a negative length is strlen; the strings are
/// converted from the locale's code page (Windows-1252 here) and compared by CompareStringW.
#[win32_derive::dllexport]
pub fn CompareStringA(
    ctx: &mut Context,
    Locale: u32,
    dwCmpFlags: u32,
    lpString1: Ptr<u8>,
    cchCount1: i32,
    lpString2: Ptr<u8>,
    cchCount2: i32,
) -> i32 {
    if lpString1.addr == 0 || lpString2.addr == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    if super::ms_sort::invalid_flags(dwCmpFlags & super::ms_sort::SORT_DIGITSASNUMBERS) {
        super::set_last_error(1004); // ERROR_INVALID_FLAGS
        return 0;
    }
    // (a bad pointer faults: guest::bad_pointer)
    let Some(a) = read_counted_a(ctx, lpString1.addr, cchCount1) else {
        crate::guest::bad_pointer("CompareStringA", lpString1.addr);
        return 0;
    };
    let Some(b) = read_counted_a(ctx, lpString2.addr, cchCount2) else {
        crate::guest::bad_pointer("CompareStringA", lpString2.addr);
        return 0;
    };
    // Wine converts with the locale's ANSI code page (or CP_ACP for LOCALE_USE_CP_ACP); every
    // locale's is Windows-1252 here (issue 0745).
    // (The default locales are US English here, whose code page that is.)
    if !matches!(Locale, 0 | 0x400 | 0x800) && Locale & 0x3ff != 0x09 {
        crate::faked::faked!(
            "kernel32",
            "CompareStringA: strings converted from Windows-1252 whatever the locale's code page"
        );
    }
    let wide = |s: &[u8]| -> Vec<u16> { s.iter().map(|&c| super::cp1252_to_unicode(c)).collect() };
    sort_for_lcid(Locale);
    super::ms_sort::set_locale(Locale);
    compare_string_ex(dwCmpFlags, Some(&wide(&a)), Some(&wide(&b)))
}

// provenance: wine-informed dlls/kernelbase/locale.c CompareStringW
/// Wine: dlls/kernelbase/locale.c CompareStringW: the LCID's sort (sort_for_lcid), then
/// CompareStringEx (compare_string_ex); a negative length is lstrlenW.
#[win32_derive::dllexport]
pub fn CompareStringW(
    ctx: &mut Context,
    Locale: u32,
    dwCmpFlags: u32,
    lpString1: Ptr<u16>,
    cchCount1: i32,
    lpString2: Ptr<u16>,
    cchCount2: i32,
) -> i32 {
    sort_for_lcid(Locale);
    super::ms_sort::set_locale(Locale);
    if super::ms_sort::invalid_flags(dwCmpFlags) {
        super::set_last_error(1004); // ERROR_INVALID_FLAGS
        return 0;
    }
    let read = |ctx: &Context, p: u32, n: i32| -> Result<Option<Vec<u16>>, ()> {
        if p == 0 {
            return Ok(None);
        }
        read_counted_w(ctx, p, n).map(Some).ok_or(())
    };
    let Ok(a) = read(ctx, lpString1.addr, cchCount1) else {
        crate::guest::bad_pointer("CompareStringW", lpString1.addr);
        return 0;
    };
    let Ok(b) = read(ctx, lpString2.addr, cchCount2) else {
        crate::guest::bad_pointer("CompareStringW", lpString2.addr);
        return 0;
    };
    compare_string_ex(dwCmpFlags, a.as_deref(), b.as_deref())
}

// provenance: wine-informed dlls/kernelbase/string.c lstrcmpA, lstrcmpiA, lstrcmpW, lstrcmpiW
/// lstrcmpiA. Wine: dlls/kernelbase/string.c lstrcmpiA: NULL against NULL is 0, a NULL one
/// sorts first; otherwise CompareStringA(thread locale, NORM_IGNORECASE | LOCALE_USE_CP_ACP)
/// - 2.
#[win32_derive::dllexport]
pub fn lstrcmpiA(ctx: &mut Context, lpString1: Ptr<u8>, lpString2: Ptr<u8>) -> i32 {
    lstrcmp_a(
        ctx,
        NORM_IGNORECASE | super::ms_sort::LOCALE_USE_CP_ACP,
        lpString1,
        lpString2,
    )
}

// provenance: wine-informed dlls/kernelbase/string.c lstrcmpA
/// lstrcmpA. Wine: dlls/kernelbase/string.c lstrcmpA: as lstrcmpiA, with LOCALE_USE_CP_ACP.
#[win32_derive::dllexport]
pub fn lstrcmpA(ctx: &mut Context, lpString1: Ptr<u8>, lpString2: Ptr<u8>) -> i32 {
    lstrcmp_a(ctx, super::ms_sort::LOCALE_USE_CP_ACP, lpString1, lpString2)
}

// provenance: wine-informed dlls/kernelbase/string.c lstrcmpW
/// lstrcmpW. Wine: dlls/kernelbase/string.c lstrcmpW: CompareStringW(thread locale, 0) - 2,
/// NULLs as lstrcmpA.
#[win32_derive::dllexport]
pub fn lstrcmpW(ctx: &mut Context, lpString1: Ptr<u16>, lpString2: Ptr<u16>) -> i32 {
    lstrcmp_w(ctx, 0, lpString1, lpString2)
}

// provenance: wine-informed dlls/kernelbase/string.c lstrcmpiW
/// lstrcmpiW. Wine: dlls/kernelbase/string.c lstrcmpiW: CompareStringW(thread locale,
/// NORM_IGNORECASE) - 2, NULLs as lstrcmpA.
#[win32_derive::dllexport]
pub fn lstrcmpiW(ctx: &mut Context, lpString1: Ptr<u16>, lpString2: Ptr<u16>) -> i32 {
    lstrcmp_w(ctx, NORM_IGNORECASE, lpString1, lpString2)
}

fn lstrcmp_nulls(a: u32, b: u32) -> Option<i32> {
    match (a, b) {
        (0, 0) => Some(0),
        (0, _) => Some(-1),
        (_, 0) => Some(1),
        _ => None,
    }
}

fn lstrcmp_a(ctx: &mut Context, flags: u32, a: Ptr<u8>, b: Ptr<u8>) -> i32 {
    if let Some(r) = lstrcmp_nulls(a.addr, b.addr) {
        return r;
    }
    let lcid = super::GetThreadLocale(ctx);
    CompareStringA(ctx, lcid, flags, a, -1, b, -1).wrapping_sub(2)
}

fn lstrcmp_w(ctx: &mut Context, flags: u32, a: Ptr<u16>, b: Ptr<u16>) -> i32 {
    if let Some(r) = lstrcmp_nulls(a.addr, b.addr) {
        return r;
    }
    let lcid = super::GetThreadLocale(ctx);
    CompareStringW(ctx, lcid, flags, a, -1, b, -1).wrapping_sub(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::context;

    /// lstrcpyA/lstrcatA with a NULL source: Wine's strcpy/strcat fault under __TRY
    /// (dlls/kernel32/virtual.c lstrcpyA, lstrcatA): NULL with ERROR_INVALID_PARAMETER, the
    /// destination untouched.
    #[test]
    fn lstrcpy_lstrcat_null_source() {
        let mut ctx = context();
        ctx.memory.write::<[u8; 4]>(0x2000, *b"abc\0");
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(lstrcpyA(&mut ctx, Ptr::new(0x2000), Ptr::new(0)), 0);
        assert_eq!(crate::kernel32::last_error(), 87);
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(lstrcatA(&mut ctx, Ptr::new(0x2000), Ptr::new(0)), 0);
        assert_eq!(crate::kernel32::last_error(), 87);
        assert_eq!(ctx.memory.read::<[u8; 4]>(0x2000), *b"abc\0");
    }

    /// lstrlenA/W of a string that faults (kernel32/tests/thread.c's 0xdeadbeef, null) is 0
    /// with ERROR_INVALID_PARAMETER, as Wine's KERNELBASE_lstrlenA/W; a real string its length.
    #[test]
    fn lstrlen_of_bad_pointers() {
        let mut ctx = context();
        ctx.memory.write::<[u8; 4]>(0x2000, *b"abc\0");
        ctx.memory
            .write::<[u16; 3]>(0x2100, [b'h' as u16, b'i' as u16, 0]);
        assert_eq!(lstrlenA(&mut ctx, Ptr::new(0x2000)), 3);
        assert_eq!(crate::kernel32::lstrlenW(&mut ctx, Ptr::new(0x2100)), 2);
        for bad in [0, 0xdeadbeef, 0xffff_fff0] {
            crate::kernel32::set_last_error(0);
            assert_eq!(lstrlenA(&mut ctx, Ptr::new(bad)), 0);
            assert_eq!(crate::kernel32::last_error(), 87);
            assert_eq!(crate::kernel32::lstrlenW(&mut ctx, Ptr::new(bad)), 0);
        }
    }
}
