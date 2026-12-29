//! WM_PAINT and minimized or hidden windows (issue 3596). Expected values are the "paint.validating"
//! rows of testdata/user32_64_windows.wine.txt, less the two that use CloseWindow. A window
//! procedure that validates is stood for by ValidateRect on each WM_PAINT taken from the queue.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const CLASS: u32 = 0x1_0000;
const MSG_AT: u32 = 0x1_0400;
const RC: u32 = 0x1_0500;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_MINIMIZE: u32 = 0x2000_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const SW_HIDE: u32 = 0;
const SW_SHOW: u32 = 5;
const SW_MINIMIZE: u32 = 6;
const PM_REMOVE: u32 = 1;
const WM_PAINT: u32 = 0x000f;
const WM_TIMER: u32 = 0x0113;
const RDW_INTERNALPAINT: u32 = 2;
const RECORDING: &str = include_str!("testdata/user32_64_windows.wine.txt");

fn setup() -> Context {
    let mut ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    crate::guest::write_bytes(&mut ctx.memory, CLASS, b"static\0");
    ctx
}

fn create(ctx: &mut Context, style: u32, parent: HWND) -> HWND {
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(CLASS),
        Ptr::new(0),
        style,
        10,
        10,
        CW::from_abi(150),
        CW::from_abi(100),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

/// The next message, removed: (hwnd, message).
fn next(ctx: &mut Context) -> Option<(u32, u32)> {
    PeekMessageA(ctx, Ptr::new(MSG_AT), HWND::null(), 0, 0, PM_REMOVE).then(|| {
        (
            ctx.memory.read::<u32>(MSG_AT),
            ctx.memory.read::<u32>(MSG_AT + 4),
        )
    })
}

/// How many WM_PAINT `h` gets while the queue is read, up to 10.
fn count_paints(ctx: &mut Context, h: HWND) -> u32 {
    let mut paints = 0;
    for _ in 0..30 {
        match next(ctx) {
            Some((to, WM_PAINT)) => {
                assert!(ValidateRect(ctx, HWND::from_raw(to), Ptr::new(0)));
                paints += u32::from(to == h.to_raw());
                if paints == 10 {
                    break;
                }
            }
            Some(_) => {}
            None => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
    paints
}

fn scenario(name: &str) {
    let mut ctx = setup();
    let ctx = &mut ctx;
    let style = WS_OVERLAPPEDWINDOW
        | match name {
            "created_minimized_hidden" => WS_MINIMIZE,
            "created_minimized_visible" => WS_MINIMIZE | WS_VISIBLE,
            _ => 0,
        };
    let top = create(ctx, style, HWND::null());
    if !matches!(
        name,
        "never_shown_minimize" | "created_minimized_hidden" | "created_minimized_visible"
    ) {
        ShowWindow(ctx, top, SW_SHOW);
    }
    let h = if name.starts_with("child_of") {
        create(ctx, WS_CHILD | WS_VISIBLE, top)
    } else {
        top
    };
    count_paints(ctx, h);
    let steps: &[u32] = match name {
        "minimize_then_hide" | "child_of_hidden_minimized" => &[SW_MINIMIZE, SW_HIDE],
        "hide_then_minimize" => &[SW_HIDE, SW_MINIMIZE],
        "never_shown_minimize" | "minimized" | "child_of_minimized" => &[SW_MINIMIZE],
        _ => &[],
    };
    for &cmd in steps {
        ShowWindow(ctx, top, cmd);
    }
    let first = count_paints(ctx, h);
    assert!(InvalidateRect(ctx, h, Ptr::new(0), true));
    let update = GetUpdateRect(ctx, h, Ptr::new(RC), false);
    let invalidated = count_paints(ctx, h);
    assert!(ValidateRect(ctx, h, Ptr::new(0)));
    let validated = count_paints(ctx, h);
    RedrawWindow(ctx, h, 0, 0, RDW_INTERNALPAINT);
    let internal = count_paints(ctx, h);
    let got = format!(
        "paint.validating {name} iconic={} visible={} paints={first} invalidated_update={} \
         paints={invalidated} validated_paints={validated} internal_paints={internal}",
        u32::from(IsIconic(ctx, top)),
        u32::from(IsWindowVisible(ctx, h)),
        u32::from(update),
    );
    assert!(
        RECORDING.lines().any(|row| row == got),
        "not recorded: {got}"
    );

    // The queue runs dry and the window's timer arrives.
    InvalidateRect(ctx, h, Ptr::new(0), true);
    SetTimer(ctx, h, crate::Uptr(9), 30, Ptr::new(0));
    let timer = (0..500).any(|_| match next(ctx) {
        Some((to, WM_TIMER)) => to == h.to_raw(),
        Some((to, WM_PAINT)) => {
            ValidateRect(ctx, HWND::from_raw(to), Ptr::new(0));
            false
        }
        Some(_) => false,
        None => {
            std::thread::sleep(std::time::Duration::from_millis(1));
            false
        }
    });
    assert!(timer, "{name}: no WM_TIMER");
    KillTimer(ctx, h, crate::Uptr(9));
    assert!(DestroyWindow(ctx, top));
}

macro_rules! scenarios {
    ($($name:ident)*) => {$(
        #[test]
        fn $name() {
            in_own_process(concat!(module_path!(), "::", stringify!($name)), || {
                scenario(stringify!($name))
            });
        }
    )*};
}

scenarios! {
    shown minimize_then_hide hide_then_minimize never_shown_minimize created_minimized_hidden
    created_minimized_visible minimized child_of_hidden_minimized child_of_minimized
}
