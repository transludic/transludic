//! IPv4 broadcast on the host's network (deusex-web plans/NETWORK.md, section 4).
//!
//! Windows gives a broadcast to a UDP socket bound to one address; Linux does not (recorded), so
//! such a socket hears through further sockets bound to the broadcast addresses. A send to
//! 255.255.255.255 from a socket bound to any address goes out on every LAN interface, and of
//! the copies that come back to this machine a socket is given one.
//!
//! macOS: not recorded. There a socket is bound as the program asks and a broadcast is one send.

use super::sys::{self, HostSocket};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long after a broadcast its copies are looked for, and how many sends are remembered.
const WINDOW: Duration = Duration::from_secs(1);
#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
const REMEMBERED: usize = 64;

/// A broadcast sent on several interfaces: its source port, its bytes, the source address
/// whose copy is delivered and the addresses whose copies are not.
#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
struct Sent {
    port: u16,
    hash: u64,
    keep: Ipv4Addr,
    all: Vec<Ipv4Addr>,
    at: Instant,
}

static SENT: Mutex<Vec<Sent>> = Mutex::new(Vec::new());

fn hash(data: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    data.get(..512).unwrap_or(data).hash(&mut h);
    h.finish()
}

fn is_copy(sent: &[Sent], from: SocketAddr, hash: u64, now: Instant) -> bool {
    let IpAddr::V4(ip) = from.ip() else {
        return false;
    };
    // The latest send of these bytes from this port says which copy counts.
    sent.iter()
        .rev()
        .find(|s| {
            s.port == from.port() && s.hash == hash && now.saturating_duration_since(s.at) < WINDOW
        })
        .is_some_and(|s| ip != s.keep && s.all.contains(&ip))
}

/// Whether a datagram just received is a further copy of one of our own broadcasts.
pub fn duplicate(from: Option<SocketAddr>, data: &[u8]) -> bool {
    let sent = SENT.lock().unwrap_or_else(PoisonError::into_inner);
    !sent.is_empty() && from.is_some_and(|from| is_copy(&sent, from, hash(data), Instant::now()))
}

#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
fn remember(entry: Sent) {
    let mut sent = SENT.lock().unwrap_or_else(PoisonError::into_inner);
    if sent.len() >= REMEMBERED {
        sent.remove(0);
    }
    sent.push(entry);
}

/// sendto 255.255.255.255 on the host's network.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn send(host: &HostSocket, data: &[u8], to: &SocketAddr) -> sys::Result<usize> {
    use super::names::{IFF_BROADCAST, IFF_LOOPBACK, IFF_UP};

    let mut own = host.local_addr()?;
    // Bound to one address, the system sends on that address's interface.
    if !own.ip().is_unspecified() {
        return host.send_to(data, to);
    }
    let mut lans: Vec<(u32, Ipv4Addr)> = Vec::new();
    for i in sys::interfaces() {
        if i.flags & (IFF_UP | IFF_BROADCAST | IFF_LOOPBACK) == IFF_UP | IFF_BROADCAST
            && i.index != 0
            && !lans.iter().any(|l| l.0 == i.index)
        {
            lans.push((i.index, i.addr));
        }
    }
    if lans.is_empty() {
        return host.send_to(data, to);
    }
    // The copies are known by the port they come from.
    if own.port() == 0 {
        host.bind(&SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 0))?;
        own = host.local_addr()?;
    }
    let all: Vec<Ipv4Addr> = lans.iter().map(|l| l.1).collect();
    let mut sent = None;
    let mut failed = libc::ENETUNREACH;
    for (index, addr) in lans {
        if sent.is_none() {
            remember(Sent {
                port: own.port(),
                hash: hash(data),
                keep: addr,
                all: all.clone(),
                at: Instant::now(),
            });
        }
        match host.send_to_via(data, to, index) {
            Ok(n) => sent = Some(n),
            // Nothing is out yet: the caller waits and sends again.
            Err(libc::EAGAIN) if sent.is_none() => return Err(libc::EAGAIN),
            Err(e) => failed = e,
        }
    }
    sent.ok_or(failed)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn send(host: &HostSocket, data: &[u8], to: &SocketAddr) -> sys::Result<usize> {
    // macOS: not recorded.
    host.send_to(data, to)
}

/// After a datagram socket's bind to `bound`: hear the broadcasts Windows would give it.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn setup(host: &HostSocket, bound: SocketAddr) {
    use super::names::IFF_BROADCAST;

    let IpAddr::V4(ip) = bound.ip() else {
        return;
    };
    if ip.is_unspecified() || ip.is_loopback() || ip.is_broadcast() {
        return;
    }
    let mut at = vec![Ipv4Addr::BROADCAST];
    for i in sys::interfaces() {
        if i.addr == ip && i.flags & IFF_BROADCAST != 0 {
            at.push(Ipv4Addr::from(u32::from(ip) | !u32::from(i.mask)));
        }
    }
    host.hear_broadcasts(&at, bound.port());
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn setup(_host: &HostSocket, _bound: SocketAddr) {
    // macOS: not recorded; the bind stays as the program asked.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_copy_of_an_own_broadcast() {
        let [a, b, other] = [1, 2, 3].map(|n| Ipv4Addr::new(10, n, 0, 1));
        let now = Instant::now();
        let sent = [Sent {
            port: 5000,
            hash: 7,
            keep: a,
            all: vec![a, b],
            at: now,
        }];
        let copy = |ip: Ipv4Addr, port, hash, at| {
            is_copy(&sent, SocketAddr::new(ip.into(), port), hash, at)
        };
        assert!(!copy(a, 5000, 7, now), "the one that counts");
        assert!(copy(b, 5000, 7, now));
        assert!(!copy(other, 5000, 7, now), "another machine's");
        assert!(!copy(b, 5001, 7, now));
        assert!(!copy(b, 5000, 8, now));
        assert!(!copy(b, 5000, 7, now + WINDOW));
    }

    /// The further socket's datagrams come out of the first: on the loopback interface's own
    /// broadcast address, which stays on this machine.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn a_socket_hears_through_its_further_sockets() {
        let here: SocketAddr = (Ipv4Addr::LOCALHOST, 0).into();
        let receiver = HostSocket::open(false, false).unwrap();
        receiver.bind(&here).unwrap();
        let port = receiver.local_addr().unwrap().port();
        let all = Ipv4Addr::new(127, 255, 255, 255);
        receiver.hear_broadcasts(&[all], port);
        let sender = HostSocket::open(false, false).unwrap();
        sender.bind(&here).unwrap();
        sender.set_broadcast(true).unwrap();
        sender.send_to(b"all", &(all, port).into()).unwrap();
        let read = sys::Want {
            read: true,
            ..sys::Want::default()
        };
        let ready = sys::poll(&[(&receiver, read)], None, 60_000).unwrap();
        assert!(ready.first().is_some_and(|r| r.read));
        let mut buf = [0u8; 8];
        let got = receiver.recv(&mut buf, false, false).unwrap();
        assert_eq!(buf.get(..got.len), Some(&b"all"[..]));
    }
}
