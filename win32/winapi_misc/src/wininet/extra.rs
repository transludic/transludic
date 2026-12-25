// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// HttpAddRequestHeadersW follows Wine's dlls/wininet/http.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/wininet/http.c:
//   Copyright 1999 Corel Corporation
//   Copyright 2002 CodeWeavers Inc.
//   Copyright 2002 TransGaming Technologies Inc.
//   Copyright 2004 Mike McCormack for CodeWeavers
//   Copyright 2005 Aric Stewart for CodeWeavers
//   Copyright 2006 Robert Shearman for CodeWeavers
//   Copyright 2011 Jacek Caban for CodeWeavers
//   Ulrich Czekalla, David Hammerton
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Wide WinINet session/connection/HTTP/FTP/Gopher/cookie/option exports.
//!
//! Preserves real handle lifecycle (`InternetOpenW` -> `InternetConnectW` -> `HttpOpenRequestW`
//! -> `HttpAddRequestHeadersW` -> `InternetCloseHandle`) and returns honest offline WinINet error
//! codes (`ERROR_INTERNET_NAME_NOT_RESOLVED`, `ERROR_INTERNET_INCORRECT_HANDLE_TYPE`,
//! `ERROR_INTERNET_INCORRECT_HANDLE_STATE`, `ERROR_NO_MORE_ITEMS`) with `faked!` logging for
//! operations that would require a network.
// provenance-default: wine-informed (behaviour from Wine's wininet internet.c, http.c, ftp.c, gopher.c, dialogs.c)

use std::sync::Mutex;

use runtime::Context;

use super::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_INTERNET_INCORRECT_HANDLE_STATE,
    ERROR_INTERNET_INCORRECT_HANDLE_TYPE, ERROR_INTERNET_INVALID_OPTION,
    ERROR_INTERNET_NAME_NOT_RESOLVED, ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER, HandleKind,
    INTERNET_HANDLE_TYPE_CONNECT_HTTP, INTERNET_HANDLE_TYPE_HTTP_REQUEST,
    INTERNET_HANDLE_TYPE_INTERNET, INTERNET_INVALID_STATUS_CALLBACK, INTERNET_OPEN_TYPE_PROXY,
    INTERNET_OPTION_HANDLE_TYPE, INTERNET_OPTION_PROXY, alloc_handle, handles,
};

const ERROR_SUCCESS: u32 = 0;
const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
const ERROR_NO_MORE_ITEMS: u32 = 259;
const ERROR_CANCELLED: u32 = 1223;
const ERROR_INVALID_OPERATION: u32 = 4317;
const ERROR_INTERNET_UNRECOGNIZED_SCHEME: u32 = 12006;
const ERROR_INTERNET_INCORRECT_PASSWORD: u32 = 12014;
const ERROR_INTERNET_SEC_CERT_DATE_INVALID: u32 = 12037;
const ERROR_INTERNET_SEC_CERT_CN_INVALID: u32 = 12038;
const ERROR_INTERNET_HTTP_TO_HTTPS_ON_REDIR: u32 = 12039;
const ERROR_INTERNET_HTTPS_TO_HTTP_ON_REDIR: u32 = 12040;
const ERROR_INTERNET_MIXED_SECURITY: u32 = 12041;
const ERROR_INTERNET_CHG_POST_IS_NON_SECURE: u32 = 12042;
const ERROR_INTERNET_POST_IS_NON_SECURE: u32 = 12043;
const ERROR_INTERNET_CLIENT_AUTH_CERT_NEEDED: u32 = 12044;
const ERROR_INTERNET_INVALID_CA: u32 = 12045;
const ERROR_INTERNET_HTTPS_HTTP_SUBMIT_REDIR: u32 = 12052;
const ERROR_INTERNET_INSERT_CDROM: u32 = 12053;
const ERROR_INTERNET_SEC_CERT_ERRORS: u32 = 12055;
const ERROR_INTERNET_SEC_CERT_REV_FAILED: u32 = 12057;
const ERROR_INTERNET_SEC_CERT_WEAK_SIGNATURE: u32 = 12062;
const ERROR_HTTP_HEADER_NOT_FOUND: u32 = 12150;
const ERROR_HTTP_INVALID_HEADER: u32 = 12153;
const ERROR_HTTP_COOKIE_NEEDS_CONFIRMATION: u32 = 12161;
const ERROR_HTTP_COOKIE_DECLINED: u32 = 12162;
const ERROR_INTERNET_BAD_AUTO_PROXY_SCRIPT: u32 = 12166;
const ERROR_INTERNET_UNABLE_TO_DOWNLOAD_SCRIPT: u32 = 12167;
const ERROR_HTTP_REDIRECT_NEEDS_CONFIRMATION: u32 = 12168;

const INTERNET_SERVICE_FTP: u32 = 1;
const INTERNET_SERVICE_GOPHER: u32 = 2;
const INTERNET_SERVICE_HTTP: u32 = 3;

const FLAGS_ERROR_UI_FILTER_FOR_ERRORS: u32 = 0x01;
const FLAGS_ERROR_UI_FLAGS_NO_UI: u32 = 0x08;
const HTTP_ADDREQ_FLAG_ADD_IF_NEW: u32 = 0x1000_0000;
const HTTP_ADDREQ_FLAG_ADD: u32 = 0x2000_0000;
const HTTP_ADDREQ_FLAG_REPLACE: u32 = 0x8000_0000;
const INVALID_SET_FILE_POINTER: u32 = u32::MAX;

struct CookieEntry {
    domain: String,
    path: String,
    name: String,
    value: String,
    secure: bool,
    /// Seconds since 1970-01-01 UTC after which the cookie is gone; `None` for a session cookie.
    expires: Option<i64>,
}

static COOKIES: Mutex<Vec<CookieEntry>> = Mutex::new(Vec::new());

fn cookies() -> std::sync::MutexGuard<'static, Vec<CookieEntry>> {
    COOKIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Extract `(lowercase_host, dir_path, is_https)` for WinINet cookie matching.
/// Matches Wine `dlls/wininet/cookie.c` `cookie_parse_url`: requires a valid scheme and non-empty
/// host, and discards the webpage suffix after the final `'/'` in the path.
fn parse_cookie_url(url: &str) -> Result<(String, String, bool), u32> {
    let bytes = url.as_bytes();
    let mut colon = None;
    for (idx, &b) in bytes.iter().enumerate() {
        if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-') {
            continue;
        }
        if b == b':' && idx > 0 {
            colon = Some(idx);
        }
        break;
    }
    let Some(colon) = colon else {
        return Err(ERROR_INTERNET_UNRECOGNIZED_SCHEME);
    };
    let scheme = url.get(0..colon).unwrap_or("");
    let is_https = scheme.eq_ignore_ascii_case("https");
    let rest = url.get(colon.saturating_add(1)..).unwrap_or("");
    let Some(after_slashes) = rest.strip_prefix("//") else {
        return Err(ERROR_INVALID_PARAMETER);
    };
    let auth_end = after_slashes
        .find(['/', '?', '#'])
        .unwrap_or(after_slashes.len());
    let auth = after_slashes.get(0..auth_end).unwrap_or("");
    let host_port = auth
        .rfind('@')
        .and_then(|at| auth.get(at.saturating_add(1)..))
        .unwrap_or(auth);
    let host = if host_port.starts_with('[') {
        host_port
            .find(']')
            .and_then(|end| host_port.get(0..end.saturating_add(1)))
            .unwrap_or(host_port)
    } else {
        host_port
            .rfind(':')
            .and_then(|c| host_port.get(0..c))
            .unwrap_or(host_port)
    };
    if host.is_empty() {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let after_auth = after_slashes.get(auth_end..).unwrap_or("");
    let path_end = after_auth.find(['?', '#']).unwrap_or(after_auth.len());
    let raw_path = after_auth.get(0..path_end).unwrap_or("");
    let dir_path = match raw_path.rfind('/') {
        Some(slash) => raw_path
            .get(0..slash.saturating_add(1))
            .unwrap_or("/")
            .to_string(),
        None => "/".to_string(),
    };
    Ok((host.to_ascii_lowercase(), dir_path, is_https))
}

