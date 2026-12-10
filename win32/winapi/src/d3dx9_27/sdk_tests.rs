//! d3dx9_26's effect interface (sdk.rs): the version read from the program's import directory,
//! IID_ID3DXEffect per version through QueryInterface, and the vtable's shape (Wine:
//! include/d3dx9effect.h:200-206 and 290-296, dlls/d3dx9_36/effect.c d3dx_effect_QueryInterface
//! and the vtable at 4601-4606).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use super::ID3DXEffect as E;
use super::image_tests::big_context;
use super::sdk;
use crate::test_util::in_own_process;
use runtime::Context;

const IMAGE: u32 = 0x48_0000;
const IID: u32 = 0x3100;
const OUT: u32 = 0x3000;
const E_NOINTERFACE: u32 = 0x8000_4002;

/// A GUID's bytes in memory from its text form (Wine's DEFINE_GUID arguments).
fn guid(s: &str) -> [u8; 16] {
    let h: Vec<&str> = s.split('-').collect();
    let d1 = u32::from_str_radix(h.first().copied().unwrap_or(""), 16).unwrap_or(0);
    let d2 = u16::from_str_radix(h.get(1).copied().unwrap_or(""), 16).unwrap_or(0);
    let d3 = u16::from_str_radix(h.get(2).copied().unwrap_or(""), 16).unwrap_or(0);
    let rest: String = h.get(3..).map(|r| r.concat()).unwrap_or_default();
    let mut v = Vec::new();
    v.extend(d1.to_le_bytes());
    v.extend(d2.to_le_bytes());
    v.extend(d3.to_le_bytes());
    for k in 0..8 {
        let at: usize = k << 1;
        let b = rest.get(at..at.wrapping_add(2)).unwrap_or("");
        v.push(u8::from_str_radix(b, 16).unwrap_or(0));
    }
    <[u8; 16]>::try_from(v).unwrap_or_default()
}

// provenance: wine-data/fact include/d3dx9effect.h (lines 200-206)
#[test]
fn iids_are_wines() {
    // Wine: include/d3dx9effect.h:200-206.
    assert_eq!(
        E::IID_ID3DXEFFECT_25,
        guid("d165ccb1-62b0-4a33-b3fa-a92300305a11")
    );
    assert_eq!(
        E::IID_ID3DXEFFECT_26,
        guid("c7b17651-5420-490e-8a7f-923675a2d687")
    );
    assert_eq!(
        E::IID_ID3DXEFFECT_27,
        guid("f6ceb4b3-4e4c-40dd-b883-8d8de5ea0cd5")
    );
}

/// Wine's vtable for 26: 27's without SetRawValue, its last method; DeleteParameterBlock (>= 26)
/// and CloneEffect kept.
#[test]
fn vtable_shape() {
    assert_eq!(E::EXPORTS.last(), Some(&"ID3DXEffect::SetRawValue"));
    assert_eq!(E::EXPORTS_26.len(), E::EXPORTS.len().wrapping_sub(1));
    assert_eq!(
        E::EXPORTS_26,
        E::EXPORTS.get(..E::EXPORTS_26.len()).unwrap_or_default()
    );
    assert_eq!(E::EXPORTS_26.last(), Some(&"ID3DXEffect::CloneEffect"));
    assert!(E::EXPORTS_26.contains(&"ID3DXEffect::DeleteParameterBlock"));
    assert!(!E::EXPORTS_26.contains(&"ID3DXEffect::SetRawValue"));
    // IUnknown's 3, ID3DXBaseEffect's 54, then ID3DXEffect's 21 (26; 22 in 27).
    assert_eq!(E::EXPORTS_26.len(), 78);
}

/// The vtable an effect gets: 26's for a 26 program, with each slot its method's address.
#[test]
fn vtable_per_version() {
    in_own_process(concat!(module_path!(), "::vtable_per_version"), || {
        let mut ctx = big_context();
        crate::kernel32::register_module("d3dx9_27");
        for (i, name) in E::EXPORTS.iter().enumerate() {
            crate::kernel32::register_export("d3dx9_27", name, 0xfafb_0000 | i as u32);
        }
        unsafe {
            E::VTABLE = 0;
            E::VTABLE_26 = 0;
        }
        sdk::set_version(26);
        let o26 = E::new(&mut ctx);
        let v26: u32 = ctx.memory.read(o26);
        assert_eq!(v26, unsafe { E::VTABLE_26 });
        for (i, _) in E::EXPORTS_26.iter().enumerate() {
            let slot: u32 = ctx.memory.read(v26.wrapping_add((i as u32) << 2));
            assert_eq!(slot, 0xfafb_0000 | i as u32);
        }
        sdk::set_version(27);
        let o27 = E::new(&mut ctx);
        let v27: u32 = ctx.memory.read(o27);
        assert_eq!(v27, unsafe { E::VTABLE });
        assert_ne!(v26, v27);
        let last = E::EXPORTS.len().wrapping_sub(1);
        let slot: u32 = ctx.memory.read(v27.wrapping_add((last as u32) << 2));
        assert_eq!(slot, 0xfafb_0000 | last as u32, "SetRawValue");
    });
}

