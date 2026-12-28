// provenance: clean Microsoft's bcrypt pages, Wine's dlls/bcrypt/tests, recorded runs of bcrypt15.c
//! bcrypt.dll (CNG): the hashes MD2, MD4, MD5, SHA1, SHA256, SHA384 and SHA512 with their HMACs,
//! AES with ECB, CBC, CFB and GCM, and the random generator, for 32-bit and 64-bit callers.
//!
//! Handles are numbers of one table of ours that knows each one's kind, so that a key passed as a
//! hash is an invalid handle. A program's object buffer (pbHashObject, pbKeyObject) is only
//! checked for its size; the object lives in the table.

#![allow(non_snake_case)]

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Context;

use crate::Uptr;
use crate::guest;

mod aes;
mod cipher;
mod hash;

use aes::Aes;
use cipher::Call;
use hash::{Alg, Hasher};

const STATUS_SUCCESS: u32 = 0;
const STATUS_UNSUCCESSFUL: u32 = 0xc000_0001;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_BUFFER_TOO_SMALL: u32 = 0xc000_0023;
const STATUS_NOT_SUPPORTED: u32 = 0xc000_00bb;
const STATUS_INVALID_BUFFER_SIZE: u32 = 0xc000_0206;
const STATUS_NOT_FOUND: u32 = 0xc000_0225;
const STATUS_AUTH_TAG_MISMATCH: u32 = 0xc000_a002;

/// Accepted as a documented flag, though BCryptOpenAlgorithmProvider's page says it is "only
/// supported in kernel mode".
const BCRYPT_PROV_DISPATCH: u32 = 0x01;
const BCRYPT_ALG_HANDLE_HMAC_FLAG: u32 = 0x08;
const BCRYPT_HASH_REUSABLE_FLAG: u32 = 0x20;
const BCRYPT_BLOCK_PADDING: u32 = 0x01;
const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x02;

const PRIMITIVE_PROVIDER: &str = "Microsoft Primitive Provider";

/// What ObjectLength reports. Windows' figures differ; a program only allocates that much.
const HASH_OBJECT: u32 = 256;
const KEY_OBJECT: u32 = 640;

/// The names a program can get with GetProcAddress (the loader's table takes them from here).
pub const EXPORTS: &[&str] = &[
    "BCryptOpenAlgorithmProvider",
    "BCryptCloseAlgorithmProvider",
    "BCryptGetProperty",
    "BCryptSetProperty",
    "BCryptCreateHash",
    "BCryptHashData",
    "BCryptFinishHash",
    "BCryptDestroyHash",
    "BCryptDuplicateHash",
    "BCryptGenerateSymmetricKey",
    "BCryptEncrypt",
    "BCryptDecrypt",
    "BCryptDestroyKey",
    "BCryptDuplicateKey",
    "BCryptGenRandom",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chaining {
    Ecb,
    Cbc,
    Cfb,
    Gcm,
}

impl Chaining {
    const ALL: [Chaining; 4] = [Chaining::Ecb, Chaining::Cbc, Chaining::Cfb, Chaining::Gcm];

    fn name(self) -> &'static str {
        match self {
            Chaining::Ecb => "ChainingModeECB",
            Chaining::Cbc => "ChainingModeCBC",
            Chaining::Cfb => "ChainingModeCFB",
            Chaining::Gcm => "ChainingModeGCM",
        }
    }
}

/// What an algorithm handle and the keys made with it hold about the mode.
#[derive(Clone, Copy)]
struct Modes {
    chaining: Chaining,
    /// BCRYPT_MESSAGE_BLOCK_LENGTH: CFB's segment in bytes, 1 or 16.
    segment: u32,
}

#[derive(Clone, Copy)]
enum Algorithm {
    Hash {
        alg: Alg,
        hmac: bool,
        reusable: bool,
    },
    Aes(Modes),
    Rng,
}

#[derive(Clone)]
struct Hash {
    hasher: Hasher,
    /// The algorithm handle it was made with.
    provider: u32,
    reusable: bool,
    finished: bool,
}

#[derive(Clone)]
struct Key {
    aes: Aes,
    modes: Modes,
    provider: u32,
    bits: u32,
    /// What a CBC or CFB call without a vector goes on from: where the last successful call of
    /// this key left the chain, or what the "IV" property set. Zeros in a new key.
    chain: [u8; 16],
}