fn host_matches_domain(host: &str, domain: &str) -> bool {
    if host.eq_ignore_ascii_case(domain) {
        return true;
    }
    if host.len() <= domain.len() {
        return false;
    }
    let prefix_len = host.len().saturating_sub(domain.len());
    let dot_pos = prefix_len.saturating_sub(1);
    host.as_bytes().get(dot_pos) == Some(&b'.')
        && host
            .get(prefix_len..)
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(domain))
}

fn is_domain_legal_for_cookie(host: &str, domain: &str) -> bool {
    if domain.is_empty()
        || domain.starts_with('.')
        || domain.ends_with('.')
        || !domain.contains('.')
    {
        return false;
    }
    host_matches_domain(host, domain)
}

fn cookie_path_matches(req_path: &str, cookie_path: &str) -> bool {
    req_path
        .as_bytes()
        .get(..cookie_path.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(cookie_path.as_bytes()))
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// Days since 1970-01-01 for a proleptic Gregorian date (month 1..=12).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 {
        year.saturating_sub(1)
    } else {
        year
    };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = month.saturating_add(9).rem_euclid(12);
    let doy = mp
        .saturating_mul(153)
        .saturating_add(2)
        .div_euclid(5)
        .saturating_add(day)
        .saturating_sub(1);
    let doe = yoe
        .saturating_mul(365)
        .saturating_add(yoe.div_euclid(4))
        .saturating_sub(yoe.div_euclid(100))
        .saturating_add(doy);
    era.saturating_mul(146_097)
        .saturating_add(doe)
        .saturating_sub(719_468)
}

/// Parses the `expires=` date of a cookie into seconds since 1970 (UTC).
///
/// Accepts the three HTTP date forms (RFC 1123 `Fri, 07 Jan 2005 12:06:35 GMT`, RFC 850
/// `Friday, 07-Jan-05 12:06:35 GMT`, asctime `Fri Jan 7 12:06:35 2005`) and the numeric
/// `dd-mm-yyyy` form. A two-digit year 80..=99 is 19xx and 00..=79 is 20xx. Returns `None` for an
/// empty or unparseable date, which is then a session cookie.
// Wine: dlls/wininet/tests/internet.c:1124-1142 test_InternetTimeToSystemTime (accepted forms,
// two-digit year pivot at 80); Microsoft InternetTimeToSystemTime documents the HTTP date forms.
fn parse_cookie_expires(raw: &str) -> Option<i64> {
    let mut time = None;
    let mut month = None;
    let mut nums: Vec<i64> = Vec::new();
    for word in raw.split(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';') {
        if word.is_empty() {
            continue;
        }
        if word.contains(':') {
            if time.is_none() {
                let mut hms = [0i64; 3];
                for (slot, part) in hms.iter_mut().zip(word.split(':')) {
                    let digits = part.bytes().take_while(u8::is_ascii_digit).count();
                    *slot = part.get(..digits)?.parse().ok()?;
                }
                time = Some(hms);
            }
            continue;
        }
        for part in word.split(['-', '/']) {
            if part.is_empty() {
                continue;
            }
            if part.bytes().all(|b| b.is_ascii_digit()) {
                nums.push(part.parse().ok()?);
            } else if let Some(prefix) = part.get(..3) {
                if month.is_none() {
                    month = MONTHS
                        .iter()
                        .position(|m| prefix.eq_ignore_ascii_case(m))
                        .map(|m| (m as i64).saturating_add(1));
                }
            }
        }
    }
    let [day, mon, year] = match (month, nums.as_slice()) {
        (Some(m), &[d, y, ..]) => [d, m, y],
        (None, &[.., d, m, y]) => [d, m, y],
        _ => return None,
    };
    let year = match year {
        0..=79 => year.saturating_add(2000),
        80..=99 => year.saturating_add(1900),
        _ => year,
    };
    if !(1..=12).contains(&mon) || !(1..=31).contains(&day) {
        return None;
    }
    let [h, m, s] = time.unwrap_or([0, 0, 0]);
    days_from_civil(year, mon, day)
        .checked_mul(86_400)?
        .checked_add(
            h.saturating_mul(3600)
                .saturating_add(m.saturating_mul(60))
                .saturating_add(s),
        )
}

/// Seconds since 1970-01-01 UTC now.
fn now_secs() -> i64 {
    (host::wall_clock().0 / 1000.0) as i64
}

fn read_user_u32(ctx: &Context, addr: u32) -> Option<u32> {
    let bytes = crate::guest::user_bytes(&ctx.memory, addr, 4)?;
    match bytes {
        &[a, b, c, d] => Some(u32::from_le_bytes([a, b, c, d])),
        _ => None,
    }
}

fn write_user_u32(ctx: &mut Context, addr: u32, val: u32) -> bool {
    crate::guest::write_user(&mut ctx.memory, addr, &val.to_le_bytes())
}

fn write_user_u16(ctx: &mut Context, addr: u32, val: u16) -> bool {
    crate::guest::write_user(&mut ctx.memory, addr, &val.to_le_bytes())
}

fn read_wstr_lossy(ctx: &Context, ptr: u32, max_chars: usize) -> Option<String> {
    if ptr == 0 {
        return None;
    }
    let mut units = Vec::new();
    for i in 0..max_chars {
        let off = u32::try_from(i.saturating_mul(2)).ok()?;
        let addr = ptr.checked_add(off)?;
        let bytes = crate::guest::user_bytes(&ctx.memory, addr, 2)?;
        let ch = match bytes {
            &[lo, hi] => u16::from_le_bytes([lo, hi]),
            _ => return None,
        };
        if ch == 0 {
            break;
        }
        units.push(ch);
    }
    Some(String::from_utf16_lossy(&units))
}

fn write_wstr(ctx: &mut Context, ptr: u32, s: &str) -> bool {
    let mut bytes = Vec::with_capacity(s.len().saturating_add(1).saturating_mul(2));
    for u in s.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    crate::guest::write_user(&mut ctx.memory, ptr, &bytes)
}

fn handle_kind(h: u32) -> Option<HandleKind> {
    handles().iter().find(|e| e.handle == h).map(|e| e.kind)
}

fn ftp_handle_error(h_connect: u32) -> u32 {
    if h_connect == 0 {
        return ERROR_INVALID_HANDLE;
    }
    match handle_kind(h_connect) {
        Some(_) => ERROR_INTERNET_INCORRECT_HANDLE_TYPE,
        None => ERROR_INVALID_HANDLE,
    }
}

/// InternetOpenW: creates a WinINet session handle (wide variant of InternetOpenA).
// provenance: wine-informed dlls/wininet/internet.c InternetOpenW
// Wine: dlls/wininet/internet.c InternetOpenW (INTERNET_SetLastError(0);
// INTERNET_OPEN_TYPE_PROXY without proxy -> ERROR_INVALID_PARAMETER; returns WH_HINIT handle)
#[win32_derive::dllexport]
pub fn InternetOpenW(
    ctx: &mut Context,
    lpszAgent: u32,
    dwAccessType: u32,
    lpszProxy: u32,
    lpszProxyBypass: u32,
    dwFlags: u32,
) -> u32 {
    let _ = (ctx, lpszAgent, lpszProxyBypass);
    if dwFlags & super::INTERNET_FLAG_ASYNC != 0 {
        crate::faked::faked!(
            kind: "flag",
            "wininet",
            "InternetOpenW: INTERNET_FLAG_ASYNC ignored (offline; no async callbacks)"
        );
    }
    crate::kernel32::set_last_error(0);
    if dwAccessType == INTERNET_OPEN_TYPE_PROXY && lpszProxy == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    alloc_handle(HandleKind::Session, 0)
}

