//! IsDBCSLeadByte/IsDBCSLeadByteEx. The ANSI code page (1252) and the other single-byte ones have
//! no lead bytes; the double-byte ones answer from their lead-byte ranges.

#![allow(non_snake_case)]

use runtime::Context;

use super::{CP_ACP, CP_MACCP, CP_OEMCP, CP_THREAD_ACP, CP_UTF7};

const CP_UTF8: u32 = 65001;

const ERROR_INVALID_PARAMETER: u32 = 87;

/// Wine: dlls/kernelbase/locale.c IsDBCSLeadByte: whether the byte leads a double-byte character
/// in the ANSI code page. Here that is 1252, which has none.
#[win32_derive::dllexport]
pub fn IsDBCSLeadByte(_ctx: &mut Context, _TestChar: u32) -> bool {
    false
}

/// The lead-byte ranges of Windows' double-byte code pages (their CPINFO LeadByte pairs: ABI
/// facts): Shift-JIS 932; GBK 936, Korean 949 and Big5 950; Johab 1361.
pub(super) fn lead_byte_ranges(code_page: u32) -> Option<&'static [(u8, u8)]> {
    Some(match code_page {
        932 => &[(0x81, 0x9f), (0xe0, 0xfc)],
        936 | 949 | 950 => &[(0x81, 0xfe)],
        1361 => &[(0x84, 0xd3), (0xd8, 0xde), (0xe0, 0xf9)],
        _ => return None,
    })
}

/// Wine: dlls/kernelbase/locale.c IsDBCSLeadByteEx (get_codepage_table): the double-byte code
/// pages (CP_THREAD_ACP the thread locale's) answer from their lead-byte ranges; FALSE for the single-byte and UTF code pages; a
/// code page with no table is FALSE with ERROR_INVALID_PARAMETER.
#[win32_derive::dllexport]
pub fn IsDBCSLeadByteEx(ctx: &mut Context, CodePage: u32, TestChar: u32) -> bool {
    // CP_THREAD_ACP: the thread locale's ANSI code page (932 for ja-JP, 936 for zh-CN).
    let CodePage = super::nls::thread_code_page(ctx, CodePage);
    if let Some(ranges) = lead_byte_ranges(CodePage) {
        // (A BYTE in a 4-byte stack slot: its low byte.)
        let b = TestChar as u8;
        return ranges.iter().any(|&(lo, hi)| (lo..=hi).contains(&b));
    }
    match CodePage {
        CP_ACP | CP_OEMCP | CP_MACCP | CP_THREAD_ACP | CP_UTF7 | CP_UTF8 => {}
        // Single-byte code pages Wine has tables for (nls/c_*.nls): no lead bytes.
        37 | 437 | 500 | 708 | 720 | 737 | 775 | 850 | 852 | 855 | 856 | 857 | 860 | 861 | 862
        | 863 | 864 | 865 | 866 | 869 | 874 | 875 | 1006 | 1026 | 1250 | 1251 | 1252 | 1253
        | 1254 | 1255 | 1256 | 1257 | 1258 | 10000 | 10004 | 10005 | 10006 | 10007 | 10010
        | 10017 | 10021 | 10029 | 10079 | 10081 | 10082 | 20127 | 20866 | 20880 | 21866 | 28591
        | 28592 | 28593 | 28594 | 28595 | 28596 | 28597 | 28598 | 28599 | 28600 | 28603 | 28604
        | 28605 | 28606 => {}
        // Double-byte code pages Wine has tables for whose lead bytes winapi doesn't list (Mac
        // Japanese, Chinese and Korean; EUC-JP and EUC-KR).
        10001 | 10002 | 10003 | 10008 | 20932 | 20949 => {
            crate::faked::faked!(
                "kernel32",
                "IsDBCSLeadByteEx: Mac and EUC double-byte code pages answer FALSE (no lead-byte table)"
            );
        }
        _ => super::set_last_error(ERROR_INVALID_PARAMETER),
    }
    false
}
