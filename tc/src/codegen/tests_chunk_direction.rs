//! The direction flag a part of a split function starts with in Rust mode (func.rs
//! gen_prologue): the Context's, so that `std` in one part holds for `rep movs` in the next. It
//! is clear only at the whole function's own entry.

use super::CodeGen;
use super::func::partition_selected;
use super::tests_x87p::state;
use std::collections::HashMap;

/// 1000: std / jmp 1010; 1010: rep movsb / jmp 1020; 1020: cld / ret, split after every block.
#[test]
fn a_part_starts_with_the_direction_flag_of_the_one_before() {
    let state = state(
        false,
        &[
            (0x1000, &[0xfd, 0xeb, 0x0d]),
            (0x1010, &[0xf3, 0xa4, 0xeb, 0x0c]),
            (0x1020, &[0xfc, 0xc3]),
        ],
    );
    let part = partition_selected(
        &state.blocks,
        &state.jump_targets,
        0x1000,
        &[],
        |_| false,
        |_| false,
        Some(1),
    );
    let mut entries: Vec<u32> = part.funcs.iter().map(|f| f.entry).collect();
    entries.sort();
    assert_eq!(entries, [0x1000, 0x1010, 0x1020]);
    for f in &part.funcs {
        let mut cg = CodeGen::new(&state, false, true, false);
        cg.gen_function(f, &part, &state.blocks, &HashMap::new());
        // Read from the Context, then what changes df before any instruction does.
        let (_, start) = cg.buf.split_once("let mut flags = ").unwrap();
        let start = start.split_once("let mut pc").unwrap().0;
        assert!(
            start.contains("LFlags::from_flags(ctx.cpu.flags)"),
            "{start}"
        );
        assert_eq!(start.matches("df").count(), 1, "{start}");
        // The condition is the whole function's entry, also in the other parts.
        assert!(
            start.contains("if entry == 0x1000 { f.df = false; }"),
            "{:#x}: {start}",
            f.entry
        );
    }
}
