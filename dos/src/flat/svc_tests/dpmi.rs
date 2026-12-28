//! int 31h: DPMI 0.9 as DOS/4GW provides it. Reference: the DOS Protected Mode Interface
//! (DPMI) Specification 0.9 (function numbers, registers in and out; CF set on error). The
//! error codes in AX are DPMI 1.0's (8011h descriptor unavailable, 8013h linear memory
//! unavailable, 8015h callback unavailable, 8021h invalid value, 8022h invalid selector,
//! 8023h invalid handle, 8024h invalid callback), which 0.9 hosts leave undefined.

use super::*;
use crate::flat::dpmi::{CALLBACKS, callback_address, int31};
use crate::flat::{DEFAULT_EXCEPTION, SEL_CODE};

fn call(c: &mut Context, ax: u16) {
    c.cpu.regs.set_ax(ax);
    int31(c);
}

fn base(sel: u16) -> u32 {
    runtime::dos::seg_base_of(sel)
}

/// 0000h allocate LDT descriptors (CX of them, consecutive: AX the first, the next at +8 as
/// 0003h says), 0001h free one, 0003h the selector increment.
#[test]
fn int31_0000_0001_0003_descriptors() {
    run(|| {
        let mut c = ctx();
        call(&mut c, 0x0003);
        assert_eq!(c.cpu.regs.get_ax(), 8);
        c.cpu.regs.set_cx(3);
        call(&mut c, 0x0000);
        assert!(!cf(&c));
        let first = c.cpu.regs.get_ax();
        assert_eq!(base(first), 0, "a new descriptor's base is 0");
        // All three are distinct from the fixed ones and freeable once.
        for i in 0..3 {
            let sel = first + i * 8;
            assert!(![SEL_CODE, SEL_DATA].contains(&sel));
            c.cpu.regs.set_bx(sel);
            call(&mut c, 0x0001);
            assert!(!cf(&c), "free {sel:#x}");
        }
        c.cpu.regs.set_bx(first);
        call(&mut c, 0x0001);
        assert!(cf(&c), "freed twice");
        assert_eq!(c.cpu.regs.get_ax(), 0x8022);
        // The program's own selectors can't be freed.
        c.cpu.regs.set_bx(SEL_DATA);
        call(&mut c, 0x0001);
        assert!(cf(&c));
    });
}

/// 0002h segment to descriptor: a selector whose base is BX * 16; the same segment gets the
/// same selector again (the spec: "multiple calls for the same segment return the same
/// selector").
#[test]
fn int31_0002_segment_to_descriptor() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_bx(0xa000);
        call(&mut c, 0x0002);
        assert!(!cf(&c));
        let sel = c.cpu.regs.get_ax();
        assert_eq!(base(sel), 0xa0000);
        c.cpu.regs.set_bx(0xa000);
        call(&mut c, 0x0002);
        assert_eq!(c.cpu.regs.get_ax(), sel);
        c.cpu.regs.set_bx(0xb800);
        call(&mut c, 0x0002);
        assert_ne!(c.cpu.regs.get_ax(), sel);
        assert_eq!(base(c.cpu.regs.get_ax()), 0xb8000);
    });
}

/// 0006h get segment base address (BX selector -> CX:DX), 0007h set it (CX:DX), 0008h/0009h
/// limit and access rights (accepted), 000Ah create an alias (same base, a new selector).
#[test]
fn int31_0006_0007_000a_segment_base() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_cx(1);
        call(&mut c, 0x0000);
        let sel = c.cpu.regs.get_ax();
        c.cpu.regs.set_bx(sel);
        c.cpu.regs.set_cx(0x0012);
        c.cpu.regs.set_dx(0x3450);
        call(&mut c, 0x0007);
        assert!(!cf(&c));
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(0);
        call(&mut c, 0x0006);
        assert!(!cf(&c));
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), (0x0012, 0x3450));
        // The flat data selector's base is 0.
        c.cpu.regs.set_bx(SEL_DATA);
        call(&mut c, 0x0006);
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), (0, 0));
        c.cpu.regs.set_bx(sel);
        c.cpu.regs.set_cx(0xffff);
        c.cpu.regs.set_dx(0xffff);
        call(&mut c, 0x0008);
        assert!(!cf(&c));
        call(&mut c, 0x0009);
        assert!(!cf(&c));
        c.cpu.regs.set_bx(sel);
        call(&mut c, 0x000a);
        assert!(!cf(&c));
        let alias = c.cpu.regs.get_ax();
        assert_ne!(alias, sel);
        assert_eq!(base(alias), 0x0012_3450);
    });
}

/// A code segment whose D bit is clear, set by 0009h (CL the access byte, CH the byte holding D)
/// or 000Ch, is reported; 32-bit code and data segments aren't (Intel SDM vol.
/// 3A 3.4.5: S is bit 4 of byte 5, code bit 3; D is bit 6 of byte 6).
#[test]
fn int31_0009_000c_report_16_bit_code() {
    use crate::flat::dpmi::code16_noted;
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_cx(2);
        call(&mut c, 0x0000);
        let sels = [c.cpu.regs.get_ax(), c.cpu.regs.get_ax() + 8];
        // 0009h on the first selector, 000Ch on the second.
        let set = |c: &mut Context, way: usize, access: u8, flags: u8| {
            c.cpu.regs.set_bx(sels[way]);
            if way == 0 {
                c.cpu.regs.set_cx(u16::from_le_bytes([access, flags]));
                call(c, 0x0009);
            } else {
                c.cpu.regs.es = SEL_DATA;
                c.cpu.regs.edi = 0x3000;
                let d = [0xff, 0xff, 0x40, 0x23, 0x01, access, flags, 0];
                c.memory.write::<[u8; 8]>(0x3000, d);
                call(c, 0x000c);
            }
            assert!(!cf(c));
        };
        for way in 0..2 {
            set(&mut c, way, 0xfa, 0xcf); // code, D = 1
            set(&mut c, way, 0xf2, 0x0f); // data, D = 0
            assert!(!code16_noted(sels[way]), "way {way}");
            set(&mut c, way, 0xfa, 0x0f); // code, D = 0
            assert!(code16_noted(sels[way]), "way {way}");
        }
    });
}

