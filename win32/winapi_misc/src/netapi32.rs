// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// netbios follows Wine (found by the provenance review, issue 628 follow-up); the rest is this
// project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/netapi32/netbios.c:
//   Copyright (c) 2003 Juan Lang
// Wine 12.0-rc1 dlls/dsrole/dsrole.c:
//   Copyright 2001 Mike McCormack
//   Copyright 2002 Andriy Palamarchuk
//   Copyright 2003 Juan Lang
//   Copyright 2005,2006 Paul Vriens
//   Copyright 2006 Robert Reif
//   Copyright 2013 Hans Leidekker for CodeWeavers
//   Copyright 2020 Dmitry Timoshkov
// Wine 12.0-rc1 dlls/netapi32/netapi32.c:
//   Copyright 2001 Mike McCormack
//   Copyright 2002 Andriy Palamarchuk
//   Copyright 2003 Juan Lang
//   Copyright 2005,2006 Paul Vriens
//   Copyright 2006 Robert Reif
//   Copyright 2013 Hans Leidekker for CodeWeavers
//   Copyright 2020 Dmitry Timoshkov
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! netapi32.dll: Netbios, which games call to read a network adapter's MAC address (NCBENUM,
//! NCBRESET, NCBASTAT) for a machine id. A browser page has no NetBIOS adapter: every answer is
//! Wine's on a machine whose NetBT transport finds no network interface.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

const NERR_SUCCESS: u32 = 0;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
const ERROR_INVALID_LEVEL: u32 = 124;
const RPC_X_NULL_REF_POINTER: u32 = 1780;

fn alloc_apibuf(ctx: &mut Context, byte_count: u32) -> Option<u32> {
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let ptr = crate::kernel32::HeapAlloc(
        ctx,
        heap,
        crate::kernel32::HEAP_FLAGS::ZERO_MEMORY,
        byte_count,
    );
    (ptr != 0).then_some(ptr)
}

