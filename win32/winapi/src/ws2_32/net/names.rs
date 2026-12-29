//! The program's host name, the names it looks up and the machine's interfaces
//! (deusex-web plans/NETWORK.md, section 3).
//!
//! On the loopback network the machine is "localhost" with the one interface 127.0.0.1/8, and
//! no name goes to a resolver. On the host's, the name is the system's and its addresses are
//! those of its LAN interfaces: LAN games send them to the other players.

use super::addr::{AF_INET, Reach, put_at};
use super::calls::reach;
use super::errors::*;
use super::sock;
use super::sys;
use runtime::Context;
use std::ffi::CString;
use std::net::Ipv4Addr;
use std::sync::{Mutex, MutexGuard, PoisonError};

const LOOPBACK_NAME: &[u8] = b"localhost";
const WSAHOST_NOT_FOUND: u32 = 11001;
const WSATRY_AGAIN: u32 = 11002;
const WSANO_DATA: u32 = 11004;

pub const IFF_UP: u32 = 1;
pub const IFF_BROADCAST: u32 = 2;
pub const IFF_LOOPBACK: u32 = 4;
pub const IFF_POINTTOPOINT: u32 = 8;
pub const IFF_MULTICAST: u32 = 0x10;

/// The most addresses a hostent lists.
const ADDRESSES: usize = 16;
/// The longest name a hostent holds.
const NAME_MAX: usize = 255;
/// Room for the largest hostent this writes.
const HOSTENT_SIZE: u32 = 1024;

/// The interfaces that are up, with Windows' IFF_ flags.
pub fn interfaces(reach: Reach) -> Vec<sys::HostInterface> {
    match reach {
        Reach::Loopback => vec![sys::HostInterface {
            flags: IFF_UP | IFF_LOOPBACK,
            index: 0,
            addr: Ipv4Addr::LOCALHOST,
            mask: Ipv4Addr::new(255, 0, 0, 0),
        }],
        Reach::Host => sys::interfaces()
            .into_iter()
            .filter(|i| i.flags & IFF_UP != 0)
            .collect(),
    }
}

fn own_name(reach: Reach) -> Vec<u8> {
    let name = match reach {
        Reach::Loopback => None,
        Reach::Host => sys::host_name(),
    };
    name.unwrap_or_else(|| LOOPBACK_NAME.to_vec())
}

fn own_addresses(reach: Reach) -> Vec<Ipv4Addr> {
    let mut list: Vec<Ipv4Addr> = match reach {
        Reach::Loopback => Vec::new(),
        Reach::Host => interfaces(reach)
            .into_iter()
            .filter(|i| i.flags & IFF_LOOPBACK == 0)
            .map(|i| i.addr)
            .collect(),
    };
    if list.is_empty() {
        list.push(Ipv4Addr::LOCALHOST);
    }
    list
}

/// gethostname: the name and its terminator. NULL or too little room: WSAEFAULT, nothing
/// written.
pub fn gethostname(ctx: &mut Context, name: u32, namelen: i32) -> i32 {
    let mut bytes = own_name(reach());
    bytes.push(0);
    let fits = usize::try_from(namelen).is_ok_and(|n| n >= bytes.len());
    if name == 0 || !fits || !crate::guest::write_user(&mut ctx.memory, name, &bytes) {
        return sock::fail(WSAEFAULT);
    }
    0
}

/// The canonical name and the IPv4 addresses of `name`.
fn lookup(reach: Reach, name: &str) -> Result<(Vec<u8>, Vec<Ipv4Addr>), u32> {
    let own = own_name(reach);
    if name.is_empty() || name.as_bytes().eq_ignore_ascii_case(&own) {
        return Ok((own, own_addresses(reach)));
    }
    if name.as_bytes().eq_ignore_ascii_case(LOOPBACK_NAME) {
        return Ok((LOOPBACK_NAME.to_vec(), vec![Ipv4Addr::LOCALHOST]));
    }
    // An address in text is its own answer, with no lookup.
    if let Ok(ip) = name.parse::<Ipv4Addr>() {
        return Ok((name.as_bytes().to_vec(), vec![ip]));
    }
    // A question to a resolver would leave the machine.
    if reach == Reach::Loopback {
        return Err(WSAHOST_NOT_FOUND);
    }
    let text = CString::new(name).map_err(|_| WSAHOST_NOT_FOUND)?;
    // A resolver that can't answer for now: WSATRY_AGAIN, so a program may ask again.
    let found = crate::gil::blocking(|| sys::resolve_v4(&text)).map_err(|code| {
        if code == libc::EAI_AGAIN {
            WSATRY_AGAIN
        } else {
            WSAHOST_NOT_FOUND
        }
    })?;
    let mut list: Vec<Ipv4Addr> = Vec::new();
    for ip in found {
        if !list.contains(&ip) {
            list.push(ip);
        }
    }
    if list.is_empty() {
        return Err(WSANO_DATA);
    }
    Ok((name.as_bytes().to_vec(), list))
}

