//! Retro-review bugs in the lobby's address and connection code (deusex-web
//! traces/retro-review/kernel-misc.md): garbage counts and sizes are refused, not a panic or a
//! write past a buffer, and a callback that isn't code isn't jumped to.

use super::*;
use crate::test_util::{CALLBACK_4, ON_CALLBACK, context};

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx
}

/// Issue 1093: an element count whose elements run past guest memory is DPERR_INVALIDPARAMS
/// (Wine faults reading them); it reserved count * 32 bytes and aborted.
#[test]
fn compound_address_garbage_count() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::compound_address_garbage_count"),
        compound_address_garbage_count_body,
    );
}

fn compound_address_garbage_count_body() {
    let mut ctx = setup();
    let (els, sz) = (0x3000, 0x2500);
    ctx.memory.write::<u32>(sz, 0);
    for count in [0x0800_0000, 0x0100_0000, u32::MAX] {
        assert_eq!(
            dpl::CreateCompoundAddress(&mut ctx, 0, els, count, 0, sz, true),
            DPERR_INVALIDPARAMS
        );
    }
}

/// Issue 1098: element sizes whose total passes 4 GB are DPERR_INVALIDPARAMS (the wrapped sum
/// let the copies run past the buffer).
#[test]
fn compound_address_sizes_wrap() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::compound_address_sizes_wrap"),
        compound_address_sizes_wrap_body,
    );
}

fn compound_address_sizes_wrap_body() {
    let mut ctx = setup();
    let (els, sz) = (0x3000, 0x2500);
    ctx.memory.write(els, guid_bytes(DPAID_INETW));
    ctx.memory.write::<u32>(els + 16, 0x8000_0000);
    ctx.memory.write::<u32>(els + 20, 0x3400);
    ctx.memory.write::<u32>(sz, 0);
    assert_eq!(
        dpl::CreateCompoundAddress(&mut ctx, 0, els, 1, 0, sz, false),
        DPERR_INVALIDPARAMS
    );
    assert_eq!(ctx.memory.read::<u32>(sz), 0);
}

/// Issue 1098: a connection with no address but a 4 GB address size is refused; it made
/// GetConnectionSettings' size check wrap.
#[test]
fn connection_settings_huge_address_size() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::connection_settings_huge_address_size"),
        connection_settings_huge_address_size_body,
    );
}

fn connection_settings_huge_address_size_body() {
    let mut ctx = setup();
    let conn = 0x2700;
    ctx.memory.write::<[u32; 10]>(
        conn,
        [DPLCONNECTION_SIZE, 0, 0, 0, 0, 0, 0, 0, 0, 0xffff_fff0],
    );
    assert_eq!(
        dpl::SetConnectionSettings(&mut ctx, 0, 0, 0, conn, false),
        DPERR_INVALIDPARAMS
    );
}

/// No address with a 128 KB address size is Wine's to accept (it copies an address only when
/// lpAddress is set); the size still counts in GetConnectionSettings' (DPLAYX_SizeOfLobbyDataW).
#[test]
fn connection_settings_no_address_large_size() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::connection_settings_no_address_large_size"
        ),
        connection_settings_no_address_large_size_body,
    );
}

fn connection_settings_no_address_large_size_body() {
    let mut ctx = setup();
    let (conn, sz) = (0x2700, 0x2600);
    ctx.memory
        .write::<[u32; 10]>(conn, [DPLCONNECTION_SIZE, 0, 0, 0, 0, 0, 0, 0, 0, 0x2_0000]);
    assert_eq!(
        dpl::SetConnectionSettings(&mut ctx, 0, 0, 0, conn, false),
        DP_OK
    );
    ctx.memory.write::<u32>(sz, 0);
    assert_eq!(
        dpl::GetConnectionSettings(&mut ctx, 0, 0, 0, sz, false),
        DPERR_BUFFERTOOSMALL
    );
    assert_eq!(ctx.memory.read::<u32>(sz), DPLCONNECTION_SIZE + 0x2_0000);
}

/// Issue 1093: a count of elements that are all in guest memory is walked where they are (no
/// host list of `count`): 0x200 elements of a type Wine skips are just the DPAID_TotalSize chunk.
#[test]
fn compound_address_many_skipped_elements() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::compound_address_many_skipped_elements"),
        compound_address_many_skipped_elements_body,
    );
}

fn compound_address_many_skipped_elements_body() {
    let mut ctx = setup();
    let (els, sz) = (0x3000, 0x2500);
    ctx.memory.write::<u32>(sz, 0);
    assert_eq!(
        dpl::CreateCompoundAddress(&mut ctx, 0, els, 0x200, 0, sz, true),
        DPERR_BUFFERTOOSMALL
    );
    assert_eq!(ctx.memory.read::<u32>(sz), DPADDRESS_SIZE + 4);
}

/// Issue 1097: EnumAddress with a callback that isn't code is DPERR_INVALIDPARAMS (it panicked);
/// a chunk whose data size runs past the address ends the walk after its callback.
#[test]
fn enum_address_bad_callback_and_chunk() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::enum_address_bad_callback_and_chunk"),
        enum_address_bad_callback_and_chunk_body,
    );
}

fn enum_address_bad_callback_and_chunk_body() {
    let mut ctx = setup();
    let addr = 0x3000;
    ctx.memory.write(addr, guid_bytes(DPAID_INETW));
    ctx.memory.write::<u32>(addr + 16, 0xffff_fff0);
    assert_eq!(
        dpl::EnumAddress(&mut ctx, 0, 0x3800, addr, 40, 0),
        DPERR_INVALIDPARAMS
    );
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let s = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, _, a| {
            s.borrow_mut().push([a[0], a[1]]);
            ctx.cpu.regs.eax = 1;
        }))
    });
    assert_eq!(
        dpl::EnumAddress(&mut ctx, 0, CALLBACK_4, addr, 40, 0),
        DP_OK
    );
    assert_eq!(*seen.borrow(), vec![[addr, 0xffff_fff0]]);
    ON_CALLBACK.with(|c| *c.borrow_mut() = None);
}
