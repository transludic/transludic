//! CryptoAPI argument validation and invalid-handle error checks.

use super::*;
use crate::kernel32::{GetLastError, set_last_error};

const ERROR_INVALID_PARAMETER: u32 = 87;
const NTE_PROV_TYPE_NOT_DEF: u32 = 0x8009_0017;

/// CryptAcquireContextA argument checks: type 0 or past MAXPROVTYPES (999) is NTE_BAD_PROV_TYPE,
/// NULL phProv is ERROR_INVALID_PARAMETER, and an unregistered type (999) is NTE_PROV_TYPE_NOT_DEF.
#[test]
fn acquire_context_validation() {
    let mut ctx = crate::test_util::context();
    for t in [0, 1000] {
        assert!(!CryptAcquireContextA(&mut ctx, 0x2000, 0, 0, t, 0));
        assert_eq!(GetLastError(&mut ctx), 0x8009_0014, "type {t}");
    }
    assert!(!CryptAcquireContextA(&mut ctx, 0, 0, 0, 1, 0));
    assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
    set_last_error(0xdead_beef);
    assert!(!CryptAcquireContextA(&mut ctx, 0x2000, 0, 0, 999, 0));
    assert_eq!(GetLastError(&mut ctx), NTE_PROV_TYPE_NOT_DEF);
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, area, what, n)| *area == "advapi32"
                && what.contains("CryptAcquireContext: unsupported provider type")
                && *n > 0)
    );
}

/// Every other function, with NULL and a bogus handle: FALSE, ERROR_INVALID_PARAMETER (Wine), where
/// CryptReleaseContext and CryptDestroyHash said TRUE and the rest left the last error alone.
#[test]
fn handles_are_invalid_parameters() {
    let mut ctx = crate::test_util::context();
    for h in [0u32, 0x1234_5678] {
        let calls: [(&str, bool); 10] = [
            ("CryptReleaseContext", CryptReleaseContext(&mut ctx, h, 0)),
            ("CryptGenRandom", CryptGenRandom(&mut ctx, h, 16, 0x2000)),
            (
                "CryptCreateHash",
                CryptCreateHash(&mut ctx, h, 0x8003, 0, 0, 0x2000),
            ),
            ("CryptHashData", CryptHashData(&mut ctx, h, 0x2000, 4, 0)),
            (
                "CryptGetHashParam",
                CryptGetHashParam(&mut ctx, h, 2, 0x2000, 0x2100, 0),
            ),
            ("CryptDestroyHash", CryptDestroyHash(&mut ctx, h)),
            ("CryptDestroyKey", CryptDestroyKey(&mut ctx, h)),
            (
                "CryptImportKey",
                CryptImportKey(&mut ctx, h, 0x2000, 16, 0, 0, 0x2100),
            ),
            (
                "CryptSignHashA",
                CryptSignHashA(&mut ctx, h, 2, 0, 0, 0x2000, 0x2100),
            ),
            (
                "CryptVerifySignatureA",
                CryptVerifySignatureA(&mut ctx, h, 0x2000, 16, 0, 0, 0),
            ),
        ];
        for (name, ok) in calls {
            assert!(!ok, "{name}({h:#x})");
        }
        // Each sets ERROR_INVALID_PARAMETER: check one after a sentinel.
        set_last_error(0xdead_beef);
        assert!(!CryptHashData(&mut ctx, h, 0x2000, 4, 0));
        assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
        set_last_error(0xdead_beef);
        assert!(!CryptReleaseContext(&mut ctx, h, 0));
        assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
    }
}
