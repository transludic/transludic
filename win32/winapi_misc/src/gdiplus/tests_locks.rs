// provenance: clean (recorded runs of gdip_rev.c under Wine 12.0-rc1 (gdip_rev.wine.txt, builtin gdiplus.dll))
//! Locks of an empty rectangle, drawing a bitmap that is locked, and a lock made while another
//! thread has the process heap locked.

use std::sync::mpsc;
use std::time::Duration;

use super::OK;
use super::tests_pictures::{REV, Recorded, widths};
use super::tests_replay::Probe;
use crate::Uptr;
use crate::test_util::in_own_process;

const OUT: u32 = 0x40_0000;
const OUT2: u32 = 0x40_0010;
const NUM: u32 = 0x40_0030;
const BD: u32 = 0x40_0100;
const RECT_AT: u32 = 0x40_0200;
const BITS: u32 = 0x40_2000;

const ARGB: u32 = 0x26_200a;
const F24: u32 = 0x2_1808;

pub(super) fn bitmap(p: &mut Probe, width: i32, height: i32) -> u64 {
    p.preset(OUT);
    assert_eq!(p.create(width, height, 0, ARGB, 0, OUT), OK);
    p.handle(OUT)
}

/// BitmapData of a lock of each rectangle of a 5 x 3 bitmap, in its own format and as 24 bits.
pub(super) fn rectangles(from: Recorded, rects: &[[i32; 4]]) {
    for &wide in widths() {
        let mut p = Probe::new(wide);
        for format in [ARGB, F24] {
            for &rect in rects {
                let image = bitmap(&mut p, 5, 3);
                p.rect(rect);
                p.poison_data(0xcc);
                let status = p.lock(image, RECT_AT, 1, format, BD);
                let (w, h, stride, got, _) = p.data();
                let [x, y, rw, rh] = rect;
                let title = format!("lock {x},{y},{rw},{rh} as {format:x}:");
                // (Reserved is the DLL's own.)
                let (line, _) = from.at(&title);
                let want = line.split(", reserved").next().unwrap_or_default();
                assert_eq!(
                    format!("{status}, {w} x {h} stride {stride} format {got:x}"),
                    want,
                    "{title} 64-bit caller {wide}"
                );
                assert_eq!(p.unlock(image, BD), OK, "{title}");
                assert_eq!(p.dispose(image), OK);
            }
        }
    }
}

#[test]
fn a_rectangle_of_zeros_locks_nothing() {
    let test = concat!(module_path!(), "::a_rectangle_of_zeros_locks_nothing");
    in_own_process(test, || {
        rectangles(REV, &[[2, 1, 2, 2], [0, 0, 0, 0]]);
    });
}

/// The program's buffer may be as small as the rectangle it asks for.
#[test]
fn a_rectangle_of_zeros_leaves_the_programs_buffer_alone() {
    let test = concat!(
        module_path!(),
        "::a_rectangle_of_zeros_leaves_the_programs_buffer_alone"
    );
    in_own_process(test, || {
        let (want, _) = REV.at("own buffer, rectangle of zeros:");
        for &wide in widths() {
            let mut p = Probe::new(wide);
            let image = bitmap(&mut p, 5, 3);
            p.fill(BITS, 60, 0xaa);
            p.rect([0; 4]);
            p.poison_data(0);
            p.w32(BD + 8, 20);
            p.w32(BD + 12, ARGB);
            p.wptr(BD + 16, u64::from(BITS));
            let status = p.lock(image, RECT_AT, 1 | 4, ARGB, BD);
            let written = (0..15u32)
                .filter(|i| p.r32(BITS + 4 * i) != 0xaaaa_aaaa)
                .count();
            assert_eq!(
                format!("{status}, {written} pixels written"),
                want,
                "64-bit caller {wide}"
            );
        }
    });
}

/// Drawing into a bitmap that is locked works, drawing one that is locked doesn't.
#[test]
fn a_locked_bitmap_is_not_drawn() {
    let test = concat!(module_path!(), "::a_locked_bitmap_is_not_drawn");
    in_own_process(test, || {
        for &wide in widths() {
            let mut p = Probe::new(wide);
            let image = bitmap(&mut p, 2, 2);
            let onto = bitmap(&mut p, 2, 2);
            p.preset(OUT2);
            assert_eq!(p.graphics_of(onto, OUT2), OK);
            let g = p.handle(OUT2);
            for (title, locked) in [
                ("draw into a locked bitmap:", onto),
                ("draw a locked bitmap:", image),
            ] {
                assert_eq!(p.lock(locked, 0, 1, ARGB, BD), OK);
                let status = p.draw(g, image, 0, 0);
                let (want, _) = REV.at(title);
                assert_eq!(status.to_string(), want, "{title} 64-bit caller {wide}");
                assert_eq!(p.unlock(locked, BD), OK);
            }
        }
    });
}

/// One thread has the process heap locked (HeapLock). A call of a second one (`call`) may have
/// to wait for the heap; meanwhile the first still gets an answer from GDI+, or neither would
/// ever go on. No recording: HeapLock's page says that only calls of the heap functions wait.
/// <https://learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-heaplock>
pub(super) fn answers_while_the_heap_is_locked(
    mut p: Probe,
    call: impl FnOnce(&mut runtime::Context) -> u32 + Send + 'static,
) {
    let other_image = bitmap(&mut p, 7, 1);
    p.ctx.thread_id = 1;
    let heap = crate::kernel32::GetProcessHeap(&mut p.ctx);
    let mut second = crate::test_util::context();
    second.memory = p.ctx.memory.unsafe_clone();
    second.thread_id = 2;
    let mut asker = crate::test_util::context();
    asker.memory = p.ctx.memory.unsafe_clone();
    // GDI+ is asked from a thread of the host with the first thread's id, so that this one can
    // still unlock the heap if no answer comes.
    asker.thread_id = 1;

    assert!(crate::kernel32::HeapLock(&mut p.ctx, heap));
    let (starts, started) = mpsc::channel();
    let (finish, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = starts.send(());
        let _ = finish.send(call(&mut second));
    });
    started.recv().expect("the second thread started");
    // Time to get as far as the heap. (Too little of it can't fail the test.)
    std::thread::sleep(Duration::from_secs(3));
    let (answer, answered) = mpsc::channel();
    std::thread::spawn(move || {
        let status = super::GdipGetImageWidth(&mut asker, Uptr(other_image), Uptr(u64::from(NUM)));
        let _ = answer.send(status);
    });
    let status = answered.recv_timeout(Duration::from_secs(20));
    assert!(crate::kernel32::HeapUnlock(&mut p.ctx, heap));
    assert_eq!(status, Ok(OK), "no answer while the heap was locked");
    // With the heap unlocked the second thread's call goes on.
    assert_eq!(finished.recv_timeout(Duration::from_secs(60)), Ok(OK));
    assert_eq!(p.r32(NUM), 7);
}

#[test]
fn lock_bits_waiting_for_the_heap_does_not_stop_other_threads() {
    let test = concat!(
        module_path!(),
        "::lock_bits_waiting_for_the_heap_does_not_stop_other_threads"
    );
    in_own_process(test, || {
        let mut p = Probe::new(false);
        let image = bitmap(&mut p, 5, 3);
        answers_while_the_heap_is_locked(p, move |ctx| {
            super::GdipBitmapLockBits(ctx, Uptr(image), Uptr(0), 1, ARGB, Uptr(u64::from(BD)))
        });
    });
}
