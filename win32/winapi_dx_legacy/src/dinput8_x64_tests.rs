//! DirectInput 8 for a 64-bit program: out pointers, the structures with pointers in them and the
//! callbacks' values. Structure layouts are include/dinput.h's compiled for x64. Behaviour:
//! Wine's dlls/dinput/tests, named at each test.
//! Recorded runs of the 64-bit probes, in user32/testdata: doom_layouts.w64.wine.txt (sizes and
//! offsets) and dinput64.w64.wine.txt (probe dinput64.c).

use super::*;
use crate::test_util::{CALLBACK_64, ON_CALLBACK, call_win64, context_with, in_own_process};
use std::{cell::RefCell, rc::Rc};

const DI_OK: u32 = 0;
const DIERR_INVALIDPARAM: u32 = 0x8007_0057;
const DIERR_ACQUIRED: u32 = 0x8007_00aa;
const DIERR_UNSUPPORTED: u32 = 0x8000_4001;
const DIERR_NOTFOUND: u32 = 0x8007_0002;

const DIPH_DEVICE: u32 = 0;
const DIPH_BYOFFSET: u32 = 1;
const DIPH_BYID: u32 = 2;
const DIPH_BYUSAGE: u32 = 3;
const DIPROP_BUFFERSIZE: u64 = 1;
const DIPROP_APPDATA: u64 = 22;
const DIDFT_PSHBUTTON: u32 = 4;

const IID_AT: u32 = 0x2000;
const GUID_AT: u32 = 0x2020;
const OUT: u32 = 0x2040;
const FORMAT: u32 = 0x2100; // DIDATAFORMAT
const OBJECTS: u32 = 0x2200; // DIOBJECTDATAFORMAT[3]
const KEY_GUID_AT: u32 = 0x2300;
const PROP: u32 = 0x2340;
const COUNT: u32 = 0x2380;
const EVENTS: u32 = 0x2400; // DIDEVICEOBJECTDATA[8]
const ACTION_FORMAT: u32 = 0x2600; // DIACTIONFORMATA
const ACTIONS: u32 = 0x2800; // DIACTIONA[2]

const PV_REF: u64 = 0x1234_5678_9abc_def0;
const INSTANCE: u64 = 0x1_4000_0000;

/// DIK_SPACE, DIK_A, DIK_B and their virtual keys.
const KEYS: [(u8, u8); 3] = [(0x39, b' '), (0x1e, b'A'), (0x30, b'B')];

const LAYOUTS: &str = include_str!("../../winapi/src/user32/testdata/doom_layouts.w64.wine.txt");
const RECORDED: &str = include_str!("../../winapi/src/user32/testdata/dinput64.w64.wine.txt");

/// The number of the layouts' row "`name` <number>".
fn layout(name: &str) -> u32 {
    LAYOUTS
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.parse().ok())
        .unwrap_or_else(|| panic!("no row {name}"))
}

/// The field `key` of the recording's row `label`.
fn recorded(label: &str, key: &str) -> u32 {
    let value = RECORDED
        .lines()
        .find(|l| l.split(' ').next() == Some(label))
        .and_then(|l| {
            l.split(' ')
                .find_map(|f| f.strip_prefix(key)?.strip_prefix('='))
        })
        .unwrap_or_else(|| panic!("no {key} in row {label}"));
    match value.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).unwrap(),
        None => value.parse().unwrap(),
    }
}

/// The layouts this file's tests write and read are the recorded ones.
#[test]
fn the_layouts_are_the_recorded_ones() {
    for (row, value) in [
        ("DIDATAFORMAT size", 32),
        ("DIDATAFORMAT.rgodf at", 24),
        ("DIOBJECTDATAFORMAT size", 24),
        ("DIOBJECTDATAFORMAT.dwOfs at", 8),
        ("DIOBJECTDATAFORMAT.dwType at", 12),
        ("DIDEVICEOBJECTDATA size", 24),
        ("DIDEVICEOBJECTDATA.uAppData at", 16),
        ("DIPROPPOINTER size", 24),
        ("DIPROPPOINTER.uData at", 16),
        ("DIACTIONFORMATA size", 336),
        ("DIACTIONFORMATA.rgoAction at", 16),
        ("DIACTIONFORMATA.dwGenre at", 40),
        ("DIACTIONA size", 48),
        ("DIACTIONA.lptszActionName at", 16),
        ("DIACTIONA.guidInstance at", 24),
        ("DIACTIONA.dwObjID at", 40),
        ("DIACTIONA.dwHow at", 44),
        ("DIDEVICEIMAGEINFOHEADERA size", 40),
    ] {
        assert_eq!(layout(row), value, "{row}");
    }
}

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

