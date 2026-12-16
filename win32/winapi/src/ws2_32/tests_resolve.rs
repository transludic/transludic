//! ws2_32's database lookups before WSAStartup: NULL and WSANOTINITIALISED (10093), as Microsoft
//! documents for gethostbyaddr, getservbyname and getservbyport ("A successful WSAStartup call
//! must occur before using this function"). The last error is the thread's, as WSAGetLastError
//! reads it.

use super::*;

#[test]
fn lookups_before_startup_fail_not_initialised() {
    let mut ctx = crate::test_util::context();
    ctx.memory.write::<[u8; 8]>(0x2000, *b"domain\0\0");
    ctx.memory.write::<[u8; 4]>(0x2010, *b"udp\0");
    ctx.memory
        .write::<u32>(0x2020, u32::from_le_bytes([127, 0, 0, 1]));

    crate::kernel32::set_last_error(0xdead_beef);
    assert_eq!(gethostbyaddr(&mut ctx, 0x2020, 4, 2), 0);
    assert_eq!(crate::ws2_32::WSAGetLastError(&mut ctx), 10093);

    crate::kernel32::set_last_error(0xdead_beef);
    assert_eq!(getservbyname(&mut ctx, 0x2000, 0x2010), 0);
    assert_eq!(crate::ws2_32::WSAGetLastError(&mut ctx), 10093);

    crate::kernel32::set_last_error(0xdead_beef);
    assert_eq!(getservbyport(&mut ctx, 53u16.to_be() as i32, 0), 0);
    assert_eq!(crate::ws2_32::WSAGetLastError(&mut ctx), 10093);

    // The ordinals are the same functions.
    crate::kernel32::set_last_error(0);
    assert_eq!(ordinal51(&mut ctx, 0x2020, 4, 2), 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10093);
    crate::kernel32::set_last_error(0);
    assert_eq!(ordinal55(&mut ctx, 0x2000, 0), 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10093);
    crate::kernel32::set_last_error(0);
    assert_eq!(ordinal56(&mut ctx, 23u16.to_be() as i32, 0x2010), 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10093);
}
