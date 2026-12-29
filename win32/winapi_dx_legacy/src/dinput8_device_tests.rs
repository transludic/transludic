//! IDirectInput8A and IDirectInputDevice8A methods Crysis needs, for the system keyboard and
//! mouse. Expected values ported from Wine's dlls/dinput/tests/dinput.c (test_Initialize(0x800),
//! test_RunControlPanel, test_EnumDevicesBySemantics) and tests/device8.c (test_sys_keyboard,
//! test_sys_keyboard_action_format), and from device.c/ansi.c where no test covers a method
//! (the force-feedback methods on a device without force feedback, the FIXME stubs' returns).

use super::*;
use crate::test_util::{CALLBACK_2, CALLBACK_5, ON_CALLBACK, context_with, in_own_process};
use std::{cell::RefCell, rc::Rc};

const DI_OK: u32 = 0;
const DI_NOEFFECT: u32 = 1;
const DI_SETTINGSNOTSAVED: u32 = 0x0b;
const E_POINTER: u32 = 0x8000_4003;
const E_HANDLE: u32 = 0x8007_0006;
const DIERR_INVALIDPARAM: u32 = 0x8007_0057;
const DIERR_UNSUPPORTED: u32 = 0x8000_4001;
const DIERR_DEVICENOTREG: u32 = 0x8004_0154;
const DIERR_NOTACQUIRED: u32 = 0x8007_000c;
const DIERR_NOTINITIALIZED: u32 = 0x8007_0015;
const DIERR_BETADIRECTINPUTVERSION: u32 = 0x8007_0481;
const DIERR_OLDDIRECTINPUTVERSION: u32 = 0x8007_047e;

const GUID_AT: u32 = 0x2000;
const OUT: u32 = 0x2020;
const BUF: u32 = 0x3000; // 0x400 bytes of scratch
const FORMAT: u32 = 0x3400; // DIACTIONFORMATA
const ACTIONS: u32 = 0x3600; // DIACTIONA[2]
const INSTANCE: u32 = 0x40_0000;

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, 0xf_0000);
    for (i, m) in IDirectInput8::EXPORTS.iter().enumerate() {
        crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
    }
    for (i, m) in IDirectInputDevice8::EXPORTS.iter().enumerate() {
        crate::kernel32::register_export(DLL, m, 0x200 + i as u32);
    }
    ctx
}

fn device(ctx: &mut Context, kind: DeviceKind) -> (u32, u32) {
    let di = IDirectInput8::new(ctx);
    let g = match kind {
        DeviceKind::Keyboard => &GUID_SysKeyboard,
        DeviceKind::Mouse => &GUID_SysMouse,
    };
    ctx.memory.write::<[u8; 16]>(GUID_AT, guid_bytes(g));
    assert_eq!(IDirectInput8::CreateDevice(ctx, di, GUID_AT, OUT, 0), DI_OK);
    (di, ctx.memory.read::<u32>(OUT))
}

/// Records each callback's arguments; answers DIENUM_CONTINUE.
fn record() -> Rc<RefCell<Vec<(u32, [u32; 5])>>> {
    let calls: Rc<RefCell<Vec<(u32, [u32; 5])>>> = Default::default();
    let c = calls.clone();
    ON_CALLBACK.with(|cb| {
        *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, args| {
            c.borrow_mut().push((addr, args));
            ctx.cpu.regs.eax = 1;
        }))
    });
    calls
}

