//! What a 64-bit program gets from msvcrt.dll where a 32-bit one gets Microsoft 6.00's and
//! 7.10's observed rules (ms.rs): every line of ticket 3574's recording (its probe
//! w64_crt_rules.c, Wine 12's builtin msvcrt.dll, 64-bit), made again here.
// provenance: clean (expected values: RECORDED, a run of the probe under Wine 12)

use super::*;
use crate::test_util::{call_win64, context_with, in_own_process};
use runtime::Context;

/// The recording, its two header lines apart. The host that made it was in US Pacific time.
const RECORDED: &str = r##"fpclass signaling NaN: 0x1
fpclass quiet NaN: 0x2
ungetc(65): 65, then fgetc 65
ungetc(233): 233, then fgetc 233
ungetc(-23): -23, then fgetc 233
ungetc(321): 321, then fgetc 65
ungetc(-2): -2, then fgetc 254
ungetc(-1): -1, then fgetc -1
swscanf %s across U+00A0: 1, length 2
swscanf %s across U+2028: 1, length 2
swscanf %s across U+3000: 1, length 2
scanf("", "%d"): narrow -1, wide -1
scanf("", "%s"): narrow -1, wide -1
scanf("", "%c"): narrow -1, wide -1
scanf("", " "): narrow -1, wide -1
scanf("", "a"): narrow -1, wide -1
scanf("", "ab"): narrow -1, wide -1
scanf("  ", "%d"): narrow 0, wide 0
scanf("  ", "%s"): narrow -1, wide 0
scanf("  ", "%c"): narrow 1, wide 1
scanf("  ", " "): narrow 0, wide 0
scanf("  ", "a"): narrow 0, wide 0
scanf("  ", "ab"): narrow 0, wide 0
scanf("a", "%d"): narrow 0, wide 0
scanf("a", "%s"): narrow 1, wide 1
scanf("a", "%c"): narrow 1, wide 1
scanf("a", " "): narrow 0, wide 0
scanf("a", "a"): narrow 0, wide 0
scanf("a", "ab"): narrow 0, wide 0
fscanf of "" by "%c": -1, feof 1
fscanf of "" by "a": -1, feof 1
fscanf of "" by "%d": -1, feof 1
fscanf of "" by " ": -1, feof 1
fscanf of "  " by "%c": 1, feof 0
fscanf of "  " by "a": 0, feof 0
fscanf of "  " by "%d": 0, feof 1
fscanf of "  " by " ": 0, feof 1
fscanf of "a" by "%c": 1, feof 1
fscanf of "a" by "a": 0, feof 1
fscanf of "a" by "%d": 0, feof 0
fscanf of "a" by " ": 0, feof 0
fscanf of "12" by "%c": 1, feof 0
fscanf of "12" by "a": 0, feof 0
fscanf of "12" by "%d": 1, feof 1
fscanf of "12" by " ": 0, feof 0
strftime("%a %b %c"): 25 [Tue Jan 01/02/01 03:04:05] errno 0
wcsftime("%a %b %c"): 25, errno 0, first 84
strftime("%x %X %p"): 20 [01/02/01 03:04:05 AM] errno 0
wcsftime("%x %X %p"): 20, errno 0, first 48
strftime("%#c"): 34 [Tuesday, January 02, 2001 03:04:05] errno 0
wcsftime("%#c"): 34, errno 0, first 84
strftime("%#x"): 25 [Tuesday, January 02, 2001] errno 0
wcsftime("%#x"): 25, errno 0, first 84
strftime("%#d %#H"): 3 [2 3] errno 0
wcsftime("%#d %#H"): 3, errno 0, first 50
strftime("%%"): 1 [%] errno 0
wcsftime("%%"): 1, errno 0, first 37
strftime(""): 0 [] errno 0
wcsftime(""): 0, errno 0, first 0
strftime("%e"): 0 [] errno 22
wcsftime("%e"): 0, errno 22, first 0
strftime("%F"): 0 [] errno 22
wcsftime("%F"): 0, errno 22, first 0
strftime("%T"): 0 [] errno 22
wcsftime("%T"): 0, errno 22, first 0
strftime("%D"): 0 [] errno 22
wcsftime("%D"): 0, errno 22, first 0
strftime("%h"): 0 [] errno 22
wcsftime("%h"): 0, errno 22, first 0
strftime("%R"): 0 [] errno 22
wcsftime("%R"): 0, errno 22, first 0
strftime("%C"): 0 [] errno 22
wcsftime("%C"): 0, errno 22, first 0
strftime("%g %G %V"): 0 [] errno 22
wcsftime("%g %G %V"): 0, errno 22, first 0
strftime("%u"): 0 [] errno 22
wcsftime("%u"): 0, errno 22, first 0
strftime("%r"): 0 [] errno 22
wcsftime("%r"): 0, errno 22, first 0
TZ=UTC0: timezone 0, daylight 0, names [UT] []
TZ=PST8PDT: timezone 28800, daylight 80, names [PS] [PD]
TZ=ABC-5:30: timezone -19800, daylight 0, names [AB] []
TZ=AB3: timezone 0, daylight 0, names [AB] []
TZ=ABCDEF+3XYZW: timezone 0, daylight 68, names [AB] [DE]
TZ=EST5: timezone 18000, daylight 0, names [ES] []
TZ=A1:2:3B: timezone 7380, daylight 66, names [A1] [B]
TZ=123: timezone 0, daylight 0, names [12] []
TZ=GMT+0BST: timezone 0, daylight 66, names [GM] [BS]
gmtime(-43201): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
localtime(-43201): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
gmtime(-43200): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
localtime(-43200): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
gmtime(-1): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
localtime(-1): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
gmtime(0): 70-0-1 0:0:0 wday 4 yday 0 isdst 0, errno 0
localtime(0): 69-11-31 16:0:0 wday 3 yday 364 isdst 0, errno 0
gmtime(32535215999): 1100-11-31 23:59:59 wday 3 yday 364 isdst 0, errno 0
localtime(32535215999): 1100-11-31 15:59:59 wday 3 yday 364 isdst 0, errno 0
gmtime(32535216000): 1101-0-1 0:0:0 wday 4 yday 0 isdst 0, errno 0
localtime(32535216000): 1100-11-31 16:0:0 wday 3 yday 364 isdst 0, errno 0
gmtime(32535262799): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
localtime(32535262799): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
gmtime(32535262800): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
localtime(32535262800): NULL, errno 22
  the thread's tm after it: -1--1--1 -1:-1:-1 wday -1 yday -1 isdst -1, errno 0
