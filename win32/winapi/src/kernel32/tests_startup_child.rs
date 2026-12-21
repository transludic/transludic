//! The STARTUPINFO a parent's CreateProcess passes its child (startinfo.rs): what the child's
//! GetStartupInfoA/W and PEB ProcessParameters report. Ported from Wine's
//! dlls/kernel32/tests/process.c:
//! - test_Startup 699-877: the child's GetStartupInfoA fields are the parent's STARTUPINFO's;
//!   a NULL lpDesktop is the parent's own (735-757); an empty lpDesktop or lpTitle stays an
//!   empty string, not NULL (771-793, 845-868);
//! - test_std_handle_inheritance 3691-3724: HATTR_DANGLING (nothing_cui[8], nothing_gui[10]: with
//!   bInheritHandles the STARTF_USESTDHANDLES values reach StartupInfoA, StartupInfoW and the
//!   TEB's parameters as they were; nothing_cui[9]: the SetStdHandle values reach the parameters,
//!   StartupInfoA's are INVALID_HANDLE_VALUE and StartupInfoW's untouched); nothing_gui[12-13]
//!   (without bInheritHandles a GUI child gets NULL) and detached_cui[5] (3581: DETACHED_PROCESS
//!   passes none of the parent's).
//!
//! Every test runs in its own process: the startup information is the process's.

use super::*;
use crate::Ptr;
use crate::kernel32;
use crate::test_util::{context_with, in_own_process};

const SI: u32 = 0x3000;
const OUT_A: u32 = 0x4000;
const OUT_W: u32 = 0x5000;
const TITLE: u32 = 0x2000;
const DESKTOP: u32 = 0x2100;
const EMPTY: u32 = 0x2200;
const STARTF_USESHOWWINDOW: u32 = 0x1;
const STARTF_USESTDHANDLES: u32 = 0x100;
const DETACHED_PROCESS: u32 = 0x8;
const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;

fn process() -> runtime::Context {
    let mut ctx = context_with(0x800_0000);
    kernel32::init_state(0, 0..0);
    kernel32::mappings().alloc("test: page 0".into(), 0x1000);
    kernel32::lock().init_process(&mut ctx);
    for (at, s) in [
        (TITLE, &b"I'm the title string\0"[..]),
        (DESKTOP, b"winsta0\\default\0"),
        (EMPTY, b"\0"),
    ] {
        for (i, &b) in s.iter().enumerate() {
            ctx.memory.write::<u8>(at + i as u32, b);
        }
    }
    ctx
}

/// A STARTUPINFOA at SI: test_Startup's "not so simplistic" fields, with `desktop` and `title`.
fn startup(ctx: &mut runtime::Context, desktop: u32, title: u32) {
    let fields: [u32; 17] = [
        68,
        0,
        desktop,
        title,
        0x3434_3434,
        0x4545_4545,
        0x5656_5656,
        0x6767_6767,
        0x1212_1212,
        0x2323_2323,
        0xA55A,
        STARTF_USESHOWWINDOW,
        1, // wShowWindow SW_SHOWNORMAL, cbReserved2 0
        0,
        0,
        0,
        0,
    ];
    for (i, f) in fields.iter().enumerate() {
        ctx.memory.write::<u32>(SI + 4 * i as u32, *f);
    }
}

/// A STARTUPINFOA at SI with only cb, and STARTF_USESTDHANDLES with `std` when given.
fn std_startup(ctx: &mut runtime::Context, std: Option<[u32; 3]>) {
    for i in 0..17 {
        ctx.memory.write::<u32>(SI + 4 * i, 0);
    }
    ctx.memory.write::<u32>(SI, 68);
    if let Some(std) = std {
        ctx.memory.write::<u32>(SI + 44, STARTF_USESTDHANDLES);
        for (i, h) in std.iter().enumerate() {
            ctx.memory.write::<u32>(SI + 56 + 4 * i as u32, *h);
        }
    }
}

/// GetStartupInfoA and GetStartupInfoW into OUT_A and OUT_W, filled first as doChild fills them
/// (0xA0 and 0x50).
fn child_reads(ctx: &mut runtime::Context) {
    for i in 0..68 {
        ctx.memory.write::<u8>(OUT_A + i, 0xa0);
        ctx.memory.write::<u8>(OUT_W + i, 0x50);
    }
    GetStartupInfoA(ctx, Ptr::new(OUT_A));
    GetStartupInfoW(ctx, OUT_W);
}

