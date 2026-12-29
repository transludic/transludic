//! VirtualProtect past the end of an allocation of 0x3000 bytes, both widths. Recorded from
//! Wine (the second review of ticket 3594): error 87 at sizes 0x3001, 0x4000 and 0x100000, the
//! pages keep their protection; 487 is for pages reserved and not committed.

use super::*;
use crate::Ptr;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

const UNTOUCHED: u32 = 0xdead_beef;
const OUT: u32 = 0x4000;
const BUF: u32 = 0x4100;
const PAST: [u32; 3] = [0x3001, 0x4000, 0x10_0000];

fn process() -> Context {
    const SIZE: usize = 0x80_0000;
    let ctx = context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    let mut m = crate::kernel32::mappings();
    m.set_limit(SIZE);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
    drop(m);
    ctx
}

#[test]
fn past_the_end() {
    in_own_process(concat!(module_path!(), "::past_the_end"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let p = VirtualAlloc(ctx, Ptr::new(0), 0x3000, 0x3000, 4);
        let reserved = VirtualAlloc(ctx, Ptr::new(0), 0x3000, 0x2000, 4);
        assert!(p != 0 && reserved != 0);
        for size in PAST {
            SetLastError(ctx, UNTOUCHED);
            assert!(!VirtualProtect(ctx, p, size, 2, OUT), "{size:#x}");
            assert_eq!(GetLastError(ctx), 87, "{size:#x}");
            assert_eq!(VirtualQuery(ctx, p, BUF, 28), 28);
            // RegionSize, Protect
            assert_eq!(ctx.memory.read::<u32>(BUF + 12), 0x3000);
            assert_eq!(ctx.memory.read::<u32>(BUF + 20), 4);
        }
        SetLastError(ctx, UNTOUCHED);
        assert!(!VirtualProtect(ctx, reserved, 0x1000, 2, OUT));
        assert_eq!(GetLastError(ctx), 487);
    });
}

#[cfg(feature = "x64")]
#[test]
fn past_the_end_x64() {
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::past_the_end_x64"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let p = VirtualAlloc(ctx, Ptr::new(0), 0x3000, 0x3000, 4);
        assert_ne!(p, 0);
        for size in PAST {
            SetLastError(ctx, UNTOUCHED);
            let args = [u64::from(p), u64::from(size), 2, u64::from(OUT)];
            let made = call_win64(ctx, VirtualProtect_win64, &args);
            assert_eq!(made as u32, 0, "{size:#x}");
            assert_eq!(GetLastError(ctx), 87, "{size:#x}");
        }
        assert_eq!(crate::kernel32::vprot::query(p).map(|i| i.protect), Some(4));
    });
}