localtime(1173607199): 107-2-11 1:59:59 wday 0 yday 69 isdst 0, errno 0
localtime(1173607200): 107-2-11 3:0:0 wday 0 yday 69 isdst 1, errno 0
localtime(1194166799): 107-10-4 1:59:59 wday 0 yday 307 isdst 1, errno 0
localtime(1194166800): 107-10-4 1:0:0 wday 0 yday 307 isdst 0, errno 0
localtime(1143971999): 106-3-2 1:59:59 wday 0 yday 91 isdst 0, errno 0
localtime(1143972000): 106-3-2 3:0:0 wday 0 yday 91 isdst 1, errno 0
localtime(1162112399): 106-9-29 1:59:59 wday 0 yday 301 isdst 1, errno 0
localtime(1162112400): 106-9-29 1:0:0 wday 0 yday 301 isdst 0, errno 0
mktime64 1969: -1, errno 22
  tm after: 69-11-31 12:0:0 wday 0 yday 0 isdst 0, errno 0
mktime32 1969: -1, errno 22
mktime64 1970 noon: 72000, errno 0
  tm after: 70-0-1 12:0:0 wday 4 yday 0 isdst 0, errno 0
mktime32 1970 noon: 72000, errno 0
mktime64 2039: 2177481600, errno 0
  tm after: 139-0-1 0:0:0 wday 6 yday 0 isdst 0, errno 0
