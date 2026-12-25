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

// ---- BuildCommDCB* and GetDefaultCommConfigA (MSDN BuildCommDCB / MODE syntax)

const DCB_SIZE: usize = 28;
const COMMTIMEOUTS_SIZE: usize = 20;

const BIT_OUTX_CTS_FLOW: u32 = 1 << 2;
const BIT_OUTX_DSR_FLOW: u32 = 1 << 3;
const DTR_SHIFT: u32 = 4;
const DTR_MASK: u32 = 3 << DTR_SHIFT;
const BIT_DSR_SENSITIVITY: u32 = 1 << 6;
const BIT_OUT_X: u32 = 1 << 8;
const BIT_IN_X: u32 = 1 << 9;
const RTS_SHIFT: u32 = 12;
const RTS_MASK: u32 = 3 << RTS_SHIFT;

struct DcbFields {
    baud: u32,
    flags: u32,
    byte_size: u8,
    parity: u8,
    stop_bits: u8,
}

impl DcbFields {
    fn from_bytes(raw: &[u8]) -> Self {
        let get_u32 = |off: usize| {
            raw.get(off..off.saturating_add(4))
                .and_then(|b| b.try_into().ok())
                .map_or(0, u32::from_le_bytes)
        };
        Self {
            baud: get_u32(4),
            flags: get_u32(8),
            byte_size: raw.get(18).copied().unwrap_or(0),
            parity: raw.get(19).copied().unwrap_or(0),
            stop_bits: raw.get(20).copied().unwrap_or(0),
        }
    }

    fn write_into(&self, dst: &mut [u8; DCB_SIZE]) {
        put_u32(dst, 4, self.baud);
        put_u32(dst, 8, self.flags);
        if let Some(slot) = dst.get_mut(18..21) {
            for (d, s) in slot
                .iter_mut()
                .zip([self.byte_size, self.parity, self.stop_bits])
            {
                *d = s;
            }
        }
    }

    fn set_bit(&mut self, bit: u32, on: bool) {
        if on {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    fn set_dtr(&mut self, mode: u32) {
        self.flags = (self.flags & !DTR_MASK) | ((mode & 3) << DTR_SHIFT);
    }

    fn set_rts(&mut self, mode: u32) {
        self.flags = (self.flags & !RTS_MASK) | ((mode & 3) << RTS_SHIFT);
    }
}

fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    if let Some(slot) = buf.get_mut(off..off.saturating_add(4)) {
        for (d, s) in slot.iter_mut().zip(v.to_le_bytes()) {
            *d = s;
        }
    }
}

fn strip_port_prefix(spec: &str) -> Option<&str> {
    if spec.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("COM")) {
        let after_com = spec.get(3..)?;
        if !after_com
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_digit() && b != b'0')
        {
            return None;
        }
        let rest = after_com.trim_start_matches(|c: char| c.is_ascii_digit());
        if !rest.starts_with(':') && !rest.starts_with(' ') {
            return None;
        }
        let rest = rest.trim_start_matches(' ');
        return Some(match rest.strip_prefix(':') {
            Some(after_colon) => after_colon.trim_start_matches(' '),
            None => rest,
        });
    }
    if spec.starts_with(' ') {
        return None;
    }
    Some(spec)
}

fn decimal_u32(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u64>().ok().map(|v| v as u32)
}

fn decode_parity(s: &str) -> Option<u8> {
    if s.len() != 1 {
        return None;
    }
    match s.as_bytes().first()?.to_ascii_lowercase() {
        b'n' => Some(0), // NOPARITY
        b'o' => Some(1), // ODDPARITY
        b'e' => Some(2), // EVENPARITY
        b'm' => Some(3), // MARKPARITY
        b's' => Some(4), // SPACEPARITY
        _ => None,
    }
}

fn decode_data_bits(s: &str) -> Option<u8> {
    match decimal_u32(s)? {
        v @ 5..=8 => Some(v as u8),
        _ => None,
    }
}

