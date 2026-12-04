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

  constructor(private memory: WebAssembly.Memory, readonly canvas: HTMLCanvasElement, private log: (text: string) => void) {
    // Frames are drawn into a framebuffer of the worker's and copied here when done (Present), so
    // the canvas needs neither depth nor stencil.
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, stencil: false });
    if (!gl) throw new Error("no WebGL2");
    this.gl = gl;
    // A lost context (a GPU reset, the browser reclaiming memory) comes back if the page asks
    // (preventDefault), with no objects: the journal (gljournal.ts) makes them again as the
    // program left them. Meanwhile commands run on the lost context do nothing.
    canvas.addEventListener("webglcontextlost", (e) => {
      e.preventDefault();
      log(`WebGL: context lost${this.journal ? "" : " (it can't be restored: the page has no copy of the textures)"}`);
    });
    canvas.addEventListener("webglcontextrestored", () => {
      if (!this.journal) return log("WebGL: context restored, but the textures are gone: reload the page");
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

  /** The bytes at word `at` (their length, then them) as text. */
  private text(at: number): string {
    const start = (at + 1) * 4;
    // TextDecoder takes no views of shared memory: a copy.
    return this.decoder.decode(this.u8.slice(start, start + this.u32[at]!));
  }

  /** Run the `len` words of commands at `ptr`. */
  run(ptr: number, len: number) {
    const buffer = this.memory.buffer;
    if (this.u8.buffer !== buffer) {
      // Memory grew (or this is the first run, or the journal ran): views of all of it.
      this.views(buffer);
    }
    this.exec(this.u32, ptr >>> 2, len);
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
    while (p < end) {
      const at = p;
      const op = u[p++]!;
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
          else gl.texImage2D(t, l, internal, w, h, b, fmt, ty, u8, (p + 9) * 4);
          p += 8 + words(p + 8);
          break;
        }
        case 29: { // TexSubImage2D(target, level, x, y, width, height, format, type, pixels)
          if (u[p + 8] !== 0xffffffff) {
            gl.texSubImage2D(u[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!, i[p + 4]!, i[p + 5]!, u[p + 6]!, u[p + 7]!, u8, (p + 9) * 4);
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
          gl.clear(u[p]!);
          p += 1;
          break;
        case 47: { // ReadPixels(x, y, width, height, format, type, at, len): into wasm memory.
          const at = u[p + 6]!;
          gl.readPixels(i[p]!, i[p + 1]!, i[p + 2]!, i[p + 3]!, u[p + 4]!, u[p + 5]!, u8.subarray(at, at + u[p + 7]!));
          p += 8;
          break;
        }
        case 48: { // Present(framebuffer, width, height): show the finished frame drawn into it.
          const [fb, w, h] = [o[u[p]!], i[p + 1]!, i[p + 2]!];
          if (this.scissor) gl.disable(gl.SCISSOR_TEST);
          gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
          gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT, gl.NEAREST);
          gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, fb);
          if (this.scissor) gl.enable(gl.SCISSOR_TEST);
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
        default:
          throw new Error(`WebGL: unknown command ${op} at word ${p - 1 - start} of ${len}`);
      }
      if (journal && GlJournal.KEPT[op]) journal.note(u, at, p);
    }
    if (p !== end) throw new Error(`WebGL: commands overran their end by ${p - end} words`);
  }
}
