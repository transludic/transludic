//! nodev.rs's calls against Wine 12 with no wave input, mixer or MIDI device: every expected value
//! is a line of nodev_wine_probe.txt, the output of deusex-web's tools/wineprobe/winmm_nodev.c.
// provenance: clean tools/wineprobe/winmm_nodev.c (Wine 12 run outputs)

use super::*;

const PROBE: &str = include_str!("nodev_wine_probe.txt");

/// The rest of the probe's line `name` (after "name ").
fn probe(name: &str) -> &'static str {
    PROBE
        .lines()
        .find_map(|l| l.strip_prefix(name).and_then(|r| r.strip_prefix(' ')))
        .unwrap_or_else(|| panic!("no probe line {name}"))
}

/// The ret= of the probe's line `name`.
fn ret(name: &str) -> u32 {
    probe(name)
        .strip_prefix("ret=")
        .and_then(|r| r.split(' ').next())
        .and_then(|r| r.parse().ok())
        .unwrap_or_else(|| panic!("no ret in {name}"))
}

const BAD: u32 = 0xdead;
const MAPPER: u32 = u32::MAX;
const BUF: u32 = 0x2000;
const OUT: u32 = 0x3000;
const OUT2: u32 = 0x3010;
const TEXT: u32 = 0x4000;

fn cstr(ctx: &Context, addr: u32) -> String {
    let b = crate::guest::bytes(&ctx.memory, addr, 256).unwrap();
    String::from_utf8_lossy(b.split(|&c| c == 0).next().unwrap()).into_owned()
}

/// "kept", "set" or "null": what an open did to a handle that held BAD.
fn handle(ctx: &Context, addr: u32) -> &'static str {
    match ctx.memory.read::<u32>(addr) {
        BAD => "kept",
        0 => "null",
        _ => "set",
    }
}

#[test]
fn wave_in() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    assert_eq!(waveInGetNumDevs(ctx), ret("waveingetnumdevs"));
    assert_eq!(
        waveInGetDevCapsA(ctx, 0, BUF, 48),
        ret("waveingetdevcapsa0")
    );
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xcc; 80]));
    let r = waveInGetDevCapsA(ctx, MAPPER, BUF, 48);
    let caps = crate::guest::bytes(&ctx.memory, BUF, 48).unwrap().to_vec();
    let u16_at = |o: usize| u16::from_le_bytes([caps[o], caps[o + 1]]);
    let u32_at = |o: usize| u32::from_le_bytes([caps[o], caps[o + 1], caps[o + 2], caps[o + 3]]);
    assert_eq!(
        format!(
            "ret={r} mid={:x} pid={:x} ver={:x} name={} formats={:x} channels={} res={:x}",
            u16_at(0),
            u16_at(2),
            u32_at(4),
            cstr(ctx, BUF + 8),
            u32_at(40),
            u16_at(44),
            u16_at(46)
        ),
        probe("waveingetdevcapsa_mapper")
    );
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xcc; 80]));
    let r = waveInGetDevCapsA(ctx, MAPPER, BUF, 8);
    assert_eq!(
        format!("ret={r} name0={:x}", ctx.memory.read::<u8>(BUF + 8)),
        probe("waveingetdevcapsa_mapper8")
    );
    assert_eq!(
        waveInGetDevCapsA(ctx, 0, 0, 48),
        ret("waveingetdevcapsa_null")
    );
    assert_eq!(
        waveInGetDevCapsW(ctx, 0, BUF, 80),
        ret("waveingetdevcapsw0")
    );
    assert_eq!(
        waveInGetDevCapsW(ctx, MAPPER, BUF, 80),
        ret("waveingetdevcapsw_mapper")
    );
    // "Wine Sound Mapper" in UTF-16 at szPname.
    assert_eq!(ctx.memory.read::<u16>(BUF + 8), u16::from(b'W'));

    // WAVEFORMATEX: PCM, 2 channels, 44100, 16 bits.
    let fmt = 0x2800;
    ctx.memory.write::<[u16; 2]>(fmt, [1, 2]);
    ctx.memory.write::<[u32; 2]>(fmt + 4, [44100, 176400]);
    ctx.memory.write::<[u16; 3]>(fmt + 12, [4, 16, 0]);
    ctx.memory.write::<u32>(OUT, BAD);
    let r = waveInOpen(ctx, OUT, 0, fmt, 0, 0, 0);
    assert_eq!(
        format!("ret={r} h={}", handle(ctx, OUT)),
        probe("waveinopen0")
    );
    let r = waveInOpen(ctx, OUT, MAPPER, fmt, 0, 0, 0);
    assert_eq!(
        format!("ret={r} h={}", handle(ctx, OUT)),
        probe("waveinopen_mapper")
    );
    assert_eq!(
        waveInOpen(ctx, OUT, MAPPER, 0, 0, 0, 0),
        ret("waveinopen_mapper_nullfmt")
    );
    assert_eq!(
        waveInOpen(ctx, 0, MAPPER, fmt, 0, 0, 1),
        ret("waveinopen_query")
    );

    for (msg, name) in [
        (0x2015, "waveinmessage_pref"),
        (0x2017, "waveinmessage_voicecom"),
    ] {
        ctx.memory.write::<[u32; 2]>(OUT, [0xcccc_cccc; 2]);
        let r = waveInMessage(ctx, MAPPER, msg, OUT, OUT + 4);
        let [p, s] = ctx.memory.read::<[u32; 2]>(OUT);
        assert_eq!(format!("ret={r} pref={p:x} status={s:x}"), probe(name));
    }
    assert_eq!(
        waveInMessage(ctx, MAPPER, 0x805, 0, 0),
        ret("waveinmessage_mappable")
    );
    assert_eq!(
        waveInMessage(ctx, MAPPER, 0x2015, u32::MAX, 0),
        ret("waveinmessage_pref_bad")
    );
    assert_eq!(
        waveInMessage(ctx, BAD, 0x4000, 0, 0),
        ret("waveinmessage_bad")
    );

    // A WAVEHDR, not prepared.
    let hdr = 0x2c00;
    ctx.memory
        .write::<[u32; 8]>(hdr, [TEXT, 256, 0, 0, 0, 0, 0, 0]);
    assert_eq!(waveInClose(ctx, BAD), ret("waveinclose_bad"));
    assert_eq!(
        waveInPrepareHeader(ctx, BAD, hdr, 32),
        ret("waveinprepare_bad")
    );
    assert_eq!(
        waveInUnprepareHeader(ctx, BAD, hdr, 32),
        ret("waveinunprepare_bad")
    );
    assert_eq!(
        waveInAddBuffer(ctx, BAD, hdr, 32),
        ret("waveinaddbuffer_bad")
    );
    assert_eq!(waveInStart(ctx, BAD), ret("waveinstart_bad"));
    assert_eq!(waveInStop(ctx, BAD), ret("waveinstop_bad"));
    assert_eq!(waveInReset(ctx, BAD), ret("waveinreset_bad"));
    assert_eq!(waveInClose(ctx, 0), ret("waveinclose_null"));

    for (code, name) in [(2, "waveingeterrortexta2"), (33, "waveingeterrortexta33")] {
        let r = waveInGetErrorTextA(ctx, code, TEXT, 256);
        assert_eq!(format!("ret={r} text={}", cstr(ctx, TEXT)), probe(name));
    }
    assert_eq!(
        waveInGetErrorTextA(ctx, 0, 0, 0),
        ret("waveingeterrortexta_null")
    );
    assert_eq!(
        waveInGetErrorTextA(ctx, 999, TEXT, 256),
        ret("waveingeterrortexta_unknown")
    );
}

