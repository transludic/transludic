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

/// The display mode ChangeDisplaySettings set (width, height, bits per pixel); None: the
/// registry's (`screen()`, 32 bits). State only (ddmode step 1): the canvas doesn't follow it yet.
static MODE: std::sync::Mutex<Option<(u32, u32, u32)>> = std::sync::Mutex::new(None);

/// The current display mode: (width, height, bits per pixel).
pub fn display_mode() -> (u32, u32, u32) {
    let set = *MODE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    set.unwrap_or_else(registry_mode)
}

/// The mode ChangeDisplaySettings(CDS_UPDATEREGISTRY) stored in the registry; None: the one
/// the display started in (`screen()`, 32 bits).
static REGISTRY: std::sync::Mutex<Option<(u32, u32, u32)>> = std::sync::Mutex::new(None);

/// The registry's mode: CDS_UPDATEREGISTRY's, else `screen()` at 32 bits per pixel.
pub fn registry_mode() -> (u32, u32, u32) {
    let stored = *REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    stored.unwrap_or_else(start_mode)
}

/// The mode the display started in: `screen()` at 32 bits per pixel.
fn start_mode() -> (u32, u32, u32) {
    let (w, h) = crate::user32::screen();
    (w, h, 32)
}

/// CDS_UPDATEREGISTRY: `mode` becomes the registry's (what ChangeDisplaySettings(NULL) and
/// ENUM_REGISTRY_SETTINGS answer) while the current mode stays as it is. Wine:
/// dlls/win32u/sysparams.c apply_display_settings writing the registry settings; ddraw1.c
/// test_coop_level_mode_set_multi (3893-3917): a ddraw object's release and RestoreDisplayMode
/// put back the registry's mode as changed since.
fn set_registry_mode(mode: (u32, u32, u32)) {
    let current = display_mode();
    let start = start_mode();
    *REGISTRY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(mode).filter(|&m| m != start);
    *MODE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some(current).filter(|&m| m != registry_mode());
}

/// Whether (width, height, bits per pixel) is a mode the display has (EnumDisplaySettings'
/// sizes; 8, 16 or 32 bits).
pub fn mode_supported(mode: (u32, u32, u32)) -> bool {
    modes().contains(&(mode.0, mode.1)) && matches!(mode.2, 8 | 16 | 32)
}

/// Make `mode` the display mode (None: the registry's); whether the mode changed. The caller
/// sends WM_DISPLAYCHANGE (broadcast_display_change) once its windows are where the mode puts
/// them, as Wine's DirectDraw device window is resized before the program sees the message.
pub fn set_mode(mode: Option<(u32, u32, u32)>) -> bool {
    let before = display_mode();
    // The mode restored: the host canvas follows the window's client area again at its next
    // sizing (Window::mode_canvas).
    if mode.is_none()
        && let Some(w) = crate::user32::lock().window.as_mut()
    {
        w.mode_canvas = false;
    }
    *MODE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        mode.filter(|m| *m != registry_mode());
    let changed = display_mode() != before;
    if changed {
        // Wine: server/window.c: the desktop's resize resets the cursor clip rect.
        super::cursor_clip::reset_clip_cursor();
        crate::user32::gamma::mode_changed();
    }
    changed
}

/// WM_DISPLAYCHANGE (bits per pixel, MAKELPARAM(width, height) of the current mode) to every
/// top-level window. Wine: dlls/win32u/sysparams.c display_mode_changed(TRUE):
/// send_message_timeout(HWND_BROADCAST, WM_DISPLAYCHANGE, ...). Wine sends it after every
/// applied change; here only after one that changed the mode (set_mode's answer), so a program
/// restoring the mode it already has gets no message.
pub fn broadcast_display_change(ctx: &mut Context) {
    const WM_DISPLAYCHANGE: u32 = 0x7e;
    let (w, h, bpp) = display_mode();
    let lparam = (h & 0xffff) << 16 | (w & 0xffff);
    for hwnd in super::wnd::top_level_windows() {
        super::wnd::send_to_window(ctx, hwnd, WM_DISPLAYCHANGE, bpp, lparam);
    }
}

const DM_BITSPERPEL: u32 = 0x0004_0000;
const DM_PELSWIDTH: u32 = 0x0008_0000;
const DM_PELSHEIGHT: u32 = 0x0010_0000;
const CDS_UPDATEREGISTRY: u32 = 0x1;
const CDS_TEST: u32 = 0x2;
const CDS_NORESET: u32 = 0x1000_0000;
const DISP_CHANGE_SUCCESSFUL: i32 = 0;
const DISP_CHANGE_BADMODE: i32 = -2;
const DISP_CHANGE_BADPARAM: i32 = -5;

