//! TranslateAcceleratorA. The expected values come from Wine's dlls/win32u/menu.c
//! translate_accelerator / NtUserTranslateAccelerator (a virtual-key entry matches WM_KEYDOWN with
//! exactly its Shift/Ctrl/Alt, a character entry matches WM_CHAR, a match sends WM_COMMAND with
//! wParam 0x10000 | id and returns 1, other messages and a NULL window return 0) and
//! dlls/user32/menu.c TranslateAcceleratorA. None come from this implementation's own output.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const MSGP: u32 = 0x1_0800;
const WCX: u32 = 0x1_0900;
const TABLE: u32 = 0x1_0a00;
const WM_NCCREATE: u32 = 0x81;
const WM_COMMAND: u32 = 0x111;
const WM_KEYDOWN: u32 = 0x100;
const WM_KEYUP: u32 = 0x101;
const WM_CHAR: u32 = 0x102;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 4]>>>;

fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            calls.borrow_mut().push([a[0], a[1], a[2], a[3]]);
            ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
        }))
    });
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

fn translate(ctx: &mut Context, hwnd: u32, msg: u32, w: u32, l: u32) -> i32 {
    ctx.memory
        .write::<[u32; 7]>(MSGP, [hwnd, msg, w, l, 0, 0, 0]);
    TranslateAcceleratorA(ctx, HWND::from_raw(hwnd), TABLE, Ptr::new(MSGP))
}

#[test]
fn translate_accelerator() {
    in_own_process(concat!(module_path!(), "::translate_accelerator"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        let name = cstr(ctx, STR + 0x400, "AccelTest");
        ctx.memory.write::<[u32; 12]>(
            WCX,
            [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0],
        );
        assert_ne!(RegisterClassExA(ctx, WCX), 0);
        let class = cstr(ctx, STR + 0x500, "AccelTest");
        let hwnd = CreateWindowExA(
            ctx,
            0,
            Ptr::new(class),
            Ptr::new(0),
            0x8000_0000, // WS_POPUP
            0,
            0,
            CW::from_abi(10),
            CW::from_abi(10),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        )
        .to_raw();
        assert_ne!(hwnd, 0);
        // FVIRTKEY|FCONTROL 'S' -> 100; the character 'x' -> 101; FVIRTKEY VK_F1 -> 102 (last).
        let table: [u16; 12] = [
            0x09,
            b'S' as u16,
            100,
            0,
            0x00,
            b'x' as u16,
            101,
            0,
            0x81,
            0x70,
            102,
            0,
        ];
        ctx.memory.write::<[u16; 12]>(TABLE, table);

        let commands = |calls: &Calls| -> Vec<u32> {
            calls
                .borrow()
                .iter()
                .filter(|c| c[1] == WM_COMMAND)
                .map(|c| c[2])
                .collect()
        };
        calls.borrow_mut().clear();
        assert_eq!(translate(ctx, hwnd, WM_KEYDOWN, 0x70, 0), 1);
        assert_eq!(commands(&calls), [0x10000 | 102]);
        calls.borrow_mut().clear();
        assert_eq!(
            translate(ctx, hwnd, WM_KEYDOWN, b'S' as u32, 0),
            0,
            "Ctrl isn't down"
        );
        assert_eq!(translate(ctx, hwnd, WM_CHAR, b'x' as u32, 0), 1);
        assert_eq!(commands(&calls), [0x10000 | 101]);
        calls.borrow_mut().clear();
        assert_eq!(translate(ctx, hwnd, WM_KEYUP, 0x70, 0), 0);
        assert_eq!(translate(ctx, 0, WM_KEYDOWN, 0x70, 0), 0);
        assert_eq!(translate(ctx, hwnd, WM_KEYDOWN, 0x71, 0), 0);
        assert!(commands(&calls).is_empty());

        // Review fix: a captured mouse or a disabled window doesn't hold the command back (Wine's
        // translate_accelerator checks those only for a command found in a menu; no menu here).
        SetCapture(ctx, HWND::from_raw(hwnd));
        calls.borrow_mut().clear();
        assert_eq!(translate(ctx, hwnd, WM_KEYDOWN, 0x70, 0), 1);
        assert_eq!(commands(&calls), [0x10000 | 102]);
        ReleaseCapture(ctx);
        EnableWindow(ctx, HWND::from_raw(hwnd), false);
        calls.borrow_mut().clear();
        assert_eq!(translate(ctx, hwnd, WM_KEYDOWN, 0x70, 0), 1);
        assert_eq!(commands(&calls), [0x10000 | 102]);
    });
}
