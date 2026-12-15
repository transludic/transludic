//! SetWindowPos of a child window without SWP_NOACTIVATE sends it WM_CHILDACTIVATE (issue
//! 1805). Wine: dlls/win32u/window.c set_window_pos; dlls/user32/tests/msg.c (the MDI child
//! sequences' WM_CHILDACTIVATE, sent).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{ON_CALLBACK, in_own_process},
    user32::host_focus_tests::{context, pump, table_window},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WM_NCCREATE: u32 = 0x0081;
const WM_CHILDACTIVATE: u32 = 0x0022;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOZORDER: u32 = 0x4;
const SWP_NOACTIVATE: u32 = 0x10;
/// The class table_window registers (its name, where it writes it).
const CLASS: u32 = 0x1_0000 + 0x400;

// provenance: wine-informed dlls/win32u/window.c set_window_pos
#[test]
fn set_window_pos_child_activate() {
    in_own_process(
        concat!(module_path!(), "::set_window_pos_child_activate"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let got = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u32>::new()));
            let g = got.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    if a[1] == WM_CHILDACTIVATE {
                        g.borrow_mut().push(a[0]);
                    }
                    ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
                }))
            });
            let parent = table_window(ctx);
            let child = CreateWindowExA(
                ctx,
                0,
                Ptr::new(CLASS),
                Ptr::new(0),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                CW::from_abi(20),
                CW::from_abi(20),
                HWND::from_raw(parent),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!child.is_null());
            pump(ctx);
            got.borrow_mut().clear();
            let keep = SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER;
            assert!(SetWindowPos(
                ctx,
                child,
                0,
                0,
                0,
                0,
                0,
                keep | SWP_NOACTIVATE
            ));
            assert!(got.borrow().is_empty());
            assert!(SetWindowPos(ctx, child, 0, 0, 0, 0, 0, keep));
            assert_eq!(*got.borrow(), [child.to_raw()]);
        },
    );
}
