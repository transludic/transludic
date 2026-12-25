// SPDX-License-Identifier: LGPL-2.1-or-later
//! Security descriptor strings (SDDL) read into self-relative security descriptors, as Wine's
//! dlls/sechost/security.c parses them (ConvertStringSecurityDescriptorToSecurityDescriptorW,
//! parse_sd, parse_acl, parse_sid), ported and kept here so they can be replaced as a unit;
//! ConvertStringSecurityDescriptorToSecurityDescriptorA as dlls/advapi32/security.c wraps it.
//! Copyright the Wine project authors; LGPL-2.1-or-later.
//!
//! Wine's two passes are kept: the string is sized first (a SID string constant of two letters
//! is only looked up when the descriptor is filled), then the descriptor is filled in a
//! LocalAlloc block the caller frees with LocalFree, so errors come in Wine's order.
//!
//! Differences from Wine, on purpose:
//! - The A function with a NULL string sets ERROR_INVALID_PARAMETER, as Windows does (Wine
//!   returns FALSE with the last error untouched: todo_wine in test_ConvertStringSecurityDescriptor).
//! - A SACL's flags are the SACL's control bits (S:P is SE_SACL_PROTECTED, S:AR
//!   SE_SACL_AUTO_INHERIT_REQ, S:AI SE_SACL_AUTO_INHERITED, as Microsoft's "Security Descriptor
//!   String Format" documents); Wine's parse_sd sets the DACL's bits for both.
//! - A SID string of more than SID_MAX_SUB_AUTHORITIES (15) subauthorities is ERROR_INVALID_SID
//!   (Wine writes past its SID; a SID's count is a byte).
//! - No 9x refusal (Wine's GetVersion() & 0x80000000 check): this is NT.
//! - "D:NO_ACCESS_CONTROL" (SDDL_NULL_ACL) is a NULL DACL, present: SE_DACL_PRESENT with a Dacl
//!   offset of 0 (allow all), and "S:NO_ACCESS_CONTROL" likewise a NULL SACL, as Microsoft's
//!   "Security Descriptor String Format" documents and as Windows (Vista on) writes a present
//!   NULL DACL (Wine's advapi32 tests/security.c test_ConvertSecurityDescriptorToString);
//!   Wine's parse_acl_flags skips the letters and builds an empty ACL (deny all).
//!
//! What isn't supported, as in Wine, is reported with faked!: object ACEs and their GUID fields,
//! the ACE types Wine's table lacks (conditional, resource attribute, scoped policy), SID string
//! constants Wine's table lacks, and the domain-relative constants (LA, DA, ...), which are built
//! on a machine SID of S-1-5-21-0-0-0 (Wine's get_computer_sid); likewise the process trust
//! label (TL) and access filter (FL) ACE types and the trust-protected filter (TP) and critical
//! (CR) ACE flags, which Wine's tables lack and refuse.
// provenance-file: wine-port dlls/sechost/security.c (LGPL-2.1-or-later)

use runtime::Context;

use crate::kernel32::set_last_error;

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_UNKNOWN_REVISION: u32 = 1305;
const ERROR_INVALID_ACL: u32 = 1336;
const ERROR_INVALID_SID: u32 = 1337;
const RPC_S_INVALID_STRING_UUID: u32 = 1705;

const SDDL_REVISION_1: u32 = 1;
const SID_REVISION: u8 = 1;
const ACL_REVISION: u8 = 2;
const SID_MAX_SUB_AUTHORITIES: usize = 15;
const LMEM_ZEROINIT: u32 = 0x40;

/// sizeof(SECURITY_DESCRIPTOR_RELATIVE): Revision, Sbz1, Control, then the offsets of Owner,
/// Group, Sacl and Dacl.
const SD_SIZE: u32 = 20;
const SD_OWNER: usize = 4;
const SD_GROUP: usize = 8;
const SD_SACL: usize = 12;
const SD_DACL: usize = 16;
/// sizeof(ACL).
const ACL_SIZE: u32 = 8;
/// sizeof(ACCESS_ALLOWED_ACE) - sizeof(DWORD): the header and mask before the SID.
const ACE_HEADER_SIZE: u32 = 8;

const SE_DACL_PRESENT: u16 = 0x0004;
const SE_SACL_PRESENT: u16 = 0x0010;
const SE_DACL_AUTO_INHERIT_REQ: u16 = 0x0100;
const SE_SACL_AUTO_INHERIT_REQ: u16 = 0x0200;
const SE_DACL_AUTO_INHERITED: u16 = 0x0400;
const SE_SACL_AUTO_INHERITED: u16 = 0x0800;
const SE_DACL_PROTECTED: u16 = 0x1000;
const SE_SACL_PROTECTED: u16 = 0x2000;
const SE_SELF_RELATIVE: u16 = 0x8000;

/// ace_rights: the two-letter access rights.
const ACE_RIGHTS: [(&[u8; 2], u32); 28] = [
    (b"GA", 0x1000_0000), // GENERIC_ALL
    (b"GR", 0x8000_0000), // GENERIC_READ
    (b"GW", 0x4000_0000), // GENERIC_WRITE
    (b"GX", 0x2000_0000), // GENERIC_EXECUTE
    (b"RC", 0x0002_0000), // READ_CONTROL
    (b"SD", 0x0001_0000), // DELETE
    (b"WD", 0x0004_0000), // WRITE_DAC
    (b"WO", 0x0008_0000), // WRITE_OWNER
    (b"RP", 0x10),        // ADS_RIGHT_DS_READ_PROP
    (b"WP", 0x20),        // ADS_RIGHT_DS_WRITE_PROP
    (b"CC", 0x1),         // ADS_RIGHT_DS_CREATE_CHILD
    (b"DC", 0x2),         // ADS_RIGHT_DS_DELETE_CHILD
    (b"LC", 0x4),         // ADS_RIGHT_ACTRL_DS_LIST
    (b"SW", 0x8),         // ADS_RIGHT_DS_SELF
    (b"LO", 0x80),        // ADS_RIGHT_DS_LIST_OBJECT
    (b"DT", 0x40),        // ADS_RIGHT_DS_DELETE_TREE
    (b"CR", 0x100),       // ADS_RIGHT_DS_CONTROL_ACCESS
    (b"FA", 0x001f_01ff), // FILE_ALL_ACCESS
    (b"FR", 0x0012_0089), // FILE_GENERIC_READ
    (b"FW", 0x0012_0116), // FILE_GENERIC_WRITE
    (b"FX", 0x0012_00a0), // FILE_GENERIC_EXECUTE
    (b"KA", 0x000f_003f), // KEY_ALL_ACCESS
    (b"KR", 0x0002_0019), // KEY_READ
    (b"KW", 0x0002_0006), // KEY_WRITE
    (b"KX", 0x0002_0019), // KEY_EXECUTE
    (b"NR", 0x2),         // SYSTEM_MANDATORY_LABEL_NO_READ_UP
    (b"NW", 0x1),         // SYSTEM_MANDATORY_LABEL_NO_WRITE_UP
    (b"NX", 0x4),         // SYSTEM_MANDATORY_LABEL_NO_EXECUTE_UP
];

