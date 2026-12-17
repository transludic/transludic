//! BroadcastSystemMessage(A/W/ExA/ExW). Expected values ported from Wine's
//! dlls/user32/tests/broadcast.c test_parameters/test_parametersEx (an unknown flag: 0 and
//! ERROR_INVALID_PARAMETER; BSF_POSTMESSAGE: 1, the window procedure not called yet;
//! BSF_SENDNOTIFYMESSAGE to this thread's window: 1, called before it returns) and Wine's
//! dlls/user32/message.c bcast_childwindow (BSF_QUERY: a BROADCAST_QUERY_DENY answer fails it;
//! BSF_IGNORECURRENTTASK skips this process's windows).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const RECIPS: u32 = 0x1_0a00;
const MSG: u32 = 0x1_0b00;
const WM_NULL: u32 = 0;
const WM_NCCREATE: u32 = 0x81;
const WS_POPUP: u32 = 0x8000_0000;
const BSF_QUERY: u32 = 0x1;
const BSF_IGNORECURRENTTASK: u32 = 0x2;
const BSF_POSTMESSAGE: u32 = 0x10;
const BSF_SENDNOTIFYMESSAGE: u32 = 0x100;
const BSM_APPLICATIONS: u32 = 0x8;
const BROADCAST_QUERY_DENY: u32 = 0x424D_5144;
const ERROR_INVALID_PARAMETER: u32 = 87;

type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 4]>>>;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// The window procedure: records WM_NULL calls and answers their lParam, as broadcast.c's
/// main_window_procA.
fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            if a[1] == WM_NULL {
                calls.borrow_mut().push([a[0], a[1], a[2], a[3]]);
            }
            ctx.cpu.regs.eax = if a[1] == WM_NULL {
                a[3]
            } else {
                u32::from(a[1] == WM_NCCREATE)
            };
        }))
    });
}

fn window(ctx: &mut Context) -> u32 {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"BcastTest\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        WS_POPUP,
        100,
        100,
        CW::from_abi(200),
        CW::from_abi(200),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
    .to_raw()
}

fn recips(ctx: &mut Context) -> u32 {
    ctx.memory.write::<u32>(RECIPS, BSM_APPLICATIONS);
    RECIPS
}

#[test]
fn broadcast_flags_and_delivery() {
    in_own_process(
        concat!(module_path!(), "::broadcast_flags_and_delivery"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let hwnd = window(ctx);
            assert_ne!(hwnd, 0);

            // An unknown flag: 0, ERROR_INVALID_PARAMETER (each entry point).
            for f in 0..4 {
                crate::kernel32::set_last_error(0xcafe_babe);
                let r = recips(ctx);
                let ret = match f {
                    0 => BroadcastSystemMessageA(ctx, 0x8000_0000, r, WM_NULL, 0, 0),
                    1 => BroadcastSystemMessageW(ctx, 0x8000_0000, r, WM_NULL, 0, 0),
                    2 => BroadcastSystemMessageExA(ctx, 0x8000_0000, r, WM_NULL, 0, 0, 0),
                    _ => BroadcastSystemMessageExW(ctx, 0x8000_0000, r, WM_NULL, 0, 0, 0),
                };
                assert_eq!(ret, 0);
                assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
            }
            assert!(calls.borrow().is_empty());

            // BSF_POSTMESSAGE: queued, not called yet.
            let r = recips(ctx);
            let flags = BSF_POSTMESSAGE | BSF_SENDNOTIFYMESSAGE;
            assert_eq!(BroadcastSystemMessageA(ctx, flags, r, WM_NULL, 100, 0), 1);
            assert!(calls.borrow().is_empty());
            assert!(PeekMessageA(ctx, Ptr::new(MSG), HWND::null(), 0, 0, 1));
            let m: [u32; 4] = ctx.memory.read(MSG);
            assert_eq!(m, [hwnd, WM_NULL, 100, 0]);

            // BSF_SENDNOTIFYMESSAGE to this thread's window: called before it returns.
            let r = recips(ctx);
            let deny = BROADCAST_QUERY_DENY;
            let flags = BSF_SENDNOTIFYMESSAGE;
            assert_eq!(
                BroadcastSystemMessageW(ctx, flags, r, WM_NULL, 100, deny),
                1
            );
            assert_eq!(calls.borrow().as_slice(), &[[hwnd, WM_NULL, 100, deny]]);
            calls.borrow_mut().clear();

            // BSF_QUERY: a window answering BROADCAST_QUERY_DENY fails the broadcast.
            let r = recips(ctx);
            assert_eq!(
                BroadcastSystemMessageExA(ctx, BSF_QUERY, r, WM_NULL, 0, 7, 0),
                1
            );
            let r = recips(ctx);
            assert_eq!(
                BroadcastSystemMessageExW(ctx, BSF_QUERY, r, WM_NULL, 0, deny, 0),
                0
            );
            assert_eq!(calls.borrow().len(), 2);
            calls.borrow_mut().clear();

            // BSF_IGNORECURRENTTASK: this process's windows aren't told. A NULL recipients is
            // BSM_ALLCOMPONENTS (every desktop's windows: this one's here).
            let flags = BSF_SENDNOTIFYMESSAGE | BSF_IGNORECURRENTTASK;
            assert_eq!(BroadcastSystemMessageA(ctx, flags, 0, WM_NULL, 0, 0), 1);
            assert!(calls.borrow().is_empty());
            assert_eq!(
                BroadcastSystemMessageA(ctx, BSF_SENDNOTIFYMESSAGE, 0, WM_NULL, 0, 0),
                1
            );
            assert_eq!(calls.borrow().len(), 1);
        },
    );
}
