//! Issue 1813 item 1 (review round 1): a resource whose data entry points outside guest memory,
//! or whose span wraps, is not found: FindResource's lookup never slices guest memory unchecked.
//! A topic module of its own, so new tests don't append to the shared test files.

use super::*;
use crate::test_util::{context, in_own_process};

/// A .rsrc at `at`: type 16, name 1, language 0x409, its data entry (OffsetToData, Size).
fn put_rsrc(ctx: &mut crate::Context, at: u32, data: u32, size: u32) -> std::ops::Range<u32> {
    let mut v: Vec<u8> = Vec::new();
    let mut dir = |v: &mut Vec<u8>, name: u32, off: u32| {
        v.extend_from_slice(&[0; 12]);
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&name.to_le_bytes());
        v.extend_from_slice(&off.to_le_bytes());
    };
    dir(&mut v, 16, 0x8000_0018);
    dir(&mut v, 1, 0x8000_0030);
    dir(&mut v, 0x409, 0x48);
    for x in [data, size, 0, 0] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    for (i, b) in v.iter().enumerate() {
        ctx.memory.write::<u8>(at + i as u32, *b);
    }
    at..at + v.len() as u32
}

#[test]
fn resource_data_outside_guest_memory_is_not_found() {
    in_own_process(
        concat!(
            module_path!(),
            "::resource_data_outside_guest_memory_is_not_found"
        ),
        || {
            let mut ctx = context();
            for (data, size, found) in [
                (0x3000, 0x10, true),
                (0x7fff_0000, 0x10, false),
                (0x3000, 0xffff_f000, false),
                (0xffff_fff0, 0x20, false),
            ] {
                let r = put_rsrc(&mut ctx, 0x1000, data, size);
                init_state(0, r);
                let got = lock()
                    .find_resource_in(&ctx, 0, exe::ResourceName::Id(16), exe::ResourceName::Id(1))
                    .map(|b| b.len());
                assert_eq!(got.is_some(), found, "data {data:#x} size {size:#x}");
            }
        },
    );
}
