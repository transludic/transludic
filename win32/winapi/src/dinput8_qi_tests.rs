//! dinput8's QueryInterface, DirectInput8Create, GetDeviceStatus and GetCapabilities argument
//! checks. Ported from Wine's dlls/dinput/tests/device8.c test_device_input (check_interface,
//! 213-228: Windows' answers, todo_wine in Wine), tests/dinput.c test_DirectInput8Create,
//! test_QueryInterface and test_GetDeviceStatus, and tests/joystick8.c (GetCapabilities dwSize).

use super::*;
use crate::test_util::{context, in_own_process};

const E_NOINTERFACE: u32 = 0x8000_4002;
const DIERR_INVALIDPARAM: u32 = 0x8007_0057;
const DIERR_NOTINITIALIZED: u32 = 0x8007_0015;
const DIERR_BETADIRECTINPUTVERSION: u32 = 0x8007_0481;
const DIERR_OLDDIRECTINPUTVERSION: u32 = 0x8007_047e;
const DIERR_DEVICENOTREG: u32 = 0x8004_0154;

fn iid(name: &str) -> [u8; 16] {
    crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .unwrap_or_else(|| panic!("{name} not in iids::KNOWN"))
        .1
}

const RIID: u32 = 0x2000;
const OUT: u32 = 0x2100;

fn qi_device(ctx: &mut Context, dev: u32, name: &str) -> (u32, u32) {
    ctx.memory.write::<[u8; 16]>(RIID, iid(name));
    ctx.memory.write::<u32>(OUT, 0xdead_beef);
    let hr = IDirectInputDevice8::QueryInterface(ctx, dev, RIID, OUT);
    (hr, ctx.memory.read::<u32>(OUT))
}

/// device8.c:213-228 check_interface: a DirectInput 8 device answers IDirectInputDevice8A/W
/// only; a DirectInput 3-7 device answers IDirectInputDevice(2/7)A/W and refuses 8A/W.
#[test]
fn device_interfaces_by_version() {
    in_own_process(
        concat!(module_path!(), "::device_interfaces_by_version"),
        || {
            let mut ctx = context();
            for (dev, legacy) in [(0x5000u32, false), (0x5100, true)] {
                made(dev);
                dinput::register_device(dev, DeviceKind::Keyboard, legacy);
                for (name, old) in [
                    ("IID_IDirectInputDeviceA", true),
                    ("IID_IDirectInputDevice2A", true),
                    ("IID_IDirectInputDevice7A", true),
                    ("IID_IDirectInputDevice8A", false),
                    ("IID_IDirectInputDeviceW", true),
                    ("IID_IDirectInputDevice2W", true),
                    ("IID_IDirectInputDevice7W", true),
                    ("IID_IDirectInputDevice8W", false),
                ] {
                    let (hr, out) = qi_device(&mut ctx, dev, name);
                    if old == legacy {
                        assert_eq!((hr, out), (S_OK, dev), "legacy {legacy} {name}");
                    } else {
                        assert_eq!((hr, out), (E_NOINTERFACE, 0), "legacy {legacy} {name}");
                    }
                }
                // IUnknown always; an interface no device has (IDirectInput8A) never.
                assert_eq!(qi_device(&mut ctx, dev, "IID_IUnknown"), (S_OK, dev));
                assert_eq!(
                    qi_device(&mut ctx, dev, "IID_IDirectInput8A"),
                    (E_NOINTERFACE, 0)
                );
                // A NULL out or riid: E_POINTER, nothing written at address 0.
                assert_eq!(
                    IDirectInputDevice8::QueryInterface(&mut ctx, dev, RIID, 0),
                    E_POINTER
                );
                assert_eq!(
                    IDirectInputDevice8::QueryInterface(&mut ctx, dev, 0, OUT),
                    E_POINTER
                );
            }
        },
    );
}

/// tests/dinput.c test_QueryInterface: NULL iid or out is E_POINTER; an 8.0 object answers
/// IDirectInput8A/W and refuses the DirectInput 7 interfaces with *out NULL.
#[test]
fn dinput8_object_interfaces() {
    in_own_process(
        concat!(module_path!(), "::dinput8_object_interfaces"),
        || {
            let mut ctx = context();
            let di = 0x5200;
            made(di);
            assert_eq!(IDirectInput8::QueryInterface(&mut ctx, di, 0, 0), E_POINTER);
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirectInput8::QueryInterface(&mut ctx, di, 0, OUT),
                E_POINTER
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0xdead_beef);
            for (name, want) in [
                ("IID_IUnknown", S_OK),
                ("IID_IDirectInput8A", S_OK),
                ("IID_IDirectInput8W", S_OK),
                ("IID_IDirectInputA", E_NOINTERFACE),
                ("IID_IDirectInputW", E_NOINTERFACE),
                ("IID_IDirectInput2A", E_NOINTERFACE),
                ("IID_IDirectInput2W", E_NOINTERFACE),
                ("IID_IDirectInput7A", E_NOINTERFACE),
                ("IID_IDirectInput7W", E_NOINTERFACE),
            ] {
                ctx.memory.write::<[u8; 16]>(RIID, iid(name));
                ctx.memory.write::<u32>(OUT, 0xdead_beef);
                let hr = IDirectInput8::QueryInterface(&mut ctx, di, RIID, OUT);
                let want_out = if want == S_OK { di } else { 0 };
                assert_eq!(
                    (hr, ctx.memory.read::<u32>(OUT)),
                    (want, want_out),
                    "{name}"
                );
            }
        },
    );
}

