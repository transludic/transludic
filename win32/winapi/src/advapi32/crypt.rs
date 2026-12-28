// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// acquire_context follows Wine's dlls/advapi32/crypt.c, dlls/rsaenh/rsaenh.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/advapi32/crypt.c:
//   Copyright 1999 Ian Schmidt
//   Copyright 2001 Travis Michielsen
// Wine 12.0-rc1 dlls/rsaenh/rsaenh.c:
//   Copyright 2002 TransGaming Technologies (David Hammerton)
//   Copyright 2004 Mike McCormack for CodeWeavers
//   Copyright 2004, 2005 Michael Jung
//   Copyright 2007 Vijay Kiran Kamuju
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Pure-Rust in-memory CryptoAPI CSP (`PROV_RSA_FULL`, `PROV_RSA_AES`): provider contexts,
//! key-container tracking, `CryptGenRandom`, and MD5 / SHA-1 / SHA-256 hashing.
// provenance-default: wine-informed

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use runtime::Context;

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_MORE_DATA: u32 = 234;
const NTE_BAD_ALGID: u32 = 0x8009_0008;
const NTE_BAD_FLAGS: u32 = 0x8009_0009;
const NTE_BAD_TYPE: u32 = 0x8009_000a;
const NTE_BAD_HASH_STATE: u32 = 0x8009_000c;
const NTE_EXISTS: u32 = 0x8009_000f;
const NTE_BAD_PROV_TYPE: u32 = 0x8009_0014;
const NTE_BAD_KEYSET: u32 = 0x8009_0016;
const NTE_PROV_TYPE_NOT_DEF: u32 = 0x8009_0017;
const NTE_PROV_TYPE_NO_MATCH: u32 = 0x8009_0018;
const NTE_KEYSET_NOT_DEF: u32 = 0x8009_0019;
const NTE_FAIL: u32 = 0x8009_0020;

const MAX_PROV_TYPES: u32 = 999;
const PROV_RSA_FULL: u32 = 1;
const PROV_RSA_AES: u32 = 24;

const CRYPT_VERIFYCONTEXT: u32 = 0xf000_0000;
const CRYPT_NEWKEYSET: u32 = 0x0000_0008;
const CRYPT_DELETEKEYSET: u32 = 0x0000_0010;
const CRYPT_MACHINE_KEYSET: u32 = 0x0000_0020;

const CALG_MD5: u32 = 0x8003;
const CALG_SHA1: u32 = 0x8004;
const CALG_SHA_256: u32 = 0x800c;

const HP_ALGID: u32 = 1;
const HP_HASHVAL: u32 = 2;
const HP_HASHSIZE: u32 = 4;

const PP_IMPTYPE: u32 = 3;
const PP_NAME: u32 = 4;
const PP_VERSION: u32 = 5;
const PP_CONTAINER: u32 = 6;
const PP_KEYSET_SEC_DESCR: u32 = 8;
const PP_PROVTYPE: u32 = 16;

const MS_DEF_PROV: &str = "Microsoft Base Cryptographic Provider v1.0";
const MS_ENHANCED_PROV: &str = "Microsoft Enhanced Cryptographic Provider v1.0";
const MS_STRONG_PROV: &str = "Microsoft Strong Cryptographic Provider";
const MS_ENH_RSA_AES_PROV: &str = "Microsoft Enhanced RSA and AES Cryptographic Provider";

struct Provider {
    prov_type: u32,
    prov_name: &'static str,
    container: String,
    refcount: u32,
    heap_backed: bool,
}

#[derive(Clone, Copy)]
pub enum HashAlg {
    Md5,
    Sha1,
    Sha256,
}

impl HashAlg {
    fn from_algid(algid: u32) -> Option<Self> {
        match algid {
            CALG_MD5 => Some(Self::Md5),
            CALG_SHA1 => Some(Self::Sha1),
            CALG_SHA_256 => Some(Self::Sha256),
            _ => None,
        }
    }

    fn algid(self) -> u32 {
        match self {
            Self::Md5 => CALG_MD5,
            Self::Sha1 => CALG_SHA1,
            Self::Sha256 => CALG_SHA_256,
        }
    }

    fn digest_len(self) -> usize {
        match self {
            Self::Md5 => 16,
            Self::Sha1 => 20,
            Self::Sha256 => 32,
        }
    }
}

#[derive(Clone)]
pub enum HashState {
    Md5 {
        h: [u32; 4],
        block: [u8; 64],
        block_len: usize,
        total_len: u64,
    },
    Sha1 {
        h: [u32; 5],
        block: [u8; 64],
        block_len: usize,
        total_len: u64,
    },
    Sha256 {
        h: [u32; 8],
        block: [u8; 64],
        block_len: usize,
        total_len: u64,
    },
}

