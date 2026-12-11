//! dinput7's interfaces in the stub report: IDirectInput7 and the IDirectInputDevice8 devices
//! its CreateDevice(Ex) makes (review of dinput7-fixes 4e6571bd: the devices dropped out).

use super::*;

#[test]
fn dinput7_interfaces_include_its_devices() {
    let ifaces = interfaces("dinput7");
    let names: Vec<&str> = ifaces.iter().map(|(i, _)| i.as_str()).collect();
    assert!(names.contains(&"IDirectInput7"), "{names:?}");
    assert!(names.contains(&"IDirectInputDevice8"), "{names:?}");
    assert!(!names.contains(&"IDirectInput8"), "{names:?}");
    assert!(
        FACTORIES
            .iter()
            .any(|r| *r == ("dinput", "DirectInputCreateA", "dinput7"))
    );
}

/// Each dinput7 interface's methods are classified under the DLL whose exports hold them:
/// IDirectInputDevice8's under dinput8 (implemented there), not dinput7 (where the keys don't
/// exist, so every device method read as missing; review of dinput7-fixes cb086865).
#[test]
fn dinput7_devices_are_classified_as_dinput8s() {
    let layout = crate::layout::Layout {
        modules: Vec::new(),
        bits: 32,
        builtins: HashMap::new(),
        layer: crate::layout::Layer::default(),
    };
    let ctx = Ctx {
        layout: &layout,
        have: winapi::EXPORT_KINDS
            .iter()
            .map(|(k, _)| k.to_string())
            .collect(),
        known: HashMap::new(),
    };
    let owned = interfaces_owned("dinput7");
    let (_, owner, methods) = owned
        .iter()
        .find(|(i, _, _)| i == "IDirectInputDevice8")
        .expect("dinput7's devices listed");
    assert_eq!(*owner, "dinput8");
    for m in [
        "GetCapabilities",
        "SetDataFormat",
        "Acquire",
        "GetDeviceState",
    ] {
        assert!(methods.iter().any(|x| x == m), "{m} in {methods:?}");
        assert!(
            !matches!(
                ctx.class(owner, &format!("IDirectInputDevice8::{m}")),
                Class::Missing
            ),
            "IDirectInputDevice8::{m} classified missing"
        );
        // Under dinput7 (the old classification) the keys don't exist.
        assert!(matches!(
            ctx.class("dinput7", &format!("IDirectInputDevice8::{m}")),
            Class::Missing
        ));
    }
    let (_, owner7, _) = owned
        .iter()
        .find(|(i, _, _)| i == "IDirectInput7")
        .expect("IDirectInput7 listed");
    assert_eq!(*owner7, "dinput7");
}

/// DirectInputCreateA hands out dinput7's object only when the layout makes both dinput7's
/// methods and dinput8's device methods (winapi dinput7::opted_in).
#[test]
fn dinput7_opt_in_needs_dinput8_devices_too() {
    let d = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(!dinput7_opted_in(&d(&["dinput7"])));
    assert!(!dinput7_opted_in(&d(&["dinput8"])));
    assert!(dinput7_opted_in(&d(&["dinput7", "dinput8"])));
}
