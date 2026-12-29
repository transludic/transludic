//! The C runtime version the program loaded. Wine builds dlls/msvcrt's sources once per runtime
//! DLL (msvcrt, msvcr70 ... msvcr120; msvcr71 and msvcr80 set PARENTSRC = ../msvcrt), each with
//! its own _MSVCR_VER, and branches on it inside the bodies (msvcrt.h, _pwctype's bits, ...).
//! winapi has one msvcrt, so a body where Wine branches on _MSVCR_VER asks msvcr_ver() instead.
//! 0 (msvcrt.dll) until the loader maps a versioned runtime (msvcr71, msvcr80) onto it.
// Wine: tools/makedep.c get_crt_define (-D_MSVCR_VER=<n> from the module name "msvcr<n>",
// 0 for msvcrt.dll)
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::sync::atomic::{AtomicU32, Ordering};

static MSVCR_VER: AtomicU32 = AtomicU32::new(0);

/// Wine's _MSVCR_VER for the runtime the program loaded: 0 for msvcrt.dll, 71 for msvcr71.dll,
/// 80 for msvcr80.dll.
pub fn msvcr_ver() -> u32 {
    MSVCR_VER.load(Ordering::Relaxed)
}

/// The value of a runtime DLL name ("msvcr71" -> 71), as makedep's sscanf("msvcr%u"): 0 for
/// msvcrt and anything else.
pub fn msvcr_ver_of(dll: &str) -> u32 {
    let digits: String = dll
        .strip_prefix("msvcr")
        .unwrap_or("")
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().unwrap_or(0)
}

/// Set when the loader maps a versioned runtime onto winapi's msvcrt.
pub fn set_msvcr_ver(ver: u32) {
    MSVCR_VER.store(ver, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// makedep's sscanf("msvcr%u"): msvcrt (no digits) is 0, msvcr71 is 71, msvcr80 is 80.
    #[test]
    fn version_from_dll_name() {
        assert_eq!(msvcr_ver_of("msvcrt"), 0);
        assert_eq!(msvcr_ver_of("msvcr71"), 71);
        assert_eq!(msvcr_ver_of("msvcr80"), 80);
        assert_eq!(msvcr_ver_of("msvcr120"), 120);
        assert_eq!(msvcr_ver_of("kernel32"), 0);
    }
}
