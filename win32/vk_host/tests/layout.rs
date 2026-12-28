//! The generator's numbers against the Vulkan headers of the same version, as clang reads them for
//! 64-bit Windows, 32-bit Windows and this machine; the types of members, parameters and results; its list of exported functions against the
//! installed loader; its list of structures with function pointers against one made by hand.
//! Needs clang and the packages libvulkan-dev and libvulkan1.
#![cfg(target_os = "linux")]

#[path = "../gen/mod.rs"]
#[allow(dead_code)]
mod generator;

use generator::layout::{Target, WIN32, WIN64};
use generator::registry::{Kind, Registry, TypeRef};
use std::fmt::Write;
use std::process::Command;

fn registry() -> Registry {
    Registry::read(&generator::xml::parse(include_str!("../vk.xml")))
}

/// What the headers want from the window systems' own.
const PROLOGUE: &str = r#"
#include <stddef.h>
#include <stdint.h>
typedef void *HWND, *HINSTANCE, *HMONITOR, *HANDLE;
typedef uint32_t DWORD;
typedef const uint16_t *LPCWSTR;
typedef struct SECURITY_ATTRIBUTES SECURITY_ATTRIBUTES;
typedef struct Display Display;
typedef uintptr_t Window, VisualID;
#define VK_ENABLE_BETA_EXTENSIONS
#include <vulkan/vulkan_core.h>
#include <vulkan/vulkan_beta.h>
#include <vulkan/vulkan_win32.h>
#include <vulkan/vulkan_xlib.h>
#include <vulkan/vulkan_wayland.h>
#include <vulkan/vulkan_metal.h>
"#;

/// The checks as C, and how many there are.
fn checks(r: &Registry, target: Target) -> (String, usize) {
    let mut c = PROLOGUE.to_string();
    let mut n = 0;
    let mut check = |what: String, value: String| {
        writeln!(c, "_Static_assert({what} == {value}, \"{what}\");").unwrap();
        n += 1;
    };
    check("VK_HEADER_VERSION".into(), r.header_version.to_string());
    let ([variant, major, minor], last) = (r.header_complete, r.header_version);
    check(
        "VK_HEADER_VERSION_COMPLETE".into(),
        format!("VK_MAKE_API_VERSION({variant}, {major}, {minor}, {last})"),
    );
    for name in &r.used {
        let Kind::Struct(s) = &r.types[name] else {
            continue;
        };
        let (shape, fields) = target.place(r, s);
        check(format!("sizeof({name})"), shape.size.to_string());
        check(format!("_Alignof({name})"), shape.align.to_string());
        for f in fields.iter().filter(|f| !f.bits) {
            let what = format!("offsetof({name}, {})", f.name);
            check(what, f.offset.to_string());
        }
    }
    for k in &r.constants {
        let left_out = matches!(r.types[&k.ty], Kind::Enum { .. }) && !r.used.contains(&k.ty);
        if left_out || k.ty == "float" {
            continue;
        }
        let value = match (k.value.strip_prefix('!'), k.ty.as_str()) {
            (Some(n), "uint64_t") => format!("~{n}ull"),
            (Some(n), _) => format!("~{n}u"),
            // Bits past 31, of 64-bit flags.
            _ => k.value.replace("1 <<", "1ull <<"),
        };
        let name = match value.contains("ull") {
            true => format!("(uint64_t){}", k.name),
            false => k.name.clone(),
        };
        check(name, format!("({value})"));
    }
    (c, n)
}

fn c_type(t: &TypeRef) -> String {
    let mut s = match t.base.as_str() {
        b @ ("wl_display" | "wl_surface") => format!("struct {b}"),
        b => b.into(),
    };
    for constant in &t.pointers {
        s.push_str(if *constant { " const *" } else { " *" });
    }
    s
}

/// The types as C, and how many there are: an f32 in place of a u32 has the same size, but goes to
/// the host in another register.
fn types(r: &Registry, target: Target) -> (String, usize) {
    let mut c = PROLOGUE.to_string();
    c.push_str(
        "#define SAME(t, m, c) _Static_assert(__builtin_types_compatible_p(__typeof__(((t *)0)->m), c), #t \".\" #m)\n",
    );
    let mut n = 0;
    for name in &r.used {
        let Kind::Struct(s) = &r.types[name] else {
            continue;
        };
        for f in target.place(r, s).1.iter().filter(|f| !f.bits) {
            let dims: String = f.ty.dims.iter().map(|d| format!("[{d}]")).collect();
            writeln!(c, "SAME({name}, {}, {} {dims});", f.name, c_type(&f.ty)).unwrap();
            n += 1;
        }
    }
    for x in r.commands.values() {
        let p: Vec<_> = x.params.iter().map(|p| c_type(&p.ty)).collect();
        let p = match p.is_empty() {
            true => "void".into(),
            false => p.join(", "),
        };
        // Another type than the header's is an error: "conflicting types".
        let ret = c_type(&x.ret);
        writeln!(c, "VKAPI_ATTR {ret} VKAPI_CALL {}({p});", x.name).unwrap();
        n += 1;
    }
    (c, n)
}

