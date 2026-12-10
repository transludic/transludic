//! The environment (issue 0773): _environ/_wenviron/__initenv/__winitenv, their accessors,
//! __getmainargs/__wgetmainargs, _putenv/_wputenv, getenv/_wgetenv and the _s functions.
//!
//! Expected values are the lines deusex-web's tools/wineprobe/msvcrt_environ.c printed: under
//! Wine 12 (probes/msvcrt_environ.wine.txt, .msvcr71.wine.txt) and with Microsoft's own DLLs
//! (source native-ms: msvcrt.dll 6.00.8797.0 from undyingdemo, probes/msvcrt_environ.native.txt;
//! msvcr71.dll 7.10.3052.4 from civ4bts, .msvcr71.native.txt). Each runtime follows Microsoft's
//! where Microsoft's two agree (msvcrt.dll) or where msvcr71's answers (msvcr71), and Wine's
//! where Microsoft's has nothing (an export it lacks), faults, or depends on the program's
//! startup code; `Oracle` says which file a line comes from.

use runtime::Context;

use super::tests::{A, B, C, D, E, ctx, errno, put, putw, set_errno0, w, wine_in};
use super::*;
use crate::test_util::in_own_process;

const WINE: &str = include_str!("probes/msvcrt_environ.wine.txt");
const MS600: &str = include_str!("probes/msvcrt_environ.native.txt");
const WINE71: &str = include_str!("probes/msvcrt_environ.msvcr71.wine.txt");
const MS71: &str = include_str!("probes/msvcrt_environ.msvcr71.native.txt");

/// Which probe output a line must be in: the first of `chain` (Microsoft's first) that has a
/// line for that call (none does when the export is missing, or the call faulted there), or
/// the last (Wine's) for a line starting with one of `keep_last` (a deliberate choice: see each
/// list).
pub(super) struct Oracle {
    pub chain: &'static [&'static str],
    pub keep_last: &'static [&'static str],
}

/// A line's call: up to its first '=' or ": " (past a leading "TZ=").
fn key(line: &str) -> &str {
    let start = if line.starts_with("TZ=") { 3 } else { 0 };
    let rest = line.get(start..).unwrap_or("");
    let end = [rest.find('='), rest.find(": ")]
        .into_iter()
        .flatten()
        .min();
    match end {
        Some(i) => line.get(..start + i + 1).unwrap_or(line),
        None => line,
    }
}

impl Oracle {
    #[track_caller]
    pub fn check(&self, line: &str) {
        let k = key(line);
        let last = self.chain.last().copied().unwrap_or("");
        let file = if self.keep_last.iter().any(|p| line.starts_with(p)) {
            last
        } else {
            self.chain
                .iter()
                .copied()
                .find(|f| f.lines().any(|l| l.starts_with(k)))
                .unwrap_or(last)
        };
        wine_in(file, line)
    }
}

/// msvcrt.dll: Microsoft's 6.00 (then msvcr71's, for what 6.00 lacks) where msvcr71 agrees;
/// Wine's for what depends on the program's
/// startup code (Microsoft's DLLs leave __initenv/__winitenv to it, so the first change has
/// nothing to copy) and where only 6.00 differs (its code-page conversions).
const RT: Oracle = Oracle {
    chain: &[MS600, MS71, WINE],
    keep_last: &[
        "start: *_environ",
        "__getmainargs:",
        "after: *__initenv",
        "after: *_wenviron set",
        "__winitenv __wt_w",
        "getenv(__wt_u)",
        "getenv(__wt_?)",
        "_wgetenv(__wt_e)",
    ],
};

/// msvcr71: Microsoft's 7.10, but for what depends on the program's startup code.
const RT71: Oracle = Oracle {
    chain: &[MS71, WINE71],
    keep_last: &[
        "start: *_environ",
        "__getmainargs:",
        "after: *__initenv",
        "after: *_wenviron set",
        "__winitenv __wt_w",
    ],
};

fn yes(b: bool) -> i32 {
    i32::from(b)
}

fn set(p: u32) -> &'static str {
    if p == 0 { "NULL" } else { "set" }
}

/// The probe's guest arrays and strings, read back.
struct T {
    ctx: Context,
    out: Vec<String>,
}

impl T {
    fn p(&mut self, line: String) {
        self.out.push(line);
    }

