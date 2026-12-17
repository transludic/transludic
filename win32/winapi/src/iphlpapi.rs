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

/// GetInterfaceInfo: no adapters, ERROR_NO_DATA (Microsoft's documented answer when none is
/// enabled; Wine lists the host's non-loopback interfaces, refused through faked!). A NULL size
/// pointer is ERROR_INVALID_PARAMETER first, as Wine's.
// Wine: dlls/iphlpapi/iphlpapi_main.c GetInterfaceInfo (!size: ERROR_INVALID_PARAMETER)
#[win32_derive::dllexport]
pub fn GetInterfaceInfo(_ctx: &mut Context, pIfTable: u32, dwOutBufLen: u32) -> u32 {
    let _ = pIfTable;
    if dwOutBufLen == 0 {
        return 87; // ERROR_INVALID_PARAMETER
    }
    crate::faked::faked!(
        "iphlpapi",
        "GetInterfaceInfo: ERROR_NO_DATA, no adapters (the host's aren't exposed)"
    );
    232 // ERROR_NO_DATA
}

/// GetIfEntry: no interface has the row's index: ERROR_INVALID_DATA (Windows' answer for an
/// unknown index in Wine's test; Wine's own is ERROR_FILE_NOT_FOUND). NULL row:
/// ERROR_INVALID_PARAMETER.
// Wine: dlls/iphlpapi/iphlpapi_main.c GetIfEntry (!row: ERROR_INVALID_PARAMETER;
// ConvertInterfaceIndexToLuid's error); tests/iphlpapi.c testGetIfEntry (bogus row:
// ERROR_INVALID_DATA or ERROR_FILE_NOT_FOUND)
#[win32_derive::dllexport]
pub fn GetIfEntry(_ctx: &mut Context, pIfRow: u32) -> u32 {
    if pIfRow == 0 {
        return 87; // ERROR_INVALID_PARAMETER
    }
    crate::faked::faked!(
        "iphlpapi",
        "GetIfEntry: ERROR_INVALID_DATA for every index (no interfaces, not even loopback)"
    );
    13 // ERROR_INVALID_DATA
}

#[cfg(test)]
mod interface_tests {
    use super::*;

    // Wine: dlls/iphlpapi/tests/iphlpapi.c testGetIfEntry (NULL: ERROR_INVALID_PARAMETER; an
    // index no interface has: ERROR_INVALID_DATA on Windows) and GetInterfaceInfo's NULL size.
    #[test]
    fn no_interfaces() {
        let mut ctx = crate::test_util::context();
        assert_eq!(GetIfEntry(&mut ctx, 0), 87);
        assert_eq!(GetIfEntry(&mut ctx, 0x2000), 13);
        assert_eq!(GetInterfaceInfo(&mut ctx, 0x2000, 0), 87);
        ctx.memory.write::<u32>(0x2100, 0x400);
        assert_eq!(GetInterfaceInfo(&mut ctx, 0x2000, 0x2100), 232);
        let snap = crate::faked::snapshot();
        assert!(
            snap.iter()
                .any(|(_, a, w, _)| *a == "iphlpapi" && w.contains("GetIfEntry"))
        );
        assert!(
            snap.iter()
                .any(|(_, a, w, _)| *a == "iphlpapi" && w.contains("GetInterfaceInfo"))
        );
    }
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