fn u32_at(ctx: &runtime::Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

/// The PEB's ProcessParameters hStdInput, hStdOutput, hStdError (the child's [TEB] section).
fn params_std(ctx: &runtime::Context) -> [u32; 3] {
    let peb = u32_at(ctx, ctx.cpu.regs.fs_base + 0x30);
    let params = u32_at(ctx, peb + 0x10);
    [24, 28, 32].map(|o| u32_at(ctx, params + o))
}

#[test]
fn the_child_reports_the_parents_startup_info() {
    in_own_process(
        concat!(
            module_path!(),
            "::the_child_reports_the_parents_startup_info"
        ),
        || {
            let mut ctx = process();
            startup(&mut ctx, DESKTOP, TITLE);
            let v = super::startinfo::encode(&mut ctx, SI, false, 0, false);
            assert!(super::startinfo::seed(&mut ctx, &v, true), "{v}");
            child_reads(&mut ctx);
            for (out, wide) in [(OUT_A, false), (OUT_W, true)] {
                let s = |p: u32| -> String {
                    assert_ne!(p, 0, "a string given is not NULL");
                    if wide {
                        ctx.memory.read_wstr(p).to_string_lossy()
                    } else {
                        ctx.memory.read_str(p)
                    }
                };
                assert_eq!(u32_at(&ctx, out), 68, "cb");
                assert_eq!(s(u32_at(&ctx, out + 8)), "winsta0\\default", "lpDesktop");
                assert_eq!(s(u32_at(&ctx, out + 12)), "I'm the title string", "lpTitle");
                let numbers: Vec<u32> = (0..8).map(|i| u32_at(&ctx, out + 16 + 4 * i)).collect();
                assert_eq!(
                    numbers,
                    [
                        0x3434_3434,
                        0x4545_4545,
                        0x5656_5656,
                        0x6767_6767,
                        0x1212_1212,
                        0x2323_2323,
                        0xA55A,
                        STARTF_USESHOWWINDOW
                    ],
                    "dwX..dwFlags (wide {wide})"
                );
                assert_eq!(ctx.memory.read::<u16>(out + 48), 1, "wShowWindow");
            }
            // Without STARTF_USESTDHANDLES: StartupInfoA's handles are INVALID_HANDLE_VALUE,
            // StartupInfoW's untouched (process.c 3714-3720, ARG_STD).
            for i in 0..3 {
                assert_eq!(u32_at(&ctx, OUT_A + 56 + 4 * i), u32::MAX, "A handle {i}");
                assert_eq!(
                    u32_at(&ctx, OUT_W + 56 + 4 * i),
                    0x5050_5050,
                    "W handle {i}"
                );
            }
        },
    );
}

#[test]
fn empty_strings_stay_empty_and_a_null_desktop_is_the_parents() {
    in_own_process(
        concat!(
            module_path!(),
            "::empty_strings_stay_empty_and_a_null_desktop_is_the_parents"
        ),
        || {
            let mut ctx = process();
            // This process was started on winsta0\default.
            startup(&mut ctx, DESKTOP, TITLE);
            let v = super::startinfo::encode(&mut ctx, SI, false, 0, false);
            assert!(super::startinfo::seed(&mut ctx, &v, true));
            // Its child: lpDesktop NULL, lpTitle "".
            startup(&mut ctx, 0, EMPTY);
            let v = super::startinfo::encode(&mut ctx, SI, false, 0, false);
            assert!(super::startinfo::seed(&mut ctx, &v, true));
            child_reads(&mut ctx);
            let desktop = u32_at(&ctx, OUT_A + 8);
            assert_ne!(desktop, 0);
            assert_eq!(
                ctx.memory.read_str(desktop),
                "winsta0\\default",
                "the parent's"
            );
            let title = u32_at(&ctx, OUT_A + 12);
            assert_ne!(title, 0, "an empty title is a string");
            assert_eq!(ctx.memory.read_str(title), "");
            let title_w = u32_at(&ctx, OUT_W + 12);
            assert_ne!(title_w, 0);
            assert_eq!(ctx.memory.read::<u16>(title_w), 0);
            // A desktop "" is "" (771-793); a NULL title NULL here (Windows' "broken" answer).
            startup(&mut ctx, EMPTY, 0);
            let v = super::startinfo::encode(&mut ctx, SI, false, 0, false);
            assert!(super::startinfo::seed(&mut ctx, &v, true));
            child_reads(&mut ctx);
            let desktop = u32_at(&ctx, OUT_A + 8);
            assert_ne!(desktop, 0);
            assert_eq!(ctx.memory.read_str(desktop), "");
            assert_eq!(u32_at(&ctx, OUT_A + 12), 0);
        },
    );
}

#[test]
fn inherited_startupinfo_handles_keep_their_values() {
    in_own_process(
        concat!(
            module_path!(),
            "::inherited_startupinfo_handles_keep_their_values"
        ),
        || {
            let mut ctx = process();
            // nothing_cui[8] and nothing_gui[10]: ARG_STARTUPINFO | ARG_CP_INHERIT | H_DISK.
            for cui in [true, false] {
                std_startup(&mut ctx, Some([0x1081, 0x1082, 0]));
                let v = super::startinfo::encode(&mut ctx, SI, false, 0, true);
                assert!(super::startinfo::seed(&mut ctx, &v, cui));
                child_reads(&mut ctx);
                for out in [OUT_A, OUT_W] {
                    assert_eq!(u32_at(&ctx, out + 56), 0x1081, "hStdInput (cui {cui})");
                    assert_eq!(u32_at(&ctx, out + 60), 0x1082, "hStdOutput (cui {cui})");
                }
                assert_eq!(params_std(&ctx), [0x1081, 0x1082, 0], "TEB (cui {cui})");
            }
        },
    );
}

#[test]
fn set_std_handle_values_reach_the_parameters() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_std_handle_values_reach_the_parameters"
        ),
        || {
            let mut ctx = process();
            // nothing_cui[9]: ARG_STD | ARG_CP_INHERIT | H_DISK.
            assert!(SetStdHandle(&mut ctx, STD_INPUT_HANDLE, 0x1086));
            assert!(SetStdHandle(&mut ctx, STD_OUTPUT_HANDLE, 0x1087));
            std_startup(&mut ctx, None);
            let v = super::startinfo::encode(&mut ctx, SI, false, 0, true);
            assert!(super::startinfo::seed(&mut ctx, &v, true));
            child_reads(&mut ctx);
            assert_eq!(u32_at(&ctx, OUT_A + 56), u32::MAX, "StartupInfoA hStdInput");
            assert_eq!(
                u32_at(&ctx, OUT_A + 60),
                u32::MAX,
                "StartupInfoA hStdOutput"
            );
            assert_eq!(
                u32_at(&ctx, OUT_W + 56),
                0x5050_5050,
                "StartupInfoW untouched"
            );
            let [input, output, _] = params_std(&ctx);
            assert_eq!((input, output), (0x1086, 0x1087), "TEB");
            // detached_cui[5]: DETACHED_PROCESS passes none of the parent's.
            let v = super::startinfo::encode(&mut ctx, SI, false, DETACHED_PROCESS, true);
            assert!(super::startinfo::seed(&mut ctx, &v, true));
            assert_eq!(params_std(&ctx), [0; 3], "detached");
        },
    );
}

