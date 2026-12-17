// SPDX-License-Identifier: LGPL-2.1-or-later
//! MultiByteToWideChar/WideCharToMultiByte conversions taken from Wine, ported and kept here so
//! they can be replaced as a unit (nls.rs's exports call them): UTF-7 both ways, and a
//! double-byte code page through its table (code page 936, from Wine's nls/c_936.nls) with
//! MB_ERR_INVALID_CHARS, the default character and the "do not output a partial character"
//! rule. Copyright the Wine project authors; LGPL-2.1-or-later.
// provenance-file: wine-port dlls/kernelbase/locale.c mbstowcs_utf7, wcstombs_utf7, check_invalid_chars, mbstowcs_dbcs, mbstowcs_codepage, wcstombs_dbcs, is_valid_dbcs_mapping, wcstombs_dbcs_slow; dlls/ntdll/locale_private.h init_codepage_table (LGPL-2.1-or-later)

use std::sync::OnceLock;

const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_FLAGS: u32 = 1004;
const ERROR_NO_UNICODE_TRANSLATION: u32 = 1113;

const MB_USEGLYPHCHARS: u32 = 0x4;
const MB_ERR_INVALID_CHARS: u32 = 0x8;
const WC_COMPOSITECHECK: u32 = 0x200;
const WC_NO_BEST_FIT_CHARS: u32 = 0x400;

/// What a conversion leaves: the units it stored into the destination (all of them when it
/// succeeds; when it fails, the ones stored before it ran out of room, as Wine leaves them in
/// dst), and its result: the count (the size needed when the destination size is 0) or the
/// error for SetLastError.
pub(super) struct Converted<T> {
    pub written: Vec<T>,
    pub result: Result<i32, u32>,
}

impl<T> Converted<T> {
    fn err(code: u32) -> Self {
        Converted {
            written: Vec::new(),
            result: Err(code),
        }
    }
}

