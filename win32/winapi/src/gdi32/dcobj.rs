//! Display DCs (CreateDC) and GdiFlush.

use runtime::Context;

use crate::gdi32::{self, HDC};

/// Wine: dlls/gdi32/dc.c is_display_device: "\\.\DISPLAY<digits>".
fn is_display_device(name: &str) -> bool {
    let prefix = r"\\.\DISPLAY";
    match (name.get(..prefix.len()), name.get(prefix.len()..)) {
        (Some(head), Some(tail)) => {
            head.eq_ignore_ascii_case(prefix)
                && !tail.is_empty()
                && tail.bytes().all(|b| b.is_ascii_digit())
        }
        _ => false,
    }
}

/// Wine: dlls/gdi32/dc.c CreateDCW: a display DC for the driver "display" (any case) or a
/// display device name in the driver or the device; no device and no driver is 0; anything else
/// is a printer driver, which isn't here (faked: Wine would load wineps). The display DC draws
/// into a 1x1 bitmap, as GetDC(NULL)'s (user32/window.rs): only a reference DC (faked when made).
fn create_dc(ctx: &mut Context, driver: Option<String>, device: Option<String>) -> HDC {
    let display = |s: &Option<String>| {
        s.as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("display") || is_display_device(s))
    };
    // Windows rejects CreateDCW(NULL, L"display", ...); with NULL driver, only a display
    // device name ("\\.\DISPLAYn") opens a display DC (gdi32 tests dc.c:599).
    if driver.is_none() && !device.as_deref().is_some_and(is_display_device) {
        return HDC::null();
    }
    if !(display(&driver) || display(&device)) {
        crate::faked::faked!("gdi32", "CreateDC: no printer drivers, only the display");
        return HDC::null();
    }
    crate::faked::faked!(
        "gdi32",
        "CreateDC(DISPLAY): a reference DC; drawing to it isn't shown on the screen"
    );
    let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    if let Some(dc) = gdi32::lock().dcs.get_mut(hdc) {
        dc.display = true;
    }
    hdc
}

/// A string argument that may be NULL (Ok(None)); Err when it isn't readable guest memory
/// (issue 1008: Memory::read_str panicked; Windows faults reading it).
fn opt_str(ctx: &Context, p: u32, wide: bool) -> Result<Option<String>, ()> {
    use crate::user32::guestmem::{str_a, str_w};
    if p == 0 {
        return Ok(None);
    }
    let s = if wide {
        str_w(&ctx.memory, p)
    } else {
        str_a(&ctx.memory, p)
    };
    s.map(Some)
        .ok_or_else(|| crate::guest::bad_pointer("CreateDC", p))
}

// Wine: dlls/gdi32/dc.c CreateDCA (to CreateDCW)
#[win32_derive::dllexport(nolock)]
pub fn CreateDCA(
    ctx: &mut Context,
    pwszDriver: u32,
    pwszDevice: u32,
    pszPort: u32,
    pdm: u32,
) -> HDC {
    let _ = (pszPort, pdm);
    let (Ok(driver), Ok(device)) = (
        opt_str(ctx, pwszDriver, false),
        opt_str(ctx, pwszDevice, false),
    ) else {
        return HDC::null();
    };
    create_dc(ctx, driver, device)
}

// Wine: dlls/gdi32/dc.c CreateICA ("Nothing special yet for ICs": CreateDCA)
#[win32_derive::dllexport(nolock)]
pub fn CreateICA(ctx: &mut Context, pszDriver: u32, pszDevice: u32, pszPort: u32, pdm: u32) -> HDC {
    CreateDCA(ctx, pszDriver, pszDevice, pszPort, pdm)
}

// Wine: dlls/gdi32/dc.c CreateICW ("Nothing special yet for ICs": CreateDCW)
#[win32_derive::dllexport(nolock)]
pub fn CreateICW(ctx: &mut Context, pszDriver: u32, pszDevice: u32, pszPort: u32, pdm: u32) -> HDC {
    CreateDCW(ctx, pszDriver, pszDevice, pszPort, pdm)
}

