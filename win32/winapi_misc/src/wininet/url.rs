//! WinINet URL parsing and canonicalization (`InternetCrackUrlW`, `InternetCanonicalizeUrlW`).
// provenance-default: wine-informed (behaviour from Wine's wininet internet.c and kernelbase path.c)

use runtime::Context;

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INTERNET_UNRECOGNIZED_SCHEME: u32 = 12006;

const ICU_NO_ENCODE: u32 = 0x2000_0000;
const ICU_DECODE: u32 = 0x1000_0000;
const ICU_NO_META: u32 = 0x0800_0000;
const ICU_ENCODE_SPACES_ONLY: u32 = 0x0400_0000;
const ICU_ENCODE_PERCENT: u32 = 0x0000_1000;
const ICU_ESCAPE: u32 = 0x8000_0000;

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
const INTERNET_DEFAULT_HTTP_PORT: u16 = 80;
const INTERNET_DEFAULT_HTTPS_PORT: u16 = 443;

/// `sizeof(URL_COMPONENTSW)` on 32-bit x86 (15 DWORD slots = 60 bytes).
const SIZEOF_URL_COMPONENTSW: usize = 60;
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

fn to_ascii_lower(u: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&u) {
        u.saturating_add(32)
    } else {
        u
    }
}

fn eq_ascii_ci(units: &[u16], target: &[u8]) -> bool {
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

fn is_slash(u: u16) -> bool {
    u == b'/' as u16 || u == b'\\' as u16
}

fn is_drive_spec(units: &[u16]) -> bool {
    match (units.first().copied(), units.get(1).copied()) {
        (Some(a), Some(b)) => is_ascii_alpha(a) && (b == b':' as u16 || b == b'|' as u16),
        _ => false,
    }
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
        || (0x7f..=0xff).contains(&ch)
        || (ch <= 0x7f
            && matches!(
                ch as u8,
                b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'[' | b']' | b'`'
            ))
}

fn percent_encode(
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

fn scheme_from_units(scheme: &[u16]) -> i32 {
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

/// Wine `dlls/wininet/internet.c:2241-2254`: only HTTP, HTTPS, and FTP get default ports;
/// gopher, socks, and other schemes keep `INTERNET_INVALID_PORT_NUMBER` (0).
fn default_port(scheme: i32) -> u16 {
    match scheme {
        INTERNET_SCHEME_HTTP => INTERNET_DEFAULT_HTTP_PORT,
        INTERNET_SCHEME_HTTPS => INTERNET_DEFAULT_HTTPS_PORT,
        INTERNET_SCHEME_FTP => INTERNET_DEFAULT_FTP_PORT,
        _ => 0,
    }
}

/// Convert a `file:` URL to a DOS path per Wine `dlls/kernelbase/path.c` `PathCreateFromUrlW`.
fn path_create_from_file_url(units: &[u16]) -> Vec<u16> {
    let Some(rest) = units.get(5..) else {
        return Vec::new();
    };
    let mut nslashes = 0usize;
    while rest.get(nslashes).is_some_and(|&c| is_slash(c)) {
        nslashes = nslashes.saturating_add(1);
    }
    let after_slashes = rest.get(nslashes..).unwrap_or(&[]);
    let mut unescape = true;
    let mut out: Vec<u16> = Vec::with_capacity(rest.len().saturating_add(2));

    match nslashes {
        0 => out.extend_from_slice(after_slashes),
        1 | 3 => {
            if is_drive_spec(after_slashes) {
                out.extend_from_slice(after_slashes);
            } else if let Some(s) = rest.get(nslashes.saturating_sub(1)..) {
                out.extend_from_slice(s);
            }
        }
        2 => {
            if after_slashes.len() >= 10
                && eq_ascii_ci(after_slashes.get(0..9).unwrap_or(&[]), b"localhost")
                && after_slashes.get(9).is_some_and(|&c| is_slash(c))
            {
                out.extend_from_slice(after_slashes.get(10..).unwrap_or(&[]));
            } else if is_drive_spec(after_slashes) {
                unescape = false;
                out.extend_from_slice(after_slashes);
            } else {
                let host_len = after_slashes
                    .iter()
                    .position(|&c| is_slash(c))
                    .unwrap_or(after_slashes.len());
                let prefix_end = nslashes.saturating_add(host_len);
                out.extend_from_slice(rest.get(0..prefix_end).unwrap_or(&[]));
                let tail = after_slashes.get(host_len..).unwrap_or(&[]);
                if tail.len() >= 3 && is_drive_spec(tail.get(1..).unwrap_or(&[])) {
                    out.extend_from_slice(tail.get(1..).unwrap_or(&[]));
                } else {
                    out.extend_from_slice(tail);
                }
            }
        }
        4 => {
            unescape = false;
            if is_drive_spec(after_slashes) {
                out.extend_from_slice(after_slashes);
            } else if let Some(s) = rest.get(nslashes.saturating_sub(2)..) {
                out.extend_from_slice(s);
            }
        }
        _ => {
            if let Some(s) = rest.get(nslashes.saturating_sub(2)..) {
                out.extend_from_slice(s);
            }
        }
    }

    for ch in &mut out {
        if *ch == b'/' as u16 {
            *ch = b'\\' as u16;
        }
    }
    if is_drive_spec(&out)
        && let Some(slot) = out.get_mut(1)
    {
        *slot = b':' as u16;
    }
    if unescape {
        out = percent_decode(&out);
    }
    out
}

/// Wine `dlls/wininet/internet.c:2299-2332`: when `InternetCrackUrlW` copies a `file:` URL's path
/// into a caller buffer, convert to a DOS path and append `\` if it ends in `\.` or `\..`.
fn crack_file_url_dos_path(full_url: &[u16], path_slice: &[u16]) -> Vec<u16> {
    let mut out = if path_slice.first().copied() == Some(b'/' as u16) {
        path_create_from_file_url(full_url)
    } else {
        path_slice
            .iter()
            .map(|&c| if c == b'/' as u16 { b'\\' as u16 } else { c })
            .collect()
    };
    let len = out.len();
    let ends_dot = len >= 2
        && out.get(len.saturating_sub(1)) == Some(&(b'.' as u16))
        && (out.get(len.saturating_sub(2)) == Some(&(b'\\' as u16))
            || (len >= 3
                && out.get(len.saturating_sub(2)) == Some(&(b'.' as u16))
                && out.get(len.saturating_sub(3)) == Some(&(b'\\' as u16))));
    if ends_dot {
        out.push(b'\\' as u16);
    }
    out
}

fn write_component(
    ctx: &mut Context,
    uc_ptr: u32,
    ptr_off: u32,
    len_off: u32,
    lpsz_url: u32,
    source_is_guest: bool,
    slice: &[u16],
    guest_char_offset: Option<usize>,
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
        // Wine set_url_component: writes pointer + length 0 when component is present-but-empty,
        // or NULL + length 0 when component is absent (guest_char_offset == None).
        let Some(char_off) = guest_char_offset else {
            if !write_user_u32(ctx, ptr_addr, 0) || !write_user_u32(ctx, len_addr, 0) {
                crate::guest::bad_pointer("InternetCrackUrlW", ptr_addr);
                return Err(ERROR_INVALID_PARAMETER);
            }
            return Ok(());
        };
        if !source_is_guest {
            return Err(ERROR_INVALID_PARAMETER);
        }
        let byte_off =
            u32::try_from(char_off.saturating_mul(2)).map_err(|_| ERROR_INVALID_PARAMETER)?;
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
// Wine: dlls/wininet/internet.c:2006-2345 InternetCrackUrlW (does not check dwStructSize on the
// W variant per tests/url.c:630; default ports HTTP=80/HTTPS=443/FTP=21/others=0; converts
// file: paths to DOS paths when caller supplies lpszUrlPath buffer; returns pointer+len 0 for
// present-but-empty host/path)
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
    let Some(hdr) = crate::guest::user_bytes(&ctx.memory, lpUrlComponents, SIZEOF_URL_COMPONENTSW)
    else {
        crate::guest::bad_pointer("InternetCrackUrlW", lpUrlComponents);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let path_buf_supplied = read_u32_le(hdr, 44) != 0 && read_u32_le(hdr, 48) != 0;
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
        (
            percent_encode(&raw, false, false, true, false, false),
            false,
        )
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
    let extra_pos = units.get(after_colon..).and_then(|rest| {
        rest.iter()
            .position(|&c| c == b'?' as u16 || c == b'#' as u16)
            .map(|p| after_colon.saturating_add(p))
    });
    let extra_start = extra_pos.unwrap_or(units.len());
    let extra_slice = units.get(extra_start..).unwrap_or(&[]);

    // Parse authority if "//" follows ':'
    let mut pos = after_colon;
    let mut user_range: Option<(usize, usize)> = None;
    let mut pass_range: Option<(usize, usize)> = None;
    let mut host_range: Option<(usize, usize)> = None;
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
                user_range = Some((pos, c_abs));
                pass_range = Some((c_abs.saturating_add(1), at));
            } else {
                user_range = Some((pos, at));
            }
            at.saturating_add(1)
        } else {
            pos
        };

        if n_scheme == INTERNET_SCHEME_RES {
            host_range = Some((host_start, auth_end));
            pos = auth_end;
        } else {
            let host_port = units.get(host_start..auth_end).unwrap_or(&[]);
            let port_colon = host_port
                .iter()
                .rposition(|&c| c == b':' as u16)
                .map(|r| host_start.saturating_add(r));
            let host_end = port_colon.unwrap_or(auth_end);
            if n_scheme == INTERNET_SCHEME_FILE && host_end.saturating_sub(host_start) <= 1 {
                // Single-letter drive prefix or empty host in file:///... / file://c:/... is path.
                pos = host_start;
                host_range = None;
            } else {
                host_range = Some((host_start, host_end));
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
    let path_end = if extra_requested {
        extra_start
    } else {
        units.len()
    };
    let raw_path_slice = units.get(pos..path_end).unwrap_or(&[]);
    let dos_path_buf = if n_scheme == INTERNET_SCHEME_FILE && path_buf_supplied {
        Some(crack_file_url_dos_path(&units, raw_path_slice))
    } else {
        None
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

    let path_slice: &[u16] = dos_path_buf.as_deref().unwrap_or(raw_path_slice);
    let components: [(u32, u32, &[u16], Option<usize>); 6] = [
        (4, 8, scheme_slice, Some(0)),
        (
            16,
            20,
            host_range.and_then(|(s, e)| units.get(s..e)).unwrap_or(&[]),
            host_range.map(|(s, _)| s),
        ),
        (
            28,
            32,
            user_range.and_then(|(s, e)| units.get(s..e)).unwrap_or(&[]),
            user_range.map(|(s, _)| s),
        ),
        (
            36,
            40,
            pass_range.and_then(|(s, e)| units.get(s..e)).unwrap_or(&[]),
            pass_range.map(|(s, _)| s),
        ),
        (44, 48, path_slice, Some(pos)),
        (52, 56, extra_slice, extra_pos),
    ];

    for (p_off, l_off, slice, guest_off) in components {
        if let Err(err) = write_component(
            ctx,
            lpUrlComponents,
            p_off,
            l_off,
            lpszUrl,
            source_is_guest,
            slice,
            guest_off,
        ) {
            crate::kernel32::set_last_error(err);
            return false;
        }
    }

    true
}

fn scheme_preserves_backslashes(scheme: i32) -> bool {
    matches!(
        scheme,
        INTERNET_SCHEME_FTP | INTERNET_SCHEME_RES | INTERNET_SCHEME_UNKNOWN
    )
}

fn scheme_uses_hostname(scheme: i32) -> bool {
    !matches!(
        scheme,
        INTERNET_SCHEME_MAILTO | INTERNET_SCHEME_JAVASCRIPT | INTERNET_SCHEME_VBSCRIPT
    )
}

fn scheme_is_opaque(scheme: i32) -> bool {
    matches!(
        scheme,
        INTERNET_SCHEME_MAILTO | INTERNET_SCHEME_JAVASCRIPT | INTERNET_SCHEME_VBSCRIPT
    )
}

fn scheme_char_is_separator(scheme: i32, c: u16) -> bool {
    c == b'/' as u16 || (c == b'\\' as u16 && scheme != INTERNET_SCHEME_UNKNOWN)
}

fn scheme_char_is_hostname_sep(scheme: i32, c: u16) -> bool {
    match c {
        0 => true,
        x if x == b'/' as u16 => true,
        x if x == b'\\' as u16 => !scheme_preserves_backslashes(scheme),
        x if x == b'?' as u16 => true,
        x if x == b'#' as u16 => scheme != INTERNET_SCHEME_FILE,
        _ => false,
    }
}

fn scheme_char_is_dot_sep(scheme: i32, c: u16) -> bool {
    c == 0
        || c == b'/' as u16
        || c == b'?' as u16
        || (c == b'#' as u16 && scheme != INTERNET_SCHEME_FILE)
        || (c == b'\\' as u16 && scheme != INTERNET_SCHEME_UNKNOWN)
}

/// Wine `dlls/kernelbase/path.c` `rewrite_url` with `URL_WININET_COMPATIBILITY` enabled
/// (as invoked by `InternetCanonicalizeUrlW`).
fn rewrite_url_wininet(url: &[u16], dont_simplify: bool) -> (Vec<u16>, i32) {
    let mut dst: Vec<u16> = Vec::with_capacity(url.len().saturating_add(16));
    let mut idx = 0usize;
    let mut scheme = INTERNET_SCHEME_UNKNOWN;
    let mut has_hostname = false;
    let mut has_initial_slash = false;
    let mut is_relative = false;
    let mut hostname: &[u16] = &[];

    // Locate scheme (length >= 2 followed by ':')
    let mut scheme_end = 0usize;
    while let Some(&c) = url.get(scheme_end) {
        if is_scheme_char(c) {
            scheme_end = scheme_end.saturating_add(1);
        } else {
            break;
        }
    }

    if scheme_end >= 2 && url.get(scheme_end) == Some(&(b':' as u16)) {
        scheme = scheme_from_units(url.get(0..scheme_end).unwrap_or(&[]));
        for &c in url.get(0..scheme_end.saturating_add(1)).unwrap_or(&[]) {
            dst.push(to_ascii_lower(c));
        }
        idx = scheme_end.saturating_add(1);
    } else if url.get(0) == Some(&(b'\\' as u16)) && url.get(1) == Some(&(b'\\' as u16)) {
        for &b in b"file:" {
            dst.push(u16::from(b));
        }
        scheme = INTERNET_SCHEME_FILE;
        has_hostname = true;
    }

    let rest = url.get(idx..).unwrap_or(&[]);
    if is_drive_spec(url) {
        for &b in b"file://" {
            dst.push(u16::from(b));
        }
        scheme = INTERNET_SCHEME_FILE;
        has_hostname = true;
        hostname = &[];
    } else if scheme_uses_hostname(scheme)
        && rest
            .first()
            .is_some_and(|&c| scheme_char_is_separator(scheme, c))
        && rest
            .get(1)
            .is_some_and(|&c| scheme_char_is_separator(scheme, c))
    {
        let s0 = rest.first().copied().unwrap_or(b'/' as u16);
        let s1 = rest.get(1).copied().unwrap_or(b'/' as u16);
        dst.push(if scheme_preserves_backslashes(scheme) {
            s0
        } else {
            b'/' as u16
        });
        dst.push(if scheme_preserves_backslashes(scheme) {
            s1
        } else {
            b'/' as u16
        });
        idx = idx.saturating_add(2);
        if scheme == INTERNET_SCHEME_FILE
            && url.get(idx).is_some_and(|&c| is_slash(c))
            && url.get(idx.saturating_add(1)).is_some_and(|&c| is_slash(c))
        {
            while url.get(idx).is_some_and(|&c| is_slash(c)) {
                idx = idx.saturating_add(1);
            }
        }
        let host_start = idx;
        while let Some(&c) = url.get(idx) {
            if scheme_char_is_hostname_sep(scheme, c) {
                break;
            }
            idx = idx.saturating_add(1);
        }
        hostname = url.get(host_start..idx).unwrap_or(&[]);
        has_hostname = true;
        has_initial_slash = true;
    } else if rest
        .first()
        .is_some_and(|&c| scheme_char_is_separator(scheme, c))
    {
        has_initial_slash = true;
        if scheme == INTERNET_SCHEME_UNKNOWN {
            dst.push(rest.first().copied().unwrap_or(b'/' as u16));
            idx = idx.saturating_add(1);
            if url.get(idx) == Some(&(b'\\' as u16)) {
                idx = idx.saturating_add(1);
            }
        } else if scheme == INTERNET_SCHEME_FILE {
            idx = idx.saturating_add(1);
            dst.push(b'/' as u16);
            dst.push(b'/' as u16);
            has_hostname = true;
            hostname = &[];
        }
    } else if scheme == INTERNET_SCHEME_FILE && is_drive_spec(rest) {
        dst.push(b'/' as u16);
        dst.push(b'/' as u16);
        has_hostname = true;
        hostname = &[];
    }

    let always_relative = matches!(scheme, INTERNET_SCHEME_UNKNOWN | INTERNET_SCHEME_FILE);

    if has_hostname {
        if scheme == INTERNET_SCHEME_FILE {
            let mut is_drive = false;
            if url.get(idx).is_some_and(|&c| is_slash(c)) {
                idx = idx.saturating_add(1);
            }
            let mut drive_slice: Option<&[u16]> = None;
            if hostname.len() >= 2 && is_drive_spec(hostname) {
                drive_slice = Some(hostname);
                hostname = &[];
                is_drive = true;
            } else if is_drive_spec(url.get(idx..).unwrap_or(&[])) {
                is_drive = true;
            }

            if eq_ascii_ci(hostname, b"localhost") {
                hostname = &[];
                if url.get(idx).is_some_and(|&c| is_slash(c)) {
                    idx = idx.saturating_add(1);
                }
                if is_drive_spec(url.get(idx..).unwrap_or(&[])) {
                    is_drive = true;
                }
            }

            if !is_drive {
                if !hostname.is_empty() {
                    dst.push(b'\\' as u16);
                    dst.push(b'\\' as u16);
                    dst.extend_from_slice(hostname);
                }
                dst.push(b'\\' as u16);
            } else if let Some(drv) = drive_slice {
                dst.extend_from_slice(drv);
                dst.push(b'\\' as u16);
            } else {
                while let Some(&c) = url.get(idx) {
                    if scheme_char_is_hostname_sep(scheme, c) {
                        break;
                    }
                    dst.push(c);
                    idx = idx.saturating_add(1);
                }
                if url.get(idx).is_some_and(|&c| is_slash(c)) {
                    dst.push(b'\\' as u16);
                    idx = idx.saturating_add(1);
                }
            }
        } else {
            for &c in hostname {
                if scheme == INTERNET_SCHEME_UNKNOWN {
                    dst.push(c);
                } else {
                    dst.push(to_ascii_lower(c));
                }
            }
            if let Some(&c) = url.get(idx)
                && is_slash(c)
            {
                dst.push(if scheme_preserves_backslashes(scheme) {
                    c
                } else {
                    b'/' as u16
                });
                idx = idx.saturating_add(1);
            } else {
                dst.push(b'/' as u16);
            }
        }

        let r0 = url.get(idx).copied().unwrap_or(0);
        let r1 = url.get(idx.saturating_add(1)).copied().unwrap_or(0);
        let r2 = url.get(idx.saturating_add(2)).copied().unwrap_or(0);
        if ((r0 == b'.' as u16 && scheme_char_is_dot_sep(scheme, r1))
            || (r0 == b'.' as u16 && r1 == b'.' as u16 && scheme_char_is_dot_sep(scheme, r2)))
            && !always_relative
        {
            is_relative = true;
        }
    }

    let mut root_offset = dst.len();
    let tail = url.get(idx..).unwrap_or(&[]);

    if scheme_is_opaque(scheme) {
        dst.extend_from_slice(tail);
        return (dst, scheme);
    }

    let query_rel = tail.iter().position(|&c| c == b'?' as u16);
    let hash_rel = if scheme == INTERNET_SCHEME_FILE {
        None
    } else {
        tail.iter().position(|&c| c == b'#' as u16)
    };
    let body_end_rel = match (query_rel, hash_rel) {
        (Some(q), Some(h)) => q.min(h),
        (Some(q), None) => q,
        (None, Some(h)) => h,
        (None, None) => tail.len(),
    };

    let body = tail.get(0..body_end_rel).unwrap_or(&[]);
    let extra = tail.get(body_end_rel..).unwrap_or(&[]);

    let slash_dir = |src_sep: u16| -> u16 {
        if src_sep != 0 && scheme_preserves_backslashes(scheme) {
            src_sep
        } else if scheme == INTERNET_SCHEME_FILE {
            b'\\' as u16
        } else {
            b'/' as u16
        }
    };

    let mut effective_dont_simplify = dont_simplify;
    let mut b_idx = 0usize;
    if scheme == INTERNET_SCHEME_UNKNOWN && !has_initial_slash {
        if !effective_dont_simplify && body == [b'.' as u16] {
            b_idx = 1;
        }
        effective_dont_simplify = true;
    }

    while b_idx < body.len() {
        let seg_start = b_idx;
        while let Some(&c) = body.get(b_idx) {
            if scheme_char_is_separator(scheme, c) {
                break;
            }
            b_idx = b_idx.saturating_add(1);
        }
        let seg = body.get(seg_start..b_idx).unwrap_or(&[]);
        let next_ch = body.get(b_idx).copied().unwrap_or(0);
        let mut is_dots = false;

        if seg == [b'.' as u16] && !is_relative {
            if effective_dont_simplify {
                is_dots = true;
            } else {
                if next_ch != 0 {
                    b_idx = b_idx.saturating_add(1);
                }
                continue;
            }
        } else if seg == [b'.' as u16, b'.' as u16] && !is_relative {
            if effective_dont_simplify {
                is_dots = true;
            } else if dst.len() == root_offset && always_relative {
                dst.push(b'.' as u16);
                dst.push(b'.' as u16);
                if next_ch != 0 {
                    dst.push(slash_dir(next_ch));
                    b_idx = b_idx.saturating_add(1);
                } else {
                    dst.push(slash_dir(0));
                }
                root_offset = dst.len();
                continue;
            } else {
                if dst.len() > root_offset {
                    dst.pop();
                }
                while dst.len() > root_offset
                    && dst
                        .last()
                        .is_some_and(|&c| !scheme_char_is_separator(scheme, c))
                {
                    dst.pop();
                }
                if next_ch != 0 {
                    b_idx = b_idx.saturating_add(1);
                }
                continue;
            }
        }

        dst.extend_from_slice(seg);
        if next_ch != 0 {
            dst.push(slash_dir(next_ch));
            b_idx = b_idx.saturating_add(1);
        } else {
            if scheme == INTERNET_SCHEME_UNKNOWN && !has_initial_slash {
                is_dots = false;
            }
            if is_dots && always_relative {
                dst.push(slash_dir(0));
            }
        }
    }

    if dst.is_empty() && !body.is_empty() {
        dst.push(b'/' as u16);
    }
    dst.extend_from_slice(extra);
    (dst, scheme)
}

/// InternetCanonicalizeUrlW: canonicalizes a URL via Wine `UrlCanonicalizeW`
/// (`URL_WININET_COMPATIBILITY`) and `UrlEscapeW` semantics.
// provenance: wine-informed dlls/wininet/internet.c InternetCanonicalizeUrlW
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
        rewrite_url_wininet(&cleaned, dwFlags & ICU_NO_META != 0)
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
