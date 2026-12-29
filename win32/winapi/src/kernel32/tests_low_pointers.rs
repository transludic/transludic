//! The calls that probe a pointer, for addresses in the first 64 KB (issue 3697), as recorded in
//! testdata/low_pointers.wine.txt (32-bit) and testdata/low_pointers.w64.wine.txt. A 32-bit
//! program's 0x1000 and 0xffff are left out: this test's memory begins at 0x1000 (extra.rs
//! lowest_address).

use super::*;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

const BUF: u32 = 0x2_0000;
const READ: u32 = 0x2_0100;

fn line(name: &str, at: u32, answer: bool) -> String {
    let at_text = if at == 0 {
        "0".into()
    } else {
        format!("{at:#x}")
    };
    format!(
        "{name} {at_text}: {}, error {}",
        u32::from(answer),
        last_error()
    )
}

fn rows(ctx: &mut Context, at: u32) -> Vec<String> {
    let mut out = Vec::new();
    let mut row = |ctx: &mut Context, name: &str, call: &dyn Fn(&mut Context) -> bool| {
        set_last_error(1234);
        let answer = call(ctx);
        out.push(line(name, at, answer));
        if name == "ReadProcessMemory" {
            let kept = ctx.memory.read::<u8>(BUF) == b'x';
            out.push(format!(
                "  read {}, buffer {}",
                ctx.memory.read::<u32>(READ),
                if kept { "kept" } else { "changed" }
            ));
        }
    };
    ctx.memory.write::<u8>(BUF, b'x');
    ctx.memory.write::<u32>(READ, 5);
    row(ctx, "ReadProcessMemory", &|c| {
        ReadProcessMemory(c, u32::MAX, at, BUF, crate::Uptr(8), READ)
    });
    row(ctx, "IsBadStringPtrA", &|c| IsBadStringPtrA(c, at, 4));
    row(ctx, "IsBadStringPtrW", &|c| IsBadStringPtrW(c, at, 4));
    row(ctx, "IsBadStringPtrA of 0", &|c| IsBadStringPtrA(c, at, 0));
    row(ctx, "IsBadReadPtr", &|c| IsBadReadPtr(c, at, 1));
    row(ctx, "IsBadWritePtr", &|c| IsBadWritePtr(c, at, 1));
    row(ctx, "IsBadCodePtr", &|c| IsBadCodePtr(c, at));
    out
}

/// A process with its reserved pages at 0 and one block that holds BUF and READ.
fn process() -> Context {
    const SIZE: usize = 4 << 20;
    let ctx = context_with(SIZE);
    init_state(0x40_0000, 0..0);
    let mut m = mappings();
    m.set_limit(SIZE);
    assert!(m.reserve_at("null".into(), 0, 0x1000));
    assert!(m.reserve_at("block".into(), BUF, 0x1000));
    drop(m);
    ctx
}

fn check(ctx: &mut Context, at: &[u32], recording: &str) {
    let recorded: Vec<&str> = recording.lines().filter(|l| !l.starts_with('#')).collect();
    for &at in at {
        let rows = rows(ctx, at);
        assert!(
            (0..recorded.len()).any(|i| recorded.iter().skip(i).take(rows.len()).eq(rows.iter())),
            "at {at:#x}, not recorded so: {rows:#?}"
        );
    }
}

#[test]
fn a_32_bit_program() {
    let name = concat!(module_path!(), "::a_32_bit_program");
    in_own_process(name, || {
        let mut ctx = process();
        check(
            &mut ctx,
            &[0, 0x10],
            include_str!("testdata/low_pointers.wine.txt"),
        );
    });
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_program() {
    let name = concat!(module_path!(), "::a_64_bit_program");
    in_own_process(name, || {
        let mut ctx = process();
        ctx.cpu.long_mode = true;
        check(
            &mut ctx,
            &[0, 0x10, 0x1000, 0xffff],
            include_str!("testdata/low_pointers.w64.wine.txt"),
        );
    });
}
