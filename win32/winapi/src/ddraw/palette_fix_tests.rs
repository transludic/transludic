//! Issues 0927 and 0928 from the retro review of ddraw.

use super::*;

/// Issue 0927: a surface the table holds under two interface addresses is visited once (a
/// palette's SetEntries presented the primary once per interface).
#[test]
fn each_surface_once() {
    struct S {
        addr: u32,
    }
    let one = Rc::new(std::cell::RefCell::new(S { addr: 0x100 }));
    let two = Rc::new(std::cell::RefCell::new(S { addr: 0x200 }));
    let mut table = std::collections::HashMap::new();
    table.insert(0x100, one.clone());
    table.insert(0x180, one.clone()); // its IDirectDrawSurface4
    table.insert(0x200, two.clone());
    let mut got: Vec<u32> = each_once(&table, |s| s.addr)
        .iter()
        .map(|s| s.borrow().addr)
        .collect();
    got.sort();
    assert_eq!(got, vec![0x100, 0x200]);
}

/// Issue 0928: DirectDrawCreate with nowhere to put the object is DDERR_INVALIDPARAMS and
/// writes nothing (address 0 untouched).
#[test]
fn direct_draw_create_null_out() {
    let mut ctx = crate::test_util::context();
    ctx.memory.null_page = false;
    ctx.memory.write::<u32>(0, 0x1234_5678);
    assert_eq!(
        crate::ddraw::DirectDrawCreate(&mut ctx, 0, 0, 0),
        DD::ERR_INVALIDPARAMS
    );
    assert_eq!(ctx.memory.read::<u32>(0), 0x1234_5678);
}
