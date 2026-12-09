// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{Ptr, dllexport::win32flags};

#[win32_derive::dllexport]
pub fn GetACP(_ctx: &mut Context) -> u32 {
    1252 // windows-1252
}

#[repr(C)]
#[derive(Debug, Default, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct CPINFO {
    pub MaxCharSize: u32,
    pub DefaultChar: [u8; 2],
    pub LeadByte: [u8; 12],
    /// Windows' CPINFO is 20 bytes: the three fields above come to 18, and the
    /// u32 alignment rounds it up. Spelled out because zerocopy won't derive
    /// IntoBytes for a struct that has padding it cannot see.
    pub _pad: [u8; 2],
}

#[win32_derive::dllexport]
pub fn GetCPInfo(ctx: &mut Context, _CodePage: u32, lpCPInfo: Ptr<CPINFO>) -> bool {
    // A single-byte codepage, so no lead byte ranges.
    let info = CPINFO {
        MaxCharSize: 1,
        DefaultChar: [b'?', 0],
        LeadByte: [0; 12],
        _pad: [0; 2],
    };
    ctx.memory.write(lpCPInfo.addr, info);
    true
}

// CT_CTYPE1 character classification bits.
win32flags! {
    pub struct C1 {
        const UPPER  = 0x001;
        const LOWER  = 0x002;
        const DIGIT  = 0x004;
        const SPACE  = 0x008;
        const PUNCT  = 0x010;
        const CNTRL  = 0x020;
        const BLANK  = 0x040;
        const XDIGIT = 0x080;
        const ALPHA  = 0x100;
    }
}

/// CT_CTYPE1 character classification of an ASCII-ish character.
fn ctype1(c: u32) -> C1 {
    if c > 0xff {
        return C1::ALPHA; // close enough
    }
    let c = c as u8;
    let mut t = C1::empty();
    t.set(C1::UPPER, c.is_ascii_uppercase());
    t.set(C1::LOWER, c.is_ascii_lowercase());
    t.set(C1::DIGIT, c.is_ascii_digit());
    t.set(C1::SPACE, c == b' ' || (0x9..=0xd).contains(&c));
    t.set(C1::PUNCT, c.is_ascii_punctuation());
    t.set(C1::CNTRL, c < 0x20 || c == 0x7f);
    t.set(C1::BLANK, c == b' ' || c == 0x9);
    t.set(C1::XDIGIT, c.is_ascii_hexdigit());
    t.set(C1::ALPHA, c.is_ascii_alphabetic() || c >= 0x80);
    t
}

#[win32_derive::dllexport]
pub fn GetStringTypeA(
    ctx: &mut Context,
    _Locale: u32,
    dwInfoType: u32,
    lpSrcStr: Ptr<u8>,
    cchSrc: i32,
    lpCharType: Ptr<u16>,
) -> bool {
    if dwInfoType != 1 {
        log::warn!("GetStringTypeA: unimplemented type {dwInfoType}");
        return false;
    }
    let len = if cchSrc < 0 {
        ctx.memory.read_cstr(lpSrcStr.addr).len() + 1
    } else {
        cchSrc as usize
    };
    for i in 0..len as u32 {
        let c = ctx.memory.read::<u8>(lpSrcStr.addr + i);
        ctx.memory
            .write::<u16>(lpCharType.addr + i * 2, ctype1(c as u32).bits() as u16);
    }
    true
}

#[win32_derive::dllexport]
pub fn GetStringTypeW(
    ctx: &mut Context,
    dwInfoType: u32,
    lpSrcStr: Ptr<u16>,
    cchSrc: i32,
    lpCharType: Ptr<u16>,
) -> bool {
    if dwInfoType != 1 {
        log::warn!("GetStringTypeW: unimplemented type {dwInfoType}");
        return false;
    }
    let len = if cchSrc < 0 {
        let mut n = 0;
        while ctx.memory.read::<u16>(lpSrcStr.addr + n * 2) != 0 {
            n += 1;
        }
        n + 1
    } else {
        cchSrc as u32
    };
    for i in 0..len {
        let c = ctx.memory.read::<u16>(lpSrcStr.addr + i * 2);
        ctx.memory
            .write::<u16>(lpCharType.addr + i * 2, ctype1(c as u32).bits() as u16);
    }
    true
}

