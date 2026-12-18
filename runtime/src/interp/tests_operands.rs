//! Predecoded operands (interp_isa `Pre`, deusex-web issue 2134): every form `get`, `set`, `ea` and
//! `size_of` predecode reads what the x86 rules give and what the generic path (`get_any`,
//! `set_any`, `ea_any`, `size_of_any`) reads. Expected values follow Intel SDM vol. 1 3.4.1
//! (AL is bits 0-7 of EAX, AH bits 8-15, AX bits 0-15), vol. 2A 2.1.5 (ModR/M and SIB: base +
//! index * scale + displacement), vol. 2 LEA (a 16-bit address size zero-extends a 16-bit
//! effective address) and vol. 1 20.1.1 (real mode: segment * 16 + offset). The instructions are
//! hand-assembled; each test checks the operand kind iced decodes before using it.

use super::isa::{Dec, Pre, ea, ea_any, get, get_any, set, set_any, size_of, size_of_any, step};
use super::tests::{context, run_code, serial};
use iced_x86::{Decoder, DecoderOptions, Instruction, OpKind, Register};

fn decode(bytes: &[u8]) -> Instruction {
    let i = Decoder::with_ip(32, bytes, 0x1000, DecoderOptions::NONE).decode();
    assert_eq!(i.len(), bytes.len(), "{bytes:02x?}");
    i
}

fn with<R>(i: &Instruction, f: impl FnOnce(&Dec, &Pre) -> R) -> R {
    let pre = Pre::new(i);
    f(
        &Dec {
            instr: i,
            pre: &pre,
        },
        &pre,
    )
}

/// The 32-bit registers in x86 order, and their values for these tests.
const R32: [Register; 8] = [
    Register::EAX,
    Register::ECX,
    Register::EDX,
    Register::EBX,
    Register::ESP,
    Register::EBP,
    Register::ESI,
    Register::EDI,
];

fn r32(ctx: &crate::Context) -> [u32; 8] {
    let g = &ctx.cpu.regs;
    [g.eax, g.ecx, g.edx, g.ebx, g.esp, g.ebp, g.esi, g.edi]
}

fn fill(ctx: &mut crate::Context) {
    for (k, &r) in R32.iter().enumerate() {
        super::isa::reg_set(ctx, r, 0x1122_3344 + 0x0101_0101 * k as u32);
    }
}

/// B8+r / 66 B8+r / B0+r: mov r, imm; operand 0 is every 32-, 16- and 8-bit register.
#[test]
fn general_register_operands() {
    let _serial = serial();
    let mut ctx = crate::test_context();
    // (opcode prefix, x86 number, shift, mask): mov r32, mov r16, mov r8 (AL..BL, AH..BH).
    let mut forms = Vec::new();
    for n in 0..8u8 {
        forms.push((vec![0xb8 + n, 0, 0, 0, 0], n as usize, 0, u32::MAX));
        forms.push((vec![0x66, 0xb8 + n, 0, 0], n as usize, 0, 0xffff));
        let (reg, shift) = if n < 4 { (n, 0) } else { (n - 4, 8) };
        forms.push((vec![0xb0 + n, 0], reg as usize, shift, 0xff));
    }
    for (bytes, reg, shift, mask) in forms {
        let i = decode(&bytes);
        assert_eq!(i.op0_kind(), OpKind::Register, "{bytes:02x?}");
        with(&i, |d, pre| {
            assert_eq!(pre.form(0), "gpr", "{:?}", i.op0_register());
            fill(&mut ctx);
            let before = r32(&ctx);
            let want = (before[reg] >> shift) & mask;
            assert_eq!(get(&ctx, d, 0), want, "{:?}", i.op0_register());
            assert_eq!(get_any(&ctx, &i, 0), want);
            assert_eq!(size_of(d, 0), size_of_any(&i, 0));
            set(&mut ctx, d, 0, 0xa5a5_5a5a);
            let after = r32(&ctx);
            let mut expect = before;
            expect[reg] = before[reg] & !(mask << shift) | (0xa5a5_5a5a & mask) << shift;
            assert_eq!(after, expect, "{:?}", i.op0_register());
            fill(&mut ctx);
            set_any(&mut ctx, &i, 0, 0xa5a5_5a5a);
            assert_eq!(r32(&ctx), expect);
        });
    }
}

