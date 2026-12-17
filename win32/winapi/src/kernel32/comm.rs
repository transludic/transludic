//! Serial ports and console input, which a program here never has: no COM port opens and the
//! process has no console, so every handle a program passes these is a file or not a handle.
//! The results are Wine 12's for those handles (tools/wineprobe/kernel32_push_missing.c):
//! Wine's Comm functions are DeviceIoControl(IOCTL_SERIAL_*) calls (dlls/kernelbase/file.c),
//! which a file or a bad handle fails, and its console input functions are console ioctls
//! (dlls/kernelbase/console.c), which fail without a console.

#![allow(non_snake_case)]

use runtime::Context;

use super::Object;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INVALID_PARAMETER: u32 = 87;

fn fail(error: u32) -> bool {
    super::set_last_error(error);
    false
}

fn is_file(handle: u32) -> bool {
    matches!(
        super::lock().objects.get(crate::HANDLE::from_raw(handle)),
        Some(Object::File(_))
    )
}

// provenance: wine-informed dlls/kernelbase/file.c DeviceIoControl, dlls/ntdll/unix/serial.c
/// An IOCTL_SERIAL_* request on `handle`: never a serial port, so ERROR_INVALID_HANDLE (Wine:
/// the serial ioctls' tcgetattr/ioctl on a file fails, and a bad handle has no fd), except
/// that the requests the server handles (the timeouts) are ERROR_NOT_SUPPORTED on a file.
fn serial_ioctl(handle: u32, server_side: bool) -> bool {
    if server_side && is_file(handle) {
        return fail(ERROR_NOT_SUPPORTED);
    }
    fail(ERROR_INVALID_HANDLE)
}

// provenance: wine-informed dlls/kernelbase/file.c GetCommState
// Wine: dlls/kernelbase/file.c GetCommState
#[win32_derive::dllexport]
pub fn GetCommState(_ctx: &mut Context, hFile: u32, lpDCB: u32) -> bool {
    if lpDCB == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    serial_ioctl(hFile, false)
}

// provenance: wine-informed dlls/kernelbase/file.c SetCommState
// Wine: dlls/kernelbase/file.c SetCommState
#[win32_derive::dllexport]
pub fn SetCommState(_ctx: &mut Context, hFile: u32, lpDCB: u32) -> bool {
    if lpDCB == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    serial_ioctl(hFile, false)
}

// provenance: wine-informed dlls/kernelbase/file.c SetCommTimeouts
// Wine: dlls/kernelbase/file.c SetCommTimeouts
#[win32_derive::dllexport]
pub fn SetCommTimeouts(_ctx: &mut Context, hFile: u32, lpCommTimeouts: u32) -> bool {
    if lpCommTimeouts == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    serial_ioctl(hFile, true)
}

// provenance: wine-informed dlls/kernelbase/file.c ClearCommError
// Wine: dlls/kernelbase/file.c ClearCommError
#[win32_derive::dllexport]
pub fn ClearCommError(_ctx: &mut Context, hFile: u32, _lpErrors: u32, _lpStat: u32) -> bool {
    serial_ioctl(hFile, false)
}

/// EscapeCommFunction: SETXOFF (1) to CLRBREAK (9); anything else is ERROR_INVALID_PARAMETER
/// before the handle is looked at.
// provenance: wine-informed dlls/kernelbase/file.c EscapeCommFunction
// Wine: dlls/kernelbase/file.c EscapeCommFunction
#[win32_derive::dllexport]
pub fn EscapeCommFunction(_ctx: &mut Context, hFile: u32, dwFunc: u32) -> bool {
    if !(1..=9).contains(&dwFunc) {
        return fail(ERROR_INVALID_PARAMETER);
    }
    serial_ioctl(hFile, false)
}

// provenance: wine-informed dlls/kernelbase/file.c GetCommModemStatus
// Wine: dlls/kernelbase/file.c GetCommModemStatus
#[win32_derive::dllexport]
pub fn GetCommModemStatus(_ctx: &mut Context, hFile: u32, _lpModemStat: u32) -> bool {
    serial_ioctl(hFile, false)
}

