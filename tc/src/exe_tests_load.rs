//! tc --load: code a DOS program loads at run time, placed at seg:0 (exe::load_runtime_part).

use crate::{exe::load_runtime_part, memory::Memory};

/// Raw code (a Sierra SCI .DRV: no MZ header) lands at seg:0 byte for byte, and several parts
/// can be loaded side by side.
#[test]
fn raw_parts_load_at_their_segments() {
    let mut mem = Memory::default();
    let drv = vec![0xe9, 0x99, 0x0d, 0x00, 0x21, 0x43];
    let kbd = vec![0xe9, 0x10, 0x00, 0x55];
    assert_eq!(
        load_runtime_part(&mut mem, drv.clone(), 0x2000).unwrap(),
        0x20000..0x20006
    );
    assert_eq!(
        load_runtime_part(&mut mem, kbd.clone(), 0x2001).unwrap(),
        0x20010..0x20014
    );
    assert_eq!(mem.slice(0x20000, 6), &drv[..]);
    assert_eq!(mem.slice(0x20010, 4), &kbd[..]);
}

/// A part over memory already loaded, an empty one and one past a segment are refused.
#[test]
fn raw_parts_refuse_overlap_and_size() {
    let mut mem = Memory::default();
    load_runtime_part(&mut mem, vec![0x90; 0x20], 0x2000).unwrap();
    assert!(load_runtime_part(&mut mem, vec![0x90; 4], 0x2001).is_err());
    assert!(load_runtime_part(&mut mem, vec![], 0x3000).is_err());
    assert!(load_runtime_part(&mut mem, vec![0x90; 0x1_0001], 0x4000).is_err());
    assert_eq!(mem.slice(0x20010, 4), &[0x90; 4]);
}

/// An MZ part is still loaded as a DOS image (header stripped) at seg:0.
#[test]
fn mz_part_loads_its_image() {
    let mut mem = Memory::default();
    // A 64-byte header (4 paragraphs, no relocations) and 16 bytes of image.
    let mut exe = vec![0u8; 0x50];
    exe[0..2].copy_from_slice(b"MZ");
    exe[2..4].copy_from_slice(&0x50u16.to_le_bytes()); // bytes in the last page
    exe[4..6].copy_from_slice(&1u16.to_le_bytes()); // pages
    exe[8..10].copy_from_slice(&4u16.to_le_bytes()); // header paragraphs
    exe[0x18..0x1a].copy_from_slice(&0x40u16.to_le_bytes()); // relocation table offset
    exe[0x40..0x44].copy_from_slice(&[0xb4, 0x4c, 0xcd, 0x21]);
    let at = load_runtime_part(&mut mem, exe, 0x3000).unwrap();
    assert_eq!(at.start, 0x30000);
    assert_eq!(mem.slice(0x30000, 4), &[0xb4, 0x4c, 0xcd, 0x21]);
}
