use runtime::Context;

use crate::stub;

#[win32_derive::dllexport]
pub fn _XcptFilter(_ctx: &mut Context) {
    todo!()
}

#[win32_derive::dllexport]
pub fn __getmainargs(_ctx: &mut Context) -> i32 {
    0
}

#[win32_derive::dllexport]
pub fn __p__commode(_ctx: &mut Context) -> u32 {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn __p__fmode(_ctx: &mut Context) -> u32 {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn __set_app_type(_ctx: &mut Context, _at: i32) {}

#[win32_derive::dllexport]
pub fn __setusermatherr(_ctx: &mut Context) {
    todo!()
}

// data:
// _acmdln
// _adjust_fdiv

#[win32_derive::dllexport]
pub fn _controlfp(_ctx: &mut Context) -> u32 {
    stub!(0)
}

#[win32_derive::dllexport]
pub fn _except_handler3(_ctx: &mut Context) {
    todo!()
}

#[win32_derive::dllexport]
pub fn _exit(_ctx: &mut Context) {
    todo!()
}

#[win32_derive::dllexport]
pub fn _initterm(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn exit(_ctx: &mut Context) {
    todo!()
}

// MSDN: "Calling rand before any call to srand generates the same sequence as calling srand with seed passed as 1."
static mut RAND_STATE: u32 = 1;

#[win32_derive::dllexport]
pub fn rand(_ctx: &mut Context) -> u32 {
    const RAND_MAX: u32 = 0xFFFF;
    unsafe {
        RAND_STATE = ((RAND_STATE.wrapping_mul(134775813)).wrapping_add(1)) % (1 << 31);
        RAND_STATE % RAND_MAX
    }
}

#[win32_derive::dllexport]
pub fn srand(_ctx: &mut Context) {}

/// _ftol: convert st(0) to a 64-bit integer in edx:eax, truncating, and pop it. Its argument
/// is on the x87 stack (tc --functions inlines it at call sites; this serves the rest).
#[win32_derive::dllexport]
pub fn _ftol(ctx: &mut Context) -> u32 {
    let t = ctx.cpu.fpu.get(0).trunc();
    ctx.cpu.fpu.pop();
    let v: i64 = if t >= -9.223372036854776e18 && t < 9.223372036854776e18 {
        t as i64
    } else {
        i64::MIN
    };
    ctx.cpu.regs.edx = (v >> 32) as u32;
    v as u32
}
