// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// utf8_seq_len and UrlUnescapeW follow Wine's dlls/kernelbase/path.c; the rest is this
// project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernelbase/path.c:
//   Copyright 2018 Nikolay Sivov
//   Copyright 2018 Zhiyi Zhang
//   Copyright 2021-2023 Zebediah Figura
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Shell association query and URL unescape helpers (`AssocQueryStringA`, `UrlUnescapeW`).
// provenance-default: wine-informed

use runtime::Context;

const S_OK: u32 = 0;
const E_POINTER: u32 = 0x8000_4003;
const E_UNEXPECTED: u32 = 0x8000_FFFF;
const E_INVALIDARG: u32 = 0x8007_0057;
/// HRESULT_FROM_WIN32(ERROR_NO_ASSOCIATION) (1155 = 0x483).
const HR_ERROR_NO_ASSOCIATION: u32 = 0x8007_0483;

const URL_UNESCAPE_AS_UTF8: u32 = 0x0004_0000;
const URL_UNESCAPE_INPLACE: u32 = 0x0010_0000;
const URL_DONT_UNESCAPE_EXTRA_INFO: u32 = 0x0200_0000;

fn read_wstr(ctx: &Context, ptr: u32) -> Option<Vec<u16>> {
    if ptr == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = ptr;
    loop {
        let b = crate::guest::user_bytes(&ctx.memory, at, 2)?;
        let u = u16::from_le_bytes([*b.first()?, *b.get(1)?]);
        if u == 0 {
            return Some(out);
        }
        out.push(u);
        at = at.checked_add(2)?;
    }
}

fn hex_val(u: u16) -> Option<u8> {
    if u > 0x7f {
        return None;
    }
    match u as u8 {
        b'0'..=b'9' => Some((u as u8).wrapping_sub(b'0')),
        b'a'..=b'f' => Some((u as u8).wrapping_sub(b'a').wrapping_add(10)),
        b'A'..=b'F' => Some((u as u8).wrapping_sub(b'A').wrapping_add(10)),
        _ => None,
    }
}

fn parse_pct_byte(s: &[u16], idx: usize) -> Option<u8> {
    if s.get(idx) != Some(&(b'%' as u16)) {
        return None;
    }
    let hi = hex_val(*s.get(idx.checked_add(1)?)?)?;
    let lo = hex_val(*s.get(idx.checked_add(2)?)?)?;
    Some((hi << 4) | lo)
}

// provenance: wine-port dlls/kernelbase/path.c get_utf8_len (LGPL-2.1-or-later)
fn utf8_seq_len(lead: u8) -> usize {
    if lead < 0x80 {
        1
    } else if (lead & 0xe0) == 0xc0 {
        2
    } else if (lead & 0xf0) == 0xe0 {
        3
    } else if (lead & 0xf8) == 0xf0 {
        4
    } else {
        1
    }
}

/// AssocQueryStringA: queries shell file-association strings. No file associations are configured
/// in the guest registry, so valid queries fail honestly with `ERROR_NO_ASSOCIATION`.
// provenance: wine-informed dlls/shlwapi/assoc.c AssocQueryStringA
// Wine: dlls/shlwapi/assoc.c AssocQueryStringA (!pcchOut -> E_UNEXPECTED; missing assoc -> ERROR_NO_ASSOCIATION)
#[win32_derive::dllexport]
pub fn AssocQueryStringA(
    _ctx: &mut Context,
    flags: u32,
    str_kind: u32,
    pszAssoc: u32,
    pszExtra: u32,
    pszOut: u32,
    pcchOut: u32,
) -> u32 {
    let _ = (flags, str_kind, pszExtra, pszOut);
    if pcchOut == 0 {
        return E_UNEXPECTED;
    }
    if pszAssoc == 0 {
        return E_INVALIDARG;
    }
    crate::faked::faked!(
        "shlwapi",
        "AssocQueryStringA: HRESULT_FROM_WIN32(ERROR_NO_ASSOCIATION) (no shell file associations)"
    );
    HR_ERROR_NO_ASSOCIATION
}

