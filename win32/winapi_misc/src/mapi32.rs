//! mapi32.dll: MAPISendMail, which Crysis's CrySystem offers for mailing an error report. There
//! is no mail client here, which is also how a stock Windows XP without Outlook (Express)
//! configured answers it.
// provenance-default: wine-informed

use runtime::Context;

/// MAPI_E_NOT_SUPPORTED.
const MAPI_E_NOT_SUPPORTED: u32 = 26;
const E_POINTER: u32 = 0x8000_4003;
const CLASS_E_CLASSNOTAVAILABLE: u32 = 0x8004_0111;

/// DllGetClassObject: no COM class objects are provided by mapi32.
// provenance: wine-informed dlls/mapi32/mapi32_main.c DllGetClassObject
// Wine: dlls/mapi32/mapi32_main.c DllGetClassObject (returns CLASS_E_CLASSNOTAVAILABLE)
#[win32_derive::dllexport]
pub fn DllGetClassObject(ctx: &mut Context, rclsid: u32, riid: u32, ppv: u32) -> u32 {
    let _ = (rclsid, riid);
    if ppv == 0 {
        return E_POINTER;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, ppv, &0u32.to_le_bytes());
    crate::faked::faked!(
        "mapi32",
        "DllGetClassObject: CLASS_E_CLASSNOTAVAILABLE (no MAPI class objects)"
    );
    CLASS_E_CLASSNOTAVAILABLE
}

/// MAPISendMail: MAPI_E_NOT_SUPPORTED, nothing sent. Wine answers the same with no Simple or
/// Extended MAPI provider, after a "no mail client" message box, which isn't shown here.
// Wine: dlls/mapi32/sendmail.c MAPISendMail (no provider: MessageBoxW(IDS_NO_MAPI_CLIENT), then
// MAPI_E_NOT_SUPPORTED)
#[win32_derive::dllexport]
pub fn MAPISendMail(
    _ctx: &mut Context,
    lhSession: u32,
    ulUIParam: u32,
    lpMessage: u32,
    flFlags: u32,
    ulReserved: u32,
) -> u32 {
    let _ = (lhSession, ulUIParam, lpMessage, flFlags, ulReserved);
    crate::faked::faked!(
        "mapi32",
        "MAPISendMail: MAPI_E_NOT_SUPPORTED (no mail client; Wine's \"no mail client\" message box isn't shown)"
    );
    MAPI_E_NOT_SUPPORTED
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wine's answer with no mail client: MAPI_E_NOT_SUPPORTED, counted as faked.
    #[test]
    fn mapi_send_mail_not_supported() {
        let mut ctx = crate::test_util::context();
        assert_eq!(MAPISendMail(&mut ctx, 0, 0, 0x2000, 0x8, 0), 26);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, w, n)| *area == "mapi32"
                    && w.starts_with("MAPISendMail")
                    && *n >= 1)
        );
    }

    #[test]
    fn dll_get_class_object_unavailable() {
        let mut ctx = crate::test_util::context();
        assert_eq!(DllGetClassObject(&mut ctx, 0x2000, 0x2100, 0), E_POINTER);
        ctx.memory.write::<u32>(0x2200, 0x1234_5678);
        assert_eq!(
            DllGetClassObject(&mut ctx, 0x2000, 0x2100, 0x2200),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert_eq!(ctx.memory.read::<u32>(0x2200), 0);
    }
}
