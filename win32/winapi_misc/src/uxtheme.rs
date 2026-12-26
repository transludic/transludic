//! uxtheme.dll: Classic (unthemed) Windows visual styles API.
//!
//! No visual style (.msstyles) is loaded: `IsThemeActive` and `IsAppThemed` return FALSE,
//! `OpenThemeData` returns NULL, system-metric queries (`GetThemeSysColor`,
//! `GetThemeSysColorBrush`, `GetThemeSysSize`, `GetThemeSysBool`, `GetThemeSysFont`) fall back
//! to classic GDI/User32 metrics just like unthemed Windows, and per-theme drawing/property
//! queries return `E_HANDLE` cleanly.
// provenance-default: wine-informed (dlls/uxtheme/system.c, draw.c, metric.c, property.c, buffer.c)

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

const S_OK: u32 = 0;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_POINTER: u32 = 0x8000_4003;
const E_HANDLE: u32 = 0x8007_0006;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_PROP_ID_UNSUPPORTED: u32 = 0x8007_0490;
const STG_E_INVALIDPARAMETER: u32 = 0x8003_0057;
/// HRESULT_FROM_WIN32(ERROR_INVALID_WINDOW_HANDLE).
const E_INVALID_WINDOW: u32 = 0x8007_0578;
const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;

const STAP_ALLOW_NONCLIENT: u32 = 1;
const STAP_ALLOW_CONTROLS: u32 = 2;

// uxtheme.h: ETDT_DISABLE 1, ETDT_ENABLE 2, ETDT_USETABTEXTURE 4, ETDT_USEAEROWIZARDTABTEXTURE 8.
const ETDT_DISABLE: u32 = 0x0000_0001;
const ETDT_VALIDBITS: u32 = 0x0000_000f;

// vssym32.h.
const TMT_FLATMENUS: i32 = 1001;
const TMT_CAPTIONFONT: i32 = 801;
const TMT_SMALLCAPTIONFONT: i32 = 802;
const TMT_MENUFONT: i32 = 803;
const TMT_STATUSFONT: i32 = 804;
const TMT_MSGBOXFONT: i32 = 805;
const TMT_ICONTITLEFONT: i32 = 806;

static APP_PROPERTIES: AtomicU32 = AtomicU32::new(STAP_ALLOW_NONCLIENT | STAP_ALLOW_CONTROLS);
/// The windows whose dialog texture is on, by window handle. A window not in the set has it off,
/// as every window has until EnableThemeDialogTexture turns it on; a destroyed one leaves the set.
static DIALOG_TEXTURE: Mutex<Option<HashSet<u32>>> = Mutex::new(None);

fn with_dialog_texture<R>(f: impl FnOnce(&mut HashSet<u32>) -> R) -> R {
    let mut guard = DIALOG_TEXTURE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let set = guard.get_or_insert_with(HashSet::new);
    f(set)
}

fn window_destroyed(hwnd: u32) {
    with_dialog_texture(|on| on.remove(&hwnd));
}

/// Shared classic-mode response for functions requiring an open `HTHEME` handle.
/// Because `OpenThemeData` returns NULL in classic mode, no valid `HTHEME` exists.
fn no_theme_handle(hTheme: u32, name: &'static str) -> u32 {
    if hTheme == 0 || hTheme == u32::MAX {
        return E_HANDLE;
    }
    crate::faked::faked!(
        "uxtheme",
        "uxtheme HTHEME call in classic mode: E_HANDLE (no visual style theme handles exist)"
    );
    log::debug!("uxtheme::{name}({hTheme:#x}): E_HANDLE in classic mode");
    E_HANDLE
}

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

/// IsCompositionActive: DWM composition is inactive in classic mode.
// provenance: wine-informed dlls/uxtheme/system.c IsCompositionActive
// Wine: dlls/uxtheme/system.c IsCompositionActive (ERROR_CALL_NOT_IMPLEMENTED, FALSE)
#[win32_derive::dllexport]
pub fn IsCompositionActive(_ctx: &mut Context) -> bool {
    crate::kernel32::set_last_error(ERROR_CALL_NOT_IMPLEMENTED);
    false
}

