// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/d3dx9_36/effect.c (LGPL-2.1-or-later)
// A port of Wine's effect value methods. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/effect.c:
//   Copyright 2010 Christian Costa
//   Copyright 2011 Rico Schüller
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! The ID3DXEffect Set*/Get* value methods on parameters, as Wine's effect.c does them (type
//! conversions, the int <-> color packing, matrices by rows, transposes). Values are dwords;
//! guest memory is the caller's business.

use super::fx::{
    Effect, PC_MATRIX_COLUMNS, PC_MATRIX_ROWS, PC_OBJECT, PC_SCALAR, PC_STRUCT, PC_VECTOR, PT_BOOL,
    PT_FLOAT, PT_INT, PT_STRING, PT_VOID, convert, is_sampler, is_shader, is_texture,
};

/// The D3DXERR/HRESULT a failed call returns.
#[derive(Debug, PartialEq, Eq)]
pub enum Fail {
    InvalidCall,
    /// E_FAIL (samplers in SetValue/GetValue).
    Fail,
}

pub type R<T> = Result<T, Fail>;

const INT_FLOAT_MULTI: f32 = 255.0;
const INT_FLOAT_MULTI_INVERSE: f32 = 1.0 / INT_FLOAT_MULTI;

fn f(v: f32) -> u32 {
    v.to_bits()
}

fn fl(v: u32) -> f32 {
    f32::from_bits(v)
}

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// The changes a SetValue/SetTexture makes to texture references: (old, new) pointers.
pub type TextureRefs = Vec<(u32, u32)>;

impl Effect {
    fn put(&mut self, p: usize, i: usize, v: u32) {
        let off = self.params[p].data + 4 * i;
        self.set_word(off, v);
    }

    fn at(&self, p: usize, i: usize) -> u32 {
        self.word(self.params[p].data + 4 * i)
    }

    fn scalar1(&self, p: usize) -> bool {
        let q = &self.params[p];
        q.element_count == 0 && q.rows == 1 && q.columns == 1
    }

    fn numeric(&self, p: usize) -> bool {
        matches!(
            self.params[p].class,
            PC_SCALAR | PC_VECTOR | PC_MATRIX_ROWS | PC_MATRIX_COLUMNS
        )
    }

    /// SetValue: `data` (at least the parameter's size). Texture reference changes are
    /// returned for the caller to AddRef/Release.
    pub fn set_value(&mut self, p: usize, data: &[u8]) -> R<TextureRefs> {
        let q = &self.params[p];
        if q.class == PC_OBJECT && is_sampler(q.ty) {
            return Err(Fail::Fail);
        }
        if (data.len() as u32) < q.bytes {
            return Err(Fail::InvalidCall);
        }
        let bytes = q.bytes as usize;
        let ty = q.ty;
        let mut refs = Vec::new();
        match ty {
            t if is_texture(t) => {
                for i in 0..bytes / 4 {
                    let new = u32::from_le_bytes(data[4 * i..4 * i + 4].try_into().unwrap());
                    let old = self.at(p, i);
                    if new != old {
                        refs.push((old, new));
                    }
                }
            }
            PT_VOID | PT_BOOL | PT_INT | PT_FLOAT | PT_STRING => {}
            t => {
                log::warn!("d3dx: SetValue of type {t}");
                self.set_dirty(p);
                return Ok(refs);
            }
        }
        // Strings: the caller passes guest pointers to its own copies.
        let off = self.params[p].data;
        self.values[off..off + bytes].copy_from_slice(&data[..bytes]);
        self.set_dirty(p);
        Ok(refs)
    }