impl HashState {
    pub fn new(alg: HashAlg) -> Self {
        match alg {
            HashAlg::Md5 => Self::Md5 {
                h: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
                block: [0; 64],
                block_len: 0,
                total_len: 0,
            },
            HashAlg::Sha1 => Self::Sha1 {
                h: [
                    0x6745_2301,
                    0xefcd_ab89,
                    0x98ba_dcfe,
                    0x1032_5476,
                    0xc3d2_e1f0,
                ],
                block: [0; 64],
                block_len: 0,
                total_len: 0,
            },
            HashAlg::Sha256 => Self::Sha256 {
                h: [
                    0x6a09_e667,
                    0xbb67_ae85,
                    0x3c6e_f372,
                    0xa54f_f53a,
                    0x510e_527f,
                    0x9b05_688c,
                    0x1f83_d9ab,
                    0x5be0_cd19,
                ],
                block: [0; 64],
                block_len: 0,
                total_len: 0,
            },
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        match self {
            Self::Md5 {
                h,
                block,
                block_len,
                total_len,
            } => stream_blocks(data, block, block_len, total_len, |b| md5_compress(h, b)),
            Self::Sha1 {
                h,
                block,
                block_len,
                total_len,
            } => stream_blocks(data, block, block_len, total_len, |b| sha1_compress(h, b)),
            Self::Sha256 {
                h,
                block,
                block_len,
                total_len,
            } => stream_blocks(data, block, block_len, total_len, |b| sha256_compress(h, b)),
        }
    }

    pub fn finalize(&self) -> Vec<u8> {
        match self {
            Self::Md5 {
                h,
                block,
                block_len,
                total_len,
            } => {
                let mut h = *h;
                let mut block = *block;
                let mut len = *block_len;
                let bit_len = total_len.wrapping_mul(8);
                finish_blocks(&mut block, &mut len, &bit_len.to_le_bytes(), |b| {
                    md5_compress(&mut h, b)
                });
                let mut out = [0u8; 16];
                for (dst, word) in out.chunks_exact_mut(4).zip(h) {
                    for (d, b) in dst.iter_mut().zip(word.to_le_bytes()) {
                        *d = b;
                    }
                }
                out.to_vec()
            }
            Self::Sha1 {
                h,
                block,
                block_len,
                total_len,
            } => {
                let mut h = *h;
                let mut block = *block;
                let mut len = *block_len;
                let bit_len = total_len.wrapping_mul(8);
                finish_blocks(&mut block, &mut len, &bit_len.to_be_bytes(), |b| {
                    sha1_compress(&mut h, b)
                });
                let mut out = [0u8; 20];
                for (dst, word) in out.chunks_exact_mut(4).zip(h) {
                    for (d, b) in dst.iter_mut().zip(word.to_be_bytes()) {
                        *d = b;
                    }
                }
                out.to_vec()
            }
            Self::Sha256 {
                h,
                block,
                block_len,
                total_len,
            } => {
                let mut h = *h;
                let mut block = *block;
                let mut len = *block_len;
                let bit_len = total_len.wrapping_mul(8);
                finish_blocks(&mut block, &mut len, &bit_len.to_be_bytes(), |b| {
                    sha256_compress(&mut h, b)
                });
                let mut out = [0u8; 32];
                for (dst, word) in out.chunks_exact_mut(4).zip(h) {
                    for (d, b) in dst.iter_mut().zip(word.to_be_bytes()) {
                        *d = b;
                    }
                }
                out.to_vec()
            }
        }
    }
}

struct HashObj {
    provider: u32,
    alg: HashAlg,
    state: HashState,
    finished: Option<Vec<u8>>,
}

#[derive(Default)]
struct CryptState {
    providers: HashMap<u32, Provider>,
    hashes: HashMap<u32, HashObj>,
    /// Existing key containers: (machine_keyset, prov_type, lowercased container name).
    containers: HashSet<(bool, u32, String)>,
}

static STATE: Mutex<Option<CryptState>> = Mutex::new(None);
static NEXT_HANDLE: AtomicU32 = AtomicU32::new(0x7c00_0010);

fn with_state<T>(f: impl FnOnce(&mut CryptState) -> T) -> T {
    let mut guard = STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(guard.get_or_insert_with(CryptState::default))
}

fn known_provider(name: &str) -> Option<(&'static str, u32)> {
    if name.eq_ignore_ascii_case(MS_DEF_PROV) {
        Some((MS_DEF_PROV, PROV_RSA_FULL))
    } else if name.eq_ignore_ascii_case(MS_ENHANCED_PROV) {
        Some((MS_ENHANCED_PROV, PROV_RSA_FULL))
    } else if name.eq_ignore_ascii_case(MS_STRONG_PROV) {
        Some((MS_STRONG_PROV, PROV_RSA_FULL))
    } else if name.eq_ignore_ascii_case(MS_ENH_RSA_AES_PROV)
        || name.eq_ignore_ascii_case(
            "Microsoft Enhanced RSA and AES Cryptographic Provider (Prototype)",
        )
    {
        Some((MS_ENH_RSA_AES_PROV, PROV_RSA_AES))
    } else {
        None
    }
}

fn alloc_provider_handle(ctx: &mut Context) -> (u32, bool) {
    let h = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, 8)
        .unwrap_or(0);
    if h != 0 {
        // Non-zero magic word so `*(void **)hProv` (Wine's crypt.c:278) is non-null.
        let _ = crate::guest::write_user(&mut ctx.memory, h, &0x4353_5001u32.to_le_bytes());
        (h, true)
    } else {
        (NEXT_HANDLE.fetch_add(8, Ordering::Relaxed), false)
    }
}