fn count(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// Wine's OUTPUT macro: with a destination (dstlen > 0) a unit past its end is an overflow,
/// else the unit is only counted.
struct Out<T> {
    dstlen: usize,
    written: Vec<T>,
    pos: usize,
}

impl<T> Out<T> {
    fn new(dstlen: usize) -> Self {
        Out {
            dstlen,
            written: Vec::new(),
            pos: 0,
        }
    }

    /// False on overflow.
    #[must_use]
    fn put(&mut self, unit: T) -> bool {
        if self.dstlen > 0 {
            if self.pos >= self.dstlen {
                return false;
            }
            self.written.push(unit);
        }
        self.pos = self.pos.saturating_add(1);
        true
    }

    fn done(self) -> Converted<T> {
        let n = count(self.pos);
        Converted {
            written: self.written,
            result: Ok(n),
        }
    }

    fn overflow(self) -> Converted<T> {
        Converted {
            written: self.written,
            result: Err(ERROR_INSUFFICIENT_BUFFER),
        }
    }
}

// provenance: wine-port dlls/kernelbase/locale.c mbstowcs_utf7 (LGPL-2.1-or-later)
/// MultiByteToWideChar(CP_UTF7). Wine: dlls/kernelbase/locale.c mbstowcs_utf7: flags are
/// ERROR_INVALID_FLAGS; "+-" is '+'; a base64 run after '+' ends at '-' (skipped) or at a
/// character outside base64 (an unfinished byte pair is dropped), but a byte >= 0x80 ends it
/// keeping the unfinished pair (Windows' behaviour, as Wine records it).
pub(super) fn mbstowcs_utf7(flags: u32, src: &[u8], dstlen: usize) -> Converted<u16> {
    #[rustfmt::skip]
    const BASE64_DECODING_TABLE: [i8; 128] = [
        -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, /* 0x00-0x0F */
        -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, /* 0x10-0x1F */
        -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, 62, -1, -1, -1, 63, /* 0x20-0x2F */
        52, 53, 54, 55, 56, 57, 58, 59, 60, 61, -1, -1, -1, -1, -1, -1, /* 0x30-0x3F */
        -1,  0,  1,  2,  3,  4,  5,  6,  7,  8,  9, 10, 11, 12, 13, 14, /* 0x40-0x4F */
        15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, -1, -1, -1, -1, -1, /* 0x50-0x5F */
        -1, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, /* 0x60-0x6F */
        41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, -1, -1, -1, -1, -1, /* 0x70-0x7F */
    ];
    if flags != 0 {
        return Converted::err(ERROR_INVALID_FLAGS);
    }
    let mut out = Out::new(dstlen);
    let mut i = 0usize;
    let mut offset: u32 = 0;
    let mut byte_pair: u32 = 0;
    while let Some(&c) = src.get(i) {
        if c != b'+' {
            if !out.put(u16::from(c)) {
                return out.overflow();
            }
            i = i.wrapping_add(1);
            continue;
        }
        i = i.wrapping_add(1);
        let Some(&next) = src.get(i) else { break };
        if next == b'-' {
            // just a plus sign escaped as +-
            if !out.put(u16::from(b'+')) {
                return out.overflow();
            }
            i = i.wrapping_add(1);
            continue;
        }
        while let Some(&c) = src.get(i) {
            if c == b'-' {
                // the dash ends the run; the unfinished byte pair is discarded
                i = i.wrapping_add(1);
                offset = 0;
                break;
            }
            if c >= 0x80 {
                // (signed char) < 0: ends the run, the unfinished byte pair is kept
                break;
            }
            let sextet = BASE64_DECODING_TABLE
                .get(usize::from(c))
                .copied()
                .unwrap_or(-1);
            let Ok(sextet) = u32::try_from(sextet) else {
                // not base64: the run is over, the unfinished byte pair is discarded
                offset = 0;
                break;
            };
            byte_pair = (byte_pair << 6) | sextet;
            offset = offset.wrapping_add(6);
            if offset >= 16 {
                // this byte pair is done
                if !out.put((byte_pair >> offset.wrapping_sub(16)) as u16) {
                    return out.overflow();
                }
                offset = offset.wrapping_sub(16);
            }
            i = i.wrapping_add(1);
        }
    }
    out.done()
}

// provenance: wine-port dlls/kernelbase/locale.c wcstombs_utf7 (LGPL-2.1-or-later)
/// WideCharToMultiByte(CP_UTF7). Wine: dlls/kernelbase/locale.c wcstombs_utf7: a default
/// character or a used-default flag is ERROR_INVALID_PARAMETER (checked before the flags, which
/// are ERROR_INVALID_FLAGS); '+' is "+-"; a run of characters that aren't directly encodable is
/// '+', their base64 and an explicit '-'; a padded last sextet isn't written without room for
/// the '-' as well.
pub(super) fn wcstombs_utf7(
    flags: u32,
    src: &[u16],
    dstlen: usize,
    defchar: bool,
    used: bool,
) -> Converted<u8> {
    #[rustfmt::skip]
    const DIRECTLY_ENCODABLE: [u8; 0x7b] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 0, 0, /* 0x00 - 0x0f */
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, /* 0x10 - 0x1f */
        1, 0, 0, 0, 0, 0, 0, 1, 1, 1, 0, 1, 1, 1, 1, 1, /* 0x20 - 0x2f */
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 1, /* 0x30 - 0x3f */
        0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, /* 0x40 - 0x4f */
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, /* 0x50 - 0x5f */
        0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, /* 0x60 - 0x6f */
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,                /* 0x70 - 0x7a */
    ];
    const BASE64_ENCODING_TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let encodable = |ch: u16| DIRECTLY_ENCODABLE.get(usize::from(ch)) == Some(&1);
    let base64 = |v: u32| {
        BASE64_ENCODING_TABLE
            .get((v & 0x3f) as usize)
            .copied()
            .unwrap_or(b'A')
    };
    if defchar || used {
        return Converted::err(ERROR_INVALID_PARAMETER);
    }
    if flags != 0 {
        return Converted::err(ERROR_INVALID_FLAGS);
    }
    let mut out = Out::new(dstlen);
    let mut i = 0usize;
    while let Some(&ch) = src.get(i) {
        if ch == u16::from(b'+') {
            if !out.put(b'+') || !out.put(b'-') {
                return out.overflow();
            }
            i = i.wrapping_add(1);
        } else if encodable(ch) {
            if !out.put(ch as u8) {
                return out.overflow();
            }
            i = i.wrapping_add(1);
        } else {
            let mut offset: u32 = 0;
            let mut byte_pair: u32 = 0;
            if !out.put(b'+') {
                return out.overflow();
            }
            while let Some(&ch) = src.get(i) {
                if encodable(ch) {
                    break;
                }
                byte_pair = (byte_pair << 16) | u32::from(ch);
                offset = offset.wrapping_add(16);
                while offset >= 6 {
                    offset = offset.wrapping_sub(6);
                    if !out.put(base64(byte_pair >> offset)) {
                        return out.overflow();
                    }
                }
                i = i.wrapping_add(1);
            }
            if offset != 0 {
                // Windows won't write a padded base64 character without room for the '-' too.
                if dstlen > 0 && out.pos.saturating_add(1) >= dstlen {
                    return out.overflow();
                }
                byte_pair <<= 6u32.wrapping_sub(offset) & 31;
                if !out.put(base64(byte_pair)) {
                    return out.overflow();
                }
            }
            // Windows always ends the base64 run with '-' (RFC 2152 doesn't require it).
            if !out.put(b'-') {
                return out.overflow();
            }
        }
    }
    out.done()
}