    fn rd(&self, at: u32) -> u32 {
        self.ctx.memory.read::<u32>(at)
    }

    fn arr(&self, arr: u32) -> Vec<u32> {
        let mut v = Vec::new();
        if arr == 0 {
            return v;
        }
        loop {
            let e = self.rd(arr + 4 * v.len() as u32);
            if e == 0 {
                return v;
            }
            v.push(e);
        }
    }

    fn find(&self, arr: u32, name: &str) -> Option<usize> {
        self.arr(arr).iter().position(|&e| {
            let s = self.ctx.memory.read_cstr(e);
            s.len() > name.len()
                && s[name.len()] == b'='
                && s[..name.len()].eq_ignore_ascii_case(name.as_bytes())
        })
    }

    fn wfind(&self, arr: u32, name: &[u16]) -> Option<usize> {
        self.arr(arr).iter().position(|&e| {
            let s = self.ctx.memory.read_wstr(e).into_vec();
            s.len() > name.len()
                && s[name.len()] == u16::from(b'=')
                && s.iter().zip(name).all(|(a, b)| {
                    let f = |c: u16| if (65..=90).contains(&c) { c + 32 } else { c };
                    f(*a) == f(*b)
                })
        })
    }

    fn putenv(&mut self, s: &str) -> i32 {
        let at = put(&mut self.ctx, E, s.as_bytes());
        _putenv(&mut self.ctx, at)
    }

    fn putenv_b(&mut self, s: &[u8]) -> i32 {
        let at = put(&mut self.ctx, E, s);
        _putenv(&mut self.ctx, at)
    }

    fn wputenv(&mut self, s: &[u16]) -> i32 {
        let at = putw(&mut self.ctx, E, s);
        _wputenv(&mut self.ctx, at)
    }

    fn getenv(&mut self, s: &str) -> u32 {
        let at = put(&mut self.ctx, D, s.as_bytes());
        getenv(&mut self.ctx, at)
    }

    fn wgetenv(&mut self, s: &[u16]) -> u32 {
        let at = putw(&mut self.ctx, D, s);
        _wgetenv(&mut self.ctx, at)
    }

    fn text(&self, p: u32) -> String {
        if p == 0 {
            "(null)".into()
        } else {
            self.ctx
                .memory
                .read_cstr(p)
                .iter()
                .map(|&b| b as char)
                .collect()
        }
    }

    fn hexw(&mut self, tag: &str, p: u32) {
        let body = if p == 0 {
            "NULL".to_string()
        } else {
            self.ctx
                .memory
                .read_wstr(p)
                .into_vec()
                .iter()
                .map(|u| format!("{u:04x} "))
                .collect()
        };
        self.p(format!("{tag}={body}"));
    }

    fn hexa(&mut self, tag: &str, p: u32) {
        let body = if p == 0 {
            "NULL".to_string()
        } else {
            self.ctx
                .memory
                .read_cstr(p)
                .iter()
                .map(|b| format!("{b:02x} "))
                .collect()
        };
        self.p(format!("{tag}={body}"));
    }
}