mktime32 2039: -1, errno 0
mktime64 3001: -1, errno 22
  tm after: 1101-0-1 0:0:0 wday 0 yday 0 isdst 0, errno 0
mktime32 3001: -1, errno 22
mktime64 January, isdst 1: 979585200, errno 0
  tm after: 101-0-15 11:0:0 wday 1 yday 14 isdst 0, errno 0
mktime32 January, isdst 1: 979585200, errno 0
mktime64 July, isdst 0: 995227200, errno 0
  tm after: 101-6-15 13:0:0 wday 0 yday 195 isdst 1, errno 0
mktime32 July, isdst 0: 995227200, errno 0
mktime64 July, isdst -1: 995223600, errno 0
  tm after: 101-6-15 12:0:0 wday 0 yday 195 isdst 1, errno 0
mktime32 July, isdst -1: 995223600, errno 0
mktime64 spring gap, isdst -1: 1173605400, errno 0
  tm after: 107-2-11 1:30:0 wday 0 yday 69 isdst 0, errno 0
mktime32 spring gap, isdst -1: 1173605400, errno 0
mktime64 autumn hour, isdst -1: 1194168600, errno 0
  tm after: 107-10-4 1:30:0 wday 0 yday 307 isdst 0, errno 0
mktime32 autumn hour, isdst -1: 1194168600, errno 0
wcsftime(a U+3000 b): 1, errno 42, first 97
strftime("%q"): 0, errno 22
strftime("%"): 0, errno 22
strftime("abc%"): 0, errno 22
getenv(NULL): NULL, errno 0
_wgetenv(NULL): NULL, errno 0
"##;

/// Scratch: strings the program passes, what a call writes, a struct tm, a time_t.
const A: u32 = 0x2000;
const B: u32 = 0x2400;
const OUT: u32 = 0x2800;
const TM: u32 = 0x3000;
const TIME: u32 = 0x3100;
const NAME: &str = "w64_crt_rules.tmp";

fn process() -> Context {
    let mut ctx = context_with(0x20_0000);
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.long_mode = true;
    ctx
}

fn put(ctx: &mut Context, at: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(at + i as u32, b);
    }
    at
}

fn put_w(ctx: &mut Context, at: u32, units: &[u16]) -> u32 {
    for (i, &u) in units.iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, u);
    }
    at
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn text(ctx: &Context, at: u32) -> String {
    String::from_utf8_lossy(&ctx.memory.read_cstr(at).to_vec()).into_owned()
}

fn open(ctx: &mut Context, mode: &str) -> u32 {
    let name = put(ctx, A, NAME);
    let mode = put(ctx, B, mode);
    let file = fopen(ctx, name, mode);
    assert_ne!(file, 0, "fopen {NAME}");
    file
}

fn fpclass_lines(ctx: &mut Context) -> Vec<String> {
    [
        ("signaling", 0x7ff0_0000_0000_0001u64),
        ("quiet", 0x7ff8_0000_0000_0000),
    ]
    .map(|(what, bits)| {
        let class = _fpclass(ctx, f64::from_bits(bits));
        format!("fpclass {what} NaN: {class:#x}")
    })
    .to_vec()
}

fn ungetc_lines(ctx: &mut Context) -> Vec<String> {
    let file = open(ctx, "w+b");
    let lines = [65, 0xe9, -23, 0x141, -2, -1]
        .map(|value| {
            let r = ungetc(ctx, value, file);
            let back = if r == -1 { -1 } else { fgetc(ctx, file) };
            format!("ungetc({value}): {r}, then fgetc {back}")
        })
        .to_vec();
    fclose(ctx, file);
    lines
}

