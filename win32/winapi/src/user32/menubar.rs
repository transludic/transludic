//! The menu bar's layout: a window's menu items on the one SM_CYMENU line its frame keeps above
//! the client area (wnd.rs nc_calc_size), for GetMenuItemRect, GetMenuBarInfo and
//! MenuItemFromPoint. Our own layout from Windows' metrics: a 1 pixel top border, then each item
//! as wide as its text plus twice the menu font's average character width and SM_CYMENU - 1
//! high, left to right; MF_RIGHTJUSTIFY items and those after it flush right. Menus aren't drawn
//! and popups aren't shown here, so a popup's items have no rect (Wine's are empty until shown).
//! Wine: dlls/win32u/menu.c calc_menu_bar_size, calc_menu_item_size (the metrics).

use runtime::Context;

use crate::{
    RECT,
    gdi32::HDC,
    user32::{HWND, menu::BarItem},
};

const MF_SEPARATOR: u32 = 0x800;
const MF_OWNERDRAW: u32 = 0x100;
const MF_BITMAP: u32 = 0x4;
const MF_RIGHTJUSTIFY: u32 = 0x4000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_CLIENTEDGE: u32 = 0x200;

/// Where `hwnd`'s window rect and its bar `hmenu` sit on the screen: the window's top-left and
/// the bar's, and the bar's width. Taken from the client area's place on the screen
/// (ClientToScreen's client_offset: the window rect's origin plus the frame's inset) less the
/// frame, so menu rects agree with the cursor and ClientToScreen. None: not a top-level window with this menu.
fn bar_origin(hwnd: u32, hmenu: u32) -> Option<((i32, i32), (i32, i32), i32)> {
    let (style, ex_style, id, rect) = super::wnd::with_window(HWND::from_raw(hwnd), |w| {
        (w.style, w.ex_style, w.id, w.rect)
    })?;
    if style & (WS_CHILD | WS_POPUP) == WS_CHILD || id != hmenu || hmenu == 0 {
        return None;
    }
    let (cx, cy) = super::wnd::client_offset(hwnd)?;
    let client = super::wnd::nc_calc_size(hwnd, rect);
    // The window's top-left on the screen.
    let wx = cx.wrapping_sub(client.left.wrapping_sub(rect.left));
    let wy = cy.wrapping_sub(client.top.wrapping_sub(rect.top));
    let frame =
        super::wnd::adjust_window_rect(RECT::default(), style, false, ex_style & !WS_EX_CLIENTEDGE);
    let width = rect
        .right
        .wrapping_sub(rect.left)
        .wrapping_add(frame.left)
        .wrapping_sub(frame.right);
    Some((
        (wx, wy),
        (wx.wrapping_sub(frame.left), wy.wrapping_sub(frame.top)),
        width.max(0),
    ))
}

/// A string's width in `hdc`'s font, as DrawText draws it: a single `&` (a prefix) takes no
/// room, `&&` is one `&`.
fn text_width(hdc: HDC, text: &[u16]) -> i32 {
    let mut s = Vec::with_capacity(text.len());
    let mut it = text.iter().copied().peekable();
    while let Some(c) = it.next() {
        if c == u16::from(b'&') {
            if it.peek() == Some(&u16::from(b'&')) {
                it.next();
                s.push(u32::from(b'&'));
            }
            continue;
        }
        s.push(u32::from(c));
    }
    crate::faked::faked!(
        "user32",
        "menu bar: items are measured in a DC's default font (there's no menu font, NONCLIENTMETRICS lfMenuFont)"
    );
    super::text::text_width(hdc, &s)
}

/// The bar items' rects, relative to the bar's top-left; empty for an empty menu.
fn layout(ctx: &mut Context, items: &[BarItem], width: i32) -> Vec<RECT> {
    use super::misc::system_metric as m;
    if items.is_empty() {
        return Vec::new();
    }
    let hdc = crate::gdi32::CreateCompatibleDC(ctx, HDC::null());
    let char_w = crate::gdi32::dc_text_metrics(hdc).map_or(8, |tm| tm.ave_char_width);
    let line_h = m(15).saturating_sub(1); // SM_CYMENU - 1
    let mut rects = Vec::with_capacity(items.len());
    let mut x = 0i32;
    let mut overflow = false;
    for item in items {
        let (w, h) = if item.f_type & MF_SEPARATOR != 0 {
            (0, m(55).checked_div(2).unwrap_or(0)) // SM_CYMENUSIZE / 2
        } else if item.f_type & (MF_OWNERDRAW | MF_BITMAP) != 0 || item.bmp_item != 0 {
            crate::faked::faked!(
                "user32",
                "menu bar: an owner-drawn or bitmap item is laid out as an empty text item (no WM_MEASUREITEM, no bitmap size)"
            );
            (char_w.saturating_mul(2), line_h)
        } else {
            let tw = item.text.as_deref().map_or(0, |t| text_width(hdc, t));
            (tw.saturating_add(char_w.saturating_mul(2)), line_h)
        };
        let right = x.saturating_add(w);
        overflow |= right > width && x != 0;
        rects.push(RECT {
            left: x,
            top: 1,
            right,
            bottom: 1i32.saturating_add(h),
        });
        x = right;
    }
    crate::gdi32::DeleteDC(ctx, hdc);
    if overflow {
        crate::faked::faked!(
            "user32",
            "menu bar: items past the window's width stay on one line (Windows wraps them onto more lines)"
        );
    }
    // Every item takes the line's height.
    let bottom = rects.iter().map(|r| r.bottom).max().unwrap_or(1);
    for r in &mut rects {
        r.bottom = bottom;
    }
    // From the first MF_RIGHTJUSTIFY item to the last: flush right.
    if let Some(first) = items.iter().position(|i| i.f_type & MF_RIGHTJUSTIFY != 0) {
        let mut edge = width;
        for r in rects.iter_mut().skip(first).rev() {
            if r.right >= edge {
                break;
            }
            let shift = edge.saturating_sub(r.right);
            r.left = r.left.saturating_add(shift);
            r.right = edge;
            edge = r.left;
        }
    }
    rects
}

