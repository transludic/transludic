//! Issue 1109: QueryInterface refuses the interfaces whose vtables are longer than the objects'
//! own (IDirectInput2/7: FindDevice, CreateDeviceEx; IDirectInputDevice7: EnumEffectsInFile,
//! WriteEffectToFile) with E_NOINTERFACE and *ppv cleared, instead of handing out an object a
//! call past its vtable would jump through garbage from. The interfaces the vtables do cover are
//! answered with the object, as before.

use super::*;
use crate::test_util::context;

fn iid(ctx: &mut Context, at: u32, name: &str) -> u32 {
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, g, _)| *g)
        .expect("a known IID");
    ctx.memory.write::<[u8; 16]>(at, g);
    at
}

#[test]
fn longer_interfaces_are_refused() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let (this, riid, ppv) = (0x3000, 0x3100, 0x3200);
    for name in [
        "IID_IDirectInput2A",
        "IID_IDirectInput2W",
        "IID_IDirectInput7A",
        "IID_IDirectInput7W",
    ] {
        iid(ctx, riid, name);
        ctx.memory.write::<u32>(ppv, 0xdead_beef);
        assert_eq!(
            IDirectInput::QueryInterface(ctx, this, riid, ppv),
            E_NOINTERFACE,
            "{name}"
        );
        assert_eq!(ctx.memory.read::<u32>(ppv), 0, "{name}");
    }
    for name in ["IID_IDirectInputDevice7A", "IID_IDirectInputDevice7W"] {
        iid(ctx, riid, name);
        ctx.memory.write::<u32>(ppv, 0xdead_beef);
        assert_eq!(
            IDirectInputDevice::QueryInterface(ctx, this, riid, ppv),
            E_NOINTERFACE,
            "{name}"
        );
        assert_eq!(ctx.memory.read::<u32>(ppv), 0, "{name}");
    }
    // What the vtables cover: the object itself.
    iid(ctx, riid, "IID_IDirectInputA");
    assert_eq!(IDirectInput::QueryInterface(ctx, this, riid, ppv), DI_OK);
    assert_eq!(ctx.memory.read::<u32>(ppv), this);
    iid(ctx, riid, "IID_IDirectInputDevice2A");
    assert_eq!(
        IDirectInputDevice::QueryInterface(ctx, this, riid, ppv),
        DI_OK
    );
    assert_eq!(ctx.memory.read::<u32>(ppv), this);
}
