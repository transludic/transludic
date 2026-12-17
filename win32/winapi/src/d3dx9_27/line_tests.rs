//! line.rs against Wine's dlls/d3dx9_36/tests/line.c (wine-12.0-rc1): test_create_line and
//! test_line_width, plus Wine's stub answers and QueryInterface.

use super::image_tests::big_context;
use super::*;
use crate::d3d9::{self, IDirect3DDevice9 as D};
use crate::test_util::in_own_process;
use runtime::Context;

const DEV: u32 = 0x77;
const OUT: u32 = 0x3000;
const IID: u32 = 0x3010;
const WORLD: u32 = 0x3100;
const GOT: u32 = 0x3200;
const D3DTS_WORLD: u32 = 256;

fn setup() -> Context {
    let ctx = big_context();
    unsafe {
        ID3DXLine::VTABLE = crate::test_util::RET;
        d3d9::IDirect3DStateBlock9::VTABLE = crate::test_util::RET;
    }
    let mut st = d3d9::lock();
    *st = d3d9::State::default();
    d3d9::reset_states(&mut st, true, 640, 480);
    drop(st);
    ctx
}

fn create(ctx: &mut Context) -> u32 {
    assert_eq!(D3DXCreateLine(ctx, DEV, OUT), S_OK);
    ctx.memory.read(OUT)
}

#[test]
fn create_line() {
    in_own_process(concat!(module_path!(), "::create_line"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        assert_eq!(D3DXCreateLine(c, 0, OUT), D3DERR_INVALIDCALL);
        assert_eq!(D3DXCreateLine(c, DEV, 0), D3DERR_INVALIDCALL);
        let line = create(c);
        assert_eq!(ID3DXLine::GetDevice(c, line, 0), D3DERR_INVALIDCALL);
        assert_eq!(ID3DXLine::GetDevice(c, line, OUT), S_OK);
        assert_eq!(c.memory.read::<u32>(OUT), DEV);

        let mut world = [0f32; 16];
        for (i, v) in [
            (0usize, 0.1421f32),
            (1, 0.2114),
            (2, 0.8027),
            (3, 0.4587),
            (5, 1.0),
            (10, 1.0),
            (15, 1.0),
        ] {
            if let Some(x) = world.get_mut(i) {
                *x = v;
            }
        }
        c.memory.write::<[f32; 16]>(WORLD, world);
        assert_eq!(D::SetTransform(c, DEV, D3DTS_WORLD, WORLD), S_OK);
        // End outside Begin, Begin twice: D3DERR_INVALIDCALL.
        assert_eq!(ID3DXLine::End(c, line), D3DERR_INVALIDCALL);
        assert_eq!(ID3DXLine::Begin(c, line), S_OK);
        assert_eq!(ID3DXLine::Begin(c, line), D3DERR_INVALIDCALL);
        assert_eq!(D::GetTransform(c, DEV, D3DTS_WORLD, GOT), S_OK);
        let mut ident = [0f32; 16];
        for i in [0usize, 5, 10, 15] {
            if let Some(x) = ident.get_mut(i) {
                *x = 1.0;
            }
        }
        assert_eq!(c.memory.read::<[f32; 16]>(GOT), ident);
        // The projection maps the 640x480 viewport: x 640 -> 1, y 0 -> 1.
        assert_eq!(D::GetTransform(c, DEV, 3, GOT), S_OK);
        let p = c.memory.read::<[f32; 16]>(GOT);
        assert_eq!(
            (p[0], p[5], p[12], p[13]),
            (2.0 / 640.0, -2.0 / 480.0, -1.0, 1.0)
        );
        assert_eq!(ID3DXLine::End(c, line), S_OK);
        assert_eq!(D::GetTransform(c, DEV, D3DTS_WORLD, GOT), S_OK);
        assert_eq!(c.memory.read::<[f32; 16]>(GOT), world);
        assert_eq!(ID3DXLine::Release(c, line), 0);
    });
}

#[test]
fn line_width() {
    in_own_process(concat!(module_path!(), "::line_width"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let line = create(c);
        assert_eq!(ID3DXLine::GetWidth(c, line), 1.0);
        assert_eq!(ID3DXLine::SetWidth(c, line, 0.0), D3DERR_INVALIDCALL);
        assert_eq!(ID3DXLine::GetWidth(c, line), 1.0);
        assert_eq!(ID3DXLine::SetWidth(c, line, -1.0), D3DERR_INVALIDCALL);
        assert_eq!(ID3DXLine::GetWidth(c, line), 1.0);
        assert_eq!(ID3DXLine::SetWidth(c, line, 10.0), S_OK);
        assert_eq!(ID3DXLine::GetWidth(c, line), 10.0);
        assert_eq!(ID3DXLine::Release(c, line), 0);
    });
}

/// Wine's stubs' answers, and QueryInterface.
#[test]
fn stubs_and_query() {
    in_own_process(concat!(module_path!(), "::stubs_and_query"), || {
        let mut ctx = setup();
        let c = &mut ctx;
        let line = create(c);
        assert_eq!(ID3DXLine::Draw(c, line, 0x4000, 2, 0), E_NOTIMPL);
        assert_eq!(
            ID3DXLine::DrawTransform(c, line, 0x4000, 2, 0, 0),
            E_NOTIMPL
        );
        assert_eq!(ID3DXLine::SetPattern(c, line, 0xf0f0), E_NOTIMPL);
        assert_eq!(ID3DXLine::GetPattern(c, line), 0xffff_ffff);
        assert_eq!(ID3DXLine::SetPatternScale(c, line, 2.0), E_NOTIMPL);
        assert_eq!(ID3DXLine::GetPatternScale(c, line), 1.0);
        assert_eq!(ID3DXLine::SetAntialias(c, line, 1), E_NOTIMPL);
        assert_eq!(ID3DXLine::GetAntialias(c, line), 0);
        assert_eq!(ID3DXLine::SetGLLines(c, line, 1), E_NOTIMPL);
        assert_eq!(ID3DXLine::GetGLLines(c, line), 0);
        assert_eq!(ID3DXLine::OnLostDevice(c, line), E_NOTIMPL);
        assert_eq!(ID3DXLine::OnResetDevice(c, line), S_OK);

        assert!(crate::guest::write_bytes(
            &mut c.memory,
            IID,
            &line::IID_ID3DXLINE
        ));
        assert_eq!(ID3DXLine::QueryInterface(c, line, IID, OUT), S_OK);
        assert_eq!(c.memory.read::<u32>(OUT), line);
        assert_eq!(ID3DXLine::Release(c, line), 1);
        assert!(crate::guest::write_bytes(&mut c.memory, IID, &[0x11; 16]));
        assert_eq!(ID3DXLine::QueryInterface(c, line, IID, OUT), 0x8000_4002);
        assert_eq!(c.memory.read::<u32>(OUT), 0);
        assert_eq!(ID3DXLine::Release(c, line), 0);
    });
}

/// D3DXDisassembleEffect: Wine's stub, D3DXERR_INVALIDDATA with the output untouched.
#[test]
fn disassemble_effect() {
    let mut ctx = big_context();
    ctx.memory.write::<u32>(OUT, 0x1234);
    assert_eq!(
        D3DXDisassembleEffect(&mut ctx, 0x5000, 1, OUT),
        D3DXERR_INVALIDDATA
    );
    assert_eq!(ctx.memory.read::<u32>(OUT), 0x1234);
}
