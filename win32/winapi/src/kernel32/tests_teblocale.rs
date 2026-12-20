//! A thread's TEB CurrentLocale is set when the thread is made (k32cp review follow-up): on
//! Windows a new thread's TEB already holds the default thread locale, so CP_THREAD_ACP and
//! programs reading fs:[0xc4] see it before any GetThreadLocale. Expected value: the user default
//! LCID (0x409 here, locale::LCID_DEFAULT), what Wine's GetThreadLocale fills in lazily
//! (dlls/kernelbase/thread.c GetThreadLocale).

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn a_new_thread_teb_has_its_locale() {
    in_own_process(
        concat!(module_path!(), "::a_new_thread_teb_has_its_locale"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x100_0000);
            init_state(0x100_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x100_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            lock().init_thread(&mut ctx, 0);
            let teb = ctx.cpu.regs.fs_base;
            assert_ne!(teb, 0);
            assert_eq!(
                ctx.memory.read::<u32>(teb + 0xc4),
                super::locale::LCID_DEFAULT
            );
        },
    );
}
