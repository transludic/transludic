//! IDirectSound's device state as Wine's tests expect it: dsound/tests/dsound.c IDirectSound_test
//! (an object CoCreateInstance made, before and after Initialize; Compact and
//! GetSpeakerConfig), dsound8.c test_COM (one count for IDirectSound and IDirectSound8), and
//! dsound.c test_primary's and test_secondary's buffer descriptions. Expected values are Wine's.

use super::*;
use crate::test_util::{context, in_own_process};

const DS: u32 = 0x2100;
const OUT: u32 = 0x2010;

// Ported from Wine's dlls/dsound/tests/dsound.c IDirectSound_test (lines 106-175)
#[test]
fn uninitialized_then_initialized_as_wine() {
    in_own_process(
        concat!(module_path!(), "::uninitialized_then_initialized_as_wine"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init();
            device::register(DS, false);
            let caps = 0x2200;
            ctx.memory.write::<u32>(caps, 96);
            assert_eq!(IDirectSound::GetCaps(ctx, DS, 0), DSERR_UNINITIALIZED);
            assert_eq!(IDirectSound::GetCaps(ctx, DS, caps), DSERR_UNINITIALIZED);
            assert_eq!(IDirectSound::Compact(ctx, DS), DSERR_UNINITIALIZED);
            assert_eq!(
                IDirectSound::GetSpeakerConfig(ctx, DS, OUT),
                DSERR_UNINITIALIZED
            );
            assert_eq!(
                IDirectSound::CreateSoundBuffer(ctx, DS, 0x2300, OUT, 0),
                DSERR_UNINITIALIZED
            );
            assert_eq!(IDirectSound::Initialize(ctx, DS, 0), DS_OK);
            assert_eq!(
                IDirectSound::Initialize(ctx, DS, 0),
                DSERR_ALREADYINITIALIZED
            );
            assert_eq!(IDirectSound::GetCaps(ctx, DS, 0), DSERR_INVALIDPARAM);
            assert_eq!(IDirectSound::Compact(ctx, DS), DSERR_PRIOLEVELNEEDED);
            assert_eq!(IDirectSound::SetCooperativeLevel(ctx, DS, 0, 2), DS_OK);
            assert_eq!(IDirectSound::Compact(ctx, DS), DS_OK);
            assert_eq!(
                IDirectSound::GetSpeakerConfig(ctx, DS, 0),
                DSERR_INVALIDPARAM
            );
            assert_eq!(IDirectSound::GetSpeakerConfig(ctx, DS, OUT), DS_OK);
        },
    );
}

// Ported from Wine's dlls/dsound/tests/dsound8.c test_COM ("Same refcount for IDirectSound and
// IDirectSound8")
#[test]
fn shared_reference_count_as_wine() {
    in_own_process(
        concat!(module_path!(), "::shared_reference_count_as_wine"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init();
            device::register(DS, true);
            assert_eq!(IDirectSound::AddRef(ctx, DS), 2);
            assert_eq!(IDirectSound::AddRef(ctx, DS), 3);
            assert_eq!(IDirectSound::Release(ctx, DS), 2);
            assert_eq!(IDirectSound::Release(ctx, DS), 1);
            assert_eq!(IDirectSound::Release(ctx, DS), 0);
        },
    );
}

/// A DSBUFFERDESC at 0x2300 with `flags`, 4800 bytes and the format at 0x2400 (or none).
fn desc(ctx: &mut Context, size: u32, flags: u32, fmt: u32) -> u32 {
    ctx.memory
        .write::<[u32; 9]>(0x2300, [size, flags, 4800, 0, fmt, 0, 0, 0, 0]);
    0x2300
}

/// WAVEFORMATEX(TENSIBLE) at 0x2400: tag, channels, rate, bits, cbSize, then the extensible
/// part (valid bits, SubFormat's first byte with the KSDATAFORMAT tail, or all zero).
fn wfx(ctx: &mut Context, tag: u16, ch: u16, bits: u16, cb: u16, ext: Option<(u16, u8)>) {
    let align = ch * bits / 8;
    let mut b = Vec::new();
    b.extend(tag.to_le_bytes());
    b.extend(ch.to_le_bytes());
    b.extend(22050u32.to_le_bytes());
    b.extend((22050 * u32::from(align)).to_le_bytes());
    b.extend(align.to_le_bytes());
    b.extend(bits.to_le_bytes());
    b.extend(cb.to_le_bytes());
    let (valid, sub) = ext.unwrap_or((0, 0));
    b.extend(valid.to_le_bytes());
    b.extend(3u32.to_le_bytes()); // dwChannelMask
    let tail = [0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71];
    b.extend([sub, 0, 0, 0]);
    b.extend(if sub == 0 { [0; 12] } else { tail });
    crate::guest::write_bytes(&mut ctx.memory, 0x2400, &b);
}