enum Object {
    Algorithm(Algorithm),
    Hash(Box<Hash>),
    Key(Box<Key>),
}

struct Table {
    objects: BTreeMap<u32, Object>,
    issued: u32,
}

static TABLE: Mutex<Table> = Mutex::new(Table {
    objects: BTreeMap::new(),
    issued: 0,
});

fn table() -> MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The table's key for a handle argument; 0, which is never issued, for one above 4 GB.
fn number(handle: Uptr) -> u32 {
    u32::try_from(handle.0).unwrap_or(0)
}

impl Table {
    fn insert(&mut self, object: Object) -> u32 {
        loop {
            self.issued = self.issued.wrapping_add(4);
            let handle = 0x6b00_0000u32.wrapping_add(self.issued);
            if handle >= 0x1_0000 && !self.objects.contains_key(&handle) {
                self.objects.insert(handle, object);
                return handle;
            }
        }
    }

    fn algorithm(&self, handle: Uptr) -> Result<Algorithm, u32> {
        note_pseudo_handle(handle);
        match self.objects.get(&number(handle)) {
            Some(Object::Algorithm(algorithm)) => Ok(*algorithm),
            _ => Err(STATUS_INVALID_HANDLE),
        }
    }

    fn hash(&mut self, handle: Uptr) -> Result<&mut Hash, u32> {
        match self.objects.get_mut(&number(handle)) {
            Some(Object::Hash(hash)) => Ok(hash),
            _ => Err(STATUS_INVALID_HANDLE),
        }
    }

    fn key(&mut self, handle: Uptr) -> Result<&mut Key, u32> {
        match self.objects.get_mut(&number(handle)) {
            Some(Object::Key(key)) => Ok(key),
            _ => Err(STATUS_INVALID_HANDLE),
        }
    }
}

/// Logs a BCRYPT_*_ALG_HANDLE, which the table doesn't have.
fn note_pseudo_handle(handle: Uptr) {
    if (1..0x1000).contains(&handle.0) {
        crate::faked::faked!(
            "bcrypt",
            "algorithm pseudo-handles (BCRYPT_*_ALG_HANDLE) are invalid handles"
        );
    }
}

/// STATUS_NOT_SUPPORTED for a property we don't set on the object.
fn unsettable() -> u32 {
    crate::faked::faked!(
        "bcrypt",
        "BCryptSetProperty: only ChainingMode and MessageBlockLength of AES, and a key's IV"
    );
    STATUS_NOT_SUPPORTED
}

fn status(result: Result<(), u32>) -> u32 {
    match result {
        Ok(()) => STATUS_SUCCESS,
        Err(status) => status,
    }
}

fn require(condition: bool, otherwise: u32) -> Result<(), u32> {
    if condition { Ok(()) } else { Err(otherwise) }
}

/// The program's `len` bytes at `addr`.
fn input(ctx: &Context, addr: u32, len: u32) -> Result<&[u8], u32> {
    if len == 0 {
        return Ok(&[]);
    }
    guest::user_bytes(&ctx.memory, addr, len as usize).ok_or(STATUS_INVALID_PARAMETER)
}

fn output(ctx: &mut Context, addr: u32, bytes: &[u8]) -> Result<(), u32> {
    require(
        guest::write_user(&mut ctx.memory, addr, bytes),
        STATUS_INVALID_PARAMETER,
    )
}

