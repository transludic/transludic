//! Display DCs (CreateDC) and GdiFlush.

use runtime::Context;

use crate::gdi32::{self, HDC};

/// Wine: dlls/gdi32/dc.c is_display_device: "\\.\DISPLAY<digits>".
fn is_display_device(name: &str) -> bool {
    let prefix = r"\\.\DISPLAY";
    name.len() > prefix.len()
        && name.is_char_boundary(prefix.len())
        && name[..prefix.len()].eq_ignore_ascii_case(prefix)
        && name[prefix.len()..].bytes().all(|b| b.is_ascii_digit())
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
    if driver.is_none() && !display(&device) {
        // get_driver_name(device) found nothing and there is no driver.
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

fn opt_str(ctx: &Context, p: u32, wide: bool) -> Option<String> {
    (p != 0).then(|| {
        if wide {
            ctx.memory.read_wstr(p).to_string_lossy()
        } else {
            ctx.memory.read_str(p).to_string()
        }
    })
}

// Wine: dlls/gdi32/dc.c CreateDCA (to CreateDCW)
#[win32_derive::dllexport]
pub fn CreateDCA(
    ctx: &mut Context,
    pwszDriver: u32,
    pwszDevice: u32,
    pszPort: u32,
    pdm: u32,
) -> HDC {
    let _ = (pszPort, pdm);
    let (driver, device) = (
        opt_str(ctx, pwszDriver, false),
        opt_str(ctx, pwszDevice, false),
    );
    create_dc(ctx, driver, device)
}

// Wine: dlls/gdi32/dc.c CreateDCW
#[win32_derive::dllexport]
pub fn CreateDCW(
    ctx: &mut Context,
    pwszDriver: u32,
    pwszDevice: u32,
    pszPort: u32,
    pdm: u32,
) -> HDC {
    let _ = (pszPort, pdm);
    let (driver, device) = (
        opt_str(ctx, pwszDriver, true),
        opt_str(ctx, pwszDevice, true),
    );
    create_dc(ctx, driver, device)
}

/// Wine: dlls/gdi32/objects.c GdiSetBatchLimit (1, the old limit: GDI calls aren't batched).
#[win32_derive::dllexport]
pub fn GdiSetBatchLimit(_ctx: &mut Context, dw: u32) -> u32 {
    let _ = dw;
    1
}

/// Wine: dlls/gdi32/objects.c GdiGetBatchLimit (1).
#[win32_derive::dllexport]
pub fn GdiGetBatchLimit(_ctx: &mut Context) -> u32 {
    1
}

/// Wine: dlls/gdi32/dc.c GdiFlush (NtGdiFlush: TRUE; nothing is batched here either).
#[win32_derive::dllexport]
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
}
