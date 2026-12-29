//! SendInput, the WH_MOUSE_LL hook's structure and raw input with 64-bit layouts (issue 3526).
//! A 32-bit caller's layouts stay as they were. Recorded: testdata/user32_64_input{,.w64}.wine.txt;
//! GetRawInputDeviceList's error checks: Wine's dlls/user32/tests/input.c
//! test_GetRawInputDeviceList (input.c:2003-2030).
//!
//! TrackMouseEvent: its cbSize check and the query with nothing tracked.
//!
//! Not asserted: TrackMouseEvent's rows of a request (nothing is tracked), the rows of the
//! WH_KEYBOARD and WH_MOUSE hooks (never called here; WH_KEYBOARD_LL's are in
//! tests_keyboard_ll.rs), the messages' and keyboard raw data's extra info (not kept), and the
//! 32-bit "rawinput buffer" rows (recorded under WoW64, see tests_raw_input_buffer.rs).

use std::{cell::RefCell, rc::Rc};

use runtime::Context;

#[cfg(feature = "x64")]
use crate::test_util::{CALLBACK_64, SEEN_64, call_win64};
use crate::{
    Ptr,
    test_util::{CALLBACK_3, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const FILE32: &str = include_str!("testdata/user32_64_input.wine.txt");
#[cfg(feature = "x64")]
const FILE64: &str = include_str!("testdata/user32_64_input.w64.wine.txt");

const DEVS: u32 = 0x1_0000;
const SIZE: u32 = 0x1_0100;
const INPUTS: u32 = 0x1_0200;
const MSG_AT: u32 = 0x1_0400;
const BUF: u32 = 0x1_1000;
const HINSTANCE: u32 = 0x40_0000;
const WH_MOUSE_LL: i32 = 14;
const WM_INPUT: u32 = 0xff;
const MOUSEEVENTF_MOVE: u32 = 0x1;
const MOUSEEVENTF_WHEEL: u32 = 0x800;
const KEYEVENTF_KEYUP: u32 = 0x2;
const RID_HEADER: u32 = 0x1000_0005;
const RID_INPUT: u32 = 0x1000_0003;

fn file(long: bool) -> &'static str {
    #[cfg(feature = "x64")]
    if long {
        return FILE64;
    }
    assert!(!long);
    FILE32
}

/// The first recorded row from the line `section` on that starts with `head`.
fn recorded(long: bool, section: &str, head: &str) -> &'static str {
    file(long)
        .lines()
        .skip_while(|l| *l != section)
        .map(str::trim_start)
        .find(|l| l.starts_with(head))
        .unwrap_or_else(|| panic!("not recorded: {head}"))
}

/// The probe's way to write a pointer-sized value.
fn hx(v: u64) -> String {
    format!("{:08x}:{:08x}", v >> 32, v as u32)
}

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    super::rawinput::reset();
    ctx
}

/// From here on `ctx` is code of this width.
fn set_width(ctx: &mut Context, long: bool) {
    #[cfg(feature = "x64")]
    if long {
        ctx.cpu.long_mode = true;
        ctx.cpu64.regs.rsp = 0x7000;
        ctx.cpu.regs.esp = 0x7000;
    }
    let _ = (ctx, long);
}

/// Before a call whose error the probe recorded.
fn clear_error() {
    crate::kernel32::set_last_error(0x1234);
}

fn error(ctx: &mut Context) -> u32 {
    crate::kernel32::GetLastError(ctx)
}

fn input_size(long: bool) -> u32 {
    if long { 40 } else { 28 }
}

/// A zeroed INPUT number `i` of `kind` at INPUTS; where its union starts.
fn input(ctx: &mut Context, long: bool, i: u32, kind: u32) -> u32 {
    let at = INPUTS + i * input_size(long);
    for k in 0..input_size(long) {
        ctx.memory.write::<u8>(at + k, 0);
    }
    ctx.memory.write::<u32>(at, kind);
    at + if long { 8 } else { 4 }
}

