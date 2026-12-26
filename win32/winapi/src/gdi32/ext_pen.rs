// SPDX-License-Identifier: Apache-2.0
//! ExtCreatePen, and the pattern of a pen made with a BS_PATTERN(8X8) or BS_DIBPATTERN(PT) brush:
//! copied when the pen is made, so the program may delete the bitmap or free the DIB.
// provenance-default: clean learn.microsoft.com ExtCreatePen, LOGBRUSH; Wine dlls/gdi32/tests/pen.c test_brush_pens

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use runtime::Context;

use super::{HGDIOBJ, HPEN, Object, pattern::Pattern};

const BS_PATTERN: u32 = 3;
const BS_DIBPATTERN: u32 = 5;
const BS_DIBPATTERNPT: u32 = 6;
const BS_PATTERN8X8: u32 = 7;
/// sizeof(LOGBRUSH): lbStyle, lbColor, lbHatch.
const LOGBRUSH_SIZE: usize = 12;

static PATTERNS: Mutex<BTreeMap<u32, Arc<Pattern>>> = Mutex::new(BTreeMap::new());

fn patterns() -> MutexGuard<'static, BTreeMap<u32, Arc<Pattern>>> {
    PATTERNS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The pattern pen `h` draws with, if its brush has one.
pub(crate) fn pen_pattern(h: HGDIOBJ) -> Option<Arc<Pattern>> {
    patterns().get(&h.to_raw()).cloned()
}

/// Forgets a deleted object's pattern (DeleteObject).
pub(crate) fn forget_pen_pattern(h: HGDIOBJ) {
    patterns().remove(&h.to_raw());
}

/// The LOGBRUSH at `at`: style, colour, hatch.
fn logbrush(mem: &runtime::Memory, at: u32) -> Option<[u32; 3]> {
    let raw = crate::guest::bytes(mem, at, LOGBRUSH_SIZE)?;
    let mut words = raw
        .chunks_exact(4)
        .filter_map(|w| <[u8; 4]>::try_from(w).ok().map(u32::from_le_bytes));
    Some([words.next()?, words.next()?, words.next()?])
}

fn read_pattern(ctx: &mut Context, [style, color, hatch]: [u32; 3]) -> Option<Pattern> {
    match style {
        BS_PATTERN | BS_PATTERN8X8 => {
            let object = HGDIOBJ::from_raw(hatch);
            let bitmap = match super::lock().objects.get(object) {
                Some(Object::Bitmap(b)) => b.clone(),
                _ => return None,
            };
            Pattern::of_bitmap(&ctx.memory, &bitmap)
        }
        // lbColor's low word is the DIB's colour usage; lbHatch points to the DIB, or for
        // BS_DIBPATTERN is the handle of the global memory it is in.
        BS_DIBPATTERNPT => Pattern::of_packed_dib(&ctx.memory, hatch, color & 0xffff),
        _ => {
            let dib = crate::kernel32::GlobalLock(ctx, hatch);
            let pattern = Pattern::of_packed_dib(&ctx.memory, dib, color & 0xffff);
            crate::kernel32::GlobalUnlock(ctx, hatch);
            pattern
        }
    }
}

/// ExtCreatePen ("learn.microsoft.com/windows/win32/api/wingdi/nf-wingdi-extcreatepen"): a
/// cosmetic or geometric pen; pen.rs checks the arguments and keeps the EXTLOGPEN.
#[win32_derive::dllexport]
pub fn ExtCreatePen(
    ctx: &mut Context,
    iPenStyle: u32,
    cWidth: u32,
    plbrush: u32,
    cStyle: u32,
    pstyle: u32,
) -> HPEN {
    let pen = super::pen::ext_create_pen(ctx, iPenStyle, cWidth, plbrush, cStyle, pstyle);
    if pen.is_null() {
        return pen;
    }
    if let Some(brush) = logbrush(&ctx.memory, plbrush)
        && matches!(
            brush[0],
            BS_PATTERN | BS_PATTERN8X8 | BS_DIBPATTERN | BS_DIBPATTERNPT
        )
    {
        if let Some(pattern) = read_pattern(ctx, brush) {
            patterns().insert(pen.to_raw(), Arc::new(pattern));
        } else {
            crate::faked::faked!(
                "gdi32",
                "pen with a pattern brush whose bitmap or DIB bits couldn't be read: it draws nothing"
            );
        }
    }
    pen
}
