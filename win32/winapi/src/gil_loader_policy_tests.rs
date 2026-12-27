//! Deferred MODE selection and loader policy tests (issue 2011).
//! MODE must not be locked in during module inits (even when init calls kernel32::lock via
//! register_export) or single-EXE load_bits before gil::install(), and web / replay / snapshot
//! tools must keep serialized guest threads.

use super::{
    Mode, all_atomic_modules, mode, mode_unselected, note_translated_modules, requested_mode,
};
use crate::test_util::in_own_process;

#[test]
fn explicit_web_override_records_why_it_was_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::explicit_web_override_records_why_it_was_refused"
        ),
        || {
            assert_eq!(
                requested_mode(Some("parallel"), true, false, false),
                Mode::Turn
            );
            assert_eq!(
                requested_mode(Some("parallel"), true, false, true),
                Mode::Turn
            );
            assert_eq!(requested_mode(None, true, false, false), Mode::Turn);
            assert_eq!(requested_mode(None, false, false, false), Mode::Turn);
            assert_eq!(requested_mode(None, false, true, true), Mode::Parallel);
            assert_eq!(requested_mode(Some("turn"), false, true, true), Mode::Turn);
            assert_eq!(
                requested_mode(Some("parallel"), false, false, true),
                Mode::Parallel
            );
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, area, what, n)| {
                        *kind == "differs" && *area == "threads" && what.contains("wasm") && *n == 2
                    })
            );
        },
    );
}

/// H105: On non-x86 hosts (ARM64 etc.), `THESEUS_THREADS=parallel` must be refused with `faked!`
/// and fall back to `Mode::Turn` unless software TSO (`TC_TSO=on` + `runtime/tso-atomic`) is on.
#[test]
fn h105_non_x86_parallel_refused_without_tso_and_allowed_with_tso() {
    in_own_process(
        concat!(
            module_path!(),
            "::h105_non_x86_parallel_refused_without_tso_and_allowed_with_tso"
        ),
        || {
            assert_eq!(
                requested_mode(Some("parallel"), false, false, false),
                Mode::Turn
            );
            let snap = crate::faked::snapshot();
            assert!(
                snap.iter().any(|(kind, area, what, n)| {
                    *kind == "differs"
                        && *area == "threads"
                        && what.contains("TC_TSO")
                        && what.contains("tso-atomic")
                        && *n == 1
                }),
                "expected faked! refusal for non-x86 parallel without TSO: {snap:?}"
            );

            // With software TSO enabled, explicit opt-in succeeds (no new refusal), while
            // default mode on non-x86 remains Turn.
            assert_eq!(
                requested_mode(Some("parallel"), false, false, true),
                Mode::Parallel
            );
            assert_eq!(requested_mode(None, false, false, true), Mode::Turn);
            assert_eq!(
                crate::faked::snapshot()
                    .iter()
                    .find(|(_, area, what, _)| *area == "threads" && what.contains("TC_TSO"))
                    .map(|e| e.3),
                Some(1),
                "allowing parallel with software TSO must not record another refusal"
            );
        },
    );
}

fn clear_serial_env() {
    // SAFETY: all callers are private processes before any guest starts.
    unsafe {
        for var in [
            "THESEUS_THREADS",
            "THESEUS_BOT",
            "THESEUS_DETERMINISTIC",
            "THESEUS_VCLOCK",
            "THESEUS_REPLAY_CAPTURE",
            "THESEUS_REPLAY",
            "THESEUS_UCDIFF",
            "THESEUS_UCSNAP",
        ] {
            envvar::remove_var(var);
        }
    }
}

