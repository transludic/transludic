//! SubtractRect (A2-22).

use crate::{
    Ptr, RECT,
    test_util::{context_of, in_own_process},
    user32::SubtractRect,
};

#[test]
fn subtract_rect_cases() {
    in_own_process(concat!(module_path!(), "::subtract_rect_cases"), || {
        let mut ctx = context_of(0x10_0000);
        let ctx = &mut ctx;
        let (a1, a2, ad) = (0x1000u32, 0x1020u32, 0x1040u32);
        let r = |l, t, ri, b| RECT {
            left: l,
            top: t,
            right: ri,
            bottom: b,
        };

        // Disjoint: dst = src1, returns true.
        Ptr::new(a1).write(&mut ctx.memory, r(50, 50, 150, 100));
        Ptr::new(a2).write(&mut ctx.memory, r(250, 200, 1500, 1000));
        assert!(SubtractRect(ctx, Ptr::new(ad), Ptr::new(a1), Ptr::new(a2)));
        assert_eq!(
            Ptr::<RECT>::new(ad).read(&ctx.memory).unwrap(),
            r(50, 50, 150, 100)
        );

        // Partial overlap spanning full height (aliasing dst == src2).
        Ptr::new(a1).write(&mut ctx.memory, r(2431, 626, 3427, 1608));
        Ptr::new(a2).write(&mut ctx.memory, r(2499, 626, 3427, 1608));
        assert!(SubtractRect(ctx, Ptr::new(a2), Ptr::new(a1), Ptr::new(a2)));
        assert_eq!(
            Ptr::<RECT>::new(a2).read(&ctx.memory).unwrap(),
            r(2431, 626, 2499, 1608)
        );

        // Partial overlap spanning full width (top edge removed).
        Ptr::new(a1).write(&mut ctx.memory, r(10, 20, 100, 200));
        Ptr::new(a2).write(&mut ctx.memory, r(0, 10, 120, 50));
        assert!(SubtractRect(ctx, Ptr::new(ad), Ptr::new(a1), Ptr::new(a2)));
        assert_eq!(
            Ptr::<RECT>::new(ad).read(&ctx.memory).unwrap(),
            r(10, 50, 100, 200)
        );

        // Corner-only overlap: result stays src1.
        Ptr::new(a1).write(&mut ctx.memory, r(10, 10, 100, 100));
        Ptr::new(a2).write(&mut ctx.memory, r(50, 50, 150, 150));
        assert!(SubtractRect(ctx, Ptr::new(ad), Ptr::new(a1), Ptr::new(a2)));
        assert_eq!(
            Ptr::<RECT>::new(ad).read(&ctx.memory).unwrap(),
            r(10, 10, 100, 100)
        );

        // Complete overlap: dst emptied, returns false.
        Ptr::new(a1).write(&mut ctx.memory, r(250, 250, 400, 500));
        Ptr::new(a2).write(&mut ctx.memory, r(50, 50, 1500, 1000));
        assert!(!SubtractRect(ctx, Ptr::new(a2), Ptr::new(a1), Ptr::new(a2)));
        assert_eq!(
            Ptr::<RECT>::new(a2).read(&ctx.memory).unwrap(),
            RECT::default()
        );

        // Null dst returns false.
        assert!(!SubtractRect(ctx, Ptr::new(0), Ptr::new(a1), Ptr::new(a2)));
    });
}
