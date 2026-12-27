/** WebGPU for the program in the worker: the commands its d3d9 WebGPU backend recorded in wasm
 * memory (win32/winapi/src/webgpu/rec.rs, which numbers the ops as here), run on the game's
 * canvas, like webgl.ts runs the GL ones (the worker never returns to its event loop, so it can't
 * own a device or present a canvas itself).
 *
 * Commands are 32-bit words: the op, then its arguments (floats as their bits, objects as the
 * worker's handles, 0 for none). Bytes go as their length and then the bytes, padded to a word.
 * Every buffer starts with MAGIC.
 *
 * What the player adds to the stream:
 * - **Passes**: begun at the first draw or clear after the targets change (Targets), with a
 *   whole-target Clear before it as its load operation; other clears are a quad. The pass state
 *   last set (pipeline, bind groups, buffers, viewport...) is set again when the player itself
 *   breaks a pass (a copy, an upload of a texture the pass reads, a submit).
 * - **Writes before the submit**: queue writes take effect before the frame's command buffer
 *   runs. Buffer writes are coalesced per buffer (a ring buffer's appends become one write); a
 *   Discard of a buffer the command buffer already uses swaps in a fresh one; a write to a texture
 *   the command buffer uses submits first.
 * - `commands` counts the WebGPU calls made (the page's GL_STATS line reports them per frame). */
import { setGameSize } from "./screen.js";
import { REJECTED, settle } from "./gpuloss.js";
import { GAMMA_WGSL, gammaWords } from "./gamma.js";

export const MAGIC = 0x55475057;

/** ?gpupad (test harnesses): the canvas's height padded to a multiple of 64, the frame in its top
 * rows. Headless Chrome on Linux (Dawn on Vulkan) failed importing a 1280x720 canvas image
 * ("Requested allocation size ... is smaller than the image requires") and lost the device. */
const PAD = new URLSearchParams(location.search).has("gpupad");

/** A 53-bit hash of a string (cyrb53). */
function hash53(str: string, seed = 0): number {
  let h1 = 0xdeadbeef ^ seed, h2 = 0x41c6ce57 ^ seed;
  for (let i = 0; i < str.length; i++) {
    const ch = str.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 2654435761);
    h2 = Math.imul(h2 ^ ch, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507) ^ Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507) ^ Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  return 4294967296 * (2097151 & h2) + (h1 >>> 0);
}

/** The pipeline cache's file in OPFS: webgpu/<program>.json (none: ?nopipecache). */
const CACHE_NAME = (() => {
  const q = new URLSearchParams(location.search);
  if (q.has("nopipecache")) return undefined;
  return `${(q.get("exe") ?? "program").replace(/[^\w-]/g, "_")}.json`;
})();

async function cacheDir() {
  const root = await (navigator.storage as any).getDirectory();
  return root.getDirectoryHandle("webgpu", { create: true });
}

/** For tools: this browser's pipeline list (webgpu/<exe>.json). */
(globalThis as any).__pipelineCache = () => readCache();

async function readCache(): Promise<string | undefined> {
  if (!CACHE_NAME) return undefined;
  const f = await (await (await cacheDir()).getFileHandle(CACHE_NAME)).getFile();
  return f.text();
}

async function writeCache(text: string): Promise<void> {
  const h = await (await cacheDir()).getFileHandle(CACHE_NAME!, { create: true });
  const w = await h.createWritable();
  await w.write(text);
  await w.close();
}

/** A render pipeline's descriptor from the backend's (wgpu/mod.rs Gpu::pipeline). */
function pipelineDesc(d: any, layout: any, vs: any, fs: any): any {
  const ds = d.depth;
  const face = (x: string[]) => ({ compare: x[0], failOp: x[1], depthFailOp: x[2], passOp: x[3] });
  const hasStencil = ds && ds.format.includes("stencil");
  return {
    layout,
    vertex: {
      module: vs, entryPoint: "main",
      // "step":"instance": the buffer advances once per instance (d3d9 SetStreamSourceFreq).
      buffers: d.buffers.map((b: any) => ({ arrayStride: b.stride, stepMode: b.step ?? "vertex", attributes: b.attrs.map((a: any[]) => ({ shaderLocation: a[0], format: a[1], offset: a[2] })) })),
    },
    fragment: {
      module: fs, entryPoint: "main",
      targets: d.targets.map((t: any) => t && {
        format: t.format, writeMask: t.mask,
        blend: t.blend ? { color: { operation: t.blend[0], srcFactor: t.blend[1], dstFactor: t.blend[2] }, alpha: { operation: t.blend[3], srcFactor: t.blend[4], dstFactor: t.blend[5] } } : undefined,
      }),
    },
    primitive: { topology: d.topology, stripIndexFormat: d.strip, frontFace: "cw", cullMode: d.cull },
    depthStencil: ds ? {
      format: ds.format, depthWriteEnabled: ds.write, depthCompare: ds.compare,
      depthBias: ds.bias, depthBiasSlopeScale: ds.slope,
      ...(hasStencil ? { stencilFront: face(ds.front), stencilBack: face(ds.back), stencilReadMask: ds.rmask, stencilWriteMask: ds.wmask } : {}),
    } : undefined,
  };
}

/** ?gpudump=<frame> (debugging): every pass's first color target at the end of the pass, during
 * that frame, as PNG data URLs in `window.__gpudump` (`window.__gpudumpDone` once all are in). */
const DUMP = Number(new URLSearchParams(location.search).get("gpudump") ?? 0);

/** Frames the GPU may be behind (?inflight=N, 0 for no cap): a present past it waits until the
 * oldest frame's work is done, or INFLIGHT_WAIT_MS (a hidden tab, a lost device). */
const INFLIGHT = Number(new URLSearchParams(location.search).get("inflight") ?? 2);
const INFLIGHT_WAIT_MS = 250;

/** ?asyncpipe: pipelines that test depth (a scene's, not a full-screen or UI pass's) are made with
 * createRenderPipelineAsync, their draws skipped until ready (a small draw makes it at once). Off
 * by default. */
const ASYNC_PIPELINES = new URLSearchParams(location.search).has("asyncpipe");
/** A draw of at most this many vertices with a pipeline still being made makes it at once (a
 * quad: a full-screen pass or a UI element, never skipped). */
const ASYNC_SMALL_DRAW = 6;

/** The device, its features, and the canvas format: made before the program starts (host.ts),
 * since the worker records without asking. */
export async function requestGpu(log: (s: string) => void): Promise<{ device: any; features: string[]; adapter: string; lost: boolean } | undefined> {
  const gpu = (navigator as any).gpu;
  if (!gpu) {
    log("WebGPU: navigator.gpu is missing");
    return undefined;
  }
  try {
    // Chrome on Linux with two GPUs (Intel active under Wayland, NVIDIA discrete) returned no
    // adapter for "high-performance" while both were listed as available: ask again without it.
    let adapter = await gpu.requestAdapter({ powerPreference: "high-performance" });
    if (!adapter) {
      log("WebGPU: no high-performance adapter; asking for the default one");
      adapter = (await gpu.requestAdapter()) ?? (await gpu.requestAdapter({ powerPreference: "low-power" }));
    }
    if (!adapter) {
      log("WebGPU: requestAdapter returned no adapter");
      return undefined;
    }
    const want = ["texture-compression-bc"].filter((f) => adapter.features.has(f));
    const device = await adapter.requestDevice({ requiredFeatures: want });
    // Kept: Chrome lost the device ("a valid external Instance reference no longer exists") once
    // nothing held the adapter.
    (globalThis as any).__gpu = { gpu, adapter, device };
    const info = adapter.info ?? {};
    const name = [info.vendor, info.architecture, info.description].filter(Boolean).join(" ") || "unknown";
    // `lost`: a device made early (before the start tap: host.ts gpucheck) may be gone by the
    // time the program starts.
    // With what the player does beyond WebGPU's features: "theseus-instancing", vertex buffers
    // stepped per instance (pipelineDesc), which d3d9's instanced draws wait for.
    const out = { device, features: [...want, "theseus-instancing"], adapter: name, lost: false };
    device.lost?.then((l: any) => {
      out.lost = true;
      log(`WebGPU: device lost: ${l.reason} ${l.message}`);
    });
    return out;
  } catch (e) {
    log(`WebGPU: no device: ${e}`);
    return undefined;
  }
}

