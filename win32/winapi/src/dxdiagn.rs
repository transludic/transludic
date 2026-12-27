//! dxdiagn.dll: the DxDiag provider (CoCreateInstance(CLSID_DxDiagProvider)) and Wine's
//! information tree, built at Initialize: the root's ten children in Wine's order;
//! DxDiag_SystemInfo from what kernel32 reports (GetVersionExW, GlobalMemoryStatusEx,
//! GetSystemInfo, the Windows directory, the computer name); DxDiag_DisplayDevices' adapter 0
//! from what IDirect3D9 reports (GetAdapterIdentifier, GetAdapterDisplayMode, GetDeviceCaps)
//! and the texture memory IDirect3DDevice9::GetAvailableTextureMem reports; DxDiag_DirectSound,
//! whose DxDiag_SoundDevices holds the one playback device DirectSoundEnumerate reports, and an
//! empty DxDiag_SoundCaptureDevices (there is no capture device). Halo reads each sound
//! device's szGuidDeviceID, szDescription, szHardwareID and szDriverVersion to pick its sound
//! setup; Crysis (CrySystem.dll) reads DxDiag_SystemInfo's dwDirectXVersionMajor,
//! dwDirectXVersionMinor and szDirectXVersionLetter.
//!
//! What isn't filled as Wine fills it is logged through faked! where the tree is built:
//! DxDiag_DirectXFiles and DxDiag_DirectShowFilters are empty, and szProcessorEnglish has no
//! brand name or clock. Wine's DirectMusic, DirectInput, DirectPlay, SystemDevices and
//! LogicalDisks are empty too. tree_wine.rs (a contained Wine port) has the properties.
//! szHardwareID is what Wine makes
//! of the endpoint's device path for a device on neither PCI nor USB (winepulse's
//! get_device_path: "{1}.ROOT\MEDIA\<index>", dsound_enum keeps a ROOT path whole): the output
//! here is SDL's, no bus device.
// Wine: dlls/dxdiagn/provider.c (IDxDiagProviderImpl_*, build_information_tree,
// build_directsound_tree, dsound_enum), dlls/dxdiagn/container.c (IDxDiagContainerImpl_*)
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case)]

use runtime::Context;

use crate::{
    com::{self, com_methods},
    fxhash::FxHashMap as HashMap,
};

const DLL: &str = "dxdiagn";

const S_OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_POINTER: u32 = 0x8000_4003;
const E_INVALIDARG: u32 = 0x8007_0057;
const CO_E_NOTINITIALIZED: u32 = 0x8004_01f0;
/// MAKE_DXDIAGHRESULT(0x007A): MAKE_HRESULT(1, _FACDXDIAG (0x007), 0x7a).
const DXDIAG_E_INSUFFICIENT_BUFFER: u32 = 0x8007_007a;
const DXDIAG_DX9_SDK_VERSION: u32 = 111;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_BOOL: u16 = 11;
const VT_UI4: u16 = 19;

const IID_IUNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
const IID_IDXDIAGPROVIDER: u128 = 0x9c6b4cb0_23f8_49cc_a3ed_45a55000a6d2;
const IID_IDXDIAGCONTAINER: u128 = 0x7d0f462f_4064_4862_bc7f_933e5058c10f;

/// A GUID in memory as the number its text form spells.
fn guid_at(ctx: &Context, addr: u32) -> u128 {
    guid_value(&ctx.memory.read::<[u8; 16]>(addr))
}

pub(crate) fn guid_value(b: &[u8; 16]) -> u128 {
    let data1 = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u128;
    let data2 = u16::from_le_bytes([b[4], b[5]]) as u128;
    let data3 = u16::from_le_bytes([b[6], b[7]]) as u128;
    let data4 = u64::from_be_bytes([b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]]) as u128;
    data1 << 96 | data2 << 80 | data3 << 64 | data4
}

/// Wine's guid_to_string: lowercase, no braces.
fn guid_text(b: &[u8; 16]) -> String {
    let g = guid_value(b);
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        g >> 96,
        (g >> 80) & 0xffff,
        (g >> 64) & 0xffff,
        (g >> 48) & 0xffff,
        g & 0xffff_ffff_ffff
    )
}

