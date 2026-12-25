// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// WinVerifyTrust follows Wine (found by the provenance review, issue 628 follow-up); the rest is
// this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/wintrust/wintrust_main.c:
//   Copyright 2001 Rein Klazes
//   Copyright 2007 Juan Lang
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! wintrust.dll: WinVerifyTrust, the Authenticode check programs run on their own files. Which
//! files are unsigned is answered as Wine does; a signature that is present isn't verified
//! (winapi has no Authenticode verifier or root certificate store), so a signed file is
//! trusted, reported through faked!.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::sync::Mutex;

use runtime::Context;

const ERROR_SUCCESS: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_OUTOFMEMORY: u32 = 14;
const ERROR_INVALID_PARAMETER: u32 = 87;
const TRUST_E_SUBJECT_FORM_UNKNOWN: u32 = 0x800b_0003;
const TRUST_E_NOSIGNATURE: u32 = 0x800b_0100;

// WINTRUST_DATA (32-bit; Wine: include/wintrust.h).
const WTD_UNION_CHOICE: u32 = 20;
const WTD_FILE: u32 = 24;
const WTD_STATE_ACTION: u32 = 28;
/// WVT_ISINSTRUCT(WINTRUST_DATA, cbStruct, dwStateAction): the field's end.
const WTD_STATE_ACTION_END: u32 = 32;
const WTD_STATE_DATA: u32 = 32;
const WTD_STATE_DATA_END: u32 = 36;
const WTD_PROV_FLAGS: u32 = 40;
const WTD_PROV_FLAGS_END: u32 = 44;
const WTD_SIGNATURE_SETTINGS: u32 = 48;
const WTD_SIGNATURE_SETTINGS_END: u32 = 52;
const WTD_CHOICE_FILE: u32 = 1;
const WTD_CHOICE_CATALOG: u32 = 2;
const WTD_CHOICE_CERT: u32 = 5;
const WTD_STATEACTION_IGNORE: u32 = 0;
const WTD_STATEACTION_VERIFY: u32 = 1;
const WTD_STATEACTION_CLOSE: u32 = 2;
/// WINTRUST_FILE_INFO.pcwszFilePath (hFile follows at 8).
const WFI_FILE_PATH: u32 = 4;

// CRYPT_PROVIDER_DATA (32-bit, #pragma pack(push, 8); Wine: include/wintrust.h).
const CRYPT_PROVIDER_DATA_SIZE: u32 = 136;
const CPD_CB_STRUCT: u32 = 0;
const CPD_P_WINTRUST_DATA: u32 = 4;
const CPD_H_WND_PARENT: u32 = 12;
const CPD_PG_ACTION_ID: u32 = 16;
const CPD_CS_SIGNERS: u32 = 64;
const CPD_PAS_SIGNERS: u32 = 68;
const CPD_DW_PROV_FLAGS: u32 = 108;
const CPD_DW_FINAL_ERROR: u32 = 112;
const CPD_P_SIG_SETTINGS: u32 = 132;

// CRYPT_PROVIDER_SGNR, CRYPT_PROVIDER_CERT, CERT_CONTEXT, CERT_INFO (32-bit; Wine:
// include/wintrust.h, include/wincrypt.h).
const CRYPT_PROVIDER_SGNR_SIZE: u32 = 44;
const CPS_CB_STRUCT: u32 = 0;
const CPS_CS_CERT_CHAIN: u32 = 12;
const CPS_PAS_CERT_CHAIN: u32 = 16;
const CPS_CS_COUNTER_SIGNERS: u32 = 32;
const CPS_PAS_COUNTER_SIGNERS: u32 = 36;
const CRYPT_PROVIDER_CERT_SIZE: u32 = 60;
const CPC_CB_STRUCT: u32 = 0;
const CPC_P_CERT: u32 = 4;
const CERT_CONTEXT_SIZE: u32 = 20;
const CERT_INFO_SIZE: u32 = 112;
const X509_ASN_ENCODING: u32 = 1;
const STATE_BLOCK_SIZE: u32 = CRYPT_PROVIDER_DATA_SIZE
    + CRYPT_PROVIDER_SGNR_SIZE
    + CRYPT_PROVIDER_CERT_SIZE
    + CERT_CONTEXT_SIZE
    + CERT_INFO_SIZE;

