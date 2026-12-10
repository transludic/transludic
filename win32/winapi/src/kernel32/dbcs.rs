//! IsDBCSLeadByte/IsDBCSLeadByteEx. The code pages winapi has (the ANSI 1252, OEM 437, 850, Mac
//! 10000, UTF-7, UTF-8) are single-byte as Wine treats them, so they have no lead bytes.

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

/// Wine: dlls/kernelbase/locale.c IsDBCSLeadByteEx (get_codepage_table): FALSE for the
/// single-byte and UTF code pages; a code page with no table is FALSE with
/// ERROR_INVALID_PARAMETER.
#[win32_derive::dllexport]
pub fn IsDBCSLeadByteEx(_ctx: &mut Context, CodePage: u32, _TestChar: u32) -> bool {
    match CodePage {
        CP_ACP | CP_OEMCP | CP_MACCP | CP_THREAD_ACP | CP_UTF7 | CP_UTF8 => {}
        // Single-byte code pages Wine has tables for (nls/c_*.nls): no lead bytes.
        37 | 437 | 500 | 708 | 720 | 737 | 775 | 850 | 852 | 855 | 856 | 857 | 860 | 861 | 862 | 863
        | 864 | 865 | 866 | 869 | 874 | 875 | 1006 | 1026 | 1250 | 1251 | 1252 | 1253 | 1254 | 1255
        | 1256 | 1257 | 1258 | 10000 | 10004 | 10005 | 10006 | 10007 | 10010 | 10017 | 10021
        | 10029 | 10079 | 10081 | 10082 | 20127 | 20866 | 20880 | 21866 | 28591 | 28592 | 28593
        | 28594 | 28595 | 28596 | 28597 | 28598 | 28599 | 28600 | 28603 | 28604 | 28605
        | 28606 => {}
        _ => {
            // Wine has tables for the double-byte code pages (932, 936, 949, 950, 1361), with lead
            // bytes. winapi has none (as GetCPInfo).
            crate::faked::faked!(
                "kernel32",
                "IsDBCSLeadByteEx: a double-byte or unknown code page is reported as missing (no lead-byte tables)"
            );
            super::set_last_error(ERROR_INVALID_PARAMETER);
        }
    }
    false
}