#[test]
fn without_inherit_a_gui_child_gets_null() {
    in_own_process(
        concat!(module_path!(), "::without_inherit_a_gui_child_gets_null"),
        || {
            let mut ctx = process();
            // nothing_gui[12]: ARG_STARTUPINFO | H_DISK.
            std_startup(&mut ctx, Some([0x10c0, 0x10c1, 0]));
            let v = super::startinfo::encode(&mut ctx, SI, false, 0, false);
            assert!(super::startinfo::seed(&mut ctx, &v, false));
            child_reads(&mut ctx);
            assert_eq!(u32_at(&ctx, OUT_A + 56), 0, "StartupInfoA hStdInput");
            assert_eq!(u32_at(&ctx, OUT_W + 60), 0, "StartupInfoW hStdOutput");
            assert_eq!(params_std(&ctx), [0; 3], "TEB");
            // nothing_gui[13]: ARG_STD | H_DISK.
            assert!(SetStdHandle(&mut ctx, STD_INPUT_HANDLE, 0x10c2));
            std_startup(&mut ctx, None);
            let v = super::startinfo::encode(&mut ctx, SI, false, 0, false);
            assert!(super::startinfo::seed(&mut ctx, &v, false));
            assert_eq!(params_std(&ctx), [0; 3], "TEB, ARG_STD");
            // Not a description: refused.
            assert!(!super::startinfo::seed(&mut ctx, "1 2 3", false));
            assert!(!super::startinfo::seed(
                &mut ctx,
                &v.replace(" -", " s12"),
                false
            ));
        },
    );
}

