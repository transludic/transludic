//! DDEML (Dynamic Data Exchange): not available. Programs that use it to talk to companion
//! programs (e.g. Red Alert to Westwood Chat) see DdeInitialize fail and carry on without it.

use runtime::Context;

const DMLERR_SYS_ERROR: u32 = 0x400f;

#[win32_derive::dllexport(nolock)]
pub fn DdeInitializeA(
    ctx: &mut Context,
    pidInst: u32,
    _pfnCallback: u32,
    _afCmd: u32,
    _ulRes: u32,
) -> u32 {
    if pidInst != 0 {
        ctx.memory.write::<u32>(pidInst, 0);
    }
    // (Issue 1031: unlogged.)
    crate::faked::faked!("user32", "DdeInitialize: no DDE (DMLERR_SYS_ERROR)");
    DMLERR_SYS_ERROR
}

#[win32_derive::dllexport(nolock)]
pub fn DdeUninitialize(_ctx: &mut Context, _idInst: u32) -> bool {
    true
}

#[win32_derive::dllexport(nolock)]
pub fn DdeCreateStringHandleA(_ctx: &mut Context, _idInst: u32, _psz: u32, _iCodePage: i32) -> u32 {
    0
}

#[win32_derive::dllexport(nolock)]
pub fn DdeQueryStringA(
    _ctx: &mut Context,
    _idInst: u32,
    _hsz: u32,
    _psz: u32,
    _cchMax: u32,
    _iCodePage: i32,
) -> u32 {
    0
}

#[win32_derive::dllexport(nolock)]
pub fn DdeNameService(
    _ctx: &mut Context,
    _idInst: u32,
    _hsz1: u32,
    _hsz2: u32,
    _afCmd: u32,
) -> u32 {
    0
}

#[win32_derive::dllexport(nolock)]
pub fn DdeConnect(
    _ctx: &mut Context,
    _idInst: u32,
    _hszService: u32,
    _hszTopic: u32,
    _pCC: u32,
) -> u32 {
    0
}

#[win32_derive::dllexport(nolock)]
pub fn DdeDisconnect(_ctx: &mut Context, _hConv: u32) -> bool {
    false
}

#[win32_derive::dllexport(nolock)]
pub fn DdeClientTransaction(
    _ctx: &mut Context,
    _pData: u32,
    _cbData: u32,
    _hConv: u32,
    _hszItem: u32,
    _wFmt: u32,
    _wType: u32,
    _dwTimeout: u32,
    _pdwResult: u32,
) -> u32 {
    0
}

#[win32_derive::dllexport(nolock)]
pub fn DdeAccessData(_ctx: &mut Context, _hData: u32, _pcbDataSize: u32) -> u32 {
    0
}

#[win32_derive::dllexport(nolock)]
pub fn DdeUnaccessData(_ctx: &mut Context, _hData: u32) -> bool {
    false
}