#[test]
fn mixer() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let n = mixerGetNumDevs(ctx);
    assert_eq!(n, ret("mixergetnumdevs"));
    assert_eq!(mixerGetDevCapsA(ctx, 0, BUF, 48), ret("mixergetdevcapsa0"));
    assert_eq!(mixerGetDevCapsW(ctx, 0, BUF, 80), ret("mixergetdevcapsw0"));
    assert_eq!(
        mixerGetDevCapsW(ctx, n + 1, BUF, 80),
        ret("mixergetdevcapsw_big")
    );
    assert_eq!(
        mixerGetDevCapsW(ctx, 0, 0, 80),
        ret("mixergetdevcapsw_null")
    );
    assert_eq!(
        mixerGetDevCapsW(ctx, 0, BUF, 0),
        ret("mixergetdevcapsw0_size0")
    );
    ctx.memory.write::<u32>(OUT, BAD);
    let r = mixerOpen(ctx, OUT, 0, 0, 0, 0);
    assert_eq!(
        format!("ret={r} h={}", handle(ctx, OUT)),
        probe("mixeropen0")
    );
    assert_eq!(mixerOpen(ctx, OUT, n + 1, 0, 0, 0), ret("mixeropen_big"));
    assert_eq!(mixerOpen(ctx, OUT, u32::MAX, 0, 0, 0), ret("mixeropen_m1"));
    assert_eq!(mixerOpen(ctx, 0, 0, 0, 0, 0), ret("mixeropen_null"));
    assert_eq!(
        mixerOpen(ctx, OUT, 0, 0, 0, 0x1000_0000),
        ret("mixeropen_waveout0")
    );
    assert_eq!(mixerOpen(ctx, OUT, 0, 0, 0, 7), ret("mixeropen_badflag"));
    assert_eq!(mixerClose(ctx, BAD), ret("mixerclose_bad"));
    assert_eq!(mixerClose(ctx, 0), ret("mixerclose_null"));

    // MIXERLINEA (168 bytes), cbStruct set.
    let line = 0x2400;
    assert!(crate::guest::write_bytes(&mut ctx.memory, line, &[0; 168]));
    ctx.memory.write::<u32>(line, 168);
    assert_eq!(
        mixerGetLineInfoA(ctx, 0, line, 0),
        ret("mixergetlineinfoa0")
    );
    assert_eq!(
        mixerGetLineInfoA(ctx, BAD, line, 0),
        ret("mixergetlineinfoa_bad")
    );
    assert_eq!(
        mixerGetLineInfoA(ctx, 0, 0, 0),
        ret("mixergetlineinfoa_null")
    );
    // MIXERLINECONTROLSA: cbStruct 24, one MIXERCONTROLA (148) at BUF.
    let lc = 0x2600;
    ctx.memory.write::<[u32; 6]>(lc, [24, 0, 0, 1, 148, BUF]);
    assert_eq!(
        mixerGetLineControlsA(ctx, 0, lc, 0),
        ret("mixergetlinecontrolsa0")
    );
    assert_eq!(
        mixerGetLineControlsA(ctx, BAD, lc, 0),
        ret("mixergetlinecontrolsa_bad")
    );
    assert_eq!(
        mixerGetLineControlsA(ctx, 0, 0, 0),
        ret("mixergetlinecontrolsa_null")
    );
    // MIXERCONTROLDETAILS: cbStruct 24, one channel, a DWORD of details at OUT2.
    let cd = 0x2700;
    ctx.memory.write::<[u32; 6]>(cd, [24, 0, 1, 0, 4, OUT2]);
    assert_eq!(
        mixerGetControlDetailsA(ctx, 0, cd, 0),
        ret("mixergetcontroldetailsa0")
    );
    assert_eq!(
        mixerGetControlDetailsA(ctx, 0, 0, 0),
        ret("mixergetcontroldetailsa_null")
    );
    assert_eq!(
        mixerSetControlDetails(ctx, 0, cd, 0),
        ret("mixersetcontroldetails0")
    );
    assert_eq!(
        mixerSetControlDetails(ctx, 0, 0, 0),
        ret("mixersetcontroldetails_null")
    );
}

