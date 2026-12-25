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

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const IP_BUF_TOO_SMALL: u32 = 11001;
const IP_REQ_TIMED_OUT: u32 = 11010;
const INVALID_HANDLE_VALUE: u32 = u32::MAX;
/// sizeof(ICMP_ECHO_REPLY) on 32-bit Windows.
const SIZEOF_ICMP_ECHO_REPLY: u32 = 28;

static ICMP_HANDLES: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
static NEXT_ICMP_HANDLE: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0x001c_0004);

fn icmp_handles() -> std::sync::MutexGuard<'static, Vec<u32>> {
    ICMP_HANDLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// GetIpAddrTable: reports an empty IPv4 address table (`dwNumEntries = 0`) because no host
/// network interfaces are exposed. Validates `pdwSize` and buffer size first.
// provenance: wine-informed dlls/iphlpapi/iphlpapi_main.c GetIpAddrTable
// Wine: dlls/iphlpapi/iphlpapi_main.c GetIpAddrTable (!size -> ERROR_INVALID_PARAMETER; !table || *size < needed -> ERROR_INSUFFICIENT_BUFFER)
#[win32_derive::dllexport]
pub fn GetIpAddrTable(ctx: &mut Context, pIpAddrTable: u32, pdwSize: u32, bOrder: bool) -> u32 {
    let _ = bOrder;
    if pdwSize == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let Some(size_bytes) = crate::guest::user_bytes(&ctx.memory, pdwSize, 4) else {
        return ERROR_INVALID_PARAMETER;
    };
    let have = <[u8; 4]>::try_from(size_bytes)
        .map(u32::from_le_bytes)
        .unwrap_or(0);
    let needed: u32 = 4; // dwNumEntries alone for 0 rows
    if pIpAddrTable == 0 || have < needed {
        let _ = crate::guest::write_user(&mut ctx.memory, pdwSize, &needed.to_le_bytes());
        return ERROR_INSUFFICIENT_BUFFER;
    }
    crate::faked::faked!(
        "iphlpapi",
        "GetIpAddrTable: 0 entries (host IPv4 addresses are not exposed)"
    );
    let _ = crate::guest::write_user(&mut ctx.memory, pIpAddrTable, &0u32.to_le_bytes());
    let _ = crate::guest::write_user(&mut ctx.memory, pdwSize, &needed.to_le_bytes());
    0 // NO_ERROR
}

/// IcmpCreateFile: allocates a synthetic ICMP handle for subsequent `IcmpSendEcho` /
/// `IcmpCloseHandle` calls (no host raw ICMP sockets are opened).
// provenance: wine-informed dlls/iphlpapi/iphlpapi_main.c IcmpCreateFile
// Wine: dlls/iphlpapi/iphlpapi_main.c IcmpCreateFile (returns handle, or INVALID_HANDLE_VALUE on error)
#[win32_derive::dllexport]
pub fn IcmpCreateFile(_ctx: &mut Context) -> u32 {
    let h = NEXT_ICMP_HANDLE.fetch_add(4, std::sync::atomic::Ordering::Relaxed);
    if h == 0 || h == INVALID_HANDLE_VALUE {
        crate::kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return INVALID_HANDLE_VALUE;
    }
    icmp_handles().push(h);
    crate::faked::faked!(
        "iphlpapi",
        "IcmpCreateFile: synthetic ICMP handle (no host raw ICMP sockets)"
    );
    h
}

/// IcmpCloseHandle: closes a handle returned by `IcmpCreateFile`.
// provenance: wine-informed dlls/iphlpapi/iphlpapi_main.c IcmpCloseHandle
// Wine: dlls/iphlpapi/iphlpapi_main.c IcmpCloseHandle (NULL or INVALID_HANDLE_VALUE -> FALSE)
#[win32_derive::dllexport]
pub fn IcmpCloseHandle(_ctx: &mut Context, IcmpHandle: u32) -> bool {
    if IcmpHandle == 0 || IcmpHandle == INVALID_HANDLE_VALUE {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let mut handles = icmp_handles();
    let Some(pos) = handles.iter().position(|&h| h == IcmpHandle) else {
        drop(handles);
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    handles.remove(pos);
    true
}

/// IcmpSendEcho: validates the handle and reply buffer, then fails offline with
/// `IP_REQ_TIMED_OUT` (no host raw ICMP sockets).
// provenance: wine-informed dlls/iphlpapi/iphlpapi_main.c IcmpSendEcho
// Wine: dlls/iphlpapi/iphlpapi_main.c IcmpSendEcho -> IcmpSendEcho2Ex
#[win32_derive::dllexport]
pub fn IcmpSendEcho(
    _ctx: &mut Context,
    IcmpHandle: u32,
    DestinationAddress: u32,
    RequestData: u32,
    RequestSize: u32,
    RequestOptions: u32,
    ReplyBuffer: u32,
    ReplySize: u32,
    Timeout: u32,
) -> u32 {
    let _ = (
        DestinationAddress,
        RequestData,
        RequestSize,
        RequestOptions,
        Timeout,
    );
    if !icmp_handles().contains(&IcmpHandle) {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    if ReplyBuffer == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if ReplySize < SIZEOF_ICMP_ECHO_REPLY {
        crate::kernel32::set_last_error(IP_BUF_TOO_SMALL);
        return 0;
    }
    crate::faked::faked!(
        "iphlpapi",
        "IcmpSendEcho: 0 replies, IP_REQ_TIMED_OUT (no host raw ICMP sockets)"
    );
    crate::kernel32::set_last_error(IP_REQ_TIMED_OUT);
    0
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

    #[test]
    fn ip_addr_table_and_icmp_lifecycle() {
        let mut ctx = crate::test_util::context();
        // GetIpAddrTable validation and empty table.
        assert_eq!(GetIpAddrTable(&mut ctx, 0x2000, 0, false), 87);
        ctx.memory.write::<u32>(0x2100, 0);
        assert_eq!(GetIpAddrTable(&mut ctx, 0, 0x2100, false), 122);
        assert_eq!(ctx.memory.read::<u32>(0x2100), 4);
        ctx.memory.write::<u32>(0x2000, 0xdead_beef);
        assert_eq!(GetIpAddrTable(&mut ctx, 0x2000, 0x2100, true), 0);
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0);

        // ICMP handle create -> send echo -> close -> double close.
        let h = IcmpCreateFile(&mut ctx);
        assert!(h != 0 && h != INVALID_HANDLE_VALUE);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, what, _)| *area == "iphlpapi" && what.contains("IcmpCreateFile"))
        );
        assert_eq!(
            IcmpSendEcho(&mut ctx, h, 0x0100_007f, 0, 0, 0, 0, 32, 100),
            0
        );
        assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
        assert_eq!(
            IcmpSendEcho(&mut ctx, h, 0x0100_007f, 0, 0, 0, 0x2200, 8, 100),
            0
        );
        assert_eq!(crate::kernel32::last_error(), IP_BUF_TOO_SMALL);
        assert_eq!(
            IcmpSendEcho(&mut ctx, h, 0x0100_007f, 0, 0, 0, 0x2200, 32, 100),
            0
        );
        assert_eq!(crate::kernel32::last_error(), IP_REQ_TIMED_OUT);
        assert!(IcmpCloseHandle(&mut ctx, h));
        assert!(!IcmpCloseHandle(&mut ctx, h));
        assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);
        assert_eq!(
            IcmpSendEcho(&mut ctx, h, 0x0100_007f, 0, 0, 0, 0x2200, 32, 100),
            0
        );
        assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);
    }
}