/// DirectInput8Create(IID_IDirectInput8A) over an out pointer full of garbage.
fn create(ctx: &mut Context) -> u64 {
    let iid = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == "IID_IDirectInput8A")
        .unwrap()
        .1;
    ctx.memory.write::<[u8; 16]>(IID_AT, iid);
    ctx.memory.write::<u64>(OUT, 0xaaaa_aaaa_aaaa_aaaa);
    let args = [INSTANCE, 0x800, IID_AT.into(), OUT.into(), 0];
    assert_eq!(
        call_win64(ctx, DirectInput8Create_win64, &args) as u32,
        DI_OK
    );
    ctx.memory.read::<u64>(OUT)
}

fn create_device(ctx: &mut Context, di: u64, guid: &GUID) -> u64 {
    ctx.memory.write::<[u8; 16]>(GUID_AT, guid_bytes(guid));
    ctx.memory.write::<u64>(OUT, 0xaaaa_aaaa_aaaa_aaaa);
    let args = [di, GUID_AT.into(), OUT.into(), 0];
    let hr = call_win64(ctx, IDirectInput8::CreateDevice_win64, &args);
    assert_eq!(hr as u32, DI_OK);
    ctx.memory.read::<u64>(OUT)
}

/// The keyboard's DIDATAFORMAT for Space, A and B at offsets 0, 1 and 2.
fn set_data_format(ctx: &mut Context, device: u64) {
    let key = crate::dinput8::guid_bytes(&crate::ddraw::GUID((
        0x5572_8220,
        0xd33c,
        0x11cf,
        [0xbf, 0xc7, 0x44, 0x45, 0x53, 0x54, 0x00, 0x00],
    )));
    ctx.memory.write::<[u8; 16]>(KEY_GUID_AT, key);
    for (i, (dik, _)) in (0u32..).zip(KEYS) {
        let at = OBJECTS + 24 * i;
        ctx.memory.write::<u64>(at, KEY_GUID_AT.into());
        ctx.memory.write::<u32>(at + 8, i);
        ctx.memory
            .write::<u32>(at + 12, DIDFT_PSHBUTTON | (u32::from(dik) << 8));
        ctx.memory.write::<u64>(at + 16, 0); // dwFlags and padding
    }
    // dwSize, dwObjSize, dwFlags (DIDF_RELAXIS), dwDataSize, dwNumObjs; rgodf.
    ctx.memory
        .write::<[u32; 6]>(FORMAT, [32, 24, 2, 4, 3, 0xcccc_cccc]);
    ctx.memory.write::<u64>(FORMAT + 24, OBJECTS.into());
    let args = [device, FORMAT.into()];
    let hr = call_win64(ctx, IDirectInputDevice8::SetDataFormat_win64, &args);
    assert_eq!(hr as u32, DI_OK);
}

/// SetProperty or GetProperty of a DIPROPPOINTER (24 bytes: the header, then uData).
fn property(
    ctx: &mut Context,
    wrapper: fn(&mut Context) -> runtime::Cont,
    device: u64,
    (obj, how): (u32, u32),
    value: u64,
) -> u32 {
    ctx.memory.write::<[u32; 4]>(PROP, [24, 16, obj, how]);
    ctx.memory.write::<u64>(PROP + 16, value);
    let args = [device, DIPROP_APPDATA, PROP.into()];
    call_win64(ctx, wrapper, &args) as u32
}

fn key(dik: u8, vkey: u8, down: bool) {
    let message = host::KeyMessage {
        scancode: dik.into(),
        vkey,
        extended: false,
        repeat: false,
        time: None,
    };
    crate::user32::lock().input.on_key(&message, down);
}

