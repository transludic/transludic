// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/user32/text.c (LGPL-2.1-or-later)
// A port of Wine's DrawText and tabbed text, function by function. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/user32/text.c:
//   Copyright 1993, 1994 Alexandre Julliard
//   Copyright 2002 Bill Medland
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! DrawText(Ex), TabbedTextOut and GetTabbedTextExtent, on gdi32's text (gdi32/text.rs).
//!
//! Wine: dlls/user32/text.c, ported function by function: DrawTextExW, TEXT_NextLineW,
//! TEXT_WordBreak, TEXT_SkipChars, TEXT_DrawUnderscore, TEXT_TabbedTextOut. Ellipsification
//! (DT_END_ELLIPSIS, DT_PATH_ELLIPSIS, DT_WORD_ELLIPSIS) is not done (faked!): the text is
//! clipped instead.

use runtime::Context;

use crate::{
    gdi32::{self, HDC},
    guest,
};

const DT_CENTER: u32 = 0x1;
const DT_RIGHT: u32 = 0x2;
const DT_VCENTER: u32 = 0x4;
const DT_BOTTOM: u32 = 0x8;
const DT_WORDBREAK: u32 = 0x10;
const DT_SINGLELINE: u32 = 0x20;
const DT_EXPANDTABS: u32 = 0x40;
const DT_TABSTOP: u32 = 0x80;
const DT_NOCLIP: u32 = 0x100;
const DT_EXTERNALLEADING: u32 = 0x200;
const DT_CALCRECT: u32 = 0x400;
const DT_NOPREFIX: u32 = 0x800;
const DT_EDITCONTROL: u32 = 0x2000;
const DT_PATH_ELLIPSIS: u32 = 0x4000;
const DT_END_ELLIPSIS: u32 = 0x8000;
const DT_MODIFYSTRING: u32 = 0x10000;
const DT_WORD_ELLIPSIS: u32 = 0x40000;

const ETO_OPAQUE: u32 = 2;
const ETO_CLIPPED: u32 = 4;
const OPAQUE: i32 = 2;

const TAB: u32 = 9;
const LF: u32 = 10;
const CR: u32 = 13;
const SPACE: u32 = 32;
const SYMBOL_SPACE: u32 = 0xf020;
const PREFIX: u32 = 38;
const ALPHA_PREFIX: u32 = 30;
const KANA_PREFIX: u32 = 31;
const MAX_BUFFER: usize = 1024;
/// DRAWTEXTPARAMS: cbSize, iTabLength, iLeftMargin, iRightMargin, uiLengthDrawn.
const DRAWTEXTPARAMS_SIZE: i32 = 20;

fn at(s: &[u32], i: usize) -> u32 {
    s.get(i).copied().unwrap_or(0)
}

/// GetTextExtentExPointW: how many of `s` fit in `max` (unsigned, as Wine compares), and the
/// width of all of it.
fn fit(hdc: HDC, s: &[u32], max: i32) -> (usize, i32) {
    let adv = gdi32::dc_advances(hdc, s).unwrap_or_default();
    let mut x = 0i32;
    let mut n = 0usize;
    for a in adv {
        x = x.saturating_add(a);
        if x as u32 <= max as u32 {
            n = n.saturating_add(1);
        }
    }
    (n, x)
}

fn width(hdc: HDC, s: &[u32]) -> i32 {
    fit(hdc, s, -1).1
}

/// A line's width in `hdc`'s font (no prefix or tab handling), for the menu bar's layout.
pub(crate) fn text_width(hdc: HDC, s: &[u32]) -> i32 {
    width(hdc, s)
}

/// Wine: TEXT_WordBreak (ScriptBreak's soft breaks: the start of a word after white space).
/// Returns the line's length, the characters it used and its width.
fn word_break(hdc: HDC, s: &[u32], format: u32, chars_fit: usize) -> (usize, usize, i32) {
    let white = |i: usize| matches!(at(s, i), SPACE | TAB);
    let soft_break = |i: usize| i > 0 && white(i.saturating_sub(1)) && !white(i);
    let len_str = s.len();
    let mut p = chars_fit as isize; // the character that doesn't fit
    let mut i = chars_fit as isize;
    let word_fits;
    if chars_fit == 0 {
        word_fits = false;
    } else if soft_break(chars_fit) || at(s, chars_fit) == SYMBOL_SPACE {
        p = p.saturating_sub(1); // the word just fitted
        word_fits = true;
    } else {
        // Keep SYMBOL_SPACE on the same line if it fits.
        loop {
            if i <= 0 {
                break;
            }
            let ws =
                white(i as usize) || at(s, p.saturating_sub(1).max(0) as usize) == SYMBOL_SPACE;
            i = i.saturating_sub(1);
            if ws {
                break;
            }
            p = p.saturating_sub(1);
        }
        p = p.saturating_sub(1);
        word_fits = i != 0 || white(i.saturating_add(1) as usize);
    }
    let (len, used) = if word_fits {
        // Break the line before or after that character...
        if format & (DT_RIGHT | DT_CENTER) == 0 || at(s, p.max(0) as usize) != SPACE {
            p = p.saturating_add(1);
        }
        let p = p.max(0) as usize;
        let next_is_space = p < len_str && at(s, p) == SPACE;
        // ...and if the next character is a space, discard it.
        (
            p,
            if next_is_space {
                p.saturating_add(1)
            } else {
                p
            },
        )
    } else if format & (DT_EDITCONTROL | DT_WORD_ELLIPSIS | DT_PATH_ELLIPSIS) == DT_EDITCONTROL {
        // Break the word after the last character that fits (there must be at least one).
        let n = chars_fit.max(1);
        (n, n)
    } else {
        // The whole word (it may be ellipsified later), and any trailing space discarded.
        let mut p = chars_fit;
        while p < len_str && at(s, p) != SPACE {
            p = p.saturating_add(1);
        }
        (p, if p < len_str { p.saturating_add(1) } else { p })
    };
    let len = len.min(len_str);
    (len, used, width(hdc, s.get(..len).unwrap_or_default()))
}

