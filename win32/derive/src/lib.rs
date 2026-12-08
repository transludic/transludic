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

/// Whether a builtin accepts its arguments and ignores them all: it has at least one besides
/// the context (`this` counts: a method that ignores its object), each named `_...`, and its body is a constant (a literal or a
/// constant's path) after nothing but logging and counting calls. DirectSound 3D's methods
/// were such (`note(..); S_OK`): Blood Money's sound effects asked for 3D attenuation, got
/// S_OK, and played at full volume.
fn ignores_args(sig: &Signature, block: &Block) -> bool {
    let names: Vec<String> = sig
        .inputs
        .iter()
        .skip(1)
        .filter_map(|a| match a {
            FnArg::Typed(t) => match t.pat.as_ref() {
                Pat::Ident(i) => Some(i.ident.to_string()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    // AddRef and Release of an object that isn't counted are right to ignore it.
    let name = sig.ident.to_string();
    if names.is_empty()
        || !names.iter().all(|n| n.starts_with('_'))
        || matches!(name.as_str(), "AddRef" | "Release")
    {
        return false;
    }
    let Some((last, before)) = block.stmts.split_last() else {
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
    // Before it: logging macros and plain function calls (`note("...")`) only.
    ret && before.iter().all(|s| match s {
        Stmt::Macro(_) => true,
        Stmt::Expr(Expr::Macro(_), _) => true,
        Stmt::Expr(Expr::Call(_), Some(_)) => true,
        _ => false,
    })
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
            id.starts_with("E_") || id.contains("ERR")
        }),
        _ => false,
    }
}

/// The name of a macro invocation statement or expression (`todo` for `todo!()`), if `stmt`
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
    } else if ignores_args(sig, block) {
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
#[proc_macro_attribute]
pub fn dllexport(attr: TokenStream, mut tokens: TokenStream) -> TokenStream {
    let mut cdecl = false;
    let mut explicit_stub = false;
    for opt in attr.to_string().split(',').map(str::trim) {
        match opt {
            "" => {}
            "cdecl" => cdecl = true,
            "stub" => explicit_stub = true,
            other => panic!("dllexport: unknown option {other:?}"),
        }
    }
    let input = tokens.clone();

    let func: ItemFn = syn::parse_macro_input!(input);
    let stub_kind = classify(&func.sig, &func.block, explicit_stub);
    let stub_const = format_ident!("{}_STUB", func.sig.ident);
    let name = func.sig.ident;
    let mut args = Vec::new();
    let return_addr = format_ident!("return_addr");
    let u32_ty = syn::parse::<syn::Type>(quote!(u32).into()).unwrap();
    args.push((&return_addr, &u32_ty));
    for arg in func.sig.inputs.iter().skip(1) {
        let FnArg::Typed(arg) = arg else {
            unimplemented!()
        };
        let Pat::Ident(name) = arg.pat.as_ref() else {
            unimplemented!()
        };
        args.push((&name.ident, &*arg.ty));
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
                // The low half of the slot: 32-bit values, and addresses (below 4 GB).
                fetch_args64.push(quote! {
                    let #arg = <#ty>::from_abi(ctx.memory.read::<u32>(sp + #offset64));
                });
                stack_bytes += 4;
            }
        }
        quote!(#(#v)*)
    };
    let fetch_args64 = quote!(#(#fetch_args64)*);
    // The 32-bit wrapper pops the return address, and for stdcall the arguments too.
    let pop32 = if cdecl { 4 } else { stack_bytes };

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
    // A stub builtin (explicit, or one that ignores its arguments) counts its calls in winapi's
    // registry of faked features (faked.rs).
    let faked_hook = match stub_kind {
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
        static mut #trace_cache: Option<::winapi::trace::Trace> = None;
        /// The builtin's name, for the test bots' thread report (winapi bot.rs `threads`).
        #[allow(non_upper_case_globals)]
        static #call_name: &str = concat!(module_path!(), "::", stringify!(#name));
        #[allow(static_mut_refs)]
        pub fn #wrapper_name(ctx: &mut ::runtime::Context) -> ::runtime::Cont {
            use ::winapi::{ABIReturn, FromABIParam};
            use ::runtime::*;
            #fetch_args
            // THESEUS_THREADS=parallel: winapi's lock, held until the builtin returns.
            let winapi_lock = ::winapi::gil::enter(#name_lit);
            ::winapi::trace::note_call(ctx.thread_id, #name_lit, if return_addr == RETURN_FROM_X86_ADDR32 { ctx.cpu.regs.eip_context } else { return_addr });
            #faked_hook
            let trace = ::winapi::trace::get(unsafe { &mut #trace_cache }, file!());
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
            ctx.indirect32(return_addr)
        }

        ::winapi::__win64! {
            /// The same function called from 64-bit code (Win64 convention): arguments in rcx,
            /// rdx, r8, r9 and then the stack, result in rax, the caller pops the arguments.
            /// Only when winapi is built with the x64 feature (64-bit programs).
            #[allow(static_mut_refs)]
            pub fn #wrapper64_name(ctx: &mut ::runtime::Context) -> ::runtime::Cont {
                use ::winapi::{ABIReturn, FromABIParam};
                use ::runtime::*;
                let sp = ::winapi::win64_home(ctx);
                #fetch_args64
                let winapi_lock = ::winapi::gil::enter(#name_lit);
                #faked_hook
                let trace = ::winapi::trace::get(unsafe { &mut #trace_cache }, file!());
                if matches!(trace, ::winapi::trace::Trace::Before) {
                    #trace
                }
                #set_ret64
                drop(winapi_lock);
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

        impl ::winapi::FromABIParam for #name {
            #[allow(unused)]
            fn from_abi(value: u32) -> Self {
                #name::try_from(value).unwrap()
            }
        }
    }
    .into()
}
