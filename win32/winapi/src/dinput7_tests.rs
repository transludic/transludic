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
