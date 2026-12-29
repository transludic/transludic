use proc_macro::TokenStream;
use quote::*;
use syn::*;

/// What a builtin's body is, for winapi's list of exports that aren't really implemented
/// (`winapi::EXPORT_KINDS`, which winapi's build.rs builds from the `<name>_STUB` constants
/// `#[dllexport]` emits; tc --strict-stubs and --report-imports read it).
mod stub_kind {
    /// Implemented.
    pub const NONE: u8 = 0;
    /// The whole body is `todo!`, `unimplemented!` or `panic!`.
    pub const TODO: u8 = 1;
    /// The whole body is `unimplemented_call!` (fails with ERROR_CALL_NOT_IMPLEMENTED).
    pub const FAILS: u8 = 2;
    /// Marked `#[dllexport(stub)]`: logs and returns success without doing the work.
    pub const EXPLICIT: u8 = 3;
    /// `todo!` or `unimplemented!` on some path of an otherwise implemented body.
    pub const PARTIAL_TODO: u8 = 4;
    /// `stub!` (log and return a value) on some path of an otherwise implemented body.
    pub const PARTIAL_STUB: u8 = 5;
    /// `panic!` on some path of an otherwise implemented body.
    pub const PARTIAL_PANIC: u8 = 6;
    /// The body ignores all of its arguments (`_`-named, `this` included) and returns a constant
    /// (`ignores_args`).
    pub const IGNORES: u8 = 7;
    /// The same returning a failure code (E_NOTIMPL...): the program sees the refusal.
    pub const IGNORES_FAILS: u8 = 8;
}

