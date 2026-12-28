//! Impersonation (ImpersonateSelf, RevertToSelf: whether a thread has a token for
//! OpenThreadToken, at the level asked for), MapGenericMask and GetNamedSecurityInfoA, in the security model of
//! advapi32.rs: one user, an administrator, granted whatever it asks for.

use runtime::Context;
use std::sync::Mutex;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_NOACCESS: u32 = 998;
const ERROR_NO_TOKEN: u32 = 1008;
const INVALID_FILE_ATTRIBUTES: u32 = !0;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;

/// S-1-5-21-0-0-0-500 (local Administrator user SID, 28 bytes).
const USER_ADMIN_SID: [u8; 28] = [
    1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xf4, 1, 0, 0,
];
/// S-1-5-32-544 (BUILTIN\Administrators, 16 bytes).
const ADMINS_SID: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x20, 2, 0, 0];
/// S-1-1-0 (Everyone, 12 bytes).
const EVERYONE_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
/// S-1-16-12288 (High Mandatory Level, 12 bytes).
const HIGH_INTEGRITY_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 16, 0x00, 0x30, 0, 0];

/// Threads (by id) impersonating themselves, with the impersonation level asked for.
static IMPERSONATING: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

/// Per-handle token state for handles returned by `OpenThreadToken` and `DuplicateToken`.
struct TokenTable {
    next_handle: u32,
    handles: Vec<(u32, Option<u32>)>,
}

static TOKENS: Mutex<TokenTable> = Mutex::new(TokenTable {
    next_handle: 0x7ec0_0010,
    handles: Vec::new(),
});

/// SECURITY_IMPERSONATION_LEVEL's SecurityAnonymous.
pub(super) const SECURITY_ANONYMOUS: u32 = 0;

fn impersonating() -> std::sync::MutexGuard<'static, Vec<(u32, u32)>> {
    IMPERSONATING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn tokens() -> std::sync::MutexGuard<'static, TokenTable> {
    TOKENS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Allocates a distinct token handle storing its own impersonation level (or `None` for primary).
pub(super) fn alloc_token(impersonation_level: Option<u32>) -> u32 {
    let mut t = tokens();
    let h = t.next_handle;
    t.next_handle = t.next_handle.wrapping_add(4);
    t.handles.push((h, impersonation_level));
    h
}

/// Closes a dynamically allocated token handle (`CloseHandle`).
pub(crate) fn close_token(raw: u32) -> bool {
    let mut t = tokens();
    let before = t.handles.len();
    t.handles.retain(|&(h, _)| h != raw);
    t.handles.len() != before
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
    for out in [ppsidOwner, ppsidGroup, ppDacl, ppSacl, ppSecurityDescriptor] {
        if out != 0 && crate::guest::user_bytes(&ctx.memory, out, 4).is_none() {
            crate::guest::bad_pointer("GetNamedSecurityInfoA", out);
            return ERROR_NOACCESS;
        }
    }
    let sd = crate::kernel32::LocalAlloc(ctx, 0x40 /* LPTR */, block.len() as u32);
    if sd == 0 {
        return crate::kernel32::GetLastError(ctx);
    }
    if !crate::guest::write_user(&mut ctx.memory, sd, &block) {
        crate::kernel32::LocalFree(ctx, sd);
        crate::guest::bad_pointer("GetNamedSecurityInfoA", sd);
        return ERROR_NOACCESS;
    }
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
            crate::kernel32::LocalFree(ctx, sd);
            crate::guest::bad_pointer("GetNamedSecurityInfoA", out);
            return ERROR_NOACCESS;
        }
    }
    0
}

/// The self-relative SECURITY_DESCRIPTOR GetNamedSecurityInfoA returns for `info`, and the
/// offsets of its owner, group and DACL (0: not present).
pub(super) fn security_descriptor_bytes(info: u32) -> (Vec<u8>, [u32; 3]) {
    security_descriptor(info)
}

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

