//! wsock32's own exports under Wine 12 (deusex-web tools/wineprobe/tlj_misc1.wine.txt).

use super::*;

/// "wsock32 WSASetLastError(10061): WSAGetLastError 10061 GetLastError 10061",
/// "WSASetLastError(0): GetLastError 0"; ordinal 112 is the same function.
#[test]
fn set_last_error_as_wine() {
    let mut ctx = crate::test_util::context();
    WSASetLastError(&mut ctx, 10061);
    assert_eq!(WSAGetLastError(&mut ctx), 10061);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 10061);
    WSASetLastError(&mut ctx, 0);
    assert_eq!(crate::kernel32::GetLastError(&mut ctx), 0);
    ordinal112(&mut ctx, 10022);
    assert_eq!(ordinal111(&mut ctx), 10022);
}
