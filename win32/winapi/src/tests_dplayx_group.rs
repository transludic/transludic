//! DestroyGroup(0) before any session (ticket 1094).

use super::*;
use crate::test_util::context;

/// Ticket 1094: `IDirectPlay4A::DestroyGroup(dp, 0)` is 0x88770096 (DPERR_INVALIDPLAYER) on Wine,
/// not DPERR_INVALIDGROUP (0x8877009B).
#[test]
fn destroy_group_zero_is_an_invalid_player() {
    let mut ctx = context();
    assert_eq!(dp::DestroyGroup(&mut ctx, 0, 0), 0x8877_0096);
}

/// Ticket 1095: an ANSI SetConnectionSettings with a bad session description fails but leaves
/// the application lobbied (ticket 528), and its GetConnectionSettings size query then answers
/// DPERR_BUFFERTOOSMALL with a size of 0 (Wine), not DPERR_NOTLOBBIED.
#[test]
fn a_lobbied_application_without_settings_has_size_zero() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::a_lobbied_application_without_settings_has_size_zero"
        ),
        || {
            const CONN: u32 = 0x3000;
            const DESC: u32 = 0x3040;
            const SIZE: u32 = 0x3080;
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            ctx.memory.write::<u32>(SIZE, 0x55);
            assert_eq!(
                dpl::GetConnectionSettings(&mut ctx, 0, 0, 0, SIZE, true),
                dphr(1070),
                "not lobbied yet"
            );
            // A DPLCONNECTION whose session description is not a DPSESSIONDESC2's size.
            ctx.memory
                .write::<[u32; 4]>(CONN, [DPLCONNECTION_SIZE, 0, DESC, 0]);
            ctx.memory.write::<[u32; 2]>(CONN + 32, [0, 0]);
            ctx.memory.write::<u32>(DESC, 0);
            assert_eq!(
                dpl::SetConnectionSettings(&mut ctx, 0, 0, 0, CONN, true),
                DPERR_INVALIDPARAMS
            );
            assert_eq!(
                dpl::GetConnectionSettings(&mut ctx, 0, 0, 0, SIZE, true),
                DPERR_BUFFERTOOSMALL
            );
            assert_eq!(ctx.memory.read::<u32>(SIZE), 0);
        },
    );
}