/// A property's VARIANT, of the types Wine's tree uses.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Bstr(String),
    Ui4(u32),
    I4(i32),
    Bool(bool),
}

struct Node {
    name: String,
    props: Vec<(&'static str, Value)>,
    children: Vec<usize>,
}

#[cfg(test)]
mod tests_tree;
mod tree_wine;

/// The root's children, in Wine's order (build_information_tree's root_children).
pub(crate) const ROOT_CHILDREN: [&str; 10] = [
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

fn add(
    tree: &mut Vec<Node>,
    parent: usize,
    name: &str,
    props: Vec<(&'static str, Value)>,
) -> usize {
    let at = tree.len();
    tree.push(Node {
        name: name.to_string(),
        props,
        children: vec![],
    });
    if let Some(p) = tree.get_mut(parent) {
        p.children.push(at);
    }
    at
}

/// The OS product name for the szOS* strings. Wine writes "Windows XP Professional" whatever
/// the version (its FIXME); the name here follows the version GetVersionExW reports instead,
/// so the two agree.
fn os_name(major: u32, minor: u32, platform: u32) -> &'static str {
    match (platform, major, minor) {
        (1, 4, 0) => "Windows 95",
        (1, 4, 10) => "Windows 98",
        (1, 4, 90) => "Windows Millennium Edition",
        (_, 5, 0) => "Windows 2000 Professional",
        (_, 5, 1) => "Windows XP Professional",
        (_, 5, 2) => "Windows Server 2003",
        (_, 6, 0) => "Windows Vista",
        (_, 6, 1) => "Windows 7",
        (_, 6, 2) => "Windows 8",
        (_, 6, 3) => "Windows 8.1",
        (_, 10, _) => "Windows 10",
        _ => "Windows XP Professional",
    }
}

/// DxDiag_SystemInfo's inputs, from what kernel32 reports to the program.
fn system_inputs(ctx: &Context) -> tree_wine::SystemInputs {
    use crate::kernel32 as k;
    let os = k::osversion::reported(k::osversion::pe_os_version(ctx));
    // GlobalMemoryStatusEx's figures: [total phys, avail phys, total page, avail page, ...].
    let (_, mem) = k::memory_status();
    let (level, revision) = k::PROCESSOR_LEVEL_REVISION;
    // Wine reads WMI's Win32_Processor (Name, NumberOfLogicalProcessors, MaxClockSpeed). The
    // cpuid here has no brand string: the name is the family/model/stepping GetSystemInfo
    // reports, as Windows' PROCESSOR_IDENTIFIER spells it. The clock is the one reported
    // everywhere, cpu_info::TSC_MHZ.
    crate::faked::faked!(
        "dxdiagn",
        "DxDiag_SystemInfo szProcessorEnglish: no CPU brand string"
    );
    let cpu_name = format!(
        "x86 Family {level} Model {} Stepping {}, GenuineIntel",
        revision >> 8,
        revision & 0xff
    );
    let t = k::system_time(true);
    tree_wine::SystemInputs {
        os: (
            os.major,
            os.minor,
            os.build,
            os.platform,
            os.csd.to_string(),
        ),
        os_name: os_name(os.major, os.minor, os.platform).to_string(),
        mem: (mem[0], mem[2], mem[3]),
        windows_dir: k::WINDOWS_DIR.to_string(),
        computer_name: k::COMPUTER_NAME.to_string(),
        cpu_name,
        cpu_count: k::NUMBER_OF_PROCESSORS,
        cpu_mhz: crate::cpu_info::TSC_MHZ,
        // The locale is en-US (kernel32 locale_data: LOCALE_SENGLANGUAGE "English").
        language: "English".to_string(),
        time: [t[0], t[1], t[2], t[3], t[4], t[5], t[6]],
    }
}

/// Adapter 0's inputs, from what IDirect3D9 reports to the program (as Wine's
/// fill_display_information_d3d asks Direct3D 9), read through scratch memory on the process
/// heap. None when the heap can't give it.
fn display_inputs(ctx: &mut Context) -> Option<tree_wine::DisplayInputs> {
    use crate::d3d9::{IDirect3D9 as D3D, IDirect3DDevice9 as Dev};
    const ID_SIZE: u32 = 1100; // sizeof(D3DADAPTER_IDENTIFIER9)
    const CAPS_SIZE: u32 = 304; // sizeof(D3DCAPS9)
    let buf = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, ID_SIZE + CAPS_SIZE)?;
    let ok_id = D3D::GetAdapterIdentifier(ctx, 0, 0, 0, buf) == S_OK;
    let id: [u8; ID_SIZE as usize] = ctx.memory.read(buf);
    let mut mode = [0u32; 4];
    if D3D::GetAdapterDisplayMode(ctx, 0, 0, buf) == S_OK {
        mode = ctx.memory.read(buf);
    }
    // D3DDEVTYPE_HAL
    let hardware_accel = D3D::GetDeviceCaps(ctx, 0, 0, 1, buf) == S_OK;
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, buf);
    let text = |range: std::ops::Range<usize>| -> String {
        let b = id.get(range).unwrap_or(&[]);
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        b.iter().take(n).map(|&c| c as char).collect()
    };
    let word = |at: usize| -> u32 {
        id.get(at..at.saturating_add(4))
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
            .unwrap_or(0)
    };
    let guid: [u8; 16] = id
        .get(1080..1096)
        .and_then(|g| g.try_into().ok())
        .unwrap_or([0; 16]);
    // depth_for_pixelformat (Wine, reversed from wined3d): D3DFMT_P8 8, X1R5G5B5 15,
    // R5G6B5 16, else 32.
    let bpp = match mode[3] {
        41 => 8,
        24 => 15,
        23 => 16,
        _ => 32,
    };
    if !ok_id {
        log::warn!("dxdiagn: IDirect3D9::GetAdapterIdentifier failed");
    }
    Some(tree_wine::DisplayInputs {
        index: 0,
        driver: text(0..512),
        description: text(512..1024),
        device_name: text(1024..1056),
        driver_version: (word(1056), word(1060)),
        vendor_id: word(1064),
        device_id: word(1068),
        subsys_id: word(1072),
        revision: word(1076),
        // StringFromGUID2: braces, uppercase.
        device_identifier: format!("{{{}}}", guid_text(&guid).to_uppercase()),
        mode: (mode[0], mode[1], mode[2], bpp),
        // Wine asks DirectDraw 7's GetAvailableVidMem; the figure here is the texture memory
        // IDirect3DDevice9::GetAvailableTextureMem reports, so the two APIs agree.
        available_mem: Dev::GetAvailableTextureMem(ctx, 0),
        hardware_accel,
    })
}

