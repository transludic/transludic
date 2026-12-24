//! The input method manager. There are no input methods, but every window has an input
//! context, as under Wine (the thread's default one, until ImmAssociateContext gives it another
//! or none). Recorded under Wine 12 by deusex-web tools/wineprobe/misccov_small.c.

use runtime::Context;
use std::collections::HashMap;
use std::sync::Mutex;

/// The default input context every window starts with (Wine makes one per thread, in win32u;
/// the program's windows share it here). Its value is opaque to programs.
const DEFAULT_HIMC: u32 = 0x0001_0101;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

/// Windows whose context ImmAssociateContext changed: hwnd -> context (0: none).
static ASSOCIATED: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);

/// The window's input context, None (ERROR_INVALID_WINDOW_HANDLE set) if it isn't a window.
// provenance: wine-informed dlls/win32u/imm.c NtUserGetWindowInputContext
// Wine: dlls/win32u/imm.c NtUserGetWindowInputContext
fn window_context(ctx: &mut Context, hwnd: u32) -> Option<u32> {
    if !crate::user32::IsWindow(ctx, crate::HANDLE::from_raw(hwnd)) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return None;
    }
    let map = ASSOCIATED.lock().unwrap_or_else(|e| e.into_inner());
    Some(
        map.as_ref()
            .and_then(|m| m.get(&hwnd).copied())
            .unwrap_or(DEFAULT_HIMC),
    )
}

/// ImmAssociateContext: give the window `hIMC` (0: none) and return the context it had. A handle
/// that isn't a window, or a context that isn't one (the default or ImmCreateContext's), changes nothing and returns 0 (ERROR_INVALID_WINDOW_HANDLE,
/// ERROR_INVALID_HANDLE). Unreal detaches the IME from its viewport window this way.
// provenance: wine-informed dlls/imm32/imm.c ImmAssociateContext, dlls/win32u/imm.c NtUserAssociateInputContext
// Wine: dlls/imm32/imm.c ImmAssociateContext
#[win32_derive::dllexport]
pub fn ImmAssociateContext(ctx: &mut Context, hWnd: u32, hIMC: u32) -> u32 {
    let Some(old) = window_context(ctx, hWnd) else {
        return 0;
    };
    if hIMC != 0 && !is_context(hIMC) {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    let mut map = ASSOCIATED.lock().unwrap_or_else(|e| e.into_inner());
    map.get_or_insert_with(HashMap::new).insert(hWnd, hIMC);
    old
}

/// ImmGetContext: the window's input context (0 after ImmAssociateContext(hwnd, 0)); 0 with
/// ERROR_INVALID_WINDOW_HANDLE for a handle that isn't a window.
// provenance: wine-informed dlls/imm32/imm.c ImmGetContext
// Wine: dlls/imm32/imm.c ImmGetContext
#[win32_derive::dllexport]
pub fn ImmGetContext(ctx: &mut Context, hWnd: u32) -> u32 {
    window_context(ctx, hWnd).unwrap_or(0)
}

/// ImmReleaseContext: TRUE, whatever the window and context (nothing to release).
// provenance: wine-informed dlls/imm32/imm.c ImmReleaseContext
// Wine: dlls/imm32/imm.c ImmReleaseContext
#[win32_derive::dllexport]
pub fn ImmReleaseContext(_ctx: &mut Context, _hWnd: u32, _hIMC: u32) -> bool {
    true
}

static IME_DISABLED_ALL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static IME_DISABLED_THREADS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn disable_thread_ime(ctx: &Context, idThread: u32) -> bool {
    if idThread == u32::MAX {
        IME_DISABLED_ALL.store(true, std::sync::atomic::Ordering::Relaxed);
        return true;
    }
    if idThread == 0 || idThread == ctx.thread_id {
        let mut threads = IME_DISABLED_THREADS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !threads.contains(&ctx.thread_id) {
            threads.push(ctx.thread_id);
        }
        return true;
    }
    false
}

/// ImmDisableIME: disable IME for the current thread (`0` or current thread id) or all
/// threads in the process (`-1` / `u32::MAX`); another thread id fails and returns FALSE.
// provenance: wine-informed dlls/win32u/imm.c NtUserDisableThreadIme, dlls/imm32/imm32.spec
// Wine: dlls/win32u/imm.c NtUserDisableThreadIme
#[win32_derive::dllexport]
pub fn ImmDisableIME(ctx: &mut Context, idThread: u32) -> bool {
    disable_thread_ime(ctx, idThread)
}

/// ImmDisableIme: alias of ImmDisableIME (both forward to NtUserDisableThreadIme in Wine).
// provenance: wine-informed dlls/win32u/imm.c NtUserDisableThreadIme, dlls/imm32/imm32.spec
// Wine: dlls/win32u/imm.c NtUserDisableThreadIme
#[win32_derive::dllexport]
pub fn ImmDisableIme(ctx: &mut Context, idThread: u32) -> bool {
    disable_thread_ime(ctx, idThread)
}

/// Input contexts ImmCreateContext made (the default one is always there).
static CREATED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// Each context's INPUTCONTEXT in guest memory (allocated at its first ImmLockIMC).
static BLOCKS: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);

