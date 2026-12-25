//! Parallel-mode and lock-ordering regression tests for Direct3D 8.

use super::edge_tests::{device, setup};
use super::*;
use crate::d3d9::shader::{asm, reg};

const A: u32 = 0x2000;
const OUT: u32 = 0x5000;

fn write_words(ctx: &mut Context, addr: u32, words: &[u32]) {
    for (i, &w) in words.iter().enumerate() {
        ctx.memory.write::<u32>(addr + i as u32 * 4, w);
    }
}

fn out(ctx: &Context) -> u32 {
    ctx.memory.read::<u32>(OUT)
}

/// H139: releasing a d3d8 device while a vertex shader, pixel shader, and state block remain in
/// `d3d8::HANDLES` must defer `d3d8::on_device_freed` until `d3d9::STATE` (rank 33) is unlocked.
/// Calling `on_device_freed` while holding `d3d9::STATE` both violated the lock-rank DAG (rank 31
/// `d3d8::HANDLES` under rank 33 `d3d9::STATE`) and self-deadlocked when `drop_handles` re-entered
/// `d3d9::release`.
#[test]
fn nolock_h139_release_device_with_shaders_and_stateblock_avoids_deadlock() {
    crate::test_util::in_own_process_with_env(
        concat!(
            module_path!(),
            "::nolock_h139_release_device_with_shaders_and_stateblock_avoids_deadlock"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut ctx = setup();
            let (_, dev) = device(&mut ctx);

            // Leave one vertex shader, one pixel shader, and one state block alive in HANDLES.
            let decl = [
                0x2000_0000, // D3DVSD_STREAM(0)
                0x4002_0000, // D3DVSD_REG(v0, FLOAT3)
                0x4004_0005, // D3DVSD_REG(v5, D3DCOLOR)
                translate::D3DVSD_END,
            ];
            let vs_code = [
                asm::vs(1, 1),
                asm::ins(crate::d3d9::shader::op::MOV),
                asm::dst(reg::RASTOUT, 0, 0xf),
                asm::src(reg::INPUT, 0, "xyzw", 0),
                asm::ins(crate::d3d9::shader::op::MOV),
                asm::dst(reg::ATTROUT, 0, 0xf),
                asm::src(reg::INPUT, 5, "xyzw", 0),
                0x0000_ffff,
            ];
            write_words(&mut ctx, A, &decl);
            write_words(&mut ctx, A + 0x100, &vs_code);
            assert_eq!(
                IDirect3DDevice8::CreateVertexShader(&mut ctx, dev, A, A + 0x100, OUT, 0),
                S_OK
            );
            let vs = out(&ctx);
            assert!(vs > translate::VS_HIGHESTFIXEDFXF);

            let ps_code = [
                asm::ps(1, 1),
                asm::ins(crate::d3d9::shader::op::MOV),
                asm::dst(reg::TEMP, 0, 0xf),
                asm::src(reg::INPUT, 0, "xyzw", 0),
                0x0000_ffff,
            ];
            write_words(&mut ctx, A + 0x200, &ps_code);
            assert_eq!(
                IDirect3DDevice8::CreatePixelShader(&mut ctx, dev, A + 0x200, OUT),
                S_OK
            );
            let ps = out(&ctx);
            assert!(ps > translate::VS_HIGHESTFIXEDFXF);

            assert_eq!(
                IDirect3DDevice8::CreateStateBlock(&mut ctx, dev, 1, OUT),
                S_OK
            );
            let sb = out(&ctx);
            assert_ne!(sb, 0);

            let d3d9_objs: Vec<u32> = super::with_handles(|h| {
                h.entries
                    .iter()
                    .flat_map(|e| match e {
                        super::Entry::Vs(v) => vec![v.shader, v.decl],
                        super::Entry::Ps(o, _) | super::Entry::Sb(o) => vec![*o],
                        super::Entry::Free => Vec::new(),
                    })
                    .filter(|&o| o != 0)
                    .collect()
            });
            assert_eq!(d3d9_objs.len(), 4);

            // Releasing the device must clear HANDLES and release every underlying d3d9 object
            // without tripping `lock_audit` or self-deadlocking on `d3d9::STATE`.
            assert_eq!(IDirect3DDevice8::Release(&mut ctx, dev), 0);
            assert_eq!(super::with_handles(|h| (h.device, h.entries.len())), (0, 0));
            let st = d3d9::lock();
            for obj in d3d9_objs {
                assert!(
                    !st.objects.contains_key(&obj),
                    "d3d8 handle d3d9 object {obj:#x} leaked after device release"
                );
            }
        },
    );
}
