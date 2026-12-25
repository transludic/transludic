//! Unit tests for DlgDirListA/W and DlgDirSelectExA/W.

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const LB_ADDSTRING: u32 = 0x0180;
const LB_SETCURSEL: u32 = 0x0186;
const LB_GETCOUNT: u32 = 0x018b;
const DDL_DRIVES: u32 = 0x4000;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn write_cstr(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

#[test]
fn dlg_dir_select_ex_formats_files_dirs_and_drives() {
    in_own_process(
        concat!(
            module_path!(),
            "::dlg_dir_select_ex_formats_files_dirs_and_drives"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            write_cstr(ctx, 0x1_0000, b"#32770");
            write_cstr(ctx, 0x1_0020, b"LISTBOX");
            let dlg = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_0000),
                Ptr::new(0),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                CW::from_abi(200),
                CW::from_abi(200),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            let lb = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_0020),
                Ptr::new(0),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                CW::from_abi(100),
                CW::from_abi(100),
                dlg,
                42,
                0x40_0000,
                Ptr::new(0),
            );

            for (i, s) in [&b"plainfile"[..], b"with.ext", b"[subdir]", b"[-c-]"]
                .iter()
                .enumerate()
            {
                let p = 0x1_0100 + (i as u32) * 32;
                write_cstr(ctx, p, s);
                SendMessageA(ctx, lb, LB_ADDSTRING, 0, p);
            }

            let out = 0x1_0300;
            SendMessageA(ctx, lb, LB_SETCURSEL, 0, 0);
            assert!(!DlgDirSelectExA(ctx, dlg, out, 64, 42));
            assert_eq!(
                crate::guest::bytes(&ctx.memory, out, 10).unwrap(),
                b"plainfile."
            );

            SendMessageA(ctx, lb, LB_SETCURSEL, 1, 0);
            assert!(!DlgDirSelectExA(ctx, dlg, out, 64, 42));
            assert_eq!(
                crate::guest::bytes(&ctx.memory, out, 8).unwrap(),
                b"with.ext"
            );

            SendMessageA(ctx, lb, LB_SETCURSEL, 2, 0);
            assert!(DlgDirSelectExA(ctx, dlg, out, 64, 42));
            assert_eq!(
                crate::guest::bytes(&ctx.memory, out, 7).unwrap(),
                b"subdir\\"
            );

            SendMessageA(ctx, lb, LB_SETCURSEL, 3, 0);
            assert!(DlgDirSelectExA(ctx, dlg, out, 64, 42));
            assert_eq!(crate::guest::bytes(&ctx.memory, out, 2).unwrap(), b"c:");

            // DlgDirListA with DDL_DRIVES populates drive entry and uppercases spec.
            let spec = 0x1_0400;
            write_cstr(ctx, spec, b"*.txt");
            assert_eq!(DlgDirListA(ctx, dlg, spec, 42, 0, DDL_DRIVES), 1);
            assert_eq!(crate::guest::bytes(&ctx.memory, spec, 5).unwrap(), b"*.TXT");
            assert!(SendMessageA(ctx, lb, LB_GETCOUNT, 0, 0) >= 1);

            // Reject non-wildcard non-directory spec.
            write_cstr(ctx, spec, b"no_such_dir_xyz");
            assert_eq!(DlgDirListA(ctx, dlg, spec, 42, 0, 0), 0);

            DestroyWindow(ctx, dlg);
        },
    );
}