#[test]
fn single_exe_loader_defers_mode_until_install() {
    in_own_process(
        concat!(
            module_path!(),
            "::single_exe_loader_defers_mode_until_install"
        ),
        || {
            clear_serial_env();
            // No THESEUS_THREADS set: native x86-64 defaults to Parallel once all translated
            // modules confirm atomic locks + loop barriers (issue 2011).
            // Install the test host's dummy SDL drivers before load initializes it.
            let _test_host = crate::test_util::context();
            let exe = runtime::EXEData {
                image_base: 0x40_0000,
                resources: 0..0,
                blocks: runtime::CodeMap(&[]),
                funcs: runtime::CodeMap(&[]),
                entry_point: runtime::Cont(|_| unreachable!(), 0),
                init: |_, _, mappings| {
                    runtime::interrupt::note_atomic_locks("single.exe");
                    // tc's single-EXE init registers exports before returning to the loader
                    // (and so takes the kernel32 lock / gil::check_held).
                    crate::kernel32::register_export("user32", "MessageBoxA", 0xfafb_fc23);
                    mappings.reserve(runtime::Mapping {
                        desc: "null page".into(),
                        addr: 0,
                        size: 0x1000,
                        section: false,
                    });
                    mappings.reserve(runtime::Mapping {
                        desc: "exe".into(),
                        addr: 0x40_0000,
                        size: 0x1000,
                        section: true,
                    });
                },
            };
            let _ctx = crate::load(&exe);
            assert!(
                mode_unselected(),
                "MODE must stay unselected through load(&exe) until gil::install()"
            );
            assert!(all_atomic_modules());
            if cfg!(all(not(target_arch = "wasm32"), target_arch = "x86_64")) {
                assert_eq!(mode(), Mode::Parallel);
            } else {
                assert_eq!(mode(), Mode::Turn);
            }
        },
    );
}

#[test]
fn default_falls_back_to_turn_without_atomic_notes() {
    in_own_process(
        concat!(
            module_path!(),
            "::default_falls_back_to_turn_without_atomic_notes"
        ),
        || {
            clear_serial_env();
            // Module translated without loop barriers or before lock notes existed (or DOS)
            // notes neither atomic nor plain locks -> default stays Turn.
            note_translated_modules(1);
            assert!(!all_atomic_modules());
            assert_eq!(mode(), Mode::Turn);
        },
    );
}

#[test]
fn default_falls_back_to_turn_with_bot() {
    in_own_process(
        concat!(module_path!(), "::default_falls_back_to_turn_with_bot"),
        || {
            clear_serial_env();
            // SAFETY: private process before any guest starts.
            unsafe { envvar::set_var("THESEUS_BOT", "bot.json") };
            runtime::interrupt::note_atomic_locks("game");
            note_translated_modules(1);
            assert_eq!(mode(), Mode::Turn);
        },
    );
}

#[test]
fn explicit_turn_overrides_x86_64_default() {
    in_own_process(
        concat!(module_path!(), "::explicit_turn_overrides_x86_64_default"),
        || {
            clear_serial_env();
            // SAFETY: private process before any guest starts.
            unsafe { envvar::set_var("THESEUS_THREADS", "turn") };
            runtime::interrupt::note_atomic_locks("game");
            note_translated_modules(1);
            assert_eq!(mode(), Mode::Turn);
        },
    );
}

#[test]
fn a_plain_module_never_qualifies_as_all_atomic() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_plain_module_never_qualifies_as_all_atomic"
        ),
        || {
            runtime::interrupt::note_atomic_locks("game");
            runtime::interrupt::note_plain_locks("old");
            note_translated_modules(1);
            assert!(!all_atomic_modules());
        },
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
macro_rules! serial {
    ($test:ident, $key:literal) => {
        #[test]
        fn $test() {
            in_own_process(concat!(module_path!(), "::", stringify!($test)), || {
                clear_serial_env();
                // SAFETY: isolated process, no worker threads.
                unsafe {
                    envvar::set_var("THESEUS_THREADS", "parallel");
                    envvar::set_var($key, "1");
                }
                runtime::interrupt::note_atomic_locks("game");
                note_translated_modules(1);
                assert_eq!(mode(), Mode::Turn, "{}", $key);
            });
        }
    };
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod linux {
    use super::*;
    serial!(virtual_clock_takes_turns, "THESEUS_VCLOCK");
    serial!(replay_capture_takes_turns, "THESEUS_REPLAY_CAPTURE");
    serial!(replay_takes_turns, "THESEUS_REPLAY");
    serial!(differential_testing_takes_turns, "THESEUS_UCDIFF");
    serial!(differential_snapshots_take_turns, "THESEUS_UCSNAP");
}
