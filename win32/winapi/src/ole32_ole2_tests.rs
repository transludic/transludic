//! OleInitialize, OleUninitialize and ReleaseStgMedium.
//!
//! - ole_initialize_init_counting is ported from Wine's dlls/ole32/tests/compobj.c
//!   test_OleInitialize_InitCounting. Wine checks whether the apartment is still there with
//!   CoCreateInstance(CLSID_InternetZoneManager), a class we don't have, so here
//!   CoGetApartmentType answers the same question: S_OK inside an apartment and
//!   CO_E_NOTINITIALIZED outside one.
//! - release_stg_medium_null is Wine's dlls/ole32/tests/ole2.c test_ReleaseStgMedium.
//! - The other ReleaseStgMedium tests check what Wine's dlls/ole32/ole2.c ReleaseStgMedium
//!   does. Wine's tests only call it on media they got back from data caches. Per tymed:
//!   - HGLOBAL and GDI are freed unless pUnkForRelease is set;
//!   - ISTREAM and ISTORAGE are always Released;
//!   - afterwards tymed is TYMED_NULL, and pUnkForRelease is Released and set to NULL.

use super::*;
use crate::test_util::{CALLBACK_1, CALLBACK_3, ON_CALLBACK, context, in_own_process};

const RPC_E_CHANGED_MODE: u32 = 0x8001_0106;
const CO_E_NOTINITIALIZED: u32 = 0x8004_01f0;
const COINIT_MULTITHREADED: u32 = 0;
const TYPE: u32 = 0x2000;
const QUAL: u32 = 0x2004;

fn in_apartment(ctx: &mut Context) -> u32 {
    CoGetApartmentType(ctx, TYPE, QUAL)
}

#[test]
fn ole_initialize_init_counting() {
    in_own_process(
        concat!(module_path!(), "::ole_initialize_init_counting"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;

            // 1. OleInitialize fails, OleUninitialize is still called: the apartment stays.
            assert_eq!(CoInitializeEx(ctx, 0, COINIT_MULTITHREADED), S_OK);
            assert_eq!(OleInitialize(ctx, 0), RPC_E_CHANGED_MODE);
            OleUninitialize(ctx);
            assert_eq!(in_apartment(ctx), S_OK);
            CoUninitialize(ctx);

            // 2. Extra OleUninitialize calls: the apartment stays until CoUninitialize.
            assert_eq!(CoInitialize(ctx, 0), S_OK);
            assert_eq!(OleInitialize(ctx, 0), S_OK);
            OleUninitialize(ctx);
            OleUninitialize(ctx);
            OleUninitialize(ctx);
            assert_eq!(in_apartment(ctx), S_OK);
            CoUninitialize(ctx);
            assert_eq!(in_apartment(ctx), CO_E_NOTINITIALIZED);

            // 3. CoUninitialize doesn't undo OleInitialize's own count.
            assert_eq!(CoInitialize(ctx, 0), S_OK);
            assert_eq!(OleInitialize(ctx, 0), S_OK);
            CoUninitialize(ctx);
            CoUninitialize(ctx);
            assert_eq!(in_apartment(ctx), CO_E_NOTINITIALIZED);
            // "native OleInit returns S_FALSE as if Ole is considered initialized"
            assert_eq!(OleInitialize(ctx, 0), S_FALSE);
            OleUninitialize(ctx);
        },
    );
}

/// Every OleInitialize after the first on a thread is S_FALSE. Each OleUninitialize undoes one
/// OleInitialize and its CoInitializeEx, so the apartment ends with the last one.
// Wine: dlls/ole32/ole2.c OleInitialize (ole_inits) and OleUninitialize
#[test]
fn ole_initialize_nested() {
    in_own_process(concat!(module_path!(), "::ole_initialize_nested"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        assert_eq!(OleInitialize(ctx, 0), S_OK);
        assert_eq!(OleInitialize(ctx, 0), S_FALSE);
        assert_eq!(in_apartment(ctx), S_OK);
        assert_eq!(ctx.memory.read::<u32>(TYPE), 3); // APTTYPE_MAINSTA
        OleUninitialize(ctx);
        assert_eq!(in_apartment(ctx), S_OK);
        OleUninitialize(ctx);
        assert_eq!(in_apartment(ctx), CO_E_NOTINITIALIZED);
    });
}

const MED: u32 = 0x2100;
const UNK: u32 = 0x3000;
const UNK_VTBL: u32 = 0x3100;
const STM: u32 = 0x3200;
const STM_VTBL: u32 = 0x3300;

const ERROR_NOACCESS: u32 = 998;
const TYMED_NULL: u32 = 0;
const TYMED_HGLOBAL: u32 = 1;
const TYMED_ISTREAM: u32 = 4;
const TYMED_ISTORAGE: u32 = 8;
const TYMED_GDI: u32 = 16;

/// Two guest objects, UNK and STM, whose Release (CALLBACK_1) records `this`.
fn objects(ctx: &mut Context) -> std::rc::Rc<std::cell::RefCell<Vec<u32>>> {
    for (obj, vtbl) in [(UNK, UNK_VTBL), (STM, STM_VTBL)] {
        ctx.memory.write::<u32>(obj, vtbl);
        for (i, f) in [CALLBACK_3, CALLBACK_1, CALLBACK_1].iter().enumerate() {
            ctx.memory.write::<u32>(vtbl + 4 * i as u32, *f);
        }
    }
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let s = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
            assert_eq!(addr, CALLBACK_1, "only Release is called");
            s.borrow_mut().push(a[0]);
            ctx.cpu.regs.eax = 0;
        }))
    });
    seen
}