// Ported from Wine's dlls/dsound/tests/dsound.c test_primary (lines 437-470) and
// test_secondary (lines 768-855)
#[test]
fn buffer_descriptions_as_wine() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let check = |ctx: &mut Context| {
        let d = crate::Ptr::<DSBUFFERDESC>::new(0x2300)
            .read(&ctx.memory)
            .expect("the description");
        check_desc(ctx, &d)
    };
    // A primary buffer with a format; a secondary one without.
    desc(ctx, 36, 1, 0x2400);
    assert_eq!(check(ctx), Err(DSERR_INVALIDPARAM));
    desc(ctx, 36, 0, 0);
    assert_eq!(check(ctx), Err(DSERR_INVALIDPARAM));
    desc(ctx, 36, 0x10000, 0x2400);
    wfx(ctx, 1, 2, 16, 0, None);
    assert_eq!(check(ctx), Ok(()));
    // WAVE_FORMAT_EXTENSIBLE: cbSize 1; 23; 22 with a GUID_NULL SubFormat; valid bits too many.
    wfx(ctx, 0xfffe, 2, 16, 1, Some((16, 1)));
    assert_eq!(check(ctx), Err(DSERR_INVALIDPARAM));
    wfx(ctx, 0xfffe, 2, 16, 23, Some((16, 1)));
    assert_eq!(check(ctx), Err(DSERR_CONTROLUNAVAIL));
    wfx(ctx, 0xfffe, 2, 16, 22, Some((16, 0)));
    assert_eq!(check(ctx), Err(DSERR_INVALIDPARAM));
    wfx(ctx, 0xfffe, 2, 16, 22, Some((17, 1)));
    assert_eq!(check(ctx), Err(DSERR_INVALIDPARAM));
    wfx(ctx, 0xfffe, 2, 16, 22, Some((16, 1)));
    assert_eq!(check(ctx), Ok(()));
    // Three channels of plain PCM; a tag we can't mix.
    wfx(ctx, 1, 3, 16, 0, None);
    assert_eq!(check(ctx), Err(DSERR_INVALIDPARAM));
    wfx(ctx, 2, 2, 16, 0, None);
    assert_eq!(check(ctx), Err(0x8000_4001));
}

/// CreateSoundBuffer takes a DSBUFFERDESC (36 bytes) or a DSBUFFERDESC1 (20 bytes, as DirectX
/// 3-6 programs pass it) and refuses any other dwSize with DSERR_INVALIDPARAM. Expected values
/// are Microsoft's (dsound.h: DSBUFFERDESC1 is DSBUFFERDESC without guid3DAlgorithm) and Wine's
/// (dsound.c DirectSoundDevice_CreateSoundBuffer: sizeof(DSBUFFERDESC) or sizeof(DSBUFFERDESC1)).
/// A tag the mixer can't play (E_NOTIMPL) shows the description was taken past its size.
#[test]
fn buffer_description_sizes() {
    in_own_process(
        concat!(module_path!(), "::buffer_description_sizes"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init();
            device::register(DS, true);
            wfx(ctx, 2, 2, 16, 0, None);
            for (size, want) in [
                (20, 0x8000_4001),
                (36, 0x8000_4001),
                (32, DSERR_INVALIDPARAM),
            ] {
                let d = desc(ctx, size, 0, 0x2400);
                assert_eq!(
                    IDirectSound::CreateSoundBuffer(ctx, DS, d, OUT, 0),
                    want,
                    "dwSize {size}"
                );
            }
        },
    );
}

/// A device's record goes once neither its count nor its IUnknown's is held, and IID_IUnknown
/// asked of the IUnknown itself counts once (Wine: dsound.c IUnknownImpl_QueryInterface AddRefs
/// the inner IUnknown once).
#[test]
fn device_records_released_and_unknown_counted_once() {
    in_own_process(
        concat!(
            module_path!(),
            "::device_records_released_and_unknown_counted_once"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            init();
            unsafe { *std::ptr::addr_of_mut!(IDirectSound::VTABLE) = 0x5000 };
            ctx.memory.write::<u32>(DS, 0x5000);
            device::register(DS, true);
            assert_eq!(device::count(), 1);
            // IID_IUnknown {00000000-0000-0000-C000-000000000046}.
            let riid = 0x2600;
            ctx.memory
                .write::<[u8; 16]>(riid, [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
            assert_eq!(IDirectSound::QueryInterface(ctx, DS, riid, OUT), DS_OK);
            let unk = ctx.memory.read::<u32>(OUT);
            assert_ne!(unk, DS);
            assert_eq!(IDirectSound::QueryInterface(ctx, unk, riid, OUT), DS_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), unk);
            // Two references to the IUnknown: the second Release leaves none.
            assert_eq!(IDirectSound::Release(ctx, unk), 1);
            assert_eq!(IDirectSound::Release(ctx, unk), 0);
            assert_eq!(device::count(), 1);
            assert_eq!(IDirectSound::Release(ctx, DS), 0);
            assert_eq!(device::count(), 0);
        },
    );
}