// Wine: dlls/gdi32/dc.c CreateDCW
#[win32_derive::dllexport(nolock)]
pub fn CreateDCW(
    ctx: &mut Context,
    pwszDriver: u32,
    pwszDevice: u32,
    pszPort: u32,
    pdm: u32,
) -> HDC {
    let _ = (pszPort, pdm);
    let (Ok(driver), Ok(device)) = (
        opt_str(ctx, pwszDriver, true),
        opt_str(ctx, pwszDevice, true),
    ) else {
        return HDC::null();
    };
    create_dc(ctx, driver, device)
}

/// Wine: dlls/gdi32/dc.c ResetDCW -> NtGdiResetDC (unknown DC or WMF DC: NULL with
/// ERROR_INVALID_HANDLE; otherwise returns `hdc`; DEVMODE changes are not applied here).
#[win32_derive::dllexport]
pub fn ResetDCW(_ctx: &mut Context, hdc: HDC, pdm: u32) -> HDC {
    if super::metafile::meta_kind(hdc) == Some(super::metafile::MetaKind::Wmf)
        || gdi32::lock().dcs.get(hdc).is_none()
    {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return HDC::null();
    }
    if pdm != 0 {
        crate::faked::faked!(
            "gdi32",
            "ResetDC: DEVMODE settings are not applied to the DC"
        );
    }
    hdc
}

/// Wine: dlls/gdi32/dc.c ResetDCA (delegates to ResetDCW).
#[win32_derive::dllexport]
pub fn ResetDCA(ctx: &mut Context, hdc: HDC, pdm: u32) -> HDC {
    ResetDCW(ctx, hdc, pdm)
}

/// Wine: dlls/gdi32/objects.c GdiSetBatchLimit (1, the old limit: GDI calls aren't batched).
#[win32_derive::dllexport(nolock)]
pub fn GdiSetBatchLimit(_ctx: &mut Context, dw: u32) -> u32 {
    let _ = dw;
    1
}

/// Wine: dlls/gdi32/objects.c GdiGetBatchLimit (1).
#[win32_derive::dllexport(nolock)]
pub fn GdiGetBatchLimit(_ctx: &mut Context) -> u32 {
    1
}

/// Wine: dlls/gdi32/dc.c GdiFlush (NtGdiFlush: TRUE; nothing is batched here either).
#[win32_derive::dllexport(nolock)]
pub fn GdiFlush(_ctx: &mut Context) -> bool {
    true
}

