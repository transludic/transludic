//! What the generator needs of vk.xml: the API "vulkan" (Vulkan SC left out), with every extension
//! whose types it can express. An extension it can't express (its types come from a header outside
//! the registry) is left out whole, so no program is told of it.

use super::xml::{Element, Node};
use std::collections::{BTreeMap, BTreeSet};

/// Extensions of a host window system or of a non-Windows driver stack: used by this crate itself,
/// and offered only to native programs.
const HOST_PLATFORMS: [&str; 3] = ["xlib", "wayland", "metal"];
const HOST_EXTENSIONS: [&str; 16] = [
    // Marked "provisional" in the registry, yet needed on every driver that offers it.
    "VK_KHR_portability_subset",
    "VK_KHR_portability_enumeration",
    // Takes the entry point of a driver the program loaded itself: a Windows program's isn't ours.
    "VK_LUNARG_direct_driver_loading",
    // File descriptors and Linux's DRM.
    "VK_KHR_external_memory_fd",
    "VK_KHR_external_semaphore_fd",
    "VK_KHR_external_fence_fd",
    "VK_EXT_external_memory_dma_buf",
    "VK_EXT_image_drm_format_modifier",
    "VK_EXT_physical_device_drm",
    "VK_EXT_acquire_drm_display",
    // A whole screen taken from the window system: the host's screen isn't the program's to take.
    "VK_KHR_display",
    "VK_KHR_display_swapchain",
    "VK_KHR_get_display_properties2",
    "VK_EXT_direct_mode_display",
    "VK_EXT_display_surface_counter",
    "VK_EXT_display_control",
];
/// The one Windows extension offered. The others pass HANDLEs and names of Windows kernel objects,
/// which no host driver takes.
const WINDOWS_EXTENSION: &str = "VK_KHR_win32_surface";

