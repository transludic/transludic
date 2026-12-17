//! user32's reads of strings at guest pointers, without panicking (issue 1022):
//! Memory::read_cstr slices from the address and unwraps its search for the NUL, and read_wstr
//! slices too, so a pointer past the guest's memory, or a string with no NUL before its end,
//! took the host down. These are None instead, for the caller to fail the call
//! (crate::guest::bad_pointer) as Windows' access violation inside it would.

use runtime::Memory;

/// The bytes of the NUL-terminated string at `addr`, without the NUL. None in the null page,
/// past the guest memory, or with no NUL before its end.
pub(crate) fn cstr<'m>(mem: &'m Memory<'_>, addr: u32) -> Option<&'m [u8]> {
    if addr < crate::guest::NULL_PAGE_END {
        return None;
    }
    let rest = mem.bytes.get(runtime::fold(addr) as usize..)?;
    let n = rest.iter().position(|&b| b == 0)?;
    rest.get(..n)
}

/// `cstr` as text, as Memory::read_str makes it: UTF-8, else each byte a Latin-1 character.
pub(crate) fn str_a(mem: &Memory<'_>, addr: u32) -> Option<String> {
    let b = cstr(mem, addr)?;
    Some(match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| c as char).collect(),
    })
}

/// The UTF-16 units of the NUL-terminated string at `addr`, without the NUL; None as `cstr`.
pub(crate) fn wstr(mem: &Memory<'_>, addr: u32) -> Option<Vec<u16>> {
    if addr < crate::guest::NULL_PAGE_END {
        return None;
    }
    let rest = mem.bytes.get(runtime::fold(addr) as usize..)?;
    let mut out = Vec::new();
    for c in rest.chunks_exact(2) {
        let &[lo, hi] = c else { return None };
        let u = u16::from_le_bytes([lo, hi]);
        if u == 0 {
            return Some(out);
        }
        out.push(u);
    }
    None
}

/// `wstr` as text (unpaired surrogates replaced).
pub(crate) fn str_w(mem: &Memory<'_>, addr: u32) -> Option<String> {
    wstr(mem, addr).map(|w| String::from_utf16_lossy(&w))
}
