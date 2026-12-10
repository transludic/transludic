//! Font enumeration reports each face's own metrics (issue 1009: enum_entry and
//! bitmap_enum_entry realised the family, so find_face could pick another face of it). Wine:
//! dlls/win32u/font.c font_EnumFontFamilies enumerates each face (enum_face_charsets) with its
//! own TEXTMETRIC (freetype.c get_text_metrics of that face); Tahoma Bold (Wine's tahomabd.ttf)
//! is weight 700 with NTM_BOLD, Tahoma 400 with NTM_REGULAR.

use super::*;
use font::ANSI_CHARSET;

#[test]
fn each_face_enumerated_as_itself() {
    let faces: Vec<&'static font::Face> = font::all_faces()
        .into_iter()
        .filter(|f| f.family == "Tahoma")
        .collect();
    if faces.len() < 2 {
        eprintln!("skipped: Tahoma's regular and bold faces aren't installed");
        return;
    }
    for face in faces {
        let e = enum_entry("Tahoma", face, None, ANSI_CHARSET, None);
        assert_eq!(e.tm.weight, i32::from(face.weight), "{}", face.file);
        let want = if face.bold { NTM_BOLD } else { NTM_REGULAR };
        assert_eq!(
            e.ntm_flags & (NTM_BOLD | NTM_REGULAR),
            want,
            "{}",
            face.file
        );
    }
}

/// Issue 1011. A face name near the end of guest memory reads up to its NUL (it used to be a
/// fixed 64-character read, which failed whole there and read as empty).
#[test]
fn face_name_at_the_end_of_memory() {
    let mut ctx = crate::test_util::context();
    let end = ctx.memory.bytes.len() as u32;
    guest::write_bytes(&mut ctx.memory, end - 7, b"Tahoma\0");
    assert_eq!(read_cstr_a(&ctx, end - 7).as_deref(), Some("Tahoma"));
    let w: Vec<u8> = "Tahoma\0"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    guest::write_bytes(&mut ctx.memory, end - 14, &w);
    assert_eq!(read_cstr_w(&ctx, end - 14).as_deref(), Some("Tahoma"));
}

/// Issue 1012. A face added, removed and added again gets a file key of its own (the key was
/// built from the list's length, which repeats after a removal, so the new face named the old
/// one's cached data).
#[test]
fn re_added_font_has_a_new_key() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::re_added_font_has_a_new_key"),
        || {
            let Ok(data) = std::fs::read("/usr/share/wine/fonts/vgasys.fon") else {
                eprintln!("skipped: no Wine vgasys.fon");
                return;
            };
            let path = "/test/re_added/vgasys.fon";
            let keys = || -> Vec<&'static str> {
                font::all_faces()
                    .into_iter()
                    .filter(|f| f.file.ends_with(path))
                    .map(|f| f.file)
                    .collect()
            };
            assert_ne!(font::add_font_file(path, data.clone(), false), 0);
            let first = keys();
            assert!(first.iter().all(|k| font::file_cached(k)));
            assert!(font::remove_font_file(path, false));
            // Its bytes go with it (the review of issue 1012: each re-add kept another copy).
            assert!(first.iter().all(|k| !font::file_cached(k)));
            assert_ne!(font::add_font_file(path, data, false), 0);
            let second = keys();
            assert!(!second.is_empty());
            assert!(
                second.iter().all(|k| !first.contains(k)),
                "{first:?} {second:?}"
            );
        },
    );
}

/// Issue 1013. AddFontResource of a .fot adds its TrueType file (Wine: dlls/gdi32/text.c
/// AddFontResourceExW) without first logging the .fot as a file that isn't a font.
#[test]
fn fot_add_logs_no_refusal() {
    crate::test_util::in_own_process(concat!(module_path!(), "::fot_add_logs_no_refusal"), || {
        let mut ctx = crate::test_util::context();
        font::use_wine_fonts();
        let dir = std::env::temp_dir().join(format!("theseus-fot1013-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tests = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../wine/wine-12.0-rc1/dlls/gdi32/tests/"
        );
        std::fs::copy(format!("{tests}wine_vdmx.ttf"), dir.join("wine_vdmx.ttf")).unwrap();
        let up = "..\\".repeat(std::env::current_dir().unwrap().components().count() - 1);
        let dos = |name: &str| {
            let rel: Vec<String> = dir
                .components()
                .skip(1)
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            format!("{up}{}\\{name}", rel.join("\\"))
        };
        const FOT: u32 = 0x5000;
        const TTF: u32 = 0x5400;
        guest::write_bytes(
            &mut ctx.memory,
            FOT,
            format!("{}\0", dos("y.fot")).as_bytes(),
        );
        guest::write_bytes(
            &mut ctx.memory,
            TTF,
            format!("{}\0", dos("wine_vdmx.ttf")).as_bytes(),
        );
        assert!(CreateScalableFontResourceA(&mut ctx, 0, FOT, TTF, 0));
        assert_ne!(AddFontResourceExA(&mut ctx, FOT, 0, 0), 0);
        let refused = crate::faked::snapshot()
            .into_iter()
            .any(|(_, _, what, _)| what.contains("neither a TrueType/OpenType font"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!refused, "a false 'not added' refusal was logged");
    });
}

/// Issue 1014. Wine: dlls/win32u/font.c NtGdiExtTextOutW switches on the horizontal and
/// vertical alignment with no case for the invalid values (4 and 16): with TA_UPDATECP | 4 the
/// current position doesn't move.
#[test]
fn invalid_text_align_keeps_the_position() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::invalid_text_align_keeps_the_position"),
        || {
            let mut ctx = crate::test_util::context();
            font::use_wine_fonts();
            let dc = gdi32::CreateCompatibleDC(&mut ctx, HDC::null());
            SetTextAlign(&mut ctx, dc, TA_UPDATECP | 4);
            assert!(gdi32::MoveToEx(&mut ctx, dc, 5, 5, crate::Ptr::new(0)));
            guest::write_bytes(&mut ctx.memory, 0x2000, b"ab\0");
            assert!(TextOutA(&mut ctx, dc, 0, 0, 0x2000, 2));
            let pt = 0x2100;
            assert!(gdi32::MoveToEx(&mut ctx, dc, 0, 0, crate::Ptr::new(pt)));
            assert_eq!(ctx.memory.read::<[i32; 2]>(pt), [5, 5]);
        },
    );
}