/// The NUL-terminated wide string at `addr`, cut off after 64 units (no name we know is that
/// long); None if `addr` is NULL or it runs out of memory.
fn wide_string(ctx: &Context, addr: u32) -> Option<String> {
    let mut units = Vec::new();
    for index in 0..64u32 {
        let at = addr.checked_add(index.checked_mul(2)?)?;
        let unit = guest::user_bytes(&ctx.memory, at, 2)?;
        let unit = u16::from_le_bytes(unit.try_into().ok()?);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    Some(String::from_utf16_lossy(&units))
}

fn wide_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn dword(value: u32) -> Vec<u8> {
    value.to_le_bytes().to_vec()
}

/// Puts a new object into the table and its handle at `result`.
fn publish(ctx: &mut Context, result: u32, object: Object) -> Result<(), u32> {
    let handle = table().insert(object);
    if guest::write_ptr(ctx, result, u64::from(handle)) {
        Ok(())
    } else {
        table().objects.remove(&handle);
        Err(STATUS_INVALID_PARAMETER)
    }
}

/// pbHashObject/cbHashObject and their key counterparts: with no buffer the function allocates
/// its own; a buffer has to hold ObjectLength bytes.
fn object_fits(object: u32, len: u32, need: u32) -> Result<(), u32> {
    require(object == 0 || len >= need, STATUS_BUFFER_TOO_SMALL)
}

fn open(
    ctx: &mut Context,
    result: u32,
    id: u32,
    implementation: u32,
    flags: u32,
) -> Result<(), u32> {
    require(result != 0, STATUS_INVALID_PARAMETER)?;
    let name = wide_string(ctx, id).ok_or(STATUS_INVALID_PARAMETER)?;
    let known = BCRYPT_PROV_DISPATCH | BCRYPT_ALG_HANDLE_HMAC_FLAG | BCRYPT_HASH_REUSABLE_FLAG;
    require(flags & !known == 0, STATUS_NOT_SUPPORTED)?;
    if implementation != 0 {
        let provider = wide_string(ctx, implementation).ok_or(STATUS_INVALID_PARAMETER)?;
        require(provider == PRIMITIVE_PROVIDER, STATUS_NOT_FOUND)?;
    }
    let algorithm = if let Some(alg) = Alg::ALL.into_iter().find(|alg| alg.name() == name) {
        Algorithm::Hash {
            alg,
            hmac: flags & BCRYPT_ALG_HANDLE_HMAC_FLAG != 0,
            reusable: flags & BCRYPT_HASH_REUSABLE_FLAG != 0,
        }
    } else if name == "AES" {
        Algorithm::Aes(Modes {
            chaining: Chaining::Cbc,
            segment: 1,
        })
    } else if name == "RNG" {
        Algorithm::Rng
    } else {
        log::warn!("BCryptOpenAlgorithmProvider: algorithm {name:?} is not available");
        crate::faked::faked!(
            "bcrypt",
            "only the hashes, AES and RNG: 3DES, RC4, RSA, ECDSA_P256 and other algorithms fail with STATUS_NOT_FOUND"
        );
        return Err(STATUS_NOT_FOUND);
    };
    publish(ctx, result, Object::Algorithm(algorithm))
}

fn property(object: &Object, name: &str, pointer_size: u32) -> Option<Vec<u8>> {
    let handle = |handle: u32| {
        let mut bytes = u64::from(handle).to_le_bytes().to_vec();
        bytes.truncate(pointer_size as usize);
        bytes
    };
    // Sixty-four bytes whatever the name, as recorded.
    let mode = |modes: Modes| {
        let mut bytes = wide_bytes(modes.chaining.name());
        bytes.resize(64, 0);
        bytes
    };
    // The default, 1, in the modes that don't use it.
    let block_length = |modes: Modes| match modes.chaining {
        Chaining::Cfb => dword(modes.segment),
        _ => dword(1),
    };
    match object {
        Object::Algorithm(Algorithm::Hash { alg, .. }) => match name {
            "AlgorithmName" => Some(wide_bytes(alg.name())),
            "ObjectLength" => Some(dword(HASH_OBJECT)),
            "HashDigestLength" => Some(dword(alg.digest_len())),
            "HashBlockLength" => Some(dword(alg.block_len())),
            _ => None,
        },
        Object::Algorithm(Algorithm::Aes(modes)) => match name {
            "AlgorithmName" => Some(wide_bytes("AES")),
            "ObjectLength" => Some(dword(KEY_OBJECT)),
            "BlockLength" => Some(dword(16)),
            // "An array of DWORDs" (CNG Property Identifiers): AES has the one block length.
            "BlockSizeList" => Some(dword(16)),
            "ChainingMode" => Some(mode(*modes)),
            // BCRYPT_KEY_LENGTHS_STRUCT: minimum, maximum, step, in bits.
            "KeyLengths" => Some([128u32, 256, 64].into_iter().flat_map(dword).collect()),
            // BCRYPT_AUTH_TAG_LENGTHS_STRUCT, in bytes.
            "AuthTagLength" => (modes.chaining == Chaining::Gcm)
                .then(|| [12u32, 16, 1].into_iter().flat_map(dword).collect()),
            "MessageBlockLength" => Some(block_length(*modes)),
            _ => None,
        },
        Object::Algorithm(Algorithm::Rng) => match name {
            "AlgorithmName" => Some(wide_bytes("RNG")),
            _ => None,
        },
        Object::Hash(hash) => match name {
            "AlgorithmName" => Some(wide_bytes(hash.hasher.alg.name())),
            "ObjectLength" => Some(dword(HASH_OBJECT)),
            "HashDigestLength" => Some(dword(hash.hasher.alg.digest_len())),
            "HashBlockLength" => Some(dword(hash.hasher.alg.block_len())),
            "ProviderHandle" => Some(handle(hash.provider)),
            _ => None,
        },
        Object::Key(key) => match name {
            "BlockLength" => Some(dword(16)),
            "ChainingMode" => Some(mode(key.modes)),
            "KeyLength" | "KeyStrength" => Some(dword(key.bits)),
            "MessageBlockLength" => Some(block_length(key.modes)),
            "ProviderHandle" => Some(handle(key.provider)),
            _ => None,
        },
    }
}

fn get_property(
    ctx: &mut Context,
    object: Uptr,
    name: u32,
    out: u32,
    out_len: u32,
    result: u32,
) -> Result<(), u32> {
    note_pseudo_handle(object);
    let pointer_size = guest::ptr_size(ctx);
    let bytes = {
        let table = table();
        let object = table
            .objects
            .get(&number(object))
            .ok_or(STATUS_INVALID_HANDLE)?;
        require(name != 0 && result != 0, STATUS_INVALID_PARAMETER)?;
        let name = wide_string(ctx, name).ok_or(STATUS_INVALID_PARAMETER)?;
        let Some(bytes) = property(object, &name, pointer_size) else {
            crate::faked::faked!(
                "bcrypt",
                "BCryptGetProperty: a property the object doesn't have here"
            );
            return Err(STATUS_NOT_SUPPORTED);
        };
        bytes
    };
    // A property is at most 64 bytes.
    let need = bytes.len() as u32;
    output(ctx, result, &need.to_le_bytes())?;
    if out == 0 {
        return Ok(());
    }
    require(out_len >= need, STATUS_BUFFER_TOO_SMALL)?;
    output(ctx, out, &bytes)
}

fn set_chaining(ctx: &Context, modes: &mut Modes, value: u32) -> Result<(), u32> {
    let value = wide_string(ctx, value).ok_or(STATUS_INVALID_PARAMETER)?;
    let Some(chaining) = Chaining::ALL.into_iter().find(|c| c.name() == value) else {
        if value == "ChainingModeCCM" {
            crate::faked::faked!("bcrypt", "AES-CCM is not implemented");
        }
        return Err(STATUS_NOT_SUPPORTED);
    };
    modes.chaining = chaining;
    Ok(())
}

fn set_segment(ctx: &Context, modes: &mut Modes, value: u32, len: u32) -> Result<(), u32> {
    require(modes.chaining == Chaining::Cfb, STATUS_NOT_SUPPORTED)?;
    require(len == 4, STATUS_INVALID_PARAMETER)?;
    let segment = input(ctx, value, 4)?
        .try_into()
        .map(u32::from_le_bytes)
        .map_err(|_| STATUS_INVALID_PARAMETER)?;
    require(segment == 1 || segment == 16, STATUS_INVALID_PARAMETER)?;
    modes.segment = segment;
    Ok(())
}

/// BCRYPT_INITIALIZATION_VECTOR: one block.
fn set_chain(ctx: &Context, key: &mut Key, value: u32, len: u32) -> Result<(), u32> {
    require(len == 16, STATUS_INVALID_PARAMETER)?;
    key.chain = input(ctx, value, 16)?
        .try_into()
        .map_err(|_| STATUS_INVALID_PARAMETER)?;
    Ok(())
}

fn set_property(ctx: &Context, object: Uptr, name: u32, value: u32, len: u32) -> Result<(), u32> {
    note_pseudo_handle(object);
    let mut table = table();
    let object = table
        .objects
        .get_mut(&number(object))
        .ok_or(STATUS_INVALID_HANDLE)?;
    let name = wide_string(ctx, name).ok_or(STATUS_INVALID_PARAMETER)?;
    let modes = match object {
        Object::Algorithm(Algorithm::Aes(modes)) => modes,
        Object::Key(key) if name == "IV" => return set_chain(ctx, key, value, len),
        Object::Key(key) => &mut key.modes,
        _ => return Err(unsettable()),
    };
    match name.as_str() {
        "ChainingMode" => set_chaining(ctx, modes, value),
        "MessageBlockLength" => set_segment(ctx, modes, value, len),
        _ => Err(unsettable()),
    }
}

#[allow(clippy::too_many_arguments)]
fn create_hash(
    ctx: &mut Context,
    algorithm: Uptr,
    result: u32,
    object: u32,
    object_len: u32,
    secret: u32,
    secret_len: u32,
    flags: u32,
) -> Result<(), u32> {
    let Algorithm::Hash {
        alg,
        hmac,
        reusable,
    } = table().algorithm(algorithm)?
    else {
        return Err(STATUS_NOT_SUPPORTED);
    };
    require(result != 0, STATUS_INVALID_PARAMETER)?;
    require(
        flags & !BCRYPT_HASH_REUSABLE_FLAG == 0,
        STATUS_INVALID_PARAMETER,
    )?;
    // A plain hash takes no secret, not even one of no bytes.
    require(
        hmac || (secret == 0 && secret_len == 0),
        STATUS_INVALID_PARAMETER,
    )?;
    object_fits(object, object_len, HASH_OBJECT)?;
    let key = input(ctx, secret, secret_len)?;
    let hash = Hash {
        hasher: Hasher::new(alg, hmac.then_some(key)),
        provider: number(algorithm),
        reusable: reusable || flags & BCRYPT_HASH_REUSABLE_FLAG != 0,
        finished: false,
    };
    publish(ctx, result, Object::Hash(Box::new(hash)))
}

fn hash_data(ctx: &Context, hash: Uptr, data: u32, len: u32) -> Result<(), u32> {
    let mut table = table();
    let hash = table.hash(hash)?;
    require(!hash.finished, STATUS_INVALID_HANDLE)?;
    hash.hasher.update(input(ctx, data, len)?);
    Ok(())
}

fn finish_hash(ctx: &mut Context, hash: Uptr, out: u32, len: u32) -> Result<(), u32> {
    let mut table = table();
    let hash = table.hash(hash)?;
    require(!hash.finished, STATUS_INVALID_HANDLE)?;
    require(
        out != 0 && len == hash.hasher.alg.digest_len(),
        STATUS_INVALID_PARAMETER,
    )?;
    output(ctx, out, &hash.hasher.digest())?;
    if hash.reusable {
        hash.hasher.reset();
    } else {
        hash.finished = true;
    }
    Ok(())
}

fn destroy_hash(hash: Uptr) -> Result<(), u32> {
    let mut table = table();
    let handle = number(hash);
    match table.objects.get(&handle) {
        Some(Object::Hash(_)) => {
            table.objects.remove(&handle);
            Ok(())
        }
        Some(_) => Err(STATUS_INVALID_HANDLE),
        // Also for a hash destroyed before and for NULL, as recorded and as Wine's test has it.
        None => Err(STATUS_INVALID_PARAMETER),
    }
}

fn duplicate_hash(
    ctx: &mut Context,
    hash: Uptr,
    result: u32,
    object: u32,
    object_len: u32,
) -> Result<(), u32> {
    let twin = {
        let mut table = table();
        let hash = table.hash(hash)?;
        require(!hash.finished, STATUS_INVALID_HANDLE)?;
        hash.clone()
    };
    require(result != 0, STATUS_INVALID_PARAMETER)?;
    object_fits(object, object_len, HASH_OBJECT)?;
    publish(ctx, result, Object::Hash(Box::new(twin)))
}

#[allow(clippy::too_many_arguments)]
fn generate_key(
    ctx: &mut Context,
    algorithm: Uptr,
    result: u32,
    object: u32,
    object_len: u32,
    secret: u32,
    secret_len: u32,
) -> Result<(), u32> {
    let Algorithm::Aes(modes) = table().algorithm(algorithm)? else {
        return Err(STATUS_NOT_SUPPORTED);
    };
    require(result != 0 && secret != 0, STATUS_INVALID_PARAMETER)?;
    // Secret bytes beyond the largest key are ignored.
    let used = match secret_len {
        16 | 24 | 32 => secret_len,
        33.. => 32,
        _ => return Err(STATUS_INVALID_PARAMETER),
    };
    object_fits(object, object_len, KEY_OBJECT)?;
    let aes = Aes::new(input(ctx, secret, used)?).ok_or(STATUS_INVALID_PARAMETER)?;
    let key = Key {
        aes,
        modes,
        provider: number(algorithm),
        bits: used.saturating_mul(8),
        chain: [0; 16],
    };
    publish(ctx, result, Object::Key(Box::new(key)))
}

fn duplicate_key(
    ctx: &mut Context,
    key: Uptr,
    result: u32,
    object: u32,
    object_len: u32,
) -> Result<(), u32> {
    let mut twin = table().key(key)?.clone();
    // Not documented: the copy starts with a new key's chain.
    twin.chain = [0; 16];
    require(result != 0, STATUS_INVALID_PARAMETER)?;
    object_fits(object, object_len, KEY_OBJECT)?;
    publish(ctx, result, Object::Key(Box::new(twin)))
}

/// Removes `handle` if `is` says it is of the kind asked for.
fn remove(handle: Uptr, is: fn(&Object) -> bool) -> Result<(), u32> {
    let mut table = table();
    let handle = number(handle);
    require(
        table.objects.get(&handle).is_some_and(is),
        STATUS_INVALID_HANDLE,
    )?;
    table.objects.remove(&handle);
    Ok(())
}

fn gen_random(
    ctx: &mut Context,
    algorithm: Uptr,
    buffer: u32,
    len: u32,
    flags: u32,
) -> Result<(), u32> {
    if flags & BCRYPT_USE_SYSTEM_PREFERRED_RNG != 0 {
        require(algorithm.0 == 0, STATUS_INVALID_PARAMETER)?;
    } else {
        require(
            matches!(table().algorithm(algorithm)?, Algorithm::Rng),
            STATUS_INVALID_HANDLE,
        )?;
    }
    require(buffer != 0, STATUS_INVALID_PARAMETER)?;
    if len == 0 {
        return Ok(());
    }
    let bytes = guest::user_bytes_mut(&mut ctx.memory, buffer, len as usize)
        .ok_or(STATUS_INVALID_PARAMETER)?;
    require(crate::advapi32::gen_random(bytes), STATUS_UNSUCCESSFUL)
}

/// BCryptOpenAlgorithmProvider: a handle for a hash, AES or the RNG.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptopenalgorithmprovider
/// Wine: dlls/bcrypt/tests/bcrypt.c test_hashes; recorded runs of bcrypt15.c.
/// faked: only the hashes, AES and RNG; other algorithms fail with STATUS_NOT_FOUND.
#[win32_derive::dllexport]
pub fn BCryptOpenAlgorithmProvider(
    ctx: &mut Context,
    phAlgorithm: u32,
    pszAlgId: u32,
    pszImplementation: u32,
    dwFlags: u32,
) -> u32 {
    status(open(ctx, phAlgorithm, pszAlgId, pszImplementation, dwFlags))
}

/// BCryptCloseAlgorithmProvider. Hashes and keys made with the handle stay usable.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptclosealgorithmprovider
/// Wine: dlls/bcrypt/tests/bcrypt.c test_aes; recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptCloseAlgorithmProvider(ctx: &mut Context, hAlgorithm: Uptr, dwFlags: u32) -> u32 {
    let _ = (ctx, dwFlags);
    status(remove(hAlgorithm, |object| {
        matches!(object, Object::Algorithm(_))
    }))
}

