//! guard_guest ends an access that a pointer near null reaches below guest address 0 with one
//! message, whichever of the two host addresses the code used for it: the guest's own wrapping sum
//! (the top of the address space), or the bytes before the guest's memory (compiled code's
//! `[r - c]`, runtime memory.rs NATIVE_GUARD).

use super::guard_guest;
use crate::test_util::{context, own_process_timed};

/// The host address, relative to guest address 0, that a child test reads after guard_guest.
fn ends_reading(test: &str, at: isize) -> String {
    let run = own_process_timed(test, None, || {
        let ctx = context();
        // Zero and readable before.
        let p = ctx.memory.as_ptr().wrapping_offset(at);
        assert_eq!(unsafe { p.read_volatile() }, 0);
        guard_guest(&ctx.memory);
        eprintln!("read {}", unsafe { p.read_volatile() });
    });
    run.map_or(String::new(), |(out, _)| {
        String::from_utf8_lossy(&out.stderr).into_owned()
    })
}

/// The report of a guest access at 0xffff_ffe0, and no value read. (Empty in the child.)
fn assert_guarded(err: &str) {
    if !crate::test_util::is_own_process_child() {
        assert!(
            err.contains("\"guest-range\"") && err.contains("\"addr\":\"0xffffffe0\""),
            "{err}"
        );
        assert!(!err.contains("read 0"), "{err}");
    }
}

#[test]
fn below_null_by_the_wrapping_sum() {
    let test = concat!(module_path!(), "::below_null_by_the_wrapping_sum");
    assert_guarded(&ends_reading(test, 0xffff_ffe0));
}

#[test]
fn below_null_in_the_reserve() {
    let test = concat!(module_path!(), "::below_null_in_the_reserve");
    assert_guarded(&ends_reading(test, -32));
}

/// The null page and the reserve after 4 GiB, where `[r + c]` lands when the sum wraps, are both
/// left readable.
#[test]
fn above_the_top_reads_zeros() {
    let test = concat!(module_path!(), "::above_the_top_reads_zeros");
    let err = ends_reading(test, (1 << 32) + 8);
    if !crate::test_util::is_own_process_child() {
        assert!(err.contains("read 0"), "{err}");
    }
}
