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

fn decode32(bytes: &[u8]) -> Instruction {
    let i = Decoder::with_ip(32, bytes, INS as u64, DecoderOptions::NONE).decode();
    assert_eq!(
        (i.is_invalid(), i.len()),
        (false, bytes.len()),
        "{bytes:02x?}"
    );
    i
}

/// E4.2: `FS:` segment override honors `fs_base` on MOVS, REP MOVS, LODS, CMPS, and XLATB
/// (including `67` 16-bit addressing on XLATB), while STOS and SCAS always address ES.
#[test]
fn fs_override_on_strings_and_xlat() {
    let _serial = serial();
    let mut ctx = context(&[0xc3]);
    let fs_base = 0x2_0000u32;
    let dst_base = 0x3_0000u32;
    ctx.cpu.regs.fs_base = fs_base;
    ctx.cpu.regs.fs = 0x3b;
    ctx.cpu.regs.ds = 0x23;
    ctx.cpu.regs.es = 0x23;
    ctx.cpu.flags.remove(crate::Flags::DF);

    // Put distinct data at fs_base + 0..0x20 and at dst_base..dst_base+0x20.
    ctx.memory.write::<u32>(fs_base + 0, 0xcafe_babe);
    ctx.memory.write::<u32>(fs_base + 4, 0xdead_beef);
    ctx.memory.write::<u32>(fs_base + 8, 0x1122_3344);
    // Ensure linear 0x1000.. has different bytes so ignoring fs_base would read wrong values.
    ctx.memory.write::<u32>(0x1000, 0x9999_9999);

    // 1. fs: lodsd (64 AD), fs: lodsw (64 66 AD), fs: lodsb (64 AC)
    ctx.cpu.regs.esi = 0;
    ctx.cpu.regs.eax = 0;
    step(&mut ctx, &decode32(&[0x64, 0xad]));
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.esi), (0xcafe_babe, 4));

    ctx.cpu.regs.eax = 0x5555_0000;
    step(&mut ctx, &decode32(&[0x64, 0x66, 0xad]));
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.esi), (0x5555_beef, 6));

    ctx.cpu.regs.eax = 0x5555_aa00;
    step(&mut ctx, &decode32(&[0x64, 0xac]));
    assert_eq!((ctx.cpu.regs.eax, ctx.cpu.regs.esi), (0x5555_aaad, 7));

    // 2. fs: rep lodsd (64 F3 AD)
    ctx.cpu.regs.esi = 0;
    ctx.cpu.regs.ecx = 3;
    step(&mut ctx, &decode32(&[0x64, 0xf3, 0xad]));
    assert_eq!(
        (ctx.cpu.regs.eax, ctx.cpu.regs.esi, ctx.cpu.regs.ecx),
        (0x1122_3344, 12, 0)
    );

    // 3. fs: movsb/w/d (64 A4 / 64 66 A5 / 64 A5)
    ctx.memory.write::<u32>(dst_base, 0);
    ctx.memory.write::<u32>(dst_base + 4, 0);
    ctx.cpu.regs.esi = 0;
    ctx.cpu.regs.edi = dst_base;
    step(&mut ctx, &decode32(&[0x64, 0xa5])); // fs: movsd
    assert_eq!(ctx.memory.read::<u32>(dst_base), 0xcafe_babe);
    assert_eq!((ctx.cpu.regs.esi, ctx.cpu.regs.edi), (4, dst_base + 4));

    step(&mut ctx, &decode32(&[0x64, 0x66, 0xa5])); // fs: movsw
    assert_eq!(ctx.memory.read::<u16>(dst_base + 4), 0xbeef);
    step(&mut ctx, &decode32(&[0x64, 0xa4])); // fs: movsb
    assert_eq!(ctx.memory.read::<u8>(dst_base + 6), 0xad);

    // 4. fs: rep movsd (64 F3 A5) — both bulk path (disjoint) and element fallback (smear overlap)
    ctx.memory.write::<u32>(dst_base + 0x100, 0);
    ctx.memory.write::<u32>(dst_base + 0x104, 0);
    ctx.memory.write::<u32>(dst_base + 0x108, 0);
    ctx.cpu.regs.esi = 0;
    ctx.cpu.regs.edi = dst_base + 0x100;
    ctx.cpu.regs.ecx = 3;
    step(&mut ctx, &decode32(&[0x64, 0xf3, 0xa5]));
    assert_eq!(ctx.memory.read::<u32>(dst_base + 0x100), 0xcafe_babe);
    assert_eq!(ctx.memory.read::<u32>(dst_base + 0x104), 0xdead_beef);
    assert_eq!(ctx.memory.read::<u32>(dst_base + 0x108), 0x1122_3344);
    assert_eq!(
        (ctx.cpu.regs.esi, ctx.cpu.regs.edi, ctx.cpu.regs.ecx),
        (12, dst_base + 0x10c, 0)
    );

    // Overlapping smear through fs_base (d = fs_base + 4, s = fs_base + 0 -> repeats first dword)
    ctx.cpu.regs.esi = 0;
    ctx.cpu.regs.edi = fs_base + 4;
    ctx.cpu.regs.ecx = 2;
    step(&mut ctx, &decode32(&[0x64, 0xf3, 0xa5]));
    assert_eq!(ctx.memory.read::<u32>(fs_base + 4), 0xcafe_babe);
    assert_eq!(ctx.memory.read::<u32>(fs_base + 8), 0xcafe_babe);
    assert_eq!(
        (ctx.cpu.regs.esi, ctx.cpu.regs.edi, ctx.cpu.regs.ecx),
        (8, fs_base + 12, 0)
    );
    // Restore fs_base + 4..12
    ctx.memory.write::<u32>(fs_base + 4, 0xdead_beef);
    ctx.memory.write::<u32>(fs_base + 8, 0x1122_3344);

    // 5. fs: cmpsd / repe cmpsd (64 A7 / 64 F3 A7)
    ctx.memory.write::<u32>(dst_base + 0x200, 0xcafe_babe);
    ctx.memory.write::<u32>(dst_base + 0x204, 0xdead_beef);
    ctx.memory.write::<u32>(dst_base + 0x208, 0x0000_0000);
    ctx.cpu.regs.esi = 0;
    ctx.cpu.regs.edi = dst_base + 0x200;
    ctx.cpu.regs.ecx = 3;
    step(&mut ctx, &decode32(&[0x64, 0xf3, 0xa7])); // repe cmpsd
    assert!(!ctx.cpu.flags.contains(crate::Flags::ZF));
    assert_eq!(
        (ctx.cpu.regs.esi, ctx.cpu.regs.edi, ctx.cpu.regs.ecx),
        (12, dst_base + 0x20c, 0)
    );

    // 6. fs: stosd (64 AB) and fs: scasd (64 AF) MUST ignore FS: and address ES:[EDI]
    ctx.memory.write::<u32>(fs_base + 0x300, 0x7777_7777);
    ctx.memory.write::<u32>(dst_base + 0x300, 0x8888_8888);
    ctx.cpu.regs.eax = 0x1234_5678;
    ctx.cpu.regs.edi = dst_base + 0x300;
    step(&mut ctx, &decode32(&[0x64, 0xab]));
    assert_eq!(ctx.memory.read::<u32>(dst_base + 0x300), 0x1234_5678);
    assert_eq!(ctx.memory.read::<u32>(fs_base + 0x300), 0x7777_7777);

    ctx.cpu.regs.edi = dst_base + 0x300;
    step(&mut ctx, &decode32(&[0x64, 0xaf]));
    assert!(ctx.cpu.flags.contains(crate::Flags::ZF));

    // 7. fs: xlatb (64 D7) and fs: addr16 xlatb (64 67 D7, wrapping [bx + al] at 16 bits)
    ctx.memory.write::<u8>(fs_base + 0x105, 0x42);
    ctx.memory.write::<u8>(fs_base + 0x0003, 0x9d);
    ctx.cpu.regs.ebx = 0x100;
    ctx.cpu.regs.eax = 0xabcd_ef05;
    step(&mut ctx, &decode32(&[0x64, 0xd7]));
    assert_eq!(ctx.cpu.regs.eax, 0xabcd_ef42);

    // addr16 wrap: EBX = 0x5555_FFFE, AL = 5 -> (0xFFFE + 5) & 0xFFFF = 0x0003
    ctx.cpu.regs.ebx = 0x5555_fffe;
    ctx.cpu.regs.eax = 0x1234_5605;
    step(&mut ctx, &decode32(&[0x64, 0x67, 0xd7]));
    assert_eq!(ctx.cpu.regs.eax, 0x1234_569d);

    // Compare 64 67 D7 against the real x86 processor (GS on host <-> FS in interpreter).
    let n = native();
    n.thread_segment(BASE);
    ctx.cpu.regs.fs_base = BASE;
    let pattern: Vec<u8> = (0..SIZE).map(|k| (k * 13 + (k >> 8) + 5) as u8).collect();
    ctx.memory[BASE..][..SIZE as usize].copy_from_slice(&pattern);
    for (ebx_v, al_v) in [
        (0x1234_fffe_u32, 5u8),
        (0xabcd_0010, 0xf0),
        (0xdead_ffff, 1),
    ] {
        let regs = [0x1122_3300 | al_v as u32, 0, 0, ebx_v, STACK, 0, 0, 0];
        let (code, i) = with_prefix(0x64, &[0x67, 0xd7]);
        let (native_code, _) = with_prefix(0x65, &[0x67, 0xd7]);
        n.put(INS, &native_code);
        n.pad(INS + native_code.len() as u32);
        n.put(BASE, &pattern);
        let want = n.run(INS, regs, 0);
        assert_eq!(want.pc, INS + code.len() as u32);
        let r = &mut ctx.cpu.regs;
        [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = regs;
        step(&mut ctx, &i);
        assert_eq!(ctx.cpu.regs.eax, want.regs[0]);
    }
}

