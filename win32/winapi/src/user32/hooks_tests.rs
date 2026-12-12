//! WH_CBT hooks: the chain (the thread's hooks, then global ones, newest first), CallNextHookEx,
//! and the CBT codes CreateWindowEx, DestroyWindow and DefWindowProc(WM_SYSCOMMAND) send.
// Expected values: Wine's msg.c test_hooks/test_winevents sequences (WmGlobalHookSeq_2: the old
// local hook, then the global one) and dlls/win32u (window.c NtUserCreateWindowEx, user_destroy_window;
// defwnd.c handle_sys_command: a nonzero hook result cancels). Ported from Wine (attribution only).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{CALLBACK_3, CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WH_CBT: i32 = 5;
const HCBT_CREATEWND: u32 = 3;
const HCBT_DESTROYWND: u32 = 4;
const HCBT_SYSCOMMAND: u32 = 8;
const WM_NCCREATE: u32 = 0x0081;
const WM_SYSCOMMAND: u32 = 0x0112;
const SC_NEXTWINDOW: u32 = 0xf040;
const SC_PREVWINDOW: u32 = 0xf050;
const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;

/// (hook handle, code, wParam) for each hook call.
type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 3]>>>;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

type Handler = std::rc::Rc<dyn Fn(&mut Context, u32, [u32; 5])>;

/// ON_CALLBACK running `h`, put back before `h` runs: test_util takes the callback out while it
/// runs, and a hook's CallNextHookEx calls the next hook (the same callback) inside it.
fn reentrant(h: Handler) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            reentrant(h.clone());
            h(ctx, addr, a);
        }))
    });
}

/// Hooks record their call and pass it on unless `block` names the code; window procedures
/// answer WM_NCCREATE TRUE.
fn install_callbacks(calls: &Calls, block: std::rc::Rc<std::cell::Cell<u32>>) {
    let calls = calls.clone();
    reentrant(std::rc::Rc::new(move |ctx: &mut Context, addr, a| {
        if addr == CALLBACK_3 {
            let hook = super::hooks::current_hook().unwrap_or(0);
            calls.borrow_mut().push([hook, a[0], a[1]]);
            ctx.cpu.regs.eax = if block.get() == a[0] {
                1
            } else {
                CallNextHookEx(ctx, hook, a[0] as i32, a[1], a[2])
            };
        } else {
            ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
        }
    }));
}

fn register(ctx: &mut Context) {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"HookTestClass\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

fn create(ctx: &mut Context) -> u32 {
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR + 0x400),
        Ptr::new(0),
        0,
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

/// A thread's own CBT hook runs before a global one, each newest first, and CallNextHookEx
/// passes the call down the chain (WmGlobalHookSeq_2).
#[test]
fn cbt_chain_order_and_call_next() {
    in_own_process(
        concat!(module_path!(), "::cbt_chain_order_and_call_next"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            install_callbacks(&calls, Default::default());
            register(ctx);
            let tid = ctx.thread_id;
            let global = SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0x40_0000, 0);
            let local1 = SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid);
            let local2 = SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid);
            assert!(global != 0 && local1 != 0 && local2 != 0);
            let hwnd = create(ctx);
            assert_ne!(hwnd, 0);
            calls.borrow_mut().clear();
            DefWindowProcA(
                ctx,
                HWND::from_raw(hwnd),
                Err(WM_SYSCOMMAND),
                SC_NEXTWINDOW,
                0,
            );
            assert_eq!(
                *calls.borrow(),
                [
                    [local2, HCBT_SYSCOMMAND, SC_NEXTWINDOW],
                    [local1, HCBT_SYSCOMMAND, SC_NEXTWINDOW],
                    [global, HCBT_SYSCOMMAND, SC_NEXTWINDOW],
                ]
            );
            // Unhooked, a hook is out of the chain; CallNextHookEx outside a hook is 0.
            assert!(UnhookWindowsHookEx(ctx, local2));
            calls.borrow_mut().clear();
            DefWindowProcA(
                ctx,
                HWND::from_raw(hwnd),
                Err(WM_SYSCOMMAND),
                SC_PREVWINDOW,
                0,
            );
            assert_eq!(
                *calls.borrow(),
                [
                    [local1, HCBT_SYSCOMMAND, SC_PREVWINDOW],
                    [global, HCBT_SYSCOMMAND, SC_PREVWINDOW],
                ]
            );
            assert_eq!(CallNextHookEx(ctx, local1, 0, 0, 0), 0);
            assert!(UnhookWindowsHookEx(ctx, local1));
            assert!(UnhookWindowsHookEx(ctx, global));
            set_last_error(0xdead_beef);
            assert!(!UnhookWindowsHookEx(ctx, global));
            assert_eq!(last_error(), 1404); // ERROR_INVALID_HOOK_HANDLE
        },
    );
}

