//! mpr.dll (network connections): WNetGetUserA, which Wine answers with the current user.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

/// WNetGetUserA: the current user's name (GetUserNameA's), whatever resource is named.
// Wine: dlls/mpr/wnet.c WNetGetUserA (GetUserNameA(lpUserID, lpBufferSize): WN_SUCCESS, else
// GetLastError(); lpName unread)
#[win32_derive::dllexport]
pub fn WNetGetUserA(ctx: &mut Context, lpName: u32, lpUserID: u32, lpBufferSize: u32) -> u32 {
    let _ = lpName; // Wine: "we should not return ourselves, but the owner of the drive"
    if crate::advapi32::GetUserNameA(
        ctx,
        crate::Ptr::new(lpUserID),
        crate::Ptr::new(lpBufferSize),
    ) {
        0 // WN_SUCCESS
    } else {
        crate::kernel32::last_error()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GetUserNameA's name and size; a short buffer is ERROR_INSUFFICIENT_BUFFER (Wine's
    /// tests/mpr.c test_WNetGetUser: WNetGetUserA with a too-small size).
    #[test]
    fn wnet_get_user_a() {
        let mut ctx = crate::test_util::context();
        ctx.memory.write::<u32>(0x3000, 64);
        assert_eq!(WNetGetUserA(&mut ctx, 0, 0x2000, 0x3000), 0);
        assert_eq!(ctx.memory.read_str(0x2000), "user");
        ctx.memory.write::<u32>(0x3000, 1);
        assert_eq!(WNetGetUserA(&mut ctx, 0, 0x2000, 0x3000), 122);
        assert_eq!(ctx.memory.read::<u32>(0x3000), 5);
    }
}
