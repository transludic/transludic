//! Tests for ntdll!LdrLoadDll, LoadLibraryEx error codes (hFile != 0, sharing violation,
//! 0-byte datafile), and FreeLibrary invalid/unloaded handle validation (A1-02 + A1-17).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const LOAD_LIBRARY_AS_DATAFILE: u32 = 0x2;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) -> u16 {
    let units: Vec<u16> = s.encode_utf16().collect();
    for (i, &u) in units.iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u16>(addr + (i as u32) * 2, u);
    }
    (units.len() * 2) as u16
}

#[test]
fn load_library_ex_errors_and_freelibrary_validation() {
    in_own_process(
        concat!(
            module_path!(),
            "::load_library_ex_errors_and_freelibrary_validation"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            let _dir = super::test_tmpdir::fresh_dir("winapi-modldr");
            init_state(0x40_0000, 0..0);
            register_export("comctl32.dll", "InitCommonControls", 0x100);
            register_export("kernel32.dll", "GetLastError", 0x104);

            put_a(&mut ctx, 0x2000, "testfile.dll");
            let hf = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                GENERIC_READ | GENERIC_WRITE,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x80,
                0,
            );
            assert!(!hf.is_invalid());

            // Non-NULL hFile -> ERROR_INVALID_PARAMETER (87).
            set_last_error(0xdead_beef);
            assert_eq!(
                LoadLibraryExA(&mut ctx, Ptr::new(0x2000), hf.to_raw(), 0),
                0
            );
            assert_eq!(last_error(), 87);

            // Locked file with NULL hFile -> ERROR_SHARING_VIOLATION (32).
            set_last_error(0xdead_beef);
            assert_eq!(LoadLibraryExA(&mut ctx, Ptr::new(0x2000), 0, 0), 0);
            assert_eq!(last_error(), 32);

            assert!(CloseHandle(&mut ctx, hf));

            // 0-byte datafile -> ERROR_FILE_INVALID (1006).
            set_last_error(0xdead_beef);
            assert_eq!(
                LoadLibraryExA(&mut ctx, Ptr::new(0x2000), 0, LOAD_LIBRARY_AS_DATAFILE),
                0
            );
            assert_eq!(last_error(), 1006);

            // FreeLibrary rejects offset handle (ERROR_BAD_EXE_FORMAT) and double-free
            // (ERROR_MOD_NOT_FOUND).
            put_a(&mut ctx, 0x2100, "comctl32.dll");
            let hm = LoadLibraryExA(&mut ctx, Ptr::new(0x2100), 0, LOAD_LIBRARY_AS_DATAFILE);
            assert_ne!(hm, 0);
            set_last_error(0xdead_beef);
            assert!(!FreeLibrary(&mut ctx, hm + 0x1230));
            assert_eq!(last_error(), 193);
            assert!(FreeLibrary(&mut ctx, hm));
            set_last_error(0xdead_beef);
            assert!(!FreeLibrary(&mut ctx, hm));
            assert_eq!(last_error(), 126);

            // LdrLoadDll loads a registered builtin and returns STATUS_DLL_NOT_FOUND for missing.
            let us = 0x3000;
            let str_buf = 0x3100;
            let out_h = 0x3200;
            let len = put_w(&mut ctx, str_buf, "kernel32.dll");
            ctx.memory.write::<u16>(us, len);
            ctx.memory.write::<u16>(us + 2, len + 2);
            ctx.memory.write::<u32>(us + 4, str_buf);
            ctx.memory.write::<u32>(out_h, 0);
            assert_eq!(crate::ntdll::LdrLoadDll(&mut ctx, 0, 0, us, out_h), 0);
            assert_ne!(ctx.memory.read::<u32>(out_h), 0);

            let len2 = put_w(&mut ctx, str_buf, "no_such_dll_xyz.dll");
            ctx.memory.write::<u16>(us, len2);
            ctx.memory.write::<u16>(us + 2, len2 + 2);
            assert_eq!(
                crate::ntdll::LdrLoadDll(&mut ctx, 0, 0, us, out_h),
                0xc000_0135
            );
        },
    );
}
