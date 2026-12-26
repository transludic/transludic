/** A program's 2D frames (DirectDraw surfaces, GDI windows) shown with WebGL2: each surface is a
 * texture, and the window's canvas (screen.ts: the device's own pixels) shows the one presented
 * through a scaler, ?scale=:
 * - `sharp` (default), `pixel`, `smooth`: see screen.ts SCALE.
 * - `xbr`: Hyllian's xBR-lv2, at the largest whole multiple that fits, then sharp for the rest.
 * - `scalefx`: Sp00kyFox's ScaleFX (3x), then sharp.
 * - `mmpx`: McGuire and Gagiu's MMPX (2x; again while the doubled picture still fits), then sharp.
 * - `crt`: Lottes' CRT scanlines and shadow mask, at the output's size.
 * - `fsr`: AMD's FSR 1 (EASU upsampling, then RCAS sharpening), at the output's size.
 * The shaders and their licences are in scalers.ts.
 *
 * 8-bit surfaces come as palette indices plus their palette (a quarter of the bytes of RGBA), and
 * a pass looks the colors up into the surface's RGBA texture, which every scaler starts from.
 * Without WebGL2 the page draws with a 2D canvas instead (screen.ts draw2d). */
import { SCALE, fit, setGameSize } from "./screen.js";
import * as shaders from "./scalers.js";
import { verifyWebGL, watchRestore } from "./gpuloss.js";
import { GAMMA_GLSL, gammaWords } from "./gamma.js";

/** A texture and its size; a pass's output also has its framebuffer. */
type Image = { tex: WebGLTexture; w: number; h: number };
type Target = Image & { fb: WebGLFramebuffer };

/** A surface: its colors (RGBA, the scalers' input), and for 8-bit ones the indices and palette. */
type Surface = { w: number; h: number; rgba: Target; index?: Image; palette?: Image; last?: { pixels: Uint8Array; palette?: Uint8Array } };

/** A pass's input: an image, how it's sampled, and the sampler's name in the shader (Source if
 * none). */
type Input = [Image, WebGLSampler, string?];

const VERTEX = `#version 300 es
// One triangle covering the viewport; vTex runs from 0 to 1 across it with v = 0 at the image's
// top row, which on the canvas (flipY) is at the top but in a texture is row 0, at the bottom.
uniform float flipY;
out vec2 vTex;
void main() {
  vec2 p = vec2(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0);
  vTex = p * 0.5 + 0.5;
  if (flipY > 0.5) vTex.y = 1.0 - vTex.y;
  gl_Position = vec4(p, 0.0, 1.0);
}`;

/** The scaled frame (Source, the output's size) through the display's gamma ramp (gamma.ts). */
const GAMMA = `${GAMMA_GLSL}
void main() { FragColor = vec4(shown(texture(Source, vTex).rgb), 1.0); }`;

/** Keep a copy of a surface's last pixels (and palette): uploaded at the next draw, and again after
 * a lost context (the program's buffer may be reused by then). Into the same arrays each frame. */
function keep(s: Surface, pixels: Uint8Array, palette?: Uint8Array) {
  const last = s.last?.pixels.length === pixels.length && !!s.last.palette === !!palette ? s.last : (s.last = { pixels: new Uint8Array(pixels.length), ...(palette ? { palette: new Uint8Array(palette.length) } : {}) });
  last.pixels.set(pixels);
  if (palette) last.palette!.set(palette);
}

export const SCALERS = ["sharp", "pixel", "smooth", "xbr", "scalefx", "mmpx", "crt", "fsr"];

/** A call for a surface the page doesn't have (deusex-web issue 1792 review): the program's
 * threads each have a worker, so one thread's free_surface can arrive before another's last
 * pixels or show for it. Ignored, logged once. */
let unknownLogged = false;
export function unknownSurface(what: string, id: number): void {
  if (unknownLogged) return;
  unknownLogged = true;
  console.warn(`present: ${what} for surface ${id}, already released (ignored; logged once)`);
}

