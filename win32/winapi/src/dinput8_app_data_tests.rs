//! SetProperty(DIPROP_APPDATA) for the device as a whole, in a 64-bit program. Expected values:
//! the recording dinput64.w64.wine.txt (probe dinput64.c), rows "appdata.*".

#![cfg(feature = "x64")]

use super::*;
use crate::test_util::{call_win64, context_with, in_own_process};

const DI_OK: u32 = 0;
const DIERR_UNSUPPORTED: u32 = 0x8000_4001;

const DIPH_DEVICE: u32 = 0;
const DIPH_BYOFFSET: u32 = 1;
const DIPROP_APPDATA: u64 = 22;
const DIDFT_PSHBUTTON: u32 = 4;

const IID_AT: u32 = 0x2000;
const GUID_AT: u32 = 0x2020;
const OUT: u32 = 0x2040;
const FORMAT: u32 = 0x2100; // DIDATAFORMAT
const OBJECTS: u32 = 0x2200; // DIOBJECTDATAFORMAT[3]
const KEY_GUID_AT: u32 = 0x2300;
const PROP: u32 = 0x2340;

const INSTANCE: u64 = 0x1_4000_0000;

/// DIK_SPACE, DIK_A, DIK_B and their virtual keys.
const KEYS: [(u8, u8); 3] = [(0x39, b' '), (0x1e, b'A'), (0x30, b'B')];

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

/// The structure is well formed (24 bytes, a header of 16): the device itself has no such
/// value (row "appdata.device"), and the objects keep theirs.
#[test]
fn the_device_has_no_app_data() {
    in_own_process(
        concat!(module_path!(), "::the_device_has_no_app_data"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let di = create(ctx);
            let device = create_device(ctx, di, &GUID_SysKeyboard);
            set_data_format(ctx, device);
            let set = IDirectInputDevice8::SetProperty_win64;
            let get = IDirectInputDevice8::GetProperty_win64;
            let value = 0xfedc_ba98_7654_3210;
            assert_eq!(property(ctx, set, device, (0, DIPH_BYOFFSET), value), DI_OK);
            assert_eq!(
                property(ctx, set, device, (0, DIPH_DEVICE), 1),
                DIERR_UNSUPPORTED
            );
            assert_eq!(property(ctx, get, device, (0, DIPH_BYOFFSET), 0), DI_OK);
            assert_eq!(ctx.memory.read::<u64>(PROP + 16), value);
        },
    );
}
