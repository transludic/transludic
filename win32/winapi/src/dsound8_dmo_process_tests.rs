//! Custom DMO IMediaObjectInPlace::Process invocation on Play (Wine: dlls/dsound/tests/dsound8.c).

use super::*;
use crate::test_util::{context_with, in_own_process};
use runtime::Cont;
use std::sync::atomic::{AtomicU32, Ordering};

const DMO_OBJ: u32 = 0x4000;
const DMO_VTBL: u32 = 0x4020;
const INPLACE_OBJ: u32 = 0x4100;
const INPLACE_VTBL: u32 = 0x4120;
const BUF_OBJ: u32 = 0x4200;
const PCM_ADDR: u32 = 0x4400;

const FN_QI: u32 = 0x6000;
const FN_RELEASE: u32 = 0x6004;
const FN_DISCONTINUITY: u32 = 0x6008;
const FN_PROCESS: u32 = 0x600c;

static GOT_DISC: AtomicU32 = AtomicU32::new(0);
static GOT_PROCESS: AtomicU32 = AtomicU32::new(0);
static GOT_RELEASE: AtomicU32 = AtomicU32::new(0);

fn dmo_qi(ctx: &mut Context) -> Cont {
    let ret = ctx.pop32();
    let _this = ctx.pop32();
    let riid = ctx.pop32();
    let out = ctx.pop32();
    if read_guid(ctx, riid) == Some(IID_IMEDIAOBJECTINPLACE) {
        ctx.memory.write::<u32>(out, INPLACE_OBJ);
        ctx.cpu.regs.eax = S_OK;
    } else {
        ctx.memory.write::<u32>(out, 0);
        ctx.cpu.regs.eax = E_NOINTERFACE;
    }
    ctx.indirect32(ret)
}

fn dmo_release(ctx: &mut Context) -> Cont {
    let ret = ctx.pop32();
    let _this = ctx.pop32();
    GOT_RELEASE.fetch_add(1, Ordering::Relaxed);
    ctx.cpu.regs.eax = 1;
    ctx.indirect32(ret)
}

fn dmo_discontinuity(ctx: &mut Context) -> Cont {
    let ret = ctx.pop32();
    let _this = ctx.pop32();
    let _idx = ctx.pop32();
    GOT_DISC.fetch_add(1, Ordering::Relaxed);
    ctx.cpu.regs.eax = S_OK;
    ctx.indirect32(ret)
}

fn dmo_process(ctx: &mut Context) -> Cont {
    let ret = ctx.pop32();
    let _this = ctx.pop32();
    let size = ctx.pop32();
    let data = ctx.pop32();
    let start_lo = ctx.pop32();
    let start_hi = ctx.pop32();
    let flags = ctx.pop32();
    assert_eq!(start_lo, 0);
    assert_eq!(start_hi, 0);
    assert_eq!(flags, 0);
    assert!(size >= 4);
    let first4: [u8; 4] = ctx.memory.read(data);
    assert_eq!(first4, [0xad, 0x10, 0xda, 0x7a]);
    GOT_PROCESS.fetch_add(1, Ordering::Relaxed);
    ctx.cpu.regs.eax = 1; // S_FALSE
    ctx.indirect32(ret)
}

#[test]
fn custom_dmo_inplace_process_receives_buffer_pcm() {
    in_own_process(
        concat!(
            module_path!(),
            "::custom_dmo_inplace_process_receives_buffer_pcm"
        ),
        || {
            let mut ctx = context_with(0x4_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, 0x2_0000);
            ctx.blocks = crate::reserved::with_reserved(vec![
                (FN_QI, dmo_qi as runtime::ContFn),
                (FN_RELEASE, dmo_release),
                (FN_DISCONTINUITY, dmo_discontinuity),
                (FN_PROCESS, dmo_process),
            ]);

            ctx.memory.write::<u32>(DMO_OBJ, DMO_VTBL);
            ctx.memory.write::<u32>(DMO_VTBL, FN_QI);
            ctx.memory.write::<u32>(DMO_VTBL + 17 * 4, FN_DISCONTINUITY);

            ctx.memory.write::<u32>(INPLACE_OBJ, INPLACE_VTBL);
            ctx.memory.write::<u32>(INPLACE_VTBL + 2 * 4, FN_RELEASE);
            ctx.memory.write::<u32>(INPLACE_VTBL + 3 * 4, FN_PROCESS);

            ctx.memory
                .write::<[u8; 4]>(PCM_ADDR, [0xad, 0x10, 0xda, 0x7a]);
            dsound::insert_test_buffer_with_pcm(BUF_OBJ, PCM_ADDR, 64);

            {
                let mut fx = lock_fx();
                let id = fx.next_id;
                fx.next_id = fx.next_id.wrapping_add(1);
                fx.entries.push(FxEntry {
                    id,
                    buffer: BUF_OBJ,
                    filters: vec![Filter {
                        clsid: [0x11; 16],
                        obj: DMO_OBJ,
                    }],
                    in_use: 0,
                    retired: false,
                });
            }

            fx_discontinuity(&mut ctx, BUF_OBJ);
            assert_eq!(GOT_DISC.load(Ordering::Relaxed), 1);
            assert_eq!(GOT_PROCESS.load(Ordering::Relaxed), 1);
            assert_eq!(GOT_RELEASE.load(Ordering::Relaxed), 1);
        },
    );
}
