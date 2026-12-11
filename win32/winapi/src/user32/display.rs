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
            if current != crate::user32::desktop_size() {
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
    // Wine: dlls/win32u/sysparams.c NtUserEnumDisplayDevices (display_device): a NULL info or
    // a cb of 0 fails; then each field is written only when cb covers it, the rest left as they
    // were (issue 1021: all 836 bytes were zeroed whatever cb said, and NULL was written to).
    if lpDisplayDevice == 0 {
        return false;
    }
    let Some(cb) = crate::guest::user_bytes(&ctx.memory, lpDisplayDevice, 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
    else {
        crate::guest::bad_pointer("EnumDisplayDevicesW", lpDisplayDevice);
        return false;
    };
    if cb == 0 {
        return false;
    }
    let device = if lpDevice == 0 {
        None
    } else {
        // (An unreadable name: Windows faults reading it; FALSE here, issue 1022.)
        let Some(d) = super::guestmem::str_w(&ctx.memory, lpDevice) else {
            crate::guest::bad_pointer("EnumDisplayDevicesW", lpDevice);
            return false;
        };
        Some(d)
    };
    let Some((name, desc, flags)) = display_device(device.as_deref(), iDevNum) else {
        return false;
    };
    // (DISPLAY_DEVICEW: cb, DeviceName[32] at 4, DeviceString[128] at 68, StateFlags at 324,
    // DeviceID[128] at 328, DeviceKey[128] at 584; 840 bytes.)
    let at = |off: u32| lpDisplayDevice.wrapping_add(off);
    let put = |ctx: &mut Context, to: u32, s: &str| {
        let units: Vec<u8> = s
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        crate::guest::write_user(&mut ctx.memory, to, &units)
    };
    let mut ok = true;
    if cb >= 4 + 64 {
        ok &= put(ctx, at(4), name);
    }
    if cb >= 68 + 256 {
        ok &= put(ctx, at(68), desc);
    }
    if cb >= 324 + 4 {
        ok &= crate::guest::write_user(&mut ctx.memory, at(324), &flags.to_le_bytes());
    }
    if cb >= 328 + 256 {
        crate::faked::faked!(
            "user32",
            "EnumDisplayDevices: DeviceID and DeviceKey are empty"
        );
        ok &= put(ctx, at(328), "");
    }
    if cb >= 584 + 256 {
        ok &= put(ctx, at(584), "");
    }
    if !ok {
        crate::guest::bad_pointer("EnumDisplayDevicesW", lpDisplayDevice);
        return false;
    }
    true
}

/// The display device a name or index gives (Wine: dlls/win32u/sysparams.c
/// NtUserEnumDisplayDevices): with no device, the adapters (\\.\DISPLAY1 only); with an
/// adapter's name, its monitors (\\.\DISPLAY1\Monitor0 only). (DeviceName, DeviceString,
/// StateFlags) or None.
fn display_device(device: Option<&str>, index: u32) -> Option<(&'static str, &'static str, u32)> {
    match device {
        None | Some("") if index == 0 => Some((
            "\\\\.\\DISPLAY1",
            // The GPU's name: Wine's when no driver names one.
            "Wine Adapter",
            // DISPLAY_DEVICE_ATTACHED_TO_DESKTOP | DISPLAY_DEVICE_PRIMARY_DEVICE
            0x1 | 0x4,
        )),
        Some(d) if index == 0 && d.eq_ignore_ascii_case("\\\\.\\DISPLAY1") => Some((
            "\\\\.\\DISPLAY1\\Monitor0",
            "Generic Non-PnP Monitor",
            // DISPLAY_DEVICE_ATTACHED | DISPLAY_DEVICE_ACTIVE
            0x2 | 0x1,
        )),
        _ => None,
    }
}

/// Wine: dlls/user32/sysparams.c EnumDisplayDevicesA (EnumDisplayDevicesW, then the names in
/// the ANSI code page): DeviceName, DeviceString and StateFlags always, DeviceID and DeviceKey
/// when cb has room for them (left empty here: no device registry, faked).
#[win32_derive::dllexport]
pub fn EnumDisplayDevicesA(
    ctx: &mut Context,
    lpDevice: u32,
    iDevNum: u32,
    lpDisplayDevice: u32,
    _dwFlags: u32,
) -> bool {
    if lpDisplayDevice == 0 {
        return false;
    }
    let device = if lpDevice == 0 {
        None
    } else {
        // (An unreadable name: Windows faults reading it; FALSE here, issue 1022.)
        let Some(d) = super::guestmem::str_a(&ctx.memory, lpDevice) else {
            crate::guest::bad_pointer("EnumDisplayDevicesA", lpDevice);
            return false;
        };
        Some(d)
    };
    let Some((name, string, flags)) = display_device(device.as_deref(), iDevNum) else {
        return false;
    };
    let Some(cb) = crate::guest::user_bytes(&ctx.memory, lpDisplayDevice, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
    else {
        crate::guest::bad_pointer("EnumDisplayDevicesA", lpDisplayDevice);
        return false;
    };
    let put = |ctx: &mut Context, at: u32, len: usize, s: &str| {
        let mut bytes = vec![0u8; len];
        for (d, c) in bytes.iter_mut().zip(s.bytes().take(len.saturating_sub(1))) {
            *d = c;
        }
        crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
    };
    put(ctx, lpDisplayDevice.wrapping_add(4), 32, name); // DeviceName[32]
    put(ctx, lpDisplayDevice.wrapping_add(36), 128, string); // DeviceString[128]
    let _ = crate::guest::write_user(
        &mut ctx.memory,
        lpDisplayDevice.wrapping_add(164),
        &flags.to_le_bytes(),
    );
    if cb >= 168 + 128 {
        crate::faked::faked!(
            "user32",
            "EnumDisplayDevices: DeviceID and DeviceKey are empty"
        );
    }
    if cb >= 168 + 128 {
        put(ctx, lpDisplayDevice.wrapping_add(168), 128, ""); // DeviceID[128]
    }
    if cb >= 296 + 128 {
        put(ctx, lpDisplayDevice.wrapping_add(296), 128, ""); // DeviceKey[128]
    }
    true
}

/// Wine: dlls/user32/sysparams.c ChangeDisplaySettingsExA (to ...ExW): the window is the
/// display here, so a mode change changes nothing and succeeds (faked: Wine switches the mode).
#[win32_derive::dllexport]
pub fn ChangeDisplaySettingsExA(
    _ctx: &mut Context,
    _lpszDeviceName: u32,
    lpDevMode: u32,
    _hwnd: u32,
    _dwflags: u32,
    _lParam: u32,
) -> i32 {
    if lpDevMode != 0 {
        crate::faked::faked!(
            "user32",
            "ChangeDisplaySettingsEx: the display mode isn't changed"
        );
    }
    0 // DISP_CHANGE_SUCCESSFUL
}

/// Wine: dlls/user32/sysparams.c ChangeDisplaySettingsExW (win32u
/// NtUserChangeDisplaySettings): the window is the display here, so a mode change changes
/// nothing and succeeds (faked: Wine switches the mode).
#[win32_derive::dllexport]
pub fn ChangeDisplaySettingsExW(
    _ctx: &mut Context,
    _lpszDeviceName: u32,
    lpDevMode: u32,
    _hwnd: u32,
    _dwflags: u32,
    _lParam: u32,
) -> i32 {
    if lpDevMode != 0 {
        crate::faked::faked!(
            "user32",
            "ChangeDisplaySettingsEx: the display mode isn't changed"
        );
    }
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

#[cfg(test)]
mod device_tests {
    use super::*;

    /// Wine's dlls/user32/tests/monitor.c test_enumdisplaydevices (its shape: adapter 0 is
    /// \\.\DISPLAY1, attached to the desktop and primary; its monitor 0 is
    /// \\.\DISPLAY1\Monitor0, attached and active; no adapter 1) through EnumDisplayDevicesA, and
    /// the names win32u gives (sysparams.c: "Wine Adapter" for a GPU no driver names, "Generic
    /// Non-PnP Monitor").
    #[test]
    fn enum_display_devices_a() {
        let mut ctx = crate::test_util::context();
        let (dd, dev) = (0x3000, 0x2000);
        ctx.memory.write::<u32>(dd, 424);
        assert!(EnumDisplayDevicesA(&mut ctx, 0, 0, dd, 0));
        assert_eq!(ctx.memory.read_str(dd + 4).to_string(), r"\\.\DISPLAY1");
        assert_eq!(ctx.memory.read_str(dd + 36).to_string(), "Wine Adapter");
        assert_eq!(ctx.memory.read::<u32>(dd + 164), 0x5);
        assert!(!EnumDisplayDevicesA(&mut ctx, 0, 1, dd, 0));
        crate::guest::write_bytes(&mut ctx.memory, dev, b"\\\\.\\DISPLAY1\0");
        assert!(EnumDisplayDevicesA(&mut ctx, dev, 0, dd, 0));
        assert_eq!(
            ctx.memory.read_str(dd + 4).to_string(),
            r"\\.\DISPLAY1\Monitor0"
        );
        assert_eq!(ctx.memory.read::<u32>(dd + 164), 0x3);
        assert!(!EnumDisplayDevicesA(&mut ctx, dev, 1, dd, 0));
        assert_eq!(ChangeDisplaySettingsExA(&mut ctx, 0, 0, 0, 0, 0), 0);
    }
}
