//! CLSID_MMDeviceEnumerator (Core Audio, mmdevapi), which Crysis asks CoCreateInstance for with
//! IID_IMMDeviceEnumerator. The class is Vista's: on Windows XP, which Crysis supports, it isn't
//! registered, CoCreateInstance answers REGDB_E_CLASSNOTREG with a NULL object, and the game uses
//! DirectSound instead. winapi follows XP here (the release-era rule), counted as a faked class.
//! IMMDeviceEnumerator, IMMEndpoint, IAudioClient, IAudioRenderClient and IAudioCaptureClient
//! are only reached through this object, so none of them is ever handed out.

use super::*;

fn guid(g: u128) -> [u8; 16] {
    let (d1, d2, d3) = (
        ((g >> 96) as u32).to_le_bytes(),
        ((g >> 80) as u16).to_le_bytes(),
        ((g >> 64) as u16).to_le_bytes(),
    );
    let d4 = (g as u64).to_be_bytes();
    let mut b = [0u8; 16];
    let bytes = d1.iter().chain(&d2).chain(&d3).chain(&d4);
    for (dst, src) in b.iter_mut().zip(bytes) {
        *dst = *src;
    }
    b
}

#[test]
fn mm_device_enumerator_not_registered_as_on_xp() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::mm_device_enumerator_not_registered_as_on_xp"
        ),
        || {
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            let mut ctx = crate::test_util::context();
            let (clsid, riid, ppv) = (0x2000, 0x2010, 0x2020);
            // CLSID_MMDeviceEnumerator, IID_IMMDeviceEnumerator.
            let class = guid(0xbcde0395_e52f_467c_8e3d_c4579291692e);
            ctx.memory.write(clsid, class);
            ctx.memory
                .write(riid, guid(0xa95664d2_9614_4f35_a746_de8db63617e6));
            assert_eq!(
                crate::faked::guid_name(&class),
                Some("CLSID_MMDeviceEnumerator")
            );
            ctx.memory.write::<u32>(ppv, 0xdead_beef);
            // CLSCTX_ALL, as Crysis passes it.
            assert_eq!(
                CoCreateInstance(&mut ctx, clsid, 0, 0x17, riid, ppv),
                crate::com::REGDB_E_CLASSNOTREG
            );
            assert_eq!(ctx.memory.read::<u32>(ppv), 0);
            let what = crate::faked::guid_text(&class);
            assert!(crate::faked::snapshot().iter().any(|(kind, area, w, n)| {
                *kind == "class" && *area == "ole32" && w.contains(&what) && *n >= 1
            }));
        },
    );
}
