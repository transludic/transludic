use super::*;
use crate::test_util::{context, in_own_process};

fn query_mbi(ctx: &mut runtime::Context, addr: u32) -> [u32; 7] {
    let buf = 0x1_0000;
    assert_eq!(VirtualQuery(ctx, addr, buf, 28), 28);
    let mut out = [0u32; 7];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = ctx.memory.read::<u32>(buf + (i as u32) * 4);
    }
    out
}

#[test]
fn mapping_access_image_query_and_shared_commit() {
    in_own_process(
        concat!(
            module_path!(),
            "::mapping_access_image_query_and_shared_commit"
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
            let dir = std::env::temp_dir().join(format!("winapi-vviews-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let mut img = b"MZ".to_vec();
            img.resize(0x2000, 0);
            std::fs::write(dir.join("img.dll"), &img).unwrap();
            std::env::set_current_dir(&dir).unwrap();

            // 1. Anonymous PAGE_READONLY mapping refuses FILE_MAP_WRITE (ERROR_ACCESS_DENIED)
            //    and allows FILE_MAP_READ; VirtualAlloc(MEM_COMMIT) enforces compatibility and
            //    updates VirtualQuery's Protect.
            let ro = CreateFileMappingA(&mut ctx, crate::HANDLE::invalid(), 0, 0x02, 0, 0x2000, 0);
            assert!(!ro.is_null());
            assert_eq!(MapViewOfFile(&mut ctx, ro, 0x02, 0, 0, 0), 0);
            assert_eq!(last_error(), 5);
            let v = MapViewOfFile(&mut ctx, ro, 0x04, 0, 0, 0);
            assert_ne!(v, 0);
            // Incompatible commit (PAGE_READWRITE on PAGE_READONLY view) -> ERROR_INVALID_PARAMETER.
            assert_eq!(
                VirtualAlloc(&mut ctx, crate::Ptr::new(v), 0x1000, 0x1000, 0x04),
                0
            );
            assert_eq!(last_error(), 87);
            // Compatible commit (PAGE_NOACCESS on PAGE_READONLY view) updates Protect.
            assert_ne!(
                VirtualAlloc(&mut ctx, crate::Ptr::new(v), 0x1000, 0x1000, 0x01),
                0
            );
            assert_eq!(query_mbi(&mut ctx, v)[5], 0x01);
            assert!(UnmapViewOfFile(&mut ctx, v));

            // 2. DuplicateHandle with desired_access=0 makes mapping unmappable.
            let dup_out = 0x1_0100;
            assert!(DuplicateHandle(
                &mut ctx,
                0xffff_ffff,
                ro.to_raw(),
                0xffff_ffff,
                dup_out,
                0,
                false,
                0,
            ));
            let dup = crate::HANDLE::from_raw(ctx.memory.read::<u32>(dup_out));
            assert_eq!(MapViewOfFile(&mut ctx, dup, 0x04, 0, 0, 0), 0);
            assert_eq!(last_error(), 5);
            assert!(CloseHandle(&mut ctx, dup));
            assert!(CloseHandle(&mut ctx, ro));

            // 3. SEC_IMAGE refuses PAGE_READWRITE and reports MEM_IMAGE / PAGE_EXECUTE_WRITECOPY /
            //    PAGE_READONLY in VirtualQuery.
            for (i, b) in b"img.dll\0".iter().enumerate() {
                ctx.memory.write::<u8>(0x2000 + i as u32, *b);
            }
            let hf = CreateFileA(
                &mut ctx,
                crate::Ptr::new(0x2000),
                0xa000_0000,
                1,
                crate::Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert!(!hf.is_invalid());
            assert!(CreateFileMappingA(&mut ctx, hf, 0, 0x0100_0004, 0, 0, 0).is_null());
            assert_eq!(last_error(), 87);
            let sec = CreateFileMappingA(&mut ctx, hf, 0, 0x0100_0002, 0, 0, 0);
            assert!(!sec.is_null());
            let iv = MapViewOfFile(&mut ctx, sec, 0x04, 0, 0, 0);
            assert_ne!(iv, 0);
            let mbi = query_mbi(&mut ctx, iv);
            assert_eq!(mbi[2], 0x80, "AllocationProtect = PAGE_EXECUTE_WRITECOPY");
            assert_eq!(mbi[5], 0x02, "Protect = PAGE_READONLY");
            assert_eq!(mbi[6], 0x0100_0000, "Type = MEM_IMAGE");
            assert!(UnmapViewOfFile(&mut ctx, iv));
            assert!(CloseHandle(&mut ctx, sec));
            assert!(CloseHandle(&mut ctx, hf));

            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
