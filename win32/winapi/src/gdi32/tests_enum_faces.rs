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