/// Wine: TEXT_SkipChars: where `n` characters of the line's text leave the source, the
/// prefixes they were written with counted. Returns the new index and count.
fn skip_chars(
    start_count: usize,
    s: &[u32],
    start: usize,
    max: usize,
    n: usize,
    prefix: bool,
) -> (usize, usize) {
    if prefix {
        let mut max = (max as isize).saturating_sub(n as isize);
        let mut p = start;
        for _ in 0..n {
            if matches!(at(s, p), PREFIX | ALPHA_PREFIX) {
                let had = max;
                max = max.saturating_sub(1);
                if had != 0 {
                    p = p.saturating_add(1);
                }
            }
            p = p.saturating_add(1);
        }
        (p, start_count.saturating_sub(p.saturating_sub(start)))
    } else {
        (start.saturating_add(n), start_count.saturating_sub(n))
    }
}

/// Wine: remainder_is_none_or_newline.
fn none_or_newline(s: &[u32], i: usize, count: usize) -> bool {
    match count {
        0 => true,
        _ if !matches!(at(s, i), LF | CR) => false,
        1 => true,
        2 => {
            let next = at(s, i.saturating_add(1));
            at(s, i) != next && matches!(next, LF | CR)
        }
        _ => false,
    }
}

struct Line {
    text: Vec<u32>,
    cx: i32,
    cy: i32,
    prefix_offset: isize,
    /// Characters of the source consumed.
    used: usize,
}

/// Wine: TEXT_NextLineW (without the ellipsis).
fn next_line(
    hdc: HDC,
    s: &[u32],
    count: &mut usize,
    width: i32,
    format: u32,
    last_line: bool,
    tabwidth: i32,
    line_height: i32,
) -> Line {
    let mut dest: Vec<u32> = Vec::new();
    let push = |dest: &mut Vec<u32>, c: u32| {
        if dest.len() < MAX_BUFFER {
            dest.push(c);
        }
    };
    let mut i = 0usize;
    let mut plen = 0i32;
    let mut cy = 0;
    let mut prefix_offset: isize = -1;
    let tabwidth = tabwidth.max(1);
    while *count > 0 {
        // Skip any leading tabs.
        if at(s, i) == TAB && format & DT_EXPANDTABS != 0 {
            plen = plen
                .checked_div(tabwidth)
                .unwrap_or(0)
                .saturating_add(1)
                .saturating_mul(tabwidth);
            *count = count.saturating_sub(1);
            push(&mut dest, at(s, i));
            i = i.saturating_add(1);
            while *count > 0 && at(s, i) == TAB {
                plen = plen.saturating_add(tabwidth);
                *count = count.saturating_sub(1);
                push(&mut dest, at(s, i));
                i = i.saturating_add(1);
            }
        }
        // Now copy as far as the next tab or CR/LF or the end.
        let (seg_i, seg_count, seg_j) = (i, *count, dest.len());
        while *count > 0
            && (at(s, i) != TAB || format & DT_EXPANDTABS == 0)
            && (!matches!(at(s, i), CR | LF) || format & DT_SINGLELINE != 0)
        {
            if format & DT_NOPREFIX != 0 || *count <= 1 {
                *count = count.saturating_sub(1);
                push(&mut dest, at(s, i));
                i = i.saturating_add(1);
                continue;
            }
            match at(s, i) {
                PREFIX | ALPHA_PREFIX => {
                    *count = count.saturating_sub(1); // throw away the prefix itself
                    i = i.saturating_add(1);
                    if at(s, i) == PREFIX {
                        // Swallow it before we see it again.
                        *count = count.saturating_sub(1);
                        push(&mut dest, at(s, i));
                        i = i.saturating_add(1);
                    } else if prefix_offset == -1 || prefix_offset >= seg_j as isize {
                        prefix_offset = dest.len() as isize;
                    }
                }
                KANA_PREFIX => {
                    // Throw away katakana access keys: the prefix and the letter.
                    *count = count.saturating_sub(2);
                    i = i.saturating_add(2);
                }
                c => {
                    *count = count.saturating_sub(1);
                    push(&mut dest, c);
                    i = i.saturating_add(1);
                }
            }
        }
        // Measure the segment, and word-break it.
        let max_seg_width = width.saturating_sub(plen);
        let seg = dest.get(seg_j..).unwrap_or_default().to_vec();
        let (num_fit, mut seg_cx) = fit(hdc, &seg, max_seg_width);
        let mut j_in_seg = seg.len();
        let mut line_fits = num_fit >= j_in_seg;
        let mut word_broken = false;
        if !line_fits && format & DT_WORDBREAK != 0 {
            let (len, used, cx) = word_break(hdc, &seg, format, num_fit);
            j_in_seg = len;
            seg_cx = cx;
            line_fits = cx <= max_seg_width;
            let prefix = format & DT_NOPREFIX == 0;
            let (ni, nc) = skip_chars(seg_count, s, seg_i, i.saturating_sub(seg_i), used, prefix);
            i = ni;
            *count = nc;
            word_broken = true;
        }
        if (!line_fits && format & (DT_PATH_ELLIPSIS | DT_WORD_ELLIPSIS) != 0)
            || (format & DT_END_ELLIPSIS != 0
                && ((last_line && *count > 0) || (none_or_newline(s, i, *count) && !line_fits)))
        {
            crate::faked::faked!("user32", "DrawText ellipsis: the text clipped, no \"...\"");
        }
        dest.truncate(seg_j.saturating_add(j_in_seg));
        if prefix_offset >= dest.len() as isize {
            prefix_offset = -1;
        }
        plen = plen.saturating_add(seg_cx);
        cy = cy.max(line_height);
        if word_broken || *count == 0 {
            break;
        }
        if matches!(at(s, i), CR | LF) {
            *count = count.saturating_sub(1);
            i = i.saturating_add(1);
            if *count > 0 && matches!(at(s, i), CR | LF) && at(s, i) != at(s, i.saturating_sub(1)) {
                *count = count.saturating_sub(1);
                i = i.saturating_add(1);
            }
            break;
        }
        // Else it was a tab: around again.
    }
    Line {
        text: dest,
        cx: plen,
        cy,
        prefix_offset,
        used: i,
    }
}

