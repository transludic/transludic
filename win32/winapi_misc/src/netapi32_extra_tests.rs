// SPDX-License-Identifier: Apache-2.0
//! Unit tests for NetApiBuffer*, DsRole*, NetWksta*, and NetGetJoinInformation.

use super::*;

#[test]
fn netapi_buffers_ds_and_wksta() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::netapi_buffers_ds_and_wksta"),
        run_netapi_tests,
    );
}

fn run_netapi_tests() {
    let mut ctx = crate::test_util::context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);

    let out_ptr = 0x2000;
    let size_ptr = 0x2010;
    let extra_ptr = 0x2020;

    // NetApiBufferAllocate / Size / Reallocate / Free.
    crate::kernel32::set_last_error(0xdead_beef);
    assert_eq!(
        NetApiBufferAllocate(&mut ctx, 64, 0),
        ERROR_INVALID_PARAMETER
    );
    assert_eq!(crate::kernel32::last_error(), 0xdead_beef);

    assert_eq!(NetApiBufferAllocate(&mut ctx, 128, out_ptr), NERR_SUCCESS);
    let p = ctx.memory.read::<u32>(out_ptr);
    assert_ne!(p, 0);
    assert_eq!(NetApiBufferSize(&mut ctx, p, size_ptr), NERR_SUCCESS);
    assert_eq!(ctx.memory.read::<u32>(size_ptr), 128);

    assert_eq!(
        NetApiBufferReallocate(&mut ctx, p, 256, out_ptr),
        NERR_SUCCESS
    );
    let p2 = ctx.memory.read::<u32>(out_ptr);
    assert_ne!(p2, 0);
    assert_eq!(NetApiBufferSize(&mut ctx, p2, size_ptr), NERR_SUCCESS);
    assert_eq!(ctx.memory.read::<u32>(size_ptr), 256);

    assert_eq!(
        NetApiBufferReallocate(&mut ctx, p2, 0, out_ptr),
        NERR_SUCCESS
    );
    assert_eq!(ctx.memory.read::<u32>(out_ptr), 0);

    // Reallocate(NULL, 0, &out) writes NULL and succeeds without allocating.
    ctx.memory.write::<u32>(out_ptr, 0xdead_beef);
    assert_eq!(
        NetApiBufferReallocate(&mut ctx, 0, 0, out_ptr),
        NERR_SUCCESS
    );
    assert_eq!(ctx.memory.read::<u32>(out_ptr), 0);

    // Bad out pointer frees newly allocated buffer instead of leaking it.
    assert_eq!(
        NetApiBufferAllocate(&mut ctx, 64, 0xffff_fff0),
        ERROR_INVALID_PARAMETER
    );

    // 0-length buffer and NULL size check.
    assert_eq!(NetApiBufferAllocate(&mut ctx, 0, out_ptr), NERR_SUCCESS);
    let p0 = ctx.memory.read::<u32>(out_ptr);
    assert_eq!(NetApiBufferSize(&mut ctx, p0, size_ptr), NERR_SUCCESS);
    assert_eq!(NetApiBufferFree(&mut ctx, p0), NERR_SUCCESS);
    assert_eq!(
        NetApiBufferSize(&mut ctx, 0, size_ptr),
        ERROR_INVALID_PARAMETER
    );

    // L2: NetApiBufferFree validates via HeapFree so double-free and stray pointers do not
    // corrupt the process heap or cause two later allocations to alias.
    assert_eq!(NetApiBufferAllocate(&mut ctx, 48, out_ptr), NERR_SUCCESS);
    let dbl = ctx.memory.read::<u32>(out_ptr);
    assert_eq!(NetApiBufferFree(&mut ctx, dbl), NERR_SUCCESS);
    assert_eq!(NetApiBufferFree(&mut ctx, dbl), NERR_SUCCESS);
    assert_eq!(NetApiBufferFree(&mut ctx, 0x1234), NERR_SUCCESS);
    assert_eq!(NetApiBufferAllocate(&mut ctx, 48, out_ptr), NERR_SUCCESS);
    let a = ctx.memory.read::<u32>(out_ptr);
    assert_eq!(NetApiBufferAllocate(&mut ctx, 48, out_ptr), NERR_SUCCESS);
    let b = ctx.memory.read::<u32>(out_ptr);
    assert_ne!(
        a, b,
        "double NetApiBufferFree must not alias later allocations"
    );
    assert_eq!(NetApiBufferFree(&mut ctx, a), NERR_SUCCESS);
    assert_eq!(NetApiBufferFree(&mut ctx, b), NERR_SUCCESS);

    // L19: DsRoleGetPrimaryDomainInformation succeeds for level 1 and returns
    // ERROR_CALL_NOT_IMPLEMENTED with *Buffer == NULL for levels 2 and 3 (Wine dsrole.c).
    assert_eq!(
        DsRoleGetPrimaryDomainInformation(&mut ctx, 0, 1, 0),
        ERROR_INVALID_PARAMETER
    );
    assert_eq!(
        DsRoleGetPrimaryDomainInformation(&mut ctx, 0, 4, out_ptr),
        ERROR_INVALID_PARAMETER
    );
    assert_eq!(
        DsRoleGetPrimaryDomainInformation(&mut ctx, 0, 1, out_ptr),
        NERR_SUCCESS
    );
    let dp = ctx.memory.read::<u32>(out_ptr);
    assert_ne!(dp, 0);
    DsRoleFreeMemory(&mut ctx, dp);
    for level in [2u32, 3] {
        ctx.memory.write::<u32>(out_ptr, 0xdead_beef);
        assert_eq!(
            DsRoleGetPrimaryDomainInformation(&mut ctx, 0, level, out_ptr),
            ERROR_CALL_NOT_IMPLEMENTED
        );
        assert_eq!(ctx.memory.read::<u32>(out_ptr), 0);
    }

    // L28 + W12: bad output pointers return ERROR_INVALID_PARAMETER without leaking or leaving
    // a freed pointer in the caller's output variable, and without freeing OldBuffer first.
    assert_eq!(
        NetApiBufferSize(&mut ctx, p0, 0xffff_fff0),
        ERROR_INVALID_PARAMETER
    );
    ctx.memory.write::<u32>(out_ptr, 0xdead_beef);
    assert_eq!(
        NetGetJoinInformation(&mut ctx, 0, out_ptr, 0xffff_fff0),
        ERROR_INVALID_PARAMETER
    );
    assert_eq!(ctx.memory.read::<u32>(out_ptr), 0xdead_beef);
    assert_eq!(
        NetWkstaTransportEnum(&mut ctx, 0, 0, out_ptr, u32::MAX, size_ptr, 0xffff_fff0, 0),
        ERROR_INVALID_PARAMETER
    );
    assert_eq!(ctx.memory.read::<u32>(out_ptr), 0xdead_beef);

    // W12: NetApiBufferReallocate validates NewBuffer before freeing/moving OldBuffer, and
    // writes NULL to *NewBuffer on allocation failure (Wine dlls/netutils/main.c).
    assert_eq!(NetApiBufferAllocate(&mut ctx, 64, out_ptr), NERR_SUCCESS);
    let keep = ctx.memory.read::<u32>(out_ptr);
    assert_eq!(
        NetApiBufferReallocate(&mut ctx, keep, 0, 0xffff_fff0),
        ERROR_INVALID_PARAMETER
    );
    assert_eq!(
        NetApiBufferReallocate(&mut ctx, keep, 128, 0xffff_fff0),
        ERROR_INVALID_PARAMETER
    );
    assert_eq!(NetApiBufferSize(&mut ctx, keep, size_ptr), NERR_SUCCESS);
    assert_eq!(ctx.memory.read::<u32>(size_ptr), 64);

    ctx.memory.write::<u32>(out_ptr, 0xdead_beef);
    assert_ne!(
        NetApiBufferReallocate(&mut ctx, keep, 0x1000_0000, out_ptr),
        NERR_SUCCESS
    );
    assert_eq!(ctx.memory.read::<u32>(out_ptr), 0);
    assert_eq!(NetApiBufferFree(&mut ctx, keep), NERR_SUCCESS);

    // NetWkstaUserGetInfo (0, 1, 1101, invalid level).
    for level in [0u32, 1, 1101] {
        assert_eq!(
            NetWkstaUserGetInfo(&mut ctx, 0, level, out_ptr),
            NERR_SUCCESS
        );
        let up = ctx.memory.read::<u32>(out_ptr);
        assert_eq!(NetApiBufferSize(&mut ctx, up, size_ptr), NERR_SUCCESS);
        assert!(ctx.memory.read::<u32>(size_ptr) >= 6);
        assert_eq!(NetApiBufferFree(&mut ctx, up), NERR_SUCCESS);
    }
    assert_eq!(
        NetWkstaUserGetInfo(&mut ctx, 0, 10000, out_ptr),
        ERROR_INVALID_LEVEL
    );

    // NetWkstaTransportEnum parameter checks and valid call.
    assert_eq!(
        NetWkstaTransportEnum(&mut ctx, 0, 1, 0, u32::MAX, 0, extra_ptr, 0),
        ERROR_INVALID_LEVEL
    );
    assert_eq!(
        NetWkstaTransportEnum(&mut ctx, 0, 0, out_ptr, u32::MAX, size_ptr, 0, 0),
        RPC_X_NULL_REF_POINTER
    );
    assert_eq!(
        NetWkstaTransportEnum(&mut ctx, 0, 0, out_ptr, u32::MAX, size_ptr, extra_ptr, 0),
        NERR_SUCCESS
    );
    assert_eq!(ctx.memory.read::<u32>(size_ptr), 1);
    assert_eq!(ctx.memory.read::<u32>(extra_ptr), 1);
    let tp = ctx.memory.read::<u32>(out_ptr);
    assert_eq!(NetApiBufferFree(&mut ctx, tp), NERR_SUCCESS);

    // NetGetJoinInformation + NetpGetComputerName.
    assert_eq!(
        NetGetJoinInformation(&mut ctx, 0, 0, 0),
        ERROR_INVALID_PARAMETER
    );
    assert_eq!(
        NetGetJoinInformation(&mut ctx, 0, out_ptr, extra_ptr),
        NERR_SUCCESS
    );
    assert_eq!(ctx.memory.read::<u32>(extra_ptr), 2);
    let jp = ctx.memory.read::<u32>(out_ptr);
    assert_eq!(NetApiBufferFree(&mut ctx, jp), NERR_SUCCESS);
    assert_eq!(NetpGetComputerName(&mut ctx, out_ptr), NERR_SUCCESS);
    let cp = ctx.memory.read::<u32>(out_ptr);
    assert_eq!(NetApiBufferFree(&mut ctx, cp), NERR_SUCCESS);

    // W12: invented "THESEUS" and local "WORKGROUP" are logged through faked!.
    let snap = crate::faked::snapshot();
    assert!(snap.iter().any(|(_, a, w, n)| *a == "netapi32"
        && w.contains("NetpGetComputerName")
        && w.contains("THESEUS")
        && *n > 0));
    assert!(snap.iter().any(|(_, a, w, n)| *a == "netapi32"
        && w.contains("DsRoleGetPrimaryDomainInformation")
        && w.contains("WORKGROUP")
        && *n > 0));
}
