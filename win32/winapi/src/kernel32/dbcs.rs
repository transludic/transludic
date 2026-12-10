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
        CP_ACP | CP_OEMCP | CP_MACCP | CP_THREAD_ACP | CP_UTF7 | CP_UTF8 | 437 | 850 | 1252 | 10000 => {}
        _ => {
            // Wine has tables for the double-byte code pages (932, 936, 949, 950, 1361), with lead
            // bytes. winapi has none (as GetCPInfo).
            crate::faked::faked!(
                "kernel32",
                "IsDBCSLeadByteEx: a code page other than 437, 850, 1252, 10000, UTF-7, UTF-8 is reported as missing"
            );
            super::set_last_error(ERROR_INVALID_PARAMETER);
        }
    }
    false
}
