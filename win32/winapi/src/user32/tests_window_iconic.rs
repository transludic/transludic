//! Minimize and restore (issue 3517) against the "top" and "child" rows of
//! testdata/user32_64_windows.wine.txt: where the minimized window is, what GetWindowPlacement
//! keeps, and WM_QUERYOPEN, WM_MOVE and WM_SIZE. A restored window's client area follows the
//! frame metrics, so its lParams are held to GetClientRect instead of the recorded numbers.

use std::{cell::RefCell, rc::Rc};

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const WCX: u32 = 0x1_0100;
const RC: u32 = 0x1_0400;
const PLACEMENT: u32 = 0x1_0500;
const HINSTANCE: u32 = 0x40_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
const WS_CLIPCHILDREN: u32 = 0x0200_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
/// The probe's children: WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_THICKFRAME.
const CHILD_STYLE: u32 =
    WS_CHILD | WS_VISIBLE | 0x00c0_0000 | 0x0008_0000 | 0x0002_0000 | 0x0004_0000;
const SW_SHOWMINIMIZED: u32 = 2;
const SW_MINIMIZE: u32 = 6;
const SW_SHOWMINNOACTIVE: u32 = 7;
const SW_RESTORE: u32 = 9;
const SW_SHOWNOACTIVATE: u32 = 4;
const SW_FORCEMINIMIZE: u32 = 11;
const RECORDING: &str = include_str!("testdata/user32_64_windows.wine.txt");

type Log = Rc<RefCell<Vec<String>>>;

/// The window procedure: the messages compared are noted, then DefWindowProc (whose own sends
/// come back here).
fn procedure(log: Log) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, a| {
            let [hwnd, message, w, l, _] = a;
            match message {
                0x13 => log.borrow_mut().push("    queryopen".into()),
                3 => log
                    .borrow_mut()
                    .push(format!("    move l=00000000:{l:08x}")),
                5 => log
                    .borrow_mut()
                    .push(format!("    size w=00000000:{w:08x} l=00000000:{l:08x}")),
                _ => {}
            }
            procedure(log.clone());
            ctx.cpu.regs.eax = DefWindowProcA(
                ctx,
                HWND::from_raw(hwnd),
                FromABIParam::from_abi(message),
                w,
                l,
            );
        }))
    });
}

fn setup() -> (Context, Log) {
    let mut ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    let log = Log::default();
    procedure(log.clone());
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"IconicTest\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, HINSTANCE, 0, 0, 0, 0, NAME, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(&mut ctx, WCX), 0);
    (ctx, log)
}

fn create(ctx: &mut Context, style: u32, [x, y, w, h]: [i32; 4], parent: HWND) -> HWND {
    let window = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        style,
        x,
        y,
        CW::from_abi(w as u32),
        CW::from_abi(h as u32),
        parent,
        0,
        HINSTANCE,
        Ptr::new(0),
    );
    assert!(!window.is_null());
    window
}

fn rect(ctx: &mut Context, h: HWND) -> [i32; 4] {
    assert!(GetWindowRect(ctx, h, Ptr::new(RC)));
    ctx.memory.read(RC)
}

fn client(ctx: &mut Context, h: HWND) -> [i32; 4] {
    assert!(GetClientRect(ctx, h, Ptr::new(RC)));
    ctx.memory.read(RC)
}

/// The recording's "placement" row for the window.
fn placement(ctx: &mut Context, h: HWND) -> String {
    ctx.memory.write::<u32>(PLACEMENT, 44);
    assert!(GetWindowPlacement(ctx, h, PLACEMENT));
    let v: [i32; 11] = ctx.memory.read(PLACEMENT);
    let [_, flags, show, a, b, c, d, l, t, r, bottom] = v;
    format!(
        "  placement flags={flags:x} show={show} min={a},{b} max={c},{d} normal={l},{t}-{r},{bottom}"
    )
}

/// The rows under `heading`, up to the next unindented one.
fn block(heading: &str) -> Vec<&'static str> {
    let rows: Vec<&str> = RECORDING
        .lines()
        .skip_while(|row| *row != heading)
        .skip(1)
        .take_while(|row| row.starts_with(' '))
        .collect();
    assert!(!rows.is_empty(), "no rows under {heading}");
    rows
}

