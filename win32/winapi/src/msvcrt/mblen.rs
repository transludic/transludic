//! mblen and _mbstrlen: multibyte lengths by the locale's code page (not _setmbcp's). Every
//! locale here has a single-byte code page (__mb_cur_max 1), so a character is one byte.

use runtime::Context;

/// The locale's __mb_cur_max.
fn mb_cur_max(ctx: &mut Context) -> u32 {
    super::data_export(ctx, "__mb_cur_max").map_or(1, |a| ctx.memory.read::<u32>(a))
}

/// ___mb_cur_max_func: the most bytes a character has in the locale (MB_CUR_MAX), for code that
/// can't import the variable: mingw's x64 runtime calls it to print a double.
// provenance: clean Microsoft's documentation (___mb_cur_max_func)
// Wine: 1 in the C locale (Wine 12, x64/tests/run64/mingw_a.c's printf goes through it).
#[win32_derive::dllexport(cdecl)]
pub fn ___mb_cur_max_func(ctx: &mut Context) -> u32 {
    mb_cur_max(ctx)
}

/// A multibyte code page would need its lead bytes here; the locales Theseus has are single-byte.
fn single_byte(ctx: &mut Context, what: &'static str) {
    if mb_cur_max(ctx) != 1 {
        log::warn!("msvcrt {what}: a multibyte locale code page; counting single bytes");
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "mblen/_mbstrlen in a multibyte locale: counted as single bytes (no lead-byte table)"
        );
    }
}

/// mblen: the length of the multibyte character at `s` (at most `size` bytes looked at): 0 for
/// NULL, an empty string or size 0, else 1 in a single-byte code page.
// provenance: wine-informed dlls/msvcrt/mbcs.c mblen _mblen_l
// Wine: dlls/msvcrt/mbcs.c _mblen_l (NULL, *str 0 or size 0: 0; mb_cur_max 1: 1; else 2, or -1
// for a lead byte with size 1). Microsoft's documentation (mblen): 0 for NULL or the null
// character, else the character's length in bytes.
#[win32_derive::dllexport(cdecl)]
pub fn mblen(ctx: &mut Context, s: u32, #[size_t] size: u32) -> i32 {
    if s == 0 || size == 0 || ctx.memory.read::<u8>(s) == 0 {
        return 0;
    }
    single_byte(ctx, "mblen");
    1
}

// Wine: dlls/msvcrt/mbcs.c _mblen_l
#[win32_derive::dllexport(cdecl)]
pub fn _mblen_l(ctx: &mut Context, s: u32, #[size_t] size: u32, _locale: u32) -> i32 {
    mblen(ctx, s, size)
}

/// _mbstrlen: the number of multibyte characters in `s`: strlen in a single-byte code page.
// provenance: wine-informed dlls/msvcrt/mbcs.c _mbstrlen _mbstrlen_l
// Wine: dlls/msvcrt/mbcs.c _mbstrlen_l (mb_cur_max 1: strlen).
#[win32_derive::dllexport(cdecl)]
pub fn _mbstrlen(ctx: &mut Context, s: u32) -> u32 {
    single_byte(ctx, "_mbstrlen");
    u32::try_from(ctx.memory.read_cstr(s).len()).unwrap_or(u32::MAX)
}

// Wine: dlls/msvcrt/mbcs.c _mbstrlen_l
#[win32_derive::dllexport(cdecl)]
pub fn _mbstrlen_l(ctx: &mut Context, s: u32, _locale: u32) -> u32 {
    _mbstrlen(ctx, s)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{A, ctx, put};
    use super::*;

    /// Wine's dlls/msvcrt/tests/string.c test_mbcp (an SBCS locale): mblen of the lead byte of
    /// "\xb0\xb1\xb2 \xb3\xb4 \xb5" is 1, _mbstrlen of "\xb0\xb1\xb2\xb3Q\xb4\xb5" is 7.
    #[test]
    fn mblen_in_a_single_byte_locale() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::mblen_in_a_single_byte_locale"),
            || {
                let mut c = ctx();
                let s = put(&mut c, A, b"\xb0\xb1\xb2 \xb3\xb4 \xb5");
                assert_eq!(___mb_cur_max_func(&mut c), 1);
                assert_eq!(mblen(&mut c, s, 3), 1);
                assert_eq!(mblen(&mut c, s, 0), 0);
                assert_eq!(mblen(&mut c, 0, 3), 0);
                let empty = put(&mut c, A + 64, b"");
                assert_eq!(mblen(&mut c, empty, 3), 0);
                let s2 = put(&mut c, A + 128, b"\xb0\xb1\xb2\xb3Q\xb4\xb5");
                assert_eq!(_mbstrlen(&mut c, s2), 7);
                assert_eq!(_mbstrlen(&mut c, empty), 0);
            },
        );
    }
}