const enum Op {
  Create = 1, Destroy = 2,
  WriteBuffer = 20, WriteTexture = 21, Discard = 22,
  Targets = 30, Clear = 31, SetPipeline = 32, SetBindGroup = 33, SetVertexBuffer = 34, SetIndexBuffer = 35,
  Draw = 36, DrawIndexed = 37, Viewport = 38, Scissor = 39, StencilRef = 40, BlendConstant = 41,
  Blit = 50, CopyTexture = 51, ReadTexture = 52,
  Present = 60, Canvas = 61, Submit = 62,
}

const BLIT_WGSL = `
struct V { @builtin(position) p: vec4f, @location(0) uv: vec2f };
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
@group(0) @binding(2) var<storage, read> aux: array<vec4f>;
@vertex fn vs(@builtin(vertex_index) i: u32, @builtin(instance_index) k: u32) -> V {
  let p = vec2f(select(-1.0, 3.0, i == 1u), select(-1.0, 3.0, i == 2u));
  let r = aux[k];
  var v: V;
  v.p = vec4f(p, 0.0, 1.0);
  // uv over the source rectangle r (x0, y0, x1, y1, in 0..1), top row first.
  let f = vec2f(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
  v.uv = r.xy + (r.zw - r.xy) * f;
  return v;
}
@fragment fn fs(v: V) -> @location(0) vec4f { return textureSampleLevel(t, s, v.uv, 0.0); }`;

/** BLIT_WGSL through the display's gamma ramp (gamma.ts): the present's, while there is a ramp. */
const GAMMA_BLIT_WGSL = `${BLIT_WGSL.slice(0, BLIT_WGSL.indexOf("@fragment"))}
@group(0) @binding(3) var<uniform> ramp: array<vec4u, 48>;
${GAMMA_WGSL}
@fragment fn fs(v: V) -> @location(0) vec4f { return vec4f(shown(textureSampleLevel(t, s, v.uv, 0.0).rgb), 1.0); }`;

const CLEAR_WGSL = `
@group(0) @binding(0) var<storage, read> aux: array<vec4f>;
struct V { @builtin(position) p: vec4f, @location(0) @interpolate(flat) k: u32 };
@vertex fn vs(@builtin(vertex_index) i: u32, @builtin(instance_index) k: u32) -> V {
  let p = vec2f(select(-1.0, 3.0, i == 1u), select(-1.0, 3.0, i == 2u));
  var v: V;
  v.p = vec4f(p, aux[k + 1u].x, 1.0);
  v.k = k;
  return v;
}
@fragment fn fs(v: V) -> @location(0) vec4f { return aux[v.k]; }`;

/** CLEAR_WGSL with an output for each color target at `locs` (a pipeline with a target the
 * fragment shader doesn't write, and a write mask, is invalid: a clear with two render targets
 * bound failed the submit). */
function clearWgsl(locs: number[]): string {
  if (locs.length <= 1 && (locs[0] ?? 0) === 0) return CLEAR_WGSL;
  const head = CLEAR_WGSL.slice(0, CLEAR_WGSL.indexOf("@fragment"));
  return `${head}struct O { ${locs.map((i) => `@location(${i}) c${i}: vec4f,`).join(" ")} };
@fragment fn fs(v: V) -> O { var o: O; ${locs.map((i) => `o.c${i} = aux[v.k];`).join(" ")} return o; }`;
}

/** Bytes of the per-submit values of clears and blits (aux), 2 vec4s each. */
const AUX_BYTES = 1 << 16;

type Shadow = {
  pipeline: any; groups: any[]; vbs: ([any, number] | undefined)[]; ib?: [any, string, number];
  viewport?: number[]; scissor?: number[]; stencilRef?: number; blend?: number[];
};

export class WebGPUPlayer {
  /** WebGPU calls made, and draws (GL_STATS). */
  commands = 0;
  draws = 0;
  private objs: any[] = [null];
  private ctx: any;
  private format: string;
  private queue: any;
  private u8 = new Uint8Array(0);
  private u32 = new Uint32Array(0);
  private i32 = new Int32Array(0);
  private f32 = new Float32Array(0);
  private decoder = new TextDecoder();
  private enc: any = null;
  private pass: any = null;
  private targets = { w: 0, h: 0, colors: [0, 0, 0, 0], depth: 0 };
  private pendingClear: { color?: number[]; depth?: number; stencil?: number } | null = null;
  private shadow: Shadow = { pipeline: null, groups: [], vbs: [] };
  /** Buffers and textures the open command encoder uses. */
  private used = new Set<any>();
  /** Coalesced buffer writes: per GPUBuffer, the range and its parts (views of wasm memory, valid
   * until this run ends). */
  private writes = new Map<any, { start: number; end: number; parts: Uint8Array[] }>();
  /** Discarded buffers' storage, free again after the next submit, by descriptor (a buffer's
   * own: `__desc`, which names its Direct3D object), until the buffer is destroyed. (A bind group
   * keeps the textures it reads as `__texs`.) */
  private pool = new Map<string, any[]>();
  private retired: [string, any][] = [];
  private destroyAfterSubmit: any[] = [];
  private aux: any;
  private auxData = new Float32Array(AUX_BYTES / 4);
  private auxCount = 0;
  private auxLayout: any;
  private clearPipes = new Map<string, any>();
  private blitPipes = new Map<string, any>();
  /** The gamma ramp's blit, made with the first ramp: its bind group layout, pipeline and uniform
   * buffer, and the ramp (gammaWords) the buffer holds. */
  private gamma: { layout: any; pipe: any; buffer: any; holds?: Uint32Array } | undefined;
  /** The view last presented, until anything is recorded after it: what `reshow` shows again. */
  private shownView: any;
  private blitGroups = new Map<string, any>();
  private samplers: any[] = [];
  private errors = 0;
  private presented = 0;
  /** Bytes of buffers and (about) textures made, for the log. */
  private allocated = 0;
  /** The bind groups set in the current pass (syncGroups). */
  private passGroups: any[] = [];
  /** Draws skipped for want of a valid pipeline (logged once). */
  private noPipeline = 0;
  /** The formats of the targets, for the pipeline carried over. */
  private targetSig = "";
  private made = [0, 0];
  /** The frame's size on the canvas (Canvas). */
  private frameW = 0;
  private frameH = 0;

  /** `onError`: a failure worth reporting beyond the log (telemetry). */
  constructor(private memory: WebAssembly.Memory, readonly canvas: HTMLCanvasElement, readonly device: any, private log: (text: string) => void, private onError?: (text: string) => void) {
    this.ctx = canvas.getContext("webgpu");
    if (!this.ctx) throw new Error("no WebGPU canvas context");
    this.format = (navigator as any).gpu.getPreferredCanvasFormat();
    this.ctx.configure({ device, format: this.format, alphaMode: "opaque" });
    this.queue = device.queue;
    this.warm();
    device.lost?.then(() => this.log(`WebGPU: at loss: ${this.made[0]} buffers, ${this.made[1]} textures made, ${this.allocated >> 20} MB; ${this.presented} frames`));
    device.addEventListener("uncapturederror", (e: any) => {
      if (++this.errors <= 30) this.log(`WebGPU error: ${e.error.message}`);
      else if (this.errors === 31) this.log("WebGPU: more errors not shown");
    });
    const G = (globalThis as any).GPUBufferUsage;
    this.aux = device.createBuffer({ size: AUX_BYTES, usage: G.STORAGE | G.COPY_DST, label: "player aux" });
    this.auxLayout = device.createBindGroupLayout({
      entries: [
        { binding: 0, visibility: 3, texture: { sampleType: "float" } },
        { binding: 1, visibility: 3, sampler: { type: "filtering" } },
        { binding: 2, visibility: 3, buffer: { type: "read-only-storage" } },
      ],
    });
    this.samplers = ["nearest", "linear"].map((f) => device.createSampler({ magFilter: f, minFilter: f }));
    console.info(`WebGPU: canvas format ${this.format}`);
  }