/// EnableTheming: no-op S_OK when disabling; enabling visual styles is unsupported in classic mode.
// provenance: wine-informed dlls/uxtheme/system.c EnableTheming
// Wine: dlls/uxtheme/system.c EnableTheming (returns S_OK)
#[win32_derive::dllexport]
pub fn EnableTheming(_ctx: &mut Context, fEnable: bool) -> u32 {
    if fEnable {
        crate::faked::faked!(
            "uxtheme",
            "EnableTheming(TRUE): S_OK without loading visual styles (classic mode)"
        );
    }
    S_OK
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

/// OpenThemeDataEx: delegates to OpenThemeData in classic mode.
// provenance: wine-informed dlls/uxtheme/system.c OpenThemeDataEx
// Wine: dlls/uxtheme/system.c OpenThemeDataEx
#[win32_derive::dllexport]
pub fn OpenThemeDataEx(ctx: &mut Context, hwnd: u32, pszClassList: u32, dwFlags: u32) -> u32 {
    let _ = dwFlags;
    OpenThemeData(ctx, hwnd, pszClassList)
}

/// CloseThemeData: no theme handles are opened here; returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/system.c CloseThemeData
// Wine: dlls/uxtheme/system.c CloseThemeData (!hTheme || INVALID_HANDLE_VALUE -> E_HANDLE)
#[win32_derive::dllexport]
pub fn CloseThemeData(_ctx: &mut Context, hTheme: u32) -> u32 {
    no_theme_handle(hTheme, "CloseThemeData")
}

/// GetWindowTheme: no window has an active theme handle in classic mode; returns NULL.
// provenance: wine-informed dlls/uxtheme/system.c GetWindowTheme
// Wine: dlls/uxtheme/system.c GetWindowTheme (!hwnd -> SetLastError(E_HANDLE), NULL; else NULL)
#[win32_derive::dllexport]
pub fn GetWindowTheme(_ctx: &mut Context, hwnd: u32) -> u32 {
    if hwnd == 0 {
        crate::kernel32::set_last_error(E_HANDLE);
    }
    0
}

/// SetWindowTheme: E_HANDLE for NULL hwnd, else S_OK (classic non-themed mode ignores overrides).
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

/// SetWindowThemeAttribute: E_HANDLE for NULL hwnd, else E_NOTIMPL as in Wine.
// provenance: wine-informed dlls/uxtheme/system.c SetWindowThemeAttribute
// Wine: dlls/uxtheme/system.c SetWindowThemeAttribute (stub returning E_NOTIMPL)
#[win32_derive::dllexport]
pub fn SetWindowThemeAttribute(
    _ctx: &mut Context,
    hwnd: u32,
    eAttribute: u32,
    pvAttribute: u32,
    cbAttribute: u32,
) -> u32 {
    let _ = (eAttribute, pvAttribute, cbAttribute);
    if hwnd == 0 {
        return E_HANDLE;
    }
    crate::faked::faked!("uxtheme", "SetWindowThemeAttribute: E_NOTIMPL (Wine stub)");
    E_NOTIMPL
}

/// GetCurrentThemeName: E_PROP_ID_UNSUPPORTED when no theme is active (classic mode).
// provenance: wine-informed dlls/uxtheme/system.c GetCurrentThemeName
// Wine: dlls/uxtheme/system.c GetCurrentThemeName (!bThemeActive -> E_PROP_ID_UNSUPPORTED)
#[win32_derive::dllexport]
pub fn GetCurrentThemeName(
    _ctx: &mut Context,
    pszThemeFileName: u32,
    dwMaxNameChars: i32,
    pszColorBuff: u32,
    cchMaxColorChars: i32,
    pszSizeBuff: u32,
    cchMaxSizeChars: i32,
) -> u32 {
    let _ = (
        pszThemeFileName,
        dwMaxNameChars,
        pszColorBuff,
        cchMaxColorChars,
        pszSizeBuff,
        cchMaxSizeChars,
    );
    E_PROP_ID_UNSUPPORTED
}

/// GetThemeAppProperties: returns the application theme property flags.
// provenance: wine-informed dlls/uxtheme/system.c GetThemeAppProperties
// Wine: dlls/uxtheme/system.c GetThemeAppProperties
#[win32_derive::dllexport]
pub fn GetThemeAppProperties(_ctx: &mut Context) -> u32 {
    APP_PROPERTIES.load(Ordering::Relaxed)
}

/// SetThemeAppProperties: stores the application theme property flags.
// provenance: wine-informed dlls/uxtheme/system.c SetThemeAppProperties
// Wine: dlls/uxtheme/system.c SetThemeAppProperties
#[win32_derive::dllexport]
pub fn SetThemeAppProperties(_ctx: &mut Context, dwFlags: u32) {
    APP_PROPERTIES.store(dwFlags, Ordering::Relaxed);
}

/// EnableThemeDialogTexture: turns the dialog background texture of a window on or off; S_OK.
/// Only the four bits ETDT_DISABLE..ETDT_USEAEROWIZARDTABTEXTURE count. With none of them (flags
/// 0, or only bits outside ETDT_VALIDBITS) the setting stays as it was; otherwise the texture is
/// off when ETDT_DISABLE is among them, and on when it is not (so ETDT_USETABTEXTURE alone turns
/// it on, ETDT_DISABLE | ETDT_ENABLE turns it off). A handle that isn't a window's is
/// HRESULT_FROM_WIN32(ERROR_INVALID_WINDOW_HANDLE), unless the flags ask for nothing; a window
/// needn't be a dialog. The setting goes with the window.
// provenance: clean MSDN EnableThemeDialogTexture; expected values from dlls/uxtheme/tests/system.c
// test_EnableThemeDialogTexture (flag combinations, invalid_flag_tests) and a Wine run of the
// probe uxtheme.c (handles that are no window)
#[win32_derive::dllexport]
pub fn EnableThemeDialogTexture(ctx: &mut Context, hwnd: u32, dwFlags: u32) -> u32 {
    let bits = dwFlags & ETDT_VALIDBITS;
    if bits == 0 {
        return S_OK;
    }
    if !crate::user32::IsWindow(ctx, crate::user32::HWND::from_raw(hwnd)) {
        return E_INVALID_WINDOW;
    }
    if bits & ETDT_DISABLE != 0 {
        with_dialog_texture(|on| on.remove(&hwnd));
    } else {
        crate::faked::faked!(
            "uxtheme",
            "EnableThemeDialogTexture: the on/off state is kept for IsThemeDialogTextureEnabled, but no visual-style texture is drawn behind the dialog"
        );
        crate::user32::add_destroy_hook(window_destroyed);
        with_dialog_texture(|on| on.insert(hwnd));
    }
    S_OK
}

/// IsThemeDialogTextureEnabled: whether EnableThemeDialogTexture has turned the texture on for
/// the window; FALSE until then and for a NULL or unknown window.
// Wine: dlls/uxtheme/tests/system.c test_EnableThemeDialogTexture (expected values)
// provenance: clean MSDN IsThemeDialogTextureEnabled; expected values from
// dlls/uxtheme/tests/system.c test_EnableThemeDialogTexture
#[win32_derive::dllexport]
pub fn IsThemeDialogTextureEnabled(_ctx: &mut Context, hwnd: u32) -> bool {
    hwnd != 0 && with_dialog_texture(|on| on.contains(&hwnd))
}

/// DrawThemeParentBackground: no parent visual-style background in classic mode; returns S_OK.
// provenance: wine-informed dlls/uxtheme/draw.c DrawThemeParentBackground
// Wine: dlls/uxtheme/draw.c DrawThemeParentBackground
#[win32_derive::dllexport]
pub fn DrawThemeParentBackground(_ctx: &mut Context, hwnd: u32, hdc: u32, prc: u32) -> u32 {
    let _ = prc;
    if hwnd == 0 || hdc == 0 {
        return E_HANDLE;
    }
    crate::faked::faked!(
        "uxtheme",
        "DrawThemeParentBackground: S_OK without sending parent WM_ERASEBKGND/WM_PRINTCLIENT"
    );
    S_OK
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
    no_theme_handle(hTheme, "DrawThemeBackground")
}

/// DrawThemeBackgroundEx: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c DrawThemeBackgroundEx
// Wine: dlls/uxtheme/draw.c DrawThemeBackgroundEx (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn DrawThemeBackgroundEx(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    pRect: u32,
    pOptions: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, pRect, pOptions);
    no_theme_handle(hTheme, "DrawThemeBackgroundEx")
}