/// CRYPT_PROVIDER_DATA allocations handed out in `WINTRUST_DATA.hWVTStateData` by
/// `WTD_STATEACTION_VERIFY` and freed on `WTD_STATEACTION_CLOSE`.
static STATE_DATA: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn read_u32(mem: &runtime::Memory, addr: u32) -> Option<u32> {
    crate::guest::bytes(mem, addr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

fn write_u32(mem: &mut runtime::Memory, addr: u32, value: u32) -> bool {
    crate::guest::write_bytes(mem, addr, &value.to_le_bytes())
}

/// Allocate and populate a `CRYPT_PROVIDER_DATA` (with trailing room for a synthetic
/// `CRYPT_PROVIDER_SGNR` + `CRYPT_PROVIDER_CERT` + `CERT_CONTEXT` + `CERT_INFO` when the file is
/// trusted) for `WTD_STATEACTION_VERIFY`, storing its guest pointer into
/// `ActionData.hWVTStateData`.
// Wine: dlls/wintrust/wintrust_main.c WINTRUST_AllocateProviderData, WINTRUST_DefaultVerify
// (returns ERROR_OUTOFMEMORY when allocation fails).
fn alloc_state_data(
    ctx: &mut Context,
    hwnd: u32,
    action_id: u32,
    action_data: u32,
    cb: u32,
) -> Result<Option<u32>, u32> {
    if cb < WTD_STATE_DATA_END {
        return Ok(None);
    }
    let Some(state_field) = action_data.checked_add(WTD_STATE_DATA) else {
        return Err(ERROR_INVALID_PARAMETER);
    };
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let ptr = crate::kernel32::HeapAlloc(
        ctx,
        heap,
        crate::kernel32::HEAP_FLAGS::ZERO_MEMORY,
        STATE_BLOCK_SIZE,
    );
    if ptr == 0 {
        return Err(ERROR_OUTOFMEMORY);
    }
    let _ = write_u32(
        &mut ctx.memory,
        ptr.wrapping_add(CPD_CB_STRUCT),
        CRYPT_PROVIDER_DATA_SIZE,
    );
    let _ = write_u32(
        &mut ctx.memory,
        ptr.wrapping_add(CPD_P_WINTRUST_DATA),
        action_data,
    );
    let _ = write_u32(&mut ctx.memory, ptr.wrapping_add(CPD_H_WND_PARENT), hwnd);
    let _ = write_u32(
        &mut ctx.memory,
        ptr.wrapping_add(CPD_PG_ACTION_ID),
        action_id,
    );
    if cb >= WTD_PROV_FLAGS_END
        && let Some(flags) = action_data
            .checked_add(WTD_PROV_FLAGS)
            .and_then(|a| read_u32(&ctx.memory, a))
    {
        let _ = write_u32(&mut ctx.memory, ptr.wrapping_add(CPD_DW_PROV_FLAGS), flags);
    }
    if cb >= WTD_SIGNATURE_SETTINGS_END
        && let Some(sig_settings) = action_data
            .checked_add(WTD_SIGNATURE_SETTINGS)
            .and_then(|a| read_u32(&ctx.memory, a))
    {
        let _ = write_u32(
            &mut ctx.memory,
            ptr.wrapping_add(CPD_P_SIG_SETTINGS),
            sig_settings,
        );
    }
    if !crate::guest::write_user(&mut ctx.memory, state_field, &ptr.to_le_bytes()) {
        let _ = crate::kernel32::HeapFree(ctx, heap, 0, crate::Ptr::new(ptr));
        crate::guest::bad_pointer("WinVerifyTrust", state_field);
        return Err(ERROR_INVALID_PARAMETER);
    }
    STATE_DATA
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(ptr);
    Ok(Some(ptr))
}

/// Populate one signer and one leaf certificate entry inside a `STATE_BLOCK_SIZE` allocation so
/// callers calling `WTHelperGetProvSignerFromChain` / `WTHelperGetProvCertFromChain` after a
/// trusted `WTD_STATEACTION_VERIFY` receive valid structures instead of NULL.
// Wine: dlls/wintrust/softpub.c WINTRUST_SaveSigner, WINTRUST_VerifySigner
fn populate_synthetic_signer(ctx: &mut Context, state_ptr: u32) {
    crate::faked::faked!(
        "wintrust",
        "WinVerifyTrust(WTD_STATEACTION_VERIFY): synthetic signer/cert chain populated without parsing Authenticode PKCS#7"
    );
    let sgnr_ptr = state_ptr.wrapping_add(CRYPT_PROVIDER_DATA_SIZE);
    let cert_ptr = sgnr_ptr.wrapping_add(CRYPT_PROVIDER_SGNR_SIZE);
    let cert_ctx_ptr = cert_ptr.wrapping_add(CRYPT_PROVIDER_CERT_SIZE);
    let cert_info_ptr = cert_ctx_ptr.wrapping_add(CERT_CONTEXT_SIZE);

    let _ = write_u32(&mut ctx.memory, state_ptr.wrapping_add(CPD_CS_SIGNERS), 1);
    let _ = write_u32(
        &mut ctx.memory,
        state_ptr.wrapping_add(CPD_PAS_SIGNERS),
        sgnr_ptr,
    );
    let _ = write_u32(
        &mut ctx.memory,
        sgnr_ptr.wrapping_add(CPS_CB_STRUCT),
        CRYPT_PROVIDER_SGNR_SIZE,
    );
    let _ = write_u32(&mut ctx.memory, sgnr_ptr.wrapping_add(CPS_CS_CERT_CHAIN), 1);
    let _ = write_u32(
        &mut ctx.memory,
        sgnr_ptr.wrapping_add(CPS_PAS_CERT_CHAIN),
        cert_ptr,
    );
    let _ = write_u32(
        &mut ctx.memory,
        cert_ptr.wrapping_add(CPC_CB_STRUCT),
        CRYPT_PROVIDER_CERT_SIZE,
    );
    let _ = write_u32(
        &mut ctx.memory,
        cert_ptr.wrapping_add(CPC_P_CERT),
        cert_ctx_ptr,
    );
    let _ = write_u32(&mut ctx.memory, cert_ctx_ptr, X509_ASN_ENCODING);
    let _ = write_u32(
        &mut ctx.memory,
        cert_ctx_ptr.wrapping_add(12),
        cert_info_ptr,
    );
}

/// Free a previously allocated `hWVTStateData` and clear `ActionData.hWVTStateData`.
// Wine: dlls/wintrust/wintrust_main.c WINTRUST_DefaultClose
fn close_state_data(ctx: &mut Context, action_data: u32, cb: u32) {
    if cb < WTD_STATE_DATA_END {
        return;
    }
    let Some(field) = action_data.checked_add(WTD_STATE_DATA) else {
        return;
    };
    let state_ptr = read_u32(&ctx.memory, field).unwrap_or(0);
    if state_ptr != 0 {
        let tracked = {
            let mut states = STATE_DATA
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(pos) = states.iter().position(|&p| p == state_ptr) {
                states.remove(pos);
                true
            } else {
                false
            }
        };
        if tracked {
            let heap = crate::kernel32::GetProcessHeap(ctx);
            let _ = crate::kernel32::HeapFree(ctx, heap, 0, crate::Ptr::new(state_ptr));
        }
        let _ = write_u32(&mut ctx.memory, field, 0);
    }
}

/// The old-style actions Wine sends to their own handlers (WIN_SPUB_ACTION_PUBLISHED_SOFTWARE,
/// CERT_CERTIFICATE_ACTION_VERIFY), as GUID bytes.
const OLD_STYLE_ACTIONS: [[u8; 16]; 2] = [
    guid(
        0x64b9d180,
        0x8da2,
        0x11cf,
        [0x87, 0x36, 0x00, 0xaa, 0x00, 0xa4, 0x85, 0xeb],
    ),
    guid(
        0x7801ebd0,
        0xcf4b,
        0x11d0,
        [0x85, 0x1f, 0x00, 0x60, 0x97, 0x93, 0x87, 0xea],
    ),
];

const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let (a, b, c) = (d1.to_le_bytes(), d2.to_le_bytes(), d3.to_le_bytes());
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5],
        d4[6], d4[7],
    ]
}

