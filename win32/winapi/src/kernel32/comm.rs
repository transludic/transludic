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

// ---- BuildCommDCB* and GetDefaultCommConfigA

const NOPARITY: u8 = 0;
const ODDPARITY: u8 = 1;
const EVENPARITY: u8 = 2;
const MARKPARITY: u8 = 3;
const SPACEPARITY: u8 = 4;

const ONESTOPBIT: u8 = 0;
const ONE5STOPBITS: u8 = 1;
const TWOSTOPBITS: u8 = 2;

const DCB_SIZE: usize = 28;
const COMMTIMEOUTS_SIZE: usize = 20;

fn set_flag_bits(flags: &mut u32, shift: u32, mask: u32, val: u32) {
    *flags = (*flags & !(mask << shift)) | ((val & mask) << shift);
}

fn parse_start(mut s: &str) -> Option<&str> {
    if s.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("COM")) {
        let rest = s.get(3..)?;
        let first = rest.as_bytes().first().copied()?;
        if !(b'1'..=b'9').contains(&first) {
            return None;
        }
        let digits = rest
            .as_bytes()
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let after = rest.get(digits..)?;
        let next = after.as_bytes().first().copied()?;
        if next != b':' && next != b' ' {
            return None;
        }
        let after = after.trim_start_matches(' ');
        s = if let Some(after_colon) = after.strip_prefix(':') {
            after_colon.trim_start_matches(' ')
        } else {
            after
        };
    } else if s.starts_with(' ') {
        return None;
    }
    Some(s)
}

fn parse_number(s: &str) -> Option<(u32, &str)> {
    let digits = s
        .as_bytes()
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if digits == 0 {
        return None;
    }
    let val = s.get(..digits)?.parse::<u64>().ok()?;
    Some((val as u32, s.get(digits..)?))
}

fn parse_parity(s: &str) -> Option<(u8, &str)> {
    let b = s.as_bytes().first().copied()?;
    let p = match b.to_ascii_lowercase() {
        b'e' => EVENPARITY,
        b'm' => MARKPARITY,
        b'n' => NOPARITY,
        b'o' => ODDPARITY,
        b's' => SPACEPARITY,
        _ => return None,
    };
    Some((p, s.get(1..)?))
}

fn parse_byte_size(s: &str) -> Option<(u8, &str)> {
    let (v, rest) = parse_number(s)?;
    (5..=8).contains(&v).then_some((v as u8, rest))
}

fn parse_stop_bits(s: &str) -> Option<(u8, &str)> {
    if let Some(rest) = s.strip_prefix("1.5") {
        return Some((ONE5STOPBITS, rest));
    }
    let (v, rest) = parse_number(s)?;
    match v {
        1 => Some((ONESTOPBIT, rest)),
        2 => Some((TWOSTOPBITS, rest)),
        _ => None,
    }
}

fn parse_on_off(s: &str) -> Option<(u32, &str)> {
    if s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("on")) {
        Some((1, s.get(2..)?))
    } else if s.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("off")) {
        Some((0, s.get(3..)?))
    } else {
        None
    }
}

fn parse_dtr_rts(s: &str, allow_toggle: bool) -> Option<(u32, &str)> {
    if let Some(r) = parse_on_off(s) {
        return Some(r);
    }
    if s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("hs")) {
        return Some((2, s.get(2..)?));
    }
    if allow_toggle && s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("tg")) {
        return Some((3, s.get(2..)?));
    }
    None
}

fn build_old_dcb(mut s: &str, dcb: &mut [u8; DCB_SIZE]) -> bool {
    let Some((mut baud, rest)) = parse_number(s) else {
        return false;
    };
    baud = match baud {
        11 | 30 | 60 => baud.saturating_mul(10),
        12 | 24 | 48 | 96 => baud.saturating_mul(100),
        19 => 19200,
        other => other,
    };
    s = rest.trim_start_matches(' ');
    let Some(rest) = s.strip_prefix(',') else {
        return false;
    };
    let Some((parity, rest)) = parse_parity(rest.trim_start_matches(' ')) else {
        return false;
    };
    let Some(rest) = rest.trim_start_matches(' ').strip_prefix(',') else {
        return false;
    };
    let Some((byte_size, rest)) = parse_byte_size(rest.trim_start_matches(' ')) else {
        return false;
    };
    let Some(rest) = rest.trim_start_matches(' ').strip_prefix(',') else {
        return false;
    };
    let Some((stop_bits, rest)) = parse_stop_bits(rest.trim_start_matches(' ')) else {
        return false;
    };
    let mut s = rest.trim_start_matches(' ');
    let mut last = 0u8;
    if let Some(after) = s.strip_prefix(',') {
        let after = after.trim_start_matches(' ');
        if let Some(&b) = after.as_bytes().first() {
            last = b;
            s = after.get(1..).unwrap_or("").trim_start_matches(' ');
        } else {
            s = after;
        }
    }
    if !s.is_empty() {
        return false;
    }
    let mut flags = u32::from_le_bytes([dcb[8], dcb[9], dcb[10], dcb[11]]);
    match last {
        0 => {
            set_flag_bits(&mut flags, 8, 1, 0); // fOutX
            set_flag_bits(&mut flags, 9, 1, 0); // fInX
            set_flag_bits(&mut flags, 2, 1, 0); // fOutxCtsFlow
            set_flag_bits(&mut flags, 3, 1, 0); // fOutxDsrFlow
            set_flag_bits(&mut flags, 4, 3, 1); // fDtrControl = ENABLE
            set_flag_bits(&mut flags, 12, 3, 1); // fRtsControl = ENABLE
        }
        b'x' | b'X' => {
            set_flag_bits(&mut flags, 8, 1, 1);
            set_flag_bits(&mut flags, 9, 1, 1);
            set_flag_bits(&mut flags, 2, 1, 0);
            set_flag_bits(&mut flags, 3, 1, 0);
            set_flag_bits(&mut flags, 4, 3, 1);
            set_flag_bits(&mut flags, 12, 3, 1);
        }
        b'p' | b'P' => {
            set_flag_bits(&mut flags, 8, 1, 0);
            set_flag_bits(&mut flags, 9, 1, 0);
            set_flag_bits(&mut flags, 2, 1, 1);
            set_flag_bits(&mut flags, 3, 1, 1);
            set_flag_bits(&mut flags, 4, 3, 2); // HANDSHAKE
            set_flag_bits(&mut flags, 12, 3, 2); // HANDSHAKE
        }
        _ => return false,
    }
    put_u32(dcb, 4, baud);
    put_u32(dcb, 8, flags);
    dcb[18] = byte_size;
    dcb[19] = parity;
    dcb[20] = stop_bits;
    true
}

fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    if let Some(slot) = buf.get_mut(off..off.saturating_add(4)) {
        for (d, s) in slot.iter_mut().zip(v.to_le_bytes()) {
            *d = s;
        }
    }
}

fn build_new_dcb(mut s: &str, dcb: &mut [u8; DCB_SIZE], timeouts: &mut [u32; 5]) -> bool {
    let mut baud_set = false;
    let mut stop_set = false;
    let mut flags = u32::from_le_bytes([dcb[8], dcb[9], dcb[10], dcb[11]]);
    let mut baud = u32::from_le_bytes([dcb[4], dcb[5], dcb[6], dcb[7]]);
    while !s.is_empty() {
        s = s.trim_start_matches(' ');
        if s.is_empty() {
            break;
        }
        let next = if s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("baud=")) {
            baud_set = true;
            let Some((v, r)) = parse_number(s.get(5..).unwrap_or("")) else {
                return false;
            };
            baud = v;
            r
        } else if s
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("parity="))
        {
            let Some((v, r)) = parse_parity(s.get(7..).unwrap_or("")) else {
                return false;
            };
            dcb[19] = v;
            r
        } else if s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data=")) {
            let Some((v, r)) = parse_byte_size(s.get(5..).unwrap_or("")) else {
                return false;
            };
            dcb[18] = v;
            r
        } else if s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("stop=")) {
            stop_set = true;
            let Some((v, r)) = parse_stop_bits(s.get(5..).unwrap_or("")) else {
                return false;
            };
            dcb[20] = v;
            r
        } else if s.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("to=")) {
            let Some((v, r)) = parse_on_off(s.get(3..).unwrap_or("")) else {
                return false;
            };
            *timeouts = [0, 0, 0, 0, if v != 0 { 60000 } else { 0 }];
            r
        } else if s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("xon=")) {
            let Some((v, r)) = parse_on_off(s.get(4..).unwrap_or("")) else {
                return false;
            };
            set_flag_bits(&mut flags, 8, 1, v);
            set_flag_bits(&mut flags, 9, 1, v);
            r
        } else if s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("odsr=")) {
            let Some((v, r)) = parse_on_off(s.get(5..).unwrap_or("")) else {
                return false;
            };
            set_flag_bits(&mut flags, 3, 1, v);
            r
        } else if s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("octs=")) {
            let Some((v, r)) = parse_on_off(s.get(5..).unwrap_or("")) else {
                return false;
            };
            set_flag_bits(&mut flags, 2, 1, v);
            r
        } else if s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("dtr=")) {
            let Some((v, r)) = parse_dtr_rts(s.get(4..).unwrap_or(""), false) else {
                return false;
            };
            set_flag_bits(&mut flags, 4, 3, v);
            r
        } else if s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("rts=")) {
            let Some((v, r)) = parse_dtr_rts(s.get(4..).unwrap_or(""), true) else {
                return false;
            };
            set_flag_bits(&mut flags, 12, 3, v);
            r
        } else if s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("idsr=")) {
            let Some((v, r)) = parse_on_off(s.get(5..).unwrap_or("")) else {
                return false;
            };
            set_flag_bits(&mut flags, 6, 1, v);
            r
        } else {
            return false;
        };
        if !next.is_empty() && !next.starts_with(' ') {
            return false;
        }
        s = next;
    }
    if !stop_set {
        dcb[20] = if baud_set && baud == 110 {
            TWOSTOPBITS
        } else {
            ONESTOPBIT
        };
    }
    put_u32(dcb, 4, baud);
    put_u32(dcb, 8, flags);
    true
}