/// ChangeDisplaySettings(Ex)A/W's work. `name_units`: dmDeviceName's size (32 A, 64 W).
// Wine: dlls/win32u/sysparams.c NtUserChangeDisplaySettings: no devmode (or one naming no
// field) is the registry mode; a field left out (or 0) keeps the current value; a mode the
// adapter lacks is DISP_CHANGE_BADMODE; CDS_TEST and CDS_NORESET change nothing.
/// Wine: dlls/user32/sysparams.c ChangeDisplaySettingsA/W: `devmode->dmDriverExtra = 0` (the
/// caller's DEVMODE: the WORD after dmDeviceName, dmSpecVersion, dmDriverVersion and dmSize)
/// before ChangeDisplaySettingsEx. Wine monitor.c test_ChangeDisplaySettingsEx.
fn reset_driver_extra(ctx: &mut Context, devmode: u32, name_units: u32) {
    if devmode != 0 {
        let at = devmode.wrapping_add(name_units).wrapping_add(6);
        if crate::Ptr::<u16>::new(at)
            .write(&mut ctx.memory, 0)
            .is_none()
        {
            crate::guest::bad_pointer("ChangeDisplaySettings", devmode);
        }
    }
}

fn change_display_settings(ctx: &mut Context, devmode: u32, name_units: u32, flags: u32) -> i32 {
    let target = if devmode == 0 {
        None
    } else {
        let fields = devmode.wrapping_add(name_units); // dmSpecVersion
        let tail = fields.wrapping_add(38).wrapping_add(name_units); // dmLogPixels
        // Wine: dlls/user32/sysparams.c ChangeDisplaySettingsExW: dmSize must be at least
        // FIELD_OFFSET(DEVMODEW, dmICMMethod) (188); ChangeDisplaySettingsExA accepts 0.
        if name_units == 64 {
            let Some(dm_size) = crate::Ptr::<u16>::new(fields.wrapping_add(4)).read(&ctx.memory)
            else {
                crate::guest::bad_pointer("ChangeDisplaySettingsW", devmode);
                return DISP_CHANGE_BADMODE;
            };
            if dm_size < 188 {
                return DISP_CHANGE_BADMODE;
            }
        }
        let Some(dm_fields) = crate::Ptr::<u32>::new(fields.wrapping_add(8)).read(&ctx.memory)
        else {
            crate::guest::bad_pointer("ChangeDisplaySettings", devmode);
            return DISP_CHANGE_BADMODE;
        };
        let field = |ctx: &Context, flag: u32, ofs: u32| -> u32 {
            if dm_fields & flag == 0 {
                0
            } else {
                crate::Ptr::<u32>::new(tail.wrapping_add(ofs))
                    .read(&ctx.memory)
                    .unwrap_or(0)
            }
        };
        let (bpp, w, h, freq) = (
            field(ctx, DM_BITSPERPEL, 2),
            field(ctx, DM_PELSWIDTH, 6),
            field(ctx, DM_PELSHEIGHT, 10),
            field(ctx, DM_DISPLAYFREQUENCY, 18),
        );
        // Wine: dlls/win32u/sysparams.c change_display_settings: DM_POSITION + DM_PELSWIDTH=0 +
        // DM_PELSHEIGHT=0 is a monitor detach request (succeeds as no-op on the sole primary).
        let is_detach = (dm_fields & (DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT))
            == (DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT)
            && w == 0
            && h == 0;
        if is_detach {
            return DISP_CHANGE_SUCCESSFUL;
        }
        // Wine: dlls/win32u/sysparams.c find_display_mode / source_get_full_mode:
        // DM_BITSPERPEL with 0 matches any depth (keep current depth);
        // DM_DISPLAYFREQUENCY with 0 or 1 is the hardware default (compare only when > 1).
        if (dm_fields & DM_PELSWIDTH != 0 && w == 0)
            || (dm_fields & DM_PELSHEIGHT != 0 && h == 0)
            || (dm_fields & DM_DISPLAYFREQUENCY != 0 && freq > 1 && freq != 60)
        {
            return DISP_CHANGE_BADMODE;
        }
        if (bpp, w, h) == (0, 0, 0) {
            None
        } else {
            let (cw, ch, cb) = display_mode();
            let mode = (
                if w == 0 { cw } else { w },
                if h == 0 { ch } else { h },
                if bpp == 0 { cb } else { bpp },
            );
            if !mode_supported(mode) {
                return DISP_CHANGE_BADMODE;
            }
            Some(mode)
        }
    };
    if flags & CDS_TEST != 0 {
        return DISP_CHANGE_SUCCESSFUL;
    }
    if flags & CDS_UPDATEREGISTRY != 0 {
        if let Some(mode) = target {
            set_registry_mode(mode);
        }
    }
    if flags & CDS_NORESET != 0 {
        return DISP_CHANGE_SUCCESSFUL;
    }
    if set_mode(target) {
        broadcast_display_change(ctx);
    }
    // The screen stays at the start mode whatever the registry says, so any other mode is
    // faked (one CDS_UPDATEREGISTRY stored and ChangeDisplaySettings(NULL) applied included).
    if display_mode() != start_mode() {
        // Wine changes the screen; here the canvas doesn't follow yet (ddmode step 1).
        crate::faked::faked!(
            "user32",
            "ChangeDisplaySettings: the mode is recorded (EnumDisplaySettings reports it) but the screen isn't resized"
        );
    }
    DISP_CHANGE_SUCCESSFUL
}

