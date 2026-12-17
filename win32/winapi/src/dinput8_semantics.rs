//! DirectInput 8 action mapping for the system keyboard and mouse: IDirectInputDevice8A's
//! BuildActionMap and SetActionMap and IDirectInput8A's EnumDevicesBySemantics.
//!
//! Wine: dlls/dinput/device.c device_object_matches_semantic, dinput_device_BuildActionMap and
//! dinput_device_SetActionMap; dlls/dinput/dinput.c dinput8_EnumDevicesBySemantics; ansi.c's A
//! wrappers (the DIACTIONFORMATA/DIACTIONA size checks). Our own structure over our device
//! objects (dinput::objects); expected values from Wine's tests/device8.c
//! test_sys_keyboard_action_format and tests/dinput.c test_EnumDevicesBySemantics.
// provenance: wine-informed dlls/dinput/device.c dinput_device_BuildActionMap

use crate::dinput::{self, DeviceKind, GUID_SysKeyboard, GUID_SysMouse};
use runtime::Context;

pub(crate) const E_POINTER: u32 = 0x8000_4003;
pub(crate) const DIERR_INVALIDPARAM: u32 = 0x8007_0057;
const DIERR_ACQUIRED: u32 = 0x8007_00aa; // MAKE_DIERR(ERROR_BUSY)
const DI_OK: u32 = 0;
const DI_NOEFFECT: u32 = 1;
const DI_SETTINGSNOTSAVED: u32 = 0x0b;

/// sizeof(DIACTIONFORMATA) and sizeof(DIACTIONA) (include/dinput.h).
pub(crate) const ACTIONFORMAT_SIZE: u32 = 328;
const ACTION_SIZE: u32 = 40;
/// More actions than any action map has: a guest count past it is refused, never iterated.
const MAX_ACTIONS: u32 = 0x1_0000;

const DIA_APPMAPPED: u32 = 0x02;
const DIA_APPNOMAP: u32 = 0x04;
const DIA_FORCEFEEDBACK: u32 = 0x01;
const DIAH_APPREQUESTED: u32 = 0x02;
const DIAH_DEFAULT: u32 = 0x20;
const DIDBAM_PRESERVE: u32 = 0x01;
const DIDBAM_HWDEFAULTS: u32 = 0x04;
const DIDSAM_FORCESAVE: u32 = 0x02;
const DIDFT_FFACTUATOR: u32 = 0x0100_0000;

/// A field `n` bytes into the guest structure at `base` (wrapping, as the guest's own arithmetic).
fn off(base: u32, n: u32) -> u32 {
    base.wrapping_add(n)
}

fn device_guid(kind: DeviceKind) -> [u8; 16] {
    crate::dinput8::guid_bytes(match kind {
        DeviceKind::Keyboard => &GUID_SysKeyboard,
        DeviceKind::Mouse => &GUID_SysMouse,
    })
}

/// Whether the object (its DIDFT type and data-format offset) of a `kind` device answers the
/// action semantic. Wine: dlls/dinput/device.c device_object_matches_semantic.
pub(crate) fn matches_semantic(
    kind: DeviceKind,
    ty: u32,
    ofs: u32,
    semantic: u32,
    exact: bool,
) -> bool {
    let value = semantic & 0xff;
    let axis = (semantic >> 15) & 15;
    let want = match semantic & 0x700 {
        0x200 => 0x02, // DIDFT_ABSAXIS
        0x300 => 0x01, // DIDFT_RELAXIS
        0x400 => 0x0c, // DIDFT_BUTTON
        0x600 => 0x10, // DIDFT_POV
        _ => return false,
    };
    if ty & 0xff & want == 0 {
        return false;
    }
    let instance = (ty >> 8) & 0xffff;
    match semantic & 0xff00_0000 {
        0x8100_0000 => kind == DeviceKind::Keyboard && ofs == value,
        0x8200_0000 => kind == DeviceKind::Mouse && ofs == value,
        0xff00_0000 => {
            if axis != 0 && axis.wrapping_sub(1) != instance {
                return false;
            }
            !exact || value == 0 || value == instance.wrapping_add(1)
        }
        // Genre semantics never map to the keyboard or the mouse, the only devices here.
        _ => false,
    }
}

