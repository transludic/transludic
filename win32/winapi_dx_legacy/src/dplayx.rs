// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The function create_compound follows Wine's DPL_CreateCompoundAddress; the rest is this
// project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/dplayx/dplobby.c:
//   Copyright 1998,1999,2000 - Peter Hunnisett
// Wine 12.0-rc1 dlls/dplayx/dplay.c:
//   Copyright 1998,1999,2000,2001 - Peter Hunnisett
// Wine 12.0-rc1 dlls/dplayx/dpclassfactory.c:
//   Copyright 1999, 2000 Peter Hunnisett
// Wine 12.0-rc1 dlls/dplayx/dplayx_global.c:
//   Copyright 1999,2000 - Peter Hunnisett
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! dplayx.dll: DirectPlay (IDirectPlay to IDirectPlay4A) and DirectPlayLobby as Wine implements
//! them, on a machine with no DirectPlay service providers or lobby providers registered. That is
//! the honest state in the browser: there is no network to play over. The games that need this
//! DLL are single-player demos that link DirectPlay for their multiplayer menus.
//!
//! What follows from "no providers", as in Wine:
//! - DirectPlayEnumerateA/W and IDirectPlay3+::EnumConnections list nothing;
//! - InitializeConnection and DirectPlayCreate with a provider's GUID fail with
//!   DPERR_UNAVAILABLE (DP_LoadSP finds no provider to load);
//! - so a DirectPlay object never gets past NO_PROVIDER: most methods answer
//!   DPERR_UNINITIALIZED before anything else (Open, CreatePlayer, EnumSessions, Send...), each
//!   in Wine's order of checks (Open checks the session description's size first, GetCaps a NULL
//!   caps pointer first, Close and Initialize don't check at all);
//! - the lobby finds no registered applications and no address types, and the program isn't
//!   lobbied: GetConnectionSettings is DPERR_NOTLOBBIED until SetConnectionSettings stores some.
//!
//! The lobby's address helpers (CreateAddress, CreateCompoundAddress, EnumAddress) and its
//! connection settings need no provider and are implemented in full.
//!
//! Wine serves the lobby's six interfaces (IDirectPlayLobby, 2, 3 and their A versions) through
//! two vtables, IDirectPlayLobby3 and IDirectPlayLobby3A; DirectPlay's seven interfaces each have
//! their own, all over one object with one reference count. So here.
//!
//! Where we do less than Wine, or Wine itself only pretends, it's registered in faked.rs: every
//! "no provider" answer with the reason "no network service providers in the browser"; Wine's own
//! stubs (the IDirectPlay version-1 methods, DP_OK FIXMEs like StartSession, the lobby's
//! DPERR_OUTOFMEMORY stubs); and the few places where Wine would dereference a NULL pointer (a
//! group lookup before any session exists, a NULL out-pointer), which answer the error Wine gives
//! for the nearest well-formed call instead.
// Wine: dlls/dplayx/dplay.c, dplobby.c, dpclassfactory.c, dplayx_global.c

#![allow(non_snake_case)]

use runtime::Context;

use crate::{
    com::{self, com_methods},
    fxhash::FxHashMap as HashMap,
};

pub(crate) const DLL: &str = "dplayx";

const S_OK: u32 = 0;
const DP_OK: u32 = 0;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_INVALIDARG: u32 = 0x8007_0057;
const CLASS_E_NOAGGREGATION: u32 = 0x8004_0110;
const CLASS_E_CLASSNOTAVAILABLE: u32 = 0x8004_0111;

/// MAKE_DPHRESULT(code): MAKE_HRESULT(1, _FACDP (0x877), code).
const fn dphr(code: u32) -> u32 {
    0x8877_0000 | code
}
const DPERR_ALREADYINITIALIZED: u32 = dphr(5);
const DPERR_BUFFERTOOSMALL: u32 = dphr(30);
const DPERR_INVALIDFLAGS: u32 = dphr(120);
const DPERR_INVALIDOBJECT: u32 = dphr(130);
const DPERR_INVALIDPARAMS: u32 = E_INVALIDARG;
const DPERR_INVALIDGROUP: u32 = dphr(155);
const DPERR_INVALIDPLAYER: u32 = dphr(150);
const DPERR_OUTOFMEMORY: u32 = 0x8007_000e; // E_OUTOFMEMORY
const DPERR_UNAVAILABLE: u32 = dphr(250);
const DPERR_UNINITIALIZED: u32 = dphr(320);
const DPERR_UNKNOWNAPPLICATION: u32 = dphr(1050);
const DPERR_NOTLOBBIED: u32 = dphr(1070);

const DPID_UNKNOWN: u32 = 0xffff_ffff;
const DPCONNECTION_DIRECTPLAY: u32 = 1;
const DPCONNECTION_DIRECTPLAYLOBBY: u32 = 2;
const DPLWAIT_CANCEL: u32 = 1;

/// sizeof(DPSESSIONDESC2), sizeof(DPLCONNECTION), sizeof(DPNAME), sizeof(DPADDRESS) (a GUID and
/// a DWORD), sizeof(DPCOMPOUNDADDRESSELEMENT), sizeof(DPCOMPORTADDRESS).
const SESSIONDESC2_SIZE: u32 = 80;
const DPLCONNECTION_SIZE: u32 = 40;
const DPNAME_SIZE: u32 = 16;
const DPADDRESS_SIZE: u32 = 20;
const ELEMENT_SIZE: u32 = 24;
const COMPORTADDRESS_SIZE: u32 = 20;
/// The longest string read from a DPLCONNECTION (a guard for a missing terminator).
const MAX_TEXT: u32 = 0x10000;

/// A GUID in memory as the number its text form spells.
fn guid_at(ctx: &Context, addr: u32) -> u128 {
    guid_value(&ctx.memory.read::<[u8; 16]>(addr))
}

fn guid_value(b: &[u8; 16]) -> u128 {
    let data1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u128;
    let data2 = u16::from_le_bytes([b[4], b[5]]) as u128;
    let data3 = u16::from_le_bytes([b[6], b[7]]) as u128;
    let data4 = u64::from_be_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]]) as u128;
    data1 << 96 | data2 << 80 | data3 << 64 | data4
}

/// The GUID `v` as its bytes in memory.
fn guid_bytes(v: u128) -> [u8; 16] {
    let [a0, a1, a2, a3] = ((v >> 96) as u32).to_le_bytes();
    let [b0, b1] = ((v >> 80) as u16).to_le_bytes();
    let [c0, c1] = ((v >> 64) as u16).to_le_bytes();
    let [d0, d1, d2, d3, d4, d5, d6, d7] = (v as u64).to_be_bytes();
    [
        a0, a1, a2, a3, b0, b1, c0, c1, d0, d1, d2, d3, d4, d5, d6, d7,
    ]
}

// provenance-begin: wine-data/fact include/dplay.h, include/dplobby.h
const IID_IUNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
const IID_ICLASSFACTORY: u128 = 0x00000001_0000_0000_c000_000000000046;
const IID_IDIRECTPLAY: u128 = 0x5454e9a0_db65_11ce_921c_00aa006c4972;
const IID_IDIRECTPLAY2: u128 = 0x2b74f7c0_9154_11cf_a9cd_00aa006886e3;
const IID_IDIRECTPLAY2A: u128 = 0x9d460580_a822_11cf_960c_0080c7534e82;
const IID_IDIRECTPLAY3: u128 = 0x133efe40_32dc_11d0_9cfb_00a0c90a43cb;
const IID_IDIRECTPLAY3A: u128 = 0x133efe41_32dc_11d0_9cfb_00a0c90a43cb;
const IID_IDIRECTPLAY4: u128 = 0x0ab1c530_4745_11d1_a7a1_0000f803abfc;
const IID_IDIRECTPLAY4A: u128 = 0x0ab1c531_4745_11d1_a7a1_0000f803abfc;
const IID_IDIRECTPLAYLOBBY: u128 = 0xaf465c71_9588_11cf_a020_00aa006157ac;
const IID_IDIRECTPLAYLOBBYA: u128 = 0x26c66a70_b367_11cf_a024_00aa006157ac;
const IID_IDIRECTPLAYLOBBY2: u128 = 0x0194c220_a303_11d0_9c4f_00a0c905425e;
const IID_IDIRECTPLAYLOBBY2A: u128 = 0x1bb4af80_a303_11d0_9c4f_00a0c905425e;
const IID_IDIRECTPLAYLOBBY3: u128 = 0x2db72490_652c_11d1_a7a8_0000f803abfc;
const IID_IDIRECTPLAYLOBBY3A: u128 = 0x2db72491_652c_11d1_a7a8_0000f803abfc;
pub(crate) const CLSID_DIRECTPLAY: u128 = 0xd1eb6d20_8923_11d0_9d97_00a0c90a43cb;
pub(crate) const CLSID_DIRECTPLAYLOBBY: u128 = 0x2fe8f810_b2a5_11d0_a787_0000f803abfc;
const GUID_NULL: u128 = 0;

const DPAID_TOTALSIZE: u128 = 0x1318f560_912c_11d0_9daa_00a0c90a43cb;
const DPAID_SERVICEPROVIDER: u128 = 0x07d916c0_e0af_11cf_9c4e_00a0c905425e;
const DPAID_LOBBYPROVIDER: u128 = 0x59b95640_9667_11d0_a77d_0000f803abfc;
const DPAID_PHONE: u128 = 0x78ec89a0_e0af_11cf_9c4e_00a0c905425e;
const DPAID_PHONEW: u128 = 0xba5a7a70_9dbf_11d0_9cc1_00a0c905425e;
const DPAID_MODEM: u128 = 0xf6dcc200_a2fe_11d0_9c4f_00a0c905425e;
const DPAID_MODEMW: u128 = 0x01fd92e0_a2ff_11d0_9c4f_00a0c905425e;
const DPAID_INET: u128 = 0xc4a54da0_e0af_11cf_9c4e_00a0c905425e;
const DPAID_INETW: u128 = 0xe63232a0_9dbf_11d0_9cc1_00a0c905425e;
const DPAID_INETPORT: u128 = 0xe4524541_8ea5_11d1_8a96_006097b01411;
// provenance-end
const DPAID_COMPORT: u128 = 0xf2f0ce00_e0af_11cf_9c4e_00a0c905425e;

/// A fake whose reason is that there's no network: `no_sp!("what")`.
macro_rules! no_sp {
    ($what:literal) => {
        crate::faked::faked!(
            "dplayx",
            concat!($what, ": no network service providers in the browser")
        )
    };
}

/// DirectPlay's interfaces, in the order of Wine's IDirectPlayImpl (dplay_global.h).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Dp {
    V1,
    V2A,
    V2,
    V3A,
    V3,
    V4A,
    V4,
}

/// One DirectPlay object: its seven interface pointers and their shared reference count.
struct Play {
    ifaces: [u32; 7],
    refs: u32,
}

/// One lobby object: its IDirectPlayLobby3 and IDirectPlayLobby3A pointers and one count.
struct Lobby {
    ifaces: [u32; 2],
    refs: u32,
}

/// A string of a DPLCONNECTION as the setter's interface gave it (no terminator).
#[derive(Clone, Debug, PartialEq)]
enum Text {
    A(Vec<u8>),
    W(Vec<u16>),
}

/// A lobbied application's connection settings (Wine's DPLAYX_LOBBYDATA lpConn): the
/// DPLCONNECTION with what its pointers point at.
#[derive(Clone, Debug, PartialEq)]
struct Conn {
    /// The DPLCONNECTION's 40 bytes (its pointers are rewritten on the way out).
    head: [u8; 40],
    /// DPSESSIONDESC2's 80 bytes, its session name and password.
    session: Option<([u8; 80], Option<Text>, Option<Text>)>,
    /// DPNAME's 16 bytes, its short and long names.
    player: Option<([u8; 16], Option<Text>, Option<Text>)>,
    address: Option<Vec<u8>>,
    /// dwAddressSize, counted whether or not lpAddress is set (as DPLAYX_SizeOfLobbyData).
    address_size: u32,
}

#[derive(Default)]
struct LobbyApp {
    conn: Option<Conn>,
    waiting: bool,
}

#[derive(Default)]
struct State {
    plays: Vec<Play>,
    /// Interface pointer -> (object, which interface).
    play_of: HashMap<u32, (usize, Dp)>,
    lobbies: Vec<Lobby>,
    /// Interface pointer -> (object, ANSI interface).
    lobby_of: HashMap<u32, (usize, bool)>,
    /// Lobbied applications by id (Wine's lobbyData, process-wide here).
    apps: HashMap<u32, LobbyApp>,
    /// The class objects of CLSID_DirectPlay and CLSID_DirectPlayLobby, once made.
    factories: (u32, u32),
}

static STATE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Default::default))
}

/// The current process's id (DPLAYX_IsAppIdLobbied's translation of application id 0).
fn process_id(ctx: &mut Context) -> u32 {
    crate::kernel32::GetCurrentProcessId(ctx)
}

// ---- DirectPlay objects --------------------------------------------------------------------

/// A new DirectPlay object, as the interface `riid` asks: Wine's dplay_create (QueryInterface of
/// the new object, then its creation reference dropped). An unknown interface: E_NOINTERFACE
/// (the object is gone).
// Wine: dlls/dplayx/dplay.c dplay_create
pub(crate) fn dplay_create(ctx: &mut Context, iid: u128) -> Result<u32, u32> {
    let ifaces = [
        IDirectPlay::new(ctx)?,
        IDirectPlay2A::new(ctx)?,
        IDirectPlay2::new(ctx)?,
        IDirectPlay3A::new(ctx)?,
        IDirectPlay3::new(ctx)?,
        IDirectPlay4A::new(ctx)?,
        IDirectPlay4::new(ctx)?,
    ];
    let kinds = [Dp::V1, Dp::V2A, Dp::V2, Dp::V3A, Dp::V3, Dp::V4A, Dp::V4];
    let obj = state(|s| {
        s.plays.push(Play { ifaces, refs: 1 });
        let obj = s.plays.len().saturating_sub(1);
        for (p, k) in ifaces.iter().zip(kinds) {
            s.play_of.insert(*p, (obj, k));
        }
        obj
    });
    let found = play_iface(obj, iid);
    // QueryInterface's reference, then the creation reference released.
    match found {
        Some(p) => Ok(p),
        None => {
            state(|s| {
                if let Some(o) = s.plays.get_mut(obj) {
                    o.refs = 0;
                }
            });
            Err(E_NOINTERFACE)
        }
    }
}

/// The interface pointer of object `obj` for `iid` (IUnknown is IDirectPlay's), as
/// IDirectPlay4Impl_QueryInterface maps them.
// Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_QueryInterface
fn play_iface(obj: usize, iid: u128) -> Option<u32> {
    let k = match iid {
        IID_IUNKNOWN | IID_IDIRECTPLAY => Dp::V1,
        IID_IDIRECTPLAY2A => Dp::V2A,
        IID_IDIRECTPLAY2 => Dp::V2,
        IID_IDIRECTPLAY3A => Dp::V3A,
        IID_IDIRECTPLAY3 => Dp::V3,
        IID_IDIRECTPLAY4A => Dp::V4A,
        IID_IDIRECTPLAY4 => Dp::V4,
        _ => return None,
    };
    state(|s| {
        s.plays
            .get(obj)
            .and_then(|o| o.ifaces.get(k as usize).copied())
    })
}

/// The methods of IDirectPlay2 to IDirectPlay4A: each version's and each A/W interface's method
/// goes here (Wine's thunks to IDirectPlay4(A)Impl). With no provider, the object's state never
/// changes, so no method needs to know which interface it was called through.
mod dp {
    use super::*;