/// MOUSEINPUT: dx, dy, mouseData, dwFlags, time, dwExtraInfo.
fn mouse(ctx: &mut Context, long: bool, dx: i32, dy: i32, data: u32, flags: u32, extra: u64) {
    let at = input(ctx, long, 0, 0);
    ctx.memory.write::<i32>(at, dx);
    ctx.memory.write::<i32>(at + 4, dy);
    ctx.memory.write::<u32>(at + 8, data);
    ctx.memory.write::<u32>(at + 12, flags);
    if long {
        ctx.memory.write::<u64>(at + 24, extra);
    } else {
        ctx.memory.write::<u32>(at + 20, extra as u32);
    }
}

/// KEYBDINPUT number `i`: wVk and wScan, dwFlags.
fn key(ctx: &mut Context, long: bool, i: u32, vk: u16, flags: u32) {
    let at = input(ctx, long, i, 1);
    ctx.memory.write::<u32>(at, u32::from(vk));
    ctx.memory.write::<u32>(at + 4, flags);
}

fn sizes_and_types(long: bool) {
    let mut ctx = context();
    let ctx = &mut ctx;
    set_width(ctx, long);
    mouse(ctx, long, 0, 0, 0, MOUSEEVENTF_MOVE, 0);
    for size in [0, 27, 28, 32, 39, 40, 41] {
        clear_error();
        let r = SendInput(ctx, 1, INPUTS, size);
        let ours = format!("cbsize {size} r={r} err={:x}", error(ctx));
        assert_eq!(
            ours,
            recorded(long, "sendinput", &format!("cbsize {size} "))
        );
    }
    let size = input_size(long) as i32;
    clear_error();
    let r = SendInput(ctx, 0, INPUTS, size);
    let ours = format!("count0 r={r} err={:x}", error(ctx));
    assert_eq!(ours, recorded(long, "sendinput", "count0 "));
    ctx.memory.write::<u32>(INPUTS, 3);
    clear_error();
    let r = SendInput(ctx, 1, INPUTS, size);
    let ours = format!("type3 r={r} err={:x}", error(ctx));
    assert_eq!(ours, recorded(long, "sendinput", "type3 "));
}

/// The WH_MOUSE_LL hook's calls, each as the probe's row of it.
fn mouse_hook(ctx: &mut Context, long: bool) -> Rc<RefCell<Vec<String>>> {
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let out = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            #[cfg(feature = "x64")]
            let (w, at): (u64, u32) = if long {
                (
                    ctx.memory.read::<u64>(SEEN_64 + 8),
                    ctx.memory.read::<u64>(SEEN_64 + 16) as u32,
                )
            } else {
                (u64::from(a[1]), a[2])
            };
            #[cfg(not(feature = "x64"))]
            let (w, at): (u64, u32) = (u64::from(a[1]), a[2]);
            // MSLLHOOKSTRUCT: pt, mouseData, flags, time, dwExtraInfo.
            let data = ctx.memory.read::<u32>(at + 8);
            let flags = ctx.memory.read::<u32>(at + 12);
            let extra = if long {
                ctx.memory.read::<u64>(at + 24)
            } else {
                u64::from(ctx.memory.read::<u32>(at + 20))
            };
            out.borrow_mut().push(format!(
                "hook.ll_mouse w={} data={data:08x} flags={flags:x} extra={}",
                hx(w),
                hx(extra)
            ));
            #[cfg(feature = "x64")]
            if long {
                ctx.cpu64.regs.rax = 0;
                return;
            }
            ctx.cpu.regs.eax = 0;
        }))
    });
    #[cfg(feature = "x64")]
    let proc = if long { CALLBACK_64 } else { CALLBACK_3 };
    #[cfg(not(feature = "x64"))]
    let proc = CALLBACK_3;
    assert_ne!(SetWindowsHookExA(ctx, WH_MOUSE_LL, proc, HINSTANCE, 0), 0);
    log
}

