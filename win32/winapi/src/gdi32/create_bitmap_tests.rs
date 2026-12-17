//! CreateBitmap's initial bits read back through GetDIBits on a memory DC (issue 1310: Wine's
//! dlls/opengl32/tests/opengl.c test_bitmap_rendering reads a CreateBitmap DDB with GetDIBits
//! and expects the bits it was made with). Wine: dlls/win32u/bitmap.c NtGdiCreateBitmap sets
//! them with NtGdiSetBitmapBits, rows top-down, get_bitmap_stride bytes each (a multiple of
//! 2); GetDIBits into a 32-bit BI_RGB DIB gives each pixel as 0x00RRGGBB (the low 24 bits
//! compared, as opengl.c does).

use super::*;
use crate::gdi32;

const BITS_IN: u32 = 0x3f_0000;
const INFO: u32 = 0x3f_1000;
const OUT: u32 = 0x3f_2000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// GetDIBits of `hbm`, selected into a memory DC as opengl.c's is, into a top-down 32-bit
/// BI_RGB DIB of w x h: the pixels' low 24 bits.
fn read_back(ctx: &mut Context, hbm: HBITMAP, w: i32, h: i32) -> Vec<u32> {
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    assert!(!gdi32::SelectObject(ctx, dc, hbm.into()).is_null());
    ctx.memory
        .write::<[u32; 3]>(INFO, [40, w as u32, (-h) as u32]);
    ctx.memory.write::<[u16; 2]>(INFO + 12, [1, 32]);
    ctx.memory
        .write::<[u32; 6]>(INFO + 16, [0, (w * h * 4) as u32, 0, 0, 0, 0]);
    crate::guest::fill(&mut ctx.memory, OUT, (w * h * 4) as usize, 0xaa);
    let n = gdi32::GetDIBits(ctx, dc, hbm, 0, h as u32, OUT, INFO, 0);
    assert_eq!(n, h, "GetDIBits lines");
    (0..(w * h) as u32)
        .map(|i| ctx.memory.read::<u32>(OUT + 4 * i) & 0xff_ffff)
        .collect()
}

#[test]
fn create_bitmap_32_bit_initial_bits_read_back() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::create_bitmap_32_bit_initial_bits_read_back"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // opengl.c: CreateBitmap(4, 4, 1, bpp, pixels) with every byte 0xcd; distinct pixels
            // here so rows and channels can't swap unseen.
            let px: Vec<u32> = (0..16u32)
                .map(|i| 0x0011_2233u32.wrapping_mul(i + 1))
                .collect();
            for (i, v) in px.iter().enumerate() {
                ctx.memory.write::<u32>(BITS_IN + 4 * i as u32, *v);
            }
            let hbm = CreateBitmap(ctx, 4, 4, 1, 32, BITS_IN);
            assert!(!hbm.is_null());
            let want: Vec<u32> = px.iter().map(|v| v & 0xff_ffff).collect();
            assert_eq!(read_back(ctx, hbm, 4, 4), want);
        },
    );
}

#[test]
fn create_bitmap_24_bit_rows_are_word_aligned() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::create_bitmap_24_bit_rows_are_word_aligned"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // 3x2 at 24 bits: get_bitmap_stride is ((3 * 24 + 15) >> 3) & ~1 = 10 bytes a row
            // (9 of pixels, 1 of padding).
            let rows: [[u8; 10]; 2] = [
                [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0xee],
                [0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0xee],
            ];
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                BITS_IN,
                rows.as_flattened()
            ));
            let hbm = CreateBitmap(ctx, 3, 2, 1, 24, BITS_IN);
            assert!(!hbm.is_null());
            // B, G, R in memory: 0x00RRGGBB.
            let want = [0x030201, 0x060504, 0x090807, 0x131211, 0x161514, 0x191817];
            assert_eq!(read_back(ctx, hbm, 3, 2), want);
        },
    );
}

#[test]
fn create_bitmap_1_bit_keeps_its_bits() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::create_bitmap_1_bit_keeps_its_bits"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // Issue 1483: a 1-bit bitmap's initial bits are kept (NtGdiSetBitmapBits), and
            // GetBitmapBits hands them back: 8 rows of get_bitmap_stride(8, 1) = 2 bytes.
            crate::guest::fill(&mut ctx.memory, BITS_IN, 64, 0xff);
            let hbm = CreateBitmap(ctx, 8, 8, 1, 1, BITS_IN);
            assert!(!hbm.is_null());
            crate::guest::fill(&mut ctx.memory, OUT, 32, 0);
            assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 32, OUT), 16);
            let got = crate::guest::bytes(&ctx.memory, OUT, 32).unwrap().to_vec();
            let mut want = vec![0xffu8; 16];
            want.extend([0; 16]);
            assert_eq!(got, want);
            // No bits: a zeroed bitmap.
            let hbm = CreateBitmap(ctx, 2, 2, 1, 32, 0);
            assert_eq!(read_back(ctx, hbm, 2, 2), [0; 4]);
        },
    );
}
