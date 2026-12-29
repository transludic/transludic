// SPDX-License-Identifier: Apache-2.0
//! Every message a window procedure gets from its window's making to its end, and the client and
//! picture sizes on the way, in a program that doesn't use Vulkan and has a host window: recorded
//! on main before the Vulkan work on windows (deusex-web plans/VULKAN.md 4.1), which must leave it
//! alone. Not a statement about Windows: where Windows differs, a change here is right, and the
//! list is recorded again.

use std::{cell::RefCell, fmt::Write, rc::Rc};

use runtime::Context;

use crate::{
    FromABIParam, Ptr, RECT,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0400;
const WCX: u32 = 0x1_0900;
const RC: u32 = 0x1_0a00;
const MSG_AT: u32 = 0x1_0b00;
const WM_PAINT: u32 = 0xf;
const WM_NCCREATE: u32 = 0x81;

#[test]
fn messages_and_sizes() {
    in_own_process(concat!(module_path!(), "::messages_and_sizes"), || {
        let mut ctx = context_of(0x20_0000);
        let ctx = &mut ctx;
        // SAFETY: in its own process, before the host's first use.
        unsafe { envvar::remove_var("THESEUS_HEADLESS") };
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        let seen = Rc::new(RefCell::new(String::new()));
        let log = seen.clone();
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                write!(log.borrow_mut(), " {:x}", a[1]).unwrap();
                ctx.cpu.regs.eax = u32::from(matches!(a[1], WM_NCCREATE | 0x13)); // and WM_QUERYOPEN
            }))
        });
        crate::guest::write_bytes(&mut ctx.memory, NAME, b"AsBefore\0");
        let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, NAME, 0];
        ctx.memory.write(WCX, wcx);
        RegisterClassExA(ctx, WCX);
        let hwnd = CreateWindowExA(
            ctx,
            0,
            Ptr::new(NAME),
            Ptr::new(0),
            0x10cf_0000, // WS_OVERLAPPEDWINDOW | WS_VISIBLE
            10,
            10,
            CW::from_abi(300),
            CW::from_abi(200),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        );
        let step = |ctx: &mut Context, what: &str| {
            let size = |ctx: &mut Context| {
                let mut client = [0; 4];
                if GetClientRect(ctx, hwnd, Ptr::<RECT>::new(RC)) {
                    client = ctx.memory.read::<[i32; 4]>(RC);
                }
                format!("{}x{}", client[2], client[3])
            };
            let before = size(ctx);
            // (Posted ones by number too: a posted message's procedure isn't called here. A look
            // takes one of the host's changes, so an empty one isn't the last. The step ends
            // after several in a row, but on a busy machine the host's events come late: until
            // the recorded messages are there it goes on, for 10 s at most.)
            let recorded = RECORDED
                .iter()
                .find_map(|row| row.strip_prefix(what)?.split('|').nth(1))
                .unwrap_or_default();
            let mut empty = 0u32;
            for _ in 0..500 {
                // (The host's events are looked for once in a while: after this wait by every call,
                // so that the order doesn't hang on how fast the test runs.)
                std::thread::sleep(std::time::Duration::from_millis(20));
                if !PeekMessageA(ctx, Ptr::new(MSG_AT), HWND::null(), 0, 0, 1) {
                    empty = empty.saturating_add(1);
                    if empty >= 5 && seen.borrow().trim() == recorded.trim() {
                        break;
                    }
                    continue;
                }
                empty = 0;
                let [_, message]: [u32; 2] = ctx.memory.read(MSG_AT);
                write!(seen.borrow_mut(), " +{message:x}").unwrap();
                if message == WM_PAINT {
                    ValidateRect(ctx, hwnd, Ptr::new(0));
                }
            }
            let said = std::mem::take(&mut *seen.borrow_mut());
            format!("{what}: {before} |{said} | {}", size(ctx))
        };
        let mut all = vec![step(ctx, "made")];
        SetWindowPos(ctx, hwnd, 0, 0, 0, 500, 400, 0x6);
        all.push(step(ctx, "sized"));
        for (show, what) in [
            (6, "minimized"),
            (9, "restored"),
            (3, "maximized"),
            (0, "hidden"),
            (5, "shown"),
        ] {
            ShowWindow(ctx, hwnd, show);
            all.push(step(ctx, what));
        }
        DestroyWindow(ctx, hwnd);
        all.push(step(ctx, "destroyed"));
        assert_eq!(all, RECORDED);
    });
}

/// The client size right after the call, the messages until the host has nothing more, the size
/// then. As Theseus 641bab4c3 does it, but for two changes of 3526 and 3517: the restore's
/// WM_QUERYOPEN (13; user32_64_windows.wine.txt) and its WM_PAINT (+f). The test's host gives a
/// minimized window the focus again, which restores it. `+`: taken from the queue.
const RECORDED: [&str; 8] = [
    "made: 292x173 | 24 81 1 5 3 30f 1c 86 6 7 +f 86 6 1c 8 | 292x173",
    "sized: 492x373 | 30f 1c 86 6 7 | 492x373",
    "minimized: 0x0 | 8 46 47 86 6 1c +18 30f 1c 86 6 7 13 46 47 +18 +f | 492x373",
    "restored: 492x373 | +18 | 492x373",
    "maximized: 492x373 | 24 46 47 +18 | 492x373",
    "hidden: 492x373 | 86 6 1c 8 | 492x373",
    "shown: 492x373 | +18 +1c +6 +7 +f | 492x373",
    "destroyed: 0x0 | 86 6 1c 8 2 82 | 0x0",
];
