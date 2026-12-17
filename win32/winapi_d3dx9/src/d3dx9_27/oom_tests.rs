//! Guest-chosen sizes far past what the guest could allocate (issue 498): each call fails with
//! Wine's error, before a host buffer of that size is asked for, and nothing panics.

use super::image;
use super::pixel::E_OUTOFMEMORY;
use super::preshader::parse_ctab_constants;
use crate::test_util::in_own_process;

/// D3DXCreateBuffer of a size the heap can't hold: E_OUTOFMEMORY (Wine: calloc fails in
/// d3dx9_buffer_init), not a host vector of that size.
#[test]
fn create_buffer_huge() {
    in_own_process(concat!(module_path!(), "::create_buffer_huge"), || {
        let mut ctx = super::image_tests::big_context();
        assert_eq!(
            super::texture::D3DXCreateBuffer(&mut ctx, 0xffff_fff0, 0x1000),
            E_OUTOFMEMORY
        );
    });
}

/// A TGA header and `body`: RLE truecolor (type 10), 32 bpp, `w` x `h`.
fn tga_rle(w: u16, h: u16, body: &[u8]) -> Vec<u8> {
    let mut v = vec![0u8, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend([32, 8]);
    v.extend(body);
    v
}

/// A tiny RLE TGA claiming 65535 x 65535 at 32 bpp: past a 32-bit malloc, E_OUTOFMEMORY as
/// Wine's malloc(slice_pitch); a smaller image its packets can't cover is D3DXERR_INVALIDDATA
/// (Wine's row decode runs out of data) without the image buffer.
#[test]
fn tga_rle_huge() {
    let one_run = [0xff, 1, 2, 3, 4]; // 128 pixels of one colour
    assert_eq!(
        image::init(&tga_rle(65535, 65535, &one_run), 0, false).err(),
        Some(E_OUTOFMEMORY)
    );
    assert_eq!(
        image::init(&tga_rle(16384, 16384, &one_run), 0, false).err(),
        Some(image::D3DXERR_INVALIDDATA)
    );
}

/// A BI_RLE8 BMP of `w` x `h` with a full palette and an end-of-bitmap escape.
fn bmp_rle8(w: u32, h: u32) -> Vec<u8> {
    let off: u32 = 14 + 40 + 1024;
    let mut v = b"BM".to_vec();
    v.extend(off.wrapping_add(2).to_le_bytes());
    v.extend([0u8; 4]);
    v.extend(off.to_le_bytes());
    v.extend(40u32.to_le_bytes());
    v.extend(w.to_le_bytes());
    v.extend(h.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    v.extend(8u16.to_le_bytes());
    v.extend(1u32.to_le_bytes()); // BI_RLE8
    v.extend([0u8; 20]);
    v.extend([0u8; 1024]);
    v.extend([0, 1]);
    v
}

/// RLE8 sizes Wine's UIntMult rejects (E_FAIL) or its malloc can't hold (E_OUTOFMEMORY): no
/// w x h host vector either way.
#[test]
fn bmp_rle_huge() {
    // Wine: bmpdecode.c UIntMult(width, 4) / UIntMult(bytesperrow, height) fail -> E_FAIL;
    // malloc(datasize) of 3.2 GB in a 32-bit process -> E_OUTOFMEMORY.
    assert_eq!(
        image::init(&bmp_rle8(0x4000_0001, 2), 0, false).err(),
        Some(image::E_FAIL)
    );
    assert_eq!(
        image::init(&bmp_rle8(0x7000, 0x7000), 0, false).err(),
        Some(E_OUTOFMEMORY)
    );
}

/// A CTAB whose struct type lists itself as its member: D3DXERR_INVALIDDATA (None) after the
/// walk's budget, not a recursion that overflows the host stack.
#[test]
fn ctab_self_referential_struct() {
    let mut c = vec![0u8; 72];
    let put32 = |c: &mut Vec<u8>, at: usize, v: u32| {
        c.splice(at..at.wrapping_add(4), v.to_le_bytes());
    };
    let put16 = |c: &mut Vec<u8>, at: usize, v: u16| {
        c.splice(at..at.wrapping_add(2), v.to_le_bytes());
    };
    put32(&mut c, 0, 28); // header size
    put32(&mut c, 12, 1); // one constant
    put32(&mut c, 16, 28); // its info
    put32(&mut c, 40, 48); // the constant's type
    put16(&mut c, 48, 5); // PC_STRUCT
    put16(&mut c, 56, 1); // one element
    put16(&mut c, 58, 1); // one member
    put32(&mut c, 60, 64); // member info
    put32(&mut c, 68, 48); // the member's type: the struct itself
    assert!(parse_ctab_constants(&c).is_none());
}

/// A PNG whose IHDR is wider than libpng's PNG_USER_WIDTH_MAX (1,000,000): Wine's libpng refuses
/// it in png_check_IHDR, so windowscodecs answers WINCODEC_ERR_UNKNOWNIMAGEFORMAT, before any row
/// buffer of that width exists (the png crate would size its scratch row from it).
#[test]
fn png_too_wide() {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(0x1c00_0000u32.to_be_bytes());
    ihdr.extend(1u32.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]); // 8-bit RGBA, no interlace
    v.extend(13u32.to_be_bytes());
    v.extend(b"IHDR");
    v.extend(&ihdr);
    v.extend([0u8; 4]); // CRC (not checked: png_decode ignores checksums, as before)
    v.extend(0u32.to_be_bytes());
    v.extend(b"IEND");
    v.extend([0u8; 4]);
    assert_eq!(
        image::init(&v, 0, false).err(),
        Some(image::WINCODEC_ERR_UNKNOWNIMAGEFORMAT)
    );
}
