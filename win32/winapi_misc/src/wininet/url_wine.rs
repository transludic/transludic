// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/kernelbase/path.c PathCreateFromUrlW, UrlEscapeW; dlls/wininet/internet.c set_url_component, InternetCrackUrlW (LGPL-2.1-or-later)
// Wine 12.0-rc1 dlls/kernelbase/path.c:
//   Copyright 2018 Nikolay Sivov
//   Copyright 2018 Zhiyi Zhang
//   Copyright 2021-2023 Zebediah Figura
// Wine 12.0-rc1 dlls/wininet/internet.c:
//   Copyright 1999 Corel Corporation
//   Copyright 2002 CodeWeavers Inc.
//   Copyright 2002 Jaco Greeff
//   Copyright 2002 TransGaming Technologies Inc.
//   Copyright 2004 Mike McCormack for CodeWeavers
//   Ulrich Czekalla, Aric Stewart, David Hammerton
// This file is under the GNU Lesser General Public License, version 2.1 or (at your option)
// any later version, as Wine is (LICENSES/LGPL-2.1-or-later.txt).
//! WinINet URL cracking (`InternetCrackUrlW`) and `file:` DOS/UNC path conversion, ported from
//! Wine's `dlls/wininet/internet.c` and `dlls/kernelbase/path.c`. Contained here so it can be
//! replaced as a unit. (URL canonicalization is in canon.rs.)

use runtime::Context;

use super::url::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_INTERNET_UNRECOGNIZED_SCHEME, ERROR_INVALID_PARAMETER,
    ICU_DECODE, ICU_ESCAPE, INTERNET_DEFAULT_FTP_PORT, INTERNET_DEFAULT_HTTP_PORT,
    INTERNET_DEFAULT_HTTPS_PORT, INTERNET_SCHEME_FILE, INTERNET_SCHEME_FTP, INTERNET_SCHEME_HTTP,
    INTERNET_SCHEME_HTTPS, INTERNET_SCHEME_JAVASCRIPT, INTERNET_SCHEME_MAILTO, INTERNET_SCHEME_RES,
    INTERNET_SCHEME_UNKNOWN, INTERNET_SCHEME_VBSCRIPT, SIZEOF_URL_COMPONENTSW, eq_ascii_ci,
    is_drive_spec, is_scheme_char, is_slash, percent_decode, read_u32_le, read_user_u32,
    read_wstr_bounded, scheme_from_units, write_user_u16, write_user_u32, write_wstr,
};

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

/// Follows Wine's `UrlEscapeW`, narrowed to what `InternetCrackUrlW` asks for.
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
