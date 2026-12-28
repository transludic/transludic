//! d3d6's DDSCL_EXCLUSIVE subclasses the window as winapi ddraw's does (issue 1227; Wine's
//! dlls/ddraw/tests/ddraw1.c test_wndproc, which the conformance run's d3d6 variant runs on this
//! DirectDraw): ddraw's procedure while exclusive, the program's after DDSCL_NORMAL or the last
//! Release (both interfaces at 0), and only while the window's procedure is still ddraw's.

use super::*;
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, CALLBACK_A, CALLBACK_B, ON_CALLBACK, context_of, in_own_process},
    user32::{CreateWindowExA, GetWindowLongA, HWND, RegisterClassExA, SetWindowLongA},
};

const GWL_WNDPROC: i32 = -4;
const EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;
const NORMAL: u32 = 0x8;
const TEST_PROC: u32 = CALLBACK_4;
/// d3d6's DDrawWindowProc's address here: never called through it (CALLBACK_A takes 5 arguments).
const HOOK: u32 = CALLBACK_A;
/// Another procedure the program sets (Wine's DefWindowProcA; not 0, which SetWindowLong takes
/// as the class's procedure).
const OTHER: u32 = CALLBACK_B;
const OUT: u32 = 0x2010;

/// A context with a heap, "DDrawWindowProc" at HOOK, a table window (RegisterClassExA) whose
/// procedure is TEST_PROC, and d3d6's DirectDraw at (dd1, dd4).
fn setup() -> (runtime::Context, HWND, u32) {
    let mut owned = context_of(0x20_0000);
    let ctx = &mut owned;
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::kernel32::register_export(DLL, crate::ddraw::focus_window::EXPORT, HOOK);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, addr, a| {
            // HOOK (a five-argument callback, as OTHER is) stands for ddraw's procedure, which takes
            // four: messages user32 sends the subclassed window (SetCooperativeLevel's
            // activation) must not pop a fifth.
            if addr == HOOK || addr == OTHER {
                ctx.cpu.regs.esp -= 4;
            }
            ctx.cpu.regs.eax = u32::from(matches!(a[1], 0x81 | 0x13)); // WM_NCCREATE, WM_QUERYOPEN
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
    (owned, w, dd1)
}

#[test]
fn exclusive_mode_subclasses_the_window_as_wine() {
    in_own_process(
        concat!(
            module_path!(),
            "::exclusive_mode_subclasses_the_window_as_wine"
        ),
        || {
            let (mut ctx, w, dd1) = setup();
            let ctx = &mut ctx;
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

/// The exclusive window's WM_ACTIVATEAPP on d3d6 (round-1 review (a) and (b), as for ddraw's
/// activate_app_without_deactivation_changes_nothing and activate_app_restores_a_minimized_window):
/// the web host's activation with no deactivation before it doesn't set the program's mode again,
/// and an activation after a loss restores the minimized window and the mode.
#[test]
fn activate_app_only_after_deactivation_and_restores_the_window() {
    in_own_process(
        concat!(
            module_path!(),
            "::activate_app_only_after_deactivation_and_restores_the_window"
        ),
        || {
            let (mut ctx, w, dd1) = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), dd1);
            assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd1, 800, 600, 32), DD_OK);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd1, w.to_raw(), EXCLUSIVE_FULLSCREEN),
                DD_OK
            );
            let other = (1024, 768, 32);
            crate::user32::set_mode(Some(other));
            DDrawWindowProc(ctx, w.to_raw(), 0x001c, 1, 0); // WM_ACTIVATEAPP(TRUE), no FALSE
            assert_eq!(crate::user32::display_mode(), other);

            // d3d6's SetCooperativeLevel doesn't show the window; only a shown one is minimized.
            crate::user32::ShowWindow(ctx, w, 5); // SW_SHOW
            DDrawWindowProc(ctx, w.to_raw(), 0x001c, 0, 0);
            assert!(crate::user32::IsIconic(ctx, w));
            DDrawWindowProc(ctx, w.to_raw(), 0x001c, 1, 0);
            assert!(!crate::user32::IsIconic(ctx, w));
            assert_eq!(crate::user32::display_mode(), (800, 600, 32));
            assert_eq!(IDirectDraw::Release(ctx, dd1), 0);
        },
    );
}