/// DrawThemeEdge: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c DrawThemeEdge
// Wine: dlls/uxtheme/draw.c DrawThemeEdge (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn DrawThemeEdge(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    pDestRect: u32,
    uEdge: u32,
    uFlags: u32,
    pContentRect: u32,
) -> u32 {
    let _ = (
        hdc,
        iPartId,
        iStateId,
        pDestRect,
        uEdge,
        uFlags,
        pContentRect,
    );
    no_theme_handle(hTheme, "DrawThemeEdge")
}

/// DrawThemeIcon: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c DrawThemeIcon
// Wine: dlls/uxtheme/draw.c DrawThemeIcon (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn DrawThemeIcon(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    pRect: u32,
    himl: u32,
    iImageIndex: i32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, pRect, himl, iImageIndex);
    no_theme_handle(hTheme, "DrawThemeIcon")
}

/// DrawThemeText: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c DrawThemeText
// Wine: dlls/uxtheme/draw.c DrawThemeText (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn DrawThemeText(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    pszText: u32,
    iCharCount: i32,
    dwTextFlags: u32,
    dwTextFlags2: u32,
    pRect: u32,
) -> u32 {
    let _ = (
        hdc,
        iPartId,
        iStateId,
        pszText,
        iCharCount,
        dwTextFlags,
        dwTextFlags2,
        pRect,
    );
    no_theme_handle(hTheme, "DrawThemeText")
}

