//! SystemParametersInfoA/W and mutable system parameters synchronized with GetSystemMetrics,
//! GetDoubleClickTime, SwapMouseButton, and GetMonitorInfo work area.
// Wine: dlls/win32u/sysparams.c NtUserSystemParametersInfo, dlls/user32/sysparams.c
// SystemParametersInfoA, SystemParametersInfoW

#![allow(non_snake_case)]

use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Context;

use crate::RECT;

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_SPI_VALUE: u32 = 1439;
const SPIF_SENDCHANGE: u32 = 0x0002;
const WM_SETTINGCHANGE: u32 = 0x001a;

/// A logical font in UTF-16 (matching LOGFONTW: 28-byte header + 32 UTF-16 units).
#[derive(Clone)]
struct LogFont {
    header: [u8; 28],
    face: [u16; 32],
}

impl Default for LogFont {
    fn default() -> Self {
        let mut header = [0u8; 28];
        // lfHeight = -11, lfWeight = 400 (FW_NORMAL)
        let h = (-11i32).to_le_bytes();
        let w = 400i32.to_le_bytes();
        for (dst, b) in header.iter_mut().zip(h) {
            *dst = b;
        }
        for (dst, b) in header.iter_mut().skip(16).zip(w) {
            *dst = b;
        }
        let mut face = [0u16; 32];
        for (dst, ch) in face.iter_mut().zip("MS Shell Dlg".encode_utf16()) {
            *dst = ch;
        }
        Self { header, face }
    }
}

impl LogFont {
    fn write(&self, mem: &mut runtime::Memory, addr: u32, wide: bool) -> bool {
        if !crate::guest::write_user(mem, addr, &self.header) {
            return false;
        }
        if wide {
            let mut bytes = [0u8; 64];
            for (dst, &u) in bytes.chunks_exact_mut(2).zip(self.face.iter()) {
                for (d, b) in dst.iter_mut().zip(u.to_le_bytes()) {
                    *d = b;
                }
            }
            crate::guest::write_user(mem, addr.wrapping_add(28), &bytes)
        } else {
            let mut bytes = [0u8; 32];
            for (d, &u) in bytes.iter_mut().zip(self.face.iter()) {
                if u == 0 {
                    break;
                }
                *d = crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?');
            }
            crate::guest::write_user(mem, addr.wrapping_add(28), &bytes)
        }
    }

    fn read(mem: &runtime::Memory, addr: u32, wide: bool) -> Option<Self> {
        let hdr_slice = crate::guest::user_bytes(mem, addr, 28)?;
        let header: [u8; 28] = hdr_slice.try_into().ok()?;
        let mut face = [0u16; 32];
        if wide {
            let face_bytes = crate::guest::user_bytes(mem, addr.wrapping_add(28), 64)?;
            for (d, chunk) in face.iter_mut().zip(face_bytes.chunks_exact(2)) {
                *d = u16::from_le_bytes([
                    chunk.first().copied().unwrap_or(0),
                    chunk.get(1).copied().unwrap_or(0),
                ]);
            }
        } else {
            let face_bytes = crate::guest::user_bytes(mem, addr.wrapping_add(28), 32)?;
            for (d, &b) in face.iter_mut().zip(face_bytes.iter()) {
                if b == 0 {
                    break;
                }
                *d = crate::kernel32::cp1252_to_unicode(b);
            }
        }
        Some(Self { header, face })
    }
}

struct NonClientMetrics {
    border_width: i32,
    scroll_width: i32,
    scroll_height: i32,
    caption_width: i32,
    caption_height: i32,
    caption_font: LogFont,
    sm_caption_width: i32,
    sm_caption_height: i32,
    sm_caption_font: LogFont,
    menu_width: i32,
    menu_height: i32,
    menu_font: LogFont,
    status_font: LogFont,
    message_font: LogFont,
    padded_border_width: i32,
}

impl Default for NonClientMetrics {
    fn default() -> Self {
        Self {
            border_width: 1,
            scroll_width: 16,
            scroll_height: 16,
            caption_width: 18,
            caption_height: 18,
            caption_font: LogFont::default(),
            sm_caption_width: 12,
            sm_caption_height: 15,
            sm_caption_font: LogFont::default(),
            menu_width: 18,
            menu_height: 18,
            menu_font: LogFont::default(),
            status_font: LogFont::default(),
            message_font: LogFont::default(),
            padded_border_width: 0,
        }
    }
}

struct MinimizedMetrics {
    width: i32,
    horz_gap: i32,
    vert_gap: i32,
    arrange: i32,
}

impl Default for MinimizedMetrics {
    fn default() -> Self {
        Self {
            width: 154,
            horz_gap: 0,
            vert_gap: 0,
            arrange: 8, // ARW_HIDE
        }
    }
}

struct SysParams {
    beep: bool,
    mouse: [i32; 3],
    keyboard_speed: u32,
    icon_h_spacing: i32,
    icon_v_spacing: i32,
    icon_title_wrap: bool,
    icon_font: LogFont,
    screensave_timeout: u32,
    screensave_active: bool,
    screensave_running: bool,
    grid_granularity: u32,
    keyboard_delay: u32,
    menu_drop_alignment: bool,
    double_clk_width: i32,
    double_clk_height: i32,
    drag_full_windows: bool,
    drag_width: i32,
    drag_height: i32,
    ncm: NonClientMetrics,
    mm: MinimizedMetrics,
    work_area: Option<RECT>,
    show_sounds: bool,
    keyboard_pref: bool,
    screen_reader: bool,
    font_smoothing: bool,
    low_power_active: bool,
    power_off_active: bool,
    snap_to_def_button: bool,
    mouse_hover_width: u32,
    mouse_hover_height: u32,
    mouse_hover_time: u32,
    wheel_scroll_lines: u32,
    wheel_scroll_chars: u32,
    menu_show_delay: u32,
    show_ime_ui: bool,
    mouse_speed: u32,
    wallpaper: String,
    foreground_lock_timeout: u32,
    active_wnd_trk_timeout: u32,
    foreground_flash_count: u32,
    caret_width: u32,
    font_smoothing_type: u32,
    font_smoothing_contrast: u32,
    font_smoothing_orientation: u32,
    focus_border_width: u32,
    focus_border_height: u32,
    bool_flags: [bool; 32],
}

