//! DirectSoundCapture's class object, ported from Wine's dlls/dsound/tests/capture.c (lines
//! 187-200) and propset.c (lines 205-214): DllGetClassObject hands it out as IClassFactory or
//! IUnknown; its CreateInstance answers E_NOINTERFACE for IKsPropertySet and, with no capture
//! object here, REGDB_E_CLASSNOTREG for IDirectSoundCapture (capture.c:198 takes S_OK or that).
//! DirectSoundCaptureCreate refuses an outer object leaving *ppDSC alone, DirectSoundCaptureCreate8
//! setting it to NULL (capture.c:745-748; Wine capture.c).

use super::*;
use crate::test_util::{context, in_own_process};

fn write_guid(ctx: &mut Context, at: u32, g: u128) {
    let b = g.to_be_bytes();
    ctx.memory
        .write::<u32>(at, u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    ctx.memory
        .write::<u16>(at + 4, u16::from_be_bytes([b[4], b[5]]));
    ctx.memory
        .write::<u16>(at + 6, u16::from_be_bytes([b[6], b[7]]));
    crate::guest::write_bytes(&mut ctx.memory, at + 8, &b[8..]);
}

#[test]
fn capture_class_object() {
    in_own_process(concat!(module_path!(), "::capture_class_object"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        unsafe { *std::ptr::addr_of_mut!(IClassFactory::VTABLE) = 0x5000 };
        let (clsid, iid, out) = (0x2000, 0x2010, 0x2020);
        for class in [CLSID_DIRECTSOUNDCAPTURE, CLSID_DIRECTSOUNDCAPTURE8] {
            write_guid(&mut ctx, clsid, class);
            for i in [IID_ICLASSFACTORY, IID_IUNKNOWN] {
                write_guid(&mut ctx, iid, i);
                assert_eq!(get_class_object(&mut ctx, clsid, iid, out), S_OK);
                assert_ne!(ctx.memory.read::<u32>(out), 0);
            }
            let cf = ctx.memory.read::<u32>(out);
            // IKsPropertySet {31efac30-515c-11d0-a9aa-00aa0061be93}.
            write_guid(&mut ctx, iid, 0x31efac30_515c_11d0_a9aa_00aa0061be93);
            assert_eq!(
                IClassFactory::CreateInstance(&mut ctx, cf, 0, iid, out),
                E_NOINTERFACE
            );
            write_guid(&mut ctx, iid, IID_IDIRECTSOUNDCAPTURE);
            assert_eq!(
                IClassFactory::CreateInstance(&mut ctx, cf, 0, iid, out),
                REGDB_E_CLASSNOTREG
            );
            assert_eq!(ctx.memory.read::<u32>(out), 0);
        }
    });
}

#[test]
fn capture_create_no_aggregation() {
    let mut ctx = context();
    let out = 0x2030;
    ctx.memory.write::<u32>(out, 0xdead_beef);
    assert_eq!(
        dsound::DirectSoundCaptureCreate(&mut ctx, 0, out, 0xdead_beef),
        CLASS_E_NOAGGREGATION
    );
    assert_eq!(ctx.memory.read::<u32>(out), 0xdead_beef);
    assert_eq!(
        dsound::DirectSoundCaptureCreate8(&mut ctx, 0, out, 0xdead_beef),
        CLASS_E_NOAGGREGATION
    );
    assert_eq!(ctx.memory.read::<u32>(out), 0);
}
