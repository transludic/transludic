//! Pointer-sized arguments and results (Uptr, Iptr) through the derived wrappers, and pointers and
//! handles in the program's memory (guest.rs), in both layouts. The sample functions here aren't
//! in the builtin table: build_scan.rs leaves *_tests.rs files out.

use super::{Iptr, Uptr};
use crate::guest;
use crate::test_util::{context, push_call};
use runtime::Context;

/// Gives back what it was given: the arguments are left at SEEN.
const SEEN: u32 = 0x3000;

// Wine: none, a sample function for these tests.
#[win32_derive::dllexport]
pub fn PtrArgs(ctx: &mut Context, a: Uptr, b: u32, c: Iptr) -> Iptr {
    ctx.memory.write::<u64>(SEEN, a.0);
    ctx.memory.write::<u32>(SEEN + 8, b);
    ctx.memory.write::<i64>(SEEN + 16, c.0);
    c
}

/// An alias, as the function's file may name the type: the wrapper must not go by the name.
type LPARAM = Iptr;

// Wine: none, a sample function for these tests.
#[win32_derive::dllexport]
pub fn PtrStackArgs(_ctx: &mut Context, _a: u32, _b: u32, _c: u32, _d: u32, e: LPARAM) -> Uptr {
    Uptr(e.0 as u64)
}

/// From 32-bit code: 4 bytes each, zeros or the sign above them, eax the low half, edx left
/// alone (a 64-bit result would set it).
#[test]
fn from_32_bit_code() {
    assert_eq!((PtrArgs_POPS, PtrStackArgs_POPS), (12, 20));
    let mut ctx = context();
    push_call(&mut ctx, &[0xffff_fffe, 7, 0xffff_fffd]);
    ctx.cpu.regs.edx = 0x1234;
    let esp = ctx.cpu.regs.esp;
    PtrArgs_stdcall(&mut ctx);
    assert_eq!(ctx.cpu.regs.esp, esp + 4 + 12);
    assert_eq!(ctx.memory.read::<u64>(SEEN), 0xffff_fffe);
    assert_eq!(ctx.memory.read::<u32>(SEEN + 8), 7);
    assert_eq!(ctx.memory.read::<i64>(SEEN + 16), -3);
    assert_eq!(ctx.cpu.regs.eax, 0xffff_fffd);
    assert_eq!(ctx.cpu.regs.edx, 0x1234);
    push_call(&mut ctx, &[0, 0, 0, 0, 0x8000_0001]);
    PtrStackArgs_stdcall(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax, 0x8000_0001);
}

/// From 64-bit code: the whole register or stack slot, and all of rax.
#[cfg(feature = "x64")]
#[test]
fn from_64_bit_code() {
    use crate::test_util::call_win64;
    let mut ctx = context();
    let (a, c) = (0x1122_3344_5566_7788, 0x8000_0000_0000_0001);
    let ret = call_win64(&mut ctx, PtrArgs_win64, &[a, 0xdead_0000_0000_0007, c]);
    assert_eq!(ret, c);
    assert_eq!(ctx.memory.read::<u64>(SEEN), a);
    assert_eq!(ctx.memory.read::<u32>(SEEN + 8), 7);
    assert_eq!(ctx.memory.read::<u64>(SEEN + 16), c);
    // Not sign-extended from 32 bits, as a `u32` result in the top page is.
    let args = [0, 0, 0, 0, 0xffff_fffe];
    assert_eq!(call_win64(&mut ctx, PtrStackArgs_win64, &args), 0xffff_fffe);
}

#[test]
fn memory_of_32_bit_code() {
    let mut ctx = context();
    let end = ctx.memory.bytes.len() as u32;
    ctx.memory.write::<u64>(SEEN, u64::MAX);
    assert_eq!(guest::ptr_size(&ctx), 4);
    assert!(guest::write_ptr(&mut ctx, SEEN, 0x1_0000_0005));
    assert_eq!(ctx.memory.read::<u64>(SEEN), 0xffff_ffff_0000_0005);
    assert_eq!(guest::read_ptr(&ctx, SEEN), Some(5));
    assert!(guest::write_handle(&mut ctx, SEEN, u32::MAX));
    assert_eq!(guest::read_ptr(&ctx, SEEN), Some(0xffff_ffff));
    assert!(guest::write_ptr(&mut ctx, end - 4, 1));
    for bad in [0, 0xff0, end - 3, u32::MAX] {
        assert!(!guest::write_ptr(&mut ctx, bad, 1), "{bad:#x}");
        assert_eq!(guest::read_ptr(&ctx, bad), None, "{bad:#x}");
    }
}

#[cfg(feature = "x64")]
#[test]
fn memory_of_64_bit_code() {
    let mut ctx = context();
    ctx.cpu.long_mode = true;
    let end = ctx.memory.bytes.len() as u32;
    assert_eq!(guest::ptr_size(&ctx), 8);
    assert!(guest::write_ptr(&mut ctx, SEEN, 0x1_0000_0005));
    assert_eq!(guest::read_ptr(&ctx, SEEN), Some(0x1_0000_0005));
    // A variable full of ones: all 8 bytes of the handle are written.
    ctx.memory.write::<u64>(SEEN, u64::MAX);
    assert!(guest::write_handle(&mut ctx, SEEN, 0xf11e_0002));
    assert_eq!(ctx.memory.read::<u64>(SEEN), 0xf11e_0002);
    // INVALID_HANDLE_VALUE, GetCurrentThread(), HKEY_CURRENT_USER.
    for (handle, wide) in [
        (u32::MAX, u64::MAX),
        (0xffff_fffe, 0xffff_ffff_ffff_fffe),
        (0x8000_0001, 0xffff_ffff_8000_0001),
        (0x8000_0100, 0x8000_0100),
    ] {
        assert!(guest::write_handle(&mut ctx, SEEN, handle));
        assert_eq!(ctx.memory.read::<u64>(SEEN), wide, "{handle:#x}");
    }
    assert!(!guest::write_ptr(&mut ctx, end - 4, 1));
}
