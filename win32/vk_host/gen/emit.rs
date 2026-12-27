//! Writes the Rust. The parts: `vk` (types, constants, layout checks), `cmd` (each command's
//! number), `call` (the host's function through its slot), `api` (what a front end's exports call),
//! the tables, and the macro `for_each_command`.

use super::layout::{Shape, WIN64};
use super::registry::{Audience, Command, Field, Kind, Registry, Scalar, TypeRef};
use std::collections::BTreeMap;
use std::fmt::Write;

/// The commands with a function of their own in src/hooks.rs, called in place of the host's.
const HOOKS: [&str; 21] = [
    "vkCmdSetDepthBoundsTestEnable",
    "vkCmdSetDepthBoundsTestEnableEXT",
    "vkCreateDevice",
    "vkCreateGraphicsPipelines",
    "vkCreateInstance",
    "vkCreateShaderModule",
    "vkCreateShadersEXT",
    "vkDestroyDevice",
    "vkDestroyInstance",
    "vkEnumerateDeviceExtensionProperties",
    "vkEnumerateInstanceExtensionProperties",
    "vkEnumerateInstanceLayerProperties",
    "vkEnumerateInstanceVersion",
    "vkEnumeratePhysicalDeviceGroups",
    "vkEnumeratePhysicalDeviceGroupsKHR",
    "vkEnumeratePhysicalDevices",
    "vkGetDeviceProcAddr",
    "vkGetInstanceProcAddr",
    "vkGetPhysicalDeviceProperties",
    "vkGetPhysicalDeviceProperties2",
    "vkGetPhysicalDeviceProperties2KHR",
];

struct Emit<'a> {
    r: &'a Registry,
    out: String,
}

macro_rules! put {
    ($e:expr, $($arg:tt)*) => { writeln!($e.out, $($arg)*).expect("a String takes everything") };
}

fn ident(name: &str) -> String {
    match name {
        "type" => "r#type".into(),
        _ => name.into(),
    }
}

/// The parameters' names, as arguments.
fn args(c: &Command) -> String {
    let names: Vec<_> = c.params.iter().map(|p| ident(&p.name)).collect();
    names.join(", ")
}

