//! A 64-bit program's shell32 structures and pointer out-parameters (ticket 3574).
//! Recordings: gdi32/testdata/layouts3.wine.txt (32-bit) and
//! gdi32/testdata/layouts3.w64.wine.txt, whose rows the tests name. Buffers are poisoned, so
//! that a stale half shows.

use runtime::Context;

use super::*;

const PATH: u32 = 0x1_0000;
const INFO: u32 = 0x1_1000;
const OUT: u32 = 0x1_2000;
const EXEC: u32 = 0x1_3000;

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
/// SHGFI_USEFILEATTRIBUTES | SHGFI_DISPLAYNAME | SHGFI_TYPENAME.
const FLAGS: u32 = 0x10 | 0x200 | 0x400;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x10_0000);
    crate::guest::write_bytes(&mut ctx.memory, PATH, b"C:\\windows\0");
    ctx
}

fn poison(ctx: &mut Context, at: u32, len: usize) {
    assert!(crate::guest::fill(&mut ctx.memory, at, len, 0xcc));
}

#[cfg(feature = "x64")]
#[test]
fn file_info_64() {
    use crate::test_util::call_win64;
    crate::test_util::in_own_process(concat!(module_path!(), "::file_info_64"), || {
        let mut ctx = setup();
        poison(&mut ctx, INFO, 368);
        // Row "SHGetFileInfoA: 1, name "windows", type written 1"; szDisplayName at +16,
        // szTypeName at +276, 360 bytes.
        let args = [
            PATH.into(),
            FILE_ATTRIBUTE_DIRECTORY.into(),
            INFO.into(),
            360,
            FLAGS.into(),
        ];
        assert_ne!(call_win64(&mut ctx, SHGetFileInfoA_win64, &args) as u32, 0);
        assert_eq!(ctx.memory.read_str(INFO + 16), "windows");
        assert_ne!(ctx.memory.read::<u8>(INFO + 276), 0xcc);
        assert_eq!(ctx.memory.read::<u32>(INFO + 360), 0xcccc_cccc);

        // SHGFI_ICON: hIcon is 8 bytes.
        const SHGFI_ICON: u32 = 0x100;
        poison(&mut ctx, INFO, 368);
        let args = [
            PATH.into(),
            FILE_ATTRIBUTE_DIRECTORY.into(),
            INFO.into(),
            360,
            (FLAGS | SHGFI_ICON).into(),
        ];
        assert_ne!(call_win64(&mut ctx, SHGetFileInfoA_win64, &args) as u32, 0);
        let icon = ctx.memory.read::<u64>(INFO);
        assert!(icon != 0 && icon >> 32 == 0, "{icon:#x}");
    });
}

#[cfg(feature = "x64")]
#[test]
fn out_pointers_64() {
    use crate::test_util::call_win64;
    crate::test_util::in_own_process(concat!(module_path!(), "::out_pointers_64"), || {
        let mut ctx = setup();
        // Row "SHGetSpecialFolderLocation: 1, upper half written"; CSIDL_PERSONAL.
        ctx.memory.write::<u64>(OUT, 0xcccc_cccc_cccc_cccc);
        let get = SHGetSpecialFolderLocation_win64;
        assert_eq!(call_win64(&mut ctx, get, &[0, 5, OUT.into()]) as u32, 0);
        let pidl = ctx.memory.read::<u64>(OUT);
        assert!(pidl != 0 && pidl >> 32 == 0, "{pidl:#x}");

        // SHELLEXECUTEINFOA: 112 bytes, lpFile +24, hInstApp +56, hProcess +104.
        let execute = ShellExecuteExA_win64;
        // Rows "ShellExecuteExA cbSize 0" to "120": the size isn't checked.
        for cb in [0, 60, 120] {
            assert!(crate::guest::fill(&mut ctx.memory, EXEC, 112, 0));
            ctx.memory.write::<u32>(EXEC, cb);
            ctx.memory.write::<u64>(EXEC + 24, PATH.into());
            assert_eq!(call_win64(&mut ctx, execute, &[EXEC.into()]) as u32, 0);
            assert_eq!(crate::kernel32::last_error(), 2, "cbSize {cb}");
        }

        assert!(crate::guest::fill(&mut ctx.memory, EXEC, 112, 0));
        ctx.memory.write::<u32>(EXEC, 112);
        ctx.memory.write::<u32>(EXEC + 4, 0x40); // SEE_MASK_NOCLOSEPROCESS
        ctx.memory.write::<u64>(EXEC + 24, PATH.into());
        ctx.memory.write::<u64>(EXEC + 56, 0xcccc_cccc_cccc_cccc);
        ctx.memory.write::<u64>(EXEC + 104, 0xcccc_cccc_cccc_cccc);
        assert_eq!(call_win64(&mut ctx, execute, &[EXEC.into()]) as u32, 0);
        assert_eq!(crate::kernel32::last_error(), 2);
        assert_eq!(ctx.memory.read::<u64>(EXEC + 56), 2); // SE_ERR_FNF
        assert_eq!(ctx.memory.read::<u64>(EXEC + 104), 0);
    });
}

#[test]
fn file_info_32() {
    crate::test_util::in_own_process(concat!(module_path!(), "::file_info_32"), || {
        let mut ctx = setup();
        // Row "SHGetSpecialFolderLocation: 1, upper half none".
        poison(&mut ctx, OUT, 8);
        assert_eq!(SHGetSpecialFolderLocation(&mut ctx, 0, 5, OUT), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0xcccc_cccc);
        // szDisplayName at +12, 352 bytes.
        poison(&mut ctx, INFO, 368);
        let got = SHGetFileInfoA(&mut ctx, PATH, FILE_ATTRIBUTE_DIRECTORY, INFO, 352, FLAGS);
        assert_ne!(got, 0);
        assert_eq!(ctx.memory.read_str(INFO + 12), "windows");
        assert_eq!(ctx.memory.read::<u32>(INFO + 352), 0xcccc_cccc);
    });
}

/// SHFILEINFOW is 696 bytes in a 64-bit program, szDisplayName at +16 (layouts3.w64.wine.txt,
/// "SHFILEINFOW"); hIcon is 8 bytes, its upper half 0 (testdata/w64_review1.w64.wine.txt,
/// "icon, cb 360").
#[cfg(feature = "x64")]
#[test]
fn file_info_wide_64() {
    use crate::test_util::call_win64;
    crate::test_util::in_own_process(concat!(module_path!(), "::file_info_wide_64"), || {
        const SHGFI_ICON: u32 = 0x100;
        let mut ctx = setup();
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            PATH,
            b"C\0:\0\\\0w\0i\0n\0d\0o\0w\0s\0\0\0"
        ));
        poison(&mut ctx, INFO, 704);
        let args = [
            PATH.into(),
            FILE_ATTRIBUTE_DIRECTORY.into(),
            INFO.into(),
            696,
            (FLAGS | SHGFI_ICON).into(),
        ];
        assert_ne!(call_win64(&mut ctx, SHGetFileInfoW_win64, &args) as u32, 0);
        let icon = ctx.memory.read::<u64>(INFO);
        assert!(icon != 0 && icon >> 32 == 0, "{icon:#x}");
        assert_eq!(
            ctx.memory.read::<[u8; 16]>(INFO + 16),
            *b"w\0i\0n\0d\0o\0w\0s\0\0\0"
        );
        assert_eq!(ctx.memory.read::<u64>(INFO + 696), 0xcccc_cccc_cccc_cccc);
    });
}
