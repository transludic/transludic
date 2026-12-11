//! d3d6's DDSCL_EXCLUSIVE subclasses the window as winapi ddraw's does (issue 1227; Wine's
//! dlls/ddraw/tests/ddraw1.c test_wndproc, which the conformance run's d3d6 variant runs on this
//! DirectDraw): ddraw's procedure while exclusive, the program's after DDSCL_NORMAL or the last
//! Release (both interfaces at 0), and only while the window's procedure is still ddraw's.

use super::*;
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, CALLBACK_A, ON_CALLBACK, context_of, in_own_process},
    user32::{CreateWindowExA, GetWindowLongA, HWND, RegisterClassExA, SetWindowLongA},
};

const GWL_WNDPROC: i32 = -4;
const EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;
const NORMAL: u32 = 0x8;
const TEST_PROC: u32 = CALLBACK_4;
/// d3d6's DDrawWindowProc's address here: never called through it (CALLBACK_A takes 5 arguments).
const HOOK: u32 = CALLBACK_A;
/// Another procedure the program sets (Wine's DefWindowProcA; 0 is DefWindowProc).
const OTHER: u32 = 0;
const OUT: u32 = 0x2010;

#[test]
fn exclusive_mode_subclasses_the_window_as_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::exclusive_mode_subclasses_the_window_as_wine"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            crate::kernel32::register_export(DLL, crate::ddraw::focus_window::EXPORT, HOOK);
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, addr, a| {
                    // HOOK (a five-argument callback) stands for ddraw's procedure, which takes
                    // four: messages user32 sends the subclassed window (SetCooperativeLevel's
                    // activation) must not pop a fifth.
                    if addr == HOOK {
                        ctx.cpu.regs.esp -= 4;
                    }
                    ctx.cpu.regs.eax = u32::from(a[1] == 0x81); // WM_NCCREATE
                }))
            });
            let name = 0x1_0400;
            crate::guest::write_bytes(&mut ctx.memory, name, b"d3d6_test_wndproc_wc\0");
            let wcx: [u32; 12] = [48, 0, TEST_PROC, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
            ctx.memory.write(0x1_0900, wcx);
            let _ = RegisterClassExA(ctx, 0x1_0900);
            let w = CreateWindowExA(
                ctx,
                0,
                Ptr::new(name),
                Ptr::new(0),
                0x00c0_0000,
                0,
                0,
                FromABIParam::from_abi(640),
                FromABIParam::from_abi(480),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            assert!(!w.is_null());
            let (dd1, dd4) = (0x3000, 0x3010);
            {
                let mut st = lock();
                st.ddraw1 = dd1;
                st.ddraw4 = dd4;
                st.refs.insert(dd1, 0);
                st.refs.insert(dd4, 0);
            }
            let proc_of = |ctx: &mut runtime::Context| GetWindowLongA(ctx, w, GWL_WNDPROC);
            let create = |ctx: &mut runtime::Context| {
                assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
                assert_eq!(ctx.memory.read::<u32>(OUT), dd1);
            };
            let scl = |ctx: &mut runtime::Context, flags: u32| {
                assert_eq!(
                    IDirectDraw::SetCooperativeLevel(ctx, dd1, w.to_raw(), flags),
                    DD_OK
                );
            };

            create(ctx);
            scl(ctx, EXCLUSIVE_FULLSCREEN);
            assert_eq!(proc_of(ctx), HOOK); // ddraw1.c:2600
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
            assert_eq!(proc_of(ctx), TEST_PROC);

            create(ctx);
            scl(ctx, NORMAL | 0x1);
            assert_eq!(proc_of(ctx), TEST_PROC);
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);

            create(ctx);
            scl(ctx, EXCLUSIVE_FULLSCREEN);
            assert_eq!(proc_of(ctx), HOOK); // ddraw1.c:2634
            scl(ctx, NORMAL);
            assert_eq!(proc_of(ctx), TEST_PROC);
            scl(ctx, EXCLUSIVE_FULLSCREEN);
            assert_eq!(SetWindowLongA(ctx, w, GWL_WNDPROC, OTHER), HOOK); // ddraw1.c:2645
            scl(ctx, NORMAL);
            assert_eq!(proc_of(ctx), OTHER);
            scl(ctx, EXCLUSIVE_FULLSCREEN);
            assert_eq!(SetWindowLongA(ctx, w, GWL_WNDPROC, HOOK), OTHER);
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
            assert_eq!(proc_of(ctx), TEST_PROC);

            create(ctx);
            scl(ctx, EXCLUSIVE_FULLSCREEN);
            assert_eq!(SetWindowLongA(ctx, w, GWL_WNDPROC, OTHER), HOOK); // ddraw1.c:2670
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
            assert_eq!(proc_of(ctx), OTHER);
        },
    );
}
