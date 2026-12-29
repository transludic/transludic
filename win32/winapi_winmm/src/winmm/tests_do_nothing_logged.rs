//! The functions winapi-owner's coverage/do-nothing.tsv lists as doing nothing without a word
//! (ticket 3285) each say that they do nothing: through `#[dllexport]`'s wrapper, which counts a
//! builtin that ignores its arguments and returns a constant (faked.rs "ignores" and
//! "ignores-fails"), or through a `faked!` of their own where the wrapper can't see it (a body
//! that checks an argument, or one another builtin calls directly).

use crate::test_util::{context, in_own_process};

// the_wrapper_logs_them (over every crate's EXPORT_KINDS) moved to winapi_facade/src/lib.rs.

/// Logged by a faked! of their own, whoever calls them, once a call; and answering as before.
#[test]
fn the_others_log_themselves() {
    in_own_process(
        concat!(module_path!(), "::the_others_log_themselves"),
        || {
            use crate::winmm::*;
            const P: u32 = 0x2000;
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            let hits = |start: &str| {
                crate::faked::snapshot()
                    .iter()
                    .filter(|(_, _, what, _)| what.starts_with(start))
                    .map(|(.., n)| *n)
                    .sum::<u64>()
            };
            let mut seen = vec![];
            let mut check = |what: &'static str, got: u32, want: u32| {
                assert_eq!(got, want, "{what}");
                if hits(what) != 1 {
                    seen.push(what);
                }
            };
            check("mixerGetDevCapsA:", mixerGetDevCapsA(ctx, 0, P, 48), 2);
            check("mixerGetDevCapsW:", mixerGetDevCapsW(ctx, 0, P, 80), 2);
            check("mixerOpen:", mixerOpen(ctx, P, 0, 0, 0, 0), 2);
            ctx.memory.write::<u32>(P, 168);
            check("mixerGetLineInfoA:", mixerGetLineInfoA(ctx, 0, P, 0), 5);
            ctx.memory.write::<u32>(P, 24);
            ctx.memory.write::<u32>(P + 16, 148);
            let r = mixerGetLineControlsA(ctx, 0, P, 0);
            check("mixerGetLineControlsA:", r, 5);
            ctx.memory.write::<u32>(P + 20, 0x3000);
            let r = mixerGetControlDetailsA(ctx, 0, P, 0);
            check("mixerGetControlDetailsA:", r, 5);
            let r = mixerSetControlDetails(ctx, 0, P, 0);
            check("mixerSetControlDetails:", r, 5);
            check("midiOutGetDevCapsA:", midiOutGetDevCapsA(ctx, 0, P, 52), 2);
            check("midiOutGetDevCapsW:", midiOutGetDevCapsW(ctx, 0, P, 84), 2);
            check("midiOutOpen:", midiOutOpen(ctx, P, 0, 0, 0, 0), 2);
            check("no MIDI input device", midiInGetNumDevs(ctx), 0);
            check("midiInOpen:", midiInOpen(ctx, P, 0, 0, 0, 0), 2);
            check("midiInGetDevCapsA:", midiInGetDevCapsA(ctx, 0, P, 44), 2);
            check("midiInGetDevCapsW:", midiInGetDevCapsW(ctx, 0, P, 76), 2);
            check("midiInGetID:", midiInGetID(ctx, 1, P), 5);
            assert!(seen.is_empty(), "silent, or logged twice: {seen:?}");
        },
    );
}
