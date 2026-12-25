// Wine: dlls/ntdll/unix/file.c fill_file_info, dlls/kernelbase/locale.c FileTimeToDosDateTime
use super::*;
use crate::test_util::{context, in_own_process};

fn put_cstr(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

/// C8: FindFirstFile/FindNextFile directory entries (including "." and ".." and subdirectories)
/// must carry valid non-zero FILETIMEs so FileTimeToDosDateTime succeeds on every entry.
#[test]
fn find_first_file_entries_have_valid_dos_convertible_times() {
    in_own_process(
        concat!(
            module_path!(),
            "::find_first_file_entries_have_valid_dos_convertible_times"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = std::env::temp_dir().join(format!("winapi-findtimes-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("sub").join("inner")).unwrap();
            std::fs::write(dir.join("sub").join("save.dat"), b"hi").unwrap();
            std::env::set_current_dir(&dir).unwrap();

            let pat = put_cstr(&mut ctx, 0x2000, "sub\\*");
            let data = 0x2100;
            let date_out = 0x2400;
            let time_out = 0x2404;

            let h = FindFirstFileA(&mut ctx, crate::Ptr::new(pat), crate::Ptr::new(data));
            assert!(!h.is_invalid());
            let mut count = 0usize;
            loop {
                count += 1;
                // WIN32_FIND_DATAA: ftCreationTime (+4), ftLastAccessTime (+12), ftLastWriteTime (+20).
                for off in [4u32, 12, 20] {
                    ctx.memory.write::<u16>(date_out, 0);
                    ctx.memory.write::<u16>(time_out, 0);
                    let ft = ctx.memory.read::<u64>(data + off);
                    assert_ne!(
                        ft, 0,
                        "entry #{count} offset +{off} must have non-zero FILETIME"
                    );
                    assert!(
                        FileTimeToDosDateTime(
                            &mut ctx,
                            crate::Ptr::new(data + off),
                            crate::Ptr::new(date_out),
                            crate::Ptr::new(time_out),
                        ),
                        "FileTimeToDosDateTime failed on entry #{count} offset +{off} (ft={ft:#x})"
                    );
                    assert_ne!(ctx.memory.read::<u16>(date_out), 0);
                }
                if !FindNextFileA(&mut ctx, h, crate::Ptr::new(data)) {
                    break;
                }
            }
            assert!(FindClose(&mut ctx, h));
            assert!(
                count >= 4,
                "expected '.', '..', 'inner', 'save.dat' entries, got {count}"
            );

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
