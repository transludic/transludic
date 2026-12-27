//! ID3DXEffectCompiler and ID3DXBuffer against Wine (wine-12.0-rc1 dlls/d3dx9_36): their
//! QueryInterface (issue 993), CompileEffect without an effect out pointer (issues 996, 1215).

use super::image_tests::big_context;
use super::*;
use crate::test_util::in_own_process;
use runtime::Context;

const SRC: u32 = 0x40_0000;
const OUT: u32 = 0x3000;
const ERR: u32 = 0x3004;
const CT: u32 = 0x3008;
const IID: u32 = 0x3010;

fn setup() -> Context {
    let ctx = big_context();
    unsafe {
        ID3DXEffectCompiler::VTABLE = crate::test_util::RET;
        ID3DXBuffer::VTABLE = crate::test_util::RET;
    }
    // No store directory: CompileEffect finds no compiled effect.
    unsafe { envvar::set_var("THESEUS_FX_STORE", "theseus-compiler-tests-no-such-store") };
    ctx
}

fn put_iid(ctx: &mut Context, iid: &[u8; 16]) {
    assert!(crate::guest::write_bytes(&mut ctx.memory, IID, iid));
}

fn compiler(ctx: &mut Context) -> u32 {
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        SRC,
        b"technique t {}\0"
    ));
    assert_eq!(
        D3DXCreateEffectCompiler(ctx, SRC, 14, 0, 0, 0, CT, ERR),
        S_OK
    );
    ctx.memory.read(CT)
}

const E_NOINTERFACE: u32 = 0x8000_4002;

/// Wine: effect.c ID3DXEffectCompilerImpl_QueryInterface answers IUnknown and
/// ID3DXEffectCompiler; any other IID is E_NOINTERFACE with *object NULL.
#[test]
fn compiler_query_interface() {
    in_own_process(
        concat!(module_path!(), "::compiler_query_interface"),
        || {
            let mut ctx = setup();
            let c = &mut ctx;
            let comp = compiler(c);
            for iid in [&IID_ID3DXEFFECTCOMPILER, &IID_IUNKNOWN] {
                put_iid(c, iid);
                c.memory.write::<u32>(OUT, 0);
                assert_eq!(ID3DXEffectCompiler::QueryInterface(c, comp, IID, OUT), S_OK);
                assert_eq!(c.memory.read::<u32>(OUT), comp);
            }
            // Two QueryInterface calls took two references.
            assert_eq!(ID3DXEffectCompiler::Release(c, comp), 2);
            assert_eq!(ID3DXEffectCompiler::Release(c, comp), 1);
            // ID3DXEffect and ID3DXBaseEffect aren't the compiler.
            for iid in [
                &ID3DXEffect::IID_ID3DXEFFECT_27,
                &IID_ID3DXBUFFER,
                &[0x11; 16],
            ] {
                put_iid(c, iid);
                c.memory.write::<u32>(OUT, 0x1234);
                assert_eq!(
                    ID3DXEffectCompiler::QueryInterface(c, comp, IID, OUT),
                    E_NOINTERFACE
                );
                assert_eq!(c.memory.read::<u32>(OUT), 0);
            }
            assert_eq!(ID3DXEffectCompiler::Release(c, comp), 0);
        },
    );
}

/// Wine: core.c ID3DXBufferImpl_QueryInterface answers IUnknown and ID3DXBuffer; any other IID
/// is E_NOINTERFACE with *out NULL.
#[test]
fn buffer_query_interface() {
    in_own_process(concat!(module_path!(), "::buffer_query_interface"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let buf = new_buffer(c, b"abc").unwrap();
        for iid in [&IID_ID3DXBUFFER, &IID_IUNKNOWN] {
            put_iid(c, iid);
            c.memory.write::<u32>(OUT, 0);
            assert_eq!(ID3DXBuffer::QueryInterface(c, buf, IID, OUT), S_OK);
            assert_eq!(c.memory.read::<u32>(OUT), buf);
        }
        assert_eq!(ID3DXBuffer::Release(c, buf), 2);
        assert_eq!(ID3DXBuffer::Release(c, buf), 1);
        for iid in [&IID_ID3DXEFFECTCOMPILER, &[0x11; 16]] {
            put_iid(c, iid);
            c.memory.write::<u32>(OUT, 0x1234);
            assert_eq!(ID3DXBuffer::QueryInterface(c, buf, IID, OUT), E_NOINTERFACE);
            assert_eq!(c.memory.read::<u32>(OUT), 0);
        }
        assert_eq!(ID3DXBuffer::Release(c, buf), 0);
    });
}