/// Every immediate kind `get` reads, sign-extended where the encoding says so (SDM vol. 2A
/// 2.2.1.5, "imm8 sign-extended to the operand size").
#[test]
fn immediate_operands() {
    let ctx = crate::test_context();
    let forms: [(&[u8], u32, OpKind, u32); 7] = [
        (&[0xb0, 0x80], 1, OpKind::Immediate8, 0x80), // mov al, 80h
        (&[0x66, 0xb8, 0x34, 0x12], 1, OpKind::Immediate16, 0x1234), // mov ax, 1234h
        (
            &[0xb8, 0x78, 0x56, 0x34, 0x12],
            1,
            OpKind::Immediate32,
            0x1234_5678,
        ), // mov eax, 12345678h
        (&[0x66, 0x83, 0xc0, 0xff], 1, OpKind::Immediate8to16, 0xffff), // add ax, -1
        (&[0x83, 0xc0, 0xff], 1, OpKind::Immediate8to32, 0xffff_ffff), // add eax, -1
        (&[0x83, 0xc0, 0x7f], 1, OpKind::Immediate8to32, 0x7f), // add eax, 7Fh
        (&[0x6a, 0xfe], 0, OpKind::Immediate8to32, 0xffff_fffe), // push -2
    ];
    for (bytes, n, kind, want) in forms {
        let i = decode(bytes);
        assert_eq!(i.op_kind(n), kind, "{bytes:02x?}");
        with(&i, |d, pre| {
            assert_eq!(pre.form(n as usize), "imm", "{bytes:02x?}");
            assert_eq!(get(&ctx, d, n), want, "{bytes:02x?}");
            assert_eq!(get_any(&ctx, &i, n), want, "{bytes:02x?}");
            assert_eq!(size_of(d, n), size_of_any(&i, n), "{bytes:02x?}");
        });
    }
}

/// A context whose bytes at 0x30000.. are a pattern, with ebx, esi, esp and ebp pointing there.
fn memory_context() -> crate::Context {
    let mut ctx = context(&[0xc3]);
    for k in 0..0x1000u32 {
        ctx.memory
            .write::<u8>(0x30000 + k, (k.wrapping_mul(7) + 3) as u8);
    }
    let g = &mut ctx.cpu.regs;
    (g.ebx, g.esi, g.esp, g.ebp) = (0x30010, 0x40, 0x30200, 0x30100);
    ctx
}

/// mov eax, [m] (8B /r) through each ModR/M and SIB form (SDM vol. 2A tables 2-2 and 2-3).
#[test]
fn memory_addressing_forms() {
    let _serial = serial();
    let mut ctx = memory_context();
    let (ebx, esi, esp, ebp) = (0x30010u32, 0x40u32, 0x30200u32, 0x30100u32);
    let forms: [(&[u8], u32); 12] = [
        (&[0x8b, 0x05, 0x00, 0x01, 0x03, 0x00], 0x30100), // [disp32]
        (&[0x8b, 0x03], ebx),                             // [ebx]
        (&[0x8b, 0x43, 0x10], ebx + 0x10),                // [ebx+10h]
        (&[0x8b, 0x43, 0xf0], ebx - 0x10),                // [ebx-10h]
        (&[0x8b, 0x04, 0x33], ebx + esi),                 // [ebx+esi]
        (&[0x8b, 0x04, 0x73], ebx + esi * 2),             // [ebx+esi*2]
        (&[0x8b, 0x04, 0xb3], ebx + esi * 4),             // [ebx+esi*4]
        (&[0x8b, 0x04, 0xf3], ebx + esi * 8),             // [ebx+esi*8]
        (
            &[0x8b, 0x04, 0xb5, 0x00, 0x00, 0x03, 0x00],
            0x30000 + esi * 4,
        ), // [esi*4+30000h]
        (&[0x8b, 0x04, 0x24], esp),                       // [esp]
        (&[0x8b, 0x45, 0x08], ebp + 8),                   // [ebp+8]
        (&[0x8b, 0x44, 0xb3, 0xfc], ebx + esi * 4 - 4),   // [ebx+esi*4-4]
    ];
    for (bytes, at) in forms {
        let i = decode(bytes);
        assert_eq!(i.op1_kind(), OpKind::Memory, "{bytes:02x?}");
        with(&i, |d, pre| {
            assert_eq!(pre.form(1), "mem", "{bytes:02x?}");
            assert!(pre.has_mem_recipe(), "{bytes:02x?}");
            assert_eq!(ea(&ctx, d), at, "{bytes:02x?}");
            assert_eq!(ea_any(&ctx, &i), at, "{bytes:02x?}");
            let want = ctx.memory.read::<u32>(at);
            assert_eq!(get(&ctx, d, 1), want, "{bytes:02x?}");
            assert_eq!(get_any(&ctx, &i, 1), want, "{bytes:02x?}");
        });
        // lea eax, the same operand (8D in place of 8B): the offset itself.
        let mut lea = bytes.to_vec();
        lea[0] = 0x8d;
        step(&mut ctx, &decode(&lea));
        assert_eq!(ctx.cpu.regs.eax, at, "lea {bytes:02x?}");
    }
}