#[test]
fn dinput8_initialize_run_control_panel_find_configure() {
    in_own_process(
        concat!(
            module_path!(),
            "::dinput8_initialize_run_control_panel_find_configure"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = IDirectInput8::new(ctx);
            // tests/dinput.c test_Initialize(0x800).
            assert_eq!(IDirectInput8::Initialize(ctx, di, 0, 0), DIERR_INVALIDPARAM);
            assert_eq!(
                IDirectInput8::Initialize(ctx, di, 0, 0x800),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInput8::Initialize(ctx, di, INSTANCE, 0),
                DIERR_NOTINITIALIZED
            );
            assert_eq!(
                IDirectInput8::Initialize(ctx, di, INSTANCE, 0x7ff),
                DIERR_BETADIRECTINPUTVERSION
            );
            assert_eq!(
                IDirectInput8::Initialize(ctx, di, INSTANCE, 0x801),
                DIERR_OLDDIRECTINPUTVERSION
            );
            assert_eq!(IDirectInput8::Initialize(ctx, di, INSTANCE, 0x800), DI_OK);
            // tests/dinput.c test_RunControlPanel.
            assert_eq!(
                IDirectInput8::RunControlPanel(ctx, di, 0, !0),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInput8::RunControlPanel(ctx, di, 0xdead_beef, 0),
                E_HANDLE
            );
            // dinput.c dinput7_FindDevice / config.c _configure_devices: DI_OK.
            assert_eq!(IDirectInput8::FindDevice(ctx, di, GUID_AT, BUF, OUT), DI_OK);
            assert_eq!(
                IDirectInput8::ConfigureDevices(ctx, di, 0, BUF, 0, 0),
                DI_OK
            );
            assert_eq!(
                IDirectInput8::ConfigureDevices(ctx, di, 0, 0, 0, 0),
                DIERR_INVALIDPARAM
            );
            // QueryInterface for IDirectInput8A: itself, one more reference.
            let (_, g, _) = crate::iids::KNOWN
                .iter()
                .find(|(n, _, _)| *n == "IID_IDirectInput8A")
                .expect("IID_IDirectInput8A");
            ctx.memory.write::<[u8; 16]>(GUID_AT, *g);
            assert_eq!(IDirectInput8::QueryInterface(ctx, di, GUID_AT, OUT), DI_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), di);
            assert_eq!(IDirectInput8::Release(ctx, di), 1);
        },
    );
}

#[test]
fn device_force_feedback_and_stub_methods() {
    in_own_process(
        concat!(module_path!(), "::device_force_feedback_and_stub_methods"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_, dev) = device(ctx, DeviceKind::Keyboard);
            let calls = record();
            // device.c dinput_device_CreateEffect.
            assert_eq!(
                IDirectInputDevice8::CreateEffect(ctx, dev, GUID_AT, 0, 0, 0),
                E_POINTER
            );
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirectInputDevice8::CreateEffect(ctx, dev, GUID_AT, 0, OUT, 0),
                DIERR_UNSUPPORTED
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            // ansi.c dinput_device_a_EnumEffects / device.c dinput_device_EnumEffects.
            assert_eq!(
                IDirectInputDevice8::EnumEffects(ctx, dev, 0, 0, 0),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInputDevice8::EnumEffects(ctx, dev, CALLBACK_2, 0, 0),
                DI_OK
            );
            // ansi.c dinput_device_a_GetEffectInfo.
            assert_eq!(
                IDirectInputDevice8::GetEffectInfo(ctx, dev, 0, GUID_AT),
                E_POINTER
            );
            ctx.memory.write::<u32>(BUF, 0);
            assert_eq!(
                IDirectInputDevice8::GetEffectInfo(ctx, dev, BUF, GUID_AT),
                DIERR_INVALIDPARAM
            );
            ctx.memory.write::<u32>(BUF, 292);
            ctx.memory.write::<u32>(BUF + 20, 0x1234);
            assert_eq!(
                IDirectInputDevice8::GetEffectInfo(ctx, dev, BUF, GUID_AT),
                DIERR_DEVICENOTREG
            );
            assert_eq!(
                ctx.memory.read::<u32>(BUF + 20),
                0,
                "the empty info is copied back"
            );
            // device.c dinput_device_GetForceFeedbackState / SendForceFeedbackCommand.
            assert_eq!(
                IDirectInputDevice8::GetForceFeedbackState(ctx, dev, 0),
                E_POINTER
            );
            ctx.memory.write::<u32>(OUT, 7);
            assert_eq!(
                IDirectInputDevice8::GetForceFeedbackState(ctx, dev, OUT),
                DIERR_UNSUPPORTED
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(
                IDirectInputDevice8::SendForceFeedbackCommand(ctx, dev, 0x40),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInputDevice8::SendForceFeedbackCommand(ctx, dev, 0),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInputDevice8::SendForceFeedbackCommand(ctx, dev, 1),
                DIERR_UNSUPPORTED
            );
            // device.c dinput_device_EnumCreatedEffectObjects.
            assert_eq!(
                IDirectInputDevice8::EnumCreatedEffectObjects(ctx, dev, 0, 0, 0),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInputDevice8::EnumCreatedEffectObjects(ctx, dev, CALLBACK_2, 0, 1),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInputDevice8::EnumCreatedEffectObjects(ctx, dev, CALLBACK_2, 0, 0),
                DI_OK
            );
            assert!(
                calls.borrow().is_empty(),
                "no effects to list: {:?}",
                calls.borrow()
            );
            // FIXME stubs: Escape DIERR_UNSUPPORTED, the others DI_OK.
            assert_eq!(
                IDirectInputDevice8::Escape(ctx, dev, BUF),
                DIERR_UNSUPPORTED
            );
            assert_eq!(
                IDirectInputDevice8::SendDeviceData(ctx, dev, 16, BUF, OUT, 0),
                DI_OK
            );
            assert_eq!(
                IDirectInputDevice8::EnumEffectsInFile(ctx, dev, BUF, CALLBACK_2, 0, 0),
                DI_OK
            );
            assert_eq!(
                IDirectInputDevice8::WriteEffectToFile(ctx, dev, BUF, 0, 0, 0),
                DI_OK
            );
            assert_eq!(IDirectInputDevice8::RunControlPanel(ctx, dev, 0, 0), DI_OK);
            assert_eq!(
                IDirectInputDevice8::Initialize(ctx, dev, INSTANCE, 0x800, GUID_AT),
                DI_OK
            );
            // ansi.c dinput_device_a_GetImageInfo.
            assert_eq!(IDirectInputDevice8::GetImageInfo(ctx, dev, 0), E_POINTER);
            ctx.memory.write::<[u32; 2]>(BUF, [36, 0]);
            assert_eq!(
                IDirectInputDevice8::GetImageInfo(ctx, dev, BUF),
                DIERR_INVALIDPARAM
            );
            ctx.memory
                .write::<[u32; 9]>(BUF, [36, 352, 9, 9, 9, 9, 0, 9, 0]);
            assert_eq!(IDirectInputDevice8::GetImageInfo(ctx, dev, BUF), DI_OK);
            assert_eq!(ctx.memory.read::<[u32; 6]>(BUF + 8), [0; 6]);
            assert_eq!(IDirectInputDevice8::AddRef(ctx, dev), 2);
        },
    );
}