/// 000Ch with a descriptor across the top of the address space: ES's base is 5 bytes below 4 GB
/// and EDI is 0, so the offsets 0 to 7 are in order and the address, base + offset, wraps as the
/// processor's 32-bit linear addresses do. The base's low bytes are below 4 GB; the access byte
/// (5), the byte with D (6) and the base's top byte (7) are at 0, 1 and 2. Plain additions there
/// panicked in a checked build.
#[test]
fn int31_000c_descriptor_wraps_at_4_gb() {
    use crate::flat::dpmi::code16_noted;
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_cx(4);
        call(&mut c, 0x0000);
        // Not the first two: 16-bit code is reported once per selector and process, and
        // int31_0009_000c_report_16_bit_code looks at those.
        let first = c.cpu.regs.get_ax();
        let (sel, es) = (first + 16, first + 24);
        assert!(!code16_noted(sel), "another test reported {sel:#x}");
        const AT: u32 = 0xffff_fffb;
        // Limit 0xffff, base 0x56012340, 16-bit code (access 0xfa, D clear).
        let d = [0xff, 0xff, 0x40, 0x23, 0x01, 0xfa, 0x0f, 0x56];
        for (k, b) in (0u32..).zip(d) {
            c.memory.write::<u8>(AT.wrapping_add(k), b);
        }
        runtime::dos::set_seg_base(es, AT);
        c.cpu.regs.es = es;
        c.cpu.regs.edi = 0;
        c.cpu.regs.set_bx(sel);
        call(&mut c, 0x000c);
        assert!(!cf(&c));
        assert_eq!(base(sel), 0x5601_2340);
        assert!(code16_noted(sel), "the access bytes");
        runtime::dos::set_seg_base(es, 0);
    });
}

/// 000Bh get descriptor (8 bytes at ES:EDI: limit 15-0, base 23-0, access, limit 19-16 and
/// flags, base 31-24), 000Ch set one from ES:EDI (its base is what the runtime uses).
#[test]
fn int31_000b_000c_descriptor() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_cx(1);
        call(&mut c, 0x0000);
        let sel = c.cpu.regs.get_ax();
        runtime::dos::set_seg_base(sel, 0x1234_5678);
        c.cpu.regs.set_bx(sel);
        c.cpu.regs.edi = 0x2000;
        call(&mut c, 0x000b);
        assert!(!cf(&c));
        let d = &c.memory.bytes[0x2000..0x2008];
        assert_eq!(&d[2..5], &[0x78, 0x56, 0x34]);
        assert_eq!(d[7], 0x12);
        assert_eq!(d[5] & 0x80, 0x80, "present");
        // Set it back with another base.
        c.memory.bytes[0x2002..0x2005].copy_from_slice(&[0x00, 0x00, 0x20]);
        c.memory.bytes[0x2007] = 0x00;
        call(&mut c, 0x000c);
        assert!(!cf(&c));
        assert_eq!(base(sel), 0x0020_0000);
        // SEL_CODE reports a readable code descriptor (0xFA), and 0009h updates access rights.
        c.cpu.regs.set_bx(SEL_CODE);
        call(&mut c, 0x000b);
        assert!(!cf(&c));
        assert_eq!(c.memory.bytes[0x2005], 0xfa);
        c.cpu.regs.set_bx(sel);
        c.cpu.regs.set_cx(u16::from_le_bytes([0xf0, 0xc0]));
        call(&mut c, 0x0009);
        assert!(!cf(&c));
        call(&mut c, 0x000b);
        assert!(!cf(&c));
        assert_eq!(c.memory.bytes[0x2005], 0xf0);
        assert_eq!(c.memory.bytes[0x2006], 0xcf);
    });
}

/// VERR and VERW in flat DOS answer from the DOS host's descriptor table (Intel SDM vol. 2C
/// VERR/VERW; H516): readable read-only data, writable data, readable/execute-only/conforming
/// code, ring-0/system descriptors, and null/freed/unallocated selectors, for both register
/// and memory operands, changing only ZF.
#[test]
fn verr_verw_dos_selectors() {
    run(|| {
        let mut c = ctx();
        runtime::dos::set_hooks(runtime::dos::Hooks {
            int: crate::flat::interrupt,
            port_in: crate::flat::hw::port_in,
            port_out: crate::flat::hw::port_out,
            descriptor: crate::flat::dpmi::descriptor,
        });
        let alloc = |c: &mut Context| -> u16 {
            c.cpu.regs.set_cx(1);
            call(c, 0x0000);
            assert!(!cf(c));
            c.cpu.regs.get_ax()
        };
        let set_access = |c: &mut Context, sel: u16, access: u8| {
            c.cpu.regs.set_bx(sel);
            c.cpu.regs.set_cx(u16::from_le_bytes([access, 0xc0]));
            call(c, 0x0009);
            assert!(!cf(c));
        };

        let rw_data = alloc(&mut c);
        let ro_data = alloc(&mut c);
        set_access(&mut c, ro_data, 0xf0); // present, DPL 3, S=1, data, W=0
        let xo_code = alloc(&mut c);
        set_access(&mut c, xo_code, 0xf8); // present, DPL 3, S=1, code, R=0
        let conf_code = alloc(&mut c);
        set_access(&mut c, conf_code, 0x9e); // present, DPL 0, S=1, conforming readable code
        let ring0_data = alloc(&mut c);
        set_access(&mut c, ring0_data, 0x92); // present, DPL 0, S=1, writable data (CPL 3 > DPL 0)
        let sys_desc = alloc(&mut c);
        set_access(&mut c, sys_desc, 0xe9); // present, DPL 3, S=0 (system TSS)
        // Alias of SEL_CODE is writable data (DPMI 000Ah); allocate before freeing `freed`
        // so `freed` stays unallocated.
        c.cpu.regs.set_bx(SEL_CODE);
        call(&mut c, 0x000a);
        assert!(!cf(&c));
        let code_alias = c.cpu.regs.get_ax();
        let freed = alloc(&mut c);
        c.cpu.regs.set_bx(freed);
        call(&mut c, 0x0001);
        assert!(!cf(&c));

        let cases = [
            ("SEL_DATA (writable data)", SEL_DATA, true, true),
            ("allocated writable data", rw_data, true, true),
            ("code alias (writable data)", code_alias, true, true),
            ("read-only data", ro_data, true, false),
            ("SEL_CODE (readable code)", SEL_CODE, true, false),
            ("execute-only code", xo_code, false, false),
            ("conforming ring-0 readable code", conf_code, true, false),
            ("non-conforming ring-0 data", ring0_data, false, false),
            ("system descriptor (S=0)", sys_desc, false, false),
            ("null selector 0", 0x0000, false, false),
            ("null selector 3", 0x0003, false, false),
            ("freed selector", freed, false, false),
            ("unallocated selector", 0x1234, false, false),
            ("past-table selector", 0xfffb, false, false),
        ];

        // 0x4000: verr dx; ret (0f 00 e2 c3), 0x4010: verw dx; ret (0f 00 ea c3),
        // 0x4020: verr word ptr [esi]; ret (0f 00 26 c3),
        // 0x4030: verw word ptr [esi]; ret (0f 00 2e c3).
        let forms: [(u32, &[u8], bool); 4] = [
            (0x4000, &[0x0f, 0x00, 0xe2, 0xc3], false),
            (0x4010, &[0x0f, 0x00, 0xea, 0xc3], true),
            (0x4020, &[0x0f, 0x00, 0x26, 0xc3], false),
            (0x4030, &[0x0f, 0x00, 0x2e, 0xc3], true),
        ];
        for (pc, bytes, _) in forms {
            c.memory.bytes[pc as usize..pc as usize + bytes.len()].copy_from_slice(bytes);
        }

        const OTHER_FLAGS: Flags = Flags::CF
            .union(Flags::PF)
            .union(Flags::SF)
            .union(Flags::OF)
            .union(Flags::DF);
        let gprs = |c: &Context| {
            let r = &c.cpu.regs;
            [r.eax, r.ecx, r.edx, r.ebx, r.esi, r.edi, r.esp, r.ebp]
        };
        for (what, sel, readable, writable) in cases {
            for (pc, bytes, write) in forms {
                let want_zf = if write { writable } else { readable };
                for init_zf in [false, true] {
                    let mut flags = OTHER_FLAGS;
                    flags.set(Flags::ZF, init_zf);
                    c.cpu.flags = flags;
                    c.cpu.regs.eax = 0x1111_2222;
                    c.cpu.regs.ecx = 0x3333_4444;
                    c.cpu.regs.edx = 0x5a5a_0000 | sel as u32;
                    c.cpu.regs.ebx = 0x7777_8888;
                    c.cpu.regs.esi = 0x4100;
                    c.cpu.regs.edi = 0x9999_aaaa;
                    c.cpu.regs.esp = 0x5000;
                    c.cpu.regs.ebp = 0xbbbb_cccc;
                    c.memory.write::<u32>(0x4100, 0xa5a5_0000 | sel as u32);
                    c.memory
                        .write::<u32>(0x5000, runtime::RETURN_FROM_X86_ADDR32);
                    let mut want_gprs = gprs(&c);
                    want_gprs[6] = 0x5004; // ret popped the return address
                    let next = runtime::interp_api::refused(&mut c, pc);
                    assert_eq!(
                        next,
                        runtime::RETURN_FROM_X86_ADDR32,
                        "{what} {bytes:02x?}: next pc"
                    );
                    assert_eq!(
                        c.cpu.flags.contains(Flags::ZF),
                        want_zf,
                        "{what} {bytes:02x?} init_zf={init_zf}: ZF"
                    );
                    assert_eq!(
                        c.cpu.flags & OTHER_FLAGS,
                        OTHER_FLAGS,
                        "{what} {bytes:02x?}: other flags changed"
                    );
                    assert_eq!(gprs(&c), want_gprs, "{what} {bytes:02x?}: regs changed");
                }
            }
        }
    });
}

