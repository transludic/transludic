//! The transport: non-blocking, close-on-exec host sockets, and poll. The only file of net/ that
//! calls the host (libc, unsafe). Errors are errno values (errors.rs maps them). Nothing here
//! blocks except `poll` with a timeout and `close` of a socket made to linger.

use libc::{c_int, c_void, socklen_t};
use std::ffi::CStr;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::sync::OnceLock;

pub type Result<T> = std::result::Result<T, i32>;

/// No SIGPIPE from a send; macOS has a socket option instead (`prepare`).
#[cfg(any(target_os = "linux", target_os = "android"))]
const SEND_FLAGS: c_int = libc::MSG_NOSIGNAL;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
const SEND_FLAGS: c_int = 0;

fn errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

fn check(r: c_int) -> Result<c_int> {
    if r < 0 { Err(errno()) } else { Ok(r) }
}

fn check_len(r: isize) -> Result<usize> {
    if r < 0 { Err(errno()) } else { Ok(r as usize) }
}

/// A call that a signal interrupted is made again.
fn again(mut f: impl FnMut() -> isize) -> Result<usize> {
    loop {
        match check_len(f()) {
            Err(libc::EINTR) => {}
            other => return other,
        }
    }
}

/// Non-blocking and close-on-exec, where the descriptor couldn't be made so at once.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn prepare(fd: c_int) -> Result<()> {
    // SAFETY: fcntl on a descriptor this process owns, with integer arguments.
    unsafe {
        let flags = check(libc::fcntl(fd, libc::F_GETFL))?;
        check(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK))?;
        check(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC))?;
    }
    Ok(())
}

fn zeroed_storage() -> libc::sockaddr_storage {
    // SAFETY: sockaddr_storage is plain data; all zero is a valid value.
    unsafe { std::mem::zeroed() }
}

fn to_raw(addr: &SocketAddr) -> (libc::sockaddr_storage, socklen_t) {
    let mut storage = zeroed_storage();
    let len = match addr {
        SocketAddr::V4(a) => {
            let p = (&raw mut storage).cast::<libc::sockaddr_in>();
            // SAFETY: sockaddr_storage is large and aligned enough for every sockaddr.
            unsafe {
                (*p).sin_family = libc::AF_INET as libc::sa_family_t;
                (*p).sin_port = a.port().to_be();
                (*p).sin_addr.s_addr = u32::from_ne_bytes(a.ip().octets());
            }
            size_of::<libc::sockaddr_in>()
        }
        SocketAddr::V6(a) => {
            let p = (&raw mut storage).cast::<libc::sockaddr_in6>();
            // SAFETY: as above.
            unsafe {
                (*p).sin6_family = libc::AF_INET6 as libc::sa_family_t;
                (*p).sin6_port = a.port().to_be();
                (*p).sin6_addr.s6_addr = a.ip().octets();
                (*p).sin6_scope_id = a.scope_id();
            }
            size_of::<libc::sockaddr_in6>()
        }
    };
    (storage, len as socklen_t)
}

fn from_raw(storage: &libc::sockaddr_storage) -> Option<SocketAddr> {
    match c_int::from(storage.ss_family) {
        libc::AF_INET => {
            // SAFETY: the family says which sockaddr the kernel wrote.
            let a = unsafe { &*(&raw const *storage).cast::<libc::sockaddr_in>() };
            let ip = Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes());
            Some(SocketAddr::V4(SocketAddrV4::new(
                ip,
                u16::from_be(a.sin_port),
            )))
        }
        libc::AF_INET6 => {
            // SAFETY: as above.
            let a = unsafe { &*(&raw const *storage).cast::<libc::sockaddr_in6>() };
            Some(SocketAddr::V6(SocketAddrV6::new(
                Ipv6Addr::from(a.sin6_addr.s6_addr),
                u16::from_be(a.sin6_port),
                0,
                a.sin6_scope_id,
            )))
        }
        _ => None,
    }
}

/// What a receive got.
pub struct Received {
    /// Bytes written to the buffer.
    pub len: usize,
    /// A datagram longer than the buffer: the rest is gone (unless peeking).
    pub truncated: bool,
    /// The sender, on a datagram socket.
    pub from: Option<SocketAddr>,
}

/// What a poll is asked about one socket.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Want {
    pub read: bool,
    pub write: bool,
    /// Out-of-band data.
    pub except: bool,
    /// The other end's sending is over (Linux; never found elsewhere).
    pub closed: bool,
}

