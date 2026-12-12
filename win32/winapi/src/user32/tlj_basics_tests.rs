//! Small user32 calls on The Longest Journey's list (coverage/tlj-first-worklist.md). The expected
//! values come from Microsoft's documentation and from Wine (implementation and
//! dlls/user32/tests, cited per check), never from this implementation's own output. The test
//! runs in a process of its own because the message queue and LockWindowUpdate's lock are the
//! process's.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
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

        // GetMenuCheckMarkDimensions: MAKELONG(SM_CXMENUCHECK, SM_CYMENUCHECK), 13x13 at 96 DPI
        // (Windows 2000's default metrics; Wine dlls/user32/menu.c).
        assert_eq!(GetMenuCheckMarkDimensions(ctx), 0x000d_000d);

        // LockWindowUpdate (Wine dlls/win32u/dce.c NtUserLockWindowUpdate): one window at a time;
        // NULL unlocks; a handle that isn't a window takes the lock too (Wine doesn't check it).
        // (At 0x1_3000: a class name below 0x10000 is an atom, and atom 0x3000 isn't a class.)
        let class = put(ctx, 0x1_3000, b"static\0");
        let mk = |ctx: &mut Context| {
            CreateWindowExA(
                ctx,
                0,
                Ptr::new(class),
                Ptr::new(0),
                0x8000_0000,
                0,
                0,
                CW::from_abi(10),
                CW::from_abi(10),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            )
        };
        let (a, b) = (mk(ctx), mk(ctx));
        assert!(!a.is_null() && !b.is_null());
        assert!(LockWindowUpdate(ctx, HWND::from_raw(0x1234)));
        assert!(!LockWindowUpdate(ctx, a));
        assert!(LockWindowUpdate(ctx, HWND::null()));
        assert!(LockWindowUpdate(ctx, a));
        assert!(!LockWindowUpdate(ctx, b));
        assert!(LockWindowUpdate(ctx, HWND::null()));
        assert!(LockWindowUpdate(ctx, b));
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
        for (s, d, ok) in [
            (0, 0, false),
            (src, 0, false),
            (0, dst, false),
            (src, dst, true),
        ] {
            put(ctx, dst, &[0; 16]);
            assert_eq!(CharToOemA(ctx, s, d), ok);
            assert_eq!(
                get(ctx, dst, 12),
                if ok { hello.to_vec() } else { vec![0; 12] }
            );
            put(ctx, dst, &[0; 16]);
            assert_eq!(CharToOemBuffA(ctx, s, d, 12), ok);
            assert_eq!(
                get(ctx, dst, 12),
                if ok { hello.to_vec() } else { vec![0; 12] }
            );
            put(ctx, dst, &[0; 16]);
            assert_eq!(OemToCharA(ctx, s, d), ok);
            assert_eq!(
                get(ctx, dst, 12),
                if ok { hello.to_vec() } else { vec![0; 12] }
            );
            put(ctx, dst, &[0; 16]);
            assert_eq!(OemToCharBuffA(ctx, s, d, 12), ok);
            assert_eq!(
                get(ctx, dst, 12),
                if ok { hello.to_vec() } else { vec![0; 12] }
            );
        }
        put(ctx, src, &[0xe9, 0xc7, b'a', 0]);
        assert!(CharToOemA(ctx, src, dst));
        assert_eq!(get(ctx, dst, 4), [0x82, 0x80, b'a', 0]);
        put(ctx, src, &[0x82, 0x80, b'a', 0]);
        assert!(OemToCharA(ctx, src, dst));
        assert_eq!(get(ctx, dst, 4), [0xe9, 0xc7, b'a', 0]);

        // Best fit (WideCharToMultiByte with Wine's nls/c_437.nls and c_1252.nls tables): ANSI
        // À, the smart quote, the en dash, ©, § -> OEM 'A', '"', '-', 'c', 0x15; OEM box drawing
        // ┌ ─ │, α, ∞ -> ANSI '+', '-', ¦, 'a', '8'.
        put(ctx, src, &[0xc0, 0x93, 0x96, 0xa9, 0xa7, 0]);
        assert!(CharToOemA(ctx, src, dst));
        assert_eq!(get(ctx, dst, 6), [b'A', b'"', b'-', b'c', 0x15, 0]);
        put(ctx, src, &[0xda, 0xc4, 0xb3, 0xe0, 0xec, 0]);
        assert!(OemToCharBuffA(ctx, src, dst, 6));
        assert_eq!(get(ctx, dst, 6), [b'+', b'-', 0xa6, b'a', b'8', 0]);

        // An unreadable source or unwritable destination: FALSE, ERROR_NOACCESS
        // (guest::bad_pointer; Windows faults), nothing written.
        put(ctx, dst, &[0x5a; 8]);
        crate::kernel32::set_last_error(0);
        assert!(!CharToOemBuffA(ctx, 0x1f_fff0, dst, 0x100));
        assert_eq!(crate::kernel32::last_error(), 998);
        assert_eq!(get(ctx, dst, 8), [0x5a; 8], "dst unchanged");
        crate::kernel32::set_last_error(0);
        assert!(!OemToCharBuffA(ctx, 0x1f_fff0, dst, 0x100));
        assert_eq!(crate::kernel32::last_error(), 998);
        assert_eq!(get(ctx, dst, 8), [0x5a; 8], "dst unchanged");
        put(ctx, src, &[0xc0, 0]);
        crate::kernel32::set_last_error(0);
        assert!(
            !CharToOemBuffA(ctx, src, 0xffff_fff0, 2),
            "unwritable destination"
        );
        assert_eq!(crate::kernel32::last_error(), 998);
        crate::kernel32::set_last_error(0);
        assert!(!OemToCharA(ctx, src, 0xffff_fff0), "unwritable destination");
        assert_eq!(crate::kernel32::last_error(), 998);

        // In place: Microsoft's CharToOemA/CharToOemBuffA/OemToCharA/OemToCharBuffA docs: as ANSI
        // functions the string can be translated in place, lpszDst the same address as lpszSrc.
        put(ctx, src, &[0xc0, 0xa9, b'x', 0]);
        assert!(CharToOemA(ctx, src, src));
        assert_eq!(get(ctx, src, 4), [b'A', b'c', b'x', 0]);
        put(ctx, src, &[0xe0, 0xec, 0]);
        assert!(OemToCharBuffA(ctx, src, src, 2));
        assert_eq!(get(ctx, src, 3), [b'a', b'8', 0]);
    });
}
