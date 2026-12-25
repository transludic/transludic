//! Static and button controls paint text of any length (issue 3286): past 0x1000 bytes the text
//! goes through a process heap block, and the kernel32 lock its allocation takes must be free
//! again before DrawTextW runs.

use crate::{
    FromABIParam, Ptr, gdi32,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WM_SETFONT: u32 = 0x0030;
const WM_PRINTCLIENT: u32 = 0x0318;
const W: i32 = 200;
const H: i32 = 40;

fn write_cstr(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, s));
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

fn create(ctx: &mut runtime::Context, class: &[u8], text: &[u8], style: u32, parent: HWND) -> HWND {
    write_cstr(ctx, 0x1_0000, class);
    write_cstr(ctx, 0x1_0100, text);
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(0x1_0000),
        Ptr::new(0x1_0100),
        style,
        0,
        0,
        CW::from_abi(W as u32),
        CW::from_abi(H as u32),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    hwnd
}

/// DejaVu Sans, loaded from the machine as tests_stdctrl_paint_c12 does: text only leaves pixels
/// with a font that has outlines.
fn load_font(ctx: &mut runtime::Context) -> u32 {
    let bytes = std::fs::read("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf").expect("DejaVu");
    let len = bytes.len() as u32;
    let buf = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, len);
    assert!(crate::guest::write_bytes(&mut ctx.memory, buf, &bytes));
    assert_ne!(gdi32::AddFontMemResourceEx(ctx, buf, len, 0, 0x1_0000), 0);
    write_cstr(ctx, 0x1_0010, b"DejaVu Sans");
    gdi32::CreateFontA(ctx, -14, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, 0x1_0010).to_raw()
}

/// `hwnd` painted into a memory DC: its pixels.
fn painted(ctx: &mut runtime::Context, hwnd: HWND) -> Vec<u32> {
    let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
    let bmp = gdi32::CreateBitmap(ctx, W, H, 1, 32, 0);
    gdi32::SelectObject(ctx, dc, bmp);
    SendMessageA(ctx, hwnd, WM_PRINTCLIENT, dc.to_raw(), 0);
    let mut pixels = Vec::new();
    for y in 0..H {
        for x in 0..W {
            pixels.push(gdi32::GetPixel(ctx, dc, x, y));
        }
    }
    gdi32::DeleteDC(ctx, dc);
    gdi32::DeleteObject(ctx, bmp);
    pixels
}

#[test]
fn static_and_button_paint_text_past_one_page() {
    in_own_process(
        "user32::tests_stdctrl_long_text::static_and_button_paint_text_past_one_page",
        || {
            let mut ctx = context_of(0x40_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
            ctx.cpu.regs.esp = 0x3f_0000;
            let parent = create(&mut ctx, b"STATIC", b"", WS_POPUP, HWND::null());
            let style = WS_CHILD | WS_VISIBLE;
            let font = load_font(&mut ctx);
            // 16 bytes of RECT and 2 bytes a character: 2040 fill the page, 2041 don't fit.
            for class in [&b"STATIC"[..], b"BUTTON"] {
                let empty = create(&mut ctx, class, b"", style, parent);
                SendMessageA(&mut ctx, empty, WM_SETFONT, font, 0);
                let blank = painted(&mut ctx, empty);
                // 2 characters: the control and its font draw at all.
                for len in [2usize, 2040, 2041, 6000] {
                    let text: Vec<u8> = b"WW ".iter().copied().cycle().take(len).collect();
                    let hwnd = create(&mut ctx, class, &text, style, parent);
                    SendMessageA(&mut ctx, hwnd, WM_SETFONT, font, 0);
                    let what = format!("{} with {len} characters", String::from_utf8_lossy(class));
                    eprintln!("painting {what}");
                    assert_ne!(painted(&mut ctx, hwnd), blank, "{what}: no text drawn");
                }
            }
        },
    );
}
