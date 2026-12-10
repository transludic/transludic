//! WinINet: no internet. Options a program reads to find its way online answer as Wine's do
//! for a machine without a proxy; other global options fail with ERROR_INTERNET_INVALID_OPTION,
//! logged through faked.rs (Wine answers several of them: no silent stubs). No
//! internet handle is ever handed out, so any handle is ERROR_INVALID_HANDLE, as Wine's answer
//! for a handle it doesn't know.

use runtime::Context;

/// INTERNET_OPTION_PROXY.
const INTERNET_OPTION_PROXY: u32 = 38;
/// INTERNET_OPEN_TYPE_DIRECT.
const INTERNET_OPEN_TYPE_DIRECT: u32 = 1;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INTERNET_INVALID_OPTION: u32 = 12009;
const ERROR_INVALID_HANDLE: u32 = 6;

/// InternetQueryOptionA. With no handle (the process's settings), INTERNET_OPTION_PROXY is
/// INTERNET_PROXY_INFO { INTERNET_OPEN_TYPE_DIRECT, no proxy, no bypass list }: what Wine
/// reports with no proxy configured. Halo asks this when it lists internet games (0x571d37) and
/// uses a proxy only if one is named. Other options and handles: FALSE.
// provenance: wine-informed dlls/wininet/internet.c InternetQueryOptionA (LGPL-2.1-or-later)
// Wine: dlls/wininet/internet.c:3276-3295 InternetQueryOptionA (a handle it doesn't know:
// ERROR_INVALID_HANDLE, checked first), query_global_option:2920 (PROXY: no proxy).
#[win32_derive::dllexport]
pub fn InternetQueryOptionA(
    ctx: &mut Context,
    hInternet: u32,
    dwOption: u32,
    lpBuffer: u32,
    lpdwBufferLength: u32,
) -> bool {
    if hInternet != 0 {
        // No handle of ours exists (InternetOpen isn't implemented): Wine's get_handle_object
        // finds none.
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
