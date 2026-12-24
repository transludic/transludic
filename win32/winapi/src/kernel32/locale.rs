//! Locales by LCID and by name: GetLocaleInfoA/W/Ex, EnumSystemLocalesA/W/Ex, LocaleNameToLCID,
//! LCIDToLocaleName, IsValidLocale(Name), GetUserDefaultLocaleName.
//!
//! kernel32 carries two locales, de-DE (0x407) and en-US (0x409, the user's and the system's
//! default), with every LCTYPE's answer as Wine 12 gives it (locale_data.rs, recorded by deusex-web
//! tools/wineprobe/locale_named.c). Anything else Wine knows (other locales, neutral locales'
//! own data, alternate sorts, the invariant locale, LOCALE_FONTSIGNATURE) is refused with a faked
//! mark. msvcrt's setlocale reads the same data through `carried`, `info_w` and `info_number`.

use runtime::Context;

pub use super::locale_data::Locale;
use super::locale_data::{Info, LOCALES};
use super::set_last_error;
use crate::Ptr;

const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_FLAGS: u32 = 1004;

const LOCALE_RETURN_GENITIVE_NAMES: u32 = 0x1000_0000;
const LOCALE_RETURN_NUMBER: u32 = 0x2000_0000;
const LOCALE_FONTSIGNATURE: u32 = 0x58;
const LOCALE_SSHORTTIME: u32 = 0x79;
const LOCALE_SNAME: u32 = 0x5c;
const LOCALE_ALLOW_NEUTRAL_NAMES: u32 = 0x0800_0000;

/// The user's (and the system's, and every thread's) default locale: en-US, as in the Wine
/// prefix the probe recorded under (GetUserDefaultLCID/GetSystemDefaultLCID/GetThreadLocale 409).
pub const LCID_DEFAULT: u32 = 0x409;

/// The carried locales, in Wine 12's enumeration order.
pub fn carried() -> &'static [Locale] {
    &LOCALES
}

fn by_lcid_exact(lcid: u32) -> Option<&'static Locale> {
    LOCALES.iter().find(|l| l.lcid == lcid)
}

/// The locale an LCID names.
// provenance: wine-informed dlls/kernelbase/locale.c NlsValidateLocale
// Wine: dlls/kernelbase/locale.c NlsValidateLocale: LOCALE_NEUTRAL, LOCALE_USER_DEFAULT,
// LOCALE_SYSTEM_DEFAULT and LOCALE_CUSTOM_DEFAULT/UNSPECIFIED/UI_DEFAULT are the user's/system's
// (UI) locale; a neutral language (SUBLANG_NEUTRAL) is
// its default sublanguage's locale (recorded: GetLocaleInfo of 0x07 is de-DE's, of 0x09
// en-US's); an LCID Wine doesn't know fails. Locales Wine knows but kernel32 doesn't carry fail
// too, with a faked mark.
pub fn by_lcid(lcid: u32) -> Option<&'static Locale> {
    let lcid = match lcid {
        // LOCALE_NEUTRAL, USER_DEFAULT, SYSTEM_DEFAULT, CUSTOM_DEFAULT, CUSTOM_UNSPECIFIED and
        // CUSTOM_UI_DEFAULT: the one user/system/UI locale here (issue 1131).
        0 | 0x400 | 0x800 | 0xc00 | 0x1000 | 0x1400 => LCID_DEFAULT,
        l => l,
    };
    if let Some(l) = by_lcid_exact(lcid) {
        return Some(l);
    }
    if lcid & 0xfc00 == 0 && lcid != 0x7f {
        // A neutral language: the carried locale of that primary language, if any.
        if let Some(l) = LOCALES.iter().find(|l| l.lcid & 0x3ff == lcid) {
            return Some(l);
        }
    }
    crate::faked::faked!(
        kind: "refuses",
        "kernel32",
        "locales: an LCID other than de-DE, en-US, hi-IN, ja-JP, ka-GE, ru-RU and zh-CN (and their default/neutral aliases) is refused as invalid; Wine carries every locale"
    );
    None
}

