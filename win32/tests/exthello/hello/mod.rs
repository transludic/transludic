//! hello.dll: an example out-of-tree builtin module (doc/extern-builtins.md), and the fixture of
//! win32/tests/exthello. Configured, it is `winapi::ext::hello`, compiled into winapi as if it
//! were one of its own modules: `crate::` is winapi.

use crate::Ptr;
use runtime::Context;

/// The builtins this module provides: tc gives each an address in a program that imports
/// hello.dll or names it in its layout (`dynamic hello`), and GetProcAddress finds them.
pub const EXPORTS: &[&str] = &["HelloAnswer", "HelloWrite"];

/// A constant.
#[win32_derive::dllexport]
pub fn HelloAnswer(_ctx: &mut Context) -> u32 {
    42
}

/// Writes "hello from an extern builtin" into the guest's buffer `buf` of `size` bytes, NUL
/// terminated (truncated to fit), and returns the length written without the NUL.
#[win32_derive::dllexport]
pub fn HelloWrite(ctx: &mut Context, buf: Ptr<u8>, size: u32) -> u32 {
    let text = b"hello from an extern builtin";
    if size == 0 {
        return 0;
    }
    let n = text.len().min(size as usize - 1);
    for (i, &b) in text[..n].iter().enumerate() {
        ctx.memory.write::<u8>(buf.addr + i as u32, b);
    }
    ctx.memory.write::<u8>(buf.addr + n as u32, 0);
    n as u32
}
