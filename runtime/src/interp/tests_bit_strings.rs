//! bt, bts, btr and btc on a bit string in memory with a 16-bit index register, plain and
//! locked: which bytes they touch, against this host's processor. The word is two bytes wide
//! (Intel SDM vol. 2A BT), so one at either end of the memory a program may touch is changed,
//! and the bytes beyond are left alone. Four bytes give the same bits, but fault there, and
//! write another thread's bytes back.

use super::isa::{locked_step_any, step};
use super::tests_step_native32::native;
use crate::{CPU, Context, Flags, Memory};
use std::ffi::c_void;

unsafe extern "C" {
    fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
}

/// The processor's memory: tests_step_native32.rs maps this range and nothing around it.
const LO: u32 = 0x1_0000;
const HI: u32 = 0x10_0000;
const INS: u32 = 0x1_2000;
const STACK: u32 = 0x7_ff00;
const PAGE: u32 = 0x1000;

/// bt, bts, btr, btc [ebx], cx, and the last three locked.
const FORMS: [&[u8]; 7] = [
    &[0x66, 0x0f, 0xa3, 0x0b],
    &[0x66, 0x0f, 0xab, 0x0b],
    &[0x66, 0x0f, 0xb3, 0x0b],
    &[0x66, 0x0f, 0xbb, 0x0b],
    &[0xf0, 0x66, 0x0f, 0xab, 0x0b],
    &[0xf0, 0x66, 0x0f, 0xb3, 0x0b],
    &[0xf0, 0x66, 0x0f, 0xbb, 0x0b],
];

/// Bit offsets: in the operand itself, in words after it and before it, the extremes.
const OFFSETS: [i16; 9] = [0, 15, 16, 0x35, 0x7fff, -1, -16, -17, -0x8000];

/// A word outside its pages stops the process, so the comparison runs in one of its own.
#[test]
fn a_16_bit_bit_string_touches_two_bytes() {
    let name = concat!(module_path!(), "::two_bytes_child");
    let name = name.split_once("::").map_or(name, |(_, n)| n);
    let exe = std::env::current_exe().expect("this test's path");
    let o = std::process::Command::new(exe)
        .args([
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
            name,
        ])
        .output()
        .expect("the child ran");
    let text = String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.success() && text.contains("1 passed"),
        "{}: {text}",
        o.status
    );
}

#[test]
#[ignore = "a_16_bit_bit_string_touches_two_bytes runs it"]
fn two_bytes_child() {
    let n = native();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    // One page of the guest's memory with none on either side.
    let host = &mut ctx.memory[0x5_0000..][0] as *mut u8 as usize;
    let page = 0x5_0000 + (host.wrapping_neg() as u32 & (PAGE - 1)) + PAGE;
    for p in [page - PAGE, page + PAGE] {
        let at = &mut ctx.memory[p..][0] as *mut u8 as *mut c_void;
        // PROT_NONE
        assert_eq!(unsafe { mprotect(at, PAGE as usize, 0) }, 0);
    }
    for bytes in FORMS {
        for off in OFFSETS {
            for (theirs, ours) in [(LO, page), (HI - 2, page + PAGE - 2)] {
                for v in [0x0000u16, 0xffff, 0xa5c3] {
                    // The operand is where the offset leads to the word.
                    let operand = |word: u32| word.wrapping_sub(((off >> 4) as i32 * 2) as u32);
                    n.put(INS, bytes);
                    n.pad(INS + bytes.len() as u32);
                    n.put(theirs, &v.to_le_bytes());
                    let cx = off as u16 as u32;
                    let regs = [0, cx, 0, operand(theirs), STACK, 0, 0, 0];
                    let o = n.run(INS, regs, 0);
                    let what = format!("{bytes:02x?} offset {off} of {v:04x} at {theirs:x}");
                    println!("{what}");
                    assert_eq!(o.pc, INS + bytes.len() as u32, "{what}");

                    let decoder = iced_x86::DecoderOptions::NONE;
                    let i = iced_x86::Decoder::with_ip(32, bytes, 0x1000, decoder).decode();
                    (ctx.cpu.regs.ecx, ctx.cpu.regs.ebx) = (cx, operand(ours));
                    ctx.memory.write::<u16>(ours, v);
                    if i.has_lock_prefix() {
                        assert!(locked_step_any(&mut ctx, &i), "{what}");
                    } else {
                        step(&mut ctx, &i);
                    }
                    assert_eq!(
                        (
                            ctx.memory.read::<u16>(ours).to_le_bytes().to_vec(),
                            ctx.cpu.flags.contains(Flags::CF)
                        ),
                        (n.get(theirs, 2), o.flags & 1 != 0),
                        "{what}"
                    );
                }
            }
        }
    }
}