fn is_context(himc: u32) -> bool {
    himc == DEFAULT_HIMC
        || CREATED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&himc)
}

// INPUTCONTEXT (imm.h / immdev.h): 320 bytes.
const INPUTCONTEXT_SIZE: u32 = 320;
const IC_FOPEN: u32 = 4;
const IC_CONVERSION: u32 = 24;
const IC_SENTENCE: u32 = 28;
const IC_CAND_FORM: u32 = 152; // CANDIDATEFORM[4], 32 bytes each, dwIndex first
const IC_COMP_STR: u32 = 280;
const IC_CAND_INFO: u32 = 284;
const IC_GUIDE_LINE: u32 = 288;
const IC_MSG_BUF: u32 = 300;

fn put_u32(ctx: &mut Context, addr: u32, v: u32) -> bool {
    crate::guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes())
}

fn get_u32(ctx: &Context, addr: u32) -> Option<u32> {
    let b = crate::guest::bytes(&ctx.memory, addr, 4)?;
    Some(u32::from_le_bytes([
        *b.first()?,
        *b.get(1)?,
        *b.get(2)?,
        *b.get(3)?,
    ]))
}

/// A zeroed block of `size` bytes whose first DWORD is its size (ImmCreateIMCC's
/// COMPOSITIONSTRING, CANDIDATEINFO, GUIDELINE as Wine's input_context_init fills them).
fn imcc_with_size(ctx: &mut Context, size: u32) -> u32 {
    let gmem = crate::kernel32::GMEM::ZEROINIT | crate::kernel32::GMEM::MOVEABLE;
    let h = crate::kernel32::GlobalAlloc(ctx, gmem, size);
    if h != 0 && size >= 4 {
        // A moveable block: its memory is GlobalLock's, not the handle.
        let p = crate::kernel32::GlobalLock(ctx, h);
        put_u32(ctx, p, size);
        crate::kernel32::GlobalUnlock(ctx, h);
    }
    h
}