/// A code page table in the NLS format (Wine's CPTABLEINFO, as init_codepage_table reads it):
/// the header's characters, the single-byte table (and its glyph table), the double-byte
/// offsets and the Unicode-to-code-page table, as indices into the file's words.
pub(super) struct CpTableInfo {
    words: Vec<u16>,
    pub default_char: u16,
    pub uni_default_char: u16,
    trans_uni_default_char: u16,
    multi_byte_table: usize,
    glyph_table: Option<usize>,
    dbcs_offsets: Option<usize>,
    wide_char_table: usize,
}

impl CpTableInfo {
    // provenance: wine-port dlls/ntdll/locale_private.h init_codepage_table (LGPL-2.1-or-later)
    fn parse(bytes: &[u8]) -> Self {
        let words: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| match c {
                &[a, b] => u16::from_le_bytes([a, b]),
                _ => 0, // (chunks_exact(2): never)
            })
            .collect();
        let w = |i: usize| words.get(i).copied().unwrap_or(0);
        let hdr_size = usize::from(w(0));
        let ptr = hdr_size;
        let wide_char_table = ptr.wrapping_add(usize::from(w(ptr))).wrapping_add(1);
        let multi_byte_table = ptr.wrapping_add(1);
        let mut p = multi_byte_table.wrapping_add(256);
        let glyphs = w(p);
        p = p.wrapping_add(1);
        let glyph_table = if glyphs != 0 {
            let g = p;
            p = p.wrapping_add(256);
            Some(g)
        } else {
            None
        };
        // DBCSRanges: a count, then (when there are lead bytes) the offsets.
        let dbcs_offsets = (w(p) != 0).then(|| p.wrapping_add(1));
        CpTableInfo {
            default_char: w(3),
            uni_default_char: w(4),
            trans_uni_default_char: w(6),
            multi_byte_table,
            glyph_table,
            dbcs_offsets,
            wide_char_table,
            words,
        }
    }

    fn word(&self, i: usize) -> u16 {
        self.words.get(i).copied().unwrap_or(0)
    }

    fn mb(&self, table: usize, b: u8) -> u16 {
        self.word(table.wrapping_add(usize::from(b)))
    }

    /// DBCSOffsets[i] (0 for a code page without lead bytes).
    fn dbcs(&self, i: usize) -> u16 {
        match self.dbcs_offsets {
            Some(base) => self.word(base.wrapping_add(i)),
            None => 0,
        }
    }

    fn wc(&self, ch: u16) -> u16 {
        self.word(self.wide_char_table.wrapping_add(usize::from(ch)))
    }
}

