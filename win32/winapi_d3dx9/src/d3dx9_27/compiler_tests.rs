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
