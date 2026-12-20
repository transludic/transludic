// The ACM stream calls under the cases of deusex-web tools/wineprobe/msacm32_stream.c, each
// expected value from its output under Wine 12 (msacm32_stream.wine.txt, quoted beside each
// check). The ADPCM input is the probe's: blocks from the same LCG, so the decoded output's
// FNV-1a hash is comparable.
// provenance: clean tools/wineprobe/msacm32_stream.c (Wine 12 run outputs)

use super::*;
use crate::test_util::context;

const SRCFMT: u32 = 0x2000;
const DSTFMT: u32 = 0x2100;
const PHAS: u32 = 0x2200;
const OUT: u32 = 0x2204;
const HDR: u32 = 0x2300;
const SRC: u32 = 0x3000;
const DST: u32 = 0x6000;

fn adpcm_format(ctx: &mut Context, at: u32, ch: u16, rate: u32, align: u16) {
    const COEF: [(i16, i16); 7] = [
        (256, 0),
        (512, -256),
        (0, 0),
        (192, 64),
        (240, 0),
        (460, -208),
        (392, -232),
    ];
    let spb = align * 2 / ch - 12;
    ctx.memory[at..][..50].fill(0);
    ctx.memory.write::<u16>(at, 2);
    ctx.memory.write::<u16>(at + 2, ch);
    ctx.memory.write::<u32>(at + 4, rate);
    ctx.memory
        .write::<u32>(at + 8, rate * align as u32 / spb as u32);
    ctx.memory.write::<u16>(at + 12, align);
    ctx.memory.write::<u16>(at + 14, 4);
    ctx.memory.write::<u16>(at + 16, 32);
    ctx.memory.write::<u16>(at + 18, spb);
    ctx.memory.write::<u16>(at + 20, 7);
    for (i, (a, b)) in COEF.iter().enumerate() {
        ctx.memory.write::<i16>(at + 22 + 4 * i as u32, *a);
        ctx.memory.write::<i16>(at + 24 + 4 * i as u32, *b);
    }
}

fn pcm_format(ctx: &mut Context, at: u32, ch: u16, rate: u32, bits: u16) {
    let align = ch * bits / 8;
    ctx.memory[at..][..18].fill(0);
    ctx.memory.write::<u16>(at, 1);
    ctx.memory.write::<u16>(at + 2, ch);
    ctx.memory.write::<u32>(at + 4, rate);
    ctx.memory.write::<u32>(at + 8, rate * align as u32);
    ctx.memory.write::<u16>(at + 12, align);
    ctx.memory.write::<u16>(at + 14, bits);
}

fn open(ctx: &mut Context, flags: u32) -> (u32, u32) {
    ctx.memory.write::<u32>(PHAS, 0xdead);
    let r = acmStreamOpen(ctx, PHAS, 0, SRCFMT, DSTFMT, 0, 0, 0, flags);
    (r, ctx.memory.read::<u32>(PHAS))
}

fn size(ctx: &mut Context, has: u32, len: u32, flags: u32) -> (u32, u32) {
    ctx.memory.write::<u32>(OUT, 0x5555);
    let r = acmStreamSize(ctx, has, len, OUT, flags);
    (r, ctx.memory.read::<u32>(OUT))
}

fn header(ctx: &mut Context, src_len: u32, dst_len: u32) {
    ctx.memory[HDR..][..84].fill(0);
    ctx.memory.write::<u32>(HDR, 84);
    ctx.memory.write::<u32>(HDR + 12, SRC);
    ctx.memory.write::<u32>(HDR + 16, src_len);
    ctx.memory.write::<u32>(HDR + 28, DST);
    ctx.memory.write::<u32>(HDR + 32, dst_len);
}

fn words(ctx: &Context) -> [u32; 21] {
    ctx.memory.read::<[u32; 21]>(HDR)
}

