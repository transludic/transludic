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