/// Extensions whose functions the loader library exports by name, like the core's: the window
/// system's. tests/layout.rs compares the result with the installed loader's symbols.
const EXPORTED_EXTENSIONS: [&str; 10] = [
    "VK_KHR_surface",
    "VK_KHR_swapchain",
    "VK_KHR_display",
    "VK_KHR_display_swapchain",
    "VK_KHR_get_surface_capabilities2",
    "VK_KHR_get_display_properties2",
    "VK_KHR_xlib_surface",
    "VK_KHR_wayland_surface",
    "VK_KHR_win32_surface",
    "VK_EXT_headless_surface",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scalar {
    Char,
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    Size,
    /// A pointer whose target nobody looks at.
    Pointer,
    /// X11's `unsigned long`; host structures only.
    HostLong,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Scalar(Scalar),
    /// Only ever behind a pointer: void, Display, CAMetalLayer.
    Opaque,
    Handle {
        dispatchable: bool,
    },
    Enum {
        wide: bool,
        flags: bool,
    },
    Struct(Struct),
    FuncPointer,
    Alias(TypeRef),
    /// Needs a header that isn't here: whatever uses it can't be expressed.
    External,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeRef {
    pub base: String,
    /// One entry a `*`, innermost first: is what it points to const?
    pub pointers: Vec<bool>,
    /// C order: `[3][4]` is [3, 4].
    pub dims: Vec<u64>,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub ty: TypeRef,
    pub bits: Option<u32>,
    /// The one value allowed: a structure's sType.
    pub value: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Struct {
    pub union: bool,
    pub fields: Vec<Field>,
    /// The structures whose pNext chain may hold this one.
    pub extends: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Command {
    pub name: String,
    pub ret: TypeRef,
    pub params: Vec<Field>,
    pub exported: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    All,
    /// Native programs and this crate itself.
    Host,
    /// Windows programs.
    Windows,
}

#[derive(Clone, Debug)]
pub struct Extension {
    pub name: String,
    pub audience: Audience,
    pub instance: bool,
}

#[derive(Clone, Debug)]
pub struct Constant {
    pub name: String,
    /// The enumeration it belongs to, or a C integer or float type.
    pub ty: String,
    /// A Rust expression.
    pub value: String,
}

#[derive(Default)]
pub struct Registry {
    /// Every type of the API, usable or not.
    pub types: BTreeMap<String, Kind>,
    /// The types the core and the offered extensions use.
    pub used: BTreeSet<String>,
    pub commands: BTreeMap<String, Command>,
    pub extensions: BTreeMap<String, Extension>,
    /// Extensions of the API left out, with the reason.
    pub left_out: BTreeMap<String, String>,
    pub constants: Vec<Constant>,
    /// VK_HEADER_VERSION.
    pub header_version: u32,
    /// Variant, major and minor of VK_HEADER_VERSION_COMPLETE.
    pub header_complete: [u32; 3],
    sizes: BTreeMap<String, u64>,
}

fn for_vulkan(list: Option<&str>) -> bool {
    list.is_none_or(|l| l.split(',').any(|a| a == "vulkan"))
}

fn names(list: Option<&str>) -> Vec<String> {
    list.map(|l| l.split(',').map(str::to_string).collect())
        .unwrap_or_default()
}

fn api_children<'a>(e: &'a Element, name: &'a str) -> impl Iterator<Item = &'a Element> {
    e.named(name).filter(|c| for_vulkan(c.attr("api")))
}

/// A number of the registry: decimal, 0x hexadecimal, or the C forms (~0U), (~1U), (~0ULL), 1000.0F.
fn rust_number(v: &str, float: bool) -> String {
    let t = v.trim_matches(['(', ')']).trim_end_matches(['U', 'L', 'F']);
    if float {
        return t.to_string();
    }
    match t.strip_prefix('~') {
        Some(n) => format!("!{n}"),
        None => v.trim_end_matches(['U', 'L']).to_string(),
    }
}

fn int(v: &str) -> i64 {
    let r = match v.strip_prefix("0x") {
        Some(h) => i64::from_str_radix(h, 16),
        None => v.parse(),
    };
    r.unwrap_or_else(|_| panic!("vk.xml: {v:?} is not a number"))
}

impl Registry {
    pub fn read(root: &Element) -> Registry {
        let mut r = Registry::default();
        r.read_sizes(root);
        let types = root.named("types").next().expect("vk.xml: no <types>");
        for t in api_children(types, "type") {
            r.read_type(t);
        }
        // <enums type="bitmask" bitwidth="64"> says which flag types are wide.
        for e in root.named("enums") {
            let (Some(name), Some(kind)) = (e.attr("name"), e.attr("type")) else {
                continue;
            };
            let wide = e.attr("bitwidth") == Some("64");
            let flags = kind == "bitmask";
            if let Some(Kind::Enum { .. }) = r.types.get(name) {
                r.types.insert(name.into(), Kind::Enum { wide, flags });
            }
        }

        let mut all = BTreeMap::new();
        let mut aliases = Vec::new();
        let commands = root
            .named("commands")
            .next()
            .expect("vk.xml: no <commands>");
        for c in api_children(commands, "command") {
            if let (Some(name), Some(target)) = (c.attr("name"), c.attr("alias")) {
                aliases.push((name.to_string(), target.to_string()));
                continue;
            }
            let c = r.read_command(c);
            all.insert(c.name.clone(), c);
        }
        for (name, target) in aliases {
            let mut c = Command::clone(&all[&target]);
            c.name = name.clone();
            all.insert(name, c);
        }

        let mut seen = BTreeSet::new();
        r.read_enums(root, &mut seen);
        for f in root.named("feature").filter(|f| for_vulkan(f.attr("api"))) {
            for req in api_children(f, "require") {
                for t in api_children(req, "type") {
                    let name = t.attr("name").expect("vk.xml: a required type has no name");
                    // Headers and macros are listed as types too.
                    if r.is_type(name)
                        && let Err(why) = r.reach(name)
                    {
                        panic!("vk.xml: the core's {name} can't be expressed: {why}");
                    }
                }
                for c in api_children(req, "command") {
                    let name = c.attr("name").expect("vk.xml: a command without a name");
                    let mut c = Command::clone(&all[name]);
                    if let Err(why) = r.command_reaches(&c) {
                        panic!("vk.xml: the core's {name} can't be expressed: {why}");
                    }
                    c.exported = true;
                    r.commands.insert(name.into(), c);
                }
                r.read_added_enums(req, 0, &mut seen);
            }
        }
        for list in root.named("extensions") {
            for x in list.named("extension") {
                r.read_extension(x, &all, &mut seen);
            }
        }
        for n in HOST_EXTENSIONS {
            let known = r.extensions.contains_key(n) || r.left_out.contains_key(n);
            assert!(known, "HOST_EXTENSIONS names {n}, which vk.xml doesn't");
        }
        r
    }

    fn read_sizes(&mut self, root: &Element) {
        for e in root.named("enums").filter(|e| e.attr("type").is_none()) {
            for c in e.named("enum") {
                let name = c.attr("name").expect("vk.xml: a constant without a name");
                if let Some(alias) = c.attr("alias") {
                    let same = self.constants.iter().find(|k| k.name == alias);
                    let mut k = same.expect("vk.xml: alias of a later constant").clone();
                    k.name = name.into();
                    self.constants.push(k);
                    if let Some(&n) = self.sizes.get(alias) {
                        self.sizes.insert(name.into(), n);
                    }
                    continue;
                }
                let (Some(ty), Some(v)) = (c.attr("type"), c.attr("value")) else {
                    panic!("vk.xml: constant {name} has no type or value")
                };
                if let Ok(n) = v.parse() {
                    self.sizes.insert(name.into(), n);
                }
                self.constants.push(Constant {
                    name: name.into(),
                    ty: ty.into(),
                    value: rust_number(v, ty == "float"),
                });
            }
        }
    }

    fn read_type(&mut self, t: &Element) {
        let name = t.attr("name").map(str::to_string);
        let name = name.or_else(|| t.child_text("name"));
        let Some(name) = name else { return };
        if let Some(target) = t.attr("alias") {
            let ty = TypeRef {
                base: target.into(),
                pointers: vec![],
                dims: vec![],
            };
            self.types.insert(name, Kind::Alias(ty));
            return;
        }
        let kind = match t.attr("category") {
            None => match name.as_str() {
                "void" | "Display" | "wl_display" | "wl_surface" => Kind::Opaque,
                "char" => Kind::Scalar(Scalar::Char),
                "float" => Kind::Scalar(Scalar::F32),
                "double" => Kind::Scalar(Scalar::F64),
                "int8_t" => Kind::Scalar(Scalar::I8),
                "uint8_t" => Kind::Scalar(Scalar::U8),
                "int16_t" => Kind::Scalar(Scalar::I16),
                "uint16_t" => Kind::Scalar(Scalar::U16),
                "int32_t" | "int" => Kind::Scalar(Scalar::I32),
                "uint32_t" => Kind::Scalar(Scalar::U32),
                "int64_t" => Kind::Scalar(Scalar::I64),
                "uint64_t" => Kind::Scalar(Scalar::U64),
                "size_t" => Kind::Scalar(Scalar::Size),
                "HWND" | "HINSTANCE" => Kind::Scalar(Scalar::Pointer),
                "Window" | "VisualID" => Kind::Scalar(Scalar::HostLong),
                _ => Kind::External,
            },
            // `typedef struct __IOSurface* IOSurfaceRef` names no type of the registry.
            Some("basetype" | "bitmask")
                if t.text().trim_start().starts_with("typedef") && t.named("type").count() == 1 =>
            {
                Kind::Alias(self.declaration(t).ty)
            }
            // An Objective-C class behind an #ifdef.
            Some("basetype") if name == "CAMetalLayer" => Kind::Opaque,
            Some("basetype") => Kind::External,
            Some("handle") => Kind::Handle {
                dispatchable: t.child_text("type").as_deref() == Some("VK_DEFINE_HANDLE"),
            },
            Some("enum") => Kind::Enum {
                wide: false,
                flags: name.contains("FlagBits"),
            },
            Some("funcpointer") => Kind::FuncPointer,
            Some(c @ ("struct" | "union")) => Kind::Struct(Struct {
                union: c == "union",
                fields: api_children(t, "member")
                    .map(|m| self.declaration(m))
                    .collect(),
                extends: names(t.attr("structextends")),
            }),
            Some("include") => return,
            Some("define") => {
                if name == "VK_HEADER_VERSION" {
                    let v = t.text();
                    let v = v.split_whitespace().last().map(int);
                    self.header_version = v.expect("vk.xml: no VK_HEADER_VERSION") as u32;
                }
                if name == "VK_HEADER_VERSION_COMPLETE" {
                    // VK_MAKE_API_VERSION(0, 1, 3, VK_HEADER_VERSION)
                    let v = t.text();
                    let (_, v) = v.rsplit_once('(').expect("vk.xml: no version in a define");
                    let mut v = v.split(',').map(|n| n.trim());
                    self.header_complete = [(); 3]
                        .map(|()| int(v.next().expect("vk.xml: a version has four parts")) as u32);
                }
                return;
            }
            Some(c) => panic!("vk.xml: type {name} has the unknown category {c:?}"),
        };
        self.types.insert(name, kind);
    }

    /// `const <type>char</type>* const* <name>x</name>[<enum>N</enum>]`, or `<name>x</name>:24`.
    fn declaration(&self, e: &Element) -> Field {
        let (mut before, mut between, mut after) = (String::new(), String::new(), String::new());
        let (mut base, mut name) = (None, None);
        for c in &e.children {
            let place = match (&base, &name) {
                (None, _) => &mut before,
                (_, None) => &mut between,
                _ => &mut after,
            };
            match c {
                Node::Text(t) => place.push_str(t),
                Node::Element(c) => match c.name.as_str() {
                    "type" if base.is_none() => base = Some(c.text()),
                    "name" => name = Some(c.text()),
                    "enum" => place.push_str(&self.size(&c.text()).to_string()),
                    "comment" => {}
                    other => panic!("vk.xml: <{other}> in the declaration {:?}", e.text()),
                },
            }
        }
        let (Some(base), Some(name)) = (base, name) else {
            panic!("vk.xml: {:?} is not a declaration", e.text())
        };
        let mut pointers = Vec::new();
        let mut constant = before.contains("const");
        for (i, part) in between.split('*').enumerate() {
            if i > 0 {
                pointers.push(constant);
                constant = false;
            }
            constant |= part.contains("const");
        }
        let after = after.trim().trim_end_matches(';').trim();
        let mut dims = Vec::new();
        let mut bits = None;
        if let Some(b) = after.strip_prefix(':') {
            bits = Some(int(b.trim()) as u32);
        } else if !after.is_empty() {
            for d in after.split('[').skip(1) {
                dims.push(int(d.trim().trim_end_matches(']')) as u64);
            }
            assert!(!dims.is_empty(), "vk.xml: {name}{after} not understood");
        }
        Field {
            name,
            ty: TypeRef {
                base,
                pointers,
                dims,
            },
            bits,
            value: e.attr("values").map(str::to_string),
        }
    }

    fn size(&self, name: &str) -> u64 {
        let n = self.sizes.get(name);
        *n.unwrap_or_else(|| panic!("vk.xml: {name} is not a known array size"))
    }

    fn read_command(&self, c: &Element) -> Command {
        let proto = c.named("proto").next();
        let proto = self.declaration(proto.expect("vk.xml: a command without <proto>"));
        let params = api_children(c, "param").map(|p| {
            let constant = p.text().trim_start().starts_with("const");
            let mut p = self.declaration(p);
            // C passes an array as a pointer to its element.
            if !p.ty.dims.is_empty() {
                let name = &p.name;
                assert!(p.ty.dims.len() == 1, "vk.xml: {name} is an array of arrays");
                p.ty.dims.clear();
                p.ty.pointers.push(constant);
            }
            p
        });
        Command {
            name: proto.name,
            ret: proto.ty,
            params: params.collect(),
            exported: false,
        }
    }

    fn is_type(&self, name: &str) -> bool {
        self.types.contains_key(name)
    }

    /// Marks a type and all it refers to as used, or says why it can't be expressed.
    fn reach(&mut self, name: &str) -> Result<(), String> {
        let mut found = BTreeSet::new();
        self.collect(name, &mut found)?;
        self.used.append(&mut found);
        Ok(())
    }

    fn collect(&self, name: &str, found: &mut BTreeSet<String>) -> Result<(), String> {
        if self.used.contains(name) || !found.insert(name.to_string()) {
            return Ok(());
        }
        let kind = self.types.get(name);
        match kind.unwrap_or_else(|| panic!("vk.xml: no type {name}")) {
            Kind::External => Err(format!("{name} is not in the registry")),
            Kind::Alias(t) => self.collect(&t.base, found),
            Kind::Struct(s) => s
                .fields
                .iter()
                .try_for_each(|f| self.collect(&f.ty.base, found)),
            _ => Ok(()),
        }
    }

    fn command_reaches(&mut self, c: &Command) -> Result<(), String> {
        self.reach(&c.ret.base)?;
        c.params.iter().try_for_each(|p| self.reach(&p.ty.base))
    }

    fn read_extension(
        &mut self,
        x: &Element,
        all: &BTreeMap<String, Command>,
        seen: &mut BTreeSet<String>,
    ) {
        if x.attr("supported").is_none() || !for_vulkan(x.attr("supported")) {
            return;
        }
        let name = x.attr("name").expect("vk.xml: an extension without a name");
        let audience = match x.attr("platform") {
            _ if name == WINDOWS_EXTENSION => Audience::Windows,
            _ if HOST_EXTENSIONS.contains(&name) => Audience::Host,
            Some(p) if HOST_PLATFORMS.contains(&p) => Audience::Host,
            Some(p) => {
                self.left_out.insert(name.into(), format!("platform {p}"));
                return;
            }
            None => Audience::All,
        };
        let used = self.used.clone();
        let mut commands = Vec::new();
        let mut result = Ok(());
        for req in api_children(x, "require") {
            for t in api_children(req, "type") {
                let t = t.attr("name").expect("vk.xml: a required type has no name");
                if self.is_type(t) {
                    result = result.and_then(|()| self.reach(t));
                }
            }
            for c in api_children(req, "command") {
                let c = c.attr("name").expect("vk.xml: a command without a name");
                let mut c = Command::clone(&all[c]);
                result = result.and_then(|()| self.command_reaches(&c));
                c.exported = EXPORTED_EXTENSIONS.contains(&name);
                commands.push(c);
            }
        }
        if let Err(why) = result {
            self.used = used;
            self.left_out.insert(name.into(), why);
            return;
        }
        // The same function can come with several extensions, and with the core.
        for mut c in commands {
            c.exported |= self.commands.get(&c.name).is_some_and(|c| c.exported);
            self.commands.insert(c.name.clone(), c);
        }
        let number = int(x
            .attr("number")
            .expect("vk.xml: an extension has no number"));
        for req in api_children(x, "require") {
            self.read_added_enums(req, number, seen);
        }
        self.extensions.insert(
            name.into(),
            Extension {
                name: name.into(),
                audience,
                instance: x.attr("type") == Some("instance"),
            },
        );
    }

    fn read_enums(&mut self, root: &Element, seen: &mut BTreeSet<String>) {
        for e in root.named("enums").filter(|e| e.attr("type").is_some()) {
            let ty = e.attr("name").expect("vk.xml: <enums> without a name");
            for c in api_children(e, "enum") {
                self.read_enum(c, ty, 0, seen);
            }
        }
    }

    fn read_added_enums(&mut self, req: &Element, number: i64, seen: &mut BTreeSet<String>) {
        for c in api_children(req, "enum") {
            if let Some(ty) = c.attr("extends") {
                self.read_enum(c, ty, number, seen);
            }
        }
    }

    /// The four ways a value is written: value, bitpos, offset from the extension's number, alias.
    fn read_enum(&mut self, c: &Element, ty: &str, number: i64, seen: &mut BTreeSet<String>) {
        let name = c.attr("name");
        let name = name.expect("vk.xml: an enum value without a name");
        let value = if let Some(v) = c.attr("value") {
            v.to_string()
        } else if let Some(b) = c.attr("bitpos") {
            format!("1 << {b}")
        } else if let Some(a) = c.attr("alias") {
            a.to_string()
        } else if let Some(o) = c.attr("offset") {
            // "Assigning Enumerant Values" in the Vulkan style guide.
            let number = c.attr("extnumber").map_or(number, int);
            let v = 1_000_000_000 + (number - 1) * 1000 + int(o);
            let sign = if c.attr("dir").is_some() { -1 } else { 1 };
            (sign * v).to_string()
        } else {
            panic!("vk.xml: {name} has no value")
        };
        if seen.insert(name.to_string()) {
            self.constants.push(Constant {
                name: name.into(),
                ty: ty.into(),
                value,
            });
        }
    }

    /// Follows aliases to the type itself.
    pub fn resolve<'a>(&'a self, name: &'a str) -> (&'a str, &'a Kind) {
        match &self.types[name] {
            Kind::Alias(t) if t.pointers.is_empty() && t.dims.is_empty() => self.resolve(&t.base),
            k => (name, k),
        }
    }

    /// The used structures through which a program can hand over a function pointer: those that hold
    /// one, and those that hold or point to such a structure.
    pub fn function_pointer_structs(&self) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        loop {
            let before = found.len();
            for name in &self.used {
                let Kind::Struct(s) = &self.types[name] else {
                    continue;
                };
                let holds = s.fields.iter().any(|f| {
                    let (base, kind) = self.resolve(&f.ty.base);
                    matches!(kind, Kind::FuncPointer) || found.contains(base)
                });
                if holds {
                    found.insert(name.clone());
                }
            }
            if found.len() == before {
                return found;
            }
        }
    }
}