/// The context's INPUTCONTEXT, made at first use as Wine's input_context_init does: a message
/// buffer, an empty COMPOSITIONSTRING (96 bytes), CANDIDATEINFO (144) and GUIDELINE (28), and
/// each CANDIDATEFORM's dwIndex ~0. Closed, conversion and sentence modes 0.
// provenance: wine-informed dlls/imm32/imm.c input_context_init, create_input_context
fn context_block(ctx: &mut Context, himc: u32) -> Option<u32> {
    if !is_context(himc) {
        return None;
    }
    if let Some(&p) = BLOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&himc))
    {
        return Some(p);
    }
    let p = crate::kernel32::GlobalAlloc(ctx, crate::kernel32::GMEM::ZEROINIT, INPUTCONTEXT_SIZE);
    if p == 0 {
        return None;
    }
    let gmem = crate::kernel32::GMEM::ZEROINIT | crate::kernel32::GMEM::MOVEABLE;
    let msg_buf = crate::kernel32::GlobalAlloc(ctx, gmem, 0);
    let comp = imcc_with_size(ctx, 96);
    let cand = imcc_with_size(ctx, 144);
    let guide = imcc_with_size(ctx, 28);
    put_u32(ctx, p.wrapping_add(IC_MSG_BUF), msg_buf);
    put_u32(ctx, p.wrapping_add(IC_COMP_STR), comp);
    put_u32(ctx, p.wrapping_add(IC_CAND_INFO), cand);
    put_u32(ctx, p.wrapping_add(IC_GUIDE_LINE), guide);
    for i in 0u32..4 {
        put_u32(
            ctx,
            p.wrapping_add(IC_CAND_FORM)
                .wrapping_add(i.wrapping_mul(32)),
            !0,
        );
    }
    BLOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(himc, p);
    Some(p)
}

/// ImmCreateContext: a new input context. Wine: dlls/imm32/imm.c ImmCreateContext.
// provenance: wine-informed dlls/imm32/imm.c ImmCreateContext
#[win32_derive::dllexport]
pub fn ImmCreateContext(_ctx: &mut Context) -> u32 {
    let mut created = CREATED.lock().unwrap_or_else(|e| e.into_inner());
    let himc = created
        .iter()
        .max()
        .copied()
        .unwrap_or(DEFAULT_HIMC)
        .wrapping_add(4);
    created.push(himc);
    himc
}

/// ImmDestroyContext: FALSE for the default context or one that isn't a context, else TRUE.
/// Wine: dlls/imm32/imm.c ImmDestroyContext.
// provenance: wine-informed dlls/imm32/imm.c ImmDestroyContext
#[win32_derive::dllexport]
pub fn ImmDestroyContext(ctx: &mut Context, hIMC: u32) -> bool {
    let mut created = CREATED.lock().unwrap_or_else(|e| e.into_inner());
    let Some(i) = created.iter().position(|&h| h == hIMC) else {
        return false;
    };
    created.remove(i);
    drop(created);
    let block = BLOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|m| m.remove(&hIMC));
    // Wine: free_input_context_data frees the context's IMCC blocks, message buffer and
    // INPUTCONTEXT.
    if let Some(p) = block {
        for at in [IC_COMP_STR, IC_CAND_INFO, IC_GUIDE_LINE, IC_MSG_BUF] {
            if let Some(h) = get_u32(ctx, p.wrapping_add(at)).filter(|&h| h != 0) {
                crate::kernel32::GlobalFree(ctx, crate::Ptr::new(h));
            }
        }
        crate::kernel32::GlobalFree(ctx, crate::Ptr::new(p));
    }
    true
}

/// ImmLockIMC: the context's INPUTCONTEXT; NULL for a handle that isn't a context.
/// Wine: dlls/imm32/imm.c ImmLockIMC (get_imc_data; the lock count isn't kept here).
// provenance: wine-informed dlls/imm32/imm.c ImmLockIMC
#[win32_derive::dllexport]
pub fn ImmLockIMC(ctx: &mut Context, hIMC: u32) -> u32 {
    context_block(ctx, hIMC).unwrap_or(0)
}

/// ImmUnlockIMC: TRUE for a context, FALSE otherwise. Wine: dlls/imm32/imm.c ImmUnlockIMC.
// provenance: wine-informed dlls/imm32/imm.c ImmUnlockIMC
#[win32_derive::dllexport]
pub fn ImmUnlockIMC(_ctx: &mut Context, hIMC: u32) -> bool {
    is_context(hIMC)
}

