//! A brush or pen made from a bitmap copies its pixels (brush.c copy_bitmap), also when another
//! thread deletes the bitmap meanwhile.

use crate::gdi32::{self, HGDIOBJ};
use crate::test_util::{context_of, guest_thread, in_own_process_with_env};
use runtime::Context;

const BITS: u32 = 0x20_0000;
const LOGBRUSH: u32 = 0x20_1000;
const BS_PATTERN: u32 = 3;
const PS_GEOMETRIC: u32 = 0x1_0000;
const SIZE: u32 = 8 * 8 * 4;

/// The rows of the pattern copied into the brush or pen that `make` makes.
type Make = fn(&mut Context, HGDIOBJ) -> Vec<u8>;

fn pattern_brush(ctx: &mut Context, bitmap: HGDIOBJ) -> Vec<u8> {
    let brush = gdi32::CreatePatternBrush(ctx, bitmap);
    gdi32::brush_pattern(brush).unwrap().rows().to_vec()
}

fn brush_indirect(ctx: &mut Context, bitmap: HGDIOBJ) -> Vec<u8> {
    ctx.memory
        .write::<[u32; 3]>(LOGBRUSH, [BS_PATTERN, 0, bitmap.to_raw()]);
    let brush = gdi32::CreateBrushIndirect(ctx, LOGBRUSH);
    gdi32::brush_pattern(brush).unwrap().rows().to_vec()
}

fn pen(ctx: &mut Context, bitmap: HGDIOBJ) -> Vec<u8> {
    ctx.memory
        .write::<[u32; 3]>(LOGBRUSH, [BS_PATTERN, 0, bitmap.to_raw()]);
    let pen = gdi32::ExtCreatePen(ctx, PS_GEOMETRIC, 4, LOGBRUSH, 0, 0);
    super::ext_pen::pen_pattern(pen).unwrap().rows().to_vec()
}

#[test]
fn a_pattern_keeps_a_bitmap_deleted_by_another_thread() {
    let test = concat!(
        module_path!(),
        "::a_pattern_keeps_a_bitmap_deleted_by_another_thread"
    );
    in_own_process_with_env(test, &[("THESEUS_THREADS", "parallel")], || {
        assert!(crate::gil::parallel());
        let mut ctx = context_of(4 << 20);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
        crate::gil::first_thread();
        let bits: [u8; SIZE as usize] = std::array::from_fn(|i| i as u8);
        ctx.memory.write(BITS, bits);
        let makes: [(&str, Make); 3] = [
            ("CreatePatternBrush", pattern_brush),
            ("CreateBrushIndirect", brush_indirect),
            ("ExtCreatePen", pen),
        ];
        for (name, make) in makes {
            let bitmap = gdi32::CreateBitmap(&mut ctx, 8, 8, 1, 32, BITS);
            assert!(!bitmap.is_null());
            let mut other = context_of(0x1000);
            other.memory = ctx.memory.unsafe_clone();
            other.thread_id = 2;
            *super::brush::TEST_PATTERN_BITMAP.lock().unwrap() = Some(Box::new(move || {
                guest_thread(move || {
                    assert!(gdi32::DeleteObject(&mut other, bitmap));
                    // A new block where the bitmap's pixels were, if they are free.
                    let heap = &crate::kernel32::lock().process_heap;
                    let block = heap.alloc(&mut other.memory, SIZE);
                    other.memory[block..][..SIZE as usize].fill(0xee);
                })
                .join()
                .unwrap();
            }));
            assert_eq!(make(&mut ctx, bitmap), bits, "{name}");
            let gdi = gdi32::lock();
            assert!(gdi.objects.get(bitmap).is_none(), "{name}: deleted");
            assert!(gdi.pinned_pixels.is_empty(), "{name}");
            assert!(gdi.retired_pixels.is_empty(), "{name}: freed");
        }
    });
}
