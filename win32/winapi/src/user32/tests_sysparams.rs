//! SystemParametersInfoA/W (A2-03): NONCLIENTMETRICS, ICONMETRICS, MINIMIZEDMETRICS,
//! cbSize validation, GetSystemMetrics/GetDoubleClickTime sync, and SPIF_SENDCHANGE broadcast.

use crate::{
    FromABIParam, Ptr, RECT,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const SPIF_SENDCHANGE: u32 = 2;
const WM_SETTINGCHANGE: u32 = 0x001a;
const WM_NCCREATE: u32 = 0x0081;

#[test]
fn sysparams_metrics_roundtrip_and_sync() {
    in_own_process(
        concat!(module_path!(), "::sysparams_metrics_roundtrip_and_sync"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;

            // NONCLIENTMETRICSA: rejects bad cbSize, round-trips 340 and 344, syncs GetSystemMetrics.
            let ncm = 0x1_0000;
            ctx.memory.write::<u32>(ncm, 12);
            assert!(!SystemParametersInfoA(ctx, 41, 0, ncm, 0));
            assert_eq!(crate::kernel32::last_error(), 87);

            ctx.memory.write::<u32>(ncm, 340);
            assert!(SystemParametersInfoA(ctx, 41, 340, ncm, 0));
            assert_eq!(ctx.memory.read::<i32>(ncm + 4), 1); // iBorderWidth
            assert_eq!(ctx.memory.read::<i32>(ncm + 8), 16); // iScrollWidth
            ctx.memory.write::<i32>(ncm + 4, 2); // iBorderWidth = 2 -> SM_CXFRAME = 5
            ctx.memory.write::<i32>(ncm + 8, 22);
            ctx.memory.write::<i32>(ncm + 20, 20); // iCaptionHeight = 20 -> SM_CYCAPTION = 21
            assert!(SystemParametersInfoA(ctx, 42, 340, ncm, 0));
            assert_eq!(GetSystemMetrics(ctx, 2), 22); // SM_CXVSCROLL
            assert_eq!(GetSystemMetrics(ctx, 4), 21); // SM_CYCAPTION
            assert_eq!(GetSystemMetrics(ctx, 32), 5); // SM_CXFRAME
            assert_eq!(GetSystemMetrics(ctx, 29), 31); // SM_CYMIN = 21 + 2 * 5
            assert_eq!(GetSystemMetrics(ctx, 58), 26); // SM_CYMINIMIZED = 21 + 5
            assert_eq!(
                GetSystemMetrics(ctx, 61) - 2 * GetSystemMetrics(ctx, 32),
                GetSystemMetrics(ctx, 16)
            ); // SM_CXFULLSCREEN == SM_CXMAXIMIZED - 2 * SM_CXFRAME
            assert_eq!(
                GetSystemMetrics(ctx, 59),
                GetSystemMetrics(ctx, 0) + 4 + 2 * GetSystemMetrics(ctx, 32)
            ); // SM_CXMAXTRACK
            assert_eq!(
                GetSystemMetrics(ctx, 60),
                GetSystemMetrics(ctx, 1) + 4 + 2 * GetSystemMetrics(ctx, 33)
            ); // SM_CYMAXTRACK

            // MINIMIZEDMETRICS round-trip & sync.
            let mm = 0x1_0400;
            ctx.memory.write::<u32>(mm, 20);
            assert!(SystemParametersInfoA(ctx, 43, 20, mm, 0));
            ctx.memory.write::<i32>(mm + 4, 180);
            ctx.memory.write::<i32>(mm + 8, 2);
            ctx.memory.write::<i32>(mm + 12, 3);
            ctx.memory.write::<i32>(mm + 16, 5);
            assert!(SystemParametersInfoA(ctx, 44, 20, mm, 0));
            assert_eq!(GetSystemMetrics(ctx, 56), 5); // SM_ARRANGE
            assert_eq!(GetSystemMetrics(ctx, 57), 186); // SM_CXMINIMIZED

            // ICONMETRICS round-trip & sync.
            let im = 0x1_0500;
            ctx.memory.write::<u32>(im, 76);
            assert!(SystemParametersInfoA(ctx, 45, 76, im, 0));
            ctx.memory.write::<i32>(im + 4, 90);
            ctx.memory.write::<i32>(im + 8, 88);
            assert!(SystemParametersInfoA(ctx, 46, 76, im, 0));
            assert_eq!(GetSystemMetrics(ctx, 38), 90); // SM_CXICONSPACING
            assert_eq!(GetSystemMetrics(ctx, 39), 88); // SM_CYICONSPACING

            // SPI_SETDOUBLECLICKTIME / SPI_SETMOUSEBUTTONSWAP sync.
            assert!(SystemParametersInfoA(ctx, 32, 333, 0, 0));
            assert_eq!(GetDoubleClickTime(ctx), 333);
            assert!(SystemParametersInfoA(ctx, 33, 1, 0, 0));
            assert_eq!(GetSystemMetrics(ctx, 23), 1);

            // SPI_SETWORKAREA / SPI_GETWORKAREA.
            let wa = 0x1_0600;
            Ptr::new(wa).write(
                &mut ctx.memory,
                RECT {
                    left: 10,
                    top: 20,
                    right: 500,
                    bottom: 400,
                },
            );
            assert!(SystemParametersInfoA(ctx, 47, 0, wa, 0));
            let wa_out = 0x1_0620;
            assert!(SystemParametersInfoA(ctx, 48, 0, wa_out, 0));
            assert_eq!(
                Ptr::<RECT>::new(wa_out).read(&ctx.memory).unwrap(),
                RECT {
                    left: 10,
                    top: 20,
                    right: 500,
                    bottom: 400,
                }
            );

            // SPIF_SENDCHANGE broadcasts WM_SETTINGCHANGE with wParam == action.
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let sc = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, _addr, a| {
                    if a[1] == WM_SETTINGCHANGE {
                        sc.borrow_mut().push(a[2]);
                    }
                    ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                }))
            });
            let cname = 0x1_0700;
            crate::guest::write_bytes(&mut ctx.memory, cname, b"SpiNotifyCls\0");
            let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, cname, 0];
            ctx.memory.write(0x1_0780, wcx);
            assert_ne!(RegisterClassExA(ctx, 0x1_0780), 0);
            let w = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cname),
                Ptr::new(0),
                0x8000_0000,
                0,
                0,
                CW::from_abi(10),
                CW::from_abi(10),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!w.is_null());
            assert!(SystemParametersInfoA(ctx, 2, 0, 0, SPIF_SENDCHANGE));
            assert_eq!(*seen.borrow(), vec![2]);
        },
    );
}
