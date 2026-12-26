//! LoadCursorFromFileA/W against Wine 12: the expected values are a Wine 12 run's
//! (deusex-web tools/wineprobe/user32_loadcursorfromfile.c, its .wine.txt), the files written
//! byte for byte as the probe writes them. Never this implementation's own output.
// provenance: clean (Wine 12 run outputs: tools/wineprobe/user32_loadcursorfromfile.wine.txt)

use runtime::Context;

use crate::{
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;

/// The probe's 32x32 1 bpp cursor, hotspot (5, 7).
pub(super) fn cur() -> Vec<u8> {
    let mut c = vec![0u8; 22 + 40 + 8 + 128 + 128];
    let dib = (c.len() - 22) as u32;
    c[2..4].copy_from_slice(&2u16.to_le_bytes());
    c[4..6].copy_from_slice(&1u16.to_le_bytes());
    c[6] = 32;
    c[7] = 32;
    c[8] = 2;
    c[10..12].copy_from_slice(&5u16.to_le_bytes());
    c[12..14].copy_from_slice(&7u16.to_le_bytes());
    c[14..18].copy_from_slice(&dib.to_le_bytes());
    c[18..22].copy_from_slice(&22u32.to_le_bytes());
    c[22..26].copy_from_slice(&40u32.to_le_bytes());
    c[26..30].copy_from_slice(&32u32.to_le_bytes());
    c[30..34].copy_from_slice(&64u32.to_le_bytes());
    c[34..36].copy_from_slice(&1u16.to_le_bytes());
    c[36..38].copy_from_slice(&1u16.to_le_bytes());
    c[66..70].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
    c
}

/// The probe's one-frame animated cursor.
fn ani() -> Vec<u8> {
    let c = cur();
    let mut a = Vec::new();
    a.extend(b"RIFF\0\0\0\0ACON");
    a.extend(b"anih");
    a.extend(36u32.to_le_bytes());
    for v in [36u32, 1, 1, 0, 0, 0, 0, 10, 1] {
        a.extend(v.to_le_bytes());
    }
    a.extend(b"LIST");
    a.extend(((4 + 8 + c.len()) as u32).to_le_bytes());
    a.extend(b"fram");
    a.extend(b"icon");
    a.extend((c.len() as u32).to_le_bytes());
    a.extend(&c);
    let riff = (a.len() - 8) as u32;
    a[4..8].copy_from_slice(&riff.to_le_bytes());
    a
}

fn load_a(ctx: &mut Context, name: &str) -> (bool, u32) {
    crate::guest::write_bytes(&mut ctx.memory, NAME, name.as_bytes());
    ctx.memory.write::<u8>(NAME + name.len() as u32, 0);
    set_last_error(0xdead_beef);
    let h = LoadCursorFromFileA(ctx, NAME);
    (h == 0, last_error())
}

/// tools/wineprobe/user32_loadcursorfromfile.wine.txt (Wine 12): (null, last error) per file.
#[test]
fn load_cursor_from_file() {
    in_own_process(concat!(module_path!(), "::load_cursor_from_file"), || {
        let dir = std::env::temp_dir().join(format!("uicov-curfile-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let mut ctx = context_of(0x20_0000);
        let ctx = &mut ctx;
        crate::kernel32::init_state(0, 0..0);

        std::fs::write("good.cur", cur()).unwrap();
        assert_eq!(load_a(ctx, "good.cur"), (false, 0)); // cur_good
        let w: Vec<u16> = "good.cur\0".encode_utf16().collect();
        for (i, c) in w.iter().enumerate() {
            ctx.memory.write::<u16>(NAME + 2 * i as u32, *c);
        }
        set_last_error(0xdead_beef);
        assert_ne!(LoadCursorFromFileW(ctx, NAME), 0); // cur_good_w
        assert_eq!(last_error(), 0);

        assert_eq!(load_a(ctx, "no_such_file.cur"), (true, 2)); // cur_missing
        std::fs::write("empty.cur", b"").unwrap();
        assert_eq!(load_a(ctx, "empty.cur"), (true, 1006)); // cur_empty

        let mut c = cur();
        c[4..6].copy_from_slice(&0u16.to_le_bytes());
        std::fs::write("noentries.cur", &c[..6]).unwrap();
        assert_eq!(load_a(ctx, "noentries.cur"), (true, 0)); // cur_noentries

        let mut c = cur();
        c[14..18].copy_from_slice(&0x1_0000u32.to_le_bytes());
        std::fs::write("pastend.cur", &c).unwrap();
        assert_eq!(load_a(ctx, "pastend.cur"), (true, 0)); // cur_pastend

        let mut c = cur();
        c[2..4].copy_from_slice(&1u16.to_le_bytes());
        std::fs::write("icon.cur", &c).unwrap();
        assert_eq!(load_a(ctx, "icon.cur"), (false, 0)); // cur_iconfile

        std::fs::write("notacon.ani", b"RIFF\x04\x00\x00\x00WAVE").unwrap();
        assert_eq!(load_a(ctx, "notacon.ani"), (true, 0)); // ani_notacon
        std::fs::write("good.ani", ani()).unwrap();
        assert_eq!(load_a(ctx, "good.ani"), (false, 0)); // ani_good
    });
}

/// A 4x4 RGBA PNG (png's encoder), as a .cur entry's image.
fn png_cur() -> Vec<u8> {
    let mut img = Vec::new();
    {
        let mut e = png::Encoder::new(&mut img, 4, 4);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().unwrap();
        w.write_image_data(&[0x80u8; 64]).unwrap();
    }
    let mut c = vec![0u8; 22];
    c[2..4].copy_from_slice(&2u16.to_le_bytes());
    c[4..6].copy_from_slice(&1u16.to_le_bytes());
    c[6] = 4;
    c[7] = 4;
    c[14..18].copy_from_slice(&(img.len() as u32).to_le_bytes());
    c[18..22].copy_from_slice(&22u32.to_le_bytes());
    c.extend(img);
    c
}

/// Wine's implementation (dlls/user32/cursoricon.c), where the probe has no line: a PNG entry
/// loads (create_icon_frame's PNG_SIGN case, load_png); a BITMAPINFOHEADER with a compression
/// other than BI_RGB/BI_BITFIELDS doesn't; an .ani without "anih", or whose anih lacks
/// ANI_FLAG_ICON, doesn't (CURSORICON_CreateIconFromANI); a NULL or empty name is
/// ERROR_PATH_NOT_FOUND (kernelbase CreateFileW).
#[test]
fn load_cursor_from_file_wine_cases() {
    in_own_process(
        concat!(module_path!(), "::load_cursor_from_file_wine_cases"),
        || {
            let dir = std::env::temp_dir().join(format!("uicov-curfile2-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);

            std::fs::write("png.cur", png_cur()).unwrap();
            assert_eq!(load_a(ctx, "png.cur"), (false, 0));
            // The PNG cut after its IHDR (no image data): load_png fails.
            let mut bad = png_cur()[..22 + 8 + 25].to_vec();
            bad[14..18].copy_from_slice(&(8u32 + 25).to_le_bytes());
            std::fs::write("badpng.cur", bad).unwrap();
            assert_eq!(load_a(ctx, "badpng.cur").0, true);
            // A bad chunk CRC alone: libpng (load_png) only warns; it loads.
            let mut crc = png_cur();
            let n = crc.len();
            crc[n - 1] ^= 0xff; // IEND's CRC
            std::fs::write("crc.cur", crc).unwrap();
            assert_eq!(load_a(ctx, "crc.cur"), (false, 0));
            // An IHDR claiming 20000x20000 RGBA in a small file: no cursor (and no 1.6 GB buffer).
            let mut huge = png_cur();
            huge[22 + 16..22 + 20].copy_from_slice(&20000u32.to_be_bytes());
            huge[22 + 20..22 + 24].copy_from_slice(&20000u32.to_be_bytes());
            std::fs::write("huge.cur", huge).unwrap();
            assert_eq!(load_a(ctx, "huge.cur").0, true);
            // A DIB whose header is there but whose colour image is cut off: create_icon_frame's
            // "truncated file".
            let c = cur();
            std::fs::write("cut.cur", &c[..22 + 48 + 64]).unwrap();
            let mut cut = c[..22 + 48 + 64].to_vec();
            cut[14..18].copy_from_slice(&((48 + 64) as u32).to_le_bytes());
            std::fs::write("cut.cur", &cut).unwrap();
            assert_eq!(load_a(ctx, "cut.cur"), (true, 0));

            let mut c = cur();
            c[38..42].copy_from_slice(&1u32.to_le_bytes()); // BI_RLE8
            std::fs::write("rle.cur", &c).unwrap();
            assert_eq!(load_a(ctx, "rle.cur"), (true, 0));

            let mut a = ani();
            a[12..16].copy_from_slice(b"xxxx"); // no "anih" chunk
            std::fs::write("noanih.ani", &a).unwrap();
            assert_eq!(load_a(ctx, "noanih.ani"), (true, 0));
            let mut a = ani();
            a[20 + 32..20 + 36].copy_from_slice(&0u32.to_le_bytes()); // flags without ANI_FLAG_ICON
            std::fs::write("rawani.ani", &a).unwrap();
            assert_eq!(load_a(ctx, "rawani.ani"), (true, 0));

            assert_eq!(load_a(ctx, ""), (true, 3));
            set_last_error(0xdead_beef);
            assert_eq!(LoadCursorFromFileA(ctx, 0), 0);
            assert_eq!(last_error(), 3);
        },
    );
}

/// Wine run smaller.c: CopyIcon of a cursor from a file is a cursor of its own; it can be set,
/// and stays when the original is destroyed. (There the destroyed one can't be copied any more,
/// error 1402; DestroyCursor here frees no cursor from a file, which its faked line says.)
#[test]
fn a_file_cursor_can_be_copied() {
    in_own_process(
        concat!(module_path!(), "::a_file_cursor_can_be_copied"),
        || {
            let dir = std::env::temp_dir().join(format!("curfile-copy-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            std::fs::write("good.cur", cur()).unwrap();
            crate::guest::write_bytes(&mut ctx.memory, NAME, b"good.cur\0");
            let original = LoadCursorFromFileA(ctx, NAME);
            assert_ne!(original, 0);
            // CopyImage doesn't take it, which the log says (Wine run user32_file_cursor.c: a new
            // cursor).
            assert!(crate::faked::snapshot().iter().any(|(_, area, what, _)| {
                *area == "user32" && what.contains("CopyImage doesn't take the cursor")
            }));
            let copy = CopyIcon(ctx, original);
            assert!(copy != 0 && copy != original);
            assert_eq!(DestroyCursor(ctx, original), 1);
            SetCursor(ctx, copy);
            assert_eq!(GetCursor(ctx), copy);
            assert_ne!(CopyIcon(ctx, copy), 0);
            SetCursor(ctx, 0);
            assert_eq!(DestroyCursor(ctx, copy), 1);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
