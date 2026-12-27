//! P37: waits::test must set `equal` only for jcxz/jecxz/jrcxz, not loope/loopne.

use super::func;
use super::waits::Waits;
use crate::{Block, BlockType, Instr, Module, WindowsModule};
use std::collections::HashMap;

#[test]
fn p37_loope_and_loopne_jump_when_not_equal_to_zero() {
    let m = Module::Windows(WindowsModule {
        bits: 32,
        ..Default::default()
    });
    let mut blocks = HashMap::new();
    let ret = iced_x86::Decoder::with_ip(32, &[0xc3], 0x1000, 0).decode();
    blocks.insert(
        0x1000,
        Block {
            name: None,
            ty: BlockType::Instrs(vec![Instr {
                ip: m.local_addr(0x1000),
                iced: ret,
                hint: None,
            }]),
        },
    );
    let part = func::partition(&blocks, &HashMap::new(), 0x1000, &[]);
    let mut waits = Waits::new(&m, &part.funcs[0], &part, &blocks);

    let decode = |bits: u32, bytes: &[u8]| {
        iced_x86::Decoder::with_ip(bits, bytes, 0x1000, iced_x86::DecoderOptions::NONE).decode()
    };
    // jcxz, jecxz, jrcxz jump when count == 0 -> Some(true)
    assert_eq!(
        waits.test_equal(&decode(32, &[0x67, 0xe3, 0xfe])),
        Some(true)
    ); // jcxz
    assert_eq!(waits.test_equal(&decode(32, &[0xe3, 0xfe])), Some(true)); // jecxz
    assert_eq!(waits.test_equal(&decode(64, &[0xe3, 0xfe])), Some(true)); // jrcxz
    // loop, loope, loopne jump when count != 0 -> Some(false)
    assert_eq!(waits.test_equal(&decode(32, &[0xe2, 0xfe])), Some(false)); // loop
    assert_eq!(waits.test_equal(&decode(32, &[0xe1, 0xfe])), Some(false)); // loope
    assert_eq!(waits.test_equal(&decode(32, &[0xe0, 0xfe])), Some(false)); // loopne
}