export class Presenter {
  /** The scaler (?scale=; see the header). */
  scaler: string;
  /** Programs by fragment shader. */
  private programs = new Map<string, { program: WebGLProgram; uniforms: Map<string, WebGLUniformLocation | null> }>();
  private surfaces = new Map<number, Surface>();
  private nextId = 1;
  private shown: Surface | undefined;
  /** Textures drawn into, by name: surfaces' colors and passes' outputs. */
  private targets = new Map<string, Target>();
  private nearest!: WebGLSampler;
  private linear!: WebGLSampler;
  /** Whether float textures can be drawn into (ScaleFX keeps distances in its first passes). */
  private floatTargets: boolean;
  /** Surfaces whose last pixels (kept) aren't uploaded yet, and whether a draw is queued: frames
   * are uploaded and drawn at the display's next refresh, once, however many came meanwhile (a
   * program presenting faster than the display, or a phone in Low Power Mode at 30 Hz). */
  private stale = new Set<Surface>();
  private queued = false;

  /** A presenter on `canvas`, or undefined without WebGL2 that draws (gpuloss.ts verifyWebGL, on a
   * canvas of its own: the window's stays free for the 2D fallback). Chrome blocks 3D for a site
   * after its GPU process crashed twice: then the 2D canvas draws instead of nothing. */
  static create(canvas: HTMLCanvasElement, log: (text: string) => void, verify = verifyWebGL): Presenter | undefined {
    const v = verify();
    if (!v.ok) {
      console.warn(`present: WebGL 2 doesn't draw (${v.why}): the 2D canvas instead`);
      return undefined;
    }
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, stencil: false });
    return gl ? new Presenter(gl, canvas, log) : undefined;
  }

  private constructor(readonly gl: WebGL2RenderingContext, readonly canvas: HTMLCanvasElement, private log: (text: string) => void) {
    this.scaler = SCALERS.includes(SCALE) ? SCALE : "sharp";
    if (this.scaler !== SCALE) log(`scale: no scaler ${SCALE}, using sharp`);
    this.floatTargets = !!gl.getExtension("EXT_color_buffer_float");
    if (!this.floatTargets && this.scaler === "scalefx") log("WebGL: no float render targets: ScaleFX keeps its distances in 8 bits");
    // Which path draws (the 2D canvas fallback says nothing), for a device's console.
    console.info(`present: WebGL2, scale=${this.scaler}, float targets ${this.floatTargets ? "yes" : "no"}`);
    this.init();
    // A lost context (the GPU reset, or the browser reclaiming memory while the page was in the
    // background) comes back if the page asks (preventDefault): then everything here is made again,
    // and the next frame the program draws fills the surfaces.
    canvas.addEventListener("webglcontextlost", (e) => {
      e.preventDefault();
      log("WebGL: context lost");
      console.warn("present: WebGL context lost");
    });
    canvas.addEventListener("webglcontextrestored", () => {
      this.restore();
      log("WebGL: context restored");
    });
    // Not back (3D blocked for the site): the page reloads, and draws on the 2D canvas then.
    watchRestore(canvas, "WebGL context");
  }

  /** The samplers and state every pass uses. */
  private init() {
    const gl = this.gl;
    this.floatTargets = !!gl.getExtension("EXT_color_buffer_float");
    const sampler = (filter: number) => {
      const s = gl.createSampler()!;
      gl.samplerParameteri(s, gl.TEXTURE_MIN_FILTER, filter);
      gl.samplerParameteri(s, gl.TEXTURE_MAG_FILTER, filter);
      gl.samplerParameteri(s, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.samplerParameteri(s, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      return s;
    };
    this.nearest = sampler(gl.NEAREST);
    this.linear = sampler(gl.LINEAR);
    gl.bindVertexArray(gl.createVertexArray()); // the triangle has no attributes
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  }

  /** After a lost context: all objects are gone. Make the surfaces' textures again, with their
   * last pixels (a game showing a still screen draws no new frame), and show the last surface. */
  private restore() {
    this.programs.clear();
    this.targets.clear();
    this.init();
    for (const [id, s] of this.surfaces) {
      s.rgba = this.target(`surface${id}`, s.w, s.h);
      delete s.index;
      delete s.palette;
      if (s.last) this.stale.add(s);
    }
    // The released surface still shown too: else the screen is black until another is shown.
    if (this.retired) {
      const [id, s] = this.retired;
      s.rgba = this.target(`surface${id}`, s.w, s.h);
      delete s.index;
      delete s.palette;
      if (s.last) this.stale.add(s);
    }
    this.redraw();
  }

  /** A surface `w` x `h`, numbered `id` if given (host.ts Surfaces: one count for the presenter's
   * surfaces and the 2D ones), else the next of the presenter's own. */
  createSurface(w: number, h: number, id = this.nextId): number {
    this.nextId = Math.max(this.nextId, id + 1);
    this.surfaces.set(id, { w, h, rgba: this.target(`surface${id}`, w, h) });
    return id;
  }

  /** The program released surface `id` (deusex-web issue 1792): its textures and framebuffer go.
   * The surface shown keeps them until another is shown (redraw draws it again on a resize). */
  freeSurface(id: number) {
    const s = this.surfaces.get(id);
    if (!s) return;
    this.surfaces.delete(id);
    if (this.shown === s) {
      if (this.retired) this.release(...this.retired);
      this.retired = [id, s];
    } else this.release(id, s);
  }

  /** A released surface still shown, freed when another is shown. */
  private retired: [number, Surface] | undefined;

  private release(id: number, s: Surface) {
    const gl = this.gl;
    this.stale.delete(s);
    if (this.targets.get(`surface${id}`) === s.rgba) this.targets.delete(`surface${id}`);
    gl.deleteFramebuffer(s.rgba.fb);
    for (const t of [s.rgba, s.index, s.palette]) if (t) gl.deleteTexture(t.tex);
  }

  /** RGBA pixels (a view of wasm memory, read now; uploaded at the next draw). */
  setRgba(id: number, pixels: Uint8Array) {
    const s = this.surfaces.get(id);
    if (!s) return unknownSurface("pixels", id);
    keep(s, pixels);
    this.stale.add(s);
  }

  /** 8-bit pixels and their palette (256 entries of R, G, B and a flags byte; views of wasm
   * memory, read now): the colors are looked up at the next draw, into the surface's RGBA
   * texture. */
  setIndexed(id: number, pixels: Uint8Array, palette: Uint8Array) {
    const s = this.surfaces.get(id);
    if (!s) return unknownSurface("pixels", id);
    keep(s, pixels, palette);
    this.stale.add(s);
  }

  /** Upload the surfaces' kept pixels that changed since their last upload. */
  private flush() {
    const gl = this.gl;
    for (const s of this.stale) {
      const last = s.last!;
      if (last.palette) {
        s.index ??= this.texture(s.w, s.h, gl.R8UI);
        s.palette ??= this.texture(256, 1, gl.RGBA8);
        gl.bindTexture(gl.TEXTURE_2D, s.index.tex);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, s.w, s.h, gl.RED_INTEGER, gl.UNSIGNED_BYTE, last.pixels);
        gl.bindTexture(gl.TEXTURE_2D, s.palette.tex);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, 256, 1, gl.RGBA, gl.UNSIGNED_BYTE, last.palette);
        this.pass(shaders.RESOLVE, [[s.palette, this.nearest], [s.index, this.nearest, "Index"]], s.rgba);
      } else {
        gl.bindTexture(gl.TEXTURE_2D, s.rgba.tex);
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, s.w, s.h, gl.RGBA, gl.UNSIGNED_BYTE, last.pixels);
      }
    }
    this.stale.clear();
  }

  /** Draws (frames shown on the canvas), for test harnesses. */
  draws = 0;

  /** Show surface `id` (and keep showing it when the canvas changes size, see redraw), at the
   * display's next refresh. */
  show(id: number) {
    const shown = this.surfaces.get(id);
    if (!shown) return unknownSurface("show", id);
    this.shown = shown;
    if (this.retired && this.retired[1] !== this.shown) {
      this.release(...this.retired);
      this.retired = undefined;
    }
    this.queueRedraw();
  }

  /** Draw the shown surface again at the display's next refresh (also when only the gamma ramp
   * changed: a program fading its picture presents nothing meanwhile). */
  queueRedraw() {
    if (this.queued) return;
    this.queued = true;
    requestAnimationFrame(() => {
      this.queued = false;
      this.redraw();
    });
  }

  /** Draw the shown surface to the canvas again, through the scaler. */
  redraw() {
    this.flush();
    const s = this.shown;
    if (!s) return;
    this.draws++;
    const { gl, canvas } = this;
    // Input maps to this frame's pixels (a DirectDraw display mode may differ from the window).
    setGameSize(canvas, s.w, s.h);
    const [x, y, w, h] = fit(s.w, s.h, canvas.width, canvas.height);
    const whole = Math.max(1, Math.floor(Math.min(w / s.w, h / s.h)));
    const n = this.nearest;
    let src: Image = s.rgba;
    // The last pass, to the canvas, and how it samples: sharp bilinear unless the scaler says.
    let last = shaders.SHARP, filter = this.linear;
    switch (this.scaler) {
      case "pixel":
        [last, filter] = [shaders.COPY, n];
        break;
      case "smooth":
        last = shaders.COPY;
        break;
      case "xbr": {
        const k = Math.max(2, whole);
        src = this.pass(shaders.XBR, [[src, n]], this.target("xbr", k * s.w, k * s.h), { Scale: k });
        break;
      }
      case "scalefx": {
        // Passes 0 and 1 keep color distances and corner strengths, which want float targets.
        const kind = this.floatTargets ? gl.RGBA16F : gl.RGBA8;
        const m0 = this.pass(shaders.SFX0, [[src, n]], this.target("sfx0", s.w, s.h, kind));
        const m1 = this.pass(shaders.SFX1, [[m0, n]], this.target("sfx1", s.w, s.h, kind));
        const m2 = this.pass(shaders.SFX2, [[m1, n], [m0, n, "Metric"]], this.target("sfx2", s.w, s.h));
        const m3 = this.pass(shaders.SFX3, [[m2, n]], this.target("sfx3", s.w, s.h));
        src = this.pass(shaders.SFX4, [[m3, n], [s.rgba, n, "Original"]], this.target("sfx4", 3 * s.w, 3 * s.h));
        break;
      }
      case "mmpx":
        // Doubled, and doubled again while that still fits.
        for (let k = 2; k === 2 || k <= whole; k *= 2) {
          src = this.pass(shaders.MMPX, [[src, n]], this.target(`mmpx${k}`, k * s.w, k * s.h));
        }
        break;
      case "crt":
        [last, filter] = [shaders.CRT, n];
        break;
      case "fsr":
        src = this.pass(shaders.EASU, [[src, this.linear]], this.target("easu", w, h));
        [last, filter] = [shaders.RCAS, n];
        break;
    }
    // A gamma ramp acts on the picture as it is shown, after the scaler: one pass more.
    const ramp = gammaWords();
    if (ramp) {
      src = this.pass(last, [[src, filter]], this.target("gamma", w, h));
      [last, filter] = [GAMMA, n];
    }
    // To the canvas: black bars, and the frame in its place (the canvas's rows run bottom up).
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.clearColor(0, 0, 0, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.viewport(x, canvas.height - y - h, w, h);
    this.draw(last, [[src, filter]], w, h, true, {}, ramp);
  }

  /** The shown surface's RGBA pixels, top row first (for comparing scalers). */
  readShown(): { w: number; h: number; rgba: Uint8Array } | undefined {
    this.flush();
    const s = this.shown;
    if (!s) return undefined;
    const gl = this.gl, rgba = new Uint8Array(s.w * s.h * 4);
    gl.bindFramebuffer(gl.FRAMEBUFFER, s.rgba.fb);
    gl.readPixels(0, 0, s.w, s.h, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
    return { w: s.w, h: s.h, rgba };
  }

  private texture(w: number, h: number, format: number): Image {
    const gl = this.gl, tex = gl.createTexture()!;
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texStorage2D(gl.TEXTURE_2D, 1, format, w, h);
    return { tex, w, h };
  }

  /** A texture to draw into, w×h, by name: made again when the size changes. */
  private target(name: string, w: number, h: number, format: number = this.gl.RGBA8): Target {
    const gl = this.gl;
    let t = this.targets.get(name);
    if (!t || t.w !== w || t.h !== h) {
      if (t) {
        gl.deleteTexture(t.tex);
        gl.deleteFramebuffer(t.fb);
      }
      const fb = gl.createFramebuffer()!;
      t = { ...this.texture(w, h, format), fb };
      gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, t.tex, 0);
      this.targets.set(name, t);
    }
    return t;
  }

  /** Run shader `frag` on `inputs` into `out`, which it returns. */
  private pass(frag: string, inputs: Input[], out: Target, floats: Record<string, number> = {}): Target {
    const gl = this.gl;
    gl.bindFramebuffer(gl.FRAMEBUFFER, out.fb);
    gl.viewport(0, 0, out.w, out.h);
    this.draw(frag, inputs, out.w, out.h, false, floats);
    return out;
  }

  /** Draw the triangle with shader `frag`: its inputs bound to units in order (the first is
   * Source, whose size is SourceSize), OutputSize w×h, and `floats` as uniforms (and the gamma
   * `ramp`, for GAMMA). */
  private draw(frag: string, inputs: Input[], w: number, h: number, flipY: boolean, floats: Record<string, number>, ramp?: Uint32Array) {
    const gl = this.gl;
    const p = this.program(frag);
    gl.useProgram(p.program);
    const u = (name: string) => {
      if (!p.uniforms.has(name)) p.uniforms.set(name, gl.getUniformLocation(p.program, name));
      return p.uniforms.get(name)!;
    };
    inputs.forEach(([image, sampler, name], unit) => {
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(gl.TEXTURE_2D, image.tex);
      gl.bindSampler(unit, sampler);
      gl.uniform1i(u(name ?? "Source"), unit);
    });
    gl.uniform2f(u("SourceSize"), inputs[0]![0].w, inputs[0]![0].h);
    gl.uniform2f(u("OutputSize"), w, h);
    gl.uniform1f(u("flipY"), flipY ? 1 : 0);
    for (const [name, v] of Object.entries(floats)) gl.uniform1f(u(name), v);
    if (ramp) gl.uniform4uiv(u("Ramp"), ramp);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  private program(frag: string) {
    let p = this.programs.get(frag);
    if (p) return p;
    const gl = this.gl;
    const compile = (kind: number, source: string) => {
      const sh = gl.createShader(kind)!;
      gl.shaderSource(sh, source);
      gl.compileShader(sh);
      if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS) && !gl.isContextLost()) this.log(`WebGL: shader doesn't compile: ${gl.getShaderInfoLog(sh)}`);
      return sh;
    };
    const program = gl.createProgram()!;
    gl.attachShader(program, compile(gl.VERTEX_SHADER, VERTEX));
    gl.attachShader(program, compile(gl.FRAGMENT_SHADER, shaders.PRELUDE + frag));
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS) && !gl.isContextLost()) this.log(`WebGL: program doesn't link: ${gl.getProgramInfoLog(program)}`);
    p = { program, uniforms: new Map() };
    this.programs.set(frag, p);
    return p;
  }
}
