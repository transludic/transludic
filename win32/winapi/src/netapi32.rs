// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// netbios follows Wine (found by the provenance review, issue 628 follow-up); the rest is this
// project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/netapi32/netbios.c:
//   Copyright (c) 2003 Juan Lang
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! netapi32.dll: Netbios, which games call to read a network adapter's MAC address (NCBENUM,
//! NCBRESET, NCBASTAT) for a machine id. A browser page has no NetBIOS adapter: every answer is
//! Wine's on a machine whose NetBT transport finds no network interface.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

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
