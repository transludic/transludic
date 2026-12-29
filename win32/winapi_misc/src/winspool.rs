//! Printing: no printers are installed (statically linked MFC's print support imports these).

#![allow(non_snake_case, unused_variables)]

use runtime::Context;

/// ClosePrinter: no printer is ever open (OpenPrinterA fails), so every handle is invalid:
/// FALSE, ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/winspool.drv/info.c ClosePrinter
// Wine: dlls/winspool.drv/info.c ClosePrinter
#[win32_derive::dllexport]
pub fn ClosePrinter(_ctx: &mut Context, hPrinter: u32) -> bool {
    // Every handle is unknown, as Wine finds any handle no OpenPrinter returned.
    crate::wine_noop!("dlls/winspool.drv/info.c ClosePrinter");
    crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
    false
}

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

/// DocumentPropertiesW: wide counterpart of DocumentPropertiesA; -1 with last error untouched
/// because no printers are installed.
// provenance: wine-informed dlls/winspool.drv/info.c DocumentPropertiesW
// Wine: dlls/winspool.drv/info.c DocumentPropertiesW (no device/printer: -1)
#[win32_derive::dllexport]
pub fn DocumentPropertiesW(
    _ctx: &mut Context,
    hWnd: u32,
    hPrinter: u32,
    pDeviceName: u32,
    pDevModeOutput: u32,
    pDevModeInput: u32,
    fMode: u32,
) -> i32 {
    log::warn!("DocumentPropertiesW({hPrinter:#x}): no printers");
    -1
}

/// GetJobW: no printer handle is ever open, so every call fails with ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/winspool.drv/info.c GetJobW
// Wine: dlls/winspool.drv/info.c GetJobW (get_backend_handle NULL: ERROR_INVALID_HANDLE, FALSE)
#[win32_derive::dllexport]
pub fn GetJobW(
    _ctx: &mut Context,
    hPrinter: u32,
    JobId: u32,
    Level: u32,
    pJob: u32,
    cbBuf: u32,
    pcbNeeded: u32,
) -> bool {
    crate::wine_noop!("dlls/winspool.drv/info.c GetJobW");
    crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
    false
}

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_LEVEL: u32 = 124;
const ERROR_INVALID_FLAGS: u32 = 1004;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_PRINTER_NAME: u32 = 1801;

/// Store a DWORD at `addr` when it is non-NULL (and writable).
fn put_u32(ctx: &mut Context, addr: u32, v: u32) {
    if addr != 0 {
        crate::guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes());
    }
}

/// OpenPrinterA/W: no printer is installed, so no name opens one.
/// - A NULL handle pointer: FALSE, ERROR_INVALID_PARAMETER.
/// - Any printer name, the empty one too: *phPrinter = NULL, FALSE, ERROR_INVALID_PRINTER_NAME
///   (Wine's tests/info.c test_OpenPrinter; for the empty name its NT answer, where Wine 12
///   itself gives ERROR_INVALID_PARAMETER).
/// - NULL (the local print server): Windows and Wine hand out a server handle; here it is
///   refused as Windows 9x did (FALSE, ERROR_INVALID_PARAMETER, which Wine's test accepts),
///   faked: nothing could be done with it but close it.
// provenance: wine-informed dlls/winspool.drv/info.c OpenPrinter2W
// Wine: dlls/winspool.drv/info.c OpenPrinter2W, get_opened_printer_entry; dlls/localspl/provider.c
// fpOpenPrinter, printer_alloc_handle (no such printer: ERROR_INVALID_PRINTER_NAME)
fn open_printer(ctx: &mut Context, name: u32, phPrinter: u32) -> bool {
    if phPrinter == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    // *phPrinter is a HANDLE: 8 bytes in a 64-bit program.
    crate::guest::write_ptr(ctx, phPrinter, 0);
    if name == 0 {
        crate::faked::faked!(
            kind: "refused",
            "winspool",
            "OpenPrinter(NULL): no print server handle (Wine opens one)"
        );
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    // An empty name is no printer either: ERROR_INVALID_PRINTER_NAME, NT's answer as Wine's
    // dlls/winspool.drv/tests/info.c test_OpenPrinter records it ("NT: ERROR_INVALID_PRINTER_NAME,
    // 9x: ERROR_INVALID_PARAMETER"). Microsoft's behaviour is followed; Wine 12 itself gives
    // ERROR_INVALID_PARAMETER (tools/wineprobe/tlj_misc1.wine.txt "OpenPrinterA empty: 0 err 87").
    // Wine also opens its pseudo-printers (",XcvMonitor ...", ",XcvPort ...", port and job
    // names) through localspl; none exist here.
    crate::kernel32::set_last_error(ERROR_INVALID_PRINTER_NAME);
    false
}

// provenance: wine-informed dlls/winspool.drv/info.c OpenPrinterA
// Wine: dlls/winspool.drv/info.c OpenPrinterA (OpenPrinter2A -> OpenPrinter2W)
#[win32_derive::dllexport]
pub fn OpenPrinterA(ctx: &mut Context, pPrinterName: u32, phPrinter: u32, pDefault: u32) -> bool {
    open_printer(ctx, pPrinterName, phPrinter)
}

// provenance: wine-informed dlls/winspool.drv/info.c OpenPrinterW
// Wine: dlls/winspool.drv/info.c OpenPrinterW (OpenPrinter2W)
#[win32_derive::dllexport]
pub fn OpenPrinterW(ctx: &mut Context, pPrinterName: u32, phPrinter: u32, pDefault: u32) -> bool {
    open_printer(ctx, pPrinterName, phPrinter)
}

/// GetPrinterW: no handle names an open printer (OpenPrinter never succeeds): FALSE,
/// ERROR_INVALID_HANDLE, before the level or buffer is looked at; *pcbNeeded untouched.
// provenance: wine-informed dlls/winspool.drv/info.c GetPrinterW
// Wine: dlls/winspool.drv/info.c GetPrinterW (WINSPOOL_GetOpenedPrinterRegKey: no opened
// printer name, ERROR_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn GetPrinterW(
    _ctx: &mut Context,
    hPrinter: u32,
    Level: u32,
    pPrinter: u32,
    cbBuf: u32,
    pcbNeeded: u32,
) -> bool {
    // Every handle is unknown, as Wine finds any handle no OpenPrinter returned.
    crate::wine_noop!("dlls/winspool.drv/info.c GetPrinterW");
    crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
    false
}