/// Item `pos`'s rect on the screen for GetMenuItemRect, None when there's no such item. A
/// popup's (not shown here) is empty, at the client area's origin; a bar item of a menu that
/// isn't `hwnd`'s own is empty at the window's origin.
pub(super) fn item_screen_rect(ctx: &mut Context, hwnd: u32, hmenu: u32, pos: u32) -> Option<RECT> {
    let (popup, items) = super::menu::bar_items(hmenu)?;
    if usize::try_from(pos).ok()? >= items.len() {
        return None;
    }
    if popup {
        let (x, y) = super::wnd::client_offset(hwnd)?;
        return Some(RECT {
            left: x,
            top: y,
            right: x,
            bottom: y,
        });
    }
    let Some((_, (dx, dy), width)) = bar_origin(hwnd, hmenu) else {
        // Not `hwnd`'s own bar: no layout, an empty rect at the window's origin.
        let (x, y) = super::wnd::with_window(HWND::from_raw(hwnd), |w| (w.rect.left, w.rect.top))?;
        return Some(RECT {
            left: x,
            top: y,
            right: x,
            bottom: y,
        });
    };
    let r = *layout(ctx, &items, width).get(usize::try_from(pos).ok()?)?;
    Some(RECT {
        left: r.left.wrapping_add(dx),
        top: r.top.wrapping_add(dy),
        right: r.right.wrapping_add(dx),
        bottom: r.bottom.wrapping_add(dy),
    })
}

/// GetMenuBarInfo's rcBar for `hwnd`'s bar `hmenu`: item 0 is the whole bar, n is item n - 1;
/// empty for an empty bar. None: `item` is out of range.
pub(super) fn bar_rect(ctx: &mut Context, hwnd: u32, hmenu: u32, item: i32) -> Option<RECT> {
    let (_, items) = super::menu::bar_items(hmenu)?;
    let item = usize::try_from(item).ok()?;
    if item > items.len() {
        return None;
    }
    // Wine: NtUserGetMenuBarInfo: SetRectEmpty when !menu->Height (items changed since the bar
    // was last laid out; GetMenuBarInfo doesn't lay it out itself).
    if items.is_empty() || super::menu::is_stale(hmenu) {
        return Some(RECT::default());
    }
    if item > 0 {
        return item_screen_rect(
            ctx,
            hwnd,
            hmenu,
            u32::try_from(item.saturating_sub(1)).ok()?,
        );
    }
    // Windows (menu.c test_getmenubarinfo, todo_wine there): the first item's left and top, the
    // window's right less the first item's distance from the window's left, the items' bottom.
    let first = item_screen_rect(ctx, hwnd, hmenu, 0)?;
    let Some(((wx, _), _, _)) = bar_origin(hwnd, hmenu) else {
        return Some(first);
    };
    // The window's right on the screen.
    let wr = wx.wrapping_add(super::wnd::with_window(HWND::from_raw(hwnd), |w| {
        w.rect.right.wrapping_sub(w.rect.left)
    })?);
    Some(RECT {
        right: wr.wrapping_sub(first.left.wrapping_sub(wx)),
        ..first
    })
}

/// MenuItemFromPoint: the position of `hwnd`'s bar item under the screen point, or -1.
pub(super) fn item_from_point(ctx: &mut Context, hwnd: u32, hmenu: u32, x: i32, y: i32) -> i32 {
    let Some((popup, items)) = super::menu::bar_items(hmenu) else {
        return -1;
    };
    if popup {
        return -1;
    }
    for pos in 0..items.len() {
        let Some(r) = item_screen_rect(ctx, hwnd, hmenu, pos as u32) else {
            break;
        };
        if x >= r.left && x < r.right && y >= r.top && y < r.bottom {
            return pos as i32;
        }
    }
    -1
}
