//! Which file FindExecutable finds: the cases of shell32/testdata/find_executable.wine.txt, one test for
//! each of its headings but the last. The recording is the output of deusex-web's
//! tools/wineprobe/shell32_find_executable.c under Wine 12; its first comment explains the cases.
//! Its last heading, screen savers, isn't replayed: whether a .scr has a program depends on the file
//! types a system has registered, and Windows registers that one.

use runtime::Context;

use super::FindExecutableA;

const RECORDING: &str = include_str!("shell32/testdata/find_executable.wine.txt");
const NAME: u32 = 0x1_0000;
const DIR: u32 = 0x1_0400;
const OUT: u32 = 0x1_0800;

/// Runs the cases under `heading` and compares each answer with the recorded one.
fn replay(name: &str, heading: &'static str) {
    crate::test_util::in_own_process(name, || {
        let root = std::env::temp_dir().join(format!("winapi-findexe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for place in ["cwd", "given", "own", "path"] {
            std::fs::create_dir_all(root.join(place)).unwrap();
        }
        std::env::set_current_dir(&root).unwrap();
        let mut ctx = crate::test_util::context_of(0x20_0000);
        let ctx = &mut ctx;
        crate::kernel32::init_state(0x40_0000, 0..0);
        crate::kernel32::GetCurrentDirectoryA(ctx, 260, crate::Ptr::new(OUT));
        let base = ctx.memory.read_str(OUT).to_string();
        let base = base.trim_end_matches('\\').to_string();
        let cwd = format!("{base}\\cwd\0");
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            NAME,
            cwd.as_bytes()
        ));
        assert!(crate::kernel32::SetCurrentDirectoryA(
            ctx,
            crate::Ptr::new(NAME)
        ));
        crate::kernel32::env_set("PATH", Some(format!("C:\\elsewhere;{base}\\path")));
        let exe = runtime::ModuleData {
            name: "program.exe",
            path: Box::leak(format!("{base}\\own\\program.exe").into_boxed_str()),
            base: 0x40_0000,
            size: 0x1000,
            entry: 0,
            is_dll: false,
            exports: &[],
            ordinals: &[],
            imports: &[],
            resources: 0..0,
            blocks: &[],
            funcs: &[],
            init: |_, _, _| {},
        };
        crate::modules::set_modules_for_tests(&[Box::leak(Box::new(exe))]);

        let mut wrong = Vec::new();
        let mut cases = 0;
        let mut lines = RECORDING
            .lines()
            .skip_while(|line| *line != heading)
            .skip(1)
            .take_while(|line| !line.starts_with("=="));
        while let Some(line) = lines.next() {
            let case = line.strip_prefix("case ").unwrap();
            let want = lines.next().unwrap();
            let got = run(ctx, &root, &base, case);
            cases += 1;
            if got != want {
                wrong.push(format!("{case}: {got}, recorded {want}"));
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        assert_ne!(cases, 0);
        assert!(wrong.is_empty(), "{} of {cases}: {wrong:#?}", wrong.len());
    });
}

/// One case: its answer as the recording has it.
fn run(ctx: &mut Context, root: &std::path::Path, base: &str, case: &str) -> String {
    let (name, rest) = case.split_once(": ").unwrap();
    let mut given = 0;
    let mut files = Vec::new();
    for word in rest.split(' ') {
        if word == "+dir" {
            given = DIR;
        } else {
            let file = root.join(word);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, b"").unwrap();
            files.push(file);
        }
    }
    for (at, text) in [
        (NAME, name),
        (DIR, format!("{base}\\given").as_str()),
        (OUT, "your word"),
    ] {
        crate::guest::write_bytes(&mut ctx.memory, at, format!("{text}\0").as_bytes());
    }
    let found = FindExecutableA(ctx, NAME, given, OUT).min(33);
    let result = ctx.memory.read_str(OUT).to_string();
    for file in files {
        std::fs::remove_file(&file).unwrap();
        let place = file.parent().unwrap();
        if place.ends_with("sub") && place.read_dir().unwrap().next().is_none() {
            std::fs::remove_dir(place).unwrap();
        }
    }
    match result.strip_prefix(&format!("{base}\\")) {
        Some(place) => format!("{found} {place}"),
        None => format!("{found} [{result}]"),
    }
}

#[test]
fn the_bare_name_and_cmd() {
    replay(
        concat!(module_path!(), "::the_bare_name_and_cmd"),
        "== the bare name and .cmd",
    );
}

#[test]
fn cmd_in_an_earlier_place() {
    replay(
        concat!(module_path!(), "::cmd_in_an_earlier_place"),
        "== .cmd in the first place, another extension in a later one",
    );
}

#[test]
fn the_programs_own_directory() {
    replay(
        concat!(module_path!(), "::the_programs_own_directory"),
        "== the program's own directory",
    );
}

#[test]
fn a_name_with_a_directory() {
    replay(
        concat!(module_path!(), "::a_name_with_a_directory"),
        "== a name with a directory",
    );
}