/// ImmLockIMCC/ImmUnlockIMCC: GlobalLock/GlobalUnlock. Wine: dlls/imm32/imm.c.
// provenance: wine-informed dlls/imm32/imm.c ImmLockIMCC
#[win32_derive::dllexport]
pub fn ImmLockIMCC(ctx: &mut Context, imcc: u32) -> u32 {
    crate::kernel32::GlobalLock(ctx, imcc)
}

// provenance: wine-informed dlls/imm32/imm.c ImmUnlockIMCC
// Wine: dlls/imm32/imm.c ImmUnlockIMCC (GlobalUnlock)
#[win32_derive::dllexport]
pub fn ImmUnlockIMCC(ctx: &mut Context, imcc: u32) -> bool {
    crate::kernel32::GlobalUnlock(ctx, imcc)
}

/// ImmIsIME: whether the keyboard layout is an IME. The layout here is US English
/// (GetKeyboardLayout 0x04090409), which on Windows has none: FALSE (Microsoft's ImmIsIME docs).
/// Wine: dlls/imm32/imm.c ImmIsIME answers TRUE for any nonzero layout, because Wine gives every
/// layout its builtin IME; Microsoft's behaviour is followed here.
#[win32_derive::dllexport]
pub fn ImmIsIME(_ctx: &mut Context, _hKL: u32) -> bool {
    false
}

/// ImmGetDefaultIMEWnd: the thread's default IME window. Wine: dlls/imm32/imm.c
/// ImmGetDefaultIMEWnd (win32u creates an "IME" class window per thread). No IME windows are made
/// here: NULL, reported.
#[win32_derive::dllexport]
pub fn ImmGetDefaultIMEWnd(_ctx: &mut Context, _hWnd: u32) -> u32 {
    crate::faked::faked!("imm32", "ImmGetDefaultIMEWnd: no default IME window (NULL)");
    0
}

/// ImmGetOpenStatus: the context's fOpen (FALSE for a handle that isn't one). Wine:
/// dlls/imm32/imm.c ImmGetOpenStatus.
// provenance: wine-informed dlls/imm32/imm.c ImmGetOpenStatus
#[win32_derive::dllexport]
pub fn ImmGetOpenStatus(ctx: &mut Context, hIMC: u32) -> bool {
    context_block(ctx, hIMC)
        .and_then(|p| get_u32(ctx, p.wrapping_add(IC_FOPEN)))
        .is_some_and(|v| v != 0)
}

/// ImmSetOpenStatus: stores fOpen, TRUE; FALSE for a handle that isn't a context. Wine:
/// dlls/imm32/imm.c ImmSetOpenStatus, which also tells the IME and sends the context's window
/// WM_IME_NOTIFY (IMN_SETOPENSTATUS) on a change: there's no IME, and no window is tied to a
/// context here, reported.
// provenance: wine-informed dlls/imm32/imm.c ImmSetOpenStatus
#[win32_derive::dllexport]
pub fn ImmSetOpenStatus(ctx: &mut Context, hIMC: u32, fOpen: bool) -> bool {
    let Some(p) = context_block(ctx, hIMC) else {
        return false;
    };
    if get_u32(ctx, p.wrapping_add(IC_FOPEN)) != Some(fOpen as u32) {
        crate::faked::faked!(
            "imm32",
            "ImmSetOpenStatus: no WM_IME_NOTIFY(IMN_SETOPENSTATUS) sent"
        );
    }
    put_u32(ctx, p.wrapping_add(IC_FOPEN), fOpen as u32)
}

