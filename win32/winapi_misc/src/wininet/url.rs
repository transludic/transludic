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

/// Classified form of the remainder of a `file:` URL after the `file:` prefix.
enum FileUrlForm<'a> {
    /// Local or drive-rooted path (`C:\...` or relative), optionally percent-decoded.
    Local { path: &'a [u16], decode: bool },
    /// Single-backslash rooted path (`\...`), percent-decoded.
    Rooted { path: &'a [u16] },
    /// UNC path (`\\host\...`), with optional host/drive quirk and decode flag.
    Unc {
        host: &'a [u16],
        tail: &'a [u16],
        decode: bool,
    },
}

fn classify_file_url(after_scheme: &[u16]) -> FileUrlForm<'_> {
    let leading = after_scheme.iter().take_while(|&&c| is_slash(c)).count();
    let body = after_scheme.get(leading..).unwrap_or(&[]);

    match leading {
        0 => FileUrlForm::Local {
            path: body,
            decode: true,
        },
        1 | 3 if is_drive_spec(body) => FileUrlForm::Local {
            path: body,
            decode: true,
        },
        1 | 3 => FileUrlForm::Rooted { path: body },
        2 => {
            if let Some(after_lh) = strip_localhost_prefix(body) {
                FileUrlForm::Local {
                    path: after_lh,
                    decode: true,
                }
            } else if is_drive_spec(body) {
                FileUrlForm::Local {
                    path: body,
                    decode: false,
                }
            } else {
                let split = body.iter().position(|&c| is_slash(c)).unwrap_or(body.len());
                let host = body.get(..split).unwrap_or(&[]);
                let tail = body.get(split..).unwrap_or(&[]);
                let tail = if tail.len() >= 3 && is_drive_spec(tail.get(1..).unwrap_or(&[])) {
                    tail.get(1..).unwrap_or(&[])
                } else {
                    tail
                };
                FileUrlForm::Unc {
                    host,
                    tail,
                    decode: true,
                }
            }
        }
        4 if is_drive_spec(body) => FileUrlForm::Local {
            path: body,
            decode: false,
        },
        4 => FileUrlForm::Unc {
            host: &[],
            tail: body,
            decode: false,
        },
        _ => FileUrlForm::Unc {
            host: &[],
            tail: body,
            decode: true,
        },
    }
}

fn strip_localhost_prefix(units: &[u16]) -> Option<&[u16]> {
    let prefix = units.get(..9)?;
    let sep = *units.get(9)?;
    if eq_ascii_ci(prefix, b"localhost") && is_slash(sep) {
        units.get(10..)
    } else {
        None
    }
}

/// Convert a `file:` URL to a Windows DOS/UNC path per `PathCreateFromUrlW` rules.
fn file_url_to_dos_path(units: &[u16]) -> Vec<u16> {
    let Some(after_scheme) = units.get(5..) else {
        return Vec::new();
    };
    let form = classify_file_url(after_scheme);
    let mut path = Vec::with_capacity(after_scheme.len().saturating_add(2));
    let decode = match form {
        FileUrlForm::Local { path: p, decode } => {
            path.extend_from_slice(p);
            decode
        }
        FileUrlForm::Rooted { path: p } => {
            path.push(b'\\' as u16);
            path.extend_from_slice(p);
            true
        }
        FileUrlForm::Unc { host, tail, decode } => {
            path.push(b'\\' as u16);
            path.push(b'\\' as u16);
            path.extend_from_slice(host);
            path.extend_from_slice(tail);
            decode
        }
    };
    for ch in &mut path {
        if *ch == b'/' as u16 {
            *ch = b'\\' as u16;
        }
    }
    if is_drive_spec(&path)
        && let Some(sep) = path.get_mut(1)
    {
        *sep = b':' as u16;
    }
    if decode { percent_decode(&path) } else { path }
}

