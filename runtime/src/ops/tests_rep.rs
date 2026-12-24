//! `rep movs` and `rep stos` in the runtime (`Context::rep_movs32`, `rep_stos32`): whichever
//! way they do it, one bulk copy or fill or the element loop, memory and the registers end as
//! the Intel SDM's loop leaves them (vol. 2B REP, MOVS, STOS): element by element, up or down
//! with DF, so that an overlapping copy smears or moves as the direction and the distance say.

use crate::test_context as context;
use crate::{Context, Flags};

/// Where the ranges are in the 64 KB: far from the null page and from the end, for every count
/// and distance below.
const AT: u32 = 0x8000;
const AREA: usize = 0x1_0000;

fn bytes(ctx: &Context) -> Vec<u8> {
    ctx.memory.bytes[..AREA].to_vec()
}

/// The SDM's loop on `m`: `count` elements of `size` bytes from `si` to `di` (`from`: a fill
/// with its bytes instead), stepping down with `down`.
fn model(m: &mut [u8], size: u32, count: u32, si: u32, di: u32, down: bool, from: Option<u32>) {
    let step = if down { size.wrapping_neg() } else { size };
    for k in 0..count {
        let (s, d) = (
            si.wrapping_add(k.wrapping_mul(step)) as usize,
            di.wrapping_add(k.wrapping_mul(step)) as usize,
        );
        // Each element is read whole before it is written.
        let size = size as usize;
        let v = match from {
            Some(v) => v.to_le_bytes()[..size].to_vec(),
            None => m[s..s + size].to_vec(),
        };
        m[d..d + size].copy_from_slice(&v);
    }
}

fn pattern(ctx: &mut Context) {
    for a in 0..AREA {
        ctx.memory.bytes[a] = (a as u32).wrapping_mul(2654435761).to_le_bytes()[3];
    }
}

/// Every element size, both directions, counts on both sides of what an in-line loop or a
/// short path might take, and destinations from well below the source to well above it, the
/// overlapping ones by less than an element, by one and by several.
#[test]
fn rep_movs_as_the_element_loop() {
    const COUNTS: [u32; 12] = [0, 1, 2, 3, 4, 7, 8, 16, 17, 33, 64, 257];
    const APART: [i32; 17] = [
        -0x2000, -260, -64, -9, -4, -3, -2, -1, 0, 1, 2, 3, 4, 9, 64, 260, 0x2000,
    ];
    let mut ctx = context();
    for size in [1, 2, 4] {
        for down in [false, true] {
            for count in COUNTS {
                for apart in APART {
                    pattern(&mut ctx);
                    ctx.cpu.flags.set(Flags::DF, down);
                    let (si, di) = (AT, AT.wrapping_add_signed(apart));
                    let r = &mut ctx.cpu.regs;
                    (r.esi, r.edi, r.ecx) = (si, di, count);
                    let mut want = bytes(&ctx);
                    model(&mut want, size, count, si, di, down, None);
                    ctx.rep_movs32(size, ctx.cpu.regs.ds);
                    let what = format!("size {size} down {down} count {count} apart {apart}");
                    assert!(bytes(&ctx) == want, "{what}: memory");
                    let end = if down {
                        (count * size).wrapping_neg()
                    } else {
                        count * size
                    };
                    let r = &ctx.cpu.regs;
                    assert_eq!(
                        (r.esi, r.edi, r.ecx),
                        (si.wrapping_add(end), di.wrapping_add(end), 0),
                        "{what}"
                    );
                }
            }
        }
    }
    ctx.cpu.flags.remove(Flags::DF);
}

#[test]
fn rep_stos_as_the_element_loop() {
    let mut ctx = context();
    for size in [1, 2, 4] {
        for down in [false, true] {
            for count in [0, 1, 2, 3, 5, 16, 17, 33, 257] {
                pattern(&mut ctx);
                ctx.cpu.flags.set(Flags::DF, down);
                let r = &mut ctx.cpu.regs;
                (r.edi, r.ecx, r.eax, r.esi) = (AT + 1, count, 0xa1b2_c3d4, 0x1234);
                let mut want = bytes(&ctx);
                model(&mut want, size, count, 0, AT + 1, down, Some(0xa1b2_c3d4));
                ctx.rep_stos32(size);
                let what = format!("size {size} down {down} count {count}");
                assert!(bytes(&ctx) == want, "{what}: memory");
                let end = if down {
                    (count * size).wrapping_neg()
                } else {
                    count * size
                };
                let r = &ctx.cpu.regs;
                assert_eq!(
                    (r.esi, r.edi, r.ecx),
                    (0x1234, (AT + 1).wrapping_add(end), 0),
                    "{what}"
                );
            }
        }
    }
    ctx.cpu.flags.remove(Flags::DF);
}

/// Going down from just above the null page, or with the last element at the top of memory,
/// is the element loop's to do (or to refuse): the bulk paths take neither. Ranges that end
/// exactly at the page and at the top are copied whole.
#[test]
fn rep_down_at_the_edges() {
    let mut ctx = context();
    for size in [1u32, 2, 4] {
        pattern(&mut ctx);
        ctx.cpu.flags.insert(Flags::DF);
        // The lowest element at 0x1000 exactly, the highest ending at the top.
        let count = 8;
        let low = 0x1000 + (count - 1) * size;
        let top = AREA as u32 - size;
        let r = &mut ctx.cpu.regs;
        (r.esi, r.edi, r.ecx) = (top, low, count);
        let mut want = bytes(&ctx);
        model(&mut want, size, count, top, low, true, None);
        ctx.rep_movs32(size, ctx.cpu.regs.ds);
        assert!(bytes(&ctx) == want, "size {size}: memory");
        let r = &ctx.cpu.regs;
        assert_eq!(
            (r.esi, r.edi, r.ecx),
            (top - count * size, low - count * size, 0),
            "size {size}"
        );
    }
    ctx.cpu.flags.remove(Flags::DF);
}
