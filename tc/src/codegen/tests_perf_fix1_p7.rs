//! P7: readonly_ranges must disable !invariant.load when WriteProcessMemory (and Nt/Zw forms),
//! kernel32/ntdll ordinal imports, or any other module in the layout can patch read-only pages.

use super::tcir::readonly_ranges;
use crate::layout::{Layer, Layout, LayoutModule};
use std::collections::HashMap;

fn base_mod() -> crate::WindowsModule {
    crate::WindowsModule {
        image_base: 0x40_0000,
        image_size: 0x5000,
        headers: 0x40_0000..0x40_1000,
        writable: std::iter::once(0x40_4000..0x40_5000).collect(),
        imports: vec![crate::Import {
            dll: "kernel32".into(),
            func: "ExitProcess".into(),
            iat_addr: 0x40_3100,
            addr: 0,
            data: false,
            module: false,
        }],
        bits: 32,
        ..Default::default()
    }
}

fn mappings() -> Vec<runtime::Mapping> {
    let map = |addr: u32, size: u32, section: bool| runtime::Mapping {
        desc: String::new(),
        addr,
        size,
        section,
    };
    vec![
        map(0, 0x1000, false),
        map(0x40_0000, 0x1000, false),
        map(0x40_1000, 0x2000, true),
        map(0x40_3000, 0x1000, true),
        map(0x40_4000, 0x1000, true),
    ]
}

fn layout_with_dll_imports(dll_imports: Vec<(String, String)>) -> Layout {
    Layout {
        modules: vec![
            LayoutModule {
                file: "app.exe".into(),
                win_path: "app.exe".into(),
                stem: "app".into(),
                base: 0x40_0000,
                size: 0x5000,
                exports: HashMap::new(),
                ordinals: HashMap::new(),
                imports: vec![("kernel32".into(), "ExitProcess".into())],
                smc: false,
            },
            LayoutModule {
                file: "helper.dll".into(),
                win_path: "helper.dll".into(),
                stem: "helper".into(),
                base: 0x0100_0000,
                size: 0x4000,
                exports: HashMap::new(),
                ordinals: HashMap::new(),
                imports: dll_imports,
                smc: false,
            },
        ],
        bits: 32,
        builtins: HashMap::new(),
        layer: Layer::default(),
    }
}

#[test]
fn p7_write_process_memory_and_ordinals_disable_readonly_ranges() {
    let mappings = mappings();
    for (dll, func) in [
        ("kernel32", "WriteProcessMemory"),
        ("ntdll", "NtWriteVirtualMemory"),
        ("ntdll", "ZwWriteVirtualMemory"),
        ("ntdll", "NtProtectVirtualMemory"),
        ("ntdll", "ZwProtectVirtualMemory"),
        ("kernel32", "ordinal42"),
        ("kernel32.dll", "ordinal1"),
        ("ntdll", "ordinal10"),
    ] {
        let mut m = base_mod();
        m.imports.push(crate::Import {
            dll: dll.into(),
            func: func.into(),
            iat_addr: 0x40_3104,
            addr: 0,
            data: false,
            module: false,
        });
        assert!(
            readonly_ranges(&crate::Module::Windows(m), &mappings, false, None).is_empty(),
            "{dll}!{func} must disable readonly_ranges"
        );
    }
    // Ordinal import from an unrelated DLL does not disable readonly_ranges.
    let mut ok = base_mod();
    ok.imports.push(crate::Import {
        dll: "ws2_32".into(),
        func: "ordinal1".into(),
        iat_addr: 0x40_3104,
        addr: 0,
        data: false,
        module: false,
    });
    assert!(
        !readonly_ranges(&crate::Module::Windows(ok), &mappings, false, None).is_empty(),
        "ws2_32 ordinal must not disable readonly_ranges"
    );
}

#[test]
fn p7_other_layout_module_imports_disable_readonly_ranges() {
    let mappings = mappings();
    for (dll, func) in [
        ("kernel32", "VirtualProtect"),
        ("kernel32", "WriteProcessMemory"),
        ("ntdll", "NtWriteVirtualMemory"),
        ("kernel32", "ordinal7"),
        ("ntdll", "ordinal3"),
    ] {
        let layout = layout_with_dll_imports(vec![(dll.into(), func.into())]);
        assert!(
            readonly_ranges(
                &crate::Module::Windows(base_mod()),
                &mappings,
                false,
                Some(&layout),
            )
            .is_empty(),
            "DLL importing {dll}!{func} must disable EXE readonly_ranges"
        );
    }
    // A layout whose DLLs import only harmless APIs keeps EXE readonly_ranges.
    let clean = layout_with_dll_imports(vec![
        ("kernel32".into(), "GetTickCount".into()),
        ("ws2_32".into(), "ordinal1".into()),
    ]);
    assert!(
        !readonly_ranges(
            &crate::Module::Windows(base_mod()),
            &mappings,
            false,
            Some(&clean),
        )
        .is_empty()
    );
}