/// tests/dinput.c test_DirectInput8Create's create_tests rows and interface loops.
#[test]
fn direct_input8_create_rows() {
    in_own_process(
        concat!(module_path!(), "::direct_input8_create_rows"),
        || {
            // The DI_OK rows make an object: a process heap past the test's addresses, as
            // dinput8_device_tests' setup.
            let mut ctx = crate::test_util::context_with(0x10_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, 0xf_0000);
            for (i, m) in IDirectInput8::EXPORTS.iter().enumerate() {
                crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
            }
            let inst = 0x40_0000;
            let v = 0x800;
            let (a, a8, j8) = (0x2200, 0x2210, 0x2220);
            ctx.memory.write::<[u8; 16]>(a, iid("IID_IDirectInputA"));
            ctx.memory.write::<[u8; 16]>(a8, iid("IID_IDirectInput8A"));
            ctx.memory
                .write::<[u8; 16]>(j8, iid("IID_IDirectInputJoyConfig8"));
            for (hinst, ver, riid, out, hr) in [
                (0, 0, a, false, E_POINTER),
                (0, 0, a, true, E_NOINTERFACE),
                (0, 0, a8, false, E_POINTER),
                (0, 0, a8, true, DIERR_INVALIDPARAM),
                (0, v, a8, true, DIERR_INVALIDPARAM),
                (0, v - 1, a8, true, DIERR_INVALIDPARAM),
                (inst, 0, a, true, E_NOINTERFACE),
                (inst, 0, a8, false, E_POINTER),
                (inst, 0, a8, true, DIERR_NOTINITIALIZED),
                (inst, v - 1, a8, true, DIERR_BETADIRECTINPUTVERSION),
                (inst, v + 1, a8, true, DIERR_OLDDIRECTINPUTVERSION),
                (inst, v, a, true, E_NOINTERFACE),
                (inst, v, j8, true, E_NOINTERFACE),
            ] {
                ctx.memory.write::<u32>(OUT, 0xdead_beef);
                let got =
                    DirectInput8Create(&mut ctx, hinst, ver, riid, if out { OUT } else { 0 }, 0);
                assert_eq!(got, hr, "hinst {hinst:#x} version {ver:#x} riid {riid:#x}");
                let want_out = if out { 0 } else { 0xdead_beef };
                assert_eq!(ctx.memory.read::<u32>(OUT), want_out);
            }
            // DI_OK with an object; an outer unknown: DI_OK and *out NULL.
            assert_eq!(DirectInput8Create(&mut ctx, inst, v, a8, OUT, 0), S_OK);
            assert_ne!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(DirectInput8Create(&mut ctx, inst, v, a8, OUT, 0x3000), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        },
    );
}

/// tests/dinput.c test_GetDeviceStatus: NULL E_POINTER, GUID_Unknown DIERR_DEVICENOTREG
/// (Windows; todo_wine), GUID_SysMouse DI_OK.
#[test]
fn get_device_status_rows() {
    let mut ctx = context();
    let g = 0x2300;
    assert_eq!(
        IDirectInput8::GetDeviceStatus(&mut ctx, 0x5300, 0),
        E_POINTER
    );
    ctx.memory.write::<[u8; 16]>(g, [0; 16]);
    assert_eq!(
        IDirectInput8::GetDeviceStatus(&mut ctx, 0x5300, g),
        DIERR_DEVICENOTREG
    );
    ctx.memory
        .write::<[u8; 16]>(g, guid_bytes(&dinput::GUID_SysMouse));
    assert_eq!(IDirectInput8::GetDeviceStatus(&mut ctx, 0x5300, g), S_OK);
}

/// Wine device.c dinput_device_GetCapabilities (tests/joystick8.c): NULL E_POINTER, a dwSize
/// other than 24 or 44 DIERR_INVALIDPARAM, nothing written past dwSize.
#[test]
fn get_capabilities_checks() {
    in_own_process(concat!(module_path!(), "::get_capabilities_checks"), || {
        let mut ctx = context();
        let dev = 0x5400;
        dinput::register_device(dev, DeviceKind::Mouse, false);
        assert_eq!(
            IDirectInputDevice8::GetCapabilities(&mut ctx, dev, 0),
            E_POINTER
        );
        let caps = 0x2400;
        for size in [0, 20, 28, 48] {
            ctx.memory.write::<u32>(caps, size);
            assert_eq!(
                IDirectInputDevice8::GetCapabilities(&mut ctx, dev, caps),
                DIERR_INVALIDPARAM,
                "dwSize {size}"
            );
        }
        ctx.memory.write::<[u32; 12]>(caps, [0xaaaa_aaaa; 12]);
        ctx.memory.write::<u32>(caps, 24);
        assert_eq!(
            IDirectInputDevice8::GetCapabilities(&mut ctx, dev, caps),
            S_OK
        );
        let got = ctx.memory.read::<[u32; 12]>(caps);
        assert_eq!(&got[..6], &[24, 1, DEVTYPE_MOUSE, 3, 8, 0]);
        assert_eq!(got[6], 0xaaaa_aaaa, "written past DIDEVCAPS_DX3");
    });
}
