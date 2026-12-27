/** The display's gamma ramp (SetDeviceGammaRamp, Direct3D's and DirectDraw's SetGammaRamp;
 * win32/winapi/src/user32/gamma.rs), applied to the finished frame as a display does at scan-out: each
 * channel's 8-bit level is looked up in a table as the frame goes to the canvas. The frame itself
 * keeps its levels, so what the program reads back is what it drew.
 *
 * There is one table for the page, since there is one display. Whatever draws the canvas looks it
 * up: the 2D presenter (present.ts), the 2D canvas without WebGL (screen.ts draw2d), WebGL 2
 * (webgl.ts) and WebGPU (webgpu.ts). Without a ramp, or with one that changes no level, there is
 * no table and each draws as it did, with no further pass. */

/** 768 bytes: what each level of red, of green and of blue shows as. */
export type GammaTable = Uint8Array;

let table: GammaTable | undefined;
/** `table` as 48 uvec4s, four levels to a word, for the shaders. */
let words: Uint32Array | undefined;

/** The ramp's table, or undefined when levels show as they are. */
export function gammaTable(): GammaTable | undefined {
  return table;
}

/** The table as the shaders take it. */
export function gammaWords(): Uint32Array | undefined {
  return words;
}

export function setGammaTable(t: GammaTable | undefined): void {
  // (A copy at a word boundary: the message's array may start anywhere.)
  words = t?.length === 768 ? new Uint32Array(t.slice().buffer) : undefined;
  table = words && new Uint8Array(words.buffer);
}

/** GLSL (ES 3.00): `shown(c)`, the color `c` (0 to 1) as the display shows it. */
export const GAMMA_GLSL = `
uniform highp uvec4 Ramp[48];
float level(float c, int channel) {
  int i = channel * 256 + int(c * 255.0 + 0.5);
  uint word = Ramp[i >> 4][(i >> 2) & 3];
  return float((word >> uint((i & 3) * 8)) & 255u) / 255.0;
}
vec3 shown(vec3 c) {
  c = clamp(c, 0.0, 1.0);
  return vec3(level(c.r, 0), level(c.g, 1), level(c.b, 2));
}
`;

/** WGSL: the same, of a uniform `ramp`. */
export const GAMMA_WGSL = `
fn level(c: f32, channel: u32) -> f32 {
  let i = channel * 256u + u32(c * 255.0 + 0.5);
  let word = ramp[i >> 4u][(i >> 2u) & 3u];
  return f32((word >> ((i & 3u) * 8u)) & 255u) / 255.0;
}
fn shown(c: vec3f) -> vec3f {
  let k = clamp(c, vec3f(0.0), vec3f(1.0));
  return vec3f(level(k.r, 0u), level(k.g, 1u), level(k.b, 2u));
}
`;

/** `rgba`'s levels as the display shows them, in place. */
export function applyGamma(rgba: Uint8Array | Uint8ClampedArray, t: GammaTable): void {
  for (let i = 0; i + 3 < rgba.length; i += 4) {
    rgba[i] = t[rgba[i]!]!;
    rgba[i + 1] = t[256 + rgba[i + 1]!]!;
    rgba[i + 2] = t[512 + rgba[i + 2]!]!;
  }
}

/** A frame's pixels as the display shows them: themselves without a ramp. (They are changed in
 * place: the caller's own copy.) */
export function shownPixels<F extends { rgba: Uint8Array | Uint8ClampedArray }>(frame: F | undefined): F | undefined {
  if (table && frame) applyGamma(frame.rgba, table);
  return frame;
}

/** The 2D canvas `src` as the display shows it: itself without a ramp, else a copy in `scratch`. */
export function shownCanvas(src: HTMLCanvasElement, scratch: HTMLCanvasElement): HTMLCanvasElement {
  if (!table) return src;
  const [w, h] = [src.width, src.height];
  if (scratch.width !== w || scratch.height !== h) [scratch.width, scratch.height] = [w, h];
  const frame = src.getContext("2d")!.getImageData(0, 0, w, h);
  applyGamma(frame.data, table);
  scratch.getContext("2d")!.putImageData(frame, 0, 0);
  return scratch;
}

