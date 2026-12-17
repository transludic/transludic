// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/d3dx9_36/effect.c (LGPL-2.1-or-later)
// The COM side of the effect runtime ported in fx.rs and values.rs (listed with the port as
// a precaution).
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/effect.c:
//   Copyright 2010 Christian Costa
//   Copyright 2011 Rico Schüller
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! ID3DXEffect: Wine's effect runtime (effect.c, ported in fx.rs, preshader.rs and values.rs)
//! behind the COM interface, with guest memory, the device and the game's state manager.
//!
//! - Handles are numbers above HANDLE_BASE: HANDLE_BASE | slot << 16 | index, the slot the
//!   effect's and the index its parameters', then techniques', then passes'. Below that, a
//!   handle is a guest pointer to a name (D3DX accepts names for handles).
//! - A pass's states become [`fx::Op`]s under the lock, which are then sent, unlocked, to the
//!   state manager (guest code: ID3DXEffectStateManager, which the game installs) or to the
//!   device.
//! - Begin saves the device state the technique sets (unless D3DXFX_DONOTSAVESTATE), End
//!   restores it on the device, as D3DX's state block does.

use std::collections::HashMap;
use std::sync::Mutex;

use runtime::Context;

use super::fx::{self, Effect, Op};
use super::values::{Fail, RawStop};
use crate::{
    com::{self, com_methods, note},
    d3d9, kernel32,
};

pub const HANDLE_BASE: u32 = 0xf000_0000;
const S_OK: u32 = 0;
const S_FALSE: u32 = 1;
const E_FAIL: u32 = 0x8000_4005;
const E_NOTIMPL: u32 = 0x8000_4001;
const D3DERR_INVALIDCALL: u32 = 0x8876_086C;
const D3DXFX_DONOTSAVESTATE: u32 = 1;
const D3DXFX_NOT_CLONEABLE: u32 = 1 << 11;
const D3DXFX_LARGEADDRESSAWARE: u32 = 1 << 17;

pub struct EffectObj {
    pub refs: u32,
    pub fx: Effect,
    pub slot: u32,
    pub device: u32,
    pub manager: u32,
    pub flags: u32,
    pub technique: usize,
    pub active_pass: Option<usize>,
    pub started: bool,
    pub begin_flags: u32,
    /// Index of each technique's first pass in the handle space (after params and techniques).
    pub pass_base: Vec<usize>,
    /// The source, for CloneEffect (not kept with D3DXFX_NOT_CLONEABLE).
    pub source: Vec<u8>,
    /// The ID3DXEffectPool it was created with (a reference held), or 0.
    pub pool: u32,
    /// GetPassDesc's guest copies of shader bytecode, by shader object id: made once and freed
    /// with the effect (Wine hands out a pointer into the effect's own object data).
    pub code: HashMap<usize, u32>,
}

#[derive(Default)]
struct State {
    effects: HashMap<u32, EffectObj>,
    /// Effect interface by slot (0: free).
    slots: Vec<u32>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap();
    f(g.get_or_insert_with(Default::default))
}

fn with<R>(this: u32, f: impl FnOnce(&mut EffectObj) -> R) -> Option<R> {
    with_state(|s| s.effects.get_mut(&this).map(f))
}

enum Obj {
    Param(usize),
    Technique(usize),
    Pass(usize, usize),
}

impl EffectObj {
    fn handle(&self, index: usize) -> u32 {
        if index >= 0x1_0000 {
            log::error!("d3dx: effect object index {index} too large for a handle");
            return 0;
        }
        HANDLE_BASE | self.slot << 16 | index as u32
    }

    fn param_handle(&self, p: usize) -> u32 {
        self.handle(p)
    }

    fn technique_handle(&self, t: usize) -> u32 {
        self.handle(self.fx.params.len() + t)
    }

    fn pass_handle(&self, t: usize, p: usize) -> u32 {
        self.handle(self.pass_base[t] + p)
    }

    fn decode(&self, index: usize) -> Option<Obj> {
        let np = self.fx.params.len();
        let nt = self.fx.techniques.len();
        if index < np {
            return Some(Obj::Param(index));
        }
        if index < np + nt {
            return Some(Obj::Technique(index - np));
        }
        for (t, &base) in self.pass_base.iter().enumerate() {
            let n = self.fx.techniques[t].passes.len();
            if index >= base && index < base + n {
                return Some(Obj::Pass(t, index - base));
            }
        }
        None
    }
}

/// What a handle names, in which effect: an encoded handle (any effect, as D3DX handles are
/// pointers), else a guest string naming a parameter or technique of `this`.
fn resolve(ctx: &Context, this: u32, h: u32) -> Option<(u32, Obj)> {
    if h == 0 {
        return None;
    }
    if h >= HANDLE_BASE {
        let slot = (h - HANDLE_BASE) >> 16;
        let index = (h & 0xffff) as usize;
        return with_state(|s| {
            let iface = *s.slots.get(slot as usize)?;
            let e = s.effects.get(&iface)?;
            Some((iface, e.decode(index)?))
        });
    }
    let name = ctx.memory.read_str(h);
    with(this, |e| {
        if e.flags & D3DXFX_LARGEADDRESSAWARE != 0 {
            return None;
        }
        if let Some(p) = e.fx.get_parameter_by_name(None, &name) {
            return Some(Obj::Param(p));
        }
        e.fx.technique_by_name(&name).map(Obj::Technique)
    })
    .flatten()
    .map(|o| (this, o))
}

fn resolve_param(ctx: &Context, this: u32, h: u32) -> Option<(u32, usize)> {
    match resolve(ctx, this, h)? {
        (e, Obj::Param(p)) => Some((e, p)),
        _ => None,
    }
}

// provenance: wine-informed dlls/d3dx9_36/effect.c d3dx_effect_CloneEffect copy_parameter
/// CloneEffect's copy of every top-level parameter's value and of the parameter, technique and
/// pass annotations, from `src` into its fresh clone `dst` (same data, so the same parameter
/// indices and layout; issue 978), after Wine's dlls/d3dx9_36/effect.c copy_parameter: numbers
/// by value, textures and shaders by reference when both effects use one device and the
/// source's is non-NULL, samplers not at all. Unlike Wine: structs go member by member (Wine
/// memcpys them whole, object members included), and strings by pointer as Microsoft's
/// d3dx9_27 does (Wine strdups), the clone's own copy freed. Wine skips
/// pool-shared parameters, whose values its pool already shares; winapi's effects keep their
/// own (the faked! site in `set_pool`), so those are copied as well (faked! below).
fn copy_values(ctx: &mut Context, src: u32, dst: u32, device: u32) {
    // (index, its words) for numbers; (index, pointer) for strings; (index, object) for
    // textures and shaders.
    let Some((words, strs, refs, same_device, pooled)) = with(src, |e| {
        let f = &e.fx;
        let mut list: Vec<usize> = Vec::new();
        for &p in &f.top {
            list.push(p);
            if let Some(q) = f.params.get(p) {
                list.extend(&q.annotations);
            }
        }
        for t in &f.techniques {
            list.extend(&t.annotations);
            for pass in &t.passes {
                list.extend(&pass.annotations);
            }
        }
        let (mut words, mut strs, mut refs) = (Vec::new(), Vec::new(), Vec::new());
        // Structs and arrays go member by member: a texture or shader inside one is a
        // reference (AddRef'd below), never raw words. Wine's copy_parameter memcpys a
        // D3DXPT_VOID struct whole, object members included and without an AddRef, which
        // would leave the clone a pointer it doesn't own (review of issue 978).
        list.reverse();
        while let Some(p) = list.pop() {
            let Some(q) = f.params.get(p) else { continue };
            if !q.members.is_empty() && (q.ty == fx::PT_VOID || q.element_count != 0) {
                list.extend(q.members.iter().rev());
                continue;
            }
            match q.ty {
                fx::PT_BOOL | fx::PT_INT | fx::PT_FLOAT => {
                    words.push((p, f.words(p)));
                }
                fx::PT_STRING if q.bytes >= 4 => {
                    strs.push((p, f.word(q.data)));
                }
                t if (fx::is_texture(t) || fx::is_shader(t)) && q.bytes >= 4 => {
                    refs.push((p, f.word(q.data)));
                }
                _ => {}
            }
        }
        // D3DX_PARAMETER_SHARED (flag 1): a parameter the pool would share.
        let shared = f
            .top
            .iter()
            .any(|&p| f.params.get(p).is_some_and(|q| q.flags & 1 != 0));
        (words, strs, refs, e.device == device, e.pool != 0 && shared)
    }) else {
        return;
    };
    if pooled {
        crate::faked::faked!(
            "d3dx9",
            "ID3DXEffect::CloneEffect in a pool: shared parameters' values are copied to the clone (Wine leaves them to the pool)"
        );
    }
    if !same_device && refs.iter().any(|&(_, v)| v != 0) {
        crate::faked::faked!(
            "d3dx9",
            "ID3DXEffect::CloneEffect to another device: the source's textures and shaders are left unset in the clone, as Wine (not probed against Microsoft's d3dx9)"
        );
    }
    // Textures and shaders only to a clone on the same device, and only non-NULL ones (Wine:
    // copy_parameter).
    let refs: Vec<(usize, u32)> = if same_device {
        refs.into_iter().filter(|&(_, v)| v != 0).collect()
    } else {
        Vec::new()
    };
    // Strings: the clone gets the source's pointer, as Microsoft's d3dx9_27 (GetString of both
    // gives one pointer: tools/wineprobe/d3dx9_effect_clone_struct.ms-d3dx9_27.txt); Wine
    // strdups. Effects never free their strings (SetString and Release leave them), so the
    // shared one outlives either effect; the clone's own fresh copy is freed below.
    let released = with(dst, |e| {
        let f = &mut e.fx;
        for (p, w) in &words {
            let Some(q) = f.params.get(*p) else { continue };
            let base = q.data;
            for (i, v) in w.iter().enumerate() {
                let at = base.saturating_add(i.saturating_mul(4));
                if at.saturating_add(4) <= f.values.len() {
                    f.set_word(at, *v);
                }
            }
            f.set_dirty(*p);
        }
        let mut old_strs = Vec::new();
        for &(p, v) in &strs {
            let Some(at) = f.params.get(p).map(|q| q.data) else {
                continue;
            };
            if at.saturating_add(4) > f.values.len() {
                continue;
            }
            let own = f.word(at);
            if own != v {
                old_strs.push(own);
            }
            f.set_word(at, v);
            f.set_dirty(p);
        }
        let mut old = Vec::new();
        for &(p, v) in &refs {
            let Some(at) = f.params.get(p).map(|q| q.data) else {
                continue;
            };
            if at.saturating_add(4) > f.values.len() {
                continue;
            }
            old.push(f.word(at));
            f.set_word(at, v);
            f.set_dirty(p);
        }
        (old, old_strs)
    })
    .unwrap_or_default();
    let (released, old_strs) = released;
    for v in old_strs.into_iter().filter(|&v| v != 0) {
        heap_free(ctx, v);
    }
    for (_, v) in &refs {
        d3d9::addref(*v);
    }
    for v in released.into_iter().filter(|&v| v != 0) {
        d3d9::release(ctx, v);
    }
}

