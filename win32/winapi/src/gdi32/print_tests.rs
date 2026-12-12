//! StartDocA, EndDoc, StartPage, EndPage, AbortDoc and SetAbortProc on a memory DC and on a handle that isn't a DC.
//! Expected values read from Wine 12's source (no Wine conformance test covers a non-printer
//! DC): dlls/gdi32/dc.c StartDocW/EndDoc/StartPage/EndPage (no DC attribute: SP_ERROR; no
//! print data: the NtGdi call), dlls/win32u/printdrv.c NtGdiStartDoc etc. (no DC: SP_ERROR)
//! and dlls/win32u/driver.c nulldrv_StartDoc 0, nulldrv_EndDoc 0, nulldrv_StartPage 1,
//! nulldrv_EndPage 0, nulldrv_AbortDoc 0 (the DIB driver has none of its own: dibdrv/dc.c's NULL entries).

use super::*;
use crate::gdi32;

#[test]
fn printing_calls_on_a_memory_dc() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::printing_calls_on_a_memory_dc"),
        || {
            let mut ctx = crate::test_util::context();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            assert!(!dc.is_null());
            ctx.memory.write::<[u32; 5]>(0x2000, [20, 0, 0, 0, 0]);
            assert_eq!(StartDocA(ctx, dc, 0x2000), 0);
            assert_eq!(StartDocA(ctx, dc, 0), 0);
            assert_eq!(StartPage(ctx, dc), 1);
            assert_eq!(EndPage(ctx, dc), 0);
            assert_eq!(EndDoc(ctx, dc), 0);
            assert!(SetAbortProc(ctx, dc, 0x401000));
            assert_eq!(StartDocA(ctx, dc, 0x2000), 0);
            assert_eq!(AbortDoc(ctx, dc), 0);
            assert!(gdi32::DeleteDC(ctx, dc));
            for h in [HDC::null(), dc] {
                assert_eq!(StartDocA(ctx, h, 0x2000), -1);
                assert_eq!(StartPage(ctx, h), -1);
                assert_eq!(EndPage(ctx, h), -1);
                assert_eq!(EndDoc(ctx, h), -1);
                assert_eq!(AbortDoc(ctx, h), -1);
                crate::kernel32::set_last_error(0xdeadbeef);
                assert!(!SetAbortProc(ctx, h, 0x401000));
                assert_eq!(crate::kernel32::GetLastError(ctx), 6);
            }
        },
    );
}