#[test]
fn open_as_wine() {
    let mut ctx = context();
    adpcm_format(&mut ctx, SRCFMT, 1, 22050, 512);
    // "open adpcm->pcm other rate: 512 handle 00000000".
    pcm_format(&mut ctx, DSTFMT, 1, 11025, 16);
    assert_eq!(open(&mut ctx, 0), (512, 0));
    // "open query: 0 handle 0000DEAD", "open query NULL phas: 0".
    pcm_format(&mut ctx, DSTFMT, 1, 22050, 16);
    assert_eq!(open(&mut ctx, 1), (0, 0xdead));
    assert_eq!(acmStreamOpen(&mut ctx, 0, 0, SRCFMT, DSTFMT, 0, 0, 0, 1), 0);
    // "open pcm->adpcm (encode): 512 handle 00000000".
    pcm_format(&mut ctx, SRCFMT, 1, 22050, 16);
    adpcm_format(&mut ctx, DSTFMT, 1, 22050, 512);
    assert_eq!(open(&mut ctx, 0), (512, 0));
    // "open pcm->pcm same: 0 handle 1", "pcm->pcm size 0/1 1001: 0 1000".
    pcm_format(&mut ctx, DSTFMT, 1, 22050, 16);
    let (r, has) = open(&mut ctx, 0);
    assert_eq!(r, 0);
    assert_ne!(has, 0);
    assert_eq!(size(&mut ctx, has, 1001, 0), (0, 1000));
    assert_eq!(size(&mut ctx, has, 1001, 1), (0, 1000));
    assert_eq!(acmStreamClose(&mut ctx, has, 0), 0);
}

#[test]
fn sizes_as_wine() {
    let mut ctx = context();
    adpcm_format(&mut ctx, SRCFMT, 1, 22050, 512);
    pcm_format(&mut ctx, DSTFMT, 1, 22050, 16);
    let (r, has) = open(&mut ctx, 0);
    assert_eq!(r, 0);
    // "size <flags> <len>: <result> <output>".
    let lens = [0, 1, 511, 512, 513, 1024, 4048, 4047, 2024, 2023];
    let source = [
        (512, 0),
        (512, 0),
        (512, 0),
        (0, 2024),
        (0, 4048),
        (0, 4048),
        (0, 16192),
        (0, 16192),
        (0, 8096),
        (0, 8096),
    ];
    let dest = [
        (512, 0),
        (512, 0),
        (512, 0),
        (512, 0),
        (512, 0),
        (512, 0),
        (0, 1024),
        (0, 512),
        (0, 512),
        (512, 0),
    ];
    for (i, &len) in lens.iter().enumerate() {
        assert_eq!(size(&mut ctx, has, len, 0), source[i], "source {len}");
        assert_eq!(size(&mut ctx, has, len, 1), dest[i], "destination {len}");
        assert_eq!(size(&mut ctx, has, len, 2), (10, 0), "mode 2 {len}");
        assert_eq!(
            size(&mut ctx, has, len, 0x10),
            (10, 0x5555),
            "flag 0x10 {len}"
        );
    }
    assert_eq!(acmStreamClose(&mut ctx, has, 0), 0);
    assert_eq!(acmStreamClose(&mut ctx, has, 0), 5);
    assert_eq!(size(&mut ctx, has, 512, 0).0, 5);
}

