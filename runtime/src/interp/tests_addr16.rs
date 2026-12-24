//! 16-bit addressing in 32-bit code (the 67h prefix) against this processor: the offset wraps at
//! 64K before the segment's base is added (Intel SDM vol. 1 3.3.6, 3.7.5). The interpreter used
//! to wrap it for lea only.
//!
//! Without a base a wrapped address is below 64K, which a Linux process can't map, so the
//! operands are in a segment with one: GS on the processor (`thread_segment`; FS is the
//! process's own there), FS in the interpreter, whose base every build has.

use iced_x86::{Decoder, DecoderOptions, Instruction, Register};

use super::isa::{Dec, Pre, ea, ea_any, step};
use super::tests::{context, serial};
use super::tests_step_native32::native;

const INS: u32 = 0x1_2000;
/// The segment's base; the bytes compared are the 64K after it, which the harness, the
/// instruction and the stack aren't in.
const BASE: u32 = 0x3_0000;
const SIZE: u32 = 0x1_0000;
const STACK: u32 = 0x7_ff00;
/// Leaves room for a dword below 64K: what an operand that crosses it does is another question.
const LAST: u32 = 0xfffc;

/// The instruction after its segment prefix.
const CASES: &[(&str, &[u8])] = &[
    ("mov eax, [bx+si]", &[0x67, 0x8b, 0x00]),
    ("mov eax, [bp+di+7fh]", &[0x67, 0x8b, 0x43, 0x7f]),
    ("mov eax, [di-80h]", &[0x67, 0x8b, 0x45, 0x80]),
    ("mov eax, [bx+9000h]", &[0x67, 0x8b, 0x87, 0x00, 0x90]),
    ("mov eax, [1234h]", &[0x67, 0x8b, 0x06, 0x34, 0x12]),
    ("mov eax, [1234h] (moffs)", &[0x67, 0xa1, 0x34, 0x12]),
    ("mov [bx+si+7000h], ecx", &[0x67, 0x89, 0x88, 0x00, 0x70]),
    ("add [bp+si+8000h], cl", &[0x67, 0x00, 0x8a, 0x00, 0x80]),
    ("inc word ptr [bx+di]", &[0x66, 0x67, 0xff, 0x01]),
    ("lea eax, [bx+si+7000h]", &[0x67, 0x8d, 0x80, 0x00, 0x70]),
];

fn with_prefix(prefix: u8, bytes: &[u8]) -> (Vec<u8>, Instruction) {
    let b = [&[prefix][..], bytes].concat();
    let i = Decoder::with_ip(32, &b, INS as u64, DecoderOptions::NONE).decode();
    assert_eq!((i.is_invalid(), i.len()), (false, b.len()), "{b:02x?}");
    (b, i)
}

#[test]
fn offsets_wrap_as_on_the_processor() {
    let _serial = serial();
    let n = native();
    n.thread_segment(BASE);
    let mut ctx = context(&[0xc3]);
    ctx.cpu.regs.fs_base = BASE;
    let pattern: Vec<u8> = (0..SIZE).map(|k| (k * 7 + (k >> 8) + 3) as u8).collect();
    // The registers an address is made of: small, about 32K, near 64K, and with high halves
    // that must not count.
    let values = [0x20u32, 0x7ff0, 0x8010, 0xffe0, 0x5_0040, 0xffff_9000];
    let (mut wrapped, mut ran) = (0, 0);
    for (name, bytes) in CASES {
        for (k, a) in values.iter().enumerate() {
            for b in &values[k..] {
                // eax ecx edx ebx esp ebp esi edi
                let regs = [1, 0x1122_3344, 3, *a, STACK, *a, *b, *b];
                let (code, i) = with_prefix(0x64, bytes);
                let r = &mut ctx.cpu.regs;
                [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = regs;
                let pre = Pre::new(&i);
                let dec = Dec {
                    instr: &i,
                    pre: &pre,
                };
                let at = ea(&ctx, &dec);
                assert_eq!(at, ea_any(&ctx, &i), "{name}: the two paths differ");
                if at.wrapping_sub(BASE) > LAST && at.wrapping_sub(BASE) < SIZE {
                    continue;
                }
                let what = format!("{name} from {a:#x}, {b:#x} (address {at:#x})");
                let (native_code, _) = with_prefix(0x65, bytes);
                n.put(INS, &native_code);
                n.pad(INS + native_code.len() as u32);
                n.put(BASE, &pattern);
                let want = n.run(INS, regs, 0);
                assert_eq!(want.pc, INS + code.len() as u32, "{what}");

                ctx.memory[BASE..][..SIZE as usize].copy_from_slice(&pattern);
                step(&mut ctx, &i);
                let r = &ctx.cpu.regs;
                let got = [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi];
                assert_eq!(got, want.regs, "{what}: registers");
                assert!(
                    ctx.memory[BASE..][..SIZE as usize] == n.get(BASE, SIZE as usize)[..],
                    "{what}: memory"
                );
                ran += 1;
                // The address without the wrap: base, index and displacement as 16-bit words.
                let word = |r: Register| match r {
                    Register::BX | Register::BP => *a & 0xffff,
                    Register::SI | Register::DI => *b & 0xffff,
                    _ => 0,
                };
                let sum = word(i.memory_base())
                    + word(i.memory_index())
                    + (i.memory_displacement32() & 0xffff);
                wrapped += (sum > 0xffff) as u32;
            }
        }
    }
    // Not vacuous: many of the addresses only fit after the wrap.
    assert!(ran > 100 && wrapped > 20, "{ran} runs, {wrapped} wrapped");
}
