// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
use runtime::Context;

use super::*;
use crate::Uptr;
use crate::recorded3625::{DOOM, DOOM64, row};
use crate::test_util::in_own_process;

const BASE: u32 = 0x2_0000;
const BUF: u32 = 0x3_0000;
const GOT: u32 = 0x3_1000;

fn process() -> Context {
    const SIZE: u32 = 0x4_0000;
    let ctx = crate::test_util::context_of(SIZE as usize);
    init_state(BASE, 0..0);
    ctx
}

#[test]
fn enum_processes_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::enum_processes_as_recorded"),
        || {
            let mut ctx = process();
            let own = GetCurrentProcessId(&mut ctx);
            for (cb, got, label) in [(4096, 4, ""), (8, 4, " 8 bytes"), (6, 4, " 6 bytes")] {
                ctx.memory.write::<[u32; 3]>(BUF, [0xcccc_cccc; 3]);
                ctx.memory.write::<u32>(GOT, 7);
                SetLastError(&mut ctx, 0xdead_beef);
                let ok = K32EnumProcesses(&mut ctx, BUF, cb, GOT);
                let want = row(DOOM, &format!("K32EnumProcesses{label}"));
                assert!(want.starts_with(&format!("{}, error deadbeef", u32::from(ok))));
                assert_eq!(GetLastError(&mut ctx), 0xdead_beef);
                // A test process has no parent of ours and no children: itself alone.
                assert_eq!(ctx.memory.read::<u32>(GOT), got);
                assert_eq!(ctx.memory.read::<u32>(BUF), own);
                assert_eq!(ctx.memory.read::<u32>(BUF + 4), 0xcccc_cccc);
            }
            ctx.memory.write::<u32>(GOT, 7);
            assert!(K32EnumProcesses(&mut ctx, BUF, 0, GOT));
            assert_eq!(ctx.memory.read::<u32>(GOT), 0);
            assert!(!K32EnumProcesses(&mut ctx, 0, 8, GOT));
            assert!(!K32EnumProcesses(&mut ctx, BUF, 8, 0));
        },
    );
}

