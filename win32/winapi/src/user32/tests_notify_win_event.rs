//! NotifyWinEvent (Microsoft's "NotifyWinEvent function"): no result; it calls the hooks of
//! SetWinEventHook, which winapi doesn't have, so the call changes nothing and only says so.

use super::*;
use crate::test_util::{context, in_own_process};

const EVENT_OBJECT_FOCUS: u32 = 0x8005;
const OBJID_CLIENT: i32 = -4;

#[test]
fn nothing_to_deliver() {
    in_own_process(concat!(module_path!(), "::nothing_to_deliver"), || {
        assert_eq!(NotifyWinEvent_POPS, 16);
        let mut ctx = context();
        crate::kernel32::set_last_error(0xdead_beef);
        NotifyWinEvent(
            &mut ctx,
            EVENT_OBJECT_FOCUS,
            HWND::from_raw(0x1234),
            OBJID_CLIENT,
            0,
        );
        assert_eq!(crate::kernel32::last_error(), 0xdead_beef);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|s| s.0 == "differs" && s.2.starts_with("NotifyWinEvent:")),
            "never silent"
        );
    });
}

#[cfg(feature = "x64")]
mod called_x64 {
    use super::*;
    use crate::test_util::call_win64;

    #[test]
    fn four_arguments_in_registers() {
        let mut ctx = context();
        let object = OBJID_CLIENT as i64 as u64;
        let args = [u64::from(EVENT_OBJECT_FOCUS), 0x1234, object, 0];
        call_win64(&mut ctx, NotifyWinEvent_win64, &args);
    }
}
