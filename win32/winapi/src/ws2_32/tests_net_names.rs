//! gethostname, gethostbyname and the interface list. The machine's own name and addresses are
//! its owner's: only their shape is checked, and no message here shows them.

use super::net::errors::*;
use super::tests_net_util::*;
use crate::test_util::in_own_process_with_env;
use crate::ws2_32;
use runtime::Context;

const NAME: u32 = 0x14000;
const OUT: u32 = 0x15000;
const COUNT: u32 = 0x14100;
const SIO_GET_INTERFACE_LIST: u32 = 0x4004_747f;

fn start() -> Context {
    let ctx = setup(0x20000);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x18000, 0x8000);
    ctx
}

fn word(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

/// The text at `at`.
fn text(ctx: &Context, at: u32) -> Vec<u8> {
    ctx.memory.read_str(at).into_bytes()
}

/// gethostbyname's answer for `name`: h_name and the addresses, after checking the layout.
fn lookup(ctx: &mut Context, name: &[u8]) -> Option<(Vec<u8>, Vec<[u8; 4]>)> {
    assert!(crate::guest::write_user(&mut ctx.memory, NAME, name));
    assert!(crate::guest::write_user(
        &mut ctx.memory,
        NAME + name.len() as u32,
        &[0]
    ));
    let h = ws2_32::gethostbyname(ctx, NAME);
    if h == 0 {
        return None;
    }
    let (pointer, kind, list) = if ctx.cpu.long_mode() {
        (8, 16, 24)
    } else {
        (4, 8, 12)
    };
    assert_eq!(word(ctx, word(ctx, h + pointer)), 0, "no aliases");
    assert_eq!(word(ctx, h + kind), 4 << 16 | 2, "AF_INET, 4 bytes");
    let list = word(ctx, h + list);
    let mut addresses = Vec::new();
    for i in 0..=16 {
        let at = word(ctx, list + i * pointer);
        if at == 0 {
            break;
        }
        addresses.push(word(ctx, at).to_le_bytes());
    }
    assert!((1..=16).contains(&addresses.len()), "the list ends");
    Some((text(ctx, word(ctx, h)), addresses))
}

fn loopback_names(long: bool) {
    let mut ctx = start();
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long;
    }
    assert_eq!(ctx.cpu.long_mode(), long);
    let here = (b"localhost".to_vec(), vec![[127, 0, 0, 1]]);
    for name in [&b""[..], b"localhost", b"LocalHost"] {
        assert_eq!(lookup(&mut ctx, name), Some(here.clone()));
    }
    assert_eq!(
        lookup(&mut ctx, b"192.0.2.1"),
        Some((b"192.0.2.1".to_vec(), vec![[192, 0, 2, 1]]))
    );
    // A name that would need a resolver.
    assert_eq!(lookup(&mut ctx, b"host.invalid"), None);
    assert_eq!(error(&mut ctx), 11001);

    assert_eq!(ws2_32::gethostname(&mut ctx, NAME, 9), -1);
    assert_eq!(error(&mut ctx), WSAEFAULT);
    assert_eq!(ws2_32::gethostname(&mut ctx, NAME, 10), 0);
    assert_eq!(text(&ctx, NAME), b"localhost");
}

#[test]
fn loopback_is_localhost() {
    in_own_process_with_env(
        concat!(module_path!(), "::loopback_is_localhost"),
        &[("THESEUS_NET", "loopback")],
        || loopback_names(false),
    );
}

#[cfg(feature = "x64")]
#[test]
fn loopback_is_localhost_w64() {
    in_own_process_with_env(
        concat!(module_path!(), "::loopback_is_localhost_w64"),
        &[("THESEUS_NET", "loopback")],
        || loopback_names(true),
    );
}

/// The machine's own name is looked up without a resolver, to a list that ends.
#[test]
fn the_hosts_own_name() {
    in_own_process_with_env(
        concat!(module_path!(), "::the_hosts_own_name"),
        &[("THESEUS_NET", "host")],
        || {
            let mut ctx = start();
            assert_eq!(ws2_32::gethostname(&mut ctx, NAME, 256), 0);
            let name = text(&ctx, NAME);
            assert!(!name.is_empty());
            let found = lookup(&mut ctx, &name);
            assert!(found.is_some_and(|f| f.0 == name), "its own name");
        },
    );
}

#[test]
fn interface_list_of_the_loopback_network() {
    in_own_process_with_env(
        concat!(module_path!(), "::interface_list_of_the_loopback_network"),
        &[("THESEUS_NET", "loopback")],
        || {
            let mut ctx = start();
            let s = ws2_32::socket(&mut ctx, 2, 2, 17) as u32;
            let list = |ctx: &mut Context, room: u32| {
                ws2_32::WSAIoctl(ctx, s, SIO_GET_INTERFACE_LIST, 0, 0, OUT, room, COUNT, 0, 0)
            };
            assert_eq!(list(&mut ctx, 75), -1);
            assert_eq!(error(&mut ctx), WSAEFAULT);
            assert_eq!(word(&ctx, COUNT), 0);
            assert_eq!(list(&mut ctx, 76), 0);
            assert_eq!(word(&ctx, COUNT), 76);
            assert_eq!(word(&ctx, OUT), 5);
        },
    );
}
