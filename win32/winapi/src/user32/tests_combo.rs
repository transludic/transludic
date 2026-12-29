//! The ComboBox control's messages. Expected values are Wine's own checks, ported from
//! dlls/user32/tests/combo.c (test_setitemheight, test_listbox_styles, test_editselection,
//! test_combo_info) plus CB_* results Windows documents (CB_ERR, the index added).

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const STRS: u32 = 0x1_1000;
const BUF: u32 = 0x1_2000;
const CB_ERR: u32 = u32::MAX;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const CBS_SIMPLE: u32 = 0x1;
const CBS_DROPDOWN: u32 = 0x2;
const CBS_DROPDOWNLIST: u32 = 0x3;
const CBS_SORT: u32 = 0x100;

const CB_GETEDITSEL: u32 = 0x140;
const CB_ADDSTRING: u32 = 0x143;
const CB_DELETESTRING: u32 = 0x144;
const CB_GETCOUNT: u32 = 0x146;
const CB_GETCURSEL: u32 = 0x147;
const CB_GETLBTEXT: u32 = 0x148;
const CB_GETLBTEXTLEN: u32 = 0x149;
const CB_SETEDITSEL: u32 = 0x142;
const CB_RESETCONTENT: u32 = 0x14b;
const CB_FINDSTRINGEXACT: u32 = 0x158;
const CB_SELECTSTRING: u32 = 0x14d;
const CB_SETCURSEL: u32 = 0x14e;
const CB_SHOWDROPDOWN: u32 = 0x14f;
const CB_GETITEMDATA: u32 = 0x150;
const CB_SETITEMDATA: u32 = 0x151;
const CB_SETITEMHEIGHT: u32 = 0x153;
const CB_GETDROPPEDSTATE: u32 = 0x157;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn put(ctx: &mut runtime::Context, at: u32, s: &[u8]) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

fn create(ctx: &mut runtime::Context, class: &[u8], style: u32, parent: u32, id: u32) -> u32 {
    put(ctx, NAME, class);
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        style,
        5,
        5,
        CW::from_abi(100),
        CW::from_abi(100),
        HWND::from_raw(parent),
        id,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h.to_raw()
}

fn combo(ctx: &mut runtime::Context, style: u32) -> u32 {
    let parent = create(ctx, b"static", WS_POPUP | WS_VISIBLE, 0, 0);
    create(
        ctx,
        b"ComboBox",
        WS_VISIBLE | WS_CHILD | style,
        parent,
        1995,
    )
}

fn client_height(ctx: &mut runtime::Context, h: u32) -> i32 {
    assert!(GetClientRect(ctx, HWND::from_raw(h), Ptr::new(BUF)));
    ctx.memory.read::<i32>(BUF + 12) - ctx.memory.read::<i32>(BUF + 4)
}

fn add(ctx: &mut runtime::Context, h: u32, s: &[u8]) -> u32 {
    let at = put(ctx, STRS, s);
    send_message(ctx, h, CB_ADDSTRING, 0, at)
}

fn info(ctx: &mut runtime::Context, h: u32) -> [u32; 13] {
    ctx.memory.write::<u32>(BUF, 52);
    assert!(GetComboBoxInfo(ctx, HWND::from_raw(h), BUF));
    std::array::from_fn(|i| ctx.memory.read::<u32>(BUF + 4 * i as u32))
}

fn font_height(ctx: &mut runtime::Context) -> i32 {
    // (The system font's tmHeight, as the test's get_font_height(SYSTEM_FONT).)
    let dc = GetDC(ctx, HWND::null());
    let h = crate::gdi32::dc_text_metrics(dc)
        .map(|tm| tm.height)
        .unwrap_or(0);
    ReleaseDC(ctx, HWND::null(), dc);
    h
}

