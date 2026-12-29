//! What DOOM's own code calls with a string or a structure, or gets a value back from, through
//! the Win64 wrappers. None of these structures but WNDCLASSW holds a pointer, so their layouts
//! are the 32-bit ones (mingw-w64's wingdi.h and winuser.h: DEVMODEA 156 bytes, MONITORINFOEXA
//! 72). A BOOL or int argument is the low half of its slot, whatever is above (JUNK).

use runtime::Context;

use crate::{
    test_util::{CALLBACK_64, call_win64, context_of},
    user32::*,
};

const JUNK: u64 = 0xdead_beef << 32;
const STR: u32 = 0x1_0000;
const STR2: u32 = 0x1_0080;
const AT: u32 = 0x1_0100;
const OUT: u32 = 0x1_0400;
const HINSTANCE: u64 = 0x40_0000;
const WS_POPUP: u64 = 0x8000_0000;
const WS_CHILD: u64 = 0x4000_0000;
const WS_VISIBLE: u64 = 0x1000_0000;
const CANARY: u32 = 0xcccc_cccc;

fn setup() -> Context {
    let mut ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    ctx.cpu.long_mode = true;
    ctx.cpu64.regs.rsp = 0x7000;
    ctx.cpu.regs.esp = 0x7000;
    ctx
}

fn call(ctx: &mut Context, f: fn(&mut Context) -> runtime::Cont, args: &[u64]) -> u64 {
    let rsp = ctx.cpu64.regs.rsp;
    let result = call_win64(ctx, f, args);
    ctx.cpu64.regs.rsp = rsp;
    result
}

fn text(ctx: &mut Context, at: u32, s: &str) -> u64 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at.into()
}

fn wide(ctx: &mut Context, at: u32, s: &str) -> u64 {
    for (i, c) in (0u32..).zip(s.encode_utf16().chain([0])) {
        ctx.memory.write::<u16>(at + 2 * i, c);
    }
    at.into()
}

fn read_text(ctx: &Context, at: u32, len: usize) -> Vec<u8> {
    (0..len as u32)
        .map(|i| ctx.memory.read::<u8>(at + i))
        .collect()
}

/// A window of the built-in class `class`.
fn create(ctx: &mut Context, class: &str, style: u64, parent: u64, id: u64) -> u64 {
    let name = text(ctx, STR2, class);
    let args = [
        0, name, 0, style, 10, 20, 100, 100, parent, id, HINSTANCE, 0,
    ];
    let hwnd = call(ctx, CreateWindowExA_win64, &args);
    assert_ne!(hwnd, 0);
    hwnd
}

/// WNDCLASSW (72 bytes): lpfnWndProc at 8, cbClsExtra 16, cbWndExtra 20, hInstance 24,
/// hbrBackground 48, lpszClassName 64.
fn register_class_w() {
    let mut ctx = setup();
    let ctx = &mut ctx;
    let name = wide(ctx, STR, "DoomClassW");
    crate::guest::write_bytes(&mut ctx.memory, AT, &[0; 72]);
    ctx.memory.write::<u32>(AT, 3);
    let fields = [
        (8, u64::from(CALLBACK_64)),
        (24, HINSTANCE),
        (32, 0x1_1110),
        (40, 0x2_2220),
        (48, 6),
        (64, name),
    ];
    for (offset, v) in fields {
        ctx.memory.write::<u64>(AT + offset, v);
    }
    ctx.memory.write::<[u32; 2]>(AT + 16, [8, 16]);
    assert_ne!(call(ctx, RegisterClassW_win64, &[AT.into()]) as u16, 0);

    crate::guest::write_bytes(&mut ctx.memory, OUT, &[0xcc; 80]);
    let args = [HINSTANCE, name, OUT.into()];
    assert_ne!(call(ctx, GetClassInfoW_win64, &args) as u32, 0);
    assert_eq!(ctx.memory.read::<u32>(OUT), 3);
    assert_eq!(ctx.memory.read::<[u32; 2]>(OUT + 16), [8, 16]);
    for (offset, v) in &fields[..5] {
        assert_eq!(ctx.memory.read::<u64>(OUT + offset), *v, "at {offset}");
    }
    assert_eq!(ctx.memory.read::<u32>(OUT + 72), CANARY);
}

