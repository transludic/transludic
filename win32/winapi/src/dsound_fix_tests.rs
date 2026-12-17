//! Fixes from the retro review of dsound (issues 0929-0938): each test fails without its fix.
//! Expected values are Wine's (dlls/dsound) behaviour.

use super::edge_tests::buffer;
use super::*;

/// Issue 0929: a one-shot buffer with a DSBPN_OFFSETSTOP notification that plays to its end
/// signals it (Wine: mixer.c cp_fields stops it, DSOUND_CheckEvent signals the OFFSETSTOP
/// events), as Stop does.
#[test]
fn one_shot_end_signals_offset_stop() {
    let mut b = buffer(64, 1, 16); // 32 frames
    b.caps_flags = DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY;
    b.notifies = vec![(DSBPN_OFFSETSTOP, 77), (0, 5)];
    b.playing = true;
    let mem = runtime::Memory::leak_new(1 << 20);
    let filter = Filter::new(HOST_RATE, HOST_RATE);
    let mut scratch = Default::default();
    let mut out = vec![(0f32, 0f32); 4096];
    b.mix(&mem, &mut out, &filter, &mut scratch);
    assert!(!b.playing);
    assert!(b.events.contains(&77), "events {:?}", b.events);
}

/// A looping buffer that keeps playing never signals DSBPN_OFFSETSTOP from the mixer.
#[test]
fn looping_buffer_no_offset_stop() {
    let mut b = buffer(64, 1, 16);
    b.caps_flags = DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY;
    b.notifies = vec![(DSBPN_OFFSETSTOP, 77)];
    b.playing = true;
    b.looping = true;
    let mem = runtime::Memory::leak_new(1 << 20);
    let filter = Filter::new(HOST_RATE, HOST_RATE);
    let mut scratch = Default::default();
    let mut out = vec![(0f32, 0f32); 4096];
    b.mix(&mem, &mut out, &filter, &mut scratch);
    assert!(b.playing);
    assert!(!b.events.contains(&77));
}

/// Issue 0931: SetFrequency outside DSBFREQUENCY_MIN..MAX is DSERR_INVALIDPARAM, and 0
/// (DSBFREQUENCY_ORIGINAL) goes back to the creation rate (Wine: buffer.c
/// IDirectSoundBufferImpl_SetFrequency).
#[test]
fn set_frequency_range_and_original() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_frequency_range_and_original"),
        || {
            let mut ctx = crate::test_util::context();
            init();
            let obj = 0x3300;
            let mut b = buffer(64, 1, 16);
            b.caps_flags = DSBCAPS_FLAGS::CTRLFREQUENCY;
            lock().buffers.insert(obj, b);
            let rate = |_: ()| lock().buffers.get(&obj).map_or(0, |b| b.format.rate);
            for bad in [99, 200_001, u32::MAX] {
                assert_eq!(
                    IDirectSoundBuffer::SetFrequency(&mut ctx, obj, bad),
                    DSERR_INVALIDPARAM
                );
            }
            assert_eq!(rate(()), 22050);
            assert_eq!(
                IDirectSoundBuffer::SetFrequency(&mut ctx, obj, 44100),
                DS_OK
            );
            assert_eq!(rate(()), 44100);
            assert_eq!(IDirectSoundBuffer::SetFrequency(&mut ctx, obj, 0), DS_OK);
            assert_eq!(rate(()), 22050);
        },
    );
}

/// Issue 0936: CreateSoundBuffer with nowhere to put the buffer is DSERR_INVALIDPARAM (Wine:
/// dsound.c DirectSoundDevice_CreateSoundBuffer), and an outer unknown DSERR_NOAGGREGATION with
/// the out pointer NULL (Microsoft's IDirectSound8::CreateSoundBuffer documentation: pUnkOuter
/// "must be NULL", DSERR_NOAGGREGATION among its errors; Wine doesn't check it); before, an
/// assert and a write to address 0.
#[test]
fn create_sound_buffer_out_and_aggregation() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::create_sound_buffer_out_and_aggregation"),
        || {
            let mut ctx = crate::test_util::context();
            init();
            let (ds, desc, out) = (0x3400, 0x3500, 0x3600);
            device::register(ds, true);
            ctx.memory
                .write::<[u32; 9]>(desc, [36, 1, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(
                IDirectSound::CreateSoundBuffer(&mut ctx, ds, desc, 0, 0),
                DSERR_INVALIDPARAM
            );
            ctx.memory.write::<u32>(out, 0xdead);
            assert_eq!(
                IDirectSound::CreateSoundBuffer(&mut ctx, ds, desc, out, 0x7777),
                0x8004_0110
            );
            assert_eq!(ctx.memory.read::<u32>(out), 0);
        },
    );
}

/// Issue 0930: SetPosition(DS3D_DEFERRED) then SetMinDistance(DS3D_IMMEDIATE) keeps the
/// position (Wine stores deferred values in place: sound3d.c IDirectSound3DBufferImpl_Set*);
/// the listener's SetRolloffFactor(DEFERRED), SetPosition(IMMEDIATE), CommitDeferredSettings
/// keeps the position.
#[test]
fn deferred_then_immediate_3d() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::deferred_then_immediate_3d"),
        || {
            let _ctx = crate::test_util::context();
            init();
            let obj = 0x3700;
            let mut b = buffer(64, 1, 16);
            b.caps_flags = DSBCAPS_FLAGS::CTRL3D;
            b.ds3d = Some(Default::default());
            lock().buffers.insert(obj, b);
            assert!(set_3d(obj, true, |p| p.position = [1.0, 2.0, 3.0]));
            assert!(set_3d(obj, false, |p| p.min_distance = 5.0));
            let p = get_3d(obj).expect("3D parameters");
            assert_eq!(p.position, [1.0, 2.0, 3.0]);
            assert_eq!(p.min_distance, 5.0);
            commit_3d();
            assert_eq!(get_3d(obj).map(|p| p.position), Some([1.0, 2.0, 3.0]));

            set_listener(true, |l| l.rolloff_factor = 2.0);
            set_listener(false, |l| l.position = [4.0, 5.0, 6.0]);
            commit_3d();
            let l = get_listener();
            assert_eq!(l.position, [4.0, 5.0, 6.0]);
            assert_eq!(l.rolloff_factor, 2.0);
        },
    );
}

