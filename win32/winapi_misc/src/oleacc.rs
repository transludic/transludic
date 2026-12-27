// SPDX-License-Identifier: Apache-2.0
//! Active Accessibility (oleacc.dll): not provided (statically linked MFC imports it).
// provenance-default: wine-informed

use runtime::Context;

const E_NOTIMPL: u32 = 0x8000_4001;
const E_POINTER: u32 = 0x8000_4003;
const E_INVALIDARG: u32 = 0x8007_0057;
const CLASS_E_CLASSNOTAVAILABLE: u32 = 0x8004_0111;

fn zero_out_ptr(ctx: &mut Context, ppv: u32) {
    let _ = crate::guest::write_user(&mut ctx.memory, ppv, &0u32.to_le_bytes());
}

/// CreateStdAccessibleObject: returns E_INVALIDARG for NULL output pointer, else zeros `*ppvObject`
/// and fails honestly with E_NOTIMPL (no accessibility server).
// provenance: wine-informed dlls/oleacc/main.c CreateStdAccessibleObject
// Wine: dlls/oleacc/main.c CreateStdAccessibleObject (unhandled object id -> E_NOTIMPL)
#[win32_derive::dllexport]
pub fn CreateStdAccessibleObject(
    ctx: &mut Context,
    hwnd: u32,
    idObject: i32,
    riidInterface: u32,
    ppvObject: u32,
) -> u32 {
    let _ = (hwnd, idObject, riidInterface);
    if ppvObject == 0 {
        return E_INVALIDARG;
    }
    zero_out_ptr(ctx, ppvObject);
    crate::faked::faked!(
        "oleacc",
        "CreateStdAccessibleObject: E_NOTIMPL (Active Accessibility not provided)"
    );
    E_NOTIMPL
}

/// LresultFromObject: E_INVALIDARG for NULL `punk`, else E_NOTIMPL (no accessibility marshaling).
// provenance: wine-informed dlls/oleacc/main.c LresultFromObject
// Wine: dlls/oleacc/main.c LresultFromObject (!pAcc -> E_INVALIDARG)
#[win32_derive::dllexport]
pub fn LresultFromObject(_ctx: &mut Context, riid: u32, wParam: u32, punk: u32) -> u32 {
    let _ = (riid, wParam);
    if punk == 0 {
        return E_INVALIDARG;
    }
    crate::faked::faked!(
        "oleacc",
        "LresultFromObject: E_NOTIMPL (Active Accessibility marshaling not provided)"
    );
    E_NOTIMPL
}

/// AccessibleObjectFromWindow: E_INVALIDARG for NULL `ppvObject`, else zeros `*ppvObject` and
/// returns E_NOTIMPL.
// provenance: wine-informed dlls/oleacc/main.c AccessibleObjectFromWindow
// Wine: dlls/oleacc/main.c AccessibleObjectFromWindow (!ppvObject -> E_INVALIDARG, *ppvObject = NULL)
#[win32_derive::dllexport]
pub fn AccessibleObjectFromWindow(
    ctx: &mut Context,
    hwnd: u32,
    dwId: u32,
    riid: u32,
    ppvObject: u32,
) -> u32 {
    let _ = (hwnd, dwId, riid);
    if ppvObject == 0 {
        return E_INVALIDARG;
    }
    zero_out_ptr(ctx, ppvObject);
    crate::faked::faked!(
        "oleacc",
        "AccessibleObjectFromWindow: E_NOTIMPL (Active Accessibility not provided)"
    );
    E_NOTIMPL
}

/// DllGetClassObject: no COM class factories are exposed by oleacc here.
// provenance: wine-informed dlls/oleacc/main.c DllGetClassObject
// Wine: dlls/oleacc/main.c DllGetClassObject
#[win32_derive::dllexport]
pub fn DllGetClassObject(ctx: &mut Context, rclsid: u32, riid: u32, ppv: u32) -> u32 {
    let _ = (rclsid, riid);
    if ppv == 0 {
        return E_POINTER;
    }
    zero_out_ptr(ctx, ppv);
    crate::faked::faked!(
        "oleacc",
        "DllGetClassObject: CLASS_E_CLASSNOTAVAILABLE (no Active Accessibility class objects)"
    );
    CLASS_E_CLASSNOTAVAILABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oleacc_honest_errors() {
        let mut ctx = crate::test_util::context();
        let out = 0x2000;

        assert_eq!(
            CreateStdAccessibleObject(&mut ctx, 0x100, -4, 0x2100, 0),
            E_INVALIDARG
        );
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(
            CreateStdAccessibleObject(&mut ctx, 0x100, -4, 0x2100, out),
            E_NOTIMPL
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);

        assert_eq!(LresultFromObject(&mut ctx, 0x2100, 0, 0), E_INVALIDARG);
        assert_eq!(LresultFromObject(&mut ctx, 0x2100, 0, 0x3000), E_NOTIMPL);

        assert_eq!(
            AccessibleObjectFromWindow(&mut ctx, 0x100, 0, 0x2100, 0),
            E_INVALIDARG
        );
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(
            AccessibleObjectFromWindow(&mut ctx, 0x100, 0, 0x2100, out),
            E_NOTIMPL
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);

        assert_eq!(DllGetClassObject(&mut ctx, 0x2100, 0x2200, 0), E_POINTER);
        ctx.memory.write::<u32>(out, 0xdead_beef);
        assert_eq!(
            DllGetClassObject(&mut ctx, 0x2100, 0x2200, out),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
    }
}