// provenance: wine-data/fact dlls/dxdiagn/provider.c build_information_tree, build_directsound_tree, dsound_enum (lines 1260-1350); dlls/winepulse.drv/pulse.c get_device_path (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The information tree (node 0 the root), as build_information_tree makes it at Initialize.
fn build_tree(ctx: &mut Context) -> Vec<Node> {
    let mut tree = vec![Node {
        name: String::new(),
        props: vec![],
        children: vec![],
    }];
    for name in ROOT_CHILDREN {
        let node = add(&mut tree, 0, name, vec![]);
        match name {
            "DxDiag_SystemInfo" => {
                if let Some(n) = tree.get_mut(node) {
                    n.props = tree_wine::system_info(&system_inputs(ctx));
                }
            }
            "DxDiag_DisplayDevices" => match display_inputs(ctx) {
                Some(d) => {
                    add(&mut tree, node, "0", tree_wine::display_device(&d));
                }
                None => log::warn!("dxdiagn: no heap for the display device's inputs"),
            },
            "DxDiag_DirectSound" => sound_tree(&mut tree, node),
            // Wine fills these from the DLL files' version resources and DirectShow's filter
            // categories (build_directxfiles_tree, build_directshowfilters_tree); empty here.
            "DxDiag_DirectXFiles" => crate::faked::faked!(
                "dxdiagn",
                "DxDiag_DirectXFiles: empty (Wine lists the DirectX DLLs' file versions)"
            ),
            "DxDiag_DirectShowFilters" => crate::faked::faked!(
                "dxdiagn",
                "DxDiag_DirectShowFilters: empty (Wine lists the registered DirectShow filters)"
            ),
            // DirectMusic, DirectInput, DirectPlay, SystemDevices, LogicalDisks: empty in Wine
            // too (their build_*_tree return S_OK and add nothing).
            _ => {}
        }
    }
    tree
}

