//! DirectInputCreateEx and IDirectInput7. Expected values from Wine's dlls/dinput/tests/dinput.c
//! test_DirectInputCreateEx (283-313, 319-321, 341-354) and dinput7_CreateDeviceEx's checks.

use super::*;
use crate::test_util::{context_with, in_own_process};

const RIID: u32 = 0x2000;
const OUT: u32 = 0x2010;
const GUID_AT: u32 = 0x2020;
const OUTER: u32 = 0x2040;
const INSTANCE: u32 = 0x40_0000;
const VERSION: u32 = 0x700;

fn bare() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, 0xf_0000);
    ctx
}

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, 0xf_0000);
    for (i, m) in IDirectInput7::EXPORTS.iter().enumerate() {
        crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
    }
    for (i, m) in crate::dinput8::IDirectInputDevice8::EXPORTS
        .iter()
        .enumerate()
    {
        crate::kernel32::register_export("dinput8", m, 0x200 + i as u32);
    }
    ctx
}

fn iid(ctx: &mut Context, name: &str) -> u32 {
    let (_, g, _) = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .expect("a known IID");
    ctx.memory.write::<[u8; 16]>(RIID, *g);
    RIID
}

/// test_DirectInputCreateEx's table: an IID that isn't a DirectInput 1-7 one is
/// DIERR_NOINTERFACE with *out untouched; no out E_POINTER; Initialize's errors with *out NULL.
#[test]
fn create_ex_as_wine() {
    in_own_process(concat!(module_path!(), "::create_ex_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let rows: &[(u32, u32, &str, bool, Option<u32>, u32)] = &[
            (
                0,
                0,
                "IID_IUnknown",
                false,
                Some(0xdead_beef),
                DIERR_NOINTERFACE,
            ),
            (
                0,
                0,
                "IID_IUnknown",
                true,
                Some(0xdead_beef),
                DIERR_NOINTERFACE,
            ),
            (0, 0, "IID_IDirectInputA", false, None, E_POINTER),
            (0, 0, "IID_IDirectInputA", true, Some(0), DIERR_INVALIDPARAM),
            (
                0,
                VERSION,
                "IID_IDirectInputA",
                true,
                Some(0),
                DIERR_INVALIDPARAM,
            ),
            (
                0,
                VERSION + 1,
                "IID_IDirectInputA",
                true,
                Some(0),
                DIERR_INVALIDPARAM,
            ),
            (
                INSTANCE,
                0,
                "IID_IUnknown",
                true,
                Some(0xdead_beef),
                DIERR_NOINTERFACE,
            ),
            (INSTANCE, 0, "IID_IDirectInputA", false, None, E_POINTER),
            (
                INSTANCE,
                0,
                "IID_IDirectInputA",
                true,
                Some(0),
                DIERR_NOTINITIALIZED,
            ),
            (
                INSTANCE,
                VERSION,
                "IID_IDirectInputA",
                false,
                None,
                E_POINTER,
            ),
            (
                INSTANCE,
                VERSION - 1,
                "IID_IDirectInputA",
                true,
                Some(0),
                DIERR_BETADIRECTINPUTVERSION,
            ),
            (
                INSTANCE,
                VERSION + 1,
                "IID_IDirectInputA",
                true,
                Some(0),
                DIERR_OLDDIRECTINPUTVERSION,
            ),
            (
                INSTANCE,
                0x800,
                "IID_IDirectInputA",
                true,
                Some(0),
                DIERR_OLDDIRECTINPUTVERSION,
            ),
        ];
        for &(hinst, version, name, with_out, expect_out, hr) in rows {
            let riid = iid(ctx, name);
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            let out = if with_out { OUT } else { 0 };
            assert_eq!(
                create_ex(ctx, hinst, version, riid, out, 0),
                hr,
                "{hinst:#x} {version:#x} {name}"
            );
            if let Some(v) = expect_out {
                assert_eq!(
                    ctx.memory.read::<u32>(OUT),
                    v,
                    "{hinst:#x} {version:#x} {name}"
                );
            }
        }
        // IDirectInput8A is not DirectInputCreateEx's (dinput.c:341).
        let riid = iid(ctx, "IID_IDirectInput8A");
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(
            create_ex(ctx, INSTANCE, VERSION, riid, OUT, 0),
            DIERR_NOINTERFACE
        );
        assert_eq!(ctx.memory.read::<u32>(OUT), 0xdead_beef);
        // An outer object: DI_OK and no object (dinput.c:319-321).
        let riid = iid(ctx, "IID_IDirectInputW");
        assert_eq!(create_ex(ctx, INSTANCE, VERSION, riid, OUT, OUTER), DI_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        // Every DirectInput 1-7 IID makes an object (dinput.c:351-353, version < 0x800).
        for name in [
            "IID_IDirectInputA",
            "IID_IDirectInputW",
            "IID_IDirectInput2A",
            "IID_IDirectInput2W",
            "IID_IDirectInput7A",
            "IID_IDirectInput7W",
        ] {
            let riid = iid(ctx, name);
            assert_eq!(
                create_ex(ctx, INSTANCE, VERSION, riid, OUT, 0),
                DI_OK,
                "{name}"
            );
            let di = ctx.memory.read::<u32>(OUT);
            assert_ne!(di, 0);
            assert_eq!(IDirectInput7::Release(ctx, di), 0);
        }
    });
}