/// DPMI descriptor consistency (H519): 0008h/0009h/000Bh/000Ch and `lsl` agree on limits and
/// granularity; 000Ch rights round-trip and reset on free/re-alloc; TI (GDT vs LDT) distinguishes
/// selectors; fixed selectors use ring 3 (matching CPL 3); `lar`/`lsl` enforce privilege and
/// system-descriptor type lists.
#[test]
fn int31_0008_0009_000b_000c_limits_rights_ti_and_ring() {
    use crate::flat::{SEL_BIOS_DATA, SEL_ENV, SEL_ISR_STACK, SEL_PSP};
    run(|| {
        let mut c = ctx();
        runtime::dos::set_hooks(runtime::dos::Hooks {
            int: crate::flat::interrupt,
            port_in: crate::flat::hw::port_in,
            port_out: crate::flat::hw::port_out,
            descriptor: crate::flat::dpmi::descriptor,
        });

        // 1. Fixed LDT selectors are ring 3 (matching CPL 3 and allocated selectors).
        for sel in [SEL_CODE, SEL_DATA, SEL_PSP, SEL_ENV, SEL_ISR_STACK] {
            assert_eq!(sel & 7, 7, "fixed LDT selector {sel:#x} must be TI=1 RPL=3");
        }
        assert_eq!(SEL_BIOS_DATA, 0x40);

        c.cpu.regs.set_cx(1);
        call(&mut c, 0x0000);
        assert!(!cf(&c));
        let sel = c.cpu.regs.get_ax();
        assert_eq!(sel & 7, 7);

        // Building an access byte from `cs & 3` stores DPL 3 and passes verr/verw/lar/lsl.
        let cs_dpl_access = (((SEL_CODE & 3) as u8) << 5) | 0x92;
        assert_eq!(cs_dpl_access, 0xf2);
        c.cpu.regs.set_bx(sel);
        c.cpu.regs.set_cx(u16::from_le_bytes([cs_dpl_access, 0xc0]));
        call(&mut c, 0x0009);
        assert!(!cf(&c));
        assert!(runtime::dos::verify_selector(sel, false));
        assert!(runtime::dos::verify_selector(sel, true));
        assert!(runtime::dos::accessible_descriptor(sel, false).is_some());
        assert!(runtime::dos::accessible_descriptor(sel, true).is_some());

        // 2. Limit consistency: 0009h CX=40F2h (G=0) -> 0008h FFFF:FFFF restores G=1 (4 GB)
        //    in both 000Bh and lsl.
        c.cpu.regs.set_bx(sel);
        c.cpu.regs.set_cx(0x40f2);
        call(&mut c, 0x0009);
        assert!(!cf(&c));
        c.cpu.regs.edi = 0x2000;
        call(&mut c, 0x000b);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u16>(0x2000), 0xffff);
        assert_eq!(c.memory.bytes[0x2006], 0x4f);
        assert_eq!(
            runtime::dos::descriptor(sel).map(|d| d.limit),
            Some(0x000f_ffff)
        );
        c.cpu.regs.set_cx(0xffff);
        c.cpu.regs.set_dx(0xffff);
        call(&mut c, 0x0008);
        assert!(!cf(&c));
        call(&mut c, 0x000b);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u16>(0x2000), 0xffff);
        assert_eq!(c.memory.bytes[0x2006], 0xcf);
        assert_eq!(
            runtime::dos::descriptor(sel).map(|d| d.limit),
            Some(0xffff_ffff)
        );
        // Byte-granularity limit (64 KB) clears G.
        c.cpu.regs.set_cx(0x0000);
        c.cpu.regs.set_dx(0xffff);
        call(&mut c, 0x0008);
        assert!(!cf(&c));
        call(&mut c, 0x000b);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u16>(0x2000), 0xffff);
        assert_eq!(c.memory.bytes[0x2006], 0x40);
        assert_eq!(
            runtime::dos::descriptor(sel).map(|d| d.limit),
            Some(0x0000_ffff)
        );

        // 3. Rights and limit set by 000Ch round-trip through 000Bh, verr/verw, and lsl.
        let raw_desc = [0x34, 0x12, 0x78, 0x56, 0x34, 0xf0, 0xc5, 0x12];
        c.memory.write::<[u8; 8]>(0x2000, raw_desc);
        c.cpu.regs.set_bx(sel);
        c.cpu.regs.edi = 0x2000;
        call(&mut c, 0x000c);
        assert!(!cf(&c));
        c.memory.write::<[u8; 8]>(0x2000, [0; 8]);
        call(&mut c, 0x000b);
        assert!(!cf(&c));
        assert_eq!(&c.memory.bytes[0x2000..0x2008], &raw_desc);
        assert_eq!(
            runtime::dos::descriptor(sel),
            Some(runtime::dos::Descriptor {
                limit: 0x5123_4fff,
                rights: 0x00c0_f000,
            })
        );
        assert!(runtime::dos::verify_selector(sel, false));
        assert!(!runtime::dos::verify_selector(sel, true));

        // 4. TI (GDT vs LDT) bit is checked: GDT counterpart of LDT `sel` does not match,
        //    and LDT counterpart of GDT `SEL_BIOS_DATA` does not match.
        let gdt_twin = sel & !4;
        assert!(runtime::dos::descriptor(gdt_twin).is_none());
        assert!(!runtime::dos::verify_selector(gdt_twin, false));
        assert!(runtime::dos::accessible_descriptor(gdt_twin, false).is_none());
        c.cpu.regs.set_bx(gdt_twin);
        call(&mut c, 0x0001);
        assert!(cf(&c), "freeing GDT twin of LDT selector must fail");
        assert!(runtime::dos::descriptor(sel & !3).is_some()); // same LDT slot, RPL 0
        assert!(runtime::dos::descriptor(SEL_BIOS_DATA).is_some());
        assert!(runtime::dos::descriptor(SEL_BIOS_DATA | 7).is_none());

        // 5. LAR and LSL enforce privilege and system-descriptor types (Intel SDM Tables 3-54/3-56).
        let set_access = |c: &mut Context, access: u8| {
            c.cpu.regs.set_bx(sel);
            c.cpu.regs.set_cx(u16::from_le_bytes([access, 0xc0]));
            call(c, 0x0009);
            assert!(!cf(c));
        };
        // 0009h CL=92h (DPL 0 non-conforming data): verr, verw, lar, lsl all fail.
        set_access(&mut c, 0x92);
        assert!(!runtime::dos::verify_selector(sel, false));
        assert!(!runtime::dos::verify_selector(sel, true));
        assert!(runtime::dos::accessible_descriptor(sel, false).is_none());
        assert!(runtime::dos::accessible_descriptor(sel, true).is_none());
        // 32-bit call gate (S=0, DPL 3, type 12 = 0xEC): lar succeeds, lsl/verr/verw fail.
        set_access(&mut c, 0xec);
        assert!(!runtime::dos::verify_selector(sel, false));
        assert!(!runtime::dos::verify_selector(sel, true));
        assert_eq!(
            runtime::dos::accessible_descriptor(sel, false).map(|d| d.rights),
            Some(0x00c0_ec00)
        );
        assert!(runtime::dos::accessible_descriptor(sel, true).is_none());
        // Available 32-bit TSS (S=0, DPL 3, type 9 = 0xE9): lar and lsl succeed, verr/verw fail.
        set_access(&mut c, 0xe9);
        assert!(!runtime::dos::verify_selector(sel, false));
        assert!(!runtime::dos::verify_selector(sel, true));
        assert!(runtime::dos::accessible_descriptor(sel, false).is_some());
        assert!(runtime::dos::accessible_descriptor(sel, true).is_some());
        // 32-bit interrupt gate (S=0, DPL 3, type 14 = 0xEE): all four fail.
        set_access(&mut c, 0xee);
        assert!(runtime::dos::accessible_descriptor(sel, false).is_none());
        assert!(runtime::dos::accessible_descriptor(sel, true).is_none());
        // Conforming ring-0 readable code (0x9E): verr, lar, lsl succeed; verw fails.
        set_access(&mut c, 0x9e);
        assert!(runtime::dos::verify_selector(sel, false));
        assert!(!runtime::dos::verify_selector(sel, true));
        assert!(runtime::dos::accessible_descriptor(sel, false).is_some());
        assert!(runtime::dos::accessible_descriptor(sel, true).is_some());
        // Conforming ring-0 execute-only code (0x9C): lar, lsl succeed; verr, verw fail.
        set_access(&mut c, 0x9c);
        assert!(!runtime::dos::verify_selector(sel, false));
        assert!(!runtime::dos::verify_selector(sel, true));
        assert!(runtime::dos::accessible_descriptor(sel, false).is_some());
        assert!(runtime::dos::accessible_descriptor(sel, true).is_some());

        // 6. Freeing and re-allocating resets rights and limit to default 4 GB writable data.
        c.cpu.regs.set_bx(sel);
        call(&mut c, 0x0001);
        assert!(!cf(&c));
        assert!(runtime::dos::descriptor(sel).is_none());
        c.cpu.regs.set_cx(1);
        call(&mut c, 0x0000);
        assert!(!cf(&c));
        let reused = c.cpu.regs.get_ax();
        assert_eq!(reused, sel);
        c.cpu.regs.set_bx(reused);
        c.cpu.regs.edi = 0x2000;
        call(&mut c, 0x000b);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u16>(0x2000), 0xffff);
        assert_eq!(c.memory.bytes[0x2005], 0xf2);
        assert_eq!(c.memory.bytes[0x2006], 0xcf);
        assert_eq!(
            runtime::dos::descriptor(reused),
            Some(runtime::dos::Descriptor {
                limit: 0xffff_ffff,
                rights: 0x00c0_f200,
            })
        );
    });
}