/// Wine: TEXT_DrawUnderscore.
fn draw_underscore(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    s: &[u32],
    offset: usize,
    rect: Option<gdi32::Rect>,
) {
    let mut x0 = x.saturating_add(width(hdc, s.get(..offset).unwrap_or_default()));
    let mut x1 = x
        .saturating_add(width(hdc, s.get(..offset.saturating_add(1)).unwrap_or(s)))
        .saturating_sub(1);
    if let Some((l, t, r, b)) = rect {
        if x0 > r || x1 < l || y < t || y > b {
            return;
        }
        x0 = x0.max(l);
        x1 = x1.min(r);
    }
    gdi32::draw_text_hline(ctx, hdc, x0, x1, y);
}

/// DRAWTEXTPARAMS: the tab length, the margins, and where uiLengthDrawn goes (0: nowhere,
/// DrawTextW/A's own).
#[derive(Clone, Copy, Default)]
struct Dtp {
    tab_length: i32,
    left: i32,
    right: i32,
    addr: u32,
}

/// The caller's DRAWTEXTPARAMS: Err for a wrong cbSize (Wine: DrawTextExW returns 0).
fn read_dtp(ctx: &Context, addr: u32) -> Result<Option<Dtp>, ()> {
    if addr == 0 {
        return Ok(None);
    }
    let r = |i: u32| ctx.memory.read::<i32>(addr.wrapping_add(i.wrapping_mul(4)));
    if r(0) != DRAWTEXTPARAMS_SIZE {
        return Err(());
    }
    Ok(Some(Dtp {
        tab_length: r(1),
        left: r(2),
        right: r(3),
        addr,
    }))
}