/// dinput7_CreateDeviceEx: no out E_POINTER; *out NULL first; no guid E_POINTER; an object
/// never initialized DIERR_NOTINITIALIZED; the system keyboard is made, a legacy device.
#[test]
fn create_device_ex_as_wine() {
    in_own_process(
        concat!(module_path!(), "::create_device_ex_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = IDirectInput7::new(ctx);
            let riid = iid(ctx, "IID_IDirectInputDevice7A");
            ctx.memory.write::<[u8; 16]>(
                GUID_AT,
                crate::dinput8::guid_bytes(&crate::dinput::GUID_SysKeyboard),
            );
            assert_eq!(
                IDirectInput7::CreateDeviceEx(ctx, di, GUID_AT, riid, 0, 0),
                E_POINTER
            );
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirectInput7::CreateDeviceEx(ctx, di, 0, riid, OUT, 0),
                E_POINTER
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(
                IDirectInput7::CreateDeviceEx(ctx, di, GUID_AT, riid, OUT, 0),
                DIERR_NOTINITIALIZED
            );
            assert_eq!(IDirectInput7::Initialize(ctx, di, INSTANCE, VERSION), DI_OK);
            assert_eq!(
                IDirectInput7::CreateDeviceEx(ctx, di, GUID_AT, riid, OUT, 0),
                DI_OK
            );
            let dev = ctx.memory.read::<u32>(OUT);
            assert_ne!(dev, 0);
            assert!(crate::dinput::is_legacy(dev), "DIDEVTYPE_* types");
            // QueryInterface: the DirectInput 1-7 interfaces, not IDirectInput8 (E_NOINTERFACE,
            // *out NULL).
            let riid = iid(ctx, "IID_IDirectInput2A");
            assert_eq!(IDirectInput7::QueryInterface(ctx, di, riid, OUT), DI_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), di);
            let riid = iid(ctx, "IID_IDirectInput8A");
            assert_eq!(
                IDirectInput7::QueryInterface(ctx, di, riid, OUT),
                DIERR_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            // Initialize keeps its first version; FindDevice is Wine's DI_OK stub.
            assert_eq!(IDirectInput7::Initialize(ctx, di, INSTANCE, 0x500), DI_OK);
            assert_eq!(IDirectInput7::FindDevice(ctx, di, GUID_AT, 0, 0), DI_OK);
        },
    );
}

