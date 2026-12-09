//! CRTDLL.DLL, the C runtime Windows 95 and NT shipped before MSVCRT (StarCraft's storm.dll,
//! 1998, links against it). Its functions are MSVCRT's under the same names and calling
//! convention (cdecl); this module forwards to msvcrt.rs and adds what that doesn't have.

use runtime::Context;

use crate::msvcrt;

#[win32_derive::dllexport(cdecl)]
pub fn wcslen(ctx: &mut Context, s: u32) -> u32 {
    msvcrt::wcslen(ctx, s)
}

#[win32_derive::dllexport(cdecl)]
pub fn wcstombs(ctx: &mut Context, dst: u32, src: u32, n: u32) -> u32 {
    msvcrt::wcstombs(ctx, dst, src, n)
}

#[win32_derive::dllexport(cdecl)]
pub fn strpbrk(ctx: &mut Context, s: u32, accept: u32) -> u32 {
    msvcrt::strpbrk(ctx, s, accept)
}

#[win32_derive::dllexport(cdecl)]
pub fn strstr(ctx: &mut Context, s: u32, sub: u32) -> u32 {
    msvcrt::strstr(ctx, s, sub)
}

#[win32_derive::dllexport(cdecl)]
pub fn strncmp(ctx: &mut Context, a: u32, b: u32, n: u32) -> i32 {
    msvcrt::strncmp(ctx, a, b, n)
}

#[win32_derive::dllexport(cdecl)]
pub fn _stricmp(ctx: &mut Context, a: u32, b: u32) -> i32 {
    msvcrt::_stricmp(ctx, a, b)
}

#[win32_derive::dllexport(cdecl)]
pub fn _strnicmp(ctx: &mut Context, a: u32, b: u32, n: u32) -> i32 {
    msvcrt::_strnicmp(ctx, a, b, n)
}

#[win32_derive::dllexport(cdecl)]
pub fn strtol(ctx: &mut Context, s: u32, end: u32, base: i32) -> i32 {
    msvcrt::strtol(ctx, s, end, base)
}

#[win32_derive::dllexport(cdecl)]
pub fn strtoul(ctx: &mut Context, s: u32, end: u32, base: i32) -> u32 {
    msvcrt::strtoul(ctx, s, end, base)
}

#[win32_derive::dllexport(cdecl)]
pub fn toupper(ctx: &mut Context, c: i32) -> i32 {
    msvcrt::toupper(ctx, c)
}

#[win32_derive::dllexport(cdecl)]
pub fn vsprintf(ctx: &mut Context, buf: u32, fmt: u32, va: u32) -> i32 {
    msvcrt::vsprintf(ctx, buf, fmt, va)
}

#[win32_derive::dllexport(cdecl)]
pub fn qsort(ctx: &mut Context, base: u32, nmemb: u32, size: u32, compar: u32) {
    msvcrt::qsort(ctx, base, nmemb, size, compar)
}

/// st(0) to a 64-bit integer in edx:eax, truncating, popped (see msvcrt::_ftol).
#[win32_derive::dllexport(cdecl)]
pub fn _ftol(ctx: &mut Context) -> u32 {
    msvcrt::_ftol(ctx)
}

/// pow on the x87 stack: st(1) raised to st(0); both are popped and the result pushed.
#[win32_derive::dllexport(cdecl)]
pub fn _CIpow(ctx: &mut Context) {
    let y = ctx.cpu.fpu.get(0);
    let x = ctx.cpu.fpu.get(1);
    ctx.cpu.fpu.pop();
    ctx.cpu.fpu.set(0, x.powf(y));
}

/// Upper-cases the string in place (the C locale) and returns it.
#[win32_derive::dllexport(cdecl)]
pub fn _strupr(ctx: &mut Context, s: u32) -> u32 {
    let len = ctx.memory.read_cstr(s).len();
    ctx.memory.bytes[s as usize..s as usize + len].make_ascii_uppercase();
    s
}

/// A pure virtual function was called: the runtime reports it and ends the program. Wine's
/// crtdll forwards to msvcrt's _purecall, which calls the handler _set_purecall_handler set (an
/// msvcr71+ function crtdll programs don't have: none here) and then _amsg_exit(25): "runtime
/// error R6025" and exit code 255 (tools/wineprobe/sc_pending.c under Wine 12).
// provenance: wine-informed dlls/msvcrt/exit.c _purecall
// Wine: dlls/msvcrt/exit.c _purecall (crtdll.spec: forwarded to msvcrt)
#[win32_derive::dllexport(cdecl)]
pub fn _purecall(ctx: &mut Context) -> u32 {
    crate::msvcrt::_amsg_exit(ctx, 25);
    0
}

#[cfg(test)]
mod purecall_tests {
    /// crtdll's _purecall under Wine 12 (tools/wineprobe/sc_pending.c): the process ends with
    /// exit code 255 and "runtime error R6025"; nothing after the call runs.
    #[test]
    fn purecall_ends_the_process_as_wine() {
        const VAR: &str = "THESEUS_PURECALL_CHILD";
        if std::env::var(VAR).is_ok() {
            let mut ctx = crate::test_util::context();
            super::_purecall(&mut ctx);
            println!("after _purecall");
            return;
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "crtdll::purecall_tests::purecall_ends_the_process_as_wine",
                "--exact",
                "--test-threads=1",
                "--nocapture",
            ])
            .env(VAR, "1")
            .env("THESEUS_HEADLESS", "1")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(255), "{text}");
        assert!(text.contains("runtime error R6025"), "{text}");
        assert!(!text.contains("after _purecall"), "{text}");
    }
}

/// The absolute path of `rel` into `buf` (`len` bytes; a null `buf` is not supported), or 0.
#[win32_derive::dllexport(cdecl)]
pub fn _fullpath(ctx: &mut Context, buf: u32, rel: u32, len: u32) -> u32 {
    assert!(buf != 0, "crtdll: _fullpath without a buffer");
    let n = crate::kernel32::GetFullPathNameA(ctx, crate::ptr::Ptr::new(rel), len, buf, 0);
    if n == 0 || n >= len { 0 } else { buf }
}
