//! FormatMessage's system message table as Wine's kernel32 tests check it
//! (dlls/kernel32/tests/format_msg.c test_message_null_buffer 1180-1218,
//! test_message_from_hmodule 1453-1495, test_message_system_errors 1768-1794). Expected values
//! are those tests' (Windows' behaviour): they check that a message is found, never its text.
//! A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/format_msg.c (test expectations)

use super::*;
use crate::test_util::{context, in_own_process};

const FROM_SYSTEM: u32 = 0x1000;
const FROM_HMODULE: u32 = 0x800;
const IGNORE_INSERTS: u32 = 0x200;
const ARGUMENT_ARRAY: u32 = 0x2000;
const ALLOCATE_BUFFER: u32 = 0x100;
const LANG_NEUTRAL: u32 = 0;
const LANG_USER_DEFAULT: u32 = 0x400;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_MR_MID_NOT_FOUND: u32 = 317;
const OUT: u32 = 0x3000;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

/// format_msg.c 1186-1218: id 0 (ERROR_SUCCESS) is in the table, so a NULL buffer of size 0
/// or 1 is ERROR_INSUFFICIENT_BUFFER (not ERROR_MR_MID_NOT_FOUND); ALLOCATE_BUFFER with a NULL
/// pointer is ERROR_NOT_ENOUGH_MEMORY.
#[test]
fn null_buffer_with_a_system_message() {
    in_own_process(
        concat!(module_path!(), "::null_buffer_with_a_system_message"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for size in [0, 1] {
                set_last_error(0xdead_beef);
                assert_eq!(
                    FormatMessageA(&mut ctx, FROM_SYSTEM, 0, 0, 0, 0, size, 0),
                    0
                );
                assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER, "size {size}");
            }
            for size in [0, 1, 256] {
                set_last_error(0xdead_beef);
                let flags = FROM_SYSTEM | ALLOCATE_BUFFER;
                assert_eq!(FormatMessageA(&mut ctx, flags, 0, 0, 0, 0, size, 0), 0);
                assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY, "size {size}");
            }
        },
    );
}

/// format_msg.c 1464-1495 with kernel32's handle (no message table of its own here, so the
/// system table answers): ERROR_ARENA_TRASHED (7), E_ACCESSDENIED as a FACILITY_WIN32 HRESULT
/// and TRUST_E_NOSIGNATURE are found; ERROR_BAD_EXE_FORMAT (193) has an insert, so without
/// arguments it fails; 3044 isn't a message (ERROR_MR_MID_NOT_FOUND).
#[test]
fn system_messages_through_kernel32() {
    in_own_process(
        concat!(module_path!(), "::system_messages_through_kernel32"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().dlls.register_module("kernel32");
            put_a(&mut ctx, 0x2000, b"kernel32.dll\0");
            let h = GetModuleHandleA(&mut ctx, crate::Ptr::new(0x2000));
            assert!(h != 0);
            let flags = FROM_SYSTEM | FROM_HMODULE;
            for id in [7, 0x8007_0005, 0x800b_0100] {
                let n = FormatMessageA(&mut ctx, flags, h, id, LANG_NEUTRAL, OUT, 0x100, 0);
                assert!(n != 0, "id {id:#x}");
                let text = ctx.memory.read_str(OUT).to_string();
                assert_eq!(text.len(), n as usize);
                assert!(text.ends_with("\r\n"), "{text:?}");
            }
            for f in [flags, flags | ARGUMENT_ARRAY] {
                assert_eq!(
                    FormatMessageA(&mut ctx, f, h, 193, LANG_NEUTRAL, OUT, 0x100, 0),
                    0
                );
            }
            set_last_error(0xdead_beef);
            assert_eq!(
                FormatMessageA(&mut ctx, flags, h, 3044, LANG_NEUTRAL, OUT, 0x100, 0),
                0
            );
            assert_eq!(last_error(), ERROR_MR_MID_NOT_FOUND);
        },
    );
}

/// format_msg.c test_message_system_errors 1768-1794: E_NOTIMPL, E_FAIL and CRYPT_E_NO_MATCH
/// are found with IGNORE_INSERTS and LANG_USER_DEFAULT (the DXGI ones are Windows 8+, broken
/// before, and not required); FormatMessageW answers the same text.
#[test]
fn system_hresults() {
    in_own_process(concat!(module_path!(), "::system_hresults"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let flags = FROM_SYSTEM | IGNORE_INSERTS;
        for id in [0x8000_4001u32, 0x8000_4005, 0x8009_2009] {
            let n = FormatMessageA(&mut ctx, flags, 0, id, LANG_USER_DEFAULT, OUT, 0x100, 0);
            assert!(n != 0, "id {id:#x}");
            let a = ctx.memory.read_str(OUT).to_string();
            let nw = FormatMessageW(&mut ctx, flags, 0, id, LANG_USER_DEFAULT, OUT, 0x100, 0);
            assert_eq!(nw, n, "id {id:#x}");
            assert_eq!(ctx.memory.read_wstr(OUT).to_string_lossy(), a);
        }
    });
}