/// What a poll found.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Ready {
    pub read: bool,
    pub write: bool,
    pub except: bool,
    /// A pending error (SO_ERROR).
    pub error: bool,
    /// Both directions are over.
    pub hup: bool,
    /// The other end's sending is over, where `Want::closed` asked.
    pub closed: bool,
}

/// One IPv4 address of an interface, `flags` in Windows' IFF_ bits.
pub struct HostInterface {
    pub flags: u32,
    /// The system's number of the interface, 0 if unknown.
    #[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
    pub index: u32,
    pub addr: Ipv4Addr,
    pub mask: Ipv4Addr,
}

/// The machine's IPv4 interface addresses; none if the system won't say.
pub fn interfaces() -> Vec<HostInterface> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `head` is written on success and freed below.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Vec::new();
    }
    let v4 = |p: *const libc::sockaddr| {
        if p.is_null() {
            return None;
        }
        // SAFETY: every sockaddr of the list begins with its family.
        let family = unsafe { std::ptr::addr_of!((*p).sa_family).read_unaligned() };
        if i32::from(family) != libc::AF_INET {
            return None;
        }
        // SAFETY: an AF_INET sockaddr is a sockaddr_in.
        let a = unsafe { p.cast::<libc::sockaddr_in>().read_unaligned() };
        Some(Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes()))
    };
    let mut list = Vec::new();
    let mut at = head;
    // SAFETY: the list's entries live until freeifaddrs.
    while let Some(entry) = unsafe { at.as_ref() } {
        if let Some(addr) = v4(entry.ifa_addr) {
            let has = |bit: c_int| entry.ifa_flags & bit as u32 != 0;
            let mut flags = 0;
            for (host, windows) in [
                (libc::IFF_UP, 1),
                (libc::IFF_BROADCAST, 2),
                (libc::IFF_LOOPBACK, 4),
                (libc::IFF_POINTOPOINT, 8),
                (libc::IFF_MULTICAST, 0x10),
            ] {
                if has(host) {
                    flags |= windows;
                }
            }
            let mask = v4(entry.ifa_netmask).unwrap_or(Ipv4Addr::BROADCAST);
            // SAFETY: the entry's name is a C string.
            let index = unsafe { libc::if_nametoindex(entry.ifa_name) };
            list.push(HostInterface {
                flags,
                index,
                addr,
                mask,
            });
        }
        at = entry.ifa_next;
    }
    // SAFETY: getifaddrs made this list, and no reference into it is left.
    unsafe { libc::freeifaddrs(head) };
    list
}

/// The IPv4 addresses the system's resolver has for `name`; Err: its EAI_ code.
pub fn resolve_v4(name: &CStr) -> std::result::Result<Vec<Ipv4Addr>, c_int> {
    // SAFETY: addrinfo is plain data; all zero is a valid value, and asks for any family.
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_socktype = libc::SOCK_STREAM;
    let mut head: *mut libc::addrinfo = std::ptr::null_mut();
    // SAFETY: a C string, the hints, and room for the list's head, written on success.
    let r =
        unsafe { libc::getaddrinfo(name.as_ptr(), std::ptr::null(), &raw const hints, &mut head) };
    if r != 0 {
        return Err(r);
    }
    let mut list = Vec::new();
    let mut at = head;
    // SAFETY: the list's entries live until freeaddrinfo.
    while let Some(entry) = unsafe { at.as_ref() } {
        if entry.ai_family == libc::AF_INET && !entry.ai_addr.is_null() {
            // SAFETY: an AF_INET entry's address is a sockaddr_in.
            let a = unsafe { entry.ai_addr.cast::<libc::sockaddr_in>().read_unaligned() };
            list.push(Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes()));
        }
        at = entry.ai_next;
    }
    // SAFETY: getaddrinfo made this list, and no reference into it is left.
    unsafe { libc::freeaddrinfo(head) };
    Ok(list)
}

