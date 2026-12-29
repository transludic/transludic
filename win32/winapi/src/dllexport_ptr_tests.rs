//! Pointer-sized arguments and results (Uptr, Iptr) through the derived wrappers, and pointers and
//! handles in the program's memory (guest.rs), in both layouts. The sample functions
//! here mustn't be in the builtin table, so their attribute has a name its scanners don't know.

use super::{ABIReturn, Iptr, Uptr};
use crate::guest;
use crate::test_util::{context, push_call};
use runtime::Context;
use win32_derive::dllexport as sample_export;

/// Gives back what it was given: the arguments are left at SEEN.
const SEEN: u32 = 0x3000;

#[sample_export]
pub fn PtrArgs(ctx: &mut Context, a: Uptr, b: u32, c: Iptr) -> Iptr {
    ctx.memory.write::<u64>(SEEN, a.0);
    ctx.memory.write::<u32>(SEEN + 8, b);
    ctx.memory.write::<i64>(SEEN + 16, c.0);
    c
}

/// An alias, as the function's file may name the type: the wrapper must not go by the name.
type LPARAM = Iptr;

#[sample_export]
pub fn PtrStackArgs(_ctx: &mut Context, _a: u32, _b: u32, _c: u32, _d: u32, e: LPARAM) -> Uptr {
    Uptr(e.0 as u64)
}

#[sample_export]
pub fn StackArg(_ctx: &mut Context, _a: u32, _b: u32, _c: u32, _d: u32, e: u32) -> u32 {
    e
}

#[sample_export]
pub fn Mixed(_: &mut Context, _a: u64, _b: u32, _c: f32, _d: u32, _e: f64, _f: Uptr, _g: u32) {}

#[sample_export]
pub fn Sizes(_: &mut Context, _a: u32, #[size_t] _b: u32, #[size_t(nothing)] _c: u32, _d: u32) {}

/// The bit is the argument's position in 64-bit code, where every argument takes one slot.
#[cfg(feature = "x64")]
#[test]
fn which_arguments_are_cut() {
    assert_eq!(PtrArgs_CUT64, 0b010);
    assert_eq!(PtrStackArgs_CUT64, 0b0_1111);
    assert_eq!(StackArg_CUT64, 0b1_1111);
    assert_eq!(Mixed_CUT64, 0b100_1010);
    // A marked size is read whole.
    assert_eq!(Sizes_CUT64, 0b1001);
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
    push_call(&mut ctx, &[0, 0, 0, 0, 7]);
    StackArg_stdcall(&mut ctx);
    assert_eq!(ctx.cpu.regs.eax, 7);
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
    // A 32-bit argument on the stack: the convention leaves the slot's upper half undefined.
    let args = [0, 0, 0, 0, 0xdead_0000_0000_0007];
    assert_eq!(call_win64(&mut ctx, StackArg_win64, &args), 7);
}

/// Only a 64-bit result has a high half (edx for 32-bit code), and only a 32-bit one's top page
/// is extended with its sign.
#[test]
fn result_kinds() {
    let all = |r: ABIReturn| (r.to_abi_return(), r.high(), r.to_abi_return64());
    let top = 0xffff_f000u32;
    assert_eq!(all(top.into()), (top, None, 0xffff_ffff_ffff_f000));
    assert_eq!(all((top - 1).into()), (top - 1, None, u64::from(top - 1)));
    let max = u32::MAX;
    assert_eq!(all(u64::from(max).into()), (max, Some(0), u64::from(max)));
    assert_eq!(all((-2i64).into()), (0xffff_fffe, Some(max), -2i64 as u64));
    assert_eq!(all(Uptr(0x1_ffff_ffff).into()), (max, None, 0x1_ffff_ffff));
    assert_eq!(all(Iptr(-2).into()), (0xffff_fffe, None, -2i64 as u64));
}

/// The predefined registry keys are 0x80000000 to 0x80000060 (winreg.h).
#[test]
fn handles_as_64_bits() {
    for (handle, wide) in [
        (0, 0),
        (0x7fff_ffff, 0x7fff_ffff),
        (0x8000_0000, 0xffff_ffff_8000_0000),
        (0x8000_0060, 0xffff_ffff_8000_0060),
        (0x8000_0061, 0x8000_0061),
        (0xffff_efff, 0xffff_efff),
        (0xffff_f000, 0xffff_ffff_ffff_f000),
    ] {
        assert_eq!(guest::handle64(handle), wide, "{handle:#x}");
    }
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
    assert!(guest::write_ptr(&mut ctx, end - 8, 1));
    for bad in [0, 0xff8, end - 7, end - 4, u32::MAX - 7] {
        assert!(!guest::write_ptr(&mut ctx, bad, 1), "{bad:#x}");
        assert_eq!(guest::read_ptr(&ctx, bad), None, "{bad:#x}");
    }
}