/// ImmGetConversionStatus: the context's conversion and sentence modes (either pointer may be
/// NULL), TRUE; FALSE for a handle that isn't a context. Wine: dlls/imm32/imm.c
/// ImmGetConversionStatus.
// provenance: wine-informed dlls/imm32/imm.c ImmGetConversionStatus
#[win32_derive::dllexport]
pub fn ImmGetConversionStatus(
    ctx: &mut Context,
    hIMC: u32,
    lpfdwConversion: u32,
    lpfdwSentence: u32,
) -> bool {
    let Some(p) = context_block(ctx, hIMC) else {
        return false;
    };
    let conversion = get_u32(ctx, p.wrapping_add(IC_CONVERSION)).unwrap_or(0);
    let sentence = get_u32(ctx, p.wrapping_add(IC_SENTENCE)).unwrap_or(0);
    (lpfdwConversion == 0 || put_u32(ctx, lpfdwConversion, conversion))
        && (lpfdwSentence == 0 || put_u32(ctx, lpfdwSentence, sentence))
}

/// ImmSetConversionStatus: stores both modes, TRUE; FALSE for a handle that isn't a context.
/// Wine: dlls/imm32/imm.c ImmSetConversionStatus (which also notifies the IME and the window, as
/// ImmSetOpenStatus: not here, reported).
// provenance: wine-informed dlls/imm32/imm.c ImmSetConversionStatus
#[win32_derive::dllexport]
pub fn ImmSetConversionStatus(
    ctx: &mut Context,
    hIMC: u32,
    fdwConversion: u32,
    fdwSentence: u32,
) -> bool {
    let Some(p) = context_block(ctx, hIMC) else {
        return false;
    };
    if get_u32(ctx, p.wrapping_add(IC_CONVERSION)) != Some(fdwConversion)
        || get_u32(ctx, p.wrapping_add(IC_SENTENCE)) != Some(fdwSentence)
    {
        crate::faked::faked!("imm32", "ImmSetConversionStatus: no WM_IME_NOTIFY sent");
    }
    put_u32(ctx, p.wrapping_add(IC_CONVERSION), fdwConversion)
        && put_u32(ctx, p.wrapping_add(IC_SENTENCE), fdwSentence)
}

/// ImmGetVirtualKey: the key the IME took (none was: 0) for the window's context;
/// VK_PROCESSKEY for a window without one. Wine: dlls/imm32/imm.c ImmGetVirtualKey (struct imc's
/// vkey starts 0, calloc).
// provenance: wine-informed dlls/imm32/imm.c ImmGetVirtualKey
#[win32_derive::dllexport]
pub fn ImmGetVirtualKey(ctx: &mut Context, hWnd: u32) -> u32 {
    const VK_PROCESSKEY: u32 = 0xe5;
    match window_context(ctx, hWnd) {
        Some(himc) if is_context(himc) => 0,
        _ => VK_PROCESSKEY,
    }
}

/// ImmGetCompositionStringA: 0, as there's no IME to have composed anything. Wine:
/// dlls/imm32/imm.c ImmGetCompositionStringT returns 0 when the context has no IME
/// (imc_select_ime) or isn't a context.
// provenance: wine-informed dlls/imm32/imm.c ImmGetCompositionStringT
#[win32_derive::dllexport]
pub fn ImmGetCompositionStringA(
    _ctx: &mut Context,
    _hIMC: u32,
    _dwIndex: u32,
    _lpBuf: u32,
    _dwBufLen: u32,
) -> i32 {
    0
}

/// ImmGetCandidateListA: 0, no candidates (a fresh CANDIDATEINFO has dwCount 0). Wine:
/// dlls/imm32/imm.c ImmGetCandidateListA.
// provenance: wine-informed dlls/imm32/imm.c ImmGetCandidateListA
#[win32_derive::dllexport]
pub fn ImmGetCandidateListA(
    _ctx: &mut Context,
    _hIMC: u32,
    _dwIndex: u32,
    _lpCandList: u32,
    _dwBufLen: u32,
) -> u32 {
    0
}