/// When `InternetCrackUrlW` copies a `file:` URL's path into a caller buffer, convert to a DOS
/// path and append `\` if it ends in `\.` or `\..`.
fn crack_file_url_dos_path(full_url: &[u16], path_slice: &[u16]) -> Vec<u16> {
    let mut out = if path_slice.first().copied() == Some(b'/' as u16) {
        file_url_to_dos_path(full_url)
    } else {
        path_slice
            .iter()
            .map(|&c| if c == b'/' as u16 { b'\\' as u16 } else { c })
            .collect()
    };
    let ends_dot = matches!(
        out.last_chunk::<2>(),
        Some(&[a, b]) if a == b'\\' as u16 && b == b'.' as u16
    ) || matches!(
        out.last_chunk::<3>(),
        Some(&[a, b, c]) if a == b'\\' as u16 && b == b'.' as u16 && c == b'.' as u16
    );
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

/// Canonicalization root for `file:` / DOS / UNC URLs.
enum FileRoot<'a> {
    /// Local drive token (`C:`, `C|`, etc.), optionally followed by a separator.
    Drive { token: &'a [u16], has_sep: bool },
    /// UNC server name (`\\server\`).
    Unc(&'a [u16]),
    /// Root without drive or UNC host (`file://\`).
    BareRoot,
}

/// Authority component of a hierarchical URL (`//host/`).
struct UrlAuthority<'a> {
    prefix_seps: [u16; 2],
    host: &'a [u16],
    trailing_sep: u16,
}

/// Structured representation of a URL prior to path-segment normalization.
enum ParsedUrl<'a> {
    Opaque {
        scheme: &'a [u16],
        scheme_id: i32,
        payload: &'a [u16],
    },
    File {
        root: FileRoot<'a>,
        path: &'a [u16],
        query: &'a [u16],
    },
    Hierarchical {
        scheme: Option<&'a [u16]>,
        scheme_id: i32,
        authority: Option<UrlAuthority<'a>>,
        leading_sep: Option<u16>,
        path: &'a [u16],
        extra: &'a [u16],
    },
}

fn keeps_backslashes(scheme_id: i32) -> bool {
    matches!(
        scheme_id,
        INTERNET_SCHEME_FTP | INTERNET_SCHEME_RES | INTERNET_SCHEME_UNKNOWN
    )
}

fn is_opaque_scheme(scheme_id: i32) -> bool {
    matches!(
        scheme_id,
        INTERNET_SCHEME_MAILTO | INTERNET_SCHEME_JAVASCRIPT | INTERNET_SCHEME_VBSCRIPT
    )
}

fn is_path_sep(scheme_id: i32, c: u16) -> bool {
    c == b'/' as u16 || (c == b'\\' as u16 && scheme_id != INTERNET_SCHEME_UNKNOWN)
}

fn split_scheme_prefix(url: &[u16]) -> Option<(&[u16], &[u16])> {
    let n = url.iter().take_while(|&&c| is_scheme_char(c)).count();
    if n >= 2 && url.get(n) == Some(&(b':' as u16)) {
        Some((url.get(..n)?, url.get(n.saturating_add(1)..)?))
    } else {
        None
    }
}

fn split_at_extra(tail: &[u16], stop_on_hash: bool) -> (&[u16], &[u16]) {
    let pos = tail
        .iter()
        .position(|&c| c == b'?' as u16 || (stop_on_hash && c == b'#' as u16))
        .unwrap_or(tail.len());
    (
        tail.get(..pos).unwrap_or(&[]),
        tail.get(pos..).unwrap_or(&[]),
    )
}

fn parse_file_target(after_scheme: &[u16]) -> ParsedUrl<'_> {
    let slashes = after_scheme.iter().take_while(|&&c| is_slash(c)).count();
    let mut rest = after_scheme;
    let mut host: &[u16] = &[];

    if slashes >= 2 {
        // Skip two slashes (or all leading slashes if 4+ slashes precede the target).
        let skip = if slashes >= 4 { slashes } else { 2 };
        rest = after_scheme.get(skip..).unwrap_or(&[]);
        let host_end = rest
            .iter()
            .position(|&c| is_slash(c) || c == b'?' as u16)
            .unwrap_or(rest.len());
        host = rest.get(..host_end).unwrap_or(&[]);
        rest = rest.get(host_end..).unwrap_or(&[]);
        if rest.first().is_some_and(|&c| is_slash(c)) {
            rest = rest.get(1..).unwrap_or(&[]);
        }
    } else if slashes == 1 {
        rest = after_scheme.get(1..).unwrap_or(&[]);
    }

    if eq_ascii_ci(host, b"localhost") {
        host = &[];
        if rest.first().is_some_and(|&c| is_slash(c)) {
            rest = rest.get(1..).unwrap_or(&[]);
        }
    }

    let (root, tail) = if host.len() >= 2 && is_drive_spec(host) {
        (
            FileRoot::Drive {
                token: host,
                has_sep: true,
            },
            rest,
        )
    } else if is_drive_spec(rest) {
        let end = rest
            .iter()
            .position(|&c| is_slash(c) || c == b'?' as u16)
            .unwrap_or(rest.len());
        let token = rest.get(..end).unwrap_or(&[]);
        let after = rest.get(end..).unwrap_or(&[]);
        let (has_sep, rem) = if after.first().is_some_and(|&c| is_slash(c)) {
            (true, after.get(1..).unwrap_or(&[]))
        } else {
            (false, after)
        };
        (FileRoot::Drive { token, has_sep }, rem)
    } else if !host.is_empty() {
        (FileRoot::Unc(host), rest)
    } else {
        (FileRoot::BareRoot, rest)
    };

    let (path, query) = split_at_extra(tail, false);
    ParsedUrl::File { root, path, query }
}

