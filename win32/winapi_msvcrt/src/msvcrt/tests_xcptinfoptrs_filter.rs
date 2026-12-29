// Wine: dlls/msvcrt/except.c msvcrt_exception_filter, __pxcptinfoptrs
use super::_XcptFilter;
use super::startup::{__pxcptinfoptrs, signal};
use crate::test_util::{CALLBACK_C, ON_CALLBACK, in_own_process};

/// C9: exception_filter must store `ptrs` in Tls::XCPTINFO around SIGSEGV/SIGFPE/SIGILL
/// signal handlers and restore the previous value afterward.
#[test]
fn xcpt_filter_sets_and_restores_pxcptinfoptrs() {
    in_own_process(
        concat!(
            module_path!(),
            "::xcpt_filter_sets_and_restores_pxcptinfoptrs"
        ),
        || {
            let mut ctx = super::tests::ctx();
            let slot = __pxcptinfoptrs(&mut ctx);
            assert_ne!(slot, 0);
            ctx.memory.write::<u32>(slot, 0x1111_2222);

            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(u32, u32)>::new()));
            let s = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
                    let xp = __pxcptinfoptrs(ctx);
                    let val = ctx.memory.read::<u32>(xp);
                    s.borrow_mut().push((args[0], val));
                }))
            });

            // Build EXCEPTION_POINTERS at 0x2000 pointing to EXCEPTION_RECORD at 0x2010.
            let ptrs = 0x2000u32;
            let rec = 0x2010u32;
            ctx.memory.write::<u32>(ptrs, rec);

            // SIGSEGV (EXCEPTION_ACCESS_VIOLATION = 0xc000_0005)
            ctx.memory.write::<u32>(rec, 0xc000_0005);
            signal(&mut ctx, 11, CALLBACK_C);
            assert_eq!(_XcptFilter(&mut ctx, 0xc000_0005, ptrs), -1);
            assert_eq!(ctx.memory.read::<u32>(slot), 0x1111_2222);

            // SIGFPE (EXCEPTION_FLT_DIVIDE_BY_ZERO = 0xc000_008e)
            ctx.memory.write::<u32>(rec, 0xc000_008e);
            signal(&mut ctx, 8, CALLBACK_C);
            assert_eq!(_XcptFilter(&mut ctx, 0xc000_008e, ptrs), -1);
            assert_eq!(ctx.memory.read::<u32>(slot), 0x1111_2222);

            // SIGILL (EXCEPTION_ILLEGAL_INSTRUCTION = 0xc000_001d)
            ctx.memory.write::<u32>(rec, 0xc000_001d);
            signal(&mut ctx, 4, CALLBACK_C);
            assert_eq!(_XcptFilter(&mut ctx, 0xc000_001d, ptrs), -1);
            assert_eq!(ctx.memory.read::<u32>(slot), 0x1111_2222);

            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            assert_eq!(
                *seen.borrow(),
                vec![(11, ptrs), (8, ptrs), (4, ptrs)],
                "__pxcptinfoptrs must hold ptrs during SIGSEGV, SIGFPE, and SIGILL handlers"
            );
        },
    );
}