// Wine 12.0-rc1's nls/c_936.nls (sha256 29f6633ee0df301f...), the table Wine's
// get_codepage_table loads for code page 936 (GBK).
// provenance-begin: wine-data nls/c_936.nls (code page 936's table, nls_c936.bin) (LGPL-2.1-or-later)
static C936: &[u8] = include_bytes!("nls_c936.bin");
// provenance-end

/// Code page 936's table.
pub(super) fn cp936() -> &'static CpTableInfo {
    static TABLE: OnceLock<CpTableInfo> = OnceLock::new();
    TABLE.get_or_init(|| CpTableInfo::parse(C936))
}

fn is_private_use_area_char(code: u16) -> bool {
    (0xe000..=0xf8ff).contains(&code)
}

// provenance: wine-port dlls/kernelbase/locale.c check_invalid_chars (LGPL-2.1-or-later)
/// Whether `src` has a byte (or a byte pair) that the table maps to the default character
/// without it being the default character's own bytes, a private-use character, or a lead
/// byte ending the source.
fn check_invalid_chars(info: &CpTableInfo, table: usize, src: &[u8]) -> bool {
    let mut i = 0usize;
    while let Some(&b) = src.get(i) {
        if info.dbcs_offsets.is_some() {
            let off = info.dbcs(usize::from(b));
            if off != 0 {
                let Some(&b2) = src.get(i.wrapping_add(1)) else {
                    return true; // partial char, error
                };
                if info.dbcs(usize::from(off).wrapping_add(usize::from(b2)))
                    == info.uni_default_char
                    && ((u16::from(b) << 8) | u16::from(b2)) != info.trans_uni_default_char
                {
                    return true;
                }
                i = i.wrapping_add(2);
                continue;
            }
        }
        let u = info.mb(table, b);
        if u == info.uni_default_char && u16::from(b) != info.trans_uni_default_char {
            return true;
        }
        if is_private_use_area_char(u) {
            return true;
        }
        i = i.wrapping_add(1);
    }
    false
}

// provenance: wine-port dlls/kernelbase/locale.c mbstowcs_codepage, mbstowcs_dbcs (LGPL-2.1-or-later)
/// MultiByteToWideChar through a double-byte table. Wine: dlls/kernelbase/locale.c
/// mbstowcs_codepage (MB_USEGLYPHCHARS: the glyph table when the code page has one;
/// MB_ERR_INVALID_CHARS: check_invalid_chars first, ERROR_NO_UNICODE_TRANSLATION) and
/// mbstowcs_dbcs: a lead byte and a following nonzero byte are one character; a lead byte at
/// the end or before a 0 is the Unicode default character. (MB_COMPOSITE's decomposition isn't
/// ported: the caller logs it.)
pub(super) fn mbstowcs_dbcs(
    info: &CpTableInfo,
    flags: u32,
    src: &[u8],
    dstlen: usize,
) -> Converted<u16> {
    let table = match info.glyph_table {
        Some(g) if flags & MB_USEGLYPHCHARS != 0 => g,
        _ => info.multi_byte_table,
    };
    if flags & MB_ERR_INVALID_CHARS != 0 && check_invalid_chars(info, table, src) {
        return Converted::err(ERROR_NO_UNICODE_TRANSLATION);
    }
    let pair_follows = |i: usize| src.get(i.wrapping_add(1)).is_some_and(|&b| b != 0);
    if dstlen == 0 {
        let (mut i, mut n) = (0usize, 0usize);
        while let Some(&b) = src.get(i) {
            if info.dbcs(usize::from(b)) != 0 && pair_follows(i) {
                i = i.wrapping_add(1);
            }
            i = i.wrapping_add(1);
            n = n.saturating_add(1);
        }
        return Converted {
            written: Vec::new(),
            result: Ok(count(n)),
        };
    }
    let mut written = Vec::new();
    let mut i = 0usize;
    while let Some(&b) = src.get(i) {
        if written.len() >= dstlen {
            return Converted {
                written,
                result: Err(ERROR_INSUFFICIENT_BUFFER),
            };
        }
        let off = info.dbcs(usize::from(b));
        if off != 0 {
            if pair_follows(i) {
                i = i.wrapping_add(1);
                let b2 = src.get(i).copied().unwrap_or(0);
                written.push(info.dbcs(usize::from(off).wrapping_add(usize::from(b2))));
            } else {
                written.push(info.uni_default_char);
            }
        } else {
            written.push(info.mb(table, b));
        }
        i = i.wrapping_add(1);
    }
    let n = count(written.len());
    Converted {
        written,
        result: Ok(n),
    }
}