/// Without "dynamic dinput7" and "dinput8" in the layout (no addresses for the methods), the
/// refusal is DIERR_NOINTERFACE, logged, never a vtable of nothing or a panic.
#[test]
fn create_ex_refused_without_the_opt_in() {
    in_own_process(
        concat!(module_path!(), "::create_ex_refused_without_the_opt_in"),
        || {
            let what = "DirectInputCreateEx without \"dynamic dinput7\" and \"dynamic dinput8\" in the layout";
            let count = || -> u64 {
                crate::faked::snapshot()
                    .into_iter()
                    .filter(|(_, a, w, _)| *a == "dinput" && w.starts_with(what))
                    .map(|(_, _, _, n)| n)
                    .sum()
            };
            let mut ctx = bare();
            let ctx = &mut ctx;
            // dinput7's methods only: the devices' (dinput8) are missing.
            for (i, m) in IDirectInput7::EXPORTS.iter().enumerate() {
                crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
            }
            let riid = iid(ctx, "IID_IDirectInput7A");
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            let before = count();
            assert_eq!(
                create_ex(ctx, INSTANCE, VERSION, riid, OUT, 0),
                DIERR_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0xdead_beef);
            assert_eq!(count() - before, 1);
        },
    );
}

/// The faked-feature count of dinput entries starting `what`.
fn faked_count(what: &str) -> u64 {
    crate::faked::snapshot()
        .into_iter()
        .filter(|(_, a, w, _)| *a == "dinput" && w.starts_with(what))
        .map(|(_, _, _, n)| n)
        .sum()
}

/// An initialized IDirectInput7 object over `setup()`.
fn initialized(ctx: &mut Context) -> u32 {
    let di = IDirectInput7::new(ctx);
    assert_eq!(IDirectInput7::Initialize(ctx, di, INSTANCE, VERSION), DI_OK);
    di
}

fn write_guid(ctx: &mut Context, g: &crate::ddraw::GUID) -> u32 {
    ctx.memory
        .write::<[u8; 16]>(GUID_AT, crate::dinput8::guid_bytes(g));
    GUID_AT
}

/// A GUID that names no device (Wine's tests' GUID_Unknown stand-in).
fn unknown_guid(ctx: &mut Context) -> u32 {
    ctx.memory.write::<[u8; 16]>(GUID_AT, [0x11; 16]);
    GUID_AT
}

/// Wine's tests/dinput.c test_EnumDevices: no callback, a type past DIDEVTYPE_JOYSTICK or an
/// unknown flag is DIERR_INVALIDPARAM (never a call through address 0); dinput.c
/// dinput7_EnumDevices: DIEDFL_INCLUDEHIDDEN is DirectInput 8's, refused; an object never
/// initialized DIERR_NOTINITIALIZED.
#[test]
fn enum_devices_refusals_as_wine() {
    in_own_process(
        concat!(module_path!(), "::enum_devices_refusals_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let fresh = IDirectInput7::new(ctx);
            assert_eq!(
                IDirectInput7::EnumDevices(ctx, fresh, 0, 0xdead_beef, 0, 0),
                DIERR_NOTINITIALIZED
            );
            let di = initialized(ctx);
            let rows: &[(u32, u32, u32)] = &[
                (0, 0, 0),
                (0, 0, !0),
                (0xdead_beef, 0, 0),
                (0xdead_beef, 0, !0),
                (0xdead_beef, 0xdead_beef, 0),
                (0xdead_beef, 0xdead_beef, !0),
                (5, 0xdead_beef, 0),
                (0, 0xdead_beef, 0x0004_0000),
            ];
            // DIEDFL_FORCEFEEDBACK: no force-feedback device, so no callback (the callback
            // address is no code: a call would fail the test).
            assert_eq!(
                IDirectInput7::EnumDevices(ctx, di, 0, 0xdead_beef, 0, 0x100),
                DI_OK
            );
            // DirectInput 8's own EnumDevices filters the same way (Wine's try_enum_device).
            assert_eq!(
                crate::dinput8::IDirectInput8::EnumDevices(
                    ctx,
                    di,
                    0,
                    0xdead_beef,
                    0.into(),
                    0x100
                ),
                DI_OK
            );
            for &(ty, cb, flags) in rows {
                assert_eq!(
                    IDirectInput7::EnumDevices(ctx, di, ty, cb, 0, flags),
                    DIERR_INVALIDPARAM,
                    "type {ty:#x} callback {cb:#x} flags {flags:#x}"
                );
            }
        },
    );
}

