//! The PEB's ProcessParameters->ConsoleHandle follows the process's console (console_inherit.rs
//! set_peb_console): NULL without one, non-NULL from AllocConsole (and in a child that starts
//! with its parent's), NULL again after FreeConsole. Expected values from Wine's
//! dlls/kernel32/tests/console.c 4585 (ConsoleHandle != NULL with a console) and 4643
//! (ConsoleHandle == NULL after FreeConsole); Wine: dlls/kernelbase/console.c alloc_console,
//! FreeConsole.

use super::*;
use crate::test_util::{context_with, in_own_process};

#[test]
fn peb_console_handle_follows_the_console() {
    in_own_process(
        concat!(module_path!(), "::peb_console_handle_follows_the_console"),
        || {
            // The process's TEB, PEB and ProcessParameters (as tests_console_fixes').
            let mut ctx = context_with(0x800_0000);
            init_state(0, 0..0);
            mappings().alloc("test: page 0".into(), 0x1000);
            lock().init_process(&mut ctx);
            let at = super::process::console_handle_addr(&ctx).expect("ProcessParameters");
            assert_eq!(ctx.memory.read::<u32>(at), 0, "no console");
            assert!(AllocConsole(&mut ctx));
            assert_ne!(ctx.memory.read::<u32>(at), 0, "4585");
            let v = super::console_inherit::for_child(0).expect("a console");
            assert!(FreeConsole(&mut ctx));
            assert_eq!(ctx.memory.read::<u32>(at), 0, "4643");
            // A child's console, from its parent's, is in its PEB too.
            assert!(super::console_inherit::seed(&mut ctx, &v));
            assert_ne!(ctx.memory.read::<u32>(at), 0);
            assert!(FreeConsole(&mut ctx));
            assert_eq!(ctx.memory.read::<u32>(at), 0);
        },
    );
}
