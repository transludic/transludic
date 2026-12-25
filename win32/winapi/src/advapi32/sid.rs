// SPDX-License-Identifier: Apache-2.0
//! SID string conversion (`ConvertStringSidToSidA/W`, `ConvertSidToStringSidA/W`),
//! well-known SID construction (`CreateWellKnownSid`), and security descriptor getters
//! (`GetSecurityDescriptorDacl/Owner/Group`).
// provenance-default: wine-informed

use runtime::Context;

use crate::kernel32::set_last_error;

const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_UNKNOWN_REVISION: u32 = 1305;
const ERROR_INVALID_SID: u32 = 1337;
const ERROR_INVALID_SECURITY_DESCR: u32 = 1338;

const SID_REVISION: u8 = 1;
const SID_MAX_SUB_AUTHORITIES: usize = 15;
const LMEM_ZEROINIT: u32 = 0x40;

const SD_SIZE: usize = 20;
const SD_OWNER: usize = 4;
const SD_GROUP: usize = 8;
const SD_DACL: usize = 16;

const SE_OWNER_DEFAULTED: u16 = 0x0001;
const SE_GROUP_DEFAULTED: u16 = 0x0002;
const SE_DACL_PRESENT: u16 = 0x0004;
const SE_DACL_DEFAULTED: u16 = 0x0008;
const SE_SELF_RELATIVE: u16 = 0x8000;

/// Synthetic machine domain sub-authorities (S-1-5-21-0-0-0) used for SDDL domain-relative
/// aliases such as "LA" or "DA".
const MACHINE_DOMAIN_SUBS: [u32; 4] = [21, 0, 0, 0];

/// Well-known two-letter SDDL SID strings with fixed authority and sub-authorities
/// (Microsoft "SID Strings" reference).
const SDDL_FIXED_SIDS: [(&str, u8, &[u32]); 32] = [
    ("WD", 1, &[0]),
    ("CO", 3, &[0]),
    ("CG", 3, &[1]),
    ("OW", 3, &[4]),
    ("NU", 5, &[2]),
    ("IU", 5, &[4]),
    ("SU", 5, &[6]),
    ("AN", 5, &[7]),
    ("ED", 5, &[9]),
    ("PS", 5, &[10]),
    ("AU", 5, &[11]),
    ("RC", 5, &[12]),
    ("SY", 5, &[18]),
    ("LS", 5, &[19]),
    ("NS", 5, &[20]),
    ("BA", 5, &[32, 544]),
    ("BU", 5, &[32, 545]),
    ("BG", 5, &[32, 546]),
    ("PU", 5, &[32, 547]),
    ("AO", 5, &[32, 548]),
    ("SO", 5, &[32, 549]),
    ("PO", 5, &[32, 550]),
    ("BO", 5, &[32, 551]),
    ("RE", 5, &[32, 552]),
    ("RU", 5, &[32, 554]),
    ("RD", 5, &[32, 555]),
    ("NO", 5, &[32, 556]),
    ("LW", 16, &[0x1000]),
    ("ME", 16, &[0x2000]),
    ("HI", 16, &[0x3000]),
    ("SI", 16, &[0x4000]),
    ("AC", 15, &[2, 1]),
];

/// Domain-relative two-letter SDDL SID strings (Microsoft "SID Strings" reference).
const SDDL_DOMAIN_RIDS: [(&str, u32); 12] = [
    ("LA", 500),
    ("LG", 501),
    ("DA", 512),
    ("DU", 513),
    ("DG", 514),
    ("DC", 515),
    ("DD", 516),
    ("CA", 517),
    ("SA", 518),
    ("EA", 519),
    ("PA", 520),
    ("RO", 498),
];

fn encode_sid_with_authority(authority: [u8; 6], subs: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8usize.saturating_add(subs.len().saturating_mul(4)));
    out.push(SID_REVISION);
    out.push(subs.len() as u8);
    out.extend_from_slice(&authority);
    for &sub in subs {
        out.extend_from_slice(&sub.to_le_bytes());
    }
    out
}

fn encode_sid(auth_last: u8, subs: &[u32]) -> Vec<u8> {
    encode_sid_with_authority([0, 0, 0, 0, 0, auth_last], subs)
}

