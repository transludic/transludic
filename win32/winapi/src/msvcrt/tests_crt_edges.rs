//! A 32-bit caller and a 64-bit one get the same answers from strerror, printf and sscanf: the
//! calls of one C program (ticket 3574) against what it printed with Microsoft's
//! msvcrt.dll 6.00.8397.0 (32-bit, run under Wine 12.0-rc1; msvcr71 printed the same).
// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 strerror, printf, scanf (observed)

use super::printf::*;
use super::scanf::*;
use super::string::*;
use crate::test_util::{STACK, context_with, in_own_process};
use runtime::Context;

/// The recording, without its two header lines.
const RECORDED: &str = "\
strerror(0) [No error]
strerror(1) [Operation not permitted]
strerror(33) [Domain error]
strerror(34) [Result too large]
strerror(42) [Illegal byte sequence]
strerror(43) [Unknown error]
strerror(45) [Unknown error]
strerror(-1) [Unknown error]
%08.3d 5|%-08d 5|%08.0d 0: 26 [     005|5       |        ]
%08.3x|%08.3u 5: 17 [     005|     005]
%.4p 5|%.2p 1234|%20.4p 5: 38 [00000005|00001234|            00000005]
%-12f inf|%12f|%f|%-12f -inf: 47 [1.#INF00    |    1.#INF00|1.#INF00|-1.#INF00   ]
%#g -inf|%g|%#g inf|%#.3g|%-12g: 42 [-1.#INF0|-1.#INF|1.#INF0|1.#J|1.#INF      ]
%-12e|%-12.3f|%-3f inf: 35 [1.#INF00e+000|1.#IO       |1.#INF00]
%#.0o|%.0o|%#o|%#.0x of 0: 5 [0||0|]
sscanf blanks %d: -1, 77
sscanf empty %d: -1
sscanf blanks %s: -1
";

const FORMAT: u32 = 0x4000;
const INPUT: u32 = 0x4200;
const OUT: u32 = 0x5000;
const STRING: u32 = 0x5200;
const NUMBER: u32 = 0x5300;

#[derive(Clone, Copy)]
enum Arg {
    /// An int or a pointer.
    I(u32),
    F(f64),
}

fn put(ctx: &mut Context, at: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(at + i as u32, b);
    }
}

fn text(ctx: &Context, at: u32) -> String {
    String::from_utf8_lossy(ctx.memory.read_cstr(at)).into_owned()
}

/// A 32-bit cdecl call of a varargs function: the arguments above the return address.
fn call32(ctx: &mut Context, f: fn(&mut Context) -> i32, args: &[Arg]) -> i32 {
    ctx.cpu.regs.esp = STACK - 0x100;
    let mut at = ctx.cpu.regs.esp + 4;
    for &a in args {
        match a {
            Arg::I(v) => {
                ctx.memory.write::<u32>(at, v);
                at += 4;
            }
            Arg::F(v) => {
                ctx.memory.write::<u64>(at, v.to_bits());
                at += 8;
            }
        }
    }
    f(ctx)
}

#[cfg(feature = "x64")]
fn call64(ctx: &mut Context, f: fn(&mut Context) -> runtime::Cont, args: &[Arg]) -> u64 {
    let args: Vec<u64> = args
        .iter()
        .map(|&a| match a {
            Arg::I(v) => v.into(),
            Arg::F(v) => v.to_bits(),
        })
        .collect();
    crate::test_util::call_win64(ctx, f, &args)
}

fn strerror_of(ctx: &mut Context, long: bool, err: i32) -> u32 {
    #[cfg(feature = "x64")]
    if long {
        return call64(ctx, strerror_win64, &[Arg::I(err as u32)]) as u32;
    }
    assert!(!long);
    strerror(ctx, err)
}

fn sprintf_of(ctx: &mut Context, long: bool, format: &str, values: &[Arg]) -> (i32, String) {
    put(ctx, FORMAT, format);
    let mut args = vec![Arg::I(OUT), Arg::I(FORMAT)];
    args.extend_from_slice(values);
    #[cfg(feature = "x64")]
    if long {
        let n = call64(ctx, sprintf_win64, &args) as i32;
        return (n, text(ctx, OUT));
    }
    assert!(!long);
    let n = call32(ctx, sprintf, &args);
    (n, text(ctx, OUT))
}

fn sscanf_of(ctx: &mut Context, long: bool, input: &str, format: &str, out: u32) -> i32 {
    put(ctx, INPUT, input);
    put(ctx, FORMAT, format);
    let args = [Arg::I(INPUT), Arg::I(FORMAT), Arg::I(out)];
    #[cfg(feature = "x64")]
    if long {
        return call64(ctx, sscanf_win64, &args) as i32;
    }
    assert!(!long);
    call32(ctx, sscanf, &args)
}

/// What the program prints for a caller of this width. It prints "%p" as this file records it
/// only in 32-bit code (a 64-bit pointer has 16 digits).
fn run(ctx: &mut Context, long: bool) -> String {
    use Arg::{F, I};
    let mut out = String::new();
    let mut line = |s: String| {
        out.push_str(&s);
        out.push('\n');
    };
    for e in [0, 1, 33, 34, 42, 43, 45, -1] {
        let p = strerror_of(ctx, long, e);
        line(format!("strerror({e}) [{}]", text(ctx, p)));
    }
    let inf = f64::INFINITY;
    let calls: [(&str, &str, &[Arg]); 7] = [
        (
            "%08.3d 5|%-08d 5|%08.0d 0",
            "%08.3d|%-08d|%08.0d",
            &[I(5), I(5), I(0)],
        ),
        ("%08.3x|%08.3u 5", "%08.3x|%08.3u", &[I(5), I(5)]),
        (
            "%.4p 5|%.2p 1234|%20.4p 5",
            "%.4p|%.2p|%20.4p",
            &[I(5), I(0x1234), I(5)],
        ),
        (
            "%-12f inf|%12f|%f|%-12f -inf",
            "%-12f|%12f|%f|%-12f",
            &[F(inf), F(inf), F(inf), F(-inf)],
        ),
        (
            "%#g -inf|%g|%#g inf|%#.3g|%-12g",
            "%#g|%g|%#g|%#.3g|%-12g",
            &[F(-inf), F(-inf), F(inf), F(inf), F(inf)],
        ),
        (
            "%-12e|%-12.3f|%-3f inf",
            "%-12e|%-12.3f|%-3f",
            &[F(inf), F(inf), F(inf)],
        ),
        (
            "%#.0o|%.0o|%#o|%#.0x of 0",
            "%#.0o|%.0o|%#o|%#.0x",
            &[I(0), I(0), I(0), I(0)],
        ),
    ];
    for (label, format, values) in calls {
        if long && format.contains('p') {
            continue;
        }
        let (n, s) = sprintf_of(ctx, long, format, values);
        line(format!("{label}: {n} [{s}]"));
    }
    ctx.memory.write::<i32>(NUMBER, 77);
    let n = sscanf_of(ctx, long, "   ", "%d", NUMBER);
    let d = ctx.memory.read::<i32>(NUMBER);
    line(format!("sscanf blanks %d: {n}, {d}"));
    let n = sscanf_of(ctx, long, "", "%d", NUMBER);
    line(format!("sscanf empty %d: {n}"));
    let n = sscanf_of(ctx, long, "   ", "%s", STRING);
    line(format!("sscanf blanks %s: {n}"));
    out
}

/// A process with a heap, for strerror's buffer.
fn process() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x4_0000);
    ctx
}

// In their own processes: strerror's buffer is per thread id, across contexts.
#[test]
fn a_32_bit_caller_gets_the_recorded_lines() {
    in_own_process(
        concat!(module_path!(), "::a_32_bit_caller_gets_the_recorded_lines"),
        || {
            let mut ctx = process();
            assert_eq!(run(&mut ctx, false), RECORDED);
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_caller_gets_the_recorded_lines() {
    in_own_process(
        concat!(module_path!(), "::a_64_bit_caller_gets_the_recorded_lines"),
        || {
            let mut ctx = process();
            let recorded: String = RECORDED
                .split_inclusive('\n')
                .filter(|l| !l.starts_with("%.4p"))
                .collect();
            assert_eq!(run(&mut ctx, true), recorded);
        },
    );
}