fn write_wstr_bytes(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// NetApiBufferAllocate: allocates a zeroed buffer from the process heap.
// Wine: dlls/netutils/main.c NetApiBufferAllocate (!Buffer -> ERROR_INVALID_PARAMETER without
// changing LastError; HeapAlloc(GetProcessHeap(), HEAP_ZERO_MEMORY, ByteCount)).
#[win32_derive::dllexport]
pub fn NetApiBufferAllocate(ctx: &mut Context, ByteCount: u32, Buffer: u32) -> u32 {
    if Buffer == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if crate::guest::user_bytes(&ctx.memory, Buffer, 4).is_none() {
        crate::guest::bad_pointer("NetApiBufferAllocate", Buffer);
        return ERROR_INVALID_PARAMETER;
    }
    let Some(ptr) = alloc_apibuf(ctx, ByteCount) else {
        let _ = crate::guest::write_user(&mut ctx.memory, Buffer, &0u32.to_le_bytes());
        return ERROR_NOT_ENOUGH_MEMORY;
    };
    if !crate::guest::write_user(&mut ctx.memory, Buffer, &ptr.to_le_bytes()) {
        let _ = NetApiBufferFree(ctx, ptr);
        crate::guest::bad_pointer("NetApiBufferAllocate", Buffer);
        return ERROR_INVALID_PARAMETER;
    }
    NERR_SUCCESS
}

/// NetApiBufferReallocate: resizes, allocates (OldBuffer == 0), or frees (NewByteCount == 0)
/// a NetApiBuffer allocation.
// Wine: dlls/netutils/main.c NetApiBufferReallocate
#[win32_derive::dllexport]
pub fn NetApiBufferReallocate(
    ctx: &mut Context,
    OldBuffer: u32,
    NewByteCount: u32,
    NewBuffer: u32,
) -> u32 {
    if NewBuffer == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    // Validate NewBuffer before freeing or reallocating OldBuffer (W12).
    if crate::guest::user_bytes(&ctx.memory, NewBuffer, 4).is_none() {
        crate::guest::bad_pointer("NetApiBufferReallocate", NewBuffer);
        return ERROR_INVALID_PARAMETER;
    }
    if NewByteCount == 0 {
        if OldBuffer != 0 {
            let heap = crate::kernel32::GetProcessHeap(ctx);
            if !crate::kernel32::HeapFree(ctx, heap, 0, crate::Ptr::new(OldBuffer)) {
                return crate::kernel32::last_error();
            }
        }
        let _ = crate::guest::write_user(&mut ctx.memory, NewBuffer, &0u32.to_le_bytes());
        return NERR_SUCCESS;
    }
    if OldBuffer == 0 {
        return NetApiBufferAllocate(ctx, NewByteCount, NewBuffer);
    }
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let new_ptr = crate::kernel32::HeapReAlloc(
        ctx,
        heap,
        crate::kernel32::HEAP_FLAGS::ZERO_MEMORY,
        crate::Ptr::new(OldBuffer),
        NewByteCount,
    );
    if new_ptr == 0 {
        // Wine: dlls/netutils/main.c writes NULL to *NewBuffer on allocation failure.
        let _ = crate::guest::write_user(&mut ctx.memory, NewBuffer, &0u32.to_le_bytes());
        return crate::kernel32::last_error();
    }
    let _ = crate::guest::write_user(&mut ctx.memory, NewBuffer, &new_ptr.to_le_bytes());
    NERR_SUCCESS
}

/// NetApiBufferSize: returns the byte size of an allocated NetApiBuffer.
// Wine: dlls/netutils/main.c NetApiBufferSize (!Buffer || !ByteCount -> ERROR_INVALID_PARAMETER;
// HeapSize == ~0 -> *ByteCount = 0)
#[win32_derive::dllexport]
pub fn NetApiBufferSize(ctx: &mut Context, Buffer: u32, ByteCount: u32) -> u32 {
    if Buffer == 0 || ByteCount == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let raw = crate::kernel32::HeapSize(ctx, heap, 0, crate::Ptr::new(Buffer));
    let size = if raw == u32::MAX { 0 } else { raw };
    if !crate::guest::write_user(&mut ctx.memory, ByteCount, &size.to_le_bytes()) {
        crate::guest::bad_pointer("NetApiBufferSize", ByteCount);
        return ERROR_INVALID_PARAMETER;
    }
    NERR_SUCCESS
}

/// NetApiBufferFree: frees a buffer allocated by NetApiBufferAllocate through HeapFree
/// (validating live heap blocks so double-frees and stray pointers cannot corrupt the heap).
// Wine: dlls/netutils/main.c NetApiBufferFree (HeapFree(GetProcessHeap(), 0, Buffer); NERR_Success)
#[win32_derive::dllexport]
pub fn NetApiBufferFree(ctx: &mut Context, Buffer: u32) -> u32 {
    if Buffer == 0 {
        return NERR_SUCCESS;
    }
    let heap = crate::kernel32::GetProcessHeap(ctx);
    let _ = crate::kernel32::HeapFree(ctx, heap, 0, crate::Ptr::new(Buffer));
    NERR_SUCCESS
}

/// DsRoleGetPrimaryDomainInformation: reports a standalone workstation in WORKGROUP for level 1,
/// and ERROR_CALL_NOT_IMPLEMENTED for levels 2 and 3.
// Wine: dlls/dsrole/dsrole.c DsRoleGetPrimaryDomainInformation (!Buffer or level outside 1..=3 ->
// ERROR_INVALID_PARAMETER; *Buffer = NULL; level 1 -> standalone workstation; levels 2 & 3 ->
// ERROR_CALL_NOT_IMPLEMENTED).
// provenance: wine-port dlls/dsrole/dsrole.c DsRoleGetPrimaryDomainInformation (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn DsRoleGetPrimaryDomainInformation(
    ctx: &mut Context,
    lpServer: u32,
    InfoLevel: u32,
    Buffer: u32,
) -> u32 {
    if Buffer == 0 || !(1..=3).contains(&InfoLevel) {
        return ERROR_INVALID_PARAMETER;
    }
    if !crate::guest::write_user(&mut ctx.memory, Buffer, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("DsRoleGetPrimaryDomainInformation", Buffer);
        return ERROR_INVALID_PARAMETER;
    }
    if lpServer != 0 {
        crate::faked::faked!(
            "netapi32",
            "DsRoleGetPrimaryDomainInformation: remote server name ignored; reports local standalone workstation"
        );
    }
    let ptr = match InfoLevel {
        1 => {
            crate::faked::faked!(
                "netapi32",
                "DsRoleGetPrimaryDomainInformation: returns invented standalone workstation in \"WORKGROUP\""
            );
            // DSROLE_PRIMARY_DOMAIN_INFO_BASIC (36 bytes on i386: MachineRole u32, Flags u32,
            // DomainNameFlat ptr, DomainNameDns ptr, DomainForestName ptr, DomainGuid 16 bytes)
            // followed by L"WORKGROUP\0".
            let wg = write_wstr_bytes("WORKGROUP");
            let total = 36u32.saturating_add(wg.len() as u32);
            let Some(p) = alloc_apibuf(ctx, total) else {
                return ERROR_NOT_ENOUGH_MEMORY;
            };
            let name_ptr = p.wrapping_add(36);
            if !crate::guest::write_user(
                &mut ctx.memory,
                p.wrapping_add(8),
                &name_ptr.to_le_bytes(),
            ) || !crate::guest::write_user(&mut ctx.memory, name_ptr, &wg)
            {
                let _ = NetApiBufferFree(ctx, p);
                return ERROR_NOT_ENOUGH_MEMORY;
            }
            p
        }
        2 | 3 => {
            // Wine: dlls/dsrole/dsrole.c returns ERROR_CALL_NOT_IMPLEMENTED for levels 2 and 3.
            return ERROR_CALL_NOT_IMPLEMENTED;
        }
        _ => return ERROR_INVALID_PARAMETER,
    };
    if !crate::guest::write_user(&mut ctx.memory, Buffer, &ptr.to_le_bytes()) {
        let _ = NetApiBufferFree(ctx, ptr);
        crate::guest::bad_pointer("DsRoleGetPrimaryDomainInformation", Buffer);
        return ERROR_INVALID_PARAMETER;
    }
    NERR_SUCCESS
}

