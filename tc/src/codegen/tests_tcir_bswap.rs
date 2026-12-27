//! tc IR translation of bswap (Intel SDM vol. 2A BSWAP: 0f c8+rd reverses the bytes of a
//! 32-bit register; with a 16-bit register, 66 0f c8+rd, the result is undefined). The IR
//! takes the 32-bit form and refuses the 16-bit one.

use super::CodeGen;
use crate::{EntryPoint, Gather, IP, Module, State, WindowsModule};
use iced_x86::Mnemonic;

/// `<op>; ret` at 0x1000, discovered as tc does: whether it lowers to IR or why it does not.
pub(super) fn translated(op: &[u8]) -> Translated {
    translated_in(op, false)
}

pub(super) type Translated = Result<(), (&'static str, Option<(u32, Mnemonic)>)>;

/// `translated` in a Windows module or a flat DOS one.
pub(super) fn translated_in(op: &[u8], flat_dos: bool) -> Translated {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            entry_point: 0x1000,
            code_memory: 0x1000..0x2000,
            flat_dos,
            ..Default::default()
        }),
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    state.mem.write_bytes(0x1000, op);
    state.mem.write_bytes(0x1000 + op.len() as u32, &[0xc3]);
    state.gather(Gather {
        entry_points: vec![EntryPoint::Single(IP::Flat(0x1000))],
        ..Default::default()
    });
    let part = super::func::partition(&state.blocks, &state.jump_targets, 0x1000, &state.entries);
    let f = part
        .funcs
        .iter()
        .find(|f| f.entry == 0x1000)
        .expect("the function at 0x1000");
    let cg = CodeGen::new(&state, false, false, false);
    cg.try_ir(f, &part, &state.blocks).map(|_| ())
}

/// `bswap r32; ret` is lowered for each register number; `bswap r16; ret` is refused.
#[test]
fn the_ir_takes_bswap_of_a_32_bit_register_only() {
    for n in 0..8u8 {
        assert_eq!(translated(&[0x0f, 0xc8 + n]), Ok(()), "register {n}");
        assert_eq!(
            translated(&[0x66, 0x0f, 0xc8 + n]).map_err(|(_, at)| at),
            Err(Some((0x1000, Mnemonic::Bswap))),
            "16-bit register {n}"
        );
    }
}