/// DxDiag_DirectSound: DxDiag_SoundDevices with the one playback device DirectSoundEnumerate
/// reports, and an empty DxDiag_SoundCaptureDevices.
fn sound_tree(tree: &mut Vec<Node>, node: usize) {
    let module = crate::dsound::DEVICE_MODULE;
    // dsound_enum: szDriverName is the module after its last '\' or '/'.
    let driver_name = module.rsplit(['\\', '/']).next().unwrap_or(module);
    let devices = add(tree, node, "DxDiag_SoundDevices", vec![]);
    let b = |s: &str| Value::Bstr(s.to_string());
    add(
        tree,
        devices,
        "0",
        vec![
            (
                "szGuidDeviceID",
                Value::Bstr(guid_text(&crate::dsound::PLAYBACK_DEVICE)),
            ),
            ("szDescription", b(crate::dsound::DEVICE_NAME)),
            ("szDriverPath", b(module)),
            ("szDriverName", b(driver_name)),
            // Wine: dlls/winepulse.drv/pulse.c get_device_path (no bus: ROOT\MEDIA\%04u)
            ("szHardwareID", b("ROOT\\MEDIA\\0000")),
        ],
    );
    add(tree, node, "DxDiag_SoundCaptureDevices", vec![]);
}

#[derive(Default)]
struct State {
    tree: Vec<Node>,
    /// Provider objects: whether Initialize succeeded.
    providers: HashMap<u32, bool>,
    /// Container objects: their node.
    containers: HashMap<u32, usize>,
    refs: HashMap<u32, u32>,
}

static STATE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let s = guard.get_or_insert_with(State::default);
    f(s)
}

fn add_ref(this: u32) -> u32 {
    state(|s| {
        let r = s.refs.entry(this).or_insert(1);
        *r = r.saturating_add(1);
        *r
    })
}

/// Objects aren't freed (a few words each, made a handful of times); the count is kept.
fn release(this: u32) -> u32 {
    state(|s| {
        let r = s.refs.entry(this).or_insert(1);
        *r = r.saturating_sub(1);
        *r
    })
}

/// A new provider for CoCreateInstance, as the interface `riid` asks.
// Wine: dlls/dxdiagn/provider.c DXDiag_CreateDXDiagProvider (QueryInterface of the new object)
pub fn create(ctx: &mut Context, riid: u32) -> Result<u32, u32> {
    let iid = guid_at(ctx, riid);
    if iid != IID_IUNKNOWN && iid != IID_IDXDIAGPROVIDER {
        return Err(E_NOINTERFACE);
    }
    // Without "dynamic dxdiagn" in a layout: REGDB_E_CLASSNOTREG, faked (issue 302).
    let obj = IDxDiagProvider::try_new(ctx)?;
    state(|s| s.providers.insert(obj, false));
    Ok(obj)
}

fn new_container(ctx: &mut Context, node: usize) -> u32 {
    let obj = IDxDiagContainer::new(ctx);
    state(|s| s.containers.insert(obj, node));
    obj
}

fn read_wide(ctx: &Context, addr: u32) -> String {
    ctx.memory.read_wstr(addr).to_string_lossy()
}

/// lstrcpynW of `name` into a buffer of `cch` characters, then Wine's result: S_OK, or
/// DXDIAG_E_INSUFFICIENT_BUFFER when it didn't fit (truncated, terminated).
fn copy_name(ctx: &mut Context, out: u32, cch: u32, name: &str) -> u32 {
    let units: Vec<u16> = name.encode_utf16().collect();
    let n = units.len().min(cch.saturating_sub(1) as usize);
    let mut at = out;
    for &u in units.iter().take(n) {
        ctx.memory.write::<u16>(at, u);
        at = at.wrapping_add(2);
    }
    ctx.memory.write::<u16>(at, 0);
    if cch as usize <= units.len() {
        DXDIAG_E_INSUFFICIENT_BUFFER
    } else {
        S_OK
    }
}

