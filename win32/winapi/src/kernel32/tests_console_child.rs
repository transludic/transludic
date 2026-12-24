//! Which children start with a console (console_inherit.rs). Expected behaviour from Wine:
//! dlls/kernel32/tests/console.c with_console_tests (a GUI child gets no console whatever the
//! flags: [0]-[17]; a CUI child with flags 0 gets its parent's: [24]; CREATE_NEW_CONSOLE and
//! CREATE_NO_WINDOW give it one of its own: [20], [21], [23]; DETACHED_PROCESS, with or without
//! CREATE_NO_WINDOW, none: [19], [22]); dlls/kernelbase/process.c create_process_params (and a
//! new one from a parent without a console: CONSOLE_HANDLE_ALLOC),
//! dlls/ntdll/unix/env.c create_startup_info and dlls/kernelbase/console.c init_console (the
//! console goes to an IMAGE_SUBSYSTEM_WINDOWS_CUI image only). A long console title must not stop
//! CreateProcess (it succeeds on Windows).

use super::console_inherit::{NEW, TITLE_MAX, VAR, for_child, seed};
use super::*;
use crate::test_util::{context, context_with, in_own_process};

/// Where the tests' exe headers go (inside context()'s 64 KiB, clear of its stack and strings).
const BASE: u32 = 0xa000;
const IMAGE_SUBSYSTEM_WINDOWS_GUI: u16 = 2;
const IMAGE_SUBSYSTEM_WINDOWS_CUI: u16 = 3;

/// An exe's headers at `base`, as far as its subsystem: MZ, e_lfanew, the PE signature, a file
/// header without sections and a PE32 optional header with SizeOfImage and Subsystem.
fn pe_header(memory: &mut runtime::Memory, base: u32, subsystem: u16) {
    memory.write::<u16>(base, 0x5a4d);
    memory.write::<u32>(base + 0x3c, 0x80);
    let nt = base + 0x80;
    memory.write::<u32>(nt, 0x4550);
    memory.write::<u16>(nt + 4, 0x14c); // Machine: i386
    memory.write::<u16>(nt + 6, 0); // NumberOfSections
    memory.write::<u16>(nt + 20, 0xe0); // SizeOfOptionalHeader
    memory.write::<u16>(nt + 24, 0x10b); // Magic: PE32
    memory.write::<u32>(nt + 24 + 56, 0x1000); // SizeOfImage
    memory.write::<u16>(nt + 24 + 68, subsystem);
}

/// The console a parent with output code page 850 passes to a child that attaches to it.
fn parents_console(ctx: &mut runtime::Context) -> String {
    assert!(AllocConsole(ctx));
    assert!(SetConsoleOutputCP(ctx, 850));
    let v = for_child(0).expect("the console passed");
    assert!(FreeConsole(ctx));
    v
}

/// A faked! site of kind "differs" whose text starts with `what` was hit.
fn soft_hit(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|(kind, _, w, _)| *kind == "differs" && w.starts_with(what))
}

/// CreateProcessA("prog.exe") with `flags` (the spawner set): the child's exit code.
fn run(ctx: &mut runtime::Context, flags: u32) -> u32 {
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
}

/// A GUI program started by a parent with a console has none (its own AllocConsole works); a
/// console program gets the parent's; an exe whose headers can't be read gets none.
#[test]
fn only_a_console_program_inherits_the_console() {
    in_own_process(
        concat!(
            module_path!(),
            "::only_a_console_program_inherits_the_console"
        ),
        || {
            let mut ctx = context();
            init_state(BASE, 0..0);
            let v = parents_console(&mut ctx);
            // SAFETY: this child process runs only this test, on one thread.
            unsafe { envvar::set_var(VAR, &v) };

            pe_header(&mut ctx.memory, BASE, IMAGE_SUBSYSTEM_WINDOWS_GUI);
            seed_inherited_console(&mut ctx);
            assert_eq!(GetConsoleOutputCP(&mut ctx), 0, "a GUI program: no console");
            assert!(AllocConsole(&mut ctx), "a GUI program's own AllocConsole");
            assert!(FreeConsole(&mut ctx));

            pe_header(&mut ctx.memory, BASE, IMAGE_SUBSYSTEM_WINDOWS_CUI);
            seed_inherited_console(&mut ctx);
            assert_eq!(
                GetConsoleOutputCP(&mut ctx),
                850,
                "a console program: the parent's"
            );
            assert!(FreeConsole(&mut ctx));

            ctx.memory.write::<u16>(BASE, 0);
            seed_inherited_console(&mut ctx);
            assert_eq!(GetConsoleOutputCP(&mut ctx), 0, "no headers: no console");
            assert!(soft_hit("inherited console: the exe's PE headers"));
        },
    );
}

