//! RegisterDeviceNotificationA/W and UnregisterDeviceNotification (A2-21).

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_DATA: u32 = 13;
const ERROR_INVALID_PARAMETER: u32 = 87;
const DBT_DEVTYP_OEM: u32 = 0;
const DBT_DEVTYP_DEVICEINTERFACE: u32 = 5;
const DBT_DEVTYP_HANDLE: u32 = 6;

fn make_window(hwnd: u32) {
    let info = WndInfo {
        class: 0xc000,
        wndproc: 0x1234,
        unicode: false,
        style: 0,
        ex_style: 0,
        parent: 0,
        owner: 0,
        id: 0,
        hinstance: 0,
        userdata: 0,
        extra: vec![],
        rect: crate::RECT::default(),
        visible: false,
        style_hidden: false,
        tid: 1,
    };
    state().windows.borrow_mut().windows.insert(hwnd, info);
}

#[test]
fn register_and_unregister_device_notification() {
    in_own_process(
        concat!(
            module_path!(),
            "::register_and_unregister_device_notification"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            let hwnd = 0x20100;
            make_window(hwnd);
            let hdr = 0x1_0400;

            // Invalid window / flags fail with ERROR_INVALID_PARAMETER.
            assert_eq!(RegisterDeviceNotificationA(ctx, 0, 0, 0), 0);
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
            assert_eq!(RegisterDeviceNotificationA(ctx, 0xdeadbeef, 0, 0), 0);
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
            assert_eq!(RegisterDeviceNotificationA(ctx, hwnd, 0, 2), 0);
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);

            // Unsupported DEV_BROADCAST_OEM fails with ERROR_INVALID_DATA.
            ctx.memory.write(hdr, [20u32, DBT_DEVTYP_OEM, 0u32]);
            assert_eq!(RegisterDeviceNotificationA(ctx, hwnd, hdr, 0), 0);
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_DATA);

            // Valid DBT_DEVTYP_DEVICEINTERFACE succeeds and tracks handle.
            ctx.memory
                .write(hdr, [32u32, DBT_DEVTYP_DEVICEINTERFACE, 0u32]);
            let h1 = RegisterDeviceNotificationA(ctx, hwnd, hdr, 0);
            assert_ne!(h1, 0);
            let h2 = RegisterDeviceNotificationW(ctx, hwnd, hdr, 0x4);
            assert_ne!(h2, 0);
            assert_ne!(h1, h2);

            // DBT_DEVTYP_HANDLE with DEVICE_NOTIFY_SERVICE_HANDLE works without HWND.
            ctx.memory.write(hdr, [40u32, DBT_DEVTYP_HANDLE, 0u32]);
            let h3 = RegisterDeviceNotificationA(ctx, 0x5555, hdr, 0x1);
            assert_ne!(h3, 0);

            assert_eq!(UnregisterDeviceNotification(ctx, h1), 1);
            // Second unregister fails with ERROR_INVALID_HANDLE.
            assert_eq!(UnregisterDeviceNotification(ctx, h1), 0);
            assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_HANDLE);
            assert_eq!(UnregisterDeviceNotification(ctx, h2), 1);
            assert_eq!(UnregisterDeviceNotification(ctx, h3), 1);
        },
    );
}
