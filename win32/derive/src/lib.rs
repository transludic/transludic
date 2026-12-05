use proc_macro::TokenStream;
use quote::*;
use syn::*;

/// `#[dllexport]`: a stdcall function (it pops its arguments). `#[dllexport(cdecl)]`: the
/// caller pops them (the C runtime's functions); only the 32-bit wrapper differs.
#[proc_macro_attribute]
pub fn dllexport(attr: TokenStream, mut tokens: TokenStream) -> TokenStream {
    let cdecl = match attr.to_string().trim() {
        "" => false,
        "cdecl" => true,
        other => panic!("dllexport: unknown option {other:?}"),
    };
    let input = tokens.clone();

    let func: ItemFn = syn::parse_macro_input!(input);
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

    let wrapper_name = format_ident!("{}_stdcall", name);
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
        static mut #trace_cache: Option<::winapi::trace::Trace> = None;
        #[allow(static_mut_refs)]
        pub fn #wrapper_name(ctx: &mut ::runtime::Context) -> ::runtime::Cont {
            use ::winapi::{ABIReturn, FromABIParam};
            use ::runtime::*;
            #fetch_args
            let trace = ::winapi::trace::get(unsafe { &mut #trace_cache }, file!());
            if matches!(trace, ::winapi::trace::Trace::Before) {
                #trace
            }
            #set_ret
            ctx.cpu.regs.esp += #pop32;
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
                let trace = ::winapi::trace::get(unsafe { &mut #trace_cache }, file!());
                if matches!(trace, ::winapi::trace::Trace::Before) {
                    #trace
                }
                #set_ret64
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