/// BCryptGetProperty, of an algorithm, hash or key. A NULL pbOutput asks for the size.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptgetproperty
/// Wine: dlls/bcrypt/tests/bcrypt.c test_BCryptGetProperty; recorded runs of bcrypt15.c.
/// faked: the properties of CNG that these objects' tests and recordings don't ask for are
/// STATUS_NOT_SUPPORTED, and ObjectLength is our own figure.
#[win32_derive::dllexport]
pub fn BCryptGetProperty(
    ctx: &mut Context,
    hObject: Uptr,
    pszProperty: u32,
    pbOutput: u32,
    cbOutput: u32,
    pcbResult: u32,
    dwFlags: u32,
) -> u32 {
    let _ = dwFlags;
    status(get_property(
        ctx,
        hObject,
        pszProperty,
        pbOutput,
        cbOutput,
        pcbResult,
    ))
}

/// BCryptSetProperty: ChainingMode and MessageBlockLength of an AES algorithm or key, and a
/// key's IV (learn.microsoft.com/en-us/windows/win32/seccng/cng-property-identifiers).
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptsetproperty
/// Wine: dlls/bcrypt/tests/bcrypt.c test_aes; recorded runs of bcrypt15.c.
/// faked: CCM and the other settable properties are STATUS_NOT_SUPPORTED.
#[win32_derive::dllexport]
pub fn BCryptSetProperty(
    ctx: &mut Context,
    hObject: Uptr,
    pszProperty: u32,
    pbInput: u32,
    cbInput: u32,
    dwFlags: u32,
) -> u32 {
    let _ = dwFlags;
    status(set_property(ctx, hObject, pszProperty, pbInput, cbInput))
}

