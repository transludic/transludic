//! Disk metafiles: CreateMetaFile with a file name, GetMetaFile and CopyMetaFile to a file.
//! Ported from Wine's dlls/gdi32/tests/metafile.c test_metafile_file (3595-3680),
//! test_CopyMetaFile (3937-3985) and test_SetMetaFileBits; the expected bytes are that file's
//! MF_BLANK_BITS and MF_GRAPHICS_BITS.

use runtime::Context;

use crate::Ptr;
use crate::gdi32::{self, HGDIOBJ};
use crate::kernel32::{self, CreationDisposition};

const NAME: u32 = 0x3d_0000;
const NAME2: u32 = 0x3d_0100;
const BITS: u32 = 0x3d_1000;
const OUT: u32 = 0x3e_0000;
const OBJ_METAFILE: u32 = 9;
const ERROR_INVALID_HANDLE: u32 = 6;

const MF_BLANK_BITS: [u8; 24] = [
    0x01, 0x00, 0x09, 0x00, 0x00, 0x03, 0x0c, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00,
];

const MF_GRAPHICS_BITS: [u8; 68] = [
    0x01, 0x00, 0x09, 0x00, 0x00, 0x03, 0x22, 0x00, 0x00, 0x00, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x14, 0x02, 0x01, 0x00, 0x01, 0x00, 0x05, 0x00, 0x00, 0x00,
    0x13, 0x02, 0x02, 0x00, 0x02, 0x00, 0x05, 0x00, 0x00, 0x00, 0x14, 0x02, 0x01, 0x00, 0x01, 0x00,
    0x07, 0x00, 0x00, 0x00, 0x18, 0x04, 0x02, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00,
    0x00, 0x00, 0x00, 0x00,
];

/// A context, a heap, and the current directory a fresh temporary one (names are relative).
fn setup(tag: &str) -> (Context, std::path::PathBuf) {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    ctx.memory.null_page = false;
    let root = std::env::temp_dir().join(format!("winapi-mfdisk-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp dir");
    std::env::set_current_dir(&root).expect("cd");
    (ctx, root)
}

fn put_name(ctx: &mut Context, at: u32, name: &str) {
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        at,
        format!("{name}\0").as_bytes()
    ));
}

fn put_wname(ctx: &mut Context, at: u32, name: &str) {
    let v: Vec<u8> = name
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &v));
}

fn metafile_bits(ctx: &mut Context, hmf: HGDIOBJ) -> Vec<u8> {
    let n = gdi32::GetMetaFileBitsEx(ctx, hmf, 0, 0);
    assert_eq!(gdi32::GetMetaFileBitsEx(ctx, hmf, n, OUT), n);
    crate::guest::bytes(&ctx.memory, OUT, n as usize)
        .expect("bits")
        .to_vec()
}

/// test_metafile_file with a blank metafile: the file is there, empty, until CloseMetaFile
/// writes the bits; the metafile and GetMetaFileA's read of the file hold them; a deleted
/// metafile and a closed DC are ERROR_INVALID_HANDLE.
#[test]
fn create_metafile_to_a_file() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::create_metafile_to_a_file"),
        || {
            let (mut ctx, root) = setup("create");
            let ctx = &mut ctx;
            put_name(ctx, NAME, "blank.wmf");
            let dc = gdi32::CreateMetaFileA(ctx, NAME);
            assert!(!dc.is_null());
            let file = root.join("blank.wmf");
            assert_eq!(std::fs::metadata(&file).expect("created").len(), 0);
            let hmf = gdi32::CloseMetaFile(ctx, dc);
            assert_eq!(gdi32::GetObjectType(ctx, hmf), OBJ_METAFILE);
            assert_eq!(std::fs::read(&file).expect("written"), MF_BLANK_BITS);
            assert_eq!(metafile_bits(ctx, hmf), MF_BLANK_BITS);

            let back = gdi32::GetMetaFileA(ctx, NAME);
            assert_eq!(gdi32::GetObjectType(ctx, back), OBJ_METAFILE);
            assert_eq!(metafile_bits(ctx, back), MF_BLANK_BITS);
            assert!(gdi32::DeleteMetaFile(ctx, back));

            assert!(gdi32::DeleteMetaFile(ctx, hmf));
            kernel32::SetLastError(ctx, 0xdead_beef);
            assert!(!gdi32::DeleteMetaFile(ctx, hmf));
            assert_eq!(kernel32::GetLastError(ctx), ERROR_INVALID_HANDLE);
            kernel32::SetLastError(ctx, 0xdead_beef);
            assert!(gdi32::CloseMetaFile(ctx, dc).is_null());
            assert_eq!(kernel32::GetLastError(ctx), ERROR_INVALID_HANDLE);
            // The file was closed: it can be deleted (test_metafile_file's DeleteFileA).
            assert!(kernel32::DeleteFileA(ctx, Ptr::new(NAME)));
            let _ = std::fs::remove_dir_all(&root);
        },
    );
}

