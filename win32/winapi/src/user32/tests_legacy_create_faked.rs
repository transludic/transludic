//! The single host window (RegisterClassA without THESEUS_CLASS_WINDOWS) is created without the
//! messages Windows sends during CreateWindowEx (WM_NCCREATE, WM_CREATE, then WM_SIZE and WM_MOVE:
//! Wine's dlls/win32u/window.c NtUserCreateWindowEx, "send the size messages"). That is logged as
//! a faked feature at the call, never silent: RollerCoaster Tycoon 2 took its client width from
//! the missing WM_SIZE and stopped (deusex-web issue 1907).

use std::{cell::RefCell, rc::Rc};

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WC: u32 = 0x1_0900;
const NAME: u32 = 0x1_0a00;
const WM_SIZE: u32 = 0x5;
const SITE: &str = "CreateWindowEx: a RegisterClass window (single host window) gets no";

#[test]
fn legacy_create_logs_missing_creation_messages() {
    in_own_process(
        concat!(
            module_path!(),
            "::legacy_create_logs_missing_creation_messages"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            let log = Rc::new(RefCell::new(Vec::new()));
            let l = log.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, _addr, a| {
                    l.borrow_mut().push(a[1]);
                    ctx.cpu.regs.eax = 0;
                }))
            });
            crate::guest::write_bytes(&mut ctx.memory, NAME, b"legacy\0");
            let wc: [u32; 10] = [0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, NAME];
            ctx.memory.write(WC, wc);
            assert_ne!(RegisterClassA(ctx, Ptr::new(WC)), 0);
            let site = || {
                crate::faked::snapshot()
                    .iter()
                    .filter(|s| s.1 == "user32" && s.2.starts_with(SITE))
                    .map(|s| s.3)
                    .sum::<u64>()
            };
            assert_eq!(site(), 0);
            let h = CreateWindowExA(
                ctx,
                0,
                Ptr::new(NAME),
                Ptr::new(0),
                0x9000_0000, // WS_POPUP | WS_VISIBLE
                0,
                0,
                CW::from_abi(640),
                CW::from_abi(480),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!h.is_null());
            // The legacy path: no creation messages reached the procedure, and that is reported.
            assert!(!log.borrow().contains(&WM_SIZE), "{:x?}", log.borrow());
            assert_eq!(site(), 1, "{:?}", crate::faked::snapshot());
        },
    );
}