/// 0100h allocate DOS memory (BX paragraphs -> AX real-mode segment, DX a selector for it),
/// 0102h resize, 0101h free (DX selector): the block is below 1 MB, the selector's base is
/// segment * 16; too large fails with 08h and BX = the largest available.
#[test]
fn int31_0100_0101_0102_dos_memory() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_bx(0x100);
        call(&mut c, 0x0100);
        assert!(!cf(&c));
        let (seg, sel) = (c.cpu.regs.get_ax(), c.cpu.regs.get_dx());
        assert!(
            (seg as u32) * 16 + 0x1000 <= 0xa0000,
            "below the video memory"
        );
        assert_eq!(base(sel), seg as u32 * 16);
        c.cpu.regs.set_bx(0x100);
        call(&mut c, 0x0100);
        let seg2 = c.cpu.regs.get_ax();
        assert!(seg2 >= seg + 0x100 || seg2 + 0x100 <= seg, "blocks overlap");
        // Too large for 640 KB.
        c.cpu.regs.set_bx(0xffff);
        call(&mut c, 0x0100);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 8);
        let largest = c.cpu.regs.get_bx();
        assert!(largest > 0 && largest < 0xa000);
        // Shrink the first in place.
        c.cpu.regs.set_dx(sel);
        c.cpu.regs.set_bx(0x80);
        call(&mut c, 0x0102);
        assert!(!cf(&c));
        // Free it; again: 09h.
        c.cpu.regs.set_dx(sel);
        call(&mut c, 0x0101);
        assert!(!cf(&c));
        c.cpu.regs.set_dx(sel);
        call(&mut c, 0x0101);
        assert!(cf(&c));
    });
}