/// GetThemeBackgroundContentRect: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c GetThemeBackgroundContentRect
// Wine: dlls/uxtheme/draw.c GetThemeBackgroundContentRect (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeBackgroundContentRect(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    pBoundingRect: u32,
    pContentRect: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, pBoundingRect, pContentRect);
    no_theme_handle(hTheme, "GetThemeBackgroundContentRect")
}

/// GetThemeBackgroundExtent: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c GetThemeBackgroundExtent
// Wine: dlls/uxtheme/draw.c GetThemeBackgroundExtent (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeBackgroundExtent(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    pContentRect: u32,
    pExtentRect: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, pContentRect, pExtentRect);
    no_theme_handle(hTheme, "GetThemeBackgroundExtent")
}

/// GetThemeBackgroundRegion: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c GetThemeBackgroundRegion
// Wine: dlls/uxtheme/draw.c GetThemeBackgroundRegion (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeBackgroundRegion(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    pRect: u32,
    pRegion: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, pRect, pRegion);
    no_theme_handle(hTheme, "GetThemeBackgroundRegion")
}

/// GetThemeBool: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeBool
// Wine: dlls/uxtheme/property.c GetThemeBool (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeBool(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    pfVal: u32,
) -> u32 {
    let _ = (iPartId, iStateId, iPropId, pfVal);
    no_theme_handle(hTheme, "GetThemeBool")
}

