// SPDX-License-Identifier: Apache-2.0
//! ReplaceFile when a mapping holds the replacement: testdata/replace_more.wine.txt.
// provenance: clean (expected values: the recording)

use runtime::Context;

use super::{test_tmpdir::fresh_dir, *};
use crate::{
    Ptr,
    test_util::{context, in_own_process},
};

const RECORDED: &str = include_str!("testdata/replace_more.wine.txt");

const GENERIC_READ_WRITE: u32 = 0xc000_0000;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;

fn put(ctx: &mut Context, addr: u32, name: &str) -> Ptr<u8> {
    let mut bytes = name.as_bytes().to_vec();
    bytes.push(0);
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &bytes));
    Ptr::new(addr)
}

fn text(name: &str) -> String {
    std::fs::read_to_string(name).unwrap_or_else(|_| "-".to_string())
}

/// ReplaceFile of old.txt by new.txt while only a mapping with `protect` holds new.txt.
fn replace(ctx: &mut Context, protect: u32) -> String {
    for (name, data) in [("old.txt", "old"), ("new.txt", "new"), ("bak.txt", "bak")] {
        std::fs::write(name, data).unwrap();
    }
    let new = put(ctx, 0x2100, "new.txt");
    let file = CreateFileA(
        ctx,
        new,
        GENERIC_READ_WRITE,
        7,
        Ptr::new(0),
        Ok(CreationDisposition::OPEN_EXISTING),
        0,
        0,
    );
    assert!(!file.is_invalid());
    let mapping = CreateFileMappingA(ctx, file, 0, protect, 0, 0, 0);
    assert!(!mapping.is_null());
    assert!(CloseHandle(ctx, file));
    let old = put(ctx, 0x2000, "old.txt");
    let new = put(ctx, 0x2100, "new.txt");
    set_last_error(0xdead_beef);
    let ok = ReplaceFileA(ctx, old, new, Ptr::new(0), 0, 0, 0);
    let error = if ok { 0 } else { last_error() };
    assert!(CloseHandle(ctx, mapping));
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

#[test]
fn a_replacement_held_by_a_mapping() {
    in_own_process(
        concat!(module_path!(), "::a_replacement_held_by_a_mapping"),
        || {
            let dir = fresh_dir("winapi-replace-mapped");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let mut wrong = Vec::new();
            for (name, protect) in [
                ("new_mapped_read", PAGE_READONLY),
                ("new_mapped_write", PAGE_READWRITE),
            ] {
                let got = replace(&mut ctx, protect);
                let want = RECORDED
                    .lines()
                    .filter_map(|l| l.split_once(": "))
                    .find(|(n, _)| *n == name)
                    .map(|(_, want)| want)
                    .unwrap();
                if got != want {
                    wrong.push(format!("{name}: got {got}, recorded {want}"));
                }
            }
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(dir);
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        },
    );
}