/// 0200h get and 0201h set a real-mode interrupt vector (BL; CX:DX segment:offset): the
/// interrupt vector table at linear 0.
#[test]
fn int31_0200_0201_real_vectors() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_bl(0x1c);
        c.cpu.regs.set_cx(0x1234);
        c.cpu.regs.set_dx(0x5678);
        call(&mut c, 0x0201);
        assert!(!cf(&c));
        assert_eq!(c.memory.read::<u16>(0x1c * 4), 0x5678);
        assert_eq!(c.memory.read::<u16>(0x1c * 4 + 2), 0x1234);
        c.memory.write::<u16>(0x08 * 4, 0xfea5);
        c.memory.write::<u16>(0x08 * 4 + 2, 0xf000);
        c.cpu.regs.set_bl(0x08);
        call(&mut c, 0x0200);
        assert!(!cf(&c));
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), (0xf000, 0xfea5));
    });
}

/// 0204h get and 0205h set a protected-mode interrupt vector (BL; CX:EDX selector:offset);
/// 0202h/0203h the exception handlers (a default one, set accepted).
#[test]
fn int31_0202_0203_0204_0205_pm_vectors() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_bl(0x08);
        call(&mut c, 0x0204);
        assert_eq!(c.cpu.regs.get_cx(), SEL_CODE, "the default handler");
        c.cpu.regs.set_bl(0x08);
        c.cpu.regs.set_cx(SEL_CODE);
        c.cpu.regs.edx = 0x0040_1000;
        call(&mut c, 0x0205);
        assert!(!cf(&c));
        assert_eq!(state().pm_vectors[8], (SEL_CODE, 0x0040_1000));
        c.cpu.regs.set_bl(0x08);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.edx = 0;
        call(&mut c, 0x0204);
        assert_eq!(
            (c.cpu.regs.get_cx(), c.cpu.regs.edx),
            (SEL_CODE, 0x0040_1000)
        );
        c.cpu.regs.set_bl(0x0d);
        call(&mut c, 0x0202);
        assert!(!cf(&c));
        assert_eq!(
            (c.cpu.regs.get_cx(), c.cpu.regs.edx),
            (SEL_CODE, DEFAULT_EXCEPTION)
        );
        call(&mut c, 0x0203);
        assert!(!cf(&c));
    });
}

/// 0300h simulate a real-mode interrupt (BL, the 50-byte call structure at ES:EDI): the
/// service runs on the structure's registers and its results come back in the structure;
/// the caller's own registers are kept. Here int 21h 30h (DOS version) and int 21h 2Ah.
#[test]
fn int31_0300_simulate_real_interrupt() {
    run(|| {
        let mut c = ctx();
        let at = 0x2000u32;
        c.memory.bytes[at as usize..at as usize + 0x32].fill(0);
        c.memory.write::<u32>(at + 0x1c, 0x3000); // eax
        c.cpu.regs.set_bl(0x21);
        c.cpu.regs.set_bh(0);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.edi = at;
        c.cpu.regs.esi = 0xdead_beef;
        call(&mut c, 0x0300);
        assert!(!cf(&c));
        assert_eq!(
            c.memory.read::<u32>(at + 0x1c) & 0xffff,
            0x1406,
            "DOS 6.20 in the structure's eax"
        );
        assert_eq!(
            c.cpu.regs.esi, 0xdead_beef,
            "the caller's registers are kept"
        );
        assert_eq!(c.cpu.regs.edi, at);
    });
}

/// 0303h allocate a real-mode callback (DS:ESI the procedure, ES:EDI its call structure ->
/// CX:DX the real-mode address), 0304h free one (CX:DX): addresses are distinct, the spec's
/// 16 are there, a 17th fails, freeing an unknown address fails.
#[test]
fn int31_0303_0304_callbacks() {
    run(|| {
        let mut c = ctx();
        let mut seen = Vec::new();
        for i in 0..CALLBACKS {
            c.cpu.regs.esi = 0x40_0000 + i as u32;
            c.cpu.regs.edi = 0x2000;
            call(&mut c, 0x0303);
            assert!(!cf(&c), "callback {i}");
            let a = (c.cpu.regs.get_cx(), c.cpu.regs.get_dx());
            assert!(!seen.contains(&a));
            // Not the BIOS iret every vector starts at.
            assert_ne!(a, (0xf000, 0xff53));
            seen.push(a);
        }
        assert_eq!(
            state().callbacks[3],
            Some((SEL_DATA, 0x40_0003, SEL_DATA, 0x2000))
        );
        call(&mut c, 0x0303);
        assert!(cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 0x8015);
        let (seg, ofs) = callback_address(5);
        c.cpu.regs.set_cx(seg);
        c.cpu.regs.set_dx(ofs);
        call(&mut c, 0x0304);
        assert!(!cf(&c));
        assert!(state().callbacks[5].is_none());
        c.cpu.regs.set_cx(seg);
        c.cpu.regs.set_dx(ofs);
        call(&mut c, 0x0304);
        assert!(cf(&c), "freed twice");
        // Freed: allocated again.
        call(&mut c, 0x0303);
        assert!(!cf(&c));
        assert_eq!((c.cpu.regs.get_cx(), c.cpu.regs.get_dx()), (seg, ofs));
    });
}

