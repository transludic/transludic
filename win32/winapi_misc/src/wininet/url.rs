//! WinINet URL parsing and canonicalization (`InternetCrackUrlW`, `InternetCanonicalizeUrlW`).
// provenance-default: wine-informed (behaviour from Wine's wininet internet.c)

use runtime::Context;

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INTERNET_UNRECOGNIZED_SCHEME: u32 = 12006;

const ICU_ESCAPE: u32 = 0x8000_0000;
const ICU_NO_ENCODE: u32 = 0x2000_0000;
const ICU_DECODE: u32 = 0x1000_0000;
const ICU_NO_META: u32 = 0x0800_0000;
const ICU_ENCODE_SPACES_ONLY: u32 = 0x0400_0000;
const ICU_ENCODE_PERCENT: u32 = 0x0000_1000;

const INTERNET_SCHEME_UNKNOWN: i32 = -1;
const INTERNET_SCHEME_FTP: i32 = 1;
const INTERNET_SCHEME_GOPHER: i32 = 2;
const INTERNET_SCHEME_HTTP: i32 = 3;
const INTERNET_SCHEME_HTTPS: i32 = 4;
const INTERNET_SCHEME_FILE: i32 = 5;
const INTERNET_SCHEME_NEWS: i32 = 6;
const INTERNET_SCHEME_MAILTO: i32 = 7;
const INTERNET_SCHEME_SOCKS: i32 = 8;
const INTERNET_SCHEME_JAVASCRIPT: i32 = 9;
const INTERNET_SCHEME_VBSCRIPT: i32 = 10;
const INTERNET_SCHEME_RES: i32 = 11;

const INTERNET_DEFAULT_FTP_PORT: u16 = 21;
const INTERNET_DEFAULT_GOPHER_PORT: u16 = 70;
const INTERNET_DEFAULT_HTTP_PORT: u16 = 80;
const INTERNET_DEFAULT_HTTPS_PORT: u16 = 443;
const INTERNET_DEFAULT_SOCKS_PORT: u16 = 1080;

/// `sizeof(URL_COMPONENTSW)` on 32-bit x86 (15 DWORD slots = 60 bytes).
const SIZEOF_URL_COMPONENTSW: u32 = 60;
const MAX_URL_CHARS: usize = 65_536;