  private views(buffer: ArrayBuffer) {
    this.u8 = new Uint8Array(buffer);
    this.u32 = new Uint32Array(buffer);
    this.i32 = new Int32Array(buffer);
    this.f32 = new Float32Array(buffer);
  }

  private text(at: number): string {
    const start = (at + 1) * 4;
    return this.decoder.decode(this.u8.slice(start, start + this.u32[at]!));
  }

  /** Run `len` words at `ptr`; a promise when the worker must wait for more than the run (a read-back). */
  run(ptr: number, len: number): Promise<void> | undefined {
    if (this.u8.buffer !== this.memory.buffer) this.views(this.memory.buffer as ArrayBuffer);
    const { u32: u, i32: i, f32: f } = this;
    let p = (ptr >>> 2) + 1; // after MAGIC
    const end = (ptr >>> 2) + len;
    let wait: Promise<void> | undefined;
    try {
      while (p < end) {
        const op = u[p++]!;
        // Where the next op starts, whatever this one does: an op that fails (a destroyed object, a
        // WebGPU call that throws) is reported and skipped, and the rest of the buffer still runs
        // (its writes, its read-backs, which the worker waits for). An unknown op stops it.
        const next = p + this.opWords(op, p);
        try {
          switch (op) {
            case Op.Create: {
              const [h, kind] = [u[p]!, u[p + 1]!];
              this.create(h, kind, JSON.parse(this.text(p + 2)));
              break;
            }
            case Op.Destroy: {
              const t = this.targets;
              if (t.w && (t.colors.includes(u[p]!) || t.depth === u[p]!)) {
                // A target of the pass: its pass and a clear still waiting for it go (the backend
                // sets targets again before it draws: Targets).
                this.pendingClear = null;
                this.endPass();
                t.w = 0;
              }
              const o = this.objs[u[p]!];
              if (o && (o.destroy)) this.destroyAfterSubmit.push(o);
              this.shownView = undefined; // (it may be the one going)
              if (o?.__desc) this.dropSpares(o.__desc);
              this.objs[u[p]!] = null;
              if (o) this.unshadow(o);
              break;
            }
            case Op.WriteBuffer: {
              const [buf, off, n] = [this.objs[u[p]!], u[p + 1]!, u[p + 2]!];
              this.writeBuffer(buf, off, this.u8.subarray((p + 3) * 4, (p + 3) * 4 + n));
              break;
            }
            case Op.WriteTexture: {
              const tex = this.objs[u[p]!];
              const n = u[p + 10]!;
              if (this.used.has(tex)) this.submit();
              const data = this.u8.subarray((p + 11) * 4, (p + 11) * 4 + n);
              const is3d = tex.dimension === "3d";
              this.queue.writeTexture(
                { texture: tex, mipLevel: u[p + 1], origin: { x: u[p + 3], y: u[p + 4], z: is3d ? 0 : u[p + 2] } },
                data, { offset: 0, bytesPerRow: u[p + 8], rowsPerImage: u[p + 9] },
                { width: u[p + 5], height: u[p + 6], depthOrArrayLayers: u[p + 7] });
              this.commands++;
              break;
            }
            case Op.Discard: {
              const h = u[p]!;
              const old = this.objs[h];
              if (old && this.used.has(old)) {
                const desc = old.__desc;
                this.retired.push([desc, old]);
                const free = this.pool.get(desc);
                const fresh = free?.pop() ?? this.newBuffer(desc);
                this.objs[h] = fresh;
              }
              break;
            }
            case Op.Targets: {
              // A clear of the old targets that nothing was drawn after still happens (ColorFill).
              this.applyClearOnly();
              this.endPass();
              this.targets = { w: u[p]!, h: u[p + 1]!, colors: [u[p + 2]!, u[p + 3]!, u[p + 4]!, u[p + 5]!], depth: u[p + 6]! };
              // The last pipeline carries over only to targets of the same formats (the program
              // sets a fitting one otherwise).
              const sig = [...this.targets.colors, this.targets.depth].map((v) => (v ? this.objs[v]?.__tex?.format ?? "?" : "")).join();
              if (sig !== this.targetSig) {
                this.targetSig = sig;
                this.shadow.pipeline = null;
              }
              this.pendingClear = null;
              break;
            }
            case Op.Clear: {
              this.clear(u[p]!, [f[p + 1]!, f[p + 2]!, f[p + 3]!, f[p + 4]!], f[p + 5]!, u[p + 6]!, [u[p + 7]!, u[p + 8]!, u[p + 9]!, u[p + 10]!]);
              break;
            }
            case Op.SetPipeline: {
              const pl = this.objs[u[p]!];
              this.shadow.pipeline = pl;
              // An invalid one isn't set (it would fail the submit): its draws are skipped
              // (drawable); nor one still being made (pipelineLater), set when ready.
              if (pl.__bad || pl.__pending) break;
              if (this.ensurePass()) {
                this.pass.setPipeline(pl);
                this.commands++;
              }
              break;
            }
            case Op.SetBindGroup: {
              const [k, bg] = [u[p]!, this.objs[u[p + 1]!]];
              // Set at the next draw (syncGroups).
              this.shadow.groups[k] = bg;
              break;
            }
            case Op.SetVertexBuffer: {
              const [slot, buf, off] = [u[p]!, this.objs[u[p + 1]!], u[p + 2]!];
              this.shadow.vbs[slot] = [buf, off];
              if (this.ensurePass()) { this.pass.setVertexBuffer(slot, buf, off); this.commands++; this.used.add(buf); }
              break;
            }
            case Op.SetIndexBuffer: {
              const [buf, fmt, off] = [this.objs[u[p]!], u[p + 1] ? "uint32" : "uint16", u[p + 2]!];
              this.shadow.ib = [buf, fmt, off];
              if (this.ensurePass()) { this.pass.setIndexBuffer(buf, fmt, off); this.commands++; this.used.add(buf); }
              break;
            }
            case Op.Draw:
              if (this.drawable(u[p]!) && this.ensurePass()) { this.syncGroups(); this.pass.draw(u[p]!, u[p + 1]!, u[p + 2]!, u[p + 3]!); this.commands++; this.draws++; }
              break;
            case Op.DrawIndexed:
              if (this.drawable(u[p]!) && this.ensurePass()) { this.syncGroups(); this.pass.drawIndexed(u[p]!, u[p + 1]!, u[p + 2]!, i[p + 3]!, u[p + 4]!); this.commands++; this.draws++; }
              break;
            case Op.Viewport: {
              const v = [f[p]!, f[p + 1]!, f[p + 2]!, f[p + 3]!, f[p + 4]!, f[p + 5]!];
              this.shadow.viewport = v;
              if (this.pass) this.setViewport(v);
              break;
            }
            case Op.Scissor: {
              const s = [u[p]!, u[p + 1]!, u[p + 2]!, u[p + 3]!];
              this.shadow.scissor = s;
              if (this.pass) this.setScissor(s);
              break;
            }
            case Op.StencilRef:
              this.shadow.stencilRef = u[p]!;
              if (this.pass) { this.pass.setStencilReference(u[p]!); this.commands++; }
              break;
            case Op.BlendConstant: {
              const c = [f[p]!, f[p + 1]!, f[p + 2]!, f[p + 3]!];
              this.shadow.blend = c;
              if (this.pass) { this.pass.setBlendConstant(c); this.commands++; }
              break;
            }
            case Op.Blit:
              this.blit(this.objs[u[p]!], this.objs[u[p + 1]!], [i[p + 2]!, i[p + 3]!, i[p + 4]!, i[p + 5]!], [i[p + 6]!, i[p + 7]!, i[p + 8]!, i[p + 9]!], u[p + 10]!);
              break;
            case Op.CopyTexture: {
              this.applyClearOnly();
              this.endPass();
              const [src, dst] = [this.objs[u[p]!], this.objs[u[p + 5]!]];
              this.encoder().copyTextureToTexture(
                { texture: src, mipLevel: u[p + 1], origin: { x: u[p + 3], y: u[p + 4], z: u[p + 2] } },
                { texture: dst, mipLevel: u[p + 6], origin: { x: u[p + 8], y: u[p + 9], z: u[p + 7] } },
                { width: u[p + 10], height: u[p + 11], depthOrArrayLayers: 1 });
              this.commands++;
              this.used.add(src);
              this.used.add(dst);
              break;
            }
            case Op.ReadTexture:
              wait = this.readTexture(this.objs[u[p]!], u[p + 1]!, u[p + 2]!, u[p + 3]!, u[p + 4]!, u[p + 5]!, u[p + 6]!);
              break;
            case Op.Present: {
              const w = this.present(this.objs[u[p]!]);
              if (w) wait = wait ? Promise.all([wait, w]).then(() => {}) : w;
              break;
            }
            case Op.Canvas: {
              const c = this.canvas;
              [this.frameW, this.frameH] = [u[p]!, u[p + 1]!];
              const h = PAD ? Math.ceil(u[p + 1]! / 64) * 64 : u[p + 1]!;
              if (c.width !== u[p] || c.height !== h) {
                c.width = u[p]!;
                c.height = h;
                // Configured again at the new size (headless Chrome on Vulkan lost the device
                // presenting to a canvas resized after configure).
                this.ctx.configure({ device: this.device, format: this.format, alphaMode: "opaque" });
              }
              setGameSize(c, u[p]! / u[p + 2]!, u[p + 1]! / u[p + 2]!);
              break;
            }
            case Op.Submit:
              this.submit();
              break;
          }
        } catch (e) {
          this.opFailed(op, e);
        }
        p = next;
      }
    } finally {
      // The run's memory may change once the worker gets it back: writes go now.
      this.flushWrites();
    }
    return wait;
  }

