use runtime::Context;

use crate::stub;

pub type HKEY = u32;

const ERROR_FILE_NOT_FOUND: u32 = 2;

#[win32_derive::dllexport]
pub fn RegCloseKey(_ctx: &mut Context, _hKey: HKEY) -> u32 /* WIN32_ERROR */ {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn GetUserNameA(
    ctx: &mut Context,
    lpBuffer: crate::Ptr<u8>,
    pcbBuffer: crate::Ptr<u32>,
) -> bool {
    let name = b"user";
    let size = pcbBuffer.read(&ctx.memory).unwrap_or(0);
    if (size as usize) < name.len() + 1 {
        return false;
    }
    ctx.memory[lpBuffer.addr..][..name.len()].copy_from_slice(name);
    ctx.memory.write::<u8>(lpBuffer.addr + name.len() as u32, 0);
    pcbBuffer.write(&mut ctx.memory, name.len() as u32 + 1);
    true
}

#[win32_derive::dllexport]
pub fn RegCreateKeyExW(
    _ctx: &mut Context,
    _hKey: HKEY,
    _lpSubKey: u32, /* WSTR */
    _Reserved: u32,
    _lpClass: u32,              /* WSTR */
    _dwOptions: u32,            /* REG_OPEN_CREATE_OPTIONS */
    _samDesired: u32,           /* REG_SAM_FLAGS */
    _lpSecurityAttributes: u32, /* SECURITY_ATTRIBUTES */
    _phkResult: HKEY,
    _lpdwDisposition: u32, /* REG_CREATE_KEY_DISPOSITION */
) -> u32 /* WIN32_ERROR */ {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn RegOpenKeyExA(
    _ctx: &mut Context,
    _hKey: HKEY,
    _lpSubKey: u32, /* STR */
    _ulOptions: u32,
    _samDesired: u32, /* REG_SAM_FLAGS */
    _phkResult: HKEY,
) -> u32 /* WIN32_ERROR */ {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn RegQueryValueExA(
    _ctx: &mut Context,
    _hKey: HKEY,
    _lpValueName: u32, /* STR */
    _lpReserved: u32,
    _lpType: u32, /* REG_VALUE_TYPE */
    _lpData: u32,
    _lpcbData: u32,
) -> u32 /* WIN32_ERROR */ {
    stub!(ERROR_FILE_NOT_FOUND)
}

#[win32_derive::dllexport]
pub fn RegQueryValueExW(
    _ctx: &mut Context,
    _hKey: HKEY,
    _lpValueName: u32, /* WSTR */
    _lpReserved: u32,
    _lpType: u32, /* REG_VALUE_TYPE */
    _lpData: u32,
    _lpcbData: u32,
) -> u32 /* WIN32_ERROR */ {
    stub!(ERROR_FILE_NOT_FOUND)
}

#[win32_derive::dllexport]
pub fn RegSetValueExW(
    _ctx: &mut Context,
    _hKey: HKEY,
    _lpValueName: u32, /* WSTR */
    _Reserved: u32,
    _dwType: u32, /* REG_VALUE_TYPE */
    _lpData: u32,
    _cbData: u32,
) -> u32 /* WIN32_ERROR */ {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn GetUserNameW(
    ctx: &mut Context,
    lpBuffer: crate::Ptr<u16>,
    pcbBuffer: crate::Ptr<u32>,
) -> bool {
    let name: Vec<u16> = "user".encode_utf16().collect();
    let size = ctx.memory.read::<u32>(pcbBuffer.addr);
    ctx.memory
        .write::<u32>(pcbBuffer.addr, name.len() as u32 + 1);
    if size < name.len() as u32 + 1 {
        return false;
    }
    for (i, u) in name.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u16>(lpBuffer.addr + 2 * i as u32, *u);
    }
    true
}

// ---- CryptoAPI: no cryptographic provider. Programs then use their own fallbacks (e.g.
// ioquake3's Sys_RandomBytes reports failure and seeds from the time).

#[win32_derive::dllexport]
pub fn CryptAcquireContextA(
    _ctx: &mut Context,
    _phProv: u32,
    _szContainer: u32,
    _szProvider: u32,
    _dwProvType: u32,
    _dwFlags: u32,
) -> bool {
    false
}
#[win32_derive::dllexport]
pub fn CryptReleaseContext(_ctx: &mut Context, _hProv: u32, _dwFlags: u32) -> bool {
    true
}
#[win32_derive::dllexport]
pub fn CryptGenRandom(_ctx: &mut Context, _hProv: u32, _dwLen: u32, _pbBuffer: u32) -> bool {
    false
}
#[win32_derive::dllexport]
pub fn CryptCreateHash(
    _ctx: &mut Context,
    _hProv: u32,
    _Algid: u32,
    _hKey: u32,
    _dwFlags: u32,
    _phHash: u32,
) -> bool {
    false
}
#[win32_derive::dllexport]
pub fn CryptHashData(
    _ctx: &mut Context,
    _hHash: u32,
    _pbData: u32,
    _dwDataLen: u32,
    _dwFlags: u32,
) -> bool {
    false
}
#[win32_derive::dllexport]
pub fn CryptGetHashParam(
    _ctx: &mut Context,
    _hHash: u32,
    _dwParam: u32,
    _pbData: u32,
    _pdwDataLen: u32,
    _dwFlags: u32,
) -> bool {
    false
}
#[win32_derive::dllexport]
pub fn CryptDestroyHash(_ctx: &mut Context, _hHash: u32) -> bool {
    true
}

/// There is no registry: no key exists.
#[win32_derive::dllexport]
pub fn RegOpenKeyExW(
    _ctx: &mut Context,
    _hKey: HKEY,
    _lpSubKey: u32, /* WSTR */
    _ulOptions: u32,
    _samDesired: u32, /* REG_SAM_FLAGS */
    _phkResult: u32,
) -> u32 /* WIN32_ERROR */ {
    ERROR_FILE_NOT_FOUND
}