#[test]
fn keyboard_poll_acquire_cooperative_level() {
    in_own_process(
        concat!(module_path!(), "::keyboard_poll_acquire_cooperative_level"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_, dev) = device(ctx, DeviceKind::Keyboard);
            // device.c dinput_device_Poll: not acquired.
            assert_eq!(IDirectInputDevice8::Poll(ctx, dev), DIERR_NOTACQUIRED);
            assert_eq!(
                IDirectInputDevice8::GetDeviceState(ctx, dev, 256, BUF),
                DIERR_NOTACQUIRED
            );
            // tests/device8.c test_sys_keyboard.
            assert_eq!(
                IDirectInputDevice8::SetCooperativeLevel(ctx, dev, 0, 4),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInputDevice8::SetCooperativeLevel(ctx, dev, 0, 5),
                E_HANDLE
            );
            assert_eq!(
                IDirectInputDevice8::SetCooperativeLevel(ctx, dev, 0xdead_beef, 6),
                E_HANDLE
            );
            assert_eq!(
                IDirectInputDevice8::SetCooperativeLevel(ctx, dev, 0, 3 | 8),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInputDevice8::SetCooperativeLevel(ctx, dev, 0, 2 | 8),
                DI_OK
            );
            ctx.memory.write::<[u32; 6]>(BUF, [24, 16, 2, 256, 0, 0]);
            assert_eq!(IDirectInputDevice8::SetDataFormat(ctx, dev, BUF), DI_OK);
            assert_eq!(
                IDirectInputDevice8::SetEventNotification(ctx, dev, 0),
                DI_OK
            );
            // DIPROP_BUFFERSIZE (MAKEDIPROP(1)): DIPROPDWORD {20, 16, 0, DIPH_DEVICE, 16}.
            ctx.memory
                .write::<[u32; 5]>(BUF + 0x100, [20, 16, 0, 0, 16]);
            assert_eq!(
                IDirectInputDevice8::SetProperty(ctx, dev, 1, BUF + 0x100),
                DI_OK
            );
            assert_eq!(IDirectInputDevice8::Acquire(ctx, dev), DI_OK);
            // Acquired: device.c:1773 returns keyboard.c:232-236 keyboard_poll's DI_OK; its
            // state reads.
            assert_eq!(IDirectInputDevice8::Poll(ctx, dev), DI_OK);
            assert_eq!(
                IDirectInputDevice8::GetDeviceState(ctx, dev, 256, BUF),
                DI_OK
            );
            assert_eq!(
                IDirectInputDevice8::SetCooperativeLevel(ctx, dev, 0, 2 | 8),
                0x8007_00aa
            );
            assert_eq!(IDirectInputDevice8::Unacquire(ctx, dev), DI_OK);
            assert_eq!(IDirectInputDevice8::Unacquire(ctx, dev), DI_NOEFFECT);
            ctx.memory.write::<u32>(OUT, 1);
            assert_eq!(
                IDirectInputDevice8::GetDeviceData(ctx, dev, 16, BUF, OUT, 0),
                DIERR_NOTACQUIRED
            );
        },
    );
}