  /** The words of op `op`'s arguments, which start at word `p`. */
  private opWords(op: number, p: number): number {
    const u = this.u32;
    const words = (at: number) => 1 + ((u[at]! + 3) >>> 2);
    switch (op) {
      case Op.Create: case Op.WriteBuffer: return 2 + words(p + 2);
      case Op.WriteTexture: return 10 + words(p + 10);
      case Op.Destroy: case Op.Discard: case Op.SetPipeline: case Op.StencilRef: return 1;
      case Op.SetBindGroup: return 2;
      case Op.SetVertexBuffer: case Op.SetIndexBuffer: case Op.Present: case Op.Canvas: return 3;
      case Op.Draw: case Op.Scissor: case Op.BlendConstant: return 4;
      case Op.DrawIndexed: return 5;
      case Op.Viewport: return 6;
      case Op.Targets: case Op.ReadTexture: return 7;
      case Op.Clear: case Op.Blit: return 11;
      case Op.CopyTexture: return 12;
      case Op.Submit: return 0;
      default: throw new Error(`WebGPU: unknown op ${op}`);
    }
  }

  /** Ops that failed: logged (the first few, and to telemetry), then skipped. */
  private failedOps = 0;
  private opFailed(op: number, e: unknown) {
    const n = ++this.failedOps;
    if (n > 20 && n % 1000 !== 0) return;
    const text = `WebGPU: op ${op} failed, skipped (${n} so far): ${e instanceof Error ? e.message : e}`;
    this.log(text);
    this.onError?.(text);
  }

  /** Whether there is a valid pipeline to draw with. One found invalid only after it was set
   * (asynchronously, popErrorScope) is still the program's: its draws are skipped from then on. */
  private drawable(count: number): boolean {
    let pl = this.shadow.pipeline;
    if (pl?.__pending && !pl.__bad) {
      // Being made (pipelineLater): ready, or a small draw (made now); else skipped.
      if (!pl.__real && count <= ASYNC_SMALL_DRAW) pl.__real = pl.__now();
      if (!pl.__real) {
        this.pipeStats.asyncSkipped++;
        return false;
      }
      pl = this.shadow.pipeline = pl.__real;
      if (this.pass && !pl.__bad) { this.pass.setPipeline(pl); this.commands++; }
    }
    if (pl && !pl.__bad) return true;
    if (this.noPipeline++ === 0) this.log(`WebGPU: a draw with ${pl ? "an invalid" : "no"} pipeline skipped (and others after it)`);
    return false;
  }

  /** A pipeline made with createRenderPipelineAsync (ASYNC_PIPELINES): a stand-in for handle `h`
   * until it's ready (then `__real`, and the handle's object), or `__now()` makes it at once. */
  private pipelineLater(h: number, d: any, key: string, desc: any, n: number): any {
    const dev = this.device;
    const ph: any = { __pending: true, __n: n };
    const ready = (pl: any) => {
      pl.__n = n;
      if (!ph.__real) ph.__real = pl;
      if (this.objs[h] === ph) this.objs[h] = ph.__real;
      this.seenPipelines.add(key);
      this.warmPipelines.set(key, ph.__real);
      this.saveSoon();
      return ph.__real;
    };
    ph.__now = () => {
      const t0 = performance.now();
      const pl = dev.createRenderPipeline(desc);
      this.pipeStats.made++;
      this.pipeStats.frameMade++;
      this.pipeStats.ms += performance.now() - t0;
      return ready(pl);
    };
    dev.createRenderPipelineAsync(desc).then(ready, (e: any) => {
      ph.__bad = true;
      if (ph.__real) ph.__real.__bad = true;
      this.log(`WebGPU: pipeline ${d.vs}/${d.fs} invalid, its draws skipped: ${String(e?.message ?? e).split("\n")[0]}`);
    });
    this.pipeStats.made++;
    return ph;
  }

  /** A buffer destroyed: its spare storage (Discard) goes too, after the submit (a retired one
   * may still be used by it). Kept, a game's buffers' spares added up for good. */
  private dropSpares(desc: string) {
    const spare = this.pool.get(desc);
    if (spare) this.destroyAfterSubmit.push(...spare);
    this.pool.delete(desc);
    const keep: [string, any][] = [];
    for (const r of this.retired) {
      if (r[0] === desc) this.destroyAfterSubmit.push(r[1]);
      else keep.push(r);
    }
    this.retired = keep;
  }

  /** The frame's rows on the canvas (?gpupad pads it below), 0 before the first. */
  frameRows(): number {
    return this.frameH;
  }

  private newBuffer(desc: string) {
    const d = JSON.parse(desc);
    const b = this.device.createBuffer({ size: d.size, usage: d.usage, label: d.label });
    b.__desc = desc;
    this.allocated += d.size;
    this.made[0]!++;
    if (d.size >= 16 << 20) this.log(`WebGPU: buffer ${d.label} ${d.size >> 20} MB (${this.allocated >> 20} MB made)`);
    return b;
  }

  // ---- Pipelines made in earlier runs (THE pipeline cache): compiling one on first use stalled
  // frames for up to seconds on the iPad. Each pipeline made is recorded, by its descriptor with
  // shaders and layouts by content, in OPFS (webgpu/<program>.json, written now and then); the
  // next run creates them all asynchronously at start, and the program's own requests find them.
  private codes = new Map<string, string>();
  private warmModules = new Map<number, any>();
  private warmPipelines = new Map<string, any>();
  private seenPipelines = new Set<string>();
  private layouts = new Map<string, any>();
  private saveTimer: any;
  pipeStats = { made: 0, warm: 0, ms: 0, frameMade: 0, warmed: 0, asyncSkipped: 0 };
  /** ASYNC_PIPELINES (a field for the tests). */
  asyncPipelines = ASYNC_PIPELINES;

