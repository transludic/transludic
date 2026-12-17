//! The neutral layer of the WebGPU backend: what doesn't know Direct3D, for the d3d9 front end
//! (d3d9/wgpu/mod.rs) and later others (an OpenGL front end: deusex-web hitmanbm/NOTES.md, "The boundary
//! for other front ends"). It holds the command stream (rec.rs) and the frame's rings (constant
//! blocks, draw headers, scratch bytes), the state the page's pass has (so unchanged commands
//! aren't sent), draw merging, texture arrays' storage, bind group layouts and the stats.
//! Front ends describe draws in WebGPU terms: buffers, pipelines, bind groups, vertex ranges.

use super::rec::{H, Kind as K, Op, Rec};
use crate::fxhash::{FxBuildHasher, FxHashMap as HashMap};
type HashSet<K> = std::collections::HashSet<K, FxBuildHasher>;
use std::fmt::Write;

/// Bytes of the frame's constant blocks, headers and scratch data: past these a draw submits
/// what is recorded first (mid-frame).
pub(crate) const DATA_BYTES: u32 = 4 << 20;

pub(crate) const HD_BYTES: u32 = 1 << 20;

pub(crate) const SCRATCH_BYTES: u32 = 4 << 20;

pub(crate) const TEX_USAGE_COPY_SRC: u32 = 1;

pub(crate) const TEX_USAGE_COPY_DST: u32 = 2;

pub(crate) const TEX_USAGE_BINDING: u32 = 4;

pub(crate) const TEX_USAGE_RENDER: u32 = 16;

pub(crate) const BUF_COPY_DST: u32 = 8;

pub(crate) const BUF_INDEX: u32 = 16;

pub(crate) const BUF_VERTEX: u32 = 32;

pub(crate) const BUF_STORAGE: u32 = 128;

/// The 2D arrays of one (width, height, format, levels) class (THESEUS_D3D9_TEXARRAY): chunks
/// of growing size (4, 8, ... 64 layers), each a texture and its array view, with its free layers.
#[derive(Default)]
pub(crate) struct ArrayClass {
    pub(crate) chunks: Vec<(H, H, u32, Vec<u32>)>,
}

/// The stages' textures as a bind group layout sees them: per sampler (slot, view dimension 0 2D
/// 1 cube 2 3D, filterable); slots 0-15 are the fragment stage's, 16 on the vertex stage's.
pub(crate) type Sig = Vec<(u8, u8, bool)>;

/// A cached bind group's key: its layout and its (view, sampler) entries.
pub(crate) type BindGroupKey = (H, Vec<(H, H)>);

/// The bind groups made, by content, with an index from each view to the groups naming it: a
/// texture's release drops its groups without a scan of the whole cache (streaming games free
/// textures every frame while thousands of groups are cached).
#[derive(Default)]
pub(crate) struct BindGroups {
    map: HashMap<BindGroupKey, H>,
    /// View -> groups that named it (some since dropped through another view).
    by_view: HashMap<H, Vec<H>>,
    keys: HashMap<H, BindGroupKey>,
}

impl BindGroups {
    pub(crate) fn get(&self, k: &BindGroupKey) -> Option<&H> {
        self.map.get(k)
    }

    pub(crate) fn insert(&mut self, k: BindGroupKey, b: H) {
        for &(view, _) in &k.1 {
            let list = self.by_view.entry(view).or_default();
            list.push(b);
            // A long-lived view (a dummy texture's) keeps the groups dropped through others:
            // prune them as its list doubles.
            if list.len() >= 64 && list.len().is_power_of_two() {
                let keys = &self.keys;
                list.retain(|g| keys.contains_key(g) || *g == b);
            }
        }
        self.keys.insert(b, k.clone());
        self.map.insert(k, b);
    }

    /// Drop the groups naming any of `views`; their handles (to destroy).
    pub(crate) fn forget_views(&mut self, views: &[H]) -> Vec<H> {
        let mut gone = Vec::new();
        for v in views {
            for b in self.by_view.remove(v).unwrap_or_default() {
                if let Some(k) = self.keys.remove(&b) {
                    self.map.remove(&k);
                    gone.push(b);
                }
            }
        }
        gone
    }

