// SPDX-License-Identifier: Apache-2.0
//! FormatMessageA/W with 64-bit and pointer-sized inserts (issue 3714).
//! Expected strings and lengths of the I64 rows: Wine's dlls/kernel32/tests/format_msg.c
//! test_message_from_64bit_number 1714-1765 (from a va_list). The other 64-bit rows follow
//! Microsoft: FormatMessage's page (learn.microsoft.com/en-us/windows/win32/api/winbase/
//! nf-winbase-formatmessagea) says FORMAT_MESSAGE_ARGUMENT_ARRAY takes "an array of
//! **DWORD_PTR** values", and the printf format page (learn.microsoft.com/en-us/cpp/
//! c-runtime-library/format-specification-syntax-printf-and-wprintf-functions) that the I size
//! prefix takes "the correct argument width for the platform".
// provenance: wine-data dlls/kernel32/tests/format_msg.c 1709-1765 (test expectations)

use crate::kernel32::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const FROM_STRING: u32 = 0x400;
const SRC: u32 = 0x3000;
const OUT: u32 = 0x3100;
const VA: u32 = 0x3200; // the va_list variable (a pointer)
const ARGS: u32 = 0x3300; // the arguments it points at, or the argument array

fn process(long_mode: bool) -> Context {
    crate::register_hooks();
    #[cfg_attr(not(feature = "x64"), allow(unused_mut))]
    let mut ctx = context();
    init_state(0x40_0000, 0..0);
    // A process heap in the 64 KB test memory, above the strings.
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long_mode;
    }
    #[cfg(not(feature = "x64"))]
    let _ = long_mode;
    ctx
}

/// FORMAT_MESSAGE_FROM_STRING of `format` through A and then W: each must give `expected`.
fn check(ctx: &mut Context, flags: u32, args: u32, format: &str, expected: &str) {
    let flags = FROM_STRING | flags;
    let len = expected.len() as u32;
    for wide in [false, true] {
        for (i, u) in format.encode_utf16().chain([0]).enumerate() {
            if wide {
                ctx.memory.write::<u16>(SRC + 2 * i as u32, u);
            } else {
                ctx.memory.write::<u8>(SRC + i as u32, u as u8);
            }
        }
        // The call moves a va_list on: set it each time.
        if ctx.cpu.long_mode() {
            ctx.memory.write::<u64>(VA, u64::from(ARGS));
        } else {
            ctx.memory.write::<u32>(VA, ARGS);
        }
        let n = if wide {
            FormatMessageW(ctx, flags, SRC, 0, 0, OUT, 0x40, args)
        } else {
            FormatMessageA(ctx, flags, SRC, 0, 0, OUT, 0x40, args)
        };
        let out: Vec<u16> = (0..n.min(0x3f))
            .map(|i| {
                if wide {
                    ctx.memory.read::<u16>(OUT + 2 * i)
                } else {
                    u16::from(ctx.memory.read::<u8>(OUT + i))
                }
            })
            .collect();
        let out = String::from_utf16_lossy(&out);
        assert_eq!((out.as_str(), n), (expected, len), "{format}, wide {wide}");
    }
}

/// format_msg.c's numbers, one to a call: the va_list's next 8 bytes, in either width.
fn numbers_from_a_va_list(long_mode: bool) {
    let mut ctx = process(long_mode);
    let unsigned: [(u64, &str); 4] = [
        (0, "0"),
        (1234567890, "1234567890"),
        (u64::MAX, "18446744073709551615"),
        (i64::MAX as u64, "9223372036854775807"),
    ];
    for (number, expected) in unsigned {
        ctx.memory.write::<u64>(ARGS, number);
        check(&mut ctx, 0, VA, "%1!I64u!", expected);
    }
    let signed: [(i64, &str); 5] = [
        (0, "0"),
        (1234567890, "1234567890"),
        (-1, "-1"),
        (i64::MAX, "9223372036854775807"),
        (-i64::MAX, "-9223372036854775807"),
    ];
    for (number, expected) in signed {
        ctx.memory.write::<i64>(ARGS, number);
        check(&mut ctx, 0, VA, "%1!I64d!", expected);
    }
}

#[test]
fn a_32_bit_program_prints_64_bit_inserts() {
    in_own_process(
        concat!(module_path!(), "::a_32_bit_program_prints_64_bit_inserts"),
        || numbers_from_a_va_list(false),
    );
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_program_prints_64_bit_inserts() {
    in_own_process(
        concat!(module_path!(), "::a_64_bit_program_prints_64_bit_inserts"),
        || numbers_from_a_va_list(true),
    );
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_program_prints_pointer_sized_inserts() {
    const FROM_ARRAY: u32 = 0x2000;
    in_own_process(
        concat!(
            module_path!(),
            "::a_64_bit_program_prints_pointer_sized_inserts"
        ),
        || {
            let mut ctx = process(true);
            for (flags, args) in [(0, VA), (FROM_ARRAY, ARGS)] {
                ctx.memory.write::<u64>(ARGS, 0x1_2345_6789);
                check(&mut ctx, flags, args, "%1!Iu!", "4886718345");
                check(&mut ctx, flags, args, "%1!Ix!", "123456789");
                ctx.memory.write::<i64>(ARGS, -0x1_0000_0000);
                check(&mut ctx, flags, args, "%1!Id!", "-4294967296");
                // One 8-byte slot to each insert.
                ctx.memory.write::<u64>(ARGS, 1);
                ctx.memory.write::<u64>(ARGS + 8, 2);
                check(&mut ctx, flags, args, "%1!u! %2!u!", "1 2");
                // Recorded under Wine 12 (tools/wineprobe format_msg_3714.c): the insert after a
                // 64-bit one is the next number.
                ctx.memory.write::<i64>(ARGS, -0x1_0000_0002);
                ctx.memory.write::<u64>(ARGS + 8, 7);
                ctx.memory.write::<u64>(ARGS + 16, 8);
                check(&mut ctx, flags, args, "%1!I64d! %2!d!", "-4294967298 7");
                check(&mut ctx, flags, args, "%1!I64d! %3!d!", "-4294967298 8");
                ctx.memory.write::<u64>(ARGS, 0x1_2345_6789);
                check(&mut ctx, flags, args, "%1!llu!", "4886718345");
                check(&mut ctx, flags, args, "%1!p!", "0000000123456789");
                check(&mut ctx, flags, args, "%1!lu!", "591751049");
                check(&mut ctx, flags, args, "%1!I32u!", "591751049");
            }
        },
    );
}