/// ASCII-only character mapping for LCMapString*.
fn lcmap_char(c: u32, flags: u32) -> u32 {
    const LCMAP_LOWERCASE: u32 = 0x100;
    const LCMAP_UPPERCASE: u32 = 0x200;
    if c < 0x80 {
        if flags & LCMAP_LOWERCASE != 0 {
            return (c as u8).to_ascii_lowercase() as u32;
        }
        if flags & LCMAP_UPPERCASE != 0 {
            return (c as u8).to_ascii_uppercase() as u32;
        }
    }
    c
}

#[win32_derive::dllexport]
pub fn LCMapStringA(
    ctx: &mut Context,
    _Locale: u32,
    dwMapFlags: u32,
    lpSrcStr: Ptr<u8>,
    cchSrc: i32,
    lpDestStr: Ptr<u8>,
    cchDest: i32,
) -> i32 {
    let len = if cchSrc < 0 {
        ctx.memory.read_cstr(lpSrcStr.addr).len() as u32 + 1
    } else {
        cchSrc as u32
    };
    if cchDest == 0 {
        return len as i32;
    }
    if (cchDest as u32) < len {
        return 0;
    }
    for i in 0..len {
        let c = ctx.memory.read::<u8>(lpSrcStr.addr + i);
        ctx.memory
            .write::<u8>(lpDestStr.addr + i, lcmap_char(c as u32, dwMapFlags) as u8);
    }
    len as i32
}

#[win32_derive::dllexport]
pub fn LCMapStringW(
    ctx: &mut Context,
    _Locale: u32,
    dwMapFlags: u32,
    lpSrcStr: Ptr<u16>,
    cchSrc: i32,
    lpDestStr: Ptr<u16>,
    cchDest: i32,
) -> i32 {
    let len = if cchSrc < 0 {
        let mut n = 0;
        while ctx.memory.read::<u16>(lpSrcStr.addr + n * 2) != 0 {
            n += 1;
        }
        n + 1
    } else {
        cchSrc as u32
    };
    if cchDest == 0 {
        return len as i32;
    }
    if (cchDest as u32) < len {
        return 0;
    }
    for i in 0..len {
        let c = ctx.memory.read::<u16>(lpSrcStr.addr + i * 2);
        ctx.memory.write::<u16>(
            lpDestStr.addr + i * 2,
            lcmap_char(c as u32, dwMapFlags) as u16,
        );
    }
    len as i32
}

/// Windows-1252's 0x80..0x9f (elsewhere it matches Latin-1); 0 = undefined.
const CP1252_HIGH: [u16; 32] = [
    0x20ac, 0, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160, 0x2039,
    0x0152, 0, 0x017d, 0, 0, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x02dc,
    0x2122, 0x0161, 0x203a, 0x0153, 0, 0x017e, 0x0178,
];

const CP_UTF8: u32 = 65001;

pub(crate) fn cp1252_to_unicode(b: u8) -> u16 {
    match b {
        0x80..=0x9f => match CP1252_HIGH[(b - 0x80) as usize] {
            0 => b as u16,
            u => u,
        },
        _ => b as u16,
    }
}

pub(crate) fn unicode_to_cp1252(u: u16) -> Option<u8> {
    match u {
        0..=0x7f | 0xa0..=0xff => Some(u as u8),
        _ => CP1252_HIGH
            .iter()
            .position(|&c| c == u && c != 0)
            .map(|i| 0x80 + i as u8),
    }
}