/// ImmSimulateHotKey: FALSE with ERROR_CALL_NOT_IMPLEMENTED, as Wine's stub (dlls/imm32/imm.c);
/// there are no IME hot keys here.
// provenance: wine-informed dlls/imm32/imm.c ImmSimulateHotKey
#[win32_derive::dllexport]
pub fn ImmSimulateHotKey(_ctx: &mut Context, _hWnd: u32, _dwHotKeyID: u32) -> bool {
    crate::faked::faked!("imm32", "ImmSimulateHotKey: no IME hot keys (FALSE)");
    crate::kernel32::set_last_error(120); // ERROR_CALL_NOT_IMPLEMENTED
    false
}

/// ImmDisableTextFrameService: TRUE (Microsoft's docs: nonzero on success). There is no Text
/// Services Framework here, so it is already off. Wine: dlls/imm32/imm.c
/// ImmDisableTextFrameService is a stub returning FALSE; Microsoft's behaviour is followed.
#[win32_derive::dllexport]
pub fn ImmDisableTextFrameService(_ctx: &mut Context, _idThread: u32) -> bool {
    true
}

// provenance-begin: wine-data/fact dlls/imm32/imm32.spec (export names, argument counts)
// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

/// ImmGetCandidateListW: 0, no candidates (as ImmGetCandidateListA). Wine: dlls/imm32/imm.c
/// ImmGetCandidateListW.
// provenance: wine-informed dlls/imm32/imm.c ImmGetCandidateListW
#[win32_derive::dllexport]
pub fn ImmGetCandidateListW(
    _ctx: &mut Context,
    _hIMC: u32,
    _dwIndex: u32,
    _lpCandList: u32,
    _dwBufLen: u32,
) -> u32 {
    0
}

/// ImmGetCompositionStringW: 0, nothing composed (as ImmGetCompositionStringA). Wine:
/// dlls/imm32/imm.c ImmGetCompositionStringT.
// provenance: wine-informed dlls/imm32/imm.c ImmGetCompositionStringT
#[win32_derive::dllexport]
pub fn ImmGetCompositionStringW(
    _ctx: &mut Context,
    _hIMC: u32,
    _dwIndex: u32,
    _lpBuf: u32,
    _dwBufLen: u32,
) -> i32 {
    0
}

/// ImmGetIMEFileNameA: 0, as the layout has no IME file (Wine: dlls/imm32/imm.c
/// ImmGetIMEFileNameW reads the layout's "Ime File" registry value; the US layout has none).
// provenance: wine-informed dlls/imm32/imm.c ImmGetIMEFileNameA, ImmGetIMEFileNameW
#[win32_derive::dllexport]
pub fn ImmGetIMEFileNameA(_ctx: &mut Context, _hKL: u32, _lpszFileName: u32, _uBufLen: u32) -> u32 {
    0
}

/// ImmNotifyIME: FALSE, there is no IME to notify; a NULL context also sets ERROR_SUCCESS.
/// Wine: dlls/imm32/imm.c ImmNotifyIME (imc_select_ime finds none: FALSE).
// provenance: wine-informed dlls/imm32/imm.c ImmNotifyIME
#[win32_derive::dllexport]
pub fn ImmNotifyIME(
    _ctx: &mut Context,
    hIMC: u32,
    _dwAction: u32,
    _dwIndex: u32,
    _dwValue: u32,
) -> bool {
    if hIMC == 0 {
        crate::kernel32::set_last_error(0);
    }
    false
}

#[win32_derive::dllexport]
pub fn ImmSetCandidateWindow(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmSetCandidateWindow", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn ImmSetCompositionStringW(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) -> u32 {
    crate::unimplemented_call!(
        "imm32!ImmSetCompositionStringW",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5
    )
}

#[win32_derive::dllexport]
pub fn ImmSetCompositionWindow(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmSetCompositionWindow", 0x0u32, a0, a1)
}
// provenance-end

#[cfg(test)]
#[path = "imm32_ime_tests.rs"]
mod ime_tests;

#[cfg(test)]
mod wine_tests {
    // Expected values: deusex-web tools/wineprobe/misccov_small.wine.txt (Wine 12, two top-level
    // windows on an X display).
    // provenance: clean tools/wineprobe/misccov_small.c (Wine 12 run outputs)
    use crate::test_util::{context, in_own_process};