/// The adapter EnumDisplaySettings(Ex) names: NULL (the primary) or \\.\DISPLAY1, the only
/// one (EnumDisplayDevices); a monitor's name (\\.\DISPLAY1\Monitor0) or anything else is no
/// adapter. An empty name is the primary too. Wine: dlls/win32u/sysparams.c
/// NtUserEnumDisplaySettings (find_source: the primary for NULL or an empty name, else FALSE
/// with the last error unchanged).
fn settings_device_ok(ctx: &Context, device: u32, wide: bool) -> bool {
    if device == 0 {
        return true;
    }
    let name = if wide {
        super::guestmem::str_w(&ctx.memory, device)
    } else {
        super::guestmem::str_a(&ctx.memory, device)
    };
    // An empty name is the primary, as NULL (find_source: name->Length == 0).
    name.is_some_and(|n| n.is_empty() || n.eq_ignore_ascii_case("\\\\.\\DISPLAY1"))
}

const DM_POSITION: u32 = 0x20;
const DM_DISPLAYORIENTATION: u32 = 0x80;
const DM_DISPLAYFLAGS: u32 = 0x20_0000;
const DM_DISPLAYFREQUENCY: u32 = 0x40_0000;
/// A listed mode's fields (Wine: dlls/win32u/sysparams.c's default modes).
const MODE_FIELDS: u32 = DM_DISPLAYORIENTATION
    | DM_BITSPERPEL
    | DM_PELSWIDTH
    | DM_PELSHEIGHT
    | DM_DISPLAYFLAGS
    | DM_DISPLAYFREQUENCY;
const DM_SPECVERSION: u16 = 0x401;

