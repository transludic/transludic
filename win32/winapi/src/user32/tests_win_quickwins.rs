//! A2-13 quick wins: GetClientRect invalid-handle check, CreateWindowEx zero rect during
//! WM_GETMINMAXINFO and CW_USEDEFAULT for WS_CHILD/WS_POPUP, EnumThreadWindows, HWND_MESSAGE
//! dedicated hidden "Message" parent window, and destroying flag during WM_NCDESTROY.

use crate::{
    FromABIParam, Ptr, RECT,
    test_util::{CALLBACK_2, CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_THICKFRAME: u32 = 0x0004_0000;
const CW_USEDEFAULT: u32 = 0x8000_0000;
const HWND_MESSAGE: u32 = 0xffff_fffd;
const GA_PARENT: u32 = 1;
const GA_ROOT: u32 = 2;
const WM_GETMINMAXINFO: u32 = 0x0024;
const WM_NCCREATE: u32 = 0x0081;
const WM_NCDESTROY: u32 = 0x0082;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

fn setup() -> runtime::Context {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
    ctx
}

#[test]
fn get_client_rect_rejects_invalid_hwnd() {
    in_own_process(
        concat!(module_path!(), "::get_client_rect_rejects_invalid_hwnd"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            crate::kernel32::set_last_error(0);
            assert!(!GetClientRect(ctx, HWND::null(), Ptr::new(0x1_0400)));
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_WINDOW_HANDLE);

            crate::kernel32::set_last_error(0);
            assert!(!GetClientRect(
                ctx,
                HWND::from_raw(0xdeadbeef),
                Ptr::new(0x1_0400)
            ));
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_WINDOW_HANDLE);

            let desk = GetDesktopWindow(ctx);
            assert!(GetClientRect(ctx, desk, Ptr::new(0x1_0400)));
        },
    );
}

#[test]
fn cw_usedefault_zero_for_popup_and_child_and_zero_rect_in_minmax() {
    in_own_process(
        concat!(
            module_path!(),
            "::cw_usedefault_zero_for_popup_and_child_and_zero_rect_in_minmax"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let cls = 0x1_0000;
            crate::guest::write_bytes(&mut ctx.memory, cls, b"Static\0");

            // WS_POPUP with CW_USEDEFAULT gets 0x0 rect, not 640x480.
            let pop = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(0),
                WS_POPUP,
                CW_USEDEFAULT as i32,
                CW_USEDEFAULT as i32,
                CW::from_abi(CW_USEDEFAULT),
                CW::from_abi(CW_USEDEFAULT),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            assert!(!pop.is_null());
            assert!(GetWindowRect(ctx, pop, Ptr::new(0x1_0400)));
            assert_eq!(
                Ptr::<RECT>::new(0x1_0400).read(&ctx.memory).unwrap(),
                RECT::default()
            );

            // During WM_GETMINMAXINFO, GetWindowRect returns 0,0,0,0.
            let seen_rect = std::rc::Rc::new(std::cell::RefCell::new(None));
            let sr = seen_rect.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, _addr, a| {
                    if a[1] == WM_GETMINMAXINFO {
                        assert!(GetWindowRect(ctx, HWND::from_raw(a[0]), Ptr::new(0x1_0500)));
                        *sr.borrow_mut() = Ptr::<RECT>::new(0x1_0500).read(&ctx.memory);
                    }
                    ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                }))
            });
            let cname = 0x1_0100;
            crate::guest::write_bytes(&mut ctx.memory, cname, b"MmZeroClass\0");
            let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, cname, 0];
            ctx.memory.write(0x1_0200, wcx);
            assert_ne!(RegisterClassExA(ctx, 0x1_0200), 0);
            let w = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cname),
                Ptr::new(0),
                WS_POPUP | WS_THICKFRAME,
                10,
                20,
                CW::from_abi(200),
                CW::from_abi(150),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!w.is_null());
            assert_eq!(*seen_rect.borrow(), Some(RECT::default()));
        },
    );
}

#[test]
fn message_window_enum_thread_windows_and_ncdestroy_flag() {
    in_own_process(
        concat!(
            module_path!(),
            "::message_window_enum_thread_windows_and_ncdestroy_flag"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let cls = 0x1_0000;
            crate::guest::write_bytes(&mut ctx.memory, cls, b"Static\0");

            // Create a normal top-level window on thread 1 and a message-only window.
            let top = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(0),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                CW::from_abi(50),
                CW::from_abi(50),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            let msgw = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(0),
                WS_VISIBLE,
                10,
                20,
                CW::from_abi(30),
                CW::from_abi(40),
                HWND::from_raw(HWND_MESSAGE),
                0,
                0,
                Ptr::new(0),
            );
            assert!(!top.is_null() && !msgw.is_null());
            assert!(GetParent(ctx, msgw).is_null());
            let mp = GetAncestor(ctx, msgw, GA_PARENT);
            assert!(!mp.is_null());
            assert_ne!(mp, GetDesktopWindow(ctx));
            assert_eq!(GetAncestor(ctx, msgw, GA_ROOT), msgw);
            assert!(!IsWindowVisible(ctx, msgw));
            assert!(!IsWindowVisible(ctx, mp));
            let name_buf = 0x1_0600;
            let n = GetClassNameA(ctx, mp, name_buf, 32);
            assert_eq!(n, 7);
            assert_eq!(
                crate::guest::cstr(&ctx.memory, name_buf).unwrap(),
                b"Message"
            );
            assert_eq!(
                FindWindowExA(ctx, HWND::from_raw(HWND_MESSAGE), HWND::null(), cls, 0),
                msgw
            );

            // EnumThreadWindows enumerates `top`, not `msgw` or `MESSAGE_HWND`.
            let found = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let fc = found.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, _addr, a| {
                    fc.borrow_mut().push(a[0]);
                    ctx.cpu.regs.eax = 1;
                }))
            });
            assert!(EnumThreadWindows(ctx, ctx.thread_id, CALLBACK_2, 0.into()));
            assert_eq!(*found.borrow(), vec![top.to_raw()]);
            found.borrow_mut().clear();
            assert!(EnumThreadWindows(ctx, 999, CALLBACK_2, 0.into()));
            assert!(found.borrow().is_empty());

            // During WM_NCDESTROY, recursive DestroyWindow fails with ERROR_INVALID_WINDOW_HANDLE.
            let nested_destroy = std::rc::Rc::new(std::cell::Cell::new(true));
            let nd = nested_destroy.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, _addr, a| {
                    if a[1] == WM_NCDESTROY {
                        nd.set(DestroyWindow(ctx, HWND::from_raw(a[0])));
                    }
                    ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                }))
            });
            let dname = 0x1_0700;
            crate::guest::write_bytes(&mut ctx.memory, dname, b"DestroyingClass\0");
            let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, dname, 0];
            ctx.memory.write(0x1_0800, wcx);
            assert_ne!(RegisterClassExA(ctx, 0x1_0800), 0);
            let dw = CreateWindowExA(
                ctx,
                0,
                Ptr::new(dname),
                Ptr::new(0),
                WS_POPUP,
                0,
                0,
                CW::from_abi(10),
                CW::from_abi(10),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(DestroyWindow(ctx, dw));
            assert!(!nested_destroy.get());
        },
    );
}
