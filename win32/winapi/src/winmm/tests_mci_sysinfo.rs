// SPDX-License-Identifier: Apache-2.0
//! MCI updates: "capability" verb (replacing "getdevcaps"), MCI_STOP/MCI_PAUSE on
//! MCI_ALL_DEVICE_ID when 0 devices are open, sysinfo string parser, mciGetDeviceIDA,
//! and mciSendCommandW.
// Wine: dlls/winmm/tests/mci.c, dlls/winmm/tests/mcicda.c

use super::*;

const MCIERR_BASE: u32 = 256;
const MCIERR_UNRECOGNIZED_KEYWORD: u32 = MCIERR_BASE + 3;
const MCIERR_UNRECOGNIZED_COMMAND: u32 = MCIERR_BASE + 5;
const MCIERR_INVALID_DEVICE_NAME: u32 = MCIERR_BASE + 7;
const MCIERR_PARAM_OVERFLOW: u32 = MCIERR_BASE + 12;
const MCIERR_BAD_INTEGER: u32 = MCIERR_BASE + 14;
const MCIERR_CANNOT_USE_ALL: u32 = MCIERR_BASE + 23;
const MCIERR_OUTOFRANGE: u32 = MCIERR_BASE + 26;
const MCIERR_FLAGS_NOT_COMPATIBLE: u32 = MCIERR_BASE + 28;
const MCIERR_DEVICE_TYPE_REQUIRED: u32 = MCIERR_BASE + 29;
const MCIERR_DUPLICATE_FLAGS: u32 = MCIERR_BASE + 39;

const CMD: u32 = 0x3000;
const BUF: u32 = 0x3400;
const PARMS: u32 = 0x3800;

fn send(ctx: &mut runtime::Context, command: &str) -> (u32, String) {
    assert!(crate::guest::write_cstr(
        &mut ctx.memory,
        CMD,
        command.as_bytes()
    ));
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        BUF,
        b"SENTINEL\0"
    ));
    let err = mciSendStringA(ctx, CMD, BUF, 64, 0);
    let out = crate::guest::cstr(&ctx.memory, BUF)
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    (err, out)
}

#[test]
fn capability_verb_and_stop_pause_all() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    // "capability" is the MCI_GETDEVCAPS string verb; "getdevcaps" is unrecognized.
    assert_eq!(
        send(ctx, "capability all uses files").0,
        MCIERR_CANNOT_USE_ALL
    );
    assert_eq!(
        send(ctx, "getdevcaps all uses files").0,
        MCIERR_UNRECOGNIZED_COMMAND
    );

    // stop all / pause all succeed (0) when 0 devices are open (mcicda.c:606).
    assert_eq!(send(ctx, "stop all"), (0, String::new()));
    assert_eq!(send(ctx, "pause all"), (0, String::new()));
    assert_eq!(mciSendCommandA(ctx, 0xffff, 0x0808, 0, 0), 0);
    assert_eq!(mciSendCommandA(ctx, 0xffff, 0x0809, 0, 0), 0);
    assert_eq!(mciSendCommandW(ctx, 0xffff, 0x0808, 0, 0), 0);
    assert_eq!(mciSendCommandW(ctx, 0xffff, 0x0809, 0, 0), 0);
}

#[test]
fn mci_get_device_id_a_and_send_command_w() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    assert_eq!(mciGetDeviceIDA(ctx, 0), 0);
    assert!(crate::guest::write_cstr(&mut ctx.memory, CMD, b"all"));
    assert_eq!(mciGetDeviceIDA(ctx, CMD), 0xffff);
    assert!(crate::guest::write_cstr(&mut ctx.memory, CMD, b"ALL"));
    assert_eq!(mciGetDeviceIDA(ctx, CMD), 0xffff);
    assert!(crate::guest::write_cstr(&mut ctx.memory, CMD, b"waveaudio"));
    assert_eq!(mciGetDeviceIDA(ctx, CMD), 0);

    // mciSendCommandW handles MCI_SYSINFO installname and quantity identically to A.
    let out = BUF + 0x100;
    ctx.memory.write::<[u32; 5]>(PARMS, [0, out, 64, 0, 0]);
    assert_eq!(
        mciSendCommandW(ctx, 24000, 0x0810, 0x800, PARMS),
        MCIERR_INVALID_DEVICE_NAME
    );
    ctx.memory.write::<u32>(out, 0xdead_beef);
    ctx.memory.write::<[u32; 5]>(PARMS, [0, out, 4, 0, 0]);
    assert_eq!(
        mciSendCommandW(ctx, 0xffff, 0x0810, 0x100 | 0x200, PARMS),
        0
    );
    assert_eq!(ctx.memory.read::<u32>(out), 0);
}