// provenance: wine-port dlls/advapi32/crypt.c CryptAcquireContextW (LGPL-2.1-or-later)
// provenance: wine-port dlls/rsaenh/rsaenh.c CPAcquireContext (LGPL-2.1-or-later)
fn acquire_context(
    ctx: &mut Context,
    phProv: u32,
    container: Option<String>,
    provider: Option<String>,
    dwProvType: u32,
    dwFlags: u32,
) -> bool {
    // Wine: dlls/advapi32/crypt.c CryptAcquireContextW
    if !(1..=MAX_PROV_TYPES).contains(&dwProvType) {
        crate::kernel32::set_last_error(NTE_BAD_PROV_TYPE);
        return false;
    }
    if phProv == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    // Validate phProv before creating or deleting any key container (W11).
    if crate::guest::user_bytes(&ctx.memory, phProv, 4).is_none() {
        crate::guest::bad_pointer("CryptAcquireContext", phProv);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let prov_name: &'static str = match provider.as_deref() {
        None | Some("") => match dwProvType {
            PROV_RSA_FULL => MS_STRONG_PROV,
            PROV_RSA_AES => MS_ENH_RSA_AES_PROV,
            _ => {
                crate::faked::faked!(
                    "advapi32",
                    "CryptAcquireContext: unsupported provider type (only PROV_RSA_FULL and PROV_RSA_AES are implemented)"
                );
                crate::kernel32::set_last_error(NTE_PROV_TYPE_NOT_DEF);
                return false;
            }
        },
        Some(name) => match known_provider(name) {
            Some((canonical, expected_type)) => {
                // Microsoft Enhanced RSA and AES provider is type 24; RSA providers are type 1.
                if expected_type != dwProvType {
                    crate::kernel32::set_last_error(NTE_PROV_TYPE_NO_MATCH);
                    return false;
                }
                canonical
            }
            None => {
                crate::faked::faked!(
                    "advapi32",
                    "CryptAcquireContext: unsupported cryptographic provider name"
                );
                crate::kernel32::set_last_error(NTE_KEYSET_NOT_DEF);
                return false;
            }
        },
    };

    let machine = dwFlags & CRYPT_MACHINE_KEYSET != 0;
    let raw_cname = container.unwrap_or_default();

    // Wine: dlls/rsaenh/rsaenh.c CPAcquireContext flag dispatch.
    let mode = dwFlags & (CRYPT_NEWKEYSET | CRYPT_VERIFYCONTEXT | CRYPT_DELETEKEYSET);
    // Default container name is the current user name ("user") matching GetUserNameW,
    // except under CRYPT_VERIFYCONTEXT which has no container ("") (W11).
    let cname = if mode == CRYPT_VERIFYCONTEXT || mode == (CRYPT_VERIFYCONTEXT | CRYPT_NEWKEYSET) {
        if !raw_cname.is_empty() {
            crate::kernel32::set_last_error(NTE_BAD_FLAGS);
            return false;
        }
        String::new()
    } else if raw_cname.is_empty() {
        "user".to_string()
    } else {
        raw_cname
    };
    let ckey = (machine, dwProvType, cname.to_ascii_lowercase());

    if mode == CRYPT_DELETEKEYSET {
        let existed = with_state(|s| s.containers.remove(&ckey));
        let _ = crate::guest::write_user(&mut ctx.memory, phProv, &0u32.to_le_bytes());
        if existed {
            crate::kernel32::set_last_error(0);
            return true;
        }
        crate::kernel32::set_last_error(NTE_BAD_KEYSET);
        return false;
    }

    if mode == CRYPT_VERIFYCONTEXT || mode == (CRYPT_VERIFYCONTEXT | CRYPT_NEWKEYSET) {
        // Already validated above.
    } else if mode == CRYPT_NEWKEYSET {
        let created = with_state(|s| {
            if s.containers.contains(&ckey) {
                Err(NTE_EXISTS)
            } else {
                s.containers.insert(ckey.clone());
                Ok(())
            }
        });
        if let Err(err) = created {
            crate::kernel32::set_last_error(err);
            return false;
        }
        crate::faked::faked!(
            "advapi32",
            "CryptAcquireContext: key containers are kept in memory only and not persisted"
        );
    } else if mode == 0 {
        let exists = with_state(|s| s.containers.contains(&ckey));
        if !exists {
            crate::kernel32::set_last_error(NTE_BAD_KEYSET);
            return false;
        }
    } else {
        crate::kernel32::set_last_error(NTE_BAD_FLAGS);
        return false;
    }

    let (handle, heap_backed) = alloc_provider_handle(ctx);
    with_state(|s| {
        s.providers.insert(
            handle,
            Provider {
                prov_type: dwProvType,
                prov_name,
                container: cname,
                refcount: 1,
                heap_backed,
            },
        );
    });
    if !crate::guest::write_user(&mut ctx.memory, phProv, &handle.to_le_bytes()) {
        with_state(|s| {
            s.providers.remove(&handle);
        });
        if heap_backed {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, handle);
        }
        crate::guest::bad_pointer("CryptAcquireContext", phProv);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::kernel32::set_last_error(0);
    true
}

