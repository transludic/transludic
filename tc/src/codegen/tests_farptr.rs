//! Far pointer loads (lds/les/lfs/lgs/lss) in a flat DOS program's 32-bit code (samdemo: Watcom's
//! runtime copies the environment through `lfs eax,[_Envptr]`; the game's own code loads
//! 16:32 pointers with lgs/les).

use super::tests_tcdos::{gen32_in, instrs32};

#[test]
fn flat_lfs_loads_offset_and_selector() {
    // lfs eax,[4424D4h] (0F B4 /r): a 6-byte m16:32, offset at +0, selector at +4 (Intel SDM
    // LDS/LES/LFS/LGS/LSS).
    let s = gen32_in(&[0x0f, 0xb4, 0x05, 0xd4, 0x24, 0x44, 0x00], true);
    assert!(s.contains("ctx.memory.read::<u32>(fp_addr)"), "{s}");
    assert!(
        s.contains("ctx.memory.read::<u16>(fp_addr.wrapping_add(4))"),
        "{s}"
    );
    assert!(s.contains("ctx.set_sreg(4, v as u16)"), "{s}");
    assert!(s.contains("0x4424d4"), "{s}");
    assert!(!s.contains("translation_gap"), "{s}");
}

#[test]
fn flat_lgs_les_set_their_register() {
    // lgs eax,[ebp-14h] (0F B5 45 EC) sets gs; les esi,[eax-8] (C4 70 F8) sets es.
    let gs = gen32_in(&[0x0f, 0xb5, 0x45, 0xec], true);
    assert!(gs.contains("ctx.set_sreg(5, v as u16)"), "{gs}");
    let es = gen32_in(&[0xc4, 0x70, 0xf8], true);
    assert!(es.contains("ctx.set_sreg(0, v as u16)"), "{es}");
    // Both reads happen before esi/eax is written: the address is taken once, up front.
    let addr = es.find("let fp_addr").unwrap_or(usize::MAX);
    let write = es
        .find("fp_off;")
        .or_else(|| es.rfind("fp_off"))
        .unwrap_or(0);
    assert!(addr < write, "{es}");
}

#[test]
fn flat_lfs_word_operand_reads_m16_16() {
    // 66 0F B4 /r: lfs ax,m16:16, selector at +2.
    let s = gen32_in(&[0x66, 0x0f, 0xb4, 0x05, 0xd4, 0x24, 0x44, 0x00], true);
    assert!(s.contains("ctx.memory.read::<u16>(fp_addr)"), "{s}");
    assert!(s.contains("fp_addr.wrapping_add(2)"), "{s}");
}

#[test]
fn flat_lds_lss_load_the_selector() {
    // lds edx,[46220Eh] (C5 15 ...): X-COM's saved int 08h vector, then int 21h AX=2508h reads
    // ds. lss esp,[esp] (0F B2 24 24) sets ss.
    let ds = gen32_in(&[0xc5, 0x15, 0x0e, 0x22, 0x46, 0x00], true);
    assert!(ds.contains("ctx.set_sreg(3, v as u16)"), "{ds}");
    assert!(ds.contains("fp_addr.wrapping_add(4)"), "{ds}");
    let ss = gen32_in(&[0x0f, 0xb2, 0x24, 0x24], true);
    assert!(ss.contains("ctx.set_sreg(2, v as u16)"), "{ss}");
}

#[test]
fn far_loads_outside_flat_dos_stay_gaps() {
    // A 32-bit Windows module's far loads stay translation gaps (usually junk blocks).
    let (mut state, i) = instrs32(&[0x0f, 0xb4, 0x05, 0xd4, 0x24, 0x44, 0x00]);
    state.module = crate::Module::Windows(crate::WindowsModule {
        bits: 32,
        flat_dos: false,
        ..Default::default()
    });
    let mut cg = super::CodeGen::new(&state, false, false, false);
    assert!(cg.gen_instr_caught(&i[0]).is_err());
}
