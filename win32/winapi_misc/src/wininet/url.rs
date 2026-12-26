// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// InternetCanonicalizeUrlW follows Wine's dlls/kernelbase/path.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernelbase/path.c:
//   Copyright 2018 Nikolay Sivov
//   Copyright 2018 Zhiyi Zhang
//   Copyright 2021-2023 Zebediah Figura
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! WinINet URL canonicalization pipeline and shared UTF-16 URL helpers
//! (`InternetCanonicalizeUrlW`; URL cracking and structural canonicalization live in `url_wine`).
// provenance-default: wine-informed (behaviour from Wine's wininet internet.c and kernelbase path.c)

use runtime::Context;

pub(super) const ERROR_INVALID_PARAMETER: u32 = 87;
pub(super) const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub(super) const ERROR_INTERNET_UNRECOGNIZED_SCHEME: u32 = 12006;

const ICU_NO_ENCODE: u32 = 0x2000_0000;
pub(super) const ICU_DECODE: u32 = 0x1000_0000;
const ICU_NO_META: u32 = 0x0800_0000;
const ICU_ENCODE_SPACES_ONLY: u32 = 0x0400_0000;
const ICU_ENCODE_PERCENT: u32 = 0x0000_1000;
pub(super) const ICU_ESCAPE: u32 = 0x8000_0000;

pub(super) const INTERNET_SCHEME_UNKNOWN: i32 = -1;
pub(super) const INTERNET_SCHEME_FTP: i32 = 1;
const INTERNET_SCHEME_GOPHER: i32 = 2;
pub(super) const INTERNET_SCHEME_HTTP: i32 = 3;
pub(super) const INTERNET_SCHEME_HTTPS: i32 = 4;
pub(super) const INTERNET_SCHEME_FILE: i32 = 5;
const INTERNET_SCHEME_NEWS: i32 = 6;
pub(super) const INTERNET_SCHEME_MAILTO: i32 = 7;
const INTERNET_SCHEME_SOCKS: i32 = 8;
pub(super) const INTERNET_SCHEME_JAVASCRIPT: i32 = 9;
pub(super) const INTERNET_SCHEME_VBSCRIPT: i32 = 10;
pub(super) const INTERNET_SCHEME_RES: i32 = 11;

pub(super) const INTERNET_DEFAULT_FTP_PORT: u16 = 21;
pub(super) const INTERNET_DEFAULT_HTTP_PORT: u16 = 80;
pub(super) const INTERNET_DEFAULT_HTTPS_PORT: u16 = 443;

/// `sizeof(URL_COMPONENTSW)` on 32-bit x86 (15 DWORD slots = 60 bytes).
pub(super) const SIZEOF_URL_COMPONENTSW: usize = 60;
const MAX_URL_CHARS: usize = 65_536;

pub(super) fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    match bytes.get(off..off.saturating_add(4)) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

pub(super) fn read_user_u32(ctx: &Context, addr: u32) -> Option<u32> {
    let bytes = crate::guest::user_bytes(&ctx.memory, addr, 4)?;
    match bytes {
        &[a, b, c, d] => Some(u32::from_le_bytes([a, b, c, d])),
        _ => None,
    }
}

pub(super) fn write_user_u32(ctx: &mut Context, addr: u32, val: u32) -> bool {
    crate::guest::write_user(&mut ctx.memory, addr, &val.to_le_bytes())
}

pub(super) fn write_user_u16(ctx: &mut Context, addr: u32, val: u16) -> bool {
    crate::guest::write_user(&mut ctx.memory, addr, &val.to_le_bytes())
}

pub(super) fn read_wstr_bounded(
    ctx: &Context,
    ptr: u32,
    max_chars: Option<usize>,
) -> Option<Vec<u16>> {
    if ptr == 0 {
        return None;
    }
    let limit = max_chars.unwrap_or(MAX_URL_CHARS).min(MAX_URL_CHARS);
    let mut out = Vec::new();
    for i in 0..limit {
        let off = u32::try_from(i.saturating_mul(2)).ok()?;
        let addr = ptr.checked_add(off)?;
        let bytes = crate::guest::user_bytes(&ctx.memory, addr, 2)?;
        let ch = match bytes {
            &[lo, hi] => u16::from_le_bytes([lo, hi]),
            _ => return None,
        };
        if ch == 0 {
            break;
        }
        out.push(ch);
    }
    Some(out)
}

