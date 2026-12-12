//! LoadStringW/A's missing string and user32's own string table (The Longest Journey's
//! LoadStringA). Expected values: Wine's dlls/user32/tests/resource.c test_LoadStringW
//! (string_table_tests, read from GetModuleHandle("user32.dll") on an English Windows, and the
//! missing-resource rows), ported below with attribution; never this implementation's output.
// Test code ported from Wine (dlls/user32/tests/resource.c), LGPL-2.1-or-later; attribution only.

use crate::{
    Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const BUF: u32 = 0x1_0000;
const ERROR_RESOURCE_NAME_NOT_FOUND: u32 = 1814;

fn wide_at(ctx: &runtime::Context, at: u32, n: usize) -> Vec<u16> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u16>(at + i * 2))
        .collect()
}

// provenance: wine-data dlls/user32/tests/resource.c test_LoadStringW (LGPL-2.1-or-later)
/// test_LoadStringW (resource.c 120-147): a missing string is 0 with
/// ERROR_RESOURCE_NAME_NOT_FOUND; with room, the buffer gets one NUL and nothing more; with a
/// 0 length the buffer is untouched.
#[test]
fn load_string_missing() {
    in_own_process(concat!(module_path!(), "::load_string_missing"), || {
        let mut ctx = context_of(0x20_0000);
        let ctx = &mut ctx;
        crate::kernel32::init_state(0x40_0000, 0..0);
        for i in 0..4 {
            ctx.memory.write::<u16>(BUF + i * 2, 0xcccc);
        }
        set_last_error(0xdeadbeef);
        assert_eq!(LoadStringW(ctx, 0, 0xdeadbeef, Ptr::new(BUF), 16), 0);
        assert_eq!(last_error(), ERROR_RESOURCE_NAME_NOT_FOUND, "129");
        assert_eq!(wide_at(ctx, BUF, 2), [0, 0xcccc]);

        ctx.memory.write::<u16>(BUF, 0xcccc);
        set_last_error(0xdeadbeef);
        assert_eq!(LoadStringW(ctx, 0, 0xdeadbeef, Ptr::new(BUF), 0), 0);
        assert_eq!(last_error(), ERROR_RESOURCE_NAME_NOT_FOUND, "138");
        assert_eq!(wide_at(ctx, BUF, 1), [0xcccc]);

        set_last_error(0xdeadbeef);
        assert_eq!(LoadStringW(ctx, 0, 0xdeadbeef, Ptr::new(BUF), 1), 0);
        assert_eq!(last_error(), ERROR_RESOURCE_NAME_NOT_FOUND, "146");

        set_last_error(0xdeadbeef);
        assert_eq!(LoadStringA(ctx, 0, 0xdeadbeef, BUF, 16), 0);
        assert_eq!(last_error(), ERROR_RESOURCE_NAME_NOT_FOUND);
    });
}

// provenance: wine-data dlls/user32/tests/resource.c string_table_tests (LGPL-2.1-or-later)
/// test_LoadStringW's builtin table (resource.c 109-117): user32.dll's strings by id, with
/// their lengths.
#[test]
fn load_string_user32_table() {
    in_own_process(
        concat!(module_path!(), "::load_string_user32_table"),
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
            for (id, want) in [
                (2, "Error"),
                (13, "&More Windows..."),
                (800, "OK"),
                (801, "Cancel"),
                (802, "&Abort"),
                (803, "&Retry"),
                (804, "&Ignore"),
                (805, "&Yes"),
                (806, "&No"),
                (807, "&Close"),
                (808, "Help"),
                (809, "&Try Again"),
                (810, "&Continue"),
            ] {
                let n = LoadStringW(ctx, user32, id, Ptr::new(BUF), 64);
                assert_eq!(n as usize, want.len(), "{id}");
                let got = wide_at(ctx, BUF, want.len() + 1);
                let mut exp: Vec<u16> = want.encode_utf16().collect();
                exp.push(0);
                assert_eq!(got, exp, "{id}");
                assert_eq!(LoadStringA(ctx, user32, id, BUF, 64) as usize, want.len());
                let a = crate::guest::cstr(&ctx.memory, BUF).unwrap_or_default();
                assert_eq!(a, want.as_bytes(), "{id}");
            }
        },
    );
}
