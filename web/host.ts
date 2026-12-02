// Note that the specific exe here doesn't matter, we just need the same types found in all of them.
import type * as exe from "./exe/basicdd/basicdd.js";
import type * as worker from "./worker.js";
import { openAudio } from "./audio.js";
import { KEYS } from "./keys.js";
import { fileHandle, programDir } from "./opfs.js";

class MessageQueue {
  private messages: Event[] = [];
  private waiter: ((value: Event) => void) | undefined;
  /** The worker's count of queued messages (an i32 in wasm memory), so it only asks when
   * there are some (see host/src/wasm.rs poll_message). */
  pending: { view: Int32Array; index: number } | undefined;

  poll(): Event | undefined {
    const e = this.messages.shift();
    if (e !== undefined && this.pending) Atomics.sub(this.pending.view, this.pending.index, 1);
    return e;
  }

  queued(): number {
    return this.messages.length;
  }

  wait(): Promise<Event> {
    const msg = this.poll();
    if (msg !== undefined) {
      return Promise.resolve(msg);
    }
    const { promise, resolve } = Promise.withResolvers<Event>();
    this.waiter = resolve;
    return promise;
  }

  private enqueue = (e: Event) => {
    e.preventDefault();
    if (this.waiter) {
      this.waiter(e);
      this.waiter = undefined;
    } else {
      this.messages.push(e);
      if (this.pending) Atomics.add(this.pending.view, this.pending.index, 1);
    }
  };
  private discard = (e: Event) => {
    e.preventDefault();
  };

  listen(dom: HTMLCanvasElement) {
    dom.onmousedown = (e) => {
      // A click captures the pointer, so the game gets unbounded motion for mouse-look.
      if (document.pointerLockElement !== dom) dom.requestPointerLock()?.catch?.(() => {});
      this.enqueue(e);
    };
    dom.onmouseup = this.enqueue;
    dom.onmousemove = this.enqueue;
    dom.oncontextmenu = this.discard;
  }

  /** Keys held, by KeyboardEvent.code, released if the page loses focus. */
  private held = new Set<string>();
  private lastEscape = 0;

  listenKeys() {
    const key = (e: KeyboardEvent) => {
      if (!(e.code in KEYS)) return;
      if (e.type === "keydown") this.held.add(e.code);
      else this.held.delete(e.code);
      if (e.code === "Escape") this.lastEscape = performance.now();
      this.enqueue(e);
    };
    window.addEventListener("keydown", key);
    window.addEventListener("keyup", key);
    window.addEventListener("blur", () => {
      for (const code of this.held) this.enqueue(new KeyboardEvent("keyup", { code }));
      this.held.clear();
    });
    // The browser takes Escape to release the pointer and doesn't pass it on; the game's
    // Escape (its menu) is what the player meant, so send one.
    document.addEventListener("pointerlockchange", () => {
      if (document.pointerLockElement || performance.now() - this.lastEscape < 200) return;
      for (const type of ["keydown", "keyup"]) this.enqueue(new KeyboardEvent(type, { code: "Escape" }));
    });
  }
}

/** MouseEvent.buttons (1 left, 2 right, 4 middle) as host::MouseButton (1 left, 2 middle, 4 right). */
function hostButtons(b: number): number {
  return (b & 1) | ((b & 4) >> 1) | ((b & 2) << 1);
}

class Host implements exe.WasmHost {
  consoleDom = document.createElement("pre");
  consoleOutputDecoder = new TextDecoder();
  consoleOutput = "";
  window_: HTMLCanvasElement | undefined;

  surfaces: Map<number, HTMLCanvasElement> = new Map();
  nextSurface = 1;
  messageQueue = new MessageQueue();
  constructor(public wasmMemory: WebAssembly.Memory) {
    this.consoleDom.id = "console";
    document.body.appendChild(this.consoleDom);
    this.messageQueue.listenKeys();
  }

  onMessage(e: MessageEvent<exe.Msg>) {
    const msg = e.data;
    const ret = (this as any)[msg.func](...msg.args);
    if (msg.retAddr) {
      if (ret instanceof Promise) {
        ret.then((ret) => this.finishSync(msg.retAddr, ret));
        return;
      }
      this.finishSync(msg.retAddr, ret);
    }
  }

