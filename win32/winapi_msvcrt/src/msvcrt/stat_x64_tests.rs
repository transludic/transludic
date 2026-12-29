//! _stat, _findfirst and _findnext in a 64-bit program fill the 64-bit-time_t structs (issue
//! 1297): struct _stat64i32 and struct _finddata64i32_t.
//!
//! Wine: dlls/msvcrt/msvcrt.spec maps _stat to _stat64i32 with -arch=win64; dlls/msvcrt/dir.c
//! _findfirst/_findnext fill struct _finddata_t, _finddata64i32_t on win64
//! (include/msvcrt/corecrt_io.h, corecrt.h). The offsets are those headers' layouts (ABI facts):
//! _stat64i32 st_dev 0, st_mode 6, st_nlink 8, st_rdev 16, st_size 20 (32 bits), st_atime 24,
//! st_mtime 32, st_ctime 40, 48 bytes; _finddata64i32_t attrib 0, time_create 8, time_access 16,
//! time_write 24, size 32 (32 bits), name 36, 296 bytes.

use super::tests::{B, C, ctx, put};
use super::*;
use crate::test_util::in_own_process;

const SENTINEL: u8 = 0xAA;

fn ctx64(dir: &str) -> runtime::Context {
    let d = std::env::temp_dir().join(format!("crtcov-{dir}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::env::set_current_dir(&d).unwrap();
    let mut c = ctx();
    c.cpu.long_mode = true;
    c
}

fn fill(c: &mut runtime::Context, at: u32, len: u32) {
    for i in 0..len {
        c.memory.write::<u8>(at + i, SENTINEL);
    }
}

#[test]
fn stat_x64_is_stat64i32() {
    in_own_process(concat!(module_path!(), "::stat_x64_is_stat64i32"), || {
        let mut c = ctx64("stat64i32");
        std::fs::write("five.txt", b"12345").unwrap();
        let path = put(&mut c, B, b"five.txt");
        let buf = 0x5000;
        fill(&mut c, buf, 64);
        assert_eq!(_stat(&mut c, path, buf), 0);
        assert_eq!(
            c.memory.read::<u16>(buf + 6) & 0xF000,
            0x8000,
            "st_mode: _S_IFREG"
        );
        assert_eq!(c.memory.read::<i16>(buf + 8), 1, "st_nlink");
        assert_eq!(
            c.memory.read::<u32>(buf + 16),
            c.memory.read::<u32>(buf),
            "st_rdev = st_dev"
        );
        assert_eq!(c.memory.read::<i32>(buf + 20), 5, "st_size");
        for t in [24, 32, 40] {
            // 8-byte times: the host file carries none (faked: 0), all 8 bytes written.
            assert_eq!(c.memory.read::<u64>(buf + t), 0, "time at {t}");
        }
        assert_eq!(c.memory.read::<u8>(buf + 48), SENTINEL, "48 bytes, no more");
    });
}

#[test]
fn findfirst_x64_is_finddata64i32() {
    in_own_process(
        concat!(module_path!(), "::findfirst_x64_is_finddata64i32"),
        || {
            let mut c = ctx64("finddata64i32");
            std::fs::write("a_one.txt", b"1234567").unwrap();
            std::fs::write("a_two.txt", b"12").unwrap();
            let pattern = put(&mut c, C, b"a_*.txt");
            let buf = 0x5000;
            fill(&mut c, buf, 320);
            let h = _findfirst(&mut c, pattern, buf);
            assert!(h > 0);
            let mut seen = Vec::new();
            loop {
                assert_eq!(c.memory.read::<u32>(buf), 0x20, "attrib: _A_ARCH");
                for t in [8, 16, 24] {
                    assert_eq!(c.memory.read::<u64>(buf + t), 0, "time at {t}");
                }
                let name = String::from_utf8_lossy(c.memory.read_cstr(buf + 36)).into_owned();
                seen.push((name, c.memory.read::<u32>(buf + 32)));
                assert_eq!(
                    c.memory.read::<u8>(buf + 296),
                    SENTINEL,
                    "296 bytes, no more"
                );
                fill(&mut c, buf, 320);
                if _findnext(&mut c, h as u32, buf) != 0 {
                    break;
                }
            }
            seen.sort();
            assert_eq!(
                seen,
                [("a_one.txt".to_string(), 7), ("a_two.txt".to_string(), 2)]
            );
            // No match: -1 as a 64-bit intptr_t.
            let none = put(&mut c, C, b"zz_none_*.q");
            assert_eq!(_findfirst(&mut c, none, buf), -1);
        },
    );
}