fn medium(ctx: &mut Context, tymed: u32, handle: u32, unk: u32) {
    ctx.memory.write::<[u32; 3]>(MED, [tymed, handle, unk]);
}

#[test]
fn release_stg_medium_null() {
    let mut ctx = context();
    ReleaseStgMedium(&mut ctx, 0);
}

#[test]
fn release_stg_medium_hglobal() {
    in_own_process(
        concat!(module_path!(), "::release_stg_medium_hglobal"),
        || {
            let mut ctx = crate::test_util::context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20000, 0x10000);
            let ctx = &mut ctx;
            let seen = objects(ctx);

            // No pUnkForRelease: the HGLOBAL is freed.
            let h = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::MOVEABLE, 16);
            assert!(crate::kernel32::is_moveable(h));
            medium(ctx, TYMED_HGLOBAL, h, 0);
            ReleaseStgMedium(ctx, MED);
            // GlobalFree forgot the moveable handle (where Wine's GlobalLock of it is NULL).
            assert!(!crate::kernel32::is_moveable(h), "freed");
            assert_eq!(ctx.memory.read::<[u32; 3]>(MED), [TYMED_NULL, h, 0]);
            assert!(seen.borrow().is_empty());

            // With one: the HGLOBAL is the releaser's; it alone is Released.
            let h = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::MOVEABLE, 16);
            medium(ctx, TYMED_HGLOBAL, h, UNK);
            ReleaseStgMedium(ctx, MED);
            assert!(crate::kernel32::is_moveable(h), "not freed");
            assert_eq!(ctx.memory.read::<[u32; 3]>(MED), [TYMED_NULL, h, 0]);
            assert_eq!(*seen.borrow(), [UNK]);
        },
    );
}

#[test]
fn release_stg_medium_interfaces() {
    in_own_process(
        concat!(module_path!(), "::release_stg_medium_interfaces"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = objects(ctx);

            // The stream or storage is Released whether or not there is a pUnkForRelease,
            // and before it.
            medium(ctx, TYMED_ISTREAM, STM, UNK);
            ReleaseStgMedium(ctx, MED);
            assert_eq!(*seen.borrow(), [STM, UNK]);
            assert_eq!(ctx.memory.read::<[u32; 3]>(MED), [TYMED_NULL, STM, 0]);

            seen.borrow_mut().clear();
            medium(ctx, TYMED_ISTORAGE, STM, 0);
            ReleaseStgMedium(ctx, MED);
            assert_eq!(*seen.borrow(), [STM]);

            // A NULL stream: nothing to Release.
            seen.borrow_mut().clear();
            medium(ctx, TYMED_ISTREAM, 0, 0);
            ReleaseStgMedium(ctx, MED);
            assert!(seen.borrow().is_empty());
            assert_eq!(ctx.memory.read::<u32>(MED), TYMED_NULL);

            // An unknown tymed: only pUnkForRelease.
            medium(ctx, 0x1234, STM, UNK);
            ReleaseStgMedium(ctx, MED);
            assert_eq!(*seen.borrow(), [UNK]);
            assert_eq!(ctx.memory.read::<[u32; 3]>(MED), [TYMED_NULL, STM, 0]);
        },
    );
}

#[test]
fn release_stg_medium_gdi() {
    in_own_process(concat!(module_path!(), "::release_stg_medium_gdi"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let brush = crate::gdi32::CreateSolidBrush(
            ctx,
            <crate::gdi32::COLORREF as crate::FromABIParam>::from_abi(0x123456),
        );
        let raw = brush.to_raw();
        assert_ne!(crate::gdi32::GetObjectType(ctx, brush), 0);
        medium(ctx, TYMED_GDI, raw, 0);
        ReleaseStgMedium(ctx, MED);
        assert_eq!(crate::gdi32::GetObjectType(ctx, brush), 0, "deleted");
        assert_eq!(ctx.memory.read::<u32>(MED), TYMED_NULL);
    });
}

/// A STGMEDIUM in the null page (Windows faults reading it) is neither freed nor Released: it
/// fails as a bad pointer, every call (issue 1410).
#[test]
fn release_stg_medium_null_page() {
    in_own_process(
        concat!(module_path!(), "::release_stg_medium_null_page"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let seen = objects(ctx);
            const LOW: u32 = 0x800;
            ctx.memory.write::<[u32; 3]>(LOW, [TYMED_ISTREAM, STM, UNK]);
            crate::kernel32::SetLastError(ctx, 0);
            ReleaseStgMedium(ctx, LOW);
            ReleaseStgMedium(ctx, LOW);
            assert!(seen.borrow().is_empty(), "nothing Released");
            assert_eq!(ctx.memory.read::<[u32; 3]>(LOW), [TYMED_ISTREAM, STM, UNK]);
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_NOACCESS);
        },
    );
}

/// TYMED_FILE whose lpszFileName is a bad pointer: no DeleteFileW or CoTaskMemFree of it (a bad
/// pointer, ERROR_NOACCESS); the medium is still reset (issue 1410).
#[test]
fn release_stg_medium_file_bad_name() {
    in_own_process(
        concat!(module_path!(), "::release_stg_medium_file_bad_name"),
        || {
            let mut ctx = crate::test_util::context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20000, 0x10000);
            let ctx = &mut ctx;
            const TYMED_FILE: u32 = 2;
            for name in [0x10, 0xffff_fff0] {
                medium(ctx, TYMED_FILE, name, 0);
                crate::kernel32::SetLastError(ctx, 0);
                ReleaseStgMedium(ctx, MED);
                assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_NOACCESS);
                assert_eq!(ctx.memory.read::<[u32; 3]>(MED), [TYMED_NULL, name, 0]);
            }
        },
    );
}
