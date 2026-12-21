//! A child's inherited console (console_inherit.rs): what the parent passes and what the child
//! starts with. Expected behaviour from Wine: dlls/kernelbase/process.c create_process_params
//! (the parent's console unless CREATE_NEW_CONSOLE, DETACHED_PROCESS or CREATE_NO_WINDOW) and
//! dlls/kernel32/tests/process.c test_Console 1714-1731 (the child reads the parent's screen
//! buffer info, code pages and modes) and doChild 506-550 (it can set code pages, modes and
//! the cursor on that console).

use super::*;
use crate::test_util::{context, in_own_process};

const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;

/// GetConsoleScreenBufferInfo's 22 bytes, the input and output modes and the code pages.
fn state(ctx: &mut runtime::Context) -> (Vec<u8>, u32, u32, u32, u32) {
    let out = GetStdHandle(ctx, STD_OUTPUT_HANDLE);
    let inp = GetStdHandle(ctx, STD_INPUT_HANDLE);
    assert!(GetConsoleScreenBufferInfo(ctx, out, 0x4000));
    let sbi = (0..22).map(|i| ctx.memory.read::<u8>(0x4000 + i)).collect();
    assert!(GetConsoleMode(ctx, inp, 0x4100));
    assert!(GetConsoleMode(ctx, out, 0x4104));
    (
        sbi,
        ctx.memory.read::<u32>(0x4100),
        ctx.memory.read::<u32>(0x4104),
        GetConsoleCP(ctx),
        GetConsoleOutputCP(ctx),
    )
}

/// The child starts with the parent's screen buffer info, modes and code pages, and can change
/// them; the flags that give no console of the parent's pass none.
#[test]
fn child_console_is_the_parents() {
    in_own_process(
        concat!(module_path!(), "::child_console_is_the_parents"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // No console here: a new one (Wine: CONSOLE_HANDLE_ALLOC).
            assert_eq!(
                super::console_inherit::for_child(0).as_deref(),
                Some(super::console_inherit::NEW),
                "no console"
            );
            assert!(AllocConsole(&mut ctx));
            let out = GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE);
            let inp = GetStdHandle(&mut ctx, STD_INPUT_HANDLE);
            assert!(SetConsoleCursorPosition(&mut ctx, out, 7 | 3 << 16));
            assert!(SetConsoleTextAttribute(&mut ctx, out, 0x1e));
            assert!(SetConsoleMode(&mut ctx, inp, 0x1f6));
            assert!(SetConsoleMode(&mut ctx, out, 0x1));
            assert!(SetConsoleCP(&mut ctx, 850));
            assert!(SetConsoleOutputCP(&mut ctx, 1252));
            let parent = state(&mut ctx);
            // (CREATE_NEW_CONSOLE and CREATE_NO_WINDOW pass "new": tests_console_child.rs.)
            for flags in [0x8, 0x0800_0008] {
                assert_eq!(super::console_inherit::for_child(flags), None, "{flags:#x}");
            }
            let v = super::console_inherit::for_child(0).expect("the console passed");
            assert!(FreeConsole(&mut ctx));

            assert!(super::console_inherit::seed(&mut ctx, &v));
            assert_eq!(state(&mut ctx), parent);
            // The child's console is its own to change (process.c doChild 534-550).
            assert!(SetConsoleCP(&mut ctx, 1252));
            assert!(SetConsoleOutputCP(&mut ctx, 1252));
            assert!(SetConsoleMode(&mut ctx, inp, 0x1f6 ^ 1));
            assert!(SetConsoleCursorPosition(&mut ctx, out, 0));
            assert!(FreeConsole(&mut ctx));
            // Not a description: no console.
            assert!(!super::console_inherit::seed(&mut ctx, "1 2 3"));
            assert!(!super::console_inherit::seed(
                &mut ctx,
                &v.replace("1 7 3", "1 900 3")
            ));
            assert_eq!(GetConsoleCP(&mut ctx), 0);
        },
    );
}

/// CreateProcess passes the console to a child that attaches to it, and none with
/// DETACHED_PROCESS.
#[test]
fn create_process_passes_the_console() {
    in_own_process(
        concat!(module_path!(), "::create_process_passes_the_console"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32coninherit");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(|_exe| {
                let mut cmd = std::process::Command::new("sh");
                cmd.args([
                    "-c",
                    r#"[ "$THESEUS_CONSOLE" = new ] && exit 5; [ -n "$THESEUS_CONSOLE" ] && exit 7; exit 9"#,
                ]);
                Some(cmd)
            });
            assert!(AllocConsole(&mut ctx));
            let run = |ctx: &mut runtime::Context, flags: u32| -> u32 {
                for (i, &b) in b"prog.exe\0".iter().enumerate() {
                    ctx.memory.write::<u8>(0x2000 + i as u32, b);
                }
                assert!(CreateProcessA(
                    ctx, 0, 0x2000, 0, 0, false, flags, 0, 0, 0, 0x3000
                ));
                let hp = ctx.memory.read::<u32>(0x3000);
                assert_eq!(
                    WaitForSingleObject(ctx, crate::HANDLE::from_raw(hp), 10_000),
                    0
                );
                assert!(GetExitCodeProcess(ctx, hp, 0x3100));
                ctx.memory.read::<u32>(0x3100)
            };
            assert_eq!(run(&mut ctx, 0), 7, "attached: the console passed");
            assert_eq!(run(&mut ctx, 0x8), 9, "DETACHED_PROCESS: none");
            assert!(FreeConsole(&mut ctx));
            // (Wine: CONSOLE_HANDLE_ALLOC, a console of its own for a console program.)
            assert_eq!(run(&mut ctx, 0), 5, "no console: a new one");
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
