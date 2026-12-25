//! uxtheme.dll: no visual styles.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

const S_OK: u32 = 0;
const E_POINTER: u32 = 0x8000_4003;
const E_HANDLE: u32 = 0x8007_0006;
const E_PROP_ID_UNSUPPORTED: u32 = 0x8007_0490;

/// IsThemeActive: no theme is loaded, so FALSE, with the last error ERROR_SUCCESS as Wine sets
/// it.
// Wine: dlls/uxtheme/system.c IsThemeActive (bThemeActive: FALSE without a theme)
#[win32_derive::dllexport]
pub fn IsThemeActive(_ctx: &mut Context) -> bool {
    crate::kernel32::set_last_error(0);
    false
}

/// IsAppThemed: classic non-themed mode, FALSE with ERROR_SUCCESS.
// provenance: wine-informed dlls/uxtheme/system.c IsAppThemed
// Wine: dlls/uxtheme/system.c IsAppThemed (delegates to IsThemeActive)
#[win32_derive::dllexport]
pub fn IsAppThemed(ctx: &mut Context) -> bool {
    IsThemeActive(ctx)
}

/// OpenThemeData: no visual styles are active, so returns NULL (0).
// provenance: wine-informed dlls/uxtheme/system.c OpenThemeData
// Wine: dlls/uxtheme/system.c OpenThemeData (open_theme_data: NULL when no theme is active)
#[win32_derive::dllexport]
pub fn OpenThemeData(_ctx: &mut Context, hwnd: u32, pszClassList: u32) -> u32 {
    let _ = hwnd;
    if pszClassList == 0 {
        crate::kernel32::set_last_error(E_POINTER);
        return 0;
    }
    crate::kernel32::set_last_error(E_PROP_ID_UNSUPPORTED);
    0
}

/// CloseThemeData: no theme handles are opened here; NULL or INVALID_HANDLE_VALUE is E_HANDLE,
/// and any unknown handle is E_HANDLE.
// provenance: wine-informed dlls/uxtheme/system.c CloseThemeData
// Wine: dlls/uxtheme/system.c CloseThemeData (!hTheme || INVALID_HANDLE_VALUE -> E_HANDLE)
#[win32_derive::dllexport]
pub fn CloseThemeData(_ctx: &mut Context, hTheme: u32) -> u32 {
    if hTheme == 0 || hTheme == u32::MAX {
        return E_HANDLE;
    }
    crate::faked::faked!(
        "uxtheme",
        "CloseThemeData: E_HANDLE (no theme handles are created)"
    );
    E_HANDLE
}

/// DrawThemeBackground: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c DrawThemeBackground
// Wine: dlls/uxtheme/draw.c DrawThemeBackground -> DrawThemeBackgroundEx (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn DrawThemeBackground(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    pRect: u32,
    pClipRect: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, pRect, pClipRect);
    if hTheme == 0 {
        return E_HANDLE;
    }
    crate::faked::faked!(
        "uxtheme",
        "DrawThemeBackground: E_HANDLE (no visual styles)"
    );
    E_HANDLE
}

/// SetWindowTheme: E_HANDLE for NULL hwnd, else S_OK (classic non-themed mode ignores theme
/// overrides).
// provenance: wine-informed dlls/uxtheme/system.c SetWindowTheme
// Wine: dlls/uxtheme/system.c SetWindowTheme (!hwnd -> E_HANDLE; else S_OK)
#[win32_derive::dllexport]
pub fn SetWindowTheme(_ctx: &mut Context, hwnd: u32, pszSubAppName: u32, pszSubIdList: u32) -> u32 {
    let _ = (pszSubAppName, pszSubIdList);
    if hwnd == 0 {
        return E_HANDLE;
    }
    crate::faked::faked!(
        "uxtheme",
        "SetWindowTheme: S_OK without setting window theme properties (classic non-themed mode)"
    );
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IsThemeActive / IsAppThemed: FALSE and ERROR_SUCCESS (user32/tests/class.c test_uxtheme loads it).
    #[test]
    fn no_theme() {
        let mut ctx = crate::test_util::context();
        crate::kernel32::set_last_error(5);
        assert!(!IsThemeActive(&mut ctx));
        assert_eq!(crate::kernel32::last_error(), 0);
        crate::kernel32::set_last_error(9);
        assert!(!IsAppThemed(&mut ctx));
        assert_eq!(crate::kernel32::last_error(), 0);
    }

    #[test]
    fn open_close_draw_set_window_theme() {
        let mut ctx = crate::test_util::context();
        assert_eq!(OpenThemeData(&mut ctx, 0x100, 0), 0);
        assert_eq!(crate::kernel32::last_error(), E_POINTER);
        assert_eq!(OpenThemeData(&mut ctx, 0x100, 0x2000), 0);
        assert_eq!(crate::kernel32::last_error(), E_PROP_ID_UNSUPPORTED);
        assert_eq!(CloseThemeData(&mut ctx, 0), E_HANDLE);
        assert_eq!(CloseThemeData(&mut ctx, u32::MAX), E_HANDLE);
        assert_eq!(CloseThemeData(&mut ctx, 0x1234), E_HANDLE);
        assert_eq!(
            DrawThemeBackground(&mut ctx, 0, 0x10, 1, 1, 0x2000, 0),
            E_HANDLE
        );
        assert_eq!(
            DrawThemeBackground(&mut ctx, 0x1234, 0x10, 1, 1, 0x2000, 0),
            E_HANDLE
        );
        assert_eq!(SetWindowTheme(&mut ctx, 0, 0, 0), E_HANDLE);
        assert_eq!(SetWindowTheme(&mut ctx, 0x100, 0, 0), S_OK);
    }
}