/// MonitorFromWindow's handle, GetMonitorInfoA's MONITORINFOEXA, and EnumDisplaySettingsA and
/// ExA's DEVMODEA (dmSize at 36: up to dmICMMethod, 124, as sysparams.c's
/// test_EnumDisplaySettings; dmPelsWidth 108, dmPelsHeight 112), then ChangeDisplaySettingsExA
/// with it.
fn display() {
    let mut ctx = setup();
    let ctx = &mut ctx;
    let monitor = call(ctx, MonitorFromWindow_win64, &[0, JUNK | 1]);
    assert_ne!(monitor, 0);
    crate::guest::write_bytes(&mut ctx.memory, OUT, &[0xcc; 80]);
    ctx.memory.write::<u32>(OUT, 72);
    assert_eq!(
        call(ctx, GetMonitorInfoA_win64, &[monitor, OUT.into()]) as u32,
        1
    );
    let [left, top, right, bottom] = ctx.memory.read::<[u32; 4]>(OUT + 4);
    assert_eq!((left, top), (0, 0));
    assert!(right >= 640 && bottom >= 480);
    assert_eq!(ctx.memory.read::<u32>(OUT + 36), 1); // MONITORINFOF_PRIMARY
    assert_eq!(read_text(ctx, OUT + 40, 13), b"\\\\.\\DISPLAY1\0");
    assert_eq!(ctx.memory.read::<u32>(OUT + 72), CANARY);

    let current = JUNK | 0xffff_ffff; // ENUM_CURRENT_SETTINGS
    for ex in [false, true] {
        crate::guest::write_bytes(&mut ctx.memory, OUT, &[0xcc; 160]);
        let r = if ex {
            let args = [0, current, OUT.into(), JUNK];
            call(ctx, EnumDisplaySettingsExA_win64, &args)
        } else {
            call(ctx, EnumDisplaySettingsA_win64, &[0, current, OUT.into()])
        };
        assert_eq!(r as u32, 1, "ex={ex}");
        assert_eq!(ctx.memory.read::<u16>(OUT + 36), 124, "ex={ex}");
        assert!(ctx.memory.read::<u32>(OUT + 108) >= 640, "ex={ex}");
        assert!(ctx.memory.read::<u32>(OUT + 112) >= 480, "ex={ex}");
        assert_eq!(ctx.memory.read::<u32>(OUT + 124), CANARY, "ex={ex}");
    }
    // CDS_TEST; a device there isn't is DISP_CHANGE_BADPARAM.
    let args = [0, OUT.into(), 0, JUNK | 2, 0];
    assert_eq!(call(ctx, ChangeDisplaySettingsExA_win64, &args) as i32, 0);
    let device = text(ctx, STR, "\\\\.\\DISPLAY9");
    let args = [device, OUT.into(), 0, 2, 0];
    assert_eq!(call(ctx, ChangeDisplaySettingsExA_win64, &args) as i32, -5);
}

/// The strings of windows and controls, and what a window call gives back.
fn windows_and_text() {
    let mut ctx = setup();
    let ctx = &mut ctx;
    let parent = create(ctx, "static", WS_POPUP | WS_VISIBLE, 0, 0);
    let child = create(ctx, "edit", WS_CHILD, parent, 5);
    assert_eq!(call(ctx, GetDlgItem_win64, &[parent, JUNK | 5]), child);

    let hello = text(ctx, STR, "hello");
    let args = [parent, JUNK | 5, hello];
    assert_eq!(call(ctx, SetDlgItemTextA_win64, &args) as u32, 1);
    let args = [parent, 5, OUT.into(), JUNK | 16];
    assert_eq!(call(ctx, GetDlgItemTextA_win64, &args) as u32, 5);
    assert_eq!(read_text(ctx, OUT, 6), b"hello\0");
    let title = text(ctx, STR, "DOOM");
    assert_eq!(call(ctx, SetWindowTextA_win64, &[child, title]) as u32, 1);
    let args = [parent, 5, OUT.into(), 16];
    assert_eq!(call(ctx, GetDlgItemTextA_win64, &args) as u32, 4);
    assert_eq!(read_text(ctx, OUT, 5), b"DOOM\0");

    ctx.memory.write::<[u32; 2]>(OUT, [0xcccc_cccc; 2]);
    let thread = call(ctx, GetWindowThreadProcessId_win64, &[parent, OUT.into()]);
    assert_eq!(thread as u32, crate::kernel32::GetCurrentThreadId(ctx));
    assert_eq!(
        ctx.memory.read::<u32>(OUT),
        crate::kernel32::GetCurrentProcessId(ctx)
    );
    assert_eq!(ctx.memory.read::<u32>(OUT + 4), CANARY);

    ctx.memory.write::<[i32; 2]>(OUT, [1, 2]);
    assert_eq!(
        call(ctx, ClientToScreen_win64, &[parent, OUT.into()]) as u32,
        1
    );
    assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [11, 22]);

    // The update rect after InvalidateRect and after RedrawWindow(RDW_INVALIDATE).
    for redraw in [false, true] {
        call(ctx, ValidateRect_win64, &[parent, 0]);
        ctx.memory.write::<[i32; 4]>(AT, [1, 2, 30, 40]);
        let r = if redraw {
            call(ctx, RedrawWindow_win64, &[parent, AT.into(), 0, JUNK | 1])
        } else {
            call(ctx, InvalidateRect_win64, &[parent, AT.into(), JUNK])
        };
        assert_eq!(r as u32, 1);
        let args = [parent, OUT.into(), 0];
        assert_eq!(call(ctx, GetUpdateRect_win64, &args) as u32, 1);
        assert_eq!(ctx.memory.read::<[i32; 4]>(OUT), [1, 2, 30, 40], "{redraw}");
    }

    let a = text(ctx, STR, "DoomMessage");
    let id = call(ctx, RegisterWindowMessageA_win64, &[a]) as u32;
    assert!((0xc000..=0xffff).contains(&id));
    assert_eq!(call(ctx, RegisterWindowMessageA_win64, &[a]) as u32, id);
}