/// What a file's headers say about its Authenticode signature.
#[derive(Debug, PartialEq)]
enum Subject {
    Missing,
    Empty,
    /// Not a PE file (CryptSIPRetrieveSubjectGuid knows no SIP for it).
    Unknown,
    Unsigned,
    Signed,
}

/// Read the PE headers of the file at `path` (a Windows path) and find its certificate table
/// (IMAGE_DIRECTORY_ENTRY_SECURITY).
fn subject(path: &str) -> Subject {
    use std::io::{Read, Seek, SeekFrom};
    let host_path = crate::kernel32::resolve_path(path);
    let Ok(mut f) = host::fs::OpenOptions::new().read(true).open(&host_path) else {
        return Subject::Missing;
    };
    let mut head = [0u8; 0x40];
    let n = f.read(&mut head).unwrap_or(0);
    if n == 0 {
        return Subject::Empty;
    }
    if n < head.len() || head[..2] != *b"MZ" {
        return Subject::Unknown;
    }
    let lfanew = u32::from_le_bytes([head[0x3c], head[0x3d], head[0x3e], head[0x3f]]);
    // Signature, file header (20), then the optional header's magic and data directories.
    // (PE32+'s security entry ends 176 bytes in: room for it.)
    let mut nt = [0u8; 24 + 0xa0];
    if f.seek(SeekFrom::Start(u64::from(lfanew))).is_err() || f.read_exact(&mut nt).is_err() {
        return Subject::Unknown;
    }
    if nt[..4] != *b"PE\0\0" {
        return Subject::Unknown;
    }
    // The data directories start at 96 (PE32) or 112 (PE32+) into the optional header (at 24
    // here); the security entry is the fifth (32 in: its RVA, then its size).
    let size_at = match u16::from_le_bytes([nt[24], nt[25]]) {
        0x10b => 156..160, // 24 + 96 + 32 + 4
        0x20b => 172..176, // 24 + 112 + 32 + 4
        _ => return Subject::Unknown,
    };
    let size = nt
        .get(size_at)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes);
    if size == 0 {
        Subject::Unsigned
    } else {
        Subject::Signed
    }
}

