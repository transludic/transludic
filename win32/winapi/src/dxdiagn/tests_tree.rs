//! The information tree and the provider's and containers' IUnknown, ported from Wine's
//! dlls/dxdiagn/tests/container.c (test_root_children, test_GetNumberOfProps, test_GetProp,
//! test_DxDiag_SystemInfo, test_DxDiag_DisplayDevices) and tests/provider.c (test_Initialize,
//! test_GetRootContainer). Expected values are Wine's (the tests' tables and checks, and
//! provider.c's fixed values); the hardware values must match what the other APIs report to
//! the program, called in the same test.
use super::*;
use crate::test_util::{context, in_own_process};

const VT_UNKNOWN: u16 = 13;

fn iid(v: u128) -> [u8; 16] {
    let [a0, a1, a2, a3] = ((v >> 96) as u32).to_le_bytes();
    let [b0, b1] = ((v >> 80) as u16).to_le_bytes();
    let [c0, c1] = ((v >> 64) as u16).to_le_bytes();
    let [d0, d1, d2, d3, d4, d5, d6, d7] = (v as u64).to_be_bytes();
    [
        a0, a1, a2, a3, b0, b1, c0, c1, d0, d1, d2, d3, d4, d5, d6, d7,
    ]
}

fn wide(ctx: &mut Context, at: u32, s: &str) -> u32 {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, u);
    }
    at
}

/// A context with a process heap and the methods registered; an initialized provider and its
/// root container.
fn setup() -> (Context, u32, u32) {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    for (i, m) in IDxDiagProvider::EXPORTS
        .iter()
        .chain(IDxDiagContainer::EXPORTS)
        .enumerate()
    {
        crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
    }
    let (riid, out, params) = (0x2000, 0x2010, 0x2020);
    ctx.memory.write(riid, iid(IID_IDXDIAGPROVIDER));
    let prov = create(&mut ctx, riid).unwrap();
    // Wine provider.c test_Initialize: NULL is E_POINTER; a wrong size or version
    // E_INVALIDARG.
    assert_eq!(IDxDiagProvider::Initialize(&mut ctx, prov, 0), E_POINTER);
    ctx.memory.write::<[u32; 4]>(params, [15, 111, 0, 0]);
    assert_eq!(
        IDxDiagProvider::Initialize(&mut ctx, prov, params),
        E_INVALIDARG
    );
    // test_GetRootContainer: before Initialize, CO_E_NOTINITIALIZED, NULL or not.
    assert_eq!(
        IDxDiagProvider::GetRootContainer(&mut ctx, prov, 0),
        CO_E_NOTINITIALIZED
    );
    assert_eq!(
        IDxDiagProvider::GetRootContainer(&mut ctx, prov, out),
        CO_E_NOTINITIALIZED
    );
    ctx.memory.write::<[u32; 4]>(params, [16, 111, 0, 0]);
    assert_eq!(IDxDiagProvider::Initialize(&mut ctx, prov, params), S_OK);
    assert_eq!(IDxDiagProvider::GetRootContainer(&mut ctx, prov, out), S_OK);
    let root = ctx.memory.read::<u32>(out);
    // A second root is another object.
    assert_eq!(IDxDiagProvider::GetRootContainer(&mut ctx, prov, out), S_OK);
    assert_ne!(ctx.memory.read::<u32>(out), root);
    (ctx, prov, root)
}

fn child(ctx: &mut Context, parent: u32, path: &str) -> u32 {
    let p = wide(ctx, 0x3000, path);
    assert_eq!(
        IDxDiagContainer::GetChildContainer(ctx, parent, p, 0x2010),
        S_OK,
        "{path}"
    );
    ctx.memory.read::<u32>(0x2010)
}

/// GetProp's VARIANT: its type and its value (a BSTR as its text, VT_BOOL's 16 bits).
fn prop(ctx: &mut Context, cont: u32, name: &str) -> (u16, Value) {
    let p = wide(ctx, 0x3400, name);
    let var = 0x3600;
    assert_eq!(IDxDiagContainer::GetProp(ctx, cont, p, var), S_OK, "{name}");
    let vt = ctx.memory.read::<u16>(var);
    let data = ctx.memory.read::<u32>(var + 8);
    let v = match vt {
        VT_BSTR => Value::Bstr(read_wide(ctx, data)),
        VT_UI4 => Value::Ui4(data),
        VT_I4 => Value::I4(data as i32),
        VT_BOOL => {
            assert!(
                data == 0 || data == 0xffff,
                "{name}: VARIANT_BOOL {data:#x}"
            );
            Value::Bool(data != 0)
        }
        _ => panic!("{name}: VT {vt}"),
    };
    (vt, v)
}