/// DsRoleFreeMemory: frees memory allocated by DsRoleGetPrimaryDomainInformation.
// Wine: dlls/netapi32/netapi32.c DsRoleFreeMemory (HeapFree / NetApiBufferFree)
#[win32_derive::dllexport]
pub fn DsRoleFreeMemory(ctx: &mut Context, Buffer: u32) {
    let _ = NetApiBufferFree(ctx, Buffer);
}

/// NetpGetComputerName: allocates and returns the local computer name ("THESEUS") in a NetApiBuffer.
// Wine: dlls/wkscli/wkscli.c NetpGetComputerName
#[win32_derive::dllexport]
pub fn NetpGetComputerName(ctx: &mut Context, lpBuffer: u32) -> u32 {
    if lpBuffer == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if crate::guest::user_bytes(&ctx.memory, lpBuffer, 4).is_none() {
        crate::guest::bad_pointer("NetpGetComputerName", lpBuffer);
        return ERROR_INVALID_PARAMETER;
    }
    crate::faked::faked!(
        "netapi32",
        "NetpGetComputerName: returns invented computer name \"THESEUS\""
    );
    let name = write_wstr_bytes("THESEUS");
    let Some(p) = alloc_apibuf(ctx, name.len() as u32) else {
        return ERROR_NOT_ENOUGH_MEMORY;
    };
    let _ = crate::guest::write_user(&mut ctx.memory, p, &name);
    let _ = crate::guest::write_user(&mut ctx.memory, lpBuffer, &p.to_le_bytes());
    NERR_SUCCESS
}

