//! Window classes per module instance (issue 1450). A local class (no CS_GLOBALCLASS) belongs to
//! the instance that registered it: another module may register a local class of the same name,
//! GetClassInfo/CreateWindowEx/UnregisterClass find the class of the instance they're given (0:
//! CreateWindowEx and UnregisterClass take the first class found, the newest local one first;
//! GetClassInfo looks as user32, so only a global class), a global class is found from any
//! instance, and a local class may take a system class's name. Microsoft documents the lookup
//! order ("About Window Classes": application local, application global, system classes); the
//! cases are Wine's dlls/user32/tests/class.c test_instances, which pass on Windows.

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const MAIN: u32 = 0x40_0000;
const OTHER: u32 = 0x7c80_0000;
const NAME: u32 = 0x1_0000;
const MENU: u32 = 0x1_0100;
const WCX: u32 = 0x1_1000;
const OUT: u32 = 0x1_2000;
const CS_GLOBALCLASS: u32 = 0x4000;
const GCL_HMODULE: i32 = -16;
const GCL_STYLE: i32 = -26;

fn text(ctx: &mut runtime::Context, at: u32, s: &str) {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

/// RegisterClassExA of `name` for `inst` with menu name `menu` (its procedure: DefWindowProcA).
fn register(ctx: &mut runtime::Context, name: &str, inst: u32, style: u32, menu: &str) -> u16 {
    text(ctx, NAME, name);
    text(ctx, MENU, menu);
    let wcx: [u32; 12] = [48, style, CALLBACK_4, 0, 0, inst, 0, 0, 0, MENU, NAME, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX)
}

/// GetClassInfoA(inst, name): the class's menu name and the WNDCLASS's hInstance, or None.
fn info(ctx: &mut runtime::Context, inst: u32, name: &str) -> Option<(String, u32)> {
    text(ctx, NAME, name);
    if GetClassInfoA(ctx, inst, NAME, OUT) == 0 {
        return None;
    }
    let menu = ctx.memory.read::<u32>(OUT + 32);
    let menu = crate::user32::guestmem::str_a(&ctx.memory, menu).unwrap_or_default();
    Some((menu, ctx.memory.read::<u32>(OUT + 16)))
}

fn create(ctx: &mut runtime::Context, name: &str, inst: u32) -> HWND {
    text(ctx, NAME, name);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        0,
        0,
        0,
        CW::from_abi(0),
        CW::from_abi(0),
        HWND::null(),
        0,
        inst,
        Ptr::new(0),
    )
}

fn unregister(ctx: &mut runtime::Context, name: &str, inst: u32) -> bool {
    text(ctx, NAME, name);
    UnregisterClassA(ctx, NAME, inst)
}

fn last_error() -> u32 {
    crate::kernel32::last_error()
}

#[test]
fn local_classes_are_per_instance() {
    in_own_process(
        concat!(module_path!(), "::local_classes_are_per_instance"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(MAIN, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, a| {
                    let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                    ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
                }))
            });
            let n = "__test__";
            assert_ne!(register(ctx, n, MAIN, 3, "main_module"), 0);
            // Another module's local class of the same name (Windows: success).
            assert_ne!(
                register(ctx, n, OTHER, 3, "kernel32"),
                0,
                "err {}",
                last_error()
            );
            assert_eq!(info(ctx, OTHER, n), Some(("kernel32".into(), OTHER)));
            assert_eq!(info(ctx, MAIN, n), Some(("main_module".into(), MAIN)));
            // An instance in the same 64 KB as the module's finds its class.
            assert_eq!(
                info(ctx, MAIN + 0x1234, n).map(|i| i.0),
                Some("main_module".into())
            );
            // GetClassInfo(0) looks as user32: no local class.
            assert_eq!(info(ctx, 0, n), None);
            assert_eq!(last_error(), 1411); // ERROR_CLASS_DOES_NOT_EXIST
            // CreateWindowEx takes the class of its instance.
            let h = create(ctx, n, OTHER);
            assert!(!h.is_null());
            assert_eq!(GetClassLongA(ctx, h, GCL_HMODULE), OTHER);
            assert!(!unregister(ctx, n, OTHER));
            assert_eq!(last_error(), 1412); // ERROR_CLASS_HAS_WINDOWS
            assert!(DestroyWindow(ctx, h));
            assert!(unregister(ctx, n, OTHER));
            assert_eq!(info(ctx, OTHER, n), None);
            assert_eq!(info(ctx, MAIN, n).map(|i| i.0), Some("main_module".into()));

            // A null instance is the main module's: already registered.
            assert_eq!(register(ctx, n, 0, 3, "null"), 0);
            assert_eq!(last_error(), 1410); // ERROR_CLASS_ALREADY_EXISTS
            // The class's localness is fixed at registration: setting CS_GLOBALCLASS later
            // doesn't stop another module registering its own.
            let h = create(ctx, n, MAIN);
            SetClassLongA(ctx, h, GCL_STYLE, CS_GLOBALCLASS);
            assert_ne!(register(ctx, n, OTHER, 3, "kernel32"), 0);
            // CreateWindowEx with instance 0 takes the first class found: the newest local.
            let h2 = create(ctx, n, 0);
            assert_eq!(GetClassLongA(ctx, h2, GCL_HMODULE), OTHER);
            assert!(DestroyWindow(ctx, h2));
            assert!(unregister(ctx, n, OTHER));
            assert!(DestroyWindow(ctx, h));
            assert!(unregister(ctx, n, 0));
            assert!(!unregister(ctx, n, 0));
            assert_eq!(last_error(), 1411);

            // A global class is found from any instance, and blocks a local one of its name.
            assert_ne!(register(ctx, n, MAIN, CS_GLOBALCLASS, "main_module"), 0);
            assert_eq!(register(ctx, n, OTHER, CS_GLOBALCLASS, "kernel32"), 0);
            assert_eq!(last_error(), 1410);
            assert_eq!(info(ctx, OTHER, n), Some(("main_module".into(), OTHER)));
            assert_eq!(info(ctx, 0, n), Some(("main_module".into(), 0)));
            assert!(unregister(ctx, n, 0x8765_4321));

            // System classes: no global class of their name, but a local one is fine.
            assert_eq!(register(ctx, "BUTTON", MAIN, CS_GLOBALCLASS, "b"), 0);
            assert_eq!(last_error(), 1410);
            assert_ne!(register(ctx, "BUTTON", MAIN, 0, "button_main"), 0);
            assert_ne!(register(ctx, "BUTTON", OTHER, 0, "button_other"), 0);
            assert_eq!(
                info(ctx, MAIN, "BUTTON").map(|i| i.0),
                Some("button_main".into())
            );
            assert_eq!(
                info(ctx, OTHER, "BUTTON").map(|i| i.0),
                Some("button_other".into())
            );
            assert!(unregister(ctx, "BUTTON", OTHER));
            assert!(unregister(ctx, "BUTTON", MAIN));
            // The system class again; it can be unregistered, and then it's gone.
            assert_eq!(info(ctx, 0, "BUTTON").map(|i| i.1), Some(0));
            assert!(unregister(ctx, "BUTTON", 0x1234_5678));
            assert!(!unregister(ctx, "BUTTON", 0x8765_4321));
            assert_eq!(info(ctx, 0, "BUTTON"), None);
        },
    );
}