/// The ANSI code page of a carried locale (its LOCALE_IDEFAULTANSICODEPAGE: 0 for a locale
/// without one, such as hi-IN and ka-GE), None for an LCID kernel32 doesn't carry.
pub fn ansi_code_page(lcid: u32) -> Option<u32> {
    let loc = by_lcid(lcid)?;
    row(loc, 0x1004).ok()?.num
}

/// The locale a name (LOCALE_SNAME, any case, '_' or '-') names.
// provenance: wine-informed dlls/kernelbase/locale.c get_locale_by_name LocaleNameToLCID
// Wine: dlls/kernelbase/locale.c get_locale_by_name: a NULL name is the user's locale; names
// match without regard to case (recorded: "DE-de" and "de_DE" are 0x407). A neutral name ("de")
// has its own data in Wine (only its LCID is recorded, by LocaleNameToLCID): refused here with
// the other names kernel32 doesn't carry.
fn by_name(name: &str) -> Option<&'static Locale> {
    let norm = name.replace('_', "-");
    if let Some(l) = LOCALES.iter().find(|l| l.name.eq_ignore_ascii_case(&norm)) {
        return Some(l);
    }
    if name == "!x-sys-default-locale" {
        return by_lcid_exact(LCID_DEFAULT);
    }
    crate::faked::faked!(
        kind: "refuses",
        "kernel32",
        "locales: a locale name other than de-DE, en-US, hi-IN, ja-JP, ka-GE, ru-RU and zh-CN (a neutral name, the invariant \"\", any other locale) is refused for its data; Wine carries every locale"
    );
    None
}

/// The neutral name's carried locale ("de" is de-DE's language), for LocaleNameToLCID.
fn neutral_name(name: &str) -> Option<&'static Locale> {
    LOCALES.iter().find(|l| {
        l.name
            .split('-')
            .next()
            .is_some_and(|lang| lang.eq_ignore_ascii_case(name))
    })
}

/// Whether the probe recorded this LCTYPE (so a missing row is Wine's refusal, not a gap).
fn recorded(lctype: u32) -> bool {
    matches!(lctype, 0x01..=0x7f | 0x1001..=0x100c | 0x1010..=0x1019)
}