/// InternetConnectW: opens an HTTP connection handle offline; FTP and Gopher fail offline with
/// `ERROR_INTERNET_NAME_NOT_RESOLVED`.
// provenance: wine-informed dlls/wininet/internet.c InternetConnectW
// Wine: dlls/wininet/internet.c InternetConnectW (validates WH_HINIT handle, non-NULL server,
// and dwService; HTTP allocates a connection handle without connecting yet, FTP/Gopher connect)
#[win32_derive::dllexport]
pub fn InternetConnectW(
    ctx: &mut Context,
    hInternet: u32,
    lpszServerName: u32,
    nServerPort: u32,
    lpszUserName: u32,
    lpszPassword: u32,
    dwService: u32,
    dwFlags: u32,
    dwContext: u32,
) -> u32 {
    let _ = (
        ctx,
        nServerPort,
        lpszUserName,
        lpszPassword,
        dwFlags,
        dwContext,
    );
    if lpszServerName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    match handle_kind(hInternet) {
        None => {
            crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
            return 0;
        }
        Some(HandleKind::Session) => {}
        Some(_) => {
            crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
            return 0;
        }
    }
    match dwService {
        INTERNET_SERVICE_HTTP => {
            crate::kernel32::set_last_error(0);
            alloc_handle(HandleKind::ConnectHttp, hInternet)
        }
        INTERNET_SERVICE_FTP | INTERNET_SERVICE_GOPHER => {
            crate::faked::faked!(
                kind: "differs",
                "wininet",
                "InternetConnectW(FTP/Gopher): offline, ERROR_INTERNET_NAME_NOT_RESOLVED"
            );
            crate::kernel32::set_last_error(ERROR_INTERNET_NAME_NOT_RESOLVED);
            0
        }
        _ => {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            0
        }
    }
}

/// InternetOpenUrlW: offline refusal with `ERROR_INTERNET_NAME_NOT_RESOLVED`.
// provenance: wine-informed dlls/wininet/internet.c InternetOpenUrlW
// Wine: dlls/wininet/internet.c InternetOpenUrlW (!lpszUrl -> ERROR_INVALID_PARAMETER;
// non-session handle -> ERROR_INTERNET_INCORRECT_HANDLE_TYPE; offline -> NAME_NOT_RESOLVED)
#[win32_derive::dllexport]
pub fn InternetOpenUrlW(
    ctx: &mut Context,
    hInternet: u32,
    lpszUrl: u32,
    lpszHeaders: u32,
    dwHeadersLength: u32,
    dwFlags: u32,
    dwContext: u32,
) -> u32 {
    let _ = (ctx, lpszHeaders, dwHeadersLength, dwFlags, dwContext);
    if lpszUrl == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if handle_kind(hInternet) != Some(HandleKind::Session) {
        crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
        return 0;
    }
    crate::faked::faked!(
        kind: "differs",
        "wininet",
        "InternetOpenUrlW: offline, ERROR_INTERNET_NAME_NOT_RESOLVED"
    );
    crate::kernel32::set_last_error(ERROR_INTERNET_NAME_NOT_RESOLVED);
    0
}

/// InternetQueryDataAvailable: validates handle and output pointer; no response data exists offline.
// provenance: wine-informed dlls/wininet/internet.c InternetQueryDataAvailable
// Wine: dlls/wininet/internet.c InternetQueryDataAvailable (ERROR_INVALID_HANDLE for unknown,
// ERROR_INTERNET_INCORRECT_HANDLE_TYPE for non-file/request, INCORRECT_HANDLE_STATE if unsent)
#[win32_derive::dllexport]
pub fn InternetQueryDataAvailable(
    ctx: &mut Context,
    hFile: u32,
    lpdwNumberOfBytesAvailable: u32,
    dwFlags: u32,
    dwContext: u32,
) -> bool {
    let _ = (dwFlags, dwContext);
    if lpdwNumberOfBytesAvailable != 0 && !write_user_u32(ctx, lpdwNumberOfBytesAvailable, 0) {
        crate::guest::bad_pointer("InternetQueryDataAvailable", lpdwNumberOfBytesAvailable);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    match handle_kind(hFile) {
        None => crate::kernel32::set_last_error(ERROR_INVALID_HANDLE),
        Some(HandleKind::HttpRequest) => {
            crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_STATE);
        }
        Some(_) => crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE),
    }
    false
}

/// InternetWriteFile: validates buffer/count pointers and handle; fails offline.
// provenance: wine-informed dlls/wininet/internet.c InternetWriteFile
// Wine: dlls/wininet/internet.c InternetWriteFile (!lpBuffer || !lpdwWritten -> INVALID_PARAMETER;
// unknown handle -> INVALID_HANDLE; unsent request -> INCORRECT_HANDLE_STATE)
#[win32_derive::dllexport]
pub fn InternetWriteFile(
    ctx: &mut Context,
    hFile: u32,
    lpBuffer: u32,
    dwNumberOfBytesToWrite: u32,
    lpdwNumberOfBytesWritten: u32,
) -> bool {
    let _ = dwNumberOfBytesToWrite;
    if lpBuffer == 0 || lpdwNumberOfBytesWritten == 0 {
        if lpdwNumberOfBytesWritten != 0 && !write_user_u32(ctx, lpdwNumberOfBytesWritten, 0) {
            crate::guest::bad_pointer("InternetWriteFile", lpdwNumberOfBytesWritten);
        }
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if !write_user_u32(ctx, lpdwNumberOfBytesWritten, 0) {
        crate::guest::bad_pointer("InternetWriteFile", lpdwNumberOfBytesWritten);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    match handle_kind(hFile) {
        None => crate::kernel32::set_last_error(ERROR_INVALID_HANDLE),
        Some(HandleKind::HttpRequest) => {
            crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_STATE);
        }
        Some(_) => crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE),
    }
    false
}

