//! A character message reaches a window procedure in the procedure's own kind (issue 1634):
//! a W message (SendMessageW, DispatchMessageW) to an ANSI procedure arrives in the ANSI code
//! page, an A message (SendMessageA) to a Unicode procedure in Unicode, and
//! BroadcastSystemMessageA's sends map the same way. Wine: dlls/user32/winproc.c
//! WINPROC_CallProcWtoA / WINPROC_CallProcAtoW (map_wparam_WtoA / map_wparam_AtoW),
//! dlls/user32/message.c BroadcastSystemMessageExA (map_wparam_AtoW, then the W broadcast).
//! Windows-1252: 0x80 is U+20AC.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const RECIPS: u32 = 0x1_0a00;
const MSGP: u32 = 0x1_0b00;
const WM_NCCREATE: u32 = 0x81;
const WM_CHAR: u32 = 0x102;
const WS_POPUP: u32 = 0x8000_0000;
const PM_REMOVE: u32 = 1;

/// The [wParam] of each WM_CHAR the procedure got.
type Chars = std::rc::Rc<std::cell::RefCell<Vec<u32>>>;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn record(chars: &Chars) {
    let chars = chars.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            if a[1] == WM_CHAR {
                chars.borrow_mut().push(a[2]);
            }
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
}

/// A WS_POPUP window of a class registered A (`wide` false) or W, procedure CALLBACK_4.
fn window(ctx: &mut Context, wide: bool) -> HWND {
    let name = STR + 0x400;
    if wide {
        let w: Vec<u8> = "CharMapW\0"
            .encode_utf16()
            .flat_map(|c| c.to_le_bytes())
            .collect();
        crate::guest::write_bytes(&mut ctx.memory, name, &w);
    } else {
        crate::guest::write_bytes(&mut ctx.memory, name, b"CharMapA\0");
    }
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    let cw = |v: u32| CW::from_abi(v);
    if wide {
        RegisterClassExW(ctx, WCX);
        CreateWindowExW(
            ctx,
            0,
            Ptr::new(name),
            Ptr::new(0),
            WS_POPUP,
            0,
            0,
            cw(10),
            cw(10),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        )
    } else {
        RegisterClassExA(ctx, WCX);
        CreateWindowExA(
            ctx,
            0,
            Ptr::new(name),
            Ptr::new(0),
            WS_POPUP,
            0,
            0,
            cw(10),
            cw(10),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        )
    }
}

#[test]
fn w_messages_reach_an_ansi_procedure_in_ansi() {
    in_own_process(
        concat!(
            module_path!(),
            "::w_messages_reach_an_ansi_procedure_in_ansi"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let chars = Chars::default();
            record(&chars);
            let hwnd = window(ctx, false);
            assert!(!hwnd.is_null());
            while PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE) {}

            SendMessageW(ctx, hwnd, WM_CHAR, 0x20ac, 0);
            SendMessageW(ctx, hwnd, WM_CHAR, u32::from(b'a'), 0);
            SendMessageA(ctx, hwnd, WM_CHAR, 0x80, 0);
            // PostMessageA queues U+20AC; GetMessageW hands it out so; DispatchMessageW to
            // the ANSI procedure: 0x80.
            assert!(PostMessageA(ctx, hwnd, WM_CHAR, 0x80, 0));
            assert!(GetMessageW(ctx, Ptr::new(MSGP), hwnd, 0, 0) > 0);
            assert_eq!(ctx.memory.read::<[u32; 4]>(MSGP)[2], 0x20ac);
            DispatchMessageW(ctx, Ptr::new(MSGP));
            assert_eq!(*chars.borrow(), [0x80, u32::from(b'a'), 0x80, 0x80]);
        },
    );
}

#[test]
fn a_messages_reach_a_unicode_procedure_in_unicode() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_messages_reach_a_unicode_procedure_in_unicode"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let chars = Chars::default();
            record(&chars);
            let hwnd = window(ctx, true);
            assert!(!hwnd.is_null());
            assert!(IsWindowUnicode(ctx, hwnd));
            SendMessageA(ctx, hwnd, WM_CHAR, 0x80, 0);
            SendMessageW(ctx, hwnd, WM_CHAR, 0x20ac, 0);
            // BroadcastSystemMessageA (a send, no BSF_POSTMESSAGE): mapped to Unicode.
            ctx.memory.write::<u32>(RECIPS, 0x8); // BSM_APPLICATIONS
            assert_eq!(BroadcastSystemMessageA(ctx, 0, RECIPS, WM_CHAR, 0x80, 0), 1);
            // BSF_QUERY (1) likewise.
            BroadcastSystemMessageA(ctx, 1, RECIPS, WM_CHAR, 0x80, 0);
            assert_eq!(*chars.borrow(), [0x20ac, 0x20ac, 0x20ac, 0x20ac]);
        },
    );
}

/// BroadcastSystemMessageA to an ANSI procedure: mapped to Unicode and back, so 0x80 still.
#[test]
fn ansi_broadcast_to_an_ansi_procedure_round_trips() {
    in_own_process(
        concat!(
            module_path!(),
            "::ansi_broadcast_to_an_ansi_procedure_round_trips"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let chars = Chars::default();
            record(&chars);
            let hwnd = window(ctx, false);
            assert!(!hwnd.is_null());
            ctx.memory.write::<u32>(RECIPS, 0x8);
            BroadcastSystemMessageA(ctx, 0, RECIPS, WM_CHAR, 0x80, 0);
            BroadcastSystemMessageW(ctx, 0, RECIPS, WM_CHAR, 0x20ac, 0);
            assert_eq!(*chars.borrow(), [0x80, 0x80]);
        },
    );
}