/// dinput7_CreateDeviceEx then dinput_device_QueryInterface: an IID that is no device
/// interface is E_NOINTERFACE with *out NULL; IDirectInputDevice8A and IUnknown are answered.
#[test]
fn create_device_ex_refuses_other_iids() {
    in_own_process(
        concat!(module_path!(), "::create_device_ex_refuses_other_iids"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = initialized(ctx);
            let devices = || crate::dinput::lock().devices.len();
            let before = devices();
            for name in [
                "IID_IDirectInput7A",
                "IID_IDirectInputEffect",
                "IID_IClassFactory",
            ] {
                let riid = iid(ctx, name);
                let g = write_guid(ctx, &crate::dinput::GUID_SysKeyboard);
                ctx.memory.write::<u32>(OUT, 0xdead_beef);
                assert_eq!(
                    IDirectInput7::CreateDeviceEx(ctx, di, g, riid, OUT, 0),
                    DIERR_NOINTERFACE,
                    "{name}"
                );
                assert_eq!(ctx.memory.read::<u32>(OUT), 0, "{name}");
                assert_eq!(devices(), before, "{name}: the device made is released");
            }
            // An unknown GUID is still DIERR_DEVICENOTREG (the device is made first).
            let riid = iid(ctx, "IID_IDirectInput7A");
            let g = unknown_guid(ctx);
            assert_eq!(
                IDirectInput7::CreateDeviceEx(ctx, di, g, riid, OUT, 0),
                crate::dinput::DIERR_DEVICENOTREG
            );
            for name in ["IID_IDirectInputDevice8A", "IID_IUnknown"] {
                let riid = iid(ctx, name);
                let g = write_guid(ctx, &crate::dinput::GUID_SysMouse);
                assert_eq!(
                    IDirectInput7::CreateDeviceEx(ctx, di, g, riid, OUT, 0),
                    DI_OK,
                    "{name}"
                );
                let dev = ctx.memory.read::<u32>(OUT);
                assert_ne!(dev, 0);
                assert_eq!(crate::dinput8::IDirectInputDevice8::Release(ctx, dev), 0);
            }
        },
    );
}

/// Wine's tests/dinput.c test_GetDeviceStatus and dinput.c dinput7_GetDeviceStatus: NULL is
/// E_POINTER; never initialized DIERR_NOTINITIALIZED; GUID_Unknown DIERR_DEVICENOTREG (the
/// test's todo_wine row: Windows' answer; Wine gives DI_NOTATTACHED); the system mouse DI_OK.
#[test]
fn get_device_status_as_wine() {
    in_own_process(
        concat!(module_path!(), "::get_device_status_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let fresh = IDirectInput7::new(ctx);
            let g = write_guid(ctx, &crate::dinput::GUID_SysMouse);
            assert_eq!(
                IDirectInput7::GetDeviceStatus(ctx, fresh, g),
                DIERR_NOTINITIALIZED
            );
            let di = initialized(ctx);
            assert_eq!(IDirectInput7::GetDeviceStatus(ctx, di, 0), E_POINTER);
            let g = unknown_guid(ctx);
            assert_eq!(
                IDirectInput7::GetDeviceStatus(ctx, di, g),
                crate::dinput::DIERR_DEVICENOTREG
            );
            let g = write_guid(ctx, &crate::dinput::GUID_SysMouse);
            let devices = || crate::dinput::lock().devices.len();
            let before = devices();
            assert_eq!(IDirectInput7::GetDeviceStatus(ctx, di, g), DI_OK);
            assert_eq!(devices(), before, "no device made to answer");
        },
    );
}

