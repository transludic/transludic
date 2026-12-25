//! DefWindowProcW WM_CTLCOLOR* handling, cross-thread COMBOS/LISTBOXES/EDITS state,
//! and ComboLBox initial WS_EX_TOPMOST (A2-10).

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WM_CTLCOLOR: u32 = 0x0019;
const WM_CTLCOLOREDIT: u32 = 0x0133;
const WM_CTLCOLORLISTBOX: u32 = 0x0134;
const WM_CTLCOLORBTN: u32 = 0x0135;
const WM_CTLCOLORSCROLLBAR: u32 = 0x0137;
const WM_CTLCOLORSTATIC: u32 = 0x0138;
const GWL_EXSTYLE: i32 = -20;
const WS_EX_TOPMOST: u32 = 0x8;
const WS_EX_TOOLWINDOW: u32 = 0x80;
const CBS_DROPDOWN: u32 = 0x2;
const CB_SHOWDROPDOWN: u32 = 0x014f;
const COLOR_SCROLLBAR: i32 = 0;
const COLOR_WINDOW: i32 = 5;
const COLOR_3DFACE: i32 = 15;

#[test]
fn def_window_proc_handles_wm_ctlcolor() {
    in_own_process(
        concat!(module_path!(), "::def_window_proc_handles_wm_ctlcolor"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            let ctx = &mut ctx;
            let hdc = crate::gdi32::CreateCompatibleDC(ctx, crate::gdi32::HDC::null()).to_raw();
            assert_ne!(hdc, 0);

            let win_brush = GetSysColorBrush(ctx, COLOR_WINDOW);
            let face_brush = GetSysColorBrush(ctx, COLOR_3DFACE);
            let sb_brush = GetSysColorBrush(ctx, COLOR_SCROLLBAR);

            assert_eq!(
                DefWindowProcW(ctx, HWND::null(), Err(WM_CTLCOLOREDIT), hdc, 0),
                win_brush
            );
            assert_eq!(
                DefWindowProcW(ctx, HWND::null(), Err(WM_CTLCOLORLISTBOX), hdc, 0),
                win_brush
            );
            assert_eq!(
                DefWindowProcW(ctx, HWND::null(), Err(WM_CTLCOLORBTN), hdc, 0),
                face_brush
            );
            assert_eq!(
                DefWindowProcW(ctx, HWND::null(), Err(WM_CTLCOLORSTATIC), hdc, 0),
                face_brush
            );
            assert_eq!(
                DefWindowProcW(ctx, HWND::null(), Err(WM_CTLCOLORSCROLLBAR), hdc, 0),
                sb_brush
            );
            // WM_CTLCOLOR (0x19) uses HIWORD(lParam) as CTLCOLOR_* type.
            assert_eq!(
                DefWindowProcW(ctx, HWND::null(), Err(WM_CTLCOLOR), hdc, 1 << 16),
                win_brush
            );
            assert_eq!(
                DefWindowProcW(ctx, HWND::null(), Err(WM_CTLCOLOR), hdc, 6 << 16),
                face_brush
            );
        },
    );
}

#[test]
fn combolbox_initial_exstyle_omits_topmost_until_dropdown() {
    in_own_process(
        concat!(
            module_path!(),
            "::combolbox_initial_exstyle_omits_topmost_until_dropdown"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;
            let pcls = 0x1_0300;
            crate::guest::write_bytes(&mut ctx.memory, pcls, b"Static\0");
            let parent = CreateWindowExA(
                ctx,
                0,
                Ptr::new(pcls),
                Ptr::new(0),
                0x8000_0000,
                0,
                0,
                CW::from_abi(200),
                CW::from_abi(200),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            assert!(!parent.is_null());
            let cls = 0x1_0400;
            crate::guest::write_bytes(&mut ctx.memory, cls, b"ComboBox\0");
            let combo = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(0),
                0x4000_0000 | CBS_DROPDOWN,
                0,
                0,
                CW::from_abi(100),
                CW::from_abi(100),
                parent,
                0,
                0,
                Ptr::new(0),
            );
            assert!(!combo.is_null());

            let info = 0x1_0800;
            ctx.memory.write::<[u32; 13]>(info, [0; 13]);
            ctx.memory.write::<u32>(info, 52);
            assert!(GetComboBoxInfo(ctx, combo, info));
            let list = HWND::from_raw(ctx.memory.read::<u32>(info + 48));
            assert!(!list.is_null());

            let ex_before = GetWindowLongW(ctx, list, GWL_EXSTYLE);
            assert_eq!(ex_before, WS_EX_TOOLWINDOW);

            SendMessageW(ctx, combo, CB_SHOWDROPDOWN, 1, 0);
            let ex_after = GetWindowLongW(ctx, list, GWL_EXSTYLE);
            assert_eq!(ex_after, WS_EX_TOOLWINDOW | WS_EX_TOPMOST);
        },
    );
}