/// A technique of `this` (by handle or name). Wine: dlls/d3dx9_36/effect.c
/// get_valid_technique: a technique handle, else a technique name, whatever
/// D3DXFX_LARGEADDRESSAWARE says (that flag only stops parameter names) and whatever
/// parameter shares the name (issue 979).
fn resolve_technique(ctx: &Context, this: u32, h: u32) -> Option<usize> {
    if h == 0 {
        return None;
    }
    if h >= HANDLE_BASE {
        return match resolve(ctx, this, h)? {
            (e, Obj::Technique(t)) if e == this => Some(t),
            _ => None,
        };
    }
    let name = ctx.memory.read_str(h);
    with(this, |e| e.fx.technique_by_name(&name)).flatten()
}

fn hr(r: Result<(), Fail>) -> u32 {
    match r {
        Ok(()) => S_OK,
        Err(Fail::InvalidCall) => D3DERR_INVALIDCALL,
        Err(Fail::Fail) => E_FAIL,
    }
}

/// Run `f` on the parameter `h` names (in whichever effect it belongs to).
fn on_param<R>(
    ctx: &Context,
    this: u32,
    h: u32,
    f: impl FnOnce(&mut Effect, usize) -> Result<R, Fail>,
) -> Result<R, Fail> {
    let (e, p) = resolve_param(ctx, this, h).ok_or(Fail::InvalidCall)?;
    with(e, |o| f(&mut o.fx, p)).unwrap_or(Err(Fail::InvalidCall))
}

fn read_words(ctx: &Context, addr: u32, n: usize) -> Vec<u32> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u32>(addr + 4 * i))
        .collect()
}

fn write_words(ctx: &mut Context, addr: u32, w: &[u32]) {
    for (i, &v) in w.iter().enumerate() {
        ctx.memory.write::<u32>(addr + 4 * i as u32, v);
    }
}

fn heap_alloc(ctx: &mut Context, size: u32) -> u32 {
    kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, size.max(4))
}

fn heap_free(ctx: &mut Context, addr: u32) {
    kernel32::lock().process_heap.free(&mut ctx.memory, addr);
}

/// A NUL-terminated guest copy of `s`.
fn guest_str(ctx: &mut Context, s: &[u8]) -> u32 {
    let a = heap_alloc(ctx, s.len() as u32 + 1);
    // (The heap's block is guest memory: one outside it is a heap bug, logged.)
    if !crate::guest::write_cstr(&mut ctx.memory, a, s) {
        log::error!("d3dx: string block {a:#x} isn't guest memory");
    }
    a
}

/// Call method `slot` of the guest COM object `obj`.
fn guest_method(ctx: &mut Context, obj: u32, slot: u32, args: &[u32]) -> u32 {
    let vtable: u32 = ctx.memory.read(obj);
    let f: u32 = ctx.memory.read(vtable + 4 * slot);
    let mut a = vec![obj];
    a.extend_from_slice(args);
    let cont = ctx.indirect32(f);
    ctx.call_guest(cont, &a)
}

/// Send pass operations to the state manager (if any) or the device.
pub fn run_ops(ctx: &mut Context, device: u32, manager: u32, ops: &[Op]) {
    use d3d9::IDirect3DDevice9 as D;
    for op in ops {
        if super::tracing() {
            log::info!("trace d3dx op {op:?}");
        }
        // Data passed by pointer goes through a guest buffer.
        let buf = match op {
            Op::Transform(_, m) => Some(m.to_vec()),
            Op::Light(_, l) => Some(l.to_vec()),
            Op::Material(m) => Some(m.to_vec()),
            Op::Const(_, _, _, d) => Some(d.clone()),
            _ => None,
        };
        let ptr = buf.as_ref().map(|b| {
            let p = heap_alloc(ctx, 4 * b.len() as u32);
            write_words(ctx, p, b);
            p
        });
        let p = ptr.unwrap_or(0);
        if manager != 0 {
            // ID3DXEffectStateManager's methods, after IUnknown's 3.
            let (slot, args): (u32, Vec<u32>) = match *op {
                Op::Transform(s, _) => (3, vec![s, p]),
                Op::Material(_) => (4, vec![p]),
                Op::Light(i, _) => (5, vec![i, p]),
                Op::LightEnable(i, v) => (6, vec![i, v]),
                Op::RenderState(s, v) => (7, vec![s, v]),
                Op::Texture(s, t) => (8, vec![s, t]),
                Op::TextureStage(s, t, v) => (9, vec![s, t, v]),
                Op::SamplerState(s, t, v) => (10, vec![s, t, v]),
                Op::NPatchMode(n) => (11, vec![n.to_bits()]),
                Op::Fvf(v) => (12, vec![v]),
                Op::VertexShader(s) => (13, vec![s]),
                Op::PixelShader(s) => (17, vec![s]),
                Op::Const(ps, kind, start, ref d) => {
                    let count = if kind == 2 { d.len() } else { d.len() / 4 } as u32;
                    (
                        if ps { 18 } else { 14 } + kind as u32,
                        vec![start, p, count],
                    )
                }
            };
            guest_method(ctx, manager, slot, &args);
        } else {
            match *op {
                Op::Transform(s, _) => {
                    D::SetTransform(ctx, device, s, p);
                }
                Op::Material(_) => {
                    D::SetMaterial(ctx, device, p);
                }
                Op::Light(i, _) => {
                    D::SetLight(ctx, device, i, p);
                }
                Op::LightEnable(i, v) => {
                    D::LightEnable(ctx, device, i, v);
                }
                Op::RenderState(s, v) => {
                    D::SetRenderState(ctx, device, s, v);
                }
                Op::Texture(s, t) => {
                    D::SetTexture(ctx, device, s, t);
                }
                Op::TextureStage(s, t, v) => {
                    D::SetTextureStageState(ctx, device, s, t, v);
                }
                Op::SamplerState(s, t, v) => {
                    D::SetSamplerState(ctx, device, s, t, v);
                }
                Op::NPatchMode(n) => {
                    D::SetNPatchMode(ctx, device, n);
                }
                Op::Fvf(v) => {
                    D::SetFVF(ctx, device, v);
                }
                Op::VertexShader(s) => {
                    D::SetVertexShader(ctx, device, s);
                }
                Op::PixelShader(s) => {
                    D::SetPixelShader(ctx, device, s);
                }
                Op::Const(ps, kind, start, ref d) => {
                    let count = if kind == 2 { d.len() } else { d.len() / 4 } as u32;
                    match (ps, kind) {
                        (false, 0) => D::SetVertexShaderConstantF(ctx, device, start, p, count),
                        (false, 1) => D::SetVertexShaderConstantI(ctx, device, start, p, count),
                        (false, _) => D::SetVertexShaderConstantB(ctx, device, start, p, count),
                        (true, 0) => D::SetPixelShaderConstantF(ctx, device, start, p, count),
                        (true, 1) => D::SetPixelShaderConstantI(ctx, device, start, p, count),
                        (true, _) => D::SetPixelShaderConstantB(ctx, device, start, p, count),
                    };
                }
            }
        }
        if let Some(p) = ptr {
            heap_free(ctx, p);
        }
    }
}

/// The device's current values of the states `ops` set (what End restores).
fn capture_device(ops: &[Op]) -> Vec<Op> {
    let st = d3d9::lock();
    let mut out = Vec::new();
    for op in ops {
        let o = match *op {
            Op::RenderState(s, _) => {
                Op::RenderState(s, st.render_states.get(s as usize).copied().unwrap_or(0))
            }
            Op::Fvf(_) => Op::Fvf(st.fvf),
            Op::Texture(s, _) => Op::Texture(s, st.textures.get(&s).copied().unwrap_or(0)),
            Op::TextureStage(s, t, _) => Op::TextureStage(
                s,
                t,
                st.stage_states
                    .get(s as usize)
                    .and_then(|a| a.get(t as usize))
                    .copied()
                    .unwrap_or(0),
            ),
            Op::SamplerState(s, t, _) => Op::SamplerState(
                s,
                t,
                st.sampler_states
                    .get(d3d9::sampler_index(s).unwrap_or(usize::MAX))
                    .and_then(|a| a.get(t as usize))
                    .copied()
                    .unwrap_or(0),
            ),
            Op::VertexShader(_) => Op::VertexShader(st.vertex_shader),
            Op::PixelShader(_) => Op::PixelShader(st.pixel_shader),
            Op::Transform(s, _) => {
                let m =
                    st.transforms.get(&s).copied().unwrap_or_else(|| {
                        std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 })
                    });
                Op::Transform(s, m.map(f32::to_bits))
            }
            Op::LightEnable(i, _) => {
                Op::LightEnable(i, st.lights.get(&i).is_some_and(|l| l.1) as u32)
            }
            Op::Light(i, _) => Op::Light(i, st.lights.get(&i).map(|l| l.0).unwrap_or([0; 26])),
            Op::Material(_) => Op::Material(st.material.map(f32::to_bits)),
            Op::NPatchMode(n) => Op::NPatchMode(n),
            Op::Const(ps, kind, start, ref d) => {
                let n = d.len();
                let s = start as usize;
                let data: Vec<u32> = match (ps, kind) {
                    (false, 0) => st
                        .vs_const_f
                        .iter()
                        .skip(s)
                        .take(n / 4)
                        .flat_map(|v| v.map(f32::to_bits))
                        .collect(),
                    (true, 0) => st
                        .ps_const_f
                        .iter()
                        .skip(s)
                        .take(n / 4)
                        .flat_map(|v| v.map(f32::to_bits))
                        .collect(),
                    (false, 1) => st
                        .vs_const_i
                        .iter()
                        .skip(s)
                        .take(n / 4)
                        .flat_map(|v| v.map(|x| x as u32))
                        .collect(),
                    (true, 1) => st
                        .ps_const_i
                        .iter()
                        .skip(s)
                        .take(n / 4)
                        .flat_map(|v| v.map(|x| x as u32))
                        .collect(),
                    (false, _) => st.vs_const_b.iter().skip(s).take(n).copied().collect(),
                    (true, _) => st.ps_const_b.iter().skip(s).take(n).copied().collect(),
                };
                Op::Const(ps, kind, start, data)
            }
        };
        if !out.contains(&o) {
            out.push(o);
        }
    }
    out
}