/// UrlUnescapeW: decodes `%XX` percent-escapes in a UTF-16 URL string, supporting
/// `URL_UNESCAPE_INPLACE`, `URL_DONT_UNESCAPE_EXTRA_INFO`, and `URL_UNESCAPE_AS_UTF8`.
// provenance: wine-port dlls/kernelbase/path.c UrlUnescapeW (LGPL-2.1-or-later)
// Wine: dlls/kernelbase/path.c UrlUnescapeW (E_INVALIDARG on NULL args; E_POINTER when buffer too small; S_OK on success)
#[win32_derive::dllexport]
pub fn UrlUnescapeW(
    ctx: &mut Context,
    pszURL: u32,
    pszUnescaped: u32,
    pcchUnescaped: u32,
    dwFlags: u32,
) -> u32 {
    let inplace = (dwFlags & URL_UNESCAPE_INPLACE) != 0;
    let stop_extra = (dwFlags & URL_DONT_UNESCAPE_EXTRA_INFO) != 0;
    let as_utf8 = (dwFlags & URL_UNESCAPE_AS_UTF8) != 0;

    if pszURL == 0 {
        return E_INVALIDARG;
    }
    if !inplace && (pszUnescaped == 0 || pcchUnescaped == 0) {
        return E_INVALIDARG;
    }
    let Some(src) = read_wstr(ctx, pszURL) else {
        crate::guest::bad_pointer("UrlUnescapeW", pszURL);
        return E_INVALIDARG;
    };

    let mut decoded: Vec<u16> = Vec::with_capacity(src.len());
    let mut stop = false;
    let mut i = 0usize;
    while i < src.len() {
        let Some(&ch) = src.get(i) else {
            break;
        };
        if stop_extra && (ch == b'#' as u16 || ch == b'?' as u16) {
            stop = true;
            decoded.push(ch);
            i = i.saturating_add(1);
            continue;
        }
        if !stop && let Some(first_byte) = parse_pct_byte(&src, i) {
            i = i.saturating_add(3);
            if as_utf8 {
                let mut buf = [0u8; 4];
                buf[0] = first_byte;
                let expected = utf8_seq_len(first_byte);
                let mut count = 1usize;
                while count < expected {
                    if let Some(cont) = parse_pct_byte(&src, i)
                        && (cont & 0xc0) == 0x80
                    {
                        if let Some(slot) = buf.get_mut(count) {
                            *slot = cont;
                        }
                        count = count.saturating_add(1);
                        i = i.saturating_add(3);
                    } else {
                        break;
                    }
                }
                if let Some(slice) = buf.get(..count)
                    && let Ok(s) = std::str::from_utf8(slice)
                {
                    decoded.extend(s.encode_utf16());
                } else {
                    decoded.push(0xfffd);
                }
            } else {
                decoded.push(u16::from(first_byte));
            }
        } else {
            decoded.push(ch);
            i = i.saturating_add(1);
        }
    }

    let len_u32 = u32::try_from(decoded.len()).unwrap_or(u32::MAX);
    if inplace {
        let out_bytes: Vec<u8> = decoded
            .iter()
            .chain(std::iter::once(&0u16))
            .flat_map(|u| u.to_le_bytes())
            .collect();
        if !crate::guest::write_user(&mut ctx.memory, pszURL, &out_bytes) {
            crate::guest::bad_pointer("UrlUnescapeW", pszURL);
            return E_INVALIDARG;
        }
        return S_OK;
    }

    let Some(cap_bytes) = crate::guest::user_bytes(&ctx.memory, pcchUnescaped, 4) else {
        crate::guest::bad_pointer("UrlUnescapeW", pcchUnescaped);
        return E_INVALIDARG;
    };
    let cap = <[u8; 4]>::try_from(cap_bytes)
        .map(u32::from_le_bytes)
        .unwrap_or(0);

    if len_u32 >= cap {
        let needed = len_u32.saturating_add(1);
        let _ = crate::guest::write_user(&mut ctx.memory, pcchUnescaped, &needed.to_le_bytes());
        return E_POINTER;
    }

    let out_bytes: Vec<u8> = decoded
        .iter()
        .chain(std::iter::once(&0u16))
        .flat_map(|u| u.to_le_bytes())
        .collect();
    if !crate::guest::write_user(&mut ctx.memory, pszUnescaped, &out_bytes) {
        crate::guest::bad_pointer("UrlUnescapeW", pszUnescaped);
        return E_INVALIDARG;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, pcchUnescaped, &len_u32.to_le_bytes());
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_w(ctx: &mut Context, at: u32, s: &str) {
        let bytes: Vec<u8> = s
            .encode_utf16()
            .chain(std::iter::once(0u16))
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(crate::guest::write_bytes(&mut ctx.memory, at, &bytes));
    }

    fn get_w(ctx: &Context, at: u32) -> String {
        String::from_utf16_lossy(&read_wstr(ctx, at).expect("valid wstr"))
    }

    #[test]
    fn url_unescape_w_cases() {
        let mut ctx = crate::test_util::context();
        assert_eq!(UrlUnescapeW(&mut ctx, 0, 0x2100, 0x2200, 0), E_INVALIDARG);
        assert_eq!(UrlUnescapeW(&mut ctx, 0x2000, 0, 0x2200, 0), E_INVALIDARG);
        assert_eq!(UrlUnescapeW(&mut ctx, 0x2000, 0x2100, 0, 0), E_INVALIDARG);

        // Basic percent decoding into output buffer.
        put_w(&mut ctx, 0x2000, "file:///C:/My%20Docs/a%2Bb.txt");
        ctx.memory.write::<u32>(0x2200, 64);
        assert_eq!(UrlUnescapeW(&mut ctx, 0x2000, 0x2100, 0x2200, 0), S_OK);
        assert_eq!(get_w(&ctx, 0x2100), "file:///C:/My Docs/a+b.txt");
        assert_eq!(ctx.memory.read::<u32>(0x2200), 26);

        // Too-small buffer returns E_POINTER and writes needed count including NUL.
        ctx.memory.write::<u32>(0x2200, 26);
        assert_eq!(UrlUnescapeW(&mut ctx, 0x2000, 0x2100, 0x2200, 0), E_POINTER);
        assert_eq!(ctx.memory.read::<u32>(0x2200), 27);

        // URL_DONT_UNESCAPE_EXTRA_INFO stops at '?' and '#'.
        put_w(&mut ctx, 0x2000, "http://x/%20a?q=%20b#f%20");
        ctx.memory.write::<u32>(0x2200, 64);
        assert_eq!(
            UrlUnescapeW(
                &mut ctx,
                0x2000,
                0x2100,
                0x2200,
                URL_DONT_UNESCAPE_EXTRA_INFO
            ),
            S_OK
        );
        assert_eq!(get_w(&ctx, 0x2100), "http://x/ a?q=%20b#f%20");

        // URL_UNESCAPE_AS_UTF8 decodes multi-byte UTF-8 sequence (%C3%A9 -> 'é').
        put_w(&mut ctx, 0x2000, "caf%C3%A9");
        ctx.memory.write::<u32>(0x2200, 64);
        assert_eq!(
            UrlUnescapeW(&mut ctx, 0x2000, 0x2100, 0x2200, URL_UNESCAPE_AS_UTF8),
            S_OK
        );
        assert_eq!(get_w(&ctx, 0x2100), "caf\u{00e9}");

        // URL_UNESCAPE_INPLACE decodes in place without needing pszUnescaped/pcchUnescaped.
        put_w(&mut ctx, 0x2000, "hello%20world%21");
        assert_eq!(
            UrlUnescapeW(&mut ctx, 0x2000, 0, 0, URL_UNESCAPE_INPLACE),
            S_OK
        );
        assert_eq!(get_w(&ctx, 0x2000), "hello world!");
    }

    #[test]
    fn assoc_query_string_a_errors() {
        let mut ctx = crate::test_util::context();
        assert_eq!(
            AssocQueryStringA(&mut ctx, 0, 1, 0x2000, 0, 0, 0),
            E_UNEXPECTED
        );
        assert_eq!(
            AssocQueryStringA(&mut ctx, 0, 1, 0, 0, 0, 0x2100),
            E_INVALIDARG
        );
        crate::guest::write_bytes(&mut ctx.memory, 0x2000, b".txt\0");
        assert_eq!(
            AssocQueryStringA(&mut ctx, 0, 1, 0x2000, 0, 0, 0x2100),
            HR_ERROR_NO_ASSOCIATION
        );
    }
}