fn starting<'a>(rows: &[&'a str], prefix: &str) -> Vec<&'a str> {
    rows.iter()
        .copied()
        .filter(|row| row.starts_with(prefix))
        .collect()
}

/// The messages and state after a window was minimized: all as recorded.
fn check_minimized(ctx: &mut Context, log: &Log, h: HWND, parent: Option<HWND>, heading: &str) {
    let rows = block(heading);
    assert!(IsIconic(ctx, h), "{heading}");
    assert_eq!(client(ctx, h), [0, 0, 0, 0], "{heading}");
    let [l, t, r, b] = rect(ctx, h);
    let state = match parent {
        None => format!("rect={l},{t}-{r},{b} "),
        Some(parent) => {
            let [.., height] = client(ctx, parent);
            format!(
                "left={l} from_bottom={} size={},{} ",
                height - t,
                r - l,
                b - t
            )
        }
    };
    let recorded = starting(&rows, "  iconic=1");
    assert!(
        recorded.iter().all(|row| row.contains(&state)),
        "{heading}: {state}, recorded {recorded:?}"
    );
    assert_eq!(
        vec![placement(ctx, h)],
        starting(&rows, "  placement"),
        "{heading}"
    );
    let log = std::mem::take(&mut *log.borrow_mut());
    for prefix in ["    move", "    size"] {
        // (The created-minimized rows repeat the move; one of each is held to.)
        if let Some(row) = starting(&rows, prefix).last() {
            assert!(
                log.iter().any(|l| l == row),
                "{heading}: {row} not in {log:?}"
            );
        }
    }
}

/// And after it was restored: the recorded place, WM_QUERYOPEN, and WM_MOVE and WM_SIZE with
/// the client area it has now.
fn check_restored(ctx: &mut Context, log: &Log, h: HWND, parent: Option<HWND>, heading: &str) {
    let rows = block(heading);
    assert!(!IsIconic(ctx, h), "{heading}");
    assert_eq!(
        vec![placement(ctx, h)],
        starting(&rows, "  placement"),
        "{heading}"
    );
    if parent.is_none() {
        let [l, t, r, b] = rect(ctx, h);
        let state = format!("rect={l},{t}-{r},{b} ");
        let recorded = starting(&rows, "  iconic=0");
        assert!(
            recorded.iter().all(|row| row.contains(&state)),
            "{heading}: {state}, recorded {recorded:?}"
        );
    }
    let [.., cw, ch] = client(ctx, h);
    ctx.memory.write::<[i32; 2]>(RC, [0, 0]);
    assert!(ClientToScreen(ctx, h, RC));
    let [mut x, mut y]: [i32; 2] = ctx.memory.read(RC);
    if let Some(parent) = parent {
        ctx.memory.write::<[i32; 2]>(RC, [x, y]);
        assert!(ScreenToClient(ctx, parent, RC));
        [x, y] = ctx.memory.read(RC);
    }
    let pair = |a: i32, b: i32| (b as u32 & 0xffff) << 16 | (a as u32 & 0xffff);
    let want = vec![
        "    queryopen".to_string(),
        format!("    move l=00000000:{:08x}", pair(x, y)),
        format!(
            "    size w=00000000:00000000 l=00000000:{:08x}",
            pair(cw, ch)
        ),
    ];
    assert_eq!(std::mem::take(&mut *log.borrow_mut()), want, "{heading}");
}

fn show(ctx: &mut Context, log: &Log, h: HWND, cmd: u32) {
    log.borrow_mut().clear();
    ShowWindow(ctx, h, cmd);
}

#[test]
fn children_go_to_the_bottom_of_their_parent() {
    in_own_process(
        concat!(
            module_path!(),
            "::children_go_to_the_bottom_of_their_parent"
        ),
        || {
            let (mut ctx, log) = setup();
            let ctx = &mut ctx;
            let style = WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN;
            let parent = create(ctx, style, [0, 0, 400, 300], HWND::null());
            let one = create(ctx, CHILD_STYLE, [10, 10, 150, 100], parent);
            let two = create(ctx, CHILD_STYLE, [60, 60, 150, 100], parent);
            let up = Some(parent);
            show(ctx, &log, one, SW_MINIMIZE);
            check_minimized(ctx, &log, one, up, "child first minimize");
            show(ctx, &log, two, SW_MINIMIZE);
            check_minimized(ctx, &log, two, up, "child second minimize");
            show(ctx, &log, one, SW_RESTORE);
            check_restored(ctx, &log, one, up, "child first restore");
            show(ctx, &log, one, SW_SHOWMINNOACTIVE);
            check_minimized(ctx, &log, one, up, "child first showminnoactive");
            show(ctx, &log, one, SW_SHOWNOACTIVATE);
            check_restored(ctx, &log, one, up, "child first shownoactivate");
        },
    );
}