fn mouse_hook_struct(long: bool) {
    let mut ctx = context();
    let ctx = &mut ctx;
    assert!(SetCursorPos(ctx, 100, 100));
    let log = mouse_hook(ctx, long);
    set_width(ctx, long);
    let size = input_size(long) as i32;

    mouse(ctx, long, 1, 1, 0, MOUSEEVENTF_MOVE, 0x1234_5678_0000_5a10);
    assert_eq!(SendInput(ctx, 1, INPUTS, size), 1);
    mouse(
        ctx,
        long,
        -1,
        -1,
        0,
        MOUSEEVENTF_MOVE,
        0x1234_5678_0000_5a11,
    );
    assert_eq!(SendInput(ctx, 1, INPUTS, size), 1);
    let back = -120i32 as u32;
    mouse(
        ctx,
        long,
        0,
        0,
        back,
        MOUSEEVENTF_WHEEL,
        0x1234_5678_0000_5a12,
    );
    assert_eq!(SendInput(ctx, 1, INPUTS, size), 1);

    let log = log.borrow();
    assert_eq!(log.len(), 3);
    for (ours, section) in log
        .iter()
        .zip(["relative moves", "relative moves", "wheel back"])
    {
        // (The two moves' rows differ in the extra info only.)
        let head = ours.split_once(" extra=").map_or("", |s| s.0);
        let rows: Vec<&str> = file(long)
            .lines()
            .skip_while(|l| *l != section)
            .map(str::trim_start)
            .filter(|l| l.starts_with(head))
            .collect();
        assert!(rows.contains(&ours.as_str()), "{ours}: recorded {rows:?}");
    }
}

/// PeekMessageA of WM_INPUT, removing; the message's lParam.
fn wm_input(ctx: &mut Context, long: bool) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [
            u64::from(MSG_AT),
            0,
            u64::from(WM_INPUT),
            u64::from(WM_INPUT),
            1,
        ];
        assert_ne!(call_win64(ctx, PeekMessageA_win64, &args) as u32, 0);
        ctx.cpu.regs.esp = ctx.cpu64.regs.rsp as u32;
        return ctx.memory.read::<u64>(MSG_AT + 24);
    }
    let _ = long;
    assert!(PeekMessageA(
        ctx,
        Ptr::new(MSG_AT),
        HWND::null(),
        WM_INPUT,
        WM_INPUT,
        1
    ));
    u64::from(ctx.memory.read::<u32>(MSG_AT + 12))
}

fn register(ctx: &mut Context, long: bool, flags: u32, target: u32, size: u32) -> (u32, u32) {
    // RAWINPUTDEVICE: the generic desktop page's keyboard.
    ctx.memory.write::<u32>(DEVS, 1 | 6 << 16);
    ctx.memory.write::<u32>(DEVS + 4, flags);
    ctx.memory.write::<u32>(DEVS + 8, target);
    if long {
        ctx.memory.write::<u32>(DEVS + 12, 0);
    }
    clear_error();
    let r = u32::from(RegisterRawInputDevices(ctx, DEVS, 1, size));
    (r, error(ctx))
}

fn data(ctx: &mut Context, handle: u32, command: u32, at: u32, size: u32, head: u32) -> (i32, u32) {
    ctx.memory.write::<u32>(SIZE, size);
    clear_error();
    let r = GetRawInputData(ctx, handle, command, at, SIZE, head);
    (r as i32, ctx.memory.read::<u32>(SIZE))
}

