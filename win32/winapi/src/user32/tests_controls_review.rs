//! Review fixes of the builtin controls: the ComboBox's WM_DELETEITEM forwarding, the
//! ListBox's WM_GETDLGCODE, a multi-line Edit in a dialog, and long item texts. Expected
//! values from Windows' structures and Wine's dlls/user32 (listbox.c and edit.c's
//! WM_GETDLGCODE, EDIT_WM_Char's '\r').

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const STRS: u32 = 0x1_1000;
const BUF: u32 = 0x1_8000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn create(ctx: &mut runtime::Context, class: &[u8], style: u32, parent: u32, id: u32) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, NAME, class);
    ctx.memory.write::<u8>(NAME + class.len() as u32, 0);
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        style,
        5,
        5,
        CW::from_abi(200),
        CW::from_abi(100),
        HWND::from_raw(parent),
        id,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h.to_raw()
}

fn parent(ctx: &mut runtime::Context) -> u32 {
    create(ctx, b"static", WS_POPUP | WS_VISIBLE, 0, 0)
}

#[test]
fn combo_deleteitem_keeps_item_data() {
    in_own_process(
        concat!(module_path!(), "::combo_deleteitem_keeps_item_data"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let p = parent(ctx);
            let combo = create(ctx, b"ComboBox", WS_CHILD | WS_VISIBLE | 0x3, p, 7);
            // DELETEITEMSTRUCT: CtlType, CtlID, itemID, hwndItem (+12), itemData (+16).
            for (k, v) in [2u32, 1000, 4, 0x1111, 0xdead_beef].iter().enumerate() {
                ctx.memory.write::<u32>(BUF + 4 * k as u32, *v);
            }
            send_message(ctx, combo, 0x2d, 1000, BUF);
            assert_eq!(ctx.memory.read::<u32>(BUF), 3, "ODT_COMBOBOX");
            assert_eq!(ctx.memory.read::<u32>(BUF + 4), 7, "the combo's id");
            assert_eq!(ctx.memory.read::<u32>(BUF + 12), combo, "hwndItem");
            assert_eq!(
                ctx.memory.read::<u32>(BUF + 16),
                0xdead_beef,
                "itemData kept"
            );
        },
    );
}

#[test]
fn listbox_dlgcode_is_arrows_and_chars() {
    in_own_process(
        concat!(module_path!(), "::listbox_dlgcode_is_arrows_and_chars"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let p = parent(ctx);
            let lb = create(ctx, b"ListBox", WS_CHILD | WS_VISIBLE, p, 1);
            // Wine: LISTBOX_WindowProc WM_GETDLGCODE: DLGC_WANTARROWS | DLGC_WANTCHARS, no
            // DLGC_WANTALLKEYS (0x4) that would take Tab, Return and Escape from the dialog.
            assert_eq!(send_message(ctx, lb, 0x87, 0, 0), 0x81);
        },
    );
}

fn edit_text_len(ctx: &mut runtime::Context, h: u32) -> u32 {
    send_message(ctx, h, 0x0e, 0, 0)
}

#[test]
fn multiline_edit_return_in_dialog() {
    in_own_process(
        concat!(module_path!(), "::multiline_edit_return_in_dialog"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let p = parent(ctx);
            const ES_MULTILINE: u32 = 0x4;
            const ES_WANTRETURN: u32 = 0x1000;
            // Outside a dialog: Return makes a line break.
            let e = create(ctx, b"Edit", WS_CHILD | WS_VISIBLE | ES_MULTILINE, p, 1);
            send_message(ctx, e, 0x102, 13, 0);
            assert_eq!(edit_text_len(ctx, e), 2);
            // In a dialog (WM_GETDLGCODE asked with a MSG) without ES_WANTRETURN: the dialog's.
            let e = create(ctx, b"Edit", WS_CHILD | WS_VISIBLE | ES_MULTILINE, p, 2);
            ctx.memory.write::<u32>(BUF + 4, 0x100);
            ctx.memory.write::<u32>(BUF + 8, 13);
            assert_eq!(send_message(ctx, e, 0x87, 13, BUF) & 0x4, 0x4);
            send_message(ctx, e, 0x102, 13, 0);
            assert_eq!(edit_text_len(ctx, e), 0, "Return left to the dialog");
            // ES_WANTRETURN keeps it.
            let e = create(
                ctx,
                b"Edit",
                WS_CHILD | WS_VISIBLE | ES_MULTILINE | ES_WANTRETURN,
                p,
                3,
            );
            send_message(ctx, e, 0x87, 13, BUF);
            send_message(ctx, e, 0x102, 13, 0);
            assert_eq!(edit_text_len(ctx, e), 2);
        },
    );
}

