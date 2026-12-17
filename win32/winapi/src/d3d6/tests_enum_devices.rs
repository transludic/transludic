//! IDirect3D3::EnumDevices (the d3d6 path): the device it hands the callback carries Windows'
//! GUID, name and description, and the device it leaves out is logged as faked.
//! Expected values: Microsoft's d3d.h IID_IDirect3DHALDevice
//! {84E63DE0-46AA-11CF-816F-0000C020156E}; Microsoft's d3dim.dll (sha256 03ad13e2...) device
//! strings, file offsets 0x5fb8c "Direct3D HAL" and 0x5fc8c "Microsoft Direct3D Hardware
//! acceleration through Direct3D HAL". Windows and Wine (dlls/ddraw/ddraw.c d3d3_EnumDevices)
//! also list the RGB emulation device, which this path does not: the faked! line says so.

use super::*;
use crate::test_util::{CALLBACK_6, ON_CALLBACK, context, in_own_process};
use std::{cell::RefCell, rc::Rc};

#[test]
fn enum_devices_hal_as_windows_and_rgb_gap_logged() {
    in_own_process(
        concat!(
            module_path!(),
            "::enum_devices_hal_as_windows_and_rgb_gap_logged"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            // (GUID bytes, description, name, HAL desc dwSize) per callback.
            type Seen = (Vec<u8>, String, String, u32);
            let seen: Rc<RefCell<Vec<Seen>>> = Rc::default();
            let s2 = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    let cstr = |at: u32| {
                        let b = &ctx.memory[at..][..256];
                        String::from_utf8_lossy(&b[..b.iter().position(|&c| c == 0).unwrap()])
                            .into_owned()
                    };
                    s2.borrow_mut().push((
                        ctx.memory[a[0]..][..16].to_vec(),
                        cstr(a[1]),
                        cstr(a[2]),
                        ctx.memory.read::<u32>(a[3]),
                    ));
                    ctx.cpu.regs.eax = 1; // D3DENUMRET_OK
                }))
            });
            assert_eq!(
                IDirect3D3::EnumDevices(ctx, 0, CALLBACK_6, 0x1234_5678),
                DD_OK
            );
            ON_CALLBACK.with(|c| *c.borrow_mut() = None);
            // {84E63DE0-46AA-11CF-816F-0000C020156E} in memory order (d3d.h).
            let hal_guid = vec![
                0xe0, 0x3d, 0xe6, 0x84, 0xaa, 0x46, 0xcf, 0x11, 0x81, 0x6f, 0x00, 0x00, 0xc0, 0x20,
                0x15, 0x6e,
            ];
            assert_eq!(
                *seen.borrow(),
                vec![(
                    hal_guid,
                    "Microsoft Direct3D Hardware acceleration through Direct3D HAL".to_string(),
                    "Direct3D HAL".to_string(),
                    252,
                )]
            );
            let logged = crate::faked::snapshot().iter().any(|(_, area, w, n)| {
                *area == "d3d6"
                    && w.starts_with("IDirect3D3::EnumDevices lists the HAL device only")
                    && *n > 0
            });
            assert!(logged, "no faked line for the missing RGB emulation device");
        },
    );
}