/// Give `effect` its pool: a reference held until the effect goes (Wine: d3dx9_effect_init
/// AddRefs it, d3dx_effect_cleanup releases it).
pub fn set_pool(ctx: &mut Context, effect: u32, pool: u32) {
    if pool == 0 {
        return;
    }
    super::pool::ID3DXEffectPool::AddRef(ctx, pool);
    crate::faked::faked!(
        "d3dx9",
        "D3DXCreateEffect with an ID3DXEffectPool: parameters marked shared keep per-effect values (Wine shares them across the pool's effects)"
    );
    with(effect, |e| e.pool = pool);
}

/// Create an effect object from a compiled effect: parse it, create its shaders and strings.
pub fn create(ctx: &mut Context, device: u32, blob: &[u8], flags: u32) -> Result<u32, String> {
    let mut fx = Effect::parse(blob).map_err(|e| e.0)?;
    // Objects that need the device or guest memory.
    for id in std::mem::take(&mut fx.pending) {
        let Some(p) = fx.objects[id].param else {
            continue;
        };
        let ty = fx.params[p].ty;
        let data = fx.objects[id].data.clone();
        let value = match ty {
            fx::PT_STRING => guest_str(ctx, fx::cstr(&data).as_bytes()),
            fx::PT_VERTEXSHADER | fx::PT_PIXELSHADER => {
                if data.len() < 4 {
                    fx.objects[id].creation_failed = true;
                    0
                } else {
                    d3d9::create_shader(ctx, ty == fx::PT_VERTEXSHADER, data)
                }
            }
            _ => continue,
        };
        let off = fx.params[p].data;
        if fx.params[p].bytes >= 4 {
            fx.set_word(off, value);
        }
    }
    let iface = ID3DXEffect::new(ctx);
    if device != 0 {
        d3d9::addref(device);
    }
    let mut pass_base = Vec::new();
    let mut base = fx.params.len() + fx.techniques.len();
    for t in &fx.techniques {
        pass_base.push(base);
        base += t.passes.len();
    }
    let source = if flags & D3DXFX_NOT_CLONEABLE != 0 {
        Vec::new()
    } else {
        blob.to_vec()
    };
    with_state(|s| {
        let slot = match s.slots.iter().skip(1).position(|&x| x == 0) {
            Some(i) => i + 1,
            None => {
                if s.slots.is_empty() {
                    s.slots.push(u32::MAX); // slot 0 unused
                }
                s.slots.push(0);
                s.slots.len() - 1
            }
        };
        if slot >= 0x1000 {
            log::error!("d3dx: too many effects for handle slots");
        }
        s.slots[slot] = iface;
        log::debug!(
            "d3dx: effect {iface:#x} (slot {slot}): {} parameters, {} techniques",
            fx.top.len(),
            fx.techniques.len()
        );
        s.effects.insert(
            iface,
            EffectObj {
                refs: 1,
                fx,
                slot: slot as u32,
                device,
                manager: 0,
                flags,
                technique: 0,
                active_pass: None,
                started: false,
                begin_flags: 0,
                pass_base,
                source,
                pool: 0,
                code: HashMap::new(),
            },
        );
    });
    Ok(iface)
}

/// D3DXPARAMETER_DESC strings live as long as the effect: one guest copy per string.
fn desc_string(ctx: &mut Context, s: &str) -> u32 {
    static STRINGS: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);
    if let Some(&a) = STRINGS
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .get(s)
    {
        return a;
    }
    let a = guest_str(ctx, s.as_bytes());
    STRINGS
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .insert(s.to_string(), a);
    a
}

/// ID3DXEffect: 79 methods.
pub mod ID3DXEffect {
    use super::*;

    com_methods!(
        "ID3DXEffect",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDesc",
            "GetParameterDesc",
            "GetTechniqueDesc",
            "GetPassDesc",
            "GetFunctionDesc",
            "GetParameter",
            "GetParameterByName",
            "GetParameterBySemantic",
            "GetParameterElement",
            "GetTechnique",
            "GetTechniqueByName",
            "GetPass",
            "GetPassByName",
            "GetFunction",
            "GetFunctionByName",
            "GetAnnotation",
            "GetAnnotationByName",
            "SetValue",
            "GetValue",
            "SetBool",
            "GetBool",
            "SetBoolArray",
            "GetBoolArray",
            "SetInt",
            "GetInt",
            "SetIntArray",
            "GetIntArray",
            "SetFloat",
            "GetFloat",
            "SetFloatArray",
            "GetFloatArray",
            "SetVector",
            "GetVector",
            "SetVectorArray",
            "GetVectorArray",
            "SetMatrix",
            "GetMatrix",
            "SetMatrixArray",
            "GetMatrixArray",
            "SetMatrixPointerArray",
            "GetMatrixPointerArray",
            "SetMatrixTranspose",
            "GetMatrixTranspose",
            "SetMatrixTransposeArray",
            "GetMatrixTransposeArray",
            "SetMatrixTransposePointerArray",
            "GetMatrixTransposePointerArray",
            "SetString",
            "GetString",
            "SetTexture",
            "GetTexture",
            "GetPixelShader",
            "GetVertexShader",
            "SetArrayRange",
            "GetPool",
            "SetTechnique",
            "GetCurrentTechnique",
            "ValidateTechnique",
            "FindNextValidTechnique",
            "IsParameterUsed",
            "Begin",
            "BeginPass",
            "CommitChanges",
            "EndPass",
            "End",
            "GetDevice",
            "OnLostDevice",
            "OnResetDevice",
            "SetStateManager",
            "GetStateManager",
            "BeginParameterBlock",
            "EndParameterBlock",
            "ApplyParameterBlock",
            "DeleteParameterBlock",
            "CloneEffect",
            "SetRawValue",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// d3dx9_26's ID3DXEffect (sdk.rs): 27's methods without the last, SetRawValue.
    // Wine: include/d3dx9effect.h:290-296, dlls/d3dx9_36/effect.c:4601-4606 (the vtable:
    // DeleteParameterBlock from 26, then CloneEffect, then SetRawValue from 27)
    pub const EXPORTS_26: &[&str] = match EXPORTS.split_last() {
        Some((_, rest)) => rest,
        None => EXPORTS,
    };
    pub static mut VTABLE_26: u32 = 0;

    /// IID_ID3DXEffect by SDK version. Wine: include/d3dx9effect.h:200-206.
    pub const IID_ID3DXEFFECT_25: [u8; 16] = [
        0xb1, 0xcc, 0x65, 0xd1, 0xb0, 0x62, 0x33, 0x4a, 0xb3, 0xfa, 0xa9, 0x23, 0x00, 0x30, 0x5a,
        0x11,
    ];
    pub const IID_ID3DXEFFECT_26: [u8; 16] = [
        0x51, 0x76, 0xb1, 0xc7, 0x20, 0x54, 0x0e, 0x49, 0x8a, 0x7f, 0x92, 0x36, 0x75, 0xa2, 0xd6,
        0x87,
    ];
    pub const IID_ID3DXEFFECT_27: [u8; 16] = [
        0xb3, 0xb4, 0xce, 0xf6, 0x4c, 0x4e, 0xdd, 0x40, 0xb8, 0x83, 0x8d, 0x8d, 0xe5, 0xea, 0x0c,
        0xd5,
    ];
    const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
    const E_NOINTERFACE: u32 = 0x8000_4002;

    // provenance-begin: wine-informed dlls/d3dx9_36/effect.c d3dx_effect_* methods (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// The program's ID3DXEffect: d3dx9_26's for a program that imports it, else 27's.
    pub fn new(ctx: &mut Context) -> u32 {
        let (vtable, methods) = if super::super::sdk::version(&ctx.memory) == 26 {
            (std::ptr::addr_of_mut!(VTABLE_26), EXPORTS_26)
        } else {
            (std::ptr::addr_of_mut!(VTABLE), EXPORTS)
        };
        com::new_object(ctx, super::super::DLL, unsafe { &mut *vtable }, methods)
    }

    /// HRESULT (REFIID riid; void **out)
    // Wine: dlls/d3dx9_36/effect.c d3dx_effect_QueryInterface: IUnknown and the build's own
    // IID_ID3DXEffect (AddRef, *out = this, S_OK); anything else E_NOINTERFACE with *out left
    // as it is. The other versions' IID_ID3DXEffect are refused too. (Other IIDs used to be
    // answered with the effect, a "qi" fake; no Blood Money run ever queried its effects.)
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
        note("ID3DXEffect::QueryInterface");
        let own = if super::super::sdk::version(&ctx.memory) == 26 {
            IID_ID3DXEFFECT_26
        } else {
            IID_ID3DXEFFECT_27
        };
        let ok = crate::guest::bytes(&ctx.memory, riid, 16)
            .is_some_and(|g| g == own.as_slice() || g == IID_IUNKNOWN.as_slice());
        if !ok {
            log::warn!("ID3DXEffect::QueryInterface({riid:#x}): E_NOINTERFACE");
            return E_NOINTERFACE;
        }
        ID3DXEffect::AddRef(ctx, this);
        ctx.memory.write::<u32>(out, this);
        S_OK
    }

