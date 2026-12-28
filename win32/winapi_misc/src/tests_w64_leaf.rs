//! A 64-bit program's handles, pointers and structure sizes in setupapi, winspool and oleacc
//! (ticket 3574). Recordings: winapi's gdi32/testdata/layouts3.w64.wine.txt (64-bit), whose
//! rows the tests name. Values are poisoned, so that a stale half shows.

use runtime::Context;

const NAME: u32 = 0x2000;
const OUT: u32 = 0x2100;
const POISON: u64 = 0xcccc_cccc_cccc_cccc;

fn last_error(ctx: &mut Context) -> u32 {
    crate::kernel32::GetLastError(ctx)
}

#[cfg(feature = "x64")]
#[test]
fn open_printer_64() {
    use crate::test_util::call_win64;
    use crate::winspool::*;
    let mut ctx = crate::test_util::context();
    // Row "OpenPrinterA, unknown: 0, upper half written", "last error 1801".
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        NAME,
        b"no such printer\0"
    ));
    for open in [OpenPrinterA_win64, OpenPrinterW_win64] {
        ctx.memory.write::<u64>(OUT, POISON);
        let args = [NAME.into(), OUT.into(), 0];
        assert_eq!(call_win64(&mut ctx, open, &args) as u32, 0);
        assert_eq!(ctx.memory.read::<u64>(OUT), 0);
        assert_eq!(last_error(&mut ctx), 1801);
    }
}

/// SP_DEVINFO_DATA is 32 bytes (row "SP_DEVINFO_DATA: 32 bytes"): that cbSize reaches the
/// enumeration (ERROR_NO_MORE_ITEMS), the 32-bit one doesn't (ERROR_INVALID_USER_BUFFER).
#[cfg(feature = "x64")]
#[test]
fn devinfo_data_size_64() {
    use crate::setupapi::*;
    use crate::test_util::call_win64;
    let mut ctx = crate::test_util::context();
    for (size, error) in [(28u32, 1784), (32, 259)] {
        ctx.memory.write::<u32>(OUT, size);
        let args = [1, 0, OUT.into()];
        let got = call_win64(&mut ctx, SetupDiEnumDeviceInfo_win64, &args);
        assert_eq!(got as u32, 0);
        assert_eq!(last_error(&mut ctx), error, "cbSize {size}");
    }
}

#[cfg(feature = "x64")]
#[test]
fn accessible_object_pointers_64() {
    use crate::oleacc::*;
    use crate::test_util::call_win64;
    const E_NOTIMPL: u32 = 0x8000_4001;
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<u64>(OUT, POISON);
    let args = [0x100, 0, NAME.into(), OUT.into()];
    let got = call_win64(&mut ctx, AccessibleObjectFromWindow_win64, &args);
    assert_eq!(got as u32, E_NOTIMPL);
    assert_eq!(ctx.memory.read::<u64>(OUT), 0);
    ctx.memory.write::<u64>(OUT, POISON);
    let got = call_win64(&mut ctx, CreateStdAccessibleObject_win64, &args);
    assert_eq!(got as u32, E_NOTIMPL);
    assert_eq!(ctx.memory.read::<u64>(OUT), 0);
}

/// Rows "SP_DEVICE_INTERFACE_DATA: 32 bytes", ".Reserved +24 (8)": that cbSize passes the check
/// and the rest is cleared; the 32-bit one is ERROR_INVALID_PARAMETER.
#[cfg(feature = "x64")]
#[test]
fn device_interface_data_64() {
    use crate::setupapi::*;
    use crate::test_util::call_win64;
    let mut ctx = crate::test_util::context();
    for (size, error, rest) in [(28u32, 87, POISON), (32, 259, 0)] {
        assert!(crate::guest::fill(&mut ctx.memory, OUT, 40, 0xcc));
        ctx.memory.write::<u32>(OUT, size);
        let args = [1, 0, NAME.into(), 0, OUT.into()];
        let got = call_win64(&mut ctx, SetupDiEnumDeviceInterfaces_win64, &args);
        assert_eq!(got as u32, 0);
        assert_eq!(last_error(&mut ctx), error, "cbSize {size}");
        assert_eq!(ctx.memory.read::<u64>(OUT + 24), rest);
        assert_eq!(ctx.memory.read::<u64>(OUT + 32), POISON);
    }
}
