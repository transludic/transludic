//! win32-extract <name>...: Rust declarations for Win32 functions and structs from
//! Windows.Win32.winmd, as a starting point for a winapi builtin.
//!
//! A generated function never has a todo body (it would end the program the first time a
//! game called it; tools/merge-fixes.sh's todo gate refuses them). Its body reports itself
//! through faked.rs and fails: E_NOTIMPL for an HRESULT, else `unimplemented_call!`
//! (ERROR_CALL_NOT_IMPLEMENTED and the type's zero). Above it, a
//! `// Wine: TODO cite dlls/<dll>/` marker, which the todo gate also refuses: replace it with
//! Wine's file and function (and Wine's error value) before the stub can land.
//!
//! A type this doesn't convert is an error naming it, and that item is left out (reported on
//! stderr; exit status 1).

use std::collections::{HashMap, HashSet};

use windows_metadata::MethodCallAttributes;

type Result<T> = std::result::Result<T, String>;

fn convert_typename(
    name: &windows_metadata::TypeName,
    ext: Option<windows_metadata::TypeName>,
) -> Result<String> {
    Ok(if *name == windows_metadata::TypeName::BOOL {
        "bool".into()
    } else if *name == windows_metadata::TypeName::PSTR {
        "u32 /* STR */".into()
    } else if *name == windows_metadata::TypeName::PWSTR {
        "u32 /* WSTR */".into()
    } else {
        match ext {
            Some(ext) if ext == windows_metadata::TypeName::Struct => name.name().to_string(),
            Some(ext) if ext == windows_metadata::TypeName::Enum => {
                format!("u32 /* {} */", name.name())
            }
            // e.g. WNDPROC
            Some(ext) if ext == windows_metadata::TypeName::Delegate => {
                format!("u32 /* {} */", name.name())
            }
            Some(ext) => {
                return Err(format!(
                    "type {} extends {}, which isn't converted (struct, enum or delegate only)",
                    name.name(),
                    ext.name()
                ));
            }
            None => name.name().to_string(),
        }
    })
}

fn convert_type(ty: &windows_metadata::Type) -> Result<String> {
    use windows_metadata::Type::*;
    let unsupported = |what: &str| Err(format!("type {what} ({ty:?}) isn't converted"));
    Ok(match ty {
        Void => "()".into(), // found in e.g void* params
        I8 => "i8".into(),
        U8 => "u8".into(),
        I16 => "i16".into(),
        U16 => "u16".into(),
        I32 => "i32".into(),
        U32 => "u32".into(),
        // (DWORDLONG/ULONGLONG and doubles: #[dllexport] reads them as 8 bytes, glOrtho's f64.)
        I64 => "i64".into(),
        U64 => "u64".into(),
        F32 => "f32".into(),
        F64 => "f64".into(),
        ISize => "i32".into(),
        USize => "u32".into(),
        Name(name) => convert_typename(name, None)?,
        Const(name) => convert_typename(name, None)?,
        TypeDef(type_def, generics) => {
            if !generics.is_empty() {
                return unsupported("a generic type definition");
            }
            convert_typename(&type_def.type_name(), type_def.extends())?
        }
        MutPtr(inner, depth) => {
            if *depth != 1 {
                // e.g. lplpFoo: a pointer to a pointer.
                return Err(format!(
                    "pointer of depth {depth} to {inner:?} isn't converted"
                ));
            }
            convert_type(inner)?
        }
        Win32Array(inner, len) => format!("[{}; {}]", convert_type(inner)?, len),
        Bool => return unsupported("Bool (WinRT)"),
        Char => return unsupported("Char (WinRT)"),
        String => return unsupported("String (WinRT HSTRING)"),
        Object => return unsupported("Object (WinRT IInspectable)"),
        GenericParam(_) => return unsupported("a generic parameter"),
        ConstPtr(_, _) => return unsupported("a const pointer"),
        WinrtArray(_) => return unsupported("a WinRT array"),
        WinrtArrayRef(_) => return unsupported("a WinRT array reference"),
        ConstRef(_) => return unsupported("a const reference"),
        PrimitiveOrEnum(_, _) => return unsupported("a primitive-or-enum"),
    })
}

/// The value a generated stub fails with, for a function returning `ret` (a converted type).
fn failure_value(ret: &str) -> &'static str {
    match ret.split_whitespace().next().unwrap_or("") {
        "bool" => "false",
        "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64" => "0",
        "f32" | "f64" => "0.0",
        // Handles and structs (HWND, HANDLE, RECT...): their zero.
        _ => "Default::default()",
    }
}

