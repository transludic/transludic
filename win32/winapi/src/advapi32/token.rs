//! Impersonation (ImpersonateSelf, RevertToSelf: whether a thread has a token for
//! OpenThreadToken), MapGenericMask and GetNamedSecurityInfoA, in the security model of
//! advapi32.rs: one user, an administrator, granted whatever it asks for.

use runtime::Context;
use std::sync::Mutex;

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOACCESS: u32 = 998;
const INVALID_FILE_ATTRIBUTES: u32 = !0;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;

/// Threads (by id) impersonating themselves.
static IMPERSONATING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn impersonating() -> std::sync::MutexGuard<'static, Vec<u32>> {
    IMPERSONATING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the calling thread has an impersonation token (ImpersonateSelf without RevertToSelf).
pub(super) fn has_thread_token(ctx: &Context) -> bool {
    impersonating().contains(&ctx.thread_id)
}

/// ImpersonateSelf: the calling thread gets a copy of the process token. TRUE.
// provenance: wine-informed dlls/kernelbase/security.c ImpersonateSelf
// Wine: dlls/kernelbase/security.c ImpersonateSelf (RtlImpersonateSelf); dlls/advapi32/tests/security.c test_AccessCheck
#[win32_derive::dllexport]
pub fn ImpersonateSelf(ctx: &mut Context, ImpersonationLevel: u32) -> bool {
    let _ = ImpersonationLevel;
    let mut threads = impersonating();
    if !threads.contains(&ctx.thread_id) {
        threads.push(ctx.thread_id);
    }
    true
}

/// RevertToSelf: the calling thread drops its impersonation token, if any. TRUE.
// provenance: wine-informed dlls/kernelbase/security.c RevertToSelf
// Wine: dlls/kernelbase/security.c RevertToSelf (SetThreadToken(NULL, 0)); dlls/advapi32/tests/security.c test_AccessCheck
#[win32_derive::dllexport]
pub fn RevertToSelf(ctx: &mut Context) -> bool {
    impersonating().retain(|&t| t != ctx.thread_id);
    true
}

/// MapGenericMask: each generic right in *AccessMask adds the mapping's specific rights, and the
/// generic bits are cleared.
// provenance: wine-informed dlls/ntdll/sec.c RtlMapGenericMask
// Wine: dlls/kernelbase/security.c MapGenericMask (RtlMapGenericMask)
#[win32_derive::dllexport]
pub fn MapGenericMask(ctx: &mut Context, AccessMask: u32, GenericMapping: u32) {
    let (Some(mask), Some(map)) = (
        crate::guest::user_bytes(&ctx.memory, AccessMask, 4),
        crate::guest::user_bytes(&ctx.memory, GenericMapping, 16),
    ) else {
        crate::guest::bad_pointer("MapGenericMask", AccessMask);
        return;
    };
    let word = |b: &[u8], i: usize| {
        b.get(i..)
            .and_then(|w| w.first_chunk::<4>())
            .map_or(0, |w| u32::from_le_bytes(*w))
    };
    let mapped = map_generic(word(mask, 0), [0, 4, 8, 12].map(|i| word(map, i)));
    if !crate::guest::write_user(&mut ctx.memory, AccessMask, &mapped.to_le_bytes()) {
        crate::guest::bad_pointer("MapGenericMask", AccessMask);
    }
}

/// RtlMapGenericMask on a value: `map` is GENERIC_MAPPING (read, write, execute, all).
pub(super) fn map_generic(mut mask: u32, map: [u32; 4]) -> u32 {
    for (bit, rights) in [GENERIC_READ, GENERIC_WRITE, GENERIC_EXECUTE, GENERIC_ALL]
        .into_iter()
        .zip(map)
    {
        if mask & bit != 0 {
            mask |= rights;
        }
    }
    mask & !(GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL)
}

/// GetNamedSecurityInfoA. Arguments are checked as Wine checks them (ERROR_INVALID_PARAMETER);
/// a file that doesn't exist is GetFileAttributes' error. Then every object has the same
/// descriptor: the Administrators group as owner and group and a NULL DACL (full access for
/// everyone), the model AccessCheck grants by, in one LocalAlloc block the caller frees with
/// LocalFree (faked: Wine reads the object's real descriptor).
// provenance: wine-informed dlls/advapi32/security.c GetNamedSecurityInfoW
// Wine: dlls/advapi32/security.c GetNamedSecurityInfoA, GetNamedSecurityInfoW (parameter checks)
#[win32_derive::dllexport]
pub fn GetNamedSecurityInfoA(
    ctx: &mut Context,
    pObjectName: u32,
    ObjectType: u32,
    SecurityInfo: u32,
    ppsidOwner: u32,
    ppsidGroup: u32,
    ppDacl: u32,
    ppSacl: u32,
    ppSecurityDescriptor: u32,
) -> u32 {
    const OWNER: u32 = 1;
    const GROUP: u32 = 2;
    const DACL: u32 = 4;
    const SACL: u32 = 8;
    const SE_FILE_OBJECT: u32 = 1;
    let any_out = ppsidOwner | ppsidGroup | ppDacl | ppSacl | ppSecurityDescriptor;
    if pObjectName == 0 || any_out == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if ppSecurityDescriptor == 0
        && ((SecurityInfo & OWNER != 0 && ppsidOwner == 0)
            || (SecurityInfo & GROUP != 0 && ppsidGroup == 0)
            || (SecurityInfo & DACL != 0 && ppDacl == 0)
            || (SecurityInfo & SACL != 0 && ppSacl == 0))
    {
        return ERROR_INVALID_PARAMETER;
    }
    if ObjectType == SE_FILE_OBJECT
        && crate::kernel32::GetFileAttributesA(ctx, crate::ptr::Ptr::new(pObjectName))
            == INVALID_FILE_ATTRIBUTES
    {
        return crate::kernel32::GetLastError(ctx);
    }
    crate::faked::faked!(
        "advapi32",
        "GetNamedSecurityInfoA: Administrators owner/group and a NULL DACL for every object (Wine reads its real descriptor)"
    );
    // Self-relative SECURITY_DESCRIPTOR (20 bytes), then two SIDs S-1-5-32-544 (16 bytes each).
    let sd = crate::kernel32::LocalAlloc(ctx, 0x40 /* LPTR */, 52);
    if sd == 0 {
        return crate::kernel32::GetLastError(ctx);
    }
    let admins: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x20, 2, 0, 0];
    let mut block = Vec::with_capacity(52);
    block.extend([1u8, 0]); // SECURITY_DESCRIPTOR_REVISION, Sbz1
    // SE_SELF_RELATIVE | SE_DACL_PRESENT (the DACL offset 0: a NULL DACL).
    block.extend(0x8004u16.to_le_bytes());
    for offset in [20u32, 36, 0, 0] {
        block.extend(offset.to_le_bytes()); // owner, group, SACL, DACL
    }
    block.extend(admins);
    block.extend(admins);
    let _ = crate::guest::write_user(&mut ctx.memory, sd, &block);
    let outs = [
        (ppsidOwner, sd.wrapping_add(20)),
        (ppsidGroup, sd.wrapping_add(36)),
        (ppDacl, 0),
        (ppSacl, 0),
        (ppSecurityDescriptor, sd),
    ];
    for (out, value) in outs {
        if out != 0 && !crate::guest::write_user(&mut ctx.memory, out, &value.to_le_bytes()) {
            crate::guest::bad_pointer("GetNamedSecurityInfoA", out);
            return ERROR_NOACCESS;
        }
    }
    0
}

#[cfg(test)]
#[path = "tests_token.rs"]
mod tests;