/// Fill a DEVMODE: `name_units` is the byte size of a 32-character name (32 for A, 64 for W).
/// Wine: dlls/win32u/sysparams.c NtUserEnumDisplaySettings: dmSpecVersion and dmDriverVersion
/// DM_SPECVERSION, dmSize offsetof(DEVMODE, dmICMMethod) (124 A, 188 W) whatever it was (the
/// caller's dmSize isn't checked), dmDriverExtra 0; the current and registry settings have
/// DM_POSITION (0,0, the primary's place) besides a mode's fields (user32 tests sysparams.c
/// test_EnumDisplaySettings: setting_fields). Nothing past dmSize is written.
fn enum_display_settings(
    ctx: &mut Context,
    device: u32,
    mode: u32,
    devmode: u32,
    name_units: u32,
    ex: bool,
) -> bool {
    if !settings_device_ok(ctx, device, name_units == 64) {
        return false;
    }
    let mut bpp = 32;
    let mut fields = MODE_FIELDS;
    let (w, h) = match mode {
        // The current mode: ChangeDisplaySettings' if one is set, else THESEUS_SCREEN
        // (user32::screen); SDL reads it as the desktop.
        ENUM_CURRENT_SETTINGS => {
            let (cw, ch, cb) = display_mode();
            bpp = cb;
            fields |= DM_POSITION;
            let current = (cw, ch);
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
        ENUM_REGISTRY_SETTINGS => {
            let (rw, rh, rb) = registry_mode();
            bpp = rb;
            fields |= DM_POSITION;
            (rw, rh)
        }
        m => match modes().get(m as usize) {
            Some(&mode) => mode,
            None => return false,
        },
    };
    let spec = devmode.wrapping_add(name_units); // dmSpecVersion
    let full_size: u16 = if name_units == 64 { 188 } else { 124 };
    let tail = spec.wrapping_add(38).wrapping_add(name_units); // after dmFormName: dmLogPixels
    let caller_size = crate::Ptr::<u16>::new(spec.wrapping_add(4))
        .read(&ctx.memory)
        .unwrap_or(0);
    // Wine: dlls/user32/tests/sysparams.c test_EnumDisplaySettings: EnumDisplaySettingsEx
    // preserves a non-zero dmSize smaller than offsetof(DEVMODE, dmICMMethod) and does not
    // write fields past caller_size.
    if ex && caller_size > 0 && caller_size < full_size {
        let limit = u32::from(caller_size);
        let dm_fields_off = name_units.wrapping_add(8);
        let mut ok = true;
        if limit >= name_units.wrapping_add(4) {
            ok &= crate::Ptr::<[u16; 2]>::new(spec)
                .write(&mut ctx.memory, [DM_SPECVERSION, DM_SPECVERSION])
                .is_some();
        }
        if limit >= dm_fields_off {
            ok &= crate::Ptr::<u16>::new(spec.wrapping_add(6))
                .write(&mut ctx.memory, 0)
                .is_some();
        }
        if limit > dm_fields_off {
            let tail_off = name_units.wrapping_add(38).wrapping_add(name_units);
            let mut masked = fields & (DM_POSITION | DM_DISPLAYORIENTATION);
            if limit >= tail_off.wrapping_add(6) {
                masked |= fields & DM_BITSPERPEL;
            }
            if limit >= tail_off.wrapping_add(10) {
                masked |= fields & DM_PELSWIDTH;
            }
            if limit >= tail_off.wrapping_add(14) {
                masked |= fields & DM_PELSHEIGHT;
            }
            if limit >= tail_off.wrapping_add(18) {
                masked |= fields & DM_DISPLAYFLAGS;
            }
            if limit >= tail_off.wrapping_add(22) {
                masked |= fields & DM_DISPLAYFREQUENCY;
            }
            let fields_bytes = masked.to_le_bytes();
            let fields_n = limit.saturating_sub(dm_fields_off).min(4) as usize;
            ok &= crate::guest::write_user(
                &mut ctx.memory,
                spec.wrapping_add(8),
                fields_bytes.get(..fields_n).unwrap_or(&[]),
            );
            if limit >= dm_fields_off.wrapping_add(12) {
                ok &= crate::Ptr::<[u32; 2]>::new(spec.wrapping_add(12))
                    .write(&mut ctx.memory, [0, 0])
                    .is_some();
            }
            if limit >= dm_fields_off.wrapping_add(16) {
                ok &= crate::Ptr::<u32>::new(spec.wrapping_add(20))
                    .write(&mut ctx.memory, 0)
                    .is_some();
            }
            if limit >= tail_off.wrapping_add(6) {
                ok &= crate::Ptr::<u32>::new(tail.wrapping_add(2))
                    .write(&mut ctx.memory, bpp)
                    .is_some();
            }
            if limit >= tail_off.wrapping_add(10) {
                ok &= crate::Ptr::<u32>::new(tail.wrapping_add(6))
                    .write(&mut ctx.memory, w)
                    .is_some();
            }
            if limit >= tail_off.wrapping_add(14) {
                ok &= crate::Ptr::<u32>::new(tail.wrapping_add(10))
                    .write(&mut ctx.memory, h)
                    .is_some();
            }
            if limit >= tail_off.wrapping_add(18) {
                ok &= crate::Ptr::<u32>::new(tail.wrapping_add(14))
                    .write(&mut ctx.memory, 0)
                    .is_some();
            }
            if limit >= tail_off.wrapping_add(22) {
                ok &= crate::Ptr::<u32>::new(tail.wrapping_add(18))
                    .write(&mut ctx.memory, 60)
                    .is_some();
            }
        }
        if !ok {
            crate::guest::bad_pointer("EnumDisplaySettingsEx", devmode);
            return false;
        }
        return true;
    }
    let ok = crate::Ptr::<[u16; 4]>::new(spec)
        .write(
            &mut ctx.memory,
            [DM_SPECVERSION, DM_SPECVERSION, full_size, 0],
        )
        .and_then(|_| {
            // dmFields, dmPosition, dmDisplayOrientation.
            crate::Ptr::<[u32; 4]>::new(spec.wrapping_add(8))
                .write(&mut ctx.memory, [fields, 0, 0, 0])
        })
        .and_then(|_| {
            // dmBitsPerPel, dmPelsWidth, dmPelsHeight, dmDisplayFlags, dmDisplayFrequency.
            crate::Ptr::<[u32; 5]>::new(tail.wrapping_add(2))
                .write(&mut ctx.memory, [bpp, w, h, 0, 60])
        });
    if ok.is_none() {
        crate::guest::bad_pointer("EnumDisplaySettings", devmode);
        return false;
    }
    true
}

/// Wine: dlls/user32/sysparams.c EnumDisplaySettingsA (EnumDisplaySettingsExA, flags 0).
#[win32_derive::dllexport(nolock)]
pub fn EnumDisplaySettingsA(ctx: &mut Context, device: u32, mode: u32, devmode: u32) -> bool {
    enum_display_settings(ctx, device, mode, devmode, 32, false)
}

/// Wine: dlls/user32/sysparams.c EnumDisplaySettingsW (EnumDisplaySettingsExW, flags 0).
#[win32_derive::dllexport(nolock)]
pub fn EnumDisplaySettingsW(ctx: &mut Context, device: u32, mode: u32, devmode: u32) -> bool {
    enum_display_settings(ctx, device, mode, devmode, 64, false)
}

/// Wine: dlls/user32/sysparams.c EnumDisplaySettingsExA.
#[win32_derive::dllexport(nolock)]
pub fn EnumDisplaySettingsExA(
    ctx: &mut Context,
    device: u32,
    mode: u32,
    devmode: u32,
    flags: u32,
) -> bool {
    enum_display_settings(ctx, device, mode, devmode, 32, true)
}

/// Wine: dlls/user32/sysparams.c EnumDisplaySettingsExW (NtUserEnumDisplaySettings); as
/// EnumDisplaySettingsExA.
#[win32_derive::dllexport(nolock)]
pub fn EnumDisplaySettingsExW(
    ctx: &mut Context,
    device: u32,
    mode: u32,
    devmode: u32,
    flags: u32,
) -> bool {
    enum_display_settings(ctx, device, mode, devmode, 64, true)
}

#[win32_derive::dllexport(nolock)]
// Wine: dlls/user32/sysparams.c ChangeDisplaySettingsA (ChangeDisplaySettingsExA)
pub fn ChangeDisplaySettingsA(ctx: &mut Context, devmode: u32, flags: u32) -> i32 {
    reset_driver_extra(ctx, devmode, 32);
    change_display_settings(ctx, devmode, 32, flags)
}

#[win32_derive::dllexport(nolock)]
// Wine: dlls/user32/sysparams.c ChangeDisplaySettingsW (ChangeDisplaySettingsExW)
pub fn ChangeDisplaySettingsW(ctx: &mut Context, devmode: u32, flags: u32) -> i32 {
    reset_driver_extra(ctx, devmode, 64);
    change_display_settings(ctx, devmode, 64, flags)
}

// One monitor (SDL2's display enumeration): HMONITOR 1, the size of the current mode.

const HMONITOR: u32 = 1;

fn monitor_rect() -> (u32, u32) {
    crate::user32::screen()
}

const MONITOR_DEFAULTTOPRIMARY: u32 = 1;
const MONITOR_DEFAULTTONEAREST: u32 = 2;

/// The monitor for a screen rect (left, top, right, bottom). Wine: dlls/win32u/sysparams.c
/// get_monitor_from_rect: an empty rect counts as the 1x1 one at its top left; the monitor it
/// overlaps, else (MONITOR_DEFAULTTOPRIMARY or MONITOR_DEFAULTTONEAREST) the primary, which is
/// the nearest too with one monitor, else NULL (MONITOR_DEFAULTTONULL).
fn monitor_from_rect(r: (i32, i32, i32, i32), flags: u32) -> u32 {
    let (left, top, mut right, mut bottom) = r;
    if right <= left || bottom <= top {
        right = left.saturating_add(1);
        bottom = top.saturating_add(1);
    }
    let (w, h) = monitor_rect();
    let (w, h) = (w.min(i32::MAX as u32) as i32, h.min(i32::MAX as u32) as i32);
    let overlaps = left.max(0) < right.min(w) && top.max(0) < bottom.min(h);
    if overlaps || flags & (MONITOR_DEFAULTTOPRIMARY | MONITOR_DEFAULTTONEAREST) != 0 {
        HMONITOR
    } else {
        0
    }
}

/// A window's rect on the screen: the desktop's, a top-level window's, or a child's moved by
/// its parent's client origin (as GetWindowRect); the legacy host window's is the screen. None
/// for no such window.
fn window_screen_rect(hwnd: u32) -> Option<(i32, i32, i32, i32)> {
    const WS_CHILD: u32 = 0x4000_0000;
    if hwnd == 0 {
        return None;
    }
    if hwnd == super::DESKTOP_HWND {
        let r = super::desktop_rect();
        return Some((r.left, r.top, r.right, r.bottom));
    }
    let Some((r, style, parent)) =
        super::wnd::with_window(super::HWND::from_raw(hwnd), |w| (w.rect, w.style, w.parent))
    else {
        // The legacy host window (no table window, IsWindow TRUE) covers the screen, so it is
        // on the monitor (Wine: monitor_from_window gives any valid window's monitor).
        if super::wnd::is_window(hwnd) {
            let (w, h) = monitor_rect();
            return Some((
                0,
                0,
                w.min(i32::MAX as u32) as i32,
                h.min(i32::MAX as u32) as i32,
            ));
        }
        return None;
    };
    let (dx, dy) = (style & WS_CHILD != 0)
        .then(|| super::wnd::client_offset(parent))
        .flatten()
        .unwrap_or((0, 0));
    Some((
        r.left.wrapping_add(dx),
        r.top.wrapping_add(dy),
        r.right.wrapping_add(dx),
        r.bottom.wrapping_add(dy),
    ))
}

/// Wine: dlls/win32u/sysparams.c monitor_from_window: the monitor of the window's rect; for no
/// such window NULL, or with MONITOR_DEFAULTTOPRIMARY/NEAREST the primary. (Wine takes a
/// minimized window's normal position; windows here keep their rect when minimized.)
#[win32_derive::dllexport(nolock)]
pub fn MonitorFromWindow(_ctx: &mut Context, hwnd: u32, dwFlags: u32) -> u32 {
    match window_screen_rect(hwnd) {
        Some(r) => monitor_from_rect(r, dwFlags),
        None if dwFlags & (MONITOR_DEFAULTTOPRIMARY | MONITOR_DEFAULTTONEAREST) != 0 => HMONITOR,
        None => 0,
    }
}

/// Wine: dlls/win32u/sysparams.c monitor_from_point: the 1x1 rect at the point.
#[win32_derive::dllexport(nolock)]
pub fn MonitorFromPoint(_ctx: &mut Context, pt: u64, dwFlags: u32) -> u32 {
    let (x, y) = crate::point_xy(pt);
    monitor_from_rect((x, y, x.saturating_add(1), y.saturating_add(1)), dwFlags)
}

/// Wine: dlls/win32u/sysparams.c monitor_from_rect (get_monitor_from_rect). A RECT that can't
/// be read: NULL (Wine faults).
#[win32_derive::dllexport(nolock)]
pub fn MonitorFromRect(ctx: &mut Context, lprc: u32, dwFlags: u32) -> u32 {
    let Some(r) = crate::Ptr::<crate::rect::RECT>::new(lprc).read(&ctx.memory) else {
        crate::guest::bad_pointer("MonitorFromRect", lprc);
        return 0;
    };
    monitor_from_rect((r.left, r.top, r.right, r.bottom), dwFlags)
}

/// The one monitor's MONITORINFO into `lpmi` (`size` bytes, its cbSize: 40, or MONITORINFOEXA's
/// 72 or MONITORINFOEXW's 104 with szDevice after the rest, ANSI or UTF-16): rcMonitor, rcWork,
/// MONITORINFOF_PRIMARY. The whole cbSize is checked writable first, so nothing is written to a
/// bad pointer. Wine: dlls/win32u/sysparams.c get_monitor_info: another handle is FALSE,
/// ERROR_INVALID_MONITOR_HANDLE.
fn monitor_info(ctx: &mut Context, call: &str, hMonitor: u32, lpmi: u32, size: u32) -> bool {
    const ERROR_INVALID_MONITOR_HANDLE: u32 = 1461;
    if hMonitor != HMONITOR {
        crate::kernel32::set_last_error(ERROR_INVALID_MONITOR_HANDLE);
        return false;
    }
    let (w, h) = monitor_rect();
    let wa = super::sysparams::work_area();
    let mut out: Vec<u8> = Vec::with_capacity(size as usize);
    out.extend_from_slice(&size.to_le_bytes());
    for v in [
        0u32,
        0,
        w,
        h,
        wa.left as u32,
        wa.top as u32,
        wa.right as u32,
        wa.bottom as u32,
        1, /* MONITORINFOF_PRIMARY */
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let name = "\\\\.\\DISPLAY1";
    match size {
        72 => out.extend_from_slice(name.as_bytes()),
        104 => out.extend(name.encode_utf16().flat_map(u16::to_le_bytes)),
        _ => {}
    }
    // szDevice's rest is NULs.
    out.resize(size as usize, 0);
    let Some(dst) = crate::guest::user_bytes_mut(&mut ctx.memory, lpmi, size as usize) else {
        crate::guest::bad_pointer(call, lpmi);
        return false;
    };
    // Same length (out was resized to size); zip writes it without a length check that panics.
    for (d, s) in dst.iter_mut().zip(&out) {
        *d = *s;
    }
    true
}

/// cbSize at `lpmi`, or None (reported) for a bad pointer.
fn cb_size(ctx: &Context, call: &str, lpmi: u32) -> Option<u32> {
    let size = crate::guest::user_bytes(&ctx.memory, lpmi, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes);
    if size.is_none() {
        crate::guest::bad_pointer(call, lpmi);
    }
    size
}

/// Wine: dlls/win32u/sysparams.c get_monitor_info: cbSize is MONITORINFO's (40) or
/// MONITORINFOEXW's (104, with szDevice), else FALSE.
#[win32_derive::dllexport(nolock)]
pub fn GetMonitorInfoW(ctx: &mut Context, hMonitor: u32, lpmi: u32) -> bool {
    match cb_size(ctx, "GetMonitorInfoW", lpmi) {
        Some(size @ (40 | 104)) => monitor_info(ctx, "GetMonitorInfoW", hMonitor, lpmi, size),
        _ => false,
    }
}

/// Wine: dlls/user32/sysparams.c GetMonitorInfoA: a MONITORINFO (40) as GetMonitorInfoW; a
/// MONITORINFOEXA (72) with szDevice in ANSI; any other cbSize FALSE.
#[win32_derive::dllexport(nolock)]
pub fn GetMonitorInfoA(ctx: &mut Context, hMonitor: u32, lpmi: u32) -> bool {
    match cb_size(ctx, "GetMonitorInfoA", lpmi) {
        Some(size @ (40 | 72)) => monitor_info(ctx, "GetMonitorInfoA", hMonitor, lpmi, size),
        _ => false,
    }
}

/// Calls the MONITORENUMPROC once for the primary monitor (respecting `lprcClip` and
/// returning the callback's BOOL result).
// Wine: dlls/win32u/sysparams.c NtUserEnumDisplayMonitors
#[win32_derive::dllexport(nolock)]
pub fn EnumDisplayMonitors(
    ctx: &mut Context,
    hdc: u32,
    lprcClip: u32,
    lpfnEnum: u32,
    dwData: crate::Iptr,
) -> bool {
    if lpfnEnum == 0 {
        return false;
    }
    let Some(f) = ctx.try_indirect32(lpfnEnum) else {
        crate::guest::bad_pointer("EnumDisplayMonitors", lpfnEnum);
        return false;
    };
    let (w, h) = monitor_rect();
    let (mut l, mut t, mut ri, mut b) = (0i32, 0i32, w as i32, h as i32);
    if lprcClip != 0 {
        let Some(clip) = crate::Ptr::<crate::RECT>::new(lprcClip).read(&ctx.memory) else {
            crate::guest::bad_pointer("EnumDisplayMonitors", lprcClip);
            return false;
        };
        l = l.max(clip.left);
        t = t.max(clip.top);
        ri = ri.min(clip.right);
        b = b.min(clip.bottom);
        if l >= ri || t >= b {
            return true;
        }
    }
    let rect = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, 16);
    if rect == 0 {
        return false;
    }
    let _ = crate::Ptr::<crate::RECT>::new(rect).write(
        &mut ctx.memory,
        crate::RECT {
            left: l,
            top: t,
            right: ri,
            bottom: b,
        },
    );
    let args = [
        crate::guest::handle64(HMONITOR),
        crate::guest::handle64(hdc),
        u64::from(rect),
        dwData.0 as u64,
    ];
    let r = super::wide::call_whole(ctx, f, args) as u32;
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, rect);
    r != 0
}