/// NetWkstaUserGetInfo: returns user/workstation info for levels 0, 1, and 1101 in a NetApiBuffer.
// Wine: dlls/wkscli/wkscli.c NetWkstaUserGetInfo
// provenance: wine-port dlls/netapi32/netapi32.c NetWkstaUserGetInfo (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn NetWkstaUserGetInfo(ctx: &mut Context, reserved: u32, level: u32, bufptr: u32) -> u32 {
    if reserved != 0 || bufptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    crate::faked::faked!(
        "netapi32",
        "NetWkstaUserGetInfo: returns invented local user/workgroup/server names"
    );
    let user = write_wstr_bytes("user");
    let domain = write_wstr_bytes("WORKGROUP");
    let oth = write_wstr_bytes("");
    let server = write_wstr_bytes("THESEUS");
    let ptr = match level {
        0 => {
            // WKSTA_USER_INFO_0: 1 pointer (4 bytes) + user string.
            let total = 4u32.saturating_add(user.len() as u32);
            let Some(p) = alloc_apibuf(ctx, total) else {
                return ERROR_NOT_ENOUGH_MEMORY;
            };
            let u_ptr = p.wrapping_add(4);
            let _ = crate::guest::write_user(&mut ctx.memory, p, &u_ptr.to_le_bytes());
            let _ = crate::guest::write_user(&mut ctx.memory, u_ptr, &user);
            p
        }
        1 => {
            // WKSTA_USER_INFO_1: 4 pointers (16 bytes) + 4 strings.
            let total = 16u32
                .saturating_add(user.len() as u32)
                .saturating_add(domain.len() as u32)
                .saturating_add(oth.len() as u32)
                .saturating_add(server.len() as u32);
            let Some(p) = alloc_apibuf(ctx, total) else {
                return ERROR_NOT_ENOUGH_MEMORY;
            };
            let u_ptr = p.wrapping_add(16);
            let d_ptr = u_ptr.wrapping_add(user.len() as u32);
            let o_ptr = d_ptr.wrapping_add(domain.len() as u32);
            let s_ptr = o_ptr.wrapping_add(oth.len() as u32);
            let _ = crate::guest::write_user(&mut ctx.memory, p, &u_ptr.to_le_bytes());
            let _ =
                crate::guest::write_user(&mut ctx.memory, p.wrapping_add(4), &d_ptr.to_le_bytes());
            let _ =
                crate::guest::write_user(&mut ctx.memory, p.wrapping_add(8), &o_ptr.to_le_bytes());
            let _ =
                crate::guest::write_user(&mut ctx.memory, p.wrapping_add(12), &s_ptr.to_le_bytes());
            let _ = crate::guest::write_user(&mut ctx.memory, u_ptr, &user);
            let _ = crate::guest::write_user(&mut ctx.memory, d_ptr, &domain);
            let _ = crate::guest::write_user(&mut ctx.memory, o_ptr, &oth);
            let _ = crate::guest::write_user(&mut ctx.memory, s_ptr, &server);
            p
        }
        1101 => {
            // WKSTA_USER_INFO_1101: 1 pointer (4 bytes) + oth_domains string.
            let total = 4u32.saturating_add(oth.len() as u32);
            let Some(p) = alloc_apibuf(ctx, total) else {
                return ERROR_NOT_ENOUGH_MEMORY;
            };
            let o_ptr = p.wrapping_add(4);
            let _ = crate::guest::write_user(&mut ctx.memory, p, &o_ptr.to_le_bytes());
            let _ = crate::guest::write_user(&mut ctx.memory, o_ptr, &oth);
            p
        }
        _ => return ERROR_INVALID_LEVEL,
    };
    if !crate::guest::write_user(&mut ctx.memory, bufptr, &ptr.to_le_bytes()) {
        let _ = NetApiBufferFree(ctx, ptr);
        crate::guest::bad_pointer("NetWkstaUserGetInfo", bufptr);
        return ERROR_INVALID_PARAMETER;
    }
    NERR_SUCCESS
}

