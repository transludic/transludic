// provenance: clean (recorded runs of gdip_rev.c under Wine 12.0-rc1 (gdip_rev.wine.txt, builtin gdiplus.dll))
//! A program's stream whose Seek or Read fails: the status that GdipCreateBitmapFromStream
//! gives for each HRESULT.

use runtime::{Cont, ContFn, Context};

use super::OK;
use super::tests_pictures::{REV, Recorded, widths};
use super::tests_replay::Probe;
use crate::test_util::in_own_process;

const OUT: u32 = 0x40_0000;
const VTABLE: u32 = 0x40_7100;
/// What Seek and Read answer.
const SEEK_RESULT: u32 = 0x40_7200;
const READ_RESULT: u32 = 0x40_7204;

// Code addresses, away from those of tests_replay.
const READ32: u32 = 0x6c_0000;
const SEEK32: u32 = 0x6c_0010;
const READ64: u32 = 0x6c_0020;
const SEEK64: u32 = 0x6c_0030;

pub(super) const S_OK: u32 = 0;
pub(super) const E_NOTIMPL: u32 = 0x8000_4001;
pub(super) const E_FAIL: u32 = 0x8000_4005;
pub(super) const E_OUTOFMEMORY: u32 = 0x8007_000e;
pub(super) const E_INVALIDARG: u32 = 0x8007_0057;

fn never(_: &mut Context) -> Cont {
    panic!("a stream method's continuation is not run")
}

fn word(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

/// Where Probe::stream keeps the position, the length and the bytes' address.
fn state(ctx: &Context, this: u32) -> u32 {
    this + if ctx.cpu.long_mode() { 8 } else { 4 }
}

fn read(ctx: &mut Context, this: u32, to: u32, count: u32, got_at: u32) -> u32 {
    let result = word(ctx, READ_RESULT);
    let at = state(ctx, this);
    let (pos, len, data) = (word(ctx, at), word(ctx, at + 4), word(ctx, at + 8));
    let got = if result == S_OK {
        count.min(len.saturating_sub(pos))
    } else {
        0
    };
    for i in 0..got {
        let byte = ctx.memory.read::<u8>(data + pos + i);
        ctx.memory.write::<u8>(to + i, byte);
    }
    ctx.memory.write::<u32>(at, pos + got);
    if got_at != 0 {
        ctx.memory.write::<u32>(got_at, got);
    }
    result
}

/// (Every seek of a caller that only reads the whole stream is one to an offset from its start.)
fn seek(ctx: &mut Context, this: u32, to: u32, origin: u32) -> u32 {
    let result = word(ctx, SEEK_RESULT);
    if result == S_OK {
        assert_eq!(origin, 0, "STREAM_SEEK_SET");
        let at = state(ctx, this);
        ctx.memory.write::<u32>(at, to);
    }
    result
}

fn read32(ctx: &mut Context) -> Cont {
    let esp = ctx.cpu.regs.esp;
    let [this, to, count, got] = [4, 8, 12, 16].map(|o| word(ctx, esp + o));
    ctx.cpu.regs.eax = read(ctx, this, to, count, got);
    ctx.cpu.regs.esp = esp + 20;
    Cont(never, 0)
}

fn seek32(ctx: &mut Context) -> Cont {
    let esp = ctx.cpu.regs.esp;
    let [this, low, origin] = [4, 8, 16].map(|o| word(ctx, esp + o));
    ctx.cpu.regs.eax = seek(ctx, this, low, origin);
    ctx.cpu.regs.esp = esp + 24;
    Cont(never, 0)
}

#[cfg(feature = "x64")]
fn read64(ctx: &mut Context) -> Cont {
    let r = &ctx.cpu64.regs;
    let [this, to, count, got] = [r.rcx, r.rdx, r.r8, r.r9].map(|v| v as u32);
    let result = read(ctx, this, to, count, got);
    ctx.cpu64.regs.rax = u64::from(result);
    ctx.cpu64.regs.rsp += 8;
    Cont(never, 0)
}

#[cfg(feature = "x64")]
fn seek64(ctx: &mut Context) -> Cont {
    let r = &ctx.cpu64.regs;
    let [this, to, origin] = [r.rcx, r.rdx, r.r8].map(|v| v as u32);
    let result = seek(ctx, this, to, origin);
    ctx.cpu64.regs.rax = u64::from(result);
    ctx.cpu64.regs.rsp += 8;
    Cont(never, 0)
}

/// For each case (its title in the recording, Seek's answer, Read's answer) the recorded status.
/// The stream holds the picture p8, so that only the answers decide.
pub(super) fn statuses(from: Recorded, cases: &[(&str, u32, u32)]) {
    let bytes = from.file("p8");
    for &wide in widths() {
        let mut p = Probe::new(wide);
        let methods: &[(u32, ContFn)] = &[
            (READ32, read32 as ContFn),
            (SEEK32, seek32),
            #[cfg(feature = "x64")]
            (READ64, read64),
            #[cfg(feature = "x64")]
            (SEEK64, seek64),
        ];
        p.ctx.blocks = runtime::CodeMap::join([p.ctx.blocks, runtime::CodeMap::made(methods)]);
        let (read_at, seek_at) = if wide {
            (READ64, SEEK64)
        } else {
            (READ32, SEEK32)
        };
        for &(title, seek_result, read_result) in cases {
            let stream = p.stream(&bytes, 0);
            let slot = p.ptr_size();
            p.wptr(VTABLE + 3 * slot, u64::from(read_at));
            p.wptr(VTABLE + 5 * slot, u64::from(seek_at));
            p.w32(SEEK_RESULT, seek_result);
            p.w32(READ_RESULT, read_result);
            p.preset(OUT);
            let got = p.from_stream(stream, OUT);
            let (line, _) = from.at(&format!("program's stream, {title}:"));
            let want = line.split(',').next().unwrap_or_default();
            assert_eq!(got.to_string(), want, "{title}, 64-bit caller {wide}");
            if got == OK {
                let image = p.handle(OUT);
                p.dispose(image);
            }
        }
    }
}

#[test]
fn a_stream_whose_seek_fails_gives_no_picture() {
    let test = concat!(
        module_path!(),
        "::a_stream_whose_seek_fails_gives_no_picture"
    );
    in_own_process(test, || {
        statuses(
            REV,
            &[
                ("plain", S_OK, S_OK),
                ("Seek E_NOTIMPL", E_NOTIMPL, S_OK),
                ("Seek E_INVALIDARG", E_INVALIDARG, S_OK),
            ],
        );
    });
}

#[test]
fn a_failed_read_of_the_stream_gives_its_own_status() {
    let test = concat!(
        module_path!(),
        "::a_failed_read_of_the_stream_gives_its_own_status"
    );
    in_own_process(test, || {
        statuses(
            REV,
            &[
                ("plain", S_OK, S_OK),
                ("Read E_FAIL", S_OK, E_FAIL),
                ("Read E_OUTOFMEMORY", S_OK, E_OUTOFMEMORY),
            ],
        );
    });
}