/// DISPLAY_DEVICEW (840 bytes): adapter 0 is \\.\DISPLAY1, its monitor 0 is
/// \\.\DISPLAY1\Monitor0; nothing else.
#[win32_derive::dllexport(nolock)]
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
    let Some((name, desc, flags, dev_id, dev_key)) =
        display_device(device.as_deref(), iDevNum, dwFlags)
    else {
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
        ok &= put(ctx, at(328), dev_id);
    }
    if cb >= 584 + 256 {
        ok &= put(ctx, at(584), dev_key);
    }
    if !ok {
        crate::guest::bad_pointer("EnumDisplayDevicesW", lpDisplayDevice);
        return false;
    }
    true
}

/// The display device a name or index gives (Wine: dlls/win32u/sysparams.c
/// NtUserEnumDisplayDevices): with no device, the adapters (\\.\DISPLAY1 only); with an
/// adapter's name, its monitors (\\.\DISPLAY1\Monitor0 only).
/// Returns (DeviceName, DeviceString, StateFlags, DeviceID, DeviceKey).
fn display_device(
    device: Option<&str>,
    index: u32,
    dw_flags: u32,
) -> Option<(&'static str, &'static str, u32, &'static str, &'static str)> {
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
    let iface = dw_flags & EDD_GET_DEVICE_INTERFACE_NAME != 0;
    match device {
        None | Some("") if index == 0 => Some((
            "\\\\.\\DISPLAY1",
            // The GPU's name: Wine's when no driver names one.
            "Wine Adapter",
            // DISPLAY_DEVICE_ATTACHED_TO_DESKTOP | DISPLAY_DEVICE_PRIMARY_DEVICE
            0x1 | 0x4,
            if iface {
                ""
            } else {
                "PCI\\VEN_1234&DEV_1111&SUBSYS_00000000&REV_00"
            },
            "\\Registry\\Machine\\System\\CurrentControlSet\\Control\\Video\\{00000000-0000-0000-0000-000000000000}\\0000",
        )),
        Some(d) if index == 0 && d.eq_ignore_ascii_case("\\\\.\\DISPLAY1") => Some((
            "\\\\.\\DISPLAY1\\Monitor0",
            "Generic Non-PnP Monitor",
            // DISPLAY_DEVICE_ATTACHED | DISPLAY_DEVICE_ACTIVE
            0x2 | 0x1,
            if iface {
                "\\\\?\\DISPLAY#Default_Monitor#4&0&0#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
            } else {
                "MONITOR\\Default_Monitor\\{4d36e96e-e325-11ce-bfc1-08002be10318}\\0000"
            },
            "\\Registry\\Machine\\System\\CurrentControlSet\\Control\\Class\\{4d36e96e-e325-11ce-bfc1-08002be10318}\\0000",
        )),
        _ => None,
    }
}

