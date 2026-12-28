//! Views of an image section by their size, two wrong arguments at once, and what a size past
//! 4 GB does beside them. Every check names its row of testdata/sizes_order.wine.txt (32-bit
//! callers) or testdata/sizes_order.w64.wine.txt (64-bit ones).

use super::*;
use crate::test_util::{context_with, in_own_process};
use crate::{HANDLE, Ptr};
use runtime::Context;

const UNTOUCHED: u32 = 0xdead_beef;
const NAME: u32 = 0x2000;
const OUT: u32 = 0x2100;
const THIS_PROCESS: u32 = u32::MAX;

/// The rows that don't agree, all of them at once.
#[derive(Default)]
struct Rows(Vec<String>);

impl Rows {
    fn row<T: PartialEq + std::fmt::Debug>(&mut self, name: &str, got: T, recorded: T) {
        if got != recorded {
            self.0
                .push(format!("{name}: got {got:x?}, recorded {recorded:x?}"));
        }
    }

    fn done(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

fn process() -> Context {
    const SIZE: usize = 0x80_0000;
    let ctx = context_with(SIZE);
    crate::kernel32::init_state(0x40_0000, 0..0);
    let mut m = crate::kernel32::mappings();
    m.set_limit(SIZE);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
    drop(m);
    ctx
}

/// A 32-bit DLL without sections, SizeOfImage 0x3000, that may be loaded anywhere.
fn image() -> Vec<u8> {
    let mut img = vec![0u8; 0x400];
    let mut put = |at: usize, bytes: &[u8]| {
        for (to, from) in img.iter_mut().skip(at).zip(bytes) {
            *to = *from;
        }
    };
    let nt = 0x40;
    let optional = nt + 24;
    put(0, b"MZ");
    put(0x3c, &0x40u32.to_le_bytes());
    put(nt, b"PE\0\0");
    put(nt + 4, &0x014cu16.to_le_bytes()); // Machine: i386
    put(nt + 20, &0x00e0u16.to_le_bytes()); // SizeOfOptionalHeader
    put(nt + 22, &0x2102u16.to_le_bytes()); // Characteristics
    put(optional, &0x010bu16.to_le_bytes()); // PE32
    put(optional + 28, &0x1000_0000u32.to_le_bytes()); // ImageBase
    put(optional + 32, &0x1000u32.to_le_bytes()); // SectionAlignment
    put(optional + 36, &0x200u32.to_le_bytes()); // FileAlignment
    put(optional + 56, &0x3000u32.to_le_bytes()); // SizeOfImage
    put(optional + 60, &0x200u32.to_le_bytes()); // SizeOfHeaders
    put(optional + 68, &3u16.to_le_bytes()); // Subsystem
    put(optional + 70, &0x40u16.to_le_bytes()); // DllCharacteristics: DYNAMIC_BASE
    put(optional + 92, &16u32.to_le_bytes()); // NumberOfRvaAndSizes
    img
}

/// (whether the view was made, last error); the view is unmapped again.
fn map(ctx: &mut Context, section: HANDLE, access: u32, offset: u32, size: u32) -> (u32, u32) {
    SetLastError(ctx, UNTOUCHED);
    let view = MapViewOfFile(ctx, section, access, 0, offset, size);
    let error = GetLastError(ctx);
    if view != 0 {
        assert!(UnmapViewOfFile(ctx, view));
    }
    (u32::from(view != 0), error)
}

/// A view at `at` (0: anywhere): (status, its size, 0 without one); it is unmapped again.
fn nt_map(
    ctx: &mut Context,
    section: HANDLE,
    at: u32,
    offset: u32,
    size: u32,
    protect: u32,
) -> (u32, u32) {
    let (base_ptr, size_ptr, offset_ptr) = (OUT, OUT + 8, OUT + 16);
    ctx.memory.write::<u32>(base_ptr, at);
    ctx.memory.write::<u32>(size_ptr, size);
    ctx.memory.write::<u64>(offset_ptr, u64::from(offset));
    let status = crate::ntdll::NtMapViewOfSection(
        ctx,
        section,
        HANDLE::from_raw(THIS_PROCESS),
        base_ptr,
        0,
        0,
        offset_ptr,
        size_ptr,
        1,
        0,
        protect,
    );
    if status != 0 {
        return (status, 0);
    }
    let base = ctx.memory.read::<u32>(base_ptr);
    assert!(UnmapViewOfFile(ctx, base));
    (status, ctx.memory.read::<u32>(size_ptr))
}

/// A view of an image section is the whole image, also when more is asked for.
#[test]
fn image_views() {
    in_own_process(concat!(module_path!(), "::image_views"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let dir = super::test_tmpdir::fresh_dir("winapi-sizes-r3");
        std::fs::write(dir.join("image.dll"), image()).unwrap();
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            NAME,
            b"image.dll\0"
        ));
        let file = CreateFileA(
            ctx,
            Ptr::new(NAME),
            0x8000_0000, // GENERIC_READ
            1,
            Ptr::new(0),
            Ok(CreationDisposition::OPEN_EXISTING),
            0x80,
            0,
        );
        assert!(!file.is_invalid());
        // SEC_IMAGE, PAGE_READONLY
        let section = CreateFileMappingA(ctx, file, 0, 0x0100_0002, 0, 0, 0);
        assert!(!section.is_null());
        let mut rows = Rows::default();
        for (name, size) in [("SizeOfImage", 0x3000), ("SizeOfImage + 0x1000", 0x4000)] {
            let made = map(ctx, section, 4, 0, size).0;
            rows.row(&format!("image view of {name}"), made, 1);
            let got = nt_map(ctx, section, 0, 0, size, 2);
            let name = format!("NtMapViewOfSection image view of {name}");
            rows.row(&name, got, (0, 0x3000));
        }
        let _ = std::fs::remove_dir_all(&dir);
        rows.done();
    });
}