    /// ULONG ()
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXEffect::AddRef");
        with(this, |e| {
            e.refs += 1;
            e.refs
        })
        .unwrap_or(0)
    }

    /// ULONG ()
    // Wine: dlls/d3dx9_36/effect.c d3dx_effect_Release
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXEffect::Release");
        let gone = with_state(|s| {
            let e = s.effects.get_mut(&this)?;
            e.refs = e.refs.saturating_sub(1);
            if e.refs != 0 {
                return Some((e.refs, None));
            }
            let e = s.effects.remove(&this)?;
            if let Some(x) = s.slots.get_mut(e.slot as usize) {
                *x = 0;
            }
            Some((0, Some(e)))
        });
        let Some((refs, gone)) = gone else { return 0 };
        if let Some(e) = gone {
            if e.pool != 0 {
                super::super::pool::ID3DXEffectPool::Release(ctx, e.pool);
            }
            // Release what the effect holds: textures, shaders, the device, the manager.
            for p in &e.fx.params {
                if p.bytes == 4 && p.element_count == 0 && p.class == fx::PC_OBJECT {
                    let v = e.fx.word(p.data);
                    if v != 0 && (fx::is_texture(p.ty) || fx::is_shader(p.ty)) {
                        d3d9::release(ctx, v);
                    }
                }
            }
            if e.manager != 0 {
                guest_method(ctx, e.manager, 2, &[]);
            }
            if e.device != 0 {
                d3d9::release(ctx, e.device);
            }
            for &a in e.code.values() {
                heap_free(ctx, a);
            }
        }
        refs
    }

    /// HRESULT (D3DXEFFECT_DESC* desc)
    #[win32_derive::dllexport]
    pub fn GetDesc(ctx: &mut Context, this: u32, desc: u32) -> u32 {
        note("ID3DXEffect::GetDesc");
        let Some((np, nt)) = with(this, |e| {
            (e.fx.top.len() as u32, e.fx.techniques.len() as u32)
        }) else {
            return D3DERR_INVALIDCALL;
        };
        if desc == 0 {
            return D3DERR_INVALIDCALL;
        }
        let creator = desc_string(ctx, "D3DX Effect Compiler");
        ctx.memory.write::<[u32; 4]>(desc, [creator, np, nt, 0]);
        S_OK
    }

    /// HRESULT (D3DXHANDLE parameter; D3DXPARAMETER_DESC* desc)
    #[win32_derive::dllexport]
    pub fn GetParameterDesc(ctx: &mut Context, this: u32, parameter: u32, desc: u32) -> u32 {
        note("ID3DXEffect::GetParameterDesc");
        let Some((e, p)) = resolve_param(ctx, this, parameter) else {
            return D3DERR_INVALIDCALL;
        };
        if desc == 0 {
            return D3DERR_INVALIDCALL;
        }
        let Some(q) = with(e, |o| {
            let q = &o.fx.params[p];
            let annotations = if q.top == Some(p) {
                q.annotations.len() as u32
            } else {
                0
            };
            (
                q.name.clone(),
                q.semantic.clone(),
                [
                    q.class,
                    q.ty,
                    q.rows,
                    q.columns,
                    q.element_count,
                    annotations,
                    q.member_count,
                    q.flags,
                    q.bytes,
                ],
            )
        }) else {
            return D3DERR_INVALIDCALL;
        };
        let name = desc_string(ctx, &q.0);
        let semantic = q.1.map_or(0, |s| desc_string(ctx, &s));
        // D3DXPARAMETER_DESC: Name, Semantic, Class, Type, Rows, Columns, Elements,
        // Annotations, StructMembers, Flags, Bytes.
        ctx.memory.write::<[u32; 2]>(desc, [name, semantic]);
        ctx.memory.write::<[u32; 9]>(desc + 8, q.2);
        S_OK
    }

    /// HRESULT (D3DXHANDLE technique; D3DXTECHNIQUE_DESC* desc)
    #[win32_derive::dllexport]
    pub fn GetTechniqueDesc(ctx: &mut Context, this: u32, technique: u32, desc: u32) -> u32 {
        note("ID3DXEffect::GetTechniqueDesc");
        let t = if technique == 0 {
            Some(0)
        } else {
            resolve_technique(ctx, this, technique)
        };
        let Some(info) = t.and_then(|t| {
            with(this, |e| {
                e.fx.techniques.get(t).map(|t| {
                    (
                        t.name.clone(),
                        t.passes.len() as u32,
                        t.annotations.len() as u32,
                    )
                })
            })
            .flatten()
        }) else {
            return D3DERR_INVALIDCALL;
        };
        if desc == 0 {
            return D3DERR_INVALIDCALL;
        }
        let name = desc_string(ctx, &info.0);
        ctx.memory.write::<[u32; 3]>(desc, [name, info.1, info.2]);
        S_OK
    }

    /// HRESULT (D3DXHANDLE pass; D3DXPASS_DESC* desc)
    // Wine: dlls/d3dx9_36/effect.c d3dx_effect_GetPassDesc
    #[win32_derive::dllexport]
    pub fn GetPassDesc(ctx: &mut Context, this: u32, pass: u32, desc: u32) -> u32 {
        note("ID3DXEffect::GetPassDesc");
        let Some((e, Obj::Pass(t, p))) = resolve(ctx, this, pass) else {
            return D3DERR_INVALIDCALL;
        };
        if desc == 0 {
            return D3DERR_INVALIDCALL;
        }
        // Each shader as (object id, its guest copy if one was made already, else its bytes).
        type Code = Option<(usize, Result<u32, Vec<u8>>)>;
        let Some((name, annotations, vs, ps)) = with(e, |o| {
            let pass = &o.fx.techniques[t].passes[p];
            let (name, ann) = (pass.name.clone(), pass.annotations.len() as u32);
            let code = |o: &EffectObj, id: Option<usize>| -> Code {
                let id = id?;
                Some((
                    id,
                    o.code
                        .get(&id)
                        .copied()
                        .ok_or_else(|| o.fx.objects[id].data.clone()),
                ))
            };
            let (vs, ps): (Code, Code) = if o.flags & D3DXFX_NOT_CLONEABLE != 0 {
                (None, None)
            } else {
                let (v, f) = (o.fx.pass_shader(t, p, true), o.fx.pass_shader(t, p, false));
                (code(o, v), code(o, f))
            };
            (name, ann, vs, ps)
        }) else {
            return D3DERR_INVALIDCALL;
        };
        let name = desc_string(ctx, &name);
        // The shader functions: one guest copy per shader for the effect's life, freed by its
        // Release (each call used to make a new one, never freed; issue 977). A heap that
        // can't hold it gives NULL (logged), not a panic.
        let mut put = |c: Code| -> u32 {
            let Some((id, c)) = c else { return 0 };
            let b = match c {
                Ok(a) => return a,
                Err(b) => b,
            };
            let Some(a) = kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, (b.len() as u32).max(4))
            else {
                log::warn!(
                    "ID3DXEffect::GetPassDesc: no heap for a {}-byte shader function; NULL in the desc",
                    b.len()
                );
                return 0;
            };
            // (The heap's block is guest memory: one outside it is a heap bug; no code.)
            if !crate::guest::write_bytes(&mut ctx.memory, a, &b) {
                log::error!("d3dx: shader block {a:#x} isn't guest memory");
                heap_free(ctx, a);
                return 0;
            }
            with(e, |o| o.code.insert(id, a));
            a
        };
        let (vs, ps) = (put(vs), put(ps));
        ctx.memory
            .write::<[u32; 4]>(desc, [name, annotations, vs, ps]);
        S_OK
    }

    /// HRESULT (D3DXHANDLE shader; D3DXFUNCTION_DESC* desc)
    #[win32_derive::dllexport]
    pub fn GetFunctionDesc(_ctx: &mut Context, _this: u32, _shader: u32, _desc: u32) -> u32 {
        note("ID3DXEffect::GetFunctionDesc");
        E_NOTIMPL
    }

    /// D3DXHANDLE (D3DXHANDLE parameter; UINT index)
    #[win32_derive::dllexport]
    pub fn GetParameter(ctx: &mut Context, this: u32, parameter: u32, index: u32) -> u32 {
        note("ID3DXEffect::GetParameter");
        let index = index as usize;
        if parameter == 0 {
            return with(this, |e| e.fx.top.get(index).map(|&p| e.param_handle(p)))
                .flatten()
                .unwrap_or(0);
        }
        let Some((e, p)) = resolve_param(ctx, this, parameter) else {
            return 0;
        };
        with(e, |o| {
            let q = &o.fx.params[p];
            if q.element_count == 0 && index < q.member_count as usize {
                o.param_handle(q.members[index])
            } else {
                0
            }
        })
        .unwrap_or(0)
    }

    /// D3DXHANDLE (D3DXHANDLE parameter; const char *name)
    #[win32_derive::dllexport]
    pub fn GetParameterByName(ctx: &mut Context, this: u32, parameter: u32, name: u32) -> u32 {
        note("ID3DXEffect::GetParameterByName");
        let parent = if parameter == 0 {
            None
        } else {
            match resolve_param(ctx, this, parameter) {
                Some(x) => Some(x),
                None => return 0,
            }
        };
        let e = parent.map_or(this, |x| x.0);
        if name == 0 {
            return parent.map_or(0, |(e, p)| with(e, |o| o.param_handle(p)).unwrap_or(0));
        }
        let name = ctx.memory.read_str(name);
        with(e, |o| {
            o.fx.get_parameter_by_name(parent.map(|x| x.1), &name)
                .map_or(0, |p| o.param_handle(p))
        })
        .unwrap_or(0)
    }

    /// D3DXHANDLE (D3DXHANDLE parameter; const char *semantic)
    #[win32_derive::dllexport]
    pub fn GetParameterBySemantic(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        semantic: u32,
    ) -> u32 {
        note("ID3DXEffect::GetParameterBySemantic");
        let sem = (semantic != 0).then(|| ctx.memory.read_str(semantic));
        let parent = if parameter == 0 {
            None
        } else {
            match resolve_param(ctx, this, parameter) {
                Some(x) => Some(x),
                None => return 0,
            }
        };
        let e = parent.map_or(this, |x| x.0);
        with(e, |o| {
            let list: Vec<usize> = match parent {
                None => o.fx.top.clone(),
                Some((_, p)) => o.fx.params[p].members.clone(),
            };
            for p in list {
                match (&o.fx.params[p].semantic, &sem) {
                    (None, None) => return o.param_handle(p),
                    (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => return o.param_handle(p),
                    _ => {}
                }
            }
            0
        })
        .unwrap_or(0)
    }

    /// D3DXHANDLE (D3DXHANDLE parameter; UINT index)
    #[win32_derive::dllexport]
    pub fn GetParameterElement(ctx: &mut Context, this: u32, parameter: u32, index: u32) -> u32 {
        note("ID3DXEffect::GetParameterElement");
        let index = index as usize;
        match resolve_param(ctx, this, parameter) {
            None => with(this, |e| e.fx.top.get(index).map(|&p| e.param_handle(p)))
                .flatten()
                .unwrap_or(0),
            Some((e, p)) => with(e, |o| {
                let q = &o.fx.params[p];
                if index < q.element_count as usize {
                    o.param_handle(q.members[index])
                } else {
                    0
                }
            })
            .unwrap_or(0),
        }
    }

    /// D3DXHANDLE (UINT index)
    #[win32_derive::dllexport]
    pub fn GetTechnique(_ctx: &mut Context, this: u32, index: u32) -> u32 {
        note("ID3DXEffect::GetTechnique");
        with(this, |e| {
            if (index as usize) < e.fx.techniques.len() {
                e.technique_handle(index as usize)
            } else {
                0
            }
        })
        .unwrap_or(0)
    }

    /// D3DXHANDLE (const char *name)
    #[win32_derive::dllexport]
    pub fn GetTechniqueByName(ctx: &mut Context, this: u32, name: u32) -> u32 {
        note("ID3DXEffect::GetTechniqueByName");
        if name == 0 {
            return 0;
        }
        let name = ctx.memory.read_str(name);
        with(this, |e| {
            e.fx.technique_by_name(&name)
                .map_or(0, |t| e.technique_handle(t))
        })
        .unwrap_or(0)
    }

    /// D3DXHANDLE (D3DXHANDLE technique; UINT index)
    #[win32_derive::dllexport]
    pub fn GetPass(ctx: &mut Context, this: u32, technique: u32, index: u32) -> u32 {
        note("ID3DXEffect::GetPass");
        let Some(t) = resolve_technique(ctx, this, technique) else {
            return 0;
        };
        with(this, |e| {
            if (index as usize) < e.fx.techniques[t].passes.len() {
                e.pass_handle(t, index as usize)
            } else {
                0
            }
        })
        .unwrap_or(0)
    }

    /// D3DXHANDLE (D3DXHANDLE technique; const char *name)
    #[win32_derive::dllexport]
    pub fn GetPassByName(ctx: &mut Context, this: u32, technique: u32, name: u32) -> u32 {
        note("ID3DXEffect::GetPassByName");
        let Some(t) = resolve_technique(ctx, this, technique) else {
            return 0;
        };
        if name == 0 {
            return 0;
        }
        let name = ctx.memory.read_str(name);
        with(this, |e| {
            e.fx.techniques[t]
                .passes
                .iter()
                .position(|p| p.name == name)
                .map_or(0, |p| e.pass_handle(t, p))
        })
        .unwrap_or(0)
    }

    /// D3DXHANDLE (UINT index)
    #[win32_derive::dllexport]
    pub fn GetFunction(_ctx: &mut Context, _this: u32, _index: u32) -> u32 {
        note("ID3DXEffect::GetFunction");
        0
    }

    /// D3DXHANDLE (const char *name)
    #[win32_derive::dllexport]
    pub fn GetFunctionByName(_ctx: &mut Context, _this: u32, _name: u32) -> u32 {
        note("ID3DXEffect::GetFunctionByName");
        0
    }

    /// The annotations of a parameter, technique or pass.
    fn annotations_of(ctx: &Context, this: u32, object: u32) -> Option<(u32, Vec<usize>)> {
        let (e, o) = resolve(ctx, this, object)?;
        with(e, |x| match o {
            Obj::Param(p) => {
                let q = &x.fx.params[p];
                if q.top == Some(p) {
                    q.annotations.clone()
                } else {
                    Vec::new()
                }
            }
            Obj::Technique(t) => x.fx.techniques[t].annotations.clone(),
            Obj::Pass(t, p) => x.fx.techniques[t].passes[p].annotations.clone(),
        })
        .map(|a| (e, a))
    }

    /// D3DXHANDLE (D3DXHANDLE object; UINT index)
    #[win32_derive::dllexport]
    pub fn GetAnnotation(ctx: &mut Context, this: u32, object: u32, index: u32) -> u32 {
        note("ID3DXEffect::GetAnnotation");
        let Some((e, a)) = annotations_of(ctx, this, object) else {
            return 0;
        };
        a.get(index as usize)
            .and_then(|&p| with(e, |o| o.param_handle(p)))
            .unwrap_or(0)
    }

    /// D3DXHANDLE (D3DXHANDLE object; const char *name)
    #[win32_derive::dllexport]
    pub fn GetAnnotationByName(ctx: &mut Context, this: u32, object: u32, name: u32) -> u32 {
        note("ID3DXEffect::GetAnnotationByName");
        if name == 0 {
            return 0;
        }
        let name = ctx.memory.read_str(name);
        let Some((e, a)) = annotations_of(ctx, this, object) else {
            return 0;
        };
        with(e, |o| {
            o.fx.get_annotation_by_name(&a, &name)
                .map_or(0, |p| o.param_handle(p))
        })
        .unwrap_or(0)
    }

    /// HRESULT (D3DXHANDLE parameter; const void *data; UINT bytes)
    #[win32_derive::dllexport]
    pub fn SetValue(ctx: &mut Context, this: u32, parameter: u32, data: u32, bytes: u32) -> u32 {
        note("ID3DXEffect::SetValue");
        if data == 0 {
            return D3DERR_INVALIDCALL;
        }
        // Wine: dlls/d3dx9_36/effect.c d3dx_effect_SetValue, set_value: `bytes` at least the
        // parameter's size, of which only the parameter's size is read (bytes = min(bytes,
        // param->bytes)): a larger count reaching past the guest memory is fine (it sliced
        // `bytes` and panicked). Reading past the memory faults (guest::bad_pointer).
        let (is_string, size) = resolve_param(ctx, this, parameter)
            .and_then(|(e, p)| {
                with(e, |o| {
                    let q = &o.fx.params[p];
                    (q.ty == fx::PT_STRING, q.bytes)
                })
            })
            .unwrap_or((false, 0));
        let Some(mut src) = crate::guest::user_bytes(&ctx.memory, data, bytes.min(size) as usize)
            .map(|b| b.to_vec())
        else {
            crate::guest::bad_pointer("ID3DXEffect::SetValue", data);
            return D3DERR_INVALIDCALL;
        };
        // Strings: copy each into guest memory the effect owns.
        if is_string {
            for c in src.chunks_exact_mut(4) {
                let ptr = u32::from_le_bytes(c.try_into().unwrap());
                let s = ctx.memory.read_cstr(ptr).to_vec();
                let copy = guest_str(ctx, &s);
                c.copy_from_slice(&copy.to_le_bytes());
            }
        }
        match on_param(ctx, this, parameter, |fx, p| fx.set_value(p, &src)) {
            Ok(refs) => {
                for (old, new) in refs {
                    if new != 0 {
                        d3d9::addref(new);
                    }
                    if old != 0 {
                        d3d9::release(ctx, old);
                    }
                }
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; void *data; UINT bytes)
    #[win32_derive::dllexport]
    pub fn GetValue(ctx: &mut Context, this: u32, parameter: u32, data: u32, bytes: u32) -> u32 {
        note("ID3DXEffect::GetValue");
        if data == 0 {
            return D3DERR_INVALIDCALL;
        }
        let r = on_param(ctx, this, parameter, |fx, p| {
            let v = fx.get_value(p, bytes)?;
            let q = &fx.params[p];
            let objects = fx::is_texture(q.ty) || fx::is_shader(q.ty);
            Ok((v, objects))
        });
        match r {
            Ok((v, objects)) => {
                if objects {
                    for c in v.chunks_exact(4) {
                        let o = u32::from_le_bytes(c.try_into().unwrap());
                        if o != 0 {
                            d3d9::addref(o);
                        }
                    }
                }
                // Wine: d3dx_effect_GetValue copies the parameter's bytes into `data`, which
                // faults past the guest memory (guest::bad_pointer, D3DERR_INVALIDCALL).
                if !crate::guest::write_user(&mut ctx.memory, data, &v) {
                    crate::guest::bad_pointer("ID3DXEffect::GetValue", data);
                    return D3DERR_INVALIDCALL;
                }
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; BOOL b)
    #[win32_derive::dllexport]
    pub fn SetBool(ctx: &mut Context, this: u32, parameter: u32, b: u32) -> u32 {
        note("ID3DXEffect::SetBool");
        hr(on_param(ctx, this, parameter, |fx, p| fx.set_bool(p, b)))
    }

    /// HRESULT (D3DXHANDLE parameter; BOOL* b)
    #[win32_derive::dllexport]
    pub fn GetBool(ctx: &mut Context, this: u32, parameter: u32, b: u32) -> u32 {
        note("ID3DXEffect::GetBool");
        if b == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_bool(p)) {
            Ok(v) => {
                ctx.memory.write::<u32>(b, v);
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    fn set_array(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        data: u32,
        count: u32,
        ty: u32,
    ) -> u32 {
        if data == 0 && count != 0 {
            return D3DERR_INVALIDCALL;
        }
        let w = read_words(ctx, data, count.min(1 << 16) as usize);
        hr(on_param(ctx, this, parameter, |fx, p| {
            fx.set_array(p, &w, ty)
        }))
    }

    fn get_array(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        data: u32,
        count: u32,
        ty: u32,
    ) -> u32 {
        if data == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_array(p, count, ty)) {
            Ok(w) => {
                write_words(ctx, data, &w);
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; const BOOL *b; UINT count)
    #[win32_derive::dllexport]
    pub fn SetBoolArray(ctx: &mut Context, this: u32, parameter: u32, b: u32, count: u32) -> u32 {
        note("ID3DXEffect::SetBoolArray");
        set_array(ctx, this, parameter, b, count, fx::PT_BOOL)
    }

    /// HRESULT (D3DXHANDLE parameter; BOOL* b; UINT count)
    #[win32_derive::dllexport]
    pub fn GetBoolArray(ctx: &mut Context, this: u32, parameter: u32, b: u32, count: u32) -> u32 {
        note("ID3DXEffect::GetBoolArray");
        get_array(ctx, this, parameter, b, count, fx::PT_BOOL)
    }

    /// HRESULT (D3DXHANDLE parameter; INT n)
    #[win32_derive::dllexport]
    pub fn SetInt(ctx: &mut Context, this: u32, parameter: u32, n: u32) -> u32 {
        note("ID3DXEffect::SetInt");
        hr(on_param(ctx, this, parameter, |fx, p| fx.set_int(p, n)))
    }

    /// HRESULT (D3DXHANDLE parameter; INT* n)
    #[win32_derive::dllexport]
    pub fn GetInt(ctx: &mut Context, this: u32, parameter: u32, n: u32) -> u32 {
        note("ID3DXEffect::GetInt");
        if n == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_int(p)) {
            Ok(v) => {
                ctx.memory.write::<u32>(n, v);
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; const INT *n; UINT count)
    #[win32_derive::dllexport]
    pub fn SetIntArray(ctx: &mut Context, this: u32, parameter: u32, n: u32, count: u32) -> u32 {
        note("ID3DXEffect::SetIntArray");
        set_array(ctx, this, parameter, n, count, fx::PT_INT)
    }

    /// HRESULT (D3DXHANDLE parameter; INT* n; UINT count)
    #[win32_derive::dllexport]
    pub fn GetIntArray(ctx: &mut Context, this: u32, parameter: u32, n: u32, count: u32) -> u32 {
        note("ID3DXEffect::GetIntArray");
        get_array(ctx, this, parameter, n, count, fx::PT_INT)
    }

    /// HRESULT (D3DXHANDLE parameter; FLOAT f)
    #[win32_derive::dllexport]
    pub fn SetFloat(ctx: &mut Context, this: u32, parameter: u32, f: f32) -> u32 {
        note("ID3DXEffect::SetFloat");
        hr(on_param(ctx, this, parameter, |fx, p| fx.set_float(p, f)))
    }

    /// HRESULT (D3DXHANDLE parameter; FLOAT* f)
    #[win32_derive::dllexport]
    pub fn GetFloat(ctx: &mut Context, this: u32, parameter: u32, f: u32) -> u32 {
        note("ID3DXEffect::GetFloat");
        if f == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_float(p)) {
            Ok(v) => {
                ctx.memory.write::<u32>(f, v);
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; const FLOAT *f; UINT count)
    #[win32_derive::dllexport]
    pub fn SetFloatArray(ctx: &mut Context, this: u32, parameter: u32, f: u32, count: u32) -> u32 {
        note("ID3DXEffect::SetFloatArray");
        set_array(ctx, this, parameter, f, count, fx::PT_FLOAT)
    }

    /// HRESULT (D3DXHANDLE parameter; FLOAT* f; UINT count)
    #[win32_derive::dllexport]
    pub fn GetFloatArray(ctx: &mut Context, this: u32, parameter: u32, f: u32, count: u32) -> u32 {
        note("ID3DXEffect::GetFloatArray");
        get_array(ctx, this, parameter, f, count, fx::PT_FLOAT)
    }

    /// HRESULT (D3DXHANDLE parameter; const D3DXVECTOR4 *vector)
    #[win32_derive::dllexport]
    pub fn SetVector(ctx: &mut Context, this: u32, parameter: u32, vector: u32) -> u32 {
        note("ID3DXEffect::SetVector");
        if vector == 0 {
            return D3DERR_INVALIDCALL;
        }
        let v: [u32; 4] = ctx.memory.read(vector);
        hr(on_param(ctx, this, parameter, |fx, p| fx.set_vector(p, v)))
    }

    /// HRESULT (D3DXHANDLE parameter; D3DXVECTOR4* vector)
    #[win32_derive::dllexport]
    pub fn GetVector(ctx: &mut Context, this: u32, parameter: u32, vector: u32) -> u32 {
        note("ID3DXEffect::GetVector");
        if vector == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_vector(p)) {
            Ok(v) => {
                ctx.memory.write::<[u32; 4]>(vector, v);
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; const D3DXVECTOR4 *vector; UINT count)
    #[win32_derive::dllexport]
    pub fn SetVectorArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        vector: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::SetVectorArray");
        if vector == 0 && count != 0 {
            return D3DERR_INVALIDCALL;
        }
        let vs: Vec<[u32; 4]> = (0..count.min(1 << 14))
            .map(|i| ctx.memory.read(vector + 16 * i))
            .collect();
        hr(on_param(ctx, this, parameter, |fx, p| {
            fx.set_vector_array(p, &vs)
        }))
    }

    /// HRESULT (D3DXHANDLE parameter; D3DXVECTOR4* vector; UINT count)
    #[win32_derive::dllexport]
    pub fn GetVectorArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        vector: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::GetVectorArray");
        if count == 0 {
            return S_OK;
        }
        if vector == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_vector_array(p, count)) {
            Ok(vs) => {
                for (i, v) in vs.iter().enumerate() {
                    ctx.memory.write::<[u32; 4]>(vector + 16 * i as u32, *v);
                }
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    fn set_matrix(ctx: &mut Context, this: u32, parameter: u32, matrix: u32, t: bool) -> u32 {
        if matrix == 0 {
            return D3DERR_INVALIDCALL;
        }
        let m: [u32; 16] = ctx.memory.read(matrix);
        hr(on_param(ctx, this, parameter, |fx, p| {
            fx.set_matrix(p, m, t)
        }))
    }

    fn get_matrix(ctx: &mut Context, this: u32, parameter: u32, matrix: u32, t: bool) -> u32 {
        if matrix == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_matrix(p, t)) {
            Ok(m) => {
                ctx.memory.write::<[u32; 16]>(matrix, m);
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// Matrix arrays: `pointers` reads an array of matrix pointers instead of matrices.
    fn set_matrix_array(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
        t: bool,
        pointers: bool,
    ) -> u32 {
        if matrix == 0 && count != 0 {
            return D3DERR_INVALIDCALL;
        }
        let ms: Vec<[u32; 16]> = (0..count.min(1 << 14))
            .map(|i| {
                let a = if pointers {
                    ctx.memory.read::<u32>(matrix + 4 * i)
                } else {
                    matrix + 64 * i
                };
                ctx.memory.read(a)
            })
            .collect();
        hr(on_param(ctx, this, parameter, |fx, p| {
            fx.set_matrix_array(p, &ms, t)
        }))
    }

    fn get_matrix_array(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
        t: bool,
        pointers: bool,
    ) -> u32 {
        if count == 0 {
            return S_OK;
        }
        if matrix == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| {
            fx.get_matrix_array(p, count, t)
        }) {
            Ok(ms) => {
                for (i, m) in ms.iter().enumerate() {
                    let a = if pointers {
                        ctx.memory.read::<u32>(matrix + 4 * i as u32)
                    } else {
                        matrix + 64 * i as u32
                    };
                    ctx.memory.write::<[u32; 16]>(a, *m);
                }
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; const D3DXMATRIX *matrix)
    #[win32_derive::dllexport]
    pub fn SetMatrix(ctx: &mut Context, this: u32, parameter: u32, matrix: u32) -> u32 {
        note("ID3DXEffect::SetMatrix");
        set_matrix(ctx, this, parameter, matrix, false)
    }

    /// HRESULT (D3DXHANDLE parameter; D3DXMATRIX* matrix)
    #[win32_derive::dllexport]
    pub fn GetMatrix(ctx: &mut Context, this: u32, parameter: u32, matrix: u32) -> u32 {
        note("ID3DXEffect::GetMatrix");
        get_matrix(ctx, this, parameter, matrix, false)
    }

    /// HRESULT (D3DXHANDLE parameter; const D3DXMATRIX *matrix; UINT count)
    #[win32_derive::dllexport]
    pub fn SetMatrixArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::SetMatrixArray");
        set_matrix_array(ctx, this, parameter, matrix, count, false, false)
    }

    /// HRESULT (D3DXHANDLE parameter; D3DXMATRIX* matrix; UINT count)
    #[win32_derive::dllexport]
    pub fn GetMatrixArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::GetMatrixArray");
        get_matrix_array(ctx, this, parameter, matrix, count, false, false)
    }

    /// HRESULT (D3DXHANDLE parameter; const D3DXMATRIX **matrix; UINT count)
    #[win32_derive::dllexport]
    pub fn SetMatrixPointerArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::SetMatrixPointerArray");
        set_matrix_array(ctx, this, parameter, matrix, count, false, true)
    }

    /// HRESULT (D3DXHANDLE parameter; D3DXMATRIX** matrix; UINT count)
    #[win32_derive::dllexport]
    pub fn GetMatrixPointerArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::GetMatrixPointerArray");
        get_matrix_array(ctx, this, parameter, matrix, count, false, true)
    }

    /// HRESULT (D3DXHANDLE parameter; const D3DXMATRIX *matrix)
    #[win32_derive::dllexport]
    pub fn SetMatrixTranspose(ctx: &mut Context, this: u32, parameter: u32, matrix: u32) -> u32 {
        note("ID3DXEffect::SetMatrixTranspose");
        set_matrix(ctx, this, parameter, matrix, true)
    }

    /// HRESULT (D3DXHANDLE parameter; D3DXMATRIX* matrix)
    #[win32_derive::dllexport]
    pub fn GetMatrixTranspose(ctx: &mut Context, this: u32, parameter: u32, matrix: u32) -> u32 {
        note("ID3DXEffect::GetMatrixTranspose");
        get_matrix(ctx, this, parameter, matrix, true)
    }

    /// HRESULT (D3DXHANDLE parameter; const D3DXMATRIX *matrix; UINT count)
    #[win32_derive::dllexport]
    pub fn SetMatrixTransposeArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::SetMatrixTransposeArray");
        set_matrix_array(ctx, this, parameter, matrix, count, true, false)
    }

    /// HRESULT (D3DXHANDLE parameter; D3DXMATRIX* matrix; UINT count)
    #[win32_derive::dllexport]
    pub fn GetMatrixTransposeArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::GetMatrixTransposeArray");
        get_matrix_array(ctx, this, parameter, matrix, count, true, false)
    }

    /// HRESULT (D3DXHANDLE parameter; const D3DXMATRIX **matrix; UINT count)
    #[win32_derive::dllexport]
    pub fn SetMatrixTransposePointerArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::SetMatrixTransposePointerArray");
        set_matrix_array(ctx, this, parameter, matrix, count, true, true)
    }

    /// HRESULT (D3DXHANDLE parameter; D3DXMATRIX** matrix; UINT count)
    #[win32_derive::dllexport]
    pub fn GetMatrixTransposePointerArray(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        matrix: u32,
        count: u32,
    ) -> u32 {
        note("ID3DXEffect::GetMatrixTransposePointerArray");
        get_matrix_array(ctx, this, parameter, matrix, count, true, true)
    }

    /// HRESULT (D3DXHANDLE parameter; const char *string)
    #[win32_derive::dllexport]
    pub fn SetString(ctx: &mut Context, this: u32, parameter: u32, string: u32) -> u32 {
        note("ID3DXEffect::SetString");
        if string == 0 {
            return D3DERR_INVALIDCALL;
        }
        let s = ctx.memory.read_cstr(string).to_vec();
        let copy = guest_str(ctx, &s);
        match on_param(ctx, this, parameter, |fx, p| fx.set_string(p, copy)) {
            Ok(_old) => S_OK,
            Err(e) => {
                heap_free(ctx, copy);
                hr(Err(e))
            }
        }
    }

    /// HRESULT (D3DXHANDLE parameter; const char **string)
    #[win32_derive::dllexport]
    pub fn GetString(ctx: &mut Context, this: u32, parameter: u32, string: u32) -> u32 {
        note("ID3DXEffect::GetString");
        if string == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_string(p)) {
            Ok(v) => {
                ctx.memory.write::<u32>(string, v);
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; struct IDirect3DBaseTexture9 *texture)
    #[win32_derive::dllexport]
    pub fn SetTexture(ctx: &mut Context, this: u32, parameter: u32, texture: u32) -> u32 {
        note("ID3DXEffect::SetTexture");
        match on_param(ctx, this, parameter, |fx, p| fx.set_texture(p, texture)) {
            Ok(old) => {
                if old != texture {
                    if texture != 0 {
                        d3d9::addref(texture);
                    }
                    if old != 0 {
                        d3d9::release(ctx, old);
                    }
                }
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; struct IDirect3DBaseTexture9 **texture)
    #[win32_derive::dllexport]
    pub fn GetTexture(ctx: &mut Context, this: u32, parameter: u32, texture: u32) -> u32 {
        note("ID3DXEffect::GetTexture");
        if texture == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_texture(p)) {
            Ok(t) => {
                if t != 0 {
                    d3d9::addref(t);
                }
                ctx.memory.write::<u32>(texture, t);
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    fn get_shader(ctx: &mut Context, this: u32, parameter: u32, out: u32, ty: u32) -> u32 {
        if out == 0 {
            return D3DERR_INVALIDCALL;
        }
        match on_param(ctx, this, parameter, |fx, p| fx.get_shader(p, ty)) {
            Ok(s) => {
                if s != 0 {
                    d3d9::addref(s);
                }
                ctx.memory.write::<u32>(out, s);
                S_OK
            }
            Err(e) => hr(Err(e)),
        }
    }

    /// HRESULT (D3DXHANDLE parameter; struct IDirect3DPixelShader9 **shader)
    #[win32_derive::dllexport]
    pub fn GetPixelShader(ctx: &mut Context, this: u32, parameter: u32, shader: u32) -> u32 {
        note("ID3DXEffect::GetPixelShader");
        get_shader(ctx, this, parameter, shader, fx::PT_PIXELSHADER)
    }

    /// HRESULT (D3DXHANDLE parameter; struct IDirect3DVertexShader9 **shader)
    #[win32_derive::dllexport]
    pub fn GetVertexShader(ctx: &mut Context, this: u32, parameter: u32, shader: u32) -> u32 {
        note("ID3DXEffect::GetVertexShader");
        get_shader(ctx, this, parameter, shader, fx::PT_VERTEXSHADER)
    }

    /// HRESULT (D3DXHANDLE parameter; UINT start; UINT end)
    #[win32_derive::dllexport]
    pub fn SetArrayRange(
        _ctx: &mut Context,
        _this: u32,
        _parameter: u32,
        _start: u32,
        _end: u32,
    ) -> u32 {
        note("ID3DXEffect::SetArrayRange");
        E_NOTIMPL
    }

    /// HRESULT (ID3DXEffectPool **pool)
    #[win32_derive::dllexport]
    pub fn GetPool(ctx: &mut Context, this: u32, pool: u32) -> u32 {
        note("ID3DXEffect::GetPool");
        if pool == 0 {
            return D3DERR_INVALIDCALL;
        }
        // Wine: d3dx_effect_GetPool: the pool AddRef'd, or NULL.
        let p = with(this, |e| e.pool).unwrap_or(0);
        ctx.memory.write::<u32>(pool, p);
        if p != 0 {
            super::super::pool::ID3DXEffectPool::AddRef(ctx, p);
        }
        S_OK
    }

    /// HRESULT (D3DXHANDLE technique)
    #[win32_derive::dllexport]
    pub fn SetTechnique(ctx: &mut Context, this: u32, technique: u32) -> u32 {
        note("ID3DXEffect::SetTechnique");
        match resolve_technique(ctx, this, technique) {
            Some(t) => {
                with(this, |e| e.technique = t);
                S_OK
            }
            None => D3DERR_INVALIDCALL,
        }
    }

    /// D3DXHANDLE ()
    #[win32_derive::dllexport]
    pub fn GetCurrentTechnique(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXEffect::GetCurrentTechnique");
        with(this, |e| {
            if e.fx.techniques.is_empty() {
                0
            } else {
                e.technique_handle(e.technique)
            }
        })
        .unwrap_or(0)
    }

    fn validate(this: u32, t: usize) -> u32 {
        with(this, |e| {
            let failed =
                e.fx.technique_shader_objects(t)
                    .into_iter()
                    .any(|o| e.fx.objects[o].creation_failed);
            if failed { E_FAIL } else { S_OK }
        })
        .unwrap_or(D3DERR_INVALIDCALL)
    }

    /// HRESULT (D3DXHANDLE technique)
    #[win32_derive::dllexport]
    pub fn ValidateTechnique(ctx: &mut Context, this: u32, technique: u32) -> u32 {
        note("ID3DXEffect::ValidateTechnique");
        match resolve_technique(ctx, this, technique) {
            Some(t) => validate(this, t),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (D3DXHANDLE technique; D3DXHANDLE* next_technique)
    #[win32_derive::dllexport]
    pub fn FindNextValidTechnique(
        ctx: &mut Context,
        this: u32,
        technique: u32,
        next_technique: u32,
    ) -> u32 {
        note("ID3DXEffect::FindNextValidTechnique");
        let start = if technique == 0 {
            0
        } else {
            match resolve_technique(ctx, this, technique) {
                Some(t) => t + 1,
                None => return D3DERR_INVALIDCALL,
            }
        };
        let n = with(this, |e| e.fx.techniques.len()).unwrap_or(0);
        for t in start..n {
            if validate(this, t) == S_OK {
                let h = with(this, |e| e.technique_handle(t)).unwrap_or(0);
                if next_technique != 0 {
                    ctx.memory.write::<u32>(next_technique, h);
                }
                return S_OK;
            }
        }
        if next_technique != 0 {
            ctx.memory.write::<u32>(next_technique, 0);
        }
        S_FALSE
    }

    /// BOOL (D3DXHANDLE parameter; D3DXHANDLE technique)
    #[win32_derive::dllexport]
    pub fn IsParameterUsed(ctx: &mut Context, this: u32, parameter: u32, technique: u32) -> u32 {
        note("ID3DXEffect::IsParameterUsed");
        let Some((e, p)) = resolve_param(ctx, this, parameter) else {
            return 0;
        };
        let Some(t) = resolve_technique(ctx, this, technique) else {
            return 0;
        };
        if e != this {
            return 0;
        }
        with(this, |o| o.fx.is_parameter_used(p, t) as u32).unwrap_or(0)
    }

    /// HRESULT (UINT *passes; DWORD flags)
    #[win32_derive::dllexport]
    pub fn Begin(ctx: &mut Context, this: u32, passes: u32, flags: u32) -> u32 {
        note("ID3DXEffect::Begin");
        if super::super::tracing() {
            log::info!("trace d3dx Begin {this:#x} flags {flags:#x}");
        }
        let r = with(this, |e| {
            let t = e.technique;
            if t >= e.fx.techniques.len() {
                return None;
            }
            let mut save = None;
            if flags & D3DXFX_DONOTSAVESTATE == 0 {
                // The states the technique sets: what its passes would apply, all of them.
                let mut ops = Vec::new();
                for p in 0..e.fx.techniques[t].passes.len() {
                    ops.extend(e.fx.apply_pass(t, p, true));
                }
                save = Some(ops);
            }
            e.started = true;
            e.begin_flags = flags;
            Some((e.fx.techniques[t].passes.len() as u32, save))
        })
        .flatten();
        let Some((n, save)) = r else {
            return D3DERR_INVALIDCALL;
        };
        if let Some(ops) = save {
            let saved = capture_device(&ops);
            with(this, |e| {
                let t = e.technique;
                e.fx.techniques[t].saved = Some(saved);
            });
        }
        if passes != 0 {
            ctx.memory.write::<u32>(passes, n);
        }
        S_OK
    }

    /// Apply pass states and send them on.
    fn apply(ctx: &mut Context, this: u32, pass: Option<usize>, update_all: bool) -> u32 {
        let r = with(this, |e| {
            let t = e.technique;
            let p = pass.or(e.active_pass)?;
            if t >= e.fx.techniques.len() || p >= e.fx.techniques[t].passes.len() {
                return None;
            }
            if pass.is_some() {
                e.fx.current_light = [[0; 26]; 8];
                e.fx.current_material = [0; 17];
            }
            let ops = e.fx.apply_pass(t, p, update_all);
            if pass.is_some() {
                e.active_pass = Some(p);
            }
            Some((ops, e.device, e.manager))
        })
        .flatten();
        let Some((ops, device, manager)) = r else {
            return D3DERR_INVALIDCALL;
        };
        run_ops(ctx, device, manager, &ops);
        S_OK
    }

    /// HRESULT (UINT pass)
    #[win32_derive::dllexport]
    pub fn BeginPass(ctx: &mut Context, this: u32, pass: u32) -> u32 {
        note("ID3DXEffect::BeginPass");
        let ok = with(this, |e| e.started && e.active_pass.is_none()).unwrap_or(false);
        if !ok {
            return D3DERR_INVALIDCALL;
        }
        apply(ctx, this, Some(pass as usize), true)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn CommitChanges(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXEffect::CommitChanges");
        if with(this, |e| e.active_pass.is_none()).unwrap_or(true) {
            return S_OK;
        }
        apply(ctx, this, None, false)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn EndPass(_ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXEffect::EndPass");
        with(this, |e| {
            if e.active_pass.take().is_some() {
                S_OK
            } else {
                D3DERR_INVALIDCALL
            }
        })
        .unwrap_or(D3DERR_INVALIDCALL)
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn End(ctx: &mut Context, this: u32) -> u32 {
        note("ID3DXEffect::End");
        let r = with(this, |e| {
            if !e.started {
                return None;
            }
            e.started = false;
            if e.begin_flags & D3DXFX_DONOTSAVESTATE != 0 {
                return None;
            }
            let t = e.technique;
            e.fx.techniques
                .get(t)
                .and_then(|t| t.saved.clone())
                .map(|s| (s, e.device))
        })
        .flatten();
        // The saved state goes back to the device directly, as D3DX's state block does.
        if let Some((saved, device)) = r {
            run_ops(ctx, device, 0, &saved);
        }
        S_OK
    }

    /// HRESULT (struct IDirect3DDevice9 **device)
    #[win32_derive::dllexport]
    pub fn GetDevice(ctx: &mut Context, this: u32, device: u32) -> u32 {
        note("ID3DXEffect::GetDevice");
        if device == 0 {
            return D3DERR_INVALIDCALL;
        }
        let d = with(this, |e| e.device).unwrap_or(0);
        if d != 0 {
            d3d9::addref(d);
        }
        ctx.memory.write::<u32>(device, d);
        S_OK
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn OnLostDevice(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXEffect::OnLostDevice");
        S_OK
    }

    /// HRESULT ()
    #[win32_derive::dllexport]
    pub fn OnResetDevice(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXEffect::OnResetDevice");
        S_OK
    }

    /// HRESULT (ID3DXEffectStateManager *manager)
    #[win32_derive::dllexport]
    pub fn SetStateManager(ctx: &mut Context, this: u32, manager: u32) -> u32 {
        note("ID3DXEffect::SetStateManager");
        let Some(old) = with(this, |e| std::mem::replace(&mut e.manager, manager)) else {
            return D3DERR_INVALIDCALL;
        };
        if manager != 0 {
            guest_method(ctx, manager, 1, &[]);
        }
        if old != 0 {
            guest_method(ctx, old, 2, &[]);
        }
        S_OK
    }

    /// HRESULT (ID3DXEffectStateManager **manager)
    #[win32_derive::dllexport]
    pub fn GetStateManager(ctx: &mut Context, this: u32, manager: u32) -> u32 {
        note("ID3DXEffect::GetStateManager");
        if manager == 0 {
            return D3DERR_INVALIDCALL;
        }
        let m = with(this, |e| e.manager).unwrap_or(0);
        if m != 0 {
            guest_method(ctx, m, 1, &[]);
        }
        ctx.memory.write::<u32>(manager, m);
        S_OK
    }

    /// HRESULT ()
    #[win32_derive::dllexport(stub)]
    pub fn BeginParameterBlock(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXEffect::BeginParameterBlock");
        log::warn!("d3dx: parameter blocks aren't implemented");
        E_NOTIMPL
    }

    /// D3DXHANDLE ()
    #[win32_derive::dllexport]
    pub fn EndParameterBlock(_ctx: &mut Context, _this: u32) -> u32 {
        note("ID3DXEffect::EndParameterBlock");
        0
    }

    /// HRESULT (D3DXHANDLE parameter_block)
    #[win32_derive::dllexport]
    pub fn ApplyParameterBlock(_ctx: &mut Context, _this: u32, _parameter_block: u32) -> u32 {
        note("ID3DXEffect::ApplyParameterBlock");
        D3DERR_INVALIDCALL
    }

    /// HRESULT (D3DXHANDLE parameter_block)
    #[win32_derive::dllexport]
    pub fn DeleteParameterBlock(_ctx: &mut Context, _this: u32, _parameter_block: u32) -> u32 {
        note("ID3DXEffect::DeleteParameterBlock");
        D3DERR_INVALIDCALL
    }

    /// HRESULT (struct IDirect3DDevice9 *device; struct ID3DXEffect **effect)
    #[win32_derive::dllexport]
    pub fn CloneEffect(ctx: &mut Context, this: u32, device: u32, effect: u32) -> u32 {
        note("ID3DXEffect::CloneEffect");
        if effect == 0 || device == 0 {
            return D3DERR_INVALIDCALL;
        }
        let Some((source, flags, pool)) = with(this, |e| (e.source.clone(), e.flags, e.pool))
        else {
            return D3DERR_INVALIDCALL;
        };
        if flags & D3DXFX_NOT_CLONEABLE != 0 || source.is_empty() {
            return E_FAIL;
        }
        // A fresh effect from the same data, in the same pool, then the source's values.
        // Wine: dlls/d3dx9_36/effect.c d3dx_effect_CloneEffect.
        match create(ctx, device, &source, flags) {
            Ok(e) => {
                super::set_pool(ctx, e, pool);
                copy_values(ctx, this, e, device);
                ctx.memory.write::<u32>(effect, e);
                S_OK
            }
            Err(_) => E_FAIL,
        }
    }

    /// HRESULT (D3DXHANDLE parameter; const void *data; UINT byte_offset; UINT bytes)
    #[win32_derive::dllexport]
    pub fn SetRawValue(
        ctx: &mut Context,
        this: u32,
        parameter: u32,
        data: u32,
        byte_offset: u32,
        bytes: u32,
    ) -> u32 {
        note("ID3DXEffect::SetRawValue");
        // Wine: dlls/d3dx9_36/effect.c d3dx_effect_SetRawValue (null data refused); Microsoft's
        // behaviour beyond it (Wine: E_NOTIMPL for most classes) from its d3dx9_27.
        if data == 0 {
            return D3DERR_INVALIDCALL;
        }
        // Microsoft's d3dx9_27 writes past the parameter's end on into the values after it
        // (set_raw_value; tools/wineprobe/d3dx9_effect_raw.ms-d3dx9_27.txt): only an unknown
        // parameter, an object or a typed struct is refused before the read. Data past the
        // guest memory faults (guest::bad_pointer), all `bytes` of it as Microsoft reads them,
        // when any byte lands; only those (raw_room) are copied, never a guest-sized buffer.
        // When none lands (an offset past the parameter), nothing is read: S_OK whatever
        // `data` is (whether Microsoft reads it then isn't probed).
        let (room, stop) = match on_param(ctx, this, parameter, |fx, p| {
            fx.raw_room(p, byte_offset, bytes as usize)
        }) {
            Ok(r) => r,
            Err(f) => return hr(Err(f)),
        };
        if room != 0 && crate::guest::user_bytes(&ctx.memory, data, bytes as usize).is_none() {
            crate::guest::bad_pointer("ID3DXEffect::SetRawValue", data);
            return D3DERR_INVALIDCALL;
        }
        match stop {
            None => {}
            Some(RawStop::Object) => crate::faked::faked!(
                "d3dx9",
                "ID3DXEffect::SetRawValue reached an object parameter: the rest dropped (Microsoft writes on into its own storage)"
            ),
            Some(RawStop::Struct) => crate::faked::faked!(
                "d3dx9",
                "ID3DXEffect::SetRawValue reached a struct parameter: the rest dropped (Microsoft's storage order isn't ours there: rb's excess goes to w)"
            ),
            Some(RawStop::Gap) => crate::faked::faked!(
                "d3dx9",
                "ID3DXEffect::SetRawValue reached storage that isn't the next value: the rest dropped"
            ),
            Some(RawStop::End) => crate::faked::faked!(
                "d3dx9",
                "ID3DXEffect::SetRawValue past the last parameter: the rest dropped (Microsoft writes on into its first)"
            ),
        }
        let src = if room == 0 {
            Vec::new()
        } else if let Some(b) = crate::guest::user_bytes(&ctx.memory, data, room) {
            b.to_vec()
        } else {
            crate::guest::bad_pointer("ID3DXEffect::SetRawValue", data);
            return D3DERR_INVALIDCALL;
        };
        hr(on_param(ctx, this, parameter, |fx, p| {
            fx.set_raw_value(p, &src, byte_offset)
        }))
    }
    // provenance-end
}

/// Tests: make parameter `name` of effect `this` an object of type `ty` (a struct member
/// holding a texture, as only a hand-made effect has: Microsoft's compiler refuses objects in
/// structs), holding `object` with the reference the effect holds; 0 only retypes it.
#[cfg(test)]
pub(super) fn test_set_object(this: u32, name: &str, ty: u32, object: u32) {
    with(this, |e| {
        let p = e.fx.get_parameter_by_name(None, name).unwrap();
        e.fx.params[p].ty = ty;
        e.fx.params[p].class = fx::PC_OBJECT;
        if object != 0 {
            let at = e.fx.params[p].data;
            e.fx.set_word(at, object);
        }
    });
    if object != 0 {
        d3d9::addref(object);
    }
}

/// Tests: the first word of parameter `name`'s value in effect `this`.
#[cfg(test)]
pub(super) fn test_get_word(this: u32, name: &str) -> u32 {
    with(this, |e| {
        let p = e.fx.get_parameter_by_name(None, name).unwrap();
        e.fx.word(e.fx.params[p].data)
    })
    .unwrap_or(0)
}
