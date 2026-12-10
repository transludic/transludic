/** What it takes to make the program's WebGL objects and state again after the context is lost
 * (webgl.ts). The program in the worker (opengl32's render.rs) makes its objects once, uploads
 * each texture once and sets only what changes, so a new context must be given everything it set
 * up: its shaders and program, uniform values, vertex layout, framebuffer, textures with their
 * texels, and the last of each state setting.
 *
 * Kept as commands (webgl.ts words, opcode first), per object, the last of each kind: a texture's
 * parameters and each level's last whole image plus the parts updated since, a uniform's last
 * value. Each command keeps what it needs bound before it (the texture, the buffer). `replay`
 * puts them in an order that runs on a fresh context.
 *
 * The cost is a copy of every texture the program has (Deus Ex: see NOTES.md), held in the page;
 * past LIMIT bytes the journal gives up (overflow) and a lost context can't be restored. Vertex
 * data streamed for each draw isn't kept: the program sends it again before it draws. */

const ARRAY_BUFFER = 0x8892, STREAM_DRAW = 0x88e0;
const FRAMEBUFFER = 0x8d40, READ_FRAMEBUFFER = 0x8ca8, DRAW_FRAMEBUFFER = 0x8ca9, RENDERBUFFER = 0x8d41;
const NONE = 0xffffffff;

type Kind = "program" | "shader" | "vao" | "buffer" | "framebuffer" | "renderbuffer" | "texture";
/** The order objects are defined in on replay: what each uses comes first. */
const ORDER: Kind[] = ["shader", "program", "buffer", "texture", "renderbuffer", "framebuffer", "vao"];
const CREATES: Record<number, Kind> = { 1: "program", 2: "shader", 10: "vao", 12: "buffer", 17: "framebuffer", 19: "renderbuffer", 23: "texture" };

type Obj = { kind: Kind; create?: Uint32Array; defs: Map<string, Uint32Array>; subs?: [number, Uint32Array][] };

export class GlJournal {
  /** Bytes kept at most (?gljournal=MB to change it). */
  static LIMIT = Number(new URLSearchParams(location.search).get("gljournal") ?? 384) * 2 ** 20;
  /** The commands kept, by opcode (not draws, clears, reads, presents, canvas sizes, blits). */
  static KEPT: boolean[] = (() => {
    const k: boolean[] = [];
    for (let op = 1; op <= 45; op++) k[op] = op !== 33;
    return k;
  })();

  private objs = new Map<number, Obj>([[0, { kind: "vao", defs: new Map() }]]); // 0: the default VAO
  /** Settings (pixel store first on replay, then the rest), and bindings, by name. */
  private store = new Map<string, Uint32Array>();
  private state = new Map<string, Uint32Array>();
  private binds = new Map<string, Uint32Array>();
  /** What's bound now: the program, the VAO, buffers and textures by target, framebuffers. */
  private program = 0;
  private vao = 0;
  private buffers = new Map<number, number>();
  private textures = new Map<number, number>();
  private drawFb = 0;
  private readFb = 0;
  private rb = 0;
  private bytes = 0;
  /** Over LIMIT: given up. */
  private full = false;

  constructor(private onOverflow: () => void) {}

  private overflow() {
    if (this.full) return;
    this.full = true;
    this.objs.clear();
    this.onOverflow();
  }

  objects(): number {
    return this.objs.size - 1;
  }

  stats() {
    let textures = 0, texels = 0;
    for (const o of this.objs.values()) {
      if (o.kind !== "texture") continue;
      textures++;
      for (const d of o.defs.values()) texels += d.byteLength;
      for (const [, d] of o.subs ?? []) texels += d.byteLength;
    }
    return { objects: this.objects(), textures, textureMB: +(texels / 2 ** 20).toFixed(1), MB: +(this.bytes / 2 ** 20).toFixed(1) };
  }