/// well_known_sids, the ones with a string constant (the others never match a string): (constant, identifier authority (its last
/// byte), subauthorities).
const WELL_KNOWN_SIDS: [(&[u8; 2], u8, &[u32]); 32] = [
    (b"WD", 1, &[0]),       // WinWorldSid
    (b"CO", 3, &[0]),       // WinCreatorOwnerSid
    (b"CG", 3, &[1]),       // WinCreatorGroupSid
    (b"OW", 3, &[4]),       // WinCreatorOwnerRightsSid
    (b"NU", 5, &[2]),       // WinNetworkSid
    (b"IU", 5, &[4]),       // WinInteractiveSid
    (b"SU", 5, &[6]),       // WinServiceSid
    (b"AN", 5, &[7]),       // WinAnonymousSid
    (b"ED", 5, &[9]),       // WinEnterpriseControllersSid
    (b"PS", 5, &[10]),      // WinSelfSid
    (b"AU", 5, &[11]),      // WinAuthenticatedUserSid
    (b"RC", 5, &[12]),      // WinRestrictedCodeSid
    (b"SY", 5, &[18]),      // WinLocalSystemSid
    (b"LS", 5, &[19]),      // WinLocalServiceSid
    (b"NS", 5, &[20]),      // WinNetworkServiceSid
    (b"BA", 5, &[32, 544]), // WinBuiltinAdministratorsSid
    (b"BU", 5, &[32, 545]), // WinBuiltinUsersSid
    (b"BG", 5, &[32, 546]), // WinBuiltinGuestsSid
    (b"PU", 5, &[32, 547]), // WinBuiltinPowerUsersSid
    (b"AO", 5, &[32, 548]), // WinBuiltinAccountOperatorsSid
    (b"SO", 5, &[32, 549]), // WinBuiltinSystemOperatorsSid
    (b"PO", 5, &[32, 550]), // WinBuiltinPrintOperatorsSid
    (b"BO", 5, &[32, 551]), // WinBuiltinBackupOperatorsSid
    (b"RE", 5, &[32, 552]), // WinBuiltinReplicatorSid
    (b"RU", 5, &[32, 554]), // WinBuiltinPreWindows2000CompatibleAccessSid
    (b"RD", 5, &[32, 555]), // WinBuiltinRemoteDesktopUsersSid
    (b"NO", 5, &[32, 556]), // WinBuiltinNetworkConfigurationOperatorsSid
    (b"LW", 16, &[0x1000]), // WinLowLabelSid
    (b"ME", 16, &[0x2000]), // WinMediumLabelSid
    (b"HI", 16, &[0x3000]), // WinHighLabelSid
    (b"SI", 16, &[0x4000]), // WinSystemLabelSid
    (b"AC", 15, &[2, 1]),   // WinBuiltinAnyPackageSid
];

/// well_known_rids: the domain-relative constants, a RID under the machine's SID.
const WELL_KNOWN_RIDS: [(&[u8; 2], u32); 12] = [
    (b"LA", 500), // WinAccountAdministratorSid
    (b"LG", 501), // WinAccountGuestSid
    (b"DA", 512), // WinAccountDomainAdminsSid
    (b"DU", 513), // WinAccountDomainUsersSid
    (b"DG", 514), // WinAccountDomainGuestsSid
    (b"DC", 515), // WinAccountComputersSid
    (b"DD", 516), // WinAccountControllersSid
    (b"CA", 517), // WinAccountCertAdminsSid
    (b"SA", 518), // WinAccountSchemaAdminsSid
    (b"EA", 519), // WinAccountEnterpriseAdminsSid
    (b"PA", 520), // WinAccountPolicyAdminsSid
    (b"RS", 553), // WinAccountRasAndIasServersSid
];

/// get_computer_sid: S-1-5-21-0-0-0 (SECURITY_NT_NON_UNIQUE and three zero subauthorities).
const COMPUTER_SID: [u32; 4] = [21, 0, 0, 0];

/// The unit at `i`, 0 at and past the end (a C string's terminator).
fn ch(s: &[u16], i: usize) -> u16 {
    s.get(i).copied().unwrap_or(0)
}

/// Whether `s` at `i` starts with the ASCII `p` (case-sensitive: wcsncmp).
fn starts(s: &[u16], i: usize, p: &[u8]) -> bool {
    p.iter()
        .enumerate()
        .all(|(k, &c)| ch(s, i.wrapping_add(k)) == c as u16)
}

/// Whether `s` at `i` starts with the two ASCII letters `p`, ignoring case (wcsnicmp).
fn starts_nocase(s: &[u16], i: usize, p: &[u8; 2]) -> bool {
    p.iter().enumerate().all(|(k, &c)| {
        let u = ch(s, i.wrapping_add(k));
        u < 0x80 && (u as u8).eq_ignore_ascii_case(&c) && c != 0
    })
}

