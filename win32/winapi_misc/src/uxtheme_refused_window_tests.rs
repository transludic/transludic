//! EnableThemeDialogTexture's setting of a window that was refused while it was created:
//! uxtheme/testdata/uxtheme_refused_window.wine.txt, the output of deusex-web's
//! tools/wineprobe/uxtheme_refused_window.c under Wine 12.

use std::{cell::RefCell, rc::Rc};

use super::*;
use crate::test_util::{CALLBACK_4, ON_CALLBACK};

const RECORDING: &str = include_str!("uxtheme/testdata/uxtheme_refused_window.wine.txt");
const CLASS: u32 = 0x1_0000;
const WNDCLASS: u32 = 0x1_0100;
const WM_CREATE: u32 = 0x0001;
const WM_NCCREATE: u32 = 0x0081;

/// Compares the recording's line for `case` with a window whose procedure answers `reply` to
/// `message` after it turned the setting on.
fn check(name: &str, case: &str, message: u32, reply: u32) {
    crate::test_util::in_own_process(name, || {
        let mut ctx = crate::test_util::context_of(4 << 20);
        let ctx = &mut ctx;
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        crate::guest::write_bytes(&mut ctx.memory, CLASS, b"refused\0");
        let class: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, CLASS, 0];
        ctx.memory.write(WNDCLASS, class);
        assert_ne!(crate::user32::RegisterClassExA(ctx, WNDCLASS), 0);

        // The window refused, and what its procedure saw.
        let seen = Rc::new(RefCell::new((0, String::new())));
        let to = seen.clone();
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, a| {
                ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                if a[1] == message {
                    let r = EnableThemeDialogTexture(ctx, a[0], 6);
                    let on = u32::from(IsThemeDialogTextureEnabled(ctx, a[0]));
                    *to.borrow_mut() = (a[0], format!("enable {r:08x} on {on}"));
                    ctx.cpu.regs.eax = reply;
                }
            }))
        });
        let w = crate::user32::CreateWindowExA(
            ctx,
            0,
            crate::Ptr::new(CLASS),
            crate::Ptr::new(0),
            0x8000_0000, // WS_POPUP
            0,
            0,
            <crate::user32::CW as crate::FromABIParam>::from_abi(10),
            <crate::user32::CW as crate::FromABIParam>::from_abi(10),
            crate::user32::HWND::from_raw(0),
            0,
            0x40_0000,
            crate::Ptr::new(0),
        );
        let (hwnd, during) = seen.take();
        let after = u32::from(IsThemeDialogTextureEnabled(ctx, hwnd));
        let made = u32::from(w.to_raw() != 0);
        let got = format!("{case}: {during}; window {made} on afterwards {after}");
        let want = RECORDING.lines().find(|l| l.starts_with(case));
        assert_eq!(Some(got.as_str()), want);
    });
}

#[test]
fn the_setting_goes_with_the_window() {
    let name = concat!(module_path!(), "::the_setting_goes_with_the_window");
    check(name, "WM_CREATE -1", WM_CREATE, u32::MAX);
}
