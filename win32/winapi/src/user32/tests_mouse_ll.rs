//! WH_MOUSE_LL hooks for injected mouse input (mouse_event). Expected values ported from Wine's
//! dlls/user32/tests/input.c test_SendInput_mouse_messages (attribution only): a 1-pixel move
//! calls the hooks (input.c:4290: "WH_MOUSE_LL hook is called even with 1 pixel moves") with the
//! new position (ll_hook_setpos_proc: (51, 49) from (50, 50)), newest hook first, each seeing
//! the MSLLHOOKSTRUCT the one before changed (ll_hook_getpos_proc: (40, 40)) and the cursor a
//! hook moved (GetCursorPos (60, 60)); the last records WM_MOUSEMOVE at (40, 40) with
//! LLMHF_INJECTED and no data (mouse_move); a move of nothing calls no hook (input.c:4280).

use runtime::Context;

use crate::{
    Ptr,
    test_util::{CALLBACK_3, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WH_MOUSE_LL: i32 = 14;
const MOUSEEVENTF_MOVE: u32 = 1;
const WM_MOUSEMOVE: u32 = 0x200;
const P: u32 = 0x1_0000;

/// What each hook call saw: (hook, code, wParam, MSLLHOOKSTRUCT pt.x, pt.y, mouseData, flags,
/// cursor x, cursor y).
type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 9]>>>;

fn cursor(ctx: &mut Context) -> (u32, u32) {
    assert!(GetCursorPos(ctx, Ptr::new(P)));
    (ctx.memory.read::<u32>(P), ctx.memory.read::<u32>(P + 4))
}

/// Hooks record their call; the newest (`setpos`) then moves the cursor to (60, 60) and changes
/// the struct's point to (40, 40), as Wine's ll_hook_setpos_proc. A hook in `block` answers 1.
fn install(calls: &Calls, setpos: std::rc::Rc<std::cell::Cell<u32>>, block: u32) {
    let calls = calls.clone();
    let h: std::rc::Rc<dyn Fn(&mut Context, u32, [u32; 5])> =
        std::rc::Rc::new(move |ctx: &mut Context, addr, a| {
            assert_eq!(addr, CALLBACK_3);
            let hook = super::hooks::current_hook().unwrap_or(0);
            let l = a[2];
            let (cx, cy) = cursor(ctx);
            let rd = |ctx: &Context, off: u32| ctx.memory.read::<u32>(l + off);
            calls.borrow_mut().push([
                hook,
                a[0],
                a[1],
                rd(ctx, 0),
                rd(ctx, 4),
                rd(ctx, 8),
                rd(ctx, 12),
                cx,
                cy,
            ]);
            if hook == setpos.get() {
                assert!(SetCursorPos(ctx, 60, 60));
                ctx.memory.write::<u32>(l, 40);
                ctx.memory.write::<u32>(l + 4, 40);
            }
            ctx.cpu.regs.eax = if hook == block {
                1
            } else {
                CallNextHookEx(ctx, hook, a[0] as i32, a[1], a[2])
            };
        });
    reentrant(h);
}

fn reentrant(h: std::rc::Rc<dyn Fn(&mut Context, u32, [u32; 5])>) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            reentrant(h.clone());
            h(ctx, addr, a);
        }))
    });
}

#[test]
fn mouse_ll_hooks_see_injected_moves() {
    in_own_process(
        concat!(module_path!(), "::mouse_ll_hooks_see_injected_moves"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            let calls = Calls::default();
            let setpos = std::rc::Rc::new(std::cell::Cell::new(0));
            install(&calls, setpos.clone(), 0);
            assert!(SetCursorPos(ctx, 50, 50));
            let ms = SetWindowsHookExW(ctx, WH_MOUSE_LL, CALLBACK_3, 0x40_0000, 0);
            let getpos = SetWindowsHookExW(ctx, WH_MOUSE_LL, CALLBACK_3, 0x40_0000, 0);
            let set = SetWindowsHookExW(ctx, WH_MOUSE_LL, CALLBACK_3, 0x40_0000, 0);
            assert!(ms != 0 && getpos != 0 && set != 0);
            setpos.set(set);

            // SetCursorPos and a move of nothing call no hook.
            assert!(SetCursorPos(ctx, 50, 50));
            mouse_event(ctx, MOUSEEVENTF_MOVE, 0, 0, 0, 0);
            assert!(calls.borrow().is_empty());

            mouse_event(ctx, MOUSEEVENTF_MOVE, 1, -1i32 as u32, 0, 0);
            let m = WM_MOUSEMOVE;
            assert_eq!(
                *calls.borrow(),
                [
                    [set, 0, m, 51, 49, 0, 1, 50, 50],
                    [getpos, 0, m, 40, 40, 0, 1, 60, 60],
                    [ms, 0, m, 40, 40, 0, 1, 60, 60],
                ]
            );
        },
    );
}

/// A hook answering nonzero drops the input: the cursor stays (Wine: server/queue.c, a nonzero
/// MSG_HOOK_LL reply frees the hardware message instead of queueing it).
#[test]
fn mouse_ll_hook_can_drop_a_move() {
    in_own_process(
        concat!(module_path!(), "::mouse_ll_hook_can_drop_a_move"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            let calls = Calls::default();
            let first = SetWindowsHookExW(ctx, WH_MOUSE_LL, CALLBACK_3, 0x40_0000, 0);
            let blocker = SetWindowsHookExW(ctx, WH_MOUSE_LL, CALLBACK_3, 0x40_0000, 0);
            install(&calls, Default::default(), blocker);
            assert!(SetCursorPos(ctx, 50, 50));
            mouse_event(ctx, MOUSEEVENTF_MOVE, 5, 5, 0, 0);
            // The blocking hook is the newest: the older one isn't called.
            assert_eq!(calls.borrow().len(), 1);
            assert_eq!(calls.borrow()[0][0], blocker);
            assert_eq!(cursor(ctx), (50, 50));
            assert!(UnhookWindowsHookEx(ctx, blocker));
            calls.borrow_mut().clear();
            mouse_event(ctx, MOUSEEVENTF_MOVE, 5, 5, 0, 0);
            assert_eq!(calls.borrow().len(), 1);
            assert_eq!(calls.borrow()[0][0], first);
            assert_eq!(cursor(ctx), (55, 55));
        },
    );
}
