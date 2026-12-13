//! mciSendStringA (no MCI driver exists here): the answers Wine's dlls/winmm/tests check
//! (mci.c test_mciParser and the auto-open checks, mcicda.c's open of "cdaudio"), and Wine's
//! recorded answer to opening "cdaudio" with no CD drive (deusex-web tools/wineprobe/jksw_misc.c,
//! mci_open_cdaudio ret=266). Where native and Wine differ (a todo_wine), native's value.
//! Wine's checks are adapted with attribution (LGPL-2.1-or-later tests).

use super::*;

const MCIERR_BASE: u32 = 256;
const MCIERR_UNRECOGNIZED_COMMAND: u32 = MCIERR_BASE + 5;
const MCIERR_INVALID_DEVICE_NAME: u32 = MCIERR_BASE + 7;
const MCIERR_CANNOT_LOAD_DRIVER: u32 = MCIERR_BASE + 10;
const MCIERR_MISSING_COMMAND_STRING: u32 = MCIERR_BASE + 11;
const MCIERR_CANNOT_USE_ALL: u32 = MCIERR_BASE + 23;
const MCIERR_MISSING_DEVICE_NAME: u32 = MCIERR_BASE + 36;
const MCIERR_NOTIFY_ON_AUTO_OPEN: u32 = MCIERR_BASE + 44;

const CMD: u32 = 0x3000;
const BUF: u32 = 0x3400;

fn send(ctx: &mut runtime::Context, command: &str) -> u32 {
    assert!(crate::guest::write_cstr(
        &mut ctx.memory,
        CMD,
        command.as_bytes()
    ));
    ctx.memory.write::<u8>(BUF, b'd');
    mciSendStringA(ctx, CMD, BUF, 64, 0)
}

#[test]
fn parser_errors_empty_the_buffer() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    // mci.c: "" MCIERR_MISSING_COMMAND_STRING, "open" MCIERR_MISSING_DEVICE_NAME, both with
    // the error buffer emptied.
    assert_eq!(send(ctx, ""), MCIERR_MISSING_COMMAND_STRING);
    assert_eq!(ctx.memory.read::<u8>(BUF), 0);
    assert_eq!(send(ctx, "open"), MCIERR_MISSING_DEVICE_NAME);
    assert_eq!(ctx.memory.read::<u8>(BUF), 0);
}

#[test]
fn cdaudio_cannot_load_its_driver() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    // mcicda.c accepts MCIERR_CANNOT_LOAD_DRIVER for "open cdaudio ..."; Wine without a CD
    // drive answers it (jksw probe mci_open_cdaudio ret=266), as mciSendCommandA does here.
    assert_eq!(
        send(ctx, "open cdaudio alias c notify shareable"),
        MCIERR_CANNOT_LOAD_DRIVER
    );
    assert_eq!(ctx.memory.read::<u8>(BUF), 0);
    // A command to a device that isn't open auto-opens it and answers the open's error
    // (mci.c "mci auto-open play returned"): Abe's Oddysee's CD volume switch.
    assert_eq!(
        send(ctx, "set cdaudio audio all off"),
        MCIERR_CANNOT_LOAD_DRIVER
    );
    assert_eq!(
        send(ctx, "SET  CDAUDIO audio all on"),
        MCIERR_CANNOT_LOAD_DRIVER
    );
    // With notify, native refuses the auto-open first (mci.c, todo_wine in Wine).
    assert_eq!(send(ctx, "play cdaudio notify"), MCIERR_NOTIFY_ON_AUTO_OPEN);
}

#[test]
fn all_takes_core_verbs_only() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    // mci.c: "status all time format" and "open all" (native; todo_wine) MCIERR_CANNOT_USE_ALL,
    // "cue all" MCIERR_UNRECOGNIZED_COMMAND; the jksw probe's MCI_CLOSE of all: 0.
    assert_eq!(send(ctx, "status all time format"), MCIERR_CANNOT_USE_ALL);
    assert_eq!(send(ctx, "open all"), MCIERR_CANNOT_USE_ALL);
    assert_eq!(send(ctx, "cue all"), MCIERR_UNRECOGNIZED_COMMAND);
    assert_eq!(send(ctx, "close all"), 0);
    assert_eq!(ctx.memory.read::<u8>(BUF), 0);
}

#[test]
fn a_name_that_isnt_an_installed_type_is_invalid() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    // mci.c: "play x" MCIERR_INVALID_DEVICE_NAME; "open notify" the same on native (todo_wine).
    assert_eq!(send(ctx, "play x"), MCIERR_INVALID_DEVICE_NAME);
    assert_eq!(send(ctx, "open notify"), MCIERR_INVALID_DEVICE_NAME);
}