fn read_u32_le(bytes: &[u8], off: usize) -> u32 {
    match bytes.get(off..off.saturating_add(4)) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

fn read_user_u32(ctx: &Context, addr: u32) -> Option<u32> {
    let bytes = crate::guest::user_bytes(&ctx.memory, addr, 4)?;
    match bytes {
        &[a, b, c, d] => Some(u32::from_le_bytes([a, b, c, d])),
        _ => None,
    }
}

fn write_user_u32(ctx: &mut Context, addr: u32, val: u32) -> bool {
    crate::guest::write_user(&mut ctx.memory, addr, &val.to_le_bytes())
}

fn write_user_u16(ctx: &mut Context, addr: u32, val: u16) -> bool {
    crate::guest::write_user(&mut ctx.memory, addr, &val.to_le_bytes())
}

fn read_wstr_bounded(ctx: &Context, ptr: u32, max_chars: Option<usize>) -> Option<Vec<u16>> {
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

fn write_wstr(ctx: &mut Context, ptr: u32, units: &[u16]) -> bool {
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

fn percent_decode(units: &[u16]) -> Vec<u16> {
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
        || ch >= 0x7f
        || matches!(
            ch as u8,
            b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'`'
        )
}

fn percent_encode(units: &[u16], spaces_only: bool, encode_percent: bool) -> Vec<u16> {
    let mut out = Vec::with_capacity(units.len());
    for &ch in units {
        if is_unsafe_url_char(ch, spaces_only, encode_percent) && ch <= 0xff {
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

fn collapse_dot_segments(path: &[u16]) -> Vec<u16> {
    let leading_slash = path.first().copied() == Some(b'/' as u16);
    let trailing_slash = path.len() > 1 && path.last().copied() == Some(b'/' as u16);
    let mut segs: Vec<&[u16]> = Vec::new();
    let mut start = if leading_slash { 1 } else { 0 };
    let mut i = start;
    while i <= path.len() {
        let at_sep = i == path.len() || path.get(i).copied() == Some(b'/' as u16);
        if at_sep {
            let seg = path.get(start..i).unwrap_or(&[]);
            if seg == [b'.' as u16] {
                // skip "."
            } else if seg == [b'.' as u16, b'.' as u16] {
                if segs
                    .last()
                    .is_some_and(|s| *s != [b'.' as u16, b'.' as u16])
                {
                    segs.pop();
                } else if !leading_slash {
                    segs.push(seg);
                }
            } else if !seg.is_empty() || (!leading_slash && i < path.len()) {
                segs.push(seg);
            }
            start = i.saturating_add(1);
        }
        i = i.saturating_add(1);
    }
    let mut out = Vec::with_capacity(path.len());
    if leading_slash {
        out.push(b'/' as u16);
    }
    for (idx, seg) in segs.iter().enumerate() {
        if idx > 0 {
            out.push(b'/' as u16);
        }
        out.extend_from_slice(seg);
    }
    if trailing_slash && !segs.is_empty() && out.last().copied() != Some(b'/' as u16) {
        out.push(b'/' as u16);
    }
    out
}

fn scheme_from_units(scheme: &[u16]) -> i32 {
    let eq_ci = |target: &[u8]| -> bool {
        if scheme.len() != target.len() {
            return false;
        }
        scheme
            .iter()
            .zip(target.iter())
            .all(|(&u, &t)| u <= 0x7f && (u as u8).to_ascii_lowercase() == t)
    };
    if eq_ci(b"ftp") {
        INTERNET_SCHEME_FTP
    } else if eq_ci(b"gopher") {
        INTERNET_SCHEME_GOPHER
    } else if eq_ci(b"http") {
        INTERNET_SCHEME_HTTP
    } else if eq_ci(b"https") {
        INTERNET_SCHEME_HTTPS
    } else if eq_ci(b"file") {
        INTERNET_SCHEME_FILE
    } else if eq_ci(b"news") {
        INTERNET_SCHEME_NEWS
    } else if eq_ci(b"mailto") {
        INTERNET_SCHEME_MAILTO
    } else if eq_ci(b"socks") {
        INTERNET_SCHEME_SOCKS
    } else if eq_ci(b"javascript") {
        INTERNET_SCHEME_JAVASCRIPT
    } else if eq_ci(b"vbscript") {
        INTERNET_SCHEME_VBSCRIPT
    } else if eq_ci(b"res") {
        INTERNET_SCHEME_RES
    } else {
        INTERNET_SCHEME_UNKNOWN
    }
}

fn is_scheme_char(u: u16) -> bool {
    if u > 0x7f {
        return false;
    }
    let b = u as u8;
    b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')
}

fn parse_port(units: &[u16]) -> u16 {
    let mut acc: u32 = 0;
    for &u in units {
        if (b'0' as u16..=b'9' as u16).contains(&u) {
            acc = acc
                .saturating_mul(10)
                .saturating_add(u32::from(u.saturating_sub(b'0' as u16)));
        } else {
            break;
        }
    }
    acc as u16
}

fn default_port(scheme: i32) -> u16 {
    match scheme {
        INTERNET_SCHEME_HTTP => INTERNET_DEFAULT_HTTP_PORT,
        INTERNET_SCHEME_HTTPS => INTERNET_DEFAULT_HTTPS_PORT,
        INTERNET_SCHEME_FTP => INTERNET_DEFAULT_FTP_PORT,
        INTERNET_SCHEME_GOPHER => INTERNET_DEFAULT_GOPHER_PORT,
        INTERNET_SCHEME_SOCKS => INTERNET_DEFAULT_SOCKS_PORT,
        _ => 0,
    }
}

fn write_component(
    ctx: &mut Context,
    uc_ptr: u32,
    ptr_off: u32,
    len_off: u32,
    lpsz_url: u32,
    source_is_guest: bool,
    slice: &[u16],
    guest_char_offset: usize,
) -> Result<(), u32> {
    let ptr_addr = uc_ptr.checked_add(ptr_off).ok_or(ERROR_INVALID_PARAMETER)?;
    let len_addr = uc_ptr.checked_add(len_off).ok_or(ERROR_INVALID_PARAMETER)?;
    let Some(buf_ptr) = read_user_u32(ctx, ptr_addr) else {
        crate::guest::bad_pointer("InternetCrackUrlW", ptr_addr);
        return Err(ERROR_INVALID_PARAMETER);
    };
    let Some(buf_len) = read_user_u32(ctx, len_addr) else {
        crate::guest::bad_pointer("InternetCrackUrlW", len_addr);
        return Err(ERROR_INVALID_PARAMETER);
    };
    if buf_ptr == 0 && buf_len == 0 {
        return Ok(());
    }
    if buf_ptr == 0 {
        // Caller wants pointer into the input string + length.
        if slice.is_empty() {
            if !write_user_u32(ctx, ptr_addr, 0) || !write_user_u32(ctx, len_addr, 0) {
                crate::guest::bad_pointer("InternetCrackUrlW", ptr_addr);
                return Err(ERROR_INVALID_PARAMETER);
            }
            return Ok(());
        }
        if !source_is_guest {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let byte_off = u32::try_from(guest_char_offset.saturating_mul(2))
            .map_err(|_| ERROR_INVALID_PARAMETER)?;
        let out_ptr = lpsz_url
            .checked_add(byte_off)
            .ok_or(ERROR_INVALID_PARAMETER)?;
        let out_len = u32::try_from(slice.len()).map_err(|_| ERROR_INVALID_PARAMETER)?;
        if !write_user_u32(ctx, ptr_addr, out_ptr) || !write_user_u32(ctx, len_addr, out_len) {
            crate::guest::bad_pointer("InternetCrackUrlW", ptr_addr);
            return Err(ERROR_INVALID_PARAMETER);
        }
        return Ok(());
    }
    // Caller supplied an output buffer: must hold slice.len() + 1 (for NUL).
    let need = u32::try_from(slice.len().saturating_add(1)).map_err(|_| ERROR_INVALID_PARAMETER)?;
    if buf_len < need {
        if !write_user_u32(ctx, len_addr, need) {
            crate::guest::bad_pointer("InternetCrackUrlW", len_addr);
            return Err(ERROR_INVALID_PARAMETER);
        }
        return Err(ERROR_INSUFFICIENT_BUFFER);
    }
    if !write_wstr(ctx, buf_ptr, slice) {
        crate::guest::bad_pointer("InternetCrackUrlW", buf_ptr);
        return Err(ERROR_INVALID_PARAMETER);
    }
    let written = u32::try_from(slice.len()).map_err(|_| ERROR_INVALID_PARAMETER)?;
    if !write_user_u32(ctx, len_addr, written) {
        crate::guest::bad_pointer("InternetCrackUrlW", len_addr);
        return Err(ERROR_INVALID_PARAMETER);
    }
    Ok(())
}

/// InternetCrackUrlW: parses a UTF-16 URL into its `URL_COMPONENTSW` fields.
// provenance: wine-informed dlls/wininet/internet.c InternetCrackUrlW
// Wine: dlls/wininet/internet.c InternetCrackUrlW (RFC 1808 cracking into scheme, host, port,
// username, password, path, and extra info; supports both caller buffers and in-place pointers)
#[win32_derive::dllexport]
pub fn InternetCrackUrlW(
    ctx: &mut Context,
    lpszUrl: u32,
    dwUrlLength: u32,
    dwFlags: u32,
    lpUrlComponents: u32,
) -> bool {
    if lpszUrl == 0 || lpUrlComponents == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(hdr) = crate::guest::user_bytes(
        &ctx.memory,
        lpUrlComponents,
        SIZEOF_URL_COMPONENTSW as usize,
    ) else {
        crate::guest::bad_pointer("InternetCrackUrlW", lpUrlComponents);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if read_u32_le(hdr, 0) != SIZEOF_URL_COMPONENTSW {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let extra_requested = read_u32_le(hdr, 52) != 0 || read_u32_le(hdr, 56) != 0;
    let max_chars = if dwUrlLength == 0 {
        None
    } else {
        usize::try_from(dwUrlLength).ok()
    };
    let Some(raw) = read_wstr_bounded(ctx, lpszUrl, max_chars) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if raw.is_empty() {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }

    let (units, source_is_guest) = if dwFlags & ICU_DECODE != 0 {
        (percent_decode(&raw), false)
    } else if dwFlags & ICU_ESCAPE != 0 {
        (percent_encode(&raw, false, false), false)
    } else {
        (raw, true)
    };

    // Locate scheme ':'
    let mut colon_pos: Option<usize> = None;
    for (idx, &ch) in units.iter().enumerate() {
        if is_scheme_char(ch) {
            continue;
        }
        if ch == b':' as u16 && idx > 0 {
            colon_pos = Some(idx);
        }
        break;
    }
    let Some(colon) = colon_pos else {
        crate::kernel32::set_last_error(ERROR_INTERNET_UNRECOGNIZED_SCHEME);
        return false;
    };

    let scheme_slice = units.get(0..colon).unwrap_or(&[]);
    let n_scheme = scheme_from_units(scheme_slice);

    // Extra info starts at first '?' or '#' after scheme.
    let after_colon = colon.saturating_add(1);
    let extra_start = units
        .get(after_colon..)
        .and_then(|rest| {
            rest.iter()
                .position(|&c| c == b'?' as u16 || c == b'#' as u16)
                .map(|p| after_colon.saturating_add(p))
        })
        .unwrap_or(units.len());
    let extra_slice = units.get(extra_start..).unwrap_or(&[]);

    // Parse authority if "//" follows ':'
    let mut pos = after_colon;
    let mut user_range = (0usize, 0usize);
    let mut pass_range = (0usize, 0usize);
    let mut host_range = (0usize, 0usize);
    let mut port = default_port(n_scheme);

    if units.get(pos) == Some(&(b'/' as u16))
        && units.get(pos.saturating_add(1)) == Some(&(b'/' as u16))
    {
        pos = pos.saturating_add(2);
        let auth_end = units
            .get(pos..extra_start)
            .and_then(|s| s.iter().position(|&c| c == b'/' as u16))
            .map(|p| pos.saturating_add(p))
            .unwrap_or(extra_start);

        let auth = units.get(pos..auth_end).unwrap_or(&[]);
        let host_start = if let Some(at_rel) = auth.iter().position(|&c| c == b'@' as u16) {
            let at = pos.saturating_add(at_rel);
            let user_info = units.get(pos..at).unwrap_or(&[]);
            if let Some(c_rel) = user_info.iter().position(|&c| c == b':' as u16) {
                let c_abs = pos.saturating_add(c_rel);
                user_range = (pos, c_abs);
                pass_range = (c_abs.saturating_add(1), at);
            } else {
                user_range = (pos, at);
            }
            at.saturating_add(1)
        } else {
            pos
        };

        if n_scheme == INTERNET_SCHEME_RES {
            host_range = (host_start, auth_end);
        } else {
            let host_port = units.get(host_start..auth_end).unwrap_or(&[]);
            let port_colon = host_port
                .iter()
                .rposition(|&c| c == b':' as u16)
                .map(|r| host_start.saturating_add(r));
            let host_end = port_colon.unwrap_or(auth_end);
            if n_scheme == INTERNET_SCHEME_FILE && host_end.saturating_sub(host_start) <= 1 {
                // Single-letter drive prefix in file://c:/... is path, not host.
                pos = host_start;
            } else {
                host_range = (host_start, host_end);
                if let Some(pc) = port_colon {
                    let port_units = units.get(pc.saturating_add(1)..auth_end).unwrap_or(&[]);
                    port = parse_port(port_units);
                }
                pos = auth_end;
            }
        }
    }

    // Wine dlls/wininet/internet.c:2284-2296: only split ?query/#fragment off lpszUrlPath when
    // the caller requested ExtraInfo (lpszExtraInfo != 0 || dwExtraInfoLength != 0).
    let path_range = if extra_requested {
        (pos, extra_start)
    } else {
        (pos, units.len())
    };

    // Write nScheme (offset 12) and nPort (offset 24, u16)
    let Some(scheme_addr) = lpUrlComponents.checked_add(12) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if !write_user_u32(ctx, scheme_addr, n_scheme as u32) {
        crate::guest::bad_pointer("InternetCrackUrlW", scheme_addr);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(port_addr) = lpUrlComponents.checked_add(24) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if !write_user_u16(ctx, port_addr, port) {
        crate::guest::bad_pointer("InternetCrackUrlW", port_addr);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }

    let components: [(u32, u32, usize, usize); 6] = [
        (4, 8, 0, colon),                     // lpszScheme / dwSchemeLength
        (16, 20, host_range.0, host_range.1), // lpszHostName / dwHostNameLength
        (28, 32, user_range.0, user_range.1), // lpszUserName / dwUserNameLength
        (36, 40, pass_range.0, pass_range.1), // lpszPassword / dwPasswordLength
        (44, 48, path_range.0, path_range.1), // lpszUrlPath / dwUrlPathLength
        (
            52,
            56,
            extra_start,
            extra_start.saturating_add(extra_slice.len()),
        ), // lpszExtraInfo
    ];

    for (p_off, l_off, start, end) in components {
        let slice = units.get(start..end).unwrap_or(&[]);
        if let Err(err) = write_component(
            ctx,
            lpUrlComponents,
            p_off,
            l_off,
            lpszUrl,
            source_is_guest,
            slice,
            start,
        ) {
            crate::kernel32::set_last_error(err);
            return false;
        }
    }

    true
}

/// InternetCanonicalizeUrlW: normalizes dot segments and applies percent-encoding/decoding.
// provenance: wine-informed dlls/wininet/internet.c InternetCanonicalizeUrlW
// Wine: dlls/wininet/internet.c InternetCanonicalizeUrlW (converts ICU_* flags, writes required
// size + ERROR_INSUFFICIENT_BUFFER when too small, writes length excluding NUL on success)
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

    // Strip embedded CR/LF/TAB and trim leading/trailing ASCII whitespace.
    let mut cleaned: Vec<u16> = raw
        .into_iter()
        .filter(|&c| c != b'\r' as u16 && c != b'\n' as u16 && c != b'\t' as u16)
        .collect();
    while cleaned.first().copied() == Some(b' ' as u16) {
        cleaned.remove(0);
    }
    while cleaned.last().copied() == Some(b' ' as u16) {
        cleaned.pop();
    }

    // Collapse '.' / '..' in path unless ICU_NO_META is set.
    let meta_done = if dwFlags & ICU_NO_META == 0 {
        // Find scheme://authority boundary so we only collapse the path component.
        let mut path_start = 0usize;
        if let Some(colon) = cleaned.iter().position(|&c| c == b':' as u16) {
            let after = colon.saturating_add(1);
            if cleaned.get(after) == Some(&(b'/' as u16))
                && cleaned.get(after.saturating_add(1)) == Some(&(b'/' as u16))
            {
                let auth_from = after.saturating_add(2);
                path_start = cleaned
                    .get(auth_from..)
                    .and_then(|s| {
                        s.iter()
                            .position(|&c| c == b'/' as u16 || c == b'?' as u16 || c == b'#' as u16)
                    })
                    .map(|p| auth_from.saturating_add(p))
                    .unwrap_or(cleaned.len());
            } else {
                path_start = after;
            }
        }
        let extra_start = cleaned
            .get(path_start..)
            .and_then(|s| s.iter().position(|&c| c == b'?' as u16 || c == b'#' as u16))
            .map(|p| path_start.saturating_add(p))
            .unwrap_or(cleaned.len());
        let prefix = cleaned.get(0..path_start).unwrap_or(&[]);
        let path = cleaned.get(path_start..extra_start).unwrap_or(&[]);
        let suffix = cleaned.get(extra_start..).unwrap_or(&[]);
        let mut rebuilt = Vec::with_capacity(cleaned.len());
        rebuilt.extend_from_slice(prefix);
        if !path.is_empty() {
            rebuilt.extend_from_slice(&collapse_dot_segments(path));
        }
        rebuilt.extend_from_slice(suffix);
        rebuilt
    } else {
        cleaned
    };

    let decoded = if dwFlags & ICU_DECODE != 0 {
        percent_decode(&meta_done)
    } else {
        meta_done
    };

    let result = if dwFlags & ICU_NO_ENCODE != 0 {
        decoded
    } else {
        percent_encode(
            &decoded,
            dwFlags & ICU_ENCODE_SPACES_ONLY != 0,
            dwFlags & ICU_ENCODE_PERCENT != 0,
        )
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
