//! A DirectSound device holds the multithreaded apartment while it exists, so a thread that never
//! called CoInitialize(Ex) is in it implicitly; an object not yet initialized doesn't, and the
//! last Release lets it go. Ported from Wine's dlls/dsound/tests/dsound.c (lines 2160-2196):
//! APTTYPE_MTA with APTTYPEQUALIFIER_IMPLICIT_MTA, else CO_E_NOTINITIALIZED.

use super::*;
use crate::test_util::{context, in_own_process};

const DS: u32 = 0x2100;
const CO_E_NOTINITIALIZED: u32 = 0x8004_01f0;
const APTTYPE_MTA: u32 = 1;
const APTTYPEQUALIFIER_IMPLICIT_MTA: u32 = 1;

/// CoGetApartmentType on a thread outside any apartment: (result, type, qualifier).
fn other_thread(ctx: &mut Context) -> (u32, u32, u32) {
    let (ty, q) = (0x2200, 0x2204);
    ctx.thread_id = 0x777;
    let hr = crate::ole32::CoGetApartmentType(ctx, ty, q);
    (hr, ctx.memory.read::<u32>(ty), ctx.memory.read::<u32>(q))
}

#[test]
fn device_holds_the_mta() {
    in_own_process(concat!(module_path!(), "::device_holds_the_mta"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        init();
        // CoCreateInstance: not initialized, no MTA.
        device::register(DS, false);
        assert_eq!(other_thread(ctx).0, CO_E_NOTINITIALIZED);
        assert!(device::initialize(DS));
        let implicit = (DS_OK, APTTYPE_MTA, APTTYPEQUALIFIER_IMPLICIT_MTA);
        assert_eq!(other_thread(ctx), implicit);
        assert_eq!(device::release(DS), 0);
        assert_eq!(other_thread(ctx).0, CO_E_NOTINITIALIZED);
        // DirectSoundCreate: initialized from the start.
        device::register(DS, true);
        assert_eq!(other_thread(ctx), implicit);
        assert_eq!(device::release(DS), 0);
        assert_eq!(other_thread(ctx).0, CO_E_NOTINITIALIZED);
    });
}
