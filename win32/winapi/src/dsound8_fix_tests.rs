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

/// Issue 0935: SetFX. Expected values from Microsoft's IDirectSoundBuffer8::SetFX documentation
/// (remove all effects with a count of 0 and both pointers NULL; DSERR_CONTROLUNAVAIL without
/// DSBCAPS_CTRLFX; DSERR_INVALIDCALL while playing) and Wine's dlls/dsound/buffer.c
/// IDirectSoundBufferImpl_SetFX (E_INVALIDARG for a count without descriptions, or descriptions
/// or codes without a count), which agree.
#[test]
fn set_fx_removes_all_and_refuses_effects() {
    in_own_process(
        concat!(module_path!(), "::set_fx_removes_all_and_refuses_effects"),
        || {
            let mut ctx = context();
            const E_INVALIDARG: u32 = 0x8007_0057;
            const CONTROLUNAVAIL: u32 = 0x8878_001e;
            const INVALIDCALL: u32 = 0x8878_0032;
            let (fx, plain, playing, desc, codes) = (0x3100, 0x3200, 0x3300, 0x3400, 0x3500);
            dsound::insert_test_buffer_with(fx, dsound::DSBCAPS_FLAGS::CTRLFX, false);
            dsound::insert_test_buffer_with(plain, dsound::DSBCAPS_FLAGS::empty(), false);
            dsound::insert_test_buffer_with(playing, dsound::DSBCAPS_FLAGS::CTRLFX, true);
            // Removing every effect.
            assert_eq!(IDirectSoundBuffer8::SetFX(&mut ctx, fx, 0, 0, 0), S_OK);
            assert_eq!(
                IDirectSoundBuffer8::SetFX(&mut ctx, plain, 0, 0, 0),
                CONTROLUNAVAIL
            );
            assert_eq!(
                IDirectSoundBuffer8::SetFX(&mut ctx, playing, 0, 0, 0),
                INVALIDCALL
            );
            // A locked buffer (Lock without its Unlock) is refused too; unlocked, it's fine.
            // Wine: tests/dsound8.c (Lock, then SetFX: DSERR_INVALIDCALL); buffer.c lockedbytes.
            let (p1, b1, p2, b2) = (0x3600, 0x3604, 0x3608, 0x360c);
            assert_eq!(
                dsound::IDirectSoundBuffer::Lock(
                    &mut ctx,
                    fx,
                    0,
                    16,
                    p1,
                    b1,
                    p2,
                    b2,
                    dsound::DSBLOCK::empty()
                ),
                S_OK
            );
            assert_eq!(
                IDirectSoundBuffer8::SetFX(&mut ctx, fx, 0, 0, 0),
                INVALIDCALL
            );
            let ptr = ctx.memory.read::<u32>(p1);
            assert_eq!(
                dsound::IDirectSoundBuffer::Unlock(&mut ctx, fx, ptr, 16, 0, 0),
                S_OK
            );
            assert_eq!(IDirectSoundBuffer8::SetFX(&mut ctx, fx, 0, 0, 0), S_OK);
            // Malformed calls.
            assert_eq!(
                IDirectSoundBuffer8::SetFX(&mut ctx, fx, 1, 0, 0),
                E_INVALIDARG
            );
            assert_eq!(
                IDirectSoundBuffer8::SetFX(&mut ctx, fx, 0, desc, 0),
                E_INVALIDARG
            );
            assert_eq!(
                IDirectSoundBuffer8::SetFX(&mut ctx, fx, 0, 0, codes),
                E_INVALIDARG
            );
            // Effects asked for: refused, each code DSFXR_UNKNOWN (5).
            ctx.memory.write::<[u32; 2]>(codes, [0xdead, 0xdead]);
            assert_eq!(
                IDirectSoundBuffer8::SetFX(&mut ctx, fx, 2, desc, codes),
                CONTROLUNAVAIL
            );
            assert_eq!(ctx.memory.read::<[u32; 2]>(codes), [5, 5]);
            assert!(crate::faked::snapshot_json().contains("SetFX"));
        },
    );
}