/// The probe's sequence, as each runtime answers it.
fn run(ver: u32, oracle: &Oracle) {
    super::version::set_msvcr_ver(ver);
    let mut t = T {
        ctx: ctx(),
        out: Vec::new(),
    };
    let has_s = ver == 0 || ver >= 80;
    let p_environ = data_export(&mut t.ctx, "_environ").unwrap_or(0);
    let p_initenv = data_export(&mut t.ctx, "__initenv").unwrap_or(0);
    let p_wenviron = data_export(&mut t.ctx, "_wenviron").unwrap_or(0);
    let p_winitenv = data_export(&mut t.ctx, "__winitenv").unwrap_or(0);

    // start
    let (env, init) = (t.rd(p_environ), t.rd(p_initenv));
    t.p(format!(
        "start: *_environ {}, *__initenv {}, *__initenv==*_environ {}",
        set(env),
        set(init),
        yes(init == env)
    ));
    let (a, b) = (__p__environ(&mut t.ctx), __p___initenv(&mut t.ctx));
    t.p(format!(
        "start: __p__environ()==&_environ {}, __p___initenv()==&__initenv {}",
        yes(a == p_environ),
        yes(b == p_initenv)
    ));
    let (we, wi) = (t.rd(p_wenviron), t.rd(p_winitenv));
    t.p(format!(
        "start: *_wenviron {}, *__winitenv {}",
        set(we),
        set(wi)
    ));
    let (a, b) = (__p__wenviron(&mut t.ctx), __p___winitenv(&mut t.ctx));
    t.p(format!(
        "start: __p__wenviron()==&_wenviron {}, __p___winitenv()==&__winitenv {}",
        yes(a == p_wenviron),
        yes(b == p_winitenv)
    ));
    if ver == 0 {
        t.ctx.memory.write::<u32>(A, 1);
        _get_environ(&mut t.ctx, A);
        let env = t.rd(p_environ);
        t.p(format!("_get_environ==*_environ {}", yes(t.rd(A) == env)));
        t.ctx.memory.write::<u32>(A, 1);
        _get_wenviron(&mut t.ctx, A);
        let (got, we) = (t.rd(A), t.rd(p_wenviron));
        t.p(format!(
            "_get_wenviron==*_wenviron {} ({})",
            yes(got == we),
            set(got)
        ));
    }
    // __getmainargs
    __getmainargs(&mut t.ctx, A, A + 8, A + 16, 0, A + 24);
    let envp = t.rd(A + 16);
    let (env, init, we) = (t.rd(p_environ), t.rd(p_initenv), t.rd(p_wenviron));
    t.p(format!(
        "__getmainargs: envp==*_environ {}, envp==*__initenv {}, *_wenviron {}",
        yes(envp == env),
        yes(envp == init),
        set(we)
    ));
    // the first change
    let (init, before) = (t.rd(p_initenv), t.rd(p_environ));
    let n = t.arr(before).len();
    let r = t.putenv("cat=dog");
    t.p(format!("_putenv(\"cat=dog\")={r}"));
    let env = t.rd(p_environ);
    t.p(format!(
        "after: *__initenv unchanged {}, *_environ moved {}, count +1 {}",
        yes(t.rd(p_initenv) == init),
        yes(env != before),
        yes(t.arr(env).len() == n + 1)
    ));
    let init_now = t.rd(p_initenv);
    let cat_in_init = t.find(init_now, "cat").is_some();
    let cat_last = t.find(env, "cat") == Some(n);
    let we = t.rd(p_wenviron);
    t.p(format!(
        "after: cat in __initenv {}, last entry is cat {}, *_wenviron {}",
        yes(cat_in_init),
        yes(cat_last),
        set(we)
    ));
    let g = t.getenv("cat");
    let entry = t.arr(env)[n];
    t.p(format!(
        "getenv(cat) inside its entry {}",
        yes(g == entry + 4)
    ));
    __getmainargs(&mut t.ctx, A, A + 8, A + 16, 0, A + 24);
    let envp = t.rd(A + 16);
    let (env, init) = (t.rd(p_environ), t.rd(p_initenv));
    t.p(format!(
        "__getmainargs after a change: envp==*_environ {}, envp==*__initenv {}",
        yes(envp == env),
        yes(envp == init)
    ));

    // stability
    t.putenv("__wt_cat=");
    t.putenv("__wt_dog=");
    let n = t.arr(t.rd(p_environ)).len();
    t.putenv("__wt_cat=mew");
    let first = t.arr(t.rd(p_environ))[n];
    let at = t.find(t.rd(p_environ), "__wt_cat") == Some(n);
    let s = t.text(first);
    t.p(format!("cat appended {}: {s}", yes(at)));
    t.putenv("__wt_dog=bark");
    let list = t.arr(t.rd(p_environ));
    let second = list[n + 1];
    let at = t.find(t.rd(p_environ), "__wt_dog") == Some(n + 1);
    t.p(format!(
        "dog appended {}, cat entry kept {}",
        yes(at),
        yes(first == list[n])
    ));
    t.putenv("__wt_cat=purr");
    let list = t.arr(t.rd(p_environ));
    let at = t.find(t.rd(p_environ), "__wt_cat") == Some(n);
    let s = t.text(list[n]);
    t.p(format!(
        "cat replaced in place {}: {s}, dog entry kept {}",
        yes(at),
        yes(second == list[n + 1])
    ));
    let g = t.getenv("__wt_cat");
    t.p(format!(
        "getenv(__wt_cat) inside its entry {}",
        yes(g == list[n] + 9)
    ));
    t.putenv("__wt_cat=");
    let list = t.arr(t.rd(p_environ));
    t.p(format!(
        "cat removed: dog moved down {}, count {}",
        yes(list.get(n) == Some(&second)),
        list.len() - n
    ));
    t.putenv("__wt_dog=");
    let list = t.arr(t.rd(p_environ));
    t.p(format!("dog removed: count {}", list.len() - n));

    // forms
    let (a, b, c) = (t.putenv("="), t.putenv("=dog"), t.putenv("noeq"));
    t.p(format!(
        "_putenv(\"=\")={a} _putenv(\"=dog\")={b} _putenv(\"noeq\")={c}"
    ));
    let r = t.putenv("__wt_none=");
    t.p(format!("_putenv(\"__wt_none=\")={r} (not set before)"));
    let r = t.putenv("__wt_a=b=c");
    let g = t.getenv("__wt_a");
    let s = t.text(g);
    t.p(format!("_putenv(\"__wt_a=b=c\")={r} getenv={s}"));
    t.putenv("__wt_a=");
    t.putenv("__wt_cAt=bar");
    t.putenv("__WT_CAT=BAR");
    let g = t.getenv("__wt_CaT");
    let i = t.find(t.rd(p_environ), "__wt_cat");
    let entry = i.map_or("none".to_string(), |i| t.text(t.arr(t.rd(p_environ))[i]));
    let s = t.text(g);
    t.p(format!("case: getenv(__wt_CaT)={s} entry={entry}"));
    t.putenv("__wt_cat=");
    let g = t.getenv("__wt_cat");
    t.p(format!("getenv(__wt_cat) after removal {}", set(g)));
    let (a, b) = (t.getenv(""), t.getenv("__wt_missing"));
    t.p(format!(
        "getenv(\"\")={} getenv(\"__wt_missing\")={}",
        set(a),
        set(b)
    ));
    let r = _putenv(&mut t.ctx, 0);
    t.p(format!("_putenv(NULL)={r}"));
    set_errno0(&mut t.ctx);
    let r = getenv(&mut t.ctx, 0);
    let e = errno(&mut t.ctx);
    t.p(format!("getenv(NULL)={} errno={e}", set(r)));

    // The CRT's copy and kernel32's environment.
    crate::kernel32::env_set("__wt_k32", Some("meow".into()));
    t.putenv("__wt_other=1");
    let g = t.getenv("__wt_k32");
    // getenv asks kernel32 by name here (kernel32 can't list its environment): Wine's NULL is
    // not reproduced; see environ.rs.
    assert_ne!(g, 0, "getenv finds kernel32's variable by name");
    t.putenv("__wt_crt=woof");
    assert_eq!(
        crate::kernel32::env_get("__wt_crt").as_deref(),
        Some("woof")
    );
    t.putenv("__wt_crt=");
    assert_eq!(crate::kernel32::env_get("__wt_crt"), None);
    t.putenv("__wt_other=");

    // _wenviron
    t.putenv("__wt_w=dog");
    let we = t.rd(p_wenviron);
    t.p(format!("before a wide call: *_wenviron {}", set(we)));
    let r = t.wputenv(&w("__wt_w=dog2"));
    t.p(format!("_wputenv(L\"__wt_w=dog2\")={r}"));
    let (we, wi) = (t.rd(p_wenviron), t.rd(p_winitenv));
    t.p(format!(
        "after: *_wenviron {}, *__winitenv {}, differ {}",
        set(we),
        set(wi),
        yes(wi != we)
    ));
    let i = t.wfind(wi, &w("__wt_w")).map_or(0, |i| t.arr(wi)[i]);
    t.hexw("__winitenv __wt_w", i);
    let i = t.wfind(we, &w("__wt_w")).map_or(0, |i| t.arr(we)[i]);
    t.hexw("_wenviron __wt_w", i);
    let g = t.getenv("__wt_w");
    let s = t.text(g);
    t.p(format!("getenv(__wt_w)={s}"));
    __wgetmainargs(&mut t.ctx, A, A + 8, A + 16, 0, A + 24);
    let wenvp = t.rd(A + 16);
    let (we, wi) = (t.rd(p_wenviron), t.rd(p_winitenv));
    t.p(format!(
        "__wgetmainargs: wenvp==*_wenviron {}, wenvp==*__winitenv {}",
        yes(wenvp == we),
        yes(wenvp == wi)
    ));
    if ver == 0 {
        _get_wenviron(&mut t.ctx, A);
        let got = t.rd(A);
        t.p(format!("_get_wenviron==*_wenviron {}", yes(got == we)));
    }
    let a = __p__wenviron(&mut t.ctx);
    t.p(format!(
        "__p__wenviron()==&_wenviron {}",
        yes(a == p_wenviron)
    ));
    t.putenv("__wt_w2=narrow");
    let g = t.wgetenv(&w("__wt_w2"));
    t.hexw("_wgetenv(__wt_w2)", g);
    let (we, wi) = (t.rd(p_wenviron), t.rd(p_winitenv));
    let (a, b) = (
        t.wfind(we, &w("__wt_w2")).is_some(),
        t.wfind(wi, &w("__wt_w2")).is_some(),
    );
    t.p(format!(
        "narrow change in _wenviron {}, in __winitenv {}",
        yes(a),
        yes(b)
    ));
    t.putenv("__wt_w2=");
    let a = t.wfind(t.rd(p_wenviron), &w("__wt_w2")).is_some();
    t.p(format!("narrow removal in _wenviron {}", yes(a)));
    t.wputenv(&w("__wt_w="));
    let (a, b) = (t.getenv("__wt_w"), t.wgetenv(&w("__wt_w")));
    t.p(format!(
        "wide removal: getenv {}, _wgetenv {}",
        set(a),
        set(b)
    ));

    // Characters the ANSI code page lacks.
    let r = t.wputenv(&w("__wt_u=\u{263a}"));
    t.p(format!("_wputenv(L\"__wt_u=\\u263a\")={r}"));
    let g = t.wgetenv(&w("__wt_u"));
    t.hexw("_wgetenv(__wt_u)", g);
    let g = t.getenv("__wt_u");
    t.hexa("getenv(__wt_u)", g);
    t.wputenv(&w("__wt_u="));
    let r = t.wputenv(&w("__wt_\u{263a}=bark"));
    t.p(format!("_wputenv(L\"__wt_\\u263a=bark\")={r}"));
    let g = t.wgetenv(&w("__wt_\u{263a}"));
    t.hexw("_wgetenv(__wt_\\u263a)", g);
    let g = t.getenv("__wt_?");
    t.hexa("getenv(__wt_?)", g);
    t.wputenv(&w("__wt_\u{263a}="));
    t.putenv_b(b"__wt_e=\xe9");
    let g = t.wgetenv(&w("__wt_e"));
    t.hexw("_wgetenv(__wt_e) of a narrow \\xe9", g);
    t.putenv("__wt_e=");
    let (a, b) = (t.wputenv(&w("=x")), t.wputenv(&w("noeq")));
    t.p(format!("_wputenv(L\"=x\")={a} _wputenv(L\"noeq\")={b}"));
    set_errno0(&mut t.ctx);
    let r = _wgetenv(&mut t.ctx, 0);
    let e = errno(&mut t.ctx);
    t.p(format!("_wgetenv(NULL)={} errno={e}", set(r)));

    if has_s {
        s_functions(&mut t);
    }
    for line in &t.out {
        oracle.check(line);
    }
}