/// Whether `handle` is our process/impersonation token or one of the NT pseudo-token handles
/// (GetCurrentProcessToken = -4, GetCurrentThreadToken = -5, GetCurrentThreadEffectiveToken = -6).
/// Returns `Ok(None)` for primary tokens, `Ok(Some(level))` for impersonation tokens, or
/// `Err(ERROR_INVALID_HANDLE / ERROR_NO_TOKEN)`.
pub(super) fn resolve_token(ctx: &Context, handle: u32) -> Result<Option<u32>, u32> {
    match handle {
        // OpenProcessToken and GetCurrentProcessToken() (-4) are always primary tokens, even when
        // the calling thread is impersonating.
        h if h == crate::advapi32::TOKEN_HANDLE || h == 0xffff_fffc => Ok(None),
        // GetCurrentThreadToken() (-5): fails with ERROR_NO_TOKEN unless impersonating.
        0xffff_fffb => thread_token_level(ctx).map(Some).ok_or(ERROR_NO_TOKEN),
        // GetCurrentThreadEffectiveToken() (-6): thread token if impersonating, else process token.
        0xffff_fffa => Ok(thread_token_level(ctx)),
        h => tokens()
            .handles
            .iter()
            .find(|&&(k, _)| k == h)
            .map(|&(_, lvl)| lvl)
            .ok_or(ERROR_INVALID_HANDLE),
    }
}

pub(super) fn is_valid_token(handle: u32) -> bool {
    handle == crate::advapi32::TOKEN_HANDLE
        || matches!(handle, 0xffff_fffa | 0xffff_fffb | 0xffff_fffc)
        || tokens().handles.iter().any(|&(k, _)| k == handle)
}

