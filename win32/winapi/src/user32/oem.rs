//! CharToOemA/CharToOemBuffA and OemToCharA/OemToCharBuffA: ANSI (1252) <-> OEM (437) text, with
//! each code page's best fit, as WideCharToMultiByte gives it.

#![allow(non_snake_case)]

use runtime::Context;

// provenance: wine-data/fact code pages 1252 and 437 with their best fit (Microsoft's tables, as
// Wine's nls/c_1252.nls and nls/c_437.nls carry them), composed byte for byte.
/// CharToOem's byte for each code page 1252 byte: WideCharToMultiByte(437) of its character, with
/// code page 437's best fit (Wine's nls/c_1252.nls MB table, then c_437.nls WC table).
const ANSI_TO_OEM: [u8; 256] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
    0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f,
    0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f,
    0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x4b, 0x4c, 0x4d, 0x4e, 0x4f,
    0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x5b, 0x5c, 0x5d, 0x5e, 0x5f,
    0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x6b, 0x6c, 0x6d, 0x6e, 0x6f,
    0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x7b, 0x7c, 0x7d, 0x7e, 0x7f,
    0x3f, 0x3f, 0x2c, 0x9f, 0x2c, 0x2e, 0x2b, 0xd8, 0x5e, 0x25, 0x53, 0x3c, 0x4f, 0x3f, 0x5a, 0x3f,
    0x3f, 0x60, 0x27, 0x22, 0x22, 0x07, 0x2d, 0x2d, 0x7e, 0x54, 0x73, 0x3e, 0x6f, 0x3f, 0x7a, 0x59,
    0xff, 0xad, 0x9b, 0x9c, 0x0f, 0x9d, 0xdd, 0x15, 0x22, 0x63, 0xa6, 0xae, 0xaa, 0x2d, 0x72, 0x5f,
    0xf8, 0xf1, 0xfd, 0x33, 0x27, 0xe6, 0x14, 0xfa, 0x2c, 0x31, 0xa7, 0xaf, 0xac, 0xab, 0x5f, 0xa8,
    0x41, 0x41, 0x41, 0x41, 0x8e, 0x8f, 0x92, 0x80, 0x45, 0x90, 0x45, 0x45, 0x49, 0x49, 0x49, 0x49,
    0x44, 0xa5, 0x4f, 0x4f, 0x4f, 0x4f, 0x99, 0x78, 0x4f, 0x55, 0x55, 0x55, 0x9a, 0x59, 0x5f, 0xe1,
    0x85, 0xa0, 0x83, 0x61, 0x84, 0x86, 0x91, 0x87, 0x8a, 0x82, 0x88, 0x89, 0x8d, 0xa1, 0x8c, 0x8b,
    0x64, 0xa4, 0x95, 0xa2, 0x93, 0x6f, 0x94, 0xf6, 0x6f, 0x97, 0xa3, 0x96, 0x81, 0x79, 0x5f, 0x98,
];
/// OemToChar's byte for each code page 437 byte: WideCharToMultiByte(1252) of its character, with
/// code page 1252's best fit (Wine's nls/c_437.nls MB table, then c_1252.nls WC table).
const OEM_TO_ANSI: [u8; 256] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
    0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x2b, 0x2c, 0x2d, 0x2e, 0x2f,
    0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f,
    0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x4b, 0x4c, 0x4d, 0x4e, 0x4f,
    0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x5b, 0x5c, 0x5d, 0x5e, 0x5f,
    0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x6b, 0x6c, 0x6d, 0x6e, 0x6f,
    0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x7b, 0x7c, 0x7d, 0x7e, 0x7f,
    0xc7, 0xfc, 0xe9, 0xe2, 0xe4, 0xe0, 0xe5, 0xe7, 0xea, 0xeb, 0xe8, 0xef, 0xee, 0xec, 0xc4, 0xc5,
    0xc9, 0xe6, 0xc6, 0xf4, 0xf6, 0xf2, 0xfb, 0xf9, 0xff, 0xd6, 0xdc, 0xa2, 0xa3, 0xa5, 0x50, 0x83,
    0xe1, 0xed, 0xf3, 0xfa, 0xf1, 0xd1, 0xaa, 0xba, 0xbf, 0xac, 0xac, 0xbd, 0xbc, 0xa1, 0xab, 0xbb,
    0xa6, 0xa6, 0xa6, 0xa6, 0xa6, 0xa6, 0xa6, 0x2b, 0x2b, 0xa6, 0xa6, 0x2b, 0x2b, 0x2b, 0x2b, 0x2b,
    0x2b, 0x2d, 0x2d, 0x2b, 0x2d, 0x2b, 0xa6, 0xa6, 0x2b, 0x2b, 0x2d, 0x2d, 0xa6, 0x2d, 0x2b, 0x2d,
    0x2d, 0x2d, 0x2d, 0x2b, 0x2b, 0x2b, 0x2b, 0x2b, 0x2b, 0x2b, 0x2b, 0xa6, 0x5f, 0xa6, 0xa6, 0xaf,
    0x61, 0xdf, 0x47, 0x70, 0x53, 0x73, 0xb5, 0x74, 0x46, 0x54, 0x4f, 0x64, 0x38, 0x66, 0x65, 0x6e,
    0x3d, 0xb1, 0x3d, 0x3d, 0x28, 0x29, 0xf7, 0x98, 0xb0, 0xb7, 0xb7, 0x76, 0x6e, 0xb2, 0xa6, 0xa0,
];

