//! shcore.dll: the DPI functions (winapi user32/dpi.rs).
// provenance-default: clean (Microsoft: each function's page)

use runtime::Context;

use crate::{
    Ptr,
    user32::{Awareness, declare_dpi_awareness, declared_dpi_awareness, reported_dpi},
};

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_ACCESSDENIED: u32 = 0x8007_0005;

/// Microsoft, SetProcessDpiAwareness: PROCESS_DPI_UNAWARE 0, PROCESS_SYSTEM_DPI_AWARE 1,
/// PROCESS_PER_MONITOR_DPI_AWARE 2; another value is E_INVALIDARG, a second declaration (an
/// earlier call or the manifest) E_ACCESSDENIED.
// Wine: none, it agrees with Microsoft's page.
#[win32_derive::dllexport(nolock)]
pub fn SetProcessDpiAwareness(ctx: &mut Context, value: u32) -> u32 {
    let a = match value {
        0 => Awareness::Unaware,
        1 => Awareness::System,
        2 => Awareness::PerMonitor,
        _ => return E_INVALIDARG,
    };
    match declare_dpi_awareness(ctx, a) {
        true => S_OK,
        false => E_ACCESSDENIED,
    }
}

/// Microsoft, GetProcessDpiAwareness, of this process (NULL or its handle).
#[win32_derive::dllexport(nolock)]
pub fn GetProcessDpiAwareness(ctx: &mut Context, hprocess: u32, value: Ptr<u32>) -> u32 {
    if !matches!(hprocess, 0 | u32::MAX) {
        crate::faked::faked!(
            "shcore",
            "GetProcessDpiAwareness of a process handle: this process's answer"
        );
    }
    let v = match declared_dpi_awareness(ctx) {
        Some(Awareness::System) => 1,
        Some(Awareness::PerMonitor | Awareness::PerMonitorV2) => 2,
        Some(Awareness::Unaware | Awareness::UnawareGdiScaled) | None => 0,
    };
    match value.write(&mut ctx.memory, v) {
        Some(()) => S_OK,
        None => E_INVALIDARG,
    }
}

/// Microsoft, GetDpiForMonitor: the same DPI across and down for every MDT_* (0 to 2); another
/// type, no monitor or no place for the answer is E_INVALIDARG.
#[win32_derive::dllexport(nolock)]
pub fn GetDpiForMonitor(
    ctx: &mut Context,
    hmonitor: u32,
    dpiType: u32,
    dpiX: Ptr<u32>,
    dpiY: Ptr<u32>,
) -> u32 {
    // (There is one monitor.)
    const MONITOR_DEFAULTTOPRIMARY: u32 = 1;
    let monitor = crate::user32::MonitorFromPoint(ctx, 0, 0, MONITOR_DEFAULTTOPRIMARY);
    if hmonitor != monitor || dpiType > 2 {
        return E_INVALIDARG;
    }
    if dpiType != 0 && crate::user32::uses_vulkan() {
        crate::faked::faked!(
            kind: "differs",
            "shcore",
            "GetDpiForMonitor of MDT_ANGULAR_DPI or MDT_RAW_DPI: the effective DPI"
        );
    }
    declared_dpi_awareness(ctx);
    let dpi = reported_dpi();
    let written = dpiX
        .write(&mut ctx.memory, dpi)
        .and_then(|()| dpiY.write(&mut ctx.memory, dpi));
    match written {
        Some(()) => S_OK,
        None => E_INVALIDARG,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Microsoft, SetProcessDpiAwareness: "The possible values": S_OK, E_INVALIDARG,
    // E_ACCESSDENIED. (The test's program has no manifest. A declaration is the process's.)
    #[test]
    fn declared_once() {
        crate::test_util::in_own_process(concat!(module_path!(), "::declared_once"), || {
            let mut ctx = crate::test_util::context();
            // (Whose resources hold the manifest.)
            crate::kernel32::init_state(0, 0..0);
            let at = || Ptr::new(0x2000);
            assert_eq!(GetProcessDpiAwareness(&mut ctx, 0, at()), S_OK);
            assert_eq!(ctx.memory.read::<u32>(0x2000), 0);
            assert_eq!(SetProcessDpiAwareness(&mut ctx, 3), E_INVALIDARG);
            assert_eq!(SetProcessDpiAwareness(&mut ctx, 2), S_OK);
            assert_eq!(SetProcessDpiAwareness(&mut ctx, 1), E_ACCESSDENIED);
            assert_eq!(GetProcessDpiAwareness(&mut ctx, u32::MAX, at()), S_OK);
            assert_eq!(ctx.memory.read::<u32>(0x2000), 2);
            // Not a program that uses Vulkan: the DPI it was always told.
            let y = || Ptr::new(0x2004);
            assert_eq!(GetDpiForMonitor(&mut ctx, 1, 0, at(), y()), S_OK);
            assert_eq!(ctx.memory.read::<[u32; 2]>(0x2000), [96, 96]);
            assert_eq!(GetDpiForMonitor(&mut ctx, 0, 0, at(), y()), E_INVALIDARG);
            assert_eq!(GetDpiForMonitor(&mut ctx, 1, 3, at(), y()), E_INVALIDARG);
        });
    }
}

#[cfg(test)]
#[path = "tests_shcore_review.rs"]
mod tests_review;