/// _putenv_s, _wputenv_s, getenv_s, _wgetenv_s (msvcrt.dll and msvcr80+).
fn s_functions(t: &mut T) {
    /// How a line shows the variable afterwards: not at all, its value ("(null)" when unset),
    /// its value or "NULL", or only "set"/"NULL".
    #[derive(Clone, Copy)]
    enum Show {
        No,
        Value(&'static str),
        ValueOrNull(&'static str, &'static str),
        Set,
    }
    let shown = |c: &mut Context, show: Show| -> String {
        let (var, label) = match show {
            Show::No => return String::new(),
            Show::Value(v) => (v, "getenv"),
            Show::Set => ("__wt_s", "getenv"),
            Show::ValueOrNull(v, label) => (v, label),
        };
        let at = put(c, D, var.as_bytes());
        let g = getenv(c, at);
        let text: String = if g == 0 {
            String::new()
        } else {
            c.memory.read_cstr(g).iter().map(|&b| b as char).collect()
        };
        let v = match (show, g) {
            (Show::Value(_), 0) => "(null)".to_string(),
            (Show::Set, 0) | (Show::ValueOrNull(..), 0) => "NULL".to_string(),
            (Show::Set, _) => "set".to_string(),
            _ => text,
        };
        format!(" {label}={v}")
    };
    let cases: [(&str, Option<&str>, Option<&str>, Show); 7] = [
        ("NULL,dog", None, Some("dog"), Show::No),
        ("cat,NULL", Some("__wt_s"), None, Show::No),
        ("a=b,NULL", Some("a=b"), None, Show::No),
        (
            "__wt_s,a=b",
            Some("__wt_s"),
            Some("a=b"),
            Show::Value("__wt_s"),
        ),
        (
            "__wt_s,\"\"",
            Some("__wt_s"),
            Some(""),
            Show::ValueOrNull("__wt_s", "getenv"),
        ),
        ("\"\",x", Some(""), Some("x"), Show::No),
        (
            "__wt_q=r,x",
            Some("__wt_q=r"),
            Some("x"),
            Show::ValueOrNull("__wt_q", "getenv(__wt_q)"),
        ),
    ];
    for (tag, n, v, show) in cases {
        let c = &mut t.ctx;
        let n = n.map_or(0, |s| put(c, B, s.as_bytes()));
        let v = v.map_or(0, |s| put(c, C, s.as_bytes()));
        set_errno0(c);
        let r = _putenv_s(c, n, v);
        let e = errno(c);
        let tail = shown(c, show);
        t.p(format!("_putenv_s({tag})={r} errno={e}{tail}"));
    }
    let q = put(&mut t.ctx, B, b"__wt_q=");
    _putenv(&mut t.ctx, q);
    let wcases: [(&str, Option<&str>, Option<&str>, Show); 6] = [
        ("NULL,dog", None, Some("dog"), Show::No),
        ("cat,NULL", Some("__wt_s"), None, Show::No),
        ("a=b,NULL", Some("a=b"), None, Show::No),
        (
            "__wt_s,a=b",
            Some("__wt_s"),
            Some("a=b"),
            Show::Value("__wt_s"),
        ),
        ("__wt_s,\"\"", Some("__wt_s"), Some(""), Show::Set),
        ("\"\",x", Some(""), Some("x"), Show::No),
    ];
    for (tag, n, v, show) in wcases {
        let c = &mut t.ctx;
        let n = n.map_or(0, |s| putw(c, B, &w(s)));
        let v = v.map_or(0, |s| putw(c, C, &w(s)));
        set_errno0(c);
        let r = _wputenv_s(c, n, v);
        let e = errno(c);
        let tail = shown(c, show);
        t.p(format!("_wputenv_s({tag})={r} errno={e}{tail}"));
    }

    // getenv_s
    let c = &mut t.ctx;
    let mut lines = Vec::new();
    let var = put(c, B, b"__wt_g=dog");
    _putenv(c, var);
    let g = put(c, B, b"__wt_g");
    let missing = put(c, C, b"__wt_missing");
    let len = A + 64;
    let buf = A + 96;
    let rl = |c: &Context| c.memory.read::<u32>(len);
    c.memory.write::<u32>(len, 99);
    set_errno0(c);
    let r = getenv_s(c, len, buf, 8, g);
    let e = errno(c);
    let s: String = c.memory.read_cstr(buf).iter().map(|&b| b as char).collect();
    lines.push(format!(
        "getenv_s(found)={r} len={} buf={s} errno={e}",
        rl(c)
    ));
    c.memory.write::<u32>(len, 99);
    put(c, buf, b"xxxxx");
    set_errno0(c);
    let r = getenv_s(c, len, buf, 3, g);
    let e = errno(c);
    lines.push(format!(
        "getenv_s(small)={r} len={} buf[0]={:02x} errno={e}",
        rl(c),
        c.memory.read::<u8>(buf)
    ));
    c.memory.write::<u32>(len, 99);
    set_errno0(c);
    let r = getenv_s(c, len, 0, 0, g);
    let e = errno(c);
    lines.push(format!("getenv_s(NULL,0)={r} len={} errno={e}", rl(c)));
    c.memory.write::<u32>(len, 99);
    set_errno0(c);
    let r = getenv_s(c, len, 0, 5, g);
    let e = errno(c);
    lines.push(format!("getenv_s(NULL,5)={r} len={} errno={e}", rl(c)));
    c.memory.write::<u32>(len, 99);
    put(c, buf, b"xxxxx");
    set_errno0(c);
    let r = getenv_s(c, len, buf, 0, g);
    let e = errno(c);
    lines.push(format!(
        "getenv_s(buf,0)={r} len={} buf[0]={:02x} errno={e}",
        rl(c),
        c.memory.read::<u8>(buf)
    ));
    set_errno0(c);
    let r = getenv_s(c, 0, buf, 8, g);
    let e = errno(c);
    lines.push(format!("getenv_s(NULL len)={r} errno={e}"));
    c.memory.write::<u32>(len, 1);
    put(c, buf, b"x");
    set_errno0(c);
    let r = getenv_s(c, len, buf, 8, missing);
    let e = errno(c);
    lines.push(format!(
        "getenv_s(missing)={r} len={} buf[0]={:02x} errno={e}",
        rl(c),
        c.memory.read::<u8>(buf)
    ));
    c.memory.write::<u32>(len, 1);
    put(c, buf, b"x");
    set_errno0(c);
    let r = getenv_s(c, len, buf, 8, 0);
    let e = errno(c);
    lines.push(format!(
        "getenv_s(NULL name)={r} len={} buf[0]={:02x} errno={e}",
        rl(c),
        c.memory.read::<u8>(buf)
    ));
    let del = put(c, B, b"__wt_g=");
    _putenv(c, del);

    // _wgetenv_s
    let var = putw(c, B, &w("__wt_g=dog"));
    _wputenv(c, var);
    let g = putw(c, B, &w("__wt_g"));
    let missing = putw(c, C, &w("__wt_missing"));
    c.memory.write::<u32>(len, 99);
    set_errno0(c);
    let r = _wgetenv_s(c, len, buf, 8, g);
    let e = errno(c);
    lines.push(format!("_wgetenv_s(found)={r} len={} errno={e}", rl(c)));
    let units: String = c
        .memory
        .read_wstr(buf)
        .into_vec()
        .iter()
        .map(|u| format!("{u:04x} "))
        .collect();
    lines.push(format!("_wgetenv_s buf={units}"));
    c.memory.write::<u32>(len, 99);
    c.memory.write::<u16>(buf, u16::from(b'x'));
    set_errno0(c);
    let r = _wgetenv_s(c, len, buf, 3, g);
    let e = errno(c);
    lines.push(format!(
        "_wgetenv_s(small)={r} len={} buf[0]={:04x} errno={e}",
        rl(c),
        c.memory.read::<u16>(buf)
    ));
    c.memory.write::<u32>(len, 99);
    set_errno0(c);
    let r = _wgetenv_s(c, len, 0, 0, g);
    let e = errno(c);
    lines.push(format!("_wgetenv_s(NULL,0)={r} len={} errno={e}", rl(c)));
    c.memory.write::<u32>(len, 99);
    set_errno0(c);
    let r = _wgetenv_s(c, len, 0, 5, g);
    let e = errno(c);
    lines.push(format!("_wgetenv_s(NULL,5)={r} len={} errno={e}", rl(c)));
    c.memory.write::<u32>(len, 1);
    c.memory.write::<u16>(buf, u16::from(b'x'));
    set_errno0(c);
    let r = _wgetenv_s(c, len, buf, 8, missing);
    let e = errno(c);
    lines.push(format!(
        "_wgetenv_s(missing)={r} len={} buf[0]={:04x} errno={e}",
        rl(c),
        c.memory.read::<u16>(buf)
    ));
    for l in lines {
        t.p(l);
    }
}

/// msvcrt.dll: Microsoft's 6.00 where msvcr71 agrees, else Wine's (see `RT`).
#[test]
fn environment_as_msvcrt() {
    in_own_process(concat!(module_path!(), "::environment_as_msvcrt"), || {
        run(0, &RT)
    });
}

/// msvcr71: Microsoft's 7.10 (see `RT71`).
#[test]
fn environment_as_msvcr71() {
    in_own_process(concat!(module_path!(), "::environment_as_msvcr71"), || {
        run(71, &RT71)
    });
}

/// The exports each runtime has: the probe's "export" lines.
#[test]
fn environment_exports() {
    for (ver, probe) in [(0, WINE), (71, MS71)] {
        for line in probe.lines().filter_map(|l| l.strip_prefix("export ")) {
            let Some((name, has)) = line.split_once(": ") else {
                continue;
            };
            assert_eq!(
                exported_in(name, ver),
                has == "yes",
                "{name} in runtime {ver}"
            );
        }
    }
}