/// A hostent and all it points at, for the guest address `base`: h_name, h_aliases (none),
/// h_addrtype, h_length, h_addr_list, the pointers of the caller's size.
fn hostent(base: u32, pointer: usize, name: &[u8], addresses: &[Ipv4Addr]) -> Vec<u8> {
    // Each member (h_addrtype and h_length together) starts a pointer's size after the last.
    let head = pointer.saturating_mul(4);
    let addresses = addresses.get(..ADDRESSES).unwrap_or(addresses);
    let count = addresses.len();
    let aliases_at = head;
    let list_at = aliases_at.saturating_add(pointer);
    let data_at = list_at.saturating_add(count.saturating_add(1).saturating_mul(pointer));
    let name_at = data_at.saturating_add(count.saturating_mul(4));
    let name = name.get(..NAME_MAX).unwrap_or(name);
    let mut b = vec![0u8; name_at.saturating_add(name.len()).saturating_add(1)];
    let mut put = |at: usize, bytes: &[u8]| put_at(&mut b, at, bytes);
    let address = |at: usize| base.wrapping_add(at as u32).to_le_bytes();
    put(0, &address(name_at));
    put(pointer, &address(aliases_at));
    let kind = pointer.saturating_mul(2);
    put(kind, &AF_INET.to_le_bytes());
    put(kind.saturating_add(2), &4u16.to_le_bytes());
    put(pointer.saturating_mul(3), &address(list_at));
    for (i, ip) in addresses.iter().enumerate() {
        let data = data_at.saturating_add(i.saturating_mul(4));
        put(
            list_at.saturating_add(i.saturating_mul(pointer)),
            &address(data),
        );
        put(data, &ip.octets());
    }
    put(name_at, name);
    b
}

/// The hostents in the program's heap: each live thread's by its id, and those of ended
/// threads, which later threads take over. So there are never more of them than threads have
/// had one at once.
struct Hostents {
    held: Vec<(u32, u32)>,
    spare: Vec<u32>,
}

static HOSTENTS: Mutex<Hostents> = Mutex::new(Hostents {
    held: Vec::new(),
    spare: Vec::new(),
});

fn hostents() -> MutexGuard<'static, Hostents> {
    HOSTENTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The calling thread's hostent, made on its first call.
fn own_hostent(ctx: &mut Context) -> u32 {
    let tid = ctx.thread_id;
    let spare = {
        let mut all = hostents();
        if let Some(&(_, at)) = all.held.iter().find(|h| h.0 == tid) {
            return at;
        }
        all.spare.pop()
    };
    let at = spare.unwrap_or_else(|| {
        crate::kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, HOSTENT_SIZE)
    });
    hostents().held.push((tid, at));
    at
}

/// Thread `tid` has ended: its hostent is the next new thread's.
pub fn thread_ended(tid: u32) {
    let mut all = hostents();
    let Hostents { held, spare } = &mut *all;
    held.retain(|&(owner, at)| {
        if owner == tid {
            spare.push(at);
        }
        owner != tid
    });
}

/// gethostbyname: the thread's own hostent, or NULL with the error.
pub fn gethostbyname(ctx: &mut Context, name: u32) -> u32 {
    let text = if name == 0 {
        String::new()
    } else {
        ctx.memory.read_str(name)
    };
    let (canonical, addresses) = match lookup(reach(), &text) {
        Ok(found) => found,
        Err(e) => {
            crate::kernel32::set_last_error(e);
            return 0;
        }
    };
    let at = own_hostent(ctx);
    let pointer = crate::guest::ptr_size(ctx) as usize;
    let bytes = hostent(at, pointer, &canonical, &addresses);
    if !crate::guest::write_user(&mut ctx.memory, at, &bytes) {
        crate::kernel32::set_last_error(WSAEFAULT);
        return 0;
    }
    at
}

/// SIO_GET_INTERFACE_LIST's answer: an INTERFACE_INFO (76 bytes: iiFlags and three 24-byte
/// addresses) for each interface.
pub fn interface_list(reach: Reach) -> Vec<u8> {
    let sockaddr = |ip: Ipv4Addr| {
        let mut a = [0u8; 24];
        let family = AF_INET.to_le_bytes();
        for (into, &b) in a.iter_mut().zip(family.iter()) {
            *into = b;
        }
        for (into, b) in a.iter_mut().skip(4).zip(ip.octets()) {
            *into = b;
        }
        a
    };
    let mut list = Vec::new();
    for i in interfaces(reach) {
        list.extend_from_slice(&i.flags.to_le_bytes());
        list.extend_from_slice(&sockaddr(i.addr));
        if i.flags & IFF_BROADCAST != 0 {
            let all = u32::from(i.addr) | !u32::from(i.mask);
            list.extend_from_slice(&sockaddr(Ipv4Addr::from(all)));
        } else {
            list.extend_from_slice(&[0u8; 24]);
        }
        list.extend_from_slice(&sockaddr(i.mask));
    }
    list
}
