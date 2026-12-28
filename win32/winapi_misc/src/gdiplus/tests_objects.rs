//! What gdip22.c doesn't reach: freed and foreign pointers, the program's own pixels, the layout
//! of a 64-bit caller's BitmapData, locks that don't write, and the two hooks.

use super::tests_replay::Probe;
use super::{INVALID_PARAMETER, OK, WRONG_STATE};
use crate::Uptr;
use crate::test_util::in_own_process;

const OUT: u32 = 0x40_0000;
const OUT2: u32 = 0x40_0010;
const NUM: u32 = 0x40_0030;
const BD: u32 = 0x40_0100;
const PIXELS: u32 = 0x40_2000;

const F24: u32 = 0x2_1808;
const ARGB: u32 = 0x26_200a;

/// The widths of caller this build has.
fn widths() -> &'static [bool] {
    if cfg!(feature = "x64") {
        &[false, true]
    } else {
        &[false]
    }
}

fn bitmap(p: &mut Probe, width: i32, height: i32) -> u64 {
    p.preset(OUT);
    assert_eq!(p.create(width, height, 0, ARGB, 0, OUT), OK);
    p.handle(OUT)
}

#[test]
fn freed_and_foreign_pointers_are_refused() {
    in_own_process(
        concat!(module_path!(), "::freed_and_foreign_pointers_are_refused"),
        || {
            for &wide in widths() {
                let mut p = Probe::new(wide);
                let image = bitmap(&mut p, 2, 2);
                p.preset(OUT2);
                assert_eq!(p.graphics_of(image, OUT2), OK);
                let graphics = p.handle(OUT2);
                // The wrong kind of object.
                assert_eq!(p.dispose(graphics), INVALID_PARAMETER);
                assert_eq!(p.delete_graphics(image), INVALID_PARAMETER);
                assert_eq!(p.draw(image, image, 0, 0), INVALID_PARAMETER);
                assert_eq!(p.draw(graphics, graphics, 0, 0), INVALID_PARAMETER);
                assert_eq!(p.interpolation(image, 5), INVALID_PARAMETER);
                // Numbers that are none of ours.
                for foreign in [0x1234, image + 1, u64::from(u32::MAX)] {
                    assert_eq!(p.width(foreign, NUM), INVALID_PARAMETER, "{foreign:#x}");
                    assert_eq!(p.dispose(foreign), INVALID_PARAMETER);
                    assert_eq!(p.lock(foreign, 0, 1, ARGB, BD), INVALID_PARAMETER);
                    assert_eq!(p.unlock(foreign, BD), INVALID_PARAMETER);
                }
                if wide {
                    assert_eq!(p.width(image | 1 << 32, NUM), INVALID_PARAMETER);
                    assert_eq!(p.create(1, 1, 0, ARGB, 0, 0), INVALID_PARAMETER);
                }
                // A graphics whose bitmap is gone draws nowhere.
                let other = bitmap(&mut p, 1, 1);
                assert_eq!(p.dispose(image), OK);
                assert_eq!(p.dispose(image), INVALID_PARAMETER);
                assert_eq!(p.width(image, NUM), INVALID_PARAMETER);
                assert_eq!(p.draw(graphics, other, 0, 0), INVALID_PARAMETER);
                assert_eq!(p.delete_graphics(graphics), OK);
                assert_eq!(p.delete_graphics(graphics), INVALID_PARAMETER);
                // A locked bitmap can be disposed of.
                assert_eq!(p.lock(other, 0, 3, F24, BD), OK);
                assert_eq!(p.dispose(other), OK);
                assert_eq!(p.unlock(other, BD), INVALID_PARAMETER);
            }
        },
    );
}

