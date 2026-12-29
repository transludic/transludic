//! A 64-bit program's enumeration callbacks (ticket 3747): the LPARAM arrives whole, and the
//! BOOL they return is 32 bits, so the upper half of rax is anything. Microsoft's pages of
//! EnumDisplayMonitors, EnumWindows, EnumChildWindows and EnumThreadWindows: dwData and lParam
//! are passed to the callback, an LPARAM, and a callback returning FALSE stops the enumeration.
//! Wine: dlls/user32/tests/monitor.c test_EnumDisplayMonitors (the FALSE result, the last error
//! unchanged).
//! Recorded: testdata/doom_enums.w64.wine.txt (probe doom_enums.c), the whole LPARAM of the four
//! functions.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    kernel32::{GetLastError, SetLastError},
    test_util::{CALLBACK_4, CALLBACK_64, ON_CALLBACK, call_win64, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
/// A value that loses something when cut to 32 bits, or extended from them.
const DATA: u64 = 0x1234_5678_9abc_def0;
/// TRUE and FALSE as BOOLs, with the other half of rax not zero.
const TRUE64: u64 = 0xcccc_cccc_0000_0001;
const FALSE64: u64 = 0xffff_ffff_0000_0000;

const RECORDED: &str = include_str!("testdata/doom_enums.w64.wine.txt");

/// `ret` and `whole` of the recording's row for `function`.
fn recorded(function: &str) -> (u32, u32) {
    let row = RECORDED
        .lines()
        .find(|l| l.split(' ').next() == Some(function))
        .unwrap_or_else(|| panic!("no row {function}"));
    let field = |key: &str| -> u32 {
        row.split(' ')
            .find_map(|f| f.strip_prefix(key)?.parse().ok())
            .unwrap_or_else(|| panic!("no {key} in {row}"))
    };
    (field("ret="), field("whole="))
}

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// The four register arguments of each call of CALLBACK_64, which answers `result`.
type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u64; 4]>>>;

fn record(result: u64) -> Calls {
    let calls = Calls::default();
    let seen = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, _| {
            assert_eq!(addr, CALLBACK_64);
            let r = &mut ctx.cpu64.regs;
            seen.borrow_mut().push([r.rcx, r.rdx, r.r8, r.r9]);
            r.rax = result;
        }))
    });
    calls
}

#[test]
fn monitor_enum_gets_whole_data() {
    in_own_process(
        concat!(module_path!(), "::monitor_enum_gets_whole_data"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let args = [0, 0, CALLBACK_64.into(), DATA];

            // The rectangle is the callback's only until it returns.
            let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let seen = calls.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, _| {
                    assert_eq!(addr, CALLBACK_64);
                    let r = &mut ctx.cpu64.regs;
                    let rect = ctx.memory.read::<[i32; 4]>(r.r8 as u32);
                    seen.borrow_mut().push((r.rcx, r.rdx, rect, r.r9));
                    r.rax = TRUE64;
                }))
            });
            assert_eq!(call_win64(ctx, EnumDisplayMonitors_win64, &args) as u32, 1);
            let seen = calls.borrow().clone();
            assert_eq!(seen.len(), 1);
            let (monitor, hdc, rect, data) = seen[0];
            assert_ne!(monitor, 0);
            assert_eq!(hdc, 0, "a NULL hdc is passed on");
            // The callback answered TRUE, as the probe's did.
            let (ret, whole) = recorded("EnumDisplayMonitors");
            assert_eq!(whole, 1);
            assert_eq!(data, DATA);
            assert_eq!(ret, 1);
            // The one monitor is the whole screen.
            let (w, h) = crate::user32::screen();
            assert_eq!(rect, [0, 0, w as i32, h as i32]);

            record(FALSE64);
            SetLastError(ctx, 0x1234);
            assert_eq!(call_win64(ctx, EnumDisplayMonitors_win64, &args) as u32, 0);
            assert_eq!(GetLastError(ctx), 0x1234);
        },
    );
}

#[test]
fn window_enums_get_whole_lparam() {
    in_own_process(
        concat!(module_path!(), "::window_enums_get_whole_lparam"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            // The windows are made with a 32-bit window procedure, before the first Win64 call.
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _, a| {
                    let msg = <Result<WM, u32> as crate::FromABIParam>::from_abi(a[1]);
                    ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
                }))
            });
            crate::guest::write_bytes(&mut ctx.memory, STR, b"enum64\0");
            let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
            ctx.memory.write(WCX, wcx);
            assert_ne!(RegisterClassExA(ctx, WCX), 0);
            let mut window = |style: u32, parent: HWND| {
                let h = CreateWindowExA(
                    ctx,
                    0,
                    Ptr::new(STR),
                    Ptr::new(0),
                    style,
                    0,
                    0,
                    CW::from_abi(16),
                    CW::from_abi(16),
                    parent,
                    0,
                    0x40_0000,
                    Ptr::new(0),
                );
                assert!(!h.is_null());
                h.to_raw()
            };
            let top = window(0x8000_0000, HWND::null()); // WS_POPUP
            let kid = window(0x4000_0000, HWND::from_raw(top)); // WS_CHILD
            let tid = u64::from(ctx.thread_id);
            let enum_proc = u64::from(CALLBACK_64);

            let cases: [(&str, fn(&mut Context) -> runtime::Cont, Vec<u64>, u32); 3] = [
                ("EnumWindows", EnumWindows_win64, vec![enum_proc, DATA], top),
                (
                    "EnumChildWindows",
                    EnumChildWindows_win64,
                    vec![top.into(), enum_proc, DATA],
                    kid,
                ),
                (
                    "EnumThreadWindows",
                    EnumThreadWindows_win64,
                    vec![tid, enum_proc, DATA],
                    top,
                ),
            ];
            for (name, f, args, window) in cases {
                let calls = record(TRUE64);
                let result = call_win64(ctx, f, &args) as u32;
                let seen = calls.borrow().clone();
                assert!(
                    seen.iter()
                        .any(|a| a[0] == u64::from(window) && a[1] == DATA),
                    "{name}: {seen:x?}"
                );
                let (ret, whole) = recorded(name);
                assert_eq!(whole, 1, "{name}");
                assert!(seen.iter().all(|a| a[1] == DATA), "{name}: {seen:x?}");
                // EnumChildWindows's result isn't used (Microsoft's page).
                if name != "EnumChildWindows" {
                    assert_eq!(result, 1, "{name}");
                }

                let calls = record(FALSE64);
                let result = call_win64(ctx, f, &args) as u32;
                assert_eq!(calls.borrow().len(), 1, "{name}: FALSE stops");
                if name != "EnumChildWindows" {
                    // The probe's callback answered FALSE.
                    assert_eq!(result, ret, "{name}");
                }
            }
        },
    );
}
