//! How many bytes of a file's mapping a view may ask for, and what becomes of changes nobody
//! flushed: testdata/view_sizes.wine.txt, the output of deusex-web's
//! tools/wineprobe/kernel32_view_sizes.c under Wine 12.
//!
//! These gaps are older than the branch the tests were written for, so they are ignored until
//! their ticket is done: `cargo test -p winapi --lib tests_view_sizes -- --ignored`.

use super::{
    CloseHandle, CreateFileA, CreateFileMappingA, CreationDisposition, FlushViewOfFile,
    GetLastError, MapViewOfFile, SetLastError, UnmapViewOfFile,
};
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

const RECORDING: &str = include_str!("testdata/view_sizes.wine.txt");
const PATH: u32 = 0x2_0000;

/// in_own_process for tests that are ignored: the process runs an ignored test too.
pub(crate) fn ignored_in_own_process(test: &str, f: impl FnOnce()) {
    const NAME: &str = "THESEUS_OWN_PROCESS_TEST";
    if std::env::var_os(NAME).is_some() {
        return in_own_process(test, f);
    }
    let test = test.strip_prefix("winapi::").unwrap_or(test);
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--ignored", "--nocapture"])
        .env(NAME, test)
        .env("THESEUS_OWN_PROCESS_PARENT", std::process::id().to_string())
        .env("THESEUS_HEADLESS", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

/// A guest, the host's path of its C:\TEMP\view.bin, and the directory to remove at the end.
pub(super) fn guest() -> (runtime::Context, std::path::PathBuf, std::path::PathBuf) {
    let mut ctx = context();
    ctx.memory = runtime::Memory::leak_new(0x40_0000);
    ctx.memory.null_page = true;
    let dir = super::test_tmpdir::fresh_dir("winapi-viewsize");
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    crate::kernel32::init_state(0, 0..0);
    {
        let mut m = crate::kernel32::mappings();
        m.set_limit(0x40_0000);
        m.reserve_at("null".into(), 0, 0x1_0000);
    }
    let host = dir.join("TEMP").join("view.bin");
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        PATH,
        b"C:\\TEMP\\view.bin\0"
    ));
    (ctx, host, dir)
}

/// The file and its mapping.
pub(super) fn map(ctx: &mut runtime::Context, max: u32, protection: u32) -> (HANDLE, HANDLE) {
    let file = CreateFileA(
        ctx,
        Ptr::new(PATH),
        0xc000_0000,
        3,
        Ptr::new(0),
        Ok(CreationDisposition::OPEN_EXISTING),
        0x80,
        0,
    );
    assert_ne!(file.to_raw(), u32::MAX);
    let mapping = CreateFileMappingA(ctx, file, 0, protection, 0, max, 0);
    assert_ne!(mapping.to_raw(), 0);
    (file, mapping)
}

fn number(text: &str) -> u32 {
    match text.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).unwrap(),
        None => text.parse().unwrap(),
    }
}

#[test]
#[ignore = "older gap: a view larger than its mapping"]
fn a_view_no_larger_than_its_mapping() {
    ignored_in_own_process(
        concat!(module_path!(), "::a_view_no_larger_than_its_mapping"),
        || {
            let (mut ctx, host, dir) = guest();
            let ctx = &mut ctx;
            let mut wrong = Vec::new();
            let mut cases = 0;
            for line in RECORDING.lines().filter(|l| l.starts_with("file ")) {
                let (case, want) = line.split_once(": ").unwrap();
                let words: Vec<&str> = case.split(' ').collect();
                let [size, max, protection, access, offset, bytes] =
                    [1, 3, 5, 7, 9, 11].map(|i| number(words[i]));
                std::fs::write(&host, vec![b'a'; size as usize]).unwrap();
                let (file, mapping) = map(ctx, max, protection);
                SetLastError(ctx, 0);
                let view = MapViewOfFile(ctx, mapping, access, 0, offset, bytes);
                let got = if view != 0 {
                    assert!(UnmapViewOfFile(ctx, view));
                    "a view error 0".to_string()
                } else {
                    format!("NULL error {}", GetLastError(ctx))
                };
                CloseHandle(ctx, mapping);
                CloseHandle(ctx, file);
                cases += 1;
                if got != want {
                    wrong.push(format!("{case}: {got}, recorded {want}"));
                }
            }
            let _ = std::fs::remove_dir_all(&dir);
            assert_ne!(cases, 0);
            assert!(wrong.is_empty(), "{} of {cases}: {wrong:#?}", wrong.len());
        },
    );
}

/// The byte at `offset` of a 0x2800-byte file after a view of `bytes` bytes changed it there.
fn changed(bytes: u32, offset: u32, flush: bool) -> char {
    let (mut ctx, host, dir) = guest();
    let ctx = &mut ctx;
    std::fs::write(&host, vec![b'a'; 0x2800]).unwrap();
    let (file, mapping) = map(ctx, 0, 0x04);
    let view = MapViewOfFile(ctx, mapping, 0x02, 0, 0, bytes);
    assert_ne!(view, 0);
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        view + offset,
        b"X"
    ));
    if flush {
        assert!(FlushViewOfFile(ctx, view, 0));
    }
    assert!(UnmapViewOfFile(ctx, view));
    CloseHandle(ctx, mapping);
    CloseHandle(ctx, file);
    let after = std::fs::read(&host).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    char::from(after[offset as usize])
}

/// What the recording has for `case`.
fn recorded(case: &str) -> char {
    RECORDING
        .lines()
        .find_map(|l| l.strip_prefix(case)?.strip_prefix(": "))
        .and_then(|value| value.chars().next())
        .unwrap()
}

#[test]
#[ignore = "older gap: changes not flushed are lost when the view is unmapped"]
fn changes_not_flushed_reach_the_file() {
    ignored_in_own_process(
        concat!(module_path!(), "::changes_not_flushed_reach_the_file"),
        || {
            assert_eq!(
                changed(0, 0x100, false),
                recorded("unmapped without a flush")
            );
        },
    );
}

#[test]
#[ignore = "older gap: only the bytes asked for are written, not their whole page"]
fn a_change_in_the_views_last_page_reaches_the_file() {
    ignored_in_own_process(
        concat!(
            module_path!(),
            "::a_change_in_the_views_last_page_reaches_the_file"
        ),
        || {
            assert_eq!(
                changed(0x10, 0x100, true),
                recorded("a view of 0x10 bytes, changed at 0x100, flushed")
            );
        },
    );
}