    /// GetValue: the parameter's bytes (bools normalised). The caller AddRefs objects.
    pub fn get_value(&self, p: usize, bytes: u32) -> R<Vec<u8>> {
        let q = &self.params[p];
        if q.class == PC_OBJECT && is_sampler(q.ty) {
            return Err(Fail::Fail);
        }
        if bytes < q.bytes {
            return Err(Fail::InvalidCall);
        }
        let mut out: Vec<u8> = self.values[q.data..q.data + q.bytes as usize].to_vec();
        if q.ty == PT_BOOL {
            for c in out.chunks_exact_mut(4) {
                let v = (u32::from_le_bytes(c.try_into().unwrap()) != 0) as u32;
                c.copy_from_slice(&v.to_le_bytes());
            }
        }
        Ok(out)
    }

    pub fn set_bool(&mut self, p: usize, b: u32) -> R<()> {
        if !self.scalar1(p) {
            return Err(Fail::InvalidCall);
        }
        let v = convert(self.params[p].ty, b, PT_BOOL);
        self.put(p, 0, v);
        self.set_dirty(p);
        Ok(())
    }

    pub fn get_bool(&self, p: usize) -> R<u32> {
        if !self.scalar1(p) {
            return Err(Fail::InvalidCall);
        }
        Ok(convert(PT_BOOL, self.at(p, 0), self.params[p].ty))
    }

    /// SetBoolArray/SetIntArray/SetFloatArray: `from` is the type of `data`.
    pub fn set_array(&mut self, p: usize, data: &[u32], from: u32) -> R<()> {
        let q = &self.params[p];
        if !matches!(q.class, PC_SCALAR | PC_VECTOR | PC_MATRIX_ROWS) {
            return Err(Fail::InvalidCall);
        }
        let n = data.len().min(q.bytes as usize / 4);
        let ty = q.ty;
        // Bools aren't cropped: SetBoolArray converts them as ints.
        let from = if from == PT_BOOL { PT_INT } else { from };
        for (i, &v) in data.iter().enumerate().take(n) {
            self.put(p, i, convert(ty, v, from));
        }
        self.set_dirty(p);
        Ok(())
    }

    pub fn get_array(&self, p: usize, count: u32, to: u32) -> R<Vec<u32>> {
        if !self.numeric(p) {
            return Err(Fail::InvalidCall);
        }
        let q = &self.params[p];
        let n = (count as usize).min(q.bytes as usize / 4);
        Ok((0..n).map(|i| convert(to, self.at(p, i), q.ty)).collect())
    }

    fn color_vector(&self, p: usize) -> bool {
        let q = &self.params[p];
        q.ty == PT_FLOAT
            && ((q.class == PC_VECTOR && q.columns != 2)
                || (q.class == PC_MATRIX_ROWS && q.rows != 2 && q.columns == 1))
    }

    pub fn set_int(&mut self, p: usize, n: u32) -> R<()> {
        let q = &self.params[p];
        if q.element_count != 0 {
            return Err(Fail::InvalidCall);
        }
        if q.rows == 1 && q.columns == 1 {
            let v = convert(q.ty, n, PT_INT);
            if v != self.at(p, 0) {
                self.put(p, 0, v);
                self.set_dirty(p);
            }
            return Ok(());
        }
        if self.color_vector(p) {
            let comps = q.rows * q.columns;
            self.put(
                p,
                0,
                f(((n & 0xff_0000) >> 16) as f32 * INT_FLOAT_MULTI_INVERSE),
            );
            self.put(
                p,
                1,
                f(((n & 0xff00) >> 8) as f32 * INT_FLOAT_MULTI_INVERSE),
            );
            self.put(p, 2, f((n & 0xff) as f32 * INT_FLOAT_MULTI_INVERSE));
            if comps > 3 {
                self.put(
                    p,
                    3,
                    f(((n & 0xff00_0000) >> 24) as f32 * INT_FLOAT_MULTI_INVERSE),
                );
            }
            self.set_dirty(p);
            return Ok(());
        }
        Err(Fail::InvalidCall)
    }

