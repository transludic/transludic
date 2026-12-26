// SPDX-License-Identifier: Apache-2.0
//! Tests for wide-pen SetBoundsRect inflation (Wine dc.c:1200..1245) and GetObjectType on a
//! window/class DCE after DestroyWindow (Wine dc.c:925).

use runtime::Context;

use crate::{
    Ptr, RECT,
    gdi32::{
        self, CreateCompatibleBitmap, CreateCompatibleDC, DCB_ENABLE, DCB_RESET, DCB_SET, DeleteDC,
        DeleteObject, ExtCreatePen, GetBoundsRect, GetObjectType, HDC, LineTo, MoveToEx,
        SelectObject, SetBoundsRect,
    },
};

const PS_SOLID: u32 = 0;
const PS_GEOMETRIC: u32 = 0x0001_0000;
const PS_ENDCAP_ROUND: u32 = 0x0000_0000;
const PS_ENDCAP_SQUARE: u32 = 0x0000_0100;
const PS_ENDCAP_FLAT: u32 = 0x0000_0200;
const PS_JOIN_ROUND: u32 = 0x0000_0000;
const PS_JOIN_BEVEL: u32 = 0x0000_1000;
const PS_JOIN_MITER: u32 = 0x0000_2000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x10_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    crate::test_util::ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            // WM_NCCREATE (0x81) must return TRUE so CreateWindowExA succeeds.
            ctx.cpu.regs.eax = u32::from(a[1] == 0x81);
        }));
    });
    ctx
}

#[test]
fn wide_pen_bounds_inflation() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::wide_pen_bounds_inflation"),
        || {
            let mut ctx = setup();
            let hdc = CreateCompatibleDC(&mut ctx, HDC::null());
            let bmp = CreateCompatibleBitmap(&mut ctx, hdc, 256, 256);
            let old_bmp = SelectObject(&mut ctx, hdc, bmp);
            assert!(!old_bmp.is_null());

            let lb_addr = 0x2000u32;
            // LOGBRUSH { lbStyle: BS_SOLID(0), lbColor: 0, lbHatch: 0 }
            crate::guest::write_bytes(&mut ctx.memory, lb_addr, &[0u8; 12]);
            let rect_addr = 0x2100u32;

            SetBoundsRect(&mut ctx, hdc, Ptr::new(0), DCB_ENABLE | DCB_RESET);

            let endcaps = [PS_ENDCAP_ROUND, PS_ENDCAP_SQUARE, PS_ENDCAP_FLAT];
            let joins = [PS_JOIN_ROUND, PS_JOIN_BEVEL, PS_JOIN_MITER];
            for width in [1u32, 5, 17, 40] {
                for &endcap in &endcaps {
                    for &join in &joins {
                        let style = PS_GEOMETRIC | join | endcap | PS_SOLID;
                        let pen = ExtCreatePen(&mut ctx, style, width, lb_addr, 0, 0);
                        assert!(!pen.is_null());
                        let old_pen = SelectObject(&mut ctx, hdc, pen);

                        MoveToEx(&mut ctx, hdc, 100, 100, Ptr::new(0));
                        LineTo(&mut ctx, hdc, 160, 100);
                        LineTo(&mut ctx, hdc, 100, 160);
                        LineTo(&mut ctx, hdc, 160, 160);

                        let ret = GetBoundsRect(&mut ctx, hdc, Ptr::new(rect_addr), DCB_RESET);
                        assert_eq!(ret, DCB_SET);
                        let got = Ptr::<RECT>::new(rect_addr).read(&ctx.memory).unwrap();

                        let mut inflate = (width as i32) + 2;
                        let pad = if join == PS_JOIN_MITER {
                            inflate *= 5;
                            if endcap == PS_ENDCAP_SQUARE {
                                (inflate * 3 + 1) / 2
                            } else {
                                inflate
                            }
                        } else if endcap == PS_ENDCAP_SQUARE {
                            inflate - inflate / 4
                        } else {
                            (inflate + 1) / 2
                        };
                        let expect = RECT {
                            left: (100 - pad).max(0),
                            top: (100 - pad).max(0),
                            right: (161 + pad).min(256),
                            bottom: (161 + pad).min(256),
                        };
                        assert_eq!(
                            got, expect,
                            "width={width} endcap={endcap:#x} join={join:#x}"
                        );

                        let prev = SelectObject(&mut ctx, hdc, old_pen);
                        DeleteObject(&mut ctx, prev);
                    }
                }
            }

            // Cosmetic 1px pen should not inflate bounds.
            let cos = ExtCreatePen(&mut ctx, PS_SOLID, 1, lb_addr, 0, 0);
            let old_pen = SelectObject(&mut ctx, hdc, cos);
            MoveToEx(&mut ctx, hdc, 100, 100, Ptr::new(0));
            LineTo(&mut ctx, hdc, 160, 160);
            assert_eq!(
                GetBoundsRect(&mut ctx, hdc, Ptr::new(rect_addr), DCB_RESET),
                DCB_SET
            );
            let got = Ptr::<RECT>::new(rect_addr).read(&ctx.memory).unwrap();
            assert_eq!(
                got,
                RECT {
                    left: 100,
                    top: 100,
                    right: 161,
                    bottom: 161,
                }
            );
            let prev = SelectObject(&mut ctx, hdc, old_pen);
            DeleteObject(&mut ctx, prev);
            DeleteDC(&mut ctx, hdc);
            DeleteObject(&mut ctx, bmp);
        },
    );
}

