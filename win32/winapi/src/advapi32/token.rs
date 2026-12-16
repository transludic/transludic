//! Impersonation (ImpersonateSelf, RevertToSelf: whether a thread has a token for
//! OpenThreadToken, at the level asked for), MapGenericMask and GetNamedSecurityInfoA, in the security model of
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

/// Threads (by id) impersonating themselves, with the impersonation level asked for.
static IMPERSONATING: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

/// SECURITY_IMPERSONATION_LEVEL's SecurityAnonymous.
pub(super) const SECURITY_ANONYMOUS: u32 = 0;

fn impersonating() -> std::sync::MutexGuard<'static, Vec<(u32, u32)>> {
    IMPERSONATING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The impersonation level of the calling thread's token (ImpersonateSelf without
/// RevertToSelf), or None when it has none.
pub(super) fn thread_token_level(ctx: &Context) -> Option<u32> {
    impersonating()
        .iter()
        .find(|&&(t, _)| t == ctx.thread_id)
        .map(|&(_, level)| level)
}

/// ImpersonateSelf: the calling thread gets a copy of the process token at ImpersonationLevel
/// (a later call replaces it). TRUE.
// provenance: wine-informed dlls/kernelbase/security.c ImpersonateSelf
// Wine: dlls/kernelbase/security.c ImpersonateSelf (RtlImpersonateSelf: the level is the token's); dlls/advapi32/tests/security.c test_AccessCheck, test_impersonation_level
#[win32_derive::dllexport]
pub fn ImpersonateSelf(ctx: &mut Context, ImpersonationLevel: u32) -> bool {
    let mut threads = impersonating();
    threads.retain(|&(t, _)| t != ctx.thread_id);
    threads.push((ctx.thread_id, ImpersonationLevel));
    true
}

/// RevertToSelf: the calling thread drops its impersonation token, if any. TRUE.
// provenance: wine-informed dlls/kernelbase/security.c RevertToSelf
// Wine: dlls/kernelbase/security.c RevertToSelf (SetThreadToken(NULL, 0)); dlls/advapi32/tests/security.c test_AccessCheck
#[win32_derive::dllexport]
pub fn RevertToSelf(ctx: &mut Context) -> bool {
    impersonating().retain(|&(t, _)| t != ctx.thread_id);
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
/// descriptor, holding only the parts SecurityInfo asks for: the Administrators group as owner
/// and group, and a DACL of one ACCESS_ALLOWED ACE granting Everyone FILE_ALL_ACCESS (0x1f01ff,
/// the access AccessCheck grants), in one LocalAlloc block the caller frees with LocalFree
/// (faked: Wine reads the object's real descriptor). Each output pointer given gets its part, or
/// NULL for a part not asked for (no SACL is ever returned), as Wine's GetSecurityInfo writes them.
// provenance: wine-informed dlls/advapi32/security.c GetNamedSecurityInfoW
// Wine: dlls/advapi32/security.c GetNamedSecurityInfoA, GetNamedSecurityInfoW (parameter checks), GetSecurityInfo (outputs: NULL, then the descriptor's part); dlls/advapi32/tests/security.c test_GetNamedSecurityInfoA (pDacl != NULL)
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
        "GetNamedSecurityInfoA: Administrators owner/group and a DACL granting Everyone full access for every object, no SACL (Wine reads its real descriptor)"
    );
    let (block, [owner, group, dacl]) = security_descriptor(SecurityInfo);
    let sd = crate::kernel32::LocalAlloc(ctx, 0x40 /* LPTR */, block.len() as u32);
    if sd == 0 {
        return crate::kernel32::GetLastError(ctx);
    }
    let _ = crate::guest::write_user(&mut ctx.memory, sd, &block);
    let at = |offset: u32| {
        if offset == 0 {
            0
        } else {
            sd.wrapping_add(offset)
        }
    };
    let outs = [
        (ppsidOwner, at(owner)),
        (ppsidGroup, at(group)),
        (ppDacl, at(dacl)),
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

/// The self-relative SECURITY_DESCRIPTOR GetNamedSecurityInfoA returns for `info`, and the
/// offsets of its owner, group and DACL (0: not present).
fn security_descriptor(info: u32) -> (Vec<u8>, [u32; 3]) {
    // S-1-5-32-544 (Administrators), S-1-1-0 (Everyone).
    const ADMINS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x20, 2, 0, 0];
    const EVERYONE: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    const FILE_ALL_ACCESS: u32 = 0x1f_01ff;
    // ACL: AclRevision 2, Sbz1, AclSize, AceCount 1, Sbz2; then ACCESS_ALLOWED_ACE: AceType 0,
    // AceFlags 0, AceSize, Mask, the SID.
    // ACE_HEADER and Mask (8 bytes), then the SID; the ACL header (8 bytes), then the ACE.
    const ACE_SIZE: u16 = 8 + EVERYONE.len() as u16;
    const ACL_SIZE: u16 = 8 + ACE_SIZE;
    let mut acl = vec![2u8, 0];
    acl.extend(ACL_SIZE.to_le_bytes());
    acl.extend(1u16.to_le_bytes());
    acl.extend(0u16.to_le_bytes());
    acl.extend([0u8, 0]);
    acl.extend(ACE_SIZE.to_le_bytes());
    acl.extend(FILE_ALL_ACCESS.to_le_bytes());
    acl.extend(EVERYONE);

    let mut body = Vec::new();
    let mut place = |part: &[u8], wanted: bool| -> u32 {
        if !wanted {
            return 0;
        }
        // After the 20-byte header; the parts total at most 60 bytes.
        let offset = (body.len() as u32).saturating_add(20);
        body.extend_from_slice(part);
        offset
    };
    let owner = place(&ADMINS, info & 1 != 0);
    let group = place(&ADMINS, info & 2 != 0);
    let dacl = place(&acl, info & 4 != 0);
    // SE_SELF_RELATIVE, and SE_DACL_PRESENT with a DACL.
    let control: u16 = 0x8000 | if dacl != 0 { 0x0004 } else { 0 };
    let mut block = vec![1u8, 0]; // SECURITY_DESCRIPTOR_REVISION, Sbz1
    block.extend(control.to_le_bytes());
    for offset in [owner, group, 0, dacl] {
        block.extend(offset.to_le_bytes()); // owner, group, SACL, DACL
    }
    block.extend(body);
    (block, [owner, group, dacl])
}

#[cfg(test)]
#[path = "tests_token.rs"]
mod tests;