/// Wine: DrawTextExW. `rect` is read and, for DT_CALCRECT, written back.
fn draw_text(
    ctx: &mut Context,
    hdc: HDC,
    s: &[u32],
    rect_addr: u32,
    mut flags: u32,
    dtp: Option<Dtp>,
) -> i32 {
    if flags & DT_SINGLELINE != 0 {
        flags &= !DT_WORDBREAK;
    }
    let Some(tm) = gdi32::dc_text_metrics(hdc) else {
        return 0;
    };
    let Some(rect) = gdi32::read_rect(&ctx.memory, rect_addr) else {
        return 0;
    };
    let (mut x, mut y) = (rect.0, rect.1);
    let mut width = rect.2.saturating_sub(rect.0);
    let lh = if flags & DT_EXTERNALLEADING != 0 {
        tm.height.saturating_add(tm.external_leading)
    } else {
        tm.height
    };
    let (mut lmargin, mut rmargin) = (0, 0);
    let mut length_drawn = 0u32;
    if let Some(d) = dtp {
        lmargin = d.left;
        rmargin = d.right;
        width = width.saturating_sub(lmargin.saturating_add(rmargin));
        if flags & (DT_CENTER | DT_RIGHT) == 0 {
            x = x.saturating_add(lmargin);
        }
    }
    let mut tabwidth = 0;
    if flags & DT_EXPANDTABS != 0 {
        let tab_len = dtp.map_or(0, |d| d.tab_length);
        let tabstop = if flags & DT_TABSTOP != 0 && tab_len != 0 {
            tab_len
        } else {
            8
        };
        tabwidth = tm.ave_char_width.saturating_mul(tabstop);
    }
    if flags & DT_CALCRECT != 0 {
        flags |= DT_NOCLIP;
    }
    if flags & DT_MODIFYSTRING != 0 {
        crate::faked::faked!(
            "user32",
            "DrawText DT_MODIFYSTRING: the string left as it was"
        );
    }
    // Wine: DrawTextExW's invert_y: with the y axis pointing up (MM_HIENGLISH and the other
    // metric modes), lines go down by subtracting, and the last line is the one below bottom.
    let invert_y = gdi32::dc_y_inverted(hdc);
    let mut count = s.len();
    let mut start = 0usize;
    let mut max_width = 0;
    loop {
        let step = if flags & DT_EDITCONTROL != 0 {
            lh.saturating_mul(2).saturating_sub(1)
        } else {
            lh
        };
        let last_line = flags & DT_NOCLIP == 0
            && if invert_y {
                y.saturating_sub(step) < rect.3
            } else {
                y.saturating_add(step) > rect.3
            };
        let old_count = count;
        let rest = s.get(start..).unwrap_or_default();
        let line = next_line(hdc, rest, &mut count, width, flags, last_line, tabwidth, lh);
        start = start.saturating_add(line.used);
        length_drawn = length_drawn.saturating_add(old_count.saturating_sub(count) as u32);
        if let Some(d) = dtp.filter(|d| d.addr != 0) {
            ctx.memory
                .write::<u32>(d.addr.wrapping_add(16), length_drawn);
        }
        if flags & DT_CENTER != 0 {
            x = rect
                .0
                .saturating_add(lmargin)
                .saturating_add(rect.2)
                .saturating_sub(rmargin)
                .saturating_sub(line.cx)
                >> 1;
        } else if flags & DT_RIGHT != 0 {
            x = rect.2.saturating_sub(line.cx).saturating_sub(rmargin);
        }
        if flags & DT_SINGLELINE != 0 {
            if flags & DT_VCENTER != 0 {
                // (Halving with >>: C's / rounds toward zero; the rect's height and a line's are
                // never negative.)
                y = rect
                    .1
                    .saturating_add(rect.3.saturating_sub(rect.1) >> 1)
                    .saturating_sub(line.cy >> 1);
            } else if flags & DT_BOTTOM != 0 {
                y = rect.3.saturating_sub(line.cy);
            }
        }
        if flags & DT_CALCRECT == 0 {
            let mut seg: &[u32] = &line.text;
            let mut xseg = x;
            let mut prefix_offset = line.prefix_offset;
            while !seg.is_empty() {
                let len_seg = if flags & DT_EXPANDTABS != 0 {
                    seg.iter().position(|&c| c == TAB).unwrap_or(seg.len())
                } else {
                    seg.len()
                };
                let part = seg.get(..len_seg).unwrap_or_default();
                let clip = if flags & DT_NOCLIP != 0 {
                    0
                } else {
                    ETO_CLIPPED
                };
                if !gdi32::ext_text_out(ctx, hdc, xseg, y, clip, Some(rect), part, None) {
                    return 0;
                }
                if prefix_offset >= 0 && (prefix_offset as usize) < len_seg {
                    let clip_rect = if flags & DT_NOCLIP != 0 {
                        None
                    } else {
                        Some(rect)
                    };
                    let uy = y.saturating_add(tm.ascent).saturating_add(1);
                    draw_underscore(ctx, hdc, xseg, uy, part, prefix_offset as usize, clip_rect);
                }
                seg = seg.get(len_seg..).unwrap_or_default();
                if !seg.is_empty() {
                    // A tab.
                    seg = seg.get(1..).unwrap_or_default();
                    let cx = width_of(hdc, part);
                    let tw = tabwidth.max(1);
                    xseg = xseg.saturating_add(
                        cx.checked_div(tw)
                            .unwrap_or(0)
                            .saturating_add(1)
                            .saturating_mul(tw),
                    );
                    if prefix_offset >= 0 {
                        prefix_offset = if (prefix_offset as usize) < len_seg {
                            -1
                        } else {
                            prefix_offset.saturating_sub(len_seg as isize)
                        };
                    }
                }
            }
        } else if line.cx > max_width {
            max_width = line.cx;
        }
        y = if invert_y {
            y.saturating_sub(lh)
        } else {
            y.saturating_add(lh)
        };
        if count == 0 || last_line {
            break;
        }
    }
    if flags & DT_CALCRECT != 0 {
        let mut right = rect.0.saturating_add(max_width);
        if dtp.is_some() {
            right = right.saturating_add(lmargin).saturating_add(rmargin);
        }
        ctx.memory.write::<i32>(rect_addr.wrapping_add(8), right);
        ctx.memory.write::<i32>(rect_addr.wrapping_add(12), y);
    }
    let ret = y.saturating_sub(rect.1);
    if ret == 0 { 1 } else { ret }
}

fn width_of(hdc: HDC, s: &[u32]) -> i32 {
    width(hdc, s)
}

/// An empty string: the line height, and DT_CALCRECT's rect (Wine: DrawTextExW/A's early
/// returns).
fn empty_text(ctx: &mut Context, hdc: HDC, rect_addr: u32, flags: u32) -> i32 {
    let Some(tm) = gdi32::dc_text_metrics(hdc) else {
        return 0;
    };
    let lh = if flags & DT_EXTERNALLEADING != 0 {
        tm.height.saturating_add(tm.external_leading)
    } else {
        tm.height
    };
    if flags & DT_CALCRECT != 0 {
        if let Some((l, t, _, _)) = gdi32::read_rect(&ctx.memory, rect_addr) {
            ctx.memory.write::<i32>(rect_addr.wrapping_add(8), l);
            let b = if flags & DT_SINGLELINE != 0 {
                t.saturating_add(lh)
            } else {
                t
            };
            ctx.memory.write::<i32>(rect_addr.wrapping_add(12), b);
        }
    }
    lh
}

/// A NUL-terminated string's length (count -1), unbounded as Wine's strlenW: it ends at the NUL
/// or where memory does.
fn wstrlen(ctx: &Context, addr: u32) -> usize {
    (0..u32::MAX >> 1)
        .take_while(|&i| {
            guest::bytes(&ctx.memory, addr.wrapping_add(i.wrapping_mul(2)), 2)
                .is_some_and(|b| b != [0, 0])
        })
        .count()
}

fn strlen(ctx: &Context, addr: u32) -> usize {
    (0..u32::MAX)
        .take_while(|&i| {
            guest::bytes(&ctx.memory, addr.wrapping_add(i), 1).is_some_and(|b| b != [0])
        })
        .count()
}