/// The import sweep's gpa:DirectSoundCreate (Bink asks dsound for it with GetProcAddress): it is
/// one of dsound's dynamic exports, and that name is an implemented builtin.
#[test]
fn direct_sound_create_has_an_address() {
    let names: Vec<&str> = crate::dynamic_exports()
        .filter(|(d, _)| *d == "dsound")
        .flat_map(|(_, n)| n.iter().copied())
        .collect();
    assert!(names.contains(&"DirectSoundCreate"));
    assert!(
        crate::BUILTIN_TABLE
            .binary_search_by(|(k, _)| (*k).cmp("dsound::DirectSoundCreate"))
            .is_ok()
    );
}

// Ported from Wine's dlls/dsound/tests/duplex.c test_create (lines 180-215; Wine-oracle: the
// codes it accepts without a capture device)
/// DirectSoundFullDuplexCreate: NULL ppDSFD is DSERR_INVALIDPARAM, an outer unknown
/// DSERR_NOAGGREGATION with *ppDSFD NULL (Wine: duplex.c DirectSoundFullDuplexCreate); without a capture device, creating with the default
/// devices fails as Wine's test allows (DSERR_NODRIVER, DSERR_ALLOCATED, E_FAIL or
/// DSERR_INVALIDCALL), *ppDSFD NULL; and the playback and capture devices swapped fail with
/// DSERR_NODRIVER or DSERR_INVALIDCALL.
#[test]
fn full_duplex_create() {
    crate::test_util::in_own_process(concat!(module_path!(), "::full_duplex_create"), || {
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        init();
        // Vtables a translated program would have (their addresses only matter as identities).
        unsafe {
            *std::ptr::addr_of_mut!(crate::dsound8::FullDuplexUnknown::VTABLE) = 0x5000;
            *std::ptr::addr_of_mut!(crate::dsound8::IDirectSoundFullDuplex::VTABLE) = 0x5100;
            *std::ptr::addr_of_mut!(crate::dsound8::IDirectSound8::VTABLE) = 0x5200;
            *std::ptr::addr_of_mut!(IDirectSound::VTABLE) = 0x5300;
            *std::ptr::addr_of_mut!(IDirectSoundBuffer::VTABLE) = 0x5400;
            *std::ptr::addr_of_mut!(crate::dsound8::IDirectSoundBuffer8::VTABLE) = 0x5500;
        }
        let (cdesc, desc, out, cbuf, buf, guids) = (0x3000, 0x3100, 0x3200, 0x3204, 0x3208, 0x3300);
        // Wine's test's descriptions: 8000 Hz mono 16-bit PCM, 8192 bytes; capture
        // DSCBCAPS_WAVEMAPPED (a 28-byte DSCBUFFERDESC on 32-bit), render DSBCAPS_GLOBALFOCUS.
        let wfex = 0x3400;
        ctx.memory
            .write::<[u16; 9]>(wfex, [1, 1, 8000, 0, 16000, 0, 2, 16, 0]);
        ctx.memory
            .write::<[u32; 9]>(cdesc, [28, 0x8000_0000, 8192, 0, wfex, 0, 0, 0, 0]);
        ctx.memory
            .write::<[u32; 9]>(desc, [36, 0x8000, 8192, 0, wfex, 0, 0, 0, 0]);
        let create = |ctx: &mut Context, cap: u32, play: u32, ppdsfd: u32, outer: u32| {
            DirectSoundFullDuplexCreate(ctx, cap, play, cdesc, desc, 0, 3, ppdsfd, cbuf, buf, outer)
        };
        assert_eq!(create(ctx, 0, 0, 0, 0), DSERR_INVALIDPARAM);
        ctx.memory.write::<u32>(out, 0xdead);
        assert_eq!(create(ctx, 0, 0, out, 0x7777), 0x8004_0110);
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        const NODRIVER: u32 = 0x8878_0078;
        const ALLOCATED: u32 = 0x8878_000a;
        const E_FAIL: u32 = 0x8000_4005;
        const INVALIDCALL: u32 = 0x8878_0032;
        ctx.memory.write::<u32>(out, 0xdead);
        let hr = create(ctx, 0, 0, out, 0);
        assert!(
            [NODRIVER, ALLOCATED, E_FAIL, INVALIDCALL].contains(&hr),
            "{hr:#x}"
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        // DSDEVID_DefaultVoicePlayback {DEF00002-...} as the capture device, and
        // DSDEVID_DefaultVoiceCapture {DEF00003-...} as the playback one.
        let tail = [
            0x6d, 0x9c, 0xed, 0x47, 0xaa, 0xf1, 0x4d, 0xda, 0x8f, 0x2b, 0x5c, 0x03,
        ];
        for (i, data1) in [0xdef0_0002u32, 0xdef0_0003].into_iter().enumerate() {
            let at = guids + 16 * i as u32;
            ctx.memory.write::<u32>(at, data1);
            ctx.memory.write::<[u8; 12]>(at + 4, tail);
        }
        let hr = create(ctx, guids, guids + 16, out, 0);
        assert!([NODRIVER, INVALIDCALL].contains(&hr), "{hr:#x}");
        assert_eq!(ctx.memory.read::<u32>(out), 0);
    });
}