/// NetWkstaTransportEnum: validates parameters and returns one synthetic loopback transport entry.
// Wine: dlls/wkscli/wkscli.c NetWkstaTransportEnum; dlls/netapi32/tests/wksta.c run_wkstatransportenum_tests
#[win32_derive::dllexport]
pub fn NetWkstaTransportEnum(
    ctx: &mut Context,
    servername: u32,
    level: u32,
    bufptr: u32,
    prefmaxlen: u32,
    entriesread: u32,
    totalentries: u32,
    resumehandle: u32,
) -> u32 {
    let _ = (servername, prefmaxlen, resumehandle);
    if level != 0 {
        return ERROR_INVALID_LEVEL;
    }
    if entriesread == 0 || bufptr == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    if totalentries == 0 {
        return RPC_X_NULL_REF_POINTER;
    }
    // Validate all output pointers before allocating and store bufptr last (W12).
    for ptr_addr in [bufptr, entriesread, totalentries] {
        if crate::guest::user_bytes(&ctx.memory, ptr_addr, 4).is_none() {
            crate::guest::bad_pointer("NetWkstaTransportEnum", ptr_addr);
            return ERROR_INVALID_PARAMETER;
        }
    }
    crate::faked::faked!(
        "netapi32",
        "NetWkstaTransportEnum: returns a single synthetic loopback transport entry"
    );
    // WKSTA_TRANSPORT_INFO_0 (20 bytes): quality_of_service, number_of_vcs, transport_name,
    // transport_address, wan_ish.
    let tname = write_wstr_bytes("\\Device\\NetBT_Tcpip");
    let taddr = write_wstr_bytes("000000000000");
    let total = 20u32
        .saturating_add(tname.len() as u32)
        .saturating_add(taddr.len() as u32);
    let Some(p) = alloc_apibuf(ctx, total) else {
        return ERROR_NOT_ENOUGH_MEMORY;
    };
    let name_ptr = p.wrapping_add(20);
    let addr_ptr = name_ptr.wrapping_add(tname.len() as u32);
    let _ = crate::guest::write_user(&mut ctx.memory, p.wrapping_add(8), &name_ptr.to_le_bytes());
    let _ = crate::guest::write_user(&mut ctx.memory, p.wrapping_add(12), &addr_ptr.to_le_bytes());
    let _ = crate::guest::write_user(&mut ctx.memory, name_ptr, &tname);
    let _ = crate::guest::write_user(&mut ctx.memory, addr_ptr, &taddr);
    let _ = crate::guest::write_user(&mut ctx.memory, entriesread, &1u32.to_le_bytes());
    let _ = crate::guest::write_user(&mut ctx.memory, totalentries, &1u32.to_le_bytes());
    let _ = crate::guest::write_user(&mut ctx.memory, bufptr, &p.to_le_bytes());
    NERR_SUCCESS
}

/// NetGetJoinInformation: reports workgroup membership ("WORKGROUP", NetSetupWorkgroupName = 2).
// Wine: dlls/wkscli/wkscli.c NetGetJoinInformation (!lpNameBuffer || !BufferType ->
// ERROR_INVALID_PARAMETER; NetSetupWorkgroupName = 2).
#[win32_derive::dllexport]
pub fn NetGetJoinInformation(
    ctx: &mut Context,
    lpServer: u32,
    lpNameBuffer: u32,
    BufferType: u32,
) -> u32 {
    let _ = lpServer;
    if lpNameBuffer == 0 || BufferType == 0 {
        return ERROR_INVALID_PARAMETER;
    }
    // Validate both output pointers before allocating and store lpNameBuffer last (W12).
    for ptr_addr in [lpNameBuffer, BufferType] {
        if crate::guest::user_bytes(&ctx.memory, ptr_addr, 4).is_none() {
            crate::guest::bad_pointer("NetGetJoinInformation", ptr_addr);
            return ERROR_INVALID_PARAMETER;
        }
    }
    crate::faked::faked!(
        "netapi32",
        "NetGetJoinInformation: returns invented workgroup name \"WORKGROUP\""
    );
    let wg = write_wstr_bytes("WORKGROUP");
    let Some(p) = alloc_apibuf(ctx, wg.len() as u32) else {
        return ERROR_NOT_ENOUGH_MEMORY;
    };
    let _ = crate::guest::write_user(&mut ctx.memory, p, &wg);
    let _ = crate::guest::write_user(&mut ctx.memory, BufferType, &2u32.to_le_bytes());
    let _ = crate::guest::write_user(&mut ctx.memory, lpNameBuffer, &p.to_le_bytes());
    NERR_SUCCESS
}

