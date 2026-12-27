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

    /// The effect's raw value image (`RawLayout`), worked out on first use and kept: an effect's
    /// parameters don't change after it is parsed.
    fn raw_layout(&self) -> std::sync::Arc<RawLayout> {
        self.raw_layout
            .get_or_init(|| std::sync::Arc::new(self.build_raw_layout()))
            .clone()
    }

    /// The raw value image in Microsoft's d3dx9_27 order. SetRawValue and its GetValue read-back
    /// treat the effect's values as the image of the constant registers (the recordings of
    /// effect_order_rows_data.rs, issues 976 and 1238):
    /// - the top-level parameters in three groups, each in declaration order: matrices (the
    ///   order of m44, m33, r33, m22 and m43 is the declaration order), then scalars and vectors
    ///   (and arrays of them), then structs (and arrays of them);
    /// - a struct's members and an array's elements in order;
    /// - a scalar or vector (each array element) takes one 16-byte slot, a matrix four, one per
    ///   column whatever its size (float3x3, float2x2 and float4x3 at the top level, float2x2,
    ///   float3x2 and float4x4 in structs), `m[r][c]` at float `4 * c + r` of the slots;
    /// - an object (texture, sampler, string) takes none: the vectors around it follow one
    ///   another.
    /// The image has no bound per parameter: an offset beyond a parameter's own size goes on into
    /// the slots after it. Where it ends isn't settled: the write (sa[1],96,16) past its last slot
    /// returned S_OK with nothing visible changed and the probe's next call ended the process
    /// (exit 5); twelve other writes past the end in p6 returned S_OK and that probe ran on.
    ///
    /// Annotations aren't in it: each is an image of its own (`raw_layout_for`).
    fn build_raw_layout(&self) -> RawLayout {
        let mut tops: Vec<usize> = self
            .top
            .iter()
            .copied()
            .filter(|&t| self.params.get(t).is_some_and(|x| x.class != PC_OBJECT))
            .collect();
        tops.sort_by_key(|&t| match self.params.get(t).map(|x| x.class) {
            Some(PC_MATRIX_ROWS | PC_MATRIX_COLUMNS) => 0,
            Some(PC_STRUCT) => 2,
            _ => 1,
        });
        self.raw_layout_of(tops)
    }

    /// The image `p` is written in, and whether that is an annotation's own: the effect's, or for a
    /// parameter that isn't in it the slots of `p` alone. An annotation's array elements and
    /// matrices take the same 16-byte slots as the top-level ones
    /// (testdata/raw_annotation_arrays.ms-d3dx9_27.txt).
    fn raw_layout_for(&self, p: usize) -> (std::sync::Arc<RawLayout>, bool) {
        let effect = self.raw_layout();
        if effect.spans.get(p).copied().flatten().is_some() {
            return (effect, false);
        }
        (std::sync::Arc::new(self.raw_layout_of(vec![p])), true)
    }

    /// The slots of `tops`, one after another (`build_raw_layout`).
    fn raw_layout_of(&self, tops: Vec<usize>) -> RawLayout {
        let mut layout = RawLayout {
            leaves: Vec::new(),
            slots: 0,
            spans: vec![None; self.params.len()],
        };
        // (parameter, its members already pushed, the slot it began at)
        let mut stack: Vec<(usize, bool, usize)> = Vec::new();
        for top in tops {
            stack.push((top, false, layout.slots));
            while let Some((l, entered, first)) = stack.pop() {
                let Some(y) = self.params.get(l) else {
                    continue;
                };
                if entered {
                    if let Some(span) = layout.spans.get_mut(l) {
                        *span = Some((first, layout.slots));
                    }
                    continue;
                }
                if !y.members.is_empty() {
                    stack.push((l, true, layout.slots));
                    stack.extend(y.members.iter().rev().map(|&m| (m, false, 0)));
                    continue;
                }
                let slots = match y.class {
                    PC_MATRIX_ROWS | PC_MATRIX_COLUMNS => 4,
                    PC_SCALAR | PC_VECTOR => 1,
                    _ => continue,
                };
                let first = layout.slots;
                layout.slots = first.saturating_add(slots);
                layout.leaves.push(RawLeaf {
                    leaf: l,
                    slot: first,
                    slots,
                });
                if let Some(span) = layout.spans.get_mut(l) {
                    *span = Some((first, layout.slots));
                }
            }
        }
        layout
    }

    /// Where SetRawValue's bytes `offset..offset + len` of parameter `p` land in the raw value
    /// image (`raw_layout_for`): from `offset` bytes into the image at `p`'s first slot, as far
    /// as the image goes. An object or a typed struct: D3DERR_INVALIDCALL.
    fn raw_place(
        &self,
        (layout, annotation): (&RawLayout, bool),
        p: usize,
        offset: u32,
        len: usize,
    ) -> R<RawPlace> {
        let Some(q) = self.params.get(p) else {
            return Err(Fail::InvalidCall);
        };
        if q.class == PC_OBJECT || q.class == PC_STRUCT && q.ty != PT_VOID {
            crate::faked::faked!(
                kind: "differs",
                "d3dx9",
                "ID3DXEffect::SetRawValue of an object or typed struct: D3DERR_INVALIDCALL (Wine: E_NOTIMPL; Microsoft answers S_OK for a texture, sampler and string, and the texture's and string's later reads fail; a typed struct was not probed)"
            );
            return Err(Fail::InvalidCall);
        }
        let none = RawPlace {
            start: 0,
            landed: 0,
            stop: None,
        };
        // A struct annotation was never recorded: nothing is written.
        if annotation
            && !matches!(
                q.class,
                PC_MATRIX_ROWS | PC_MATRIX_COLUMNS | PC_SCALAR | PC_VECTOR
            )
        {
            return Ok(RawPlace {
                stop: (len != 0).then_some(RawStop::Annotation),
                ..none
            });
        }
        let Some((first, _)) = layout.spans.get(p).copied().flatten() else {
            // Nothing in it has a value (a struct of objects).
            return Ok(RawPlace {
                stop: (len != 0).then_some(RawStop::End),
                ..none
            });
        };
        let start = first.wrapping_shl(4).saturating_add(offset as usize);
        let end = layout.slots.wrapping_shl(4);
        if len == 0 {
            return Ok(none);
        }
        let landed = len.min(end.saturating_sub(start));
        Ok(RawPlace {
            start,
            landed,
            stop: (landed < len).then_some(if annotation {
                RawStop::Annotation
            } else {
                RawStop::End
            }),
        })
    }

    /// How many of SetRawValue's `len` bytes at `offset` of `p` land (see `raw_place`), and why
    /// the rest don't: the caller reads no more than that from the guest.
    pub fn raw_room(&self, p: usize, offset: u32, len: usize) -> R<(usize, Option<RawStop>)> {
        let (layout, annotation) = self.raw_layout_for(p);
        self.raw_place((&layout, annotation), p, offset, len)
            .map(|w| (w.landed, w.stop))
    }

    /// SetRawValue: `data` written into the raw value image at `offset` bytes into `p` (see
    /// `build_raw_layout` for what lands where; the slots' padding bytes are dropped). Bytes past
    /// the image's end are dropped too; the caller logs that (`raw_room`).
    pub fn set_raw_value(&mut self, p: usize, data: &[u8], offset: u32) -> R<()> {
        let (layout, annotation) = self.raw_layout_for(p);
        let place = self.raw_place((&layout, annotation), p, offset, data.len())?;
        let mut touched: Vec<usize> = Vec::new();
        // The leaf the first byte is in, then each leaf after it in turn: one search, then a walk.
        let mut next = layout
            .leaves
            .partition_point(|r| r.slot.saturating_add(r.slots).wrapping_shl(4) <= place.start);
        let (mut at, mut done) = (place.start, 0usize);
        while done < place.landed {
            let Some(r) = layout.leaves.get(next) else {
                break;
            };
            let rel = at.saturating_sub(r.slot.wrapping_shl(4));
            let n = r
                .slots
                .wrapping_shl(4)
                .saturating_sub(rel)
                .min(place.landed.saturating_sub(done));
            let from = done.min(data.len());
            let chunk = data.get(from..from.saturating_add(n)).unwrap_or_default();
            if self.write_raw_leaf(r.leaf, rel, chunk) {
                touched.push(r.leaf);
            }
            at = at.saturating_add(n);
            done = done.saturating_add(n);
            next = next.saturating_add(1);
        }
        if touched.is_empty() {
            self.set_dirty(p);
        }
        for leaf in touched {
            self.set_dirty(leaf);
        }
        Ok(())
    }

    /// `bytes` into the slots of `leaf` from byte `rel` of them; whether any byte reached the
    /// leaf's own values (a float of the slots a smaller matrix or vector doesn't have is dropped).
    fn write_raw_leaf(&mut self, leaf: usize, rel: usize, bytes: &[u8]) -> bool {
        let Some(q) = self.params.get(leaf) else {
            return false;
        };
        let (class, rows, columns, size, data) = (q.class, q.rows, q.columns, q.bytes, q.data);
        let mut any = false;
        for (i, &b) in bytes.iter().enumerate() {
            let at = rel.saturating_add(i);
            // The float of the leaf's slots this byte is in, and the leaf's own float for it.
            let (float, byte) = (at >> 2, at & 3);
            let own = match class {
                PC_MATRIX_ROWS | PC_MATRIX_COLUMNS => {
                    let (col, row) = (float >> 2, float & 3);
                    (col < columns as usize && row < rows as usize)
                        .then(|| row.saturating_mul(columns as usize).saturating_add(col))
                }
                _ => (float < (size as usize) >> 2).then_some(float),
            };
            let Some(own) = own else { continue };
            let off = data
                .saturating_add(own.saturating_mul(4))
                .saturating_add(byte);
            if let Some(v) = self.values.get_mut(off) {
                *v = b;
                any = true;
            }
        }
        any
    }
}