/// InternetErrorDlg: validates hWnd/hRequest and handles dwError cases as Wine does; no
/// interactive dialog is shown.
// provenance: wine-informed dlls/wininet/dialogs.c InternetErrorDlg
// Wine: dlls/wininet/dialogs.c:486-615 InternetErrorDlg (!hWnd && !(dwFlags & NO_UI) ->
// ERROR_INVALID_HANDLE; unknown hRequest -> ERROR_INVALID_HANDLE; non-HTTP-request hRequest ->
// ERROR_SUCCESS; dwError dispatch returns ERROR_CANCELLED for most errors even with NO_UI)
#[win32_derive::dllexport]
pub fn InternetErrorDlg(
    _ctx: &mut Context,
    hWnd: u32,
    hRequest: u32,
    dwError: u32,
    dwFlags: u32,
    lppvData: u32,
) -> u32 {
    let _ = lppvData;
    let no_ui = (dwFlags & FLAGS_ERROR_UI_FLAGS_NO_UI) != 0;
    let filter_errors = (dwFlags & FLAGS_ERROR_UI_FILTER_FOR_ERRORS) != 0;
    if hWnd == 0 && !no_ui {
        return ERROR_INVALID_HANDLE;
    }
    let has_req = if hRequest != 0 {
        match handle_kind(hRequest) {
            None => return ERROR_INVALID_HANDLE,
            Some(HandleKind::HttpRequest) => true,
            Some(_) => return ERROR_SUCCESS,
        }
    } else {
        false
    };

    match dwError {
        ERROR_SUCCESS | ERROR_INTERNET_INCORRECT_PASSWORD => {
            if dwError == ERROR_SUCCESS && !filter_errors {
                return ERROR_SUCCESS;
            }
            if !has_req {
                return ERROR_INVALID_PARAMETER;
            }
            if dwError == ERROR_INTERNET_INCORRECT_PASSWORD {
                crate::faked::faked!(
                    "wininet",
                    "InternetErrorDlg: no auth dialog for ERROR_INTERNET_INCORRECT_PASSWORD"
                );
            }
            ERROR_SUCCESS
        }
        ERROR_INTERNET_CLIENT_AUTH_CERT_NEEDED
        | ERROR_INTERNET_SEC_CERT_ERRORS
        | ERROR_INTERNET_SEC_CERT_CN_INVALID
        | ERROR_INTERNET_SEC_CERT_DATE_INVALID
        | ERROR_INTERNET_INVALID_CA
        | ERROR_INTERNET_SEC_CERT_REV_FAILED
        | ERROR_INTERNET_SEC_CERT_WEAK_SIGNATURE => {
            if dwError == ERROR_INTERNET_CLIENT_AUTH_CERT_NEEDED && !has_req {
                return ERROR_INVALID_PARAMETER;
            }
            if !no_ui {
                crate::faked::faked!(
                    "wininet",
                    "InternetErrorDlg: no UI certificate dialog (returns ERROR_CANCELLED)"
                );
            }
            ERROR_CANCELLED
        }
        ERROR_HTTP_COOKIE_NEEDS_CONFIRMATION => {
            if no_ui {
                return ERROR_HTTP_COOKIE_DECLINED;
            }
            crate::faked::faked!(
                "wininet",
                "InternetErrorDlg: no UI cookie confirmation dialog (returns ERROR_CANCELLED)"
            );
            ERROR_CANCELLED
        }
        ERROR_INTERNET_INSERT_CDROM
        | ERROR_HTTP_REDIRECT_NEEDS_CONFIRMATION
        | ERROR_INTERNET_BAD_AUTO_PROXY_SCRIPT
        | ERROR_INTERNET_UNABLE_TO_DOWNLOAD_SCRIPT
        | ERROR_INTERNET_MIXED_SECURITY
        | ERROR_INTERNET_HTTPS_HTTP_SUBMIT_REDIR => {
            if dwError == ERROR_INTERNET_INSERT_CDROM && !has_req {
                return ERROR_INVALID_PARAMETER;
            }
            if !no_ui {
                crate::faked::faked!(
                    "wininet",
                    "InternetErrorDlg: no UI dialog (returns ERROR_CANCELLED)"
                );
            }
            ERROR_CANCELLED
        }
        ERROR_INTERNET_HTTPS_TO_HTTP_ON_REDIR | ERROR_INTERNET_CHG_POST_IS_NON_SECURE => {
            if no_ui {
                return ERROR_SUCCESS;
            }
            crate::faked::faked!(
                "wininet",
                "InternetErrorDlg: no UI redirect warning dialog (returns ERROR_CANCELLED)"
            );
            ERROR_CANCELLED
        }
        ERROR_INTERNET_HTTP_TO_HTTPS_ON_REDIR | ERROR_INTERNET_POST_IS_NON_SECURE => {
            if !no_ui {
                crate::faked::faked!(
                    "wininet",
                    "InternetErrorDlg: no UI warning dialog (returns ERROR_SUCCESS)"
                );
            }
            ERROR_SUCCESS
        }
        _ => {
            if !filter_errors {
                ERROR_CANCELLED
            } else {
                ERROR_SUCCESS
            }
        }
    }
}

/// InternetSetFilePointer: no seekable network stream exists offline.
// provenance: wine-informed dlls/wininet/internet.c InternetSetFilePointer
// Wine: dlls/wininet/internet.c InternetSetFilePointer (returns INVALID_SET_FILE_POINTER with
// ERROR_INVALID_HANDLE or ERROR_INTERNET_INCORRECT_HANDLE_TYPE)
#[win32_derive::dllexport]
pub fn InternetSetFilePointer(
    _ctx: &mut Context,
    hFile: u32,
    lDistanceToMove: i32,
    pReserved: u32,
    dwMoveMethod: u32,
    dwContext: u32,
) -> u32 {
    let _ = (lDistanceToMove, pReserved, dwMoveMethod, dwContext);
    let err = match handle_kind(hFile) {
        None => ERROR_INVALID_HANDLE,
        Some(HandleKind::HttpRequest) => ERROR_INTERNET_INCORRECT_HANDLE_STATE,
        Some(_) => ERROR_INTERNET_INCORRECT_HANDLE_TYPE,
    };
    crate::kernel32::set_last_error(err);
    INVALID_SET_FILE_POINTER
}

/// InternetFindNextFileW: no FTP/Gopher enumeration handles exist offline.
// provenance: wine-informed dlls/wininet/internet.c InternetFindNextFileW
// Wine: dlls/wininet/internet.c InternetFindNextFileW (!lpvFindData -> INVALID_PARAMETER;
// unknown handle -> INVALID_HANDLE; non-find handle -> INCORRECT_HANDLE_TYPE)
#[win32_derive::dllexport]
pub fn InternetFindNextFileW(_ctx: &mut Context, hFind: u32, lpvFindData: u32) -> bool {
    if lpvFindData == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let err = match handle_kind(hFind) {
        None => ERROR_INVALID_HANDLE,
        Some(_) => ERROR_INTERNET_INCORRECT_HANDLE_TYPE,
    };
    crate::kernel32::set_last_error(err);
    false
}