/// test_CopyMetaFile: CopyMetaFileA to a file writes the bits there and answers a metafile
/// that outlives the source; test_SetMetaFileBits' MF_GRAPHICS_BITS go to a file through
/// CopyMetaFileW and come back through GetMetaFileW.
#[test]
fn copy_metafile_to_a_file() {
    crate::test_util::in_own_process(concat!(module_path!(), "::copy_metafile_to_a_file"), || {
        let (mut ctx, root) = setup("copy");
        let ctx = &mut ctx;
        let dc = gdi32::CreateMetaFileA(ctx, 0);
        let hmf = gdi32::CloseMetaFile(ctx, dc);
        put_name(ctx, NAME, "copy.wmf");
        let copy = gdi32::CopyMetaFileA(ctx, hmf, NAME);
        assert_eq!(gdi32::GetObjectType(ctx, copy), OBJ_METAFILE);
        assert!(gdi32::DeleteMetaFile(ctx, hmf));
        assert_eq!(
            std::fs::read(root.join("copy.wmf")).expect("copied"),
            MF_BLANK_BITS
        );
        assert_eq!(metafile_bits(ctx, copy), MF_BLANK_BITS);
        assert!(gdi32::DeleteMetaFile(ctx, copy));

        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            BITS,
            &MF_GRAPHICS_BITS
        ));
        let hmf = gdi32::SetMetaFileBitsEx(ctx, MF_GRAPHICS_BITS.len() as u32, BITS);
        assert!(!hmf.is_null());
        put_wname(ctx, NAME2, "graphics.wmf");
        let copy = gdi32::CopyMetaFileW(ctx, hmf, NAME2);
        assert!(!copy.is_null());
        assert_eq!(
            std::fs::read(root.join("graphics.wmf")).expect("copied"),
            MF_GRAPHICS_BITS
        );
        let back = gdi32::GetMetaFileW(ctx, NAME2);
        assert_eq!(metafile_bits(ctx, back), MF_GRAPHICS_BITS);
        let _ = std::fs::remove_dir_all(&root);
    });
}

/// Wine: dlls/gdi32/metafile.c GetMetaFileA: a NULL name, a missing file and a file that isn't
/// a memory-metafile image (MF_ReadMetaFile's header check, or shorter than its mtSize) are NULL.
#[test]
fn get_metafile_refuses_what_isnt_one() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_metafile_refuses_what_isnt_one"),
        || {
            let (mut ctx, root) = setup("get");
            let ctx = &mut ctx;
            assert!(gdi32::GetMetaFileA(ctx, 0).is_null());
            put_name(ctx, NAME, "missing.wmf");
            assert!(gdi32::GetMetaFileA(ctx, NAME).is_null());
            let mut disk = MF_BLANK_BITS;
            disk[0] = 2; // mtType METAFILE_DISK
            std::fs::write(root.join("disk.wmf"), disk).expect("write");
            put_name(ctx, NAME, "disk.wmf");
            assert!(gdi32::GetMetaFileA(ctx, NAME).is_null());
            let short = MF_GRAPHICS_BITS.get(..40).expect("prefix");
            std::fs::write(root.join("short.wmf"), short).expect("write");
            put_name(ctx, NAME, "short.wmf");
            assert!(gdi32::GetMetaFileA(ctx, NAME).is_null());
            let _ = std::fs::remove_dir_all(&root);
        },
    );
}

/// test_metafile_file's open while recording: the file can be opened with no access (sharing
/// it all) and is empty; DeleteDC of a disk metafile DC closes its file unwritten.
#[test]
fn disk_metafile_dc_deleted_unwritten() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::disk_metafile_dc_deleted_unwritten"),
        || {
            let (mut ctx, root) = setup("deldc");
            let ctx = &mut ctx;
            put_name(ctx, NAME, "gone.wmf");
            let dc = gdi32::CreateMetaFileA(ctx, NAME);
            assert!(!dc.is_null());
            let h = kernel32::CreateFileA(
                ctx,
                Ptr::new(NAME),
                0,
                3, // FILE_SHARE_READ | FILE_SHARE_WRITE
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert_ne!(h, crate::HANDLE::invalid());
            assert_eq!(kernel32::GetFileSize(ctx, h, Ptr::new(0)), 0);
            assert!(kernel32::CloseHandle(ctx, h));
            assert!(gdi32::DeleteDC(ctx, dc));
            assert_eq!(
                std::fs::metadata(root.join("gone.wmf"))
                    .expect("kept")
                    .len(),
                0
            );
            assert!(kernel32::DeleteFileA(ctx, Ptr::new(NAME)));
            let _ = std::fs::remove_dir_all(&root);
        },
    );
}