/// HCRYPTPROV is a ULONG_PTR, so a 64-bit caller's *phProv is 8 bytes. acquire_context stores
/// the low four; after a call that succeeded (a new handle, or CRYPT_DELETEKEYSET's 0) the other
/// four are filled in. `ok` is passed through.
fn widen_provider(ctx: &mut Context, phProv: u32, ok: bool) -> bool {
    if ok && ctx.cpu.long_mode() {
        let stored = crate::guest::user_bytes(&ctx.memory, phProv, 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes);
        if let Some(h) = stored
            && !crate::guest::write_handle(ctx, phProv, h)
        {
            crate::guest::bad_pointer("CryptAcquireContext", phProv);
        }
    }
    ok
}

/// CryptAcquireContextA: acquires an in-memory RSA/AES cryptographic provider context.
// Wine: dlls/advapi32/crypt.c CryptAcquireContextA -> CryptAcquireContextW
#[win32_derive::dllexport]
pub fn CryptAcquireContextA(
    ctx: &mut Context,
    phProv: u32,
    szContainer: u32,
    szProvider: u32,
    dwProvType: u32,
    dwFlags: u32,
) -> bool {
    let container = (szContainer != 0).then(|| super::ansi_arg(ctx, szContainer));
    let provider = (szProvider != 0).then(|| super::ansi_arg(ctx, szProvider));
    let ok = acquire_context(ctx, phProv, container, provider, dwProvType, dwFlags);
    widen_provider(ctx, phProv, ok)
}

/// CryptAcquireContextW: wide variant of CryptAcquireContextA.
// Wine: dlls/advapi32/crypt.c CryptAcquireContextW
#[win32_derive::dllexport]
pub fn CryptAcquireContextW(
    ctx: &mut Context,
    phProv: u32,
    szContainer: u32,
    szProvider: u32,
    dwProvType: u32,
    dwFlags: u32,
) -> bool {
    let container = (szContainer != 0).then(|| super::wide_arg(ctx, szContainer));
    let provider = (szProvider != 0).then(|| super::wide_arg(ctx, szProvider));
    let ok = acquire_context(ctx, phProv, container, provider, dwProvType, dwFlags);
    widen_provider(ctx, phProv, ok)
}

/// CryptContextAddRef: increments the reference count of a provider context.
// Wine: dlls/advapi32/crypt.c CryptContextAddRef (ignores pdwReserved and dwFlags)
#[win32_derive::dllexport]
pub fn CryptContextAddRef(
    _ctx: &mut Context,
    hProv: u32,
    _pdwReserved: u32,
    _dwFlags: u32,
) -> bool {
    let ok = with_state(|s| {
        if let Some(p) = s.providers.get_mut(&hProv) {
            p.refcount = p.refcount.saturating_add(1);
            true
        } else {
            false
        }
    });
    if !ok {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    true
}

/// CryptReleaseContext: decrements a provider's refcount, destroying its hashes when zero.
/// Nonzero dwFlags still releases the context but returns FALSE with NTE_BAD_FLAGS (Windows/Wine).
// Wine: dlls/advapi32/crypt.c CryptReleaseContext; dlls/advapi32/tests/crypt.c test_CryptReleaseContext
#[win32_derive::dllexport]
pub fn CryptReleaseContext(ctx: &mut Context, hProv: u32, dwFlags: u32) -> bool {
    let release = with_state(|s| {
        let p = s.providers.get_mut(&hProv)?;
        p.refcount = p.refcount.saturating_sub(1);
        if p.refcount == 0 {
            let heap_backed = p.heap_backed;
            s.providers.remove(&hProv);
            s.hashes.retain(|_, h| h.provider != hProv);
            Some((true, heap_backed))
        } else {
            Some((false, false))
        }
    });
    let Some((is_last, free_heap)) = release else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if free_heap {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, hProv);
    }
    // Wine: dlls/advapi32/crypt.c CryptReleaseContext only calls CPReleaseContext (which checks
    // dwFlags != 0 -> NTE_BAD_FLAGS) on the final release when refcount reaches 0 (W11).
    if is_last && dwFlags != 0 {
        crate::kernel32::set_last_error(NTE_BAD_FLAGS);
        return false;
    }
    true
}

