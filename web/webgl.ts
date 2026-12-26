/** WebGL for the program in the worker: the GL calls it recorded in wasm memory (opengl32's
 * remote.rs, which numbers the commands as here), run on the game's canvas. The worker never
 * returns to its event loop, so WebGL drawn there could reach the page only by reading every
 * frame back; drawn here, on the page's main thread, the canvas shows it directly.
 *
 * Commands are 32-bit words: the opcode, then its arguments (floats as their bits, objects as
 * the worker's handles, 0 for none). Bytes go as their length (0xffffffff: none) and then the
 * bytes, padded to a word. */
import { setGameSize } from "./screen.js";
import { GlJournal } from "./gljournal.js";
import { gpuLoss, showGpuBlocked, verifyWebGL, watchRestore } from "./gpuloss.js";
import { GammaBlit, gammaWords } from "./gamma.js";
import { hasEnvParam } from "./envname.js";
import { readPixelsInto } from "./readpixels.js";

/** Time texture uploads (?env.THESEUS_GL_STATS, or UTSUSHI_GL_STATS): performance.now() around each. */
const TEX_STATS = hasEnvParam(new URLSearchParams(location.search), "THESEUS_GL_STATS");
/** ?glprof=<modes> (comma-separated), to find where a device's GPU time goes:
 * - `split`: wait for the GPU (a 1-pixel read) each time the program changes framebuffer, and
 *   add the wait to the pass that drew before it (by framebuffer and viewport size);
 * - `nodraw`: skip the draw calls (everything else still runs);
 * - `tiny`: every viewport 1x1 (the draws run, with next to no pixels);
 * - `fence`: time the page's runs of a frame's commands without waiting, and at every 8th frame
 *   also the wait for the GPU to finish it (a 1-pixel read);
 * - `classes`: the page's time per frame in each kind of command (uploads with their bytes,
 *   draws, uniforms, binds, state, shaders, read-backs);
 * - `skip:<class>+<class>...`: skip the commands of those classes (as `classes` names them: e.g.
 *   skip:bufferSubData, skip:texSubImage+compressedTexSubImage), to see what the GPU's time
 *   follows (the picture goes wrong; a measurement only);
 * - `copy`: run each buffer of commands from a copy in an ordinary (not shared) ArrayBuffer, so
 *   no WebGL call gets a view of the shared wasm memory (read-backs land in the copy: a
 *   measurement only). */
const GL_PROF = new Set((new URLSearchParams(location.search).get("glprof") ?? "").split(",").filter((m) => m));
/** ?glprof=skip:a+b: the classes skipped. */
const GL_SKIP = new Set([...GL_PROF].filter((m) => m.startsWith("skip:")).flatMap((m) => m.slice(5).split("+")));

/** ?glprof=classes: the kind of each command. */
function opClass(op: number): string {
  switch (op) {
    case 14: case 102: return "bufferData";
    case 103: return "bufferSubData";
    case 28: case 112: case 146: return "texImage/Storage";
    case 29: case 147: return "texSubImage";
    case 149: return "compressedTexSubImage";
    case 33: case 132: case 133: case 134: return "draw";
    case 30: case 31: case 32: case 130: return "uniform";
    case 13: case 11: case 25: case 117: case 111: case 104: case 105: return "bind";
    case 15: case 16: case 108: case 109: case 110: return "attrib";
    case 18: case 121: case 22: case 123: case 124: return "framebuffer";
    case 2: case 3: case 4: case 5: case 6: case 7: case 9: case 1: case 131: return "shader/program";
    case 47: return "readPixels";
    case 48: case 60: return "present/blit";
    case 46: case 125: case 126: return "clear";
    case 118: case 119: case 26: case 113: return "samplerParam";
    default: return "state/other";
  }
}

/** ?glprof=skip: the words of a command's arguments (for the commands a class can skip). */
function argWords(op: number, u: Uint32Array, p: number, words: (at: number) => number): number {
  switch (op) {
    case 14: return 2 + words(p + 2);
    case 102: return 3;
    case 103: return 2 + words(p + 2);
    case 28: return 8 + words(p + 8);
    case 29: return 8 + words(p + 8);
    case 112: return 5;
    case 146: return 6;
    case 147: return 10 + words(p + 10);
    case 149: return 7 + words(p + 7);
    case 33: return 3;
    case 132: return 4;
    case 133: return 4;
    case 134: return 5;
    case 30: return 18;
    case 31: case 32: return 2;
    case 130: return 4 + u[p + 3]!;
    case 46: return 1;
    case 125: return 7;
    case 126: return 4;
    default: throw new Error(`glprof: can't skip command ${op}`);
  }
}

/** ?glprof=split: GPU time by pass. */
class PassProf {
  /** Totals since the last report, by pass: ms waiting, draws, commands, times seen. */
  passes = new Map<string, { ms: number; draws: number; cmds: number; n: number }>();
  /** The pass being drawn: its framebuffer (the worker's handle), viewport, and what it ran. */
  fb = 0;
  vp = "";
  draws = 0;
  cmds = 0;
  start = 0;
  frames = 0;
  /** Commands run so far. */
  total = 0;
  /** Read format and type by framebuffer handle. */
  private formats = new Map<number, [number, number]>();
  private px = new Uint8Array(16);

  constructor(private gl: WebGL2RenderingContext, private objs: any[]) {
    this.start = performance.now();
  }