/// GetDeviceData into an array of 24-byte elements: (dwOfs, dwData, uAppData) of each.
fn device_data(ctx: &mut Context, device: u64) -> Vec<(u32, u32, u64)> {
    ctx.memory.write::<[u8; 192]>(EVENTS, [0x55; 192]);
    ctx.memory.write::<u32>(COUNT, 8);
    let args = [device, 24, EVENTS.into(), COUNT.into(), 0];
    let hr = call_win64(ctx, IDirectInputDevice8::GetDeviceData_win64, &args);
    assert_eq!(hr as u32, DI_OK);
    (0..ctx.memory.read::<u32>(COUNT))
        .map(|i| {
            let at = EVENTS + 24 * i;
            (
                ctx.memory.read::<u32>(at),
                ctx.memory.read::<u32>(at + 4),
                ctx.memory.read::<u64>(at + 16),
            )
        })
        .collect()
}

#[test]
fn objects_and_out_pointers_are_8_bytes() {
    in_own_process(
        concat!(module_path!(), "::objects_and_out_pointers_are_8_bytes"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = create(ctx);
            assert!(di != 0 && di >> 32 == 0, "{di:#x}");
            let table = ctx.memory.read::<u64>(di as u32);
            // CreateDevice, the fourth method.
            assert_eq!(ctx.memory.read::<u64>(table as u32 + 3 * 8), 0x103);
            let device = create_device(ctx, di, &GUID_SysKeyboard);
            assert!(device != 0 && device >> 32 == 0, "{device:#x}");

            // QueryInterface writes the whole pointer too.
            ctx.memory.write::<u64>(OUT, u64::MAX);
            let args = [di, IID_AT.into(), OUT.into()];
            let hr = call_win64(ctx, IDirectInput8::QueryInterface_win64, &args);
            assert_eq!((hr as u32, ctx.memory.read::<u64>(OUT)), (DI_OK, di));

            // A device without force feedback: *ppdeff NULL (device.c dinput_device_CreateEffect).
            ctx.memory.write::<u64>(OUT, u64::MAX);
            let args = [device, GUID_AT.into(), 0, OUT.into(), 0];
            let hr = call_win64(ctx, IDirectInputDevice8::CreateEffect_win64, &args);
            assert_eq!(
                (hr as u32, ctx.memory.read::<u64>(OUT)),
                (DIERR_UNSUPPORTED, 0)
            );

            // DIDEVICEIMAGEINFOHEADERA is 40 bytes (eight DWORDs and a pointer).
            for (size, expect) in [(36u32, DIERR_INVALIDPARAM), (40, DI_OK)] {
                ctx.memory
                    .write::<[u32; 10]>(ACTION_FORMAT, [size, 352, 0, 0, 0, 0, 0, 0, 0, 0]);
                let args = [device, ACTION_FORMAT.into()];
                let hr = call_win64(ctx, IDirectInputDevice8::GetImageInfo_win64, &args);
                assert_eq!(hr as u32, expect, "dwSize {size}");
            }
        },
    );
}

#[test]
fn enum_devices_passes_the_whole_pvref() {
    in_own_process(
        concat!(module_path!(), "::enum_devices_passes_the_whole_pvref"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = create(ctx);
            let calls: Rc<RefCell<Vec<(u32, u64)>>> = Default::default();
            // The callback's result is a BOOL: 32 bits, whatever is above them.
            for (result, count) in [(1u64, 2usize), (0x1_0000_0000, 1)] {
                calls.borrow_mut().clear();
                let c = calls.clone();
                ON_CALLBACK.with(|cb| {
                    *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, _| {
                        let (instance, pv) = (ctx.cpu64.regs.rcx, ctx.cpu64.regs.rdx);
                        let at = layout("DIDEVICEINSTANCEA.dwDevType at");
                        let devtype = ctx.memory.read::<u32>(instance as u32 + at);
                        let size = ctx.memory.read::<u32>(instance as u32);
                        assert_eq!(size, recorded("EnumDevices.cb", "dwSize"));
                        c.borrow_mut().push((devtype & 0xff, pv));
                        ctx.cpu64.regs.rax = result;
                    }))
                });
                let args = [di, 0, CALLBACK_64.into(), PV_REF, 0];
                let hr = call_win64(ctx, IDirectInput8::EnumDevices_win64, &args);
                assert_eq!(hr as u32, DI_OK);
                // DI8DEVTYPE_KEYBOARD, then DI8DEVTYPE_MOUSE.
                // Recorded: "EnumDevices.cb whole=1", all of pvRef.
                assert_eq!(recorded("EnumDevices.cb", "whole"), 1);
                let all = [(0x13, PV_REF), (0x12, PV_REF)];
                assert_eq!(*calls.borrow(), all[..count]);
            }
        },
    );
}