#[cfg(feature = "seg-bases")]
#[test]
fn seg_bases_and_fs_base_on_strings_and_xlat() {
    let _serial = serial();
    let mut ctx = context(&[0xc3]);
    let fs_sel = 0x0040u16;
    let ds_sel = 0x0048u16;
    let es_sel = 0x0050u16;
    let fs_dos_base = 0x2_0000u32;
    let fs_win_base = 0x2_4000u32;
    let ds_dos_base = 0x2_8000u32;
    let es_dos_base = 0x2_c000u32;
    crate::dos::set_seg_base(fs_sel, fs_dos_base);
    crate::dos::set_seg_base(ds_sel, ds_dos_base);
    crate::dos::set_seg_base(es_sel, es_dos_base);

    ctx.cpu.regs.fs = fs_sel;
    ctx.cpu.regs.ds = ds_sel;
    ctx.cpu.regs.es = es_sel;
    ctx.cpu.flags.remove(crate::Flags::DF);

    ctx.memory.write::<u32>(fs_dos_base + 0x10, 0x1111_2222);
    ctx.memory.write::<u32>(fs_win_base + 0x10, 0x3333_4444);
    ctx.memory.write::<u32>(ds_dos_base + 0x10, 0x5555_6666);

    // fs_base == 0: FS: falls back to seg_base_of(fs)
    ctx.cpu.regs.fs_base = 0;
    ctx.cpu.regs.esi = 0x10;
    step(&mut ctx, &decode32(&[0x64, 0xad])); // fs: lodsd
    assert_eq!(ctx.cpu.regs.eax, 0x1111_2222);

    // fs_base != 0: FS: prefers fs_base over seg_base_of(fs)
    ctx.cpu.regs.fs_base = fs_win_base;
    ctx.cpu.regs.esi = 0x10;
    step(&mut ctx, &decode32(&[0x64, 0xad])); // fs: lodsd
    assert_eq!(ctx.cpu.regs.eax, 0x3333_4444);

    // DS: uses seg_base_of(ds), ES: uses seg_base_of(es)
    ctx.memory.write::<u32>(es_dos_base + 0x20, 0);
    ctx.cpu.regs.esi = 0x10;
    ctx.cpu.regs.edi = 0x20;
    ctx.cpu.regs.ecx = 1;
    step(&mut ctx, &decode32(&[0xf3, 0xa5])); // rep movsd ds:[esi] -> es:[edi]
    assert_eq!(ctx.memory.read::<u32>(es_dos_base + 0x20), 0x5555_6666);

    // fs: xlatb with fs_base != 0 vs fs_base == 0
    ctx.memory.write::<u8>(fs_dos_base + 0x15, 0xaa);
    ctx.memory.write::<u8>(fs_win_base + 0x15, 0xbb);
    ctx.cpu.regs.ebx = 0x10;
    ctx.cpu.regs.eax = 5;
    step(&mut ctx, &decode32(&[0x64, 0xd7]));
    assert_eq!(ctx.cpu.regs.get_al(), 0xbb);
    ctx.cpu.regs.fs_base = 0;
    ctx.cpu.regs.eax = 5;
    step(&mut ctx, &decode32(&[0x64, 0xd7]));
    assert_eq!(ctx.cpu.regs.get_al(), 0xaa);

    crate::dos::set_seg_base(fs_sel, 0);
    crate::dos::set_seg_base(ds_sel, 0);
    crate::dos::set_seg_base(es_sel, 0);
}