fn clang_agrees(name: &str, triple: Option<&str>, target: Target) {
    let r = registry();
    let (numbers, n) = checks(&r, target);
    assert!(n > 8_000, "only {n} checks");
    clang_takes(&format!("{name}-numbers"), triple, &numbers);
    let (types, n) = types(&r, target);
    assert!(n > 4_000, "only {n} types");
    clang_takes(&format!("{name}-types"), triple, &types);
}

fn clang_takes(name: &str, triple: Option<&str>, code: &str) {
    let dir = std::env::temp_dir().join(format!("vk_host-layout-{}", std::process::id()));
    let dir = dir.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    // Only Vulkan's headers from the system's, not its C library's.
    for h in ["vulkan", "vk_video"] {
        std::os::unix::fs::symlink(format!("/usr/include/{h}"), dir.join(h)).unwrap();
    }
    let file = dir.join("check.c");
    std::fs::write(&file, code).unwrap();
    let mut clang = Command::new("clang");
    clang.args(["-fsyntax-only", "-ffreestanding", "-std=gnu11"]);
    clang.args(["-ferror-limit=20", "-isystem"]);
    clang.arg(&dir).arg(&file);
    if let Some(t) = triple {
        clang.arg(format!("--target={t}"));
    }
    let out = clang.output().expect("clang runs");
    std::fs::remove_dir_all(&dir).unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
}

#[test]
fn as_clang_for_win64() {
    clang_agrees("win64", Some("x86_64-pc-windows-msvc"), WIN64);
}

#[test]
fn as_clang_for_win32() {
    clang_agrees("win32", Some("i686-pc-windows-msvc"), WIN32);
}

#[test]
fn as_clang_for_this_machine() {
    clang_agrees("host", None, WIN64);
}

#[test]
fn every_structure_with_a_function_pointer_is_marked() {
    // Read off vk.xml: the structures with a PFN_ member, less Vulkan SC's VkFaultCallbackInfo; and
    // the list that points to the last of them.
    let by_hand = [
        "VkAllocationCallbacks",
        "VkDebugReportCallbackCreateInfoEXT",
        "VkDebugUtilsMessengerCreateInfoEXT",
        "VkDeviceDeviceMemoryReportCreateInfoEXT",
        "VkDirectDriverLoadingInfoLUNARG",
        "VkDirectDriverLoadingListLUNARG",
    ];
    let marked = registry().function_pointer_structs();
    assert_eq!(Vec::from_iter(marked), by_hand);
    // By text, so a type the reader drops can't hide one: the allocator's five and one in each of
    // the other four and of Vulkan SC's.
    let member = |l: &&str| l.contains("<member") && l.contains("<type>PFN_");
    let members = include_str!("../vk.xml").lines().filter(member).count();
    assert_eq!(members, 5 + 4 + 1);
}

#[test]
fn exported_is_what_the_loader_exports() {
    let r = registry();
    // SAFETY: opens the system's loader and asks it for names.
    let lib = unsafe { libc::dlopen(c"libvulkan.so.1".as_ptr(), libc::RTLD_NOW) };
    assert!(!lib.is_null(), "no libvulkan.so.1");
    let mut wrong = Vec::new();
    for c in r.commands.values() {
        let name = std::ffi::CString::new(c.name.as_str()).unwrap();
        let there = !unsafe { libc::dlsym(lib, name.as_ptr()) }.is_null();
        // Windows's own, which this machine's loader can't have.
        if c.exported != there && !c.name.contains("Win32") {
            wrong.push((&c.name, there));
        }
    }
    assert!(
        wrong.is_empty(),
        "(name, exported by the loader): {wrong:?}"
    );
}

#[test]
fn what_is_left_out_says_why() {
    let r = registry();
    let out = ["external_memory_win32", "video_decode_h264", "xcb_surface"];
    for name in out {
        assert!(r.left_out.contains_key(&format!("VK_KHR_{name}")), "{name}");
    }
    let offered = [
        "swapchain",
        "win32_surface",
        "portability_subset",
        // Not to Windows programs, whose names in gen/registry.rs have to be the registry's.
        "external_memory_fd",
        "external_semaphore_fd",
        "external_fence_fd",
        "display",
        "display_swapchain",
        "get_display_properties2",
    ];
    for name in offered {
        assert!(
            r.extensions.contains_key(&format!("VK_KHR_{name}")),
            "{name}"
        );
    }
}