/// Wine's tests/dinput.c test_CreateDevice: a NULL out is E_POINTER (never a write to address
/// 0) whatever the GUID; a NULL GUID E_POINTER with *out NULL; an unknown one
/// DIERR_DEVICENOTREG with *out NULL; the mouse DI_OK, its one reference released to 0.
#[test]
fn create_device_as_wine() {
    in_own_process(concat!(module_path!(), "::create_device_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let di = initialized(ctx);
        ctx.memory.write::<u32>(0, 0x5a5a_5a5a);
        assert_eq!(IDirectInput7::CreateDevice(ctx, di, 0, 0, 0), E_POINTER);
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(IDirectInput7::CreateDevice(ctx, di, 0, OUT, 0), E_POINTER);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        let g = unknown_guid(ctx);
        assert_eq!(IDirectInput7::CreateDevice(ctx, di, g, 0, 0), E_POINTER);
        ctx.memory.write::<u32>(OUT, 0xdead_beef);
        assert_eq!(
            IDirectInput7::CreateDevice(ctx, di, g, OUT, 0),
            crate::dinput::DIERR_DEVICENOTREG
        );
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        let g = write_guid(ctx, &crate::dinput::GUID_SysMouse);
        assert_eq!(IDirectInput7::CreateDevice(ctx, di, g, 0, 0), E_POINTER);
        assert_eq!(
            ctx.memory.read::<u32>(0),
            0x5a5a_5a5a,
            "nothing written at 0"
        );
        assert_eq!(IDirectInput7::CreateDevice(ctx, di, g, OUT, 0), DI_OK);
        let dev = ctx.memory.read::<u32>(OUT);
        assert_ne!(dev, 0);
        assert_eq!(crate::dinput8::IDirectInputDevice8::Release(ctx, dev), 0);
        assert_eq!(IDirectInput7::Release(ctx, di), 0);
    });
}

/// Wine's tests/dinput.c test_RunControlPanel: flags are DIERR_INVALIDPARAM; an owner that is
/// no window E_HANDLE, before the flags.
#[test]
fn run_control_panel_as_wine() {
    in_own_process(
        concat!(module_path!(), "::run_control_panel_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = initialized(ctx);
            assert_eq!(
                IDirectInput7::RunControlPanel(ctx, di, 0, !0),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInput7::RunControlPanel(ctx, di, 0xdead_beef, 0),
                E_HANDLE
            );
            assert_eq!(
                IDirectInput7::RunControlPanel(ctx, di, 0xdead_beef, !0),
                E_HANDLE
            );
        },
    );
}

/// QueryInterface(IID_IDirectInputJoyConfig8) on a DirectInput 7 object: E_NOINTERFACE, *out
/// NULL, as Windows answers (Wine's tests/dinput.c test_QueryInterface, todo_wine_if(i == 2);
/// Wine hands out its JoyConfig8 interface).
#[test]
fn query_interface_joyconfig8_refused_as_windows() {
    in_own_process(
        concat!(
            module_path!(),
            "::query_interface_joyconfig8_refused_as_windows"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = initialized(ctx);
            let riid = iid(ctx, "IID_IDirectInputJoyConfig8");
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirectInput7::QueryInterface(ctx, di, riid, OUT),
                DIERR_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        },
    );
}

