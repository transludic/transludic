//! Display modes: the window is the display, so report a few modes and accept any change.

#![allow(non_snake_case, unused_variables)]

use crate::Context;

const MODES: [(u32, u32); 3] = [(640, 480), (800, 600), (1024, 768)];
const ENUM_CURRENT_SETTINGS: u32 = 0xffff_ffff;

/// Fill a DEVMODE: `name_units` is the byte size of a 32-character name (32 for A, 64 for W).
fn enum_display_settings(ctx: &mut Context, mode: u32, devmode: u32, name_units: u32) -> bool {
    let (w, h) = match mode {
        ENUM_CURRENT_SETTINGS => MODES[0],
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