/// Reads and writes of 1, 2 and 4 bytes touch exactly those bytes.
#[test]
fn memory_operand_sizes() {
    let _serial = serial();
    let mut ctx = memory_context();
    let ebx = 0x30010;
    // (bytes, memory operand, size): mov al/ax/eax, [ebx]; mov [ebx], al/ax/eax.
    let forms: [(&[u8], u32, u32); 6] = [
        (&[0x8a, 0x03], 1, 1),
        (&[0x66, 0x8b, 0x03], 1, 2),
        (&[0x8b, 0x03], 1, 4),
        (&[0x88, 0x03], 0, 1),
        (&[0x66, 0x89, 0x03], 0, 2),
        (&[0x89, 0x03], 0, 4),
    ];
    for (bytes, n, size) in forms {
        let i = decode(bytes);
        with(&i, |d, pre| {
            assert_eq!(pre.form(n as usize), "mem", "{bytes:02x?}");
            assert_eq!(size_of(d, n), size, "{bytes:02x?}");
            assert_eq!(size_of_any(&i, n), size, "{bytes:02x?}");
            let mask = u32::MAX >> (32 - 8 * size);
            assert_eq!(
                get(&ctx, d, n),
                ctx.memory.read::<u32>(ebx) & mask,
                "{bytes:02x?}"
            );
            let before = ctx.memory.read::<u64>(ebx);
            set(&mut ctx, d, n, 0xdead_beef);
            let after = ctx.memory.read::<u64>(ebx);
            let mask64 = mask as u64;
            assert_eq!(
                after,
                before & !mask64 | 0xdead_beef & mask64,
                "{bytes:02x?}"
            );
            ctx.memory.write::<u64>(ebx, before);
        });
    }
}

/// Segment overrides: fs adds the thread block's base (or, with none, its selector's); es, gs
/// and ds their selectors' bases (runtime::dos); ss and cs are flat.
#[test]
fn segment_overrides() {
    let _serial = serial();
    let mut ctx = memory_context();
    let disp = [0x10, 0x00, 0x00, 0x00];
    let base = crate::dos::seg_base_of;
    for (prefix, fs_base) in [
        (0x64u8, 0x30000u32),
        (0x64, 0),
        (0x26, 0),
        (0x65, 0),
        (0x3e, 0),
    ] {
        ctx.cpu.regs.fs_base = fs_base;
        let mut bytes = vec![prefix, 0x8b, 0x05];
        bytes.extend_from_slice(&disp);
        let i = decode(&bytes);
        let g = &ctx.cpu.regs;
        let want = match prefix {
            0x64 if fs_base != 0 => 0x10 + fs_base,
            0x64 => 0x10 + base(g.fs),
            0x26 => 0x10 + base(g.es),
            0x65 => 0x10 + base(g.gs),
            _ => 0x10 + base(g.ds),
        };
        let seg = match prefix {
            0x64 => "fs",
            0x26 => "es",
            0x65 => "gs",
            _ => "ds",
        };
        with(&i, |d, pre| {
            assert!(pre.has_mem_recipe());
            assert_eq!(pre.seg(), seg, "{bytes:02x?}");
            assert_eq!(ea(&ctx, d), want, "{bytes:02x?}");
            assert_eq!(ea_any(&ctx, &i), want, "{bytes:02x?}");
        });
    }
    ctx.cpu.regs.fs_base = 0x30000;
    for prefix in [0x36u8, 0x2e] {
        let mut bytes = vec![prefix, 0x8b, 0x05];
        bytes.extend_from_slice(&disp);
        let i = decode(&bytes);
        with(&i, |d, pre| {
            assert_eq!(pre.seg(), "flat", "{bytes:02x?}");
            assert_eq!(ea(&ctx, d), 0x10, "{bytes:02x?}");
        });
    }
}

