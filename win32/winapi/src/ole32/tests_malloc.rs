//! Unit tests for ole32!CoGetMalloc and the IMalloc COM singleton.

use crate::ole32::{CoGetMalloc, IMalloc};
use crate::test_util::{context_with, in_own_process};

const S_OK: u32 = 0;
const E_NOINTERFACE: u32 = 0x8000_4002;
const E_INVALIDARG: u32 = 0x8007_0057;

const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_IMALLOC: [u8; 16] = [2, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_OTHER: [u8; 16] = [9, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];

fn register_imalloc() {
    let mut addr = 0x6000u32;
    for name in IMalloc::EXPORTS {
        crate::kernel32::register_export("ole32", name, addr);
        addr = addr.wrapping_add(4);
    }
}

#[test]
fn co_get_malloc_and_imalloc_methods() {
    in_own_process(
        concat!(module_path!(), "::co_get_malloc_and_imalloc_methods"),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x30000);
            register_imalloc();

            let out = 0x2000u32;
            let out2 = 0x2010u32;
            let iid = 0x2020u32;

            // Invalid context and NULL out-pointer.
            assert_eq!(CoGetMalloc(&mut ctx, 1, 0), E_INVALIDARG);
            ctx.memory.write::<u32>(out, 0xDEAD_BEEF);
            assert_eq!(CoGetMalloc(&mut ctx, 2, out), E_INVALIDARG);
            assert_eq!(ctx.memory.read::<u32>(out), 0);

            // Singleton identity across repeated calls.
            assert_eq!(CoGetMalloc(&mut ctx, 1, out), S_OK);
            assert_eq!(CoGetMalloc(&mut ctx, 1, out2), S_OK);
            let m = ctx.memory.read::<u32>(out);
            assert_ne!(m, 0);
            assert_eq!(m, ctx.memory.read::<u32>(out2));

            // QueryInterface, AddRef, Release.
            ctx.memory.write::<[u8; 16]>(iid, IID_IMALLOC);
            assert_eq!(IMalloc::QueryInterface(&mut ctx, m, iid, out2), S_OK);
            assert_eq!(ctx.memory.read::<u32>(out2), m);
            ctx.memory.write::<[u8; 16]>(iid, IID_IUNKNOWN);
            assert_eq!(IMalloc::QueryInterface(&mut ctx, m, iid, out2), S_OK);
            assert_eq!(ctx.memory.read::<u32>(out2), m);
            ctx.memory.write::<[u8; 16]>(iid, IID_OTHER);
            assert_eq!(
                IMalloc::QueryInterface(&mut ctx, m, iid, out2),
                E_NOINTERFACE
            );
            assert_eq!(ctx.memory.read::<u32>(out2), 0);
            assert_eq!(IMalloc::AddRef(&mut ctx, m), 2);
            assert_eq!(IMalloc::Release(&mut ctx, m), 1);

            // Alloc / GetSize / DidAlloc / Realloc / Free / HeapMinimize.
            assert_eq!(IMalloc::GetSize(&mut ctx, m, 0), u32::MAX);
            assert_eq!(IMalloc::DidAlloc(&mut ctx, m, 0), -1);

            let p = IMalloc::Alloc(&mut ctx, m, 32);
            assert_ne!(p, 0);
            assert_eq!(IMalloc::GetSize(&mut ctx, m, p), 32);
            assert_eq!(IMalloc::DidAlloc(&mut ctx, m, p), 1);

            let q = IMalloc::Realloc(&mut ctx, m, p, 96);
            assert_ne!(q, 0);
            assert_eq!(IMalloc::GetSize(&mut ctx, m, q), 96);
            assert_eq!(IMalloc::DidAlloc(&mut ctx, m, q), 1);

            IMalloc::HeapMinimize(&mut ctx, m);
            IMalloc::Free(&mut ctx, m, q);
            assert_eq!(IMalloc::DidAlloc(&mut ctx, m, q), 0);
        },
    );
}