    /// QueryInterface: the object's interface for `riid`, with a reference.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_QueryInterface
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            // Wine writes through it regardless (a fault).
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlay::QueryInterface(ppv NULL): E_INVALIDARG where Wine faults");
            return E_INVALIDARG;
        }
        let iid = guid_at(ctx, riid);
        let found =
            state(|s| s.play_of.get(&this).map(|o| o.0)).and_then(|obj| play_iface(obj, iid));
        match found {
            Some(p) => {
                AddRef(ctx, p);
                ctx.memory.write::<u32>(ppv, p);
                S_OK
            }
            None => {
                ctx.memory.write::<u32>(ppv, 0);
                if crate::faked::guid_name(&ctx.memory.read::<[u8; 16]>(riid)).is_some() {
                    crate::faked::qi_refused(&ctx.memory, "dplayx", "IDirectPlay", riid);
                }
                E_NOINTERFACE
            }
        }
    }

    /// AddRef: the object's one count, whichever interface.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_AddRef (and each interface's)
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        state(|s| {
            let Some(&(obj, _)) = s.play_of.get(&this) else {
                return 0;
            };
            let Some(o) = s.plays.get_mut(obj) else {
                return 0;
            };
            o.refs = o.refs.saturating_add(1);
            o.refs
        })
    }

    /// Release: the count drops. At 0 Wine frees the object (dplay_destroy); here its few words
    /// stay allocated, unused.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Release (and each interface's)
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        state(|s| {
            let Some(&(obj, _)) = s.play_of.get(&this) else {
                return 0;
            };
            let Some(o) = s.plays.get_mut(obj) else {
                return 0;
            };
            o.refs = o.refs.saturating_sub(1);
            o.refs
        })
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_AddPlayerToGroup
    pub fn AddPlayerToGroup(_ctx: &mut Context, _this: u32, _group: u32, _player: u32) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// The connection marked closed; no provider to tell: DP_OK.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Close (no spData.lpCB->CloseEx or Close)
    pub fn Close(_ctx: &mut Context, _this: u32) -> u32 {
        DP_OK
    }

    /// *lpidGroup = DPID_UNKNOWN, then no provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CreateGroup, DP_IF_CreateGroup
    pub fn CreateGroup(
        ctx: &mut Context,
        _this: u32,
        lpidGroup: u32,
        _name: u32,
        _data: u32,
        _size: u32,
        _flags: u32,
    ) -> u32 {
        write_unknown_id(ctx, lpidGroup, "CreateGroup");
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CreatePlayer, DP_IF_CreatePlayer
    pub fn CreatePlayer(
        _ctx: &mut Context,
        _this: u32,
        _lpidPlayer: u32,
        _name: u32,
        _event: u32,
        _data: u32,
        _size: u32,
        _flags: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// No group exists before a session: DPERR_INVALIDGROUP (see `no_group`).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_DeletePlayerFromGroup (DP_FindAnyGroup first)
    pub fn DeletePlayerFromGroup(_ctx: &mut Context, _this: u32, group: u32, _player: u32) -> u32 {
        no_group("DeletePlayerFromGroup", group, DPERR_INVALIDGROUP)
    }

    /// No group exists. Group 0 is DPERR_INVALIDPLAYER, as Wine answers it (ticket 1094: Wine
    /// returns 0x88770096 for `DestroyGroup(0)`, not DPERR_INVALIDGROUP); any other id is
    /// DPERR_INVALIDGROUP (see `no_group`). The ticket's review says a non-zero id
    /// that names no group also gets 0x88770096 once a session exists. Here there is never a session and
    /// no Wine run shows an answer before one, so the existing INVALIDGROUP answer stays (not run by us).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_DestroyGroup, DP_IF_DestroyGroup
    pub fn DestroyGroup(_ctx: &mut Context, _this: u32, group: u32) -> u32 {
        if group == 0 {
            return DPERR_INVALIDPLAYER;
        }
        no_group("DestroyGroup", group, DPERR_INVALIDGROUP)
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_DestroyPlayer, DP_IF_DestroyPlayer
    pub fn DestroyPlayer(_ctx: &mut Context, _this: u32, _player: u32) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumGroupPlayers, DP_IF_EnumGroupPlayers
    pub fn EnumGroupPlayers(
        _ctx: &mut Context,
        _this: u32,
        _group: u32,
        _instance: u32,
        _cb: u32,
        _context: u32,
        _flags: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// EnumGroupsInGroup of the system group: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumGroups -> DP_IF_EnumGroupsInGroup
    pub fn EnumGroups(
        _ctx: &mut Context,
        _this: u32,
        _instance: u32,
        _cb: u32,
        _context: u32,
        _flags: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// EnumGroupPlayers of the system group: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumPlayers -> DP_IF_EnumGroupPlayers
    pub fn EnumPlayers(
        _ctx: &mut Context,
        _this: u32,
        _instance: u32,
        _cb: u32,
        _context: u32,
        _flags: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED (before the session description is looked at).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumSessions, DP_IF_EnumSessions
    pub fn EnumSessions(
        _ctx: &mut Context,
        _this: u32,
        _sdesc: u32,
        _timeout: u32,
        _cb: u32,
        _context: u32,
        _flags: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// GetPlayerCaps(DPID_ALLPLAYERS).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetCaps
    pub fn GetCaps(ctx: &mut Context, this: u32, caps: u32, flags: u32) -> u32 {
        GetPlayerCaps(ctx, this, 0, caps, flags)
    }

    /// No group exists: DPERR_INVALIDGROUP (see `no_group`).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupData (DP_FindAnyGroup first)
    pub fn GetGroupData(
        _ctx: &mut Context,
        _this: u32,
        group: u32,
        _data: u32,
        _size: u32,
        _flags: u32,
    ) -> u32 {
        no_group("GetGroupData", group, DPERR_INVALIDGROUP)
    }

    /// No group exists: DPERR_INVALIDGROUP (see `no_group`).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupName, DP_IF_GetGroupName
    pub fn GetGroupName(_ctx: &mut Context, _this: u32, group: u32, _data: u32, _size: u32) -> u32 {
        no_group("GetGroupName", group, DPERR_INVALIDGROUP)
    }

    /// GetMessageQueue(0, player, DPMESSAGEQUEUE_RECEIVE): DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetMessageCount
    pub fn GetMessageCount(_ctx: &mut Context, _this: u32, _player: u32, _count: u32) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// Wine's stub: DP_OK, nothing written.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerAddress (FIXME stub)
    pub fn GetPlayerAddress(
        _ctx: &mut Context,
        this: u32,
        _player: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::GetPlayerAddress: DP_OK, nothing written (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// A NULL caps pointer is DPERR_INVALIDPARAMS, then no provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerCaps
    pub fn GetPlayerCaps(
        _ctx: &mut Context,
        _this: u32,
        _player: u32,
        caps: u32,
        _flags: u32,
    ) -> u32 {
        if caps == 0 {
            return DPERR_INVALIDPARAMS;
        }
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerData
    pub fn GetPlayerData(
        _ctx: &mut Context,
        _this: u32,
        _player: u32,
        _data: u32,
        _size: u32,
        _flags: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerName, DP_IF_GetPlayerName
    pub fn GetPlayerName(
        _ctx: &mut Context,
        _this: u32,
        _player: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetSessionDesc, DP_GetSessionDesc
    pub fn GetSessionDesc(_ctx: &mut Context, _this: u32, _data: u32, _size: u32) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// DPERR_ALREADYINITIALIZED, always.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Initialize
    pub fn Initialize(_ctx: &mut Context, _this: u32, _guid: u32) -> u32 {
        DPERR_ALREADYINITIALIZED
    }

    /// SecureOpen without security.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Open
    pub fn Open(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        SecureOpen(ctx, this, sdesc, flags, 0, 0)
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Receive, DP_IF_Receive
    pub fn Receive(
        _ctx: &mut Context,
        _this: u32,
        _from: u32,
        _to: u32,
        _flags: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// SendEx: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Send -> IDirectPlay4Impl_SendEx
    pub fn Send(
        _ctx: &mut Context,
        _this: u32,
        _from: u32,
        _to: u32,
        _flags: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// Data NULL with a size is DPERR_INVALIDPARAMS; then no group exists: DPERR_INVALIDOBJECT.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetGroupData
    pub fn SetGroupData(
        _ctx: &mut Context,
        _this: u32,
        group: u32,
        data: u32,
        size: u32,
        _flags: u32,
    ) -> u32 {
        if data == 0 && size != 0 {
            return DPERR_INVALIDPARAMS;
        }
        no_group("SetGroupData", group, DPERR_INVALIDOBJECT)
    }

    /// No group exists: DPERR_INVALIDGROUP (see `no_group`).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetGroupName, DP_IF_SetGroupName
    pub fn SetGroupName(
        _ctx: &mut Context,
        _this: u32,
        group: u32,
        _name: u32,
        _flags: u32,
    ) -> u32 {
        no_group("SetGroupName", group, DPERR_INVALIDGROUP)
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetPlayerData
    pub fn SetPlayerData(
        _ctx: &mut Context,
        _this: u32,
        _player: u32,
        _data: u32,
        _size: u32,
        _flags: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetPlayerName, DP_IF_SetPlayerName
    pub fn SetPlayerName(
        _ctx: &mut Context,
        _this: u32,
        _player: u32,
        _name: u32,
        _flags: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetSessionDesc, DP_SetSessionDesc
    pub fn SetSessionDesc(_ctx: &mut Context, _this: u32, _sdesc: u32, _flags: u32) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_AddGroupToGroup
    pub fn AddGroupToGroup(_ctx: &mut Context, _this: u32, _parent: u32, _group: u32) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// *lpidGroup = DPID_UNKNOWN, then no provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CreateGroupInGroup, DP_IF_CreateGroupInGroup
    pub fn CreateGroupInGroup(
        ctx: &mut Context,
        _this: u32,
        _parent: u32,
        lpidGroup: u32,
        _name: u32,
        _data: u32,
        _size: u32,
        _flags: u32,
    ) -> u32 {
        write_unknown_id(ctx, lpidGroup, "CreateGroupInGroup");
        DPERR_UNINITIALIZED
    }

    /// No group exists: DPERR_INVALIDGROUP (see `no_group`).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_DeleteGroupFromGroup (DP_FindAnyGroup first)
    pub fn DeleteGroupFromGroup(_ctx: &mut Context, _this: u32, parent: u32, _group: u32) -> u32 {
        no_group("DeleteGroupFromGroup", parent, DPERR_INVALIDGROUP)
    }

    /// The flags (0 means DPCONNECTION_DIRECTPLAY) must name DirectPlay or lobby connections and
    /// the callback must be there; then each registered connection is listed. There are none:
    /// DP_OK, the callback never called.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumConnections, DP_IF_EnumConnections,
    // DP_GetConnections (registry: SOFTWARE\Microsoft\DirectPlay\Service Providers, Lobby Providers)
    pub fn EnumConnections(
        _ctx: &mut Context,
        _this: u32,
        _app: u32,
        cb: u32,
        _context: u32,
        flags: u32,
    ) -> u32 {
        let flags = if flags == 0 {
            DPCONNECTION_DIRECTPLAY
        } else {
            flags
        };
        if flags & (DPCONNECTION_DIRECTPLAY | DPCONNECTION_DIRECTPLAYLOBBY) == 0 {
            return DPERR_INVALIDFLAGS;
        }
        if cb == 0 {
            return DPERR_INVALIDPARAMS;
        }
        no_sp!("IDirectPlay::EnumConnections lists none");
        DP_OK
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumGroupsInGroup, DP_IF_EnumGroupsInGroup
    pub fn EnumGroupsInGroup(
        _ctx: &mut Context,
        _this: u32,
        _group: u32,
        _instance: u32,
        _cb: u32,
        _context: u32,
        _flags: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// Wine's stub: DP_OK, nothing written.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupConnectionSettings (FIXME stub)
    pub fn GetGroupConnectionSettings(
        _ctx: &mut Context,
        this: u32,
        _flags: u32,
        _group: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::GetGroupConnectionSettings: DP_OK, nothing written (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// The connection (a DirectPlay address) and flags are checked; then the provider its
    /// DPAID_ServiceProvider or DPAID_LobbyProvider names would be loaded. None is registered:
    /// DPERR_UNAVAILABLE, whatever the address names.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_InitializeConnection, DP_LoadSP
    pub fn InitializeConnection(
        _ctx: &mut Context,
        _this: u32,
        connection: u32,
        flags: u32,
    ) -> u32 {
        if connection == 0 {
            return DPERR_INVALIDPARAMS;
        }
        if flags != 0 {
            return DPERR_INVALIDFLAGS;
        }
        no_sp!("IDirectPlay::InitializeConnection fails DPERR_UNAVAILABLE");
        DPERR_UNAVAILABLE
    }

    /// The session description's size is checked first (DPERR_INVALIDPARAMS), then no provider:
    /// DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SecureOpen, DP_SecureOpen
    pub fn SecureOpen(
        ctx: &mut Context,
        _this: u32,
        sdesc: u32,
        _flags: u32,
        _security: u32,
        _credentials: u32,
    ) -> u32 {
        if sdesc == 0 {
            // Wine reads lpsd->dwSize regardless (a fault).
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlay::Open(NULL session): DPERR_INVALIDPARAMS where Wine faults");
            return DPERR_INVALIDPARAMS;
        }
        if ctx.memory.read::<u32>(sdesc) != SESSIONDESC2_SIZE {
            return DPERR_INVALIDPARAMS;
        }
        DPERR_UNINITIALIZED
    }

    /// Wine's stub: DP_OK, nothing sent.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SendChatMessage (FIXME stub)
    pub fn SendChatMessage(
        _ctx: &mut Context,
        this: u32,
        _from: u32,
        _to: u32,
        _flags: u32,
        _chat: u32,
    ) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::SendChatMessage: DP_OK, nothing sent (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// Wine's stub: DP_OK, nothing kept.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetGroupConnectionSettings (FIXME stub)
    pub fn SetGroupConnectionSettings(
        _ctx: &mut Context,
        this: u32,
        _flags: u32,
        _group: u32,
        _connection: u32,
    ) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::SetGroupConnectionSettings: DP_OK, nothing kept (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// Wine's stub: DP_OK, nothing started.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_StartSession (FIXME stub)
    pub fn StartSession(_ctx: &mut Context, this: u32, _flags: u32, _group: u32) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::StartSession: DP_OK, nothing started (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// Wine's stub: DP_OK, the flags not written.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupFlags (FIXME stub)
    pub fn GetGroupFlags(_ctx: &mut Context, this: u32, _group: u32, _flags: u32) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::GetGroupFlags: DP_OK, nothing written (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// No group exists: DPERR_INVALIDGROUP (see `no_group`).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupParent (DP_FindAnyGroup first)
    pub fn GetGroupParent(_ctx: &mut Context, _this: u32, group: u32, _parent: u32) -> u32 {
        no_group("GetGroupParent", group, DPERR_INVALIDGROUP)
    }

    /// Wine's stub: DP_OK, nothing written.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerAccount (FIXME stub)
    pub fn GetPlayerAccount(
        _ctx: &mut Context,
        this: u32,
        _player: u32,
        _flags: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::GetPlayerAccount: DP_OK, nothing written (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// Wine's stub: DP_OK, the flags not written.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerFlags (FIXME stub)
    pub fn GetPlayerFlags(_ctx: &mut Context, this: u32, _player: u32, _flags: u32) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::GetPlayerFlags: DP_OK, nothing written (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// Wine's stub: DP_OK, the owner not written.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupOwner (FIXME stub)
    pub fn GetGroupOwner(_ctx: &mut Context, this: u32, _group: u32, _owner: u32) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::GetGroupOwner: DP_OK, nothing written (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// Wine's stub: DP_OK, nothing kept.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetGroupOwner (FIXME stub)
    pub fn SetGroupOwner(_ctx: &mut Context, this: u32, _group: u32, _owner: u32) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlay::SetGroupOwner: DP_OK, nothing kept (Wine's stub too; no network service providers in the browser)"
        );
        DP_OK
    }

    /// No provider: DPERR_UNINITIALIZED.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SendEx
    pub fn SendEx(
        _ctx: &mut Context,
        _this: u32,
        _from: u32,
        _to: u32,
        _flags: u32,
        _data: u32,
        _size: u32,
        _priority: u32,
        _timeout: u32,
        _context: u32,
        _msgid: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// No provider: DPERR_UNINITIALIZED (before the flags are looked at).
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetMessageQueue
    pub fn GetMessageQueue(
        _ctx: &mut Context,
        _this: u32,
        _from: u32,
        _to: u32,
        _flags: u32,
        _msgs: u32,
        _bytes: u32,
    ) -> u32 {
        DPERR_UNINITIALIZED
    }

    /// Flags must be 0; then the provider's Cancel would be asked. There is none: DP_OK.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CancelMessage, dplay_cancelmsg
    pub fn CancelMessage(_ctx: &mut Context, _this: u32, _msgid: u32, flags: u32) -> u32 {
        if flags != 0 {
            return DPERR_INVALIDFLAGS;
        }
        no_sp!("IDirectPlay::CancelMessage: DP_OK, nothing to cancel");
        DP_OK
    }

    /// Flags must be 0; then the provider's Cancel would be asked. There is none: DP_OK.
    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CancelPriority, dplay_cancelmsg
    pub fn CancelPriority(
        _ctx: &mut Context,
        _this: u32,
        _minprio: u32,
        _maxprio: u32,
        flags: u32,
    ) -> u32 {
        if flags != 0 {
            return DPERR_INVALIDFLAGS;
        }
        no_sp!("IDirectPlay::CancelPriority: DP_OK, nothing to cancel");
        DP_OK
    }

    /// CreateGroup's and CreateGroupInGroup's first act: *lpidGroup = DPID_UNKNOWN.
    fn write_unknown_id(ctx: &mut Context, at: u32, call: &str) {
        if at == 0 {
            // Wine writes through it regardless (a fault); the call fails as it would after.
            crate::faked::hit_dyn(
                "differs",
                "dplayx",
                &format!("IDirectPlay::{call}(lpidGroup NULL): not written where Wine faults"),
            );
            return;
        }
        ctx.memory.write::<u32>(at, DPID_UNKNOWN);
    }

    /// A method that looks a group up before checking for a provider. Before a session is
    /// opened (here: always) Wine's DP_FindAnyGroup finds no system group: NULL for group 0,
    /// and for any other id it walks the missing system group's list (a NULL dereference). Both
    /// answer `err`, Wine's answer for a group that isn't there.
    fn no_group(call: &str, group: u32, err: u32) -> u32 {
        if group != 0 {
            crate::faked::hit_dyn(
                "differs",
                "dplayx",
                &format!(
                    "IDirectPlay::{call}(group != 0) before a session: no group, where Wine faults"
                ),
            );
        }
        err
    }
}

/// IDirectPlay (version 1): Wine implements none of its methods (E_NOTIMPL) except IUnknown's.
mod dp1 {
    use super::*;

    /// Wine's stub: E_NOTIMPL. `what` names the method.
    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_* (FIXME stubs)
    pub fn not_implemented(_ctx: &mut Context, this: u32, what: &str) -> u32 {
        let _ = this;
        crate::faked::hit_dyn(
            "faked",
            "dplayx",
            &format!("IDirectPlay::{what}: E_NOTIMPL (Wine's stub too)"),
        );
        E_NOTIMPL
    }
}

// ---- The lobby -------------------------------------------------------------------------------

/// A new lobby object, as `riid` asks: Wine's dplobby_create.
// Wine: dlls/dplayx/dplobby.c dplobby_create
pub(crate) fn dplobby_create(ctx: &mut Context, iid: u128) -> Result<u32, u32> {
    let ifaces = [IDirectPlayLobby3::new(ctx)?, IDirectPlayLobby3A::new(ctx)?];
    let obj = state(|s| {
        s.lobbies.push(Lobby { ifaces, refs: 1 });
        let obj = s.lobbies.len().saturating_sub(1);
        s.lobby_of.insert(ifaces[0], (obj, false));
        s.lobby_of.insert(ifaces[1], (obj, true));
        obj
    });
    match lobby_iface(obj, iid) {
        Some(p) => Ok(p),
        None => {
            state(|s| {
                if let Some(o) = s.lobbies.get_mut(obj) {
                    o.refs = 0;
                }
            });
            Err(E_NOINTERFACE)
        }
    }
}

/// The lobby interface for `iid`: every Unicode one is IDirectPlayLobby3's vtable, every ANSI
/// one IDirectPlayLobby3A's.
// Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_QueryInterface
fn lobby_iface(obj: usize, iid: u128) -> Option<u32> {
    let i = match iid {
        IID_IUNKNOWN | IID_IDIRECTPLAYLOBBY | IID_IDIRECTPLAYLOBBY2 | IID_IDIRECTPLAYLOBBY3 => 0,
        IID_IDIRECTPLAYLOBBYA | IID_IDIRECTPLAYLOBBY2A | IID_IDIRECTPLAYLOBBY3A => 1,
        _ => return None,
    };
    state(|s| s.lobbies.get(obj).and_then(|o| o.ifaces.get(i).copied()))
}

/// One element of a compound address (DPCOMPOUNDADDRESSELEMENT, or CreateAddress's two).
struct Element {
    kind: u128,
    size: u32,
    data: u32,
}

/// The lobby's methods, both interfaces (`ansi`: called through IDirectPlayLobby3A).
mod dpl {
    use super::*;

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_QueryInterface
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::QueryInterface(ppv NULL): E_INVALIDARG where Wine faults");
            return E_INVALIDARG;
        }
        let iid = guid_at(ctx, riid);
        let found =
            state(|s| s.lobby_of.get(&this).map(|o| o.0)).and_then(|obj| lobby_iface(obj, iid));
        match found {
            Some(p) => {
                AddRef(ctx, p);
                ctx.memory.write::<u32>(ppv, p);
                S_OK
            }
            None => {
                ctx.memory.write::<u32>(ppv, 0);
                if crate::faked::guid_name(&ctx.memory.read::<[u8; 16]>(riid)).is_some() {
                    crate::faked::qi_refused(&ctx.memory, "dplayx", "IDirectPlayLobby", riid);
                }
                E_NOINTERFACE
            }
        }
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_AddRef
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        state(|s| {
            let Some(&(obj, _)) = s.lobby_of.get(&this) else {
                return 0;
            };
            let Some(o) = s.lobbies.get_mut(obj) else {
                return 0;
            };
            o.refs = o.refs.saturating_add(1);
            o.refs
        })
    }

    /// The count drops; at 0 Wine frees the object, whose words here stay allocated, unused.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_Release
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        state(|s| {
            let Some(&(obj, _)) = s.lobby_of.get(&this) else {
                return 0;
            };
            let Some(o) = s.lobbies.get_mut(obj) else {
                return 0;
            };
            o.refs = o.refs.saturating_sub(1);
            o.refs
        })
    }

    /// ConnectEx for IDirectPlay2 (IDirectPlay2A through the ANSI interface).
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_Connect, IDirectPlayLobby3AImpl_Connect
    pub fn Connect(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        lplpDP: u32,
        unk: u32,
        ansi: bool,
    ) -> u32 {
        let iid = if ansi {
            IID_IDIRECTPLAY2A
        } else {
            IID_IDIRECTPLAY2
        };
        connect(ctx, this, flags, iid, lplpDP, unk)
    }

    /// A DirectPlay object made as `riid` asks (written to *lplpDP, and left there when the
    /// connection then fails, as Wine leaves it), then opened with the session of this
    /// application's connection settings: not lobbied, DPERR_NOTLOBBIED; lobbied, Open fails
    /// without a provider (DPERR_UNINITIALIZED).
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_ConnectEx, DPL_ConnectEx
    pub fn ConnectEx(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        riid: u32,
        lplpDP: u32,
        unk: u32,
    ) -> u32 {
        let iid = guid_at(ctx, riid);
        connect(ctx, this, flags, iid, lplpDP, unk)
    }

    // provenance: wine-informed dlls/dplayx/dplobby.c DPL_ConnectEx (lines 189-270) (borderline: see plans/PROVENANCE_INVENTORY.md)
    // Wine: dlls/dplayx/dplobby.c DPL_ConnectEx
    fn connect(
        ctx: &mut Context,
        _this: u32,
        _flags: u32,
        iid: u128,
        lplpDP: u32,
        unk: u32,
    ) -> u32 {
        if unk != 0 {
            return DPERR_INVALIDPARAMS;
        }
        if lplpDP == 0 {
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::ConnectEx(lplpDP NULL): DPERR_INVALIDPARAMS where Wine faults");
            return DPERR_INVALIDPARAMS;
        }
        // dplay_create: *ppv = NULL, then the object.
        ctx.memory.write::<u32>(lplpDP, 0);
        let dp = match dplay_create(ctx, iid) {
            Ok(dp) => dp,
            Err(hr) => return hr,
        };
        ctx.memory.write::<u32>(lplpDP, dp);
        // GetConnectionSettings(0, NULL, &size): this process's settings.
        let appid = process_id(ctx);
        let app = state(|s| s.apps.get(&appid).map(|a| a.conn.clone()));
        let Some(conn) = app else {
            return DPERR_NOTLOBBIED;
        };
        let Some(conn) = conn else {
            // Lobbied without settings (ticket 1095): the size query gives 0, and Wine then reads
            // the settings it doesn't have.
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::Connect of a lobbied application without settings: DPERR_INVALIDPARAMS where Wine faults");
            return DPERR_INVALIDPARAMS;
        };
        // Open(lpConn->lpSessionDesc, flags): its size is checked, then no provider.
        match conn.session {
            Some((desc, _, _))
                if u32::from_le_bytes([desc[0], desc[1], desc[2], desc[3]])
                    == SESSIONDESC2_SIZE =>
            {
                DPERR_UNINITIALIZED
            }
            Some(_) => DPERR_INVALIDPARAMS,
            None => {
                crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::Connect with no session in the settings: DPERR_INVALIDPARAMS where Wine faults");
                DPERR_INVALIDPARAMS
            }
        }
    }

    // provenance: wine-port dlls/dplayx/dplobby.c DPL_CreateAddress (lines 307-334) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// A two-element compound address: the service provider, then the data of `guidDataType`.
    // Wine: dlls/dplayx/dplobby.c DPL_CreateAddress
    pub fn CreateAddress(
        ctx: &mut Context,
        _this: u32,
        guidSP: u32,
        guidDataType: u32,
        data: u32,
        size: u32,
        address: u32,
        address_size: u32,
        ansi: bool,
    ) -> u32 {
        if guidSP == 0 || guidDataType == 0 {
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::CreateAddress(GUID NULL): DPERR_INVALIDPARAMS where Wine faults");
            return DPERR_INVALIDPARAMS;
        }
        let elements = [
            Element {
                kind: DPAID_SERVICEPROVIDER,
                size: 16,
                data: guidSP,
            },
            Element {
                kind: guid_at(ctx, guidDataType),
                size,
                data,
            },
        ];
        let count = elements.len() as u32;
        let element = |_: &Context, i: u32| {
            let e = elements.get(i as usize);
            Element {
                kind: e.map_or(0, |e| e.kind),
                size: e.map_or(0, |e| e.size),
                data: e.map_or(0, |e| e.data),
            }
        };
        create_compound(ctx, count, &element, address, address_size, ansi)
    }

    // provenance: wine-port dlls/dplayx/dplobby.c DPL_EnumAddress (lines 368-395) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Each chunk of the address (DPADDRESS and its data) to the callback, until it returns
    /// FALSE or the size is used up. DP_OK.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_EnumAddress, DPL_EnumAddress
    pub fn EnumAddress(
        ctx: &mut Context,
        _this: u32,
        cb: u32,
        address: u32,
        size: u32,
        context: u32,
    ) -> u32 {
        if size != 0 && (cb == 0 || address == 0) {
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::EnumAddress(NULL callback or address): DPERR_INVALIDPARAMS where Wine faults");
            return DPERR_INVALIDPARAMS;
        }
        // Issue 1097: a callback that isn't code is refused (Wine would jump to it).
        let Some(f) = (size != 0).then(|| ctx.try_indirect32(cb)).flatten() else {
            if size != 0 {
                crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::EnumAddress(callback not code): DPERR_INVALIDPARAMS where Wine faults");
                return DPERR_INVALIDPARAMS;
            }
            return DP_OK;
        };
        let mut done: u32 = 0;
        let mut at = address;
        while done < size {
            let data_size = ctx.memory.read::<u32>(at.wrapping_add(16));
            if ctx.call_guest(
                f,
                &[at, data_size, at.wrapping_add(DPADDRESS_SIZE), context],
            ) == 0
            {
                break;
            }
            // Issue 1097: a chunk whose size runs past the address ends the walk (Wine's DWORD
            // sum wraps and walks on at a wrong place); both counters move by the same step.
            // A chunk that only runs past the end stops the walk as Wine's loop condition does.
            let step = DPADDRESS_SIZE.checked_add(data_size);
            if step.and_then(|s| done.checked_add(s)).is_none() {
                crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::EnumAddress: a chunk size past 4 GB ends the walk (Wine's sizes wrap)");
                break;
            }
            let Some(step) = step.filter(|&s| s <= size.saturating_sub(done)) else {
                break;
            };
            at = at.wrapping_add(step);
            done = done.saturating_add(step);
        }
        DP_OK
    }

    /// Flags must be 0, the callback there, the provider GUID given; then the address types of
    /// that registered provider are listed. None is registered: DP_OK, the callback never called.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_EnumAddressTypes (the Unicode one calls it)
    pub fn EnumAddressTypes(
        _ctx: &mut Context,
        _this: u32,
        cb: u32,
        guidSP: u32,
        _context: u32,
        flags: u32,
    ) -> u32 {
        if flags != 0 || cb == 0 {
            return DPERR_INVALIDPARAMS;
        }
        if guidSP == 0 {
            return DPERR_INVALIDOBJECT;
        }
        no_sp!("IDirectPlayLobby::EnumAddressTypes lists none");
        DP_OK
    }

    /// ANSI: flags must be 0 and the callback there; then the registered applications are
    /// listed (SOFTWARE\Microsoft\DirectPlay\Applications). None is: DP_OK, the callback never
    /// called. Unicode: Wine's stub, DPERR_OUTOFMEMORY.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_EnumLocalApplications,
    // IDirectPlayLobby3Impl_EnumLocalApplications (FIXME stub)
    pub fn EnumLocalApplications(
        _ctx: &mut Context,
        _this: u32,
        cb: u32,
        _context: u32,
        flags: u32,
        ansi: bool,
    ) -> u32 {
        if !ansi {
            crate::faked::faked!(
                "dplayx",
                "IDirectPlayLobby3::EnumLocalApplications: DPERR_OUTOFMEMORY (Wine's stub too)"
            );
            return DPERR_OUTOFMEMORY;
        }
        if flags != 0 || cb == 0 {
            return DPERR_INVALIDPARAMS;
        }
        no_sp!(
            "IDirectPlayLobby3A::EnumLocalApplications lists none (no lobbyable applications registered)"
        );
        DP_OK
    }

    /// The connection settings of application `appid` (0: this process), in this interface's
    /// strings: DPERR_NOTLOBBIED if none were set, DPERR_BUFFERTOOSMALL (with the size needed)
    /// if `data` is NULL or too small, else the DPLCONNECTION with its strings after it.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_GetConnectionSettings,
    // dplayx_global.c DPLAYX_GetConnectionSettingsA/W, DPLAYX_SizeOfLobbyDataA/W, DPLAYX_CopyConnStructA/W
    pub fn GetConnectionSettings(
        ctx: &mut Context,
        _this: u32,
        appid: u32,
        data: u32,
        size: u32,
        ansi: bool,
    ) -> u32 {
        let appid = if appid == 0 { process_id(ctx) } else { appid };
        let conn = state(|s| s.apps.get(&appid).map(|a| a.conn.clone()));
        // Not lobbied: DPERR_NOTLOBBIED. Lobbied by a SetConnectionSettings that failed after
        // creating the application (ticket 1095), it has no settings: a size query answers
        // DPERR_BUFFERTOOSMALL with a size of 0, as Wine's does.
        let Some(conn) = conn else {
            return DPERR_NOTLOBBIED;
        };
        let Some(conn) = conn else {
            if size == 0 {
                crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::GetConnectionSettings(size NULL): DPERR_INVALIDPARAMS where Wine faults");
                return DPERR_INVALIDPARAMS;
            }
            ctx.memory.write::<u32>(size, 0);
            if data != 0 {
                crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::GetConnectionSettings(buffer) of a lobbied application without settings: DPERR_BUFFERTOOSMALL (Wine copies settings it hasn't)");
            }
            return DPERR_BUFFERTOOSMALL;
        };
        if size == 0 {
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::GetConnectionSettings(size NULL): DPERR_INVALIDPARAMS where Wine faults");
            return DPERR_INVALIDPARAMS;
        }
        // SetConnectionSettings refused settings whose size wraps.
        let need = conn_size(&conn, ansi).unwrap_or(u32::MAX);
        if data == 0 || ctx.memory.read::<u32>(size) < need {
            ctx.memory.write::<u32>(size, need);
            return DPERR_BUFFERTOOSMALL;
        }
        write_conn(ctx, data, &conn, ansi);
        DP_OK
    }

    /// Wine's stub: DPERR_OUTOFMEMORY.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_ReceiveLobbyMessage (FIXME stub)
    pub fn ReceiveLobbyMessage(
        _ctx: &mut Context,
        this: u32,
        _flags: u32,
        _appid: u32,
        _msgflags: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlayLobby::ReceiveLobbyMessage: DPERR_OUTOFMEMORY (Wine's stub too)"
        );
        DPERR_OUTOFMEMORY
    }

    /// ANSI: flags must be 0; then the application of the session's guidApplication would be
    /// found among the registered ones and started as a new process. None is registered (and the
    /// browser starts no processes): DPERR_UNKNOWNAPPLICATION, where Wine's lookup leaves the
    /// path NULL and faults. Unicode: Wine's stub, DPERR_OUTOFMEMORY.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_RunApplication,
    // IDirectPlayLobby3Impl_RunApplication (FIXME stub)
    pub fn RunApplication(
        _ctx: &mut Context,
        this: u32,
        flags: u32,
        _appid: u32,
        conn: u32,
        _event: u32,
        ansi: bool,
    ) -> u32 {
        let _ = this;
        if !ansi {
            crate::faked::faked!(
                "dplayx",
                "IDirectPlayLobby3::RunApplication: DPERR_OUTOFMEMORY (Wine's stub too)"
            );
            return DPERR_OUTOFMEMORY;
        }
        if flags != 0 {
            return DPERR_INVALIDPARAMS;
        }
        if conn == 0 {
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby3A::RunApplication(conn NULL): DPERR_INVALIDPARAMS where Wine faults");
            return DPERR_INVALIDPARAMS;
        }
        crate::faked::faked!(
            "dplayx",
            "IDirectPlayLobby3A::RunApplication: DPERR_UNKNOWNAPPLICATION (no lobbyable applications registered, no processes in the browser)"
        );
        DPERR_UNKNOWNAPPLICATION
    }

    /// Wine's stub: DPERR_OUTOFMEMORY.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_SendLobbyMessage (FIXME stub)
    pub fn SendLobbyMessage(
        _ctx: &mut Context,
        this: u32,
        _flags: u32,
        _appid: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlayLobby::SendLobbyMessage: DPERR_OUTOFMEMORY (Wine's stub too)"
        );
        DPERR_OUTOFMEMORY
    }

    // provenance: wine-informed dlls/dplayx/dplobby.c IDirectPlayLobby3Impl/3AImpl_SetConnectionSettings (1015-1072); dplayx_global.c DPLAYX_SetConnectionSettingsA/W (895-1003) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Store the connection settings of application `appid`. Flags must be 0 and the
    /// DPLCONNECTION of its size (and, ANSI, with a DPSESSIONDESC2 of its size). An application
    /// that isn't lobbied is made so first: the Unicode interface takes `appid` (0: this
    /// process), the ANSI one always this process.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_SetConnectionSettings,
    // IDirectPlayLobby3AImpl_SetConnectionSettings; dplayx_global.c DPLAYX_SetConnectionSettingsA/W,
    // DPLAYX_CreateLobbyApplication
    pub fn SetConnectionSettings(
        ctx: &mut Context,
        _this: u32,
        flags: u32,
        appid: u32,
        conn: u32,
        ansi: bool,
    ) -> u32 {
        if flags != 0 || conn == 0 {
            return DPERR_INVALIDPARAMS;
        }
        if ctx.memory.read::<u32>(conn) != DPLCONNECTION_SIZE {
            return DPERR_INVALIDPARAMS;
        }
        let pid = process_id(ctx);
        let lookup = if appid == 0 { pid } else { appid };
        let lobbied = state(|s| s.apps.contains_key(&lookup));
        let target = if lobbied {
            lookup
        } else if ansi {
            pid
        } else {
            lookup
        };
        if ansi {
            let session = ctx.memory.read::<u32>(conn.wrapping_add(8));
            if session == 0 || ctx.memory.read::<u32>(session) != SESSIONDESC2_SIZE {
                // provenance: wine-informed dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_SetConnectionSettings (LGPL-2.1-or-later)
                // Wine's retry has made the application lobbied already (dplobby.c:1062-1067,
                // DPLAYX_CreateLobbyApplication), with no settings, before this check fails
                // (dplayx_global.c:917-930).
                state(|s| {
                    s.apps.entry(target).or_default();
                });
                return DPERR_INVALIDPARAMS;
            }
        }
        let Some(c) = read_conn(ctx, conn, ansi) else {
            return DPERR_INVALIDPARAMS;
        };
        // Issue 1098: an address size (with or without an address) whose total passes 4 GB made
        // GetConnectionSettings' size check wrap and write past the buffer.
        if conn_size(&c, ansi).is_none() {
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::SetConnectionSettings: settings whose size passes 4 GB, DPERR_INVALIDPARAMS (Wine's size wraps)");
            return DPERR_INVALIDPARAMS;
        }
        state(|s| {
            s.apps.entry(target).or_default().conn = Some(c);
        });
        DP_OK
    }

    /// Wine's stub: DPERR_OUTOFMEMORY.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_SetLobbyMessageEvent (FIXME stub)
    pub fn SetLobbyMessageEvent(
        _ctx: &mut Context,
        this: u32,
        _flags: u32,
        _appid: u32,
        _event: u32,
    ) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlayLobby::SetLobbyMessageEvent: DPERR_OUTOFMEMORY (Wine's stub too)"
        );
        DPERR_OUTOFMEMORY
    }

    /// A DirectPlay address of the elements given (see `create_compound`).
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_CreateCompoundAddress
    pub fn CreateCompoundAddress(
        ctx: &mut Context,
        _this: u32,
        elements: u32,
        count: u32,
        address: u32,
        address_size: u32,
        ansi: bool,
    ) -> u32 {
        if elements == 0 || count == 0 {
            return DPERR_INVALIDPARAMS;
        }
        // Issue 1093: the elements must be in guest memory before a list of `count` is made (a
        // garbage count reserved gigabytes); Wine faults reading past them.
        let in_memory = count
            .checked_mul(ELEMENT_SIZE)
            .is_some_and(|n| crate::guest::bytes(&ctx.memory, elements, n as usize).is_some());
        if !in_memory {
            crate::guest::bad_pointer("IDirectPlayLobby::CreateCompoundAddress", elements);
            return DPERR_INVALIDPARAMS;
        }
        // The elements are read where they are, twice (sizing, then writing): a list of `count`
        // host Elements is larger than the guest's and could exhaust the host heap.
        let element = move |ctx: &Context, i: u32| {
            let at = elements.wrapping_add(i.wrapping_mul(ELEMENT_SIZE));
            Element {
                kind: guid_at(ctx, at),
                size: ctx.memory.read::<u32>(at.wrapping_add(16)),
                data: ctx.memory.read::<u32>(at.wrapping_add(20)),
            }
        };
        create_compound(ctx, count, &element, address, address_size, ansi)
    }

    /// Wine's stub: DP_OK, nothing registered.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_RegisterApplication (FIXME stub)
    pub fn RegisterApplication(_ctx: &mut Context, this: u32, _flags: u32, _desc: u32) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlayLobby::RegisterApplication: DP_OK, nothing registered (Wine's stub too)"
        );
        DP_OK
    }

    /// Wine's stub: DP_OK.
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_UnregisterApplication (FIXME stub)
    pub fn UnregisterApplication(_ctx: &mut Context, this: u32, _flags: u32, _guid: u32) -> u32 {
        let _ = this;
        crate::faked::faked!(
            "dplayx",
            "IDirectPlayLobby::UnregisterApplication: DP_OK, nothing unregistered (Wine's stub too)"
        );
        DP_OK
    }

    /// A lobbied application's wait flag is set (or cleared with DPLWAIT_CANCEL) and Wine answers
    /// DPERR_NOTLOBBIED; an application that isn't lobbied gets DP_OK. (Wine's FIXME: "What is
    /// the correct error return code?")
    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_WaitForConnectionSettings,
    // dplayx_global.c DPLAYX_WaitForConnectionSettings
    pub fn WaitForConnectionSettings(ctx: &mut Context, _this: u32, flags: u32) -> u32 {
        let pid = process_id(ctx);
        let wait = flags & DPLWAIT_CANCEL == 0;
        let lobbied = state(|s| match s.apps.get_mut(&pid) {
            Some(a) => {
                a.waiting = wait;
                true
            }
            None => false,
        });
        if lobbied { DPERR_NOTLOBBIED } else { DP_OK }
    }
    // provenance: wine-port dlls/dplayx/dplobby.c DPL_CreateCompoundAddress (lines 1108-1275) (LGPL-2.1-or-later)

    // provenance: wine-port dlls/dplayx/dplobby.c [DPL_CreateCompoundAddress] (LGPL-2.1-or-later)
    /// The size of an address of `elements` and, with room, the address: a DPAID_TotalSize chunk,
    /// then a chunk per element Wine knows (provider GUIDs, phone/modem/INet strings of the
    /// interface's kind, a port, a COM port); others are skipped. A string GUID of the other
    /// kind is DPERR_INVALIDFLAGS. Without room (`address` NULL or *address_size too small), the
    /// size needed and DPERR_BUFFERTOOSMALL.
    // Wine: dlls/dplayx/dplobby.c DPL_CreateCompoundAddress
    fn create_compound(
        ctx: &mut Context,
        count: u32,
        element: &dyn Fn(&Context, u32) -> Element,
        address: u32,
        address_size: u32,
        ansi: bool,
    ) -> u32 {
        let mut need: Option<u32> = Some(DPADDRESS_SIZE + 4);
        for i in 0..count {
            let e = element(ctx, i);
            let add = match e.kind {
                DPAID_SERVICEPROVIDER | DPAID_LOBBYPROVIDER => Some(DPADDRESS_SIZE + 16),
                DPAID_PHONE | DPAID_MODEM | DPAID_INET => {
                    if !ansi {
                        return DPERR_INVALIDFLAGS;
                    }
                    DPADDRESS_SIZE.checked_add(e.size)
                }
                DPAID_PHONEW | DPAID_MODEMW | DPAID_INETW => {
                    if ansi {
                        return DPERR_INVALIDFLAGS;
                    }
                    e.size
                        .checked_mul(2)
                        .and_then(|n| n.checked_add(DPADDRESS_SIZE))
                }
                DPAID_INETPORT => Some(DPADDRESS_SIZE + 2),
                DPAID_COMPORT => Some(DPADDRESS_SIZE + COMPORTADDRESS_SIZE),
                _ => Some(0),
            };
            need = need.zip(add).and_then(|(n, a)| n.checked_add(a));
        }
        // Issue 1098: sizes whose sum doesn't fit a DWORD are refused (Wine's sum wraps, then its
        // copies run past the buffer).
        let Some(need) = need else {
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::CreateCompoundAddress: element sizes past 4 GB, DPERR_INVALIDPARAMS (Wine's sum wraps)");
            return DPERR_INVALIDPARAMS;
        };
        if address_size == 0 {
            crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby::CreateCompoundAddress(size NULL): DPERR_INVALIDPARAMS where Wine faults");
            return DPERR_INVALIDPARAMS;
        }
        if address == 0 || ctx.memory.read::<u32>(address_size) < need {
            ctx.memory.write::<u32>(address_size, need);
            return DPERR_BUFFERTOOSMALL;
        }
        // A DPADDRESS header at `at`; its data's address.
        fn chunk(ctx: &mut Context, at: u32, kind: u128, size: u32) -> u32 {
            ctx.memory.write(at, guid_bytes(kind));
            ctx.memory.write::<u32>(at.wrapping_add(16), size);
            at.wrapping_add(DPADDRESS_SIZE)
        }
        let data = chunk(ctx, address, DPAID_TOTALSIZE, 4);
        ctx.memory.write::<u32>(data, need);
        let mut at = data.wrapping_add(4);
        for i in 0..count {
            let e = element(ctx, i);
            at = match e.kind {
                DPAID_SERVICEPROVIDER | DPAID_LOBBYPROVIDER => {
                    let d = chunk(ctx, at, e.kind, 16);
                    let g: [u8; 16] = ctx.memory.read(e.data);
                    ctx.memory.write(d, g);
                    d.wrapping_add(16)
                }
                DPAID_PHONE | DPAID_MODEM | DPAID_INET => {
                    let d = chunk(ctx, at, e.kind, e.size);
                    copy_n(ctx, d, e.data, e.size, 1);
                    d.wrapping_add(e.size)
                }
                DPAID_PHONEW | DPAID_MODEMW | DPAID_INETW => {
                    let d = chunk(ctx, at, e.kind, e.size);
                    copy_n(ctx, d, e.data, e.size, 2);
                    d.wrapping_add(e.size.wrapping_mul(2))
                }
                DPAID_INETPORT => {
                    let d = chunk(ctx, at, e.kind, e.size);
                    let port = ctx.memory.read::<u16>(e.data);
                    ctx.memory.write::<u16>(d, port);
                    d.wrapping_add(2)
                }
                DPAID_COMPORT => {
                    let d = chunk(ctx, at, e.kind, e.size);
                    // Wine copies sizeof(DPADDRESS) bytes (its FIXME: the size).
                    for i in 0..DPADDRESS_SIZE {
                        let b = ctx.memory.read::<u8>(e.data.wrapping_add(i));
                        ctx.memory.write::<u8>(d.wrapping_add(i), b);
                    }
                    d.wrapping_add(DPADDRESS_SIZE)
                }
                _ => at,
            };
        }
        DP_OK
    }

    /// lstrcpynA/W: at most n-1 characters of `unit` bytes from `src`, then a terminator (n = 0:
    /// nothing).
    fn copy_n(ctx: &mut Context, dst: u32, src: u32, n: u32, unit: u32) {
        if n == 0 {
            return;
        }
        let mut i: u32 = 0;
        while i.saturating_add(1) < n {
            let (s, d) = (
                src.wrapping_add(i.wrapping_mul(unit)),
                dst.wrapping_add(i.wrapping_mul(unit)),
            );
            let c = if unit == 2 {
                ctx.memory.read::<u16>(s) as u32
            } else {
                ctx.memory.read::<u8>(s) as u32
            };
            if c == 0 {
                break;
            }
            if unit == 2 {
                ctx.memory.write::<u16>(d, c as u16);
            } else {
                ctx.memory.write::<u8>(d, c as u8);
            }
            i = i.saturating_add(1);
        }
        let d = dst.wrapping_add(i.wrapping_mul(unit));
        if unit == 2 {
            ctx.memory.write::<u16>(d, 0);
        } else {
            ctx.memory.write::<u8>(d, 0);
        }
    }

    /// A string at `at` in the interface's kind (NULL: none), at most MAX_TEXT characters.
    fn read_text(ctx: &Context, at: u32, ansi: bool) -> Option<Text> {
        if at == 0 {
            return None;
        }
        Some(if ansi {
            Text::A(
                (0u32..MAX_TEXT)
                    .map(|i| ctx.memory.read::<u8>(at.wrapping_add(i)))
                    .take_while(|&b| b != 0)
                    .collect(),
            )
        } else {
            Text::W(
                (0u32..MAX_TEXT)
                    .map(|i| ctx.memory.read::<u16>(at.wrapping_add(i.wrapping_mul(2))))
                    .take_while(|&u| u != 0)
                    .collect(),
            )
        })
    }

    // provenance: wine-informed dlls/dplayx/dplayx_global.c DPLAYX_CopyConnStructA (LGPL-2.1-or-later)
    /// `N` bytes of guest memory at `at`, None where they aren't all there (Wine would fault).
    fn guest_array<const N: usize>(ctx: &Context, at: u32) -> Option<[u8; N]> {
        crate::guest::bytes(&ctx.memory, at, N).and_then(|b| <[u8; N]>::try_from(b).ok())
    }

    /// The most address bytes taken: Wine copies the whole DPLCONNECTION into one 508-byte block
    /// of its shared heap (dplayx_global.c:78-84, DPLAYX_PrivHeapAlloc:107-117 clamps the
    /// request and the copy overruns it), so a real address is far smaller.
    const MAX_ADDRESS: u32 = 1 << 16;

    /// The connection settings at `conn`, as DPLAYX_CopyConnStructA/W copies them; None (logged
    /// as a bad pointer) for a structure, session, name or address that isn't in guest memory, or
    /// an address over MAX_ADDRESS, where Wine faults or overruns its block.
    fn read_conn(ctx: &Context, conn: u32, ansi: bool) -> Option<Conn> {
        let bad = |at: u32| {
            crate::guest::bad_pointer("IDirectPlayLobby::SetConnectionSettings", at);
            None
        };
        let Some(head) = guest_array::<40>(ctx, conn) else {
            return bad(conn);
        };
        // A DWORD of the structure at `at` (its pointers and sizes), read from guest memory.
        let word = |at: u32, off: u32| ctx.memory.read::<u32>(at.wrapping_add(off));
        let session = match word(conn, 8) {
            0 => None,
            p => {
                let Some(desc) = guest_array::<80>(ctx, p) else {
                    return bad(p);
                };
                Some((
                    desc,
                    read_text(ctx, word(p, 48), ansi),
                    read_text(ctx, word(p, 52), ansi),
                ))
            }
        };
        let player = match word(conn, 12) {
            0 => None,
            p => {
                let Some(name) = guest_array::<16>(ctx, p) else {
                    return bad(p);
                };
                Some((
                    name,
                    read_text(ctx, word(p, 8), ansi),
                    read_text(ctx, word(p, 12), ansi),
                ))
            }
        };
        let address_size = word(conn, 36);
        let address = match word(conn, 32) {
            0 => None,
            p => {
                if address_size > MAX_ADDRESS {
                    log::warn!(
                        "dplayx: SetConnectionSettings: a {address_size}-byte address (Wine's whole block is 508 bytes): refused"
                    );
                    return bad(p);
                }
                match crate::guest::bytes(&ctx.memory, p, address_size as usize) {
                    Some(b) => Some(b.to_vec()),
                    None => return bad(p),
                }
            }
        };
        Some(Conn {
            head,
            session,
            player,
            address,
            address_size,
        })
    }

    /// A stored string in the kind `ansi` asks for: as stored, or converted when the settings
    /// came through the other interface. (Wine copies the bytes with the other kind's string
    /// functions, a mismatch: strlen of UTF-16 text stops after its first character.)
    fn text_units(t: &Text, ansi: bool) -> Vec<u16> {
        match (t, ansi) {
            (Text::A(b), true) => b.iter().map(|&c| c as u16).collect(),
            (Text::W(w), false) => w.clone(),
            (Text::A(b), false) => {
                crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby3::GetConnectionSettings of ANSI settings: strings converted, where Wine copies them as UTF-16");
                b.iter().map(|&c| c as u16).collect()
            }
            (Text::W(w), true) => {
                crate::faked::faked!(kind: "differs", "dplayx", "IDirectPlayLobby3A::GetConnectionSettings of Unicode settings: strings converted, where Wine copies them as ANSI");
                w.iter()
                    .map(|&u| if u < 0x100 { u } else { b'?' as u16 })
                    .collect()
            }
        }
    }

    fn text_size(t: &Option<Text>, ansi: bool) -> u32 {
        let unit = if ansi { 1 } else { 2 };
        t.as_ref().map_or(0, |t| {
            (text_units(t, ansi).len() as u32)
                .saturating_add(1)
                .saturating_mul(unit)
        })
    }

    // provenance: wine-port dlls/dplayx/dplayx_global.c DPLAYX_SizeOfLobbyDataA (683-728), DPLAYX_SizeOfLobbyDataW (730-) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    // Wine: dlls/dplayx/dplayx_global.c DPLAYX_SizeOfLobbyDataA/W
    /// None when the sum doesn't fit a DWORD (issue 1098: Wine's wraps).
    fn conn_size(c: &Conn, ansi: bool) -> Option<u32> {
        let mut n = Some(DPLCONNECTION_SIZE);
        if let Some((_, name, pw)) = &c.session {
            n = n
                .and_then(|n| n.checked_add(SESSIONDESC2_SIZE))
                .and_then(|n| n.checked_add(text_size(name, ansi)))
                .and_then(|n| n.checked_add(text_size(pw, ansi)));
        }
        if let Some((_, short, long)) = &c.player {
            n = n
                .and_then(|n| n.checked_add(DPNAME_SIZE))
                .and_then(|n| n.checked_add(text_size(short, ansi)))
                .and_then(|n| n.checked_add(text_size(long, ansi)));
        }
        n.and_then(|n| n.checked_add(c.address_size))
    }

    /// Write a string; its address.
    fn put_text(ctx: &mut Context, at: &mut u32, t: &Option<Text>, ansi: bool) -> u32 {
        let Some(t) = t else {
            return 0;
        };
        let start = *at;
        for u in text_units(t, ansi).into_iter().chain([0]) {
            if ansi {
                ctx.memory.write::<u8>(*at, u as u8);
                *at = at.wrapping_add(1);
            } else {
                ctx.memory.write::<u16>(*at, u);
                *at = at.wrapping_add(2);
            }
        }
        start
    }

    // provenance: wine-port dlls/dplayx/dplayx_global.c DPLAYX_CopyConnStructA (547-613), DPLAYX_CopyConnStructW (615-681) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    // Wine: dlls/dplayx/dplayx_global.c DPLAYX_CopyConnStructA/W
    fn write_conn(ctx: &mut Context, dest: u32, c: &Conn, ansi: bool) {
        ctx.memory.write(dest, c.head);
        let mut at = dest.wrapping_add(DPLCONNECTION_SIZE);
        if let Some((desc, name, pw)) = &c.session {
            let d = at;
            ctx.memory.write(d, *desc);
            at = at.wrapping_add(SESSIONDESC2_SIZE);
            ctx.memory.write::<u32>(dest.wrapping_add(8), d);
            // A string the settings lack keeps the source's pointer, as Wine's struct copy does.
            if name.is_some() {
                let p = put_text(ctx, &mut at, name, ansi);
                ctx.memory.write::<u32>(d.wrapping_add(48), p);
            }
            if pw.is_some() {
                let p = put_text(ctx, &mut at, pw, ansi);
                ctx.memory.write::<u32>(d.wrapping_add(52), p);
            }
        }
        if let Some((name, short, long)) = &c.player {
            let d = at;
            ctx.memory.write(d, *name);
            at = at.wrapping_add(DPNAME_SIZE);
            ctx.memory.write::<u32>(dest.wrapping_add(12), d);
            if short.is_some() {
                let p = put_text(ctx, &mut at, short, ansi);
                ctx.memory.write::<u32>(d.wrapping_add(8), p);
            }
            if long.is_some() {
                let p = put_text(ctx, &mut at, long, ansi);
                ctx.memory.write::<u32>(d.wrapping_add(12), p);
            }
        }
        if let Some(addr) = &c.address {
            ctx.memory.write::<u32>(dest.wrapping_add(32), at);
            for (i, b) in addr.iter().enumerate() {
                ctx.memory.write::<u8>(at.wrapping_add(i as u32), *b);
            }
        }
    }
}

// ---- The DLL's exports -----------------------------------------------------------------------

/// DirectPlayCreate: a DirectPlay object as IDirectPlay. GUID_NULL binds no provider (DP_OK);
/// any other GUID names the provider to bind, looked up among the registered connections. None
/// is registered: DPERR_UNAVAILABLE, with the object left in *lplpDP as Wine leaves it.
// Wine: dlls/dplayx/dplay.c DirectPlayCreate
#[win32_derive::dllexport]
pub fn DirectPlayCreate(ctx: &mut Context, lpGUID: u32, lplpDP: u32, pUnk: u32) -> u32 {
    if pUnk != 0 {
        return CLASS_E_NOAGGREGATION;
    }
    if lplpDP == 0 || lpGUID == 0 {
        return DPERR_INVALIDPARAMS;
    }
    let Ok(dp) = dplay_create(ctx, IID_IDIRECTPLAY) else {
        return DPERR_UNAVAILABLE;
    };
    ctx.memory.write::<u32>(lplpDP, dp);
    if guid_at(ctx, lpGUID) == GUID_NULL {
        return DP_OK;
    }
    // QueryInterface(IID_IDirectPlay3A), EnumConnections finds nothing, Release.
    no_sp!("DirectPlayCreate(service provider GUID) fails DPERR_UNAVAILABLE");
    DPERR_UNAVAILABLE
}

/// DirectPlayEnumerateA: each registered DirectPlay service provider to the callback. None is:
/// DP_OK, the callback never called. A NULL callback: DPERR_INVALIDPARAMS.
// Wine: dlls/dplayx/dplay.c DirectPlayEnumerateA, DirectPlayEnumerateAW
#[win32_derive::dllexport]
pub fn DirectPlayEnumerateA(_ctx: &mut Context, lpEnumCallback: u32, _lpContext: u32) -> u32 {
    enumerate(lpEnumCallback)
}

/// DirectPlayEnumerateW: as DirectPlayEnumerateA.
// Wine: dlls/dplayx/dplay.c DirectPlayEnumerateW, DirectPlayEnumerateAW
#[win32_derive::dllexport]
pub fn DirectPlayEnumerateW(_ctx: &mut Context, lpEnumCallback: u32, _lpContext: u32) -> u32 {
    enumerate(lpEnumCallback)
}

/// DirectPlayEnumerate (ordinal 9): DirectPlayEnumerateA.
// Wine: dlls/dplayx/dplayx.spec (9 DirectPlayEnumerate = DirectPlayEnumerateA)
#[win32_derive::dllexport]
pub fn DirectPlayEnumerate(ctx: &mut Context, lpEnumCallback: u32, lpContext: u32) -> u32 {
    DirectPlayEnumerateA(ctx, lpEnumCallback, lpContext)
}

fn enumerate(cb: u32) -> u32 {
    if cb == 0 {
        return DPERR_INVALIDPARAMS;
    }
    no_sp!("DirectPlayEnumerate lists none");
    DP_OK
}

/// DirectPlayLobbyCreateA: a lobby object as IDirectPlayLobbyA. The provider GUID, data and size
/// must be NULL/0 (DPERR_INVALIDPARAMS), no aggregation (CLASS_E_NOAGGREGATION); either sets
/// *lplpDPL to NULL.
// Wine: dlls/dplayx/dplobby.c DirectPlayLobbyCreateA
#[win32_derive::dllexport]
pub fn DirectPlayLobbyCreateA(
    ctx: &mut Context,
    lpGUIDDSP: u32,
    lplpDPL: u32,
    lpUnk: u32,
    lpData: u32,
    dwDataSize: u32,
) -> u32 {
    lobby_create(
        ctx,
        lpGUIDDSP,
        lplpDPL,
        lpUnk,
        lpData,
        dwDataSize,
        IID_IDIRECTPLAYLOBBYA,
    )
}

/// DirectPlayLobbyCreateW: as DirectPlayLobbyCreateA, as IDirectPlayLobby.
// Wine: dlls/dplayx/dplobby.c DirectPlayLobbyCreateW
#[win32_derive::dllexport]
pub fn DirectPlayLobbyCreateW(
    ctx: &mut Context,
    lpGUIDDSP: u32,
    lplpDPL: u32,
    lpUnk: u32,
    lpData: u32,
    dwDataSize: u32,
) -> u32 {
    lobby_create(
        ctx,
        lpGUIDDSP,
        lplpDPL,
        lpUnk,
        lpData,
        dwDataSize,
        IID_IDIRECTPLAYLOBBY,
    )
}

fn lobby_create(
    ctx: &mut Context,
    guid: u32,
    out: u32,
    unk: u32,
    data: u32,
    size: u32,
    iid: u128,
) -> u32 {
    if out == 0 {
        crate::faked::faked!(kind: "differs", "dplayx", "DirectPlayLobbyCreate(lplpDPL NULL): DPERR_INVALIDPARAMS where Wine faults");
        return DPERR_INVALIDPARAMS;
    }
    if guid != 0 || data != 0 || size != 0 {
        ctx.memory.write::<u32>(out, 0);
        return DPERR_INVALIDPARAMS;
    }
    if unk != 0 {
        ctx.memory.write::<u32>(out, 0);
        return CLASS_E_NOAGGREGATION;
    }
    match dplobby_create(ctx, iid) {
        Ok(p) => {
            ctx.memory.write::<u32>(out, p);
            DP_OK
        }
        Err(hr) => {
            ctx.memory.write::<u32>(out, 0);
            hr
        }
    }
}

/// DirectPlayCreate by ordinal (1).
// Wine: dlls/dplayx/dplay.c DirectPlayCreate (dplayx.spec ordinal 1)
#[win32_derive::dllexport]
pub fn ordinal1(ctx: &mut Context, lpGUID: u32, lplpDP: u32, pUnk: u32) -> u32 {
    DirectPlayCreate(ctx, lpGUID, lplpDP, pUnk)
}

/// DirectPlayEnumerateA by ordinal (2).
// Wine: dlls/dplayx/dplay.c DirectPlayEnumerateA (dplayx.spec ordinal 2)
#[win32_derive::dllexport]
pub fn ordinal2(ctx: &mut Context, lpEnumCallback: u32, lpContext: u32) -> u32 {
    DirectPlayEnumerateA(ctx, lpEnumCallback, lpContext)
}

/// DirectPlayEnumerateW by ordinal (3).
// Wine: dlls/dplayx/dplay.c DirectPlayEnumerateW (dplayx.spec ordinal 3)
#[win32_derive::dllexport]
pub fn ordinal3(ctx: &mut Context, lpEnumCallback: u32, lpContext: u32) -> u32 {
    DirectPlayEnumerateW(ctx, lpEnumCallback, lpContext)
}

/// DirectPlayLobbyCreateA by ordinal (4).
// Wine: dlls/dplayx/dplobby.c DirectPlayLobbyCreateA (dplayx.spec ordinal 4)
#[win32_derive::dllexport]
pub fn ordinal4(
    ctx: &mut Context,
    lpGUIDDSP: u32,
    lplpDPL: u32,
    lpUnk: u32,
    lpData: u32,
    dwDataSize: u32,
) -> u32 {
    DirectPlayLobbyCreateA(ctx, lpGUIDDSP, lplpDPL, lpUnk, lpData, dwDataSize)
}

/// DirectPlayLobbyCreateW by ordinal (5).
// Wine: dlls/dplayx/dplobby.c DirectPlayLobbyCreateW (dplayx.spec ordinal 5)
#[win32_derive::dllexport]
pub fn ordinal5(
    ctx: &mut Context,
    lpGUIDDSP: u32,
    lplpDPL: u32,
    lpUnk: u32,
    lpData: u32,
    dwDataSize: u32,
) -> u32 {
    DirectPlayLobbyCreateW(ctx, lpGUIDDSP, lplpDPL, lpUnk, lpData, dwDataSize)
}

/// DirectPlayEnumerate by ordinal (9).
// Wine: dlls/dplayx/dplay.c DirectPlayEnumerateA (dplayx.spec ordinal 9)
#[win32_derive::dllexport]
pub fn ordinal9(ctx: &mut Context, lpEnumCallback: u32, lpContext: u32) -> u32 {
    DirectPlayEnumerateA(ctx, lpEnumCallback, lpContext)
}

/// DllGetClassObject: the class object of CLSID_DirectPlay or CLSID_DirectPlayLobby, as its
/// QueryInterface answers `riid` (IUnknown or IClassFactory); other classes
/// CLASS_E_CLASSNOTAVAILABLE.
// Wine: dlls/dplayx/dpclassfactory.c DllGetClassObject, IClassFactoryImpl_QueryInterface
#[win32_derive::dllexport]
pub fn DllGetClassObject(ctx: &mut Context, rclsid: u32, riid: u32, ppv: u32) -> u32 {
    let clsid = guid_at(ctx, rclsid);
    let lobby = match clsid {
        CLSID_DIRECTPLAY => false,
        CLSID_DIRECTPLAYLOBBY => true,
        _ => return CLASS_E_CLASSNOTAVAILABLE,
    };
    match class_object(ctx, lobby) {
        Ok(factory) => IClassFactory::QueryInterface(ctx, factory, riid, ppv),
        Err(hr) => {
            if ppv != 0 {
                ctx.memory.write::<u32>(ppv, 0);
            }
            hr
        }
    }
}

/// The class object of DirectPlay or (`lobby`) DirectPlayLobby: static, one each.
/// REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic dplayx".
fn class_object(ctx: &mut Context, lobby: bool) -> Result<u32, u32> {
    let have = state(|s| if lobby { s.factories.1 } else { s.factories.0 });
    if have != 0 {
        return Ok(have);
    }
    let f = IClassFactory::new(ctx)?;
    state(|s| {
        if lobby {
            s.factories.1 = f;
        } else {
            s.factories.0 = f;
        }
    });
    Ok(f)
}

/// CoCreateInstance of CLSID_DirectPlay or CLSID_DirectPlayLobby (ole32.rs): the class
/// factory's CreateInstance (no aggregation), then the object as `riid` asks.
// Wine: dlls/dplayx/dpclassfactory.c IClassFactoryImpl_CreateInstance
pub fn create_instance(ctx: &mut Context, lobby: bool, outer: u32, riid: u32) -> Result<u32, u32> {
    if outer != 0 {
        return Err(CLASS_E_NOAGGREGATION);
    }
    let iid = guid_at(ctx, riid);
    if lobby {
        dplobby_create(ctx, iid)
    } else {
        dplay_create(ctx, iid)
    }
}

/// CoCreateInstance handler registered in `crate::com_classes`.
// Wine: dlls/dplayx/dpclassfactory.c IClassFactoryImpl_CreateInstance -> dplay_create,
// dplobby_create
pub fn com_create_instance(
    ctx: &mut Context,
    _rclsid: u32,
    clsid: u128,
    pUnkOuter: u32,
    riid: u32,
    ppv: u32,
) -> Option<u32> {
    let lobby = match clsid {
        CLSID_DIRECTPLAY => false,
        CLSID_DIRECTPLAYLOBBY => true,
        _ => return None,
    };
    Some(match create_instance(ctx, lobby, pUnkOuter, riid) {
        Ok(obj) => {
            ctx.memory.write::<u32>(ppv, obj);
            if obj == 0 {
                crate::com::REGDB_E_CLASSNOTREG
            } else {
                0
            }
        }
        Err(hr) => {
            ctx.memory.write::<u32>(ppv, 0);
            hr
        }
    })
}

// provenance-begin: wine-data/fact dlls/dplayx/dplay.c dp_vt/dp2_vt/dp3_vt/dp4_vt and IDirectPlay*Impl_* signatures; dlls/dplayx/dplobby.c dpl3_vt; dpclassfactory.c (borderline: see plans/PROVENANCE_INVENTORY.md)
pub mod IClassFactory {
    use super::*;

    com_methods!(
        "IClassFactory",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "CreateInstance",
            "LockServer"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// IUnknown or IClassFactory: itself; otherwise *ppv NULL and E_NOINTERFACE.
    // Wine: dlls/dplayx/dpclassfactory.c IClassFactoryImpl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        if ppv == 0 {
            crate::faked::faked!(kind: "differs", "dplayx", "IClassFactory::QueryInterface(ppv NULL): E_INVALIDARG where Wine faults");
            return E_INVALIDARG;
        }
        let iid = guid_at(ctx, riid);
        if iid == IID_IUNKNOWN || iid == IID_ICLASSFACTORY {
            ctx.memory.write::<u32>(ppv, this);
            return S_OK;
        }
        ctx.memory.write::<u32>(ppv, 0);
        E_NOINTERFACE
    }

    /// A static object: 2.
    // Wine: dlls/dplayx/dpclassfactory.c IClassFactoryImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        let _ = this;
        2
    }

    /// A static object: 1.
    // Wine: dlls/dplayx/dpclassfactory.c IClassFactoryImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        let _ = this;
        1
    }

    /// No aggregation; a new object of this factory's class as `riid` asks.
    // Wine: dlls/dplayx/dpclassfactory.c IClassFactoryImpl_CreateInstance
    #[win32_derive::dllexport]
    pub fn CreateInstance(ctx: &mut Context, this: u32, pOuter: u32, riid: u32, ppv: u32) -> u32 {
        if pOuter != 0 {
            return CLASS_E_NOAGGREGATION;
        }
        if ppv == 0 {
            crate::faked::faked!(kind: "differs", "dplayx", "IClassFactory::CreateInstance(ppv NULL): E_INVALIDARG where Wine faults");
            return E_INVALIDARG;
        }
        let lobby = state(|s| s.factories.1 == this);
        let iid = guid_at(ctx, riid);
        let made = if lobby {
            dplobby_create(ctx, iid)
        } else {
            dplay_create(ctx, iid)
        };
        match made {
            Ok(p) => {
                ctx.memory.write::<u32>(ppv, p);
                S_OK
            }
            Err(hr) => {
                ctx.memory.write::<u32>(ppv, 0);
                hr
            }
        }
    }

    /// Wine's stub: S_OK, nothing locked.
    // Wine: dlls/dplayx/dpclassfactory.c IClassFactoryImpl_LockServer (FIXME stub)
    #[win32_derive::dllexport]
    pub fn LockServer(_ctx: &mut Context, this: u32, dolock: u32) -> u32 {
        let _ = (this, dolock);
        crate::faked::faked!(
            "dplayx",
            "IClassFactory::LockServer: S_OK, nothing locked (Wine's stub too)"
        );
        S_OK
    }
}

/// IDirectPlay (DirectX 1-3's DirectPlayCreate): IUnknown's methods, the rest Wine's E_NOTIMPL stubs.
pub mod IDirectPlay {
    use super::*;

    com_methods!(
        "IDirectPlay",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "AddPlayerToGroup",
            "Close",
            "CreatePlayer",
            "CreateGroup",
            "DeletePlayerFromGroup",
            "DestroyPlayer",
            "DestroyGroup",
            "EnableNewPlayers",
            "EnumGroupPlayers",
            "EnumGroups",
            "EnumPlayers",
            "EnumSessions",
            "GetCaps",
            "GetMessageCount",
            "GetPlayerCaps",
            "GetPlayerName",
            "Initialize",
            "Open",
            "Receive",
            "SaveSession",
            "Send",
            "SetPlayerName",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        dp::QueryInterface(ctx, this, riid, ppv)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        dp::AddRef(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        dp::Release(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_AddPlayerToGroup
    #[win32_derive::dllexport]
    pub fn AddPlayerToGroup(ctx: &mut Context, this: u32, _group: u32, _player: u32) -> u32 {
        dp1::not_implemented(ctx, this, "AddPlayerToGroup")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_Close
    #[win32_derive::dllexport]
    pub fn Close(ctx: &mut Context, this: u32) -> u32 {
        dp1::not_implemented(ctx, this, "Close")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_CreatePlayer
    #[win32_derive::dllexport]
    pub fn CreatePlayer(
        ctx: &mut Context,
        this: u32,
        _player: u32,
        _name: u32,
        _fullname: u32,
        _event: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "CreatePlayer")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_CreateGroup
    #[win32_derive::dllexport]
    pub fn CreateGroup(
        ctx: &mut Context,
        this: u32,
        _group: u32,
        _name: u32,
        _fullname: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "CreateGroup")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_DeletePlayerFromGroup
    #[win32_derive::dllexport]
    pub fn DeletePlayerFromGroup(ctx: &mut Context, this: u32, _group: u32, _player: u32) -> u32 {
        dp1::not_implemented(ctx, this, "DeletePlayerFromGroup")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_DestroyPlayer
    #[win32_derive::dllexport]
    pub fn DestroyPlayer(ctx: &mut Context, this: u32, _player: u32) -> u32 {
        dp1::not_implemented(ctx, this, "DestroyPlayer")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_DestroyGroup
    #[win32_derive::dllexport]
    pub fn DestroyGroup(ctx: &mut Context, this: u32, _group: u32) -> u32 {
        dp1::not_implemented(ctx, this, "DestroyGroup")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_EnableNewPlayers
    #[win32_derive::dllexport]
    pub fn EnableNewPlayers(ctx: &mut Context, this: u32, _enable: u32) -> u32 {
        dp1::not_implemented(ctx, this, "EnableNewPlayers")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_EnumGroupPlayers
    #[win32_derive::dllexport]
    pub fn EnumGroupPlayers(
        ctx: &mut Context,
        this: u32,
        _group: u32,
        _cb: u32,
        _context: u32,
        _flags: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "EnumGroupPlayers")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_EnumGroups
    #[win32_derive::dllexport]
    pub fn EnumGroups(
        ctx: &mut Context,
        this: u32,
        _session: u32,
        _cb: u32,
        _context: u32,
        _flags: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "EnumGroups")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_EnumPlayers
    #[win32_derive::dllexport]
    pub fn EnumPlayers(
        ctx: &mut Context,
        this: u32,
        _session: u32,
        _cb: u32,
        _context: u32,
        _flags: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "EnumPlayers")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_EnumSessions
    #[win32_derive::dllexport]
    pub fn EnumSessions(
        ctx: &mut Context,
        this: u32,
        _sdesc: u32,
        _timeout: u32,
        _cb: u32,
        _context: u32,
        _flags: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "EnumSessions")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_GetCaps
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, _caps: u32) -> u32 {
        dp1::not_implemented(ctx, this, "GetCaps")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_GetMessageCount
    #[win32_derive::dllexport]
    pub fn GetMessageCount(ctx: &mut Context, this: u32, _player: u32, _count: u32) -> u32 {
        dp1::not_implemented(ctx, this, "GetMessageCount")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_GetPlayerCaps
    #[win32_derive::dllexport]
    pub fn GetPlayerCaps(ctx: &mut Context, this: u32, _player: u32, _caps: u32) -> u32 {
        dp1::not_implemented(ctx, this, "GetPlayerCaps")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_GetPlayerName
    #[win32_derive::dllexport]
    pub fn GetPlayerName(
        ctx: &mut Context,
        this: u32,
        _player: u32,
        _name: u32,
        _size_name: u32,
        _fullname: u32,
        _size_fullname: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "GetPlayerName")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_Initialize
    #[win32_derive::dllexport]
    pub fn Initialize(ctx: &mut Context, this: u32, _guid: u32) -> u32 {
        dp1::not_implemented(ctx, this, "Initialize")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_Open
    #[win32_derive::dllexport]
    pub fn Open(ctx: &mut Context, this: u32, _sdesc: u32) -> u32 {
        dp1::not_implemented(ctx, this, "Open")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_Receive
    #[win32_derive::dllexport]
    pub fn Receive(
        ctx: &mut Context,
        this: u32,
        _from: u32,
        _to: u32,
        _flags: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "Receive")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_SaveSession
    #[win32_derive::dllexport]
    pub fn SaveSession(ctx: &mut Context, this: u32, _reserved: u32) -> u32 {
        dp1::not_implemented(ctx, this, "SaveSession")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_Send
    #[win32_derive::dllexport]
    pub fn Send(
        ctx: &mut Context,
        this: u32,
        _from: u32,
        _to: u32,
        _flags: u32,
        _data: u32,
        _size: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "Send")
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlayImpl_SetPlayerName
    #[win32_derive::dllexport]
    pub fn SetPlayerName(
        ctx: &mut Context,
        this: u32,
        _player: u32,
        _name: u32,
        _fullname: u32,
    ) -> u32 {
        dp1::not_implemented(ctx, this, "SetPlayerName")
    }
}

/// IDirectPlay2A: its own vtable over the object's one state; every method is `dp`'s.
pub mod IDirectPlay2A {
    use super::*;

    com_methods!(
        "IDirectPlay2A",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "AddPlayerToGroup",
            "Close",
            "CreateGroup",
            "CreatePlayer",
            "DeletePlayerFromGroup",
            "DestroyGroup",
            "DestroyPlayer",
            "EnumGroupPlayers",
            "EnumGroups",
            "EnumPlayers",
            "EnumSessions",
            "GetCaps",
            "GetGroupData",
            "GetGroupName",
            "GetMessageCount",
            "GetPlayerAddress",
            "GetPlayerCaps",
            "GetPlayerData",
            "GetPlayerName",
            "GetSessionDesc",
            "Initialize",
            "Open",
            "Receive",
            "Send",
            "SetGroupData",
            "SetGroupName",
            "SetPlayerData",
            "SetPlayerName",
            "SetSessionDesc",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        dp::QueryInterface(ctx, this, riid, ppv)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        dp::AddRef(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        dp::Release(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_AddPlayerToGroup
    #[win32_derive::dllexport]
    pub fn AddPlayerToGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::AddPlayerToGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_Close
    #[win32_derive::dllexport]
    pub fn Close(ctx: &mut Context, this: u32) -> u32 {
        dp::Close(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_CreateGroup
    #[win32_derive::dllexport]
    pub fn CreateGroup(
        ctx: &mut Context,
        this: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroup(ctx, this, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_CreatePlayer
    #[win32_derive::dllexport]
    pub fn CreatePlayer(
        ctx: &mut Context,
        this: u32,
        lpidPlayer: u32,
        name: u32,
        event: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreatePlayer(ctx, this, lpidPlayer, name, event, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_DeletePlayerFromGroup
    #[win32_derive::dllexport]
    pub fn DeletePlayerFromGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::DeletePlayerFromGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_DestroyGroup
    #[win32_derive::dllexport]
    pub fn DestroyGroup(ctx: &mut Context, this: u32, group: u32) -> u32 {
        dp::DestroyGroup(ctx, this, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_DestroyPlayer
    #[win32_derive::dllexport]
    pub fn DestroyPlayer(ctx: &mut Context, this: u32, player: u32) -> u32 {
        dp::DestroyPlayer(ctx, this, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_EnumGroupPlayers
    #[win32_derive::dllexport]
    pub fn EnumGroupPlayers(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupPlayers(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_EnumGroups
    #[win32_derive::dllexport]
    pub fn EnumGroups(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroups(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_EnumPlayers
    #[win32_derive::dllexport]
    pub fn EnumPlayers(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumPlayers(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_EnumSessions
    #[win32_derive::dllexport]
    pub fn EnumSessions(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        timeout: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumSessions(ctx, this, sdesc, timeout, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_GetCaps
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, caps: u32, flags: u32) -> u32 {
        dp::GetCaps(ctx, this, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_GetGroupData
    #[win32_derive::dllexport]
    pub fn GetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_GetGroupName
    #[win32_derive::dllexport]
    pub fn GetGroupName(ctx: &mut Context, this: u32, group: u32, data: u32, size: u32) -> u32 {
        dp::GetGroupName(ctx, this, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_GetMessageCount
    #[win32_derive::dllexport]
    pub fn GetMessageCount(ctx: &mut Context, this: u32, player: u32, count: u32) -> u32 {
        dp::GetMessageCount(ctx, this, player, count)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_GetPlayerAddress
    #[win32_derive::dllexport]
    pub fn GetPlayerAddress(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAddress(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_GetPlayerCaps
    #[win32_derive::dllexport]
    pub fn GetPlayerCaps(ctx: &mut Context, this: u32, player: u32, caps: u32, flags: u32) -> u32 {
        dp::GetPlayerCaps(ctx, this, player, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_GetPlayerData
    #[win32_derive::dllexport]
    pub fn GetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_GetPlayerName
    #[win32_derive::dllexport]
    pub fn GetPlayerName(ctx: &mut Context, this: u32, player: u32, data: u32, size: u32) -> u32 {
        dp::GetPlayerName(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_GetSessionDesc
    #[win32_derive::dllexport]
    pub fn GetSessionDesc(ctx: &mut Context, this: u32, data: u32, size: u32) -> u32 {
        dp::GetSessionDesc(ctx, this, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_Initialize
    #[win32_derive::dllexport]
    pub fn Initialize(ctx: &mut Context, this: u32, guid: u32) -> u32 {
        dp::Initialize(ctx, this, guid)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_Open
    #[win32_derive::dllexport]
    pub fn Open(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::Open(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_Receive
    #[win32_derive::dllexport]
    pub fn Receive(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Receive(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_Send
    #[win32_derive::dllexport]
    pub fn Send(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Send(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_SetGroupData
    #[win32_derive::dllexport]
    pub fn SetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_SetGroupName
    #[win32_derive::dllexport]
    pub fn SetGroupName(ctx: &mut Context, this: u32, group: u32, name: u32, flags: u32) -> u32 {
        dp::SetGroupName(ctx, this, group, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_SetPlayerData
    #[win32_derive::dllexport]
    pub fn SetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_SetPlayerName
    #[win32_derive::dllexport]
    pub fn SetPlayerName(ctx: &mut Context, this: u32, player: u32, name: u32, flags: u32) -> u32 {
        dp::SetPlayerName(ctx, this, player, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2AImpl_SetSessionDesc
    #[win32_derive::dllexport]
    pub fn SetSessionDesc(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::SetSessionDesc(ctx, this, sdesc, flags)
    }
}

/// IDirectPlay2: its own vtable over the object's one state; every method is `dp`'s.
pub mod IDirectPlay2 {
    use super::*;

    com_methods!(
        "IDirectPlay2",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "AddPlayerToGroup",
            "Close",
            "CreateGroup",
            "CreatePlayer",
            "DeletePlayerFromGroup",
            "DestroyGroup",
            "DestroyPlayer",
            "EnumGroupPlayers",
            "EnumGroups",
            "EnumPlayers",
            "EnumSessions",
            "GetCaps",
            "GetGroupData",
            "GetGroupName",
            "GetMessageCount",
            "GetPlayerAddress",
            "GetPlayerCaps",
            "GetPlayerData",
            "GetPlayerName",
            "GetSessionDesc",
            "Initialize",
            "Open",
            "Receive",
            "Send",
            "SetGroupData",
            "SetGroupName",
            "SetPlayerData",
            "SetPlayerName",
            "SetSessionDesc",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        dp::QueryInterface(ctx, this, riid, ppv)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        dp::AddRef(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        dp::Release(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_AddPlayerToGroup
    #[win32_derive::dllexport]
    pub fn AddPlayerToGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::AddPlayerToGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_Close
    #[win32_derive::dllexport]
    pub fn Close(ctx: &mut Context, this: u32) -> u32 {
        dp::Close(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_CreateGroup
    #[win32_derive::dllexport]
    pub fn CreateGroup(
        ctx: &mut Context,
        this: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroup(ctx, this, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_CreatePlayer
    #[win32_derive::dllexport]
    pub fn CreatePlayer(
        ctx: &mut Context,
        this: u32,
        lpidPlayer: u32,
        name: u32,
        event: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreatePlayer(ctx, this, lpidPlayer, name, event, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_DeletePlayerFromGroup
    #[win32_derive::dllexport]
    pub fn DeletePlayerFromGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::DeletePlayerFromGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_DestroyGroup
    #[win32_derive::dllexport]
    pub fn DestroyGroup(ctx: &mut Context, this: u32, group: u32) -> u32 {
        dp::DestroyGroup(ctx, this, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_DestroyPlayer
    #[win32_derive::dllexport]
    pub fn DestroyPlayer(ctx: &mut Context, this: u32, player: u32) -> u32 {
        dp::DestroyPlayer(ctx, this, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_EnumGroupPlayers
    #[win32_derive::dllexport]
    pub fn EnumGroupPlayers(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupPlayers(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_EnumGroups
    #[win32_derive::dllexport]
    pub fn EnumGroups(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroups(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_EnumPlayers
    #[win32_derive::dllexport]
    pub fn EnumPlayers(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumPlayers(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_EnumSessions
    #[win32_derive::dllexport]
    pub fn EnumSessions(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        timeout: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumSessions(ctx, this, sdesc, timeout, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_GetCaps
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, caps: u32, flags: u32) -> u32 {
        dp::GetCaps(ctx, this, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_GetGroupData
    #[win32_derive::dllexport]
    pub fn GetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_GetGroupName
    #[win32_derive::dllexport]
    pub fn GetGroupName(ctx: &mut Context, this: u32, group: u32, data: u32, size: u32) -> u32 {
        dp::GetGroupName(ctx, this, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_GetMessageCount
    #[win32_derive::dllexport]
    pub fn GetMessageCount(ctx: &mut Context, this: u32, player: u32, count: u32) -> u32 {
        dp::GetMessageCount(ctx, this, player, count)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_GetPlayerAddress
    #[win32_derive::dllexport]
    pub fn GetPlayerAddress(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAddress(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_GetPlayerCaps
    #[win32_derive::dllexport]
    pub fn GetPlayerCaps(ctx: &mut Context, this: u32, player: u32, caps: u32, flags: u32) -> u32 {
        dp::GetPlayerCaps(ctx, this, player, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_GetPlayerData
    #[win32_derive::dllexport]
    pub fn GetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_GetPlayerName
    #[win32_derive::dllexport]
    pub fn GetPlayerName(ctx: &mut Context, this: u32, player: u32, data: u32, size: u32) -> u32 {
        dp::GetPlayerName(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_GetSessionDesc
    #[win32_derive::dllexport]
    pub fn GetSessionDesc(ctx: &mut Context, this: u32, data: u32, size: u32) -> u32 {
        dp::GetSessionDesc(ctx, this, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_Initialize
    #[win32_derive::dllexport]
    pub fn Initialize(ctx: &mut Context, this: u32, guid: u32) -> u32 {
        dp::Initialize(ctx, this, guid)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_Open
    #[win32_derive::dllexport]
    pub fn Open(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::Open(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_Receive
    #[win32_derive::dllexport]
    pub fn Receive(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Receive(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_Send
    #[win32_derive::dllexport]
    pub fn Send(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Send(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_SetGroupData
    #[win32_derive::dllexport]
    pub fn SetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_SetGroupName
    #[win32_derive::dllexport]
    pub fn SetGroupName(ctx: &mut Context, this: u32, group: u32, name: u32, flags: u32) -> u32 {
        dp::SetGroupName(ctx, this, group, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_SetPlayerData
    #[win32_derive::dllexport]
    pub fn SetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_SetPlayerName
    #[win32_derive::dllexport]
    pub fn SetPlayerName(ctx: &mut Context, this: u32, player: u32, name: u32, flags: u32) -> u32 {
        dp::SetPlayerName(ctx, this, player, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay2Impl_SetSessionDesc
    #[win32_derive::dllexport]
    pub fn SetSessionDesc(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::SetSessionDesc(ctx, this, sdesc, flags)
    }
}

/// IDirectPlay3A: its own vtable over the object's one state; every method is `dp`'s.
pub mod IDirectPlay3A {
    use super::*;

    com_methods!(
        "IDirectPlay3A",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "AddPlayerToGroup",
            "Close",
            "CreateGroup",
            "CreatePlayer",
            "DeletePlayerFromGroup",
            "DestroyGroup",
            "DestroyPlayer",
            "EnumGroupPlayers",
            "EnumGroups",
            "EnumPlayers",
            "EnumSessions",
            "GetCaps",
            "GetGroupData",
            "GetGroupName",
            "GetMessageCount",
            "GetPlayerAddress",
            "GetPlayerCaps",
            "GetPlayerData",
            "GetPlayerName",
            "GetSessionDesc",
            "Initialize",
            "Open",
            "Receive",
            "Send",
            "SetGroupData",
            "SetGroupName",
            "SetPlayerData",
            "SetPlayerName",
            "SetSessionDesc",
            "AddGroupToGroup",
            "CreateGroupInGroup",
            "DeleteGroupFromGroup",
            "EnumConnections",
            "EnumGroupsInGroup",
            "GetGroupConnectionSettings",
            "InitializeConnection",
            "SecureOpen",
            "SendChatMessage",
            "SetGroupConnectionSettings",
            "StartSession",
            "GetGroupFlags",
            "GetGroupParent",
            "GetPlayerAccount",
            "GetPlayerFlags",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        dp::QueryInterface(ctx, this, riid, ppv)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        dp::AddRef(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        dp::Release(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_AddPlayerToGroup
    #[win32_derive::dllexport]
    pub fn AddPlayerToGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::AddPlayerToGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_Close
    #[win32_derive::dllexport]
    pub fn Close(ctx: &mut Context, this: u32) -> u32 {
        dp::Close(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_CreateGroup
    #[win32_derive::dllexport]
    pub fn CreateGroup(
        ctx: &mut Context,
        this: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroup(ctx, this, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_CreatePlayer
    #[win32_derive::dllexport]
    pub fn CreatePlayer(
        ctx: &mut Context,
        this: u32,
        lpidPlayer: u32,
        name: u32,
        event: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreatePlayer(ctx, this, lpidPlayer, name, event, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_DeletePlayerFromGroup
    #[win32_derive::dllexport]
    pub fn DeletePlayerFromGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::DeletePlayerFromGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_DestroyGroup
    #[win32_derive::dllexport]
    pub fn DestroyGroup(ctx: &mut Context, this: u32, group: u32) -> u32 {
        dp::DestroyGroup(ctx, this, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_DestroyPlayer
    #[win32_derive::dllexport]
    pub fn DestroyPlayer(ctx: &mut Context, this: u32, player: u32) -> u32 {
        dp::DestroyPlayer(ctx, this, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_EnumGroupPlayers
    #[win32_derive::dllexport]
    pub fn EnumGroupPlayers(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupPlayers(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_EnumGroups
    #[win32_derive::dllexport]
    pub fn EnumGroups(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroups(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_EnumPlayers
    #[win32_derive::dllexport]
    pub fn EnumPlayers(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumPlayers(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_EnumSessions
    #[win32_derive::dllexport]
    pub fn EnumSessions(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        timeout: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumSessions(ctx, this, sdesc, timeout, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetCaps
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, caps: u32, flags: u32) -> u32 {
        dp::GetCaps(ctx, this, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetGroupData
    #[win32_derive::dllexport]
    pub fn GetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetGroupName
    #[win32_derive::dllexport]
    pub fn GetGroupName(ctx: &mut Context, this: u32, group: u32, data: u32, size: u32) -> u32 {
        dp::GetGroupName(ctx, this, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetMessageCount
    #[win32_derive::dllexport]
    pub fn GetMessageCount(ctx: &mut Context, this: u32, player: u32, count: u32) -> u32 {
        dp::GetMessageCount(ctx, this, player, count)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetPlayerAddress
    #[win32_derive::dllexport]
    pub fn GetPlayerAddress(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAddress(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetPlayerCaps
    #[win32_derive::dllexport]
    pub fn GetPlayerCaps(ctx: &mut Context, this: u32, player: u32, caps: u32, flags: u32) -> u32 {
        dp::GetPlayerCaps(ctx, this, player, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetPlayerData
    #[win32_derive::dllexport]
    pub fn GetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetPlayerName
    #[win32_derive::dllexport]
    pub fn GetPlayerName(ctx: &mut Context, this: u32, player: u32, data: u32, size: u32) -> u32 {
        dp::GetPlayerName(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetSessionDesc
    #[win32_derive::dllexport]
    pub fn GetSessionDesc(ctx: &mut Context, this: u32, data: u32, size: u32) -> u32 {
        dp::GetSessionDesc(ctx, this, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_Initialize
    #[win32_derive::dllexport]
    pub fn Initialize(ctx: &mut Context, this: u32, guid: u32) -> u32 {
        dp::Initialize(ctx, this, guid)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_Open
    #[win32_derive::dllexport]
    pub fn Open(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::Open(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_Receive
    #[win32_derive::dllexport]
    pub fn Receive(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Receive(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_Send
    #[win32_derive::dllexport]
    pub fn Send(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Send(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_SetGroupData
    #[win32_derive::dllexport]
    pub fn SetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_SetGroupName
    #[win32_derive::dllexport]
    pub fn SetGroupName(ctx: &mut Context, this: u32, group: u32, name: u32, flags: u32) -> u32 {
        dp::SetGroupName(ctx, this, group, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_SetPlayerData
    #[win32_derive::dllexport]
    pub fn SetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_SetPlayerName
    #[win32_derive::dllexport]
    pub fn SetPlayerName(ctx: &mut Context, this: u32, player: u32, name: u32, flags: u32) -> u32 {
        dp::SetPlayerName(ctx, this, player, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_SetSessionDesc
    #[win32_derive::dllexport]
    pub fn SetSessionDesc(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::SetSessionDesc(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_AddGroupToGroup
    #[win32_derive::dllexport]
    pub fn AddGroupToGroup(ctx: &mut Context, this: u32, parent: u32, group: u32) -> u32 {
        dp::AddGroupToGroup(ctx, this, parent, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_CreateGroupInGroup
    #[win32_derive::dllexport]
    pub fn CreateGroupInGroup(
        ctx: &mut Context,
        this: u32,
        parent: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroupInGroup(ctx, this, parent, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_DeleteGroupFromGroup
    #[win32_derive::dllexport]
    pub fn DeleteGroupFromGroup(ctx: &mut Context, this: u32, parent: u32, group: u32) -> u32 {
        dp::DeleteGroupFromGroup(ctx, this, parent, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_EnumConnections
    #[win32_derive::dllexport]
    pub fn EnumConnections(
        ctx: &mut Context,
        this: u32,
        app: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumConnections(ctx, this, app, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_EnumGroupsInGroup
    #[win32_derive::dllexport]
    pub fn EnumGroupsInGroup(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupsInGroup(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetGroupConnectionSettings
    #[win32_derive::dllexport]
    pub fn GetGroupConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        group: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetGroupConnectionSettings(ctx, this, flags, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_InitializeConnection
    #[win32_derive::dllexport]
    pub fn InitializeConnection(ctx: &mut Context, this: u32, connection: u32, flags: u32) -> u32 {
        dp::InitializeConnection(ctx, this, connection, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_SecureOpen
    #[win32_derive::dllexport]
    pub fn SecureOpen(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        flags: u32,
        security: u32,
        credentials: u32,
    ) -> u32 {
        dp::SecureOpen(ctx, this, sdesc, flags, security, credentials)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_SendChatMessage
    #[win32_derive::dllexport]
    pub fn SendChatMessage(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        chat: u32,
    ) -> u32 {
        dp::SendChatMessage(ctx, this, from, to, flags, chat)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_SetGroupConnectionSettings
    #[win32_derive::dllexport]
    pub fn SetGroupConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        group: u32,
        connection: u32,
    ) -> u32 {
        dp::SetGroupConnectionSettings(ctx, this, flags, group, connection)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_StartSession
    #[win32_derive::dllexport]
    pub fn StartSession(ctx: &mut Context, this: u32, flags: u32, group: u32) -> u32 {
        dp::StartSession(ctx, this, flags, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetGroupFlags
    #[win32_derive::dllexport]
    pub fn GetGroupFlags(ctx: &mut Context, this: u32, group: u32, flags: u32) -> u32 {
        dp::GetGroupFlags(ctx, this, group, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetGroupParent
    #[win32_derive::dllexport]
    pub fn GetGroupParent(ctx: &mut Context, this: u32, group: u32, parent: u32) -> u32 {
        dp::GetGroupParent(ctx, this, group, parent)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetPlayerAccount
    #[win32_derive::dllexport]
    pub fn GetPlayerAccount(
        ctx: &mut Context,
        this: u32,
        player: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAccount(ctx, this, player, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3AImpl_GetPlayerFlags
    #[win32_derive::dllexport]
    pub fn GetPlayerFlags(ctx: &mut Context, this: u32, player: u32, flags: u32) -> u32 {
        dp::GetPlayerFlags(ctx, this, player, flags)
    }
}

/// IDirectPlay3: its own vtable over the object's one state; every method is `dp`'s.
pub mod IDirectPlay3 {
    use super::*;

    com_methods!(
        "IDirectPlay3",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "AddPlayerToGroup",
            "Close",
            "CreateGroup",
            "CreatePlayer",
            "DeletePlayerFromGroup",
            "DestroyGroup",
            "DestroyPlayer",
            "EnumGroupPlayers",
            "EnumGroups",
            "EnumPlayers",
            "EnumSessions",
            "GetCaps",
            "GetGroupData",
            "GetGroupName",
            "GetMessageCount",
            "GetPlayerAddress",
            "GetPlayerCaps",
            "GetPlayerData",
            "GetPlayerName",
            "GetSessionDesc",
            "Initialize",
            "Open",
            "Receive",
            "Send",
            "SetGroupData",
            "SetGroupName",
            "SetPlayerData",
            "SetPlayerName",
            "SetSessionDesc",
            "AddGroupToGroup",
            "CreateGroupInGroup",
            "DeleteGroupFromGroup",
            "EnumConnections",
            "EnumGroupsInGroup",
            "GetGroupConnectionSettings",
            "InitializeConnection",
            "SecureOpen",
            "SendChatMessage",
            "SetGroupConnectionSettings",
            "StartSession",
            "GetGroupFlags",
            "GetGroupParent",
            "GetPlayerAccount",
            "GetPlayerFlags",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        dp::QueryInterface(ctx, this, riid, ppv)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        dp::AddRef(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        dp::Release(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_AddPlayerToGroup
    #[win32_derive::dllexport]
    pub fn AddPlayerToGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::AddPlayerToGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_Close
    #[win32_derive::dllexport]
    pub fn Close(ctx: &mut Context, this: u32) -> u32 {
        dp::Close(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_CreateGroup
    #[win32_derive::dllexport]
    pub fn CreateGroup(
        ctx: &mut Context,
        this: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroup(ctx, this, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_CreatePlayer
    #[win32_derive::dllexport]
    pub fn CreatePlayer(
        ctx: &mut Context,
        this: u32,
        lpidPlayer: u32,
        name: u32,
        event: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreatePlayer(ctx, this, lpidPlayer, name, event, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_DeletePlayerFromGroup
    #[win32_derive::dllexport]
    pub fn DeletePlayerFromGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::DeletePlayerFromGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_DestroyGroup
    #[win32_derive::dllexport]
    pub fn DestroyGroup(ctx: &mut Context, this: u32, group: u32) -> u32 {
        dp::DestroyGroup(ctx, this, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_DestroyPlayer
    #[win32_derive::dllexport]
    pub fn DestroyPlayer(ctx: &mut Context, this: u32, player: u32) -> u32 {
        dp::DestroyPlayer(ctx, this, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_EnumGroupPlayers
    #[win32_derive::dllexport]
    pub fn EnumGroupPlayers(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupPlayers(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_EnumGroups
    #[win32_derive::dllexport]
    pub fn EnumGroups(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroups(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_EnumPlayers
    #[win32_derive::dllexport]
    pub fn EnumPlayers(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumPlayers(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_EnumSessions
    #[win32_derive::dllexport]
    pub fn EnumSessions(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        timeout: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumSessions(ctx, this, sdesc, timeout, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetCaps
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, caps: u32, flags: u32) -> u32 {
        dp::GetCaps(ctx, this, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetGroupData
    #[win32_derive::dllexport]
    pub fn GetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetGroupName
    #[win32_derive::dllexport]
    pub fn GetGroupName(ctx: &mut Context, this: u32, group: u32, data: u32, size: u32) -> u32 {
        dp::GetGroupName(ctx, this, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetMessageCount
    #[win32_derive::dllexport]
    pub fn GetMessageCount(ctx: &mut Context, this: u32, player: u32, count: u32) -> u32 {
        dp::GetMessageCount(ctx, this, player, count)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetPlayerAddress
    #[win32_derive::dllexport]
    pub fn GetPlayerAddress(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAddress(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetPlayerCaps
    #[win32_derive::dllexport]
    pub fn GetPlayerCaps(ctx: &mut Context, this: u32, player: u32, caps: u32, flags: u32) -> u32 {
        dp::GetPlayerCaps(ctx, this, player, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetPlayerData
    #[win32_derive::dllexport]
    pub fn GetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetPlayerName
    #[win32_derive::dllexport]
    pub fn GetPlayerName(ctx: &mut Context, this: u32, player: u32, data: u32, size: u32) -> u32 {
        dp::GetPlayerName(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetSessionDesc
    #[win32_derive::dllexport]
    pub fn GetSessionDesc(ctx: &mut Context, this: u32, data: u32, size: u32) -> u32 {
        dp::GetSessionDesc(ctx, this, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_Initialize
    #[win32_derive::dllexport]
    pub fn Initialize(ctx: &mut Context, this: u32, guid: u32) -> u32 {
        dp::Initialize(ctx, this, guid)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_Open
    #[win32_derive::dllexport]
    pub fn Open(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::Open(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_Receive
    #[win32_derive::dllexport]
    pub fn Receive(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Receive(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_Send
    #[win32_derive::dllexport]
    pub fn Send(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Send(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_SetGroupData
    #[win32_derive::dllexport]
    pub fn SetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_SetGroupName
    #[win32_derive::dllexport]
    pub fn SetGroupName(ctx: &mut Context, this: u32, group: u32, name: u32, flags: u32) -> u32 {
        dp::SetGroupName(ctx, this, group, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_SetPlayerData
    #[win32_derive::dllexport]
    pub fn SetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_SetPlayerName
    #[win32_derive::dllexport]
    pub fn SetPlayerName(ctx: &mut Context, this: u32, player: u32, name: u32, flags: u32) -> u32 {
        dp::SetPlayerName(ctx, this, player, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_SetSessionDesc
    #[win32_derive::dllexport]
    pub fn SetSessionDesc(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::SetSessionDesc(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_AddGroupToGroup
    #[win32_derive::dllexport]
    pub fn AddGroupToGroup(ctx: &mut Context, this: u32, parent: u32, group: u32) -> u32 {
        dp::AddGroupToGroup(ctx, this, parent, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_CreateGroupInGroup
    #[win32_derive::dllexport]
    pub fn CreateGroupInGroup(
        ctx: &mut Context,
        this: u32,
        parent: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroupInGroup(ctx, this, parent, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_DeleteGroupFromGroup
    #[win32_derive::dllexport]
    pub fn DeleteGroupFromGroup(ctx: &mut Context, this: u32, parent: u32, group: u32) -> u32 {
        dp::DeleteGroupFromGroup(ctx, this, parent, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_EnumConnections
    #[win32_derive::dllexport]
    pub fn EnumConnections(
        ctx: &mut Context,
        this: u32,
        app: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumConnections(ctx, this, app, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_EnumGroupsInGroup
    #[win32_derive::dllexport]
    pub fn EnumGroupsInGroup(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupsInGroup(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetGroupConnectionSettings
    #[win32_derive::dllexport]
    pub fn GetGroupConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        group: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetGroupConnectionSettings(ctx, this, flags, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_InitializeConnection
    #[win32_derive::dllexport]
    pub fn InitializeConnection(ctx: &mut Context, this: u32, connection: u32, flags: u32) -> u32 {
        dp::InitializeConnection(ctx, this, connection, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_SecureOpen
    #[win32_derive::dllexport]
    pub fn SecureOpen(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        flags: u32,
        security: u32,
        credentials: u32,
    ) -> u32 {
        dp::SecureOpen(ctx, this, sdesc, flags, security, credentials)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_SendChatMessage
    #[win32_derive::dllexport]
    pub fn SendChatMessage(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        chat: u32,
    ) -> u32 {
        dp::SendChatMessage(ctx, this, from, to, flags, chat)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_SetGroupConnectionSettings
    #[win32_derive::dllexport]
    pub fn SetGroupConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        group: u32,
        connection: u32,
    ) -> u32 {
        dp::SetGroupConnectionSettings(ctx, this, flags, group, connection)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_StartSession
    #[win32_derive::dllexport]
    pub fn StartSession(ctx: &mut Context, this: u32, flags: u32, group: u32) -> u32 {
        dp::StartSession(ctx, this, flags, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetGroupFlags
    #[win32_derive::dllexport]
    pub fn GetGroupFlags(ctx: &mut Context, this: u32, group: u32, flags: u32) -> u32 {
        dp::GetGroupFlags(ctx, this, group, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetGroupParent
    #[win32_derive::dllexport]
    pub fn GetGroupParent(ctx: &mut Context, this: u32, group: u32, parent: u32) -> u32 {
        dp::GetGroupParent(ctx, this, group, parent)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetPlayerAccount
    #[win32_derive::dllexport]
    pub fn GetPlayerAccount(
        ctx: &mut Context,
        this: u32,
        player: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAccount(ctx, this, player, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay3Impl_GetPlayerFlags
    #[win32_derive::dllexport]
    pub fn GetPlayerFlags(ctx: &mut Context, this: u32, player: u32, flags: u32) -> u32 {
        dp::GetPlayerFlags(ctx, this, player, flags)
    }
}

/// IDirectPlay4A: its own vtable over the object's one state; every method is `dp`'s.
pub mod IDirectPlay4A {
    use super::*;

    com_methods!(
        "IDirectPlay4A",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "AddPlayerToGroup",
            "Close",
            "CreateGroup",
            "CreatePlayer",
            "DeletePlayerFromGroup",
            "DestroyGroup",
            "DestroyPlayer",
            "EnumGroupPlayers",
            "EnumGroups",
            "EnumPlayers",
            "EnumSessions",
            "GetCaps",
            "GetGroupData",
            "GetGroupName",
            "GetMessageCount",
            "GetPlayerAddress",
            "GetPlayerCaps",
            "GetPlayerData",
            "GetPlayerName",
            "GetSessionDesc",
            "Initialize",
            "Open",
            "Receive",
            "Send",
            "SetGroupData",
            "SetGroupName",
            "SetPlayerData",
            "SetPlayerName",
            "SetSessionDesc",
            "AddGroupToGroup",
            "CreateGroupInGroup",
            "DeleteGroupFromGroup",
            "EnumConnections",
            "EnumGroupsInGroup",
            "GetGroupConnectionSettings",
            "InitializeConnection",
            "SecureOpen",
            "SendChatMessage",
            "SetGroupConnectionSettings",
            "StartSession",
            "GetGroupFlags",
            "GetGroupParent",
            "GetPlayerAccount",
            "GetPlayerFlags",
            "GetGroupOwner",
            "SetGroupOwner",
            "SendEx",
            "GetMessageQueue",
            "CancelMessage",
            "CancelPriority",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        dp::QueryInterface(ctx, this, riid, ppv)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        dp::AddRef(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        dp::Release(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_AddPlayerToGroup
    #[win32_derive::dllexport]
    pub fn AddPlayerToGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::AddPlayerToGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_Close
    #[win32_derive::dllexport]
    pub fn Close(ctx: &mut Context, this: u32) -> u32 {
        dp::Close(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_CreateGroup
    #[win32_derive::dllexport]
    pub fn CreateGroup(
        ctx: &mut Context,
        this: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroup(ctx, this, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_CreatePlayer
    #[win32_derive::dllexport]
    pub fn CreatePlayer(
        ctx: &mut Context,
        this: u32,
        lpidPlayer: u32,
        name: u32,
        event: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreatePlayer(ctx, this, lpidPlayer, name, event, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_DeletePlayerFromGroup
    #[win32_derive::dllexport]
    pub fn DeletePlayerFromGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::DeletePlayerFromGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_DestroyGroup
    #[win32_derive::dllexport]
    pub fn DestroyGroup(ctx: &mut Context, this: u32, group: u32) -> u32 {
        dp::DestroyGroup(ctx, this, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_DestroyPlayer
    #[win32_derive::dllexport]
    pub fn DestroyPlayer(ctx: &mut Context, this: u32, player: u32) -> u32 {
        dp::DestroyPlayer(ctx, this, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_EnumGroupPlayers
    #[win32_derive::dllexport]
    pub fn EnumGroupPlayers(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupPlayers(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_EnumGroups
    #[win32_derive::dllexport]
    pub fn EnumGroups(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroups(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_EnumPlayers
    #[win32_derive::dllexport]
    pub fn EnumPlayers(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumPlayers(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_EnumSessions
    #[win32_derive::dllexport]
    pub fn EnumSessions(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        timeout: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumSessions(ctx, this, sdesc, timeout, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetCaps
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, caps: u32, flags: u32) -> u32 {
        dp::GetCaps(ctx, this, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetGroupData
    #[win32_derive::dllexport]
    pub fn GetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetGroupName
    #[win32_derive::dllexport]
    pub fn GetGroupName(ctx: &mut Context, this: u32, group: u32, data: u32, size: u32) -> u32 {
        dp::GetGroupName(ctx, this, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetMessageCount
    #[win32_derive::dllexport]
    pub fn GetMessageCount(ctx: &mut Context, this: u32, player: u32, count: u32) -> u32 {
        dp::GetMessageCount(ctx, this, player, count)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetPlayerAddress
    #[win32_derive::dllexport]
    pub fn GetPlayerAddress(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAddress(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetPlayerCaps
    #[win32_derive::dllexport]
    pub fn GetPlayerCaps(ctx: &mut Context, this: u32, player: u32, caps: u32, flags: u32) -> u32 {
        dp::GetPlayerCaps(ctx, this, player, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetPlayerData
    #[win32_derive::dllexport]
    pub fn GetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetPlayerName
    #[win32_derive::dllexport]
    pub fn GetPlayerName(ctx: &mut Context, this: u32, player: u32, data: u32, size: u32) -> u32 {
        dp::GetPlayerName(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetSessionDesc
    #[win32_derive::dllexport]
    pub fn GetSessionDesc(ctx: &mut Context, this: u32, data: u32, size: u32) -> u32 {
        dp::GetSessionDesc(ctx, this, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_Initialize
    #[win32_derive::dllexport]
    pub fn Initialize(ctx: &mut Context, this: u32, guid: u32) -> u32 {
        dp::Initialize(ctx, this, guid)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_Open
    #[win32_derive::dllexport]
    pub fn Open(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::Open(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_Receive
    #[win32_derive::dllexport]
    pub fn Receive(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Receive(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_Send
    #[win32_derive::dllexport]
    pub fn Send(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Send(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SetGroupData
    #[win32_derive::dllexport]
    pub fn SetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SetGroupName
    #[win32_derive::dllexport]
    pub fn SetGroupName(ctx: &mut Context, this: u32, group: u32, name: u32, flags: u32) -> u32 {
        dp::SetGroupName(ctx, this, group, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SetPlayerData
    #[win32_derive::dllexport]
    pub fn SetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SetPlayerName
    #[win32_derive::dllexport]
    pub fn SetPlayerName(ctx: &mut Context, this: u32, player: u32, name: u32, flags: u32) -> u32 {
        dp::SetPlayerName(ctx, this, player, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SetSessionDesc
    #[win32_derive::dllexport]
    pub fn SetSessionDesc(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::SetSessionDesc(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_AddGroupToGroup
    #[win32_derive::dllexport]
    pub fn AddGroupToGroup(ctx: &mut Context, this: u32, parent: u32, group: u32) -> u32 {
        dp::AddGroupToGroup(ctx, this, parent, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_CreateGroupInGroup
    #[win32_derive::dllexport]
    pub fn CreateGroupInGroup(
        ctx: &mut Context,
        this: u32,
        parent: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroupInGroup(ctx, this, parent, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_DeleteGroupFromGroup
    #[win32_derive::dllexport]
    pub fn DeleteGroupFromGroup(ctx: &mut Context, this: u32, parent: u32, group: u32) -> u32 {
        dp::DeleteGroupFromGroup(ctx, this, parent, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_EnumConnections
    #[win32_derive::dllexport]
    pub fn EnumConnections(
        ctx: &mut Context,
        this: u32,
        app: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumConnections(ctx, this, app, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_EnumGroupsInGroup
    #[win32_derive::dllexport]
    pub fn EnumGroupsInGroup(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupsInGroup(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetGroupConnectionSettings
    #[win32_derive::dllexport]
    pub fn GetGroupConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        group: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetGroupConnectionSettings(ctx, this, flags, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_InitializeConnection
    #[win32_derive::dllexport]
    pub fn InitializeConnection(ctx: &mut Context, this: u32, connection: u32, flags: u32) -> u32 {
        dp::InitializeConnection(ctx, this, connection, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SecureOpen
    #[win32_derive::dllexport]
    pub fn SecureOpen(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        flags: u32,
        security: u32,
        credentials: u32,
    ) -> u32 {
        dp::SecureOpen(ctx, this, sdesc, flags, security, credentials)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SendChatMessage
    #[win32_derive::dllexport]
    pub fn SendChatMessage(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        chat: u32,
    ) -> u32 {
        dp::SendChatMessage(ctx, this, from, to, flags, chat)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SetGroupConnectionSettings
    #[win32_derive::dllexport]
    pub fn SetGroupConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        group: u32,
        connection: u32,
    ) -> u32 {
        dp::SetGroupConnectionSettings(ctx, this, flags, group, connection)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_StartSession
    #[win32_derive::dllexport]
    pub fn StartSession(ctx: &mut Context, this: u32, flags: u32, group: u32) -> u32 {
        dp::StartSession(ctx, this, flags, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetGroupFlags
    #[win32_derive::dllexport]
    pub fn GetGroupFlags(ctx: &mut Context, this: u32, group: u32, flags: u32) -> u32 {
        dp::GetGroupFlags(ctx, this, group, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetGroupParent
    #[win32_derive::dllexport]
    pub fn GetGroupParent(ctx: &mut Context, this: u32, group: u32, parent: u32) -> u32 {
        dp::GetGroupParent(ctx, this, group, parent)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetPlayerAccount
    #[win32_derive::dllexport]
    pub fn GetPlayerAccount(
        ctx: &mut Context,
        this: u32,
        player: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAccount(ctx, this, player, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetPlayerFlags
    #[win32_derive::dllexport]
    pub fn GetPlayerFlags(ctx: &mut Context, this: u32, player: u32, flags: u32) -> u32 {
        dp::GetPlayerFlags(ctx, this, player, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetGroupOwner
    #[win32_derive::dllexport]
    pub fn GetGroupOwner(ctx: &mut Context, this: u32, group: u32, owner: u32) -> u32 {
        dp::GetGroupOwner(ctx, this, group, owner)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SetGroupOwner
    #[win32_derive::dllexport]
    pub fn SetGroupOwner(ctx: &mut Context, this: u32, group: u32, owner: u32) -> u32 {
        dp::SetGroupOwner(ctx, this, group, owner)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_SendEx
    #[win32_derive::dllexport]
    pub fn SendEx(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
        priority: u32,
        timeout: u32,
        context: u32,
        msgid: u32,
    ) -> u32 {
        dp::SendEx(
            ctx, this, from, to, flags, data, size, priority, timeout, context, msgid,
        )
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_GetMessageQueue
    #[win32_derive::dllexport]
    pub fn GetMessageQueue(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        msgs: u32,
        bytes: u32,
    ) -> u32 {
        dp::GetMessageQueue(ctx, this, from, to, flags, msgs, bytes)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_CancelMessage
    #[win32_derive::dllexport]
    pub fn CancelMessage(ctx: &mut Context, this: u32, msgid: u32, flags: u32) -> u32 {
        dp::CancelMessage(ctx, this, msgid, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4AImpl_CancelPriority
    #[win32_derive::dllexport]
    pub fn CancelPriority(
        ctx: &mut Context,
        this: u32,
        minprio: u32,
        maxprio: u32,
        flags: u32,
    ) -> u32 {
        dp::CancelPriority(ctx, this, minprio, maxprio, flags)
    }
}

/// IDirectPlay4: its own vtable over the object's one state; every method is `dp`'s.
pub mod IDirectPlay4 {
    use super::*;

    com_methods!(
        "IDirectPlay4",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "AddPlayerToGroup",
            "Close",
            "CreateGroup",
            "CreatePlayer",
            "DeletePlayerFromGroup",
            "DestroyGroup",
            "DestroyPlayer",
            "EnumGroupPlayers",
            "EnumGroups",
            "EnumPlayers",
            "EnumSessions",
            "GetCaps",
            "GetGroupData",
            "GetGroupName",
            "GetMessageCount",
            "GetPlayerAddress",
            "GetPlayerCaps",
            "GetPlayerData",
            "GetPlayerName",
            "GetSessionDesc",
            "Initialize",
            "Open",
            "Receive",
            "Send",
            "SetGroupData",
            "SetGroupName",
            "SetPlayerData",
            "SetPlayerName",
            "SetSessionDesc",
            "AddGroupToGroup",
            "CreateGroupInGroup",
            "DeleteGroupFromGroup",
            "EnumConnections",
            "EnumGroupsInGroup",
            "GetGroupConnectionSettings",
            "InitializeConnection",
            "SecureOpen",
            "SendChatMessage",
            "SetGroupConnectionSettings",
            "StartSession",
            "GetGroupFlags",
            "GetGroupParent",
            "GetPlayerAccount",
            "GetPlayerFlags",
            "GetGroupOwner",
            "SetGroupOwner",
            "SendEx",
            "GetMessageQueue",
            "CancelMessage",
            "CancelPriority",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        dp::QueryInterface(ctx, this, riid, ppv)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        dp::AddRef(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        dp::Release(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_AddPlayerToGroup
    #[win32_derive::dllexport]
    pub fn AddPlayerToGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::AddPlayerToGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Close
    #[win32_derive::dllexport]
    pub fn Close(ctx: &mut Context, this: u32) -> u32 {
        dp::Close(ctx, this)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CreateGroup
    #[win32_derive::dllexport]
    pub fn CreateGroup(
        ctx: &mut Context,
        this: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroup(ctx, this, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CreatePlayer
    #[win32_derive::dllexport]
    pub fn CreatePlayer(
        ctx: &mut Context,
        this: u32,
        lpidPlayer: u32,
        name: u32,
        event: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreatePlayer(ctx, this, lpidPlayer, name, event, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_DeletePlayerFromGroup
    #[win32_derive::dllexport]
    pub fn DeletePlayerFromGroup(ctx: &mut Context, this: u32, group: u32, player: u32) -> u32 {
        dp::DeletePlayerFromGroup(ctx, this, group, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_DestroyGroup
    #[win32_derive::dllexport]
    pub fn DestroyGroup(ctx: &mut Context, this: u32, group: u32) -> u32 {
        dp::DestroyGroup(ctx, this, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_DestroyPlayer
    #[win32_derive::dllexport]
    pub fn DestroyPlayer(ctx: &mut Context, this: u32, player: u32) -> u32 {
        dp::DestroyPlayer(ctx, this, player)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumGroupPlayers
    #[win32_derive::dllexport]
    pub fn EnumGroupPlayers(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupPlayers(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumGroups
    #[win32_derive::dllexport]
    pub fn EnumGroups(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroups(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumPlayers
    #[win32_derive::dllexport]
    pub fn EnumPlayers(
        ctx: &mut Context,
        this: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumPlayers(ctx, this, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumSessions
    #[win32_derive::dllexport]
    pub fn EnumSessions(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        timeout: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumSessions(ctx, this, sdesc, timeout, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetCaps
    #[win32_derive::dllexport]
    pub fn GetCaps(ctx: &mut Context, this: u32, caps: u32, flags: u32) -> u32 {
        dp::GetCaps(ctx, this, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupData
    #[win32_derive::dllexport]
    pub fn GetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupName
    #[win32_derive::dllexport]
    pub fn GetGroupName(ctx: &mut Context, this: u32, group: u32, data: u32, size: u32) -> u32 {
        dp::GetGroupName(ctx, this, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetMessageCount
    #[win32_derive::dllexport]
    pub fn GetMessageCount(ctx: &mut Context, this: u32, player: u32, count: u32) -> u32 {
        dp::GetMessageCount(ctx, this, player, count)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerAddress
    #[win32_derive::dllexport]
    pub fn GetPlayerAddress(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAddress(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerCaps
    #[win32_derive::dllexport]
    pub fn GetPlayerCaps(ctx: &mut Context, this: u32, player: u32, caps: u32, flags: u32) -> u32 {
        dp::GetPlayerCaps(ctx, this, player, caps, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerData
    #[win32_derive::dllexport]
    pub fn GetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::GetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerName
    #[win32_derive::dllexport]
    pub fn GetPlayerName(ctx: &mut Context, this: u32, player: u32, data: u32, size: u32) -> u32 {
        dp::GetPlayerName(ctx, this, player, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetSessionDesc
    #[win32_derive::dllexport]
    pub fn GetSessionDesc(ctx: &mut Context, this: u32, data: u32, size: u32) -> u32 {
        dp::GetSessionDesc(ctx, this, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Initialize
    #[win32_derive::dllexport]
    pub fn Initialize(ctx: &mut Context, this: u32, guid: u32) -> u32 {
        dp::Initialize(ctx, this, guid)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Open
    #[win32_derive::dllexport]
    pub fn Open(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::Open(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Receive
    #[win32_derive::dllexport]
    pub fn Receive(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Receive(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_Send
    #[win32_derive::dllexport]
    pub fn Send(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::Send(ctx, this, from, to, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetGroupData
    #[win32_derive::dllexport]
    pub fn SetGroupData(
        ctx: &mut Context,
        this: u32,
        group: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetGroupData(ctx, this, group, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetGroupName
    #[win32_derive::dllexport]
    pub fn SetGroupName(ctx: &mut Context, this: u32, group: u32, name: u32, flags: u32) -> u32 {
        dp::SetGroupName(ctx, this, group, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetPlayerData
    #[win32_derive::dllexport]
    pub fn SetPlayerData(
        ctx: &mut Context,
        this: u32,
        player: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::SetPlayerData(ctx, this, player, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetPlayerName
    #[win32_derive::dllexport]
    pub fn SetPlayerName(ctx: &mut Context, this: u32, player: u32, name: u32, flags: u32) -> u32 {
        dp::SetPlayerName(ctx, this, player, name, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetSessionDesc
    #[win32_derive::dllexport]
    pub fn SetSessionDesc(ctx: &mut Context, this: u32, sdesc: u32, flags: u32) -> u32 {
        dp::SetSessionDesc(ctx, this, sdesc, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_AddGroupToGroup
    #[win32_derive::dllexport]
    pub fn AddGroupToGroup(ctx: &mut Context, this: u32, parent: u32, group: u32) -> u32 {
        dp::AddGroupToGroup(ctx, this, parent, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CreateGroupInGroup
    #[win32_derive::dllexport]
    pub fn CreateGroupInGroup(
        ctx: &mut Context,
        this: u32,
        parent: u32,
        lpidGroup: u32,
        name: u32,
        data: u32,
        size: u32,
        flags: u32,
    ) -> u32 {
        dp::CreateGroupInGroup(ctx, this, parent, lpidGroup, name, data, size, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_DeleteGroupFromGroup
    #[win32_derive::dllexport]
    pub fn DeleteGroupFromGroup(ctx: &mut Context, this: u32, parent: u32, group: u32) -> u32 {
        dp::DeleteGroupFromGroup(ctx, this, parent, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumConnections
    #[win32_derive::dllexport]
    pub fn EnumConnections(
        ctx: &mut Context,
        this: u32,
        app: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumConnections(ctx, this, app, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_EnumGroupsInGroup
    #[win32_derive::dllexport]
    pub fn EnumGroupsInGroup(
        ctx: &mut Context,
        this: u32,
        group: u32,
        instance: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dp::EnumGroupsInGroup(ctx, this, group, instance, cb, context, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupConnectionSettings
    #[win32_derive::dllexport]
    pub fn GetGroupConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        group: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetGroupConnectionSettings(ctx, this, flags, group, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_InitializeConnection
    #[win32_derive::dllexport]
    pub fn InitializeConnection(ctx: &mut Context, this: u32, connection: u32, flags: u32) -> u32 {
        dp::InitializeConnection(ctx, this, connection, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SecureOpen
    #[win32_derive::dllexport]
    pub fn SecureOpen(
        ctx: &mut Context,
        this: u32,
        sdesc: u32,
        flags: u32,
        security: u32,
        credentials: u32,
    ) -> u32 {
        dp::SecureOpen(ctx, this, sdesc, flags, security, credentials)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SendChatMessage
    #[win32_derive::dllexport]
    pub fn SendChatMessage(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        chat: u32,
    ) -> u32 {
        dp::SendChatMessage(ctx, this, from, to, flags, chat)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetGroupConnectionSettings
    #[win32_derive::dllexport]
    pub fn SetGroupConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        group: u32,
        connection: u32,
    ) -> u32 {
        dp::SetGroupConnectionSettings(ctx, this, flags, group, connection)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_StartSession
    #[win32_derive::dllexport]
    pub fn StartSession(ctx: &mut Context, this: u32, flags: u32, group: u32) -> u32 {
        dp::StartSession(ctx, this, flags, group)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupFlags
    #[win32_derive::dllexport]
    pub fn GetGroupFlags(ctx: &mut Context, this: u32, group: u32, flags: u32) -> u32 {
        dp::GetGroupFlags(ctx, this, group, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupParent
    #[win32_derive::dllexport]
    pub fn GetGroupParent(ctx: &mut Context, this: u32, group: u32, parent: u32) -> u32 {
        dp::GetGroupParent(ctx, this, group, parent)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerAccount
    #[win32_derive::dllexport]
    pub fn GetPlayerAccount(
        ctx: &mut Context,
        this: u32,
        player: u32,
        flags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dp::GetPlayerAccount(ctx, this, player, flags, data, size)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetPlayerFlags
    #[win32_derive::dllexport]
    pub fn GetPlayerFlags(ctx: &mut Context, this: u32, player: u32, flags: u32) -> u32 {
        dp::GetPlayerFlags(ctx, this, player, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetGroupOwner
    #[win32_derive::dllexport]
    pub fn GetGroupOwner(ctx: &mut Context, this: u32, group: u32, owner: u32) -> u32 {
        dp::GetGroupOwner(ctx, this, group, owner)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SetGroupOwner
    #[win32_derive::dllexport]
    pub fn SetGroupOwner(ctx: &mut Context, this: u32, group: u32, owner: u32) -> u32 {
        dp::SetGroupOwner(ctx, this, group, owner)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_SendEx
    #[win32_derive::dllexport]
    pub fn SendEx(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        data: u32,
        size: u32,
        priority: u32,
        timeout: u32,
        context: u32,
        msgid: u32,
    ) -> u32 {
        dp::SendEx(
            ctx, this, from, to, flags, data, size, priority, timeout, context, msgid,
        )
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_GetMessageQueue
    #[win32_derive::dllexport]
    pub fn GetMessageQueue(
        ctx: &mut Context,
        this: u32,
        from: u32,
        to: u32,
        flags: u32,
        msgs: u32,
        bytes: u32,
    ) -> u32 {
        dp::GetMessageQueue(ctx, this, from, to, flags, msgs, bytes)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CancelMessage
    #[win32_derive::dllexport]
    pub fn CancelMessage(ctx: &mut Context, this: u32, msgid: u32, flags: u32) -> u32 {
        dp::CancelMessage(ctx, this, msgid, flags)
    }

    // Wine: dlls/dplayx/dplay.c IDirectPlay4Impl_CancelPriority
    #[win32_derive::dllexport]
    pub fn CancelPriority(
        ctx: &mut Context,
        this: u32,
        minprio: u32,
        maxprio: u32,
        flags: u32,
    ) -> u32 {
        dp::CancelPriority(ctx, this, minprio, maxprio, flags)
    }
}

/// IDirectPlayLobby3: Wine's vtable for every Unicode lobby interface (IDirectPlayLobby, 2, 3).
pub mod IDirectPlayLobby3 {
    use super::*;

    com_methods!(
        "IDirectPlayLobby3",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Connect",
            "CreateAddress",
            "EnumAddress",
            "EnumAddressTypes",
            "EnumLocalApplications",
            "GetConnectionSettings",
            "ReceiveLobbyMessage",
            "RunApplication",
            "SendLobbyMessage",
            "SetConnectionSettings",
            "SetLobbyMessageEvent",
            "CreateCompoundAddress",
            "ConnectEx",
            "RegisterApplication",
            "UnregisterApplication",
            "WaitForConnectionSettings",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        dpl::QueryInterface(ctx, this, riid, ppv)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        dpl::AddRef(ctx, this)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        dpl::Release(ctx, this)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_Connect
    #[win32_derive::dllexport]
    pub fn Connect(ctx: &mut Context, this: u32, flags: u32, lplpDP: u32, unk: u32) -> u32 {
        dpl::Connect(ctx, this, flags, lplpDP, unk, false)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_CreateAddress
    #[win32_derive::dllexport]
    pub fn CreateAddress(
        ctx: &mut Context,
        this: u32,
        guidSP: u32,
        guidDataType: u32,
        data: u32,
        size: u32,
        address: u32,
        address_size: u32,
    ) -> u32 {
        dpl::CreateAddress(
            ctx,
            this,
            guidSP,
            guidDataType,
            data,
            size,
            address,
            address_size,
            false,
        )
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_EnumAddress
    #[win32_derive::dllexport]
    pub fn EnumAddress(
        ctx: &mut Context,
        this: u32,
        cb: u32,
        address: u32,
        size: u32,
        context: u32,
    ) -> u32 {
        dpl::EnumAddress(ctx, this, cb, address, size, context)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_EnumAddressTypes
    #[win32_derive::dllexport]
    pub fn EnumAddressTypes(
        ctx: &mut Context,
        this: u32,
        cb: u32,
        guidSP: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dpl::EnumAddressTypes(ctx, this, cb, guidSP, context, flags)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_EnumLocalApplications
    #[win32_derive::dllexport]
    pub fn EnumLocalApplications(
        ctx: &mut Context,
        this: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dpl::EnumLocalApplications(ctx, this, cb, context, flags, false)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_GetConnectionSettings
    #[win32_derive::dllexport]
    pub fn GetConnectionSettings(
        ctx: &mut Context,
        this: u32,
        appid: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dpl::GetConnectionSettings(ctx, this, appid, data, size, false)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_ReceiveLobbyMessage
    #[win32_derive::dllexport]
    pub fn ReceiveLobbyMessage(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        msgflags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dpl::ReceiveLobbyMessage(ctx, this, flags, appid, msgflags, data, size)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_RunApplication
    #[win32_derive::dllexport]
    pub fn RunApplication(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        conn: u32,
        event: u32,
    ) -> u32 {
        dpl::RunApplication(ctx, this, flags, appid, conn, event, false)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_SendLobbyMessage
    #[win32_derive::dllexport]
    pub fn SendLobbyMessage(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dpl::SendLobbyMessage(ctx, this, flags, appid, data, size)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_SetConnectionSettings
    #[win32_derive::dllexport]
    pub fn SetConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        conn: u32,
    ) -> u32 {
        dpl::SetConnectionSettings(ctx, this, flags, appid, conn, false)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_SetLobbyMessageEvent
    #[win32_derive::dllexport]
    pub fn SetLobbyMessageEvent(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        event: u32,
    ) -> u32 {
        dpl::SetLobbyMessageEvent(ctx, this, flags, appid, event)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_CreateCompoundAddress
    #[win32_derive::dllexport]
    pub fn CreateCompoundAddress(
        ctx: &mut Context,
        this: u32,
        elements: u32,
        count: u32,
        address: u32,
        address_size: u32,
    ) -> u32 {
        dpl::CreateCompoundAddress(ctx, this, elements, count, address, address_size, false)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_ConnectEx
    #[win32_derive::dllexport]
    pub fn ConnectEx(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        riid: u32,
        lplpDP: u32,
        unk: u32,
    ) -> u32 {
        dpl::ConnectEx(ctx, this, flags, riid, lplpDP, unk)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_RegisterApplication
    #[win32_derive::dllexport]
    pub fn RegisterApplication(ctx: &mut Context, this: u32, flags: u32, desc: u32) -> u32 {
        dpl::RegisterApplication(ctx, this, flags, desc)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_UnregisterApplication
    #[win32_derive::dllexport]
    pub fn UnregisterApplication(ctx: &mut Context, this: u32, flags: u32, guid: u32) -> u32 {
        dpl::UnregisterApplication(ctx, this, flags, guid)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3Impl_WaitForConnectionSettings
    #[win32_derive::dllexport]
    pub fn WaitForConnectionSettings(ctx: &mut Context, this: u32, flags: u32) -> u32 {
        dpl::WaitForConnectionSettings(ctx, this, flags)
    }
}

/// IDirectPlayLobby3A: Wine's vtable for every ANSI lobby interface (IDirectPlayLobbyA, 2A, 3A).
pub mod IDirectPlayLobby3A {
    use super::*;

    com_methods!(
        "IDirectPlayLobby3A",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Connect",
            "CreateAddress",
            "EnumAddress",
            "EnumAddressTypes",
            "EnumLocalApplications",
            "GetConnectionSettings",
            "ReceiveLobbyMessage",
            "RunApplication",
            "SendLobbyMessage",
            "SetConnectionSettings",
            "SetLobbyMessageEvent",
            "CreateCompoundAddress",
            "ConnectEx",
            "RegisterApplication",
            "UnregisterApplication",
            "WaitForConnectionSettings",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// A new object; REGDB_E_CLASSNOTREG (faked) when the layout didn't opt in to "dynamic
    /// dplayx" (com::try_new_object, issue 302).
    pub fn new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
        dpl::QueryInterface(ctx, this, riid, ppv)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        dpl::AddRef(ctx, this)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        dpl::Release(ctx, this)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_Connect
    #[win32_derive::dllexport]
    pub fn Connect(ctx: &mut Context, this: u32, flags: u32, lplpDP: u32, unk: u32) -> u32 {
        dpl::Connect(ctx, this, flags, lplpDP, unk, true)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_CreateAddress
    #[win32_derive::dllexport]
    pub fn CreateAddress(
        ctx: &mut Context,
        this: u32,
        guidSP: u32,
        guidDataType: u32,
        data: u32,
        size: u32,
        address: u32,
        address_size: u32,
    ) -> u32 {
        dpl::CreateAddress(
            ctx,
            this,
            guidSP,
            guidDataType,
            data,
            size,
            address,
            address_size,
            true,
        )
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_EnumAddress
    #[win32_derive::dllexport]
    pub fn EnumAddress(
        ctx: &mut Context,
        this: u32,
        cb: u32,
        address: u32,
        size: u32,
        context: u32,
    ) -> u32 {
        dpl::EnumAddress(ctx, this, cb, address, size, context)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_EnumAddressTypes
    #[win32_derive::dllexport]
    pub fn EnumAddressTypes(
        ctx: &mut Context,
        this: u32,
        cb: u32,
        guidSP: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dpl::EnumAddressTypes(ctx, this, cb, guidSP, context, flags)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_EnumLocalApplications
    #[win32_derive::dllexport]
    pub fn EnumLocalApplications(
        ctx: &mut Context,
        this: u32,
        cb: u32,
        context: u32,
        flags: u32,
    ) -> u32 {
        dpl::EnumLocalApplications(ctx, this, cb, context, flags, true)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_GetConnectionSettings
    #[win32_derive::dllexport]
    pub fn GetConnectionSettings(
        ctx: &mut Context,
        this: u32,
        appid: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dpl::GetConnectionSettings(ctx, this, appid, data, size, true)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_ReceiveLobbyMessage
    #[win32_derive::dllexport]
    pub fn ReceiveLobbyMessage(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        msgflags: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dpl::ReceiveLobbyMessage(ctx, this, flags, appid, msgflags, data, size)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_RunApplication
    #[win32_derive::dllexport]
    pub fn RunApplication(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        conn: u32,
        event: u32,
    ) -> u32 {
        dpl::RunApplication(ctx, this, flags, appid, conn, event, true)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_SendLobbyMessage
    #[win32_derive::dllexport]
    pub fn SendLobbyMessage(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        data: u32,
        size: u32,
    ) -> u32 {
        dpl::SendLobbyMessage(ctx, this, flags, appid, data, size)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_SetConnectionSettings
    #[win32_derive::dllexport]
    pub fn SetConnectionSettings(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        conn: u32,
    ) -> u32 {
        dpl::SetConnectionSettings(ctx, this, flags, appid, conn, true)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_SetLobbyMessageEvent
    #[win32_derive::dllexport]
    pub fn SetLobbyMessageEvent(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        appid: u32,
        event: u32,
    ) -> u32 {
        dpl::SetLobbyMessageEvent(ctx, this, flags, appid, event)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_CreateCompoundAddress
    #[win32_derive::dllexport]
    pub fn CreateCompoundAddress(
        ctx: &mut Context,
        this: u32,
        elements: u32,
        count: u32,
        address: u32,
        address_size: u32,
    ) -> u32 {
        dpl::CreateCompoundAddress(ctx, this, elements, count, address, address_size, true)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_ConnectEx
    #[win32_derive::dllexport]
    pub fn ConnectEx(
        ctx: &mut Context,
        this: u32,
        flags: u32,
        riid: u32,
        lplpDP: u32,
        unk: u32,
    ) -> u32 {
        dpl::ConnectEx(ctx, this, flags, riid, lplpDP, unk)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_RegisterApplication
    #[win32_derive::dllexport]
    pub fn RegisterApplication(ctx: &mut Context, this: u32, flags: u32, desc: u32) -> u32 {
        dpl::RegisterApplication(ctx, this, flags, desc)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_UnregisterApplication
    #[win32_derive::dllexport]
    pub fn UnregisterApplication(ctx: &mut Context, this: u32, flags: u32, guid: u32) -> u32 {
        dpl::UnregisterApplication(ctx, this, flags, guid)
    }

    // Wine: dlls/dplayx/dplobby.c IDirectPlayLobby3AImpl_WaitForConnectionSettings
    #[win32_derive::dllexport]
    pub fn WaitForConnectionSettings(ctx: &mut Context, this: u32, flags: u32) -> u32 {
        dpl::WaitForConnectionSettings(ctx, this, flags)
    }
}
// provenance-end

#[cfg(test)]
#[path = "dplayx_retro_tests.rs"]
mod retro_tests;

#[cfg(test)]
#[path = "tests_dplayx_group.rs"]
mod tests_group;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{CALLBACK_4, ON_CALLBACK, context, in_own_process};

    /// Scratch guest memory the checks pass as arguments.
    #[derive(Clone, Copy)]
    struct Mem {
        id: u32,
        sd: u32,
        bad_sd: u32,
        buf: u32,
        sz: u32,
        caps: u32,
        conn: u32,
    }

    const RIID: u32 = 0x2000;
    const CLSID: u32 = 0x2010;
    const OUT: u32 = 0x2020;
    const OUT2: u32 = 0x2024;
    const DPSPGUID_TCPIP: u128 = 0x36e95ee0_8577_11cf_960c_0080c7534e82;
    const OTHER_GUID: u128 = 0x12345678_1234_1234_1234_123456789abc;

    /// A thread context whose process heap makes objects, the DLL's methods registered (as a
    /// program's layout registers them), and callbacks that fail the test if called: with no
    /// provider and no registered application, no enumeration calls back.
    fn setup() -> (Context, Mem) {
        crate::register_hooks();
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        let mut addr = 0x100;
        // dplayx's entries of DYNAMIC_EXPORTS (win32/winapi_facade), in its order.
        let dynamic: [&[&str]; 10] = [
            crate::dplayx::IDirectPlay::EXPORTS,
            crate::dplayx::IDirectPlay2A::EXPORTS,
            crate::dplayx::IDirectPlay2::EXPORTS,
            crate::dplayx::IDirectPlay3A::EXPORTS,
            crate::dplayx::IDirectPlay3::EXPORTS,
            crate::dplayx::IDirectPlay4A::EXPORTS,
            crate::dplayx::IDirectPlay4::EXPORTS,
            crate::dplayx::IDirectPlayLobby3::EXPORTS,
            crate::dplayx::IDirectPlayLobby3A::EXPORTS,
            crate::dplayx::IClassFactory::EXPORTS,
        ];
        for names in dynamic {
            for name in names.iter() {
                crate::kernel32::register_export(DLL, name, addr);
                addr += 1;
            }
        }
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(|_, addr, args| {
                panic!("callback {addr:#x} called with {args:x?}")
            }))
        });
        let m = Mem {
            id: 0x2100,
            sd: 0x2200,
            bad_sd: 0x2300,
            buf: 0x2400,
            sz: 0x2500,
            caps: 0x2600,
            conn: 0x2700,
        };
        ctx.memory.write::<u32>(m.sd, SESSIONDESC2_SIZE);
        ctx.memory.write::<u32>(m.bad_sd, SESSIONDESC2_SIZE - 4);
        ctx.memory.write::<u32>(m.caps, 40);
        // A DirectPlay address naming TCP/IP (what EnumConnections would hand out).
        ctx.memory.write(m.conn, guid_bytes(DPAID_SERVICEPROVIDER));
        ctx.memory.write::<u32>(m.conn + 16, 16);
        ctx.memory.write(m.conn + 20, guid_bytes(DPSPGUID_TCPIP));
        (ctx, m)
    }

    fn iid(ctx: &mut Context, v: u128) -> u32 {
        ctx.memory.write(RIID, guid_bytes(v));
        RIID
    }

    fn clsid(ctx: &mut Context, v: u128) -> u32 {
        ctx.memory.write(CLSID, guid_bytes(v));
        CLSID
    }

    fn kind(p: u32) -> Option<Dp> {
        state(|s| s.play_of.get(&p).map(|o| o.1))
    }

    fn lobby_ansi(p: u32) -> Option<bool> {
        state(|s| s.lobby_of.get(&p).map(|o| o.1))
    }

    // provenance: wine-data dlls/dplayx/tests/dplayx.c test_COM (10395-10456), test_COM_dplobby (10458-10515), test_DirectPlayCreate (2358-2386) (LGPL-2.1-or-later)
    /// Wine's test_COM, test_COM_dplobby and test_DirectPlayCreate (dlls/dplayx/tests/dplayx.c),
    /// and the class objects: CoCreateInstance refuses aggregation and an interface of the
    /// other class; every DirectPlay interface shares one count, so releasing what
    /// QueryInterface handed out returns the object to 1 and the last Release to 0.
    /// DirectPlayCreate with GUID_NULL is DP_OK; with TCP/IP's GUID, where Wine's test expects
    /// DP_OK from the provider, DPERR_UNAVAILABLE (no provider), the object still handed out.
    #[test]
    fn com_objects() {
        in_own_process(concat!(module_path!(), "::com_objects"), || {
            let (mut ctx, _) = setup();
            let ctx = &mut ctx;
            // test_COM
            let c = clsid(ctx, CLSID_DIRECTPLAY);
            let r = iid(ctx, IID_IUNKNOWN);
            ctx.memory.write::<u32>(OUT, 0xdeadbeef);
            assert_eq!(
                crate::ole32::CoCreateInstance(ctx, c, 0xdeadbeef, 1, r, OUT),
                CLASS_E_NOAGGREGATION
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            let r = iid(ctx, IID_IDIRECTPLAYLOBBY);
            assert_eq!(
                crate::ole32::CoCreateInstance(ctx, c, 0, 1, r, OUT),
                E_NOINTERFACE
            );
            let r = iid(ctx, IID_IDIRECTPLAY4);
            assert_eq!(crate::ole32::CoCreateInstance(ctx, c, 0, 1, r, OUT), S_OK);
            let dp4 = ctx.memory.read::<u32>(OUT);
            assert_eq!(kind(dp4), Some(Dp::V4));
            for (v, k) in [
                (IID_IDIRECTPLAY2A, Dp::V2A),
                (IID_IDIRECTPLAY2, Dp::V2),
                (IID_IDIRECTPLAY3A, Dp::V3A),
                (IID_IDIRECTPLAY3, Dp::V3),
                (IID_IDIRECTPLAY4A, Dp::V4A),
                (IID_IDIRECTPLAY, Dp::V1),
            ] {
                let r = iid(ctx, v);
                assert_eq!(IDirectPlay4::QueryInterface(ctx, dp4, r, OUT), S_OK);
                let p = ctx.memory.read::<u32>(OUT);
                assert_eq!(kind(p), Some(k));
                assert_eq!(IDirectPlay4::Release(ctx, p), 1);
            }
            // IDirectPlay and IUnknown are one pointer.
            let r = iid(ctx, IID_IUNKNOWN);
            assert_eq!(IDirectPlay4::QueryInterface(ctx, dp4, r, OUT), S_OK);
            let unk = ctx.memory.read::<u32>(OUT);
            assert_eq!(kind(unk), Some(Dp::V1));
            assert_eq!(IDirectPlay::Release(ctx, unk), 1);
            let r = iid(ctx, IID_IDIRECTPLAYLOBBY);
            assert_eq!(
                IDirectPlay4::QueryInterface(ctx, dp4, r, OUT),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(IDirectPlay4::Release(ctx, dp4), 0);

            // test_COM_dplobby
            let c = clsid(ctx, CLSID_DIRECTPLAYLOBBY);
            let r = iid(ctx, IID_IUNKNOWN);
            assert_eq!(
                crate::ole32::CoCreateInstance(ctx, c, 0xdeadbeef, 1, r, OUT),
                CLASS_E_NOAGGREGATION
            );
            let r = iid(ctx, IID_IDIRECTPLAY);
            assert_eq!(
                crate::ole32::CoCreateInstance(ctx, c, 0, 1, r, OUT),
                E_NOINTERFACE
            );
            let r = iid(ctx, IID_IDIRECTPLAYLOBBY);
            assert_eq!(crate::ole32::CoCreateInstance(ctx, c, 0, 1, r, OUT), S_OK);
            let dpl = ctx.memory.read::<u32>(OUT);
            assert_eq!(lobby_ansi(dpl), Some(false));
            for (v, ansi) in [
                (IID_IDIRECTPLAYLOBBYA, true),
                (IID_IDIRECTPLAYLOBBY2, false),
                (IID_IDIRECTPLAYLOBBY2A, true),
                (IID_IDIRECTPLAYLOBBY3, false),
                (IID_IDIRECTPLAYLOBBY3A, true),
                (IID_IUNKNOWN, false),
            ] {
                let r = iid(ctx, v);
                assert_eq!(IDirectPlayLobby3::QueryInterface(ctx, dpl, r, OUT), S_OK);
                let p = ctx.memory.read::<u32>(OUT);
                assert_eq!(lobby_ansi(p), Some(ansi));
                assert_eq!(IDirectPlayLobby3::Release(ctx, p), 1);
            }
            assert_eq!(IDirectPlayLobby3::Release(ctx, dpl), 0);

            // test_DirectPlayCreate
            let null = iid(ctx, GUID_NULL);
            let tcp = clsid(ctx, DPSPGUID_TCPIP);
            assert_eq!(DirectPlayCreate(ctx, 0, 0, 0), DPERR_INVALIDPARAMS);
            assert_eq!(DirectPlayCreate(ctx, null, 0, 0), DPERR_INVALIDPARAMS);
            assert_eq!(DirectPlayCreate(ctx, tcp, 0, 0), DPERR_INVALIDPARAMS);
            assert_eq!(DirectPlayCreate(ctx, 0, OUT, 0), DPERR_INVALIDPARAMS);
            assert_eq!(DirectPlayCreate(ctx, null, OUT, 1), CLASS_E_NOAGGREGATION);
            assert_eq!(DirectPlayCreate(ctx, null, OUT, 0), DP_OK);
            let dp = ctx.memory.read::<u32>(OUT);
            assert_eq!(kind(dp), Some(Dp::V1));
            assert_eq!(IDirectPlay::Release(ctx, dp), 0);
            ctx.memory.write::<u32>(OUT, 0);
            assert_eq!(DirectPlayCreate(ctx, tcp, OUT, 0), DPERR_UNAVAILABLE);
            assert_eq!(kind(ctx.memory.read::<u32>(OUT)), Some(Dp::V1));
            assert_eq!(ordinal1(ctx, null, OUT, 0), DP_OK);
            assert_eq!(ordinal1(ctx, tcp, OUT, 0), DPERR_UNAVAILABLE);

            // DirectPlayLobbyCreateA/W
            assert_eq!(DirectPlayLobbyCreateA(ctx, 0, OUT, 0, 0, 0), DP_OK);
            assert_eq!(lobby_ansi(ctx.memory.read::<u32>(OUT)), Some(true));
            assert_eq!(DirectPlayLobbyCreateW(ctx, 0, OUT, 0, 0, 0), DP_OK);
            assert_eq!(lobby_ansi(ctx.memory.read::<u32>(OUT)), Some(false));
            assert_eq!(ordinal4(ctx, 0, OUT, 0, 0, 0), DP_OK);
            assert_eq!(lobby_ansi(ctx.memory.read::<u32>(OUT)), Some(true));
            assert_eq!(ordinal5(ctx, 0, OUT, 0, 0, 0), DP_OK);
            assert_eq!(lobby_ansi(ctx.memory.read::<u32>(OUT)), Some(false));
            for (g, unk, d, n, want) in [
                (tcp, 0, 0, 0, DPERR_INVALIDPARAMS),
                (0, 0, OUT2, 0, DPERR_INVALIDPARAMS),
                (0, 0, 0, 4, DPERR_INVALIDPARAMS),
                (0, 1, 0, 0, CLASS_E_NOAGGREGATION),
            ] {
                ctx.memory.write::<u32>(OUT, 0xdeadbeef);
                assert_eq!(DirectPlayLobbyCreateA(ctx, g, OUT, unk, d, n), want);
                assert_eq!(ctx.memory.read::<u32>(OUT), 0);
                ctx.memory.write::<u32>(OUT, 0xdeadbeef);
                assert_eq!(DirectPlayLobbyCreateW(ctx, g, OUT, unk, d, n), want);
                assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            }
            assert_eq!(
                DirectPlayLobbyCreateA(ctx, 0, 0, 0, 0, 0),
                DPERR_INVALIDPARAMS
            );

            // DllGetClassObject and the class objects (dpclassfactory.c).
            let r = iid(ctx, IID_ICLASSFACTORY);
            let c = clsid(ctx, OTHER_GUID);
            assert_eq!(DllGetClassObject(ctx, c, r, OUT), CLASS_E_CLASSNOTAVAILABLE);
            let c = clsid(ctx, CLSID_DIRECTPLAY);
            assert_eq!(DllGetClassObject(ctx, c, r, OUT), S_OK);
            let cf = ctx.memory.read::<u32>(OUT);
            assert_eq!(DllGetClassObject(ctx, c, r, OUT), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), cf, "one class object");
            let r = iid(ctx, IID_IDIRECTPLAY);
            assert_eq!(DllGetClassObject(ctx, c, r, OUT), E_NOINTERFACE);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(IClassFactory::AddRef(ctx, cf), 2);
            assert_eq!(IClassFactory::Release(ctx, cf), 1);
            let r = iid(ctx, IID_IUNKNOWN);
            assert_eq!(IClassFactory::QueryInterface(ctx, cf, r, OUT), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), cf);
            let r = iid(ctx, IID_IDIRECTPLAY3A);
            assert_eq!(
                IClassFactory::QueryInterface(ctx, cf, r, OUT),
                E_NOINTERFACE
            );
            assert_eq!(IClassFactory::QueryInterface(ctx, cf, r, 0), E_INVALIDARG);
            assert_eq!(
                IClassFactory::CreateInstance(ctx, cf, 1, r, OUT),
                CLASS_E_NOAGGREGATION
            );
            assert_eq!(IClassFactory::CreateInstance(ctx, cf, 0, r, OUT), S_OK);
            assert_eq!(kind(ctx.memory.read::<u32>(OUT)), Some(Dp::V3A));
            assert_eq!(IClassFactory::LockServer(ctx, cf, 1), S_OK);
            let c = clsid(ctx, CLSID_DIRECTPLAYLOBBY);
            let r = iid(ctx, IID_ICLASSFACTORY);
            assert_eq!(DllGetClassObject(ctx, c, r, OUT), S_OK);
            let lf = ctx.memory.read::<u32>(OUT);
            assert_ne!(lf, cf);
            let r = iid(ctx, IID_IDIRECTPLAYLOBBY2A);
            assert_eq!(IClassFactory::CreateInstance(ctx, lf, 0, r, OUT), S_OK);
            assert_eq!(lobby_ansi(ctx.memory.read::<u32>(OUT)), Some(true));
            let r = iid(ctx, IID_IDIRECTPLAY4);
            assert_eq!(
                IClassFactory::CreateInstance(ctx, lf, 0, r, OUT),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        });
    }

    /// A layout that didn't opt in to "dynamic dplayx" (the methods have no addresses): every way
    /// in refuses, faked, instead of new_object's panic (issue 302): DirectPlayCreate as Wine's
    /// failed dplay_create (DPERR_UNAVAILABLE), the lobby and CoCreateInstance REGDB_E_CLASSNOTREG.
    #[test]
    fn without_layout_opt_in() {
        in_own_process(concat!(module_path!(), "::without_layout_opt_in"), || {
            crate::register_hooks();
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            let null = iid(ctx, GUID_NULL);
            ctx.memory.write::<u32>(OUT, 0xdead);
            assert_eq!(DirectPlayCreate(ctx, null, OUT, 0), DPERR_UNAVAILABLE);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0xdead);
            assert_eq!(
                DirectPlayLobbyCreateA(ctx, 0, OUT, 0, 0, 0),
                crate::com::REGDB_E_CLASSNOTREG
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            let c = clsid(ctx, CLSID_DIRECTPLAY);
            let r = iid(ctx, IID_ICLASSFACTORY);
            ctx.memory.write::<u32>(OUT, 0xdead);
            assert_eq!(
                DllGetClassObject(ctx, c, r, OUT),
                crate::com::REGDB_E_CLASSNOTREG
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            let r = iid(ctx, IID_IDIRECTPLAY4A);
            assert_eq!(
                crate::ole32::CoCreateInstance(ctx, c, 0, 1, r, OUT),
                crate::com::REGDB_E_CLASSNOTREG
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        });
    }

    // provenance-begin: wine-informed dlls/dplayx/dplay.c IDirectPlay4Impl_* prologues (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Every method of every DirectPlay interface: IDirectPlay's are Wine's E_NOTIMPL stubs, the
    /// others answer as Wine's do with no provider (check_dplay_methods). Each interface's
    /// QueryInterface, AddRef and Release work on the one shared count.
    #[test]
    fn dplay_methods_without_provider() {
        in_own_process(
            concat!(module_path!(), "::dplay_methods_without_provider"),
            || {
                let (mut ctx, m) = setup();
                let ctx = &mut ctx;
                let dp4 = dplay_create(ctx, IID_IDIRECTPLAY4).unwrap();
                let mut ifaces = vec![];
                for v in [
                    IID_IDIRECTPLAY,
                    IID_IDIRECTPLAY2,
                    IID_IDIRECTPLAY2A,
                    IID_IDIRECTPLAY3,
                    IID_IDIRECTPLAY3A,
                    IID_IDIRECTPLAY4A,
                ] {
                    let r = iid(ctx, v);
                    assert_eq!(IDirectPlay4::QueryInterface(ctx, dp4, r, OUT), S_OK);
                    let p = ctx.memory.read::<u32>(OUT);
                    ifaces.push((kind(p).unwrap(), p));
                }
                ifaces.push((Dp::V4, dp4));
                // 1 + the six QueryInterfaces.
                let r = iid(ctx, IID_IDIRECTPLAY4);
                let p = |k| ifaces.iter().find(|i| i.0 == k).unwrap().1;
                assert_eq!(IDirectPlay::QueryInterface(ctx, p(Dp::V1), r, OUT), S_OK);
                assert_eq!(ctx.memory.read::<u32>(OUT), dp4);
                assert_eq!(IDirectPlay::AddRef(ctx, p(Dp::V1)), 9);
                assert_eq!(IDirectPlay2::QueryInterface(ctx, p(Dp::V2), r, OUT), S_OK);
                assert_eq!(IDirectPlay2::AddRef(ctx, p(Dp::V2)), 11);
                assert_eq!(IDirectPlay2A::QueryInterface(ctx, p(Dp::V2A), r, OUT), S_OK);
                assert_eq!(IDirectPlay2A::AddRef(ctx, p(Dp::V2A)), 13);
                assert_eq!(IDirectPlay3::QueryInterface(ctx, p(Dp::V3), r, OUT), S_OK);
                assert_eq!(IDirectPlay3::AddRef(ctx, p(Dp::V3)), 15);
                assert_eq!(IDirectPlay3A::QueryInterface(ctx, p(Dp::V3A), r, OUT), S_OK);
                assert_eq!(IDirectPlay3A::AddRef(ctx, p(Dp::V3A)), 17);
                assert_eq!(IDirectPlay4A::QueryInterface(ctx, p(Dp::V4A), r, OUT), S_OK);
                assert_eq!(IDirectPlay4A::AddRef(ctx, p(Dp::V4A)), 19);
                assert_eq!(IDirectPlay4::AddRef(ctx, dp4), 20);
                assert_eq!(IDirectPlay4::QueryInterface(ctx, dp4, r, 0), E_INVALIDARG);
                let r = iid(ctx, IID_ICLASSFACTORY);
                assert_eq!(
                    IDirectPlay3::QueryInterface(ctx, p(Dp::V3), r, OUT),
                    E_NOINTERFACE
                );
                assert_eq!(IDirectPlay::Release(ctx, p(Dp::V1)), 19);
                assert_eq!(IDirectPlay2::Release(ctx, p(Dp::V2)), 18);
                assert_eq!(IDirectPlay2A::Release(ctx, p(Dp::V2A)), 17);
                assert_eq!(IDirectPlay3::Release(ctx, p(Dp::V3)), 16);
                assert_eq!(IDirectPlay3A::Release(ctx, p(Dp::V3A)), 15);
                assert_eq!(IDirectPlay4A::Release(ctx, p(Dp::V4A)), 14);
                assert_eq!(IDirectPlay4::Release(ctx, dp4), 13);

                check_dplay_methods(ctx, &ifaces, &m);

                // IDirectPlay (version 1): Wine's E_NOTIMPL stubs.
                let p1 = p(Dp::V1);
                let Mem {
                    sd, buf, sz, caps, ..
                } = m;
                for (what, got) in [
                    (
                        "AddPlayerToGroup",
                        IDirectPlay::AddPlayerToGroup(ctx, p1, 1, 2),
                    ),
                    ("Close", IDirectPlay::Close(ctx, p1)),
                    (
                        "CreatePlayer",
                        IDirectPlay::CreatePlayer(ctx, p1, buf, 0, 0, 0),
                    ),
                    ("CreateGroup", IDirectPlay::CreateGroup(ctx, p1, buf, 0, 0)),
                    (
                        "DeletePlayerFromGroup",
                        IDirectPlay::DeletePlayerFromGroup(ctx, p1, 1, 2),
                    ),
                    ("DestroyPlayer", IDirectPlay::DestroyPlayer(ctx, p1, 1)),
                    ("DestroyGroup", IDirectPlay::DestroyGroup(ctx, p1, 1)),
                    (
                        "EnableNewPlayers",
                        IDirectPlay::EnableNewPlayers(ctx, p1, 1),
                    ),
                    (
                        "EnumGroupPlayers",
                        IDirectPlay::EnumGroupPlayers(ctx, p1, 1, CALLBACK_4, 0, 0),
                    ),
                    (
                        "EnumGroups",
                        IDirectPlay::EnumGroups(ctx, p1, 0, CALLBACK_4, 0, 0),
                    ),
                    (
                        "EnumPlayers",
                        IDirectPlay::EnumPlayers(ctx, p1, 0, CALLBACK_4, 0, 0),
                    ),
                    (
                        "EnumSessions",
                        IDirectPlay::EnumSessions(ctx, p1, sd, 0, CALLBACK_4, 0, 0),
                    ),
                    ("GetCaps", IDirectPlay::GetCaps(ctx, p1, caps)),
                    (
                        "GetMessageCount",
                        IDirectPlay::GetMessageCount(ctx, p1, 1, buf),
                    ),
                    (
                        "GetPlayerCaps",
                        IDirectPlay::GetPlayerCaps(ctx, p1, 1, caps),
                    ),
                    (
                        "GetPlayerName",
                        IDirectPlay::GetPlayerName(ctx, p1, 1, buf, sz, buf, sz),
                    ),
                    ("Initialize", IDirectPlay::Initialize(ctx, p1, 0)),
                    ("Open", IDirectPlay::Open(ctx, p1, sd)),
                    (
                        "Receive",
                        IDirectPlay::Receive(ctx, p1, buf, buf, 0, buf, sz),
                    ),
                    ("SaveSession", IDirectPlay::SaveSession(ctx, p1, 0)),
                    ("Send", IDirectPlay::Send(ctx, p1, 1, 2, 0, buf, 4)),
                    (
                        "SetPlayerName",
                        IDirectPlay::SetPlayerName(ctx, p1, 1, buf, buf),
                    ),
                ] {
                    assert_eq!(got, E_NOTIMPL, "IDirectPlay::{what}");
                }
            },
        );
    }

    // provenance: wine-data dlls/dplayx/tests/dplayx.c test_EnumConnections (2572-2673), test_EnumerateProviders (2424-) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Wine's test_EnumerateProviders and test_EnumConnections with no provider registered:
    /// DP_OK and no callback (setup's callback fails the test if called); a NULL callback
    /// DPERR_INVALIDPARAMS; flags naming neither kind of connection DPERR_INVALIDFLAGS.
    #[test]
    fn enumerations_find_no_providers() {
        in_own_process(
            concat!(module_path!(), "::enumerations_find_no_providers"),
            || {
                let (mut ctx, _) = setup();
                let ctx = &mut ctx;
                let fs: [fn(&mut Context, u32, u32) -> u32; 6] = [
                    DirectPlayEnumerateA,
                    DirectPlayEnumerateW,
                    DirectPlayEnumerate,
                    ordinal2,
                    ordinal3,
                    ordinal9,
                ];
                for f in fs {
                    assert_eq!(f(ctx, CALLBACK_4, 0), DP_OK);
                    assert_eq!(f(ctx, 0, 0), DPERR_INVALIDPARAMS);
                }
                let dp = dplay_create(ctx, IID_IDIRECTPLAY4A).unwrap();
                for flags in [0, DPCONNECTION_DIRECTPLAY, DPCONNECTION_DIRECTPLAYLOBBY, 3] {
                    assert_eq!(
                        IDirectPlay4A::EnumConnections(ctx, dp, 0, CALLBACK_4, 0, flags),
                        DP_OK
                    );
                }
                assert_eq!(
                    IDirectPlay4A::EnumConnections(ctx, dp, 0, CALLBACK_4, 0, !3),
                    DPERR_INVALIDFLAGS
                );
                assert_eq!(
                    IDirectPlay4A::EnumConnections(ctx, dp, 0, 0, 0, 0),
                    DPERR_INVALIDPARAMS
                );
            },
        );
    }

    /// Every method of IDirectPlay2 to IDirectPlay4A, through each interface: without a provider
    /// Wine's object never leaves NO_PROVIDER, so each answers what Wine's prologue does (see `dp`).
    fn check_dplay_methods(ctx: &mut Context, ifaces: &[(Dp, u32)], m: &Mem) {
        let Mem {
            id,
            sd,
            bad_sd,
            buf,
            sz,
            caps,
            conn,
        } = *m;
        for &(k, p) in ifaces {
            let check = |what: &str, got: u32, want: u32| {
                assert_eq!(got, want, "{k:?}::{what}: {got:#x}, expected {want:#x}");
            };
            ctx.memory.write::<u32>(sz, 64);
            match k {
                Dp::V2 => {
                    check(
                        "AddPlayerToGroup(1, 2)",
                        IDirectPlay2::AddPlayerToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check("Close()", IDirectPlay2::Close(ctx, p), DP_OK);
                    check(
                        "CreateGroup(id, 0, 0, 0, 0)",
                        IDirectPlay2::CreateGroup(ctx, p, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay2::CreateGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "CreateGroup(0, 0, 0, 0, 0)",
                        IDirectPlay2::CreateGroup(ctx, p, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreatePlayer(id, 0, 0, 0, 0, 0)",
                        IDirectPlay2::CreatePlayer(ctx, p, id, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "DeletePlayerFromGroup(0, 2)",
                        IDirectPlay2::DeletePlayerFromGroup(ctx, p, 0, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DeletePlayerFromGroup(1, 2)",
                        IDirectPlay2::DeletePlayerFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyGroup(1)",
                        IDirectPlay2::DestroyGroup(ctx, p, 1),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyPlayer(1)",
                        IDirectPlay2::DestroyPlayer(ctx, p, 1),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroupPlayers(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay2::EnumGroupPlayers(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroups(0, CALLBACK_4, 0, 0)",
                        IDirectPlay2::EnumGroups(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumPlayers(0, CALLBACK_4, 0, 0)",
                        IDirectPlay2::EnumPlayers(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumSessions(sd, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay2::EnumSessions(ctx, p, sd, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(caps, 0)",
                        IDirectPlay2::GetCaps(ctx, p, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(0, 0)",
                        IDirectPlay2::GetCaps(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetGroupData(1, buf, sz, 0)",
                        IDirectPlay2::GetGroupData(ctx, p, 1, buf, sz, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetGroupName(1, buf, sz)",
                        IDirectPlay2::GetGroupName(ctx, p, 1, buf, sz),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetMessageCount(1, buf)",
                        IDirectPlay2::GetMessageCount(ctx, p, 1, buf),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerAddress(1, buf, sz)",
                        IDirectPlay2::GetPlayerAddress(ctx, p, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerCaps(1, caps, 0)",
                        IDirectPlay2::GetPlayerCaps(ctx, p, 1, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerCaps(1, 0, 0)",
                        IDirectPlay2::GetPlayerCaps(ctx, p, 1, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetPlayerData(1, buf, sz, 0)",
                        IDirectPlay2::GetPlayerData(ctx, p, 1, buf, sz, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerName(1, buf, sz)",
                        IDirectPlay2::GetPlayerName(ctx, p, 1, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetSessionDesc(buf, sz)",
                        IDirectPlay2::GetSessionDesc(ctx, p, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Initialize(0)",
                        IDirectPlay2::Initialize(ctx, p, 0),
                        DPERR_ALREADYINITIALIZED,
                    );
                    check(
                        "Open(sd, 0)",
                        IDirectPlay2::Open(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Open(bad_sd, 0)",
                        IDirectPlay2::Open(ctx, p, bad_sd, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Open(0, 0)",
                        IDirectPlay2::Open(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Receive(buf, buf, 0, buf, sz)",
                        IDirectPlay2::Receive(ctx, p, buf, buf, 0, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Send(1, 2, 0, buf, 4)",
                        IDirectPlay2::Send(ctx, p, 1, 2, 0, buf, 4),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetGroupData(1, 0, 4, 0)",
                        IDirectPlay2::SetGroupData(ctx, p, 1, 0, 4, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SetGroupData(1, buf, 4, 0)",
                        IDirectPlay2::SetGroupData(ctx, p, 1, buf, 4, 0),
                        DPERR_INVALIDOBJECT,
                    );
                    check(
                        "SetGroupName(1, buf, 0)",
                        IDirectPlay2::SetGroupName(ctx, p, 1, buf, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "SetPlayerData(1, buf, 4, 0)",
                        IDirectPlay2::SetPlayerData(ctx, p, 1, buf, 4, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetPlayerName(1, buf, 0)",
                        IDirectPlay2::SetPlayerName(ctx, p, 1, buf, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetSessionDesc(sd, 0)",
                        IDirectPlay2::SetSessionDesc(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                }
                Dp::V2A => {
                    check(
                        "AddPlayerToGroup(1, 2)",
                        IDirectPlay2A::AddPlayerToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check("Close()", IDirectPlay2A::Close(ctx, p), DP_OK);
                    check(
                        "CreateGroup(id, 0, 0, 0, 0)",
                        IDirectPlay2A::CreateGroup(ctx, p, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay2A::CreateGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "CreateGroup(0, 0, 0, 0, 0)",
                        IDirectPlay2A::CreateGroup(ctx, p, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreatePlayer(id, 0, 0, 0, 0, 0)",
                        IDirectPlay2A::CreatePlayer(ctx, p, id, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "DeletePlayerFromGroup(0, 2)",
                        IDirectPlay2A::DeletePlayerFromGroup(ctx, p, 0, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DeletePlayerFromGroup(1, 2)",
                        IDirectPlay2A::DeletePlayerFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyGroup(1)",
                        IDirectPlay2A::DestroyGroup(ctx, p, 1),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyPlayer(1)",
                        IDirectPlay2A::DestroyPlayer(ctx, p, 1),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroupPlayers(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay2A::EnumGroupPlayers(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroups(0, CALLBACK_4, 0, 0)",
                        IDirectPlay2A::EnumGroups(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumPlayers(0, CALLBACK_4, 0, 0)",
                        IDirectPlay2A::EnumPlayers(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumSessions(sd, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay2A::EnumSessions(ctx, p, sd, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(caps, 0)",
                        IDirectPlay2A::GetCaps(ctx, p, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(0, 0)",
                        IDirectPlay2A::GetCaps(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetGroupData(1, buf, sz, 0)",
                        IDirectPlay2A::GetGroupData(ctx, p, 1, buf, sz, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetGroupName(1, buf, sz)",
                        IDirectPlay2A::GetGroupName(ctx, p, 1, buf, sz),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetMessageCount(1, buf)",
                        IDirectPlay2A::GetMessageCount(ctx, p, 1, buf),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerAddress(1, buf, sz)",
                        IDirectPlay2A::GetPlayerAddress(ctx, p, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerCaps(1, caps, 0)",
                        IDirectPlay2A::GetPlayerCaps(ctx, p, 1, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerCaps(1, 0, 0)",
                        IDirectPlay2A::GetPlayerCaps(ctx, p, 1, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetPlayerData(1, buf, sz, 0)",
                        IDirectPlay2A::GetPlayerData(ctx, p, 1, buf, sz, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerName(1, buf, sz)",
                        IDirectPlay2A::GetPlayerName(ctx, p, 1, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetSessionDesc(buf, sz)",
                        IDirectPlay2A::GetSessionDesc(ctx, p, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Initialize(0)",
                        IDirectPlay2A::Initialize(ctx, p, 0),
                        DPERR_ALREADYINITIALIZED,
                    );
                    check(
                        "Open(sd, 0)",
                        IDirectPlay2A::Open(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Open(bad_sd, 0)",
                        IDirectPlay2A::Open(ctx, p, bad_sd, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Open(0, 0)",
                        IDirectPlay2A::Open(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Receive(buf, buf, 0, buf, sz)",
                        IDirectPlay2A::Receive(ctx, p, buf, buf, 0, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Send(1, 2, 0, buf, 4)",
                        IDirectPlay2A::Send(ctx, p, 1, 2, 0, buf, 4),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetGroupData(1, 0, 4, 0)",
                        IDirectPlay2A::SetGroupData(ctx, p, 1, 0, 4, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SetGroupData(1, buf, 4, 0)",
                        IDirectPlay2A::SetGroupData(ctx, p, 1, buf, 4, 0),
                        DPERR_INVALIDOBJECT,
                    );
                    check(
                        "SetGroupName(1, buf, 0)",
                        IDirectPlay2A::SetGroupName(ctx, p, 1, buf, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "SetPlayerData(1, buf, 4, 0)",
                        IDirectPlay2A::SetPlayerData(ctx, p, 1, buf, 4, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetPlayerName(1, buf, 0)",
                        IDirectPlay2A::SetPlayerName(ctx, p, 1, buf, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetSessionDesc(sd, 0)",
                        IDirectPlay2A::SetSessionDesc(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                }
                Dp::V3 => {
                    check(
                        "AddPlayerToGroup(1, 2)",
                        IDirectPlay3::AddPlayerToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check("Close()", IDirectPlay3::Close(ctx, p), DP_OK);
                    check(
                        "CreateGroup(id, 0, 0, 0, 0)",
                        IDirectPlay3::CreateGroup(ctx, p, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay3::CreateGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "CreateGroup(0, 0, 0, 0, 0)",
                        IDirectPlay3::CreateGroup(ctx, p, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreatePlayer(id, 0, 0, 0, 0, 0)",
                        IDirectPlay3::CreatePlayer(ctx, p, id, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "DeletePlayerFromGroup(0, 2)",
                        IDirectPlay3::DeletePlayerFromGroup(ctx, p, 0, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DeletePlayerFromGroup(1, 2)",
                        IDirectPlay3::DeletePlayerFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyGroup(1)",
                        IDirectPlay3::DestroyGroup(ctx, p, 1),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyPlayer(1)",
                        IDirectPlay3::DestroyPlayer(ctx, p, 1),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroupPlayers(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay3::EnumGroupPlayers(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroups(0, CALLBACK_4, 0, 0)",
                        IDirectPlay3::EnumGroups(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumPlayers(0, CALLBACK_4, 0, 0)",
                        IDirectPlay3::EnumPlayers(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumSessions(sd, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay3::EnumSessions(ctx, p, sd, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(caps, 0)",
                        IDirectPlay3::GetCaps(ctx, p, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(0, 0)",
                        IDirectPlay3::GetCaps(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetGroupData(1, buf, sz, 0)",
                        IDirectPlay3::GetGroupData(ctx, p, 1, buf, sz, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetGroupName(1, buf, sz)",
                        IDirectPlay3::GetGroupName(ctx, p, 1, buf, sz),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetMessageCount(1, buf)",
                        IDirectPlay3::GetMessageCount(ctx, p, 1, buf),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerAddress(1, buf, sz)",
                        IDirectPlay3::GetPlayerAddress(ctx, p, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerCaps(1, caps, 0)",
                        IDirectPlay3::GetPlayerCaps(ctx, p, 1, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerCaps(1, 0, 0)",
                        IDirectPlay3::GetPlayerCaps(ctx, p, 1, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetPlayerData(1, buf, sz, 0)",
                        IDirectPlay3::GetPlayerData(ctx, p, 1, buf, sz, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerName(1, buf, sz)",
                        IDirectPlay3::GetPlayerName(ctx, p, 1, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetSessionDesc(buf, sz)",
                        IDirectPlay3::GetSessionDesc(ctx, p, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Initialize(0)",
                        IDirectPlay3::Initialize(ctx, p, 0),
                        DPERR_ALREADYINITIALIZED,
                    );
                    check(
                        "Open(sd, 0)",
                        IDirectPlay3::Open(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Open(bad_sd, 0)",
                        IDirectPlay3::Open(ctx, p, bad_sd, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Open(0, 0)",
                        IDirectPlay3::Open(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Receive(buf, buf, 0, buf, sz)",
                        IDirectPlay3::Receive(ctx, p, buf, buf, 0, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Send(1, 2, 0, buf, 4)",
                        IDirectPlay3::Send(ctx, p, 1, 2, 0, buf, 4),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetGroupData(1, 0, 4, 0)",
                        IDirectPlay3::SetGroupData(ctx, p, 1, 0, 4, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SetGroupData(1, buf, 4, 0)",
                        IDirectPlay3::SetGroupData(ctx, p, 1, buf, 4, 0),
                        DPERR_INVALIDOBJECT,
                    );
                    check(
                        "SetGroupName(1, buf, 0)",
                        IDirectPlay3::SetGroupName(ctx, p, 1, buf, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "SetPlayerData(1, buf, 4, 0)",
                        IDirectPlay3::SetPlayerData(ctx, p, 1, buf, 4, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetPlayerName(1, buf, 0)",
                        IDirectPlay3::SetPlayerName(ctx, p, 1, buf, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetSessionDesc(sd, 0)",
                        IDirectPlay3::SetSessionDesc(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "AddGroupToGroup(1, 2)",
                        IDirectPlay3::AddGroupToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreateGroupInGroup(1, id, 0, 0, 0, 0)",
                        IDirectPlay3::CreateGroupInGroup(ctx, p, 1, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay3::CreateGroupInGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "DeleteGroupFromGroup(1, 2)",
                        IDirectPlay3::DeleteGroupFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, 0)",
                        IDirectPlay3::EnumConnections(ctx, p, 0, CALLBACK_4, 0, 0),
                        DP_OK,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, 2)",
                        IDirectPlay3::EnumConnections(ctx, p, 0, CALLBACK_4, 0, 2),
                        DP_OK,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, !3)",
                        IDirectPlay3::EnumConnections(ctx, p, 0, CALLBACK_4, 0, !3),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "EnumConnections(0, 0, 0, 0)",
                        IDirectPlay3::EnumConnections(ctx, p, 0, 0, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "EnumGroupsInGroup(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay3::EnumGroupsInGroup(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetGroupConnectionSettings(0, 1, buf, sz)",
                        IDirectPlay3::GetGroupConnectionSettings(ctx, p, 0, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "InitializeConnection(conn, 0)",
                        IDirectPlay3::InitializeConnection(ctx, p, conn, 0),
                        DPERR_UNAVAILABLE,
                    );
                    check(
                        "InitializeConnection(0, 1)",
                        IDirectPlay3::InitializeConnection(ctx, p, 0, 1),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "InitializeConnection(conn, 1)",
                        IDirectPlay3::InitializeConnection(ctx, p, conn, 1),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "SecureOpen(sd, 0, 0, 0)",
                        IDirectPlay3::SecureOpen(ctx, p, sd, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SecureOpen(bad_sd, 0, 0, 0)",
                        IDirectPlay3::SecureOpen(ctx, p, bad_sd, 0, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SendChatMessage(1, 2, 0, buf)",
                        IDirectPlay3::SendChatMessage(ctx, p, 1, 2, 0, buf),
                        DP_OK,
                    );
                    check(
                        "SetGroupConnectionSettings(0, 1, buf)",
                        IDirectPlay3::SetGroupConnectionSettings(ctx, p, 0, 1, buf),
                        DP_OK,
                    );
                    check(
                        "StartSession(0, 1)",
                        IDirectPlay3::StartSession(ctx, p, 0, 1),
                        DP_OK,
                    );
                    check(
                        "GetGroupFlags(1, buf)",
                        IDirectPlay3::GetGroupFlags(ctx, p, 1, buf),
                        DP_OK,
                    );
                    check(
                        "GetGroupParent(1, buf)",
                        IDirectPlay3::GetGroupParent(ctx, p, 1, buf),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetPlayerAccount(1, 0, buf, sz)",
                        IDirectPlay3::GetPlayerAccount(ctx, p, 1, 0, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerFlags(1, buf)",
                        IDirectPlay3::GetPlayerFlags(ctx, p, 1, buf),
                        DP_OK,
                    );
                }
                Dp::V3A => {
                    check(
                        "AddPlayerToGroup(1, 2)",
                        IDirectPlay3A::AddPlayerToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check("Close()", IDirectPlay3A::Close(ctx, p), DP_OK);
                    check(
                        "CreateGroup(id, 0, 0, 0, 0)",
                        IDirectPlay3A::CreateGroup(ctx, p, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay3A::CreateGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "CreateGroup(0, 0, 0, 0, 0)",
                        IDirectPlay3A::CreateGroup(ctx, p, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreatePlayer(id, 0, 0, 0, 0, 0)",
                        IDirectPlay3A::CreatePlayer(ctx, p, id, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "DeletePlayerFromGroup(0, 2)",
                        IDirectPlay3A::DeletePlayerFromGroup(ctx, p, 0, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DeletePlayerFromGroup(1, 2)",
                        IDirectPlay3A::DeletePlayerFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyGroup(1)",
                        IDirectPlay3A::DestroyGroup(ctx, p, 1),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyPlayer(1)",
                        IDirectPlay3A::DestroyPlayer(ctx, p, 1),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroupPlayers(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay3A::EnumGroupPlayers(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroups(0, CALLBACK_4, 0, 0)",
                        IDirectPlay3A::EnumGroups(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumPlayers(0, CALLBACK_4, 0, 0)",
                        IDirectPlay3A::EnumPlayers(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumSessions(sd, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay3A::EnumSessions(ctx, p, sd, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(caps, 0)",
                        IDirectPlay3A::GetCaps(ctx, p, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(0, 0)",
                        IDirectPlay3A::GetCaps(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetGroupData(1, buf, sz, 0)",
                        IDirectPlay3A::GetGroupData(ctx, p, 1, buf, sz, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetGroupName(1, buf, sz)",
                        IDirectPlay3A::GetGroupName(ctx, p, 1, buf, sz),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetMessageCount(1, buf)",
                        IDirectPlay3A::GetMessageCount(ctx, p, 1, buf),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerAddress(1, buf, sz)",
                        IDirectPlay3A::GetPlayerAddress(ctx, p, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerCaps(1, caps, 0)",
                        IDirectPlay3A::GetPlayerCaps(ctx, p, 1, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerCaps(1, 0, 0)",
                        IDirectPlay3A::GetPlayerCaps(ctx, p, 1, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetPlayerData(1, buf, sz, 0)",
                        IDirectPlay3A::GetPlayerData(ctx, p, 1, buf, sz, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerName(1, buf, sz)",
                        IDirectPlay3A::GetPlayerName(ctx, p, 1, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetSessionDesc(buf, sz)",
                        IDirectPlay3A::GetSessionDesc(ctx, p, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Initialize(0)",
                        IDirectPlay3A::Initialize(ctx, p, 0),
                        DPERR_ALREADYINITIALIZED,
                    );
                    check(
                        "Open(sd, 0)",
                        IDirectPlay3A::Open(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Open(bad_sd, 0)",
                        IDirectPlay3A::Open(ctx, p, bad_sd, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Open(0, 0)",
                        IDirectPlay3A::Open(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Receive(buf, buf, 0, buf, sz)",
                        IDirectPlay3A::Receive(ctx, p, buf, buf, 0, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Send(1, 2, 0, buf, 4)",
                        IDirectPlay3A::Send(ctx, p, 1, 2, 0, buf, 4),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetGroupData(1, 0, 4, 0)",
                        IDirectPlay3A::SetGroupData(ctx, p, 1, 0, 4, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SetGroupData(1, buf, 4, 0)",
                        IDirectPlay3A::SetGroupData(ctx, p, 1, buf, 4, 0),
                        DPERR_INVALIDOBJECT,
                    );
                    check(
                        "SetGroupName(1, buf, 0)",
                        IDirectPlay3A::SetGroupName(ctx, p, 1, buf, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "SetPlayerData(1, buf, 4, 0)",
                        IDirectPlay3A::SetPlayerData(ctx, p, 1, buf, 4, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetPlayerName(1, buf, 0)",
                        IDirectPlay3A::SetPlayerName(ctx, p, 1, buf, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetSessionDesc(sd, 0)",
                        IDirectPlay3A::SetSessionDesc(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "AddGroupToGroup(1, 2)",
                        IDirectPlay3A::AddGroupToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreateGroupInGroup(1, id, 0, 0, 0, 0)",
                        IDirectPlay3A::CreateGroupInGroup(ctx, p, 1, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay3A::CreateGroupInGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "DeleteGroupFromGroup(1, 2)",
                        IDirectPlay3A::DeleteGroupFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, 0)",
                        IDirectPlay3A::EnumConnections(ctx, p, 0, CALLBACK_4, 0, 0),
                        DP_OK,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, 2)",
                        IDirectPlay3A::EnumConnections(ctx, p, 0, CALLBACK_4, 0, 2),
                        DP_OK,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, !3)",
                        IDirectPlay3A::EnumConnections(ctx, p, 0, CALLBACK_4, 0, !3),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "EnumConnections(0, 0, 0, 0)",
                        IDirectPlay3A::EnumConnections(ctx, p, 0, 0, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "EnumGroupsInGroup(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay3A::EnumGroupsInGroup(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetGroupConnectionSettings(0, 1, buf, sz)",
                        IDirectPlay3A::GetGroupConnectionSettings(ctx, p, 0, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "InitializeConnection(conn, 0)",
                        IDirectPlay3A::InitializeConnection(ctx, p, conn, 0),
                        DPERR_UNAVAILABLE,
                    );
                    check(
                        "InitializeConnection(0, 1)",
                        IDirectPlay3A::InitializeConnection(ctx, p, 0, 1),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "InitializeConnection(conn, 1)",
                        IDirectPlay3A::InitializeConnection(ctx, p, conn, 1),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "SecureOpen(sd, 0, 0, 0)",
                        IDirectPlay3A::SecureOpen(ctx, p, sd, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SecureOpen(bad_sd, 0, 0, 0)",
                        IDirectPlay3A::SecureOpen(ctx, p, bad_sd, 0, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SendChatMessage(1, 2, 0, buf)",
                        IDirectPlay3A::SendChatMessage(ctx, p, 1, 2, 0, buf),
                        DP_OK,
                    );
                    check(
                        "SetGroupConnectionSettings(0, 1, buf)",
                        IDirectPlay3A::SetGroupConnectionSettings(ctx, p, 0, 1, buf),
                        DP_OK,
                    );
                    check(
                        "StartSession(0, 1)",
                        IDirectPlay3A::StartSession(ctx, p, 0, 1),
                        DP_OK,
                    );
                    check(
                        "GetGroupFlags(1, buf)",
                        IDirectPlay3A::GetGroupFlags(ctx, p, 1, buf),
                        DP_OK,
                    );
                    check(
                        "GetGroupParent(1, buf)",
                        IDirectPlay3A::GetGroupParent(ctx, p, 1, buf),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetPlayerAccount(1, 0, buf, sz)",
                        IDirectPlay3A::GetPlayerAccount(ctx, p, 1, 0, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerFlags(1, buf)",
                        IDirectPlay3A::GetPlayerFlags(ctx, p, 1, buf),
                        DP_OK,
                    );
                }
                Dp::V4 => {
                    check(
                        "AddPlayerToGroup(1, 2)",
                        IDirectPlay4::AddPlayerToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check("Close()", IDirectPlay4::Close(ctx, p), DP_OK);
                    check(
                        "CreateGroup(id, 0, 0, 0, 0)",
                        IDirectPlay4::CreateGroup(ctx, p, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay4::CreateGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "CreateGroup(0, 0, 0, 0, 0)",
                        IDirectPlay4::CreateGroup(ctx, p, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreatePlayer(id, 0, 0, 0, 0, 0)",
                        IDirectPlay4::CreatePlayer(ctx, p, id, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "DeletePlayerFromGroup(0, 2)",
                        IDirectPlay4::DeletePlayerFromGroup(ctx, p, 0, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DeletePlayerFromGroup(1, 2)",
                        IDirectPlay4::DeletePlayerFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyGroup(1)",
                        IDirectPlay4::DestroyGroup(ctx, p, 1),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyPlayer(1)",
                        IDirectPlay4::DestroyPlayer(ctx, p, 1),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroupPlayers(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay4::EnumGroupPlayers(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroups(0, CALLBACK_4, 0, 0)",
                        IDirectPlay4::EnumGroups(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumPlayers(0, CALLBACK_4, 0, 0)",
                        IDirectPlay4::EnumPlayers(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumSessions(sd, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay4::EnumSessions(ctx, p, sd, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(caps, 0)",
                        IDirectPlay4::GetCaps(ctx, p, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(0, 0)",
                        IDirectPlay4::GetCaps(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetGroupData(1, buf, sz, 0)",
                        IDirectPlay4::GetGroupData(ctx, p, 1, buf, sz, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetGroupName(1, buf, sz)",
                        IDirectPlay4::GetGroupName(ctx, p, 1, buf, sz),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetMessageCount(1, buf)",
                        IDirectPlay4::GetMessageCount(ctx, p, 1, buf),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerAddress(1, buf, sz)",
                        IDirectPlay4::GetPlayerAddress(ctx, p, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerCaps(1, caps, 0)",
                        IDirectPlay4::GetPlayerCaps(ctx, p, 1, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerCaps(1, 0, 0)",
                        IDirectPlay4::GetPlayerCaps(ctx, p, 1, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetPlayerData(1, buf, sz, 0)",
                        IDirectPlay4::GetPlayerData(ctx, p, 1, buf, sz, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerName(1, buf, sz)",
                        IDirectPlay4::GetPlayerName(ctx, p, 1, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetSessionDesc(buf, sz)",
                        IDirectPlay4::GetSessionDesc(ctx, p, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Initialize(0)",
                        IDirectPlay4::Initialize(ctx, p, 0),
                        DPERR_ALREADYINITIALIZED,
                    );
                    check(
                        "Open(sd, 0)",
                        IDirectPlay4::Open(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Open(bad_sd, 0)",
                        IDirectPlay4::Open(ctx, p, bad_sd, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Open(0, 0)",
                        IDirectPlay4::Open(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Receive(buf, buf, 0, buf, sz)",
                        IDirectPlay4::Receive(ctx, p, buf, buf, 0, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Send(1, 2, 0, buf, 4)",
                        IDirectPlay4::Send(ctx, p, 1, 2, 0, buf, 4),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetGroupData(1, 0, 4, 0)",
                        IDirectPlay4::SetGroupData(ctx, p, 1, 0, 4, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SetGroupData(1, buf, 4, 0)",
                        IDirectPlay4::SetGroupData(ctx, p, 1, buf, 4, 0),
                        DPERR_INVALIDOBJECT,
                    );
                    check(
                        "SetGroupName(1, buf, 0)",
                        IDirectPlay4::SetGroupName(ctx, p, 1, buf, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "SetPlayerData(1, buf, 4, 0)",
                        IDirectPlay4::SetPlayerData(ctx, p, 1, buf, 4, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetPlayerName(1, buf, 0)",
                        IDirectPlay4::SetPlayerName(ctx, p, 1, buf, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetSessionDesc(sd, 0)",
                        IDirectPlay4::SetSessionDesc(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "AddGroupToGroup(1, 2)",
                        IDirectPlay4::AddGroupToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreateGroupInGroup(1, id, 0, 0, 0, 0)",
                        IDirectPlay4::CreateGroupInGroup(ctx, p, 1, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay4::CreateGroupInGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "DeleteGroupFromGroup(1, 2)",
                        IDirectPlay4::DeleteGroupFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, 0)",
                        IDirectPlay4::EnumConnections(ctx, p, 0, CALLBACK_4, 0, 0),
                        DP_OK,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, 2)",
                        IDirectPlay4::EnumConnections(ctx, p, 0, CALLBACK_4, 0, 2),
                        DP_OK,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, !3)",
                        IDirectPlay4::EnumConnections(ctx, p, 0, CALLBACK_4, 0, !3),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "EnumConnections(0, 0, 0, 0)",
                        IDirectPlay4::EnumConnections(ctx, p, 0, 0, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "EnumGroupsInGroup(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay4::EnumGroupsInGroup(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetGroupConnectionSettings(0, 1, buf, sz)",
                        IDirectPlay4::GetGroupConnectionSettings(ctx, p, 0, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "InitializeConnection(conn, 0)",
                        IDirectPlay4::InitializeConnection(ctx, p, conn, 0),
                        DPERR_UNAVAILABLE,
                    );
                    check(
                        "InitializeConnection(0, 1)",
                        IDirectPlay4::InitializeConnection(ctx, p, 0, 1),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "InitializeConnection(conn, 1)",
                        IDirectPlay4::InitializeConnection(ctx, p, conn, 1),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "SecureOpen(sd, 0, 0, 0)",
                        IDirectPlay4::SecureOpen(ctx, p, sd, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SecureOpen(bad_sd, 0, 0, 0)",
                        IDirectPlay4::SecureOpen(ctx, p, bad_sd, 0, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SendChatMessage(1, 2, 0, buf)",
                        IDirectPlay4::SendChatMessage(ctx, p, 1, 2, 0, buf),
                        DP_OK,
                    );
                    check(
                        "SetGroupConnectionSettings(0, 1, buf)",
                        IDirectPlay4::SetGroupConnectionSettings(ctx, p, 0, 1, buf),
                        DP_OK,
                    );
                    check(
                        "StartSession(0, 1)",
                        IDirectPlay4::StartSession(ctx, p, 0, 1),
                        DP_OK,
                    );
                    check(
                        "GetGroupFlags(1, buf)",
                        IDirectPlay4::GetGroupFlags(ctx, p, 1, buf),
                        DP_OK,
                    );
                    check(
                        "GetGroupParent(1, buf)",
                        IDirectPlay4::GetGroupParent(ctx, p, 1, buf),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetPlayerAccount(1, 0, buf, sz)",
                        IDirectPlay4::GetPlayerAccount(ctx, p, 1, 0, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerFlags(1, buf)",
                        IDirectPlay4::GetPlayerFlags(ctx, p, 1, buf),
                        DP_OK,
                    );
                    check(
                        "GetGroupOwner(1, buf)",
                        IDirectPlay4::GetGroupOwner(ctx, p, 1, buf),
                        DP_OK,
                    );
                    check(
                        "SetGroupOwner(1, 2)",
                        IDirectPlay4::SetGroupOwner(ctx, p, 1, 2),
                        DP_OK,
                    );
                    check(
                        "SendEx(1, 2, 0, buf, 4, 0, 0, 0, 0)",
                        IDirectPlay4::SendEx(ctx, p, 1, 2, 0, buf, 4, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetMessageQueue(0, 0, 9, buf, buf)",
                        IDirectPlay4::GetMessageQueue(ctx, p, 0, 0, 9, buf, buf),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CancelMessage(0, 0)",
                        IDirectPlay4::CancelMessage(ctx, p, 0, 0),
                        DP_OK,
                    );
                    check(
                        "CancelMessage(0, 1)",
                        IDirectPlay4::CancelMessage(ctx, p, 0, 1),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "CancelPriority(0, 0, 0)",
                        IDirectPlay4::CancelPriority(ctx, p, 0, 0, 0),
                        DP_OK,
                    );
                    check(
                        "CancelPriority(0, 0, 1)",
                        IDirectPlay4::CancelPriority(ctx, p, 0, 0, 1),
                        DPERR_INVALIDFLAGS,
                    );
                }
                Dp::V4A => {
                    check(
                        "AddPlayerToGroup(1, 2)",
                        IDirectPlay4A::AddPlayerToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check("Close()", IDirectPlay4A::Close(ctx, p), DP_OK);
                    check(
                        "CreateGroup(id, 0, 0, 0, 0)",
                        IDirectPlay4A::CreateGroup(ctx, p, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay4A::CreateGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "CreateGroup(0, 0, 0, 0, 0)",
                        IDirectPlay4A::CreateGroup(ctx, p, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreatePlayer(id, 0, 0, 0, 0, 0)",
                        IDirectPlay4A::CreatePlayer(ctx, p, id, 0, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "DeletePlayerFromGroup(0, 2)",
                        IDirectPlay4A::DeletePlayerFromGroup(ctx, p, 0, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DeletePlayerFromGroup(1, 2)",
                        IDirectPlay4A::DeletePlayerFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyGroup(1)",
                        IDirectPlay4A::DestroyGroup(ctx, p, 1),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "DestroyPlayer(1)",
                        IDirectPlay4A::DestroyPlayer(ctx, p, 1),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroupPlayers(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay4A::EnumGroupPlayers(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumGroups(0, CALLBACK_4, 0, 0)",
                        IDirectPlay4A::EnumGroups(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumPlayers(0, CALLBACK_4, 0, 0)",
                        IDirectPlay4A::EnumPlayers(ctx, p, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "EnumSessions(sd, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay4A::EnumSessions(ctx, p, sd, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(caps, 0)",
                        IDirectPlay4A::GetCaps(ctx, p, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetCaps(0, 0)",
                        IDirectPlay4A::GetCaps(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetGroupData(1, buf, sz, 0)",
                        IDirectPlay4A::GetGroupData(ctx, p, 1, buf, sz, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetGroupName(1, buf, sz)",
                        IDirectPlay4A::GetGroupName(ctx, p, 1, buf, sz),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetMessageCount(1, buf)",
                        IDirectPlay4A::GetMessageCount(ctx, p, 1, buf),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerAddress(1, buf, sz)",
                        IDirectPlay4A::GetPlayerAddress(ctx, p, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerCaps(1, caps, 0)",
                        IDirectPlay4A::GetPlayerCaps(ctx, p, 1, caps, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerCaps(1, 0, 0)",
                        IDirectPlay4A::GetPlayerCaps(ctx, p, 1, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "GetPlayerData(1, buf, sz, 0)",
                        IDirectPlay4A::GetPlayerData(ctx, p, 1, buf, sz, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetPlayerName(1, buf, sz)",
                        IDirectPlay4A::GetPlayerName(ctx, p, 1, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetSessionDesc(buf, sz)",
                        IDirectPlay4A::GetSessionDesc(ctx, p, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Initialize(0)",
                        IDirectPlay4A::Initialize(ctx, p, 0),
                        DPERR_ALREADYINITIALIZED,
                    );
                    check(
                        "Open(sd, 0)",
                        IDirectPlay4A::Open(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Open(bad_sd, 0)",
                        IDirectPlay4A::Open(ctx, p, bad_sd, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Open(0, 0)",
                        IDirectPlay4A::Open(ctx, p, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "Receive(buf, buf, 0, buf, sz)",
                        IDirectPlay4A::Receive(ctx, p, buf, buf, 0, buf, sz),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "Send(1, 2, 0, buf, 4)",
                        IDirectPlay4A::Send(ctx, p, 1, 2, 0, buf, 4),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetGroupData(1, 0, 4, 0)",
                        IDirectPlay4A::SetGroupData(ctx, p, 1, 0, 4, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SetGroupData(1, buf, 4, 0)",
                        IDirectPlay4A::SetGroupData(ctx, p, 1, buf, 4, 0),
                        DPERR_INVALIDOBJECT,
                    );
                    check(
                        "SetGroupName(1, buf, 0)",
                        IDirectPlay4A::SetGroupName(ctx, p, 1, buf, 0),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "SetPlayerData(1, buf, 4, 0)",
                        IDirectPlay4A::SetPlayerData(ctx, p, 1, buf, 4, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetPlayerName(1, buf, 0)",
                        IDirectPlay4A::SetPlayerName(ctx, p, 1, buf, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SetSessionDesc(sd, 0)",
                        IDirectPlay4A::SetSessionDesc(ctx, p, sd, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "AddGroupToGroup(1, 2)",
                        IDirectPlay4A::AddGroupToGroup(ctx, p, 1, 2),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CreateGroupInGroup(1, id, 0, 0, 0, 0)",
                        IDirectPlay4A::CreateGroupInGroup(ctx, p, 1, id, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    assert_eq!(
                        ctx.memory.read::<u32>(id),
                        DPID_UNKNOWN,
                        "IDirectPlay4A::CreateGroupInGroup writes DPID_UNKNOWN"
                    );
                    ctx.memory.write::<u32>(id, 0x1234);
                    check(
                        "DeleteGroupFromGroup(1, 2)",
                        IDirectPlay4A::DeleteGroupFromGroup(ctx, p, 1, 2),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, 0)",
                        IDirectPlay4A::EnumConnections(ctx, p, 0, CALLBACK_4, 0, 0),
                        DP_OK,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, 2)",
                        IDirectPlay4A::EnumConnections(ctx, p, 0, CALLBACK_4, 0, 2),
                        DP_OK,
                    );
                    check(
                        "EnumConnections(0, CALLBACK_4, 0, !3)",
                        IDirectPlay4A::EnumConnections(ctx, p, 0, CALLBACK_4, 0, !3),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "EnumConnections(0, 0, 0, 0)",
                        IDirectPlay4A::EnumConnections(ctx, p, 0, 0, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "EnumGroupsInGroup(0, 0, CALLBACK_4, 0, 0)",
                        IDirectPlay4A::EnumGroupsInGroup(ctx, p, 0, 0, CALLBACK_4, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetGroupConnectionSettings(0, 1, buf, sz)",
                        IDirectPlay4A::GetGroupConnectionSettings(ctx, p, 0, 1, buf, sz),
                        DP_OK,
                    );
                    check(
                        "InitializeConnection(conn, 0)",
                        IDirectPlay4A::InitializeConnection(ctx, p, conn, 0),
                        DPERR_UNAVAILABLE,
                    );
                    check(
                        "InitializeConnection(0, 1)",
                        IDirectPlay4A::InitializeConnection(ctx, p, 0, 1),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "InitializeConnection(conn, 1)",
                        IDirectPlay4A::InitializeConnection(ctx, p, conn, 1),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "SecureOpen(sd, 0, 0, 0)",
                        IDirectPlay4A::SecureOpen(ctx, p, sd, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "SecureOpen(bad_sd, 0, 0, 0)",
                        IDirectPlay4A::SecureOpen(ctx, p, bad_sd, 0, 0, 0),
                        DPERR_INVALIDPARAMS,
                    );
                    check(
                        "SendChatMessage(1, 2, 0, buf)",
                        IDirectPlay4A::SendChatMessage(ctx, p, 1, 2, 0, buf),
                        DP_OK,
                    );
                    check(
                        "SetGroupConnectionSettings(0, 1, buf)",
                        IDirectPlay4A::SetGroupConnectionSettings(ctx, p, 0, 1, buf),
                        DP_OK,
                    );
                    check(
                        "StartSession(0, 1)",
                        IDirectPlay4A::StartSession(ctx, p, 0, 1),
                        DP_OK,
                    );
                    check(
                        "GetGroupFlags(1, buf)",
                        IDirectPlay4A::GetGroupFlags(ctx, p, 1, buf),
                        DP_OK,
                    );
                    check(
                        "GetGroupParent(1, buf)",
                        IDirectPlay4A::GetGroupParent(ctx, p, 1, buf),
                        DPERR_INVALIDGROUP,
                    );
                    check(
                        "GetPlayerAccount(1, 0, buf, sz)",
                        IDirectPlay4A::GetPlayerAccount(ctx, p, 1, 0, buf, sz),
                        DP_OK,
                    );
                    check(
                        "GetPlayerFlags(1, buf)",
                        IDirectPlay4A::GetPlayerFlags(ctx, p, 1, buf),
                        DP_OK,
                    );
                    check(
                        "GetGroupOwner(1, buf)",
                        IDirectPlay4A::GetGroupOwner(ctx, p, 1, buf),
                        DP_OK,
                    );
                    check(
                        "SetGroupOwner(1, 2)",
                        IDirectPlay4A::SetGroupOwner(ctx, p, 1, 2),
                        DP_OK,
                    );
                    check(
                        "SendEx(1, 2, 0, buf, 4, 0, 0, 0, 0)",
                        IDirectPlay4A::SendEx(ctx, p, 1, 2, 0, buf, 4, 0, 0, 0, 0),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "GetMessageQueue(0, 0, 9, buf, buf)",
                        IDirectPlay4A::GetMessageQueue(ctx, p, 0, 0, 9, buf, buf),
                        DPERR_UNINITIALIZED,
                    );
                    check(
                        "CancelMessage(0, 0)",
                        IDirectPlay4A::CancelMessage(ctx, p, 0, 0),
                        DP_OK,
                    );
                    check(
                        "CancelMessage(0, 1)",
                        IDirectPlay4A::CancelMessage(ctx, p, 0, 1),
                        DPERR_INVALIDFLAGS,
                    );
                    check(
                        "CancelPriority(0, 0, 0)",
                        IDirectPlay4A::CancelPriority(ctx, p, 0, 0, 0),
                        DP_OK,
                    );
                    check(
                        "CancelPriority(0, 0, 1)",
                        IDirectPlay4A::CancelPriority(ctx, p, 0, 0, 1),
                        DPERR_INVALIDFLAGS,
                    );
                }
                Dp::V1 => {}
            }
        }
    }
    // provenance-end

    /// Record the callbacks' arguments (instead of failing the test) and answer `ret`.
    fn record_callbacks(ret: u32) -> std::rc::Rc<std::cell::RefCell<Vec<[u32; 4]>>> {
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let s = seen.clone();
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx, _, a| {
                s.borrow_mut().push([a[0], a[1], a[2], a[3]]);
                ctx.cpu.regs.eax = ret;
            }))
        });
        seen
    }

    /// Every method of both lobby interfaces, unlobbied: Connect and ConnectEx hand out a
    /// DirectPlay object and fail DPERR_NOTLOBBIED; EnumAddressTypes and (ANSI)
    /// EnumLocalApplications list nothing; RunApplication finds no application; Wine's stubs
    /// answer DPERR_OUTOFMEMORY or DP_OK. Wine's test_EnumAddresses: a compound address of
    /// TCP/IP's provider and an unknown GUID (skipped) is a total-size chunk and the provider's
    /// (Wine's todo_wine expects a third), which EnumAddress walks.
    #[test]
    fn lobby_methods_unlobbied() {
        in_own_process(concat!(module_path!(), "::lobby_methods_unlobbied"), || {
            let (mut ctx, m) = setup();
            let ctx = &mut ctx;
            let Mem { buf, sz, conn, .. } = m;
            let w = dplobby_create(ctx, IID_IDIRECTPLAYLOBBY3).unwrap();
            let a = dplobby_create(ctx, IID_IDIRECTPLAYLOBBY3A).unwrap();
            assert_eq!(lobby_ansi(w), Some(false));
            assert_eq!(lobby_ansi(a), Some(true));

            let r = iid(ctx, IID_IDIRECTPLAYLOBBY2A);
            assert_eq!(IDirectPlayLobby3::QueryInterface(ctx, w, r, OUT), S_OK);
            let wa = ctx.memory.read::<u32>(OUT);
            assert_eq!(lobby_ansi(wa), Some(true));
            assert_eq!(IDirectPlayLobby3A::Release(ctx, wa), 1);
            let r = iid(ctx, IID_IDIRECTPLAYLOBBY);
            assert_eq!(IDirectPlayLobby3A::QueryInterface(ctx, a, r, OUT), S_OK);
            assert_eq!(lobby_ansi(ctx.memory.read::<u32>(OUT)), Some(false));
            assert_eq!(IDirectPlayLobby3A::AddRef(ctx, a), 3);
            assert_eq!(IDirectPlayLobby3::AddRef(ctx, w), 2);
            assert_eq!(IDirectPlayLobby3::Release(ctx, w), 1);
            let r = iid(ctx, IID_IDIRECTPLAY);
            assert_eq!(
                IDirectPlayLobby3A::QueryInterface(ctx, a, r, OUT),
                E_NOINTERFACE
            );
            assert_eq!(
                IDirectPlayLobby3::QueryInterface(ctx, w, r, OUT),
                E_NOINTERFACE
            );
            assert_eq!(
                IDirectPlayLobby3::QueryInterface(ctx, w, r, 0),
                E_INVALIDARG
            );

            // Connect: IDirectPlay2 (2A through the ANSI interface), handed out, not lobbied.
            ctx.memory.write::<u32>(OUT, 0);
            assert_eq!(
                IDirectPlayLobby3::Connect(ctx, w, 0, OUT, 0),
                DPERR_NOTLOBBIED
            );
            assert_eq!(kind(ctx.memory.read::<u32>(OUT)), Some(Dp::V2));
            assert_eq!(
                IDirectPlayLobby3A::Connect(ctx, a, 0, OUT, 0),
                DPERR_NOTLOBBIED
            );
            assert_eq!(kind(ctx.memory.read::<u32>(OUT)), Some(Dp::V2A));
            assert_eq!(
                IDirectPlayLobby3A::Connect(ctx, a, 0, OUT, 1),
                DPERR_INVALIDPARAMS
            );
            let r = iid(ctx, IID_IDIRECTPLAY4A);
            assert_eq!(
                IDirectPlayLobby3A::ConnectEx(ctx, a, 0, r, OUT, 0),
                DPERR_NOTLOBBIED
            );
            assert_eq!(kind(ctx.memory.read::<u32>(OUT)), Some(Dp::V4A));
            assert_eq!(
                IDirectPlayLobby3::ConnectEx(ctx, w, 0, r, OUT, 0),
                DPERR_NOTLOBBIED
            );
            let r = iid(ctx, IID_IDIRECTPLAYLOBBY);
            assert_eq!(
                IDirectPlayLobby3::ConnectEx(ctx, w, 0, r, OUT, 0),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);

            // The stubs and the empty lists.
            assert_eq!(
                IDirectPlayLobby3::ReceiveLobbyMessage(ctx, w, 0, 0, buf, buf, sz),
                DPERR_OUTOFMEMORY
            );
            assert_eq!(
                IDirectPlayLobby3A::ReceiveLobbyMessage(ctx, a, 0, 0, buf, buf, sz),
                DPERR_OUTOFMEMORY
            );
            assert_eq!(
                IDirectPlayLobby3::SendLobbyMessage(ctx, w, 0, 0, buf, 4),
                DPERR_OUTOFMEMORY
            );
            assert_eq!(
                IDirectPlayLobby3A::SendLobbyMessage(ctx, a, 0, 0, buf, 4),
                DPERR_OUTOFMEMORY
            );
            assert_eq!(
                IDirectPlayLobby3::SetLobbyMessageEvent(ctx, w, 0, 0, 0),
                DPERR_OUTOFMEMORY
            );
            assert_eq!(
                IDirectPlayLobby3A::SetLobbyMessageEvent(ctx, a, 0, 0, 0),
                DPERR_OUTOFMEMORY
            );
            assert_eq!(
                IDirectPlayLobby3::RegisterApplication(ctx, w, 0, buf),
                DP_OK
            );
            assert_eq!(
                IDirectPlayLobby3A::RegisterApplication(ctx, a, 0, buf),
                DP_OK
            );
            assert_eq!(
                IDirectPlayLobby3::UnregisterApplication(ctx, w, 0, buf),
                DP_OK
            );
            assert_eq!(
                IDirectPlayLobby3A::UnregisterApplication(ctx, a, 0, buf),
                DP_OK
            );
            assert_eq!(
                IDirectPlayLobby3::EnumLocalApplications(ctx, w, CALLBACK_4, 0, 0),
                DPERR_OUTOFMEMORY
            );
            assert_eq!(
                IDirectPlayLobby3A::EnumLocalApplications(ctx, a, CALLBACK_4, 0, 0),
                DP_OK
            );
            assert_eq!(
                IDirectPlayLobby3A::EnumLocalApplications(ctx, a, CALLBACK_4, 0, 1),
                DPERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirectPlayLobby3A::EnumLocalApplications(ctx, a, 0, 0, 0),
                DPERR_INVALIDPARAMS
            );
            let tcp = clsid(ctx, DPSPGUID_TCPIP);
            for (p, f) in [
                (
                    w,
                    IDirectPlayLobby3::EnumAddressTypes
                        as fn(&mut Context, u32, u32, u32, u32, u32) -> u32,
                ),
                (a, IDirectPlayLobby3A::EnumAddressTypes),
            ] {
                assert_eq!(f(ctx, p, CALLBACK_4, tcp, 0, 0), DP_OK);
                assert_eq!(f(ctx, p, CALLBACK_4, tcp, 0, 1), DPERR_INVALIDPARAMS);
                assert_eq!(f(ctx, p, 0, tcp, 0, 0), DPERR_INVALIDPARAMS);
                assert_eq!(f(ctx, p, CALLBACK_4, 0, 0, 0), DPERR_INVALIDOBJECT);
            }
            // RunApplication: ANSI looks for the application (none); Unicode is Wine's stub.
            ctx.memory.write::<u32>(buf, 0);
            assert_eq!(
                IDirectPlayLobby3A::RunApplication(ctx, a, 0, buf, conn, 0),
                DPERR_UNKNOWNAPPLICATION
            );
            assert_eq!(
                IDirectPlayLobby3A::RunApplication(ctx, a, 1, buf, conn, 0),
                DPERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirectPlayLobby3::RunApplication(ctx, w, 0, buf, conn, 0),
                DPERR_OUTOFMEMORY
            );
            // Not lobbied.
            for (p, f) in [
                (
                    w,
                    IDirectPlayLobby3::GetConnectionSettings
                        as fn(&mut Context, u32, u32, u32, u32) -> u32,
                ),
                (a, IDirectPlayLobby3A::GetConnectionSettings),
            ] {
                ctx.memory.write::<u32>(sz, 0);
                assert_eq!(f(ctx, p, 0, 0, sz), DPERR_NOTLOBBIED);
                assert_eq!(ctx.memory.read::<u32>(sz), 0);
            }
            assert_eq!(
                IDirectPlayLobby3::WaitForConnectionSettings(ctx, w, 0),
                DP_OK
            );
            assert_eq!(
                IDirectPlayLobby3A::WaitForConnectionSettings(ctx, a, DPLWAIT_CANCEL),
                DP_OK
            );

            // provenance-begin: wine-data dlls/dplayx/tests/dplayx.c test_EnumAddresses (2773-2823) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
            // test_EnumAddresses: TCP/IP's provider and an unknown GUID.
            let els = 0x3000;
            ctx.memory.write(els, guid_bytes(DPAID_SERVICEPROVIDER));
            ctx.memory.write::<u32>(els + 16, 16);
            ctx.memory.write::<u32>(els + 20, tcp);
            ctx.memory.write(els + 24, guid_bytes(OTHER_GUID));
            ctx.memory.write::<u32>(els + 40, 2);
            ctx.memory.write::<u32>(els + 44, buf);
            ctx.memory.write::<u32>(sz, 0);
            assert_eq!(
                IDirectPlayLobby3A::CreateCompoundAddress(ctx, a, els, 2, 0, sz),
                DPERR_BUFFERTOOSMALL
            );
            assert_eq!(ctx.memory.read::<u32>(sz), 60);
            assert_eq!(
                IDirectPlayLobby3A::CreateCompoundAddress(ctx, a, 0, 2, 0, sz),
                DPERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirectPlayLobby3A::CreateCompoundAddress(ctx, a, els, 0, 0, sz),
                DPERR_INVALIDPARAMS
            );
            let addr = 0x3100;
            assert_eq!(
                IDirectPlayLobby3::CreateCompoundAddress(ctx, w, els, 2, addr, sz),
                DP_OK
            );
            assert_eq!(guid_at(ctx, addr), DPAID_TOTALSIZE);
            assert_eq!(ctx.memory.read::<[u32; 2]>(addr + 16), [4, 60]);
            assert_eq!(guid_at(ctx, addr + 24), DPAID_SERVICEPROVIDER);
            assert_eq!(ctx.memory.read::<u32>(addr + 40), 16);
            assert_eq!(guid_at(ctx, addr + 44), DPSPGUID_TCPIP);
            let seen = record_callbacks(1);
            assert_eq!(
                IDirectPlayLobby3A::EnumAddress(ctx, a, CALLBACK_4, addr, 60, 77),
                DP_OK
            );
            assert_eq!(
                *seen.borrow(),
                vec![[addr, 4, addr + 20, 77], [addr + 24, 16, addr + 44, 77]]
            );
            // A callback answering FALSE stops it.
            let seen = record_callbacks(0);
            // provenance-end
            assert_eq!(
                IDirectPlayLobby3::EnumAddress(ctx, w, CALLBACK_4, addr, 60, 0),
                DP_OK
            );
            assert_eq!(seen.borrow().len(), 1);
            assert_eq!(
                IDirectPlayLobby3::EnumAddress(ctx, w, CALLBACK_4, addr, 0, 0),
                DP_OK
            );
            assert_eq!(seen.borrow().len(), 1);
            // provenance: clean (Wine 12.0-rc1 runs, deusex-web tools/wine_oracle/dplay_oracle.c), to the end of the CreateCompoundAddress checks
            // An empty address with NULL callback and address: DP_OK, nothing called (Wine
            // 12.0-rc1: deusex-web tools/wine_oracle/dplay_oracle.c; found by mutation).
            assert_eq!(IDirectPlayLobby3::EnumAddress(ctx, w, 0, 0, 0, 0), DP_OK);

            // CreateCompoundAddress with an INetPort and a ComPort element: the sizes and the
            // INetPort address Wine 12.0-rc1 writes (deusex-web tools/wine_oracle/dplay_oracle.c;
            // found by mutation: deleting either size arm survived).
            let (ce, port, com, out) = (0x3600, 0x3680, 0x3690, 0x3700);
            ctx.memory.write::<u16>(port, 47624);
            ctx.memory.write::<[u32; 5]>(com, [1, 9600, 0, 0, 0]); // COM1, 9600, ONESTOPBIT, NOPARITY, DPCPA_NOFLOW
            ctx.memory.write(ce, guid_bytes(DPAID_INETPORT));
            ctx.memory.write::<[u32; 2]>(ce + 16, [2, port]);
            ctx.memory.write(ce + 24, guid_bytes(DPAID_COMPORT));
            ctx.memory
                .write::<[u32; 2]>(ce + 40, [COMPORTADDRESS_SIZE, com]);
            for (first, n, size) in [(ce, 1, 46), (ce + 24, 1, 64), (ce, 2, 86)] {
                ctx.memory.write::<u32>(sz, 0);
                assert_eq!(
                    IDirectPlayLobby3A::CreateCompoundAddress(ctx, a, first, n, 0, sz),
                    DPERR_BUFFERTOOSMALL
                );
                assert_eq!(
                    ctx.memory.read::<u32>(sz),
                    size,
                    "{n} element(s) from {first:#x}"
                );
            }
            // A NULL address is DPERR_BUFFERTOOSMALL whatever size is offered.
            ctx.memory.write::<u32>(sz, 200);
            assert_eq!(
                IDirectPlayLobby3A::CreateCompoundAddress(ctx, a, ce, 1, 0, sz),
                DPERR_BUFFERTOOSMALL
            );
            assert_eq!(ctx.memory.read::<u32>(sz), 46);
            ctx.memory.write::<u32>(sz, 46);
            assert_eq!(
                IDirectPlayLobby3A::CreateCompoundAddress(ctx, a, ce, 1, out, sz),
                DP_OK
            );
            let wine = "60f518132c91d0119daa00a0c90a43cb040000002e000000414552e4a58ed1118a96006097b014110200000008ba";
            let got: String = (0..46)
                .map(|i| format!("{:02x}", ctx.memory.read::<u8>(out + i)))
                .collect();
            assert_eq!(got, wine);
            ctx.memory.write::<u32>(sz, 64);
            assert_eq!(
                IDirectPlayLobby3A::CreateCompoundAddress(ctx, a, ce + 24, 1, out, sz),
                DP_OK
            );
            let wine = "60f518132c91d0119daa00a0c90a43cb040000004000000000cef0f2afe0cf119c4e00a0c905425e140000000100000080250000000000000000000000000000";
            let got: String = (0..64)
                .map(|i| format!("{:02x}", ctx.memory.read::<u8>(out + i)))
                .collect();
            assert_eq!(got, wine, "the ComPort address");

            // CreateAddress: provider and INet address; an ANSI string GUID through the Unicode
            // interface (and the reverse) is DPERR_INVALIDFLAGS.
            let host = 0x3300;
            for (i, b) in b"10.0.0.1\0".iter().enumerate() {
                ctx.memory.write::<u8>(host + i as u32, *b);
            }
            let inet = 0x3340;
            ctx.memory.write(inet, guid_bytes(DPAID_INET));
            ctx.memory.write::<u32>(sz, 0);
            assert_eq!(
                IDirectPlayLobby3A::CreateAddress(ctx, a, tcp, inet, host, 9, 0, sz),
                DPERR_BUFFERTOOSMALL
            );
            assert_eq!(ctx.memory.read::<u32>(sz), 24 + 36 + 29);
            assert_eq!(
                IDirectPlayLobby3A::CreateAddress(ctx, a, tcp, inet, host, 9, addr, sz),
                DP_OK
            );
            assert_eq!(guid_at(ctx, addr + 60), DPAID_INET);
            assert_eq!(ctx.memory.read::<u32>(addr + 76), 9);
            assert_eq!(ctx.memory.read::<[u8; 9]>(addr + 80), *b"10.0.0.1\0");
            assert_eq!(
                IDirectPlayLobby3::CreateAddress(ctx, w, tcp, inet, host, 9, addr, sz),
                DPERR_INVALIDFLAGS
            );
            ctx.memory.write(inet, guid_bytes(DPAID_INETW));
            assert_eq!(
                IDirectPlayLobby3A::CreateAddress(ctx, a, tcp, inet, host, 9, addr, sz),
                DPERR_INVALIDFLAGS
            );
            for (i, u) in "10.0.0.1\0".encode_utf16().enumerate() {
                ctx.memory.write::<u16>(host + 2 * i as u32, u);
            }
            ctx.memory.write::<u32>(sz, 200);
            assert_eq!(
                IDirectPlayLobby3::CreateAddress(ctx, w, tcp, inet, host, 9, addr, sz),
                DP_OK
            );
            assert_eq!(ctx.memory.read::<u32>(addr + 16 + 4), 24 + 36 + 38);
            assert_eq!(ctx.memory.read::<u16>(addr + 80 + 14), b'1' as u16);
            assert_eq!(ctx.memory.read::<u16>(addr + 80 + 16), 0);
            assert_eq!(
                IDirectPlayLobby3::CreateAddress(ctx, w, 0, inet, host, 9, addr, sz),
                DPERR_INVALIDPARAMS
            );
        });
    }

    /// SetConnectionSettings makes the application lobbied and GetConnectionSettings hands the
    /// settings back, the DPLCONNECTION followed by its session description, player name,
    /// strings and address (Wine's DPLAYX_CopyConnStructA order); then WaitForConnectionSettings
    /// answers DPERR_NOTLOBBIED (Wine's FIXME) and Connect gets as far as Open, which fails
    /// without a provider.
    #[test]
    fn connection_settings() {
        in_own_process(concat!(module_path!(), "::connection_settings"), || {
            let (mut ctx, m) = setup();
            let ctx = &mut ctx;
            let Mem { sz, .. } = m;
            let w = dplobby_create(ctx, IID_IDIRECTPLAYLOBBY3).unwrap();
            let a = dplobby_create(ctx, IID_IDIRECTPLAYLOBBY3A).unwrap();
            let (conn, desc, name, text, address) = (0x3000, 0x3040, 0x30a0, 0x30c0, 0x30e0);
            ctx.memory
                .write::<[u32; 4]>(conn, [DPLCONNECTION_SIZE, 0, desc, name]);
            ctx.memory.write(conn + 16, guid_bytes(DPSPGUID_TCPIP));
            ctx.memory.write::<[u32; 2]>(conn + 32, [address, 4]);
            ctx.memory.write::<u32>(desc, SESSIONDESC2_SIZE);
            ctx.memory.write::<[u32; 2]>(desc + 48, [text, 0]);
            ctx.memory
                .write::<[u32; 4]>(name, [DPNAME_SIZE, 0, text + 8, 0]);
            ctx.memory.write::<[u8; 12]>(text, *b"Game\0\0\0\0Bob\0");
            ctx.memory.write::<u32>(address, 0xaabbccdd);

            assert_eq!(
                IDirectPlayLobby3A::SetConnectionSettings(ctx, a, 1, 0, conn),
                DPERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirectPlayLobby3A::SetConnectionSettings(ctx, a, 0, 0, 0),
                DPERR_INVALIDPARAMS
            );
            ctx.memory.write::<u32>(desc, 0);
            assert_eq!(
                IDirectPlayLobby3A::SetConnectionSettings(ctx, a, 0, 0, conn),
                DPERR_INVALIDPARAMS
            );
            ctx.memory.write::<u32>(desc, SESSIONDESC2_SIZE);
            ctx.memory.write::<u32>(conn, 0);
            assert_eq!(
                IDirectPlayLobby3A::SetConnectionSettings(ctx, a, 0, 0, conn),
                DPERR_INVALIDPARAMS
            );
            ctx.memory.write::<u32>(conn, DPLCONNECTION_SIZE);
            assert_eq!(
                IDirectPlayLobby3A::SetConnectionSettings(ctx, a, 0, 0, conn),
                DP_OK
            );

            // ANSI: 40 + 80 + "Game" 5 + 16 + "Bob" 4 + 4.
            ctx.memory.write::<u32>(sz, 0);
            assert_eq!(
                IDirectPlayLobby3A::GetConnectionSettings(ctx, a, 0, 0, sz),
                DPERR_BUFFERTOOSMALL
            );
            assert_eq!(ctx.memory.read::<u32>(sz), 149);
            let out = 0x4000;
            assert_eq!(
                IDirectPlayLobby3A::GetConnectionSettings(ctx, a, 0, out, sz),
                DP_OK
            );
            let [size, flags, d, n] = ctx.memory.read::<[u32; 4]>(out);
            assert_eq!((size, flags, d, n), (40, 0, out + 40, out + 125));
            assert_eq!(guid_at(ctx, out + 16), DPSPGUID_TCPIP);
            assert_eq!(ctx.memory.read::<[u32; 2]>(out + 32), [out + 145, 4]);
            assert_eq!(ctx.memory.read::<u32>(out + 145), 0xaabbccdd);
            assert_eq!(ctx.memory.read::<[u32; 2]>(d + 48), [out + 120, 0]);
            assert_eq!(ctx.memory.read::<[u8; 5]>(out + 120), *b"Game\0");
            assert_eq!(ctx.memory.read::<[u32; 4]>(n), [16, 0, out + 141, 0]);
            assert_eq!(ctx.memory.read::<[u8; 4]>(out + 141), *b"Bob\0");
            // Unicode, from the ANSI settings: 40 + 80 + 10 + 16 + 8 + 4.
            ctx.memory.write::<u32>(sz, 10);
            assert_eq!(
                IDirectPlayLobby3::GetConnectionSettings(ctx, w, 0, out, sz),
                DPERR_BUFFERTOOSMALL
            );
            assert_eq!(ctx.memory.read::<u32>(sz), 158);
            assert_eq!(
                IDirectPlayLobby3::GetConnectionSettings(ctx, w, 0, out, sz),
                DP_OK
            );
            assert_eq!(ctx.memory.read::<u16>(out + 120 + 2), b'a' as u16);
            assert_eq!(
                IDirectPlayLobby3::GetConnectionSettings(ctx, w, 0, out, 0),
                DPERR_INVALIDPARAMS
            );
            let pid = process_id(ctx);
            assert_eq!(
                IDirectPlayLobby3::GetConnectionSettings(ctx, w, pid, out, sz),
                DP_OK
            );
            assert_eq!(
                IDirectPlayLobby3::GetConnectionSettings(ctx, w, pid + 1, out, sz),
                DPERR_NOTLOBBIED
            );

            // Lobbied now: Wine's WaitForConnectionSettings answers DPERR_NOTLOBBIED, Connect
            // reaches Open, which has no provider.
            assert_eq!(
                IDirectPlayLobby3::WaitForConnectionSettings(ctx, w, 0),
                DPERR_NOTLOBBIED
            );
            assert_eq!(
                IDirectPlayLobby3A::WaitForConnectionSettings(ctx, a, DPLWAIT_CANCEL),
                DPERR_NOTLOBBIED
            );
            assert_eq!(
                IDirectPlayLobby3A::Connect(ctx, a, 0, OUT, 0),
                DPERR_UNINITIALIZED
            );
            assert_eq!(kind(ctx.memory.read::<u32>(OUT)), Some(Dp::V2A));

            // Unicode settings for another application (no session description needed).
            let other = pid + 7;
            ctx.memory
                .write::<[u32; 4]>(conn, [DPLCONNECTION_SIZE, 0, 0, 0]);
            ctx.memory.write::<[u32; 2]>(conn + 32, [0, 0]);
            assert_eq!(
                IDirectPlayLobby3::SetConnectionSettings(ctx, w, 0, other, conn),
                DP_OK
            );
            ctx.memory.write::<u32>(sz, 0);
            assert_eq!(
                IDirectPlayLobby3::GetConnectionSettings(ctx, w, other, 0, sz),
                DPERR_BUFFERTOOSMALL
            );
            assert_eq!(ctx.memory.read::<u32>(sz), 40);
            assert_eq!(
                IDirectPlayLobby3::GetConnectionSettings(ctx, w, other, out, sz),
                DP_OK
            );
            assert_eq!(ctx.memory.read::<[u32; 4]>(out), [40, 0, 0, 0]);
        });
    }

    /// Settings Wine can't copy: a session description, name or address outside guest memory, or
    /// an address far over Wine's 508-byte block (dplayx_global.c:78-117), are refused with
    /// DPERR_INVALIDPARAMS and logged as bad pointers, never a host panic or a huge host copy.
    /// And an ANSI call with a bad session description still leaves the application lobbied, as
    /// Wine's retry does (dplobby.c:1062-1067 creates it before dplayx_global.c:917-930 fails the
    /// check): WaitForConnectionSettings then answers DPERR_NOTLOBBIED (dplobby.c's FIXME).
    #[test]
    fn connection_settings_bad_pointers() {
        in_own_process(
            concat!(module_path!(), "::connection_settings_bad_pointers"),
            || {
                let (mut ctx, _m) = setup();
                let ctx = &mut ctx;
                let w = dplobby_create(ctx, IID_IDIRECTPLAYLOBBY3).unwrap();
                let a = dplobby_create(ctx, IID_IDIRECTPLAYLOBBY3A).unwrap();
                let (conn, desc) = (0x3000, 0x3040);
                let other = process_id(ctx) + 9;
                let top = 0xffff_ff00;
                for (session, name, address, size) in [
                    (top, 0, 0, 0),
                    (0, top, 0, 0),
                    (0, 0, top, 0x400),
                    (0, 0, 0x3100, 0x7fff_0000),
                ] {
                    ctx.memory
                        .write::<[u32; 4]>(conn, [DPLCONNECTION_SIZE, 0, session, name]);
                    ctx.memory.write::<[u32; 2]>(conn + 32, [address, size]);
                    assert_eq!(
                        IDirectPlayLobby3::SetConnectionSettings(ctx, w, 0, other, conn),
                        DPERR_INVALIDPARAMS,
                        "{session:#x} {name:#x} {address:#x} {size:#x}"
                    );
                }
                assert_eq!(
                    IDirectPlayLobby3A::WaitForConnectionSettings(ctx, a, 0),
                    DP_OK,
                    "not lobbied yet"
                );
                ctx.memory
                    .write::<[u32; 4]>(conn, [DPLCONNECTION_SIZE, 0, desc, 0]);
                ctx.memory.write::<[u32; 2]>(conn + 32, [0, 0]);
                ctx.memory.write::<u32>(desc, 0); // not a DPSESSIONDESC2's size
                assert_eq!(
                    IDirectPlayLobby3A::SetConnectionSettings(ctx, a, 0, 0, conn),
                    DPERR_INVALIDPARAMS
                );
                assert_eq!(
                    IDirectPlayLobby3A::WaitForConnectionSettings(ctx, a, 0),
                    DPERR_NOTLOBBIED,
                    "lobbied by the failed call, as Wine's"
                );
            },
        );
    }
}