fn row(loc: &'static Locale, lctype: u32) -> Result<&'static Info, u32> {
    let lt = lctype & 0xffff;
    let found = loc.info.iter().find(|i| u32::from(i.lctype) == lt);
    match found {
        Some(i) => Ok(i),
        None => {
            if !recorded(lt) || lt == LOCALE_FONTSIGNATURE {
                crate::faked::faked!(
                    kind: "refuses",
                    "kernel32",
                    "GetLocaleInfo: an LCTYPE whose answer isn't carried (LOCALE_FONTSIGNATURE, or one beyond the recorded range) fails with ERROR_INVALID_FLAGS"
                );
            }
            Err(ERROR_INVALID_FLAGS)
        }
    }
}

/// The W text of `lctype` for `loc` (no terminator), or the error GetLocaleInfoW sets.
pub fn info_w(loc: &'static Locale, lctype: u32) -> Result<&'static str, u32> {
    if lctype & LOCALE_RETURN_NUMBER != 0 {
        return Err(ERROR_INVALID_FLAGS);
    }
    row(loc, lctype).map(|i| i.w)
}

/// The A bytes (the locale's ANSI code page, no terminator) of `lctype` for `loc`.
pub fn info_a(loc: &'static Locale, lctype: u32) -> Result<&'static [u8], u32> {
    row(loc, lctype).and_then(|i| i.a.ok_or(ERROR_INVALID_FLAGS))
}

/// The LOCALE_RETURN_NUMBER value of `lctype` for `loc`.
pub fn info_number(loc: &'static Locale, lctype: u32) -> Result<u32, u32> {
    row(loc, lctype).and_then(|i| i.num.ok_or(ERROR_INVALID_FLAGS))
}

fn write_wide(ctx: &mut Context, buf: u32, units: &[u16]) {
    for (i, u) in units.iter().enumerate() {
        ctx.memory
            .write::<u16>(buf.wrapping_add((i as u32).wrapping_mul(2)), *u);
    }
}

/// GetLocaleInfoW's answer for a validated locale: the size query, the buffer check and the copy.
// provenance: wine-informed dlls/kernelbase/locale.c get_locale_info locale_return_data locale_return_number
// Wine: dlls/kernelbase/locale.c locale_return_data/locale_return_number: LOCALE_RETURN_NUMBER on
// a string is ERROR_INVALID_FLAGS; a number takes 2 WCHARs; len 0 asks for the size (with the
// terminator); a short buffer is ERROR_INSUFFICIENT_BUFFER with nothing written.
fn answer_w(ctx: &mut Context, loc: &'static Locale, lctype: u32, buf: u32, len: i32) -> u32 {
    if lctype & LOCALE_RETURN_NUMBER != 0 {
        let val = match info_number(loc, lctype) {
            Ok(v) => v,
            Err(e) => {
                set_last_error(e);
                return 0;
            }
        };
        if len == 0 {
            return 2;
        }
        if len < 2 {
            // (A negative length too: only 0 is a size query.)
            set_last_error(ERROR_INSUFFICIENT_BUFFER);
            return 0;
        }
        ctx.memory.write::<u32>(buf, val);
        return 2;
    }
    let text = match info_w(loc, lctype) {
        Ok(t) => t,
        Err(e) => {
            set_last_error(e);
            return 0;
        }
    };
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    let n = units.len() as u32;
    if len == 0 {
        return n;
    }
    // A negative length is too short, as Wine's int comparison makes it (issue 0746; recorded:
    // tools/wineprobe/locale_neglen, ERROR_INSUFFICIENT_BUFFER from GetLocaleInfoEx,
    // LCIDToLocaleName and GetUserDefaultLocaleName).
    if i64::from(n) > i64::from(len) {
        set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    }
    write_wide(ctx, buf, &units);
    n
}

// provenance: wine-informed dlls/kernelbase/locale.c GetLocaleInfoW
// Wine: dlls/kernelbase/locale.c GetLocaleInfoW: a negative length or a NULL buffer with a length
// is ERROR_INVALID_PARAMETER, as is an LCID it can't validate.
#[win32_derive::dllexport]
pub fn GetLocaleInfoW(
    ctx: &mut Context,
    Locale: u32,
    LCType: u32,
    lpLCData: u32,
    cchData: i32,
) -> i32 {
    if cchData < 0 || (cchData != 0 && lpLCData == 0) {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(loc) = by_lcid(Locale) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    answer_w(ctx, loc, LCType, lpLCData, cchData) as i32
}

/// GetLocaleInfoA. The A text is Wine 12's own conversion (the locale's ANSI code page with its
/// best fit: de-DE's currency symbol is 0x80, "∞" is "8"), recorded per LCTYPE.
// provenance: wine-informed dlls/kernelbase/locale.c GetLocaleInfoA
// Wine: dlls/kernelbase/locale.c GetLocaleInfoA: the argument checks of GetLocaleInfoW;
// LOCALE_SSHORTTIME and LOCALE_RETURN_GENITIVE_NAMES are ERROR_INVALID_FLAGS; a number (and
// LOCALE_FONTSIGNATURE) is GetLocaleInfoW's with the length halved and the result doubled
// (recorded: RETURN_NUMBER with 1 byte is 4, with 2 bytes ERROR_INSUFFICIENT_BUFFER); text goes
// through WideCharToMultiByte, which fills a short buffer as far as it goes before failing with
// ERROR_INSUFFICIENT_BUFFER (recorded: "Engl" in 4 bytes).
#[win32_derive::dllexport]
pub fn GetLocaleInfoA(
    ctx: &mut Context,
    Locale: u32,
    LCType: u32,
    lpLCData: u32,
    cchData: i32,
) -> i32 {
    if cchData < 0 || (cchData != 0 && lpLCData == 0) {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if LCType & 0xffff == LOCALE_SSHORTTIME || LCType & LOCALE_RETURN_GENITIVE_NAMES != 0 {
        set_last_error(ERROR_INVALID_FLAGS);
        return 0;
    }
    let Some(loc) = by_lcid(Locale) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let len = cchData as u32;
    if LCType & 0xffff == LOCALE_FONTSIGNATURE || LCType & LOCALE_RETURN_NUMBER != 0 {
        return (answer_w(ctx, loc, LCType, lpLCData, (len >> 1) as i32) as i32).wrapping_mul(2);
    }
    let bytes = match row(loc, LCType) {
        Ok(Info { a: Some(a), .. }) => *a,
        Ok(_) => {
            set_last_error(ERROR_INVALID_FLAGS);
            return 0;
        }
        Err(e) => {
            set_last_error(e);
            return 0;
        }
    };
    let n = (bytes.len() as u32).wrapping_add(1);
    if len == 0 {
        return n as i32;
    }
    let fit = n.min(len);
    for i in 0..fit {
        let b = bytes.get(i as usize).copied().unwrap_or(0);
        ctx.memory.write::<u8>(lpLCData.wrapping_add(i), b);
    }
    if n > len {
        set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    }
    n as i32
}

/// The name a guest LPCWSTR holds (None for NULL).
fn read_name(ctx: &Context, name: Ptr<u16>) -> Option<String> {
    (name.addr != 0).then(|| ctx.memory.read_wstr(name.addr).to_string_lossy())
}

// provenance: wine-informed dlls/kernelbase/locale.c GetLocaleInfoEx
// Wine: dlls/kernelbase/locale.c GetLocaleInfoEx: the locale by name (NULL: the user's), else
// ERROR_INVALID_PARAMETER; then GetLocaleInfoW's answer. (Wine doesn't check the buffer
// arguments here.)
#[win32_derive::dllexport]
pub fn GetLocaleInfoEx(
    ctx: &mut Context,
    lpLocaleName: Ptr<u16>,
    LCType: u32,
    lpLCData: u32,
    cchData: i32,
) -> i32 {
    let loc = match read_name(ctx, lpLocaleName) {
        None => by_lcid_exact(LCID_DEFAULT),
        Some(n) => by_name(&n),
    };
    let Some(loc) = loc else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    answer_w(ctx, loc, LCType, lpLCData, cchData) as i32
}

/// Call a stdcall enumeration callback with `args`, the first being a string placed on the
/// guest's stack below its stack pointer; its BOOL result.
fn call_enum(ctx: &mut Context, proc_: u32, text: &[u8], rest: &[u32]) -> bool {
    let esp = ctx.cpu.regs.esp;
    let at = esp.wrapping_sub(64) & !3;
    for (i, b) in text.iter().enumerate() {
        ctx.memory.write::<u8>(at.wrapping_add(i as u32), *b);
    }
    let f = ctx.indirect32(proc_);
    let saved = ctx.cpu.regs.esp;
    ctx.cpu.regs.esp = at.wrapping_sub(16);
    let mut args = vec![at];
    args.extend_from_slice(rest);
    let r = ctx.call_guest(f, &args);
    ctx.cpu.regs.esp = saved;
    r != 0
}

fn wide_bytes(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// EnumSystemLocalesA/W: each carried locale's LCID as "%08x".
// provenance: wine-informed dlls/kernelbase/locale.c EnumSystemLocalesA EnumSystemLocalesW
// Wine: dlls/kernelbase/locale.c EnumSystemLocalesA/W: flags 0 is LCID_SUPPORTED; default sorts
// for LCID_INSTALLED/LCID_SUPPORTED (1, 2), alternate sorts for LCID_ALTERNATE_SORTS (4); the
// callback (stdcall, the name) until it returns FALSE; TRUE. Recorded: Wine 12 lists 0407 before
// 0409, among hundreds of others.
fn enum_system_locales(ctx: &mut Context, proc_: u32, flags: u32, wide: bool) -> bool {
    let flags = if flags == 0 { 2 } else { flags };
    crate::faked::faked!(
        "kernel32",
        "EnumSystemLocales: only the carried locales (de-DE, en-US, hi-IN, ja-JP, ka-GE, ru-RU, zh-CN) are enumerated, no alternate sorts; Wine lists every locale"
    );
    if flags & 3 == 0 {
        return true;
    }
    for loc in carried() {
        let name = format!("{:08x}", loc.lcid);
        let text = if wide {
            wide_bytes(&name)
        } else {
            let mut b = name.into_bytes();
            b.push(0);
            b
        };
        if !call_enum(ctx, proc_, &text, &[]) {
            break;
        }
    }
    true
}

// provenance: wine-informed dlls/kernelbase/locale.c EnumSystemLocalesA
// Wine: dlls/kernelbase/locale.c EnumSystemLocalesA
#[win32_derive::dllexport]
pub fn EnumSystemLocalesA(ctx: &mut Context, lpLocaleEnumProc: u32, dwFlags: u32) -> bool {
    enum_system_locales(ctx, lpLocaleEnumProc, dwFlags, false)
}

// provenance: wine-informed dlls/kernelbase/locale.c EnumSystemLocalesW
// Wine: dlls/kernelbase/locale.c EnumSystemLocalesW
#[win32_derive::dllexport]
pub fn EnumSystemLocalesW(ctx: &mut Context, lpLocaleEnumProc: u32, dwFlags: u32) -> bool {
    enum_system_locales(ctx, lpLocaleEnumProc, dwFlags, true)
}

const LOCALE_USE_CP_ACP: u32 = 0x4000_0000;
const LOCALE_NOUSEROVERRIDE: u32 = 0x8000_0000;
const DATE_SHORTDATE: u32 = 0x1;
const DATE_LONGDATE: u32 = 0x2;
const DATE_YEARMONTH: u32 = 0x8;
const TIME_NOSECONDS: u32 = 0x2;

/// EnumDateFormatsA: enumerates the locale's short/long/year-month date format string.
// provenance: wine-informed dlls/kernel32/locale.c EnumDateFormatsA
// Wine: dlls/kernel32/locale.c EnumDateFormatsA -> Internal_EnumDateFormats
#[win32_derive::dllexport]
pub fn EnumDateFormatsA(
    ctx: &mut Context,
    lpDateFmtEnumProc: u32,
    Locale: u32,
    dwFlags: u32,
) -> bool {
    let mode = dwFlags & !(LOCALE_USE_CP_ACP | LOCALE_NOUSEROVERRIDE);
    let lctype = match mode {
        0 | DATE_SHORTDATE => 0x1f, // LOCALE_SSHORTDATE
        DATE_LONGDATE => 0x20,      // LOCALE_SLONGDATE
        DATE_YEARMONTH => 0x1006,   // LOCALE_SYEARMONTH
        _ => {
            set_last_error(ERROR_INVALID_FLAGS);
            return false;
        }
    };
    if lpDateFmtEnumProc == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(loc) = by_lcid(Locale) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let bytes = match info_a(loc, lctype) {
        Ok(b) => b,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    let mut text = bytes.to_vec();
    text.push(0);
    let _ = call_enum(ctx, lpDateFmtEnumProc, &text, &[]);
    true
}

/// EnumTimeFormatsA: enumerates the locale's time format string.
// provenance: wine-informed dlls/kernel32/locale.c EnumTimeFormatsA
// Wine: dlls/kernel32/locale.c EnumTimeFormatsA: rejects any flag other than LOCALE_USE_CP_ACP
// with ERROR_INVALID_FLAGS (before checking proc: kernel32 tests locale.c 5015).
#[win32_derive::dllexport]
pub fn EnumTimeFormatsA(
    ctx: &mut Context,
    lpTimeFmtEnumProc: u32,
    Locale: u32,
    dwFlags: u32,
) -> bool {
    if dwFlags & !LOCALE_USE_CP_ACP != 0 {
        set_last_error(ERROR_INVALID_FLAGS);
        return false;
    }
    if lpTimeFmtEnumProc == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(loc) = by_lcid(Locale) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let bytes = match info_a(loc, 0x1003 /* LOCALE_STIMEFORMAT */) {
        Ok(b) => b,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    let mut text = bytes.to_vec();
    text.push(0);
    let _ = call_enum(ctx, lpTimeFmtEnumProc, &text, &[]);
    true
}

/// EnumTimeFormatsW: enumerates the locale's time format string (or short time with TIME_NOSECONDS).
// provenance: wine-informed dlls/kernelbase/locale.c EnumTimeFormatsW
// Wine: dlls/kernelbase/locale.c EnumTimeFormatsW -> Internal_EnumTimeFormats
#[win32_derive::dllexport]
pub fn EnumTimeFormatsW(
    ctx: &mut Context,
    lpTimeFmtEnumProc: u32,
    Locale: u32,
    dwFlags: u32,
) -> bool {
    if dwFlags & !(LOCALE_USE_CP_ACP | LOCALE_NOUSEROVERRIDE | TIME_NOSECONDS) != 0 {
        set_last_error(ERROR_INVALID_FLAGS);
        return false;
    }
    if lpTimeFmtEnumProc == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(loc) = by_lcid(Locale) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let lctype = if dwFlags & TIME_NOSECONDS != 0 {
        LOCALE_SSHORTTIME
    } else {
        0x1003 // LOCALE_STIMEFORMAT
    };
    let s = match info_w(loc, lctype) {
        Ok(s) => s,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    let text = wide_bytes(s);
    let _ = call_enum(ctx, lpTimeFmtEnumProc, &text, &[]);
    true
}

/// EnumSystemLocalesEx: each carried locale's name with LOCALE_WINDOWS | LOCALE_SPECIFICDATA.
// provenance: wine-informed dlls/kernelbase/locale.c EnumSystemLocalesEx
// Wine: dlls/kernelbase/locale.c EnumSystemLocalesEx: a reserved pointer is
// ERROR_INVALID_PARAMETER; every locale with its flags (LOCALE_WINDOWS 1 | LOCALE_SPECIFICDATA
// 0x20 for a specific locale) filtered by the wanted flags (0: all); proc(name, flags, lparam)
// until it returns FALSE.
#[win32_derive::dllexport]
pub fn EnumSystemLocalesEx(
    ctx: &mut Context,
    lpLocaleEnumProcEx: u32,
    dwFlags: u32,
    lParam: u32,
    lpReserved: u32,
) -> bool {
    if lpReserved != 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::faked::faked!(
        "kernel32",
        "EnumSystemLocalesEx: only de-DE and en-US are enumerated (no neutral locales, alternate sorts or others); Wine lists every locale"
    );
    let flags = 0x21;
    if dwFlags != 0 && dwFlags & flags == 0 {
        return true;
    }
    for loc in carried() {
        let text = wide_bytes(loc.name);
        if !call_enum(ctx, lpLocaleEnumProcEx, &text, &[flags, lParam]) {
            break;
        }
    }
    true
}

/// LocaleNameToLCID. Recorded under Wine 12: "en-US" 409, "de-DE"/"DE-de"/"de_DE" 407, the neutral
/// "de"/"en" 407/409, "" 7f (the invariant locale), an unknown name 0 with ERROR_INVALID_PARAMETER.
// provenance: wine-informed dlls/kernelbase/locale.c LocaleNameToLCID
// Wine: dlls/kernelbase/locale.c LocaleNameToLCID: without LOCALE_ALLOW_NEUTRAL_NAMES a neutral
// locale gives its default language's LCID.
#[win32_derive::dllexport]
pub fn LocaleNameToLCID(ctx: &mut Context, lpName: Ptr<u16>, dwFlags: u32) -> u32 {
    let Some(name) = read_name(ctx, lpName) else {
        return LCID_DEFAULT;
    };
    if name.is_empty() {
        return 0x7f; // LOCALE_INVARIANT (its data isn't carried)
    }
    if let Some(l) = LOCALES
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case(&name.replace('_', "-")))
    {
        return l.lcid;
    }
    if let Some(l) = neutral_name(&name) {
        if dwFlags & LOCALE_ALLOW_NEUTRAL_NAMES != 0 {
            return l.lcid & 0x3ff;
        }
        return l.lcid;
    }
    crate::faked::faked!(
        kind: "refuses",
        "kernel32",
        "LocaleNameToLCID: a name other than the carried locales (de-DE, en-US, hi-IN, ja-JP, ka-GE, ru-RU, zh-CN, or their languages) gives 0; Wine knows every locale"
    );
    set_last_error(ERROR_INVALID_PARAMETER);
    0
}

/// LCIDToLocaleName: the locale's LOCALE_SNAME. Recorded: 0x07 and 0x09 (neutral) name de-DE and
/// en-US, the defaults en-US, an unknown LCID 0 with ERROR_INVALID_PARAMETER.
// provenance: wine-informed dlls/kernelbase/locale.c LCIDToLocaleName
// Wine: dlls/kernelbase/locale.c LCIDToLocaleName: NlsValidateLocale, then GetLocaleInfoW's
// LOCALE_SNAME answer for the buffer.
#[win32_derive::dllexport]
pub fn LCIDToLocaleName(
    ctx: &mut Context,
    Locale: u32,
    lpName: u32,
    cchName: i32,
    dwFlags: u32,
) -> i32 {
    if dwFlags & LOCALE_ALLOW_NEUTRAL_NAMES != 0 && Locale & 0xfc00 == 0 && Locale > 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "LCIDToLocaleName(LOCALE_ALLOW_NEUTRAL_NAMES): a neutral LCID names its specific locale (neutral locales aren't carried)"
        );
    }
    let Some(loc) = by_lcid(Locale) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    answer_w(ctx, loc, LOCALE_SNAME, lpName, cchName) as i32
}

/// IsValidLocale. Recorded: 409, 407, 7 (neutral German) valid; 400 (and the other defaults) and
/// 9999 not. c07, 809 and every other locale Wine knows aren't carried: reported invalid (faked
/// in by_lcid).
// provenance: wine-informed dlls/kernelbase/locale.c IsValidLocale
// Wine: dlls/kernelbase/locale.c IsValidLocale: valid when locale.nls has it; LOCALE_NEUTRAL,
// LOCALE_USER_DEFAULT and LOCALE_SYSTEM_DEFAULT aren't.
#[win32_derive::dllexport]
pub fn IsValidLocale(_ctx: &mut Context, Locale: u32, _dwFlags: u32) -> bool {
    if matches!(Locale, 0 | 0x400 | 0x800) {
        return false;
    }
    by_lcid(Locale).is_some()
}

// provenance: wine-informed dlls/kernelbase/locale.c IsValidLocaleName
// Wine: dlls/kernelbase/locale.c IsValidLocaleName: LOCALE_NAME_USER_DEFAULT (NULL) isn't; a name
// is when locale.nls lists it.
#[win32_derive::dllexport]
pub fn IsValidLocaleName(ctx: &mut Context, lpLocaleName: Ptr<u16>) -> bool {
    let Some(name) = read_name(ctx, lpLocaleName) else {
        return false;
    };
    by_name(&name).is_some() || neutral_name(&name).is_some()
}

// provenance: wine-informed dlls/kernelbase/locale.c GetUserDefaultLocaleName
// Wine: dlls/kernelbase/locale.c GetUserDefaultLocaleName: the user locale's LOCALE_SNAME.
#[win32_derive::dllexport]
pub fn GetUserDefaultLocaleName(ctx: &mut Context, lpLocaleName: u32, cchLocaleName: i32) -> i32 {
    let Some(loc) = by_lcid_exact(LCID_DEFAULT) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    answer_w(ctx, loc, LOCALE_SNAME, lpLocaleName, cchLocaleName) as i32
}

// provenance: wine-informed dlls/kernelbase/locale.c GetSystemDefaultLCID
// Wine: dlls/kernelbase/locale.c GetSystemDefaultLCID: the system locale (recorded: 409).
#[win32_derive::dllexport]
pub fn GetSystemDefaultLCID(_ctx: &mut Context) -> u32 {
    LCID_DEFAULT
}