fn bstr(ctx: &mut Context, cont: u32, name: &str) -> String {
    match prop(ctx, cont, name) {
        (_, Value::Bstr(s)) => s,
        other => panic!("{name}: {other:?}"),
    }
}

/// container.c test_root_children: the ten children in Wine's order, E_INVALIDARG past the
/// last; test_GetNumberOfProps: NULL is E_INVALIDARG, the root has no properties.
#[test]
fn root_children() {
    in_own_process(concat!(module_path!(), "::root_children"), || {
        let (mut ctx, _, root) = setup();
        let out = 0x2010;
        assert_eq!(
            IDxDiagContainer::GetNumberOfChildContainers(&mut ctx, root, out),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), 10);
        let expect = [
            "DxDiag_SystemInfo",
            "DxDiag_DisplayDevices",
            "DxDiag_DirectSound",
            "DxDiag_DirectMusic",
            "DxDiag_DirectInput",
            "DxDiag_DirectPlay",
            "DxDiag_SystemDevices",
            "DxDiag_DirectXFiles",
            "DxDiag_DirectShowFilters",
            "DxDiag_LogicalDisks",
        ];
        for (i, name) in expect.iter().enumerate() {
            assert_eq!(
                IDxDiagContainer::EnumChildContainerNames(&mut ctx, root, i as u32, 0x3100, 256),
                S_OK
            );
            assert_eq!(read_wide(&ctx, 0x3100), *name);
        }
        assert_eq!(
            IDxDiagContainer::EnumChildContainerNames(&mut ctx, root, 10, 0x3100, 256),
            E_INVALIDARG
        );
        assert_eq!(
            IDxDiagContainer::GetNumberOfProps(&mut ctx, root, 0),
            E_INVALIDARG
        );
        ctx.memory.write::<u32>(out, 0xdead);
        assert_eq!(
            IDxDiagContainer::GetNumberOfProps(&mut ctx, root, out),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        // test_DxDiag_SystemInfo: "" names the root's child only for a leaf.
        let empty = wide(&mut ctx, 0x3000, "");
        assert_eq!(
            IDxDiagContainer::GetChildContainer(&mut ctx, root, empty, out),
            E_INVALIDARG
        );
    });
}

