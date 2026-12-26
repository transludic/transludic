//! CoRegisterClassObject and CoRevokeClassObject (issue 1342), ported from Wine's
//! dlls/ole32/tests/compobj.c test_CoRegisterClassObject (attribution only), plus the errors of
//! Wine's combase.c CoRegisterClassObject/CoRevokeClassObject, and CoGetClassObject and
//! CoCreateInstance reaching the registered object first.

use crate::ole32::{
    CoCreateInstance, CoGetClassObject, CoInitializeEx, CoRegisterClassObject, CoRevokeClassObject,
    CoUninitialize,
};
use crate::test_util::{CALLBACK_1, CALLBACK_3, CALLBACK_4, ON_CALLBACK, context, in_own_process};
use runtime::Context;

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const CO_E_NOTINITIALIZED: u32 = 0x8004_01f0;
const CO_E_OBJISREG: u32 = 0x8004_01fb;
const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
const COINIT_APARTMENTTHREADED: u32 = 2;
const CLSCTX_INPROC_SERVER: u32 = 1;
const CLSCTX_LOCAL_SERVER: u32 = 4;
const REGCLS_SINGLEUSE: u32 = 0;
const REGCLS_MULTIPLEUSE: u32 = 1;
const REGCLS_MULTI_SEPARATE: u32 = 2;

const RCLSID: u32 = 0x4000;
const RIID: u32 = 0x4010;
const PPV: u32 = 0x4020;
const COOKIE: u32 = 0x4024;
const FACTORY: u32 = 0x4100;
const VTABLE: u32 = 0x4110;
const OBJ: u32 = 0x4200;

type Calls = std::rc::Rc<std::cell::RefCell<Vec<u32>>>;

/// A class factory at FACTORY: QueryInterface (CALLBACK_3) hands back itself, AddRef and Release
/// (CALLBACK_1) count, CreateInstance (CALLBACK_4) makes OBJ. Returns the callbacks called.
fn setup() -> (Context, Calls) {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx.memory
        .write(VTABLE, [CALLBACK_3, CALLBACK_1, CALLBACK_1, CALLBACK_4, 0]);
    ctx.memory.write(FACTORY, VTABLE);
    // CLSID_WineOOPTest's stand-in.
    ctx.memory.write(RCLSID, [0x5au8; 16]);
    ctx.memory.write(RIID, [0x66u8; 16]);
    let calls: Calls = Default::default();
    let c = calls.clone();
    ON_CALLBACK.with(|cb| {
        *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, args| {
            c.borrow_mut().push(addr);
            ctx.cpu.regs.eax = match addr {
                CALLBACK_3 => {
                    ctx.memory.write::<u32>(args[2], args[0]);
                    0
                }
                CALLBACK_4 => {
                    ctx.memory.write::<u32>(args[3], OBJ);
                    0
                }
                _ => 1,
            };
        }))
    });
    (ctx, calls)
}

fn register(ctx: &mut Context, clsctx: u32, flags: u32) -> u32 {
    CoRegisterClassObject(ctx, RCLSID, FACTORY, clsctx, flags, COOKIE)
}

fn get(ctx: &mut Context) -> u32 {
    ctx.memory.write::<u32>(PPV, 0xdead_beef);
    CoGetClassObject(ctx, RCLSID, CLSCTX_INPROC_SERVER, 0, RIID, PPV)
}

/// compobj.c:1683-1741: every context and flag registers and revokes; a class registered in an
/// apartment that ended is gone.
#[test]
fn register_and_revoke_as_wine() {
    in_own_process(
        concat!(module_path!(), "::register_and_revoke_as_wine"),
        || {
            let (mut ctx, calls) = setup();
            assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), S_OK);
            for clsctx in [
                CLSCTX_INPROC_SERVER,
                CLSCTX_LOCAL_SERVER,
                CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER,
            ] {
                for flags in [REGCLS_SINGLEUSE, REGCLS_MULTIPLEUSE, REGCLS_MULTI_SEPARATE] {
                    ctx.memory.write::<u32>(COOKIE, 0);
                    assert_eq!(register(&mut ctx, clsctx, flags), S_OK, "{clsctx} {flags}");
                    let cookie = ctx.memory.read::<u32>(COOKIE);
                    assert_ne!(cookie, 0);
                    assert_eq!(CoRevokeClassObject(&mut ctx, cookie), S_OK);
                    assert_eq!(CoRevokeClassObject(&mut ctx, cookie), E_INVALIDARG);
                }
            }
            // Each registration AddRef'd the object, each revoke released it.
            assert_eq!(calls.borrow().len(), 18);
            assert!(calls.borrow().iter().all(|&a| a == CALLBACK_1));

            assert_eq!(
                register(&mut ctx, CLSCTX_INPROC_SERVER, REGCLS_SINGLEUSE),
                S_OK
            );
            CoUninitialize(&mut ctx);
            assert_eq!(calls.borrow().len(), 20, "the apartment's end released it");
            assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), S_OK);
            assert_eq!(get(&mut ctx), REGDB_E_CLASSNOTREG);
            CoUninitialize(&mut ctx);
        },
    );
}