/// InternetSetCookieW: parses cookie name/value and attributes (`domain`, `path`, `expires`,
/// `secure`, `httponly`) and stores the cookie in the in-memory jar.
// provenance: wine-informed dlls/wininet/cookie.c InternetSetCookieW
// Wine: dlls/wininet/cookie.c:1058-1155 set_cookie (!lpszUrl || !lpszCookieData ->
// INVALID_PARAMETER; bad scheme -> UNRECOGNIZED_SCHEME; illegal domain -> INVALID_PARAMETER;
// httponly without INTERNET_COOKIE_HTTPONLY -> ERROR_INVALID_OPERATION)
#[win32_derive::dllexport]
pub fn InternetSetCookieW(
    ctx: &mut Context,
    lpszUrl: u32,
    lpszCookieName: u32,
    lpszCookieData: u32,
) -> bool {
    if lpszUrl == 0 || lpszCookieData == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(url) = read_wstr_lossy(ctx, lpszUrl, 8192) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let Some(raw_data) = read_wstr_lossy(ctx, lpszCookieData, 8192) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let (host, mut path, _is_https) = match parse_cookie_url(&url) {
        Ok(parsed) => parsed,
        Err(err) => {
            crate::kernel32::set_last_error(err);
            return false;
        }
    };

    let mut parts = raw_data.split(';');
    let main_part = parts.next().unwrap_or("");
    let (name, value) = if lpszCookieName != 0 {
        let Some(n) = read_wstr_lossy(ctx, lpszCookieName, 1024) else {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        };
        (n, main_part.trim().to_string())
    } else if let Some(eq) = main_part.find('=') {
        let n = main_part.get(0..eq).unwrap_or("").trim().to_string();
        let v = main_part
            .get(eq.saturating_add(1)..)
            .unwrap_or("")
            .trim()
            .to_string();
        (n, v)
    } else {
        (main_part.trim().to_string(), String::new())
    };

    let mut domain = host.clone();
    let mut secure = false;
    let mut expires = None;
    let mut delete = false;

    for attr in parts {
        let attr = attr.trim();
        if attr.is_empty() {
            continue;
        }
        let (k, v) = match attr.find('=') {
            Some(eq) => (
                attr.get(0..eq).unwrap_or("").trim(),
                attr.get(eq.saturating_add(1)..).unwrap_or("").trim(),
            ),
            None => (attr, ""),
        };
        if k.eq_ignore_ascii_case("domain") {
            let candidate = v.strip_prefix('.').unwrap_or(v).to_ascii_lowercase();
            if !is_domain_legal_for_cookie(&host, &candidate) {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                return false;
            }
            domain = candidate;
        } else if k.eq_ignore_ascii_case("path") {
            if !v.is_empty() {
                path = v.to_string();
            }
        } else if k.eq_ignore_ascii_case("expires") {
            // An empty or unparseable date makes a session cookie (tests/internet.c:734-741).
            if let Some(at) = parse_cookie_expires(v) {
                if at <= now_secs() {
                    delete = true;
                } else {
                    crate::faked::faked!(
                        "wininet",
                        "InternetSetCookieW: persistent expires attribute stored in memory only (not persisted to disk)"
                    );
                    expires = Some(at);
                }
            }
        } else if k.eq_ignore_ascii_case("httponly") {
            crate::kernel32::set_last_error(ERROR_INVALID_OPERATION);
            return false;
        } else if k.eq_ignore_ascii_case("secure") {
            secure = true;
        }
    }

    let mut jar = cookies();
    // Cookies are the same cookie when domain, path and name agree, names without case.
    let same = |c: &CookieEntry| {
        c.domain.eq_ignore_ascii_case(&domain)
            && c.path.eq_ignore_ascii_case(&path)
            && c.name.eq_ignore_ascii_case(&name)
    };
    if delete {
        jar.retain(|c| !same(c));
        return true;
    }
    if let Some(entry) = jar.iter_mut().find(|c| same(c)) {
        entry.name = name;
        entry.value = value;
        entry.secure = secure;
        entry.expires = expires;
    } else {
        jar.push(CookieEntry {
            domain,
            path,
            name,
            value,
            secure,
            expires,
        });
    }
    true
}