const E_NOTIMPL: u32 = 0x8000_4001;

/// Wine: effect.c ID3DXEffectCompilerImpl_Set* (SetValue ... SetLiteral) are FIXME stubs that
/// return E_NOTIMPL, as the Get* ones (issue 995).
#[test]
fn compiler_setters_are_not_implemented() {
    in_own_process(
        concat!(module_path!(), "::compiler_setters_are_not_implemented"),
        || {
            let mut ctx = setup();
            let c = &mut ctx;
            let k = compiler(c);
            let (p, d) = (0x5000, 0x5100);
            use ID3DXEffectCompiler as C;
            assert_eq!(C::SetValue(c, k, p, d, 4), E_NOTIMPL);
            assert_eq!(C::SetBool(c, k, p, 1), E_NOTIMPL);
            assert_eq!(C::SetBoolArray(c, k, p, d, 2), E_NOTIMPL);
            assert_eq!(C::SetInt(c, k, p, 3), E_NOTIMPL);
            assert_eq!(C::SetIntArray(c, k, p, d, 2), E_NOTIMPL);
            assert_eq!(C::SetFloat(c, k, p, 1.5), E_NOTIMPL);
            assert_eq!(C::SetFloatArray(c, k, p, d, 2), E_NOTIMPL);
            assert_eq!(C::SetVector(c, k, p, d), E_NOTIMPL);
            assert_eq!(C::SetVectorArray(c, k, p, d, 2), E_NOTIMPL);
            assert_eq!(C::SetMatrix(c, k, p, d), E_NOTIMPL);
            assert_eq!(C::SetMatrixArray(c, k, p, d, 2), E_NOTIMPL);
            assert_eq!(C::SetMatrixPointerArray(c, k, p, d, 2), E_NOTIMPL);
            assert_eq!(C::SetMatrixTranspose(c, k, p, d), E_NOTIMPL);
            assert_eq!(C::SetMatrixTransposeArray(c, k, p, d, 2), E_NOTIMPL);
            assert_eq!(C::SetMatrixTransposePointerArray(c, k, p, d, 2), E_NOTIMPL);
            assert_eq!(C::SetString(c, k, p, d), E_NOTIMPL);
            assert_eq!(C::SetTexture(c, k, p, d), E_NOTIMPL);
            assert_eq!(C::SetArrayRange(c, k, p, 0, 1), E_NOTIMPL);
            assert_eq!(C::SetLiteral(c, k, p, 1), E_NOTIMPL);
        },
    );
}

/// Buffers still alive.
fn live_buffers() -> usize {
    lock().buffers.len()
}

/// CompileEffect with a NULL effect out pointer makes no buffer, so none leaks (issues 996,
/// 1215); with one it hands back the buffer, which Release frees.
#[test]
fn compile_effect_without_out_pointer() {
    in_own_process(
        concat!(module_path!(), "::compile_effect_without_out_pointer"),
        || {
            let mut ctx = setup();
            let c = &mut ctx;
            let k = compiler(c);
            let before = live_buffers();
            assert_eq!(ID3DXEffectCompiler::CompileEffect(c, k, 0, 0, ERR), S_OK);
            assert_eq!(live_buffers(), before);
            assert_eq!(ID3DXEffectCompiler::CompileEffect(c, k, 0, OUT, ERR), S_OK);
            assert_eq!(live_buffers(), before + 1);
            let buf = c.memory.read::<u32>(OUT);
            assert_eq!(ID3DXBuffer::Release(c, buf), 0);
            assert_eq!(live_buffers(), before);
        },
    );
}
