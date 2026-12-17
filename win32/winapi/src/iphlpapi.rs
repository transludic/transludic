//! IP helper: no network adapters are reported (id Tech 4 asks for MAC addresses for its
//! network identity).

use runtime::Context;

/// GetAdaptersInfo: no adapters, ERROR_NO_DATA (232), which Windows returns when the machine has
/// none; Wine lists the host's (refused through faked!: no host network is exposed). A NULL size
/// pointer is ERROR_INVALID_PARAMETER first, as Wine's. Issue 1126: an unregistered refusal.
// provenance: wine-informed dlls/iphlpapi/iphlpapi_main.c GetAdaptersInfo
// Wine: dlls/iphlpapi/iphlpapi_main.c GetAdaptersInfo (!size: ERROR_INVALID_PARAMETER)
#[win32_derive::dllexport]
pub fn GetAdaptersInfo(_ctx: &mut Context, _AdapterInfo: u32, SizePointer: u32) -> u32 {
    if SizePointer == 0 {
        return 87; // ERROR_INVALID_PARAMETER
    }
    crate::faked::faked!(
        "iphlpapi",
        "GetAdaptersInfo: ERROR_NO_DATA, no adapters (the host's aren't exposed)"
    );
    232 // ERROR_NO_DATA
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_adapters_info_none() {
        let mut ctx = crate::test_util::context();
        assert_eq!(GetAdaptersInfo(&mut ctx, 0x2000, 0), 87);
        ctx.memory.write::<u32>(0x2100, 0x400);
        assert_eq!(GetAdaptersInfo(&mut ctx, 0x2000, 0x2100), 232);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, _, _)| *area == "iphlpapi")
        );
    }
}