/** Shows a WebGL program's finished framebuffer on the canvas through the ramp. The program's
 * state is as it was afterwards: its worker sets only what changes. (The caller turns the
 * scissor test off, and binds the framebuffers again.) */
export class GammaBlit {
  private program: WebGLProgram;
  private ramp: WebGLUniformLocation | null;
  private vao: WebGLVertexArrayObject;
  /** The frame as a texture: the program's may be a renderbuffer. */
  private fb: WebGLFramebuffer;
  private tex: WebGLTexture | null = null;
  private size = [0, 0];

  constructor(private gl: WebGL2RenderingContext, log: (text: string) => void) {
    const shader = (kind: number, text: string) => {
      const s = gl.createShader(kind)!;
      gl.shaderSource(s, text);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS) && !gl.isContextLost()) log(`WebGL: the gamma shader doesn't compile: ${gl.getShaderInfoLog(s)}`);
      return s;
    };
    this.program = gl.createProgram()!;
    gl.attachShader(this.program, shader(gl.VERTEX_SHADER, `#version 300 es
void main() { gl_Position = vec4(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0, 0.0, 1.0); }`));
    gl.attachShader(this.program, shader(gl.FRAGMENT_SHADER, `#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D Frame;
out vec4 FragColor;
${GAMMA_GLSL}
void main() { FragColor = vec4(shown(texelFetch(Frame, ivec2(gl_FragCoord.xy), 0).rgb), 1.0); }`));
    gl.linkProgram(this.program);
    this.ramp = gl.getUniformLocation(this.program, "Ramp"); // (Frame is unit 0, a sampler's default)
    this.vao = gl.createVertexArray()!;
    this.fb = gl.createFramebuffer()!;
  }

  /** Framebuffer `src`'s `w` x `h` pixels onto the canvas, through `ramp` (gammaWords). */
  show(src: WebGLFramebuffer | null, w: number, h: number, ramp: Uint32Array): void {
    const gl = this.gl;
    const program = gl.getParameter(gl.CURRENT_PROGRAM);
    const vao = gl.getParameter(gl.VERTEX_ARRAY_BINDING);
    const unit = gl.getParameter(gl.ACTIVE_TEXTURE);
    gl.activeTexture(gl.TEXTURE0);
    const tex = gl.getParameter(gl.TEXTURE_BINDING_2D);
    const sampler = gl.getParameter(gl.SAMPLER_BINDING);
    const viewport = gl.getParameter(gl.VIEWPORT);
    const mask = gl.getParameter(gl.COLOR_WRITEMASK);
    // Null once the context is lost, which may happen at any call (WebGL's "context lost flag").
    if (!viewport || !mask) return;
    const on = [gl.BLEND, gl.DEPTH_TEST, gl.STENCIL_TEST, gl.CULL_FACE, gl.RASTERIZER_DISCARD, gl.SAMPLE_ALPHA_TO_COVERAGE, gl.SAMPLE_COVERAGE].filter((c) => gl.isEnabled(c));

    if (!this.tex || this.size[0] !== w || this.size[1] !== h) {
      if (this.tex) gl.deleteTexture(this.tex);
      this.tex = gl.createTexture();
      this.size = [w, h];
      gl.bindTexture(gl.TEXTURE_2D, this.tex);
      gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, w, h);
      gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, this.fb);
      gl.framebufferTexture2D(gl.DRAW_FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, this.tex, 0);
    }
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, src);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, this.fb);
    gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);

    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
    for (const c of on) gl.disable(c);
    gl.colorMask(true, true, true, true);
    gl.viewport(0, 0, w, h);
    gl.useProgram(this.program);
    gl.uniform4uiv(this.ramp, ramp);
    gl.bindVertexArray(this.vao);
    gl.bindTexture(gl.TEXTURE_2D, this.tex);
    gl.bindSampler(0, null);
    gl.drawArrays(gl.TRIANGLES, 0, 3);

    gl.bindSampler(0, sampler);
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.activeTexture(unit);
    gl.bindVertexArray(vao);
    gl.useProgram(program);
    gl.viewport(viewport[0], viewport[1], viewport[2], viewport[3]);
    gl.colorMask(mask[0], mask[1], mask[2], mask[3]);
    for (const c of on) gl.enable(c);
  }
}