/// Wine's checks: dlls/gdi32/tests/dc.c test_CreateDC (no driver and no device fails; "display"
/// in either works) and the DC types gdiobj.c and dc.c test with GetObjectType (a memory DC is
/// OBJ_MEMDC, a display DC OBJ_DC).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::gdi32::GetObjectType;

    const OBJ_DC: u32 = 3;
    const OBJ_MEMDC: u32 = 10;

    fn wstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
        for (i, c) in s.encode_utf16().chain([0]).enumerate() {
            ctx.memory.write::<u16>(at + 2 * i as u32, c);
        }
        at
    }

    #[test]
    fn create_dc_and_object_types() {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        assert!(CreateDCW(ctx, 0, 0, 0, 0).is_null());
        let display = wstr(ctx, 0x2000, "display");
        let hdc = CreateDCW(ctx, display, 0, 0, 0);
        assert!(!hdc.is_null());
        assert_eq!(GetObjectType(ctx, hdc), OBJ_DC);
        let dead = wstr(ctx, 0x2100, "deadbeef");
        assert!(!CreateDCW(ctx, display, dead, 0, 0).is_null());
        let dev = wstr(ctx, 0x2200, r"\\.\DISPLAY1");
        assert!(!CreateDCW(ctx, dev, 0, 0, 0).is_null());
        assert!(!CreateDCW(ctx, 0, dev, 0, 0).is_null());
        crate::guest::write_bytes(&mut ctx.memory, 0x2300, b"DISPLAY\0");
        assert!(!CreateDCA(ctx, 0x2300, 0, 0, 0).is_null());

        let mem = gdi32::CreateCompatibleDC(ctx, HDC::null());
        assert_eq!(GetObjectType(ctx, mem), OBJ_MEMDC);
        assert!(GdiFlush(ctx));
        // Wine's GdiSetBatchLimit/GdiGetBatchLimit: 1 (objects.c).
        assert_eq!(GdiSetBatchLimit(ctx, 20), 1);
        assert_eq!(GdiGetBatchLimit(ctx), 1);
    }

    /// Wine's dlls/gdi32/tests/dc.c test_dc_values (the miter limit and an invalid DC's
    /// GetDeviceCaps) and test_DeleteDC (a deleted DC answers no GetDeviceCaps).
    #[test]
    fn miter_limit_and_delete_dc() {
        use crate::gdi32::{
            DeleteDC, GetDeviceCaps, GetDeviceCapsArg, GetMiterLimit, R2, SetMiterLimit, SetROP2,
        };
        const TECHNOLOGY: GetDeviceCapsArg = GetDeviceCapsArg::TECHNOLOGY;
        const DT_RASDISPLAY: i32 = 1;
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        crate::guest::write_bytes(&mut ctx.memory, 0x2300, b"DISPLAY\0");
        let hdc = CreateDCA(ctx, 0x2300, 0, 0, 0);
        assert!(!hdc.is_null());
        let limit = 0x2400;
        let get = |ctx: &Context| ctx.memory.read::<f32>(limit);

        crate::kernel32::set_last_error(0xdeadbeef);
        let bad = HDC::from_raw(0xdeadbeef);
        assert_eq!(GetDeviceCaps(ctx, bad, Ok(TECHNOLOGY)), 0);
        assert_eq!(crate::kernel32::GetLastError(ctx), 6); // ERROR_INVALID_HANDLE

        ctx.memory.write::<f32>(limit, 123.0);
        assert!(GetMiterLimit(ctx, hdc, limit));
        assert_eq!(get(ctx), 10.0);
        ctx.memory.write::<f32>(limit, 456.0);
        assert!(!SetMiterLimit(ctx, hdc, 0.9, limit));
        assert_eq!(get(ctx), 456.0);
        ctx.memory.write::<f32>(limit, 0.0);
        assert!(SetMiterLimit(ctx, hdc, 1.0, limit));
        assert_eq!(get(ctx), 10.0);
        assert!(SetMiterLimit(ctx, hdc, 3.4, limit));
        assert_eq!(get(ctx), 1.0);
        assert!(GetMiterLimit(ctx, hdc, limit));
        assert_eq!(get(ctx), 3.4);
        assert!(SetMiterLimit(ctx, hdc, 3.6, limit));
        assert_eq!(get(ctx), 3.4);
        assert!(GetMiterLimit(ctx, hdc, limit));
        assert_eq!(get(ctx), 3.6);

        // test_DeleteDC
        assert_eq!(GetObjectType(ctx, hdc), OBJ_DC);
        assert_eq!(GetDeviceCaps(ctx, hdc, Ok(TECHNOLOGY)), DT_RASDISPLAY);
        assert!(DeleteDC(ctx, hdc));
        assert_eq!(GetDeviceCaps(ctx, hdc, Ok(TECHNOLOGY)), 0);
        assert!(!DeleteDC(ctx, hdc));

        // dlls/gdi32/dc.c SetROP2: a mode outside R2_BLACK..R2_WHITE is 0, ERROR_INVALID_PARAMETER.
        let mem = gdi32::CreateCompatibleDC(ctx, HDC::null());
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(SetROP2(ctx, mem, Err(0)), 0);
        assert_eq!(crate::kernel32::GetLastError(ctx), 87);
        assert_eq!(SetROP2(ctx, mem, Ok(R2::XORPEN)), R2::COPYPEN as i32);
        assert_eq!(SetROP2(ctx, bad, Ok(R2::XORPEN)), 0);
    }
}
