//! xchg with a memory operand is locked without a LOCK prefix (Intel SDM vol. 2D XCHG: "If a
//! memory operand is referenced, the processor's locking protocol is automatically implemented
//! for the duration of the exchange operation, regardless of the presence or absence of the LOCK
//! prefix"). The JIT lowers xchg as a plain read and write, so a JIT region leaves the memory
//! forms to the interpreter's locked step (issue 2880); tc IR keeps them (Op::Swap under
//! TC_ATOMICS). Register forms touch no memory and stay lowered.
//!
//! The same holds for every lock-prefixed form and for mfence: tc IR lowers them, the JIT has
//! neither the atomic operation nor the fence, so it leaves them to the interpreter. The litmus
//! suite's JIT row (runtime/litmus/README.md) rests on these answers.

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

/// With a lock prefix, xchg is the same operation, and tc IR lowers it alike.
#[test]
fn jit_leaves_lock_xchg_to_the_interpreter() {
    for bytes in [
        &[0xf0, 0x87, 0x03][..],   // lock xchg [ebx], eax
        &[0xf0, 0x86, 0x0b],       // lock xchg [ebx], cl
        &[0xf0, 0x66, 0x87, 0x13], // lock xchg [ebx], dx
    ] {
        let i = decode(bytes);
        assert!(i.has_lock_prefix());
        assert!(front::supported(&i), "{:?}: tc IR lowers it", i.code());
        assert!(!front::jit_supported(&i), "{:?}: lowered", i.code());
    }
    // lock xchg ebx, eax: #UD.
    let i = Decoder::with_ip(
        32,
        &[0xf0, 0x87, 0xc3],
        0x1000,
        DecoderOptions::NO_INVALID_CHECK,
    )
    .decode();
    assert!(i.has_lock_prefix());
    assert!(!front::supported(&i));
}

/// Each lock-prefixed form `supported` takes, in each operand size it has.
#[test]
fn jit_leaves_locked_ops_to_the_interpreter() {
    use iced_x86::Mnemonic::*;
    // The dword forms, on [ebx]. The byte form's opcode is one less (0x80 for 0x83).
    let forms: &[(iced_x86::Mnemonic, &[u8])] = &[
        (Add, &[0x01, 0x03]),           // lock add [ebx], eax
        (Add, &[0x83, 0x03, 1]),        // lock add dword [ebx], 1
        (Or, &[0x09, 0x03]),            // lock or [ebx], eax
        (Or, &[0x83, 0x0b, 1]),         // lock or dword [ebx], 1
        (And, &[0x21, 0x03]),           // lock and [ebx], eax
        (And, &[0x83, 0x23, 1]),        // lock and dword [ebx], 1
        (Sub, &[0x29, 0x03]),           // lock sub [ebx], eax
        (Sub, &[0x83, 0x2b, 1]),        // lock sub dword [ebx], 1
        (Xor, &[0x31, 0x03]),           // lock xor [ebx], eax
        (Xor, &[0x83, 0x33, 1]),        // lock xor dword [ebx], 1
        (Inc, &[0xff, 0x03]),           // lock inc dword [ebx]
        (Dec, &[0xff, 0x0b]),           // lock dec dword [ebx]
        (Xadd, &[0x0f, 0xc1, 0x03]),    // lock xadd [ebx], eax
        (Cmpxchg, &[0x0f, 0xb1, 0x0b]), // lock cmpxchg [ebx], ecx
    ];
    let mut all = vec![(Cmpxchg8b, vec![0xf0, 0x0f, 0xc7, 0x0b])]; // lock cmpxchg8b [ebx]
    for &(m, bytes) in forms {
        let mut byte = bytes.to_vec();
        let op = (bytes[0] == 0x0f) as usize;
        byte[op] = if bytes[op] == 0x83 {
            0x80
        } else {
            bytes[op] - 1
        };
        all.push((m, [&[0xf0], bytes].concat()));
        all.push((m, [&[0xf0, 0x66], bytes].concat()));
        all.push((m, [&[0xf0], &byte[..]].concat()));
    }
    for (m, bytes) in &all {
        let i = decode(bytes);
        assert_eq!((i.mnemonic(), i.len()), (*m, bytes.len()), "{bytes:02x?}");
        assert!(i.has_lock_prefix());
        assert!(front::supported(&i), "{:?}: tc IR lowers it", i.code());
        assert!(
            !front::jit_supported(&i),
            "lock {:?}: lowered by the JIT, not atomic",
            i.code()
        );
    }
}

#[test]
fn jit_leaves_mfence_to_the_interpreter() {
    let i = decode(&[0x0f, 0xae, 0xf0]);
    assert_eq!(i.code(), Code::Mfence);
    assert!(front::supported(&i), "tc IR lowers it");
    assert!(
        !front::jit_supported(&i),
        "lowered by the JIT, whose code has no fence"
    );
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
