//! Printing: no printers (statically linked MFC's print support imports these).

#![allow(non_snake_case, unused_variables)]

use runtime::Context;

/// ClosePrinter: no printer is ever open (OpenPrinterA fails), so every handle is invalid:
/// FALSE, ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/winspool.drv/info.c ClosePrinter
// Wine: dlls/winspool.drv/info.c ClosePrinter
#[win32_derive::dllexport]
pub fn ClosePrinter(_ctx: &mut Context, hPrinter: u32) -> bool {
    crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
    false
}

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_PRINTER_NAME: u32 = 1801;

/// DocumentPropertiesA: -1, the last error left alone, as Wine's for a printer it doesn't
/// have; there are none here.
// provenance: wine-informed dlls/winspool.drv/info.c DocumentPropertiesA
// Wine: dlls/winspool.drv/info.c DocumentPropertiesA (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn DocumentPropertiesA(
    _ctx: &mut Context,
    hWnd: u32,
    hPrinter: u32,
    pDeviceName: u32,
    pDevModeOutput: u32,
    pDevModeInput: u32,
    fMode: u32,
) -> i32 {
    log::warn!("DocumentPropertiesA({hPrinter:#x}): no printers");
    -1
}

/// OpenPrinterA: no printer has the name: FALSE with ERROR_INVALID_PRINTER_NAME and a null
/// handle; no handle pointer, or an empty name, ERROR_INVALID_PARAMETER. A null name opens the
/// print server under Wine; here there is none (refused through faked!).
// provenance: wine-informed dlls/winspool.drv/info.c OpenPrinterA, OpenPrinter2W
// Wine: dlls/winspool.drv/info.c OpenPrinter2W, get_opened_printer_entry (expected values: deusex-web tools/wineprobe/tlj_misc1.wine.txt)
#[win32_derive::dllexport]
pub fn OpenPrinterA(ctx: &mut Context, pPrinterName: u32, phPrinter: u32, pDefault: u32) -> bool {
    if phPrinter == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    ctx.memory.write::<u32>(phPrinter, 0);
    if pPrinterName == 0 {
        crate::faked::faked!(
            "winspool",
            "OpenPrinterA(NULL): no print server handle (Wine opens one)"
        );
        crate::kernel32::set_last_error(ERROR_INVALID_PRINTER_NAME);
        return false;
    }
    let name = ctx.memory.read_str(pPrinterName);
    if name.is_empty() {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    log::warn!("OpenPrinterA({name:?}): no printers");
    crate::kernel32::set_last_error(ERROR_INVALID_PRINTER_NAME);
    false
}

#[cfg(test)]
mod wine_tests {
    // "ClosePrinter(NULL): 0 err 6", "ClosePrinter(-1): 0 err 6", "ClosePrinter(1): 0 err 6":
    // deusex-web tools/wineprobe/misccov_small.wine.txt (Wine 12).
    // provenance: clean tools/wineprobe/misccov_small.c (Wine 12 run outputs)
    #[test]
    fn close_printer_as_wine() {
        let mut ctx = crate::test_util::context();
        for h in [0, u32::MAX, 1] {
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!super::ClosePrinter(&mut ctx, h));
            assert_eq!(crate::kernel32::GetLastError(&mut ctx), 6);
        }
    }

    /// deusex-web tools/wineprobe/tlj_misc1.wine.txt (Wine 12): "OpenPrinterA missing: 0 err
    /// 1801 handle 00000000", "empty: 0 err 87 handle 00000000", "no handle: 0 err 87",
    /// "DocumentPropertiesA missing size: -1 err 3735928559" (the last error untouched).
    // provenance: clean tools/wineprobe/tlj_misc1.c (Wine 12 run outputs)
    #[test]
    fn open_printer_as_wine() {
        let mut ctx = crate::test_util::context();
        let (name, out) = (0x2000, 0x2100);
        crate::guest::write_bytes(&mut ctx.memory, name, b"no such printer\0");
        ctx.memory.write::<u32>(out, 0xdeadbeef);
        crate::kernel32::set_last_error(0xdeadbeef);
        assert!(!super::OpenPrinterA(&mut ctx, name, out, 0));
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1801);
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        crate::guest::write_bytes(&mut ctx.memory, 0x2200, b"\0");
        ctx.memory.write::<u32>(out, 0xdeadbeef);
        assert!(!super::OpenPrinterA(&mut ctx, 0x2200, out, 0));
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 87);
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        crate::kernel32::set_last_error(0xdeadbeef);
        assert!(!super::OpenPrinterA(&mut ctx, name, 0, 0));
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 87);
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(
            super::DocumentPropertiesA(&mut ctx, 0, 0, name, 0, 0, 0),
            -1
        );
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 0xdeadbeef);
    }
}