/// DIPROP_APPDATA and GetDeviceData's uAppData, as Wine's tests/device8.c test_appdata_property
/// (all ones until set, chosen by offset or ID, reset by SetDataFormat; by usage and for the
/// device unsupported) and tests/joystick8.c (DIERR_ACQUIRED while acquired, DIERR_NOTFOUND for an
/// object not in the format). The "appdata." rows are recorded too.
#[test]
fn app_data_is_8_bytes() {
    in_own_process(concat!(module_path!(), "::app_data_is_8_bytes"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let di = create(ctx);
        let device = create_device(ctx, di, &GUID_SysKeyboard);
        let set = IDirectInputDevice8::SetProperty_win64;
        let by_offset = (0, DIPH_BYOFFSET);
        assert_eq!(
            property(ctx, set, device, by_offset, 1),
            recorded("appdata.before_format", "hr")
        );
        set_data_format(ctx, device);

        ctx.memory
            .write::<[u32; 5]>(PROP, [20, 16, 0, DIPH_DEVICE, 16]);
        let args = [device, DIPROP_BUFFERSIZE, PROP.into()];
        let hr = call_win64(ctx, IDirectInputDevice8::SetProperty_win64, &args);
        assert_eq!(hr as u32, DI_OK);

        let get = IDirectInputDevice8::GetProperty_win64;
        let space = DIDFT_PSHBUTTON | (0x39 << 8);
        let value = 0xfedc_ba98_7654_3210;
        assert_eq!(
            property(ctx, set, device, (0, DIPH_DEVICE), 1),
            recorded("appdata.device", "hr")
        );
        assert_eq!(
            property(ctx, set, device, (2, DIPH_BYUSAGE), 2),
            recorded("appdata.byusage", "hr")
        );
        assert_eq!(
            property(ctx, set, device, (100, DIPH_BYOFFSET), 2),
            recorded("appdata.no_object", "hr")
        );
        // A DIPROPPOINTER with DIPROPDWORD's size, then with a header size 4 too big.
        for (row, size, header) in [
            ("appdata.dword_size", 20, 16),
            ("appdata.header_size", 24, 20),
        ] {
            ctx.memory
                .write::<[u32; 4]>(PROP, [size, header, 0, DIPH_BYOFFSET]);
            let args = [device, DIPROP_APPDATA, PROP.into()];
            let hr = call_win64(ctx, set, &args) as u32;
            assert_eq!(hr, recorded(row, "hr"), "{row}");
            assert_eq!(hr, DIERR_INVALIDPARAM, "{row}");
        }
        // (The recording's "appdata.byid.b" names B as DIDFT_BUTTON; this is DIDFT_PSHBUTTON.)
        assert_eq!(property(ctx, set, device, (space, DIPH_BYID), value), DI_OK);
        // A is at offset 1 of the format.
        assert_eq!(
            property(ctx, set, device, (1, DIPH_BYOFFSET), PV_REF),
            DI_OK
        );
        assert_eq!(property(ctx, get, device, (0, DIPH_BYOFFSET), 0), DI_OK);
        assert_eq!(ctx.memory.read::<u64>(PROP + 16), value);
        assert_eq!(
            property(ctx, get, device, (9, DIPH_BYOFFSET), 0),
            DIERR_NOTFOUND
        );

        let acquire = [device];
        let hr = call_win64(ctx, IDirectInputDevice8::Acquire_win64, &acquire);
        assert_eq!(hr as u32, DI_OK);
        assert_eq!(
            property(ctx, set, device, (1, DIPH_BYOFFSET), 7),
            DIERR_ACQUIRED
        );

        for (dik, vkey) in KEYS {
            key(dik, vkey, true);
        }
        // As the recorded "data ofs=" rows: an object's own value, all ones where none was set.
        assert_eq!(
            device_data(ctx, device),
            [(0, 0x80, value), (1, 0x80, PV_REF), (2, 0x80, u64::MAX)]
        );

        let hr = call_win64(ctx, IDirectInputDevice8::Unacquire_win64, &acquire);
        assert_eq!(hr as u32, DI_OK);
        set_data_format(ctx, device);
        let hr = call_win64(ctx, IDirectInputDevice8::Acquire_win64, &acquire);
        assert_eq!(hr as u32, DI_OK);
        for (dik, vkey) in KEYS {
            key(dik, vkey, false);
        }
        assert_eq!(
            device_data(ctx, device),
            [(0, 0, u64::MAX), (1, 0, u64::MAX), (2, 0, u64::MAX)]
        );
    });
}