/// A BSTR (SysAllocString) on the process heap.
pub(crate) fn alloc_bstr(ctx: &mut Context, s: &str) -> u32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    let bytes = (units.len() as u32).saturating_mul(2);
    let Some(p) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, bytes.saturating_add(6))
    else {
        return 0;
    };
    ctx.memory.write::<u32>(p, bytes);
    let mut at = p.wrapping_add(4);
    for u in units {
        ctx.memory.write::<u16>(at, u);
        at = at.wrapping_add(2);
    }
    ctx.memory.write::<u16>(at, 0);
    p.wrapping_add(4)
}

pub mod IDxDiagProvider {
    use super::*;

    com_methods!(
        "IDxDiagProvider",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Initialize",
            "GetRootContainer"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn try_new(ctx: &mut Context) -> Result<u32, u32> {
        com::try_new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    // Wine: dlls/dxdiagn/provider.c IDxDiagProviderImpl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        if ppvObject == 0 {
            return E_INVALIDARG;
        }
        let iid = guid_at(ctx, riid);
        if iid == IID_IUNKNOWN || iid == IID_IDXDIAGPROVIDER {
            add_ref(this);
            ctx.memory.write::<u32>(ppvObject, this);
            return S_OK;
        }
        ctx.memory.write::<u32>(ppvObject, 0);
        E_NOINTERFACE
    }

    // Wine: dlls/dxdiagn/provider.c IDxDiagProviderImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }

    /// The count drops; the object isn't freed (Wine's frees it at 0).
    // Wine: dlls/dxdiagn/provider.c IDxDiagProviderImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        release(this)
    }

    /// Initialize: DXDIAG_INIT_PARAMS of its size and DXDIAG_DX9_SDK_VERSION.
    // Wine: dlls/dxdiagn/provider.c IDxDiagProviderImpl_Initialize
    #[win32_derive::dllexport]
    pub fn Initialize(ctx: &mut Context, this: u32, pParams: u32) -> u32 {
        if pParams == 0 {
            return E_POINTER;
        }
        let size = ctx.memory.read::<u32>(pParams);
        let version = ctx.memory.read::<u32>(pParams.wrapping_add(4));
        if size != 16 || version != DXDIAG_DX9_SDK_VERSION {
            return E_INVALIDARG;
        }
        // Wine builds the tree once, at the first Initialize.
        if state(|s| s.tree.is_empty()) {
            let tree = build_tree(ctx);
            state(|s| {
                if s.tree.is_empty() {
                    s.tree = tree;
                }
            });
        }
        state(|s| s.providers.insert(this, true));
        S_OK
    }

    // Wine: dlls/dxdiagn/provider.c IDxDiagProviderImpl_GetRootContainer
    #[win32_derive::dllexport]
    pub fn GetRootContainer(ctx: &mut Context, this: u32, ppInstance: u32) -> u32 {
        if !state(|s| s.providers.get(&this).copied().unwrap_or(false)) {
            return CO_E_NOTINITIALIZED;
        }
        if ppInstance == 0 {
            return E_INVALIDARG;
        }
        let root = new_container(ctx, 0);
        ctx.memory.write::<u32>(ppInstance, root);
        S_OK
    }
}

pub mod IDxDiagContainer {
    use super::*;

    com_methods!(
        "IDxDiagContainer",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetNumberOfChildContainers",
            "EnumChildContainerNames",
            "GetChildContainer",
            "GetNumberOfProps",
            "EnumPropNames",
            "GetProp",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    fn node(this: u32) -> usize {
        state(|s| s.containers.get(&this).copied().unwrap_or(0))
    }

    // Wine: dlls/dxdiagn/container.c IDxDiagContainerImpl_QueryInterface
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        if ppvObject == 0 {
            return E_INVALIDARG;
        }
        let iid = guid_at(ctx, riid);
        if iid == IID_IUNKNOWN || iid == IID_IDXDIAGCONTAINER {
            add_ref(this);
            ctx.memory.write::<u32>(ppvObject, this);
            return S_OK;
        }
        ctx.memory.write::<u32>(ppvObject, 0);
        E_NOINTERFACE
    }

