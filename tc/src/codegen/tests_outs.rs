//! OUTS/INS in DOS programs (samdemo uploads its palette with `rep outsb` to 3C9h; issue 1502).

use super::tests_tcdos::{gen32_in, instrs32};

#[test]
fn flat_rep_outsb_writes_ds_esi_to_dx() {
    // F2 6E: repne outsb (repne acts as rep, as for movs/stos).
    let s = gen32_in(&[0xf2, 0x6e], true);
    assert!(s.contains("ctx.rep32(Rep::REP"), "{s}");
    assert!(s.contains("ctx.memory.read::<u8>(a)"), "{s}");
    assert!(
        s.contains("runtime::dos::port_out(ctx, port, 8, v as u32)"),
        "{s}"
    );
    assert!(s.contains("ctx.get_sreg(3)"), "{s}");
    assert!(s.contains("Flags::DF"), "{s}");
    assert!(
        s.contains("ctx.cpu.regs.esi = ctx.cpu.regs.esi.wrapping_add(1)"),
        "{s}"
    );
}

#[test]
fn flat_outsw_override_and_insb() {
    // 26 66 6F: outsw es:[esi]; a single (no rep) step of 2.
    let w = gen32_in(&[0x26, 0x66, 0x6f], true);
    assert!(!w.contains("rep32"), "{w}");
    assert!(w.contains("ctx.get_sreg(0)"), "{w}");
    assert!(
        w.contains("runtime::dos::port_out(ctx, port, 16, v as u32)"),
        "{w}"
    );
    assert!(w.contains("wrapping_sub(2)"), "{w}");
    // F3 6C: rep insb: port input to es:[edi].
    let i = gen32_in(&[0xf3, 0x6c], true);
    assert!(
        i.contains("runtime::dos::port_in(ctx, port, 8) as u8"),
        "{i}"
    );
    assert!(i.contains("ctx.memory.write::<u8>(a, v)"), "{i}");
    assert!(
        i.contains("ctx.cpu.regs.edi = ctx.cpu.regs.edi.wrapping_add(1)"),
        "{i}"
    );
}

#[test]
fn address_size_picks_si_and_cx() {
    // 67 F3 6E: rep outsb with 16-bit addressing in 32-bit code: ds:si, cx counts.
    let s = gen32_in(&[0x67, 0xf3, 0x6e], true);
    assert!(s.contains("ctx.rep16(Rep::REP"), "{s}");
    assert!(
        s.contains("ctx.cpu.regs.set_si(ctx.cpu.regs.get_si().wrapping_add(1))"),
        "{s}"
    );
}

#[test]
fn outsd_and_non_dos_stay_gaps() {
    // outsd (6F): no 32-bit port path in the DOS layer. outsb in a Windows module: no ports.
    for (bytes, flat) in [(&[0x6f][..], true), (&[0x6e][..], false)] {
        let (mut state, i) = instrs32(bytes);
        state.module = crate::Module::Windows(crate::WindowsModule {
            bits: 32,
            flat_dos: flat,
            ..Default::default()
        });
        let mut cg = super::CodeGen::new(&state, false, false, false);
        assert!(cg.gen_instr_caught(&i[0]).is_err(), "{bytes:02x?}");
    }
}