/// EnumPrintersW with no printers installed (Wine's registry of printers empty, as in "a
/// regular Wine installation"): the buffer (cbBuf bytes) and both counts zeroed first;
/// PRINTER_ENUM_DEFAULT alone, or PRINTER_ENUM_CONNECTIONS alone, is TRUE at once (last error
/// untouched); without PRINTER_ENUM_LOCAL or PRINTER_ENUM_NAME, ERROR_INVALID_FLAGS; a level
/// other than 1, 2, 4 or 5, ERROR_INVALID_LEVEL; otherwise TRUE, nothing returned, nothing
/// needed, last error 0.
// provenance: wine-informed dlls/winspool.drv/info.c EnumPrintersW
// Wine: dlls/winspool.drv/info.c EnumPrintersW (WINSPOOL_EnumPrintersW)
#[win32_derive::dllexport]
pub fn EnumPrintersW(
    ctx: &mut Context,
    Flags: u32,
    Name: u32,
    Level: u32,
    pPrinterEnum: u32,
    cbBuf: u32,
    pcbNeeded: u32,
    pcReturned: u32,
) -> bool {
    const PRINTER_ENUM_DEFAULT: u32 = 0x1;
    const PRINTER_ENUM_LOCAL: u32 = 0x2;
    const PRINTER_ENUM_CONNECTIONS: u32 = 0x4;
    const PRINTER_ENUM_NAME: u32 = 0x8;
    if pPrinterEnum != 0 {
        crate::guest::fill(&mut ctx.memory, pPrinterEnum, cbBuf as usize, 0);
    }
    put_u32(ctx, pcReturned, 0);
    put_u32(ctx, pcbNeeded, 0);
    if Flags == PRINTER_ENUM_DEFAULT {
        return true;
    }
    let flags = Flags & !PRINTER_ENUM_CONNECTIONS;
    if Flags & PRINTER_ENUM_CONNECTIONS != 0 && flags == 0 {
        return true;
    }
    if flags & (PRINTER_ENUM_LOCAL | PRINTER_ENUM_NAME) == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_FLAGS);
        return false;
    }
    if !matches!(Level, 1 | 2 | 4 | 5) {
        crate::kernel32::set_last_error(ERROR_INVALID_LEVEL);
        return false;
    }
    crate::kernel32::set_last_error(0);
    true
}

/// GetDefaultPrinterW (ordinal 203): there is none. A NULL size pointer is
/// ERROR_INVALID_PARAMETER; otherwise FALSE with ERROR_FILE_NOT_FOUND ("if there is no default
/// printer", Microsoft's GetDefaultPrinter documentation), the buffer and size untouched.
// provenance: wine-informed dlls/winspool.drv/info.c GetDefaultPrinterW
// Wine: dlls/winspool.drv/info.c GetDefaultPrinterW (no [windows] device= entry:
// ERROR_FILE_NOT_FOUND)
#[win32_derive::dllexport]
pub fn ordinal203(_ctx: &mut Context, pszBuffer: u32, pcchBuffer: u32) -> bool {
    crate::kernel32::set_last_error(if pcchBuffer == 0 {
        ERROR_INVALID_PARAMETER
    } else {
        ERROR_FILE_NOT_FOUND
    });
    false
}

#[cfg(test)]
#[path = "winspool_tests.rs"]
mod printer_tests;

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
    /// 1801 handle 00000000", "no handle: 0 err 87", "DocumentPropertiesA missing size: -1 err
    /// 3735928559" (the last error untouched). An empty name: ERROR_INVALID_PRINTER_NAME, NT's
    /// answer as Wine's tests/info.c test_OpenPrinter records it (Wine 12 gives 87; Microsoft's
    /// behaviour is followed).
    // provenance: clean tools/wineprobe/tlj_misc1.c (Wine 12 run outputs), except the empty name's 1801: wine-data dlls/winspool.drv/tests/info.c test_OpenPrinter (its NT note)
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
        crate::kernel32::set_last_error(0xdeadbeef);
        assert!(!super::OpenPrinterA(&mut ctx, 0x2200, out, 0));
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 1801);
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
        assert_eq!(
            super::DocumentPropertiesW(&mut ctx, 0, 0, name, 0, 0, 0),
            -1
        );
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 0xdeadbeef);
        assert!(!super::GetJobW(&mut ctx, 0x1234, 1, 1, 0x2000, 64, 0x2100));
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 6);
    }
}
