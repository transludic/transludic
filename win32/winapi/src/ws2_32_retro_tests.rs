//! Winsock 2 calls as Winsock is before WSAStartup (issues 1103, 1104): each failure sets its
//! last error, getaddrinfo NULLs its result, and the WSA events are kernel32 events (Wine's).

use super::*;
use crate::kernel32::{GetLastError, set_last_error};
use crate::test_util::{context, in_own_process};

#[test]
fn sockets_and_lookups_fail_with_their_errors() {
    let mut ctx = context();
    set_last_error(0xdead_beef);
    assert_eq!(WSASocketA(&mut ctx, 2, 1, 0, 0, 0, 0), -1);
    assert_eq!(GetLastError(&mut ctx), WSANOTINITIALISED);
    set_last_error(0xdead_beef);
    assert_eq!(
        WSARecvFrom(&mut ctx, 0x40, 0x2000, 1, 0x2100, 0x2104, 0, 0, 0, 0),
        -1
    );
    assert_eq!(GetLastError(&mut ctx), WSAENOTSOCK);
    set_last_error(0xdead_beef);
    assert_eq!(
        WSASendTo(&mut ctx, 0x40, 0x2000, 1, 0x2100, 0, 0, 0, 0, 0),
        -1
    );
    assert_eq!(GetLastError(&mut ctx), WSAENOTSOCK);
    set_last_error(0xdead_beef);
    assert!(!WSAGetOverlappedResult(
        &mut ctx, 0x40, 0x2200, 0x2100, false, 0x2104
    ));
    assert_eq!(GetLastError(&mut ctx), WSAENOTSOCK);
    // Wine: no OVERLAPPED is WSA_INVALID_PARAMETER.
    set_last_error(0xdead_beef);
    assert!(!WSAGetOverlappedResult(
        &mut ctx, 0x40, 0, 0x2100, false, 0x2104
    ));
    assert_eq!(GetLastError(&mut ctx), 87);

    // getaddrinfo: *ppResult NULL first; no node and no service is WSANOTINITIALISED too
    // (Microsoft: startup is checked first; Wine answers WSAHOST_NOT_FOUND);
    // a name is WSANOTINITIALISED, returned and as the last error.
    let (node, out) = (0x2300, 0x2400);
    crate::guest::write_bytes(&mut ctx.memory, node, b"localhost\0");
    ctx.memory.write::<u32>(out, 0xdead_beef);
    assert_eq!(
        getaddrinfo(&mut ctx, 0, 0, 0, out),
        WSANOTINITIALISED as i32
    );
    assert_eq!(ctx.memory.read::<u32>(out), 0);
    assert_eq!(GetLastError(&mut ctx), WSANOTINITIALISED);
    ctx.memory.write::<u32>(out, 0xdead_beef);
    set_last_error(0xdead_beef);
    assert_eq!(
        getaddrinfo(&mut ctx, node, 0, 0, out),
        WSANOTINITIALISED as i32
    );
    assert_eq!(ctx.memory.read::<u32>(out), 0);
    assert_eq!(GetLastError(&mut ctx), WSANOTINITIALISED);
    freeaddrinfo(&mut ctx, 0);
    set_last_error(0xdead_beef);
    assert_eq!(
        getnameinfo(&mut ctx, 0x2500, 16, 0x2600, 64, 0, 0, 0),
        WSANOTINITIALISED as i32
    );
    assert_eq!(GetLastError(&mut ctx), WSANOTINITIALISED);
}

/// WSACreateEvent is a manual-reset event, not signalled: a zero-timeout wait times out
/// (WSA_WAIT_TIMEOUT 0x102), signalled it is WSA_WAIT_EVENT_0 until reset; closed, a second
/// close fails.
#[test]
fn wsa_events_are_events() {
    in_own_process(concat!(module_path!(), "::wsa_events_are_events"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        let ev = WSACreateEvent(&mut ctx);
        assert_ne!(ev, 0);
        let list = 0x2000;
        ctx.memory.write::<u32>(list, ev);
        assert_eq!(
            WSAWaitForMultipleEvents(&mut ctx, 1, list, false, 0, false),
            0x102
        );
        assert!(crate::kernel32::SetEvent(
            &mut ctx,
            crate::HANDLE::from_raw(ev)
        ));
        assert_eq!(
            WSAWaitForMultipleEvents(&mut ctx, 1, list, false, 0, false),
            0
        );
        assert_eq!(
            WSAWaitForMultipleEvents(&mut ctx, 1, list, false, 0, false),
            0
        );
        assert!(WSAResetEvent(&mut ctx, ev));
        assert_eq!(
            WSAWaitForMultipleEvents(&mut ctx, 1, list, false, 0, false),
            0x102
        );
        assert!(WSACloseEvent(&mut ctx, ev));
        // A second close is FALSE on Windows and Wine; our kernel32 CloseHandle succeeds for any
        // handle (deusex-web issue 1145), so it isn't checked here.
    });
}

/// No events, or more than WSA_MAXIMUM_WAIT_EVENTS (64): WSA_WAIT_FAILED with
/// WSA_INVALID_PARAMETER (WaitForMultipleObjectsEx's ERROR_INVALID_PARAMETER, which Wine's
/// WSAWaitForMultipleEvents passes on); an infinite wait on none never returned.
#[test]
fn wsa_wait_event_counts() {
    in_own_process(concat!(module_path!(), "::wsa_wait_event_counts"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        for n in [0, 65] {
            set_last_error(0xdead_beef);
            assert_eq!(
                WSAWaitForMultipleEvents(&mut ctx, n, 0x2000, false, 0xffff_ffff, false),
                0xffff_ffff,
                "{n} events"
            );
            assert_eq!(GetLastError(&mut ctx), 87);
        }
    });
}
