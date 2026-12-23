//! Batch 9: _purecall, _set_purecall_handler and _get_purecall_handler. Expected values are the
//! lines deusex-web's tools/wineprobe/msvcrt_purecall.c printed under Wine 12
//! (probes/msvcrt_purecall.wine.txt); the probe ends with exit code 255 after its handler ran.

use super::tests::{ctx, wine_in};
use super::*;
use crate::test_util::{CALLBACK_C, ON_CALLBACK, in_own_process};

const PURECALL: &str = include_str!("probes/msvcrt_purecall.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(PURECALL, line)
}

#[test]
fn purecall_exports_and_handler() {
    in_own_process(
        concat!(module_path!(), "::purecall_exports_and_handler"),
        || {
            let mut ctx = ctx();
            for dll in ["msvcrt", "msvcr71", "msvcr80"] {
                let ver = version::msvcr_ver_of(dll);
                let has = |f: &str| exported_in(f, ver) as i32;
                wine(&format!(
                    "{dll}.dll _purecall={} _set_purecall_handler={} _get_purecall_handler={}",
                    has("_purecall"),
                    has("_set_purecall_handler"),
                    has("_get_purecall_handler")
                ));
            }
            let first = _set_purecall_handler(&mut ctx, CALLBACK_C);
            let get = _get_purecall_handler(&mut ctx);
            wine(&format!(
                "_set_purecall_handler first={first:08X} get==handler {}",
                (get == CALLBACK_C) as i32
            ));
            let again = _set_purecall_handler(&mut ctx, CALLBACK_C);
            wine(&format!(
                "_set_purecall_handler again==handler {}",
                (again == CALLBACK_C) as i32
            ));
        },
    );
}

/// _purecall runs the handler, then the process ends with exit code 255 and "runtime error
/// R6025"; nothing after the call runs.
#[test]
fn purecall_runs_the_handler_then_exits() {
    const VAR: &str = "THESEUS_MSVCRT_PURECALL_CHILD";
    if std::env::var(VAR).is_ok() {
        let mut ctx = ctx();
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(|_ctx, _addr, _args| {
                println!("purecall handler ran");
            }))
        });
        _set_purecall_handler(&mut ctx, CALLBACK_C);
        _purecall(&mut ctx);
        println!("after _purecall");
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "msvcrt::batch9_tests::purecall_runs_the_handler_then_exits",
            "--exact",
            "--test-threads=1",
            "--nocapture",
        ])
        .env(VAR, "1")
        // A child of its own: kernel32::init_state's guard (issue 2678) allows it there.
        .env(
            "THESEUS_OWN_PROCESS_TEST",
            "msvcrt::batch9_tests::purecall_runs_the_handler_then_exits",
        )
        .env("THESEUS_HEADLESS", "1")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(255), "{text}");
    // The test runner's own text shares the handler's line: take the handler's words.
    let ran = text
        .find("purecall handler ran")
        .map_or("(handler didn't run)", |_| "purecall handler ran");
    wine(ran);
    assert!(text.contains("runtime error R6025"), "{text}");
    assert!(!text.contains("after _purecall"), "{text}");
}
