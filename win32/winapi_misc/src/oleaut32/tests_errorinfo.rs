//! Unit tests for CreateErrorInfo, SetErrorInfo, GetErrorInfo, and IErrorInfo/ICreateErrorInfo.

use super::*;
use crate::test_util::{context_with, in_own_process};

const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_INVALIDARG: u32 = 0x8007_0057;

const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_IERRORINFO: [u8; 16] = [
    0x20, 0xb1, 0xf2, 0x1c, 0x7d, 0x54, 0x1b, 0x10, 0x8e, 0x65, 0x08, 0x00, 0x2b, 0x2b, 0xd1, 0x19,
];
const IID_ISUPPORTERRORINFO: [u8; 16] = [
    0x60, 0x3d, 0x0b, 0xdf, 0x8f, 0x54, 0x1b, 0x10, 0x8e, 0x65, 0x08, 0x00, 0x2b, 0x2b, 0xd1, 0x19,
];

pub(super) fn register_errorinfo() {
    let mut addr = 0x7000u32;
    for exports in [
        IErrorInfo::EXPORTS,
        ICreateErrorInfo::EXPORTS,
        ISupportErrorInfo::EXPORTS,
    ] {
        for name in exports {
            crate::kernel32::register_export("oleaut32", name, addr);
            addr = addr.wrapping_add(4);
        }
    }
}

fn write_wstr(ctx: &mut Context, addr: u32, s: &str) {
    let mut off = 0u32;
    for unit in s.encode_utf16().chain(std::iter::once(0)) {
        ctx.memory.write::<u16>(addr.wrapping_add(off), unit);
        off = off.wrapping_add(2);
    }
}

fn read_bstr(ctx: &mut Context, bstr: u32) -> String {
    let n = SysStringLen(ctx, bstr);
    let mut units = Vec::new();
    for i in 0..n {
        units.push(ctx.memory.read::<u16>(bstr.wrapping_add(i.wrapping_mul(2))));
    }
    String::from_utf16_lossy(&units)
}