fn read_wstr_checked(ctx: &Context, ptr: u32) -> Option<String> {
    let mut units = Vec::new();
    let mut at = ptr;
    loop {
        let b = crate::guest::bytes(&ctx.memory, at, 2)?;
        let u = u16::from_le_bytes([*b.first()?, *b.get(1)?]);
        if u == 0 {
            return Some(String::from_utf16_lossy(&units));
        }
        units.push(u);
        at = at.checked_add(2)?;
    }
}

fn read_astr_checked(ctx: &Context, ptr: u32) -> Option<String> {
    let mut units = Vec::new();
    let mut at = ptr;
    loop {
        let b = crate::guest::bytes(&ctx.memory, at, 1)?.first().copied()?;
        if b == 0 {
            return Some(String::from_utf16_lossy(&units));
        }
        units.push(crate::kernel32::cp1252_to_unicode(b));
        at = at.checked_add(1)?;
    }
}

fn parse_string_sid(input: &str) -> Result<Vec<u8>, u32> {
    let s = input.trim();
    if s.is_empty() {
        return Err(ERROR_INVALID_SID);
    }
    if s.len() == 2 {
        for &(code, auth, subs) in &SDDL_FIXED_SIDS {
            if s.eq_ignore_ascii_case(code) {
                return Ok(encode_sid(auth, subs));
            }
        }
        for &(code, rid) in &SDDL_DOMAIN_RIDS {
            if s.eq_ignore_ascii_case(code) {
                let mut subs = MACHINE_DOMAIN_SUBS.to_vec();
                subs.push(rid);
                return Ok(encode_sid(5, &subs));
            }
        }
        return Err(ERROR_INVALID_SID);
    }

    let mut parts = s.split('-');
    let prefix = parts.next().ok_or(ERROR_INVALID_SID)?;
    if !prefix.eq_ignore_ascii_case("S") {
        return Err(ERROR_INVALID_SID);
    }
    let rev_str = parts.next().ok_or(ERROR_INVALID_SID)?;
    let rev = parse_sid_u32(rev_str)?;
    if rev != u32::from(SID_REVISION) {
        return Err(ERROR_INVALID_SID);
    }
    let auth_str = parts.next().ok_or(ERROR_INVALID_SID)?;
    let auth: u64 = if let Some(hex) = auth_str
        .strip_prefix("0x")
        .or_else(|| auth_str.strip_prefix("0X"))
    {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ERROR_INVALID_SID);
        }
        u64::from_str_radix(hex, 16).map_err(|_| ERROR_INVALID_SID)?
    } else {
        if auth_str.is_empty() || !auth_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ERROR_INVALID_SID);
        }
        let v: u64 = auth_str.parse().map_err(|_| ERROR_INVALID_SID)?;
        if v > u64::from(u32::MAX) {
            return Err(ERROR_INVALID_SID);
        }
        v
    };
    if auth > 0xffff_ffff_ffff {
        return Err(ERROR_INVALID_SID);
    }

    let mut subs = Vec::new();
    for part in parts {
        let sub = parse_sid_u32(part)?;
        if subs.len() >= SID_MAX_SUB_AUTHORITIES {
            return Err(ERROR_INVALID_SID);
        }
        subs.push(sub);
    }
    if subs.is_empty() {
        return Err(ERROR_INVALID_SID);
    }

    let be = auth.to_be_bytes();
    let authority = [be[2], be[3], be[4], be[5], be[6], be[7]];
    Ok(encode_sid_with_authority(authority, &subs))
}

fn parse_sid_u32(part: &str) -> Result<u32, u32> {
    if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ERROR_INVALID_SID);
        }
        u32::from_str_radix(hex, 16).map_err(|_| ERROR_INVALID_SID)
    } else {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ERROR_INVALID_SID);
        }
        part.parse().map_err(|_| ERROR_INVALID_SID)
    }
}

