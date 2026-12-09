// SPDX-License-Identifier: LGPL-2.1-or-later
//! Wine's own StretchBlt checks, ported: dlls/gdi32/tests/bitmap.c test_StretchBlt, its
//! "top-down to top-down" check_StretchBlt_stretch cases (16x16 32-bit DIB sections, SRCCOPY,
//! the DC's default stretch mode BLACKONWHITE). Copyright the Wine project authors;
//! LGPL-2.1-or-later. Left out: the MM_ISOTROPIC case (mapping modes) and the todo_wine one.
// provenance: wine-data dlls/gdi32/tests/bitmap.c test_StretchBlt (LGPL-2.1-or-later)

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, HDC},
};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A 16x16 top-down 32-bit DIB section selected into a new DC: the DC and the bits' address.
fn dib16(ctx: &mut Context) -> (HDC, u32) {
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&16i32.to_le_bytes());
    bi.extend_from_slice(&(-16i32).to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    bi.extend_from_slice(&[0; 24]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    (dc, ctx.memory.read::<u32>(BITS_OUT))
}

fn put(ctx: &mut Context, bits: u32, px: &[(u32, u32)]) {
    assert!(crate::guest::write_bytes(&mut ctx.memory, bits, &[0; 1024]));
    for &(i, v) in px {
        ctx.memory.write::<u32>(bits + i * 4, v);
    }
}

#[test]
fn wine_test_stretch_blt() {
    crate::test_util::in_own_process(concat!(module_path!(), "::wine_test_stretch_blt"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let (dst, dbits) = dib16(ctx);
        let (src, sbits) = dib16(ctx);
        let first = [
            (0, 0xCAFED00D),
            (1, 0xFEEDFACE),
            (16, 0xFEDCBA98),
            (17, 0x76543210),
        ];
        let second = [
            (0, 0x0000ff00),
            (1, 0x0000f0f0),
            (2, 0x0000cccc),
            (3, 0x0000aaaa),
            (16, 0xFEDCBA98),
            (17, 0x76543210),
        ];
        let (s0, s1, s2, s3) = (0x0000ff00u32, 0x0000f0f0u32, 0x0000ccccu32, 0x0000aaaau32);
        // (Wine's line, destination x, y, w, h, source x, y, w, h, the source, the expected
        // destination's non-zero pixels.)
        type Case = (u32, [i32; 8], bool, Vec<(u32, u32)>);
        let cases: Vec<Case> = vec![
            (3181, [0, 0, 2, 2, 0, 0, 2, 2], false, first.to_vec()),
            (3186, [0, 0, 1, 1, 0, 0, 1, 1], false, vec![(0, 0xCAFED00D)]),
            (
                3191,
                [0, 0, 2, 2, 0, 0, 1, 1],
                false,
                vec![
                    (0, 0xCAFED00D),
                    (1, 0xCAFED00D),
                    (16, 0xCAFED00D),
                    (17, 0xCAFED00D),
                ],
            ),
            (3197, [0, 0, 1, 1, 0, 0, 2, 2], false, vec![(0, 0xCAFED00D)]),
            (
                3202,
                [0, 0, 2, 2, 1, 1, -2, -2],
                false,
                vec![
                    (0, 0x76543210),
                    (1, 0xFEDCBA98),
                    (16, 0xFEEDFACE),
                    (17, 0xCAFED00D),
                ],
            ),
            (
                3207,
                [1, 1, -2, -2, 0, 0, 2, 2],
                false,
                vec![
                    (0, 0x76543210),
                    (1, 0xFEDCBA98),
                    (16, 0xFEEDFACE),
                    (17, 0xCAFED00D),
                ],
            ),
            (
                3219,
                [1, 1, 2, 2, 0, 0, 2, 2],
                false,
                vec![
                    (17, 0xCAFED00D),
                    (18, 0xFEEDFACE),
                    (33, 0xFEDCBA98),
                    (34, 0x76543210),
                ],
            ),
            // When the destination is 1 wide, src width - 1 pixels merge (ANDed).
            (3229, [0, 0, 1, 1, 0, 0, 2, 1], true, vec![(0, s0)]),
            (3233, [0, 0, 1, 1, 0, 0, 3, 1], true, vec![(0, s0 & s1)]),
            (
                3237,
                [0, 0, 1, 1, 0, 0, 4, 1],
                true,
                vec![(0, s0 & s1 & s2)],
            ),
            (3242, [0, 0, 1, 1, 2, 0, -2, 1], true, vec![(0, s1 & s2)]),
            (
                3247,
                [0, 0, 2, 1, 0, 0, 4, 1],
                true,
                vec![(0, s0 & s1), (1, s2 & s3)],
            ),
            (3253, [0, 0, 1, 1, 0, 0, 1, 2], true, vec![(0, s0)]),
            // The destination rectangle doesn't fit in the bitmap.
            (
                3270,
                [2, 2, -8, -8, 0, 0, 8, 8],
                true,
                vec![
                    (17, 0x76543210),
                    (18, 0xfedcba98),
                    (32, s2),
                    (33, s1),
                    (34, s0),
                ],
            ),
            // The source rectangle doesn't fit in the bitmap (the destination moves).
            (
                3277,
                [0, 0, 8, 8, 2, 2, -8, -8],
                true,
                vec![
                    (102, 0x76543210),
                    (103, 0xfedcba98),
                    (117, s2),
                    (118, s1),
                    (119, s0),
                ],
            ),
            (
                3283,
                [8, 8, -18, -18, 0, 0, 18, 18],
                true,
                vec![
                    (85, 0x76543210),
                    (86, 0xfedcba98),
                    (99, s3),
                    (100, s2),
                    (101, s1),
                    (102, s0),
                ],
            ),
        ];
        for (line, [xd, yd, wd, hd, xs, ys, ws, hs], second_src, want) in cases {
            put(ctx, sbits, if second_src { &second } else { &first });
            put(ctx, dbits, &[]);
            gdi32::StretchBlt(ctx, dst, xd, yd, wd, hd, src, xs, ys, ws, hs, 0x00cc_0020);
            let got: Vec<(u32, u32)> = (0..256u32)
                .map(|i| (i, ctx.memory.read::<u32>(dbits + i * 4)))
                .filter(|&(_, v)| v != 0)
                .collect();
            let want: Vec<(u32, u32)> = want.into_iter().filter(|&(_, v)| v != 0).collect();
            assert_eq!(got, want, "bitmap.c line {line}");
        }
    });
}

// provenance: clean tools/wineprobe/gdi32_stretchblt_clip.c (Wine 12 run outputs)
/// StretchBlt's clipping as Wine 12 does it (deusex-web tools/wineprobe/gdi32_stretchblt_clip.c):
/// a mirrored shrink whose source overhangs draws only inside the program's destination
/// rectangle; a destination off the bitmap draws nothing; a destination that a 1-wide trim makes
/// the source's size copies from the source's visible origin; the OR (WHITEONBLACK) shrink; and
/// SetStretchBltMode's checks.
#[test]
fn stretch_blt_clipping_as_wine() {
    const PROBE: &str = include_str!("stretchblt_clip_wine_probe.txt");
    let probe = |name: &str| -> &'static str {
        PROBE
            .lines()
            .find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix(' ')))
            .unwrap_or_else(|| panic!("no probe line {name}"))
    };
    crate::test_util::in_own_process(
        concat!(module_path!(), "::stretch_blt_clipping_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (dst, dbits) = dib16(ctx);
            let (src, sbits) = dib16(ctx);
            for i in 0..256u32 {
                ctx.memory
                    .write::<u32>(sbits + i * 4, 0x0001_0000 * (i / 16 + 1) + i % 16 + 1);
            }
            let case = |ctx: &mut Context,
                        name: &str,
                        [xd, yd, wd, hd, xs, ys, ws, hs]: [i32; 8]| {
                assert!(crate::guest::write_bytes(
                    &mut ctx.memory,
                    dbits,
                    &[0; 1024]
                ));
                let r =
                    gdi32::StretchBlt(ctx, dst, xd, yd, wd, hd, src, xs, ys, ws, hs, 0x00cc_0020);
                let px: String = (0..256u32)
                    .map(|i| (i, ctx.memory.read::<u32>(dbits + i * 4)))
                    .filter(|&(_, v)| v != 0)
                    .map(|(i, v)| format!("{i}:{v:08x},"))
                    .collect();
                assert_eq!(format!("ret={} px={px}", r as i32), probe(name), "{name}");
            };
            case(ctx, "mirror_shrink_overhang", [0, 0, 4, 1, 2, 0, -8, 1]);
            case(
                ctx,
                "mirror_shrink_overhang_wide",
                [0, 0, 8, 1, 15, 0, -17, 1],
            );
            case(ctx, "mirror_dst_off_bitmap", [-4, 0, 4, 1, 0, 0, -9, 1]);
            case(
                ctx,
                "mirror_shrink_overhang_interior",
                [4, 2, 4, 2, 2, 0, -8, 2],
            );
            case(ctx, "mirror_shrink_overhang_v", [0, 4, 1, 4, 0, 2, 1, -8]);
            case(ctx, "mirror_dst_neg_overhang", [6, 0, -4, 1, 14, 0, 8, 1]);
            case(ctx, "one_from_left_of_bitmap", [0, 0, 1, 1, -1, 0, 2, 1]);
            case(ctx, "one_from_left_of_bitmap2", [3, 3, 1, 1, -1, 0, 3, 1]);
            case(ctx, "equal_from_left_of_bitmap", [0, 0, 2, 1, -1, 0, 2, 1]);
            // Wine's copy reads past the source's visible range into the next row (its dst 1 is
            // 00020001); ours leaves that pixel (faked: a read outside what the program named).
            {
                let want = probe("trim_copy_overread");
                assert!(want.ends_with("px=0:00010010,1:00020001,"), "{want}");
                assert!(crate::guest::write_bytes(
                    &mut ctx.memory,
                    dbits,
                    &[0; 1024]
                ));
                let r = gdi32::StretchBlt(ctx, dst, 0, 0, 2, 1, src, 15, 0, 2, 2, 0x00cc_0020);
                assert!(r);
                assert_eq!(
                    ctx.memory.read::<u32>(dbits),
                    0x0001_0010,
                    "trim_copy_overread dst 0"
                );
                assert_eq!(
                    ctx.memory.read::<u32>(dbits + 4),
                    0,
                    "trim_copy_overread dst 1 (faked)"
                );
            }

            let r = gdi32::SetStretchBltMode(ctx, dst, gdi32::WHITEONBLACK);
            assert_eq!(format!("ret={r}"), probe("setmode_whiteonblack"));
            case(ctx, "or_shrink", [0, 0, 2, 1, 0, 0, 4, 1]);
            case(ctx, "or_shrink_v", [0, 0, 1, 2, 0, 0, 1, 4]);

            for (name, mode) in [("setmode_0", 0), ("setmode_5", 5)] {
                crate::kernel32::set_last_error(0xdead_beef);
                let r = gdi32::SetStretchBltMode(ctx, dst, mode);
                let err = crate::kernel32::GetLastError(ctx);
                assert_eq!(format!("ret={r} err={err}"), probe(name), "{name}");
            }
            let r = gdi32::GetStretchBltMode(ctx, dst);
            assert_eq!(format!("ret={r}"), probe("getmode_after"));
        },
    );
}