/// GetTokenInformation: returns information about the single administrator token model
/// (TokenUser, TokenGroups, TokenPrivileges, TokenOwner, TokenPrimaryGroup, TokenDefaultDacl,
/// TokenType, TokenImpersonationLevel, TokenSessionId, TokenElevationType, TokenElevation,
/// TokenVirtualizationEnabled, TokenIntegrityLevel, TokenIsAppContainer).
// provenance: wine-informed dlls/ntdll/unix/security.c NtQueryInformationToken
// Wine: dlls/kernelbase/security.c GetTokenInformation -> dlls/ntdll/unix/security.c NtQueryInformationToken
#[win32_derive::dllexport]
pub fn GetTokenInformation(
    ctx: &mut Context,
    TokenHandle: u32,
    TokenInformationClass: u32,
    TokenInformation: u32,
    TokenInformationLength: u32,
    ReturnLength: u32,
) -> bool {
    if !is_valid_token(TokenHandle) {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let write_ret_len = |ctx: &mut Context, len: u32| -> bool {
        if ReturnLength == 0 {
            return true;
        }
        if !crate::guest::write_user(&mut ctx.memory, ReturnLength, &len.to_le_bytes()) {
            crate::guest::bad_pointer("GetTokenInformation", ReturnLength);
            crate::kernel32::set_last_error(ERROR_NOACCESS);
            return false;
        }
        true
    };

    const TOKEN_USER: u32 = 1;
    const TOKEN_GROUPS: u32 = 2;
    const TOKEN_PRIVILEGES: u32 = 3;
    const TOKEN_OWNER: u32 = 4;
    const TOKEN_PRIMARY_GROUP: u32 = 5;
    const TOKEN_DEFAULT_DACL: u32 = 6;
    const TOKEN_TYPE: u32 = 8;
    const TOKEN_IMPERSONATION_LEVEL: u32 = 9;
    const TOKEN_SESSION_ID: u32 = 12;
    const TOKEN_ELEVATION_TYPE: u32 = 18;
    const TOKEN_ELEVATION: u32 = 20;
    const TOKEN_VIRTUALIZATION_ENABLED: u32 = 24;
    const TOKEN_INTEGRITY_LEVEL: u32 = 25;
    const TOKEN_IS_APP_CONTAINER: u32 = 29;

    let (is_impersonation, imp_level) = match resolve_token(ctx, TokenHandle) {
        Ok(Some(level)) => (true, Some(level)),
        Ok(None) => (false, None),
        Err(e) => {
            crate::kernel32::set_last_error(e);
            return false;
        }
    };

    // The structures that point at a SID or an ACL, which follows them in the buffer. A 64-bit
    // program's pointers are 8 bytes, and its SID_AND_ATTRIBUTES (Sid, Attributes) 16, not 8
    // (mingw's winnt.h declarations).
    let long = ctx.cpu.long_mode();
    let word: u32 = if long { 8 } else { 4 };
    // A pointer to `offset` bytes into the buffer.
    let pointer = |buf: &mut Vec<u8>, offset: u32| {
        buf.extend_from_slice(&TokenInformation.wrapping_add(offset).to_le_bytes());
        if long {
            buf.extend_from_slice(&[0u8; 4]);
        }
    };
    let sid_and_attributes = |buf: &mut Vec<u8>, offset: u32, attributes: u32| {
        pointer(buf, offset);
        buf.extend_from_slice(&attributes.to_le_bytes());
        if long {
            buf.extend_from_slice(&[0u8; 4]);
        }
    };

    let payload: Vec<u8> = match TokenInformationClass {
        TOKEN_USER => {
            let mut buf = Vec::with_capacity(16usize.saturating_add(USER_ADMIN_SID.len()));
            sid_and_attributes(&mut buf, word.wrapping_mul(2), 0);
            buf.extend_from_slice(&USER_ADMIN_SID);
            buf
        }
        TOKEN_GROUPS => {
            // TOKEN_GROUPS: GroupCount (a pointer's room) + 2 SID_AND_ATTRIBUTES + ADMINS_SID
            // (16) + EVERYONE_SID (12); the SIDs start at 20, or 40.
            let admins_at = word.wrapping_mul(5);
            let everyone_at = admins_at.wrapping_add(ADMINS_SID.len() as u32);
            let mut buf = Vec::with_capacity(
                40usize
                    .saturating_add(ADMINS_SID.len())
                    .saturating_add(EVERYONE_SID.len()),
            );
            buf.extend_from_slice(&2u32.to_le_bytes());
            if long {
                buf.extend_from_slice(&[0u8; 4]);
            }
            // SE_GROUP_MANDATORY|ENABLED_BY_DEFAULT|ENABLED|OWNER
            sid_and_attributes(&mut buf, admins_at, 0x0000_000f);
            // SE_GROUP_MANDATORY|ENABLED_BY_DEFAULT|ENABLED
            sid_and_attributes(&mut buf, everyone_at, 0x0000_0007);
            buf.extend_from_slice(&ADMINS_SID);
            buf.extend_from_slice(&EVERYONE_SID);
            buf
        }
        TOKEN_PRIVILEGES => {
            crate::faked::faked!(
                "advapi32",
                "GetTokenInformation(TokenPrivileges): returns 0 privileges (single administrator token model)"
            );
            0u32.to_le_bytes().to_vec()
        }
        TOKEN_OWNER | TOKEN_PRIMARY_GROUP => {
            let mut buf = Vec::with_capacity(8usize.saturating_add(ADMINS_SID.len()));
            pointer(&mut buf, word);
            buf.extend_from_slice(&ADMINS_SID);
            buf
        }
        TOKEN_DEFAULT_DACL => {
            let (sd_block, [_, _, dacl_off]) = security_descriptor(4);
            let acl = sd_block.get(dacl_off as usize..).unwrap_or(&[]);
            let mut buf = Vec::with_capacity(8usize.saturating_add(acl.len()));
            pointer(&mut buf, word);
            buf.extend_from_slice(acl);
            buf
        }
        TOKEN_TYPE => {
            let ty: u32 = if is_impersonation { 2 } else { 1 }; // TokenImpersonation : TokenPrimary
            ty.to_le_bytes().to_vec()
        }
        TOKEN_IMPERSONATION_LEVEL => {
            if !is_impersonation {
                if !write_ret_len(ctx, 4) {
                    return false;
                }
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                return false;
            }
            let level = imp_level.unwrap_or(2); // SecurityImpersonation
            level.to_le_bytes().to_vec()
        }
        TOKEN_SESSION_ID => 1u32.to_le_bytes().to_vec(),
        TOKEN_ELEVATION_TYPE => 2u32.to_le_bytes().to_vec(), // TokenElevationTypeFull
        TOKEN_ELEVATION => 1u32.to_le_bytes().to_vec(),      // TokenIsElevated = 1
        TOKEN_VIRTUALIZATION_ENABLED => 0u32.to_le_bytes().to_vec(),
        TOKEN_INTEGRITY_LEVEL => {
            let mut buf = Vec::with_capacity(16usize.saturating_add(HIGH_INTEGRITY_SID.len()));
            // SE_GROUP_INTEGRITY | SE_GROUP_INTEGRITY_ENABLED
            sid_and_attributes(&mut buf, word.wrapping_mul(2), 0x0000_0060);
            buf.extend_from_slice(&HIGH_INTEGRITY_SID);
            buf
        }
        TOKEN_IS_APP_CONTAINER => 0u32.to_le_bytes().to_vec(),
        _ => {
            crate::faked::faked!(
                "advapi32",
                "GetTokenInformation: unsupported TOKEN_INFORMATION_CLASS answered ERROR_INVALID_PARAMETER"
            );
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
    };

    let needed = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    if !write_ret_len(ctx, needed) {
        return false;
    }
    if TokenInformationLength < needed {
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    if TokenInformation == 0
        || !crate::guest::write_user(&mut ctx.memory, TokenInformation, &payload)
    {
        crate::guest::bad_pointer("GetTokenInformation", TokenInformation);
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    crate::kernel32::set_last_error(0);
    true
}

const ERROR_NO_SUCH_PRIVILEGE: u32 = 1313;

/// Standard Windows privilege names -> LUID LowPart (Wine: dlls/sechost/security.c WellKnownPrivs).
fn privilege_luid(name: &str) -> Option<u32> {
    const PRIVS: &[(&str, u32)] = &[
        ("SeCreateTokenPrivilege", 2),
        ("SeAssignPrimaryTokenPrivilege", 3),
        ("SeLockMemoryPrivilege", 4),
        ("SeIncreaseQuotaPrivilege", 5),
        ("SeMachineAccountPrivilege", 6),
        ("SeTcbPrivilege", 7),
        ("SeSecurityPrivilege", 8),
        ("SeTakeOwnershipPrivilege", 9),
        ("SeLoadDriverPrivilege", 10),
        ("SeSystemProfilePrivilege", 11),
        ("SeSystemtimePrivilege", 12),
        ("SeProfileSingleProcessPrivilege", 13),
        ("SeIncreaseBasePriorityPrivilege", 14),
        ("SeCreatePagefilePrivilege", 15),
        ("SeCreatePermanentPrivilege", 16),
        ("SeBackupPrivilege", 17),
        ("SeRestorePrivilege", 18),
        ("SeShutdownPrivilege", 19),
        ("SeDebugPrivilege", 20),
        ("SeAuditPrivilege", 21),
        ("SeSystemEnvironmentPrivilege", 22),
        ("SeChangeNotifyPrivilege", 23),
        ("SeRemoteShutdownPrivilege", 24),
        ("SeUndockPrivilege", 25),
        ("SeSyncAgentPrivilege", 26),
        ("SeEnableDelegationPrivilege", 27),
        ("SeManageVolumePrivilege", 28),
        ("SeImpersonatePrivilege", 29),
        ("SeCreateGlobalPrivilege", 30),
        ("SeTrustedCredManAccessPrivilege", 31),
        ("SeRelabelPrivilege", 32),
        ("SeIncreaseWorkingSetPrivilege", 33),
        ("SeTimeZonePrivilege", 34),
        ("SeCreateSymbolicLinkPrivilege", 35),
    ];
    PRIVS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|&(_, id)| id)
}

fn lookup_privilege(ctx: &mut Context, name: Option<String>, lpLuid: u32) -> bool {
    let Some(name) = name else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if lpLuid == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(id) = privilege_luid(&name) else {
        crate::kernel32::set_last_error(ERROR_NO_SUCH_PRIVILEGE);
        return false;
    };
    let mut luid = [0u8; 8];
    luid[..4].copy_from_slice(&id.to_le_bytes());
    if !crate::guest::write_user(&mut ctx.memory, lpLuid, &luid) {
        crate::guest::bad_pointer("LookupPrivilegeValue", lpLuid);
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    crate::kernel32::set_last_error(0);
    true
}

/// LookupPrivilegeValueA: maps a well-known Windows privilege name to its local LUID.
// Wine: dlls/sechost/security.c LookupPrivilegeValueW / dlls/advapi32/security.c LookupPrivilegeValueA
#[win32_derive::dllexport]
pub fn LookupPrivilegeValueA(
    ctx: &mut Context,
    lpSystemName: u32,
    lpName: u32,
    lpLuid: u32,
) -> bool {
    let _ = lpSystemName;
    let name = (lpName != 0).then(|| super::ansi_arg(ctx, lpName));
    lookup_privilege(ctx, name, lpLuid)
}

/// LookupPrivilegeValueW: wide variant of LookupPrivilegeValueA.
// Wine: dlls/sechost/security.c LookupPrivilegeValueW
#[win32_derive::dllexport]
pub fn LookupPrivilegeValueW(
    ctx: &mut Context,
    lpSystemName: u32,
    lpName: u32,
    lpLuid: u32,
) -> bool {
    let _ = lpSystemName;
    let name = (lpName != 0).then(|| super::wide_arg(ctx, lpName));
    lookup_privilege(ctx, name, lpLuid)
}

/// AdjustTokenPrivileges: succeeds for valid token handles (single administrator model).
// Wine: dlls/kernelbase/security.c AdjustTokenPrivileges -> NtAdjustPrivilegesToken
#[win32_derive::dllexport]
pub fn AdjustTokenPrivileges(
    ctx: &mut Context,
    TokenHandle: u32,
    DisableAllPrivileges: bool,
    NewState: u32,
    BufferLength: u32,
    PreviousState: u32,
    ReturnLength: u32,
) -> bool {
    if !is_valid_token(TokenHandle) {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    if !DisableAllPrivileges && NewState == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::faked::faked!(
        "advapi32",
        "AdjustTokenPrivileges: succeeds without validating or applying privilege changes (single administrator token model)"
    );
    if PreviousState != 0 {
        if ReturnLength != 0
            && !crate::guest::write_user(&mut ctx.memory, ReturnLength, &4u32.to_le_bytes())
        {
            crate::guest::bad_pointer("AdjustTokenPrivileges", ReturnLength);
            crate::kernel32::set_last_error(ERROR_NOACCESS);
            return false;
        }
        if BufferLength < 4 {
            crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
            return false;
        }
        if !crate::guest::write_user(&mut ctx.memory, PreviousState, &0u32.to_le_bytes()) {
            crate::guest::bad_pointer("AdjustTokenPrivileges", PreviousState);
            crate::kernel32::set_last_error(ERROR_NOACCESS);
            return false;
        }
    } else if ReturnLength != 0
        && !crate::guest::write_user(&mut ctx.memory, ReturnLength, &4u32.to_le_bytes())
    {
        crate::guest::bad_pointer("AdjustTokenPrivileges", ReturnLength);
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    crate::kernel32::set_last_error(0);
    true
}

fn get_file_security_common(
    ctx: &mut Context,
    exists: bool,
    requested_info: u32,
    p_sd: u32,
    length: u32,
    lpn_needed: u32,
) -> bool {
    if lpn_needed == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if !exists {
        return false;
    }
    crate::faked::faked!(
        "advapi32",
        "GetFileSecurity: returns Administrators owner/group and Everyone full-access DACL (Wine reads the host file descriptor)"
    );
    let (block, _) = security_descriptor(requested_info);
    let needed = u32::try_from(block.len()).unwrap_or(u32::MAX);
    if !crate::guest::write_user(&mut ctx.memory, lpn_needed, &needed.to_le_bytes()) {
        crate::guest::bad_pointer("GetFileSecurity", lpn_needed);
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    if length < needed || p_sd == 0 {
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    if !crate::guest::write_user(&mut ctx.memory, p_sd, &block) {
        crate::guest::bad_pointer("GetFileSecurity", p_sd);
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    true
}

/// GetFileSecurityA: checks that the file exists and fills a self-relative SECURITY_DESCRIPTOR
/// with the requested parts (or returns ERROR_INSUFFICIENT_BUFFER with the required size).
// provenance: wine-informed dlls/advapi32/security.c GetFileSecurityA; dlls/kernelbase/security.c GetFileSecurityW
// Wine: dlls/advapi32/security.c GetFileSecurityA -> dlls/kernelbase/security.c GetFileSecurityW
#[win32_derive::dllexport]
pub fn GetFileSecurityA(
    ctx: &mut Context,
    lpFileName: u32,
    RequestedInformation: u32,
    pSecurityDescriptor: u32,
    nLength: u32,
    lpnLengthNeeded: u32,
) -> bool {
    if lpFileName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let exists = crate::kernel32::GetFileAttributesA(ctx, crate::ptr::Ptr::new(lpFileName))
        != INVALID_FILE_ATTRIBUTES;
    get_file_security_common(
        ctx,
        exists,
        RequestedInformation,
        pSecurityDescriptor,
        nLength,
        lpnLengthNeeded,
    )
}

/// GetFileSecurityW: wide variant of GetFileSecurityA.
// provenance: wine-informed dlls/kernelbase/security.c GetFileSecurityW
// Wine: dlls/kernelbase/security.c GetFileSecurityW
#[win32_derive::dllexport]
pub fn GetFileSecurityW(
    ctx: &mut Context,
    lpFileName: u32,
    RequestedInformation: u32,
    pSecurityDescriptor: u32,
    nLength: u32,
    lpnLengthNeeded: u32,
) -> bool {
    if lpFileName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let exists = crate::kernel32::GetFileAttributesW(ctx, crate::ptr::Ptr::new(lpFileName))
        != INVALID_FILE_ATTRIBUTES;
    get_file_security_common(
        ctx,
        exists,
        RequestedInformation,
        pSecurityDescriptor,
        nLength,
        lpnLengthNeeded,
    )
}

fn set_file_security_common(ctx: &mut Context, exists: bool, p_sd: u32) -> bool {
    const ERROR_INVALID_SECURITY_DESCR: u32 = 1338;
    if p_sd == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(hdr) = crate::guest::user_bytes(&ctx.memory, p_sd, 20) else {
        crate::guest::bad_pointer("SetFileSecurity", p_sd);
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    };
    if hdr.first().copied() != Some(1) {
        crate::kernel32::set_last_error(ERROR_INVALID_SECURITY_DESCR);
        return false;
    }
    if !exists {
        return false;
    }
    crate::faked::faked!(
        "advapi32",
        "SetFileSecurity: accepted after validating descriptor and path without modifying host ACLs"
    );
    true
}

/// SetFileSecurityA: validates file path and security descriptor revision, then succeeds without
/// modifying host ACLs.
// provenance: wine-informed dlls/advapi32/security.c SetFileSecurityA; dlls/kernelbase/security.c SetFileSecurityW
// Wine: dlls/advapi32/security.c SetFileSecurityA -> dlls/kernelbase/security.c SetFileSecurityW
#[win32_derive::dllexport]
pub fn SetFileSecurityA(
    ctx: &mut Context,
    lpFileName: u32,
    _SecurityInformation: u32,
    pSecurityDescriptor: u32,
) -> bool {
    if lpFileName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let exists = crate::kernel32::GetFileAttributesA(ctx, crate::ptr::Ptr::new(lpFileName))
        != INVALID_FILE_ATTRIBUTES;
    set_file_security_common(ctx, exists, pSecurityDescriptor)
}

/// SetFileSecurityW: wide variant of SetFileSecurityA.
// provenance: wine-informed dlls/kernelbase/security.c SetFileSecurityW
// Wine: dlls/kernelbase/security.c SetFileSecurityW
#[win32_derive::dllexport]
pub fn SetFileSecurityW(
    ctx: &mut Context,
    lpFileName: u32,
    _SecurityInformation: u32,
    pSecurityDescriptor: u32,
) -> bool {
    if lpFileName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let exists = crate::kernel32::GetFileAttributesW(ctx, crate::ptr::Ptr::new(lpFileName))
        != INVALID_FILE_ATTRIBUTES;
    set_file_security_common(ctx, exists, pSecurityDescriptor)
}

#[cfg(test)]
#[path = "tests_token.rs"]
mod tests;
#[cfg(test)]
#[path = "tests_token_info.rs"]
mod tests_info;
#[cfg(test)]
#[path = "tests_sec_priv.rs"]
mod tests_sec_priv;
