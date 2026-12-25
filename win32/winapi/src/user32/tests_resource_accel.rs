//! CreateAcceleratorTableA/W, CopyAcceleratorTableA/W, DestroyAcceleratorTable,
//! TranslateAcceleratorA/W with created tables, and LoadString user32 priority (A2-06, A2-25, A2-26).

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const FVIRTKEY: u8 = 0x01;
const FNOINVERT: u8 = 0x02;

fn write_accel(ctx: &mut runtime::Context, addr: u32, entries: &[(u8, u16, u16)]) {
    let mut buf = Vec::with_capacity(entries.len() * 6);
    for &(f_virt, key, cmd) in entries {
        let kb = key.to_le_bytes();
        let cb = cmd.to_le_bytes();
        buf.extend_from_slice(&[f_virt, 0, kb[0], kb[1], cb[0], cb[1]]);
    }
    crate::guest::write_bytes(&mut ctx.memory, addr, &buf);
}

fn read_accel(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<(u8, u16, u16)> {
    let raw = crate::guest::bytes(&ctx.memory, addr, n * 6).unwrap();
    raw.chunks_exact(6)
        .map(|c| {
            (
                c[0],
                u16::from_le_bytes([c[2], c[3]]),
                u16::from_le_bytes([c[4], c[5]]),
            )
        })
        .collect()
}

#[test]
fn accelerator_table_create_copy_destroy() {
    in_own_process(
        concat!(module_path!(), "::accelerator_table_create_copy_destroy"),
        || {
            let mut ctx = context_of(0x10_0000);
            let ctx = &mut ctx;
            let src = 0x1_0000;
            let dst = 0x1_1000;

            // Zero count fails.
            write_accel(ctx, src, &[(0, 0, 0)]);
            assert_eq!(CreateAcceleratorTableA(ctx, src, 0), 0);
            assert_eq!(DestroyAcceleratorTable(ctx, 0), 0);

            // Multi-entry table with fVirt high bit masked to 0x7f.
            let entries = [
                (FVIRTKEY | FNOINVERT, b'A' as u16, 1000),
                (0xff, 0xffff, 0xffff),
                (0xf0, b'B' as u16, 0xfff0),
                (0x00, b'C' as u16, 0xfff0),
                (0x01, 0xffff, 0xfff0),
            ];
            write_accel(ctx, src, &entries);
            let h = CreateAcceleratorTableA(ctx, src, entries.len() as i32);
            assert_ne!(h, 0);

            // Query count with NULL dst ignores cAccelEntries.
            assert_eq!(CopyAcceleratorTableA(ctx, h, 0, 0), 5);
            assert_eq!(CopyAcceleratorTableA(ctx, h, 0, 1), 5);
            assert_eq!(CopyAcceleratorTableA(ctx, h, 0, 100), 5);

            // Partial copy.
            assert_eq!(CopyAcceleratorTableA(ctx, h, dst, 2), 2);
            assert_eq!(
                read_accel(ctx, dst, 2),
                vec![
                    (FVIRTKEY | FNOINVERT, b'A' as u16, 1000),
                    (0x7f, 0xffff, 0xffff),
                ]
            );

            // Full copy.
            assert_eq!(CopyAcceleratorTableA(ctx, h, dst, 5), 5);
            assert_eq!(
                read_accel(ctx, dst, 5),
                vec![
                    (FVIRTKEY | FNOINVERT, b'A' as u16, 1000),
                    (0x7f, 0xffff, 0xffff),
                    (0x70, b'B' as u16, 0xfff0),
                    (0x00, b'C' as u16, 0xfff0),
                    (0x01, 0xffff, 0xfff0),
                ]
            );

            // Destroy succeeds once, fails second time, and Copy returns 0 afterwards.
            assert_eq!(DestroyAcceleratorTable(ctx, h), 1);
            assert_eq!(DestroyAcceleratorTable(ctx, h), 0);
            assert_eq!(CopyAcceleratorTableA(ctx, h, 0, 0), 0);

            // Wide variant round-trips Unicode char key.
            write_accel(ctx, src, &[(0x00, 0x00e9, 42)]);
            let hw = CreateAcceleratorTableW(ctx, src, 1);
            assert_ne!(hw, 0);
            assert_eq!(CopyAcceleratorTableW(ctx, hw, dst, 1), 1);
            assert_eq!(read_accel(ctx, dst, 1), vec![(0x00, 0x00e9, 42)]);
            assert_eq!(DestroyAcceleratorTable(ctx, hw), 1);
        },
    );
}

#[test]
fn load_string_user32_builtin_takes_precedence() {
    in_own_process(
        concat!(
            module_path!(),
            "::load_string_user32_builtin_takes_precedence"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0x40_0000, 0..0);
            crate::kernel32::lock()
                .dlls
                .register_export("user32.dll", "MessageBoxA", 0x0100_0020);
            let user32 = crate::kernel32::lock()
                .dlls
                .module_handle("user32.dll")
                .unwrap();
            let buf = 0x1_0000;
            assert_eq!(LoadStringW(ctx, user32, 2, Ptr::new(buf), 64), 5);
            let got: Vec<u16> = (0..6)
                .map(|i| ctx.memory.read::<u16>(buf + i * 2))
                .collect();
            let mut exp: Vec<u16> = "Error".encode_utf16().collect();
            exp.push(0);
            assert_eq!(got, exp);
            // Missing ID in user32.dll returns 0 + ERROR_RESOURCE_NAME_NOT_FOUND.
            assert_eq!(LoadStringW(ctx, user32, 9999, Ptr::new(buf), 64), 0);
            assert_eq!(crate::kernel32::last_error(), 1814);
        },
    );
}