/// InternetGetCookieW: retrieves cookies matching the URL's host, path, and scheme, or
/// `ERROR_NO_MORE_ITEMS`.
// provenance: wine-informed dlls/wininet/cookie.c InternetGetCookieW
// Wine: dlls/wininet/cookie.c:723-775 InternetGetCookieW (!lpszUrl || !lpdwSize ->
// INVALID_PARAMETER; invalid URL -> INVALID_PARAMETER / UNRECOGNIZED_SCHEME;
// no matching cookie -> ERROR_NO_MORE_ITEMS (leaves *lpdwSize untouched); too-small buffer ->
// ERROR_INSUFFICIENT_BUFFER)
#[win32_derive::dllexport]
pub fn InternetGetCookieW(
    ctx: &mut Context,
    lpszUrl: u32,
    lpszCookieName: u32,
    lpszCookieData: u32,
    lpdwSize: u32,
) -> bool {
    let _ = lpszCookieName;
    if lpszUrl == 0 || lpdwSize == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(url) = read_wstr_lossy(ctx, lpszUrl, 8192) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let (host, req_path, is_https) = match parse_cookie_url(&url) {
        Ok(parsed) => parsed,
        Err(err) => {
            crate::kernel32::set_last_error(err);
            return false;
        }
    };
    let joined: String = {
        let mut jar = cookies();
        // A cookie whose date has passed since it was set is gone.
        let now = now_secs();
        jar.retain(|c| c.expires.is_none_or(|at| at > now));
        let mut parts = Vec::new();
        for c in jar.iter() {
            if (!c.secure || is_https)
                && host_matches_domain(&host, &c.domain)
                && cookie_path_matches(&req_path, &c.path)
            {
                if c.value.is_empty() {
                    parts.push(c.name.clone());
                } else {
                    parts.push(format!("{}={}", c.name, c.value));
                }
            }
        }
        parts.join("; ")
    };
    if joined.is_empty() {
        if read_user_u32(ctx, lpdwSize).is_none() {
            crate::guest::bad_pointer("InternetGetCookieW", lpdwSize);
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        crate::kernel32::set_last_error(ERROR_NO_MORE_ITEMS);
        return false;
    }
    let chars_with_nul = joined.encode_utf16().count().saturating_add(1);
    let Ok(need_chars) = u32::try_from(chars_with_nul) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let Ok(need_bytes) = u32::try_from(chars_with_nul.saturating_mul(2)) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    // Wine dlls/wininet/cookie.c:759-771:
    // - NULL lpszCookieData -> write required size in BYTES and return TRUE.
    // - Too-small buffer -> write required size in BYTES, ERROR_INSUFFICIENT_BUFFER, FALSE.
    // - Success -> write WCHAR count (including NUL) and return TRUE.
    if lpszCookieData == 0 {
        if !write_user_u32(ctx, lpdwSize, need_bytes) {
            crate::guest::bad_pointer("InternetGetCookieW", lpdwSize);
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        return true;
    }
    let Some(have) = read_user_u32(ctx, lpdwSize) else {
        crate::guest::bad_pointer("InternetGetCookieW", lpdwSize);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if have < need_chars {
        if !write_user_u32(ctx, lpdwSize, need_bytes) {
            crate::guest::bad_pointer("InternetGetCookieW", lpdwSize);
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    if !write_wstr(ctx, lpszCookieData, &joined) {
        crate::guest::bad_pointer("InternetGetCookieW", lpszCookieData);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if !write_user_u32(ctx, lpdwSize, need_chars) {
        crate::guest::bad_pointer("InternetGetCookieW", lpdwSize);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    true
}

/// InternetGetLastResponseInfoW: reports no extended server error string (0 / empty string).
// provenance: wine-informed dlls/wininet/internet.c InternetGetLastResponseInfoW
// Wine: dlls/wininet/internet.c:1496-1515 InternetGetLastResponseInfoW (when no extended error
// exists, writes 0 to *lpdwError and *lpdwBufferLength and returns TRUE even if lpszBuffer is
// NULL or *lpdwBufferLength is 0)
#[win32_derive::dllexport]
pub fn InternetGetLastResponseInfoW(
    ctx: &mut Context,
    lpdwError: u32,
    lpszBuffer: u32,
    lpdwBufferLength: u32,
) -> bool {
    if lpdwError == 0 || lpdwBufferLength == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(have) = read_user_u32(ctx, lpdwBufferLength) else {
        crate::guest::bad_pointer("InternetGetLastResponseInfoW", lpdwBufferLength);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if !write_user_u32(ctx, lpdwError, 0) {
        crate::guest::bad_pointer("InternetGetLastResponseInfoW", lpdwError);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if !write_user_u32(ctx, lpdwBufferLength, 0) {
        crate::guest::bad_pointer("InternetGetLastResponseInfoW", lpdwBufferLength);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if lpszBuffer != 0 && have > 0 && !write_user_u16(ctx, lpszBuffer, 0) {
        crate::guest::bad_pointer("InternetGetLastResponseInfoW", lpszBuffer);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    true
}

/// InternetQueryOptionW: wide variant of InternetQueryOptionA; answers global proxy and handle type.
// provenance: wine-informed dlls/wininet/internet.c InternetQueryOptionW
// Wine: dlls/wininet/internet.c InternetQueryOptionW (same handle-type and global-proxy rules as
// InternetQueryOptionA)
#[win32_derive::dllexport]
pub fn InternetQueryOptionW(
    ctx: &mut Context,
    hInternet: u32,
    dwOption: u32,
    lpBuffer: u32,
    lpdwBufferLength: u32,
) -> bool {
    if hInternet != 0 {
        let Some(kind) = handle_kind(hInternet) else {
            crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
            return false;
        };
        if lpdwBufferLength == 0 {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        if dwOption != INTERNET_OPTION_HANDLE_TYPE {
            crate::faked::hit_dyn(
                "faked",
                "wininet",
                &format!("InternetQueryOptionW handle option {dwOption} not supported"),
            );
            crate::kernel32::set_last_error(ERROR_INTERNET_INVALID_OPTION);
            return false;
        }
        let Some(have) = read_user_u32(ctx, lpdwBufferLength) else {
            crate::guest::bad_pointer("InternetQueryOptionW", lpdwBufferLength);
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        };
        if have < 4 || lpBuffer == 0 {
            crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
            return false;
        }
        let htype = match kind {
            HandleKind::Session => INTERNET_HANDLE_TYPE_INTERNET,
            HandleKind::ConnectHttp => INTERNET_HANDLE_TYPE_CONNECT_HTTP,
            HandleKind::HttpRequest => INTERNET_HANDLE_TYPE_HTTP_REQUEST,
        };
        if !write_user_u32(ctx, lpBuffer, htype) {
            crate::guest::bad_pointer("InternetQueryOptionW", lpBuffer);
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        if !write_user_u32(ctx, lpdwBufferLength, 4) {
            crate::guest::bad_pointer("InternetQueryOptionW", lpdwBufferLength);
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        return true;
    }
    if dwOption == INTERNET_OPTION_PROXY {
        return super::InternetQueryOptionA(ctx, 0, dwOption, lpBuffer, lpdwBufferLength);
    }
    if lpdwBufferLength == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::faked::hit_dyn(
        "faked",
        "wininet",
        &format!("InternetQueryOptionW global option {dwOption} not supported"),
    );
    crate::kernel32::set_last_error(ERROR_INTERNET_INVALID_OPTION);
    false
}

/// InternetSetOptionExW: validates handle; refuses unsupported options with `ERROR_INTERNET_INVALID_OPTION`.
// provenance: wine-informed dlls/wininet/internet.c InternetSetOptionExW
// Wine: dlls/wininet/internet.c InternetSetOptionExW (unknown handle -> ERROR_INVALID_HANDLE;
// unsupported option -> ERROR_INTERNET_INVALID_OPTION)
#[win32_derive::dllexport]
pub fn InternetSetOptionExW(
    _ctx: &mut Context,
    hInternet: u32,
    dwOption: u32,
    lpBuffer: u32,
    dwBufferLength: u32,
    dwFlags: u32,
) -> bool {
    let _ = (lpBuffer, dwBufferLength, dwFlags);
    if hInternet != 0 && handle_kind(hInternet).is_none() {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    crate::faked::hit_dyn(
        "faked",
        "wininet",
        &format!("InternetSetOptionExW option {dwOption} refused"),
    );
    crate::kernel32::set_last_error(ERROR_INTERNET_INVALID_OPTION);
    false
}

/// InternetSetStatusCallbackW: swaps the status callback on any live WinINet handle.
// provenance: wine-informed dlls/wininet/internet.c InternetSetStatusCallbackW
// Wine: dlls/wininet/internet.c InternetSetStatusCallbackW (unknown handle ->
// INTERNET_INVALID_STATUS_CALLBACK; returns previous callback otherwise)
#[win32_derive::dllexport]
pub fn InternetSetStatusCallbackW(
    _ctx: &mut Context,
    hInternet: u32,
    lpfnInternetCallback: u32,
) -> u32 {
    match handles().iter_mut().find(|e| e.handle == hInternet) {
        Some(entry) => std::mem::replace(&mut entry.callback, lpfnInternetCallback),
        None => INTERNET_INVALID_STATUS_CALLBACK,
    }
}

/// HttpOpenRequestW: creates an HTTP request handle on an HTTP connection handle.
// provenance: wine-informed dlls/wininet/http.c HttpOpenRequestW
// Wine: dlls/wininet/http.c HttpOpenRequestW (unknown or non-WH_HHTTPSESSION handle ->
// ERROR_INTERNET_INCORRECT_HANDLE_TYPE; allocates child WH_HHTTPREQ handle without network I/O)
#[win32_derive::dllexport]
pub fn HttpOpenRequestW(
    _ctx: &mut Context,
    hConnect: u32,
    lpszVerb: u32,
    lpszObjectName: u32,
    lpszVersion: u32,
    lpszReferer: u32,
    lplpszAcceptTypes: u32,
    dwFlags: u32,
    dwContext: u32,
) -> u32 {
    let _ = (
        lpszVerb,
        lpszObjectName,
        lpszVersion,
        lpszReferer,
        lplpszAcceptTypes,
        dwFlags,
        dwContext,
    );
    match handle_kind(hConnect) {
        Some(HandleKind::ConnectHttp) => {
            crate::kernel32::set_last_error(0);
            alloc_handle(HandleKind::HttpRequest, hConnect)
        }
        _ => {
            crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
            0
        }
    }
}

/// HttpAddRequestHeadersW: attaches request headers to an HTTP request handle.
// provenance: wine-port dlls/wininet/http.c HTTP_HttpAddRequestHeadersW, HTTP_InterpretHttpHeader, HTTP_ProcessHeader (LGPL-2.1-or-later)
// Wine: dlls/wininet/http.c:1254-1277 HttpAddRequestHeadersW (NULL headers -> TRUE; unknown or
// non-WH_HHTTPREQ -> ERROR_INTERNET_INCORRECT_HANDLE_TYPE; HTTP_ADDREQ_FLAG_ADD_IF_NEW fails
// with ERROR_HTTP_INVALID_HEADER when header already exists)
#[win32_derive::dllexport]
pub fn HttpAddRequestHeadersW(
    ctx: &mut Context,
    hRequest: u32,
    lpszHeaders: u32,
    dwHeadersLength: u32,
    dwModifiers: u32,
) -> bool {
    if lpszHeaders == 0 {
        return true;
    }
    let handled_mask =
        HTTP_ADDREQ_FLAG_ADD | HTTP_ADDREQ_FLAG_ADD_IF_NEW | HTTP_ADDREQ_FLAG_REPLACE;
    if dwModifiers & !handled_mask != 0 {
        crate::faked::hit_dyn(
            "flag",
            "wininet",
            &format!(
                "HttpAddRequestHeadersW: unhandled dwModifiers {:#x}",
                dwModifiers & !handled_mask
            ),
        );
    }
    let max_chars = if dwHeadersLength == u32::MAX {
        4096
    } else {
        usize::try_from(dwHeadersLength).unwrap_or(4096).min(4096)
    };
    let Some(hdrs) = read_wstr_lossy(ctx, lpszHeaders, max_chars) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let mut guard = handles();
    let Some(entry) = guard
        .iter_mut()
        .find(|e| e.handle == hRequest && e.kind == HandleKind::HttpRequest)
    else {
        drop(guard);
        crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
        return false;
    };

    let mut effective_mod = dwModifiers;
    if effective_mod & HTTP_ADDREQ_FLAG_REPLACE != 0 {
        effective_mod &= !HTTP_ADDREQ_FLAG_ADD;
    }
    let mut res = ERROR_HTTP_INVALID_HEADER;
    for raw_line in hdrs.split(['\r', '\n']) {
        if raw_line.is_empty() {
            res = ERROR_SUCCESS;
            continue;
        }
        let Some((raw_field, raw_val)) = raw_line.split_once(':') else {
            res = ERROR_HTTP_INVALID_HEADER;
            break;
        };
        let field = raw_field.trim();
        let value = raw_val.trim();
        let existing_idx = if effective_mod & HTTP_ADDREQ_FLAG_ADD != 0 {
            None
        } else {
            entry
                .headers
                .iter()
                .position(|(k, _)| k.eq_ignore_ascii_case(field))
        };
        if let Some(idx) = existing_idx {
            if effective_mod & HTTP_ADDREQ_FLAG_ADD_IF_NEW != 0 {
                res = ERROR_HTTP_INVALID_HEADER;
                break;
            }
            if effective_mod & HTTP_ADDREQ_FLAG_REPLACE != 0 {
                entry.headers.remove(idx);
                if !value.is_empty() {
                    entry.headers.push((field.to_string(), value.to_string()));
                }
            } else {
                entry.headers.push((field.to_string(), value.to_string()));
            }
            res = ERROR_SUCCESS;
        } else {
            entry.headers.push((field.to_string(), value.to_string()));
            res = ERROR_SUCCESS;
        }
    }
    drop(guard);
    if res != ERROR_SUCCESS {
        crate::kernel32::set_last_error(res);
        return false;
    }
    true
}

/// HttpSendRequestW: offline refusal on an HTTP request handle (`ERROR_INTERNET_NAME_NOT_RESOLVED`).
// provenance: wine-informed dlls/wininet/http.c HttpSendRequestW
// Wine: dlls/wininet/http.c:5750-5756 HttpSendRequestW (unknown or non-WH_HHTTPREQ ->
// ERROR_INTERNET_INCORRECT_HANDLE_TYPE; offline fails with ERROR_INTERNET_NAME_NOT_RESOLVED)
#[win32_derive::dllexport]
pub fn HttpSendRequestW(
    _ctx: &mut Context,
    hRequest: u32,
    lpszHeaders: u32,
    dwHeadersLength: u32,
    lpOptional: u32,
    dwOptionalLength: u32,
) -> bool {
    let _ = (lpszHeaders, dwHeadersLength, lpOptional, dwOptionalLength);
    if handle_kind(hRequest) != Some(HandleKind::HttpRequest) {
        crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
        return false;
    }
    crate::faked::faked!(
        kind: "differs",
        "wininet",
        "HttpSendRequestW: offline, ERROR_INTERNET_NAME_NOT_RESOLVED"
    );
    crate::kernel32::set_last_error(ERROR_INTERNET_NAME_NOT_RESOLVED);
    false
}

/// HttpSendRequestExW: offline refusal on an HTTP request handle (`ERROR_INTERNET_NAME_NOT_RESOLVED`).
// provenance: wine-informed dlls/wininet/http.c HttpSendRequestExW
// Wine: dlls/wininet/http.c:5657-5663 HttpSendRequestExW (unknown or non-WH_HHTTPREQ ->
// ERROR_INTERNET_INCORRECT_HANDLE_TYPE; offline fails with ERROR_INTERNET_NAME_NOT_RESOLVED)
#[win32_derive::dllexport]
pub fn HttpSendRequestExW(
    _ctx: &mut Context,
    hRequest: u32,
    lpBuffersIn: u32,
    lpBuffersOut: u32,
    dwFlags: u32,
    dwContext: u32,
) -> bool {
    let _ = (lpBuffersIn, lpBuffersOut, dwFlags, dwContext);
    if handle_kind(hRequest) != Some(HandleKind::HttpRequest) {
        crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
        return false;
    }
    crate::faked::faked!(
        kind: "differs",
        "wininet",
        "HttpSendRequestExW: offline, ERROR_INTERNET_NAME_NOT_RESOLVED"
    );
    crate::kernel32::set_last_error(ERROR_INTERNET_NAME_NOT_RESOLVED);
    false
}

/// HttpEndRequestW: fails because no `HttpSendRequestExW` request is in progress offline.
// provenance: wine-informed dlls/wininet/http.c HttpEndRequestW
// Wine: dlls/wininet/http.c:5530-5543 HttpEndRequestW (non-NULL lpBuffersOut ->
// ERROR_INVALID_PARAMETER; unknown or non-WH_HHTTPREQ -> ERROR_INTERNET_INCORRECT_HANDLE_TYPE)
#[win32_derive::dllexport]
pub fn HttpEndRequestW(
    _ctx: &mut Context,
    hRequest: u32,
    lpBuffersOut: u32,
    dwFlags: u32,
    dwContext: u32,
) -> bool {
    let _ = (dwFlags, dwContext);
    if lpBuffersOut != 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if handle_kind(hRequest) != Some(HandleKind::HttpRequest) {
        crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
        return false;
    }
    crate::faked::faked!(
        kind: "differs",
        "wininet",
        "HttpEndRequestW: offline, ERROR_INTERNET_INCORRECT_HANDLE_STATE"
    );
    crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_STATE);
    false
}

/// HttpQueryInfoW: validates HTTP request handle; no response headers exist offline.
// provenance: wine-informed dlls/wininet/http.c HttpQueryInfoW
// Wine: dlls/wininet/http.c HttpQueryInfoW (non-HTTP-request -> INCORRECT_HANDLE_TYPE;
// unsent HTTP request -> ERROR_HTTP_HEADER_NOT_FOUND)
#[win32_derive::dllexport]
pub fn HttpQueryInfoW(
    _ctx: &mut Context,
    hRequest: u32,
    dwInfoLevel: u32,
    lpBuffer: u32,
    lpdwBufferLength: u32,
    lpdwIndex: u32,
) -> bool {
    let _ = (dwInfoLevel, lpBuffer, lpdwBufferLength, lpdwIndex);
    if handle_kind(hRequest) != Some(HandleKind::HttpRequest) {
        crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
        return false;
    }
    crate::kernel32::set_last_error(ERROR_HTTP_HEADER_NOT_FOUND);
    false
}

// --- FTP (offline: no FTP connection handle can be established) ---

/// FtpCommandW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpCommandW
// Wine: dlls/wininet/ftp.c FtpCommandW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpCommandW(
    _ctx: &mut Context,
    hConnect: u32,
    fExpectResponse: u32,
    dwFlags: u32,
    lpszCommand: u32,
    dwContext: u32,
    phFtpCommand: u32,
) -> bool {
    let _ = (
        fExpectResponse,
        dwFlags,
        lpszCommand,
        dwContext,
        phFtpCommand,
    );
    crate::faked::faked!("wininet", "FtpCommandW: offline (no FTP connections)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

/// FtpCreateDirectoryW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpCreateDirectoryW
// Wine: dlls/wininet/ftp.c FtpCreateDirectoryW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpCreateDirectoryW(_ctx: &mut Context, hConnect: u32, lpszDirectory: u32) -> bool {
    let _ = lpszDirectory;
    crate::faked::faked!(
        "wininet",
        "FtpCreateDirectoryW: offline (no FTP connections)"
    );
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

/// FtpDeleteFileW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpDeleteFileW
// Wine: dlls/wininet/ftp.c FtpDeleteFileW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpDeleteFileW(_ctx: &mut Context, hConnect: u32, lpszFileName: u32) -> bool {
    let _ = lpszFileName;
    crate::faked::faked!("wininet", "FtpDeleteFileW: offline (no FTP connections)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

/// FtpFindFirstFileW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpFindFirstFileW
// Wine: dlls/wininet/ftp.c FtpFindFirstFileW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpFindFirstFileW(
    _ctx: &mut Context,
    hConnect: u32,
    lpszSearchFile: u32,
    lpFindFileData: u32,
    dwFlags: u32,
    dwContext: u32,
) -> u32 {
    let _ = (lpszSearchFile, lpFindFileData, dwFlags, dwContext);
    crate::faked::faked!("wininet", "FtpFindFirstFileW: offline (no FTP connections)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    0
}

/// FtpGetCurrentDirectoryW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpGetCurrentDirectoryW
// Wine: dlls/wininet/ftp.c FtpGetCurrentDirectoryW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpGetCurrentDirectoryW(
    _ctx: &mut Context,
    hConnect: u32,
    lpszCurrentDirectory: u32,
    lpdwCurrentDirectory: u32,
) -> bool {
    let _ = (lpszCurrentDirectory, lpdwCurrentDirectory);
    crate::faked::faked!(
        "wininet",
        "FtpGetCurrentDirectoryW: offline (no FTP connections)"
    );
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

/// FtpGetFileW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpGetFileW
// Wine: dlls/wininet/ftp.c FtpGetFileW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpGetFileW(
    _ctx: &mut Context,
    hConnect: u32,
    lpszRemoteFile: u32,
    lpszNewFile: u32,
    fFailIfExists: u32,
    dwFlagsAndAttributes: u32,
    dwFlags: u32,
    dwContext: u32,
) -> bool {
    let _ = (
        lpszRemoteFile,
        lpszNewFile,
        fFailIfExists,
        dwFlagsAndAttributes,
        dwFlags,
        dwContext,
    );
    crate::faked::faked!("wininet", "FtpGetFileW: offline (no FTP connections)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

/// FtpOpenFileW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpOpenFileW
// Wine: dlls/wininet/ftp.c FtpOpenFileW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpOpenFileW(
    _ctx: &mut Context,
    hConnect: u32,
    lpszFileName: u32,
    dwAccess: u32,
    dwFlags: u32,
    dwContext: u32,
) -> u32 {
    let _ = (lpszFileName, dwAccess, dwFlags, dwContext);
    crate::faked::faked!("wininet", "FtpOpenFileW: offline (no FTP connections)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    0
}

/// FtpPutFileW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpPutFileW
// Wine: dlls/wininet/ftp.c FtpPutFileW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpPutFileW(
    _ctx: &mut Context,
    hConnect: u32,
    lpszLocalFile: u32,
    lpszNewRemoteFile: u32,
    dwFlags: u32,
    dwContext: u32,
) -> bool {
    let _ = (lpszLocalFile, lpszNewRemoteFile, dwFlags, dwContext);
    crate::faked::faked!("wininet", "FtpPutFileW: offline (no FTP connections)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

/// FtpRemoveDirectoryW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpRemoveDirectoryW
// Wine: dlls/wininet/ftp.c FtpRemoveDirectoryW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpRemoveDirectoryW(_ctx: &mut Context, hConnect: u32, lpszDirectory: u32) -> bool {
    let _ = lpszDirectory;
    crate::faked::faked!(
        "wininet",
        "FtpRemoveDirectoryW: offline (no FTP connections)"
    );
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

/// FtpRenameFileW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpRenameFileW
// Wine: dlls/wininet/ftp.c FtpRenameFileW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpRenameFileW(_ctx: &mut Context, hConnect: u32, lpszExisting: u32, lpszNew: u32) -> bool {
    let _ = (lpszExisting, lpszNew);
    crate::faked::faked!("wininet", "FtpRenameFileW: offline (no FTP connections)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

/// FtpSetCurrentDirectoryW: offline FTP refusal.
// provenance: wine-informed dlls/wininet/ftp.c FtpSetCurrentDirectoryW
// Wine: dlls/wininet/ftp.c FtpSetCurrentDirectoryW (requires WH_HFTPSESSION handle)
#[win32_derive::dllexport]
pub fn FtpSetCurrentDirectoryW(_ctx: &mut Context, hConnect: u32, lpszDirectory: u32) -> bool {
    let _ = lpszDirectory;
    crate::faked::faked!(
        "wininet",
        "FtpSetCurrentDirectoryW: offline (no FTP connections)"
    );
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

// --- Gopher (offline / unsupported) ---

/// GopherCreateLocatorW: Gopher is unsupported (matches Wine stub returning FALSE).
// provenance: wine-informed dlls/wininet/gopher.c GopherCreateLocatorW
// Wine: dlls/wininet/gopher.c GopherCreateLocatorW (returns FALSE)
#[win32_derive::dllexport]
pub fn GopherCreateLocatorW(
    _ctx: &mut Context,
    lpszHost: u32,
    nServerPort: u32,
    lpszDisplayString: u32,
    lpszSelectorString: u32,
    dwGopherType: u32,
    lpszLocator: u32,
    lpdwBufferLength: u32,
) -> bool {
    let _ = (
        lpszHost,
        nServerPort,
        lpszDisplayString,
        lpszSelectorString,
        dwGopherType,
        lpszLocator,
        lpdwBufferLength,
    );
    crate::faked::faked!("wininet", "GopherCreateLocatorW: Gopher not implemented");
    crate::kernel32::set_last_error(ERROR_CALL_NOT_IMPLEMENTED);
    false
}

/// GopherFindFirstFileW: offline Gopher refusal.
// provenance: wine-informed dlls/wininet/gopher.c GopherFindFirstFileW
// Wine: dlls/wininet/gopher.c GopherFindFirstFileW (returns NULL)
#[win32_derive::dllexport]
pub fn GopherFindFirstFileW(
    _ctx: &mut Context,
    hConnect: u32,
    lpszLocator: u32,
    lpszSearchString: u32,
    lpFindData: u32,
    dwFlags: u32,
    dwContext: u32,
) -> u32 {
    let _ = (
        lpszLocator,
        lpszSearchString,
        lpFindData,
        dwFlags,
        dwContext,
    );
    crate::faked::faked!("wininet", "GopherFindFirstFileW: offline (no Gopher)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    0
}

/// GopherGetAttributeW: offline Gopher refusal.
// provenance: wine-informed dlls/wininet/gopher.c GopherGetAttributeW
// Wine: dlls/wininet/gopher.c GopherGetAttributeW (returns FALSE)
#[win32_derive::dllexport]
pub fn GopherGetAttributeW(
    _ctx: &mut Context,
    hConnect: u32,
    lpszLocator: u32,
    lpszAttributeName: u32,
    lpBuffer: u32,
    dwBufferLength: u32,
    lpdwCharactersReturned: u32,
    lpfnEnumerator: u32,
    dwContext: u32,
) -> bool {
    let _ = (
        lpszLocator,
        lpszAttributeName,
        lpBuffer,
        dwBufferLength,
        lpdwCharactersReturned,
        lpfnEnumerator,
        dwContext,
    );
    crate::faked::faked!("wininet", "GopherGetAttributeW: offline (no Gopher)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    false
}

/// GopherOpenFileW: offline Gopher refusal.
// provenance: wine-informed dlls/wininet/gopher.c GopherOpenFileW
// Wine: dlls/wininet/gopher.c GopherOpenFileW (returns NULL)
#[win32_derive::dllexport]
pub fn GopherOpenFileW(
    _ctx: &mut Context,
    hConnect: u32,
    lpszLocator: u32,
    lpszView: u32,
    dwFlags: u32,
    dwContext: u32,
) -> u32 {
    let _ = (lpszLocator, lpszView, dwFlags, dwContext);
    crate::faked::faked!("wininet", "GopherOpenFileW: offline (no Gopher)");
    crate::kernel32::set_last_error(ftp_handle_error(hConnect));
    0
}
