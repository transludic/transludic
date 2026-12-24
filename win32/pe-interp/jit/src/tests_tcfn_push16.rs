//! tc IR's 16-bit pushes and pops in 32-bit code: push r16 (66 50+rw), push r/m16 (66 ff /6),
//! push imm16 (66 68 iw), push imm8 sign-extended to 16 bits (66 6a ib), pop r16 (66 58+rw),
//! pop r/m16 (66 8f /0). Intel SDM vol. 2B, PUSH and POP, with a 32-bit stack and a 16-bit
//! operand: esp moves by 2 and one word is stored or loaded; `push sp` stores sp as it was
//! before the instruction; an operand addressed through esp is addressed with esp as it was
//! before a push, and as it is after the increment for a pop; `pop sp` loads sp from the word;
//! a 16-bit register destination keeps its upper half; no flag changes.
//! The expected values of the executed cases are this processor's: tests_hostrun runs each
//! body's bytes here, from the guest's registers and with the guest's stack at its own
//! addresses. Only the cases with a call (which pushes 8 bytes in 64-bit code) are reasoned
//! from the manual instead.

use std::cell::RefCell;
use std::collections::HashMap;

use iced_x86::code_asm::*;
use iced_x86::{Code, Decoder, DecoderOptions, Instruction};

use crate::front;
use crate::tests_tcexec_fns::{CODE, DONE, Hooks, Out, SPAN, b, check_both, fun, out};

fn decode(bytes: &[u8]) -> Instruction {
    let i = Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE).decode();
    assert_eq!(i.len(), bytes.len(), "{bytes:x?}");
    i
}

/// The encodings are the 16-bit forms, each moves the stack pointer by 2, and the front end
/// takes them for tc and not for the JIT. The 32-bit forms beside them are taken as before,
/// and a segment register's word push and pop (66 0f a0, 66 0f a1: fs) are not these forms.
#[test]
fn tc_push16_forms() {
    for (bytes, code, step) in [
        (&[0x66, 0x50][..], Code::Push_r16, -2),
        (&[0x66, 0x54], Code::Push_r16, -2),
        (&[0x66, 0xff, 0x34, 0x8a], Code::Push_rm16, -2),
        (&[0x66, 0xff, 0x74, 0x24, 0x02], Code::Push_rm16, -2),
        (&[0x66, 0xff, 0xf1], Code::Push_rm16, -2),
        (&[0x66, 0x68, 0x34, 0x12], Code::Push_imm16, -2),
        (&[0x66, 0x6a, 0x80], Code::Pushw_imm8, -2),
        (&[0x66, 0x58], Code::Pop_r16, 2),
        (&[0x66, 0x5c], Code::Pop_r16, 2),
        (&[0x66, 0x8f, 0x04, 0x24], Code::Pop_rm16, 2),
        (&[0x66, 0x8f, 0x44, 0x24, 0x02], Code::Pop_rm16, 2),
        (&[0x66, 0x8f, 0xc1], Code::Pop_rm16, 2),
    ] {
        let i = decode(bytes);
        assert_eq!(
            (i.code(), i.stack_pointer_increment()),
            (code, step),
            "{bytes:x?}"
        );
        assert!(front::supported(&i), "{bytes:x?}");
        assert!(!front::jit_supported(&i), "{bytes:x?}");
    }
    for bytes in [
        &[0x50][..],
        &[0xff, 0x34, 0x8a],
        &[0x68, 0x34, 0x12, 0, 0],
        &[0x6a, 0x80],
        &[0x58],
        &[0x8f, 0x04, 0x24],
    ] {
        let i = decode(bytes);
        assert_eq!(i.stack_pointer_increment().abs(), 4, "{bytes:x?}");
        assert!(
            front::supported(&i) && front::jit_supported(&i),
            "{bytes:x?}"
        );
    }
    for bytes in [&[0x66, 0x0f, 0xa0][..], &[0x66, 0x0f, 0xa1]] {
        let i = decode(bytes);
        assert_eq!(i.stack_pointer_increment().abs(), 2, "{bytes:x?}");
        assert!(!i.op0_register().is_gpr16(), "{bytes:x?}");
    }
}