#[test]
fn errorinfo_lifecycle_and_thread_isolation() {
    in_own_process(
        concat!(module_path!(), "::errorinfo_lifecycle_and_thread_isolation"),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x30000);
            register_errorinfo();

            let out = 0x2000u32;
            let iid = 0x2020u32;
            let guid_in = 0x2040u32;
            let guid_out = 0x2060u32;
            let s_desc = 0x2100u32;
            let s_src = 0x2140u32;
            let s_help = 0x2180u32;

            write_wstr(&mut ctx, s_desc, "Failed Sprocket");
            write_wstr(&mut ctx, s_src, "sprocket");
            write_wstr(&mut ctx, s_help, "sprocket.hlp");
            let test_guid: [u8; 16] = [
                0x1a, 0xba, 0x74, 0x94, 0x8b, 0x25, 0x0b, 0x49, 0xbc, 0x13, 0x51, 0x6e, 0x92, 0x39,
                0xac, 0xe0,
            ];
            ctx.memory.write::<[u8; 16]>(guid_in, test_guid);

            // CreateErrorInfo + QI + property setters/getters.
            assert_eq!(CreateErrorInfo(&mut ctx, 0), E_INVALIDARG);
            assert_eq!(CreateErrorInfo(&mut ctx, out), S_OK);
            let create = ctx.memory.read::<u32>(out);
            assert_ne!(create, 0);

            assert_eq!(ICreateErrorInfo::SetDescription(&mut ctx, create, 0), S_OK);
            assert_eq!(
                ICreateErrorInfo::SetDescription(&mut ctx, create, s_desc),
                S_OK
            );
            assert_eq!(ICreateErrorInfo::SetGUID(&mut ctx, create, guid_in), S_OK);
            assert_eq!(
                ICreateErrorInfo::SetHelpContext(&mut ctx, create, 0xDEAD_BEEF),
                S_OK
            );
            assert_eq!(ICreateErrorInfo::SetHelpFile(&mut ctx, create, 0), S_OK);
            assert_eq!(
                ICreateErrorInfo::SetHelpFile(&mut ctx, create, s_help),
                S_OK
            );
            assert_eq!(ICreateErrorInfo::SetSource(&mut ctx, create, 0), S_OK);
            assert_eq!(ICreateErrorInfo::SetSource(&mut ctx, create, s_src), S_OK);

            // QI to IErrorInfo & IUnknown & ISupportErrorInfo.
            ctx.memory.write::<[u8; 16]>(iid, IID_IERRORINFO);
            assert_eq!(
                ICreateErrorInfo::QueryInterface(&mut ctx, create, iid, out),
                S_OK
            );
            let err = ctx.memory.read::<u32>(out);
            assert_ne!(err, 0);

            ctx.memory.write::<[u8; 16]>(iid, IID_IUNKNOWN);
            assert_eq!(IErrorInfo::QueryInterface(&mut ctx, err, iid, out), S_OK);
            let unk = ctx.memory.read::<u32>(out);
            assert_eq!(unk, err);
            assert_eq!(IErrorInfo::Release(&mut ctx, unk), 2);

            ctx.memory.write::<[u8; 16]>(iid, IID_ISUPPORTERRORINFO);
            assert_eq!(IErrorInfo::QueryInterface(&mut ctx, err, iid, out), S_OK);
            let sup = ctx.memory.read::<u32>(out);
            assert_eq!(
                ISupportErrorInfo::InterfaceSupportsErrorInfo(&mut ctx, sup, guid_in),
                S_OK
            );
            assert_eq!(
                ISupportErrorInfo::InterfaceSupportsErrorInfo(&mut ctx, sup, iid),
                S_FALSE
            );
            assert_eq!(ISupportErrorInfo::Release(&mut ctx, sup), 2);

            // Read back properties through IErrorInfo.
            assert_eq!(IErrorInfo::GetGUID(&mut ctx, err, guid_out), S_OK);
            assert_eq!(ctx.memory.read::<[u8; 16]>(guid_out), test_guid);
            assert_eq!(IErrorInfo::GetHelpContext(&mut ctx, err, out), S_OK);
            assert_eq!(ctx.memory.read::<u32>(out), 0xDEAD_BEEF);

            assert_eq!(IErrorInfo::GetDescription(&mut ctx, err, out), S_OK);
            let b_desc = ctx.memory.read::<u32>(out);
            assert_eq!(read_bstr(&mut ctx, b_desc), "Failed Sprocket");
            SysFreeString(&mut ctx, b_desc);

            assert_eq!(IErrorInfo::GetSource(&mut ctx, err, out), S_OK);
            let b_src = ctx.memory.read::<u32>(out);
            assert_eq!(read_bstr(&mut ctx, b_src), "sprocket");
            SysFreeString(&mut ctx, b_src);

            assert_eq!(IErrorInfo::GetHelpFile(&mut ctx, err, out), S_OK);
            let b_help = ctx.memory.read::<u32>(out);
            assert_eq!(read_bstr(&mut ctx, b_help), "sprocket.hlp");
            SysFreeString(&mut ctx, b_help);

            // Release ICreateErrorInfo, SetErrorInfo, Release local ref, GetErrorInfo.
            assert_eq!(ICreateErrorInfo::Release(&mut ctx, create), 1);
            assert_eq!(SetErrorInfo(&mut ctx, 0, err), S_OK);
            assert_eq!(IErrorInfo::Release(&mut ctx, err), 1);

            // Another thread does not see this thread's error info.
            let orig_tid = ctx.thread_id;
            ctx.thread_id = orig_tid.wrapping_add(1);
            assert_eq!(GetErrorInfo(&mut ctx, 0, out), S_FALSE);
            assert_eq!(ctx.memory.read::<u32>(out), 0);
            ctx.thread_id = orig_tid;

            // Original thread retrieves and clears it.
            assert_eq!(GetErrorInfo(&mut ctx, 0, out), S_OK);
            let got = ctx.memory.read::<u32>(out);
            assert_eq!(got, err);
            assert_eq!(IErrorInfo::Release(&mut ctx, got), 0);

            // Second GetErrorInfo returns S_FALSE + NULL.
            assert_eq!(GetErrorInfo(&mut ctx, 0, out), S_FALSE);
            assert_eq!(ctx.memory.read::<u32>(out), 0);

            // Invalid reserved arguments.
            assert_eq!(SetErrorInfo(&mut ctx, 0, 0), S_OK);
            assert_eq!(GetErrorInfo(&mut ctx, 0xDEAD_BEEF, out), E_INVALIDARG);
            assert_eq!(SetErrorInfo(&mut ctx, 0xDEAD_BEEF, 0), E_INVALIDARG);
        },
    );
}

