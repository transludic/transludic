//! WriteConsoleA / WriteConsoleW on an inherited console's own screen buffer reach the host's
//! stdout (console_echo.rs), as WriteFile's on it does: a console program's C runtime writes with
//! them once GetConsoleMode on its standard output succeeds, as in a child that starts with its
//! parent's console. A console of AllocConsole's isn't echoed. Expected behaviour from Wine:
//! programs/conhost/conhost.c update_output (a --unix console's screen buffer text to the tty,
//! UTF-8: get_tty_cp), kernelbase/console.c alloc_console( FALSE ) (AllocConsole: a conhost with
//! a window of its own) and WriteConsoleA/W (without a console FALSE, nothing written).

use super::*;
use crate::test_util::{context, own_process_result, own_process_timed};

const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;

/// `f` in a process of its own: its stdout, in the parent (None in the child itself).
fn child_stdout(test: &str, f: impl FnOnce()) -> Option<String> {
    let (out, elapsed) = own_process_timed(test, None, f)?;
    let result = own_process_result(test, &out, elapsed);
    assert!(result.is_ok(), "{result:?}");
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn write_a(ctx: &mut runtime::Context, h: u32, text: &str) -> bool {
    for (i, &b) in text.as_bytes().iter().enumerate() {
        ctx.memory.write::<u8>(0x3000 + i as u32, b);
    }
    WriteConsoleA(ctx, h, 0x3000, text.len() as u32, 0x3f00, 0)
}

fn write_w(ctx: &mut runtime::Context, h: u32, text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().collect();
    for (i, &u) in units.iter().enumerate() {
        ctx.memory.write::<u16>(0x3400 + 2 * i as u32, u);
    }
    WriteConsoleW(ctx, h, 0x3400, units.len() as u32, 0x3f00, 0)
}

/// Each piece reaches stdout as written, one after the other (no log line between them); a
/// call that fails (no console yet) and a console of AllocConsole's write nothing there.
#[test]
fn write_console_reaches_host_stdout() {
    const NAME: &str = concat!(module_path!(), "::write_console_reaches_host_stdout");
    let Some(stdout) = child_stdout(NAME, || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let out = GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE);
        assert!(!write_a(&mut ctx, out, "K32ECHO-NOCON-1"));
        assert!(!write_w(&mut ctx, out, "-NOCON-2 \n"));
        assert!(AllocConsole(&mut ctx));
        let parents = super::console_inherit::for_child(0).expect("the console passed");
        let out = GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE);
        assert!(write_a(&mut ctx, out, "K32ECHO-ALLOC-1"));
        assert!(write_w(&mut ctx, out, "-ALLOC-2 \n"));
        assert!(FreeConsole(&mut ctx));

        assert!(super::console_inherit::seed(&mut ctx, &parents));
        let out = GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE);
        assert!(write_a(&mut ctx, out, "K32ECHO-A1"));
        assert!(write_a(&mut ctx, out, "-A2 \n"));
        assert!(write_w(&mut ctx, out, "K32ECHO-W1"));
        assert!(write_w(&mut ctx, out, "-W2 \u{e9} \n"));
        assert!(FreeConsole(&mut ctx));

        assert!(
            AllocConsole(&mut ctx),
            "after the inherited one: a new console"
        );
        let out = GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE);
        assert!(write_a(&mut ctx, out, "K32ECHO-AGAIN-1"));
        assert!(write_a(&mut ctx, out, "-AGAIN-2 \n"));
        assert!(FreeConsole(&mut ctx));
    }) else {
        return; // (the child)
    };
    assert!(stdout.contains("K32ECHO-A1-A2 \n"), "{stdout}");
    assert!(stdout.contains("K32ECHO-W1-W2 \u{e9} \n"), "{stdout}");
    for absent in ["NOCON-1-NOCON-2", "ALLOC-1-ALLOC-2", "AGAIN-1-AGAIN-2"] {
        assert!(!stdout.contains(absent), "{absent}: {stdout}");
    }
}