/// eax = 0x11223344, ecx = 0x55667788, edx = 0x99aabbcc, ebx = 0xddeeff00 (b8+rd id); the
/// harness starts ebp, esi and edi with nonzero upper halves.
macro_rules! with_regs {
    ($($b:expr),* $(,)?) => {
        &[
            0xb8, 0x44, 0x33, 0x22, 0x11, 0xb9, 0x88, 0x77, 0x66, 0x55, 0xba, 0xcc, 0xbb, 0xaa,
            0x99, 0xbb, 0x00, 0xff, 0xee, 0xdd, $($b),*
        ]
    };
}

/// The bodies. Each is 32-bit code that means the same in 64-bit code (no one-byte inc or
/// dec, no 32-bit push or pop, no absolute address) and uses memory only through esp.
const BODIES: &[(&str, &[u8])] = &[
    // push ax, cx, dx, bx, sp, bp, si, di; then pop into ax, cx, dx, bx, bp, si, di: seven
    // registers get another's word under their own upper half, and sp's word is the stack
    // pointer's low half as it was before `push sp`.
    (
        "every register",
        with_regs![
            0x66, 0x50, 0x66, 0x51, 0x66, 0x52, 0x66, 0x53, 0x66, 0x54, 0x66, 0x55, 0x66, 0x56,
            0x66, 0x57, 0x66, 0x58, 0x66, 0x59, 0x66, 0x5a, 0x66, 0x5b, 0x66, 0x5d, 0x66, 0x5e,
            0x66, 0x5f,
        ],
    ),
    // push sp twice (the first stores the low half of the stack pointer the function was
    // entered with), pop bx.
    ("push sp", &[0x66, 0x54, 0x66, 0x54, 0x66, 0x5b]),
    // push 0x1234; push 0xffc0; pop sp: esp is up by 2 with 0xffc0 as its low half. Then
    // push ax, at the new stack pointer.
    (
        "pop sp",
        with_regs![
            0x66, 0x68, 0x34, 0x12, 0x66, 0x68, 0xc0, 0xff, 0x66, 0x5c, 0x66, 0x50
        ],
    ),
    // push 0x1111; push 0x2222; push word [esp+2] (0x1111, by esp before the push; 0x2222
    // if by esp after it); push word [esp]; push cx by its ff /6 form; pop dx.
    (
        "push from the stack",
        with_regs![
            0x66, 0x68, 0x11, 0x11, 0x66, 0x68, 0x22, 0x22, 0x66, 0xff, 0x74, 0x24, 0x02, 0x66,
            0xff, 0x34, 0x24, 0x66, 0xff, 0xf1, 0x66, 0x5a,
        ],
    ),
    // push 0x1111; push 0x2222; push 0x3333; pop word [esp+2] (0x3333 over 0x1111, by esp
    // after the pop; over 0x2222 if by esp before it); pop word [esp]; pop cx by its 8f /0
    // form.
    (
        "pop to the stack",
        with_regs![
            0x66, 0x68, 0x11, 0x11, 0x66, 0x68, 0x22, 0x22, 0x66, 0x68, 0x33, 0x33, 0x66, 0x8f,
            0x44, 0x24, 0x02, 0x66, 0x8f, 0x04, 0x24, 0x66, 0x8f, 0xc1,
        ],
    ),
    // push 0xabcd; push -128 (66 6a 80: 0xff80); push 127 (0x007f); pop dx, cx, ax.
    (
        "immediates",
        with_regs![
            0x66, 0x68, 0xcd, 0xab, 0x66, 0x6a, 0x80, 0x66, 0x6a, 0x7f, 0x66, 0x5a, 0x66, 0x59,
            0x66, 0x58,
        ],
    ),
    // mov ecx, 5; again: push cx; dec ecx (ff c9); jnz again: five words, esp 10 lower (2
    // mod 4). Then mov eax, [esp] (two of the words) and mov edx, [esp+8] (the first word
    // and the low half of the return address above it).
    (
        "a loop of pushes",
        &[
            0xb9, 0x05, 0x00, 0x00, 0x00, 0x66, 0x51, 0xff, 0xc9, 0x75, 0xfa, 0x8b, 0x04, 0x24,
            0x8b, 0x54, 0x24, 0x08,
        ],
    ),
    // push bx; mov ebx, 0xaabbccdd; pop bx: the saved word under the new upper half.
    (
        "a saved word",
        &[0x66, 0x53, 0xbb, 0xdd, 0xcc, 0xbb, 0xaa, 0x66, 0x5b],
    ),
    // push 0x1234; push 0x5678; mov eax, [esp] (both words); mov ecx, [esp+2] (the older
    // word and half of the return address).
    (
        "a dword over two words",
        &[
            0x66, 0x68, 0x34, 0x12, 0x66, 0x68, 0x78, 0x56, 0x8b, 0x04, 0x24, 0x8b, 0x4c, 0x24,
            0x02,
        ],
    ),
];