/// Wine: dlls/user32/sysparams.c EnumDisplayDevicesA (EnumDisplayDevicesW, then the names in
/// the ANSI code page).
#[win32_derive::dllexport(nolock)]
pub fn EnumDisplayDevicesA(
    ctx: &mut Context,
    lpDevice: u32,
    iDevNum: u32,
    lpDisplayDevice: u32,
    dwFlags: u32,
) -> bool {
    if lpDisplayDevice == 0 {
        return false;
    }
    let Some(cb) = crate::guest::user_bytes(&ctx.memory, lpDisplayDevice, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
    else {
        crate::guest::bad_pointer("EnumDisplayDevicesA", lpDisplayDevice);
        return false;
    };
    if cb == 0 {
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
    let Some((name, string, flags, dev_id, dev_key)) =
        display_device(device.as_deref(), iDevNum, dwFlags)
    else {
        return false;
    };
    let put = |ctx: &mut Context, at: u32, len: usize, s: &str| {
        let mut bytes = vec![0u8; len];
        for (d, c) in bytes.iter_mut().zip(s.bytes().take(len.saturating_sub(1))) {
            *d = c;
        }
        crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
    };
    if cb >= 4 + 32 {
        put(ctx, lpDisplayDevice.wrapping_add(4), 32, name); // DeviceName[32]
    }
    if cb >= 36 + 128 {
        put(ctx, lpDisplayDevice.wrapping_add(36), 128, string); // DeviceString[128]
    }
    if cb >= 164 + 4 {
        let _ = crate::guest::write_user(
            &mut ctx.memory,
            lpDisplayDevice.wrapping_add(164),
            &flags.to_le_bytes(),
        );
    }
    if cb >= 168 + 128 {
        put(ctx, lpDisplayDevice.wrapping_add(168), 128, dev_id); // DeviceID[128]
    }
    if cb >= 296 + 128 {
        put(ctx, lpDisplayDevice.wrapping_add(296), 128, dev_key); // DeviceKey[128]
    }
    true
}

/// Wine: dlls/user32/sysparams.c ChangeDisplaySettingsExA (to ...ExW): validates device name
/// (DISP_CHANGE_BADPARAM if invalid) and records the mode (change_display_settings).
#[win32_derive::dllexport(nolock)]
pub fn ChangeDisplaySettingsExA(
    ctx: &mut Context,
    lpszDeviceName: u32,
    lpDevMode: u32,
    _hwnd: u32,
    dwflags: u32,
    _lParam: u32,
) -> i32 {
    if !settings_device_ok(ctx, lpszDeviceName, false) {
        return DISP_CHANGE_BADPARAM;
    }
    change_display_settings(ctx, lpDevMode, 32, dwflags)
}

/// Wine: dlls/user32/sysparams.c ChangeDisplaySettingsExW (win32u
/// NtUserChangeDisplaySettings): validates device name (DISP_CHANGE_BADPARAM if invalid) and
/// records the mode (change_display_settings).
#[win32_derive::dllexport(nolock)]
pub fn ChangeDisplaySettingsExW(
    ctx: &mut Context,
    lpszDeviceName: u32,
    lpDevMode: u32,
    _hwnd: u32,
    dwflags: u32,
    _lParam: u32,
) -> i32 {
    if !settings_device_ok(ctx, lpszDeviceName, true) {
        return DISP_CHANGE_BADPARAM;
    }
    change_display_settings(ctx, lpDevMode, 64, dwflags)
}

#[cfg(test)]
#[path = "display_mode_tests.rs"]
mod mode_tests;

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
