//! CoRegisterMessageFilter (issue 1862: MFC's AfxOleInit looked it up with GetProcAddress, got
//! NULL and called it), ported from Wine's dlls/ole32/tests/compobj.c
//! test_CoRegisterMessageFilter (attribution only), plus the filter's references as Wine's
//! combase.c CoRegisterMessageFilter and apartment.c apartment_release keep them.

use crate::ole32::{CoInitializeEx, CoRegisterMessageFilter, CoUninitialize};
use crate::test_util::{CALLBACK_1, ON_CALLBACK, context, in_own_process};
use runtime::Context;

const S_OK: u32 = 0;
const CO_E_NOT_SUPPORTED: u32 = 0x8000_4021;
const COINIT_MULTITHREADED: u32 = 0;
const COINIT_APARTMENTTHREADED: u32 = 2;

const PREV: u32 = 0x4000;
const VTABLE: u32 = 0x4110;
const FILTER: u32 = 0x4200;
const FILTER2: u32 = 0x4300;

type Calls = std::rc::Rc<std::cell::RefCell<Vec<u32>>>;

/// Two IMessageFilter objects (FILTER, FILTER2) whose AddRef and Release (both CALLBACK_1, the
/// one-argument stdcall callback) note their `this`: the steps below tell which one ran.
fn setup() -> (Context, Calls) {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    ctx.memory.write(VTABLE, [0u32, CALLBACK_1, CALLBACK_1]);
    ctx.memory.write(FILTER, VTABLE);
    ctx.memory.write(FILTER2, VTABLE);
    let calls: Calls = Default::default();
    let c = calls.clone();
    ON_CALLBACK.with(|cb| {
        *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, args| {
            assert_eq!(addr, CALLBACK_1);
            c.borrow_mut().push(args[0]);
            ctx.cpu.regs.eax = 1;
        }))
    });
    (ctx, calls)
}

/// The export GetProcAddress finds (MFC42's delay-load thunk for OLE32.DLL).
#[test]
fn is_a_builtin_export() {
    assert!(
        crate::BUILTIN_TABLE
            .iter()
            .any(|(n, _)| *n == "ole32::CoRegisterMessageFilter")
    );
}

/// compobj.c:1086-1123: outside any apartment and in the MTA CO_E_NOT_SUPPORTED with the
/// previous-filter pointer untouched; in an STA S_OK, the previous filter handed back.
#[test]
fn as_wine() {
    in_own_process(concat!(module_path!(), "::as_wine"), || {
        let (mut ctx, calls) = setup();
        ctx.memory.write::<u32>(PREV, 0xdead_beef);
        assert_eq!(
            CoRegisterMessageFilter(&mut ctx, FILTER, PREV),
            CO_E_NOT_SUPPORTED
        );
        assert_eq!(ctx.memory.read::<u32>(PREV), 0xdead_beef);

        assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_MULTITHREADED), S_OK);
        assert_eq!(
            CoRegisterMessageFilter(&mut ctx, FILTER, PREV),
            CO_E_NOT_SUPPORTED
        );
        assert_eq!(ctx.memory.read::<u32>(PREV), 0xdead_beef);
        CoUninitialize(&mut ctx);
        assert!(calls.borrow().is_empty(), "a refused filter isn't AddRef'd");

        assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), S_OK);
        assert_eq!(CoRegisterMessageFilter(&mut ctx, 0, 0), S_OK);
        ctx.memory.write::<u32>(PREV, 0xdead_beef);
        assert_eq!(CoRegisterMessageFilter(&mut ctx, 0, PREV), S_OK);
        assert_eq!(ctx.memory.read::<u32>(PREV), 0);
        assert_eq!(CoRegisterMessageFilter(&mut ctx, FILTER, PREV), S_OK);
        assert_eq!(ctx.memory.read::<u32>(PREV), 0);
        assert_eq!(*calls.borrow(), [FILTER], "AddRef'd");
        // NULL with no pointer for the previous one: that one is released.
        assert_eq!(CoRegisterMessageFilter(&mut ctx, 0, 0), S_OK);
        assert_eq!(*calls.borrow(), [FILTER, FILTER], "released");
        CoUninitialize(&mut ctx);
    });
}

/// The previous filter comes back (still referenced, the caller's to release); the one left
/// registered is released when the apartment ends, and the next apartment starts with none.
#[test]
fn previous_returned_and_released_at_apartment_end() {
    in_own_process(
        concat!(
            module_path!(),
            "::previous_returned_and_released_at_apartment_end"
        ),
        || {
            let (mut ctx, calls) = setup();
            assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), S_OK);
            assert_eq!(CoRegisterMessageFilter(&mut ctx, FILTER, 0), S_OK);
            assert_eq!(CoRegisterMessageFilter(&mut ctx, FILTER2, PREV), S_OK);
            assert_eq!(ctx.memory.read::<u32>(PREV), FILTER);
            assert_eq!(*calls.borrow(), [FILTER, FILTER2]);
            CoUninitialize(&mut ctx);
            assert_eq!(*calls.borrow(), [FILTER, FILTER2, FILTER2]);
            assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), S_OK);
            ctx.memory.write::<u32>(PREV, 0xdead_beef);
            assert_eq!(CoRegisterMessageFilter(&mut ctx, 0, PREV), S_OK);
            assert_eq!(ctx.memory.read::<u32>(PREV), 0);
            CoUninitialize(&mut ctx);
        },
    );
}
