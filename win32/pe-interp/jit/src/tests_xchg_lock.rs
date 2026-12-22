//! xchg with a memory operand is locked without a LOCK prefix (Intel SDM vol. 2D XCHG: "If a
//! memory operand is referenced, the processor's locking protocol is automatically implemented
//! for the duration of the exchange operation, regardless of the presence or absence of the LOCK
//! prefix"). The JIT lowers xchg as a plain read and write, so a JIT region leaves the memory
//! forms to the interpreter's locked step (issue 2880); tc IR keeps them (Op::Swap under
//! TC_ATOMICS). Register forms touch no memory and stay lowered.

use iced_x86::{Code, Decoder, DecoderOptions, Instruction, MemoryOperand, Register};

use crate::front;

fn decode(bytes: &[u8]) -> Instruction {
    Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE).decode()
}

#[test]
fn jit_leaves_memory_xchg_to_the_interpreter() {
    let mut forms = vec![
        decode(&[0x87, 0x03]),             // xchg [ebx], eax
        decode(&[0x86, 0x0b]),             // xchg [ebx], cl
        decode(&[0x66, 0x87, 0x13]),       // xchg [ebx], dx
        decode(&[0x87, 0x44, 0x8e, 0x04]), // xchg [esi+ecx*4+4], eax
    ];
    // xchg r, [mem]: the decoder always puts the r/m operand first, so build the register-first
    // order directly (supported() admits either order).
    forms.push(
        Instruction::with2(
            Code::Xchg_rm32_r32,
            Register::EAX,
            MemoryOperand::with_base(Register::EBX),
        )
        .unwrap(),
    );
    for i in &forms {
        assert!(front::supported(i), "{:?}: tc IR lowers it", i.code());
        assert!(
            !front::jit_supported(i),
            "{:?}: lowered by the JIT, not atomic",
            i.code()
        );
    }
}

#[test]
fn jit_still_lowers_register_xchg() {
    for bytes in [
        &[0x87, 0xd8][..],   // xchg eax, ebx
        &[0x93],             // xchg ebx, eax (90+r)
        &[0x86, 0xe9],       // xchg cl, ch
        &[0x66, 0x87, 0xda], // xchg dx, bx
    ] {
        let i = decode(bytes);
        assert!(
            front::jit_supported(&i),
            "{:?}: no longer lowered",
            i.code()
        );
    }
}
