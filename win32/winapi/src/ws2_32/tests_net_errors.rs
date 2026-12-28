//! The errno table and the host transport, on 127.0.0.1.

use super::net::errors::{self, from_errno};
use super::net::sys::{self, HostSocket, Want};
use std::net::{Ipv4Addr, SocketAddr};

#[test]
fn host_errors_in_winsock_numbers() {
    // Each value is one the recordings show for the same event (sock_tcp, sock_udp, sock_life).
    for (errno, wsa) in [
        (libc::EAGAIN, errors::WSAEWOULDBLOCK),
        (libc::EADDRINUSE, errors::WSAEADDRINUSE),
        (libc::EADDRNOTAVAIL, errors::WSAEADDRNOTAVAIL),
        (libc::ECONNREFUSED, errors::WSAECONNREFUSED),
        (libc::ECONNRESET, errors::WSAECONNRESET),
        (libc::EPIPE, errors::WSAECONNRESET),
        (libc::EISCONN, errors::WSAEISCONN),
        (libc::ENOTCONN, errors::WSAENOTCONN),
        (libc::EMSGSIZE, errors::WSAEMSGSIZE),
        (libc::EACCES, errors::WSAEACCES),
        (libc::EAFNOSUPPORT, errors::WSAEAFNOSUPPORT),
    ] {
        assert_eq!(from_errno(errno), wsa, "errno {errno}");
    }
}

fn ready(socket: &HostSocket, want: Want) {
    for _ in 0..100 {
        let r = sys::poll(&[(socket, want)], None, 100).unwrap()[0];
        if r.read || r.write {
            return;
        }
    }
    panic!("not ready in 10 s");
}

const READ: Want = Want {
    read: true,
    write: false,
    except: false,
    closed: false,
};

#[test]
fn a_tcp_pair_on_loopback() {
    let any: SocketAddr = (Ipv4Addr::LOCALHOST, 0).into();
    let listener = HostSocket::open(false, true).unwrap();
    listener.bind(&any).unwrap();
    listener.listen(1).unwrap();
    let at = listener.local_addr().unwrap();
    assert_eq!(listener.accept().err(), Some(libc::EAGAIN));
    let client = HostSocket::open(false, true).unwrap();
    assert!(matches!(
        client.connect(&at),
        Ok(()) | Err(libc::EINPROGRESS)
    ));
    ready(&listener, READ);
    let (server, from) = listener.accept().unwrap();
    assert_eq!(from, client.local_addr().unwrap());
    let mut buf = [0u8; 8];
    assert_eq!(
        server.recv(&mut buf, false, false).err(),
        Some(libc::EAGAIN)
    );
    assert_eq!(client.send(b"abc", false), Ok(3));
    ready(&server, READ);
    assert_eq!(server.readable_bytes(), Ok(3));
    let got = server.recv(&mut buf, true, false).unwrap();
    assert_eq!((got.len, got.truncated, got.from), (3, false, None));
    assert_eq!(server.recv(&mut buf, false, false).unwrap().len, 3);
    assert_eq!(&buf[..3], b"abc");
}

#[test]
fn a_datagram_says_who_sent_it_and_that_it_was_cut() {
    let any: SocketAddr = (Ipv4Addr::LOCALHOST, 0).into();
    let a = HostSocket::open(false, false).unwrap();
    let b = HostSocket::open(false, false).unwrap();
    a.bind(&any).unwrap();
    b.bind(&any).unwrap();
    assert_eq!(a.send_to(b"abcdef", &b.local_addr().unwrap()), Ok(6));
    ready(&b, READ);
    let mut buf = [0u8; 3];
    let got = b.recv(&mut buf, false, false).unwrap();
    assert_eq!((got.len, got.truncated), (3, true));
    assert_eq!(got.from, Some(a.local_addr().unwrap()));
    assert_eq!(&buf, b"abc");
}

#[test]
fn the_wake_pipe_ends_a_poll() {
    let wake = sys::Wake::new().unwrap();
    wake.wake();
    wake.wake();
    assert_eq!(sys::poll(&[], Some(&wake), -1), Ok(Vec::new()));
    wake.drain();
}
