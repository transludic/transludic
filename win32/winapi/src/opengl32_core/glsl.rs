//! GLSL for desktop OpenGL (1.10 to 4.60, core or compatibility) translated to GLSL ES 3.00, the
//! shading language of WebGL2 and of the GLES 3.0 context used natively.
//!
//! Desktop GLSL is looser than ES in ways real shaders rely on, so this is a small compiler front
//! end rather than text substitution: a preprocessor, a parser for the language, and a type pass
//! that finds and fixes what ES rejects, then the program printed again. What it does:
//! - `#version 300 es` and highp precision for everything (desktop ignores precision; mediump in a
//!   fragment shader is real fp16 on mobile GPUs). The source's own precision statements and
//!   qualifiers are dropped.
//! - Implicit conversions (int -> uint, int/uint -> float, also for vectors) made explicit:
//!   literals retyped (`0` -> `0.0`, `0x1` -> `0x1u`), other expressions wrapped (`vec2(v)`).
//!   Found by typing every expression: operators, assignments, initializers, returns, ternaries,
//!   arguments of user functions (overloads) and of the built-in functions.
//! - Global initializers that aren't constant expressions become assignments at the start of
//!   main(), in order.
//! - Qualifiers in the order ES wants (`out flat uint` -> `flat out uint`); `flat` added to integer
//!   varyings, which ES requires on both sides.
//! - `layout(binding=)` on samplers and uniform blocks and `layout(location=)` on uniforms removed
//!   and reported (the caller applies them after linking); blocks made std140; varyings with
//!   `layout(location=N)` renamed `tvloc_N` (ES matches varyings by name only).
//! - Scalar swizzles (`f.xx`), initializer lists, `f` suffixes, legacy `attribute`/`varying`/
//!   `texture2D`/`gl_FragColor`.
//! Uniform names are never changed: programs look them up by name. Features ES 3.00 lacks are
//! reported as errors, in the info log's usual form (`ERROR: 0:<line>: <message>`).

use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Vertex,
    Fragment,
}

/// A uniform of the default block, as glGetUniformLocation/glGetActiveUniform know it: struct
/// members flattened ("s.m", "a[1].m"), an array as one entry.
#[derive(Clone, Debug)]
pub struct Uniform {
    pub name: String,
    /// The GL type enum (GL_FLOAT_VEC4, GL_SAMPLER_2D...).
    pub gl_type: u32,
    pub array: Option<u32>,
    /// `layout(location=N)`, removed from the source.
    pub location: Option<u32>,
    /// `layout(binding=N)` of a sampler (the first unit of an array), removed from the source.
    pub binding: Option<u32>,
}

/// A uniform block, by its block name (what glGetUniformBlockIndex takes).
#[derive(Clone, Debug)]
pub struct Block {
    pub name: String,
    pub binding: Option<u32>,
    /// Its size with std140 layout, in bytes.
    pub size: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Translated {
    pub source: String,
    pub uniforms: Vec<Uniform>,
    pub blocks: Vec<Block>,
    /// The stage's inputs (vertex attributes; a fragment shader's varyings) and outputs (varyings;
    /// fragment outputs), by their names in the original source, with their locations (a fragment
    /// output's as assigned here). An input also has the number of consecutive locations it
    /// takes (a matrix one per column, an array one per element).
    pub inputs: Vec<(String, Option<u32>, u32)>,
    #[allow(dead_code)]
    pub outputs: Vec<(String, Option<u32>)>,
    pub warnings: String,
}

/// Translate one shader. `frag_data_locations` are glBindFragDataLocation's bindings (fragment
/// outputs without a location of their own get them). Err is an info log.
pub fn translate(
    source: &str,
    stage: Stage,
    frag_data_locations: &[(String, u32)],
) -> Result<Translated, String> {
    let mut diag = Diag::default();
    let (version, tokens) = preprocess(source, &mut diag);
    if !diag.errors.is_empty() {
        return Err(diag.errors.join("\n"));
    }
    let mut p = Parser {
        toks: tokens,
        pos: 0,
        structs: Vec::new(),
        stage,
    };
    let mut tops = match p.unit() {
        Ok(t) => t,
        Err(e) => return Err(e),
    };
    let mut ck = Checker::new(stage, version, &mut diag);
    ck.unit(&mut tops, frag_data_locations);
    let out = Translated {
        source: String::new(),
        uniforms: std::mem::take(&mut ck.uniforms),
        blocks: std::mem::take(&mut ck.blocks),
        inputs: std::mem::take(&mut ck.inputs),
        outputs: std::mem::take(&mut ck.outputs),
        warnings: String::new(),
    };
    let moved = std::mem::take(&mut ck.moved);
    let frag_color = ck.frag_color_used;
    drop(ck);
    if !diag.errors.is_empty() {
        return Err(diag.errors.join("\n"));
    }
    let source = print_unit(&tops, &moved, frag_color, stage);
    Ok(Translated {
        source,
        warnings: diag.warnings.join("\n"),
        ..out
    })
}

#[derive(Default)]
struct Diag {
    errors: Vec<String>,
    warnings: Vec<String>,
}

impl Diag {
    fn error(&mut self, line: u32, msg: impl std::fmt::Display) {
        self.errors.push(format!("ERROR: 0:{line}: {msg}"));
    }
    fn warn(&mut self, line: u32, msg: impl std::fmt::Display) {
        self.warnings.push(format!("WARNING: 0:{line}: {msg}"));
    }
}

fn err<T>(line: u32, msg: impl std::fmt::Display) -> Result<T, String> {
    Err(format!("ERROR: 0:{line}: {msg}"))
}

// ---- Tokens and the preprocessor.

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Id(String),
    /// An integer literal: its text, its value (32 bits, signed unless unsigned) and whether
    /// it is unsigned.
    Int(String, i64, bool),
    Float(String),
    P(&'static str),
}

#[derive(Clone, Debug)]
struct Token {
    t: Tok,
    line: u32,
}

const PUNCT: &[&str] = &[
    "<<=", ">>=", "++", "--", "<=", ">=", "==", "!=", "&&", "||", "^^", "+=", "-=", "*=", "/=",
    "%=", "&=", "|=", "^=", "<<", ">>", "+", "-", "*", "/", "%", "<", ">", "=", "!", "~", "&", "|",
    "^", "?", ":", ";", ",", ".", "(", ")", "[", "]", "{", "}", "#",
];

fn lex(s: &str, line: u32, out: &mut Vec<Token>) -> Result<(), String> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let st = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Token {
                t: Tok::Id(s[st..i].to_string()),
                line,
            });
            continue;
        }
        if c.is_ascii_digit() || (c == b'.' && i + 1 < b.len() && b[i + 1].is_ascii_digit()) {
            let st = i;
            if c == b'0' && i + 1 < b.len() && (b[i + 1] == b'x' || b[i + 1] == b'X') {
                i += 2;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let digits = &s[st + 2..i];
                let unsigned = i < b.len() && (b[i] == b'u' || b[i] == b'U');
                if unsigned {
                    i += 1;
                }
                let v = u64::from_str_radix(digits, 16)
                    .ok()
                    .filter(|&v| v <= u32::MAX as u64);
                let Some(v) = v else {
                    return err(line, format!("integer constant '{}' too large", &s[st..i]));
                };
                let val = if unsigned {
                    v as i64
                } else {
                    v as u32 as i32 as i64
                };
                out.push(Token {
                    t: Tok::Int(s[st..i].to_string(), val, unsigned),
                    line,
                });
                continue;
            }
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let mut float = false;
            if i < b.len() && b[i] == b'.' {
                float = true;
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                let mut j = i + 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                if j < b.len() && b[j].is_ascii_digit() {
                    float = true;
                    i = j;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let text = &s[st..i];
            if i + 1 < b.len()
                && (b[i] == b'l' || b[i] == b'L')
                && (b[i + 1] == b'f' || b[i + 1] == b'F')
            {
                return err(
                    line,
                    "double-precision constants (lf) are not supported by GLSL ES",
                );
            }
            if i < b.len() && (b[i] == b'f' || b[i] == b'F') {
                i += 1;
                float = true;
            }
            if float {
                out.push(Token {
                    t: Tok::Float(text.to_string()),
                    line,
                });
                continue;
            }
            let unsigned = i < b.len() && (b[i] == b'u' || b[i] == b'U');
            if unsigned {
                i += 1;
            }
            let v = if text.len() > 1 && text.starts_with('0') {
                u64::from_str_radix(&text[1..], 8).ok()
            } else {
                text.parse::<u64>().ok()
            };
            let Some(v) = v.filter(|&v| v <= u32::MAX as u64) else {
                return err(line, format!("integer constant '{text}' too large"));
            };
            if !unsigned && v > i32::MAX as u64 + 1 && !(text.len() > 1 && text.starts_with('0')) {
                return err(line, format!("integer constant '{text}' too large for int"));
            }
            let val = if unsigned {
                v as i64
            } else {
                v as u32 as i32 as i64
            };
            out.push(Token {
                t: Tok::Int(s[st..i].to_string(), val, unsigned),
                line,
            });
            continue;
        }
        let Some(p) = PUNCT.iter().find(|p| s[i..].starts_with(**p)) else {
            return err(line, format!("unexpected character '{}'", c as char));
        };
        i += p.len();
        out.push(Token { t: Tok::P(p), line });
    }
    Ok(())
}

