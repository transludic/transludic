//! The input method manager. There are no input methods, but every window has an input
//! context, as under Wine: the thread's default one, until ImmAssociateContext gives it another
//! (or none). Recorded under Wine 12 by deusex-web tools/wineprobe/misccov_small.c.

use runtime::Context;
use std::collections::HashMap;
use std::sync::Mutex;

/// The default input context every window starts with (Wine: one per thread, made by win32u;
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
/// that isn't a window, or a context that isn't one (only the default exists: ImmCreateContext
/// isn't offered), changes nothing and returns 0 (ERROR_INVALID_WINDOW_HANDLE,
/// ERROR_INVALID_HANDLE). Unreal detaches the IME from its viewport window this way.
// provenance: wine-informed dlls/imm32/imm.c ImmAssociateContext, dlls/win32u/imm.c NtUserAssociateInputContext
// Wine: dlls/imm32/imm.c ImmAssociateContext
#[win32_derive::dllexport]
pub fn ImmAssociateContext(ctx: &mut Context, hWnd: u32, hIMC: u32) -> u32 {
    let Some(old) = window_context(ctx, hWnd) else {
        return 0;
    };
    if hIMC != 0 && hIMC != DEFAULT_HIMC {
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

// provenance-begin: wine-data/fact dlls/imm32/imm32.spec (export names, argument counts)
// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn ImmGetCandidateListW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmGetCandidateListW", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn ImmGetCompositionStringW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmGetCompositionStringW", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn ImmGetIMEFileNameA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmGetIMEFileNameA", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn ImmNotifyIME(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("imm32!ImmNotifyIME", 0x0u32, a0, a1, a2, a3)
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
            id: 0,
            hinstance: 0,
            userdata: 0,
            extra: vec![],
            rect: crate::RECT::default(),
            visible: false,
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
