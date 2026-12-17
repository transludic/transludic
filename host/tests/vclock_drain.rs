//! Under the virtual clock (THESEUS_VCLOCK), a sound on a stream nothing plays drains for a
//! program that polls its play position in a loop without sleeping (issue 964): the clock
//! moved only on sleeps and clock reads, so the queue never emptied. Its own test binary: the
//! clock is chosen once per process, from the environment.

#[test]
fn a_null_stream_drains_for_a_program_spinning_on_its_position() {
    // SAFETY: the only test in this process; set before anything reads them.
    unsafe {
        for key in ["THESEUS_VCLOCK", "THESEUS_HEADLESS"] {
            for name in envvar::other_names(key) {
                std::env::remove_var(name);
            }
            std::env::set_var(key, "1");
        }
    }
    assert!(host::vclock::on());
    let stream = host::host().create_audio_stream(host::AudioSpec {
        sample_rate: 44100,
        channels: 2,
    });
    // 100 ms of 16-bit stereo.
    stream.put_data(&[0u8; 17640]);
    assert!(stream.queued_bytes() > 0, "queued");
    let polls = (0..10_000_000).position(|_| stream.queued_bytes() == 0);
    assert!(polls.is_some(), "still queued after 10M position reads");
}
