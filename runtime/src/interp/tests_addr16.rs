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

/// Bit-string bt/bts/btr/btc with 16-bit addressing wraps the bit-offset word delta at 64 KB
/// before adding the segment base (Intel SDM vol. 1 3.3.6, 3.7.5; vol. 2A BT), in both 32-bit
/// code with a 67h prefix (against the host processor) and 16-bit real mode.
#[test]
fn bit_string_addr16_wraps_at_64k() {
    let _serial = serial();
    let n = native();
    n.thread_segment(BASE);
    let mut ctx = context(&[0xc3]);
    ctx.cpu.regs.fs_base = BASE;
    let pattern: Vec<u8> = (0..SIZE).map(|k| (k * 13 + (k >> 7) + 5) as u8).collect();

    // 16-bit and 32-bit bit strings with 67h addressing: bt, bts, btr, btc [bx], ax / eax.
    let forms: &[(&str, &[u8], &[(u32, u32)])] = &[
        // (bx, ax): negative wrap from 0x0000 -> 0xFFFE, positive wrap from 0xFFFE -> 0x0000
        (
            "bt word ptr [bx], ax",
            &[0x67, 0x66, 0x0f, 0xa3, 0x07],
            &[
                (0x0000, 0xfff0),
                (0x0000, 0xffff),
                (0xfffe, 16),
                (0xfff0, 32),
            ],
        ),
        (
            "bts word ptr [bx], ax",
            &[0x67, 0x66, 0x0f, 0xab, 0x07],
            &[(0x0000, 0xfff0), (0xfffe, 16), (0x0002, 0xffe0)],
        ),
        (
            "btr word ptr [bx], ax",
            &[0x67, 0x66, 0x0f, 0xb3, 0x07],
            &[(0x0000, 0xfff0), (0xfffe, 16)],
        ),
        (
            "btc word ptr [bx], ax",
            &[0x67, 0x66, 0x0f, 0xbb, 0x07],
            &[(0x0000, 0xfff0), (0xfffe, 16)],
        ),
        (
            "bt dword ptr [bx], eax",
            &[0x67, 0x0f, 0xa3, 0x07],
            &[(0x0000, (-32i32) as u32), (0xfffc, 32)],
        ),
        (
            "btc dword ptr [bx], eax",
            &[0x67, 0x0f, 0xbb, 0x07],
            &[(0x0000, (-32i32) as u32), (0xfffc, 32)],
        ),
    ];

    for &(name, bytes, cases) in forms {
        for &(bx, ax) in cases {
            let regs = [ax, 0, 0, bx, STACK, 0, 0, 0];
            let (code, i) = with_prefix(0x64, bytes);
            let (native_code, _) = with_prefix(0x65, bytes);
            n.put(INS, &native_code);
            n.pad(INS + native_code.len() as u32);
            n.put(BASE, &pattern);
            let want = n.run(INS, regs, 0);
            assert_eq!(
                want.pc,
                INS + code.len() as u32,
                "{name} bx={bx:#x} ax={ax:#x}"
            );

            let r = &mut ctx.cpu.regs;
            [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = regs;
            ctx.cpu.flags = crate::Flags::empty();
            ctx.memory[BASE..][..SIZE as usize].copy_from_slice(&pattern);
            step(&mut ctx, &i);
            assert_eq!(
                ctx.cpu.flags.contains(crate::Flags::CF),
                want.flags & 1 != 0,
                "{name} CF bx={bx:#x} ax={ax:#x}"
            );
            assert!(
                ctx.memory[BASE..][..SIZE as usize] == n.get(BASE, SIZE as usize)[..],
                "{name} mem bx={bx:#x} ax={ax:#x}"
            );
        }
    }

    // Real mode (16-bit addressing, DS = 0x1000 -> base 0x10000):
    // [bx] at 0x0000 with ax = -16 reads [0x1FFFE..0x1FFFF] bit 0 (not 0x0FFFE);
    // [bx] at 0xFFFE with ax = 16 reads [0x10000..0x10001] bit 0 (not 0x20000).
    let mut rm = context(&[0xc3]);
    rm.cpu.real_mode = true;
    rm.cpu.regs.ds = 0x1000;
    rm.memory.write::<u16>(0x1_fffe, 0x0001);
    rm.memory.write::<u16>(0x0_fffe, 0x0000);
    rm.memory.write::<u16>(0x1_0000, 0x0001);
    rm.memory.write::<u16>(0x2_0000, 0x0000);

    let rm_bt = Decoder::with_ip(16, &[0x0f, 0xa3, 0x07], 0x100, DecoderOptions::NONE).decode();
    rm.cpu.regs.ebx = 0x0000;
    rm.cpu.regs.eax = 0xfff0; // -16
    step(&mut rm, &rm_bt);
    assert!(rm.cpu.flags.contains(crate::Flags::CF));

    rm.cpu.flags = crate::Flags::empty();
    rm.cpu.regs.ebx = 0xfffe;
    rm.cpu.regs.eax = 16;
    step(&mut rm, &rm_bt);
    assert!(rm.cpu.flags.contains(crate::Flags::CF));

    // Locked bts in real mode also wraps at 64 KB.
    let rm_lock_bts =
        Decoder::with_ip(16, &[0xf0, 0x0f, 0xab, 0x07], 0x100, DecoderOptions::NONE).decode();
    rm.memory.write::<u16>(0x1_fffe, 0x0000);
    rm.cpu.regs.ebx = 0x0000;
    rm.cpu.regs.eax = 0xfff0;
    assert!(super::isa::locked_step_any(&mut rm, &rm_lock_bts));
    assert_eq!(rm.memory.read::<u16>(0x1_fffe), 0x0001);
    assert_eq!(rm.memory.read::<u16>(0x0_fffe), 0x0000);
}