#[test]
fn top_level_goes_off_the_screen() {
    in_own_process(
        concat!(module_path!(), "::top_level_goes_off_the_screen"),
        || {
            let (mut ctx, log) = setup();
            let ctx = &mut ctx;
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            let top = create(ctx, style, [40, 50, 200, 120], HWND::null());
            let host = host_window_size();
            show(ctx, &log, top, SW_SHOWMINNOACTIVE);
            check_minimized(ctx, &log, top, None, "top showminnoactive");
            assert_eq!(
                host_window_size(),
                host,
                "the host window is left as it was"
            );
            show(ctx, &log, top, SW_SHOWNOACTIVATE);
            check_restored(ctx, &log, top, None, "top shownoactivate");
            show(ctx, &log, top, SW_FORCEMINIMIZE);
            check_minimized(ctx, &log, top, None, "top forceminimize");
            show(ctx, &log, top, SW_RESTORE);
            check_restored(ctx, &log, top, None, "top restore");
            show(ctx, &log, top, SW_MINIMIZE);
            check_minimized(ctx, &log, top, None, "top minimize");
            assert!(SetWindowPos(ctx, top, 0, 50, 60, 170, 90, 0x4 | 0x10));
            log.borrow_mut().clear();
            assert_eq!(rect(ctx, top), [-32000, -32000, -31840, -31969]);
            assert!(MoveWindow(ctx, top, 70, 80, 160, 95, true));
            assert_eq!(rect(ctx, top), [-32000, -32000, -31840, -31969]);
            show(ctx, &log, top, SW_RESTORE);
            check_restored(ctx, &log, top, None, "top restore after moving minimized");
            assert_eq!(host_window_size(), host);
        },
    );
}

#[test]
fn created_minimized() {
    in_own_process(concat!(module_path!(), "::created_minimized"), || {
        let (mut ctx, log) = setup();
        let ctx = &mut ctx;
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_MINIMIZE;
        let top = create(ctx, style, [40, 50, 200, 120], HWND::null());
        check_minimized(ctx, &log, top, None, "top created minimized");
        show(ctx, &log, top, SW_RESTORE);
        check_restored(ctx, &log, top, None, "top restore created minimized");
    });
}

#[test]
fn placement_minimizes_and_keeps_the_normal_rect() {
    in_own_process(
        concat!(
            module_path!(),
            "::placement_minimizes_and_keeps_the_normal_rect"
        ),
        || {
            let (mut ctx, log) = setup();
            let ctx = &mut ctx;
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            let top = create(ctx, style, [40, 50, 200, 120], HWND::null());
            // length, flags (WPF_SETMINPOSITION), showCmd, min, max, normal.
            let wp: [i32; 11] = [
                44,
                1,
                SW_SHOWMINIMIZED as i32,
                77,
                88,
                0,
                0,
                30,
                30,
                230,
                130,
            ];
            ctx.memory.write(PLACEMENT, wp);
            log.borrow_mut().clear();
            assert!(SetWindowPlacement(ctx, top, PLACEMENT));
            check_minimized(
                ctx,
                &log,
                top,
                None,
                "top setwindowplacement minimized with a place",
            );
            show(ctx, &log, top, SW_RESTORE);
            check_restored(ctx, &log, top, None, "top restore after placement");
        },
    );
}

/// CloseWindow and OpenIcon do what ShowWindow's minimize and restore do.
#[test]
fn close_window_and_open_icon() {
    in_own_process(
        concat!(module_path!(), "::close_window_and_open_icon"),
        || {
            let (mut ctx, log) = setup();
            let ctx = &mut ctx;
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            let top = create(ctx, style, [40, 50, 200, 120], HWND::null());
            log.borrow_mut().clear();
            assert!(CloseWindow(ctx, top));
            check_minimized(ctx, &log, top, None, "top minimize");
            assert!(OpenIcon(ctx, top));
            check_restored(ctx, &log, top, None, "top restore");
        },
    );
}
