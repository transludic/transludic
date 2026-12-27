//! WMI: rows recorded after the first tests. Expected values: tools/wineprobe/wbemprox_review1.c's
//! run under Wine 12 (wbemprox_review1.wine.txt), each test names its lines.

use super::*;
use crate::test_util::{RET, context, in_own_process};

const RIID: u32 = 0x2000;
const OUT: u32 = 0x2100;
const VAR: u32 = 0x2200;
const COUNT: u32 = 0x2230;
const PATH: u32 = 0x3000;
const TEXT: u32 = 0x3200;

/// A wide string at `at`, its length in bytes before it (a BSTR).
fn bstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    ctx.memory
        .write::<u32>(at.wrapping_sub(4), (units.len() as u32).wrapping_mul(2));
    let bytes: Vec<u8> = units
        .into_iter()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &bytes));
    at
}

/// A context with a small process heap, the methods registered and a locator.
fn setup() -> (Context, u32) {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    let methods = [
        IWbemLocator::EXPORTS,
        IWbemServices::EXPORTS,
        IEnumWbemClassObject::EXPORTS,
        IWbemClassObject::EXPORTS,
    ];
    for (i, m) in methods.into_iter().flatten().enumerate() {
        crate::kernel32::register_export(DLL, m, 0x100u32.wrapping_add(i as u32));
    }
    // IID_IUnknown.
    ctx.memory
        .write::<[u32; 4]>(RIID, [0, 0, 0xc0, 0x4600_0000]);
    let locator = create(&mut ctx, 0, RIID).unwrap_or(0);
    assert_ne!(locator, 0);
    (ctx, locator)
}

fn services(ctx: &mut Context, locator: u32) -> u32 {
    let path = bstr(ctx, PATH, r"\\.\root\cimv2");
    assert_eq!(
        IWbemLocator::ConnectServer(ctx, locator, path, 0, 0, 0, 0, 0, 0, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

/// "ConnectServer empty user", "empty password", "empty authority": an empty string names nobody,
/// and the connection is made.
#[test]
fn empty_credentials_connect() {
    in_own_process(
        concat!(module_path!(), "::empty_credentials_connect"),
        || {
            let (mut ctx, locator) = setup();
            let path = bstr(&mut ctx, PATH, r"\\.\root\cimv2");
            let empty = bstr(&mut ctx, TEXT, "");
            let mut wrong = Vec::new();
            for (what, user, password, authority) in [
                ("empty user", empty, 0, 0),
                ("empty password", 0, empty, 0),
                ("empty authority", 0, 0, empty),
            ] {
                ctx.memory.write::<u32>(OUT, 0);
                let hr = IWbemLocator::ConnectServer(
                    &mut ctx, locator, path, user, password, 0, 0, authority, 0, OUT,
                );
                if hr != S_OK || ctx.memory.read::<u32>(OUT) == 0 {
                    wrong.push(format!("{what}: {hr:#x}"));
                }
            }
            assert!(wrong.is_empty(), "{wrong:?}");
        },
    );
}

/// "AdapterRAM: same" while "GetAvailableTextureMem: less": the adapter's memory doesn't shrink
/// when a Direct3D program takes some of it.
#[test]
fn adapter_ram_is_the_adapters() {
    in_own_process(
        concat!(module_path!(), "::adapter_ram_is_the_adapters"),
        || {
            let (mut ctx, locator) = setup();
            // SAFETY: in its own process, before any other thread.
            unsafe { crate::d3d9::IDirect3DVertexBuffer9::VTABLE = RET };
            let svc = services(&mut ctx, locator);
            let class = bstr(&mut ctx, TEXT, "Win32_VideoController");
            assert_eq!(
                IWbemServices::CreateInstanceEnum(&mut ctx, svc, class, 1, 0, OUT),
                S_OK
            );
            let en = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IEnumWbemClassObject::Next(&mut ctx, en, 10000, 1, OUT, COUNT),
                S_OK
            );
            let obj = ctx.memory.read::<u32>(OUT);
            let name = bstr(&mut ctx, TEXT, "AdapterRAM");
            let ram = |ctx: &mut Context| {
                assert_eq!(IWbemClassObject::Get(ctx, obj, name, 0, VAR, 0, 0), S_OK);
                ctx.memory.read::<u32>(VAR + 8)
            };
            use crate::d3d9::IDirect3DDevice9::{CreateVertexBuffer, GetAvailableTextureMem};
            let (before, free) = (ram(&mut ctx), GetAvailableTextureMem(&mut ctx, 0));
            // 64 MB in D3DPOOL_DEFAULT.
            assert_eq!(
                CreateVertexBuffer(&mut ctx, 0, 64 << 20, 0, 0, 0, OUT, 0),
                S_OK
            );
            assert!(GetAvailableTextureMem(&mut ctx, 0) < free);
            assert_eq!(ram(&mut ctx), before);
        },
    );
}

/// "CreateInstanceEnum unknown class, flags 0x10": with WBEM_FLAG_RETURN_IMMEDIATELY the call
/// itself succeeds and gives an enumerator, which has no object.
#[test]
fn unknown_class_returning_immediately() {
    in_own_process(
        concat!(module_path!(), "::unknown_class_returning_immediately"),
        || {
            let (mut ctx, locator) = setup();
            let svc = services(&mut ctx, locator);
            let class = bstr(&mut ctx, TEXT, "Win32_NoSuchClass");
            let hr = IWbemServices::CreateInstanceEnum(&mut ctx, svc, class, 0x10, 0, OUT);
            assert_eq!(hr, S_OK, "{hr:#x}");
            let en = ctx.memory.read::<u32>(OUT);
            assert_ne!(en, 0);
            ctx.memory.write::<u32>(COUNT, 7);
            IEnumWbemClassObject::Next(&mut ctx, en, 10000, 1, OUT, COUNT);
            assert_eq!(ctx.memory.read::<u32>(COUNT), 0);
        },
    );
}
