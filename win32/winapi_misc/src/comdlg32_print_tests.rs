//! PrintDlgA and CommDlgExtendedError with no printer installed. Expected values ported from
//! Wine's dlls/comdlg32/tests/printdlg.c test_PrintDlgA: NULL is CDERR_INITIALIZATION, a size
//! one off either way CDERR_STRUCTSIZE, PD_RETURNDEFAULT with no default printer
//! PDERR_NODEFAULTPRN. Read from Wine's printdlg.c PrintDlgA, not a test: PDERR_RETDEFFAILURE
//! for PD_RETURNDEFAULT with hDevMode or hDevNames set. The dialog case is our own faked
//! choice, not an oracle value: no dialog is shown here, so it fails as PD_RETURNDEFAULT does
//! with no printer (PDERR_NODEFAULTPRN); Wine would open its dialog with an empty list.

use super::*;

const PD: u32 = 0x2000;

fn print_dlg(ctx: &mut Context, size: u32, dev_mode: u32, flags: u32) -> (bool, u32) {
    let mut pd = [0u8; 66];
    pd[0..4].copy_from_slice(&size.to_le_bytes());
    pd[8..12].copy_from_slice(&dev_mode.to_le_bytes());
    pd[20..24].copy_from_slice(&flags.to_le_bytes());
    assert!(crate::guest::write_bytes(&mut ctx.memory, PD, &pd));
    set_extended_error(ctx, 0xdead);
    let ok = PrintDlgA(ctx, PD);
    (ok, CommDlgExtendedError(ctx))
}

#[test]
fn print_dlg_a_as_wine() {
    let mut ctx = crate::test_util::context();
    set_extended_error(&ctx, 0xdead);
    assert!(!PrintDlgA(&mut ctx, 0));
    assert_eq!(CommDlgExtendedError(&mut ctx), 2);
    assert_eq!(print_dlg(&mut ctx, 65, 0, 0), (false, 1));
    assert_eq!(print_dlg(&mut ctx, 67, 0, 0x400), (false, 1));
    assert_eq!(print_dlg(&mut ctx, 66, 0, 0x400), (false, 0x1008));
    assert_eq!(print_dlg(&mut ctx, 66, 0x1234, 0x400), (false, 0x1003));
    // Faked (see above): the refusal is registered and fails as PD_RETURNDEFAULT does.
    assert_eq!(print_dlg(&mut ctx, 66, 0, 0), (false, 0x1008));
}
