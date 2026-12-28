// SPDX-License-Identifier: Apache-2.0
//! ReplaceFile when the replaced file or the backup file is open or mapped, and opens of an
//! image-mapped file that ask for two refused things at once: testdata/file_replace.wine.txt.
// provenance: clean (expected values: the recording)

use super::test_tmpdir::fresh_dir;
use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const RECORDED: &str = include_str!("testdata/file_replace.wine.txt");

const READ: u32 = 0x8000_0000;
const WRITE: u32 = 0x4000_0000;
const DELETE_ON_CLOSE: u32 = 0x0400_0000;
const PAGE_READONLY: u32 = 0x02;
const SEC_IMAGE: u32 = 0x0100_0000;

fn setup() -> Context {
    let ctx = context();
    init_state(0x40_0000, 0..0);
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    ctx
}

fn put(ctx: &mut Context, addr: u32, name: &str) -> Ptr<u8> {
    let mut bytes = name.as_bytes().to_vec();
    bytes.push(0);
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &bytes));
    Ptr::new(addr)
}

fn open(
    ctx: &mut Context,
    name: &str,
    access: u32,
    share: u32,
    disposition: CreationDisposition,
    flags: u32,
) -> crate::HANDLE {
    let name = put(ctx, 0x2000, name);
    set_last_error(0xdead_beef);
    CreateFileA(
        ctx,
        name,
        access,
        share,
        Ptr::new(0),
        Ok(disposition),
        flags,
        0,
    )
}

/// A read-only mapping of `name`, its file handle closed again.
fn map(ctx: &mut Context, name: &str, share: u32, image: u32) -> crate::HANDLE {
    let h = open(
        ctx,
        name,
        READ,
        share,
        CreationDisposition::OPEN_EXISTING,
        0,
    );
    assert!(!h.is_invalid());
    let m = CreateFileMappingA(ctx, h, 0, PAGE_READONLY | image, 0, 0, 0);
    assert!(!m.is_null());
    assert!(CloseHandle(ctx, h));
    m
}

fn text(name: &str) -> String {
    std::fs::read_to_string(name).unwrap_or_else(|_| "-".to_string())
}

/// The busy file, its handle's access and sharing, whether a mapping holds it in the handle's
/// place, and whether a backup is named.
fn replace(
    ctx: &mut Context,
    (busy, access, share, mapped, backup): (&str, u32, u32, bool, bool),
) -> String {
    for (name, data) in [("old.txt", "old"), ("new.txt", "new"), ("bak.txt", "bak")] {
        std::fs::write(name, data).unwrap();
    }
    let held = if mapped {
        map(ctx, busy, share, 0)
    } else {
        open(
            ctx,
            busy,
            access,
            share,
            CreationDisposition::OPEN_EXISTING,
            0,
        )
    };
    assert!(!held.is_invalid());
    let old = put(ctx, 0x2000, "old.txt");
    let new = put(ctx, 0x2100, "new.txt");
    let bak = put(ctx, 0x2200, "bak.txt");
    let bak = if backup { bak } else { Ptr::new(0) };
    set_last_error(0xdead_beef);
    let ok = ReplaceFileA(ctx, old, new, bak, 0, 0, 0);
    let error = if ok { 0 } else { last_error() };
    assert!(CloseHandle(ctx, held));
    let row = format!(
        "ret={} error={error} old={} new={} bak={}",
        i32::from(ok),
        text("old.txt"),
        text("new.txt"),
        text("bak.txt")
    );
    for name in ["old.txt", "new.txt", "bak.txt"] {
        let _ = std::fs::remove_file(name);
    }
    row
}

/// An open of a file an image mapping holds.
fn image(
    ctx: &mut Context,
    (access, disposition, flags): (u32, CreationDisposition, u32),
) -> String {
    std::fs::write("image.bin", b"0123456789").unwrap();
    let m = map(ctx, "image.bin", 0, SEC_IMAGE);
    let h = open(ctx, "image.bin", access, 7, disposition, flags);
    let error = if h.is_invalid() { last_error() } else { 0 };
    if !h.is_invalid() {
        CloseHandle(ctx, h);
    }
    assert!(CloseHandle(ctx, m));
    let _ = std::fs::remove_file("image.bin");
    format!("opened={} error={error}", i32::from(!h.is_invalid()))
}

/// Runs the recorded rows whose name starts with `prefix`, or one of them, and names every one
/// that comes out differently.
fn check(prefix: &[&str], run: impl Fn(&mut Context, &str) -> String) {
    let dir = fresh_dir("winapi-replace-file");
    let mut ctx = setup();
    let mut wrong = Vec::new();
    let mut rows = 0;
    for (name, want) in RECORDED
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(": "))
        .filter(|(name, _)| prefix.iter().any(|p| name.starts_with(p)))
    {
        rows += 1;
        let got = run(&mut ctx, name);
        if got != want {
            wrong.push(format!("{name}: got {got}, recorded {want}"));
        }
    }
    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    assert_ne!(rows, 0);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn replacing_a_file_that_is_open_or_mapped() {
    in_own_process(
        concat!(module_path!(), "::replacing_a_file_that_is_open_or_mapped"),
        || {
            check(&["free", "replaced_"], |ctx, name| {
                let case = match name {
                    "free" => ("old.txt", READ, 7, true, true),
                    "replaced_open_no_delete" => ("old.txt", READ, 3, false, false),
                    "replaced_open_no_delete_backup" => ("old.txt", READ, 3, false, true),
                    "replaced_open_share_all" => ("old.txt", READ, 7, false, false),
                    "replaced_open_share_all_backup" => ("old.txt", READ, 7, false, true),
                    "replaced_open_writer_share_rw" => ("old.txt", WRITE, 3, false, false),
                    "replaced_mapped" => ("old.txt", READ, 7, true, false),
                    _ => panic!("no case {name}"),
                };
                replace(ctx, case)
            });
        },
    );
}

#[test]
fn a_backup_file_in_use_is_not_overwritten() {
    in_own_process(
        concat!(module_path!(), "::a_backup_file_in_use_is_not_overwritten"),
        || {
            check(&["backup_"], |ctx, name| {
                let case = match name {
                    "backup_open_share_all" => ("bak.txt", READ, 7, false, true),
                    "backup_mapped" => ("bak.txt", READ, 7, true, true),
                    _ => panic!("no case {name}"),
                };
                replace(ctx, case)
            });
        },
    );
}

#[test]
fn opens_of_an_image_mapped_file() {
    in_own_process(
        concat!(module_path!(), "::opens_of_an_image_mapped_file"),
        || {
            check(&["image_"], |ctx, name| {
                use CreationDisposition as D;
                let case = match name {
                    "image_write_delete_on_close" => (WRITE, D::OPEN_EXISTING, DELETE_ON_CLOSE),
                    "image_read_delete_on_close" => (READ, D::OPEN_EXISTING, DELETE_ON_CLOSE),
                    "image_read_create_always" => (READ, D::CREATE_ALWAYS, 0),
                    "image_write_create_always" => (WRITE, D::CREATE_ALWAYS, 0),
                    _ => panic!("no case {name}"),
                };
                image(ctx, case)
            });
        },
    );
}