/// Wine's ddraw1.c test_coop_level_mode_set_multi on d3d6 (issues 1566 and 1567): a
/// DirectDrawCreate while the object is alive makes another object; the Release that destroys
/// an object which set a mode puts the registry's mode back (ddraw_destroy ->
/// RestoreDisplayMode), unless another object holds exclusive mode (DDERR_NOEXCLUSIVEMODE: the
/// exclusive object's mode stays). The registry mode isn't 640x480, so a mode left over from
/// the second object shows.
#[test]
fn mode_restore_with_two_objects_as_wine() {
    in_own_process(
        concat!(module_path!(), "::mode_restore_with_two_objects_as_wine"),
        || {
            let (mut ctx, w, dd1) = setup();
            let ctx = &mut ctx;
            // The vtable of a further DirectDrawCreate's object (no export layout here).
            unsafe { IDirectDraw::VTABLE = 0x8100 };
            let (rw, rh, _) = crate::user32::registry_mode();
            let reg = (rw, rh);
            assert_ne!(reg, (640, 480));
            let screen = |ctx: &mut runtime::Context| {
                (
                    crate::user32::GetSystemMetrics(ctx, 0) as u32,
                    crate::user32::GetSystemMetrics(ctx, 1) as u32,
                )
            };
            let create = |ctx: &mut runtime::Context| {
                assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
                ctx.memory.read::<u32>(OUT)
            };
            let mode = |ctx: &mut runtime::Context, dd: u32, w: u32, h: u32| {
                assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, w, h, 32), DD_OK);
            };

            // ddraw1.c:3984-4012: the second object's Release restores the registry mode.
            let a = create(ctx);
            assert_eq!(a, dd1);
            mode(ctx, a, 800, 600);
            let b = create(ctx);
            assert_ne!(b, a);
            mode(ctx, b, 640, 480);
            assert_eq!(screen(ctx), (640, 480));
            assert_eq!(IDirectDraw::Release(ctx, b), 0);
            assert_eq!(screen(ctx), reg); // ddraw1.c:4005
            assert_eq!(IDirectDraw::Release(ctx, a), 0);
            assert_eq!(screen(ctx), reg);

            // ddraw1.c:4014-4044: regardless of release ordering.
            let a = create(ctx);
            mode(ctx, a, 800, 600);
            let b = create(ctx);
            mode(ctx, b, 640, 480);
            assert_eq!(IDirectDraw::Release(ctx, a), 0);
            assert_eq!(screen(ctx), reg); // ddraw1.c:4036
            assert_eq!(IDirectDraw::Release(ctx, b), 0);
            assert_eq!(screen(ctx), reg);

            // ddraw1.c:4080-4103: while the second object is exclusive, the first's Release
            // leaves its mode; the second's Release restores.
            let a = create(ctx);
            mode(ctx, a, 800, 600);
            let b = create(ctx);
            mode(ctx, b, 640, 480);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, b, w.to_raw(), EXCLUSIVE_FULLSCREEN),
                DD_OK
            );
            // ddraw1.c:4120: exclusive mode blocks mode setting on the other object.
            assert_eq!(
                IDirectDraw::SetDisplayMode(ctx, a, 800, 600, 32),
                DDERR_NOEXCLUSIVEMODE
            );
            assert_eq!(screen(ctx), (640, 480));
            assert_eq!(IDirectDraw::Release(ctx, a), 0);
            assert_eq!(screen(ctx), (640, 480)); // ddraw1.c:4095
            assert_eq!(IDirectDraw::Release(ctx, b), 0);
            assert_eq!(screen(ctx), reg); // ddraw1.c:4103
        },
    );
}