// provenance: wine-informed dlls/kernelbase/file.c PurgeComm
// Wine: dlls/kernelbase/file.c PurgeComm
#[win32_derive::dllexport]
pub fn PurgeComm(_ctx: &mut Context, hFile: u32, _dwFlags: u32) -> bool {
    serial_ioctl(hFile, false)
}

// provenance: wine-informed dlls/kernelbase/file.c SetupComm
// Wine: dlls/kernelbase/file.c SetupComm
#[win32_derive::dllexport]
pub fn SetupComm(_ctx: &mut Context, hFile: u32, _dwInQueue: u32, _dwOutQueue: u32) -> bool {
    serial_ioctl(hFile, false)
}

// ---- console input: no console

// provenance: wine-informed dlls/kernelbase/console.c GetNumberOfConsoleInputEvents
// Wine: dlls/kernelbase/console.c GetNumberOfConsoleInputEvents
#[win32_derive::dllexport]
pub fn GetNumberOfConsoleInputEvents(
    ctx: &mut Context,
    hConsoleInput: u32,
    lpcNumberOfEvents: u32,
) -> bool {
    // The records WriteConsoleInputW queued; without a console (or on another handle)
    // ERROR_INVALID_HANDLE, *count untouched (console.rs with_console sets it).
    let Some(n) = super::console::input_count(ctx, hConsoleInput) else {
        return false;
    };
    if !crate::guest::write_bytes(&mut ctx.memory, lpcNumberOfEvents, &n.to_le_bytes()) {
        crate::guest::bad_pointer("GetNumberOfConsoleInputEvents", lpcNumberOfEvents);
        return false;
    }
    true
}

/// PeekConsoleInputA: *count is 0 (Wine stores the ioctl's size, 0, on failure too).
// provenance: wine-informed dlls/kernelbase/console.c PeekConsoleInputW
// Wine: dlls/kernelbase/console.c PeekConsoleInputA
#[win32_derive::dllexport]
pub fn PeekConsoleInputA(
    ctx: &mut Context,
    _hConsoleInput: u32,
    _lpBuffer: u32,
    _nLength: u32,
    lpNumberOfEventsRead: u32,
) -> bool {
    if lpNumberOfEventsRead != 0 {
        ctx.memory.write::<u32>(lpNumberOfEventsRead, 0);
    }
    fail(ERROR_INVALID_HANDLE)
}

/// ReadConsoleA: a length past INT_MAX is ERROR_NOT_ENOUGH_MEMORY with *count untouched (Wine,
/// and Windows before 8; Windows 8 and 10 say ERROR_NOACCESS: console.c test_ReadConsole);
/// otherwise no console input is ever available here: *count 0, FALSE with
/// ERROR_INVALID_HANDLE (as ReadConsoleW). Wine's would block on the console's input.
// provenance: wine-informed dlls/kernelbase/console.c ReadConsoleA
// Wine: dlls/kernelbase/console.c ReadConsoleA
#[win32_derive::dllexport]
pub fn ReadConsoleA(
    ctx: &mut Context,
    _hConsoleInput: u32,
    _lpBuffer: u32,
    nNumberOfCharsToRead: u32,
    lpNumberOfCharsRead: u32,
    _pInputControl: u32,
) -> bool {
    if nNumberOfCharsToRead > i32::MAX as u32 {
        return fail(8); // ERROR_NOT_ENOUGH_MEMORY
    }
    crate::faked::faked!(
        "kernel32",
        "ReadConsoleA: no console input (ERROR_INVALID_HANDLE)"
    );
    if lpNumberOfCharsRead != 0 {
        ctx.memory.write::<u32>(lpNumberOfCharsRead, 0);
    }
    fail(ERROR_INVALID_HANDLE)
}

/// Beep: TRUE (Microsoft's Beep docs). No sound is made. (Without a console Wine's beep ioctl
/// fails and leaves ERROR_INVALID_ACCESS as the last error; Microsoft's Beep doesn't, and comes
/// first.)
// provenance: wine-informed dlls/kernelbase/console.c Beep
// Wine: dlls/kernelbase/console.c Beep
#[win32_derive::dllexport]
pub fn Beep(_ctx: &mut Context, _dwFreq: u32, _dwDuration: u32) -> bool {
    crate::faked::faked!("kernel32", "Beep: no sound");
    true
}