/// GetThemeColor: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeColor
// Wine: dlls/uxtheme/property.c GetThemeColor (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeColor(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    pColor: u32,
) -> u32 {
    let _ = (iPartId, iStateId, iPropId, pColor);
    no_theme_handle(hTheme, "GetThemeColor")
}

/// GetThemeDocumentationProperty: no .msstyles theme files are parsed here.
// provenance: wine-informed dlls/uxtheme/system.c GetThemeDocumentationProperty
// Wine: dlls/uxtheme/system.c GetThemeDocumentationProperty
#[win32_derive::dllexport]
pub fn GetThemeDocumentationProperty(
    _ctx: &mut Context,
    pszThemeName: u32,
    pszPropertyName: u32,
    pszValueBuff: u32,
    cchMaxValChars: i32,
) -> u32 {
    let _ = cchMaxValChars;
    if pszThemeName == 0 || pszPropertyName == 0 || pszValueBuff == 0 {
        return E_POINTER;
    }
    crate::faked::faked!(
        "uxtheme",
        "GetThemeDocumentationProperty: E_PROP_ID_UNSUPPORTED (no msstyles loader)"
    );
    E_PROP_ID_UNSUPPORTED
}

/// GetThemeEnumValue: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeEnumValue
// Wine: dlls/uxtheme/property.c GetThemeEnumValue (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeEnumValue(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    piVal: u32,
) -> u32 {
    let _ = (iPartId, iStateId, iPropId, piVal);
    no_theme_handle(hTheme, "GetThemeEnumValue")
}

/// GetThemeFilename: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeFilename
// Wine: dlls/uxtheme/property.c GetThemeFilename (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeFilename(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    pszThemeFilename: u32,
    cchMaxBuffChars: i32,
) -> u32 {
    let _ = (
        iPartId,
        iStateId,
        iPropId,
        pszThemeFilename,
        cchMaxBuffChars,
    );
    no_theme_handle(hTheme, "GetThemeFilename")
}

/// GetThemeFont: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeFont
// Wine: dlls/uxtheme/property.c GetThemeFont (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeFont(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    pFont: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, iPropId, pFont);
    no_theme_handle(hTheme, "GetThemeFont")
}

/// GetThemeInt: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeInt
// Wine: dlls/uxtheme/property.c GetThemeInt (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeInt(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    piVal: u32,
) -> u32 {
    let _ = (iPartId, iStateId, iPropId, piVal);
    no_theme_handle(hTheme, "GetThemeInt")
}

/// GetThemeIntList: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeIntList
// Wine: dlls/uxtheme/property.c GetThemeIntList (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeIntList(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    pIntList: u32,
) -> u32 {
    let _ = (iPartId, iStateId, iPropId, pIntList);
    no_theme_handle(hTheme, "GetThemeIntList")
}

/// GetThemeMargins: zeroes `pMargins` (16 bytes) if valid and returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeMargins
// Wine: dlls/uxtheme/property.c GetThemeMargins (memset(pMargins, 0, sizeof(MARGINS)); !hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeMargins(
    ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    prc: u32,
    pMargins: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, iPropId, prc);
    if pMargins != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, pMargins, &[0u8; 16]);
    }
    no_theme_handle(hTheme, "GetThemeMargins")
}

/// GetThemeMetric: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeMetric
// Wine: dlls/uxtheme/property.c GetThemeMetric (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeMetric(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    piVal: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, iPropId, piVal);
    no_theme_handle(hTheme, "GetThemeMetric")
}

/// GetThemePartSize: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c GetThemePartSize
// Wine: dlls/uxtheme/draw.c GetThemePartSize (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemePartSize(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    prc: u32,
    eSize: u32,
    psz: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, prc, eSize, psz);
    no_theme_handle(hTheme, "GetThemePartSize")
}

/// GetThemePosition: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemePosition
// Wine: dlls/uxtheme/property.c GetThemePosition (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemePosition(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    pPoint: u32,
) -> u32 {
    let _ = (iPartId, iStateId, iPropId, pPoint);
    no_theme_handle(hTheme, "GetThemePosition")
}