/// The bodies decode whole, as 32-bit and as 64-bit code alike.
pub(crate) fn read_alike(bodies: &[(&str, &[u8])]) {
    for (name, body) in bodies {
        let read = |bits: u32| {
            let mut d = Decoder::with_ip(bits, body, 0x1000, DecoderOptions::NONE);
            let mut v = Vec::new();
            while d.can_decode() {
                let i = d.decode();
                assert!(!i.is_invalid(), "{name}");
                v.push((i.mnemonic(), i.len(), i.stack_pointer_increment()));
            }
            v
        };
        assert_eq!(read(32), read(64), "{name}");
    }
}

/// So this processor's run of them is the 32-bit code's.
#[test]
fn the_bodies_read_alike_in_both_modes() {
    read_alike(BODIES);
}

/// Executed, compiled and in the interpreter, against this processor (tests_hostrun
/// check_bodies): the registers, CF PF ZF SF OF, the stack pointer each body leaves and the
/// stack's bytes, the untouched ones beside each pushed word included.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn tc_push16_runs() {
    crate::tests_hostrun::check_bodies("tc_push16_runs", BODIES, 6, 0x8c5);
}

/// What the processor leaves, spelled out for one starting state (the harness's run 0: esp
/// 0xf0000, the stack filled with 0x5a, the return address 0xee000 at esp), so that a wrong
/// helper cannot hide a wrong lowering: the words and where they lie, by the manual.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn the_processor_does_what_the_manual_says() {
    use crate::tests_hostrun::expected;
    use crate::tests_tcexec_fns::{DATA_LEN, STACK, STACK_LO};
    assert_eq!((STACK, DONE), (0xf_0000, 0xe_e000));
    let mut mem = vec![0u8; DATA_LEN as usize];
    mem.extend(std::iter::repeat_n(0x5a, (STACK - STACK_LO) as usize));
    mem.extend(DONE.to_le_bytes());
    // eax, ecx, edx, ebx, esi, edi, esp, ebp.
    let start = ([1, 2, 3, 4, 0xc_0000, 0xc_0100, STACK, 0x0bad_f00d], mem);
    let run = |name: &str| {
        let body = BODIES.iter().find(|(n, _)| *n == name).unwrap().1;
        let (regs, flags, mem) = expected(body, &start);
        let stack = mem[DATA_LEN as usize..].to_vec();
        let esp_after = u32::from_le_bytes(mem[0x1f0..0x1f4].try_into().unwrap());
        (regs, flags, stack, esp_after)
    };
    // The stack's last `n` bytes below the return address.
    let top = |stack: &[u8], n: usize| stack[0x200 - n..0x200].to_vec();
    let (regs, _, stack, esp_after) = run("every register");
    assert_eq!(esp_after, STACK - 2);
    // Pushed: ax 3344, cx 7788, dx bbcc, bx ff00, sp fff8, bp f00d, si 0000, di 0100.
    assert_eq!(
        top(&stack, 16),
        [
            0x00, 0x01, 0x00, 0x00, 0x0d, 0xf0, 0xf8, 0xff, 0x00, 0xff, 0xcc, 0xbb, 0x88, 0x77,
            0x44, 0x33
        ]
    );
    assert_eq!(top(&stack, 18)[..2], [0x5a, 0x5a]);
    // Popped: ax 0100, cx 0000, dx f00d, bx fff8, bp ff00, si bbcc, di 7788.
    assert_eq!(
        regs,
        [
            0x1122_0100,
            0x5566_0000,
            0x99aa_f00d,
            0xddee_fff8,
            0x000c_bbcc,
            0x000c_7788,
            STACK + 4,
            0x0bad_ff00
        ]
    );
    let (regs, _, stack, esp_after) = run("push sp");
    assert_eq!((esp_after, regs[3]), (STACK - 2, 0xfffe));
    assert_eq!(top(&stack, 6), [0x5a, 0x5a, 0xfe, 0xff, 0x00, 0x00]);
    let (_, _, stack, esp_after) = run("pop sp");
    assert_eq!(esp_after, 0xe_ffbe);
    assert_eq!(top(&stack, 2), [0x34, 0x12]);
    assert_eq!(stack[0x1be..0x1c2], [0x44, 0x33, 0x5a, 0x5a]);
    let (regs, _, stack, esp_after) = run("push from the stack");
    assert_eq!((esp_after, regs[2]), (STACK - 8, 0x99aa_7788));
    assert_eq!(
        top(&stack, 10),
        [0x88, 0x77, 0x11, 0x11, 0x11, 0x11, 0x22, 0x22, 0x11, 0x11]
    );
    let (regs, _, stack, esp_after) = run("pop to the stack");
    assert_eq!((esp_after, regs[1]), (STACK, 0x5566_2222));
    assert_eq!(top(&stack, 6), [0x33, 0x33, 0x22, 0x22, 0x22, 0x22]);
    let (regs, _, stack, esp_after) = run("immediates");
    assert_eq!(esp_after, STACK);
    assert_eq!(regs[..3], [0x1122_abcd, 0x5566_ff80, 0x99aa_007f]);
    assert_eq!(
        top(&stack, 8),
        [0x5a, 0x5a, 0x7f, 0x00, 0x80, 0xff, 0xcd, 0xab]
    );
    let (regs, flags, stack, esp_after) = run("a loop of pushes");
    assert_eq!(esp_after, STACK - 10);
    assert_eq!(esp_after % 4, 2);
    assert_eq!(top(&stack, 12), [0x5a, 0x5a, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0]);
    assert_eq!(regs[..3], [0x0002_0001, 0, 0xe000_0005]);
    // dec's last result is 0: ZF and PF set, SF and OF clear; CF as it was.
    assert_eq!(flags & 0x8c5, 0x44);
    let (regs, _, _, esp_after) = run("a saved word");
    assert_eq!((esp_after, regs[3]), (STACK, 0xaabb_0004));
    let (regs, _, _, esp_after) = run("a dword over two words");
    assert_eq!(
        (esp_after, regs[0], regs[1]),
        (STACK - 4, 0x1234_5678, 0xe000_1234)
    );
}