  /** Wait for everything drawn so far, and count it to the pass that's ending. */
  end() {
    const cmds = this.total;
    const gl = this.gl;
    const fbo = this.objs[this.fb] ?? null;
    if (this.draws > 0) {
      const prev = gl.getParameter(gl.READ_FRAMEBUFFER_BINDING);
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, fbo);
      let f = this.formats.get(this.fb);
      if (!f) {
        f = [gl.getParameter(gl.IMPLEMENTATION_COLOR_READ_FORMAT), gl.getParameter(gl.IMPLEMENTATION_COLOR_READ_TYPE)];
        this.formats.set(this.fb, f);
      }
      const view = f[1] === gl.FLOAT ? new Float32Array(this.px.buffer) : f[1] === gl.HALF_FLOAT || f[1] === gl.UNSIGNED_SHORT ? new Uint16Array(this.px.buffer) : f[1] === gl.UNSIGNED_INT ? new Uint32Array(this.px.buffer) : f[1] === gl.INT ? new Int32Array(this.px.buffer) : this.px;
      try {
        gl.readPixels(0, 0, 1, 1, f[0], f[1], view);
      } catch {}
      gl.bindFramebuffer(gl.READ_FRAMEBUFFER, prev);
    }
    const now = performance.now();
    const key = `fb${this.fb} ${this.vp}`;
    const e = this.passes.get(key) ?? { ms: 0, draws: 0, cmds: 0, n: 0 };
    e.ms += now - this.start;
    e.draws += this.draws;
    e.cmds += cmds - this.cmds;
    e.n++;
    this.passes.set(key, e);
    this.start = now;
    this.draws = 0;
    this.cmds = cmds;
  }

  /** Per frame, the passes that cost most, as text (and starts over). */
  report(frames: number): string {
    const rows = [...this.passes].sort((a, b) => b[1].ms - a[1].ms);
    const total = rows.reduce((t, [, e]) => t + e.ms, 0);
    const text = `glprof ${frames} frames, ${(total / frames).toFixed(1)} ms/frame: ` +
      rows.slice(0, 14).map(([k, e]) => `${k} ${(e.ms / frames).toFixed(2)}ms x${(e.n / frames).toFixed(1)} d${(e.draws / frames).toFixed(0)} c${(e.cmds / frames).toFixed(0)}`).join("; ");
    this.passes.clear();
    return text;
  }
}

const GL_CHECK = new URLSearchParams(location.search).has("glcheck");

export class WebGL {
  readonly gl: WebGL2RenderingContext;
  /** GL objects by the worker's handles. */
  private objs: any[] = [null];
  /** Whether the scissor test is on: it would clip the copy to the canvas (Present). */
  private scissor = false;
  private u8 = new Uint8Array(0);
  private u32 = new Uint32Array(0);
  private i32 = new Int32Array(0);
  private f32 = new Float32Array(0);
  private decoder = new TextDecoder();
  /** Commands and draw calls run so far (the page's GL_STATS reports them per frame). */
  commands = 0;
  draws = 0;
  /** ?env.THESEUS_GL_STATS: texture uploads (texSubImage, compressedTexSubImage) since the page
   * started: calls, bytes and the page's ms running them, and the compressed ones among them
   * (globalThis.glTexStats). */
  /** ?glprof=split (see GL_PROF). */
  prof: PassProf | undefined;
  texStats = TEX_STATS ? { calls: 0, bytes: 0, ms: 0, compressed: { calls: 0, bytes: 0, ms: 0 } } : undefined;
  glCheckReports = 0;