/// BCryptCreateHash, with an HMAC key if the algorithm was opened for HMAC.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptcreatehash
/// Wine: dlls/bcrypt/tests/bcrypt.c test_hash; recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptCreateHash(
    ctx: &mut Context,
    hAlgorithm: Uptr,
    phHash: u32,
    pbHashObject: u32,
    cbHashObject: u32,
    pbSecret: u32,
    cbSecret: u32,
    dwFlags: u32,
) -> u32 {
    status(create_hash(
        ctx,
        hAlgorithm,
        phHash,
        pbHashObject,
        cbHashObject,
        pbSecret,
        cbSecret,
        dwFlags,
    ))
}

/// BCryptHashData. A finished hash that isn't reusable is an invalid handle.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcrypthashdata
/// Wine: dlls/bcrypt/tests/bcrypt.c test_hash; recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptHashData(
    ctx: &mut Context,
    hHash: Uptr,
    pbInput: u32,
    cbInput: u32,
    dwFlags: u32,
) -> u32 {
    let _ = dwFlags;
    status(hash_data(ctx, hHash, pbInput, cbInput))
}

/// BCryptFinishHash: cbOutput is the digest's size exactly.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptfinishhash
/// Wine: dlls/bcrypt/tests/bcrypt.c test_hash; recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptFinishHash(
    ctx: &mut Context,
    hHash: Uptr,
    pbOutput: u32,
    cbOutput: u32,
    dwFlags: u32,
) -> u32 {
    let _ = dwFlags;
    status(finish_hash(ctx, hHash, pbOutput, cbOutput))
}