    pub fn get_int(&self, p: usize) -> R<u32> {
        let q = &self.params[p];
        if q.element_count != 0 {
            return Err(Fail::InvalidCall);
        }
        if q.rows == 1 && q.columns == 1 {
            return Ok(convert(PT_INT, self.at(p, 0), q.ty));
        }
        if self.color_vector(p) {
            let c = |i| (clamp01(fl(self.at(p, i))) * INT_FLOAT_MULTI) as i32 as u32;
            let mut n = c(2);
            n = n.wrapping_add(c(1) << 8);
            n = n.wrapping_add(c(0) << 16);
            if q.columns * q.rows > 3 {
                n = n.wrapping_add(c(3) << 24);
            }
            return Ok(n);
        }
        Err(Fail::InvalidCall)
    }

    pub fn set_float(&mut self, p: usize, v: f32) -> R<()> {
        if !self.scalar1(p) {
            return Err(Fail::InvalidCall);
        }
        let v = convert(self.params[p].ty, f(v), PT_FLOAT);
        if v != self.at(p, 0) {
            self.put(p, 0, v);
            self.set_dirty(p);
        }
        Ok(())
    }

    pub fn get_float(&self, p: usize) -> R<u32> {
        if !self.scalar1(p) {
            return Err(Fail::InvalidCall);
        }
        Ok(convert(PT_FLOAT, self.at(p, 0), self.params[p].ty))
    }

    fn get_vector_of(&self, p: usize) -> [u32; 4] {
        let q = &self.params[p];
        std::array::from_fn(|i| {
            if (i as u32) < q.columns {
                convert(PT_FLOAT, self.at(p, i), q.ty)
            } else {
                0
            }
        })
    }

    fn set_vector_of(&mut self, p: usize, base: usize, v: &[u32; 4]) {
        let (cols, ty) = (self.params[p].columns, self.params[p].ty);
        for i in 0..cols as usize {
            let off = base + 4 * i;
            self.set_word(off, convert(ty, v[i.min(3)], PT_FLOAT));
        }
    }

    pub fn set_vector(&mut self, p: usize, v: [u32; 4]) -> R<()> {
        let q = &self.params[p];
        if q.element_count != 0 || !matches!(q.class, PC_SCALAR | PC_VECTOR) {
            return Err(Fail::InvalidCall);
        }
        if q.ty == PT_INT && q.bytes == 4 {
            let c = |i: usize| (clamp01(fl(v[i])) * INT_FLOAT_MULTI) as u32;
            let n = c(2)
                .wrapping_add(c(1) << 8)
                .wrapping_add(c(0) << 16)
                .wrapping_add(c(3) << 24);
            self.put(p, 0, n);
        } else {
            let base = q.data;
            self.set_vector_of(p, base, &v);
        }
        self.set_dirty(p);
        Ok(())
    }

    pub fn get_vector(&self, p: usize) -> R<[u32; 4]> {
        let q = &self.params[p];
        if q.element_count != 0 || !matches!(q.class, PC_SCALAR | PC_VECTOR) {
            return Err(Fail::InvalidCall);
        }
        if q.ty == PT_INT && q.bytes == 4 {
            let n = self.at(p, 0);
            return Ok([
                f(((n & 0xff_0000) >> 16) as f32 * INT_FLOAT_MULTI_INVERSE),
                f(((n & 0xff00) >> 8) as f32 * INT_FLOAT_MULTI_INVERSE),
                f((n & 0xff) as f32 * INT_FLOAT_MULTI_INVERSE),
                f(((n & 0xff00_0000) >> 24) as f32 * INT_FLOAT_MULTI_INVERSE),
            ]);
        }
        Ok(self.get_vector_of(p))
    }

    pub fn set_vector_array(&mut self, p: usize, vs: &[[u32; 4]]) -> R<()> {
        let q = &self.params[p];
        if q.element_count == 0 || (q.element_count as usize) < vs.len() || q.class != PC_VECTOR {
            return Err(Fail::InvalidCall);
        }
        let members = q.members.clone();
        for (i, v) in vs.iter().enumerate() {
            let m = members[i];
            let base = self.params[m].data;
            self.set_vector_of(m, base, v);
        }
        self.set_dirty(p);
        Ok(())
    }