  private bindGroupLayout(entries: any[], label?: string) {
    const canon = `B${JSON.stringify(entries)}`;
    let o = this.layouts.get(canon);
    if (o) return o;
    o = this.device.createBindGroupLayout({
      label,
      entries: entries.map((e: any[]) => {
        const [binding, type, vis] = e;
        if (type === "storage") return { binding, visibility: vis, buffer: { type: "read-only-storage" } };
        if (type === "texture") return { binding, visibility: vis, texture: { viewDimension: e[3], sampleType: e[4] } };
        return { binding, visibility: vis, sampler: { type: e[3] } };
      }),
    });
    o.__canon = canon;
    this.layouts.set(canon, o);
    return o;
  }

  private pipelineLayout(groups: string[]) {
    const canon = `L${JSON.stringify(groups)}`;
    let o = this.layouts.get(canon);
    if (o) return o;
    o = this.device.createPipelineLayout({ bindGroupLayouts: groups.map((g) => this.bindGroupLayout(JSON.parse(g.slice(1)))) });
    o.__canon = canon;
    o.__n = groups.length;
    this.layouts.set(canon, o);
    return o;
  }

  private saveSoon() {
    if (this.saveTimer || !CACHE_NAME) return;
    this.saveTimer = setTimeout(() => {
      this.saveTimer = undefined;
      const modules: Record<string, string> = {};
      const pipelines = [...this.seenPipelines];
      for (const k of pipelines) {
        const d = JSON.parse(k);
        modules[d.vs] = this.codes.get(d.vs)!;
        modules[d.fs] = this.codes.get(d.fs)!;
      }
      writeCache(JSON.stringify({ v: 1, modules, pipelines })).catch(() => {});
    }, 5000);
  }

  /** Create the pipelines an earlier run made (asynchronously; each is used once it's ready). */
  async warm(): Promise<void> {
    // This browser's own list, else one shipped beside the page (`<exe>-pipelines.json`, a
    // recorded run's list: the first visit warms them too).
    let text = await readCache().catch(() => undefined);
    if (!text && CACHE_NAME) {
      text = await fetch(`./${CACHE_NAME.replace(/\.json$/, "")}-pipelines.json`, { cache: "no-store" })
        .then((r) => (r.ok && (r.headers.get("Content-Type") ?? "").includes("json") ? r.text() : undefined))
        .catch(() => undefined);
    }
    if (!text) return;
    let c: { v: number; modules: Record<string, string>; pipelines: string[] };
    try {
      c = JSON.parse(text);
    } catch {
      return;
    }
    if (c.v !== 1) return;
    const mods = new Map<string, any>();
    for (const [canon, code] of Object.entries(c.modules)) {
      if (!code) continue;
      const m = this.device.createShaderModule({ code });
      m.__canon = canon;
      mods.set(canon, m);
      this.warmModules.set(Number(canon.slice(1)), m);
      this.codes.set(canon, code);
    }
    const t0 = performance.now();
    await Promise.all(c.pipelines.map(async (key) => {
      const d = JSON.parse(key);
      const vs = mods.get(d.vs), fs = mods.get(d.fs);
      if (!vs || !fs || this.warmPipelines.has(key)) return;
      const layout = this.pipelineLayout(JSON.parse(d.layout.slice(1)));
      try {
        // (A rejection not of a loss: the pipeline isn't valid any more; made, and reported, on use.)
        const pl = await settle<any>(this.device.createRenderPipelineAsync(pipelineDesc(d, layout, vs, fs)), "createRenderPipelineAsync (warm)", this.device, () => {});
        if (pl === REJECTED) return;
        pl.__n = layout.__n;
        if (!this.warmPipelines.has(key)) this.warmPipelines.set(key, pl);
        this.seenPipelines.add(key);
        this.pipeStats.warmed++;
      } catch {
        // (Not valid any more: made, and reported, on use.)
      }
    }));
    this.log(`WebGPU: ${this.pipeStats.warmed} of ${c.pipelines.length} pipelines from earlier runs made in ${(performance.now() - t0).toFixed(0)} ms`);
  }

  private create(h: number, kind: number, d: any) {
    const dev = this.device;
    let o: any;
    switch (kind) {
      case 1: { // shader
        o = this.warmModules.get(hash53(d.code)) ?? dev.createShaderModule({ code: d.code, label: d.label });
        o.__canon = `S${hash53(d.code)}`;
        this.codes.set(o.__canon, d.code);
        if (o.getCompilationInfo) settle(o.getCompilationInfo(), "getCompilationInfo", dev, this.log).then((info: any) => {
          const errs = info === REJECTED ? [] : info.messages.filter((m: any) => m.type === "error");
          if (errs.length) {
            const lines = d.code.split("\n");
            const m = errs[0];
            this.log(`WebGPU: ${d.label} doesn't compile: ${errs.map((e: any) => `${e.lineNum}:${e.linePos} ${e.message}`).join("; ")}\n` +
              lines.slice(Math.max(0, m.lineNum - 4), m.lineNum + 2).join("\n"));
          }
        });
        break;
      }
      case 2: // bind group layout
        o = this.bindGroupLayout(d.entries, d.label);
        break;
      case 3: // pipeline layout
        o = this.pipelineLayout(d.groups.map((g: number) => this.objs[g].__canon));
        break;
      case 4: { // render pipeline
        const layout = this.objs[d.layout], vs = this.objs[d.vs], fs = this.objs[d.fs];
        // Made before (a pipeline cache of an earlier run, warmed at start): no compile now.
        const key = JSON.stringify({ ...d, layout: layout.__canon, vs: vs.__canon, fs: fs.__canon, label: undefined });
        const warm = this.warmPipelines.get(key);
        if (warm) {
          o = warm;
          this.pipeStats.warm++;
          break;
        }
        const tests = d.depth && (d.depth.compare !== "always" || d.depth.write);
        if (this.asyncPipelines && tests && dev.createRenderPipelineAsync) {
          o = this.pipelineLater(h, d, key, pipelineDesc(d, layout, vs, fs), layout.__n);
          break;
        }
        const t0 = performance.now();
        dev.pushErrorScope("validation");
        o = dev.createRenderPipeline(pipelineDesc(d, layout, vs, fs));
        o.__n = layout.__n;
        this.pipeStats.made++;
        this.pipeStats.frameMade++;
        this.pipeStats.ms += performance.now() - t0;
        this.seenPipelines.add(key);
        this.warmPipelines.set(key, o);
        this.saveSoon();
        // An invalid pipeline would fail the whole frame's commands: its draws are skipped once
        // that's known (a frame or so later).
        {
          const pl = o;
          settle(dev.popErrorScope(), "popErrorScope (pipeline)", dev, this.log).then((e: any) => {
            if (!e || e === REJECTED) return;
            pl.__bad = true;
            this.seenPipelines.delete(key);
            this.warmPipelines.delete(key);
            this.log(`WebGPU: pipeline ${d.vs}/${d.fs} invalid, its draws skipped: ${e.message.split("\n")[0]}`);
          });
        }
        break;
      }
      case 5: // texture
        o = dev.createTexture({ size: [d.w, d.h, d.d], mipLevelCount: d.levels, format: d.format, dimension: d.dim, usage: d.usage, label: d.label });
        this.allocated += d.w * d.h * d.d * 4;
        this.made[1]!++;
        if (d.w * d.h * d.d >= 4 << 20) this.log(`WebGPU: texture ${d.label} ${d.w}x${d.h}x${d.d} ${d.format} (${this.allocated >> 20} MB made)`);
        break;
      case 6: { // view
        const t = this.objs[d.tex];
        o = t.createView({ dimension: d.dim, baseMipLevel: d.mip, mipLevelCount: d.mips, baseArrayLayer: d.layer, arrayLayerCount: d.layers, ...(d.aspect ? { aspect: d.aspect } : {}) });
        o.__tex = t;
        o.__mip = d.mip;
        o.__layer = d.layer;
        o.__w = Math.max(1, t.width >> d.mip);
        o.__h = Math.max(1, t.height >> d.mip);
        break;
      }
      case 7: // sampler
        o = dev.createSampler({ magFilter: d.mag, minFilter: d.min, mipmapFilter: d.mip, addressModeU: d.u, addressModeV: d.v, addressModeW: d.w, lodMinClamp: d.lodMin, lodMaxClamp: d.lodMax, maxAnisotropy: d.aniso ?? 1 });
        break;
      case 8: { // bind group
        const GPUBufferC = (globalThis as any).GPUBuffer;
        const texs: any[] = [];
        o = dev.createBindGroup({
          layout: this.objs[d.layout],
          entries: d.entries.map((e: number[]) => {
            const r = this.objs[e[1]];
            if (r instanceof GPUBufferC) return { binding: e[0], resource: { buffer: r } };
            if (r?.__tex) texs.push(r.__tex);
            return { binding: e[0], resource: r };
          }),
        });
        o.__texs = texs;
        break;
      }
      case 9: { // buffer
        const desc = JSON.stringify(d);
        o = this.newBuffer(desc);
        break;
      }
    }
    this.objs[h] = o;
    this.commands++;
  }