fn draw_text_ex_w(
    ctx: &mut Context,
    hdc: HDC,
    lpchText: u32,
    cchText: i32,
    lprc: u32,
    format: u32,
    dtp: Result<Option<Dtp>, ()>,
) -> i32 {
    // Wine's order: no string; then no DC's metrics (before the string is read: an invalid DC
    // ignores the other arguments); then a count of 0 is the line height; only then a
    // DRAWTEXTPARAMS of the wrong size, 0.
    if lpchText == 0 {
        return 0;
    }
    let Some(tm) = gdi32::dc_text_metrics(hdc) else {
        return 0;
    };
    let first = ctx.memory.read::<u16>(lpchText);
    if first != 0 && cchText == 0 {
        return if format & DT_EXTERNALLEADING != 0 {
            tm.height.saturating_add(tm.external_leading)
        } else {
            tm.height
        };
    }
    let Ok(dtp) = dtp else {
        return 0;
    };
    let count = if cchText == -1 {
        let n = wstrlen(ctx, lpchText);
        if n == 0 {
            return empty_text(ctx, hdc, lprc, format);
        }
        n
    } else {
        cchText.max(0) as usize
    };
    let text = gdi32::read_text_w(&ctx.memory, lpchText, count);
    draw_text(ctx, hdc, &text, lprc, format, dtp)
}

fn draw_text_ex_a(
    ctx: &mut Context,
    hdc: HDC,
    lpchText: u32,
    cchText: i32,
    lprc: u32,
    format: u32,
    dtp: Option<Dtp>,
) -> i32 {
    if gdi32::dc_text_metrics(hdc).is_none() {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    }
    if cchText == 0 || (lpchText == 0 && cchText > 0) {
        return 0;
    }
    let count = if lpchText == 0 {
        0
    } else if cchText == -1 {
        strlen(ctx, lpchText)
    } else {
        cchText.max(0) as usize
    };
    if count == 0 {
        return empty_text(ctx, hdc, lprc, format);
    }
    let text = gdi32::read_text_a(&ctx.memory, hdc, lpchText, count);
    draw_text(ctx, hdc, &text, lprc, format, dtp)
}

// Wine: dlls/user32/text.c DrawTextExW (no string or DC: 0; a count of 0 the line height; then
// a DRAWTEXTPARAMS of the wrong size: 0)
#[win32_derive::dllexport(nolock)]
pub fn DrawTextExW(
    ctx: &mut Context,
    hdc: HDC,
    lpchText: u32,
    cchText: i32,
    lprc: u32,
    format: u32,
    lpdtp: u32,
) -> i32 {
    let dtp = read_dtp(ctx, lpdtp);
    draw_text_ex_w(ctx, hdc, lpchText, cchText, lprc, format, dtp)
}

// Wine: dlls/user32/text.c DrawTextExA (no DC: ERROR_INVALID_HANDLE; the text through the
// DC font's code page, GdiGetCodePage)
#[win32_derive::dllexport(nolock)]
pub fn DrawTextExA(
    ctx: &mut Context,
    hdc: HDC,
    lpchText: u32,
    cchText: i32,
    lprc: u32,
    format: u32,
    lpdtp: u32,
) -> i32 {
    match read_dtp(ctx, lpdtp) {
        Ok(dtp) => draw_text_ex_a(ctx, hdc, lpchText, cchText, lprc, format, dtp),
        Err(()) => 0,
    }
}

/// DrawTextW/A's DRAWTEXTPARAMS: DT_TABSTOP's tab length from the format's second byte.
/// Wine: dlls/user32/text.c DrawTextW.
fn draw_text_params(format: u32) -> (Option<Dtp>, u32) {
    if format & DT_TABSTOP != 0 {
        let dtp = Dtp {
            tab_length: ((format >> 8) & 0xff) as i32,
            ..Default::default()
        };
        (Some(dtp), format & 0xffff_00ff)
    } else {
        (Some(Dtp::default()), format)
    }
}

// Wine: dlls/user32/text.c DrawTextW
#[win32_derive::dllexport(nolock)]
pub fn DrawTextW(
    ctx: &mut Context,
    hdc: HDC,
    lpchText: u32,
    cchText: i32,
    lprc: u32,
    format: u32,
) -> i32 {
    let (dtp, format) = draw_text_params(format);
    draw_text_ex_w(ctx, hdc, lpchText, cchText, lprc, format, Ok(dtp))
}

// Wine: dlls/user32/text.c DrawTextA
#[win32_derive::dllexport(nolock)]
pub fn DrawTextA(
    ctx: &mut Context,
    hdc: HDC,
    lpchText: u32,
    cchText: i32,
    lprc: u32,
    format: u32,
) -> i32 {
    let (dtp, format) = draw_text_params(format);
    draw_text_ex_a(ctx, hdc, lpchText, cchText, lprc, format, dtp)
}