/// A DIACTIONFORMATA of 336 bytes over two DIACTIONA of 48: DIK_UP with DIA_APPNOMAP and
/// DIK_NUMPAD8, as Wine's tests/device8.c test_sys_keyboard_action_format.
fn keyboard_actions(ctx: &mut Context) {
    ctx.memory.write::<[u8; 336]>(ACTION_FORMAT, [0; 336]);
    ctx.memory.write::<[u32; 4]>(ACTION_FORMAT, [336, 48, 8, 2]);
    ctx.memory.write::<u64>(ACTION_FORMAT + 16, ACTIONS.into());
    ctx.memory.write::<u32>(ACTION_FORMAT + 40, 0x0100_0000); // dwGenre
    for (i, semantic, flags) in [(0u32, 0x8100_04c8u32, 4u32), (1, 0x8100_0448, 0)] {
        let at = ACTIONS + 48 * i;
        ctx.memory.write::<[u8; 48]>(at, [0; 48]);
        ctx.memory.write::<u64>(at, PV_REF); // uAppData
        ctx.memory.write::<u32>(at + 8, semantic);
        ctx.memory.write::<u32>(at + 12, flags);
        ctx.memory.write::<u64>(at + 16, INSTANCE); // lptszActionName
    }
}

#[test]
fn action_maps_have_the_x64_layout() {
    in_own_process(
        concat!(module_path!(), "::action_maps_have_the_x64_layout"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = create(ctx);
            let device = create_device(ctx, di, &GUID_SysKeyboard);
            keyboard_actions(ctx);
            // DIDBAM_INITIALIZE.
            let args = [device, ACTION_FORMAT.into(), 0, 2];
            let hr = call_win64(ctx, IDirectInputDevice8::BuildActionMap_win64, &args);
            assert_eq!(hr as u32, DI_OK);
            let keyboard = guid_bytes(&GUID_SysKeyboard);
            for (i, id) in [(0u32, 0xc804u32), (1, 0x4804)] {
                let at = ACTIONS + 48 * i;
                assert_eq!(ctx.memory.read::<u64>(at), PV_REF, "action {i} uAppData");
                assert_eq!(ctx.memory.read::<u32>(at + 12), 0, "action {i} dwFlags");
                assert_eq!(ctx.memory.read::<u64>(at + 16), INSTANCE, "action {i} name");
                assert_eq!(
                    ctx.memory.read::<[u8; 16]>(at + 24),
                    keyboard,
                    "action {i} guidInstance"
                );
                assert_eq!(ctx.memory.read::<u32>(at + 40), id, "action {i} dwObjID");
                // DIAH_DEFAULT.
                assert_eq!(ctx.memory.read::<u32>(at + 44), 0x20, "action {i} dwHow");
            }

            // tests/dinput.c test_EnumDevicesBySemantics: the callback's five arguments; the
            // keyboard answers these actions (DIEDBS_MAPPEDPRI1), the mouse doesn't.
            let calls: Rc<RefCell<Vec<(u64, u64, u64)>>> = Default::default();
            let c = calls.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, _| {
                    let regs = &ctx.cpu64.regs;
                    let (flags, remaining, rsp) = (regs.r8, regs.r9, regs.rsp as u32);
                    // The fifth argument, above the return address and the shadow space.
                    let pv = ctx.memory.read::<u64>(rsp + 0x28);
                    c.borrow_mut().push((flags, remaining, pv));
                    ctx.cpu64.regs.rax = 1;
                }))
            });
            let args = [di, 0, ACTION_FORMAT.into(), CALLBACK_64.into(), PV_REF, 0];
            let hr = call_win64(ctx, IDirectInput8::EnumDevicesBySemantics_win64, &args);
            assert_eq!(hr as u32, DI_OK);
            assert_eq!(*calls.borrow(), [(1, 1, PV_REF), (0, 0, PV_REF)]);
        },
    );
}
