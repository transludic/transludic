//! A byte that a view sets back to what it was when the view was mapped, after the file changed:
//! testdata/view_set_back.wine.txt, the output of deusex-web's
//! tools/wineprobe/kernel32_view_set_back.c under Wine 12.

use super::tests_view_sizes::{guest, map};
use super::{FlushViewOfFile, MapViewOfFile, SetFilePointer, UnmapViewOfFile, WriteFile};
use crate::kernel32::MoveMethod;
use crate::test_util::in_own_process;
use crate::{HANDLE, Ptr};

const RECORDING: &str = include_str!("testdata/view_set_back.wine.txt");
const BUFFER: u32 = 0x2_1000;
const COUNT: u32 = 0x2_2000;

/// Byte 0 of a file of 16 `a` after `body` had the file and two writable views of it.
fn first_byte(body: fn(&mut runtime::Context, u32, [u32; 2])) -> String {
    let (mut ctx, host, dir) = guest();
    let ctx = &mut ctx;
    std::fs::write(&host, [b'a'; 16]).unwrap();
    let (file, mapping) = map(ctx, 0, 0x04);
    let views = [0; 2].map(|_: u32| MapViewOfFile(ctx, mapping, 0x02, 0, 0, 0));
    assert!(!views.contains(&0));
    body(ctx, file.to_raw(), views);
    let after = std::fs::read(&host).unwrap();
    for view in views {
        assert!(UnmapViewOfFile(ctx, view));
    }
    let _ = std::fs::remove_dir_all(&dir);
    char::from(after[0]).to_string()
}

/// Stores `value` in byte 0 of a view and flushes it.
fn store(ctx: &mut runtime::Context, view: u32, value: u8) {
    assert!(crate::guest::write_bytes(&mut ctx.memory, view, &[value]));
    assert!(FlushViewOfFile(ctx, view, 0));
}

fn recorded(case: &str) -> &'static str {
    RECORDING
        .lines()
        .find_map(|l| l.strip_prefix(case)?.strip_prefix(": "))
        .unwrap()
}

#[test]
fn after_write_file() {
    in_own_process(concat!(module_path!(), "::after_write_file"), || {
        let got = first_byte(|ctx, file, views| {
            assert!(crate::guest::write_bytes(&mut ctx.memory, BUFFER, b"W"));
            SetFilePointer(
                ctx,
                HANDLE::from_raw(file),
                0,
                Ptr::new(0),
                Ok(MoveMethod::FILE_BEGIN),
            );
            let (buffer, count) = (Ptr::new(BUFFER), Ptr::new(COUNT));
            assert_ne!(WriteFile(ctx, file, buffer, 1, count, Ptr::new(0)), 0);
            store(ctx, views[0], b'a');
        });
        assert_eq!(got, recorded("WriteFile W, the view stores a, flushed"));
    });
}

#[test]
fn after_another_views_store() {
    in_own_process(
        concat!(module_path!(), "::after_another_views_store"),
        || {
            let got = first_byte(|ctx, _, [one, other]| {
                store(ctx, one, b'A');
                store(ctx, other, b'a');
            });
            assert_eq!(
                got,
                recorded("one view stores A, flushed, the other stores a, flushed")
            );
        },
    );
}