/// compobj.c:1753-1773: a registered class's object is what CoGetClassObject gets (its
/// QueryInterface for the IID, with the lookup's AddRef released); CoCreateInstance has it make
/// the object.
#[test]
fn registered_object_is_found_first() {
    in_own_process(
        concat!(module_path!(), "::registered_object_is_found_first"),
        || {
            let (mut ctx, calls) = setup();
            assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), S_OK);
            assert_eq!(
                register(&mut ctx, CLSCTX_INPROC_SERVER, REGCLS_MULTIPLEUSE),
                S_OK
            );
            let cookie = ctx.memory.read::<u32>(COOKIE);
            calls.borrow_mut().clear();
            assert_eq!(get(&mut ctx), S_OK);
            assert_eq!(ctx.memory.read::<u32>(PPV), FACTORY);
            assert_eq!(*calls.borrow(), [CALLBACK_1, CALLBACK_3, CALLBACK_1]);

            ctx.memory.write::<u32>(PPV, 0xdead_beef);
            assert_eq!(
                CoCreateInstance(&mut ctx, RCLSID, 0, CLSCTX_INPROC_SERVER, RIID, PPV),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(PPV), OBJ);

            // Another context isn't served: a local-server request finds nothing.
            ctx.memory.write::<u32>(PPV, 0xdead_beef);
            assert_eq!(
                CoGetClassObject(&mut ctx, RCLSID, CLSCTX_LOCAL_SERVER, 0, RIID, PPV),
                REGDB_E_CLASSNOTREG
            );

            assert_eq!(CoRevokeClassObject(&mut ctx, cookie), S_OK);
            assert_eq!(get(&mut ctx), REGDB_E_CLASSNOTREG);
            CoUninitialize(&mut ctx);
        },
    );
}

/// Wine's combase.c CoRegisterClassObject: a NULL cookie or object E_INVALIDARG; outside any
/// apartment CO_E_NOTINITIALIZED (as CoRevokeClassObject); the same class twice
/// CO_E_OBJISREG, but S_OK (and no second entry) with REGCLS_MULTIPLEUSE.
#[test]
fn register_errors_as_wine() {
    in_own_process(concat!(module_path!(), "::register_errors_as_wine"), || {
        let (mut ctx, _) = setup();
        assert_eq!(
            register(&mut ctx, CLSCTX_INPROC_SERVER, REGCLS_SINGLEUSE),
            CO_E_NOTINITIALIZED
        );
        assert_eq!(CoRevokeClassObject(&mut ctx, 1), CO_E_NOTINITIALIZED);
        assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), S_OK);
        assert_eq!(
            CoRegisterClassObject(&mut ctx, RCLSID, FACTORY, 1, 0, 0),
            E_INVALIDARG
        );
        assert_eq!(
            CoRegisterClassObject(&mut ctx, RCLSID, 0, 1, 0, COOKIE),
            E_INVALIDARG
        );
        assert_eq!(
            register(&mut ctx, CLSCTX_INPROC_SERVER, REGCLS_SINGLEUSE),
            S_OK
        );
        let cookie = ctx.memory.read::<u32>(COOKIE);
        assert_eq!(
            register(&mut ctx, CLSCTX_INPROC_SERVER, REGCLS_SINGLEUSE),
            CO_E_OBJISREG
        );
        assert_eq!(ctx.memory.read::<u32>(COOKIE), 0);
        assert_eq!(
            register(&mut ctx, CLSCTX_INPROC_SERVER, REGCLS_MULTIPLEUSE),
            S_OK
        );
        assert_eq!(CoRevokeClassObject(&mut ctx, cookie), S_OK);
        assert_eq!(get(&mut ctx), REGDB_E_CLASSNOTREG);
        CoUninitialize(&mut ctx);
    });
}

const COINIT_MULTITHREADED: u32 = 0;

/// A multithreaded apartment that ends through its last CoDecrementMTAUsage-style hold
/// (a DirectSound device going, dsound_device.rs) takes its classes with it, as Wine's
/// apartment_release -> apartment_revoke_all_classes: the next MTA doesn't find them, and the
/// object is released (review of issue 1342, finding a).
#[test]
fn mta_ended_by_usage_revokes() {
    in_own_process(
        concat!(module_path!(), "::mta_ended_by_usage_revokes"),
        || {
            let (mut ctx, calls) = setup();
            assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_MULTITHREADED), S_OK);
            assert_eq!(
                register(&mut ctx, CLSCTX_INPROC_SERVER, REGCLS_MULTIPLEUSE),
                S_OK
            );
            crate::ole32::mta_usage(true);
            CoUninitialize(&mut ctx);
            assert_eq!(
                calls.borrow().len(),
                1,
                "the MTA lives on: still registered"
            );
            crate::ole32::mta_usage_release(&mut ctx);
            assert_eq!(
                *calls.borrow(),
                [CALLBACK_1, CALLBACK_1],
                "released immediately when the last MTA hold drops"
            );
            assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_MULTITHREADED), S_OK);
            assert_eq!(get(&mut ctx), REGDB_E_CLASSNOTREG);
            CoUninitialize(&mut ctx);
        },
    );
}

/// A thread that exits inside its apartment without CoUninitialize ends it (Wine: DLL_THREAD_DETACH,
/// com_cleanup_tlsdata -> apartment_release): its classes are revoked and released, and a later
/// thread with the same id starts afresh (review of issue 1342, finding b).
#[test]
fn thread_exit_revokes() {
    in_own_process(concat!(module_path!(), "::thread_exit_revokes"), || {
        let (mut ctx, calls) = setup();
        assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), S_OK);
        assert_eq!(
            CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED),
            1 /* S_FALSE */
        );
        assert_eq!(
            register(&mut ctx, CLSCTX_INPROC_SERVER, REGCLS_MULTIPLEUSE),
            S_OK
        );
        crate::ole32::thread_exiting(&mut ctx);
        assert_eq!(*calls.borrow(), [CALLBACK_1, CALLBACK_1], "released");
        // The same thread id again: a new apartment, without the old registrations.
        assert_eq!(CoInitializeEx(&mut ctx, 0, COINIT_APARTMENTTHREADED), S_OK);
        assert_eq!(get(&mut ctx), REGDB_E_CLASSNOTREG);
        CoUninitialize(&mut ctx);
    });
}