/// Each of `len` bytes at `s` mapped through `table` into `d` (the same buffer is allowed). An
/// unreadable or unwritable range: FALSE after guest::bad_pointer (ERROR_NOACCESS), as Windows'
/// access violation inside the call. (No #[track_caller]: the source's and the destination's
/// bad_pointer sites stay apart.)
fn convert(ctx: &mut Context, call: &str, s: u32, d: u32, len: u32, table: &[u8; 256]) -> bool {
    if s == 0 || d == 0 {
        return false;
    }
    let Some(src) = crate::guest::user_bytes(&ctx.memory, s, len as usize).map(|b| b.to_vec())
    else {
        crate::guest::bad_pointer(call, s);
        return false;
    };
    let Some(dst) = crate::guest::user_bytes_mut(&mut ctx.memory, d, len as usize) else {
        crate::guest::bad_pointer(call, d);
        return false;
    };
    for (o, &b) in dst.iter_mut().zip(&src) {
        *o = table.get(usize::from(b)).copied().unwrap_or(b'?');
    }
    true
}

/// The string's length with its NUL; None (after guest::bad_pointer) if it runs out of the
/// guest's memory first.
#[track_caller]
fn len_with_nul(ctx: &Context, call: &str, s: u32) -> Option<u32> {
    let mut n = 0u32;
    loop {
        let Some(&c) =
            crate::guest::user_bytes(&ctx.memory, s.wrapping_add(n), 1).and_then(|b| b.first())
        else {
            crate::guest::bad_pointer(call, s.wrapping_add(n));
            return None;
        };
        if c == 0 {
            return n.checked_add(1);
        }
        n = n.checked_add(1)?;
    }
}

/// Wine: dlls/user32/lstr.c CharToOemBuffA: FALSE for a NULL source or destination; else the
/// `len` bytes converted ANSI -> Unicode -> OEM with code page 437's best fit (WideCharToMultiByte), TRUE.
#[win32_derive::dllexport(nolock)]
pub fn CharToOemBuffA(ctx: &mut Context, lpszSrc: u32, lpszDst: u32, cchDstLength: u32) -> bool {
    convert(
        ctx,
        "CharToOemBuffA",
        lpszSrc,
        lpszDst,
        cchDstLength,
        &ANSI_TO_OEM,
    )
}

/// Wine: dlls/user32/lstr.c CharToOemA: CharToOemBuffA over the string and its NUL.
#[win32_derive::dllexport(nolock)]
pub fn CharToOemA(ctx: &mut Context, pSrc: u32, pDst: u32) -> bool {
    if pSrc == 0 || pDst == 0 {
        return false;
    }
    let Some(len) = len_with_nul(ctx, "CharToOemA", pSrc) else {
        return false;
    };
    convert(ctx, "CharToOemA", pSrc, pDst, len, &ANSI_TO_OEM)
}

/// Wine: dlls/user32/lstr.c OemToCharBuffA: OEM -> Unicode -> ANSI, as CharToOemBuffA.
#[win32_derive::dllexport(nolock)]
pub fn OemToCharBuffA(ctx: &mut Context, lpszSrc: u32, lpszDst: u32, cchDstLength: u32) -> bool {
    convert(
        ctx,
        "OemToCharBuffA",
        lpszSrc,
        lpszDst,
        cchDstLength,
        &OEM_TO_ANSI,
    )
}

/// Wine: dlls/user32/lstr.c OemToCharA: OemToCharBuffA over the string and its NUL.
#[win32_derive::dllexport(nolock)]
pub fn OemToCharA(ctx: &mut Context, pSrc: u32, pDst: u32) -> bool {
    if pSrc == 0 || pDst == 0 {
        return false;
    }
    let Some(len) = len_with_nul(ctx, "OemToCharA", pSrc) else {
        return false;
    };
    convert(ctx, "OemToCharA", pSrc, pDst, len, &OEM_TO_ANSI)
}

