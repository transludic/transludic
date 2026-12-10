//! Startup cases no test covered (tools/mutation_check.py survivors, deusex-web
//! coverage/mutation-2026-12-09.json): _controlfp setting a field to 0, __dllonexit's bad tables,
//! system(NULL), and atexit/_onexit handlers running at exit. Expected values are the lines
//! deusex-web's tools/wineprobe/msvcrt_mutants_stdio.c printed under Wine 12
//! (probes/msvcrt_mutants_stdio.wine.txt). Found by: mutation.

use super::tests::{ctx, wine_in};
use super::*;
use crate::test_util::{CALLBACK_0, CALLBACK_C, ON_CALLBACK, in_own_process};

const PROBE: &str = include_str!("probes/msvcrt_mutants_stdio.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(PROBE, line)
}

const MCW_RC: u32 = 0x300;
const RC_DOWN: u32 = 0x100;

/// _controlfp(_RC_NEAR, _MCW_RC) after _RC_DOWN: the rounding field is 0 again.
#[test]
fn controlfp_sets_a_field_to_zero() {
    in_own_process(
        concat!(module_path!(), "::controlfp_sets_a_field_to_zero"),
        || {
            let mut ctx = ctx();
            _controlfp(&mut ctx, RC_DOWN, MCW_RC);
            let r = _controlfp(&mut ctx, 0, MCW_RC);
            wine(&format!("_controlfp(RC_NEAR) rc={:x}", r & MCW_RC));
        },
    );
}

/// __dllonexit refuses a NULL start (even where address 0 holds a table pointer) and a NULL
/// *start (even with a non-NULL *end), as Wine's checks of start, *start, end and *end do.
#[test]
fn dllonexit_bad_tables() {
    in_own_process(concat!(module_path!(), "::dllonexit_bad_tables"), || {
        let mut ctx = ctx();
        ctx.memory.null_page = false;
        let table = malloc(&mut ctx, 4);
        ctx.memory.write::<u32>(table, 0x1234);
        // Address 0 holds the table pointer: only the start == NULL check stops the call.
        ctx.memory.write::<u32>(0, table);
        let (start, end) = (0x3000, 0x3004);
        ctx.memory.write::<u32>(end, table);
        let r = __dllonexit(&mut ctx, CALLBACK_C, 0, end);
        wine(&format!("__dllonexit(NULL start)={r:x}"));
        ctx.memory.write::<u32>(start, 0);
        ctx.memory.write::<u32>(end, 4);
        let r = __dllonexit(&mut ctx, CALLBACK_C, start, end);
        wine(&format!("__dllonexit(NULL *start, *end 4)={r:x}"));
    });
}

/// system(NULL): a command interpreter is there.
#[test]
fn system_null() {
    in_own_process(concat!(module_path!(), "::system_null"), || {
        let mut ctx = ctx();
        wine(&format!("system(NULL)={}", system(&mut ctx, 0)));
    });
}

/// atexit returns 0 and _onexit its function; both handlers run at exit (_cexit runs the
/// table), the last registered first: Wine printed _onexit's handler, then atexit's, after
/// "main done". (CALLBACK_0, a stdcall callback of no arguments, returns as a cdecl one of no
/// arguments does: it pops only its return address.)
#[test]
fn atexit_and_onexit_handlers_run_last_first() {
    in_own_process(
        concat!(
            module_path!(),
            "::atexit_and_onexit_handlers_run_last_first"
        ),
        || {
            let mut ctx = ctx();
            wine(&format!("atexit={}", atexit(&mut ctx, CALLBACK_0)));
            wine(&format!(
                "_onexit==func={}",
                (_onexit(&mut ctx, CALLBACK_C) == CALLBACK_C) as i32
            ));
            let order = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let o = order.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |_ctx, addr, _args| {
                    o.borrow_mut().push(addr);
                }))
            });
            _cexit(&mut ctx);
            let names: Vec<&str> = order
                .borrow()
                .iter()
                .map(|&a| match a {
                    CALLBACK_C => "onexit handler 2 ran",
                    CALLBACK_0 => "atexit handler 1 ran",
                    _ => "?",
                })
                .collect();
            // The probe's last lines, in the order the handlers printed them.
            let wine_order: Vec<&str> = PROBE
                .lines()
                .skip_while(|l| *l != "main done")
                .skip(1)
                .collect();
            assert_eq!(names, wine_order);
        },
    );
}