/// AdjustWindowRect as the 32-bit call, ToUnicode's six arguments and buffer, the system
/// cursor and icon, and a font made of 14 arguments.
fn values() {
    let mut ctx = setup();
    let ctx = &mut ctx;
    const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
    ctx.memory.write::<[i32; 4]>(AT, [0, 0, 640, 480]);
    ctx.cpu.long_mode = false;
    assert!(AdjustWindowRect(ctx, AT, WS_OVERLAPPEDWINDOW, false));
    let want = ctx.memory.read::<[i32; 4]>(AT);
    ctx.memory.write::<[i32; 4]>(AT, [0, 0, 640, 480]);
    let args = [AT.into(), WS_OVERLAPPEDWINDOW.into(), JUNK];
    assert_eq!(call(ctx, AdjustWindowRect_win64, &args) as u32, 1);
    assert_eq!(ctx.memory.read::<[i32; 4]>(AT), want);

    crate::guest::write_bytes(&mut ctx.memory, AT, &[0; 256]);
    crate::guest::write_bytes(&mut ctx.memory, OUT, &[0xcc; 16]);
    let args = [0x41, 0x1e, AT.into(), OUT.into(), JUNK | 8, JUNK];
    assert_eq!(call(ctx, ToUnicode_win64, &args) as i32, 1);
    assert_eq!(ctx.memory.read::<[u16; 2]>(OUT), [u16::from(b'a'), 0]);

    let cursor = call(ctx, LoadCursorA_win64, &[0, 32512]); // IDC_ARROW
    assert_ne!(cursor, 0);
    assert_ne!(call(ctx, LoadIconA_win64, &[0, 32512]), 0); // IDI_APPLICATION
    call(ctx, SetCursor_win64, &[cursor]);
    assert_eq!(call(ctx, SetCursor_win64, &[cursor]), cursor);

    let face = text(ctx, STR, "Arial");
    let mut args = [0u64; 14];
    args[0] = JUNK | u64::from(-16i32 as u32);
    args[4] = JUNK | 700;
    args[5] = JUNK | 1;
    args[13] = face;
    let font = call(ctx, crate::gdi32::CreateFontA_win64, &args);
    assert_ne!(font, 0);
    let args = [font, 60, OUT.into()];
    assert_eq!(call(ctx, crate::gdi32::GetObjectA_win64, &args) as u32, 60);
    assert_eq!(ctx.memory.read::<i32>(OUT), -16);
    assert_eq!(ctx.memory.read::<u32>(OUT + 16), 700);
    assert_eq!(ctx.memory.read::<u8>(OUT + 20), 1);
    assert_eq!(read_text(ctx, OUT + 28, 6), b"Arial\0");
}

/// MessageBoxA reads its two strings: THESEUS_DIALOG_AUTO picks a button by the caption.
fn message_box() {
    // SAFETY: in its own process (in_own_process), single-threaded here.
    unsafe { envvar::set_var("THESEUS_DIALOG_AUTO", "Question:No") };
    let mut ctx = setup();
    let ctx = &mut ctx;
    let body = text(ctx, STR, "Proceed?");
    let caption = text(ctx, STR2, "Question");
    let args = [0, body, caption, JUNK | 4]; // MB_YESNO
    assert_eq!(call(ctx, MessageBoxA_win64, &args) as u32, 7); // IDNO
}

macro_rules! own_process {
    ($($name:ident),*) => {
        mod run {
            $(
                #[test]
                fn $name() {
                    crate::test_util::in_own_process(
                        concat!(module_path!(), "::", stringify!($name)),
                        super::$name,
                    );
                }
            )*
        }
    };
}

own_process!(
    register_class_w,
    display,
    windows_and_text,
    values,
    message_box
);