fn parse_url_for_canonicalize(url: &[u16]) -> ParsedUrl<'_> {
    if is_drive_spec(url) {
        return parse_file_target(url);
    }
    if url.get(..2) == Some(&[b'\\' as u16, b'\\' as u16]) {
        return parse_file_target(url);
    }

    let (scheme, scheme_id, rest) = match split_scheme_prefix(url) {
        Some((s, tail)) => (Some(s), scheme_from_units(s), tail),
        None => (None, INTERNET_SCHEME_UNKNOWN, url),
    };

    if is_opaque_scheme(scheme_id) {
        return ParsedUrl::Opaque {
            scheme: scheme.unwrap_or(&[]),
            scheme_id,
            payload: rest,
        };
    }

    if scheme_id == INTERNET_SCHEME_FILE {
        return parse_file_target(rest);
    }

    let preserve_bs = keeps_backslashes(scheme_id);
    let has_two_seps = rest.first().is_some_and(|&c| is_path_sep(scheme_id, c))
        && rest.get(1).is_some_and(|&c| is_path_sep(scheme_id, c));

    if has_two_seps {
        let s0 = rest.first().copied().unwrap_or(b'/' as u16);
        let s1 = rest.get(1).copied().unwrap_or(b'/' as u16);
        let prefix_seps = if preserve_bs {
            [s0, s1]
        } else {
            [b'/' as u16, b'/' as u16]
        };
        let after = rest.get(2..).unwrap_or(&[]);
        let host_end = after
            .iter()
            .position(|&c| {
                c == b'/' as u16
                    || c == b'?' as u16
                    || c == b'#' as u16
                    || (c == b'\\' as u16 && !preserve_bs)
            })
            .unwrap_or(after.len());
        let host = after.get(..host_end).unwrap_or(&[]);
        let after_host = after.get(host_end..).unwrap_or(&[]);
        let (trailing_sep, tail) = match after_host.first().copied() {
            Some(c) if is_slash(c) => (
                if preserve_bs { c } else { b'/' as u16 },
                after_host.get(1..).unwrap_or(&[]),
            ),
            _ => (b'/' as u16, after_host),
        };
        let (path, extra) = split_at_extra(tail, true);
        return ParsedUrl::Hierarchical {
            scheme,
            scheme_id,
            authority: Some(UrlAuthority {
                prefix_seps,
                host,
                trailing_sep,
            }),
            leading_sep: None,
            path,
            extra,
        };
    }

    let (leading_sep, tail) = if let Some(&c) = rest.first()
        && is_path_sep(scheme_id, c)
    {
        if scheme_id == INTERNET_SCHEME_UNKNOWN {
            let mut rem = rest.get(1..).unwrap_or(&[]);
            if rem.first() == Some(&(b'\\' as u16)) {
                rem = rem.get(1..).unwrap_or(&[]);
            }
            (Some(c), rem)
        } else {
            (None, rest)
        }
    } else {
        (None, rest)
    };

    let (path, extra) = split_at_extra(tail, true);
    ParsedUrl::Hierarchical {
        scheme,
        scheme_id,
        authority: None,
        leading_sep,
        path,
        extra,
    }
}

struct Segment<'a> {
    text: &'a [u16],
    sep: Option<u16>,
    locked: bool,
}

fn path_starts_with_dot_segment(path: &[u16], scheme_id: i32) -> bool {
    let first_end = path
        .iter()
        .position(|&c| is_path_sep(scheme_id, c))
        .unwrap_or(path.len());
    let first = path.get(..first_end).unwrap_or(&[]);
    first == [b'.' as u16] || first == [b'.' as u16, b'.' as u16]
}