#[test]
fn combo_item_height_layout() {
    in_own_process(
        concat!(module_path!(), "::combo_item_height_layout"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let fh = font_height(ctx);
            for style in [CBS_DROPDOWN, CBS_DROPDOWNLIST] {
                let h = combo(ctx, style);
                // Wine: test_setitemheight: the font's height + 8; CB_SETITEMHEIGHT(-1, i) makes it
                // i + 6.
                assert_eq!(client_height(ctx, h), fh + 8, "style {style:#x}");
                for i in [1, 5, 20, 29] {
                    assert_eq!(send_message(ctx, h, CB_SETITEMHEIGHT, u32::MAX, i), i);
                    assert_eq!(client_height(ctx, h), i as i32 + 6, "style {style:#x} {i}");
                }
            }
        },
    );
}

#[test]
fn combo_strings_and_selection() {
    in_own_process(
        concat!(module_path!(), "::combo_strings_and_selection"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            for style in [CBS_SIMPLE, CBS_DROPDOWN, CBS_DROPDOWNLIST] {
                let h = combo(ctx, style | CBS_SORT);
                assert_eq!(send_message(ctx, h, CB_GETCOUNT, 0, 0), 0);
                assert_eq!(send_message(ctx, h, CB_GETCURSEL, 0, 0), CB_ERR);
                assert_eq!(add(ctx, h, b"Pear"), 0);
                assert_eq!(add(ctx, h, b"Apple"), 0, "CBS_SORT puts it first");
                assert_eq!(add(ctx, h, b"Zucchini"), 2);
                assert_eq!(send_message(ctx, h, CB_GETCOUNT, 0, 0), 3);
                assert_eq!(send_message(ctx, h, CB_GETLBTEXTLEN, 1, 0), 4);
                assert_eq!(send_message(ctx, h, CB_GETLBTEXTLEN, 7, 0), CB_ERR);
                assert_eq!(send_message(ctx, h, CB_GETLBTEXT, 2, BUF), 8);
                assert_eq!(
                    &super::guestmem::str_a(&ctx.memory, BUF).unwrap(),
                    "Zucchini"
                );
                let at = put(ctx, STRS, b"pear");
                assert_eq!(send_message(ctx, h, CB_FINDSTRINGEXACT, u32::MAX, at), 1);
                assert_eq!(send_message(ctx, h, CB_SETITEMDATA, 1, 0x1234), 1);
                assert_eq!(send_message(ctx, h, CB_GETITEMDATA, 1, 0), 0x1234);
                // CB_SETCURSEL: the text field shows the item (WM_GETTEXT of the combo).
                assert_eq!(send_message(ctx, h, CB_SETCURSEL, 2, 0), 2);
                assert_eq!(send_message(ctx, h, CB_GETCURSEL, 0, 0), 2);
                assert_eq!(send_message(ctx, h, 0x0d, 64, BUF), 8, "style {style:#x}");
                assert_eq!(
                    &super::guestmem::str_a(&ctx.memory, BUF).unwrap(),
                    "Zucchini"
                );
                assert_eq!(send_message(ctx, h, CB_SETCURSEL, 9, 0), CB_ERR);
                let at = put(ctx, STRS, b"ap");
                assert_eq!(send_message(ctx, h, CB_SELECTSTRING, u32::MAX, at), 0);
                assert_eq!(send_message(ctx, h, CB_GETCURSEL, 0, 0), 0);
                assert_eq!(send_message(ctx, h, CB_DELETESTRING, 0, 0), 2);
                assert_eq!(send_message(ctx, h, CB_RESETCONTENT, 0, 0), 1);
                assert_eq!(send_message(ctx, h, CB_GETCOUNT, 0, 0), 0);
            }
        },
    );
}