/// With selector bases (runtime::dos, a flat DOS program's descriptors), each override adds its own
/// selector's base, and fs's only while the thread block's base is 0.
#[cfg(feature = "seg-bases")]
#[test]
fn segment_selector_bases() {
    let _serial = serial();
    let mut ctx = memory_context();
    let g = &mut ctx.cpu.regs;
    (g.fs, g.es, g.gs, g.ds, g.fs_base) = (0x18, 0x20, 0x28, 0x30, 0);
    let bases = [
        (0x18u16, 0x1000u32),
        (0x20, 0x2000),
        (0x28, 0x3000),
        (0x30, 0x4000),
    ];
    for (sel, base) in bases {
        crate::dos::set_seg_base(sel, base);
    }
    for (prefix, base) in [
        (0x64u8, 0x1000u32),
        (0x26, 0x2000),
        (0x65, 0x3000),
        (0x3e, 0x4000),
    ] {
        let i = decode(&[prefix, 0x8b, 0x05, 0x10, 0, 0, 0]);
        with(&i, |d, _| {
            assert_eq!(ea(&ctx, d), 0x10 + base, "{prefix:02x}");
            assert_eq!(ea_any(&ctx, &i), 0x10 + base, "{prefix:02x}");
        });
    }
    for (sel, _) in bases {
        crate::dos::set_seg_base(sel, 0);
    }
}

/// 67h: 16-bit addressing in 32-bit code. lea zero-extends the 16-bit effective address (SDM
/// vol. 2 LEA, operand size 32 with address size 16), so [bx+si] past 64K wraps.
#[test]
fn address_size_16() {
    let _serial = serial();
    let mut ctx = memory_context();
    (ctx.cpu.regs.ebx, ctx.cpu.regs.esi) = (0x3_0100, 0x20); // bx = 0100h, si = 20h
    let i = decode(&[0x67, 0x8b, 0x00]); // mov eax, [bx+si]
    assert_eq!(i.memory_base(), Register::BX);
    with(&i, |d, pre| {
        assert!(pre.has_mem_recipe());
        assert_eq!(ea(&ctx, d), 0x120);
        assert_eq!(ea_any(&ctx, &i), 0x120);
    });
    (ctx.cpu.regs.ebx, ctx.cpu.regs.esi) = (0xfff0, 0x20);
    step(&mut ctx, &decode(&[0x67, 0x8d, 0x00])); // lea eax, [bx+si]
    assert_eq!(ctx.cpu.regs.eax, 0x10);
}

