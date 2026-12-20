//! WH_CBT HCBT_ACTIVATE: the hooks are called before a window is activated, with the window in
//! wParam and a CBTACTIVATESTRUCT {fMouse, hWndActive} in lParam; a nonzero result refuses the
//! activation. Wine: dlls/win32u/input.c set_active_window (call_hooks before the old window's
//! WM_NCACTIVATE); dlls/user32/tests/msg.c cbt_hook_proc, dialog.c msgbox_hook_proc.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_3, CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WH_CBT: i32 = 5;
const HCBT_ACTIVATE: u32 = 5;
const WM_NCCREATE: u32 = 0x0081;
const WS_POPUP: u32 = 0x8000_0000;
const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

type Handler = std::rc::Rc<dyn Fn(&mut Context, u32, [u32; 5])>;

/// ON_CALLBACK running `h`, put back before it runs.
fn reentrant(h: Handler) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            reentrant(h.clone());
            h(ctx, addr, a);
        }))
    });
}

fn popup(ctx: &mut Context) -> u32 {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"CbtActivate\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(100),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
    .to_raw()
}

/// SetActiveWindow calls the WH_CBT hooks with HCBT_ACTIVATE (wParam the window, lParam
/// {fMouse 0, hWndActive the old active window}); a hook's nonzero result refuses it: the
/// active window stays, SetActiveWindow returns 0.
#[test]
fn hcbt_activate_called_and_refuses() {
    in_own_process(
        concat!(module_path!(), "::hcbt_activate_called_and_refuses"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let refuse = std::rc::Rc::new(std::cell::Cell::new(false));
            let (s, r) = (seen.clone(), refuse.clone());
            reentrant(std::rc::Rc::new(move |ctx: &mut Context, addr, a| {
                if addr == CALLBACK_3 {
                    if a[0] == HCBT_ACTIVATE {
                        let cbt = ctx.memory.read::<[u32; 2]>(a[2]);
                        s.borrow_mut().push((a[1], cbt));
                    }
                    ctx.cpu.regs.eax = (r.get() && a[0] == HCBT_ACTIVATE) as u32;
                } else {
                    ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
                }
            }));
            let a = popup(ctx);
            let b = popup(ctx);
            assert!(a != 0 && b != 0);
            SetActiveWindow(ctx, HWND::from_raw(a));
            let tid = ctx.thread_id;
            assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid), 0);
            assert_eq!(SetActiveWindow(ctx, HWND::from_raw(b)).to_raw(), a);
            assert_eq!(seen.borrow().as_slice(), &[(b, [0, a])]);
            refuse.set(true);
            assert_eq!(SetActiveWindow(ctx, HWND::from_raw(a)).to_raw(), 0);
            assert_eq!(GetActiveWindow(ctx).to_raw(), b);
        },
    );
}