#[test]
fn class_dc_object_type_survives_destroy_window() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::class_dc_object_type_survives_destroy_window"
        ),
        || {
            let mut ctx = setup();
            let class_name = 0x2200u32;
            crate::guest::write_bytes(&mut ctx.memory, class_name, b"ClassDcTest\0");
            let wndclass = 0x2300u32;
            // WNDCLASSEXA (48 bytes): cbSize=48, style=CS_CLASSDC(0x40), lpfnWndProc=0x1000,
            // hInstance=0x400000, lpszClassName=class_name
            let mut wc = Vec::with_capacity(48);
            for v in [
                48u32,
                0x40u32, // CS_CLASSDC
                crate::test_util::CALLBACK_4,
                0,
                0,
                0x40_0000u32,
                0,
                0,
                0,
                0,
                class_name,
                0,
            ] {
                wc.extend_from_slice(&v.to_le_bytes());
            }
            crate::guest::write_bytes(&mut ctx.memory, wndclass, &wc);
            let atom = crate::user32::RegisterClassExA(&mut ctx, wndclass);
            assert_ne!(atom, 0);
            let hwnd = crate::user32::CreateWindowExA(
                &mut ctx,
                0,
                Ptr::new(class_name),
                Ptr::new(0),
                0x8000_0000, // WS_POPUP
                0,
                0,
                crate::FromABIParam::from_abi(100),
                crate::FromABIParam::from_abi(100),
                crate::HANDLE::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!hwnd.is_null());
            let hdc = crate::user32::GetDC(&mut ctx, hwnd);
            assert!(!hdc.is_null());
            assert_eq!(GetObjectType(&mut ctx, hdc), 3); // OBJ_DC
            crate::user32::DestroyWindow(&mut ctx, hwnd);
            assert_eq!(GetObjectType(&mut ctx, hdc), 3); // still OBJ_DC, not OBJ_MEMDC
            assert_eq!(
                gdi32::GetDeviceCaps(&mut ctx, hdc, Ok(gdi32::GetDeviceCapsArg::TECHNOLOGY)),
                1
            );
            // Detached CS_CLASSDC is still a DCE (not OBJ_MEMDC), so SelectObject must reject bitmaps.
            let bmp = CreateCompatibleBitmap(&mut ctx, hdc, 8, 8);
            assert!(!bmp.is_null());
            assert!(SelectObject(&mut ctx, hdc, bmp).is_null());
            DeleteObject(&mut ctx, bmp);
        },
    );
}
