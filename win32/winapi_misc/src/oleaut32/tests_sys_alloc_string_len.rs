// SPDX-License-Identifier: Apache-2.0
//! SysAllocStringLen: a NULL source, embedded zeros, length 0, and the length before the
//! characters, which counts bytes. Sources: Microsoft's "SysAllocStringLen function" ("copies
//! the specified number of characters", "a null character is placed afterwards", "the string
//! can contain embedded null characters") and Wine's dlls/oleaut32/tests/vartype.c
//! test_SysAllocStringLen (5132-5165).
// provenance: wine-data dlls/oleaut32/tests/vartype.c test_SysAllocStringLen

use super::*;
use crate::test_util::{context, in_own_process};

const SRC: u32 = 0x2000;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx
}

fn put(ctx: &mut Context, units: &[u16]) {
    for (at, &u) in (SRC..).step_by(2).zip(units) {
        ctx.memory.write::<u16>(at, u);
    }
}

/// The length before the characters, and `n` characters and the one after them.
fn read(ctx: &Context, s: u32, n: u32) -> (u32, Vec<u16>) {
    let units = (0..=n).map(|i| ctx.memory.read::<u16>(s + 2 * i)).collect();
    (ctx.memory.read::<u32>(s - 4), units)
}

#[test]
fn copies_the_characters_asked_for() {
    in_own_process(
        concat!(module_path!(), "::copies_the_characters_asked_for"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let [t, e, s, a, b, c] = [b'T', b'e', b's', b'a', b'b', b'c'].map(u16::from);

            put(ctx, &[t, e, s, t, 0]);
            let text = SysAllocStringLen(ctx, SRC, 4);
            assert_ne!(text, 0);
            assert_eq!(read(ctx, text, 4), (8, vec![t, e, s, t, 0]));

            // A zero is a character like another; the one after the last asked for isn't taken.
            put(ctx, &[a, 0, b, c]);
            let cut = SysAllocStringLen(ctx, SRC, 3);
            assert_eq!(read(ctx, cut, 3), (6, vec![a, 0, b, 0]));
            assert_eq!(ordinal7(ctx, cut), 3, "SysStringLen");
            assert_eq!(ordinal149(ctx, cut), 6, "SysStringByteLen");

            let none = SysAllocStringLen(ctx, SRC, 0);
            assert_ne!(none, 0, "length 0 is a string");
            assert_eq!(read(ctx, none, 0), (0, vec![0]));
        },
    );
}

#[test]
fn a_null_source_gives_a_string_of_the_length() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_null_source_gives_a_string_of_the_length"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let empty = SysAllocStringLen(ctx, 0, 0);
            assert_ne!(empty, 0);
            assert_eq!(read(ctx, empty, 0), (0, vec![0]));

            // In a freed string's block. (Windows leaves the characters as they were; zeros are
            // ours. The length and the terminator are what a program relies on.)
            put(ctx, &[0x5555; 3]);
            let old = SysAllocStringLen(ctx, SRC, 3);
            ordinal6(ctx, old);
            let new = SysAllocStringLen(ctx, 0, 3);
            assert_eq!(new, old);
            assert_eq!(read(ctx, new, 3), (6, vec![0; 4]));
        },
    );
}
