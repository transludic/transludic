//! The default screen (THESEUS_SCREEN unset): 1024x768, a desktop of the games' era, larger
//! than the 640x480 main windows (648x507 with their frame) that WM_GETMINMAXINFO's max-track
//! size (SM_CXMAXTRACK/SM_CYMAXTRACK, the screen plus the frame) must not cut. Wine's default
//! monitor is 1024x768 too (dlls/win32u/sysparams.c monitor_get_rect's `rect = {0, 0, 1024,
//! 768}`, and the null driver's modes list 640x480, 800x600 and 1024x768), and our GetDeviceCaps
//! HORZRES/VERTRES and SPI_GETWORKAREA already report 1024x768.

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const DEVMODE: u32 = 0x1_0000;
const STR: u32 = 0x1_0400;
const ENUM_CURRENT_SETTINGS: u32 = 0xffff_ffff;
const ENUM_REGISTRY_SETTINGS: u32 = 0xffff_fffe;

fn unset_screen() {
    // SAFETY: the test's own process, before any thread of it reads the environment.
    unsafe { envvar::remove_var("THESEUS_SCREEN") };
}

/// DEVMODEA's dmPelsWidth and dmPelsHeight (offsets 108 and 112), and dmBitsPerPel (104).
fn enum_mode(ctx: &mut runtime::Context, mode: u32) -> (u32, u32, u32) {
    ctx.memory[DEVMODE..][..156].fill(0);
    ctx.memory.write::<u16>(DEVMODE + 36, 156); // dmSize
    assert!(EnumDisplaySettingsA(ctx, 0, mode, DEVMODE));
    (
        ctx.memory.read::<u32>(DEVMODE + 108),
        ctx.memory.read::<u32>(DEVMODE + 112),
        ctx.memory.read::<u32>(DEVMODE + 104),
    )
}

/// Every API that reports the screen agrees on 1024x768. Microsoft (GetSystemMetrics docs):
/// SM_CXSCREEN/SM_CYSCREEN are the primary display's size, the virtual screen is the screen's
/// with one monitor, and the max-track size is the screen plus the sizing frame (the 640x480
/// table's 652x492: 1036x780 here).
#[test]
fn default_screen_is_1024x768() {
    in_own_process(
        concat!(module_path!(), "::default_screen_is_1024x768"),
        || {
            unset_screen();
            let mut ctx = context_of(0x2_0000);
            let ctx = &mut ctx;
            assert_eq!(screen(), (1024, 768));
            let m = |ctx: &mut runtime::Context, i: u32| GetSystemMetrics(ctx, i);
            assert_eq!((m(ctx, 0), m(ctx, 1)), (1024, 768)); // SM_CX/CYSCREEN
            assert_eq!((m(ctx, 16), m(ctx, 17)), (1024, 768)); // SM_CX/CYFULLSCREEN
            assert_eq!((m(ctx, 78), m(ctx, 79)), (1024, 768)); // SM_CX/CYVIRTUALSCREEN
            assert_eq!((m(ctx, 59), m(ctx, 60)), (1036, 780)); // SM_CX/CYMAXTRACK
            assert_eq!(display_mode(), (1024, 768, 32));
            assert_eq!(registry_mode(), (1024, 768, 32));
            assert_eq!(enum_mode(ctx, ENUM_CURRENT_SETTINGS), (1024, 768, 32));
            assert_eq!(enum_mode(ctx, ENUM_REGISTRY_SETTINGS), (1024, 768, 32));
            // The desktop window's rect stays DESKTOP_SIZE (issue 487's split, still faked).
            assert_eq!(desktop_size(), DESKTOP_SIZE);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, n)| *area == "user32"
                        && what.starts_with("GetSystemMetrics(SM_CXSCREEN")
                        && *n > 0),
                "issue 487's faked! line fires for the 1024x768 screen"
            );
        },
    );
}

/// A fullscreen game still gets the modes it asks for: 640x480 and 800x600 are offered and
/// setting one is a real change (WM_DISPLAYCHANGE's condition), and restoring returns to the
/// 1024x768 desktop. Wine: dlls/win32u/sysparams.c (the null driver's mode list), and
/// dlls/ddraw/tests/ddraw7.c test_coop_level_mode_set (the registry mode back on restore).
#[test]
fn fullscreen_modes_below_the_desktop() {
    in_own_process(
        concat!(module_path!(), "::fullscreen_modes_below_the_desktop"),
        || {
            unset_screen();
            assert!(mode_supported((640, 480, 16)));
            assert!(mode_supported((640, 480, 32)));
            assert!(mode_supported((800, 600, 16)));
            assert!(set_mode(Some((640, 480, 16))));
            assert_eq!(display_mode(), (640, 480, 16));
            assert!(set_mode(Some((640, 480, 32))));
            assert_eq!(display_mode(), (640, 480, 32));
            assert!(set_mode(None));
            assert_eq!(display_mode(), (1024, 768, 32));
            // The registry's own mode is no change.
            assert!(!set_mode(Some((1024, 768, 32))));
        },
    );
}

/// A window created without a size (CW_USEDEFAULT) on the single-window path stays 640x480,
/// not the screen's size: on Windows a default window isn't the size of the desktop either
/// (Wine: dlls/win32u/window.c fix_cs_coordinates, three quarters of the work area), and the
/// browser canvas follows the window.
#[test]
fn default_window_is_not_the_screen() {
    in_own_process(
        concat!(module_path!(), "::default_window_is_not_the_screen"),
        || {
            unset_screen();
            let mut ctx = context_of(0x2_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            // The single-window path: a program whose RegisterClass window.rs keeps (no
            // THESEUS_CLASS_WINDOWS) creates its window there, by any class name.
            state().windows.borrow_mut().legacy_class = true;
            crate::guest::write_bytes(&mut ctx.memory, STR, b"LegacyClass\0");
            crate::guest::write_bytes(&mut ctx.memory, STR + 0x40, b"t\0");
            let use_default = 0x8000_0000u32;
            let _ = CreateWindowExA(
                ctx,
                0,
                Ptr::new(STR),
                Ptr::new(STR + 0x40),
                0x00cf_0000, // WS_OVERLAPPEDWINDOW
                use_default as i32,
                use_default as i32,
                CW::from_abi(use_default),
                CW::from_abi(use_default),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            assert_eq!(host_window_size(), Some((640, 480)));
        },
    );
}