/// Under strict mode, CREATE_NEW_CONSOLE and CREATE_NO_WINDOW start the child (passing "new"),
/// and a console program given "new" starts without a console, with a soft mark: no stop.
#[test]
fn new_console_flags_dont_stop_strict_mode() {
    in_own_process(
        concat!(module_path!(), "::new_console_flags_dont_stop_strict_mode"),
        || {
            // SAFETY: this child process runs only this test, on one thread, before any read.
            unsafe { envvar::set_var("THESEUS_STRICT", "1") };
            assert!(crate::faked::strict());
            let dir = super::test_tmpdir::fresh_dir("winapi-k32conchild");
            let mut ctx = context();
            init_state(BASE, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(|_exe| {
                let mut cmd = std::process::Command::new("sh");
                cmd.args(["-c", r#"[ "$THESEUS_CONSOLE" = new ] && exit 5; exit 9"#]);
                Some(cmd)
            });
            assert_eq!(run(&mut ctx, 0x10), 5, "CREATE_NEW_CONSOLE");
            assert_eq!(run(&mut ctx, 0x0800_0000), 5, "CREATE_NO_WINDOW");
            assert_eq!(run(&mut ctx, 0x0800_0010), 5, "both");
            assert_eq!(
                run(&mut ctx, 0x0800_0008),
                9,
                "DETACHED_PROCESS | CREATE_NO_WINDOW"
            );
            assert_eq!(run(&mut ctx, 0), 5, "no console here: a new one");

            // SAFETY: as above.
            unsafe { envvar::set_var(VAR, NEW) };
            pe_header(&mut ctx.memory, BASE, IMAGE_SUBSYSTEM_WINDOWS_GUI);
            seed_inherited_console(&mut ctx);
            assert!(
                !soft_hit("CreateProcess CREATE_NEW_CONSOLE"),
                "a GUI program: as Windows"
            );
            pe_header(&mut ctx.memory, BASE, IMAGE_SUBSYSTEM_WINDOWS_CUI);
            seed_inherited_console(&mut ctx);
            assert!(!super::console::exists());
            assert!(soft_hit(
                "CreateProcess CREATE_NEW_CONSOLE / CREATE_NO_WINDOW (or from a parent without"
            ));
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A console title too long for one environment string still lets CreateProcess start a child
/// that attaches; the child gets the title's first TITLE_MAX bytes.
#[test]
fn long_title_still_starts_the_child() {
    in_own_process(
        concat!(module_path!(), "::long_title_still_starts_the_child"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32contitle");
            let mut ctx = context_with(0x40000);
            init_state(BASE, 0..0);
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(|_exe| {
                let mut cmd = std::process::Command::new("sh");
                cmd.args(["-c", r#"[ -n "$THESEUS_CONSOLE" ] && exit 7; exit 9"#]);
                Some(cmd)
            });
            assert!(AllocConsole(&mut ctx));
            // 70000 bytes: twice that in hex is past Linux's 128 KiB for one environment string.
            const LEN: u32 = 70_000;
            for i in 0..LEN {
                ctx.memory.write::<u8>(0x10000 + i, b'T');
            }
            ctx.memory.write::<u8>(0x10000 + LEN, 0);
            assert!(SetConsoleTitleA(&mut ctx, 0x10000));
            assert_eq!(run(&mut ctx, 0), 7, "started, with the console");
            let v = for_child(0).expect("the console passed");
            assert!(v.len() + VAR.len() + 2 < 128 * 1024, "{}", v.len());
            assert!(soft_hit("inherited console: a title over 32767 bytes"));
            assert!(FreeConsole(&mut ctx));
            assert!(seed(&mut ctx, &v));
            assert_eq!(
                super::console::with_main(|c| c.title.clone()),
                Some(vec![b'T'; TITLE_MAX])
            );
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A program started through winapi::load (a single translated exe; run_x64) starts with the
/// console its parent passed, as one started through program::run does.
#[test]
fn load_seeds_the_inherited_console() {
    in_own_process(
        concat!(module_path!(), "::load_seeds_the_inherited_console"),
        || {
            let v = {
                let mut ctx = context();
                init_state(BASE, 0..0);
                parents_console(&mut ctx)
            };
            // SAFETY: this child process runs only this test, on one thread.
            unsafe { envvar::set_var(VAR, &v) };
            fn image(
                _regs: &mut runtime::Regs,
                memory: &mut runtime::Memory,
                mappings: &mut runtime::Mappings,
            ) {
                mappings.reserve(runtime::Mapping {
                    desc: "null page".to_string(),
                    addr: 0,
                    size: 0x1000,
                    section: false,
                });
                mappings.reserve(runtime::Mapping {
                    desc: "exe".to_string(),
                    addr: 0x40_0000,
                    size: 0x1000,
                    section: true,
                });
                pe_header(memory, 0x40_0000, IMAGE_SUBSYSTEM_WINDOWS_CUI);
            }
            fn entry(_ctx: &mut runtime::Context) -> runtime::Cont {
                panic!("the test exe's entry point never runs")
            }
            let exe = runtime::EXEData {
                image_base: 0x40_0000,
                resources: 0..0,
                blocks: runtime::CodeMap::EMPTY,
                funcs: runtime::CodeMap::EMPTY,
                init: image,
                entry_point: runtime::Cont(entry, 0),
            };
            let mut ctx = crate::load(&exe);
            assert_eq!(GetConsoleOutputCP(&mut ctx), 850);
        },
    );
}