/// WinVerifyTrust's generic verification of a file (WINTRUST_ACTION_GENERIC_VERIFY_V2 and the
/// like): the error, or ERROR_SUCCESS.
// Wine: dlls/wintrust/softpub.c SoftpubLoadMessage -> SOFTPUB_LoadFileMessage (SOFTPUB_OpenFile:
// CreateFileW's error; SOFTPUB_GetFileSubject: an empty file TRUST_E_SUBJECT_FORM_UNKNOWN, an
// unknown format the SIP lookup's error; SOFTPUB_GetMessageFromFile: no signature in the file
// TRUST_E_NOSIGNATURE), then the signature and chain checks
fn verify_file(ctx: &Context, data: u32) -> u32 {
    let file = ctx.memory.read::<u32>(data.wrapping_add(WTD_FILE));
    if file == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let path_at = ctx.memory.read::<u32>(file.wrapping_add(WFI_FILE_PATH));
    if path_at == 0 {
        // Wine reads the file through hFile when it is given; winapi reads by path only.
        crate::faked::faked!(
            "wintrust",
            "WinVerifyTrust: a file subject with only a handle (no path) isn't read, answered TRUST_E_NOSIGNATURE; Wine reads through hFile"
        );
        return TRUST_E_NOSIGNATURE;
    }
    let path = ctx.memory.read_wstr(path_at).to_string_lossy();
    match subject(&path) {
        Subject::Missing => ERROR_FILE_NOT_FOUND,
        Subject::Empty | Subject::Unknown => TRUST_E_SUBJECT_FORM_UNKNOWN,
        Subject::Unsigned => TRUST_E_NOSIGNATURE,
        Subject::Signed => {
            crate::faked::faked!(
                "wintrust",
                "WinVerifyTrust: a signed file is trusted without verifying its signature (no Authenticode verifier or root certificate store); Wine verifies the chain"
            );
            log::warn!("WinVerifyTrust({path}): signed; the signature isn't verified");
            ERROR_SUCCESS
        }
    }
}