  constructor(private memory: WebAssembly.Memory, readonly canvas: HTMLCanvasElement, private log: (text: string) => void) {
    // Frames are drawn into a framebuffer of the worker's and copied here when done (Present), so
    // the canvas needs neither depth nor stencil.
    // ?glpreserve: keep the drawing buffer after it's shown (a debugging aid: screenshots of the
    // canvas between frames).
    const preserveDrawingBuffer = new URLSearchParams(location.search).has("glpreserve");
    // A context that doesn't draw (3D blocked for the site after GPU crashes: none at all) would
    // leave a white canvas: the page says so instead (gpuloss.ts).
    const checked = verifyWebGL();
    const gl = checked.ok ? canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, stencil: false, preserveDrawingBuffer }) : null;
    if (!gl) {
      showGpuBlocked(checked.ok ? "no WebGL 2 context" : checked.why);
      throw new Error("no WebGL2");
    }
    this.gl = gl;
    if (GL_PROF.has("split")) this.prof = new PassProf(gl, this.objs);
    if (GL_PROF.size) log(`WebGL: glprof ${[...GL_PROF].join(",")}`);
    // A lost context (a GPU reset, the browser reclaiming memory) comes back if the page asks
    // (preventDefault), with no objects: the journal (gljournal.ts) makes them again as the
    // program left them. Meanwhile commands run on the lost context do nothing. Without a
    // journal (a Direct3D 9 or core-profile program, or too many textures) the program makes them
    // again itself, told through Direct3D 9's lost device, or the page reloads (gpuloss.ts).
    // With the journal: not back in RESTORE_MS (3D blocked for the site), a reload (gpuloss.ts).
    watchRestore(canvas, "WebGL context", undefined, () => {
      if (this.journal) void gpuLoss().lost("WebGL context", async () => false);
    });
    canvas.addEventListener("webglcontextlost", (e) => {
      e.preventDefault();
      log(`WebGL: context lost${this.journal ? "" : " (no journal: the program makes its objects again, or the page reloads)"}`);
      if (!this.journal) void gpuLoss().lost("WebGL context", () => new Promise<boolean>((ok) => (this.restored = ok)));
    });
    canvas.addEventListener("webglcontextrestored", () => {
      this.gamma = undefined;
      this.shown = undefined;
      if (!this.journal) {
        this.forget();
        log("WebGL: context restored: the program's objects are made again by the program");
        this.restored?.(true);
        this.restored = undefined;
        return;
      }
      const start = performance.now();
      const words = this.journal.replay();
      this.replaying = true;
      try {
        this.exec(words, 0, words.length);
      } finally {
        this.replaying = false;
        this.u8 = new Uint8Array(0); // the program's memory again at the next run
      }
      log(`WebGL: context restored (${this.journal.objects()} objects, ${Math.round(words.byteLength / 2 ** 20)} MB, ${Math.round(performance.now() - start)} ms)`);
    });
    (globalThis as any).glJournal = () => this.journal?.stats();
    (globalThis as any).glTexStats = () => this.texStats;
  }

  /** What's needed to make the program's objects and state again after a lost context; undefined
   * once it would hold too much (?nogljournal: none). */
  private journal: GlJournal | undefined = new URLSearchParams(location.search).has("nogljournal")
    ? undefined
    : new GlJournal(() => {
        this.log(`WebGL: textures over ${GlJournal.LIMIT >> 20} MB: a lost context can't be restored`);
        this.journal = undefined;
      });
  /** Running the journal: not recorded again. */
  private replaying = false;
  /** Waiting for the context back (gpuloss.ts's `recreate`). */
  private restored: ((ok: boolean) => void) | undefined;

  /** The context came back with no objects: the handles the worker gave out stand for nothing
   * now (a program that rebuilds numbers its objects from the start again). Commands still
   * naming an old one get null, never another context's object. */
  private forget() {
    this.objs.length = 1;
    this.scissor = false;
    this.classes?.bound.clear();
  }

  private countTex(bytes: number, t0: number, compressed = false) {
    const st = this.texStats!;
    const ms = performance.now() - t0;
    st.calls++;
    st.bytes += bytes;
    st.ms += ms;
    if (compressed) {
      st.compressed.calls++;
      st.compressed.bytes += bytes;
      st.compressed.ms += ms;
    }
  }

  /** The bytes at word `at` (their length, then them) as text. */
  private text(at: number): string {
    const start = (at + 1) * 4;
    // TextDecoder takes no views of shared memory: a copy.
    return this.decoder.decode(this.u8.slice(start, start + this.u32[at]!));
  }

  /** ?glprof=fence: frames, ms running their commands, and for every 8th frame the ms waiting
   * for the GPU after them (sampled frames, their wait). */
  private fence = GL_PROF.has("fence") ? { frames: 0, execMs: 0, sampled: 0, waitMs: 0, waitMax: 0, frameExec: 0 } : undefined;
  /** A Present ran in the last exec. */
  private presented = false;
  /** ?glprof=classes: ms, calls and bytes by kind of command since the last report, and frames. */
  private classes = GL_PROF.has("classes") ? { frames: 0, by: new Map<string, { ms: number; n: number; bytes: number }>(), bound: new Map<number, number>(), buffers: new Map<number, { n: number; bytes: number }>() } : undefined;
  /** ?glprof=copy: the copy commands run from. */
  private scratch = new Uint32Array(0);

  /** The frame last presented (its framebuffer and size), until the program's next commands: what
   * `reshow` shows again. */
  private shown: [WebGLFramebuffer | null, number, number] | undefined;
  /** The gamma ramp's copy to the canvas, made with the first ramp (and again after a lost
   * context). */
  private gamma: GammaBlit | undefined;

  /** The gamma ramp changed: show the last frame through it. */
  reshow() {
    if (this.shown && !this.gl.isContextLost()) this.toCanvas(...this.shown);
  }

  /** Copy the finished frame, `w` x `h` in framebuffer `fb`, to the canvas, through the display's
   * gamma ramp (gamma.ts). */
  private toCanvas(fb: WebGLFramebuffer | null, w: number, h: number) {
    const gl = this.gl;
    if (this.scissor) gl.disable(gl.SCISSOR_TEST);
    // Touch the canvas before the blit (an empty clear), then bind the frame for reading.
    // Once a frame has been shown, the canvas's next command clears it first
    // (preserveDrawingBuffer false). In a WebKitGTK window, when that clear happened in
    // the blit itself, the blit read from the cleared canvas instead of the frame: right
    // after it, the canvas and the bound read framebuffer both read black, and Thief's
    // menus and mission showed black (Deus Ex didn't). Headless screenshots and
    // ?glpreserve never showed it.
    // The touch clears the depth plane, which the canvas doesn't have (depth: false), so
    // it changes nothing: an empty mask did the same, but Chrome warns at each one and
    // stops reporting GL errors after 256 (issue 2203: every presented frame).
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    const ramp = gammaWords();
    // (Not on a lost context, which commands may still reach before the page hears of the loss:
    // it shows nothing, and the program and textures made there would be null for good.)
    if (ramp && !gl.isContextLost()) (this.gamma ??= new GammaBlit(gl, this.log)).show(fb, w, h, ramp);
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, fb);
    if (!ramp) gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, fb);
    if (this.scissor) gl.enable(gl.SCISSOR_TEST);
  }

  /** Run the `len` words of commands at `ptr`. */
  run(ptr: number, len: number) {
    const buffer = this.memory.buffer;
    if (this.u8.buffer !== buffer) {
      // Memory grew (or this is the first run, or the journal ran): views of all of it.
      this.views(buffer);
    }
    const fence = this.fence;
    const t0 = fence ? performance.now() : 0;
    this.presented = false;
    this.shown = undefined;
    if (GL_PROF.has("copy")) {
      if (this.scratch.length < len) this.scratch = new Uint32Array(Math.max(len, this.scratch.length * 2));
      const at = ptr >>> 2;
      this.scratch.set(this.u32.subarray(at, at + len));
      try {
        this.exec(this.scratch, 0, len);
      } finally {
        this.views(this.memory.buffer);
      }
    } else {
      this.exec(this.u32, ptr >>> 2, len);
    }
    const cl = this.classes;
    if (cl && this.presented && ++cl.frames === 100) {
      const rows = [...cl.by].sort((a, b) => b[1].ms - a[1].ms);
      const total = rows.reduce((t, [, e]) => t + e.ms, 0);
      this.log(`glprof classes, ms/frame (calls, KB): total ${(total / 100).toFixed(2)}; ` +
        rows.map(([k, e]) => `${k} ${(e.ms / 100).toFixed(2)} (${(e.n / 100).toFixed(0)}${e.bytes ? `, ${(e.bytes / 100 / 1024).toFixed(0)}` : ""})`).join("; "));
      const bufs = [...cl.buffers].sort((a, b) => b[1].bytes - a[1].bytes);
      this.log(`glprof bufferSubData per frame by buffer (${bufs.length} buffers): ` +
        bufs.slice(0, 12).map(([h, e]) => `#${h} ${(e.n / 100).toFixed(1)}x ${(e.bytes / 100 / 1024).toFixed(0)}KB`).join("; "));
      cl.frames = 0;
      cl.by.clear();
      cl.buffers.clear();
    }
    if (fence) {
      const t1 = performance.now();
      fence.frameExec += t1 - t0;
      if (!this.presented) return;
      fence.execMs += fence.frameExec;
      fence.frameExec = 0;
      if (++fence.frames % 8 === 0) {
        const gl = this.gl;
        gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(4));
        const wait = performance.now() - t1;
        fence.sampled++;
        fence.waitMs += wait;
        fence.waitMax = Math.max(fence.waitMax, wait);
      }
      if (fence.frames === 96) {
        this.log(`glprof fence: ${fence.frames} frames, page ${(fence.execMs / fence.frames).toFixed(2)} ms/frame issuing commands; GPU wait after the frame (${fence.sampled} sampled) ${(fence.waitMs / fence.sampled).toFixed(1)} ms avg, ${fence.waitMax.toFixed(1)} max`);
        Object.assign(fence, { frames: 0, execMs: 0, sampled: 0, waitMs: 0, waitMax: 0 });
      }
    }
  }

  /** A view of the memory of the kind WebGL takes for pixels of this type, and the offset in it
   * of the byte `at` (word-aligned). */
  private pixels(ty: number, at: number): [ArrayBufferView, number] {
    switch (ty) {
      case 0x1400: return [new Int8Array(this.u8.buffer), at]; // BYTE
      case 0x1402: return [new Int16Array(this.u8.buffer), at >>> 1]; // SHORT
      case 0x1403: case 0x140b: case 0x8363: case 0x8033: case 0x8034: // UNSIGNED_SHORT, HALF_FLOAT, packed 16-bit
        return [new Uint16Array(this.u8.buffer), at >>> 1];
      case 0x1404: return [this.i32, at >>> 2]; // INT
      case 0x1406: return [this.f32, at >>> 2]; // FLOAT
      case 0x1405: case 0x84fa: case 0x8368: case 0x8c3b: case 0x8c3e: // UNSIGNED_INT and packed 32-bit
        return [this.u32, at >>> 2];
      default: return [this.u8, at];
    }
  }

  private views(buffer: ArrayBuffer) {
    this.u8 = new Uint8Array(buffer);
    this.u32 = new Uint32Array(buffer);
    this.i32 = new Int32Array(buffer);
    this.f32 = new Float32Array(buffer);
  }

  /** Run `len` words of commands from word `start` of `words`: the program's memory, or the
   * journal's (then views of it replace the memory's until the next run). */
  private exec(cmds: Uint32Array, start: number, len: number) {
    if (cmds !== this.u32) this.views(cmds.buffer as ArrayBuffer);
    const { gl, objs: o, u8, u32: u, i32: i, f32: f } = this;
    const journal = this.replaying ? undefined : this.journal;
    /** Words of bytes at word `at` (their length and them). */
    const words = (at: number) => (u[at] === 0xffffffff ? 1 : 1 + ((u[at]! + 3) >>> 2));
    let p = start;
    const end = p + len;
    let commands = 0, draws = 0;
    const prof = this.prof, nodraw = GL_PROF.has("nodraw"), tiny = GL_PROF.has("tiny");
    const classes = this.replaying ? undefined : this.classes;
    let tc: { ms: number } | undefined, t0 = 0;
    // (The time between runs, the worker's, belongs to no pass.)
    if (prof) prof.start = performance.now();
    while (p < end) {
      const at = p;
      const op = u[p++]!;
      commands++;
      // DrawArrays, DrawElements and their instanced forms.
      if (op === 33 || (op >= 132 && op <= 134)) {
        draws++;
        if (prof) prof.draws++;
        if (nodraw) {
          p += op === 33 ? 3 : op === 132 ? 4 : op === 133 ? 4 : 5;
          continue;
        }
      }
      if (prof) {
        prof.total++;
        if (op === 18 && u[p] !== 0x8ca8 && u[p + 1] !== prof.fb) {
          prof.end();
          prof.fb = u[p + 1]!;
        } else if (op === 41) {
          prof.vp = `${i[p + 2]}x${i[p + 3]}`;
        } else if (op === 48) {
          prof.end();
          if (++prof.frames === 100) {
            this.log(prof.report(100));
            prof.frames = 0;
          }
        }
      }
      if (classes) {
        const c = opClass(op);
        let e = classes.by.get(c);
        if (!e) classes.by.set(c, (e = { ms: 0, n: 0, bytes: 0 }));
        e.n++;
        if (op === 14 || op === 103 || op === 28 || op === 29 || op === 147 || op === 149) {
          const lenAt = op === 14 || op === 103 ? p + 2 : op === 147 ? p + 10 : op === 149 ? p + 7 : p + 8;
          if (u[lenAt] !== 0xffffffff) e.bytes += u[lenAt]!;
        }
        if (op === 13) classes.bound.set(u[p]!, u[p + 1]!);
        else if (op === 103 && u[p + 2] !== 0xffffffff) {
          const h = classes.bound.get(u[p]!) ?? 0;
          const b = classes.buffers.get(h) ?? { n: 0, bytes: 0 };
          b.n++;
          b.bytes += u[p + 2]!;
          classes.buffers.set(h, b);
        }
        tc = e;
        t0 = performance.now();
      }
      if (GL_SKIP.size && GL_SKIP.has(opClass(op))) {
        p = at + 1 + argWords(op, u, at + 1, words);
        continue;
      }
      if (tiny && op === 41) {
        gl.viewport(i[p]!, i[p + 1]!, 1, 1);
        p += 4;
        continue;
      }
      switch (op) {
        case 1: // CreateProgram(h)
          o[u[p]!] = gl.createProgram();
          p += 1;
          break;
        case 2: // CreateShader(h, kind)
          o[u[p]!] = gl.createShader(u[p + 1]!);
          p += 2;
          break;
        case 3: // ShaderSource(shader, source)
          gl.shaderSource(o[u[p]!], this.text(p + 1));
          p += 1 + words(p + 1);
          break;
        case 4: { // CompileShader(shader): the worker assumed it compiles.
          const s = o[u[p]!];
          gl.compileShader(s);
          if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) this.log(`WebGL: shader doesn't compile: ${gl.getShaderInfoLog(s)}`);
          p += 1;
          break;
        }
        case 5: // AttachShader(program, shader)
          gl.attachShader(o[u[p]!], o[u[p + 1]!]);
          p += 2;
          break;
        case 6: // BindAttribLocation(program, index, name)
          gl.bindAttribLocation(o[u[p]!], u[p + 1]!, this.text(p + 2));
          p += 2 + words(p + 2);
          break;
        case 7: { // LinkProgram(program): the worker assumed it links.
          const prog = o[u[p]!];
          gl.linkProgram(prog);
          if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) this.log(`WebGL: program doesn't link: ${gl.getProgramInfoLog(prog)}`);
          p += 1;
          break;
        }
        case 8: // UseProgram(program)
          gl.useProgram(o[u[p]!]);
          p += 1;
          break;
        case 9: // GetUniformLocation(h, program, name)
          o[u[p]!] = gl.getUniformLocation(o[u[p + 1]!], this.text(p + 2));
          p += 2 + words(p + 2);
          break;
        case 10: // CreateVertexArray(h)
          o[u[p]!] = gl.createVertexArray();
          p += 1;
          break;
        case 11: // BindVertexArray(vao)
          gl.bindVertexArray(o[u[p]!]);
          p += 1;
          break;
        case 12: // CreateBuffer(h)
          o[u[p]!] = gl.createBuffer();
          p += 1;
          break;
        case 13: // BindBuffer(target, buffer)
          gl.bindBuffer(u[p]!, o[u[p + 1]!]);
          p += 2;
          break;
        case 14: // BufferData(target, usage, data)
          gl.bufferData(u[p]!, u8, u[p + 1]!, (p + 3) * 4, u[p + 2]!);
          p += 2 + words(p + 2);
          break;
        case 15: // EnableVertexAttribArray(index)
          gl.enableVertexAttribArray(u[p]!);
          p += 1;
          break;
        case 16: // VertexAttribPointer(index, size, type, normalized, stride, offset)
          gl.vertexAttribPointer(u[p]!, i[p + 1]!, u[p + 2]!, u[p + 3] !== 0, i[p + 4]!, i[p + 5]!);
          p += 6;
          break;
        case 17: // CreateFramebuffer(h)
          o[u[p]!] = gl.createFramebuffer();
          p += 1;
          break;
        case 18: // BindFramebuffer(target, framebuffer)
          gl.bindFramebuffer(u[p]!, o[u[p + 1]!]);
          p += 2;
          break;
        case 19: // CreateRenderbuffer(h)
          o[u[p]!] = gl.createRenderbuffer();
          p += 1;
          break;
        case 20: // BindRenderbuffer(target, renderbuffer)
          gl.bindRenderbuffer(u[p]!, o[u[p + 1]!]);
          p += 2;
          break;
        case 21: // RenderbufferStorage(target, format, width, height)
          gl.renderbufferStorage(u[p]!, u[p + 1]!, i[p + 2]!, i[p + 3]!);
          p += 4;
          break;
        case 22: // FramebufferRenderbuffer(target, attachment, renderbuffer target, renderbuffer)
          gl.framebufferRenderbuffer(u[p]!, u[p + 1]!, u[p + 2]!, o[u[p + 3]!]);
          p += 4;
          break;
        case 23: // CreateTexture(h)
          o[u[p]!] = gl.createTexture();
          p += 1;
          break;
        case 24: // DeleteTexture(texture)
          gl.deleteTexture(o[u[p]!]);
          o[u[p]!] = null;
          p += 1;
          break;
        case 25: // BindTexture(target, texture)
          gl.bindTexture(u[p]!, o[u[p + 1]!]);
          p += 2;
          break;
        case 26: // TexParameteri(target, name, value)
          gl.texParameteri(u[p]!, u[p + 1]!, i[p + 2]!);
          p += 3;
          break;
        case 27: // PixelStorei(name, value)
          gl.pixelStorei(u[p]!, i[p + 1]!);
          p += 2;
          break;
        case 28: { // TexImage2D(target, level, internal format, width, height, border, format, type, pixels)
          const [t, l, internal, w, h, b, fmt, ty] = [u[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!, i[p + 4]!, i[p + 5]!, u[p + 6]!, u[p + 7]!];
          if (u[p + 8] === 0xffffffff) gl.texImage2D(t, l, internal, w, h, b, fmt, ty, null);
          else if (ty === gl.UNSIGNED_BYTE) gl.texImage2D(t, l, internal, w, h, b, fmt, ty, u8, (p + 9) * 4);
          else gl.texImage2D(t, l, internal, w, h, b, fmt, ty, ...this.pixels(ty, (p + 9) * 4));
          p += 8 + words(p + 8);
          break;
        }
        case 29: { // TexSubImage2D(target, level, x, y, width, height, format, type, pixels)
          if (u[p + 8] !== 0xffffffff) {
            const ty = u[p + 7]!;
            const [view, at] = ty === gl.UNSIGNED_BYTE ? [u8, (p + 9) * 4] as const : this.pixels(ty, (p + 9) * 4);
            const t0 = this.texStats ? performance.now() : 0;
            gl.texSubImage2D(u[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!, i[p + 4]!, i[p + 5]!, u[p + 6]!, ty, view, at);
            if (this.texStats) this.countTex(u[p + 8]!, t0);
          }
          p += 8 + words(p + 8);
          break;
        }
        case 30: // UniformMatrix4fv(location, transpose, 16 floats)
          gl.uniformMatrix4fv(o[u[p]!], u[p + 1] !== 0, f, p + 2, 16);
          p += 18;
          break;
        case 31: // Uniform1i(location, value)
          gl.uniform1i(o[u[p]!], i[p + 1]!);
          p += 2;
          break;
        case 32: // Uniform1f(location, value)
          gl.uniform1f(o[u[p]!], f[p + 1]!);
          p += 2;
          break;
        case 33: // DrawArrays(mode, first, count)
          gl.drawArrays(u[p]!, i[p + 1]!, i[p + 2]!);
          p += 3;
          break;
        case 34: // Enable(cap)
          if (u[p] === gl.SCISSOR_TEST) this.scissor = true;
          gl.enable(u[p]!);
          p += 1;
          break;
        case 35: // Disable(cap)
          if (u[p] === gl.SCISSOR_TEST) this.scissor = false;
          gl.disable(u[p]!);
          p += 1;
          break;
        case 36: // BlendFunc(source, destination)
          gl.blendFunc(u[p]!, u[p + 1]!);
          p += 2;
          break;
        case 37: // DepthFunc(func)
          gl.depthFunc(u[p]!);
          p += 1;
          break;
        case 38: // DepthMask(flag)
          gl.depthMask(u[p] !== 0);
          p += 1;
          break;
        case 39: // DepthRange(near, far)
          gl.depthRange(f[p]!, f[p + 1]!);
          p += 2;
          break;
        case 40: // PolygonOffset(factor, units)
          gl.polygonOffset(f[p]!, f[p + 1]!);
          p += 2;
          break;
        case 41: // Viewport(x, y, width, height)
          gl.viewport(i[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!);
          p += 4;
          break;
        case 42: // Scissor(x, y, width, height)
          gl.scissor(i[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!);
          p += 4;
          break;
        case 43: // CullFace(mode)
          gl.cullFace(u[p]!);
          p += 1;
          break;
        case 44: // ClearColor(r, g, b, a)
          gl.clearColor(f[p]!, f[p + 1]!, f[p + 2]!, f[p + 3]!);
          p += 4;
          break;
        case 45: // ClearDepth(depth)
          gl.clearDepth(f[p]!);
          p += 1;
          break;
        case 46: // Clear(mask)
          // An empty mask clears nothing (GL ES 3.0 4.2.3), but Chrome answers each with a
          // "clear() called with no buffers" warning, which counts against its 256 messages per
          // context: then real GL errors go unreported (issue 2203; d3d9's Clear of the depth and
          // stencil planes with no depth surface bound comes here empty).
          if (u[p]!) gl.clear(u[p]!);
          p += 1;
          break;
        case 47: { // ReadPixels(x, y, width, height, format, type, at, len): into wasm memory.
          // (A float or 10-bit target reads as FLOAT or UNSIGNED_INT_2_10_10_10_REV: readpixels.ts.)
          const at = u[p + 6]!;
          const err = readPixelsInto(gl, i[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!, u[p + 4]!, u[p + 5]!, u8.subarray(at, at + u[p + 7]!));
          if (err) this.log(`WebGL: readPixels(format 0x${u[p + 4]!.toString(16)}, type 0x${u[p + 5]!.toString(16)}): GL error 0x${err.toString(16)}`);
          p += 8;
          break;
        }
        case 48: { // Present(framebuffer, width, height): show the finished frame drawn into it.
          this.presented = true;
          const [fb, w, h] = [o[u[p]!], i[p + 1]!, i[p + 2]!];
          this.toCanvas(fb, w, h);
          this.shown = [fb, w, h];
          p += 3;
          break;
        }
        case 49: { // Canvas(width, height, scale): the program changed resolution.
          const c = this.canvas;
          if (c.width !== u[p]) c.width = u[p]!;
          if (c.height !== u[p + 1]) c.height = u[p + 1]!;
          // Frames are drawn at `scale` times the program's size (?res): input positions and
          // the remote control's are in the program's pixels (screen.ts gameSize).
          setGameSize(c, u[p]! / u[p + 2]!, u[p + 1]! / u[p + 2]!);
          p += 3;
          break;
        }
        case 60: // BlitFramebuffer(source x0, y0, x1, y1, destination x0, y0, x1, y1, mask, filter)
          gl.blitFramebuffer(i[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!, i[p + 4]!, i[p + 5]!, i[p + 6]!, i[p + 7]!, u[p + 8]!, u[p + 9]!);
          p += 10;
          break;
        // ---- The OpenGL 4.6 core-profile front (opengl32_core, remote.rs ops from 100).
        case 100: // CoreProfile: the journal models the GL 1.x renderer's objects only.
          // Float color attachments, which opengl32_core reports as renderable.
          gl.getExtension("EXT_color_buffer_float");
          // DXT textures as they are, if the page's probe found S3TC (host.ts: the program then
          // uploads them as blocks; enabling it here makes the formats valid on this context).
          if (gl.getExtension("WEBGL_compressed_texture_s3tc")) this.log("WebGL: S3TC enabled on the game's context");
          if (this.journal) {
            this.log("WebGL: a core-profile (OpenGL 4.6) program: no journal (a lost context: the program rebuilds, or the page reloads)");
            this.journal = undefined;
          }
          break;
        case 101: // DeleteBuffer(buffer)
          gl.deleteBuffer(o[u[p]!]);
          o[u[p]!] = null;
          p += 1;
          break;
        case 102: // BufferDataSize(target, size, usage)
          gl.bufferData(u[p]!, i[p + 1]!, u[p + 2]!);
          p += 3;
          break;
        case 103: // BufferSubData(target, offset, data)
          if (u[p + 2] !== 0xffffffff) gl.bufferSubData(u[p]!, i[p + 1]!, u8, (p + 3) * 4, u[p + 2]!);
          p += 2 + words(p + 2);
          break;
        case 104: // BindBufferBase(target, index, buffer)
          gl.bindBufferBase(u[p]!, u[p + 1]!, o[u[p + 2]!]);
          p += 3;
          break;
        case 105: // BindBufferRange(target, index, buffer, offset, size)
          gl.bindBufferRange(u[p]!, u[p + 1]!, o[u[p + 2]!], i[p + 3]!, i[p + 4]!);
          p += 5;
          break;
        case 106: // CopyBufferSubData(read target, write target, read offset, write offset, size)
          gl.copyBufferSubData(u[p]!, u[p + 1]!, i[p + 2]!, i[p + 3]!, i[p + 4]!);
          p += 5;
          break;
        case 107: // DeleteVertexArray(vao)
          gl.deleteVertexArray(o[u[p]!]);
          o[u[p]!] = null;
          p += 1;
          break;
        case 108: // DisableVertexAttribArray(index)
          gl.disableVertexAttribArray(u[p]!);
          p += 1;
          break;
        case 109: // VertexAttribIPointer(index, size, type, stride, offset)
          gl.vertexAttribIPointer(u[p]!, i[p + 1]!, u[p + 2]!, i[p + 3]!, i[p + 4]!);
          p += 5;
          break;
        case 110: // VertexAttribDivisor(index, divisor)
          gl.vertexAttribDivisor(u[p]!, u[p + 1]!);
          p += 2;
          break;
        case 111: // ActiveTexture(unit)
          gl.activeTexture(u[p]!);
          p += 1;
          break;
        case 112: // TexStorage2D(target, levels, internal format, width, height)
          gl.texStorage2D(u[p]!, i[p + 1]!, u[p + 2]!, i[p + 3]!, i[p + 4]!);
          p += 5;
          break;
        case 113: // TexParameterf(target, name, value)
          gl.texParameterf(u[p]!, u[p + 1]!, f[p + 2]!);
          p += 3;
          break;
        case 114: // GenerateMipmap(target)
          gl.generateMipmap(u[p]!);
          p += 1;
          break;
        case 115: // CreateSampler(h)
          o[u[p]!] = gl.createSampler();
          p += 1;
          break;
        case 116: // DeleteSampler(sampler)
          gl.deleteSampler(o[u[p]!]);
          o[u[p]!] = null;
          p += 1;
          break;
        case 117: // BindSampler(unit, sampler)
          gl.bindSampler(u[p]!, o[u[p + 1]!]);
          p += 2;
          break;
        case 118: // SamplerParameteri(sampler, name, value)
          gl.samplerParameteri(o[u[p]!], u[p + 1]!, i[p + 2]!);
          p += 3;
          break;
        case 119: // SamplerParameterf(sampler, name, value)
          gl.samplerParameterf(o[u[p]!], u[p + 1]!, f[p + 2]!);
          p += 3;
          break;
        case 120: // DeleteFramebuffer(framebuffer)
          gl.deleteFramebuffer(o[u[p]!]);
          o[u[p]!] = null;
          p += 1;
          break;
        case 121: // FramebufferTexture2D(target, attachment, texture target, texture, level)
          gl.framebufferTexture2D(u[p]!, u[p + 1]!, u[p + 2]!, o[u[p + 3]!], i[p + 4]!);
          p += 5;
          break;
        case 122: // DeleteRenderbuffer(renderbuffer)
          gl.deleteRenderbuffer(o[u[p]!]);
          o[u[p]!] = null;
          p += 1;
          break;
        case 123: { // DrawBuffers(n, buffers...)
          const n = u[p]!;
          gl.drawBuffers(Array.from(u.subarray(p + 1, p + 1 + n)));
          p += 1 + n;
          break;
        }
        case 124: // ReadBuffer(source)
          gl.readBuffer(u[p]!);
          p += 1;
          break;
        case 125: { // ClearBuffer(kind, buffer, draw buffer, 4 words): fv, iv, uiv
          const [kind, buf, draw] = [u[p]!, u[p + 1]!, i[p + 2]!];
          if (kind === 0) gl.clearBufferfv(buf, draw, f, p + 3);
          else if (kind === 1) gl.clearBufferiv(buf, draw, i, p + 3);
          else gl.clearBufferuiv(buf, draw, u, p + 3);
          p += 7;
          break;
        }
        case 126: // ClearBufferfi(buffer, draw buffer, depth, stencil)
          gl.clearBufferfi(u[p]!, i[p + 1]!, f[p + 2]!, i[p + 3]!);
          p += 4;
          break;
        case 127: // DeleteShader(shader)
          gl.deleteShader(o[u[p]!]);
          p += 1;
          break;
        case 128: // DeleteProgram(program)
          gl.deleteProgram(o[u[p]!]);
          o[u[p]!] = null;
          p += 1;
          break;
        case 129: // DetachShader(program, shader)
          gl.detachShader(o[u[p]!], o[u[p + 1]!]);
          p += 2;
          break;
        case 130: { // Uniform(kind, location, transpose, n, words): kinds as opengl32_core numbers them
          const [kind, loc, tr, n] = [u[p]!, o[u[p + 1]!], u[p + 2] !== 0, u[p + 3]!];
          const at = p + 4;
          switch (kind) {
            case 0: gl.uniform1fv(loc, f, at, n); break;
            case 1: gl.uniform2fv(loc, f, at, n); break;
            case 2: gl.uniform3fv(loc, f, at, n); break;
            case 3: gl.uniform4fv(loc, f, at, n); break;
            case 4: gl.uniform1iv(loc, i, at, n); break;
            case 5: gl.uniform2iv(loc, i, at, n); break;
            case 6: gl.uniform3iv(loc, i, at, n); break;
            case 7: gl.uniform4iv(loc, i, at, n); break;
            case 8: gl.uniform1uiv(loc, u, at, n); break;
            case 9: gl.uniform2uiv(loc, u, at, n); break;
            case 10: gl.uniform3uiv(loc, u, at, n); break;
            case 11: gl.uniform4uiv(loc, u, at, n); break;
            case 12: gl.uniformMatrix2fv(loc, tr, f, at, n); break;
            case 13: gl.uniformMatrix3fv(loc, tr, f, at, n); break;
            default: gl.uniformMatrix4fv(loc, tr, f, at, n); break;
          }
          p += 4 + n;
          break;
        }
        case 131: { // UniformBlockBinding(program, binding, block name)
          const prog = o[u[p]!];
          const index = gl.getUniformBlockIndex(prog, this.text(p + 2));
          if (index !== gl.INVALID_INDEX) gl.uniformBlockBinding(prog, index, u[p + 1]!);
          p += 2 + words(p + 2);
          break;
        }
        case 132: // DrawElements(mode, count, type, offset)
          gl.drawElements(u[p]!, i[p + 1]!, u[p + 2]!, i[p + 3]!);
          p += 4;
          break;
        case 133: // DrawArraysInstanced(mode, first, count, instances)
          gl.drawArraysInstanced(u[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!);
          p += 4;
          break;
        case 134: // DrawElementsInstanced(mode, count, type, offset, instances)
          gl.drawElementsInstanced(u[p]!, i[p + 1]!, u[p + 2]!, i[p + 3]!, i[p + 4]!);
          p += 5;
          break;
        case 135: // BlendFuncSeparate(source rgb, destination rgb, source alpha, destination alpha)
          gl.blendFuncSeparate(u[p]!, u[p + 1]!, u[p + 2]!, u[p + 3]!);
          p += 4;
          break;
        case 136: // BlendEquationSeparate(rgb, alpha)
          gl.blendEquationSeparate(u[p]!, u[p + 1]!);
          p += 2;
          break;
        case 137: // BlendColor(r, g, b, a)
          gl.blendColor(f[p]!, f[p + 1]!, f[p + 2]!, f[p + 3]!);
          p += 4;
          break;
        case 138: // ColorMask(r, g, b, a)
          gl.colorMask(u[p] !== 0, u[p + 1] !== 0, u[p + 2] !== 0, u[p + 3] !== 0);
          p += 4;
          break;
        case 139: // FrontFace(mode)
          gl.frontFace(u[p]!);
          p += 1;
          break;
        case 140: // StencilFuncSeparate(face, func, reference, mask)
          gl.stencilFuncSeparate(u[p]!, u[p + 1]!, i[p + 2]!, u[p + 3]!);
          p += 4;
          break;
        case 141: // StencilOpSeparate(face, fail, depth fail, pass)
          gl.stencilOpSeparate(u[p]!, u[p + 1]!, u[p + 2]!, u[p + 3]!);
          p += 4;
          break;
        case 142: // StencilMaskSeparate(face, mask)
          gl.stencilMaskSeparate(u[p]!, u[p + 1]!);
          p += 2;
          break;
        case 143: // ClearStencil(s)
          gl.clearStencil(i[p]!);
          p += 1;
          break;
        case 144: // LineWidth(width)
          gl.lineWidth(f[p]!);
          p += 1;
          break;
        case 146: // TexStorage3D(target, levels, internal format, width, height, depth)
          gl.texStorage3D(u[p]!, i[p + 1]!, u[p + 2]!, i[p + 3]!, i[p + 4]!, i[p + 5]!);
          p += 6;
          break;
        case 147: { // TexSubImage3D(target, level, x, y, z, width, height, depth, format, type, pixels)
          if (u[p + 10] !== 0xffffffff) {
            gl.texSubImage3D(u[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!, i[p + 4]!, i[p + 5]!, i[p + 6]!, i[p + 7]!, u[p + 8]!, u[p + 9]!, ...this.pixels(u[p + 9]!, (p + 11) * 4));
          }
          p += 10 + words(p + 10);
          break;
        }
        case 148: // FramebufferTextureLayer(target, attachment, texture, level, layer)
          gl.framebufferTextureLayer(u[p]!, u[p + 1]!, o[u[p + 2]!], i[p + 3]!, i[p + 4]!);
          p += 5;
          break;
        case 149: { // CompressedTexSubImage2D(target, level, x, y, width, height, format, bytes)
          const t0 = this.texStats ? performance.now() : 0;
          gl.compressedTexSubImage2D(u[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!, i[p + 4]!, i[p + 5]!, u[p + 6]!, u8, (p + 8) * 4, u[p + 7]!);
          if (this.texStats) this.countTex(u[p + 7]!, t0, true);
          // ?glcheck: report compressed uploads the browser refuses (format, level, size, bytes).
          if (GL_CHECK) {
            const err = gl.getError();
            if (err && this.glCheckReports++ < 40) this.log(`WebGL: compressedTexSubImage2D error ${err.toString(16)}: format ${u[p + 6]!.toString(16)} level ${i[p + 1]} at ${i[p + 2]},${i[p + 3]} size ${i[p + 4]}x${i[p + 5]}, ${u[p + 7]} bytes`);
          }
          p += 7 + words(p + 7);
          break;
        }
        default:
          throw new Error(`WebGL: unknown command ${op} at word ${p - 1 - start} of ${len}`);
      }
      if (tc) {
        tc.ms += performance.now() - t0;
        tc = undefined;
      }
      if (journal && GlJournal.KEPT[op]) journal.note(u, at, p);
    }
    this.commands += commands;
    this.draws += draws;
    if (p !== end) throw new Error(`WebGL: commands overran their end by ${p - end} words`);
  }
}