/// GetThemePropertyOrigin: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemePropertyOrigin
// Wine: dlls/uxtheme/property.c GetThemePropertyOrigin (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemePropertyOrigin(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    pOrigin: u32,
) -> u32 {
    let _ = (iPartId, iStateId, iPropId, pOrigin);
    no_theme_handle(hTheme, "GetThemePropertyOrigin")
}

/// GetThemeRect: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeRect
// Wine: dlls/uxtheme/property.c GetThemeRect (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeRect(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    pRect: u32,
) -> u32 {
    let _ = (iPartId, iStateId, iPropId, pRect);
    no_theme_handle(hTheme, "GetThemeRect")
}

/// GetThemeString: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/property.c GetThemeString
// Wine: dlls/uxtheme/property.c GetThemeString (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeString(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
    iPropId: i32,
    pszBuff: u32,
    cchMaxBuffChars: i32,
) -> u32 {
    let _ = (iPartId, iStateId, iPropId, pszBuff, cchMaxBuffChars);
    no_theme_handle(hTheme, "GetThemeString")
}

/// GetThemeTextExtent: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c GetThemeTextExtent
// Wine: dlls/uxtheme/draw.c GetThemeTextExtent (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeTextExtent(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    pszText: u32,
    iCharCount: i32,
    dwTextFlags: u32,
    pBoundingRect: u32,
    pExtentRect: u32,
) -> u32 {
    let _ = (
        hdc,
        iPartId,
        iStateId,
        pszText,
        iCharCount,
        dwTextFlags,
        pBoundingRect,
        pExtentRect,
    );
    no_theme_handle(hTheme, "GetThemeTextExtent")
}

/// GetThemeTextMetrics: no theme handles exist, so returns E_HANDLE.
// provenance: wine-informed dlls/uxtheme/draw.c GetThemeTextMetrics
// Wine: dlls/uxtheme/draw.c GetThemeTextMetrics (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeTextMetrics(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    ptm: u32,
) -> u32 {
    let _ = (hdc, iPartId, iStateId, ptm);
    no_theme_handle(hTheme, "GetThemeTextMetrics")
}

/// HitTestThemeBackground: no theme handles exist, so returns E_HANDLE.
/// `POINT ptTest` is passed by value as two 32-bit coordinates (`ptTestX`, `ptTestY`).
// provenance: wine-informed dlls/uxtheme/system.c HitTestThemeBackground
// Wine: dlls/uxtheme/system.c HitTestThemeBackground (!hTheme -> E_HANDLE; else E_NOTIMPL)
#[win32_derive::dllexport]
pub fn HitTestThemeBackground(
    _ctx: &mut Context,
    hTheme: u32,
    hdc: u32,
    iPartId: i32,
    iStateId: i32,
    dwOptions: u32,
    pRect: u32,
    hrgn: u32,
    ptTestX: i32,
    ptTestY: i32,
    pwHitTestCode: u32,
) -> u32 {
    let _ = (
        hdc,
        iPartId,
        iStateId,
        dwOptions,
        pRect,
        hrgn,
        ptTestX,
        ptTestY,
        pwHitTestCode,
    );
    no_theme_handle(hTheme, "HitTestThemeBackground")
}

/// IsThemeBackgroundPartiallyTransparent: FALSE (no active theme).
// provenance: wine-informed dlls/uxtheme/draw.c IsThemeBackgroundPartiallyTransparent
// Wine: dlls/uxtheme/draw.c IsThemeBackgroundPartiallyTransparent (!hTheme -> FALSE)
#[win32_derive::dllexport]
pub fn IsThemeBackgroundPartiallyTransparent(
    _ctx: &mut Context,
    hTheme: u32,
    iPartId: i32,
    iStateId: i32,
) -> bool {
    let _ = (iPartId, iStateId);
    if hTheme == 0 {
        crate::kernel32::set_last_error(E_HANDLE);
    }
    false
}