/// Convert between the ANSI code page (Windows-1252, or UTF-8 when asked for) and UTF-16.
/// Lengths of -1 mean "nul-terminated, including the nul"; a destination size of 0 asks for
/// the size needed.
#[win32_derive::dllexport]
pub fn MultiByteToWideChar(
    ctx: &mut Context,
    CodePage: u32,
    _dwFlags: u32, /* MULTI_BYTE_TO_WIDE_CHAR_FLAGS */
    lpMultiByteStr: Ptr<u8>,
    cbMultiByte: i32,
    lpWideCharStr: Ptr<u16>,
    cchWideChar: i32,
) -> i32 {
    // Wine: dlls/kernelbase/locale.c MultiByteToWideChar: no source, a zero source length, a
    // destination size without a destination or a negative one is ERROR_INVALID_PARAMETER.
    if lpMultiByteStr.addr == 0
        || cbMultiByte == 0
        || (lpWideCharStr.addr == 0 && cchWideChar != 0)
        || cchWideChar < 0
    {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let src: Vec<u8> = match cbMultiByte {
        n if n < 0 => {
            let mut v = ctx.memory.read_cstr(lpMultiByteStr.addr).to_vec();
            v.push(0);
            v
        }
        // Wine reads srclen bytes (a bad pointer faults: guest::bad_pointer).
        n => match crate::guest::bytes(&ctx.memory, lpMultiByteStr.addr, n as usize) {
            Some(b) => b.to_vec(),
            None => {
                crate::guest::bad_pointer("MultiByteToWideChar", lpMultiByteStr.addr);
                return 0;
            }
        },
    };
    let out: Vec<u16> = if CodePage == CP_UTF8 {
        String::from_utf8_lossy(&src).encode_utf16().collect()
    } else {
        src.iter().map(|&b| cp1252_to_unicode(b)).collect()
    };
    if cchWideChar == 0 {
        return out.len() as i32;
    }
    // A buffer that is too small is filled before the call fails, as on Windows.
    let n = out.len().min(cchWideChar as usize);
    for (i, u) in out[..n].iter().enumerate() {
        ctx.memory
            .write::<u16>(lpWideCharStr.addr + 2 * i as u32, *u);
    }
    if n < out.len() {
        super::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    n as i32
}
#[win32_derive::dllexport]
pub fn WideCharToMultiByte(
    ctx: &mut Context,
    CodePage: u32,
    _dwFlags: u32,
    lpWideCharStr: Ptr<u16>,
    cchWideChar: i32,
    lpMultiByteStr: Ptr<u8>,
    cbMultiByte: i32,
    lpDefaultChar: Ptr<u8>,
    lpUsedDefaultChar: Ptr<bool>,
) -> i32 {
    // Wine: dlls/kernelbase/locale.c WideCharToMultiByte: no source, a zero source length, a
    // destination size without a destination or a negative one is ERROR_INVALID_PARAMETER.
    if lpWideCharStr.addr == 0
        || cchWideChar == 0
        || (lpMultiByteStr.addr == 0 && cbMultiByte != 0)
        || cbMultiByte < 0
    {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let src: Vec<u16> = match cchWideChar {
        n if n < 0 => {
            let mut v = ctx.memory.read_wstr(lpWideCharStr.addr).into_vec();
            v.push(0);
            v
        }
        n => (0..n as u32)
            .map(|i| ctx.memory.read::<u16>(lpWideCharStr.addr + 2 * i))
            .collect(),
    };
    let default = if lpDefaultChar.addr != 0 {
        ctx.memory.read::<u8>(lpDefaultChar.addr)
    } else {
        b'?'
    };
    let mut used_default = false;
    let out: Vec<u8> = if CodePage == CP_UTF8 {
        String::from_utf16_lossy(&src).into_bytes()
    } else {
        src.iter()
            .map(|&u| {
                unicode_to_cp1252(u).unwrap_or_else(|| {
                    used_default = true;
                    default
                })
            })
            .collect()
    };
    if lpUsedDefaultChar.addr != 0 {
        ctx.memory
            .write::<u32>(lpUsedDefaultChar.addr, used_default as u32);
    }
    if cbMultiByte == 0 {
        return out.len() as i32;
    }
    // A buffer that is too small is filled before the call fails, as on Windows. MSVCRT's
    // _wtol relies on it: it converts into a 20-byte buffer and parses what is there, so
    // _wtoi("11]=...") (a longer string) must still give 11.
    let n = out.len().min(cbMultiByte as usize);
    // Wine stores into dst (a bad pointer faults: guest::bad_pointer).
    let Some(prefix) = out.get(..n) else { return 0 }; // (n <= out.len())
    if !crate::guest::write_bytes(&mut ctx.memory, lpMultiByteStr.addr, prefix) {
        crate::guest::bad_pointer("WideCharToMultiByte", lpMultiByteStr.addr);
        return 0;
    }
    if n < out.len() {
        super::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    n as i32
}
#[win32_derive::dllexport]
pub fn GetOEMCP(_ctx: &mut Context) -> u32 {
    437 // the US OEM code page, alongside GetACP's 1252
}