// Wine: include/nb30.h
const NCBADDNAME: u8 = 0x30;
const NCBENUM: u8 = 0x37;
const NRC_GOODRET: u8 = 0x00;
const NRC_BUFLEN: u8 = 0x01;
const NRC_BRIDGE: u8 = 0x23;
const NRC_INVADDRESS: u8 = 0x39;
/// sizeof(LANA_ENUM): UCHAR length; UCHAR lana[MAX_LANA + 1].
const LANA_ENUM_SIZE: u16 = 1 + 0xfe + 1;

// NCB field offsets (32-bit; Wine: include/nb30.h struct _NCB).
const NCB_RETCODE: u32 = 1;
const NCB_BUFFER: u32 = 4;
const NCB_LENGTH: u32 = 8;
const NCB_CMD_CPLT: u32 = 49;

/// Netbios: the command in `ncb`, against no adapters.
// Wine: dlls/netapi32/netbios.c Netbios (NULL: NRC_INVADDRESS; NCBENUM: nbEnum; NCBADDNAME: a
// FIXME returning NRC_GOODRET; any other command: nbGetAdapter(lana) fails, NRC_BRIDGE, returned
// without writing ncb_retcode) and nbEnum (no buffer or ncb_length < sizeof(LANA_ENUM):
// NRC_BUFLEN; else lanas->length = the adapters with a transport, here 0)
#[win32_derive::dllexport]
pub fn Netbios(ctx: &mut Context, ncb: u32) -> u32 /* UCHAR, zero-extended */ {
    u32::from(netbios(ctx, ncb))
}

// provenance: wine-port dlls/netapi32/netbios.c Netbios (lines 785-860), nbEnum (lines 342-367) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
fn netbios(ctx: &mut Context, ncb: u32) -> u8 {
    if ncb == 0 {
        return NRC_INVADDRESS;
    }
    let cmd = ctx.memory.read::<u8>(ncb) & 0x7f;
    let ret = match cmd {
        NCBENUM => {
            let buffer = ctx.memory.read::<u32>(ncb.wrapping_add(NCB_BUFFER));
            let length = ctx.memory.read::<u16>(ncb.wrapping_add(NCB_LENGTH));
            let ret = if buffer == 0 || length < LANA_ENUM_SIZE {
                NRC_BUFLEN
            } else {
                crate::faked::faked!(
                    "netapi32",
                    "Netbios NCBENUM: no NetBIOS adapters (Wine's answer on a machine without a network interface)"
                );
                ctx.memory.write::<u8>(buffer, 0); // lanas->length
                NRC_GOODRET
            };
            ctx.memory.write::<u8>(ncb.wrapping_add(NCB_RETCODE), ret);
            ctx.memory.write::<u8>(ncb.wrapping_add(NCB_CMD_CPLT), ret);
            ret
        }
        NCBADDNAME => {
            // Wine's own FIXME: success without registering the name.
            crate::faked::faked!(
                "netapi32",
                "Netbios NCBADDNAME: success without adding the name (Wine FIXME: dlls/netapi32/netbios.c Netbios)"
            );
            ctx.memory
                .write::<u8>(ncb.wrapping_add(NCB_RETCODE), NRC_GOODRET);
            ctx.memory
                .write::<u8>(ncb.wrapping_add(NCB_CMD_CPLT), NRC_GOODRET);
            NRC_GOODRET
        }
        _ => {
            crate::faked::faked!(
                "netapi32",
                "Netbios: no adapter for the lana (NRC_BRIDGE, Wine's answer without a network interface)"
            );
            NRC_BRIDGE
        }
    };
    log::debug!("Netbios(cmd {cmd:#x}) = {ret:#x}");
    ret
}