fn raw_input(long: bool) {
    let mut ctx = context();
    let ctx = &mut ctx;
    create_host_window("x", 100, 100);
    // (The host window starts invalid: validated, or WM_PAINT comes back forever.)
    ValidateRect(ctx, HWND::from_raw(1), Ptr::new(0));
    set_width(ctx, long);
    let device = if long { 16 } else { 12 };
    for size in [8, 11, 12, 13, 16, 17] {
        let (r, err) = register(ctx, long, 0, 1, size);
        let ours = format!("register cbsize {size} r={r} err={err:x}");
        let head = format!("register cbsize {size} ");
        assert_eq!(ours, recorded(long, "rawinput register", &head));
    }
    let (r, err) = register(ctx, long, 0, 1, device);
    let ours = format!("register r={r} err={err:x}");
    assert_eq!(ours, recorded(long, "rawinput register", "register r="));

    let size = input_size(long) as i32;
    key(ctx, long, 0, 0x87, KEYEVENTF_KEYUP); // VK_F24
    assert_eq!(SendInput(ctx, 1, INPUTS, size), 1);
    let lparam = wm_input(ctx, long);
    assert_ne!(lparam, 0);
    assert_eq!(lparam, lparam as i32 as i64 as u64);
    let handle = lparam as u32;

    let head = if long { 24 } else { 16 };
    for header in [0, 16, 24] {
        let (r, got) = data(ctx, handle, RID_HEADER, 0, 0xcccc, header);
        let err = error(ctx);
        let ours = format!("data header_size {header} r={r} size={got} err={err:x}");
        let row = format!("data header_size {header} ");
        assert_eq!(ours, recorded(long, "rawinput data", &row));
    }
    let (r, full) = data(ctx, handle, RID_INPUT, 0, 0xcccc, head);
    let ours = format!("data query r={r} size={full} err={:x}", error(ctx));
    assert_eq!(ours, recorded(long, "rawinput data", "data query "));
    ctx.memory.write::<u32>(BUF, 0xcccc_cccc);
    let (r, got) = data(ctx, handle, RID_INPUT, BUF, 4, head);
    let first = ctx.memory.read::<u8>(BUF);
    let ours = format!(
        "data short r={r} size={got} err={:x} first={first:02x}",
        error(ctx)
    );
    assert_eq!(ours, recorded(long, "rawinput data", "data short "));

    // RAWINPUTHEADER: dwType, dwSize, hDevice, wParam; then RAWKEYBOARD: MakeCode, Flags,
    // Reserved, VKey, Message.
    let (r, _) = data(ctx, handle, RID_INPUT, BUF, 512, head);
    let kind = ctx.memory.read::<u32>(BUF);
    let total = ctx.memory.read::<u32>(BUF + 4);
    let (hdevice, wparam) = if long {
        (
            ctx.memory.read::<u64>(BUF + 8),
            ctx.memory.read::<u64>(BUF + 16),
        )
    } else {
        (
            u64::from(ctx.memory.read::<u32>(BUF + 8)),
            u64::from(ctx.memory.read::<u32>(BUF + 12)),
        )
    };
    let ours = format!(
        "data r={r} type={kind} size={total} device_null={} w={}",
        u32::from(hdevice == 0),
        hx(wparam)
    );
    assert_eq!(ours, recorded(long, "rawinput data", "data r="));
    let flags = ctx.memory.read::<u16>(BUF + head + 2);
    let vkey = ctx.memory.read::<u16>(BUF + head + 6);
    let message = ctx.memory.read::<u32>(BUF + head + 8);
    let ours = format!(" flags={flags:x} vkey={vkey:x} message={message:x} ");
    let row = recorded(long, "rawinput data", "keyboard ");
    assert!(row.contains(&ours), "{ours}: recorded {row}");

    if long {
        buffer(ctx);
    }

    let (r, err) = register(ctx, long, 1, 1, device); // RIDEV_REMOVE with a target
    let ours = format!("rawinput remove with_target r={r} err={err:x}");
    assert_eq!(
        ours,
        recorded(long, "rawinput buffer", "rawinput remove with_target ")
    );
    let (r, err) = register(ctx, long, 1, 0, device);
    let ours = format!("rawinput remove r={r} err={err:x}");
    assert_eq!(
        ours,
        recorded(long, "rawinput buffer", "rawinput remove r=")
    );
}