    fn window(hwnd: u32) {
        let info = crate::user32::WndInfo {
            class: 0xc000,
            wndproc: 0x1234,
            unicode: false,
            style: 0,
            ex_style: 0,
            parent: 0,
            owner: 0,
            id: 0,
            hinstance: 0,
            userdata: 0,
            extra: vec![],
            rect: crate::RECT::default(),
            visible: false,
            style_hidden: false,
            tid: 0,
        };
        crate::user32::state()
            .windows
            .borrow_mut()
            .windows
            .insert(hwnd, info);
    }

    #[test]
    fn input_contexts_as_wine() {
        in_own_process(concat!(module_path!(), "::input_contexts_as_wine"), || {
            use super::{
                ImmAssociateContext as assoc, ImmGetContext as get, ImmReleaseContext as rel,
            };
            use crate::kernel32::{GetLastError as err, set_last_error};
            let mut ctx = context();
            let (w1, w2, bad) = (0x10014, 0x10018, 0xdead0);
            window(w1);
            window(w2);
            // "ImmGetContext(w1): nonzero 1 err 0xdeadbeef", "ImmGetContext(w2) same as w1 1".
            set_last_error(0xdeadbeef);
            let def = get(&mut ctx, w1);
            assert_ne!(def, 0);
            assert_eq!(err(&mut ctx), 0xdeadbeef);
            assert_eq!(get(&mut ctx, w2), def);
            // "ImmGetContext(NULL): 0 err 1400", "ImmGetContext(bad): 0 err 1400".
            for h in [0, bad] {
                set_last_error(0xdeadbeef);
                assert_eq!((get(&mut ctx, h), err(&mut ctx)), (0, 1400));
            }
            // "ImmReleaseContext(...): 1 err 0xdeadbeef" for (w1, def), (NULL, 0), (bad, 0x1234).
            set_last_error(0xdeadbeef);
            assert!(rel(&mut ctx, w1, def));
            assert!(rel(&mut ctx, 0, 0));
            assert!(rel(&mut ctx, bad, 0x1234));
            assert_eq!(err(&mut ctx), 0xdeadbeef);
            // "ImmAssociateContext(w1, 0): old is def 1 err 0xdeadbeef", then w1 has none, w2
            // keeps the default; "again: 0"; "(w1, def): 0"; "restored 1".
            set_last_error(0xdeadbeef);
            assert_eq!((assoc(&mut ctx, w1, 0), err(&mut ctx)), (def, 0xdeadbeef));
            assert_eq!(get(&mut ctx, w1), 0);
            assert_eq!(get(&mut ctx, w2), def);
            assert_eq!(assoc(&mut ctx, w1, 0), 0);
            assert_eq!(assoc(&mut ctx, w1, def), 0);
            assert_eq!(get(&mut ctx, w1), def);
            // "ImmAssociateContext(NULL, 0): 0 err 1400", "(bad, 0): 0 err 1400".
            for h in [0, bad] {
                set_last_error(0xdeadbeef);
                assert_eq!((assoc(&mut ctx, h, 0), err(&mut ctx)), (0, 1400));
            }
            // "ImmAssociateContext(w1, bogus himc): 0 is def 0 err 6", "after bogus: is def 1".
            set_last_error(0xdeadbeef);
            assert_eq!((assoc(&mut ctx, w1, 0x1234), err(&mut ctx)), (0, 6));
            assert_eq!(get(&mut ctx, w1), def);
            // "ImmGetContext(destroyed): 0 err 1400".
            crate::user32::state()
                .windows
                .borrow_mut()
                .windows
                .remove(&w1);
            set_last_error(0xdeadbeef);
            assert_eq!((get(&mut ctx, w1), err(&mut ctx)), (0, 1400));
        });
    }
}