/// The citation of a `wine_noop!("...")` in `tokens` (a builtin that does nothing because
/// Wine does nothing there either), if it has one: Some(Ok(cite)), or Some(Err) when the
/// invocation doesn't carry a string literal naming a Wine source file and function
/// ("dlls/<dll>/<file>.c <function>").
fn wine_noop_cite(tokens: proc_macro2::TokenStream) -> Option<std::result::Result<String, Error>> {
    let toks: Vec<proc_macro2::TokenTree> = tokens.into_iter().collect();
    for (i, t) in toks.iter().enumerate() {
        if let proc_macro2::TokenTree::Group(g) = t
            && let Some(found) = wine_noop_cite(g.stream())
        {
            return Some(found);
        }
        let proc_macro2::TokenTree::Ident(id) = t else {
            continue;
        };
        if id != "wine_noop" {
            continue;
        }
        let bang =
            matches!(toks.get(i + 1), Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '!');
        if !bang {
            continue;
        }
        let bad = |span| {
            Some(Err(Error::new(
                span,
                "wine_noop! needs Wine's source: wine_noop!(\"dlls/<dll>/<file>.c <function>\")",
            )))
        };
        let Some(proc_macro2::TokenTree::Group(args)) = toks.get(i + 2) else {
            return bad(id.span());
        };
        let Ok(lit) = syn::parse2::<LitStr>(args.stream()) else {
            return bad(args.span());
        };
        let cite = lit.value();
        let ok = cite.strip_prefix("dlls/").is_some_and(|rest| {
            let mut parts = rest.split_whitespace();
            parts
                .next()
                .is_some_and(|file| file.contains('/') && file.ends_with(".c"))
                && parts
                    .next()
                    .is_some_and(|f| f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        });
        return Some(if ok {
            Ok(cite)
        } else {
            bad(lit.span()).unwrap()
        });
    }
    None
}

/// The argument names of a builtin (the context excluded; `this` included).
fn arg_names(sig: &Signature) -> Vec<String> {
    sig.inputs
        .iter()
        .skip(1)
        .filter_map(|a| match a {
            FnArg::Typed(t) => match t.pat.as_ref() {
                Pat::Ident(i) => Some(i.ident.to_string()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// Every identifier in `tokens`, nested groups included.
fn idents_in(tokens: proc_macro2::TokenStream, out: &mut Vec<String>) {
    for t in tokens {
        match t {
            proc_macro2::TokenTree::Group(g) => idents_in(g.stream(), out),
            proc_macro2::TokenTree::Ident(i) => out.push(i.to_string()),
            _ => {}
        }
    }
}

fn mentions(tokens: proc_macro2::TokenStream, names: &[String]) -> bool {
    let mut ids = Vec::new();
    idents_in(tokens, &mut ids);
    ids.iter().any(|i| names.contains(i))
}

/// A logging statement: a logging macro (`log::info!`, `trace!`...), or an `if` without `else`
/// whose block is only logging (`if tracing() { log::info!(..) }`, which shows the arguments
/// without using them).
fn is_logging(stmt: &Stmt) -> bool {
    let logging = |m: &str| matches!(m, "info" | "warn" | "debug" | "trace" | "error");
    if stmt_macro(stmt).is_some_and(|m| logging(&m)) {
        return true;
    }
    match stmt {
        Stmt::Expr(
            Expr::If(ExprIf {
                then_branch,
                else_branch: None,
                ..
            }),
            _,
        ) => then_branch.stmts.iter().all(is_logging),
        _ => false,
    }
}

/// A forwarding branch: an `if` without `else` whose block ends in `return` (opengl32's
/// `if crate::gl::active() { exports::glRotatef(..); return; }`): the work happens on another
/// front, and what follows it is what this builtin does on its own.
fn is_forward(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Expr(
            Expr::If(ExprIf {
                then_branch,
                else_branch: None,
                ..
            }),
            _,
        ) => matches!(
            then_branch.stmts.last(),
            Some(Stmt::Expr(Expr::Return(_), _))
        ),
        _ => false,
    }
}

/// Whether a builtin accepts its arguments and ignores them all, and where its own part starts
/// (after any forwarding branches): it has at least one argument besides the context (`this`
/// counts: a method that ignores its object), and once logging (trace blocks included) and
/// forwarding branches are set aside, its body is a constant (a literal or a constant's path;
/// nothing for a function without a result) after nothing but plain calls that name no
/// argument (`note("...")`). DirectSound 3D's methods were such (`note(..); S_OK`): Blood
/// Money's sound effects asked for 3D attenuation, got S_OK, and played at full volume. An
/// `if tracing() { log::info!(.., x) }` (issue 114) or a forward to the compat GL front
/// (issue 162) hid such bodies. A body that reports itself (`faked!`, `stub!`,
/// `unimplemented_call!`) isn't silent, so isn't one.
///
/// Some(index of the first statement after the last forwarding branch) when it ignores them.
fn ignores_args(sig: &Signature, block: &Block) -> Option<usize> {
    let names = arg_names(sig);
    // AddRef and Release of an object that isn't counted are right to ignore it.
    let name = sig.ident.to_string();
    if names.is_empty() || matches!(name.as_str(), "AddRef" | "Release") {
        return None;
    }
    let mut macros = Vec::new();
    macros_in(block.to_token_stream(), &mut macros);
    if macros
        .iter()
        .any(|m| matches!(m.as_str(), "faked" | "stub" | "unimplemented_call"))
    {
        return None;
    }
    let start = block
        .stmts
        .iter()
        .rposition(is_forward)
        .map_or(0, |i| i + 1);
    // Forwards only before the builtin's own part; logging anywhere.
    let own: Vec<&Stmt> = block.stmts[start..]
        .iter()
        .filter(|s| !is_logging(s))
        .collect();
    if block.stmts[..start]
        .iter()
        .any(|s| !is_forward(s) && !is_logging(s))
    {
        return None;
    }
    let constant = |e: &Expr| match e {
        Expr::Lit(_) => true,
        Expr::Path(p) => p.path.segments.last().is_some_and(|s| {
            s.ident
                .to_string()
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        }),
        _ => false,
    };
    let void = matches!(sig.output, ReturnType::Default);
    let (body, ret_ok) = match own.split_last() {
        None => (&own[..], void),
        Some((last, before)) => match last {
            Stmt::Expr(e, None) if !void => (before, constant(e)),
            Stmt::Expr(Expr::Return(ExprReturn { expr: Some(e), .. }), _) if !void => {
                (before, constant(e))
            }
            _ if void => (&own[..], true),
            _ => (before, false),
        },
    };
    // Before it: plain function calls that name no argument and not the context
    // (`note("...")`) only: a call given the context does work (`swap_buffers(ctx)`).
    let mut named = names.clone();
    if let Some(FnArg::Typed(t)) = sig.inputs.first()
        && let Pat::Ident(i) = t.pat.as_ref()
    {
        named.push(i.ident.to_string());
    }
    let quiet = body.iter().all(|s| match s {
        Stmt::Macro(_) | Stmt::Expr(Expr::Macro(_), _) => true,
        Stmt::Expr(e @ Expr::Call(_), Some(_)) => !mentions(e.to_token_stream(), &named),
        _ => false,
    });
    if ret_ok && quiet {
        return Some(start);
    }
    // The rule before trace blocks and forwards were set aside, which let a call take the
    // context: every argument `_`-named, the body a constant after logging and plain calls.
    let old = names.iter().all(|n| n.starts_with('_'))
        && block.stmts.split_last().is_some_and(|(last, before)| {
            let ret = match last {
                Stmt::Expr(e, None) => constant(e),
                Stmt::Expr(Expr::Return(ExprReturn { expr: Some(e), .. }), _) => constant(e),
                _ => false,
            };
            ret && before.iter().all(|s| {
                matches!(
                    s,
                    Stmt::Macro(_)
                        | Stmt::Expr(Expr::Macro(_), _)
                        | Stmt::Expr(Expr::Call(_), Some(_))
                )
            })
        });
    old.then_some(0)
}

/// Whether an IGNORES body's constant is a failure code (E_NOTIMPL, E_FAIL, DSERR_...): an
/// honest refusal, unlike S_OK or DS_OK for work not done.
fn returns_failure(block: &Block) -> bool {
    let e = match block.stmts.last() {
        Some(Stmt::Expr(Expr::Return(ExprReturn { expr: Some(e), .. }), _)) => &**e,
        Some(Stmt::Expr(e, None)) => e,
        _ => return false,
    };
    match e {
        Expr::Path(p) => p.path.segments.last().is_some_and(|s| {
            let id = s.ident.to_string();
            // E_NOTIMPL, DSERR_*, DDERR_*; FAIL/SOCKET_ERROR-like and INVALID_* values; Winsock's
            // WSAE*/WSASYS* errors.
            id.starts_with("E_")
                || id.contains("ERR")
                || id.contains("FAIL")
                || id.starts_with("INVALID")
                || id.starts_with("WSAE")
                || id.starts_with("WSASYS")
        }),
        _ => false,
    }
}

/// The name of a macro invocation statement or expression (`todo` for a `todo!` call), if `stmt`
/// is one.
fn stmt_macro(stmt: &Stmt) -> Option<String> {
    let mac = match stmt {
        Stmt::Macro(m) => &m.mac,
        Stmt::Expr(Expr::Macro(m), _) => &m.mac,
        Stmt::Expr(Expr::Return(ExprReturn { expr: Some(e), .. }), _) => match &**e {
            Expr::Macro(m) => &m.mac,
            _ => return None,
        },
        _ => return None,
    };
    Some(mac.path.segments.last()?.ident.to_string())
}

/// Every macro invoked in `tokens` (an identifier followed by `!`), nested groups included.
fn macros_in(tokens: proc_macro2::TokenStream, out: &mut Vec<String>) {
    let mut prev: Option<String> = None;
    for t in tokens {
        match t {
            proc_macro2::TokenTree::Group(g) => {
                macros_in(g.stream(), out);
                prev = None;
            }
            proc_macro2::TokenTree::Ident(i) => prev = Some(i.to_string()),
            proc_macro2::TokenTree::Punct(p) => {
                if p.as_char() == '!'
                    && let Some(name) = prev.take()
                {
                    out.push(name);
                }
                prev = None;
            }
            proc_macro2::TokenTree::Literal(_) => prev = None,
        }
    }
}

/// The stub kind (`stub_kind`) of a builtin with this body.
fn classify(sig: &Signature, block: &Block, explicit: bool) -> u8 {
    if explicit {
        return stub_kind::EXPLICIT;
    }
    // The whole body: one of the macros, after nothing but logging.
    let logging = |m: &str| matches!(m, "info" | "warn" | "debug" | "trace" | "error");
    let stmts: Vec<&Stmt> = block
        .stmts
        .iter()
        .filter(|s| !stmt_macro(s).is_some_and(|m| logging(&m)))
        .collect();
    if let [only] = stmts.as_slice() {
        match stmt_macro(only).as_deref() {
            Some("todo" | "unimplemented" | "panic") => return stub_kind::TODO,
            Some("unimplemented_call") => return stub_kind::FAILS,
            _ => {}
        }
    }
    let mut macros = Vec::new();
    macros_in(block.to_token_stream(), &mut macros);
    let has = |m: &str| macros.iter().any(|x| x == m);
    if has("todo") || has("unimplemented") {
        stub_kind::PARTIAL_TODO
    } else if has("stub") {
        stub_kind::PARTIAL_STUB
    } else if has("panic") {
        stub_kind::PARTIAL_PANIC
    } else if has("wine_noop") {
        // Does nothing as Wine does nothing (cited; checked in dllexport): not a gap.
        stub_kind::NONE
    } else if ignores_args(sig, block).is_some() {
        if returns_failure(block) {
            stub_kind::IGNORES_FAILS
        } else {
            stub_kind::IGNORES
        }
    } else {
        stub_kind::NONE
    }
}

/// `#[dllexport]`: a stdcall function (it pops its arguments). `#[dllexport(cdecl)]`: the
/// caller pops them (the C runtime's functions); only the 32-bit wrapper differs.
/// `#[dllexport(stub)]` (also `cdecl, stub`): a function that only pretends to work (logs and
/// returns success); it behaves the same, and is listed as a stub (see `stub_kind`).
/// `#[dllexport(nolock)]`: accepted for compatibility; `WINAPI_GIL` is retired in parallel mode
/// (#2978), so every `#[dllexport]` enters via `gil::enter_nolock` (taking the cooperative turn
/// under `Mode::Turn`, and running with fine-grained subsystem locks under `Mode::Parallel`).
///
/// An argument marked `#[size_t]` is a SIZE_T (or size_t) the body takes as a `u32`. The
/// 32-bit wrapper is as for any `u32`; the Win64 one reads the whole slot and gives the body
/// `u32::MAX` for a value that doesn't fit (`winapi::size32`): no guest block is that large, so
/// the body refuses it instead of working with the low half. `#[size_t(nothing)]`, for a
/// copy's or a fill's length, gives 0 instead (`winapi::size32_or_nothing`).
#[proc_macro_attribute]
pub fn dllexport(attr: TokenStream, mut tokens: TokenStream) -> TokenStream {
    let mut cdecl = false;
    let mut explicit_stub = false;
    for opt in attr.to_string().split(',').map(str::trim) {
        match opt {
            "" => {}
            "cdecl" => cdecl = true,
            "stub" => explicit_stub = true,
            "nolock" => {}
            other => {
                return syn::Error::new(
                    proc_macro2::Span::call_site(),
                    format!("dllexport: unknown option {other:?} (cdecl, stub, nolock)"),
                )
                .to_compile_error()
                .into();
            }
        }
    }
    let input = tokens.clone();

    let func: ItemFn = syn::parse_macro_input!(input);
    if let Some(Err(e)) = wine_noop_cite(func.block.to_token_stream()) {
        return e.to_compile_error().into();
    }
    let stub_kind = classify(&func.sig, &func.block, explicit_stub);
    // A silent body behind forwarding branches (`if gl::active() { ..; return; }`) is counted
    // where it falls through, not on every call: the forwarded calls do the work. The hit goes
    // into the body there, and the wrapper has none (`faked_hook` below).
    let ignores_kind = stub_kind == stub_kind::IGNORES || stub_kind == stub_kind::IGNORES_FAILS;
    let fallthrough = ignores_args(&func.sig, &func.block).filter(|&i| ignores_kind && i > 0);
    {
        let mut f: ItemFn = match syn::parse(tokens.clone()) {
            Ok(f) => f,
            Err(e) => return e.to_compile_error().into(),
        };
        if let Some(at) = fallthrough {
            let kind = if stub_kind == stub_kind::IGNORES_FAILS {
                "ignores-fails"
            } else {
                "ignores"
            };
            let name_lit = func.sig.ident.to_string();
            let hit: Stmt = syn::parse_quote! {
                {
                    static SITE: ::winapi::faked::Site = ::winapi::faked::Site::new(
                        #kind, "builtin", concat!(module_path!(), "::", #name_lit));
                    ::winapi::faked::builtin(&SITE);
                }
            };
            f.block.stmts.insert(at, hit);
        }
        // Unified whole-call lock for ddraw, d3dim, d3d6, and d3d8 (H78-H82): evaluated at
        // compile time from `module_path!()` so non-ddraw/d3d exports pay zero cost, while every
        // ddraw/d3dim/d3d6/d3d8 export holds `ddraw::api_lock()` for its full execution (both
        // guest calls and direct Rust test calls), releasing it only around guest code.
        let api_lock_const: Stmt = syn::parse_quote! {
            const _IS_DDRAW_API: bool = ::winapi::ddraw::is_ddraw_api_module(module_path!());
        };
        let api_lock_guard: Stmt = syn::parse_quote! {
            let _ddraw_api_lock = if _IS_DDRAW_API {
                Some(::winapi::ddraw::api_lock())
            } else {
                None
            };
        };
        f.block.stmts.insert(0, api_lock_guard);
        f.block.stmts.insert(0, api_lock_const);
        // The argument marks are this macro's own: the function itself is emitted without.
        for arg in f.sig.inputs.iter_mut() {
            if let FnArg::Typed(arg) = arg {
                arg.attrs.retain(|a| !a.path().is_ident("size_t"));
            }
        }
        tokens = quote!(#f).into();
    }
    let stub_const = format_ident!("{}_STUB", func.sig.ident);
    let name = func.sig.ident;
    // printf's and scanf's families (wsprintfA too) take a list of any length, which the body reads.
    let own_args = func.sig.inputs.len() == 1
        && ["printf", "scanf"]
            .iter()
            .any(|n| name.to_string().contains(n));
    let mut args = Vec::new();
    let return_addr = format_ident!("return_addr");
    let u32_ty = syn::parse::<syn::Type>(quote!(u32).into()).unwrap();
    args.push((&return_addr, &u32_ty));
    // For each of `args`, the Win64 reader its `#[size_t]` mark asks for.
    let mut size_marks: Vec<Option<proc_macro2::Ident>> = vec![None];
    for arg in func.sig.inputs.iter().skip(1) {
        // A builtin's arguments are plain `name: Type` (no `self`, no patterns): a compile
        // error naming the argument otherwise.
        let FnArg::Typed(arg) = arg else {
            return syn::Error::new_spanned(arg, "dllexport: a builtin takes no `self`")
                .to_compile_error()
                .into();
        };
        let Pat::Ident(name) = arg.pat.as_ref() else {
            return syn::Error::new_spanned(
                &arg.pat,
                "dllexport: each argument must be a plain name (`name: Type`)",
            )
            .to_compile_error()
            .into();
        };
        args.push((&name.ident, &*arg.ty));
        let mark = arg.attrs.iter().find(|a| a.path().is_ident("size_t"));
        size_marks.push(mark.map(|a| {
            // The only argument there is: `#[size_t(nothing)]`.
            if matches!(a.meta, syn::Meta::List(_)) {
                format_ident!("size32_or_nothing")
            } else {
                format_ident!("size32")
            }
        }));
    }

    // generate
    //   let foo = read(esp + 0);
    //   let bar = read(esp + 4);
    //   ...
    // Each argument takes 4 bytes of stack, except f64 (e.g. glOrtho's) and u64 (DWORDLONG),
    // which take 8.
    // The Win64 wrapper reads the same arguments from 8-byte slots (see fetch_args64).
    let mut stack_bytes = 0u32;
    let mut fetch_args64 = vec![];
    // The arguments cut to 32 bits in a 64-bit program, a bit for each.
    let mut cut64 = vec![];
    let fetch_args = {
        let mut v = vec![];
        for (i, (arg, ty)) in args.iter().enumerate() {
            let offset = stack_bytes;
            // Win64: [rsp] is the return address, argument k (from 0) is at rsp + 8 + 8k once
            // the register arguments are homed (see winapi::win64_home).
            let offset64 = 8 * i as u32;
            // Win64 passes the first four float arguments in xmm0-3 (by position) instead.
            let xmm = i.wrapping_sub(1);
            if matches!(ty, Type::Path(p) if p.path.is_ident("f64")) {
                v.push(quote! {
                    let #arg = f64::from_bits(ctx.memory.read::<u64>(ctx.cpu.regs.esp + #offset));
                });
                fetch_args64.push(if xmm < 4 {
                    quote! { let #arg = f64::from_bits(ctx.cpu64.xmm[#xmm] as u64); }
                } else {
                    quote! { let #arg = f64::from_bits(ctx.memory.read::<u64>(sp + #offset64)); }
                });
                stack_bytes += 8;
            } else if i > 0 && matches!(ty, Type::Path(p) if p.path.is_ident("u64")) {
                // A 64-bit integer (DWORDLONG, ULONGLONG): 8 bytes of stack, or one slot.
                v.push(quote! {
                    let #arg = ctx.memory.read::<u64>(ctx.cpu.regs.esp + #offset);
                });
                fetch_args64.push(quote! { let #arg = ctx.memory.read::<u64>(sp + #offset64); });
                stack_bytes += 8;
            } else if i > 0 && xmm < 4 && matches!(ty, Type::Path(p) if p.path.is_ident("f32")) {
                v.push(quote! {
                    let #arg = <#ty>::from_abi(ctx.memory.read::<u32>(ctx.cpu.regs.esp + #offset));
                });
                fetch_args64
                    .push(quote! { let #arg = f32::from_bits(ctx.cpu64.xmm[#xmm] as u32); });
                stack_bytes += 4;
            } else if i == 0 {
                // The return address: 8 bytes, below 4 GB.
                v.push(quote! {
                    let #arg = <#ty>::from_abi(ctx.memory.read::<u32>(ctx.cpu.regs.esp + #offset));
                });
                fetch_args64.push(quote! {
                    let #arg = ctx.memory.read::<u64>(sp) as u32;
                });
                stack_bytes += 4;
            } else {
                v.push(quote! {
                    let #arg = <#ty>::from_abi(ctx.memory.read::<u32>(ctx.cpu.regs.esp + #offset));
                });
                // The type takes what it needs of the slot: the low half for 32-bit values and
                // addresses (below 4 GB), all of it for the pointer-sized Uptr and Iptr.
                fetch_args64.push(match &size_marks[i] {
                    Some(read) => quote! {
                        let #arg: #ty = ::winapi::#read(ctx.memory.read::<u64>(sp + #offset64));
                    },
                    None => quote! {
                        let #arg = <#ty>::from_abi64(ctx.memory.read::<u64>(sp + #offset64));
                    },
                });
                // (An f32 on the stack has no more than the 4 bytes; a marked size arrives whole.)
                if size_marks[i].is_none() && !matches!(ty, Type::Path(p) if p.path.is_ident("f32"))
                {
                    let bit = 1u32.checked_shl(xmm as u32).unwrap_or(0);
                    cut64.push(quote! {
                        | if <#ty as ::winapi::FromABIParam>::WHOLE { 0 } else { #bit }
                    });
                }
                stack_bytes += 4;
            }
        }
        quote!(#(#v)*)
    };
    let fetch_args64 = quote!(#(#fetch_args64)*);
    let cut64 = if own_args {
        quote!(u32::MAX)
    } else {
        quote!(0u32 #(#cut64)*)
    };
    let cut64_const = format_ident!("{}_CUT64", name);
    // The 32-bit wrapper pops the return address, and for stdcall the arguments too.
    let pop32 = if cdecl { 4 } else { stack_bytes };
    let pops_const = format_ident!("{}_POPS", name);
    let pops = (pop32 - 4) as u16;

    // generate
    //    println!("00401000 FooBar(baz=3 blah=4)");
    let trace = {
        let fmt_string = {
            let named_args = args
                .iter()
                .skip(1) // skip return_addr
                .map(|(arg, _)| format!("{arg}={{{arg}:x?}}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{return_addr:08x}} {name}({named_args})")
        };
        quote![log::info!(#fmt_string, return_addr = if return_addr == RETURN_FROM_X86_ADDR32 { ctx.cpu.regs.eip_context } else { return_addr });]
    };
    let trace_cache = format_ident!("{}_trace", name);
    let call_name = format_ident!("{}_call_name", name);

    let wrapper_name = format_ident!("{}_stdcall", name);
    let name_lit = name.to_string();
    let enter = quote! { ::winapi::gil::enter_nolock(#name_lit) };
    // A stub builtin (explicit, or one that ignores its arguments) counts its calls in winapi's
    // registry of faked features (faked.rs).
    let faked_hook = match stub_kind {
        stub_kind::IGNORES | stub_kind::IGNORES_FAILS if fallthrough.is_some() => quote! {},
        stub_kind::EXPLICIT | stub_kind::IGNORES | stub_kind::IGNORES_FAILS => {
            // "ignores": succeeds without the work (S_OK); "ignores-fails": returns a failure
            // code, which the program sees (faked.rs).
            let kind = if stub_kind == stub_kind::EXPLICIT {
                "explicit-stub"
            } else if stub_kind == stub_kind::IGNORES_FAILS {
                "ignores-fails"
            } else {
                "ignores"
            };
            quote! {
                {
                    static SITE: ::winapi::faked::Site = ::winapi::faked::Site::new(
                        #kind, "builtin", concat!(module_path!(), "::", #name_lit));
                    ::winapi::faked::builtin(&SITE);
                }
            }
        }
        _ => quote! {},
    };
    let wrapper64_name = format_ident!("{}_win64", name);
    let mut call_args = args.iter().map(|(arg, _)| arg);
    call_args.next(); // skip return_addr
    let call_args: Vec<_> = call_args.collect();

    // Float results: st0 for stdcall, xmm0 for Win64.
    let float_ret = matches!(&func.sig.output,
        ReturnType::Type(_, t) if matches!(&**t, Type::Path(p) if p.path.is_ident("f32") || p.path.is_ident("f64")));
    let (set_ret, set_ret64) = if float_ret {
        (
            quote! {
                let ret = #name(ctx, #(#call_args),*);
                ctx.cpu.fpu.push(ret as f64);
            },
            quote! {
                let ret = #name(ctx, #(#call_args),*);
                ctx.cpu64.xmm[0] = ret.to_bits() as u128;
            },
        )
    } else {
        (
            quote! {
                let ret: ABIReturn = #name(ctx, #(#call_args),*).into();
                ctx.cpu.regs.eax = ret.to_abi_return();
                if let Some(hi) = ret.high() {
                    ctx.cpu.regs.edx = hi;
                }
            },
            quote! {
                let ret: ABIReturn = #name(ctx, #(#call_args),*).into();
                ctx.cpu64.regs.rax = ret.to_abi_return64();
            },
        )
    };

    // Paths are absolute (`::winapi`, `::runtime`), so the attribute works in any crate that
    // depends on winapi and runtime under those names, not only in winapi itself (which names
    // itself with `extern crate self as winapi`). The Win64 wrapper goes through
    // `::winapi::__win64!`, which keeps it only when *winapi* has the x64 feature: a using
    // crate needs no feature of its own.
    let out: TokenStream = quote! {
        /// What the builtin's body is (win32-derive's `stub_kind`; 0: implemented).
        #[doc(hidden)]
        #[allow(non_upper_case_globals)]
        pub const #stub_const: u8 = #stub_kind;
        /// The bytes the 32-bit wrapper pops beyond its return address.
        #[doc(hidden)]
        #[allow(non_upper_case_globals)]
        pub const #pops_const: u16 = #pops;
        static #trace_cache: ::std::sync::atomic::AtomicU8 = ::std::sync::atomic::AtomicU8::new(0);
        /// The builtin's name, for the test bots' thread report (winapi bot.rs `threads`).
        #[allow(non_upper_case_globals)]
        static #call_name: &str = concat!(module_path!(), "::", stringify!(#name));
        pub fn #wrapper_name(ctx: &mut ::runtime::Context) -> ::runtime::Cont {
            use ::winapi::{ABIReturn, FromABIParam};
            use ::runtime::*;
            #fetch_args
            // THESEUS_THREADS=parallel: winapi's lock, held until the builtin returns (none for
            // dllexport(nolock)).
            let winapi_lock = #enter;
            ::winapi::trace::note_call(ctx.thread_id, #name_lit, if return_addr == RETURN_FROM_X86_ADDR32 { ctx.cpu.regs.eip_context } else { return_addr });
            #faked_hook
            let trace = ::winapi::trace::get(&#trace_cache, file!());
            if matches!(trace, ::winapi::trace::Trace::Before) {
                #trace
            }
            let bot = ::winapi::bot::on();
            if bot {
                // A call from translated code has no x86 return address; its caller's is
                // eip_context (as in the trace line).
                let ret = if return_addr == RETURN_FROM_X86_ADDR32 {
                    ctx.cpu.regs.eip_context
                } else {
                    return_addr
                };
                ::winapi::bot::note_call(ctx.thread_id, &#call_name, ret);
            }
            #set_ret
            if bot {
                ::winapi::bot::note_return(ctx.thread_id);
            }
            drop(winapi_lock);
            ctx.cpu.regs.esp += #pop32;
            ::winapi::ucsnap(ctx, return_addr);
            if return_addr == RETURN_FROM_X86_ADDR32 {
                return Cont(Context::return_from_x86, 0);
            }
            ctx.indirect32(return_addr)
        }

        ::winapi::__win64! {
            /// The arguments (bit 0: the first) of which the function takes 32 bits only, as
            /// integers. Not: `u64`, `Uptr` and `Iptr`, which are whole, and floats. u32::MAX: the
            /// body reads its arguments itself (printf), not known.
            #[doc(hidden)]
            #[allow(non_upper_case_globals)]
            pub const #cut64_const: u32 = #cut64;
            /// The same function called from 64-bit code (Win64 convention): arguments in rcx,
            /// rdx, r8, r9 and then the stack, result in rax, the caller pops the arguments.
            /// Only when winapi is built with the x64 feature (64-bit programs).
            pub fn #wrapper64_name(ctx: &mut ::runtime::Context) -> ::runtime::Cont {
                use ::winapi::{ABIReturn, FromABIParam};
                use ::runtime::*;
                let sp = ::winapi::win64_home(ctx);
                #fetch_args64
                let winapi_lock = #enter;
                #faked_hook
                let trace = ::winapi::trace::get(&#trace_cache, file!());
                if matches!(trace, ::winapi::trace::Trace::Before) {
                    #trace
                }
                #set_ret64
                drop(winapi_lock);
                // An error the builtin set, to the TEB (gs:[68h]).
                ::winapi::last_error::flush_last_error(ctx);
                ctx.cpu64.regs.rsp += 8;
                ctx.indirect32(return_addr)
            }
        }
    }
    .into();
    //eprintln!("wrapper {}", wrapper);

    tokens.extend(out);
    tokens
}

#[proc_macro_derive(ABIEnum)]
pub fn abi_enum(item: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let enum_: syn::ItemEnum = syn::parse_macro_input!(item);

    let name = &enum_.ident;
    // If one of the values is negative, match using i32 instead of u32.
    let has_negative = enum_.variants.iter().any(|variant| {
        let num = &variant.discriminant.as_ref().unwrap().1;
        match num {
            syn::Expr::Unary(syn::ExprUnary {
                op: syn::UnOp::Neg(_),
                ..
            }) => true,
            _ => false,
        }
    });

    let matches = enum_.variants.iter().map(|variant| {
        let num = &variant.discriminant.as_ref().unwrap().1;
        let sym = &variant.ident;
        quote! {
            #num => #name::#sym,
        }
    });

    let get_value = if has_negative {
        quote!(let value = value as i32;)
    } else {
        quote!()
    };

    quote! {
        impl TryFrom<u32> for #name {
            type Error = u32;
            fn try_from(value: u32) -> Result<Self, Self::Error> {
                #get_value
                Ok(match value {
                    #(#matches)*
                    _ => return Err(value),
                })
            }
        }

        // No FromABIParam for the enum itself: a guest value outside it would have to panic
        // (issue 1600's class). An export takes `Result<#name, u32>` (dllexport.rs), which
        // gives the program's other values to the function to refuse or log.
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(src: &str) -> (u8, Option<usize>) {
        let f: ItemFn = syn::parse_str(src).unwrap();
        (
            classify(&f.sig, &f.block, false),
            ignores_args(&f.sig, &f.block),
        )
    }

    /// The shapes the IGNORES check sees (issues 114, 162): a constant after logging; the same
    /// behind an `if tracing() { log::info!(..) }` that shows the arguments; a void body that
    /// only forwards to another front; and what isn't one.
    #[test]
    fn ignores_shapes() {
        // Underscored arguments, a constant: as before.
        assert_eq!(
            kind("fn F(_ctx: &mut Context, _a: u32) -> u32 { note(\"F\"); S_OK }").0,
            stub_kind::IGNORES
        );
        // A trace block naming the arguments hides nothing now.
        let traced =
            "fn SetClipPlane(ctx: &mut Context, _this: u32, index: u32, plane: u32) -> u32 {
            note(\"IDirect3DDevice9::SetClipPlane\");
            if super::tracing() { log::info!(\"trace {} {}\", index, plane); }
            D3D_OK
        }";
        assert_eq!(kind(traced), (stub_kind::IGNORES, Some(0)));
        // An argument only logged, not used: ignored.
        assert_eq!(
            kind("fn F(_ctx: &mut Context, a: u32) -> u32 { log::warn!(\"{a}\"); 0 }").0,
            stub_kind::IGNORES
        );
        // A failure constant: IGNORES_FAILS.
        assert_eq!(kind("fn F(_ctx: &mut Context, a: u32) -> u32 { if tracing() { log::info!(\"{a}\") } E_NOTIMPL }").0, stub_kind::IGNORES_FAILS);
        // Forwarding only: silent on the fall-through path, counted after the branch.
        let fwd = "fn glRotatef(_ctx: &mut Context, a0: f32, a1: f32) {
            if crate::gl::active() { crate::gl::exports::glRotatef(_ctx, a0 as _, a1 as _); return; }
        }";
        assert_eq!(kind(fwd), (stub_kind::IGNORES, Some(1)));
        // Forwarding, then a reported gap: not silent.
        let fwd_faked = "fn glRotatef(_ctx: &mut Context, a0: f32) {
            if crate::gl::active() { crate::gl::exports::glRotatef(_ctx, a0); return; }
            crate::faked::faked!(\"opengl32\", \"glRotatef\");
        }";
        assert_eq!(kind(fwd_faked), (stub_kind::NONE, None));
        // Forwarding, then real work with the arguments: implemented.
        let fwd_work = "fn glScalef(ctx: &mut Context, x: f32) {
            if crate::gl::active() { crate::gl::exports::glScalef(ctx, x); return; }
            front(ctx).scale(x);
        }";
        assert_eq!(kind(fwd_work).0, stub_kind::NONE);
        // A call that uses an argument, a value computed from one, AddRef/Release: not ignored.
        assert_eq!(
            kind("fn F(ctx: &mut Context, a: u32) -> u32 { store(a); S_OK }").0,
            stub_kind::NONE
        );
        assert_eq!(
            kind("fn F(_ctx: &mut Context, a: u32) -> u32 { a + 1 }").0,
            stub_kind::NONE
        );
        assert_eq!(
            kind("fn Release(_ctx: &mut Context, this: u32) -> u32 { 0 }").0,
            stub_kind::NONE
        );
        // A call given the context does work (SwapBuffers' swap_buffers(ctx)).
        let swap = "fn SwapBuffers(ctx: &mut Context, hdc: u32) -> bool {
            if crate::gl::active() { crate::gl::exports::swap_buffers(ctx); return true; }
            crate::opengl32::swap_buffers(ctx);
            true
        }";
        assert_eq!(kind(swap).0, stub_kind::NONE);
        // ... unless every argument is `_`-named (the rule before): still counted.
        assert_eq!(
            kind("fn F(ctx: &mut Context, _a: u32) -> u32 { pump(ctx); S_OK }").0,
            stub_kind::IGNORES
        );
        // Honest failures: ignores-fails.
        assert_eq!(
            kind("fn bind(_ctx: &mut Context, s: u32) -> i32 { FAIL }").0,
            stub_kind::IGNORES_FAILS
        );
        assert_eq!(
            kind(
                "fn socket(_ctx: &mut Context, af: i32) -> u32 { fail(\"socket\"); INVALID_SOCKET }"
            )
            .0,
            stub_kind::IGNORES_FAILS
        );
        // Wine does nothing too, cited: not a gap.
        let noop = "fn Compact(_ctx: &mut Context, this: u32) -> u32 {
            crate::wine_noop!(\"dlls/ddraw/ddraw.c ddraw7_Compact\");
            log::trace!(\"{this:#x}\");
            DD_OK
        }";
        assert_eq!(kind(noop).0, stub_kind::NONE);
        let f = |src: &str| {
            let f: ItemFn = syn::parse_str(src).unwrap();
            wine_noop_cite(f.block.to_token_stream())
        };
        assert_eq!(
            f(noop).unwrap().unwrap(),
            "dlls/ddraw/ddraw.c ddraw7_Compact"
        );
        // Without a Wine file and function: an error.
        for bad in [
            "wine_noop!(\"Wine does nothing\")",
            "wine_noop!(\"dlls/ddraw\")",
            "wine_noop!()",
            "wine_noop!(x)",
        ] {
            let src = format!("fn F(_ctx: &mut Context, a: u32) -> u32 {{ {bad}; 0 }}");
            assert!(f(&src).unwrap().is_err(), "{bad} was accepted");
        }
        assert!(f("fn F(_ctx: &mut Context, a: u32) -> u32 { 0 }").is_none());
        // No arguments: nothing to ignore.
        assert_eq!(
            kind("fn F(_ctx: &mut Context) -> u32 { 0 }").0,
            stub_kind::NONE
        );
        // A trace block that does work isn't logging.
        assert_eq!(
            kind("fn F(ctx: &mut Context, a: u32) -> u32 { if tracing() { save(a); } 0 }").0,
            stub_kind::NONE
        );
    }

    /// The rule before trace blocks and forwards were set aside (main 5a4189f4): every argument
    /// `_`-named, the whole body a constant after logging macros and plain calls.
    fn old_rule(f: &ItemFn) -> bool {
        let names = arg_names(&f.sig);
        if names.is_empty()
            || !names.iter().all(|n| n.starts_with('_'))
            || matches!(f.sig.ident.to_string().as_str(), "AddRef" | "Release")
        {
            return false;
        }
        let Some((last, before)) = f.block.stmts.split_last() else {
            return false;
        };
        let constant = |e: &Expr| match e {
            Expr::Lit(_) => true,
            Expr::Path(p) => p.path.segments.last().is_some_and(|s| {
                s.ident
                    .to_string()
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            }),
            _ => false,
        };
        let ret = match last {
            Stmt::Expr(e, None) => constant(e),
            Stmt::Expr(Expr::Return(ExprReturn { expr: Some(e), .. }), _) => constant(e),
            _ => false,
        };
        ret && before.iter().all(|s| {
            matches!(
                s,
                Stmt::Macro(_) | Stmt::Expr(Expr::Macro(_), _) | Stmt::Expr(Expr::Call(_), Some(_))
            )
        })
    }

    fn dllexports<'a>(items: &'a [Item], path: &str, out: &mut Vec<(String, &'a ItemFn)>) {
        for item in items {
            match item {
                Item::Fn(f)
                    if f.attrs.iter().any(|a| {
                        a.path()
                            .segments
                            .last()
                            .is_some_and(|s| s.ident == "dllexport")
                            && !a.to_token_stream().to_string().contains("stub")
                    }) =>
                {
                    out.push((format!("{path}::{}", f.sig.ident), f))
                }
                Item::Mod(m) => {
                    if let Some((_, items)) = &m.content {
                        dllexports(items, &format!("{path}::{}", m.ident), out);
                    }
                }
                _ => {}
            }
        }
    }

    /// The builtins this check finds silent that the old rule didn't: `cargo test -p
    /// win32-derive newly_silent -- --ignored --nocapture` (reads win32/winapi/src).
    #[test]
    #[ignore]
    fn newly_silent() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../winapi/src");
        let mut files = vec![];
        let mut dirs = vec![std::path::PathBuf::from(root)];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    files.push(p);
                }
            }
        }
        files.sort();
        let mut n = 0;
        for p in files {
            let Ok(file) = syn::parse_file(&std::fs::read_to_string(&p).unwrap()) else {
                continue;
            };
            let rel = p.strip_prefix(root).unwrap().display().to_string();
            let mut fns = vec![];
            dllexports(&file.items, &rel, &mut fns);
            for (name, f) in fns {
                let k = classify(&f.sig, &f.block, false);
                if (k == stub_kind::IGNORES || k == stub_kind::IGNORES_FAILS) && !old_rule(f) {
                    let fwd = ignores_args(&f.sig, &f.block).is_some_and(|i| i > 0);
                    let kind = if k == stub_kind::IGNORES {
                        "ignores"
                    } else {
                        "ignores-fails"
                    };
                    println!(
                        "NEW {kind}{} {name}",
                        if fwd { " (after a forward)" } else { "" }
                    );
                    n += 1;
                }
            }
        }
        println!("newly silent: {n}");
        let mut noops = 0;
        // (Marked wine_noop!: cited no-ops, not counted.)
        let mut dirs = vec![std::path::PathBuf::from(root)];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    dirs.push(p);
                } else if let Ok(t) = std::fs::read_to_string(&p) {
                    noops += t
                        .lines()
                        .filter(|l| !l.trim_start().starts_with("//"))
                        .filter(|l| l.contains("wine_noop!(\"dlls/"))
                        .count();
                }
            }
        }
        println!("wine_noop-marked: {noops}");
    }
}