// provenance: wine-port dlls/wintrust/wintrust_main.c WinVerifyTrust (lines 658-715) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// WinVerifyTrust: whether `ActionData`'s subject is trusted for `ActionID`; the error is also
/// the thread's last error.
// Wine: dlls/wintrust/wintrust_main.c WinVerifyTrust (the old-style actions to their own
// handlers; else dwStateAction, WTD_STATEACTION_IGNORE when cbStruct doesn't reach it:
// IGNORE verifies and closes, VERIFY verifies, CLOSE frees the state, ERROR_SUCCESS; another
// action a FIXME leaving ERROR_SUCCESS; SetLastError(err) when err) and softpub.c
// SoftpubLoadMessage (WTD_CHOICE_CERT, FILE, CATALOG; any other choice ERROR_INVALID_PARAMETER)
#[win32_derive::dllexport]
pub fn WinVerifyTrust(ctx: &mut Context, hwnd: u32, ActionID: u32, ActionData: u32) -> u32 {
    let _ = hwnd; // (WTD_UI_NONE or not: winapi shows no trust dialog.)
    if ActionID == 0 || ActionData == 0 {
        // Wine dereferences both; Windows faults. A failure instead of a crash.
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return ERROR_INVALID_PARAMETER;
    }
    let action = crate::guest::bytes(&ctx.memory, ActionID, 16)
        .and_then(|b| <[u8; 16]>::try_from(b).ok())
        .unwrap_or_default();
    let err = if OLD_STYLE_ACTIONS.contains(&action) {
        crate::faked::faked!(
            "wintrust",
            "WinVerifyTrust: an old-style action (published software, certificate verify) answered TRUST_E_NOSIGNATURE; Wine checks its WIN_TRUST_ACTDATA subject"
        );
        TRUST_E_NOSIGNATURE
    } else {
        let cb = read_u32(&ctx.memory, ActionData).unwrap_or(0);
        let state = if cb >= WTD_STATE_ACTION_END {
            ActionData
                .checked_add(WTD_STATE_ACTION)
                .and_then(|a| read_u32(&ctx.memory, a))
                .unwrap_or(WTD_STATEACTION_IGNORE)
        } else {
            WTD_STATEACTION_IGNORE
        };
        let verify_subject = |ctx: &Context| match ActionData
            .checked_add(WTD_UNION_CHOICE)
            .and_then(|a| read_u32(&ctx.memory, a))
            .unwrap_or(0)
        {
            WTD_CHOICE_FILE => verify_file(ctx, ActionData),
            WTD_CHOICE_CERT | WTD_CHOICE_CATALOG => {
                crate::faked::faked!(
                    "wintrust",
                    "WinVerifyTrust: a certificate or catalog subject answered TRUST_E_NOSIGNATURE (no certificate store); Wine verifies it"
                );
                TRUST_E_NOSIGNATURE
            }
            _ => ERROR_INVALID_PARAMETER,
        };
        match state {
            WTD_STATEACTION_IGNORE => {
                let verify_err = verify_subject(ctx);
                if cb >= WTD_STATE_DATA_END
                    && let Some(field) = ActionData.checked_add(WTD_STATE_DATA)
                {
                    let _ = write_u32(&mut ctx.memory, field, 0);
                }
                verify_err
            }
            WTD_STATEACTION_VERIFY => match alloc_state_data(ctx, hwnd, ActionID, ActionData, cb) {
                Ok(state_ptr) => {
                    let verify_err = verify_subject(ctx);
                    if let Some(ptr) = state_ptr {
                        if let Some(field) = ptr.checked_add(CPD_DW_FINAL_ERROR) {
                            let _ = write_u32(&mut ctx.memory, field, verify_err);
                        }
                        if verify_err == ERROR_SUCCESS {
                            populate_synthetic_signer(ctx, ptr);
                        }
                    }
                    verify_err
                }
                Err(alloc_err) => alloc_err,
            },
            WTD_STATEACTION_CLOSE => {
                close_state_data(ctx, ActionData, cb);
                ERROR_SUCCESS
            }
            other => {
                log::warn!("WinVerifyTrust: dwStateAction {other}: nothing done (Wine's FIXME)");
                ERROR_SUCCESS
            }
        }
    };
    if err != ERROR_SUCCESS {
        crate::kernel32::set_last_error(err);
    }
    err
}

