//! Locked instructions and xchg with memory (interp_isa locked_step; parallel2-fixes review):
//! with threads taking turns, the default, they take the ordinary memory path as before parallel
//! threads, so the null-page check and the VGA planes still see them; the atomic path (parallel
//! mode) keeps the null-page check and leaves the VGA window to the ordinary path.

#[allow(unused_imports)]
use super::isa::{locked_step_any as locked_step, step};
#[allow(unused_imports)]
use crate::{CPU, Context, Memory};

#[allow(dead_code)]
fn decode(bytes: &[u8]) -> iced_x86::Instruction {
    let i = iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE).decode();
    assert_eq!(i.len(), bytes.len(), "{bytes:02x?}");
    i
}

/// F0 01 05 10 00 00 00: lock add [0x10], eax. 87 05 10 00 00 00: xchg [0x10], eax.
#[allow(dead_code)]
const LOCKED_ON_PAGE_0: [&[u8]; 2] = [
    &[0xf0, 0x01, 0x05, 0x10, 0x00, 0x00, 0x00],
    &[0x87, 0x05, 0x10, 0x00, 0x00, 0x00],
];

#[cfg(feature = "null_page_check")]
#[test]
fn turn_mode_locked_op_on_page_0_is_reported() {
    let _serial = super::tests::serial();
    assert!(
        !crate::interrupt::atomic_locked(),
        "turn mode is the default"
    );
    for bytes in LOCKED_ON_PAGE_0 {
        let mut c = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(0x1_0000),
            crate::CodeMap::EMPTY,
            crate::CodeMap::EMPTY,
        );
        c.memory.null_page = true;
        let n = crate::memory::null_page_accesses();
        step(&mut c, &decode(bytes));
        assert!(
            crate::memory::null_page_accesses() > n,
            "{bytes:02x?} not reported"
        );
    }
}

#[cfg(feature = "null_page_check")]
#[test]
fn atomic_path_on_page_0_is_reported() {
    let _serial = super::tests::serial();
    for bytes in LOCKED_ON_PAGE_0 {
        let mut c = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(0x1_0000),
            crate::CodeMap::EMPTY,
            crate::CodeMap::EMPTY,
        );
        c.memory.null_page = true;
        c.cpu.regs.eax = 5;
        let n = crate::memory::null_page_accesses();
        assert!(locked_step(&mut c, &decode(bytes)), "{bytes:02x?}");
        assert!(
            crate::memory::null_page_accesses() > n,
            "{bytes:02x?} not reported"
        );
    }
}

/// xchg [0xA0000], eax with the planes on: the value goes to the planes, not to the plain
/// memory under the window, in turn mode and through locked_step alike.
#[cfg(feature = "vga_planar")]
#[test]
fn xchg_in_vga_window_reaches_the_planes() {
    let _serial = super::tests::serial();
    let xchg = decode(&[0x87, 0x05, 0x00, 0x00, 0x0a, 0x00]);
    for atomic in [false, true] {
        let mut c = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(0x20_0000),
            crate::CodeMap::EMPTY,
            crate::CodeMap::EMPTY,
        );
        c.memory.null_page = false;
        let mut window = vec![0u8; 0x1_0000];
        crate::vga_planar::set_active(true, &mut window);
        c.cpu.regs.eax = 0x1122_3344;
        if atomic {
            assert!(
                !locked_step(&mut c, &xchg),
                "the VGA window takes the ordinary path"
            );
        }
        step(&mut c, &xchg);
        crate::vga_planar::set_active(false, &mut window);
        assert_eq!(
            c.memory.read::<u32>(0xa_0000),
            0,
            "atomic={atomic}: plain memory under the window written"
        );
    }
}

/// The atomic path computes what the ordinary one does (lock xadd, lock cmpxchg8b).
#[test]
fn atomic_path_matches_ordinary_results() {
    let _serial = super::tests::serial();
    let mut c = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x1_0000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    c.memory.null_page = false;
    c.memory.write::<u32>(0x2000, 7);
    c.cpu.regs.eax = 3;
    // F0 0F C1 05 00 20 00 00: lock xadd [0x2000], eax.
    assert!(locked_step(
        &mut c,
        &decode(&[0xf0, 0x0f, 0xc1, 0x05, 0x00, 0x20, 0x00, 0x00])
    ));
    assert_eq!((c.memory.read::<u32>(0x2000), c.cpu.regs.eax), (10, 7));
    c.memory.write::<u64>(0x3000, 0x1_0000_0002);
    (
        c.cpu.regs.edx,
        c.cpu.regs.eax,
        c.cpu.regs.ecx,
        c.cpu.regs.ebx,
    ) = (1, 2, 9, 8);
    // F0 0F C7 0D 00 30 00 00: lock cmpxchg8b [0x3000].
    assert!(locked_step(
        &mut c,
        &decode(&[0xf0, 0x0f, 0xc7, 0x0d, 0x00, 0x30, 0x00, 0x00])
    ));
    assert_eq!(c.memory.read::<u64>(0x3000), 0x9_0000_0008);
}
