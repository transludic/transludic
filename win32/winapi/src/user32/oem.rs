//! CharToOemA/CharToOemBuffA and OemToCharA/OemToCharBuffA: ANSI (1252) <-> OEM (437) text.

#![allow(non_snake_case)]

use runtime::Context;

/// Code page 437's characters 0x80-0xff (Microsoft's cp437 table; 0x00-0x7f are ASCII).
// provenance: wine-data/fact code page 437 (Microsoft's table, as Wine's nls/c_437.nls carries it)
const CP437_HIGH: [u16; 128] = [
    0x00c7, 0x00fc, 0x00e9, 0x00e2, 0x00e4, 0x00e0, 0x00e5, 0x00e7, 0x00ea, 0x00eb, 0x00e8, 0x00ef, 0x00ee, 0x00ec, 0x00c4, 0x00c5,
    0x00c9, 0x00e6, 0x00c6, 0x00f4, 0x00f6, 0x00f2, 0x00fb, 0x00f9, 0x00ff, 0x00d6, 0x00dc, 0x00a2, 0x00a3, 0x00a5, 0x20a7, 0x0192,
    0x00e1, 0x00ed, 0x00f3, 0x00fa, 0x00f1, 0x00d1, 0x00aa, 0x00ba, 0x00bf, 0x2310, 0x00ac, 0x00bd, 0x00bc, 0x00a1, 0x00ab, 0x00bb,
    0x2591, 0x2592, 0x2593, 0x2502, 0x2524, 0x2561, 0x2562, 0x2556, 0x2555, 0x2563, 0x2551, 0x2557, 0x255d, 0x255c, 0x255b, 0x2510,
    0x2514, 0x2534, 0x252c, 0x251c, 0x2500, 0x253c, 0x255e, 0x255f, 0x255a, 0x2554, 0x2569, 0x2566, 0x2560, 0x2550, 0x256c, 0x2567,
    0x2568, 0x2564, 0x2565, 0x2559, 0x2558, 0x2552, 0x2553, 0x256b, 0x256a, 0x2518, 0x250c, 0x2588, 0x2584, 0x258c, 0x2590, 0x2580,
    0x03b1, 0x00df, 0x0393, 0x03c0, 0x03a3, 0x03c3, 0x00b5, 0x03c4, 0x03a6, 0x0398, 0x03a9, 0x03b4, 0x221e, 0x03c6, 0x03b5, 0x2229,
    0x2261, 0x00b1, 0x2265, 0x2264, 0x2320, 0x2321, 0x00f7, 0x2248, 0x00b0, 0x2219, 0x00b7, 0x221a, 0x207f, 0x00b2, 0x25a0, 0x00a0,
];

fn oem_to_unicode(b: u8) -> u16 {
    if b < 0x80 { b as u16 } else { CP437_HIGH.get(usize::from(b & 0x7f)).copied().unwrap_or(0x3f) }
}

/// The OEM byte for a character; '?' (the table's default character) for one 437 lacks.
fn unicode_to_oem(c: u16) -> u8 {
    if c < 0x80 {
        return c as u8;
    }
    match CP437_HIGH.iter().position(|&u| u == c) {
        Some(i) => 0x80 | (i as u8 & 0x7f),
        None => {
            // Windows's WideCharToMultiByte uses c_437's best-fit table here (an accented
            // letter without a 437 code becomes its base letter); there is none here.
            crate::faked::faked!("user32", "CharToOem: no best-fit mapping, '?' for characters 437 lacks");
            b'?'
        }
    }
}

fn convert(ctx: &mut Context, s: u32, d: u32, len: u32, f: impl Fn(u8) -> u8) -> bool {
    if s == 0 || d == 0 {
        return false;
    }
    let Some(src) = crate::guest::bytes(&ctx.memory, s, len as usize).map(|b| b.to_vec()) else {
        return false;
    };
    let Some(dst) = crate::guest::bytes_mut(&mut ctx.memory, d, len as usize) else {
        return false;
    };
    for (o, &b) in dst.iter_mut().zip(&src) {
        *o = f(b);
    }
    true
}

fn ansi_to_oem(b: u8) -> u8 {
    unicode_to_oem(crate::kernel32::cp1252_to_unicode(b))
}

fn oem_to_ansi(b: u8) -> u8 {
    crate::kernel32::unicode_to_cp1252(oem_to_unicode(b)).unwrap_or(b'?')
}

/// The string's length with its NUL; None past the guest's memory.
fn len_with_nul(ctx: &Context, s: u32) -> Option<u32> {
    let mut n = 0u32;
    loop {
        if *crate::guest::bytes(&ctx.memory, s.wrapping_add(n), 1)?.first()? == 0 {
            return n.checked_add(1);
        }
        n = n.checked_add(1)?;
    }
}

/// Wine: dlls/user32/lstr.c CharToOemBuffA: FALSE for a NULL source or destination; else the
/// `len` bytes converted ANSI -> Unicode -> OEM, TRUE.
#[win32_derive::dllexport]
pub fn CharToOemBuffA(ctx: &mut Context, lpszSrc: u32, lpszDst: u32, cchDstLength: u32) -> bool {
    convert(ctx, lpszSrc, lpszDst, cchDstLength, ansi_to_oem)
}

/// Wine: dlls/user32/lstr.c CharToOemA: CharToOemBuffA over the string and its NUL.
#[win32_derive::dllexport]
pub fn CharToOemA(ctx: &mut Context, pSrc: u32, pDst: u32) -> bool {
    if pSrc == 0 || pDst == 0 {
        return false;
    }
    let Some(len) = len_with_nul(ctx, pSrc) else {
        return false;
    };
    convert(ctx, pSrc, pDst, len, ansi_to_oem)
}

/// Wine: dlls/user32/lstr.c OemToCharBuffA: OEM -> Unicode -> ANSI, as CharToOemBuffA.
#[win32_derive::dllexport]
pub fn OemToCharBuffA(ctx: &mut Context, lpszSrc: u32, lpszDst: u32, cchDstLength: u32) -> bool {
    convert(ctx, lpszSrc, lpszDst, cchDstLength, oem_to_ansi)
}

/// Wine: dlls/user32/lstr.c OemToCharA: OemToCharBuffA over the string and its NUL.
#[win32_derive::dllexport]
pub fn OemToCharA(ctx: &mut Context, pSrc: u32, pDst: u32) -> bool {
    if pSrc == 0 || pDst == 0 {
        return false;
    }
    let Some(len) = len_with_nul(ctx, pSrc) else {
        return false;
    };
    convert(ctx, pSrc, pDst, len, oem_to_ansi)
}
