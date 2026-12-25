use super::*;

#[test]
fn uxtheme_classic_mode_core_and_properties() {
    let mut ctx = crate::test_util::context();

    // IsThemeActive / IsAppThemed / IsCompositionActive
    crate::kernel32::set_last_error(5);
    assert!(!IsThemeActive(&mut ctx));
    assert_eq!(crate::kernel32::last_error(), 0);
    crate::kernel32::set_last_error(9);
    assert!(!IsAppThemed(&mut ctx));
    assert_eq!(crate::kernel32::last_error(), 0);
    assert!(!IsCompositionActive(&mut ctx));
    assert_eq!(crate::kernel32::last_error(), ERROR_CALL_NOT_IMPLEMENTED);

    // OpenThemeData / OpenThemeDataEx / CloseThemeData / GetWindowTheme
    assert_eq!(OpenThemeData(&mut ctx, 0x100, 0), 0);
    assert_eq!(crate::kernel32::last_error(), E_POINTER);
    assert_eq!(OpenThemeData(&mut ctx, 0x100, 0x2000), 0);
    assert_eq!(crate::kernel32::last_error(), E_PROP_ID_UNSUPPORTED);
    assert_eq!(OpenThemeDataEx(&mut ctx, 0x100, 0x2000, 1), 0);
    assert_eq!(CloseThemeData(&mut ctx, 0), E_HANDLE);
    assert_eq!(CloseThemeData(&mut ctx, u32::MAX), E_HANDLE);
    assert_eq!(CloseThemeData(&mut ctx, 0x1234), E_HANDLE);
    crate::kernel32::set_last_error(0);
    assert_eq!(GetWindowTheme(&mut ctx, 0), 0);
    assert_eq!(crate::kernel32::last_error(), E_HANDLE);
    assert_eq!(GetWindowTheme(&mut ctx, 0x100), 0);

    // GetCurrentThemeName / EnableTheming / SetWindowTheme / SetWindowThemeAttribute
    assert_eq!(
        GetCurrentThemeName(&mut ctx, 0x2000, 64, 0x2100, 64, 0x2200, 64),
        E_PROP_ID_UNSUPPORTED
    );
    assert_eq!(EnableTheming(&mut ctx, false), S_OK);
    assert_eq!(EnableTheming(&mut ctx, true), S_OK);
    assert_eq!(SetWindowTheme(&mut ctx, 0, 0, 0), E_HANDLE);
    assert_eq!(SetWindowTheme(&mut ctx, 0x100, 0, 0), S_OK);
    assert_eq!(SetWindowThemeAttribute(&mut ctx, 0, 1, 0x2000, 8), E_HANDLE);
    assert_eq!(
        SetWindowThemeAttribute(&mut ctx, 0x100, 1, 0x2000, 8),
        E_NOTIMPL
    );

    // GetThemeAppProperties / SetThemeAppProperties round-trip
    let orig = GetThemeAppProperties(&mut ctx);
    SetThemeAppProperties(&mut ctx, 0x7);
    assert_eq!(GetThemeAppProperties(&mut ctx), 0x7);
    SetThemeAppProperties(&mut ctx, orig);

    // EnableThemeDialogTexture / IsThemeDialogTextureEnabled
    let hwnd = 0x4242;
    assert_eq!(EnableThemeDialogTexture(&mut ctx, 0, 2), E_HANDLE);
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, 0));
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, hwnd));
    assert_eq!(EnableThemeDialogTexture(&mut ctx, hwnd, 2 | 4), S_OK);
    assert!(IsThemeDialogTextureEnabled(&mut ctx, hwnd));
    assert_eq!(EnableThemeDialogTexture(&mut ctx, hwnd, 1), S_OK); // ETDT_DISABLE
    assert!(!IsThemeDialogTextureEnabled(&mut ctx, hwnd));

    // BufferedPaintInit / UnInit
    assert_eq!(BufferedPaintInit(&mut ctx), S_OK);
    assert_eq!(BufferedPaintUnInit(&mut ctx), S_OK);
}