fn convert_method(method: &windows_metadata::MethodDef) -> Result<String> {
    use std::fmt::Write;
    let mut buf = String::new();

    let sig = method.signature(&[]);
    let name = method.name();
    // Wine's DLL directory: the module's name, lower case, without .dll.
    let module = method.module_name().to_ascii_lowercase();
    let dll = module.strip_suffix(".dll").unwrap_or(&module);

    // First param is possibly this pointer(?)
    let mut params = method.params().collect::<Vec<_>>();
    let types = &sig.params;
    if params.len() == types.len() + 1 && params[0].name() == "" {
        // ??
        params.remove(0);
    }
    if params.len() != types.len() {
        return Err(format!(
            "{name}: {} parameters but {} parameter types",
            params.len(),
            types.len()
        ));
    }
    let mut args = String::new();
    for (param, ty) in params.iter().zip(types) {
        let ty =
            convert_type(ty).map_err(|e| format!("{name}: parameter {}: {e}", param.name()))?;
        writeln!(&mut args, "    _{}: {ty},", param.name()).unwrap();
    }
    let ret = match &sig.return_type {
        windows_metadata::Type::Void => None,
        ty => Some(convert_type(ty).map_err(|e| format!("{name}: return type: {e}"))?),
    };
    let hresult = matches!(&sig.return_type, windows_metadata::Type::TypeDef(t, _)
        if t.name() == "HRESULT");

    writeln!(
        &mut buf,
        "// Wine: TODO cite dlls/{dll}/ (its {name}, and the error it returns)"
    )
    .unwrap();
    if sig.call_flags.contains(MethodCallAttributes::VARARG) {
        writeln!(&mut buf, "// XXX: cdecl").unwrap();
    }
    writeln!(&mut buf, "#[win32_derive::dllexport]").unwrap();
    writeln!(&mut buf, "pub fn {name}(").unwrap();
    writeln!(&mut buf, "    _ctx: &mut Context,").unwrap();
    if sig.call_flags.contains(MethodCallAttributes::HASTHIS) {
        writeln!(&mut buf, "    _this: u32,").unwrap();
    }
    buf.push_str(&args);
    match (&ret, hresult) {
        (None, _) => {
            writeln!(&mut buf, ") {{").unwrap();
            writeln!(
                &mut buf,
                "    crate::faked::faked!(\"{dll}\", \"{name}: not implemented (does nothing)\");"
            )
            .unwrap();
        }
        (Some(ret), true) => {
            writeln!(&mut buf, ") -> {ret} {{").unwrap();
            writeln!(
                &mut buf,
                "    crate::faked::faked!(\"{dll}\", \"{name}: not implemented (E_NOTIMPL)\");"
            )
            .unwrap();
            writeln!(&mut buf, "    0x8000_4001 // E_NOTIMPL").unwrap();
        }
        (Some(ret), false) => {
            writeln!(&mut buf, ") -> {ret} {{").unwrap();
            writeln!(
                &mut buf,
                "    unimplemented_call!(\"{name}\", {})",
                failure_value(ret)
            )
            .unwrap();
        }
    }
    writeln!(&mut buf, "}}").unwrap();
    Ok(buf)
}

fn convert_typedef(type_def: &windows_metadata::TypeDef) -> Result<String> {
    let mut out = format!("struct {name} {{\n", name = type_def.name());
    for f in type_def.fields() {
        let ty = convert_type(&f.ty(None))
            .map_err(|e| format!("{}.{}: {e}", type_def.name(), f.name()))?;
        out.push_str(&format!("    {name}: {ty},\n", name = f.name()));
    }
    out.push_str("}\n");
    Ok(out)
}

fn main() {
    let bytes = Vec::from(include_bytes!("../Windows.Win32.winmd"));

    let file = windows_metadata::File::new(bytes).expect("Invalid metadata");
    let reader = windows_metadata::Reader::new(vec![file]);

    let mut modules = HashMap::new();
    let search: HashSet<String> = HashSet::from_iter(std::env::args().skip(1));
    let mut failed = 0;
    let mut fail = |e: String| {
        eprintln!("win32-extract: {e} (left out)");
        failed += 1;
    };

    for item in reader.items() {
        match item {
            windows_metadata::Item::Type(type_def) => {
                if !search.contains(type_def.name()) {
                    continue;
                }
                match convert_typedef(&type_def) {
                    Ok(text) => println!("{text}"),
                    Err(e) => fail(e),
                }
            }
            windows_metadata::Item::Const(_field) => {
                //println!("f {n}", n = field.name());
            }
            windows_metadata::Item::Fn(method_def, _) => {
                if !search.contains(method_def.name()) {
                    continue;
                }
                let module = method_def.module_name();
                match convert_method(&method_def) {
                    Ok(body) => modules.entry(module).or_insert(vec![]).push(body),
                    Err(e) => fail(e),
                }
            }
        }
    }

    for (module, bodies) in &modules {
        println!("// {module}");
        for body in bodies {
            println!("{body}");
        }
    }
    if failed > 0 {
        std::process::exit(1);
    }
}