/// Wine: TEXT_TabbedTextOut. Returns MAKELONG(width, height).
fn tabbed_text_out(
    ctx: &mut Context,
    hdc: HDC,
    mut x: i32,
    y: i32,
    s: &[u32],
    tab_stops: &[i32],
    tab_org: i32,
    display: bool,
) -> u32 {
    if s.is_empty() {
        return 0;
    }
    let Some(tm) = gdi32::dc_text_metrics(hdc) else {
        return 0;
    };
    let start = x;
    let (def_width, mut stops): (i32, &[i32]) = if tab_stops.len() == 1 {
        (tab_stops.first().copied().unwrap_or(0), &[])
    } else {
        (tm.ave_char_width.saturating_mul(8), tab_stops)
    };
    let mut s = s;
    let mut extent_cy = 0;
    while !s.is_empty() {
        let mut x0 = x;
        let left = x0;
        // A run of zero or more tabs, then one or more other characters.
        let i = s.iter().position(|&c| c != TAB).unwrap_or(s.len());
        let j = s
            .get(i..)
            .unwrap_or_default()
            .iter()
            .position(|&c| c == TAB)
            .map_or(s.len(), |p| p.saturating_add(i));
        let part = s.get(i..j).unwrap_or_default();
        let extent_cx = width(hdc, part);
        extent_cy = tm.height;
        if i > 0 {
            // The tab stop this part starts at.
            while stops.len() >= i {
                let pos = stops.first().copied().unwrap_or(0);
                let stop = stops.get(i.saturating_sub(1)).copied().unwrap_or(0);
                if tab_org.saturating_add(pos.saturating_abs()) > x {
                    if stop >= 0 {
                        // A left-aligned tab.
                        x0 = tab_org.saturating_add(stop);
                        x = x0.saturating_add(extent_cx);
                        break;
                    } else if tab_org.saturating_sub(stop).saturating_sub(extent_cx) > x {
                        // Negative: the text right-aligned to the stop.
                        x = tab_org.saturating_sub(stop);
                        x0 = x.saturating_sub(extent_cx);
                        break;
                    }
                }
                stops = stops.get(1..).unwrap_or_default();
            }
            // Out of tab stops: round up to the default width.
            if stops.len() < i {
                let n = i as i32;
                if def_width > 0 {
                    let steps = x
                        .saturating_sub(tab_org)
                        .checked_div(def_width)
                        .unwrap_or(0);
                    x0 = tab_org.saturating_add(steps.saturating_add(n).saturating_mul(def_width));
                    x = x0.saturating_add(extent_cx);
                } else if def_width < 0 {
                    let w = def_width.saturating_neg();
                    let steps = x
                        .saturating_sub(tab_org)
                        .saturating_add(extent_cx)
                        .checked_div(w)
                        .unwrap_or(0);
                    x = tab_org.saturating_add(steps.saturating_add(n).saturating_mul(w));
                    x0 = x.saturating_sub(extent_cx);
                }
            }
        } else {
            x = x.saturating_add(extent_cx);
        }
        if display {
            let r = (left, y, x, y.saturating_add(extent_cy));
            let opaque = if gdi32::dc_bk_mode(hdc) == OPAQUE {
                ETO_OPAQUE
            } else {
                0
            };
            gdi32::ext_text_out(ctx, hdc, x0, y, opaque, Some(r), part, None);
        }
        s = s.get(j..).unwrap_or_default();
    }
    (x.wrapping_sub(start) as u32 & 0xffff) | ((extent_cy as u32) << 16)
}

fn read_tab_stops(ctx: &Context, n: i32, addr: u32) -> Vec<i32> {
    if addr == 0 || n <= 0 {
        return Vec::new();
    }
    (0..n.min(0x1000) as u32)
        .map(|i| ctx.memory.read::<i32>(addr.wrapping_add(i.wrapping_mul(4))))
        .collect()
}

// Wine: dlls/user32/text.c TabbedTextOutW
#[win32_derive::dllexport(nolock)]
pub fn TabbedTextOutW(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    lpString: u32,
    chCount: i32,
    nTabPositions: i32,
    lpnTabStopPositions: u32,
    nTabOrigin: i32,
) -> u32 {
    if lpString == 0 {
        return 0;
    }
    let s = gdi32::read_text_w(&ctx.memory, lpString, chCount.max(0) as usize);
    let stops = read_tab_stops(ctx, nTabPositions, lpnTabStopPositions);
    tabbed_text_out(ctx, hdc, x, y, &s, &stops, nTabOrigin, true)
}

// Wine: dlls/user32/text.c TabbedTextOutA
#[win32_derive::dllexport(nolock)]
pub fn TabbedTextOutA(
    ctx: &mut Context,
    hdc: HDC,
    x: i32,
    y: i32,
    lpString: u32,
    chCount: i32,
    nTabPositions: i32,
    lpnTabStopPositions: u32,
    nTabOrigin: i32,
) -> u32 {
    if lpString == 0 {
        return 0;
    }
    let s = gdi32::read_text_acp(&ctx.memory, lpString, chCount.max(0) as usize);
    let stops = read_tab_stops(ctx, nTabPositions, lpnTabStopPositions);
    tabbed_text_out(ctx, hdc, x, y, &s, &stops, nTabOrigin, true)
}

// Wine: dlls/user32/text.c GetTabbedTextExtentW
#[win32_derive::dllexport(nolock)]
pub fn GetTabbedTextExtentW(
    ctx: &mut Context,
    hdc: HDC,
    lpString: u32,
    chCount: i32,
    nTabPositions: i32,
    lpnTabStopPositions: u32,
) -> u32 {
    if lpString == 0 {
        return 0;
    }
    let s = gdi32::read_text_w(&ctx.memory, lpString, chCount.max(0) as usize);
    let stops = read_tab_stops(ctx, nTabPositions, lpnTabStopPositions);
    tabbed_text_out(ctx, hdc, 0, 0, &s, &stops, 0, false)
}