    pub(crate) fn drain(&mut self) -> std::vec::IntoIter<(BindGroupKey, H)> {
        self.by_view.clear();
        self.keys.clear();
        self.map.drain().collect::<Vec<_>>().into_iter()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&BindGroupKey, &H)> {
        self.map.iter()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}

/// GPUShaderStage bits.
pub(crate) const STAGE_VERTEX: u32 = 1;
pub(crate) const STAGE_FRAGMENT: u32 = 2;

#[derive(Default, Clone, Copy, PartialEq)]
pub(crate) struct TargetsKey {
    pub(crate) colors: [H; 4],
    pub(crate) depth: H,
    pub(crate) size: (u32, u32),
}

/// What the page's pass has (so unchanged commands aren't sent). The page restores its own
/// copy after passes it breaks itself (copies, uploads of textures in use).
#[derive(Default)]
pub(crate) struct Cur {
    pub(crate) targets: Option<TargetsKey>,
    pub(crate) pipeline: H,
    pub(crate) bg1: H,
    pub(crate) vbs: [Option<(H, u32)>; 8],
    pub(crate) ib: Option<(H, u32, u32)>,
    pub(crate) viewport: Option<[u32; 6]>,
    pub(crate) scissor: Option<[u32; 4]>,
    pub(crate) stencil_ref: Option<u32>,
    pub(crate) blend: Option<u32>,
}

/// What draws must share to merge: the pass state they're drawn with.
#[derive(Clone, PartialEq)]
pub(crate) struct RunKey {
    pub(crate) targets: Option<TargetsKey>,
    pub(crate) pipeline: H,
    pub(crate) bg1: H,
    pub(crate) vbs: [Option<(H, u32)>; 8],
    pub(crate) ib: Option<(H, u32, u32)>,
    pub(crate) viewport: Option<[u32; 6]>,
    pub(crate) scissor: Option<[u32; 4]>,
    pub(crate) stencil_ref: Option<u32>,
    pub(crate) blend: Option<u32>,
}

/// Consecutive indexed triangle-list draws with the same state (THESEUS_D3D9_MERGE): drawn as
/// one, their indices made absolute (index + base vertex) in the frame's scratch buffer, and a
/// run header whose entries map each draw's first vertex to its header (wgsl::DID).
pub(crate) struct Run {
    pub(crate) key: RunKey,
    /// Per draw: (index count, first index, base vertex, first vertex, header).
    pub(crate) draws: Vec<(u32, u32, i32, u32, u32)>,
    pub(crate) indices: Vec<u32>,
    /// The draws' vertex ranges (first, last), sorted: draws merge while their ranges are
    /// disjoint, the header's entries sorted by first vertex for the vertex stage's search.
    pub(crate) ranges: Vec<(u32, u32)>,
}

#[derive(Default)]
pub(crate) struct Stats {
    pub(crate) frames: u32,
    pub(crate) draws: u64,
    pub(crate) pipelines: u64,
    pub(crate) bind_groups: u64,
    pub(crate) vbs: u64,
    pub(crate) ibs: u64,
    pub(crate) writes: u64,
    pub(crate) write_bytes: u64,
    pub(crate) data_bytes: u64,
    pub(crate) blocks_reused: u64,
    /// Draw calls made (merged runs count once) and draws merged into runs.
    pub(crate) calls: u64,
    pub(crate) merged: u64,
    /// Submits mid-frame for writes over what earlier draws read.
    pub(crate) hazard_submits: u64,
    /// Why a draw didn't join the run before it (THESEUS_D3D9_MERGE): not mergeable (topology,
    /// user pointers, ...), vertices not after the run's, and each RunKey field that differed.
    pub(crate) breaks: [u64; 11],
    pub(crate) since: u64,
}

/// The neutral state: rings, the pass's state, merging, texture arrays, layouts, stats.
pub(crate) struct Core {
    pub(crate) rec: Rec,
    pub(crate) data_buf: H,
    pub(crate) hd_buf: H,
    pub(crate) scratch_buf: H,
    pub(crate) bg0: H,
    pub(crate) bgl0: H,
    /// The frame's constant blocks, headers and scratch bytes since the last submit.
    pub(crate) data: Vec<[u32; 4]>,
    pub(crate) hd: Vec<[u32; 4]>,
    pub(crate) scratch: Vec<u8>,
    /// The last vertex and pixel blocks: (contents, base).
    pub(crate) last_vs: (Vec<[u32; 4]>, u32),
    pub(crate) last_ps: (Vec<[u32; 4]>, u32),
    pub(crate) layouts: HashMap<Sig, (H, H)>,
    pub(crate) bind_groups: BindGroups,
    pub(crate) cur: Cur,
    pub(crate) warned: HashSet<String>,
    pub(crate) stats: Option<Stats>,
    /// THESEUS_D3D9_MERGE=1: merge runs of draws; the run being gathered.
    pub(crate) merge: bool,
    pub(crate) run: Option<Run>,
    /// The key of the run drawn last, while no other draw followed (the merge stats).
    pub(crate) last_run: Option<RunKey>,
    /// Per buffer, the byte ranges draws read since the last submit (sync_buffer).
    pub(crate) drawn: HashMap<H, Vec<(u32, u32)>>,
    /// Textures sampled or drawn into since the last submit: writing one submits first, here
    /// (the page would otherwise submit the draws before this frame's blocks are written).
    pub(crate) used_tex: HashSet<H>,
    /// THESEUS_D3D9_TEXARRAY=1: 2D textures as layers of shared arrays, by class; and the bytes
    /// the arrays take against the bytes their used layers would (the stats' memory overhead).
    pub(crate) texarray: bool,
    pub(crate) arrays: HashMap<(u32, u32, &'static str, u32), ArrayClass>,
    pub(crate) array_bytes: (u64, u64),
}

impl Core {
    /// The canvas (w x h), the rings and bind group 0 (blocks and headers), set once.
    pub(crate) fn new(w: u32, h: u32) -> Core {
        let rec = Rec::new();
        rec.call(Op::Canvas, &[w, h, 1]);
        let bgl0 = rec.create(
            K::BindGroupLayout,
            r#"{"label":"d3d9 constants","entries":[[0,"storage",3],[1,"storage",3]]}"#,
        );
        let buf = |size: u32, usage: u32, label: &str| {
            rec.create(
                K::Buffer,
                &format!(r#"{{"size":{size},"usage":{usage},"label":"{label}"}}"#),
            )
        };
        let data_buf = buf(DATA_BYTES, BUF_STORAGE | BUF_COPY_DST, "d3d9 blocks");
        let hd_buf = buf(HD_BYTES, BUF_STORAGE | BUF_COPY_DST, "d3d9 headers");
        let scratch_buf = buf(
            SCRATCH_BYTES,
            BUF_VERTEX | BUF_INDEX | BUF_COPY_DST,
            "d3d9 scratch",
        );
        let bg0 = rec.create(
            K::BindGroup,
            &format!(r#"{{"layout":{bgl0},"entries":[[0,{data_buf}],[1,{hd_buf}]]}}"#),
        );
        // Group 0 (blocks and headers) never changes: set once, the page keeps it across passes.
        rec.call(Op::SetBindGroup, &[0, bg0]);
        Core {
            rec,
            data_buf,
            hd_buf,
            scratch_buf,
            bg0,
            bgl0,
            data: Vec::new(),
            hd: Vec::new(),
            scratch: Vec::new(),
            last_vs: (Vec::new(), u32::MAX),
            last_ps: (Vec::new(), u32::MAX),
            layouts: HashMap::default(),
            bind_groups: BindGroups::default(),
            cur: Cur::default(),
            warned: Default::default(),
            stats: host::env_var("THESEUS_D3D9_STATS").map(|_| Stats {
                since: host::host().time_ns(),
                ..Default::default()
            }),
            merge: host::env_var("THESEUS_D3D9_MERGE").is_some_and(|v| v == "1"),
            run: None,
            last_run: None,
            drawn: HashMap::default(),
            used_tex: HashSet::default(),
            texarray: host::env_var("THESEUS_D3D9_TEXARRAY").is_some_and(|v| v == "1"),
            arrays: HashMap::default(),
            array_bytes: (0, 0),
        }
    }

    /// An indexed triangle-list draw for merging (THESEUS_D3D9_MERGE), with the pass state set:
    /// its indices made absolute (`abs`: index + base vertex, read before the guest may rewrite
    /// them), as drawn (count, first index, base vertex) if it ends up alone, and its header.
    /// It joins the pending run when the state is the run's and its vertices are disjoint from
    /// the run's draws' (the vertex stage tells draws apart by vertex index: wgsl::DID).
    pub(crate) fn queue_indexed(
        &mut self,
        abs: &[u32],
        count: u32,
        first_index: u32,
        base_vertex: i32,
        did: u32,
    ) {
        let key = RunKey {
            targets: self.cur.targets,
            pipeline: self.cur.pipeline,
            bg1: self.cur.bg1,
            vbs: self.cur.vbs,
            ib: self.cur.ib,
            viewport: self.cur.viewport,
            scissor: self.cur.scissor,
            stencil_ref: self.cur.stencil_ref,
            blend: self.cur.blend,
        };
        let first_vertex = abs.iter().copied().min().unwrap_or(0);
        let last = abs.iter().copied().max().unwrap_or(0);
        // Where this draw's range would go among the run's, if disjoint from them.
        let slot = self.run.as_ref().and_then(|r| {
            if r.key != key || r.indices.len() + count as usize > 1 << 18 {
                return None;
            }
            let i = r.ranges.partition_point(|&(a, _)| a < first_vertex);
            let after_prev = i == 0 || r.ranges[i - 1].1 < first_vertex;
            let before_next = i == r.ranges.len() || last < r.ranges[i].0;
            (after_prev && before_next).then_some(i)
        });
        if slot.is_none() {
            let prev = self
                .run
                .as_ref()
                .map(|r| r.key.clone())
                .or(self.last_run.take());
            if let (Some(k), Some(s)) = (prev, self.stats.as_mut()) {
                let k = &k;
                let diff = [
                    k.targets != key.targets,
                    k.pipeline != key.pipeline,
                    k.bg1 != key.bg1,
                    k.vbs != key.vbs,
                    k.ib != key.ib,
                    k.viewport != key.viewport,
                    k.scissor != key.scissor,
                    k.stencil_ref != key.stencil_ref,
                    k.blend != key.blend,
                ];
                if diff.iter().any(|&d| d) {
                    for (i, d) in diff.iter().enumerate() {
                        s.breaks[2 + i] += *d as u64;
                    }
                } else {
                    s.breaks[1] += 1;
                }
            }
            self.flush_run();
            self.run = Some(Run {
                key,
                draws: Vec::new(),
                indices: Vec::new(),
                ranges: Vec::new(),
            });
        }
        let r = self.run.as_mut().unwrap();
        r.indices.extend_from_slice(abs);
        r.draws
            .push((count, first_index, base_vertex, first_vertex, did));
        r.ranges.insert(slot.unwrap_or(0), (first_vertex, last));
    }

    /// A draw drawn as it is (not merged): indexed (count, first index, base vertex) or not
    /// (count, first vertex), with its header.
    pub(crate) fn draw_now(
        &mut self,
        indexed: bool,
        count: u32,
        first: u32,
        base_vertex: i32,
        did: u32,
    ) {
        self.draw_instances(indexed, count, 1, first, base_vertex, did);
    }

    /// A draw of `instances` instances, the first with header `did` (the next ones' headers
    /// follow it).
    pub(crate) fn draw_instances(
        &mut self,
        indexed: bool,
        count: u32,
        instances: u32,
        first: u32,
        base_vertex: i32,
        did: u32,
    ) {
        self.last_run = None;
        if let Some(s) = self.stats.as_mut() {
            s.calls += 1;
            if self.merge {
                s.breaks[0] += 1;
            }
        }
        if indexed {
            self.emit(
                Op::DrawIndexed,
                &[count, instances, first, base_vertex as u32, did],
            );
        } else {
            self.emit(Op::Draw, &[count, instances, first, did]);
        }
    }

    /// Record a command; any but buffer writes draws the pending run first (they change what
    /// it would be drawn with, or how the page tracks what the frame uses).
    pub(crate) fn emit(&mut self, op: Op, args: &[u32]) {
        if !matches!(op, Op::WriteBuffer) {
            self.flush_run();
        }
        self.rec.call(op, args);
    }

    pub(crate) fn emit_bytes(&mut self, op: Op, args: &[u32], bytes: &[u8]) {
        if !matches!(op, Op::WriteBuffer) {
            self.flush_run();
        }
        self.rec.call_bytes(op, args, bytes);
    }

    /// Draw the pending run: one draw as it was, several as one.
    pub(crate) fn flush_run(&mut self) {
        let Some(r) = self.run.take() else {
            return;
        };
        self.last_run = Some(r.key.clone());
        if r.draws.len() == 1 {
            let (count, first, base, _, did) = r.draws[0];
            self.rec
                .call(Op::DrawIndexed, &[count, 1, first, base as u32, did]);
            if let Some(s) = self.stats.as_mut() {
                s.calls += 1;
            }
            return;
        }
        let bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(r.indices.as_ptr() as *const u8, r.indices.len() * 4)
        };
        let Some(at) = self.scratch(bytes, 4) else {
            // No room: one by one.
            for &(count, first, base, _, did) in &r.draws {
                self.rec
                    .call(Op::DrawIndexed, &[count, 1, first, base as u32, did]);
            }
            return;
        };
        let sh = self.scratch_buf;
        self.rec.call(Op::SetIndexBuffer, &[sh, 1, at]);
        self.cur.ib = Some((sh, 1, at));
        let header = self.hd.len() as u32;
        self.hd.push([0, 0, r.draws.len() as u32, header + 1]);
        let mut entries: Vec<[u32; 4]> = r.draws.iter().map(|d| [d.3, d.4, 0, 0]).collect();
        entries.sort_unstable_by_key(|e| e[0]);
        self.hd.extend_from_slice(&entries);
        self.rec
            .call(Op::DrawIndexed, &[r.indices.len() as u32, 1, 0, 0, header]);
        // The draws that follow were set up with the run's index buffer (their set_ib saw it
        // bound): bind it again.
        if let Some(ib) = r.key.ib {
            self.rec.call(Op::SetIndexBuffer, &[ib.0, ib.1, ib.2]);
            self.cur.ib = Some(ib);
        }
        if let Some(s) = self.stats.as_mut() {
            s.calls += 1;
            s.merged += r.draws.len() as u64;
        }
    }

    pub(crate) fn warn_once(&mut self, msg: String) {
        if self.warned.len() < 200 && self.warned.insert(msg.clone()) {
            log::warn!("d3d9 (WebGPU): {msg}");
        }
    }

    /// Write the frame's blocks, headers and scratch bytes, before a submit.
    pub(crate) fn flush_data(&mut self) {
        self.flush_run();
        if !self.data.is_empty() {
            let n = {
                let bytes = words_bytes(&self.data);
                self.rec
                    .call_bytes(Op::WriteBuffer, &[self.data_buf, 0], bytes);
                bytes.len()
            };
            self.count_write(n);
            if let Some(s) = self.stats.as_mut() {
                s.data_bytes += n as u64;
            }
            self.data.clear();
        }
        if !self.hd.is_empty() {
            let n = {
                let bytes = words_bytes(&self.hd);
                self.rec
                    .call_bytes(Op::WriteBuffer, &[self.hd_buf, 0], bytes);
                bytes.len()
            };
            self.count_write(n);
            self.hd.clear();
        }
        if !self.scratch.is_empty() {
            let s = std::mem::take(&mut self.scratch);
            self.rec
                .call_bytes(Op::WriteBuffer, &[self.scratch_buf, 0], &s);
            self.count_write(s.len());
            self.scratch = s;
            self.scratch.clear();
        }
        self.last_vs.1 = u32::MAX;
        self.last_ps.1 = u32::MAX;
    }

    /// Submit what is recorded (mid-frame: the frame's buffers are full, or before a read-back).
    pub(crate) fn submit(&mut self) {
        self.drawn.clear();
        self.used_tex.clear();
        self.flush_data();
        self.emit(Op::Submit, &[]);
    }

    pub(crate) fn count_write(&mut self, n: usize) {
        if let Some(s) = self.stats.as_mut() {
            s.writes += 1;
            s.write_bytes += n as u64;
        }
    }

    /// A free layer of a 2D array of `class` (width, height, format, levels): (texture, view,
    /// layer, chunk index), a new chunk (twice the last's layers, up to 64) when all are taken.
    pub(crate) fn array_layer(
        &mut self,
        class: (u32, u32, &'static str, u32),
        usage: u32,
        bpt: u32,
        block: bool,
    ) -> (H, H, u32, usize) {
        let (w, h, format, levels) = class;
        let c = self.arrays.entry(class).or_default();
        if let Some(i) = c.chunks.iter().position(|ch| !ch.3.is_empty()) {
            let layer = c.chunks[i].3.pop().unwrap();
            let (t, v) = (c.chunks[i].0, c.chunks[i].1);
            self.array_bytes.1 += level_bytes(w, h, levels, bpt, block);
            return (t, v, layer, i);
        }
        // The first chunk: up to 4 layers, fewer for large textures (at most 1 MB of them, at
        // least 1); then twice the last, up to 64.
        let per = level_bytes(w, h, levels, bpt, block);
        let first = ((1u64 << 20) / per.max(1)).clamp(1, 4) as u32;
        let cap = c.chunks.last().map_or(first, |ch| (ch.2 * 2).min(64));
        let t = self.rec.create(
            K::Texture,
            &format!(
                r#"{{"w":{w},"h":{h},"d":{cap},"levels":{levels},"format":"{format}","dim":"2d","usage":{usage},"label":"d3d9 array {w}x{h} {format}"}}"#
            ),
        );
        let v = self.rec.create(
            K::View,
            &format!(
                r#"{{"tex":{t},"dim":"2d-array","mip":0,"mips":{levels},"layer":0,"layers":{cap}}}"#
            ),
        );
        let c = self.arrays.get_mut(&class).unwrap();
        c.chunks.push((t, v, cap, (1..cap).rev().collect()));
        self.array_bytes.0 += per * cap as u64;
        self.array_bytes.1 += per;
        (t, v, 0, c.chunks.len() - 1)
    }

    /// The pipeline layout for a pixel stage's sampler signature (group 1's layout).
    pub(crate) fn layout(&mut self, sig: &Sig) -> (H, H) {
        if let Some(&l) = self.layouts.get(sig) {
            return l;
        }
        let bgl = if sig.is_empty() {
            0
        } else {
            let mut e = String::new();
            for &(slot, dim, filt) in sig {
                let vd = ["2d", "cube", "3d", "2d-array"][dim as usize];
                let st = if filt { "float" } else { "unfilterable-float" };
                let sm = if filt { "filtering" } else { "non-filtering" };
                if !e.is_empty() {
                    e.push(',');
                }
                // Slots 16 on are the vertex stage's (Direct3D 9's vertex texture samplers).
                let vis = if slot >= 16 {
                    STAGE_VERTEX
                } else {
                    STAGE_FRAGMENT
                };
                let _ = write!(
                    e,
                    r#"[{},"texture",{vis},"{vd}","{st}"],[{},"sampler",{vis},"{sm}"]"#,
                    2 * slot,
                    2 * slot + 1
                );
            }
            self.rec.create(
                K::BindGroupLayout,
                &format!(r#"{{"label":"d3d9 textures","entries":[{e}]}}"#),
            )
        };
        let groups = if bgl == 0 {
            format!("[{}]", self.bgl0)
        } else {
            format!("[{},{bgl}]", self.bgl0)
        };
        let pl = self
            .rec
            .create(K::PipelineLayout, &format!(r#"{{"groups":{groups}}}"#));
        self.layouts.insert(sig.clone(), (bgl, pl));
        (bgl, pl)
    }

    /// Copy bytes into the frame's scratch buffer (word-aligned): their offset there.
    pub(crate) fn scratch(&mut self, bytes: &[u8], align: usize) -> Option<u32> {
        let at = self.scratch.len().div_ceil(align.max(4)) * align.max(4);
        if at + bytes.len() > SCRATCH_BYTES as usize {
            return None;
        }
        self.scratch.resize(at, 0);
        self.scratch.extend_from_slice(bytes);
        while self.scratch.len() % 4 != 0 {
            self.scratch.push(0);
        }
        Some(at as u32)
    }

    /// Copy bytes into the scratch buffer at an offset of at least `min_at` (word-aligned): an
    /// instance stream there is bound `min_at` earlier, so that the draw's firstInstance (its
    /// header) lands on its first instance (d3d9 instancing).
    pub(crate) fn scratch_from(&mut self, bytes: &[u8], min_at: usize) -> Option<u32> {
        // (min_at is a header index times a stride: checked, as it may be large.)
        let at = self.scratch.len().max(min_at).checked_next_multiple_of(4)?;
        if at.checked_add(bytes.len())? > SCRATCH_BYTES as usize {
            return None;
        }
        self.scratch.resize(at, 0);
        self.scratch.extend_from_slice(bytes);
        while self.scratch.len() % 4 != 0 {
            self.scratch.push(0);
        }
        Some(at as u32)
    }

    pub(crate) fn set_vb(&mut self, slot: usize, h: H, offset: u32) {
        if self.cur.vbs[slot] != Some((h, offset)) {
            // (Through emit: a pending merged run draws with the buffers it was gathered with.)
            self.emit(Op::SetVertexBuffer, &[slot as u32, h, offset]);
            self.cur.vbs[slot] = Some((h, offset));
            if let Some(s) = self.stats.as_mut() {
                s.vbs += 1;
            }
        }
    }

    pub(crate) fn set_ib(&mut self, h: H, wide: bool, offset: u32) {
        let k = (h, wide as u32, offset);
        if self.cur.ib != Some(k) {
            self.emit(Op::SetIndexBuffer, &[h, wide as u32, offset]);
            self.cur.ib = Some(k);
            if let Some(s) = self.stats.as_mut() {
                s.ibs += 1;
            }
        }
    }

    /// Append a block to the frame's blocks (or reuse the last of its stage): its base.
    pub(crate) fn block(&mut self, b: Vec<[u32; 4]>, vertex: bool) -> u32 {
        let last = if vertex { &self.last_vs } else { &self.last_ps };
        if last.1 != u32::MAX && last.0 == b {
            if let Some(s) = self.stats.as_mut() {
                s.blocks_reused += 1;
            }
            return last.1;
        }
        let base = self.data.len() as u32;
        self.data.extend_from_slice(&b);
        if vertex {
            self.last_vs = (b, base);
        } else {
            self.last_ps = (b, base);
        }
        base
    }

    pub(crate) fn count_frame(&mut self) {
        let Some(s) = self.stats.as_mut() else {
            return;
        };
        s.frames += 1;
        if s.frames < 300 {
            return;
        }
        let words = self.rec.words.take();
        let now = host::host().time_ns();
        let n = s.frames as f64;
        log::info!(
            "d3d9 WebGPU stats: {:.1} draws/frame in {:.1} draw calls ({:.1} merged, {:.1} hazard submits); per frame: {:.1} setPipeline, {:.1} setBindGroup, {:.1} setVertexBuffer, {:.1} setIndexBuffer, {:.1} writes ({:.1} KB), {:.1} KB of constant blocks ({:.1} blocks reused), {:.1} KB of commands; frame {:.2} ms",
            s.draws as f64 / n,
            s.calls as f64 / n,
            s.merged as f64 / n,
            s.hazard_submits as f64 / n,
            s.pipelines as f64 / n,
            s.bind_groups as f64 / n,
            s.vbs as f64 / n,
            s.ibs as f64 / n,
            s.writes as f64 / n,
            s.write_bytes as f64 / n / 1024.0,
            s.data_bytes as f64 / n / 1024.0,
            s.blocks_reused as f64 / n,
            (words * 4) as f64 / n / 1024.0,
            (now - s.since) as f64 / n / 1e6,
        );
        if self.merge {
            let b = s.breaks.map(|v| v as f64 / n);
            log::info!(
                "d3d9 WebGPU merge breaks per frame: {:.1} not mergeable, {:.1} vertices before the run's; key: targets {:.1}, pipeline {:.1}, textures {:.1}, vertex buffers {:.1}, index buffer {:.1}, viewport {:.1}, scissor {:.1}, stencil ref {:.1}, blend factor {:.1}",
                b[0],
                b[1],
                b[2],
                b[3],
                b[4],
                b[5],
                b[6],
                b[7],
                b[8],
                b[9],
                b[10]
            );
        }
        if self.texarray {
            let (all, used) = self.array_bytes;
            log::info!(
                "d3d9 WebGPU texture arrays: {} classes, {} chunks, {:.1} MB allocated for {:.1} MB of layers in use ({:.1} MB overhead)",
                self.arrays.len(),
                self.arrays.values().map(|c| c.chunks.len()).sum::<usize>(),
                all as f64 / 1048576.0,
                used as f64 / 1048576.0,
                (all - used) as f64 / 1048576.0,
            );
        }
        *s = Stats {
            since: now,
            ..Default::default()
        };
    }
}

/// The bytes of a 2D texture's levels.
pub(crate) fn level_bytes(w: u32, h: u32, levels: u32, bpt: u32, block: bool) -> u64 {
    (0..levels)
        .map(|l| {
            let (lw, lh) = ((w >> l).max(1), (h >> l).max(1));
            if block {
                (lw.div_ceil(4) * lh.div_ceil(4) * bpt) as u64
            } else {
                (lw * lh * bpt) as u64
            }
        })
        .sum()
}

pub(crate) fn words_bytes(w: &[[u32; 4]]) -> &[u8] {
    // Safety: plain words.
    unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 16) }
}

#[cfg(test)]
mod bind_group_tests {
    use super::*;

    /// Forgetting a view drops exactly the groups naming it, through the index; a group
    /// dropped through one view isn't dropped again through another.
    #[test]
    fn forget_views_by_index() {
        let mut g = BindGroups::default();
        let (l, s) = (1, 2);
        g.insert((l, vec![(10, s), (11, s)]), 100);
        g.insert((l, vec![(11, s), (12, s)]), 101);
        g.insert((l, vec![(12, s)]), 102);
        assert_eq!(g.forget_views(&[11]), vec![100, 101]);
        assert_eq!(g.len(), 1);
        assert!(g.get(&(l, vec![(10, s), (11, s)])).is_none());
        assert_eq!(g.get(&(l, vec![(12, s)])), Some(&102));
        // 100 is gone already: 10's entry for it is stale.
        assert!(g.forget_views(&[10]).is_empty());
        assert_eq!(g.forget_views(&[12]), vec![102]);
        assert_eq!(g.len(), 0);
    }

    /// A view that outlives many groups (a dummy texture) keeps its list pruned.
    #[test]
    fn long_lived_view_list_pruned() {
        let mut g = BindGroups::default();
        for i in 0..1000u32 {
            g.insert((1, vec![(7, 2), (1000 + i, 2)]), 5000 + i);
            g.forget_views(&[1000 + i]);
        }
        assert_eq!(g.len(), 0);
        assert!(g.by_view[&7].len() < 64, "{}", g.by_view[&7].len());
    }
}