/// A call made with the stack pointer at 2 mod 4, and a callee's dword argument made of two
/// pushed words (the cases the processor's run above cannot hold: a call pushes 8 bytes in
/// 64-bit code). By the manual: `push ax; push 0xaabbccdd; call f; add esp, 6` leaves the
/// dword 4 above the return address for f, which loads it; `push 0x1234; push 0x5678;
/// call f; add esp, 4` leaves 0x12345678 there, the word pushed first in the upper half.
#[test]
fn tc_push16_calls() {
    let callee = || {
        b(|a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.ret()
        })
    };
    let cases = vec![
        fun(
            "a call at 2 mod 4",
            b(|a| {
                a.db(&[0x66, 0x50, 0x68, 0xdd, 0xcc, 0xbb, 0xaa])?;
                a.call(CODE as u64 + SPAN as u64)?;
                a.db(&[0x83, 0xc4, 0x06])?;
                a.ret()
            }),
            vec![callee()],
        ),
        fun(
            "an argument of two words",
            b(|a| {
                a.db(&[0x66, 0x68, 0x34, 0x12, 0x66, 0x68, 0x78, 0x56])?;
                a.call(CODE as u64 + 3 * SPAN as u64)?;
                a.db(&[0x83, 0xc4, 0x04])?;
                a.ret()
            }),
            vec![callee()],
        ),
    ];
    let pre: RefCell<HashMap<usize, [u32; 8]>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut runtime::Context| {
        pre.borrow_mut().insert(k, out(ctx, 0).regs);
    };
    let oracle = |name: &str, k: usize, c: &Out, i: &Out| {
        let mut regs = pre.borrow()[&k];
        regs[0] = if name == "a call at 2 mod 4" {
            0xaabb_ccdd
        } else {
            0x1234_5678
        };
        regs[6] += 4;
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            if o.regs != regs {
                bad.push(format!("{who}: regs {:x?}, not {regs:x?}", o.regs));
            }
            if o.ret != DONE {
                bad.push(format!("{who}: returned to {:#x}", o.ret));
            }
        }
        bad
    };
    check_both(
        "tc_push16_calls",
        &cases,
        6,
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
    );
}