/// An offset or address that isn't on a 64 KB boundary; an offset beside a handle that is no
/// section too.
#[test]
fn misaligned_offsets() {
    in_own_process(concat!(module_path!(), "::misaligned_offsets"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let mut rows = Rows::default();
        let anonymous = HANDLE::from_raw(u32::MAX);
        let section = CreateFileMappingA(ctx, anonymous, 0, 4, 0, 0x1800, 0);
        assert!(!section.is_null());
        let bad = HANDLE::from_raw(0x1234);
        let got = map(ctx, bad, 2, 0x100, 0x1000);
        rows.row("a bad handle, offset 0x100, 0x1000 bytes", got, (0, 1132));
        let got = nt_map(ctx, bad, 0, 0x100, 0x1000, 4).0;
        rows.row(
            "NtMapViewOfSection of a bad handle, offset 0x100",
            got,
            0xc000_0220,
        );
        let got = nt_map(ctx, section, 0, 0x100, 0x1000, 4).0;
        rows.row(
            "NtMapViewOfSection of a paging-file section, offset 0x100",
            got,
            0xc000_0220,
        );
        for at in [0x123_0100, 0x123_1000] {
            let got = nt_map(ctx, section, at, 0, 0x1000, 4).0;
            rows.row(&format!("NtMapViewOfSection at {at:#x}"), got, 0xc000_0220);
        }
        rows.done();
    });
}

#[cfg(feature = "x64")]
mod x64 {
    use super::*;
    use crate::test_util::call_win64;
    use runtime::Cont;

    const P: u64 = 0x7777_7777_0000_0000;
    const RESERVE: u64 = P | 0x2000;
    const COMMIT: u64 = P | 0x1000;
    const BIG: u64 = 0x7f00_0000_0000;

    /// The call's result, and the last error it leaves over UNTOUCHED.
    fn call(ctx: &mut Context, f: fn(&mut Context) -> Cont, args: &[u64]) -> (u64, u32) {
        SetLastError(ctx, UNTOUCHED);
        let result = call_win64(ctx, f, args);
        (result, GetLastError(ctx))
    }