/// WinVerifyTrustEx: delegates to WinVerifyTrust, returning its HRESULT/status.
// Wine: dlls/wintrust/wintrust_main.c WinVerifyTrustEx
#[win32_derive::dllexport]
pub fn WinVerifyTrustEx(ctx: &mut Context, hwnd: u32, ActionID: u32, ActionData: u32) -> u32 {
    WinVerifyTrust(ctx, hwnd, ActionID, ActionData)
}

/// WTHelperProvDataFromStateData: returns the `CRYPT_PROVIDER_DATA` pointer stored in
/// `hStateData` (in Wine and Windows the state handle is the `CRYPT_PROVIDER_DATA *` itself).
// Wine: dlls/wintrust/wintrust_main.c WTHelperProvDataFromStateData
#[win32_derive::dllexport]
pub fn WTHelperProvDataFromStateData(_ctx: &mut Context, hStateData: u32) -> u32 {
    hStateData
}

/// WTHelperGetProvSignerFromChain: returns signer (or countersigner) `idxSigner` from
/// `pProvData`, or NULL when out of range.
// Wine: dlls/wintrust/wintrust_main.c WTHelperGetProvSignerFromChain
#[win32_derive::dllexport]
pub fn WTHelperGetProvSignerFromChain(
    ctx: &mut Context,
    pProvData: u32,
    idxSigner: u32,
    fCounterSigner: bool,
    idxCounterSigner: u32,
) -> u32 {
    if pProvData == 0 {
        return 0;
    }
    let Some(cs_signers) = pProvData
        .checked_add(CPD_CS_SIGNERS)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        return 0;
    };
    let Some(pas_signers) = pProvData
        .checked_add(CPD_PAS_SIGNERS)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        return 0;
    };
    if idxSigner >= cs_signers || pas_signers == 0 {
        return 0;
    }
    let Some(sgnr) = idxSigner
        .checked_mul(CRYPT_PROVIDER_SGNR_SIZE)
        .and_then(|off| pas_signers.checked_add(off))
    else {
        return 0;
    };
    if !fCounterSigner {
        return sgnr;
    }
    let Some(cs_counter) = sgnr
        .checked_add(CPS_CS_COUNTER_SIGNERS)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        return 0;
    };
    let Some(pas_counter) = sgnr
        .checked_add(CPS_PAS_COUNTER_SIGNERS)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        return 0;
    };
    if idxCounterSigner >= cs_counter || pas_counter == 0 {
        return 0;
    }
    idxCounterSigner
        .checked_mul(CRYPT_PROVIDER_SGNR_SIZE)
        .and_then(|off| pas_counter.checked_add(off))
        .unwrap_or(0)
}

