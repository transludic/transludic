//! Display modes: the window is the display, so report a few modes and accept any change.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case, unused_variables)]

use crate::Context;

const ENUM_CURRENT_SETTINGS: u32 = 0xffff_ffff;
const ENUM_REGISTRY_SETTINGS: u32 = 0xffff_fffe;

/// The modes EnumDisplaySettings lists, by index: Direct3D 9's (d3d9::MODES, 640x480 to the
/// 1920x1080 desktop, DESKTOP_SIZE), with the current mode (user32::screen, THESEUS_SCREEN)
/// among them in size order if it isn't one of those.
fn modes() -> Vec<(u32, u32)> {
    let mut modes = crate::d3d9::MODES.to_vec();
    let current = crate::user32::screen();
    if !modes.contains(&current) {
        modes.push(current);
        modes.sort_by_key(|&(w, h)| (w.saturating_mul(h), w));
    }
    modes
}

/// Fill a DEVMODE: `name_units` is the byte size of a 32-character name (32 for A, 64 for W).
fn enum_display_settings(ctx: &mut Context, mode: u32, devmode: u32, name_units: u32) -> bool {
    let (w, h) = match mode {
        // The current mode follows THESEUS_SCREEN (user32::screen); SDL reads it as the desktop.
        ENUM_CURRENT_SETTINGS => {
            let current = crate::user32::screen();
            if current != crate::user32::DESKTOP_SIZE {
                // As GetSystemMetrics: the current mode isn't the desktop window's size yet.
                crate::faked::faked!(
                    "user32",
                    "EnumDisplaySettings(ENUM_CURRENT_SETTINGS): the mode isn't the desktop window's size"
                );
            }
            current
        }
        // The mode stored in the registry: the one the display started in, and since
        // ChangeDisplaySettings changes nothing (the window is the display), the current one.
        // Wine: dlls/win32u/sysparams.c NtUserEnumDisplaySettings, source_get_registry_settings
        ENUM_REGISTRY_SETTINGS => crate::user32::screen(),
        m => match modes().get(m as usize) {
            Some(&mode) => mode,
            None => return false,
        },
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Index 0 is 640x480 (the first mode, not the current one), every index up to the count
    /// is a mode with the current one among them, and past the count there is none.
    #[test]
    fn modes_listed_from_640x480() {
        let mut ctx = crate::test_util::context();
        let dm = 0x2000;
        let size = |ctx: &Context| {
            let tail = dm + 32 + 38 + 32;
            (
                ctx.memory.read::<u32>(tail + 6),
                ctx.memory.read::<u32>(tail + 10),
            )
        };
        assert!(EnumDisplaySettingsA(&mut ctx, 0, 0, dm));
        assert_eq!(size(&ctx), (640, 480));
        let mut seen = Vec::new();
        let mut i = 0;
        while EnumDisplaySettingsA(&mut ctx, 0, i, dm) {
            seen.push(size(&ctx));
            i += 1;
        }
        assert!(seen.contains(&crate::user32::screen()));
        assert!(seen.contains(&crate::user32::DESKTOP_SIZE));
        assert_eq!(seen.len(), modes().len());
    }

    /// Wine's d3d9 tests (dlls/d3d9/tests/device.c START_TEST(device)) read the current and the
    /// registry mode and expect both, the same size.
    #[test]
    fn registry_mode_is_current() {
        let mut ctx = crate::test_util::context();
        let dm = 0x2000;
        let tail = dm + 64 + 38 + 64;
        assert!(EnumDisplaySettingsW(
            &mut ctx,
            0,
            ENUM_REGISTRY_SETTINGS,
            dm
        ));
        let registry = (
            ctx.memory.read::<u32>(tail + 6),
            ctx.memory.read::<u32>(tail + 10),
        );
        assert!(EnumDisplaySettingsW(&mut ctx, 0, ENUM_CURRENT_SETTINGS, dm));
        let current = (
            ctx.memory.read::<u32>(tail + 6),
            ctx.memory.read::<u32>(tail + 10),
        );
        assert_eq!(registry, current);
        assert_eq!(current, crate::user32::screen());
    }
}