/// BCryptDestroyHash; the state is cleared.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptdestroyhash
/// Wine: dlls/bcrypt/tests/bcrypt.c test_hash (NULL and a destroyed handle are
/// STATUS_INVALID_PARAMETER); recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptDestroyHash(ctx: &mut Context, hHash: Uptr) -> u32 {
    let _ = ctx;
    status(destroy_hash(hHash))
}

/// BCryptDuplicateHash: an independent copy with what was hashed so far.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptduplicatehash
/// Wine: recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptDuplicateHash(
    ctx: &mut Context,
    hHash: Uptr,
    phNewHash: u32,
    pbHashObject: u32,
    cbHashObject: u32,
    dwFlags: u32,
) -> u32 {
    let _ = dwFlags;
    status(duplicate_hash(
        ctx,
        hHash,
        phNewHash,
        pbHashObject,
        cbHashObject,
    ))
}

/// BCryptGenerateSymmetricKey: an AES key of 16, 24 or 32 bytes; more than 32 are cut off.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptgeneratesymmetrickey
/// Wine: dlls/bcrypt/tests/bcrypt.c test_BCryptGenerateSymmetricKey; recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptGenerateSymmetricKey(
    ctx: &mut Context,
    hAlgorithm: Uptr,
    phKey: u32,
    pbKeyObject: u32,
    cbKeyObject: u32,
    pbSecret: u32,
    cbSecret: u32,
    dwFlags: u32,
) -> u32 {
    let _ = dwFlags;
    status(generate_key(
        ctx,
        hAlgorithm,
        phKey,
        pbKeyObject,
        cbKeyObject,
        pbSecret,
        cbSecret,
    ))
}

