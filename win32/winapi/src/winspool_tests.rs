//! OpenPrinterA/W, GetPrinterW, EnumPrintersW and GetDefaultPrinterW (ordinal 203) with no
//! printer installed. Expected values: Wine's dlls/winspool.drv/tests/info.c (test_OpenPrinter:
//! a NULL handle pointer is ERROR_INVALID_PARAMETER, an illegal or empty name
//! ERROR_INVALID_PRINTER_NAME on NT, NULL may be ERROR_INVALID_PARAMETER; test_EnumPrinters with
//! no printers: TRUE, last error 0, needed 0, returned 0; test_GetDefaultPrinter: NULL size
//! ERROR_INVALID_PARAMETER) and Microsoft's GetDefaultPrinter documentation (no default
//! printer: ERROR_FILE_NOT_FOUND). Read from Wine's source, not a test: GetPrinterW's
//! ERROR_INVALID_HANDLE (WINSPOOL_GetOpenedPrinterRegKey) and EnumPrintersW's flag and level
//! errors (WINSPOOL_EnumPrintersW).

use super::*;

const MAGIC_DEAD: u32 = 0xdeadbeef;

fn err(ctx: &mut Context) -> u32 {
    crate::kernel32::GetLastError(ctx)
}

#[test]
fn open_printer_as_wine() {
    let mut ctx = crate::test_util::context();
    let (name, empty, h) = (0x2000, 0x2100, 0x2200);
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        name,
        b"\\\\not\\\\a\\\\printer\0"
    ));
    ctx.memory.write::<u8>(empty, 0);
    let wname = 0x2300;
    for (i, c) in "illegal,name".encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(wname + 2 * i as u32, c);
    }
    ctx.memory.write::<u16>(empty + 0x10, 0);
    type Open = fn(&mut Context, u32, u32, u32) -> bool;
    for (open, name, empty) in [
        (OpenPrinterA as Open, name, empty),
        (OpenPrinterW as Open, wname, empty + 0x10),
    ] {
        crate::kernel32::set_last_error(MAGIC_DEAD);
        assert!(!open(&mut ctx, 0, 0, 0));
        assert_eq!(err(&mut ctx), 87);

        crate::kernel32::set_last_error(MAGIC_DEAD);
        ctx.memory.write::<u32>(h, MAGIC_DEAD);
        assert!(!open(&mut ctx, 0, h, 0));
        assert_eq!(err(&mut ctx), 87);

        // An unknown name: ERROR_INVALID_PRINTER_NAME; an empty one ERROR_INVALID_PARAMETER (a
        // Wine 12 run, tools/wineprobe/tlj_misc1.wine.txt; test_OpenPrinter accepts both).
        for (n, e) in [(name, 1801), (empty, 87)] {
            crate::kernel32::set_last_error(MAGIC_DEAD);
            ctx.memory.write::<u32>(h, MAGIC_DEAD);
            assert!(!open(&mut ctx, n, h, 0));
            assert_eq!(err(&mut ctx), e);
            assert_eq!(ctx.memory.read::<u32>(h), 0);
        }
    }
}

#[test]
fn get_printer_invalid_handle() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<u32>(0x2000, MAGIC_DEAD);
    for h in [0, 1, u32::MAX] {
        crate::kernel32::set_last_error(MAGIC_DEAD);
        assert!(!GetPrinterW(&mut ctx, h, 2, 0, 0, 0x2000));
        assert_eq!(err(&mut ctx), 6);
    }
    assert_eq!(ctx.memory.read::<u32>(0x2000), MAGIC_DEAD);
}

#[test]
fn enum_printers_none_installed() {
    let mut ctx = crate::test_util::context();
    let (buf, needed, num) = (0x2000, 0x2100, 0x2104);
    let reset = |ctx: &mut Context| {
        crate::guest::fill(&mut ctx.memory, buf, 32, 0xaa);
        ctx.memory.write::<[u32; 2]>(needed, [u32::MAX, u32::MAX]);
        crate::kernel32::set_last_error(MAGIC_DEAD);
    };
    // PRINTER_ENUM_LOCAL, level 2, no buffer: TRUE, last error 0, 0 needed and returned.
    reset(&mut ctx);
    assert!(EnumPrintersW(&mut ctx, 2, 0, 2, 0, 0, needed, num));
    assert_eq!(err(&mut ctx), 0);
    assert_eq!(ctx.memory.read::<[u32; 2]>(needed), [0, 0]);
    // With a buffer: zeroed.
    reset(&mut ctx);
    assert!(EnumPrintersW(&mut ctx, 2, 0, 4, buf, 16, needed, num));
    assert_eq!(ctx.memory.read::<[u8; 16]>(buf), [0; 16]);
    assert_eq!(ctx.memory.read::<u8>(buf + 16), 0xaa);
    // PRINTER_ENUM_DEFAULT and PRINTER_ENUM_CONNECTIONS alone: TRUE, last error untouched.
    for flags in [1, 4] {
        reset(&mut ctx);
        assert!(EnumPrintersW(&mut ctx, flags, 0, 2, buf, 16, needed, num));
        assert_eq!(err(&mut ctx), MAGIC_DEAD);
        assert_eq!(ctx.memory.read::<[u32; 2]>(needed), [0, 0]);
    }
    // Neither LOCAL nor NAME: ERROR_INVALID_FLAGS; a bad level: ERROR_INVALID_LEVEL.
    reset(&mut ctx);
    assert!(!EnumPrintersW(&mut ctx, 0x10, 0, 2, 0, 0, needed, num));
    assert_eq!(err(&mut ctx), 1004);
    for level in [0, 3, 6] {
        reset(&mut ctx);
        assert!(!EnumPrintersW(&mut ctx, 8, 0, level, 0, 0, needed, num));
        assert_eq!(err(&mut ctx), 124);
        assert_eq!(ctx.memory.read::<[u32; 2]>(needed), [0, 0]);
    }
}

#[test]
fn get_default_printer_none() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::set_last_error(0);
    assert!(!ordinal203(&mut ctx, 0, 0));
    assert_eq!(err(&mut ctx), 87);
    assert!(!ordinal203(&mut ctx, 0x2000, 0));
    assert_eq!(err(&mut ctx), 87);
    ctx.memory.write::<u32>(0x2100, 64);
    ctx.memory.write::<u16>(0x2000, 0x41);
    crate::kernel32::set_last_error(0);
    assert!(!ordinal203(&mut ctx, 0x2000, 0x2100));
    assert_eq!(err(&mut ctx), 2);
    assert_eq!(ctx.memory.read::<u32>(0x2100), 64);
    assert_eq!(ctx.memory.read::<u16>(0x2000), 0x41);
}
