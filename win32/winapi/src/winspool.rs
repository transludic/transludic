// provenance-begin: wine-data/fact dlls/winspool.drv/winspool.drv.spec (export names, argument counts) (borderline: see plans/PROVENANCE_INVENTORY.md)
//! Printing: no printers (statically linked MFC's print support imports these).

use runtime::Context;

#[win32_derive::dllexport]
pub fn ClosePrinter(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("winspool!ClosePrinter", 0x0u32, a0)
}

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