#[test]
fn uxtheme_classic_mode_draw_query_and_sys_metrics() {
    let mut ctx = crate::test_util::context();

    // Draw / query functions return E_HANDLE in classic mode (and GetThemeMargins zeroes out-rect).
    assert_eq!(DrawThemeParentBackground(&mut ctx, 0, 0x10, 0), E_HANDLE);
    assert_eq!(DrawThemeParentBackground(&mut ctx, 0x100, 0x10, 0), S_OK);
    assert_eq!(
        DrawThemeBackground(&mut ctx, 0, 0x10, 1, 1, 0x2000, 0),
        E_HANDLE
    );
    assert_eq!(
        DrawThemeBackgroundEx(&mut ctx, 0x1234, 0x10, 1, 1, 0x2000, 0),
        E_HANDLE
    );
    assert_eq!(
        DrawThemeEdge(&mut ctx, 0, 0x10, 1, 1, 0x2000, 1, 1, 0x2100),
        E_HANDLE
    );
    assert_eq!(
        DrawThemeIcon(&mut ctx, 0, 0x10, 1, 1, 0x2000, 0x20, 0),
        E_HANDLE
    );
    assert_eq!(
        DrawThemeText(&mut ctx, 0, 0x10, 1, 1, 0x2000, -1, 0, 0, 0x2100),
        E_HANDLE
    );
    assert_eq!(
        GetThemeBackgroundContentRect(&mut ctx, 0, 0x10, 1, 1, 0x2000, 0x2100),
        E_HANDLE
    );
    assert_eq!(
        GetThemeBackgroundExtent(&mut ctx, 0, 0x10, 1, 1, 0x2000, 0x2100),
        E_HANDLE
    );
    assert_eq!(
        GetThemeBackgroundRegion(&mut ctx, 0, 0x10, 1, 1, 0x2000, 0x2100),
        E_HANDLE
    );
    assert_eq!(GetThemeBool(&mut ctx, 0, 1, 1, 1, 0x2000), E_HANDLE);
    assert_eq!(GetThemeColor(&mut ctx, 0, 1, 1, 1, 0x2000), E_HANDLE);
    assert_eq!(
        GetThemeDocumentationProperty(&mut ctx, 0, 0x2000, 0x2100, 32),
        E_POINTER
    );
    assert_eq!(
        GetThemeDocumentationProperty(&mut ctx, 0x2000, 0x2020, 0x2100, 32),
        E_PROP_ID_UNSUPPORTED
    );
    assert_eq!(GetThemeEnumValue(&mut ctx, 0, 1, 1, 1, 0x2000), E_HANDLE);
    assert_eq!(GetThemeFilename(&mut ctx, 0, 1, 1, 1, 0x2000, 64), E_HANDLE);
    assert_eq!(GetThemeFont(&mut ctx, 0, 0x10, 1, 1, 1, 0x2000), E_HANDLE);
    assert_eq!(GetThemeInt(&mut ctx, 0, 1, 1, 1, 0x2000), E_HANDLE);
    assert_eq!(GetThemeIntList(&mut ctx, 0, 1, 1, 1, 0x2000), E_HANDLE);

    // GetThemeMargins zeroes the 16-byte MARGINS struct even on E_HANDLE.
    crate::guest::write_bytes(&mut ctx.memory, 0x2300, &[0xaa; 16]);
    assert_eq!(
        GetThemeMargins(&mut ctx, 0, 0x10, 1, 1, 1, 0, 0x2300),
        E_HANDLE
    );
    assert_eq!(ctx.memory.read::<[u8; 16]>(0x2300), [0u8; 16]);

    assert_eq!(GetThemeMetric(&mut ctx, 0, 0x10, 1, 1, 1, 0x2000), E_HANDLE);
    assert_eq!(
        GetThemePartSize(&mut ctx, 0, 0x10, 1, 1, 0, 0, 0x2000),
        E_HANDLE
    );
    assert_eq!(GetThemePosition(&mut ctx, 0, 1, 1, 1, 0x2000), E_HANDLE);
    assert_eq!(
        GetThemePropertyOrigin(&mut ctx, 0, 1, 1, 1, 0x2000),
        E_HANDLE
    );
    assert_eq!(GetThemeRect(&mut ctx, 0, 1, 1, 1, 0x2000), E_HANDLE);
    assert_eq!(GetThemeString(&mut ctx, 0, 1, 1, 1, 0x2000, 64), E_HANDLE);
    assert_eq!(
        GetThemeTextExtent(&mut ctx, 0, 0x10, 1, 1, 0x2000, -1, 0, 0, 0x2100),
        E_HANDLE
    );
    assert_eq!(
        GetThemeTextMetrics(&mut ctx, 0, 0x10, 1, 1, 0x2000),
        E_HANDLE
    );
    assert_eq!(
        HitTestThemeBackground(&mut ctx, 0, 0x10, 1, 1, 0, 0x2000, 0, 5, 5, 0x2100),
        E_HANDLE
    );
    assert!(!IsThemeBackgroundPartiallyTransparent(&mut ctx, 0, 1, 1));
    assert!(!IsThemePartDefined(&mut ctx, 0, 1, 1));
    assert_eq!(crate::kernel32::last_error(), E_HANDLE);
    assert!(!IsThemePartDefined(&mut ctx, 0x1234, 1, 1));
    assert_eq!(crate::kernel32::last_error(), 0);

    // Classic-mode system metric fallbacks work even with hTheme == NULL.
    assert!(!GetThemeSysBool(&mut ctx, 0, TMT_FLATMENUS));
    assert_eq!(crate::kernel32::last_error(), 0);
    assert!(!GetThemeSysBool(&mut ctx, 0, 9999));
    assert_eq!(crate::kernel32::last_error(), STG_E_INVALIDPARAMETER);

    let btn_face = GetThemeSysColor(&mut ctx, 0, 15); // COLOR_BTNFACE
    assert_eq!(btn_face, crate::user32::GetSysColor(&mut ctx, 15));
    let brush = GetThemeSysColorBrush(&mut ctx, 0, 15);
    assert_ne!(brush, 0);
    assert!(crate::gdi32::DeleteObject(
        &mut ctx,
        crate::gdi32::HGDIOBJ::from_raw(brush)
    ));

    let cx = GetThemeSysSize(&mut ctx, 0, 2); // SM_CXVSCROLL
    assert_eq!(cx, crate::user32::GetSystemMetrics(&mut ctx, 2));

    assert_eq!(GetThemeSysFont(&mut ctx, 0, TMT_CAPTIONFONT, 0), E_POINTER);
    assert_eq!(
        GetThemeSysFont(&mut ctx, 0, 9999, 0x2400),
        STG_E_INVALIDPARAMETER
    );
    assert_eq!(GetThemeSysFont(&mut ctx, 0, TMT_CAPTIONFONT, 0x2400), S_OK);
    assert_eq!(ctx.memory.read::<i32>(0x2400), -11);
    assert_eq!(ctx.memory.read::<i32>(0x2410), 700);
    assert_eq!(
        ctx.memory.read_wstr(0x241c).to_string_lossy(),
        "MS Shell Dlg"
    );

    assert_eq!(GetThemeSysInt(&mut ctx, 0, 1301, 0x2000), E_HANDLE);
    assert_eq!(GetThemeSysString(&mut ctx, 0, 1401, 0x2000, 32), E_HANDLE);
}