/// BCryptEncrypt with an AES key. A CBC or CFB call without a vector goes on with the key's
/// chain (Wine: recorded runs of bcrypt_vector.c).
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptencrypt
/// Wine: dlls/bcrypt/tests/bcrypt.c test_BCryptEncrypt; recorded runs of bcrypt15.c.
/// faked: chained GCM calls (BCRYPT_AUTH_MODE_CHAIN_CALLS_FLAG) are STATUS_NOT_SUPPORTED.
#[win32_derive::dllexport]
pub fn BCryptEncrypt(
    ctx: &mut Context,
    hKey: Uptr,
    pbInput: u32,
    cbInput: u32,
    pPaddingInfo: u32,
    pbIV: u32,
    cbIV: u32,
    pbOutput: u32,
    cbOutput: u32,
    pcbResult: u32,
    dwFlags: u32,
) -> u32 {
    let call = Call {
        key: hKey,
        input: pbInput,
        input_len: cbInput,
        info: pPaddingInfo,
        iv: pbIV,
        iv_len: cbIV,
        output: pbOutput,
        output_len: cbOutput,
        result: pcbResult,
        flags: dwFlags,
    };
    status(cipher::crypt(ctx, false, &call))
}

/// BCryptDecrypt with an AES key. After a wrong GCM tag the output has been written, with zeros.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptdecrypt
/// Wine: dlls/bcrypt/tests/bcrypt.c test_BCryptDecrypt; recorded runs of bcrypt15.c.
/// faked: chained GCM calls (BCRYPT_AUTH_MODE_CHAIN_CALLS_FLAG) are STATUS_NOT_SUPPORTED.
#[win32_derive::dllexport]
pub fn BCryptDecrypt(
    ctx: &mut Context,
    hKey: Uptr,
    pbInput: u32,
    cbInput: u32,
    pPaddingInfo: u32,
    pbIV: u32,
    cbIV: u32,
    pbOutput: u32,
    cbOutput: u32,
    pcbResult: u32,
    dwFlags: u32,
) -> u32 {
    let call = Call {
        key: hKey,
        input: pbInput,
        input_len: cbInput,
        info: pPaddingInfo,
        iv: pbIV,
        iv_len: cbIV,
        output: pbOutput,
        output_len: cbOutput,
        result: pcbResult,
        flags: dwFlags,
    };
    status(cipher::crypt(ctx, true, &call))
}