fn decode_stop_bits(s: &str) -> Option<u8> {
    match s {
        "1" => Some(0),   // ONESTOPBIT
        "1.5" => Some(1), // ONE5STOPBITS
        "2" => Some(2),   // TWOSTOPBITS
        _ => None,
    }
}

fn decode_toggle(s: &str) -> Option<bool> {
    if s.eq_ignore_ascii_case("on") {
        Some(true)
    } else if s.eq_ignore_ascii_case("off") {
        Some(false)
    } else {
        None
    }
}

/// Legacy positional syntax: `baud,parity,data,stop[,flow]` (MSDN BuildCommDCB).
fn apply_legacy_spec(spec: &str, dcb: &mut DcbFields) -> bool {
    let parts: Vec<&str> = spec.split(',').map(|p| p.trim_matches(' ')).collect();
    if parts.len() != 4 && parts.len() != 5 {
        return false;
    }
    let Some(raw_baud) = parts.first().and_then(|s| decimal_u32(s)) else {
        return false;
    };
    let baud = match raw_baud {
        11 | 30 | 60 => raw_baud.saturating_mul(10),
        12 | 24 | 48 | 96 => raw_baud.saturating_mul(100),
        19 => 19200,
        other => other,
    };
    let Some(parity) = parts.get(1).and_then(|s| decode_parity(s)) else {
        return false;
    };
    let Some(byte_size) = parts.get(2).and_then(|s| decode_data_bits(s)) else {
        return false;
    };
    let Some(stop_bits) = parts.get(3).and_then(|s| decode_stop_bits(s)) else {
        return false;
    };
    let flow = parts.get(4).copied().unwrap_or("");
    let (xon, hw, line_mode) = if flow.is_empty() {
        (false, false, 1) // ENABLE
    } else if flow.eq_ignore_ascii_case("x") {
        (true, false, 1)
    } else if flow.eq_ignore_ascii_case("p") {
        (false, true, 2) // HANDSHAKE
    } else {
        return false;
    };
    dcb.baud = baud;
    dcb.byte_size = byte_size;
    dcb.parity = parity;
    dcb.stop_bits = stop_bits;
    dcb.set_bit(BIT_OUT_X | BIT_IN_X, xon);
    dcb.set_bit(BIT_OUTX_CTS_FLOW | BIT_OUTX_DSR_FLOW, hw);
    dcb.set_dtr(line_mode);
    dcb.set_rts(line_mode);
    true
}

/// Modern `MODE` key=value syntax: `baud= parity= data= stop= to= xon= odsr= octs= dtr= rts= idsr=`.
fn apply_kv_spec(spec: &str, dcb: &mut DcbFields, timeouts: &mut [u32; 5]) -> bool {
    let mut saw_baud = false;
    let mut saw_stop = false;
    for token in spec.split(' ').filter(|t| !t.is_empty()) {
        let Some((key, val)) = token.split_once('=') else {
            return false;
        };
        match key.to_ascii_lowercase().as_str() {
            "baud" => {
                let Some(v) = decimal_u32(val) else {
                    return false;
                };
                dcb.baud = v;
                saw_baud = true;
            }
            "parity" => {
                let Some(p) = decode_parity(val) else {
                    return false;
                };
                dcb.parity = p;
            }
            "data" => {
                let Some(bits) = decode_data_bits(val) else {
                    return false;
                };
                dcb.byte_size = bits;
            }
            "stop" => {
                let Some(sb) = decode_stop_bits(val) else {
                    return false;
                };
                dcb.stop_bits = sb;
                saw_stop = true;
            }
            "to" => {
                let Some(on) = decode_toggle(val) else {
                    return false;
                };
                *timeouts = [0, 0, 0, 0, if on { 60000 } else { 0 }];
            }
            "xon" => {
                let Some(on) = decode_toggle(val) else {
                    return false;
                };
                dcb.set_bit(BIT_OUT_X | BIT_IN_X, on);
            }
            "odsr" => {
                let Some(on) = decode_toggle(val) else {
                    return false;
                };
                dcb.set_bit(BIT_OUTX_DSR_FLOW, on);
            }
            "octs" => {
                let Some(on) = decode_toggle(val) else {
                    return false;
                };
                dcb.set_bit(BIT_OUTX_CTS_FLOW, on);
            }
            "idsr" => {
                let Some(on) = decode_toggle(val) else {
                    return false;
                };
                dcb.set_bit(BIT_DSR_SENSITIVITY, on);
            }
            "dtr" => {
                let mode = if let Some(on) = decode_toggle(val) {
                    u32::from(on)
                } else if val.eq_ignore_ascii_case("hs") {
                    2
                } else {
                    return false;
                };
                dcb.set_dtr(mode);
            }
            "rts" => {
                let mode = if let Some(on) = decode_toggle(val) {
                    u32::from(on)
                } else if val.eq_ignore_ascii_case("hs") {
                    2
                } else if val.eq_ignore_ascii_case("tg") {
                    3
                } else {
                    return false;
                };
                dcb.set_rts(mode);
            }
            _ => return false,
        }
    }
    if !saw_stop {
        dcb.stop_bits = if saw_baud && dcb.baud == 110 { 2 } else { 0 };
    }
    true
}

