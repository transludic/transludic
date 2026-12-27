//! No two threads make a window the parent of its own parent (server/window.c set_parent_window
//! refuses a parent that is under the window), and a loop of parents hangs nothing.

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{
        THREADS_LIMIT, Watchdog, context_of, guest_thread, in_own_process, in_own_process_with_env,
    },
    user32::*,
};
use runtime::Context;
use std::sync::mpsc;
use std::time::Duration;

const NAME: u32 = 0x1_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const BS_RADIOBUTTON: u32 = 4;
const GWL_HWNDPARENT: i32 = -8;
const BM_GETCHECK: u32 = 0xf0;
const ERROR_INVALID_PARAMETER: u32 = 87;

fn setup() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn create(ctx: &mut Context, style: u32, parent: HWND, id: u32) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"button\0");
    let window = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(10),
        CW::from_abi(10),
        parent,
        id,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!window.is_null());
    window
}

fn parent_of(window: HWND) -> u32 {
    super::wnd::with_window(window, |w| w.parent).unwrap()
}

/// A dialog under its own grandchild, put into the window table as no function does it:
/// CheckRadioButton sends its message once to each window under the dialog, and returns.
#[test]
fn check_radio_button_ends_in_a_loop_of_parents() {
    let test = concat!(
        module_path!(),
        "::check_radio_button_ends_in_a_loop_of_parents"
    );
    in_own_process(test, || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let dialog = create(ctx, WS_POPUP, HWND::null(), 0);
        let first = create(ctx, WS_CHILD | BS_RADIOBUTTON, dialog, 1);
        let second = create(ctx, WS_CHILD | BS_RADIOBUTTON, first, 2);
        super::wnd::with_window(dialog, |w| w.parent = second.to_raw());

        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watched = done.clone();
        std::thread::spawn(move || {
            // Short: a walk that doesn't end keeps every window it meets again.
            std::thread::sleep(Duration::from_secs(10));
            if !watched.load(std::sync::atomic::Ordering::SeqCst) {
                eprintln!("CheckRadioButton goes round and round");
                std::process::exit(101);
            }
        });
        assert!(CheckRadioButton(ctx, dialog, 1, 2, 2));
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        let checked =
            [first, second].map(|w| super::wnd::send_message(ctx, w.to_raw(), BM_GETCHECK, 0, 0));
        assert_eq!(checked, [0, 1]);
    });
}

/// SetWindowLong(GWL_HWNDPARENT) of a child refuses the window itself and one under it, as
/// SetParent does.
#[test]
fn hwndparent_refuses_a_window_under_it() {
    in_own_process(
        concat!(module_path!(), "::hwndparent_refuses_a_window_under_it"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let main = create(ctx, WS_POPUP, HWND::null(), 0);
            let window = create(ctx, WS_CHILD, main, 1);
            let inner = create(ctx, WS_CHILD, window, 2);
            for under in [window, inner] {
                set_last_error(0xdead_beef);
                let old = SetWindowLongA(ctx, window, GWL_HWNDPARENT, under.to_raw());
                assert_eq!((old, last_error()), (0, ERROR_INVALID_PARAMETER));
                assert_eq!(parent_of(window), main.to_raw());
            }
        },
    );
}

/// Two threads put two windows under each other, the second one when the first has found that it
/// may: one of the two is refused.
#[test]
fn opposite_parents_from_two_threads() {
    let test = concat!(module_path!(), "::opposite_parents_from_two_threads");
    let vars = [("THESEUS_THREADS", "parallel")];
    in_own_process_with_env(test, &vars, || {
        assert!(crate::gil::parallel());
        let mut ctx = setup();
        crate::gil::first_thread();
        let _watchdog = Watchdog::new("SetParent from two threads");
        let main = create(&mut ctx, WS_POPUP, HWND::null(), 0);
        for other_sets_long in [false, true] {
            let [a, b] = [1, 2].map(|id| create(&mut ctx, WS_CHILD, main, id));
            let (checked, first_checked) = mpsc::channel();
            let (linked, second_linked) = mpsc::channel();
            *super::wnd::TEST_PARENT_CHECKED.lock().unwrap() = Some(Box::new(move || {
                checked.send(()).unwrap();
                // Time for the second thread, which has to wait for this one.
                let _ = second_linked.recv_timeout(Duration::from_secs(1));
            }));
            let second = guest_thread(move || {
                first_checked.recv_timeout(THREADS_LIMIT).unwrap();
                let mut ctx = context_of(0x1000);
                ctx.thread_id = 2;
                if other_sets_long {
                    SetWindowLongA(&mut ctx, b, GWL_HWNDPARENT, a.to_raw());
                } else {
                    SetParent(&mut ctx, b, a);
                }
                let _ = linked.send(());
            });
            assert_eq!(SetParent(&mut ctx, a, b), main);
            second.join().unwrap();
            assert_eq!(
                (parent_of(a), parent_of(b)),
                (b.to_raw(), main.to_raw()),
                "SetWindowLong {other_sets_long}"
            );
        }
    });
}
