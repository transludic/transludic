//! 16-bit addressing (67h prefix) in flat DOS 32-bit code: the offset wraps at 64 KB and the
//! segment's base is added as for 32-bit addressing (Intel SDM Vol. 2 Table 2-1; Vol. 1 3.7.5).
//! The IHNM demo checks a VBE mode info block with `cmp byte ptr es:[bx],77h` (419d85h).

use super::tests_tcdos::instrs32;

fn gen_flat(bytes: &[u8]) -> String {
    let (mut state, i) = instrs32(bytes);
    state.module = crate::Module::Windows(crate::WindowsModule {
        bits: 32,
        flat_dos: true,
        ..Default::default()
    });
    let mut cg = super::CodeGen::new(&state, false, false, false);
    cg.gen_instr(&i[0]).unwrap();
    cg.buf
}

/// The generated line for the instruction (after its comment line).
fn code(bytes: &[u8]) -> String {
    gen_flat(bytes)
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn es_bx_adds_the_es_base_to_the_wrapped_offset() {
    // 67 26 80 3F 77: cmp byte ptr es:[bx],77h.
    let c = code(&[0x67, 0x26, 0x80, 0x3f, 0x77]);
    assert!(
        c.contains("((ctx.cpu.regs.get_bx() as u32) & 0xffff).wrapping_add(ctx.seg_base(0))"),
        "{c}"
    );
}

#[test]
fn displacement_wraps_at_64k() {
    // 67 8B 47 FE: mov eax,[bx-2]: bx + FFFEh modulo 10000h; ds has base 0 here.
    let c = code(&[0x67, 0x8b, 0x47, 0xfe]);
    assert!(
        c.contains("((ctx.cpu.regs.get_bx() as u32).wrapping_add(0xfffeu32) & 0xffff)"),
        "{c}"
    );
    assert!(!c.contains("seg_base"), "{c}");
    // 67 8B 01: mov eax,[bx+di].
    let c = code(&[0x67, 0x8b, 0x01]);
    assert!(
        c.contains(
            "((ctx.cpu.regs.get_bx() as u32).wrapping_add((ctx.cpu.regs.get_di() as u32)) & 0xffff)"
        ),
        "{c}"
    );
    // 67 A1 34 12: mov eax,[1234h] (a 16-bit moffs).
    let c = code(&[0x67, 0xa1, 0x34, 0x12]);
    assert!(c.contains("(0x1234u32 & 0xffff)"), "{c}");
}

#[test]
fn lea_takes_no_segment_base() {
    // 67 26 8D 47 01: lea eax,es:[bx+1]: the effective address only (Intel SDM LEA).
    let c = code(&[0x67, 0x26, 0x8d, 0x47, 0x01]);
    assert!(c.contains("& 0xffff)"), "{c}");
    assert!(!c.contains("seg_base"), "{c}");
}