  /** Keep `words[at..end]` under `key` in `map`, after the words `prefix` (a reused array when
   * the size matches: uniforms change every frame). */
  private put(map: Map<string, Uint32Array>, key: string, prefix: number[], words: Uint32Array, at: number, end: number) {
    const n = prefix.length + end - at;
    let kept = map.get(key);
    if (kept?.length !== n) {
      this.bytes += 4 * n - (kept?.byteLength ?? 0);
      kept = new Uint32Array(n);
      map.set(key, kept);
    }
    kept.set(prefix);
    kept.set(words.subarray(at, end), prefix.length);
    if (this.bytes > GlJournal.LIMIT) this.overflow();
  }

  private def(handle: number, key: string, prefix: number[], words: Uint32Array, at: number, end: number) {
    const o = this.objs.get(handle);
    // An object made before the journal (none) or deleted: nothing to keep.
    if (o) this.put(o.defs, key, prefix, words, at, end);
  }

  /** Command `words[at..end]` ran. */
  note(u: Uint32Array, at: number, end: number) {
    if (this.full) return;
    const op = u[at]!, a = at + 1;
    const kind = CREATES[op];
    if (kind) {
      this.objs.set(u[a]!, { kind, create: u.slice(at, end), defs: new Map() });
      return;
    }
    const tex = (target: number) => [25, target, this.textures.get(target) ?? 0];
    switch (op) {
      case 3: // ShaderSource
        return this.def(u[a]!, "source", [], u, at, end);
      case 4: // CompileShader
        return this.def(u[a]!, "compile", [], u, at, end);
      case 5: // AttachShader
        return this.def(u[a]!, `attach ${u[a + 1]}`, [], u, at, end);
      case 6: // BindAttribLocation
        return this.def(u[a]!, `attrib ${u[a + 1]}`, [], u, at, end);
      case 7: // LinkProgram
        return this.def(u[a]!, "link", [], u, at, end);
      case 8: // UseProgram
        this.program = u[a]!;
        return this.put(this.binds, "program", [], u, at, end);
      case 9: // GetUniformLocation(h, program, name): made with the program.
        return this.def(u[a + 1]!, `location ${u[a]}`, [], u, at, end);
      case 11: // BindVertexArray
        this.vao = u[a]!;
        return this.put(this.binds, "vao", [], u, at, end);
      case 13: // BindBuffer
        this.buffers.set(u[a]!, u[a + 1]!);
        return this.put(this.binds, `buffer ${u[a]}`, [], u, at, end);
      case 14: { // BufferData: streamed vertices come again before each draw.
        if (u[a + 1] === STREAM_DRAW) return;
        const b = this.buffers.get(u[a]!) ?? 0;
        return this.def(b, "data", [13, u[a]!, b], u, at, end);
      }
      case 15: // EnableVertexAttribArray
        return this.def(this.vao, `enable ${u[a]}`, [11, this.vao], u, at, end);
      case 16: // VertexAttribPointer: with the array buffer it reads.
        return this.def(this.vao, `pointer ${u[a]}`, [11, this.vao, 13, ARRAY_BUFFER, this.buffers.get(ARRAY_BUFFER) ?? 0], u, at, end);
      case 18: // BindFramebuffer
        if (u[a] !== READ_FRAMEBUFFER) this.drawFb = u[a + 1]!;
        if (u[a] !== DRAW_FRAMEBUFFER) this.readFb = u[a + 1]!;
        return;
      case 20: // BindRenderbuffer
        this.rb = u[a + 1]!;
        return;
      case 21: // RenderbufferStorage
        return this.def(this.rb, "storage", [20, RENDERBUFFER, this.rb], u, at, end);
      case 22: { // FramebufferRenderbuffer
        const fb = u[a] === READ_FRAMEBUFFER ? this.readFb : this.drawFb;
        return this.def(fb, `attach ${u[a + 1]}`, [18, u[a]!, fb], u, at, end);
      }
      case 24: { // DeleteTexture
        const o = this.objs.get(u[a]!);
        if (!o) return;
        for (const d of o.defs.values()) this.bytes -= d.byteLength;
        for (const [, d] of o.subs ?? []) this.bytes -= d.byteLength;
        this.objs.delete(u[a]!);
        return;
      }
      case 25: // BindTexture
        this.textures.set(u[a]!, u[a + 1]!);
        return this.put(this.binds, `texture ${u[a]}`, [], u, at, end);
      case 26: // TexParameteri
        return this.def(this.textures.get(u[a]!) ?? 0, `parameter ${u[a + 1]}`, tex(u[a]!), u, at, end);
      case 27: // PixelStorei
        return this.put(this.store, `${u[a]}`, [], u, at, end);
      case 28: { // TexImage2D: a level's whole image, which replaces what was put in it before.
        const o = this.objs.get(this.textures.get(u[a]!) ?? 0);
        if (!o) return;
        const level = u[a + 1]!;
        if (o.subs) o.subs = o.subs.filter(([l, d]) => l !== level || ((this.bytes -= d.byteLength), false));
        return this.put(o.defs, `image ${level}`, tex(u[a]!), u, at, end);
      }
      case 29: { // TexSubImage2D: part of a level, kept after its image.
        const o = this.objs.get(this.textures.get(u[a]!) ?? 0);
        if (!o || u[a + 8] === NONE) return;
        const level = u[a + 1]!;
        // It replaces the parts of its level before it that it covers (a region streamed every
        // frame grew the journal until it overflowed, issue 971); one that covers the whole
        // level, all of them. (A part's x, y, width and height: words 6-9, after the bind.)
        const [x, y, w, h] = [u[a + 2]!, u[a + 3]!, u[a + 4]!, u[a + 5]!];
        const inside = (d: Uint32Array) => d[6]! >= x && d[7]! >= y && d[6]! + d[8]! <= x + w && d[7]! + d[9]! <= y + h;
        if (o.subs) o.subs = o.subs.filter(([l, d]) => l !== level || !inside(d) || ((this.bytes -= d.byteLength), false));
        const words = new Uint32Array(3 + end - at);
        words.set(tex(u[a]!));
        words.set(u.subarray(at, end), 3);
        (o.subs ??= []).push([level, words]);
        this.bytes += words.byteLength;
        if (this.bytes > GlJournal.LIMIT) this.overflow();
        return;
      }
      case 30: // UniformMatrix4fv
      case 31: // Uniform1i
      case 32: // Uniform1f: the location's last value, in the program in use.
        return this.def(this.program, `uniform ${u[a]}`, [8, this.program], u, at, end);
      case 34: // Enable
      case 35: // Disable
        return this.put(this.state, `cap ${u[a]}`, [], u, at, end);
      default: // the other settings (BlendFunc...ClearDepth): the last of each
        return this.put(this.state, `op ${op}`, [], u, at, end);
    }
  }

  /** Commands that make everything again on a fresh context, as it is now. */
  replay(): Uint32Array {
    const parts: ArrayLike<number>[] = [...this.store.values()];
    for (const o of this.objs.values()) if (o.create) parts.push(o.create);
    for (const kind of ORDER) {
      for (const o of this.objs.values()) {
        if (o.kind !== kind) continue;
        parts.push(...o.defs.values());
        for (const [, d] of o.subs ?? []) parts.push(d);
      }
    }
    parts.push(...this.state.values(), ...this.binds.values());
    parts.push([20, RENDERBUFFER, this.rb], [18, FRAMEBUFFER, this.drawFb]);
    if (this.readFb !== this.drawFb) parts.push([18, READ_FRAMEBUFFER, this.readFb]);
    // The program, VAO and texture last bound are in binds; the VAO after the buffers' binds is
    // fine: ARRAY_BUFFER's binding isn't the VAO's.
    const out = new Uint32Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) {
      out.set(p, at);
      at += p.length;
    }
    return out;
  }
}
