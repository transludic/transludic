// SPDX-License-Identifier: Apache-2.0
//! A dashed line far longer than the bitmap: how many of its dashes are kept. A straight line has no
//! corner, so its miter limit can't bring a dash into the bitmap that doesn't reach it otherwise
//! (Microsoft, SetMiterLimit: the limit is about the joins of a line).
// provenance: clean learn.microsoft.com SetMiterLimit

use super::wide_line::{Cap, Figure, Join, Linear, WidePen, widen};

/// The polygons kept of a dotted line two pixels wide, from x = -`reach` to `reach`, for a bitmap of 64 x 32.
fn kept(reach: f64, miter_limit: f64) -> usize {
    let line = Figure {
        points: vec![(-reach, 5.0), (reach, 5.0)],
        closed: false,
    };
    let pen = WidePen {
        half: 1.0,
        cap: Cap::Flat,
        join: Join::Miter,
        miter_limit,
        dashes: vec![2.0, 2.0],
        to_device: Linear {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
        },
    };
    widen(&[line], &pen, (0, 0, 64, 32)).unwrap().len()
}

#[test]
fn a_miter_limit_keeps_no_more_dashes_of_a_straight_line() {
    let usual = kept(1e5, 10.0);
    assert!((16..100).contains(&usual), "{usual} with the default limit");
    let huge = kept(1e5, 1e6);
    assert!(
        huge < 100,
        "{huge} pieces kept with a miter limit of 1e6, {usual} with 10"
    );
}