    /// 0x3000 bytes of VirtualAlloc.
    fn block(ctx: &mut Context, kind: u64) -> u64 {
        let (p, _) = call(ctx, VirtualAlloc_win64, &[0, 0x3000, P | kind, P | 4]);
        assert_ne!(p, 0);
        p
    }

    /// NtFreeVirtualMemory(MEM_RELEASE) with a size of all ones, at the allocation's base.
    #[test]
    fn releasing_with_all_ones() {
        in_own_process(concat!(module_path!(), "::releasing_with_all_ones"), || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let mut rows = Rows::default();
            let p = block(ctx, 0x3000);
            ctx.memory.write::<u64>(OUT, p);
            ctx.memory.write::<u64>(OUT + 8, u64::MAX);
            let args = [u64::MAX, OUT.into(), u64::from(OUT) + 8, P | 0x8000];
            let r = call(ctx, crate::ntdll::NtFreeVirtualMemory_win64, &args);
            let name = "NtFreeVirtualMemory release max of page 0";
            rows.row(name, r.0 as u32, 0);
            rows.row(
                &format!("{name}: base and size"),
                (ctx.memory.read::<u64>(OUT), ctx.memory.read::<u64>(OUT + 8)),
                (p, 0x3000),
            );
            // (The recorded state is MEM_FREE; VirtualQuery here reports none, so: is it gone?)
            let left = crate::kernel32::vprot::query(p as u32).is_some()
                || crate::kernel32::mappings().find(p as u32).is_some();
            rows.row(&format!("{name}: the allocation after it"), left, false);
            rows.done();
        });
    }

    /// Reservations of 4 GB and more: the error when something else is wrong too, and on both
    /// sides of the end of the address space.
    #[test]
    fn reserving_with_another_bad_argument() {
        in_own_process(
            concat!(module_path!(), "::reserving_with_another_bad_argument"),
            || {
                let mut ctx = process();
                let ctx = &mut ctx;
                let mut rows = Rows::default();
                let p = block(ctx, 0x2000);
                for (name, args, error) in [
                    ("big, protection 0", [0, BIG, RESERVE, P], 87),
                    ("big, protection 0x77", [0, BIG, RESERVE, P | 0x77], 87),
                    ("big, commit in a reservation", [p, BIG, COMMIT, P | 4], 487),
                    (
                        "4 GB + 16, commit in a reservation",
                        [p, 0x1_0000_0010, COMMIT, P | 4],
                        487,
                    ),
                    ("0x7fffffff0000", [0, 0x7fff_ffff_0000, RESERVE, P | 4], 8),
                    ("0x800000000000", [0, 0x8000_0000_0000, RESERVE, P | 4], 87),
                ] {
                    let r = call(ctx, VirtualAlloc_win64, &args);
                    rows.row(&format!("VirtualAlloc {name}"), r, (0, error));
                }
                let args = [u64::MAX, 0, BIG, RESERVE, P];
                let r = call(ctx, VirtualAllocEx_win64, &args);
                rows.row("VirtualAllocEx big, protection 0", r, (0, 87));
                rows.done();
            },
        );
    }

    /// A thread that can't be made has no id.
    #[test]
    fn id_of_no_thread() {
        in_own_process(concat!(module_path!(), "::id_of_no_thread"), || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let mut rows = Rows::default();
            ctx.memory.write::<u32>(OUT, 0x1234);
            let args = [0, 0x7fff_0000_0000_0010, 0x40_1000, 0, P, OUT.into()];
            let r = call(ctx, CreateThread_win64, &args);
            let name = "CreateThread, a stack of 0x7fff000000000010";
            rows.row(name, r, (0, 8));
            rows.row(&format!("{name}: id"), ctx.memory.read::<u32>(OUT), 0x1234);
            rows.done();
        });
    }
}
