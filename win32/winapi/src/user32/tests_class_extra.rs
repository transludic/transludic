use crate::{
    Ptr, gdi32,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::{
        CreateWindowExA, DefWindowProcA, DestroyWindow, GetClassWord, GetDC, HWND,
        RealGetWindowClassA, RealGetWindowClassW, RegisterClassExA, SetClassWord, UnregisterClassA,
    },
};

#[test]
fn real_get_window_class_set_class_word_and_class_dc_unregister() {
    in_own_process(
        concat!(
            module_path!(),
            "::real_get_window_class_set_class_word_and_class_dc_unregister"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            // The window procedure: DefWindowProcA.
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, a| {
                    ctx.cpu.regs.eax =
                        DefWindowProcA(ctx, HWND::from_raw(a[0]), a[1].try_into(), a[2], a[3]);
                }));
            });

            let cls_name_addr = 0x1_8000;
            crate::guest::write_bytes(&mut ctx.memory, cls_name_addr, b"TestClassExtra\0");
            // WNDCLASSEXA with CS_CLASSDC (0x40), CALLBACK_4 and 4 class bytes. (RegisterClassA
            // takes the single-window path here, which keeps no class record.)
            let wc_addr = 0x1_8100;
            ctx.memory.write::<[u32; 12]>(
                wc_addr,
                [
                    48,
                    0x40,
                    CALLBACK_4,
                    4,
                    0,
                    0x40_0000,
                    0,
                    0,
                    0,
                    0,
                    cls_name_addr,
                    0,
                ],
            );
            let atom = RegisterClassExA(ctx, wc_addr);
            assert_ne!(atom, 0);

            let w = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls_name_addr),
                Ptr::new(0),
                0x8000_0000, // WS_POPUP
                0,
                0,
                crate::FromABIParam::from_abi(50),
                crate::FromABIParam::from_abi(50),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!w.is_null());

            // RealGetWindowClassA and RealGetWindowClassW
            let buf_a = 0x1_8200;
            let len_a = RealGetWindowClassA(ctx, w, buf_a, 64);
            assert_eq!(len_a, 14);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, buf_a, 15).unwrap(),
                b"TestClassExtra\0"
            );

            let buf_w = 0x1_8300;
            let len_w = RealGetWindowClassW(ctx, w, buf_w, 64);
            assert_eq!(len_w, 14);
            assert_eq!(ctx.memory.read::<u16>(buf_w), u16::from(b'T'));
            assert_eq!(ctx.memory.read::<u16>(buf_w + 28), 0);

            // GetClassWord / SetClassWord
            assert_eq!(GetClassWord(ctx, w, -32), atom); // GCW_ATOM
            assert_eq!(GetClassWord(ctx, w, 0), 0);
            assert_eq!(SetClassWord(ctx, w, 0, 0x1234), 0);
            assert_eq!(GetClassWord(ctx, w, 0), 0x1234);
            assert_eq!(SetClassWord(ctx, w, 2, 0xabcd), 0);
            assert_eq!(GetClassWord(ctx, w, 2), 0xabcd);
            // Out-of-bounds offset fails with ERROR_INVALID_INDEX (1413).
            crate::kernel32::set_last_error(0);
            assert_eq!(SetClassWord(ctx, w, 3, 0x9999), 0);
            assert_eq!(crate::kernel32::last_error(), 1413);
            crate::kernel32::set_last_error(0);
            assert_eq!(SetClassWord(ctx, w, -32, 0x1111), 0);
            assert_eq!(crate::kernel32::last_error(), 1413);

            // CS_CLASSDC must be deleted when UnregisterClass succeeds (gdi32:dc line 934).
            let hdc = GetDC(ctx, w);
            assert!(!hdc.is_null());
            assert_eq!(
                gdi32::GetDeviceCaps(ctx, hdc, Ok(gdi32::GetDeviceCapsArg::TECHNOLOGY)),
                1 // DT_RASDISPLAY
            );
            DestroyWindow(ctx, w);
            // Before UnregisterClass, CS_CLASSDC is still valid.
            assert_eq!(
                gdi32::GetDeviceCaps(ctx, hdc, Ok(gdi32::GetDeviceCapsArg::TECHNOLOGY)),
                1
            );
            assert!(UnregisterClassA(ctx, cls_name_addr, 0x40_0000));
            // After UnregisterClass, CS_CLASSDC must be deleted so GetDeviceCaps fails (0).
            assert_eq!(
                gdi32::GetDeviceCaps(ctx, hdc, Ok(gdi32::GetDeviceCapsArg::TECHNOLOGY)),
                0
            );
        },
    );
}
