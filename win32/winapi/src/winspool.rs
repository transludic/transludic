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

// provenance-begin: wine-data/fact dlls/winspool.drv/winspool.drv.spec (export names, argument counts) (borderline: see plans/PROVENANCE_INVENTORY.md)
#[win32_derive::dllexport]
pub fn DocumentPropertiesA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) -> u32 {
    crate::unimplemented_call!(
        "winspool!DocumentPropertiesA",
        0xffffffffu32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5
    )
}

#[win32_derive::dllexport]
pub fn OpenPrinterA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("winspool!OpenPrinterA", 0x0u32, a0, a1, a2)
}
// provenance-end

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
}
