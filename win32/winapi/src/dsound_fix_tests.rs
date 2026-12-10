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

/// Issue 0936: CreateSoundBuffer with nowhere to put the buffer is DSERR_INVALIDPARAM, and an
/// outer unknown DSERR_NOAGGREGATION with the out pointer NULL (Wine: dsound.c
/// DirectSoundDevice_CreateSoundBuffer); before, an assert and a write to address 0.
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