/// GetRawInputBuffer's rows (64-bit).
fn buffer(ctx: &mut Context) {
    key(ctx, true, 0, 0x86, KEYEVENTF_KEYUP); // VK_F23
    key(ctx, true, 1, 0x85, KEYEVENTF_KEYUP); // VK_F22
    assert_eq!(SendInput(ctx, 2, INPUTS, 40), 2);
    let call = |ctx: &mut Context, at: u32, size: u32, head: u32| {
        ctx.memory.write::<u32>(SIZE, size);
        clear_error();
        let r = GetRawInputBuffer(ctx, at, SIZE, head) as i32;
        (r, ctx.memory.read::<u32>(SIZE))
    };
    let (r, size) = call(ctx, 0, 0xcccc, 24);
    let ours = format!("buffer query r={r} size={size} err={:x}", error(ctx));
    assert_eq!(ours, recorded(true, "rawinput buffer", "buffer query "));
    let (r, _) = call(ctx, BUF, 512, 20);
    let ours = format!("buffer wrong_header r={r} err={:x}", error(ctx));
    assert_eq!(
        ours,
        recorded(true, "rawinput buffer", "buffer wrong_header ")
    );
    let (r, _) = call(ctx, BUF, 512, 24);
    let ours = format!("buffer r={r} err={:x}", error(ctx));
    assert_eq!(ours, recorded(true, "rawinput buffer", "buffer r="));

    let mut at = BUF;
    for vk in ["86", "85"] {
        let kind = ctx.memory.read::<u32>(at);
        let size = ctx.memory.read::<u32>(at + 4);
        let vkey = ctx.memory.read::<u16>(at + 24 + 6);
        let ours = format!("block type={kind} size={size} vkey_at_header={vkey:x}");
        assert_eq!(vk, format!("{vkey:x}"));
        let rows: Vec<&str> = file(true).lines().map(str::trim_start).collect();
        assert!(rows.contains(&ours.as_str()), "{ours}");
        at += (size.min(64) + 7) & !7;
    }
}

fn device_list(long: bool) {
    let mut ctx = context();
    let ctx = &mut ctx;
    set_width(ctx, long);
    let size = if long { 16 } else { 8 };
    let list = |ctx: &mut Context, at: u32, count: u32, size: u32| {
        clear_error();
        let r = GetRawInputDeviceList(ctx, at, count, size) as i32;
        (r, error(ctx))
    };
    ctx.memory.write::<u32>(SIZE, 0);
    let (r, err) = list(ctx, 0, SIZE, size - 1);
    let ours = format!("devicelist wrong_size r={r} err={err:x}");
    assert_eq!(
        ours,
        recorded(long, "rawinput buffer", "devicelist wrong_size ")
    );
    ctx.memory.write::<u32>(SIZE, 0);
    let (r, err) = list(ctx, 0, SIZE, size);
    let count = ctx.memory.read::<u32>(SIZE);
    let some = u32::from(count != 0);
    let ours = format!("devicelist query r={r} err={err:x} some={some}");
    assert_eq!(ours, recorded(long, "rawinput buffer", "devicelist query "));

    // Wine's test_GetRawInputDeviceList.
    assert_eq!(list(ctx, 0, 0, 0), (-1, 87));
    assert_eq!(list(ctx, 0, 0, size), (-1, 998));
    ctx.memory.write::<u32>(SIZE, 0);
    assert_eq!(list(ctx, BUF, SIZE, size), (-1, 122));
    assert!(ctx.memory.read::<u32>(SIZE) > 0);
    assert!(list(ctx, BUF, SIZE, size).0 > 0);
}

#[test]
fn send_input_sizes_32() {
    in_own_process(concat!(module_path!(), "::send_input_sizes_32"), || {
        sizes_and_types(false)
    });
}

#[cfg(feature = "x64")]
#[test]
fn send_input_sizes_64() {
    in_own_process(concat!(module_path!(), "::send_input_sizes_64"), || {
        sizes_and_types(true)
    });
}