#[test]
fn headers_as_wine() {
    let mut ctx = context();
    adpcm_format(&mut ctx, SRCFMT, 1, 22050, 512);
    pcm_format(&mut ctx, DSTFMT, 1, 22050, 16);
    let (_, has) = open(&mut ctx, 0);
    header(&mut ctx, 512, 4048);
    // "convert unprepared: 514", "unprepare unprepared: 514", "prepare flag 1: 10",
    // "prepare small cbStruct: 11", "prepare NULL: 11", "prepare src 511: 512",
    // "prepare src 0: 11".
    assert_eq!(acmStreamConvert(&mut ctx, has, HDR, 0), 514);
    assert_eq!(acmStreamUnprepareHeader(&mut ctx, has, HDR, 0), 514);
    assert_eq!(acmStreamPrepareHeader(&mut ctx, has, HDR, 1), 10);
    ctx.memory.write::<u32>(HDR, 83);
    assert_eq!(acmStreamPrepareHeader(&mut ctx, has, HDR, 0), 11);
    ctx.memory.write::<u32>(HDR, 84);
    assert_eq!(acmStreamPrepareHeader(&mut ctx, has, 0, 0), 11);
    ctx.memory.write::<u32>(HDR + 16, 511);
    assert_eq!(acmStreamPrepareHeader(&mut ctx, has, HDR, 0), 512);
    ctx.memory.write::<u32>(HDR + 16, 0);
    assert_eq!(acmStreamPrepareHeader(&mut ctx, has, HDR, 0), 11);
    // "hdr after failed prepare: 54 0 0 274036 0 0 0 276036 fd0 0 ...": untouched.
    assert_eq!(
        words(&ctx),
        [
            84, 0, 0, SRC, 0, 0, 0, DST, 4048, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]
    );
    // "prepare: 0", "hdr prepared: 54 30000 1111 <src> 200 0 2222 <dst> fd0 0 3333 0 0 0 0 30000
    // 0 <src> 200 <dst> fd0".
    ctx.memory.write::<u32>(HDR + 16, 512);
    ctx.memory.write::<u32>(HDR + 8, 0x1111);
    ctx.memory.write::<u32>(HDR + 24, 0x2222);
    ctx.memory.write::<u32>(HDR + 40, 0x3333);
    ctx.memory.write::<u32>(HDR + 4, 0x10000 | 0x100000);
    assert_eq!(acmStreamPrepareHeader(&mut ctx, has, HDR, 0), 0);
    let prepared = [
        84, 0x30000, 0x1111, SRC, 512, 0, 0x2222, DST, 4048, 0, 0x3333, 0, 0, 0, 0, 0x30000, 0,
        SRC, 512, DST, 4048,
    ];
    assert_eq!(words(&ctx), prepared);
    // "prepare again: 0 status 30000".
    assert_eq!(acmStreamPrepareHeader(&mut ctx, has, HDR, 0), 0);
    assert_eq!(ctx.memory.read::<u32>(HDR + 4), 0x30000);
    // "convert moved src: 11", "convert longer src: 11", "convert shorter src: 0 used 0 0",
    // "convert small dst: 0 status 30000 used 0 0".
    ctx.memory.write::<u32>(HDR + 12, SRC + 4);
    assert_eq!(acmStreamConvert(&mut ctx, has, HDR, 0), 11);
    ctx.memory.write::<u32>(HDR + 12, SRC);
    ctx.memory.write::<u32>(HDR + 16, 1024);
    assert_eq!(acmStreamConvert(&mut ctx, has, HDR, 0), 11);
    ctx.memory.write::<u32>(HDR + 16, 256);
    assert_eq!(acmStreamConvert(&mut ctx, has, HDR, 0), 0);
    assert_eq!(
        (
            ctx.memory.read::<u32>(HDR + 20),
            ctx.memory.read::<u32>(HDR + 36)
        ),
        (0, 0)
    );
    ctx.memory.write::<u32>(HDR + 16, 512);
    ctx.memory.write::<u32>(HDR + 32, 100);
    assert_eq!(acmStreamConvert(&mut ctx, has, HDR, 0), 0);
    assert_eq!(ctx.memory.read::<u32>(HDR + 4), 0x30000);
    assert_eq!(
        (
            ctx.memory.read::<u32>(HDR + 20),
            ctx.memory.read::<u32>(HDR + 36)
        ),
        (0, 0)
    );
    // "unprepare flag 1: 0 status 10000", "hdr unprepared: ... 3333 1 0 0 0 30000 ...",
    // "unprepare again: 514", "close: 0".
    ctx.memory.write::<u32>(HDR + 32, 4048);
    assert_eq!(acmStreamUnprepareHeader(&mut ctx, has, HDR, 1), 0);
    let mut unprepared = prepared;
    unprepared[1] = 0x10000;
    unprepared[11] = 1;
    assert_eq!(words(&ctx), unprepared);
    assert_eq!(acmStreamUnprepareHeader(&mut ctx, has, HDR, 0), 514);
    assert_eq!(acmStreamClose(&mut ctx, has, 0), 0);
}

struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> u8 {
        self.0 = self.0.wrapping_mul(1103515245).wrapping_add(12345);
        (self.0 >> 16) as u8
    }
}

/// The probe's make_adpcm.
fn make_adpcm(seed: u32, blocks: usize, align: usize, ch: usize, badblock: i32) -> Vec<u8> {
    let mut lcg = Lcg(seed);
    let mut p = vec![0u8; blocks * align];
    for b in 0..blocks {
        let q = &mut p[b * align..][..align];
        for x in q.iter_mut() {
            *x = lcg.next();
        }
        for c in 0..ch {
            q[c] = ((b + c) % 7) as u8;
        }
        if b as i32 == badblock {
            q[0] = 7;
        }
        for c in 0..ch {
            q[ch + 2 * c] = 16 + (lcg.next() & 0x7f);
            q[ch + 2 * c + 1] = 0;
        }
    }
    p
}

fn fnv(p: &[u8]) -> u32 {
    p.iter()
        .fold(2166136261u32, |h, &b| (h ^ b as u32).wrapping_mul(16777619))
}

/// The probe's decode(): (size of the source, srcused, dstused, hash, first 12 bytes).
fn decode(
    ch: u16,
    align: u16,
    bits: u16,
    blocks: usize,
    badblock: i32,
    dstlen: u32,
) -> (u32, u32, u32, u32, Vec<u8>) {
    let mut ctx = crate::test_util::context_with(0x40000);
    adpcm_format(&mut ctx, SRCFMT, ch, 22050, align);
    pcm_format(&mut ctx, DSTFMT, ch, 22050, bits);
    let (r, has) = open(&mut ctx, 0);
    assert_eq!(r, 0);
    let (r, sized) = size(&mut ctx, has, blocks as u32 * align as u32, 0);
    assert_eq!(r, 0);
    let seed = (1234 + ch as i32 * 7 + bits as i32 + badblock * 3) as u32;
    let data = make_adpcm(seed, blocks, align as usize, ch as usize, badblock);
    ctx.memory[SRC..][..data.len()].copy_from_slice(&data);
    ctx.memory[DST..][..0x20000].fill(0xcc);
    header(&mut ctx, data.len() as u32 + 5, dstlen);
    assert_eq!(acmStreamPrepareHeader(&mut ctx, has, HDR, 0), 0);
    assert_eq!(acmStreamConvert(&mut ctx, has, HDR, 4 | 0x10), 0);
    assert_eq!(ctx.memory.read::<u32>(HDR + 4), 0x30000);
    let (used_src, used_dst) = (
        ctx.memory.read::<u32>(HDR + 20),
        ctx.memory.read::<u32>(HDR + 36),
    );
    let written = ctx.memory[DST..][..used_dst as usize].to_vec();
    assert_eq!(acmStreamUnprepareHeader(&mut ctx, has, HDR, 0), 0);
    assert_eq!(ctx.memory.read::<u32>(HDR + 4), 0x10000);
    assert_eq!(acmStreamClose(&mut ctx, has, 0), 0);
    (
        sized,
        used_src,
        used_dst,
        fnv(&written),
        written[..12].to_vec(),
    )
}

