//! Regression tests for C13: builtin Static/Button control dispatch follows the
//! class's window procedure (STATIC_PROC / BUTTON_PROC), not the window's class name:
//! - superclassing "BUTTON"/"STATIC" under a new class name preserves builtin behaviour;
//! - registering a user class named "Button"/"Static" whose wndproc calls DefWindowProc
//!   is NOT hijacked by the builtin control procs.
//! Wine: dlls/user32/winproc.c, dlls/user32/tests/msg.c subclass_button,
//! dlls/user32/tests/win.c test_RealChildWindowFromPoint.

use std::cell::Cell;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;

const BS_AUTOCHECKBOX: u32 = 0x3;
const BM_GETCHECK: u32 = 0x00f0;
const BM_SETCHECK: u32 = 0x00f1;
const BM_CLICK: u32 = 0x00f5;
const BST_CHECKED: u32 = 0x0001;
const WM_GETDLGCODE: u32 = 0x0087;
const DLGC_STATIC: u32 = 0x0100;
const DLGC_BUTTON: u32 = 0x2000;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn write_cstr(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

fn create_win(
    ctx: &mut runtime::Context,
    class: &[u8],
    style: u32,
    parent: HWND,
    hinst: u32,
) -> HWND {
    let cls = 0x1_0000;
    let ttl = 0x1_0100;
    write_cstr(ctx, cls, class);
    write_cstr(ctx, ttl, b"t");
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(cls),
        Ptr::new(ttl),
        style,
        0,
        0,
        CW::from_abi(80),
        CW::from_abi(24),
        parent,
        0,
        hinst,
        Ptr::new(0),
    )
}

#[test]
fn superclassed_button_and_static_keep_builtin_behavior() {
    in_own_process(
        concat!(
            module_path!(),
            "::superclassed_button_and_static_keep_builtin_behavior"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let hinst = 0x40_0000;

            let parent = create_win(ctx, b"Static", WS_POPUP | WS_VISIBLE, HWND::null(), hinst);
            assert!(!parent.is_null());

            // 1. Pure superclass of BUTTON under "MyButton" (keeping lpfnWndProc as-is).
            let btn_name = 0x1_0200;
            let my_btn_name = 0x1_0220;
            let wcx = 0x1_0300;
            write_cstr(ctx, btn_name, b"BUTTON");
            write_cstr(ctx, my_btn_name, b"MyButton");
            ctx.memory.write::<u32>(wcx, 48);
            assert_ne!(GetClassInfoExA(ctx, 0, btn_name, wcx), 0);
            let orig_btn_proc = ctx.memory.read::<u32>(wcx + 8);
            ctx.memory.write::<u32>(wcx + 20, hinst);
            ctx.memory.write::<u32>(wcx + 40, my_btn_name);
            assert_ne!(RegisterClassExA(ctx, wcx), 0);

            let my_btn = create_win(
                ctx,
                b"MyButton",
                WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX,
                parent,
                hinst,
            );
            assert!(!my_btn.is_null());
            assert_eq!(SendMessageA(ctx, my_btn, WM_GETDLGCODE, 0, 0), DLGC_BUTTON);
            SendMessageA(ctx, my_btn, BM_SETCHECK, BST_CHECKED, 0);
            assert_eq!(SendMessageA(ctx, my_btn, BM_GETCHECK, 0, 0), BST_CHECKED);
            SendMessageA(ctx, my_btn, BM_CLICK, 0, 0);
            assert_eq!(SendMessageA(ctx, my_btn, BM_GETCHECK, 0, 0), 0);

            // 2. Superclass of BUTTON with wrapper wndproc forwarding via CallWindowProcA.
            thread_local! {
                static ORIG_PROC: Cell<u32> = const { Cell::new(0) };
                static SEEN_HOOK: Cell<u32> = const { Cell::new(0) };
            }
            ORIG_PROC.with(|p| p.set(orig_btn_proc));
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, args| {
                    SEEN_HOOK.with(|s| s.set(s.get() + 1));
                    let orig = ORIG_PROC.with(Cell::get);
                    ctx.cpu.regs.eax = CallWindowProcA(
                        ctx,
                        orig,
                        HWND::from_raw(args[0]),
                        args[1],
                        args[2],
                        args[3],
                    );
                }));
            });
            let wrap_name = 0x1_0240;
            write_cstr(ctx, wrap_name, b"MyWrappedButton");
            ctx.memory.write::<u32>(wcx + 8, CALLBACK_4);
            ctx.memory.write::<u32>(wcx + 40, wrap_name);
            assert_ne!(RegisterClassExA(ctx, wcx), 0);

            let wrapped = create_win(
                ctx,
                b"MyWrappedButton",
                WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX,
                parent,
                hinst,
            );
            assert!(!wrapped.is_null());
            SendMessageA(ctx, wrapped, BM_SETCHECK, BST_CHECKED, 0);
            assert_eq!(SendMessageA(ctx, wrapped, BM_GETCHECK, 0, 0), BST_CHECKED);
            assert!(SEEN_HOOK.with(Cell::get) > 0);

            // 3. Superclass of STATIC under "MyStatic".
            let st_name = 0x1_0260;
            let my_st_name = 0x1_0280;
            write_cstr(ctx, st_name, b"STATIC");
            write_cstr(ctx, my_st_name, b"MyStatic");
            ctx.memory.write::<u32>(wcx, 48);
            assert_ne!(GetClassInfoExA(ctx, 0, st_name, wcx), 0);
            ctx.memory.write::<u32>(wcx + 20, hinst);
            ctx.memory.write::<u32>(wcx + 40, my_st_name);
            assert_ne!(RegisterClassExA(ctx, wcx), 0);

            let my_st = create_win(ctx, b"MyStatic", WS_CHILD | WS_VISIBLE, parent, hinst);
            assert!(!my_st.is_null());
            assert_eq!(SendMessageA(ctx, my_st, WM_GETDLGCODE, 0, 0), DLGC_STATIC);

            DestroyWindow(ctx, parent);
        },
    );
}

