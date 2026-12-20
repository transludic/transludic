//! msvfw32.dll (Video for Windows): the installable-compressor API and the MCI video window.
//! A browser page has no Video for Windows codecs installed (no drivers32 entries) and winapi
//! has no MCI AVI player, so ICOpen finds no codec, as Wine on a machine without one, and
//! MCIWndCreate makes no window (reported).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

/// ICERR_BADHANDLE (-8).
const ICERR_BADHANDLE: u32 = (-8i32) as u32;

/// ICOpen: no compressor of any type is installed: NULL.
// Wine: dlls/msvfw32/msvideo_main.c ICOpen (fccHandler 0: the first ICInfo entry that opens;
// else a registered driver, then OpenDriver("<type>.<handler>", "drivers32"): none, 0)
#[win32_derive::dllexport]
pub fn ICOpen(_ctx: &mut Context, fccType: u32, fccHandler: u32, wMode: u32) -> u32 {
    crate::faked::faked!(
        "msvfw32",
        "ICOpen: no Video for Windows codec installed (NULL, Wine's answer without one)"
    );
    let fourcc = |v: u32| String::from_utf8_lossy(&v.to_le_bytes()).into_owned();
    log::warn!(
        "ICOpen({:?}, {:?}, {wMode:#x}): no codec installed",
        fourcc(fccType),
        fourcc(fccHandler)
    );
    0
}

/// ICClose: ICERR_BADHANDLE (no compressor is ever open).
// Wine: dlls/msvfw32/msvideo_main.c ICClose (MSVIDEO_GetHicPtr fails: ICERR_BADHANDLE)
#[win32_derive::dllexport]
pub fn ICClose(_ctx: &mut Context, hic: u32) -> u32 {
    let _ = hic;
    ICERR_BADHANDLE
}

/// ICSendMessage: ICERR_BADHANDLE (no compressor is ever open).
// Wine: dlls/msvfw32/msvideo_main.c ICSendMessage (MSVIDEO_GetHicPtr fails: ICERR_BADHANDLE)
#[win32_derive::dllexport]
pub fn ICSendMessage(_ctx: &mut Context, hic: u32, msg: u32, dw1: u32, dw2: u32) -> u32 {
    let _ = (hic, msg, dw1, dw2);
    ICERR_BADHANDLE
}

/// MCIWndCreateA: no MCI video window (winapi has neither the MCIWndClass window nor an MCI
/// AVI device): NULL, reported. Wine creates the window and opens `szFile` in it.
// Wine: dlls/msvfw32/mciwnd.c MCIWndCreateA -> MCIWndCreateW (MCIWndRegisterClass, then
// CreateWindowExW(mciWndClassW, ...) with the file as the create parameter)
#[win32_derive::dllexport]
pub fn MCIWndCreateA(
    ctx: &mut Context,
    hwndParent: u32,
    hInstance: u32,
    dwStyle: u32,
    szFile: u32,
) -> u32 {
    let _ = (hwndParent, hInstance, dwStyle);
    crate::faked::faked!(
        "msvfw32",
        "MCIWndCreate: no MCI video window or AVI player, NULL returned; Wine creates the window"
    );
    let file = if szFile == 0 {
        String::new()
    } else {
        ctx.memory.read_str(szFile)
    };
    log::warn!("MCIWndCreateA({file:?}): no MCI video window, NULL");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No codec opens (Wine's tests/msvfw.c test_OpenCase opens 'vidc'/'cvid', which a machine
    /// without them fails); closing or messaging a handle that isn't open is ICERR_BADHANDLE.
    #[test]
    fn no_codecs() {
        let mut ctx = crate::test_util::context();
        let vidc = u32::from_le_bytes(*b"vidc");
        let cvid = u32::from_le_bytes(*b"cvid");
        assert_eq!(ICOpen(&mut ctx, vidc, cvid, 2), 0);
        assert_eq!(ICOpen(&mut ctx, vidc, 0, 2), 0);
        assert_eq!(ICClose(&mut ctx, 0), ICERR_BADHANDLE);
        assert_eq!(ICClose(&mut ctx, 0x1234), ICERR_BADHANDLE);
        assert_eq!(
            ICSendMessage(&mut ctx, 0x1234, 0x4000, 0, 0),
            ICERR_BADHANDLE
        );
    }

    /// MCIWndCreateA: NULL, with or without a file.
    #[test]
    fn mci_window() {
        let mut ctx = crate::test_util::context();
        crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"intro.avi\0");
        assert_eq!(MCIWndCreateA(&mut ctx, 0, 0, 0, 0x2000), 0);
        assert_eq!(MCIWndCreateA(&mut ctx, 0, 0, 0, 0), 0);
    }
}
