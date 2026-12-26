//! What a cursor from LoadCursorFromFile is good for: testdata/file_cursor.wine.txt, the output of
//! deusex-web's tools/wineprobe/user32_file_cursor.c under Wine 12.
//!
//! These gaps are older than the branch the tests were written for, so they are ignored until
//! their ticket is done: `cargo test -p winapi --lib tests_file_cursor_use -- --ignored`.

use runtime::Context;

use crate::{
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const RECORDING: &str = include_str!("testdata/file_cursor.wine.txt");
const NAME: u32 = 0x1_0000;
const INFO: u32 = 0x1_0400;
const BITMAP: u32 = 0x1_0500;
const IMAGE_ICON: u32 = 1;
const IMAGE_CURSOR: u32 = 2;
const LR_COPYDELETEORG: u32 = 8;

/// in_own_process for tests that are ignored: the process runs an ignored test too.
fn ignored_in_own_process(test: &str, f: impl FnOnce()) {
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

/// The recorded file: 32 by 32, one bit a pixel, hot spot 5,6.
fn file() -> Vec<u8> {
    let mut c = super::cursor_file_tests::cur();
    c[12] = 6;
    c
}

/// Compares `lines` with those of the same names in the recording.
fn compare(lines: &[String]) {
    let mut wrong = Vec::new();
    for line in lines {
        let (what, _) = line.split_once(": ").unwrap();
        let verb = |l: &str| l.split_once(": ").map(|(_, v)| v.starts_with("info"));
        let want = RECORDING
            .lines()
            .find(|l| l.split_once(": ").is_some_and(|(w, _)| w == what) && verb(l) == verb(line))
            .unwrap();
        if line != want {
            wrong.push(format!("{line}, recorded {want}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {}: {wrong:#?}",
        wrong.len(),
        lines.len()
    );
}

fn with_cursor(name: &str, body: fn(&mut Context, u32) -> Vec<String>) {
    ignored_in_own_process(name, || {
        let dir = std::env::temp_dir().join(format!("curfile-use-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let mut ctx = context_of(0x40_0000);
        let ctx = &mut ctx;
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
        std::fs::write("good.cur", file()).unwrap();
        crate::guest::write_bytes(&mut ctx.memory, NAME, b"good.cur\0");
        let cursor = LoadCursorFromFileA(ctx, NAME);
        assert_ne!(cursor, 0);
        let lines = body(ctx, cursor);
        let _ = std::fs::remove_dir_all(&dir);
        compare(&lines);
    });
}

fn info(ctx: &mut Context, what: &str, cursor: u32) -> String {
    set_last_error(0xabc);
    if !GetIconInfo(ctx, cursor, INFO) {
        return format!("{what}: info 0 error {}", last_error());
    }
    let [icon, x, y, mask, colour] = ctx.memory.read::<[u32; 5]>(INFO);
    crate::gdi32::GetObjectA(ctx, crate::gdi32::HGDIOBJ::from_raw(mask), 24, BITMAP);
    let [_, w, h] = ctx.memory.read::<[i32; 3]>(BITMAP);
    let colour = u32::from(colour != 0);
    format!("{what}: info 1 icon {icon} hot {x},{y} mask {w}x{h} colour {colour}")
}

fn image(ctx: &mut Context, what: &str, cursor: u32, kind: u32, flags: u32) -> (u32, String) {
    set_last_error(0xabc);
    let copy = CopyImage(ctx, cursor, kind, 0, 0, flags);
    let result = if copy == 0 {
        format!("NULL error {}", last_error())
    } else if copy == cursor {
        "the same handle".to_string()
    } else {
        "a new handle".to_string()
    };
    (copy, format!("{what}: {result}"))
}

#[test]
#[ignore = "older gap: GetIconInfo knows no cursor from a file"]
fn get_icon_info_of_a_file_cursor() {
    with_cursor(
        concat!(module_path!(), "::get_icon_info_of_a_file_cursor"),
        |ctx, cursor| {
            let copy = CopyIcon(ctx, cursor);
            vec![info(ctx, "the cursor", cursor), info(ctx, "CopyIcon", copy)]
        },
    );
}

#[test]
#[ignore = "older gap: CopyImage knows no cursor from a file"]
fn copy_image_of_a_file_cursor() {
    with_cursor(
        concat!(module_path!(), "::copy_image_of_a_file_cursor"),
        |ctx, cursor| {
            let (copy, first) = image(ctx, "CopyImage 0x0", cursor, IMAGE_CURSOR, 0);
            let copied = info(ctx, "CopyImage 0x0", copy);
            let (_, icon) = image(ctx, "CopyImage as an icon", cursor, IMAGE_ICON, 0);
            let what = "CopyImage LR_COPYDELETEORG";
            let (_, moved) = image(ctx, what, cursor, IMAGE_CURSOR, LR_COPYDELETEORG);
            vec![first, copied, icon, moved]
        },
    );
}

#[test]
#[ignore = "older gap: DestroyCursor leaves a cursor from a file usable"]
fn a_destroyed_file_cursor() {
    with_cursor(
        concat!(module_path!(), "::a_destroyed_file_cursor"),
        |ctx, cursor| {
            set_last_error(0xabc);
            let destroyed = DestroyCursor(ctx, cursor);
            assert_eq!(destroyed, 1);
            set_last_error(0xabc);
            let copy = CopyIcon(ctx, cursor);
            let copied = match copy {
                0 => format!("NULL error {}", last_error()),
                _ => "a handle error 0".to_string(),
            };
            let (_, imaged) = image(
                ctx,
                "CopyImage of a destroyed cursor",
                cursor,
                IMAGE_CURSOR,
                0,
            );
            let again = DestroyCursor(ctx, cursor);
            vec![
                info(ctx, "a destroyed cursor", cursor),
                format!("CopyIcon of a destroyed cursor: {copied}"),
                imaged,
                format!("DestroyCursor again: {again}"),
            ]
        },
    );
}
