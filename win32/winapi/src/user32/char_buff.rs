//! CharLowerBuffA (Crysis imports it): a counted ANSI buffer lowercased in place, NULs included.
// provenance-default: wine-informed (dlls/kernelbase/string.c CharLowerBuffA: through CP_ACP and
// the Unicode case map, which super::legacy::ansi_case does per byte)

use runtime::Context;

/// CharLowerBuffA: lowercases the `cchLength` bytes at `lpsz` (stopping at no NUL) and returns
/// how many it converted: `cchLength`, as cp1252 converts byte for byte; a NULL buffer is 0.
/// Wine's buffer running into unmapped memory faults; here it changes nothing and returns 0,
/// reported.
// Wine: dlls/kernelbase/string.c CharLowerBuffA (NULL -> 0; MultiByteToWideChar(CP_ACP, len),
// CharLowerBuffW, WideCharToMultiByte back: its count)
#[win32_derive::dllexport]
pub fn CharLowerBuffA(ctx: &mut Context, lpsz: u32, cchLength: u32) -> u32 {
    if lpsz == 0 {
        return 0;
    }
    let Some(bytes) = crate::guest::user_bytes_mut(&mut ctx.memory, lpsz, cchLength as usize)
    else {
        crate::guest::bad_pointer("CharLowerBuffA", lpsz);
        return 0;
    };
    for b in bytes.iter_mut() {
        *b = super::legacy::ansi_case(*b, true);
    }
    cchLength
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Microsoft's CharLowerBuffA docs: CharLowerBuff("Acme of Operating Systems", 10) returns 10
    /// and converts those 10 characters only; every character in cchLength is examined, NULs
    /// included. Wine: a NULL buffer returns 0 (its "YES" note: Windows does), and cp1252's
    /// accented capitals lower as CharLowerA lowers them (0xC0 -> 0xE0, 0xDE -> 0xFE).
    #[test]
    fn char_lower_buff_a_counts_and_converts() {
        let mut ctx = crate::test_util::context();
        let at = 0x2000;
        crate::guest::write_bytes(&mut ctx.memory, at, b"Acme of Operating Systems\0");
        assert_eq!(CharLowerBuffA(&mut ctx, at, 10), 10);
        assert_eq!(
            ctx.memory.read::<[u8; 26]>(at),
            *b"acme of operating Systems\0"
        );
        crate::guest::write_bytes(&mut ctx.memory, at, b"AB\0CD\xC0\xDE\xD7Z");
        assert_eq!(CharLowerBuffA(&mut ctx, at, 8), 8);
        // 0xD7 (multiplication sign) has no case; the 'Z' past cchLength stays.
        assert_eq!(ctx.memory.read::<[u8; 9]>(at), *b"ab\0cd\xE0\xFE\xD7Z");
        assert_eq!(CharLowerBuffA(&mut ctx, at, 0), 0);
        assert_eq!(CharLowerBuffA(&mut ctx, 0, 5), 0);
    }
}
