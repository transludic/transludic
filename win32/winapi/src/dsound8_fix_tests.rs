//! Issue 0932: IDirectSoundBuffer8::QueryInterface answers IKsPropertySet as the DirectSound
//! buffer does (Wine: one QueryInterface, dlls/dsound/buffer.c
//! IDirectSoundBufferImpl_QueryInterface, IID_IKsPropertySet granted), and tells IIDs apart by
//! the whole GUID.

use super::*;
use crate::test_util::{context, in_own_process};

#[test]
fn buffer8_query_ks_property_set_and_whole_guids() {
    in_own_process(
        concat!(
            module_path!(),
            "::buffer8_query_ks_property_set_and_whole_guids"
        ),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            unsafe {
                *std::ptr::addr_of_mut!(crate::dsound_propset::IKsPropertySet::VTABLE) = 0x5000
            };
            let (buf, riid, out) = (0x3100, 0x3000, 0x3020);
            dsound::insert_test_buffer(buf);
            let put = |ctx: &mut Context, g: u128| {
                let mut bytes = [0u8; 16];
                bytes[..4].copy_from_slice(&((g >> 96) as u32).to_le_bytes());
                bytes[4..6].copy_from_slice(&((g >> 80) as u16).to_le_bytes());
                bytes[6..8].copy_from_slice(&((g >> 64) as u16).to_le_bytes());
                bytes[8..].copy_from_slice(&(g as u64).to_be_bytes());
                ctx.memory.write::<[u8; 16]>(riid, bytes);
            };
            // IID_IKsPropertySet.
            put(&mut ctx, 0x31efac30_515c_11d0_a9aa_00aa0061be93);
            assert_eq!(buffer_query(&mut ctx, buf, riid, out), S_OK);
            let ks = ctx.memory.read::<u32>(out);
            assert!(ks != 0 && ks != buf);
            // IID_IDirectSoundBuffer8: the buffer.
            put(&mut ctx, 0x6825a449_7524_4d82_920f_50e36ab3ab1e);
            assert_eq!(buffer_query(&mut ctx, buf, riid, out), S_OK);
            assert_eq!(ctx.memory.read::<u32>(out), buf);
            // A GUID whose Data1 is 0 but isn't IUnknown.
            put(&mut ctx, 0x00000000_1111_2222_3333_444455556666);
            assert_eq!(buffer_query(&mut ctx, buf, riid, out), E_NOINTERFACE);
        },
    );
}

/// Issue 0933: an interface a DirectSoundCreate (DS1) buffer handed out isn't granted
/// IDirectSoundBuffer8 (its vtable has no such methods); one a DS8 buffer handed out is.
#[test]
fn handed_out_interfaces_answer_as_their_buffer() {
    in_own_process(
        concat!(
            module_path!(),
            "::handed_out_interfaces_answer_as_their_buffer"
        ),
        || {
            let mut ctx = context();
            let (ds1, ds8, riid, out) = (0x3100, 0x3200, 0x3000, 0x3020);
            dsound::insert_test_buffer(ds1);
            dsound::insert_test_buffer(ds8);
            unsafe { *std::ptr::addr_of_mut!(IDirectSoundBuffer8::VTABLE) = 0x5000 };
            ctx.memory.write::<u32>(ds1, 0x5100);
            ctx.memory.write::<u32>(ds8, 0x5000);
            // IID_IDirectSoundBuffer8 {6825A449-7524-4D82-920F-50E36AB3AB1E}.
            ctx.memory.write::<[u8; 16]>(
                riid,
                [
                    0x49, 0xa4, 0x25, 0x68, 0x24, 0x75, 0x82, 0x4d, 0x92, 0x0f, 0x50, 0xe3, 0x6a,
                    0xb3, 0xab, 0x1e,
                ],
            );
            assert_eq!(query_as_buffer(&mut ctx, ds8, riid, out), S_OK);
            assert_eq!(ctx.memory.read::<u32>(out), ds8);
            assert_eq!(query_as_buffer(&mut ctx, ds1, riid, out), E_NOINTERFACE);
        },
    );
}