/// E4.1: 16-bit string addressing (`67` prefix) in 32-bit mode uses CX/SI/DI, wraps SI/DI at
/// 16 bits while preserving upper halves of ECX/ESI/EDI, treats CX == 0 as a no-op preserving
/// flags, and honors segment overrides (including FS:) on the source while keeping ES on dest.
#[test]
fn addr16_string_instructions() {
    let _serial = serial();
    let mut ctx = context(&[0xc3]);
    ctx.memory.null_page = false;
    ctx.cpu.regs.fs_base = 0x2_0000;
    ctx.cpu.flags.remove(crate::Flags::DF);

    // 1. CX == 0 with nonzero upper ECX: 0 iterations, flags and memory unchanged.
    let saved_flags = crate::Flags::CF | crate::Flags::ZF | crate::Flags::SF | crate::Flags::PF;
    ctx.memory.write::<u32>(0x1000, 0x1122_3344);
    ctx.memory.write::<u32>(0x2000, 0x5566_7788);
    for bytes in [
        &[0x67, 0xf3, 0xa4][..], // addr16 rep movsb
        &[0x67, 0xf3, 0xab][..], // addr16 rep stosd
        &[0x67, 0xf3, 0xad][..], // addr16 rep lodsd
        &[0x67, 0xf3, 0xa7][..], // addr16 repe cmpsd
        &[0x67, 0xf2, 0xae][..], // addr16 repne scasb
    ] {
        ctx.cpu.regs.ecx = 0x0001_0000;
        ctx.cpu.regs.esi = 0x0002_1000;
        ctx.cpu.regs.edi = 0x0003_2000;
        ctx.cpu.regs.eax = 0xdead_beef;
        ctx.cpu.flags = saved_flags;
        step(&mut ctx, &decode32(bytes));
        assert_eq!(ctx.cpu.regs.ecx, 0x0001_0000, "{bytes:02x?}");
        assert_eq!(ctx.cpu.regs.esi, 0x0002_1000, "{bytes:02x?}");
        assert_eq!(ctx.cpu.regs.edi, 0x0003_2000, "{bytes:02x?}");
        assert_eq!(ctx.cpu.regs.eax, 0xdead_beef, "{bytes:02x?}");
        assert_eq!(ctx.cpu.flags, saved_flags, "{bytes:02x?}");
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0x5566_7788, "{bytes:02x?}");
    }

    // 2. 67 F3 A4 (addr16 rep movsb) with SI wrapping 0xFFFF -> 0x0000 and upper halves kept.
    ctx.memory.write::<u8>(0xffff, 0xaa);
    ctx.memory.write::<u8>(0x0000, 0xbb);
    ctx.memory.write::<u8>(0x2000, 0);
    ctx.memory.write::<u8>(0x2001, 0);
    ctx.cpu.flags.remove(crate::Flags::DF);
    ctx.cpu.regs.ecx = 0x0001_0002;
    ctx.cpu.regs.esi = 0x0002_ffff;
    ctx.cpu.regs.edi = 0x0003_2000;
    step(&mut ctx, &decode32(&[0x67, 0xf3, 0xa4]));
    assert_eq!(ctx.memory.read::<u8>(0x2000), 0xaa);
    assert_eq!(ctx.memory.read::<u8>(0x2001), 0xbb);
    assert_eq!(ctx.cpu.regs.ecx, 0x0001_0000);
    assert_eq!(ctx.cpu.regs.esi, 0x0002_0001);
    assert_eq!(ctx.cpu.regs.edi, 0x0003_2002);

    // 3. DF = 1 wrap: 0x0000 -> 0xFFFF on 67 F3 A4 (addr16 rep movsb) and DI wrap.
    ctx.memory.write::<u8>(0x3000, 0x11);
    ctx.memory.write::<u8>(0x2fff, 0x22);
    ctx.memory.write::<u8>(0x0000, 0);
    ctx.memory.write::<u8>(0xffff, 0);
    ctx.cpu.flags.insert(crate::Flags::DF);
    ctx.cpu.regs.ecx = 0xabcd_0002;
    ctx.cpu.regs.esi = 0x1234_3000;
    ctx.cpu.regs.edi = 0x5678_0000;
    step(&mut ctx, &decode32(&[0x67, 0xf3, 0xa4]));
    assert_eq!(ctx.memory.read::<u8>(0x0000), 0x11);
    assert_eq!(ctx.memory.read::<u8>(0xffff), 0x22);
    assert_eq!(ctx.cpu.regs.ecx, 0xabcd_0000);
    assert_eq!(ctx.cpu.regs.esi, 0x1234_2ffe);
    assert_eq!(ctx.cpu.regs.edi, 0x5678_fffe);
    ctx.cpu.flags.remove(crate::Flags::DF);

    // 4. 67 F3 AA / 67 66 F3 AB / 67 F3 AB (addr16 rep stosb/w/d)
    ctx.memory.write::<u32>(0x4000, 0);
    ctx.memory.write::<u32>(0x4004, 0);
    ctx.cpu.regs.eax = 0x1234_5678;
    ctx.cpu.regs.ecx = 0x9999_0002;
    ctx.cpu.regs.edi = 0x8888_4000;
    step(&mut ctx, &decode32(&[0x67, 0xf3, 0xab])); // addr16 rep stosd
    assert_eq!(ctx.memory.read::<u32>(0x4000), 0x1234_5678);
    assert_eq!(ctx.memory.read::<u32>(0x4004), 0x1234_5678);
    assert_eq!(ctx.cpu.regs.ecx, 0x9999_0000);
    assert_eq!(ctx.cpu.regs.edi, 0x8888_4008);

    // 67 F3 AA with DI wrap 0xFFFF -> 0x0000
    ctx.memory.write::<u8>(0xffff, 0);
    ctx.memory.write::<u8>(0x0000, 0);
    ctx.cpu.regs.eax = 0x5a;
    ctx.cpu.regs.ecx = 0x4321_0002;
    ctx.cpu.regs.edi = 0x7777_ffff;
    step(&mut ctx, &decode32(&[0x67, 0xf3, 0xaa]));
    assert_eq!(ctx.memory.read::<u8>(0xffff), 0x5a);
    assert_eq!(ctx.memory.read::<u8>(0x0000), 0x5a);
    assert_eq!(ctx.cpu.regs.ecx, 0x4321_0000);
    assert_eq!(ctx.cpu.regs.edi, 0x7777_0001);

    // 5. 67 AC / 67 66 AD / 67 AD (addr16 lodsb/w/d) and 64 67 F3 A4 (fs: addr16 rep movsb)
    let fs_base = ctx.cpu.regs.fs_base;
    ctx.memory.write::<u8>(fs_base + 0xffff, 0xe1);
    ctx.memory.write::<u8>(fs_base + 0x0000, 0xe2);
    ctx.memory.write::<u8>(0x4100, 0);
    ctx.memory.write::<u8>(0x4101, 0);
    ctx.cpu.regs.ecx = 0x00ff_0002;
    ctx.cpu.regs.esi = 0xaaaa_ffff;
    ctx.cpu.regs.edi = 0xbbbb_4100;
    step(&mut ctx, &decode32(&[0x64, 0x67, 0xf3, 0xa4])); // fs: addr16 rep movsb
    assert_eq!(ctx.memory.read::<u8>(0x4100), 0xe1);
    assert_eq!(ctx.memory.read::<u8>(0x4101), 0xe2);
    assert_eq!(ctx.cpu.regs.ecx, 0x00ff_0000);
    assert_eq!(ctx.cpu.regs.esi, 0xaaaa_0001);
    assert_eq!(ctx.cpu.regs.edi, 0xbbbb_4102);

    // 6. 64 67 F3 A6 (fs: addr16 repe cmpsb) early exit on mismatch
    ctx.memory.write::<u8>(fs_base + 0x0100, 0x10);
    ctx.memory.write::<u8>(fs_base + 0x0101, 0x20);
    ctx.memory.write::<u8>(fs_base + 0x0102, 0x30);
    ctx.memory.write::<u8>(0x4200, 0x10);
    ctx.memory.write::<u8>(0x4201, 0x99);
    ctx.memory.write::<u8>(0x4202, 0x30);
    ctx.cpu.regs.ecx = 0xfeed_0003;
    ctx.cpu.regs.esi = 0xcafe_0100;
    ctx.cpu.regs.edi = 0xbabe_4200;
    step(&mut ctx, &decode32(&[0x64, 0x67, 0xf3, 0xa6]));
    assert!(!ctx.cpu.flags.contains(crate::Flags::ZF));
    assert_eq!(ctx.cpu.regs.ecx, 0xfeed_0001);
    assert_eq!(ctx.cpu.regs.esi, 0xcafe_0102);
    assert_eq!(ctx.cpu.regs.edi, 0xbabe_4202);

    // 7. 67 F2 AE (addr16 repne scasb) early exit on match, with DI wrap
    ctx.memory.write::<u8>(0xffff, 0x01);
    ctx.memory.write::<u8>(0x0000, 0x42);
    ctx.memory.write::<u8>(0x0001, 0x03);
    ctx.cpu.regs.eax = 0x42;
    ctx.cpu.regs.ecx = 0x1111_0005;
    ctx.cpu.regs.edi = 0x2222_ffff;
    step(&mut ctx, &decode32(&[0x67, 0xf2, 0xae]));
    assert!(ctx.cpu.flags.contains(crate::Flags::ZF));
    assert_eq!(ctx.cpu.regs.ecx, 0x1111_0003);
    assert_eq!(ctx.cpu.regs.edi, 0x2222_0001);

    // 8. 67 D7 (addr16 xlatb, default DS) wraps [BX + AL] at 16 bits
    ctx.memory.write::<u8>(0x0002, 0x7e);
    ctx.cpu.regs.ebx = 0xdead_fffe;
    ctx.cpu.regs.eax = 0x3344_5504;
    step(&mut ctx, &decode32(&[0x67, 0xd7]));
    assert_eq!(ctx.cpu.regs.eax, 0x3344_557e);

    // 9. Cross-check 64 67 (fs: addr16) LODSB/W/D and REP LODSB against the real x86 CPU.
    let n = native();
    n.thread_segment(BASE);
    ctx.cpu.regs.fs_base = BASE;
    let pattern: Vec<u8> = (0..SIZE).map(|k| (k * 17 + (k >> 8) + 9) as u8).collect();
    ctx.memory[BASE..][..SIZE as usize].copy_from_slice(&pattern);
    for (bytes, esi_v, ecx_v, df) in [
        (&[0x67, 0xac][..], 0x1234_ffff_u32, 0x5555_0003_u32, false),
        (&[0x67, 0xf3, 0xac][..], 0x1234_fffe, 0x5555_0004, false),
        (&[0x67, 0xf3, 0xac][..], 0x1234_0001, 0x5555_0004, true),
        (&[0x67, 0xf3, 0xac][..], 0x1234_0010, 0x5555_0000, false),
        (&[0x67, 0x66, 0xad][..], 0xabcd_fffe, 0x1111_0000, false),
        (&[0x67, 0xad][..], 0xabcd_fffc, 0x1111_0000, false),
    ] {
        let regs = [0x9988_7766, ecx_v, 0, 0, STACK, 0, esi_v, 0];
        let flags_in = if df { 0x400 } else { 0 };
        let (code, i) = with_prefix(0x64, bytes);
        let (native_code, _) = with_prefix(0x65, bytes);
        n.put(INS, &native_code);
        n.pad(INS + native_code.len() as u32);
        n.put(BASE, &pattern);
        let want = n.run(INS, regs, flags_in);
        assert_eq!(want.pc, INS + code.len() as u32);

        let r = &mut ctx.cpu.regs;
        [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = regs;
        ctx.cpu.flags.set(crate::Flags::DF, df);
        step(&mut ctx, &i);
        let r = &ctx.cpu.regs;
        let got = [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi];
        assert_eq!(
            got, want.regs,
            "{bytes:02x?} esi={esi_v:#x} ecx={ecx_v:#x} df={df}"
        );
    }
    ctx.cpu.flags.remove(crate::Flags::DF);
}
