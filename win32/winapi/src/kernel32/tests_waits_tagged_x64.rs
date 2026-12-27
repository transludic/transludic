//! The waits of issue 3503 from 64-bit code: a handle array's entries are 8 bytes there (Wine's
//! include/ntdef.h and winnt.h: HANDLE is a pointer), pseudo-handles are sign-extended.
//! Expected values as tests_waits_tagged.rs (Wine's dlls/kernel32/tests/sync.c
//! test_WaitForSingleObject and test_WaitForMultipleObjects).

use super::*;
use crate::HANDLE;
use crate::Ptr;
use crate::ntdll::{NtWaitForMultipleObjects_win64, NtWaitForSingleObject_win64};
use crate::test_util::{call_win64, context_of, in_own_process};
use runtime::Context;

const ARRAY: u32 = 0x3100;
const TIMEOUT: u32 = 0x3000;
const WAIT_FAILED: u32 = 0xffff_ffff;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const INVALID: u64 = 0xdead_bee0;

fn put(ctx: &mut Context, handles: &[u64]) {
    for (i, &h) in (0u32..).zip(handles) {
        ctx.memory
            .write::<u64>(ARRAY.wrapping_add(i.wrapping_mul(8)), h);
    }
}

fn multiple(ctx: &mut Context, handles: &[u64], all: bool) -> u32 {
    put(ctx, handles);
    let args = [handles.len() as u64, ARRAY as u64, all as u64, 0];
    call_win64(ctx, WaitForMultipleObjects_win64, &args) as u32
}

#[test]
fn waits_from_64_bit_code() {
    in_own_process(concat!(module_path!(), "::waits_from_64_bit_code"), || {
        let mut ctx = context_of(0x2_0000);
        init_state(0x40_0000, 0..0);
        let mut event = |set| {
            let h = CreateEventA(&mut ctx, Ptr::new(0), false, set, Ptr::new(0));
            u64::from(h.to_raw())
        };
        let (a, b) = (event(false), event(true));
        // The second entry is the second handle.
        assert_eq!(multiple(&mut ctx, &[a, b], false), 1);
        assert!(SetEvent(&mut ctx, HANDLE::from_raw(b as u32)));
        // A bad one behind a signalled one takes nothing.
        set_last_error(0xdead_beef);
        assert_eq!(multiple(&mut ctx, &[b | 1, INVALID], false), WAIT_FAILED);
        assert_eq!(last_error(), 6);
        let args = [b | 3, 0];
        let r = call_win64(&mut ctx, WaitForSingleObject_win64, &args);
        assert_eq!(r as u32, 0);
        // GetCurrentProcess(), sign-extended.
        let r = call_win64(&mut ctx, WaitForSingleObject_win64, &[u64::MAX, 0]);
        assert_eq!(r as u32, 0x102);

        ctx.memory.write::<u64>(TIMEOUT, 0);
        let args = [u64::MAX - 1, 0, TIMEOUT as u64];
        let r = call_win64(&mut ctx, NtWaitForSingleObject_win64, &args);
        assert_eq!(r as u32, 0x102);
        let args = [INVALID, 0, TIMEOUT as u64];
        let r = call_win64(&mut ctx, NtWaitForSingleObject_win64, &args);
        assert_eq!(r as u32, STATUS_INVALID_HANDLE);
        assert!(SetEvent(&mut ctx, HANDLE::from_raw(b as u32)));
        put(&mut ctx, &[a, b]);
        let args = [2, ARRAY as u64, 1, 0, TIMEOUT as u64];
        let r = call_win64(&mut ctx, NtWaitForMultipleObjects_win64, &args);
        assert_eq!(r as u32, 1);
    });
}