fn skip_spaces(s: &[u16], mut i: usize) -> usize {
    while ch(s, i) == b' ' as u16 {
        i = i.wrapping_add(1);
    }
    i
}

fn is_digit(u: u16) -> bool {
    (b'0' as u16..=b'9' as u16).contains(&u)
}

/// C's wcstoul (C99 7.24.4.1.2, as 7.20.1.4 strtoul) with a 32-bit unsigned long: white space,
/// a sign, then digits of `base` (0: 0x is hexadecimal, a leading 0 octal, else decimal; 16
/// takes an optional 0x). Overflow is ULONG_MAX; a '-' negates in the unsigned type. Returns
/// the value and the index after the number, `i` itself when there is none.
fn wcstoul(s: &[u16], i: usize, base: u32) -> (u32, usize) {
    let mut j = i;
    while matches!(ch(s, j), 0x20 | 0x09..=0x0d) {
        j = j.wrapping_add(1);
    }
    let neg = ch(s, j) == b'-' as u16;
    if neg || ch(s, j) == b'+' as u16 {
        j = j.wrapping_add(1);
    }
    let hex_digit = |u: u16| {
        char::from_u32(u as u32)
            .and_then(|c| c.to_digit(16))
            .is_some()
    };
    let prefixed = ch(s, j) == b'0' as u16
        && (ch(s, j.wrapping_add(1)) | 0x20) == b'x' as u16
        && hex_digit(ch(s, j.wrapping_add(2)));
    let mut base = base;
    if (base == 0 || base == 16) && prefixed {
        j = j.wrapping_add(2);
        base = 16;
    } else if base == 0 {
        base = if ch(s, j) == b'0' as u16 { 8 } else { 10 };
    }
    let mut acc: u64 = 0;
    let mut over = false;
    let start = j;
    while let Some(d) = char::from_u32(ch(s, j) as u32).and_then(|c| c.to_digit(base)) {
        acc = acc.wrapping_mul(base as u64).wrapping_add(d as u64);
        if acc > u32::MAX as u64 {
            over = true;
            acc = u32::MAX as u64;
        }
        j = j.wrapping_add(1);
    }
    if j == start {
        return (0, i);
    }
    let v = if over {
        u32::MAX
    } else if neg {
        (acc as u32).wrapping_neg()
    } else {
        acc as u32
    };
    (v, j)
}

/// GetSidLengthRequired.
fn sid_length(count: usize) -> u32 {
    8u32.wrapping_add(4u32.wrapping_mul(count as u32))
}