/// HCBT_CREATEWND comes with the new window's handle before WM_NCCREATE; a nonzero result
/// fails the creation (Wine: NtUserCreateWindowEx frees the handle, returns 0).
/// HCBT_DESTROYWND: a nonzero result keeps the window (user_destroy_window returns FALSE).
#[test]
fn cbt_create_and_destroy_can_be_refused() {
    in_own_process(
        concat!(module_path!(), "::cbt_create_and_destroy_can_be_refused"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            let block = std::rc::Rc::new(std::cell::Cell::new(0));
            install_callbacks(&calls, block.clone());
            register(ctx);
            let tid = ctx.thread_id;
            let hook = SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0, tid);
            let hwnd = create(ctx);
            assert_ne!(hwnd, 0);
            assert_eq!(*calls.borrow(), [[hook, HCBT_CREATEWND, hwnd]]);

            block.set(HCBT_DESTROYWND);
            calls.borrow_mut().clear();
            assert!(!DestroyWindow(ctx, HWND::from_raw(hwnd)));
            assert!(IsWindow(ctx, HWND::from_raw(hwnd)));
            assert_eq!(*calls.borrow(), [[hook, HCBT_DESTROYWND, hwnd]]);
            block.set(0);
            assert!(DestroyWindow(ctx, HWND::from_raw(hwnd)));

            block.set(HCBT_CREATEWND);
            calls.borrow_mut().clear();
            assert_eq!(create(ctx), 0);
            let refused = calls.borrow()[0][2];
            assert_ne!(refused, 0);
            assert!(!IsWindow(ctx, HWND::from_raw(refused)));
            assert!(UnhookWindowsHookEx(ctx, hook));
        },
    );
}

/// A thread's end frees its windows with no messages (Wine: msg.c test_winevents "window
/// should be destroyed on thread exit"; dlls/win32u/window.c destroy_thread_windows sends
/// none) and removes the hooks it installed (server/hook.c remove_thread_hooks).
#[test]
fn thread_end_takes_its_windows_and_hooks() {
    in_own_process(
        concat!(module_path!(), "::thread_end_takes_its_windows_and_hooks"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            install_callbacks(&calls, Default::default());
            register(ctx);
            let tid = ctx.thread_id;
            let hwnd = create(ctx);
            assert_ne!(hwnd, 0);
            let hook = SetWindowsHookExA(ctx, WH_CBT, CALLBACK_3, 0x40_0000, 0);
            assert_ne!(hook, 0);
            // From here every callback (window procedure or hook) is recorded.
            let seen = calls.clone();
            reentrant(std::rc::Rc::new(move |_ctx: &mut Context, addr, a| {
                seen.borrow_mut().push([addr, a[0], a[1]]);
            }));
            calls.borrow_mut().clear();
            crate::user32::thread_ended(ctx, tid);
            assert!(!IsWindow(ctx, HWND::from_raw(hwnd)));
            assert!(calls.borrow().is_empty());
            assert!(!UnhookWindowsHookEx(ctx, hook));
        },
    );
}