#[test]
fn user_class_named_button_or_static_is_not_hijacked_by_defwindowproc() {
    in_own_process(
        concat!(
            module_path!(),
            "::user_class_named_button_or_static_is_not_hijacked_by_defwindowproc"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let hinst = 0x40_0000;

            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, args| {
                    ctx.cpu.regs.eax = DefWindowProcA(
                        ctx,
                        HWND::from_raw(args[0]),
                        args[1].try_into(),
                        args[2],
                        args[3],
                    );
                }));
            });

            // Register local user classes literally named "Button" and "Static" that forward
            // to DefWindowProcA — they must NOT get builtin Button/Static behavior.
            let wcx = 0x1_0300;
            let btn_name = 0x1_0200;
            write_cstr(ctx, btn_name, b"Button");
            ctx.memory.write::<[u32; 12]>(
                wcx,
                [48, 0, CALLBACK_4, 0, 0, hinst, 0, 0, 0, 0, btn_name, 0],
            );
            assert_ne!(RegisterClassExA(ctx, wcx), 0);

            let st_name = 0x1_0220;
            write_cstr(ctx, st_name, b"Static");
            ctx.memory.write::<[u32; 12]>(
                wcx,
                [48, 0, CALLBACK_4, 0, 0, hinst, 0, 0, 0, 0, st_name, 0],
            );
            assert_ne!(RegisterClassExA(ctx, wcx), 0);

            let user_btn = create_win(
                ctx,
                b"Button",
                WS_POPUP | WS_VISIBLE | BS_AUTOCHECKBOX,
                HWND::null(),
                hinst,
            );
            assert!(!user_btn.is_null());
            assert_eq!(SendMessageA(ctx, user_btn, WM_GETDLGCODE, 0, 0), 0);
            SendMessageA(ctx, user_btn, BM_SETCHECK, BST_CHECKED, 0);
            assert_eq!(SendMessageA(ctx, user_btn, BM_GETCHECK, 0, 0), 0);
            // Also verify DefWindowProcW directly does not hijack it.
            assert_eq!(
                DefWindowProcW(ctx, user_btn, BM_SETCHECK.try_into(), BST_CHECKED, 0),
                0
            );
            assert_eq!(
                DefWindowProcW(ctx, user_btn, BM_GETCHECK.try_into(), 0, 0),
                0
            );

            let user_st = create_win(ctx, b"Static", WS_POPUP | WS_VISIBLE, HWND::null(), hinst);
            assert!(!user_st.is_null());
            assert_eq!(SendMessageA(ctx, user_st, WM_GETDLGCODE, 0, 0), 0);

            DestroyWindow(ctx, user_btn);
            DestroyWindow(ctx, user_st);

            // Both builtin procs must also be registered in reserved.rs so guest code
            // calling the lpfnWndProc from GetClassInfo/GetWindowLong directly works.
            assert!(crate::reserved::is_reserved(STATIC_PROC));
            assert!(crate::reserved::is_reserved(BUTTON_PROC));
        },
    );
}