fn build_comm_dcb_impl(ctx: &mut Context, def: &str, lpDCB: u32, lpCommTimeouts: u32) -> bool {
    let Some(raw_dcb) = crate::guest::bytes(&ctx.memory, lpDCB, DCB_SIZE) else {
        return fail(ERROR_INVALID_PARAMETER);
    };
    let mut dcb_buf = [0u8; DCB_SIZE];
    for (d, &s) in dcb_buf.iter_mut().zip(raw_dcb) {
        *d = s;
    }
    let mut fields = DcbFields::from_bytes(&dcb_buf);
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
    let ok = match strip_port_prefix(def) {
        None => false,
        Some(rest) if rest.contains(',') => apply_legacy_spec(rest, &mut fields),
        Some(rest) => apply_kv_spec(rest, &mut fields, &mut timeouts),
    };
    if !ok {
        return fail(ERROR_INVALID_PARAMETER);
    }
    fields.write_into(&mut dcb_buf);
    let _ = crate::guest::write_bytes(&mut ctx.memory, lpDCB, &dcb_buf);
    if lpCommTimeouts != 0 {
        let mut out = [0u8; COMMTIMEOUTS_SIZE];
        for (i, &v) in timeouts.iter().enumerate() {
            put_u32(&mut out, i.saturating_mul(4), v);
        }
        let _ = crate::guest::write_bytes(&mut ctx.memory, lpCommTimeouts, &out);
    }
    true
}

// Wine: dlls/kernel32/comm.c BuildCommDCBA
#[win32_derive::dllexport]
pub fn BuildCommDCBA(ctx: &mut Context, lpDef: u32, lpDCB: u32) -> bool {
    BuildCommDCBAndTimeoutsA(ctx, lpDef, lpDCB, 0)
}

// Wine: dlls/kernel32/comm.c BuildCommDCBW
#[win32_derive::dllexport]
pub fn BuildCommDCBW(ctx: &mut Context, lpDef: u32, lpDCB: u32) -> bool {
    BuildCommDCBAndTimeoutsW(ctx, lpDef, lpDCB, 0)
}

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

// Wine: dlls/kernel32/comm.c GetDefaultCommConfigA
#[win32_derive::dllexport]
pub fn GetDefaultCommConfigA(
    _ctx: &mut Context,
    _lpszName: u32,
    _lpCC: u32,
    _lpdwSize: u32,
) -> bool {
    crate::faked::faked!(
        "kernel32",
        "GetDefaultCommConfigA: no serial ports; returns ERROR_INVALID_PARAMETER"
    );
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
