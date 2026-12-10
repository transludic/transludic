//! Unit tests of msvcrt functions winapi already had (math, strings, number parsing, printf,
//! sscanf, rand, gmtime/asctime, stdio, heap). Expected values: probes/msvcrt_batch2.wine.txt,
//! what deusex-web's tools/wineprobe/msvcrt_batch2.c printed under Wine (see tests.rs).

use runtime::Context;

use super::tests::{A, B, C, D, E, bits, ctx, errno, get, put, putw, set_errno0, w, wine_in};
use super::*;
use crate::test_util::in_own_process;

const BATCH2: &str = include_str!("probes/msvcrt_batch2.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(BATCH2, line)
}

/// The probe's inputs X[].
const X: [f64; 18] = [
    0.0,
    -0.0,
    0.5,
    -0.5,
    1.0,
    -1.0,
    2.0,
    10.0,
    -10.0,
    1e-300,
    1e300,
    710.0,
    -745.5,
    std::f64::consts::PI, // the probe's 3.141592653589793
    1.5e10,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NAN,
];

#[test]
fn math_one_argument() {
    in_own_process(concat!(module_path!(), "::math_one_argument"), || {
        let mut ctx = ctx();
        type F = fn(&mut Context, f64) -> f64;
        let fs: [(&str, F); 16] = [
            ("acos", acos),
            ("asin", asin),
            ("atan", atan),
            ("sin", sin),
            ("cos", cos),
            ("tan", tan),
            ("sinh", sinh),
            ("cosh", cosh),
            ("tanh", tanh),
            ("sqrt", sqrt),
            ("log", log),
            ("log10", log10),
            ("exp", exp),
            ("floor", floor),
            ("ceil", ceil),
            ("fabs", fabs),
        ];
        let mut bad = Vec::new();
        for (name, f) in fs {
            for (i, &x) in X.iter().enumerate() {
                set_errno0(&mut ctx);
                let r = f(&mut ctx, x);
                for line in [
                    format!("{name}[{i}]={}", bits(r)),
                    format!("{name}[{i}] errno={}", errno(&mut ctx)),
                ] {
                    if !BATCH2.lines().any(|l| l == line) {
                        bad.push(line);
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "lines Wine didn't print:\n{}",
            bad.join("\n")
        );
    });
}

#[test]
fn math_two_arguments() {
    in_own_process(concat!(module_path!(), "::math_two_arguments"), || {
        let mut ctx = ctx();
        type F = fn(&mut Context, f64, f64) -> f64;
        let fs: [(&str, F); 3] = [("atan2", atan2), ("pow", pow), ("fmod", fmod)];
        let mut bad = Vec::new();
        for (name, f) in fs {
            for (i, &x) in X.iter().enumerate() {
                for k in [0usize, 2, 4, 5, 6, 8, 15, 17] {
                    set_errno0(&mut ctx);
                    let r = f(&mut ctx, x, X[k]);
                    for line in [
                        format!("{name}[{i},{k}]={}", bits(r)),
                        format!("{name}[{i},{k}] errno={}", errno(&mut ctx)),
                    ] {
                        if !BATCH2.lines().any(|l| l == line) {
                            bad.push(line);
                        }
                    }
                }
            }
        }
        let mut bad2 = Vec::new();
        for (i, &x) in X.iter().enumerate() {
            ctx.memory.write::<i32>(A, 12345);
            let m = frexp(&mut ctx, x, A);
            bad2.push(format!("frexp[{i}]={}", bits(m)));
            bad2.push(format!("frexp[{i}] e={}", ctx.memory.read::<i32>(A)));
            ctx.memory.write::<u64>(B, 99f64.to_bits());
            let fr = modf(&mut ctx, x, B);
            bad2.push(format!("modf[{i}]={}", bits(fr)));
            bad2.push(format!(
                "modf[{i}].int={}",
                bits(f64::from_bits(ctx.memory.read::<u64>(B)))
            ));
            for e in [0, 1, -1, 3, 1024, -1080, 2000] {
                set_errno0(&mut ctx);
                let r = ldexp(&mut ctx, x, e);
                bad2.push(format!("ldexp[{i},{e}]={}", bits(r)));
                bad2.push(format!("ldexp[{i},{e}] errno={}", errno(&mut ctx)));
            }
        }
        bad.extend(
            bad2.into_iter()
                .filter(|line| !BATCH2.lines().any(|l| l == line)),
        );
        assert!(
            bad.is_empty(),
            "lines Wine didn't print:\n{}",
            bad.join("\n")
        );
    });
}

#[test]
fn strings() {
    in_own_process(concat!(module_path!(), "::strings"), || {
        let mut ctx = ctx();
        put(&mut ctx, A, &[b'X'; 20]);
        put(&mut ctx, B, b"abc");
        strncpy(&mut ctx, A, B, 6);
        let m = |ctx: &Context, i: u32| ctx.memory.read::<u8>(A + i);
        wine(&format!(
            "strncpy(abc,6)={}|{}{}{}|{}",
            get(&ctx, A),
            m(&ctx, 3),
            m(&ctx, 4),
            m(&ctx, 5),
            m(&ctx, 6) as char
        ));
        put(&mut ctx, A, &[b'X'; 20]);
        put(&mut ctx, B, b"abcdef");
        strncpy(&mut ctx, A, B, 3);
        wine(&format!("strncpy(abcdef,3)={}", get(&ctx, A)));
        for (b, n) in [("cdef", 2), ("cd", 9)] {
            put(&mut ctx, A, b"ab");
            put(&mut ctx, B, b.as_bytes());
            strncat(&mut ctx, A, B, n);
            wine(&format!("strncat(ab,{b},{n})={}", get(&ctx, A)));
        }
        put(&mut ctx, A, b"abcdefgh");
        memmove(&mut ctx, A + 2, A, 5);
        wine(&format!("memmove(+2)={}", get(&ctx, A)));
        put(&mut ctx, A, b"abcdefgh");
        memmove(&mut ctx, A, A + 3, 5);
        wine(&format!("memmove(-3)={}", get(&ctx, A)));
        put(&mut ctx, A, b"abcdefgh");
        put(&mut ctx, B, b"XYZ");
        memcpy(&mut ctx, A + 1, B, 3);
        wine(&format!("memcpy={}", get(&ctx, A)));
        put(&mut ctx, A, b"\0\0\0\0");
        memset(&mut ctx, A, b'q' as i32, 4);
        wine(&format!("memset={}", get(&ctx, A)));
        let mc = |ctx: &mut Context, a: &[u8], b: &[u8], n: u32| {
            put(ctx, A, a);
            put(ctx, B, b);
            memcmp(ctx, A, B, n)
        };
        let line = format!(
            "memcmp(abc,abd,3)={} memcmp(abd,abc,3)={} memcmp(abc,abd,2)={} memcmp(a\\x80,a\\x01,2)={}",
            mc(&mut ctx, b"abc", b"abd", 3),
            mc(&mut ctx, b"abd", b"abc", 3),
            mc(&mut ctx, b"abc", b"abd", 2),
            mc(&mut ctx, b"a\x80", b"a\x01", 2)
        );
        wine(&line);
        let s = put(&mut ctx, A, b"hello");
        let idx = |p: u32, s: u32| if p == 0 { -1 } else { (p - s) as i32 };
        let l = memchr(&mut ctx, s, 'l' as i32, 5);
        let z = memchr(&mut ctx, s, 'z' as i32, 5);
        let o = memchr(&mut ctx, s, 'o' as i32, 4);
        wine(&format!(
            "memchr(l)={} memchr(z)={} memchr(o,4)={}",
            idx(l, s),
            if z != 0 { 1 } else { -1 },
            if o != 0 { 1 } else { -1 }
        ));
        let pairs: [(&[u8], &[u8]); 9] = [
            (b"abc", b"ABD"),
            (b"ABC", b"abc"),
            (b"b", b"A"),
            (b"ab", b"abc"),
            (b"[", b"a"),
            (b"\xe9", b"\xc9"),
            (b"_", b"a"),
            (b"", b""),
            (b"Z", b"a"),
        ];
        for (i, (a, b)) in pairs.iter().enumerate() {
            put(&mut ctx, A, a);
            put(&mut ctx, B, b);
            let line = format!(
                "cmp[{i}] strcmp={} _stricmp={} _strcmpi={} _strnicmp1={} _strnicmp9={} strncmp1={} strncmp9={}",
                strcmp(&mut ctx, A, B),
                _stricmp(&mut ctx, A, B),
                _strcmpi(&mut ctx, A, B),
                _strnicmp(&mut ctx, A, B, 1),
                _strnicmp(&mut ctx, A, B, 9),
                strncmp(&mut ctx, A, B, 1),
                strncmp(&mut ctx, A, B, 9)
            );
            wine(&line);
        }
        let s = put(&mut ctx, A, b"hello world");
        let sub = |ctx: &mut Context, t: &str| put(ctx, B, t.as_bytes());
        let mut line = String::new();
        for (name, c) in [
            ("o", 'o' as i32),
            ("0", 0),
            ("z", 'z' as i32),
            ("o+256", 'o' as i32 + 256),
        ] {
            let p = strchr(&mut ctx, s, c);
            line += &format!("strchr({name})={} ", idx(p, s));
        }
        for (name, c) in [("o", 'o' as i32), ("0", 0)] {
            let p = strrchr(&mut ctx, s, c);
            line += &format!("strrchr({name})={} ", idx(p, s));
        }
        for t in ["wor", "", "worlds"] {
            let b = sub(&mut ctx, t);
            let p = strstr(&mut ctx, s, b);
            line += &format!("strstr({t})={} ", idx(p, s));
        }
        let b = sub(&mut ctx, "wr");
        let p = strpbrk(&mut ctx, s, b);
        line += &format!("strpbrk(wr)={} ", idx(p, s));
        let leh = put(&mut ctx, C, b"leh");
        let sw = put(&mut ctx, D, b" w");
        line += &format!(
            "strlen={} strspn={} strcspn={}",
            strlen(&mut ctx, s),
            strspn(&mut ctx, s, leh),
            strcspn(&mut ctx, s, sw)
        );
        wine(&line);
        let t = put(&mut ctx, A, b"  a,b;;c  ,");
        let delim = put(&mut ctx, B, b" ,;");
        let mut line = "strtok:".to_string();
        let mut p = strtok(&mut ctx, t, delim);
        while p != 0 {
            line += &format!(" [{}]", get(&ctx, p));
            p = strtok(&mut ctx, 0, delim);
        }
        wine(&line);
        type F = fn(&mut Context, i32) -> i32;
        let classes: [F; 11] = [
            isspace, isdigit, isalnum, isalpha, isupper, islower, isprint, isgraph, ispunct,
            iscntrl, isxdigit,
        ];
        let mut line = "ctype:".to_string();
        for c in -1..256 {
            line += " ";
            for f in classes {
                line += &format!("{:x}.", (f(&mut ctx, c) != 0) as i32);
            }
            line += &format!("{:x}.{:x}", toupper(&mut ctx, c), tolower(&mut ctx, c));
        }
        wine(&line);
    });
}

const NUMBERS: [&str; 19] = [
    "42",
    "  -17abc",
    "+8",
    "0x1f",
    "2147483648",
    "-2147483649",
    "99999999999",
    "",
    "abc",
    "1e3",
    "3.75",
    "-0.5e-2",
    " .5",
    "1.",
    "1e400",
    "1e-400",
    "0x10",
    "010",
    "\t\n 7",
];

#[test]
fn number_parsing() {
    in_own_process(concat!(module_path!(), "::number_parsing"), || {
        let mut ctx = ctx();
        let end_at = E;
        for (i, n) in NUMBERS.iter().enumerate() {
            let s = put(&mut ctx, A, n.as_bytes());
            let end = |ctx: &Context| ctx.memory.read::<u32>(end_at) as i32 - s as i32;
            set_errno0(&mut ctx);
            let r = atoi(&mut ctx, s);
            let mut line = format!("atoi[{i}]={r} errno={} ", errno(&mut ctx));
            line += &format!("atol={} ", atol(&mut ctx, s));
            set_errno0(&mut ctx);
            let l = strtol(&mut ctx, s, end_at, 0);
            line += &format!("strtol0={l} end={} errno={} ", end(&ctx), errno(&mut ctx));
            set_errno0(&mut ctx);
            let l = strtol(&mut ctx, s, end_at, 10);
            line += &format!("strtol10={l} end={} errno={} ", end(&ctx), errno(&mut ctx));
            set_errno0(&mut ctx);
            let u = strtoul(&mut ctx, s, end_at, 16);
            line += &format!("strtoul16={u} end={} errno={} ", end(&ctx), errno(&mut ctx));
            set_errno0(&mut ctx);
            let d = strtod(&mut ctx, s, end_at);
            line += &format!(
                "strtod end={} errno={} strtod[{i}]={}",
                end(&ctx),
                errno(&mut ctx),
                bits(d)
            );
            wine(&line);
            let d = atof(&mut ctx, s);
            wine(&format!("atof[{i}]={}", bits(d)));
        }
    });
}

/// A cdecl call's frame for a varargs builtin: the return address at esp, then the arguments.
enum Arg {
    U(u32),
    F(f64),
    L(i64),
}

fn frame(ctx: &mut Context, args: &[Arg]) {
    let base = 0x7000;
    ctx.cpu.regs.esp = base;
    ctx.memory.write::<u32>(base, crate::test_util::RET);
    let mut at = base + 4;
    for a in args {
        match *a {
            Arg::U(v) => {
                ctx.memory.write::<u32>(at, v);
                at += 4;
            }
            Arg::F(v) => {
                ctx.memory.write::<u64>(at, v.to_bits());
                at += 8;
            }
            Arg::L(v) => {
                ctx.memory.write::<i64>(at, v);
                at += 8;
            }
        }
    }
}

/// The units of the wide string printed into `at`, as the probe shows them.
fn units(ctx: &Context, at: u32, n: usize) -> String {
    (0..n)
        .map(|i| format!("{:04x}.", ctx.memory.read::<u16>(at + 2 * i as u32)))
        .collect()
}

#[test]
#[allow(clippy::approx_constant)] // 3.14159 is the probe's printf argument, not an approximation of pi
fn printf_family() {
    in_own_process(concat!(module_path!(), "::printf_family"), || {
        use Arg::*;
        // As msvcr80, whose printf has "ll" in Microsoft's runtime and Wine's alike: msvcrt.dll
        // and msvcr71 read one 32-bit argument for it (issue 0730; ms_tests checks that).
        super::version::set_msvcr_ver(80);
        let mut ctx = ctx();
        let buf = 0x5000;
        let fmt = |ctx: &mut Context, f: &str| put(ctx, A, f.as_bytes());
        let f = fmt(
            &mut ctx,
            "%d|%5d|%-5d|%05d|%+d|%x|%X|%#x|%o|%u|%c|%s|%.2s|%%",
        );
        let (s1, s2) = (put(&mut ctx, B, b"str"), put(&mut ctx, C, b"string"));
        let n = |v: i32| U(v as u32);
        frame(
            &mut ctx,
            &[
                U(buf),
                U(f),
                n(42),
                n(-42),
                n(7),
                n(7),
                n(7),
                n(255),
                n(255),
                n(255),
                n(8),
                n(-1),
                n('z' as i32),
                U(s1),
                U(s2),
            ],
        );
        let r = sprintf(&mut ctx);
        wine(&format!("sprintf1={r} [{}]", get(&ctx, buf)));
        let f = fmt(
            &mut ctx,
            "%f|%.3f|%e|%E|%g|%G|%10.4f|%-10.2e|%.0f|%#.0f|%g|%g|%g",
        );
        frame(
            &mut ctx,
            &[
                U(buf),
                U(f),
                F(3.14159),
                F(2.0 / 3.0),
                F(12345.678),
                F(0.00012),
                F(100000.0),
                F(1e-5),
                F(-3.5),
                F(1234.5),
                F(2.5),
                F(2.0),
                F(1e100),
                F(0.0001),
                F(123456789.0),
            ],
        );
        let r = sprintf(&mut ctx);
        wine(&format!("sprintf2={r} [{}]", get(&ctx, buf)));
        let f = fmt(&mut ctx, "%I64d|%I64x|%lld|%hd|%hhd|%ld|%p|%n");
        frame(
            &mut ctx,
            &[
                U(buf),
                U(f),
                L(-5),
                L(0x123456789a),
                L(77),
                n(70000),
                n(300),
                n(9),
                U(0x1234),
                U(D),
            ],
        );
        let r = sprintf(&mut ctx);
        wine(&format!(
            "sprintf3={r} [{}] n={}",
            get(&ctx, buf),
            ctx.memory.read::<i32>(D)
        ));
        let f = fmt(&mut ctx, "%f|%f|%f|%e|%g");
        let neg_nan = f64::from_bits(0x7ff8_0000_0000_0000 | (1 << 63));
        frame(
            &mut ctx,
            &[
                U(buf),
                U(f),
                F(f64::INFINITY),
                F(f64::NEG_INFINITY),
                F(f64::NAN),
                F(f64::INFINITY),
                F(neg_nan),
            ],
        );
        let r = sprintf(&mut ctx);
        wine(&format!("sprintf4={r} [{}]", get(&ctx, buf)));
        let f = fmt(&mut ctx, "%S|%ls|%C|%lc|%ws");
        let (w1, w2, w3) = (
            putw(&mut ctx, B, &w("wide")),
            putw(&mut ctx, C, &w("ls")),
            putw(&mut ctx, D, &w("ws")),
        );
        frame(
            &mut ctx,
            &[
                U(buf),
                U(f),
                U(w1),
                U(w2),
                n('W' as i32),
                n('c' as i32),
                U(w3),
            ],
        );
        let r = sprintf(&mut ctx);
        wine(&format!("sprintf5={r} [{}]", get(&ctx, buf)));
        let f = fmt(&mut ctx, "%s");
        let s = put(&mut ctx, B, b"abcdefgh");
        for count in [5u32, 8, 9] {
            put(&mut ctx, buf, &[b'X'; 20]);
            frame(&mut ctx, &[U(buf), U(count), U(f), U(s)]);
            let r = _snprintf(&mut ctx);
            ctx.memory.write::<u8>(buf + 10, 0);
            wine(&format!("_snprintf({count})={r} [{}]", get(&ctx, buf)));
        }
        // _vsnprintf and vsprintf take a va_list: the arguments in memory.
        let va = 0x6000;
        put(&mut ctx, buf, &[b'X'; 20]);
        let f = fmt(&mut ctx, "%d");
        ctx.memory.write::<i32>(va, 123456);
        let r = _vsnprintf(&mut ctx, buf, 4, f, va);
        ctx.memory.write::<u8>(buf + 10, 0);
        wine(&format!("_vsnprintf(4)={r} [{}]", get(&ctx, buf)));
        let f = fmt(&mut ctx, "%s-%d");
        let x = put(&mut ctx, B, b"x");
        ctx.memory.write::<u32>(va, x);
        ctx.memory.write::<i32>(va + 4, 5);
        let r = _vsnprintf(&mut ctx, buf, 100, f, va);
        wine(&format!("_vsnprintf(100)={r} [{}]", get(&ctx, buf)));
        let f = fmt(&mut ctx, "%c%c%s");
        let cd = put(&mut ctx, B, b"cd");
        ctx.memory.write::<i32>(va, 'a' as i32);
        ctx.memory.write::<i32>(va + 4, 'b' as i32);
        ctx.memory.write::<u32>(va + 8, cd);
        let r = vsprintf(&mut ctx, buf, f, va);
        wine(&format!("vsprintf={r} [{}]", get(&ctx, buf)));
        let wf = putw(&mut ctx, A, &w("%d-%s-%S"));
        let (wide, narrow) = (putw(&mut ctx, B, &w("wide")), put(&mut ctx, C, b"narrow"));
        frame(&mut ctx, &[U(buf), U(64), U(wf), n(5), U(wide), U(narrow)]);
        let r = _snwprintf(&mut ctx);
        wine(&format!(
            "_snwprintf={r} [{}]",
            units(&ctx, buf, r.max(0) as usize)
        ));
        for i in 0..8 {
            ctx.memory.write::<u16>(buf + 2 * i, 0x5858);
        }
        let wf = putw(&mut ctx, A, &w("%d"));
        frame(&mut ctx, &[U(buf), U(3), U(wf), n(123456)]);
        let r = _snwprintf(&mut ctx);
        let u = |i: u32| ctx.memory.read::<u16>(buf + 2 * i);
        wine(&format!(
            "_snwprintf(3)={r} [{:04x} {:04x} {:04x} {:04x}]",
            u(0),
            u(1),
            u(2),
            u(3)
        ));
        let wf = putw(&mut ctx, A, &w("%x/%c"));
        frame(&mut ctx, &[U(buf), U(wf), n(255), n('q' as i32)]);
        let r = swprintf(&mut ctx);
        wine(&format!(
            "swprintf={r} [{}]",
            units(&ctx, buf, r.max(0) as usize)
        ));
    });
}

#[test]
fn sscanf_rand_time() {
    in_own_process(concat!(module_path!(), "::sscanf_rand_time"), || {
        use Arg::*;
        let mut ctx = ctx();
        let (pa, pb, pc, pd) = (0x5000, 0x5010, 0x5020, 0x5030);
        let scan = |ctx: &mut Context, input: &str, f: &str, ptrs: &[u32]| {
            let i = put(ctx, A, input.as_bytes());
            let f = put(ctx, B, f.as_bytes());
            let mut args = vec![U(i), U(f)];
            args.extend(ptrs.iter().map(|&p| U(p)));
            frame(ctx, &args);
            sscanf(ctx)
        };
        let get_i = |ctx: &Context, p: u32| ctx.memory.read::<i32>(p);
        for p in [pa, pb, pc, pd] {
            ctx.memory.write::<i32>(p, -1);
        }
        let r = scan(&mut ctx, "12 34", "%d %d", &[pa, pb]);
        wine(&format!(
            "sscanf1={r} {} {}",
            get_i(&ctx, pa),
            get_i(&ctx, pb)
        ));
        let r = scan(&mut ctx, "x=0x1F, y=-7", "x=%x, y=%d", &[pc, pa]);
        wine(&format!(
            "sscanf2={r} {} {}",
            ctx.memory.read::<u32>(pc),
            get_i(&ctx, pa)
        ));
        let r = scan(&mut ctx, "3.5 2.25e2", "%f %lf", &[pa, pd]);
        let f = f32::from_bits(ctx.memory.read::<u32>(pa)) as f64;
        wine(&format!("sscanf3={r} f={}", bits(f)));
        wine(&format!(
            "sscanf3 g={}",
            bits(f64::from_bits(ctx.memory.read::<u64>(pd)))
        ));
        let (s1, s2, c) = (0x5100, 0x5140, 0x5180);
        let r = scan(&mut ctx, "hello world!", "%s %[a-z]%c", &[s1, s2, c]);
        wine(&format!(
            "sscanf4={r} [{}] [{}] [{}]",
            get(&ctx, s1),
            get(&ctx, s2),
            ctx.memory.read::<u8>(c) as char
        ));
        ctx.memory.write::<i32>(pa, -1);
        ctx.memory.write::<i32>(pb, -1);
        let r = scan(&mut ctx, "", "%d", &[pa]);
        wine(&format!("sscanf5={r} {}", get_i(&ctx, pa)));
        let r = scan(&mut ctx, "abc", "%d", &[pa]);
        wine(&format!("sscanf6={r} {}", get_i(&ctx, pa)));
        let r = scan(&mut ctx, "123456", "%3d%2d", &[pa, pb]);
        wine(&format!(
            "sscanf7={r} {} {}",
            get_i(&ctx, pa),
            get_i(&ctx, pb)
        ));
        let r = scan(&mut ctx, "12 junk", "%d %*s %d", &[pa, pb]);
        wine(&format!("sscanf8={r} {}", get_i(&ctx, pa)));
        let r = scan(&mut ctx, "077 0x10 10", "%i %i %i", &[pa, pb, pc]);
        wine(&format!(
            "sscanf9={r} {} {} {}",
            get_i(&ctx, pa),
            get_i(&ctx, pb),
            ctx.memory.read::<u32>(pc)
        ));
        for seed in [1u32, 12345] {
            srand(&mut ctx, seed);
            let v: String = (0..5).map(|_| format!(" {}", rand(&mut ctx))).collect();
            wine(&format!("rand{seed}:{v}"));
        }
        for (i, t) in [0i32, 86399, 951782400, 1000000000, 2147483647]
            .iter()
            .enumerate()
        {
            ctx.memory.write::<i32>(C, *t);
            let tm = gmtime(&mut ctx, C);
            let f: Vec<i32> = (0..9).map(|k| ctx.memory.read::<i32>(tm + 4 * k)).collect();
            let a = asctime(&mut ctx, tm);
            let line = format!(
                "gmtime[{i}]={} {} {} {} {} {} {} {} {} asctime={}",
                f[0],
                f[1],
                f[2],
                f[3],
                f[4],
                f[5],
                f[6],
                f[7],
                f[8],
                get(&ctx, a).trim_end_matches('\n')
            );
            wine(&line);
        }
        ctx.memory.write::<i32>(C, -1);
        set_errno0(&mut ctx);
        let tm = gmtime(&mut ctx, C);
        // msvcrt.dll sets no errno here, as Microsoft's 6.00 (probes/msvcrt_time.native.txt;
        // issue 0794): Wine's errno 22 (msvcrt_batch2.wine.txt) is not followed.
        assert_eq!(tm, 0);
        super::tests::wine_in(
            include_str!("probes/msvcrt_time.native.txt"),
            &format!("gmtime(-1) errno={}", errno(&mut ctx)),
        );
    });
}

#[test]
fn stdio_files() {
    in_own_process(concat!(module_path!(), "::stdio_files"), || {
        use Arg::*;
        let dir = std::env::temp_dir().join(format!("crtcov-stdio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let mut ctx = ctx();
        let s = |ctx: &mut Context, at: u32, t: &str| put(ctx, at, t.as_bytes());
        let name = s(&mut ctx, A, "probe2.txt");
        let mode = |ctx: &mut Context, m: &str| put(ctx, B, m.as_bytes());
        let m = mode(&mut ctx, "w");
        let f = fopen(&mut ctx, name, m);
        let fmt = s(&mut ctx, C, "line1\nline2\n%d\n");
        frame(&mut ctx, &[U(f), U(fmt), U(3)]);
        wine(&format!("fprintf={}", fprintf(&mut ctx)));
        let r = fputc(&mut ctx, 'Z' as i32, f);
        let tail = s(&mut ctx, C, "tail");
        let r2 = fputs(&mut ctx, tail, f);
        wine(&format!("fputc={r} fputs={r2}"));
        wine(&format!("fclose={}", fclose(&mut ctx, f)));
        let m = mode(&mut ctx, "rb");
        let f = fopen(&mut ctx, name, m);
        fseek(&mut ctx, f, 0, 2);
        wine(&format!("binary size={}", ftell(&mut ctx, f)));
        fclose(&mut ctx, f);
        let m = mode(&mut ctx, "r");
        let f = fopen(&mut ctx, name, m);
        let line = 0x5000;
        fgets(&mut ctx, line, 64, f);
        let pos = ftell(&mut ctx, f);
        wine(&format!(
            "fgets=[{}",
            get(&ctx, line).trim_end_matches('\n')
        ));
        wine(&format!("] ftell={pos}"));
        let (c1, c2) = (fgetc(&mut ctx, f), fgetc(&mut ctx, f));
        wine(&format!("fgetc={c1} fgetc={c2}"));
        let r = fread(&mut ctx, line, 1, 5, f);
        ctx.memory.write::<u8>(line + r, 0);
        let pos = ftell(&mut ctx, f);
        let text = get(&ctx, line);
        let (first, second) = text.split_once('\n').unwrap();
        wine(&format!("fread={r} [{first}"));
        wine(&format!("{second}] ftell={pos}"));
        let r = fseek(&mut ctx, f, 2, 0);
        let pos = ftell(&mut ctx, f);
        let c1 = fgetc(&mut ctx, f);
        wine(&format!("fseek(2,SET)={r} ftell={pos} fgetc={c1}"));
        let r = fseek(&mut ctx, f, -1, 2);
        let (c1, c2) = (fgetc(&mut ctx, f), fgetc(&mut ctx, f));
        wine(&format!(
            "fseek(-1,END)={r} fgetc={c1} fgetc={c2} feof={}",
            (feof(&mut ctx, f) != 0) as i32
        ));
        rewind(&mut ctx, f);
        let pos = ftell(&mut ctx, f);
        wine(&format!(
            "rewind: feof={} ftell={pos} ferror={}",
            (feof(&mut ctx, f) != 0) as i32,
            (ferror(&mut ctx, f) != 0) as i32
        ));
        let r = fread(&mut ctx, line, 1, 63, f);
        let hex: String = (0..r)
            .map(|i| format!("{:02x}", ctx.memory.read::<u8>(line + i)))
            .collect();
        wine(&format!("fread all={r} [{hex}]"));
        let r = (fgets(&mut ctx, line, 64, f) != 0) as i32;
        wine(&format!(
            "fgets at eof={r} feof={}",
            (feof(&mut ctx, f) != 0) as i32
        ));
        clearerr(&mut ctx, f);
        wine(&format!(
            "clearerr feof={}",
            (feof(&mut ctx, f) != 0) as i32
        ));
        let r = fflush(&mut ctx, f);
        wine(&format!(
            "fflush={r} fileno>2={}",
            (_fileno(&mut ctx, f) > 2) as i32
        ));
        fclose(&mut ctx, f);
        let missing = s(&mut ctx, C, "no_such.txt");
        let m = mode(&mut ctx, "r");
        set_errno0(&mut ctx);
        let f = fopen(&mut ctx, missing, m);
        wine(&format!("fopen(missing)={f:08x} errno={}", errno(&mut ctx)));
        let m = mode(&mut ctx, "q");
        set_errno0(&mut ctx);
        let f = fopen(&mut ctx, name, m);
        wine(&format!(
            "fopen(bad mode)={f:08x} errno={}",
            errno(&mut ctx)
        ));
        let m = mode(&mut ctx, "a+");
        let f = fopen(&mut ctx, name, m);
        let app = s(&mut ctx, C, "APP");
        fputs(&mut ctx, app, f);
        fseek(&mut ctx, f, 0, 0);
        let r = fread(&mut ctx, line, 1, 63, f);
        ctx.memory.write::<u8>(line + r, 0);
        let all = get(&ctx, line);
        wine(&format!("a+ read={r} ends={}", &all[all.len() - 7..]));
        fclose(&mut ctx, f);
        set_errno0(&mut ctx);
        let r = _write(&mut ctx, 99, line, 1);
        wine(&format!("_write(99)={r} errno={}", errno(&mut ctx)));
        set_errno0(&mut ctx);
        let r = _read(&mut ctx, 99, line, 1);
        wine(&format!("_read(99)={r} errno={}", errno(&mut ctx)));
        let third = s(&mut ctx, C, "probe3.txt");
        wine(&format!("rename={}", rename(&mut ctx, name, third)));
        let m = mode(&mut ctx, "w");
        let f = fopen(&mut ctx, name, m);
        fclose(&mut ctx, f);
        set_errno0(&mut ctx);
        let r = rename(&mut ctx, third, name);
        wine(&format!("rename(exists)={r} errno={}", errno(&mut ctx)));
        let (r, r2) = (remove(&mut ctx, name), remove(&mut ctx, third));
        wine(&format!("remove={r} remove={r2}"));
        set_errno0(&mut ctx);
        let r = remove(&mut ctx, third);
        wine(&format!("remove(again)={r} errno={}", errno(&mut ctx)));
        let d = s(&mut ctx, D, "probe2_dir");
        let r = _mkdir(&mut ctx, d);
        set_errno0(&mut ctx);
        let r2 = _mkdir(&mut ctx, d);
        wine(&format!(
            "_mkdir={r} _mkdir(again)={r2} errno={}",
            errno(&mut ctx)
        ));
        wine(&format!("_rmdir={}", _rmdir(&mut ctx, d)));
        let cwd = _getcwd(&mut ctx, 0, 0);
        let cwd = get(&ctx, cwd);
        let ok = cwd.len() > 2 && cwd.as_bytes()[1] == b':';
        wine(&format!("_getcwd(NULL,0) ok={}", ok as i32));
        set_errno0(&mut ctx);
        let p = _getcwd(&mut ctx, E, 2);
        wine(&format!("_getcwd(buf,2)={p:08x} errno={}", errno(&mut ctx)));
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn heap() {
    in_own_process(concat!(module_path!(), "::heap"), || {
        let mut ctx = ctx();
        let p = malloc(&mut ctx, 10);
        wine(&format!(
            "malloc ok={} align8={} _msize={}",
            (p != 0) as i32,
            (p & 7 == 0) as i32,
            _msize(&mut ctx, p)
        ));
        put(&mut ctx, p, b"abcdefghi");
        let q = realloc(&mut ctx, p, 100);
        wine(&format!(
            "realloc grow keeps={} _msize={}",
            (get(&ctx, q) == "abcdefghi") as i32,
            _msize(&mut ctx, q)
        ));
        let q = realloc(&mut ctx, q, 3);
        let keeps = (0..3).all(|i| ctx.memory.read::<u8>(q + i) == b"abc"[i as usize]);
        wine(&format!(
            "realloc shrink keeps={} _msize={}",
            keeps as i32,
            _msize(&mut ctx, q)
        ));
        wine(&format!("realloc(p,0)={:08x}", realloc(&mut ctx, q, 0)));
        let q = calloc(&mut ctx, 4, 4);
        let zero = (0..16).all(|i| ctx.memory.read::<u8>(q + i) == 0);
        wine(&format!("calloc zero={}", zero as i32));
        free(&mut ctx, q);
        set_errno0(&mut ctx);
        let q = calloc(&mut ctx, 0x10000, 0x10000);
        wine(&format!(
            "calloc(overflow)={q:08x} errno={}",
            errno(&mut ctx)
        ));
        set_errno0(&mut ctx);
        let q = malloc(&mut ctx, 0xfffffff0);
        wine(&format!("malloc(huge)={q:08x} errno={}", errno(&mut ctx)));
        let d = put(&mut ctx, A, b"dup");
        let q = _strdup(&mut ctx, d);
        wine(&format!("_strdup={}", get(&ctx, q)));
        free(&mut ctx, q);
        wine(&format!("_strdup(NULL)={:08x}", _strdup(&mut ctx, 0)));
        free(&mut ctx, 0);
    });
}
