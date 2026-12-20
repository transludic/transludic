//! wsprintf stays inside its 1024 units (issue 1020). Microsoft: "The maximum size of the buffer
//! is 1,024 bytes" (wsprintfA docs). Wine: dlls/user32/wsprintf.c wvsnprintfA, whose maxlen is
//! unsigned: a "%#x" without room for its "0x" keeps the prefix's 2 in len, maxlen wraps below
//! zero, and the next width is then bounded by ~4e9 instead of the buffer. Here maxlen stops at
//! 0 and only the digits are charged (the digits are printed, never two bytes past them).

use runtime::Context;

use super::*;

const BUF: u32 = 0x3000;
const FMT: u32 = 0x3800;

fn sprintf_a(ctx: &mut Context, fmt: &str, args: &[u32]) -> (i32, Vec<u8>) {
    crate::guest::write_bytes(&mut ctx.memory, FMT, fmt.as_bytes());
    ctx.memory.write::<u8>(FMT + fmt.len() as u32, 0);
    ctx.cpu.regs.esp = crate::test_util::STACK;
    let mut all = vec![BUF, FMT];
    all.extend_from_slice(args);
    crate::test_util::push_call(ctx, &all);
    let rc = wsprintfA(ctx);
    (rc, ctx.memory.read_cstr(BUF).to_vec())
}

#[test]
fn wsprintf_prefix_without_room_does_not_wrap() {
    let mut ctx = crate::test_util::context();
    // 1022 spaces leave room for one more unit and the nul: no "0x", the digit, then nothing.
    let (rc, out) = sprintf_a(&mut ctx, "%#1023x%5000d", &[1, 2]);
    let mut want = vec![b' '; 1022];
    want.push(b'1');
    assert_eq!(out.len(), want.len());
    assert_eq!(out, want);
    assert_eq!(rc, 1024, "cut at 1024 units: wsprintf's 1024");
}

/// A truncated result stores 1023 units and the nul, and is 1024, not the count stored (Wine:
/// dlls/user32/wsprintf.c wsprintfA, `res == -1 ? 1024 : res`, wvsnprintfA's -1 for a cut).
#[test]
fn wsprintf_truncated_result_is_1024() {
    let mut ctx = crate::test_util::context();
    let (rc, out) = sprintf_a(&mut ctx, "%1000d%1000d%1000d", &[1, 2, 3]);
    assert_eq!(out.len(), 1023);
    assert_eq!(rc, 1024);
}