/// The DIACTIONA array of the DIACTIONFORMATA at `format`, checked readable: its address and
/// count, or None when the array isn't guest memory.
fn actions(ctx: &Context, format: u32) -> Option<(u32, u32)> {
    let count = ctx.memory.read::<u32>(off(format, 12));
    let array = ctx.memory.read::<u32>(off(format, 16));
    if count > MAX_ACTIONS {
        return None;
    }
    let len = count.checked_mul(ACTION_SIZE)? as usize;
    if count != 0 && crate::guest::user_bytes(&ctx.memory, array, len).is_none() {
        return None;
    }
    Some((array, count))
}

/// The A wrappers' checks: NULL is E_POINTER, a DIACTIONFORMATA or DIACTIONA of another size
/// DIERR_INVALIDPARAM. Wine: dlls/dinput/ansi.c dinput_device_a_BuildActionMap/SetActionMap.
fn check_format(ctx: &Context, format: u32) -> Result<(u32, u32), u32> {
    if format == 0 {
        return Err(E_POINTER);
    }
    if crate::guest::user_bytes(&ctx.memory, format, ACTIONFORMAT_SIZE as usize).is_none() {
        crate::guest::bad_pointer("IDirectInputDevice8 action map", format);
        return Err(E_POINTER);
    }
    if ctx.memory.read::<u32>(format) != ACTIONFORMAT_SIZE
        || ctx.memory.read::<u32>(off(format, 4)) != ACTION_SIZE
    {
        return Err(DIERR_INVALIDPARAM);
    }
    actions(ctx, format).ok_or(DIERR_INVALIDPARAM)
}

/// IDirectInputDevice8A::BuildActionMap for the `kind` device.
// Wine: dlls/dinput/device.c dinput_device_BuildActionMap
pub(crate) fn build_action_map(
    ctx: &mut Context,
    kind: DeviceKind,
    format: u32,
    flags: u32,
) -> u32 {
    let (array, count) = match check_format(ctx, format) {
        Ok(a) => a,
        Err(hr) => return hr,
    };
    if !matches!(flags, 0..=2 | 4) {
        return DIERR_INVALIDPARAM;
    }
    if count.checked_mul(4) != Some(ctx.memory.read::<u32>(off(format, 8))) {
        return DIERR_INVALIDPARAM;
    }
    let guid = device_guid(kind);
    let at = |i: u32| off(array, i.wrapping_mul(ACTION_SIZE));
    for i in 0..count {
        let a = at(i);
        let semantic = ctx.memory.read::<u32>(off(a, 4));
        if semantic == 0 {
            return DIERR_INVALIDPARAM;
        }
        let inst = ctx.memory.read::<[u8; 16]>(off(a, 16));
        if flags == DIDBAM_PRESERVE && inst != [0; 16] && inst != guid {
            continue;
        }
        let mut aflags = ctx.memory.read::<u32>(off(a, 8));
        if aflags & DIA_APPMAPPED != 0 {
            ctx.memory.write::<u32>(off(a, 36), DIAH_APPREQUESTED);
            continue;
        }
        if semantic & 0xf000_0000 == 0x8000_0000 {
            aflags &= !DIA_APPNOMAP;
            ctx.memory.write::<u32>(off(a, 8), aflags);
        }
        if aflags & DIA_APPNOMAP == 0 {
            ctx.memory.write::<[u8; 16]>(off(a, 16), [0; 16]);
        }
        ctx.memory.write::<u32>(off(a, 36), 0);
    }
    if flags & DIDBAM_HWDEFAULTS == 0 {
        // Wine loads the user's saved mapping (load_mapping_settings, from the registry) here;
        // SetActionMap saves none (see set_action_map), so there is never one to load.
        crate::faked::faked!(
            "dinput",
            "IDirectInputDevice8::BuildActionMap: no saved per-user mappings to load"
        );
    }
    let objects = dinput::objects(kind);
    let mut mapped = vec![false; objects.len()];
    // Objects an action already maps.
    for i in 0..count {
        let a = at(i);
        let how = ctx.memory.read::<u32>(off(a, 36));
        let id = ctx.memory.read::<u32>(off(a, 32));
        if how == 0 || id == 0 || ctx.memory.read::<[u8; 16]>(off(a, 16)) != guid {
            continue;
        }
        if let Some(j) = objects.iter().position(|o| o.ty == id)
            && let Some(m) = mapped.get_mut(j)
        {
            *m = true;
        }
    }
    // Priority 1 actions (exact matches), then priority 2 ones.
    for priority2 in [false, true] {
        for i in 0..count {
            let a = at(i);
            let semantic = ctx.memory.read::<u32>(off(a, 4));
            let aflags = ctx.memory.read::<u32>(off(a, 8));
            if ctx.memory.read::<u32>(off(a, 36)) != 0 || aflags & DIA_APPNOMAP != 0 {
                continue;
            }
            if (semantic & 0x4000 != 0) != priority2 {
                continue;
            }
            let found = objects.iter().zip(mapped.iter_mut()).find(|(o, m)| {
                !**m && matches_semantic(kind, o.ty, o.ofs, semantic, !priority2)
                    && (aflags & DIA_FORCEFEEDBACK == 0 || o.ty & DIDFT_FFACTUATOR != 0)
            });
            if let Some((o, m)) = found {
                *m = true;
                ctx.memory.write::<u32>(off(a, 32), o.ty);
                ctx.memory.write::<[u8; 16]>(off(a, 16), guid);
                ctx.memory.write::<u32>(off(a, 36), DIAH_DEFAULT);
            }
        }
    }
    if mapped.iter().any(|&m| m) {
        DI_OK
    } else {
        DI_NOEFFECT
    }
}

