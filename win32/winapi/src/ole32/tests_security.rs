//! CoInitializeSecurity once and twice (Microsoft docs: RPC_E_TOO_LATE once already called).

use super::*;

#[test]
fn co_initialize_security_once() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::co_initialize_security_once"),
        || {
            let mut ctx = crate::test_util::context();
            // Crysis-style: RPC_C_AUTHN_LEVEL_DEFAULT (0), RPC_C_IMP_LEVEL_IMPERSONATE (3).
            assert_eq!(
                CoInitializeSecurity(&mut ctx, 0, -1, 0, 0, 0, 3, 0, 0, 0),
                0
            );
            assert_eq!(
                CoInitializeSecurity(&mut ctx, 0, -1, 0, 0, 0, 3, 0, 0, 0),
                RPC_E_TOO_LATE
            );
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, w, n)| *area == "ole32"
                        && w.starts_with("CoInitializeSecurity")
                        && *n == 1)
            );
        },
    );
}
