use super::*;

#[test]
fn shell32_pidl_malloc_find_executable_and_extract_icon_ex() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::shell32_pidl_malloc_find_executable_and_extract_icon_ex"
        ),
        || {
            let root =
                std::env::temp_dir().join(format!("winapi-shell32-extra-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("app.exe"), b"MZ").unwrap();
            std::fs::write(root.join("notes.txt"), b"hello").unwrap();
            std::env::set_current_dir(&root).unwrap();

            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x4_0000);

            // SHGetSpecialFolderLocation + SHGetPathFromIDListA/W round-trip
            let ppidl = 0x1_0000;
            let path_a = 0x1_0100;
            let path_w = 0x1_0400;
            assert_eq!(
                SHGetSpecialFolderLocation(&mut ctx, 0, 0x05, 0),
                E_INVALIDARG
            );
            assert_eq!(
                SHGetSpecialFolderLocation(&mut ctx, 0, 0x7f, ppidl),
                E_INVALIDARG
            );
            assert_eq!(SHGetSpecialFolderLocation(&mut ctx, 0, 0x05, ppidl), 0); // CSIDL_PERSONAL
            let pidl = ctx.memory.read::<u32>(ppidl);
            assert_ne!(pidl, 0);
            assert!(SHGetPathFromIDListA(&mut ctx, pidl, path_a));
            assert_eq!(ctx.memory.read_str(path_a), "C:\\Users\\Player\\Documents");
            assert!(SHGetPathFromIDListW(&mut ctx, pidl, path_w));
            assert_eq!(
                ctx.memory.read_wstr(path_w).to_string_lossy(),
                "C:\\Users\\Player\\Documents"
            );
            crate::ole32::CoTaskMemFree(&mut ctx, pidl);

            // Virtual CSIDL returns a PIDL that SHGetPathFromIDList rejects with FALSE.
            assert_eq!(SHGetSpecialFolderLocation(&mut ctx, 0, 0x1d, ppidl), 0);
            let vpidl = ctx.memory.read::<u32>(ppidl);
            assert_ne!(vpidl, 0);
            assert!(!SHGetPathFromIDListA(&mut ctx, vpidl, path_a));
            assert_eq!(ctx.memory.read_str(path_a), "");
            crate::ole32::CoTaskMemFree(&mut ctx, vpidl);

            // Empty desktop PIDL ({0, 0}) resolves to Desktop path.
            let desk_pidl = 0x1_0800;
            ctx.memory.write::<u16>(desk_pidl, 0);
            assert!(SHGetPathFromIDListA(&mut ctx, desk_pidl, path_a));
            assert_eq!(ctx.memory.read_str(path_a), "C:\\Users\\Player\\Desktop");
            assert!(!SHGetPathFromIDListA(&mut ctx, 0, path_a));

            // SHGetMalloc rejects NULL with E_INVALIDARG.
            assert_eq!(SHGetMalloc(&mut ctx, 0), E_INVALIDARG);

            // FindExecutableA: executable succeeds (> 32), document -> SE_ERR_NOASSOC (31), missing -> SE_ERR_FNF (2).
            let file_a = 0x1_1000;
            let res_a = 0x1_1200;
            crate::guest::write_bytes(&mut ctx.memory, file_a, b"app.exe\0");
            assert!(FindExecutableA(&mut ctx, file_a, 0, res_a) > 32);
            assert_eq!(ctx.memory.read_str(res_a), "app.exe");

            crate::guest::write_bytes(&mut ctx.memory, file_a, b"notes.txt\0");
            assert_eq!(FindExecutableA(&mut ctx, file_a, 0, res_a), 31);
            assert_eq!(ctx.memory.read_str(res_a), "");

            crate::guest::write_bytes(&mut ctx.memory, file_a, b"missing.exe\0");
            assert_eq!(FindExecutableA(&mut ctx, file_a, 0, res_a), 2);
            assert_eq!(FindExecutableA(&mut ctx, 0, 0, res_a), 2);

            // ExtractIconExW: count query (-1), extraction (0), missing file (u32::MAX).
            let file_w = 0x1_1400;
            let large_out = 0x1_1600;
            let small_out = 0x1_1604;
            let w_app: Vec<u8> = "app.exe\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, file_w, &w_app);
            assert_eq!(ExtractIconExW(&mut ctx, file_w, -1, 0, 0, 0), 1);
            assert_eq!(
                ExtractIconExW(&mut ctx, file_w, 0, large_out, small_out, 1),
                1
            );
            assert_ne!(ctx.memory.read::<u32>(large_out), 0);
            assert_ne!(ctx.memory.read::<u32>(small_out), 0);
            assert_eq!(
                ExtractIconExW(&mut ctx, file_w, 5, large_out, small_out, 1),
                0
            );

            let w_missing: Vec<u8> = "nope.exe\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            crate::guest::write_bytes(&mut ctx.memory, file_w, &w_missing);
            assert_eq!(
                ExtractIconExW(&mut ctx, file_w, 0, large_out, small_out, 1),
                u32::MAX
            );

            let _ = std::fs::remove_dir_all(&root);
        },
    );
}