/// Comments removed (newlines kept, so lines keep their numbers) and continuation lines joined.
fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let b: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] == '/' && i + 1 < b.len() && b[i + 1] == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if b[i] == '/' && i + 1 < b.len() && b[i + 1] == '*' {
            i += 2;
            out.push(' ');
            while i < b.len() && !(b[i] == '*' && i + 1 < b.len() && b[i + 1] == '/') {
                if b[i] == '\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i += 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

struct Pp {
    macros: HashMap<String, Vec<Tok>>,
}

impl Pp {
    fn expand(&self, toks: &[Token], hide: &mut Vec<String>, out: &mut Vec<Token>) {
        for t in toks {
            if let Tok::Id(n) = &t.t {
                if !hide.contains(n) {
                    if let Some(body) = self.macros.get(n) {
                        let body: Vec<Token> = body
                            .iter()
                            .map(|b| Token {
                                t: b.clone(),
                                line: t.line,
                            })
                            .collect();
                        hide.push(n.clone());
                        self.expand(&body, hide, out);
                        hide.pop();
                        continue;
                    }
                }
            }
            out.push(t.clone());
        }
    }

    /// A `#if` expression: `defined`, macros, integers and C's operators; other names are 0.
    fn eval(&self, toks: &[Token], line: u32) -> Result<bool, String> {
        let mut pre = Vec::new();
        let mut i = 0;
        while i < toks.len() {
            if toks[i].t == Tok::Id("defined".into()) {
                let (name, skip) =
                    match (toks.get(i + 1).map(|t| &t.t), toks.get(i + 2).map(|t| &t.t)) {
                        (Some(Tok::P("(")), Some(Tok::Id(n))) => (n.clone(), 4),
                        (Some(Tok::Id(n)), _) => (n.clone(), 2),
                        _ => return err(line, "bad 'defined'"),
                    };
                let v = self.macros.contains_key(&name) as i64;
                pre.push(Token {
                    t: Tok::Int(v.to_string(), v, false),
                    line,
                });
                i += skip;
                continue;
            }
            pre.push(toks[i].clone());
            i += 1;
        }
        let mut ex = Vec::new();
        self.expand(&pre, &mut Vec::new(), &mut ex);
        let mut pos = 0;
        let v = pp_expr(&ex, &mut pos, 0, line)?;
        Ok(v != 0)
    }
}

fn pp_prec(op: &str) -> Option<u8> {
    Some(match op {
        "||" => 1,
        "&&" => 2,
        "|" => 3,
        "^" => 4,
        "&" => 5,
        "==" | "!=" => 6,
        "<" | ">" | "<=" | ">=" => 7,
        "<<" | ">>" => 8,
        "+" | "-" => 9,
        "*" | "/" | "%" => 10,
        _ => return None,
    })
}

fn pp_expr(t: &[Token], pos: &mut usize, min: u8, line: u32) -> Result<i64, String> {
    let mut lhs = match t.get(*pos).map(|t| &t.t) {
        Some(Tok::Int(_, v, _)) => {
            *pos += 1;
            *v
        }
        Some(Tok::Id(_)) => {
            *pos += 1;
            0
        }
        Some(Tok::P("(")) => {
            *pos += 1;
            let v = pp_expr(t, pos, 0, line)?;
            if t.get(*pos).map(|t| &t.t) != Some(&Tok::P(")")) {
                return err(line, "missing ')' in #if");
            }
            *pos += 1;
            v
        }
        Some(Tok::P(op @ ("!" | "-" | "+" | "~"))) => {
            let op = *op;
            *pos += 1;
            let v = pp_expr(t, pos, 11, line)?;
            match op {
                "!" => (v == 0) as i64,
                "-" => -v,
                "~" => !v,
                _ => v,
            }
        }
        _ => return err(line, "bad #if expression"),
    };
    while let Some(Tok::P(op)) = t.get(*pos).map(|t| &t.t) {
        let Some(p) = pp_prec(op) else { break };
        if p <= min {
            break;
        }
        let op = *op;
        *pos += 1;
        let r = pp_expr(t, pos, p, line)?;
        lhs = match op {
            "||" => (lhs != 0 || r != 0) as i64,
            "&&" => (lhs != 0 && r != 0) as i64,
            "|" => lhs | r,
            "^" => lhs ^ r,
            "&" => lhs & r,
            "==" => (lhs == r) as i64,
            "!=" => (lhs != r) as i64,
            "<" => (lhs < r) as i64,
            ">" => (lhs > r) as i64,
            "<=" => (lhs <= r) as i64,
            ">=" => (lhs >= r) as i64,
            "<<" => lhs << (r & 63),
            ">>" => lhs >> (r & 63),
            "+" => lhs + r,
            "-" => lhs - r,
            "*" => lhs * r,
            "/" | "%" if r == 0 => return err(line, "division by zero in #if"),
            "/" => lhs / r,
            _ => lhs % r,
        };
    }
    Ok(lhs)
}

/// The source's version (110 if none) and its tokens after preprocessing.
fn preprocess(src: &str, diag: &mut Diag) -> (u32, Vec<Token>) {
    let text = strip_comments(src);
    let mut pp = Pp {
        macros: HashMap::new(),
    };
    pp.macros.insert(
        "GL_core_profile".into(),
        vec![Tok::Int("1".into(), 1, false)],
    );
    let mut version = 110;
    let mut seen_code = false;
    // (active, a branch was taken, the enclosing section is active)
    let mut stack: Vec<(bool, bool, bool)> = Vec::new();
    let mut tokens = Vec::new();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let line_no = i as u32 + 1;
        let mut line = lines[i].trim_end_matches('\r').to_string();
        while line.ends_with('\\') && i + 1 < lines.len() {
            line.pop();
            i += 1;
            line.push_str(lines[i].trim_end_matches('\r'));
        }
        i += 1;
        let active = stack.last().map_or(true, |s| s.0);
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('#') {
            let mut dt = Vec::new();
            if let Err(e) = lex(rest, line_no, &mut dt) {
                if active {
                    diag.errors.push(e);
                }
                continue;
            }
            let Some(Tok::Id(d)) = dt.first().map(|t| t.t.clone()) else {
                continue; // a null directive
            };
            let args = &dt[1..];
            let name_arg = || match args.first().map(|t| &t.t) {
                Some(Tok::Id(n)) => Some(n.clone()),
                _ => None,
            };
            match d.as_str() {
                "ifdef" | "ifndef" => {
                    let def = name_arg().is_some_and(|n| pp.macros.contains_key(&n));
                    let c = if d == "ifdef" { def } else { !def };
                    stack.push((active && c, c, active));
                }
                "if" => {
                    let c = if active {
                        match pp.eval(args, line_no) {
                            Ok(c) => c,
                            Err(e) => {
                                diag.errors.push(e);
                                false
                            }
                        }
                    } else {
                        false
                    };
                    stack.push((active && c, c, active));
                }
                "elif" => {
                    let Some(top) = stack.last().copied() else {
                        diag.error(line_no, "#elif without #if");
                        continue;
                    };
                    let c = !top.1 && top.2 && pp.eval(args, line_no).unwrap_or(false);
                    *stack.last_mut().unwrap() = (c, top.1 || c, top.2);
                }
                "else" => {
                    let Some(top) = stack.last().copied() else {
                        diag.error(line_no, "#else without #if");
                        continue;
                    };
                    *stack.last_mut().unwrap() = (top.2 && !top.1, true, top.2);
                }
                "endif" => {
                    if stack.pop().is_none() {
                        diag.error(line_no, "#endif without #if");
                    }
                }
                _ if !active => {}
                "version" => {
                    if seen_code {
                        diag.error(line_no, "#version must come first");
                    }
                    if let Some(Tok::Int(_, v, _)) = args.first().map(|t| &t.t) {
                        version = *v as u32;
                    }
                    if let Some(Tok::Id(p)) = args.get(1).map(|t| &t.t) {
                        if p == "es" && version >= 300 {
                            // Already ES: translated all the same (it is a subset).
                        }
                    }
                    pp.macros.insert(
                        "__VERSION__".into(),
                        vec![Tok::Int(version.to_string(), version as i64, false)],
                    );
                }
                "extension" => {
                    let name = name_arg().unwrap_or_default();
                    let behavior = match args.get(2).map(|t| &t.t) {
                        Some(Tok::Id(b)) => b.clone(),
                        _ => String::new(),
                    };
                    if name != "all" {
                        diag.warn(line_no, format!("#extension {name} : {behavior} ignored"));
                    }
                }
                "define" => {
                    let Some(name) = name_arg() else {
                        diag.error(line_no, "#define without a name");
                        continue;
                    };
                    // A function-like macro has '(' right after its name.
                    let after = rest.trim_start()["define".len()..].trim_start();
                    if after[name.len()..].starts_with('(') {
                        diag.error(
                            line_no,
                            format!("function-like macro {name} is not supported"),
                        );
                        continue;
                    }
                    pp.macros
                        .insert(name, args[1..].iter().map(|t| t.t.clone()).collect());
                }
                "undef" => {
                    if let Some(n) = name_arg() {
                        pp.macros.remove(&n);
                    }
                }
                "error" => diag.error(line_no, format!("#error{}", &rest.trim_start()[5..])),
                "pragma" | "line" => {}
                _ => diag.error(line_no, format!("unknown directive #{d}")),
            }
            continue;
        }
        if !active || trimmed.is_empty() {
            continue;
        }
        seen_code = true;
        let mut lt = Vec::new();
        if let Err(e) = lex(&line, line_no, &mut lt) {
            diag.errors.push(e);
            continue;
        }
        pp.expand(&lt, &mut Vec::new(), &mut tokens);
    }
    if !stack.is_empty() {
        diag.error(lines.len() as u32, "missing #endif");
    }
    (version, tokens)
}

// ---- Syntax.

#[derive(Clone, Debug)]
enum Expr {
    Ident(String, u32),
    Int {
        text: String,
        val: i64,
        unsigned: bool,
    },
    Float(String),
    Bool(bool),
    Unary(&'static str, Box<Expr>),
    Postfix(Box<Expr>, &'static str),
    Binary(Box<Expr>, &'static str, Box<Expr>),
    Assign(Box<Expr>, &'static str, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    /// A function call or a constructor (`array`: `T[n](...)`, Some(None) for `T[](...)`).
    Call {
        name: String,
        array: Option<Option<Box<Expr>>>,
        args: Vec<Expr>,
        line: u32,
    },
    Index(Box<Expr>, Box<Expr>),
    Field(Box<Expr>, String, u32),
    /// `.length()`
    Length(Box<Expr>),
    Comma(Box<Expr>, Box<Expr>),
    /// `{a, b}` (an initializer; replaced by a constructor when typed)
    List(Vec<Expr>, u32),
}

#[derive(Clone, Debug, Default)]
struct Qual {
    layout: Vec<(String, Option<i64>)>,
    invariant: bool,
    interp: Option<&'static str>,
    centroid: bool,
    storage: Option<&'static str>,
}

impl Qual {
    fn get(&self, key: &str) -> Option<Option<i64>> {
        self.layout.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
    }
}

#[derive(Clone, Debug)]
struct TypeSpec {
    name: String,
    dims: Vec<Option<Expr>>,
    line: u32,
}

#[derive(Clone, Debug)]
struct Var {
    name: String,
    dims: Vec<Option<Expr>>,
    init: Option<Expr>,
    line: u32,
}

#[derive(Clone, Debug)]
struct Decl {
    qual: Qual,
    ty: TypeSpec,
    vars: Vec<Var>,
    line: u32,
}

#[derive(Clone, Debug)]
struct Param {
    dir: Option<&'static str>,
    konst: bool,
    ty: TypeSpec,
    name: Option<String>,
    dims: Vec<Option<Expr>>,
}

#[derive(Clone, Debug)]
struct Func {
    ret: TypeSpec,
    name: String,
    params: Vec<Param>,
    body: Option<Vec<Stmt>>,
    line: u32,
}

#[derive(Clone, Debug)]
struct IBlock {
    qual: Qual,
    name: String,
    members: Vec<Decl>,
    inst: Option<Var>,
    line: u32,
}

#[derive(Clone, Debug)]
enum Top {
    Decl(Decl),
    Struct(String, Vec<Decl>, u32),
    Block(IBlock),
    Func(Func),
    /// `invariant a, b;`
    Invariant(Vec<String>),
    /// Removed (a redeclaration ES doesn't need, a layout-only declaration).
    Skip,
}

#[derive(Clone, Debug)]
enum Stmt {
    Decl(Decl),
    Expr(Expr),
    Block(Vec<Stmt>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    For(Box<Stmt>, Option<Expr>, Option<Expr>, Box<Stmt>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    Switch(Expr, Vec<Stmt>),
    Case(Expr),
    Default,
    Break,
    Continue,
    Return(Option<Expr>, u32),
    Discard,
    Empty,
}

const BASIC_TYPES: &[&str] = &[
    "void", "bool", "int", "uint", "float", "vec2", "vec3", "vec4", "bvec2", "bvec3", "bvec4",
    "ivec2", "ivec3", "ivec4", "uvec2", "uvec3", "uvec4", "mat2", "mat3", "mat4", "mat2x2",
    "mat2x3", "mat2x4", "mat3x2", "mat3x3", "mat3x4", "mat4x2", "mat4x3", "mat4x4",
];

/// The sampler types GLSL ES 3.00 has.
const SAMPLERS: &[(&str, u32)] = &[
    ("sampler2D", 0x8b5e),
    ("sampler3D", 0x8b5f),
    ("samplerCube", 0x8b60),
    ("sampler2DShadow", 0x8b62),
    ("sampler2DArray", 0x8dc1),
    ("sampler2DArrayShadow", 0x8dc4),
    ("samplerCubeShadow", 0x8dc5),
    ("isampler2D", 0x8dca),
    ("isampler3D", 0x8dcb),
    ("isamplerCube", 0x8dcc),
    ("isampler2DArray", 0x8dcf),
    ("usampler2D", 0x8dd2),
    ("usampler3D", 0x8dd3),
    ("usamplerCube", 0x8dd4),
    ("usampler2DArray", 0x8dd7),
];

/// Types desktop GLSL has and ES 3.00 doesn't (image types are matched by prefix).
fn unsupported_type(name: &str) -> bool {
    matches!(
        name,
        "double"
            | "dvec2"
            | "dvec3"
            | "dvec4"
            | "dmat2"
            | "dmat3"
            | "dmat4"
            | "dmat2x2"
            | "dmat2x3"
            | "dmat2x4"
            | "dmat3x2"
            | "dmat3x3"
            | "dmat3x4"
            | "dmat4x2"
            | "dmat4x3"
            | "dmat4x4"
            | "atomic_uint"
    ) || ["image", "iimage", "uimage"].iter().any(|p| {
        name.strip_prefix(p).is_some_and(|r| {
            matches!(
                r,
                "1D" | "2D"
                    | "3D"
                    | "Cube"
                    | "2DRect"
                    | "Buffer"
                    | "1DArray"
                    | "2DArray"
                    | "CubeArray"
                    | "2DMS"
                    | "2DMSArray"
            )
        })
    }) || (name.contains("sampler")
        && ["", "i", "u"].iter().any(|p| {
            name.strip_prefix(p).is_some_and(|r| {
                r.starts_with("sampler1D")
                    || r.starts_with("samplerBuffer")
                    || r.starts_with("sampler2DMS")
                    || r.starts_with("samplerCubeArray")
                    || r.starts_with("sampler2DRect")
            })
        }))
}

fn is_builtin_type(name: &str) -> bool {
    BASIC_TYPES.contains(&name) || SAMPLERS.iter().any(|s| s.0 == name) || unsupported_type(name)
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    structs: Vec<String>,
    stage: Stage,
}

type R<T> = Result<T, String>;

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.t)
    }
    fn peek_at(&self, k: usize) -> Option<&Tok> {
        self.toks.get(self.pos + k).map(|t| &t.t)
    }
    fn line(&self) -> u32 {
        self.toks
            .get(self.pos)
            .or(self.toks.last())
            .map_or(1, |t| t.line)
    }
    fn is_p(&self, p: &str) -> bool {
        matches!(self.peek(), Some(Tok::P(q)) if *q == p)
    }
    fn is_id(&self, s: &str) -> bool {
        matches!(self.peek(), Some(Tok::Id(q)) if q == s)
    }
    fn eat_p(&mut self, p: &str) -> bool {
        if self.is_p(p) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, p: &str) -> R<()> {
        if self.eat_p(p) {
            Ok(())
        } else {
            err(
                self.line(),
                format!("expected '{p}', found {}", self.found()),
            )
        }
    }
    fn found(&self) -> String {
        match self.peek() {
            None => "end of shader".into(),
            Some(Tok::Id(s)) => format!("'{s}'"),
            Some(Tok::Int(s, ..)) | Some(Tok::Float(s)) => format!("'{s}'"),
            Some(Tok::P(p)) => format!("'{p}'"),
        }
    }
    fn ident(&mut self) -> R<String> {
        match self.peek() {
            Some(Tok::Id(s)) => {
                let s = s.clone();
                self.pos += 1;
                Ok(s)
            }
            _ => err(
                self.line(),
                format!("expected a name, found {}", self.found()),
            ),
        }
    }
    fn is_type(&self, name: &str) -> bool {
        is_builtin_type(name) || self.structs.iter().any(|s| s == name)
    }

    fn unit(&mut self) -> R<Vec<Top>> {
        let mut tops = Vec::new();
        while self.peek().is_some() {
            if self.eat_p(";") {
                continue;
            }
            if self.is_id("precision") {
                self.skip_statement();
                continue;
            }
            self.top(&mut tops)?;
        }
        Ok(tops)
    }

    fn skip_statement(&mut self) {
        while let Some(t) = self.peek() {
            let end = *t == Tok::P(";");
            self.pos += 1;
            if end {
                break;
            }
        }
    }

    /// Qualifiers, in any order (desktop GLSL 4.20 allows that).
    fn qualifiers(&mut self) -> R<Qual> {
        let mut q = Qual::default();
        loop {
            let line = self.line();
            let Some(Tok::Id(w)) = self.peek().cloned() else {
                break;
            };
            match w.as_str() {
                "layout" => {
                    self.pos += 1;
                    self.expect("(")?;
                    loop {
                        let k = self.ident()?;
                        let v = if self.eat_p("=") {
                            match self.peek().cloned() {
                                Some(Tok::Int(_, v, _)) => {
                                    self.pos += 1;
                                    Some(v)
                                }
                                _ => {
                                    return err(
                                        line,
                                        format!("layout({k}=) needs an integer constant"),
                                    );
                                }
                            }
                        } else {
                            None
                        };
                        q.layout.push((k, v));
                        if !self.eat_p(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                }
                "invariant" => {
                    self.pos += 1;
                    q.invariant = true;
                }
                "flat" | "smooth" | "noperspective" => {
                    self.pos += 1;
                    q.interp = Some(match w.as_str() {
                        "flat" => "flat",
                        "smooth" => "smooth",
                        _ => "noperspective",
                    });
                }
                "centroid" => {
                    self.pos += 1;
                    q.centroid = true;
                }
                "const" | "in" | "out" | "inout" | "uniform" | "buffer" | "shared" => {
                    self.pos += 1;
                    q.storage = Some(match w.as_str() {
                        "const" => "const",
                        "in" => "in",
                        "out" => "out",
                        "inout" => "inout",
                        "uniform" => "uniform",
                        "buffer" => "buffer",
                        _ => "shared",
                    });
                }
                "attribute" => {
                    self.pos += 1;
                    q.storage = Some("in");
                }
                "varying" => {
                    self.pos += 1;
                    q.storage = Some(if self.stage == Stage::Vertex {
                        "out"
                    } else {
                        "in"
                    });
                }
                "highp" | "mediump" | "lowp" | "precise" => self.pos += 1,
                "coherent" | "volatile" | "restrict" | "readonly" | "writeonly" => {
                    return err(
                        line,
                        format!(
                            "'{w}' (images and storage buffers) is not supported by GLSL ES 3.00"
                        ),
                    );
                }
                "subroutine" => return err(line, "subroutines are not supported by GLSL ES"),
                "patch" | "sample" => {
                    return err(
                        line,
                        format!("the '{w}' qualifier is not supported by GLSL ES 3.00"),
                    );
                }
                _ => break,
            }
        }
        Ok(q)
    }

    fn dims(&mut self) -> R<Vec<Option<Expr>>> {
        let mut dims = Vec::new();
        while self.eat_p("[") {
            if self.eat_p("]") {
                dims.push(None);
            } else {
                dims.push(Some(self.cond()?));
                self.expect("]")?;
            }
        }
        Ok(dims)
    }

    fn type_spec(&mut self) -> R<TypeSpec> {
        let line = self.line();
        let name = self.ident()?;
        if !self.is_type(&name) {
            return err(line, format!("'{name}' is not a type"));
        }
        let dims = self.dims()?;
        Ok(TypeSpec { name, dims, line })
    }

    fn struct_body(&mut self) -> R<Vec<Decl>> {
        self.expect("{")?;
        let mut members = Vec::new();
        while !self.eat_p("}") {
            let line = self.line();
            let qual = self.qualifiers()?;
            let ty = self.type_spec()?;
            let vars = self.vars(false)?;
            self.expect(";")?;
            members.push(Decl {
                qual,
                ty,
                vars,
                line,
            });
        }
        Ok(members)
    }

    fn vars(&mut self, inits: bool) -> R<Vec<Var>> {
        let mut vars = Vec::new();
        loop {
            let line = self.line();
            let name = self.ident()?;
            let dims = self.dims()?;
            let init = if inits && self.eat_p("=") {
                Some(self.initializer()?)
            } else {
                None
            };
            vars.push(Var {
                name,
                dims,
                init,
                line,
            });
            if !self.eat_p(",") {
                break;
            }
        }
        Ok(vars)
    }

    fn initializer(&mut self) -> R<Expr> {
        let line = self.line();
        if self.eat_p("{") {
            let mut items = Vec::new();
            while !self.eat_p("}") {
                items.push(self.initializer()?);
                if !self.eat_p(",") {
                    self.expect("}")?;
                    break;
                }
            }
            return Ok(Expr::List(items, line));
        }
        self.assign()
    }

    fn top(&mut self, tops: &mut Vec<Top>) -> R<()> {
        let line = self.line();
        let qual = self.qualifiers()?;
        if self.eat_p(";") {
            // `layout(...) in;` and the like.
            tops.push(Top::Skip);
            return Ok(());
        }
        if self.is_id("struct") {
            self.pos += 1;
            let name = self.ident()?;
            let members = self.struct_body()?;
            self.structs.push(name.clone());
            tops.push(Top::Struct(name.clone(), members, line));
            if self.eat_p(";") {
                return Ok(());
            }
            let vars = self.vars(true)?;
            self.expect(";")?;
            tops.push(Top::Decl(Decl {
                qual,
                ty: TypeSpec {
                    name,
                    dims: Vec::new(),
                    line,
                },
                vars,
                line,
            }));
            return Ok(());
        }
        if let (Some(Tok::Id(name)), Some(Tok::P("{"))) = (self.peek().cloned(), self.peek_at(1)) {
            if qual.storage.is_some() && !self.is_type(&name) {
                self.pos += 1;
                let members = self.struct_body()?;
                let inst = if let Some(Tok::Id(_)) = self.peek() {
                    let l = self.line();
                    let n = self.ident()?;
                    let dims = self.dims()?;
                    Some(Var {
                        name: n,
                        dims,
                        init: None,
                        line: l,
                    })
                } else {
                    None
                };
                self.expect(";")?;
                tops.push(Top::Block(IBlock {
                    qual,
                    name,
                    members,
                    inst,
                    line,
                }));
                return Ok(());
            }
        }
        if let Some(Tok::Id(name)) = self.peek().cloned() {
            if !self.is_type(&name) && (qual.invariant || qual.storage.is_some()) {
                // `invariant gl_Position;` or a redeclared built-in (`in vec4 gl_FragCoord` has a
                // type, so only the first form reaches here).
                let mut names = Vec::new();
                loop {
                    names.push(self.ident()?);
                    if !self.eat_p(",") {
                        break;
                    }
                }
                self.expect(";")?;
                tops.push(Top::Invariant(names));
                return Ok(());
            }
        }
        let ty = self.type_spec()?;
        if let (Some(Tok::Id(_)), Some(Tok::P("("))) = (self.peek(), self.peek_at(1)) {
            let name = self.ident()?;
            self.expect("(")?;
            let mut params = Vec::new();
            if !(self.is_id("void") && self.peek_at(1) == Some(&Tok::P(")"))) {
                while !self.is_p(")") {
                    let pq = self.qualifiers()?;
                    let pty = self.type_spec()?;
                    let (pname, pdims) = if let Some(Tok::Id(_)) = self.peek() {
                        let n = self.ident()?;
                        (Some(n), self.dims()?)
                    } else {
                        (None, Vec::new())
                    };
                    params.push(Param {
                        dir: match pq.storage {
                            Some("out") => Some("out"),
                            Some("inout") => Some("inout"),
                            Some("in") => Some("in"),
                            _ => None,
                        },
                        konst: pq.storage == Some("const"),
                        ty: pty,
                        name: pname,
                        dims: pdims,
                    });
                    if !self.eat_p(",") {
                        break;
                    }
                }
            } else {
                self.pos += 1;
            }
            self.expect(")")?;
            let body = if self.eat_p(";") {
                None
            } else {
                Some(self.block()?)
            };
            tops.push(Top::Func(Func {
                ret: ty,
                name,
                params,
                body,
                line,
            }));
            return Ok(());
        }
        let vars = self.vars(true)?;
        self.expect(";")?;
        tops.push(Top::Decl(Decl {
            qual,
            ty,
            vars,
            line,
        }));
        Ok(())
    }

    fn block(&mut self) -> R<Vec<Stmt>> {
        self.expect("{")?;
        let mut stmts = Vec::new();
        while !self.eat_p("}") {
            if self.peek().is_none() {
                return err(self.line(), "missing '}'");
            }
            stmts.push(self.stmt()?);
        }
        Ok(stmts)
    }

    fn starts_decl(&self) -> bool {
        match self.peek() {
            Some(Tok::Id(w)) => {
                if matches!(
                    w.as_str(),
                    "const"
                        | "highp"
                        | "mediump"
                        | "lowp"
                        | "precise"
                        | "flat"
                        | "smooth"
                        | "struct"
                ) {
                    return true;
                }
                if !self.is_type(w) {
                    return false;
                }
                match self.peek_at(1) {
                    Some(Tok::Id(_)) => true,
                    Some(Tok::P("[")) => {
                        // `T[n] name` vs `T[n](...)`: find the matching ']'.
                        let mut k = 1;
                        let mut depth = 0;
                        while let Some(t) = self.peek_at(k) {
                            match t {
                                Tok::P("[") => depth += 1,
                                Tok::P("]") => {
                                    depth -= 1;
                                    if depth == 0 {
                                        return matches!(self.peek_at(k + 1), Some(Tok::Id(_)));
                                    }
                                }
                                _ => {}
                            }
                            k += 1;
                        }
                        false
                    }
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn decl_stmt(&mut self) -> R<Decl> {
        let line = self.line();
        let qual = self.qualifiers()?;
        if self.is_id("struct") {
            return err(
                line,
                "struct definitions inside functions are not supported",
            );
        }
        let ty = self.type_spec()?;
        let vars = self.vars(true)?;
        self.expect(";")?;
        Ok(Decl {
            qual,
            ty,
            vars,
            line,
        })
    }

    fn stmt(&mut self) -> R<Stmt> {
        let line = self.line();
        if self.is_p("{") {
            return Ok(Stmt::Block(self.block()?));
        }
        if self.eat_p(";") {
            return Ok(Stmt::Empty);
        }
        if let Some(Tok::Id(w)) = self.peek().cloned() {
            match w.as_str() {
                "precision" => {
                    self.skip_statement();
                    return Ok(Stmt::Empty);
                }
                "if" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    let t = self.stmt()?;
                    let e = if self.is_id("else") {
                        self.pos += 1;
                        Some(Box::new(self.stmt()?))
                    } else {
                        None
                    };
                    return Ok(Stmt::If(c, Box::new(t), e));
                }
                "for" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let init = if self.eat_p(";") {
                        Stmt::Empty
                    } else if self.starts_decl() {
                        Stmt::Decl(self.decl_stmt()?)
                    } else {
                        let e = self.expr()?;
                        self.expect(";")?;
                        Stmt::Expr(e)
                    };
                    let c = if self.is_p(";") {
                        None
                    } else {
                        Some(self.expr()?)
                    };
                    self.expect(";")?;
                    let inc = if self.is_p(")") {
                        None
                    } else {
                        Some(self.expr()?)
                    };
                    self.expect(")")?;
                    let body = self.stmt()?;
                    return Ok(Stmt::For(Box::new(init), c, inc, Box::new(body)));
                }
                "while" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    return Ok(Stmt::While(c, Box::new(self.stmt()?)));
                }
                "do" => {
                    self.pos += 1;
                    let body = self.stmt()?;
                    if !self.is_id("while") {
                        return err(self.line(), "expected 'while'");
                    }
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    self.expect(";")?;
                    return Ok(Stmt::DoWhile(Box::new(body), c));
                }
                "switch" => {
                    self.pos += 1;
                    self.expect("(")?;
                    let c = self.expr()?;
                    self.expect(")")?;
                    return Ok(Stmt::Switch(c, self.block()?));
                }
                "case" => {
                    self.pos += 1;
                    let c = self.cond()?;
                    self.expect(":")?;
                    return Ok(Stmt::Case(c));
                }
                "default" => {
                    self.pos += 1;
                    self.expect(":")?;
                    return Ok(Stmt::Default);
                }
                "break" | "continue" | "discard" => {
                    self.pos += 1;
                    self.expect(";")?;
                    return Ok(match w.as_str() {
                        "break" => Stmt::Break,
                        "continue" => Stmt::Continue,
                        _ => Stmt::Discard,
                    });
                }
                "return" => {
                    self.pos += 1;
                    let e = if self.is_p(";") {
                        None
                    } else {
                        Some(self.expr()?)
                    };
                    self.expect(";")?;
                    return Ok(Stmt::Return(e, line));
                }
                _ => {}
            }
        }
        if self.starts_decl() {
            return Ok(Stmt::Decl(self.decl_stmt()?));
        }
        let e = self.expr()?;
        self.expect(";")?;
        Ok(Stmt::Expr(e))
    }

    fn expr(&mut self) -> R<Expr> {
        let mut e = self.assign()?;
        while self.eat_p(",") {
            let r = self.assign()?;
            e = Expr::Comma(Box::new(e), Box::new(r));
        }
        Ok(e)
    }

    fn assign(&mut self) -> R<Expr> {
        let lhs = self.cond()?;
        if let Some(Tok::P(op)) = self.peek() {
            let op = *op;
            if matches!(
                op,
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "<<=" | ">>=" | "&=" | "|=" | "^="
            ) {
                self.pos += 1;
                let rhs = self.assign()?;
                return Ok(Expr::Assign(Box::new(lhs), op, Box::new(rhs)));
            }
        }
        Ok(lhs)
    }

    fn cond(&mut self) -> R<Expr> {
        let c = self.binary(0)?;
        if self.eat_p("?") {
            let a = self.expr()?;
            self.expect(":")?;
            let b = self.assign()?;
            return Ok(Expr::Ternary(Box::new(c), Box::new(a), Box::new(b)));
        }
        Ok(c)
    }

    fn binary(&mut self, min: u8) -> R<Expr> {
        let mut lhs = self.unary()?;
        loop {
            let Some(Tok::P(op)) = self.peek() else { break };
            let op = *op;
            let p = match op {
                "||" => 1,
                "^^" => 2,
                "&&" => 3,
                "|" => 4,
                "^" => 5,
                "&" => 6,
                "==" | "!=" => 7,
                "<" | ">" | "<=" | ">=" => 8,
                "<<" | ">>" => 9,
                "+" | "-" => 10,
                "*" | "/" | "%" => 11,
                _ => break,
            };
            if p <= min {
                break;
            }
            self.pos += 1;
            let rhs = self.binary(p)?;
            lhs = Expr::Binary(Box::new(lhs), op, Box::new(rhs));
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> R<Expr> {
        if let Some(Tok::P(op)) = self.peek() {
            let op = *op;
            if matches!(op, "-" | "+" | "!" | "~" | "++" | "--") {
                self.pos += 1;
                let e = self.unary()?;
                return Ok(Expr::Unary(op, Box::new(e)));
            }
        }
        self.postfix()
    }

    fn postfix(&mut self) -> R<Expr> {
        let mut e = self.primary()?;
        loop {
            let line = self.line();
            if self.eat_p("[") {
                let i = self.expr()?;
                self.expect("]")?;
                e = Expr::Index(Box::new(e), Box::new(i));
            } else if self.eat_p(".") {
                let f = self.ident()?;
                if f == "length" && self.is_p("(") {
                    self.expect("(")?;
                    self.expect(")")?;
                    e = Expr::Length(Box::new(e));
                } else {
                    e = Expr::Field(Box::new(e), f, line);
                }
            } else if self.eat_p("++") {
                e = Expr::Postfix(Box::new(e), "++");
            } else if self.eat_p("--") {
                e = Expr::Postfix(Box::new(e), "--");
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn args(&mut self) -> R<Vec<Expr>> {
        self.expect("(")?;
        let mut args = Vec::new();
        if self.is_id("void") && self.peek_at(1) == Some(&Tok::P(")")) {
            self.pos += 1;
        }
        while !self.eat_p(")") {
            args.push(self.assign()?);
            if !self.eat_p(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(args)
    }

    fn primary(&mut self) -> R<Expr> {
        let line = self.line();
        match self.peek().cloned() {
            Some(Tok::Int(text, val, unsigned)) => {
                self.pos += 1;
                Ok(Expr::Int {
                    text,
                    val,
                    unsigned,
                })
            }
            Some(Tok::Float(t)) => {
                self.pos += 1;
                Ok(Expr::Float(t))
            }
            Some(Tok::P("(")) => {
                self.pos += 1;
                let e = self.expr()?;
                self.expect(")")?;
                Ok(e)
            }
            Some(Tok::Id(name)) => {
                self.pos += 1;
                if name == "true" || name == "false" {
                    return Ok(Expr::Bool(name == "true"));
                }
                if self.is_type(&name) {
                    let array = if self.eat_p("[") {
                        if self.eat_p("]") {
                            Some(None)
                        } else {
                            let n = self.cond()?;
                            self.expect("]")?;
                            Some(Some(Box::new(n)))
                        }
                    } else {
                        None
                    };
                    let args = self.args()?;
                    return Ok(Expr::Call {
                        name,
                        array,
                        args,
                        line,
                    });
                }
                if self.is_p("(") {
                    let args = self.args()?;
                    return Ok(Expr::Call {
                        name,
                        array: None,
                        args,
                        line,
                    });
                }
                Ok(Expr::Ident(name, line))
            }
            _ => err(line, format!("syntax error near {}", self.found())),
        }
    }
}

// ---- Types.

#[derive(Clone, Debug, PartialEq)]
enum Base {
    Void,
    Bool,
    Int,
    Uint,
    Float,
    Sampler(String),
    Struct(String),
    /// Not known (an error already reported, or a function this doesn't know): no conversions.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
struct Ty {
    base: Base,
    /// Components (vectors), or rows (matrices).
    n: u8,
    /// Columns of a matrix, 0 otherwise.
    m: u8,
    /// Array size (Some(0): unsized).
    arr: Option<u32>,
}

impl Ty {
    fn s(base: Base) -> Ty {
        Ty {
            base,
            n: 1,
            m: 0,
            arr: None,
        }
    }
    fn v(base: Base, n: u8) -> Ty {
        Ty {
            base,
            n,
            m: 0,
            arr: None,
        }
    }
    fn unknown() -> Ty {
        Ty::s(Base::Unknown)
    }
    fn numeric(&self) -> bool {
        matches!(self.base, Base::Int | Base::Uint | Base::Float)
    }
    fn scalar(&self) -> bool {
        self.n == 1 && self.m == 0 && self.arr.is_none()
    }
    fn elem(&self) -> Ty {
        Ty {
            arr: None,
            ..self.clone()
        }
    }
}

fn rank(b: &Base) -> u8 {
    match b {
        Base::Int => 0,
        Base::Uint => 1,
        Base::Float => 2,
        _ => 3,
    }
}

fn parse_type(name: &str) -> Option<Ty> {
    use Base::*;
    let t = match name {
        "void" => Ty::s(Void),
        "bool" => Ty::s(Bool),
        "int" => Ty::s(Int),
        "uint" => Ty::s(Uint),
        "float" => Ty::s(Float),
        _ => {
            if let Some(s) = SAMPLERS.iter().find(|s| s.0 == name) {
                return Some(Ty::s(Sampler(s.0.to_string())));
            }
            if let Some(r) = name.strip_prefix("mat") {
                let b = r.as_bytes();
                let (m, n) = match b {
                    [c] => (c - b'0', c - b'0'),
                    [c, b'x', r] => (c - b'0', r - b'0'),
                    _ => return None,
                };
                if !(2..=4).contains(&m) || !(2..=4).contains(&n) {
                    return None;
                }
                return Some(Ty {
                    base: Float,
                    n,
                    m,
                    arr: None,
                });
            }
            let (base, r) = if let Some(r) = name.strip_prefix("vec") {
                (Float, r)
            } else if let Some(r) = name.strip_prefix("ivec") {
                (Int, r)
            } else if let Some(r) = name.strip_prefix("uvec") {
                (Uint, r)
            } else if let Some(r) = name.strip_prefix("bvec") {
                (Bool, r)
            } else {
                return None;
            };
            let n: u8 = r.parse().ok().filter(|n| (2..=4).contains(n))?;
            Ty::v(base, n)
        }
    };
    Some(t)
}

fn type_name(t: &Ty) -> String {
    if t.m > 0 {
        return if t.m == t.n {
            format!("mat{}", t.n)
        } else {
            format!("mat{}x{}", t.m, t.n)
        };
    }
    let (s, v) = match &t.base {
        Base::Float => ("float", "vec"),
        Base::Int => ("int", "ivec"),
        Base::Uint => ("uint", "uvec"),
        Base::Bool => ("bool", "bvec"),
        Base::Void => return "void".into(),
        Base::Sampler(s) | Base::Struct(s) => return s.clone(),
        Base::Unknown => return "float".into(),
    };
    if t.n == 1 {
        s.into()
    } else {
        format!("{v}{}", t.n)
    }
}

fn gl_type(t: &Ty) -> u32 {
    if let Base::Sampler(s) = &t.base {
        return SAMPLERS.iter().find(|x| x.0 == s).map_or(0, |x| x.1);
    }
    if t.m > 0 {
        return match (t.m, t.n) {
            (2, 2) => 0x8b5a,
            (3, 3) => 0x8b5b,
            (4, 4) => 0x8b5c,
            (2, 3) => 0x8b65,
            (2, 4) => 0x8b66,
            (3, 2) => 0x8b67,
            (3, 4) => 0x8b68,
            (4, 2) => 0x8b69,
            _ => 0x8b6a,
        };
    }
    let n = t.n as u32;
    match t.base {
        Base::Float => [0x1406, 0x8b50, 0x8b51, 0x8b52][(n - 1) as usize],
        Base::Int => [0x1404, 0x8b53, 0x8b54, 0x8b55][(n - 1) as usize],
        Base::Uint => [0x1405, 0x8dc6, 0x8dc7, 0x8dc8][(n - 1) as usize],
        Base::Bool => [0x8b56, 0x8b57, 0x8b58, 0x8b59][(n - 1) as usize],
        _ => 0,
    }
}

/// Whether desktop GLSL converts `from` to `to` implicitly.
fn converts(from: &Ty, to: &Ty) -> bool {
    from.n == to.n
        && from.m == to.m
        && from.arr == to.arr
        && (from.base == to.base
            || (from.base == Base::Int && to.base == Base::Uint)
            || (matches!(from.base, Base::Int | Base::Uint) && to.base == Base::Float))
}

/// Make the implicit conversion of `e` (of type `from`) to `to`'s base explicit.
fn coerce(e: &mut Expr, from: &Ty, to: &Base) {
    if from.base == *to
        || from.arr.is_some()
        || !matches!(from.base, Base::Int | Base::Uint)
        || !matches!(to, Base::Uint | Base::Float)
        || (from.base == Base::Uint && *to != Base::Float)
    {
        return;
    }
    match e {
        Expr::Int {
            text,
            val,
            unsigned,
        } => {
            match to {
                Base::Float => *e = Expr::Float(format!("{val}.0")),
                _ => {
                    if !*unsigned {
                        text.push('u');
                        *unsigned = true;
                    }
                }
            }
            return;
        }
        Expr::Unary("-" | "+", inner) if matches!(**inner, Expr::Int { .. }) => {
            coerce(inner, from, to);
            return;
        }
        _ => {}
    }
    let name = type_name(&Ty {
        base: to.clone(),
        ..from.clone()
    });
    let inner = std::mem::replace(e, Expr::Bool(false));
    *e = Expr::Call {
        name,
        array: None,
        args: vec![inner],
        line: 0,
    };
}

/// Bring two operands to one base type (int < uint < float); returns it.
fn unify(a: &mut Expr, ta: &Ty, b: &mut Expr, tb: &Ty) -> Base {
    if !ta.numeric() || !tb.numeric() || ta.base == tb.base {
        return ta.base.clone();
    }
    if rank(&ta.base) < rank(&tb.base) {
        coerce(a, ta, &tb.base);
        tb.base.clone()
    } else {
        coerce(b, tb, &ta.base);
        ta.base.clone()
    }
}

/// std140 (base alignment, size) of a type.
fn std140(t: &Ty, structs: &HashMap<String, Vec<(String, Ty)>>, row_major: bool) -> (u32, u32) {
    let elem = |t: &Ty| -> (u32, u32) {
        if t.m > 0 {
            let (cols, rows) = if row_major { (t.n, t.m) } else { (t.m, t.n) };
            let _ = rows;
            return (16, 16 * cols as u32);
        }
        match &t.base {
            Base::Struct(s) => {
                let mut off = 0u32;
                let mut align = 16u32;
                for (_, mt) in structs.get(s).map_or(&[][..], |v| &v[..]) {
                    let (a, sz) = std140(mt, structs, row_major);
                    align = align.max(a);
                    off = off.div_ceil(a) * a + sz;
                }
                (align, off.div_ceil(align) * align)
            }
            _ => match t.n {
                1 => (4, 4),
                2 => (8, 8),
                3 => (16, 12),
                _ => (16, 16),
            },
        }
    };
    let (a, s) = elem(&t.elem());
    match t.arr {
        Some(n) => {
            let a = a.div_ceil(16) * 16;
            (a, s.div_ceil(a) * a * n.max(1))
        }
        None => (a, s),
    }
}

// ---- The type pass.

#[derive(Clone)]
struct Sym {
    ty: Ty,
    /// The name printed (a varying with a location, a local named like a function, a name ES
    /// reserves).
    print: String,
    konst: bool,
    ival: Option<i64>,
}

#[derive(Clone)]
struct Sig {
    params: Vec<Ty>,
    ret: Ty,
}

/// Names GLSL ES 3.00 reserves that desktop GLSL lets shaders use.
const ES_RESERVED: &[&str] = &[
    "superp",
    "attribute",
    "varying",
    "input",
    "output",
    "fixed",
    "half",
    "hvec2",
    "hvec3",
    "hvec4",
    "fvec2",
    "fvec3",
    "fvec4",
    "sampler3DRect",
    "resource",
    "partition",
    "active",
    "common",
    "union",
    "enum",
    "typedef",
    "template",
    "this",
    "goto",
    "inline",
    "noinline",
    "public",
    "static",
    "extern",
    "external",
    "interface",
    "long",
    "short",
    "unsigned",
    "sizeof",
    "cast",
    "namespace",
    "using",
    "filter",
    "asm",
    "class",
    "volatile",
];

/// Built-in functions ES 3.00 lacks.
const UNSUPPORTED_FUNCS: &[&str] = &[
    "textureGather",
    "textureGatherOffset",
    "textureGatherOffsets",
    "textureQueryLevels",
    "textureQueryLod",
    "textureSamples",
    "bitfieldExtract",
    "bitfieldInsert",
    "bitfieldReverse",
    "bitCount",
    "findLSB",
    "findMSB",
    "uaddCarry",
    "usubBorrow",
    "umulExtended",
    "imulExtended",
    "frexp",
    "ldexp",
    "packUnorm4x8",
    "packSnorm4x8",
    "unpackUnorm4x8",
    "unpackSnorm4x8",
    "packDouble2x32",
    "unpackDouble2x32",
    "fma",
    "interpolateAtCentroid",
    "interpolateAtSample",
    "interpolateAtOffset",
    "EmitVertex",
    "EndPrimitive",
    "EmitStreamVertex",
    "EndStreamPrimitive",
    "barrier",
    "memoryBarrier",
    "memoryBarrierShared",
    "memoryBarrierBuffer",
    "memoryBarrierImage",
    "groupMemoryBarrier",
    "atomicAdd",
    "atomicMin",
    "atomicMax",
    "atomicAnd",
    "atomicOr",
    "atomicXor",
    "atomicExchange",
    "atomicCompSwap",
    "atomicCounter",
    "atomicCounterIncrement",
    "atomicCounterDecrement",
    "imageLoad",
    "imageStore",
    "imageSize",
    "imageAtomicAdd",
    "dFdxFine",
    "dFdyFine",
    "dFdxCoarse",
    "dFdyCoarse",
    "fwidthFine",
    "fwidthCoarse",
    "anyInvocationARB",
    "allInvocationsARB",
];

/// Built-in variables ES 3.00 lacks.
const UNSUPPORTED_VARS: &[&str] = &[
    "gl_ClipDistance",
    "gl_CullDistance",
    "gl_PrimitiveID",
    "gl_Layer",
    "gl_ViewportIndex",
    "gl_SampleID",
    "gl_SamplePosition",
    "gl_SampleMask",
    "gl_SampleMaskIn",
    "gl_DrawID",
    "gl_BaseVertex",
    "gl_BaseInstance",
    "gl_VertexIndex",
    "gl_InstanceIndex",
    "gl_HelperInvocation",
    "gl_FragData",
    "gl_ClipVertex",
    "gl_NumSamples",
    "gl_InvocationID",
    "gl_PatchVerticesIn",
    "gl_ModelViewMatrix",
    "gl_ProjectionMatrix",
    "gl_ModelViewProjectionMatrix",
    "gl_Vertex",
    "gl_MultiTexCoord0",
    "gl_TexCoord",
    "gl_Color",
    "gl_Normal",
    "gl_FrontColor",
    "gl_NormalMatrix",
];

const FLOAT_FUNCS: &[&str] = &[
    "radians",
    "degrees",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "sinh",
    "cosh",
    "tanh",
    "asinh",
    "acosh",
    "atanh",
    "pow",
    "exp",
    "log",
    "exp2",
    "log2",
    "sqrt",
    "inversesqrt",
    "floor",
    "trunc",
    "round",
    "roundEven",
    "ceil",
    "fract",
    "mod",
    "smoothstep",
    "step",
    "fwidth",
    "dFdx",
    "dFdy",
    "normalize",
    "faceforward",
    "reflect",
    "refract",
];

struct Checker<'a> {
    stage: Stage,
    legacy: bool,
    d: &'a mut Diag,
    scopes: Vec<HashMap<String, Sym>>,
    funcs: HashMap<String, Vec<Sig>>,
    structs: HashMap<String, Vec<(String, Ty)>>,
    ret: Ty,
    uniforms: Vec<Uniform>,
    blocks: Vec<Block>,
    inputs: Vec<(String, Option<u32>, u32)>,
    outputs: Vec<(String, Option<u32>)>,
    /// Global initializers moved into main: (variable, value).
    moved: Vec<(String, Expr)>,
    frag_color_used: bool,
}

impl<'a> Checker<'a> {
    fn new(stage: Stage, version: u32, d: &'a mut Diag) -> Self {
        let mut g = HashMap::new();
        let mut add = |n: &str, t: Ty| {
            g.insert(
                n.to_string(),
                Sym {
                    ty: t,
                    print: n.to_string(),
                    konst: false,
                    ival: None,
                },
            );
        };
        match stage {
            Stage::Vertex => {
                add("gl_Position", Ty::v(Base::Float, 4));
                add("gl_PointSize", Ty::s(Base::Float));
                add("gl_VertexID", Ty::s(Base::Int));
                add("gl_InstanceID", Ty::s(Base::Int));
            }
            Stage::Fragment => {
                add("gl_FragCoord", Ty::v(Base::Float, 4));
                add("gl_FrontFacing", Ty::s(Base::Bool));
                add("gl_PointCoord", Ty::v(Base::Float, 2));
                add("gl_FragDepth", Ty::s(Base::Float));
            }
        }
        for (n, v) in [
            ("gl_MaxVertexAttribs", 16),
            ("gl_MaxVertexUniformVectors", 256),
            ("gl_MaxVertexOutputVectors", 16),
            ("gl_MaxFragmentInputVectors", 15),
            ("gl_MaxVertexTextureImageUnits", 16),
            ("gl_MaxCombinedTextureImageUnits", 32),
            ("gl_MaxTextureImageUnits", 16),
            ("gl_MaxFragmentUniformVectors", 224),
            ("gl_MaxDrawBuffers", 4),
            ("gl_MinProgramTexelOffset", -8),
            ("gl_MaxProgramTexelOffset", 7),
        ] {
            g.insert(
                n.to_string(),
                Sym {
                    ty: Ty::s(Base::Int),
                    print: n.to_string(),
                    konst: true,
                    ival: Some(v),
                },
            );
        }
        Checker {
            stage,
            legacy: version < 130,
            d,
            scopes: vec![g],
            funcs: HashMap::new(),
            structs: HashMap::new(),
            ret: Ty::s(Base::Void),
            uniforms: Vec::new(),
            blocks: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            moved: Vec::new(),
            frag_color_used: false,
        }
    }

    fn lookup(&self, name: &str) -> Option<&Sym> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    fn declare(&mut self, name: &str, sym: Sym) {
        self.scopes
            .last_mut()
            .unwrap()
            .insert(name.to_string(), sym);
    }

    /// The name a new variable is printed with.
    fn print_name(&self, name: &str, global: bool) -> String {
        if ES_RESERVED.contains(&name)
            || name.contains("__")
            || name.starts_with("webgl_")
            || name.starts_with("_webgl_")
            || (!global && self.funcs.contains_key(name))
        {
            format!("tv_{}", name.replace("__", "_u_"))
        } else {
            name.to_string()
        }
    }

    fn eval_int(&self, e: &Expr) -> Option<i64> {
        match e {
            Expr::Int { val, .. } => Some(*val),
            Expr::Ident(n, _) => self.lookup(n).and_then(|s| s.ival),
            Expr::Unary("-", x) => self.eval_int(x).map(|v| -v),
            Expr::Unary("+", x) => self.eval_int(x),
            Expr::Binary(a, op, b) => {
                let (a, b) = (self.eval_int(a)?, self.eval_int(b)?);
                Some(match *op {
                    "+" => a + b,
                    "-" => a - b,
                    "*" => a * b,
                    "/" if b != 0 => a / b,
                    "%" if b != 0 => a % b,
                    "<<" => a << (b & 31),
                    ">>" => a >> (b & 31),
                    "&" => a & b,
                    "|" => a | b,
                    "^" => a ^ b,
                    _ => return None,
                })
            }
            Expr::Call { name, args, .. }
                if (name == "int" || name == "uint") && args.len() == 1 =>
            {
                self.eval_int(&args[0])
            }
            _ => None,
        }
    }

    /// Whether an expression is constant (GLSL ES's rules: literals, constants, constructors
    /// and built-in functions of them).
    fn is_const(&self, e: &Expr) -> bool {
        match e {
            Expr::Int { .. } | Expr::Float(_) | Expr::Bool(_) => true,
            Expr::Ident(n, _) => self.lookup(n).is_some_and(|s| s.konst),
            Expr::Unary(op, x) => !matches!(*op, "++" | "--") && self.is_const(x),
            Expr::Binary(a, _, b) => self.is_const(a) && self.is_const(b),
            Expr::Ternary(c, a, b) => self.is_const(c) && self.is_const(a) && self.is_const(b),
            Expr::Call { name, args, .. } => {
                !self.funcs.contains_key(name)
                    && !name.starts_with("texture")
                    && !name.starts_with("texel")
                    && !matches!(name.as_str(), "dFdx" | "dFdy" | "fwidth")
                    && args.iter().all(|a| self.is_const(a))
            }
            Expr::Index(a, i) => self.is_const(a) && self.is_const(i),
            Expr::Field(a, ..) => self.is_const(a),
            Expr::Length(_) => true,
            _ => false,
        }
    }

    fn dim(&mut self, d: &Option<Expr>, line: u32) -> u32 {
        match d {
            None => 0,
            Some(e) => match self.eval_int(e) {
                Some(n) if n > 0 => n as u32,
                _ => {
                    self.d
                        .error(line, "array size must be a positive constant integer");
                    1
                }
            },
        }
    }

    /// The type of a type name with its array dimensions and a declarator's.
    fn resolve(&mut self, ts: &TypeSpec, var_dims: &[Option<Expr>]) -> Ty {
        let mut t = if unsupported_type(&ts.name) {
            self.d.error(
                ts.line,
                format!("type '{}' is not supported by GLSL ES 3.00", ts.name),
            );
            return Ty::unknown();
        } else if let Some(t) = parse_type(&ts.name) {
            t
        } else if self.structs.contains_key(&ts.name) {
            Ty::s(Base::Struct(ts.name.clone()))
        } else {
            self.d.error(ts.line, format!("unknown type '{}'", ts.name));
            return Ty::unknown();
        };
        let dims: Vec<&Option<Expr>> = ts.dims.iter().chain(var_dims.iter()).collect();
        if dims.len() > 1 {
            self.d.error(
                ts.line,
                "arrays of arrays are not supported by GLSL ES 3.00",
            );
        }
        if let Some(d) = dims.first() {
            t.arr = Some(self.dim(d, ts.line));
        }
        t
    }

    fn unit(&mut self, tops: &mut [Top], frag_data_locations: &[(String, u32)]) {
        if self.stage == Stage::Fragment {
            self.assign_output_locations(tops, frag_data_locations);
        }
        for top in tops.iter_mut() {
            match top {
                Top::Decl(d) => self.global_decl(d),
                Top::Struct(name, members, line) => {
                    let mut ms = Vec::new();
                    for m in members.iter() {
                        if !m.qual.layout.is_empty() || m.qual.storage.is_some() {
                            self.d
                                .error(*line, "qualifiers on struct members are not allowed");
                        }
                        for v in &m.vars {
                            let t = self.resolve(&m.ty, &v.dims);
                            if matches!(t.base, Base::Sampler(_)) {
                                // ES allows samplers in structs (uniforms only); fine.
                            }
                            ms.push((v.name.clone(), t));
                        }
                    }
                    if self.structs.insert(name.clone(), ms).is_some() {
                        self.d.error(*line, format!("struct '{name}' redefined"));
                    }
                }
                Top::Block(b) => {
                    if self.block(b) {
                        *top = Top::Skip;
                    }
                }
                Top::Func(f) => self.func(f),
                Top::Invariant(names) => {
                    for n in names.iter_mut() {
                        if let Some(s) = self.lookup(n) {
                            *n = s.print.clone();
                        }
                    }
                }
                Top::Skip => {}
            }
        }
        // Global declarations that only redeclare built-ins are dropped.
        for top in tops.iter_mut() {
            if let Top::Decl(d) = top {
                if d.vars.is_empty() {
                    *top = Top::Skip;
                }
            }
        }
    }

    /// Fragment outputs: glBindFragDataLocation's locations for those without one; with more than
    /// one output, the rest in order (ES requires a location on each).
    fn assign_output_locations(&mut self, tops: &mut [Top], binds: &[(String, u32)]) {
        let mut outs: Vec<(usize, usize)> = Vec::new();
        let mut used: Vec<i64> = Vec::new();
        for (i, top) in tops.iter_mut().enumerate() {
            if let Top::Decl(d) = top {
                if d.qual.storage == Some("out") {
                    if let Some(Some(l)) = d.qual.get("location") {
                        used.push(l);
                    } else {
                        for (k, v) in d.vars.iter().enumerate() {
                            if let Some((_, l)) = binds.iter().find(|(n, _)| *n == v.name) {
                                used.push(*l as i64);
                                let _ = k;
                            }
                        }
                        outs.push((i, d.vars.len()));
                    }
                }
            }
        }
        let total: usize = outs.iter().map(|o| o.1).sum::<usize>() + used.len();
        for (i, _) in outs {
            let Top::Decl(d) = &mut tops[i] else { continue };
            // One location per declaration: split declarations of several outputs.
            let bound = d
                .vars
                .first()
                .and_then(|v| binds.iter().find(|(n, _)| *n == v.name))
                .map(|b| b.1 as i64);
            let loc = match bound {
                Some(l) => Some(l),
                None if total > 1 => {
                    let mut l = 0;
                    while used.contains(&l) {
                        l += 1;
                    }
                    used.push(l);
                    Some(l)
                }
                None => None,
            };
            if let Some(l) = loc {
                if d.vars.len() > 1 {
                    self.d
                        .error(d.line, "declare each fragment output separately");
                }
                d.qual.layout.push(("location".into(), Some(l)));
            }
        }
    }

    fn global_decl(&mut self, d: &mut Decl) {
        let line = d.line;
        let storage = d.qual.storage;
        match storage {
            Some("buffer") => {
                self.d
                    .error(line, "storage buffers are not supported by GLSL ES 3.00");
                return;
            }
            Some("shared") => {
                self.d.error(
                    line,
                    "'shared' (compute shaders) is not supported by GLSL ES 3.00",
                );
                return;
            }
            Some("inout") => {
                self.d.error(line, "'inout' is not allowed on a global");
                return;
            }
            _ => {}
        }
        if d.qual.interp == Some("noperspective") {
            self.d.warn(
                line,
                "noperspective is not in GLSL ES: interpolated with perspective",
            );
            d.qual.interp = None;
        }
        for (k, _) in &d.qual.layout {
            if !matches!(k.as_str(), "location" | "binding") {
                self.d.error(
                    line,
                    format!("layout({k}) is not supported here by GLSL ES 3.00"),
                );
            }
        }
        // A redeclared built-in (`in vec4 gl_FragCoord;`): dropped.
        if d.vars.iter().any(|v| v.name.starts_with("gl_")) {
            if d.qual
                .layout
                .iter()
                .any(|(k, _)| k.starts_with("origin") || k.starts_with("pixel"))
            {
                self.d.error(
                    line,
                    "gl_FragCoord layout qualifiers are not supported by GLSL ES",
                );
            }
            d.vars.retain(|v| !v.name.starts_with("gl_"));
            if d.vars.is_empty() {
                return;
            }
        }
        let location = d.qual.get("location").flatten();
        let binding = d.qual.get("binding").flatten();
        let varying = matches!(
            (self.stage, storage),
            (Stage::Vertex, Some("out")) | (Stage::Fragment, Some("in"))
        );
        match storage {
            Some("uniform") => d.qual.layout.clear(),
            Some("in") | Some("out") => {
                if binding.is_some() {
                    self.d.error(line, "layout(binding) on an input or output");
                }
                if varying {
                    d.qual.layout.clear();
                }
            }
            _ => {
                if !d.qual.layout.is_empty() {
                    self.d.error(line, "layout qualifier on a plain global");
                    d.qual.layout.clear();
                }
            }
        }
        let mut loc = location;
        for v in d.vars.iter_mut() {
            let ty = self.resolve(&d.ty, &v.dims);
            let mut print = self.print_name(&v.name, true);
            if varying {
                if let Some(l) = loc {
                    print = format!("tvloc_{l}");
                    loc = Some(l + ty.arr.unwrap_or(1).max(1) as i64);
                }
                if matches!(ty.base, Base::Int | Base::Uint) && d.qual.interp != Some("flat") {
                    d.qual.interp = Some("flat");
                }
            }
            // Locations taken: one per matrix column and array element.
            let slots = (ty.m.max(1) as u32) * ty.arr.unwrap_or(1).max(1);
            match (self.stage, storage) {
                (_, Some("in")) => {
                    self.inputs
                        .push((v.name.clone(), location.map(|l| l as u32), slots))
                }
                (_, Some("out")) => {
                    let l = if self.stage == Stage::Fragment {
                        d.qual.get("location").flatten()
                    } else {
                        location
                    };
                    self.outputs.push((v.name.clone(), l.map(|l| l as u32)));
                }
                _ => {}
            }
            if storage == Some("uniform") {
                if v.init.is_some() {
                    self.d.warn(
                        v.line,
                        format!(
                            "uniform '{}': initializer dropped (GLSL ES has none)",
                            v.name
                        ),
                    );
                    v.init = None;
                }
                if print != v.name {
                    self.d.warn(
                        v.line,
                        format!("uniform '{}' is a reserved name in GLSL ES", v.name),
                    );
                    print = v.name.clone();
                }
                self.report_uniform(&v.name, &ty, location, binding);
            }
            let konst = storage == Some("const");
            let mut ival = None;
            if let Some(init) = &mut v.init {
                let it = self.init_expr(init, &ty);
                if konst && ty.base == Base::Int && ty.scalar() {
                    ival = self.eval_int(init);
                }
                let _ = it;
            }
            let mut ty = ty;
            if ty.arr == Some(0) {
                if let Some(Expr::Call {
                    array: Some(_),
                    args,
                    ..
                }) = &v.init
                {
                    ty.arr = Some(args.len() as u32);
                }
            }
            self.declare(
                &v.name,
                Sym {
                    ty,
                    print: print.clone(),
                    konst,
                    ival,
                },
            );
            v.name = print;
            if !konst && v.init.as_ref().is_some_and(|i| !self.is_const(i)) {
                self.moved.push((v.name.clone(), v.init.take().unwrap()));
            }
        }
    }

    fn report_uniform(&mut self, name: &str, ty: &Ty, location: Option<i64>, binding: Option<i64>) {
        if let Base::Struct(s) = &ty.base {
            let members = self.structs.get(s).cloned().unwrap_or_default();
            let count = ty.arr;
            for i in 0..count.unwrap_or(1) {
                let base = match count {
                    Some(_) => format!("{name}[{i}]"),
                    None => name.to_string(),
                };
                for (m, mt) in &members {
                    self.report_uniform(&format!("{base}.{m}"), mt, None, None);
                }
            }
            if location.is_some() {
                self.d.warn(
                    0,
                    format!("layout(location) on struct uniform '{name}' ignored"),
                );
            }
            return;
        }
        self.uniforms.push(Uniform {
            name: name.to_string(),
            gl_type: gl_type(ty),
            array: ty.arr,
            location: location.map(|l| l as u32),
            binding: binding.map(|b| b as u32),
        });
    }

    /// Returns true when the block is to be dropped (gl_PerVertex).
    fn block(&mut self, b: &mut IBlock) -> bool {
        if b.name == "gl_PerVertex" {
            return true;
        }
        match b.qual.storage {
            Some("uniform") => {}
            Some("buffer") => {
                self.d
                    .error(b.line, "storage buffers are not supported by GLSL ES 3.00");
                return false;
            }
            _ => {
                self.d.error(
                    b.line,
                    format!(
                        "input/output blocks ('{}') are not supported by GLSL ES 3.00",
                        b.name
                    ),
                );
                return false;
            }
        }
        let binding = b.qual.get("binding").flatten();
        let mut row_major = false;
        let mut layout = vec![("std140".to_string(), None)];
        for (k, _) in &b.qual.layout {
            match k.as_str() {
                "binding" | "std140" | "shared" | "packed" | "column_major" => {}
                "row_major" => {
                    row_major = true;
                    layout.push(("row_major".into(), None));
                }
                "std430" => self
                    .d
                    .error(b.line, "std430 is not supported by GLSL ES 3.00"),
                _ => self
                    .d
                    .error(b.line, format!("layout({k}) on a uniform block")),
            }
        }
        b.qual.layout = layout;
        let mut members = Vec::new();
        for m in b.members.iter_mut() {
            let mut mrow = row_major;
            m.qual.layout.retain(|(k, _)| match k.as_str() {
                "row_major" => {
                    mrow = true;
                    true
                }
                "column_major" => {
                    mrow = false;
                    true
                }
                _ => {
                    self.d.error(
                        m.line,
                        format!("layout({k}) on a block member is not supported by GLSL ES 3.00"),
                    );
                    false
                }
            });
            for v in &m.vars {
                let t = self.resolve(&m.ty, &v.dims);
                members.push((v.name.clone(), t, mrow));
            }
        }
        let structs = &self.structs;
        let mut off = 0u32;
        for (_, t, rm) in &members {
            let (a, s) = std140(t, structs, *rm);
            off = off.div_ceil(a) * a + s;
        }
        self.blocks.push(Block {
            name: b.name.clone(),
            binding: binding.map(|b| b as u32),
            size: off.div_ceil(16) * 16,
        });
        let fields: Vec<(String, Ty)> = members.into_iter().map(|(n, t, _)| (n, t)).collect();
        match &mut b.inst {
            None => {
                for (n, t) in fields {
                    self.declare(
                        &n.clone(),
                        Sym {
                            ty: t,
                            print: n,
                            konst: false,
                            ival: None,
                        },
                    );
                }
            }
            Some(inst) => {
                let sname = format!("block {}", b.name);
                self.structs.insert(sname.clone(), fields);
                let mut ty = Ty::s(Base::Struct(sname));
                if let Some(d) = inst.dims.first() {
                    ty.arr = Some(self.dim(d, inst.line));
                }
                let print = self.print_name(&inst.name, true);
                self.declare(
                    &inst.name.clone(),
                    Sym {
                        ty,
                        print: print.clone(),
                        konst: false,
                        ival: None,
                    },
                );
                inst.name = print;
            }
        }
        false
    }

    /// Type an initializer for a variable of type `ty`, converting it (an initializer list
    /// becomes a constructor).
    fn init_expr(&mut self, init: &mut Expr, ty: &Ty) -> Ty {
        if let Expr::List(items, line) = init {
            let line = *line;
            let mut items = std::mem::take(items);
            let elem = ty.elem();
            let member_tys: Vec<Ty> = if ty.arr.is_some() {
                vec![elem.clone(); items.len()]
            } else if let Base::Struct(s) = &ty.base {
                self.structs
                    .get(s)
                    .map(|m| m.iter().map(|x| x.1.clone()).collect())
                    .unwrap_or_default()
            } else if ty.m > 0 {
                vec![Ty::v(Base::Float, ty.n); items.len()]
            } else {
                vec![Ty::s(ty.base.clone()); items.len()]
            };
            for (i, it) in items.iter_mut().enumerate() {
                let t = member_tys.get(i).cloned().unwrap_or_else(Ty::unknown);
                self.init_expr(it, &t);
            }
            *init = Expr::Call {
                name: type_name(&elem),
                array: ty.arr.map(|n| {
                    Some(Box::new(Expr::Int {
                        text: if n == 0 {
                            items.len().to_string()
                        } else {
                            n.to_string()
                        },
                        val: n as i64,
                        unsigned: false,
                    }))
                }),
                args: items,
                line,
            };
            return ty.clone();
        }
        let it = self.expr(init);
        if converts(&it, ty) {
            coerce(init, &it, &ty.base);
        } else if it.arr.is_some() && ty.arr == Some(0) {
            return it;
        }
        it
    }

    fn func(&mut self, f: &mut Func) {
        let ret = self.resolve(&f.ret, &[]);
        let mut params = Vec::new();
        for p in &f.params {
            params.push(self.resolve(&p.ty, &p.dims));
        }
        if f.body.is_some() && f.name == "main" && (!f.params.is_empty() || ret.base != Base::Void)
        {
            self.d.error(f.line, "main must be 'void main()'");
        }
        let sigs = self.funcs.entry(f.name.clone()).or_default();
        if !sigs.iter().any(|s| s.params == params) {
            sigs.push(Sig {
                params: params.clone(),
                ret: ret.clone(),
            });
        }
        let Some(body) = &mut f.body else { return };
        self.scopes.push(HashMap::new());
        for (p, t) in f.params.iter_mut().zip(params) {
            if let Some(n) = &mut p.name {
                let print = self.print_name(n, false);
                self.declare(
                    &n.clone(),
                    Sym {
                        ty: t,
                        print: print.clone(),
                        konst: p.konst,
                        ival: None,
                    },
                );
                *n = print;
            }
        }
        self.ret = ret;
        for s in body.iter_mut() {
            self.stmt(s);
        }
        self.scopes.pop();
    }

    fn stmt(&mut self, s: &mut Stmt) {
        match s {
            Stmt::Decl(d) => self.local_decl(d),
            Stmt::Expr(e) => {
                self.expr(e);
            }
            Stmt::Block(b) => {
                self.scopes.push(HashMap::new());
                for s in b.iter_mut() {
                    self.stmt(s);
                }
                self.scopes.pop();
            }
            Stmt::If(c, t, e) => {
                self.expr(c);
                self.scoped(t);
                if let Some(e) = e {
                    self.scoped(e);
                }
            }
            Stmt::For(init, c, inc, body) => {
                self.scopes.push(HashMap::new());
                self.stmt(init);
                if let Some(c) = c {
                    self.expr(c);
                }
                if let Some(i) = inc {
                    self.expr(i);
                }
                self.scoped(body);
                self.scopes.pop();
            }
            Stmt::While(c, b) => {
                self.expr(c);
                self.scoped(b);
            }
            Stmt::DoWhile(b, c) => {
                self.scoped(b);
                self.expr(c);
            }
            Stmt::Switch(c, body) => {
                let t = self.expr(c);
                self.scopes.push(HashMap::new());
                for s in body.iter_mut() {
                    if let Stmt::Case(e) = s {
                        let ct = self.expr(e);
                        if converts(&ct, &t) {
                            coerce(e, &ct, &t.base);
                        }
                    } else {
                        self.stmt(s);
                    }
                }
                self.scopes.pop();
            }
            Stmt::Case(e) => {
                self.expr(e);
            }
            Stmt::Return(Some(e), line) => {
                let t = self.expr(e);
                let ret = self.ret.clone();
                if ret.base == Base::Void {
                    self.d
                        .error(*line, "return with a value in a void function");
                }
                if converts(&t, &ret) {
                    coerce(e, &t, &ret.base);
                }
            }
            Stmt::Return(None, _)
            | Stmt::Default
            | Stmt::Break
            | Stmt::Continue
            | Stmt::Discard
            | Stmt::Empty => {}
        }
    }

    fn scoped(&mut self, s: &mut Stmt) {
        self.scopes.push(HashMap::new());
        self.stmt(s);
        self.scopes.pop();
    }

    fn local_decl(&mut self, d: &mut Decl) {
        if d.qual.storage.is_some_and(|s| s != "const") || !d.qual.layout.is_empty() {
            self.d
                .error(d.line, "storage qualifier on a local variable");
        }
        for v in d.vars.iter_mut() {
            let mut ty = self.resolve(&d.ty, &v.dims);
            let mut ival = None;
            let mut konst = d.qual.storage == Some("const");
            if let Some(init) = &mut v.init {
                let it = self.init_expr(init, &ty);
                if ty.arr == Some(0) {
                    ty.arr = it.arr;
                }
                if konst && !self.is_const(init) {
                    // GLSL 4.20 allows const locals with any initializer; ES doesn't.
                    konst = false;
                    d.qual.storage = None;
                }
                if konst && ty.base == Base::Int && ty.scalar() {
                    ival = self.eval_int(init);
                }
            }
            let print = self.print_name(&v.name, false);
            self.declare(
                &v.name.clone(),
                Sym {
                    ty,
                    print: print.clone(),
                    konst,
                    ival,
                },
            );
            v.name = print;
        }
    }

    fn expr(&mut self, e: &mut Expr) -> Ty {
        // Rewrites that replace the node itself.
        if let Expr::Field(x, f, line) = e {
            let line = *line;
            let t = self.expr(x);
            if t.scalar() && t.numeric() || t.base == Base::Bool && t.scalar() {
                if let Some(n) = swizzle_len(f) {
                    if f.chars().all(|c| matches!(c, 'x' | 'r' | 's')) {
                        let inner = std::mem::replace(&mut **x, Expr::Bool(false));
                        let rt = Ty::v(t.base.clone(), n as u8);
                        *e = if n == 1 {
                            inner
                        } else {
                            Expr::Call {
                                name: type_name(&rt),
                                array: None,
                                args: vec![inner],
                                line,
                            }
                        };
                        return rt;
                    }
                    self.d
                        .error(line, format!("invalid swizzle '.{f}' of a scalar"));
                    return Ty::unknown();
                }
            }
            return self.field(&t, f, line);
        }
        if let Expr::Ident(name, line) = e {
            if name == "gl_FragColor" && self.stage == Stage::Fragment {
                self.frag_color_used = true;
                *name = "tfrag_color".into();
                return Ty::v(Base::Float, 4);
            }
            if UNSUPPORTED_VARS.contains(&name.as_str()) {
                self.d
                    .error(*line, format!("'{name}' is not supported by GLSL ES 3.00"));
                return Ty::unknown();
            }
            if let Some(s) = self.lookup(name) {
                let t = s.ty.clone();
                *name = s.print.clone();
                return t;
            }
            self.d.error(*line, format!("'{name}' undeclared"));
            return Ty::unknown();
        }
        if let Expr::List(_, line) = e {
            self.d.error(*line, "initializer list in an expression");
            return Ty::unknown();
        }
        match e {
            Expr::Int { unsigned, .. } => Ty::s(if *unsigned { Base::Uint } else { Base::Int }),
            Expr::Float(_) => Ty::s(Base::Float),
            Expr::Bool(_) => Ty::s(Base::Bool),
            Expr::Unary(op, x) => {
                let t = self.expr(x);
                if *op == "!" { Ty::s(Base::Bool) } else { t }
            }
            Expr::Postfix(x, _) => self.expr(x),
            Expr::Binary(a, op, b) => {
                let op = *op;
                self.binary(a, op, b)
            }
            Expr::Assign(a, op, b) => {
                let ta = self.expr(a);
                let tb = self.expr(b);
                if !matches!(*op, "<<=" | ">>=") {
                    if converts(&tb, &ta) {
                        coerce(b, &tb, &ta.base);
                    } else if *op != "="
                        && tb.numeric()
                        && ta.numeric()
                        && rank(&tb.base) < rank(&ta.base)
                    {
                        // `v *= 2` with v a vector: the scalar converts.
                        coerce(b, &tb, &ta.base);
                    }
                }
                ta
            }
            Expr::Ternary(c, a, b) => {
                self.expr(c);
                let ta = self.expr(a);
                let tb = self.expr(b);
                let base = unify(a, &ta, b, &tb);
                Ty { base, ..ta }
            }
            Expr::Call {
                name,
                array,
                args,
                line,
            } => {
                let line = *line;
                self.call(name, array, args, line)
            }
            Expr::Index(x, i) => {
                let t = self.expr(x);
                self.expr(i);
                if t.arr.is_some() {
                    t.elem()
                } else if t.m > 0 {
                    Ty::v(Base::Float, t.n)
                } else if t.n > 1 {
                    Ty::s(t.base)
                } else {
                    Ty::unknown()
                }
            }
            Expr::Length(x) => {
                self.expr(x);
                Ty::s(Base::Int)
            }
            Expr::Comma(a, b) => {
                self.expr(a);
                self.expr(b)
            }
            Expr::Field(..) | Expr::Ident(..) | Expr::List(..) => unreachable!(),
        }
    }

    fn field(&mut self, t: &Ty, f: &str, line: u32) -> Ty {
        if t.arr.is_some() {
            self.d.error(line, format!("'.{f}' of an array"));
            return Ty::unknown();
        }
        match &t.base {
            Base::Struct(s) => match self
                .structs
                .get(s)
                .and_then(|m| m.iter().find(|x| x.0 == f))
            {
                Some((_, mt)) => mt.clone(),
                None => {
                    self.d.error(line, format!("no field '{f}'"));
                    Ty::unknown()
                }
            },
            Base::Unknown => Ty::unknown(),
            b if t.m == 0 && t.n > 1 => match swizzle_len(f) {
                Some(n) => Ty::v(b.clone(), n as u8),
                None => {
                    self.d.error(line, format!("invalid swizzle '.{f}'"));
                    Ty::unknown()
                }
            },
            _ => {
                self.d.error(line, format!("'.{f}' of a {}", type_name(t)));
                Ty::unknown()
            }
        }
    }

    fn binary(&mut self, a: &mut Expr, op: &'static str, b: &mut Expr) -> Ty {
        let ta = self.expr(a);
        let tb = self.expr(b);
        if ta.base == Base::Unknown || tb.base == Base::Unknown {
            return match op {
                "&&" | "||" | "^^" | "==" | "!=" | "<" | ">" | "<=" | ">=" => Ty::s(Base::Bool),
                _ => Ty::unknown(),
            };
        }
        match op {
            "&&" | "||" | "^^" => Ty::s(Base::Bool),
            "<<" | ">>" => ta,
            "==" | "!=" | "<" | ">" | "<=" | ">=" => {
                unify(a, &ta, b, &tb);
                Ty::s(Base::Bool)
            }
            _ => {
                let base = unify(a, &ta, b, &tb);
                let shape = if op == "*" && ta.m > 0 && tb.m > 0 {
                    Ty {
                        base: Base::Float,
                        n: ta.n,
                        m: tb.m,
                        arr: None,
                    }
                } else if op == "*" && ta.m > 0 && tb.m == 0 && tb.n > 1 {
                    Ty::v(Base::Float, ta.n)
                } else if op == "*" && ta.m == 0 && ta.n > 1 && tb.m > 0 {
                    Ty::v(Base::Float, tb.m)
                } else if ta.n > 1 || ta.m > 0 {
                    ta.clone()
                } else {
                    tb.clone()
                };
                Ty { base, ..shape }
            }
        }
    }

    fn call(
        &mut self,
        name: &mut String,
        array: &mut Option<Option<Box<Expr>>>,
        args: &mut Vec<Expr>,
        line: u32,
    ) -> Ty {
        let tys: Vec<Ty> = args.iter_mut().map(|a| self.expr(a)).collect();
        // A constructor.
        let ctor = if unsupported_type(name) {
            self.d.error(
                line,
                format!("type '{name}' is not supported by GLSL ES 3.00"),
            );
            return Ty::unknown();
        } else if let Some(t) = parse_type(name) {
            Some(t)
        } else {
            self.structs
                .contains_key(name.as_str())
                .then(|| Ty::s(Base::Struct(name.clone())))
        };
        if let Some(mut t) = ctor {
            if let Base::Struct(s) = &t.base {
                if array.is_none() {
                    let members: Vec<Ty> = self.structs[s].iter().map(|m| m.1.clone()).collect();
                    for ((a, at), mt) in args.iter_mut().zip(&tys).zip(&members) {
                        if converts(at, mt) {
                            coerce(a, at, &mt.base);
                        }
                    }
                }
            }
            if let Some(n) = array {
                let elem = t.clone();
                for (a, at) in args.iter_mut().zip(&tys) {
                    if converts(at, &elem) {
                        coerce(a, at, &elem.base);
                    }
                }
                t.arr = Some(match n {
                    Some(e) => self.eval_int(e).unwrap_or(args.len() as i64) as u32,
                    None => args.len() as u32,
                });
            }
            return t;
        }
        if let Some(sigs) = self.funcs.get(name.as_str()).cloned() {
            let exact = sigs.iter().find(|s| s.params == tys);
            let sig = exact.or_else(|| {
                sigs.iter().find(|s| {
                    s.params.len() == tys.len()
                        && s.params.iter().zip(&tys).all(|(p, a)| converts(a, p))
                })
            });
            let Some(sig) = sig else {
                self.d
                    .error(line, format!("no matching overload of '{name}'"));
                return Ty::unknown();
            };
            for ((a, at), p) in args.iter_mut().zip(&tys).zip(&sig.params) {
                coerce(a, at, &p.base);
            }
            return sig.ret.clone();
        }
        if UNSUPPORTED_FUNCS.contains(&name.as_str()) {
            self.d
                .error(line, format!("'{name}' is not supported by GLSL ES 3.00"));
            return Ty::unknown();
        }
        self.builtin(name, args, tys, line)
    }

    fn builtin(&mut self, name: &mut String, args: &mut [Expr], mut tys: Vec<Ty>, line: u32) -> Ty {
        use Base::*;
        // Legacy texture functions.
        let renamed = match name.as_str() {
            "texture2D" | "texture3D" | "textureCube" | "shadow2D" => Some("texture"),
            "texture2DLod" | "texture3DLod" | "textureCubeLod" | "shadow2DLod" => {
                Some("textureLod")
            }
            "texture2DProj" | "texture3DProj" | "shadow2DProj" => Some("textureProj"),
            "texture2DProjLod" | "texture3DProjLod" => Some("textureProjLod"),
            _ => None,
        };
        if let Some(r) = renamed {
            if !self.legacy {
                self.d
                    .warn(line, format!("'{name}' (compatibility profile) used"));
            }
            *name = r.to_string();
        }
        let to_float = |args: &mut [Expr], tys: &mut Vec<Ty>, from: usize| {
            for i in from..tys.len() {
                if matches!(tys[i].base, Int | Uint) {
                    coerce(&mut args[i], &tys[i], &Float);
                    tys[i].base = Float;
                }
            }
        };
        let widest = |tys: &[Ty]| tys.iter().map(|t| t.n).max().unwrap_or(1);
        if tys.iter().any(|t| t.base == Unknown) {
            return Ty::unknown();
        }
        let n = name.as_str();
        if n.starts_with("texture") || n.starts_with("texel") {
            let Some(Base::Sampler(s)) = tys.first().map(|t| t.base.clone()) else {
                self.d.error(line, format!("'{n}' needs a sampler"));
                return Ty::unknown();
            };
            let shadow = s.ends_with("Shadow");
            let base = if s.starts_with('u') {
                Uint
            } else if s.starts_with('i') {
                Int
            } else {
                Float
            };
            if n == "textureSize" {
                let dims = if s.contains("3D") || s.contains("Array") {
                    3
                } else {
                    2
                };
                return Ty::v(Int, dims);
            }
            if !n.starts_with("texel") {
                // Coordinates, bias, lod and gradients are float; offsets stay ivec.
                let end = if n.ends_with("Offset") {
                    tys.len() - 1
                } else {
                    tys.len()
                };
                for i in 1..end {
                    if matches!(tys[i].base, Int | Uint) {
                        coerce(&mut args[i], &tys[i], &Float);
                    }
                }
            }
            if !matches!(
                n,
                "texture"
                    | "textureLod"
                    | "textureProj"
                    | "textureProjLod"
                    | "textureGrad"
                    | "textureProjGrad"
                    | "textureOffset"
                    | "textureLodOffset"
                    | "textureProjOffset"
                    | "textureProjLodOffset"
                    | "textureGradOffset"
                    | "textureProjGradOffset"
                    | "texelFetch"
                    | "texelFetchOffset"
            ) {
                self.d
                    .error(line, format!("'{n}' is not supported by GLSL ES 3.00"));
                return Ty::unknown();
            }
            return if shadow { Ty::s(Float) } else { Ty::v(base, 4) };
        }
        if FLOAT_FUNCS.contains(&n) {
            to_float(args, &mut tys, 0);
            return Ty::v(Float, widest(&tys));
        }
        match n {
            "mix" => {
                if tys.len() == 3 && tys[2].base == Bool {
                    let (a, b) = args.split_at_mut(1);
                    let base = unify(&mut a[0], &tys[0], &mut b[0], &tys[1]);
                    Ty {
                        base,
                        ..tys[0].clone()
                    }
                } else {
                    to_float(args, &mut tys, 0);
                    Ty::v(Float, widest(&tys))
                }
            }
            "abs" | "sign" | "min" | "max" | "clamp" => {
                let top = tys.iter().map(|t| rank(&t.base)).max().unwrap_or(0);
                let base = match top {
                    0 => Int,
                    1 => Uint,
                    _ => Float,
                };
                for i in 0..tys.len() {
                    coerce(&mut args[i], &tys[i], &base);
                }
                Ty::v(base, widest(&tys))
            }
            "length" | "distance" | "dot" | "determinant" => {
                to_float(args, &mut tys, 0);
                Ty::s(Float)
            }
            "cross" => {
                to_float(args, &mut tys, 0);
                Ty::v(Float, 3)
            }
            "modf" => {
                to_float(args, &mut tys, 0);
                tys[0].clone()
            }
            "transpose" => Ty {
                n: tys[0].m,
                m: tys[0].n,
                ..tys[0].clone()
            },
            "inverse" | "matrixCompMult" => tys[0].clone(),
            "outerProduct" => {
                to_float(args, &mut tys, 0);
                Ty {
                    base: Float,
                    n: tys[0].n,
                    m: tys[1].n,
                    arr: None,
                }
            }
            "lessThan" | "lessThanEqual" | "greaterThan" | "greaterThanEqual" | "equal"
            | "notEqual" => {
                if tys.len() == 2 {
                    let (a, b) = args.split_at_mut(1);
                    unify(&mut a[0], &tys[0], &mut b[0], &tys[1]);
                }
                Ty::v(Bool, tys[0].n)
            }
            "any" | "all" => Ty::s(Bool),
            "not" => tys[0].clone(),
            "isnan" | "isinf" => Ty::v(Bool, tys[0].n),
            "floatBitsToInt" => {
                to_float(args, &mut tys, 0);
                Ty::v(Int, tys[0].n)
            }
            "floatBitsToUint" => {
                to_float(args, &mut tys, 0);
                Ty::v(Uint, tys[0].n)
            }
            "intBitsToFloat" => Ty::v(Float, tys[0].n),
            "uintBitsToFloat" => {
                coerce(&mut args[0], &tys[0], &Uint);
                Ty::v(Float, tys[0].n)
            }
            "packSnorm2x16" | "packUnorm2x16" | "packHalf2x16" => {
                to_float(args, &mut tys, 0);
                Ty::s(Uint)
            }
            "unpackSnorm2x16" | "unpackUnorm2x16" | "unpackHalf2x16" => {
                coerce(&mut args[0], &tys[0], &Uint);
                Ty::v(Float, 2)
            }
            _ => {
                self.d.error(line, format!("no function '{n}'"));
                Ty::unknown()
            }
        }
    }
}

fn swizzle_len(f: &str) -> Option<usize> {
    let sets = ["xyzw", "rgba", "stpq"];
    if f.is_empty() || f.len() > 4 {
        return None;
    }
    sets.iter()
        .any(|s| f.chars().all(|c| s.contains(c)))
        .then_some(f.len())
}

// ---- Printing.

const HEADER: &str = "#version 300 es
precision highp float;
precision highp int;
precision highp sampler2D;
precision highp sampler3D;
precision highp samplerCube;
precision highp sampler2DShadow;
precision highp samplerCubeShadow;
precision highp sampler2DArray;
precision highp sampler2DArrayShadow;
precision highp isampler2D;
precision highp isampler3D;
precision highp isamplerCube;
precision highp isampler2DArray;
precision highp usampler2D;
precision highp usampler3D;
precision highp usamplerCube;
precision highp usampler2DArray;
";

/// A vertex shader's main runs as `tv_main`, called by a main of ours that negates clip-space z
/// when FLIP_DEPTH_UNIFORM is set: glDepthRange with near > far, which WebGL refuses, is set the
/// right way round instead (as the GL 1.x path does, see opengl32's `Gl::flip_depth`).
pub const FLIP_DEPTH_UNIFORM: &str = "tv_flip_depth";

fn print_unit(tops: &[Top], moved: &[(String, Expr)], frag_color: bool, stage: Stage) -> String {
    let mut o = String::from(HEADER);
    if frag_color {
        o.push_str("out vec4 tfrag_color;\n");
    }
    for top in tops {
        match top {
            Top::Decl(d) => {
                o.push_str(&decl(d));
                o.push_str(";\n");
            }
            Top::Struct(name, members, _) => {
                o.push_str(&format!("struct {name} {{\n"));
                for m in members {
                    o.push_str(&format!("  {};\n", decl(m)));
                }
                o.push_str("};\n");
            }
            Top::Block(b) => {
                o.push_str(&format!("{}{} {{\n", qual(&b.qual), b.name));
                for m in &b.members {
                    o.push_str(&format!("  {};\n", decl(m)));
                }
                o.push('}');
                if let Some(i) = &b.inst {
                    o.push(' ');
                    o.push_str(&i.name);
                    o.push_str(&dims(&i.dims));
                }
                o.push_str(";\n");
            }
            Top::Func(f) => {
                let params: Vec<String> = f
                    .params
                    .iter()
                    .map(|p| {
                        let mut s = String::new();
                        if p.konst {
                            s.push_str("const ");
                        }
                        if let Some(d) = p.dir {
                            s.push_str(d);
                            s.push(' ');
                        }
                        s.push_str(&p.ty.name);
                        s.push_str(&dims(&p.ty.dims));
                        if let Some(n) = &p.name {
                            s.push(' ');
                            s.push_str(n);
                            s.push_str(&dims(&p.dims));
                        }
                        s
                    })
                    .collect();
                let name = if f.name == "main" && stage == Stage::Vertex {
                    "tv_main"
                } else {
                    &f.name
                };
                o.push_str(&format!(
                    "{}{} {}({})",
                    f.ret.name,
                    dims(&f.ret.dims),
                    name,
                    params.join(", ")
                ));
                match &f.body {
                    None => o.push_str(";\n"),
                    Some(body) => {
                        o.push_str(" {\n");
                        if f.name == "main" {
                            for (v, e) in moved {
                                o.push_str(&format!("  {v} = {};\n", expr(e)));
                            }
                        }
                        for s in body {
                            stmt(s, 1, &mut o);
                        }
                        o.push_str("}\n");
                    }
                }
            }
            Top::Invariant(names) => {
                o.push_str(&format!("invariant {};\n", names.join(", ")));
            }
            Top::Skip => {}
        }
    }
    if stage == Stage::Vertex {
        o.push_str(&format!(
            "uniform bool {FLIP_DEPTH_UNIFORM};\nvoid main() {{\n  tv_main();\n  if ({FLIP_DEPTH_UNIFORM}) gl_Position.z = -gl_Position.z;\n}}\n"
        ));
    }
    o
}

fn qual(q: &Qual) -> String {
    let mut s = String::new();
    if !q.layout.is_empty() {
        let items: Vec<String> = q
            .layout
            .iter()
            .map(|(k, v)| match v {
                Some(v) => format!("{k} = {v}"),
                None => k.clone(),
            })
            .collect();
        s.push_str(&format!("layout({}) ", items.join(", ")));
    }
    if q.invariant {
        s.push_str("invariant ");
    }
    if let Some(i) = q.interp {
        s.push_str(i);
        s.push(' ');
    }
    if q.centroid {
        s.push_str("centroid ");
    }
    if let Some(st) = q.storage {
        s.push_str(st);
        s.push(' ');
    }
    s
}

fn dims(d: &[Option<Expr>]) -> String {
    d.iter()
        .map(|e| match e {
            Some(e) => format!("[{}]", expr(e)),
            None => "[]".into(),
        })
        .collect()
}

fn decl(d: &Decl) -> String {
    let vars: Vec<String> = d
        .vars
        .iter()
        .map(|v| {
            let mut s = format!("{}{}", v.name, dims(&v.dims));
            if let Some(i) = &v.init {
                s.push_str(" = ");
                s.push_str(&expr(i));
            }
            s
        })
        .collect();
    format!(
        "{}{}{} {}",
        qual(&d.qual),
        d.ty.name,
        dims(&d.ty.dims),
        vars.join(", ")
    )
}

fn stmt(s: &Stmt, depth: usize, o: &mut String) {
    let pad = "  ".repeat(depth);
    match s {
        Stmt::Decl(d) => o.push_str(&format!("{pad}{};\n", decl(d))),
        Stmt::Expr(e) => o.push_str(&format!("{pad}{};\n", expr(e))),
        Stmt::Block(b) => {
            o.push_str(&format!("{pad}{{\n"));
            for s in b {
                stmt(s, depth + 1, o);
            }
            o.push_str(&format!("{pad}}}\n"));
        }
        Stmt::If(c, t, e) => {
            o.push_str(&format!("{pad}if ({})\n", expr(c)));
            sub(t, depth, o);
            if let Some(e) = e {
                o.push_str(&format!("{pad}else\n"));
                sub(e, depth, o);
            }
        }
        Stmt::For(init, c, inc, body) => {
            let init = match &**init {
                Stmt::Decl(d) => format!("{};", decl(d)),
                Stmt::Expr(e) => format!("{};", expr(e)),
                _ => ";".into(),
            };
            o.push_str(&format!(
                "{pad}for ({init} {}; {})\n",
                c.as_ref().map(expr).unwrap_or_default(),
                inc.as_ref().map(expr).unwrap_or_default()
            ));
            sub(body, depth, o);
        }
        Stmt::While(c, b) => {
            o.push_str(&format!("{pad}while ({})\n", expr(c)));
            sub(b, depth, o);
        }
        Stmt::DoWhile(b, c) => {
            o.push_str(&format!("{pad}do\n"));
            sub(b, depth, o);
            o.push_str(&format!("{pad}while ({});\n", expr(c)));
        }
        Stmt::Switch(c, body) => {
            o.push_str(&format!("{pad}switch ({}) {{\n", expr(c)));
            for s in body {
                stmt(s, depth + 1, o);
            }
            o.push_str(&format!("{pad}}}\n"));
        }
        Stmt::Case(e) => o.push_str(&format!("{pad}case {}:\n", expr(e))),
        Stmt::Default => o.push_str(&format!("{pad}default:\n")),
        Stmt::Break => o.push_str(&format!("{pad}break;\n")),
        Stmt::Continue => o.push_str(&format!("{pad}continue;\n")),
        Stmt::Discard => o.push_str(&format!("{pad}discard;\n")),
        Stmt::Return(e, _) => match e {
            Some(e) => o.push_str(&format!("{pad}return {};\n", expr(e))),
            None => o.push_str(&format!("{pad}return;\n")),
        },
        Stmt::Empty => {}
    }
}

/// A statement under if/for/while, as a block (so a declaration there stays legal).
fn sub(s: &Stmt, depth: usize, o: &mut String) {
    match s {
        Stmt::Block(_) => stmt(s, depth, o),
        _ => {
            let pad = "  ".repeat(depth);
            o.push_str(&format!("{pad}{{\n"));
            stmt(s, depth + 1, o);
            o.push_str(&format!("{pad}}}\n"));
        }
    }
}

fn expr(e: &Expr) -> String {
    match e {
        Expr::Ident(n, _) => n.clone(),
        Expr::Int { text, .. } => text.clone(),
        Expr::Float(t) => t.clone(),
        Expr::Bool(b) => b.to_string(),
        Expr::Unary(op, x) => format!("({op}{})", expr(x)),
        Expr::Postfix(x, op) => format!("({}{op})", expr(x)),
        Expr::Binary(a, op, b) => format!("({} {op} {})", expr(a), expr(b)),
        Expr::Assign(a, op, b) => format!("{} {op} {}", expr(a), expr(b)),
        Expr::Ternary(c, a, b) => format!("({} ? {} : {})", expr(c), expr(a), expr(b)),
        Expr::Call {
            name, array, args, ..
        } => {
            let arr = match array {
                None => String::new(),
                Some(None) => "[]".into(),
                Some(Some(n)) => format!("[{}]", expr(n)),
            };
            let args: Vec<String> = args.iter().map(expr).collect();
            format!("{name}{arr}({})", args.join(", "))
        }
        Expr::Index(x, i) => format!("{}[{}]", expr(x), expr(i)),
        Expr::Field(x, f, _) => format!("{}.{f}", expr(x)),
        Expr::Length(x) => format!("{}.length()", expr(x)),
        Expr::Comma(a, b) => format!("({}, {})", expr(a), expr(b)),
        Expr::List(items, _) => {
            let items: Vec<String> = items.iter().map(expr).collect();
            format!("{{{}}}", items.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str, stage: Stage) -> Translated {
        match translate(src, stage, &[]) {
            Ok(t) => t,
            Err(e) => panic!("{e}\n--- source:\n{src}"),
        }
    }

    #[test]
    fn version_and_precision() {
        let t = ok(
            "#version 460 core\nprecision mediump float;\nout vec4 c;\nuniform lowp sampler2D t;\nin vec2 uv;\nvoid main() { c = texture(t, uv); }\n",
            Stage::Fragment,
        );
        assert!(
            t.source
                .starts_with("#version 300 es\nprecision highp float;")
        );
        assert!(!t.source.contains("mediump") && !t.source.contains("lowp"));
        assert!(t.source.contains("precision highp usampler2D;"));
        assert_eq!(t.uniforms.len(), 1);
        assert_eq!(t.uniforms[0].gl_type, 0x8b5e);
    }

    #[test]
    fn implicit_conversions() {
        let t = ok(
            "#version 450
            in vec2 p; in flat uint f; out vec4 c; uniform ivec2 size; uniform float k;
            float scale(float v, float b, float s) { return (v + b) * s; }
            void main() {
                float a = 1;
                bool ok = p.x >= 0 && p.y <= 1;
                vec2 q = floor(p * size);
                float s = scale(a, -0.5, 2);
                uint low = f & 0xff;
                bool big = low >= 208;
                uint r = (low - 208) + f;
                float d = smoothstep(clamp(1 - k, 0.0, 1.0), 1, a);
                c = vec4(q, s + d, float(r)) * (ok && big ? 1 : 0);
            }",
            Stage::Fragment,
        );
        let s = &t.source;
        assert!(s.contains("float a = 1.0"), "{s}");
        assert!(s.contains(">= 0.0") && s.contains("<= 1.0"), "{s}");
        assert!(s.contains("vec2(size)"), "{s}");
        assert!(s.contains("scale(a, (-0.5), 2.0)"), "{s}");
        assert!(s.contains("0xffu") && s.contains("208u"), "{s}");
        assert!(
            s.contains("(1.0 - k)") && s.contains("clamp((1.0 - k), 0.0, 1.0), 1.0, a"),
            "{s}"
        );
        assert!(s.contains("float(((ok && big) ? 1 : 0))"), "{s}");
    }

    #[test]
    fn globals_moved_and_qualifiers() {
        let t = ok(
            "#version 460 core
            in vec2 uv; in flat uint Flags; out uint o;
            uniform usampler2D image;
            bool solid = (Flags & 0x1) != 0;
            uint color = (Flags >> 8) & 0xff;
            const float PI = 3.14159;
            void main() { if (solid) o = color; else o = texture(image, uv).r; }",
            Stage::Fragment,
        );
        let s = &t.source;
        assert!(s.contains("flat in uint Flags"), "{s}");
        assert!(
            s.contains("bool solid;") && s.contains("uint color;"),
            "{s}"
        );
        assert!(s.contains("const float PI = 3.14159;"), "{s}");
        let main = s.find("void main").unwrap();
        assert!(s[main..].contains("solid = ((Flags & 0x1u) != 0u);"), "{s}");
        assert!(s[main..].contains("color = ((Flags >> 8) & 0xffu);"), "{s}");
    }

    #[test]
    fn vertex_outputs_flat_and_locations() {
        let t = ok(
            "#version 460 core
            layout (location = 0) in vec2 pos;
            layout (location = 1) in uint flags;
            layout (location = 0) out vec2 uv;
            out flat uint f;
            out uint g;
            uniform mat4 projection;
            layout(location = 3) uniform mat4 transform;
            void main() { gl_Position = projection * transform * vec4(pos, 0, 1); uv = pos; f = flags; g = flags; }",
            Stage::Vertex,
        );
        let s = &t.source;
        assert!(s.contains("layout(location = 0) in vec2 pos"), "{s}");
        assert!(
            s.contains("out vec2 tvloc_0") && s.contains("tvloc_0 = pos"),
            "{s}"
        );
        assert!(
            s.contains("flat out uint f") && s.contains("flat out uint g"),
            "{s}"
        );
        assert!(s.contains("uniform mat4 transform;"), "{s}");
        assert_eq!(t.uniforms[1].location, Some(3));
        assert_eq!(
            t.inputs,
            vec![("pos".into(), Some(0), 1), ("flags".into(), Some(1), 1)]
        );
    }

    #[test]
    fn blocks_and_bindings() {
        let t = ok(
            "#version 460 core
            layout(std140, binding = 2) uniform Globals { mat4 mvp; vec3 tint; float alpha; vec2 pad[2]; } g;
            layout(binding = 1) uniform sampler2D tex;
            layout(binding = 0) uniform Other { vec4 v; };
            layout(location = 0) in vec2 uv;
            layout(location = 0) out vec4 c;
            void main() { c = texture(tex, uv) * vec4(g.tint, g.alpha) + v; }",
            Stage::Fragment,
        );
        let s = &t.source;
        assert!(
            s.contains("layout(std140) uniform Globals {") && s.contains("} g;"),
            "{s}"
        );
        assert!(
            s.contains("uniform sampler2D tex;") && !s.contains("binding"),
            "{s}"
        );
        assert_eq!(t.blocks[0].name, "Globals");
        assert_eq!(t.blocks[0].binding, Some(2));
        // mat4 64, vec3 at 64 (12), float at 76, vec2[2] at 80 with stride 16: 112.
        assert_eq!(t.blocks[0].size, 112);
        assert_eq!(t.blocks[1].binding, Some(0));
        assert_eq!(t.uniforms[0].binding, Some(1));
        assert!(
            s.contains("in vec2 tvloc_0") && s.contains("layout(location = 0) out vec4 c"),
            "{s}"
        );
    }

    #[test]
    fn structs_and_arrays() {
        let t = ok(
            "#version 430
            struct Light { vec3 pos; float r; };
            uniform Light lights[2];
            uniform Light sun;
            const int N = 3;
            uniform float w[N];
            out vec4 c;
            void main() {
                float k[3] = {1, 2, 3};
                float t = 0;
                for (int i = 0; i < N; i++) t += w[i] * k[i];
                c = vec4(lights[1].pos * sun.r, t + float(lights.length()));
            }",
            Stage::Fragment,
        );
        let names: Vec<&str> = t.uniforms.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "lights[0].pos",
                "lights[0].r",
                "lights[1].pos",
                "lights[1].r",
                "sun.pos",
                "sun.r",
                "w"
            ]
        );
        assert_eq!(t.uniforms[6].array, Some(3));
        assert!(t.source.contains("float[3](1.0, 2.0, 3.0)"), "{}", t.source);
    }

    #[test]
    fn scalar_swizzle_suffix_and_shadowing() {
        let t = ok(
            "#version 420
            out vec4 c;
            uniform float time;
            float sparkle(float x) { float sparkle = x * 2.0f; return sparkle; }
            vec2 pan(vec2 p, float time, vec2 s) { return p + time * s; }
            void main() { float a = sparkle(0.5).x; c = vec4(a.xxx, pan(vec2(1), time, vec2(2)).x); }",
            Stage::Fragment,
        );
        let s = &t.source;
        assert!(s.contains("2.0)") && !s.contains("2.0f"), "{s}");
        assert!(s.contains("tv_sparkle"), "{s}");
        assert!(s.contains("vec3(a)"), "{s}");
    }

    #[test]
    fn preprocessor() {
        let t = ok(
            "#version 330 core
            #extension GL_ARB_explicit_attrib_location : enable
            #define USE_TINT
            #define SCALE 2
            #ifdef USE_TINT
            uniform vec4 tint;
            #else
            uniform vec4 other;
            #endif
            #if defined(NOPE) || SCALE > 3
            uniform float never;
            #elif SCALE == 2
            uniform float scale2;
            #endif
            out vec4 c;
            void main() { c = tint * SCALE * scale2; }",
            Stage::Fragment,
        );
        let names: Vec<&str> = t.uniforms.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["tint", "scale2"]);
        assert!(t.source.contains("2.0"), "{}", t.source);
        assert!(t.warnings.contains("GL_ARB_explicit_attrib_location"));
    }

    #[test]
    fn frag_outputs() {
        let src =
            "#version 330\nout vec4 a;\nout vec4 b;\nvoid main() { a = vec4(1); b = vec4(0); }";
        let t = translate(src, Stage::Fragment, &[("b".into(), 0)]).unwrap();
        assert!(
            t.source.contains("layout(location = 1) out vec4 a"),
            "{}",
            t.source
        );
        assert!(
            t.source.contains("layout(location = 0) out vec4 b"),
            "{}",
            t.source
        );
    }

    #[test]
    fn legacy() {
        let t = ok(
            "#version 120\nattribute vec2 p;\nvarying vec2 uv;\nvoid main() { uv = p; gl_Position = vec4(p, 0, 1); }",
            Stage::Vertex,
        );
        assert!(t.source.contains("in vec2 p;") && t.source.contains("out vec2 uv;"));
        let t = ok(
            "#version 120\nuniform sampler2D t;\nvarying vec2 uv;\nvoid main() { gl_FragColor = texture2D(t, uv); }",
            Stage::Fragment,
        );
        assert!(
            t.source.contains("out vec4 tfrag_color;")
                && t.source.contains("tfrag_color = texture(t, uv)")
        );
    }

    #[test]
    fn rejected() {
        for (src, what) in [
            (
                "#version 460\nlayout(std430, binding=0) buffer B { float x[]; };\nvoid main() {}",
                "storage buffers",
            ),
            ("#version 460\nuniform double d;\nvoid main() {}", "double"),
            (
                "#version 460\nout float o;\nvoid main() { o = 1.0lf; }",
                "lf",
            ),
            (
                "#version 460\nuniform sampler1D s;\nvoid main() {}",
                "sampler1D",
            ),
            (
                "#version 460\nout vec4 c; uniform sampler2D s;\nvoid main() { c = textureGather(s, vec2(0)); }",
                "textureGather",
            ),
            (
                "#version 460\nout vec4 c;\nvoid main() { c = vec4(findMSB(3)); }",
                "findMSB",
            ),
            (
                "#version 460\nout VS { vec2 uv; } o;\nvoid main() {}",
                "input/output blocks",
            ),
            (
                "#version 460\nuniform image2D i;\nvoid main() {}",
                "image2D",
            ),
            (
                "#version 460\nfloat a[2][2];\nvoid main() {}",
                "arrays of arrays",
            ),
            (
                "#version 460\n#define F(x) x\nvoid main() {}",
                "function-like",
            ),
        ] {
            let stage = if src.contains("gl_ClipDistance") {
                Stage::Vertex
            } else {
                Stage::Fragment
            };
            match translate(src, stage, &[]) {
                Ok(t) => panic!("accepted ({what}):\n{}", t.source),
                Err(e) => assert!(
                    e.contains(what) && e.starts_with("ERROR: 0:"),
                    "{what}: {e}"
                ),
            }
        }
        let e = translate(
            "#version 460\nvoid main() { gl_Position = vec4(gl_ClipDistance[0]); }",
            Stage::Vertex,
            &[],
        )
        .unwrap_err();
        assert!(e.contains("gl_ClipDistance"));
    }

    #[test]
    fn per_vertex_and_switch() {
        let t = ok(
            "#version 450 core
            out gl_PerVertex { vec4 gl_Position; };
            layout(location=0) in int kind;
            flat out uint u;
            void main() {
                uint v = 0;
                switch (uint(kind)) { case 1: v = 3; break; default: v = -1; }
                u = v;
                gl_Position = vec4(0);
            }",
            Stage::Vertex,
        );
        assert!(!t.source.contains("gl_PerVertex"));
        assert!(
            t.source.contains("case 1u:") && t.source.contains("(-1u)"),
            "{}",
            t.source
        );
    }
}