    pub fn get_vector_array(&self, p: usize, count: u32) -> R<Vec<[u32; 4]>> {
        let q = &self.params[p];
        if count == 0 {
            return Ok(Vec::new());
        }
        if count > q.element_count || q.class != PC_VECTOR {
            return Err(Fail::InvalidCall);
        }
        Ok(q.members[..count as usize]
            .iter()
            .map(|&m| self.get_vector_of(m))
            .collect())
    }

    fn get_matrix_of(&self, p: usize, transpose: bool) -> [u32; 16] {
        let q = &self.params[p];
        let mut m = [0u32; 16];
        for i in 0..4u32 {
            for k in 0..4u32 {
                let dst = if transpose { k * 4 + i } else { i * 4 + k } as usize;
                m[dst] = if i < q.rows && k < q.columns {
                    convert(PT_FLOAT, self.at(p, (i * q.columns + k) as usize), q.ty)
                } else {
                    0
                };
            }
        }
        m
    }

    fn set_matrix_of(&mut self, p: usize, m: &[u32; 16], transpose: bool) {
        let (rows, cols, ty, base) = {
            let q = &self.params[p];
            (q.rows, q.columns, q.ty, q.data)
        };
        for i in 0..rows {
            for k in 0..cols {
                let src = if transpose { k * 4 + i } else { i * 4 + k } as usize;
                let off = base + 4 * (i * cols + k) as usize;
                self.set_word(off, convert(ty, m[src], PT_FLOAT));
            }
        }
    }

    pub fn set_matrix(&mut self, p: usize, m: [u32; 16], transpose: bool) -> R<()> {
        let q = &self.params[p];
        if q.element_count != 0 || q.class != PC_MATRIX_ROWS {
            return Err(Fail::InvalidCall);
        }
        self.set_matrix_of(p, &m, transpose);
        self.set_dirty(p);
        Ok(())
    }

    pub fn get_matrix(&self, p: usize, transpose: bool) -> R<[u32; 16]> {
        let q = &self.params[p];
        if q.element_count != 0 {
            return Err(Fail::InvalidCall);
        }
        match q.class {
            PC_MATRIX_ROWS => Ok(self.get_matrix_of(p, transpose)),
            // GetMatrixTranspose of a scalar or vector: not transposed (as native).
            PC_SCALAR | PC_VECTOR if transpose => Ok(self.get_matrix_of(p, false)),
            _ => Err(Fail::InvalidCall),
        }
    }

    pub fn set_matrix_array(&mut self, p: usize, ms: &[[u32; 16]], transpose: bool) -> R<()> {
        let q = &self.params[p];
        if (q.element_count as usize) < ms.len() || q.class != PC_MATRIX_ROWS {
            return Err(Fail::InvalidCall);
        }
        let members = q.members.clone();
        for (i, m) in ms.iter().enumerate() {
            self.set_matrix_of(members[i], m, transpose);
        }
        self.set_dirty(p);
        Ok(())
    }

    pub fn get_matrix_array(&self, p: usize, count: u32, transpose: bool) -> R<Vec<[u32; 16]>> {
        let q = &self.params[p];
        if count == 0 {
            return Ok(Vec::new());
        }
        if count > q.element_count || q.class != PC_MATRIX_ROWS {
            return Err(Fail::InvalidCall);
        }
        Ok(q.members[..count as usize]
            .iter()
            .map(|&m| self.get_matrix_of(m, transpose))
            .collect())
    }

    /// SetString: `ptr` is the caller's guest copy of the string.
    pub fn set_string(&mut self, p: usize, ptr: u32) -> R<u32> {
        if self.params[p].ty != PT_STRING {
            return Err(Fail::InvalidCall);
        }
        let old = self.at(p, 0);
        self.put(p, 0, ptr);
        self.set_dirty(p);
        Ok(old)
    }