/// Wine's dinput.c DirectInputCreateA is DirectInputCreateEx with IID_IDirectInput7A: with the
/// "dynamic dinput7" opt-in it gives the IDirectInput7 object (test_DirectInputCreate's rows,
/// version 0x700), whose QueryInterface(IID_IDirectInput7A) + CreateDeviceEx make a device.
#[test]
fn direct_input_create_a_with_the_opt_in() {
    in_own_process(
        concat!(module_path!(), "::direct_input_create_a_with_the_opt_in"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let v = VERSION;
            let rows: &[(u32, u32, bool, u32)] = &[
                (0, 0, false, E_POINTER),
                (0, 0, true, DIERR_INVALIDPARAM),
                (0, v, false, E_POINTER),
                (0, v, true, DIERR_INVALIDPARAM),
                (0, v - 1, true, DIERR_INVALIDPARAM),
                (0, v + 1, true, DIERR_INVALIDPARAM),
                (INSTANCE, 0, false, E_POINTER),
                (INSTANCE, 0, true, DIERR_NOTINITIALIZED),
                (INSTANCE, v, false, E_POINTER),
                (INSTANCE, v - 1, true, DIERR_BETADIRECTINPUTVERSION),
                (INSTANCE, v + 1, true, DIERR_OLDDIRECTINPUTVERSION),
            ];
            for (i, &(hinst, version, out, hr)) in rows.iter().enumerate() {
                ctx.memory.write::<u32>(OUT, 0xdead_beef);
                let p = if out { OUT } else { 0 };
                assert_eq!(
                    crate::dinput::DirectInputCreateA(ctx, hinst, version, p, 0),
                    hr,
                    "row {i}"
                );
                let want = if out { 0 } else { 0xdead_beef };
                assert_eq!(ctx.memory.read::<u32>(OUT), want, "row {i}");
            }
            // DirectInput 3 without an instance: DI_OK on Windows (test_DirectInputCreate rows
            // with version 0x300; Wine: DIERR_INVALIDPARAM, todo_wine).
            assert_eq!(
                crate::dinput::DirectInputCreateA(ctx, 0, 0x300, OUT, 0),
                DI_OK
            );
            assert_ne!(ctx.memory.read::<u32>(OUT), 0);
            // An outer object: DI_OK, *out NULL.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                crate::dinput::DirectInputCreateA(ctx, INSTANCE, v, OUT, OUTER),
                DI_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(
                crate::dinput::DirectInputCreateA(ctx, INSTANCE, v, OUT, 0),
                DI_OK
            );
            let di = ctx.memory.read::<u32>(OUT);
            assert_eq!(ctx.memory.read::<u32>(di), unsafe {
                *std::ptr::addr_of!(IDirectInput7::VTABLE)
            });
            let riid = iid(ctx, "IID_IDirectInput7A");
            const DI7: u32 = 0x2060;
            assert_eq!(IDirectInput7::QueryInterface(ctx, di, riid, DI7), DI_OK);
            let di7 = ctx.memory.read::<u32>(DI7);
            let riid = iid(ctx, "IID_IDirectInputDevice7A");
            let g = write_guid(ctx, &crate::dinput::GUID_SysKeyboard);
            assert_eq!(
                IDirectInput7::CreateDeviceEx(ctx, di7, g, riid, OUT, 0),
                DI_OK
            );
            assert_ne!(ctx.memory.read::<u32>(OUT), 0);
        },
    );
}

/// Without the opt-in, DirectInputCreateA hands out dinput.rs's object as before: DI_OK, not
/// an IDirectInput7, and no DirectInputCreateEx refusal logged.
#[test]
fn direct_input_create_a_without_the_opt_in() {
    in_own_process(
        concat!(module_path!(), "::direct_input_create_a_without_the_opt_in"),
        || {
            let mut ctx = bare();
            let ctx = &mut ctx;
            for (i, m) in crate::dinput8::IDirectInput8::EXPORTS.iter().enumerate() {
                crate::kernel32::register_export("dinput8", m, 0x300 + i as u32);
            }
            let what = "DirectInputCreateEx without";
            let before = faked_count(what);
            ctx.memory.write::<u32>(OUT, 0);
            assert_eq!(crate::dinput::DirectInputCreateA(ctx, 0, 0, OUT, 0), DI_OK);
            let di = ctx.memory.read::<u32>(OUT);
            assert_ne!(di, 0);
            assert_eq!(ctx.memory.read::<u32>(di), unsafe {
                *std::ptr::addr_of!(crate::dinput8::IDirectInput8::VTABLE)
            });
            assert_eq!(faked_count(what), before);
        },
    );
}