#[test]
fn mouse_hook_struct_32() {
    in_own_process(concat!(module_path!(), "::mouse_hook_struct_32"), || {
        mouse_hook_struct(false)
    });
}

#[cfg(feature = "x64")]
#[test]
fn mouse_hook_struct_64() {
    in_own_process(concat!(module_path!(), "::mouse_hook_struct_64"), || {
        mouse_hook_struct(true)
    });
}

/// TrackMouseEvent's cbSize check and TME_QUERY, rows "query cbsize" and "query.idle".
fn track_mouse_event(long: bool) {
    const TME_QUERY: u32 = 0x4000_0000;
    let mut ctx = context();
    let ctx = &mut ctx;
    set_width(ctx, long);
    let size: u32 = if long { 24 } else { 16 };

    let rows: Vec<&str> = file(long)
        .lines()
        .skip_while(|l| *l != "trackmouseevent")
        .map(str::trim_start)
        .take_while(|l| !l.starts_with("query.idle"))
        .filter(|l| l.starts_with("query cbsize "))
        .collect();
    assert_eq!(rows.len(), 7);
    for row in rows {
        let number = row
            .split_whitespace()
            .nth(2)
            .and_then(|n| n.parse::<u32>().ok())
            .unwrap_or_else(|| panic!("{row}"));
        let ok = row.contains(" r=1 ");
        let code = row
            .split_once("err=")
            .and_then(|(_, e)| u32::from_str_radix(e, 16).ok())
            .unwrap_or_else(|| panic!("{row}"));
        crate::guest::write_bytes(&mut ctx.memory, BUF, &[0; 32]);
        ctx.memory.write::<[u32; 2]>(BUF, [number, TME_QUERY]);
        clear_error();
        assert_eq!(TrackMouseEvent(ctx, BUF) != 0, ok, "{row}");
        assert_eq!(error(ctx), code, "{row}");
    }

    let row = recorded(long, "trackmouseevent", "query.idle ");
    assert!(row.contains("flags=0 track=none hover=0"), "{row}");
    crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xcc; 32]);
    ctx.memory.write::<[u32; 2]>(BUF, [size, TME_QUERY]);
    clear_error();
    assert_eq!(TrackMouseEvent(ctx, BUF), 1, "{row}");
    assert_eq!(error(ctx), 0x1234, "{row}");
    assert_eq!(ctx.memory.read::<[u32; 2]>(BUF), [size, 0]);
    // hwndTrack (8 bytes in a 64-bit program) and dwHoverTime.
    let rest: [u8; 12] = ctx.memory.read(BUF + 8);
    let len = if long { 12 } else { 8 };
    assert!(rest.iter().take(len).all(|&b| b == 0), "{rest:x?}");
    // Nothing is stored past the structure's last field.
    let end = if long { BUF + 20 } else { BUF + 16 };
    assert_eq!(ctx.memory.read::<u32>(end), 0xcccc_cccc);
}

#[test]
fn track_mouse_event_32() {
    in_own_process(concat!(module_path!(), "::track_mouse_event_32"), || {
        track_mouse_event(false)
    });
}

#[cfg(feature = "x64")]
#[test]
fn track_mouse_event_64() {
    in_own_process(concat!(module_path!(), "::track_mouse_event_64"), || {
        track_mouse_event(true)
    });
}

#[test]
fn raw_input_32() {
    in_own_process(concat!(module_path!(), "::raw_input_32"), || {
        raw_input(false)
    });
}

#[cfg(feature = "x64")]
#[test]
fn raw_input_64() {
    in_own_process(concat!(module_path!(), "::raw_input_64"), || {
        raw_input(true)
    });
}

#[test]
fn raw_input_device_list_32() {
    in_own_process(
        concat!(module_path!(), "::raw_input_device_list_32"),
        || device_list(false),
    );
}

#[cfg(feature = "x64")]
#[test]
fn raw_input_device_list_64() {
    in_own_process(
        concat!(module_path!(), "::raw_input_device_list_64"),
        || device_list(true),
    );
}