#[test]
fn sysinfo_string_parser_cases() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    // Known devtypes & "all" succeed with "0".
    assert_eq!(send(ctx, "sysinfo all quantity"), (0, "0".to_string()));
    assert_eq!(send(ctx, "sysinfo all quantity open"), (0, "0".to_string()));
    assert_eq!(
        send(ctx, "sysinfo digitalvideo quantity"),
        (0, "0".to_string())
    );
    assert_eq!(
        send(ctx, "sysinfo digitalvideo quantity open"),
        (0, "0".to_string())
    );
    assert_eq!(
        send(ctx, "sysinfo waveaudio quantity open wait"),
        (0, "0".to_string())
    );

    // "avivideo" and aliases are not MCI_DEVTYPE resource names -> MCIERR_DEVICE_TYPE_REQUIRED.
    assert_eq!(
        send(ctx, "sysinfo avivideo quantity"),
        (MCIERR_DEVICE_TYPE_REQUIRED, String::new())
    );
    assert_eq!(
        send(ctx, "sysinfo mysound quantity open"),
        (MCIERR_DEVICE_TYPE_REQUIRED, String::new())
    );
    assert_eq!(
        send(ctx, "sysinfo nosuchalias quantity open"),
        (MCIERR_DEVICE_TYPE_REQUIRED, String::new())
    );

    // installname: "all" -> CANNOT_USE_ALL, any other -> INVALID_DEVICE_NAME.
    assert_eq!(
        send(ctx, "sysinfo all installname"),
        (MCIERR_CANNOT_USE_ALL, String::new())
    );
    assert_eq!(
        send(ctx, "sysinfo nodev installname"),
        (MCIERR_INVALID_DEVICE_NAME, String::new())
    );
    assert_eq!(
        send(ctx, "sysinfo nodev installname open"),
        (MCIERR_FLAGS_NOT_COMPATIBLE, String::new())
    );

    // name <int>: OUTOFRANGE when 0 devices; missing/non-integer -> BAD_INTEGER.
    assert_eq!(
        send(ctx, "sysinfo all name 1 open"),
        (MCIERR_OUTOFRANGE, String::new())
    );
    assert_eq!(
        send(ctx, "sysinfo all name"),
        (MCIERR_BAD_INTEGER, String::new())
    );
    assert_eq!(
        send(ctx, "sysinfo all name bogus"),
        (MCIERR_BAD_INTEGER, String::new())
    );

    // Missing / unknown / conflicting / duplicate keywords.
    assert_eq!(
        send(ctx, "sysinfo all"),
        (MCIERR_UNRECOGNIZED_KEYWORD, String::new())
    );
    assert_eq!(
        send(ctx, "sysinfo all bogus"),
        (MCIERR_UNRECOGNIZED_KEYWORD, String::new())
    );
    assert_eq!(
        send(ctx, "sysinfo all quantity installname"),
        (MCIERR_FLAGS_NOT_COMPATIBLE, String::new())
    );
    assert_eq!(
        send(ctx, "sysinfo all quantity quantity"),
        (MCIERR_DUPLICATE_FLAGS, String::new())
    );

    // Buffer too small (< 2 bytes) for "0\0" -> MCIERR_PARAM_OVERFLOW.
    assert!(crate::guest::write_cstr(
        &mut ctx.memory,
        CMD,
        b"sysinfo all quantity"
    ));
    assert_eq!(mciSendStringA(ctx, CMD, BUF, 1, 0), MCIERR_PARAM_OVERFLOW);
    // NULL return buffer -> MCIERR_PARAM_OVERFLOW (Wine: dlls/winmm/tests/mci.c:1164).
    assert_eq!(mciSendStringA(ctx, CMD, 0, 0, 0), MCIERR_PARAM_OVERFLOW);
}
