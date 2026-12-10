//! Small user32 calls on The Longest Journey's list (coverage/tlj-first-worklist.md). The expected
//! values come from Microsoft's documentation and from Wine (implementation and
//! dlls/user32/tests, cited per check), never from this implementation's own output. The test
//! runs in a process of its own because the message queue and LockWindowUpdate's lock are the
//! process's.

use runtime::Context;

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn put(ctx: &mut Context, at: u32, bytes: &[u8]) -> u32 {
    for (i, &b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(at + i as u32, b);
    }
    at
}

fn get(ctx: &Context, at: u32, len: u32) -> Vec<u8> {
    (0..len).map(|i| ctx.memory.read::<u8>(at + i)).collect()
}

#[test]
fn tlj_basics() {
    in_own_process(concat!(module_path!(), "::tlj_basics"), || {
        let mut ctx = context();
        let ctx = &mut ctx;

        // LoadIcon(NULL, IDI_APPLICATION): a system icon, non-NULL (Microsoft's LoadIcon docs;
        // Wine dlls/user32/tests/cursoricon.c test_LoadImage loads IDI_APPLICATION).
        assert_ne!(LoadIconA(ctx, 0, Ptr::new(32512)), 0);

        // MessageBeep: TRUE (Wine dlls/win32u/sysparams.c NtUserMessageBeep returns TRUE).
        assert!(MessageBeep(ctx, 0));
        assert!(MessageBeep(ctx, 0xffff_ffff));

        // GetDoubleClickTime: 500 ms, Windows's default (DoubleClickSpeed "500"; Wine's default too).
        assert_eq!(GetDoubleClickTime(ctx), 500);

        // GetMenuCheckMarkDimensions: MAKELONG(SM_CXMENUCHECK, SM_CYMENUCHECK)
        // (Wine dlls/user32/menu.c).
        let (cx, cy) = (GetSystemMetrics(ctx, 71) as u32, GetSystemMetrics(ctx, 72) as u32);
        assert_eq!(GetMenuCheckMarkDimensions(ctx), (cy << 16) | cx);

        // LockWindowUpdate (Wine dlls/win32u/dce.c): one window at a time; NULL unlocks.
        assert!(LockWindowUpdate(ctx, HWND::from_raw(0x1234)));
        assert!(!LockWindowUpdate(ctx, HWND::from_raw(0x5678)));
        assert!(LockWindowUpdate(ctx, HWND::null()));
        assert!(LockWindowUpdate(ctx, HWND::from_raw(0x5678)));
        assert!(LockWindowUpdate(ctx, HWND::null()));

        // WaitMessage: TRUE at once when a message is queued (Microsoft's WaitMessage docs).
        let tid = crate::kernel32::GetCurrentThreadId(ctx);
        assert!(PostThreadMessageA(ctx, tid, 0x400, 0, 0));
        assert!(WaitMessage(ctx));

        // CharToOemA/OemToCharA and the Buff forms: dlls/user32/tests/text.c
        // test_CharToOem_OemToChar (NULL source or destination: FALSE, nothing written;
        // "Hello World" unchanged), and code page 437's table (ANSI 0xe9 'é' is OEM 0x82, ANSI
        // 0xc7 'Ç' is OEM 0x80).
        let (src, dst) = (0x1000, 0x2000);
        let hello = b"Hello World\0";
        put(ctx, src, hello);
        for (s, d, ok) in [(0, 0, false), (src, 0, false), (0, dst, false), (src, dst, true)] {
            put(ctx, dst, &[0; 16]);
            assert_eq!(CharToOemA(ctx, s, d), ok);
            assert_eq!(get(ctx, dst, 12), if ok { hello.to_vec() } else { vec![0; 12] });
            put(ctx, dst, &[0; 16]);
            assert_eq!(CharToOemBuffA(ctx, s, d, 12), ok);
            assert_eq!(get(ctx, dst, 12), if ok { hello.to_vec() } else { vec![0; 12] });
            put(ctx, dst, &[0; 16]);
            assert_eq!(OemToCharA(ctx, s, d), ok);
            assert_eq!(get(ctx, dst, 12), if ok { hello.to_vec() } else { vec![0; 12] });
            put(ctx, dst, &[0; 16]);
            assert_eq!(OemToCharBuffA(ctx, s, d, 12), ok);
            assert_eq!(get(ctx, dst, 12), if ok { hello.to_vec() } else { vec![0; 12] });
        }
        put(ctx, src, &[0xe9, 0xc7, b'a', 0]);
        assert!(CharToOemA(ctx, src, dst));
        assert_eq!(get(ctx, dst, 4), [0x82, 0x80, b'a', 0]);
        put(ctx, src, &[0x82, 0x80, b'a', 0]);
        assert!(OemToCharA(ctx, src, dst));
        assert_eq!(get(ctx, dst, 4), [0xe9, 0xc7, b'a', 0]);
    });
}