/// WTHelperGetProvCertFromChain: returns certificate `idxCert` from `pSgnr`, or NULL when
/// `pSgnr` is NULL or `idxCert` is out of range.
// Wine: dlls/wintrust/wintrust_main.c WTHelperGetProvCertFromChain
#[win32_derive::dllexport]
pub fn WTHelperGetProvCertFromChain(ctx: &mut Context, pSgnr: u32, idxCert: u32) -> u32 {
    if pSgnr == 0 {
        return 0;
    }
    let Some(cs_cert_chain) = pSgnr
        .checked_add(CPS_CS_CERT_CHAIN)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        return 0;
    };
    let Some(pas_cert_chain) = pSgnr
        .checked_add(CPS_PAS_CERT_CHAIN)
        .and_then(|a| read_u32(&ctx.memory, a))
    else {
        return 0;
    };
    if idxCert >= cs_cert_chain || pas_cert_chain == 0 {
        return 0;
    }
    idxCert
        .checked_mul(CRYPT_PROVIDER_CERT_SIZE)
        .and_then(|off| pas_cert_chain.checked_add(off))
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "wintrust_state_tests.rs"]
mod state_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// WINTRUST_ACTION_GENERIC_VERIFY_V2.
    const GENERIC_VERIFY_V2: [u8; 16] = guid(
        0x00aac56b,
        0xcd44,
        0x11d0,
        [0x8c, 0xc2, 0x00, 0xc0, 0x4f, 0xc2, 0x95, 0xee],
    );

    /// A minimal PE32+ file whose certificate table has `cert_size` bytes.
    fn pe64(cert_size: u32) -> Vec<u8> {
        let mut b = pe(0);
        let mut put = |at: usize, src: &[u8]| {
            for (d, s) in b.iter_mut().skip(at).zip(src) {
                *d = *s;
            }
        };
        put(0x58, &0x20bu16.to_le_bytes());
        // The security directory entry at 0x58 + 112 + 32.
        put(0xe8, &0x180u32.to_le_bytes());
        put(0xec, &cert_size.to_le_bytes());
        b
    }

    /// A minimal PE32 file whose certificate table has `cert_size` bytes.
    fn pe(cert_size: u32) -> Vec<u8> {
        let mut b = vec![0u8; 0x200];
        let mut put = |at: usize, src: &[u8]| {
            for (d, s) in b.iter_mut().skip(at).zip(src) {
                *d = *s;
            }
        };
        put(0, b"MZ");
        put(0x3c, &0x40u32.to_le_bytes());
        put(0x40, b"PE\0\0");
        put(0x58, &0x10bu16.to_le_bytes());
        // Optional header at 0x58; the security directory entry at 0x58 + 96 + 32.
        put(0xd8, &0x180u32.to_le_bytes());
        put(0xdc, &cert_size.to_le_bytes());
        b
    }

    /// Wine's tests/softpub.c test_wintrust's answers: an empty file TRUST_E_SUBJECT_FORM_UNKNOWN,
    /// an unsigned PE TRUST_E_NOSIGNATURE (both also the last error), CLOSE S_OK with the last
    /// error untouched; a missing file its CreateFile error; a signed PE trusted (faked).
    #[test]
    fn verify_files() {
        crate::test_util::in_own_process(concat!(module_path!(), "::verify_files"), || {
            let dir = std::env::temp_dir().join(format!("wintrust-test-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            std::fs::write(dir.join("empty.exe"), b"").unwrap();
            std::fs::write(dir.join("text.exe"), b"not a program").unwrap();
            std::fs::write(dir.join("unsigned.exe"), pe(0)).unwrap();
            std::fs::write(dir.join("signed.exe"), pe(0x40)).unwrap();
            std::fs::write(dir.join("unsigned64.exe"), pe64(0)).unwrap();
            std::fs::write(dir.join("signed64.exe"), pe64(0x40)).unwrap();
            let mut ctx = crate::test_util::context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            crate::guest::write_bytes(&mut ctx.memory, 0x1800, &GENERIC_VERIFY_V2);
            let (data, file, path) = (0x2000, 0x2100, 0x2200);
            ctx.memory.write::<u32>(data, 52); // cbStruct
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_UNION_CHOICE), WTD_CHOICE_FILE);
            ctx.memory.write::<u32>(data.wrapping_add(WTD_FILE), file);
            ctx.memory.write::<u32>(file, 16);
            ctx.memory
                .write::<u32>(file.wrapping_add(WFI_FILE_PATH), path);
            let check = |ctx: &mut Context, name: &str, state: u32, want: u32| {
                let w: Vec<u8> = name
                    .encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_le_bytes)
                    .collect();
                crate::guest::write_bytes(&mut ctx.memory, path, &w);
                ctx.memory
                    .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), state);
                crate::kernel32::set_last_error(0xdead_beef);
                assert_eq!(WinVerifyTrust(ctx, u32::MAX, 0x1800, data), want, "{name}");
                let last = if want == 0 { 0xdead_beef } else { want };
                assert_eq!(crate::kernel32::last_error(), last, "{name}: last error");
                if state == WTD_STATEACTION_VERIFY {
                    ctx.memory
                        .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_CLOSE);
                    assert_eq!(WinVerifyTrust(ctx, u32::MAX, 0x1800, data), ERROR_SUCCESS);
                }
            };
            check(
                &mut ctx,
                "C:\\empty.exe",
                WTD_STATEACTION_VERIFY,
                TRUST_E_SUBJECT_FORM_UNKNOWN,
            );
            check(
                &mut ctx,
                "C:\\text.exe",
                WTD_STATEACTION_VERIFY,
                TRUST_E_SUBJECT_FORM_UNKNOWN,
            );
            check(
                &mut ctx,
                "C:\\unsigned.exe",
                WTD_STATEACTION_VERIFY,
                TRUST_E_NOSIGNATURE,
            );
            check(
                &mut ctx,
                "C:\\unsigned.exe",
                WTD_STATEACTION_IGNORE,
                TRUST_E_NOSIGNATURE,
            );
            check(
                &mut ctx,
                "C:\\unsigned.exe",
                WTD_STATEACTION_CLOSE,
                ERROR_SUCCESS,
            );
            check(
                &mut ctx,
                "C:\\missing.exe",
                WTD_STATEACTION_VERIFY,
                ERROR_FILE_NOT_FOUND,
            );
            check(
                &mut ctx,
                "C:\\signed.exe",
                WTD_STATEACTION_VERIFY,
                ERROR_SUCCESS,
            );
            // PE32+: the security entry 16 bytes further in (the review of main: it was read
            // past the header buffer, so a signed PE32+ read as unsigned).
            check(
                &mut ctx,
                "C:\\unsigned64.exe",
                WTD_STATEACTION_VERIFY,
                TRUST_E_NOSIGNATURE,
            );
            check(
                &mut ctx,
                "C:\\signed64.exe",
                WTD_STATEACTION_VERIFY,
                ERROR_SUCCESS,
            );
            // Only a handle, no path: not read (faked), TRUST_E_NOSIGNATURE.
            ctx.memory.write::<u32>(file.wrapping_add(WFI_FILE_PATH), 0);
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_STATE_ACTION), WTD_STATEACTION_VERIFY);
            assert_eq!(
                WinVerifyTrust(&mut ctx, 0, 0x1800, data),
                TRUST_E_NOSIGNATURE
            );
            ctx.memory
                .write::<u32>(file.wrapping_add(WFI_FILE_PATH), path);
            // An unknown union choice: ERROR_INVALID_PARAMETER (SoftpubLoadMessage).
            ctx.memory
                .write::<u32>(data.wrapping_add(WTD_UNION_CHOICE), 9);
            check(
                &mut ctx,
                "C:\\unsigned.exe",
                WTD_STATEACTION_VERIFY,
                ERROR_INVALID_PARAMETER,
            );
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