/// IDirectInputDevice8A::SetActionMap for the `kind` device (`acquired`: whether it is).
// Wine: dlls/dinput/device.c dinput_device_SetActionMap
pub(crate) fn set_action_map(
    ctx: &mut Context,
    kind: DeviceKind,
    acquired: bool,
    format: u32,
    flags: u32,
) -> u32 {
    let (array, count) = match check_format(ctx, format) {
        Ok(a) => a,
        Err(hr) => return hr,
    };
    if flags > DIDSAM_FORCESAVE {
        return DIERR_INVALIDPARAM;
    }
    let guid = device_guid(kind);
    let objects = dinput::objects(kind);
    let used = (0..count)
        .map(|i| off(array, i.wrapping_mul(ACTION_SIZE)))
        .filter(|&a| {
            ctx.memory.read::<u32>(off(a, 8)) & DIA_APPNOMAP == 0
                && ctx.memory.read::<[u8; 16]>(off(a, 16)) == guid
                && objects
                    .iter()
                    .any(|o| o.ty == ctx.memory.read::<u32>(off(a, 32)))
        })
        .count();
    // Wine sets the data format the map makes through SetDataFormat, which an acquired device
    // refuses.
    if acquired {
        return DIERR_ACQUIRED;
    }
    crate::faked::faked!(
        "dinput",
        "IDirectInputDevice8::SetActionMap: the map's data format, axis range, buffer size, app data and user name aren't applied or saved"
    );
    if flags == DIDSAM_FORCESAVE {
        DI_SETTINGSNOTSAVED
    } else if used == 0 {
        DI_NOEFFECT
    } else {
        DI_OK
    }
}

/// EnumDevicesBySemantics' device filter: the keyboard and the mouse have no user (nothing
/// sets DIPROP_USERNAME here) and no force feedback. Wine: dlls/dinput/dinput.c
/// enum_device_by_semantics.
pub(crate) fn listed(flags: u32) -> bool {
    const DIEDBSFL_FORCEFEEDBACK: u32 = 0x100;
    const DIEDBSFL_AVAILABLEDEVICES: u32 = 0x1000;
    flags & DIEDBSFL_FORCEFEEDBACK == 0 && (flags == 0 || flags & DIEDBSFL_AVAILABLEDEVICES != 0)
}

/// The DIEDBS_MAPPEDPRI1 flag when an object of the device answers a priority 1 action of the
/// format (priority 2 is never reported for the keyboard or the mouse). Wine: dlls/dinput/dinput.c
/// enum_device_object_semantics.
pub(crate) fn semantics_flags(ctx: &Context, kind: DeviceKind, format: u32) -> u32 {
    let Some((array, count)) = actions(ctx, format) else {
        return 0;
    };
    let objects = dinput::objects(kind);
    let pri1 = (0..count).any(|i| {
        let semantic = ctx
            .memory
            .read::<u32>(off(array, i.wrapping_mul(ACTION_SIZE)).wrapping_add(4));
        semantic & 0x4000 == 0
            && objects
                .iter()
                .any(|o| matches_semantic(kind, o.ty, o.ofs, semantic, false))
    });
    if pri1 { 1 } else { 0 }
}