fn convert_string_sid_to_sid(ctx: &mut Context, s: Option<String>, sid_out: u32) -> bool {
    let Some(s) = s.filter(|_| sid_out != 0) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let bytes = match parse_string_sid(&s) {
        Ok(b) => b,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    let block = crate::kernel32::LocalAlloc(ctx, LMEM_ZEROINIT, bytes.len() as u32);
    if block == 0 {
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return false;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, block, &bytes);
    if !crate::guest::write_user(&mut ctx.memory, sid_out, &block.to_le_bytes()) {
        crate::kernel32::LocalFree(ctx, block);
        crate::guest::bad_pointer("ConvertStringSidToSid", sid_out);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    set_last_error(0);
    true
}

/// ConvertStringSidToSidW: parses an SDDL SID string into a LocalAlloc SID buffer.
// Wine: dlls/sechost/security.c ConvertStringSidToSidW
#[win32_derive::dllexport]
pub fn ConvertStringSidToSidW(ctx: &mut Context, StringSid: u32, Sid: u32) -> bool {
    if StringSid == 0 || Sid == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(s) = read_wstr_checked(ctx, StringSid) else {
        crate::guest::bad_pointer("ConvertStringSidToSidW", StringSid);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    };
    convert_string_sid_to_sid(ctx, Some(s), Sid)
}

/// ConvertStringSidToSidA: ANSI wrapper over ConvertStringSidToSidW.
// Wine: dlls/advapi32/security.c ConvertStringSidToSidA
#[win32_derive::dllexport]
pub fn ConvertStringSidToSidA(ctx: &mut Context, StringSid: u32, Sid: u32) -> bool {
    if StringSid == 0 || Sid == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(s) = read_astr_checked(ctx, StringSid) else {
        crate::guest::bad_pointer("ConvertStringSidToSidA", StringSid);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    };
    convert_string_sid_to_sid(ctx, Some(s), Sid)
}

fn format_sid_string(ctx: &Context, sid: u32) -> Result<String, u32> {
    let Some(head) = crate::guest::bytes(&ctx.memory, sid, 8) else {
        return Err(ERROR_INVALID_SID);
    };
    let rev = head.first().copied().unwrap_or(0);
    let count = head.get(1).copied().unwrap_or(0) as usize;
    if rev != SID_REVISION || count > SID_MAX_SUB_AUTHORITIES {
        return Err(ERROR_INVALID_SID);
    }
    let total = 8usize.saturating_add(count.saturating_mul(4));
    let Some(all) = crate::guest::bytes(&ctx.memory, sid, total) else {
        return Err(ERROR_INVALID_SID);
    };
    let mut auth: u64 = 0;
    for b in all.get(2..8).unwrap_or(&[]) {
        auth = (auth << 8) | u64::from(*b);
    }
    let mut out = if auth >= (1u64 << 32) {
        format!("S-{rev}-0x{auth:x}")
    } else {
        format!("S-{rev}-{auth}")
    };
    for i in 0..count {
        let off = 8usize.saturating_add(i.saturating_mul(4));
        let sub = u32::from_le_bytes([
            all.get(off).copied().unwrap_or(0),
            all.get(off.saturating_add(1)).copied().unwrap_or(0),
            all.get(off.saturating_add(2)).copied().unwrap_or(0),
            all.get(off.saturating_add(3)).copied().unwrap_or(0),
        ]);
        out.push_str(&format!("-{sub}"));
    }
    Ok(out)
}

/// ConvertSidToStringSidW: formats a binary SID into a LocalAlloc UTF-16 string.
// Wine: dlls/sechost/security.c ConvertSidToStringSidW
#[win32_derive::dllexport]
pub fn ConvertSidToStringSidW(ctx: &mut Context, Sid: u32, StringSid: u32) -> bool {
    if Sid == 0 || StringSid == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let text = match format_sid_string(ctx, Sid) {
        Ok(t) => t,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    let bytes: Vec<u8> = text
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    let block = crate::kernel32::LocalAlloc(ctx, LMEM_ZEROINIT, bytes.len() as u32);
    if block == 0 {
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return false;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, block, &bytes);
    if !crate::guest::write_user(&mut ctx.memory, StringSid, &block.to_le_bytes()) {
        crate::kernel32::LocalFree(ctx, block);
        crate::guest::bad_pointer("ConvertSidToStringSidW", StringSid);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    set_last_error(0);
    true
}

/// ConvertSidToStringSidA: formats a binary SID into a LocalAlloc ANSI string.
// Wine: dlls/advapi32/security.c ConvertSidToStringSidA
#[win32_derive::dllexport]
pub fn ConvertSidToStringSidA(ctx: &mut Context, Sid: u32, StringSid: u32) -> bool {
    if Sid == 0 || StringSid == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let text = match format_sid_string(ctx, Sid) {
        Ok(t) => t,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    let mut bytes = text.into_bytes();
    bytes.push(0);
    let block = crate::kernel32::LocalAlloc(ctx, LMEM_ZEROINIT, bytes.len() as u32);
    if block == 0 {
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return false;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, block, &bytes);
    if !crate::guest::write_user(&mut ctx.memory, StringSid, &block.to_le_bytes()) {
        crate::kernel32::LocalFree(ctx, block);
        crate::guest::bad_pointer("ConvertSidToStringSidA", StringSid);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    set_last_error(0);
    true
}

fn sd_field(ctx: &Context, sd: u32, offset: usize) -> Result<(u16, u32), u32> {
    if sd == 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let Some(raw) = crate::guest::bytes(&ctx.memory, sd, SD_SIZE) else {
        return Err(ERROR_INVALID_SECURITY_DESCR);
    };
    if raw.first().copied().unwrap_or(0) != 1 {
        return Err(ERROR_UNKNOWN_REVISION);
    }
    let control = u16::from_le_bytes([
        raw.get(2).copied().unwrap_or(0),
        raw.get(3).copied().unwrap_or(0),
    ]);
    let val = u32::from_le_bytes([
        raw.get(offset).copied().unwrap_or(0),
        raw.get(offset.saturating_add(1)).copied().unwrap_or(0),
        raw.get(offset.saturating_add(2)).copied().unwrap_or(0),
        raw.get(offset.saturating_add(3)).copied().unwrap_or(0),
    ]);
    let ptr = if control & SE_SELF_RELATIVE != 0 && val != 0 {
        sd.wrapping_add(val)
    } else {
        val
    };
    Ok((control, ptr))
}

/// GetSecurityDescriptorDacl: retrieves DACL presence, pointer, and defaulted flag from an
/// absolute or self-relative SECURITY_DESCRIPTOR.
// Wine: dlls/ntdll/sec.c RtlGetDaclSecurityDescriptor / dlls/kernelbase/security.c GetSecurityDescriptorDacl
#[win32_derive::dllexport]
pub fn GetSecurityDescriptorDacl(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    lpbDaclPresent: u32,
    pDacl: u32,
    lpbDaclDefaulted: u32,
) -> bool {
    let (control, dacl) = match sd_field(ctx, pSecurityDescriptor, SD_DACL) {
        Ok(v) => v,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    let present = control & SE_DACL_PRESENT != 0;
    if lpbDaclPresent != 0
        && !crate::guest::write_user(
            &mut ctx.memory,
            lpbDaclPresent,
            &(u32::from(present)).to_le_bytes(),
        )
    {
        crate::guest::bad_pointer("GetSecurityDescriptorDacl", lpbDaclPresent);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    // Wine: dlls/ntdll/sec.c RtlGetDaclSecurityDescriptor sets *Dacl = NULL and
    // *DaclDefaulted = FALSE when SE_DACL_PRESENT is not set.
    let (out_dacl, out_defaulted) = if present {
        (dacl, u32::from(control & SE_DACL_DEFAULTED != 0))
    } else {
        (0u32, 0u32)
    };
    if pDacl != 0 && !crate::guest::write_user(&mut ctx.memory, pDacl, &out_dacl.to_le_bytes()) {
        crate::guest::bad_pointer("GetSecurityDescriptorDacl", pDacl);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    if lpbDaclDefaulted != 0
        && !crate::guest::write_user(
            &mut ctx.memory,
            lpbDaclDefaulted,
            &out_defaulted.to_le_bytes(),
        )
    {
        crate::guest::bad_pointer("GetSecurityDescriptorDacl", lpbDaclDefaulted);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    true
}

/// GetSecurityDescriptorOwner: retrieves owner SID pointer and defaulted flag.
// Wine: dlls/ntdll/sec.c RtlGetOwnerSecurityDescriptor / dlls/kernelbase/security.c GetSecurityDescriptorOwner
#[win32_derive::dllexport]
pub fn GetSecurityDescriptorOwner(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    pOwner: u32,
    lpbOwnerDefaulted: u32,
) -> bool {
    let (control, owner) = match sd_field(ctx, pSecurityDescriptor, SD_OWNER) {
        Ok(v) => v,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    if pOwner != 0 && !crate::guest::write_user(&mut ctx.memory, pOwner, &owner.to_le_bytes()) {
        crate::guest::bad_pointer("GetSecurityDescriptorOwner", pOwner);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    if lpbOwnerDefaulted != 0 {
        let defaulted = u32::from(control & SE_OWNER_DEFAULTED != 0);
        if !crate::guest::write_user(&mut ctx.memory, lpbOwnerDefaulted, &defaulted.to_le_bytes()) {
            crate::guest::bad_pointer("GetSecurityDescriptorOwner", lpbOwnerDefaulted);
            set_last_error(crate::guest::ERROR_NOACCESS);
            return false;
        }
    }
    true
}

/// GetSecurityDescriptorGroup: retrieves primary group SID pointer and defaulted flag.
// Wine: dlls/ntdll/sec.c RtlGetGroupSecurityDescriptor / dlls/kernelbase/security.c GetSecurityDescriptorGroup
#[win32_derive::dllexport]
pub fn GetSecurityDescriptorGroup(
    ctx: &mut Context,
    pSecurityDescriptor: u32,
    pGroup: u32,
    lpbGroupDefaulted: u32,
) -> bool {
    let (control, group) = match sd_field(ctx, pSecurityDescriptor, SD_GROUP) {
        Ok(v) => v,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    if pGroup != 0 && !crate::guest::write_user(&mut ctx.memory, pGroup, &group.to_le_bytes()) {
        crate::guest::bad_pointer("GetSecurityDescriptorGroup", pGroup);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    if lpbGroupDefaulted != 0 {
        let defaulted = u32::from(control & SE_GROUP_DEFAULTED != 0);
        if !crate::guest::write_user(&mut ctx.memory, lpbGroupDefaulted, &defaulted.to_le_bytes()) {
            crate::guest::bad_pointer("GetSecurityDescriptorGroup", lpbGroupDefaulted);
            set_last_error(crate::guest::ERROR_NOACCESS);
            return false;
        }
    }
    true
}

/// CreateWellKnownSid: builds a standard Windows well-known SID in caller's buffer.
// Wine: dlls/kernelbase/security.c CreateWellKnownSid
#[win32_derive::dllexport]
pub fn CreateWellKnownSid(
    ctx: &mut Context,
    WellKnownSidType: u32,
    DomainSid: u32,
    pSid: u32,
    cbSid: u32,
) -> bool {
    if cbSid == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(cb_bytes) = crate::guest::user_bytes(&ctx.memory, cbSid, 4) else {
        crate::guest::bad_pointer("CreateWellKnownSid", cbSid);
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    };
    let cap = u32::from_le_bytes([
        cb_bytes.first().copied().unwrap_or(0),
        cb_bytes.get(1).copied().unwrap_or(0),
        cb_bytes.get(2).copied().unwrap_or(0),
        cb_bytes.get(3).copied().unwrap_or(0),
    ]) as usize;

    // Wine: dlls/kernelbase/security.c CreateWellKnownSid checks `domain && !IsValidSid(domain)`
    // up front for EVERY WellKnownSidType and returns ERROR_INVALID_PARAMETER (87).
    let parsed_domain: Option<([u8; 6], Vec<u32>)> = if DomainSid != 0 {
        let Some(head) = crate::guest::user_bytes(&ctx.memory, DomainSid, 8) else {
            crate::guest::bad_pointer("CreateWellKnownSid", DomainSid);
            set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        };
        let cnt = head.get(1).copied().unwrap_or(0) as usize;
        if head.first().copied() != Some(SID_REVISION) || cnt > SID_MAX_SUB_AUTHORITIES {
            set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        let total = 8usize.saturating_add(cnt.saturating_mul(4));
        let Some(all) = crate::guest::user_bytes(&ctx.memory, DomainSid, total) else {
            crate::guest::bad_pointer("CreateWellKnownSid", DomainSid);
            set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        };
        let authority = [
            all.get(2).copied().unwrap_or(0),
            all.get(3).copied().unwrap_or(0),
            all.get(4).copied().unwrap_or(0),
            all.get(5).copied().unwrap_or(0),
            all.get(6).copied().unwrap_or(0),
            all.get(7).copied().unwrap_or(0),
        ];
        let mut subs = Vec::with_capacity(cnt.saturating_add(1));
        for i in 0..cnt {
            let off = 8usize.saturating_add(i.saturating_mul(4));
            let sub = u32::from_le_bytes([
                all.get(off).copied().unwrap_or(0),
                all.get(off.saturating_add(1)).copied().unwrap_or(0),
                all.get(off.saturating_add(2)).copied().unwrap_or(0),
                all.get(off.saturating_add(3)).copied().unwrap_or(0),
            ]);
            subs.push(sub);
        }
        Some((authority, subs))
    } else {
        None
    };

    // Wine: dlls/kernelbase/security.c WellKnownSids & WellKnownRids
    let bytes = match WellKnownSidType {
        0 => encode_sid(0, &[0]),        // WinNullSid
        1 => encode_sid(1, &[0]),        // WinWorldSid
        2 => encode_sid(2, &[0]),        // WinLocalSid
        3 => encode_sid(3, &[0]),        // WinCreatorOwnerSid
        4 => encode_sid(3, &[1]),        // WinCreatorGroupSid
        5 => encode_sid(3, &[2]),        // WinCreatorOwnerServerSid
        6 => encode_sid(3, &[3]),        // WinCreatorGroupServerSid
        7 => encode_sid(5, &[]),         // WinNtAuthoritySid
        8 => encode_sid(5, &[1]),        // WinDialupSid
        9 => encode_sid(5, &[2]),        // WinNetworkSid
        10 => encode_sid(5, &[3]),       // WinBatchSid
        11 => encode_sid(5, &[4]),       // WinInteractiveSid
        12 => encode_sid(5, &[6]),       // WinServiceSid
        13 => encode_sid(5, &[7]),       // WinAnonymousSid
        14 => encode_sid(5, &[8]),       // WinProxySid
        15 => encode_sid(5, &[9]),       // WinEnterpriseControllersSid
        16 => encode_sid(5, &[10]),      // WinSelfSid
        17 => encode_sid(5, &[11]),      // WinAuthenticatedUserSid
        18 => encode_sid(5, &[12]),      // WinRestrictedCodeSid
        19 => encode_sid(5, &[13]),      // WinTerminalServerSid
        20 => encode_sid(5, &[14]),      // WinRemoteLogonIdSid
        21 => encode_sid(5, &[5, 0, 0]), // WinLogonIdsSid
        22 => encode_sid(5, &[18]),      // WinLocalSystemSid
        23 => encode_sid(5, &[19]),      // WinLocalServiceSid
        24 => encode_sid(5, &[20]),      // WinNetworkServiceSid
        25 => encode_sid(5, &[32]),      // WinBuiltinDomainSid
        26 => encode_sid(5, &[32, 544]), // WinBuiltinAdministratorsSid
        27 => encode_sid(5, &[32, 545]), // WinBuiltinUsersSid
        28 => encode_sid(5, &[32, 546]), // WinBuiltinGuestsSid
        29 => encode_sid(5, &[32, 547]), // WinBuiltinPowerUsersSid
        30 => encode_sid(5, &[32, 548]), // WinBuiltinAccountOperatorsSid
        31 => encode_sid(5, &[32, 549]), // WinBuiltinSystemOperatorsSid
        32 => encode_sid(5, &[32, 550]), // WinBuiltinPrintOperatorsSid
        33 => encode_sid(5, &[32, 551]), // WinBuiltinBackupOperatorsSid
        34 => encode_sid(5, &[32, 552]), // WinBuiltinReplicatorSid
        35 => encode_sid(5, &[32, 554]), // WinBuiltinPreWindows2000CompatibleAccessSid
        36 => encode_sid(5, &[32, 555]), // WinBuiltinRemoteDesktopUsersSid
        37 => encode_sid(5, &[32, 556]), // WinBuiltinNetworkConfigurationOperatorsSid
        38..=50 => {
            let Some((authority, mut subs)) = parsed_domain else {
                set_last_error(ERROR_INVALID_PARAMETER);
                return false;
            };
            if subs.len() >= SID_MAX_SUB_AUTHORITIES {
                set_last_error(ERROR_INVALID_PARAMETER);
                return false;
            }
            let rid = match WellKnownSidType {
                38 => 500, // WinAccountAdministratorSid
                39 => 501, // WinAccountGuestSid
                40 => 502, // WinAccountKrbtgtSid
                41 => 512, // WinAccountDomainAdminsSid
                42 => 513, // WinAccountDomainUsersSid
                43 => 514, // WinAccountDomainGuestsSid
                44 => 515, // WinAccountComputersSid
                45 => 516, // WinAccountControllersSid
                46 => 517, // WinAccountCertAdminsSid
                47 => 518, // WinAccountSchemaAdminsSid
                48 => 519, // WinAccountEnterpriseAdminsSid
                49 => 520, // WinAccountPolicyAdminsSid
                _ => 553,  // WinAccountRasAndIasServersSid (50)
            };
            subs.push(rid);
            encode_sid_with_authority(authority, &subs)
        }
        51 => encode_sid(5, &[64, 10]),  // WinNTLMAuthenticationSid
        52 => encode_sid(5, &[64, 21]),  // WinDigestAuthenticationSid
        53 => encode_sid(5, &[64, 14]),  // WinSChannelAuthenticationSid
        54 => encode_sid(5, &[15]),      // WinThisOrganizationSid
        55 => encode_sid(5, &[1000]),    // WinOtherOrganizationSid
        56 => encode_sid(5, &[32, 557]), // WinBuiltinIncomingForestTrustBuildersSid
        57 => encode_sid(5, &[32, 558]), // WinBuiltinPerfMonitoringUsersSid
        58 => encode_sid(5, &[32, 559]), // WinBuiltinPerfLoggingUsersSid
        59 => encode_sid(5, &[32, 560]), // WinBuiltinAuthorizationAccessSid
        60 => encode_sid(5, &[32, 561]), // WinBuiltinTerminalServerLicenseServersSid
        61 => encode_sid(5, &[32, 562]), // WinBuiltinDCOMUsersSid
        66 => encode_sid(16, &[0x1000]), // WinLowLabelSid
        67 => encode_sid(16, &[0x2000]), // WinMediumLabelSid
        68 => encode_sid(16, &[0x3000]), // WinHighLabelSid
        69 => encode_sid(16, &[0x4000]), // WinSystemLabelSid
        71 => encode_sid(3, &[4]),       // WinCreatorOwnerRightsSid
        84 => encode_sid(15, &[2, 1]),   // WinBuiltinAnyPackageSid
        _ => {
            crate::faked::faked!(
                "advapi32",
                "CreateWellKnownSid: unsupported WELL_KNOWN_SID_TYPE answered ERROR_INVALID_PARAMETER"
            );
            set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
    };

    let needed = bytes.len() as u32;
    if cap < bytes.len() {
        if !crate::guest::write_user(&mut ctx.memory, cbSid, &needed.to_le_bytes()) {
            crate::guest::bad_pointer("CreateWellKnownSid", cbSid);
            set_last_error(crate::guest::ERROR_NOACCESS);
            return false;
        }
        set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    if pSid == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if !crate::guest::write_user(&mut ctx.memory, pSid, &bytes)
        || !crate::guest::write_user(&mut ctx.memory, cbSid, &needed.to_le_bytes())
    {
        set_last_error(crate::guest::ERROR_NOACCESS);
        return false;
    }
    set_last_error(0);
    true
}

#[cfg(test)]
#[path = "tests_sid_sd.rs"]
mod tests_sid_sd;
