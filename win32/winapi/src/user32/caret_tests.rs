//! GetCaretBlinkTime/SetCaretBlinkTime. The expected values come from Microsoft's documented
//! default (CursorBlinkRate "530") and from Wine's implementation (dlls/win32u/input.c
//! NtUserSetCaretBlinkTime returns TRUE and stores the value as given, INFINITE included), never
//! from this implementation's own output. The test runs in a process of its own because the blink
//! time is the process's.

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

#[test]
fn caret_blink_time() {
    in_own_process(concat!(module_path!(), "::caret_blink_time"), || {
        let mut ctx = context_of(0x1000);
        let ctx = &mut ctx;
        assert_eq!(GetCaretBlinkTime(ctx), 530);
        assert!(SetCaretBlinkTime(ctx, 250));
        assert_eq!(GetCaretBlinkTime(ctx), 250);
        assert!(SetCaretBlinkTime(ctx, 0xffff_ffff));
        assert_eq!(GetCaretBlinkTime(ctx), 0xffff_ffff);
        assert!(SetCaretBlinkTime(ctx, 0));
        assert_eq!(GetCaretBlinkTime(ctx), 0);
    });
}