/// 0400h get version: 0.90 (AH major, AL minor 5Ah), BX flags bit 0 (32-bit host), CL the
/// processor (4 = 486), DH/DL the PIC base vectors (08h, 70h).
#[test]
fn int31_0400_version() {
    run(|| {
        let mut c = ctx();
        call(&mut c, 0x0400);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 0x005a);
        assert_eq!(c.cpu.regs.get_bx() & 1, 1);
        assert_eq!(c.cpu.regs.get_cl(), 4);
        assert_eq!(c.cpu.regs.get_dx(), 0x0870);
    });
}

/// 0500h free memory information (48 bytes at ES:EDI; unsupported fields -1): offset 0 the
/// largest block available in bytes, which 0501h can then allocate.
#[test]
fn int31_0500_free_memory_info() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.edi = 0x2000;
        call(&mut c, 0x0500);
        assert!(!cf(&c));
        let largest = c.memory.read::<u32>(0x2000);
        assert!(largest >= 0x10_0000, "{largest:#x}");
        assert_eq!(
            c.memory.read::<u32>(0x2004),
            largest / 4096,
            "max unlocked pages"
        );
        assert_eq!(c.memory.read::<u32>(0x2024), 0xffff_ffff, "unsupported: -1");
        let total = c.memory.read::<u32>(0x2018);
        assert!(total * 4096 >= largest);
        let before = c.memory.read::<u32>(0x2014);
        c.cpu.regs.set_bx(0x0001);
        c.cpu.regs.set_cx(0x0000);
        call(&mut c, 0x0501);
        assert!(!cf(&c));
        c.cpu.regs.edi = 0x2000; // 0501h returned the handle in SI:DI
        call(&mut c, 0x0500);
        assert_eq!(
            c.memory.read::<u32>(0x2014),
            before - 16,
            "64 KB = 16 pages fewer free"
        );
    });
}

/// 0501h allocate (BX:CX bytes -> BX:CX linear address, SI:DI handle), 0503h resize (keeps
/// the contents, the block may move), 0502h free (SI:DI): blocks are zeroed and don't
/// overlap; a freed handle is invalid (8023h); too large fails.
#[test]
fn int31_0501_0502_0503_memory_blocks() {
    run(|| {
        let mut c = ctx();
        let alloc = |c: &mut Context, size: u32| -> Option<(u32, u32)> {
            c.cpu.regs.set_bx((size >> 16) as u16);
            c.cpu.regs.set_cx(size as u16);
            call(c, 0x0501);
            (!cf(c)).then(|| {
                let r = &c.cpu.regs;
                (
                    (r.get_bx() as u32) << 16 | r.get_cx() as u32,
                    (r.get_si() as u32) << 16 | r.get_di() as u32,
                )
            })
        };
        let (a, ha) = alloc(&mut c, 0x2000).expect("alloc");
        assert!(
            c.memory.bytes[a as usize..][..0x2000]
                .iter()
                .all(|&b| b == 0)
        );
        c.memory.bytes[a as usize..][..0x2000].fill(0x5a);
        let (b, hb) = alloc(&mut c, 0x1000).expect("alloc");
        assert!(b >= a + 0x2000 || b + 0x1000 <= a, "blocks overlap");
        assert_ne!(ha, hb);
        // Resize a to 64 KB (b is in the way: it may move): the contents come along, the new
        // part is zeroed.
        c.cpu.regs.set_si((ha >> 16) as u16);
        c.cpu.regs.set_di(ha as u16);
        c.cpu.regs.set_bx(0x0001);
        c.cpu.regs.set_cx(0x0000);
        call(&mut c, 0x0503);
        assert!(!cf(&c));
        let a2 = (c.cpu.regs.get_bx() as u32) << 16 | c.cpu.regs.get_cx() as u32;
        assert!(
            c.memory.bytes[a2 as usize..][..0x2000]
                .iter()
                .all(|&x| x == 0x5a)
        );
        assert!(
            c.memory.bytes[a2 as usize + 0x2000..][..0xe000]
                .iter()
                .all(|&x| x == 0)
        );
        let ha2 = (c.cpu.regs.get_si() as u32) << 16 | c.cpu.regs.get_di() as u32;
        // 0502h frees it; again fails.
        for (h, ok) in [(ha2, true), (ha2, false), (hb, true)] {
            c.cpu.regs.set_si((h >> 16) as u16);
            c.cpu.regs.set_di(h as u16);
            call(&mut c, 0x0502);
            assert_eq!(!cf(&c), ok, "free {h:#x}");
            if !ok {
                assert_eq!(c.cpu.regs.get_ax(), 0x8023);
            }
        }
        // More than there is: 8013h.
        assert_eq!(alloc(&mut c, 0xffff_0000), None);
        assert_eq!(c.cpu.regs.get_ax(), 0x8013);
    });
}

/// 0600h-0603h lock and unlock (nothing pages: accepted), 0604h page size (BX:CX = 4096).
#[test]
fn int31_0600_0604_paging() {
    run(|| {
        let mut c = ctx();
        for ax in 0x0600..=0x0603 {
            call(&mut c, ax);
            assert!(!cf(&c), "{ax:04x}h");
        }
        call(&mut c, 0x0604);
        assert!(!cf(&c));
        assert_eq!((c.cpu.regs.get_bx(), c.cpu.regs.get_cx()), (0, 4096));
    });
}

/// 0800h physical address mapping (BX:CX physical, SI:DI size -> BX:CX linear): the first
/// megabyte maps to itself; the VBE framebuffer's physical address to where it is in guest
/// memory; an address with no device maps to memory reading FFh (an empty bus), the same
/// range again to the same place, a part of it inside it. 0801h free: accepted.
#[test]
fn int31_0800_0801_physical_mapping() {
    run(|| {
        let mut c = ctx();
        let map = |c: &mut Context, phys: u32, size: u32| -> Option<u32> {
            c.cpu.regs.set_bx((phys >> 16) as u16);
            c.cpu.regs.set_cx(phys as u16);
            c.cpu.regs.set_si((size >> 16) as u16);
            c.cpu.regs.set_di(size as u16);
            call(c, 0x0800);
            (!cf(c)).then(|| (c.cpu.regs.get_bx() as u32) << 16 | c.cpu.regs.get_cx() as u32)
        };
        assert_eq!(map(&mut c, 0xa0000, 0x10000), Some(0xa0000));
        let phys = crate::flat::vga::LFB_PHYS;
        assert_eq!(map(&mut c, phys, 0x1000), Some(crate::flat::vga::LFB_BASE));
        let lin = map(&mut c, 0xfebf_0000, 0x2000).expect("an absent device maps");
        assert!(lin >= 0x10_0000 && (lin as usize) + 0x2000 <= MEM);
        assert!(
            c.memory.bytes[lin as usize..][..0x2000]
                .iter()
                .all(|&b| b == 0xff)
        );
        assert_eq!(
            map(&mut c, 0xfebf_0000, 0x2000),
            Some(lin),
            "the same range again"
        );
        assert_eq!(
            map(&mut c, 0xfebf_1000, 0x100),
            Some(lin + 0x1000),
            "a part of it"
        );
        call(&mut c, 0x0801);
        assert!(!cf(&c));
    });
}