#[cfg(test)]
#[path = "netapi32_extra_tests.rs"]
mod extra_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const NCB: u32 = 0x2000;
    const BUF: u32 = 0x3000;

    fn ncb(ctx: &mut Context, cmd: u8, buffer: u32, length: u16) {
        crate::guest::write_bytes(&mut ctx.memory, NCB, &[0xcc; 64]);
        ctx.memory.write::<u8>(NCB, cmd);
        ctx.memory
            .write::<u32>(NCB.wrapping_add(NCB_BUFFER), buffer);
        ctx.memory
            .write::<u16>(NCB.wrapping_add(NCB_LENGTH), length);
        ctx.memory.write::<u8>(NCB.wrapping_add(48), 0); // ncb_lana_num
    }

    /// NCBENUM: no adapters, ret in both ncb_retcode and ncb_cmd_cplt; a short or missing
    /// buffer is NRC_BUFLEN (Wine's nbEnum).
    #[test]
    fn enum_no_adapters() {
        let mut ctx = crate::test_util::context();
        ctx.memory.write::<u8>(BUF, 0x55);
        ncb(&mut ctx, NCBENUM, BUF, LANA_ENUM_SIZE);
        assert_eq!(netbios(&mut ctx, NCB), NRC_GOODRET);
        assert_eq!(ctx.memory.read::<u8>(BUF), 0, "lanas->length");
        assert_eq!(
            ctx.memory.read::<u8>(NCB.wrapping_add(NCB_RETCODE)),
            NRC_GOODRET
        );
        assert_eq!(
            ctx.memory.read::<u8>(NCB.wrapping_add(NCB_CMD_CPLT)),
            NRC_GOODRET
        );

        ncb(&mut ctx, NCBENUM, BUF, LANA_ENUM_SIZE - 1);
        assert_eq!(netbios(&mut ctx, NCB), NRC_BUFLEN);
        assert_eq!(
            ctx.memory.read::<u8>(NCB.wrapping_add(NCB_RETCODE)),
            NRC_BUFLEN
        );
        ncb(&mut ctx, NCBENUM, 0, LANA_ENUM_SIZE);
        assert_eq!(netbios(&mut ctx, NCB), NRC_BUFLEN);
        // The ASYNCH bit is masked off the command.
        ncb(&mut ctx, NCBENUM | 0x80, BUF, LANA_ENUM_SIZE);
        assert_eq!(netbios(&mut ctx, NCB), NRC_GOODRET);
    }

    /// NCBRESET (0x32) and NCBASTAT (0x33), the MAC-address sequence: NRC_BRIDGE, with
    /// ncb_retcode left as it was (Wine returns before writing it). NULL: NRC_INVADDRESS.
    #[test]
    fn other_commands_no_adapter() {
        let mut ctx = crate::test_util::context();
        for cmd in [0x32, 0x33, 0x33 | 0x80] {
            ncb(&mut ctx, cmd, BUF, 600);
            assert_eq!(netbios(&mut ctx, NCB), NRC_BRIDGE, "{cmd:#x}");
            assert_eq!(ctx.memory.read::<u8>(NCB.wrapping_add(NCB_RETCODE)), 0xcc);
        }
        assert_eq!(netbios(&mut ctx, 0), NRC_INVADDRESS);
        assert_eq!(Netbios(&mut ctx, 0), u32::from(NRC_INVADDRESS));
        ncb(&mut ctx, NCBADDNAME, 0, 0);
        assert_eq!(netbios(&mut ctx, NCB), NRC_GOODRET);
    }
}
