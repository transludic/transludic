//! A DDS header's mip count beyond the levels its size has (issue 1214). Microsoft's d3dx9_27
//! takes a 4x4 X8R8G8B8 file declaring 4, 10 or 40 levels when the file holds them (levels
//! past 1x1x1 are 4 bytes each), refuses one too short for its levels, and refuses 0xffffffff
//! levels, without counting them one by one (the tests count the loop's turns). Expected values: the native DLL's answers in
//! tools/wineprobe/d3dx9_dds_mips.ms-d3dx9_27.txt (probe d3dx9_dds_mips.c); the volume and cube
//! files follow from the same sizes (no recording).

use super::image;

const INVALIDDATA: u32 = image::D3DXERR_INVALIDDATA;
const DDSD_DEPTH: u32 = 0x80_0000;
const CAPS2_VOLUME: u32 = 0x20_0000;
const CAPS2_CUBE: u32 = 0x200 | 0xfc00;

/// The probe's header: 4x4 X8R8G8B8, `mips` levels, `size` bytes in all.
fn dds(mips: u32, size: usize) -> Vec<u8> {
    let mut d = vec![0u32; 32];
    d[0] = u32::from_le_bytes(*b"DDS ");
    d[1] = 124;
    d[2] = 0x1 | 0x2 | 0x4 | 0x1000 | 0x20000;
    d[3] = 4;
    d[4] = 4;
    d[7] = mips;
    d[19] = 32;
    d[20] = 0x40;
    d[22] = 32;
    d[23] = 0xff0000;
    d[24] = 0xff00;
    d[25] = 0xff;
    d[27] = 0x1000 | 0x40_0000 | 0x8;
    let mut v: Vec<u8> = d.iter().flat_map(|w| w.to_le_bytes()).collect();
    v.resize(size, 0);
    v
}

fn set(v: &mut [u8], dword: usize, val: u32) {
    v[dword * 4..dword * 4 + 4].copy_from_slice(&val.to_le_bytes());
}

fn volume(mips: u32, size: usize) -> Vec<u8> {
    let mut v = dds(mips, size);
    set(&mut v, 2, 0x1 | 0x2 | 0x4 | 0x1000 | 0x20000 | DDSD_DEPTH);
    set(&mut v, 6, 4);
    set(&mut v, 28, CAPS2_VOLUME);
    v
}

fn cube(mips: u32, size: usize) -> Vec<u8> {
    let mut v = dds(mips, size);
    set(&mut v, 28, CAPS2_CUBE);
    v
}

/// What D3DXGetImageInfoFromFileInMemory (init with info_only) and the pixel load answer.
fn check(v: &[u8], want_mips: Option<u32>, what: &str) {
    image::LEVEL_STEPS.with(|c| c.set(0));
    for info_only in [true, false] {
        match (image::init(v, 0, info_only), want_mips) {
            (Ok(img), Some(m)) => assert_eq!(img.info().unwrap()[3], m, "{what}"),
            (Err(e), None) => assert_eq!(e, INVALIDDATA, "{what}"),
            (r, w) => panic!("{what}: {:?} where {w:?} was wanted", r.err()),
        }
    }
    // The level sums stop at 1x1x1: a 4x4x4 volume has 3 levels before it, 6 faces of them, and
    // each of the two loads sums a few times, whatever count the header declares.
    let steps = image::LEVEL_STEPS.with(|c| c.get());
    assert!(steps <= 400, "{what}: {steps} level steps");
}

/// The probe's cases: 3 levels are 84 bytes; each further level is 4 more.
#[test]
fn dds_texture_mip_counts() {
    check(&dds(3, 128 + 84), Some(3), "m3");
    check(&dds(4, 128 + 84), None, "m4short");
    check(&dds(4, 128 + 88), Some(4), "m4full");
    check(&dds(10, 128 + 84), None, "m10short");
    check(&dds(10, 128 + 84 + 28), Some(10), "m10full");
    check(&dds(10, 4096), Some(10), "m10long");
    check(&dds(40, 4096), Some(40), "m40long");
    check(&dds(u32::MAX, 4096), None, "mfffffffflong");
    // Arithmetic from the same sizes: 40 levels are 84 + 37 * 4 bytes, to the byte.
    check(&dds(40, 128 + 84 + 37 * 4), Some(40), "m40exact");
    check(&dds(40, 128 + 84 + 37 * 4 - 1), None, "m40one short");
}

/// Volume and cube files count levels past 1x1x1 the same way: no loop over the declared count.
#[test]
fn dds_volume_and_cube_mip_counts() {
    // 4x4x4: 256 + 32 + 4 bytes, then 4 for each level past 1x1x1.
    check(&volume(3, 128 + 292), Some(3), "vol3");
    check(&volume(5, 128 + 292), None, "vol5short");
    check(&volume(5, 128 + 300), Some(5), "vol5full");
    check(&volume(40, 128 + 292 + 37 * 4), Some(40), "vol40");
    check(&volume(u32::MAX, 4096), None, "volfffffff");
    // Six faces of 84 + 4 bytes each for 4 levels.
    check(&cube(4, 128 + 6 * 88), Some(4), "cube4");
    check(&cube(4, 128 + 6 * 88 - 1), None, "cube4short");
    check(&cube(40, 128 + 6 * (84 + 37 * 4)), Some(40), "cube40");
    check(&cube(u32::MAX, 4096), None, "cubefffffff");
}