// Wine: dlls/user32/text.c GetTabbedTextExtentA
#[win32_derive::dllexport(nolock)]
pub fn GetTabbedTextExtentA(
    ctx: &mut Context,
    hdc: HDC,
    lpString: u32,
    chCount: i32,
    nTabPositions: i32,
    lpnTabStopPositions: u32,
) -> u32 {
    if lpString == 0 {
        return 0;
    }
    let s = gdi32::read_text_acp(&ctx.memory, lpString, chCount.max(0) as usize);
    let stops = read_tab_stops(ctx, nTabPositions, lpnTabStopPositions);
    tabbed_text_out(ctx, hdc, 0, 0, &s, &stops, 0, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::context;

    const PIXELS: u32 = 0x9000;
    const STR: u32 = 0x2000;
    const RECT: u32 = 0x3000;
    const LF_AT: u32 = 0x3100;

    fn dc(ctx: &mut Context, w: u32, h: u32) -> HDC {
        crate::gdi32::font::use_wine_fonts();
        let bmp = crate::gdi32::Bitmap {
            width: w,
            height: h,
            is_bottom_up: false,
            bit_count: 32,
            palette: Box::new([]),
            pixels: PIXELS,
            bgrx: true,
            masks: crate::bitmap_format::MASKS_555,
            bitfields: false,
            dib: true,
            foreign_bits: false,
            pitch: None,
        };
        guest::bytes_mut(&mut ctx.memory, PIXELS, (w * h * 4) as usize)
            .unwrap()
            .fill(0xff);
        let hdc = gdi32::lock().new_memory_dc(bmp);
        let mut lf = vec![0u8; 92];
        let name: Vec<u8> = "Tahoma".encode_utf16().flat_map(u16::to_le_bytes).collect();
        for (at, bytes) in [
            (0, (-16i32).to_le_bytes().to_vec()),
            (16, 400i32.to_le_bytes().to_vec()),
            (28, name),
        ] {
            for (d, b) in lf.iter_mut().skip(at).zip(bytes) {
                *d = b;
            }
        }
        guest::write_bytes(&mut ctx.memory, LF_AT, &lf);
        let f = gdi32::CreateFontIndirectW(ctx, LF_AT);
        gdi32::SelectObject(ctx, hdc, f);
        hdc
    }

    fn put_w(ctx: &mut Context, s: &str) {
        let mut b: Vec<u8> = s.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        b.extend([0, 0]);
        guest::write_bytes(&mut ctx.memory, STR, &b);
    }

    fn set_rect(ctx: &mut Context, r: [i32; 4]) {
        for (i, v) in r.iter().enumerate() {
            ctx.memory.write::<i32>(RECT + 4 * i as u32, *v);
        }
    }

    fn rect(ctx: &Context) -> [i32; 4] {
        std::array::from_fn(|i| ctx.memory.read::<i32>(RECT + 4 * i as u32))
    }

    fn w(hdc: HDC, s: &str) -> i32 {
        let t: Vec<u32> = s.chars().map(|c| c as u32).collect();
        width(hdc, &t)
    }

    /// DrawTextExW checks in Wine's order (dlls/user32/text.c DrawTextExW).
    #[test]
    fn draw_text_ex_checks_in_wines_order() {
        let mut ctx = context();
        let hdc = dc(&mut ctx, 8, 8);
        let lh = gdi32::dc_text_metrics(hdc).unwrap().height;
        put_w(&mut ctx, "Hi");
        set_rect(&mut ctx, [0, 0, 100, 100]);
        // Wine's user32 text.c test_DrawTextCalcRect: a DRAWTEXTPARAMS of the wrong size
        // doesn't stop a count of 0 being the line height, nor is uiLengthDrawn written.
        let dtp = 0x3200;
        ctx.memory.write::<[i32; 5]>(dtp, [-1, 0, 0, 0, 1337]);
        assert_eq!(DrawTextExW(&mut ctx, hdc, STR, 0, RECT, 0, dtp), lh);
        assert_eq!(ctx.memory.read::<i32>(dtp + 16), 1337);
        assert_eq!(DrawTextExW(&mut ctx, hdc, STR, -1, RECT, 0, dtp), 0);
        // An invalid DC: 0, its other arguments unread (no access at 0xdeadbeef).
        let bad = HDC::from_raw(0xdead_beef);
        assert_eq!(
            DrawTextExW(&mut ctx, bad, 0xdead_beef, 100000, RECT, 0, 0),
            0
        );
    }

    /// DT_CALCRECT: one line's width and height; word breaking makes lines; a prefix
    /// character isn't measured; an empty string's height.
    #[test]
    fn calc_rect_as_wine() {
        let mut ctx = context();
        let hdc = dc(&mut ctx, 8, 8);
        let lh = gdi32::dc_text_metrics(hdc).unwrap().height;
        put_w(&mut ctx, "Hello world");
        set_rect(&mut ctx, [0, 0, 1000, 1000]);
        let h = DrawTextW(&mut ctx, hdc, STR, -1, RECT, DT_CALCRECT | DT_SINGLELINE);
        assert_eq!(h, lh);
        assert_eq!(rect(&ctx), [0, 0, w(hdc, "Hello world"), lh]);

        // Too narrow for both words: two lines, the space discarded.
        let narrow = w(hdc, "Hello w");
        set_rect(&mut ctx, [0, 0, narrow, 1000]);
        let h = DrawTextW(&mut ctx, hdc, STR, -1, RECT, DT_CALCRECT | DT_WORDBREAK);
        assert_eq!(h, 2 * lh);
        // The rect is the widest line's.
        let widest = w(hdc, "Hello").max(w(hdc, "world"));
        assert_eq!(rect(&ctx), [0, 0, widest, 2 * lh]);

        // "&File": the prefix isn't measured; "&&" is one ampersand.
        put_w(&mut ctx, "&File");
        set_rect(&mut ctx, [0, 0, 1000, 1000]);
        DrawTextW(&mut ctx, hdc, STR, -1, RECT, DT_CALCRECT | DT_SINGLELINE);
        assert_eq!(rect(&ctx)[2], w(hdc, "File"));
        put_w(&mut ctx, "a&&b");
        DrawTextW(&mut ctx, hdc, STR, -1, RECT, DT_CALCRECT | DT_SINGLELINE);
        assert_eq!(rect(&ctx)[2], w(hdc, "a&b"));

        // Line breaks: CR LF is one.
        put_w(&mut ctx, "a\r\nb\nc");
        set_rect(&mut ctx, [0, 0, 1000, 1000]);
        assert_eq!(DrawTextW(&mut ctx, hdc, STR, -1, RECT, DT_CALCRECT), 3 * lh);

        // Empty: the line height, an empty rect (DT_SINGLELINE: a line high).
        put_w(&mut ctx, "");
        set_rect(&mut ctx, [5, 5, 100, 100]);
        assert_eq!(DrawTextW(&mut ctx, hdc, STR, -1, RECT, DT_CALCRECT), lh);
        assert_eq!(rect(&ctx), [5, 5, 5, 5]);
    }

    /// Drawing: DT_CENTER and DT_VCENTER put the ink in the middle; the result is the height.
    #[test]
    fn draws_centered() {
        let mut ctx = context();
        let (wd, ht) = (60u32, 40u32);
        let hdc = dc(&mut ctx, wd, ht);
        gdi32::SetBkMode(&mut ctx, hdc, 1);
        put_w(&mut ctx, "H");
        set_rect(&mut ctx, [0, 0, wd as i32, ht as i32]);
        let lh = gdi32::dc_text_metrics(hdc).unwrap().height;
        let h = DrawTextW(
            &mut ctx,
            hdc,
            STR,
            1,
            RECT,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        // Wine: y = top + height / 2 - line height / 2; the result is the bottom of the line.
        assert_eq!(h, ht as i32 / 2 - lh / 2 + lh);
        let (mut sx, mut n) = (0u32, 0u32);
        for y in 0..ht {
            for x in 0..wd {
                let at = PIXELS + (y * wd + x) * 4;
                if guest::bytes(&ctx.memory, at, 3).unwrap() == [0, 0, 0] {
                    sx += x;
                    n = n.saturating_add(1);
                }
            }
        }
        assert!(n > 10);
        let cx = sx / n;
        assert!(
            (cx as i32 - wd as i32 / 2).abs() <= 2,
            "ink centered at {cx}"
        );
    }

    /// Tabs: GetTabbedTextExtent with the default stops (8 average widths) and given ones.
    #[test]
    fn tabbed_extent_as_wine() {
        let mut ctx = context();
        let hdc = dc(&mut ctx, 8, 8);
        let tm = gdi32::dc_text_metrics(hdc).unwrap();
        put_w(&mut ctx, "a\tb");
        let r = GetTabbedTextExtentW(&mut ctx, hdc, STR, 3, 0, 0);
        assert_eq!(r & 0xffff, (8 * tm.ave_char_width + w(hdc, "b")) as u32);
        assert_eq!(r >> 16, tm.height as u32);
        ctx.memory.write::<i32>(RECT, 100);
        let r = GetTabbedTextExtentW(&mut ctx, hdc, STR, 3, 1, RECT);
        assert_eq!(r & 0xffff, (100 + w(hdc, "b")) as u32);
    }

    /// Wine's text.c:103: in MM_HIENGLISH (y up) DT_CALCRECT lays lines downward, so the
    /// rectangle's bottom comes back negative and the height negative too.
    #[test]
    fn calcrect_y_up_mapping_goes_negative() {
        let mut ctx = context();
        let hdc = dc(&mut ctx, 60, 40);
        assert_ne!(gdi32::SetMapMode(&mut ctx, hdc, gdi32::MM_HIENGLISH), 0);
        put_w(&mut ctx, "ab");
        set_rect(&mut ctx, [0, 0, 1000, 0]);
        let lh = gdi32::dc_text_metrics(hdc).unwrap().height;
        let h = DrawTextW(&mut ctx, hdc, STR, 2, RECT, DT_CALCRECT | DT_NOCLIP);
        assert_eq!(h, -lh);
        assert_eq!(ctx.memory.read::<i32>(RECT + 12), -lh);
    }

    /// Wine text.c DrawTextExW sets invert_y only in GM_COMPATIBLE (issue 1479): in GM_ADVANCED a
    /// y-up mapping still lays lines out with a positive height.
    #[test]
    fn calcrect_y_up_mapping_advanced_mode_stays_positive() {
        let mut ctx = context();
        let hdc = dc(&mut ctx, 60, 40);
        assert_ne!(gdi32::SetGraphicsMode(&mut ctx, hdc, gdi32::GM_ADVANCED), 0);
        assert_ne!(gdi32::SetMapMode(&mut ctx, hdc, gdi32::MM_HIENGLISH), 0);
        put_w(&mut ctx, "ab");
        set_rect(&mut ctx, [0, 0, 1000, 0]);
        let lh = gdi32::dc_text_metrics(hdc).unwrap().height;
        let h = DrawTextW(&mut ctx, hdc, STR, 2, RECT, DT_CALCRECT | DT_NOCLIP);
        assert_eq!(h, lh);
        assert_eq!(ctx.memory.read::<i32>(RECT + 12), lh);
    }
}