#[test]
fn combo_parts_and_dropdown() {
    in_own_process(
        concat!(module_path!(), "::combo_parts_and_dropdown"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            const LBS_COMBOBOX: u32 = 0x8000;
            const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
            const WS_BORDER: u32 = 0x0080_0000;
            for style in [CBS_SIMPLE, CBS_DROPDOWN, CBS_DROPDOWNLIST] {
                let h = combo(ctx, style);
                let i = info(ctx, h);
                assert_eq!(i[10], h);
                let (edit, list) = (i[11], i[12]);
                assert_ne!(list, 0);
                assert_eq!(edit != 0, style != CBS_DROPDOWNLIST);
                // Wine: test_listbox_styles.
                let mut want = WS_CHILD | WS_CLIPSIBLINGS | LBS_COMBOBOX | 0x40 | 0x1;
                want |= if style == CBS_SIMPLE {
                    WS_VISIBLE
                } else {
                    WS_BORDER
                };
                let got = super::wnd::with_window(HWND::from_raw(list), |w| w.style).unwrap();
                assert_eq!(got, want, "style {style:#x}");
                // The button: invisible for CBS_SIMPLE (STATE_SYSTEM_INVISIBLE).
                assert_eq!(i[9] & 0x8000 != 0, style == CBS_SIMPLE);
                add(ctx, h, b"one");
                send_message(ctx, h, CB_SHOWDROPDOWN, 1, 0);
                let dropped = style != CBS_SIMPLE;
                assert_eq!(
                    send_message(ctx, h, CB_GETDROPPEDSTATE, 0, 0),
                    dropped as u32
                );
                let vis = IsWindowVisible(ctx, HWND::from_raw(list));
                assert!(vis, "style {style:#x}: shown");
                send_message(ctx, h, CB_SHOWDROPDOWN, 0, 0);
                assert_eq!(send_message(ctx, h, CB_GETDROPPEDSTATE, 0, 0), 0);
                let vis = IsWindowVisible(ctx, HWND::from_raw(list));
                assert_eq!(vis, style == CBS_SIMPLE);
                assert!(DestroyWindow(ctx, HWND::from_raw(h)));
                assert!(!super::wnd::is_window(list), "the list goes with the combo");
            }
        },
    );
}

#[test]
fn combo_edit_selection() {
    in_own_process(concat!(module_path!(), "::combo_edit_selection"), || {
        let mut ctx = context_of(0x20_0000);
        let ctx = &mut ctx;
        setup(ctx);
        // Wine: test_editselection: CB_SETEDITSEL/CB_GETEDITSEL on the edit part.
        let h = combo(ctx, CBS_DROPDOWN);
        let at = put(ctx, STRS, b"Jason");
        assert_eq!(send_message(ctx, h, 0x0c, 0, at), 1);
        send_message(ctx, h, CB_SETEDITSEL, 0, 0x0003_0001);
        assert_eq!(send_message(ctx, h, CB_GETEDITSEL, 0, 0), 0x0003_0001);
        let list = combo(ctx, CBS_DROPDOWNLIST);
        assert_eq!(send_message(ctx, list, CB_GETEDITSEL, 0, 0), CB_ERR);
    });
}

/// A 64-bit program's COMBOBOXINFO has 64 bytes, its three windows 8 bytes each from +40
/// (Wine's recorded sizes: gdi32/testdata/layouts3.w64.wine.txt, "COMBOBOXINFO", "GetComboBoxInfo").
#[cfg(feature = "x64")]
#[test]
fn combo_info_64() {
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::combo_info_64"), || {
        let mut ctx = context_of(0x20_0000);
        let ctx = &mut ctx;
        setup(ctx);
        let h = combo(ctx, CBS_DROPDOWN);
        let narrow = info(ctx, h);
        ctx.memory
            .write::<[u64; 9]>(BUF, [0xcccc_cccc_cccc_cccc; 9]);
        ctx.memory.write::<u32>(BUF, 64);
        let args = [h.into(), BUF.into()];
        assert_eq!(call_win64(ctx, GetComboBoxInfo_win64, &args), 1);
        for (i, &value) in narrow.iter().enumerate().skip(1) {
            let at = BUF + 4 * i as u32;
            if i < 10 {
                assert_eq!(ctx.memory.read::<u32>(at), value, "word {i}");
            } else {
                let at = BUF + 40 + 8 * (i as u32 - 10);
                assert_eq!(ctx.memory.read::<u64>(at), u64::from(value), "window {i}");
            }
        }
        assert_eq!(ctx.memory.read::<u64>(BUF + 64), 0xcccc_cccc_cccc_cccc);
    });
}