impl Default for SysParams {
    fn default() -> Self {
        let mut bool_flags = [false; 32];
        // UI_EFFECTS (index 31) defaults to true on Windows.
        bool_flags[31] = true;
        Self {
            beep: true,
            mouse: [6, 10, 1],
            keyboard_speed: 31,
            icon_h_spacing: 75,
            icon_v_spacing: 75,
            icon_title_wrap: true,
            icon_font: LogFont::default(),
            screensave_timeout: 300,
            screensave_active: true,
            screensave_running: false,
            grid_granularity: 0,
            keyboard_delay: 1,
            menu_drop_alignment: false,
            double_clk_width: 4,
            double_clk_height: 4,
            drag_full_windows: false,
            drag_width: 4,
            drag_height: 4,
            ncm: NonClientMetrics::default(),
            mm: MinimizedMetrics::default(),
            work_area: None,
            show_sounds: false,
            keyboard_pref: true,
            screen_reader: false,
            font_smoothing: false,
            low_power_active: false,
            power_off_active: false,
            snap_to_def_button: false,
            mouse_hover_width: 4,
            mouse_hover_height: 4,
            mouse_hover_time: 400,
            wheel_scroll_lines: 3,
            wheel_scroll_chars: 3,
            menu_show_delay: 400,
            show_ime_ui: true,
            mouse_speed: 10,
            wallpaper: String::new(),
            foreground_lock_timeout: 0,
            active_wnd_trk_timeout: 0,
            foreground_flash_count: 3,
            caret_width: 1,
            // Wine: dlls/win32u/sysparams.c entry_FONTSMOOTHINGTYPE / CONTRAST / ORIENTATION
            font_smoothing_type: 1,        // FE_FONTSMOOTHINGSTANDARD
            font_smoothing_contrast: 0,    // FontSmoothingGamma default
            font_smoothing_orientation: 1, // FE_FONTSMOOTHINGORIENTATIONRGB
            focus_border_width: 1,
            focus_border_height: 1,
            bool_flags,
        }
    }
}

static SYSPARAMS: Mutex<Option<SysParams>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<SysParams>> {
    SYSPARAMS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn with_params<R>(f: impl FnOnce(&mut SysParams) -> R) -> R {
    let mut guard = lock();
    let sp = guard.get_or_insert_with(SysParams::default);
    f(sp)
}

/// SPI_GETFLATMENU's value (uxtheme's GetThemeSysBool answers with it).
pub fn flat_menus() -> bool {
    const SPI_GETFLATMENU: u32 = 0x1022;
    bool_flag_slot(SPI_GETFLATMENU)
        .and_then(|(slot, _)| with_params(|sp| sp.bool_flags.get(slot).copied()))
        .unwrap_or(false)
}

/// The fonts of SPI_GETNONCLIENTMETRICS, and SPI_GETICONTITLELOGFONT's.
pub enum SystemFont {
    Caption,
    SmallCaption,
    Menu,
    Status,
    MessageBox,
    IconTitle,
}

/// Writes a system font as it is now, a program's changes included, as a LOGFONTW; false for a
/// bad pointer (uxtheme's GetThemeSysFont).
pub fn write_system_font(ctx: &mut Context, font: SystemFont, plf: u32) -> bool {
    let logfont = with_params(|sp| match font {
        SystemFont::Caption => sp.ncm.caption_font.clone(),
        SystemFont::SmallCaption => sp.ncm.sm_caption_font.clone(),
        SystemFont::Menu => sp.ncm.menu_font.clone(),
        SystemFont::Status => sp.ncm.status_font.clone(),
        SystemFont::MessageBox => sp.ncm.message_font.clone(),
        SystemFont::IconTitle => sp.icon_font.clone(),
    });
    logfont.write(&mut ctx.memory, plf, true)
}

/// Primary monitor's work area (SPI_GETWORKAREA and GetMonitorInfo rcWork).
pub(super) fn work_area() -> RECT {
    with_params(|sp| {
        sp.work_area.unwrap_or_else(|| {
            let (w, h) = super::screen();
            RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            }
        })
    })
}

/// Live GetSystemMetrics override for metrics governed by SystemParametersInfo / SwapMouseButton.
pub(super) fn metric_override(index: u32) -> Option<i32> {
    if index == 23 {
        // SM_SWAPBUTTON
        return Some(i32::from(super::unimpl::mouse_buttons_swapped_get()));
    }
    with_params(|sp| {
        let cy_caption = sp.ncm.caption_height.saturating_add(1);
        let cy_frame = sp.ncm.border_width.saturating_add(3);
        let cy_min = cy_caption.saturating_add(cy_frame.saturating_mul(2));
        let cy_minimized = cy_caption.saturating_add(5);
        match index {
            2 => Some(sp.ncm.scroll_width),                   // SM_CXVSCROLL
            3 => Some(sp.ncm.scroll_height),                  // SM_CYHSCROLL
            4 => Some(cy_caption),                            // SM_CYCAPTION
            15 => Some(sp.ncm.menu_height.saturating_add(1)), // SM_CYMENU
            20 => Some(sp.ncm.scroll_height),                 // SM_CYVSCROLL
            21 => Some(sp.ncm.scroll_height),                 // SM_CXHSCROLL
            29 | 35 => Some(cy_min),                          // SM_CYMIN, SM_CYMINTRACK
            30 => Some(sp.ncm.caption_width),                 // SM_CXSIZE
            31 => Some(sp.ncm.caption_height),                // SM_CYSIZE
            32 | 33 => Some(cy_frame),                        // SM_CXFRAME, SM_CYFRAME
            36 => Some(sp.double_clk_width),                  // SM_CXDOUBLECLK
            37 => Some(sp.double_clk_height),                 // SM_CYDOUBLECLK
            38 => Some(sp.icon_h_spacing),                    // SM_CXICONSPACING
            39 => Some(sp.icon_v_spacing),                    // SM_CYICONSPACING
            40 => Some(i32::from(sp.menu_drop_alignment)),    // SM_MENUDROPALIGNMENT
            47 => Some(sp.mm.width.saturating_add(6).saturating_add(sp.mm.horz_gap)), // SM_CXMINSPACING
            48 => Some(cy_minimized.saturating_add(sp.mm.vert_gap)), // SM_CYMINSPACING
            51 => Some(sp.ncm.sm_caption_height.saturating_add(1)),  // SM_CYSMCAPTION
            52 => Some(sp.ncm.sm_caption_width),                     // SM_CXSMSIZE
            53 => Some(sp.ncm.sm_caption_height),                    // SM_CYSMSIZE
            54 => Some(sp.ncm.menu_width),                           // SM_CXMENUSIZE
            55 => Some(sp.ncm.menu_height),                          // SM_CYMENUSIZE
            56 => Some(sp.mm.arrange),                               // SM_ARRANGE
            57 => Some(sp.mm.width.saturating_add(6)),               // SM_CXMINIMIZED
            58 => Some(cy_minimized),                                // SM_CYMINIMIZED
            68 => Some(sp.drag_width),                               // SM_CXDRAG
            69 => Some(sp.drag_height),                              // SM_CYDRAG
            70 => Some(i32::from(sp.show_sounds)),                   // SM_SHOWSOUNDS
            92 => Some(sp.ncm.padded_border_width),                  // SM_CXPADDEDBORDER
            _ => None,
        }
    })
}