#[test]
fn pc_to_file_header_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::pc_to_file_header_as_recorded"),
        || {
            let mut ctx = process();
            // An image of 0x1000 bytes: e_lfanew, then SizeOfImage in the NT header.
            ctx.memory.write::<u32>(BASE + 0x3c, 0x40);
            ctx.memory.write::<u32>(BASE + 0x40 + 0x50, 0x1000);
            for (pc, label) in [
                (BASE + 0x800, "own code"),
                (BASE, "module base"),
                (BUF, "stack"),
                (0, "NULL"),
            ] {
                ctx.memory.write::<u32>(GOT, 1);
                let found = RtlPcToFileHeader(&mut ctx, Uptr(pc.into()), GOT);
                let want = row(DOOM, &format!("RtlPcToFileHeader {label}"));
                let got = format!(
                    "returns the module {}, NULL {}, base equal {}",
                    u32::from(found == BASE),
                    u32::from(found == 0),
                    u32::from(ctx.memory.read::<u32>(GOT) == found)
                );
                assert_eq!(got, want, "{label}");
            }
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn pc_to_file_header_for_a_64_bit_caller() {
    in_own_process(
        concat!(module_path!(), "::pc_to_file_header_for_a_64_bit_caller"),
        || {
            let mut ctx = process();
            ctx.memory.write::<u32>(BASE + 0x3c, 0x40);
            ctx.memory.write::<u32>(BASE + 0x40 + 0x50, 0x1000);
            let call = |ctx: &mut Context, pc: u64| {
                ctx.memory.write::<u64>(GOT, 0xcccc_cccc_cccc_cccc);
                let found =
                    crate::test_util::call_win64(ctx, RtlPcToFileHeader_win64, &[pc, GOT.into()]);
                assert_eq!(ctx.memory.read::<u64>(GOT), found);
                found
            };
            assert_eq!(call(&mut ctx, u64::from(BASE) + 4), u64::from(BASE));
            // Above 4 GB there is no module of ours, whatever the low half says.
            assert_eq!(call(&mut ctx, 0x1_0000_0000 + u64::from(BASE)), 0);
        },
    );
}

/// The row a QueryActCtxW call of the probe prints, from our answer.
fn printed(ok: bool, error: u32, got: u32, buffer: Option<&[u8]>) -> String {
    let mut s = format!("{}, error {error:x}, got {got}", u32::from(ok));
    if let Some(buffer) = buffer {
        s.push_str(", bytes");
        if ok {
            for b in buffer {
                s.push_str(&format!(" {b:02x}"));
            }
        }
    }
    s
}

#[test]
fn query_act_ctx_classes_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::query_act_ctx_classes_as_recorded"),
        || {
            let mut ctx = process();
            for class in 0..=8 {
                ctx.memory.write::<[u8; 64]>(BUF, [0xcc; 64]);
                ctx.memory.write::<u32>(GOT, 7);
                SetLastError(&mut ctx, 0xdead_beef);
                let ok = QueryActCtxW(&mut ctx, 0, Uptr(0), 0, class, BUF, Uptr(2048), GOT);
                let buffer = ctx.memory.read::<[u8; 40]>(BUF);
                let (error, got) = (GetLastError(&mut ctx), ctx.memory.read::<u32>(GOT));
                let got = printed(ok, error, got, Some(&buffer));
                let want = row(DOOM, &format!("QueryActCtxW NULL context, class {class}"));
                assert_eq!(got.trim_end(), want.trim_end(), "class {class}");
            }
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn query_act_ctx_classes_for_a_64_bit_caller() {
    in_own_process(
        concat!(
            module_path!(),
            "::query_act_ctx_classes_for_a_64_bit_caller"
        ),
        || {
            let mut ctx = process();
            for class in 0..=8u32 {
                ctx.memory.write::<[u8; 64]>(BUF, [0xcc; 64]);
                ctx.memory.write::<u64>(GOT, 7);
                SetLastError(&mut ctx, 0xdead_beef);
                let ok = crate::test_util::call_win64(
                    &mut ctx,
                    QueryActCtxW_win64,
                    &[0, 0, 0, class.into(), BUF.into(), 2048, GOT.into()],
                ) != 0;
                let buffer = ctx.memory.read::<[u8; 40]>(BUF);
                let got = u32::try_from(ctx.memory.read::<u64>(GOT)).unwrap_or(u32::MAX);
                let error = GetLastError(&mut ctx);
                let got = printed(ok, error, got, Some(&buffer));
                let want = row(DOOM64, &format!("QueryActCtxW NULL context, class {class}"));
                assert_eq!(got.trim_end(), want.trim_end(), "class {class}");
            }
        },
    );
}

#[test]
fn query_act_ctx_arguments_as_recorded() {
    in_own_process(
        concat!(module_path!(), "::query_act_ctx_arguments_as_recorded"),
        || {
            let mut ctx = process();
            // (label, flags, context, class, buffer, its size, the size pointer)
            #[rustfmt::skip]
            let calls = [
                ("basic, 4 bytes", 0, 0, 1, BUF, 4, GOT),
                ("basic, no size pointer", 0, 0, 1, BUF, 2048, 0),
                ("basic, NULL buffer", 0, 0, 1, 0, 0, GOT),
                ("detailed, 0 bytes", 0, 0, 2, BUF, 0, GOT),
                ("detailed, 0 bytes, no size pointer", 0, 0, 2, BUF, 0, 0),
                ("QUERY_ACTCTX_FLAG_ACTCTX_IS_HMODULE own", 8, BASE, 1, BUF, 2048, GOT),
                ("QUERY_ACTCTX_FLAG_ACTCTX_IS_ADDRESS own", 0x10, BASE, 1, BUF, 2048, GOT),
                ("QUERY_ACTCTX_FLAG_USE_ACTIVE_ACTCTX", 4, 0, 1, BUF, 2048, GOT),
                ("active with a handle", 4, BASE, 1, BUF, 2048, GOT),
                ("flags 0x100", 0x100, 0, 1, BUF, 2048, GOT),
                ("class 99", 0, 0, 99, BUF, 2048, GOT),
                ("assembly 5", 0, 0, 3, BUF, 2048, GOT),
            ];
            for (label, flags, context, class, buffer, len, size_at) in calls {
                ctx.memory.write::<u32>(GOT, 7);
                SetLastError(&mut ctx, 0xdead_beef);
                let ok = QueryActCtxW(
                    &mut ctx,
                    flags,
                    Uptr(context.into()),
                    0,
                    class,
                    buffer,
                    Uptr(len),
                    size_at,
                );
                let (error, got) = (GetLastError(&mut ctx), ctx.memory.read::<u32>(GOT));
                let want = row(DOOM, &format!("QueryActCtxW {label}"));
                assert_eq!(printed(ok, error, got, None), want.trim_end(), "{label}");
            }
        },
    );
}