/// CreateProcess puts the description in the child's environment.
#[test]
fn create_process_passes_the_startup_info() {
    in_own_process(
        concat!(module_path!(), "::create_process_passes_the_startup_info"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32startchild");
            let mut ctx = process();
            std::fs::write(dir.join("prog.exe"), b"MZ").unwrap();
            set_spawner(|_exe| {
                let mut cmd = std::process::Command::new("sh");
                cmd.args([
                    "-c",
                    r#"case "$THESEUS_STARTUPINFO" in "1 34343434 45454545 "*) exit 7;; esac; exit 9"#,
                ]);
                Some(cmd)
            });
            for (i, &b) in b"prog.exe\0".iter().enumerate() {
                ctx.memory.write::<u8>(0x2800 + i as u32, b);
                ctx.memory.write::<u16>(0x2c00 + 2 * i as u32, b.into());
            }
            startup(&mut ctx, 0, 0);
            for wide in [false, true] {
                // A STARTUPINFOW's numbers are where a STARTUPINFOA's are.
                assert!(if wide {
                    CreateProcessW(&mut ctx, 0, 0x2c00, 0, 0, false, 0, 0, 0, SI, 0x2900)
                } else {
                    CreateProcessA(&mut ctx, 0, 0x2800, 0, 0, false, 0, 0, 0, SI, 0x2900)
                });
                let hp = ctx.memory.read::<u32>(0x2900);
                assert_eq!(
                    WaitForSingleObject(&mut ctx, crate::HANDLE::from_raw(hp), 10_000),
                    0
                );
                assert!(GetExitCodeProcess(&mut ctx, hp, 0x2a00));
                assert_eq!(
                    ctx.memory.read::<u32>(0x2a00),
                    7,
                    "dwX and dwY passed (wide {wide})"
                );
            }
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// A child's own start: seed_inherited_console reads its parent's description from VAR
/// (startinfo::seed_from_env) before the program runs.
#[test]
fn a_child_seeds_its_startup_info_from_the_environment() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_child_seeds_its_startup_info_from_the_environment"
        ),
        || {
            let mut ctx = process();
            startup(&mut ctx, DESKTOP, TITLE);
            let v = super::startinfo::encode(&mut ctx, SI, false, 0, false);
            // SAFETY: this child process runs only this test, on one thread.
            unsafe { envvar::set_var(super::startinfo::VAR, &v) };
            seed_inherited_console(&mut ctx);
            child_reads(&mut ctx);
            assert_eq!(u32_at(&ctx, OUT_A + 16), 0x3434_3434, "dwX");
            assert_eq!(
                ctx.memory.read_str(u32_at(&ctx, OUT_A + 12)),
                "I'm the title string",
                "lpTitle"
            );
        },
    );
}

/// The PEB's ProcessParameters address (PEB + 0x10).
fn params(ctx: &runtime::Context) -> u32 {
    let peb = u32_at(ctx, ctx.cpu.regs.fs_base + 0x30);
    u32_at(ctx, peb + 0x10)
}

