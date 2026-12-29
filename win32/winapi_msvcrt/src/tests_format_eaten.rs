//! FormatMessageW with a va_list reads its inserts off the caller's own va_list, so the ones it
//! got through stay eaten even when the buffer is too small, and the buffer's last unit is a
//! nul. Ported from Wine's dlls/kernel32/tests/format_msg.c test_message_arg_eaten (1008-1024,
//! called at 1177 with L"%1!s! %2!s!", L"eaten", L"unused"). A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/format_msg.c (test expectations)

use crate::kernel32::*;
use crate::test_util::{context, in_own_process};

const FROM_STRING: u32 = 0x400;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const SRC: u32 = 0x3000;
const OUT: u32 = 0x3100;
const VA: u32 = 0x3200; // the va_list variable (a char* on i386)
const ARGS: u32 = 0x3300; // the arguments it points at
const EATEN: u32 = 0x3400;
const UNUSED: u32 = 0x3500;

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

#[test]
fn va_list_args_stay_eaten_on_overflow() {
    in_own_process(
        concat!(module_path!(), "::va_list_args_stay_eaten_on_overflow"),
        body,
    );
}

fn body() {
    crate::register_hooks();
    let mut ctx = context();
    init_state(0x40_0000, 0..0);
    // A process heap in the 64 KB test memory, above the strings.
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    put_w(&mut ctx, SRC, "%1!s! %2!s!");
    put_w(&mut ctx, EATEN, "eaten");
    put_w(&mut ctx, UNUSED, "unused");
    ctx.memory.write::<u32>(ARGS, EATEN);
    ctx.memory.write::<u32>(ARGS + 4, UNUSED);
    ctx.memory.write::<u32>(VA, ARGS);
    ctx.memory.write::<u16>(OUT, 0xcccc);
    set_last_error(0xdead_beef);
    let ret = FormatMessageW(&mut ctx, FROM_STRING, SRC, 0, 0, OUT, 1, VA);
    assert_eq!(ret, 0);
    assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
    assert_eq!(ctx.memory.read::<u16>(OUT), 0, "out[0] is the nul");
    // va_arg(list, WCHAR *) now gives "unused": the first argument was eaten.
    assert_eq!(ctx.memory.read::<u32>(VA), ARGS + 4);
}