/// The string's length in UTF-16 units with its NUL; None (after guest::bad_pointer) if it runs
/// out of the guest's memory first.
fn wlen_with_nul(ctx: &Context, call: &str, s: u32) -> Option<u32> {
    let mut n = 0u32;
    loop {
        let at = s.wrapping_add(n.wrapping_mul(2));
        let Some(c) = crate::guest::user_bytes(&ctx.memory, at, 2)
            .and_then(|b| b.first_chunk::<2>())
            .map(|b| u16::from_le_bytes(*b))
        else {
            crate::guest::bad_pointer(call, at);
            return None;
        };
        if c == 0 {
            return n.checked_add(1);
        }
        n = n.checked_add(1)?;
    }
}

/// Wine: dlls/user32/lstr.c CharToOemBuffW: FALSE for a NULL source or destination; else
/// WideCharToMultiByte(CP_OEMCP, 0, s, len, d, len * 2, "_", NULL): one byte per character,
/// embedded NULs too, '_' for a character code page 437 lacks; TRUE.
#[win32_derive::dllexport(nolock)]
pub fn CharToOemBuffW(ctx: &mut Context, lpszSrc: u32, lpszDst: u32, cchDstLength: u32) -> bool {
    if lpszSrc == 0 || lpszDst == 0 {
        return false;
    }
    let call = "CharToOemBuffW";
    let Some(src) = (cchDstLength as usize)
        .checked_mul(2)
        .and_then(|n| crate::guest::user_bytes(&ctx.memory, lpszSrc, n))
        .map(|b| b.to_vec())
    else {
        crate::guest::bad_pointer(call, lpszSrc);
        return false;
    };
    let Some(dst) = crate::guest::user_bytes_mut(&mut ctx.memory, lpszDst, cchDstLength as usize)
    else {
        crate::guest::bad_pointer(call, lpszDst);
        return false;
    };
    for (o, c) in dst.iter_mut().zip(src.chunks(2)) {
        let u = c.first_chunk::<2>().map_or(0, |b| u16::from_le_bytes(*b));
        *o = crate::kernel32::unicode_to_oem(u, b'_');
    }
    true
}

/// Wine: dlls/user32/lstr.c CharToOemW: CharToOemBuffW over the string and its NUL.
#[win32_derive::dllexport(nolock)]
pub fn CharToOemW(ctx: &mut Context, pSrc: u32, pDst: u32) -> bool {
    if pSrc == 0 || pDst == 0 {
        return false;
    }
    let Some(len) = wlen_with_nul(ctx, "CharToOemW", pSrc) else {
        return false;
    };
    CharToOemBuffW(ctx, pSrc, pDst, len)
}

/// Wine: dlls/user32/lstr.c OemToCharBuffW: FALSE for a NULL source or destination; else
/// MultiByteToWideChar(CP_OEMCP, MB_PRECOMPOSED | MB_USEGLYPHCHARS, s, len, d, len): one
/// character per byte, the glyph characters for the control bytes; TRUE.
#[win32_derive::dllexport(nolock)]
pub fn OemToCharBuffW(ctx: &mut Context, lpszSrc: u32, lpszDst: u32, cchDstLength: u32) -> bool {
    if lpszSrc == 0 || lpszDst == 0 {
        return false;
    }
    let call = "OemToCharBuffW";
    let Some(src) =
        crate::guest::user_bytes(&ctx.memory, lpszSrc, cchDstLength as usize).map(|b| b.to_vec())
    else {
        crate::guest::bad_pointer(call, lpszSrc);
        return false;
    };
    let Some(dst) = (cchDstLength as usize)
        .checked_mul(2)
        .and_then(|n| crate::guest::user_bytes_mut(&mut ctx.memory, lpszDst, n))
    else {
        crate::guest::bad_pointer(call, lpszDst);
        return false;
    };
    for (o, &b) in dst.chunks_mut(2).zip(&src) {
        for (x, y) in o
            .iter_mut()
            .zip(crate::kernel32::oem_to_unicode_glyphs(b).to_le_bytes())
        {
            *x = y;
        }
    }
    true
}

/// Wine: dlls/user32/lstr.c OemToCharW: OemToCharBuffW over the string and its NUL.
#[win32_derive::dllexport(nolock)]
pub fn OemToCharW(ctx: &mut Context, pSrc: u32, pDst: u32) -> bool {
    if pSrc == 0 || pDst == 0 {
        return false;
    }
    let Some(len) = len_with_nul(ctx, "OemToCharW", pSrc) else {
        return false;
    };
    OemToCharBuffW(ctx, pSrc, pDst, len)
}