/// container.c test_DxDiag_SystemInfo's property table (name, VARIANT type), provider.c's
/// DirectX version (9, 0, "c": what Crysis reads), and the values the other APIs report.
#[test]
fn system_info() {
    in_own_process(concat!(module_path!(), "::system_info"), || {
        let (mut ctx, _, root) = setup();
        let sys = child(&mut ctx, root, "DxDiag_SystemInfo");
        let types: [(&str, u16); 34] = [
            ("dwOSMajorVersion", VT_UI4),
            ("dwOSMinorVersion", VT_UI4),
            ("dwOSBuildNumber", VT_UI4),
            ("dwOSPlatformID", VT_UI4),
            ("dwDirectXVersionMajor", VT_UI4),
            ("dwDirectXVersionMinor", VT_UI4),
            ("szDirectXVersionLetter", VT_BSTR),
            ("bDebug", VT_BOOL),
            ("bIsD3DDebugRuntime", VT_BOOL),
            ("bNECPC98", VT_BOOL),
            ("ullPhysicalMemory", VT_BSTR),
            ("ullUsedPageFile", VT_BSTR),
            ("ullAvailPageFile", VT_BSTR),
            ("szWindowsDir", VT_BSTR),
            ("szCSDVersion", VT_BSTR),
            ("szDirectXVersionEnglish", VT_BSTR),
            ("szDirectXVersionLongEnglish", VT_BSTR),
            ("bNetMeetingRunning", VT_BOOL),
            ("szMachineNameLocalized", VT_BSTR),
            ("szMachineNameEnglish", VT_BSTR),
            ("szLanguagesLocalized", VT_BSTR),
            ("szLanguagesEnglish", VT_BSTR),
            ("szTimeLocalized", VT_BSTR),
            ("szTimeEnglish", VT_BSTR),
            ("szPhysicalMemoryEnglish", VT_BSTR),
            ("szPageFileLocalized", VT_BSTR),
            ("szPageFileEnglish", VT_BSTR),
            ("szOSLocalized", VT_BSTR),
            ("szOSExLocalized", VT_BSTR),
            ("szOSExLongLocalized", VT_BSTR),
            ("szOSEnglish", VT_BSTR),
            ("szOSExEnglish", VT_BSTR),
            ("szOSExLongEnglish", VT_BSTR),
            ("szProcessorEnglish", VT_BSTR),
        ];
        for (name, vt) in types {
            assert_eq!(prop(&mut ctx, sys, name).0, vt, "{name}");
        }
        // CrySystem.dll's DirectX version check (the SDK's GetDXVersion via DxDiag).
        assert_eq!(
            prop(&mut ctx, sys, "dwDirectXVersionMajor").1,
            Value::Ui4(9)
        );
        assert_eq!(
            prop(&mut ctx, sys, "dwDirectXVersionMinor").1,
            Value::Ui4(0)
        );
        assert_eq!(bstr(&mut ctx, sys, "szDirectXVersionLetter"), "c");
        assert_eq!(prop(&mut ctx, sys, "bDebug").1, Value::Bool(false));

        // GetVersionExW (OSVERSIONINFOW: size, major, minor, build, platform, szCSDVersion).
        let ver = 0x4000;
        ctx.memory.write::<u32>(ver, 276);
        assert!(crate::kernel32::GetVersionExW(&mut ctx, ver));
        let field = |ctx: &Context, i: u32| ctx.memory.read::<u32>(ver + 4 * i);
        let os = [
            field(&ctx, 1),
            field(&ctx, 2),
            field(&ctx, 3),
            field(&ctx, 4),
        ];
        let csd = read_wide(&ctx, ver + 20);
        for (name, want) in [
            "dwOSMajorVersion",
            "dwOSMinorVersion",
            "dwOSBuildNumber",
            "dwOSPlatformID",
        ]
        .iter()
        .zip(os)
        {
            assert_eq!(prop(&mut ctx, sys, name).1, Value::Ui4(want), "{name}");
        }
        assert_eq!(bstr(&mut ctx, sys, "szCSDVersion"), csd);

        // GlobalMemoryStatusEx (MEMORYSTATUSEX: ullTotalPhys at 8, ullTotalPageFile at 24,
        // ullAvailPageFile at 32).
        let ms = 0x4200;
        ctx.memory.write::<u32>(ms, 64);
        assert!(crate::kernel32::GlobalMemoryStatusEx(&mut ctx, ms));
        let total = ctx.memory.read::<u64>(ms + 8);
        let (tpf, apf) = (
            ctx.memory.read::<u64>(ms + 24),
            ctx.memory.read::<u64>(ms + 32),
        );
        assert_eq!(bstr(&mut ctx, sys, "ullPhysicalMemory"), total.to_string());
        assert_eq!(
            bstr(&mut ctx, sys, "ullUsedPageFile"),
            (tpf - apf).to_string()
        );
        assert_eq!(bstr(&mut ctx, sys, "ullAvailPageFile"), apf.to_string());
        assert_eq!(
            bstr(&mut ctx, sys, "szPhysicalMemoryEnglish"),
            format!("{}MB RAM", total >> 20)
        );
        assert_eq!(
            bstr(&mut ctx, sys, "szPageFileEnglish"),
            format!("{}MB used, {}MB available", (tpf - apf) >> 20, apf >> 20)
        );

        // GetComputerNameW, GetWindowsDirectoryW.
        let (buf, n) = (0x4400, 0x4500);
        ctx.memory.write::<u32>(n, 64);
        assert!(crate::kernel32::GetComputerNameW(
            &mut ctx,
            buf,
            crate::Ptr::new(n)
        ));
        let name = read_wide(&ctx, buf);
        assert_eq!(bstr(&mut ctx, sys, "szMachineNameEnglish"), name);
        assert_eq!(bstr(&mut ctx, sys, "szMachineNameLocalized"), name);
        crate::kernel32::GetWindowsDirectoryW(&mut ctx, crate::Ptr::new(buf), 260);
        let dir = read_wide(&ctx, buf);
        assert_eq!(bstr(&mut ctx, sys, "szWindowsDir"), dir);

        // GetSystemInfo's processor count in Wine's "%s(%d CPUs), ~%dMHz".
        let si = 0x4600;
        crate::kernel32::GetSystemInfo(&mut ctx, si);
        let cpus = ctx.memory.read::<u32>(si + 20);
        let cpu = bstr(&mut ctx, sys, "szProcessorEnglish");
        assert!(cpu.contains(&format!("({cpus} CPUs), ~")), "{cpu}");

        // A leaf: "" names it, as a new object.
        let empty = wide(&mut ctx, 0x3000, "");
        assert_eq!(
            IDxDiagContainer::GetChildContainer(&mut ctx, sys, empty, 0x2010),
            S_OK
        );
        let again = ctx.memory.read::<u32>(0x2010);
        assert_ne!(again, 0);
        assert_ne!(again, sys);
    });
}

