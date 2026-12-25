// SPDX-License-Identifier: Apache-2.0
//! Unit tests for GetTokenInformation (TokenUser, TokenGroups, TokenOwner, TokenPrimaryGroup,
//! TokenType, TokenImpersonationLevel, TokenElevationType, TokenElevation,
//! TokenVirtualizationEnabled, TokenIntegrityLevel, buffer sizing and invalid handle checks).

use super::*;

#[test]
fn get_token_information_classes_and_sizing() {
    let mut ctx = crate::test_util::context();
    ctx.thread_id = 0x7b01;
    let tok = crate::advapi32::TOKEN_HANDLE;
    let buf = 0x2000;
    let ret_len = 0x3000;

    // Invalid token handle -> ERROR_INVALID_HANDLE (6).
    assert!(!GetTokenInformation(&mut ctx, 0, 1, buf, 256, ret_len));
    assert_eq!(crate::kernel32::last_error(), 6);
    assert!(!GetTokenInformation(&mut ctx, 0x1234, 18, buf, 4, ret_len));
    assert_eq!(crate::kernel32::last_error(), 6);

    // TokenElevationType (18): TokenElevationTypeFull (2).
    assert!(GetTokenInformation(&mut ctx, tok, 18, buf, 4, ret_len));
    assert_eq!(ctx.memory.read::<u32>(ret_len), 4);
    assert_eq!(ctx.memory.read::<u32>(buf), 2);

    // TokenElevation (20): TokenIsElevated = 1.
    assert!(GetTokenInformation(&mut ctx, tok, 20, buf, 4, ret_len));
    assert_eq!(ctx.memory.read::<u32>(buf), 1);

    // TokenVirtualizationEnabled (24): 0.
    assert!(GetTokenInformation(&mut ctx, tok, 24, buf, 4, ret_len));
    assert_eq!(ctx.memory.read::<u32>(buf), 0);

    // TokenType (8): TokenPrimary (1) when not impersonating.
    assert!(GetTokenInformation(&mut ctx, tok, 8, buf, 4, ret_len));
    assert_eq!(ctx.memory.read::<u32>(buf), 1);

    // TokenImpersonationLevel (9) on primary token -> ERROR_INVALID_PARAMETER (87).
    assert!(!GetTokenInformation(&mut ctx, tok, 9, buf, 4, ret_len));
    assert_eq!(crate::kernel32::last_error(), 87);

    // After ImpersonateSelf(SecurityImpersonation = 2), TokenType = 2 and level = 2.
    assert!(ImpersonateSelf(&mut ctx, 2));
    assert!(GetTokenInformation(&mut ctx, tok, 8, buf, 4, ret_len));
    assert_eq!(ctx.memory.read::<u32>(buf), 2);
    assert!(GetTokenInformation(&mut ctx, tok, 9, buf, 4, ret_len));
    assert_eq!(ctx.memory.read::<u32>(buf), 2);
    assert!(RevertToSelf(&mut ctx));

    // TokenUser (1): 2-call sizing pattern (NULL, 0) -> ERROR_INSUFFICIENT_BUFFER (122).
    assert!(!GetTokenInformation(&mut ctx, tok, 1, 0, 0, ret_len));
    assert_eq!(crate::kernel32::last_error(), 122);
    let needed = ctx.memory.read::<u32>(ret_len);
    assert_eq!(needed, 36);
    assert!(GetTokenInformation(&mut ctx, tok, 1, buf, needed, ret_len));
    let sid_ptr = ctx.memory.read::<u32>(buf);
    assert_eq!(sid_ptr, buf + 8);
    assert_eq!(ctx.memory.read::<u8>(sid_ptr), 1); // SID_REVISION
    assert_eq!(ctx.memory.read::<u8>(sid_ptr + 1), 5); // 5 subauthorities

    // TokenGroups (2): 2 groups (Administrators + Everyone).
    assert!(!GetTokenInformation(&mut ctx, tok, 2, 0, 0, ret_len));
    assert_eq!(crate::kernel32::last_error(), 122);
    let g_needed = ctx.memory.read::<u32>(ret_len);
    assert!(GetTokenInformation(
        &mut ctx, tok, 2, buf, g_needed, ret_len
    ));
    assert_eq!(ctx.memory.read::<u32>(buf), 2);
    let g0_sid = ctx.memory.read::<u32>(buf + 4);
    let g1_sid = ctx.memory.read::<u32>(buf + 12);
    assert_eq!(ctx.memory.read::<u32>(g0_sid + 12), 544); // Administrators
    assert_eq!(ctx.memory.read::<u32>(g1_sid + 8), 0); // Everyone

    // TokenOwner (4) and TokenPrimaryGroup (5): Administrators SID.
    for cls in [4u32, 5] {
        assert!(!GetTokenInformation(&mut ctx, tok, cls, 0, 0, ret_len));
        assert_eq!(crate::kernel32::last_error(), 122);
        let n = ctx.memory.read::<u32>(ret_len);
        assert!(GetTokenInformation(&mut ctx, tok, cls, buf, n, ret_len));
        let ptr = ctx.memory.read::<u32>(buf);
        assert_eq!(ptr, buf + 4);
        assert_eq!(ctx.memory.read::<u32>(ptr + 12), 544);
    }
}