fn swscanf_lines(ctx: &mut Context) -> Vec<String> {
    [0x00a0u16, 0x2028, 0x3000]
        .map(|blank| {
            let input = put_w(ctx, A, &[0x61, 0x62, blank, 0x63, 0x64]);
            let format = put_w(ctx, B, &units("%15s"));
            put_w(ctx, OUT, &[]);
            let args = [input.into(), format.into(), OUT.into()];
            let r = call_win64(ctx, swscanf_win64, &args) as i32;
            let length = (0..16)
                .take_while(|&i| ctx.memory.read::<u16>(OUT + 2 * i) != 0)
                .count();
            format!("swscanf %s across U+{blank:04X}: {r}, length {length}")
        })
        .to_vec()
}

fn scanf_lines(ctx: &mut Context) -> Vec<String> {
    let mut lines = Vec::new();
    for input in ["", "  ", "a"] {
        for format in ["%d", "%s", "%c", " ", "a", "ab"] {
            let (i, f) = (put(ctx, A, input), put(ctx, B, format));
            let args = [i.into(), f.into(), OUT.into()];
            let narrow = call_win64(ctx, sscanf_win64, &args) as i32;
            let (i, f) = (put_w(ctx, A, &units(input)), put_w(ctx, B, &units(format)));
            let args = [i.into(), f.into(), OUT.into()];
            let wide = call_win64(ctx, swscanf_win64, &args) as i32;
            lines.push(format!(
                "scanf(\"{input}\", \"{format}\"): narrow {narrow}, wide {wide}"
            ));
        }
    }
    lines
}

fn fscanf_lines(ctx: &mut Context) -> Vec<String> {
    let mut lines = Vec::new();
    for input in ["", "  ", "a", "12"] {
        for format in ["%c", "a", "%d", " "] {
            assert!(std::fs::write(NAME, input).is_ok());
            let file = open(ctx, "rb");
            let f = put(ctx, A, format);
            let args = [file.into(), f.into(), OUT.into()];
            let r = call_win64(ctx, fscanf_win64, &args) as i32;
            let end = i32::from(feof(ctx, file) != 0);
            fclose(ctx, file);
            lines.push(format!(
                "fscanf of \"{input}\" by \"{format}\": {r}, feof {end}"
            ));
        }
    }
    lines
}

/// The probe's struct tm: Tuesday 2001-01-02 03:04:05.
const WHEN: [i32; 9] = [5, 4, 3, 2, 0, 101, 2, 1, 0];

fn put_tm(ctx: &mut Context, tm: [i32; 9]) -> u32 {
    for (i, v) in tm.into_iter().enumerate() {
        ctx.memory.write::<i32>(TM + 4 * i as u32, v);
    }
    TM
}

/// strftime into a buffer that holds "untouched": the count and errno.
fn narrow_time(ctx: &mut Context, format: &str) -> (u32, i32) {
    let tm = put_tm(ctx, WHEN);
    let f = put(ctx, A, format);
    put(ctx, OUT, "untouched");
    set_errno(ctx, 0);
    let n = strftime(ctx, OUT, 128, f, tm);
    (n, errno_value(ctx))
}

/// wcsftime likewise: the count, errno and the buffer's first character.
fn wide_time(ctx: &mut Context, format: &[u16]) -> (u32, i32, u16) {
    let tm = put_tm(ctx, WHEN);
    let f = put_w(ctx, A, format);
    put_w(ctx, OUT, &units("untouched"));
    set_errno(ctx, 0);
    let n = wcsftime(ctx, OUT, 128, f, tm);
    (n, errno_value(ctx), ctx.memory.read::<u16>(OUT))
}

fn strftime_lines(ctx: &mut Context) -> Vec<String> {
    let formats = [
        "%a %b %c", "%x %X %p", "%#c", "%#x", "%#d %#H", "%%", "", "%e", "%F", "%T", "%D", "%h",
        "%R", "%C", "%g %G %V", "%u", "%r",
    ];
    let mut lines = Vec::new();
    for format in formats {
        let (n, errno) = narrow_time(ctx, format);
        let out = if n != 0 {
            text(ctx, OUT)
        } else {
            String::new()
        };
        lines.push(format!("strftime(\"{format}\"): {n} [{out}] errno {errno}"));
        let (n, errno, first) = wide_time(ctx, &units(format));
        lines.push(format!(
            "wcsftime(\"{format}\"): {n}, errno {errno}, first {first}"
        ));
    }
    lines
}