/// container.c test_DxDiag_DisplayDevices: no properties on DxDiag_DisplayDevices itself; each
/// child has the table's properties of their types; the values are what IDirect3D9 reports.
#[test]
fn display_devices() {
    in_own_process(concat!(module_path!(), "::display_devices"), || {
        let (mut ctx, _, root) = setup();
        let disp = child(&mut ctx, root, "DxDiag_DisplayDevices");
        let out = 0x2010;
        assert_eq!(
            IDxDiagContainer::GetNumberOfProps(&mut ctx, disp, out),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        assert_eq!(
            IDxDiagContainer::GetNumberOfChildContainers(&mut ctx, disp, out),
            S_OK
        );
        // IDirect3D9::GetAdapterCount's adapters.
        assert_eq!(
            ctx.memory.read::<u32>(out),
            crate::d3d9::IDirect3D9::GetAdapterCount(&mut ctx, 0)
        );
        let dev = child(&mut ctx, disp, "0");
        let types: [(&str, u16); 25] = [
            ("szDescription", VT_BSTR),
            ("szDeviceName", VT_BSTR),
            ("szKeyDeviceID", VT_BSTR),
            ("szKeyDeviceKey", VT_BSTR),
            ("szVendorId", VT_BSTR),
            ("szDeviceId", VT_BSTR),
            ("szDeviceIdentifier", VT_BSTR),
            ("dwWidth", VT_UI4),
            ("dwHeight", VT_UI4),
            ("dwBpp", VT_UI4),
            ("szDisplayMemoryLocalized", VT_BSTR),
            ("szDisplayMemoryEnglish", VT_BSTR),
            ("szDriverName", VT_BSTR),
            ("szDriverVersion", VT_BSTR),
            ("szSubSysId", VT_BSTR),
            ("szRevisionId", VT_BSTR),
            ("dwRefreshRate", VT_UI4),
            ("szManufacturer", VT_BSTR),
            ("b3DAccelerationExists", VT_BOOL),
            ("b3DAccelerationEnabled", VT_BOOL),
            ("bAGPEnabled", VT_BOOL),
            ("bAGPExistenceValid", VT_BOOL),
            ("bAGPExists", VT_BOOL),
            ("bDDAccelerationEnabled", VT_BOOL),
            ("iAdapter", VT_UI4),
        ];
        for (name, vt) in types {
            assert_eq!(prop(&mut ctx, dev, name).0, vt, "{name}");
        }
        // GetAdapterIdentifier: Driver[512], Description[512], DeviceName[32], DriverVersion,
        // VendorId, DeviceId.
        let id = 0x5000;
        assert_eq!(
            crate::d3d9::IDirect3D9::GetAdapterIdentifier(&mut ctx, 0, 0, 0, id),
            S_OK
        );
        let cstr = |ctx: &Context, at: u32| {
            String::from_utf8_lossy(&ctx.memory.read_cstr(at)).into_owned()
        };
        let (driver, desc, devname) = (cstr(&ctx, id), cstr(&ctx, id + 512), cstr(&ctx, id + 1024));
        let (lo, hi) = (
            ctx.memory.read::<u32>(id + 1056),
            ctx.memory.read::<u32>(id + 1060),
        );
        let (vendor, device) = (
            ctx.memory.read::<u32>(id + 1064),
            ctx.memory.read::<u32>(id + 1068),
        );
        assert_eq!(bstr(&mut ctx, dev, "szDriverName"), driver);
        assert_eq!(bstr(&mut ctx, dev, "szDescription"), desc);
        assert_eq!(bstr(&mut ctx, dev, "szDeviceName"), devname);
        assert_eq!(
            bstr(&mut ctx, dev, "szDriverVersion"),
            format!(
                "{}.{}.{:04}.{:04}",
                hi >> 16,
                hi & 0xffff,
                lo >> 16,
                lo & 0xffff
            )
        );
        assert_eq!(bstr(&mut ctx, dev, "szVendorId"), format!("0x{vendor:04x}"));
        assert_eq!(bstr(&mut ctx, dev, "szDeviceId"), format!("0x{device:04x}"));
        // Wine's vendor table: 0x10de is "NVIDIA".
        if vendor == 0x10de {
            assert_eq!(bstr(&mut ctx, dev, "szManufacturer"), "NVIDIA");
        }
        let guid = bstr(&mut ctx, dev, "szDeviceIdentifier");
        assert_eq!(guid.len(), 38, "{guid}");
        assert!(guid.starts_with('{') && guid.ends_with('}'), "{guid}");
        assert_eq!(guid, guid.to_uppercase());
        // GetAdapterDisplayMode: Width, Height, RefreshRate, X8R8G8B8 (32 bits).
        let mode = 0x5600;
        assert_eq!(
            crate::d3d9::IDirect3D9::GetAdapterDisplayMode(&mut ctx, 0, 0, mode),
            S_OK
        );
        let [w, h, hz, _] = ctx.memory.read::<[u32; 4]>(mode);
        assert_eq!(prop(&mut ctx, dev, "dwWidth").1, Value::Ui4(w));
        assert_eq!(prop(&mut ctx, dev, "dwHeight").1, Value::Ui4(h));
        assert_eq!(prop(&mut ctx, dev, "dwRefreshRate").1, Value::Ui4(hz));
        assert_eq!(prop(&mut ctx, dev, "dwBpp").1, Value::Ui4(32));
        assert_eq!(
            bstr(&mut ctx, dev, "szDisplayModeEnglish"),
            format!("{w} x {h} (32 bit) ({hz}Hz)")
        );
        // The memory, in Wine's "%.1f MB" of bytes / 1000000.0f: the texture memory
        // IDirect3DDevice9::GetAvailableTextureMem reports.
        let mem = crate::d3d9::IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, 0);
        assert_eq!(
            bstr(&mut ctx, dev, "szDisplayMemoryEnglish"),
            format!("{:.1} MB", mem as f32 / 1_000_000.0)
        );
        assert_eq!(prop(&mut ctx, dev, "iAdapter").1, Value::Ui4(0));
        assert_eq!(
            prop(&mut ctx, dev, "b3DAccelerationEnabled").1,
            Value::Bool(true)
        );
        assert_eq!(prop(&mut ctx, dev, "lDriverSize").1, Value::I4(10 << 20));
    });
}