    pub fn get_string(&self, p: usize) -> R<u32> {
        let q = &self.params[p];
        if q.element_count != 0 || q.ty != PT_STRING {
            return Err(Fail::InvalidCall);
        }
        Ok(self.at(p, 0))
    }

    /// SetTexture: the old texture (for the caller to Release; it AddRefs the new one).
    pub fn set_texture(&mut self, p: usize, tex: u32) -> R<u32> {
        let q = &self.params[p];
        if q.element_count != 0 || !is_texture(q.ty) {
            return Err(Fail::InvalidCall);
        }
        let old = self.at(p, 0);
        if old != tex {
            self.put(p, 0, tex);
            self.set_dirty(p);
        }
        Ok(old)
    }

    pub fn get_texture(&self, p: usize) -> R<u32> {
        let q = &self.params[p];
        if q.element_count != 0 || !is_texture(q.ty) {
            return Err(Fail::InvalidCall);
        }
        Ok(self.at(p, 0))
    }

    pub fn get_shader(&self, p: usize, ty: u32) -> R<u32> {
        let q = &self.params[p];
        if q.element_count != 0 || q.ty != ty || !is_shader(ty) {
            return Err(Fail::InvalidCall);
        }
        Ok(self.at(p, 0))
    }

    /// SetRawValue's refusal before anything is read: an object, or a struct of typed members
    /// (Wine: E_NOTIMPL for these; ours D3DERR_INVALIDCALL, logged), else the bytes of value
    /// storage from the write's start to the end of the effect's values (the most a call can
    /// store; Microsoft reads what it is given).
    pub fn raw_room(&self, p: usize, offset: u32) -> R<usize> {
        let Some(q) = self.params.get(p) else {
            return Err(Fail::InvalidCall);
        };
        if q.class == PC_OBJECT || q.class == PC_STRUCT && q.ty != PT_VOID {
            crate::faked::faked!(
                kind: "differs",
                "d3dx9",
                "ID3DXEffect::SetRawValue of an object or typed struct: D3DERR_INVALIDCALL (Wine: E_NOTIMPL; Microsoft unrecorded)"
            );
            return Err(Fail::InvalidCall);
        }
        Ok(self
            .values
            .len()
            .saturating_sub(q.data.saturating_add(offset as usize)))
    }

    /// The leaves of parameter `t` (members and elements, recursively), in their storage
    /// order.
    fn leaves(&self, t: usize) -> Vec<usize> {
        let (mut out, mut stack) = (Vec::new(), vec![t]);
        while let Some(x) = stack.pop() {
            let Some(q) = self.params.get(x) else {
                continue;
            };
            if q.members.is_empty() {
                out.push(x);
            } else {
                stack.extend(q.members.iter().rev());
            }
        }
        out
    }