/// CryptGetProvParam: queries provider name, container, version, type, or keyset security descriptor.
// Wine: dlls/advapi32/crypt.c CryptGetProvParam -> rsaenh CPGetProvParam
#[win32_derive::dllexport]
pub fn CryptGetProvParam(
    ctx: &mut Context,
    hProv: u32,
    dwParam: u32,
    pbData: u32,
    pdwDataLen: u32,
    dwFlags: u32,
) -> bool {
    let prov = with_state(|s| {
        s.providers
            .get(&hProv)
            .map(|p| (p.prov_type, p.prov_name, p.container.clone()))
    });
    let Some((prov_type, prov_name, container)) = prov else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if pdwDataLen == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(len_bytes) = crate::guest::user_bytes(&ctx.memory, pdwDataLen, 4) else {
        crate::guest::bad_pointer("CryptGetProvParam", pdwDataLen);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let cap = u32::from_le_bytes(len_bytes.try_into().unwrap_or([0; 4])) as usize;

    let data: Vec<u8> = match dwParam {
        PP_IMPTYPE => 2u32.to_le_bytes().to_vec(), // CRYPT_IMPL_SOFTWARE
        PP_NAME => {
            let mut b = prov_name.as_bytes().to_vec();
            b.push(0);
            b
        }
        PP_VERSION => 0x0000_0200u32.to_le_bytes().to_vec(),
        PP_CONTAINER => {
            let mut b = container.into_bytes();
            b.push(0);
            b
        }
        PP_PROVTYPE => prov_type.to_le_bytes().to_vec(),
        PP_KEYSET_SEC_DESCR => {
            let info = if dwFlags == 0 { 1 | 2 | 4 } else { dwFlags };
            let (sd, _) = super::token::security_descriptor_bytes(info);
            let needed = u32::try_from(sd.len()).unwrap_or(u32::MAX);
            if !crate::guest::write_user(&mut ctx.memory, pdwDataLen, &needed.to_le_bytes()) {
                crate::guest::bad_pointer("CryptGetProvParam", pdwDataLen);
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                return false;
            }
            if pbData == 0 {
                // Wine: advapi32/tests/crypt.c test_container_sd expects TRUE with
                // LastError == ERROR_INSUFFICIENT_BUFFER and *pdwDataLen > 0.
                crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
                return true;
            }
            if cap < sd.len() {
                crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
                return false;
            }
            if !crate::guest::write_user(&mut ctx.memory, pbData, &sd) {
                crate::guest::bad_pointer("CryptGetProvParam", pbData);
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                return false;
            }
            crate::kernel32::set_last_error(0);
            return true;
        }
        _ => {
            crate::faked::faked!(
                "advapi32",
                "CryptGetProvParam: unsupported dwParam answered NTE_BAD_TYPE"
            );
            crate::kernel32::set_last_error(NTE_BAD_TYPE);
            return false;
        }
    };

    let needed = u32::try_from(data.len()).unwrap_or(u32::MAX);
    if !crate::guest::write_user(&mut ctx.memory, pdwDataLen, &needed.to_le_bytes()) {
        crate::guest::bad_pointer("CryptGetProvParam", pdwDataLen);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if pbData == 0 {
        crate::kernel32::set_last_error(0);
        return true;
    }
    if cap < data.len() {
        crate::kernel32::set_last_error(ERROR_MORE_DATA);
        return false;
    }
    if !crate::guest::write_user(&mut ctx.memory, pbData, &data) {
        crate::guest::bad_pointer("CryptGetProvParam", pbData);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::kernel32::set_last_error(0);
    true
}

/// CryptGenRandom: fills `pbBuffer` with `dwLen` host-sourced random bytes.
// Wine: dlls/advapi32/crypt.c CryptGenRandom
#[win32_derive::dllexport]
pub fn CryptGenRandom(ctx: &mut Context, hProv: u32, dwLen: u32, pbBuffer: u32) -> bool {
    if !with_state(|s| s.providers.contains_key(&hProv)) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if dwLen == 0 {
        return true;
    }
    let len = usize::try_from(dwLen).unwrap_or(usize::MAX);
    let filled =
        crate::guest::user_bytes_mut(&mut ctx.memory, pbBuffer, len).is_some_and(super::gen_random);
    if !filled {
        crate::kernel32::set_last_error(NTE_FAIL);
        return false;
    }
    true
}

/// CryptCreateHash: creates an in-memory MD5, SHA-1, or SHA-256 hash object.
// Wine: dlls/advapi32/crypt.c CryptCreateHash
#[win32_derive::dllexport]
pub fn CryptCreateHash(
    ctx: &mut Context,
    hProv: u32,
    Algid: u32,
    hKey: u32,
    dwFlags: u32,
    phHash: u32,
) -> bool {
    if !with_state(|s| s.providers.contains_key(&hProv)) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if phHash == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if dwFlags != 0 {
        crate::kernel32::set_last_error(NTE_BAD_FLAGS);
        return false;
    }
    if hKey != 0 {
        crate::faked::faked!(
            "advapi32",
            "CryptCreateHash: keyed hash algorithms are not implemented"
        );
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(alg) = HashAlg::from_algid(Algid) else {
        crate::faked::faked!(
            "advapi32",
            "CryptCreateHash: unsupported hash algorithm (only MD5, SHA-1, SHA-256 are implemented)"
        );
        crate::kernel32::set_last_error(NTE_BAD_ALGID);
        return false;
    };
    let handle = NEXT_HANDLE.fetch_add(8, Ordering::Relaxed);
    with_state(|s| {
        s.hashes.insert(
            handle,
            HashObj {
                provider: hProv,
                alg,
                state: HashState::new(alg),
                finished: None,
            },
        );
    });
    if !crate::guest::write_handle(ctx, phHash, handle) {
        with_state(|s| {
            s.hashes.remove(&handle);
        });
        crate::guest::bad_pointer("CryptCreateHash", phHash);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::kernel32::set_last_error(0);
    true
}

/// CryptHashData: appends `dwDataLen` bytes from `pbData` into an active hash object.
// Wine: dlls/advapi32/crypt.c CryptHashData; dlls/rsaenh/rsaenh.c CPHashData (CRYPT_USERDATA = 1)
#[win32_derive::dllexport]
pub fn CryptHashData(
    ctx: &mut Context,
    hHash: u32,
    pbData: u32,
    dwDataLen: u32,
    dwFlags: u32,
) -> bool {
    const CRYPT_USERDATA: u32 = 1;
    // Check hash handle before flags (Wine: dlls/advapi32/crypt.c CryptHashData) (W11).
    if !with_state(|s| s.hashes.contains_key(&hHash)) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if dwFlags & !CRYPT_USERDATA != 0 {
        crate::kernel32::set_last_error(NTE_BAD_FLAGS);
        return false;
    }
    let slice: &[u8] = if dwDataLen == 0 {
        &[]
    } else {
        let Some(slice) = crate::guest::user_bytes(&ctx.memory, pbData, dwDataLen as usize) else {
            crate::guest::bad_pointer("CryptHashData", pbData);
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        };
        slice
    };
    let res = with_state(|s| {
        let Some(h) = s.hashes.get_mut(&hHash) else {
            return Err(ERROR_INVALID_PARAMETER);
        };
        if h.finished.is_some() {
            return Err(NTE_BAD_HASH_STATE);
        }
        h.state.update(slice);
        Ok(())
    });
    match res {
        Ok(()) => true,
        Err(err) => {
            crate::kernel32::set_last_error(err);
            false
        }
    }
}

/// CryptGetHashParam: reads HP_ALGID, HP_HASHSIZE, or finalizes and reads HP_HASHVAL.
// Wine: dlls/advapi32/crypt.c CryptGetHashParam
#[win32_derive::dllexport]
pub fn CryptGetHashParam(
    ctx: &mut Context,
    hHash: u32,
    dwParam: u32,
    pbData: u32,
    pdwDataLen: u32,
    dwFlags: u32,
) -> bool {
    // Check hash handle before flags (Wine: dlls/advapi32/crypt.c CryptGetHashParam) (W11).
    if !with_state(|s| s.hashes.contains_key(&hHash)) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if dwFlags != 0 {
        crate::kernel32::set_last_error(NTE_BAD_FLAGS);
        return false;
    }
    if pdwDataLen == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(len_bytes) = crate::guest::user_bytes(&ctx.memory, pdwDataLen, 4) else {
        crate::guest::bad_pointer("CryptGetHashParam", pdwDataLen);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    let cap = u32::from_le_bytes(len_bytes.try_into().unwrap_or([0; 4])) as usize;

    let res = with_state(|s| {
        let Some(h) = s.hashes.get_mut(&hHash) else {
            return Err(ERROR_INVALID_PARAMETER);
        };
        match dwParam {
            HP_ALGID => Ok(h.alg.algid().to_le_bytes().to_vec()),
            HP_HASHSIZE => Ok((h.alg.digest_len() as u32).to_le_bytes().to_vec()),
            HP_HASHVAL => {
                if pbData == 0 {
                    // Size query does not require finalizing; returns digest length.
                    Ok(vec![0u8; h.alg.digest_len()])
                } else {
                    if h.finished.is_none() {
                        let d = h.state.finalize();
                        h.finished = Some(d);
                    }
                    Ok(h.finished.clone().unwrap_or_default())
                }
            }
            _ => {
                crate::faked::faked!(
                    "advapi32",
                    "CryptGetHashParam: unsupported dwParam answered NTE_BAD_TYPE"
                );
                Err(NTE_BAD_TYPE)
            }
        }
    });
    let data = match res {
        Ok(d) => d,
        Err(err) => {
            crate::kernel32::set_last_error(err);
            return false;
        }
    };
    let needed = u32::try_from(data.len()).unwrap_or(u32::MAX);
    if !crate::guest::write_user(&mut ctx.memory, pdwDataLen, &needed.to_le_bytes()) {
        crate::guest::bad_pointer("CryptGetHashParam", pdwDataLen);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if pbData == 0 {
        return true;
    }
    if cap < data.len() {
        crate::kernel32::set_last_error(ERROR_MORE_DATA);
        return false;
    }
    if !crate::guest::write_user(&mut ctx.memory, pbData, &data) {
        crate::guest::bad_pointer("CryptGetHashParam", pbData);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    true
}

/// CryptDestroyHash: destroys a hash object handle.
// Wine: dlls/advapi32/crypt.c CryptDestroyHash
#[win32_derive::dllexport]
pub fn CryptDestroyHash(_ctx: &mut Context, hHash: u32) -> bool {
    if with_state(|s| s.hashes.remove(&hHash).is_some()) {
        true
    } else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        false
    }
}

fn not_a_crypt_handle(what: &str, handle: u32) -> bool {
    log::warn!("{what}({handle:#x}): invalid or unsupported CryptoAPI handle");
    crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
    false
}

// Wine: dlls/advapi32/crypt.c CryptDestroyKey (key_from_handle)
#[win32_derive::dllexport]
pub fn CryptDestroyKey(_ctx: &mut Context, hKey: u32) -> bool {
    not_a_crypt_handle("CryptDestroyKey", hKey)
}

// Wine: dlls/advapi32/crypt.c CryptImportKey (provider_from_handle)
#[win32_derive::dllexport]
pub fn CryptImportKey(
    _ctx: &mut Context,
    hProv: u32,
    _pbData: u32,
    _dwDataLen: u32,
    _hPubKey: u32,
    _dwFlags: u32,
    _phKey: u32,
) -> bool {
    if with_state(|s| s.providers.contains_key(&hProv)) {
        crate::faked::faked!(
            "advapi32",
            "CryptImportKey: symmetric/asymmetric key import not implemented (NTE_BAD_TYPE)"
        );
        crate::kernel32::set_last_error(NTE_BAD_TYPE);
        return false;
    }
    not_a_crypt_handle("CryptImportKey", hProv)
}

// Wine: dlls/advapi32/crypt.c CryptSignHashA -> CryptSignHashW (hash_from_handle)
#[win32_derive::dllexport]
pub fn CryptSignHashA(
    _ctx: &mut Context,
    hHash: u32,
    _dwKeySpec: u32,
    _sDescription: u32,
    _dwFlags: u32,
    _pbSignature: u32,
    _pdwSigLen: u32,
) -> bool {
    if with_state(|s| s.hashes.contains_key(&hHash)) {
        crate::faked::faked!(
            "advapi32",
            "CryptSignHashA: signing not implemented (NTE_FAIL)"
        );
        crate::kernel32::set_last_error(NTE_FAIL);
        return false;
    }
    not_a_crypt_handle("CryptSignHashA", hHash)
}

// Wine: dlls/advapi32/crypt.c CryptVerifySignatureA -> CryptVerifySignatureW (hash_from_handle)
#[win32_derive::dllexport]
pub fn CryptVerifySignatureA(
    _ctx: &mut Context,
    hHash: u32,
    _pbSignature: u32,
    _dwSigLen: u32,
    _hPubKey: u32,
    _sDescription: u32,
    _dwFlags: u32,
) -> bool {
    if with_state(|s| s.hashes.contains_key(&hHash)) {
        crate::faked::faked!(
            "advapi32",
            "CryptVerifySignatureA: signature verification not implemented (NTE_FAIL)"
        );
        crate::kernel32::set_last_error(NTE_FAIL);
        return false;
    }
    not_a_crypt_handle("CryptVerifySignatureA", hHash)
}

// ---- Pure-Rust MD5 (RFC 1321), SHA-1 (FIPS 180-4), SHA-256 (FIPS 180-4) ----

fn read_u32_le(chunk: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([
        chunk.get(off).copied().unwrap_or(0),
        chunk.get(off.wrapping_add(1)).copied().unwrap_or(0),
        chunk.get(off.wrapping_add(2)).copied().unwrap_or(0),
        chunk.get(off.wrapping_add(3)).copied().unwrap_or(0),
    ])
}

fn read_u32_be(chunk: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([
        chunk.get(off).copied().unwrap_or(0),
        chunk.get(off.wrapping_add(1)).copied().unwrap_or(0),
        chunk.get(off.wrapping_add(2)).copied().unwrap_or(0),
        chunk.get(off.wrapping_add(3)).copied().unwrap_or(0),
    ])
}

fn copy_into(dst: &mut [u8], src: &[u8]) {
    for (d, &s) in dst.iter_mut().zip(src) {
        *d = s;
    }
}

fn stream_blocks(
    mut data: &[u8],
    block: &mut [u8; 64],
    block_len: &mut usize,
    total_len: &mut u64,
    mut compress: impl FnMut(&[u8]),
) {
    *total_len = total_len.wrapping_add(data.len() as u64);
    if *block_len > 0 {
        let take = (64usize.saturating_sub(*block_len)).min(data.len());
        if let (Some(dst), Some(src)) = (
            block.get_mut(*block_len..block_len.saturating_add(take)),
            data.get(..take),
        ) {
            copy_into(dst, src);
        }
        *block_len = block_len.saturating_add(take);
        data = data.get(take..).unwrap_or(&[]);
        if *block_len == 64 {
            compress(block);
            *block_len = 0;
        }
    }
    let mut chunks = data.chunks_exact(64);
    for chunk in &mut chunks {
        compress(chunk);
    }
    let rem = chunks.remainder();
    if !rem.is_empty() {
        if let Some(dst) = block.get_mut(..rem.len()) {
            copy_into(dst, rem);
        }
        *block_len = rem.len();
    }
}

fn finish_blocks(
    block: &mut [u8; 64],
    block_len: &mut usize,
    len_bytes: &[u8; 8],
    mut compress: impl FnMut(&[u8]),
) {
    if let Some(slot) = block.get_mut(*block_len) {
        *slot = 0x80;
    }
    *block_len = block_len.saturating_add(1);
    if *block_len > 56 {
        if let Some(tail) = block.get_mut(*block_len..) {
            tail.fill(0);
        }
        compress(block);
        block.fill(0);
        *block_len = 0;
    } else if let Some(mid) = block.get_mut(*block_len..56) {
        mid.fill(0);
    }
    if let Some(tail) = block.get_mut(56..64) {
        copy_into(tail, len_bytes);
    }
    compress(block);
}

fn md5_compress(state: &mut [u32; 4], chunk: &[u8]) {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];

    let mut m = [0u32; 16];
    for (i, slot) in m.iter_mut().enumerate() {
        *slot = read_u32_le(chunk, i.wrapping_mul(4));
    }
    let [mut a, mut b, mut c, mut d] = *state;
    for i in 0..64usize {
        let (f, g) = if i < 16 {
            ((b & c) | ((!b) & d), i)
        } else if i < 32 {
            (
                (d & b) | ((!d) & c),
                (i.wrapping_mul(5).wrapping_add(1)) & 15,
            )
        } else if i < 48 {
            (b ^ c ^ d, (i.wrapping_mul(3).wrapping_add(5)) & 15)
        } else {
            (c ^ (b | (!d)), i.wrapping_mul(7) & 15)
        };
        let k = K.get(i).copied().unwrap_or(0);
        let s = S.get(i).copied().unwrap_or(0);
        let mg = m.get(g).copied().unwrap_or(0);
        let tmp = d;
        d = c;
        c = b;
        let sum = a.wrapping_add(f).wrapping_add(k).wrapping_add(mg);
        let rot = if s & 31 == 0 {
            sum
        } else {
            sum.wrapping_shl(s) | sum.wrapping_shr(32u32.wrapping_sub(s))
        };
        b = b.wrapping_add(rot);
        a = tmp;
    }
    for (dst, add) in state.iter_mut().zip([a, b, c, d]) {
        *dst = dst.wrapping_add(add);
    }
}

fn sha1_compress(state: &mut [u32; 5], chunk: &[u8]) {
    let mut w = [0u32; 80];
    for i in 0..16usize {
        if let Some(slot) = w.get_mut(i) {
            *slot = read_u32_be(chunk, i.wrapping_mul(4));
        }
    }
    for i in 16..80usize {
        let v = w.get(i.wrapping_sub(3)).copied().unwrap_or(0)
            ^ w.get(i.wrapping_sub(8)).copied().unwrap_or(0)
            ^ w.get(i.wrapping_sub(14)).copied().unwrap_or(0)
            ^ w.get(i.wrapping_sub(16)).copied().unwrap_or(0);
        if let Some(slot) = w.get_mut(i) {
            *slot = v.rotate_left(1);
        }
    }
    let [mut a, mut b, mut c, mut d, mut e] = *state;
    for (i, &wi) in w.iter().enumerate() {
        let (f, k) = if i < 20 {
            ((b & c) | ((!b) & d), 0x5a82_7999u32)
        } else if i < 40 {
            (b ^ c ^ d, 0x6ed9_eba1u32)
        } else if i < 60 {
            ((b & c) | (b & d) | (c & d), 0x8f1b_bcdcu32)
        } else {
            (b ^ c ^ d, 0xca62_c1d6u32)
        };
        let temp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(wi);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
    }
    for (dst, add) in state.iter_mut().zip([a, b, c, d, e]) {
        *dst = dst.wrapping_add(add);
    }
}

fn sha256_compress(state: &mut [u32; 8], chunk: &[u8]) {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let mut w = [0u32; 64];
    for i in 0..16usize {
        if let Some(slot) = w.get_mut(i) {
            *slot = read_u32_be(chunk, i.wrapping_mul(4));
        }
    }
    for i in 16..64usize {
        let w15 = w.get(i.wrapping_sub(15)).copied().unwrap_or(0);
        let w2 = w.get(i.wrapping_sub(2)).copied().unwrap_or(0);
        let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
        let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
        let v = w
            .get(i.wrapping_sub(16))
            .copied()
            .unwrap_or(0)
            .wrapping_add(s0)
            .wrapping_add(w.get(i.wrapping_sub(7)).copied().unwrap_or(0))
            .wrapping_add(s1);
        if let Some(slot) = w.get_mut(i) {
            *slot = v;
        }
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *state;
    for i in 0..64usize {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let ki = K.get(i).copied().unwrap_or(0);
        let wi = w.get(i).copied().unwrap_or(0);
        let temp1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(ki)
            .wrapping_add(wi);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }
    for (dst, add) in state.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
        *dst = dst.wrapping_add(add);
    }
}

#[cfg(test)]
fn md5_digest(input: &[u8]) -> [u8; 16] {
    let mut s = HashState::new(HashAlg::Md5);
    s.update(input);
    s.finalize().try_into().unwrap_or([0; 16])
}

#[cfg(test)]
fn sha1_digest(input: &[u8]) -> [u8; 20] {
    let mut s = HashState::new(HashAlg::Sha1);
    s.update(input);
    s.finalize().try_into().unwrap_or([0; 20])
}

#[cfg(test)]
fn sha256_digest(input: &[u8]) -> [u8; 32] {
    let mut s = HashState::new(HashAlg::Sha256);
    s.update(input);
    s.finalize().try_into().unwrap_or([0; 32])
}

#[cfg(test)]
#[path = "tests_crypt.rs"]
mod tests_crypt;
