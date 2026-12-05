//! Display modes: the window is the display, so report a few modes and accept any change.

#![allow(non_snake_case, unused_variables)]

use crate::Context;

const MODES: [(u32, u32); 3] = [(640, 480), (800, 600), (1024, 768)];
const ENUM_CURRENT_SETTINGS: u32 = 0xffff_ffff;

/// Fill a DEVMODE: `name_units` is the byte size of a 32-character name (32 for A, 64 for W).
fn enum_display_settings(ctx: &mut Context, mode: u32, devmode: u32, name_units: u32) -> bool {
    let (w, h) = match mode {
        // The current mode follows THESEUS_SCREEN (user32::screen); SDL reads it as the desktop.
        ENUM_CURRENT_SETTINGS => crate::user32::screen(),
        0 => crate::user32::screen(),
        m if (m as usize) < MODES.len() => MODES[m as usize],
        _ => return false,
    };
    let fields = devmode + name_units; // dmSpecVersion
    ctx.memory
        .write::<u32>(fields + 8, 0x0004_0000 | 0x0008_0000 | 0x0010_0000); // BITSPERPEL|PELSWIDTH|PELSHEIGHT
    let tail = fields + 38 + name_units; // after dmFormName: dmLogPixels
    ctx.memory.write::<u32>(tail + 2, 32); // dmBitsPerPel
    ctx.memory.write::<u32>(tail + 6, w);
    ctx.memory.write::<u32>(tail + 10, h);
    ctx.memory.write::<u32>(tail + 18, 60); // dmDisplayFrequency
    true
}

#[win32_derive::dllexport]
pub fn EnumDisplaySettingsA(ctx: &mut Context, device: u32, mode: u32, devmode: u32) -> bool {
    enum_display_settings(ctx, mode, devmode, 32)
}

#[win32_derive::dllexport]
pub fn EnumDisplaySettingsW(ctx: &mut Context, device: u32, mode: u32, devmode: u32) -> bool {
    enum_display_settings(ctx, mode, devmode, 64)
}

#[win32_derive::dllexport]
pub fn ChangeDisplaySettingsA(_ctx: &mut Context, devmode: u32, flags: u32) -> i32 {
    0 // DISP_CHANGE_SUCCESSFUL
}

#[win32_derive::dllexport]
pub fn ChangeDisplaySettingsW(_ctx: &mut Context, devmode: u32, flags: u32) -> i32 {
    0
}

// One monitor (SDL2's display enumeration): HMONITOR 1, the size of the current mode.

const HMONITOR: u32 = 1;

fn monitor_rect() -> (u32, u32) {
    crate::user32::screen()
}

#[win32_derive::dllexport]
pub fn MonitorFromWindow(_ctx: &mut Context, hwnd: u32, dwFlags: u32) -> u32 {
    HMONITOR
}

#[win32_derive::dllexport]
pub fn MonitorFromPoint(_ctx: &mut Context, x: i32, y: i32, dwFlags: u32) -> u32 {
    HMONITOR
}

#[win32_derive::dllexport]
pub fn MonitorFromRect(_ctx: &mut Context, lprc: u32, dwFlags: u32) -> u32 {
    HMONITOR
}

/// MONITORINFO (40 bytes) or MONITORINFOEXW (+ szDevice[32]), by its cbSize.
#[win32_derive::dllexport]
pub fn GetMonitorInfoW(ctx: &mut Context, hMonitor: u32, lpmi: u32) -> bool {
    if hMonitor != HMONITOR {
        return false;
    }
    let size = ctx.memory.read::<u32>(lpmi);
    let (w, h) = monitor_rect();
    for (i, v) in [0, 0, w, h, 0, 0, w, h, 1 /* MONITORINFOF_PRIMARY */]
        .iter()
        .enumerate()
    {
        ctx.memory.write::<u32>(lpmi + 4 + 4 * i as u32, *v);
    }
    if size >= 40 + 64 {
        let name: Vec<u16> = "\\\\.\\DISPLAY1\0".encode_utf16().collect();
        for (i, c) in name.iter().enumerate() {
            ctx.memory.write::<u16>(lpmi + 40 + 2 * i as u32, *c);
        }
    }
    true
}

/// Calls the MONITORENUMPROC once, for the one monitor.
#[win32_derive::dllexport]
pub fn EnumDisplayMonitors(
    ctx: &mut Context,
    hdc: u32,
    lprcClip: u32,
    lpfnEnum: u32,
    dwData: u32,
) -> bool {
    let (w, h) = monitor_rect();
    let rect = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, 16);
    for (i, v) in [0, 0, w, h].iter().enumerate() {
        ctx.memory.write::<u32>(rect + 4 * i as u32, *v);
    }
    let f = ctx.indirect32(lpfnEnum);
    let r = ctx.call_guest(f, &[HMONITOR, 0, rect, dwData]);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, rect);
    let _ = r;
    true
}

/// DISPLAY_DEVICEW (840 bytes): adapter 0 is \\.\DISPLAY1, its monitor 0 is
/// \\.\DISPLAY1\Monitor0; nothing else.
#[win32_derive::dllexport]
pub fn EnumDisplayDevicesW(
    ctx: &mut Context,
    lpDevice: u32,
    iDevNum: u32,
    lpDisplayDevice: u32,
    dwFlags: u32,
) -> bool {
    if iDevNum != 0 {
        return false;
    }
    let (name, desc) = if lpDevice == 0 {
        ("\\\\.\\DISPLAY1", "Theseus display")
    } else {
        ("\\\\.\\DISPLAY1\\Monitor0", "Theseus monitor")
    };
    let put = |ctx: &mut Context, at: u32, s: &str| {
        for (i, c) in s.encode_utf16().chain([0]).enumerate() {
            ctx.memory.write::<u16>(at + 2 * i as u32, c);
        }
    };
    ctx.memory[lpDisplayDevice + 4..][..836].fill(0);
    put(ctx, lpDisplayDevice + 4, name); // DeviceName[32]
    put(ctx, lpDisplayDevice + 68, desc); // DeviceString[128]
    // StateFlags: DISPLAY_DEVICE_ATTACHED_TO_DESKTOP | DISPLAY_DEVICE_PRIMARY_DEVICE (adapter),
    // DISPLAY_DEVICE_ACTIVE | DISPLAY_DEVICE_ATTACHED (monitor).
    let flags = if lpDevice == 0 { 0x1 | 0x4 } else { 0x1 | 0x2 };
    ctx.memory.write::<u32>(lpDisplayDevice + 324, flags);
    true
}

#[win32_derive::dllexport]
pub fn ChangeDisplaySettingsExW(
    _ctx: &mut Context,
    lpszDeviceName: u32,
    lpDevMode: u32,
    hwnd: u32,
    dwflags: u32,
    lParam: u32,
) -> i32 {
    0 // DISP_CHANGE_SUCCESSFUL
}