  finishSync(retAddr: number, ret: number | number[]): void {
    const arr = Array.isArray(ret) ? ret : [ret];
    if (!Number.isFinite(arr[0]) || arr[0] == 0) {
      // For synchronization to work, we must put a non-zero value in the first slot.
      // If this hits we messed up the sync/non-sync ness of some API.
      throw new Error();
    }
    const ints = new Int32Array(this.wasmMemory.buffer, retAddr, arr.length);
    ints.set(arr);
    Atomics.notify(ints, 0, 1);
  }

  console_write(text: string): void {
    this.consoleOutput += text;
    // Long-running programs log a lot: keep the tail.
    if (this.consoleOutput.length > 65536) this.consoleOutput = this.consoleOutput.slice(-32768);
    this.consoleDom.innerText = this.consoleOutput;
  }

  create_surface(width: number, height: number): number {
    const surface = document.createElement("canvas");
    surface.width = width;
    surface.height = height;
    document.body.appendChild(surface);

    const id = this.nextSurface++;
    this.surfaces.set(id, surface);
    return id;
  }

  create_window(_title: string, width: number, height: number): number {
    this.window_ = document.createElement("canvas");
    this.window_.className = "window";
    this.window_.width = width;
    this.window_.height = height;
    document.body.appendChild(this.window_);
    this.messageQueue.listen(this.window_);
    return 1;
  }

  resize_window(_id: number, width: number, height: number): void {
    this.window_!.width = width;
    this.window_!.height = height;
  }

  render(_window_id: number, surface_id: number) {
    const surface = this.surfaces.get(surface_id)!;
    this.window_!.getContext("2d")!.drawImage(surface, 0, 0);
  }

  set_pixels(id: number, ptr: number, len: number): number {
    // TODO: investigate using OffscreenCanvas here instead,
    // https://news.ycombinator.com/item?id=48297805
    const copy = new Uint8ClampedArray(
      this.wasmMemory.buffer,
      ptr,
      len,
    ).slice();
    const surface = this.surfaces.get(id)!;
    const imageData = new ImageData(copy, surface.width);
    surface.getContext("2d")!.putImageData(imageData, 0, 0);
    return 1;
  }

  private serializeMessage(event: Event): number[] {
    // see wasm.rs:parse_message
    const typeToCode: Record<string, number> = {
      mousedown: 2,
      mouseup: 3,
      mousemove: 4,
      keydown: 5,
      keyup: 6,
    };
    const code = typeToCode[event.type];
    if (code === undefined) throw new Error();
    switch (event.type) {
      case "mousedown":
      case "mouseup":
      case "mousemove": {
        const e = event as MouseEvent;
        const canvas = e.target as HTMLCanvasElement;
        if (document.pointerLockElement === canvas) {
          // No position under pointer lock: motion (7), or a button where the guest's
          // cursor is (-1, see host::AT_CURSOR).
          if (e.type === "mousemove") return [7, e.movementX, e.movementY, 0];
          return [code, -1, -1, (1 << e.button) | (hostButtons(e.buttons) << 16)];
        }
        // The canvas may be shown scaled.
        const x = Math.floor((e.offsetX * canvas.width) / canvas.clientWidth);
        const y = Math.floor((e.offsetY * canvas.height) / canvas.clientHeight);
        const button = e.type === "mousemove" ? 0 : 1 << e.button;
        return [code, x, y, button | (hostButtons(e.buttons) << 16)];
      }
      case "keydown":
      case "keyup": {
        const e = event as KeyboardEvent;
        const [scancode, vkey, extended] = KEYS[e.code]!;
        return [code, scancode, vkey, (extended ? 1 : 0) | (e.repeat ? 2 : 0)];
      }
      default:
        throw new Error();
    }
  }

  poll_message(pendingAddr?: number): number[] {
    if (pendingAddr !== undefined && !this.messageQueue.pending) {
      const view = new Int32Array(this.wasmMemory.buffer);
      const index = pendingAddr >> 2;
      Atomics.store(view, index, this.messageQueue.queued());
      this.messageQueue.pending = { view, index };
    }
    const event = this.messageQueue.poll();
    return event ? this.serializeMessage(event) : [-1];
  }

  async wait_message(): Promise<number[]> {
    const event = await this.messageQueue.wait();
    return this.serializeMessage(event);
  }

  audio_open(counters: number, data: number, size: number, rate: number, channels: number): void {
    const log = (text: string) => this.console_write(text + "\n");
    openAudio(this.wasmMemory, counters, data, size, rate, channels, log).catch((e) => log(`audio: ${e}`));
  }

  /** The program's files (see worker.ts): its OPFS directory, and the server to fetch from. */
  files: { dir: Promise<FileSystemDirectoryHandle>; base: string } | undefined;