#[test]
fn combo_long_item_stays_off_the_stack() {
    in_own_process(
        concat!(module_path!(), "::combo_long_item_stays_off_the_stack"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let p = parent(ctx);
            for style in [0x2u32, 0x3] {
                let combo = create(ctx, b"ComboBox", WS_CHILD | WS_VISIBLE | style, p, 7);
                // An item longer than any stack scratch buffer.
                let long = vec![b'x'; 6000];
                crate::guest::write_bytes(&mut ctx.memory, STRS, &long);
                ctx.memory.write::<u8>(STRS + 6000, 0);
                assert_eq!(send_message(ctx, combo, 0x143, 0, STRS), 0);
                // The caller's frame above the stack pointer must survive.
                let esp = ctx.cpu.regs.esp;
                for k in 0..64u32 {
                    ctx.memory.write::<u32>(esp + 4 * k, 0x5a5a_0000 | k);
                }
                assert_eq!(send_message(ctx, combo, 0x14e, 0, 0), 0); // CB_SETCURSEL
                for k in 0..64u32 {
                    assert_eq!(
                        ctx.memory.read::<u32>(esp + 4 * k),
                        0x5a5a_0000 | k,
                        "style {style:#x}"
                    );
                }
                if style == 0x2 {
                    assert_eq!(
                        send_message(ctx, combo, 0x0e, 0, 0),
                        6000,
                        "the edit has it all"
                    );
                }
            }
        },
    );
}

fn listbox_with(ctx: &mut runtime::Context, p: u32, style: u32, items: &[&[u8]]) -> u32 {
    let lb = create(ctx, b"ListBox", WS_CHILD | WS_VISIBLE | style, p, 1);
    for it in items {
        crate::guest::write_bytes(&mut ctx.memory, STRS, it);
        ctx.memory.write::<u8>(STRS + it.len() as u32, 0);
        send_message(ctx, lb, 0x180, 0, STRS);
    }
    lb
}

#[test]
fn listbox_review_messages() {
    in_own_process(concat!(module_path!(), "::listbox_review_messages"), || {
        let mut ctx = context_of(0x20_0000);
        let ctx = &mut ctx;
        setup(ctx);
        let p = parent(ctx);
        const LB_GETCURSEL: u32 = 0x188;
        // Wine: LISTBOX_HandleKeyDown's bForceSelection: nothing selected, the focus item (0)
        // is selected by Down, then Down moves on; Up at the top stays.
        let lb = listbox_with(ctx, p, 0, &[b"a", b"b", b"c"]);
        assert_eq!(send_message(ctx, lb, LB_GETCURSEL, 0, 0), u32::MAX);
        send_message(ctx, lb, 0x100, 0x28, 0);
        assert_eq!(send_message(ctx, lb, LB_GETCURSEL, 0, 0), 0);
        send_message(ctx, lb, 0x100, 0x28, 0);
        assert_eq!(send_message(ctx, lb, LB_GETCURSEL, 0, 0), 1);
        send_message(ctx, lb, 0x100, 0x26, 0);
        send_message(ctx, lb, 0x100, 0x26, 0);
        assert_eq!(send_message(ctx, lb, LB_GETCURSEL, 0, 0), 0);
        // LB_SETITEMHEIGHT(0) is 1 (Wine: LISTBOX_SetItemHeight).
        assert_eq!(send_message(ctx, lb, 0x1a0, 0, 0), 0);
        assert_eq!(send_message(ctx, lb, 0x1a1, 0, 0), 1);
        // DefWindowProc's WM_VKEYTOITEM/WM_CHARTOITEM: -1 (Wine: default_window_proc).
        assert_eq!(send_message(ctx, p, 0x2e, 0, 0), u32::MAX);
        assert_eq!(send_message(ctx, p, 0x2f, 0, 0), u32::MAX);
        // No WM_CHARTOITEM without LBS_WANTKEYBOARDINPUT: an owner-draw list without strings
        // ignores the character (it used to jump to item 0).
        const LBS_OWNERDRAWFIXED: u32 = 0x10;
        let od = create(
            ctx,
            b"ListBox",
            WS_CHILD | WS_VISIBLE | LBS_OWNERDRAWFIXED,
            p,
            2,
        );
        for d in [10u32, 20, 30] {
            send_message(ctx, od, 0x180, 0, d);
        }
        send_message(ctx, od, 0x102, b'x' as u32, 0);
        assert_eq!(send_message(ctx, od, LB_GETCURSEL, 0, 0), u32::MAX);
        // LB_SETCOUNT: a guest-sized count past what a list holds is LB_ERRSPACE.
        const LBS_NODATA: u32 = 0x2000;
        let nd = create(
            ctx,
            b"ListBox",
            WS_CHILD | WS_VISIBLE | LBS_OWNERDRAWFIXED | LBS_NODATA,
            p,
            3,
        );
        assert_eq!(send_message(ctx, nd, 0x1a7, 0x7fff_ffff, 0), 0xffff_fffe);
        assert_eq!(send_message(ctx, nd, 0x1a7, 5, 0), 0);
        assert_eq!(send_message(ctx, nd, 0x18b, 0, 0), 5);
    });
}

#[test]
fn control_kind_follows_create_call() {
    in_own_process(
        concat!(module_path!(), "::control_kind_follows_create_call"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let p = parent(ctx);
            // A control made by CreateWindowExA is an A window, by CreateWindowExW a W one
            // (Wine's builtin classes have both procedures).
            let a = create(ctx, b"Edit", WS_CHILD | WS_VISIBLE, p, 1);
            assert!(!IsWindowUnicode(ctx, HWND::from_raw(a)));
            let name: Vec<u8> = "Edit\0"
                .encode_utf16()
                .flat_map(|c| c.to_le_bytes())
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, NAME, &name);
            let w = CreateWindowExW(
                ctx,
                0,
                Ptr::new(NAME),
                Ptr::new(0),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                CW::from_abi(50),
                CW::from_abi(20),
                HWND::from_raw(p),
                2,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!w.is_null());
            assert!(IsWindowUnicode(ctx, w));
        },
    );
}