impl Emit<'_> {
    fn ty(&self, t: &TypeRef) -> String {
        let one = t.pointers.iter().fold(self.base(&t.base), |s, constant| {
            format!("*{} {s}", if *constant { "const" } else { "mut" })
        });
        t.dims.iter().rev().fold(one, |s, n| format!("[{s}; {n}]"))
    }

    fn base(&self, name: &str) -> String {
        match &self.r.types[name] {
            Kind::Scalar(s) => match s {
                Scalar::Char => "c_char",
                Scalar::I8 => "i8",
                Scalar::U8 => "u8",
                Scalar::I16 => "i16",
                Scalar::U16 => "u16",
                Scalar::I32 => "i32",
                Scalar::U32 => "u32",
                Scalar::I64 => "i64",
                Scalar::U64 => "u64",
                Scalar::F32 => "f32",
                Scalar::F64 => "f64",
                Scalar::Size => "usize",
                Scalar::Pointer => "*mut c_void",
                Scalar::HostLong => "c_ulong",
            }
            .into(),
            Kind::Opaque => "c_void".into(),
            _ => name.into(),
        }
    }

    fn params(&self, c: &Command) -> String {
        let one = |p: &Field| format!("{}: {}", ident(&p.name), self.ty(&p.ty));
        c.params.iter().map(one).collect::<Vec<_>>().join(", ")
    }

    fn param_types(&self, c: &Command) -> Vec<String> {
        c.params.iter().map(|p| self.ty(&p.ty)).collect()
    }

    fn returns(&self, c: &Command) -> String {
        if c.ret.base == "void" && c.ret.pointers.is_empty() {
            return String::new();
        }
        format!(" -> {}", self.ty(&c.ret))
    }

    fn types(&mut self) {
        let r = self.r;
        put!(self, "pub mod vk {{");
        put!(self, "use core::ffi::{{c_char, c_ulong, c_void}};");
        for name in &r.used {
            match &r.types[name] {
                Kind::Scalar(_) | Kind::Opaque => {}
                Kind::External => unreachable!("{name} is used and can't be expressed"),
                Kind::Handle { dispatchable: true } => put!(self, "pub type {name} = *mut c_void;"),
                Kind::Handle { .. } => put!(self, "pub type {name} = u64;"),
                Kind::Enum { wide, flags } => {
                    let t = match (wide, flags) {
                        (true, _) => "u64",
                        (_, true) => "u32",
                        _ => "i32",
                    };
                    put!(self, "pub type {name} = {t};");
                }
                // Without its parameters: only a front end, which knows whose code it is, calls it.
                Kind::FuncPointer => put!(
                    self,
                    "pub type {name} = Option<unsafe extern \"system\" fn()>;"
                ),
                Kind::Alias(t) => {
                    let t = self.ty(t);
                    put!(self, "pub type {name} = {t};");
                }
                Kind::Struct(s) => {
                    let (Shape { size, align }, fields) = WIN64.place(r, s);
                    let word = if s.union { "union" } else { "struct" };
                    put!(self, "#[repr(C)]\n#[derive(Clone, Copy)]");
                    put!(self, "pub {word} {name} {{");
                    for f in &fields {
                        let ty = self.ty(&f.ty);
                        put!(self, "pub {}: {ty},", ident(&f.name));
                    }
                    put!(self, "}}\nconst _: () = {{");
                    put!(self, "assert!(size_of::<{name}>() == {size});");
                    put!(self, "assert!(align_of::<{name}>() == {align});");
                    for f in &fields {
                        let (field, at) = (ident(&f.name), f.offset);
                        put!(
                            self,
                            "assert!(core::mem::offset_of!({name}, {field}) == {at});"
                        );
                    }
                    put!(self, "}};");
                }
            }
        }
        for c in &r.constants {
            let ty = match r.types.get(&c.ty) {
                // Of an extension that is left out.
                Some(Kind::Enum { .. }) if !r.used.contains(&c.ty) => continue,
                Some(_) => self.base(&c.ty),
                None => panic!("vk.xml: {} is of the unknown type {}", c.name, c.ty),
            };
            put!(self, "pub const {}: {ty} = {};", c.name, c.value);
        }
        // As VK_MAKE_API_VERSION packs them.
        let ([variant, major, minor], last) = (r.header_complete, r.header_version);
        put!(
            self,
            "pub const VK_HEADER_VERSION_COMPLETE: u32 = ({variant} << 29) | ({major} << 22) | ({minor} << 12) | {last};"
        );
        put!(self, "}}");
    }

    fn commands(&mut self) {
        let r = self.r;
        let n = r.commands.len();
        put!(self, "pub mod cmd {{\nuse crate::Cmd;");
        for (i, name) in r.commands.keys().enumerate() {
            put!(self, "pub const {name}: Cmd = Cmd({i});");
        }
        put!(self, "}}");

        put!(self, "/// Sorted.\npub static NAMES: [&str; {n}] = [");
        for name in r.commands.keys() {
            put!(self, "\"{name}\",");
        }
        put!(self, "];");
        put!(
            self,
            "/// The host's functions; until one is found, a function that says so and fails."
        );
        put!(self, "pub static SLOTS: [AtomicPtr<()>; {n}] = [");
        for name in r.commands.keys() {
            put!(self, "AtomicPtr::new(missing::{name} as *mut ()),");
        }
        put!(self, "];");

        put!(self, "mod missing {{\nuse super::vk::*;");
        put!(self, "use core::ffi::{{c_char, c_ulong, c_void}};");
        for c in r.commands.values() {
            let params: Vec<_> = self
                .param_types(c)
                .iter()
                .map(|t| format!("_: {t}"))
                .collect();
            let ret = self.returns(c);
            let value = match (ret.as_str(), c.ret.base.as_str()) {
                ("", _) => "",
                (_, "VkResult") => "VK_ERROR_EXTENSION_NOT_PRESENT",
                (_, "PFN_vkVoidFunction") => "None",
                _ if c.ret.pointers.is_empty() => "0",
                _ => panic!("vk.xml: {} returns a pointer", c.name),
            };
            put!(
                self,
                "pub unsafe extern \"system\" fn {0}({1}){ret} {{ crate::loader::missing(super::cmd::{0}); {value} }}",
                c.name,
                params.join(", ")
            );
        }
        put!(self, "}}");

        put!(
            self,
            "/// The host's functions, straight through their slots.\npub mod call {{\nuse super::vk::*;"
        );
        put!(self, "use core::ffi::{{c_char, c_ulong, c_void}};");
        for (i, c) in r.commands.values().enumerate() {
            let (name, params, ret) = (&c.name, self.params(c), self.returns(c));
            put!(
                self,
                "#[inline(always)]\npub unsafe fn {name}({params}){ret} {{"
            );
            put!(self, "let f = super::SLOTS[{i}].load(super::Relaxed);");
            put!(
                self,
                "unsafe {{ core::mem::transmute::<*mut (), unsafe extern \"system\" fn({}){ret}>(f)({}) }}\n}}",
                self.param_types(c).join(", "),
                args(c)
            );
        }
        put!(self, "}}");
    }

    /// The marks: one method for each structure that can hold a function pointer, which every front
    /// end has to write, and a call of it wherever a command takes one.
    fn function_pointers(&mut self) {
        let r = self.r;
        let marked = r.function_pointer_structs();
        put!(
            self,
            "/// What a front end does with each structure that can hold a function of the program:\n\
             /// the pointer the host gets, or the error the command returns. Never called with null."
        );
        put!(self, "pub trait FunctionPointers {{");
        for name in &marked {
            put!(self, "/// # Safety\n/// `p` is the program's, and valid.");
            put!(
                self,
                "unsafe fn {name}(&self, cmd: Cmd, p: *const vk::{name}) -> Result<*const vk::{name}, vk::VkResult>;"
            );
        }
        put!(self, "}}");

        // Through a pNext chain: the command has to walk it, so it needs a hook.
        let mut chained: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for name in &marked {
            let Kind::Struct(s) = &r.types[name] else {
                continue;
            };
            for head in &s.extends {
                chained.entry(head).or_default().push(name);
            }
        }
        for c in r.commands.values() {
            for p in &c.params {
                if let Some(through) = chained.get(r.resolve(&p.ty.base).0) {
                    assert!(
                        HOOKS.contains(&c.name.as_str()),
                        "{} takes a structure whose pNext chain can hold {through:?}: it needs a \
                         hook that walks the chain (src/hooks.rs, HOOKS in gen/emit.rs)",
                        c.name
                    );
                }
            }
        }
        put!(
            self,
            "/// One structure of a pNext chain, by its type: the front end's say, if it can hold a function.\n\
             /// # Safety\n/// `p` is a structure that begins with sType."
        );
        put!(
            self,
            "pub unsafe fn chained_function_pointer<C: Caller>(caller: &C, cmd: Cmd, p: *const vk::VkBaseInStructure) -> Result<*const vk::VkBaseInStructure, vk::VkResult> {{"
        );
        put!(self, "unsafe {{ match (*p).sType {{");
        for name in &marked {
            let Kind::Struct(s) = &r.types[name] else {
                continue;
            };
            if s.extends.is_empty() {
                continue;
            }
            let ty = s.fields.first().and_then(|f| f.value.as_ref());
            let ty = ty.unwrap_or_else(|| panic!("vk.xml: {name} has no sType"));
            put!(
                self,
                "vk::{ty} => caller.{name}(cmd, p.cast()).map(|p| p.cast()),"
            );
        }
        put!(self, "_ => Ok(p),\n}} }}\n}}");

        put!(
            self,
            "/// What a front end's exports call: the hook or the host's function, after the front end's\n\
             /// say about allocators and callbacks.\npub mod api {{"
        );
        put!(self, "use super::vk::*;\nuse crate::Caller;");
        put!(self, "use core::ffi::{{c_char, c_ulong, c_void}};");
        for c in r.commands.values() {
            let (name, params, ret) = (&c.name, self.params(c), self.returns(c));
            put!(
                self,
                "#[inline(always)]\npub unsafe fn {name}<C: Caller>(caller: &C, {params}){ret} {{\nunsafe {{"
            );
            for p in &c.params {
                let base = r.resolve(&p.ty.base).0;
                if !marked.contains(base) {
                    continue;
                }
                let on_error = match c.ret.base.as_str() {
                    "VkResult" => "return e".to_string(),
                    // vkDestroy...: the object was made without it, or not at all.
                    _ => format!(
                        "{{ crate::loader::callbacks_ignored(super::cmd::{name}, \"{base}\", e); core::ptr::null() }}"
                    ),
                };
                put!(
                    self,
                    "let {0} = if {0}.is_null() {{ {0} }} else {{ match caller.{base}(super::cmd::{name}, {0}) {{ Ok(p) => p, Err(e) => {on_error} }} }};",
                    ident(&p.name)
                );
            }
            if HOOKS.contains(&name.as_str()) {
                put!(self, "crate::hooks::{name}(caller, {})", args(c));
            } else {
                put!(self, "let _ = caller;\nsuper::call::{name}({})", args(c));
            }
            put!(self, "}}\n}}");
        }
        put!(self, "}}");
        for h in HOOKS {
            assert!(r.commands.contains_key(h), "HOOKS names {h}, no command");
        }
    }

    fn tables(&mut self) {
        let r = self.r;
        let n = r.extensions.len();
        put!(
            self,
            "/// Sorted.\npub static EXTENSIONS: [Extension; {n}] = ["
        );
        for x in r.extensions.values() {
            let audience = match x.audience {
                Audience::All => "All",
                Audience::Host => "Host",
                Audience::Windows => "Windows",
            };
            put!(
                self,
                "Extension {{ name: \"{}\", audience: Audience::{audience}, instance: {} }},",
                x.name,
                x.instance
            );
        }
        put!(self, "];");
        put!(
            self,
            "/// In the registry and never offered: name and reason. Sorted."
        );
        let n = r.left_out.len();
        put!(self, "pub static LEFT_OUT: [(&str, &str); {n}] = [");
        for (name, why) in &r.left_out {
            put!(self, "({name:?}, {why:?}),");
        }
        put!(self, "];");

        let mut chain = BTreeMap::new();
        let mut features = BTreeMap::new();
        for name in &r.used {
            let Kind::Struct(s) = &r.types[name] else {
                continue;
            };
            if let Some(ty) = s.fields.first().and_then(|f| f.value.as_ref()) {
                let c = r.constants.iter().find(|c| c.name == *ty);
                let c = c.unwrap_or_else(|| panic!("vk.xml: {ty} has no value"));
                let value: i64 = c.value.parse().expect("an sType is a number");
                chain.insert(value, name);
                if s.extends.iter().any(|e| e == "VkPhysicalDeviceFeatures2") {
                    // Behind sType and pNext.
                    let fields = s.fields.get(2..).unwrap_or_default();
                    for f in fields {
                        let flag = f.ty.base == "VkBool32"
                            && f.ty.pointers.is_empty()
                            && f.ty.dims.is_empty();
                        assert!(flag, "vk.xml: {name}: {} is no VkBool32", f.name);
                    }
                    features.insert(value, fields);
                }
            }
        }
        put!(
            self,
            "/// The structures with an sType, sorted by it: name and size."
        );
        put!(
            self,
            "pub static CHAIN: [(vk::VkStructureType, &str, usize); {}] = [",
            chain.len()
        );
        for (value, name) in chain {
            put!(self, "({value}, \"{name}\", size_of::<vk::{name}>()),");
        }
        put!(self, "];");

        put!(
            self,
            "/// The structures of features, sorted by sType: all their fields, each a VkBool32, behind\n\
             /// sType and pNext."
        );
        put!(
            self,
            "pub static FEATURE_FIELDS: [(vk::VkStructureType, &[&str]); {}] = [",
            features.len()
        );
        for (value, fields) in features {
            let names: Vec<_> = fields.iter().map(|f| f.name.as_str()).collect();
            put!(self, "({value}, &{names:?}),");
        }
        put!(self, "];");

        let Kind::Struct(f) = &r.types["VkPhysicalDeviceFeatures"] else {
            panic!("vk.xml: no VkPhysicalDeviceFeatures")
        };
        let n = f.fields.len();
        put!(self, "/// VkPhysicalDeviceFeatures, field by field.");
        put!(self, "pub static FEATURES: [&str; {n}] = [");
        for f in &f.fields {
            put!(self, "\"{}\",", f.name);
        }
        put!(self, "];");
    }

    fn macros(&mut self) {
        put!(
            self,
            "/// Calls `$m!` once with every command: `name(parameter: type, ...) -> type, export;`, with\n\
             /// `lookup` in place of `export` if the loader library doesn't export it by name. `$m` needs\n\
             /// `use vk_host::vk::*` and core::ffi's c_char, c_ulong and c_void beside it."
        );
        put!(
            self,
            "#[macro_export]\nmacro_rules! for_each_command {{ ($m:ident) => {{ $m! {{"
        );
        for c in self.r.commands.values() {
            let place = if c.exported { "export" } else { "lookup" };
            let ret = match self.returns(c) {
                r if r.is_empty() => " -> ()".into(),
                r => r,
            };
            put!(self, "{}({}){ret}, {place};", c.name, self.params(c));
        }
        put!(self, "}} }} }}");
    }
}

pub fn emit(r: &Registry) -> String {
    let mut e = Emit {
        r,
        out: "// Generated from vk.xml by gen/emit.rs.\n".into(),
    };
    put!(e, "use crate::{{Audience, Caller, Cmd, Extension}};");
    put!(
        e,
        "use core::sync::atomic::{{AtomicPtr, Ordering::Relaxed}};"
    );
    e.types();
    e.commands();
    e.function_pointers();
    e.tables();
    e.macros();
    e.out
}