/// 0900h disable, 0901h enable, 0902h get the virtual interrupt state: AL = the state before
/// (0 disabled, 1 enabled).
#[test]
fn int31_0900_0901_0902_interrupt_state() {
    run(|| {
        let mut c = ctx();
        call(&mut c, 0x0900);
        assert_eq!(c.cpu.regs.get_al(), 1);
        assert!(!runtime::dos::interrupts_enabled());
        call(&mut c, 0x0902);
        assert_eq!(c.cpu.regs.get_al(), 0);
        call(&mut c, 0x0901);
        assert_eq!(c.cpu.regs.get_al(), 0);
        assert!(runtime::dos::interrupts_enabled());
        call(&mut c, 0x0902);
        assert_eq!(c.cpu.regs.get_al(), 1);
    });
}

/// 0A00h vendor API entry point: none (CF set); 0E00h coprocessor status (AX bit 0 enabled,
/// bit 2 present, bits 7-4 the type, 4 = 80487): 0045h; 0E01h set emulation: accepted.
#[test]
fn int31_0a00_0e00_0e01() {
    run(|| {
        let mut c = ctx();
        call(&mut c, 0x0a00);
        assert!(cf(&c));
        call(&mut c, 0x0e00);
        assert!(!cf(&c));
        assert_eq!(c.cpu.regs.get_ax(), 0x0045);
        call(&mut c, 0x0e01);
        assert!(!cf(&c));
    });
}

/// A DOS/4G-style client sizing a pool from 0500h (issue 1860: the Earthworm Jim demo, replayed):
/// after its 0x8000 and 0x65e000 blocks it reads 0500h (RBIL INT 31/AX=0500h: 00h the largest
/// free block in bytes, 14h the free pages, 18h the total), keeps 512 KB of the largest block
/// and asks for the rest as 64 KB blocks that each cost 0x11000; its C heap's later 0x8000
/// block must still fit. The default 16 MB machine (its pool: 15 MB less the image) leaves that
/// reserve; a 48 MB pool
/// (a 64 MB guest's heap, the old default) doesn't, and the game stopped ("ABNORMAL
/// TERMINATION"). The fields agree with the cap: free pages cover the largest block, the total
/// fits under the machine's memory.
#[test]
fn int31_0500_sized_pool_keeps_its_reserve() {
    fn replay(end: u32) -> (u32, bool) {
        let mut c = ctx();
        state().heap = crate::flat::dpmi::Arena::new(crate::flat::HEAP_START, end, 0x1000, 0);
        let alloc = |c: &mut Context, size: u32| -> bool {
            c.cpu.regs.set_bx((size >> 16) as u16);
            c.cpu.regs.set_cx(size as u16);
            call(c, 0x0501);
            !cf(c)
        };
        assert!(alloc(&mut c, 0x1000) && alloc(&mut c, 0x8000) && alloc(&mut c, 0x65e000));
        c.cpu.regs.edi = 0x2000;
        call(&mut c, 0x0500);
        let largest = c.memory.read::<u32>(0x2000);
        let free_pages = c.memory.read::<u32>(0x2014);
        let total_pages = c.memory.read::<u32>(0x2018);
        assert!(
            free_pages * 4096 >= largest,
            "free pages cover the largest block"
        );
        assert!(
            crate::flat::HEAP_START + total_pages * 4096 <= end,
            "the total fits under the machine's memory"
        );
        let blocks = largest.saturating_sub(0x8_0000) / 0x1_0000;
        let failed = (0..blocks).filter(|_| !alloc(&mut c, 0x11000)).count() as u32;
        let later = alloc(&mut c, 0x8000);
        (failed, later)
    }
    run(|| {
        let start = crate::flat::HEAP_START;
        let end = crate::flat::pool_end(start, 0x48_4000, crate::flat::ram_mb(None), 0x380_0000);
        assert_eq!(
            end - start,
            0xb7_c000,
            "15 MB of extended memory less the image's 3.5 MB"
        );
        assert_eq!(
            replay(end),
            (0, true),
            "a 16 MB machine: every block fits, the reserve holds"
        );
    });
    run(|| {
        let (failed, later) = replay(0x380_0000);
        assert!(
            failed > 0 && !later,
            "48 MB: the blocks eat the reserve ({failed} failed)"
        );
    });
}

/// 0500h and CMOS describe one machine (issue 1860): on the default 16 MB machine with
/// Earthworm Jim's image (to 0x484000), CMOS 17h/18h and 30h/31h say 15 MB of extended memory
/// and 0500h's total pages (18h, 0Ch) are that less the image above 1 MB, all of it free and
/// the largest block (00h) all of it, as a fresh DOS/4G host reports it.
#[test]
fn int31_0500_agrees_with_cmos() {
    run(|| {
        let mut c = ctx();
        let start = crate::flat::HEAP_START;
        let image_top = 0x48_4000;
        let end =
            crate::flat::pool_end(start, image_top, crate::flat::machine_ram_mb(), 0x380_0000);
        state().heap = crate::flat::dpmi::Arena::new(start, end, 0x1000, 0);
        let cmos = |c: &mut Context, i: u8| {
            crate::flat::hw::port_out(c, 0x70, 8, i as u32);
            crate::flat::hw::port_in(c, 0x71, 8)
        };
        let ext_kb = cmos(&mut c, 0x17) | cmos(&mut c, 0x18) << 8;
        assert_eq!(ext_kb, cmos(&mut c, 0x30) | cmos(&mut c, 0x31) << 8);
        assert_eq!(ext_kb, 15 * 1024, "the default machine: 16 MB");
        c.cpu.regs.edi = 0x2000;
        call(&mut c, 0x0500);
        let field = |c: &Context, off: u32| c.memory.read::<u32>(0x2000 + off);
        let image_kb = (image_top - 0x10_0000) / 1024;
        assert_eq!(
            field(&c, 0x18) * 4,
            ext_kb - image_kb,
            "total = CMOS less the image"
        );
        assert_eq!(field(&c, 0x0c), field(&c, 0x18));
        assert_eq!(field(&c, 0x14), field(&c, 0x18), "all of it free");
        assert_eq!(field(&c, 0x00), field(&c, 0x18) * 4096, "one block");
    });
}