/// IsThemePartDefined: FALSE (no active theme; sets E_HANDLE when `hTheme` is NULL).
// provenance: wine-informed dlls/uxtheme/system.c IsThemePartDefined
// Wine: dlls/uxtheme/system.c IsThemePartDefined (!hTheme -> SetLastError(E_HANDLE), FALSE)
#[win32_derive::dllexport]
pub fn IsThemePartDefined(_ctx: &mut Context, hTheme: u32, iPartId: i32, iStateId: i32) -> bool {
    let _ = (iPartId, iStateId);
    if hTheme == 0 {
        crate::kernel32::set_last_error(E_HANDLE);
    } else {
        crate::kernel32::set_last_error(0);
    }
    false
}

/// GetThemeSysBool: the system's flat menu setting for TMT_FLATMENUS, last error 0; any other id
/// is FALSE with STG_E_INVALIDPARAMETER. (No theme is ever open: `hTheme` can only be NULL, for
/// which Microsoft documents the system's value.)
// Sources: Microsoft, GetThemeSysBool; vssym32.h; last errors from a Wine run of the probe
// uxtheme.c.
// Wine: dlls/uxtheme/uxtheme.spec GetThemeSysBool (the export)
// provenance: clean
#[win32_derive::dllexport]
pub fn GetThemeSysBool(_ctx: &mut Context, hTheme: u32, iBoolID: i32) -> bool {
    let _ = hTheme;
    if iBoolID != TMT_FLATMENUS {
        crate::kernel32::set_last_error(STG_E_INVALIDPARAMETER);
        return false;
    }
    crate::kernel32::set_last_error(0);
    crate::user32::flat_menus()
}

/// GetThemeSysColor: returns the classic system color via `user32::GetSysColor`.
// provenance: wine-informed dlls/uxtheme/metric.c GetThemeSysColor
// Wine: dlls/uxtheme/metric.c GetThemeSysColor (falls back to GetSysColor(iColorID))
#[win32_derive::dllexport]
pub fn GetThemeSysColor(ctx: &mut Context, hTheme: u32, iColorID: i32) -> u32 {
    let _ = hTheme;
    crate::kernel32::set_last_error(0);
    crate::user32::GetSysColor(ctx, iColorID)
}

/// GetThemeSysColorBrush: returns a solid brush for `GetThemeSysColor(hTheme, iColorID)`.
// provenance: wine-informed dlls/uxtheme/metric.c GetThemeSysColorBrush
// Wine: dlls/uxtheme/metric.c GetThemeSysColorBrush (CreateSolidBrush(GetThemeSysColor(...)))
#[win32_derive::dllexport]
pub fn GetThemeSysColorBrush(ctx: &mut Context, hTheme: u32, iColorID: i32) -> u32 {
    let color = GetThemeSysColor(ctx, hTheme, iColorID);
    let color = <crate::gdi32::COLORREF as crate::FromABIParam>::from_abi(color);
    crate::gdi32::CreateSolidBrush(ctx, color).to_raw()
}

