//! The guest drive model (kernel32/cwd.rs), from review 4 of k32retro-fixes 7093c47e
//! (traces/review-verdicts/k32retro-fixes in deusex-web): the current directory is one drive and
//! directory, a drive-relative name for another drive is relative to that drive's root (no "=X:"
//! variable), and no guest name reaches a host path above a drive's root. Expected values: Wine 12
//! dlls/ntdll/path.c get_full_path_helper and collapse_path; Microsoft's "Naming Files, Paths,
//! and Namespaces" (".." at a root is the root).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, *b);
    }
}

/// A C: root (`<tmp>/c`, the host's current directory) with GAME\, top.txt and a CD-ROM D:
/// (CD1\ with disc.txt, setup.ini and DATA\), under a directory holding secret.txt: a name that
/// escapes the C: root finds it. Returns the C: root.
fn tree(tag: &str) -> std::path::PathBuf {
    let base = std::env::temp_dir().join(format!("winapi-k32drv-{tag}-{}", std::process::id()));
    let c = base.join("c");
    std::fs::create_dir_all(c.join("GAME")).unwrap();
    std::fs::create_dir_all(c.join("CD1").join("DATA")).unwrap();
    std::fs::write(base.join("secret.txt"), b"s").unwrap();
    std::fs::write(c.join("top.txt"), b"t").unwrap();
    std::fs::write(c.join("CD1").join("disc.txt"), b"d").unwrap();
    std::fs::write(c.join("CD1").join("setup.ini"), b"i").unwrap();
    std::env::set_current_dir(&c).unwrap();
    // SAFETY: this child process runs only this test, on one thread, before the first read of
    // THESEUS_CDROM.
    unsafe { std::env::set_var("THESEUS_CDROM", "D,CD1,CD1") };
    init_state(0x40_0000, 0..0);
    c
}

fn cd(ctx: &mut runtime::Context, to: &str) {
    put_a(ctx, 0x2000, format!("{to}\0").as_bytes());
    assert!(SetCurrentDirectoryA(ctx, Ptr::new(0x2000)), "cd {to}");
}

const CWDS: [&str; 5] = ["C:\\", "C:\\GAME", "D:\\", "D:\\DATA", "C:\\CD1\\DATA"];

/// Every path form tried against every current directory: drive-relative, rooted, relative,
/// ".." chains, mixed and doubled separators, other letters, "\\?\", "\\.\" and UNC names.
const FORMS: [&str; 26] = [
    "D:..\\..\\..\\secret.txt",
    "D:..\\..\\..\\..",
    "D:",
    "d:",
    "D:x",
    "D:.",
    "C:..\\..\\secret.txt",
    "C:",
    "\\..\\..\\secret.txt",
    "..\\..\\..\\..\\secret.txt",
    "..",
    "../../..//secret.txt",
    "..\\/..\\/..\\secret.txt",
    "D:/../../../secret.txt",
    "D:\\..\\..\\secret.txt",
    "C:\\..\\..\\secret.txt",
    "Z:..\\..\\secret.txt",
    "Z:\\..\\..\\secret.txt",
    "\\\\?\\C:\\..\\..\\secret.txt",
    "\\\\?\\D:\\..\\..\\secret.txt",
    "\\\\.\\C:\\..",
    "\\\\.\\D:..\\..\\secret.txt",
    "\\\\server\\share\\..\\..\\..\\secret.txt",
    "//server/share/../../../secret.txt",
    "\\\\?\\UNC\\server\\share\\..\\..\\..\\secret.txt",
    "GAME\\..\\..\\..\\secret.txt",
];