#[test]
fn m13_thread_exit_releases_errorinfo_and_m14_unreadable_setters() {
    in_own_process(
        concat!(
            module_path!(),
            "::m13_thread_exit_releases_errorinfo_and_m14_unreadable_setters"
        ),
        || {
            let mut ctx = context_with(0x40000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x30000);
            register_errorinfo();

            let out = 0x2000u32;
            let iid = 0x2020u32;
            let s_src = 0x2100u32;
            let s_desc = 0x2140u32;
            let s_help = 0x2180u32;
            write_wstr(&mut ctx, s_src, "kept_src");
            write_wstr(&mut ctx, s_desc, "kept_desc");
            write_wstr(&mut ctx, s_help, "kept_help");

            assert_eq!(CreateErrorInfo(&mut ctx, out), S_OK);
            let create = ctx.memory.read::<u32>(out);
            assert_eq!(ICreateErrorInfo::SetSource(&mut ctx, create, s_src), S_OK);
            assert_eq!(
                ICreateErrorInfo::SetDescription(&mut ctx, create, s_desc),
                S_OK
            );
            assert_eq!(
                ICreateErrorInfo::SetHelpFile(&mut ctx, create, s_help),
                S_OK
            );

            // M14: unreadable non-NULL pointers fail with E_INVALIDARG and preserve fields.
            let bad = 0xDEAD_BEE0u32;
            assert_eq!(
                ICreateErrorInfo::SetSource(&mut ctx, create, bad),
                E_INVALIDARG
            );
            assert_eq!(
                ICreateErrorInfo::SetDescription(&mut ctx, create, bad),
                E_INVALIDARG
            );
            assert_eq!(
                ICreateErrorInfo::SetHelpFile(&mut ctx, create, bad),
                E_INVALIDARG
            );

            ctx.memory.write::<[u8; 16]>(iid, IID_IERRORINFO);
            assert_eq!(
                ICreateErrorInfo::QueryInterface(&mut ctx, create, iid, out),
                S_OK
            );
            let err = ctx.memory.read::<u32>(out);

            assert_eq!(IErrorInfo::GetSource(&mut ctx, err, out), S_OK);
            let b = ctx.memory.read::<u32>(out);
            assert_eq!(read_bstr(&mut ctx, b), "kept_src");
            SysFreeString(&mut ctx, b);

            assert_eq!(IErrorInfo::GetDescription(&mut ctx, err, out), S_OK);
            let b = ctx.memory.read::<u32>(out);
            assert_eq!(read_bstr(&mut ctx, b), "kept_desc");
            SysFreeString(&mut ctx, b);

            assert_eq!(IErrorInfo::GetHelpFile(&mut ctx, err, out), S_OK);
            let b = ctx.memory.read::<u32>(out);
            assert_eq!(read_bstr(&mut ctx, b), "kept_help");
            SysFreeString(&mut ctx, b);

            // M13: SetErrorInfo bumps refcount (2 -> 3); ole32::thread_exiting releases and clears
            // the thread's error slot without leaking the object.
            assert_eq!(ICreateErrorInfo::Release(&mut ctx, create), 1);
            assert_eq!(SetErrorInfo(&mut ctx, 0, err), S_OK);
            // Local ref + thread slot = 2; AddRef/Release confirms refcount is 2.
            assert_eq!(IErrorInfo::AddRef(&mut ctx, err), 3);
            assert_eq!(IErrorInfo::Release(&mut ctx, err), 2);

            crate::ole32::thread_exiting(&mut ctx);

            // Thread slot is now cleared and refcount dropped to 1 (only our local ref left).
            assert_eq!(GetErrorInfo(&mut ctx, 0, out), S_FALSE);
            assert_eq!(ctx.memory.read::<u32>(out), 0);
            assert_eq!(IErrorInfo::Release(&mut ctx, err), 0);
        },
    );
}

#[test]
fn x8_x15_real_thread_return_releases_errorinfo() {
    in_own_process(
        concat!(
            module_path!(),
            "::x8_x15_real_thread_return_releases_errorinfo"
        ),
        || {
            let mut ctx = crate::test_util::context_of(0x200_0000);
            crate::kernel32::init_state(0x40_0000, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x60_0000, 0x20_0000);
            crate::crash::set_context(&ctx);
            let first = crate::kernel32::first_thread_object(ctx.thread_id);
            crate::kernel32::lock().objects.add(first);
            crate::gil::install();
            register_errorinfo();

            let out = 0x50_0000u32;
            let iid = 0x50_0020u32;
            assert_eq!(CreateErrorInfo(&mut ctx, out), S_OK);
            let create = ctx.memory.read::<u32>(out);
            ctx.memory.write::<[u8; 16]>(iid, IID_IERRORINFO);
            assert_eq!(
                ICreateErrorInfo::QueryInterface(&mut ctx, create, iid, out),
                S_OK
            );
            let err = ctx.memory.read::<u32>(out);
            assert_eq!(ICreateErrorInfo::Release(&mut ctx, create), 1);

            let (handle, _) = crate::kernel32::lock().create_thread(
                &mut ctx,
                "errinfo-return-worker".into(),
                false,
                move |ctx| {
                    assert_eq!(SetErrorInfo(ctx, 0, err), S_OK);
                    // Return normally without ExitThread or GetErrorInfo.
                },
            );
            assert_eq!(
                crate::kernel32::WaitForSingleObject(&mut ctx, handle, 5000),
                0
            );
            crate::kernel32::CloseHandle(&mut ctx, handle);

            // Thread return must have released the thread slot's reference so only our ref remains.
            assert_eq!(IErrorInfo::Release(&mut ctx, err), 0);
        },
    );
}
