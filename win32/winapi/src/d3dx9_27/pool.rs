//! ID3DXEffectPool (D3DXCreateEffectPool), as Wine has it: dlls/d3dx9_36/effect.c. The pool is
//! IUnknown with a count; an effect created with one holds a reference and returns it from
//! GetPool. Wine also shares the values of parameters marked `shared` between the effects of one
//! pool (d3dx_pool_sync_shared_parameter); winapi's effects keep their own values: a faked! site
//! for each effect created with a pool.

use super::*;

/// include/d3dx9effect.h IID_ID3DXEffectPool.
pub const IID_ID3DXEFFECTPOOL: [u8; 16] = guid(
    0x9537ab04,
    0x3250,
    0x412e,
    [0x82, 0x13, 0xfc, 0xd2, 0xf8, 0x67, 0x79, 0x33],
);

#[derive(Default)]
struct Pools(HashMap<u32, u32>);
static POOLS: Mutex<Option<Pools>> = Mutex::new(None);

fn pools() -> LockedState<Pools> {
    LockedState::from_or_init(&POOLS, Default::default)
}

/// Whether `pool` is one of this module's pools (Wine asserts the vtable).
pub fn is_pool(pool: u32) -> bool {
    pools().0.contains_key(&pool)
}

/// HRESULT (ID3DXEffectPool **pool)
// Wine: dlls/d3dx9_36/effect.c D3DXCreateEffectPool
#[win32_derive::dllexport]
pub fn D3DXCreateEffectPool(ctx: &mut Context, pool: u32) -> u32 {
    note("D3DXCreateEffectPool");
    if pool == 0 {
        return D3DERR_INVALIDCALL;
    }
    let obj = ID3DXEffectPool::new(ctx);
    pools().0.insert(obj, 1);
    ctx.memory.write::<u32>(pool, obj);
    S_OK
}

pub mod ID3DXEffectPool {
    use super::*;

    com_methods!("ID3DXEffectPool", ["QueryInterface", "AddRef", "Release"]);

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object(
            ctx,
            DLL,
            unsafe { &mut *std::ptr::addr_of_mut!(VTABLE) },
            EXPORTS,
        )
    }

    /// HRESULT (REFIID riid; void **out)
    // Wine: d3dx_effect_pool_QueryInterface: IUnknown and IID_ID3DXEffectPool.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
        note("ID3DXEffectPool::QueryInterface");
        // Wine: dlls/d3dx9_36/effect.c d3dx_effect_pool_QueryInterface leaves *out on a miss.
        // provenance: wine-informed dlls/d3dx9_36/effect.c d3dx_effect_pool_QueryInterface
        query(ctx, this, riid, out, &[IID_ID3DXEFFECTPOOL], AddRef, false)
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/effect.c d3dx_effect_pool_AddRef
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXEffectPool::AddRef");
        pools().0.get_mut(&this).map_or(0, |n| {
            *n = n.wrapping_add(1);
            *n
        })
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/effect.c d3dx_effect_pool_Release
    #[win32_derive::dllexport]
    pub fn Release(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXEffectPool::Release");
        let mut st = pools();
        let Some(n) = st.0.get_mut(&this) else {
            return 0;
        };
        *n = n.saturating_sub(1);
        let n = *n;
        if n == 0 {
            st.0.remove(&this);
        }
        n
    }
}

/// Wine's tests/effect.c test_create_effect_and_pool's pool checks: D3DXCreateEffectPool,
/// QueryInterface, an effect created in the pool holding it, GetPool.
#[cfg(test)]
mod tests {
    use super::super::image_tests::big_context;
    use super::super::tests::TINY;
    use super::*;
    use crate::test_util::in_own_process;

    const DEV: u32 = 0x77;
    const SRC: u32 = 0x40_0000;
    const OUT: u32 = 0x3000;
    const OUT2: u32 = 0x3004;
    const IID: u32 = 0x3010;

    #[test]
    fn effect_pool() {
        in_own_process(concat!(module_path!(), "::effect_pool"), || {
            let mut ctx = big_context();
            unsafe {
                ID3DXEffectPool::VTABLE = crate::test_util::RET;
                ID3DXEffect::VTABLE = crate::test_util::RET;
                crate::d3d9::IDirect3DVertexShader9::VTABLE = crate::test_util::RET;
                crate::d3d9::IDirect3DPixelShader9::VTABLE = crate::test_util::RET;
            }
            let c = &mut ctx;
            assert_eq!(D3DXCreateEffectPool(c, 0), D3DERR_INVALIDCALL);
            assert_eq!(D3DXCreateEffectPool(c, OUT), S_OK);
            let pool = c.memory.read::<u32>(OUT);
            assert_eq!(ID3DXEffectPool::Release(c, pool), 0);
            assert_eq!(D3DXCreateEffectPool(c, OUT), S_OK);
            let pool = c.memory.read::<u32>(OUT);
            assert!(crate::guest::write_bytes(&mut c.memory, SRC, TINY));
            let n = TINY.len() as u32;
            // No effect asked for: D3D_OK.
            assert_eq!(D3DXCreateEffect(c, DEV, SRC, n, 0, 0, 0, pool, 0, 0), S_OK);
            assert!(crate::guest::write_bytes(
                &mut c.memory,
                IID,
                &IID_ID3DXEFFECTPOOL
            ));
            assert_eq!(ID3DXEffectPool::QueryInterface(c, pool, IID, OUT2), S_OK);
            assert_eq!(c.memory.read::<u32>(OUT2), pool);
            assert_eq!(ID3DXEffectPool::Release(c, pool), 1);
            // An effect in the pool holds a reference and gives it back from GetPool.
            assert_eq!(
                D3DXCreateEffect(c, DEV, SRC, n, 0, 0, 0, pool, OUT2, 0),
                S_OK
            );
            let effect = c.memory.read::<u32>(OUT2);
            assert_eq!(ID3DXEffect::GetPool(c, effect, 0), D3DERR_INVALIDCALL);
            assert_eq!(ID3DXEffect::GetPool(c, effect, OUT2), S_OK);
            assert_eq!(c.memory.read::<u32>(OUT2), pool);
            assert_eq!(ID3DXEffectPool::Release(c, pool), 2);
            assert_eq!(ID3DXEffect::Release(c, effect), 0);
            assert_eq!(ID3DXEffectPool::Release(c, pool), 0);
            // Without a pool, GetPool is NULL.
            assert_eq!(D3DXCreateEffect(c, DEV, SRC, n, 0, 0, 0, 0, OUT2, 0), S_OK);
            let effect = c.memory.read::<u32>(OUT2);
            c.memory.write::<u32>(OUT, 0x1234);
            assert_eq!(ID3DXEffect::GetPool(c, effect, OUT), S_OK);
            assert_eq!(c.memory.read::<u32>(OUT), 0);
            assert_eq!(ID3DXEffect::Release(c, effect), 0);
        });
    }
}