#[test]
fn midi() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    assert_eq!(midiOutGetNumDevs(ctx), ret("midioutgetnumdevs"));
    assert_eq!(
        midiOutGetDevCapsA(ctx, 0, BUF, 52),
        ret("midioutgetdevcapsa0")
    );
    assert_eq!(
        midiOutGetDevCapsA(ctx, MAPPER, BUF, 52),
        ret("midioutgetdevcapsa_mapper")
    );
    ctx.memory.write::<u32>(OUT, BAD);
    let r = midiOutOpen(ctx, OUT, 0, 0, 0, 0);
    assert_eq!(
        format!("ret={r} h={}", handle(ctx, OUT)),
        probe("midioutopen0")
    );
    ctx.memory.write::<u32>(OUT, BAD);
    // Wine 12 answers 69 (MIDIERR_INVALIDSETUP), which Wine's midi.c marks todo_wine against
    // Windows' MMSYSERR_BADDEVICEID; Windows' value is given (nodev.rs midiOutOpen).
    assert_eq!(probe("midioutopen_mapper"), "ret=69 h=null");
    let r = midiOutOpen(ctx, OUT, MAPPER, 0, 0, 0);
    assert_eq!(format!("ret={r} h={}", handle(ctx, OUT)), "ret=2 h=null");
    assert_eq!(midiOutOpen(ctx, 0, 0, 0, 0, 0), ret("midioutopen_null"));
    assert_eq!(
        midiOutOpen(ctx, OUT, 0, 0, 0, 0x7_0000),
        ret("midioutopen_badflag")
    );
    let mh = 0x2c00;
    ctx.memory.write::<[u32; 2]>(mh, [TEXT, 16]);
    assert_eq!(midiOutShortMsg(ctx, BAD, 0x90), ret("midioutshortmsg_bad"));
    assert_eq!(midiOutLongMsg(ctx, BAD, mh, 64), ret("midioutlongmsg_bad"));
    assert_eq!(
        midiOutPrepareHeader(ctx, BAD, mh, 64),
        ret("midioutprepare_bad")
    );
    assert_eq!(
        midiOutUnprepareHeader(ctx, BAD, mh, 64),
        ret("midioutunprepare_bad")
    );
    assert_eq!(midiOutReset(ctx, BAD), ret("midioutreset_bad"));
    assert_eq!(midiOutClose(ctx, BAD), ret("midioutclose_bad"));
    assert_eq!(midiOutClose(ctx, 0), ret("midioutclose_null"));
    assert_eq!(midiInGetNumDevs(ctx), ret("midiingetnumdevs"));
    ctx.memory.write::<u32>(OUT, BAD);
    let r = midiInOpen(ctx, OUT, 0, 0, 0, 0);
    assert_eq!(
        format!("ret={r} h={}", handle(ctx, OUT)),
        probe("midiinopen0")
    );
    assert_eq!(midiInClose(ctx, BAD), ret("midiinclose_bad"));
    let r = midiOutGetErrorTextA(ctx, 68, TEXT, 256);
    assert_eq!(
        format!("ret={r} text={}", cstr(ctx, TEXT)),
        probe("midioutgeterrortexta68")
    );
    assert_eq!(
        midiOutGetErrorTextA(ctx, 32, TEXT, 256),
        ret("midioutgeterrortexta32")
    );
}