/// The child's parameters hold the STARTUPINFO fields at their Windows offsets (Wine:
/// include/winternl.h; dlls/kernelbase/process.c create_process_params): dwX..dwFlags at +76,
/// wShowWindow at +108, WindowTitle at +112 and Desktop at +120 (Length without the NUL,
/// MaximumLength with it).
#[test]
fn the_parameters_hold_the_startup_fields() {
    in_own_process(
        concat!(module_path!(), "::the_parameters_hold_the_startup_fields"),
        || {
            let mut ctx = process();
            startup(&mut ctx, DESKTOP, TITLE);
            let v = super::startinfo::encode(&mut ctx, SI, false, 0, false);
            assert!(super::startinfo::seed(&mut ctx, &v, true));
            let p = params(&ctx);
            let numbers: Vec<u32> = (0..8).map(|i| u32_at(&ctx, p + 76 + 4 * i)).collect();
            assert_eq!(
                numbers,
                [
                    0x3434_3434,
                    0x4545_4545,
                    0x5656_5656,
                    0x6767_6767,
                    0x1212_1212,
                    0x2323_2323,
                    0xA55A,
                    STARTF_USESHOWWINDOW
                ]
            );
            assert_eq!(u32_at(&ctx, p + 108), 1, "wShowWindow");
            for (at, s) in [(112, "I'm the title string"), (120, "winsta0\\default")] {
                let len = 2 * s.len() as u16;
                assert_eq!(ctx.memory.read::<u16>(p + at), len, "{s}: Length");
                assert_eq!(
                    ctx.memory.read::<u16>(p + at + 2),
                    len + 2,
                    "{s}: MaximumLength"
                );
                let buf = u32_at(&ctx, p + at + 4);
                assert_eq!(ctx.memory.read_wstr(buf).to_string_lossy(), s);
            }
        },
    );
}

/// test_startupinfo (process.c 5569-5650): GetStartupInfoW reads the parameters as they are now,
/// GetStartupInfoA keeps its copy; STARTF_USESTDHANDLES in the parameters' dwFlags decides
/// whether GetStartupInfoW stores their handles. In a process with no parent STARTUPINFO too.
#[test]
fn startup_info_w_follows_the_parameters() {
    in_own_process(
        concat!(module_path!(), "::startup_info_w_follows_the_parameters"),
        || {
            for seeded in [false, true] {
                let mut ctx = process();
                if seeded {
                    startup(&mut ctx, DESKTOP, TITLE);
                    let v = super::startinfo::encode(&mut ctx, SI, false, 0, false);
                    assert!(super::startinfo::seed(&mut ctx, &v, true));
                }
                let p = params(&ctx);
                ctx.memory.write::<u32>(OUT_A + 56, 0x5678_0000);
                GetStartupInfoA(&mut ctx, Ptr::new(OUT_A));
                let (before_a_x, before_a_flags) =
                    (u32_at(&ctx, OUT_A + 16), u32_at(&ctx, OUT_A + 44));
                assert_eq!(
                    u32_at(&ctx, OUT_A + 56),
                    u32::MAX,
                    "A: INVALID_HANDLE_VALUE"
                );
                GetStartupInfoW(&mut ctx, OUT_W);
                let (before_w_x, before_w_flags) =
                    (u32_at(&ctx, OUT_W + 16), u32_at(&ctx, OUT_W + 44));

                ctx.memory.write::<u32>(p + 76, !u32_at(&ctx, p + 76));
                ctx.memory.write::<u32>(p + 24, !u32_at(&ctx, p + 24));
                GetStartupInfoA(&mut ctx, Ptr::new(OUT_A));
                assert_eq!(
                    u32_at(&ctx, OUT_A + 16),
                    before_a_x,
                    "A dwX is cached ({seeded})"
                );
                assert_eq!(u32_at(&ctx, OUT_A + 44), before_a_flags, "A dwFlags");
                assert_eq!(u32_at(&ctx, OUT_A + 56), u32::MAX, "A hStdInput");
                ctx.memory.write::<u32>(OUT_W + 56, 0x4321_0000);
                GetStartupInfoW(&mut ctx, OUT_W);
                assert_eq!(
                    u32_at(&ctx, OUT_W + 16),
                    !before_w_x,
                    "W dwX is not ({seeded})"
                );
                assert_eq!(
                    u32_at(&ctx, OUT_W + 56),
                    0x4321_0000,
                    "W hStdInput untouched"
                );

                ctx.memory
                    .write::<u32>(p + 104, u32_at(&ctx, p + 104) ^ STARTF_USESTDHANDLES);
                ctx.memory.write::<u32>(OUT_W + 56, 0x4321_0000);
                GetStartupInfoW(&mut ctx, OUT_W);
                assert_eq!(
                    u32_at(&ctx, OUT_W + 44),
                    before_w_flags ^ STARTF_USESTDHANDLES,
                    "W dwFlags ({seeded})"
                );
                assert_eq!(
                    u32_at(&ctx, OUT_W + 56),
                    u32_at(&ctx, p + 24),
                    "W hStdInput"
                );
                assert_ne!(u32_at(&ctx, OUT_W + 56), 0x4321_0000);
            }
        },
    );
}
