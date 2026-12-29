//! winhttp.dll: refused. The functions DOOM (2016) imports, each with its documented failure and a
//! logged line that says so; nothing here opens a connection (deusex-web plans/WINAPI_TIERS.md: an
//! import asks for the calling convention and an honest refusal until a run needs more).
//!
//! WinHttpOpen makes no session, so no handle a program can pass is one of ours: every function
//! that takes one fails with ERROR_WINHTTP_INCORRECT_HANDLE_TYPE, which Microsoft's page of each
//! lists (WinHttpOpen's lists ERROR_WINHTTP_INTERNAL_ERROR; WinHttpCloseHandle's names no code).

#![allow(non_snake_case, unused_variables, clippy::too_many_arguments)]

// provenance-file: clean (Microsoft's reference pages of the functions)

use runtime::Context;

const ERROR_WINHTTP_INTERNAL_ERROR: u32 = 12004;
const ERROR_WINHTTP_INCORRECT_HANDLE_TYPE: u32 = 12018;

/// WinHttpCheckPlatform: FALSE, this platform has no WinHTTP.
#[win32_derive::dllexport]
pub fn WinHttpCheckPlatform(_ctx: &mut Context) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpCheckPlatform: FALSE, this platform has no WinHTTP (WinHTTP is refused)"
    );
    false
}

/// WinHttpOpen: NULL, no HTTP session is made (ERROR_WINHTTP_INTERNAL_ERROR).
#[win32_derive::dllexport]
pub fn WinHttpOpen(
    _ctx: &mut Context,
    pszAgentW: u32,
    dwAccessType: u32,
    pszProxyW: u32,
    pszProxyBypassW: u32,
    dwFlags: u32,
) -> u32 {
    crate::faked::faked!(
        "winhttp",
        "WinHttpOpen: NULL, no HTTP session is made (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INTERNAL_ERROR);
    0
}

/// WinHttpConnect: NULL, no server is named (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpConnect(
    _ctx: &mut Context,
    hSession: u32,
    pswzServerName: u32,
    nServerPort: u32,
    dwReserved: u32,
) -> u32 {
    crate::faked::faked!(
        "winhttp",
        "WinHttpConnect: NULL, no server is named (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    0
}

/// WinHttpOpenRequest: NULL, no request is made (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpOpenRequest(
    _ctx: &mut Context,
    hConnect: u32,
    pwszVerb: u32,
    pwszObjectName: u32,
    pwszVersion: u32,
    pwszReferrer: u32,
    ppwszAcceptTypes: u32,
    dwFlags: u32,
) -> u32 {
    crate::faked::faked!(
        "winhttp",
        "WinHttpOpenRequest: NULL, no request is made (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    0
}

/// WinHttpSetStatusCallback: WINHTTP_INVALID_STATUS_CALLBACK, no callback is kept (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpSetStatusCallback(
    _ctx: &mut Context,
    hInternet: u32,
    lpfnInternetCallback: u32,
    dwNotificationFlags: u32,
    dwReserved: u32,
) -> i32 {
    crate::faked::faked!(
        "winhttp",
        "WinHttpSetStatusCallback: WINHTTP_INVALID_STATUS_CALLBACK, no callback is kept (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    -1
}

/// WinHttpSetTimeouts: FALSE, no timeouts are kept (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpSetTimeouts(
    _ctx: &mut Context,
    hInternet: u32,
    nResolveTimeout: i32,
    nConnectTimeout: i32,
    nSendTimeout: i32,
    nReceiveTimeout: i32,
) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpSetTimeouts: FALSE, no timeouts are kept (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

/// WinHttpSetOption: FALSE, no option is kept (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpSetOption(
    _ctx: &mut Context,
    hInternet: u32,
    dwOption: u32,
    lpBuffer: u32,
    dwBufferLength: u32,
) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpSetOption: FALSE, no option is kept (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

/// WinHttpAddRequestHeaders: FALSE, no headers are kept (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpAddRequestHeaders(
    _ctx: &mut Context,
    hRequest: u32,
    lpszHeaders: u32,
    dwHeadersLength: u32,
    dwModifiers: u32,
) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpAddRequestHeaders: FALSE, no headers are kept (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

/// WinHttpSendRequest: FALSE, nothing is sent (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpSendRequest(
    _ctx: &mut Context,
    hRequest: u32,
    lpszHeaders: u32,
    dwHeadersLength: u32,
    lpOptional: u32,
    dwOptionalLength: u32,
    dwTotalLength: u32,
    dwContext: u32,
) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpSendRequest: FALSE, nothing is sent (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

/// WinHttpReceiveResponse: FALSE, there is no response (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpReceiveResponse(_ctx: &mut Context, hRequest: u32, lpReserved: u32) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpReceiveResponse: FALSE, there is no response (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

/// WinHttpQueryDataAvailable: FALSE, there is no data (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpQueryDataAvailable(
    _ctx: &mut Context,
    hRequest: u32,
    lpdwNumberOfBytesAvailable: u32,
) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpQueryDataAvailable: FALSE, there is no data (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

/// WinHttpQueryHeaders: FALSE, there are no headers (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpQueryHeaders(
    _ctx: &mut Context,
    hRequest: u32,
    dwInfoLevel: u32,
    pwszName: u32,
    lpBuffer: u32,
    lpdwBufferLength: u32,
    lpdwIndex: u32,
) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpQueryHeaders: FALSE, there are no headers (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

/// WinHttpReadData: FALSE, there is no data (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpReadData(
    _ctx: &mut Context,
    hRequest: u32,
    lpBuffer: u32,
    dwNumberOfBytesToRead: u32,
    lpdwNumberOfBytesRead: u32,
) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpReadData: FALSE, there is no data (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

/// WinHttpWriteData: FALSE, nothing is written (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpWriteData(
    _ctx: &mut Context,
    hRequest: u32,
    lpBuffer: u32,
    dwNumberOfBytesToWrite: u32,
    lpdwNumberOfBytesWritten: u32,
) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpWriteData: FALSE, nothing is written (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

/// WinHttpCloseHandle: FALSE, no handle was ever made (ERROR_WINHTTP_INCORRECT_HANDLE_TYPE).
#[win32_derive::dllexport]
pub fn WinHttpCloseHandle(_ctx: &mut Context, hInternet: u32) -> bool {
    crate::faked::faked!(
        "winhttp",
        "WinHttpCloseHandle: FALSE, no handle was ever made (WinHTTP is refused)"
    );
    crate::kernel32::set_last_error(ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel32::last_error;

    #[test]
    fn each_step_of_a_request_is_refused() {
        let mut ctx = crate::test_util::context_of(1 << 16);
        let ctx = &mut ctx;
        assert!(!WinHttpCheckPlatform(ctx));
        assert_eq!(WinHttpOpen(ctx, 0, 0, 0, 0, 0), 0);
        assert_eq!(last_error(), ERROR_WINHTTP_INTERNAL_ERROR);
        assert_eq!(WinHttpConnect(ctx, 0, 0, 80, 0), 0);
        assert_eq!(last_error(), ERROR_WINHTTP_INCORRECT_HANDLE_TYPE);
        assert_eq!(WinHttpSetStatusCallback(ctx, 0, 0, 0, 0), -1);
        assert!(!WinHttpSendRequest(ctx, 0, 0, 0, 0, 0, 0, 0));
        assert!(!WinHttpCloseHandle(ctx, 0));
    }
}