  private writeBuffer(buf: any, off: number, data: Uint8Array) {
    const w = this.writes.get(buf);
    if (w && w.end === off) {
      w.parts.push(data);
      w.end += data.length;
      return;
    }
    if (w) this.flushWrite(buf, w);
    this.writes.set(buf, { start: off, end: off + data.length, parts: [data] });
  }

  private flushWrite(buf: any, w: { start: number; end: number; parts: Uint8Array[] }) {
    if (w.parts.length === 1) {
      const d = w.parts[0]!;
      this.queue.writeBuffer(buf, w.start, d.buffer, d.byteOffset, d.length);
    } else {
      const all = new Uint8Array(w.end - w.start);
      let at = 0;
      for (const d of w.parts) { all.set(d, at); at += d.length; }
      this.queue.writeBuffer(buf, w.start, all);
    }
    this.commands++;
  }

  private flushWrites() {
    for (const [buf, w] of this.writes) this.flushWrite(buf, w);
    this.writes.clear();
  }

  private encoder() {
    if (!this.enc) { this.enc = this.device.createCommandEncoder(); this.commands++; this.shownView = undefined; }
    return this.enc;
  }

  private useGroup(bg: any) {
    for (const t of bg.__texs ?? []) this.used.add(t);
  }

  /** Open a pass on the targets, if none is: false when there are none. */
  private ensurePass(): boolean {
    if (this.pass) return true;
    const t = this.targets;
    if (!t.w) return false;
    const pc = this.pendingClear;
    const colorAttachments = t.colors.map((c) => {
      if (!c) return null;
      const v = this.objs[c];
      this.used.add(v.__tex);
      return pc?.color ? { view: v, loadOp: "clear", clearValue: pc.color, storeOp: "store" } : { view: v, loadOp: "load", storeOp: "store" };
    });
    while (colorAttachments.length && !colorAttachments[colorAttachments.length - 1]) colorAttachments.pop();
    let depthStencilAttachment: any;
    if (t.depth) {
      const v = this.objs[t.depth];
      this.used.add(v.__tex);
      const stencil = String(v.__tex.format).includes("stencil");
      depthStencilAttachment = {
        view: v,
        depthLoadOp: pc?.depth !== undefined ? "clear" : "load", depthClearValue: pc?.depth ?? 1, depthStoreOp: "store",
        ...(stencil ? { stencilLoadOp: pc?.stencil !== undefined ? "clear" : "load", stencilClearValue: pc?.stencil ?? 0, stencilStoreOp: "store" } : {}),
      };
    }
    this.pendingClear = null;
    this.pass = this.encoder().beginRenderPass({ colorAttachments, depthStencilAttachment });
    this.commands++;
    this.restore();
    return true;
  }

  /** Set the bind groups a draw is drawn with that the pass doesn't have yet. Bind groups go to
   * the pass only at draws: a group set earlier may sample a texture that is a target of this
   * pass, which WebGPU refuses for the whole pass even when no draw reads it. */
  private syncGroups() {
    const s = this.shadow.groups, pg = this.passGroups;
    // Only the groups the pipeline has (a texture group left from an earlier draw stays out).
    const n = Math.min(s.length, this.shadow.pipeline?.__n ?? s.length);
    for (let k = 0; k < n; k++) {
      const g = s[k];
      if (g && pg[k] !== g) {
        this.pass.setBindGroup(k, g);
        this.useGroup(g);
        pg[k] = g;
        this.commands++;
      }
    }
  }

  /** An object destroyed: out of the pass state that later passes set again (restore). A
   * buffer the program released while it was still bound (a vertex stream it never set again,
   * e.g. Blood Money's slot 1 before a Bink movie) was bound again by every new pass after its
   * destroy(), which failed each submit ("used in submit while destroyed"): nothing drawn. */
  private unshadow(o: any) {
    const s = this.shadow;
    s.vbs.forEach((v, k) => { if (v?.[0] === o) s.vbs[k] = undefined; });
    if (s.ib?.[0] === o) s.ib = undefined;
    s.groups.forEach((g, k) => { if (g === o) s.groups[k] = undefined; });
    if (s.pipeline === o) s.pipeline = null;
  }

  /** Set the pass state last set again (a new pass starts with none). */
  private restore() {
    const s = this.shadow, pass = this.pass;
    if (s.pipeline && !s.pipeline.__bad && !s.pipeline.__pending) { pass.setPipeline(s.pipeline); this.commands++; }
    this.passGroups = [];
    s.vbs.forEach((v, k) => { if (v) { pass.setVertexBuffer(k, v[0], v[1]); this.used.add(v[0]); this.commands++; } });
    if (s.ib) { pass.setIndexBuffer(s.ib[0], s.ib[1], s.ib[2]); this.used.add(s.ib[0]); this.commands++; }
    if (s.viewport) this.setViewport(s.viewport);
    if (s.scissor) this.setScissor(s.scissor);
    if (s.stencilRef !== undefined) { pass.setStencilReference(s.stencilRef); this.commands++; }
    if (s.blend) { pass.setBlendConstant(s.blend); this.commands++; }
  }

  /** The program's viewport, clamped to the current target: the shadow may come from a larger
   * one, and WebGPU refuses a viewport or scissor outside the attachment (the whole command buffer
   * then fails). */
  private setViewport(v: number[]) {
    const t = this.targets;
    const x = Math.min(Math.max(v[0]!, 0), t.w), y = Math.min(Math.max(v[1]!, 0), t.h);
    this.pass.setViewport(x, y, Math.max(0, Math.min(v[2]!, t.w - x)), Math.max(0, Math.min(v[3]!, t.h - y)), v[4], v[5]);
    this.commands++;
  }

  /** The program's scissor, clamped to the current target (setViewport). */
  private setScissor(c: number[]) {
    const t = this.targets;
    const x = Math.min(c[0]!, t.w), y = Math.min(c[1]!, t.h);
    this.pass.setScissorRect(x, y, Math.min(c[2]!, t.w - x), Math.min(c[3]!, t.h - y));
    this.commands++;
  }

  private endPass() {
    if (this.pass) {
      this.pass.end();
      this.pass = null;
      this.commands++;
      if (DUMP && this.presented + 1 === DUMP) this.dumpTarget();
    }
  }

  private dumps: (() => Promise<void>)[] = [];
  private passDraws = 0;