fn set_tz(ctx: &mut Context, value: &str) {
    let value = put(ctx, A, value);
    assert_eq!(_putenv(ctx, value), 0);
    _tzset(ctx);
}

fn tz_lines(ctx: &mut Context) -> Vec<String> {
    let values = [
        "TZ=UTC0",
        "TZ=PST8PDT",
        "TZ=ABC-5:30",
        "TZ=AB3",
        "TZ=ABCDEF+3XYZW",
        "TZ=EST5",
        "TZ=A1:2:3B",
        "TZ=123",
        "TZ=GMT+0BST",
    ];
    values
        .map(|value| {
            set_tz(ctx, value);
            let at = __p__timezone(ctx);
            let timezone = ctx.memory.read::<i32>(at);
            let at = __p__daylight(ctx);
            let daylight = ctx.memory.read::<i32>(at);
            let names = super::tz::tzname_var(ctx);
            let [std, dst] = [0, 8].map(|off| {
                let p = ctx.memory.read::<u64>(names + off) as u32;
                text(ctx, p)
            });
            format!("{value}: timezone {timezone}, daylight {daylight}, names [{std}] [{dst}]")
        })
        .to_vec()
}

fn tm_line(ctx: &Context, what: &str, at: u32, errno: i32) -> String {
    if at == 0 {
        return format!("{what}: NULL, errno {errno}");
    }
    let [sec, min, hour, mday, mon, year, wday, yday, isdst] =
        [0, 1, 2, 3, 4, 5, 6, 7, 8].map(|i| ctx.memory.read::<i32>(at + 4 * i));
    format!(
        "{what}: {year}-{mon}-{mday} {hour}:{min}:{sec} wday {wday} yday {yday} isdst {isdst}, errno {errno}"
    )
}

type TmOf = fn(&mut Context, u32) -> u32;

fn range_lines(ctx: &mut Context) -> Vec<String> {
    set_tz(ctx, "TZ=PST8PDT");
    let calls: [(&str, TmOf); 2] = [("gmtime", _gmtime64), ("localtime", _localtime64)];
    let times: [i64; 8] = [
        -43201,
        -43200,
        -1,
        0,
        32_535_215_999,
        32_535_216_000,
        32_535_215_999 + 46_800,
        32_535_215_999 + 46_801,
    ];
    let mut lines = Vec::new();
    for t in times {
        for (name, of) in calls {
            ctx.memory.write::<i64>(TIME, 1_000_000);
            let kept = of(ctx, TIME);
            ctx.memory.write::<i64>(TIME, t);
            set_errno(ctx, 0);
            let at = of(ctx, TIME);
            let errno = errno_value(ctx);
            lines.push(tm_line(ctx, &format!("{name}({t})"), at, errno));
            if at == 0 && kept != 0 {
                lines.push(tm_line(ctx, "  the thread's tm after it", kept, 0));
            }
        }
    }
    lines
}

/// Around the US daylight changes of 2007 and, by the older rule, of 2006.
fn edge_lines(ctx: &mut Context) -> Vec<String> {
    let edges: [i64; 8] = [
        1_173_607_199,
        1_173_607_200,
        1_194_166_799,
        1_194_166_800,
        1_143_971_999,
        1_143_972_000,
        1_162_112_399,
        1_162_112_400,
    ];
    edges
        .map(|t| {
            ctx.memory.write::<i64>(TIME, t);
            let at = _localtime64(ctx, TIME);
            tm_line(ctx, &format!("localtime({t})"), at, 0)
        })
        .to_vec()
}