/// A SID's bytes: revision, count, the 6-byte authority (big-endian), the subauthorities.
fn sid_bytes(authority: u32, subs: &[u32]) -> Vec<u8> {
    let mut v = vec![SID_REVISION, subs.len() as u8, 0, 0];
    v.extend_from_slice(&authority.to_be_bytes());
    for s in subs {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

// provenance: wine-port dlls/sechost/security.c parse_token (LGPL-2.1-or-later)
/// parse_token: one number of an S-R-I-S... string (0x hexadecimal, else decimal) and the '-'
/// after it. None, at `i`, when there is no number there.
fn parse_token(s: &[u16], i: usize) -> Option<(u32, usize)> {
    let (v, mut j) = if ch(s, i) == b'0' as u16 && (ch(s, i.wrapping_add(1)) | 0x20) == b'x' as u16
    {
        // wcstoul's end is its argument when it reads no number: Wine's string + 2.
        wcstoul(s, i.wrapping_add(2), 16)
    } else if is_digit(ch(s, i)) || ch(s, i) == b'-' as u16 {
        wcstoul(s, i, 10)
    } else {
        return None;
    };
    if ch(s, j) == b'-' as u16 {
        j = j.wrapping_add(1);
    }
    Some((v, j))
}

// provenance: wine-port dlls/sechost/security.c get_sid_size (LGPL-2.1-or-later)
/// get_sid_size: the size of the SID at `i` and where its text ends.
fn get_sid_size(s: &[u16], i: usize) -> (u32, usize) {
    if (ch(s, i) | 0x20) == b's' as u16 && ch(s, i.wrapping_add(1)) == b'-' as u16 {
        let mut j = i.wrapping_add(2);
        let mut tokens = 0usize;
        while let Some((_, next)) = parse_token(s, j) {
            tokens = tokens.wrapping_add(1);
            j = next;
        }
        if tokens >= 3 {
            return (sid_length(tokens.wrapping_sub(2)), j);
        }
        return (sid_length(0), j);
    }
    let end = i.wrapping_add(2);
    if let Some((_, _, subs)) = WELL_KNOWN_SIDS
        .iter()
        .find(|(name, _, _)| starts_nocase(s, i, name))
    {
        return (sid_length(subs.len()), end);
    }
    if WELL_KNOWN_RIDS
        .iter()
        .any(|(name, _)| starts_nocase(s, i, name))
    {
        return (sid_length(COMPUTER_SID.len().wrapping_add(1)), end);
    }
    (sid_length(0), end)
}

// provenance: wine-port dlls/sechost/security.c parse_sid (LGPL-2.1-or-later)
/// parse_sid: the SID at `i` (after spaces): its size and where its text ends, and with `fill`
/// its bytes. The size alone takes any two characters; filling looks the constant up. Errors
/// are the last error to set (ERROR_INVALID_SID).
fn parse_sid(s: &[u16], i: usize, fill: bool) -> Result<(u32, usize, Vec<u8>), u32> {
    let i = skip_spaces(s, i);
    if ch(s, i) == 0 || ch(s, i.wrapping_add(1)) == 0 {
        return Err(ERROR_INVALID_SID);
    }
    let (size, end) = get_sid_size(s, i);
    if !fill {
        return Ok((size, end, Vec::new()));
    }
    if (ch(s, i) | 0x20) == b's' as u16 && ch(s, i.wrapping_add(1)) == b'-' as u16 {
        let count = size.wrapping_sub(sid_length(0)).wrapping_shr(2) as usize;
        let j = i.wrapping_add(2);
        let (revision, j) = parse_token(s, j).unwrap_or((0, j));
        if revision != SDDL_REVISION_1 || count == 0 || count > SID_MAX_SUB_AUTHORITIES {
            return Err(ERROR_INVALID_SID);
        }
        // Authorities past 2^32 - 1 aren't read (nor by Windows): the top two bytes are 0.
        let (authority, mut j) = parse_token(s, j).unwrap_or((0, j));
        let mut subs = Vec::with_capacity(count);
        while let Some((v, next)) = parse_token(s, j) {
            subs.push(v);
            j = next;
        }
        if subs.len() != count {
            return Err(ERROR_INVALID_SID);
        }
        return Ok((size, end, sid_bytes(authority, &subs)));
    }
    if let Some((_, authority, subs)) = WELL_KNOWN_SIDS
        .iter()
        .find(|(name, _, _)| starts_nocase(s, i, name))
    {
        return Ok((size, end, sid_bytes(*authority as u32, subs)));
    }
    if let Some((_, rid)) = WELL_KNOWN_RIDS
        .iter()
        .find(|(name, _)| starts_nocase(s, i, name))
    {
        crate::faked::faked!(
            "advapi32",
            "ConvertStringSecurityDescriptorToSecurityDescriptor: a domain-relative SID constant (LA, DA, ...) is under S-1-5-21-0-0-0, not the machine's SID (Wine's get_computer_sid)"
        );
        let mut subs = COMPUTER_SID.to_vec();
        subs.push(*rid);
        return Ok((size, end, sid_bytes(5, &subs)));
    }
    crate::faked::faked!(
        "advapi32",
        "ConvertStringSecurityDescriptorToSecurityDescriptor: a SID string constant Wine's table lacks is ERROR_INVALID_SID (Windows knows more, such as RA, MU, LU, IS)"
    );
    Err(ERROR_INVALID_SID)
}

// provenance: wine-port dlls/sechost/security.c parse_acl_flags (LGPL-2.1-or-later)
/// parse_acl_flags: P, AR and AI before the first ACE, as (protected, auto-inherit requested,
/// auto-inherited); other characters are skipped.
fn parse_acl_flags(s: &[u16], mut i: usize) -> ((bool, bool, bool), usize) {
    let mut flags = (false, false, false);
    while ch(s, i) != 0 && ch(s, i) != b'(' as u16 {
        if ch(s, i) == b'P' as u16 {
            flags.0 = true;
        } else if ch(s, i) == b'A' as u16 {
            i = i.wrapping_add(1);
            if ch(s, i) == b'R' as u16 {
                flags.1 = true;
            } else if ch(s, i) == b'I' as u16 {
                flags.2 = true;
            }
        }
        i = i.wrapping_add(1);
    }
    (flags, i)
}

// provenance: wine-port dlls/sechost/security.c parse_ace_type (LGPL-2.1-or-later)
/// parse_ace_type: the ACE type at `i` (after spaces) and the index after it; (0, i) when
/// there is none Wine knows.
fn parse_ace_type(s: &[u16], i: usize) -> (u8, usize) {
    const TYPES: [(&[u8], u8); 5] = [
        (b"AL", 3),    // SYSTEM_ALARM_ACE_TYPE
        (b"AU", 2),    // SYSTEM_AUDIT_ACE_TYPE
        (b"A", 0),     // ACCESS_ALLOWED_ACE_TYPE
        (b"D", 1),     // ACCESS_DENIED_ACE_TYPE
        (b"ML", 0x11), // SYSTEM_MANDATORY_LABEL_ACE_TYPE
    ];
    let j = skip_spaces(s, i);
    for (text, ty) in TYPES {
        if starts(s, j, text) {
            return (ty, j.wrapping_add(text.len()));
        }
    }
    // Windows' other types: object ACEs, conditional, resource attribute, scoped policy.
    const OTHERS: [&[u8]; 11] = [
        b"OA", b"OD", b"OU", b"OL", b"XA", b"XD", b"XU", b"ZA", b"RA", b"SP", b"SC",
    ];
    if OTHERS.iter().any(|t| starts(s, j, t)) {
        crate::faked::faked!(
            "advapi32",
            "ConvertStringSecurityDescriptorToSecurityDescriptor: object, conditional, resource attribute and scoped policy ACEs are refused as Wine refuses them (Windows reads them)"
        );
    }
    // SDDL_PROCESS_TRUST_LABEL (SYSTEM_PROCESS_TRUST_LABEL_ACE_TYPE, 0x14) and
    // SDDL_ACCESS_FILTER (SYSTEM_ACCESS_FILTER_ACE_TYPE, 0x15): not in Wine's table either.
    if starts(s, j, b"TL") || starts(s, j, b"FL") {
        crate::faked::faked!(
            "advapi32",
            "ConvertStringSecurityDescriptorToSecurityDescriptor: process trust label (TL) and access filter (FL) ACEs are refused as Wine refuses them (Windows reads them)"
        );
    }
    (0, i)
}

// provenance: wine-port dlls/sechost/security.c parse_ace_flag (LGPL-2.1-or-later)
fn parse_ace_flag(s: &[u16], i: usize) -> u8 {
    const FLAGS: [(&[u8], u8); 7] = [
        (b"CI", 0x02), // CONTAINER_INHERIT_ACE
        (b"FA", 0x80), // FAILED_ACCESS_ACE_FLAG
        (b"ID", 0x10), // INHERITED_ACE
        (b"IO", 0x08), // INHERIT_ONLY_ACE
        (b"NP", 0x04), // NO_PROPAGATE_INHERIT_ACE
        (b"OI", 0x01), // OBJECT_INHERIT_ACE
        (b"SA", 0x40), // SUCCESSFUL_ACCESS_ACE_FLAG
    ];
    FLAGS
        .iter()
        .find(|(text, _)| starts(s, i, text))
        .map_or(0, |(_, f)| *f)
}

// provenance: wine-port dlls/sechost/security.c parse_ace_flags (LGPL-2.1-or-later)
/// parse_ace_flags: the flags up to the next ';' and the index of that ';'; (0, i) at a
/// two letters that aren't a flag (the caller then finds no ';').
fn parse_ace_flags(s: &[u16], i: usize) -> (u8, usize) {
    let mut j = skip_spaces(s, i);
    let mut flags = 0u8;
    while ch(s, j) != b';' as u16 {
        let flag = parse_ace_flag(s, j);
        if flag == 0 {
            // SDDL_TRUST_PROTECTED_FILTER (TRUST_PROTECTED_FILTER_ACE_FLAG, 0x40) and
            // SDDL_CRITICAL (CRITICAL_ACE_FLAG, 0x20): not in Wine's table either.
            if starts(s, j, b"TP") || starts(s, j, b"CR") {
                crate::faked::faked!(
                    "advapi32",
                    "ConvertStringSecurityDescriptorToSecurityDescriptor: the trust-protected filter (TP) and critical (CR) ACE flags are ERROR_INVALID_ACL as in Wine (Windows reads them)"
                );
            }
            return (0, i);
        }
        flags |= flag;
        j = j.wrapping_add(2);
    }
    (flags, j)
}

// provenance: wine-port dlls/sechost/security.c parse_ace_right (LGPL-2.1-or-later)
/// parse_ace_right: a number (wcstoul, base 0) or a two-letter right; 0 when neither.
fn parse_ace_right(s: &[u16], i: usize) -> (u32, usize) {
    if is_digit(ch(s, i)) {
        return wcstoul(s, i, 0);
    }
    ACE_RIGHTS
        .iter()
        .find(|(text, _)| starts(s, i, *text))
        .map_or((0, i), |(_, v)| (*v, i.wrapping_add(2)))
}

// provenance: wine-port dlls/sechost/security.c parse_ace_rights (LGPL-2.1-or-later)
/// parse_ace_rights: the rights up to the next ';' and the index of that ';'; (0, i) when one
/// isn't a right (or is 0).
fn parse_ace_rights(s: &[u16], i: usize) -> (u32, usize) {
    let mut j = skip_spaces(s, i);
    let mut rights = 0u32;
    while ch(s, j) != b';' as u16 {
        let (right, next) = parse_ace_right(s, j);
        if right == 0 {
            return (0, i);
        }
        rights |= right;
        j = next;
    }
    (rights, j)
}

/// An ACL's text read: its flags, its size and (filling) its bytes.
struct Acl {
    flags: (bool, bool, bool),
    size: u32,
    bytes: Vec<u8>,
}

// provenance: wine-port dlls/sechost/security.c parse_acl (LGPL-2.1-or-later)
/// parse_acl: the flags, then each "(type;flags;rights;guid;guid;sid)". A bad ACE type is
/// RPC_S_INVALID_STRING_UUID, anything else wrong ERROR_INVALID_ACL.
fn parse_acl(s: &[u16], fill: bool) -> Result<Acl, u32> {
    let (flags, mut i) = parse_acl_flags(s, 0);
    let mut length = ACL_SIZE;
    let mut count: u16 = 0;
    let mut aces = Vec::new();
    while ch(s, i) == b'(' as u16 {
        i = i.wrapping_add(1);
        let (ty, j) = parse_ace_type(s, i);
        i = j;
        if ch(s, i) != b';' as u16 {
            return Err(RPC_S_INVALID_STRING_UUID);
        }
        i = i.wrapping_add(1);
        let (ace_flags, j) = parse_ace_flags(s, i);
        i = j;
        if ch(s, i) != b';' as u16 {
            return Err(ERROR_INVALID_ACL);
        }
        i = i.wrapping_add(1);
        let (mask, j) = parse_ace_rights(s, i);
        i = j;
        if ch(s, i) != b';' as u16 {
            return Err(ERROR_INVALID_ACL);
        }
        i = i.wrapping_add(1);
        // The object GUID and the inherited object GUID: only empty ones (no object ACEs).
        for _ in 0..2 {
            i = skip_spaces(s, i);
            if ch(s, i) != b';' as u16 {
                crate::faked::faked!(
                    "advapi32",
                    "ConvertStringSecurityDescriptorToSecurityDescriptor: an ACE's object GUID is ERROR_INVALID_ACL, as in Wine (no object ACEs)"
                );
                return Err(ERROR_INVALID_ACL);
            }
            i = i.wrapping_add(1);
        }
        let (sid_size, j, sid) = parse_sid(s, i, fill).map_err(|_| ERROR_INVALID_ACL)?;
        i = skip_spaces(s, j);
        if ch(s, i) != b')' as u16 {
            return Err(ERROR_INVALID_ACL);
        }
        i = skip_spaces(s, i.wrapping_add(1));
        let ace_size = ACE_HEADER_SIZE.wrapping_add(sid_size);
        length = length.wrapping_add(ace_size);
        if fill {
            aces.push(ty);
            aces.push(ace_flags);
            aces.extend_from_slice(&(ace_size as u16).to_le_bytes());
            aces.extend_from_slice(&mask.to_le_bytes());
            aces.extend_from_slice(&sid);
        }
        count = count.wrapping_add(1);
    }
    if length > 0xffff {
        return Err(ERROR_INVALID_ACL);
    }
    let mut bytes = Vec::new();
    if fill {
        bytes.extend_from_slice(&[ACL_REVISION, 0]);
        bytes.extend_from_slice(&(length as u16).to_le_bytes());
        bytes.extend_from_slice(&count.to_le_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(&aces);
    }
    Ok(Acl {
        flags,
        size: length,
        bytes,
    })
}

/// "NO_ACCESS_CONTROL" (SDDL_NULL_ACL) as an ACL's whole text: a NULL ACL (Microsoft's
/// "Security Descriptor String Format"; Wine lacks it). With flags or ACEs beside it, it is
/// read as Wine reads it (no oracle for those forms).
fn is_null_acl(tok: &[u16]) -> bool {
    tok.iter()
        .copied()
        .eq(b"NO_ACCESS_CONTROL".iter().map(|&b| b as u16))
}

/// Write `v` at `at` of the descriptor's bytes (its header is there from the start).
fn put_u32(sd: &mut [u8], at: usize, v: u32) {
    if let Some(dst) = sd.get_mut(at..at.wrapping_add(4)) {
        for (d, b) in dst.iter_mut().zip(v.to_le_bytes()) {
            *d = b;
        }
    }
}

// provenance: wine-port dlls/sechost/security.c parse_sd (LGPL-2.1-or-later)
/// parse_sd: "O:sid", "G:sid", "D:acl" and "S:acl" parts, each up to the letter before the
/// next ':'. The descriptor's size, and filling, its bytes (header included: revision 1,
/// SE_SELF_RELATIVE, as ConvertStringSecurityDescriptorToSecurityDescriptorW sets them).
fn parse_sd(s: &[u16], fill: bool) -> Result<(u32, Vec<u8>), u32> {
    let mut size = SD_SIZE;
    let mut sd = vec![0u8; SD_SIZE as usize];
    if let Some(r) = sd.first_mut() {
        *r = SID_REVISION;
    }
    let mut control: u16 = SE_SELF_RELATIVE;
    let mut i = skip_spaces(s, 0);
    while ch(s, i) != 0 {
        let kind = ch(s, i);
        i = i.wrapping_add(1);
        if ch(s, i) != b':' as u16 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        i = i.wrapping_add(1);
        // The part ends at the letter before the next ':' (or at the end).
        let mut end = i;
        while ch(s, end) != 0 && ch(s, end) != b':' as u16 {
            end = end.wrapping_add(1);
        }
        if ch(s, end) != 0 {
            if end == i {
                // "X::": Wine's token would have a length of -1.
                return Err(ERROR_INVALID_PARAMETER);
            }
            end = end.wrapping_sub(1);
        }
        let tok = s.get(i..end).unwrap_or(&[]);
        let offset = sd.len() as u32;
        match kind {
            0x4f | 0x47 => {
                // 'O', 'G'
                let (bytes, _, sid) = parse_sid(tok, 0, fill)?;
                if fill {
                    put_u32(
                        &mut sd,
                        if kind == 0x4f { SD_OWNER } else { SD_GROUP },
                        offset,
                    );
                    sd.extend_from_slice(&sid);
                }
                size = size.wrapping_add(bytes);
            }
            0x44 | 0x53 if is_null_acl(tok) => {
                // 'D', 'S' NO_ACCESS_CONTROL: present, at offset 0, no bytes.
                control |= if kind == 0x44 {
                    SE_DACL_PRESENT
                } else {
                    SE_SACL_PRESENT
                };
            }
            0x44 | 0x53 => {
                // 'D', 'S'
                let acl = parse_acl(tok, fill)?;
                if fill {
                    let dacl = kind == 0x44;
                    let (p, r, a) = acl.flags;
                    let bits = |d: u16, s: u16| if dacl { d } else { s };
                    control |= bits(SE_DACL_PRESENT, SE_SACL_PRESENT);
                    if p {
                        control |= bits(SE_DACL_PROTECTED, SE_SACL_PROTECTED);
                    }
                    if r {
                        control |= bits(SE_DACL_AUTO_INHERIT_REQ, SE_SACL_AUTO_INHERIT_REQ);
                    }
                    if a {
                        control |= bits(SE_DACL_AUTO_INHERITED, SE_SACL_AUTO_INHERITED);
                    }
                    put_u32(&mut sd, if dacl { SD_DACL } else { SD_SACL }, offset);
                    sd.extend_from_slice(&acl.bytes);
                }
                size = size.wrapping_add(acl.size);
            }
            _ => return Err(ERROR_INVALID_PARAMETER),
        }
        i = end;
    }
    if let Some(dst) = sd.get_mut(2..4) {
        for (d, b) in dst.iter_mut().zip(control.to_le_bytes()) {
            *d = b;
        }
    }
    Ok((size, sd))
}

/// A W function's string: its units up to the terminator (or where guest memory ends).
fn wide_units(ctx: &Context, addr: u32) -> Vec<u16> {
    let mut units = Vec::new();
    let mut at = addr;
    while let Some(u) = crate::guest::bytes(&ctx.memory, at, 2)
        .and_then(|b| Some(u16::from_le_bytes([*b.first()?, *b.get(1)?])))
    {
        if u == 0 {
            break;
        }
        units.push(u);
        at = at.wrapping_add(2);
    }
    units
}

/// An A function's string in UTF-16 through the ANSI code page (Windows-1252), as strdupAW.
fn ansi_units(ctx: &Context, addr: u32) -> Vec<u16> {
    let mut units = Vec::new();
    let mut at = addr;
    while let Some(&b) = crate::guest::bytes(&ctx.memory, at, 1).and_then(|s| s.first()) {
        if b == 0 {
            break;
        }
        units.push(crate::kernel32::cp1252_to_unicode(b));
        at = at.wrapping_add(1);
    }
    units
}

// provenance: wine-port dlls/sechost/security.c ConvertStringSecurityDescriptorToSecurityDescriptorW (LGPL-2.1-or-later)
/// The descriptor `s` describes, in a LocalAlloc block written to *sd; its size to *ret_size
/// when that isn't NULL.
fn convert(ctx: &mut Context, s: Option<Vec<u16>>, revision: u32, sd: u32, ret_size: u32) -> bool {
    let Some(s) = s.filter(|_| sd != 0) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if revision != SDDL_REVISION_1 {
        set_last_error(ERROR_UNKNOWN_REVISION);
        return false;
    }
    let size = match parse_sd(&s, false) {
        Ok((size, _)) => size,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    let block = crate::kernel32::LocalAlloc(ctx, LMEM_ZEROINIT, size);
    if block == 0 {
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return false;
    }
    ctx.memory.write::<u32>(sd, block);
    let bytes = match parse_sd(&s, true) {
        Ok((_, bytes)) => bytes,
        Err(e) => {
            crate::kernel32::LocalFree(ctx, block);
            set_last_error(e);
            return false;
        }
    };
    for (k, b) in bytes.iter().take(size as usize).enumerate() {
        ctx.memory.write::<u8>(block.wrapping_add(k as u32), *b);
    }
    if ret_size != 0 {
        ctx.memory.write::<u32>(ret_size, size);
    }
    true
}

/// ConvertStringSecurityDescriptorToSecurityDescriptorW: a security descriptor string (SDDL,
/// revision 1) as a self-relative security descriptor the caller frees with LocalFree.
// Wine: dlls/sechost/security.c ConvertStringSecurityDescriptorToSecurityDescriptorW
#[win32_derive::dllexport]
pub fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
    ctx: &mut Context,
    StringSecurityDescriptor: u32,
    StringSDRevision: u32,
    SecurityDescriptor: u32,
    SecurityDescriptorSize: u32,
) -> bool {
    let s = (StringSecurityDescriptor != 0).then(|| wide_units(ctx, StringSecurityDescriptor));
    convert(
        ctx,
        s,
        StringSDRevision,
        SecurityDescriptor,
        SecurityDescriptorSize,
    )
}

// provenance: wine-port dlls/advapi32/security.c ConvertStringSecurityDescriptorToSecurityDescriptorA (LGPL-2.1-or-later)
/// ConvertStringSecurityDescriptorToSecurityDescriptorA: the W function on the string in the
/// ANSI code page. A NULL string is ERROR_INVALID_PARAMETER, as on Windows (todo_wine).
// Wine: dlls/advapi32/security.c ConvertStringSecurityDescriptorToSecurityDescriptorA
#[win32_derive::dllexport]
pub fn ConvertStringSecurityDescriptorToSecurityDescriptorA(
    ctx: &mut Context,
    StringSecurityDescriptor: u32,
    StringSDRevision: u32,
    SecurityDescriptor: u32,
    SecurityDescriptorSize: u32,
) -> bool {
    let s = (StringSecurityDescriptor != 0).then(|| ansi_units(ctx, StringSecurityDescriptor));
    convert(
        ctx,
        s,
        StringSDRevision,
        SecurityDescriptor,
        SecurityDescriptorSize,
    )
}

const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_SECURITY_DESCR: u32 = 1338;
const SE_OWNER_DEFAULTED: u16 = 0x0001;
const SE_GROUP_DEFAULTED: u16 = 0x0002;
const SE_DACL_DEFAULTED: u16 = 0x0008;

fn convert_string_sid_to_sid(ctx: &mut Context, s: Option<Vec<u16>>, sid_out: u32) -> bool {
    let Some(s) = s.filter(|_| sid_out != 0) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let (_, end, bytes) = match parse_sid(&s, 0, true) {
        Ok(res) => res,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    if skip_spaces(&s, end) != s.len() {
        set_last_error(ERROR_INVALID_SID);
        return false;
    }
    let block = crate::kernel32::LocalAlloc(ctx, LMEM_ZEROINIT, bytes.len() as u32);
    if block == 0 {
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return false;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, block, &bytes);
    let _ = crate::guest::write_user(&mut ctx.memory, sid_out, &block.to_le_bytes());
    set_last_error(0);
    true
}

/// ConvertStringSidToSidW: parses an SDDL SID string into a LocalAlloc SID buffer.
// Wine: dlls/sechost/security.c ConvertStringSidToSidW
#[win32_derive::dllexport]
pub fn ConvertStringSidToSidW(ctx: &mut Context, StringSid: u32, Sid: u32) -> bool {
    let s = (StringSid != 0).then(|| wide_units(ctx, StringSid));
    convert_string_sid_to_sid(ctx, s, Sid)
}

/// ConvertStringSidToSidA: ANSI wrapper over ConvertStringSidToSidW.
// Wine: dlls/advapi32/security.c ConvertStringSidToSidA
#[win32_derive::dllexport]
pub fn ConvertStringSidToSidA(ctx: &mut Context, StringSid: u32, Sid: u32) -> bool {
    let s = (StringSid != 0).then(|| ansi_units(ctx, StringSid));
    convert_string_sid_to_sid(ctx, s, Sid)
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
    let _ = crate::guest::write_user(&mut ctx.memory, StringSid, &block.to_le_bytes());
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
    let _ = crate::guest::write_user(&mut ctx.memory, StringSid, &block.to_le_bytes());
    set_last_error(0);
    true
}

fn sd_field(ctx: &Context, sd: u32, offset: u32) -> Result<(u16, u32), u32> {
    if sd == 0 {
        return Err(ERROR_INVALID_PARAMETER);
    }
    let Some(raw) = crate::guest::bytes(&ctx.memory, sd, SD_SIZE as usize) else {
        return Err(ERROR_INVALID_SECURITY_DESCR);
    };
    if raw.first().copied().unwrap_or(0) != 1 {
        return Err(ERROR_UNKNOWN_REVISION);
    }
    let control = u16::from_le_bytes([
        raw.get(2).copied().unwrap_or(0),
        raw.get(3).copied().unwrap_or(0),
    ]);
    let off = offset as usize;
    let val = u32::from_le_bytes([
        raw.get(off).copied().unwrap_or(0),
        raw.get(off.saturating_add(1)).copied().unwrap_or(0),
        raw.get(off.saturating_add(2)).copied().unwrap_or(0),
        raw.get(off.saturating_add(3)).copied().unwrap_or(0),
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
    let (control, dacl) = match sd_field(ctx, pSecurityDescriptor, SD_DACL as u32) {
        Ok(v) => v,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    let present = control & SE_DACL_PRESENT != 0;
    if lpbDaclPresent != 0 {
        let _ = crate::guest::write_user(
            &mut ctx.memory,
            lpbDaclPresent,
            &(u32::from(present)).to_le_bytes(),
        );
    }
    if present {
        if pDacl != 0 {
            let _ = crate::guest::write_user(&mut ctx.memory, pDacl, &dacl.to_le_bytes());
        }
        if lpbDaclDefaulted != 0 {
            let defaulted = u32::from(control & SE_DACL_DEFAULTED != 0);
            let _ = crate::guest::write_user(
                &mut ctx.memory,
                lpbDaclDefaulted,
                &defaulted.to_le_bytes(),
            );
        }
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
    let (control, owner) = match sd_field(ctx, pSecurityDescriptor, SD_OWNER as u32) {
        Ok(v) => v,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    if pOwner != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, pOwner, &owner.to_le_bytes());
    }
    if lpbOwnerDefaulted != 0 {
        let defaulted = u32::from(control & SE_OWNER_DEFAULTED != 0);
        let _ =
            crate::guest::write_user(&mut ctx.memory, lpbOwnerDefaulted, &defaulted.to_le_bytes());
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
    let (control, group) = match sd_field(ctx, pSecurityDescriptor, SD_GROUP as u32) {
        Ok(v) => v,
        Err(e) => {
            set_last_error(e);
            return false;
        }
    };
    if pGroup != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, pGroup, &group.to_le_bytes());
    }
    if lpbGroupDefaulted != 0 {
        let defaulted = u32::from(control & SE_GROUP_DEFAULTED != 0);
        let _ =
            crate::guest::write_user(&mut ctx.memory, lpbGroupDefaulted, &defaulted.to_le_bytes());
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
    let bytes = match WellKnownSidType {
        0 => sid_bytes(0, &[0]),        // WinNullSid
        1 => sid_bytes(1, &[0]),        // WinWorldSid
        2 => sid_bytes(2, &[0]),        // WinLocalSid
        3 => sid_bytes(3, &[0]),        // WinCreatorOwnerSid
        4 => sid_bytes(3, &[1]),        // WinCreatorGroupSid
        7 => sid_bytes(5, &[]),         // WinNtAuthoritySid
        8 => sid_bytes(5, &[1]),        // WinDialupSid
        9 => sid_bytes(5, &[2]),        // WinNetworkSid
        10 => sid_bytes(5, &[3]),       // WinBatchSid
        11 => sid_bytes(5, &[4]),       // WinInteractiveSid
        12 => sid_bytes(5, &[6]),       // WinServiceSid
        13 => sid_bytes(5, &[7]),       // WinAnonymousSid
        14 => sid_bytes(5, &[8]),       // WinProxySid
        15 => sid_bytes(5, &[9]),       // WinEnterpriseControllersSid
        16 => sid_bytes(5, &[10]),      // WinSelfSid
        17 => sid_bytes(5, &[11]),      // WinAuthenticatedUserSid
        18 => sid_bytes(5, &[12]),      // WinRestrictedCodeSid
        19 => sid_bytes(5, &[13]),      // WinTerminalServerSid
        22 => sid_bytes(5, &[18]),      // WinLocalSystemSid
        23 => sid_bytes(5, &[19]),      // WinLocalServiceSid
        24 => sid_bytes(5, &[20]),      // WinNetworkServiceSid
        26 => sid_bytes(5, &[32, 544]), // WinBuiltinAdministratorsSid
        27 => sid_bytes(5, &[32, 545]), // WinBuiltinUsersSid
        28 => sid_bytes(5, &[32, 546]), // WinBuiltinGuestsSid
        29 => sid_bytes(5, &[32, 547]), // WinBuiltinPowerUsersSid
        30 => sid_bytes(5, &[32, 548]), // WinBuiltinAccountOperatorsSid
        31 => sid_bytes(5, &[32, 549]), // WinBuiltinSystemOperatorsSid
        32 => sid_bytes(5, &[32, 550]), // WinBuiltinPrintOperatorsSid
        33 => sid_bytes(5, &[32, 551]), // WinBuiltinBackupOperatorsSid
        34 => sid_bytes(5, &[32, 552]), // WinBuiltinReplicatorSid
        38 | 39 | 41 | 42 | 43 => {
            let rid = match WellKnownSidType {
                38 => 500, // WinAccountAdministratorSid
                39 => 501, // WinAccountGuestSid
                41 => 512, // WinAccountDomainAdminsSid
                42 => 513, // WinAccountDomainUsersSid
                _ => 514,  // WinAccountDomainGuestsSid
            };
            let mut subs = if DomainSid != 0 {
                let Some(head) = crate::guest::bytes(&ctx.memory, DomainSid, 8) else {
                    set_last_error(ERROR_INVALID_SID);
                    return false;
                };
                let cnt = head.get(1).copied().unwrap_or(0) as usize;
                if head.first().copied() != Some(SID_REVISION) || cnt >= SID_MAX_SUB_AUTHORITIES {
                    set_last_error(ERROR_INVALID_SID);
                    return false;
                }
                let mut v = Vec::with_capacity(cnt.saturating_add(1));
                for i in 0..cnt {
                    let off = DomainSid
                        .wrapping_add(8)
                        .wrapping_add((i as u32).wrapping_mul(4));
                    v.push(ctx.memory.read::<u32>(off));
                }
                v
            } else {
                COMPUTER_SID.to_vec()
            };
            subs.push(rid);
            sid_bytes(5, &subs)
        }
        66 => sid_bytes(16, &[0x1000]), // WinLowLabelSid
        67 => sid_bytes(16, &[0x2000]), // WinMediumLabelSid
        68 => sid_bytes(16, &[0x3000]), // WinHighLabelSid
        69 => sid_bytes(16, &[0x4000]), // WinSystemLabelSid
        _ => {
            set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
    };
    let cap = ctx.memory.read::<u32>(cbSid) as usize;
    let needed = bytes.len() as u32;
    let _ = crate::guest::write_user(&mut ctx.memory, cbSid, &needed.to_le_bytes());
    if pSid == 0 || cap < bytes.len() {
        set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, pSid, &bytes);
    set_last_error(0);
    true
}

#[cfg(test)]
#[path = "tests_sddl.rs"]
mod tests;
#[cfg(test)]
#[path = "tests_sid_sd.rs"]
mod tests_sid_sd;
