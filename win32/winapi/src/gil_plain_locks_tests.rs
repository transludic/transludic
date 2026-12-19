//! Issue 2186: THESEUS_THREADS=parallel with a module translated without TC_ATOMICS (its
//! generated init called runtime::interrupt::note_plain_locks). Its lock-prefixed
//! read-modify-writes are plain reads and writes, so in parallel two threads can both take a
//! spinlock and a release can undo another thread's (Crysis: CrySystem's allocator lock left set
//! with no owner, every allocating thread spinning). The x86 LOCK prefix makes them atomic
//! against other processors (Intel SDM vol. 3A 9.1.2.2), which is what Windows and Wine run
//! on. So the threads take turns instead, and the refusal is logged (faked!, kind "differs").

use super::{Mode, mode};
use crate::test_util::in_own_process;

fn refused() -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(kind, area, what, _)| {
            *kind == "differs" && *area == "threads" && what.contains("TC_ATOMICS")
        })
}

#[test]
fn parallel_refused_for_a_module_without_tc_atomics() {
    in_own_process(
        "gil::gil_plain_locks_tests::parallel_refused_for_a_module_without_tc_atomics",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
            runtime::interrupt::note_plain_locks("cry_plain_test");
            assert_eq!(mode(), Mode::Turn);
            assert!(refused(), "{:?}", crate::faked::snapshot());
        },
    );
}

#[test]
fn parallel_kept_when_every_module_has_tc_atomics() {
    in_own_process(
        "gil::gil_plain_locks_tests::parallel_kept_when_every_module_has_tc_atomics",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
            assert_eq!(mode(), Mode::Parallel);
            assert!(!refused());
        },
    );
}

#[test]
fn turns_by_default_with_plain_locks_and_no_refusal_logged() {
    in_own_process(
        "gil::gil_plain_locks_tests::turns_by_default_with_plain_locks_and_no_refusal_logged",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::remove_var("THESEUS_THREADS") };
            runtime::interrupt::note_plain_locks("cry_plain_test");
            assert_eq!(mode(), Mode::Turn);
            assert!(!refused());
        },
    );
}