fn mktime_lines(ctx: &mut Context) -> Vec<String> {
    let made: [(&str, [i32; 9]); 9] = [
        ("1969", [0, 0, 12, 31, 11, 69, 0, 0, 0]),
        ("1970 noon", [0, 0, 12, 1, 0, 70, 0, 0, 0]),
        ("2039", [0, 0, 0, 1, 0, 139, 0, 0, 0]),
        ("3001", [0, 0, 0, 1, 0, 1101, 0, 0, 0]),
        ("January, isdst 1", [0, 0, 12, 15, 0, 101, 0, 0, 1]),
        ("July, isdst 0", [0, 0, 12, 15, 6, 101, 0, 0, 0]),
        ("July, isdst -1", [0, 0, 12, 15, 6, 101, 0, 0, -1]),
        ("spring gap, isdst -1", [0, 30, 2, 11, 2, 107, 0, 0, -1]),
        ("autumn hour, isdst -1", [0, 30, 1, 4, 10, 107, 0, 0, -1]),
    ];
    let mut lines = Vec::new();
    for (what, fields) in made {
        let tm = put_tm(ctx, fields);
        set_errno(ctx, 0);
        let r = _mktime64(ctx, tm);
        lines.push(format!("mktime64 {what}: {r}, errno {}", errno_value(ctx)));
        lines.push(tm_line(ctx, "  tm after", tm, 0));
        let tm = put_tm(ctx, fields);
        set_errno(ctx, 0);
        let r = _mktime32(ctx, tm);
        lines.push(format!("mktime32 {what}: {r}, errno {}", errno_value(ctx)));
    }
    lines
}

fn bad_format_lines(ctx: &mut Context) -> Vec<String> {
    let (n, errno, first) = wide_time(ctx, &[0x61, 0x3000, 0x62]);
    let mut lines = vec![format!(
        "wcsftime(a U+3000 b): {n}, errno {errno}, first {first}"
    )];
    for format in ["%q", "%", "abc%"] {
        let (n, errno) = narrow_time(ctx, format);
        lines.push(format!("strftime(\"{format}\"): {n}, errno {errno}"));
    }
    lines
}

fn null_lines(ctx: &mut Context) -> Vec<String> {
    let value = |p: u32| if p == 0 { "NULL" } else { "a value" };
    set_errno(ctx, 0);
    let p = getenv(ctx, 0);
    let narrow = format!("getenv(NULL): {}, errno {}", value(p), errno_value(ctx));
    set_errno(ctx, 0);
    let p = _wgetenv(ctx, 0);
    let wide = format!("_wgetenv(NULL): {}, errno {}", value(p), errno_value(ctx));
    vec![narrow, wide]
}

#[test]
fn msvcrt_of_a_64_bit_program() {
    in_own_process(
        concat!(module_path!(), "::msvcrt_of_a_64_bit_program"),
        || {
            let dir = std::env::temp_dir().join(format!("winapi-crtrules-{}", std::process::id()));
            assert!(std::fs::create_dir_all(&dir).is_ok());
            assert!(std::env::set_current_dir(&dir).is_ok());
            let mut ctx = process();
            let ctx = &mut ctx;
            // The probe's groups, in its order.
            let groups: [(&str, fn(&mut Context) -> Vec<String>); 12] = [
                ("fpclass", fpclass_lines),
                ("ungetc", ungetc_lines),
                ("swscanf", swscanf_lines),
                ("scanf", scanf_lines),
                ("fscanf", fscanf_lines),
                ("strftime", strftime_lines),
                ("tz", tz_lines),
                ("ranges", range_lines),
                ("daylight", edge_lines),
                ("mktime", mktime_lines),
                ("bad formats", bad_format_lines),
                ("NULL", null_lines),
            ];
            let mut recorded = RECORDED.lines();
            let mut differ = Vec::new();
            for (group, lines) in groups {
                let ours = lines(ctx);
                let theirs: Vec<&str> = recorded.by_ref().take(ours.len()).collect();
                if ours != theirs {
                    differ.push(format!(
                        "{group}:\nours:\n{}\nrecorded:\n{}",
                        ours.join("\n"),
                        theirs.join("\n")
                    ));
                }
            }
            assert!(differ.is_empty(), "{}", differ.join("\n\n"));
            assert_eq!(recorded.next(), None, "lines not made");
        },
    );
}
