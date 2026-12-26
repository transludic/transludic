//! WinINet: no internet. Options a program reads to find its way online answer as Wine's do
//! for a machine without a proxy; other global options fail with ERROR_INTERNET_INVALID_OPTION,
//! logged through faked.rs (Wine answers several of them: no silent stubs). InternetOpenA hands
//! out session handles, which answer INTERNET_OPTION_HANDLE_TYPE (other session options are
//! refused, logged); requests on them fail as an offline machine's do. Any other handle is
//! ERROR_INVALID_HANDLE, as Wine's answer for a handle it doesn't know.

use runtime::Context;

mod canon;
mod cookie_date;
mod extra;
pub use extra::*;
mod url;
pub use url::*;
mod url_wine;
pub use url_wine::*;

/// INTERNET_OPTION_PROXY.
pub(super) const INTERNET_OPTION_PROXY: u32 = 38;
/// INTERNET_OPEN_TYPE_DIRECT.
const INTERNET_OPEN_TYPE_DIRECT: u32 = 1;
pub(super) const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
pub(super) const ERROR_INVALID_PARAMETER: u32 = 87;
pub(super) const ERROR_INTERNET_INVALID_OPTION: u32 = 12009;
pub(super) const ERROR_INVALID_HANDLE: u32 = 6;