fn qi(ctx: &mut Context, iid: [u8; 16]) -> u32 {
    assert!(crate::guest::write_bytes(&mut ctx.memory, IID, &iid));
    ctx.memory.write::<u32>(OUT, 0);
    E::QueryInterface(ctx, 0x5000, IID, OUT)
}

/// Wine's QueryInterface: IUnknown and the build's own IID_ID3DXEffect; the other versions'
/// E_NOINTERFACE, the output untouched.
#[test]
fn query_interface_per_version() {
    in_own_process(
        concat!(module_path!(), "::query_interface_per_version"),
        || {
            let mut ctx = big_context();
            let c = &mut ctx;
            let unknown = guid("00000000-0000-0000-c000-000000000046");
            sdk::set_version(26);
            assert_eq!(qi(c, E::IID_ID3DXEFFECT_26), 0);
            assert_eq!(c.memory.read::<u32>(OUT), 0x5000);
            assert_eq!(qi(c, unknown), 0);
            assert_eq!(qi(c, E::IID_ID3DXEFFECT_27), E_NOINTERFACE);
            assert_eq!(c.memory.read::<u32>(OUT), 0);
            assert_eq!(qi(c, E::IID_ID3DXEFFECT_25), E_NOINTERFACE);
            sdk::set_version(27);
            assert_eq!(qi(c, E::IID_ID3DXEFFECT_27), 0);
            assert_eq!(c.memory.read::<u32>(OUT), 0x5000);
            assert_eq!(qi(c, unknown), 0);
            assert_eq!(qi(c, E::IID_ID3DXEFFECT_26), E_NOINTERFACE);
            assert_eq!(qi(c, E::IID_ID3DXEFFECT_25), E_NOINTERFACE);
            // Any other IID too (IDirect3DDevice9, ID3DXBaseEffect): Wine's E_NOINTERFACE.
            let device = guid("d0223b96-bf7a-43fd-92bd-a43b0d82b9eb");
            assert_eq!(qi(c, device), E_NOINTERFACE);
            assert_eq!(c.memory.read::<u32>(OUT), 0);
            let base = guid("017c18ac-103f-4417-8c51-6bf6ef1e56be");
            assert_eq!(qi(c, base), E_NOINTERFACE);
        },
    );
}

/// A PE32 image at IMAGE importing `dlls`.
fn image(ctx: &mut Context, dlls: &[&str]) {
    let mut img = vec![0u8; 0x1000];
    let mut put = |off: usize, b: &[u8]| {
        for (k, &x) in b.iter().enumerate() {
            if let Some(d) = img.get_mut(off.wrapping_add(k)) {
                *d = x;
            }
        }
    };
    put(0, b"MZ");
    put(0x3c, &0x80u32.to_le_bytes());
    put(0x80, b"PE\0\0");
    put(0x98, &0x10bu16.to_le_bytes());
    // Data directory 1 (imports): the optional header (0x98) + 96 + 8.
    put(0x100, &0x200u32.to_le_bytes());
    for (i, d) in dlls.iter().enumerate() {
        let name = 0x300usize.wrapping_add(i.wrapping_mul(0x20));
        put(
            0x200usize.wrapping_add(i.wrapping_mul(20)).wrapping_add(12),
            &(name as u32).to_le_bytes(),
        );
        put(name, d.as_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, IMAGE, &img));
}

#[test]
fn import_directory() {
    let mut ctx = big_context();
    image(&mut ctx, &["KERNEL32.dll", "D3DX9_26.dll", "d3d9.dll"]);
    assert_eq!(
        sdk::image_imports(&ctx.memory, IMAGE),
        ["kernel32.dll", "d3dx9_26.dll", "d3d9.dll"]
    );
    assert_eq!(
        sdk::image_imports(&ctx.memory, IMAGE | 0x10),
        Vec::<String>::new()
    );
    assert_eq!(sdk::image_imports(&ctx.memory, 0), Vec::<String>::new());
}

#[test]
fn version_of_imports() {
    let v = |n: &[&str]| sdk::version_of(&n.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(v(&["kernel32.dll", "d3dx9_26.dll"]), 26);
    assert_eq!(v(&["d3dx9_27.dll"]), 27);
    assert_eq!(v(&["d3dx9_41.dll"]), 27);
    assert_eq!(v(&["d3dx9_26.dll", "d3dx9_30.dll"]), 27);
    // Not served by this module: no say.
    assert_eq!(v(&["d3dx9_26.dll", "d3dx9_36.dll"]), 26);
    // d3dx9_34/35 are served (aliases), as 27.
    assert_eq!(v(&["d3dx9_34.dll"]), 27);
    assert_eq!(v(&["d3dx9_35.dll"]), 27);
    assert_eq!(v(&[]), 27);
}

/// The version of a program whose exe imports d3dx9_26 (Civilization IV's demo).
#[test]
fn version_from_exe() {
    in_own_process(concat!(module_path!(), "::version_from_exe"), || {
        let mut ctx = big_context();
        image(&mut ctx, &["KERNEL32.dll", "d3dx9_26.dll"]);
        crate::kernel32::lock().image_base = IMAGE;
        sdk::set_version(0);
        assert_eq!(sdk::version(&ctx.memory), 26);
        image(&mut ctx, &["KERNEL32.dll", "d3dx9_27.dll"]);
        sdk::set_version(0);
        assert_eq!(sdk::version(&ctx.memory), 27);
    });
}