#[test]
fn bitmap_data_has_the_callers_layout() {
    in_own_process(
        concat!(module_path!(), "::bitmap_data_has_the_callers_layout"),
        || {
            for &wide in widths() {
                let mut p = Probe::new(wide);
                let image = bitmap(&mut p, 5, 3);
                p.fill(BD, 64, 0xdd);
                assert_eq!(p.lock(image, 0, 1, F24, BD), OK);
                let (width, height, stride, format, scan0) = p.data();
                assert_eq!((width, height, stride, format), (5, 3, 16, F24));
                assert!(scan0 != 0 && scan0 < 1 << 32);
                let size = p.ptr_size();
                assert_eq!(p.rptr(BD + 16 + size), 0);
                // Nothing past the structure.
                assert_eq!(p.r32(BD + 16 + 2 * size), 0xdddd_dddd);
                assert_eq!(p.lock(image, 0, 1, F24, BD), WRONG_STATE);
                assert_eq!(p.unlock(image, BD), OK);
            }
        },
    );
}

#[test]
fn only_a_write_lock_writes_back() {
    in_own_process(
        concat!(module_path!(), "::only_a_write_lock_writes_back"),
        || {
            let mut p = Probe::new(false);
            let image = bitmap(&mut p, 2, 1);
            for (flags, after) in [(1, 0), (0, 0), (2, 0xff33_2211), (3, 0xff33_2211)] {
                assert_eq!(p.lock(image, 0, flags, F24, BD), OK);
                let scan0 = p.data().4 as u32;
                p.put(scan0, &[0x11, 0x22, 0x33]);
                assert_eq!(p.unlock(image, BD), OK);
                assert_eq!(p.lock(image, 0, 1, ARGB, BD), OK);
                let scan0 = p.data().4 as u32;
                assert_eq!(p.r32(scan0), after, "flags {flags}");
                assert_eq!(p.unlock(image, BD), OK);
            }
        },
    );
}

#[test]
fn a_bitmap_over_the_programs_memory_stays_there() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_bitmap_over_the_programs_memory_stays_there"
        ),
        || {
            for &wide in widths() {
                let mut p = Probe::new(wide);
                p.fill(PIXELS, 64, 0);
                p.preset(OUT);
                assert_eq!(p.create(4, 2, 16, ARGB, PIXELS, OUT), OK);
                let image = p.handle(OUT);
                // The lock hands out the memory itself.
                assert_eq!(p.lock(image, 0, 3, ARGB, BD), OK);
                assert_eq!(p.data().4, u64::from(PIXELS));
                assert_eq!(p.unlock(image, BD), OK);
                // Drawing into it writes there.
                p.w32(PIXELS + 0x100, 0xff12_3456);
                p.preset(OUT2);
                assert_eq!(p.create(1, 1, 4, ARGB, PIXELS + 0x100, OUT2), OK);
                let dot = p.handle(OUT2);
                p.preset(OUT2);
                assert_eq!(p.graphics_of(image, OUT2), OK);
                let graphics = p.handle(OUT2);
                assert_eq!(p.draw(graphics, dot, 1, 1), OK);
                assert_eq!(p.r32(PIXELS + 16 + 4), 0xff12_3456);
                assert_eq!(p.r32(PIXELS + 4), 0);
                // What the program writes later is what gets drawn.
                p.w32(PIXELS + 0x100, 0xff65_4321);
                assert_eq!(p.draw(graphics, dot, 0, 0), OK);
                assert_eq!(p.r32(PIXELS), 0xff65_4321);
            }
        },
    );
}

#[test]
fn the_hooks_give_and_take_a_token() {
    in_own_process(
        concat!(module_path!(), "::the_hooks_give_and_take_a_token"),
        || {
            let mut p = Probe::new(false);
            p.w32(OUT, 0);
            let status = super::GdiplusNotificationHook(&mut p.ctx, Uptr(u64::from(OUT)));
            assert_eq!(status, OK);
            let token = p.r32(OUT);
            assert!(token != 0);
            super::GdiplusNotificationUnhook(&mut p.ctx, Uptr(u64::from(token)));
            assert!(!super::state().tokens.contains(&token));
            let status = super::GdiplusNotificationHook(&mut p.ctx, Uptr(0));
            assert_eq!(status, INVALID_PARAMETER);
        },
    );
}