/// container.c test_GetProp: NULL name or VARIANT, "" and an unknown name are E_INVALIDARG with
/// the VARIANT untouched; a VARIANT holding an interface is overwritten without its Release
/// (VariantInit, then VariantCopy), so the object's count is unchanged (AddRef then Release
/// gives 2). The containers' and the provider's IUnknown (Wine's *_QueryInterface, AddRef,
/// Release): IID_IUnknown and the object's own IID give itself with a reference, anything else
/// E_NOINTERFACE and NULL, a NULL out pointer E_INVALIDARG.
#[test]
fn get_prop_and_iunknown() {
    in_own_process(concat!(module_path!(), "::get_prop_and_iunknown"), || {
        let (mut ctx, prov, root) = setup();
        let sys = child(&mut ctx, root, "DxDiag_SystemInfo");
        let var = 0x3600;
        let name = wide(&mut ctx, 0x3400, "dwDirectXVersionMajor");
        assert_eq!(IDxDiagContainer::GetProp(&mut ctx, sys, 0, 0), E_INVALIDARG);
        for p in [
            0,
            wide(&mut ctx, 0x3800, ""),
            wide(&mut ctx, 0x3900, "test"),
        ] {
            ctx.memory.write::<u16>(var, 0xdead);
            assert_eq!(
                IDxDiagContainer::GetProp(&mut ctx, sys, p, var),
                E_INVALIDARG
            );
            assert_eq!(ctx.memory.read::<u16>(var), 0xdead);
            if p != 0 {
                assert_eq!(IDxDiagContainer::GetProp(&mut ctx, sys, p, 0), E_INVALIDARG);
            }
        }
        // An invalid VARIANT type is overwritten.
        ctx.memory.write::<u16>(var, 0xdead);
        assert_eq!(IDxDiagContainer::GetProp(&mut ctx, sys, name, var), S_OK);
        assert_eq!(ctx.memory.read::<u16>(var), VT_UI4);
        // A VARIANT holding the container itself.
        assert_eq!(IDxDiagContainer::AddRef(&mut ctx, sys), 2);
        ctx.memory
            .write::<[u32; 4]>(var, [VT_UNKNOWN as u32, 0, sys, 0]);
        assert_eq!(IDxDiagContainer::GetProp(&mut ctx, sys, name, var), S_OK);
        assert_eq!(ctx.memory.read::<u16>(var), VT_UI4);
        assert_eq!(IDxDiagContainer::AddRef(&mut ctx, sys), 3);
        assert_eq!(IDxDiagContainer::Release(&mut ctx, sys), 2);
        assert_eq!(IDxDiagContainer::Release(&mut ctx, sys), 1);

        let (riid, out) = (0x2000, 0x2010);
        // Container.
        ctx.memory.write(riid, iid(IID_IUNKNOWN));
        assert_eq!(
            IDxDiagContainer::QueryInterface(&mut ctx, sys, riid, 0),
            E_INVALIDARG
        );
        assert_eq!(
            IDxDiagContainer::QueryInterface(&mut ctx, sys, riid, out),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), sys);
        assert_eq!(IDxDiagContainer::Release(&mut ctx, sys), 1);
        ctx.memory.write(riid, iid(IID_IDXDIAGCONTAINER));
        assert_eq!(
            IDxDiagContainer::QueryInterface(&mut ctx, sys, riid, out),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), sys);
        assert_eq!(IDxDiagContainer::Release(&mut ctx, sys), 1);
        ctx.memory.write(riid, iid(IID_IDXDIAGPROVIDER));
        ctx.memory.write::<u32>(out, 0xdead);
        assert_eq!(
            IDxDiagContainer::QueryInterface(&mut ctx, sys, riid, out),
            E_NOINTERFACE
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        assert_eq!(IDxDiagContainer::Release(&mut ctx, sys), 0);

        // Provider.
        assert_eq!(IDxDiagProvider::AddRef(&mut ctx, prov), 2);
        assert_eq!(
            IDxDiagProvider::QueryInterface(&mut ctx, prov, riid, 0),
            E_INVALIDARG
        );
        assert_eq!(
            IDxDiagProvider::QueryInterface(&mut ctx, prov, riid, out),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), prov);
        assert_eq!(IDxDiagProvider::Release(&mut ctx, prov), 2);
        ctx.memory.write(riid, iid(IID_IUNKNOWN));
        assert_eq!(
            IDxDiagProvider::QueryInterface(&mut ctx, prov, riid, out),
            S_OK
        );
        assert_eq!(IDxDiagProvider::Release(&mut ctx, prov), 2);
        ctx.memory.write(riid, iid(IID_IDXDIAGCONTAINER));
        ctx.memory.write::<u32>(out, 0xdead);
        assert_eq!(
            IDxDiagProvider::QueryInterface(&mut ctx, prov, riid, out),
            E_NOINTERFACE
        );
        assert_eq!(ctx.memory.read::<u32>(out), 0);
        assert_eq!(IDxDiagProvider::Release(&mut ctx, prov), 1);
        assert_eq!(IDxDiagProvider::Release(&mut ctx, prov), 0);
    });
}