  /** Fill len bytes at ptr with the file at `path`: from OPFS, else fetched and cached there. */
  async read_file(path: string, ptr: number, len: number): Promise<number> {
    if (!this.files) return 2;
    path = path.replace(/^\//, "");
    const dir = await this.files.dir;
    let data: ArrayBuffer | undefined;
    const cached = await (await fileHandle(dir, path, false))?.getFile();
    if (cached?.size === len) {
      data = await cached.arrayBuffer();
    } else {
      const response = await fetch(`${this.files.base}/${path}`);
      if (!response.ok) return 2;
      data = await response.arrayBuffer();
      const writable = await (await fileHandle(dir, path, true))?.createWritable();
      await writable?.write(data);
      await writable?.close();
    }
    if (data.byteLength !== len) return 2;
    new Uint8Array(this.wasmMemory.buffer, ptr, len).set(new Uint8Array(data));
    return 1;
  }

  /** A file the program wrote: kept in OPFS, so it's there next time. */
  async write_file(path: string, ptr: number, len: number): Promise<number> {
    if (!this.files) return 1;
    const data = new Uint8Array(this.wasmMemory.buffer, ptr, len).slice();
    const writable = await (await fileHandle(await this.files.dir, path.replace(/^\//, ""), true))?.createWritable();
    await writable?.write(data);
    await writable?.close();
    return 1;
  }

  /** An OpenGL frame from the worker: shown on a canvas that takes ImageBitmaps whole. */
  glCanvas: HTMLCanvasElement | undefined;
  present_bitmap(bitmap: ImageBitmap): void {
    if (!this.glCanvas) {
      // Replace the window's canvas, which may already hold a 2D context.
      const c = document.createElement("canvas");
      c.className = "window";
      c.width = bitmap.width;
      c.height = bitmap.height;
      this.window_?.replaceWith(c);
      this.window_ = c;
      this.messageQueue.listen(c);
      this.glCanvas = c;
    }
    this.glCanvas.getContext("bitmaprenderer")!.transferFromImageBitmap(bitmap);
  }
}

/// Programs to run, chosen with `?exe=`, with their start parameters.
const PROGRAMS = new Map<string, Partial<worker.StartMessage>>([
  // Deus Ex (deusex-web): the game files are served from public/dx, listed with their sizes
  // in dx-index.json, and read when the game opens them (see Host.read_file).
  ["dxp_prog", {
    files: { index: "/dx-index.json", base: "/dx" },
    env: [
      ["THESEUS_CMDLINE", '"C:\\System\\DXLaunch.exe" INI=DeusExGL.ini'],
      ["THESEUS_ENV_DXL_LOG_STDERR", "1"],
    ],
  }],
  ["mine", {}],
  ["basicdd", {}],
  ["winapi", {}],
  ["bench", {}],
  ["benchfn", {}],
  ["benchfnt", {}],
  ["pathsf", {}],
]);

async function main() {
  if (!window.SharedArrayBuffer) {
    document.body.innerText = "SharedArrayBuffer is not supported; possibly try reloading";
    return;
  }

  const wasmPageSize = 64 << 10;
  const memory = new WebAssembly.Memory({
    // memory args are in units of wasm page size
    // Above the largest module's static data: the 1 GB guest memory (runtime/src/memory.rs)
    // plus Deus Ex's 11 MB.
    initial: (1088 << 20) / wasmPageSize,
    maximum: 65536, // 4 GB, all of wasm32 (Deus Ex alone has 1 GB of guest memory)
    shared: true,
  });

  const host = new Host(memory);
  const worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
  worker.onmessage = (e) => host.onMessage(e);

  const params = new URLSearchParams(window.location.search);
  const name = params.get("exe") ?? "mine";
  const program = PROGRAMS.get(name);
  if (!program) {
    document.body.innerText = `no such program ${name}`;
    return;
  }

  // ?env.NAME=value sets a variable (host::env_var), after the program's defaults.
  const env = [...(program.env ?? [])];
  for (const [param, value] of params) {
    if (param.startsWith("env.")) env.push([param.slice(4), value]);
  }
  // ?reset clears the program's saved files and download cache (before the worker looks).
  if (program.files) {
    host.files = { dir: programDir(name, params.has("reset")), base: program.files.base };
    await host.files.dir;
  }
  const message: worker.StartMessage = {
    ...program,
    env,
    name,
    memory,
  };
  worker.postMessage(message);
}
main().catch((e) => console.error(e));