/// BCryptDestroyKey; the round keys are cleared.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptdestroykey
/// Wine: dlls/bcrypt/tests/bcrypt.c test_aes; recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptDestroyKey(ctx: &mut Context, hKey: Uptr) -> u32 {
    let _ = ctx;
    status(remove(hKey, |object| matches!(object, Object::Key(_))))
}

/// BCryptDuplicateKey: an independent copy, with the key's own chaining mode and a new chain.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptduplicatekey
/// Wine: dlls/bcrypt/tests/bcrypt.c test_BCryptGenerateSymmetricKey; recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptDuplicateKey(
    ctx: &mut Context,
    hKey: Uptr,
    phNewKey: u32,
    pbKeyObject: u32,
    cbKeyObject: u32,
    dwFlags: u32,
) -> u32 {
    let _ = dwFlags;
    status(duplicate_key(ctx, hKey, phNewKey, pbKeyObject, cbKeyObject))
}

/// BCryptGenRandom, from the source CryptGenRandom uses. With
/// BCRYPT_USE_SYSTEM_PREFERRED_RNG the handle is NULL.
/// learn.microsoft.com/en-us/windows/win32/api/bcrypt/nf-bcrypt-bcryptgenrandom
/// Wine: dlls/bcrypt/tests/bcrypt.c test_BCryptGenRandom; recorded runs of bcrypt15.c.
#[win32_derive::dllexport]
pub fn BCryptGenRandom(
    ctx: &mut Context,
    hAlgorithm: Uptr,
    pbBuffer: u32,
    cbBuffer: u32,
    dwFlags: u32,
) -> u32 {
    status(gen_random(ctx, hAlgorithm, pbBuffer, cbBuffer, dwFlags))
}

#[cfg(test)]
#[path = "bcrypt/tests_dll.rs"]
mod tests;