/// GetThemeSysFont: the system's font of a TMT_*FONT id as a LOGFONTW: the one
/// SPI_GETNONCLIENTMETRICS or SPI_GETICONTITLELOGFONT gives, a program's changes included.
/// STG_E_INVALIDPARAMETER for another id, E_POINTER without a buffer (our choice). (No theme is
/// ever open: `hTheme` can only be NULL, for which Microsoft documents the system's font.)
// Sources: Microsoft, GetThemeSysFont; a Wine run of the probe uxtheme.c.
// Wine: dlls/uxtheme/uxtheme.spec GetThemeSysFont (the export)
// provenance: clean
#[win32_derive::dllexport]
pub fn GetThemeSysFont(ctx: &mut Context, hTheme: u32, iFontID: i32, plf: u32) -> u32 {
    use crate::user32::SystemFont;
    let _ = hTheme;
    if plf == 0 {
        return E_POINTER;
    }
    let font = match iFontID {
        TMT_CAPTIONFONT => SystemFont::Caption,
        TMT_SMALLCAPTIONFONT => SystemFont::SmallCaption,
        TMT_MENUFONT => SystemFont::Menu,
        TMT_STATUSFONT => SystemFont::Status,
        TMT_MSGBOXFONT => SystemFont::MessageBox,
        TMT_ICONTITLEFONT => SystemFont::IconTitle,
        _ => return STG_E_INVALIDPARAMETER,
    };
    if !crate::user32::write_system_font(ctx, font, plf) {
        crate::guest::bad_pointer("GetThemeSysFont", plf);
        return E_INVALIDARG;
    }
    S_OK
}

/// GetThemeSysInt: E_HANDLE without an active theme.
// provenance: wine-informed dlls/uxtheme/metric.c GetThemeSysInt
// Wine: dlls/uxtheme/metric.c GetThemeSysInt (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeSysInt(_ctx: &mut Context, hTheme: u32, iIntID: i32, piValue: u32) -> u32 {
    let _ = (iIntID, piValue);
    no_theme_handle(hTheme, "GetThemeSysInt")
}

/// GetThemeSysSize: returns the classic system metric via `user32::GetSystemMetrics`.
// provenance: wine-informed dlls/uxtheme/metric.c GetThemeSysSize
// Wine: dlls/uxtheme/metric.c GetThemeSysSize (falls back to GetSystemMetrics(iSizeID))
#[win32_derive::dllexport]
pub fn GetThemeSysSize(ctx: &mut Context, hTheme: u32, iSizeID: i32) -> i32 {
    let _ = hTheme;
    crate::kernel32::set_last_error(0);
    if iSizeID < 0 {
        crate::kernel32::set_last_error(STG_E_INVALIDPARAMETER);
        return 0;
    }
    crate::user32::GetSystemMetrics(ctx, iSizeID as u32)
}

/// GetThemeSysString: E_HANDLE without an active theme.
// provenance: wine-informed dlls/uxtheme/metric.c GetThemeSysString
// Wine: dlls/uxtheme/metric.c GetThemeSysString (!hTheme -> E_HANDLE)
#[win32_derive::dllexport]
pub fn GetThemeSysString(
    _ctx: &mut Context,
    hTheme: u32,
    iStringID: i32,
    pszStringBuff: u32,
    cchMaxStringChars: i32,
) -> u32 {
    let _ = (iStringID, pszStringBuff, cchMaxStringChars);
    no_theme_handle(hTheme, "GetThemeSysString")
}

/// BufferedPaintInit: S_OK no-op matching Wine.
// provenance: wine-informed dlls/uxtheme/buffer.c BufferedPaintInit
// Wine: dlls/uxtheme/buffer.c BufferedPaintInit (returns S_OK)
#[win32_derive::dllexport]
pub fn BufferedPaintInit(_ctx: &mut Context) -> u32 {
    crate::wine_noop!("dlls/uxtheme/buffer.c BufferedPaintInit");
    S_OK
}

/// BufferedPaintUnInit: S_OK no-op matching Wine.
// provenance: wine-informed dlls/uxtheme/buffer.c BufferedPaintUnInit
// Wine: dlls/uxtheme/buffer.c BufferedPaintUnInit (returns S_OK)
#[win32_derive::dllexport]
pub fn BufferedPaintUnInit(_ctx: &mut Context) -> u32 {
    crate::wine_noop!("dlls/uxtheme/buffer.c BufferedPaintUnInit");
    S_OK
}

#[cfg(test)]
#[path = "uxtheme_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "uxtheme_dialog_tests.rs"]
mod tests_dialog;

#[cfg(test)]
#[path = "uxtheme_refused_window_tests.rs"]
mod tests_refused_window;