/// The desktop window is a window: SetCooperativeLevel(GetDesktopWindow()) succeeds on the
/// keyboard and the mouse (device.c:570 IsWindow passes it; tests/device8.c test_sys_mouse and
/// test_sys_keyboard accept any real window), and IDirectInput8::RunControlPanel takes it as
/// owner (tests/dinput.c test_RunControlPanel: S_OK for GetDesktopWindow(), so with flags ~0
/// the flags check answers, DIERR_INVALIDPARAM, not E_HANDLE). An acquired mouse polls DI_OK
/// (mouse.c:336-342 mouse_poll through device.c:1773).
#[test]
fn desktop_window_cooperative_level_and_mouse_poll() {
    in_own_process(
        concat!(
            module_path!(),
            "::desktop_window_cooperative_level_and_mouse_poll"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let desktop = crate::user32::GetDesktopWindow(ctx).to_raw();
            let (di, kbd) = device(ctx, DeviceKind::Keyboard);
            // DISCL_NONEXCLUSIVE|DISCL_FOREGROUND, DISCL_NONEXCLUSIVE|DISCL_BACKGROUND,
            // DISCL_EXCLUSIVE|DISCL_FOREGROUND.
            for flags in [2 | 4, 2 | 8, 1 | 4] {
                assert_eq!(
                    IDirectInputDevice8::SetCooperativeLevel(ctx, kbd, desktop, flags),
                    DI_OK,
                    "keyboard {flags:#x}"
                );
            }
            // DISCL_EXCLUSIVE|DISCL_BACKGROUND on the system keyboard: device.c:574-576.
            assert_eq!(
                IDirectInputDevice8::SetCooperativeLevel(ctx, kbd, desktop, 1 | 8),
                DIERR_UNSUPPORTED
            );
            assert_eq!(
                IDirectInput8::RunControlPanel(ctx, di, desktop, !0),
                DIERR_INVALIDPARAM
            );
            let (_, mouse) = device(ctx, DeviceKind::Mouse);
            assert_eq!(
                IDirectInputDevice8::SetCooperativeLevel(ctx, mouse, desktop, 2 | 4),
                DI_OK
            );
            ctx.memory.write::<[u32; 6]>(BUF, [24, 16, 2, 16, 0, 0]);
            assert_eq!(IDirectInputDevice8::SetDataFormat(ctx, mouse, BUF), DI_OK);
            assert_eq!(IDirectInputDevice8::Acquire(ctx, mouse), DI_OK);
            assert_eq!(IDirectInputDevice8::Poll(ctx, mouse), DI_OK);
        },
    );
}

