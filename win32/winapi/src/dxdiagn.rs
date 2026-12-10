//! dxdiagn.dll: the DxDiag provider (CoCreateInstance(CLSID_DxDiagProvider)) with the part of
//! Wine's information tree a game here asks for: DxDiag_DirectSound, whose DxDiag_SoundDevices
//! holds the one playback device DirectSoundEnumerate reports, and an empty
//! DxDiag_SoundCaptureDevices (there is no capture device). Halo reads each sound device's
//! szGuidDeviceID, szDescription, szHardwareID and szDriverVersion to pick its sound setup.
//!
//! Wine's root also has the system, display, DirectInput, DirectMusic, DirectPlay, device, file,
//! filter and disk containers; they are left out (logged through faked! at Initialize, and each
//! container or property asked for that isn't here, by name). szHardwareID is what Wine makes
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
const VT_BSTR: u16 = 8;

const IID_IUNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
const IID_IDXDIAGPROVIDER: u128 = 0x9c6b4cb0_23f8_49cc_a3ed_45a55000a6d2;
const IID_IDXDIAGCONTAINER: u128 = 0x7d0f462f_4064_4862_bc7f_933e5058c10f;

/// A GUID in memory as the number its text form spells.
fn guid_at(ctx: &Context, addr: u32) -> u128 {
    guid_value(&ctx.memory.read::<[u8; 16]>(addr))
}

fn guid_value(b: &[u8; 16]) -> u128 {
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

struct Node {
    name: String,
    props: Vec<(&'static str, String)>,
    children: Vec<usize>,
}

// provenance: wine-data/fact dlls/dxdiagn/provider.c build_information_tree, build_directsound_tree, dsound_enum (lines 1260-1350); dlls/winepulse.drv/pulse.c get_device_path (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The information tree (node 0 the root), as build_information_tree makes it, DirectSound only.
fn build_tree() -> Vec<Node> {
    let node = |name: &str, props, children| Node {
        name: name.to_string(),
        props,
        children,
    };
    let module = crate::dsound::DEVICE_MODULE;
    // dsound_enum: szDriverName is the module after its last '\' or '/'.
    let driver_name = module.rsplit(['\\', '/']).next().unwrap_or(module);
    vec![
        node("", vec![], vec![1]),
        node("DxDiag_DirectSound", vec![], vec![2, 4]),
        node("DxDiag_SoundDevices", vec![], vec![3]),
        node(
            "0",
            vec![
                ("szGuidDeviceID", guid_text(&crate::dsound::PLAYBACK_DEVICE)),
                ("szDescription", crate::dsound::DEVICE_NAME.to_string()),
                ("szDriverPath", module.to_string()),
                ("szDriverName", driver_name.to_string()),
                // Wine: dlls/winepulse.drv/pulse.c get_device_path (no bus: ROOT\MEDIA\%04u)
                ("szHardwareID", "ROOT\\MEDIA\\0000".to_string()),
            ],
            vec![],
        ),
        node("DxDiag_SoundCaptureDevices", vec![], vec![]),
    ]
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
    let s = guard.get_or_insert_with(|| State {
        tree: build_tree(),
        ..Default::default()
    });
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
fn alloc_bstr(ctx: &mut Context, s: &str) -> u32 {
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
        crate::faked::faked!(
            "dxdiagn",
            "DxDiag: only DxDiag_DirectSound (no system, display, input, files...)"
        );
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
            // Wine has most containers this tree leaves out: name the one asked for.
            crate::faked::hit_dyn(
                "refused",
                "dxdiagn",
                &format!("GetChildContainer({path}): not in the tree"),
            );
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

    /// GetProp: a copy of the property's VARIANT (all are VT_BSTR here: a new BSTR).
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
            crate::faked::hit_dyn(
                "refused",
                "dxdiagn",
                &format!("GetProp({name}): not in the tree"),
            );
            return E_INVALIDARG;
        };
        let bstr = alloc_bstr(ctx, &value);
        ctx.memory
            .write::<[u32; 4]>(pvarProp, [VT_BSTR as u32, 0, bstr, 0]);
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
            let path = wide(&mut ctx, 0x3000, "DxDiag_DisplayDevices");
            assert_eq!(
                IDxDiagContainer::GetChildContainer(&mut ctx, root, path, out),
                E_INVALIDARG
            );
            assert_eq!(ctx.memory.read::<u32>(out), 0);
        });
    }
}