  /** ?gpudump: copy the pass's first color target out, to read once the frame is submitted. */
  private dumpTarget() {
    const c = this.targets.colors.find((x) => x);
    const draws = this.draws - this.passDraws;
    this.passDraws = this.draws;
    if (!c) return;
    const v = this.objs[c], t = v.__tex;
    const fmt = String(t.format);
    const bpt = fmt.includes("16float") ? (fmt.startsWith("rgba") ? 8 : fmt.startsWith("rg") ? 4 : 2) : fmt.includes("32float") ? 4 * (fmt.startsWith("rgba") ? 4 : 1) : fmt.startsWith("r8") ? 1 : fmt.startsWith("rg8") ? 2 : 4;
    const w = v.__w, h = v.__h, row = Math.ceil((w * bpt) / 256) * 256;
    const G = (globalThis as any).GPUBufferUsage;
    const buf = this.device.createBuffer({ size: row * h, usage: G.COPY_DST | G.MAP_READ });
    this.encoder().copyTextureToBuffer({ texture: t, mipLevel: v.__mip, origin: [0, 0, v.__layer] }, { buffer: buf, bytesPerRow: row }, [w, h, 1]);
    const n = this.dumps.length, label = `${String(n).padStart(3, "0")} ${t.label} ${w}x${h} ${fmt} mip${v.__mip} draws${draws}`;
    const f16 = (x: number) => {
      const e = (x >> 10) & 31, m = x & 1023, sg = x >> 15 ? -1 : 1;
      return e === 0 ? sg * m * 2 ** -24 : e === 31 ? (m ? NaN : sg * Infinity) : sg * (1 + m / 1024) * 2 ** (e - 15);
    };
    this.dumps.push(() => new Promise<void>((done) => {
      settle(buf.mapAsync(1), "mapAsync (gpudump)", this.device, this.log).then((r) => {
        if (r === REJECTED) return done();
        const src = new Uint8Array(buf.getMappedRange());
        const cv = document.createElement("canvas");
        cv.width = w; cv.height = h;
        const g = cv.getContext("2d")!;
        const img = g.createImageData(w, h);
        const o = img.data;
        for (let y = 0; y < h; y++) {
          for (let x = 0; x < w; x++) {
            const at = y * row + x * bpt, to = (y * w + x) * 4;
            let rgba = [0, 0, 0, 255];
            if (bpt === 4 && !fmt.includes("float") && !fmt.startsWith("rg16")) {
              rgba = fmt.startsWith("bgra") ? [src[at + 2]!, src[at + 1]!, src[at]!, 255] : [src[at]!, src[at + 1]!, src[at + 2]!, 255];
            } else if (fmt.includes("16float")) {
              const ch = bpt / 2, val = (k: number) => Math.min(255, Math.max(0, f16(src[at + 2 * k]! | (src[at + 2 * k + 1]! << 8)) * 255));
              rgba = [val(0), ch > 1 ? val(1) : val(0), ch > 2 ? val(2) : val(0), 255];
            } else if (bpt === 1) {
              rgba = [src[at]!, src[at]!, src[at]!, 255];
            } else if (fmt.includes("32float")) {
              const fv = new Float32Array(src.buffer, src.byteOffset + at, 1)[0]!;
              rgba = [fv * 255, fv * 255, fv * 255, 255];
            }
            o.set(rgba, to);
          }
        }
        g.putImageData(img, 0, 0);
        buf.unmap();
        ((globalThis as any).__gpudump ??= []).push([label, cv.toDataURL("image/png")]);
        done();
      });
    }));
  }

  /** A clear still waiting for its pass (nothing drawn since): open and close a pass to do it. */
  private applyClearOnly() {
    if (this.pendingClear && !this.pass) this.ensurePass();
  }

  submit() {
    this.applyClearOnly();
    this.endPass();
    this.flushWrites();
    if (this.auxCount) {
      // (Offset and size of a typed array are in its elements, floats here: issue 953.)
      this.queue.writeBuffer(this.aux, 0, this.auxData, 0, this.auxCount);
      this.commands++;
      this.auxCount = 0;
    }
    if (this.enc) {
      this.queue.submit([this.enc.finish()]);
      this.commands += 2;
      this.enc = null;
    }
    this.used.clear();
    for (const [desc, b] of this.retired) {
      let free = this.pool.get(desc);
      if (!free) this.pool.set(desc, (free = []));
      free.push(b);
    }
    this.retired = [];
    for (const o of this.destroyAfterSubmit) o.destroy();
    this.destroyAfterSubmit = [];
  }

  /** Two vec4s of per-draw values for the player's own draws: their index. */
  private auxPush(a: number[], b: number[]): number {
    if ((this.auxCount + 8) * 4 > AUX_BYTES) this.submit();
    const k = this.auxCount / 4;
    this.auxData.set(a, this.auxCount);
    this.auxData.set(b, this.auxCount + 4);
    this.auxCount += 8;
    return k;
  }

  private clear(flags: number, color: number[], z: number, s: number, rect: number[]) {
    const t = this.targets;
    if (!t.w) return;
    if (rect[2] === 0 && !this.pass) {
      // The whole target, before anything is drawn: the pass's load operation.
      const pc = (this.pendingClear ??= {});
      if (flags & 1) pc.color = color;
      if (flags & 2) pc.depth = z;
      if (flags & 4) pc.stencil = s;
      return;
    }
    // Its values first: a full aux submits, which ends the pass (more than 2048 clears and blits
    // in a submit).
    const k = this.auxPush(color, [z, 0, 0, 0]);
    if (!this.ensurePass()) return;
    const colors = t.colors.map((c) => (c ? this.objs[c].__tex.format : null));
    while (colors.length && !colors[colors.length - 1]) colors.pop();
    const dfmt = t.depth ? this.objs[t.depth].__tex.format : null;
    const key = `${colors.join()}|${dfmt}|${flags}`;
    let pl = this.clearPipes.get(key);
    if (!pl) {
      const locs = colors.flatMap((f, i) => (f ? [i] : []));
      const module = this.device.createShaderModule({ code: clearWgsl(locs) });
      const stencil = dfmt && String(dfmt).includes("stencil");
      const op = flags & 4 ? "replace" : "keep";
      pl = this.device.createRenderPipeline({
        layout: "auto",
        vertex: { module, entryPoint: "vs" },
        fragment: { module, entryPoint: "fs", targets: colors.map((f) => f && { format: f, writeMask: flags & 1 ? 15 : 0 }) },
        primitive: { topology: "triangle-list" },
        depthStencil: dfmt ? {
          format: dfmt, depthWriteEnabled: !!(flags & 2), depthCompare: "always",
          ...(stencil ? { stencilFront: { compare: "always", passOp: op }, stencilBack: { compare: "always", passOp: op }, stencilWriteMask: 0xff } : {}),
        } : undefined,
      });
      pl.__group = this.device.createBindGroup({ layout: pl.getBindGroupLayout(0), entries: [{ binding: 0, resource: { buffer: this.aux } }] });
      this.clearPipes.set(key, pl);
    }
    const pass = this.pass;
    pass.setPipeline(pl);
    pass.setBindGroup(0, pl.__group);
    pass.setViewport(0, 0, t.w, t.h, 0, 1);
    this.setScissor(rect[2] === 0 ? [0, 0, t.w, t.h] : rect);
    if (flags & 4) pass.setStencilReference(s);
    pass.draw(3, 1, 0, k);
    this.commands += 5;
    // Back to the program's state.
    const sh = this.shadow;
    if (sh.pipeline && !sh.pipeline.__bad && !sh.pipeline.__pending) { pass.setPipeline(sh.pipeline); this.commands++; }
    // Its group 0 replaced the program's: they go back at the next draw.
    this.passGroups = [];
    // Clamped as restore() does (issue 959): the shadow may be a larger target's.
    this.setViewport(sh.viewport ?? [0, 0, t.w, t.h, 0, 1]);
    this.setScissor(sh.scissor ?? [0, 0, t.w, t.h]);
    if (flags & 4 && sh.stencilRef !== undefined) { pass.setStencilReference(sh.stencilRef); this.commands++; }
  }

