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
        HitTestThemeBackground(
            &mut ctx,
            0,
            0x10,
            1,
            1,
            0,
            0x2000,
            0,
            winapi::point_arg(5, 5),
            0x2100
        ),
        E_HANDLE
    );
    assert!(!IsThemeBackgroundPartiallyTransparent(&mut ctx, 0, 1, 1));
    assert!(!IsThemePartDefined(&mut ctx, 0, 1, 1));
    assert_eq!(crate::kernel32::last_error(), E_HANDLE);
    assert!(!IsThemePartDefined(&mut ctx, 0x1234, 1, 1));
    assert_eq!(crate::kernel32::last_error(), 0);

    // Classic-mode system metric fallbacks work even with hTheme == NULL.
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

    assert_eq!(GetThemeSysInt(&mut ctx, 0, 1301, 0x2000), E_HANDLE);
    assert_eq!(GetThemeSysString(&mut ctx, 0, 1401, 0x2000, 32), E_HANDLE);
}

const OUT: u32 = 0x2000;

/// Runs `body` in a process of its own: the system parameters are global.
fn with_system(name: &str, body: fn(&mut Context)) {
    crate::test_util::in_own_process(name, || {
        crate::kernel32::init_state(0, 0..0);
        body(&mut crate::test_util::context());
    });
}

/// Microsoft, GetThemeSysBool: with a NULL theme the system's value. vssym32.h: TMT_FLATMENUS is
/// 1001. Wine run uxtheme.c ("flat 0", "flat 1"): the values and last errors, 1002's included.
#[test]
fn flat_menus_are_the_systems() {
    with_system(
        concat!(module_path!(), "::flat_menus_are_the_systems"),
        |ctx| {
            const SPI_SETFLATMENU: u32 = 0x1023;
            assert_eq!(TMT_FLATMENUS, 1001);
            for on in [true, false] {
                assert!(crate::user32::SystemParametersInfoW(
                    ctx,
                    SPI_SETFLATMENU,
                    0,
                    u32::from(on),
                    0
                ));
                crate::kernel32::set_last_error(5);
                assert_eq!(GetThemeSysBool(ctx, 0, 1001), on);
                assert_eq!(crate::kernel32::last_error(), 0);
                assert!(!GetThemeSysBool(ctx, 0, 1002));
                assert_eq!(crate::kernel32::last_error(), STG_E_INVALIDPARAMETER);
            }
        },
    );
}

/// The six fonts GetThemeSysFont and SystemParametersInfoW give, by id: the caption, small
/// caption, menu, status and message fonts of NONCLIENTMETRICSW, then the icon title font.
fn fonts(ctx: &mut Context) -> Vec<([u8; 92], [u8; 92])> {
    const NCM: u32 = 0x2800;
    const SIZE: u32 = 500;
    let mut all = Vec::new();
    for (id, at) in (801..).zip([24, 124, 224, 316, 408, 0]) {
        ctx.memory.write::<[u8; 92]>(OUT, [0xcc; 92]);
        assert_eq!(GetThemeSysFont(ctx, 0, id, OUT), S_OK, "{id}");
        let theme = ctx.memory.read(OUT);
        ctx.memory.write::<u32>(NCM, SIZE);
        let (action, param) = if at == 0 { (31, 92) } else { (41, SIZE) };
        assert!(crate::user32::SystemParametersInfoW(
            ctx, action, param, NCM, 0
        ));
        all.push((theme, ctx.memory.read(NCM + at)));
    }
    all
}

/// Microsoft, GetThemeSysFont: with a NULL theme the system's font. Wine run uxtheme.c: the
/// fonts SPI_GETNONCLIENTMETRICS and SPI_GETICONTITLELOGFONT give, also after a program has
/// changed them.
#[test]
fn system_fonts_are_the_systems() {
    with_system(
        concat!(module_path!(), "::system_fonts_are_the_systems"),
        |ctx| {
            const NEW: u32 = 0x2800;
            for (id, (theme, system)) in (801..).zip(fonts(ctx)) {
                assert_eq!(theme, system, "{id}");
            }
            // Every font another height: -21 for the caption font to -26 for the icon titles.
            ctx.memory.write::<u32>(NEW, 500);
            assert!(crate::user32::SystemParametersInfoW(ctx, 41, 500, NEW, 0));
            for (height, at) in (21..).zip([24, 124, 224, 316, 408]) {
                ctx.memory.write::<i32>(NEW + at, -height);
            }
            assert!(crate::user32::SystemParametersInfoW(ctx, 42, 500, NEW, 0));
            assert!(crate::user32::SystemParametersInfoW(ctx, 31, 92, NEW, 0));
            ctx.memory.write::<i32>(NEW, -26);
            assert!(crate::user32::SystemParametersInfoW(ctx, 34, 92, NEW, 0));
            for (height, (theme, system)) in (21i32..).zip(fonts(ctx)) {
                assert_eq!(theme[..4], (-height).to_le_bytes());
                assert_eq!(theme, system, "{height}");
            }
        },
    );
}

/// Wine run uxtheme.c: ids 800 and 807 to 811 are STG_E_INVALIDPARAMETER, nothing written. A NULL
/// buffer is E_POINTER (our choice: Wine's crashes).
#[test]
fn ids_that_are_no_system_font() {
    with_system(
        concat!(module_path!(), "::ids_that_are_no_system_font"),
        |ctx| {
            ctx.memory.write::<u32>(OUT, 0xcccc_cccc);
            for id in [800, 807, 811, 9999] {
                assert_eq!(
                    GetThemeSysFont(ctx, 0, id, OUT),
                    STG_E_INVALIDPARAMETER,
                    "{id}"
                );
            }
            assert_eq!(ctx.memory.read::<u32>(OUT), 0xcccc_cccc);
            assert_eq!(GetThemeSysFont(ctx, 0, TMT_CAPTIONFONT, 0), E_POINTER);
        },
    );
}
