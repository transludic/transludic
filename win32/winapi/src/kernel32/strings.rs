//! String functions: lstr*, CompareString*.

use runtime::Context;

use crate::Ptr;

/// The result of CompareString*.
#[derive(Debug, PartialEq, Eq, win32_derive::ABIEnum)]
pub enum CSTR {
    LESS_THAN = 1,
    EQUAL = 2,
    GREATER_THAN = 3,
}

const NORM_IGNORECASE: u32 = 1;

#[win32_derive::dllexport]
pub fn lstrlenA(ctx: &mut Context, lpString: Ptr<u8>) -> i32 {
    // Wine: dlls/kernelbase/string.c KERNELBASE_lstrlenA: a string that faults (null, or not in
    // the guest's memory) is 0 with ERROR_INVALID_PARAMETER (kernel32's thread tests pass
    // 0xdeadbeef).
    let (p, mem) = (runtime::fold(lpString.addr) as usize, &ctx.memory.bytes);
    match (p != 0)
        .then(|| mem.get(p..))
        .flatten()
        .and_then(|b| b.iter().position(|&c| c == 0))
    {
        Some(n) => n as i32,
        None => {
            crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
            0
        }
    }
}

#[win32_derive::dllexport]
pub fn lstrcpyA(ctx: &mut Context, lpString1: Ptr<u8>, lpString2: Ptr<u8>) -> u32 {
    // Wine: dlls/kernel32/virtual.c lstrcpyA: strcpy under __TRY; a fault is NULL with
    // ERROR_INVALID_PARAMETER.
    // (a NULL source faults in strlen too: the same answer)
    let bytes = ctx.memory.read_cstr(lpString2.addr).to_vec();
    if lpString1.addr == 0
        || lpString2.addr == 0
        || !crate::guest::write_cstr(&mut ctx.memory, lpString1.addr, &bytes)
    {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    lpString1.addr
}

#[win32_derive::dllexport]
pub fn lstrcatA(ctx: &mut Context, lpString1: Ptr<u8>, lpString2: Ptr<u8>) -> u32 {
    // Wine: dlls/kernel32/virtual.c lstrcatA: strcat under __TRY; a fault is NULL with
    // ERROR_INVALID_PARAMETER.
    let dst_len = ctx.memory.read_cstr(lpString1.addr).len() as u32;
    let bytes = ctx.memory.read_cstr(lpString2.addr).to_vec();
    let end = lpString1.addr.checked_add(dst_len);
    // (a NULL source faults in strcat too: the same answer)
    if lpString1.addr == 0
        || lpString2.addr == 0
        || !end.is_some_and(|end| crate::guest::write_cstr(&mut ctx.memory, end, &bytes))
    {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    lpString1.addr
}

/// A string of `count` bytes (or nul-terminated for a negative count); None if it isn't all
/// guest memory.
fn read_counted_a(ctx: &Context, addr: u32, count: i32) -> Option<Vec<u8>> {
    if count < 0 {
        Some(ctx.memory.read_cstr(addr).to_vec())
    } else {
        crate::guest::bytes(&ctx.memory, addr, count as usize).map(|b| b.to_vec())
    }
}

fn read_counted_w(ctx: &Context, addr: u32, count: i32) -> Vec<u16> {
    let mut out = Vec::new();
    let mut addr = addr;
    if count < 0 {
        loop {
            let c = ctx.memory.read::<u16>(addr);
            if c == 0 {
                break;
            }
            out.push(c);
            addr += 2;
        }
    } else {
        for _ in 0..count {
            out.push(ctx.memory.read::<u16>(addr));
            addr += 2;
        }
    }
    out
}

fn compare_ordering(ord: std::cmp::Ordering) -> i32 {
    let result = match ord {
        std::cmp::Ordering::Less => CSTR::LESS_THAN,
        std::cmp::Ordering::Equal => CSTR::EQUAL,
        std::cmp::Ordering::Greater => CSTR::GREATER_THAN,
    };
    result as i32
}

#[win32_derive::dllexport]
pub fn CompareStringA(
    ctx: &mut Context,
    _Locale: u32,
    dwCmpFlags: u32,
    lpString1: Ptr<u8>,
    cchCount1: i32,
    lpString2: Ptr<u8>,
    cchCount2: i32,
) -> i32 {
    // Wine: dlls/kernelbase/locale.c CompareStringA: NULL strings are ERROR_INVALID_PARAMETER;
    // it reads cchCount bytes of each (a bad pointer faults: guest::bad_pointer).
    if lpString1.addr == 0 || lpString2.addr == 0 {
        crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let Some(mut a) = read_counted_a(ctx, lpString1.addr, cchCount1) else {
        crate::guest::bad_pointer("CompareStringA", lpString1.addr);
        return 0;
    };
    let Some(mut b) = read_counted_a(ctx, lpString2.addr, cchCount2) else {
        crate::guest::bad_pointer("CompareStringA", lpString2.addr);
        return 0;
    };
    if dwCmpFlags & NORM_IGNORECASE != 0 {
        a.make_ascii_lowercase();
        b.make_ascii_lowercase();
    }
    compare_ordering(a.cmp(&b))
}

#[win32_derive::dllexport]
pub fn CompareStringW(
    ctx: &mut Context,
    _Locale: u32,
    dwCmpFlags: u32,
    lpString1: Ptr<u16>,
    cchCount1: i32,
    lpString2: Ptr<u16>,
    cchCount2: i32,
) -> i32 {
    let mut a = read_counted_w(ctx, lpString1.addr, cchCount1);
    let mut b = read_counted_w(ctx, lpString2.addr, cchCount2);
    if dwCmpFlags & NORM_IGNORECASE != 0 {
        for c in a.iter_mut().chain(b.iter_mut()) {
            if *c < 0x80 {
                *c = (*c as u8).to_ascii_lowercase() as u16;
            }
        }
    }
    compare_ordering(a.cmp(&b))
}

/// lstrcmpiA: CompareStringA with NORM_IGNORECASE, as -1, 0 or 1.
#[win32_derive::dllexport]
pub fn lstrcmpiA(ctx: &mut Context, lpString1: Ptr<u8>, lpString2: Ptr<u8>) -> i32 {
    let a = ctx.memory.read_cstr(lpString1.addr).to_ascii_lowercase();
    let b = ctx.memory.read_cstr(lpString2.addr).to_ascii_lowercase();
    a.cmp(&b) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::context;

    /// lstrcpyA/lstrcatA with a NULL source: Wine's strcpy/strcat fault under __TRY
    /// (dlls/kernel32/virtual.c lstrcpyA, lstrcatA): NULL with ERROR_INVALID_PARAMETER, the
    /// destination untouched.
    #[test]
    fn lstrcpy_lstrcat_null_source() {
        let mut ctx = context();
        ctx.memory.write::<[u8; 4]>(0x2000, *b"abc\0");
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(lstrcpyA(&mut ctx, Ptr::new(0x2000), Ptr::new(0)), 0);
        assert_eq!(crate::kernel32::last_error(), 87);
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(lstrcatA(&mut ctx, Ptr::new(0x2000), Ptr::new(0)), 0);
        assert_eq!(crate::kernel32::last_error(), 87);
        assert_eq!(ctx.memory.read::<[u8; 4]>(0x2000), *b"abc\0");
    }

    /// lstrlenA/W of a string that faults (kernel32/tests/thread.c's 0xdeadbeef, null) is 0
    /// with ERROR_INVALID_PARAMETER, as Wine's KERNELBASE_lstrlenA/W; a real string its length.
    #[test]
    fn lstrlen_of_bad_pointers() {
        let mut ctx = context();
        ctx.memory.write::<[u8; 4]>(0x2000, *b"abc\0");
        ctx.memory
            .write::<[u16; 3]>(0x2100, [b'h' as u16, b'i' as u16, 0]);
        assert_eq!(lstrlenA(&mut ctx, Ptr::new(0x2000)), 3);
        assert_eq!(crate::kernel32::lstrlenW(&mut ctx, Ptr::new(0x2100)), 2);
        for bad in [0, 0xdeadbeef, 0xffff_fff0] {
            crate::kernel32::set_last_error(0);
            assert_eq!(lstrlenA(&mut ctx, Ptr::new(bad)), 0);
            assert_eq!(crate::kernel32::last_error(), 87);
            assert_eq!(crate::kernel32::lstrlenW(&mut ctx, Ptr::new(bad)), 0);
        }
    }
}