/// Why SetRawValue's bytes didn't all land (`Effect::raw_room`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawStop {
    /// Past the last slot of the raw value image: dropped here. Microsoft's d3dx9_27 answered S_OK
    /// with nothing visible changed for a write at (sa[1],96,16), and its probe's next call ended
    /// the process (exit 5); the twelve other writes past the end of p6 returned S_OK and the
    /// probe ran on.
    End,
    /// Past the last slot of an annotation, or any byte for a struct annotation, which isn't
    /// written at all. Neither is recorded for Microsoft's d3dx9_27.
    Annotation,
}

/// The raw value image of an effect (`Effect::build_raw_layout`): its leaves in image order, the
/// slots in all, and for each parameter the slots it covers (first, one past the last), None for
/// one not in the image.
#[derive(Clone, Debug, Default)]
pub struct RawLayout {
    leaves: Vec<RawLeaf>,
    slots: usize,
    spans: Vec<Option<(usize, usize)>>,
}

/// One leaf of the raw value image: the leaf's parameter, its first 16-byte slot and how many it takes.
#[derive(Clone, Debug)]
struct RawLeaf {
    leaf: usize,
    slot: usize,
    slots: usize,
}

/// Where SetRawValue's bytes land (`Effect::raw_place`): `landed` of them from byte `start` of
/// the image, the parameter's own one for an annotation (`Effect::raw_layout_for`).
struct RawPlace {
    start: usize,
    landed: usize,
    stop: Option<RawStop>,
}