fn normalize_path_segments(
    path: &[u16],
    scheme_id: i32,
    default_sep: u16,
    allow_parent_underflow: bool,
    keep_dots: bool,
    relative_unknown: bool,
) -> Vec<u16> {
    let preserve_bs = keeps_backslashes(scheme_id);
    let norm_sep = |raw: u16| -> u16 { if preserve_bs { raw } else { default_sep } };

    if relative_unknown {
        let mut out = Vec::with_capacity(path.len());
        if !keep_dots && path == [b'.' as u16] {
            return out;
        }
        for &c in path {
            if is_path_sep(scheme_id, c) {
                out.push(norm_sep(c));
            } else {
                out.push(c);
            }
        }
        return out;
    }

    let mut stack: Vec<Segment<'_>> = Vec::new();
    let mut pos = 0usize;
    while pos < path.len() {
        let rem = path.get(pos..).unwrap_or(&[]);
        let seg_len = rem
            .iter()
            .position(|&c| is_path_sep(scheme_id, c))
            .unwrap_or(rem.len());
        let text = rem.get(..seg_len).unwrap_or(&[]);
        let raw_sep = rem.get(seg_len).copied();
        pos = pos.saturating_add(seg_len);
        if raw_sep.is_some() {
            pos = pos.saturating_add(1);
        }

        let is_single_dot = text == [b'.' as u16];
        let is_double_dot = text == [b'.' as u16, b'.' as u16];

        if !keep_dots && is_single_dot {
            continue;
        }
        if !keep_dots && is_double_dot {
            if stack.last().is_some_and(|top| !top.locked) {
                stack.pop();
            } else if allow_parent_underflow {
                stack.push(Segment {
                    text,
                    sep: Some(raw_sep.map_or(default_sep, norm_sep)),
                    locked: true,
                });
            }
            continue;
        }

        let mut sep = raw_sep.map(norm_sep);
        if sep.is_none() && (is_single_dot || is_double_dot) && allow_parent_underflow {
            sep = Some(default_sep);
        }
        stack.push(Segment {
            text,
            sep,
            locked: false,
        });
    }

    let mut out = Vec::with_capacity(path.len().saturating_add(2));
    for seg in stack {
        out.extend_from_slice(seg.text);
        if let Some(s) = seg.sep {
            out.push(s);
        }
    }
    out
}

/// Clean-room WinINet URL structural canonicalizer (scheme lowercasing, `file:` / DOS / UNC
/// normalization, separator normalization, and dot-segment collapse).
fn canonicalize_url_structure(url: &[u16], keep_dots: bool) -> (Vec<u16>, i32) {
    match parse_url_for_canonicalize(url) {
        ParsedUrl::Opaque {
            scheme,
            scheme_id,
            payload,
        } => {
            let mut out =
                Vec::with_capacity(scheme.len().saturating_add(1).saturating_add(payload.len()));
            for &c in scheme {
                out.push(to_ascii_lower(c));
            }
            out.push(b':' as u16);
            out.extend_from_slice(payload);
            (out, scheme_id)
        }
        ParsedUrl::File { root, path, query } => {
            let mut out = Vec::with_capacity(url.len().saturating_add(16));
            for &b in b"file://" {
                out.push(u16::from(b));
            }
            match root {
                FileRoot::Drive { token, has_sep } => {
                    out.extend_from_slice(token);
                    if has_sep {
                        out.push(b'\\' as u16);
                    }
                }
                FileRoot::Unc(host) => {
                    out.push(b'\\' as u16);
                    out.push(b'\\' as u16);
                    out.extend_from_slice(host);
                    out.push(b'\\' as u16);
                }
                FileRoot::BareRoot => {
                    out.push(b'\\' as u16);
                }
            }
            let norm = normalize_path_segments(
                path,
                INTERNET_SCHEME_FILE,
                b'\\' as u16,
                true,
                keep_dots,
                false,
            );
            out.extend_from_slice(&norm);
            out.extend_from_slice(query);
            (out, INTERNET_SCHEME_FILE)
        }
        ParsedUrl::Hierarchical {
            scheme,
            scheme_id,
            authority,
            leading_sep,
            path,
            extra,
        } => {
            let mut out = Vec::with_capacity(url.len().saturating_add(16));
            if let Some(s) = scheme {
                for &c in s {
                    out.push(to_ascii_lower(c));
                }
                out.push(b':' as u16);
            }
            let has_authority = authority.is_some();
            if let Some(auth) = authority {
                out.extend_from_slice(&auth.prefix_seps);
                for &c in auth.host {
                    out.push(if scheme_id == INTERNET_SCHEME_UNKNOWN {
                        c
                    } else {
                        to_ascii_lower(c)
                    });
                }
                out.push(auth.trailing_sep);
            } else if let Some(sep) = leading_sep {
                out.push(sep);
            }

            let allow_parent_underflow = scheme_id == INTERNET_SCHEME_UNKNOWN;
            let relative_unknown =
                scheme_id == INTERNET_SCHEME_UNKNOWN && !has_authority && leading_sep.is_none();
            let preserve_leading_dots = has_authority
                && !allow_parent_underflow
                && path_starts_with_dot_segment(path, scheme_id);
            let effective_keep_dots = keep_dots || preserve_leading_dots;

            let norm = normalize_path_segments(
                path,
                scheme_id,
                b'/' as u16,
                allow_parent_underflow,
                effective_keep_dots,
                relative_unknown,
            );
            out.extend_from_slice(&norm);
            if out.is_empty() && !path.is_empty() {
                out.push(b'/' as u16);
            }
            out.extend_from_slice(extra);
            (out, scheme_id)
        }
    }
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
        canonicalize_url_structure(&cleaned, dwFlags & ICU_NO_META != 0)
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