/// The program's break grown over a freed 0501h block (int 21h 4Ah): code read there runs.
#[test]
fn int21_4a_code_in_a_freed_blocks_pages_runs() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_bx(0);
        c.cpu.regs.set_cx(0x1000);
        call(&mut c, 0x0501);
        assert!(!cf(&c));
        let at = (c.cpu.regs.get_bx() as u32) << 16 | c.cpu.regs.get_cx() as u32;
        assert_eq!(at, state().heap.base(), "the lowest block");
        call(&mut c, 0x0502); // (SI:DI is the handle 0501h returned.)
        assert!(!cf(&c));
        assert!(!runtime::interp_api::accepts(&c, at), "freed");

        c.set_sreg(0, SEL_DATA);
        c.cpu.regs.ebx = (at >> 12) + 1;
        c.cpu.regs.eax = 0x4a00;
        crate::flat::int21::int21(&mut c);
        assert!(!cf(&c));
        // add eax, 0x1234; ret
        c.memory.bytes[at as usize..][..6].copy_from_slice(&[0x05, 0x34, 0x12, 0, 0, 0xc3]);
        c.cpu.regs.esp = 0x5_0000;
        c.memory.write::<u32>(0x5_0000, 0xdead_beef);
        c.cpu.regs.eax = 1;
        assert_eq!(c.dispatch(at), 0xdead_beef);
        assert_eq!(c.cpu.regs.eax, 0x1235);
    });
}

/// 0501h allocations are registered as plausible interpreter code ranges so dynamically loaded
/// drivers/overlays execute in the interpreter instead of panicking with `unknown addr`; 0503h
/// updates the range on grow/shrink/move and 0502h unregisters it on free (issue #3136).
#[test]
fn int31_0501_executes_dynamic_code_and_tracks_resize_free() {
    run(|| {
        let mut c = ctx();
        let alloc = |c: &mut Context, size: u32| -> (u32, u32) {
            c.cpu.regs.set_bx((size >> 16) as u16);
            c.cpu.regs.set_cx(size as u16);
            call(c, 0x0501);
            assert!(!cf(c), "0501h alloc {size:#x} failed");
            let r = &c.cpu.regs;
            (
                (r.get_bx() as u32) << 16 | r.get_cx() as u32,
                (r.get_si() as u32) << 16 | r.get_di() as u32,
            )
        };
        let resize = |c: &mut Context, handle: u32, size: u32| -> (u32, u32) {
            c.cpu.regs.set_si((handle >> 16) as u16);
            c.cpu.regs.set_di(handle as u16);
            c.cpu.regs.set_bx((size >> 16) as u16);
            c.cpu.regs.set_cx(size as u16);
            call(c, 0x0503);
            assert!(!cf(c), "0503h resize {handle:#x} to {size:#x} failed");
            let r = &c.cpu.regs;
            (
                (r.get_bx() as u32) << 16 | r.get_cx() as u32,
                (r.get_si() as u32) << 16 | r.get_di() as u32,
            )
        };
        let free = |c: &mut Context, handle: u32| {
            c.cpu.regs.set_si((handle >> 16) as u16);
            c.cpu.regs.set_di(handle as u16);
            call(c, 0x0502);
            assert!(!cf(c), "0502h free {handle:#x} failed");
        };
        const SENTINEL: u32 = 0xdead_beef;
        const STACK: u32 = 0x5_0000;
        let run_code = |c: &mut Context, pc: u32, eax_in: u32| -> u32 {
            c.cpu.regs.esp = STACK;
            c.memory.write::<u32>(STACK, SENTINEL);
            c.cpu.regs.eax = eax_in;
            let ret = c.dispatch(pc);
            assert_eq!(ret, SENTINEL, "ret from {pc:#x}");
            c.cpu.regs.eax
        };
        let assert_unknown = |c: &mut Context, pc: u32, label: &str| {
            assert!(
                !runtime::interp_api::accepts(c, pc),
                "{label}: {pc:#x} should not be accepted"
            );
            c.cpu.regs.esp = STACK;
            c.memory.write::<u32>(STACK, SENTINEL);
            let res = std::panic::catch_unwind(AssertUnwindSafe(|| c.dispatch(pc)));
            assert!(res.is_err(), "{label}: dispatch({pc:#x}) should panic");
        };

        // 32-bit x86: `add eax, 0x1234; ret` (05 34 12 00 00 c3).
        const ADD_1234: [u8; 6] = [0x05, 0x34, 0x12, 0x00, 0x00, 0xc3];
        // 32-bit x86: `add eax, 0x5678; ret` (05 78 56 00 00 c3).
        const ADD_5678: [u8; 6] = [0x05, 0x78, 0x56, 0x00, 0x00, 0xc3];

        // 1. Allocate 1 page, write code, execute via dispatch.
        let (a, ha) = alloc(&mut c, 0x1000);
        c.memory.bytes[a as usize..][..ADD_1234.len()].copy_from_slice(&ADD_1234);
        assert_eq!(run_code(&mut c, a, 0x100), 0x1334);
        // Unallocated page next door is rejected.
        assert_unknown(&mut c, a + 0x1000, "unallocated page");

        // 2. Grow in place to 2 pages: second page becomes executable.
        let (a_grown, ha) = resize(&mut c, ha, 0x2000);
        assert_eq!(a_grown, a, "expected in-place grow");
        c.memory.bytes[(a + 0x1000) as usize..][..ADD_5678.len()].copy_from_slice(&ADD_5678);
        assert_eq!(run_code(&mut c, a + 0x1000, 0x200), 0x5878);

        // 3. Shrink back to 1 page: second page is unregistered and invalidated from cache.
        let (a_shrunk, ha) = resize(&mut c, ha, 0x1000);
        assert_eq!(a_shrunk, a, "expected in-place shrink");
        assert_unknown(&mut c, a + 0x1000, "shrunk tail page");
        assert_eq!(run_code(&mut c, a, 0x10), 0x1244);

        // 4. Allocate a blocker immediately after `a`, then grow `a` so it moves to `a2`.
        let (blocker, h_blocker) = alloc(&mut c, 0x1000);
        assert_eq!(blocker, a + 0x1000);
        let (a2, ha2) = resize(&mut c, ha, 0x3000);
        assert_ne!(a2, a, "expected moving resize");
        // Moved code runs at the new address; old address is no longer executable.
        assert_eq!(run_code(&mut c, a2, 0x40), 0x1274);
        assert_unknown(&mut c, a, "old address after move");

        // 5. Free both blocks: freed address is unregistered and fails dispatch.
        free(&mut c, ha2);
        free(&mut c, h_blocker);
        assert_unknown(&mut c, a2, "freed block");
    });
}
