//! Issue 1254: through IDirectSound8, a DSBCAPS_CTRL3D secondary buffer must be mono and can't
//! have DSBCAPS_CTRLPAN; through IDirectSound both are taken. Ported from Wine's
//! dlls/dsound/tests/ds3d8.c test_secondary8 (lines 630-645); Wine: dsound.c
//! DirectSoundDevice_CreateSoundBuffer (from8).

use super::*;
use crate::test_util::{context, in_own_process};

const DS: u32 = 0x2100;
const OUT: u32 = 0x2010;
const CTRL3D: u32 = 0x10;
const CTRLPAN: u32 = 0x40;

/// A 4800-byte DSBUFFERDESC at 0x2300 with `flags`, its 16-bit 22050 Hz PCM format at 0x2400.
fn desc(ctx: &mut Context, flags: u32, channels: u16) -> u32 {
    let align = channels * 2;
    let mut f = Vec::new();
    f.extend(1u16.to_le_bytes());
    f.extend(channels.to_le_bytes());
    f.extend(22050u32.to_le_bytes());
    f.extend((22050 * u32::from(align)).to_le_bytes());
    f.extend(align.to_le_bytes());
    f.extend(16u16.to_le_bytes());
    f.extend(0u16.to_le_bytes());
    crate::guest::write_bytes(&mut ctx.memory, 0x2400, &f);
    ctx.memory
        .write::<[u32; 9]>(0x2300, [36, flags, 4800, 0, 0x2400, 0, 0, 0, 0]);
    0x2300
}

#[test]
fn ds8_3d_buffer_mono_without_pan() {
    in_own_process(
        concat!(module_path!(), "::ds8_3d_buffer_mono_without_pan"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            device::register(DS, true);
            let ds8_vtable = 0x5200;
            unsafe {
                *std::ptr::addr_of_mut!(crate::dsound8::IDirectSound8::VTABLE) = ds8_vtable;
                *std::ptr::addr_of_mut!(IDirectSoundBuffer::VTABLE) = 0x5400;
            }
            // Through IDirectSound8 (the object's vtable is IDirectSound8's).
            ctx.memory.write::<u32>(DS, ds8_vtable);
            let d = desc(ctx, CTRL3D, 2);
            assert_eq!(
                IDirectSound::CreateSoundBuffer(ctx, DS, d, OUT, 0),
                DSERR_INVALIDPARAM
            );
            let d = desc(ctx, CTRL3D | CTRLPAN, 1);
            assert_eq!(
                IDirectSound::CreateSoundBuffer(ctx, DS, d, OUT, 0),
                DSERR_INVALIDPARAM
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            // Through IDirectSound: the same descriptions pass these checks.
            ctx.memory.write::<u32>(DS, 0x5300);
            let d = desc(ctx, CTRL3D, 2);
            assert_eq!(IDirectSound::CreateSoundBuffer(ctx, DS, d, OUT, 0), DS_OK);
            let d = desc(ctx, CTRL3D | CTRLPAN, 1);
            assert_eq!(IDirectSound::CreateSoundBuffer(ctx, DS, d, OUT, 0), DS_OK);
        },
    );
}