fn read_u32(ctx: &Context, addr: u32) -> Option<u32> {
    let b = crate::guest::user_bytes(&ctx.memory, addr, 4)?;
    Some(u32::from_le_bytes(b.try_into().ok()?))
}

fn write_u32(ctx: &mut Context, addr: u32, v: u32) -> bool {
    if addr == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if !crate::guest::write_user(&mut ctx.memory, addr, &v.to_le_bytes()) {
        crate::guest::bad_pointer("SystemParametersInfo", addr);
        return false;
    }
    true
}

fn write_i32(ctx: &mut Context, addr: u32, v: i32) -> bool {
    write_u32(ctx, addr, v as u32)
}

/// Write a `cbSize`-prefixed struct of `u32` fields after checking `cbSize == expected_cb`.
// Wine: dlls/win32u/sysparams.c NtUserSystemParametersInfo (SPI_GETFILTERKEYS, STICKYKEYS, etc.)
fn write_sized_u32s(ctx: &mut Context, addr: u32, expected_cb: u32, values: &[u32]) -> bool {
    if addr == 0 {
        return false;
    }
    if read_u32(ctx, addr) != Some(expected_cb) {
        return false;
    }
    let mut bytes = Vec::with_capacity(values.len().saturating_mul(4));
    for &v in values {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    if !crate::guest::write_user(&mut ctx.memory, addr, &bytes) {
        crate::guest::bad_pointer("SystemParametersInfo", addr);
        return false;
    }
    true
}

fn bool_flag_slot(action: u32) -> Option<(usize, bool)> {
    // (slot_index, is_set) for 0x1000..=0x1043 boolean SPI pairs (even = GET, odd = SET).
    // Wine: dlls/win32u/sysparams.c NtUserSystemParametersInfo
    match action {
        0x1000 => Some((20, false)), // SPI_GETACTIVEWINDOWTRACKING
        0x1001 => Some((20, true)),  // SPI_SETACTIVEWINDOWTRACKING
        0x1002 => Some((0, false)),  // SPI_GETMENUANIMATION
        0x1003 => Some((0, true)),   // SPI_SETMENUANIMATION
        0x1004 => Some((1, false)),  // SPI_GETCOMBOBOXANIMATION
        0x1005 => Some((1, true)),   // SPI_SETCOMBOBOXANIMATION
        0x1006 => Some((2, false)),  // SPI_GETLISTBOXSMOOTHSCROLLING
        0x1007 => Some((2, true)),   // SPI_SETLISTBOXSMOOTHSCROLLING
        0x1008 => Some((3, false)),  // SPI_GETGRADIENTCAPTIONS
        0x1009 => Some((3, true)),   // SPI_SETGRADIENTCAPTIONS
        0x100a => Some((4, false)),  // SPI_GETKEYBOARDCUES / SPI_GETMENUUNDERLINES
        0x100b => Some((4, true)),   // SPI_SETKEYBOARDCUES / SPI_SETMENUUNDERLINES
        0x100c => Some((5, false)),  // SPI_GETACTIVEWNDTRKZORDER
        0x100d => Some((5, true)),   // SPI_SETACTIVEWNDTRKZORDER
        0x100e => Some((6, false)),  // SPI_GETHOTTRACKING
        0x100f => Some((6, true)),   // SPI_SETHOTTRACKING
        0x1012 => Some((7, false)),  // SPI_GETMENUFADE
        0x1013 => Some((7, true)),   // SPI_SETMENUFADE
        0x1014 => Some((8, false)),  // SPI_GETSELECTIONFADE
        0x1015 => Some((8, true)),   // SPI_SETSELECTIONFADE
        0x1016 => Some((9, false)),  // SPI_GETTOOLTIPANIMATION
        0x1017 => Some((9, true)),   // SPI_SETTOOLTIPANIMATION
        0x1018 => Some((10, false)), // SPI_GETTOOLTIPFADE
        0x1019 => Some((10, true)),  // SPI_SETTOOLTIPFADE
        0x101a => Some((11, false)), // SPI_GETCURSORSHADOW
        0x101b => Some((11, true)),  // SPI_SETCURSORSHADOW
        0x101c => Some((12, false)), // SPI_GETMOUSESONAR
        0x101d => Some((12, true)),  // SPI_SETMOUSESONAR
        0x101e => Some((13, false)), // SPI_GETMOUSECLICKLOCK
        0x101f => Some((13, true)),  // SPI_SETMOUSECLICKLOCK
        0x1020 => Some((14, false)), // SPI_GETMOUSEVANISH
        0x1021 => Some((14, true)),  // SPI_SETMOUSEVANISH
        0x1022 => Some((15, false)), // SPI_GETFLATMENU
        0x1023 => Some((15, true)),  // SPI_SETFLATMENU
        0x1024 => Some((16, false)), // SPI_GETDROPSHADOW
        0x1025 => Some((16, true)),  // SPI_SETDROPSHADOW
        0x1026 => Some((17, false)), // SPI_GETBLOCKSENDINPUTRESETS
        0x1027 => Some((17, true)),  // SPI_SETBLOCKSENDINPUTRESETS
        0x103e => Some((31, false)), // SPI_GETUIEFFECTS
        0x103f => Some((31, true)),  // SPI_SETUIEFFECTS
        0x1040 => Some((18, false)), // SPI_GETDISABLEOVERLAPPEDCONTENT
        0x1041 => Some((18, true)),  // SPI_SETDISABLEOVERLAPPEDCONTENT
        0x1042 => Some((19, false)), // SPI_GETCLIENTAREAANIMATION
        0x1043 => Some((19, true)),  // SPI_SETCLIENTAREAANIMATION
        _ => None,
    }
}

fn broadcast_setting_change(ctx: &mut Context, action: u32) {
    for hwnd in super::wnd::top_level_windows() {
        super::wnd::send_to_window(ctx, hwnd, WM_SETTINGCHANGE, action, 0);
    }
}

fn spi_impl(
    ctx: &mut Context,
    uiAction: u32,
    uiParam: u32,
    pvParam: u32,
    fWinIni: u32,
    wide: bool,
) -> bool {
    let mut is_setter = false;
    let ok = match uiAction {
        // SPI_GETBEEP / SPI_SETBEEP
        1 => {
            let v = with_params(|sp| sp.beep);
            write_u32(ctx, pvParam, u32::from(v))
        }
        2 => {
            is_setter = true;
            with_params(|sp| sp.beep = uiParam != 0);
            true
        }
        // SPI_GETMOUSE / SPI_SETMOUSE
        3 => {
            if pvParam == 0 {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            } else {
                let m = with_params(|sp| sp.mouse);
                write_i32(ctx, pvParam, m[0])
                    && write_i32(ctx, pvParam.wrapping_add(4), m[1])
                    && write_i32(ctx, pvParam.wrapping_add(8), m[2])
            }
        }
        4 => {
            is_setter = true;
            if pvParam == 0 {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            } else if let (Some(a), Some(b), Some(c)) = (
                read_u32(ctx, pvParam),
                read_u32(ctx, pvParam.wrapping_add(4)),
                read_u32(ctx, pvParam.wrapping_add(8)),
            ) {
                with_params(|sp| sp.mouse = [a as i32, b as i32, c as i32]);
                true
            } else {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            }
        }
        // SPI_GETBORDER / SPI_SETBORDER
        5 => {
            let v = with_params(|sp| sp.ncm.border_width);
            write_i32(ctx, pvParam, v)
        }
        6 => {
            is_setter = true;
            let v = (uiParam as i32).max(1);
            with_params(|sp| sp.ncm.border_width = v);
            true
        }
        // SPI_GETKEYBOARDSPEED / SPI_SETKEYBOARDSPEED
        10 => {
            let v = with_params(|sp| sp.keyboard_speed);
            write_u32(ctx, pvParam, v)
        }
        11 => {
            is_setter = true;
            with_params(|sp| sp.keyboard_speed = uiParam.min(31));
            true
        }
        // SPI_ICONHORIZONTALSPACING
        13 => {
            if pvParam != 0 {
                let v = with_params(|sp| sp.icon_h_spacing);
                write_i32(ctx, pvParam, v)
            } else {
                is_setter = true;
                if uiParam != 0 {
                    with_params(|sp| sp.icon_h_spacing = (uiParam as i32).max(32));
                }
                true
            }
        }
        // SPI_GETSCREENSAVETIMEOUT / SPI_SETSCREENSAVETIMEOUT
        14 => {
            let v = with_params(|sp| sp.screensave_timeout);
            write_u32(ctx, pvParam, v)
        }
        15 => {
            is_setter = true;
            with_params(|sp| sp.screensave_timeout = uiParam);
            true
        }
        // SPI_GETSCREENSAVEACTIVE / SPI_SETSCREENSAVEACTIVE
        16 => {
            let v = with_params(|sp| sp.screensave_active);
            write_u32(ctx, pvParam, u32::from(v))
        }
        17 => {
            is_setter = true;
            with_params(|sp| sp.screensave_active = uiParam != 0);
            true
        }
        // SPI_GETGRIDGRANULARITY / SPI_SETGRIDGRANULARITY
        18 => {
            let v = with_params(|sp| sp.grid_granularity);
            write_u32(ctx, pvParam, v)
        }
        19 => {
            is_setter = true;
            with_params(|sp| sp.grid_granularity = uiParam);
            true
        }
        // SPI_SETDESKWALLPAPER (20) / SPI_GETDESKWALLPAPER (115)
        20 => {
            is_setter = true;
            let text = if pvParam == 0 || pvParam == u32::MAX {
                String::new()
            } else if wide {
                super::guestmem::str_w(&ctx.memory, pvParam).unwrap_or_default()
            } else {
                super::guestmem::str_a(&ctx.memory, pvParam).unwrap_or_default()
            };
            with_params(|sp| sp.wallpaper = text);
            true
        }
        115 => {
            if pvParam == 0 {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            } else {
                let s = with_params(|sp| sp.wallpaper.clone());
                let max_chars = uiParam as usize;
                if max_chars == 0 {
                    true
                } else if wide {
                    let units: Vec<u8> = s
                        .encode_utf16()
                        .take(max_chars.saturating_sub(1))
                        .chain([0])
                        .flat_map(u16::to_le_bytes)
                        .collect();
                    crate::guest::write_user(&mut ctx.memory, pvParam, &units)
                } else {
                    let mut bytes: Vec<u8> = s
                        .encode_utf16()
                        .take(max_chars.saturating_sub(1))
                        .map(|u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
                        .collect();
                    bytes.push(0);
                    crate::guest::write_user(&mut ctx.memory, pvParam, &bytes)
                }
            }
        }
        // SPI_GETKEYBOARDDELAY / SPI_SETKEYBOARDDELAY
        22 => {
            let v = with_params(|sp| sp.keyboard_delay);
            write_u32(ctx, pvParam, v)
        }
        23 => {
            is_setter = true;
            with_params(|sp| sp.keyboard_delay = uiParam.min(3));
            true
        }
        // SPI_ICONVERTICALSPACING
        24 => {
            if pvParam != 0 {
                let v = with_params(|sp| sp.icon_v_spacing);
                write_i32(ctx, pvParam, v)
            } else {
                is_setter = true;
                if uiParam != 0 {
                    with_params(|sp| sp.icon_v_spacing = (uiParam as i32).max(32));
                }
                true
            }
        }
        // SPI_GETICONTITLEWRAP / SPI_SETICONTITLEWRAP
        25 => {
            let v = with_params(|sp| sp.icon_title_wrap);
            write_u32(ctx, pvParam, u32::from(v))
        }
        26 => {
            is_setter = true;
            with_params(|sp| sp.icon_title_wrap = uiParam != 0);
            true
        }
        // SPI_GETMENUDROPALIGNMENT / SPI_SETMENUDROPALIGNMENT
        27 => {
            let v = with_params(|sp| sp.menu_drop_alignment);
            write_u32(ctx, pvParam, u32::from(v))
        }
        28 => {
            is_setter = true;
            with_params(|sp| sp.menu_drop_alignment = uiParam != 0);
            true
        }
        // SPI_SETDOUBLECLKWIDTH / SPI_SETDOUBLECLKHEIGHT
        29 => {
            is_setter = true;
            with_params(|sp| sp.double_clk_width = uiParam as i32);
            true
        }
        30 => {
            is_setter = true;
            with_params(|sp| sp.double_clk_height = uiParam as i32);
            true
        }
        // SPI_GETICONTITLELOGFONT / SPI_SETICONTITLELOGFONT
        31 => {
            let expected = if wide { 92u32 } else { 60u32 };
            if pvParam == 0 || (uiParam != 0 && uiParam != expected) {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            } else {
                let lf = with_params(|sp| sp.icon_font.clone());
                lf.write(&mut ctx.memory, pvParam, wide)
            }
        }
        34 => {
            is_setter = true;
            if pvParam == 0 {
                with_params(|sp| sp.icon_font = LogFont::default());
                true
            } else if let Some(lf) = LogFont::read(&ctx.memory, pvParam, wide) {
                with_params(|sp| sp.icon_font = lf);
                true
            } else {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            }
        }
        // SPI_SETDOUBLECLICKTIME / SPI_SETMOUSEBUTTONSWAP
        32 => {
            is_setter = true;
            super::unimpl::double_click_time_set(uiParam);
            true
        }
        33 => {
            is_setter = true;
            super::unimpl::mouse_buttons_swapped_set(uiParam != 0);
            true
        }
        // SPI_GETFASTTASKSWITCH / SPI_SETFASTTASKSWITCH
        35 => write_u32(ctx, pvParam, 1),
        36 => {
            is_setter = true;
            true
        }
        // SPI_SETDRAGFULLWINDOWS / SPI_GETDRAGFULLWINDOWS
        37 => {
            is_setter = true;
            with_params(|sp| sp.drag_full_windows = uiParam != 0);
            true
        }
        38 => {
            let v = with_params(|sp| sp.drag_full_windows);
            write_u32(ctx, pvParam, u32::from(v))
        }
        // SPI_GETNONCLIENTMETRICS / SPI_SETNONCLIENTMETRICS
        41 => get_nonclient_metrics(ctx, pvParam, wide),
        42 => {
            is_setter = true;
            set_nonclient_metrics(ctx, pvParam, wide)
        }
        // SPI_GETMINIMIZEDMETRICS / SPI_SETMINIMIZEDMETRICS
        43 => get_minimized_metrics(ctx, pvParam),
        44 => {
            is_setter = true;
            set_minimized_metrics(ctx, pvParam)
        }
        // SPI_GETICONMETRICS / SPI_SETICONMETRICS
        45 => get_icon_metrics(ctx, pvParam, wide),
        46 => {
            is_setter = true;
            set_icon_metrics(ctx, pvParam, wide)
        }
        // SPI_SETWORKAREA / SPI_GETWORKAREA
        // Wine: dlls/win32u/sysparams.c NtUserSystemParametersInfo (SPI_SETWORKAREA: !ptr -> FALSE)
        47 => {
            is_setter = true;
            if pvParam == 0 {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            } else if let Some(rc) = crate::Ptr::<RECT>::new(pvParam).read(&ctx.memory) {
                let (w, h) = super::screen();
                if rc.left < 0
                    || rc.top < 0
                    || rc.left >= rc.right
                    || rc.top >= rc.bottom
                    || rc.right > w as i32
                    || rc.bottom > h as i32
                {
                    crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                    false
                } else {
                    with_params(|sp| sp.work_area = Some(rc));
                    true
                }
            } else {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            }
        }
        48 => {
            if pvParam == 0 {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            } else {
                let rc = work_area();
                crate::Ptr::<RECT>::new(pvParam)
                    .write(&mut ctx.memory, rc)
                    .is_some()
            }
        }
        // SPI_GETFILTERKEYS (0x32)
        // Wine: dlls/win32u/sysparams.c NtUserSystemParametersInfo SPI_GETFILTERKEYS
        50 => write_sized_u32s(ctx, pvParam, 24, &[24, 0, 0, 0, 0, 0]),
        // SPI_GETTOGGLEKEYS (0x34)
        52 => write_sized_u32s(ctx, pvParam, 8, &[8, 0]),
        // SPI_GETMOUSEKEYS (0x36)
        54 => write_sized_u32s(ctx, pvParam, 28, &[28, 0, 360, 1000, 0, 0, 0]),
        // SPI_GETSHOWSOUNDS / SPI_SETSHOWSOUNDS
        56 => {
            let v = with_params(|sp| sp.show_sounds);
            write_u32(ctx, pvParam, u32::from(v))
        }
        57 => {
            is_setter = true;
            with_params(|sp| sp.show_sounds = uiParam != 0);
            true
        }
        // SPI_GETSTICKYKEYS (0x3a)
        58 => write_sized_u32s(ctx, pvParam, 8, &[8, 0]),
        // SPI_GETACCESSTIMEOUT (0x3c)
        60 => write_sized_u32s(ctx, pvParam, 12, &[12, 0, 0]),
        // SPI_GETHIGHCONTRAST (0x42)
        66 => write_sized_u32s(ctx, pvParam, 12, &[12, 0, 0]),
        // SPI_GETKEYBOARDPREF / SPI_SETKEYBOARDPREF
        68 => {
            let v = with_params(|sp| sp.keyboard_pref);
            write_u32(ctx, pvParam, u32::from(v))
        }
        69 => {
            is_setter = true;
            with_params(|sp| sp.keyboard_pref = uiParam != 0);
            true
        }
        // SPI_GETSCREENREADER / SPI_SETSCREENREADER
        70 => {
            let v = with_params(|sp| sp.screen_reader);
            write_u32(ctx, pvParam, u32::from(v))
        }
        71 => {
            is_setter = true;
            with_params(|sp| sp.screen_reader = uiParam != 0);
            true
        }
        // SPI_GETANIMATION / SPI_SETANIMATION (0x48 / 0x49)
        72 => write_sized_u32s(ctx, pvParam, 8, &[8, 0]),
        73 => {
            is_setter = true;
            crate::faked::faked!(
                "user32",
                "SystemParametersInfo(SPI_SETANIMATION): ignored (returns TRUE as Wine WINE_SPI_WARN)"
            );
            true
        }
        // SPI_GETFONTSMOOTHING / SPI_SETFONTSMOOTHING
        74 => {
            let v = with_params(|sp| sp.font_smoothing);
            write_u32(ctx, pvParam, u32::from(v))
        }
        75 => {
            is_setter = true;
            with_params(|sp| sp.font_smoothing = uiParam != 0);
            true
        }
        // SPI_SETDRAGWIDTH / SPI_SETDRAGHEIGHT
        76 => {
            is_setter = true;
            with_params(|sp| sp.drag_width = (uiParam as i32).saturating_abs());
            true
        }
        77 => {
            is_setter = true;
            with_params(|sp| sp.drag_height = (uiParam as i32).saturating_abs());
            true
        }
        // SPI_GETLOWPOWERACTIVE / SPI_SETLOWPOWERACTIVE
        83 => {
            let v = with_params(|sp| sp.low_power_active);
            write_u32(ctx, pvParam, u32::from(v))
        }
        85 => {
            is_setter = true;
            with_params(|sp| sp.low_power_active = uiParam != 0);
            true
        }
        // SPI_GETDEFAULTINPUTLANG (0x59)
        // Wine: dlls/win32u/sysparams.c NtUserSystemParametersInfo SPI_GETDEFAULTINPUTLANG
        89 => {
            let layout = super::GetKeyboardLayout(ctx, 0);
            layout != 0 && write_u32(ctx, pvParam, layout)
        }
        // SPI_GETPOWEROFFACTIVE / SPI_SETPOWEROFFACTIVE
        84 => {
            let v = with_params(|sp| sp.power_off_active);
            write_u32(ctx, pvParam, u32::from(v))
        }
        86 => {
            is_setter = true;
            with_params(|sp| sp.power_off_active = uiParam != 0);
            true
        }
        // SPI_GETSNAPTODEFBUTTON / SPI_SETSNAPTODEFBUTTON
        95 => {
            let v = with_params(|sp| sp.snap_to_def_button);
            write_u32(ctx, pvParam, u32::from(v))
        }
        96 => {
            is_setter = true;
            with_params(|sp| sp.snap_to_def_button = uiParam != 0);
            true
        }
        // SPI_SETSCREENSAVERRUNNING / SPI_GETSCREENSAVERRUNNING
        97 => {
            is_setter = true;
            let prev = with_params(|sp| {
                let old = sp.screensave_running;
                sp.screensave_running = uiParam != 0;
                old
            });
            if pvParam != 0 {
                write_u32(ctx, pvParam, u32::from(prev))
            } else {
                true
            }
        }
        114 => {
            let v = with_params(|sp| sp.screensave_running);
            write_u32(ctx, pvParam, u32::from(v))
        }
        // SPI_GETMOUSEHOVERWIDTH / SPI_SETMOUSEHOVERWIDTH
        98 => {
            let v = with_params(|sp| sp.mouse_hover_width);
            write_u32(ctx, pvParam, v)
        }
        99 => {
            is_setter = true;
            with_params(|sp| sp.mouse_hover_width = uiParam);
            true
        }
        // SPI_GETMOUSEHOVERHEIGHT / SPI_SETMOUSEHOVERHEIGHT
        100 => {
            let v = with_params(|sp| sp.mouse_hover_height);
            write_u32(ctx, pvParam, v)
        }
        101 => {
            is_setter = true;
            with_params(|sp| sp.mouse_hover_height = uiParam);
            true
        }
        // SPI_GETMOUSEHOVERTIME / SPI_SETMOUSEHOVERTIME
        102 => {
            let v = with_params(|sp| sp.mouse_hover_time);
            write_u32(ctx, pvParam, v)
        }
        103 => {
            is_setter = true;
            with_params(|sp| sp.mouse_hover_time = uiParam);
            true
        }
        // SPI_GETWHEELSCROLLLINES / SPI_SETWHEELSCROLLLINES
        104 => {
            let v = with_params(|sp| sp.wheel_scroll_lines);
            write_u32(ctx, pvParam, v)
        }
        105 => {
            is_setter = true;
            with_params(|sp| sp.wheel_scroll_lines = uiParam);
            true
        }
        // SPI_GETMENUSHOWDELAY / SPI_SETMENUSHOWDELAY
        106 => {
            let v = with_params(|sp| sp.menu_show_delay);
            write_u32(ctx, pvParam, v)
        }
        107 => {
            is_setter = true;
            with_params(|sp| sp.menu_show_delay = uiParam);
            true
        }
        // SPI_GETWHEELSCROLLCHARS / SPI_SETWHEELSCROLLCHARS
        108 => {
            let v = with_params(|sp| sp.wheel_scroll_chars);
            write_u32(ctx, pvParam, v)
        }
        109 => {
            is_setter = true;
            with_params(|sp| sp.wheel_scroll_chars = uiParam);
            true
        }
        // SPI_GETSHOWIMEUI / SPI_SETSHOWIMEUI
        110 => {
            let v = with_params(|sp| sp.show_ime_ui);
            write_u32(ctx, pvParam, u32::from(v))
        }
        111 => {
            is_setter = true;
            with_params(|sp| sp.show_ime_ui = uiParam != 0);
            true
        }
        // SPI_GETMOUSESPEED / SPI_SETMOUSESPEED
        112 => {
            let v = with_params(|sp| sp.mouse_speed);
            write_u32(ctx, pvParam, v)
        }
        113 => {
            is_setter = true;
            if (1..=20).contains(&pvParam) {
                with_params(|sp| sp.mouse_speed = pvParam);
                true
            } else {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            }
        }
        // SPI_GETFOREGROUNDLOCKTIMEOUT / SPI_SETFOREGROUNDLOCKTIMEOUT
        0x2000 => {
            let v = with_params(|sp| sp.foreground_lock_timeout);
            write_u32(ctx, pvParam, v)
        }
        0x2001 => {
            is_setter = true;
            with_params(|sp| sp.foreground_lock_timeout = pvParam);
            true
        }
        // SPI_GETACTIVEWNDTRKTIMEOUT / SPI_SETACTIVEWNDTRKTIMEOUT
        0x2002 => {
            let v = with_params(|sp| sp.active_wnd_trk_timeout);
            write_u32(ctx, pvParam, v)
        }
        0x2003 => {
            is_setter = true;
            with_params(|sp| sp.active_wnd_trk_timeout = pvParam);
            true
        }
        // SPI_GETFOREGROUNDFLASHCOUNT / SPI_SETFOREGROUNDFLASHCOUNT
        0x2004 => {
            let v = with_params(|sp| sp.foreground_flash_count);
            write_u32(ctx, pvParam, v)
        }
        0x2005 => {
            is_setter = true;
            with_params(|sp| sp.foreground_flash_count = pvParam);
            true
        }
        // SPI_GETCARETWIDTH / SPI_SETCARETWIDTH
        0x2006 => {
            let v = with_params(|sp| sp.caret_width);
            write_u32(ctx, pvParam, v)
        }
        0x2007 => {
            is_setter = true;
            if pvParam == 0 {
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                false
            } else {
                with_params(|sp| sp.caret_width = pvParam);
                true
            }
        }
        // SPI_GETFONTSMOOTHINGTYPE / SPI_SETFONTSMOOTHINGTYPE
        0x200a => {
            let v = with_params(|sp| sp.font_smoothing_type);
            write_u32(ctx, pvParam, v)
        }
        0x200b => {
            is_setter = true;
            with_params(|sp| sp.font_smoothing_type = pvParam);
            true
        }
        // SPI_GETFONTSMOOTHINGCONTRAST / SPI_SETFONTSMOOTHINGCONTRAST
        0x200c => {
            let v = with_params(|sp| sp.font_smoothing_contrast);
            write_u32(ctx, pvParam, v)
        }
        0x200d => {
            is_setter = true;
            with_params(|sp| sp.font_smoothing_contrast = pvParam);
            true
        }
        // SPI_GETFOCUSBORDERWIDTH / HEIGHT
        0x200e => {
            let v = with_params(|sp| sp.focus_border_width);
            write_u32(ctx, pvParam, v)
        }
        0x200f => {
            is_setter = true;
            with_params(|sp| sp.focus_border_width = pvParam);
            true
        }
        0x2010 => {
            let v = with_params(|sp| sp.focus_border_height);
            write_u32(ctx, pvParam, v)
        }
        0x2011 => {
            is_setter = true;
            with_params(|sp| sp.focus_border_height = pvParam);
            true
        }
        // SPI_GETFONTSMOOTHINGORIENTATION / SPI_SETFONTSMOOTHINGORIENTATION
        0x2012 => {
            let v = with_params(|sp| sp.font_smoothing_orientation);
            write_u32(ctx, pvParam, v)
        }
        0x2013 => {
            is_setter = true;
            with_params(|sp| sp.font_smoothing_orientation = pvParam);
            true
        }
        action => {
            if let Some((slot, set)) = bool_flag_slot(action) {
                if set {
                    is_setter = true;
                    with_params(|sp| {
                        if let Some(f) = sp.bool_flags.get_mut(slot) {
                            *f = pvParam != 0;
                        }
                    });
                    true
                } else {
                    let v = with_params(|sp| sp.bool_flags.get(slot).copied().unwrap_or(false));
                    write_u32(ctx, pvParam, u32::from(v))
                }
            } else {
                crate::faked::hit_dyn(
                    "faked",
                    "user32",
                    &format!("SystemParametersInfo: unhandled action {action:#x}"),
                );
                crate::kernel32::set_last_error(ERROR_INVALID_SPI_VALUE);
                false
            }
        }
    };
    if ok && is_setter && (fWinIni & SPIF_SENDCHANGE != 0) {
        broadcast_setting_change(ctx, uiAction);
    }
    ok
}

fn get_nonclient_metrics(ctx: &mut Context, pvParam: u32, wide: bool) -> bool {
    let (size_no_pad, size_pad, lf_size): (u32, u32, u32) =
        if wide { (500, 504, 92) } else { (340, 344, 60) };
    let Some(cb) = (pvParam != 0).then(|| read_u32(ctx, pvParam)).flatten() else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if cb != size_no_pad && cb != size_pad {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let (border, sw, sh, cw, ch, cf, smw, smh, smf, mw, mh, mf, sf, msgf, pad) =
        with_params(|sp| {
            let n = &sp.ncm;
            (
                n.border_width,
                n.scroll_width,
                n.scroll_height,
                n.caption_width,
                n.caption_height,
                n.caption_font.clone(),
                n.sm_caption_width,
                n.sm_caption_height,
                n.sm_caption_font.clone(),
                n.menu_width,
                n.menu_height,
                n.menu_font.clone(),
                n.status_font.clone(),
                n.message_font.clone(),
                n.padded_border_width,
            )
        });
    let mut off = pvParam.wrapping_add(4);
    let mut ok = true;
    for v in [border, sw, sh, cw, ch] {
        ok &= write_i32(ctx, off, v);
        off = off.wrapping_add(4);
    }
    ok &= cf.write(&mut ctx.memory, off, wide);
    off = off.wrapping_add(lf_size);
    ok &= write_i32(ctx, off, smw);
    off = off.wrapping_add(4);
    ok &= write_i32(ctx, off, smh);
    off = off.wrapping_add(4);
    ok &= smf.write(&mut ctx.memory, off, wide);
    off = off.wrapping_add(lf_size);
    ok &= write_i32(ctx, off, mw);
    off = off.wrapping_add(4);
    ok &= write_i32(ctx, off, mh);
    off = off.wrapping_add(4);
    ok &= mf.write(&mut ctx.memory, off, wide);
    off = off.wrapping_add(lf_size);
    ok &= sf.write(&mut ctx.memory, off, wide);
    off = off.wrapping_add(lf_size);
    ok &= msgf.write(&mut ctx.memory, off, wide);
    off = off.wrapping_add(lf_size);
    if cb == size_pad {
        ok &= write_i32(ctx, off, pad);
    }
    ok
}

fn set_nonclient_metrics(ctx: &Context, pvParam: u32, wide: bool) -> bool {
    let (size_no_pad, size_pad, lf_size): (u32, u32, u32) =
        if wide { (500, 504, 92) } else { (340, 344, 60) };
    let Some(cb) = (pvParam != 0).then(|| read_u32(ctx, pvParam)).flatten() else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if cb != size_no_pad && cb != size_pad {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let mut off = pvParam.wrapping_add(4);
    let next_i32 = |off: &mut u32| -> Option<i32> {
        let v = read_u32(ctx, *off)? as i32;
        *off = off.wrapping_add(4);
        Some(v)
    };
    let (Some(border), Some(sw), Some(sh), Some(cw), Some(ch)) = (
        next_i32(&mut off),
        next_i32(&mut off),
        next_i32(&mut off),
        next_i32(&mut off),
        next_i32(&mut off),
    ) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let Some(cf) = LogFont::read(&ctx.memory, off, wide) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    off = off.wrapping_add(lf_size);
    let (Some(smw), Some(smh)) = (next_i32(&mut off), next_i32(&mut off)) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let Some(smf) = LogFont::read(&ctx.memory, off, wide) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    off = off.wrapping_add(lf_size);
    let (Some(mw), Some(mh)) = (next_i32(&mut off), next_i32(&mut off)) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let Some(mf) = LogFont::read(&ctx.memory, off, wide) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    off = off.wrapping_add(lf_size);
    let Some(sf) = LogFont::read(&ctx.memory, off, wide) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    off = off.wrapping_add(lf_size);
    let Some(msgf) = LogFont::read(&ctx.memory, off, wide) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    off = off.wrapping_add(lf_size);
    let pad = if cb == size_pad {
        let Some(v) = read_u32(ctx, off) else {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        };
        Some((v as i32).max(0))
    } else {
        None
    };
    with_params(|sp| {
        sp.ncm.border_width = border.max(1);
        sp.ncm.scroll_width = sw.max(8);
        sp.ncm.scroll_height = sh.max(8);
        sp.ncm.caption_width = cw.max(8);
        sp.ncm.caption_height = ch.max(8);
        sp.ncm.caption_font = cf;
        sp.ncm.sm_caption_width = smw.max(8);
        sp.ncm.sm_caption_height = smh.max(8);
        sp.ncm.sm_caption_font = smf;
        sp.ncm.menu_width = mw.max(8);
        sp.ncm.menu_height = mh.max(8);
        sp.ncm.menu_font = mf;
        sp.ncm.status_font = sf;
        sp.ncm.message_font = msgf;
        if let Some(p) = pad {
            sp.ncm.padded_border_width = p;
        }
    });
    true
}

fn get_minimized_metrics(ctx: &mut Context, pvParam: u32) -> bool {
    let Some(cb) = (pvParam != 0).then(|| read_u32(ctx, pvParam)).flatten() else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if cb != 20 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let (w, hg, vg, arr) =
        with_params(|sp| (sp.mm.width, sp.mm.horz_gap, sp.mm.vert_gap, sp.mm.arrange));
    write_i32(ctx, pvParam.wrapping_add(4), w)
        && write_i32(ctx, pvParam.wrapping_add(8), hg)
        && write_i32(ctx, pvParam.wrapping_add(12), vg)
        && write_i32(ctx, pvParam.wrapping_add(16), arr)
}

fn set_minimized_metrics(ctx: &Context, pvParam: u32) -> bool {
    let Some(cb) = (pvParam != 0).then(|| read_u32(ctx, pvParam)).flatten() else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if cb != 20 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let (Some(w), Some(hg), Some(vg), Some(arr)) = (
        read_u32(ctx, pvParam.wrapping_add(4)),
        read_u32(ctx, pvParam.wrapping_add(8)),
        read_u32(ctx, pvParam.wrapping_add(12)),
        read_u32(ctx, pvParam.wrapping_add(16)),
    ) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    with_params(|sp| {
        sp.mm.width = (w as i32).max(0);
        sp.mm.horz_gap = (hg as i32).max(0);
        sp.mm.vert_gap = (vg as i32).max(0);
        sp.mm.arrange = (arr as i32) & 0xf;
    });
    true
}

fn get_icon_metrics(ctx: &mut Context, pvParam: u32, wide: bool) -> bool {
    let expected: u32 = if wide { 108 } else { 76 };
    let Some(cb) = (pvParam != 0).then(|| read_u32(ctx, pvParam)).flatten() else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if cb != expected {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let (hs, vs, wrap, lf) = with_params(|sp| {
        (
            sp.icon_h_spacing,
            sp.icon_v_spacing,
            sp.icon_title_wrap,
            sp.icon_font.clone(),
        )
    });
    write_i32(ctx, pvParam.wrapping_add(4), hs)
        && write_i32(ctx, pvParam.wrapping_add(8), vs)
        && write_i32(ctx, pvParam.wrapping_add(12), i32::from(wrap))
        && lf.write(&mut ctx.memory, pvParam.wrapping_add(16), wide)
}

fn set_icon_metrics(ctx: &Context, pvParam: u32, wide: bool) -> bool {
    let expected: u32 = if wide { 108 } else { 76 };
    let Some(cb) = (pvParam != 0).then(|| read_u32(ctx, pvParam)).flatten() else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if cb != expected {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let (Some(hs), Some(vs), Some(wrap), Some(lf)) = (
        read_u32(ctx, pvParam.wrapping_add(4)),
        read_u32(ctx, pvParam.wrapping_add(8)),
        read_u32(ctx, pvParam.wrapping_add(12)),
        LogFont::read(&ctx.memory, pvParam.wrapping_add(16), wide),
    ) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    with_params(|sp| {
        sp.icon_h_spacing = (hs as i32).max(32);
        sp.icon_v_spacing = (vs as i32).max(32);
        sp.icon_title_wrap = wrap != 0;
        sp.icon_font = lf;
    });
    true
}

/// Wine: dlls/user32/sysparams.c SystemParametersInfoW (NtUserSystemParametersInfo).
#[win32_derive::dllexport]
pub fn SystemParametersInfoW(
    ctx: &mut Context,
    uiAction: u32,
    uiParam: u32,
    pvParam: u32,
    fWinIni: u32,
) -> bool {
    spi_impl(ctx, uiAction, uiParam, pvParam, fWinIni, true)
}

/// Wine: dlls/user32/sysparams.c SystemParametersInfoA.
#[win32_derive::dllexport]
pub fn SystemParametersInfoA(
    ctx: &mut Context,
    uiAction: u32,
    uiParam: u32,
    pvParam: u32,
    fWinIni: u32,
) -> bool {
    spi_impl(ctx, uiAction, uiParam, pvParam, fWinIni, false)
}
