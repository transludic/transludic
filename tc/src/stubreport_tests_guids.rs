//! The GUID scan (issues 1139, 1140).

use super::{guid_sites, guid_status};
use std::collections::HashMap;

fn decode(text: &[u8], start: u32) -> Vec<iced_x86::Instruction> {
    iced_x86::Decoder::with_ip(32, text, start as u64, iced_x86::DecoderOptions::NONE)
        .into_iter()
        .collect()
}

#[test]
fn guid_bytes_across_instructions_are_not_a_reference() {
    // Issue 1139. A GUID at 0x5d8a10. `nop; mov edx,[esp+10h]; mov bl,[ebp+0]` (90 8B 54 24 10
    // 8A 5D 00) spells 10 8A 5D 00 across the two movs, at an aligned offset (4): not a
    // reference. `push offset` it (68 10 8A 5D 00) is, at the push.
    let at = HashMap::from([(0x5d_8a10u32, 0usize)]);
    let start = 0x40_1000;
    let mut text = vec![0x90, 0x8b, 0x54, 0x24, 0x10, 0x8a, 0x5d, 0x00];
    let code = decode(&text, start);
    assert!(guid_sites(&text, start, code.iter(), &at).is_empty());
    text.extend([0x68, 0x10, 0x8a, 0x5d, 0x00, 0xc3]);
    let code = decode(&text, start);
    let sites = guid_sites(&text, start, code.iter(), &at);
    assert_eq!(sites, vec![(start + 8, 0, false)]);
    // Code gather never decoded (here: a push at an odd offset after the decoded part), and
    // data words: found at any offset, once each.
    text.extend([0x90, 0x68, 0x10, 0x8a, 0x5d, 0x00, 0x10, 0x8a, 0x5d, 0x00]);
    let sites = guid_sites(&text, start, code.iter(), &at);
    assert_eq!(
        sites,
        vec![
            (start + 8, 0, false),
            (start + 16, 0, false),
            (start + 20, 0, false)
        ]
    );
}

#[test]
fn device2a_is_served_by_dinput8s_device() {
    // Issue 1140. QueryInterface for IDirectInputDevice2A/7A gets dinput8's IDirectInputDevice8,
    // whose vtable begins with their methods: scored on 2A's 24 (27 with IUnknown's, dinput.h)
    // and 7A's 26. 2W/7W, which that object doesn't list, stay missing.
    let (status, methods, _) = guid_status("IID_IDirectInputDevice2A");
    assert_ne!(status, "missing");
    assert_eq!(methods, 24);
    assert_eq!(guid_status("IID_IDirectInputDevice7A").1, 26);
    assert_eq!(guid_status("IID_IDirectInputDevice2W").0, "missing");
}
