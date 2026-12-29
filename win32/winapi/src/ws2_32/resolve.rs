//! ws2_32's address and service database lookups (gethostbyaddr, getservbyname, getservbyport),
//! which Crysis imports through wsock32. ws2_32's own WSAStartup is refused (see ws2_32.rs;
//! wsock32's null network answers these itself while it runs), and Microsoft documents WSANOTINITIALISED for each of these before a successful
//! WSAStartup, so each returns NULL with that last error, as gethostbyname and getaddrinfo do.
//! Wine has no num_startup check in these three: it looks the address up and reads the services
//! file without WSAStartup. Each is therefore registered as faked.

use runtime::Context;

/// NULL with WSANOTINITIALISED as the last error (WSANO_RECOVERY on a host network).
fn not_started() -> u32 {
    crate::kernel32::set_last_error(super::no_lookup_error());
    0
}

/// gethostbyaddr before WSAStartup: NULL, WSANOTINITIALISED (Microsoft's documented error).
// provenance: wine-informed dlls/ws2_32/protocol.c gethostbyaddr
// Wine: dlls/ws2_32/protocol.c gethostbyaddr (no num_startup check: looks the address up; SetLastError(ret))
#[win32_derive::dllexport]
pub fn gethostbyaddr(_ctx: &mut Context, addr: u32, len: i32, family: i32) -> u32 {
    let _ = (addr, len, family);
    crate::faked::faked!(
        "ws2_32",
        "gethostbyaddr: NULL, WSANOTINITIALISED or on a host network WSANO_RECOVERY (nothing is looked up; Wine resolves without WSAStartup)"
    );
    not_started()
}

/// gethostbyaddr by ordinal (ws2_32.spec 51).
// Wine: dlls/ws2_32/ws2_32.spec 51 gethostbyaddr
#[win32_derive::dllexport]
pub fn ordinal51(ctx: &mut Context, addr: u32, len: i32, family: i32) -> u32 {
    gethostbyaddr(ctx, addr, len, family)
}

/// getservbyname before WSAStartup: NULL, WSANOTINITIALISED (Microsoft's documented error).
// provenance: wine-informed dlls/ws2_32/protocol.c getservbyname
// Wine: dlls/ws2_32/protocol.c getservbyname (no num_startup check: reads the services file)
#[win32_derive::dllexport]
pub fn getservbyname(_ctx: &mut Context, name: u32, proto: u32) -> u32 {
    let _ = (name, proto);
    crate::faked::faked!(
        "ws2_32",
        "getservbyname: NULL, WSANOTINITIALISED or on a host network WSANO_RECOVERY (nothing is looked up; Wine reads the services file without WSAStartup)"
    );
    not_started()
}

/// getservbyname by ordinal (ws2_32.spec 55).
// Wine: dlls/ws2_32/ws2_32.spec 55 getservbyname
#[win32_derive::dllexport]
pub fn ordinal55(ctx: &mut Context, name: u32, proto: u32) -> u32 {
    getservbyname(ctx, name, proto)
}

/// getservbyport before WSAStartup: NULL, WSANOTINITIALISED (Microsoft's documented error).
// provenance: wine-informed dlls/ws2_32/protocol.c getservbyport
// Wine: dlls/ws2_32/protocol.c getservbyport (no num_startup check: reads the services file)
#[win32_derive::dllexport]
pub fn getservbyport(_ctx: &mut Context, port: i32, proto: u32) -> u32 {
    let _ = (port, proto);
    crate::faked::faked!(
        "ws2_32",
        "getservbyport: NULL, WSANOTINITIALISED or on a host network WSANO_RECOVERY (nothing is looked up; Wine reads the services file without WSAStartup)"
    );
    not_started()
}

/// getservbyport by ordinal (ws2_32.spec 56).
// Wine: dlls/ws2_32/ws2_32.spec 56 getservbyport
#[win32_derive::dllexport]
pub fn ordinal56(ctx: &mut Context, port: i32, proto: u32) -> u32 {
    getservbyport(ctx, port, proto)
}

#[cfg(test)]
#[path = "tests_resolve.rs"]
mod tests;