pub(super) fn write_wstr(ctx: &mut Context, ptr: u32, units: &[u16]) -> bool {
    let mut bytes = Vec::with_capacity(units.len().saturating_add(1).saturating_mul(2));
    for &u in units {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    crate::guest::write_user(&mut ctx.memory, ptr, &bytes)
}

fn hex_val(u: u16) -> Option<u8> {
    match u {
        0x30..=0x39 => Some(u.saturating_sub(0x30) as u8),
        0x41..=0x46 => Some(u.saturating_sub(0x41).saturating_add(10) as u8),
        0x61..=0x66 => Some(u.saturating_sub(0x61).saturating_add(10) as u8),
        _ => None,
    }
}

fn hex_digit(nibble: u8) -> u16 {
    const HEX: [u16; 16] = [
        b'0' as u16,
        b'1' as u16,
        b'2' as u16,
        b'3' as u16,
        b'4' as u16,
        b'5' as u16,
        b'6' as u16,
        b'7' as u16,
        b'8' as u16,
        b'9' as u16,
        b'A' as u16,
        b'B' as u16,
        b'C' as u16,
        b'D' as u16,
        b'E' as u16,
        b'F' as u16,
    ];
    HEX.get(usize::from(nibble & 0x0f))
        .copied()
        .unwrap_or(b'0' as u16)
}

pub(super) fn to_ascii_lower(u: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&u) {
        u.saturating_add(32)
    } else {
        u
    }
}

pub(super) fn eq_ascii_ci(units: &[u16], target: &[u8]) -> bool {
    if units.len() != target.len() {
        return false;
    }
    units
        .iter()
        .zip(target.iter())
        .all(|(&u, &t)| u <= 0x7f && (u as u8).to_ascii_lowercase() == t)
}

fn is_ascii_alpha(u: u16) -> bool {
    u <= 0x7f && (u as u8).is_ascii_alphabetic()
}

pub(super) fn is_slash(u: u16) -> bool {
    u == b'/' as u16 || u == b'\\' as u16
}

pub(super) fn is_drive_spec(units: &[u16]) -> bool {
    match (units.first().copied(), units.get(1).copied()) {
        (Some(a), Some(b)) => is_ascii_alpha(a) && (b == b':' as u16 || b == b'|' as u16),
        _ => false,
    }
}

pub(super) fn percent_decode(units: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        let Some(&ch) = units.get(i) else {
            break;
        };
        if ch == b'%' as u16
            && let (Some(&h1), Some(&h2)) = (
                units.get(i.saturating_add(1)),
                units.get(i.saturating_add(2)),
            )
            && let (Some(v1), Some(v2)) = (hex_val(h1), hex_val(h2))
        {
            out.push(u16::from((v1 << 4) | v2));
            i = i.saturating_add(3);
            continue;
        }
        out.push(ch);
        i = i.saturating_add(1);
    }
    out
}

fn is_unsafe_url_char(ch: u16, spaces_only: bool, encode_percent: bool) -> bool {
    if spaces_only {
        return ch == b' ' as u16;
    }
    if ch == b'%' as u16 {
        return encode_percent;
    }
    ch <= 0x20
        || (0x7f..=0xff).contains(&ch)
        || (ch <= 0x7f
            && matches!(
                ch as u8,
                b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'[' | b']' | b'`'
            ))
}

pub(super) fn percent_encode(
    units: &[u16],
    spaces_only: bool,
    encode_percent: bool,
    stop_on_extra: bool,
    stop_on_hash_only_for_file: bool,
    bash_as_slash: bool,
) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    let mut stopped = false;
    for &raw_ch in units {
        if stop_on_extra
            && (raw_ch == b'?' as u16 || (raw_ch == b'#' as u16 && !stop_on_hash_only_for_file))
        {
            stopped = true;
        }
        let ch = if raw_ch == b'\\' as u16 && bash_as_slash && !stopped {
            b'/' as u16
        } else {
            raw_ch
        };
        if !stopped && is_unsafe_url_char(ch, spaces_only, encode_percent) && ch <= 0xff {
            let b = ch as u8;
            out.push(b'%' as u16);
            out.push(hex_digit(b >> 4));
            out.push(hex_digit(b & 0x0f));
        } else {
            out.push(ch);
        }
    }
    out
}

pub(super) fn scheme_from_units(scheme: &[u16]) -> i32 {
    if eq_ascii_ci(scheme, b"ftp") {
        INTERNET_SCHEME_FTP
    } else if eq_ascii_ci(scheme, b"gopher") {
        INTERNET_SCHEME_GOPHER
    } else if eq_ascii_ci(scheme, b"http") {
        INTERNET_SCHEME_HTTP
    } else if eq_ascii_ci(scheme, b"https") {
        INTERNET_SCHEME_HTTPS
    } else if eq_ascii_ci(scheme, b"file") {
        INTERNET_SCHEME_FILE
    } else if eq_ascii_ci(scheme, b"news") {
        INTERNET_SCHEME_NEWS
    } else if eq_ascii_ci(scheme, b"mailto") {
        INTERNET_SCHEME_MAILTO
    } else if eq_ascii_ci(scheme, b"socks") {
        INTERNET_SCHEME_SOCKS
    } else if eq_ascii_ci(scheme, b"javascript") {
        INTERNET_SCHEME_JAVASCRIPT
    } else if eq_ascii_ci(scheme, b"vbscript") {
        INTERNET_SCHEME_VBSCRIPT
    } else if eq_ascii_ci(scheme, b"res") {
        INTERNET_SCHEME_RES
    } else {
        INTERNET_SCHEME_UNKNOWN
    }
}