/// "<tag> size src N: 0 S", "<tag> convert: 0 status 30000 srcused U dstused D hash H first ...".
#[test]
fn adpcm_decoding_as_wine() {
    let h = |s: &str| -> Vec<u8> {
        s.split(' ')
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    };
    let cases: &[(
        &str,
        u16,
        u16,
        u16,
        usize,
        i32,
        u32,
        (u32, u32, u32, u32, &str),
    )] = &[
        (
            "mono16",
            1,
            512,
            16,
            3,
            -1,
            65536,
            (
                6072,
                1536,
                6072,
                0x51399404,
                "76 e2 37 b2 d5 b1 d5 b1 11 b3 11 b3",
            ),
        ),
        (
            "mono8",
            1,
            512,
            8,
            2,
            -1,
            65536,
            (
                2024,
                1024,
                2024,
                0xd7d07321,
                "b7 28 28 28 28 28 28 27 28 27 27 27",
            ),
        ),
        (
            "stereo16",
            2,
            1024,
            16,
            2,
            -1,
            65536,
            (
                8096,
                2048,
                8096,
                0x15d891d4,
                "d4 d1 31 76 57 01 16 98 57 01 00 80",
            ),
        ),
        (
            "stereo8",
            2,
            1024,
            8,
            2,
            -1,
            65536,
            (
                4048,
                2048,
                4048,
                0x5f0db360,
                "b7 04 92 35 92 66 93 98 95 ca 91 fa",
            ),
        ),
        (
            "mono16 dst 1.5 blocks",
            1,
            512,
            16,
            3,
            -1,
            3036,
            (
                6072,
                512,
                2024,
                0x4372f39f,
                "76 e2 37 b2 d5 b1 d5 b1 11 b3 11 b3",
            ),
        ),
        (
            "mono16 256",
            1,
            256,
            16,
            4,
            -1,
            65536,
            (
                4000,
                1024,
                4000,
                0x8194963b,
                "76 e2 37 b2 da b1 da b1 02 b3 02 b3",
            ),
        ),
    ];
    for &(tag, ch, align, bits, blocks, bad, dstlen, (sized, us, ud, hash, first)) in cases {
        let got = decode(ch, align, bits, blocks, bad, dstlen);
        assert_eq!(got, (sized, us, ud, hash, h(first)), "{tag}");
    }
}

/// A block whose predictor is past the table stops the conversion; Wine reports an output
/// length that counts the stopped blocks without their two header samples: "mono16 bad
/// convert: ... srcused 1536 dstused 2032 hash 101fb6a5" (one 2024-byte block written),
/// "stereo16 bad convert: ... srcused 3072 dstused 8104 hash 5ae66620".
#[test]
fn adpcm_bad_block_as_wine() {
    let mut ctx = crate::test_util::context_with(0x40000);
    for (ch, align, blocks, bad, used_dst, written, hash, first) in [
        (
            1u16,
            512u16,
            3usize,
            1i32,
            2032u32,
            2024usize,
            0x101fb6a5u32,
            "a0 21 5e 7a 82 7a c2 7a d5 7a 91 7a",
        ),
        (
            2,
            1024,
            3,
            2,
            8104,
            8096,
            0x5ae66620,
            "6c 9d 95 66 37 ce e1 97 c1 cb 00 80",
        ),
    ] {
        adpcm_format(&mut ctx, SRCFMT, ch, 22050, align);
        pcm_format(&mut ctx, DSTFMT, ch, 22050, 16);
        let (_, has) = open(&mut ctx, 0);
        let seed = (1234 + ch as i32 * 7 + 16 + bad * 3) as u32;
        let data = make_adpcm(seed, blocks, align as usize, ch as usize, bad);
        ctx.memory[SRC..][..data.len()].copy_from_slice(&data);
        ctx.memory[DST..][..0x20000].fill(0xcc);
        header(&mut ctx, data.len() as u32 + 5, 65536);
        assert_eq!(acmStreamPrepareHeader(&mut ctx, has, HDR, 0), 0);
        assert_eq!(acmStreamConvert(&mut ctx, has, HDR, 0x14), 0);
        assert_eq!(ctx.memory.read::<u32>(HDR + 20), data.len() as u32);
        assert_eq!(ctx.memory.read::<u32>(HDR + 36), used_dst);
        // Wine's hash covers dstused bytes: the decoded block(s) and 0xcc past them.
        let bytes = ctx.memory[DST..][..used_dst as usize].to_vec();
        assert_eq!(fnv(&bytes), hash);
        assert_eq!(ctx.memory.read::<u8>(DST + written as u32), 0xcc);
        let want: Vec<u8> = first
            .split(' ')
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect();
        assert_eq!(&bytes[..12], &want[..]);
        assert_eq!(acmStreamClose(&mut ctx, has, 0), 0);
    }
}
