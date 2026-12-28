// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! StrFormatKBSizeA.

#![allow(non_snake_case)]

use runtime::Context;

const LOCALE_USER_DEFAULT: u32 = 0x400;
const LOCALE_STHOUSAND: u32 = 0x0f;
const LOCALE_SGROUPING: u32 = 0x10;

/// `digits` with `separator` between the groups a LOCALE_SGROUPING value names: group sizes
/// from the right, the last one repeating if a 0 follows it ("3;0", "3;2;0").
fn grouped(digits: &str, grouping: &str, separator: &str) -> String {
    let mut sizes: Vec<usize> = grouping.split(';').map_while(|s| s.parse().ok()).collect();
    let repeats = sizes.last() == Some(&0);
    if repeats {
        sizes.pop();
    }
    let mut groups = Vec::new();
    let mut rest = digits;
    let mut index = 0;
    while let Some(&size) = sizes
        .get(index)
        .or(if repeats { sizes.last() } else { None })
    {
        if size == 0 || rest.len() <= size {
            break;
        }
        let Some((head, tail)) = rest.split_at_checked(rest.len().saturating_sub(size)) else {
            break;
        };
        groups.push(tail);
        rest = head;
        index = index.saturating_add(1);
    }
    groups.push(rest);
    groups.reverse();
    groups.join(separator)
}

/// `qdw` bytes as kilobytes, rounded up, grouped as the user's locale does, followed by " KB"
/// ("0 KB" for a negative number: the recorded library's own answers from -1024 down, NULL or
/// "-0 KB", look like its mistake). Returns pszBuf. A buffer too small for the text and its
/// terminator gets as much of the text as fits, unterminated, and NULL is returned; a size of
/// 0 touches nothing and returns pszBuf.
///
/// Wine: the recorded rows "StrFormatKBSizeA ...".
#[win32_derive::dllexport]
pub fn StrFormatKBSizeA(ctx: &mut Context, qdw: u64, pszBuf: u32, cchBuf: u32) -> u32 {
    if cchBuf == 0 {
        return pszBuf;
    }
    if qdw as i64 <= -1024 {
        crate::faked::faked!(kind: "differs", "shlwapi", "StrFormatKBSizeA: a negative size is 0 KB");
    }
    let bytes = u64::try_from(qdw as i64).unwrap_or(0);
    let kilobytes = bytes.div_ceil(1024);
    let locale = crate::kernel32::by_lcid(LOCALE_USER_DEFAULT);
    let info = |lctype, default| {
        locale
            .and_then(|l| crate::kernel32::info_w(l, lctype).ok())
            .unwrap_or(default)
    };
    let text = grouped(
        &kilobytes.to_string(),
        info(LOCALE_SGROUPING, "3;0"),
        info(LOCALE_STHOUSAND, ","),
    ) + " KB";
    // The locale's separator in the ANSI code page: the default locale's are Latin-1.
    let mut out: Vec<u8> = text
        .chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
        .collect();
    out.push(0);
    let room = usize::try_from(cchBuf).unwrap_or(usize::MAX);
    let fits = out.len() <= room;
    let part = out.get(..out.len().min(room)).unwrap_or(&out);
    if !crate::guest::write_user(&mut ctx.memory, pszBuf, part) {
        crate::guest::bad_pointer("StrFormatKBSizeA", pszBuf);
        return 0;
    }
    if fits { pszBuf } else { 0 }
}