    // Wine: dlls/dxdiagn/container.c IDxDiagContainerImpl_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        add_ref(this)
    }

    /// The count drops; the object isn't freed (Wine's frees it at 0).
    // Wine: dlls/dxdiagn/container.c IDxDiagContainerImpl_Release
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        release(this)
    }

    // Wine: dlls/dxdiagn/container.c IDxDiagContainerImpl_GetNumberOfChildContainers
    #[win32_derive::dllexport]
    pub fn GetNumberOfChildContainers(ctx: &mut Context, this: u32, pdwCount: u32) -> u32 {
        if pdwCount == 0 {
            return E_INVALIDARG;
        }
        let n = node(this);
        let Some(count) = state(|s| s.tree.get(n).map(|t| t.children.len() as u32)) else {
            return E_INVALIDARG;
        };
        ctx.memory.write::<u32>(pdwCount, count);
        S_OK
    }

    // Wine: dlls/dxdiagn/container.c IDxDiagContainerImpl_EnumChildContainerNames
    #[win32_derive::dllexport]
    pub fn EnumChildContainerNames(
        ctx: &mut Context,
        this: u32,
        dwIndex: u32,
        pwszContainer: u32,
        cchContainer: u32,
    ) -> u32 {
        if pwszContainer == 0 || cchContainer == 0 {
            return E_INVALIDARG;
        }
        let n = node(this);
        let name = state(|s| {
            let child = *s.tree.get(n)?.children.get(dwIndex as usize)?;
            Some(s.tree.get(child)?.name.clone())
        });
        match name {
            Some(name) => copy_name(ctx, pwszContainer, cchContainer, &name),
            None => {
                ctx.memory.write::<u16>(pwszContainer, 0);
                E_INVALIDARG
            }
        }
    }

    /// GetChildContainer: a child by name, or a path of names joined by '.'; "" names a leaf
    /// container itself.
    // Wine: dlls/dxdiagn/container.c IDxDiagContainerImpl_GetChildContainer
    #[win32_derive::dllexport]
    pub fn GetChildContainer(
        ctx: &mut Context,
        this: u32,
        pwszContainer: u32,
        ppInstance: u32,
    ) -> u32 {
        if ppInstance == 0 || pwszContainer == 0 {
            return E_INVALIDARG;
        }
        ctx.memory.write::<u32>(ppInstance, 0);
        let path = read_wide(ctx, pwszContainer);
        let start = node(this);
        let found = state(|s| {
            if path.is_empty() {
                return s.tree.get(start)?.children.is_empty().then_some(start);
            }
            // A lone trailing '.' ("a.b.") is ignored, as in Wine.
            let path = path.strip_suffix('.').unwrap_or(&path);
            let mut at = start;
            for part in path.split('.') {
                at = *s
                    .tree
                    .get(at)?
                    .children
                    .iter()
                    .find(|&&c| s.tree.get(c).is_some_and(|t| t.name == part))?;
            }
            Some(at)
        });
        let Some(found) = found else {
            log::debug!("dxdiagn: GetChildContainer({path}): no such container");
            return E_INVALIDARG;
        };
        let obj = new_container(ctx, found);
        ctx.memory.write::<u32>(ppInstance, obj);
        S_OK
    }

    // Wine: dlls/dxdiagn/container.c IDxDiagContainerImpl_GetNumberOfProps
    #[win32_derive::dllexport]
    pub fn GetNumberOfProps(ctx: &mut Context, this: u32, pdwCount: u32) -> u32 {
        if pdwCount == 0 {
            return E_INVALIDARG;
        }
        let n = node(this);
        let Some(count) = state(|s| s.tree.get(n).map(|t| t.props.len() as u32)) else {
            return E_INVALIDARG;
        };
        ctx.memory.write::<u32>(pdwCount, count);
        S_OK
    }

    // Wine: dlls/dxdiagn/container.c IDxDiagContainerImpl_EnumPropNames
    #[win32_derive::dllexport]
    pub fn EnumPropNames(
        ctx: &mut Context,
        this: u32,
        dwIndex: u32,
        pwszPropName: u32,
        cchPropName: u32,
    ) -> u32 {
        if pwszPropName == 0 || cchPropName == 0 {
            return E_INVALIDARG;
        }
        let n = node(this);
        let name = state(|s| s.tree.get(n)?.props.get(dwIndex as usize).map(|p| p.0));
        match name {
            Some(name) => copy_name(ctx, pwszPropName, cchPropName, name),
            None => E_INVALIDARG,
        }
    }

    /// GetProp: a copy of the property's VARIANT (a BSTR property: a new BSTR).
    // Wine: dlls/dxdiagn/container.c IDxDiagContainerImpl_GetProp (VariantInit + VariantCopy)
    #[win32_derive::dllexport]
    pub fn GetProp(ctx: &mut Context, this: u32, pwszPropName: u32, pvarProp: u32) -> u32 {
        if pvarProp == 0 || pwszPropName == 0 {
            return E_INVALIDARG;
        }
        let name = read_wide(ctx, pwszPropName);
        let n = node(this);
        let value = state(|s| {
            s.tree
                .get(n)?
                .props
                .iter()
                .find(|p| p.0 == name)
                .map(|p| p.1.clone())
        });
        let Some(value) = value else {
            log::debug!("dxdiagn: GetProp({name}): no such property");
            return E_INVALIDARG;
        };
        // VariantInit, then VariantCopy into the VT_EMPTY variant (nothing it held is
        // cleared, as in Wine).
        let (vt, data) = match value {
            Value::Bstr(v) => {
                let bstr = alloc_bstr(ctx, &v);
                if bstr == 0 {
                    return E_OUTOFMEMORY;
                }
                (VT_BSTR, bstr)
            }
            Value::Ui4(v) => (VT_UI4, v),
            Value::I4(v) => (VT_I4, v as u32),
            Value::Bool(v) => (VT_BOOL, if v { 0xffff } else { 0 }),
        };
        ctx.memory
            .write::<[u32; 4]>(pvarProp, [vt as u32, 0, data, 0]);
        S_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{context, in_own_process};

    fn wide(ctx: &mut Context, at: u32, s: &str) -> u32 {
        for (i, u) in s.encode_utf16().chain([0]).enumerate() {
            ctx.memory.write::<u16>(at + 2 * i as u32, u);
        }
        at
    }

    /// The tree as Halo walks it, with Wine's results (dlls/dxdiagn/tests/container.c and
    /// provider.c): GetRootContainer before Initialize is CO_E_NOTINITIALIZED, Initialize
    /// checks its size and version; "DxDiag_DirectSound.DxDiag_SoundDevices" has one child,
    /// "0", whose szGuidDeviceID and szDescription are DirectSoundEnumerate's device; a missing
    /// property or container is E_INVALIDARG; a short name buffer DXDIAG_E_INSUFFICIENT_BUFFER.
    #[test]
    fn sound_devices() {
        in_own_process(concat!(module_path!(), "::sound_devices"), || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            // The methods' addresses, as a program's registration gives them.
            for (i, m) in IDxDiagProvider::EXPORTS
                .iter()
                .chain(IDxDiagContainer::EXPORTS)
                .enumerate()
            {
                crate::kernel32::register_export(DLL, m, 0x100 + i as u32);
            }
            let (riid, out, params) = (0x2000, 0x2010, 0x2020);
            let iid = |v: u128| -> [u8; 16] {
                let [a0, a1, a2, a3] = ((v >> 96) as u32).to_le_bytes();
                let [b0, b1] = ((v >> 80) as u16).to_le_bytes();
                let [c0, c1] = ((v >> 64) as u16).to_le_bytes();
                let [d0, d1, d2, d3, d4, d5, d6, d7] = (v as u64).to_be_bytes();
                [
                    a0, a1, a2, a3, b0, b1, c0, c1, d0, d1, d2, d3, d4, d5, d6, d7,
                ]
            };
            ctx.memory.write(riid, iid(IID_IDXDIAGCONTAINER));
            assert_eq!(create(&mut ctx, riid), Err(E_NOINTERFACE));
            ctx.memory.write(riid, iid(IID_IDXDIAGPROVIDER));
            let prov = create(&mut ctx, riid).unwrap();
            assert_eq!(
                IDxDiagProvider::GetRootContainer(&mut ctx, prov, out),
                CO_E_NOTINITIALIZED
            );
            ctx.memory.write::<[u32; 4]>(params, [16, 110, 0, 0]);
            assert_eq!(
                IDxDiagProvider::Initialize(&mut ctx, prov, params),
                E_INVALIDARG
            );
            ctx.memory.write::<[u32; 4]>(params, [16, 111, 0, 0]);
            assert_eq!(IDxDiagProvider::Initialize(&mut ctx, prov, params), S_OK);
            assert_eq!(IDxDiagProvider::GetRootContainer(&mut ctx, prov, out), S_OK);
            let root = ctx.memory.read::<u32>(out);

            let path = wide(&mut ctx, 0x3000, "DxDiag_DirectSound.DxDiag_SoundDevices");
            assert_eq!(
                IDxDiagContainer::GetChildContainer(&mut ctx, root, path, out),
                S_OK
            );
            let devs = ctx.memory.read::<u32>(out);
            assert_eq!(
                IDxDiagContainer::GetNumberOfChildContainers(&mut ctx, devs, out),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(out), 1);
            let name = 0x3100;
            assert_eq!(
                IDxDiagContainer::EnumChildContainerNames(&mut ctx, devs, 0, name, 256),
                S_OK
            );
            assert_eq!(read_wide(&ctx, name), "0");
            assert_eq!(
                IDxDiagContainer::GetChildContainer(&mut ctx, devs, name, out),
                S_OK
            );
            let dev = ctx.memory.read::<u32>(out);
            // Past the last child: E_INVALIDARG and an empty name, as Wine's.
            assert_eq!(
                IDxDiagContainer::EnumChildContainerNames(&mut ctx, devs, 1, name, 256),
                E_INVALIDARG
            );
            assert_eq!(read_wide(&ctx, name), "");
            // "" names a container itself only when it is a leaf.
            assert_eq!(
                IDxDiagContainer::GetChildContainer(&mut ctx, devs, name, out),
                E_INVALIDARG
            );
            assert_eq!(
                IDxDiagContainer::GetChildContainer(&mut ctx, dev, name, out),
                S_OK
            );
            let var = 0x3200;
            let prop = wide(&mut ctx, 0x3300, "szGuidDeviceID");
            assert_eq!(IDxDiagContainer::GetProp(&mut ctx, dev, prop, var), S_OK);
            assert_eq!(ctx.memory.read::<u16>(var), VT_BSTR);
            let guid = read_wide(&ctx, ctx.memory.read::<u32>(var + 8));
            assert_eq!(guid, guid_text(&crate::dsound::PLAYBACK_DEVICE));
            assert_eq!(guid.len(), 36);
            let prop = wide(&mut ctx, 0x3300, "szDescription");
            assert_eq!(IDxDiagContainer::GetProp(&mut ctx, dev, prop, var), S_OK);
            assert_eq!(read_wide(&ctx, ctx.memory.read::<u32>(var + 8)), "Speakers");
            let prop = wide(&mut ctx, 0x3300, "szHardwareID");
            assert_eq!(IDxDiagContainer::GetProp(&mut ctx, dev, prop, var), S_OK);
            assert_eq!(
                read_wide(&ctx, ctx.memory.read::<u32>(var + 8)),
                "ROOT\\MEDIA\\0000"
            );
            // Wine has no szDriverVersion for a sound device either.
            let prop = wide(&mut ctx, 0x3300, "szDriverVersion");
            assert_eq!(
                IDxDiagContainer::GetProp(&mut ctx, dev, prop, var),
                E_INVALIDARG
            );
            assert_eq!(
                IDxDiagContainer::EnumPropNames(&mut ctx, dev, 1, name, 4),
                DXDIAG_E_INSUFFICIENT_BUFFER
            );
            assert_eq!(read_wide(&ctx, name), "szD");
            // A name Wine's tree doesn't have either.
            let path = wide(&mut ctx, 0x3000, "DxDiag_Nonexistent");
            assert_eq!(
                IDxDiagContainer::GetChildContainer(&mut ctx, root, path, out),
                E_INVALIDARG
            );
            assert_eq!(ctx.memory.read::<u32>(out), 0);
        });
    }
}