/// The system's host name.
pub fn host_name() -> Option<Vec<u8>> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` has room for the length given.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return None;
    }
    let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    buf.get(..n).filter(|b| !b.is_empty()).map(<[u8]>::to_vec)
}

/// A host socket; the descriptor is closed when this is dropped, and only then, so whoever
/// polls it holds it (through an Arc) and its number can't be given out again meanwhile.
pub struct HostSocket {
    fd: c_int,
    /// Sockets whose datagrams this one receives too (bcast.rs).
    broadcasts: OnceLock<Vec<HostSocket>>,
}

impl Drop for HostSocket {
    fn drop(&mut self) {
        // SAFETY: this owns the descriptor, and no one else closes it.
        unsafe {
            libc::close(self.fd);
        }
    }
}

impl HostSocket {
    fn of(fd: c_int) -> HostSocket {
        HostSocket {
            fd,
            broadcasts: OnceLock::new(),
        }
    }

    fn further(&self) -> &[HostSocket] {
        self.broadcasts.get().map_or(&[], Vec::as_slice)
    }

    /// Receive too what arrives for `port` at each of the broadcast addresses `at`.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub fn hear_broadcasts(&self, at: &[Ipv4Addr], port: u16) {
        let mut list = Vec::new();
        for &ip in at {
            // Several sockets of one port, bound to different addresses, hear the same one.
            let made = HostSocket::open(false, false).and_then(|s| {
                s.set_int(libc::SOL_SOCKET, libc::SO_REUSEADDR, 1)?;
                s.bind(&SocketAddr::new(ip.into(), port))?;
                Ok(s)
            });
            match made {
                Ok(s) => list.push(s),
                Err(e) => log::warn!("bind: no broadcasts at {ip}: errno {e}"),
            }
        }
        let _ = self.broadcasts.set(list);
    }

    /// sendto leaving by the interface `index`.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub fn send_to_via(&self, buf: &[u8], to: &SocketAddr, index: u32) -> Result<usize> {
        let (mut raw, len) = to_raw(to);
        let mut iov = libc::iovec {
            iov_base: buf.as_ptr().cast_mut().cast::<c_void>(),
            iov_len: buf.len(),
        };
        let info = libc::in_pktinfo {
            ipi_ifindex: index as c_int,
            ipi_spec_dst: libc::in_addr { s_addr: 0 },
            ipi_addr: libc::in_addr { s_addr: 0 },
        };
        let size = size_of::<libc::in_pktinfo>() as u32;
        // Aligned for a cmsghdr, and more than one in_pktinfo takes.
        let mut control = [0u64; 8];
        // SAFETY: msghdr is plain data; all zero is a valid value.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_name = (&raw mut raw).cast::<c_void>();
        msg.msg_namelen = len;
        msg.msg_iov = &raw mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = control.as_mut_ptr().cast::<c_void>();
        // SAFETY: CMSG_SPACE only computes, and is within `control`; the header and its data
        // are inside the control buffer just given.
        unsafe {
            msg.msg_controllen = libc::CMSG_SPACE(size) as _;
            let c = libc::CMSG_FIRSTHDR(&raw const msg);
            (*c).cmsg_level = libc::IPPROTO_IP;
            (*c).cmsg_type = libc::IP_PKTINFO;
            (*c).cmsg_len = libc::CMSG_LEN(size) as _;
            std::ptr::write_unaligned(libc::CMSG_DATA(c).cast::<libc::in_pktinfo>(), info);
        }
        // SAFETY: the name, the buffer and the control data are readable for their lengths.
        again(|| unsafe { libc::sendmsg(self.fd, &raw const msg, SEND_FLAGS) })
    }

    pub fn open(v6: bool, stream: bool) -> Result<HostSocket> {
        let af = if v6 { libc::AF_INET6 } else { libc::AF_INET };
        let ty = if stream {
            libc::SOCK_STREAM
        } else {
            libc::SOCK_DGRAM
        };
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let socket = {
            // SAFETY: integer arguments.
            let fd = check(unsafe {
                libc::socket(af, ty | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0)
            })?;
            HostSocket::of(fd)
        };
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let socket = {
            // SAFETY: integer arguments.
            let fd = check(unsafe { libc::socket(af, ty, 0) })?;
            let socket = HostSocket::of(fd);
            prepare(fd)?;
            #[cfg(target_vendor = "apple")]
            socket.set_int(libc::SOL_SOCKET, libc::SO_NOSIGPIPE, 1)?;
            socket
        };
        // Windows lets a port be bound again while connections of a closed listener or an
        // accepted one live on it; Linux only if each socket in the way has SO_REUSEADDR (an
        // accepted socket has its listener's). `port_taken` (calls.rs) keeps the program's
        // own sockets apart.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if stream {
            socket.reuse_address()?;
        }
        // Windows' IPv6 sockets take IPv6 only unless the program says otherwise.
        if v6 {
            socket.set_int(libc::IPPROTO_IPV6, libc::IPV6_V6ONLY, 1)?;
        }
        Ok(socket)
    }

    pub fn bind(&self, addr: &SocketAddr) -> Result<()> {
        let (raw, len) = to_raw(addr);
        // SAFETY: `raw` is a sockaddr of `len` bytes.
        check(unsafe { libc::bind(self.fd, (&raw const raw).cast(), len) })?;
        Ok(())
    }

    /// EINPROGRESS for a TCP connect under way.
    pub fn connect(&self, addr: &SocketAddr) -> Result<()> {
        let (raw, len) = to_raw(addr);
        // SAFETY: as in bind.
        check(unsafe { libc::connect(self.fd, (&raw const raw).cast(), len) })?;
        // A connected datagram socket takes only its peer's datagrams: the sockets that hear
        // broadcasts for it are connected too.
        for other in self.further() {
            if let Err(e) = other.connect(addr) {
                log::warn!("connect: others' broadcasts still come in (errno {e})");
            }
        }
        Ok(())
    }

    /// A connected datagram socket forgets its peer.
    pub fn disconnect(&self) -> Result<()> {
        for other in self.further() {
            if let Err(e) = other.disconnect() {
                log::warn!("connect: broadcasts stay the old peer's (errno {e})");
            }
        }
        let mut raw = zeroed_storage();
        raw.ss_family = libc::AF_UNSPEC as libc::sa_family_t;
        // SAFETY: as in bind.
        let r = unsafe {
            libc::connect(
                self.fd,
                (&raw const raw).cast(),
                size_of::<libc::sockaddr_in>() as socklen_t,
            )
        };
        // Some systems report the family they just obeyed.
        match check(r) {
            Ok(_) | Err(libc::EAFNOSUPPORT) => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn listen(&self, backlog: i32) -> Result<()> {
        // SAFETY: integer arguments.
        check(unsafe { libc::listen(self.fd, backlog) })?;
        Ok(())
    }

    pub fn accept(&self) -> Result<(HostSocket, SocketAddr)> {
        let mut raw = zeroed_storage();
        let mut len = size_of::<libc::sockaddr_storage>() as socklen_t;
        let fd = loop {
            // SAFETY: `raw` has room for `len` bytes.
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let r = unsafe {
                libc::accept4(
                    self.fd,
                    (&raw mut raw).cast(),
                    &raw mut len,
                    libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                )
            };
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            // SAFETY: as above.
            let r = unsafe { libc::accept(self.fd, (&raw mut raw).cast(), &raw mut len) };
            match check(r) {
                Err(libc::EINTR) => {}
                other => break other?,
            }
        };
        let socket = HostSocket::of(fd);
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            prepare(fd)?;
            // macOS: not recorded. An accepted socket is taken to refuse the option when its
            // peer is already gone, and has its listener's; the connection is still the
            // program's.
            #[cfg(target_vendor = "apple")]
            if let Err(e) = socket.set_int(libc::SOL_SOCKET, libc::SO_NOSIGPIPE, 1) {
                log::debug!("accept: SO_NOSIGPIPE (errno {e})");
            }
        }
        let from = from_raw(&raw).ok_or(libc::EAFNOSUPPORT)?;
        Ok((socket, from))
    }

    pub fn send(&self, buf: &[u8], oob: bool) -> Result<usize> {
        let flags = SEND_FLAGS | if oob { libc::MSG_OOB } else { 0 };
        // SAFETY: `buf` is readable for its length.
        again(|| unsafe { libc::send(self.fd, buf.as_ptr().cast::<c_void>(), buf.len(), flags) })
    }

    pub fn send_to(&self, buf: &[u8], to: &SocketAddr) -> Result<usize> {
        let (raw, len) = to_raw(to);
        // SAFETY: `buf` is readable for its length, `raw` is a sockaddr of `len` bytes.
        again(|| unsafe {
            libc::sendto(
                self.fd,
                buf.as_ptr().cast::<c_void>(),
                buf.len(),
                SEND_FLAGS,
                (&raw const raw).cast(),
                len,
            )
        })
    }

    pub fn recv(&self, buf: &mut [u8], peek: bool, oob: bool) -> Result<Received> {
        let mut got = self.recv_own(buf, peek, oob);
        for other in self.further() {
            if !matches!(got, Err(libc::EAGAIN)) {
                break;
            }
            got = other.recv_own(buf, peek, oob);
        }
        got
    }

    fn recv_own(&self, buf: &mut [u8], peek: bool, oob: bool) -> Result<Received> {
        let mut raw = zeroed_storage();
        let mut iov = libc::iovec {
            iov_base: buf.as_mut_ptr().cast::<c_void>(),
            iov_len: buf.len(),
        };
        // SAFETY: msghdr is plain data; all zero is a valid value.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_name = (&raw mut raw).cast::<c_void>();
        msg.msg_namelen = size_of::<libc::sockaddr_storage>() as socklen_t;
        msg.msg_iov = &raw mut iov;
        msg.msg_iovlen = 1;
        let flags = if peek { libc::MSG_PEEK } else { 0 } | if oob { libc::MSG_OOB } else { 0 };
        // SAFETY: the name and the one buffer are writable for the lengths given.
        let len = again(|| unsafe { libc::recvmsg(self.fd, &raw mut msg, flags) })?;
        Ok(Received {
            len,
            truncated: msg.msg_flags & libc::MSG_TRUNC != 0,
            from: if msg.msg_namelen == 0 {
                None
            } else {
                from_raw(&raw)
            },
        })
    }

    /// `how` as SD_RECEIVE, SD_SEND, SD_BOTH (0, 1, 2), which are the host's numbers too.
    pub fn shutdown(&self, how: i32) -> Result<()> {
        // SAFETY: integer arguments.
        check(unsafe { libc::shutdown(self.fd, how) })?;
        Ok(())
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        let mut raw = zeroed_storage();
        let mut len = size_of::<libc::sockaddr_storage>() as socklen_t;
        // SAFETY: `raw` has room for `len` bytes.
        check(unsafe { libc::getsockname(self.fd, (&raw mut raw).cast(), &raw mut len) })?;
        from_raw(&raw).ok_or(libc::EAFNOSUPPORT)
    }

    pub fn peer_addr(&self) -> Result<SocketAddr> {
        let mut raw = zeroed_storage();
        let mut len = size_of::<libc::sockaddr_storage>() as socklen_t;
        // SAFETY: `raw` has room for `len` bytes.
        check(unsafe { libc::getpeername(self.fd, (&raw mut raw).cast(), &raw mut len) })?;
        from_raw(&raw).ok_or(libc::EAFNOSUPPORT)
    }

    pub fn set_int(&self, level: c_int, name: c_int, value: c_int) -> Result<()> {
        // SAFETY: the value is an int of the size given.
        check(unsafe {
            libc::setsockopt(
                self.fd,
                level,
                name,
                (&raw const value).cast::<c_void>(),
                size_of::<c_int>() as socklen_t,
            )
        })?;
        Ok(())
    }

    /// Both directions of a TCP socket's close wait up to `secs` for unsent data (`on`), or
    /// 0 resets the connection.
    pub fn set_linger(&self, on: bool, secs: u16) -> Result<()> {
        let linger = libc::linger {
            l_onoff: c_int::from(on),
            l_linger: c_int::from(secs),
        };
        // SAFETY: the value is a linger of the size given.
        check(unsafe {
            libc::setsockopt(
                self.fd,
                libc::SOL_SOCKET,
                libc::SO_LINGER,
                (&raw const linger).cast::<c_void>(),
                size_of::<libc::linger>() as socklen_t,
            )
        })?;
        Ok(())
    }

    /// SO_REUSEADDR: a TCP server can bind its port again while old connections drain, as it
    /// can on Windows.
    pub fn reuse_address(&self) -> Result<()> {
        self.set_int(libc::SOL_SOCKET, libc::SO_REUSEADDR, 1)
    }

    pub fn set_broadcast(&self, on: bool) -> Result<()> {
        self.set_int(libc::SOL_SOCKET, libc::SO_BROADCAST, c_int::from(on))
    }

    pub fn set_ttl(&self, v6: bool, ttl: u32) -> Result<()> {
        let (level, name) = if v6 {
            (libc::IPPROTO_IPV6, libc::IPV6_UNICAST_HOPS)
        } else {
            (libc::IPPROTO_IP, libc::IP_TTL)
        };
        self.set_int(level, name, c_int::try_from(ttl).unwrap_or(c_int::MAX))
    }

    pub fn set_recv_buffer(&self, bytes: u32) -> Result<()> {
        let bytes = c_int::try_from(bytes).unwrap_or(c_int::MAX);
        self.set_int(libc::SOL_SOCKET, libc::SO_RCVBUF, bytes)
    }

    pub fn set_oob_inline(&self, on: bool) -> Result<()> {
        self.set_int(libc::SOL_SOCKET, libc::SO_OOBINLINE, c_int::from(on))
    }

    /// SO_REUSEADDR as the program set it.
    pub fn set_reuse(&self, on: bool) -> Result<()> {
        self.set_int(libc::SOL_SOCKET, libc::SO_REUSEADDR, c_int::from(on))
    }

    pub fn set_keepalive(&self, on: bool) -> Result<()> {
        self.set_int(libc::SOL_SOCKET, libc::SO_KEEPALIVE, c_int::from(on))
    }

    pub fn set_send_buffer(&self, bytes: u32) -> Result<()> {
        let bytes = c_int::try_from(bytes).unwrap_or(c_int::MAX);
        self.set_int(libc::SOL_SOCKET, libc::SO_SNDBUF, bytes)
    }

    pub fn set_nodelay(&self, on: bool) -> Result<()> {
        self.set_int(libc::IPPROTO_TCP, libc::TCP_NODELAY, c_int::from(on))
    }

    /// A number the host takes from 1 to `most`; the nearest of those.
    fn set_tcp_count(&self, name: c_int, value: u32, most: c_int) -> Result<()> {
        let value = match c_int::try_from(value) {
            Ok(0) => 1,
            Ok(n) if n < most => n,
            _ => most,
        };
        self.set_int(libc::IPPROTO_TCP, name, value)
    }

    /// Seconds idle before the first keepalive probe.
    pub fn set_keep_idle(&self, seconds: u32) -> Result<()> {
        #[cfg(target_vendor = "apple")]
        let name = libc::TCP_KEEPALIVE;
        #[cfg(not(target_vendor = "apple"))]
        let name = libc::TCP_KEEPIDLE;
        self.set_tcp_count(name, seconds, 32767)
    }

    pub fn set_keep_interval(&self, seconds: u32) -> Result<()> {
        self.set_tcp_count(libc::TCP_KEEPINTVL, seconds, 32767)
    }

    pub fn set_keep_count(&self, probes: u32) -> Result<()> {
        self.set_tcp_count(libc::TCP_KEEPCNT, probes, 127)
    }

    pub fn set_tos(&self, tos: u32) -> Result<()> {
        let tos = c_int::try_from(tos).unwrap_or(0);
        self.set_int(libc::IPPROTO_IP, libc::IP_TOS, tos)
    }

    pub fn set_multicast_ttl(&self, ttl: u32) -> Result<()> {
        let ttl = c_int::try_from(ttl).unwrap_or(c_int::MAX);
        self.set_int(libc::IPPROTO_IP, libc::IP_MULTICAST_TTL, ttl)
    }

    pub fn set_multicast_loop(&self, on: bool) -> Result<()> {
        self.set_int(libc::IPPROTO_IP, libc::IP_MULTICAST_LOOP, c_int::from(on))
    }

    fn set_raw<T>(&self, level: c_int, name: c_int, value: &T) -> Result<()> {
        // SAFETY: the value is readable for the size given.
        check(unsafe {
            libc::setsockopt(
                self.fd,
                level,
                name,
                (&raw const *value).cast::<c_void>(),
                size_of::<T>() as socklen_t,
            )
        })?;
        Ok(())
    }

    /// The interface multicast datagrams leave from.
    pub fn set_multicast_if(&self, address: [u8; 4]) -> Result<()> {
        let address = libc::in_addr {
            s_addr: u32::from_ne_bytes(address),
        };
        self.set_raw(libc::IPPROTO_IP, libc::IP_MULTICAST_IF, &address)
    }

    /// Join or leave a group: `mreq` is the group's address and the interface's.
    pub fn membership(&self, join: bool, mreq: [u8; 8]) -> Result<()> {
        let [a, b, c, d, e, f, g, h] = mreq;
        let mreq = libc::ip_mreq {
            imr_multiaddr: libc::in_addr {
                s_addr: u32::from_ne_bytes([a, b, c, d]),
            },
            imr_interface: libc::in_addr {
                s_addr: u32::from_ne_bytes([e, f, g, h]),
            },
        };
        let name = if join {
            libc::IP_ADD_MEMBERSHIP
        } else {
            libc::IP_DROP_MEMBERSHIP
        };
        self.set_raw(libc::IPPROTO_IP, name, &mreq)
    }

    /// Set the don't-fragment bit on what is sent (Linux; nothing elsewhere).
    pub fn set_dont_fragment(&self, on: bool) -> Result<()> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let mode = if on {
                libc::IP_PMTUDISC_DO
            } else {
                libc::IP_PMTUDISC_DONT
            };
            self.set_int(libc::IPPROTO_IP, libc::IP_MTU_DISCOVER, mode)
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = on;
            Ok(())
        }
    }

    /// The pending error, which this clears; 0 none.
    pub fn take_error(&self) -> i32 {
        let mut value: c_int = 0;
        let mut len = size_of::<c_int>() as socklen_t;
        // SAFETY: room for an int.
        let r = unsafe {
            libc::getsockopt(
                self.fd,
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                (&raw mut value).cast::<c_void>(),
                &raw mut len,
            )
        };
        if r < 0 { errno() } else { value }
    }

    /// Report an unreachable port on this datagram socket even when it isn't connected.
    /// Linux only; elsewhere an unconnected socket hears nothing.
    pub fn report_port_errors(&self, v6: bool, on: bool) -> Result<()> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let (level, name) = if v6 {
                (libc::IPPROTO_IPV6, libc::IPV6_RECVERR)
            } else {
                (libc::IPPROTO_IP, libc::IP_RECVERR)
            };
            self.set_int(level, name, c_int::from(on))?;
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let _ = (v6, on);
        Ok(())
    }

    /// Forget the queued error reports (Linux keeps poll's error flag set while any is left):
    /// the error that was still pending, 0 none.
    pub fn drain_port_errors(&self) -> i32 {
        self.take_reports();
        self.take_error()
    }

    /// Forget the queued error reports; whether one of them was a closed port's. The others are
    /// about a send that found no machine or no way, which a receive has nothing to say about.
    pub fn take_refusals(&self) -> bool {
        // (Taking a report off makes the next one's error the pending one, so each is seen.)
        let mut refused = self.take_error() == libc::ECONNREFUSED;
        for _ in 0..1024 {
            if !self.take_report() {
                break;
            }
            refused |= self.take_error() == libc::ECONNREFUSED;
        }
        refused
    }

    /// Take the queued error reports off the socket; how many there were.
    pub fn take_reports(&self) -> u32 {
        let mut taken = 0u32;
        while taken < 1024 && self.take_report() {
            taken = taken.saturating_add(1);
        }
        taken
    }

    /// Take one queued error report off the socket; false if there is none.
    fn take_report(&self) -> bool {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let mut byte = 0u8;
            let mut iov = libc::iovec {
                iov_base: (&raw mut byte).cast::<c_void>(),
                iov_len: 1,
            };
            // SAFETY: as in recv.
            let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
            msg.msg_iov = &raw mut iov;
            msg.msg_iovlen = 1;
            // SAFETY: one writable byte; no name, no control buffer.
            let r = unsafe { libc::recvmsg(self.fd, &raw mut msg, libc::MSG_ERRQUEUE) };
            r >= 0
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        false
    }

    /// The payload of every datagram queued, and whether a closed port's report was met (and
    /// taken off) on the way; None where the system can't say. Nothing is taken from the queue.
    /// The caller lets nobody else receive meanwhile.
    pub fn queued_bytes(&self) -> Option<(u32, bool)> {
        let (mut total, mut report) = self.queued_own()?;
        // What the further sockets hear is this one's too.
        for other in self.further() {
            let (n, met) = other.queued_own()?;
            total = total.saturating_add(n);
            report |= met;
        }
        Some((total, report))
    }

    fn queued_own(&self) -> Option<(u32, bool)> {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            // (libc has no name for it on every Linux target.)
            const SO_PEEK_OFF: c_int = 42;
            self.set_int(libc::SOL_SOCKET, SO_PEEK_OFF, 0).ok()?;
            let (mut total, mut report) = (0u32, false);
            let mut byte = 0u8;
            // A bound, so that datagrams arriving all the time can't keep us here.
            for _ in 0..4096 {
                // A peek at this offset gives the datagram after those counted.
                let off = c_int::try_from(total).unwrap_or(c_int::MAX);
                if self.set_int(libc::SOL_SOCKET, SO_PEEK_OFF, off).is_err() {
                    break;
                }
                let flags = libc::MSG_PEEK | libc::MSG_TRUNC | libc::MSG_DONTWAIT;
                // SAFETY: one writable byte; MSG_TRUNC gives the length, not more bytes.
                let r = unsafe { libc::recv(self.fd, (&raw mut byte).cast(), 1, flags) };
                match u32::try_from(r) {
                    Ok(n) => total = total.saturating_add(n),
                    Err(_) if errno() == libc::ECONNREFUSED => {
                        report = true;
                        self.drain_port_errors();
                    }
                    Err(_) if matches!(errno(), libc::EHOSTUNREACH | libc::ENETUNREACH) => {
                        self.drain_port_errors();
                    }
                    Err(_) => break,
                }
            }
            if let Err(e) = self.set_int(libc::SOL_SOCKET, SO_PEEK_OFF, -1) {
                log::warn!("FIONREAD: SO_PEEK_OFF stays set (errno {e})");
            }
            Some((total, report))
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        None
    }

    /// FIONREAD: the bytes a receive could take (a datagram socket: the first datagram's).
    pub fn readable_bytes(&self) -> Result<u32> {
        let mut n: c_int = 0;
        // SAFETY: FIONREAD writes one int.
        check(unsafe { libc::ioctl(self.fd, libc::FIONREAD as _, &raw mut n) })?;
        Ok(n.max(0) as u32)
    }
}

/// The pipe that takes the network thread out of its poll.
pub struct Wake {
    read: HostSocket,
    write: HostSocket,
}

impl Wake {
    pub fn new() -> Result<Wake> {
        let mut fds: [c_int; 2] = [-1; 2];
        #[cfg(any(target_os = "linux", target_os = "android"))]
        // SAFETY: room for the two descriptors.
        check(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) })?;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        // SAFETY: room for the two descriptors.
        check(unsafe { libc::pipe(fds.as_mut_ptr()) })?;
        // HostSocket only to close them on drop.
        let wake = Wake {
            read: HostSocket::of(fds[0]),
            write: HostSocket::of(fds[1]),
        };
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            prepare(fds[0])?;
            prepare(fds[1])?;
        }
        Ok(wake)
    }

    pub fn wake(&self) {
        let byte = 1u8;
        // SAFETY: one readable byte. A full pipe has a wake-up pending already.
        unsafe {
            libc::write(self.write.fd, (&raw const byte).cast::<c_void>(), 1);
        }
    }

    pub fn drain(&self) {
        let mut buf = [0u8; 64];
        // SAFETY: `buf` is writable for its length; the descriptor is non-blocking.
        while unsafe { libc::read(self.read.fd, buf.as_mut_ptr().cast::<c_void>(), buf.len()) } > 0
        {
        }
    }
}

/// Wait up to `ms` (0 not at all, -1 without end) for any of `set`, or for `wake`. The result
/// has one entry for each of `set`.
pub fn poll(set: &[(&HostSocket, Want)], wake: Option<&Wake>, ms: i32) -> Result<Vec<Ready>> {
    let entry = |fd: c_int, events| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let mut fds: Vec<libc::pollfd> = Vec::with_capacity(set.len());
    // Which of `set` each entry answers for.
    let mut owner = Vec::with_capacity(set.len());
    for (i, (socket, want)) in set.iter().enumerate() {
        let mut events = 0;
        if want.read {
            events |= libc::POLLIN;
        }
        if want.write {
            events |= libc::POLLOUT;
        }
        if want.except {
            events |= libc::POLLPRI;
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if want.closed {
            events |= libc::POLLRDHUP;
        }
        fds.push(entry(socket.fd, events));
        owner.push(i);
        for other in socket.further() {
            fds.push(entry(other.fd, events & libc::POLLIN));
            owner.push(i);
        }
    }
    if let Some(wake) = wake {
        fds.push(libc::pollfd {
            fd: wake.read.fd,
            events: libc::POLLIN,
            revents: 0,
        });
    }
    // SAFETY: `fds` holds the number of entries given. An interrupted poll finds nothing: the
    // callers poll again.
    match check(unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) }) {
        Ok(_) | Err(libc::EINTR) => {}
        Err(e) => return Err(e),
    }
    let mut ready = vec![Ready::default(); set.len()];
    for (p, &i) in fds.iter().zip(&owner) {
        if let Some(r) = ready.get_mut(i) {
            r.read |= p.revents & libc::POLLIN != 0;
            r.write |= p.revents & libc::POLLOUT != 0;
            r.except |= p.revents & libc::POLLPRI != 0;
            r.error |= p.revents & libc::POLLERR != 0;
            r.hup |= p.revents & libc::POLLHUP != 0;
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                r.closed |= p.revents & libc::POLLRDHUP != 0;
            }
        }
    }
    Ok(ready)
}