/// What `Pre` leaves to the generic path still reads as before: a segment register, a 64-bit
/// memory operand, and any address in real mode.
#[test]
fn generic_path_forms() {
    let _serial = serial();
    let mut ctx = memory_context();
    ctx.cpu.regs.ds = 0x1234;
    let i = decode(&[0x8c, 0xd8]); // mov eax, ds
    with(&i, |d, pre| {
        assert_eq!(pre.form(1), "any");
        assert_eq!(get(&ctx, d, 1), 0x1234);
    });
    let i = decode(&[0xdf, 0x2d, 0x00, 0x00, 0x03, 0x00]); // fild qword [30000h]
    with(&i, |d, pre| {
        assert_eq!(pre.form(0), "any");
        assert_eq!(size_of(d, 0), 8);
        assert_eq!(ea(&ctx, d), 0x30000);
    });
    // Real mode: mov ax, [bx] decoded as 16-bit code reads ds * 16 + bx.
    let i = Decoder::with_ip(16, &[0x8b, 0x07], 0, DecoderOptions::NONE).decode();
    (ctx.cpu.regs.ds, ctx.cpu.regs.ebx) = (0x2000, 0x10);
    ctx.cpu.real_mode = true;
    with(&i, |d, pre| {
        assert!(pre.has_mem_recipe());
        assert_eq!(ea(&ctx, d), 0x20010);
        assert_eq!(
            get(&ctx, d, 1),
            ctx.memory.read::<u16>(0x20010) as u32,
            "real mode"
        );
    });
}

/// Under locked_step (LOCKED set), a lock-prefixed instruction's or xchg's memory operand reads
/// the atomically loaded value and a write is kept for the CAS, not stored; LOCKED is set only
/// for those, so other instructions read memory as usual.
#[test]
fn locked_memory_operand() {
    let _serial = serial();
    let mut ctx = memory_context();
    ctx.memory.write::<u32>(0x30010, 7);
    // F0 01 03: lock add [ebx], eax. 87 03: xchg [ebx], eax. 8B 03: mov eax, [ebx].
    for bytes in [&[0xf0u8, 0x01, 0x03][..], &[0x87, 0x03]] {
        let i = decode(bytes);
        with(&i, |d, _| {
            let (v, kept) = super::isa::with_locked(42, || get(&ctx, d, 0));
            assert_eq!((v, kept), (42, None), "{bytes:02x?}");
            let ((), kept) = super::isa::with_locked(42, || set(&mut ctx, d, 0, 9));
            assert_eq!(kept, Some(9), "{bytes:02x?}");
            assert_eq!(ctx.memory.read::<u32>(0x30010), 7, "{bytes:02x?}");
        });
    }
    let i = decode(&[0x8b, 0x03]);
    with(&i, |d, _| {
        assert_eq!(get(&ctx, d, 1), 7);
        assert_eq!(get_any(&ctx, &i, 1), 7);
    });
}

/// Locked instructions and xchg through predecoded blocks, in turn mode and with parallel
/// threads' atomic path (locked_step, where `get`/`set` read and keep the CAS's value), each
/// run three times through a loop so the second and third runs take the learned handler:
/// lock add [30000h], eax; xchg [30004h], edx; mov ebx, [30000h].
#[test]
fn locked_operands_in_blocks() {
    let _serial = serial();
    #[rustfmt::skip]
    let code: &[u8] = &[
        0xb9, 0x03, 0x00, 0x00, 0x00,             // mov ecx, 3
        0xf0, 0x01, 0x05, 0x00, 0x00, 0x03, 0x00, // loop: lock add [30000h], eax
        0x87, 0x15, 0x04, 0x00, 0x03, 0x00,       // xchg [30004h], edx
        0x8b, 0x1d, 0x00, 0x00, 0x03, 0x00,       // mov ebx, [30000h]
        0x49,                                     // dec ecx
        0x75, 0xea,                               // jnz loop
        0xc3,                                     // ret
    ];
    for atomic in [false, true] {
        let mut ctx = context(code);
        ctx.memory.write::<u32>(0x30000, 0);
        ctx.memory.write::<u32>(0x30004, 100);
        (ctx.cpu.regs.eax, ctx.cpu.regs.edx) = (5, 1);
        crate::interrupt::set_atomic_locked(atomic);
        run_code(&mut ctx);
        crate::interrupt::set_atomic_locked(false);
        assert_eq!(ctx.memory.read::<u32>(0x30000), 15, "atomic={atomic}");
        assert_eq!(ctx.cpu.regs.ebx, 15, "atomic={atomic}");
        assert_eq!(
            (ctx.cpu.regs.edx, ctx.memory.read::<u32>(0x30004)),
            (100, 1),
            "atomic={atomic}"
        );
    }
}