/// InternetQueryOptionA. With no handle (the process's settings), INTERNET_OPTION_PROXY is
/// INTERNET_PROXY_INFO { INTERNET_OPEN_TYPE_DIRECT, no proxy, no bypass list }: what Wine
/// reports with no proxy configured. Halo asks this when it lists internet games (0x571d37) and
/// uses a proxy only if one is named. A session from InternetOpenA answers
/// INTERNET_OPTION_HANDLE_TYPE (INTERNET_HANDLE_TYPE_INTERNET, 4 bytes; a smaller buffer is
/// ERROR_INSUFFICIENT_BUFFER, the length left alone). Other options and handles: FALSE.
// provenance: wine-informed dlls/wininet/internet.c InternetQueryOptionA (LGPL-2.1-or-later)
// Wine: dlls/wininet/internet.c:3276-3295 InternetQueryOptionA (a handle it doesn't know:
// ERROR_INVALID_HANDLE, checked first; a known one: its vtbl QueryOption),
// APPINFO_QueryOption:1043-1051 (HANDLE_TYPE), query_global_option:2920 (PROXY: no proxy).
#[win32_derive::dllexport]
pub fn InternetQueryOptionA(
    ctx: &mut Context,
    hInternet: u32,
    dwOption: u32,
    lpBuffer: u32,
    lpdwBufferLength: u32,
) -> bool {
    if hInternet != 0 {
        if let Some(kind) = handles()
            .iter()
            .find(|e| e.handle == hInternet)
            .map(|e| e.kind)
        {
            return handle_query_option(ctx, kind, dwOption, lpBuffer, lpdwBufferLength);
        }
        // Not a handle of ours: Wine's get_handle_object finds none.
        log::warn!("InternetQueryOptionA({hInternet:#x}, option {dwOption}): no such handle");
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    if lpdwBufferLength == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if dwOption != INTERNET_OPTION_PROXY {
        log::warn!("InternetQueryOptionA(NULL, option {dwOption}): not supported");
        crate::faked::hit_dyn(
            "faked",
            "wininet",
            &format!("InternetQueryOptionA global option {dwOption} (Wine answers some)"),
        );
        crate::kernel32::set_last_error(ERROR_INTERNET_INVALID_OPTION);
        return false;
    }
    let have = ctx.memory.read::<u32>(lpdwBufferLength);
    ctx.memory.write::<u32>(lpdwBufferLength, 12);
    if lpBuffer == 0 || have < 12 {
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    ctx.memory
        .write::<[u32; 3]>(lpBuffer, [INTERNET_OPEN_TYPE_DIRECT, 0, 0]);
    true
}

/// INTERNET_OPTION_HANDLE_TYPE.
pub(super) const INTERNET_OPTION_HANDLE_TYPE: u32 = 9;
/// INTERNET_HANDLE_TYPE_INTERNET (an InternetOpen session).
pub(super) const INTERNET_HANDLE_TYPE_INTERNET: u32 = 1;
/// INTERNET_HANDLE_TYPE_CONNECT_HTTP (an InternetConnect HTTP handle).
pub(super) const INTERNET_HANDLE_TYPE_CONNECT_HTTP: u32 = 4;
/// INTERNET_HANDLE_TYPE_HTTP_REQUEST (an HttpOpenRequest handle).
pub(super) const INTERNET_HANDLE_TYPE_HTTP_REQUEST: u32 = 13;

/// InternetQueryOptionA on a live handle: INTERNET_OPTION_HANDLE_TYPE; other options are refused
/// with ERROR_INTERNET_INVALID_OPTION and logged (Wine's APPINFO_QueryOption answers the user
/// agent, the session's proxy and the connection options too, then falls back to the global
/// options).
// provenance: wine-informed dlls/wininet/internet.c APPINFO_QueryOption
// Wine: dlls/wininet/internet.c APPINFO_QueryOption:1043-1051 (*size < sizeof(ULONG):
// ERROR_INSUFFICIENT_BUFFER; else *size = 4, INTERNET_HANDLE_TYPE_INTERNET), INET_QueryOption
// -> query_global_option.
fn handle_query_option(
    ctx: &mut Context,
    kind: HandleKind,
    option: u32,
    buffer: u32,
    size: u32,
) -> bool {
    if size == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if option != INTERNET_OPTION_HANDLE_TYPE {
        log::warn!("InternetQueryOptionA(session, option {option}): not supported");
        crate::faked::hit_dyn(
            "faked",
            "wininet",
            &format!("InternetQueryOptionA session option {option} (Wine answers some)"),
        );
        crate::kernel32::set_last_error(ERROR_INTERNET_INVALID_OPTION);
        return false;
    }
    if ctx.memory.read::<u32>(size) < 4 || buffer == 0 {
        // (Wine writes through a NULL buffer here; refused instead.)
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    let htype = match kind {
        HandleKind::Session => INTERNET_HANDLE_TYPE_INTERNET,
        HandleKind::ConnectHttp => INTERNET_HANDLE_TYPE_CONNECT_HTTP,
        HandleKind::HttpRequest => INTERNET_HANDLE_TYPE_HTTP_REQUEST,
    };
    ctx.memory.write::<u32>(size, 4);
    ctx.memory.write::<u32>(buffer, htype);
    true
}

/// INTERNET_FLAG_ASYNC.
pub(super) const INTERNET_FLAG_ASYNC: u32 = 0x1000_0000;

pub(super) const ERROR_INTERNET_NAME_NOT_RESOLVED: u32 = 12007;
pub(super) const ERROR_INTERNET_INCORRECT_HANDLE_TYPE: u32 = 12018;
pub(super) const ERROR_INTERNET_INCORRECT_HANDLE_STATE: u32 = 12019;
pub(super) const INTERNET_OPEN_TYPE_PROXY: u32 = 3;
/// INTERNET_INVALID_STATUS_CALLBACK, ((INTERNET_STATUS_CALLBACK)-1).
pub(super) const INTERNET_INVALID_STATUS_CALLBACK: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HandleKind {
    Session,
    ConnectHttp,
    HttpRequest,
}

pub(super) struct HandleEntry {
    pub(super) handle: u32,
    pub(super) parent: u32,
    pub(super) kind: HandleKind,
    pub(super) callback: u32,
    pub(super) headers: Vec<(String, String)>,
}

/// Open WinINet handles (sessions, HTTP connections, HTTP requests).
static HANDLES: std::sync::Mutex<Vec<HandleEntry>> = std::sync::Mutex::new(Vec::new());
static NEXT_SESSION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(super) fn handles() -> std::sync::MutexGuard<'static, Vec<HandleEntry>> {
    HANDLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(super) fn alloc_handle(kind: HandleKind, parent: u32) -> u32 {
    let n = NEXT_SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let h = 0x00cc_0004u32.wrapping_add(n.wrapping_mul(4));
    handles().push(HandleEntry {
        handle: h,
        parent,
        kind,
        callback: 0,
        headers: Vec::new(),
    });
    h
}

/// InternetOpenA: a session handle (nothing is contacted, on Windows either).
/// INTERNET_OPEN_TYPE_PROXY without a proxy name: NULL, ERROR_INVALID_PARAMETER. Last error 0
/// on success. dwFlags are ignored, logged: with INTERNET_FLAG_ASYNC, Wine's requests return
/// ERROR_IO_PENDING and complete through the status callback; here they fail at once
/// (offline) and no callback is made. INTERNET_FLAG_OFFLINE changes nothing (nothing is
/// online).
// provenance: wine-informed dlls/wininet/internet.c InternetOpenA
// Wine: dlls/wininet/internet.c InternetOpenA -> InternetOpenW (INTERNET_SetLastError(0);
// INTERNET_OPEN_TYPE_PROXY && !lpszProxy: ERROR_INVALID_PARAMETER; then a WH_HINIT object
// keeping dwFlags; INTERNET_FLAG_ASYNC: res_to_le / INTERNET_AsyncCall)
#[win32_derive::dllexport]
pub fn InternetOpenA(
    _ctx: &mut Context,
    lpszAgent: u32,
    dwAccessType: u32,
    lpszProxy: u32,
    lpszProxyBypass: u32,
    dwFlags: u32,
) -> u32 {
    let _ = (lpszAgent, lpszProxyBypass);
    if dwFlags & INTERNET_FLAG_ASYNC != 0 {
        crate::faked::faked!(
            kind: "flag",
            "wininet",
            "InternetOpenA: INTERNET_FLAG_ASYNC ignored (requests fail at once, offline; no status callback)"
        );
    }
    if dwFlags & !INTERNET_FLAG_ASYNC != 0 {
        log::warn!("InternetOpenA: dwFlags {dwFlags:#x} ignored");
        crate::faked::faked!(
            kind: "flag",
            "wininet",
            "InternetOpenA: dwFlags other than INTERNET_FLAG_ASYNC ignored"
        );
    }
    crate::kernel32::set_last_error(0);
    if dwAccessType == INTERNET_OPEN_TYPE_PROXY && lpszProxy == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    alloc_handle(HandleKind::Session, 0)
}

/// InternetCloseHandle: closes an open handle and recursively invalidates all child connections
/// and requests opened from it (TRUE); anything else is FALSE with ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/wininet/internet.c InternetCloseHandle, invalidate_handle
// Wine: dlls/wininet/internet.c InternetCloseHandle (get_handle_object fails:
// ERROR_INVALID_HANDLE; invalidate_handle recursively invalidates info->children)
#[win32_derive::dllexport]
pub fn InternetCloseHandle(_ctx: &mut Context, hInternet: u32) -> bool {
    let mut s = handles();
    if !s.iter().any(|e| e.handle == hInternet) {
        drop(s);
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let mut closing = vec![hInternet];
    loop {
        let before = closing.len();
        for e in s.iter() {
            if e.parent != 0 && closing.contains(&e.parent) && !closing.contains(&e.handle) {
                closing.push(e.handle);
            }
        }
        if closing.len() == before {
            break;
        }
    }
    s.retain(|e| !closing.contains(&e.handle));
    true
}

/// InternetSetStatusCallback(A): the handle's previous callback (NULL at first);
/// INTERNET_INVALID_STATUS_CALLBACK for a handle that isn't one. No status is ever reported
/// (nothing is ever contacted).
// provenance: wine-informed dlls/wininet/internet.c InternetSetStatusCallbackA
// Wine: dlls/wininet/internet.c InternetSetStatusCallbackA (get_handle_object fails:
// INTERNET_INVALID_STATUS_CALLBACK; set_status_callback returns the old one)
#[win32_derive::dllexport]
pub fn InternetSetStatusCallback(
    _ctx: &mut Context,
    hInternet: u32,
    lpfnInternetCallback: u32,
) -> u32 {
    match handles().iter_mut().find(|e| e.handle == hInternet) {
        Some(entry) => std::mem::replace(&mut entry.callback, lpfnInternetCallback),
        None => INTERNET_INVALID_STATUS_CALLBACK,
    }
}

/// InternetOpenUrlA: there is no network, so no name resolves: NULL with
/// ERROR_INTERNET_NAME_NOT_RESOLVED, what Windows answers offline (Wine's tests accept it in
/// place of a connection). NULL URL: ERROR_INVALID_PARAMETER; a handle that isn't a session:
/// ERROR_INTERNET_INCORRECT_HANDLE_TYPE.
// provenance: wine-informed dlls/wininet/internet.c InternetOpenUrlA
// Wine: dlls/wininet/internet.c InternetOpenUrlA -> InternetOpenUrlW (!lpszUrl:
// ERROR_INVALID_PARAMETER; not WH_HINIT: ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
// tests/http.c InternetOpenUrlA_test (offline: NULL, ERROR_INTERNET_NAME_NOT_RESOLVED)
#[win32_derive::dllexport]
pub fn InternetOpenUrlA(
    ctx: &mut Context,
    hInternet: u32,
    lpszUrl: u32,
    lpszHeaders: u32,
    dwHeadersLength: u32,
    dwFlags: u32,
    dwContext: u32,
) -> u32 {
    let _ = (lpszHeaders, dwHeadersLength, dwFlags, dwContext);
    if lpszUrl == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if !handles()
        .iter()
        .any(|e| e.handle == hInternet && e.kind == HandleKind::Session)
    {
        crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
        return 0;
    }
    crate::faked::faked!(
        kind: "differs",
        "wininet",
        "InternetOpenUrlA: offline, ERROR_INTERNET_NAME_NOT_RESOLVED (no network is reached)"
    );
    log::warn!(
        "InternetOpenUrlA({:?}): offline, ERROR_INTERNET_NAME_NOT_RESOLVED",
        ctx.memory.read_str(lpszUrl)
    );
    crate::kernel32::set_last_error(ERROR_INTERNET_NAME_NOT_RESOLVED);
    0
}

/// InternetReadFile: NULL buffer or count: FALSE, ERROR_INVALID_PARAMETER (the count zeroed
/// when given); an unsent HTTP request fails with ERROR_INTERNET_INCORRECT_HANDLE_STATE; a
/// session or connection handle can't be read (ERROR_INTERNET_INCORRECT_HANDLE_TYPE); unknown
/// handles fail with ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/wininet/internet.c InternetReadFile, http.c HTTPREQ_ReadFile
// Wine: dlls/wininet/internet.c InternetReadFile (!lpBuffer || !pdwNumOfBytesRead:
// ERROR_INVALID_PARAMETER, *pdwNumOfBytesRead = 0; get_handle_object fails:
// ERROR_INVALID_HANDLE); tests/http.c:884 (HTTP request not in readable state ->
// ERROR_INTERNET_INCORRECT_HANDLE_STATE); session/connect has no ReadFile vtable entry ->
// ERROR_INTERNET_INCORRECT_HANDLE_TYPE
#[win32_derive::dllexport]
pub fn InternetReadFile(
    ctx: &mut Context,
    hFile: u32,
    lpBuffer: u32,
    dwNumberOfBytesToRead: u32,
    lpdwNumberOfBytesRead: u32,
) -> bool {
    let _ = dwNumberOfBytesToRead;
    if lpBuffer == 0 || lpdwNumberOfBytesRead == 0 {
        if lpdwNumberOfBytesRead != 0 {
            crate::guest::write_bytes(&mut ctx.memory, lpdwNumberOfBytesRead, &0u32.to_le_bytes());
        }
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let kind = handles().iter().find(|e| e.handle == hFile).map(|e| e.kind);
    let err = match kind {
        None => ERROR_INVALID_HANDLE,
        Some(HandleKind::HttpRequest) => {
            crate::guest::write_user(&mut ctx.memory, lpdwNumberOfBytesRead, &0u32.to_le_bytes());
            ERROR_INTERNET_INCORRECT_HANDLE_STATE
        }
        Some(_) => ERROR_INTERNET_INCORRECT_HANDLE_TYPE,
    };
    crate::kernel32::set_last_error(err);
    false
}

/// HttpQueryInfoA: no HTTP request handle exists here (none can be opened offline): FALSE,
/// ERROR_INTERNET_INCORRECT_HANDLE_TYPE for any handle.
// Wine: dlls/wininet/http.c HttpQueryInfoA -> HttpQueryInfoW (get_handle_object NULL or not
// WH_HHTTPREQ: ERROR_INTERNET_INCORRECT_HANDLE_TYPE)
#[win32_derive::dllexport]
pub fn HttpQueryInfoA(
    _ctx: &mut Context,
    hRequest: u32,
    dwInfoLevel: u32,
    lpBuffer: u32,
    lpdwBufferLength: u32,
    lpdwIndex: u32,
) -> bool {
    let _ = (hRequest, dwInfoLevel, lpBuffer, lpdwBufferLength, lpdwIndex);
    crate::kernel32::set_last_error(ERROR_INTERNET_INCORRECT_HANDLE_TYPE);
    false
}

#[cfg(test)]
#[path = "wininet_offline_tests.rs"]
mod wininet_offline_tests;

#[cfg(test)]
#[path = "wininet/tests_canon.rs"]
mod tests_canon;

#[cfg(test)]
#[path = "wininet/tests_canon_probe.rs"]
mod tests_canon_probe;

#[cfg(test)]
#[path = "wininet/tests_cookie_dates.rs"]
mod tests_cookie_dates;

#[cfg(test)]
#[path = "wininet/tests_cookies.rs"]
mod tests_cookies;
#[cfg(test)]
#[path = "wininet/tests_extra.rs"]
mod tests_extra;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::context;

    #[test]
    fn proxy_is_direct() {
        let mut ctx = context();
        let (buf, len) = (0x2000, 0x3000);
        ctx.memory.write::<[u32; 3]>(buf, [9, 9, 9]);
        ctx.memory.write::<u32>(len, 0x3ff);
        assert!(InternetQueryOptionA(
            &mut ctx,
            0,
            INTERNET_OPTION_PROXY,
            buf,
            len
        ));
        assert_eq!(ctx.memory.read::<u32>(len), 12);
        assert_eq!(
            ctx.memory.read::<[u32; 3]>(buf),
            [INTERNET_OPEN_TYPE_DIRECT, 0, 0]
        );
        // Too small a buffer: FALSE, with the size needed.
        ctx.memory.write::<u32>(len, 4);
        assert!(!InternetQueryOptionA(
            &mut ctx,
            0,
            INTERNET_OPTION_PROXY,
            buf,
            len
        ));
        assert_eq!(ctx.memory.read::<u32>(len), 12);
        // provenance: clean (Wine 12.0-rc1 run, deusex-web tools/wine_oracle/wininet_oracle.c)
        // The boundary (Wine 12.0-rc1: deusex-web tools/wine_oracle/wininet_oracle.c): exactly
        // 12 bytes is TRUE; 11, or no buffer, FALSE with ERROR_INSUFFICIENT_BUFFER and 12.
        // Found by: mutation (have < 12 -> <= survived).
        for (have, buffer, ok) in [(12, buf, true), (11, buf, false), (0, 0, false)] {
            ctx.memory.write::<u32>(len, have);
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(
                InternetQueryOptionA(&mut ctx, 0, INTERNET_OPTION_PROXY, buffer, len),
                ok,
                "{have} bytes"
            );
            assert_eq!(ctx.memory.read::<u32>(len), 12);
            if !ok {
                assert_eq!(crate::kernel32::last_error(), ERROR_INSUFFICIENT_BUFFER);
            }
        }
        // Another option or a handle: FALSE, logged (faked.rs).
        ctx.memory.write::<u32>(len, 0x3ff);
        assert!(!InternetQueryOptionA(&mut ctx, 0, 50, buf, len));
        assert_eq!(crate::kernel32::last_error(), ERROR_INTERNET_INVALID_OPTION);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(kind, area, what, _)| *kind == "faked"
                    && *area == "wininet"
                    && what.contains("option 50")),
            "the refusal is in the faked registry"
        );
        // A handle (none of ours exists): Wine's ERROR_INVALID_HANDLE (internet.c:3279-3292),
        // before the length check.
        assert!(!InternetQueryOptionA(
            &mut ctx,
            0xcc,
            INTERNET_OPTION_PROXY,
            buf,
            len
        ));
        assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);
        assert!(!InternetQueryOptionA(&mut ctx, 0xcc, 50, buf, 0));
        assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);
        assert!(!InternetQueryOptionA(
            &mut ctx,
            0,
            INTERNET_OPTION_PROXY,
            buf,
            0
        ));
    }
}