  /** The gamma ramp's blit (see `gamma`), its buffer holding `ramp`. */
  private gammaBlit(ramp: Uint32Array) {
    if (!this.gamma) {
      const G = (globalThis as any).GPUBufferUsage;
      const layout = this.device.createBindGroupLayout({
        entries: [
          { binding: 0, visibility: 3, texture: { sampleType: "float" } },
          { binding: 1, visibility: 3, sampler: { type: "filtering" } },
          { binding: 2, visibility: 3, buffer: { type: "read-only-storage" } },
          { binding: 3, visibility: 2, buffer: { type: "uniform" } },
        ],
      });
      const module = this.device.createShaderModule({ code: GAMMA_BLIT_WGSL });
      const pipe = this.device.createRenderPipeline({
        layout: this.device.createPipelineLayout({ bindGroupLayouts: [layout] }),
        vertex: { module, entryPoint: "vs" },
        fragment: { module, entryPoint: "fs", targets: [{ format: this.format }] },
        primitive: { topology: "triangle-list" },
      });
      this.gamma = { layout, pipe, buffer: this.device.createBuffer({ size: ramp.byteLength, usage: G.UNIFORM | G.COPY_DST, label: "player gamma ramp" }) };
    }
    if (this.gamma.holds !== ramp) {
      this.queue.writeBuffer(this.gamma.buffer, 0, ramp);
      this.gamma.holds = ramp;
      this.commands++;
    }
    return this.gamma;
  }

  /** Draw `src` scaled into `dst`'s rectangle (a pass of its own), through the gamma `ramp` if
   * given (the present's blit, to the canvas). */
  private blit(src: any, dst: any, s: number[], d: number[], linear: number, ramp?: Uint32Array) {
    this.applyClearOnly();
    this.endPass();
    // Its values before the encoder is taken: a full aux submits, which finishes the encoder.
    const k = this.auxPush([s[0]! / src.__w, s[1]! / src.__h, s[2]! / src.__w, s[3]! / src.__h], [0, 0, 0, 0]);
    const encoder = this.encoder();
    const fmt = dst.__tex ? dst.__tex.format : this.format;
    const gamma = ramp && this.gammaBlit(ramp);
    let pl = gamma ? gamma.pipe : this.blitPipes.get(fmt);
    if (!pl) {
      const module = this.device.createShaderModule({ code: BLIT_WGSL });
      pl = this.device.createRenderPipeline({
        layout: this.device.createPipelineLayout({ bindGroupLayouts: [this.auxLayout] }),
        vertex: { module, entryPoint: "vs" },
        fragment: { module, entryPoint: "fs", targets: [{ format: fmt }] },
        primitive: { topology: "triangle-list" },
      });
      this.blitPipes.set(fmt, pl);
    }
    let bg = gamma ? src.__gammaBlit : src.__blit?.[linear];
    if (!bg && gamma) {
      bg = src.__gammaBlit = this.device.createBindGroup({ layout: gamma.layout, entries: [{ binding: 0, resource: src }, { binding: 1, resource: this.samplers[linear ? 1 : 0] }, { binding: 2, resource: { buffer: this.aux } }, { binding: 3, resource: { buffer: gamma.buffer } }] });
    } else if (!bg) {
      bg = this.device.createBindGroup({ layout: this.auxLayout, entries: [{ binding: 0, resource: src }, { binding: 1, resource: this.samplers[linear ? 1 : 0] }, { binding: 2, resource: { buffer: this.aux } }] });
      (src.__blit ??= [])[linear] = bg;
    }
    const pass = encoder.beginRenderPass({ colorAttachments: [{ view: dst, loadOp: "load", storeOp: "store" }] });
    const dw = dst.__w ?? this.canvas.width, dh = dst.__h ?? this.canvas.height;
    const x0 = Math.max(0, Math.min(d[0]!, d[2]!)), y0 = Math.max(0, Math.min(d[1]!, d[3]!));
    const x1 = Math.min(dw, Math.max(d[0]!, d[2]!)), y1 = Math.min(dh, Math.max(d[1]!, d[3]!));
    pass.setPipeline(pl);
    pass.setBindGroup(0, bg);
    if (x1 > x0 && y1 > y0) {
      pass.setViewport(x0, y0, x1 - x0, y1 - y0, 0, 1);
      pass.draw(3, 1, 0, k);
    }
    pass.end();
    this.commands += 7;
    if (src.__tex) this.used.add(src.__tex);
    if (dst.__tex) this.used.add(dst.__tex);
  }

  /** Frames submitted whose work the GPU hasn't finished (onSubmittedWorkDone), oldest first. */
  private inFlight: Promise<void>[] = [];
  /** Cap on `inFlight` (INFLIGHT; a field for the tests). */
  inflightCap = INFLIGHT;

  /** Draw the frame in `view` to the canvas, through the display's gamma ramp. */
  private toCanvas(view: any) {
    this.applyClearOnly();
    this.endPass();
    const out = this.ctx.getCurrentTexture();
    const ov = out.createView();
    ov.__w = out.width;
    ov.__h = out.height;
    this.commands += 2;
    this.blit(view, ov, [0, 0, view.__w, view.__h], [0, 0, out.width, PAD ? this.frameH : out.height], 1, gammaWords());
    this.submit();
  }

  /** The gamma ramp changed: show the last frame through it, if the program has recorded nothing
   * since (else its next present does: the target may hold half a frame). */
  reshow() {
    const view = this.shownView;
    if (!view || this.enc || this.pendingClear) return;
    this.toCanvas(view);
    this.shownView = view;
  }

  /** Show the frame; a promise when the worker should wait for the GPU before the next (more than
   * `inflightCap` frames queued). */
  private present(view: any): Promise<void> | undefined {
    this.toCanvas(view);
    this.shownView = view;
    this.presented++;
    if (DUMP && this.presented === DUMP) {
      const all = this.dumps.map((f) => f());
      Promise.all(all).then(() => { (globalThis as any).__gpudumpDone = all.length; this.log(`WebGPU: gpudump: ${all.length} targets`); });
    }
    if (!this.inflightCap || !this.queue.onSubmittedWorkDone) return undefined;
    const done = this.queue.onSubmittedWorkDone().catch(() => {});
    const entry: Promise<void> = done.then(() => { this.inFlight = this.inFlight.filter((e) => e !== entry); });
    this.inFlight.push(entry);
    if (this.inFlight.length <= this.inflightCap) return undefined;
    const oldest = this.inFlight[0]!;
    let timer: any;
    const timeout = new Promise<void>((ok) => { timer = setTimeout(() => { this.inFlight = this.inFlight.filter((e) => e !== oldest); ok(); }, INFLIGHT_WAIT_MS); });
    return Promise.race([oldest, timeout]).then(() => clearTimeout(timer));
  }

  private readTexture(tex: any, mip: number, layer: number, w: number, h: number, bpt: number, ptr: number): Promise<void> {
    this.submit();
    const row = Math.ceil((w * bpt) / 256) * 256;
    const G = (globalThis as any).GPUBufferUsage;
    const buf = this.device.createBuffer({ size: row * h, usage: G.COPY_DST | G.MAP_READ });
    const enc = this.device.createCommandEncoder();
    enc.copyTextureToBuffer({ texture: tex, mipLevel: mip, origin: { x: 0, y: 0, z: layer } }, { buffer: buf, bytesPerRow: row }, { width: w, height: h, depthOrArrayLayers: 1 });
    this.queue.submit([enc.finish()]);
    this.commands += 4;
    return settle(buf.mapAsync((globalThis as any).GPUMapMode.READ), "mapAsync (read-back)", this.device, this.log).then((r) => {
      if (r === REJECTED) return;
      const src = new Uint8Array(buf.getMappedRange());
      const dst = new Uint8Array(this.memory.buffer);
      for (let y = 0; y < h; y++) dst.set(src.subarray(y * row, y * row + w * bpt), ptr + y * w * bpt);
      buf.unmap();
      buf.destroy();
    });
  }
}