// provenance: wine-port dlls/kernelbase/locale.c is_valid_dbcs_mapping (LGPL-2.1-or-later)
/// Whether the table's mapping of `wch` may be used: with WC_NO_BEST_FIT_CHARS, or when it
/// maps to the default character, only a mapping that converts back to `wch`.
fn is_valid_dbcs_mapping(info: &CpTableInfo, flags: u32, wch: u16) -> bool {
    let ch = info.wc(wch);
    if flags & WC_NO_BEST_FIT_CHARS != 0 || ch == info.default_char {
        if ch >> 8 != 0 {
            let off = info.dbcs(usize::from(ch >> 8));
            return info.dbcs(usize::from(off).wrapping_add(usize::from(ch & 0xff))) == wch;
        }
        return info.mb(info.multi_byte_table, ch as u8) == wch;
    }
    true
}

// provenance: wine-port dlls/kernelbase/locale.c wcstombs_dbcs, wcstombs_dbcs_slow (LGPL-2.1-or-later)
/// WideCharToMultiByte through a double-byte table. Wine: dlls/kernelbase/locale.c
/// wcstombs_codepage, wcstombs_dbcs and wcstombs_dbcs_slow (taken when there are flags, a
/// default character or a used-default flag): a character without a valid mapping
/// (is_valid_dbcs_mapping) becomes the default character (two bytes when `defchar` has a second
/// nonzero one; the table's DefaultChar word otherwise) and sets `used`; a two-byte character
/// with one byte of room left isn't written, and the call fails ERROR_INSUFFICIENT_BUFFER with
/// what fitted stored and `used` covering only the characters converted. (WC_COMPOSITECHECK's
/// composition isn't ported: the caller logs it.)
pub(super) fn wcstombs_dbcs(
    info: &CpTableInfo,
    flags: u32,
    src: &[u16],
    dstlen: usize,
    defchar: Option<[u8; 2]>,
    slow: bool,
    used: &mut bool,
) -> Converted<u8> {
    *used = false;
    let defchar = defchar.unwrap_or(info.default_char.to_le_bytes());
    let defchar_value = match defchar {
        [d, 0] => u16::from(d),
        [d0, d1] => (u16::from(d0) << 8) | u16::from(d1),
    };
    let mut written = Vec::new();
    let mut n = 0usize;
    for &wch in src {
        // Wine's loop runs while there is room: a character after the buffer is full isn't
        // looked at (nor its used flag set).
        if dstlen > 0 && written.len() >= dstlen {
            return Converted {
                written,
                result: Err(ERROR_INSUFFICIENT_BUFFER),
            };
        }
        let mut res = info.wc(wch);
        if slow && !is_valid_dbcs_mapping(info, flags, wch) {
            res = defchar_value;
            *used = true;
        }
        let two = res & 0xff00 != 0;
        if dstlen == 0 {
            n = n.saturating_add(if two { 2 } else { 1 });
            continue;
        }
        if two && dstlen.saturating_sub(written.len()) == 1 {
            // do not output a partial char
            return Converted {
                written,
                result: Err(ERROR_INSUFFICIENT_BUFFER),
            };
        }
        if two {
            written.push((res >> 8) as u8);
        }
        written.push(res as u8);
    }
    if dstlen == 0 {
        return Converted {
            written,
            result: Ok(count(n)),
        };
    }
    let n = count(written.len());
    Converted {
        written,
        result: Ok(n),
    }
}
