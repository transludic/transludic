//! VirtualAlloc(MEM_COMMIT) inside a view of a file mapping: refused with ERROR_ACCESS_DENIED
//! whatever the protection (the view's pages are the file's, already committed). Expected
//! values: Wine's dlls/kernel32/tests/virtual.c 3879-3881 and 4402-4404 (a mapping of a file,
//! not of the paging file). A topic module of its own, so new tests don't append to the shared
//! test files.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

#[test]
fn virtual_alloc_commit_in_a_file_view_is_access_denied() {
    in_own_process(
        concat!(
            module_path!(),
            "::virtual_alloc_commit_in_a_file_view_is_access_denied"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            {
                let mut m = mappings();
                m.set_limit(0x40_0000);
                assert!(m.reserve_at("null".into(), 0, 0x10000));
            }
            let dir = super::test_tmpdir::fresh_dir("winapi-k32vallocview");
            std::fs::write(dir.join("v.bin"), vec![0x5a; 0x1000]).unwrap();
            for (i, b) in b"v.bin\0".iter().enumerate() {
                ctx.memory.write::<u8>(0x2000 + i as u32, *b);
            }
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0x8000_0000, // GENERIC_READ
                1,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0x80,
                0,
            );
            assert!(!f.is_invalid());
            let m = CreateFileMappingA(&mut ctx, f, 0, 2, 0, 0, 0); // PAGE_READONLY
            assert!(!m.is_null());
            let view = MapViewOfFile(&mut ctx, m, 4, 0, 0, 0); // FILE_MAP_READ
            assert_ne!(view, 0, "error {}", last_error());
            for prot in [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80] {
                set_last_error(0xdead_beef);
                let p = VirtualAlloc(&mut ctx, Ptr::new(view), 0x1000, 0x1000, prot);
                assert_eq!(p, 0, "prot {prot:#x}");
                assert_eq!(last_error(), 5, "prot {prot:#x}"); // ERROR_ACCESS_DENIED
            }
            assert_eq!(ctx.memory.read::<u8>(view), 0x5a);
            assert!(UnmapViewOfFile(&mut ctx, view));
            assert!(CloseHandle(&mut ctx, m));
            assert!(CloseHandle(&mut ctx, f));
        },
    );
}
