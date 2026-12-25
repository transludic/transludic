//! Tests for _get_heap_handle, __pxcptinfoptrs, _creat, and _telli64 (A1-33).

use super::heap::_get_heap_handle;
use super::startup::{__pxcptinfoptrs, raise, signal};
use super::stdio::{_close, _creat, _telli64, _write};
use crate::test_util::{CALLBACK_0, ON_CALLBACK, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

#[test]
fn crt_heap_handle_xcptinfoptrs_creat_and_telli64() {
    in_own_process(
        concat!(
            module_path!(),
            "::crt_heap_handle_xcptinfoptrs_creat_and_telli64"
        ),
        || {
            let dir = std::env::temp_dir().join(format!("winapi-crtmisc-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let mut ctx = super::tests::ctx();

            // _get_heap_handle returns a distinct non-NULL heap handle != GetProcessHeap().
            let h = _get_heap_handle(&mut ctx);
            assert_ne!(h, 0);
            assert_ne!(h, crate::kernel32::GetProcessHeap(&mut ctx));
            assert_eq!(_get_heap_handle(&mut ctx), h);

            // __pxcptinfoptrs: starts NULL, cleared during raised SIGSEGV, preserved during SIGABRT.
            let p = __pxcptinfoptrs(&mut ctx);
            assert_ne!(p, 0);
            assert_eq!(ctx.memory.read::<u32>(p), 0);
            ctx.memory.write::<u32>(p, 0xdead_beef);

            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(u32, u32)>::new()));
            let s = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
                    let xp = __pxcptinfoptrs(ctx);
                    let val = ctx.memory.read::<u32>(xp);
                    s.borrow_mut().push((args[0], val));
                }))
            });
            signal(&mut ctx, 11 /* SIGSEGV */, CALLBACK_0);
            assert_eq!(raise(&mut ctx, 11), 0);
            assert_eq!(ctx.memory.read::<u32>(p), 0xdead_beef);

            signal(&mut ctx, 22 /* SIGABRT */, CALLBACK_0);
            assert_eq!(raise(&mut ctx, 22), 0);
            assert_eq!(ctx.memory.read::<u32>(p), 0xdead_beef);
            assert_eq!(*seen.borrow(), vec![(11, 0), (22, 0xdead_beef)]);
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);

            // _creat + _write + _telli64
            let path = 0x2000;
            let data = 0x2100;
            put_a(&mut ctx, path, "creat.tst");
            put_a(&mut ctx, data, "hello!");
            let fd = _creat(&mut ctx, path, 0x180);
            assert!(fd >= 0);
            assert_eq!(_write(&mut ctx, fd, data, 6), 6);
            assert_eq!(_telli64(&mut ctx, fd), 6);
            assert_eq!(_close(&mut ctx, fd), 0);
            assert_eq!(_telli64(&mut ctx, fd), -1);
        },
    );
}