#[test]
fn bswap_r16_zeroes_low_word_as_on_processor() {
    let _serial = super::tests::serial();
    let n = native();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    // 66 0F C8+rw for AX, CX, DX, BX, BP, SI, DI (skip SP so the native harness stack stays intact).
    for rd in [0u8, 1, 2, 3, 5, 6, 7] {
        let bytes = [0x66, 0x0f, 0xc8 + rd];
        let i = iced_x86::Decoder::with_ip(32, &bytes, INS as u64, iced_x86::DecoderOptions::NONE)
            .decode();
        for init in [0x1234_5678u32, 0xaabb_ccdd, 0xffff_0001, 0x0000_ffff] {
            let mut regs = [init; 8];
            regs[4] = STACK;
            n.put(INS, &bytes);
            n.pad(INS + bytes.len() as u32);
            let want = n.run(INS, regs, Flags::CF.bits() | Flags::OF.bits());
            assert_eq!(want.pc, INS + bytes.len() as u32);

            let r = &mut ctx.cpu.regs;
            [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = regs;
            ctx.cpu.flags = Flags::CF | Flags::OF;
            step(&mut ctx, &i);
            let r = &ctx.cpu.regs;
            let got = [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi];
            assert_eq!(got, want.regs, "bswap r16 rd={rd} init={init:#x}");
            assert_eq!(got[rd as usize], init & 0xffff_0000);
            assert_eq!(ctx.cpu.flags, Flags::CF | Flags::OF);
        }
    }
}

/// CMOVcc with a memory source reads memory even when the condition is false (Intel SDM vol. 2A
/// CMOVcc), so a faulting source address still faults; valid 16- and 32-bit loads preserve high
/// halves and leave flags unchanged.
#[test]
fn cmovcc_reads_memory_when_condition_false() {
    use std::os::unix::process::ExitStatusExt;

    // Valid memory cases (16-bit and 32-bit, condition true and false).
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    let ptr = 0x2_0000u32;
    ctx.memory.write::<u32>(ptr, 0xdead_2222);

    let cmovne32 = iced_x86::Decoder::with_ip(
        32,
        &[0x0f, 0x45, 0x01],
        INS as u64,
        iced_x86::DecoderOptions::NONE,
    )
    .decode();
    let cmovne16 = iced_x86::Decoder::with_ip(
        32,
        &[0x66, 0x0f, 0x45, 0x01],
        INS as u64,
        iced_x86::DecoderOptions::NONE,
    )
    .decode();

    // Condition false (ZF=1): destination unchanged.
    ctx.cpu.regs.eax = 0x1111_aaaa;
    ctx.cpu.regs.ecx = ptr;
    ctx.cpu.flags = Flags::ZF;
    step(&mut ctx, &cmovne32);
    assert_eq!(ctx.cpu.regs.eax, 0x1111_aaaa);
    step(&mut ctx, &cmovne16);
    assert_eq!(ctx.cpu.regs.eax, 0x1111_aaaa);

    // Condition true (ZF=0): 16-bit form updates low 16 bits preserving upper 16; 32-bit updates all.
    ctx.cpu.flags = Flags::empty();
    step(&mut ctx, &cmovne16);
    assert_eq!(ctx.cpu.regs.eax, 0x1111_2222);
    step(&mut ctx, &cmovne32);
    assert_eq!(ctx.cpu.regs.eax, 0xdead_2222);

    // Faulting memory case (ZF=1, condition false): must still fault with SIGSEGV.
    let name = concat!(module_path!(), "::cmovcc_false_fault_child");
    let name = name.split_once("::").map_or(name, |(_, n)| n);
    let exe = std::env::current_exe().expect("this test's path");
    let o = std::process::Command::new(exe)
        .args(["--exact", "--ignored", "--test-threads=1", name])
        .output()
        .expect("the child ran");
    assert_eq!(
        o.status.signal(),
        Some(11),
        "expected SIGSEGV on false cmovne [prot_none], got {:?}: {}",
        o.status,
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
#[ignore = "cmovcc_reads_memory_when_condition_false runs it"]
fn cmovcc_false_fault_child() {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    let host = &mut ctx.memory[0x5_0000..][0] as *mut u8 as usize;
    let page = 0x5_0000 + (host.wrapping_neg() as u32 & (PAGE - 1)) + PAGE;
    let at = &mut ctx.memory[page..][0] as *mut u8 as *mut c_void;
    assert_eq!(unsafe { mprotect(at, PAGE as usize, 0) }, 0);

    let i = iced_x86::Decoder::with_ip(
        32,
        &[0x0f, 0x45, 0x01],
        INS as u64,
        iced_x86::DecoderOptions::NONE,
    )
    .decode();
    ctx.cpu.regs.eax = 0x1111;
    ctx.cpu.regs.ecx = page;
    ctx.cpu.flags = Flags::ZF;
    step(&mut ctx, &i);
}

/// 16-bit SHLD/SHRD (imm8 and CL, register and memory operands) against this processor for all
/// counts 0..=32, plus 16-bit real mode.
#[test]
fn shld16_shrd16_match_processor() {
    let _serial = super::tests::serial();
    let n = native();
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    let data = 0x3_0100u32;
    let pairs = [
        (0x1234u16, 0xabcdu16),
        (0x4000, 0x8000),
        (0x8001, 0x0001),
        (0x0000, 0x0000),
        (0xffff, 0x55aa),
    ];

    // Register forms via CL (66 0F A5 D8 = shld ax, bx, cl; 66 0F AD D8 = shrd ax, bx, cl)
    // and memory forms via CL (66 0F A5 1E = shld [esi], bx, cl; 66 0F AD 1E = shrd [esi], bx, cl).
    let forms: &[(&str, &[u8], bool)] = &[
        ("shld ax, bx, cl", &[0x66, 0x0f, 0xa5, 0xd8], false),
        ("shrd ax, bx, cl", &[0x66, 0x0f, 0xad, 0xd8], false),
        ("shld [esi], bx, cl", &[0x66, 0x0f, 0xa5, 0x1e], true),
        ("shrd [esi], bx, cl", &[0x66, 0x0f, 0xad, 0x1e], true),
    ];
    for &(name, bytes, is_mem) in forms {
        let i = iced_x86::Decoder::with_ip(32, bytes, INS as u64, iced_x86::DecoderOptions::NONE)
            .decode();
        for &(dst, src) in &pairs {
            for cnt in 0u8..=32 {
                let init_flags = Flags::CF | Flags::PF | Flags::ZF | Flags::SF | Flags::OF;
                let eax0 = 0xdead_0000 | dst as u32;
                let ebx0 = 0xbeef_0000 | src as u32;
                let regs = [eax0, cnt as u32, 0, ebx0, STACK, 0, data, 0];

                n.put(INS, bytes);
                n.pad(INS + bytes.len() as u32);
                if is_mem {
                    n.put(data, &(0x7777_0000u32 | dst as u32).to_le_bytes());
                }
                let want = n.run(INS, regs, init_flags.bits());
                assert_eq!(want.pc, INS + bytes.len() as u32, "{name} cnt={cnt}");

                let r = &mut ctx.cpu.regs;
                [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = regs;
                ctx.cpu.flags = init_flags;
                if is_mem {
                    ctx.memory.write::<u32>(data, 0x7777_0000 | dst as u32);
                }
                step(&mut ctx, &i);

                let r = &ctx.cpu.regs;
                let got = [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi];
                assert_eq!(got, want.regs, "{name} dst={dst:#x} src={src:#x} cnt={cnt}");
                if is_mem {
                    assert_eq!(
                        ctx.memory.read::<u32>(data).to_le_bytes().to_vec(),
                        n.get(data, 4),
                        "{name} mem dst={dst:#x} src={src:#x} cnt={cnt}"
                    );
                }
                let masked = cnt & 31;
                let flag_mask = if masked == 0 || masked == 1 {
                    (Flags::CF | Flags::PF | Flags::ZF | Flags::SF | Flags::OF).bits()
                } else {
                    // OF is undefined for count > 1 (Intel SDM vol. 2B SHLD/SHRD).
                    (Flags::CF | Flags::PF | Flags::ZF | Flags::SF).bits()
                };
                assert_eq!(
                    ctx.cpu.flags.bits() & flag_mask,
                    want.flags & flag_mask,
                    "{name} flags dst={dst:#x} src={src:#x} cnt={cnt}"
                );
            }
        }
    }

    // Immediate8 forms (66 0F A4 D8 ib / 66 0F AC D8 ib) and 16-bit real mode (0F A4 D8 04).
    for &(op, cnt) in &[
        (0xa4u8, 0u8),
        (0xa4, 4),
        (0xa4, 16),
        (0xac, 0),
        (0xac, 4),
        (0xac, 16),
    ] {
        let bytes = [0x66, 0x0f, op, 0xd8, cnt];
        let i = iced_x86::Decoder::with_ip(32, &bytes, INS as u64, iced_x86::DecoderOptions::NONE)
            .decode();
        let regs = [0x5555_1234, 0, 0, 0x6666_abcd, STACK, 0, 0, 0];
        n.put(INS, &bytes);
        n.pad(INS + bytes.len() as u32);
        let want = n.run(INS, regs, Flags::OF.bits());
        let r = &mut ctx.cpu.regs;
        [r.eax, r.ecx, r.edx, r.ebx, r.esp, r.ebp, r.esi, r.edi] = regs;
        ctx.cpu.flags = Flags::OF;
        step(&mut ctx, &i);
        assert_eq!(ctx.cpu.regs.eax, want.regs[0], "op={op:#x} cnt={cnt}");
    }

    // Real mode (16-bit default operand size): shld ax, bx, 4 (0F A4 D8 04) and shrd ax, bx, 4.
    ctx.cpu.real_mode = true;
    ctx.cpu.regs.eax = 0x1111_1234;
    ctx.cpu.regs.ebx = 0x2222_abcd;
    let rm_shld = iced_x86::Decoder::with_ip(
        16,
        &[0x0f, 0xa4, 0xd8, 0x04],
        0x100,
        iced_x86::DecoderOptions::NONE,
    )
    .decode();
    step(&mut ctx, &rm_shld);
    assert_eq!(ctx.cpu.regs.eax, 0x1111_234a);
    assert!(ctx.cpu.flags.contains(Flags::CF));

    ctx.cpu.regs.eax = 0x1111_1234;
    let rm_shrd = iced_x86::Decoder::with_ip(
        16,
        &[0x0f, 0xac, 0xd8, 0x04],
        0x100,
        iced_x86::DecoderOptions::NONE,
    )
    .decode();
    step(&mut ctx, &rm_shrd);
    assert_eq!(ctx.cpu.regs.eax, 0x1111_d123);
    assert!(!ctx.cpu.flags.contains(Flags::CF));
    assert!(ctx.cpu.flags.contains(Flags::SF));
}