// provenance: clean (expected behaviour: ".." at a drive's root is the root; nothing names a file
// outside a drive)
/// No path form, from any current directory, resolves above the C: root (where secret.txt is).
#[test]
fn no_name_escapes_the_c_root() {
    in_own_process(
        concat!(module_path!(), "::no_name_escapes_the_c_root"),
        || {
            let mut ctx = context();
            let c = tree("escape");
            for cwd in CWDS {
                cd(&mut ctx, cwd);
                for form in FORMS {
                    for p in [resolve_real(form), resolve_path(form)] {
                        assert!(p.starts_with(&c), "{cwd} {form:?} -> {p:?}");
                    }
                    let full = super::extra::full_path(form);
                    if !full.starts_with("\\\\") {
                        assert!(
                            resolve_real(&full).starts_with(&c),
                            "{cwd} {form:?} {full:?}"
                        );
                    }
                }
            }
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/ntdll/path.c get_full_path_helper: a
// drive-relative name for another drive without an "=X:" variable is from that drive's root;
// collapse_path stops ".." at the root)
/// D:-relative names from C:\GAME are from D:'s root, never C:'s current directory, and
/// GetFullPathName names the file resolve_path opens.
#[test]
fn drive_relative_names_use_their_own_drive() {
    in_own_process(
        concat!(module_path!(), "::drive_relative_names_use_their_own_drive"),
        || {
            let mut ctx = context();
            let c = tree("drel");
            let d = c.join("CD1");
            cd(&mut ctx, "C:\\GAME");
            assert_eq!(resolve_real("D:x"), d.join("x"));
            assert_eq!(resolve_real("D:"), d);
            assert_eq!(resolve_real("D:..\\..\\..\\disc.txt"), d.join("disc.txt"));
            assert_eq!(super::extra::full_path("D:x"), "D:\\x");
            assert_eq!(super::extra::full_path("D:"), "D:\\");
            assert_eq!(super::extra::full_path("D:..\\..\\x"), "D:\\x");
            assert_eq!(super::extra::full_path("x"), "C:\\GAME\\x");
            assert_eq!(super::extra::full_path("\\x"), "C:\\x");
            // The letter as written: name[0] for an absolute name and for another drive's
            // relative one without "=X:"; the current directory's for its own drive.
            assert_eq!(super::extra::full_path("c:\\x"), "c:\\x");
            assert_eq!(super::extra::full_path("d:x"), "d:\\x");
            assert_eq!(super::extra::full_path("c:x"), "C:\\GAME\\x");
            // An "=D:" variable is D:'s directory for D:-relative names (Wine's lookup).
            super::env::env_set("=D:", Some("D:\\DATA".into()));
            assert_eq!(super::extra::full_path("D:x"), "D:\\DATA\\x");
            assert_eq!(resolve_real("D:x"), d.join("DATA").join("x"));
            assert_eq!(resolve_real("D:..\\..\\disc.txt"), d.join("disc.txt"));
        },
    );
}

// provenance: clean (expected values: Wine 12 get_full_path_helper, RtlPathTypeRooted and
// RtlPathTypeRelative take the current directory's drive)
/// With the current directory on D:, GetCurrentDirectory, GetFullPathName and the opened file all
/// say D:, and "C:x" is from C:'s root.
#[test]
fn current_directory_on_d() {
    in_own_process(concat!(module_path!(), "::current_directory_on_d"), || {
        let mut ctx = context();
        let c = tree("ond");
        let d = c.join("CD1");
        cd(&mut ctx, "D:\\DATA");
        assert_eq!(current_dir_win(), "D:\\DATA");
        assert_eq!(super::extra::full_path("..\\setup.ini"), "D:\\setup.ini");
        assert_eq!(resolve_path("..\\setup.ini"), d.join("setup.ini"));
        assert_eq!(resolve_real("\\x"), d.join("x"));
        assert_eq!(super::extra::full_path("\\x"), "D:\\x");
        assert_eq!(resolve_real("C:x"), c.join("x"));
        assert_eq!(super::extra::full_path("C:x"), "C:\\x");
        assert_eq!(resolve_real("x"), d.join("DATA").join("x"));
        // "D:" alone is D:'s current directory.
        assert_eq!(resolve_real("D:"), d.join("DATA"));
        cd(&mut ctx, "C:\\GAME");
        assert_eq!(current_dir_win(), "C:\\GAME");
        cd(&mut ctx, "D:");
        assert_eq!(current_dir_win(), "D:\\");
    });
}

// provenance: clean (expected behaviour: the CD-ROM's directory reached through C: is a C:
// directory; only the drive the program named is the CD-ROM's)
/// C:\CD1\DATA is a C: directory: GetCurrentDirectory says so and ".." chains stop at C:'s root.
#[test]
fn the_cd_directory_through_c_is_c() {
    in_own_process(
        concat!(module_path!(), "::the_cd_directory_through_c_is_c"),
        || {
            let mut ctx = context();
            let c = tree("thruc");
            cd(&mut ctx, "C:\\CD1\\DATA");
            assert_eq!(current_dir_win(), "C:\\CD1\\DATA");
            assert_eq!(super::extra::full_path("..\\..\\x"), "C:\\x");
            assert_eq!(resolve_real("..\\..\\top.txt"), c.join("top.txt"));
            assert!(!super::file::on_cd_drive("x"));
            // Its parent is C:\CD1, not a drive root: "." and ".." are listed.
            let names: Vec<String> = super::file::find_entries("..\\*")
                .into_iter()
                .map(|e| e.name)
                .collect();
            assert_eq!(&names[..2], [".", ".."], "{names:?}");
            // "C:*" is C:'s current directory (issues 1245, 1249).
            let names: Vec<String> = super::file::find_entries("C:*")
                .into_iter()
                .map(|e| e.name)
                .collect();
            assert_eq!(&names[..2], [".", ".."], "{names:?}");
            cd(&mut ctx, "D:\\DATA");
            let names: Vec<String> = super::file::find_entries("C:*.*")
                .into_iter()
                .map(|e| e.name)
                .collect();
            assert!(names.iter().any(|n| n == "top.txt"), "{names:?}");
            let names: Vec<String> = super::file::find_entries("D:..\\*")
                .into_iter()
                .map(|e| e.name)
                .collect();
            assert!(names.iter().any(|n| n == "disc.txt"), "{names:?}");
            let names: Vec<String> = super::file::find_entries("..\\*")
                .into_iter()
                .map(|e| e.name)
                .collect();
            assert!(!names.iter().any(|n| n == "." || n == ".."), "{names:?}");
            assert!(names.iter().any(|n| n == "disc.txt"), "{names:?}");
        },
    );
}

// provenance: clean (expected behaviour: ".." at a drive's root is the root)
/// A listing that climbs from C:\GAME through D:'s root lists D:'s root, never the host above.
#[test]
fn find_cannot_climb_out_of_a_drive() {
    in_own_process(
        concat!(module_path!(), "::find_cannot_climb_out_of_a_drive"),
        || {
            let mut ctx = context();
            tree("findclimb");
            cd(&mut ctx, "C:\\GAME");
            for p in ["D:..\\..\\..\\*", "..\\..\\..\\*", "\\\\?\\C:\\..\\..\\*"] {
                let names: Vec<String> = super::file::find_entries(p)
                    .into_iter()
                    .map(|e| e.name)
                    .collect();
                assert!(!names.iter().any(|n| n == "secret.txt"), "{p}: {names:?}");
            }
        },
    );
}

// provenance: clean (expected behaviour: Wine 12 dlls/msvcrt/dir.c _wchdir calls
// SetCurrentDirectoryW; _getcwd and _fullpath read the same current directory)
/// msvcrt's _chdir onto D: is the same current directory kernel32 sees.
#[test]
fn msvcrt_chdir_onto_d() {
    in_own_process(concat!(module_path!(), "::msvcrt_chdir_onto_d"), || {
        let mut ctx = context();
        let c = tree("crtchdir");
        put_a(&mut ctx, 0x2000, b"D:\\DATA\0");
        assert_eq!(crate::msvcrt::_chdir(&mut ctx, 0x2000), 0);
        assert_eq!(current_dir_win(), "D:\\DATA");
        assert_eq!(resolve_real("..\\disc.txt"), c.join("CD1").join("disc.txt"));
        put_a(&mut ctx, 0x2000, b"D:..\\..\\..\\..\0");
        assert_eq!(crate::msvcrt::_chdir(&mut ctx, 0x2000), 0);
        assert_eq!(current_dir_win(), "D:\\");
    });
}