pub(super) fn is_scheme_char(u: u16) -> bool {
    if u > 0x7f {
        return false;
    }
    let b = u as u8;
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')
}

/// InternetCanonicalizeUrlW: canonicalizes a URL via Wine `UrlCanonicalizeW`
/// (`URL_WININET_COMPATIBILITY`) and `UrlEscapeW` semantics.
// provenance: wine-port dlls/kernelbase/path.c UrlCanonicalizeW (LGPL-2.1-or-later)
// Wine: dlls/wininet/internet.c:2362-2425 InternetCanonicalizeUrlW + dlls/kernelbase/path.c
// UrlCanonicalizeW (maps ICU_* flags, trims C0 controls, converts \ -> / and file: URLs,
// preserves trailing slash after ./.., stops escaping at #/? for HTTP/HTTPS)
#[win32_derive::dllexport]
pub fn InternetCanonicalizeUrlW(
    ctx: &mut Context,
    lpszUrl: u32,
    lpszBuffer: u32,
    lpdwBufferLength: u32,
    dwFlags: u32,
) -> bool {
    if lpszUrl == 0 || lpszBuffer == 0 || lpdwBufferLength == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(have) = read_user_u32(ctx, lpdwBufferLength) else {
        crate::guest::bad_pointer("InternetCanonicalizeUrlW", lpdwBufferLength);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if have == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(raw) = read_wstr_bounded(ctx, lpszUrl, None) else {
        crate::guest::bad_pointer("InternetCanonicalizeUrlW", lpszUrl);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };

    // Trim leading/trailing C0 control characters and space, and strip embedded \t, \n, \r.
    let start = raw.iter().position(|&c| c > 0x20).unwrap_or(raw.len());
    let end = raw
        .iter()
        .rposition(|&c| c > 0x20)
        .map_or(start, |p| p.saturating_add(1));
    let cleaned: Vec<u16> = raw
        .get(start..end)
        .unwrap_or(&[])
        .iter()
        .copied()
        .filter(|&c| c != b'\r' as u16 && c != b'\n' as u16 && c != b'\t' as u16)
        .collect();

    let (rewritten, scheme) = if cleaned.is_empty() {
        (Vec::new(), INTERNET_SCHEME_UNKNOWN)
    } else {
        super::url_wine::canonicalize_url_structure(&cleaned, dwFlags & ICU_NO_META != 0)
    };

    let decoded = if dwFlags & ICU_DECODE != 0 {
        percent_decode(&rewritten)
    } else {
        rewritten
    };

    let escape_unsafe = dwFlags & ICU_NO_ENCODE == 0;
    let spaces_only = dwFlags & ICU_ENCODE_SPACES_ONLY != 0;
    let encode_percent = dwFlags & ICU_ENCODE_PERCENT != 0;
    let do_escape = escape_unsafe || spaces_only || encode_percent;

    let result = if do_escape {
        let stop_on_extra = !spaces_only;
        let stop_on_hash_only_for_file = scheme == INTERNET_SCHEME_FILE;
        let bash_as_slash = matches!(
            scheme,
            INTERNET_SCHEME_HTTP | INTERNET_SCHEME_HTTPS | INTERNET_SCHEME_FILE
        );
        percent_encode(
            &decoded,
            spaces_only,
            encode_percent,
            stop_on_extra,
            stop_on_hash_only_for_file,
            bash_as_slash,
        )
    } else {
        decoded
    };

    let Ok(need) = u32::try_from(result.len().saturating_add(1)) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if have < need {
        if !write_user_u32(ctx, lpdwBufferLength, need) {
            crate::guest::bad_pointer("InternetCanonicalizeUrlW", lpdwBufferLength);
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    if !write_wstr(ctx, lpszBuffer, &result) {
        crate::guest::bad_pointer("InternetCanonicalizeUrlW", lpszBuffer);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Ok(out_len) = u32::try_from(result.len()) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if !write_user_u32(ctx, lpdwBufferLength, out_len) {
        crate::guest::bad_pointer("InternetCanonicalizeUrlW", lpdwBufferLength);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    true
}
