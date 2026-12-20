//! ClientSdk.dll, Blizzard's Battle.net client SDK (Warcraft II Remastered imports ordinals 1
//! to 5). It isn't available here: each ordinal logs the call and returns 0 / NULL, as for
//! any DLL that isn't there. The exe calls them cdecl (the caller pops): 1 (init, returns a
//! bool, 1 argument), 2 (create an instance, 2 arguments), 3 (an interface by 64-bit id plus
//! the instance, 3 argument slots), 4 (destroy the instance, 1 argument), 5 (shut down).

#![allow(non_snake_case)]

use runtime::Context;

fn caller(ctx: &Context) -> u32 {
    ctx.memory.read::<u32>(ctx.cpu.regs.esp)
}

macro_rules! sdk_call {
    ($ctx:expr, $n:expr $(, $arg:expr)*) => {{
        let args: &[u32] = &[$($arg),*];
        log::warn!(
            "ClientSdk.dll ordinal {}({}) from {:#x}: not available, returns 0",
            $n,
            args.iter().map(|a| format!("{a:#x}")).collect::<Vec<_>>().join(", "),
            caller($ctx)
        );
        0
    }};
}

#[win32_derive::dllexport(cdecl)]
pub fn ordinal1(ctx: &mut Context, a0: u32) -> u32 {
    sdk_call!(ctx, 1, a0)
}

#[win32_derive::dllexport(cdecl)]
pub fn ordinal2(ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    sdk_call!(ctx, 2, a0, a1)
}

#[win32_derive::dllexport(cdecl)]
pub fn ordinal3(ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    sdk_call!(ctx, 3, a0, a1, a2)
}

#[win32_derive::dllexport(cdecl)]
pub fn ordinal4(ctx: &mut Context, a0: u32) -> u32 {
    sdk_call!(ctx, 4, a0)
}

#[win32_derive::dllexport(cdecl)]
pub fn ordinal5(ctx: &mut Context) -> u32 {
    sdk_call!(ctx, 5)
}