fn build_comm_dcb_impl(ctx: &mut Context, def: &str, lpDCB: u32, lpCommTimeouts: u32) -> bool {
    let Some(raw_dcb) = crate::guest::bytes(&ctx.memory, lpDCB, DCB_SIZE) else {
        return fail(ERROR_INVALID_PARAMETER);
    };
    let mut dcb = [0u8; DCB_SIZE];
    for (d, &s) in dcb.iter_mut().zip(raw_dcb) {
        *d = s;
    }
    let mut timeouts = [0u32; 5];
    if lpCommTimeouts != 0 {
        let Some(raw_to) = crate::guest::bytes(&ctx.memory, lpCommTimeouts, COMMTIMEOUTS_SIZE)
        else {
            return fail(ERROR_INVALID_PARAMETER);
        };
        for (i, slot) in timeouts.iter_mut().enumerate() {
            let off = i.saturating_mul(4);
            if let Some(arr) = raw_to
                .get(off..off.saturating_add(4))
                .and_then(|b| b.try_into().ok())
            {
                *slot = u32::from_le_bytes(arr);
            }
        }
    }
    let ok = match parse_start(def) {
        None => false,
        Some(rest) if rest.contains(',') => build_old_dcb(rest, &mut dcb),
        Some(rest) => build_new_dcb(rest, &mut dcb, &mut timeouts),
    };
    if !ok {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let _ = crate::guest::write_bytes(&mut ctx.memory, lpDCB, &dcb);
    if lpCommTimeouts != 0 {
        let mut out = [0u8; COMMTIMEOUTS_SIZE];
        for (i, &v) in timeouts.iter().enumerate() {
            put_u32(&mut out, i.saturating_mul(4), v);
        }
        let _ = crate::guest::write_bytes(&mut ctx.memory, lpCommTimeouts, &out);
    }
    true
}

// provenance: wine-informed dlls/kernel32/comm.c BuildCommDCBA
// Wine: dlls/kernel32/comm.c BuildCommDCBA
#[win32_derive::dllexport]
pub fn BuildCommDCBA(ctx: &mut Context, lpDef: u32, lpDCB: u32) -> bool {
    BuildCommDCBAndTimeoutsA(ctx, lpDef, lpDCB, 0)
}

// provenance: wine-informed dlls/kernel32/comm.c BuildCommDCBW
// Wine: dlls/kernel32/comm.c BuildCommDCBW
#[win32_derive::dllexport]
pub fn BuildCommDCBW(ctx: &mut Context, lpDef: u32, lpDCB: u32) -> bool {
    BuildCommDCBAndTimeoutsW(ctx, lpDef, lpDCB, 0)
}

// provenance: wine-informed dlls/kernel32/comm.c BuildCommDCBAndTimeoutsA
// Wine: dlls/kernel32/comm.c BuildCommDCBAndTimeoutsA
#[win32_derive::dllexport]
pub fn BuildCommDCBAndTimeoutsA(
    ctx: &mut Context,
    lpDef: u32,
    lpDCB: u32,
    lpCommTimeouts: u32,
) -> bool {
    if lpDef == 0 || lpDCB == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let def = ctx.memory.read_str(lpDef);
    build_comm_dcb_impl(ctx, &def, lpDCB, lpCommTimeouts)
}

// provenance: wine-informed dlls/kernel32/comm.c BuildCommDCBAndTimeoutsW
// Wine: dlls/kernel32/comm.c BuildCommDCBAndTimeoutsW
#[win32_derive::dllexport]
pub fn BuildCommDCBAndTimeoutsW(
    ctx: &mut Context,
    lpDef: u32,
    lpDCB: u32,
    lpCommTimeouts: u32,
) -> bool {
    if lpDef == 0 || lpDCB == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let def = ctx.memory.read_wstr(lpDef).to_string_lossy();
    build_comm_dcb_impl(ctx, &def, lpDCB, lpCommTimeouts)
}

// provenance: wine-informed dlls/kernel32/comm.c GetDefaultCommConfigA
// Wine: dlls/kernel32/comm.c GetDefaultCommConfigA: no COM ports exist in this environment.
#[win32_derive::dllexport]
pub fn GetDefaultCommConfigA(
    _ctx: &mut Context,
    _lpszName: u32,
    _lpCC: u32,
    _lpdwSize: u32,
) -> bool {
    fail(ERROR_INVALID_PARAMETER)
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

/// PeekConsoleInputA: the queued records, left queued (console_input.rs).
// provenance: wine-informed dlls/kernelbase/console.c PeekConsoleInputA
// Wine: dlls/kernelbase/console.c PeekConsoleInputA (ReadConsoleInputExA, NOREMOVE | NOWAIT)
#[win32_derive::dllexport]
pub fn PeekConsoleInputA(
    ctx: &mut Context,
    hConsoleInput: u32,
    lpBuffer: u32,
    nLength: u32,
    lpNumberOfEventsRead: u32,
) -> bool {
    super::console_input::peek_input_a(ctx, hConsoleInput, lpBuffer, nLength, lpNumberOfEventsRead)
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
