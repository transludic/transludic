//! Writes to a DirectDraw primary reach the host at most once per PRIMARY_PRESENT_MS; the rest
//! are held and sent when the program looks for messages, waits, or reads the clock once the
//! interval has passed (Surface::present, issue 1607). Windows has no present for a primary:
//! the display scans it out at its refresh, so a write costs only the write.

use std::sync::atomic::Ordering::Relaxed;

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

use super::ddraw::present_test_clock as clock;

/// Where the tests hold the present clock once the primary is made (at 0, primary_and_ddraw):
/// well past anything sent while making it.
const T0: u32 = 1000;

const HWND: u32 = 1;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100; // DDSURFACEDESC
const RECT: u32 = 0x2300;

fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn wr(ctx: &mut Context, at: u32, v: u32) {
    ctx.memory.write::<u32>(at, v)
}

fn clear(ctx: &mut Context, at: u32, len: u32) {
    if let Some(m) = crate::guest::bytes_mut(&mut ctx.memory, at, len as usize) {
        m.fill(0);
    }
}

/// A 320x200x16 exclusive mode and its primary surface (what Abe's Oddysee makes, smaller).
fn primary(ctx: &mut Context) -> u32 {
    primary_and_ddraw(ctx).1
}

/// primary's IDirectDraw and surface.
fn primary_and_ddraw(ctx: &mut Context) -> (u32, u32) {
    clock::set(0);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::user32::create_host_window("t", 320, 200);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDrawSurface::VTABLE = 0x8110;
        IDirectDrawSurface2::VTABLE = 0x8114;
        IDirectDrawSurface3::VTABLE = 0x8118;
        IDirectDrawSurface4::VTABLE = 0x811c;
        IDirectDrawSurface7::VTABLE = 0x8120;
        IDirectDrawGammaControl::VTABLE = 0x8124;
    }
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    let dd = rd(ctx, OUT);
    assert_eq!(
        IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, 0x10 | 0x1),
        DD::OK
    );
    assert_eq!(IDirectDraw::SetDisplayMode(ctx, dd, 320, 200, 16), DD::OK);
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    wr(ctx, DESC + 4, 0x1); // DDSD_CAPS
    wr(ctx, DESC + 104, 0x200); // DDSCAPS_PRIMARYSURFACE
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
    (dd, rd(ctx, OUT))
}

fn held(s: u32) -> bool {
    state()
        .surf
        .borrow()
        .values()
        .any(|x| x.borrow().addr == s && x.borrow().held)
}

fn lock_unlock(ctx: &mut Context, s: u32) {
    clear(ctx, DESC, 108);
    wr(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 1, 0), DD::OK);
    assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
}

/// Abe's Oddysee's movie: a frame written into the primary's even lines, then each line copied
/// to the one below by BltFast on the primary itself (100 here, 240 in the game). Every write
/// still counts as a frame (scripts, THESEUS_EXIT_AFTER_FRAMES); the host gets a few at most,
/// and the program's next wait sends the last one, whole.
#[test]
fn line_doubling_blits_reach_the_host_once() {
    in_own_process(
        concat!(module_path!(), "::line_doubling_blits_reach_the_host_once"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let s = primary(ctx);
            clock::set(T0);
            let host0 = HOST_PRESENTS.load(Relaxed);
            let frames0 = crate::user32::script::FRAMES.load(Relaxed);
            lock_unlock(ctx, s);
            for y in (1..200).step_by(2) {
                // RECT: the line above, copied to (0, y).
                wr(ctx, RECT, 0);
                wr(ctx, RECT + 4, y - 1);
                wr(ctx, RECT + 8, 320);
                wr(ctx, RECT + 12, y);
                assert_eq!(
                    IDirectDrawSurface::BltFast(ctx, s, 0, y, s, RECT, 0x10),
                    DD::OK
                );
            }
            assert_eq!(crate::user32::script::FRAMES.load(Relaxed) - frames0, 101);
            // The clock held still: the first write is sent, the other 100 held as one.
            assert_eq!(
                HOST_PRESENTS.load(Relaxed) - host0,
                1,
                "of 101 writes, sent"
            );
            assert!(held(s));
            crate::kernel32::Sleep(ctx, 0);
            assert!(!held(s));
            assert_eq!(HOST_PRESENTS.load(Relaxed) - host0, 2);
        },
    );
}

/// A write within PRIMARY_PRESENT_MS of the last one sent is held; a clock read sends it once
/// the interval has passed (a program spinning on timeGetTime between frames), not before.
#[test]
fn clock_read_sends_a_held_write_once_due() {
    in_own_process(
        concat!(module_path!(), "::clock_read_sends_a_held_write_once_due"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let s = primary(ctx);
            // Repeat across the host millisecond counter's wrap. The write is held
            // for the same interval even when the clock reads a smaller number.
            for start in [T0, u32::MAX - 3] {
                clock::set(start);
                let host0 = HOST_PRESENTS.load(Relaxed);
                lock_unlock(ctx, s);
                assert_eq!(
                    HOST_PRESENTS.load(Relaxed) - host0,
                    1,
                    "the first write is sent"
                );
                lock_unlock(ctx, s);
                assert!(held(s), "a second write at once is held");
                clock::set(start.wrapping_add(PRIMARY_PRESENT_MS - 1));
                crate::winmm::timeGetTime(ctx);
                assert!(
                    held(s),
                    "a clock read before the interval has passed sends nothing"
                );
                assert_eq!(HOST_PRESENTS.load(Relaxed) - host0, 1);
                clock::set(start.wrapping_add(PRIMARY_PRESENT_MS));
                crate::winmm::timeGetTime(ctx);
                assert!(!held(s));
                assert_eq!(HOST_PRESENTS.load(Relaxed) - host0, 2);
            }
        },
    );
}

/// The first write to a primary is sent at once: a program that draws one screen and then
/// loads for a while shows it (the loading screen).
#[test]
fn a_lone_write_is_sent_at_once() {
    in_own_process(
        concat!(module_path!(), "::a_lone_write_is_sent_at_once"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let s = primary(ctx);
            clock::set(T0);
            let host0 = HOST_PRESENTS.load(Relaxed);
            lock_unlock(ctx, s);
            assert!(!held(s));
            assert_eq!(HOST_PRESENTS.load(Relaxed) - host0, 1);
        },
    );
}

/// WaitForVerticalBlank ends the program's frame like a wait: a held write is sent at once, not
/// left until the next look for messages (a program that waits for the blank, then draws).
#[test]
fn wait_for_vertical_blank_sends_a_held_write() {
    in_own_process(
        concat!(
            module_path!(),
            "::wait_for_vertical_blank_sends_a_held_write"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let (dd, s) = primary_and_ddraw(ctx);
            clock::set(T0);
            let host0 = HOST_PRESENTS.load(Relaxed);
            lock_unlock(ctx, s);
            lock_unlock(ctx, s);
            assert!(held(s), "a second write at once is held");
            // DDWAITVB_BLOCKBEGIN
            assert_eq!(IDirectDraw::WaitForVerticalBlank(ctx, dd, 1, 0), DD::OK);
            assert!(!held(s));
            assert_eq!(HOST_PRESENTS.load(Relaxed) - host0, 2);
        },
    );
}
