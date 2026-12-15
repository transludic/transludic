//! Hiding the active window activates another, its shown owned popup included (issue 1801:
//! owned windows were never candidates, so nothing was activated). Wine: dlls/win32u/window.c
//! activate_other_window (no owner exclusion: GW_HWNDNEXT below the window, then from the top).

use crate::{
    FromABIParam, Ptr,
    test_util::in_own_process,
    user32::host_focus_tests::{Calls, context, pump, table_window, wndproc},
    user32::*,
};

const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
/// The class table_window registers (its name, where it writes it).
const CLASS: u32 = 0x1_0000 + 0x400;

// provenance: wine-informed dlls/win32u/window.c activate_other_window
#[test]
fn hide_owner_activates_owned_popup() {
    in_own_process(
        concat!(module_path!(), "::hide_owner_activates_owned_popup"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let owner = table_window(ctx);
            let popup = CreateWindowExA(
                ctx,
                0,
                Ptr::new(CLASS),
                Ptr::new(0),
                WS_POPUP | WS_VISIBLE,
                10,
                10,
                CW::from_abi(50),
                CW::from_abi(50),
                HWND::from_raw(owner),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!popup.is_null());
            pump(ctx);
            SetActiveWindow(ctx, HWND::from_raw(owner));
            assert_eq!(GetActiveWindow(ctx).to_raw(), owner);
            ShowWindow(ctx, HWND::from_raw(owner), 0); // SW_HIDE
            assert_eq!(GetActiveWindow(ctx), popup);
        },
    );
}

// provenance: wine-informed dlls/win32u/window.c NtUserCreateWindowEx
/// A window whose WM_CREATE fails is destroyed as DestroyWindow does: the popup its WM_CREATE
/// made, which it owns, goes first, so it isn't left active with its owner gone (issue 1801).
#[test]
fn failed_create_destroys_owned_popup() {
    in_own_process(
        concat!(module_path!(), "::failed_create_destroys_owned_popup"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            table_window(ctx); // (registers the class)
            let popup = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let p = popup.clone();
            crate::test_util::ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, _addr, a| {
                    let mut ret = (a[1] == 0x0081) as u32; // WM_NCCREATE
                    if a[1] == 0x0001 && p.get() == 0 {
                        // WM_CREATE of the owner: an owned popup, then failure.
                        p.set(u32::MAX);
                        let h = CreateWindowExA(
                            ctx,
                            0,
                            Ptr::new(CLASS),
                            Ptr::new(0),
                            WS_POPUP | WS_VISIBLE,
                            0,
                            0,
                            CW::from_abi(10),
                            CW::from_abi(10),
                            HWND::from_raw(a[0]),
                            0,
                            0x40_0000,
                            Ptr::new(0),
                        );
                        p.set(h.to_raw());
                        ret = u32::MAX;
                    }
                    ctx.cpu.regs.eax = ret;
                }))
            });
            let owner = CreateWindowExA(
                ctx,
                0,
                Ptr::new(CLASS),
                Ptr::new(0),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                CW::from_abi(50),
                CW::from_abi(50),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(owner.is_null());
            let p = popup.get();
            assert!(p != 0 && p != u32::MAX);
            assert!(!IsWindow(ctx, HWND::from_raw(p)));
            assert_ne!(GetActiveWindow(ctx).to_raw(), p);
        },
    );
}
