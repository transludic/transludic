//! Short names under THESEUS_OVERLAY (issue 2508): GetShortPathName and FindFirstFile number a
//! directory's ~N names over the merged view (real entries plus the overlay's), so an open by
//! short name must number over the same view, or a short name of an overlay-only file opens
//! nothing, or opens another file. Expected behaviour: a short name GetShortPathName gives names
//! that file (Microsoft, "Naming Files, Paths, and Namespaces": a file's short name is another
//! name for it), so opening it reads that file's own bytes; the ~1/~2 order is Microsoft's rule
//! for two names that collide, in name order (tests_shortname).
// provenance: clean (expected behaviour as above)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const NAME: u32 = 0x2000;
const OUT: u32 = 0x2400;
const BUF: u32 = 0x5000;
const READ: u32 = 0x4ff0;
const GENERIC_READ: u32 = 0x8000_0000;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, &b) in s.as_bytes().iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

/// C: with Save\ holding `real`, and THESEUS_OVERLAY's Save\ holding `over`.
fn tree(tag: &str, real: &[(&str, &[u8])], over: &[(&str, &[u8])]) -> std::path::PathBuf {
    let root = super::test_tmpdir::fresh_dir(&format!("winapi-k32shortov-{tag}"));
    std::fs::create_dir_all(root.join("Save")).unwrap();
    std::fs::create_dir_all(root.join("ov").join("Save")).unwrap();
    for (n, b) in real {
        std::fs::write(root.join("Save").join(n), b).unwrap();
    }
    for (n, b) in over {
        std::fs::write(root.join("ov").join("Save").join(n), b).unwrap();
    }
    unsafe { std::env::set_var("THESEUS_OVERLAY", "ov") };
    root
}

fn short_path(ctx: &mut runtime::Context, long: &str) -> String {
    put_a(ctx, NAME, long);
    let n = GetShortPathNameA(ctx, NAME, OUT, 260);
    assert!(n > 0 && n < 260, "GetShortPathNameA({long}) = {n}");
    ctx.memory.read_str(OUT).to_string()
}

/// The bytes CreateFileA + ReadFile of guest file `name` read.
fn read_guest(ctx: &mut runtime::Context, name: &str) -> Vec<u8> {
    put_a(ctx, NAME, name);
    let h = CreateFileA(
        ctx,
        Ptr::new(NAME),
        GENERIC_READ,
        1,
        Ptr::new(0),
        Ok(CreationDisposition::OPEN_EXISTING),
        0x80,
        0,
    );
    assert!(!h.is_invalid(), "CreateFileA({name}): {}", last_error());
    assert!(ReadFile(
        ctx,
        h,
        Ptr::new(BUF),
        64,
        Ptr::new(READ),
        Ptr::new(0)
    ));
    let n = ctx.memory.read::<u32>(READ).min(64);
    let bytes = (0..n).map(|i| ctx.memory.read::<u8>(BUF + i)).collect();
    assert!(CloseHandle(ctx, h));
    bytes
}

/// Both names' short names, each opened: its own file's bytes.
fn check_both(ctx: &mut runtime::Context, a: &[u8], b: &[u8]) {
    let short_a = short_path(ctx, "Save\\Long Name A.dat");
    let short_b = short_path(ctx, "Save\\Long Name B.dat");
    assert_eq!(short_a, "Save\\LONGNA~1.DAT");
    assert_eq!(short_b, "Save\\LONGNA~2.DAT");
    assert_eq!(read_guest(ctx, &short_a), a);
    assert_eq!(read_guest(ctx, &short_b), b);
    // The long names read the same (the overlay copy for the overlay-only one).
    assert_eq!(read_guest(ctx, "Save\\Long Name A.dat"), a);
    assert_eq!(read_guest(ctx, "Save\\Long Name B.dat"), b);
}

#[test]
fn overlay_only_name_after_a_real_one_opens_by_short_name() {
    in_own_process(
        concat!(
            module_path!(),
            "::overlay_only_name_after_a_real_one_opens_by_short_name"
        ),
        || {
            let root = tree(
                "ab",
                &[("Long Name A.dat", b"real A")],
                &[("Long Name B.dat", b"overlay B")],
            );
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            check_both(&mut ctx, b"real A", b"overlay B");
            let _ = std::fs::remove_dir_all(&root);
        },
    );
}

#[test]
fn overlay_only_name_before_a_real_one_opens_by_short_name() {
    in_own_process(
        concat!(
            module_path!(),
            "::overlay_only_name_before_a_real_one_opens_by_short_name"
        ),
        || {
            let root = tree(
                "ba",
                &[("Long Name B.dat", b"real B")],
                &[("Long Name A.dat", b"overlay A")],
            );
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            check_both(&mut ctx, b"overlay A", b"real B");
            let _ = std::fs::remove_dir_all(&root);
        },
    );
}