/// DIACTIONFORMATA with the two actions of tests/device8.c test_sys_keyboard_action_format.
fn keyboard_actions(ctx: &mut Context) {
    let mut f = [0u8; 328];
    for (i, v) in [328u32, 40, 8, 2, ACTIONS].iter().enumerate() {
        f[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
    }
    f[36..40].copy_from_slice(&0x0100_0000u32.to_le_bytes()); // dwGenre
    ctx.memory.write::<[u8; 328]>(FORMAT, f);
    // {uAppData 1, dwSemantic, dwFlags}: DIK_UP (0xc8) with DIA_APPNOMAP, DIK_NUMPAD8 (0x48).
    ctx.memory
        .write::<[u32; 10]>(ACTIONS, [1, 0x8100_04c8, 4, 0, 0, 0, 0, 0, 0, 0]);
    ctx.memory
        .write::<[u32; 10]>(ACTIONS + 40, [1, 0x8100_0448, 0, 0, 0, 0, 0, 0, 0, 0]);
}

#[test]
fn keyboard_action_format_as_wine() {
    in_own_process(
        concat!(module_path!(), "::keyboard_action_format_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_, dev) = device(ctx, DeviceKind::Keyboard);
            assert_eq!(
                IDirectInputDevice8::BuildActionMap(ctx, dev, 0, 0, 2),
                E_POINTER
            );
            assert_eq!(
                IDirectInputDevice8::SetActionMap(ctx, dev, 0, 0, 0),
                E_POINTER
            );
            keyboard_actions(ctx);
            ctx.memory.write::<u32>(FORMAT, 300);
            assert_eq!(
                IDirectInputDevice8::BuildActionMap(ctx, dev, FORMAT, 0, 2),
                DIERR_INVALIDPARAM
            );
            keyboard_actions(ctx);
            assert_eq!(
                IDirectInputDevice8::BuildActionMap(ctx, dev, FORMAT, 0, 3),
                DIERR_INVALIDPARAM
            );
            assert_eq!(
                IDirectInputDevice8::SetActionMap(ctx, dev, FORMAT, 0, 3),
                DIERR_INVALIDPARAM
            );
            ctx.memory.write::<u32>(FORMAT + 8, 4); // dwDataSize != dwNumActions * 4
            assert_eq!(
                IDirectInputDevice8::BuildActionMap(ctx, dev, FORMAT, 0, 2),
                DIERR_INVALIDPARAM
            );
            keyboard_actions(ctx);
            // tests/device8.c test_sys_keyboard_action_format.
            assert_eq!(
                IDirectInputDevice8::BuildActionMap(ctx, dev, FORMAT, 0, 2),
                DI_OK
            );
            let kbd = guid_bytes(&GUID_SysKeyboard);
            for (i, id) in [(0u32, 0xc804u32), (1, 0x4804)] {
                let a = ACTIONS + 40 * i;
                assert_eq!(ctx.memory.read::<u32>(a + 8), 0, "action {i} dwFlags");
                assert_eq!(
                    ctx.memory.read::<[u8; 16]>(a + 16),
                    kbd,
                    "action {i} guidInstance"
                );
                assert_eq!(ctx.memory.read::<u32>(a + 32), id, "action {i} dwObjID");
                assert_eq!(
                    ctx.memory.read::<u32>(a + 36),
                    0x20,
                    "action {i} dwHow DIAH_DEFAULT"
                );
            }
            assert_eq!(
                IDirectInputDevice8::SetActionMap(ctx, dev, FORMAT, 0, 2),
                DI_SETTINGSNOTSAVED
            );
            assert_eq!(
                IDirectInputDevice8::SetActionMap(ctx, dev, FORMAT, 0, 0),
                DI_OK
            );
            // The mouse answers no keyboard semantic.
            let (_, mouse) = device(ctx, DeviceKind::Mouse);
            keyboard_actions(ctx);
            assert_eq!(
                IDirectInputDevice8::BuildActionMap(ctx, mouse, FORMAT, 0, 2),
                DI_NOEFFECT
            );
            assert_eq!(
                IDirectInputDevice8::SetActionMap(ctx, mouse, FORMAT, 0, 0),
                DI_NOEFFECT
            );
        },
    );
}

#[test]
fn enum_devices_by_semantics_as_wine() {
    in_own_process(
        concat!(module_path!(), "::enum_devices_by_semantics_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = IDirectInput8::new(ctx);
            keyboard_actions(ctx);
            assert_eq!(
                IDirectInput8::EnumDevicesBySemantics(ctx, di, 0, FORMAT, 0, 0.into(), 0),
                DIERR_INVALIDPARAM
            );
            let calls = record();
            // tests/dinput.c test_EnumDevicesBySemantics: flags 0 lists the keyboard and the mouse;
            // force feedback neither; THISUSER none (no device has a user); AVAILABLEDEVICES both.
            for (flags, n) in [
                (0u32, 2usize),
                (0x100, 0),
                (0x10, 0),
                (0x1000, 2),
                (0x1010, 2),
            ] {
                calls.borrow_mut().clear();
                assert_eq!(
                    IDirectInput8::EnumDevicesBySemantics(
                        ctx,
                        di,
                        0,
                        FORMAT,
                        CALLBACK_5,
                        0x77.into(),
                        flags
                    ),
                    DI_OK
                );
                let got = calls.borrow();
                assert_eq!(got.len(), n, "flags {flags:#x}");
                for (k, (addr, args)) in got.iter().enumerate() {
                    assert_eq!(*addr, CALLBACK_5);
                    assert_eq!(args[3], (n - 1 - k) as u32, "remaining");
                    assert_eq!(args[4], 0x77, "pvRef");
                }
                if n == 2 {
                    // DIEDBS_MAPPEDPRI1 for the keyboard, which answers the actions; not the mouse.
                    assert_eq!((got[0].1[2], got[1].1[2]), (1, 0), "flags {flags:#x}");
                }
            }
        },
    );
}