    /// SetRawValue: bytes from an offset into a numeric parameter's value, as Microsoft's
    /// d3dx9_27 writes them (tools/wineprobe/d3dx9_effect_consts.ms-d3dx9_27.txt and
    /// d3dx9_effect_raw.ms-d3dx9_27.txt; issue 976): leaf by leaf through the parameter's top-level
    /// parameter (a struct's members, an array's elements), each 4x4 matrix leaf stored
    /// transposed float by float (a row of the source lands in a column) and the rest as given.
    /// Past the top-level parameter's end it goes on into the next top-level parameters while
    /// they are numeric and not structs (the probe's a -> b -> c); Microsoft's writes beyond
    /// that (past the last parameter into the first; past a float4x4 array into an earlier
    /// array rather than the struct after it) follow its own storage order, not ours: the rest
    /// is dropped and logged. Wine: dlls/d3dx9_36/effect.c d3dx_effect_SetRawValue transposes
    /// whole 4x4 matrix parameters and returns E_NOTIMPL for partial ones, other classes and
    /// writes past the end; Microsoft's behaviour wins.
    pub fn set_raw_value(&mut self, p: usize, data: &[u8], offset: u32) -> R<()> {
        self.raw_room(p, offset)?;
        let Some(q) = self.params.get(p) else {
            return Err(Fail::InvalidCall);
        };
        let t = q.top.unwrap_or(p);
        let start = q.data.saturating_add(offset as usize);
        let end = start.saturating_add(data.len());
        let first = self.top.iter().position(|&x| x == t).unwrap_or(usize::MAX);
        let tops: Vec<usize> = std::iter::once(t)
            .chain(
                self.top
                    .get(first.saturating_add(1)..)
                    .unwrap_or_default()
                    .iter()
                    .copied(),
            )
            .collect();
        let mut written = 0usize;
        let mut dirty = Vec::new();
        // Why the walk stopped short (None: everything was written).
        let mut stop: Option<&'static str> = None;
        'tops: for (n, &top) in tops.iter().enumerate() {
            let at_now = start.saturating_add(written);
            if n > 0 {
                let Some(x) = self.params.get(top) else { break };
                if x.class == PC_OBJECT {
                    stop = Some("object");
                    break;
                }
                if !x.members.is_empty() && x.element_count == 0 || x.class == PC_STRUCT {
                    stop = Some("struct");
                    break;
                }
                if x.data != at_now {
                    stop = Some("gap");
                    break;
                }
            }
            for l in self.leaves(top) {
                let Some(x) = self.params.get(l) else {
                    continue;
                };
                let (base, len) = (x.data, x.bytes as usize);
                let matrix = x.class == PC_MATRIX_ROWS && x.rows == 4 && x.columns == 4;
                let class = x.class;
                let at_now = start.saturating_add(written);
                if len == 0 || base.saturating_add(len) <= at_now {
                    continue; // before the write's start
                }
                if base > at_now {
                    stop = Some("gap");
                    break 'tops;
                }
                if class == PC_OBJECT {
                    stop = Some("object");
                    break 'tops;
                }
                if !matrix && matches!(class, PC_MATRIX_ROWS | PC_MATRIX_COLUMNS) {
                    // Microsoft's layout for these wasn't recorded (Wine: E_NOTIMPL).
                    crate::faked::faked!(
                        "d3dx9",
                        "ID3DXEffect::SetRawValue: non-4x4 or column-class matrix stored untransposed (unverified)"
                    );
                }
                let from = at_now.saturating_sub(base);
                let to = len.min(end.saturating_sub(base));
                for at in from..to {
                    let Some(&b) = data.get(written) else { break };
                    let rel = if matrix {
                        // Float f of the source goes to float (f % 4) * 4 + f / 4: transposed.
                        // (Bytes of a 4x4 matrix: at < 64, so f < 16.)
                        let (f, k) = (at >> 2, at & 3);
                        ((f & 3) << 4) | ((f >> 2) << 2) | k
                    } else {
                        at
                    };
                    if let Some(v) = self.values.get_mut(base.saturating_add(rel)) {
                        *v = b;
                    }
                    written = written.saturating_add(1);
                }
                dirty.push(l);
                if written >= data.len() {
                    break 'tops;
                }
            }
        }
        if written < data.len() {
            match stop.unwrap_or("end") {
                "object" => crate::faked::faked!(
                    "d3dx9",
                    "ID3DXEffect::SetRawValue reached an object parameter: the rest dropped (Microsoft writes on into its own storage)"
                ),
                "struct" => crate::faked::faked!(
                    "d3dx9",
                    "ID3DXEffect::SetRawValue reached a struct parameter: the rest dropped (Microsoft's storage order there isn't ours: its probe skips the struct)"
                ),
                "gap" => crate::faked::faked!(
                    "d3dx9",
                    "ID3DXEffect::SetRawValue reached storage that isn't a value: the rest dropped"
                ),
                _ => crate::faked::faked!(
                    "d3dx9",
                    "ID3DXEffect::SetRawValue past the last parameter: the rest dropped (Microsoft writes on into its first)"
                ),
            }
        }
        if dirty.is_empty() {
            dirty.push(p);
        }
        for l in dirty {
            self.set_dirty(l);
        }
        Ok(())
    }
}
